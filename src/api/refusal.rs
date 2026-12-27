//! Plain wording for a refused request a person is waiting on (sign-in,
//! export): the server's own sentence, and how long to wait when it says.

use std::time::Duration;

use super::{HttpStatusError, response_error};

/// The refusal of `operation` as a typed [`HttpStatusError`] underneath and
/// [`message`]'s wording on top.
pub(super) async fn explained(operation: &str, resp: reqwest::Response) -> anyhow::Error {
    let wait = retry_after(&resp);
    let err = response_error(operation, resp).await;
    match err.downcast_ref::<HttpStatusError>() {
        Some(http) => {
            let text = message(http, wait);
            err.context(text)
        }
        None => err,
    }
}

/// What to show for `err`: the server's message, or the status when it sent
/// none, never the raw body.
fn message(err: &HttpStatusError, wait: Option<Duration>) -> String {
    use reqwest::StatusCode;
    // These two explain themselves better than the server's text.
    if err.status == StatusCode::UPGRADE_REQUIRED || err.status.is_redirection() {
        return err.to_string();
    }
    let mut text = server_message(&err.body)
        .unwrap_or_else(|| format!("{} failed ({})", err.operation, err.status));
    let may_wait = matches!(
        err.status,
        StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE
    );
    if let Some(wait) = wait.filter(|_| may_wait) {
        if !text.ends_with(['.', '!', '?']) {
            text.push('.');
        }
        match describe(wait) {
            Some(wait) => text.push_str(&format!(" Try again in {wait}.")),
            None => text.push_str(" Try again later."),
        }
    }
    text
}

/// The sentence in a JSON error body: `message`, else `detail`. `error` is a
/// code for programs, not a sentence.
fn server_message(body: &str) -> Option<String> {
    const MAX_CHARS: usize = 300;
    let body: serde_json::Value = serde_json::from_str(body).ok()?;
    ["message", "detail"].iter().find_map(|key| {
        // One printable line: this goes straight to a terminal.
        let text: String = body
            .get(key)?
            .as_str()?
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(MAX_CHARS)
            .collect();
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_string())
    })
}

/// `Retry-After`: seconds, or an HTTP date.
fn retry_after(resp: &reqwest::Response) -> Option<Duration> {
    let value = resp.headers().get(reqwest::header::RETRY_AFTER)?;
    parse_retry_after(value.to_str().ok()?, chrono::Utc::now().timestamp())
}

fn parse_retry_after(value: &str, now: i64) -> Option<Duration> {
    let value = value.trim();
    let seconds = value.parse::<u64>().ok().or_else(|| {
        let at = chrono::DateTime::parse_from_rfc2822(value).ok()?;
        u64::try_from(at.timestamp().saturating_sub(now)).ok()
    })?;
    (seconds > 0).then(|| Duration::from_secs(seconds))
}

/// Rounded up, so waiting this long is always enough. `None`: more than a
/// day, which is no useful number to show (and may be nonsense).
fn describe(wait: Duration) -> Option<String> {
    let (n, unit) = match wait.as_secs() {
        s if s < 60 => (s, "second"),
        s if s <= 90 * 60 => (s.div_ceil(60), "minute"),
        s if s <= 24 * 3600 => (s.div_ceil(3600), "hour"),
        _ => return None,
    };
    Some(format!("{n} {unit}{}", if n == 1 { "" } else { "s" }))
}

#[cfg(test)]
mod tests {
    use super::super::test_server::{client_for, serve_raw};
    use super::*;
    use crate::environment::Environment;

    fn refusal(status: u16, body: &str) -> HttpStatusError {
        HttpStatusError {
            operation: "Sign-in".to_string(),
            status: reqwest::StatusCode::from_u16(status).unwrap(),
            body: body.to_string(),
        }
    }

    #[test]
    fn the_wait_is_added_only_where_waiting_helps() {
        let wait = Some(Duration::from_secs(600));
        let body = r#"{"error":"rate_limit","message":"Too many attempts"}"#;
        for (status, expected) in [
            (429, "Too many attempts. Try again in 10 minutes."),
            (503, "Too many attempts. Try again in 10 minutes."),
            (401, "Too many attempts"),
        ] {
            assert_eq!(message(&refusal(status, body), wait), expected);
        }
        assert_eq!(message(&refusal(429, body), None), "Too many attempts");
    }

    #[test]
    fn a_body_without_a_sentence_gives_the_status_not_the_body() {
        for body in [
            "<html>nginx</html>",
            "",
            r#"{"error":"boom"}"#,
            r#"{"message":" "}"#,
        ] {
            assert_eq!(
                message(&refusal(500, body), None),
                "Sign-in failed (500 Internal Server Error)"
            );
        }
        assert_eq!(
            message(&refusal(400, r#"{"detail":"No such format"}"#), None),
            "No such format"
        );
    }

    #[test]
    fn control_characters_do_not_reach_the_terminal() {
        let text = message(&refusal(400, r#"{"message":"a\u001b[2Jb\nc"}"#), None);
        assert_eq!(text, "a [2Jb c");
    }

    #[test]
    fn retry_after_is_seconds_or_a_date() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
            .unwrap()
            .timestamp();
        let secs = |v| parse_retry_after(v, now).map(|d| d.as_secs());
        assert_eq!(secs("30"), Some(30));
        assert_eq!(secs("Thu, 01 Jan 2026 00:02:00 GMT"), Some(120));
        for none in ["0", "-5", "soon", "", "Wed, 31 Dec 2025 23:00:00 GMT"] {
            assert_eq!(secs(none), None, "{none:?}");
        }
    }

    #[test]
    fn waits_round_up() {
        for (secs, expected) in [
            (1, "1 second"),
            (59, "59 seconds"),
            (60, "1 minute"),
            (61, "2 minutes"),
            (5400, "90 minutes"),
            (7201, "3 hours"),
            (86_400, "24 hours"),
        ] {
            let shown = describe(Duration::from_secs(secs));
            assert_eq!(shown.as_deref(), Some(expected));
        }
    }

    #[test]
    fn an_absurd_wait_is_just_later() {
        for secs in [86_401, u64::MAX] {
            assert_eq!(
                message(
                    &refusal(429, r#"{"message":"Slow down"}"#),
                    Some(Duration::from_secs(secs))
                ),
                "Slow down. Try again later."
            );
        }
    }

    #[tokio::test]
    async fn a_refused_login_shows_the_message_and_never_the_json() {
        let body = r#"{"error":"rate_limit","message":"Too many sign-in attempts."}"#;
        let response = format!(
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 90\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let (base, _seen) = serve_raw(response.into_bytes()).await;
        let (mut client, _dir) = client_for(base);

        let err = client
            .login("me@example.com", "pw", &Environment::Qa)
            .await
            .unwrap_err();

        // Debug is what `main` prints, causes included.
        assert_eq!(
            format!("{err:?}").lines().next(),
            Some("Too many sign-in attempts. Try again in 2 minutes.")
        );
        assert!(!format!("{err:?}").contains("rate_limit"), "{err:?}");
    }
}

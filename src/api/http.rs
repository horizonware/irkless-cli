//! The HTTP clients behind [`super::Client`] and their limits.
//!
//! No client follows a redirect: nothing the CLI calls answers with one, and
//! following it would send a sign-in's request body to whatever host it
//! names. A 3xx is therefore an ordinary non-success status.
//!
//! None has a total timeout either, so a long transfer that keeps moving is
//! never cut. What bounds a stalled one is reqwest's read timeout, but that
//! has a trap: until the response headers arrive it is a single deadline
//! counted from the start of the request, not re-armed as the body is sent
//! (after that it restarts with every chunk). It would cut a slow upload that
//! is making progress, and an export the server is still preparing. Hence
//! three lanes.

use std::time::Duration;

/// Which limits a request runs under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lane {
    /// Everything with a small request body and a prompt answer.
    Standard,
    /// Exports: the server may prepare for minutes before the first byte.
    Export,
    /// File uploads: no read timeout. The caller sets a limit that grows with
    /// the file ([`upload_timeout`]).
    Upload,
}

/// Limits for one sign-in request (login, refresh, sign-out): small bodies
/// both ways, so the whole exchange can be bounded.
pub(super) const AUTH_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug)]
pub(super) struct Limits {
    pub connect: Duration,
    /// [`Lane::Standard`]: longest wait for the headers, then for each chunk.
    pub read: Duration,
    /// [`Lane::Export`]: the same, long enough for a large account.
    pub export_read: Duration,
}

impl Limits {
    pub(super) const DEFAULT: Self = Self {
        connect: Duration::from_secs(10),
        read: Duration::from_secs(60),
        export_read: Duration::from_secs(360),
    };
}

#[derive(Debug)]
pub(super) struct Http {
    standard: reqwest::Client,
    export: reqwest::Client,
    upload: reqwest::Client,
}

impl Http {
    pub(super) fn new() -> reqwest::Result<Self> {
        Self::build(Limits::DEFAULT, reqwest::Client::builder)
    }

    /// The production clients for a loopback test server.
    #[cfg(test)]
    pub(super) fn for_tests(limits: Limits) -> Self {
        Self::build(limits, || reqwest::Client::builder().no_proxy()).unwrap()
    }

    fn build(limits: Limits, base: fn() -> reqwest::ClientBuilder) -> reqwest::Result<Self> {
        let builder = || {
            base()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(limits.connect)
        };
        Ok(Self {
            standard: builder().read_timeout(limits.read).build()?,
            export: builder().read_timeout(limits.export_read).build()?,
            upload: builder().build()?,
        })
    }

    pub(super) const fn lane(&self, lane: Lane) -> &reqwest::Client {
        match lane {
            Lane::Standard => &self.standard,
            Lane::Export => &self.export,
            Lane::Upload => &self.upload,
        }
    }
}

/// How long an upload of `bytes` may take in all: two minutes, plus the time
/// the file needs at 16 KiB/s. reqwest offers no progress-based limit without
/// a streaming body; this one only ends an upload that is unusably slow or
/// has stalled.
pub(super) const fn upload_timeout(bytes: usize) -> Duration {
    const BASE_SECS: u64 = 120;
    const MIN_BYTES_PER_SEC: u64 = 16 * 1024;
    Duration::from_secs(BASE_SECS + bytes as u64 / MIN_BYTES_PER_SEC)
}

#[cfg(test)]
mod tests {
    use super::super::test_server::{
        client_with_limits, serve_nothing, serve_once, serve_raw, serve_slowly,
    };
    use super::*;
    use crate::core::attachments::AttachParent;
    use crate::environment::Environment;
    use std::time::Instant;

    const SHORT: Limits = Limits {
        connect: Duration::from_secs(5),
        read: Duration::from_secs(1),
        export_read: Duration::from_secs(20),
    };

    #[tokio::test]
    async fn a_redirected_login_sends_the_password_nowhere_else() {
        let (other, other_seen) = serve_once("200 OK", r#"{"access_token":"x"}"#).await;
        let redirect = format!(
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: {other}/auth/cognito/login\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let (base, _seen) = serve_raw(redirect.into_bytes()).await;
        let (mut client, dir) = client_with_limits(base, SHORT);

        let err = client
            .login("me@example.com", "pw", &Environment::Qa)
            .await
            .unwrap_err();

        assert_eq!(
            other_seen.await.unwrap(),
            "",
            "nothing may reach the target"
        );
        assert!(err.to_string().contains("redirect"), "{err}");
        assert!(!dir.path().join("auth.qa.json").exists());
    }

    #[tokio::test]
    async fn a_redirected_fetch_is_an_error() {
        let (base, _seen) = serve_raw(
            b"HTTP/1.1 302 Found\r\nLocation: /elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_vec(),
        )
        .await;
        let (client, _dir) = client_with_limits(base, SHORT);
        let err = client.fetch_sync_data().await.unwrap_err();
        assert!(err.to_string().contains("redirect"), "{err}");
    }

    #[tokio::test]
    async fn a_silent_server_times_out() {
        let (base, _server) = serve_nothing().await;
        let (client, _dir) = client_with_limits(base, SHORT);
        let started = Instant::now();
        client.fetch_sync_data().await.unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(15));
    }

    #[tokio::test]
    async fn a_response_that_stops_half_way_times_out() {
        let (base, _server) = serve_slowly(
            "HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n",
            &["{\"tasks\""],
            Duration::ZERO,
            Duration::from_secs(30),
        )
        .await;
        let (client, _dir) = client_with_limits(base, SHORT);
        let started = Instant::now();
        client.fetch_sync_data().await.unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(15));
    }

    #[tokio::test]
    async fn a_slow_response_that_keeps_moving_is_not_cut() {
        // Six pieces 300 ms apart: 1.8 s in all, longer than the read limit.
        let (base, _server) = serve_slowly(
            "HTTP/1.1 200 OK\r\nContent-Length: 12\r\n\r\n",
            &["{\"", "ta", "sk", "s\"", ":[", "]}"],
            Duration::from_millis(300),
            Duration::ZERO,
        )
        .await;
        let (client, _dir) = client_with_limits(base, SHORT);
        client.fetch_sync_data().await.unwrap();
    }

    #[tokio::test]
    async fn an_upload_slower_than_the_read_limit_succeeds() {
        let (base, server) = super::super::test_server::serve_upload_slowly(
            r#"{"id":"a1","filename":"big.bin"}"#,
            Duration::from_millis(2500),
        )
        .await;
        let (client, dir) = client_with_limits(base, SHORT);
        let file = dir.path().join("big.bin");
        std::fs::write(&file, vec![7u8; 8 * 1024 * 1024]).unwrap();

        let stored = client
            .upload_attachment(&AttachParent::Task("t1".into()), &file)
            .await
            .unwrap();

        assert_eq!(stored.id, "a1");
        assert!(server.await.unwrap() > 8 * 1024 * 1024, "the whole body");
    }

    #[tokio::test]
    async fn an_export_may_take_longer_than_the_read_limit_to_start() {
        let (base, _server) = serve_slowly(
            "",
            &[
                "",
                "HTTP/1.1 200 OK\r\nContent-Length: 29\r\n\r\n{\"success\":true,\"data\":\"a,b\"}",
            ],
            Duration::from_secs(2),
            Duration::ZERO,
        )
        .await;
        let (client, _dir) = client_with_limits(base, SHORT);
        client.export_data("csv").await.unwrap();
    }

    #[test]
    fn the_upload_limit_grows_with_the_file() {
        assert_eq!(upload_timeout(0), Duration::from_secs(120));
        assert_eq!(upload_timeout(10 * 1024 * 1024), Duration::from_secs(760));
    }
}

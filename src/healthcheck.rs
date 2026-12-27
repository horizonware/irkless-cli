//! System health check for the Irkless CLI.
//!
//! Checks for terminal capabilities, glyph font availability, authentication
//! state, and (when not offline) backend API reachability. Used by the
//! `healthcheck` subcommand and surfaced in the welcome overlay on first run.

use anyhow::Result;
use std::path::Path;
use std::time::Duration;

use crate::api::token_store::{AuthSession, TokenStore};
use crate::environment::Environment;

/// Result severity for a single check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Status {
    Pass,
    Warn,
    Fail,
    Info,
}

impl Status {
    pub(crate) const fn glyph(&self) -> &'static str {
        match self {
            Self::Pass => "✓",
            Self::Warn => "!",
            Self::Fail => "✗",
            Self::Info => "·",
        }
    }

    /// ANSI colour code (no reset) for terminal output. Pair with `RESET`
    /// from the constants below.
    pub(crate) const fn ansi(&self) -> &'static str {
        match self {
            Self::Pass => ANSI_GREEN,
            Self::Warn => ANSI_YELLOW,
            Self::Fail => ANSI_RED,
            Self::Info => ANSI_DIM,
        }
    }
}

// ── ANSI escape codes ────────────────────────────────────────────────────
// Kept as named constants so the printer code reads as colour intent
// rather than raw escape soup. Status::ansi() above maps semantic
// statuses onto these.
/// Where to report a problem: the public issue tracker.
pub(crate) const REPORT_URL: &str = "https://github.com/horizonware/irkless-cli/issues";

const ANSI_RESET: &str = "\x1b[0m";
const ANSI_BOLD: &str = "\x1b[1m";
const ANSI_DIM: &str = "\x1b[2m";
const ANSI_RED: &str = "\x1b[31m";
const ANSI_GREEN: &str = "\x1b[32m";
const ANSI_YELLOW: &str = "\x1b[33m";

/// Sample glyphs the CLI renders in its UI. Used to let the user self-check
/// Nerd Font support — if these show as tofu boxes, glyph rendering is broken.
pub(crate) const GLYPH_SAMPLES: &[(&str, &str)] = &[
    ("\u{F0279}", "Lists view"),
    ("\u{F04F9}", "Tags view"),
    ("\u{F0176}", "Review view"),
    ("\u{F00F0}", "Forecast view"),
    ("\u{F00BD}", "Logbook view"),
    ("\u{F0130}", "Open task"),
    ("\u{F0134}", "Completed task"),
    ("\u{F0240}", "Flagged task"),
    ("\u{F09A4}", "Today task"),
    ("\u{F02B}", "Tag"),
    ("\u{F11E}", "Due date"),
    ("\u{F017}", "Defer date"),
];

/// Minimum terminal dimensions for a usable TUI.
pub(crate) const MIN_COLS: u16 = 80;
pub(crate) const MIN_ROWS: u16 = 24;

#[derive(Debug, Clone)]
pub(crate) struct CheckResult {
    pub name: String,
    pub status: Status,
    pub detail: String,
    /// Optional remediation hint shown when status is Warn/Fail.
    pub hint: Option<String>,
}

impl CheckResult {
    fn pass(name: &str, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            status: Status::Pass,
            detail: detail.into(),
            hint: None,
        }
    }
    fn warn(name: &str, detail: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            status: Status::Warn,
            detail: detail.into(),
            hint: Some(hint.into()),
        }
    }
    fn fail(name: &str, detail: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            status: Status::Fail,
            detail: detail.into(),
            hint: Some(hint.into()),
        }
    }
    fn info(name: &str, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            status: Status::Info,
            detail: detail.into(),
            hint: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Pure check functions — testable without IO
// ---------------------------------------------------------------------------

/// Evaluate terminal size against the minimum the TUI expects.
pub(crate) fn check_terminal_size(cols: u16, rows: u16) -> CheckResult {
    if cols >= MIN_COLS && rows >= MIN_ROWS {
        CheckResult::pass(
            "Terminal size",
            format!("{cols}×{rows} (≥ {MIN_COLS}×{MIN_ROWS})"),
        )
    } else {
        CheckResult::warn(
            "Terminal size",
            format!("{cols}×{rows} is below the recommended {MIN_COLS}×{MIN_ROWS}"),
            "The TUI may render with cramped or clipped panels — resize your terminal.",
        )
    }
}

/// Evaluate true-colour support from environment hints.
pub(crate) fn check_truecolor(colorterm: Option<&str>, term: Option<&str>) -> CheckResult {
    let ct = colorterm.unwrap_or("");
    if ct.eq_ignore_ascii_case("truecolor") || ct.eq_ignore_ascii_case("24bit") {
        return CheckResult::pass("True-colour", format!("COLORTERM={ct}"));
    }
    if let Some(t) = term
        && (t.contains("256color") || t.contains("direct"))
    {
        return CheckResult::warn(
            "True-colour",
            format!("TERM={t}, no COLORTERM set"),
            "Themes may render with reduced colour fidelity. Set COLORTERM=truecolor in your shell.",
        );
    }
    CheckResult::warn(
        "True-colour",
        "COLORTERM not set, TERM gives no hint",
        "Themes may render with reduced colour fidelity. Set COLORTERM=truecolor in your shell.",
    )
}

/// Report whether `NO_COLOR` (no-color.org) has turned colour off.
pub(crate) fn check_no_color(no_color: bool) -> CheckResult {
    if no_color {
        CheckResult::info("Colour", "NO_COLOR is set: the TUI draws without colour")
    } else {
        CheckResult::info("Colour", "Colour on (set NO_COLOR=1 to turn it off)")
    }
}

/// Collected auth state for the active environment plus a summary line for
/// "are you using Irkless synced or offline?".
pub(crate) fn check_account_mode_with_token_dir(
    env: &Environment,
    offline: bool,
    token_dir: Option<&Path>,
) -> CheckResult {
    if offline {
        return CheckResult::info(
            "Account mode",
            "Running with --offline — no API calls, local data only",
        );
    }
    let store = token_dir.map_or_else(TokenStore::default, |dir| TokenStore::at(dir.to_path_buf()));
    account_mode_for(
        env,
        store.load_auth_session(env),
        chrono::Utc::now().timestamp(),
    )
}

/// Classify a loaded session the way the client will treat it: an expired
/// access token only works if there's a refresh token to renew it with.
fn account_mode_for(
    env: &Environment,
    session: anyhow::Result<Option<AuthSession>>,
    now: i64,
) -> CheckResult {
    match session {
        Ok(Some(s)) if s.is_live_at(now) || s.refresh_token.is_some() => CheckResult::pass(
            "Account mode",
            format!("Synced — using your Irkless account on {}", env.label()),
        ),
        Ok(Some(_)) => CheckResult::warn(
            "Account mode",
            format!("Your {} sign-in has expired", env.label()),
            "Run `irkless login` to sign in again.",
        ),
        Ok(None) => CheckResult::info(
            "Account mode",
            format!(
                "Not signed in to {} — run `irkless login` or use `--offline`",
                env.label()
            ),
        ),
        Err(_) => CheckResult::warn(
            "Account mode",
            "Could not determine auth state",
            "Check ~/.irkless/ exists and is readable.",
        ),
    }
}

// ---------------------------------------------------------------------------
// Async checks
// ---------------------------------------------------------------------------

/// Best-effort API reachability ping. We don't require a 2xx — any HTTP
/// response means the host is up. Network errors → fail.
pub(crate) async fn check_api_reachability(env: &Environment) -> CheckResult {
    let url = env.base_url();
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        // Any answer means reachable; don't go on to a host it names.
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return CheckResult::fail(
                "API reachability",
                format!("Could not build HTTP client: {e}"),
                "This is unexpected — please report.",
            );
        }
    };

    match client.get(&url).send().await {
        Ok(resp) => CheckResult::pass(
            "API reachability",
            format!("{} responded with HTTP {}", url, resp.status().as_u16()),
        ),
        Err(e) => CheckResult::fail(
            "API reachability",
            format!("Could not reach {url}: {e}"),
            unreachable_remedy(env),
        ),
    }
}

/// Remediation text for an unreachable API. Dev is the local Docker stack, so
/// the fix there is bringing it up rather than checking the network.
fn unreachable_remedy(env: &Environment) -> &'static str {
    match env {
        Environment::Dev => {
            "Start the local stack: `docker compose up -d` in app/, then \
             `docker exec irkless_app php bin/console app:floci:bootstrap`. \
             Set IRKLESS_DEV_API_URL to point --dev at a different host."
        }
        _ => "Check your internet connection or run with --offline.",
    }
}

// ---------------------------------------------------------------------------
// Top-level runner
// ---------------------------------------------------------------------------

/// Run all non-glyph checks. Glyph rendering needs interactive confirmation
/// from the user, so it lives in `print_cli` (CLI) / welcome overlay (TUI).
pub(crate) async fn run_all_for_profile(
    env: &Environment,
    offline: bool,
    token_dir: Option<&Path>,
) -> Vec<CheckResult> {
    let mut results = Vec::new();

    let (cols, rows) = ratatui::crossterm::terminal::size().unwrap_or((0, 0));
    results.push(check_terminal_size(cols, rows));

    let colorterm = std::env::var("COLORTERM").ok();
    let term = std::env::var("TERM").ok();
    results.push(check_truecolor(colorterm.as_deref(), term.as_deref()));
    results.push(check_no_color(crate::theme::no_color::no_color_from_env()));

    results.push(check_account_mode_with_token_dir(env, offline, token_dir));

    if !offline {
        results.push(check_api_reachability(env).await);
    }

    results
}

// ---------------------------------------------------------------------------
// CLI entry point
// ---------------------------------------------------------------------------

/// Print all checks plus an interactive glyph self-check. Returns Ok always —
/// a failed check is informational, not a process error.
/// Print one line, without its ANSI colour codes when `NO_COLOR` is set.
macro_rules! say {
    ($nc:expr) => {
        println!()
    };
    ($nc:expr, $($arg:tt)*) => {
        println!("{}", paint($nc, &format!($($arg)*)))
    };
}

/// `line` as it is, or with every SGR sequence (`ESC [ … m`) removed.
fn paint(no_color: bool, line: &str) -> std::borrow::Cow<'_, str> {
    if !no_color {
        return std::borrow::Cow::Borrowed(line);
    }
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            for d in chars.by_ref() {
                if d == 'm' {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    std::borrow::Cow::Owned(out)
}

pub(crate) async fn run_cli_for_profile(
    env: &Environment,
    offline: bool,
    token_dir: Option<&Path>,
    profile_name: Option<&str>,
) -> Result<()> {
    let nc = crate::theme::no_color::no_color_from_env();
    say!(nc, "{ANSI_BOLD}Irkless health check{ANSI_RESET}");
    if let Some(name) = profile_name {
        say!(nc, "{ANSI_DIM}Profile: {name}{ANSI_RESET}");
    }
    say!(nc, "{ANSI_DIM}Environment: {env}{ANSI_RESET}");
    say!(nc);

    // Glyph self-check goes first so the user can decide if the rest of the
    // output is even legible.
    print_glyph_section(nc);

    say!(nc);
    say!(nc, "{ANSI_BOLD}Checks{ANSI_RESET}");
    let results = run_all_for_profile(env, offline, token_dir).await;
    for r in &results {
        print_result(nc, r);
    }

    say!(nc);
    print_summary(nc, &results);
    say!(nc);
    say!(
        nc,
        "{ANSI_DIM}Report a problem: {REPORT_URL} (include this output){ANSI_RESET}"
    );
    Ok(())
}

fn print_glyph_section(nc: bool) {
    say!(nc, "{ANSI_BOLD}Glyph rendering{ANSI_RESET}");
    say!(
        nc,
        "{ANSI_DIM}If any of these appear as tofu (□) or question marks, install a Nerd Font:{ANSI_RESET}"
    );
    say!(
        nc,
        "{ANSI_DIM}  https://www.nerdfonts.com/font-downloads — then set it in your terminal.{ANSI_RESET}"
    );
    say!(nc);
    for (glyph, label) in GLYPH_SAMPLES {
        say!(nc, "  {glyph}  {ANSI_DIM}{label}{ANSI_RESET}");
    }
}

fn print_result(nc: bool, r: &CheckResult) {
    say!(
        nc,
        "  {colour}{glyph}{ANSI_RESET} {ANSI_BOLD}{name}{ANSI_RESET} — {detail}",
        colour = r.status.ansi(),
        glyph = r.status.glyph(),
        name = r.name,
        detail = r.detail,
    );
    if let Some(hint) = &r.hint {
        say!(nc, "       {ANSI_DIM}↳ {hint}{ANSI_RESET}");
    }
}

fn print_summary(nc: bool, results: &[CheckResult]) {
    let pass = results.iter().filter(|r| r.status == Status::Pass).count();
    let warn = results.iter().filter(|r| r.status == Status::Warn).count();
    let fail = results.iter().filter(|r| r.status == Status::Fail).count();
    let info = results.iter().filter(|r| r.status == Status::Info).count();
    say!(
        nc,
        "{ANSI_BOLD}Summary:{ANSI_RESET} \
         {ANSI_GREEN}{pass} pass{ANSI_RESET}, \
         {ANSI_YELLOW}{warn} warn{ANSI_RESET}, \
         {ANSI_RED}{fail} fail{ANSI_RESET}, \
         {ANSI_DIM}{info} info{ANSI_RESET}",
    );
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_color_check_reports_either_state() {
        assert!(check_no_color(true).detail.contains("NO_COLOR is set"));
        assert!(check_no_color(false).detail.contains("NO_COLOR=1"));
        assert_eq!(check_no_color(true).status, Status::Info);
    }

    #[test]
    fn paint_strips_sgr_only_under_no_color() {
        let line = format!("{ANSI_BOLD}Checks{ANSI_RESET} \u{2713}");
        assert_eq!(paint(false, &line), line);
        assert_eq!(paint(true, &line), "Checks \u{2713}");
    }

    #[test]
    fn status_glyphs_are_distinct() {
        let glyphs = [
            Status::Pass.glyph(),
            Status::Warn.glyph(),
            Status::Fail.glyph(),
            Status::Info.glyph(),
        ];
        let unique: std::collections::HashSet<_> = glyphs.iter().collect();
        assert_eq!(unique.len(), 4);
    }

    #[test]
    fn terminal_size_passes_when_at_minimum() {
        let r = check_terminal_size(MIN_COLS, MIN_ROWS);
        assert_eq!(r.status, Status::Pass);
    }

    #[test]
    fn terminal_size_passes_when_above_minimum() {
        let r = check_terminal_size(200, 60);
        assert_eq!(r.status, Status::Pass);
        assert!(r.detail.contains("200"));
    }

    #[test]
    fn terminal_size_warns_when_too_narrow() {
        let r = check_terminal_size(40, 30);
        assert_eq!(r.status, Status::Warn);
        assert!(r.hint.is_some());
    }

    #[test]
    fn terminal_size_warns_when_too_short() {
        let r = check_terminal_size(120, 10);
        assert_eq!(r.status, Status::Warn);
    }

    #[test]
    fn terminal_size_warns_when_zero() {
        // crossterm returns (0, 0) when not a real TTY
        let r = check_terminal_size(0, 0);
        assert_eq!(r.status, Status::Warn);
    }

    #[test]
    fn truecolor_passes_when_colorterm_truecolor() {
        let r = check_truecolor(Some("truecolor"), Some("xterm-256color"));
        assert_eq!(r.status, Status::Pass);
    }

    #[test]
    fn truecolor_passes_when_colorterm_24bit_case_insensitive() {
        let r = check_truecolor(Some("24BIT"), None);
        assert_eq!(r.status, Status::Pass);
    }

    #[test]
    fn truecolor_warns_with_256color_term_only() {
        let r = check_truecolor(None, Some("xterm-256color"));
        assert_eq!(r.status, Status::Warn);
        assert!(r.hint.is_some());
    }

    #[test]
    fn truecolor_warns_when_no_hints() {
        let r = check_truecolor(None, None);
        assert_eq!(r.status, Status::Warn);
    }

    #[test]
    fn truecolor_warns_when_colorterm_unknown_value() {
        let r = check_truecolor(Some("yes"), Some("xterm-256color"));
        assert_eq!(r.status, Status::Warn);
    }

    #[test]
    fn account_mode_offline_returns_info() {
        let r = check_account_mode_with_token_dir(&Environment::Dev, true, None);
        assert_eq!(r.status, Status::Info);
        assert!(r.detail.contains("offline") || r.detail.contains("--offline"));
    }

    fn session(expires_at: i64, refresh: bool) -> AuthSession {
        AuthSession {
            email: "a@b.c".to_string(),
            access_token: "t".to_string(),
            id_token: None,
            refresh_token: refresh.then(|| "r".to_string()),
            expires_at,
        }
    }

    #[test]
    fn account_mode_classifies_session_freshness() {
        let env = Environment::Dev;
        let mode = |s, now| account_mode_for(&env, Ok(s), now).status;
        assert_eq!(mode(Some(session(100, false)), 99), Status::Pass, "live");
        assert_eq!(
            mode(Some(session(100, true)), 500),
            Status::Pass,
            "refreshable"
        );
        assert_eq!(
            mode(Some(session(100, false)), 100),
            Status::Warn,
            "expired"
        );
        assert_eq!(mode(None, 0), Status::Info, "signed out");
        let r = account_mode_for(&env, Ok(Some(session(1, false))), 2);
        assert!(r.detail.contains("expired"), "{}", r.detail);
        assert!(
            r.hint
                .as_deref()
                .is_some_and(|h| h.contains("irkless login"))
        );
    }

    #[test]
    fn account_mode_reads_the_profile_session_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let env = Environment::Dev;
        let r = check_account_mode_with_token_dir(&env, false, Some(dir.path()));
        assert_eq!(r.status, Status::Info, "no session yet");
        crate::api::token_store::save_auth_session_at(dir.path(), &env, &session(1, false))
            .unwrap();
        let r = check_account_mode_with_token_dir(&env, false, Some(dir.path()));
        assert_eq!(r.status, Status::Warn, "expired, no refresh token");
    }

    #[test]
    fn glyph_samples_are_non_empty() {
        for (glyph, label) in GLYPH_SAMPLES {
            assert!(!glyph.is_empty());
            assert!(!label.is_empty());
        }
    }

    #[test]
    fn check_result_helpers_set_status() {
        assert_eq!(CheckResult::pass("a", "b").status, Status::Pass);
        assert_eq!(CheckResult::warn("a", "b", "c").status, Status::Warn);
        assert_eq!(CheckResult::fail("a", "b", "c").status, Status::Fail);
        assert_eq!(CheckResult::info("a", "b").status, Status::Info);
    }

    #[test]
    fn warn_and_fail_carry_hints_pass_and_info_do_not() {
        assert!(CheckResult::warn("a", "b", "hint").hint.is_some());
        assert!(CheckResult::fail("a", "b", "hint").hint.is_some());
        assert!(CheckResult::pass("a", "b").hint.is_none());
        assert!(CheckResult::info("a", "b").hint.is_none());
    }
}

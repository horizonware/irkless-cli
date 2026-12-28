//! Irkless CLI — a terminal-based GTD (Getting Things Done) task manager.
//!
//! Architecture:
//! - **Event loop**: `run_tui()` drives the main loop via `crossterm` events (key, mouse, resize)
//! - **Mutations**: side-effectful actions are queued on `App` state and handled by
//!   the runtime mutation dispatcher
//! - **Sync**: a background `SyncService` polls the API and pushes local changes
//! - **Local-first cache**: local JSON backs the TUI for speed and intermittent connectivity;
//!   the server remains the record of truth
//!
//! Modules:
//! - `app`     — UI state (`App`), keyboard/mouse input, rendering, task logic, helpers
//! - `runtime` — terminal setup, event loop, and mutation handlers
//! - `core`    — reusable entity identity, sync metadata, and workspace snapshots
//! - `store`   — profile-scoped local JSON persistence for workspace data
//! - `profile` — profile resolution plus profile-scoped data and auth paths
//! - `logging` — `warn`+ to `<profile root>/irkless.log` (stderr is the TUI's screen)
//! - `api`     — HTTP client for the Irkless backend
//! - `sync`    — background synchronisation using `Store` and the API client
//! - `models`  — data types (Task, Project, Area, Tag, etc.)
//! - `environment` — prod / qa / dev and their API base URLs
//! - `export`  — `irkless export`: download a copy of the account's data

// Clippy pedantic allows — deliberate design choices
#![allow(
    clippy::option_option,           // Tri-state Option<Option<T>> is intentional (None/Some(None)/Some(Some(v)))
    clippy::items_after_statements,  // Nested helper fns within methods are readable
    clippy::cast_possible_wrap,      // usize→i32 casts are bounded by terminal dimensions
    clippy::trivially_copy_pass_by_ref, // &Environment accepted (callers may hold refs)
    clippy::match_same_arms,         // Explicit arms improve readability even when identical
)]

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::process::ExitCode;

mod api;
mod app;
mod auth_commands;
mod config;
mod core;
mod emoji;
mod environment;
mod export;
mod file_lock;
mod fs_security;
#[cfg_attr(not(unix), allow(dead_code))] // Windows has no way to read the reply
mod graphics;
mod healthcheck;
mod launch;
mod logging;
mod models;
mod own_changes;
mod profile;
mod query;
mod runtime;
mod store;
mod sync;
mod theme;
mod undo;
mod welcome;
use environment::Environment;

#[derive(Parser)]
#[command(name = "irkless")]
#[command(version)]
#[command(about = "Terminal client for Irkless — a GTD task manager")]
#[command(long_about = "\
Terminal client for Irkless — a Getting Things Done (GTD) task manager.

QUICK START

  Synced with an Irkless account (recommended):
    irkless login                 Sign in. Auth is cached under the active profile.
    irkless                       Launch the TUI; it pulls and syncs your data.
    printf '%s' \"$IRKLESS_PASSWORD\" | irkless --profile work --credential-stdin login

  Offline / local-only:
    irkless --new-profile local   Answer `offline`: a profile that never talks to a server.
    export IRKLESS_PROFILE=local  Then plain `irkless` opens it.
    irkless --offline             Run a synced profile from its cached data only — no API.
                                  Requires at least one prior online run on this machine.

  Try without an account:
    irkless mock                  Launch with bundled fake data.

  Headless queries:
    irkless tasks --filter \"buy milk\" --format json
    irkless today --count
    irkless export --zip          Download all your data, attachments included.

  Verify your environment:
    irkless healthcheck           Glyph rendering, terminal caps, auth, API reachability.

KEY BINDINGS

  Inside the TUI, press  ?  for the full keybinding reference. Highlights:
    j/k                navigate           Tab          switch column
    Space              toggle complete    n            add task
    J/K                reorder            Backspace    delete (confirms for Project/Area)
    Ctrl+Z             undo               Ctrl+Y       redo
    T                  theme picker       ; xx         leap-jump to a 2-char target
    /                  search             q            quit

LEARN MORE

  On first launch the TUI shows a one-time welcome overlay covering concepts
  and keybindings. `irkless healthcheck` repeats its checks; `?` lists the keys.")]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    /// Use QA environment (<https://api.qa.irkless.com>). Internal: hidden
    /// from --help, as QA and dev are only useful to the Irkless team.
    #[arg(long, global = true, conflicts_with = "dev", hide = true)]
    qa: bool,

    /// Use the dev environment — the local stack at <http://localhost:8080>,
    /// or whatever `IRKLESS_DEV_API_URL` points at. Internal: hidden from
    /// --help. Against the local stack it signs in through the Floci AWS
    /// emulator, so `docker compose up` in app/ plus
    /// `php bin/console app:floci:bootstrap` must have been run.
    #[arg(long, global = true, conflicts_with = "qa", hide = true)]
    dev: bool,

    /// Run fully offline from local JSON data (no API connection, no auth needed)
    #[arg(long, global = true)]
    offline: bool,

    /// Profile slug to use (data/config/auth scope). Set IRKLESS_PROFILE to
    /// pick one without typing --profile every time.
    #[arg(
        long,
        global = true,
        env = "IRKLESS_PROFILE",
        default_value = "default"
    )]
    profile: String,

    /// Create a new profile, print its slug, and exit
    #[arg(long = "new-profile", global = true)]
    new_profile: Option<String>,

    /// Read the profile user's password/credential from stdin for automation
    #[arg(long, global = true)]
    credential_stdin: bool,

    /// Force the first-run welcome overlay to display (does not persist dismissal)
    #[arg(long, global = true, hide = true)]
    simulate_first_run: bool,
}

impl Cli {
    const fn explicit_env(&self) -> Option<Environment> {
        if self.dev {
            Some(Environment::Dev)
        } else if self.qa {
            Some(Environment::Qa)
        } else {
            None
        }
    }
}

#[derive(Subcommand)]
enum Commands {
    /// Sign in to Irkless and cache auth under the active profile
    #[command(long_about = "\
Sign in to Irkless. Prompts for email and password, or accepts --credential-stdin
using the username saved in the active profile. Auth is saved under
~/.irkless/profiles/<profile>/ as auth.<env>.json for synced environments.
Signs in to irkless.com.")]
    Login,

    /// Show cached profile auth and verify it is still valid
    #[command(long_about = "\
Print the current environment, API URL, whether profile auth is cached, and — if
so — whether it works against the API.")]
    Status,

    /// Sign out: forget this profile's credential, then ask the server to end it
    #[command(long_about = "\
Sign out of the active profile and environment. The saved sign-in is deleted
from this computer first; the server is then asked to end it too, so that a
copy of it stops working.

Signing out here never depends on the server being reachable, but the command
says if it wasn't: the credential can then stay valid until it expires.

Your cached tasks stay on this computer and can be read without signing in; the
command prints where they are.

--everywhere additionally ends every session on every device (the lost-laptop
case). It is opt-in: signing out of a terminal should not sign you out of your
phone unless you say so.")]
    Logout {
        /// End every session on every device, not just this one
        #[arg(long)]
        everywhere: bool,
    },

    /// Verify glyph rendering, terminal caps, auth, and API reachability
    #[command(long_about = "\
Run a system health check. Prints sample glyphs so you can confirm Nerd Font
support, evaluates your terminal capabilities (size, true-colour), reports per-
environment auth state, and (unless --offline) pings the API. The same content
is shown in the TUI welcome overlay on first launch.")]
    Healthcheck,

    /// Launch the TUI with bundled mock data — no account or network needed
    #[command(long_about = "\
Launch the TUI against bundled fake data. Useful for trying the app or
developing without an Irkless account or backend.")]
    Mock {
        /// Path to a custom mock data JSON file (defaults to bundled `mock_data.json`)
        #[arg(short, long)]
        file: Option<String>,
    },

    /// Download a copy of your data from your Irkless account
    #[command(long_about = "\
Download a copy of your account's data from the server. Read-only: nothing on
the server or in the local cache changes. Needs a signed-in, online profile; an
expired (read-only) account can still export.

The file goes in the current directory under the server's file name unless -o
names a file or a directory; -o - writes to standard output. An existing file
is never replaced without --force, and the file only appears once complete (an
interrupted run may leave a hidden .<name>.part-<pid> file to delete).

  irkless export                       Everything, as JSON
  irkless export --format csv          Tasks as a spreadsheet
  irkless export --format backup --zip The full backup with attachment files")]
    Export(export::ExportArgs),

    /// Query entities (tasks/projects/areas/tags) or GTD views, non-interactive
    #[command(flatten)]
    Query(query::QueryCommand),
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{}", error_report(&e));
            ExitCode::FAILURE
        }
    }
}

/// The error and its causes, as Rust prints them for a failed `main`. A cause
/// can quote a server's reply or a file, so it is made safe to print.
fn error_report(e: &anyhow::Error) -> String {
    core::sanitize::sanitize(&format!("Error: {e:?}"))
}

async fn run() -> Result<()> {
    let cli = Cli::parse();
    let cli_env = cli.explicit_env();

    if let Some(name) = cli.new_profile.as_deref() {
        let profile = profile::create_profile_interactive(name, cli_env)?;
        println!("{}", profile.slug());
        return Ok(());
    }

    let profile = profile::resolve_profile(&cli.profile, cli_env)?;
    logging::init(&profile.root_dir);
    let env = profile.environment;

    match cli.command {
        Some(Commands::Login) => {
            auth_commands::handle_login(&profile, cli.credential_stdin).await?;
        }
        Some(Commands::Status) => {
            auth_commands::handle_status(&profile).await?;
        }
        Some(Commands::Logout { everywhere }) => {
            auth_commands::handle_logout(&profile, everywhere).await?;
        }
        Some(Commands::Healthcheck) => {
            healthcheck::run_cli_for_profile(
                &env,
                cli.offline || profile.is_offline(),
                Some(&profile.root_dir),
                Some(profile.display_name()),
            )
            .await?;
        }
        Some(Commands::Mock { file }) => {
            launch::run_tui_with_mock(file).await?;
        }
        Some(Commands::Export(args)) => {
            export::run(args, &profile, cli.offline).await?;
        }
        Some(Commands::Query(cmd)) => {
            query::execute(cmd, &profile).await?;
        }
        None => {
            launch::run_tui(
                &profile,
                cli.offline,
                cli.credential_stdin,
                cli.simulate_first_run,
            )
            .await?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Cli, error_report};
    use clap::CommandFactory;

    #[test]
    fn a_failed_command_reports_its_causes_without_control_characters() {
        let e = anyhow::anyhow!("reply: \u{1b}]0;title\u{7}no\u{9b}").context("Couldn't sync");
        let report = error_report(&e);
        assert!(report.starts_with("Error: Couldn't sync\n\nCaused by:\n"));
        assert!(report.contains("reply: no\u{FFFD}"), "{report:?}");
    }

    #[test]
    fn profile_can_come_from_irkless_profile_env() {
        // Checked through the arg metadata: setting the variable for real
        // needs `unsafe` (std::env::set_var) in Rust 2024.
        let cmd = Cli::command();
        let profile = cmd
            .get_arguments()
            .find(|a| a.get_id() == "profile")
            .expect("--profile is defined");
        assert_eq!(
            profile.get_env(),
            Some(std::ffi::OsStr::new("IRKLESS_PROFILE"))
        );
        assert_eq!(profile.get_default_values(), ["default"]);
    }
}

#[cfg(test)]
mod hidden_flag_tests {
    use super::Cli;
    use clap::{CommandFactory, Parser};

    #[test]
    fn internal_environments_are_hidden_but_still_parse() {
        let help = Cli::command().render_long_help().to_string();
        assert!(!help.contains("--qa"), "--qa leaked into --help");
        assert!(!help.contains("--dev"), "--dev leaked into --help");
        assert!(Cli::try_parse_from(["irkless", "--qa", "status"]).is_ok());
        assert!(Cli::try_parse_from(["irkless", "--dev", "status"]).is_ok());
    }
}

#[cfg(test)]
mod export_cli_tests {
    use super::{Cli, Commands};
    use crate::export::ExportFormat;
    use clap::Parser;

    fn parse(args: &[&str]) -> crate::export::ExportArgs {
        match Cli::try_parse_from(args).expect("parses").command {
            Some(Commands::Export(a)) => a,
            _ => panic!("not the export subcommand"),
        }
    }

    #[test]
    fn export_defaults() {
        let a = parse(&["irkless", "export"]);
        assert_eq!(a.format, ExportFormat::Json);
        assert!(!a.zip && !a.force && a.output.is_none());
    }

    #[test]
    fn export_flags_parse() {
        let a = parse(&[
            "irkless",
            "export",
            "--format",
            "json-brief",
            "--zip",
            "-o",
            "out.zip",
            "--force",
        ]);
        assert_eq!(a.format, ExportFormat::JsonBrief);
        assert!(a.zip && a.force);
        assert_eq!(a.output.as_deref(), Some(std::path::Path::new("out.zip")));
        let a = parse(&["irkless", "--profile", "work", "export", "--output", "-"]);
        assert_eq!(a.output.as_deref(), Some(std::path::Path::new("-")));
        assert_eq!(
            parse(&["irkless", "export", "--format", "backup"]).format,
            ExportFormat::Backup
        );
    }

    #[test]
    fn export_rejects_unknown_formats() {
        assert!(Cli::try_parse_from(["irkless", "export", "--format", "yaml"]).is_err());
    }
}

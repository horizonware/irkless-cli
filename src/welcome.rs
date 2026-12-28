//! First-run welcome overlay.
//!
//! Shown once when the TUI launches and `AppConfig::first_run_completed` is
//! false. Explains what Irkless is, the core concepts, how to sign in or run
//! offline, keybindings, and runs the healthcheck inline with a visual glyph
//! self-check. Dismiss with Enter or Esc — sets `first_run_completed = true`
//! so it won't reappear. `irkless healthcheck` prints the checks again, and
//! `?` lists the keys.

use std::io::Stdout;
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use ratatui::crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};

use crate::config;
use crate::environment::Environment;
use crate::healthcheck::{self, CheckResult, GLYPH_SAMPLES, Status};
use crate::runtime::Input;

/// Hand-authored block-letter banner — avoids pulling in figlet as a dep.
/// Width = 45 cols, height = 5 rows.
const BANNER: &[&str] = &[
    "██╗██████╗ ██╗  ██╗██╗     ███████╗███████╗███████╗",
    "██║██╔══██╗██║ ██╔╝██║     ██╔════╝██╔════╝██╔════╝",
    "██║██████╔╝█████╔╝ ██║     █████╗  ███████╗███████╗",
    "██║██╔══██╗██╔═██╗ ██║     ██╔══╝  ╚════██║╚════██║",
    "██║██║  ██║██║  ██╗███████╗███████╗███████║███████║",
];

/// Show the welcome overlay if this is a first run, or unconditionally when
/// `simulate` is true. When simulating, the dismissal is **not** persisted —
/// safe to use repeatedly to verify the overlay without resetting real state.
/// Returns Ok(true) when the overlay was shown, Ok(false) when skipped.
pub(crate) async fn show_first_run(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    input: &mut Input,
    data_dir: &Path,
    env: &Environment,
    offline: bool,
    token_dir: Option<&Path>,
    simulate: bool,
) -> Result<bool> {
    let cfg = config::load_config(data_dir);
    if cfg.first_run_completed && !simulate {
        return Ok(false);
    }

    // Kick off checks eagerly — they'll be ready by the time the user tabs
    // to the healthcheck page.
    let checks = healthcheck::run_all_for_profile(env, offline, token_dir).await;

    run_overlay_loop(terminal, input, &checks)?;

    if !simulate {
        // Not worth stopping for: it is shown once more then.
        if let Err(e) = config::update_config(data_dir, |cfg| cfg.first_run_completed = true) {
            log::warn!("Failed to save that the first run is over: {e:#}");
        }
    }
    Ok(true)
}

/// Pages inside the overlay, advanced with Tab / Shift-Tab / ← → .
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Welcome,
    Concepts,
    Account,
    Keybindings,
    Healthcheck,
}

impl Page {
    const ALL: [Self; 5] = [
        Self::Welcome,
        Self::Concepts,
        Self::Account,
        Self::Keybindings,
        Self::Healthcheck,
    ];

    const fn title(self) -> &'static str {
        match self {
            Self::Welcome => "Welcome",
            Self::Concepts => "Core concepts",
            Self::Account => "Account vs offline",
            Self::Keybindings => "Keybindings",
            Self::Healthcheck => "Health check",
        }
    }

    fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|p| *p == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|p| *p == self).unwrap_or(0);
        let len = Self::ALL.len();
        Self::ALL[(idx + len - 1) % len]
    }
}

fn run_overlay_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    input: &mut Input,
    checks: &[CheckResult],
) -> Result<()> {
    let mut page = Page::Welcome;
    let no_color = crate::theme::no_color::no_color_from_env();

    loop {
        terminal.draw(|f| {
            render(f, f.area(), page, checks);
            if no_color {
                crate::theme::no_color::strip_colours(f.buffer_mut(), &[], None);
            }
        })?;

        if let Some(Event::Key(key)) = input.next(Duration::from_millis(250))?
            && key.kind == KeyEventKind::Press
        {
            match key.code {
                KeyCode::Enter | KeyCode::Esc => return Ok(()),
                KeyCode::Char('q' | 'Q') => return Ok(()),
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Ok(());
                }
                KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') => page = page.next(),
                KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h') => page = page.prev(),
                KeyCode::Char(c) if c.is_ascii_digit() => {
                    let idx = (c as u8 - b'1') as usize;
                    if idx < Page::ALL.len() {
                        page = Page::ALL[idx];
                    }
                }
                _ => {}
            }
        }
    }
}

fn render(f: &mut ratatui::Frame, area: Rect, page: Page, checks: &[CheckResult]) {
    // Full-screen dim background panel
    f.render_widget(Clear, area);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(7), // banner
            Constraint::Length(3), // tab bar
            Constraint::Min(5),    // body
            Constraint::Length(3), // footer
        ])
        .split(area);

    render_banner(f, chunks[0]);
    render_tabs(f, chunks[1], page);
    render_body(f, chunks[2], page, checks);
    render_footer(f, chunks[3]);
}

fn render_banner(f: &mut ratatui::Frame, area: Rect) {
    let accent = Style::default()
        .fg(Color::Magenta)
        .add_modifier(Modifier::BOLD);
    let mut lines: Vec<Line> = BANNER
        .iter()
        .map(|row| Line::from(Span::styled(*row, accent)).alignment(Alignment::Center))
        .collect();
    lines.push(
        Line::from(Span::styled(
            "a terminal GTD client",
            Style::default()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::ITALIC),
        ))
        .alignment(Alignment::Center),
    );

    let para = Paragraph::new(lines).alignment(Alignment::Center);
    f.render_widget(para, area);
}

fn render_tabs(f: &mut ratatui::Frame, area: Rect, active: Page) {
    let mut spans: Vec<Span> = Vec::new();
    for (i, p) in Page::ALL.iter().enumerate() {
        let num = format!(" {} ", i + 1);
        let label = format!("{} ", p.title());
        if *p == active {
            spans.push(Span::styled(
                num,
                Style::default().bg(Color::Magenta).fg(Color::Black).bold(),
            ));
            spans.push(Span::styled(
                label,
                Style::default().fg(Color::Magenta).bold(),
            ));
        } else {
            spans.push(Span::styled(num, Style::default().fg(Color::DarkGray)));
            spans.push(Span::styled(label, Style::default().fg(Color::Gray)));
        }
        spans.push(Span::raw(" "));
    }
    let para = Paragraph::new(Line::from(spans))
        .alignment(Alignment::Center)
        .block(
            Block::default()
                .borders(Borders::TOP | Borders::BOTTOM)
                .border_style(Style::default().fg(Color::DarkGray)),
        );
    f.render_widget(para, area);
}

fn render_body(f: &mut ratatui::Frame, area: Rect, page: Page, checks: &[CheckResult]) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray))
        .title(format!(" {} ", page.title()))
        .title_style(Style::default().fg(Color::Magenta).bold());
    let inner = block.inner(area);
    f.render_widget(block, area);

    // Centre the body horizontally with a max width so long paragraphs stay
    // readable on wide terminals.
    let max_width = 90u16;
    let body = if inner.width > max_width + 4 {
        let pad = (inner.width - max_width) / 2;
        Rect {
            x: inner.x + pad,
            y: inner.y,
            width: max_width,
            height: inner.height,
        }
    } else {
        inner
    };

    let lines = match page {
        Page::Welcome => welcome_copy(),
        Page::Concepts => concepts_copy(),
        Page::Account => account_copy(),
        Page::Keybindings => keybindings_copy(),
        Page::Healthcheck => healthcheck_copy(checks),
    };

    let para = Paragraph::new(lines).wrap(Wrap { trim: false });
    f.render_widget(para, body);
}

fn render_footer(f: &mut ratatui::Frame, area: Rect) {
    let dim = Style::default().fg(Color::DarkGray);
    let key = Style::default().fg(Color::Magenta).bold();
    let line = Line::from(vec![
        Span::styled("  Tab", key),
        Span::styled(" / ", dim),
        Span::styled("← →", key),
        Span::styled(" change page   ", dim),
        Span::styled("1-5", key),
        Span::styled(" jump   ", dim),
        Span::styled("Enter", key),
        Span::styled(" / ", dim),
        Span::styled("Esc", key),
        Span::styled(" dismiss   ", dim),
        Span::styled(
            "(shown once — `irkless healthcheck` repeats the checks)",
            dim.italic(),
        ),
    ]);
    let para = Paragraph::new(line).alignment(Alignment::Left);
    f.render_widget(para, area);
}

// ---------------------------------------------------------------------------
// Page content
// ---------------------------------------------------------------------------

fn header(text: &str) -> Line<'static> {
    Line::from(Span::styled(
        text.to_string(),
        Style::default()
            .fg(Color::Magenta)
            .add_modifier(Modifier::BOLD),
    ))
}

fn plain(text: &str) -> Line<'static> {
    Line::from(Span::raw(text.to_string()))
}

fn dim(text: &str) -> Line<'static> {
    Line::from(Span::styled(
        text.to_string(),
        Style::default().fg(Color::DarkGray),
    ))
}

fn blank() -> Line<'static> {
    Line::from("")
}

fn welcome_copy() -> Vec<Line<'static>> {
    vec![
        blank(),
        plain("Irkless is a terminal client for Irkless — a Getting Things Done (GTD)"),
        plain("task manager. It mirrors the web and desktop app, but lives in your terminal,"),
        plain("works offline, and is keyboard-driven from top to bottom."),
        blank(),
        header("This overlay only appears on first launch."),
        plain("To repeat its checks later:  irkless healthcheck    For the keys:  ?"),
        blank(),
        plain("Flip through the pages with Tab, or press 1-5 to jump. When you're ready,"),
        plain("hit Enter or Esc to enter the app."),
    ]
}

fn concepts_copy() -> Vec<Line<'static>> {
    vec![
        blank(),
        header("The hierarchy"),
        plain("  Areas        High-level categories of your life (Work, Personal, Health...)."),
        plain("  Projects     Multi-step outcomes that live inside an Area."),
        plain("  Tasks        Individual action items — the atomic unit of work."),
        plain("  Tags         Cross-cutting labels for filtering across Areas and Projects."),
        blank(),
        header("GTD lists"),
        plain("  Inbox, Today, Scheduled, Anytime, Someday/Maybe, Waiting For,"),
        plain("  Delegated, Logbook — a task can appear on several of these at once"),
        plain("  via its flags (isInToday, isWaitingFor, etc.)."),
        blank(),
        header("Sidebar views  (switch with number keys)"),
        plain("  1  Lists       GTD boxes + your Areas & Projects tree"),
        plain("  2  Tags        Hierarchical tag navigation"),
        plain("  3  Review      Weekly project review queue"),
        plain("  4  Forecast    Calendar + date-based task outlook"),
        plain("  6  Logbook     Completed / archived tasks"),
        blank(),
        header("Themes"),
        plain("  Press  T  to open the picker — ships with Catppuccin, Kanagawa, Gruvbox,"),
        plain("  Nord, Tokyo Night, Rose Pine, and more. Your choice is persisted."),
    ]
}

fn account_copy() -> Vec<Line<'static>> {
    vec![
        blank(),
        header("Running with an Irkless account  (synced)"),
        plain("  1.  irkless login                 Sign in (default = prod)"),
        plain("  2.  irkless                        Launch the TUI — data syncs both ways"),
        blank(),
        dim("  Synced auth is saved to ~/.irkless/profiles/<profile>/auth.<env>.json."),
        dim("  Use --qa or --dev to target a different environment."),
        blank(),
        header("Running offline  (no account, local-only)"),
        plain("  irkless --offline                  Skip auth, read/write local JSON only"),
        blank(),
        dim("  Offline mode uses data cached from a previous online session at"),
        dim("  ~/.irkless/profiles/<profile>/data/<env>/. If there's nothing cached there,"),
        dim("  the CLI will tell you to run online at least once first."),
        blank(),
        header("Mock data  (try without any setup)"),
        plain("  irkless mock                       Launch with bundled fake data"),
        blank(),
        header("Non-interactive queries"),
        plain("  irkless tasks [--filter …] [--format json|table|plain]"),
        dim("  See `irkless --help` for the others: projects, today, inbox, forecast, …"),
    ]
}

fn keybindings_copy() -> Vec<Line<'static>> {
    vec![
        blank(),
        header("Navigation"),
        plain("  j / k or ↓ / ↑      Move within a list"),
        plain("  Tab                 Switch column (Sidebar → Tasks → Info)"),
        plain("  gg / G              Jump to top / bottom"),
        plain("  ; xx                Leap — type 2 chars to jump to any visible match"),
        plain("  /                   Search across everything"),
        blank(),
        header("Task actions"),
        plain("  Space               Toggle completion"),
        plain("  n                   Add a task"),
        plain("  e                   Edit the selected task"),
        plain("  Backspace           Delete  (prompts for Projects and Areas)"),
        plain("  J / K               Move the selected item up / down"),
        plain("  f                   Toggle flag"),
        plain("  md / ms / mt / mw / mi   Mark Delegated / Someday / Today / Waiting / Inbox"),
        plain("  #                   Open inline tag picker"),
        blank(),
        header("Modes & UI"),
        plain("  T                   Theme picker"),
        plain("  ?                   Keybinding reference overlay"),
        plain("  q                   Quit"),
    ]
}

fn healthcheck_copy(checks: &[CheckResult]) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    lines.push(blank());
    lines.push(header(
        "Glyph rendering  (do these look like icons, not empty boxes?)",
    ));
    lines.push(blank());

    // Render glyph samples in rows of 4 so wide terminals don't waste space.
    let mut chunk: Vec<Span> = Vec::new();
    for (i, (glyph, label)) in GLYPH_SAMPLES.iter().enumerate() {
        chunk.push(Span::styled(
            format!("  {glyph}  "),
            Style::default().fg(Color::Magenta).bold(),
        ));
        chunk.push(Span::styled(
            format!("{label:<14}"),
            Style::default().fg(Color::Gray),
        ));
        if (i + 1) % 4 == 0 {
            lines.push(Line::from(std::mem::take(&mut chunk)));
        }
    }
    if !chunk.is_empty() {
        lines.push(Line::from(chunk));
    }

    lines.push(blank());
    lines.push(dim(
        "  If any show as tofu (□) or question marks, install a Nerd Font from",
    ));
    lines.push(dim(
        "  https://www.nerdfonts.com and set it as your terminal font.",
    ));
    lines.push(blank());
    lines.push(header("System checks"));
    lines.push(blank());

    for r in checks {
        let style = match r.status {
            Status::Pass => Style::default().fg(Color::Green),
            Status::Warn => Style::default().fg(Color::Yellow),
            Status::Fail => Style::default().fg(Color::Red),
            Status::Info => Style::default().fg(Color::DarkGray),
        };
        let name_style = Style::default().fg(Color::White).bold();
        let detail_style = Style::default().fg(Color::Gray);
        lines.push(Line::from(vec![
            Span::styled(format!("  {} ", r.status.glyph()), style),
            Span::styled(format!("{:<20}", r.name), name_style),
            Span::styled(r.detail.clone(), detail_style),
        ]));
        if let Some(hint) = &r.hint {
            lines.push(Line::from(Span::styled(
                format!("       ↳ {hint}"),
                Style::default().fg(Color::DarkGray).italic(),
            )));
        }
    }

    lines
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_cycles_forwards_and_backwards() {
        assert_eq!(Page::Welcome.next(), Page::Concepts);
        assert_eq!(Page::Concepts.next(), Page::Account);
        assert_eq!(Page::Healthcheck.next(), Page::Welcome);
        assert_eq!(Page::Welcome.prev(), Page::Healthcheck);
    }

    #[test]
    fn page_titles_are_non_empty() {
        for p in Page::ALL {
            assert!(!p.title().is_empty());
        }
    }

    #[test]
    fn banner_is_non_empty_and_rectangular() {
        let Some(first_row) = BANNER.first() else {
            panic!("banner must not be empty");
        };
        let width = first_row.chars().count();
        for row in BANNER {
            assert_eq!(
                row.chars().count(),
                width,
                "banner rows must be the same width"
            );
        }
    }

    #[test]
    fn each_page_renders_some_content() {
        let checks: Vec<CheckResult> = vec![];
        assert!(!welcome_copy().is_empty());
        assert!(!concepts_copy().is_empty());
        assert!(!account_copy().is_empty());
        assert!(!keybindings_copy().is_empty());
        assert!(!healthcheck_copy(&checks).is_empty());
    }

    #[test]
    fn all_pages_ordered_as_expected() {
        let titles: Vec<&str> = Page::ALL.iter().map(|p| p.title()).collect();
        assert_eq!(
            titles,
            vec![
                "Welcome",
                "Core concepts",
                "Account vs offline",
                "Keybindings",
                "Health check"
            ],
        );
    }
}

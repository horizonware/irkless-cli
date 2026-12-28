//! Configuration and workspace persistence.
//!
//! Two files stored alongside entity data in the profile's `data/{env}/`:
//! - `config.json`    — user preferences (theme, startup view), saved on explicit change
//! - `workspace.json` — transient UI state (collapsed areas, filters), saved automatically
//!
//! Several windows share them, so a save reads the file again and changes only
//! what this window changed, under the data lock ([`crate::file_lock`]).

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

use crate::core::view_prefs::{self, LogbookDateFilter, SidebarView, TaskFilter, ViewBeforeTrash};
use crate::file_lock::FileLock;
use crate::fs_security::{ensure_private_dir, rewrite_private_file};

// ---------------------------------------------------------------------------
// Config — saved on explicit user action (e.g. theme change)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct AppConfig {
    #[serde(default = "default_theme_id")]
    pub theme_id: String,
    #[serde(default = "default_startup_view")]
    pub startup_view: String,
    /// Set to true after the welcome / first-run overlay has been dismissed.
    /// Absent in old config files → user sees the overlay once on next launch.
    #[serde(default)]
    pub first_run_completed: bool,
    /// Max undo/redo steps kept per view. Clamped to `[1, 20]` when applied.
    #[serde(default = "default_undo_max_steps")]
    pub undo_max_steps: usize,
    /// Days a trashed task/project stays visible before the CLI conceals it.
    /// Overridden by the server's `X-Irkless-Trash-Retention-Days` header
    /// when present; otherwise this value, otherwise 30.
    #[serde(default = "default_trash_retention_days")]
    pub trash_retention_days: u32,
    /// Due dates on task rows: `relative` (weekday names nearby, the default)
    /// or `absolute` (always the date). Per device, like the web preference.
    #[serde(default)]
    pub due_date_display: crate::core::view_prefs::DueDateDisplay,
    /// Auto-move to Logbook: after a confirmed server poll, at most hourly,
    /// log completed tasks and projects older than `auto_logbook_days`. Per
    /// device, like the web preference (which lives only in the browser).
    #[serde(default)]
    pub auto_logbook: bool,
    /// Age in days at which a completion is swept; rounded and clamped to
    /// 1–365. A value that isn't a number reads as 7, never failing the file.
    #[serde(
        default = "default_auto_logbook_days",
        deserialize_with = "lenient_auto_logbook_days"
    )]
    pub auto_logbook_days: u32,
}

fn default_theme_id() -> String {
    crate::theme::DEFAULT_THEME_ID.to_string()
}
fn default_startup_view() -> String {
    "inbox".to_string()
}
const fn default_undo_max_steps() -> usize {
    crate::undo::DEFAULT_MAX_STEPS
}
const fn default_trash_retention_days() -> u32 {
    crate::query::trash::DEFAULT_RETENTION_DAYS
}
const fn default_auto_logbook_days() -> u32 {
    crate::core::commands::AUTO_LOGBOOK_DEFAULT_DAYS
}

/// Any JSON value: a number or numeric string is normalised, anything else
/// is the default — a hand-edited typo must not reset every preference.
fn lenient_auto_logbook_days<'de, D>(deserializer: D) -> Result<u32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    let number = match &value {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    };
    Ok(number.map_or_else(
        default_auto_logbook_days,
        crate::core::commands::normalize_auto_logbook_days,
    ))
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme_id: default_theme_id(),
            startup_view: default_startup_view(),
            first_run_completed: false,
            undo_max_steps: default_undo_max_steps(),
            trash_retention_days: default_trash_retention_days(),
            due_date_display: crate::core::view_prefs::DueDateDisplay::default(),
            auto_logbook: false,
            auto_logbook_days: default_auto_logbook_days(),
        }
    }
}

// ---------------------------------------------------------------------------
// Workspace — saved automatically on state changes, restored on startup
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct WorkspaceState {
    #[serde(default)]
    pub collapsed_areas: Vec<String>,
    #[serde(default = "default_task_filter")]
    pub task_filter: TaskFilter,
    #[serde(default = "default_sidebar_view")]
    pub sidebar_view: SidebarView,
    #[serde(default)]
    pub selected_column: u8,
    #[serde(default = "default_logbook_filter")]
    pub logbook_filter: LogbookDateFilter,
    /// Sidebar column width as a percentage of the terminal width.
    /// Sanitized by `ColumnLayout::sanitize` at load.
    #[serde(default = "default_sidebar_pct")]
    pub sidebar_pct: u8,
    /// Info-pane column width as a percentage of the terminal width.
    /// Sanitized by `ColumnLayout::sanitize` at load.
    #[serde(default = "default_info_pct")]
    pub info_pct: u8,
    /// The view Trash was entered from, for its Back row / `Esc`.
    #[serde(default)]
    pub view_before_trash: Option<ViewBeforeTrash>,
    /// GTD status grouping (`v`): one remembered switch shared by the
    /// project, area, review and collection views. Off by default.
    #[serde(default)]
    pub gtd_status_grouped: bool,
    /// Area focus (`cli-area-focus`): the area the whole UI is narrowed to.
    /// Per device and profile; never synced.
    #[serde(default)]
    pub focus_area_id: Option<String>,
    /// The folder the attach picker last uploaded from (`~/…` under home).
    /// Per device and profile; never synced.
    #[serde(default)]
    pub attach_last_dir: Option<String>,
    /// Forecast shows projected repeats (`z r`, `cli-forecast-ghosts`).
    /// Per device and profile; never synced. Absent = shown, as web.
    #[serde(default = "default_true")]
    pub forecast_show_repeats: bool,
    /// The last plan the Today slot held (`g p` swaps back to it; web
    /// `lastSlotPlanId`). Per device and profile; never synced.
    #[serde(default)]
    pub last_slot_plan_id: Option<String>,
}

const fn default_true() -> bool {
    true
}
const fn default_task_filter() -> TaskFilter {
    TaskFilter::All
}
const fn default_sidebar_view() -> SidebarView {
    SidebarView::Lists
}
const fn default_logbook_filter() -> LogbookDateFilter {
    LogbookDateFilter::All
}
const fn default_sidebar_pct() -> u8 {
    view_prefs::DEFAULT_SIDEBAR_PCT
}
const fn default_info_pct() -> u8 {
    view_prefs::DEFAULT_INFO_PCT
}

impl Default for WorkspaceState {
    fn default() -> Self {
        Self {
            collapsed_areas: Vec::new(),
            task_filter: default_task_filter(),
            sidebar_view: default_sidebar_view(),
            selected_column: 0,
            logbook_filter: default_logbook_filter(),
            sidebar_pct: default_sidebar_pct(),
            info_pct: default_info_pct(),
            view_before_trash: None,
            gtd_status_grouped: false,
            focus_area_id: None,
            attach_last_dir: None,
            forecast_show_repeats: true,
            last_slot_plan_id: None,
        }
    }
}

// ---------------------------------------------------------------------------
// File I/O
// ---------------------------------------------------------------------------

const CONFIG_FILE: &str = "config.json";
const WORKSPACE_FILE: &str = "workspace.json";

pub(crate) fn load_config(data_dir: &Path) -> AppConfig {
    let path = data_dir.join(CONFIG_FILE);
    match std::fs::read_to_string(&path) {
        Ok(contents) => serde_json::from_str(&contents).unwrap_or_else(|e| {
            log::warn!("Failed to parse config {}: {e}", path.display());
            AppConfig::default()
        }),
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                log::warn!("Failed to read config {}: {e}", path.display());
            }
            AppConfig::default()
        }
    }
}

/// Change the stored preferences; those `change` leaves alone stay as they are.
pub(crate) fn update_config(data_dir: &Path, change: impl FnOnce(&mut AppConfig)) -> Result<()> {
    let _held = FileLock::of_data(data_dir).hold()?;
    let mut config = load_config(data_dir);
    change(&mut config);
    save(data_dir, CONFIG_FILE, &config)
}

fn save(data_dir: &Path, name: &str, value: &impl Serialize) -> Result<()> {
    let path = data_dir.join(name);
    let json = serde_json::to_string_pretty(value)
        .with_context(|| format!("Failed to serialize {}", path.display()))?;
    ensure_private_dir(data_dir)?;
    rewrite_private_file(&path, json)
}

pub(crate) fn load_workspace(data_dir: &Path) -> WorkspaceState {
    let path = data_dir.join(WORKSPACE_FILE);
    match std::fs::read_to_string(&path) {
        Ok(contents) => serde_json::from_str(&contents).unwrap_or_else(|e| {
            log::warn!("Failed to parse workspace state {}: {e}", path.display());
            WorkspaceState::default()
        }),
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                log::warn!("Failed to read workspace state {}: {e}", path.display());
            }
            WorkspaceState::default()
        }
    }
}

/// Store what is different in `state` from `last`, which this window loaded or
/// saved before.
pub(crate) fn save_workspace(
    data_dir: &Path,
    last: &WorkspaceState,
    state: &WorkspaceState,
) -> Result<()> {
    let _held = FileLock::of_data(data_dir).hold()?;
    let stored = load_workspace(data_dir);
    let merged = crate::own_changes::apply(last, state, &stored, &[])?;
    save(data_dir, WORKSPACE_FILE, &merged)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    // ── AppConfig ────────────────────────────────────────────────────────

    #[test]
    fn app_config_default_uses_default_theme() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.theme_id, crate::theme::DEFAULT_THEME_ID);
        assert_eq!(cfg.startup_view, "inbox");
    }

    #[test]
    fn load_config_returns_default_when_file_absent() {
        let dir = TempDir::new().unwrap();
        let cfg = load_config(dir.path());
        assert_eq!(cfg.theme_id, AppConfig::default().theme_id);
    }

    #[test]
    fn load_config_returns_default_when_file_corrupt() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), "not json").unwrap();
        let cfg = load_config(dir.path());
        assert_eq!(cfg.startup_view, "inbox");
    }

    #[test]
    fn save_then_load_config_roundtrip() {
        let dir = TempDir::new().unwrap();
        let cfg = AppConfig {
            theme_id: "kanagawa-wave".into(),
            startup_view: "today".into(),
            first_run_completed: true,
            undo_max_steps: 10,
            trash_retention_days: 30,
            due_date_display: crate::core::view_prefs::DueDateDisplay::default(),
            auto_logbook: false,
            auto_logbook_days: 7,
        };
        update_config(dir.path(), |stored| *stored = cfg.clone()).unwrap();
        let loaded = load_config(dir.path());
        assert_eq!(loaded.theme_id, "kanagawa-wave");
        assert_eq!(loaded.startup_view, "today");
        assert!(loaded.first_run_completed);
    }

    #[test]
    fn first_run_completed_defaults_to_false() {
        assert!(!AppConfig::default().first_run_completed);
    }

    #[test]
    fn legacy_config_without_first_run_field_loads_as_first_run() {
        let dir = TempDir::new().unwrap();
        std::fs::write(
            dir.path().join(CONFIG_FILE),
            r#"{"theme_id":"catppuccin-mocha","startup_view":"inbox"}"#,
        )
        .unwrap();
        let cfg = load_config(dir.path());
        assert!(
            !cfg.first_run_completed,
            "missing field should fall back to false so user sees welcome"
        );
    }

    #[test]
    fn undo_max_steps_defaults_when_absent() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), r#"{"theme_id":"x"}"#).unwrap();
        let cfg = load_config(dir.path());
        assert_eq!(cfg.undo_max_steps, crate::undo::DEFAULT_MAX_STEPS);
    }

    #[test]
    fn undo_max_steps_roundtrips() {
        let dir = TempDir::new().unwrap();
        let cfg = AppConfig {
            undo_max_steps: 15,
            trash_retention_days: 30,
            ..Default::default()
        };
        update_config(dir.path(), |stored| *stored = cfg.clone()).unwrap();
        assert_eq!(load_config(dir.path()).undo_max_steps, 15);
    }

    #[test]
    fn trash_retention_days_defaults_to_30_and_roundtrips() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), r#"{"theme_id":"x"}"#).unwrap();
        assert_eq!(load_config(dir.path()).trash_retention_days, 30);

        let cfg = AppConfig {
            trash_retention_days: 14,
            ..Default::default()
        };
        update_config(dir.path(), |stored| *stored = cfg.clone()).unwrap();
        assert_eq!(load_config(dir.path()).trash_retention_days, 14);
    }

    #[test]
    fn due_date_display_defaults_to_relative_and_roundtrips() {
        use crate::core::view_prefs::DueDateDisplay;
        let dir = tempfile::TempDir::new().unwrap();
        assert_eq!(
            load_config(dir.path()).due_date_display,
            DueDateDisplay::Relative
        );
        std::fs::write(
            dir.path().join("config.json"),
            r#"{"due_date_display": "absolute"}"#,
        )
        .unwrap();
        assert_eq!(
            load_config(dir.path()).due_date_display,
            DueDateDisplay::Absolute
        );
    }

    #[test]
    fn auto_logbook_is_off_by_default_with_seven_days() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), r#"{"theme_id":"x"}"#).unwrap();
        let cfg = load_config(dir.path());
        assert!(!cfg.auto_logbook);
        assert_eq!(cfg.auto_logbook_days, 7);
        assert!(!AppConfig::default().auto_logbook);
        assert_eq!(AppConfig::default().auto_logbook_days, 7);
    }

    #[test]
    fn auto_logbook_days_are_rounded_clamped_and_parsed_leniently() {
        let dir = TempDir::new().unwrap();
        for (raw, want) in [
            ("0", 1),
            ("-4", 1),
            ("1000", 365),
            ("7.6", 8),
            (r#""14""#, 14),
            (r#"" 3 ""#, 3),
            ("null", 7),
            ("true", 7),
            (r#""soon""#, 7),
        ] {
            std::fs::write(
                dir.path().join(CONFIG_FILE),
                format!(r#"{{"theme_id":"kept","auto_logbook":true,"auto_logbook_days":{raw}}}"#),
            )
            .unwrap();
            let cfg = load_config(dir.path());
            assert_eq!(cfg.auto_logbook_days, want, "auto_logbook_days = {raw}");
            // A bad value never resets the rest of the file.
            assert_eq!(cfg.theme_id, "kept", "auto_logbook_days = {raw}");
            assert!(cfg.auto_logbook, "auto_logbook_days = {raw}");
        }
    }

    #[test]
    fn auto_logbook_roundtrips() {
        let dir = TempDir::new().unwrap();
        let cfg = AppConfig {
            auto_logbook: true,
            auto_logbook_days: 30,
            ..Default::default()
        };
        update_config(dir.path(), |stored| *stored = cfg.clone()).unwrap();
        let loaded = load_config(dir.path());
        assert!(loaded.auto_logbook);
        assert_eq!(loaded.auto_logbook_days, 30);
    }

    #[test]
    fn load_config_supplies_defaults_for_missing_fields() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), r#"{"theme_id":"only-this"}"#).unwrap();
        let cfg = load_config(dir.path());
        assert_eq!(cfg.theme_id, "only-this");
        assert_eq!(cfg.startup_view, "inbox"); // fell back
    }

    // ── WorkspaceState ───────────────────────────────────────────────────

    #[test]
    fn workspace_state_defaults() {
        let ws = WorkspaceState::default();
        assert!(ws.collapsed_areas.is_empty());
        assert_eq!(ws.task_filter, TaskFilter::All);
        assert_eq!(ws.sidebar_view, SidebarView::Lists);
        assert_eq!(ws.selected_column, 0);
        assert_eq!(ws.logbook_filter, LogbookDateFilter::All);
    }

    #[test]
    fn load_workspace_returns_default_when_file_absent() {
        let dir = TempDir::new().unwrap();
        let ws = load_workspace(dir.path());
        assert_eq!(ws.task_filter, TaskFilter::All);
    }

    #[test]
    fn load_workspace_returns_default_when_file_corrupt() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join(WORKSPACE_FILE), "{").unwrap();
        let ws = load_workspace(dir.path());
        assert_eq!(ws.sidebar_view, SidebarView::Lists);
    }

    #[test]
    fn workspace_without_focus_field_loads_unfocused() {
        let dir = TempDir::new().unwrap();
        std::fs::write(
            dir.path().join("workspace.json"),
            r#"{"collapsed_areas": []}"#,
        )
        .unwrap();
        assert!(load_workspace(dir.path()).focus_area_id.is_none());
        assert!(load_workspace(dir.path()).attach_last_dir.is_none());
        assert!(load_workspace(dir.path()).last_slot_plan_id.is_none());
    }

    #[test]
    fn save_then_load_workspace_roundtrip() {
        let dir = TempDir::new().unwrap();
        let ws = WorkspaceState {
            collapsed_areas: vec!["area-1".into(), "area-2".into()],
            task_filter: TaskFilter::Available,
            sidebar_view: SidebarView::Forecast,
            selected_column: 1,
            logbook_filter: LogbookDateFilter::ThisWeek,
            sidebar_pct: 25,
            info_pct: 30,
            view_before_trash: Some(ViewBeforeTrash {
                view: SidebarView::Lists,
                item: Some("project:p1".into()),
            }),
            gtd_status_grouped: true,
            focus_area_id: Some("area-2".into()),
            attach_last_dir: Some("~/receipts/".into()),
            forecast_show_repeats: false,
            last_slot_plan_id: Some("plan-1".into()),
        };
        save_workspace(dir.path(), &WorkspaceState::default(), &ws).unwrap();
        let loaded = load_workspace(dir.path());
        assert_eq!(loaded.collapsed_areas, vec!["area-1", "area-2"]);
        assert_eq!(loaded.focus_area_id.as_deref(), Some("area-2"));
        assert_eq!(loaded.attach_last_dir.as_deref(), Some("~/receipts/"));
        assert_eq!(loaded.last_slot_plan_id.as_deref(), Some("plan-1"));
        assert_eq!(loaded.task_filter, TaskFilter::Available);
        assert_eq!(loaded.sidebar_view, SidebarView::Forecast);
        assert_eq!(loaded.selected_column, 1);
        assert_eq!(loaded.logbook_filter, LogbookDateFilter::ThisWeek);
        assert_eq!(loaded.sidebar_pct, 25);
        assert_eq!(loaded.info_pct, 30);
        assert_eq!(loaded.view_before_trash, ws.view_before_trash);
        assert!(
            loaded.gtd_status_grouped,
            "the grouping switch is remembered"
        );
        let old: WorkspaceState = serde_json::from_str(r#"{"sidebar_view":"lists"}"#).unwrap();
        assert!(!old.gtd_status_grouped, "absent = off");
        assert!(
            !loaded.forecast_show_repeats,
            "hidden repeats are remembered"
        );
        assert!(old.forecast_show_repeats, "absent = shown");
        assert!(WorkspaceState::default().forecast_show_repeats);
    }

    #[test]
    fn workspace_pct_defaults_when_absent() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join(WORKSPACE_FILE), r"{}").unwrap();
        let ws = load_workspace(dir.path());
        assert_eq!(ws.sidebar_pct, view_prefs::DEFAULT_SIDEBAR_PCT);
        assert_eq!(ws.info_pct, view_prefs::DEFAULT_INFO_PCT);
    }

    #[test]
    fn load_workspace_supplies_defaults_for_missing_fields() {
        let dir = TempDir::new().unwrap();
        std::fs::write(
            dir.path().join(WORKSPACE_FILE),
            r#"{"collapsed_areas": ["x"]}"#,
        )
        .unwrap();
        let ws = load_workspace(dir.path());
        assert_eq!(ws.collapsed_areas, vec!["x"]);
        assert_eq!(ws.task_filter, TaskFilter::All);
        assert_eq!(ws.sidebar_view, SidebarView::Lists);
        assert_eq!(ws.logbook_filter, LogbookDateFilter::All);
    }

    #[test]
    fn load_workspace_accepts_legacy_string_values() {
        let dir = TempDir::new().unwrap();
        std::fs::write(
            dir.path().join(WORKSPACE_FILE),
            r#"{
                "collapsed_areas": ["legacy"],
                "task_filter": "other_people",
                "sidebar_view": "logbook",
                "selected_column": 2,
                "logbook_filter": "last_year"
            }"#,
        )
        .unwrap();
        let ws = load_workspace(dir.path());
        assert_eq!(ws.collapsed_areas, vec!["legacy"]);
        assert_eq!(ws.task_filter, TaskFilter::OtherPeople);
        assert_eq!(ws.sidebar_view, SidebarView::Logbook);
        assert_eq!(ws.selected_column, 2);
        assert_eq!(ws.logbook_filter, LogbookDateFilter::LastYear);
    }

    #[test]
    fn save_overwrites_existing_file() {
        let dir = TempDir::new().unwrap();
        update_config(dir.path(), |stored| {
            *stored = AppConfig {
                theme_id: "first".into(),
                startup_view: "a".into(),
                first_run_completed: false,
                undo_max_steps: 10,
                trash_retention_days: 30,
                due_date_display: crate::core::view_prefs::DueDateDisplay::default(),
                auto_logbook: false,
                auto_logbook_days: 7,
            };
        })
        .unwrap();
        update_config(dir.path(), |stored| {
            *stored = AppConfig {
                theme_id: "second".into(),
                startup_view: "b".into(),
                first_run_completed: true,
                undo_max_steps: 10,
                trash_retention_days: 30,
                due_date_display: crate::core::view_prefs::DueDateDisplay::default(),
                auto_logbook: false,
                auto_logbook_days: 7,
            };
        })
        .unwrap();
        let cfg = load_config(dir.path());
        assert_eq!(cfg.theme_id, "second");
        assert!(cfg.first_run_completed);
    }
}

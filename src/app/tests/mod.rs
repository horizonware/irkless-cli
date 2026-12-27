//! `App` tests: construction and workspace persistence here; behaviour
//! that spans several modules (views, sidebar, data) in the submodules.

mod logged_projects;
mod outside_text;
mod snapshots;
mod someday_projects;

use super::*;
use crate::config;
use crate::core::workspace::WorkspaceData;
use tempfile::TempDir;

#[test]
fn new_with_profile_accepts_named_workspace_data() {
    let workspace = WorkspaceData {
        areas: Vec::new(),
        projects: Vec::new(),
        tasks: Vec::new(),
        tags: Vec::new(),
        plans: Vec::new(),
    };

    let app = App::new_with_profile(workspace, None, ProfileUiState::mock(), SyncStatus::Mock);

    assert_eq!(app.profile.slug, "mock");
    assert!(matches!(app.sync.status, SyncStatus::Mock));
    assert!(app.data.tasks.is_empty());
}

fn test_collection(id: &str, name: &str, sort_order: i64) -> crate::models::Collection {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "name": name,
        "sortOrder": sort_order,
    }))
    .unwrap()
}

#[test]
fn build_collections_sidebar_sorts_by_sort_order_then_name() {
    let items = App::build_collections_sidebar(&[
        test_collection("b", "Beta", 2),
        test_collection("a", "alpha", 2),
        test_collection("z", "Zulu", 1),
    ]);
    assert_eq!(
        items,
        vec![
            SidebarItem::Collection("z".to_string()),
            SidebarItem::Collection("a".to_string()),
            SidebarItem::Collection("b".to_string()),
        ]
    );
}

#[test]
fn save_config_preserves_non_theme_preferences() {
    let dir = TempDir::new().unwrap();
    config::save_config(
        dir.path(),
        &config::AppConfig {
            theme_id: crate::theme::DEFAULT_THEME_ID.to_string(),
            startup_view: "today".to_string(),
            first_run_completed: true,
            undo_max_steps: 15,
            trash_retention_days: 30,
            due_date_display: crate::core::view_prefs::DueDateDisplay::default(),
            auto_logbook: true,
            auto_logbook_days: 14,
        },
    );

    let workspace = WorkspaceData {
        areas: Vec::new(),
        projects: Vec::new(),
        tasks: Vec::new(),
        tags: Vec::new(),
        plans: Vec::new(),
    };
    let mut app = App::new_with_profile(
        workspace,
        Some(dir.path().to_path_buf()),
        ProfileUiState::mock(),
        SyncStatus::Mock,
    );
    app.current_theme = crate::theme::get_theme("catppuccin-macchiato");

    app.save_config();

    let cfg = config::load_config(dir.path());
    assert_eq!(cfg.theme_id, "catppuccin-macchiato");
    assert_eq!(cfg.startup_view, "today");
    assert!(cfg.first_run_completed);
    assert_eq!(cfg.undo_max_steps, 15);
    assert!(cfg.auto_logbook);
    assert_eq!(cfg.auto_logbook_days, 14);
}

use super::*;
use crate::models::{Area, Project};
use ratatui::crossterm::event::KeyCode;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::from(code)
}

/// An app with one area, one project inside it, and one tag.
fn app() -> App {
    let area = Area {
        id: "area-1".to_string(),
        name: "Household".to_string(),
        ..Area::default()
    };
    let project = Project {
        id: "proj-1".to_string(),
        name: "Roof".to_string(),
        area_id: Some("area-1".to_string()),
        ..Project::default()
    };
    let tag = Tag {
        id: "tag-1".to_string(),
        name: "home".to_string(),
        ..Tag::default()
    };
    App::new(vec![area], vec![project], vec![], vec![tag], None)
}

/// A finished project — completed awaiting the sweep, or logged — is no
/// `@` destination (web `capture-destination`).
#[test]
fn finished_projects_are_not_capture_destinations() {
    let mut app = app();
    for (id, logged) in [("done", false), ("logged", true)] {
        app.data.projects.push(Project {
            id: id.to_string(),
            name: id.to_string(),
            is_completed: true,
            is_logged: logged,
            ..Project::default()
        });
    }
    let (_, items) = app.capture_targets();
    let projects: Vec<&SidebarItem> = items
        .iter()
        .filter(|i| matches!(i, SidebarItem::Project(_)))
        .collect();
    assert_eq!(projects, [&SidebarItem::Project("proj-1".to_string())]);
}

/// Open capture and type `line` through the real key path.
fn capture(line: &str) -> App {
    let mut app = app();
    app.handle_key(key(KeyCode::Char('n')));
    for ch in line.chars() {
        app.handle_key(key(KeyCode::Char(ch)));
    }
    app
}

/// Type the line, press Enter, and return the form the mutation carries.
fn committed(line: &str) -> Option<TaskFormState> {
    let mut app = capture(line);
    app.handle_key(key(KeyCode::Enter));
    match app.take_next_mutation() {
        Some(PendingMutation::CreateTask(form)) => Some(form),
        _ => None,
    }
}

/// Project `Roof` holding parent `p` and its subtasks `c1`, `c2`, with
/// `focus` focused in the project view; `n`, `line`, Enter.
fn capture_on_subtask(parent: serde_json::Value, focus: &str, line: &str) -> TaskFormState {
    let row = |v: serde_json::Value| -> crate::models::Task { serde_json::from_value(v).unwrap() };
    let mut parent_v =
        serde_json::json!({"id": "p", "title": "Fix roof", "projectId": "proj-1", "order": "0|h"});
    for (k, v) in parent.as_object().unwrap() {
        parent_v[k] = v.clone();
    }
    let mut app = app();
    app.replace_tasks(vec![
        row(parent_v),
        row(serde_json::json!({"id": "c1", "title": "c1", "parentId": "p", "projectId": "proj-1", "order": "0|hi"})),
        row(serde_json::json!({"id": "c2", "title": "c2", "parentId": "p", "projectId": "proj-1", "order": "0|hj"})),
    ]);
    app.sidebar.items = vec![SidebarItem::Project("proj-1".into())];
    app.sidebar.index = 0;
    app.selected_column = 1;
    app.filters.status = crate::app::TaskFilter::All;
    let at = app
        .get_grouped_tasks()
        .iter()
        .position(|i| matches!(i, crate::app::DisplayItem::Task(t) if t.id == focus))
        .expect("focus row");
    app.task_list.state.select(Some(at));
    app.handle_key(key(KeyCode::Char('n')));
    for ch in line.chars() {
        app.handle_key(key(KeyCode::Char(ch)));
    }
    app.handle_key(key(KeyCode::Enter));
    match app.take_next_mutation() {
        Some(PendingMutation::CreateTask(form)) => form,
        _ => panic!("no task created"),
    }
}

#[test]
fn n_on_a_subtask_binds_the_capture_to_its_next_sibling() {
    let form = capture_on_subtask(serde_json::json!({}), "c1", "Buy screws");
    assert_eq!(form.sibling_of.as_deref(), Some("c1"));
    // An explicit destination wins over the binding.
    let form = capture_on_subtask(serde_json::json!({}), "c1", "Buy screws @@");
    assert!(form.sibling_of.is_none());
}

#[test]
fn n_under_a_logged_header_or_recurring_parent_is_an_ordinary_capture() {
    for parent in [
        serde_json::json!({"isRecurring": true}),
        serde_json::json!({"isTemplate": true}),
    ] {
        let form = capture_on_subtask(parent, "c1", "x");
        assert!(form.sibling_of.is_none());
    }
    let host = |v: serde_json::Value| {
        crate::core::subtasks::can_host_sibling(&serde_json::from_value(v).unwrap())
    };
    assert!(!host(
        serde_json::json!({"id": "p", "title": "p", "isLogged": true})
    ));
    assert!(!host(
        serde_json::json!({"id": "p", "title": "p", "type": "header"})
    ));
}

#[test]
fn n_opens_capture_rather_than_the_task_form() {
    let app = capture("");
    assert!(matches!(app.input_mode, InputMode::Capture));
    assert!(app.modals.capture.is_some());
    assert!(app.modals.task_form.is_none());
}

#[test]
fn a_bare_line_commits_its_title() {
    let form = committed("call the plumber").expect("a task");
    assert_eq!(form.title, "call the plumber");
    assert!(form.selected_tags.is_empty());
    assert_eq!(form.defer_until, "");
    assert_eq!(form.due_by, "");
    assert_eq!(form.gtd, None);
}

#[test]
fn a_full_line_reaches_the_form_intact() {
    let form = committed("fix boiler #home @Roof @someday tomorrow (call first)").expect("a task");
    assert_eq!(form.title, "fix boiler");
    assert_eq!(
        form.selected_tags
            .iter()
            .map(|tag| tag.name.as_str())
            .collect::<Vec<_>>(),
        vec!["home"]
    );
    assert_eq!(
        form.selected_tags.first().map(|tag| tag.id.as_str()),
        Some("tag-1")
    );
    assert_eq!(
        form.location,
        Some(SidebarItem::Project("proj-1".to_string()))
    );
    assert_eq!(form.gtd, Some(GtdStatus::Someday));
    assert_eq!(
        form.due_by,
        crate::core::nl_date::to_iso(Utc::now().date_naive().succ_opt().expect("tomorrow"))
    );
    let notes: String = form.notes_state.lines.flatten(&Some('\n')).iter().collect();
    assert_eq!(notes, "call first");
}

/// The whole point of composing a location with a GTD box: the project has
/// to survive being filed to Someday/Maybe.
#[test]
fn a_project_and_a_gtd_box_both_reach_the_form() {
    let form = committed("re-tile @Roof @someday").expect("a task");
    assert_eq!(
        form.location,
        Some(SidebarItem::Project("proj-1".to_string()))
    );
    assert_eq!(form.gtd, Some(GtdStatus::Someday));
}

#[test]
fn double_at_files_to_the_inbox() {
    let form = committed("random thought @@").expect("a task");
    assert_eq!(form.location, Some(SidebarItem::Inbox));
}

/// On a UK Mac layout `#` arrives as `'3'` with ALT. Without the
/// normalisation the line grows a bare `3`, no picker opens, and the tag
/// is silently lost — which is exactly what was reported.
#[test]
fn opt_3_types_a_hash_on_a_mac_layout() {
    let mut app = app();
    app.handle_key(key(KeyCode::Char('n')));
    for ch in "fix boiler ".chars() {
        app.handle_key(key(KeyCode::Char(ch)));
    }
    app.handle_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::ALT));
    for ch in "home".chars() {
        app.handle_key(key(KeyCode::Char(ch)));
    }
    let state = app.modals.capture.as_ref().expect("still open");
    assert_eq!(state.line, "fix boiler #home");
    assert_eq!(state.parsed.tags, vec![TagRef::Existing(0)]);
    assert_eq!(state.parsed.title, "fix boiler");
}

/// A plain `3` must still be a `3` — the mapping is ALT-only.
#[test]
fn a_bare_3_is_still_a_3() {
    let app = capture("buy 3 apples");
    let state = app.modals.capture.as_ref().expect("still open");
    assert_eq!(state.line, "buy 3 apples");
    assert!(state.parsed.tags.is_empty());
}

#[test]
fn an_unmatched_tag_is_minted_at_commit() {
    let form = committed("fix boiler #roofing").expect("a task");
    let tag = form.selected_tags.first().expect("a tag");
    assert_eq!(tag.name, "roofing");
    assert_ne!(tag.id, "tag-1", "a new tag must not reuse an existing id");
    assert!(!tag.id.is_empty());
}

/// Decision 6: an abandoned capture leaves nothing behind — no task, and
/// no orphan tag for a name that was never committed.
#[test]
fn esc_creates_nothing_at_all() {
    let mut app = capture("fix boiler #roofing tomorrow");
    app.handle_key(key(KeyCode::Esc));
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert!(app.modals.capture.is_none());
    assert!(app.take_next_mutation().is_none());
    assert!(
        app.data.tags.iter().all(|tag| tag.name != "roofing"),
        "Esc must not create the tag"
    );
}

#[test]
fn a_line_with_no_title_creates_nothing() {
    for line in ["", "   ", "#home @@"] {
        let mut app = capture(line);
        app.handle_key(key(KeyCode::Enter));
        assert!(
            app.take_next_mutation().is_none(),
            "{line:?} should create nothing"
        );
        assert!(matches!(app.input_mode, InputMode::Normal));
    }
}

#[test]
fn a_partial_target_completes_from_the_picker() {
    let mut app = capture("order parts @Ro");
    assert!(
        app.modals
            .capture
            .as_ref()
            .and_then(|state| state.picker.as_ref())
            .is_some_and(|picker| picker.matches.contains(&"Roof".to_string())),
        "the picker should offer Roof"
    );
    app.handle_key(key(KeyCode::Tab));
    let line = app
        .modals
        .capture
        .as_ref()
        .map(|state| state.line.clone())
        .expect("still open");
    assert_eq!(line, "order parts @Roof ");
}

#[test]
fn a_partial_tag_completes_from_the_picker() {
    let mut app = capture("fix boiler #ho");
    app.handle_key(key(KeyCode::Tab));
    app.handle_key(key(KeyCode::Enter));
    let Some(PendingMutation::CreateTask(form)) = app.take_next_mutation() else {
        panic!("expected a task")
    };
    assert_eq!(form.title, "fix boiler");
    assert_eq!(
        form.selected_tags.first().map(|tag| tag.id.as_str()),
        Some("tag-1")
    );
}

/// A name typed out in full is not a suggestion to accept — the picker
/// must get out of the way so Enter adds the task.
#[test]
fn a_complete_name_closes_the_picker() {
    for line in ["re-tile @Roof", "re-tile @someday", "fix #home"] {
        let app = capture(line);
        let picker_open = app
            .modals
            .capture
            .as_ref()
            .is_some_and(|state| state.picker.is_some());
        assert!(!picker_open, "{line:?} should leave no picker open");
    }
}

/// Esc with the picker open closes only the picker — the line survives.
#[test]
fn esc_dismisses_the_picker_before_the_capture() {
    let mut app = capture("fix boiler #ho");
    app.handle_key(key(KeyCode::Esc));
    assert!(matches!(app.input_mode, InputMode::Capture));
    let state = app.modals.capture.as_ref().expect("still open");
    assert!(state.picker.is_none());
    assert_eq!(state.line, "fix boiler #ho");
}

#[test]
fn backspace_reparses_the_line() {
    let mut app = capture("submit report fri");
    assert!(
        app.modals
            .capture
            .as_ref()
            .is_some_and(|state| state.parsed.due.is_some()),
        "fri should resolve while typed"
    );
    for _ in 0..3 {
        app.handle_key(key(KeyCode::Backspace));
    }
    let state = app.modals.capture.as_ref().expect("still open");
    assert_eq!(state.parsed.due, None);
    assert_eq!(state.parsed.title, "submit report");
}

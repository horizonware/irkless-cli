use super::*;
use crate::app::{
    CalendarTarget, CreateEntityField, CreateEntityState, QuickAddField, QuickAddState,
    SearchResult, TaskFormField,
};
use crate::models::{Area, Project};
use chrono::NaiveDate;

fn area(id: &str, order: &str) -> Area {
    Area {
        id: id.to_string(),
        name: id.to_string(),
        order: Some(order.to_string()),
        ..Area::default()
    }
}

fn project(id: &str, area_id: Option<&str>, order: &str) -> Project {
    Project {
        id: id.to_string(),
        name: id.to_string(),
        area_id: area_id.map(str::to_string),
        order: Some(order.to_string()),
        ..Project::default()
    }
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[test]
fn enter_on_parent_task_toggles_subtask_fold() {
    let task = |v: serde_json::Value| serde_json::from_value::<crate::models::Task>(v).unwrap();
    let tasks = vec![
        task(serde_json::json!({
            "id": "parent", "title": "parent", "isAnytime": true, "order": "0|a"
        })),
        task(serde_json::json!({
            "id": "child", "title": "child", "parentId": "parent", "order": "0|c"
        })),
    ];
    let mut app = App::new(vec![], vec![], tasks, vec![], None);
    app.sidebar.items = vec![crate::app::SidebarItem::Anytime];
    app.sidebar.index = 0;
    app.selected_column = 1;
    let task_count = |app: &App| {
        app.get_grouped_tasks()
            .iter()
            .filter(|i| matches!(i, crate::app::DisplayItem::Task(_)))
            .count()
    };
    let parent_idx = app
        .get_grouped_tasks()
        .iter()
        .position(|i| matches!(i, crate::app::DisplayItem::Task(t) if t.id == "parent"))
        .unwrap();
    app.task_list.state.select(Some(parent_idx));

    app.handle_normal_key(key(KeyCode::Enter));
    assert!(app.task_list.collapsed_subtask_parents.contains("parent"));
    assert_eq!(task_count(&app), 1);

    app.handle_normal_key(key(KeyCode::Enter));
    assert!(app.task_list.collapsed_subtask_parents.is_empty());
    assert_eq!(task_count(&app), 2);
}

/// Spec "Manifest is read-only": in the Logbook, Enter on a logged
/// parent opens (and closes) its manifest instead of folding.
#[test]
fn enter_on_a_logged_parent_toggles_its_logbook_manifest() {
    use crate::app::{DisplayItem, LogbookDateFilter, SidebarItem, SidebarView};
    let task = |v: serde_json::Value| serde_json::from_value::<crate::models::Task>(v).unwrap();
    let done = "2026-09-14T10:00:00+00:00";
    let tasks = vec![
        task(serde_json::json!({
            "id": "parent", "title": "parent", "isCompleted": true, "isLogged": true, "completedAt": done
        })),
        task(serde_json::json!({
            "id": "child", "title": "child", "parentId": "parent", "isCompleted": true,
            "isLogged": true, "completedAt": done
        })),
    ];
    let mut app = App::new(vec![], vec![], tasks, vec![], None);
    app.sidebar.view = SidebarView::Logbook;
    app.sidebar.items = vec![SidebarItem::LogbookFilter(
        LogbookDateFilter::All,
        "All".to_string(),
        2,
    )];
    app.sidebar.index = 0;
    app.selected_column = 1;
    let parent_idx = app
        .get_grouped_tasks()
        .iter()
        .position(|i| matches!(i, DisplayItem::Task(t) if t.id == "parent"))
        .unwrap();
    app.task_list.state.select(Some(parent_idx));
    let manifest_rows = |app: &App| {
        app.get_grouped_tasks()
            .iter()
            .filter(|i| matches!(i, DisplayItem::Hint(h) if h.contains("child")))
            .count()
    };
    assert_eq!(
        manifest_rows(&app),
        0,
        "closed by default; cascaded child has no row"
    );

    app.handle_normal_key(key(KeyCode::Enter));
    assert_eq!(manifest_rows(&app), 1);
    assert!(app.task_list.collapsed_subtask_parents.is_empty());

    app.handle_normal_key(key(KeyCode::Enter));
    assert_eq!(manifest_rows(&app), 0);
}

#[test]
fn task_form_tab_order_matches_rendered_two_column_layout() {
    let order = [
        TaskFormField::Title,
        TaskFormField::Tags,
        TaskFormField::Notes,
        TaskFormField::Location,
        TaskFormField::DeferUntil,
        TaskFormField::DueBy,
        TaskFormField::Flagged,
        TaskFormField::Today,
        TaskFormField::Independent,
        TaskFormField::FollowUp,
        TaskFormField::Repeat,
    ];

    for window in order.windows(2) {
        assert_eq!(next_task_form_field(window[0]), window[1]);
        assert_eq!(previous_task_form_field(window[1]), window[0]);
    }
    assert_eq!(
        next_task_form_field(TaskFormField::Repeat),
        TaskFormField::Title
    );
    assert_eq!(
        previous_task_form_field(TaskFormField::Title),
        TaskFormField::Repeat
    );
}

#[test]
fn filtered_location_indices_match_name_and_area_case_insensitively() {
    let move_items = vec![
        MoveTarget::Inbox,
        MoveTarget::NoProject,
        MoveTarget::Area("a1".to_string(), "Work".to_string()),
        MoveTarget::Project(
            "p1".to_string(),
            "Roadmap".to_string(),
            Some("Work".to_string()),
        ),
        MoveTarget::Project(
            "p2".to_string(),
            "Garden".to_string(),
            Some("Home".to_string()),
        ),
    ];

    assert_eq!(
        filtered_location_indices(&move_items, ""),
        vec![0, 1, 2, 3, 4]
    );
    assert_eq!(filtered_location_indices(&move_items, "work"), vec![2, 3]);
    assert_eq!(filtered_location_indices(&move_items, "ROAD"), vec![3]);
    assert_eq!(
        filtered_location_indices(&move_items, "missing"),
        Vec::<usize>::new()
    );
}

#[test]
fn quick_add_location_picker_filters_and_selects_location() {
    let mut app = App::new(
        vec![area("a1", "0|100")],
        vec![project("p1", Some("a1"), "0|200")],
        vec![],
        vec![],
        None,
    );
    app.build_location_items();
    app.modals.quick_add = Some(QuickAddState {
        lines: vec![String::new()],
        cursor_line: 0,
        cursor_col: 0,
        location: None,
        active_field: QuickAddField::Text,
        show_location_picker: true,
        location_search: String::new(),
        location_filtered: (0..app.move_modal.items.len()).collect(),
        location_selected: 0,
    });
    app.input_mode = InputMode::QuickAdd;

    app.handle_quick_add_key(key(KeyCode::Char('a')));
    let qa = app
        .modals
        .quick_add
        .as_ref()
        .expect("quick add remains open");
    assert_eq!(qa.location_search, "a");
    assert_eq!(qa.location_filtered.len(), 2);

    app.handle_quick_add_key(key(KeyCode::Enter));
    let qa = app
        .modals
        .quick_add
        .as_ref()
        .expect("quick add remains open");
    assert_eq!(qa.location, Some(SidebarItem::Area("a1".to_string())));
    assert!(!qa.show_location_picker);
    assert!(qa.active_field == QuickAddField::Text);
}

#[test]
fn task_form_calendar_overlay_sets_due_date() {
    let mut app = App::new(vec![], vec![], vec![], vec![], None);
    app.open_create_task_modal();
    let form = app.modals.task_form.as_mut().expect("task form opened");
    form.show_calendar = true;
    form.calendar_target = CalendarTarget::Due;
    form.calendar_date = NaiveDate::from_ymd_opt(2026, 5, 20).unwrap();

    app.handle_create_task_key(key(KeyCode::Enter));

    let form = app
        .modals
        .task_form
        .as_ref()
        .expect("task form remains open");
    assert_eq!(form.due_by, "2026-05-20");
    assert_eq!(form.due_cursor, "2026-05-20".len());
    assert!(!form.show_calendar);
}

#[test]
fn task_form_location_picker_filters_and_selects_location() {
    let mut app = App::new(
        vec![area("a1", "0|100")],
        vec![project("p1", Some("a1"), "0|200")],
        vec![],
        vec![],
        None,
    );
    app.open_create_task_modal();
    let form = app.modals.task_form.as_mut().expect("task form opened");
    form.show_location_picker = true;
    form.location_filtered = (0..app.move_modal.items.len()).collect();
    form.location_selected = 0;

    app.handle_create_task_key(key(KeyCode::Char('a')));
    let form = app
        .modals
        .task_form
        .as_ref()
        .expect("task form remains open");
    assert_eq!(form.location_search, "a");
    assert_eq!(form.location_filtered.len(), 2);

    app.handle_create_task_key(key(KeyCode::Enter));
    let form = app
        .modals
        .task_form
        .as_ref()
        .expect("task form remains open");
    assert_eq!(form.location, Some(SidebarItem::Area("a1".to_string())));
    assert!(!form.show_location_picker);
}

#[test]
fn create_entity_key_routes_name_and_position_fields() {
    let mut app = App::new(vec![], vec![], vec![], vec![], None);
    app.input_mode = InputMode::CreateArea;
    app.modals.create_entity = Some(CreateEntityState {
        anchor: None,
        name: String::new(),
        name_cursor: 0,
        active_field: CreateEntityField::Name,
        options: vec![
            ("__top__".to_string(), "Top".to_string()),
            ("a1".to_string(), "After A".to_string()),
        ],
        selected_option: 0,
    });

    app.handle_create_entity_key(key(KeyCode::Char('X')));
    app.handle_create_entity_key(key(KeyCode::Enter));
    let form = app
        .modals
        .create_entity
        .as_ref()
        .expect("create entity remains open");
    assert_eq!(form.name, "X");
    assert!(form.active_field == CreateEntityField::Position);

    app.handle_create_entity_key(key(KeyCode::Char('j')));
    assert_eq!(
        app.modals
            .create_entity
            .as_ref()
            .expect("create entity remains open")
            .selected_option,
        1
    );
}

#[test]
fn search_key_updates_query_and_escape_returns_to_normal_mode() {
    let mut app = App::new(vec![], vec![], vec![], vec![], None);
    app.input_mode = InputMode::Search;

    app.handle_search_key(key(KeyCode::Char('a')));
    app.handle_search_key(key(KeyCode::Char('b')));
    assert_eq!(app.search.query, "ab");
    assert_eq!(app.search.cursor, 2);

    app.handle_search_key(key(KeyCode::Backspace));
    assert_eq!(app.search.query, "a");
    assert_eq!(app.search.cursor, 1);

    app.handle_search_key(key(KeyCode::Esc));
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert!(app.search.query.is_empty());
}

#[test]
fn search_key_moves_selection_with_down_and_up() {
    let mut app = App::new(vec![], vec![], vec![], vec![], None);
    app.input_mode = InputMode::Search;
    app.search.results = vec![
        SearchResult::View(SidebarItem::Inbox),
        SearchResult::View(SidebarItem::Today),
    ];

    app.handle_search_key(key(KeyCode::Down));
    assert_eq!(app.search.selected, 1);

    app.handle_search_key(key(KeyCode::Down));
    assert_eq!(app.search.selected, 1);

    app.handle_search_key(key(KeyCode::Up));
    assert_eq!(app.search.selected, 0);
}

/// Type `é☕`, step left onto the emoji, delete the `é`, type again — drawing
/// after each step, so both the editing and the cursor rendering meet a
/// multi-byte char under (and before) the cursor.
fn edit_multibyte_and_draw(app: &mut App) {
    use ratatui::{Terminal, backend::TestBackend};
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
    for code in [
        KeyCode::Char('é'),
        KeyCode::Char('☕'),
        KeyCode::Left,
        KeyCode::Backspace,
        KeyCode::Char('ü'),
        KeyCode::Right,
        KeyCode::Left,
    ] {
        app.handle_key(key(code));
        terminal.draw(|f| app.ui(f)).unwrap();
    }
}

#[test]
fn search_edits_multibyte_text_without_panicking() {
    let mut app = App::new(vec![], vec![], vec![], vec![], None);
    app.input_mode = InputMode::Search;
    edit_multibyte_and_draw(&mut app);
    assert_eq!(app.search.query, "ü☕");
    assert_eq!(app.search.cursor, "ü".len());
}

#[test]
fn create_entity_name_edits_multibyte_text_without_panicking() {
    let mut app = App::new(vec![], vec![], vec![], vec![], None);
    app.input_mode = InputMode::CreateArea;
    app.modals.create_entity = Some(CreateEntityState {
        anchor: None,
        name: String::new(),
        name_cursor: 0,
        active_field: CreateEntityField::Name,
        options: vec![("__top__".to_string(), "Top".to_string())],
        selected_option: 0,
    });
    edit_multibyte_and_draw(&mut app);
    let form = app.modals.create_entity.as_ref().unwrap();
    assert_eq!(form.name, "ü☕");
    assert_eq!(form.name_cursor, "ü".len());
}

#[test]
fn collection_form_name_edits_and_draws_multibyte_text() {
    let mut app = App::new(vec![], vec![], vec![], vec![], None);
    app.open_collection_create_form();
    edit_multibyte_and_draw(&mut app);
    let form = app.modals.collection_form.as_ref().unwrap();
    assert_eq!(form.name, "ü☕");
    assert_eq!(form.name_cursor, "ü".len());
}

#[test]
fn enter_on_a_blank_middle_line_submits_without_losing_the_last_line() {
    // "a", then "b" split down so a blank line sits between them.
    let mut app = App::new(vec![], vec![], vec![], vec![], None);
    app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL));
    for code in [
        KeyCode::Char('a'),
        KeyCode::Enter,
        KeyCode::Char('b'),
        KeyCode::Home,
        KeyCode::Enter,
        KeyCode::Up,
    ] {
        app.handle_key(key(code));
    }
    assert_eq!(app.modals.quick_add.as_ref().unwrap().lines, ["a", "", "b"]);
    // "blank line = submit" (the modal's hint): Enter on it submits…
    app.handle_key(key(KeyCode::Enter));
    assert!(matches!(app.input_mode, InputMode::Normal));
    // …dropping that blank line, not the last one.
    match app.take_next_mutation() {
        Some(PendingMutation::QuickAdd(state)) => assert_eq!(state.lines, ["a", "b"]),
        _ => panic!("Quick Add was not submitted"),
    }
}

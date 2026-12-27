//! Area focus (`cli-area-focus`): the key path through `handle_key`, the
//! scope on each view, counts, Review, override and persistence.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tempfile::TempDir;

use crate::app::task_logic::test_support::tag_counts;
use crate::app::{App, DisplayItem, SidebarItem};
use crate::models::{Area, Project, Task};

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn area(id: &str, name: &str) -> Area {
    serde_json::from_value(serde_json::json!({"id": id, "name": name})).unwrap()
}

fn project(id: &str, area_id: Option<&str>) -> Project {
    serde_json::from_value(serde_json::json!({"id": id, "name": id, "areaId": area_id})).unwrap()
}

fn task(id: &str, extra: serde_json::Value) -> Task {
    let mut v = serde_json::json!({"id": id, "title": id});
    for (k, val) in extra.as_object().unwrap() {
        v[k] = val.clone();
    }
    serde_json::from_value(v).unwrap()
}

fn app(dir: Option<std::path::PathBuf>) -> App {
    let tasks = vec![
        task(
            "send",
            serde_json::json!({"areaId": "work", "isInToday": true}),
        ),
        task(
            "mum",
            serde_json::json!({"areaId": "home", "isInToday": true}),
        ),
        task(
            "proj",
            serde_json::json!({"projectId": "p-work", "isInToday": true}),
        ),
        task(
            "later",
            serde_json::json!({"areaId": "home", "isAnytime": true}),
        ),
        task(
            "in-work",
            serde_json::json!({"areaId": "work", "isInInbox": true}),
        ),
        task(
            "in-home",
            serde_json::json!({"areaId": "home", "isInInbox": true}),
        ),
    ];
    App::new(
        vec![area("work", "Work"), area("home", "Home")],
        vec![
            project("p-work", Some("work")),
            project("p-home", Some("home")),
            project("p-none", None),
        ],
        tasks,
        vec![],
        dir,
    )
}

fn select(app: &mut App, item: &SidebarItem) {
    app.sidebar.index = app
        .sidebar
        .items
        .iter()
        .position(|i| i == item)
        .expect("row");
    app.selected_column = 0;
}

fn focus_work(app: &mut App) {
    select(app, &SidebarItem::Area("work".into()));
    app.handle_key(key('z'));
    app.handle_key(key('f'));
}

fn shown(app: &App) -> Vec<String> {
    app.get_grouped_tasks()
        .iter()
        .filter_map(|i| match i {
            DisplayItem::Task(t) => Some(t.id.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn z_f_through_handle_key_focuses_then_clears() {
    let mut app = app(None);
    focus_work(&mut app);
    assert_eq!(app.focus.area_id.as_deref(), Some("work"));
    assert!(!app.chord.z, "chord consumed");
    let rows: Vec<&SidebarItem> = app.sidebar.items.iter().collect();
    assert!(rows.contains(&&SidebarItem::Area("work".into())));
    assert!(rows.contains(&&SidebarItem::Project("p-work".into())));
    assert!(!rows.contains(&&SidebarItem::Area("home".into())));
    assert!(!rows.contains(&&SidebarItem::Project("p-home".into())));
    assert!(
        !rows.contains(&&SidebarItem::Project("p-none".into())),
        "unassigned hidden"
    );
    assert!(rows.contains(&&SidebarItem::Today), "GTD lists stay");

    // `z f` anywhere clears, even off the heading.
    select(&mut app, &SidebarItem::Today);
    app.handle_key(key('z'));
    app.handle_key(key('f'));
    assert_eq!(app.focus.area_id, None);
    assert!(
        app.sidebar
            .items
            .contains(&SidebarItem::Area("home".into()))
    );
}

#[test]
fn z_f_off_an_area_row_does_nothing() {
    let mut app = app(None);
    select(&mut app, &SidebarItem::Today);
    app.handle_key(key('z'));
    app.handle_key(key('f'));
    assert_eq!(app.focus.area_id, None);
    assert!(!app.has_pending_mutations(), "f did not flag a task");
}

#[test]
fn today_is_scoped_inbox_is_not_and_the_header_names_the_area() {
    let mut app = app(None);
    focus_work(&mut app);
    select(&mut app, &SidebarItem::Today);
    let mut today = shown(&app);
    today.sort();
    assert_eq!(today, ["proj", "send"]);
    assert_eq!(app.focus_scope().and(app.focus_area_name()), Some("Work"));

    select(&mut app, &SidebarItem::Inbox);
    let mut inbox = shown(&app);
    inbox.sort();
    assert_eq!(inbox, ["in-home", "in-work"]);
    assert_eq!(app.focus_scope(), None);

    select(&mut app, &SidebarItem::Area("work".into()));
    assert_eq!(app.focus_scope(), None, "area view unscoped");
}

#[test]
fn project_view_is_unscoped() {
    let mut app = app(None);
    focus_work(&mut app);
    // The focused sidebar hides p-home; point the cursor at a project row
    // directly to prove the view itself is not narrowed.
    app.sidebar
        .items
        .push(SidebarItem::Project("p-home".into()));
    app.sidebar.index = app.sidebar.items.len() - 1;
    assert_eq!(app.focus_scope(), None);
}

#[test]
fn anytime_and_logbook_style_views_are_scoped() {
    let mut app = app(None);
    focus_work(&mut app);
    select(&mut app, &SidebarItem::Anytime);
    assert!(shown(&app).is_empty(), "Home's anytime task is hidden");
    app.handle_key(key('z'));
    app.handle_key(key('f'));
    assert_eq!(shown(&app), ["later"]);
}

#[test]
fn show_all_lifts_the_scope_until_the_next_navigation() {
    let mut app = app(None);
    focus_work(&mut app);
    select(&mut app, &SidebarItem::Today);
    app.handle_key(key('A'));
    let mut all = shown(&app);
    all.sort();
    assert_eq!(all, ["mum", "proj", "send"]);

    // Anytime and back to Today, by key.
    app.handle_key(key('j')); // Scheduled
    app.handle_key(key('j')); // Anytime
    app.handle_key(key('k'));
    app.handle_key(key('k'));
    assert_eq!(app.get_current_sidebar_item(), Some(&SidebarItem::Today));
    let mut again = shown(&app);
    again.sort();
    assert_eq!(again, ["proj", "send"]);
}

#[test]
fn counts_are_scoped_but_inbox_is_not() {
    let mut app = app(None);
    focus_work(&mut app);
    assert_eq!(app.gtd_box_counts(|t| t.is_in_today).0, 2);
    assert_eq!(app.inbox_counts().0, 2, "both inbox tasks");
    assert_eq!(app.gtd_box_counts(|t| t.is_anytime).0, 0);
}

#[test]
fn review_lists_only_the_focus_area_projects() {
    let mk = |id: &str, area_id: &str| -> Project {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "areaId": area_id, "reviewInterval": 7
        }))
        .unwrap()
    };
    let projects = vec![mk("a", "work"), mk("b", "home")];
    let ids = |items: Vec<SidebarItem>| -> Vec<String> {
        items
            .into_iter()
            .filter_map(|i| match i {
                SidebarItem::ReviewProject(id) => Some(id),
                _ => None,
            })
            .collect()
    };
    assert_eq!(
        ids(App::build_review_sidebar(&projects, Some("work"))),
        ["a"]
    );
    assert_eq!(ids(App::build_review_sidebar(&projects, None)).len(), 2);
}

#[test]
fn focus_survives_a_restart_and_a_deleted_area_clears_it() {
    let dir = TempDir::new().unwrap();
    {
        let mut a = app(Some(dir.path().to_path_buf()));
        focus_work(&mut a);
    }
    let mut again = app(Some(dir.path().to_path_buf()));
    assert_eq!(again.focus.area_id.as_deref(), Some("work"));
    assert!(
        !again
            .sidebar
            .items
            .contains(&SidebarItem::Area("home".into()))
    );

    // The area disappears in a sync: the next rebuild drops the focus,
    // restores the full sidebar and persists the clearing.
    again.data.areas.retain(|a| a.id != "work");
    again.rebuild_sidebar();
    assert_eq!(again.focus.area_id, None);
    assert!(
        again
            .sidebar
            .items
            .contains(&SidebarItem::Area("home".into()))
    );
    let third = app(Some(dir.path().to_path_buf()));
    assert_eq!(third.focus.area_id, None, "cleared focus persisted");
}

#[test]
fn a_stored_focus_on_a_missing_area_is_dropped_at_load() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("workspace.json"),
        r#"{"focus_area_id": "ghost"}"#,
    )
    .unwrap();
    let a = app(Some(dir.path().to_path_buf()));
    assert_eq!(a.focus.area_id, None);
    assert!(a.sidebar.items.contains(&SidebarItem::Area("home".into())));
}

#[test]
fn tag_view_and_tag_counts_follow_the_focus_area() {
    // IR-25 + `cli-area-focus` *Focus Scopes Task Views*: a Tag view is a
    // task view, and its sidebar badges are scoped like the GTD counts.
    let tag = |id: &str, parent: Option<&str>| -> crate::models::Tag {
        serde_json::from_value(serde_json::json!({"id": id, "name": id, "parentId": parent}))
            .unwrap()
    };
    let tagged = |id: &str, tag_id: &str, place: serde_json::Value| {
        let mut extra = place;
        extra["tags"] = serde_json::json!([{"id": tag_id, "name": tag_id}]);
        task(id, extra)
    };
    let mut app = App::new(
        vec![area("work", "Work"), area("home", "Home")],
        vec![project("p-work", Some("work"))],
        vec![
            tagged("w", "dev", serde_json::json!({"areaId": "work"})),
            tagged("wp", "dev", serde_json::json!({"projectId": "p-work"})),
            tagged("h", "dev", serde_json::json!({"areaId": "home"})),
            tagged("hc", "dev-child", serde_json::json!({"areaId": "home"})),
        ],
        vec![tag("dev", None), tag("dev-child", Some("dev"))],
        None,
    );
    assert_eq!(tag_counts(&app, "dev"), (3, Some(4)), "unfocused: all");

    focus_work(&mut app);
    assert_eq!(tag_counts(&app, "dev"), (2, Some(2)), "Work only");
    assert_eq!(tag_counts(&app, "dev-child"), (0, None));

    app.sidebar.items.push(SidebarItem::Tag("dev".into()));
    select(&mut app, &SidebarItem::Tag("dev".into()));
    let mut ids = shown(&app);
    ids.sort();
    assert_eq!(ids, ["w", "wp"], "the Tag view is scoped too");
}

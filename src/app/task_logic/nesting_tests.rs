//! Tags and trashed rows whose parent links repeat or loop.

use super::test_support::{app_with_tasks, displayed_task_ids, test_task};
use crate::app::{App, SidebarItem, SidebarView, TrashBand};
use crate::models::{Tag, Task};
use serde_json::json;

fn tag(id: &str, name: &str, parent: Option<&str>) -> Tag {
    Tag {
        id: id.to_string(),
        name: name.to_string(),
        parent_id: parent.map(str::to_string),
        ..Tag::default()
    }
}

fn tags_view(tags: Vec<Tag>, tasks: Vec<Task>) -> App {
    let mut app = app_with_tasks(tasks);
    app.data.tags = tags;
    app.sidebar.view = SidebarView::Tags;
    app.rebuild_sidebar();
    app
}

fn tag_rows(app: &App) -> Vec<&str> {
    let id = |item: &SidebarItem| match item {
        SidebarItem::Tag(id) => app.data.tags.iter().find(|t| &t.id == id),
        _ => None,
    };
    let rows = app.sidebar.items.iter().filter_map(id);
    rows.map(|t| t.id.as_str()).collect()
}

fn draw(app: &mut App) {
    let backend = ratatui::backend::TestBackend::new(120, 40);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| app.ui(f)).unwrap();
}

#[test]
fn a_repeated_tag_id_that_names_itself_as_parent_is_one_row() {
    let mut app = tags_view(
        vec![tag("a", "first", None), tag("a", "second", Some("a"))],
        vec![],
    );
    assert_eq!(tag_rows(&app), ["a"]);
    draw(&mut app);
}

#[test]
fn tags_in_a_parent_loop_stay_visible_and_list_their_tasks() {
    let on_b = test_task("t", json!({"tags": [{"id": "b", "name": "b"}]}));
    let mut app = tags_view(
        vec![
            tag("a", "a", Some("b")),
            tag("b", "b", Some("a")),
            tag("self", "z", Some("self")),
        ],
        vec![on_b],
    );
    assert_eq!(tag_rows(&app), ["a", "b", "self"]);
    app.sidebar.index = 0;
    assert_eq!(displayed_task_ids(&app.get_grouped_tasks()), ["t"]);
    draw(&mut app);
}

#[test]
fn a_very_deep_tag_chain_draws() {
    let chain = (0..20_000).map(|i| {
        let parent = (i > 0).then(|| format!("n{}", i - 1));
        tag(&format!("n{i}"), "n", parent.as_deref())
    });
    let mut app = tags_view(chain.collect(), vec![]);
    assert_eq!(app.sidebar.items.len(), 20_000);
    draw(&mut app);
}

#[test]
fn a_repeated_trashed_id_that_names_itself_as_parent_is_one_row() {
    let now = chrono::Utc::now().to_rfc3339();
    let trashed = |extra: serde_json::Value| {
        let mut t = test_task("x", extra);
        t.is_trashed = true;
        t.trashed_at = Some(now.clone());
        t.trashed_batch_id = Some("batch".to_string());
        t
    };
    let mut app = app_with_tasks(vec![trashed(json!({})), trashed(json!({"parentId": "x"}))]);
    app.sidebar.view = SidebarView::Trash;
    app.rebuild_sidebar();
    app.select_trash_band(TrashBand::All);
    assert_eq!(displayed_task_ids(&app.get_grouped_tasks()), ["x"]);
    draw(&mut app);
}

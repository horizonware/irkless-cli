use super::*;
use crate::app::{DragState, InputMode, PendingMutation, ReorderDrop};
use crate::core::rank::key::compare_ranks;
use crate::core::rank::service::{Splay, set_splay};

fn rank_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    compare_ranks(a, b).unwrap()
}

fn order_of(app: &App, id: &str) -> String {
    app.data
        .tasks
        .iter()
        .find(|t| t.id == id)
        .and_then(|t| t.order.clone())
        .unwrap()
}

fn test_task(id: &str, extra: serde_json::Value) -> Task {
    let mut v = serde_json::json!({"id": id, "title": id});
    if let Some(obj) = extra.as_object() {
        for (k, val) in obj {
            v[k] = val.clone();
        }
    }
    serde_json::from_value(v).unwrap()
}

fn test_project(id: &str, name: &str) -> Project {
    serde_json::from_value(serde_json::json!({"id": id, "name": name})).unwrap()
}

fn anytime_app(tasks: Vec<Task>) -> App {
    let mut app = App::new(vec![], vec![], tasks, vec![], None);
    app.sidebar.items = vec![SidebarItem::Anytime];
    app.sidebar.index = 0;
    app
}

fn start_task_drag(app: &mut App, dragged: &str) {
    let items = app.get_grouped_tasks();
    let idx = items
        .iter()
        .position(|i| matches!(i, DisplayItem::Task(t) if t.id == dragged))
        .expect("dragged task must be visible");
    app.reorder.drag = Some(DragState {
        snapshot: items,
        sidebar_snapshot: Vec::new(),
        original_index: idx,
        current_index: idx,
        is_sidebar: false,
        original_sidebar_index: 0,
        dragged_task_id: dragged.to_string(),
        pending_parent: None,
        group_drop: None,
        before_group_drop: None,
    });
    app.input_mode = InputMode::Reorder;
}

fn pending_parent(app: &App) -> Option<Option<String>> {
    app.reorder.drag.as_ref().unwrap().pending_parent.clone()
}

#[test]
fn drag_nest_makes_child_of_top_level_above() {
    let mut app = anytime_app(vec![
        test_task("a", serde_json::json!({"isAnytime": true, "order": "0|a"})),
        test_task("b", serde_json::json!({"isAnytime": true, "order": "0|b"})),
    ]);
    start_task_drag(&mut app, "b");

    app.drag_nest();

    assert_eq!(pending_parent(&app), Some(Some("a".to_string())));
    // Snapshot row updated so the indent renders live during the drag.
    let drag = app.reorder.drag.as_ref().unwrap();
    let Some(DisplayItem::Task(row)) = drag.snapshot.get(drag.current_index) else {
        panic!("dragged row missing");
    };
    assert_eq!(row.parent_id.as_deref(), Some("a"));
}

#[test]
fn drag_nest_above_subtask_joins_as_sibling_then_caps_at_one_level() {
    let mut app = anytime_app(vec![
        test_task("p", serde_json::json!({"isAnytime": true, "order": "0|a"})),
        test_task("c", serde_json::json!({"parentId": "p", "order": "0|c"})),
        test_task("b", serde_json::json!({"isAnytime": true, "order": "0|b"})),
    ]);
    start_task_drag(&mut app, "b"); // visible: p, c, b — above is the subtask c

    app.drag_nest();
    assert_eq!(
        pending_parent(&app),
        Some(Some("p".to_string())),
        "first press joins the subtask above as a sibling"
    );

    app.drag_nest();
    assert_eq!(
        pending_parent(&app),
        Some(Some("p".to_string())),
        "second press must not nest below one level (D1)"
    );
    assert!(
        app.undo
            .feedback
            .as_deref()
            .is_some_and(|m| m.contains("one level")),
        "blocked press surfaces feedback"
    );
}

#[test]
fn drag_nest_refuses_a_recurring_target() {
    // Completed / logged / header targets: `core::subtasks::can_nest` tests.
    let mut app = anytime_app(vec![
        test_task(
            "a",
            serde_json::json!({"isAnytime": true, "isRecurring": true, "order": "0|a"}),
        ),
        test_task("b", serde_json::json!({"isAnytime": true, "order": "0|b"})),
    ]);
    start_task_drag(&mut app, "b");
    app.drag_nest();
    assert_eq!(pending_parent(&app), None, "nothing pending");
    assert_eq!(
        app.undo.feedback.as_deref(),
        Some("Recurring tasks can't be subtasks")
    );
}

#[test]
fn drag_nest_blocked_when_dragged_task_has_children() {
    let mut app = anytime_app(vec![
        test_task("a", serde_json::json!({"isAnytime": true, "order": "0|a"})),
        test_task("p", serde_json::json!({"isAnytime": true, "order": "0|b"})),
        test_task("c", serde_json::json!({"parentId": "p", "order": "0|c"})),
    ]);
    start_task_drag(&mut app, "p");

    app.drag_nest();

    assert_eq!(pending_parent(&app), None, "parent task can't be nested");
    assert!(app.undo.feedback.is_some());
}

#[test]
fn drag_nest_blocked_when_already_child_of_task_above() {
    let mut app = anytime_app(vec![
        test_task("a", serde_json::json!({"isAnytime": true, "order": "0|a"})),
        test_task("c", serde_json::json!({"parentId": "a", "order": "0|c"})),
    ]);
    start_task_drag(&mut app, "c");

    app.drag_nest();

    assert_eq!(pending_parent(&app), None);
    assert!(
        app.undo
            .feedback
            .as_deref()
            .is_some_and(|m| m.contains("one level"))
    );
}

#[test]
fn drag_outdent_noop_on_top_level_task() {
    let mut app = anytime_app(vec![
        test_task("a", serde_json::json!({"isAnytime": true, "order": "0|a"})),
        test_task("b", serde_json::json!({"isAnytime": true, "order": "0|b"})),
    ]);
    start_task_drag(&mut app, "b");

    app.drag_outdent();

    assert_eq!(pending_parent(&app), None);
}

#[test]
fn commit_nest_clears_status_inherits_container_and_enqueues() {
    let mut app = anytime_app(vec![
        test_task(
            "a",
            serde_json::json!({"isAnytime": true, "order": "0|a", "projectId": "p1"}),
        ),
        test_task(
            "b",
            serde_json::json!({"isAnytime": true, "order": "0|b", "projectId": "p1"}),
        ),
    ]);
    app.data.projects = vec![test_project("p1", "Project One")];
    start_task_drag(&mut app, "b");
    app.drag_nest();

    app.commit_task_drag();

    let b = app.data.tasks.iter().find(|t| t.id == "b").unwrap();
    assert_eq!(b.parent_id.as_deref(), Some("a"));
    assert!(!b.is_anytime, "nesting strips the GTD status (D3)");
    assert_eq!(
        b.project_id.as_deref(),
        Some("p1"),
        "keeps the parent's container"
    );

    match app.take_next_mutation() {
        Some(PendingMutation::ReorderDrop(ReorderDrop::Task {
            task_id,
            new_parent,
            restore_status,
            new_project_id,
            ..
        })) => {
            assert_eq!(task_id, "b");
            assert_eq!(new_parent, Some(Some("a".to_string())));
            assert_eq!(restore_status, None);
            assert_eq!(new_project_id.as_deref(), Some("p1"));
        }
        other => panic!("expected a task reorder drop, got {:?}", other.is_some()),
    }
    assert!(matches!(app.input_mode, InputMode::Normal));
}

#[test]
fn commit_nest_ranks_after_visible_sibling() {
    let mut app = anytime_app(vec![
        test_task("a", serde_json::json!({"isAnytime": true, "order": "0|a"})),
        test_task("c1", serde_json::json!({"parentId": "a", "order": "0|c"})),
        test_task("b", serde_json::json!({"isAnytime": true, "order": "0|b"})),
    ]);
    start_task_drag(&mut app, "b"); // visible: a, c1, b
    app.drag_nest(); // sibling of c1 under a

    app.commit_task_drag();

    let b = app.data.tasks.iter().find(|t| t.id == "b").unwrap();
    let order = b.order.as_deref().unwrap();
    assert!(
        rank_cmp(order, "0|c").is_gt(),
        "rank is re-scoped after the sibling above (D6), got {order}"
    );
}

#[test]
fn commit_detach_restores_view_status_and_top_level_rank() {
    let mut app = anytime_app(vec![
        test_task("p", serde_json::json!({"isAnytime": true, "order": "0|a"})),
        test_task("c", serde_json::json!({"parentId": "p", "order": "0|c"})),
        test_task("z", serde_json::json!({"isAnytime": true, "order": "0|z"})),
    ]);
    start_task_drag(&mut app, "c"); // visible: p, c, z
    app.drag_outdent();

    app.commit_task_drag();

    let c = app.data.tasks.iter().find(|t| t.id == "c").unwrap();
    assert_eq!(c.parent_id, None);
    assert!(c.is_anytime, "detach re-applies the view context (D3)");
    let order = c.order.as_deref().unwrap();
    assert!(
        rank_cmp(order, "0|a").is_gt() && rank_cmp(order, "0|z").is_lt(),
        "rank re-scoped between the top-level neighbours, got {order}"
    );

    match app.take_next_mutation() {
        Some(PendingMutation::ReorderDrop(ReorderDrop::Task {
            new_parent,
            restore_status,
            ..
        })) => {
            assert_eq!(new_parent, Some(None));
            assert_eq!(restore_status, Some(crate::core::gtd::GtdStatus::Anytime));
        }
        other => panic!("expected a task reorder drop, got {:?}", other.is_some()),
    }
}

/// Spec scenario "Dropping between two equal ranks" (C4: the old
/// `lexorank_between` looped forever on equal bounds).
#[test]
fn drop_between_two_equal_ranks_does_not_hang() {
    set_splay(Splay::Off);
    let mut app = anytime_app(vec![
        test_task(
            "a",
            serde_json::json!({"isAnytime": true, "order": "0|hz", "createdAt": "2026-01-01T00:00:00Z"}),
        ),
        test_task(
            "b",
            serde_json::json!({"isAnytime": true, "order": "0|hz0", "createdAt": "2026-01-02T00:00:00Z"}),
        ),
        // Hidden (not in Anytime): the next distinct rank.
        test_task(
            "s",
            serde_json::json!({"isInSomedayMaybe": true, "order": "0|hzzzyw"}),
        ),
        test_task("c", serde_json::json!({"isAnytime": true, "order": "0|i"})),
    ]);
    start_task_drag(&mut app, "c"); // visible: a, b, c
    app.drag_move(-1); // a, c, b — between the two equal ranks

    app.commit_task_drag();

    let c = order_of(&app, "c");
    assert!(rank_cmp(&c, "0|hz").is_gt(), "{c} above the duplicates");
    assert!(
        rank_cmp(&c, "0|hzzzyw").is_lt(),
        "{c} below the next distinct rank"
    );
}

/// Spec scenario "Moving a parent": the parent and its subtasks get
/// consecutive ranks in the new gap, in ONE mutation (one undo entry).
#[test]
fn moving_a_parent_carries_its_subtasks() {
    set_splay(Splay::Off);
    let mut app = anytime_app(vec![
        test_task("a", serde_json::json!({"isAnytime": true, "order": "0|a"})),
        test_task("p", serde_json::json!({"isAnytime": true, "order": "0|m"})),
        test_task("c1", serde_json::json!({"parentId": "p", "order": "0|mi"})),
        test_task("c2", serde_json::json!({"parentId": "p", "order": "0|mr"})),
        test_task("z", serde_json::json!({"isAnytime": true, "order": "0|t"})),
    ]);
    start_task_drag(&mut app, "p"); // visible: a, p, c1, c2, z
    app.drag_move(-1); // p above a

    app.commit_task_drag();

    let (p, c1, c2) = (
        order_of(&app, "p"),
        order_of(&app, "c1"),
        order_of(&app, "c2"),
    );
    assert!(rank_cmp(&p, &c1).is_lt() && rank_cmp(&c1, &c2).is_lt());
    assert!(
        rank_cmp(&c2, "0|a").is_lt(),
        "the whole block moved above a"
    );
    match app.take_next_mutation() {
        Some(PendingMutation::ReorderDrop(ReorderDrop::Task {
            task_id,
            new_order,
            carried,
            ..
        })) => {
            assert_eq!(task_id, "p");
            assert_eq!(new_order, p);
            assert_eq!(
                carried,
                vec![("c1".to_string(), c1), ("c2".to_string(), c2)]
            );
        }
        other => panic!("expected a task reorder drop, got {:?}", other.is_some()),
    }
    assert!(
        app.take_next_mutation().is_none(),
        "one mutation, one undo entry"
    );
}

/// Spec scenario "First subtask of a parent".
#[test]
fn first_subtask_lands_between_the_parent_and_the_next_task() {
    set_splay(Splay::Off);
    let mut app = anytime_app(vec![
        test_task("p", serde_json::json!({"isAnytime": true, "order": "0|h"})),
        test_task("q", serde_json::json!({"isAnytime": true, "order": "0|t"})),
        test_task("b", serde_json::json!({"isAnytime": true, "order": "0|x"})),
    ]);
    start_task_drag(&mut app, "b");
    app.drag_move(-1); // p, b, q
    app.drag_nest(); // under p

    app.commit_task_drag();

    let b = order_of(&app, "b");
    assert!(
        rank_cmp(&b, "0|h").is_gt() && rank_cmp(&b, "0|t").is_lt(),
        "{b}"
    );
    assert_ne!(b, "0|hz", "no fixed first-nest seed");
}

#[test]
fn reordering_a_subtask_stays_inside_its_parents_block() {
    set_splay(Splay::Off);
    let mut app = anytime_app(vec![
        test_task("p", serde_json::json!({"isAnytime": true, "order": "0|m"})),
        test_task("c1", serde_json::json!({"parentId": "p", "order": "0|mi"})),
        test_task("c2", serde_json::json!({"parentId": "p", "order": "0|mr"})),
        test_task("q", serde_json::json!({"isAnytime": true, "order": "0|t"})),
    ]);
    start_task_drag(&mut app, "c2"); // p, c1, c2, q
    app.drag_move(-1); // p, c2, c1, q

    app.commit_task_drag();

    let c2 = order_of(&app, "c2");
    assert!(
        rank_cmp(&c2, "0|m").is_gt() && rank_cmp(&c2, "0|mi").is_lt(),
        "{c2}"
    );
}

/// Projects are ONE rank sequence across areas: a project dropped at the
/// top of its area's group ranks below that group's first project while
/// staying distinct from every project in every area.
#[test]
fn sidebar_project_reorder_resolves_against_every_area() {
    set_splay(Splay::Off);
    let area = |id: &str, order: &str| -> Area {
        serde_json::from_value(serde_json::json!({"id": id, "name": id, "order": order})).unwrap()
    };
    let project = |id: &str, area: &str, order: &str| -> Project {
        serde_json::from_value(
            serde_json::json!({"id": id, "name": id, "areaId": area, "order": order}),
        )
        .unwrap()
    };
    let mut app = App::new(
        vec![area("A1", "0|a"), area("A2", "0|b")],
        vec![
            project("pa1", "A1", "0|a"),
            project("pb1", "A2", "0|b"),
            project("pa2", "A1", "0|m"),
            project("pb2", "A2", "0|z"),
        ],
        vec![],
        vec![],
        None,
    );
    let idx = app
        .sidebar
        .items
        .iter()
        .position(|i| matches!(i, SidebarItem::Project(id) if id == "pb2"))
        .unwrap();
    app.sidebar.index = idx;
    assert!(app.enter_sidebar_drag_mode());
    app.sidebar_drag_move(-1); // above pb1, still inside A2

    app.commit_sidebar_drag();

    let pb2 = app
        .data
        .projects
        .iter()
        .find(|p| p.id == "pb2")
        .and_then(|p| p.order.clone())
        .unwrap();
    assert!(rank_cmp(&pb2, "0|b").is_lt(), "{pb2} above pb1");
    assert!(
        rank_cmp(&pb2, "0|a").is_gt(),
        "{pb2} distinct from A1's pa1"
    );
}

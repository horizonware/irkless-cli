use super::*;

fn task(id: &str, title: &str, order: Option<&str>) -> Task {
    Task {
        id: id.to_string(),
        title: title.to_string(),
        order: order.map(String::from),
        ..Default::default()
    }
}

fn create_op(id: &str) -> UndoOp {
    UndoOp::Create {
        after: EntitySnapshot::Task(Box::new(task(id, id, None))),
    }
}

#[test]
fn undoing_a_project_edit_sends_the_changed_fields_back() {
    let old = crate::models::Project {
        id: "p1".to_string(),
        name: "P".to_string(),
        notes: Some("old".to_string()),
        ..Default::default()
    };
    let mut new = old.clone();
    new.notes = None;
    new.is_flagged = true;
    new.edits = crate::models::ProjectEdits {
        notes: true,
        flag: true,
        ..Default::default()
    };
    let before = WorkspaceData {
        projects: vec![old],
        ..WorkspaceData::default()
    };
    let changes = ChangeSet {
        updated_projects: vec![new],
        ..ChangeSet::default()
    };
    let ops = ops_from_changeset(&before, &changes, false);
    let [
        UndoOp::Update {
            before: EntitySnapshot::Project(b),
            ..
        },
    ] = ops.as_slice()
    else {
        panic!("one project update");
    };
    assert!(
        b.edits.notes && b.edits.flag,
        "undo pushes the old notes and flag"
    );
    assert!(
        !b.edits.start && !b.edits.due,
        "untouched dates stay unsent"
    );
}

#[test]
fn undoing_an_options_edit_sends_the_old_options_back() {
    let old = task("t1", "T", None);
    let mut new = old.clone();
    new.set_completion_independent(true);
    let before = WorkspaceData {
        tasks: vec![old],
        ..WorkspaceData::default()
    };
    let changes = ChangeSet {
        updated_tasks: vec![new],
        ..ChangeSet::default()
    };
    let ops = ops_from_changeset(&before, &changes, false);
    let [
        UndoOp::Update {
            before: EntitySnapshot::Task(b),
            ..
        },
    ] = ops.as_slice()
    else {
        panic!("one task update");
    };
    assert!(b.options_edited, "undo pushes the pre-edit options");

    let retitled = Task {
        title: "Renamed".to_string(),
        ..task("t1", "T", None)
    };
    let changes = ChangeSet {
        updated_tasks: vec![retitled],
        ..ChangeSet::default()
    };
    let ops = ops_from_changeset(&before, &changes, false);
    let [
        UndoOp::Update {
            before: EntitySnapshot::Task(b),
            ..
        },
    ] = ops.as_slice()
    else {
        panic!("one task update");
    };
    assert!(!b.options_edited, "other edits leave options unsent");
}

// ── Stack semantics ────────────────────────────────────────────────

#[test]
fn empty_history_resolves_nothing() {
    let h = UndoHistory::new(10);
    assert_eq!(h.resolve_undo_view("inbox"), None);
    assert_eq!(h.resolve_redo_view("inbox"), None);
}

#[test]
fn record_then_undo_redo_roundtrip() {
    let mut h = UndoHistory::new(10);
    h.record("inbox", "Create", vec![create_op("t1")]);
    let v = h.resolve_undo_view("inbox").unwrap();
    assert_eq!(v, "inbox");
    let e = h.commit_undo(&v).unwrap();
    assert_eq!(e.label, "Create");
    // Now redo is available, undo empty.
    assert_eq!(h.resolve_undo_view("inbox"), None);
    let rv = h.resolve_redo_view("inbox").unwrap();
    let re = h.commit_redo(&rv).unwrap();
    assert_eq!(re.label, "Create");
}

#[test]
fn empty_ops_record_is_noop() {
    let mut h = UndoHistory::new(10);
    h.record("inbox", "Nothing", vec![]);
    assert_eq!(h.resolve_undo_view("inbox"), None);
}

#[test]
fn new_mutation_clears_redo_for_view() {
    let mut h = UndoHistory::new(10);
    h.record("inbox", "A", vec![create_op("a")]);
    let v = h.resolve_undo_view("inbox").unwrap();
    h.commit_undo(&v); // a -> redo
    assert!(h.peek_redo("inbox").is_some());
    h.record("inbox", "B", vec![create_op("b")]);
    assert!(
        h.peek_redo("inbox").is_none(),
        "redo cleared on new mutation"
    );
}

#[test]
fn per_view_isolation() {
    let mut h = UndoHistory::new(10);
    h.record("inbox", "I", vec![create_op("i")]);
    h.record("project:p1", "P", vec![create_op("p")]);
    let v = h.resolve_undo_view("project:p1").unwrap();
    assert_eq!(v, "project:p1");
    let e = h.commit_undo(&v).unwrap();
    assert_eq!(e.label, "P");
    // Inbox stack untouched.
    assert!(h.peek_undo("inbox").is_some());
}

#[test]
fn cross_view_fallback_uses_globally_newest() {
    let mut h = UndoHistory::new(10);
    h.record("inbox", "older", vec![create_op("a")]);
    h.record("project:p1", "newer", vec![create_op("b")]);
    // Active view has no history -> fall back to newest entry.
    let v = h.resolve_undo_view("tags").unwrap();
    assert_eq!(v, "project:p1");
    let e = h.commit_undo(&v).unwrap();
    assert_eq!(e.label, "newer");
}

#[test]
fn fifo_eviction_at_max() {
    let mut h = UndoHistory::new(3);
    for i in 0..5 {
        h.record("inbox", format!("e{i}"), vec![create_op(&format!("t{i}"))]);
    }
    // Only the newest 3 remain; oldest evicted.
    let mut labels = Vec::new();
    while let Some(v) = h.resolve_undo_view("inbox") {
        labels.push(h.commit_undo(&v).unwrap().label);
    }
    assert_eq!(labels, vec!["e4", "e3", "e2"]);
}

#[test]
fn max_steps_is_clamped() {
    assert_eq!(UndoHistory::new(0).max_per_view(), MIN_MAX_STEPS);
    assert_eq!(UndoHistory::new(99).max_per_view(), MAX_MAX_STEPS);
    assert_eq!(UndoHistory::new(7).max_per_view(), 7);
    assert_eq!(UndoHistory::default().max_per_view(), DEFAULT_MAX_STEPS);
}

#[test]
fn clear_empties_all_stacks() {
    let mut h = UndoHistory::new(10);
    h.record("inbox", "A", vec![create_op("a")]);
    h.clear();
    assert_eq!(h.resolve_undo_view("inbox"), None);
}

// ── ChangeSet diffing ──────────────────────────────────────────────

#[test]
fn changeset_update_captures_before_and_after() {
    let mut before = WorkspaceData::default();
    before.tasks.push(task("t1", "old", None));
    let mut cs = ChangeSet::default();
    cs.updated_tasks.push(task("t1", "new", None));
    let ops = ops_from_changeset(&before, &cs, false);
    assert_eq!(ops.len(), 1);
    match &ops[0] {
        UndoOp::Update { before, after } => {
            assert!(matches!(before, EntitySnapshot::Task(t) if t.title == "old"));
            assert!(matches!(after, EntitySnapshot::Task(t) if t.title == "new"));
        }
        _ => panic!("expected Update"),
    }
}

#[test]
fn changeset_reorder_bundles_into_single_op() {
    let mut before = WorkspaceData::default();
    before.tasks.push(task("a", "a", Some("0|a")));
    before.tasks.push(task("b", "b", Some("0|b")));
    let mut cs = ChangeSet::default();
    cs.updated_tasks.push(task("a", "a", Some("0|z")));
    cs.updated_tasks.push(task("b", "b", Some("0|y")));
    let ops = ops_from_changeset(&before, &cs, true);
    assert_eq!(ops.len(), 1);
    assert!(matches!(&ops[0], UndoOp::Reorder { before, after }
        if before.len() == 2 && after.len() == 2));
}

#[test]
fn changeset_delete_requires_preimage() {
    let mut before = WorkspaceData::default();
    before.tasks.push(task("t1", "doomed", None));
    let mut cs = ChangeSet::default();
    cs.deleted_task_ids.push("t1".into());
    cs.deleted_task_ids.push("ghost".into()); // not in before -> skipped
    let ops = ops_from_changeset(&before, &cs, false);
    assert_eq!(ops.len(), 1);
    assert!(matches!(&ops[0], UndoOp::Delete { before }
        if before.id() == "t1"));
}

// ── In-memory replay ───────────────────────────────────────────────

fn entry(label: &str, ops: Vec<UndoOp>) -> UndoEntry {
    UndoEntry {
        label: label.into(),
        ops,
        seq: 1,
    }
}

#[test]
fn create_roundtrip_in_memory() {
    let mut ws = WorkspaceData::default();
    ws.tasks.push(task("t1", "made", None));
    let e = entry("Create", vec![create_op("t1")]);
    apply_to_workspace(&mut ws, &e, Direction::Undo, &[]);
    assert!(ws.tasks.is_empty(), "undo removes created task");
    apply_to_workspace(&mut ws, &e, Direction::Redo, &[]);
    assert_eq!(ws.tasks.len(), 1, "redo restores it");
    assert_eq!(ws.tasks[0].id, "t1");
}

#[test]
fn update_roundtrip_in_memory() {
    let mut ws = WorkspaceData::default();
    ws.tasks.push(task("t1", "new", None));
    let e = entry(
        "Edit",
        vec![UndoOp::Update {
            before: EntitySnapshot::Task(Box::new(task("t1", "old", None))),
            after: EntitySnapshot::Task(Box::new(task("t1", "new", None))),
        }],
    );
    apply_to_workspace(&mut ws, &e, Direction::Undo, &[]);
    assert_eq!(ws.tasks[0].title, "old");
    apply_to_workspace(&mut ws, &e, Direction::Redo, &[]);
    assert_eq!(ws.tasks[0].title, "new");
}

#[test]
fn reorder_roundtrip_preserves_order() {
    let mut ws = WorkspaceData::default();
    ws.tasks.push(task("a", "a", Some("0|z")));
    let e = entry(
        "Reorder",
        vec![UndoOp::Reorder {
            before: vec![EntitySnapshot::Task(Box::new(task("a", "a", Some("0|a"))))],
            after: vec![EntitySnapshot::Task(Box::new(task("a", "a", Some("0|z"))))],
        }],
    );
    apply_to_workspace(&mut ws, &e, Direction::Undo, &[]);
    assert_eq!(ws.tasks[0].order.as_deref(), Some("0|a"));
    apply_to_workspace(&mut ws, &e, Direction::Redo, &[]);
    assert_eq!(ws.tasks[0].order.as_deref(), Some("0|z"));
}

#[test]
fn delete_resurrection_in_memory() {
    let mut ws = WorkspaceData::default();
    let e = entry(
        "Delete",
        vec![UndoOp::Delete {
            before: EntitySnapshot::Task(Box::new(task("t1", "back", None))),
        }],
    );
    apply_to_workspace(&mut ws, &e, Direction::Undo, &[]);
    assert_eq!(ws.tasks.len(), 1, "undo resurrects");
    apply_to_workspace(&mut ws, &e, Direction::Redo, &[]);
    assert!(ws.tasks.is_empty(), "redo deletes again");
}

#[test]
fn cascade_undo_reverses_op_order() {
    // delete project then its task -> undo restores task then project,
    // but op-reversal must mean parent (project) restored before child.
    let mut ws = WorkspaceData::default();
    let proj = crate::models::Project {
        id: "p1".into(),
        name: "Proj".into(),
        ..Default::default()
    };
    let e = entry(
        "Delete project",
        vec![
            UndoOp::Delete {
                before: EntitySnapshot::Project(Box::new(proj)),
            },
            UndoOp::Delete {
                before: EntitySnapshot::Task(Box::new(task("t1", "child", None))),
            },
        ],
    );
    apply_to_workspace(&mut ws, &e, Direction::Undo, &[]);
    assert_eq!(ws.projects.len(), 1);
    assert_eq!(ws.tasks.len(), 1);
}

#[test]
fn referenced_ids_collects_all() {
    let e = entry(
        "x",
        vec![
            create_op("a"),
            UndoOp::Delete {
                before: EntitySnapshot::Task(Box::new(task("b", "b", None))),
            },
        ],
    );
    let ids: Vec<String> = referenced_ids(&e).into_iter().map(|(_, id)| id).collect();
    assert!(ids.contains(&"a".to_string()));
    assert!(ids.contains(&"b".to_string()));
}

/// `preimage_kinds` must cover every `before` lookup in `ops_from_changeset`:
/// a pre-image narrowed to those kinds yields exactly the full one's ops.
#[test]
fn a_preimage_narrowed_to_preimage_kinds_yields_the_same_ops() {
    use crate::models::{Area, Plan, Project, Tag};
    let tag = Tag {
        id: "g1".to_string(),
        name: "g1".to_string(),
        ..Default::default()
    };
    let mut tagged = task("t2", "t2", Some("0|i"));
    tagged.tags = vec![tag.clone()];
    let full = WorkspaceData {
        tasks: vec![task("t1", "t1", Some("0|h")), tagged],
        projects: vec![Project {
            id: "p1".to_string(),
            name: "p1".to_string(),
            ..Default::default()
        }],
        areas: vec![Area {
            id: "a1".to_string(),
            name: "a1".to_string(),
            ..Default::default()
        }],
        tags: vec![tag],
        plans: vec![Plan {
            id: "l1".to_string(),
            name: "l1".to_string(),
            ..Default::default()
        }],
    };
    let renamed = |ws: &WorkspaceData| {
        let mut ws = ws.clone();
        ws.tasks.iter_mut().for_each(|t| t.title.push('!'));
        ws.projects.iter_mut().for_each(|p| p.name.push('!'));
        ws.areas.iter_mut().for_each(|a| a.name.push('!'));
        ws.tags.iter_mut().for_each(|g| g.name.push('!'));
        ws.plans.iter_mut().for_each(|l| l.name.push('!'));
        ws
    };
    let after = renamed(&full);
    let one = |f: &dyn Fn(&mut ChangeSet)| {
        let mut c = ChangeSet::default();
        f(&mut c);
        c
    };
    let mut cases = vec![
        one(&|c| c.updated_tasks = after.tasks.clone()),
        one(&|c| c.deleted_task_ids = vec!["t1".to_string()]),
        one(&|c| c.updated_projects = after.projects.clone()),
        one(&|c| c.deleted_project_ids = vec!["p1".to_string()]),
        one(&|c| c.updated_areas = after.areas.clone()),
        one(&|c| c.deleted_area_ids = vec!["a1".to_string()]),
        one(&|c| c.updated_tags = after.tags.clone()),
        one(&|c| c.deleted_tag_ids = vec!["g1".to_string()]),
        one(&|c| c.updated_plans = after.plans.clone()),
        one(&|c| c.added_tasks = vec![task("t9", "new", None)]),
    ];
    let everything = one(&|c| {
        c.updated_tasks = after.tasks.clone();
        c.deleted_project_ids = vec!["p1".to_string()];
        c.deleted_tag_ids = vec!["g1".to_string()];
        c.updated_plans = after.plans.clone();
    });
    cases.push(everything);

    for changes in &cases {
        let k = preimage_kinds(changes);
        let narrowed = WorkspaceData {
            tasks: if k.tasks {
                full.tasks.clone()
            } else {
                Vec::new()
            },
            projects: if k.projects {
                full.projects.clone()
            } else {
                Vec::new()
            },
            areas: if k.areas {
                full.areas.clone()
            } else {
                Vec::new()
            },
            tags: if k.tags {
                full.tags.clone()
            } else {
                Vec::new()
            },
            plans: if k.plans {
                full.plans.clone()
            } else {
                Vec::new()
            },
        };
        for is_reorder in [false, true] {
            assert_eq!(
                format!("{:?}", ops_from_changeset(&full, changes, is_reorder)),
                format!("{:?}", ops_from_changeset(&narrowed, changes, is_reorder)),
                "kinds {k:?} miss a lookup for {changes:?}"
            );
        }
    }
}

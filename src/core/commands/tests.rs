use super::*;

pub(super) const NOW: &str = "2026-05-06T12:00:00Z";

pub(super) fn task(id: &str) -> Task {
    Task {
        id: id.to_string(),
        title: id.to_string(),
        is_completed: false,
        completion: None,
        order: None,
        project_id: None,
        project_name: None,
        area_id: None,
        area_name: None,
        parent_id: None,
        start_date: None,
        due_date: None,
        completed_at: None,
        is_flagged: false,
        is_in_today: false,
        is_in_someday_maybe: false,
        is_in_inbox: false,
        is_overdue: false,
        is_anytime: false,
        is_scheduled: false,
        is_waiting_for: false,
        is_delegated: false,
        is_recurring: false,
        is_template: false,
        template_id: None,
        instance_number: None,
        recurrence: None,
        notes: None,
        tags: vec![],
        attachments: vec![],
        subtasks: vec![],
        reminders: vec![],
        created_at: None,
        updated_at: None,
        is_logged: false,
        logged_area_name: None,
        logged_project_name: None,
        logged_parent_title: None,
        options: None,
        options_edited: false,
        task_type: None,
        is_trashed: false,
        trashed_at: None,
        trashed_batch_id: None,
        is_context_parent: false,
        is_inbox_departure: false,
        copy_attachments_from: None,
    }
}

pub(super) fn project(id: &str, area_id: Option<&str>) -> Project {
    Project {
        id: id.to_string(),
        name: id.to_string(),
        description: None,
        area_id: area_id.map(str::to_string),
        area_name: None,
        order: None,
        review_interval: None,
        last_reviewed_at: None,
        next_review_date: None,
        is_overdue_for_review: false,
        is_due_soon_for_review: false,
        attachments: vec![],
        created_at: None,
        updated_at: None,
        is_trashed: false,
        trashed_at: None,
        trashed_batch_id: None,
        is_completed: false,
        completed_at: None,
        is_logged: false,
        ..Default::default()
    }
}

pub(super) fn area(id: &str) -> Area {
    Area {
        id: id.to_string(),
        name: id.to_string(),
        notes: None,
        order: None,
        created_at: None,
        updated_at: None,
        cue_color: None,
    }
}

#[test]
fn reorder_task_applies_reorder_patch() {
    let mut tasks = vec![Task {
        order: Some("0|a".into()),
        project_id: Some("old-project".into()),
        area_id: Some("old-area".into()),
        ..task("t1")
    }];

    let changes = reorder_task(
        &mut tasks,
        "t1",
        TaskReorderPatch {
            order: "0|z".into(),
            project_id: None,
            area_id: Some("a2".into()),
            parent: None,
            restore_status: None,
            carried: vec![],
        },
        NOW,
        None,
    );

    assert_eq!(tasks[0].order.as_deref(), Some("0|z"));
    assert!(tasks[0].project_id.is_none());
    assert_eq!(tasks[0].area_id.as_deref(), Some("a2"));
    assert_eq!(tasks[0].updated_at.as_deref(), Some(NOW));
    assert_eq!(changes.updated_tasks.len(), 1);
}

#[test]
fn reorder_into_a_project_alone_still_takes_the_task_out_of_the_inbox() {
    let mut tasks = vec![Task {
        is_in_inbox: true,
        ..task("t1")
    }];

    reorder_task(
        &mut tasks,
        "t1",
        TaskReorderPatch {
            order: "0|z".into(),
            project_id: Some("p1".into()),
            area_id: None,
            parent: None,
            restore_status: None,
            carried: vec![],
        },
        NOW,
        None,
    );

    assert_eq!(tasks[0].project_id.as_deref(), Some("p1"));
    assert!(!tasks[0].is_in_inbox, "assigning a container clears Inbox");
}

#[test]
fn reorder_task_nesting_sets_parent_and_clears_status() {
    let mut tasks = vec![Task {
        is_in_today: true,
        ..task("t1")
    }];

    reorder_task(
        &mut tasks,
        "t1",
        TaskReorderPatch {
            order: "0|m".into(),
            project_id: None,
            area_id: None,
            parent: Some(Some("parent-1".into())),
            restore_status: None,
            carried: vec![],
        },
        NOW,
        None,
    );

    assert_eq!(tasks[0].parent_id.as_deref(), Some("parent-1"));
    // Nesting clears the flags: the new subtask inherits its parent's
    // placement (`cli-subtasks`).
    assert!(!tasks[0].is_in_today);
    assert!(!tasks[0].is_in_inbox);
    assert!(!tasks[0].is_anytime);
}

#[test]
fn reorder_task_detach_restores_view_status() {
    let mut tasks = vec![Task {
        parent_id: Some("parent-1".into()),
        ..task("t1")
    }];

    reorder_task(
        &mut tasks,
        "t1",
        TaskReorderPatch {
            order: "0|m".into(),
            project_id: None,
            area_id: None,
            parent: Some(None),
            restore_status: Some(GtdStatus::Today),
            carried: vec![],
        },
        NOW,
        None,
    );

    assert_eq!(tasks[0].parent_id, None);
    // D3: detaching re-applies the view context it landed in.
    assert!(tasks[0].is_in_today);
}

#[test]
fn reorder_project_updates_denormalized_area_name() {
    let areas = vec![area("a1"), area("a2")];
    let mut projects = vec![Project {
        area_name: Some("a1".into()),
        ..project("p1", Some("a1"))
    }];

    let changes = reorder_project(
        &mut projects,
        &areas,
        "p1",
        ProjectReorderPatch {
            order: "0|m".into(),
            area_id: Some(Some("a2".into())),
        },
    );

    assert_eq!(projects[0].area_id.as_deref(), Some("a2"));
    assert_eq!(projects[0].area_name.as_deref(), Some("a2"));
    assert_eq!(changes.updated_projects.len(), 1);
}

#[test]
fn edit_task_applies_patch_and_records_single_update() {
    let mut tasks = vec![Task {
        title: "Old".into(),
        notes: Some("old notes".into()),
        project_id: Some("old-project".into()),
        area_id: Some("old-area".into()),
        is_in_inbox: true,
        tags: vec![Tag {
            id: "old-tag".into(),
            name: "Old".into(),
            custom_color: None,
            text_color: None,
            color_style_class: None,
            parent_id: None,
            created_at: None,
            updated_at: None,
        }],
        ..task("t1")
    }];
    let tags = vec![Tag {
        id: "new-tag".into(),
        name: "New".into(),
        custom_color: None,
        text_color: None,
        color_style_class: None,
        parent_id: None,
        created_at: None,
        updated_at: None,
    }];

    let changes = edit_task(
        &mut tasks,
        "t1",
        TaskEditPatch {
            title: "New".into(),
            notes: None,
            start_date: Some("2026-05-01T00:00:00Z".into()),
            due_date: None,
            is_flagged: true,
            is_in_today: true,
            location: TaskEditLocation::Area("a2".into()),
            tags,
            completion_independent: None,
            on_complete: None,
        },
        NOW,
        None,
    );

    assert_eq!(tasks[0].title, "New");
    assert_eq!(tasks[0].notes, None);
    assert_eq!(tasks[0].area_id.as_deref(), Some("a2"));
    assert!(tasks[0].project_id.is_none());
    assert!(tasks[0].is_flagged);
    assert!(tasks[0].is_in_today);
    assert!(!tasks[0].is_in_inbox);
    assert!(!tasks[0].is_anytime);
    assert_eq!(tasks[0].tags.len(), 1);
    assert_eq!(tasks[0].tags[0].id, "new-tag");
    assert_eq!(tasks[0].updated_at.as_deref(), Some(NOW));
    assert_eq!(changes.updated_tasks.len(), 1);
}

#[test]
fn edit_task_future_start_date_clears_today() {
    let mut tasks = vec![Task {
        is_in_today: true,
        ..task("t1")
    }];

    edit_task(
        &mut tasks,
        "t1",
        TaskEditPatch {
            title: "t1".into(),
            notes: None,
            start_date: Some("2026-05-20T00:00:00Z".into()),
            due_date: None,
            is_flagged: false,
            is_in_today: true,
            location: TaskEditLocation::Inbox,
            tags: vec![],
            completion_independent: None,
            on_complete: None,
        },
        NOW,
        None,
    );

    assert!(!tasks[0].is_in_today, "future defer clears today (D2)");
    assert!(tasks[0].is_anytime, "deferred task falls back to anytime");
}

#[test]
fn delete_project_cascade_removes_project_tasks_and_project() {
    let mut projects = vec![project("p1", None), project("p2", None)];
    let mut tasks = vec![
        Task {
            project_id: Some("p1".into()),
            ..task("t1")
        },
        Task {
            project_id: Some("p2".into()),
            ..task("t2")
        },
    ];

    let changes = delete_project(
        &mut projects,
        &mut tasks,
        "p1",
        DeleteProjectMode::Cascade,
        NOW,
    );

    assert_eq!(
        projects.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
        vec!["p2"]
    );
    assert_eq!(
        tasks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["t2"]
    );
    assert_eq!(changes.deleted_project_ids, vec!["p1"]);
    assert_eq!(changes.deleted_task_ids, vec!["t1"]);
}

#[test]
fn delete_area_move_reparents_projects_and_root_tasks_only() {
    let mut areas = vec![area("a1"), area("a2")];
    let mut projects = vec![project("p1", Some("a1"))];
    let mut tasks = vec![
        Task {
            area_id: Some("a1".into()),
            ..task("root")
        },
        Task {
            project_id: Some("p1".into()),
            area_id: Some("a1".into()),
            ..task("project-task")
        },
    ];

    let changes = delete_area(
        &mut areas,
        &mut projects,
        &mut tasks,
        "a1",
        DeleteAreaMode::MoveContentsThenDelete {
            new_area_id: Some("a2".into()),
        },
        NOW,
    );

    assert_eq!(projects[0].area_id.as_deref(), Some("a2"));
    assert_eq!(tasks[0].area_id.as_deref(), Some("a2"));
    assert_eq!(tasks[1].area_id.as_deref(), Some("a1"));
    assert_eq!(changes.deleted_area_ids, vec!["a1"]);
    assert_eq!(changes.updated_projects.len(), 1);
    assert_eq!(changes.updated_tasks.len(), 1);
}

//! Spec scenarios of `task-project-conversion` (shared contract) against the
//! CLI's pure commands.

use super::*;
use crate::core::commands::tests::{NOW, project, task};
use crate::core::workspace::WorkspaceData;
use crate::models::{Area, Plan, TaskType};

fn ids() -> ConversionIds {
    ConversionIds {
        new_id: "new".to_string(),
        batch_id: "batch".to_string(),
    }
}

fn ranked(id: &str, order: &str) -> Task {
    Task {
        order: Some(order.to_string()),
        is_anytime: true,
        ..task(id)
    }
}

fn ws(tasks: Vec<Task>, projects: Vec<Project>) -> WorkspaceData {
    WorkspaceData {
        areas: vec![Area {
            id: "work".to_string(),
            name: "Work".to_string(),
            ..Area::default()
        }],
        projects,
        tasks,
        plans: vec![Plan {
            id: "monday".to_string(),
            task_ids: vec!["offsite".to_string()],
            project_ids: vec!["site".to_string()],
            ..Plan::default()
        }],
        ..WorkspaceData::default()
    }
}

/// "Plan offsite" (notes, flag, due) with subtasks "Book venue", "Send
/// invites"; an unrelated root "after" follows its block.
fn offsite() -> WorkspaceData {
    let parent = Task {
        title: "Plan offsite".to_string(),
        notes: Some("Agenda".to_string()),
        is_flagged: true,
        due_date: Some("2026-11-07".to_string()),
        ..ranked("offsite", "0|h")
    };
    let sub = |id: &str, title: &str, order: &str| Task {
        title: title.to_string(),
        parent_id: Some("offsite".to_string()),
        ..ranked(id, order)
    };
    ws(
        vec![
            parent,
            sub("venue", "Book venue", "0|i"),
            sub("invites", "Send invites", "0|j"),
            ranked("after", "0|k"),
        ],
        vec![Project {
            order: Some("0|m".to_string()),
            ..project("other", None)
        }],
    )
}

fn get<'a>(ws: &'a WorkspaceData, id: &str) -> &'a Task {
    ws.tasks.iter().find(|t| t.id == id).unwrap()
}

#[test]
fn task_with_subtasks_becomes_a_project() {
    let mut ws = offsite();
    let changes = promote_task(&mut ws, "offsite", Some("work".to_string()), &ids(), NOW).unwrap();

    let p = &changes.added_projects[0];
    assert_eq!(p.name, "Plan offsite");
    assert_eq!(p.area_id.as_deref(), Some("work"));
    assert_eq!(p.notes.as_deref(), Some("Agenda"));
    assert!(p.is_flagged);
    assert_eq!(p.due_date.as_deref(), Some("2026-11-07"));
    assert_eq!(p.review_interval, Some(14));
    assert!(
        p.order.as_deref() > Some("0|m"),
        "last in the project sequence"
    );
    assert!(p.edits.notes && p.edits.flag && p.edits.due && !p.edits.start);
    assert_eq!(
        p.copy_attachments_from,
        Some(CopyAttachmentsFrom {
            kind: crate::models::CopySource::Task,
            id: "offsite".to_string()
        })
    );

    for id in ["venue", "invites"] {
        let t = get(&ws, id);
        assert_eq!(t.parent_id, None);
        assert_eq!(t.project_id.as_deref(), Some("new"));
        assert_eq!(t.area_id.as_deref(), Some("work"));
        assert!(!t.is_trashed);
    }
    // Former subtasks stay together, in order, right after the source.
    let (venue, invites) = (
        get(&ws, "venue").order.clone(),
        get(&ws, "invites").order.clone(),
    );
    assert!(
        Some("0|h".to_string()) < venue && venue < invites && invites < Some("0|k".to_string())
    );

    let source = get(&ws, "offsite");
    assert!(source.is_trashed);
    assert_eq!(source.trashed_batch_id.as_deref(), Some("batch"));
    assert_eq!(
        source.order.as_deref(),
        Some("0|h"),
        "source rank unchanged"
    );

    // Writes: subtask moves before the source's trash (guide §4).
    let order: Vec<&str> = changes
        .updated_tasks
        .iter()
        .map(|t| t.id.as_str())
        .collect();
    assert_eq!(order, ["venue", "invites", "offsite"]);

    let plan = &changes.updated_plans[0];
    assert!(!plan.task_ids.contains(&"offsite".to_string()));
    assert!(plan.project_ids.contains(&"new".to_string()));
}

#[test]
fn refusals_write_nothing() {
    let header = Task {
        task_type: Some(TaskType::Header),
        ..ranked("h", "0|a")
    };
    let template = Task {
        is_template: true,
        ..ranked("tpl", "0|b")
    };
    let instance = Task {
        template_id: Some("tpl".to_string()),
        ..ranked("inst", "0|c")
    };
    let done = Task {
        is_completed: true,
        ..ranked("done", "0|d")
    };
    let mut ws = ws(vec![header, template, instance, done], vec![]);
    let before = ws.tasks.clone();
    for (id, why) in [
        ("h", ConversionRefusal::Header),
        ("tpl", ConversionRefusal::Recurring),
        ("inst", ConversionRefusal::Recurring),
        ("done", ConversionRefusal::Finished),
        ("ghost", ConversionRefusal::Missing),
    ] {
        assert_eq!(
            promote_task(&mut ws, id, None, &ids(), NOW).unwrap_err(),
            why
        );
    }
    assert!(ws.projects.is_empty());
    assert_eq!(ws.tasks.len(), before.len());
}

/// "Website refresh": header, "Copy" (subtask "Hero text"), "Images", plus a
/// trashed task that stays with the project.
fn website(extra: Vec<Task>) -> WorkspaceData {
    let in_site = |id: &str, order: &str, parent: Option<&str>| Task {
        title: id.to_string(),
        project_id: Some("site".to_string()),
        parent_id: parent.map(str::to_string),
        ..ranked(id, order)
    };
    let mut tasks = vec![
        Task {
            task_type: Some(TaskType::Header),
            ..in_site("Header", "0|a", None)
        },
        in_site("Copy", "0|b", None),
        in_site("Hero text", "0|c", Some("Copy")),
        in_site("Images", "0|d", None),
        Task {
            is_trashed: true,
            ..in_site("Binned", "0|e", None)
        },
        ranked("elsewhere", "0|f"),
    ];
    tasks.extend(extra);
    ws(
        tasks,
        vec![Project {
            name: "Website refresh".to_string(),
            notes: Some("Brief".to_string()),
            description: Some("Legacy".to_string()),
            area_id: Some("work".to_string()),
            order: Some("0|m".to_string()),
            ..project("site", Some("work"))
        }],
    )
}

#[test]
fn project_becomes_a_task_with_subtasks_in_preorder() {
    let mut ws = website(vec![]);
    let changes = demote_project(
        &mut ws,
        "site",
        &LocationTarget::Area("work".to_string()),
        &ids(),
        NOW,
    )
    .unwrap();

    let new = &changes.added_tasks[0];
    assert_eq!(new.title, "Website refresh");
    assert_eq!(new.notes.as_deref(), Some("Brief\n\nLegacy"));
    assert_eq!(new.area_id.as_deref(), Some("work"));
    assert_eq!(new.area_name.as_deref(), Some("Work"));
    assert!(new.project_id.is_none() && new.is_anytime && !new.is_in_inbox);
    assert!(
        new.order.as_deref() > Some("0|f"),
        "tail of the task sequence"
    );
    assert_eq!(
        new.copy_attachments_from.as_ref().map(|c| &c.kind),
        Some(&crate::models::CopySource::Project)
    );

    let mut kids: Vec<&Task> = ws
        .tasks
        .iter()
        .filter(|t| t.parent_id.as_deref() == Some("new"))
        .collect();
    kids.sort_by(|a, b| a.order.cmp(&b.order));
    let titles: Vec<&str> = kids.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, ["Copy", "Hero text", "Images"]);
    assert!(kids.iter().all(|t| t.order > new.order && !t.is_trashed));
    assert!(
        kids.iter()
            .all(|t| t.area_id.as_deref() == Some("work") && t.project_id.is_none())
    );

    assert!(changes.deleted_task_ids.contains(&"Header".to_string()));
    assert!(
        get(&ws, "Binned").project_id.as_deref() == Some("site"),
        "trashed rows stay"
    );
    let site = ws.projects.iter().find(|p| p.id == "site").unwrap();
    assert!(site.is_trashed);
    assert_eq!(site.trashed_batch_id.as_deref(), Some("batch"));

    // A former subtask is written before its old parent (one level only).
    let order: Vec<&str> = changes
        .updated_tasks
        .iter()
        .map(|t| t.id.as_str())
        .collect();
    let pos = |id| order.iter().position(|o| *o == id).unwrap();
    assert!(pos("Hero text") < pos("Copy"));

    let plan = &changes.updated_plans[0];
    assert!(plan.task_ids.contains(&"new".to_string()));
    assert!(!plan.project_ids.contains(&"site".to_string()));
}

#[test]
fn demote_into_the_inbox_or_no_container_clears_it() {
    let mut ws = website(vec![]);
    let changes = demote_project(&mut ws, "site", &LocationTarget::Inbox, &ids(), NOW).unwrap();
    let new = &changes.added_tasks[0];
    assert!(new.is_in_inbox && new.area_id.is_none() && new.project_id.is_none());

    let mut ws = website(vec![]);
    let changes = demote_project(&mut ws, "site", &LocationTarget::NoProject, &ids(), NOW).unwrap();
    let new = &changes.added_tasks[0];
    assert!(!new.is_in_inbox && new.is_anytime && new.area_id.is_none());
}

#[test]
fn demoting_a_someday_project_makes_a_someday_task() {
    let mut ws = website(vec![]);
    ws.projects
        .iter_mut()
        .find(|p| p.id == "site")
        .unwrap()
        .is_someday_maybe = true;
    let changes = demote_project(&mut ws, "site", &LocationTarget::NoProject, &ids(), NOW).unwrap();
    let new = &changes.added_tasks[0];
    assert!(new.is_in_someday_maybe && !new.is_anytime);

    // An explicit Inbox target still wins.
    let mut ws = website(vec![]);
    ws.projects
        .iter_mut()
        .find(|p| p.id == "site")
        .unwrap()
        .is_someday_maybe = true;
    let changes = demote_project(&mut ws, "site", &LocationTarget::Inbox, &ids(), NOW).unwrap();
    assert!(changes.added_tasks[0].is_in_inbox);
}

#[test]
fn demote_into_a_project_makes_a_root_task_there() {
    let mut ws = website(vec![]);
    ws.projects.push(project("dest", Some("work")));
    let changes = demote_project(
        &mut ws,
        "site",
        &LocationTarget::Project("dest".to_string()),
        &ids(),
        NOW,
    )
    .unwrap();
    let new = &changes.added_tasks[0];
    assert_eq!(new.project_id.as_deref(), Some("dest"));
    assert!(new.parent_id.is_none());
    assert!(
        ws.tasks
            .iter()
            .filter(|t| t.parent_id.as_deref() == Some("new"))
            .all(|t| t.project_id.as_deref() == Some("dest"))
    );
}

#[test]
fn recurring_task_blocks_demote() {
    let held = Task {
        project_id: Some("site".to_string()),
        is_template: true,
        ..ranked("tpl", "0|g")
    };
    let mut ws = website(vec![held]);
    assert_eq!(
        demote_project(&mut ws, "site", &LocationTarget::NoProject, &ids(), NOW).unwrap_err(),
        ConversionRefusal::HoldsRecurring
    );
    assert!(!ws.projects[0].is_trashed);
}

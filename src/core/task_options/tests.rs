use serde_json::json;

use super::*;
use crate::core::commands::ChangeSet;
use crate::models::{Area, Project, Tag};

const AT: &str = "2026-09-21T12:00:00Z";

fn chase() -> CreateTaskAction {
    CreateTaskAction {
        gtd: FollowUpList::WaitingFor,
        title: "Chase: {title}".to_string(),
        ..CreateTaskAction::default()
    }
}

fn with_action(id: &str, action: &CreateTaskAction) -> Task {
    let mut task = Task {
        id: id.to_string(),
        title: format!("Send {id}"),
        order: Some("0|h".to_string()),
        is_anytime: true,
        ..Task::default()
    };
    task.set_on_complete_action(Some(action));
    task.options_edited = false;
    task
}

fn ws(tasks: Vec<Task>) -> WorkspaceData {
    WorkspaceData {
        areas: vec![Area {
            id: "A".into(),
            name: "Work".into(),
            ..Area::default()
        }],
        projects: vec![Project {
            id: "P".into(),
            name: "Launch".into(),
            area_id: Some("A".into()),
            ..Project::default()
        }],
        tasks,
        tags: vec![],
        plans: Vec::new(),
    }
}

fn tokens(title: &str) -> TokenSource<'_> {
    TokenSource {
        title,
        notes: None,
        project: None,
        area: None,
        due: None,
        completed_at: None,
    }
}

// ─── 1.1 parse / round-trip ─────────────────────────────────────────────────

#[test]
fn parse_skips_unknown_types_and_keeps_indices() {
    let options = json!({ "onComplete": [
        { "type": "webhook", "url": "x" },
        { "type": "createTask", "gtd": "waitingFor", "title": "Chase" },
        { "type": "createTask", "gtd": "bogus", "title": "Bad" },
    ]});
    let actions = parse_actions(Some(&options));
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].0, 1);
    assert_eq!(actions[0].1.gtd, FollowUpList::WaitingFor);
    assert_eq!(
        actions[0].1.inherit,
        Inherit::default(),
        "absent inherit = all on"
    );
}

#[test]
fn partial_inherit_defaults_missing_keys_on() {
    let options = json!({ "onComplete": [
        { "type": "createTask", "gtd": "inbox", "title": "t", "inherit": { "project": false } },
    ]});
    let a = &parse_actions(Some(&options))[0].1;
    assert!(!a.inherit.project && a.inherit.area && a.inherit.tags);
}

// ─── 1.2 tokens ─────────────────────────────────────────────────────────────

#[test]
fn every_token_expands() {
    let source = TokenSource {
        title: "T",
        notes: Some("N"),
        project: Some("P"),
        area: Some("A"),
        due: Some("2026-09-30T00:00:00Z"),
        completed_at: Some("2026-09-21"),
    };
    assert_eq!(
        expand_tokens(
            "{title}|{notes}|{project}|{area}|{due}|{completedDate}",
            &source
        ),
        "T|N|P|A|30/09/2026|21/09/2026"
    );
}

#[test]
fn missing_values_collapse_whitespace() {
    assert_eq!(
        expand_tokens("Chase {project} about {title}", &tokens("x")),
        "Chase about x"
    );
    assert_eq!(expand_tokens("  {area}  ", &tokens("x")), "");
}

#[test]
fn unknown_tokens_are_kept_and_case_matters() {
    assert_eq!(
        expand_tokens("{owner} {Title} {title}", &tokens("x")),
        "{owner} {Title} x"
    );
}

#[test]
fn an_expanded_value_is_not_expanded_again() {
    assert_eq!(expand_tokens("{title}", &tokens("{notes}")), "{notes}");
}

#[test]
fn titles_truncate_by_chars_and_fall_back_when_empty() {
    let source = Task {
        title: "é".repeat(300),
        ..Task::default()
    };
    let action = CreateTaskAction::default();
    let (title, _) = expand_for(&source, &action, &ws(vec![]), AT);
    assert_eq!(title.chars().count(), 255);

    let blank = CreateTaskAction {
        title: "{notes}".into(),
        ..CreateTaskAction::default()
    };
    let (title, notes) = expand_for(&source, &blank, &ws(vec![]), AT);
    assert_eq!(title, UNTITLED);
    assert_eq!(notes, None);
}

// ─── 1.3 build ──────────────────────────────────────────────────────────────

#[test]
fn follow_up_inherits_context_and_carries_only_origin() {
    let mut source = with_action("s", &chase());
    source.project_id = Some("P".into());
    source.area_id = Some("A".into());
    source.parent_id = Some("parent".into());
    source.tags = vec![Tag {
        id: "g".into(),
        ..Tag::default()
    }];
    let f = build_follow_up(&source, &chase(), &ws(vec![]), AT, "0|i".into());
    assert_eq!(f.title, "Chase: Send s");
    assert!(f.is_waiting_for && !f.is_anytime && !f.is_in_inbox);
    assert_eq!(f.project_id.as_deref(), Some("P"));
    assert_eq!(f.area_id.as_deref(), Some("A"));
    assert_eq!(f.tags.len(), 1);
    assert_eq!(f.parent_id, None, "subtask source → root follow-up");
    assert!(!f.is_completed && !f.is_logged);
    assert_eq!(
        f.options,
        Some(json!({ "origin": { "type": "onComplete", "taskId": "s", "at": AT } }))
    );
    assert!(f.options_edited, "the origin is pushed with the create");
    assert!(parse_actions(f.options.as_ref()).is_empty(), "never chains");
}

#[test]
fn inheritance_switched_off_keeps_the_area() {
    let action = CreateTaskAction {
        inherit: Inherit {
            project: false,
            area: true,
            tags: false,
        },
        ..chase()
    };
    let mut source = with_action("s", &action);
    source.project_id = Some("P".into());
    source.area_id = Some("A".into());
    let f = build_follow_up(&source, &action, &ws(vec![]), AT, "0|i".into());
    assert_eq!(f.project_id, None);
    assert_eq!(f.area_id.as_deref(), Some("A"));
    assert!(f.tags.is_empty());
}

#[test]
fn area_follows_the_project_even_with_inherit_area_off() {
    let action = CreateTaskAction {
        inherit: Inherit {
            project: true,
            area: false,
            tags: true,
        },
        ..chase()
    };
    let mut source = with_action("s", &action);
    source.project_id = Some("P".into());
    let f = build_follow_up(&source, &action, &ws(vec![]), AT, "0|i".into());
    assert_eq!(f.area_id.as_deref(), Some("A"));
}

#[test]
fn due_offset_counts_local_calendar_days() {
    let action = CreateTaskAction {
        due_offset_days: Some(3),
        ..chase()
    };
    let source = with_action("s", &action);
    let completed = chrono::Local
        .with_ymd_and_hms(2026, 9, 21, 23, 30, 0)
        .unwrap()
        .to_rfc3339();
    let f = build_follow_up(&source, &action, &ws(vec![]), &completed, "0|i".into());
    assert_eq!(f.due_date.as_deref(), Some("2026-09-24T00:00:00Z"));
}

#[test]
fn a_due_offset_past_the_calendar_gives_no_due_date() {
    for days in [u32::MAX, 4_000_000] {
        let action = CreateTaskAction {
            due_offset_days: Some(days),
            ..chase()
        };
        let source = with_action("s", &action);
        let f = build_follow_up(&source, &action, &ws(vec![]), AT, "0|i".into());
        assert_eq!(f.due_date, None, "{days}");
    }
}

use chrono::TimeZone;

// ─── 1.4 unmodified ─────────────────────────────────────────────────────────

#[test]
fn unmodified_until_title_notes_or_status_change() {
    let source = with_action("s", &chase());
    let space = ws(vec![]);
    let f = build_follow_up(&source, &chase(), &space, AT, "0|i".into());
    assert!(is_unmodified(&f, &source, &chase(), &space));

    let mut moved_date = f.clone();
    moved_date.due_date = Some("2027-01-01T00:00:00Z".into());
    assert!(is_unmodified(&moved_date, &source, &chase(), &space));

    let mut retitled = f.clone();
    retitled.title = "Other".into();
    assert!(!is_unmodified(&retitled, &source, &chase(), &space));

    let mut moved = f;
    gtd::apply_status(&mut moved, GtdStatus::Today);
    assert!(!is_unmodified(&moved, &source, &chase(), &space));
}

// ─── 1.5 writer ─────────────────────────────────────────────────────────────

#[test]
fn editing_preserves_other_content() {
    let original = json!({
        "subtaskCompletion": "independent",
        "onComplete": [
            { "type": "webhook", "url": "x" },
            { "type": "createTask", "gtd": "inbox", "title": "First", "extra": 7 },
            { "type": "createTask", "gtd": "today", "title": "Second" },
        ],
        "origin": { "type": "onComplete", "taskId": "o", "at": AT },
        "future": { "k": [1, 2] },
    });
    let mut task = Task {
        options: Some(original.clone()),
        ..Task::default()
    };
    let mut action = task.on_complete_action().unwrap();
    action.title = "Edited".into();
    task.set_on_complete_action(Some(&action));

    let mut expected = original;
    expected["onComplete"][1]["title"] = json!("Edited");
    expected["onComplete"][1]["inherit"] = json!({ "project": true, "area": true, "tags": true });
    expected["onComplete"][1]["flagged"] = json!(false);
    assert_eq!(task.options, Some(expected));
    assert!(task.options_edited);
}

#[test]
fn switching_the_only_action_off_writes_null() {
    let mut task = with_action("s", &chase());
    task.set_on_complete_action(None);
    assert_eq!(task.options, None);
    assert!(task.options_edited);
}

#[test]
fn switching_off_keeps_other_keys() {
    let mut task = with_action("s", &chase());
    task.set_completion_independent(true);
    task.set_on_complete_action(None);
    assert_eq!(
        task.options,
        Some(json!({ "subtaskCompletion": "independent" }))
    );
}

#[test]
fn an_unchanged_action_is_not_marked_edited() {
    let mut task = with_action("s", &chase());
    task.set_on_complete_action(Some(&chase()));
    assert!(!task.options_edited);
}

#[test]
fn validation_names_the_field() {
    let blank = CreateTaskAction {
        title: "  ".into(),
        ..chase()
    };
    assert_eq!(blank.validation_error(), Some("Title is required"));
    let far = CreateTaskAction {
        due_offset_days: Some(366),
        ..chase()
    };
    assert_eq!(far.validation_error(), Some("Due in must be 0–365 days"));
    assert_eq!(chase().validation_error(), None);
}

// ─── 2.1 post-step ──────────────────────────────────────────────────────────

fn complete(task: &Task) -> Task {
    Task {
        is_completed: true,
        completed_at: Some(AT.into()),
        ..task.clone()
    }
}

#[test]
fn completion_creates_and_ranks_distinctly_in_source_order() {
    let tasks: Vec<Task> = ["a", "b", "c"]
        .iter()
        .map(|id| with_action(id, &chase()))
        .collect();
    let before = tasks.clone();
    let mut space = ws(tasks.iter().map(complete).collect());
    let mut changes = ChangeSet {
        updated_tasks: tasks.iter().map(complete).collect(),
        ..ChangeSet::default()
    };
    let msg = apply_on_complete(&before, &mut space, &mut changes, AT);
    assert_eq!(msg.as_deref(), Some("Created 3 follow-up tasks"));
    let titles: Vec<_> = changes
        .added_tasks
        .iter()
        .map(|t| t.title.as_str())
        .collect();
    assert_eq!(titles, ["Chase: Send a", "Chase: Send b", "Chase: Send c"]);
    let mut ranks: Vec<_> = changes
        .added_tasks
        .iter()
        .map(|t| t.order.clone().unwrap())
        .collect();
    assert!(
        ranks.windows(2).all(|w| w[0] < w[1]),
        "ascending: {ranks:?}"
    );
    ranks.dedup();
    assert_eq!(ranks.len(), 3);
    assert!(ranks[0].as_str() > "0|h", "after the last ranked task");
    assert_eq!(space.tasks.len(), 6, "the workspace gains them too");
}

#[test]
fn subtask_follow_ups_precede_the_parents() {
    let parent = with_action("p", &chase());
    let mut child = with_action("c", &chase());
    child.parent_id = Some("p".into());
    let before = vec![parent.clone(), child.clone()];
    let mut space = ws(vec![complete(&parent), complete(&child)]);
    // The mirror appends the parent last, but a command may record it first.
    let mut changes = ChangeSet {
        updated_tasks: vec![complete(&parent), complete(&child)],
        ..ChangeSet::default()
    };
    apply_on_complete(&before, &mut space, &mut changes, AT);
    let titles: Vec<_> = changes
        .added_tasks
        .iter()
        .map(|t| t.title.as_str())
        .collect();
    assert_eq!(titles, ["Chase: Send c", "Chase: Send p"]);
}

#[test]
fn no_transition_and_follow_ups_fire_nothing() {
    let done = complete(&with_action("a", &chase()));
    let follow_up = build_follow_up(&done, &chase(), &ws(vec![]), AT, "0|i".into());
    let before = vec![done.clone(), follow_up.clone()];
    let mut space = ws(before.clone());
    let mut changes = ChangeSet {
        updated_tasks: vec![done, complete(&follow_up)],
        ..ChangeSet::default()
    };
    assert_eq!(
        apply_on_complete(&before, &mut space, &mut changes, AT),
        None
    );
    assert!(changes.added_tasks.is_empty());
}

#[test]
fn single_follow_up_feedback_names_title_and_list() {
    let a = with_action("a", &chase());
    let mut space = ws(vec![complete(&a)]);
    let mut changes = ChangeSet {
        updated_tasks: vec![complete(&a)],
        ..ChangeSet::default()
    };
    let msg = apply_on_complete(&[a], &mut space, &mut changes, AT);
    assert_eq!(
        msg.as_deref(),
        Some("Created \"Chase: Send a\" in Waiting For")
    );
}

#[test]
fn uncomplete_retracts_unmodified_and_keeps_edited() {
    let source = complete(&with_action("s", &chase()));
    let space0 = ws(vec![]);
    let clean = build_follow_up(&source, &chase(), &space0, AT, "0|i".into());
    let mut edited = build_follow_up(&source, &chase(), &space0, AT, "0|j".into());
    edited.title = "Chase harder".into();
    let mut done = build_follow_up(&source, &chase(), &space0, AT, "0|k".into());
    done.is_completed = true;
    let mut gone = build_follow_up(&source, &chase(), &space0, AT, "0|l".into());
    gone.is_trashed = true;
    gone.trashed_batch_id = Some("old".into());

    let reopened = Task {
        is_completed: false,
        completed_at: None,
        ..source.clone()
    };
    let before = vec![
        source,
        clean.clone(),
        edited.clone(),
        done.clone(),
        gone.clone(),
    ];
    let mut space = ws(vec![reopened.clone(), clean.clone(), edited, done, gone]);
    let mut changes = ChangeSet {
        updated_tasks: vec![reopened],
        ..ChangeSet::default()
    };
    let msg = apply_on_complete(&before, &mut space, &mut changes, AT);
    assert_eq!(
        msg.as_deref(),
        Some("Removed follow-up \"Chase: Send s\", kept 1 edited")
    );
    assert_eq!(changes.updated_tasks.len(), 2);
    let trashed = &changes.updated_tasks[1];
    assert_eq!(trashed.id, clean.id);
    assert!(trashed.is_trashed && trashed.trashed_batch_id.is_some());
    let old = space
        .tasks
        .iter()
        .find(|t| t.trashed_batch_id.as_deref() == Some("old"));
    assert!(old.is_some(), "already-trashed follow-up untouched");
    assert!(changes.added_tasks.is_empty());
}

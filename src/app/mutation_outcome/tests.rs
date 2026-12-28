use super::*;
use crate::app::DisplayItem;
use crate::app::feedback::SAVE_FAILED;
use crate::models::Task;
use crate::undo::EntitySnapshot;

fn task(id: &str, title: &str) -> Task {
    Task {
        id: id.to_string(),
        title: title.to_string(),
        is_in_inbox: true,
        ..Default::default()
    }
}

fn app() -> App {
    let mut app = App::new(
        vec![],
        vec![],
        vec![task("t1", "One"), task("t2", "Two")],
        vec![],
        None,
    );
    app.selected_column = 1;
    app
}

/// `t1` retitled, as a landed change with its undo record.
fn retitle_t1(app: &App) -> MutationOutcome {
    let mut workspace = app.data.full_workspace();
    let before = workspace.tasks[0].clone();
    workspace.tasks[0].title = "Uno".into();
    let after = workspace.tasks[0].clone();
    MutationOutcome {
        landed: Some(Landed {
            workspace,
            rebuild_sidebar: false,
        }),
        undo: Some(UndoRecord {
            label: "Edit task".into(),
            ops: vec![UndoOp::Update {
                before: EntitySnapshot::Task(Box::new(before)),
                after: EntitySnapshot::Task(Box::new(after)),
            }],
        }),
        ..MutationOutcome::default()
    }
}

fn undo_label(app: &App) -> Option<String> {
    let view = app
        .undo
        .history
        .resolve_undo_view(&app.current_view_key())?;
    app.undo.history.peek_undo(&view).map(|e| e.label.clone())
}

fn selected_task(app: &App) -> Option<String> {
    let i = app.task_list.state.selected()?;
    match app.get_grouped_tasks().get(i)? {
        DisplayItem::Task(t) => Some(t.id.clone()),
        _ => None,
    }
}

#[test]
fn a_landed_change_applies_the_workspace_and_records_undo() {
    let mut app = app();
    let outcome = retitle_t1(&app);

    app.apply_outcome(outcome);

    assert_eq!(app.data.tasks[0].title, "Uno");
    assert_eq!(undo_label(&app).as_deref(), Some("Edit task"));
}

#[test]
fn a_failed_write_changes_nothing_but_the_status_line() {
    let mut app = app();

    app.apply_outcome(MutationOutcome::save_failed(&anyhow::anyhow!("disk full")));

    assert_eq!(app.data.tasks[0].title, "One");
    assert_eq!(undo_label(&app), None);
    assert_eq!(app.undo.feedback.as_deref(), Some(SAVE_FAILED));
}

#[test]
fn an_undo_record_without_a_landed_change_is_not_recorded() {
    let mut app = app();
    let mut outcome = retitle_t1(&app);
    outcome.landed = None;

    app.apply_outcome(outcome);

    assert_eq!(undo_label(&app), None);
    assert_eq!(app.data.tasks[0].title, "One");
}

#[test]
fn no_feedback_leaves_the_status_line_alone() {
    let mut app = app();
    app.undo.feedback = Some("earlier".into());
    let outcome = retitle_t1(&app);

    app.apply_outcome(outcome);

    assert_eq!(app.undo.feedback.as_deref(), Some("earlier"));
}

#[test]
fn notice_feedback_is_shown_as_is() {
    let mut app = app();

    app.apply_outcome(MutationOutcome {
        feedback: Some(Feedback::Notice("Follow-up created".into())),
        ..MutationOutcome::default()
    });

    assert_eq!(app.undo.feedback.as_deref(), Some("Follow-up created"));
}

#[test]
fn select_task_effect_moves_the_cursor() {
    let mut app = app();
    app.select_task_row(Some("t1"));

    app.apply_outcome(MutationOutcome {
        effects: vec![UiEffect::SelectTask("t2".into())],
        ..MutationOutcome::default()
    });

    assert_eq!(selected_task(&app).as_deref(), Some("t2"));
}

#[test]
fn clear_marks_effect_drops_every_mark() {
    let mut app = app();
    app.select_task_row(Some("t1"));
    app.toggle_mark();
    assert!(!app.marks.is_empty());

    app.apply_outcome(MutationOutcome {
        effects: vec![UiEffect::ClearMarks],
        ..MutationOutcome::default()
    });

    assert!(app.marks.is_empty());
}

#[test]
fn the_context_holds_the_full_workspace_trashed_rows_included() {
    let mut app = app();
    let mut binned = task("t3", "Binned");
    binned.is_trashed = true;
    app.data.trashed_tasks.push(binned);

    let ctx = app.mutation_context();

    let ids: Vec<&str> = ctx.workspace.tasks.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["t1", "t2", "t3"]);
}

#[test]
fn a_deferred_undo_cools_down_and_requeues_without_touching_history() {
    let mut app = app();
    let outcome = retitle_t1(&app);
    app.apply_outcome(outcome);

    app.apply_outcome(MutationOutcome {
        deferred: Some(Deferred {
            elsewhere: false,
            retry_after: std::time::Duration::from_millis(300),
            dir: Direction::Undo,
        }),
        ..MutationOutcome::default()
    });

    assert!(app.undo.cooldown_until.is_some());
    assert!(matches!(
        app.take_next_mutation(),
        Some(crate::app::PendingMutation::Undo)
    ));
    assert_eq!(undo_label(&app).as_deref(), Some("Edit task"));
}

#[test]
fn a_history_step_moves_the_entry_to_the_redo_stack() {
    let mut app = app();
    let outcome = retitle_t1(&app);
    app.apply_outcome(outcome);
    let view = app.current_view_key();

    app.apply_outcome(MutationOutcome {
        history: Some(HistoryStep {
            dir: Direction::Undo,
            view: view.clone(),
            undone_tags: Vec::new(),
        }),
        ..MutationOutcome::default()
    });

    assert!(app.undo.history.peek_undo(&view).is_none());
    assert!(app.undo.history.peek_redo(&view).is_some());
}

#[test]
fn a_write_another_process_is_in_the_way_of_says_so() {
    let e = anyhow::Error::from(crate::file_lock::Busy).context("Failed to add task locally");
    let outcome = MutationOutcome::save_failed(&e);
    assert!(outcome.is_failure());
    assert!(outcome.feedback.unwrap().text().contains("close it"));
}

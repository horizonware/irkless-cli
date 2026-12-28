//! Pending mutation dispatcher.

use super::foreground::{Foreground, Transfer, wait_or_cancel};
use super::form_saves;
use super::refusals;
use super::{HistoryRequest, MutationHandler, QuickAddRequest, task_from_form};
use crate::app::feedback::Feedback;
use crate::app::mutation_outcome::MutationOutcome;
use crate::app::nav::keep_place::Place;
use crate::app::{App, PendingMutation, ReorderDrop};
use crate::core::commands::{AreaReorderPatch, ProjectReorderPatch, TaskReorderPatch};
use crate::core::entity::{EntityKind, HasId};
use crate::core::sanitize::sanitize_line;
use crate::undo::Direction;
use std::time::Instant;

/// Dispatch one queued mutation per call (the event loop calls it each tick);
/// returns whether one was handled. `ui` keeps the screen and keyboard going
/// while a file transfer runs.
pub(crate) async fn process_next_mutation_in(
    app: &mut App,
    handler: &dyn MutationHandler,
    ui: &mut dyn Foreground,
) -> bool {
    let Some(mutation) = app.take_next_mutation() else {
        app.loop_flags.dispatcher_wakeup = false;
        return false;
    };

    let form = app.take_sent_form(&mutation);
    if refusals::refused(app, &mutation)
        || form_saves::is_for_nothing(app, &mutation, form.as_ref())
    {
        app.loop_flags.dispatcher_wakeup = app.has_pending_mutations();
        return true;
    }
    let target = mutation.target().map(|(kind, id)| (kind, id.to_string()));

    // Creates rank their rows when they are applied: while a rank epoch
    // resync holds the gate, wait (retried next tick) so the ranks are
    // computed against the new epoch's set (spec "CLI Rank Epoch Resync").
    if app.sync.rank_gate.is_frozen()
        && matches!(
            mutation,
            PendingMutation::CreateTask(_) | PendingMutation::QuickAdd(_)
        )
    {
        app.requeue_mutation_front(mutation);
        return false;
    }

    let gone_on = place_gone_on_to(app, &mutation);

    let Some(mutation) = run_direct_call(app, handler, ui, mutation).await else {
        app.loop_flags.dispatcher_wakeup = app.has_pending_mutations();
        return true;
    };

    match mutation {
        PendingMutation::Undo => run_history(app, handler, Direction::Undo).await,
        PendingMutation::Redo => run_history(app, handler, Direction::Redo).await,
        PendingMutation::CreateTask(form) => {
            let task = task_from_form(app, &form);
            app.apply_outcome(
                handler
                    .handle_create_task(&app.context_for_new_tasks(), task)
                    .await,
            );
        }
        PendingMutation::EditTask(form) => app.apply_outcome(
            handler
                .handle_edit_task(&app.mutation_context(), form)
                .await,
        ),
        PendingMutation::QuickAdd(state) => {
            let request = QuickAddRequest::place(app, state);
            app.apply_outcome(
                handler
                    .handle_quick_add(&app.context_for_new_tasks(), request)
                    .await,
            );
        }
        PendingMutation::ReorderDrop(drop) => dispatch_reorder(app, handler, drop).await,
        PendingMutation::ToggleCompletion(id) => app.apply_outcome(
            handler
                .handle_toggle_completion(&app.mutation_context(), id)
                .await,
        ),
        PendingMutation::CompleteParent(id, choice) => {
            app.apply_outcome(
                handler
                    .handle_complete_parent(&app.mutation_context(), id, choice)
                    .await,
            );
            clamp_task_selection(app);
        }
        PendingMutation::MoveToStatusGroup(id, target) => {
            app.apply_outcome(
                handler
                    .handle_move_to_status_group(&app.mutation_context(), id, target)
                    .await,
            );
        }
        PendingMutation::ToggleFlag(id) => app.apply_outcome(
            handler
                .handle_toggle_flag(&app.mutation_context(), id)
                .await,
        ),
        PendingMutation::DeleteArea(id, mode) => {
            app.apply_outcome(
                handler
                    .handle_delete_area(&app.mutation_context(), id, mode)
                    .await,
            );
            if app.sidebar.index >= app.sidebar.items.len() {
                app.sidebar.index = app.sidebar.items.len().saturating_sub(1);
            }
            app.task_list.state.select(Some(0));
            app.update_info_items();
        }
        PendingMutation::UpdateNotes(id, notes) => {
            app.apply_outcome(
                handler
                    .handle_update_notes(&app.mutation_context(), id, notes)
                    .await,
            );
        }
        // Taken by `run_direct_call` above; the compiler can't see that.
        PendingMutation::ReconcileMissingAttachment(..)
        | PendingMutation::OpenAttachment(..)
        | PendingMutation::SaveAttachment(..)
        | PendingMutation::UploadAttachment(..)
        | PendingMutation::DeleteAttachment(..)
        | PendingMutation::SetRecurrence(_)
        | PendingMutation::StopRecurrence(..)
        | PendingMutation::FetchTemplateOf(_) => {
            unreachable!("direct calls are dispatched before this match")
        }
        PendingMutation::MoveTask(task_id, target) => {
            app.apply_outcome(
                handler
                    .handle_move_task(&app.mutation_context(), task_id, target)
                    .await,
            );
        }
        PendingMutation::MarkReviewed(project_id) => {
            app.apply_outcome(
                handler
                    .handle_mark_reviewed(&app.mutation_context(), project_id)
                    .await,
            );
        }
        PendingMutation::EditProject(id, edit) => {
            let patch = edit.onto(app.data.projects.iter().find(|row| row.id == id));
            app.apply_outcome(
                handler
                    .handle_edit_project(&app.mutation_context(), id, patch)
                    .await,
            );
        }
        PendingMutation::EditArea(id, edit) => {
            let patch = edit.onto(app.data.areas.iter().find(|row| row.id == id));
            app.apply_outcome(
                handler
                    .handle_edit_area(&app.mutation_context(), id, patch)
                    .await,
            );
        }
        PendingMutation::SaveTag(id, edit) => {
            let row = app
                .data
                .tags
                .iter()
                .find(|row| Some(&row.id) == id.as_ref());
            let patch = edit.onto(row);
            app.apply_outcome(
                handler
                    .handle_save_tag(&app.mutation_context(), id, patch)
                    .await,
            );
        }
        PendingMutation::DeleteTag(id) => {
            app.apply_outcome(handler.handle_delete_tag(&app.mutation_context(), id).await)
        }
        PendingMutation::CompleteProject(id, choice) => {
            app.apply_outcome(
                handler
                    .handle_complete_project(&app.mutation_context(), id, choice)
                    .await,
            );
        }
        PendingMutation::ReopenProject(id) => app.apply_outcome(
            handler
                .handle_reopen_project(&app.mutation_context(), id)
                .await,
        ),
        PendingMutation::PromoteTask(id, area_id) => {
            app.apply_outcome(
                handler
                    .handle_promote_task(&app.mutation_context(), id, area_id)
                    .await,
            );
        }
        PendingMutation::Bulk(action, ids) => {
            app.apply_outcome(
                handler
                    .handle_bulk(&app.mutation_context(), action, ids)
                    .await,
            );
            clamp_task_selection(app);
        }
        PendingMutation::DemoteProject(id, target) => {
            app.apply_outcome(
                handler
                    .handle_demote_project(&app.mutation_context(), id, target)
                    .await,
            );
        }
        PendingMutation::UpdateTaskTags(task_id, tags) => {
            app.apply_outcome(
                handler
                    .handle_update_task_tags(&app.mutation_context(), task_id, tags)
                    .await,
            );
        }
        PendingMutation::SetGtdFlag(task_id, flag) => {
            app.apply_outcome(
                handler
                    .handle_set_gtd_flag(&app.mutation_context(), task_id, flag)
                    .await,
            );
        }
        PendingMutation::CreateEntity(payload) => app.apply_outcome(
            handler
                .handle_create_entity(&app.mutation_context(), payload)
                .await,
        ),
        PendingMutation::SaveCollection(data) => app.apply_outcome(
            handler
                .handle_save_collection(&app.mutation_context(), data)
                .await,
        ),
        PendingMutation::WritePlans(write) => app.apply_outcome(
            handler
                .handle_write_plans(&app.mutation_context(), write)
                .await,
        ),
        PendingMutation::CleanupLogbook => app.apply_outcome(
            handler
                .handle_cleanup_logbook(&app.mutation_context())
                .await,
        ),
        PendingMutation::AutoLogbook(days) => run_auto_logbook(app, handler, days).await,
        PendingMutation::UncompleteLogbook(task_id) => {
            app.apply_outcome(
                handler
                    .handle_uncomplete_logbook(&app.mutation_context(), task_id)
                    .await,
            );
        }
        PendingMutation::TrashTask(id) => {
            app.apply_outcome(handler.handle_trash_task(&app.mutation_context(), id).await);
            clamp_task_selection(app);
        }
        PendingMutation::TrashProject(id, mode) => {
            app.apply_outcome(
                handler
                    .handle_trash_project(&app.mutation_context(), id, mode)
                    .await,
            );
            clamp_sidebar_selection(app);
        }
        PendingMutation::Restore(targets) => {
            app.apply_outcome(
                handler
                    .handle_restore(&app.mutation_context(), targets)
                    .await,
            );
            clamp_task_selection(app);
            clamp_sidebar_selection(app);
        }
        PendingMutation::RestoreBatch(batch_id) => {
            app.apply_outcome(
                handler
                    .handle_restore_batch(&app.mutation_context(), batch_id)
                    .await,
            );
            clamp_task_selection(app);
            clamp_sidebar_selection(app);
        }
        PendingMutation::PermanentDelete(target) => {
            app.apply_outcome(
                handler
                    .handle_permanent_delete(&app.mutation_context(), target)
                    .await,
            );
            clamp_task_selection(app);
            clamp_sidebar_selection(app);
        }
        PendingMutation::EmptyTrash => {
            app.apply_outcome(handler.handle_empty_trash(&app.mutation_context()).await);
            clamp_task_selection(app);
            clamp_sidebar_selection(app);
        }
        PendingMutation::DeleteHeader(id) => {
            app.apply_outcome(
                handler
                    .handle_delete_header(&app.mutation_context(), id)
                    .await,
            );
            clamp_task_selection(app);
        }
    }
    if let Some(place) = gone_on {
        app.return_to_after_own_change(&place);
    }
    if let (Some(form), Some((kind, id))) = (form, target) {
        form_saves::done(app, form, (kind, &id));
    }
    app.loop_flags.dispatcher_wakeup = app.has_pending_mutations();
    true // Mutation handled, continue loop
}

/// Where the cursor is, if it has left the tasks that `mutation`, which had to
/// wait, changes: it stays there. On one of them it keeps its row instead, so
/// the next task moves up to it.
fn place_gone_on_to(app: &App, mutation: &PendingMutation) -> Option<Place> {
    let focused = app.focused_task_id()?;
    let is_about_it = match mutation {
        PendingMutation::Bulk(_, ids) => ids.contains(&focused),
        _ => match mutation.target()? {
            (EntityKind::Tasks, id) => id == focused,
            _ => return None,
        },
    };
    (!is_about_it).then(|| app.place())
}

/// Undo/redo, App half: honour the sync-race guard's cooldown, resolve the
/// view (per-view, cross-view fallback) and peek its entry; the handler
/// replays it and the outcome moves it between stacks only if it all landed.
pub(crate) async fn run_history(app: &mut App, handler: &dyn MutationHandler, dir: Direction) {
    // An active post-block cooldown: re-arm and return cheaply without
    // re-checking the store every tick.
    if let Some(t) = app.undo.cooldown_until {
        if Instant::now() < t {
            app.requeue_mutation_front(match dir {
                Direction::Undo => PendingMutation::Undo,
                Direction::Redo => PendingMutation::Redo,
            });
            return;
        }
        app.undo.cooldown_until = None;
    }
    let cur = app.current_view_key();
    let resolved = match dir {
        Direction::Undo => app.undo.history.resolve_undo_view(&cur),
        Direction::Redo => app.undo.history.resolve_redo_view(&cur),
    };
    let Some(view) = resolved else {
        app.apply_outcome(MutationOutcome {
            feedback: Some(match dir {
                Direction::Undo => Feedback::NothingToUndo,
                Direction::Redo => Feedback::NothingToRedo,
            }),
            ..MutationOutcome::default()
        });
        return;
    };
    let peeked = match dir {
        Direction::Undo => app.undo.history.peek_undo(&view),
        Direction::Redo => app.undo.history.peek_redo(&view),
    };
    let Some(entry) = peeked.cloned() else { return };
    let quitting = app.loop_flags.should_quit;
    app.undo.history.forget_undone_tags(&app.data.tags);
    let request = HistoryRequest {
        dir,
        view,
        entry,
        may_wait_elsewhere: app.undo.elsewhere.is_allowed(Instant::now(), quitting),
        undone_tags: app.undo.history.undone_tags().to_vec(),
    };
    let outcome = handler
        .handle_history(&app.mutation_context(), request)
        .await;
    let place = outcome.landed.is_some().then(|| app.place());
    app.apply_outcome(outcome);
    if let Some(place) = place {
        app.return_to_after_own_change(&place);
    }
}

/// Hand a reorder drop to its handler as the matching rank patch, with the row
/// as it was before it: so only what the drop changed counts as changed.
async fn dispatch_reorder(app: &mut App, handler: &dyn MutationHandler, drop: ReorderDrop) {
    match drop {
        ReorderDrop::Task {
            task_id,
            new_order,
            new_project_id,
            new_area_id,
            new_parent,
            restore_status,
            carried,
            before,
        } => {
            let mut ctx = app.mutation_context();
            put_back(&mut ctx.workspace.tasks, before);
            app.apply_outcome(
                handler
                    .handle_reorder_task(
                        &ctx,
                        task_id,
                        TaskReorderPatch {
                            order: new_order,
                            project_id: new_project_id,
                            area_id: new_area_id,
                            parent: new_parent,
                            restore_status,
                            carried,
                        },
                    )
                    .await,
            );
        }
        ReorderDrop::Project {
            project_id,
            new_order,
            new_area_id,
            before,
        } => {
            let mut ctx = app.mutation_context();
            put_back(&mut ctx.workspace.projects, before);
            app.apply_outcome(
                handler
                    .handle_reorder_project(
                        &ctx,
                        project_id,
                        ProjectReorderPatch {
                            order: new_order,
                            area_id: new_area_id,
                        },
                    )
                    .await,
            );
        }
        ReorderDrop::Area { area_id, new_order } => {
            app.apply_outcome(
                handler
                    .handle_reorder_area(
                        &app.mutation_context(),
                        area_id,
                        AreaReorderPatch { order: new_order },
                    )
                    .await,
            );
        }
    }
}

fn put_back<T: HasId>(rows: &mut [T], before: Option<Box<T>>) {
    if let Some(before) = before
        && let Some(row) = rows.iter_mut().find(|row| row.id() == before.id())
    {
        *row = *before;
    }
}

/// The auto sweep (`cli-auto-logbook`).
async fn run_auto_logbook(app: &mut App, handler: &dyn MutationHandler, days: u32) {
    if app.auto_logbook_blocked() {
        // Never sweep a cache a reload or reorder is about to replace.
        app.rearm_auto_logbook();
        return;
    }
    let outcome = handler
        .handle_auto_logbook(&app.mutation_context(), days, chrono::Utc::now())
        .await;
    let place = outcome.landed.is_some().then(|| app.place());
    app.apply_outcome(outcome);
    if let Some(place) = place {
        // Rows left the list without a keypress.
        clamp_task_selection(app);
        clamp_sidebar_selection(app);
        app.return_to(&place);
    }
}

/// Run an attachment call, a read or a repeat-rule call — the server writes
/// these directly, or nothing is written (rule writes also clear their
/// in-flight ids afterwards). Returns the mutation untouched when it is not
/// one of them.
async fn run_direct_call(
    app: &mut App,
    handler: &dyn MutationHandler,
    ui: &mut dyn Foreground,
    mutation: PendingMutation,
) -> Option<PendingMutation> {
    match mutation {
        PendingMutation::ReconcileMissingAttachment(missing) => app.apply_outcome(
            handler
                .handle_reconcile_missing_attachment(&app.mutation_context(), missing)
                .await,
        ),
        PendingMutation::OpenAttachment(parent, attachment) => {
            open_attachment(app, handler, ui, parent, attachment).await;
        }
        PendingMutation::SaveAttachment(parent, attachment, target) => {
            super::save_attachment::dispatch(app, handler, ui, parent, attachment, target).await;
        }
        PendingMutation::UploadAttachment(parent, path) => {
            upload_attachment(app, handler, ui, parent, path).await;
        }
        PendingMutation::DeleteAttachment(parent, id) => {
            app.apply_outcome(
                handler
                    .handle_delete_attachment(&app.mutation_context(), parent, id)
                    .await,
            );
        }
        PendingMutation::SetRecurrence(write) => {
            let ids = [write.target_id.clone(), write.focus_id.clone()];
            app.apply_outcome(
                handler
                    .handle_set_recurrence(&app.mutation_context(), *write)
                    .await,
            );
            app.repeat.finish(&[&ids[0], &ids[1]]);
        }
        PendingMutation::StopRecurrence(template_id, focus_id) => {
            app.apply_outcome(
                handler
                    .handle_stop_recurrence(&app.mutation_context(), template_id.clone())
                    .await,
            );
            app.repeat.finish(&[&template_id, &focus_id]);
        }
        PendingMutation::FetchTemplateOf(instance_id) => {
            app.apply_outcome(
                handler
                    .handle_fetch_template(&app.mutation_context(), instance_id)
                    .await,
            );
        }
        other => return Some(other),
    }
    None
}

/// Keep `task_list.state.select` on a valid row after the list shrank: in
/// range, and on a selectable row (never a header, spacer or Forecast
/// repeat). Steps back to the nearest selectable row first, then forward; a
/// list with none keeps the clamped index.
fn clamp_task_selection(app: &mut App) {
    if let Some(sel) = app.task_list.state.selected() {
        let items = app.get_grouped_tasks();
        let grouped = app.status_grouping_active();
        let selectable = |i: &usize| items[*i].is_selectable(grouped);
        let at = sel.min(items.len().saturating_sub(1));
        let at = if at < items.len() && selectable(&at) {
            at
        } else {
            (0..at)
                .rev()
                .find(selectable)
                .or_else(|| (at + 1..items.len()).find(selectable))
                .unwrap_or(at)
        };
        app.task_list.state.select(Some(at));
    }
    app.update_info_items();
}

/// Keep the sidebar cursor on a valid row after the sidebar was rebuilt.
fn clamp_sidebar_selection(app: &mut App) {
    if app.sidebar.index >= app.sidebar.items.len() {
        app.sidebar.index = app.sidebar.items.len().saturating_sub(1);
    }
}

/// `UploadAttachment`. A cancelled one changes nothing here: the attachment
/// is cached only once the server has confirmed it, and if the file did
/// arrive the next sync brings it.
async fn upload_attachment(
    app: &mut App,
    handler: &dyn MutationHandler,
    ui: &mut dyn Foreground,
    parent: crate::core::attachments::AttachParent,
    path: std::path::PathBuf,
) {
    let name = shown_file_name(&path);
    let transfer = Transfer {
        status: &format!("Uploading (Esc cancels): {name}"),
        finishing: Some("Finishing upload, then quitting. Esc cancels, q quits now"),
        client: handler.image_client().map(AsRef::as_ref),
    };
    let ctx = app.mutation_context();
    let call = handler.handle_upload_attachment(&ctx, parent, path);
    let outcome = wait_or_cancel(app, ui, transfer, call).await;
    let quitting = app.loop_flags.should_quit;
    if let Some(outcome) = outcome {
        let attached = !outcome.effects.is_empty();
        app.apply_outcome(outcome);
        // The status line of an app that is closing is never read.
        if quitting && !attached {
            let why = app.undo.feedback.clone().unwrap_or_default();
            app.attach
                .exit_notes
                .push(format!("Not attached: {name}: {why}"));
        }
        return;
    }
    if quitting {
        app.attach.exit_notes.push(format!(
            "Upload cancelled; the file may still have arrived: {name}"
        ));
        let unsent = app.drop_queued_uploads();
        let unsent = unsent.iter().map(|path| shown_file_name(path));
        let notes = unsent.map(|name| format!("Not uploaded: {name}"));
        app.attach.exit_notes.extend(notes);
    }
    // The status line can be about 30 columns wide: what matters goes first.
    app.undo.feedback = Some(format!("Cancelled; may have arrived: {name}"));
}

fn shown_file_name(path: &std::path::Path) -> String {
    sanitize_line(&path.file_name().unwrap_or_default().to_string_lossy())
}

/// `OpenAttachment`: get the bytes (this run's written file, the image
/// preview cache, else a download) and open them (`att-viewers`). A 404
/// reconciles the parent exactly as the image preview does.
async fn open_attachment(
    app: &mut App,
    handler: &dyn MutationHandler,
    ui: &mut dyn Foreground,
    parent: crate::core::attachments::AttachParent,
    attachment: crate::models::Attachment,
) {
    if app.attach.files.existing(&attachment.id).is_some() {
        app.show_fetched_attachment(&attachment, None);
        return;
    }
    if let Some(bytes) = app.cached_attachment_bytes(&attachment) {
        app.show_fetched_attachment(&attachment, Some(&bytes));
        return;
    }
    let Some(client) = handler.image_client().map(AsRef::as_ref) else {
        app.undo.feedback = Some("Opening attachments needs a connection".to_string());
        return;
    };
    // Draw "Opening…" first: requeue once, download on the next tick. Reads
    // are bounded (a size cap and a stall timeout) and can be cancelled.
    if app.announce_download(&attachment) {
        app.requeue_mutation_front(PendingMutation::OpenAttachment(parent, attachment));
        return;
    }
    let limit = crate::app::attachments::viewer::download_limit(&attachment);
    let stall = crate::app::attachments::viewer::DOWNLOAD_STALL;
    let name = attachment.filename.as_deref().unwrap_or("attachment");
    let transfer = Transfer {
        status: &format!("Opening (Esc cancels): {}", sanitize_line(name)),
        finishing: None,
        client: Some(client),
    };
    let call = client.download_attachment(&attachment.id, limit, stall);
    let Some(downloaded) = wait_or_cancel(app, ui, transfer, call).await else {
        app.undo.feedback = Some("Download cancelled".to_string());
        return;
    };
    match downloaded {
        Ok(download) => {
            if download.truncated {
                log::debug!("download of {} stopped at the text cap", attachment.id);
            }
            app.show_fetched_attachment(&attachment, Some(&download.bytes));
        }
        Err(e) if e.downcast_ref::<crate::api::AttachmentMissing>().is_some() => {
            app.apply_outcome(
                handler
                    .handle_missing_attachment(&app.mutation_context(), parent, attachment)
                    .await,
            );
        }
        Err(e) => {
            log::warn!("download attachment {}: {e:#}", attachment.id);
            app.undo.feedback = Some(format!("Couldn't download the attachment: {e}"));
        }
    }
}

/// [`process_next_mutation_in`] with nobody at the keyboard.
#[cfg(test)]
pub(crate) async fn process_next_mutation(app: &mut App, handler: &dyn MutationHandler) -> bool {
    struct Unattended;
    impl Foreground for Unattended {
        fn tick(&mut self, _: &mut App) -> super::foreground::Wish {
            super::foreground::Wish::Continue
        }
    }
    process_next_mutation_in(app, handler, &mut Unattended).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::account::AccountStanding;
    use crate::models::Task;
    use crate::runtime::mutations::MockHandler;

    fn task(id: &str) -> Task {
        Task {
            id: id.to_string(),
            title: "Task".to_string(),
            is_in_inbox: true,
            ..Default::default()
        }
    }

    fn app_with_task() -> App {
        App::new(vec![], vec![], vec![task("t1")], vec![], None)
    }

    #[tokio::test]
    async fn dispatches_a_pending_toggle() {
        let mut app = app_with_task();
        app.enqueue_mutation(PendingMutation::ToggleFlag("t1".to_string()));

        let handled = process_next_mutation(&mut app, &MockHandler).await;

        assert!(handled);
        assert!(!app.has_pending_mutations());
        assert!(app.data.tasks[0].is_flagged);
        assert!(!app.loop_flags.should_quit);
    }

    #[tokio::test]
    async fn a_lapsed_account_refuses_local_edits_and_says_why() {
        for standing in [
            AccountStanding::ReadOnly { until: None },
            AccountStanding::Locked,
        ] {
            let mut app = app_with_task();
            app.sync.account = standing.clone();
            app.enqueue_mutation(PendingMutation::ToggleFlag("t1".to_string()));
            app.enqueue_mutation(PendingMutation::Undo);

            assert!(process_next_mutation(&mut app, &MockHandler).await);
            assert!(process_next_mutation(&mut app, &MockHandler).await);

            assert!(
                !app.data.tasks[0].is_flagged,
                "{standing:?}: nothing written"
            );
            assert!(!app.has_pending_mutations());
            assert_eq!(app.undo.feedback, standing.notice());
        }
    }

    #[tokio::test]
    async fn a_lapsed_account_still_runs_reads() {
        let mut app = app_with_task();
        app.sync.account = AccountStanding::Locked;
        app.enqueue_mutation(PendingMutation::FetchTemplateOf("t1".to_string()));

        assert!(process_next_mutation(&mut app, &MockHandler).await);

        assert_ne!(app.undo.feedback, AccountStanding::Locked.notice());
    }

    #[tokio::test]
    async fn attachment_mutations_record_no_undo() {
        let mut app = app_with_task();
        app.enqueue_mutation(PendingMutation::UploadAttachment(
            crate::core::attachments::AttachParent::Task("t1".to_string()),
            std::path::PathBuf::from("/nope"),
        ));
        app.enqueue_mutation(PendingMutation::DeleteAttachment(
            crate::core::attachments::AttachParent::Task("t1".to_string()),
            "a1".to_string(),
        ));

        assert!(process_next_mutation(&mut app, &MockHandler).await);
        assert!(process_next_mutation(&mut app, &MockHandler).await);

        assert!(!app.has_pending_mutations());
        assert!(
            app.undo
                .history
                .peek_undo(&app.current_view_key())
                .is_none()
        );
        assert!(app.undo.feedback.as_deref().unwrap().contains("connection"));
    }

    /// A sweep with nothing to log lands nothing.
    #[tokio::test]
    async fn an_auto_logbook_sweep_logs_only_stale_completions() {
        let mut app = app_with_task();
        app.enqueue_mutation(PendingMutation::AutoLogbook(7));
        assert!(process_next_mutation(&mut app, &MockHandler).await);

        let mut done = task("t2");
        done.is_completed = true;
        done.completed_at = Some((chrono::Utc::now() - chrono::Duration::days(30)).to_rfc3339());
        app.data.tasks.push(done);
        app.enqueue_mutation(PendingMutation::AutoLogbook(7));
        assert!(process_next_mutation(&mut app, &MockHandler).await);
        assert!(app.data.tasks.iter().any(|t| t.id == "t2" && t.is_logged));
    }

    /// The sweep is automatic: a lapse between queueing and dispatch drops
    /// it without the refusal notice the user never asked for.
    #[tokio::test]
    async fn a_lapsed_account_drops_an_auto_logbook_sweep_silently() {
        let mut app = app_with_task();
        app.sync.account = AccountStanding::Locked;
        app.enqueue_mutation(PendingMutation::AutoLogbook(7));

        assert!(process_next_mutation(&mut app, &MockHandler).await);

        assert_eq!(app.undo.feedback, None);
        assert!(!app.has_pending_mutations());
    }

    #[tokio::test]
    async fn rule_writes_record_no_undo_and_release_the_busy_ids() {
        let mut app = app_with_task();
        let write = crate::app::RecurrenceWrite {
            target_id: "t1".to_string(),
            focus_id: "t1".to_string(),
            config: crate::core::recurrence::RepeatConfig::default(),
            timezone: "UTC".to_string(),
        };
        app.repeat.begin(&["t1", "tpl"]);
        app.enqueue_mutation(PendingMutation::SetRecurrence(Box::new(write)));
        app.enqueue_mutation(PendingMutation::StopRecurrence(
            "tpl".to_string(),
            "t1".to_string(),
        ));
        app.enqueue_mutation(PendingMutation::FetchTemplateOf("t1".to_string()));

        for _ in 0..3 {
            assert!(process_next_mutation(&mut app, &MockHandler).await);
        }

        assert!(!app.has_pending_mutations());
        assert!(!app.repeat_busy("t1") && !app.repeat_busy("tpl"));
        assert!(
            app.undo
                .history
                .peek_undo(&app.current_view_key())
                .is_none()
        );
        assert!(app.undo.feedback.as_deref().unwrap().contains("connection"));
    }

    #[tokio::test]
    async fn undo_takes_priority_over_entity_mutations() {
        let mut app = app_with_task();
        app.enqueue_mutation(PendingMutation::Undo);
        app.enqueue_mutation(PendingMutation::ToggleFlag("t1".to_string()));

        let handled = process_next_mutation(&mut app, &MockHandler).await;

        assert!(handled);
        assert!(app.has_pending_mutations());
        assert!(!app.data.tasks[0].is_flagged);
        assert_eq!(app.undo.feedback.as_deref(), Some("Nothing to undo"));
    }

    #[tokio::test]
    async fn dispatcher_wakeup_does_not_clear_quit_intent() {
        let mut app = app_with_task();
        app.loop_flags.should_quit = true;
        app.enqueue_mutation(PendingMutation::ToggleFlag("t1".to_string()));

        let handled = process_next_mutation(&mut app, &MockHandler).await;

        assert!(handled);
        assert!(app.loop_flags.should_quit);
        assert!(!app.loop_flags.dispatcher_wakeup);
        assert!(app.data.tasks[0].is_flagged);
    }

    #[tokio::test]
    async fn open_attachment_uses_cached_bytes_and_needs_a_client_otherwise() {
        use crate::app::attachments::temp::ViewerFiles;
        use crate::core::attachments::AttachParent;
        let att = |id: &str, name: &str| crate::models::Attachment {
            id: id.to_string(),
            filename: Some(name.to_string()),
            file_path: None,
            thumbnail_path: None,
            mime_type: None,
            size: None,
            expires_at: None,
            expired_at: None,
        };
        let parent = AttachParent::Task("t1".to_string());

        // No client (the mock handler), nothing cached: a clear message.
        let mut app = app_with_task();
        app.enqueue_mutation(PendingMutation::OpenAttachment(
            parent.clone(),
            att("a1", "notes.md"),
        ));
        assert!(process_next_mutation(&mut app, &MockHandler).await);
        assert_eq!(
            app.undo.feedback.as_deref(),
            Some("Opening attachments needs a connection")
        );
        assert!(matches!(app.input_mode, crate::app::InputMode::Normal));

        // Bytes the image preview already holds open without a download.
        let root = tempfile::TempDir::new().unwrap();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = std::sync::Arc::clone(&seen);
        app.attach.files = ViewerFiles::new(
            root.path().to_path_buf(),
            Box::new(move |p| {
                sink.lock().unwrap().push(p.to_path_buf());
                Ok(())
            }),
        );
        app.image_preview.cache.insert(
            crate::app::attachments::preview_cache_key("a2"),
            b"\x89PNG".to_vec(),
        );
        app.enqueue_mutation(PendingMutation::OpenAttachment(
            parent,
            att("a2", "photo.png"),
        ));
        assert!(process_next_mutation(&mut app, &MockHandler).await);
        assert_eq!(
            app.undo.feedback.as_deref(),
            Some("Opened photo.png in the system viewer")
        );
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    /// Bulk-trashing the bottom rows of Forecast must not park the cursor on
    /// the trailing repeat (empty info pane, dead keys): the clamp steps to
    /// the nearest real row, back first.
    #[tokio::test]
    async fn trashing_the_bottom_rows_never_parks_the_cursor_on_a_repeat() {
        use crate::app::{DisplayItem, ForecastInterval, SidebarItem, SidebarView};
        use crate::core::commands::BulkAction;
        use serde_json::json;
        let day = |n: i64| {
            (chrono::Local::now().date_naive() + chrono::Duration::days(n))
                .format("%Y-%m-%d")
                .to_string()
        };
        let row = |v: serde_json::Value| -> Task { serde_json::from_value(v).unwrap() };
        let mut app = App::new(
            vec![],
            vec![],
            vec![
                row(json!({"id": "keep", "title": "keep", "dueDate": day(0)})),
                row(json!({"id": "b1", "title": "b1", "dueDate": day(1)})),
                row(json!({"id": "b2", "title": "b2", "dueDate": day(1)})),
                row(
                    json!({"id": "s", "title": "s", "isTemplate": true, "isRecurring": true,
                    "recurrence": {"repeatMode": "schedule", "rruleString": "FREQ=DAILY",
                        "dateAnchor": "due_date", "dtstart": day(1), "until": day(1),
                        "exdates": []}}),
                ),
            ],
            vec![],
            None,
        );
        app.sidebar.view = SidebarView::Forecast;
        app.rebuild_sidebar();
        app.sidebar.index = app
            .sidebar
            .items
            .iter()
            .position(|i| {
                matches!(
                    i,
                    SidebarItem::ForecastInterval(ForecastInterval::Next14Days, _)
                )
            })
            .expect("Next 14 Days row");
        app.selected_column = 1;
        let items = app.get_grouped_tasks();
        let last_real = items
            .iter()
            .rposition(|i| matches!(i, DisplayItem::Task(t) if t.id == "b2"))
            .expect("b2 listed");
        assert!(
            matches!(items.last(), Some(DisplayItem::Ghost(_))),
            "a repeat trails the list"
        );
        app.task_list.state.select(Some(last_real));
        let on_a_real_row = |app: &App| {
            let at = app.task_list.state.selected().expect("a selection");
            app.get_grouped_tasks()
                .get(at)
                .is_some_and(|i| i.is_selectable(false))
        };

        // A single trash (no sidebar rebuild): the clamp alone moves it.
        app.enqueue_mutation(PendingMutation::TrashTask("b2".to_string()));
        assert!(process_next_mutation(&mut app, &MockHandler).await);
        assert!(on_a_real_row(&app));
        assert_eq!(app.focused_task_id().as_deref(), Some("b1"));

        // A bulk trash of the bottom row: back to the row before it.
        let trash = BulkAction::Trash {
            batch_id: "batch".to_string(),
        };
        app.enqueue_mutation(PendingMutation::Bulk(trash, vec!["b1".to_string()]));
        assert!(process_next_mutation(&mut app, &MockHandler).await);
        assert!(on_a_real_row(&app));
        assert_eq!(app.focused_task_id().as_deref(), Some("keep"));
    }
}

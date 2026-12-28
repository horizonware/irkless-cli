//! Mutation dispatch and handlers for the TUI runtime.

mod attachments;
mod commit;
mod dispatch;
mod foreground;
mod handler;
mod mock_handler;
mod recurrence;
mod refusals;
mod save_attachment;
mod store_handler;

pub(crate) use commit::Commit;
#[cfg(test)]
pub(crate) use dispatch::process_next_mutation;
pub(crate) use dispatch::process_next_mutation_in;
pub(crate) use foreground::{Foreground, Wish};
pub(super) use foreground::{leave_exit_note, take_exit_note};
pub(crate) use handler::MutationHandler;
pub(crate) use mock_handler::MockHandler;
pub(crate) use store_handler::StoreHandler;

use crate::app::mutation_outcome::{MutationContext, MutationOutcome, UiEffect};
use crate::app::{self, App};
use crate::core::{
    commands::{self, TaskEditLocation, TaskEditPatch},
    gtd::{self, GtdStatus},
};
use crate::models::{Collection, Task, TaskType};

use crate::app::status_for_create_location;

/// Build a header task. Headers are regular tasks with a header discriminator:
/// visual dividers that inherit project/area from the anchor task and carry no GTD flags.
fn build_header_task(
    id: String,
    title: String,
    order: String,
    project_id: Option<String>,
    area_id: Option<String>,
    now: &str,
) -> Task {
    Task {
        id,
        title,
        is_completed: false,
        completion: None,
        order: Some(order),
        project_id,
        project_name: None,
        area_id,
        area_name: None,
        parent_id: None,
        start_date: None,
        due_date: None,
        notes: None,
        tags: vec![],
        attachments: vec![],
        subtasks: vec![],
        reminders: vec![],
        is_flagged: false,
        is_overdue: false,
        is_in_inbox: false,
        is_in_today: false,
        is_scheduled: false,
        is_anytime: false,
        is_in_someday_maybe: false,
        is_waiting_for: false,
        is_delegated: false,
        created_at: Some(now.to_string()),
        updated_at: Some(now.to_string()),
        completed_at: None,
        is_recurring: false,
        is_template: false,
        template_id: None,
        instance_number: None,
        occurrence_date: None,
        recurrence: None,
        is_logged: false,
        logged_area_name: None,
        logged_project_name: None,
        logged_parent_title: None,
        options: None,
        options_edited: false,
        task_type: Some(TaskType::Header),
        is_trashed: false,
        trashed_at: None,
        trashed_batch_id: None,
        is_context_parent: false,
        is_inbox_departure: false,
        copy_attachments_from: None,
    }
}

/// The task a create form makes, placed against the visible list.
pub(crate) fn task_from_form(app: &App, form: &app::TaskFormState) -> Task {
    let notes_text: String = form.notes_state.lines.flatten(&Some('\n')).iter().collect();
    let now = chrono::Utc::now().to_rfc3339();
    let mut task = Task {
        id: uuid::Uuid::new_v4().to_string(),
        title: form.title.clone(),
        is_completed: false,
        completion: None,
        order: Some(app.calculate_new_task_order()),
        project_id: match &form.location {
            Some(app::SidebarItem::Project(id)) => Some(id.clone()),
            _ => None,
        },
        project_name: None,
        area_id: match &form.location {
            Some(app::SidebarItem::Area(id)) => Some(id.clone()),
            Some(app::SidebarItem::Project(pid)) => app
                .data
                .projects
                .iter()
                .find(|p| p.id == *pid)
                .and_then(|p| p.area_id.clone()),
            _ => None,
        },
        area_name: None,
        parent_id: None,
        start_date: if form.defer_until.is_empty() {
            None
        } else {
            Some(format!("{}T00:00:00Z", form.defer_until))
        },
        due_date: if form.due_by.is_empty() {
            None
        } else {
            Some(format!("{}T00:00:00Z", form.due_by))
        },
        notes: if notes_text.is_empty() {
            None
        } else {
            Some(notes_text)
        },
        tags: form.selected_tags.clone(),
        attachments: vec![],
        subtasks: vec![],
        reminders: vec![],
        is_flagged: form.is_flagged,
        is_overdue: false,
        is_in_inbox: false,
        is_in_today: false,
        // Retired field (design D1) — never written; Scheduled is derived
        // from a future start date.
        is_scheduled: false,
        is_anytime: false,
        is_in_someday_maybe: false,
        is_waiting_for: false,
        is_delegated: false,
        created_at: Some(now.clone()),
        updated_at: Some(now.clone()),
        completed_at: None,
        is_recurring: false,
        is_template: false,
        template_id: None,
        instance_number: None,
        occurrence_date: None,
        recurrence: None,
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
    };
    // The follow-up is part of the create: `options_edited` makes the
    // payload carry the object with the first push.
    if let Some(action) = form
        .follow_up
        .as_ref()
        .and_then(app::forms::follow_up::FollowUpState::result)
    {
        task.set_on_complete_action(Some(&action));
    }
    // Next-sibling capture (`cli-subtasks`): same parent, the parent's
    // container, no status flags (it inherits), ranked right after the
    // focused subtask.
    if let Some((parent_id, project_id, area_id, order)) = form
        .sibling_of
        .as_deref()
        .and_then(|focused| sibling_placement(app, focused))
    {
        task.parent_id = Some(parent_id);
        task.project_id = project_id;
        task.area_id = area_id;
        task.order = Some(order);
        return task;
    }
    // An explicit `gtd` wins: capture's `@Roof @someday` has to keep the
    // project while still being Someday/Maybe, which the location alone
    // cannot express. Exactly one status still results (D1).
    let status = form.gtd.unwrap_or(if form.is_today {
        GtdStatus::Today
    } else {
        status_for_create_location(form.location.as_ref())
    });
    gtd::apply_status(&mut task, status);
    // D2: a future defer date clears today (task surfaces in Scheduled).
    gtd::clear_today_if_deferred(&mut task, &now);
    // Area focus: a task filed into a focused view without an explicit
    // project or area takes the focus area.
    crate::core::focus::default_area_for_new_task(&mut task, app.focus_creation_area().as_deref());
    task
}

/// `(parent id, project, area, rank)` for a task captured as the next
/// sibling of `focused_id`: a rank strictly between the focused subtask and
/// its next sibling (or after it when it is the last). `None` when the
/// parent is gone or cannot host one — capture then makes a root task.
fn sibling_placement(
    app: &App,
    focused_id: &str,
) -> Option<(String, Option<String>, Option<String>, String)> {
    let focused = app.data.tasks.iter().find(|t| t.id == focused_id)?;
    let parent_id = focused.parent_id.clone()?;
    let parent = app.data.tasks.iter().find(|t| t.id == parent_id)?;
    if !crate::core::subtasks::can_host_sibling(parent) {
        return None;
    }
    let next = crate::core::subtasks::subtasks_of(&app.data.tasks, &parent_id)
        .into_iter()
        .skip_while(|t| t.id != focused_id)
        .nth(1)
        .map(|t| t.id.clone());
    let slot = crate::core::rank::Slot::NestAt {
        parent_id: parent_id.clone(),
        before_id: Some(focused_id.to_string()),
        after_id: next,
    };
    let order = crate::core::rank::service::rank_for_slot(&app.data.task_rank_rows(), &slot, &[]);
    Some((
        parent_id,
        parent.project_id.clone(),
        parent.area_id.clone(),
        order,
    ))
}

fn task_edit_patch_from_form(form: &app::TaskFormState) -> TaskEditPatch {
    let notes_text: String = form.notes_state.lines.flatten(&Some('\n')).iter().collect();
    TaskEditPatch {
        title: form.title.clone(),
        notes: if notes_text.is_empty() {
            None
        } else {
            Some(notes_text)
        },
        start_date: if form.defer_until.is_empty() {
            None
        } else {
            Some(format!("{}T00:00:00Z", form.defer_until))
        },
        due_date: if form.due_by.is_empty() {
            None
        } else {
            Some(format!("{}T00:00:00Z", form.due_by))
        },
        is_flagged: form.is_flagged,
        is_in_today: form.is_today,
        location: match &form.location {
            Some(app::SidebarItem::Project(id)) => TaskEditLocation::Project(id.clone()),
            Some(app::SidebarItem::Area(id)) => TaskEditLocation::Area(id.clone()),
            Some(app::SidebarItem::SomedayMaybe) => TaskEditLocation::SomedayMaybe,
            Some(app::SidebarItem::WaitingFor) => TaskEditLocation::WaitingFor,
            Some(app::SidebarItem::Delegated) => TaskEditLocation::Delegated,
            Some(app::SidebarItem::Inbox) | None => TaskEditLocation::Inbox,
            _ => TaskEditLocation::Inbox,
        },
        tags: form.selected_tags.clone(),
        completion_independent: form.completion_independent,
        on_complete: form
            .follow_up
            .as_ref()
            .map(app::forms::follow_up::FollowUpState::result),
    }
}

/// Show a saved collection: cache it and rebuild the sidebar.
fn collection_saved(collection: Collection) -> MutationOutcome {
    MutationOutcome {
        effects: vec![
            UiEffect::PutCollection(collection),
            UiEffect::RebuildSidebar,
        ],
        ..MutationOutcome::default()
    }
}

/// The sort order after every existing collection.
fn next_sort_order(collections: &[Collection]) -> i64 {
    collections.iter().map(|c| c.sort_order).max().unwrap_or(0) + 1
}

/// A created task as a commit: captured in a plan view, it joins that plan
/// in the same change set (`cli-plans` D9), and the sidebar shows the new
/// count.
fn create_task_commit(ctx: &MutationContext, new_task: Task) -> Commit<'static> {
    let mut workspace = ctx.workspace.clone();
    workspace.tasks.push(new_task.clone());
    let mut changes = commands::ChangeSet {
        added_tasks: vec![new_task],
        ..commands::ChangeSet::default()
    };
    let ids = [changes.added_tasks[0].id.clone()];
    let joined = match ctx
        .current_plan
        .as_ref()
        .and_then(|plan| crate::core::plans::add_tasks(plan, &ids))
    {
        Some(next) => {
            changes.updated_plans.push(next);
            true
        }
        None => false,
    };
    crate::core::plans::apply_changes(&mut workspace.plans, &changes);
    let commit = Commit::new("Create task", workspace, changes);
    if joined {
        commit.rebuilding_sidebar()
    } else {
        commit
    }
}

/// An undo/redo resolved App-side: the view whose stack it comes from and
/// the entry on top (peeked, not popped — only a full replay moves it).
pub(crate) struct HistoryRequest {
    pub(crate) dir: crate::undo::Direction,
    pub(crate) view: String,
    pub(crate) entry: crate::undo::UndoEntry,
}

/// A quick-add batch with its ranks, placed App-side: the ranks depend on
/// the visible list, which handlers don't see.
pub(crate) struct QuickAddRequest {
    pub(crate) state: app::QuickAddState,
    pub(crate) orders: Vec<String>,
}

impl QuickAddRequest {
    pub(crate) fn place(app: &App, state: app::QuickAddState) -> Self {
        let lines = crate::core::quick_add::parse_lines(&state.lines).len();
        Self {
            orders: app.calculate_bulk_task_orders(lines),
            state,
        }
    }
}

/// Build one quick-add task. `parent_id` nests it as a subtask — a new
/// subtask keeps the location's project/area and carries no status flags, so
/// it inherits its parent's placement (`cli-subtasks`).
fn quick_add_task(
    title: String,
    order: Option<String>,
    location: &Option<app::SidebarItem>,
    parent_id: Option<String>,
    focus_area: Option<&str>,
    now: &str,
) -> Task {
    let mut task = Task {
        id: uuid::Uuid::new_v4().to_string(),
        title,
        is_completed: false,
        completion: None,
        order,
        project_id: match location {
            Some(app::SidebarItem::Project(id)) => Some(id.clone()),
            _ => None,
        },
        project_name: None,
        area_id: match location {
            Some(app::SidebarItem::Area(id)) => Some(id.clone()),
            _ => None,
        },
        area_name: None,
        parent_id,
        start_date: None,
        due_date: None,
        notes: None,
        tags: vec![],
        attachments: vec![],
        subtasks: vec![],
        reminders: vec![],
        is_flagged: false,
        is_overdue: false,
        is_in_inbox: false,
        is_in_today: false,
        is_scheduled: false,
        is_anytime: false,
        is_in_someday_maybe: false,
        is_waiting_for: false,
        is_delegated: false,
        created_at: Some(now.to_string()),
        updated_at: Some(now.to_string()),
        completed_at: None,
        is_recurring: false,
        is_template: false,
        template_id: None,
        instance_number: None,
        occurrence_date: None,
        recurrence: None,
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
    };
    if task.parent_id.is_some() {
        // A new subtask inherits its parent's placement: no own flags.
        gtd::clear_status_flags(&mut task);
    } else {
        gtd::apply_status(&mut task, status_for_create_location(location.as_ref()));
        crate::core::focus::default_area_for_new_task(&mut task, focus_area);
    }
    task
}

/// The undo entry's label.
fn bulk_label(action: &commands::BulkAction, n: usize) -> String {
    let what = match action {
        commands::BulkAction::Complete { .. } => "Complete",
        commands::BulkAction::Flag => "Flag",
        commands::BulkAction::Trash { .. } => "Trash",
        commands::BulkAction::Move(_) => "Move",
        commands::BulkAction::Gtd(_) => "Mark",
        commands::BulkAction::ToggleTags(_) => "Tag",
    };
    format!("{what} {n} tasks")
}

/// Fresh ids for a task <-> project conversion.
fn conversion_ids() -> commands::ConversionIds {
    commands::ConversionIds {
        new_id: uuid::Uuid::new_v4().to_string(),
        batch_id: uuid::Uuid::new_v4().to_string(),
    }
}

#[cfg(test)]
mod contract_tests;
#[cfg(test)]
mod focus_tests;

#[cfg(test)]
mod tests {
    use super::{sibling_placement, task_edit_patch_from_form, task_from_form};
    use crate::app::App;
    use crate::models::Task;

    fn app(parent_logged: bool) -> App {
        let t = |id: &str, parent: Option<&str>, order: &str| Task {
            id: id.to_string(),
            title: id.to_string(),
            parent_id: parent.map(str::to_string),
            project_id: Some("p1".to_string()),
            order: Some(order.to_string()),
            ..Task::default()
        };
        let mut parent = t("p", None, "0|h");
        parent.is_logged = parent_logged;
        App::new(
            vec![],
            vec![],
            vec![
                parent,
                t("c1", Some("p"), "0|hi"),
                t("c2", Some("p"), "0|hj"),
                t("r", None, "0|k"),
            ],
            vec![],
            None,
        )
    }

    #[test]
    fn a_next_sibling_ranks_strictly_between_the_focused_row_and_its_next_sibling() {
        let (parent, project, _, order) = sibling_placement(&app(false), "c1").unwrap();
        assert_eq!(parent, "p");
        assert_eq!(project.as_deref(), Some("p1"));
        assert!(
            order.as_str() > "0|hi" && order.as_str() < "0|hj",
            "{order}"
        );
    }

    #[test]
    fn the_last_child_gets_a_sibling_appended_inside_the_block() {
        let (_, _, _, order) = sibling_placement(&app(false), "c2").unwrap();
        assert!(order.as_str() > "0|hj" && order.as_str() < "0|k", "{order}");
    }

    #[test]
    fn a_logged_parent_falls_back_to_a_root_capture() {
        assert!(sibling_placement(&app(true), "c1").is_none());
    }

    /// Spec "Setting a follow-up on a new task" / "Unrelated edits send no
    /// options".
    #[test]
    fn the_follow_up_rides_the_create_and_a_title_edit_sends_no_options() {
        use crate::app::forms::follow_up::FollowUpState;
        use crate::core::task_options::{CreateTaskAction, FollowUpList};
        use crate::sync::payload::task_to_api_json;

        let mut app = app(false);
        app.open_create_task_modal();
        let mut form = app.modals.task_form.take().unwrap();
        form.title = "Send".into();
        form.follow_up = Some(FollowUpState {
            enabled: true,
            action: CreateTaskAction {
                gtd: FollowUpList::WaitingFor,
                ..CreateTaskAction::default()
            },
            editor: None,
        });
        let created = task_from_form(&app, &form);
        let payload = serde_json::to_value(task_to_api_json(&created)).unwrap();
        assert_eq!(payload["options"]["onComplete"][0]["gtd"], "waitingFor");

        // Edit only the title of a task carrying a follow-up.
        let mut stored = created;
        stored.options_edited = false;
        form.editing_task_id = Some(stored.id.clone());
        form.title = "Send it".into();
        form.follow_up = Some(FollowUpState::for_task(Some(&stored)));
        let patch = task_edit_patch_from_form(&form);
        let mut tasks = vec![stored];
        crate::core::commands::edit_task(
            &mut tasks,
            &form.editing_task_id.clone().unwrap(),
            patch,
            "now",
        );
        let payload = serde_json::to_value(task_to_api_json(&tasks[0])).unwrap();
        assert_eq!(tasks[0].title, "Send it");
        assert!(payload.get("options").is_none(), "{payload}");
    }
}

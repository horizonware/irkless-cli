//! Status/compound filter predicates: the checks every view applies to
//! decide whether a task earns a row — the top-level `task_passes_filter`
//! (which bails on subtasks, add-subtask-ui D3), the subtask-merit variant
//! behind context-parent rows, and the type-to-filter title match.

use super::super::{App, TaskFilter};
use crate::core::subtasks::is_subtask;
use crate::models::Task;

impl App {
    /// Check if a task passes the current status filter
    pub(crate) fn task_passes_filter(&self, t: &Task) -> bool {
        // Subtasks never appear as independent top-level rows (add-subtask-ui
        // D3) — they render indented under their parent at display time.
        // A subtask matching a view on its own merits surfaces via a faded
        // context-parent row instead (`context_parents_for_view`).
        !is_subtask(t) && self.subtask_passes_filter(t)
    }

    /// `task_passes_filter` minus the subtask bail: the status/compound
    /// checks a subtask must pass on its own merits to earn a context-parent
    /// row in a view its parent doesn't match.
    pub(super) fn subtask_passes_filter(&self, t: &Task) -> bool {
        // Headers are visual-only dividers — excluded from every view that uses
        // this filter. Project/Area views, which want headers visible, bypass
        // this check for header rows at the call site.
        if t.is_header() {
            return false;
        }

        // Trashed rows belong to the Trash view only. Checked before the
        // logbook guard so a logged-and-trashed task is trash, not history —
        // belt and braces on top of the load-boundary partition.
        if t.is_trashed {
            return false;
        }

        // A recurring template is the series' hidden source row (it keeps
        // ordinary list flags); only its instances are listed (web parity).
        if t.is_template {
            return false;
        }

        // Logged tasks belong to the logbook. Normal task views can still show
        // completed-but-unlogged tasks, but logged history is only shown by
        // explicit logbook/project-history paths.
        if t.is_logged {
            return false;
        }

        // A logged project takes its whole tree to the Logbook, whatever each
        // row's own state (web task matcher).
        if self.in_logged_project(t) {
            return false;
        }

        let passes = match self.filters.status {
            TaskFilter::All => true,
            TaskFilter::Available => {
                !t.is_completed
                    && !t.is_in_someday_maybe
                    && !t.is_waiting_for
                    && !t.is_delegated
                    && !crate::core::project_state::task_in_someday_project(t, &self.data.projects)
                    && !t.start_date.as_ref().is_some_and(|d| {
                        chrono::NaiveDate::parse_from_str(
                            d.split('T').next().unwrap_or(d),
                            "%Y-%m-%d",
                        )
                        .is_ok_and(|date| date > chrono::Local::now().date_naive())
                    })
            }
            TaskFilter::Remaining => !t.is_completed,
            TaskFilter::OtherPeople => !t.is_completed && (t.is_waiting_for || t.is_delegated),
            TaskFilter::Completed => t.is_completed,
        };
        if !passes {
            return false;
        }

        // Compound boolean filters (applied after status filter)
        if self.filters.flagged && !t.is_flagged {
            return false;
        }
        if self.filters.overdue && !t.is_overdue {
            return false;
        }

        true
    }

    /// The task sits under a logged project: Logbook-only, headers included.
    pub(crate) fn in_logged_project(&self, task: &Task) -> bool {
        crate::core::project_state::task_in_logged_project(task, &self.data.projects)
    }

    pub(super) fn matches_filter_input(&self, task: &Task) -> bool {
        self.filters.input.is_empty()
            || task
                .title
                .to_lowercase()
                .contains(&self.filters.input.to_lowercase())
    }
}

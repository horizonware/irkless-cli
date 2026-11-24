//! The Repeat editor (`add-cli-repeat-rules`): `R` on a task row opens it,
//! it edits a [`RepeatConfig`], and Enter queues a `SetRecurrence` (or
//! `StopRecurrence`) mutation. Rule writes are online-only, never queued
//! offline and never undoable; the network call and the cache writes live in
//! `runtime/mutations/recurrence.rs`.
//!
//! Instances edit their TEMPLATE's rule: the editor targets `template_id`,
//! found in the local cache or, failing that, fetched by the
//! `FetchTemplateOf` mutation.

pub(crate) mod form;

use std::collections::HashSet;

use chrono::{Local, NaiveDate};

use super::{App, InputMode, PendingMutation};
use crate::core::recurrence::{RepeatConfig, repeat_refusal, resolve_timezone, summary};
use crate::core::sync_metadata::SyncState;
use crate::models::Task;
pub(crate) use form::{Outcome, RepeatField, RepeatFormState};

/// The task form's Repeat row: offered while editing a top-level task;
/// Enter / Space / click sets `requested`, and the key handler opens the
/// editor over the form once the form borrow is released.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct RepeatRow {
    pub offered: bool,
    pub requested: bool,
}

/// A queued rule write.
#[derive(Debug, Clone)]
pub(crate) struct RecurrenceWrite {
    /// Where the PUT goes: the template, or the task itself for a new rule.
    pub target_id: String,
    /// The task the user was on (may be an instance); blocked from
    /// completion while the write is in flight.
    pub focus_id: String,
    pub config: RepeatConfig,
    pub timezone: String,
}

/// Everything the repeat feature keeps on `App`.
#[derive(Default)]
pub(crate) struct RepeatUi {
    /// `InputMode::RepeatForm`.
    pub form: Option<RepeatFormState>,
    /// Ids with a rule write queued or running: completing them waits.
    in_flight: HashSet<String>,
}

impl RepeatUi {
    pub(crate) fn begin(&mut self, ids: &[&str]) {
        self.in_flight
            .extend(ids.iter().map(|id| (*id).to_string()));
    }

    pub(crate) fn finish(&mut self, ids: &[&str]) {
        for id in ids {
            self.in_flight.remove(*id);
        }
    }

    pub(crate) fn is_busy(&self, id: &str) -> bool {
        self.in_flight.contains(id)
    }
}

/// Status-line text when completion is attempted mid-write.
pub(crate) const BUSY_TEXT: &str = "Saving the repeat — try again in a moment";

/// The OS timezone for a NEW rule: the `/etc/localtime` link target, else
/// `TZ`, else UTC.
pub(crate) fn system_timezone() -> String {
    let link = std::fs::read_link("/etc/localtime")
        .ok()
        .map(|p| p.to_string_lossy().into_owned());
    resolve_timezone(link.as_deref(), std::env::var("TZ").ok().as_deref())
}

fn parse_day(date: Option<&str>) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(date?.get(..10)?, "%Y-%m-%d").ok()
}

impl App {
    /// Is a rule write in flight for `task_id`? Completion refuses meanwhile.
    pub(crate) fn repeat_busy(&self, task_id: &str) -> bool {
        self.repeat.is_busy(task_id)
    }

    /// `R` on a task row.
    pub(crate) fn open_repeat_editor(&mut self) {
        let Some(id) = self.focused_task_id() else {
            return;
        };
        self.open_repeat_editor_for(&id, false);
    }

    /// Open the editor for `task_id`; `return_to_form` brings the task form
    /// back on close.
    pub(crate) fn open_repeat_editor_for(&mut self, task_id: &str, return_to_form: bool) {
        let Some(task) = self.data.tasks.iter().find(|t| t.id == task_id).cloned() else {
            return;
        };
        // The server's `New` state is checked again when the write is sent.
        if let Some(refusal) = repeat_refusal(&task, &SyncState::Synced) {
            self.undo.feedback = Some(refusal.message().to_string());
            return;
        }
        if let Some(template_id) = task.template_id.clone() {
            let template = self
                .data
                .tasks
                .iter()
                .find(|t| t.id == template_id && t.recurrence.is_some())
                .cloned();
            match template {
                Some(template) => self.show_repeat_form(&task, &template, return_to_form),
                None => self.enqueue_mutation(PendingMutation::FetchTemplateOf(task.id)),
            }
        } else {
            self.show_repeat_form(&task, &task, return_to_form);
        }
    }

    /// Show the editor for `focus`, editing `target`'s rule.
    pub(crate) fn show_repeat_form(&mut self, focus: &Task, target: &Task, return_to_form: bool) {
        let today = Local::now().date_naive();
        let from = parse_day(target.due_date.as_deref())
            .or_else(|| parse_day(target.start_date.as_deref()))
            .or_else(|| parse_day(focus.due_date.as_deref()))
            .unwrap_or(today);
        let mut form = RepeatFormState::new(
            target.id.clone(),
            focus.id.clone(),
            focus.title.clone(),
            target.recurrence.as_ref(),
            system_timezone(),
            from,
        );
        form.return_to_form = return_to_form;
        self.repeat.form = Some(form);
        self.input_mode = InputMode::RepeatForm;
    }

    fn close_repeat_form(&mut self) {
        let back = self.repeat.form.take().is_some_and(|f| f.return_to_form);
        self.input_mode = if back {
            InputMode::CreateTask
        } else {
            InputMode::Normal
        };
    }

    /// Enter: send, close unchanged, or show what is wrong.
    pub(crate) fn submit_repeat_form(&mut self) {
        let today = Local::now().date_naive();
        let Some(form) = self.repeat.form.as_mut() else {
            return;
        };
        match form.outcome(today) {
            Outcome::Invalid(msg) => form.error = Some(msg),
            Outcome::Unchanged => {
                self.close_repeat_form();
                self.undo.feedback = Some("Repeat unchanged".to_string());
            }
            Outcome::Save(config) => {
                let write = RecurrenceWrite {
                    target_id: form.target_id.clone(),
                    focus_id: form.focus_id.clone(),
                    timezone: form.timezone.clone(),
                    config,
                };
                self.close_repeat_form();
                self.undo.feedback = Some(format!("Saving repeat: {}…", summary(&write.config)));
                self.repeat.begin(&[&write.target_id, &write.focus_id]);
                self.enqueue_mutation(PendingMutation::SetRecurrence(Box::new(write)));
            }
        }
    }

    /// The confirmed *Stop repeating*.
    pub(crate) fn confirm_stop_repeating(&mut self) {
        let Some(form) = self.repeat.form.as_ref() else {
            return;
        };
        let (template_id, focus_id) = (form.target_id.clone(), form.focus_id.clone());
        self.close_repeat_form();
        self.repeat.begin(&[&template_id, &focus_id]);
        self.enqueue_mutation(PendingMutation::StopRecurrence(template_id, focus_id));
    }

    pub(crate) fn cancel_repeat_form(&mut self) {
        self.close_repeat_form();
    }

    /// Put the server's template row into the cache (replace or add).
    pub(crate) fn cache_template(&mut self, template: Task) {
        match self.data.tasks.iter_mut().find(|t| t.id == template.id) {
            Some(slot) => *slot = template,
            None => self.data.tasks.push(template),
        }
        self.update_info_items();
    }

    /// Forget a stopped series' template; its instances become ordinary tasks.
    pub(crate) fn cache_series_stopped(&mut self, template_id: &str) {
        self.data.tasks.retain(|t| t.id != template_id);
        for task in &mut self.data.tasks {
            if task.template_id.as_deref() == Some(template_id) {
                task.template_id = None;
            }
        }
        self.update_info_items();
    }

    /// The rule summary the info pane shows for `task`: its own (template) or
    /// its template's (instance); a custom rule shows raw and marked.
    pub(crate) fn repeat_summary_of(&self, task: &Task) -> Option<String> {
        let template = if task.template_id.is_some() {
            self.data
                .tasks
                .iter()
                .find(|t| Some(&t.id) == task.template_id.as_ref())?
        } else {
            task
        };
        let rule = template.recurrence.as_ref()?;
        Some(match crate::core::recurrence::parse_rule(rule) {
            crate::core::recurrence::ParsedRule::Config(cfg) => summary(&cfg),
            crate::core::recurrence::ParsedRule::Custom(raw) => format!("custom rule {raw}"),
        })
    }
}

#[cfg(test)]
mod tests;

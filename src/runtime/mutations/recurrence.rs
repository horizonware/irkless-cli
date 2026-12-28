//! Repeat-rule writes (`add-cli-repeat-rules`): the network calls and the
//! cache writes, outside the `ChangeSet` path.
//!
//! Online-only, nothing queued, no undo entry, no sync-race guard. The
//! `PUT` reply is NOT used (PHP `DateTime` objects, no rule): on success the
//! template is read back with `GET /tasks/{id}` and stored as the server's own
//! row (Synced, never dirty), then a pull is requested so the new instances
//! arrive by delta sync. A rule edit never reaches delta sync, which is why
//! the read-back is needed. Stop removes the template quietly (the server
//! already deleted it; it must not be pushed as a delete).
//!
//! Undo replays whole snapshots, rule fields included, so an entry recorded
//! before a rule write would put the old rule (or a stopped template) back
//! locally. A landed rule write forgets every undo entry touching the
//! template (and the task it was set on), as trash and the auto sweep do.

use serde_json::Value;

use super::store_handler::StoreHandler;
use crate::api::Client;
use crate::app::RecurrenceWrite;
use crate::app::feedback::Feedback;
use crate::app::mutation_outcome::{MutationContext, MutationOutcome, UiEffect};
use crate::core::entity::EntityKind;
use crate::core::recurrence::{request_body, summary, validate, write_guard};
use crate::models::Task;

/// The server calls, behind a seam so the flow tests without a network.
#[async_trait::async_trait(?Send)]
pub(crate) trait RecurrenceApi {
    async fn put(&self, task_id: &str, body: &Value) -> anyhow::Result<String>;
    async fn delete(&self, template_id: &str) -> anyhow::Result<()>;
    async fn get_task(&self, task_id: &str) -> anyhow::Result<Task>;
    async fn get_template_of(&self, instance_id: &str) -> anyhow::Result<Task>;
}

#[async_trait::async_trait(?Send)]
impl RecurrenceApi for Client {
    async fn put(&self, task_id: &str, body: &Value) -> anyhow::Result<String> {
        self.put_recurrence(task_id, body).await
    }

    async fn delete(&self, template_id: &str) -> anyhow::Result<()> {
        self.delete_recurrence(template_id).await
    }

    async fn get_task(&self, task_id: &str) -> anyhow::Result<Task> {
        Self::get_task(self, task_id).await
    }

    async fn get_template_of(&self, instance_id: &str) -> anyhow::Result<Task> {
        Self::get_template_of(self, instance_id).await
    }
}

impl StoreHandler {
    async fn task_sync_state(&self, id: &str) -> Option<crate::core::sync_metadata::SyncState> {
        let store = self.store.lock().await;
        store.sync_state_of::<Task>(id).unwrap_or_else(|e| {
            log::warn!("Failed to read sync state of task {id}: {e:#}");
            None
        })
    }

    /// Store the server's template row. A row with unpushed local edits keeps
    /// them (`merge_delta` skips it); the rule fields are patched in
    /// either way, without dirtying the row.
    async fn store_template(&self, template: &Task) {
        let store = self.store.lock().await;
        let _held = store.hold();
        if let Err(e) = store.merge_delta(vec![template.clone()]) {
            log::error!("Failed to store the repeat template: {e:#}");
            return;
        }
        let rule = template.recurrence.clone();
        let (is_template, is_recurring) = (template.is_template, template.is_recurring);
        if let Err(e) = store.patch_without_sync::<Task>(&template.id, |t| {
            t.recurrence = rule;
            t.is_template = is_template;
            t.is_recurring = is_recurring;
        }) {
            log::error!("Failed to patch the repeat template: {e:#}");
        }
    }

    /// Remove the template and detach its instances in the store, without
    /// queueing anything: the server did both already.
    async fn drop_template(&self, template_id: &str) {
        let store = self.store.lock().await;
        let _held = store.hold();
        if let Err(e) = store.remove_entity::<Task>(template_id) {
            log::error!("Failed to drop the repeat template: {e:#}");
        }
        let ids: Vec<String> = match store.load_workspace() {
            Ok(w) => w
                .tasks
                .into_iter()
                .filter(|t| t.template_id.as_deref() == Some(template_id))
                .map(|t| t.id)
                .collect(),
            Err(e) => {
                log::warn!("Failed to load workspace to detach instances of {template_id}: {e:#}");
                Vec::new()
            }
        };
        for id in ids {
            if let Err(e) = store.patch_without_sync::<Task>(&id, |t| {
                t.template_id = None;
            }) {
                log::warn!("Failed to detach instance {id} from template {template_id}: {e:#}");
            }
        }
    }

    pub(crate) async fn set_recurrence_with(
        &self,
        api: Option<&dyn RecurrenceApi>,
        write: RecurrenceWrite,
    ) -> MutationOutcome {
        let state = self.task_sync_state(&write.target_id).await;
        if let Err(msg) = write_guard(api.is_some(), state.as_ref()) {
            return MutationOutcome::notice(msg);
        }
        let Some(api) = api else {
            return MutationOutcome::default();
        };
        if let Err(bad) = validate(&write.config, chrono::Local::now().date_naive()) {
            return MutationOutcome::notice(bad.message());
        }
        let body = request_body(&write.config, &write.timezone);
        let template_id = match api.put(&write.target_id, &body).await {
            Ok(id) => id,
            Err(e) => return MutationOutcome::notice(format!("{e}")),
        };
        let summary = summary(&write.config);
        let forget = UiEffect::ForgetUndo(
            [&write.target_id, &template_id]
                .into_iter()
                .map(|id| (EntityKind::Tasks, id.clone()))
                .collect(),
        );
        let mut outcome = match api.get_task(&template_id).await {
            Ok(template) => {
                self.store_template(&template).await;
                MutationOutcome {
                    feedback: Some(Feedback::RepeatSet {
                        summary,
                        shown: true,
                    }),
                    effects: vec![UiEffect::CacheTemplate(Box::new(template))],
                    ..MutationOutcome::default()
                }
            }
            Err(e) => {
                log::warn!("Repeat saved but the template read-back failed: {e:#}");
                MutationOutcome {
                    feedback: Some(Feedback::RepeatSet {
                        summary,
                        shown: false,
                    }),
                    ..MutationOutcome::default()
                }
            }
        };
        outcome.effects.push(forget);
        self.signal_change();
        outcome
    }

    pub(crate) async fn stop_recurrence_with(
        &self,
        api: Option<&dyn RecurrenceApi>,
        template_id: String,
    ) -> MutationOutcome {
        let state = self.task_sync_state(&template_id).await;
        if let Err(msg) = write_guard(api.is_some(), state.as_ref()) {
            return MutationOutcome::notice(msg);
        }
        let Some(api) = api else {
            return MutationOutcome::default();
        };
        match api.delete(&template_id).await {
            Ok(()) => {
                self.drop_template(&template_id).await;
                self.signal_change();
                MutationOutcome {
                    feedback: Some(Feedback::RepeatStopped),
                    effects: vec![
                        UiEffect::ForgetUndo(vec![(EntityKind::Tasks, template_id.clone())]),
                        UiEffect::CacheSeriesStopped(template_id),
                    ],
                    ..MutationOutcome::default()
                }
            }
            Err(e) => MutationOutcome::notice(format!("{e}")),
        }
    }

    /// `R` on an instance whose template isn't cached: fetch it, store it,
    /// open the editor on its rule.
    pub(crate) async fn fetch_template_with(
        &self,
        ctx: &MutationContext,
        api: Option<&dyn RecurrenceApi>,
        instance_id: String,
    ) -> MutationOutcome {
        let Some(api) = api else {
            return MutationOutcome::notice(crate::core::recurrence::OFFLINE_TEXT);
        };
        match api.get_template_of(&instance_id).await {
            Ok(template) if template.recurrence.is_some() => {
                self.store_template(&template).await;
                let mut effects = vec![UiEffect::CacheTemplate(Box::new(template.clone()))];
                if let Some(focus) = ctx
                    .workspace
                    .tasks
                    .iter()
                    .find(|t| t.id == instance_id && !t.is_trashed)
                    .cloned()
                {
                    effects.push(UiEffect::OpenRepeatEditor {
                        focus: Box::new(focus),
                        template: Box::new(template),
                    });
                }
                MutationOutcome {
                    effects,
                    ..MutationOutcome::default()
                }
            }
            Ok(_) => MutationOutcome {
                feedback: Some(Feedback::SeriesHasNoRule),
                ..MutationOutcome::default()
            },
            Err(e) => MutationOutcome::notice(format!("{e}")),
        }
    }
}

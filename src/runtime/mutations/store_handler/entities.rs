//! Store-backed entity creation: the `PendingCreateEntity` fan-out (area,
//! project, tag, header) and collection save/edit. Split out of
//! `store_handler.rs` (over its size budget); the `MutationHandler` trait
//! methods there delegate here.

use super::super::{build_header_task, collection_saved, next_sort_order};
use super::StoreHandler;
use crate::app;
use crate::app::feedback::Feedback;
use crate::app::mutation_outcome::{
    Landed, MutationContext, MutationOutcome, UiEffect, UndoRecord,
};
use crate::models::{Area, Collection, Project};
use crate::undo::{EntitySnapshot, UndoOp};

impl StoreHandler {
    pub(super) async fn create_entity(
        &self,
        ctx: &MutationContext,
        pending: app::PendingCreateEntity,
    ) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let mut workspace = ctx.workspace.clone();

        let (label, snap, rebuild_sidebar) = match pending {
            app::PendingCreateEntity::Area { id, name, order } => {
                let area = Area {
                    id,
                    name,
                    notes: None,
                    order: Some(order),
                    created_at: Some(now.clone()),
                    updated_at: Some(now),
                    cue_color: None,
                };
                let store = self.store.lock().await;
                if let Err(e) =
                    Self::store_result("save area locally", store.add_entity(area.clone()))
                {
                    return MutationOutcome::save_failed(&e);
                }
                let snap = EntitySnapshot::Area(Box::new(area.clone()));
                workspace.areas.push(area);
                ("Create area", snap, true)
            }
            app::PendingCreateEntity::Project {
                id,
                name,
                order,
                area_id,
            } => {
                let project = Project {
                    id,
                    name,
                    description: None,
                    area_id,
                    area_name: None,
                    order: Some(order),
                    review_interval: None,
                    last_reviewed_at: None,
                    next_review_date: None,
                    is_overdue_for_review: false,
                    is_due_soon_for_review: false,
                    attachments: vec![],
                    created_at: Some(now.clone()),
                    updated_at: Some(now),
                    is_trashed: false,
                    trashed_at: None,
                    trashed_batch_id: None,
                    is_completed: false,
                    completed_at: None,
                    is_logged: false,
                    ..Default::default()
                };
                let store = self.store.lock().await;
                if let Err(e) =
                    Self::store_result("save project locally", store.add_entity(project.clone()))
                {
                    return MutationOutcome::save_failed(&e);
                }
                let snap = EntitySnapshot::Project(Box::new(project.clone()));
                workspace.projects.push(project);
                ("Create project", snap, true)
            }
            app::PendingCreateEntity::Header {
                id,
                title,
                order,
                project_id,
                area_id,
            } => {
                let header = build_header_task(id, title, order, project_id, area_id, &now);
                let store = self.store.lock().await;
                if let Err(e) =
                    Self::store_result("save header locally", store.add_entity(header.clone()))
                {
                    return MutationOutcome::save_failed(&e);
                }
                let snap = EntitySnapshot::Task(Box::new(header.clone()));
                workspace.tasks.push(header);
                ("Create header", snap, false)
            }
        };
        self.signal_change();
        MutationOutcome {
            landed: Some(Landed {
                workspace,
                rebuild_sidebar,
            }),
            undo: Some(UndoRecord {
                label: label.to_string(),
                ops: vec![UndoOp::Create { after: snap }],
            }),
            ..MutationOutcome::default()
        }
    }

    pub(super) async fn save_collection(
        &self,
        ctx: &MutationContext,
        data: app::CollectionSaveData,
    ) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();

        if let Some(id) = &data.editing_id {
            let store = self.store.lock().await;
            let updated = Self::log_store_result(
                "update collection locally",
                store.update_entity::<Collection>(id, |c| {
                    let opened = data.opened.as_deref();
                    if opened.is_none_or(|opened| opened.name != data.name) {
                        c.name = data.name.clone();
                    }
                    if opened.is_none_or(|opened| opened.match_logic != data.match_logic) {
                        c.match_logic = Some(data.match_logic.clone());
                    }
                    if opened.is_none_or(|opened| opened.filter_rules != data.filter_rules) {
                        c.filter_rules = Some(data.filter_rules.clone());
                    }
                    c.updated_at = Some(now.clone());
                }),
            );
            drop(store);
            return match updated {
                Some(Some(collection)) => {
                    self.signal_change();
                    collection_saved(collection)
                }
                Some(None) => {
                    log::warn!("Collection {id} not found in store; edit dropped");
                    MutationOutcome {
                        effects: vec![UiEffect::ForgetCollection(id.clone())],
                        ..MutationOutcome::default()
                    }
                }
                // Already logged by `log_store_result`.
                None => MutationOutcome {
                    feedback: Some(Feedback::SaveFailed),
                    ..MutationOutcome::default()
                },
            };
        }

        let collection = Collection {
            id: uuid::Uuid::new_v4().to_string(),
            name: data.name,
            icon: Some("folder".to_string()),
            filter_rules: Some(data.filter_rules),
            match_logic: Some(data.match_logic),
            sort_order: next_sort_order(&ctx.collections),
            created_at: Some(now.clone()),
            updated_at: Some(now),
        };
        let store = self.store.lock().await;
        if let Err(e) = Self::store_result(
            "save collection locally",
            store.add_entity(collection.clone()),
        ) {
            return MutationOutcome::save_failed(&e);
        }
        drop(store);
        self.signal_change();
        collection_saved(collection)
    }
}

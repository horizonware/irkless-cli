//! Random edits, undos, redos, pushes, pulls, crashes and restarts against a
//! server that keeps what it is sent, refuses rows that name others it lacks,
//! and fails in every way a request can: unreachable, throttled, silent, and
//! carrying a write out late or without a word. Once it behaves again, it must
//! hold exactly the rows the user sees, and those must be what the user asked
//! for by a model that knows nothing of the app ([`Intent`]).
//!
//! A late write lands before the next one of the same row does. The other
//! way round can't be told from another device's edit (`sync::queue`).

use super::*;
use crate::app::{App, PendingCreateEntity, PendingMutation, PlanWrite};
use crate::core::commands::{
    AreaEditPatch, ChangeSet, DeleteAreaMode, DeleteProjectMode, FormEdit, TagEditPatch,
    TaskReorderPatch,
};
use crate::core::entity::HasId;
use crate::models::{Area, Project};
use crate::runtime::{MutationHandler, StoreHandler, process_next_mutation};
use crate::sync::payload::{
    area_to_api_json, plan_to_api_json, project_to_api_json, tag_to_api_json, task_to_api_json,
};
use crate::undo::{Direction, UndoOp};
use std::collections::BTreeMap;

/// Runs of the test, and steps in each; `UNDO_PROPERTY_CASES` runs more.
const CASES: u64 = 50;
const STEPS: usize = 40;

struct Rng(u64);

impl Rng {
    fn seeded(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap()
    }

    fn pick<T: Clone>(&mut self, items: &[T]) -> Option<T> {
        (!items.is_empty()).then(|| items[self.below(items.len())].clone())
    }
}

type Rows = BTreeMap<(&'static str, String), serde_json::Value>;

/// A write the server took without an answer, to be carried out later.
type LateWrite = ((&'static str, String), Option<serde_json::Value>);

/// What becomes of a request.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    Answered,
    /// Never arrives.
    Lost,
    /// Carried out, but the answer is lost.
    Unanswered,
    /// Carried out later, and never answered.
    Late,
    /// Refused for now.
    Throttled(reqwest::StatusCode),
}

/// The server: a `PUT` stores the row, a `DELETE` removes it.
struct ModelServer {
    rows: StdMutex<Rows>,
    late: StdMutex<Vec<LateWrite>>,
    rng: StdMutex<Rng>,
    /// Of ten requests, how many fail.
    faults: StdMutex<usize>,
}

impl ModelServer {
    fn fate(&self) -> Fate {
        use reqwest::StatusCode;
        let faults = *self.faults.lock().unwrap();
        let mut rng = self.rng.lock().unwrap();
        if rng.below(10) >= faults {
            return Fate::Answered;
        }
        match rng.below(12) {
            0..=3 => Fate::Lost,
            4..=7 => Fate::Unanswered,
            8 => Fate::Late,
            9 | 10 => Fate::Throttled(StatusCode::SERVICE_UNAVAILABLE),
            _ => Fate::Throttled(StatusCode::TOO_MANY_REQUESTS),
        }
    }

    /// Carry out what is still to come: all of it, or what is about `key`.
    fn catch_up(&self, key: Option<&(&'static str, String)>) {
        let mut late = self.late.lock().unwrap();
        let (now, later) = std::mem::take(&mut *late)
            .into_iter()
            .partition(|(of, _)| key.is_none_or(|key| key == of));
        *late = later;
        drop(late);
        for (key, body) in now {
            // A refusal reaches no one any more.
            let _ = self.carry_out(key, body);
        }
    }

    /// Store or remove a row, if the server would.
    fn carry_out(
        &self,
        key: (&'static str, String),
        body: Option<serde_json::Value>,
    ) -> Result<()> {
        let mut rows = self.rows.lock().unwrap();
        if let Some(body) = body {
            if names_missing(&rows, &body) {
                return Err(refused(reqwest::StatusCode::BAD_REQUEST));
            }
            rows.insert(key, body);
            return Ok(());
        }
        rows.remove(&key);
        if key.0 == "tags" {
            for body in rows.values_mut() {
                if let Some(tags) = body.get_mut("tagIds").and_then(|t| t.as_array_mut()) {
                    tags.retain(|t| *t != key.1);
                }
            }
        }
        Ok(())
    }

    async fn write(
        &self,
        kind: EntityKind,
        id: &str,
        body: Option<serde_json::Value>,
    ) -> Result<()> {
        tokio::task::yield_now().await;
        let key = (kind.as_store_name(), id.to_string());
        let fate = self.fate();
        if let Fate::Throttled(status) = fate {
            return Err(refused(status));
        }
        if fate == Fate::Lost {
            anyhow::bail!("connection lost");
        }
        self.catch_up(Some(&key));
        if fate == Fate::Late {
            self.late.lock().unwrap().push((key, body));
            // What a push pass makes of a request that never answers.
            return Err(super::super::queue::Stalled.into());
        }
        let done = self.carry_out(key, body);
        tokio::task::yield_now().await;
        if fate == Fate::Unanswered {
            anyhow::bail!("connection lost");
        }
        done
    }

    fn typed<T: serde::de::DeserializeOwned>(&self, kind: EntityKind) -> Vec<T> {
        let rows = self.rows.lock().unwrap();
        let of_kind = rows.iter().filter(|((k, _), _)| *k == kind.as_store_name());
        of_kind
            .map(|((_, id), body)| {
                let mut row = body.clone();
                row["id"] = serde_json::json!(id);
                if let Some(tag_ids) = body.get("tagIds").and_then(|t| t.as_array()) {
                    let tag = |tag_id: &serde_json::Value| {
                        let key = ("tags", tag_id.as_str().unwrap().to_string());
                        let mut tag = rows.get(&key)?.clone();
                        tag["id"] = tag_id.clone();
                        Some(tag)
                    };
                    row["tags"] = tag_ids.iter().filter_map(tag).collect();
                }
                serde_json::from_value(row).unwrap()
            })
            .collect()
    }

    fn snapshot(&self) -> SyncData {
        SyncData {
            tasks: self.typed(EntityKind::Tasks),
            projects: self.typed(EntityKind::Projects),
            areas: self.typed(EntityKind::Areas),
            tags: self.typed(EntityKind::Tags),
            plans: Some(self.typed(EntityKind::Plans)),
            ..SyncData::default()
        }
    }
}

#[async_trait::async_trait]
impl RemoteSyncApi for ModelServer {
    async fn check_sync_status(&self) -> Result<SyncStatusProbe> {
        anyhow::bail!("not used")
    }

    async fn fetch_changes_since(&self, _since: &str) -> Result<SyncData> {
        Ok(SyncData::default())
    }

    async fn fetch_full_snapshot(&self) -> Result<SyncData> {
        Ok(self.snapshot())
    }

    async fn fetch_account_standing(&self) -> Result<Option<AccountStanding>> {
        Ok(None)
    }

    async fn delete_entity(&self, kind: EntityKind, id: &str) -> Result<()> {
        self.write(kind, id, None).await
    }

    async fn upsert_entity(
        &self,
        kind: EntityKind,
        id: &str,
        data: UpsertPayload,
    ) -> Result<Option<serde_json::Value>> {
        let body = serde_json::to_value(&data).unwrap();
        self.write(kind, id, Some(body)).await.map(|()| None)
    }
}

fn refused(status: reqwest::StatusCode) -> anyhow::Error {
    crate::api::HttpStatusError {
        operation: "write".to_string(),
        status,
        body: String::new(),
    }
    .into()
}

/// Whether `body` names a row the server doesn't have.
fn names_missing(rows: &Rows, body: &serde_json::Value) -> bool {
    let missing = |kind: &'static str, id: &serde_json::Value| {
        id.as_str()
            .is_some_and(|id| !rows.contains_key(&(kind, id.to_string())))
    };
    let tags = body.get("tagIds").and_then(|t| t.as_array());
    missing("projects", &body["projectId"])
        || missing("areas", &body["areaId"])
        || missing("tasks", &body["parentId"])
        || tags.is_some_and(|tags| tags.iter().any(|t| missing("tags", t)))
}

/// What the user wants, worked out from what they did alone: the tasks and
/// tags of the simple edits, and the states undo and redo go through.
#[derive(Default)]
struct Intent {
    now: Wanted,
    undo: Vec<Wanted>,
    redo: Vec<Wanted>,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Wanted {
    /// By id: the fields of [`TASK_FIELDS`].
    tasks: BTreeMap<String, serde_json::Value>,
    tags: BTreeMap<String, String>,
}

const TASK_FIELDS: [&str; 7] = [
    "title",
    "notes",
    "isFlagged",
    "isCompleted",
    "isTrashed",
    "order",
    "tagIds",
];

impl Wanted {
    /// The part of the server's rows that intents are about.
    fn on(rows: &Rows) -> Self {
        let mut wanted = Self::default();
        for ((kind, id), body) in rows {
            if *kind == "tags" {
                let name = body["name"].as_str().unwrap().to_string();
                wanted.tags.insert(id.clone(), name);
            } else if *kind == "tasks" && body["type"] != "header" {
                let fields = TASK_FIELDS.map(|f| (f.to_string(), body[f].clone()));
                wanted
                    .tasks
                    .insert(id.clone(), fields.into_iter().collect());
            }
        }
        wanted
    }
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// What the undo steps of all cases replayed: the op and the direction.
type Replayed = BTreeMap<(&'static str, bool), usize>;

const fn op_name(op: &UndoOp) -> &'static str {
    match op {
        UndoOp::Create { .. } => "create",
        UndoOp::Update { .. } => "update",
        UndoOp::Delete { .. } => "delete",
        UndoOp::Reorder { .. } => "reorder",
        UndoOp::TagLinks { .. } => "tag links",
    }
}

struct Case {
    rng: Rng,
    server: Arc<ModelServer>,
    service: Arc<SyncService>,
    handler: StoreHandler,
    app: App,
    dir: TempDir,
    trace: Vec<String>,
    named: usize,
    intent: Intent,
    replayed: Replayed,
}

impl Case {
    async fn new(seed: u64) -> Self {
        let mut rng = Rng::seeded(seed);
        let server = Arc::new(ModelServer {
            rows: StdMutex::default(),
            late: StdMutex::default(),
            rng: StdMutex::new(Rng::seeded(seed ^ 0xABCD)),
            faults: StdMutex::new(rng.below(8)),
        });
        let dir = TempDir::new().unwrap();
        let (service, handler) = Self::open(&dir, &server);
        let mut case = Self {
            rng,
            server,
            service,
            handler,
            app: App::new(vec![], vec![], vec![], vec![], None),
            dir,
            trace: Vec::new(),
            named: 0,
            intent: Intent::default(),
            replayed: Replayed::new(),
        };
        case.seed_server();
        case.intent.now = Wanted::on(&case.server.rows.lock().unwrap());
        case.pull().await;
        case.reload_app().await;
        case
    }

    /// Rows that are synced from the start: a tag and the tasks carrying it.
    fn seed_server(&mut self) {
        let tag = Tag {
            id: uuid::Uuid::new_v4().to_string(),
            name: "synced".to_string(),
            ..Tag::default()
        };
        let mut rows = self.server.rows.lock().unwrap();
        for i in 0..self.rng.below(4) {
            let carrier = Task {
                tags: vec![tag.clone()],
                ..task(&uuid::Uuid::new_v4().to_string(), &format!("synced {i}"))
            };
            let body = serde_json::to_value(task_to_api_json(&carrier)).unwrap();
            rows.insert(("tasks", carrier.id), body);
        }
        let body = serde_json::to_value(tag_to_api_json(&tag)).unwrap();
        rows.insert(("tags", tag.id), body);
    }

    fn open(dir: &TempDir, server: &Arc<ModelServer>) -> (Arc<SyncService>, StoreHandler) {
        let store = Store::new_at(dir.path().to_path_buf()).unwrap();
        // Else the store leaves the plans out of what it counts as unsent.
        let state = PersistentSyncState {
            plans_enabled: true,
            ..Default::default()
        };
        store.save_sync_state(&state).unwrap();
        let store = Arc::new(Mutex::new(store));
        let mut service = SyncService::new(store.clone(), server.clone());
        service.plans_enabled = true;
        let (sync_cmd_tx, _rx) = mpsc::channel(1);
        let handler = StoreHandler {
            store,
            sync_cmd_tx,
            client: None,
        };
        (Arc::new(service), handler)
    }

    /// A new session on the same data: the history is gone.
    async fn restart(&mut self) {
        (self.service, self.handler) = Self::open(&self.dir, &self.server);
        self.reload_app().await;
        self.intent.undo.clear();
        self.intent.redo.clear();
    }

    async fn reload_app(&mut self) {
        let ws = self.service.store.lock().await.load_workspace().unwrap();
        self.app = App::new(vec![], vec![], vec![], vec![], None);
        self.app.apply_workspace(ws);
    }

    /// The start-up and resync merge.
    async fn pull(&mut self) {
        if self.rng.below(2) == 0 {
            self.server.catch_up(None);
        }
        let snapshot = self.server.snapshot();
        let store = self.service.store.lock().await;
        store
            .merge_workspace_from_server(WorkspaceData {
                tasks: snapshot.tasks,
                projects: snapshot.projects,
                areas: snapshot.areas,
                tags: snapshot.tags,
                plans: Vec::new(),
            })
            .unwrap();
        store
            .merge_plans_snapshot(snapshot.plans.unwrap_or_default())
            .unwrap();
    }

    async fn act(&mut self, mutation: PendingMutation) {
        self.app.undo.cooldown_until = None;
        self.app.enqueue_mutation(mutation);
        process_next_mutation(&mut self.app, &self.handler).await;
    }

    async fn history(&mut self, dir: Direction) {
        let view = self.app.current_view_key();
        let history = &self.app.undo.history;
        let ops: Vec<&'static str> = match dir {
            Direction::Undo => history
                .resolve_undo_view(&view)
                .and_then(|v| history.peek_undo(&v)),
            Direction::Redo => history
                .resolve_redo_view(&view)
                .and_then(|v| history.peek_redo(&v)),
        }
        .map(|entry| entry.ops.iter().map(op_name).collect())
        .unwrap_or_default();
        let undo = matches!(dir, Direction::Undo);
        self.act(if undo {
            PendingMutation::Undo
        } else {
            PendingMutation::Redo
        })
        .await;
        if self.app.has_pending_mutations() {
            // Deferred by a running push: drop the request, keep the entry.
            self.trace.push("  deferred".to_string());
            while self.app.take_next_mutation().is_some() {}
            self.service.store.lock().await.push_gate().thank();
        } else {
            self.trace.push(format!("  replayed {ops:?}"));
            if !ops.is_empty() {
                let (from, to) = if undo {
                    (&mut self.intent.undo, &mut self.intent.redo)
                } else {
                    (&mut self.intent.redo, &mut self.intent.undo)
                };
                let wanted = from.pop().expect("the app has more history than was made");
                to.push(std::mem::replace(&mut self.intent.now, wanted));
            }
            for op in ops {
                *self.replayed.entry((op, undo)).or_default() += 1;
            }
        }
    }

    fn name(&mut self) -> String {
        self.named += 1;
        format!("n{}", self.named)
    }

    fn ids(&mut self, kind: EntityKind) -> Option<String> {
        let data = &self.app.data;
        let ids: Vec<String> = match kind {
            EntityKind::Tasks => data.tasks.iter().map(|t| t.id.clone()).collect(),
            EntityKind::Projects => data.projects.iter().map(|p| p.id.clone()).collect(),
            EntityKind::Areas => data.areas.iter().map(|a| a.id.clone()).collect(),
            EntityKind::Tags => data.tags.iter().map(|t| t.id.clone()).collect(),
            EntityKind::Plans => data.plans.iter().map(|p| p.id.clone()).collect(),
            EntityKind::Collections => Vec::new(),
        };
        self.rng.pick(&ids)
    }

    /// The entry the next undo would replay, to see whether an edit made one.
    fn newest_entry(&self) -> Option<String> {
        let history = &self.app.undo.history;
        let view = history.resolve_undo_view(&self.app.current_view_key())?;
        history
            .peek_undo(&view)
            .map(|entry| format!("{:?}", entry.ops))
    }

    /// One thing the user does, and what they want by it.
    async fn edit(&mut self) {
        let (before, newest) = (self.intent.now.clone(), self.newest_entry());
        self.do_edit().await;
        if self.newest_entry() == newest {
            assert_eq!(before, self.intent.now, "an edit without an undo entry");
        } else {
            self.intent.undo.push(before);
            self.intent.redo.clear();
        }
    }

    /// Note what the user wants of a task; not of a header, which no intent
    /// is about.
    fn want(&mut self, id: &str, field: &str, value: impl Into<serde_json::Value>) {
        if let Some(task) = self.intent.now.tasks.get_mut(id) {
            task[field] = value.into();
        }
    }

    fn want_flipped(&mut self, id: &str, field: &str) {
        if let Some(task) = self.intent.now.tasks.get_mut(id) {
            task[field] = (!task[field].as_bool().unwrap()).into();
        }
    }

    fn want_no_tag(&mut self, id: &str) {
        self.intent.now.tags.remove(id);
        for task in self.intent.now.tasks.values_mut() {
            let tags = task["tagIds"].as_array_mut().unwrap();
            tags.retain(|t| t != id);
        }
    }

    async fn do_edit(&mut self) {
        let step = self.rng.below(24);
        self.trace.push(format!("edit {step}"));
        let name = self.name();
        let order = format!("0|{}z", self.named);
        let mutation = match step {
            0 | 1 => {
                let new = task(&new_id(), &name);
                let body = serde_json::to_value(task_to_api_json(&new)).unwrap();
                let made = Rows::from([(("tasks", new.id.clone()), body)]);
                self.intent.now.tasks.append(&mut Wanted::on(&made).tasks);
                let ctx = self.app.mutation_context();
                let outcome = self.handler.handle_create_task(&ctx, new).await;
                self.app.apply_outcome(outcome);
                None
            }
            2 => self.ids(EntityKind::Tasks).map(|id| {
                self.want_flipped(&id, "isFlagged");
                PendingMutation::ToggleFlag(id)
            }),
            3 => self.ids(EntityKind::Tasks).map(|id| {
                self.want(&id, "notes", name.clone());
                PendingMutation::UpdateNotes(id, name)
            }),
            4 => self.ids(EntityKind::Tasks).map(|id| {
                self.want_flipped(&id, "isCompleted");
                PendingMutation::ToggleCompletion(id)
            }),
            5 => self.ids(EntityKind::Tasks).map(|id| {
                self.want(&id, "isTrashed", true);
                PendingMutation::TrashTask(id)
            }),
            6 | 7 => {
                if let Some(id) = self.ids(EntityKind::Tasks) {
                    self.want(&id, "order", order.clone());
                    let patch = TaskReorderPatch {
                        order,
                        project_id: None,
                        area_id: None,
                        parent: None,
                        restore_status: None,
                        carried: vec![],
                    };
                    let ctx = self.app.mutation_context();
                    let outcome = self.handler.handle_reorder_task(&ctx, id, patch).await;
                    self.app.apply_outcome(outcome);
                }
                None
            }
            8 | 9 => {
                let tags = self.app.data.tags.clone();
                let tag = self.rng.pick(&tags);
                self.ids(EntityKind::Tasks).map(|id| {
                    let ids: Vec<String> = tag.iter().map(|t| t.id.clone()).collect();
                    self.want(&id, "tagIds", ids);
                    PendingMutation::UpdateTaskTags(id, tag.into_iter().collect())
                })
            }
            10 | 11 => {
                // Creates half the time, renames the other half.
                let id = self
                    .ids(EntityKind::Tags)
                    .filter(|_| self.rng.below(2) == 0);
                let patch = TagEditPatch {
                    name: name.clone(),
                    custom_color: None,
                    parent_id: None,
                };
                self.act(PendingMutation::SaveTag(
                    id.clone(),
                    FormEdit {
                        saved: patch,
                        opened: None,
                    },
                ))
                .await;
                // Only the app knows the id of a new one.
                let named = |t: &&Tag| t.name == name;
                let made = self.app.data.tags.iter().find(named).map(|t| t.id.clone());
                let id = id.or(made).expect("a tag was made");
                self.intent.now.tags.insert(id, name);
                None
            }
            12 => self.ids(EntityKind::Tags).map(|id| {
                self.want_no_tag(&id);
                PendingMutation::DeleteTag(id)
            }),
            13 => {
                // One that tasks carry.
                let tasks = self.app.data.tasks.iter();
                let carried: Vec<String> = tasks
                    .flat_map(|t| t.tags.iter().map(|g| g.id.clone()))
                    .collect();
                self.rng.pick(&carried).map(|id| {
                    self.want_no_tag(&id);
                    PendingMutation::DeleteTag(id)
                })
            }
            other => self.other_edit(other, name, order),
        };
        if let Some(mutation) = mutation {
            self.act(mutation).await;
        }
    }

    /// The edits of the kinds no intent is about.
    fn other_edit(
        &mut self,
        choice: usize,
        name: String,
        order: String,
    ) -> Option<PendingMutation> {
        match choice {
            14 => Some(PendingMutation::CreateEntity(PendingCreateEntity::Area {
                id: new_id(),
                name,
                order,
            })),
            15 => {
                let area_id = self.ids(EntityKind::Areas);
                Some(PendingMutation::CreateEntity(
                    PendingCreateEntity::Project {
                        id: new_id(),
                        name,
                        order,
                        area_id,
                    },
                ))
            }
            16 => {
                let project_id = self.ids(EntityKind::Projects);
                Some(PendingMutation::CreateEntity(PendingCreateEntity::Header {
                    id: new_id(),
                    title: name,
                    order,
                    project_id,
                    area_id: None,
                }))
            }
            17 => {
                let tasks = self.app.data.tasks.iter();
                let headers: Vec<String> = tasks
                    .filter(|t| t.task_type == Some(crate::models::TaskType::Header))
                    .map(|t| t.id.clone())
                    .collect();
                self.rng.pick(&headers).map(PendingMutation::DeleteHeader)
            }
            18 => self.ids(EntityKind::Areas).map(|id| {
                PendingMutation::EditArea(
                    id,
                    FormEdit {
                        opened: None,
                        saved: AreaEditPatch {
                            name,
                            notes: Some("notes".to_string()),
                        },
                    },
                )
            }),
            19 => {
                let mode = if self.rng.below(2) == 0 {
                    DeleteAreaMode::Cascade
                } else {
                    DeleteAreaMode::MoveContentsThenDelete { new_area_id: None }
                };
                self.ids(EntityKind::Areas)
                    .map(|id| PendingMutation::DeleteArea(id, mode))
            }
            20 => self
                .ids(EntityKind::Projects)
                .map(PendingMutation::MarkReviewed),
            21 => self
                .ids(EntityKind::Projects)
                .map(|id| PendingMutation::TrashProject(id, DeleteProjectMode::Cascade)),
            _ => {
                let plans = self.app.data.plans.clone();
                let known = self.rng.pick(&plans).filter(|_| self.rng.below(2) == 0);
                let mut changes = ChangeSet::default();
                if let Some(plan) = known {
                    changes.updated_plans = vec![Plan { name, ..plan }];
                } else {
                    changes.added_plans = vec![Plan {
                        id: new_id(),
                        name,
                        ..Plan::default()
                    }];
                }
                Some(PendingMutation::WritePlans(PlanWrite {
                    label: "Plan".to_string(),
                    changes,
                    feedback: None,
                    record_undo: true,
                    select: None,
                }))
            }
        }
    }

    async fn user_step(&mut self) {
        match self.rng.below(10) {
            0..=4 => self.edit().await,
            5..=7 => {
                self.trace.push("undo".to_string());
                self.history(Direction::Undo).await;
                if self.rng.below(3) == 0 {
                    self.trace.push("redo".to_string());
                    self.history(Direction::Redo).await;
                }
            }
            _ => {
                self.trace.push("redo".to_string());
                self.history(Direction::Redo).await;
            }
        }
    }

    /// A push pass with the user still typing; `cut_off`: the app dies at
    /// some point of it.
    async fn push(&mut self, cut_off: bool) {
        self.trace.push(format!("push, cut off: {cut_off}"));
        let service = self.service.clone();
        let (tx, _rx) = mpsc::channel(8);
        let mut pass = Box::pin(async move { service.push_changes(&tx).await });
        let (mut polls, mut typed) = (0, 0);
        let dies_at = cut_off.then(|| self.rng.below(30));
        loop {
            let done = tokio::select! {
                biased;
                r = &mut pass => { r.unwrap(); true }
                () = tokio::task::yield_now() => false,
            };
            if done || dies_at == Some(polls) {
                break;
            }
            polls += 1;
            if typed < 4 && self.rng.below(8) == 0 {
                typed += 1;
                self.trace.push(" during the push:".to_string());
                self.user_step().await;
            }
        }
        drop(pass);
        if cut_off {
            self.trace.push("restart".to_string());
            self.restart().await;
        }
    }

    async fn step(&mut self) {
        match self.rng.below(20) {
            0..=2 => self.push(false).await,
            3 => self.push(true).await,
            4 => {
                self.trace.push("pull".to_string());
                self.pull().await;
                let before = self.seen_by_the_user();
                let ws = self.service.store.lock().await.load_workspace().unwrap();
                self.app.apply_workspace(ws);
                assert_eq!(before, self.seen_by_the_user(), "a pull changed the data");
            }
            5 => {
                self.trace.push("pull and restart".to_string());
                self.pull().await;
                self.restart().await;
            }
            _ => self.user_step().await,
        }
    }

    /// Every row in the app, as it would be sent.
    fn seen_by_the_user(&self) -> Rows {
        fn add<T: HasId>(
            rows: &mut Rows,
            kind: EntityKind,
            of: &[T],
            body: fn(&T) -> UpsertPayload,
        ) {
            for row in of {
                let key = (kind.as_store_name(), row.id().to_string());
                rows.insert(key, serde_json::to_value(body(row)).unwrap());
            }
        }
        let data = self.app.data.full_workspace();
        let mut rows = Rows::new();
        add::<Task>(&mut rows, EntityKind::Tasks, &data.tasks, task_to_api_json);
        add::<Project>(
            &mut rows,
            EntityKind::Projects,
            &data.projects,
            project_to_api_json,
        );
        add::<Area>(&mut rows, EntityKind::Areas, &data.areas, area_to_api_json);
        add::<Tag>(&mut rows, EntityKind::Tags, &data.tags, tag_to_api_json);
        add::<Plan>(&mut rows, EntityKind::Plans, &data.plans, plan_to_api_json);
        rows
    }

    /// The server behaves again: it ends up with what the user sees.
    async fn settle_and_check(&mut self) {
        *self.server.faults.lock().unwrap() = 0;
        self.server.catch_up(None);
        let (tx, _rx) = mpsc::channel(64);
        // Rows that timed out sit up to eight passes out.
        for _ in 0..12 {
            self.service.push_changes(&tx).await.unwrap();
            if self.service.store.lock().await.count_needing_sync() == 0 {
                break;
            }
        }
        let rows = self.server.rows.lock().unwrap().clone();
        assert_eq!(rows, self.seen_by_the_user());
        assert_eq!(Wanted::on(&rows), self.intent.now, "not what was asked for");
        let store = self.service.store.lock().await;
        assert_eq!(store.count_needing_sync(), 0);
        assert!(!store.set_aside_path().exists(), "nothing was set aside");
    }
}

#[tokio::test]
async fn the_server_ends_up_with_what_the_user_sees() {
    let cases = std::env::var("UNDO_PROPERTY_CASES")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(CASES);
    let mut replayed = Replayed::new();
    for seed in 0..cases {
        let mut case = Case::new(seed).await;
        let run = std::panic::AssertUnwindSafe(async {
            for _ in 0..STEPS {
                case.step().await;
            }
            case.settle_and_check().await;
        });
        // A failure names its seed and what led to it.
        let failed = catch(run).await;
        if let Some(panic) = failed {
            eprintln!("seed {seed}:\n{}", case.trace.join("\n"));
            std::panic::resume_unwind(panic);
        }
        for (op, times) in &case.replayed {
            *replayed.entry(*op).or_default() += times;
        }
    }
    eprintln!("{cases} cases of {STEPS} steps; replayed: {replayed:?}");
    for op in ["create", "update", "delete", "reorder", "tag links"] {
        for undo in [true, false] {
            assert!(
                replayed.contains_key(&(op, undo)),
                "{op}, undo {undo}: not run"
            );
        }
    }
}

/// Run `future` to its end; `Some` when it panicked.
async fn catch(
    future: impl Future<Output = ()> + std::panic::UnwindSafe,
) -> Option<Box<dyn std::any::Any + Send>> {
    let mut future = Box::pin(future);
    std::future::poll_fn(move |cx| {
        let polled =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| future.as_mut().poll(cx)));
        match polled {
            Ok(std::task::Poll::Pending) => std::task::Poll::Pending,
            Ok(std::task::Poll::Ready(())) => std::task::Poll::Ready(None),
            Err(panic) => std::task::Poll::Ready(Some(panic)),
        }
    })
    .await
}

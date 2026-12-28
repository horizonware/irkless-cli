//! What a push pass sends, in which order, and when it stops.
//!
//! The rule: kinds go in dependency order and rows in the order they were
//! written, but whatever last met an outage (no answer, 429, 502-504) goes
//! behind the rest, the one that failed longest ago first; that holds for
//! kinds and for the rows of a kind. An outage ends the pass for its kind
//! only, since it may be about that row or kind alone, and the next kind is
//! tried; the second outage of a pass ends the pass, and so do a lost session,
//! a lapsed account and the time limit. So a pass waits for at most two
//! unanswered requests; a failing row holds the others of its kind up for one
//! pass, and failing kinds hold the working ones up for as many passes as
//! there are pairs of them. A row whose request timed out also sits out the
//! next 1, 2, 4, then 8 passes, unless it is edited. A row that names a new
//! row which may still land (of any kind) waits until it has: a parent always
//! goes first. Rows that did not get through hold a resync back twice in a row
//! at most: after that it goes ahead, and the merge keeps every unpushed row
//! or sets it aside.
//!
//! An open subtask, trashed ones included, also waits for the unsent
//! completion of its parent: the server completes every open subtask it knows
//! when that arrives, so one sent earlier would end up completed. It stops
//! waiting once the server refuses the parent, or the parent has failed
//! [`MAX_ERRORS`] times with an error of its own or [`MAX_TIMEOUTS`] times by
//! timing out. What would stop any row (no connection, 429, 502, 503, a lost
//! session, a lapsed account) doesn't count, but a server that lets everything
//! time out can't be told from one slow row and does. After that the subtask
//! goes behind the parent if both are sent in a pass, and without it
//! otherwise; if the parent gets through later all the same, the server
//! completes that subtask after all. That is better than never sending it.
//! The counts are kept in memory, per write: an edit of the parent, its
//! success or a restart starts them again, so the wait does too. A parent the
//! server never had is a new row, which its subtasks wait for without a limit.
//!
//! An undo that waits, or quitting, ends a pass after the row it is on
//! (`PushGate`); that row and its kind go last in the next pass.
//!
//! An edit makes a late row a new one, so a row whose requests time out and
//! that is edited before every single pass, together with the rows written
//! after it, keeps going first. Any pass without such edits ends that.
//!
//! What this can't rule out: a request that got no answer may still be
//! carried out by the server later, even after a newer write of the same row
//! was answered. The next pull then shows the older state (an older edit, a
//! restored row deleted, an undone row back), and nothing tells that from
//! another device having done it, so it is taken over like any other change.

use std::collections::{HashMap, HashSet};

use super::payload::UpsertPayload;
use super::session::session_loss;
use crate::api::HttpStatusError;
use crate::core::entity::EntityKind;
use crate::core::sync_metadata::{SyncState, WithSync};
use crate::store::StoredEntity;

/// A request that got no answer in time.
#[derive(Debug)]
pub(in crate::sync) struct Stalled;

impl std::fmt::Display for Stalled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the server did not answer in time")
    }
}

impl std::error::Error for Stalled {}

/// A failure that is not about what was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outage {
    TimedOut,
    /// The request failed without an answer (or without being sent), or the
    /// server asked for a pause or was not there (429, 502, 503).
    NotNow,
    /// The session ended: every request would be refused.
    SignedOut,
}

impl Outage {
    /// `None`: the error is about this one row.
    pub(super) fn of(err: &anyhow::Error) -> Option<Self> {
        use reqwest::StatusCode;
        if err.is::<Stalled>() {
            return Some(Self::TimedOut);
        }
        if session_loss(err).is_some() {
            return Some(Self::SignedOut);
        }
        match err.downcast_ref::<HttpStatusError>().map(|e| e.status) {
            None
            | Some(
                StatusCode::TOO_MANY_REQUESTS
                | StatusCode::BAD_GATEWAY
                | StatusCode::SERVICE_UNAVAILABLE,
            ) => Some(Self::NotNow),
            // A gateway gave up waiting, as we would have.
            Some(StatusCode::GATEWAY_TIMEOUT) => Some(Self::TimedOut),
            Some(_) => None,
        }
    }
}

/// Outages after which a pass ends.
pub(super) const MAX_OUTAGES: usize = 2;

/// Errors of its own after which a parent's open subtasks wait no longer.
const MAX_ERRORS: u32 = 3;

/// The same for timeouts: more, since they may be about the whole server.
const MAX_TIMEOUTS: u32 = 5;

/// Most passes a row sits out in a row.
const MAX_SKIP: u32 = 8;

/// The kinds, in dependency order: a plan names tasks and projects.
const KINDS: [EntityKind; 6] = [
    EntityKind::Areas,
    EntityKind::Projects,
    EntityKind::Tags,
    EntityKind::Tasks,
    EntityKind::Collections,
    EntityKind::Plans,
];

/// A row whose last request met an outage.
#[derive(Debug)]
struct Late {
    /// The write it was: an edit since makes it a different request.
    write_seq: u64,
    /// The pass it happened in.
    pass: u64,
    /// Requests in a row that timed out.
    timeouts: u32,
    /// Passes it still sits out.
    skip: u32,
}

/// How often one write of a row has failed in a way that may be about it.
#[derive(Debug, Default)]
struct Failures {
    write_seq: u64,
    errors: u32,
    timeouts: u32,
}

/// The rows and kinds that met an outage and have not got through since.
#[derive(Debug, Default)]
pub(super) struct LateRows {
    /// The number of the running (or last) pass.
    pass: u64,
    kinds: HashMap<EntityKind, u64>,
    rows: HashMap<(EntityKind, String), Late>,
    failures: HashMap<(EntityKind, String), Failures>,
}

impl LateRows {
    /// Start a pass: the kinds in the order to send them.
    pub(super) fn begin_pass(&mut self) -> [EntityKind; 6] {
        self.pass += 1;
        let mut kinds = KINDS;
        kinds.sort_by_key(|kind| self.kinds.get(kind).copied().unwrap_or(0));
        kinds
    }

    /// A request about this kind as a whole met an outage.
    pub(super) fn note_kind(&mut self, kind: EntityKind) {
        self.kinds.insert(kind, self.pass);
    }

    /// The row's request met an outage.
    pub(super) fn note<T: StoredEntity>(&mut self, row: &WithSync<T>, outage: Outage) {
        self.note_kind(T::KIND);
        let write_seq = row.sync.write_seq;
        let key = (T::KIND, row.entity.id().to_string());
        let timeouts = match outage {
            Outage::TimedOut => {
                let before = self.rows.get(&key).filter(|l| l.write_seq == write_seq);
                before.map_or(0, |late| late.timeouts).saturating_add(1)
            }
            // Those cost no time: nothing to sit out.
            Outage::NotNow | Outage::SignedOut => 0,
        };
        let skip = match timeouts {
            0 => 0,
            n => MAX_SKIP.min(1 << (n - 1).min(8)),
        };
        let late = Late {
            write_seq,
            pass: self.pass,
            timeouts,
            skip,
        };
        self.rows.insert(key, late);
    }

    /// The row's request failed: `outage`, or an error about this row.
    pub(super) fn count<T: StoredEntity>(&mut self, row: &WithSync<T>, outage: Option<Outage>) {
        let key = (T::KIND, row.entity.id().to_string());
        let failures = self.failures.entry(key).or_default();
        if failures.write_seq != row.sync.write_seq {
            *failures = Failures {
                write_seq: row.sync.write_seq,
                ..Failures::default()
            };
        }
        match outage {
            None => failures.errors += 1,
            Some(Outage::TimedOut) => failures.timeouts += 1,
            Some(Outage::NotNow | Outage::SignedOut) => {}
        }
    }

    /// Has the parent failed too often for its subtasks to wait for it?
    fn is_given_up(&self, kind: EntityKind, id: &str) -> bool {
        let failures = self.failures.get(&(kind, id.to_string()));
        failures.is_some_and(|f| f.errors >= MAX_ERRORS || f.timeouts >= MAX_TIMEOUTS)
    }

    /// The pass was asked to stop after this row: it and its kind have had
    /// their turn.
    pub(super) fn note_turn(&mut self, (kind, id, write_seq): (EntityKind, String, u64)) {
        self.note_kind(kind);
        self.rows.entry((kind, id)).or_insert(Late {
            write_seq,
            pass: self.pass,
            timeouts: 0,
            skip: 0,
        });
    }

    /// The server answered the row's request.
    pub(super) fn clear<T: StoredEntity>(&mut self, row: &WithSync<T>) {
        self.kinds.remove(&T::KIND);
        self.rows.remove(&(T::KIND, row.entity.id().to_string()));
    }

    /// Put `dirty` (in write order) in the order to send it. `new`: every row,
    /// of any kind, that the server may not have yet.
    pub(super) fn queue<T: StoredEntity>(
        &mut self,
        dirty: Vec<WithSync<T>>,
        new: &HashSet<String>,
        to_api_json: fn(&T) -> UpsertPayload,
    ) -> Queue<T> {
        let writes: HashMap<&str, u64> = dirty
            .iter()
            .map(|e| (e.entity.id(), e.sync.write_seq))
            .collect();
        self.rows
            .retain(|(kind, id), _| *kind != T::KIND || writes.contains_key(id.as_str()));
        self.failures.retain(|(kind, id), failures| {
            *kind != T::KIND || writes.get(id.as_str()) == Some(&failures.write_seq)
        });
        drop(writes);
        let bodies: Vec<serde_json::Value> = dirty
            .iter()
            .map(|row| match row.sync.sync_state {
                SyncState::Deleted => serde_json::Value::Null,
                _ => serde_json::to_value(to_api_json(&row.entity)).unwrap_or_default(),
            })
            .collect();
        let completing = completing_parents(&dirty, &bodies);
        let mut awaited = HashSet::new();
        let mut sitting_out = 0;
        let mut rows: Vec<(u64, Queued<T>)> = Vec::with_capacity(dirty.len());
        for ((row, body), parent) in dirty.into_iter().zip(&bodies).zip(completing) {
            let id = row.entity.id().to_string();
            let late = self
                .rows
                .get_mut(&(T::KIND, id.clone()))
                .filter(|late| late.write_seq == row.sync.write_seq);
            let failed_in = late.as_ref().map_or(0, |late| late.pass);
            if let Some(late) = late.filter(|late| late.skip > 0) {
                late.skip -= 1;
                sitting_out += 1;
                continue;
            }
            let mut needs = Vec::new();
            if !new.is_empty() {
                collect_named(body, new, &mut needs);
                needs.retain(|named| *named != id);
            }
            if let Some(parent) = parent {
                if !self.is_given_up(T::KIND, &parent) {
                    awaited.insert(parent.clone());
                }
                // Behind it in any case, if both are sent.
                needs.push(parent);
            }
            rows.push((failed_in, Queued { row, needs }));
        }
        rows.sort_by_key(|(failed_in, _)| *failed_in);
        Queue {
            send: parents_first(rows.into_iter().map(|(_, queued)| queued).collect()),
            sitting_out,
            awaited,
        }
    }
}

/// For each row: its parent, if the row is an open subtask and the parent's
/// completion is unsent too.
fn completing_parents<T: StoredEntity>(
    dirty: &[WithSync<T>],
    bodies: &[serde_json::Value],
) -> Vec<Option<String>> {
    let is_completed = |body: &serde_json::Value| body["isCompleted"] == true;
    let completed: HashSet<&str> = dirty
        .iter()
        .zip(bodies)
        .filter(|(_, body)| is_completed(body))
        .map(|(row, _)| row.entity.id())
        .collect();
    bodies
        .iter()
        .map(|body| {
            let parent = body["parentId"].as_str().filter(|_| !is_completed(body))?;
            completed.contains(parent).then(|| parent.to_string())
        })
        .collect()
}

/// One kind's rows for one pass.
pub(super) struct Queue<T> {
    pub(super) send: Vec<Queued<T>>,
    /// Rows that sit this pass out.
    pub(super) sitting_out: usize,
    /// The parents, new or not, that open subtasks still wait for.
    pub(super) awaited: HashSet<String>,
}

pub(super) struct Queued<T> {
    pub(super) row: WithSync<T>,
    /// The new rows it names, and its parent if that is being completed.
    pub(super) needs: Vec<String>,
}

/// Move each row behind the queued rows it needs, and leave the order alone
/// otherwise.
fn parents_first<T: StoredEntity>(mut rows: Vec<Queued<T>>) -> Vec<Queued<T>> {
    let mut sorted = Vec::with_capacity(rows.len());
    while !rows.is_empty() {
        let left: HashSet<String> = rows
            .iter()
            .map(|queued| queued.row.entity.id().to_string())
            .collect();
        let before = rows.len();
        let (blocked, free): (Vec<_>, Vec<_>) = rows
            .into_iter()
            .partition(|queued| queued.needs.iter().any(|id| left.contains(id)));
        rows = blocked;
        sorted.extend(free);
        if rows.len() == before {
            // They need each other: none could ever go if each waited.
            for queued in &mut rows {
                queued.needs.clear();
            }
        }
    }
    sorted
}

/// Add every string in `body` that is one of `ids` to `named`.
fn collect_named(body: &serde_json::Value, ids: &HashSet<String>, named: &mut Vec<String>) {
    match body {
        serde_json::Value::String(s) if ids.contains(s) => named.push(s.clone()),
        serde_json::Value::Array(items) => {
            for item in items {
                collect_named(item, ids, named);
            }
        }
        serde_json::Value::Object(fields) => {
            for field in fields.values() {
                collect_named(field, ids, named);
            }
        }
        _ => {}
    }
}

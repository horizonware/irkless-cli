//! The order a push pass sends its rows in. Normally that is the order they
//! were written in. A row whose request got no answer goes behind the others
//! the next time, and sits out passes if it keeps doing that, so one row can
//! neither starve the rest nor hold a resync back for good. A row that names
//! a new one still on its way waits for it: a parent always goes first.

use std::collections::{HashMap, HashSet};

use super::payload::UpsertPayload;
use super::session::session_loss;
use crate::api::HttpStatusError;
use crate::core::entity::EntityKind;
use crate::core::sync_metadata::{SyncState, WithSync};
use crate::store::StoredEntity;

/// A request that got no answer in time.
#[derive(Debug)]
pub(super) struct Stalled;

impl std::fmt::Display for Stalled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the server did not answer in time")
    }
}

impl std::error::Error for Stalled {}

/// Why a pass can't go on: the next request would only meet the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PassEnd {
    TimedOut,
    /// The request failed without an answer (or without being sent).
    NoAnswer,
    /// The server asked for a pause (429, 503), or takes nothing from us
    /// (the session ended).
    Busy,
}

impl PassEnd {
    /// `None`: the error is about this one row; the pass goes on.
    pub(super) fn of(err: &anyhow::Error) -> Option<Self> {
        use reqwest::StatusCode;
        if err.is::<Stalled>() {
            return Some(Self::TimedOut);
        }
        if session_loss(err).is_some() {
            return Some(Self::Busy);
        }
        match err.downcast_ref::<HttpStatusError>().map(|e| e.status) {
            None => Some(Self::NoAnswer),
            Some(StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE) => {
                Some(Self::Busy)
            }
            Some(_) => None,
        }
    }
}

/// Unanswered requests in a row after which a row is not about to get
/// through: more than the two passes of one sync cycle.
const KEEPS_FAILING: u32 = 3;

/// Most passes a row sits out in a row.
const MAX_SKIP: u32 = 8;

/// A row whose last request ended its pass.
#[derive(Debug)]
struct Late {
    /// The write it was: an edit since makes it a different request.
    write_seq: u64,
    /// Requests in a row that got no answer.
    unanswered: u32,
    /// Passes it still sits out.
    skip: u32,
}

/// The rows that ended earlier passes.
#[derive(Debug, Default)]
pub(super) struct LateRows(HashMap<(EntityKind, String), Late>);

impl LateRows {
    /// The row's request ended the pass. Returns whether it keeps doing
    /// that: then it no longer counts as about to get through.
    pub(super) fn note<T: StoredEntity>(&mut self, row: &WithSync<T>, end: PassEnd) -> bool {
        let write_seq = row.sync.write_seq;
        let key = (T::KIND, row.entity.id().to_string());
        let late = self
            .0
            .entry(key)
            .and_modify(|late| {
                if late.write_seq != write_seq {
                    late.unanswered = 0;
                }
                late.write_seq = write_seq;
            })
            .or_insert(Late {
                write_seq,
                unanswered: 0,
                skip: 0,
            });
        if end != PassEnd::Busy {
            late.unanswered = late.unanswered.saturating_add(1);
        }
        // Without a connection every row fails at once and at no cost; only a
        // row that uses the whole wait up is worth skipping.
        if end == PassEnd::TimedOut {
            late.skip = MAX_SKIP.min(1 << (late.unanswered - 1).min(8));
        }
        late.unanswered >= KEEPS_FAILING
    }

    /// The server answered the row's request.
    pub(super) fn clear<T: StoredEntity>(&mut self, row: &WithSync<T>) {
        self.0.remove(&(T::KIND, row.entity.id().to_string()));
    }

    /// Put `dirty` (in write order) in the order to send it. `held` gathers,
    /// over a whole pass, the new rows that don't go in it: what names one of
    /// them can't go either.
    pub(super) fn queue<T: StoredEntity>(
        &mut self,
        dirty: Vec<WithSync<T>>,
        held: &mut HashSet<String>,
        to_api_json: fn(&T) -> UpsertPayload,
    ) -> Queue<T> {
        let ids: HashSet<&str> = dirty.iter().map(|e| e.entity.id()).collect();
        self.0
            .retain(|(kind, id), _| *kind != T::KIND || ids.contains(id.as_str()));
        drop(ids);
        let mut queue = Queue {
            send: Vec::with_capacity(dirty.len()),
            waiting: 0,
            failed: 0,
        };
        let mut last: Vec<WithSync<T>> = Vec::new();
        let mut last_new: HashSet<String> = HashSet::new();
        for row in dirty {
            let id = row.entity.id().to_string();
            let is_new = row.sync.sync_state == SyncState::New;
            let names = |others: &HashSet<String>| {
                !others.is_empty()
                    && row.sync.sync_state != SyncState::Deleted
                    && serde_json::to_value(to_api_json(&row.entity))
                        .is_ok_and(|body| names_any(&body, others))
            };
            let late = self
                .0
                .get_mut(&(T::KIND, id.clone()))
                .filter(|late| late.write_seq == row.sync.write_seq);
            let is_late = late.is_some();
            let (mut sits_out, mut about_to_land) = (false, false);
            if let Some(late) = late.filter(|late| late.skip > 0) {
                late.skip -= 1;
                sits_out = true;
                about_to_land = late.unanswered < KEEPS_FAILING;
            }
            if sits_out || names(held) {
                if about_to_land {
                    queue.failed += 1;
                } else {
                    queue.waiting += 1;
                }
                if is_new {
                    held.insert(id);
                }
            } else if is_late || names(&last_new) {
                if is_new {
                    last_new.insert(id);
                }
                last.push(row);
            } else {
                queue.send.push(row);
            }
        }
        queue.send.append(&mut last);
        queue
    }
}

/// One kind's rows for one pass.
pub(super) struct Queue<T> {
    pub(super) send: Vec<WithSync<T>>,
    /// Rows that sit this pass out: the ones that keep failing, and those
    /// that need another row on the server first.
    pub(super) waiting: usize,
    /// Rows that sit it out and may well get through the next time.
    pub(super) failed: usize,
}

/// Whether any string in `body` is one of `ids`.
fn names_any(body: &serde_json::Value, ids: &HashSet<String>) -> bool {
    match body {
        serde_json::Value::String(s) => ids.contains(s),
        serde_json::Value::Array(items) => items.iter().any(|v| names_any(v, ids)),
        serde_json::Value::Object(fields) => fields.values().any(|v| names_any(v, ids)),
        _ => false,
    }
}

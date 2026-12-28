//! The handler contract (spec `cli-mutation-pipeline`): the same mutation
//! on the same context gives the same outcome from `MockHandler` and
//! `StoreHandler`. No `App` is built anywhere here: handlers compute from a
//! `MutationContext` and report a `MutationOutcome`.

use std::sync::Arc;

use tempfile::TempDir;
use tokio::sync::{Mutex, mpsc};

use super::{HistoryRequest, MockHandler, MutationHandler, StoreHandler};
use crate::app::feedback::Feedback;
use crate::app::mutation_outcome::{MutationContext, MutationOutcome};
use crate::core::commands::{BulkAction, GtdFlag, TagEditPatch, TrashEntity};
use crate::core::status_groups::GroupMove;
use crate::core::workspace::WorkspaceData;
use crate::models::{Project, Tag, Task};
use crate::store::Store;
use crate::undo::{Direction, EntitySnapshot, UndoEntry, UndoOp};

fn task(id: &str, title: &str) -> Task {
    Task {
        id: id.to_string(),
        title: title.to_string(),
        is_in_inbox: true,
        order: Some(format!("0|h{id}")),
        ..Task::default()
    }
}

fn context() -> MutationContext {
    MutationContext {
        workspace: WorkspaceData {
            tasks: vec![
                task("t1", "One"),
                task("t2", "Two"),
                Task {
                    is_trashed: true,
                    ..task("t9", "Nine")
                },
            ],
            projects: vec![Project {
                id: "p1".to_string(),
                name: "Project".to_string(),
                order: Some("0|hz".to_string()),
                ..Project::default()
            }],
            tags: vec![Tag {
                id: "g1".to_string(),
                name: "home".to_string(),
                ..Tag::default()
            }],
            ..WorkspaceData::default()
        },
        ..MutationContext::default()
    }
}

/// A store holding exactly `ctx`'s workspace, all synced.
fn store_for(ctx: &MutationContext) -> (StoreHandler, TempDir) {
    let tmp = TempDir::new().unwrap();
    let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
    let ws = &ctx.workspace;
    store.merge_snapshot(ws.tasks.clone()).unwrap();
    store.merge_snapshot(ws.projects.clone()).unwrap();
    store.merge_snapshot(ws.areas.clone()).unwrap();
    store.merge_snapshot(ws.tags.clone()).unwrap();
    store.merge_snapshot(ws.plans.clone()).unwrap();
    // The receiver is dropped: sync signals are fire-and-forget.
    let (tx, _rx) = mpsc::channel(16);
    let handler = StoreHandler {
        store: Arc::new(Mutex::new(store)),
        sync_cmd_tx: tx,
        client: None,
    };
    (handler, tmp)
}

/// Everything an outcome says, with the per-run parts (timestamps, fresh
/// uuids) masked so two handlers' outcomes compare byte for byte.
fn seen(o: &MutationOutcome) -> String {
    // Row order in a file is not part of the contract (lists sort by rank):
    // a replay re-adds rows at the end of the store's file.
    let landed = o.landed.as_ref().map(|l| {
        let ws = &l.workspace;
        let rows = serde_json::json!({
            "tasks": by_id(&ws.tasks, |t| &t.id), "projects": by_id(&ws.projects, |p| &p.id),
            "areas": by_id(&ws.areas, |a| &a.id), "tags": by_id(&ws.tags, |t| &t.id),
            "plans": by_id(&ws.plans, |p| &p.id),
        });
        (rows.to_string(), l.rebuild_sidebar)
    });
    let undo = o.undo.as_ref().map(|u| (&u.label, format!("{:?}", u.ops)));
    let history = o.history.as_ref().map(|h| (h.dir, &h.view));
    let raw = format!(
        "{landed:?}\n{undo:?}\n{:?}\n{:?}\n{history:?}\n{:?}",
        o.feedback,
        o.effects,
        o.deferred.is_some()
    );
    mask(&raw)
}

fn by_id<T: Clone>(rows: &[T], id: impl Fn(&T) -> &String) -> Vec<T> {
    let mut rows = rows.to_vec();
    rows.sort_by(|a, b| id(a).cmp(id(b)));
    rows
}

/// Replace RFC 3339 timestamps and v4 uuids with placeholders.
fn mask(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        if let Some(n) = timestamp_len(&b[i..]) {
            out.push_str("<ts>");
            i += n;
        } else if is_uuid(&b[i..]) {
            out.push_str("<uuid>");
            i += 36;
        } else {
            let ch = s[i..].chars().next().unwrap_or_default();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn timestamp_len(b: &[u8]) -> Option<usize> {
    let digits = |r: std::ops::Range<usize>| {
        r.into_iter()
            .all(|k| b.get(k).is_some_and(u8::is_ascii_digit))
    };
    if !(digits(0..4) && b.get(4) == Some(&b'-') && digits(5..7) && b.get(10) == Some(&b'T')) {
        return None;
    }
    let tail = b[11..]
        .iter()
        .position(|c| !(c.is_ascii_digit() || matches!(c, b':' | b'.' | b'+' | b'-' | b'Z')))
        .unwrap_or(b.len() - 11);
    Some(11 + tail)
}

fn is_uuid(b: &[u8]) -> bool {
    b.len() >= 36
        && b[..36].iter().enumerate().all(|(k, c)| match k {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// Run `$call` (with `h: &dyn MutationHandler`, `ctx`) on both handlers
/// against the same context and require identical outcomes.
macro_rules! agree {
    ($name:ident, |$h:ident, $ctx:ident| $call:expr) => {
        #[tokio::test]
        async fn $name() {
            let $ctx = context();
            let (store, _tmp) = store_for(&$ctx);
            let mock = {
                let $h: &dyn MutationHandler = &MockHandler;
                seen(&$call.await)
            };
            let real = {
                let $h: &dyn MutationHandler = &store;
                seen(&$call.await)
            };
            assert_eq!(mock, real);
            assert!(mock.contains("Some(("), "the case landed something: {mock}");
        }
    };
}

agree!(toggle_flag, |h, ctx| h
    .handle_toggle_flag(&ctx, "t1".into()));
agree!(toggle_completion, |h, ctx| h
    .handle_toggle_completion(&ctx, "t1".into()));
agree!(update_notes, |h, ctx| h.handle_update_notes(
    &ctx,
    "t1".into(),
    "Notes".into()
));
agree!(set_gtd_flag, |h, ctx| h.handle_set_gtd_flag(
    &ctx,
    "t1".into(),
    GtdFlag::Today
));
agree!(status_group_move, |h, ctx| h.handle_move_to_status_group(
    &ctx,
    "t1".into(),
    GroupMove::Someday
));
agree!(trash_task, |h, ctx| h.handle_trash_task(&ctx, "t2".into()));
agree!(bulk_flag, |h, ctx| h.handle_bulk(
    &ctx,
    BulkAction::Flag,
    vec!["t1".into(), "t2".into()]
));
agree!(mark_reviewed, |h, ctx| h
    .handle_mark_reviewed(&ctx, "p1".into()));
agree!(create_task, |h, ctx| h
    .handle_create_task(&ctx, task("t3", "Three")));
agree!(edit_tag, |h, ctx| h.handle_save_tag(
    &ctx,
    Some("g1".into()),
    TagEditPatch {
        name: "Home".into(),
        custom_color: None,
        parent_id: None,
    }
));
agree!(delete_tag, |h, ctx| h.handle_delete_tag(&ctx, "g1".into()));
agree!(permanent_delete, |h, ctx| h
    .handle_permanent_delete(&ctx, TrashEntity::Task("t9".into())));

/// Undo of a flag, from the same recorded entry.
#[tokio::test]
async fn undo_agrees() {
    let ctx = context();
    let flagged = MockHandler.handle_toggle_flag(&ctx, "t1".into()).await;
    let record = flagged.undo.expect("a flag records undo");
    let mut after = ctx.clone();
    after.workspace = flagged.landed.expect("landed").workspace;
    let request = || HistoryRequest {
        may_wait_elsewhere: true,
        dir: Direction::Undo,
        view: "inbox".to_string(),
        entry: UndoEntry {
            label: record.label.clone(),
            ops: record.ops.clone(),
            seq: 1,
        },
        undone_tags: Vec::new(),
    };

    let (store, _tmp) = store_for(&after);
    let mock = seen(&MockHandler.handle_history(&after, request()).await);
    let real = seen(&store.handle_history(&after, request()).await);

    assert_eq!(mock, real);
    assert!(mock.contains("Undone { label: \"Toggle flag\""), "{mock}");
}

/// Redo of a task with a tag that is not there: made again if an undo here
/// took it away, left off otherwise.
#[tokio::test]
async fn redo_agrees_on_a_missing_tag() {
    let ctx = context();
    let tag = Tag {
        id: "missing".into(),
        name: "Missing".into(),
        ..Tag::default()
    };
    let mut created = task("t8", "Eight");
    created.tags = vec![tag.clone()];
    let after = EntitySnapshot::Task(Box::new(created));
    for (undone_tags, count) in [(vec![tag], 1), (Vec::new(), 0)] {
        let request = || HistoryRequest {
            dir: Direction::Redo,
            may_wait_elsewhere: true,
            view: "inbox".to_string(),
            entry: UndoEntry {
                label: "Create task".to_string(),
                ops: vec![UndoOp::Create {
                    after: after.clone(),
                }],
                seq: 1,
            },
            undone_tags: undone_tags.clone(),
        };
        let (store, _tmp) = store_for(&ctx);
        let real = store.handle_history(&ctx, request()).await;
        let mock = MockHandler.handle_history(&ctx, request()).await;

        assert_eq!(seen(&mock), seen(&real));
        let data = real.landed.expect("landed").workspace;
        let redone = data.tasks.iter().find(|t| t.id == "t8").unwrap();
        assert_eq!(redone.tags.len(), count);
        assert_eq!(
            data.tags.iter().filter(|t| t.id == "missing").count(),
            count
        );
    }
}

/// Spec "Handler is testable without UI state".
#[tokio::test]
async fn the_store_handler_reports_a_flag_without_an_app() {
    let ctx = context();
    let (store, _tmp) = store_for(&ctx);

    let outcome = store.handle_toggle_flag(&ctx, "t1".into()).await;

    let landed = outcome.landed.expect("the flag landed");
    assert!(
        landed
            .workspace
            .tasks
            .iter()
            .any(|t| t.id == "t1" && t.is_flagged)
    );
    assert_eq!(
        outcome.undo.map(|u| u.label).as_deref(),
        Some("Toggle flag")
    );
    assert_eq!(outcome.feedback, None::<Feedback>);
}

/// Auto-move to Logbook (`cli-auto-logbook`): both handlers log the same
/// rows, record no undo and say nothing.
#[tokio::test]
async fn auto_logbook_agrees_and_records_no_undo() {
    let now = chrono::Utc::now();
    let ago = |days: i64| Some((now - chrono::Duration::days(days)).to_rfc3339());
    let done = |id: &str, parent: Option<&str>, days: i64| Task {
        is_completed: true,
        is_in_inbox: false,
        completed_at: ago(days),
        parent_id: parent.map(str::to_string),
        ..task(id, id)
    };
    let mut ctx = context();
    ctx.workspace.tasks.extend([
        done("old", None, 10),
        done("recent", None, 2),
        done("waits", Some("t1"), 30),
    ]);
    ctx.workspace.projects.push(Project {
        id: "p2".to_string(),
        name: "Done".to_string(),
        is_completed: true,
        completed_at: ago(30),
        order: Some("0|i".to_string()),
        ..Project::default()
    });
    let (store, _tmp) = store_for(&ctx);

    let mock_outcome = MockHandler.handle_auto_logbook(&ctx, 7, now).await;
    let real_outcome = store.handle_auto_logbook(&ctx, 7, now).await;

    assert!(mock_outcome.undo.is_none() && real_outcome.undo.is_none());
    let mock = seen(&mock_outcome);
    assert_eq!(mock, seen(&real_outcome));
    let landed = mock_outcome.landed.expect("the sweep landed");
    let logged: Vec<&str> = landed
        .workspace
        .tasks
        .iter()
        .filter(|t| t.is_logged)
        .map(|t| t.id.as_str())
        .collect();
    assert_eq!(logged, ["old"]);
    assert!(
        landed
            .workspace
            .projects
            .iter()
            .any(|p| p.id == "p2" && p.is_logged)
    );
}

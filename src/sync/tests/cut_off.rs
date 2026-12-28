//! Deltas the server cuts off at its cap (`truncated` / `nextSince`).

use super::*;
use crate::sync::pull::MAX_DELTA_PAGES;

const START: &str = "2026-12-01T00:00:00+00:00";
const NEXT: &str = "2026-12-02T00:00:00+00:00";
const SERVER: &str = "2026-12-27T00:00:00+00:00";
const LATER: &str = "2026-12-27T00:01:00+00:00";

fn page(id: &str, next: Option<&str>, server_time: &str) -> SyncData {
    SyncData {
        tasks: vec![task(id, id)],
        server_time: Some(server_time.to_string()),
        truncated: next.is_some(),
        next_since: next.map(str::to_string),
        ..Default::default()
    }
}

fn started(pages: Vec<Option<SyncData>>) -> (Arc<MockRemote>, SyncService, TempDir) {
    let remote = Arc::new(MockRemote::default());
    *remote.etag.lock().unwrap() = Some("new".to_string());
    *remote.delta_pages.lock().unwrap() = pages.into();
    let (mut service, tmp) = harness(remote.clone());
    service.last_sync_time = Some(START.to_string());
    service.last_etag = Some("old".to_string());
    service.store_shape = STORE_SHAPE;
    (remote, service, tmp)
}

/// Cursor and `ETag` as the next start reads them, and the tasks held.
fn on_disk(tmp: &TempDir) -> (Option<String>, Option<String>, Vec<String>) {
    let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
    let state = store.load_sync_state().unwrap();
    let mut ids: Vec<_> = store.load_workspace().unwrap().tasks;
    ids.sort_by(|a, b| a.id.cmp(&b.id));
    let ids = ids.into_iter().map(|t| t.id).collect();
    (state.last_sync_time, state.last_etag, ids)
}

fn some(s: &str) -> Option<String> {
    Some(s.to_string())
}

#[tokio::test]
async fn the_rest_of_a_cut_off_delta_comes_in_the_same_pull() {
    let (remote, mut service, tmp) = started(vec![
        Some(page("a", Some(NEXT), SERVER)),
        Some(page("b", None, LATER)),
    ]);
    let (tx, _rx) = mpsc::channel(8);

    service.sync_cycle(&tx).await;

    assert_eq!(*remote.fetch_since.lock().unwrap(), [START, NEXT]);
    let (cursor, etag, ids) = on_disk(&tmp);
    assert_eq!(ids, ["a", "b"]);
    assert_eq!(cursor, some(SERVER), "the first page's time");
    assert_eq!(etag, some("new"));
}

/// The connection drops between two pages, or the app is killed there: what
/// is on disk goes on from the page that arrived.
#[tokio::test]
async fn a_pull_stopped_between_pages_goes_on_from_there() {
    let (remote, mut service, tmp) = started(vec![Some(page("a", Some(NEXT), SERVER)), None]);
    let (tx, _rx) = mpsc::channel(8);

    service.sync_cycle(&tx).await;

    let (cursor, etag, ids) = on_disk(&tmp);
    assert_eq!(ids, ["a"]);
    assert_eq!(cursor, some(NEXT), "not past what arrived");
    assert_ne!(etag, some("new"), "the next poll still sees a change");

    // The next start.
    let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
    let mut service = SyncService::new(Arc::new(Mutex::new(store)), remote.clone());
    service.load_state().await.unwrap();
    *remote.sync_data.lock().unwrap() = page("b", None, LATER);
    service.sync_cycle(&tx).await;

    assert_eq!(
        remote.fetch_since.lock().unwrap().last(),
        some(NEXT).as_ref()
    );
    assert_eq!(on_disk(&tmp).2, ["a", "b"]);
}

/// A cut-off page that names no later time would be asked for forever: the
/// whole snapshot comes instead.
#[tokio::test]
async fn a_cut_off_delta_without_progress_takes_the_full_snapshot() {
    for next in [
        None,
        Some(START),
        Some("2026-11-01T00:00:00Z"),
        Some("soon"),
    ] {
        let mut stuck = page("a", Some(NEXT), SERVER);
        stuck.next_since = next.map(str::to_string);
        let (remote, mut service, tmp) = started(vec![Some(stuck)]);
        *remote.full_snapshot.lock().unwrap() = SyncData {
            tasks: vec![task("a", "a"), task("b", "b")],
            ..page("a", None, LATER)
        };
        let (tx, _rx) = mpsc::channel(8);

        service.sync_cycle(&tx).await;

        assert_eq!(remote.fetch_since.lock().unwrap().len(), 1, "{next:?}");
        assert_eq!(*remote.full_fetches.lock().unwrap(), 1, "{next:?}");
        assert_eq!(
            on_disk(&tmp),
            (some(LATER), some("new"), vec!["a".into(), "b".into()])
        );
    }
}

/// And if that snapshot can't be had, nothing is taken as received.
#[tokio::test]
async fn a_cut_off_delta_without_progress_or_snapshot_keeps_the_cursor() {
    let mut stuck = page("a", Some(NEXT), SERVER);
    stuck.next_since = None;
    let (remote, mut service, _tmp) = started(vec![Some(stuck)]);
    *remote.full_offline.lock().unwrap() = true;
    let (tx, _rx) = mpsc::channel(8);

    service.sync_cycle(&tx).await;

    assert_eq!(service.last_sync_time, some(START));
    assert_eq!(service.last_etag, some("old"));
}

#[tokio::test]
async fn a_pull_takes_so_many_pages_and_leaves_the_rest_to_the_next() {
    let time = |n: usize| {
        let start = chrono::DateTime::parse_from_rfc3339(START).unwrap();
        (start + chrono::Duration::minutes(n as i64)).to_rfc3339()
    };
    let pages = (1..=MAX_DELTA_PAGES + 1)
        .map(|n| Some(page("a", Some(&time(n)), SERVER)))
        .collect();
    let (remote, mut service, tmp) = started(pages);
    let (tx, mut rx) = mpsc::channel(8);
    let drain = tokio::spawn(async move { while rx.recv().await.is_some() {} });

    service.sync_cycle(&tx).await;

    assert_eq!(remote.fetch_since.lock().unwrap().len(), MAX_DELTA_PAGES);
    let (cursor, etag, _) = on_disk(&tmp);
    assert_eq!(cursor, Some(time(MAX_DELTA_PAGES)));
    assert_ne!(etag, some("new"));
    drain.abort();
}

/// A row written in the seconds the server's own time leaves out is sent
/// again next time, even when the cut-off page already went past them.
#[tokio::test]
async fn the_saved_cursor_never_passes_the_server_time() {
    let (_remote, mut service, tmp) = started(vec![
        Some(page("a", Some("2026-12-27T00:00:04+00:00"), SERVER)),
        None,
    ]);
    let (tx, _rx) = mpsc::channel(8);

    service.sync_cycle(&tx).await;

    assert_eq!(on_disk(&tmp).0, some(SERVER));
}

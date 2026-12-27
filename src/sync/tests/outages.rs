//! Outages during a push pass, among the rows of one kind. The kinds among
//! each other: `failing_kinds`.

use super::*;
use crate::models::Project;
use reqwest::StatusCode;

const A: &str = "aaaaaaaa-0000-4000-8000-000000000001";
const B: &str = "aaaaaaaa-0000-4000-8000-000000000002";
const C: &str = "aaaaaaaa-0000-4000-8000-000000000003";
const D: &str = "aaaaaaaa-0000-4000-8000-000000000004";

async fn with_tasks(remote: &Arc<MockRemote>, tasks: Vec<Task>) -> (SyncService, TempDir) {
    let (mut service, tmp) = harness(remote.clone());
    service.request_timeout = std::time::Duration::from_millis(10);
    {
        let store = service.store.lock().await;
        for task in tasks {
            store.add_entity(task).unwrap();
        }
    }
    (service, tmp)
}

fn attempts(remote: &MockRemote) -> Vec<String> {
    std::mem::take(&mut *remote.attempts.lock().unwrap())
}

#[tokio::test]
async fn an_outage_ends_the_pass_and_the_next_one_starts_with_another_row() {
    let busy = [
        Some(StatusCode::TOO_MANY_REQUESTS),
        Some(StatusCode::SERVICE_UNAVAILABLE),
        None, // no connection
    ];
    for status in busy {
        let remote = Arc::new(MockRemote::default());
        let rows = vec![task(A, "A"), task(B, "B"), task(C, "C")];
        let (service, _tmp) = with_tasks(&remote, rows).await;
        match status {
            Some(status) => {
                let mut statuses = remote.upsert_statuses.lock().unwrap();
                statuses.extend([A, B, C].map(|id| (id.to_string(), status)));
            }
            None => *remote.upsert_fails.lock().unwrap() = true,
        }
        let (tx, _rx) = mpsc::channel(8);

        let tally = service.push_changes(&tx).await.unwrap();
        assert_eq!(attempts(&remote), [A], "{status:?}");
        assert_eq!((tally.failed, tally.waiting), (3, 0), "{status:?}");
        service.push_changes(&tx).await.unwrap();
        assert_eq!(attempts(&remote), [B], "{status:?}");

        remote.upsert_statuses.lock().unwrap().clear();
        *remote.upsert_fails.lock().unwrap() = false;
        service.push_changes(&tx).await.unwrap();
        assert_eq!(attempts(&remote), [C, A, B], "{status:?}");
    }
}

/// An error about one row says nothing about the next.
#[tokio::test]
async fn a_server_error_on_one_row_does_not_end_the_pass() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = with_tasks(&remote, vec![task(A, "A"), task(B, "B")]).await;
    let error = StatusCode::INTERNAL_SERVER_ERROR;
    remote
        .upsert_statuses
        .lock()
        .unwrap()
        .insert(A.to_string(), error);
    let (tx, _rx) = mpsc::channel(8);

    let tally = service.push_changes(&tx).await.unwrap();

    assert_eq!(attempts(&remote), [A, B]);
    assert_eq!((tally.synced, tally.failed), (1, 1));
}

#[tokio::test]
async fn a_row_that_is_never_answered_starves_nothing_and_holds_no_resync_back() {
    let remote = Arc::new(MockRemote::default());
    let rows = vec![task(A, "Slow"), task(B, "B"), task(C, "C")];
    let (mut service, _tmp) = with_tasks(&remote, rows).await;
    remote.upsert_hangs_for.lock().unwrap().push(A.to_string());
    service.data_generation = Some(1);
    *remote.data_generation.lock().unwrap() = Some(2);
    remote.full_snapshot.lock().unwrap().tasks = vec![task(D, "From server")];
    let (tx, _rx) = mpsc::channel(64);

    service.sync_cycle(&tx).await;
    let mut pushed: Vec<String> = attempts(&remote);
    pushed.sort();
    assert_eq!(pushed, [A, B, C], "the others went the next time");
    for _ in 0..12 {
        service.sync_cycle(&tx).await;
    }

    assert_eq!(service.data_generation, Some(2), "resynced");
    let slow = attempts(&remote).iter().filter(|id| *id == A).count();
    assert!((2..=4).contains(&slow), "tried now and then: {slow}");
    let store = service.store.lock().await;
    let left = store.get_needing_sync::<Task>().unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].entity.title, "Slow", "still here, still to be sent");
}

#[tokio::test]
async fn rows_that_name_a_new_late_row_go_after_it() {
    let remote = Arc::new(MockRemote::default());
    let child = Task {
        parent_id: Some(A.to_string()),
        ..task(B, "Child")
    };
    let rows = vec![task(A, "Parent"), child, task(C, "Other")];
    let (service, _tmp) = with_tasks(&remote, rows).await;
    remote.upsert_hangs_for.lock().unwrap().push(A.to_string());
    let (tx, _rx) = mpsc::channel(8);

    service.push_changes(&tx).await.unwrap();
    let tally = service.push_changes(&tx).await.unwrap();
    assert_eq!(attempts(&remote), [A, C], "the child waits");
    assert_eq!((tally.synced, tally.failed, tally.waiting), (1, 1, 1));

    remote.upsert_hangs_for.lock().unwrap().clear();
    service.push_changes(&tx).await.unwrap();
    assert_eq!(attempts(&remote), [A, B]);
}

#[tokio::test]
async fn a_task_waits_for_its_new_project_but_not_for_a_synced_one() {
    for project_is_new in [true, false] {
        let remote = Arc::new(MockRemote::default());
        let project = Project {
            id: A.to_string(),
            name: "Slow".to_string(),
            ..Project::default()
        };
        let member = Task {
            project_id: Some(A.to_string()),
            ..task(B, "Member")
        };
        let (service, _tmp) = with_tasks(&remote, vec![member, task(C, "Other")]).await;
        {
            let store = service.store.lock().await;
            if project_is_new {
                store.add_entity(project).unwrap();
            } else {
                store.merge_snapshot(vec![project]).unwrap();
                store
                    .update_entity::<Project>(A, |p| p.name = "Renamed".to_string())
                    .unwrap();
            }
        }
        remote.upsert_hangs_for.lock().unwrap().push(A.to_string());
        let (tx, _rx) = mpsc::channel(8);

        service.push_changes(&tx).await.unwrap();

        let expected: &[&str] = if project_is_new { &[A, C] } else { &[A, B, C] };
        assert_eq!(attempts(&remote), expected, "new: {project_is_new}");
    }
}

/// An edit makes it another request: it is tried again right away.
#[tokio::test]
async fn an_edited_late_row_is_tried_again() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = with_tasks(&remote, vec![task(A, "Too much")]).await;
    remote.upsert_hangs_for.lock().unwrap().push(A.to_string());
    let (tx, _rx) = mpsc::channel(8);
    service.push_changes(&tx).await.unwrap();
    service.push_changes(&tx).await.unwrap();
    assert_eq!(attempts(&remote), [A]);

    remote.upsert_hangs_for.lock().unwrap().clear();
    service
        .store
        .lock()
        .await
        .update_entity::<Task>(A, |t| t.title = "Less".to_string())
        .unwrap();
    service.push_changes(&tx).await.unwrap();

    assert_eq!(attempts(&remote), [A]);
}

/// The same for a row whose connection drops every time while the others and
/// the polls get through.
#[tokio::test]
async fn a_row_whose_connection_always_drops_holds_no_resync_back() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, _tmp) = with_tasks(&remote, vec![task(A, "Dropped")]).await;
    *remote.upsert_fails.lock().unwrap() = true;
    service.data_generation = Some(1);
    *remote.data_generation.lock().unwrap() = Some(2);
    let (tx, _rx) = mpsc::channel(64);

    service.sync_cycle(&tx).await;
    assert_eq!(service.data_generation, Some(1), "it may be about to land");
    for _ in 0..3 {
        service.sync_cycle(&tx).await;
    }

    assert_eq!(service.data_generation, Some(2), "resynced");
    assert_eq!(service.store.lock().await.count_needing_sync(), 1, "kept");
}

/// Nine rows whose gateway gives up on them, slowly, before one that would
/// go through: it is not kept waiting for all of them.
#[tokio::test]
async fn rows_a_gateway_gives_up_on_do_not_hold_the_others_up() {
    for status in [StatusCode::GATEWAY_TIMEOUT, StatusCode::BAD_GATEWAY] {
        let remote = Arc::new(MockRemote::default());
        let (service, _tmp) = harness(remote.clone());
        let id = |n: usize| format!("cccccccc-0000-4000-8000-00000000000{n}");
        for n in 0..=9 {
            let store = service.store.lock().await;
            store.add_entity(task(&id(n), "T")).unwrap();
            if n < 9 {
                let mut statuses = remote.upsert_statuses.lock().unwrap();
                statuses.insert(id(n), status);
            }
        }
        let (tx, _rx) = mpsc::channel(32);

        for pass in 1..=9 {
            service.push_changes(&tx).await.unwrap();
            assert_eq!(remote.attempts.lock().unwrap().len(), pass, "{status}");
        }
        service.push_changes(&tx).await.unwrap();

        let store = service.store.lock().await;
        assert_eq!(store.count_needing_sync(), 9, "{status}: the last one went");
    }
}

/// The time limit of a request waits for a sign-in renewal it is part of.
#[tokio::test]
async fn a_request_is_not_cut_off_while_it_renews_the_sign_in() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, _tmp) = harness(remote.clone());
    service.request_timeout = std::time::Duration::from_millis(5);
    remote.refreshing.store(true, Ordering::Relaxed);

    let answer = service.bounded(async {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        Ok("renewed")
    });

    assert_eq!(answer.await.unwrap(), "renewed");
}

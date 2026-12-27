//! One row, or every row, of one kind fails in every way an outage can: the
//! rest gets through within a pass or two, a resync goes ahead, and nothing
//! unsent is lost.

use super::*;
use crate::models::{Area, Project};
use crate::store::StoredEntity;
use reqwest::StatusCode;

const KINDS: [EntityKind; 6] = [
    EntityKind::Areas,
    EntityKind::Projects,
    EntityKind::Tags,
    EntityKind::Tasks,
    EntityKind::Collections,
    EntityKind::Plans,
];

#[derive(Debug, Clone, Copy)]
enum How {
    Status(StatusCode),
    Dropped,
    TimedOut,
}

const HOWS: [How; 4] = [
    How::Status(StatusCode::SERVICE_UNAVAILABLE),
    How::Status(StatusCode::TOO_MANY_REQUESTS),
    How::Dropped,
    How::TimedOut,
];

/// The two rows of a kind; the first is the one that fails.
fn id(kind: EntityKind, n: usize) -> String {
    let k = KINDS.iter().position(|other| *other == kind).unwrap();
    format!("aaaaaaaa-0000-4000-8000-00000000{k:02}{n:02}")
}

type Fails = Box<dyn Fn(EntityKind, &str) -> bool + Send + Sync>;

/// Takes every write but those that `fails` names.
struct Failing {
    inner: MockRemote,
    how: How,
    fails: Fails,
    /// Writes that failed, and those taken.
    failed: StdMutex<usize>,
    taken: StdMutex<Vec<String>>,
}

impl Failing {
    fn new(
        how: How,
        fails: impl Fn(EntityKind, &str) -> bool + Send + Sync + 'static,
    ) -> Arc<Self> {
        let inner = MockRemote::default();
        *inner.data_generation.lock().unwrap() = Some(2);
        inner.sync_data.lock().unwrap().plans = Some(vec![]);
        inner.full_snapshot.lock().unwrap().plans = Some(vec![]);
        Arc::new(Self {
            inner,
            how,
            fails: Box::new(fails),
            failed: StdMutex::default(),
            taken: StdMutex::default(),
        })
    }

    async fn write(&self, kind: EntityKind, id: &str) -> Result<()> {
        if !(self.fails)(kind, id) {
            self.taken.lock().unwrap().push(id.to_string());
            return Ok(());
        }
        *self.failed.lock().unwrap() += 1;
        match self.how {
            How::Status(status) => Err(crate::api::HttpStatusError {
                operation: "write".to_string(),
                status,
                body: String::new(),
            }
            .into()),
            How::Dropped => anyhow::bail!("connection closed"),
            How::TimedOut => std::future::pending().await,
        }
    }

    fn taken(&self) -> Vec<String> {
        let mut taken = self.taken.lock().unwrap().clone();
        taken.sort();
        taken
    }
}

#[async_trait::async_trait]
impl RemoteSyncApi for Failing {
    async fn check_sync_status(&self) -> Result<SyncStatusProbe> {
        self.inner.check_sync_status().await
    }
    async fn fetch_changes_since(&self, since: &str) -> Result<SyncData> {
        self.inner.fetch_changes_since(since).await
    }
    async fn fetch_full_snapshot(&self) -> Result<SyncData> {
        self.inner.fetch_full_snapshot().await
    }
    async fn fetch_account_standing(&self) -> Result<Option<AccountStanding>> {
        Ok(None)
    }
    async fn delete_entity(&self, kind: EntityKind, id: &str) -> Result<()> {
        self.write(kind, id).await
    }
    async fn upsert_entity(
        &self,
        kind: EntityKind,
        id: &str,
        _data: UpsertPayload,
    ) -> Result<Option<serde_json::Value>> {
        self.write(kind, id).await.map(|()| None)
    }
}

/// Two unsent rows of every kind: new ones, or deletes of synced ones.
async fn service(remote: &Arc<Failing>, deletes: bool) -> (SyncService, TempDir) {
    fn add<T: StoredEntity>(store: &Store, deletes: bool, row: impl Fn(String) -> T) {
        for n in 0..2 {
            let id = id(T::KIND, n);
            store.add_entity(row(id.clone())).unwrap();
            if deletes {
                store.mark_synced::<T>(&id).unwrap();
                store.mark_deleted::<T>(&id).unwrap();
            }
        }
    }
    let (mut service, tmp) = harness(remote.clone());
    service.request_timeout = std::time::Duration::from_millis(2);
    service.plans_enabled = true;
    service.data_generation = Some(1);
    {
        let store = service.store.lock().await;
        let name = "Row".to_string();
        add(&store, deletes, |id| Area {
            id,
            name: name.clone(),
            ..Area::default()
        });
        add(&store, deletes, |id| Project {
            id,
            name: name.clone(),
            ..Project::default()
        });
        add(&store, deletes, |id| Tag {
            id,
            name: name.clone(),
            ..Tag::default()
        });
        add(&store, deletes, |id| task(&id, "Row"));
        add(&store, deletes, |id| Collection {
            id,
            name: name.clone(),
            match_logic: Some("all".to_string()),
            filter_rules: Some(serde_json::json!({"rules": [
                {"field": "flagged", "operator": "equals", "value": true}
            ]})),
            ..Collection::default()
        });
        add(&store, deletes, |id| Plan {
            id,
            name: name.clone(),
            ..Plan::default()
        });
    }
    (service, tmp)
}

/// `count_needing_sync`, with the plans whatever the saved state says.
async fn unsent(service: &SyncService) -> usize {
    let store = service.store.lock().await;
    store.get_needing_sync::<Area>().unwrap().len()
        + store.get_needing_sync::<Project>().unwrap().len()
        + store.get_needing_sync::<Tag>().unwrap().len()
        + store.get_needing_sync::<Task>().unwrap().len()
        + store.get_needing_sync::<Collection>().unwrap().len()
        + store.get_needing_sync::<Plan>().unwrap().len()
}

fn everything_but(fails: impl Fn(EntityKind, &str) -> bool) -> Vec<String> {
    let all = KINDS
        .iter()
        .flat_map(|k| [(*k, id(*k, 0)), (*k, id(*k, 1))]);
    all.filter(|(kind, id)| !fails(*kind, id))
        .map(|(_, id)| id)
        .collect()
}

#[tokio::test]
async fn a_kind_answering_503_holds_nothing_else_up() {
    one_failing(HOWS[0]).await;
}

#[tokio::test]
async fn a_kind_answering_429_holds_nothing_else_up() {
    one_failing(HOWS[1]).await;
}

#[tokio::test]
async fn a_kind_dropping_the_connection_holds_nothing_else_up() {
    one_failing(HOWS[2]).await;
}

#[tokio::test]
async fn a_kind_that_never_answers_holds_nothing_else_up() {
    one_failing(HOWS[3]).await;
}

/// Each kind in turn: one row of it, or every row, for writes and deletes.
async fn one_failing(how: How) {
    for kind in KINDS {
        for (whole_kind, deletes) in [(false, false), (true, false), (true, true)] {
            let case = format!("{kind:?}, all: {whole_kind}, deletes: {deletes}");
            let fails =
                move |k: EntityKind, row: &str| k == kind && (whole_kind || row == id(kind, 0));
            let remote = Failing::new(how, fails);
            let (mut service, _tmp) = service(&remote, deletes).await;
            let (tx, _rx) = mpsc::channel(256);

            for _ in 0..2 {
                service.push_changes(&tx).await.unwrap();
            }
            assert_eq!(remote.taken(), everything_but(fails), "{case}");
            assert!(*remote.failed.lock().unwrap() <= 2 * 2, "{case}");

            for _ in 0..3 {
                service.sync_cycle(&tx).await;
            }
            assert_eq!(service.data_generation, Some(2), "resynced; {case}");
            let left = if whole_kind { 2 } else { 1 };
            assert_eq!(unsent(&service).await, left, "{case}");
        }
    }
}

/// Two kinds that fail use a pass up; the next one starts with the others.
#[tokio::test]
async fn two_failing_kinds_hold_the_others_up_for_one_pass() {
    let pairs = KINDS.into_iter().enumerate();
    let pairs = pairs.flat_map(|(n, one)| KINDS.into_iter().skip(n + 1).map(move |k| (one, k)));
    for ((one, other), how) in pairs.zip(HOWS.into_iter().cycle()) {
        let fails = move |k: EntityKind, _: &str| k == one || k == other;
        let remote = Failing::new(how, fails);
        let (service, _tmp) = service(&remote, false).await;
        let (tx, _rx) = mpsc::channel(256);

        for _ in 0..2 {
            service.push_changes(&tx).await.unwrap();
        }

        let case = format!("{one:?}, {other:?}, {how:?}");
        assert_eq!(remote.taken(), everything_but(fails), "{case}");
    }
}

/// Nothing gets through: a pass gives up after two requests, whatever waits.
#[tokio::test]
async fn an_outage_of_everything_ends_each_pass_after_two_requests() {
    for how in HOWS {
        let remote = Failing::new(how, |_, _| true);
        let (service, _tmp) = service(&remote, false).await;
        let (tx, _rx) = mpsc::channel(256);

        for pass in 1..=6 {
            let tally = service.push_changes(&tx).await.unwrap();
            assert_eq!(*remote.failed.lock().unwrap(), 2 * pass, "{how:?}");
            assert_eq!((tally.synced, tally.failed), (0, 12), "{how:?}");
        }
    }
}

/// A slow server that does answer: the pass stops starting requests in time.
#[tokio::test]
async fn a_pass_starts_no_request_after_its_time() {
    let remote = Failing::new(How::Dropped, |_, _| false);
    let (mut service, _tmp) = service(&remote, false).await;
    service.pass_timeout = std::time::Duration::ZERO;
    let (tx, _rx) = mpsc::channel(256);

    let tally = service.push_changes(&tx).await.unwrap();

    assert_eq!((tally.synced, tally.failed), (0, 12));
    assert!(remote.taken().is_empty());
}

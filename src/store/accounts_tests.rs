use super::*;
use crate::models::Task;
use std::cell::RefCell;

const ANN: Account<'static> = Account {
    id: "ann-id",
    email: "ann@example.com",
    also: "ann@work.example",
};
const BOB: Account<'static> = Account {
    id: "bob-id",
    email: "bob@example.com",
    also: "bob@example.com",
};

struct Profile {
    dir: tempfile::TempDir,
    username: RefCell<Option<String>>,
}

impl Profile {
    fn new() -> Self {
        let this = Self {
            dir: tempfile::TempDir::new().unwrap(),
            username: RefCell::new(None),
        };
        fs::create_dir_all(this.data().live).unwrap();
        this
    }

    fn data(&self) -> AccountData {
        AccountData {
            live: self.dir.path().join("data/prod"),
            shelf: self.dir.path().join("other-accounts/prod"),
            username: self.username.borrow().clone(),
        }
    }

    fn settle(&self, account: &Account<'_>) -> Settled {
        self.data().settle(account).unwrap()
    }

    fn store(&self) -> Store {
        Store::new_at(self.data().live).unwrap()
    }

    fn add(&self, id: &str) {
        let task = Task {
            id: id.to_string(),
            title: id.to_string(),
            ..Task::default()
        };
        self.store().add_entity(task).unwrap();
    }

    fn ids(&self) -> Vec<String> {
        let tasks = self.store().load_workspace().unwrap().tasks;
        tasks.into_iter().map(|t| t.id).collect()
    }

    /// What a version that doesn't know the owner fields does on a save.
    fn drop_owner(&self) {
        let live = self.data().live;
        let mut state = read_state(&live).unwrap().unwrap_or_default();
        (state.owner, state.owner_email) = (None, None);
        write_state(&live, &state).unwrap();
    }

    fn shelf(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(self.data().shelf) else {
            return vec![];
        };
        let names = entries.map(|e| e.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<String> = names.collect();
        names.sort();
        names
    }
}

#[test]
fn preferences_stay_with_the_computer_and_view_state_with_the_account() {
    let p = Profile::new();
    p.settle(&ANN);
    let live = p.data().live;
    fs::write(live.join("config.json"), "{\"theme_id\":\"x\"}").unwrap();
    fs::write(live.join("workspace.json"), "{\"focus_area_id\":\"a\"}").unwrap();

    let settled = p.settle(&BOB);

    assert_eq!(settled.put_away.unwrap().unsynced, 0);
    assert!(live.join("config.json").exists());
    assert!(!live.join("workspace.json").exists());
    p.settle(&ANN);
    assert!(live.join("workspace.json").exists());
}

/// Stop after each rename, as a crash would, and settle again: for the same
/// account, and for the other one.
#[test]
fn a_crash_between_the_steps_loses_nothing() {
    for recreated in [false, true] {
        for next in [&ANN, &BOB] {
            let p = Profile::new();
            p.settle(&BOB);
            p.add("bobs");
            p.settle(&ANN);
            p.add("anns");
            // Ann's data has been moved away; Bob's isn't back yet.
            p.data().put_away().unwrap();
            if recreated {
                fs::create_dir(p.data().live).unwrap();
            }

            assert_eq!(p.settle(next).returned, Some(1));
            let mine = if next.id == ANN.id { "anns" } else { "bobs" };
            assert_eq!(p.ids(), [mine]);
            assert_eq!(p.shelf().len(), 1);
            assert_eq!(p.settle(next), Settled::default(), "nothing left to do");
        }
    }
}

/// A failed move changes nothing and is an error, so nothing is synced.
#[cfg(unix)]
#[test]
fn data_that_cannot_be_moved_stays() {
    let p = Profile::new();
    p.settle(&ANN);
    p.add("anns");
    fs::write(p.dir.path().join("other-accounts"), "in the way").unwrap();

    assert!(p.data().settle(&BOB).is_err());

    assert_eq!(p.ids(), ["anns"]);
    p.store().require_owner("ann-id").unwrap();
    assert!(p.store().require_owner("bob-id").is_err());
}

#[test]
fn an_owner_is_known_by_id_whatever_the_email() {
    let p = Profile::new();
    p.settle(&ANN);
    p.add("anns");
    let renamed = Account {
        email: "new@example.com",
        also: "new@example.com",
        ..ANN
    };
    assert_eq!(p.settle(&renamed), Settled::default());
    // The old address now belongs to a new account.
    let reused = Account {
        id: "new-id",
        ..ANN
    };
    assert!(p.settle(&reused).put_away.is_some());
    assert!(p.ids().is_empty());
}

#[test]
fn changes_that_were_set_aside_count_as_data() {
    let p = Profile::new();
    let live = p.data().live;
    fs::write(live.join("set_aside.jsonl"), "{}\n").unwrap();

    let away = p.settle(&ANN).put_away.unwrap();

    assert_eq!(away.email, None);
    assert!(away.path.join("set_aside.jsonl").exists());
    assert_eq!(p.shelf(), ["unknown"]);
}

/// The username is replaced by a sign-in that couldn't settle: whose the old
/// data is must still be known at the next start.
#[test]
fn an_old_cache_remembers_the_username_it_had() {
    for username in [Some("ann@example.com"), None] {
        let p = Profile::new();
        p.add("old");
        *p.username.borrow_mut() = username.map(str::to_string);
        p.data().note_username().unwrap();
        *p.username.borrow_mut() = Some("bob@example.com".to_string());
        p.data().note_username().unwrap();

        let owner = p.data().someone_elses("bob@example.com").unwrap();
        assert_eq!(owner.as_deref(), username);
        assert_eq!(p.settle(&BOB).put_away.unwrap().email.as_deref(), username);
        assert_eq!(p.settle(&ANN).returned, username.map(|_| 1));
    }
}

/// An older version signed Ann in over Bob's data while hers was set aside.
#[test]
fn changes_waiting_from_before_a_downgrade_come_back() {
    let p = Profile::new();
    p.settle(&ANN);
    p.add("anns");
    p.settle(&BOB);
    p.drop_owner();
    *p.username.borrow_mut() = Some(ANN.email.to_string());
    p.add("later");

    assert_eq!(p.settle(&ANN), Settled::default(), "one thing at a time");
    assert_eq!(p.ids(), ["later"]);

    p.store().mark_synced::<Task>("later").unwrap();
    let settled = p.settle(&ANN);
    assert_eq!((settled.put_away, settled.returned), (None, Some(1)));
    assert_eq!(p.ids(), ["anns"]);
    assert_eq!(p.settle(&ANN), Settled::default());
}

#[test]
fn folder_names_never_lead_out_of_the_shelf() {
    for (email, name) in [
        (Some("ann@example.com"), "ann@example.com"),
        (Some("../../x"), "x"),
        (Some("a/b\\c:d\u{1b}"), "a-b-c-d"),
        (Some(".."), "unknown"),
        (Some(""), "unknown"),
        (None, "unknown"),
    ] {
        assert_eq!(folder_name(email), name);
    }
}

#[test]
fn an_account_without_an_id_settles_nothing() {
    let p = Profile::new();
    p.add("old");
    assert!(p.data().settle(&Account { id: " ", ..ANN }).is_err());
    assert_eq!(p.ids(), ["old"]);
}

/// A store opened before another account's data took the place.
#[test]
fn an_open_store_ends_for_good_when_the_data_is_anothers() {
    let p = Profile::new();
    p.settle(&ANN);
    p.add("anns");
    let open = p.store();
    let batched = |store: &Store| {
        let mut batch = store.batch();
        batch.add(Task {
            id: "late".to_string(),
            ..Task::default()
        })?;
        batch.commit()
    };
    let mut half_done = open.batch();
    half_done.add(Task::default()).unwrap();
    let state = open.load_sync_state().unwrap();
    p.settle(&BOB);

    let refused = [
        open.load_workspace().map(|_| ()),
        open.merge_snapshot(vec![Task::default()]),
        open.save_sync_state(&state),
        batched(&open),
        half_done.commit(),
    ];
    for result in refused {
        let ended = result.unwrap_err();
        assert!(ended.downcast_ref::<super::super::OtherOwner>().is_some());
    }
    assert!(p.ids().is_empty());
    p.store().require_owner("bob-id").unwrap();

    p.settle(&ANN);
    assert!(
        open.load_workspace().is_err(),
        "what it knew is out of date"
    );
    assert_eq!(p.ids(), ["anns"]);
}

/// An older version running beside this one drops the field; its next save
/// here puts it back.
#[test]
fn an_owner_dropped_by_an_older_version_is_written_again() {
    let p = Profile::new();
    p.settle(&ANN);
    let open = p.store();
    p.drop_owner();

    open.save_sync_state(&PersistentSyncState::default())
        .unwrap();

    let state = open.load_sync_state().unwrap();
    assert_eq!(state.owner.as_deref(), Some("ann-id"));
    assert_eq!(state.owner_email.as_deref(), Some("ann@example.com"));
}

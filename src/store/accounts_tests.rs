use super::*;
use crate::models::Task;
use serde_json::json;
use std::cell::RefCell;

pub(super) const ANN: Account<'static> = Account {
    id: "ann-id",
    email: "ann@example.com",
    also: "ann@work.example",
};
pub(super) const BOB: Account<'static> = Account {
    id: "bob-id",
    email: "bob@example.com",
    also: "bob@example.com",
};

pub(super) struct Profile {
    pub(super) dir: tempfile::TempDir,
    pub(super) username: RefCell<Option<String>>,
}

impl AccountData {
    pub(in crate::store) fn in_root(root: &Path) -> Self {
        Self {
            live: root.join("data/dev"),
            shelf: root.join("other-accounts/dev"),
            username: None,
        }
    }
}

impl Profile {
    pub(super) fn new() -> Self {
        let this = Self {
            dir: tempfile::TempDir::new().unwrap(),
            username: RefCell::new(None),
        };
        fs::create_dir_all(this.data().live).unwrap();
        this
    }

    pub(super) fn data(&self) -> AccountData {
        AccountData {
            live: self.dir.path().join("data/prod"),
            shelf: self.dir.path().join("other-accounts/prod"),
            username: self.username.borrow().clone(),
        }
    }

    pub(super) fn settle(&self, account: &Account<'_>) -> Settled {
        self.data().settle(account, None).unwrap()
    }

    pub(super) fn store(&self) -> Store {
        Store::new_at(self.data().live).unwrap()
    }

    pub(super) fn add(&self, id: &str) {
        let task = Task {
            id: id.to_string(),
            title: id.to_string(),
            ..Task::default()
        };
        self.store().add_entity(task).unwrap();
    }

    pub(super) fn ids(&self) -> Vec<String> {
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

    /// Replace the sync state by one with just these fields.
    pub(super) fn save_state(&self, fields: &serde_json::Value) {
        let state = serde_json::from_value(fields.clone()).unwrap();
        write_state(&self.data().live, &state).unwrap();
    }

    pub(super) fn shelf(&self) -> Vec<String> {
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
            p.data().put_away(None).unwrap();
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

    assert!(p.data().settle(&BOB, None).is_err());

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

/// The signs are written down before a sign-in replaces them, and one that
/// couldn't settle doesn't become evidence itself.
#[test]
fn an_old_cache_remembers_who_was_signed_in() {
    for (session, username, shown) in [
        (
            Some("ann@example.com"),
            Some("bob@example.com"),
            "ann@example.com",
        ),
        (None, Some("ann@example.com"), "ann@example.com"),
        (None, None, ""),
    ] {
        let p = Profile::new();
        p.add("old");
        p.save_state(&json!({"lastSyncTime": "2026-12-01T00:00:00Z"}));
        *p.username.borrow_mut() = username.map(str::to_string);
        p.data().note_signs(session.map(str::to_string)).unwrap();
        *p.username.borrow_mut() = Some("bob@example.com".to_string());
        p.data()
            .note_signs(Some("bob@example.com".to_string()))
            .unwrap();

        assert_ne!(p.data().may_show("bob@example.com").unwrap(), Shown::Yes);
        let away = p.settle(&BOB).put_away.unwrap();
        assert_eq!(away.email.as_deref().unwrap_or_default(), shown);
        assert_eq!(p.settle(&ANN).returned, (!shown.is_empty()).then_some(1));
    }
}

/// Data filed under the wrong name comes back by its row ids, next to newer
/// data of the same account too.
#[test]
fn wrongly_filed_data_comes_back_by_its_ids() {
    for name in ["bob@example.com", ""] {
        let p = Profile::new();
        p.add("synced");
        p.store().mark_synced::<Task>("synced").unwrap();
        p.add("unsynced");
        p.save_state(&json!({"ownerEmail": name}));
        p.data().put_away(None).unwrap();
        fs::create_dir(p.data().live).unwrap();
        let ids = HashSet::from(["synced".to_string()]);

        // Without the ids it isn't touched.
        assert_eq!(p.settle(&ANN), Settled::default());
        assert_eq!(p.data().question(&ANN).unwrap(), Question::Shelf);
        assert_eq!(p.data().question(&BOB).unwrap(), Question::Shelf);

        let settled = p.data().settle(&ANN, Some(&ids)).unwrap();
        assert_eq!(settled.returned, Some(1));
        assert_eq!(p.ids(), ["synced", "unsynced"]);
        assert_eq!(p.data().question(&ANN).unwrap(), Question::None);
    }
}

/// The ids say it isn't hers, whatever the sign-in says: nothing promises it
/// to her, and a locked account, whose ids can't be had, doesn't get it back.
/// The signs stay with it.
#[test]
fn a_sign_the_ids_contradict_is_kept_but_brings_nothing_back() {
    for session in [Some(ANN.email.to_string()), None] {
        let p = Profile::new();
        *p.username.borrow_mut() = Some(ANN.email.to_string());
        p.add("not-anns");
        p.store().mark_synced::<Task>("not-anns").unwrap();
        p.data().note_signs(session.clone()).unwrap();

        let settled = p.data().settle(&ANN, Some(&HashSet::new())).unwrap();

        assert_eq!(settled.put_away.unwrap().email, None);
        assert_eq!(p.shelf(), [ANN.email]);
        let kept = read_state(&p.data().shelf.join(ANN.email))
            .unwrap()
            .unwrap();
        assert_eq!(kept.owner_email, Some(session.unwrap_or_default()));
        assert_eq!(kept.last_username.as_deref(), Some(ANN.email));
        assert_eq!(p.settle(&ANN), Settled::default());
        let ids = HashSet::from(["not-anns".to_string()]);
        let back = p.data().settle(&BOB, Some(&ids)).unwrap();
        assert_eq!(back.returned, Some(0));
    }
}

/// Once the owner is recorded only the id counts: not the email, not the
/// folder's name, not the row ids.
#[test]
fn a_recorded_owner_is_final() {
    let p = Profile::new();
    p.settle(&ANN);
    p.add("anns");
    p.store().mark_synced::<Task>("anns").unwrap();
    p.add("unsynced");
    let ids = HashSet::from(["anns".to_string()]);
    p.data().settle(&BOB, Some(&ids)).unwrap();
    assert!(p.ids().is_empty());
    let shelf = p.data().shelf;
    fs::rename(shelf.join(ANN.email), shelf.join(BOB.email)).unwrap();
    let renamed = Account {
        email: "new@example.com",
        also: "new@example.com",
        ..ANN
    };

    assert_eq!(p.settle(&BOB), Settled::default());
    assert_eq!(p.settle(&renamed).returned, Some(1));
}

/// A copy with changes the server refused isn't passed over for an emptier,
/// newer one.
#[test]
fn refused_changes_come_back_first() {
    let p = Profile::new();
    p.settle(&ANN);
    fs::write(p.data().live.join("set_aside.jsonl"), "{}\n").unwrap();
    p.data().put_away(None).unwrap();
    p.settle(&BOB);
    p.save_state(&json!({"owner": "ann-id"}));
    p.settle(&BOB);

    p.settle(&ANN);

    assert!(p.data().live.join("set_aside.jsonl").exists());
}

/// A link's target can't be moved safely, and a moved relative link points
/// nowhere. Data that stays is fine through one.
#[cfg(unix)]
#[test]
fn a_linked_data_folder_is_used_but_not_moved() {
    for relative in [true, false] {
        let p = Profile::new();
        let live = p.data().live;
        let real = live.with_file_name("real");
        fs::rename(&live, &real).unwrap();
        let target = if relative { Path::new("real") } else { &real };
        std::os::unix::fs::symlink(target, &live).unwrap();
        p.settle(&ANN);
        p.add("anns");
        let before = fs::read_to_string(live.join("sync_state.json")).unwrap();

        let refused = p.data().settle(&BOB, None).unwrap_err().to_string();

        assert!(refused.contains("is a link"), "{refused}");
        assert_eq!(
            fs::read_to_string(live.join("sync_state.json")).unwrap(),
            before
        );
        assert_eq!(p.settle(&ANN), Settled::default());
        assert_eq!(p.ids(), ["anns"]);
        assert!(p.shelf().is_empty());
    }
}

/// What the message about an unreadable sync state tells the user to do.
#[test]
fn moving_an_unreadable_state_away_keeps_the_unsynced_rows() {
    let p = Profile::new();
    p.settle(&ANN);
    p.add("anns");
    let state = p.data().live.join("sync_state.json");
    fs::write(&state, "{").unwrap();
    let message = p.data().settle(&ANN, None).unwrap_err().to_string();
    assert!(message.contains("move that one file"), "{message}");

    fs::rename(&state, p.dir.path().join("elsewhere")).unwrap();
    p.data().note_signs(Some(ANN.email.to_string())).unwrap();

    assert_eq!(p.settle(&ANN), Settled::default());
    assert_eq!(p.ids(), ["anns"]);
    assert_eq!(p.store().count_needing_sync(), 1);
}

/// An offline window on data without an owner, when a sync in another window
/// records one.
#[test]
fn an_offline_window_goes_on_when_its_own_account_is_recorded() {
    for (expected, ours) in [("ANN@example.com", true), ("bob@example.com", false)] {
        let p = Profile::new();
        p.add("old");
        let window = p.store();
        window.expect_owner(expected.to_string());
        p.settle(&ANN);

        let task = Task {
            id: "later".to_string(),
            ..Task::default()
        };
        assert_eq!(window.add_entity(task).is_ok(), ours, "{expected}");
        if ours {
            window
                .save_sync_state(&PersistentSyncState::default())
                .unwrap();
            p.store().require_owner("ann-id").unwrap();
            p.settle(&BOB);
            assert!(window.load_workspace().is_err());
        }
    }
}

/// The same account, but its data was replaced: what the window shows isn't
/// what is there now.
#[test]
fn an_offline_window_ends_when_its_data_is_replaced() {
    let p = Profile::new();
    p.add("not-anns");
    p.store().mark_synced::<Task>("not-anns").unwrap();
    let window = p.store();
    window.expect_owner(ANN.email.to_string());

    p.data().settle(&ANN, Some(&HashSet::new())).unwrap();

    p.store().require_owner("ann-id").unwrap();
    assert!(window.load_workspace().is_err());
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
    assert!(p.data().settle(&Account { id: " ", ..ANN }, None).is_err());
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

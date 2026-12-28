use super::*;
use crate::environment::Environment;
use crate::profile::{ProfileConfig, ResolvedProfile};
use serde_json::json;
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};

const ANN: Account<'static> = Account {
    id: "ann-id",
    email: "ann@example.com",
    also: "ann@example.com",
};

fn claim(live: bool) -> Claim {
    Claim {
        path: PathBuf::from("/p/other-accounts/prod/ann@example.com"),
        last_synced: Some("2026-12-01".to_string()),
        unsynced: 2,
        live,
    }
}

/// Data that `ANN` signed in with, with a synced row and a new one.
fn seed(dir: &Path, name: &str) {
    fs::create_dir_all(dir).unwrap();
    let row = |id: String, state: &str| {
        json!({"id": id, "title": "Private words", "order": "0|hz",
            "_sync": {"syncState": state, "locallyModifiedAt": "2026-12-01T00:00:00Z"}})
    };
    let rows = json!([
        row(format!("{name}-old"), "updated"),
        row(format!("{name}-new"), "new")
    ]);
    fs::write(dir.join("tasks.json"), rows.to_string()).unwrap();
    // Said no to before.
    let state = json!({"ownerEmail": ANN.email, "lastUsername": ANN.email,
        "mismatched": [ANN.id]});
    fs::write(dir.join("sync_state.json"), state.to_string()).unwrap();
}

#[test]
fn the_question_says_only_what_is_known_and_what_yes_does() {
    let words = question(&claim(true), "ann@example.com");
    for part in [
        "/p/other-accounts/prod/ann@example.com, with 2 unsynced changes, may not be yours",
        "last synced on 1 December 2026",
        "This account (ann@example.com) was the last to sign in",
        "none of the data's synced items are in the account",
        "may be theirs, and Yes adds it to YOUR account, ann@example.com",
        "[y/N]",
    ] {
        assert!(words.contains(part), "{part}: {words}");
    }
    let unknown = Claim {
        last_synced: None,
        ..claim(true)
    };
    assert!(!question(&unknown, "ann@example.com").contains("last synced"));
}

/// Each question names its folder and shows nothing of what is in it; after a
/// yes, the next one is pointed to, also at a start that wouldn't have asked.
#[test]
fn several_sets_of_data_are_offered_one_by_one() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path().to_path_buf();
    let shelf = root.join("other-accounts/prod");
    let profile = ResolvedProfile {
        config: ProfileConfig::default_profile(),
        data_dir: root.join("data/prod"),
        root_dir: root,
        environment: Environment::Prod,
    };
    seed(&profile.data_dir, "live");
    seed(&shelf.join("one"), "one");
    seed(&shelf.join("two"), "two");
    let data = AccountData::of(&profile);
    let server = HashSet::from(["other".to_string()]);
    let asked = RefCell::new(vec![]);
    let settle = |asking, answer: bool| {
        asked.borrow_mut().clear();
        let confirm = |question: &str| {
            asked.borrow_mut().push(question.to_string());
            answer
        };
        settle_claims(&data, &ANN, Some(&server), asking, || false, confirm).unwrap()
    };

    let (_, told) = settle(Asking::Once, true);
    assert_eq!(asked.borrow().len(), 1, "only the data in use");
    assert!(asked.borrow()[0].contains(&*profile.data_dir.to_string_lossy()));
    assert!(!asked.borrow()[0].contains("Private"));
    assert!(told[0].contains("prod-copies"), "{told:?}");
    assert!(told[0].contains("refused earlier"), "{told:?}");
    let (one, two) = (shelf.join("one"), shelf.join("two"));
    for path in [&one, &two] {
        let there =
            |words: &String| words.contains(&*path.to_string_lossy()) && words.contains(ASK_AGAIN);
        assert_eq!(told.iter().filter(|w| there(w)).count(), 1, "{told:?}");
    }

    let (settled, told) = settle(Asking::Again, false);
    assert_eq!((settled, told.len()), (Settled::default(), 2));
    assert_eq!(asked.borrow().len(), 2);
    for path in [one, two] {
        let named = |q: &String| q.contains(&*path.to_string_lossy());
        assert_eq!(asked.borrow().iter().filter(|q| named(q)).count(), 1);
    }

    let (_, told) = settle(Asking::Again, true);
    assert_eq!((asked.borrow().len(), told.len()), (1, 2));
    assert!(told[0].contains("comes back"), "{told:?}");
}

#[test]
fn data_is_not_moved_for_an_account_that_was_replaced_meanwhile() {
    let dir = tempfile::TempDir::new().unwrap();
    let data = AccountData::in_root(dir.path());
    let state = dir.path().join("data/dev/sync_state.json");
    std::fs::create_dir_all(state.parent().unwrap()).unwrap();
    let bob = Account {
        id: "bob",
        email: "bob@example.com",
        also: "bob@example.com",
    };
    let settle = |replaced: bool| {
        let never = |_: &str| unreachable!("nothing to ask");
        settle_claims(&data, &bob, None, Asking::Never, || replaced, never)
    };
    let refused = settle(true).unwrap_err();
    assert!(refused.to_string().contains("signed this profile in"));
    assert!(!state.exists());
    settle(false).unwrap();
    assert!(state.exists());
}

#[test]
fn what_could_not_be_added_is_called_what_it_was() {
    let claim = Claim {
        path: "data".into(),
        last_synced: None,
        unsynced: 2,
        live: true,
    };
    let said = |loose_headers| {
        let done = Adopted {
            left: 0,
            loose_headers,
            copy: "copy".into(),
        };
        added(&claim, &done, ANN.email)
    };
    assert!(said(0).contains("all of it was changes to synced items."));
    assert!(said(1).contains("changes to synced items, or headers"));
    assert!(said(2).contains("all of it was headers"));
}

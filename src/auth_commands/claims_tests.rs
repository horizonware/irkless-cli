use super::*;
use std::path::PathBuf;

fn claim(live: bool) -> Claim {
    Claim {
        path: PathBuf::from("/p/other-accounts/prod/ann@example.com"),
        email: "ann@example.com".to_string(),
        unsynced: 2,
        live,
    }
}

#[test]
fn the_question_says_whose_how_much_and_why() {
    let question = question(&claim(true), "ann@example.com");
    for part in [
        "last used by ann@example.com, with 2 unsynced changes",
        "none of its synced items are in your account now",
        "[y/N]",
    ] {
        assert!(question.contains(part), "{question}");
    }
}

#[test]
fn data_left_on_the_shelf_says_how_to_be_asked_again() {
    let words = stays(&claim(false));
    assert!(words.contains("/p/other-accounts/prod/ann@example.com"));
    assert!(words.contains(ASK_AGAIN));
    let settled = Settled::default();
    let waiting = not_in_use_yet(&claim(false), 1, &settled).unwrap();
    assert!(waiting.contains("comes back"), "{waiting}");
    assert_eq!(not_in_use_yet(&claim(true), 1, &settled), None);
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

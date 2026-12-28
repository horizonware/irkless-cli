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

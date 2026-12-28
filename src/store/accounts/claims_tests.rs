use super::super::tests::{ANN, BOB, Profile};
use super::super::{Question, Settled};
use super::*;
use crate::models::Task;
use serde_json::json;
use std::fs;

const KINDS: [(&str, &str, bool); 5] = [
    ("synced", "synced", false),
    ("edited", "updated", false),
    ("deleted", "deleted", false),
    ("maybe-sent", "new", true),
    ("made-here", "new", false),
];

/// A cache Ann used last, by both signs, with a row in every state.
fn anns_cache() -> Profile {
    let p = Profile::new();
    *p.username.borrow_mut() = Some(ANN.email.to_string());
    let rows = KINDS.map(|(id, state, may)| {
        json!({"id": id, "title": id, "order": "0|hz",
            "_sync": {"syncState": state, "locallyModifiedAt": "2026-12-01T00:00:00Z",
                "serverMayHave": may}})
    });
    fs::write(p.data().live.join("tasks.json"), json!(rows).to_string()).unwrap();
    p.save_state(&json!({"lastSyncTime": "2026-12-01", "lastEtag": "e", "storeShape": 1}));
    p.data().note_signs(Some(ANN.email.to_string())).unwrap();
    p
}

fn claims(p: &Profile, again: bool) -> Vec<Claim> {
    p.data().claims(&ANN, &elsewhere(), again).unwrap()
}

/// A snapshot with none of the rows.
fn elsewhere() -> HashSet<String> {
    HashSet::from(["restored".to_string()])
}

/// Only what never left this computer can be pushed; of the rest nothing is,
/// whichever pull comes next, and the edits are in the file.
#[test]
fn claimed_data_keeps_only_what_was_never_sent() {
    let p = anns_cache();
    let claim = claims(&p, false).remove(0);
    assert!(claim.live);
    assert_eq!((claim.email.as_str(), claim.unsynced), (ANN.email, 4));

    assert_eq!(AccountData::adopt(&claim, &ANN).unwrap(), 1);
    let settled = p.data().settle(&ANN, Some(&elsewhere())).unwrap();

    assert_eq!(settled, Settled::default());
    let to_push = p.store().get_needing_sync::<Task>().unwrap();
    assert_eq!(to_push.len(), 1);
    assert_eq!(p.ids(), ["made-here"]);
    let state = p.store().load_sync_state().unwrap();
    assert_eq!(state.owner.as_deref(), Some(ANN.id));
    assert_eq!((state.last_sync_time, state.last_etag), (None, None));
    assert_eq!(state.store_shape, 0, "the next pull is a full one");
    let copies = fs::read_to_string(p.data().live.join("set_aside.jsonl")).unwrap();
    assert_eq!(copies.lines().count(), 2);
    assert!(copies.contains("edited") && copies.contains("maybe-sent"));
}

/// Not claimed: it goes to the shelf under the name both signs give, keeps
/// them, and comes back to nobody by itself.
#[test]
fn unclaimed_data_can_be_claimed_later() {
    let p = anns_cache();
    let away = p.data().settle(&ANN, Some(&elsewhere())).unwrap().put_away;
    let away = away.unwrap();
    assert_eq!(away.claimable.as_deref(), Some(ANN.email));
    assert_eq!(away.email, None);
    assert_eq!(p.shelf(), [ANN.email]);

    // Locked, or the snapshot can't be had: the email alone isn't enough.
    assert_eq!(p.settle(&ANN), Settled::default());
    assert!(p.ids().is_empty());
    assert_eq!(claims(&p, false), []);

    p.settle(&BOB);
    p.settle(&ANN);
    let claim = claims(&p, true).remove(0);
    assert!(!claim.live);
    AccountData::adopt(&claim, &ANN).unwrap();
    let settled = p.data().settle(&ANN, Some(&elsewhere())).unwrap();
    assert_eq!(settled.returned, Some(1));
    assert_eq!(p.ids(), ["made-here"]);
    assert_eq!(p.data().question(&ANN).unwrap(), Question::None);
}

/// It waits on the shelf while changes in use are still to be synced.
#[test]
fn claimed_data_waits_for_the_changes_in_use() {
    let p = anns_cache();
    p.data().settle(&ANN, Some(&elsewhere())).unwrap();
    p.add("newer");
    let claim = claims(&p, true).remove(0);
    AccountData::adopt(&claim, &ANN).unwrap();

    assert_eq!(p.settle(&ANN), Settled::default());
    assert_eq!(p.ids(), ["newer"]);
    p.store().mark_synced::<Task>("newer").unwrap();
    assert_eq!(p.settle(&ANN).returned, Some(1));
    assert_eq!(p.ids(), ["made-here"]);
}

/// The rows turn up after all, as they would once a backup is restored.
#[test]
fn a_later_match_brings_it_back_without_a_question() {
    let p = anns_cache();
    p.data().settle(&ANN, Some(&elsewhere())).unwrap();
    let ids = HashSet::from(["edited".to_string()]);
    assert!(p.data().claims(&ANN, &ids, true).unwrap().is_empty());
    let settled = p.data().settle(&ANN, Some(&ids)).unwrap();
    assert_eq!(settled.returned, Some(4));
}

#[test]
fn nobody_is_asked_about_data_one_sign_contradicts() {
    let cases = [
        (Some(BOB.email), Some(ANN.email)),
        (Some(ANN.email), Some(BOB.email)),
        (None, Some(ANN.email)),
        (Some(ANN.email), None),
    ];
    for (session, username) in cases {
        let p = anns_cache();
        p.save_state(&json!({"ownerEmail": session.unwrap_or_default(),
            "lastUsername": username}));
        assert_eq!(claims(&p, true), [], "{session:?} {username:?}");
        let away = p.data().settle(&ANN, Some(&elsewhere())).unwrap().put_away;
        assert_eq!(away.unwrap().claimable, None);
        assert_eq!(claims(&p, true), []);
    }
}

#[test]
fn nobody_is_asked_about_data_without_changes() {
    let p = anns_cache();
    let rows = json!([{"id": "a", "title": "a", "order": "0|hz", "_sync":
        {"syncState": "synced", "locallyModifiedAt": "2026-12-01T00:00:00Z"}}]);
    fs::write(p.data().live.join("tasks.json"), rows.to_string()).unwrap();
    assert_eq!(claims(&p, true), []);
}

/// Changes that can't be copied are not given up for it.
#[test]
fn nothing_is_dropped_without_a_copy() {
    let p = anns_cache();
    fs::create_dir(p.data().live.join("set_aside.jsonl")).unwrap();
    let claim = claims(&p, false).remove(0);
    let error = AccountData::adopt(&claim, &ANN).unwrap_err();
    assert!(error.to_string().contains("can't be copied"), "{error:#}");
    assert_eq!(p.ids().len(), 4, "all but the deleted one");
    assert_eq!(claims(&p, false).len(), 1);
}

/// It can't be moved, but it can be claimed where it is.
#[cfg(unix)]
#[test]
fn data_behind_a_link_can_be_claimed() {
    let p = anns_cache();
    let (live, real) = (p.data().live, p.dir.path().join("real"));
    fs::rename(&live, &real).unwrap();
    std::os::unix::fs::symlink(&real, &live).unwrap();
    let claim = claims(&p, false).remove(0);
    AccountData::adopt(&claim, &ANN).unwrap();
    assert_eq!(p.settle(&ANN), Settled::default());
    assert_eq!(p.ids(), ["made-here"]);
}

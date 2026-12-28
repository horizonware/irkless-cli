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
    assert_eq!(claim.unsynced, 4);
    assert_eq!(claim.last_synced.as_deref(), Some("2026-12-01"));

    assert_eq!(p.data().adopt(&claim, &ANN, &elsewhere()).unwrap().left, 1);
    let settled = p.data().settle(&ANN, Some(&elsewhere())).unwrap();

    assert_eq!(settled, Settled::default());
    let to_push = p.store().get_needing_sync::<Task>().unwrap();
    assert_eq!(to_push.len(), 1);
    assert_eq!(p.ids(), ["made-here"]);
    let state = p.store().load_sync_state().unwrap();
    assert_eq!(state.owner.as_deref(), Some(ANN.id));
    assert_eq!((state.last_sync_time, state.last_etag), (None, None));
    assert_eq!(state.store_shape, 0, "the next pull is a full one");
    assert!(!p.data().live.join("set_aside.jsonl").exists());
}

/// Not claimed: it goes to the shelf under the name both signs give, keeps
/// them, and comes back to nobody by itself.
#[test]
fn unclaimed_data_can_be_claimed_later() {
    let p = anns_cache();
    let away = p.data().settle(&ANN, Some(&elsewhere())).unwrap().put_away;
    let away = away.unwrap();
    assert!(away.claimable);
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
    p.data().adopt(&claim, &ANN, &elsewhere()).unwrap();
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
    p.data().adopt(&claim, &ANN, &elsewhere()).unwrap();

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
        assert!(!away.unwrap().claimable);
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

fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let entries = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path());
    let mut files: Vec<_> = entries
        .map(|path| {
            let name = path.file_name().unwrap().into();
            (name, fs::read(&path).unwrap())
        })
        .collect();
    files.sort();
    files
}

/// The answer can be wrong. Then this is all its owner has left.
#[test]
fn all_of_it_is_copied_first_and_never_offered_again() {
    let p = anns_cache();
    fs::write(p.data().live.join("set_aside.jsonl"), "{}\n{}\n").unwrap();
    fs::write(p.data().live.join("set_aside.seen"), "3").unwrap();
    let before = files(&p.data().live);
    let claim = claims(&p, false).remove(0);
    let copy = p.data().adopt(&claim, &ANN, &elsewhere()).unwrap().copy;

    let copies = p.dir.path().join("other-accounts/prod-copies");
    assert_eq!(copy, copies.join(ANN.email));
    assert_eq!(files(&copy), before);
    // Refused changes may be another's. Nor is the user told about them.
    assert!(!p.data().live.join("set_aside.jsonl").exists());
    assert!(!p.data().live.join("set_aside.seen").exists());
    assert_eq!(p.store().take_set_aside_notice(), None);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&copies), mode(&copy)), (0o700, 0o700));
        assert_eq!(mode(&copy.join("tasks.json")), 0o600);
    }

    p.data().settle(&ANN, Some(&elsewhere())).unwrap();
    assert_eq!(claims(&p, true), []);
    assert_eq!(p.data().question(&ANN).unwrap(), Question::None);
    p.settle(&BOB);
    assert_eq!(p.settle(&ANN).returned, Some(1));
    assert_eq!(p.ids(), ["made-here"]);
    assert_eq!(files(&copy), before);
}

/// Stopped at any point after the copy, the refused changes are in it.
#[test]
fn a_second_try_keeps_the_first_copy() {
    let p = anns_cache();
    let refused = p.data().live.join("set_aside.jsonl");
    fs::write(&refused, "{}\n").unwrap();
    // The rows can't be read, so it stops after the copy.
    let projects = p.data().live.join("projects.json");
    fs::write(&projects, "not json").unwrap();
    let files_before = files(&p.data().live);
    let claim = claims(&p, false).remove(0);
    p.data().adopt(&claim, &ANN, &elsewhere()).unwrap_err();
    let first = p
        .dir
        .path()
        .join("other-accounts/prod-copies")
        .join(ANN.email);
    assert_eq!(fs::read(first.join("set_aside.jsonl")).unwrap(), b"{}\n");
    assert_eq!(files(&first), files_before);

    fs::remove_file(&projects).unwrap();
    let copy = p
        .data()
        .adopt(&claims(&p, false).remove(0), &ANN, &elsewhere())
        .unwrap()
        .copy;
    assert_ne!(copy, first);
    assert_eq!(fs::read(first.join("set_aside.jsonl")).unwrap(), b"{}\n");
}

#[test]
fn a_copy_never_replaces_another() {
    let p = anns_cache();
    let copies = p.dir.path().join("other-accounts/prod-copies");
    fs::create_dir_all(copies.join(ANN.email)).unwrap();
    // One that was cut short.
    let partial = copies.join(format!("{}-2.partial", ANN.email));
    fs::create_dir(&partial).unwrap();
    fs::write(partial.join("half"), "").unwrap();
    let claim = claims(&p, false).remove(0);
    let copy = p.data().adopt(&claim, &ANN, &elsewhere()).unwrap().copy;
    assert_eq!(copy, copies.join(format!("{}-2", ANN.email)));
    assert!(!partial.exists() && !copy.join("half").exists());
}

#[test]
fn without_a_copy_nothing_is_changed() {
    let p = anns_cache();
    let shelves = p.dir.path().join("other-accounts");
    fs::create_dir_all(&shelves).unwrap();
    fs::write(shelves.join("prod-copies"), "in the way").unwrap();
    let before = files(&p.data().live);
    let claim = claims(&p, false).remove(0);
    let error = p.data().adopt(&claim, &ANN, &elsewhere()).unwrap_err();
    assert!(error.to_string().contains("left as it is"), "{error:#}");
    assert_eq!(files(&p.data().live), before);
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
    p.data().adopt(&claim, &ANN, &elsewhere()).unwrap();
    assert_eq!(p.settle(&ANN), Settled::default());
    assert_eq!(p.ids(), ["made-here"]);
}

#[cfg(unix)]
#[test]
fn a_copy_that_fails_leaves_nothing_and_says_where() {
    use std::os::unix::fs::PermissionsExt;
    let p = anns_cache();
    let claim = claims(&p, false).remove(0);
    let copies = p.data().copies();
    fs::create_dir_all(copies.parent().unwrap()).unwrap();
    fs::write(&copies, "").unwrap();
    let e = p.data().adopt(&claim, &ANN, &elsewhere()).unwrap_err();
    assert!(
        format!("{e:#}").contains(&*copies.to_string_lossy()),
        "{e:#}"
    );
    fs::remove_file(&copies).unwrap();

    let tasks = || fs::read_to_string(claim.path.join("tasks.json")).unwrap();
    let before = tasks();
    let locked = claim.path.join("locked.json");
    fs::write(&locked, "").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    p.data().adopt(&claim, &ANN, &elsewhere()).unwrap_err();
    assert_eq!(fs::read_dir(&copies).unwrap().count(), 0);
    assert_eq!(tasks(), before);
}

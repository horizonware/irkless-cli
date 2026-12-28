//! Several irkless processes on one profile. The test binary runs itself:
//! a child does the work named in `ROLE` on the folder in `ROOT`.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::accounts::{Account, AccountData};
use super::*;

const ROLE: &str = "IRKLESS_TEST_ROLE";
const ROOT: &str = "IRKLESS_TEST_ROOT";
const NAME: &str = "IRKLESS_TEST_NAME";
const ROWS: usize = 40;

fn child(role: &str, root: &Path, name: &str) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "store::processes_tests::a_child", "--ignored"])
        .env(ROLE, role)
        .env(ROOT, root)
        .env(NAME, name)
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

fn all_succeed(children: Vec<Child>) {
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
}

/// Wait for a child to say that it got there.
fn wait_for(path: &Path) {
    let start = Instant::now();
    while !path.exists() {
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn open(root: &Path) -> Store {
    Store::new_at(root.join("data/dev")).unwrap()
}

fn row(id: String) -> Task {
    Task {
        title: id.clone(),
        id,
        ..Task::default()
    }
}

#[test]
#[ignore = "run by the other tests, in a process of its own"]
fn a_child() {
    let Ok(role) = std::env::var(ROLE) else {
        return;
    };
    let root = PathBuf::from(std::env::var(ROOT).unwrap());
    let name = std::env::var(NAME).unwrap();
    match role.as_str() {
        "add" => {
            let store = open(&root);
            for n in 0..ROWS {
                assert!(store.add_entity(row(format!("{name}-{n}"))).unwrap());
            }
        }
        "account" => use_as(&root, &name),
        "hold" => {
            let _held = open(&root).hold().unwrap();
            fs::write(root.join("holding"), "").unwrap();
            std::thread::sleep(Duration::from_secs(60));
        }
        other => panic!("{other}"),
    }
}

#[test]
fn processes_that_write_at_once_lose_nothing() {
    let root = tempfile::TempDir::new().unwrap();
    let store = open(root.path());
    let children: Vec<Child> = ["a", "b", "c"]
        .into_iter()
        .map(|name| child("add", root.path(), name))
        .collect();
    for n in 0..ROWS {
        store.add_entity(row(format!("here-{n}"))).unwrap();
    }
    all_succeed(children);
    assert_eq!(store.load::<Task>().unwrap().len(), 4 * ROWS);
}

/// Sign in again and again, as windows of two accounts would, and add rows as
/// long as the data is this account's.
fn use_as(root: &Path, id: &str) {
    let email = format!("{id}@example.com");
    let account = Account {
        id,
        email: &email,
        also: &email,
    };
    let data = AccountData::in_root(root);
    let mut n = 0;
    while n < ROWS {
        data.note_signs(Some(email.clone())).unwrap();
        data.settle(&account, None).unwrap();
        let store = open(root);
        if store.require_owner(id).is_err() {
            continue;
        }
        while n < ROWS {
            match store.add_entity(row(format!("{id}-{n}"))) {
                Ok(added) => assert!(added),
                Err(e) if e.downcast_ref::<OtherOwner>().is_some() => break,
                Err(e) => panic!("{e:#}"),
            }
            n += 1;
        }
    }
}

#[test]
fn two_accounts_at_once_keep_their_rows_and_never_mix_them() {
    let root = tempfile::TempDir::new().unwrap();
    all_succeed(vec![
        child("account", root.path(), "ann"),
        child("account", root.path(), "bob"),
    ]);
    let shelf = fs::read_dir(root.path().join("other-accounts/dev")).unwrap();
    let dirs = shelf.map(|entry| entry.unwrap().path());
    let mut rows = HashMap::new();
    for dir in dirs.chain([root.path().join("data/dev")]) {
        let store = Store::new_at(dir).unwrap();
        let owner = store.guard().owner().unwrap().to_string();
        for task in store.load_workspace().unwrap().tasks {
            assert!(task.id.starts_with(&owner), "{} is in {owner}'s", task.id);
            *rows.entry(owner.clone()).or_insert(0) += 1;
        }
    }
    let all = HashMap::from([("ann".to_string(), ROWS), ("bob".to_string(), ROWS)]);
    assert_eq!(rows, all);
}

#[test]
fn a_process_that_dies_leaves_no_lock_and_one_that_hangs_is_not_waited_for_long() {
    let root = tempfile::TempDir::new().unwrap();
    let store = open(root.path());
    let mut holder = child("hold", root.path(), "");
    wait_for(&root.path().join("holding"));

    let e = store.add_entity(row("a".to_string())).unwrap_err();
    assert!(e.downcast_ref::<crate::file_lock::Busy>().is_some());

    holder.kill().unwrap();
    holder.wait().unwrap();
    assert!(store.add_entity(row("a".to_string())).unwrap());
}

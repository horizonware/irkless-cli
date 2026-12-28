//! One profile, two accounts: each keeps its own data. This drives the real
//! binary against a local server.
#![cfg(unix)]

use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

/// A server with two accounts, `ann` and `bob`: `<name>@example.com`, id
/// `<name>-id`, and one task on the server, `<name>-server`.
struct Server {
    base: String,
    /// `/users/me` answers 503.
    down: Arc<AtomicBool>,
    writes: Arc<Mutex<Vec<String>>>,
}

fn name_in(text: &str) -> &'static str {
    if text.contains("bob") { "bob" } else { "ann" }
}

fn answer(head: &str, body: &str, down: bool) -> (u16, Value) {
    let path = head.split(' ').nth(1).unwrap_or_default();
    if path.ends_with("/auth/cognito/login") {
        let name = name_in(body);
        let token = format!("token-{name}");
        return (
            200,
            json!({"access_token": token, "id_token": token, "refresh_token": token, "expires_in": 3600}),
        );
    }
    let bearer = head
        .lines()
        .find(|l| l.to_ascii_lowercase().starts_with("authorization:"))
        .unwrap_or_default();
    let name = name_in(bearer);
    if path.ends_with("/users/me") {
        if down {
            return (503, json!({}));
        }
        let email = format!("{name}@example.com");
        return (200, json!({"id": format!("{name}-id"), "email": email}));
    }
    if path.ends_with("/sync/full") {
        let task =
            json!({"id": format!("{name}-server"), "title": format!("{name} on the server")});
        return (
            200,
            json!({"tasks": [task], "projects": [], "areas": [], "tags": [], "collections": [],
                   "plans": [], "serverTime": "2026-12-27T00:00:00Z"}),
        );
    }
    (404, json!({}))
}

fn serve(mut socket: TcpStream, down: bool, writes: &Mutex<Vec<String>>) {
    let mut text = Vec::new();
    let mut buf = [0u8; 8192];
    let (head, body) = loop {
        let n = socket.read(&mut buf).unwrap_or(0);
        text.extend_from_slice(&buf[..n]);
        let seen = String::from_utf8_lossy(&text).into_owned();
        if let Some((head, body)) = seen.split_once("\r\n\r\n") {
            let length = head.lines().find_map(|l| {
                let (key, value) = l.split_once(':')?;
                let is_length = key.eq_ignore_ascii_case("content-length");
                is_length.then(|| value.trim().parse::<usize>().unwrap())
            });
            if body.len() >= length.unwrap_or(0) {
                break (head.to_string(), body.to_string());
            }
        }
        if n == 0 {
            return;
        }
    };
    if head.starts_with("PUT") || head.starts_with("DELETE") {
        writes.lock().unwrap().push(head.clone());
    }
    let (status, reply) = answer(&head, &body, down);
    let reply = reply.to_string();
    let _ = write!(
        socket,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{reply}",
        reply.len()
    );
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/api", listener.local_addr().unwrap());
        let down = Arc::new(AtomicBool::new(false));
        let writes = Arc::new(Mutex::new(Vec::new()));
        let (is_down, seen) = (down.clone(), writes.clone());
        std::thread::spawn(move || {
            for socket in listener.incoming().flatten() {
                serve(socket, is_down.load(Ordering::Relaxed), &seen);
            }
        });
        Self { base, down, writes }
    }
}

/// A computer with one profile.
struct Computer {
    home: tempfile::TempDir,
    server: Server,
}

struct Ran {
    ok: bool,
    printed: String,
    said: String,
}

impl Computer {
    fn new() -> Self {
        let this = Self {
            home: tempfile::TempDir::new().unwrap(),
            server: Server::start(),
        };
        // Creates the profile.
        this.run(&["tasks"]);
        this
    }

    fn run(&self, args: &[&str]) -> Ran {
        let mut child = Command::new(env!("CARGO_BIN_EXE_irkless"))
            .arg("--dev")
            .args(args)
            .env("HOME", self.home.path())
            .env("IRKLESS_DEV_API_URL", &self.server.base)
            .env("NO_PROXY", "*")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // A command that doesn't read it may be gone already.
        let _ = child.stdin.take().unwrap().write_all(b"secret");
        let output = child.wait_with_output().unwrap();
        Ran {
            ok: output.status.success(),
            printed: String::from_utf8_lossy(&output.stdout).into_owned(),
            said: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    fn profile(&self) -> PathBuf {
        self.home.path().join(".irkless/profiles/default")
    }

    fn data(&self) -> PathBuf {
        self.profile().join("data/dev")
    }

    fn edit(path: &Path, change: impl FnOnce(&mut Value)) {
        let mut json: Value = std::fs::read_to_string(path)
            .map(|text| serde_json::from_str(&text).unwrap())
            .unwrap_or(json!({}));
        change(&mut json);
        std::fs::write(path, json.to_string()).unwrap();
    }

    fn username(&self) -> Value {
        let text = std::fs::read_to_string(self.profile().join("profile.json")).unwrap();
        serde_json::from_str::<Value>(&text).unwrap()["username"].clone()
    }

    /// `irkless login`, typing in this account's email. The prompt needs a
    /// terminal, so the saved username stands in for it when `typed` is off.
    fn login(&self, name: &str) -> Ran {
        let email = format!("{name}@example.com");
        Self::edit(&self.profile().join("profile.json"), |p| {
            p["username"] = json!(email);
        });
        self.run(&["--credential-stdin", "login"])
    }

    /// A stored sign-in, as `irkless login` of an older version left it.
    fn signed_in_before(&self, name: &str, username: Option<&str>) {
        let token = format!("token-{name}");
        let session = json!({"email": format!("{name}@example.com"), "access_token": token,
            "id_token": token, "refresh_token": token, "expires_at": 9_999_999_999_i64});
        std::fs::write(self.profile().join("auth.dev.json"), session.to_string()).unwrap();
        Self::edit(&self.profile().join("profile.json"), |p| {
            p["username"] = json!(username);
        });
    }

    /// The titles `irkless tasks` lists.
    fn titles(&self, args: &[&str]) -> Vec<String> {
        let ran = self.run(&[&["tasks", "--format", "json"], args].concat());
        assert!(ran.ok, "{}", ran.said);
        let rows: Value = serde_json::from_str(&ran.printed).unwrap();
        let rows = rows.as_array().or_else(|| rows["tasks"].as_array());
        let mut titles: Vec<String> = rows
            .unwrap()
            .iter()
            .map(|t| t["title"].as_str().unwrap().to_string())
            .collect();
        titles.sort();
        titles
    }

    /// Add a task that hasn't been synced yet.
    fn add_unsynced(&self, id: &str) {
        let path = self.data().join("tasks.json");
        let text = std::fs::read_to_string(&path).unwrap_or_else(|_| "[]".to_string());
        let mut rows: Value = serde_json::from_str(&text).unwrap();
        rows.as_array_mut().unwrap().push(json!({
            "id": id, "title": format!("{id} unsynced"),
            "_sync": {"syncState": "new", "lastSyncedAt": null,
                      "locallyModifiedAt": "2026-12-27T00:00:00Z"}
        }));
        std::fs::write(&path, rows.to_string()).unwrap();
    }
}

fn all_text(dir: &Path) -> String {
    let mut text = String::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        text += &if entry.path().is_dir() {
            all_text(&entry.path())
        } else {
            std::fs::read_to_string(entry.path()).unwrap_or_default()
        };
    }
    text
}

fn assert_private(dir: &Path) {
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(dir), 0o700, "{}", dir.display());
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        if entry.path().is_dir() {
            assert_private(&entry.path());
        } else {
            assert_eq!(mode(&entry.path()), 0o600, "{}", entry.path().display());
        }
    }
}

#[test]
fn another_accounts_unsynced_task_is_neither_shown_nor_lost() {
    let pc = Computer::new();
    pc.login("ann");
    assert_eq!(pc.titles(&["--sync"]), ["ann on the server"]);
    pc.add_unsynced("ann-new");
    std::fs::write(pc.data().join("set_aside.jsonl"), "{\"ann\":1}\n").unwrap();

    let login = pc.login("bob");
    assert!(login.ok, "{}", login.said);
    for part in ["ann@example.com", "1 unsynced change", "other-accounts"] {
        assert!(login.printed.contains(part), "{part}: {}", login.printed);
    }
    assert!(!all_text(&pc.data()).contains("ann"));
    assert_private(&pc.profile().join("other-accounts"));
    assert_eq!(pc.titles(&[]), [""; 0]);
    assert_eq!(pc.titles(&["--sync"]), ["bob on the server"]);
    assert!(
        !pc.run(&["tasks", "--sync"]).said.contains("ann"),
        "told once"
    );
    pc.add_unsynced("bob-new");

    let back = pc.login("ann");
    assert!(back.printed.contains("is back"), "{}", back.printed);
    assert_eq!(pc.titles(&[]), ["ann on the server", "ann-new unsynced"]);
    assert_eq!(
        pc.titles(&["--sync"]),
        ["ann on the server", "ann-new unsynced"]
    );
    assert!(pc.data().join("set_aside.jsonl").exists());
    assert!(!all_text(&pc.data()).contains("bob"));

    pc.login("bob");
    assert_eq!(pc.titles(&[]), ["bob on the server", "bob-new unsynced"]);
    assert_eq!(*pc.server.writes.lock().unwrap(), [""; 0]);
}

#[test]
fn signing_in_to_the_same_account_again_changes_nothing() {
    let pc = Computer::new();
    pc.login("ann");
    pc.titles(&["--sync"]);
    pc.add_unsynced("ann-new");
    pc.run(&["logout"]);

    let login = pc.login("ann");

    assert!(!login.printed.contains("other-accounts"));
    assert!(!pc.profile().join("other-accounts").exists());
    assert_eq!(pc.titles(&[]), ["ann on the server", "ann-new unsynced"]);
}

/// The rows of an old cache that were synced: the account's, someone else's,
/// or there are none.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Synced {
    Anns,
    Others,
    Nothing,
}

impl Computer {
    /// A cache from an older version, which doesn't say whose it is.
    fn old_cache(&self, synced: Synced, unsynced: bool) {
        let id = match synced {
            Synced::Anns => Some("ann-server"),
            Synced::Others => Some("bob-server"),
            Synced::Nothing => None,
        };
        let row = |id: &str| {
            json!({"id": id, "title": "cached",
                   "_sync": {"syncState": "synced", "lastSyncedAt": "2026-12-01T00:00:00Z",
                             "locallyModifiedAt": "2026-12-01T00:00:00Z"}})
        };
        let rows: Vec<Value> = id.into_iter().map(row).collect();
        std::fs::write(self.data().join("tasks.json"), json!(rows).to_string()).unwrap();
        std::fs::write(
            self.data().join("sync_state.json"),
            r#"{"lastSyncTime":"2026-12-01T00:00:00Z"}"#,
        )
        .unwrap();
        if unsynced {
            self.add_unsynced("old");
        }
    }

    /// Ann's data is in use, and the old cache with it or set aside whole.
    fn assert_matched(&self, ours: bool, unsynced: bool, case: &str) {
        let shelf = self.profile().join("other-accounts");
        assert_eq!(!shelf.exists(), ours, "{case}");
        let titles = self.titles(&["--sync"]);
        assert!(titles.contains(&"ann on the server".to_string()), "{case}");
        let shown = titles.contains(&"old unsynced".to_string());
        assert_eq!(shown, ours && unsynced, "{case}");
        if !ours {
            let kept = all_text(&shelf);
            assert_eq!(kept.contains("old unsynced"), unsynced, "{case}");
        }
        assert_eq!(*self.server.writes.lock().unwrap(), [""; 0], "{case}");
    }
}

/// The table in `store::whose`, for a start that finds a stored sign-in: that
/// is the email, and the username never matters.
#[test]
fn a_sync_matches_an_old_cache_to_the_account() {
    for synced in [Synced::Anns, Synced::Others, Synced::Nothing] {
        for username in [Some("ann@example.com"), Some("dev@example.com"), None] {
            for unsynced in [true, false] {
                if synced == Synced::Nothing && !unsynced {
                    continue;
                }
                let case = format!("{synced:?} {username:?} {unsynced}");
                let pc = Computer::new();
                pc.old_cache(synced, unsynced);
                pc.signed_in_before("ann", username);

                let shown = pc.run(&["tasks"]);
                assert!(shown.ok, "{case}: {}", shown.said);
                let ran = pc.run(&["tasks", "--sync"]);

                assert!(ran.ok, "{case}: {}", ran.said);
                let ours = synced != Synced::Others;
                assert_eq!(ran.said.contains("set aside"), !ours, "{case}");
                pc.assert_matched(ours, unsynced, &case);
            }
        }
    }
}

/// The same for `irkless login`: the email is that of the sign-in before.
#[test]
fn a_login_matches_an_old_cache_to_the_account() {
    for synced in [Synced::Anns, Synced::Others, Synced::Nothing] {
        for before in [Some("ann"), Some("bob"), None] {
            for unsynced in [true, false] {
                if synced == Synced::Nothing && !unsynced {
                    continue;
                }
                let case = format!("{synced:?} {before:?} {unsynced}");
                let pc = Computer::new();
                pc.old_cache(synced, unsynced);
                if let Some(name) = before {
                    pc.signed_in_before(name, None);
                }

                let login = pc.login("ann");

                assert!(login.ok, "{case}: {}", login.said);
                let ours = match synced {
                    Synced::Anns => true,
                    Synced::Others => false,
                    // Nobody was signed in: the username is all there is.
                    Synced::Nothing => before != Some("bob"),
                };
                pc.assert_matched(ours, unsynced, &case);
            }
        }
    }
}

/// Work from before there was an account belongs to the first one.
#[test]
fn rows_that_never_had_an_account_go_to_the_first_one() {
    let pc = Computer::new();
    pc.add_unsynced("old");
    pc.signed_in_before("ann", None);
    assert_eq!(
        pc.titles(&["--sync"]),
        ["ann on the server", "old unsynced"]
    );
}

/// Until the server has said which account this is, nothing is moved or
/// merged, and data that may be another account's isn't shown either.
#[test]
fn without_the_accounts_id_nothing_moves_and_nothing_is_merged() {
    let pc = Computer::new();
    pc.old_cache(Synced::Anns, true);
    pc.signed_in_before("ann", Some("dev@example.com"));
    pc.server.down.store(true, Ordering::Relaxed);

    assert!(!pc.run(&["tasks", "--sync"]).ok);
    assert_eq!(
        pc.titles(&[]),
        ["cached", "old unsynced"],
        "local work goes on"
    );

    let login = pc.login("bob");
    assert!(login.ok, "{}", login.said);
    assert!(!pc.run(&["tasks", "--sync"]).ok);
    let cached = pc.run(&["tasks"]);
    assert!(!cached.ok && !cached.printed.contains("old"));
    assert!(cached.said.contains("ann@example.com"), "{}", cached.said);
    assert!(!pc.profile().join("other-accounts").exists());

    pc.server.down.store(false, Ordering::Relaxed);
    assert_eq!(pc.titles(&["--sync"]), ["bob on the server"]);
    pc.login("ann");
    assert_eq!(
        pc.titles(&["--sync"]),
        ["ann on the server", "old unsynced"]
    );
}

/// A state file that can't be read is not "no owner".
#[test]
fn an_unreadable_sync_state_stops_the_sync_and_is_kept() {
    let pc = Computer::new();
    pc.login("ann");
    pc.titles(&["--sync"]);
    let state = pc.data().join("sync_state.json");
    std::fs::write(&state, "{not json").unwrap();
    pc.signed_in_before("bob", Some("bob@example.com"));

    let ran = pc.run(&["tasks", "--sync"]);

    assert!(!ran.ok);
    assert!(ran.said.contains("sync_state.json"), "{}", ran.said);
    assert_eq!(std::fs::read_to_string(&state).unwrap(), "{not json");
    assert!(all_text(&pc.data()).contains("ann on the server"));
    assert_eq!(pc.username(), "bob@example.com");
}

/// A sign-in replaces the signs, so there is none until they are noted.
#[test]
fn a_login_is_refused_while_whose_the_data_is_cant_be_noted() {
    let pc = Computer::new();
    pc.signed_in_before("ann", Some("ann@example.com"));
    pc.add_unsynced("ann-new");
    let state = pc.data().join("sync_state.json");
    std::fs::write(&state, "{damaged").unwrap();
    let session = pc.profile().join("auth.dev.json");
    let before = std::fs::read_to_string(&session).unwrap();

    let login = pc.login("bob");

    assert!(!login.ok);
    assert!(login.said.contains("Not signed in"), "{}", login.said);
    assert!(login.said.contains("sync_state.json"), "{}", login.said);
    assert_eq!(std::fs::read_to_string(&session).unwrap(), before);

    // What the message says to do.
    std::fs::rename(&state, pc.data().join("sync_state.damaged")).unwrap();
    pc.signed_in_before("ann", Some("ann@example.com"));
    assert!(pc.login("bob").ok);
    assert!(!all_text(&pc.data()).contains("ann-new"));
    let shelf = pc.profile().join("other-accounts/dev/ann@example.com");
    assert!(all_text(&shelf).contains("ann-new"));
}

/// Both signs say it is Ann's, and no row of it is in her account.
#[test]
fn data_that_only_the_user_can_place_is_set_aside_with_a_way_back() {
    let pc = Computer::new();
    pc.signed_in_before("ann", Some("ann@example.com"));
    pc.old_cache(Synced::Others, true);

    let sync = pc.run(&["tasks", "--sync"]);

    assert!(sync.ok, "{}", sync.said);
    for part in [
        "held data, with 1 unsynced change, that may not be yours",
        "none of its synced items are in your account",
        "other-accounts/dev/ann@example.com",
        "`irkless login` asks",
    ] {
        assert!(sync.said.contains(part), "{part}: {}", sync.said);
    }
    assert_eq!(pc.titles(&["--sync"]), ["ann on the server"]);
    // Nobody is there to answer.
    assert!(pc.login("ann").ok);
    assert_eq!(pc.titles(&[]), ["ann on the server"]);
}

/// A program at a terminal of its own, which `script` makes.
struct Terminal {
    child: std::process::Child,
    screen: mpsc::Receiver<Vec<u8>>,
    seen: String,
}

impl Terminal {
    fn login(pc: &Computer) -> Self {
        let irkless = env!("CARGO_BIN_EXE_irkless");
        let mut script = Command::new("script");
        if cfg!(target_os = "linux") {
            let command = format!("'{irkless}' --dev login");
            script.args(["-q", "-c", &command, "/dev/null"]);
        } else {
            script.args(["-q", "/dev/null", irkless, "--dev", "login"]);
        }
        let mut child = script
            .env("HOME", pc.home.path())
            .env("IRKLESS_DEV_API_URL", &pc.server.base)
            .env("NO_PROXY", "*")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut out = child.stdout.take().unwrap();
        let (tx, screen) = mpsc::channel();
        std::thread::spawn(move || {
            let mut bytes = [0; 4096];
            while let Ok(n @ 1..) = out.read(&mut bytes) {
                let _ = tx.send(bytes[..n].to_vec());
            }
        });
        Self {
            child,
            screen,
            seen: String::new(),
        }
    }

    fn wait_for(&mut self, words: &str) {
        while !self.seen.contains(words) {
            let Ok(bytes) = self.screen.recv_timeout(Duration::from_secs(30)) else {
                panic!("no {words:?} in: {}", self.seen);
            };
            self.seen.push_str(&String::from_utf8_lossy(&bytes));
        }
    }

    fn type_in(&mut self, keys: &str) {
        let stdin = self.child.stdin.as_mut().unwrap();
        stdin.write_all(keys.as_bytes()).unwrap();
        stdin.flush().unwrap();
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Neither a whole line nor the start of one.
#[test]
fn what_was_typed_before_the_question_is_no_answer() {
    for (early, answer, reply, used) in [
        ("y\n", "n\n", "asks whether to use it", false),
        ("no, ", "y\n", "A copy of all the data as it was", true),
    ] {
        let pc = Computer::new();
        pc.signed_in_before("ann", Some("ann@example.com"));
        pc.old_cache(Synced::Others, true);

        let mut terminal = Terminal::login(&pc);
        terminal.wait_for("Email");
        terminal.type_in("\n");
        terminal.wait_for("Password: ");
        terminal.type_in(&format!("secret\n{early}"));
        terminal.wait_for("Use this data? [y/N]");
        terminal.type_in(answer);
        terminal.wait_for(reply);

        let copies = pc.profile().join("other-accounts/dev-copies");
        assert_eq!(copies.exists(), used, "{early:?}: {}", terminal.seen);
    }
}

#[test]
fn a_linked_data_folder_names_a_way_that_works() {
    let pc = Computer::new();
    pc.login("ann");
    pc.titles(&["--sync"]);
    let real = pc.home.path().join("real");
    std::fs::rename(pc.data(), &real).unwrap();
    std::os::unix::fs::symlink(&real, pc.data()).unwrap();
    pc.login("bob");

    let tasks = pc.run(&["tasks"]);

    assert!(!tasks.ok);
    for part in ["is a link", "--new-profile", "belongs to ann@example.com"] {
        assert!(tasks.said.contains(part), "{part}: {}", tasks.said);
    }
    pc.run(&["--new-profile", "work", "tasks"]);
    pc.login("ann");
    assert_eq!(pc.titles(&[]), ["ann on the server"]);
}

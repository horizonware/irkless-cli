//! Commands other than starting the TUI never ask for a password: scripts
//! run them. This drives the real binary against a local server.
#![cfg(unix)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[test]
fn a_refused_session_makes_a_sync_command_fail_without_signing_in() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (seen, requests) = mpsc::channel();
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let mut socket = socket.unwrap();
            let mut buf = [0u8; 8192];
            let n = socket.read(&mut buf).unwrap_or(0);
            let text = String::from_utf8_lossy(&buf[..n]);
            let line = text.lines().next().unwrap_or_default().to_string();
            let _ = seen.send(line);
            let _ = socket.write_all(
                b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
            );
        }
    });

    let home = tempfile::TempDir::new().unwrap();
    let run = |args: &[&str]| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_irkless"))
            .args(["--dev", "--credential-stdin"])
            .args(args)
            .env("HOME", home.path())
            .env("IRKLESS_DEV_API_URL", format!("http://{addr}/api"))
            .env("NO_PROXY", "*")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // Left open and unread: a command that waits for it never ends.
        let stdin = child.stdin.take();
        let deadline = Instant::now() + Duration::from_secs(60);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() > deadline {
                child.kill().unwrap();
                panic!("the command waits for input");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(stdin);
        child.wait_with_output().unwrap()
    };

    // Creates the profile.
    run(&["tasks"]);
    let auth = home.path().join(".irkless/profiles/default/auth.dev.json");
    let session = r#"{"email":"me@example.com","access_token":"a","id_token":"i","refresh_token":"revoked","expires_at":0}"#;
    std::fs::write(&auth, session).unwrap();

    let output = run(&["tasks", "--sync"]);

    let printed = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(printed.contains("irkless login"), "{printed}");
    let requests: Vec<String> = requests.try_iter().collect();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert!(
        requests[0].contains("/auth/cognito/refresh"),
        "{requests:?}"
    );
    assert_eq!(std::fs::read_to_string(&auth).unwrap(), session);
}

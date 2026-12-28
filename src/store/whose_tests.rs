//! Every combination of evidence, against the table in the module docs.

use super::*;
use serde_json::json;

const ANN: Account<'static> = Account {
    id: "ann-id",
    email: "Ann@example.com",
    also: "ann@work.example",
};

/// What a line of the table finds.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Sign {
    Hers,
    Others,
    Missing,
}
use Sign::{Hers, Missing, Others};
const SIGNS: [Sign; 3] = [Hers, Others, Missing];

impl Sign {
    fn pick(self, hers: &str, others: &str) -> Option<String> {
        match self {
            Hers => Some(hers.to_string()),
            Others => Some(others.to_string()),
            Missing => None,
        }
    }

    /// The first line with something to say decides.
    fn or(self, next: Self) -> Self {
        if self == Missing { next } else { self }
    }
}

fn row(id: &str, state: &str) -> serde_json::Value {
    if state == "may-have" {
        return json!({"id": id, "_sync": {"syncState": "new", "serverMayHave": true}});
    }
    json!({"id": id, "_sync": {"syncState": state}})
}

struct Case {
    owner: Sign,
    /// The ids of rows the server has or had, and how one of them stands.
    sent: Sign,
    how: &'static str,
    email: Sign,
    username: Sign,
    unsynced: bool,
    synced_before: bool,
    /// A snapshot of hers had none of the rows, some time ago.
    mismatched: bool,
}

const SENT: [&str; 4] = ["synced", "updated", "deleted", "may-have"];

fn sent_rows() -> Vec<(Sign, &'static str)> {
    let found = [Hers, Others].into_iter();
    let mut rows: Vec<_> = found.flat_map(|s| SENT.map(|how| (s, how))).collect();
    rows.push((Missing, ""));
    rows
}

fn all_cases() -> Vec<Case> {
    let mut cases = vec![];
    for owner in SIGNS {
        for (sent, how) in sent_rows() {
            for email in SIGNS {
                for username in SIGNS {
                    for flags in 0..8 {
                        cases.push(Case {
                            owner,
                            sent,
                            how,
                            email,
                            username,
                            unsynced: flags & 1 == 1,
                            synced_before: flags & 2 == 2,
                            mismatched: flags & 4 == 4,
                        });
                    }
                }
            }
        }
    }
    cases
}

impl Case {
    fn state(&self) -> PersistentSyncState {
        PersistentSyncState {
            owner: self.owner.pick("ann-id", "bob-id"),
            owner_email: self.email.pick("ANN@example.com", "bob@example.com"),
            last_username: self.username.pick("ann@work.example", "bob@example.com"),
            mismatched: if self.mismatched {
                vec!["bob-id".to_string(), "ann-id".to_string()]
            } else {
                vec!["bob-id".to_string()]
            },
            last_sync_time: self.synced_before.then(|| "2026-12-01".to_string()),
            ..PersistentSyncState::default()
        }
    }

    fn rows(&self) -> Rows {
        let mut rows = Rows::default();
        if let Some(id) = self.sent.pick("anns", "bobs") {
            rows.add(&row(&id, self.how));
            // One of many in common is enough.
            rows.add(&row("gone", self.how));
        }
        if self.unsynced {
            rows.add(&row("made-here", "new"));
        }
        rows
    }
}

#[test]
fn the_first_line_that_applies_decides() {
    let server = HashSet::from(["anns".to_string(), "made-here".to_string()]);
    for case in all_cases() {
        // A row that was sent means it was synced, whatever the state says.
        let ever = case.sent != Missing || case.synced_before;
        let last = if ever { Others } else { Hers };
        let decided = case
            .owner
            .or(case.sent)
            .or(if case.mismatched { Others } else { Missing })
            .or(case.email)
            .or(case.username)
            .or(last);
        let expected = if decided == Hers {
            Verdict::Theirs
        } else {
            Verdict::Others
        };

        let (state, rows) = (case.state(), case.rows());
        let verdict = judge(&state, &rows, &ANN, Some(&server));

        assert_eq!(verdict, expected, "{state:?} {rows:?}");

        // Without the snapshot only line 2 is missing, and no username
        // stands in for it.
        let without = judge(&state, &rows, &ANN, None);
        if case.owner == Missing && case.sent != Missing {
            let by_email = if case.mismatched {
                Some(false)
            } else {
                (case.email != Missing).then_some(case.email == Hers)
            };
            assert_eq!(without, Verdict::Ask(by_email));
        } else {
            assert_eq!(without, expected);
        }
    }
}

/// A row that was never sent has an id only this computer knows.
#[test]
fn rows_never_sent_are_not_compared() {
    let mut rows = Rows::default();
    rows.add(&row("x", "new"));
    for (email, expected) in [
        ("bob@example.com", Verdict::Others),
        ("ann@example.com", Verdict::Theirs),
    ] {
        let signs = PersistentSyncState {
            owner_email: Some(email.to_string()),
            ..PersistentSyncState::default()
        };
        for server in [HashSet::new(), HashSet::from(["x".to_string()])] {
            assert_eq!(judge(&signs, &rows, &ANN, Some(&server)), expected);
            assert_eq!(judge(&signs, &rows, &ANN, None), expected);
        }
    }
}

#[test]
fn only_rows_made_here_and_never_sent_count_as_never_synced() {
    let none = PersistentSyncState::default();
    let tmp = tempfile::TempDir::new().unwrap();
    let tasks = tmp.path().join("tasks.json");
    let judged = |text: &str| {
        std::fs::write(&tasks, text).unwrap();
        judge(&none, &Rows::of(tmp.path()), &ANN, None)
    };
    let new = json!([row("a", "new")]).to_string();
    let edited = json!([row("a", "new"), row("b", "updated")]).to_string();
    let restored = json!([{"id": "a", "_sync": {"syncState": "new", "serverMayHave": true}}]);
    assert_eq!(judged(&new), Verdict::Theirs);
    assert_eq!(judged(&edited), Verdict::Ask(None));
    assert_eq!(judged(&restored.to_string()), Verdict::Ask(None));
    assert_eq!(judged("{damaged"), Verdict::Others);
    judged(&new);
    std::fs::write(tmp.path().join("set_aside.jsonl"), "{}").unwrap();
    assert_eq!(
        judge(&none, &Rows::of(tmp.path()), &ANN, None),
        Verdict::Others
    );
}

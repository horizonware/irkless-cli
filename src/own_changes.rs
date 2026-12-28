//! What this process changed in something it has a copy of, applied to what is
//! stored now: another process may have changed the rest of it since.
//!
//! Compared by top-level field of its JSON form. A list or an object counts as
//! one field, so of two processes that change the same one the later wins.

use anyhow::Result;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// `stored` with the fields in which `mine` differs from `before`, the copy
/// it was made from, and the fields in `always`.
pub(crate) fn apply<T: Serialize + DeserializeOwned>(
    before: &T,
    mine: &T,
    stored: &T,
    always: &[&str],
) -> Result<T> {
    let (before, mine) = (serde_json::to_value(before)?, serde_json::to_value(mine)?);
    let mut merged = serde_json::to_value(stored)?;
    if let (Value::Object(before), Value::Object(mine), Value::Object(merged)) =
        (&before, &mine, &mut merged)
    {
        // A field left out of the JSON form is one without a value.
        let keys = before.keys().chain(mine.keys());
        for key in keys {
            let (old, new) = (before.get(key), mine.get(key));
            if old == new && !always.contains(&key.as_str()) {
                continue;
            }
            match new {
                Some(value) => merged.insert(key.clone(), value.clone()),
                None => merged.remove(key),
            };
        }
        for key in always.iter().filter(|key| !mine.contains_key(**key)) {
            merged.remove(*key);
        }
    }
    Ok(serde_json::from_value(merged)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Task;

    fn task(title: &str, notes: Option<&str>, order: Option<&str>) -> Task {
        Task {
            id: "t".into(),
            title: title.into(),
            notes: notes.map(Into::into),
            order: order.map(Into::into),
            ..Task::default()
        }
    }

    #[test]
    fn only_own_changes_are_applied() {
        let before = task("a", Some("n"), Some("0|h"));
        let mine = task("b", None, Some("0|h"));
        let mut stored = task("a", Some("n"), Some("0|k"));
        stored.is_flagged = true;
        let merged = apply(&before, &mine, &stored, &[]).unwrap();
        assert_eq!(merged.title, "b");
        assert_eq!(merged.notes, None, "taken away here");
        assert_eq!(merged.order.as_deref(), Some("0|k"), "changed there");
        assert!(merged.is_flagged, "changed there");
    }

    #[test]
    fn some_fields_are_taken_even_if_they_look_unchanged() {
        let mine = task("a", None, Some("0|m"));
        let stored = task("z", None, Some("0|k"));
        let merged = apply(&mine, &mine, &stored, &["order", "parentId"]).unwrap();
        assert_eq!(merged.order.as_deref(), Some("0|m"));
        assert_eq!(merged.title, "z");
    }
}

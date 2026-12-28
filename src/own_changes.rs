//! What this process changed in something it has a copy of, applied to what is
//! stored now: another process may have changed the rest of it since.
//!
//! Compared by top-level field of its JSON form. Of two processes that change
//! the same one the later wins, except that a list of ids, or of things that
//! have one, gets what each of them put in and took out.

use anyhow::Result;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::core::commands::same_changes;

/// Fields that only make sense together: when one of them was changed, all
/// are taken. Else a task could end up in two lists, one from each process.
const TOGETHER: [&[&str]; 3] = [
    &[
        "isInInbox",
        "isInToday",
        "isAnytime",
        "isInSomedayMaybe",
        "isWaitingFor",
        "isDelegated",
    ],
    &["projectId", "projectName", "areaId", "areaName"],
    &["isCompleted", "completedAt"],
];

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
        let changed = |key: &str| before.get(key) != mine.get(key);
        let keys = before.keys().chain(mine.keys()).map(String::as_str);
        let mut take: Vec<&str> = keys.filter(|key| changed(key)).collect();
        let mut take_group = |group: &[&'static str]| {
            let is_changed = group.iter().any(|key| changed(key));
            if is_changed {
                take.extend(group);
            }
            is_changed
        };
        let [status, place, completion] = TOGETHER;
        take_group(completion);
        let is_moved = [take_group(status), take_group(place)].contains(&true);
        for key in take.into_iter().chain(always.iter().copied()) {
            let lists = (before.get(key), mine.get(key), merged.get(key));
            if let (Some(old), Some(new), Some(stored)) = lists
                && let Some(list) = merge_lists(old, new, stored)
            {
                merged.insert(key.to_string(), list);
                continue;
            }
            match mine.get(key) {
                Some(value) => merged.insert(key.to_string(), value.clone()),
                None => merged.remove(key),
            };
        }
        // The Inbox holds only what has no place yet.
        let is_placed = ["projectId", "areaId"]
            .iter()
            .any(|key| merged.get(*key).is_some_and(|id| !id.is_null()));
        if is_moved && is_placed && merged.get("isInInbox") == Some(&Value::Bool(true)) {
            for key in status.iter().chain(place) {
                match mine.get(*key) {
                    Some(value) => merged.insert((*key).to_string(), value.clone()),
                    None => merged.remove(*key),
                };
            }
        }
    }
    Ok(serde_json::from_value(merged)?)
}

/// `None`: not lists of ids, or only the order was changed.
fn merge_lists(before: &Value, mine: &Value, stored: &Value) -> Option<Value> {
    fn id(item: &Value) -> Option<&str> {
        item.as_str().or_else(|| item.get("id")?.as_str())
    }
    let (before, mine, stored) = (before.as_array()?, mine.as_array()?, stored.as_array()?);
    let mut all = before.iter().chain(mine).chain(stored);
    if !all.all(|item| id(item).is_some()) {
        return None;
    }
    let key = |item: &Value| id(item).map(str::to_string);
    // If only the order changed there is no such change, and the list is
    // written as it is here, without the ids added elsewhere. Nothing reorders
    // these lists yet: what does so first must keep those ids.
    same_changes(before, mine, stored, key).map(Value::Array)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Plan, Task};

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
    fn a_list_of_ids_takes_what_both_added() {
        let plan = |ids: &[&str]| Plan {
            task_ids: ids.iter().map(ToString::to_string).collect(),
            ..Plan::default()
        };
        let merged = |mine, stored| {
            let merged = apply(&plan(&["a", "b"]), &plan(mine), &plan(stored), &[]);
            merged.unwrap().task_ids
        };
        assert_eq!(merged(&["a", "b", "c"], &["b", "d"]), ["b", "d", "c"]);
        // The "d" added there is lost; see where the lists are merged.
        assert_eq!(merged(&["b", "a"], &["a", "b", "d"]), ["b", "a"], "moved");
    }

    #[test]
    fn a_task_never_lands_in_two_lists() {
        let before = Task {
            is_in_inbox: true,
            ..task("a", None, None)
        };
        let today = Task {
            is_in_inbox: false,
            is_in_today: true,
            ..before.clone()
        };
        let someday = Task {
            is_in_inbox: false,
            is_in_someday_maybe: true,
            ..before.clone()
        };
        let merged = apply(&before, &someday, &today, &[]).unwrap();
        assert!(merged.is_in_someday_maybe && !merged.is_in_today);
    }

    #[test]
    fn a_task_is_in_the_inbox_or_in_a_project() {
        let today = Task {
            is_in_today: true,
            ..task("a", None, None)
        };
        let placed = Task {
            project_id: Some("p".into()),
            ..today.clone()
        };
        let inbox = Task {
            is_in_today: false,
            is_in_inbox: true,
            ..today.clone()
        };
        let merged = apply(&today, &inbox, &placed, &[]).unwrap();
        assert!(merged.is_in_inbox && merged.project_id.is_none());
        let merged = apply(&today, &placed, &inbox, &[]).unwrap();
        assert!(!merged.is_in_inbox && merged.is_in_today);
        assert_eq!(merged.project_id.as_deref(), Some("p"));

        // Nothing contradicts here: both stay.
        let anytime = Task {
            is_in_today: false,
            is_anytime: true,
            ..placed
        };
        let merged = apply(&inbox, &today, &anytime, &[]).unwrap();
        assert!(merged.is_in_today && !merged.is_anytime && !merged.is_in_inbox);
        assert_eq!(merged.project_id.as_deref(), Some("p"));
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

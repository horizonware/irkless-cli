//! Tags made by typing their name along with a task (capture, task form).
//!
//! Until the task is saved such a tag is only on the task. Saving stores it
//! as [`create_tag`] would, in the same [`ChangeSet`], or puts the tag that
//! has the name already on the task instead.

use std::collections::HashSet;

use chrono::{DateTime, Utc};

use super::{ChangeSet, TagEditPatch, create_tag};
use crate::models::{Tag, Task};

/// The tag with this name; the server doesn't tell case apart either.
pub(crate) fn tag_named<'a>(tags: &'a [Tag], name: &str) -> Option<&'a Tag> {
    let wanted = name.trim().to_lowercase();
    tags.iter().find(|t| t.name.trim().to_lowercase() == wanted)
}

/// Put a tag that is in `tags` on the task in place of each of its tags that
/// `is_unsaved`, adding it there if none has the name. One whose name is
/// refused stays as it is. Returns the tags added.
pub(crate) fn save_tags_of(
    task: &mut Task,
    tags: &mut Vec<Tag>,
    is_unsaved: impl Fn(&Tag) -> bool,
    now: DateTime<Utc>,
) -> Vec<Tag> {
    let mut added = Vec::new();
    let mut carried: Vec<Tag> = Vec::with_capacity(task.tags.len());
    for mut tag in std::mem::take(&mut task.tags) {
        if is_unsaved(&tag) {
            if tags.iter().all(|t| t.id != tag.id) && tag_named(tags, &tag.name).is_none() {
                let patch = TagEditPatch {
                    name: tag.name.clone(),
                    custom_color: None,
                    parent_id: None,
                };
                added.extend(create_tag(tags, tag.id.clone(), patch, now).added_tags);
            }
            let saved = tags.iter().find(|t| t.id == tag.id);
            if let Some(saved) = saved.or_else(|| tag_named(tags, &tag.name)) {
                tag = saved.clone();
            }
        }
        if carried.iter().all(|t| t.id != tag.id) {
            carried.push(tag);
        }
    }
    task.tags = carried;
    added
}

/// The tags in the change that were typed and are not saved yet.
pub(crate) fn typed_tag_ids(changes: &ChangeSet) -> HashSet<String> {
    let tasks = changes.added_tasks.iter().chain(&changes.updated_tasks);
    tasks
        .flat_map(|task| &task.tags)
        .filter(|tag| tag.is_typed)
        .map(|tag| tag.id.clone())
        .collect()
}

/// Save the `typed` tags with the tasks of the change. `stored`: the tags
/// there are; `shown`: the list to bring in line.
pub(crate) fn save_typed_tags(
    changes: &mut ChangeSet,
    typed: &HashSet<String>,
    stored: &[Tag],
    shown: &mut Vec<Tag>,
    now: DateTime<Utc>,
) {
    if typed.is_empty() {
        return;
    }
    let mut tags = stored.to_vec();
    let tasks = changes.added_tasks.iter_mut();
    for task in tasks.chain(&mut changes.updated_tasks) {
        let added = save_tags_of(task, &mut tags, |t| typed.contains(&t.id), now);
        changes.added_tags.extend(added);
        // The capture line and the form don't let a refused name through.
        task.tags
            .retain(|t| !typed.contains(&t.id) || tags.iter().any(|saved| saved.id == t.id));
        // It may have been made in another window.
        for tag in &task.tags {
            if shown.iter().all(|t| t.id != tag.id) && tags.iter().any(|t| t.id == tag.id) {
                shown.push(tag.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(name: &str) -> Tag {
        Tag::typed(name.to_string())
    }

    fn change(tags: Vec<Tag>) -> ChangeSet {
        ChangeSet {
            added_tasks: vec![Task {
                id: "t1".to_string(),
                tags,
                ..Task::default()
            }],
            ..ChangeSet::default()
        }
    }

    fn save(changes: &mut ChangeSet, stored: &[Tag]) -> Vec<Tag> {
        let mut shown = stored.to_vec();
        let ids = typed_tag_ids(changes);
        save_typed_tags(changes, &ids, stored, &mut shown, Utc::now());
        shown
    }

    #[test]
    fn a_typed_tag_is_added_trimmed_and_with_the_time() {
        let mut changes = change(vec![typed(" deep work ")]);
        let shown = save(&mut changes, &[]);

        let tag = &changes.added_tags[0];
        assert_eq!(tag.name, "deep work");
        assert!(tag.created_at.is_some() && !tag.is_typed);
        assert_eq!(shown.len(), 1);
        let carried = &changes.added_tasks[0].tags[0];
        assert_eq!((&carried.id, &carried.name), (&tag.id, &tag.name));
        assert!(!carried.is_typed);
    }

    #[test]
    fn a_name_there_is_already_makes_no_second_tag() {
        let home = Tag {
            id: "home".to_string(),
            name: "Home".to_string(),
            ..Tag::default()
        };
        let mut changes = change(vec![
            typed("home"),
            typed("New"),
            typed("new "),
            home.clone(),
        ]);
        save(&mut changes, &[home]);

        assert_eq!(changes.added_tags.len(), 1);
        let carried = &changes.added_tasks[0].tags;
        assert_eq!(carried.len(), 2);
        assert_eq!(carried[0].id, "home");
        assert_eq!(carried[1].id, changes.added_tags[0].id);
    }

    #[test]
    fn a_name_the_server_would_refuse_is_not_saved() {
        let mut changes = change(vec![typed(&"x".repeat(256)), typed("  ")]);
        save(&mut changes, &[]);

        assert!(changes.added_tags.is_empty());
        assert!(changes.added_tasks[0].tags.is_empty());
    }

    #[test]
    fn a_picked_tag_that_is_gone_is_not_made_again() {
        let gone = Tag {
            id: "gone".to_string(),
            name: "Gone".to_string(),
            ..Tag::default()
        };
        let mut changes = change(vec![gone, typed("new")]);
        save(&mut changes, &[]);

        assert_eq!(changes.added_tags.len(), 1);
        assert_eq!(changes.added_tags[0].name, "new");
    }
}

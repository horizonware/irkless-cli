//! Tag create / edit / delete (openspec `add-cli-tag-management`).
//!
//! A tag lives in two places: the `tags` list and the embedded copies in
//! `Task.tags` (the CLI model gives projects no tags). The returned
//! [`ChangeSet`] carries ONLY tags: task pushes are whole-row PUTs from the
//! local cache, so dirtying every task that carries a tag would overwrite
//! newer web edits. The in-memory `tasks` slice is patched so the caller's
//! cache is right at once; the store's copies are refreshed quietly
//! (`Store::refresh_embedded_tags` / `strip_embedded_tag`). Tags have no rank
//! (they sort by name).

use std::collections::HashSet;

use chrono::{DateTime, Utc};

use super::ChangeSet;
use super::form_edit::{FormPatch, keep_untouched};
use crate::models::{Tag, Task};

/// The server's `name` limit.
const MAX_NAME_CHARS: usize = 255;

/// The tag form's values on save. `custom_color` is `#RRGGBB`; `None` clears.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TagEditPatch {
    pub name: String,
    pub custom_color: Option<String>,
    pub parent_id: Option<String>,
}

impl FormPatch for TagEditPatch {
    type Row = Tag;

    fn of(tag: &Tag) -> Self {
        Self {
            name: tag.name.clone(),
            custom_color: tag.custom_color.clone(),
            parent_id: tag.parent_id.clone(),
        }
    }

    fn keep_untouched(&mut self, opened: &Self, now: Self) {
        keep_untouched!(self, opened, now: name, custom_color, parent_id);
    }
}

/// Why a tag edit is refused locally.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TagRefusal {
    EmptyName,
    NameTooLong,
    DuplicateName,
    ParentInSubtree,
}

impl TagRefusal {
    pub(crate) const fn message(self) -> &'static str {
        match self {
            Self::EmptyName => "Name can't be empty",
            Self::NameTooLong => "Name is too long (255 characters at most)",
            Self::DuplicateName => "A tag with that name already exists",
            Self::ParentInSubtree => "A tag can't sit under itself",
        }
    }
}

/// Ids of every tag below `id` (children, grandchildren, ...). `id` itself is
/// not included.
pub(super) fn descendant_ids(tags: &[Tag], id: &str) -> HashSet<String> {
    let mut found: HashSet<String> = HashSet::new();
    let mut frontier = vec![id.to_string()];
    while let Some(parent) = frontier.pop() {
        for tag in tags
            .iter()
            .filter(|t| t.parent_id.as_deref() == Some(&parent))
        {
            if tag.id != id && found.insert(tag.id.clone()) {
                frontier.push(tag.id.clone());
            }
        }
    }
    found
}

/// Tags the parent picker may offer, name-sorted: everything except the tag
/// being edited and its descendants (`editing == None` offers every tag).
pub(crate) fn parent_candidates<'a>(tags: &'a [Tag], editing: Option<&str>) -> Vec<&'a Tag> {
    let excluded = editing.map(|id| {
        let mut set = descendant_ids(tags, id);
        set.insert(id.to_string());
        set
    });
    let mut out: Vec<&Tag> = tags
        .iter()
        .filter(|t| excluded.as_ref().is_none_or(|set| !set.contains(&t.id)))
        .collect();
    out.sort_by_cached_key(|t| t.name.to_lowercase());
    out
}

/// Checks a form's values. `editing` is the tag being edited (`None` when
/// creating): it is exempt from the duplicate-name check and from being its
/// own parent.
pub(crate) fn validate_tag(
    tags: &[Tag],
    editing: Option<&str>,
    name: &str,
    parent_id: Option<&str>,
) -> Result<(), TagRefusal> {
    let name = name.trim();
    if name.is_empty() {
        return Err(TagRefusal::EmptyName);
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(TagRefusal::NameTooLong);
    }
    // The server's uniqueness is case-insensitive across ALL the user's tags.
    let lowered = name.to_lowercase();
    if tags
        .iter()
        .any(|t| Some(t.id.as_str()) != editing && t.name.trim().to_lowercase() == lowered)
    {
        return Err(TagRefusal::DuplicateName);
    }
    if let (Some(id), Some(parent)) = (editing, parent_id)
        && (parent == id || descendant_ids(tags, id).contains(parent))
    {
        return Err(TagRefusal::ParentInSubtree);
    }
    Ok(())
}

/// Creates a tag with the given id. A refused patch writes nothing.
pub(crate) fn create_tag(
    tags: &mut Vec<Tag>,
    id: String,
    patch: TagEditPatch,
    now: DateTime<Utc>,
) -> ChangeSet {
    let mut changes = ChangeSet::default();
    if validate_tag(tags, None, &patch.name, patch.parent_id.as_deref()).is_err() {
        return changes;
    }
    let stamp = now.to_rfc3339();
    let tag = Tag {
        id,
        name: patch.name.trim().to_string(),
        custom_color: patch.custom_color,
        parent_id: patch.parent_id,
        created_at: Some(stamp.clone()),
        updated_at: Some(stamp),
        ..Tag::default()
    };
    tags.push(tag.clone());
    changes.added_tags.push(tag);
    changes
}

/// Applies the form to the tag. An unchanged or refused form writes nothing.
/// Embedded copies in `tasks` are patched in memory only (see module docs).
pub(crate) fn edit_tag(
    tags: &mut [Tag],
    tasks: &mut [Task],
    id: &str,
    patch: TagEditPatch,
    now: DateTime<Utc>,
) -> ChangeSet {
    let mut changes = ChangeSet::default();
    if validate_tag(tags, Some(id), &patch.name, patch.parent_id.as_deref()).is_err() {
        return changes;
    }
    let Some(tag) = tags.iter_mut().find(|t| t.id == id) else {
        return changes;
    };
    let name = patch.name.trim();
    if tag.name == name
        && tag.custom_color == patch.custom_color
        && tag.parent_id == patch.parent_id
    {
        return changes;
    }
    if tag.custom_color != patch.custom_color {
        // The server derives the text colour; drop the stale one until the
        // next pull brings it back.
        tag.text_color = None;
    }
    name.clone_into(&mut tag.name);
    tag.custom_color = patch.custom_color;
    tag.parent_id = patch.parent_id;
    tag.updated_at = Some(now.to_rfc3339());
    let edited = tag.clone();
    changes.updated_tags.push(edited.clone());
    patch_embedded(tasks, &[edited]);
    changes
}

/// Deletes the tag: it leaves every task, and its children become
/// top-level tags (the server's `SET NULL`, not a move to the grandparent).
pub(crate) fn delete_tag(
    tags: &mut Vec<Tag>,
    tasks: &mut [Task],
    id: &str,
    now: DateTime<Utc>,
) -> ChangeSet {
    let mut changes = ChangeSet::default();
    if !tags.iter().any(|t| t.id == id) {
        return changes;
    }
    // Children first, so the push sends their new parent before the delete.
    let stamp = now.to_rfc3339();
    let mut orphans: Vec<Tag> = Vec::new();
    for child in tags
        .iter_mut()
        .filter(|t| t.parent_id.as_deref() == Some(id))
    {
        child.parent_id = None;
        child.updated_at = Some(stamp.clone());
        orphans.push(child.clone());
    }
    changes.updated_tags.extend(orphans.iter().cloned());
    tags.retain(|t| t.id != id);
    changes.deleted_tag_ids.push(id.to_string());

    for task in tasks.iter_mut() {
        task.tags.retain(|g| g.id != id);
    }
    patch_embedded(tasks, &orphans);
    changes
}

/// Replaces each embedded copy of the given tags (in memory only).
fn patch_embedded(tasks: &mut [Task], updated: &[Tag]) {
    for slot in tasks.iter_mut().flat_map(|t| t.tags.iter_mut()) {
        if let Some(new) = updated.iter().find(|t| t.id == slot.id) {
            slot.clone_from(new);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-01-02T03:04:05Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn tag(id: &str, name: &str, parent: Option<&str>) -> Tag {
        Tag {
            id: id.to_string(),
            name: name.to_string(),
            parent_id: parent.map(str::to_string),
            ..Tag::default()
        }
    }

    fn task(id: &str, tags: Vec<Tag>) -> Task {
        Task {
            id: id.to_string(),
            title: id.to_string(),
            tags,
            ..Task::default()
        }
    }

    fn patch_of(t: &Tag) -> TagEditPatch {
        TagEditPatch {
            name: t.name.clone(),
            custom_color: t.custom_color.clone(),
            parent_id: t.parent_id.clone(),
        }
    }

    // home > garden > shed ; work > calls
    fn tree() -> Vec<Tag> {
        vec![
            tag("home", "Home", None),
            tag("garden", "Garden", Some("home")),
            tag("shed", "Shed", Some("garden")),
            tag("work", "Work", None),
            tag("calls", "Calls", Some("work")),
        ]
    }

    #[test]
    fn validation_refuses_empty_long_and_duplicate_names_ignoring_case() {
        let tags = tree();
        assert_eq!(
            validate_tag(&tags, None, "  ", None),
            Err(TagRefusal::EmptyName)
        );
        assert_eq!(
            validate_tag(&tags, None, &"x".repeat(256), None),
            Err(TagRefusal::NameTooLong)
        );
        // Another branch counts: "calls" lives under Work.
        assert_eq!(
            validate_tag(&tags, Some("home"), "calls", None),
            Err(TagRefusal::DuplicateName)
        );
        assert_eq!(
            validate_tag(&tags, None, " HOME ", None),
            Err(TagRefusal::DuplicateName)
        );
        // A tag may be re-cased: it is not its own duplicate.
        assert_eq!(validate_tag(&tags, Some("home"), "HOME", None), Ok(()));
    }

    #[test]
    fn validation_refuses_a_parent_inside_the_subtree() {
        let tags = tree();
        for parent in ["home", "garden", "shed"] {
            assert_eq!(
                validate_tag(&tags, Some("home"), "Home", Some(parent)),
                Err(TagRefusal::ParentInSubtree),
                "{parent}"
            );
        }
        assert_eq!(
            validate_tag(&tags, Some("home"), "Home", Some("work")),
            Ok(())
        );
    }

    #[test]
    fn descendants_exclude_self_and_survive_a_corrupt_cycle() {
        let mut tags = tree();
        assert_eq!(
            descendant_ids(&tags, "home"),
            HashSet::from(["garden".to_string(), "shed".to_string()])
        );
        tags[0].parent_id = Some("shed".to_string()); // cycle from bad data
        let below = descendant_ids(&tags, "home");
        assert!(!below.contains("home"));
        assert_eq!(below.len(), 2);
    }

    #[test]
    fn parent_candidates_skip_self_and_subtree_and_sort_by_name() {
        let tags = tree();
        let names: Vec<&str> = parent_candidates(&tags, Some("home"))
            .iter()
            .map(|t| t.name.as_str())
            .collect();
        assert_eq!(names, ["Calls", "Work"]);
        let all: Vec<&str> = parent_candidates(&tags, None)
            .iter()
            .map(|t| t.name.as_str())
            .collect();
        assert_eq!(all, ["Calls", "Garden", "Home", "Shed", "Work"]);
    }

    #[test]
    fn create_adds_a_trimmed_tag_and_refuses_a_duplicate() {
        let mut tags = tree();
        let changes = create_tag(
            &mut tags,
            "kitchen".to_string(),
            TagEditPatch {
                name: " Kitchen ".to_string(),
                custom_color: Some("#3B82F6".to_string()),
                parent_id: Some("home".to_string()),
            },
            now(),
        );
        assert_eq!(changes.added_tags.len(), 1);
        assert_eq!(changes.added_tags[0].name, "Kitchen");
        assert_eq!(changes.added_tags[0].parent_id.as_deref(), Some("home"));
        assert_eq!(tags.len(), 6);

        let dup = create_tag(
            &mut tags,
            "again".to_string(),
            TagEditPatch {
                name: "kitchen".to_string(),
                custom_color: None,
                parent_id: None,
            },
            now(),
        );
        assert!(dup.is_empty());
        assert_eq!(tags.len(), 6);
    }

    #[test]
    fn rename_patches_embedded_copies_in_memory_without_recording_tasks() {
        let mut tags = tree();
        let old = tags[3].clone();
        let mut tasks = vec![
            task("t1", vec![old.clone()]),
            task("t2", vec![old.clone(), tags[0].clone()]),
            task("t3", vec![tags[0].clone()]),
        ];
        let mut patch = patch_of(&tags[3]);
        patch.name = "Office".to_string();

        let changes = edit_tag(&mut tags, &mut tasks, "work", patch, now());

        assert_eq!(changes.updated_tags.len(), 1);
        assert_eq!(tags[3].name, "Office");
        assert_eq!(
            tags[3].updated_at.as_deref(),
            Some("2026-01-02T03:04:05+00:00")
        );
        assert_eq!(tasks[0].tags[0].name, "Office");
        assert_eq!(tasks[1].tags[0].name, "Office");
        assert_eq!(tasks[1].tags[1].name, "Home", "other tags untouched");
        assert_eq!(tasks[2].tags[0].name, "Home", "t3 has no copy of the tag");
        assert!(changes.updated_tasks.is_empty(), "tag-only change set");
    }

    #[test]
    fn recolour_and_clear_set_and_unset_custom_color() {
        let mut tags = tree();
        let mut patch = patch_of(&tags[0]);
        patch.custom_color = Some("#3B82F6".to_string());
        let c = edit_tag(&mut tags, &mut [], "home", patch, now());
        assert_eq!(c.updated_tags[0].custom_color.as_deref(), Some("#3B82F6"));

        let mut patch = patch_of(&tags[0]);
        patch.custom_color = None;
        let c = edit_tag(&mut tags, &mut [], "home", patch, now());
        assert_eq!(c.updated_tags[0].custom_color, None);
    }

    #[test]
    fn reparent_moves_the_tag_and_an_unchanged_form_writes_nothing() {
        let mut tags = tree();
        let mut patch = patch_of(&tags[3]);
        patch.parent_id = Some("home".to_string());
        let c = edit_tag(&mut tags, &mut [], "work", patch, now());
        assert_eq!(c.updated_tags[0].parent_id.as_deref(), Some("home"));

        let same = patch_of(&tags[1]);
        assert!(edit_tag(&mut tags, &mut [], "garden", same, now()).is_empty());
    }

    #[test]
    fn a_refused_edit_writes_nothing() {
        let mut tags = tree();
        let mut patch = patch_of(&tags[0]);
        patch.parent_id = Some("shed".to_string());
        assert!(edit_tag(&mut tags, &mut [], "home", patch, now()).is_empty());
        assert_eq!(tags[0].parent_id, None);
        let mut patch = patch_of(&tags[0]);
        patch.name = "work".to_string();
        assert!(edit_tag(&mut tags, &mut [], "home", patch, now()).is_empty());
    }

    #[test]
    fn delete_orphans_children_to_root_and_strips_embedded_links() {
        let mut tags = tree();
        let home = tags[0].clone();
        let garden = tags[1].clone();
        let mut tasks = vec![
            task("mow", vec![home.clone(), garden.clone()]),
            task("other", vec![tags[3].clone()]),
        ];

        let changes = delete_tag(&mut tags, &mut tasks, "home", now());

        assert_eq!(changes.deleted_tag_ids, ["home"]);
        assert!(tags.iter().all(|t| t.id != "home"));
        let garden = tags.iter().find(|t| t.id == "garden").unwrap();
        assert_eq!(garden.parent_id, None, "root, not the grandparent");
        let shed = tags.iter().find(|t| t.id == "shed").unwrap();
        assert_eq!(
            shed.parent_id.as_deref(),
            Some("garden"),
            "deeper links stay"
        );
        assert_eq!(changes.updated_tags.len(), 1);
        assert_eq!(changes.updated_tags[0].id, "garden");
        // The task keeps Garden (now a root copy) and loses Home.
        assert_eq!(tasks[0].tags.len(), 1);
        assert_eq!(tasks[0].tags[0].id, "garden");
        assert_eq!(tasks[0].tags[0].parent_id, None);
        assert!(changes.updated_tasks.is_empty(), "tag-only change set");
    }

    #[test]
    fn delete_of_an_unknown_tag_writes_nothing() {
        let mut tags = tree();
        assert!(delete_tag(&mut tags, &mut [], "nope", now()).is_empty());
    }
}

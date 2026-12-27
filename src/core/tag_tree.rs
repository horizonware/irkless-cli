//! The tag hierarchy laid out as sidebar rows: each tag once, parents before
//! children, siblings by name.
//!
//! Built in one pass over the tags without recursion, so depth costs nothing
//! extra. Tags whose parents form a loop have no root; one tag of the loop
//! stands in for it so they stay visible. A tag under a parent that isn't
//! stored locally is laid out but not shown.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use crate::models::Tag;

/// Deepest level that is still indented. Deeper rows line up with it.
const MAX_INDENT: usize = 32;

/// Subtrees up to this size are searched directly instead of by lookup.
const SMALL_SUBTREE: usize = 8;

struct Row<'a> {
    tag: &'a Tag,
    depth: usize,
    /// Index just past this tag's last descendant.
    end: usize,
    shown: bool,
}

pub(crate) struct TagTree<'a> {
    rows: Vec<Row<'a>>,
    position: HashMap<&'a str, usize>,
}

impl<'a> TagTree<'a> {
    /// Lay out `tags`. When an id repeats, the first tag keeps it.
    pub(crate) fn new(tags: &'a [Tag]) -> Self {
        let mut by_id: HashMap<&str, &Tag> = HashMap::with_capacity(tags.len());
        let mut sorted: Vec<&Tag> = Vec::with_capacity(tags.len());
        for tag in tags {
            by_id.entry(&tag.id).or_insert_with(|| {
                sorted.push(tag);
                tag
            });
        }
        sorted.sort_by_cached_key(|t| t.name.to_lowercase());

        let mut children: HashMap<&str, Vec<&Tag>> = HashMap::new();
        for &tag in &sorted {
            if let Some(parent) = tag.parent_id.as_deref() {
                children.entry(parent).or_default().push(tag);
            }
        }

        let mut tree = Self {
            rows: Vec::with_capacity(sorted.len()),
            position: HashMap::with_capacity(sorted.len()),
        };
        for &tag in &sorted {
            match tag.parent_id.as_deref() {
                None => tree.place(tag, &children, true),
                Some(parent) if !by_id.contains_key(parent) => tree.place(tag, &children, false),
                Some(_) => {}
            }
        }
        // Whatever is left hangs off a loop.
        for &tag in &sorted {
            if !tree.position.contains_key(tag.id.as_str()) {
                tree.place(loop_entry(tag, &by_id), &children, true);
            }
        }
        tree.close_rows();
        tree
    }

    /// Append `top` and everything under it that has no row yet.
    fn place(&mut self, top: &'a Tag, children: &HashMap<&str, Vec<&'a Tag>>, shown: bool) {
        let mut pending = vec![(top, 0)];
        while let Some((tag, depth)) = pending.pop() {
            if self.position.contains_key(tag.id.as_str()) {
                continue;
            }
            self.position.insert(&tag.id, self.rows.len());
            self.rows.push(Row {
                tag,
                depth,
                end: 0,
                shown,
            });
            if let Some(nested) = children.get(tag.id.as_str()) {
                pending.extend(nested.iter().rev().map(|child| (*child, depth + 1)));
            }
        }
    }

    /// Fill in each row's `end`: the next row that is no deeper.
    fn close_rows(&mut self) {
        let mut open: Vec<usize> = Vec::new();
        for at in 0..self.rows.len() {
            while let Some(&last) = open.last()
                && self.rows[last].depth >= self.rows[at].depth
            {
                self.rows[last].end = at;
                open.pop();
            }
            open.push(at);
        }
        let len = self.rows.len();
        for at in open {
            self.rows[at].end = len;
        }
    }

    /// The tags that have a sidebar row, in display order.
    pub(crate) fn shown(&self) -> impl Iterator<Item = &'a Tag> {
        self.rows.iter().filter(|r| r.shown).map(|r| r.tag)
    }

    pub(crate) fn get(&self, id: &str) -> Option<&'a Tag> {
        self.position.get(id).map(|&at| self.rows[at].tag)
    }

    /// Leading spaces of a tag's row: two per level, up to [`MAX_INDENT`].
    pub(crate) fn indent(&self, id: &str) -> String {
        let depth = self.position.get(id).map_or(0, |&at| self.rows[at].depth);
        "  ".repeat(depth.min(MAX_INDENT))
    }

    /// `id` and every tag under it.
    pub(crate) fn subtree(&self, id: &str) -> Subtree<'_, 'a> {
        let range = self
            .position
            .get(id)
            .map_or(0..0, |&at| at..self.rows[at].end);
        Subtree { tree: self, range }
    }
}

/// The first tag met twice when following parents up from `tag`, whose
/// ancestors are known to loop.
fn loop_entry<'a>(tag: &'a Tag, by_id: &HashMap<&str, &'a Tag>) -> &'a Tag {
    let mut seen = HashSet::new();
    let mut at = tag;
    while seen.insert(at.id.as_str()) {
        match at.parent_id.as_deref().and_then(|p| by_id.get(p)) {
            Some(parent) => at = parent,
            None => break,
        }
    }
    at
}

/// A tag together with its descendants.
pub(crate) struct Subtree<'t, 'a> {
    tree: &'t TagTree<'a>,
    range: Range<usize>,
}

impl Subtree<'_, '_> {
    pub(crate) fn has_descendants(&self) -> bool {
        self.range.len() > 1
    }

    pub(crate) fn contains(&self, id: &str) -> bool {
        if self.range.len() <= SMALL_SUBTREE {
            let mut rows = self.tree.rows[self.range.clone()].iter();
            return rows.any(|r| r.tag.id == id);
        }
        let at = self.tree.position.get(id);
        at.is_some_and(|at| self.range.contains(at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(id: &str, parent: Option<&str>) -> Tag {
        Tag {
            id: id.to_string(),
            name: id.to_string(),
            parent_id: parent.map(str::to_string),
            ..Tag::default()
        }
    }

    /// Shown rows as `indent + id`.
    fn outline(tags: &[Tag]) -> Vec<String> {
        let tree = TagTree::new(tags);
        let rows = tree.shown().map(|t| tree.indent(&t.id) + &t.id);
        rows.collect()
    }

    #[test]
    fn children_follow_their_parent_by_name() {
        let tags = [
            tag("b2", Some("b")),
            tag("b", None),
            tag("b1x", Some("b1")),
            tag("a", None),
            tag("b1", Some("b")),
        ];
        assert_eq!(outline(&tags), ["a", "b", "  b1", "    b1x", "  b2"]);
        let tree = TagTree::new(&tags);
        let b = tree.subtree("b");
        assert!(b.has_descendants() && b.contains("b") && b.contains("b1x"));
        assert!(!b.contains("a"));
        assert!(!tree.subtree("b1x").has_descendants());
        assert!(!tree.subtree("unknown").contains("unknown"));
    }

    #[test]
    fn the_first_tag_keeps_a_repeated_id() {
        let mut second = tag("a", Some("a"));
        second.name = "second".to_string();
        let tags = [tag("a", None), second];
        assert_eq!(outline(&tags), ["a"]);
        assert_eq!(TagTree::new(&tags).get("a").unwrap().name, "a");
    }

    #[test]
    fn a_loop_is_shown_from_the_loop_itself() {
        // `a` hangs off the loop b -> d -> c -> b.
        let tags = [
            tag("a", Some("c")),
            tag("b", Some("c")),
            tag("c", Some("d")),
            tag("d", Some("b")),
        ];
        assert_eq!(outline(&tags), ["c", "  a", "  b", "    d"]);
        assert_eq!(outline(&[tag("me", Some("me"))]), ["me"]);
    }

    #[test]
    fn a_tag_with_a_missing_parent_is_not_shown_but_keeps_its_subtree() {
        let tags = [tag("a", Some("gone")), tag("b", Some("a")), tag("c", None)];
        assert_eq!(outline(&tags), ["c"]);
        assert!(TagTree::new(&tags).subtree("a").contains("b"));
    }

    #[test]
    fn a_deep_chain_has_a_bounded_indent_and_a_full_subtree() {
        let id = |i: usize| format!("n{i}");
        let tags: Vec<Tag> = (0..50_000)
            .map(|i| tag(&id(i), (i > 0).then(|| id(i - 1)).as_deref()))
            .collect();
        let tree = TagTree::new(&tags);
        assert_eq!(tree.indent(&id(3)).len(), 6);
        assert_eq!(tree.indent(&id(49_999)).len(), 2 * MAX_INDENT);
        let middle = tree.subtree(&id(100));
        assert!(middle.contains(&id(49_999)) && !middle.contains(&id(99)));
    }
}

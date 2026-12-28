//! State for the tag form (`InputMode::TagForm`, openspec
//! `add-cli-tag-management`): name, colour (the web's swatches, a hex field,
//! or none) and parent. Transitions and the save-time parse are pure so they
//! are unit tested without a terminal; `input/tag_form.rs` maps keys onto them
//! and `rendering/modals/tag_form.rs` draws the same state.

use crate::app::forms::project_form::LineField;
use crate::core::commands::{TagEditPatch, parent_candidates, validate_tag};
use crate::models::Tag;

/// The web's colour picker, in its order: `(label, #RRGGBB)`.
pub(crate) const SWATCHES: [(&str, &str); 15] = [
    ("red", "#EF4444"),
    ("orange", "#F97316"),
    ("amber", "#F59E0B"),
    ("yellow", "#EAB308"),
    ("lime", "#84CC16"),
    ("green", "#22C55E"),
    ("emerald", "#10B981"),
    ("teal", "#14B8A6"),
    ("cyan", "#06B6D4"),
    ("blue", "#3B82F6"),
    ("indigo", "#6366F1"),
    ("violet", "#8B5CF6"),
    ("fuchsia", "#D946EF"),
    ("pink", "#EC4899"),
    ("slate", "#64748B"),
];

/// Focusable fields, in Tab order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TagFormField {
    Name,
    /// `←/→` over *None* and the swatches.
    Swatch,
    Hex,
    Parent,
}

const FIELD_ORDER: [TagFormField; 4] = [
    TagFormField::Name,
    TagFormField::Swatch,
    TagFormField::Hex,
    TagFormField::Parent,
];

#[derive(Clone)]
pub(crate) struct TagFormState {
    /// `None` when creating.
    pub tag_id: Option<String>,
    /// What it held when it was opened.
    pub opened: Option<TagEditPatch>,
    pub field: TagFormField,
    pub name: LineField,
    /// `#RRGGBB` text; blank = no colour.
    pub hex: LineField,
    /// `(parent id, label)`; the first entry is "(top level)".
    pub parents: Vec<(Option<String>, String)>,
    pub parent_index: usize,
    /// The field a refused save pointed at, with the reason.
    pub error: Option<(TagFormField, String)>,
}

/// `Home / Garden`: the tag's ancestry, cycle-safe.
fn path_label(tags: &[Tag], tag: &Tag) -> String {
    let mut parts = vec![tag.name.clone()];
    let mut next = tag.parent_id.as_deref();
    while let Some(id) = next {
        if parts.len() > tags.len() {
            break; // corrupt cycle
        }
        let Some(parent) = tags.iter().find(|t| t.id == id) else {
            break;
        };
        parts.push(parent.name.clone());
        next = parent.parent_id.as_deref();
    }
    parts.reverse();
    parts.join(" / ")
}

impl TagFormState {
    /// Form for an existing tag.
    pub(crate) fn from_tag(tag: &Tag, tags: &[Tag]) -> Self {
        Self::build(
            Some(tag.id.clone()),
            tag.name.clone(),
            tag.custom_color.clone().unwrap_or_default(),
            tag.parent_id.as_deref(),
            tags,
        )
    }

    /// Empty form; `parent` is preselected when it names a tag.
    pub(crate) fn new_tag(parent: Option<&str>, tags: &[Tag]) -> Self {
        Self::build(None, String::new(), String::new(), parent, tags)
    }

    fn build(
        tag_id: Option<String>,
        name: String,
        hex: String,
        parent: Option<&str>,
        tags: &[Tag],
    ) -> Self {
        let mut options: Vec<(Option<String>, String)> = parent_candidates(tags, tag_id.as_deref())
            .into_iter()
            .map(|t| (Some(t.id.clone()), path_label(tags, t)))
            .collect();
        options.sort_by_cached_key(|(_, label)| label.to_lowercase());
        options.insert(0, (None, "(top level)".to_string()));
        let parent_index = options
            .iter()
            .position(|(id, _)| id.as_deref() == parent)
            .unwrap_or(0);
        let mut form = Self {
            tag_id,
            opened: None,
            field: TagFormField::Name,
            name: LineField::new(name),
            hex: LineField::new(hex),
            parents: options,
            parent_index,
            error: None,
        };
        form.opened = form.to_patch(tags).ok();
        form
    }

    pub(crate) fn next_field(&mut self) {
        self.step_field(1);
    }

    pub(crate) fn prev_field(&mut self) {
        self.step_field(FIELD_ORDER.len() - 1);
    }

    fn step_field(&mut self, by: usize) {
        let i = FIELD_ORDER
            .iter()
            .position(|f| *f == self.field)
            .unwrap_or(0);
        self.field = FIELD_ORDER[(i + by) % FIELD_ORDER.len()];
    }

    /// The focused single-line field, if the focus is on one.
    pub(crate) fn line_field(&mut self) -> Option<&mut LineField> {
        match self.field {
            TagFormField::Name => Some(&mut self.name),
            TagFormField::Hex => Some(&mut self.hex),
            TagFormField::Swatch | TagFormField::Parent => None,
        }
    }

    /// The swatch slot the hex text currently names: `0` = none, `1..=15` =
    /// the palette, `None` = a custom colour.
    pub(crate) fn swatch_slot(&self) -> Option<usize> {
        let text = self.hex.text.trim();
        if text.is_empty() {
            return Some(0);
        }
        SWATCHES
            .iter()
            .position(|(_, hex)| hex.eq_ignore_ascii_case(text))
            .map(|i| i + 1)
    }

    /// Moves the swatch cursor (`←`/`→`), writing the chosen colour into the
    /// hex field. From a custom colour, `→` lands on the first swatch and `←`
    /// on *None*.
    pub(crate) fn step_swatch(&mut self, forward: bool) {
        let last = SWATCHES.len();
        let slot = match (self.swatch_slot(), forward) {
            (Some(s), true) => (s + 1).min(last),
            (Some(s), false) => s.saturating_sub(1),
            (None, true) => 1,
            (None, false) => 0,
        };
        self.hex = LineField::new(if slot == 0 {
            String::new()
        } else {
            SWATCHES[slot - 1].1.to_string()
        });
    }

    pub(crate) fn select_parent(&mut self, down: bool) {
        let last = self.parents.len().saturating_sub(1);
        self.parent_index = if down {
            (self.parent_index + 1).min(last)
        } else {
            self.parent_index.saturating_sub(1)
        };
    }

    /// The patch to save, or the field to fix and why. `tags` is the live tag
    /// list the duplicate-name check runs against.
    pub(crate) fn to_patch(&self, tags: &[Tag]) -> Result<TagEditPatch, (TagFormField, String)> {
        let custom_color = parse_hex(&self.hex.text).map_err(|()| {
            (
                TagFormField::Hex,
                format!("Colour: can't read \"{}\"", self.hex.text),
            )
        })?;
        let parent_id = self
            .parents
            .get(self.parent_index)
            .and_then(|(id, _)| id.clone());
        validate_tag(
            tags,
            self.tag_id.as_deref(),
            &self.name.text,
            parent_id.as_deref(),
        )
        .map_err(|refusal| {
            let field = match refusal {
                crate::core::commands::TagRefusal::ParentInSubtree => TagFormField::Parent,
                _ => TagFormField::Name,
            };
            (field, refusal.message().to_string())
        })?;
        Ok(TagEditPatch {
            name: self.name.text.trim().to_string(),
            custom_color,
            parent_id,
        })
    }
}

/// `#RRGGBB` (the `#` optional, any case) → uppercase `#RRGGBB`; blank → no
/// colour.
fn parse_hex(text: &str) -> Result<Option<String>, ()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let digits = text.strip_prefix('#').unwrap_or(text);
    if digits.len() == 6 && digits.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(Some(format!("#{}", digits.to_ascii_uppercase())))
    } else {
        Err(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(id: &str, name: &str, parent: Option<&str>) -> Tag {
        Tag {
            id: id.to_string(),
            name: name.to_string(),
            parent_id: parent.map(str::to_string),
            ..Tag::default()
        }
    }

    fn tags() -> Vec<Tag> {
        vec![
            tag("home", "Home", None),
            tag("garden", "Garden", Some("home")),
            tag("work", "Work", None),
        ]
    }

    #[test]
    fn palette_is_the_webs_fifteen_in_order() {
        assert_eq!(SWATCHES.len(), 15);
        assert_eq!(SWATCHES[0], ("red", "#EF4444"));
        assert_eq!(SWATCHES[9], ("blue", "#3B82F6"));
        assert_eq!(SWATCHES[14], ("slate", "#64748B"));
    }

    #[test]
    fn unchanged_form_reproduces_the_tag() {
        let all = tags();
        let patch = TagFormState::from_tag(&all[1], &all)
            .to_patch(&all)
            .unwrap();
        assert_eq!(patch.name, "Garden");
        assert_eq!(patch.parent_id.as_deref(), Some("home"));
        assert_eq!(patch.custom_color, None);
    }

    #[test]
    fn renaming_a_tag_with_a_missing_parent_keeps_its_parent() {
        let tags = vec![tag("a", "Alpha", Some("gone"))];
        let mut form = TagFormState::from_tag(&tags[0], &tags);
        form.name = LineField::new("Beta".to_string());
        let edit = crate::core::commands::FormEdit {
            saved: form.to_patch(&tags).unwrap(),
            opened: form.opened.clone(),
        };
        let written = edit.onto(Some(&tags[0]));
        assert_eq!(written.name, "Beta");
        assert_eq!(written.parent_id.as_deref(), Some("gone"));
    }

    #[test]
    fn parent_picker_skips_self_and_subtree_and_lists_top_level_first() {
        let all = tags();
        let form = TagFormState::from_tag(&all[0], &all);
        let labels: Vec<&str> = form.parents.iter().map(|(_, l)| l.as_str()).collect();
        assert_eq!(labels, ["(top level)", "Work"]);
        let form = TagFormState::from_tag(&all[2], &all);
        let labels: Vec<&str> = form.parents.iter().map(|(_, l)| l.as_str()).collect();
        assert_eq!(labels, ["(top level)", "Home", "Home / Garden"]);
    }

    #[test]
    fn new_tag_preselects_the_given_parent() {
        let all = tags();
        let form = TagFormState::new_tag(Some("home"), &all);
        assert_eq!(form.parents[form.parent_index].0.as_deref(), Some("home"));
        assert_eq!(form.tag_id, None);
        let form = TagFormState::new_tag(Some("gone"), &all);
        assert_eq!(form.parent_index, 0);
    }

    #[test]
    fn swatches_walk_none_then_palette_and_write_the_hex() {
        let all = tags();
        let mut form = TagFormState::from_tag(&all[0], &all);
        assert_eq!(form.swatch_slot(), Some(0));
        form.step_swatch(true);
        assert_eq!(form.hex.text, "#EF4444");
        for _ in 0..9 {
            form.step_swatch(true);
        }
        assert_eq!(form.hex.text, "#3B82F6");
        assert_eq!(
            form.to_patch(&all).unwrap().custom_color.as_deref(),
            Some("#3B82F6")
        );
        for _ in 0..20 {
            form.step_swatch(false);
        }
        assert_eq!(form.hex.text, "");
        assert_eq!(form.to_patch(&all).unwrap().custom_color, None);
        for _ in 0..40 {
            form.step_swatch(true);
        }
        assert_eq!(form.hex.text, "#64748B", "clamps at the last swatch");
    }

    #[test]
    fn hex_is_normalised_and_a_bad_one_points_at_the_hex_field() {
        let all = tags();
        let mut form = TagFormState::from_tag(&all[0], &all);
        form.hex = LineField::new("a1b2c3".to_string());
        assert_eq!(form.swatch_slot(), None, "custom colour");
        assert_eq!(
            form.to_patch(&all).unwrap().custom_color.as_deref(),
            Some("#A1B2C3")
        );
        form.hex = LineField::new("#12345".to_string());
        assert_eq!(form.to_patch(&all).unwrap_err().0, TagFormField::Hex);
        form.hex = LineField::new("red".to_string());
        assert_eq!(form.to_patch(&all).unwrap_err().0, TagFormField::Hex);
    }

    #[test]
    fn empty_and_duplicate_names_point_at_the_name_field() {
        let all = tags();
        let mut form = TagFormState::from_tag(&all[0], &all);
        form.name = LineField::new("  ".to_string());
        assert_eq!(form.to_patch(&all).unwrap_err().0, TagFormField::Name);
        // Another branch's tag, different case.
        form.name = LineField::new("garden".to_string());
        let (field, reason) = form.to_patch(&all).unwrap_err();
        assert_eq!(field, TagFormField::Name);
        assert!(reason.contains("already exists"));
    }

    #[test]
    fn tab_cycles_name_swatch_hex_parent() {
        let all = tags();
        let mut form = TagFormState::from_tag(&all[0], &all);
        let mut seen = vec![form.field];
        for _ in 0..4 {
            form.next_field();
            seen.push(form.field);
        }
        assert_eq!(
            seen,
            [
                TagFormField::Name,
                TagFormField::Swatch,
                TagFormField::Hex,
                TagFormField::Parent,
                TagFormField::Name
            ]
        );
        form.prev_field();
        assert_eq!(form.field, TagFormField::Parent);
    }
}

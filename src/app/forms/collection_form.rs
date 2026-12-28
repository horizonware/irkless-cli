//! State machine for the Collection create/edit modal
//! (`InputMode::CollectionForm`).
//!
//! Holds the form fields (name, match logic, rule list), the focus cycle, and
//! the rule-picker sub-flow that walks Field → Operator (or a compact
//! operator+value choice) → Value, mirroring the web `CollectionEditorModal` /
//! `FilterRuleEditor` behaviour. All transitions are pure so they can be unit
//! tested without a terminal; the input handler maps keys onto these methods
//! and the renderer reads the same state.

use serde_json::{Value, json};

use crate::core::collection_rules::{
    DATE_UNITS, FilterField, FilterRule, compact_options, default_value, parse_filter_rules,
    rules_to_filter_rules_json,
};
use crate::models::Collection;

/// `completion_status` equals/not_equals choices, as web's
/// `CompletionStatusEditor`: a status, or a percent entered next.
pub(crate) const COMPLETION_CHOICES: [&str; 3] = ["incomplete", "complete", "percentage"];

/// Seed text for the percent stage: the stored number, rounded into 0–100.
fn percent_text(value: &Value) -> String {
    #[allow(clippy::cast_possible_truncation)] // rounded and clamped to 0..=100
    let percent = value
        .as_f64()
        .map_or(0, |n| n.round().clamp(0.0, 100.0) as i64);
    percent.to_string()
}

/// Focusable elements, in Tab order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CollectionFormFocus {
    Name,
    MatchLogic,
    Rule(usize),
    AddRule,
    Save,
    Cancel,
}

/// The value-editing step of the rule picker. List-style stages track a
/// highlighted index; text-style stages track an input buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PickerStage {
    /// Choose the rule's field.
    Field { index: usize },
    /// Choose an operator (non-compact fields).
    Operator { index: usize },
    /// Choose a combined operator+value option (compact fields).
    Compact { index: usize },
    /// Multi-select tag ids (space toggles, enter commits).
    ValueTags { index: usize, selected: Vec<String> },
    /// Single-select project/area id.
    ValueEntity { index: usize },
    /// Relative date: numeric amount + unit cycle.
    ValueRelative { amount: String, unit_index: usize },
    /// ISO date string (before/after).
    ValueDate { text: String },
    /// Date range (between).
    ValueDateRange {
        from: String,
        to: String,
        editing_to: bool,
    },
    /// `completion_status` `equals/not_equals`: 0 = incomplete, 1 = complete.
    ValueChoice { index: usize },
    /// `completion_status` `greater_than/less_than`: number 0-100.
    ValueNumber { text: String },
}

/// In-progress rule edit. Works on a draft; the rule list is only written on
/// the final commit, so Esc abandons cleanly at any stage.
#[derive(Debug, Clone)]
pub(crate) struct RulePicker {
    pub rule_index: usize,
    pub draft: FilterRule,
    pub stage: PickerStage,
}

/// Payload handed to `PendingMutation::SaveCollection`.
#[derive(Debug, Clone)]
pub(crate) struct CollectionSaveData {
    /// `Some(id)` = update that collection; `None` = create.
    pub editing_id: Option<String>,
    pub name: String,
    /// `"all"` or `"any"`.
    pub match_logic: String,
    /// The full `{"rules": [...]}` envelope.
    pub filter_rules: Value,
    /// The same as it was when the form was opened: what is no different is
    /// not written.
    pub opened: Option<Box<Self>>,
}

#[derive(Clone)]
pub(crate) struct CollectionFormState {
    pub editing_id: Option<String>,
    /// What it held when it was opened to edit a collection.
    pub opened: Option<Box<CollectionSaveData>>,
    pub name: String,
    pub name_cursor: usize,
    /// true = match "all" rules, false = "any".
    pub match_all: bool,
    pub rules: Vec<FilterRule>,
    pub focus: CollectionFormFocus,
    pub picker: Option<RulePicker>,
    /// Validation message shown in the modal footer.
    pub error: Option<String>,
}

impl CollectionFormState {
    pub(crate) fn new_create() -> Self {
        Self {
            editing_id: None,
            opened: None,
            name: String::new(),
            name_cursor: 0,
            match_all: true,
            rules: Vec::new(),
            focus: CollectionFormFocus::Name,
            picker: None,
            error: None,
        }
    }

    /// Seed the form from an existing collection. Fails (refusing the edit)
    /// when the stored rules don't parse — surfacing beats silently dropping
    /// rules the web UI understands.
    pub(crate) fn from_collection(collection: &Collection) -> anyhow::Result<Self> {
        let rules = parse_filter_rules(collection.filter_rules.as_ref())?;
        let mut form = Self {
            editing_id: Some(collection.id.clone()),
            opened: None,
            name_cursor: collection.name.len(),
            name: collection.name.clone(),
            match_all: collection.match_logic.as_deref() != Some("any"),
            rules,
            focus: CollectionFormFocus::Name,
            picker: None,
            error: None,
        };
        form.opened = Some(Box::new(form.save_data()));
        Ok(form)
    }

    // -- Focus cycle ---------------------------------------------------------

    fn focus_order(&self) -> Vec<CollectionFormFocus> {
        let mut order = vec![CollectionFormFocus::Name, CollectionFormFocus::MatchLogic];
        order.extend((0..self.rules.len()).map(CollectionFormFocus::Rule));
        order.extend([
            CollectionFormFocus::AddRule,
            CollectionFormFocus::Save,
            CollectionFormFocus::Cancel,
        ]);
        order
    }

    pub(crate) fn focus_next(&mut self) {
        let order = self.focus_order();
        let pos = order.iter().position(|f| *f == self.focus).unwrap_or(0);
        self.focus = order[(pos + 1) % order.len()];
    }

    pub(crate) fn focus_prev(&mut self) {
        let order = self.focus_order();
        let pos = order.iter().position(|f| *f == self.focus).unwrap_or(0);
        self.focus = order[(pos + order.len() - 1) % order.len()];
    }

    // -- Rule list -----------------------------------------------------------

    /// Append the web's default blank rule and open the picker on it.
    pub(crate) fn add_rule(&mut self) {
        self.rules.push(FilterRule::new_default());
        let index = self.rules.len() - 1;
        self.focus = CollectionFormFocus::Rule(index);
        self.open_picker(index);
    }

    /// Remove the focused rule (no-op for other focuses).
    pub(crate) fn remove_focused_rule(&mut self) {
        if let CollectionFormFocus::Rule(index) = self.focus
            && index < self.rules.len()
        {
            self.rules.remove(index);
            self.focus = if self.rules.is_empty() {
                CollectionFormFocus::AddRule
            } else {
                CollectionFormFocus::Rule(index.min(self.rules.len() - 1))
            };
        }
    }

    /// Open the picker on an existing rule, starting at field selection with
    /// the current field highlighted.
    pub(crate) fn open_picker(&mut self, rule_index: usize) {
        let Some(rule) = self.rules.get(rule_index) else {
            return;
        };
        let field_pos = FilterField::ALL
            .iter()
            .position(|f| *f == rule.field)
            .unwrap_or(0);
        self.picker = Some(RulePicker {
            rule_index,
            draft: rule.clone(),
            stage: PickerStage::Field { index: field_pos },
        });
    }

    // -- Picker transitions --------------------------------------------------

    /// Number of entries in the current list-style picker stage.
    /// `entity_count` is the length of the project/area list the caller
    /// displays for `ValueEntity`; `tag_count` likewise for `ValueTags`.
    pub(crate) fn picker_list_len(&self, entity_count: usize, tag_count: usize) -> usize {
        match self.picker.as_ref().map(|p| &p.stage) {
            Some(PickerStage::Field { .. }) => FilterField::ALL.len(),
            Some(PickerStage::Operator { .. }) => self
                .picker
                .as_ref()
                .map_or(0, |p| p.draft.field.operators().len()),
            Some(PickerStage::Compact { .. }) => self
                .picker
                .as_ref()
                .map_or(0, |p| compact_options(p.draft.field).len()),
            Some(PickerStage::ValueTags { .. }) => tag_count,
            Some(PickerStage::ValueEntity { .. }) => entity_count,
            Some(PickerStage::ValueChoice { .. }) => COMPLETION_CHOICES.len(),
            _ => 0,
        }
    }

    /// Move the highlight in a list-style picker stage.
    pub(crate) fn picker_move(&mut self, delta: i64, entity_count: usize, tag_count: usize) {
        let len = self.picker_list_len(entity_count, tag_count);
        if len == 0 {
            return;
        }
        if let Some(picker) = self.picker.as_mut() {
            let (PickerStage::Field { index }
            | PickerStage::Operator { index }
            | PickerStage::Compact { index }
            | PickerStage::ValueTags { index, .. }
            | PickerStage::ValueEntity { index }
            | PickerStage::ValueChoice { index }) = &mut picker.stage
            else {
                return;
            };
            let next = (*index as i64 + delta).rem_euclid(len as i64);
            #[allow(clippy::cast_sign_loss)] // rem_euclid keeps it in 0..len
            {
                *index = next as usize;
            }
        }
    }

    /// Advance the picker after a selection. `entity_ids` is the id list
    /// backing `ValueEntity` (same order the UI shows); tag selections are
    /// carried in the `ValueTags` stage itself. Returns true when the picker
    /// closed (rule committed).
    pub(crate) fn picker_confirm(&mut self, entity_ids: &[String]) -> bool {
        let Some(mut picker) = self.picker.take() else {
            return false;
        };
        match picker.stage.clone() {
            PickerStage::Field { index } => {
                let field = FilterField::ALL[index.min(FilterField::ALL.len() - 1)];
                if field != picker.draft.field {
                    let operator = field.operators()[0];
                    picker.draft = FilterRule {
                        field,
                        operator: operator.to_string(),
                        value: default_value(field, operator),
                    };
                }
                picker.stage = if field.is_compact() {
                    let current = compact_options(field)
                        .iter()
                        .position(|o| {
                            o.operator == picker.draft.operator
                                && o.value.to_json() == picker.draft.value
                        })
                        .unwrap_or(0);
                    PickerStage::Compact { index: current }
                } else {
                    let current = field
                        .operators()
                        .iter()
                        .position(|o| *o == picker.draft.operator)
                        .unwrap_or(0);
                    PickerStage::Operator { index: current }
                };
                self.picker = Some(picker);
                false
            }
            PickerStage::Operator { index } => {
                let field = picker.draft.field;
                let operators = field.operators();
                let operator = operators[index.min(operators.len() - 1)];
                if operator != picker.draft.operator {
                    picker.draft.operator = operator.to_string();
                    picker.draft.value = default_value(field, operator);
                }
                match Self::value_stage_for(&picker.draft) {
                    Some(stage) => {
                        picker.stage = stage;
                        self.picker = Some(picker);
                        false
                    }
                    None => {
                        // Null-operators carry no value — commit now.
                        picker.draft.value = Value::Null;
                        self.commit_picker(picker);
                        true
                    }
                }
            }
            PickerStage::Compact { index } => {
                let options = compact_options(picker.draft.field);
                if let Some(option) = options.get(index) {
                    picker.draft.operator = option.operator.to_string();
                    picker.draft.value = option.value.to_json();
                }
                self.commit_picker(picker);
                true
            }
            PickerStage::ValueTags { selected, .. } => {
                picker.draft.value = json!(selected);
                self.commit_picker(picker);
                true
            }
            PickerStage::ValueEntity { index } => {
                picker.draft.value = entity_ids
                    .get(index)
                    .map_or(Value::Null, |id| json!(id.clone()));
                self.commit_picker(picker);
                true
            }
            PickerStage::ValueRelative { amount, unit_index } => {
                let amount: i64 = amount.parse().unwrap_or(7);
                let unit = DATE_UNITS[unit_index.min(DATE_UNITS.len() - 1)];
                picker.draft.value = json!({"amount": amount, "unit": unit});
                self.commit_picker(picker);
                true
            }
            PickerStage::ValueDate { text } => {
                picker.draft.value = json!(text);
                self.commit_picker(picker);
                true
            }
            PickerStage::ValueDateRange {
                from,
                to,
                editing_to,
            } => {
                if editing_to {
                    picker.draft.value = json!({"from": from, "to": to});
                    self.commit_picker(picker);
                    true
                } else {
                    picker.stage = PickerStage::ValueDateRange {
                        from,
                        to,
                        editing_to: true,
                    };
                    self.picker = Some(picker);
                    false
                }
            }
            PickerStage::ValueChoice { index } => match COMPLETION_CHOICES.get(index) {
                Some(&status @ ("incomplete" | "complete")) => {
                    picker.draft.value = json!(status);
                    self.commit_picker(picker);
                    true
                }
                // "percentage": enter the number next.
                _ => {
                    picker.stage = PickerStage::ValueNumber {
                        text: percent_text(&picker.draft.value),
                    };
                    self.picker = Some(picker);
                    false
                }
            },
            PickerStage::ValueNumber { text } => {
                let number: i64 = text.parse().unwrap_or(0);
                picker.draft.value = json!(number.clamp(0, 100));
                self.commit_picker(picker);
                true
            }
        }
    }

    fn commit_picker(&mut self, picker: RulePicker) {
        if let Some(slot) = self.rules.get_mut(picker.rule_index) {
            *slot = picker.draft;
        }
    }

    /// The value stage for a field/operator pair, seeded from the draft's
    /// current value. `None` means the pair carries no value (null-ops).
    fn value_stage_for(draft: &FilterRule) -> Option<PickerStage> {
        let operator = draft.operator.as_str();
        if operator == "is_null" || operator == "is_not_null" {
            return None;
        }
        let field = draft.field;
        Some(match field {
            FilterField::Tags => PickerStage::ValueTags {
                index: 0,
                selected: draft
                    .value
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default(),
            },
            FilterField::Project | FilterField::Area => PickerStage::ValueEntity { index: 0 },
            f if f.is_date() => match operator {
                "before" | "after" => PickerStage::ValueDate {
                    text: draft.value.as_str().unwrap_or_default().to_string(),
                },
                "between" => PickerStage::ValueDateRange {
                    from: draft
                        .value
                        .get("from")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    to: draft
                        .value
                        .get("to")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    editing_to: false,
                },
                _ => PickerStage::ValueRelative {
                    amount: draft
                        .value
                        .get("amount")
                        .and_then(Value::as_i64)
                        .unwrap_or(7)
                        .to_string(),
                    unit_index: draft
                        .value
                        .get("unit")
                        .and_then(Value::as_str)
                        .and_then(|u| DATE_UNITS.iter().position(|d| *d == u))
                        .unwrap_or(0),
                },
            },
            FilterField::CompletionStatus => match operator {
                "greater_than" | "less_than" => PickerStage::ValueNumber {
                    text: percent_text(&draft.value),
                },
                _ => PickerStage::ValueChoice {
                    index: match draft.value.as_str() {
                        Some(status) => COMPLETION_CHOICES
                            .iter()
                            .position(|c| *c == status)
                            .unwrap_or(0),
                        None if draft.value.is_number() => COMPLETION_CHOICES.len() - 1,
                        None => 0,
                    },
                },
            },
            // Compact fields never reach the Operator stage.
            _ => return None,
        })
    }

    /// Toggle the highlighted tag in the `ValueTags` stage.
    pub(crate) fn picker_toggle_tag(&mut self, tag_ids: &[String]) {
        if let Some(picker) = self.picker.as_mut()
            && let PickerStage::ValueTags { index, selected } = &mut picker.stage
            && let Some(id) = tag_ids.get(*index)
        {
            if let Some(pos) = selected.iter().position(|s| s == id) {
                selected.remove(pos);
            } else {
                selected.push(id.clone());
            }
        }
    }

    // -- Save ----------------------------------------------------------------

    /// Validate and build the save payload. On failure the error is stored
    /// for the renderer and `None` is returned.
    pub(crate) fn build_save_data(&mut self) -> Option<CollectionSaveData> {
        if self.name.trim().is_empty() {
            self.error = Some("Name is required".to_string());
            self.focus = CollectionFormFocus::Name;
            return None;
        }
        Some(self.save_data())
    }

    fn save_data(&self) -> CollectionSaveData {
        CollectionSaveData {
            editing_id: self.editing_id.clone(),
            name: self.name.trim().to_string(),
            match_logic: if self.match_all { "all" } else { "any" }.to_string(),
            filter_rules: rules_to_filter_rules_json(&self.rules),
            opened: self.opened.clone(),
        }
    }
}

impl crate::app::App {
    /// Open the create-collection modal (Collections view `+`).
    pub(crate) fn open_collection_create_form(&mut self) {
        self.modals.collection_form = Some(CollectionFormState::new_create());
        self.input_mode = crate::app::InputMode::CollectionForm;
    }

    /// Open the edit-collection modal seeded from an existing collection.
    /// Refuses (with a status message) when the stored rules don't parse,
    /// rather than silently dropping them on save.
    pub(crate) fn open_collection_edit_form(&mut self, collection_id: &str) {
        let Some(collection) = self.data.collections.iter().find(|c| c.id == collection_id) else {
            return;
        };
        match CollectionFormState::from_collection(collection) {
            Ok(form) => {
                self.modals.collection_form = Some(form);
                self.input_mode = crate::app::InputMode::CollectionForm;
            }
            Err(e) => {
                self.undo.feedback =
                    Some(format!("Cannot edit collection: unsupported rules ({e})"));
            }
        }
    }

    /// `(ids, labels)` backing the picker's `ValueEntity` stage — projects or
    /// areas depending on the draft rule's field, sorted by name.
    pub(crate) fn collection_picker_entities(&self) -> (Vec<String>, Vec<String>) {
        let field = match self
            .modals
            .collection_form
            .as_ref()
            .and_then(|f| f.picker.as_ref())
        {
            Some(picker) => picker.draft.field,
            None => return (Vec::new(), Vec::new()),
        };
        let mut entries: Vec<(String, String)> = match field {
            FilterField::Project => self
                .data
                .projects
                .iter()
                .map(|p| (p.id.clone(), p.name.clone()))
                .collect(),
            FilterField::Area => self
                .data
                .areas
                .iter()
                .map(|a| (a.id.clone(), a.name.clone()))
                .collect(),
            _ => Vec::new(),
        };
        entries.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
        entries.into_iter().unzip()
    }

    /// `(ids, labels)` backing the picker's `ValueTags` stage, sorted by name.
    pub(crate) fn collection_picker_tags(&self) -> (Vec<String>, Vec<String>) {
        let mut entries: Vec<(String, String)> = self
            .data
            .tags
            .iter()
            .map(|t| (t.id.clone(), t.name.clone()))
            .collect();
        entries.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
        entries.into_iter().unzip()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form_with_rule(rule: FilterRule) -> CollectionFormState {
        let mut form = CollectionFormState::new_create();
        form.rules.push(rule);
        form
    }

    #[test]
    fn focus_cycles_through_rules_and_buttons() {
        let mut form = form_with_rule(FilterRule::new_default());
        assert_eq!(form.focus, CollectionFormFocus::Name);
        form.focus_next();
        assert_eq!(form.focus, CollectionFormFocus::MatchLogic);
        form.focus_next();
        assert_eq!(form.focus, CollectionFormFocus::Rule(0));
        form.focus_next();
        assert_eq!(form.focus, CollectionFormFocus::AddRule);
        form.focus_next();
        assert_eq!(form.focus, CollectionFormFocus::Save);
        form.focus_next();
        assert_eq!(form.focus, CollectionFormFocus::Cancel);
        form.focus_next();
        assert_eq!(form.focus, CollectionFormFocus::Name);
        form.focus_prev();
        assert_eq!(form.focus, CollectionFormFocus::Cancel);
    }

    #[test]
    fn add_rule_appends_web_default_and_opens_picker() {
        let mut form = CollectionFormState::new_create();
        form.add_rule();
        assert_eq!(form.rules.len(), 1);
        assert_eq!(
            form.rules[0].to_json(),
            json!({"field": "tags", "operator": "contains_any", "value": []})
        );
        assert!(matches!(
            form.picker.as_ref().unwrap().stage,
            PickerStage::Field { .. }
        ));
    }

    #[test]
    fn field_change_resets_operator_and_value_to_defaults() {
        let mut form = form_with_rule(FilterRule::new_default());
        form.open_picker(0);
        // Select "due_date" (position in FilterField::ALL).
        let due_pos = FilterField::ALL
            .iter()
            .position(|f| *f == FilterField::DueDate)
            .unwrap();
        if let Some(p) = form.picker.as_mut() {
            p.stage = PickerStage::Field { index: due_pos };
        }
        assert!(!form.picker_confirm(&[]), "advances to operator stage");
        let picker = form.picker.as_ref().unwrap();
        assert_eq!(picker.draft.field, FilterField::DueDate);
        assert_eq!(picker.draft.operator, "in_last");
        assert_eq!(picker.draft.value, json!({"amount": 7, "unit": "days"}));
    }

    #[test]
    fn compact_field_skips_operator_stage_and_commits_pair() {
        let mut form = form_with_rule(FilterRule::new_default());
        form.open_picker(0);
        let flagged_pos = FilterField::ALL
            .iter()
            .position(|f| *f == FilterField::Flagged)
            .unwrap();
        if let Some(p) = form.picker.as_mut() {
            p.stage = PickerStage::Field { index: flagged_pos };
        }
        assert!(!form.picker_confirm(&[]));
        assert!(matches!(
            form.picker.as_ref().unwrap().stage,
            PickerStage::Compact { .. }
        ));

        // Pick "is not flagged" (index 1) and commit.
        form.picker_move(1, 0, 0);
        assert!(form.picker_confirm(&[]));
        assert_eq!(
            form.rules[0].to_json(),
            json!({"field": "flagged", "operator": "equals", "value": false})
        );
    }

    #[test]
    fn null_operator_commits_without_value_stage() {
        let mut form = form_with_rule(FilterRule {
            field: FilterField::Project,
            operator: "equals".to_string(),
            value: Value::Null,
        });
        form.open_picker(0);
        assert!(!form.picker_confirm(&[]), "field stage → operator");
        // Operators for project: equals, not_equals, is_null, is_not_null.
        form.picker_move(2, 0, 0);
        assert!(form.picker_confirm(&[]), "is_null commits immediately");
        assert_eq!(
            form.rules[0].to_json(),
            json!({"field": "project", "operator": "is_null", "value": null})
        );
    }

    #[test]
    fn tags_value_stage_toggles_and_commits_ids() {
        let tag_ids = vec!["t1".to_string(), "t2".to_string(), "t3".to_string()];
        let mut form = form_with_rule(FilterRule::new_default());
        form.open_picker(0);
        assert!(!form.picker_confirm(&[]), "field → operator");
        assert!(!form.picker_confirm(&[]), "operator → tags value");
        assert!(matches!(
            form.picker.as_ref().unwrap().stage,
            PickerStage::ValueTags { .. }
        ));

        form.picker_toggle_tag(&tag_ids); // t1
        form.picker_move(2, 0, tag_ids.len());
        form.picker_toggle_tag(&tag_ids); // t3
        assert!(form.picker_confirm(&[]));
        assert_eq!(
            form.rules[0].to_json(),
            json!({"field": "tags", "operator": "contains_any", "value": ["t1", "t3"]})
        );
    }

    #[test]
    fn completion_equals_offers_a_percentage_like_web() {
        let rule = |value| FilterRule {
            field: FilterField::CompletionStatus,
            operator: "equals".to_string(),
            value,
        };
        // Operator stage → value stage, keeping the stored value.
        let reopen = |form: &mut CollectionFormState| {
            form.open_picker(0);
            if let Some(p) = form.picker.as_mut() {
                p.stage = PickerStage::Operator { index: 0 };
            }
            assert!(!form.picker_confirm(&[]));
        };

        let mut form = form_with_rule(rule(json!("incomplete")));
        reopen(&mut form);
        if let Some(p) = form.picker.as_mut() {
            p.stage = PickerStage::ValueChoice { index: 2 };
        }
        assert!(!form.picker_confirm(&[]), "percentage asks for the number");
        assert!(matches!(
            &form.picker.as_ref().unwrap().stage,
            PickerStage::ValueNumber { text } if text == "0"
        ));
        if let Some(p) = form.picker.as_mut() {
            p.stage = PickerStage::ValueNumber {
                text: "40".to_string(),
            };
        }
        assert!(form.picker_confirm(&[]));
        assert_eq!(form.rules[0].to_json()["value"], json!(40));

        // A stored percent reopens on "percentage", seeded with its number.
        let mut form = form_with_rule(rule(json!(62.6)));
        reopen(&mut form);
        assert!(matches!(
            form.picker.as_ref().unwrap().stage,
            PickerStage::ValueChoice { index: 2 }
        ));
        assert!(!form.picker_confirm(&[]));
        assert!(form.picker_confirm(&[]));
        assert_eq!(form.rules[0].to_json()["value"], json!(63));

        let mut form = form_with_rule(rule(json!("complete")));
        reopen(&mut form);
        assert!(matches!(
            form.picker.as_ref().unwrap().stage,
            PickerStage::ValueChoice { index: 1 }
        ));
        assert!(form.picker_confirm(&[]));
        assert_eq!(form.rules[0].to_json()["value"], json!("complete"));
    }

    #[test]
    fn relative_date_and_between_stages_commit_expected_shapes() {
        let mut form = form_with_rule(FilterRule {
            field: FilterField::DueDate,
            operator: "in_next".to_string(),
            value: json!({"amount": 7, "unit": "days"}),
        });
        form.open_picker(0);
        if let Some(p) = form.picker.as_mut() {
            p.stage = PickerStage::ValueRelative {
                amount: "14".to_string(),
                unit_index: 1,
            };
        }
        assert!(form.picker_confirm(&[]));
        assert_eq!(
            form.rules[0].to_json(),
            json!({"field": "due_date", "operator": "in_next",
                   "value": {"amount": 14, "unit": "weeks"}})
        );

        let mut form = form_with_rule(FilterRule {
            field: FilterField::CreatedAt,
            operator: "between".to_string(),
            value: json!({"from": "", "to": ""}),
        });
        form.open_picker(0);
        if let Some(p) = form.picker.as_mut() {
            p.stage = PickerStage::ValueDateRange {
                from: "2026-01-01".to_string(),
                to: "2026-02-01".to_string(),
                editing_to: false,
            };
        }
        assert!(!form.picker_confirm(&[]), "first Enter moves to 'to'");
        assert!(form.picker_confirm(&[]), "second Enter commits");
        assert_eq!(
            form.rules[0].to_json(),
            json!({"field": "created_at", "operator": "between",
                   "value": {"from": "2026-01-01", "to": "2026-02-01"}})
        );
    }

    #[test]
    fn remove_focused_rule_adjusts_focus() {
        let mut form = form_with_rule(FilterRule::new_default());
        form.rules.push(FilterRule::new_default());
        form.focus = CollectionFormFocus::Rule(1);
        form.remove_focused_rule();
        assert_eq!(form.rules.len(), 1);
        assert_eq!(form.focus, CollectionFormFocus::Rule(0));
        form.remove_focused_rule();
        assert!(form.rules.is_empty());
        assert_eq!(form.focus, CollectionFormFocus::AddRule);
    }

    #[test]
    fn build_save_data_requires_name_and_serialises_rules() {
        let mut form = form_with_rule(FilterRule::new_default());
        assert!(form.build_save_data().is_none());
        assert!(form.error.is_some());

        form.name = "My Collection".to_string();
        form.match_all = false;
        let data = form.build_save_data().expect("valid form saves");
        assert_eq!(data.name, "My Collection");
        assert_eq!(data.match_logic, "any");
        assert_eq!(
            data.filter_rules,
            json!({"rules": [{"field": "tags", "operator": "contains_any", "value": []}]})
        );
        assert!(data.editing_id.is_none());
    }

    #[test]
    fn from_collection_seeds_form_and_rejects_malformed_rules() {
        let collection: Collection = serde_json::from_value(json!({
            "id": "c1",
            "name": "Errands",
            "matchLogic": "any",
            "filterRules": {"rules": [
                {"field": "flagged", "operator": "equals", "value": true}
            ]}
        }))
        .unwrap();
        let form = CollectionFormState::from_collection(&collection).unwrap();
        assert_eq!(form.editing_id.as_deref(), Some("c1"));
        assert_eq!(form.name, "Errands");
        assert!(!form.match_all);
        assert_eq!(form.rules.len(), 1);

        let bad: Collection = serde_json::from_value(json!({
            "id": "c2",
            "name": "Broken",
            "filterRules": {"rules": [{"field": "nope", "operator": "equals", "value": 1}]}
        }))
        .unwrap();
        assert!(CollectionFormState::from_collection(&bad).is_err());
    }
}

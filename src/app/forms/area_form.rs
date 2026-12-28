//! State for the area edit form (`InputMode::AreaForm`, `area-notes`): a name
//! line and a multi-line notes editor, mirroring the project form's two
//! leading fields. `input/form_keys/area_form.rs` maps keys onto it and
//! `rendering/modals/area_form.rs` draws it.

use edtui::{EditorEventHandler, EditorState};

use crate::app::forms::project_form::LineField;
use crate::core::commands::AreaEditPatch;
use crate::models::Area;

/// Focusable fields, in Tab order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AreaFormField {
    Name,
    Notes,
}

#[derive(Clone)]
pub(crate) struct AreaFormState {
    pub area_id: String,
    /// What it held when it was opened.
    pub opened: Option<AreaEditPatch>,
    pub field: AreaFormField,
    pub name: LineField,
    pub notes_state: EditorState,
    pub notes_handler: EditorEventHandler,
    /// Set by a refused save (blank name).
    pub error: Option<(AreaFormField, String)>,
}

impl AreaFormState {
    pub(crate) fn from_area(area: &Area) -> Self {
        let mut form = Self {
            area_id: area.id.clone(),
            opened: None,
            field: AreaFormField::Name,
            name: LineField::new(area.name.clone()),
            notes_state: EditorState::new(edtui::Lines::from(
                area.notes.as_deref().unwrap_or_default(),
            )),
            notes_handler: EditorEventHandler::default(),
            error: None,
        };
        form.opened = form.to_patch().ok();
        form
    }

    /// Two fields, so next and previous are the same move.
    pub(crate) fn toggle_field(&mut self) {
        self.field = match self.field {
            AreaFormField::Name => AreaFormField::Notes,
            AreaFormField::Notes => AreaFormField::Name,
        };
    }

    pub(crate) fn notes_text(&self) -> String {
        self.notes_state.lines.flatten(&Some('\n')).iter().collect()
    }

    /// The patch to save, or the field to fix and why.
    pub(crate) fn to_patch(&self) -> Result<AreaEditPatch, (AreaFormField, String)> {
        let name = self.name.text.trim();
        if name.is_empty() {
            return Err((AreaFormField::Name, "Name can't be empty".to_string()));
        }
        Ok(AreaEditPatch {
            name: name.to_string(),
            notes: Some(self.notes_text()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_name_is_refused_and_notes_round_trip() {
        let area = Area {
            id: "a1".to_string(),
            name: "Work".to_string(),
            notes: Some("line one\nline two".to_string()),
            ..Area::default()
        };
        let mut form = AreaFormState::from_area(&area);
        let patch = form.to_patch().unwrap();
        assert_eq!(patch.notes.as_deref(), Some("line one\nline two"));
        form.name = LineField::new("  ".to_string());
        assert_eq!(form.to_patch().unwrap_err().0, AreaFormField::Name);
    }
}

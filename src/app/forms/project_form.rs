//! State for the project edit form (`InputMode::ProjectForm`, openspec
//! `add-cli-project-area-edit`): name, notes, start, due, flag, review interval
//! and area. Transitions and the save-time parse are pure so they are unit
//! tested without a terminal; `input/project_form.rs` maps keys onto them and
//! `rendering/modals/project_form.rs` draws the same state.

use chrono::NaiveDate;
use edtui::{EditorEventHandler, EditorState};

use crate::app::display::text_cursor::{
    delete_char_before, insert_str_at, next_char_boundary, prev_char_boundary,
};
use crate::core::commands::{ProjectEditPatch, project_date_part};
use crate::core::nl_date::{self, DateInput};
use crate::models::{Area, Project};

/// Focusable fields, in Tab order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProjectFormField {
    Name,
    Notes,
    Start,
    Due,
    Flagged,
    Someday,
    Review,
    Area,
}

const FIELD_ORDER: [ProjectFormField; 8] = [
    ProjectFormField::Name,
    ProjectFormField::Notes,
    ProjectFormField::Start,
    ProjectFormField::Due,
    ProjectFormField::Flagged,
    ProjectFormField::Someday,
    ProjectFormField::Review,
    ProjectFormField::Area,
];

/// A single-line text field; `cursor` is a byte offset on a char boundary.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LineField {
    pub text: String,
    pub cursor: usize,
}

impl LineField {
    pub(crate) fn new(text: String) -> Self {
        let cursor = text.len();
        Self { text, cursor }
    }

    pub(crate) fn insert(&mut self, c: char) {
        self.cursor = insert_str_at(&mut self.text, self.cursor, c.encode_utf8(&mut [0; 4]));
    }

    /// Insert a whole string at the cursor (a paste, `app::input::paste`).
    pub(crate) fn insert_str(&mut self, text: &str) {
        self.cursor = insert_str_at(&mut self.text, self.cursor, text);
    }

    pub(crate) fn backspace(&mut self) {
        self.cursor = delete_char_before(&mut self.text, self.cursor);
    }

    pub(crate) const fn left(&mut self) {
        self.cursor = prev_char_boundary(self.text.as_str(), self.cursor);
    }

    pub(crate) const fn right(&mut self) {
        self.cursor = next_char_boundary(self.text.as_str(), self.cursor);
    }

    pub(crate) const fn home(&mut self) {
        self.cursor = 0;
    }

    pub(crate) const fn end(&mut self) {
        self.cursor = self.text.len();
    }
}

#[derive(Clone)]
pub(crate) struct ProjectFormState {
    pub project_id: String,
    /// What it held when it was opened.
    pub opened: Option<ProjectEditPatch>,
    pub field: ProjectFormField,
    pub name: LineField,
    pub notes_state: EditorState,
    pub notes_handler: EditorEventHandler,
    pub start: LineField,
    pub due: LineField,
    pub flagged: bool,
    pub someday: bool,
    pub review: LineField,
    /// `(area id, label)`; the first entry is "No area".
    pub areas: Vec<(Option<String>, String)>,
    pub area_index: usize,
    /// The field a refused save pointed at, with the reason.
    pub error: Option<(ProjectFormField, String)>,
}

impl ProjectFormState {
    pub(crate) fn from_project(project: &Project, areas: &[Area]) -> Self {
        let mut options = vec![(None, "No area".to_string())];
        options.extend(areas.iter().map(|a| (Some(a.id.clone()), a.name.clone())));
        let area_index = options
            .iter()
            .position(|(id, _)| *id == project.area_id)
            .unwrap_or(0);
        let mut form = Self {
            project_id: project.id.clone(),
            opened: None,
            field: ProjectFormField::Name,
            name: LineField::new(project.name.clone()),
            notes_state: EditorState::new(edtui::Lines::from(
                project.notes.as_deref().unwrap_or_default(),
            )),
            notes_handler: EditorEventHandler::default(),
            start: LineField::new(
                project_date_part(project.start_date.as_deref()).unwrap_or_default(),
            ),
            due: LineField::new(project_date_part(project.due_date.as_deref()).unwrap_or_default()),
            flagged: project.is_flagged,
            someday: project.is_someday_maybe,
            review: LineField::new(project.review_interval.unwrap_or(14).to_string()),
            areas: options,
            area_index,
            error: None,
        };
        // The dates are absolute here, so any day will do.
        form.opened = form.to_patch(NaiveDate::default()).ok();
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
            ProjectFormField::Name => Some(&mut self.name),
            ProjectFormField::Start => Some(&mut self.start),
            ProjectFormField::Due => Some(&mut self.due),
            ProjectFormField::Review => Some(&mut self.review),
            ProjectFormField::Notes
            | ProjectFormField::Flagged
            | ProjectFormField::Someday
            | ProjectFormField::Area => None,
        }
    }

    /// Flips Someday. Turning it on blanks the start field, which is what
    /// saving will do anyway (a Someday project has no start date).
    pub(crate) fn toggle_someday(&mut self) {
        self.someday = !self.someday;
        if self.someday {
            self.start = LineField::default();
        }
    }

    pub(crate) fn select_area(&mut self, down: bool) {
        let last = self.areas.len().saturating_sub(1);
        self.area_index = if down {
            (self.area_index + 1).min(last)
        } else {
            self.area_index.saturating_sub(1)
        };
    }

    pub(crate) fn notes_text(&self) -> String {
        self.notes_state.lines.flatten(&Some('\n')).iter().collect()
    }

    /// The patch to save, or the field to fix and why.
    pub(crate) fn to_patch(
        &self,
        today: NaiveDate,
    ) -> Result<ProjectEditPatch, (ProjectFormField, String)> {
        let name = self.name.text.trim();
        if name.is_empty() {
            return Err((ProjectFormField::Name, "Name can't be empty".to_string()));
        }
        let start_date = date_field(&self.start.text, today).ok_or_else(|| {
            (
                ProjectFormField::Start,
                format!("Start: can't read \"{}\"", self.start.text),
            )
        })?;
        let due_date = date_field(&self.due.text, today).ok_or_else(|| {
            (
                ProjectFormField::Due,
                format!("Due: can't read \"{}\"", self.due.text),
            )
        })?;
        let review_interval = parse_review_interval(&self.review.text).ok_or_else(|| {
            (
                ProjectFormField::Review,
                format!(
                    "Review every: \"{}\" isn't 1–3650 days (14, 2w, 1m)",
                    self.review.text
                ),
            )
        })?;
        Ok(ProjectEditPatch {
            name: name.to_string(),
            notes: Some(self.notes_text()),
            is_flagged: self.flagged,
            is_someday_maybe: self.someday,
            start_date,
            due_date,
            review_interval: Some(review_interval),
            area_id: self
                .areas
                .get(self.area_index)
                .and_then(|(id, _)| id.clone()),
        })
    }
}

/// `Some(None)` for blank, `Some(Some(iso))` when read, `None` when unreadable.
fn date_field(text: &str, today: NaiveDate) -> Option<Option<String>> {
    match nl_date::interpret(text, today) {
        DateInput::Empty => Some(None),
        DateInput::Resolved(date) => Some(Some(nl_date::to_iso(date))),
        DateInput::Unparsed => None,
    }
}

/// Days from `14`, `14d`, `2w`, `1m` (30 days, as the web), with optional
/// spelled units (`2 weeks`). Accepts 1..=3650.
pub(in crate::app) fn parse_review_interval(text: &str) -> Option<i32> {
    let text = text.trim().to_lowercase();
    let digits_end = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    let amount: i32 = text[..digits_end].parse().ok()?;
    let days_per = match text[digits_end..].trim() {
        "" | "d" | "day" | "days" => 1,
        "w" | "wk" | "week" | "weeks" => 7,
        "m" | "mo" | "month" | "months" => 30,
        _ => return None,
    };
    let days = amount.checked_mul(days_per)?;
    (1..=3650).contains(&days).then_some(days)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 10, 13).unwrap()
    }

    fn project() -> Project {
        Project {
            id: "p1".to_string(),
            name: "Website".to_string(),
            area_id: Some("a2".to_string()),
            notes: Some("Phase 1\nPhase 2".to_string()),
            due_date: Some("2026-11-07T00:00:00+00:00".to_string()),
            review_interval: Some(7),
            is_flagged: true,
            ..Project::default()
        }
    }

    fn areas() -> Vec<Area> {
        ["a1", "a2"]
            .iter()
            .map(|id| Area {
                id: (*id).to_string(),
                name: id.to_uppercase(),
                ..Area::default()
            })
            .collect()
    }

    #[test]
    fn opens_seeded_from_the_project() {
        let form = ProjectFormState::from_project(&project(), &areas());
        assert_eq!(form.name.text, "Website");
        assert_eq!(form.notes_text(), "Phase 1\nPhase 2");
        assert_eq!(form.due.text, "2026-11-07");
        assert_eq!(form.start.text, "");
        assert_eq!(form.review.text, "7");
        assert!(form.flagged);
        assert_eq!(form.areas[form.area_index].0.as_deref(), Some("a2"));
    }

    #[test]
    fn unchanged_form_round_trips_to_the_same_values() {
        let patch = ProjectFormState::from_project(&project(), &areas())
            .to_patch(today())
            .unwrap();
        assert_eq!(patch.name, "Website");
        assert_eq!(patch.due_date.as_deref(), Some("2026-11-07"));
        assert_eq!(patch.start_date, None);
        assert_eq!(patch.review_interval, Some(7));
        assert_eq!(patch.area_id.as_deref(), Some("a2"));
    }

    #[test]
    fn natural_language_dates_resolve_and_blank_clears() {
        let mut form = ProjectFormState::from_project(&project(), &areas());
        form.start = LineField::new("tomorrow".to_string());
        form.due = LineField::default();
        let patch = form.to_patch(today()).unwrap();
        assert_eq!(patch.start_date.as_deref(), Some("2026-10-14"));
        assert_eq!(patch.due_date, None);
    }

    #[test]
    fn bad_input_names_the_field() {
        let mut form = ProjectFormState::from_project(&project(), &areas());
        form.name = LineField::new("  ".to_string());
        assert_eq!(
            form.to_patch(today()).unwrap_err().0,
            ProjectFormField::Name
        );

        let mut form = ProjectFormState::from_project(&project(), &areas());
        form.due = LineField::new("blursday".to_string());
        assert_eq!(form.to_patch(today()).unwrap_err().0, ProjectFormField::Due);

        let mut form = ProjectFormState::from_project(&project(), &areas());
        form.review = LineField::new("0".to_string());
        assert_eq!(
            form.to_patch(today()).unwrap_err().0,
            ProjectFormField::Review
        );
    }

    #[test]
    fn review_interval_units() {
        assert_eq!(parse_review_interval("14"), Some(14));
        assert_eq!(parse_review_interval("14d"), Some(14));
        assert_eq!(parse_review_interval(" 2w "), Some(14));
        assert_eq!(parse_review_interval("2 weeks"), Some(14));
        assert_eq!(parse_review_interval("1m"), Some(30));
        assert_eq!(parse_review_interval("0"), None);
        assert_eq!(parse_review_interval("w"), None);
        assert_eq!(parse_review_interval("2y"), None);
        assert_eq!(parse_review_interval("9999999999"), None);
        assert_eq!(parse_review_interval("3651"), None);
    }

    #[test]
    fn someday_toggle_seeds_saves_and_blanks_start() {
        let mut p = project();
        p.start_date = Some("2026-11-01".to_string());
        let mut form = ProjectFormState::from_project(&p, &areas());
        assert!(!form.someday);
        form.toggle_someday();
        assert!(form.someday);
        assert_eq!(form.start.text, "");
        assert!(form.to_patch(today()).unwrap().is_someday_maybe);
        form.toggle_someday();
        assert!(!form.to_patch(today()).unwrap().is_someday_maybe);
    }

    #[test]
    fn tab_cycles_and_area_selection_clamps() {
        let mut form = ProjectFormState::from_project(&project(), &areas());
        form.prev_field();
        assert_eq!(form.field, ProjectFormField::Area);
        form.next_field();
        assert_eq!(form.field, ProjectFormField::Name);
        form.select_area(true);
        form.select_area(true);
        assert_eq!(form.area_index, 2);
        form.area_index = 0;
        form.select_area(false);
        assert_eq!(form.area_index, 0);
    }

    #[test]
    fn line_field_edits_multibyte_text() {
        let mut field = LineField::new("Café".to_string());
        field.backspace();
        field.insert('é');
        field.left();
        field.insert('x');
        assert_eq!(field.text, "Cafxé");
        field.home();
        field.right();
        assert_eq!(field.cursor, 1);
        field.end();
        assert_eq!(field.cursor, field.text.len());
    }
}

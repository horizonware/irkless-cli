//! Project and area edits from the project form and the area rename
//! (openspec `add-cli-project-area-edit`). Notes, flag and dates are web-edited
//! fields the CLI sends only when it changed them, so each edit marks
//! `Project.edits` for exactly the fields whose value changed.

use chrono::{DateTime, Duration, TimeZone, Utc};

use super::ChangeSet;
use super::form_edit::{FormPatch, keep_untouched};
use crate::core::month::is_storable;
use crate::models::{Area, Project};

/// The project form's values on save. Dates are `YYYY-MM-DD`; `None` clears.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectEditPatch {
    pub name: String,
    pub notes: Option<String>,
    pub is_flagged: bool,
    pub is_someday_maybe: bool,
    pub start_date: Option<String>,
    pub due_date: Option<String>,
    /// `None`: never set, and stays so.
    pub review_interval: Option<i32>,
    pub area_id: Option<String>,
}

impl FormPatch for ProjectEditPatch {
    type Row = Project;

    fn of(project: &Project) -> Self {
        Self {
            name: project.name.clone(),
            notes: project.notes.clone(),
            is_flagged: project.is_flagged,
            is_someday_maybe: project.is_someday_maybe,
            start_date: date_part(project.start_date.as_deref()),
            due_date: date_part(project.due_date.as_deref()),
            review_interval: project.review_interval,
            area_id: project.area_id.clone(),
        }
    }

    fn keep_untouched(&mut self, opened: &Self, now: Self) {
        keep_untouched!(self, opened, now: name, notes, is_flagged, is_someday_maybe, start_date,
            due_date, review_interval, area_id);
    }
}

/// Applies the form to the project. An unchanged form writes nothing.
pub(crate) fn edit_project(
    projects: &mut [Project],
    areas: &[Area],
    project_id: &str,
    patch: ProjectEditPatch,
    now: DateTime<Utc>,
) -> ChangeSet {
    let mut changes = ChangeSet::default();
    let Some(project) = projects.iter_mut().find(|p| p.id == project_id) else {
        return changes;
    };
    let before = project.clone();

    project.name = patch.name;
    project.notes = patch.notes.filter(|n| !n.trim().is_empty());
    project.is_flagged = patch.is_flagged;
    project.is_someday_maybe = patch.is_someday_maybe;
    // Putting a project in Someday also clears its start date (web parity);
    // taking it out leaves the dates alone.
    let start_date = if patch.is_someday_maybe && !before.is_someday_maybe {
        None
    } else {
        patch.start_date
    };
    // Compare by date part: the API may have returned a date-time.
    if date_part(project.start_date.as_deref()) != start_date {
        project.start_date = start_date;
    }
    if date_part(project.due_date.as_deref()) != patch.due_date {
        project.due_date = patch.due_date;
    }
    if let Some(interval) = patch.review_interval
        && project.review_interval != Some(interval)
    {
        project.review_interval = Some(interval);
        project.next_review_date = project
            .last_reviewed_at
            .as_deref()
            .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
            .and_then(|at| next_review_date(at, interval));
    }
    if project.area_id != patch.area_id {
        // Area changes never write rank (lexorank rule 8).
        project.area_name = patch
            .area_id
            .as_deref()
            .and_then(|id| areas.iter().find(|a| a.id == id))
            .map(|a| a.name.clone());
        project.area_id = patch.area_id;
    }

    if project_fields_equal(&before, project) {
        return changes;
    }
    let mut edits = project.edits;
    edits.mark_changed(&before, project);
    project.edits = edits;
    project.updated_at = Some(now.to_rfc3339());
    changes.updated_project(project);
    changes
}

/// The area form's values on save. `notes: None` (or blank) clears the notes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AreaEditPatch {
    pub name: String,
    pub notes: Option<String>,
}

impl FormPatch for AreaEditPatch {
    type Row = Area;

    fn of(area: &Area) -> Self {
        Self {
            name: area.name.clone(),
            notes: area.notes.clone(),
        }
    }

    fn keep_untouched(&mut self, opened: &Self, now: Self) {
        keep_untouched!(self, opened, now: name, notes);
    }
}

/// Applies the area form. A blank name or an unchanged form writes nothing.
pub(crate) fn edit_area(
    areas: &mut [Area],
    area_id: &str,
    patch: AreaEditPatch,
    now: DateTime<Utc>,
) -> ChangeSet {
    let mut changes = ChangeSet::default();
    let name = patch.name.trim();
    if name.is_empty() {
        return changes;
    }
    let Some(area) = areas.iter_mut().find(|a| a.id == area_id) else {
        return changes;
    };
    let has_text = |n: &Option<String>| n.as_deref().is_some_and(|n| !n.trim().is_empty());
    // A clear is stored and sent as "": the server's area update ignores a
    // null `notes` (AreaProcessor keeps the old value), so null would
    // never clear and the next pull would bring the notes back. Blank notes
    // that were already blank stay as they were.
    let notes = if has_text(&patch.notes) {
        patch.notes
    } else if has_text(&area.notes) {
        Some(String::new())
    } else {
        area.notes.clone()
    };
    if area.name != name || area.notes != notes {
        area.name = name.to_string();
        area.notes = notes;
        area.updated_at = Some(now.to_rfc3339());
        changes.updated_area(area);
    }
    changes
}

/// `YYYY-MM-DD` of a stored date or date-time (projects and tasks).
pub(crate) fn date_part(value: Option<&str>) -> Option<String> {
    value.map(|v| v.get(..10).unwrap_or(v).to_string())
}

/// `interval` days after `reviewed`, or `None` when that is past any date the
/// app stores.
pub(super) fn next_review_date<Tz: TimeZone>(
    reviewed: DateTime<Tz>,
    interval: i32,
) -> Option<String>
where
    Tz::Offset: std::fmt::Display,
{
    reviewed
        .checked_add_signed(Duration::days(i64::from(interval)))
        .filter(|next| is_storable(next.date_naive()))
        .map(|next| next.to_rfc3339())
}

fn project_fields_equal(a: &Project, b: &Project) -> bool {
    a.name == b.name
        && a.notes == b.notes
        && a.is_flagged == b.is_flagged
        && a.is_someday_maybe == b.is_someday_maybe
        && a.start_date == b.start_date
        && a.due_date == b.due_date
        && a.review_interval == b.review_interval
        && a.area_id == b.area_id
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::commands::tests::project;
    use crate::models::ProjectEdits;

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-10-13T09:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn area(id: &str, name: &str) -> Area {
        Area {
            id: id.to_string(),
            name: name.to_string(),
            ..Area::default()
        }
    }

    fn patch_of(p: &Project) -> ProjectEditPatch {
        ProjectEditPatch {
            name: p.name.clone(),
            notes: p.notes.clone(),
            is_flagged: p.is_flagged,
            is_someday_maybe: p.is_someday_maybe,
            start_date: date_part(p.start_date.as_deref()),
            due_date: date_part(p.due_date.as_deref()),
            review_interval: p.review_interval.or(Some(14)),
            area_id: p.area_id.clone(),
        }
    }

    fn web_project() -> Project {
        Project {
            notes: Some("Phase 1".to_string()),
            due_date: Some("2026-11-07T00:00:00+00:00".to_string()),
            review_interval: Some(14),
            ..project("p1", Some("a1"))
        }
    }

    #[test]
    fn unchanged_form_writes_nothing() {
        let mut projects = vec![web_project()];
        let patch = patch_of(&projects[0]);
        let changes = edit_project(&mut projects, &[], "p1", patch, now());
        assert!(
            changes.updated_projects.is_empty(),
            "date-time vs date is no change"
        );
        assert!(projects[0].edits.is_empty());
    }

    #[test]
    fn marks_only_the_changed_web_fields() {
        let mut projects = vec![web_project()];
        let mut patch = patch_of(&projects[0]);
        patch.is_flagged = true;
        patch.due_date = None;
        patch.name = "Website".to_string();
        let changes = edit_project(&mut projects, &[], "p1", patch, now());
        let edited = &changes.updated_projects[0];
        assert_eq!(edited.name, "Website");
        assert_eq!(edited.due_date, None);
        assert_eq!(
            edited.edits,
            ProjectEdits {
                flag: true,
                due: true,
                ..ProjectEdits::default()
            }
        );
    }

    #[test]
    fn someday_on_clears_start_in_one_changeset_and_marks_both() {
        let mut projects = vec![Project {
            start_date: Some("2026-11-01T00:00:00+00:00".to_string()),
            ..web_project()
        }];
        let mut patch = patch_of(&projects[0]);
        patch.is_someday_maybe = true;
        let changes = edit_project(&mut projects, &[], "p1", patch, now());
        assert_eq!(changes.updated_projects.len(), 1);
        let edited = &changes.updated_projects[0];
        assert!(edited.is_someday_maybe);
        assert_eq!(edited.start_date, None);
        assert_eq!(
            edited.edits,
            ProjectEdits {
                someday: true,
                start: true,
                ..ProjectEdits::default()
            }
        );
    }

    #[test]
    fn someday_off_leaves_dates_alone() {
        let mut projects = vec![Project {
            is_someday_maybe: true,
            due_date: Some("2026-11-07".to_string()),
            ..web_project()
        }];
        let mut patch = patch_of(&projects[0]);
        patch.is_someday_maybe = false;
        let changes = edit_project(&mut projects, &[], "p1", patch, now());
        let edited = &changes.updated_projects[0];
        assert!(!edited.is_someday_maybe);
        assert_eq!(edited.due_date.as_deref(), Some("2026-11-07"));
        assert_eq!(
            edited.edits,
            ProjectEdits {
                someday: true,
                ..ProjectEdits::default()
            }
        );
    }

    #[test]
    fn someday_already_on_keeps_a_start_the_user_sets() {
        let mut projects = vec![Project {
            is_someday_maybe: true,
            ..web_project()
        }];
        let mut patch = patch_of(&projects[0]);
        patch.start_date = Some("2026-12-01".to_string());
        let changes = edit_project(&mut projects, &[], "p1", patch, now());
        assert_eq!(
            changes.updated_projects[0].start_date.as_deref(),
            Some("2026-12-01")
        );
        assert!(!changes.updated_projects[0].edits.someday);
    }

    #[test]
    fn earlier_unpushed_edits_stay_marked() {
        let mut projects = vec![Project {
            edits: ProjectEdits {
                notes: true,
                ..ProjectEdits::default()
            },
            ..web_project()
        }];
        let mut patch = patch_of(&projects[0]);
        patch.is_flagged = true;
        let changes = edit_project(&mut projects, &[], "p1", patch, now());
        let edits = changes.updated_projects[0].edits;
        assert!(edits.notes && edits.flag);
    }

    #[test]
    fn blank_notes_clear() {
        let mut projects = vec![web_project()];
        let mut patch = patch_of(&projects[0]);
        patch.notes = Some("  \n".to_string());
        let changes = edit_project(&mut projects, &[], "p1", patch, now());
        assert_eq!(changes.updated_projects[0].notes, None);
        assert!(changes.updated_projects[0].edits.notes);
    }

    #[test]
    fn area_change_keeps_rank_and_names_the_area() {
        let mut projects = vec![Project {
            order: Some("0|hz".to_string()),
            ..web_project()
        }];
        let mut patch = patch_of(&projects[0]);
        patch.area_id = Some("a2".to_string());
        let areas = [area("a1", "Home"), area("a2", "Work")];
        let changes = edit_project(&mut projects, &areas, "p1", patch, now());
        let edited = &changes.updated_projects[0];
        assert_eq!(edited.area_id.as_deref(), Some("a2"));
        assert_eq!(edited.area_name.as_deref(), Some("Work"));
        assert_eq!(edited.order.as_deref(), Some("0|hz"));
        assert!(edited.edits.is_empty(), "area is a whole-row field");
    }

    #[test]
    fn review_interval_moves_the_next_review_date() {
        let mut projects = vec![Project {
            last_reviewed_at: Some("2026-10-01T09:00:00+00:00".to_string()),
            ..web_project()
        }];
        let mut patch = patch_of(&projects[0]);
        patch.review_interval = Some(30);
        let changes = edit_project(&mut projects, &[], "p1", patch, now());
        let edited = &changes.updated_projects[0];
        assert_eq!(edited.review_interval, Some(30));
        assert!(
            edited
                .next_review_date
                .as_deref()
                .is_some_and(|d| d.starts_with("2026-10-31"))
        );
    }

    #[test]
    fn a_review_interval_past_the_calendar_leaves_no_next_date() {
        let reviewed = Project {
            last_reviewed_at: Some("2026-10-01T09:00:00+00:00".to_string()),
            next_review_date: Some("2026-10-15T09:00:00+00:00".to_string()),
            ..web_project()
        };
        for days in [i32::MAX, i32::MIN, 4_000_000] {
            let mut projects = vec![reviewed.clone()];
            let mut patch = patch_of(&projects[0]);
            patch.review_interval = Some(days);
            edit_project(&mut projects, &[], "p1", patch, now());
            assert_eq!(projects[0].next_review_date, None, "{days}");

            super::super::mark_project_reviewed(&mut projects, "p1", now());
            assert_eq!(projects[0].next_review_date, None, "{days}");
            assert!(projects[0].last_reviewed_at.is_some());
        }
    }

    #[test]
    fn edit_area_trims_name_sets_and_clears_notes() {
        let mut areas = vec![area("a1", "Wrok")];
        let patch = |name: &str, notes: Option<&str>| AreaEditPatch {
            name: name.to_string(),
            notes: notes.map(str::to_string),
        };
        assert!(
            edit_area(&mut areas, "a1", patch("  ", Some("x")), now())
                .updated_areas
                .is_empty(),
            "blank name writes nothing"
        );
        let changes = edit_area(
            &mut areas,
            "a1",
            patch(" Work ", Some("# Plan\nship")),
            now(),
        );
        assert_eq!(changes.updated_areas[0].name, "Work");
        assert_eq!(
            changes.updated_areas[0].notes.as_deref(),
            Some("# Plan\nship")
        );
        assert!(
            edit_area(&mut areas, "a1", patch("Work", Some("# Plan\nship")), now())
                .updated_areas
                .is_empty(),
            "unchanged writes nothing"
        );
        let cleared = edit_area(&mut areas, "a1", patch("Work", Some("  \n")), now());
        assert_eq!(
            cleared.updated_areas[0].notes.as_deref(),
            Some(""),
            "a clear is \"\": the server ignores a null notes on update"
        );
        assert!(
            edit_area(&mut areas, "a1", patch("Work", None), now())
                .updated_areas
                .is_empty(),
            "already blank: nothing to write"
        );
        let notes_only = edit_area(&mut areas, "a1", patch("Work", Some("n")), now());
        assert_eq!(notes_only.updated_areas[0].notes.as_deref(), Some("n"));
    }
}

//! What a form changes. It shows every field, and the row may change while it
//! is open: by a sync, or in another window. Saved as a whole it would put
//! back the old value of each field the user left alone, so those are taken
//! from the row as it is now.

/// The values of a form on save.
pub(crate) trait FormPatch: Sized {
    type Row;

    /// What the form of `row` holds before anything is typed.
    fn of(row: &Self::Row) -> Self;

    /// Take from `now` each field that is still as in `opened`.
    fn keep_untouched(&mut self, opened: &Self, now: Self);
}

/// For [`FormPatch::keep_untouched`]: one field after the other.
macro_rules! keep_untouched {
    ($saved:ident, $opened:ident, $now:ident: $($field:ident),+) => {
        $(if $saved.$field == $opened.$field {
            $saved.$field = $now.$field;
        })+
    };
}
pub(super) use keep_untouched;

/// A list that was changed from `before` to `mine`, as the same changes to
/// `now`: what was taken out goes, what was added comes last. `None` if only
/// the order was changed.
pub(crate) fn same_changes<T: Clone, K: PartialEq>(
    before: &[T],
    mine: &[T],
    now: &[T],
    key: impl Fn(&T) -> K,
) -> Option<Vec<T>> {
    let has = |list: &[T], item: &T| list.iter().any(|other| key(other) == key(item));
    let mut added = mine.iter().filter(|item| !has(before, item)).peekable();
    if added.peek().is_none() && before.iter().all(|item| has(mine, item)) {
        return None;
    }
    let is_out = |item: &&T| has(before, item) && !has(mine, item);
    let mut list: Vec<T> = now.iter().filter(|item| !is_out(item)).cloned().collect();
    for item in added {
        if !has(&list, item) {
            list.push(item.clone());
        }
    }
    Some(list)
}

/// A form that was saved.
#[derive(Debug, Clone)]
pub(crate) struct FormEdit<P> {
    pub saved: P,
    /// What it held when it was opened. `None`: not known, or not something
    /// that could be saved; then all of it counts as changed.
    pub opened: Option<P>,
}

impl<P: FormPatch> FormEdit<P> {
    /// What to write over `row`, as it is now.
    pub(crate) fn onto(self, row: Option<&P::Row>) -> P {
        let Self { mut saved, opened } = self;
        if let (Some(opened), Some(row)) = (opened, row) {
            saved.keep_untouched(&opened, P::of(row));
        }
        saved
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::commands::{
        AreaEditPatch, ProjectEditPatch, TagEditPatch, TaskEditLocation, TaskEditPatch,
    };
    use crate::models::{Area, Project, Tag, Task};

    /// `row` when the form opened, `now` when it is saved; `edit` is what the
    /// user does.
    fn saved<P: FormPatch>(row: &P::Row, now: &P::Row, edit: impl Fn(&mut P)) -> P {
        let mut saved = P::of(row);
        edit(&mut saved);
        let opened = Some(P::of(row));
        FormEdit { saved, opened }.onto(Some(now))
    }

    #[test]
    fn a_task_form_keeps_what_was_changed_meanwhile() {
        let row = Task {
            id: "t".into(),
            title: "A".into(),
            ..Task::default()
        };
        let now = Task {
            notes: Some("n".into()),
            start_date: Some("2026-01-02T09:00:00Z".into()),
            due_date: Some("2026-01-03T09:00:00Z".into()),
            is_flagged: true,
            is_in_today: true,
            project_id: Some("p".into()),
            tags: vec![Tag {
                id: "g".into(),
                ..Tag::default()
            }],
            ..row.clone()
        };
        let patch: TaskEditPatch = saved(&row, &now, |p: &mut TaskEditPatch| p.title = "B".into());
        assert_eq!(patch.title, "B");
        assert_eq!(patch.notes, now.notes);
        assert_eq!(patch.start_date, now.start_date);
        assert_eq!(patch.due_date, now.due_date);
        assert!(patch.is_flagged && patch.is_in_today);
        assert_eq!(patch.location, TaskEditLocation::Project("p".into()));
        assert_eq!(patch.tags.len(), 1);

        let patch: TaskEditPatch = saved(&row, &now, |p: &mut TaskEditPatch| {
            p.location = TaskEditLocation::SomedayMaybe;
            p.notes = Some("mine".into());
        });
        assert_eq!(patch.location, TaskEditLocation::SomedayMaybe);
        assert_eq!(patch.notes.as_deref(), Some("mine"));
        assert_eq!(patch.title, "A");
    }

    #[test]
    fn the_other_forms_keep_it_too() {
        let project = Project {
            id: "p".into(),
            name: "A".into(),
            ..Project::default()
        };
        let now = Project {
            notes: Some("n".into()),
            area_id: Some("a".into()),
            is_flagged: true,
            due_date: Some("2026-01-03".into()),
            review_interval: Some(7),
            ..project.clone()
        };
        let patch = saved(&project, &now, |p: &mut ProjectEditPatch| {
            p.name = "B".into();
        });
        let name = "B".into();
        assert_eq!(
            patch,
            ProjectEditPatch {
                name,
                ..FormPatch::of(&now)
            }
        );

        let area = Area {
            name: "A".into(),
            ..Area::default()
        };
        let now = Area {
            name: "C".into(),
            ..area.clone()
        };
        let patch = saved(&area, &now, |p: &mut AreaEditPatch| {
            p.notes = Some("n".into());
        });
        assert_eq!((&*patch.name, patch.notes.as_deref()), ("C", Some("n")));

        let tag = Tag {
            name: "A".into(),
            ..Tag::default()
        };
        let now = Tag {
            parent_id: Some("x".into()),
            custom_color: Some("#FFFFFF".into()),
            ..tag.clone()
        };
        let patch = saved(&tag, &now, |p: &mut TagEditPatch| p.name = "B".into());
        assert_eq!(patch.name, "B");
        assert_eq!(patch.parent_id, now.parent_id);
        assert_eq!(patch.custom_color, now.custom_color);
    }

    #[test]
    fn a_list_takes_the_changes_of_both() {
        let merged = |mine: &[u8], now: &[u8]| same_changes(&[1, 2, 3], mine, now, |n| *n);
        assert_eq!(merged(&[1, 3, 4], &[3, 2, 1, 5]), Some(vec![3, 1, 5, 4]));
        assert_eq!(merged(&[1, 2, 3, 5], &[1, 5]), Some(vec![1, 5]));
        assert_eq!(merged(&[3, 2, 1], &[1]), None, "only moved");
        assert_eq!(merged(&[1, 2, 3], &[1]), None);
    }

    #[test]
    fn what_was_opened_unknown_is_saved_as_it_is() {
        let saved = AreaEditPatch {
            name: "B".into(),
            notes: None,
        };
        let edit = FormEdit {
            saved: saved.clone(),
            opened: None,
        };
        assert_eq!(edit.onto(Some(&Area::default())), saved);
    }
}

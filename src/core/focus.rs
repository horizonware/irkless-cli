//! Area focus (`cli-area-focus`): the pure scope predicates. A task is in
//! the focus area's scope when it sits in the area directly or in one of the
//! area's projects. No Ratatui, JSON or sync here.

use crate::models::{Project, Task};

/// Subtask chains are shallow; the cap only guards a corrupt parent cycle.
const MAX_PARENT_HOPS: usize = 8;

/// A project belongs to the focus area.
pub(crate) fn project_in_focus(project: &Project, focus_area: &str) -> bool {
    project.area_id.as_deref() == Some(focus_area)
}

/// A task is in the focus scope: filed in the area, or in one of its
/// projects. A subtask with no placement of its own takes its parent's.
pub(crate) fn task_in_focus(
    task: &Task,
    tasks: &[Task],
    projects: &[Project],
    focus_area: &str,
) -> bool {
    let mut current = task;
    for _ in 0..MAX_PARENT_HOPS {
        if let Some(project_id) = current.project_id.as_deref() {
            return projects
                .iter()
                .find(|p| p.id == project_id)
                .map_or(current.area_id.as_deref() == Some(focus_area), |p| {
                    project_in_focus(p, focus_area)
                });
        }
        if current.area_id.is_some() {
            return current.area_id.as_deref() == Some(focus_area);
        }
        match current
            .parent_id
            .as_deref()
            .and_then(|pid| tasks.iter().find(|t| t.id == pid))
        {
            Some(parent) => current = parent,
            None => return false,
        }
    }
    false
}

/// Give a freshly built top-level task the focus area when it has no
/// explicit project or area and is not an Inbox capture.
pub(crate) fn default_area_for_new_task(task: &mut Task, focus_area: Option<&str>) {
    let Some(area) = focus_area else { return };
    if task.project_id.is_none()
        && task.area_id.is_none()
        && task.parent_id.is_none()
        && !task.is_in_inbox
    {
        task.area_id = Some(area.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str, project: Option<&str>, area: Option<&str>, parent: Option<&str>) -> Task {
        Task {
            id: id.into(),
            title: id.into(),
            project_id: project.map(Into::into),
            area_id: area.map(Into::into),
            parent_id: parent.map(Into::into),
            ..Task::default()
        }
    }

    fn project(id: &str, area: Option<&str>) -> Project {
        Project {
            id: id.into(),
            name: id.into(),
            area_id: area.map(Into::into),
            ..Project::default()
        }
    }

    #[test]
    fn direct_area_and_project_membership() {
        let projects = vec![
            project("p-work", Some("work")),
            project("p-home", Some("home")),
        ];
        let ts = vec![
            task("a", None, Some("work"), None),
            task("b", Some("p-work"), None, None),
            task("c", Some("p-home"), Some("work"), None),
            task("d", None, None, None),
        ];
        let inside: Vec<bool> = ts
            .iter()
            .map(|t| task_in_focus(t, &ts, &projects, "work"))
            .collect();
        // `c` follows its project's area, not a stale area_id.
        assert_eq!(inside, vec![true, true, false, false]);
    }

    #[test]
    fn unplaced_subtask_follows_parent() {
        let projects = vec![project("p-work", Some("work"))];
        let ts = vec![
            task("parent", Some("p-work"), None, None),
            task("kid", None, None, Some("parent")),
            task("orphan", None, None, Some("missing")),
        ];
        assert!(task_in_focus(&ts[1], &ts, &projects, "work"));
        assert!(!task_in_focus(&ts[2], &ts, &projects, "work"));
    }

    #[test]
    fn parent_cycle_terminates() {
        let ts = vec![
            task("x", None, None, Some("y")),
            task("y", None, None, Some("x")),
        ];
        assert!(!task_in_focus(&ts[0], &ts, &[], "work"));
    }

    #[test]
    fn new_task_default_area_rules() {
        let mut plain = task("n", None, None, None);
        default_area_for_new_task(&mut plain, Some("work"));
        assert_eq!(plain.area_id.as_deref(), Some("work"));

        let mut inbox = task("i", None, None, None);
        inbox.is_in_inbox = true;
        default_area_for_new_task(&mut inbox, Some("work"));
        assert_eq!(inbox.area_id, None);

        let mut explicit = task("e", Some("p"), None, None);
        default_area_for_new_task(&mut explicit, Some("work"));
        assert_eq!(explicit.area_id, None);

        let mut sub = task("s", None, None, Some("n"));
        default_area_for_new_task(&mut sub, Some("work"));
        assert_eq!(sub.area_id, None);

        let mut off = task("o", None, None, None);
        default_area_for_new_task(&mut off, None);
        assert_eq!(off.area_id, None);
    }
}

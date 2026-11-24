//! Header-row commands. Split out of `commands.rs` (over its size budget).
//!
//! A header is a positional divider: its section is the rows that follow it
//! up to the next header, derived at render time. Deleting one therefore
//! bypasses Trash (a restored divider has no meaningful slot) and writes
//! nothing for the rows beneath — they simply join the section above.

use super::{ChangeSet, delete_task};
use crate::models::Task;

/// Delete a header row outright (spec *Deleting a header deletes it
/// outright*). Refuses anything that is not a live header, so a task can
/// never take this path around Trash.
pub(crate) fn delete_header(tasks: &mut Vec<Task>, header_id: &str) -> ChangeSet {
    let is_live_header = tasks
        .iter()
        .any(|t| t.id == header_id && t.is_header() && !t.is_trashed);
    if !is_live_header {
        return ChangeSet::default();
    }
    delete_task(tasks, header_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::TaskType;

    fn row(id: &str, header: bool, order: &str) -> Task {
        Task {
            id: id.to_string(),
            title: id.to_string(),
            project_id: Some("p1".to_string()),
            order: Some(order.to_string()),
            task_type: header.then_some(TaskType::Header),
            ..Default::default()
        }
    }

    #[test]
    fn deletes_the_header_and_leaves_its_section_rows_alone() {
        let mut tasks = vec![
            row("a", false, "0|h"),
            row("hdr", true, "0|i"),
            row("b", false, "0|j"),
        ];
        let changes = delete_header(&mut tasks, "hdr");
        assert_eq!(changes.deleted_task_ids, vec!["hdr"]);
        assert!(changes.updated_tasks.is_empty(), "nothing written for rows");
        let ids: Vec<&str> = tasks.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["a", "b"]);
        assert_eq!(tasks[1].order.as_deref(), Some("0|j"));
        assert_eq!(tasks[1].project_id.as_deref(), Some("p1"));
    }

    #[test]
    fn refuses_tasks_trashed_headers_and_unknown_ids() {
        let mut trashed = row("th", true, "0|k");
        trashed.is_trashed = true;
        let mut tasks = vec![row("t", false, "0|h"), trashed];
        assert!(delete_header(&mut tasks, "t").is_empty());
        assert!(delete_header(&mut tasks, "th").is_empty());
        assert!(delete_header(&mut tasks, "nope").is_empty());
        assert_eq!(tasks.len(), 2);
    }
}

//! The Info pane's fixed sections: title-bar status, the title/tag block, the
//! two-column location block, dates, and attachments. Notes and the debug
//! dump are big enough to own their own modules.
//!
//! Each builder returns the lines it owns; nothing here draws. Heights are
//! returned alongside the lines where the layout needs them, because the
//! minimums (a 4-row title block, a 2-row location block) are section
//! decisions, not layout decisions.

use chrono::{DateTime, Utc};
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use super::gtd::{build_gtd_lines_stacked, gtd_boxes_for_task};
use crate::app::{App, InfoItem, completion_to_circle, hex_to_color};
use crate::core::attachments::expiry_mark;
use crate::emoji::normalize_emoji_for_display;
use crate::models::{Attachment, Task};

impl App {
    /// Status label and its style for the pane's title bar.
    pub(super) fn info_status_label(&self, task: &Task) -> (&'static str, Style) {
        let status_label = if task.is_completed {
            "✓ Completed"
        } else if task.is_waiting_for {
            "⏳ Waiting"
        } else if task.is_delegated {
            "👤 Delegated"
        } else if task.is_in_someday_maybe {
            "💭 Someday"
        } else {
            "● Active"
        };
        let status_style = if task.is_completed {
            Style::default().fg(self.current_theme.success)
        } else if task.is_waiting_for {
            Style::default().fg(self.current_theme.accent_primary)
        } else if task.is_delegated {
            Style::default().fg(self.current_theme.info)
        } else if task.is_in_someday_maybe {
            Style::default().fg(self.current_theme.accent_primary)
        } else {
            Style::default().fg(self.current_theme.warning)
        };

        (status_label, status_style)
    }

    /// The title block: the (word-wrapped) title, a parent breadcrumb when the
    /// task is a subtask, and the tag row — padded to a 4-row minimum so the
    /// sections below it don't jump around as titles change length.
    ///
    /// Returns the lines and the block's height in rows.
    pub(super) fn info_title_block(
        &self,
        task: &Task,
        available_width: usize,
    ) -> (Vec<Line<'static>>, u16) {
        // A subtask shows its parent as a one-item tree: the parent's title
        // faded above, with the task's own title hanging under a ╰ guide.
        // A dangling parent_id (parent not loaded) renders as a plain title.
        // A logged subtask shows the title captured when it was logged and
        // never resolves the live parent (`cli-subtasks` *Logged Subtask
        // Parent Breadcrumb*).
        let parent_title = if task.is_logged {
            task.logged_parent_title.clone()
        } else {
            task.parent_id
                .as_ref()
                .and_then(|pid| self.data.tasks.iter().find(|t| t.id == *pid))
                .map(|p| p.title.clone())
        };
        let mut title_lines: Vec<Line> = Vec::new();
        let title_width = if parent_title.is_some() {
            available_width.saturating_sub(2).max(1)
        } else {
            available_width
        };
        if let Some(pt) = &parent_title {
            let truncated = pt.len() > available_width;
            let target = if truncated {
                available_width.saturating_sub(1)
            } else {
                pt.len()
            };
            let mut boundary = target;
            while boundary > 0 && !pt.is_char_boundary(boundary) {
                boundary -= 1;
            }
            let mut line = pt[..boundary].to_string();
            if truncated {
                line.push('\u{2026}');
            }
            title_lines.push(Line::from(Span::styled(
                line,
                Style::default().fg(self.current_theme.text_tertiary),
            )));
        }
        let title = &task.title;
        let mut remaining = title.as_str();
        let mut first_title_line = true;
        while !remaining.is_empty() {
            let (chunk, rest) = if remaining.len() <= title_width {
                (remaining, "")
            } else {
                let mut boundary = title_width;
                while boundary > 0 && !remaining.is_char_boundary(boundary) {
                    boundary -= 1;
                }
                match remaining[..boundary].rfind(' ') {
                    Some(pos) => (&remaining[..pos], remaining[pos + 1..].trim_start()),
                    None => (&remaining[..boundary], &remaining[boundary..]),
                }
            };
            let mut spans: Vec<Span> = Vec::new();
            if parent_title.is_some() {
                spans.push(Span::styled(
                    if first_title_line { "\u{2570} " } else { "  " },
                    Style::default().fg(self.current_theme.text_tertiary),
                ));
            }
            spans.push(Span::styled(
                chunk.to_string(),
                Style::default()
                    .add_modifier(Modifier::BOLD)
                    .fg(self.current_theme.text_primary),
            ));
            title_lines.push(Line::from(spans));
            first_title_line = false;
            remaining = rest;
        }

        // --- Build tag line ---
        let mut tag_line: Option<Line> = None;
        if !task.tags.is_empty() {
            let mut tag_spans: Vec<Span> = Vec::new();
            for (i, tag) in task.tags.iter().enumerate() {
                if i > 0 {
                    tag_spans.push(Span::raw(" "));
                }
                let bg_color = tag
                    .display_color()
                    .and_then(hex_to_color)
                    .unwrap_or(self.current_theme.accent_primary);
                let fg_color = tag
                    .text_color
                    .as_ref()
                    .and_then(|c| hex_to_color(c))
                    .unwrap_or(self.current_theme.text_primary);
                tag_spans.push(Span::styled(
                    format!(" {} ", tag.name),
                    Style::default().bg(bg_color).fg(fg_color),
                ));
            }
            tag_line = Some(Line::from(tag_spans));
        }

        let content_lines = title_lines.len() + usize::from(tag_line.is_some());
        let title_block_height = content_lines.max(4) as u16;

        let total_content = title_lines.len() + usize::from(tag_line.is_some());
        let padding_needed = (title_block_height as usize).saturating_sub(total_content);
        let mut title_block_lines: Vec<Line> = Vec::new();
        title_block_lines.extend(title_lines);
        for _ in 0..padding_needed {
            title_block_lines.push(Line::from(""));
        }
        if let Some(tl) = tag_line {
            title_block_lines.push(tl);
        }

        (title_block_lines, title_block_height)
    }

    /// The location block, as `(left column, right column, height)`.
    ///
    /// Two-column layout:
    /// ```text
    ///   ┌────────────────────────┬─────────────┐
    ///   │ 📁 Area                │     󰓎 Today │
    ///   │ └─ Project             │   󰇰 Anytime │
    ///   │                        │     🗳 Inbox │
    ///   └────────────────────────┴─────────────┘
    /// ```
    /// Left column: area on row 1, project on row 2 (either may be blank).
    /// Right column: one GTD badge per row, right-aligned. Height is
    /// `max(left, right)` with a floor of 2 so the baseline spacing holds when
    /// there is nothing to show.
    pub(super) fn info_location_block(
        &self,
        task: &Task,
    ) -> (Vec<Line<'static>>, Vec<Line<'static>>, u16) {
        let area_name = task.area_id.as_ref().and_then(|aid| {
            self.data
                .areas
                .iter()
                .find(|a| &a.id == aid)
                .map(|a| normalize_emoji_for_display(&a.name))
        });
        let project_info = task.project_id.as_ref().and_then(|pid| {
            self.data.projects.iter().find(|p| &p.id == pid).map(|p| {
                let completion = self.get_project_completion(pid);
                let circle = completion_to_circle(completion);
                (normalize_emoji_for_display(&p.name), circle)
            })
        });

        let mut location_left_lines: Vec<Line> = Vec::with_capacity(2);
        if let Some(area) = &area_name {
            location_left_lines.push(Line::from(vec![
                Span::styled("\u{F03D7} ", Style::default().fg(self.current_theme.info)),
                Span::styled(
                    area.clone(),
                    Style::default().fg(self.current_theme.text_tertiary),
                ),
            ]));
        } else {
            location_left_lines.push(Line::from(""));
        }
        if let Some((name, circle)) = &project_info {
            let prefix = if area_name.is_some() { "└─ " } else { "" };
            location_left_lines.push(Line::from(vec![
                Span::styled(
                    prefix.to_string(),
                    Style::default().fg(self.current_theme.text_tertiary),
                ),
                Span::styled(
                    format!("{circle} "),
                    Style::default().fg(self.current_theme.info),
                ),
                Span::styled(
                    name.clone(),
                    Style::default().fg(self.current_theme.text_tertiary),
                ),
            ]));
        } else {
            location_left_lines.push(Line::from(""));
        }

        let gtd_boxes = gtd_boxes_for_task(task);
        let location_right_lines: Vec<Line> =
            build_gtd_lines_stacked(&gtd_boxes, self.current_theme);

        let location_height = location_left_lines
            .len()
            .max(location_right_lines.len())
            .max(2) as u16;

        (location_left_lines, location_right_lines, location_height)
    }

    /// Defer and due rows (always two), plus a completed row when there is one.
    pub(super) fn info_date_lines(&self, task: &Task) -> Vec<Line<'static>> {
        let mut date_lines: Vec<Line> = Vec::new();
        if let Some(start) = &task.start_date {
            let date_str = start.split('T').next().unwrap_or(start);
            date_lines.push(Line::from(vec![
                Span::styled(
                    "Defer until  ",
                    Style::default().fg(self.current_theme.text_tertiary),
                ),
                Span::styled(
                    date_str.to_string(),
                    Style::default().fg(self.current_theme.info),
                ),
            ]));
        } else {
            date_lines.push(Line::from(""));
        }
        if let Some(due) = &task.due_date {
            let date_str = due.split('T').next().unwrap_or(due);
            let date_style = if task.is_overdue {
                Style::default()
                    .fg(self.current_theme.error)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.current_theme.info)
            };
            let mut due_spans = vec![
                Span::styled(
                    "Due by       ",
                    Style::default().fg(self.current_theme.text_tertiary),
                ),
                Span::styled(date_str.to_string(), date_style),
            ];
            if task.is_overdue
                && let Ok(due_date) = chrono::NaiveDate::parse_from_str(date_str, "%Y-%m-%d")
            {
                let today = chrono::Local::now().date_naive();
                let days = (today - due_date).num_days();
                if days > 0 {
                    due_spans.push(Span::styled(
                        format!(
                            "  ({} day{} overdue)",
                            days,
                            if days == 1 { "" } else { "s" }
                        ),
                        Style::default().fg(self.current_theme.error),
                    ));
                }
            }
            date_lines.push(Line::from(due_spans));
        } else {
            date_lines.push(Line::from(""));
        }
        // Completed date (for logged/completed tasks)
        if let Some(completed) = &task.completed_at {
            // The local day, as the Logbook files it (`parse_completed_date`).
            let date_str = Self::parse_completed_date(completed).map_or_else(
                || completed.split('T').next().unwrap_or(completed).to_string(),
                |day| day.format("%Y-%m-%d").to_string(),
            );
            date_lines.push(Line::from(vec![
                Span::styled(
                    "Completed    ",
                    Style::default().fg(self.current_theme.text_tertiary),
                ),
                Span::styled(date_str, Style::default().fg(self.current_theme.success)),
            ]));
        }
        date_lines.extend(self.info_repeat_lines(task));
        date_lines.extend(self.info_follow_up_lines(task));

        date_lines
    }

    /// `add-cli-repeat-rules` *Edit A Repeat Rule*: the rule's one-line
    /// summary on a template and on its instances, and on an instance the
    /// note that rule edits only reach future instances.
    pub(super) fn info_repeat_lines(&self, task: &Task) -> Vec<Line<'static>> {
        let Some(summary) = self.repeat_summary_of(task) else {
            return Vec::new();
        };
        let label = |text: &'static str| {
            Span::styled(text, Style::default().fg(self.current_theme.text_tertiary))
        };
        let mut lines = vec![Line::from(vec![
            label("↻ "),
            Span::styled(summary, Style::default().fg(self.current_theme.info)),
        ])];
        if task.template_id.is_some() {
            lines.push(Line::from(label(
                "Repeating — rule edits apply to future instances",
            )));
        }
        lines
    }

    /// `cli-task-options` *Info pane*: the follow-up a task will create, and
    /// the source a follow-up was created by (resolved live, id when gone).
    fn info_follow_up_lines(&self, task: &Task) -> Vec<Line<'static>> {
        let label = |text: &'static str| {
            Span::styled(text, Style::default().fg(self.current_theme.text_tertiary))
        };
        let value = |text: String| Span::styled(text, Style::default().fg(self.current_theme.info));
        let mut lines = Vec::new();
        if let Some(action) = task.on_complete_action() {
            lines.push(Line::from(vec![
                label("Follow-up    "),
                value(action.summary()),
            ]));
        }
        if let Some((source_id, _)) = crate::core::task_options::origin_of(task) {
            let source = self
                .data
                .tasks
                .iter()
                .find(|t| t.id == source_id)
                .map_or_else(|| source_id.to_string(), |t| format!("\"{}\"", t.title));
            lines.push(Line::from(vec![
                label("Created by completing "),
                value(source),
            ]));
        }
        lines
    }

    /// One row per attachment, under an underlined header. The row matching
    /// the info-pane selection is highlighted.
    pub(super) fn info_attachment_lines(&self, task: &Task) -> Vec<Line<'static>> {
        self.attachment_block_lines(&task.attachments)
    }

    /// The attachments header, one row per attachment and the *Attach file…*
    /// row (always shown, so a file can be added to a task with none). Shared
    /// by the task and the project pane.
    pub(super) fn attachment_block_lines(&self, attachments: &[Attachment]) -> Vec<Line<'static>> {
        let selected = self
            .info
            .state
            .selected()
            .and_then(|i| self.info.items.get(i))
            .filter(|_| self.selected_column == 2);
        let row_style = |is_selected: bool| {
            if is_selected {
                Style::default()
                    .fg(self.current_theme.info)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            }
        };
        let tertiary = Style::default().fg(self.current_theme.text_tertiary);
        let mut header = vec![Span::styled(
            "Attachments",
            tertiary.add_modifier(Modifier::UNDERLINED),
        )];
        if let Some(InfoItem::Attachment(idx)) = selected
            && attachments
                .get(*idx)
                .is_some_and(|a| a.expired_at.is_none())
        {
            header.push(Span::styled(" · D saves", tertiary));
        }
        let mut lines: Vec<Line> = vec![Line::from(header)];
        for (idx, att) in attachments.iter().enumerate() {
            // Server data: never let control characters reach the terminal.
            let name = crate::core::attachment_open::sanitize_line(
                att.filename.as_deref().unwrap_or("Unknown"),
            );
            let is_selected = matches!(selected, Some(InfoItem::Attachment(sel)) if *sel == idx);
            lines.push(Line::from(attachment_row_spans(
                att,
                &name,
                row_style(is_selected),
                Style::default().fg(self.current_theme.text_tertiary),
                Utc::now(),
            )));
        }
        let attach_selected = matches!(selected, Some(InfoItem::AttachFile));
        lines.push(Line::from(Span::styled(
            "＋ Attach file…",
            if attach_selected {
                row_style(true)
            } else {
                Style::default().fg(self.current_theme.text_tertiary)
            },
        )));
        lines
    }
}

/// One attachment row: the name, then "Expired" for a stub (no fetch or
/// open is offered for it; delete stays) or the "expires {date}" mark.
fn attachment_row_spans(
    att: &Attachment,
    name: &str,
    style: Style,
    dim: Style,
    now: DateTime<Utc>,
) -> Vec<Span<'static>> {
    let mut spans = vec![Span::styled(format!("📎 {name}"), style)];
    if att.expired_at.is_some() {
        spans.push(Span::styled(" · Expired", dim));
    } else if let Some(mark) = expiry_mark(att, now) {
        spans.push(Span::styled(format!(" · {mark}"), dim));
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::attachment_row_spans;
    use crate::app::App;
    use crate::models::{Attachment, Task};
    use chrono::{TimeZone, Utc};
    use ratatui::style::Style;

    fn row(att: &Attachment) -> String {
        let now = Utc.with_ymd_and_hms(2026, 11, 25, 12, 0, 0).unwrap();
        attachment_row_spans(att, "a.pdf", Style::default(), Style::default(), now)
            .iter()
            .map(|s| s.content.as_ref())
            .collect()
    }

    fn att(expires: Option<&str>, expired: Option<&str>) -> Attachment {
        Attachment {
            id: "a".into(),
            filename: Some("a.pdf".into()),
            file_path: None,
            thumbnail_path: None,
            mime_type: None,
            size: None,
            expires_at: expires.map(Into::into),
            expired_at: expired.map(Into::into),
        }
    }

    #[test]
    fn an_expired_stub_reads_expired() {
        assert_eq!(
            row(&att(None, Some("2026-11-01T00:00:00+00:00"))),
            "📎 a.pdf · Expired"
        );
    }

    #[test]
    fn the_expiry_mark_shows_only_within_thirty_days() {
        assert_eq!(
            row(&att(Some("2026-12-25T12:00:00+00:00"), None)),
            "📎 a.pdf · expires 25 Dec 2026"
        );
        assert_eq!(
            row(&att(Some("2026-12-26T12:00:00+00:00"), None)),
            "📎 a.pdf"
        );
        assert_eq!(row(&att(None, None)), "📎 a.pdf");
    }

    #[test]
    fn old_payloads_without_the_fields_still_load() {
        let a: Attachment = serde_json::from_str(r#"{"id":"x"}"#).unwrap();
        assert!(a.expires_at.is_none() && a.expired_at.is_none());
        let a: Attachment = serde_json::from_str(
            r#"{"id":"x","expiresAt":"2026-12-01T00:00:00Z","expiredAt":null}"#,
        )
        .unwrap();
        assert!(a.expires_at.is_some());
    }

    fn line_text(line: &ratatui::text::Line<'_>) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    /// Spec "Renamed parent": a logged subtask's info pane shows the title
    /// captured at log time, not the live parent's.
    #[test]
    fn a_logged_subtask_names_its_logged_parent_title() {
        let parent = Task {
            id: "p".to_string(),
            title: "Renamed since".to_string(),
            is_logged: true,
            is_completed: true,
            ..Task::default()
        };
        let kid = Task {
            id: "k".to_string(),
            title: "Kid".to_string(),
            parent_id: Some("p".to_string()),
            is_logged: true,
            is_completed: true,
            logged_parent_title: Some("Original".to_string()),
            ..Task::default()
        };
        let app = App::new(vec![], vec![], vec![parent, kid.clone()], vec![], None);
        let (lines, _) = app.info_title_block(&kid, 40);
        assert_eq!(line_text(&lines[0]), "Original");

        let live_kid = Task {
            is_logged: false,
            is_completed: false,
            ..kid
        };
        let (lines, _) = app.info_title_block(&live_kid, 40);
        assert_eq!(
            line_text(&lines[0]),
            "Renamed since",
            "live rows resolve live"
        );
    }

    #[test]
    fn repeat_lines_show_the_summary_on_template_and_instances() {
        let template: Task = serde_json::from_value(serde_json::json!({
            "id": "tpl", "title": "Water plants", "isTemplate": true,
            "recurrence": {"repeatMode": "schedule", "rruleString": "FREQ=WEEKLY;BYDAY=MO,TH"}
        }))
        .unwrap();
        let instance = Task {
            id: "i1".into(),
            title: "Water plants".into(),
            template_id: Some("tpl".into()),
            ..Task::default()
        };
        let app = App::new(
            vec![],
            vec![],
            vec![template.clone(), instance.clone()],
            vec![],
            None,
        );
        let text = |t: &Task| {
            app.info_repeat_lines(t)
                .iter()
                .map(line_text)
                .collect::<Vec<_>>()
        };
        assert_eq!(text(&template), ["↻ Every week on Mon, Thu"]);
        assert_eq!(
            text(&instance),
            [
                "↻ Every week on Mon, Thu",
                "Repeating — rule edits apply to future instances"
            ]
        );
        let plain = Task::default();
        assert!(text(&plain).is_empty());
    }

    #[test]
    fn follow_up_lines_show_the_action_and_the_source() {
        use crate::core::task_options::{CreateTaskAction, FollowUpList, build_follow_up};
        let mut source = Task {
            id: "s".into(),
            title: "Send proposal".into(),
            ..Task::default()
        };
        let action = CreateTaskAction {
            gtd: FollowUpList::WaitingFor,
            title: "Chase: {title}".into(),
            ..CreateTaskAction::default()
        };
        source.set_on_complete_action(Some(&action));
        let follow_up = build_follow_up(
            &source,
            &action,
            &crate::core::workspace::WorkspaceData::default(),
            "2026-09-21T12:00:00Z",
            "0|i".into(),
        );
        let app = App::new(vec![], vec![], vec![source.clone()], vec![], None);
        let text = |t: &Task| {
            app.info_follow_up_lines(t)
                .iter()
                .map(line_text)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            text(&source),
            ["Follow-up    → Waiting For · Chase: {title}"]
        );
        assert_eq!(
            text(&follow_up),
            ["Created by completing \"Send proposal\""]
        );
        let orphan = App::new(vec![], vec![], vec![], vec![], None);
        let lines = orphan.info_follow_up_lines(&follow_up);
        assert_eq!(line_text(&lines[0]), "Created by completing s");
    }
}

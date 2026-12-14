//! One row of the centre pane.
//!
//! Everything that turns a single [`DisplayItem`] into a `ListItem` lives here:
//! the group-header and hint variants, the task row itself (branch guide, flag,
//! status glyph, defer badge, title, progress badge, tag pills, departure
//! reason, due date), and the width arithmetic that decides how much of the
//! title survives. The caller in `super` owns the frame; this module owns the
//! row.
//!
//! Width units are **inconsistent by inheritance** and deliberately left that
//! way: the title budget compares byte lengths (`title.len()`), the progress
//! badge counts chars, and the departure reason measures display cells. Do not
//! quietly unify them — that is a behaviour change and needs its own tests.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::ListItem,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::display::glyphs::{GLYPH_ARRIVED, gtd_box_short_label};
use crate::app::{App, DisplayItem, hex_to_color};
use crate::core::subtasks::subtask_progress;
use crate::emoji::normalize_emoji_for_display;
use crate::models::Task;

mod logged_project;
mod someday_project;

/// Per-frame context every row builder needs. Built once by `render_tasks` and
/// borrowed for the whole list.
pub(super) struct RowCtx<'a> {
    /// Pane width minus the border cells.
    pub available_width: usize,
    /// Id of the task being dragged, if a task drag is active. Everything else
    /// dims while one is.
    pub drag_task_id: Option<&'a str>,
    /// Whether the Inbox view is showing — gates the "Left Inbox" fade.
    pub inbox_view: bool,
    /// Whether the Trash view is showing — rows carry the trash metadata
    /// ("Trashed 3d ago · purges in 27d · context") in the reason slot.
    pub trash_view: bool,
    /// Whether the Logbook is showing — rows are flat and chronological, and
    /// a logged subtask names its parent from `logged_parent_title`.
    pub logbook_view: bool,
    /// A status-grouped area or collection: rows outside Active name their
    /// project, since only Active keeps the project section headers.
    pub grouped_context: bool,
    /// A status-grouped tag list (flat): every top-level row, Active
    /// included, names its `area › project`.
    pub flat_context: bool,
    /// The full display list, so a row can peek at its next sibling.
    pub items: &'a [DisplayItem],
    /// This row's index into `items`.
    pub idx: usize,
}

/// Widths reserved around the title before it is measured. The progress badge
/// is not here: it depends on subtask state the caller already computed.
struct RowWidths {
    /// Defer-date badge drawn *before* the title.
    defer: usize,
    tag: usize,
    due: usize,
}

impl App {
    /// Render one display item. Dispatches on the variant; the task arm is by
    /// far the biggest and lives in [`Self::task_row`].
    pub(super) fn render_row(&self, item: &DisplayItem, ctx: &RowCtx<'_>) -> ListItem<'static> {
        // In drag mode, dim everything except the dragged task.
        let is_dragged = ctx
            .drag_task_id
            .is_some_and(|drag_id| matches!(item, DisplayItem::Task(t) if t.id == *drag_id));
        let dim = if ctx.drag_task_id.is_some() && !is_dragged {
            Modifier::DIM
        } else {
            Modifier::empty()
        };

        let row = match item {
            DisplayItem::DateHeader(label) => self.date_header_row(label, ctx, dim),
            DisplayItem::AreaHeader(title) => self.area_header_row(title, ctx, dim),
            DisplayItem::ProjectHeader(title) => self.project_header_row(title, ctx, dim),
            DisplayItem::Hint(text) => self.hint_row(text, dim),
            DisplayItem::StatusGroupHeader(id) => self.status_group_header_row(*id, ctx, dim),
            DisplayItem::Task(t) if t.is_header() => self.task_header_row(t, dim),
            DisplayItem::Task(t) => self.task_row(t, ctx, dim),
            DisplayItem::TrashedProject(p) => self.trashed_project_row(p, ctx, dim),
            DisplayItem::LoggedProject(p) => self.logged_project_row(p, ctx, dim),
            DisplayItem::SomedayProject(p) => self.someday_project_row(p, ctx, dim),
            DisplayItem::Spacer => ListItem::new(""),
        };
        // Marked for a bulk action (`add-cli-multi-select`).
        match item {
            DisplayItem::Task(t) if self.marks.contains(&t.id) => {
                row.style(ratatui::style::Style::default().bg(self.current_theme.bg_selected))
            }
            _ => row,
        }
    }

    /// A trashed project as a selectable row: project glyph, name, and the
    /// same trailing metadata a trashed task carries.
    fn trashed_project_row(
        &self,
        p: &crate::models::Project,
        ctx: &RowCtx<'_>,
        dim: Modifier,
    ) -> ListItem<'static> {
        let meta = self.trash_meta_for_project(p);
        let meta_spans = self.trash_meta_spans(&meta, dim);
        let meta_width: usize = meta_spans.iter().map(|s| s.content.width()).sum();
        // glyph(2) + name; the metadata is protected, the name gives way.
        let prefix_width = 4;
        let (max_name_width, _) =
            split_row_widths(ctx.available_width, prefix_width, 0, meta_width);
        let name = truncate_title(&normalize_emoji_for_display(&p.name), max_name_width);
        let mut parts = vec![
            Span::styled(
                "  \u{F0C2A} ",
                Style::default()
                    .fg(self.current_theme.warning)
                    .add_modifier(dim),
            ),
            Span::styled(
                name,
                Style::default()
                    .fg(self.current_theme.text_primary)
                    .add_modifier(dim),
            ),
        ];
        parts.extend(meta_spans);
        ListItem::new(Line::from(parts))
    }

    /// The trailing "  · Trashed 3d ago · purges in 27d · context" spans; the
    /// context is dimmed further when its container is itself in the Trash.
    fn trash_meta_spans(
        &self,
        meta: &crate::app::task_logic::TrashRowMeta,
        dim: Modifier,
    ) -> Vec<Span<'static>> {
        let base = Style::default()
            .fg(self.current_theme.text_tertiary)
            .add_modifier(Modifier::ITALIC | dim);
        let mut spans = vec![Span::styled(format!("  · {}", meta.timing), base)];
        if let Some((context, container_trashed)) = &meta.context {
            let style = if *container_trashed {
                base.add_modifier(Modifier::DIM)
            } else {
                base
            };
            spans.push(Span::styled(format!(" · {context}"), style));
        }
        spans
    }

    /// Date headers: calendar icon + label with an extending rule. Today's
    /// Arrived header (label led by the arrival marker) shows the marker as
    /// its icon instead.
    fn date_header_row(&self, label: &str, ctx: &RowCtx<'_>, dim: Modifier) -> ListItem<'static> {
        let (icon, icon_colour, label) = match label.strip_prefix(GLYPH_ARRIVED) {
            Some(rest) => (GLYPH_ARRIVED, self.current_theme.warning, rest.trim_start()),
            None => ("\u{F00ED}", self.current_theme.accent_primary, label),
        };
        let label_len = label.width() + 4; // icon + spaces
        let remaining_width = ctx.available_width.saturating_sub(label_len + 1);
        let line = "─".repeat(remaining_width);
        ListItem::new(Line::from(vec![
            Span::styled(
                format!("{icon} "),
                Style::default().fg(icon_colour).add_modifier(dim),
            ),
            Span::styled(
                label.to_string(),
                Style::default()
                    .add_modifier(Modifier::BOLD | dim)
                    .fg(self.current_theme.accent_primary),
            ),
            Span::raw(" "),
            Span::styled(
                line,
                Style::default()
                    .fg(self.current_theme.text_tertiary)
                    .add_modifier(dim),
            ),
        ]))
    }

    /// `  · <area> › <project>` (either part alone when the other is unset).
    fn area_project_context(&self, t: &Task) -> Option<String> {
        let project = t
            .project_id
            .as_deref()
            .and_then(|pid| self.data.projects.iter().find(|p| p.id == pid));
        let area_id = t
            .area_id
            .as_deref()
            .or_else(|| project.and_then(|p| p.area_id.as_deref()));
        let area = area_id.and_then(|aid| self.data.areas.iter().find(|a| a.id == aid));
        let parts: Vec<String> = [
            area.map(|a| a.name.as_str()),
            project.map(|p| p.name.as_str()),
        ]
        .into_iter()
        .flatten()
        .map(normalize_emoji_for_display)
        .collect();
        (!parts.is_empty()).then(|| format!("  · {}", parts.join(" › ")))
    }

    /// `  · <project>` on a top-level row outside Active in a grouped area or
    /// collection, where no project header frames it; `  · <area> › <project>`
    /// on every top-level row of a grouped (flat) tag list.
    fn status_group_context(&self, t: &Task, ctx: &RowCtx<'_>, is_child: bool) -> Option<String> {
        use crate::core::status_groups::StatusGroupId;
        if ctx.flat_context && !is_child {
            return self.area_project_context(t);
        }
        if !ctx.grouped_context
            || is_child
            || App::status_section_at(ctx.items, ctx.idx) == StatusGroupId::ACTIVE
        {
            return None;
        }
        let pid = t.project_id.as_deref()?;
        let project = self.data.projects.iter().find(|p| p.id == pid)?;
        Some(format!(
            "  · {}",
            normalize_emoji_for_display(&project.name)
        ))
    }

    /// Status group headers: the sidebar list's glyph and label with an
    /// extending rule (Upcoming, Someday / Maybe).
    fn status_group_header_row(
        &self,
        id: crate::core::status_groups::StatusGroupId,
        ctx: &RowCtx<'_>,
        dim: Modifier,
    ) -> ListItem<'static> {
        use crate::app::display::glyphs::{gtd_box_glyph, gtd_box_long_label};
        use crate::core::status_groups::{STATUS_GROUPS, group};
        let Some(list) = group(STATUS_GROUPS, id).and_then(|g| g.list) else {
            return ListItem::new("");
        };
        let label = gtd_box_long_label(list);
        let remaining_width = ctx.available_width.saturating_sub(label.width() + 4);
        let style = Style::default()
            .fg(self.current_theme.accent_primary)
            .add_modifier(dim);
        ListItem::new(Line::from(vec![
            Span::styled(format!("{} ", gtd_box_glyph(list)), style),
            Span::styled(label.to_string(), style.add_modifier(Modifier::BOLD)),
            Span::raw(" "),
            Span::styled(
                "─".repeat(remaining_width),
                Style::default()
                    .fg(self.current_theme.text_tertiary)
                    .add_modifier(dim),
            ),
        ]))
    }

    /// Area headers: bold text padded to full width, so no stale cells survive
    /// ratatui's diff.
    fn area_header_row(&self, title: &str, ctx: &RowCtx<'_>, dim: Modifier) -> ListItem<'static> {
        let clean_title = normalize_emoji_for_display(title);
        let padded = format!(
            "{:<width$}",
            clean_title,
            width = ctx.available_width.saturating_sub(2)
        );
        ListItem::new(Span::styled(
            padded,
            Style::default()
                .add_modifier(Modifier::BOLD | dim)
                .fg(self.current_theme.info),
        ))
    }

    /// Project headers: title with a rule extending to the right edge.
    fn project_header_row(
        &self,
        title: &str,
        ctx: &RowCtx<'_>,
        dim: Modifier,
    ) -> ListItem<'static> {
        let clean_title = normalize_emoji_for_display(title);
        let title_len = clean_title.width();
        let remaining_width = ctx.available_width.saturating_sub(title_len + 1);
        let line = "─".repeat(remaining_width);

        ListItem::new(Line::from(vec![
            Span::styled(
                clean_title,
                Style::default()
                    .fg(self.current_theme.warning)
                    .add_modifier(dim),
            ),
            Span::raw(" "),
            Span::styled(
                line,
                Style::default()
                    .fg(self.current_theme.text_tertiary)
                    .add_modifier(dim),
            ),
        ]))
    }

    /// Faded hint line — non-selectable informational text.
    fn hint_row(&self, text: &str, dim: Modifier) -> ListItem<'static> {
        ListItem::new(Line::from(Span::styled(
            format!("  {text}"),
            Style::default()
                .fg(self.current_theme.text_tertiary)
                .add_modifier(Modifier::ITALIC | dim),
        )))
    }

    /// A task flagged as a header renders as a left-aligned accent label —
    /// no checkbox, no metadata, visual-only divider.
    fn task_header_row(&self, t: &Task, dim: Modifier) -> ListItem<'static> {
        let clean_title = normalize_emoji_for_display(&t.title);
        ListItem::new(Line::from(Span::styled(
            clean_title,
            Style::default()
                .fg(self.current_theme.accent_primary)
                .add_modifier(Modifier::BOLD | dim),
        )))
    }

    /// The task row proper.
    fn task_row(&self, t: &Task, ctx: &RowCtx<'_>, outer_dim: Modifier) -> ListItem<'static> {
        // Rows in the Inbox's "Left Inbox" section fade and carry a trailing
        // reason. Gated on the section's marked clone — the same task renders
        // normally in the live list and wherever it went.
        let departure_reason = if ctx.inbox_view && t.is_inbox_departure {
            self.inbox_watch.reason_for(&t.id)
        } else {
            None
        };
        // Away marker (`cli-subtasks`): in a GTD list, a child placed in a
        // different list by its own status/date fades and names that list.
        // Still focusable and actionable.
        let away = if ctx.trash_view || departure_reason.is_some() {
            None
        } else {
            self.away_list(t)
        };
        // Context parents (subtask-context QoL) fade the whole row: they're in
        // the view only to anchor a matched subtask, though they behave like
        // any other row.
        let faded = t.is_context_parent || departure_reason.is_some() || away.is_some();
        let dim = if faded {
            outer_dim | Modifier::DIM
        } else {
            outer_dim
        };

        let text_style = if t.is_completed || faded {
            Style::default()
                .fg(self.current_theme.text_tertiary)
                .add_modifier(dim)
        } else {
            Style::default()
                .fg(self.current_theme.text_primary)
                .add_modifier(dim)
        };

        // In Trash a subtask indents only under its same-batch parent; one
        // trashed alone is a top-level row there. Elsewhere a subtask whose
        // parent is missing locally is a standalone top-level row.
        // The Logbook is one row per completion, by date: never nested.
        let is_child = if ctx.trash_view {
            self.trash_row_is_nested(t)
        } else {
            !ctx.logbook_view && self.renders_as_child(t)
        };
        let indent_extra = if is_child { 2 } else { 0 };
        let mut line_parts = self.task_row_lead(t, ctx, dim, is_child);

        let widths = self.task_row_widths(t);

        // Parent progress badge " n/m" (add-subtask-ui D2), shown on top-level
        // rows that have children. Collapsed groups (Enter toggle) mark it with
        // a fold chevron: " ▸ n/m" instead of " n/m".
        let progress = if is_child {
            None
        } else {
            subtask_progress(&self.data.tasks, &t.id)
        };
        let folded = if ctx.logbook_view {
            // A logged parent's manifest opens with Enter; closed by default.
            !self.task_list.open_logbook_manifests.contains(&t.id)
        } else {
            self.task_list.collapsed_subtask_parents.contains(&t.id)
        };
        let progress_badge = progress.map(|(done, total)| {
            if folded {
                format!(" \u{25B8} {done}/{total}")
            } else {
                format!(" {done}/{total}")
            }
        });
        let progress_extra = progress_badge
            .as_ref()
            .map_or(0, |badge| badge.chars().count());

        // "Left Inbox" rows carry a trailing "  · <reason>". The reason is
        // protected: its width is booked out of the row budget *before* the
        // title is truncated, so the title is what gives way — the full title
        // is still readable in the info pane, the reason is not shown anywhere
        // else. Trash rows reuse the same slot for their metadata.
        let trash_meta = ctx.trash_view.then(|| self.trash_meta_for_task(t));
        let trash_spans = trash_meta
            .as_ref()
            .map(|meta| self.trash_meta_spans(meta, dim))
            .unwrap_or_default();
        let reason_text = departure_reason
            .as_ref()
            .map(|reason| format!("  · {reason}"))
            .or_else(|| away.map(|list| format!("  · {}", gtd_box_short_label(list))))
            .or_else(|| ctx.logbook_view.then(|| logbook_breadcrumb(t)).flatten())
            .or_else(|| self.status_group_context(t, ctx, is_child));
        let reason_full_width = reason_text.as_deref().map_or(0, UnicodeWidthStr::width)
            + trash_spans.iter().map(|s| s.content.width()).sum::<usize>();

        // prefix_width: [subtask indent] + flag(2) + checkbox(2) = 4
        let prefix_width = 4 + widths.defer + indent_extra;
        let right_width = widths.tag + widths.due + progress_extra;
        let (max_title_width, reason_budget) = split_row_widths(
            ctx.available_width,
            prefix_width,
            right_width,
            reason_full_width,
        );

        let display_title = truncate_title(&t.title, max_title_width);
        line_parts.push(Span::styled(display_title.clone(), text_style));

        // Subtask progress badge " n/m" on parent rows.
        if let (Some((done, total)), Some(badge)) = (progress, progress_badge) {
            let badge_color = if done == total {
                self.current_theme.success
            } else {
                self.current_theme.text_tertiary
            };
            line_parts.push(Span::styled(
                badge,
                Style::default().fg(badge_color).add_modifier(dim),
            ));
        }

        self.push_tag_pills(&mut line_parts, t, dim);

        // The departure reason renders *before* the due-date block: that block
        // right-pads to the pane edge, so anything appended after it falls off
        // the row.
        let reason_display = reason_text
            .filter(|_| reason_budget > 0)
            .map(|text| truncate_to_width(&text, reason_budget));
        let mut reason_extra = reason_display.as_deref().map_or(0, UnicodeWidthStr::width);
        if let Some(text) = reason_display {
            line_parts.push(Span::styled(
                text,
                Style::default()
                    .fg(self.current_theme.text_tertiary)
                    .add_modifier(Modifier::ITALIC | dim),
            ));
        }
        // Trash metadata: shown whole when it fits the protected budget,
        // otherwise dropped rather than clipped mid-word.
        let trash_width: usize = trash_spans.iter().map(|s| s.content.width()).sum();
        if trash_width > 0 && trash_width <= reason_budget {
            reason_extra += trash_width;
            line_parts.extend(trash_spans);
        }

        // `left_width` must account for every span rendered before the due
        // block, or the padding overruns and the date falls off the row.
        let left_width =
            prefix_width + display_title.len() + widths.tag + progress_extra + reason_extra;
        self.push_due_block(&mut line_parts, t, ctx, dim, left_width);

        ListItem::new(Line::from(line_parts))
    }

    /// Everything left of the title: subtask branch guide, flag column, status
    /// glyph, and the defer-date badge.
    fn task_row_lead(
        &self,
        t: &Task,
        ctx: &RowCtx<'_>,
        dim: Modifier,
        is_child: bool,
    ) -> Vec<Span<'static>> {
        let mut line_parts = Vec::new();

        // Subtasks (add-subtask-ui D3) render indented beneath their parent
        // with a tree-branch guide: ├ while more siblings follow, ╰ (rounded)
        // on the last. Children are contiguous under their parent, so peeking
        // at the next display item is enough to spot the last sibling.
        if is_child {
            let has_next_sibling = matches!(
                ctx.items.get(ctx.idx + 1),
                Some(DisplayItem::Task(n)) if n.parent_id == t.parent_id
            );
            let connector = if has_next_sibling {
                "  \u{251C}" // "  ├"
            } else {
                "  \u{2570}" // "  ╰"
            };
            line_parts.push(Span::styled(
                connector,
                Style::default()
                    .fg(self.current_theme.text_tertiary)
                    .add_modifier(dim),
            ));
        }

        // Flag column is 2 wide on root rows, 1 on subtask rows (tighter gap
        // after the branch guide).
        if t.is_flagged && !t.is_completed {
            line_parts.push(Span::styled(
                if is_child { "\u{F0240}" } else { "\u{F0240} " },
                Style::default()
                    .fg(self.current_theme.warning)
                    .add_modifier(dim),
            ));
        } else {
            line_parts.push(Span::raw(if is_child { " " } else { "  " }));
        }
        line_parts.push(Span::styled(
            format!("{} ", status_glyph(t)),
            self.status_style(t, dim),
        ));

        // Defer date badge (before title) — only show if the date is future.
        // An arrived row shows the arrival marker in its place.
        if !t.is_completed
            && let Some(start_date) = &t.start_date
            && is_future_date(start_date)
        {
            let formatted_start = Self::format_due_date(start_date);
            line_parts.push(Span::styled(
                format!("\u{F017} {formatted_start} "),
                Style::default()
                    .fg(self.current_theme.success)
                    .add_modifier(dim),
            ));
        } else if self.shows_arrival_marker(t) {
            line_parts.push(Span::styled(
                format!("{GLYPH_ARRIVED} "),
                Style::default()
                    .fg(self.current_theme.warning)
                    .add_modifier(dim),
            ));
        }

        line_parts
    }

    /// The arrival marker (`update-today-arrivals` D4): an open arrived row
    /// without the Today status, in every view it appears in.
    fn shows_arrival_marker(&self, t: &Task) -> bool {
        crate::core::gtd::shows_arrival(
            t,
            chrono::Local::now().date_naive(),
            self.sync.arrivals_since,
        )
    }

    /// Status-glyph colour. Mirrors the frontend's completion-ring precedence:
    /// completed > overdue > becoming due (amber) > waiting > today >
    /// someday > default.
    fn status_style(&self, t: &Task, dim: Modifier) -> Style {
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let colour = if t.is_completed {
            self.current_theme.task_ring_completed
        } else if t.is_overdue {
            self.current_theme.task_ring_overdue
        } else if crate::core::plans::is_becoming_due(t, &today) {
            self.current_theme.warning
        } else if t.is_waiting_for {
            self.current_theme.accent_primary
        } else if t.is_in_today {
            self.current_theme.warning
        } else if t.is_in_someday_maybe {
            self.current_theme.accent_primary
        } else {
            self.current_theme.text_tertiary
        };
        Style::default().fg(colour).add_modifier(dim)
    }

    /// Widths reserved around the title, so it can be truncated to fit.
    fn task_row_widths(&self, t: &Task) -> RowWidths {
        let defer = if t.is_completed {
            0
        } else if let Some(ref sd) = t.start_date
            && is_future_date(sd)
        {
            // icon + space + date + trailing space
            Self::format_due_date(sd).len() + 3
        } else if self.shows_arrival_marker(t) {
            2 // marker + trailing space
        } else {
            0
        };

        let tag = if t.tags.is_empty() {
            0
        } else {
            // Each pill: glyph + space + up-to-2-char abbrev = 4 cells.
            // Plus 1 leading space before the run and 1 between pills.
            1 + t
                .tags
                .iter()
                .map(|tag| 2 + tag.name.chars().take(2).count())
                .sum::<usize>()
                + t.tags.len().saturating_sub(1)
        };

        let due = if !t.is_completed
            && let Some(due_date) = t.due_date.as_ref()
        {
            let formatted = Self::format_due_date(due_date);
            format!("\u{F11E} {formatted}").len() + 1 // +1 minimum spacing
        } else {
            0
        };

        RowWidths { defer, tag, due }
    }

    /// Tag indicators: tag icon + 2-char abbreviation, fg-only (no bg tricks).
    fn push_tag_pills(&self, line_parts: &mut Vec<Span<'static>>, t: &Task, dim: Modifier) {
        if t.tags.is_empty() {
            return;
        }
        line_parts.push(Span::raw(" "));
        for (ti, tag) in t.tags.iter().enumerate() {
            let tag_color = hex_to_color(tag.display_color().unwrap_or("#6b7280"))
                .unwrap_or(self.current_theme.text_tertiary);
            let abbrev: String = tag.name.chars().take(2).collect::<String>().to_uppercase();
            let tag_style = Style::default().fg(tag_color).add_modifier(dim);
            line_parts.push(Span::styled(format!("\u{F02B} {abbrev}"), tag_style));
            if ti < t.tags.len() - 1 {
                line_parts.push(Span::raw(" "));
            }
        }
    }

    /// The right-aligned due-date block. Pads out to the pane edge, so nothing
    /// may be appended after it.
    fn push_due_block(
        &self,
        line_parts: &mut Vec<Span<'static>>,
        t: &Task,
        ctx: &RowCtx<'_>,
        dim: Modifier,
        left_width: usize,
    ) {
        if t.is_completed {
            return;
        }
        let Some(due_date) = &t.due_date else {
            return;
        };

        let formatted_date = Self::format_due_date(due_date);
        let due_color = if t.is_overdue {
            self.current_theme.error
        } else {
            self.current_theme.info
        };
        let due_text = format!("\u{F11E} {formatted_date}");
        let due_display_width = due_text.len();

        if left_width + due_display_width < ctx.available_width {
            let padding = " ".repeat(ctx.available_width - left_width - due_display_width);
            line_parts.push(Span::raw(padding));
        } else {
            line_parts.push(Span::raw(" "));
        }
        line_parts.push(Span::styled(
            due_text,
            Style::default().fg(due_color).add_modifier(dim),
        ));
    }
}

/// Task completion circles using Nerd Font Material Design icons:
/// 󰄰 (U+F0130) `checkbox_blank_circle_outline`,
/// 󰄴 (U+F0134) `checkbox_marked_circle_outline`.
const fn status_glyph(t: &Task) -> &'static str {
    if t.is_completed {
        "\u{F0134}" // checkbox_marked_circle
    } else if t.is_waiting_for {
        "\u{F1ADF}" // waiting icon
    } else if t.is_delegated {
        "\u{F2BE}" // delegated icon
    } else if t.is_in_today {
        "\u{F09A4}" // star_circle_outline (today)
    } else if t.is_in_someday_maybe {
        "\u{F1978}" // someday icon
    } else {
        "\u{F0130}" // checkbox_blank_circle
    }
}

/// Whether an ISO date-or-datetime string is strictly after today. Compared as
/// text on the date part, which is what the badge has always done.
fn is_future_date(date: &str) -> bool {
    let date_part = date.split('T').next().unwrap_or(date);
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    date_part > today.as_str()
}

/// Clip a title to `max_width`, appending an ellipsis. Widths are **byte**
/// lengths here — see the module doc.
fn truncate_title(title: &str, max_width: usize) -> String {
    if title.len() > max_width && max_width > 1 {
        let mut truncated: String = title.chars().take(max_width.saturating_sub(1)).collect();
        if truncated.ends_with(' ') {
            truncated.pop();
            truncated.push('…');
            truncated.push(' ');
        } else {
            truncated.push('…');
        }
        truncated
    } else {
        title.to_string()
    }
}

/// Cells of title kept when a departure reason is competing for the same row.
const MIN_TITLE_WIDTH: usize = 8;
/// Below this a reason span cannot show even one character past its `"  · "`
/// lead-in, so it is dropped rather than rendered as a stub.
const MIN_REASON_WIDTH: usize = 5;

/// Split a task row's spare width between its title and its trailing "Left
/// Inbox" departure reason.
///
/// The reason wins by default — it is booked out first and the title absorbs
/// the truncation, because the full title is still readable in the info pane
/// while the reason is not shown anywhere else. Only when that would leave the
/// title under [`MIN_TITLE_WIDTH`] does the reason start to shrink, and it is
/// dropped outright once it can no longer carry any text.
///
/// Returns `(title_width, reason_width)` in display cells. `reason_width` is
/// the *full* display width of the reason span (lead-in included), or 0.
fn split_row_widths(
    available_width: usize,
    prefix_width: usize,
    right_width: usize,
    reason_width: usize,
) -> (usize, usize) {
    let budget = available_width.saturating_sub(prefix_width + right_width);
    if reason_width == 0 {
        return (budget, 0);
    }
    if budget.saturating_sub(reason_width) >= MIN_TITLE_WIDTH {
        return (budget - reason_width, reason_width);
    }
    let reason = budget.saturating_sub(MIN_TITLE_WIDTH);
    if reason < MIN_REASON_WIDTH {
        (budget, 0)
    } else {
        (budget - reason, reason)
    }
}

/// A logged subtask's Logbook breadcrumb `  ↳ <parent>`: the parent title
/// the server captured when the subtask was logged (`loggedParentTitle`),
/// never the live parent's; nothing when the field is absent.
fn logbook_breadcrumb(t: &Task) -> Option<String> {
    t.parent_id.as_ref()?;
    t.logged_parent_title
        .as_deref()
        .map(|title| format!("  \u{21B3} {}", normalize_emoji_for_display(title)))
}

/// Clip `s` to at most `max` display cells, marking elision with `…`.
///
/// Width-aware (unlike the byte-length title truncation above it) because the
/// reason span is the piece that must be guaranteed to fit.
fn truncate_to_width(s: &str, max: usize) -> String {
    if UnicodeWidthStr::width(s) <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut width = 0usize;
    for c in s.chars() {
        let cw = UnicodeWidthChar::width(c).unwrap_or(0);
        if width + cw > max - 1 {
            break;
        }
        out.push(c);
        width += cw;
    }
    out.push('…');
    out
}

#[cfg(test)]
mod tests;

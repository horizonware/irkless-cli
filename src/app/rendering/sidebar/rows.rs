//! One sidebar row. `sidebar_item_content` produces the plain label for an
//! item; the `*_row` helpers take over for the item kinds that need a
//! `Line`-based layout (right-aligned count badges, tinted tag glyphs,
//! coloured review-category dots).

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::ListItem,
};
use unicode_width::UnicodeWidthStr;

use super::super::super::{
    App, ForecastInterval, LogbookDateFilter, ReviewCategory, SidebarItem, SidebarView, TrashBand,
    completion_to_circle, hex_to_color,
};
use crate::emoji::normalize_emoji_for_display;

impl App {
    /// The plain label for a sidebar item. GTD-box variants take the canonical
    /// "{glyph} {label}" string from `super::glyphs` (shared with the leap
    /// overlay, task-pane title, etc.); the rest are bespoke.
    pub(super) fn sidebar_item_content(&self, item: &SidebarItem, area_width: u16) -> String {
        if let Some(label) = item
            .gtd_box()
            .map(crate::app::display::glyphs::gtd_box_label_with_glyph)
        {
            return label;
        }
        match item {
            SidebarItem::Divider => "─".repeat(area_width.saturating_sub(4) as usize),
            SidebarItem::Plan(id) => self.data.plans.iter().find(|p| p.id == *id).map_or_else(
                || {
                    crate::app::display::glyphs::gtd_box_label_with_glyph(
                        crate::core::gtd::GtdBox::Today,
                    )
                },
                crate::app::task_logic::plan_view::plan_label,
            ),
            SidebarItem::Area(id) => {
                if let Some(a) = self.data.areas.iter().find(|a| &a.id == id) {
                    let glyph = if self.focus_area() == Some(id.as_str()) {
                        "\u{25C9}"
                    } else if self.sidebar.collapsed_areas.contains(id) {
                        "\u{F03D7}"
                    } else {
                        "\u{F03D6}"
                    };
                    format!("{} {}", glyph, normalize_emoji_for_display(&a.name))
                } else {
                    "\u{F03D7} Unknown Area".to_string()
                }
            }
            SidebarItem::Project(id) => {
                if let Some(p) = self.data.projects.iter().find(|p| &p.id == id) {
                    let circle = self.project_circle(p);
                    let suffix = project_row_suffix(p);
                    // Indent projects inside areas more
                    if p.area_id.is_some() {
                        format!(
                            "   {} {}{suffix}",
                            circle,
                            normalize_emoji_for_display(&p.name)
                        )
                    } else {
                        format!(
                            "{} {}{suffix}",
                            circle,
                            normalize_emoji_for_display(&p.name)
                        ) // Area-less: align with area icons
                    }
                } else {
                    "    Unknown Project".to_string()
                }
            }
            SidebarItem::Tag(id) => {
                // Tags handled separately below for Line-based rendering
                format!(
                    "\u{F02B} {}",
                    if let Some(tag) = self.data.tags.iter().find(|t| &t.id == id) {
                        &tag.name
                    } else {
                        "Unknown"
                    }
                )
            }
            SidebarItem::Collection(id) => {
                if let Some(c) = self.data.collections.iter().find(|c| &c.id == id) {
                    // The web app lets users pick per-collection emoji
                    // icons; the CLI deliberately uses one uniform
                    // Nerd Font folder glyph instead.
                    format!("\u{F024B} {}", normalize_emoji_for_display(&c.name))
                } else {
                    "\u{F024B} Unknown Collection".to_string()
                }
            }
            SidebarItem::ReviewHeader(cat) => {
                let label = match cat {
                    ReviewCategory::NeverReviewed => "NEVER REVIEWED",
                    ReviewCategory::Overdue => "OVERDUE",
                    ReviewCategory::DueSoon => "DUE SOON",
                    ReviewCategory::ThisWeek => "THIS WEEK",
                    ReviewCategory::Upcoming => "UPCOMING",
                };
                label.to_string()
            }
            SidebarItem::Spacer => {
                String::new() // Empty line
            }
            SidebarItem::ReviewProject(id) => {
                if let Some(p) = self.data.projects.iter().find(|p| &p.id == id) {
                    let circle = self.project_circle(p);
                    let suffix = project_row_suffix(p);
                    format!(
                        " {} {}{suffix}",
                        circle,
                        normalize_emoji_for_display(&p.name)
                    )
                } else {
                    " Unknown Project".to_string()
                }
            }
            SidebarItem::LogbookFilter(_filter, label, _count) => {
                // Rendered as special Line below — return empty content for now
                label.clone()
            }
            // Rendered by `trash_row`; plain label as the fallback.
            SidebarItem::TrashBand(band) => band.label().to_string(),
            SidebarItem::TrashBack => {
                format!("\u{2039} {}", self.trash_back_label().unwrap_or_default())
            }
            SidebarItem::TrashBatch(_, label, _) => label.clone(),
            SidebarItem::ForecastPast => "\u{F054B} Past".to_string(),
            SidebarItem::ForecastCalendar => {
                // Calendar placeholder — rendered as special widget below
                String::new()
            }
            SidebarItem::ForecastInterval(interval, label) => {
                let icon = match interval {
                    ForecastInterval::Next14Days => "\u{F0679}", // md-calendar_range
                    ForecastInterval::Next30Days => "\u{F0679}", // md-calendar_range
                    ForecastInterval::ThisWeek => "\u{F0A33}",   // md-calendar_week
                    ForecastInterval::NextWeek => "\u{F0A34}",   // md-calendar_week_begin
                    ForecastInterval::ThisMonth => "\u{F0E17}",  // md-calendar_month
                    ForecastInterval::NextMonth => "\u{F1135}",  // md-calendar_arrow_right
                    ForecastInterval::ToEndOfYear => "\u{F166C}", // md-calendar_end
                };
                format!("{icon} {label}")
            }
            SidebarItem::ForecastExtend => "\u{F0415} Extend by 1 wk".to_string(),
            SidebarItem::ForecastFuture => "\u{F0B4E} Future".to_string(),
            // GTD-box variants are handled by the if-let above.
            SidebarItem::Inbox
            | SidebarItem::Today
            | SidebarItem::Scheduled
            | SidebarItem::Anytime
            | SidebarItem::SomedayMaybe
            | SidebarItem::WaitingFor
            | SidebarItem::Delegated => unreachable!(),
        }
    }

    /// Logbook filter: icon + label with a right-aligned count badge.
    pub(super) fn logbook_filter_row(
        &self,
        i: usize,
        item: &SidebarItem,
        pane_width: usize,
    ) -> Option<ListItem<'static>> {
        let SidebarItem::LogbookFilter(_filter, label, count) = item else {
            return None;
        };
        let is_active = i == self.sidebar.index;
        let icon = match _filter {
            LogbookDateFilter::ThisWeek => "\u{F0E7E}", // 󰹾 calendar week
            LogbookDateFilter::ThisMonth => "\u{F0E73}", // 󰹳 calendar month
            LogbookDateFilter::LastMonth => "\u{F0E73}",
            LogbookDateFilter::YearSoFar => "\u{F054B}", // 󰕋 history
            LogbookDateFilter::LastYear => "\u{F054B}",
            LogbookDateFilter::Older => "\u{F01BC}", // 󰆼 archive
            LogbookDateFilter::All => "\u{F0E4B}",   // 󰹋 calendar
        };
        let text_style = if is_active {
            Style::default()
                .add_modifier(Modifier::BOLD)
                .fg(self.current_theme.text_primary)
        } else {
            Style::default().fg(self.current_theme.text_secondary)
        };
        let count_str = count.to_string();
        let prefix = format!("{icon} {label}");
        let prefix_width = prefix.width();
        let count_width = count_str.width();
        let pad = pane_width.saturating_sub(prefix_width + count_width + 1);
        let count_style = if is_active {
            Style::default()
                .fg(self.current_theme.warning)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(self.current_theme.text_tertiary)
        };
        Some(ListItem::new(Line::from(vec![
            Span::styled(prefix, text_style),
            Span::raw(" ".repeat(pad)),
            Span::styled(count_str, count_style),
        ])))
    }

    /// Trash rows: the time bands with their live counts (icons as the
    /// Logbook filters), and one row per multi-row batch labelled by its root
    /// with the member count right-aligned.
    pub(super) fn trash_row(
        &self,
        i: usize,
        item: &SidebarItem,
        pane_width: usize,
    ) -> Option<ListItem<'static>> {
        if *item == SidebarItem::TrashBack {
            let style = if i == self.sidebar.index {
                Style::default()
                    .add_modifier(Modifier::BOLD)
                    .fg(self.current_theme.text_primary)
            } else {
                Style::default().fg(self.current_theme.text_tertiary)
            };
            let label = normalize_emoji_for_display(&self.trash_back_label().unwrap_or_default());
            return Some(ListItem::new(Line::from(Span::styled(
                format!("\u{2039} {label}"),
                style,
            ))));
        }
        let (icon, label, count) = match item {
            SidebarItem::TrashBand(band) => {
                let icon = match band {
                    TrashBand::LastHour => "\u{F0150}",  // 󰅐 clock
                    TrashBand::Today => "\u{F00F6}",     // 󰃶 calendar today
                    TrashBand::ThisWeek => "\u{F0E7E}",  // 󰹾 calendar week
                    TrashBand::ThisMonth => "\u{F0E73}", // 󰹳 calendar month
                    TrashBand::Older => "\u{F01BC}",     // 󰆼 archive
                    TrashBand::All => "\u{F01B4}",       // 󰆴 trash
                };
                (icon, band.label().to_string(), self.trash_band_count(*band))
            }
            SidebarItem::TrashBatch(_, label, count) => {
                ("\u{F0C2A}", normalize_emoji_for_display(label), *count)
            }
            _ => return None,
        };
        let is_active = i == self.sidebar.index;
        let text_style = if is_active {
            Style::default()
                .add_modifier(Modifier::BOLD)
                .fg(self.current_theme.text_primary)
        } else {
            Style::default().fg(self.current_theme.text_secondary)
        };
        let count_str = count.to_string();
        let prefix = format!("{icon} {label}");
        let pad = pane_width.saturating_sub(prefix.width() + count_str.width() + 1);
        let count_style = if is_active {
            Style::default()
                .fg(self.current_theme.warning)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(self.current_theme.text_tertiary)
        };
        Some(ListItem::new(Line::from(vec![
            Span::styled(prefix, text_style),
            Span::raw(" ".repeat(pad)),
            Span::styled(count_str, count_style),
        ])))
    }

    /// Tag row: tag glyph tinted with the tag's colour on the left, then a
    /// right-aligned outstanding-count badge (blank at 0).
    pub(super) fn tag_row(
        &self,
        i: usize,
        item: &SidebarItem,
        pane_width: usize,
    ) -> Option<ListItem<'static>> {
        let SidebarItem::Tag(id) = item else {
            return None;
        };
        let depth = self.get_tag_depth(id);
        let indent = "  ".repeat(depth);
        let tag_opt = self.data.tags.iter().find(|t| &t.id == id);
        let name = tag_opt.map_or("Unknown".to_string(), |t| t.name.clone());
        let glyph_color = tag_opt
            .and_then(|t| t.display_color())
            .and_then(hex_to_color)
            .unwrap_or(self.current_theme.text_tertiary);

        let text_style = if i == self.sidebar.index {
            Style::default()
                .add_modifier(Modifier::BOLD)
                .fg(self.current_theme.text_primary)
        } else {
            Style::default().fg(self.current_theme.text_secondary)
        };

        // Web/mac `TagCountPill` (IR-4/IR-10): when descendant tags add
        // tasks, the total with subtags (what the tag view lists) leads,
        // highlighted, and this tag's own count follows plain — `total 0`
        // when it has none of its own. Otherwise one plain count. Own sits
        // in the right column, so it lines up with a leaf's single count
        // down the tree.
        let (own, rollup) = self.tag_task_counts(id);
        let (total_g, own_g) = tag_pill_glyphs(own, rollup);
        let glyph = format!("{indent}\u{F02B}");
        let title = format!(" {name}");
        let label_display_width = glyph.width() + title.width();
        // Fixed slots — total (1 cell), gap, own (1 cell) — blank when
        // empty, so the columns line up across all tag rows. The gap also
        // keeps the font engine from fusing adjacent numeric-circle glyphs
        // (same caution as Lists badges).
        let badges_width = 3;
        let padding = pane_width
            .saturating_sub(label_display_width + badges_width + 1)
            .max(1);
        let slot = |g: &'static str, style: Style| {
            if g.is_empty() {
                Span::raw(" ")
            } else {
                Span::styled(g, style)
            }
        };

        let spans = vec![
            Span::styled(glyph, Style::default().fg(glyph_color)),
            Span::styled(title, text_style),
            Span::raw(" ".repeat(padding)),
            slot(
                total_g,
                Style::default()
                    .fg(self.current_theme.accent_primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            slot(
                own_g,
                Style::default().fg(self.current_theme.text_secondary),
            ),
        ];
        Some(ListItem::new(Line::from(spans)))
    }

    /// Review category header, prefixed with a status-coloured dot.
    pub(super) fn review_header_row(
        &self,
        item: &SidebarItem,
        content: &str,
        pane_width: usize,
    ) -> Option<ListItem<'static>> {
        let SidebarItem::ReviewHeader(cat) = item else {
            return None;
        };
        let (dot_color, _dot_char) = match cat {
            ReviewCategory::NeverReviewed | ReviewCategory::Overdue => {
                (self.current_theme.task_ring_overdue, "●")
            }
            ReviewCategory::DueSoon => (self.current_theme.task_ring_flagged, "●"),
            ReviewCategory::ThisWeek => (self.current_theme.info, "●"),
            ReviewCategory::Upcoming => (self.current_theme.task_ring_completed, "✓"),
        };
        let label = format!("● {content}");
        let label_width = label.width();
        let pad = pane_width.saturating_sub(label_width);
        Some(ListItem::new(Line::from(vec![
            Span::styled("● ", Style::default().fg(dot_color)),
            Span::styled(
                content.to_string(),
                Style::default()
                    .add_modifier(Modifier::BOLD)
                    .fg(self.current_theme.text_secondary),
            ),
            Span::raw(" ".repeat(pad)),
        ])))
    }

    /// Lists view only: GTD boxes and Projects get right-aligned count badges
    /// (outstanding + overdue). Other views keep their own layouts.
    pub(super) fn lists_count_row(
        &self,
        i: usize,
        item: &SidebarItem,
        content: &str,
        pane_width: usize,
    ) -> Option<ListItem<'static>> {
        if self.sidebar.view != SidebarView::Lists {
            return None;
        }
        let counts = match item {
            SidebarItem::Inbox => Some(self.inbox_counts()),
            SidebarItem::Today => Some(self.today_counts()),
            SidebarItem::Scheduled => Some(self.gtd_box_counts(|t| t.is_scheduled)),
            SidebarItem::Anytime => Some(self.gtd_box_counts(|t| t.is_anytime)),
            SidebarItem::SomedayMaybe => Some(self.gtd_box_counts(|t| t.is_in_someday_maybe)),
            SidebarItem::WaitingFor => Some(self.gtd_box_counts(|t| t.is_waiting_for)),
            SidebarItem::Delegated => Some(self.gtd_box_counts(|t| t.is_delegated)),
            SidebarItem::Project(id) => Some(self.project_counts(id)),
            SidebarItem::Plan(id) => self
                .data
                .plans
                .iter()
                .find(|p| p.id == *id)
                .map(|p| self.plan_counts(p)),
            _ => None,
        };
        let (total, overdue) = counts?;
        if total == 0 {
            return None;
        }
        let row_style = if i == self.sidebar.index {
            Style::default()
                .add_modifier(Modifier::BOLD)
                .fg(self.current_theme.text_primary)
        } else if self.reorder.sidebar_dimming || self.is_someday_project_row(item) {
            Style::default().add_modifier(Modifier::DIM)
        } else {
            Style::default().fg(self.current_theme.text_secondary)
        };
        let count_style = Style::default().fg(self.current_theme.accent_primary);
        let overdue_style = Style::default().fg(self.current_theme.error);
        let count_g = crate::app::display::glyphs::count_glyph(total);
        let overdue_g = if overdue > 0 {
            crate::app::display::glyphs::count_glyph(overdue)
        } else {
            ""
        };
        // Display width: each glyph is 1 cell. When both
        // glyphs are present we put a 1-cell gap between
        // them so the terminal font engine doesn't shrink
        // or fuse adjacent numeric-circle glyphs.
        let inter_badge_gap = usize::from(!overdue_g.is_empty());
        let badges_width = count_g.width() + inter_badge_gap + overdue_g.width();
        let content_w = content.width();
        // Keep a 1-cell gap between label and badges.
        let pad = pane_width
            .saturating_sub(content_w + badges_width + 1)
            .max(1);
        let mut spans = vec![
            Span::styled(content.to_string(), row_style),
            Span::raw(" ".repeat(pad)),
        ];
        // Overdue glyph (when present) leads so it catches
        // the eye first; total follows after a 1-cell gap.
        if !overdue_g.is_empty() {
            spans.push(Span::styled(overdue_g, overdue_style));
            spans.push(Span::raw(" "));
        }
        spans.push(Span::styled(count_g, count_style));
        Some(ListItem::new(Line::from(spans)))
    }
}

/// nf-md-numeric_0_circle: a parent tag's own count when only its subtags
/// carry tasks (`count_glyph(0)` is blank by design).
const ZERO_COUNT_GLYPH: &str = "\u{F0C9E}";

/// A tag row's `(total, own)` badge glyphs from `tag_task_counts` (web
/// `TagCountPill`, IR-4/IR-10): the total leads only when subtags add tasks,
/// and then own reads `0` rather than blank. Blank glyphs are empty slots.
fn tag_pill_glyphs(own: usize, rollup: Option<usize>) -> (&'static str, &'static str) {
    use crate::app::display::glyphs::count_glyph;
    match rollup.filter(|&total| total > own) {
        Some(total) if own == 0 => (count_glyph(total), ZERO_COUNT_GLYPH),
        Some(total) => (count_glyph(total), count_glyph(own)),
        None => ("", count_glyph(own)),
    }
}

/// ` 󰉀 · 7 Nov` after a project's name: the flag glyph of task rows when
/// flagged, the due date when set.
fn project_row_suffix(p: &crate::models::Project) -> String {
    let mut suffix = String::new();
    if p.is_flagged {
        suffix.push_str(" \u{F0240}");
    }
    if p.is_someday_maybe {
        suffix.push_str(" \u{263E}");
    }
    if let Some(due) = crate::core::commands::project_date_part(p.due_date.as_deref()) {
        suffix.push_str(" \u{00B7} ");
        suffix.push_str(&App::format_due_date(&due));
    }
    suffix
}

impl App {
    /// A Someday project's sidebar row, dimmed when not selected.
    pub(crate) fn is_someday_project_row(&self, item: &SidebarItem) -> bool {
        matches!(item, SidebarItem::Project(id) | SidebarItem::ReviewProject(id)
            if self.data.projects.iter().any(|p| p.id == *id && p.is_someday_maybe))
    }

    /// A completed project shows the completed-task glyph until the sweep
    /// logs it; an open one shows its task progress.
    fn project_circle(&self, p: &crate::models::Project) -> String {
        if p.is_completed {
            "\u{F0134}".to_string()
        } else {
            completion_to_circle(self.get_project_completion(&p.id)).to_string()
        }
    }
}

#[cfg(test)]
mod project_suffix_tests {
    use super::project_row_suffix;
    use crate::models::Project;

    #[test]
    fn flag_and_due_follow_the_name() {
        let plain = Project::default();
        assert_eq!(project_row_suffix(&plain), "");
        let marked = Project {
            is_flagged: true,
            due_date: Some("2020-03-07T00:00:00+00:00".to_string()),
            ..Project::default()
        };
        assert_eq!(project_row_suffix(&marked), " \u{F0240} \u{00B7} 2020");
    }

    #[test]
    fn someday_projects_carry_the_moon() {
        let someday = Project {
            is_someday_maybe: true,
            ..Project::default()
        };
        assert_eq!(project_row_suffix(&someday), " \u{263E}");
    }
}

#[cfg(test)]
mod tag_pill_tests {
    use super::{ZERO_COUNT_GLYPH, tag_pill_glyphs};
    use crate::app::display::glyphs::count_glyph;

    #[test]
    fn tag_pill_reads_total_then_own() {
        // Leaf tag: one count, in the own (right) column.
        assert_eq!(tag_pill_glyphs(3, None), ("", count_glyph(3)));
        // Parent whose subtags add tasks: `7 │ 2`.
        assert_eq!(
            tag_pill_glyphs(2, Some(7)),
            (count_glyph(7), count_glyph(2))
        );
        // No tasks of its own: `3 │ 0`, never a bare total.
        assert_eq!(
            tag_pill_glyphs(0, Some(3)),
            (count_glyph(3), ZERO_COUNT_GLYPH)
        );
        // Subtags add nothing: one plain count.
        assert_eq!(tag_pill_glyphs(4, Some(4)), ("", count_glyph(4)));
        // Nothing at all: no pill.
        assert_eq!(tag_pill_glyphs(0, Some(0)), ("", ""));
        assert_eq!(tag_pill_glyphs(0, None), ("", ""));
    }
}

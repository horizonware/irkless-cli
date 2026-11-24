//! Which GTD boxes a task appears in, and how they render as the Info pane's
//! stacked badge column.

use ratatui::{
    style::Style,
    text::{Line, Span},
};

use crate::theme;

/// GTD boxes a task currently appears in, ordered for display.
///
/// `is_in_inbox` and `is_anytime` are treated as default/fallback states —
/// the backend tends to leave them set even after a task has been promoted
/// to a more specific box (Today, Upcoming, Someday, Waiting, Delegated).
/// We suppress those two whenever any specific box also applies, so the
/// Info pane reflects the user's intent, not the raw flag soup.
///
/// Glyphs match `App::get_current_context_name` so the Info pane badges
/// look the same as the sidebar titles.
pub(super) fn gtd_boxes_for_task(task: &crate::models::Task) -> Vec<(&'static str, &'static str)> {
    use crate::app::display::glyphs::{
        GLYPH_ANYTIME, GLYPH_DELEGATED, GLYPH_INBOX, GLYPH_SCHEDULED, GLYPH_SOMEDAY_MAYBE,
        GLYPH_TODAY, GLYPH_WAITING_FOR,
    };
    let in_specific_box = task.is_in_today
        || task.is_scheduled
        || task.is_in_someday_maybe
        || task.is_waiting_for
        || task.is_delegated;

    // Short labels are intentionally narrower than the long sidebar
    // labels ("Waiting" vs "Waiting For") so the badge column stays
    // compact in the Info pane.
    let mut out = Vec::new();
    if task.is_in_inbox && !in_specific_box {
        out.push((GLYPH_INBOX, "Inbox"));
    }
    if task.is_in_today {
        out.push((GLYPH_TODAY, "Today"));
    }
    if task.is_scheduled {
        out.push((GLYPH_SCHEDULED, "Upcoming"));
    }
    if task.is_anytime && !in_specific_box {
        out.push((GLYPH_ANYTIME, "Anytime"));
    }
    if task.is_in_someday_maybe {
        out.push((GLYPH_SOMEDAY_MAYBE, "Someday"));
    }
    if task.is_waiting_for {
        out.push((GLYPH_WAITING_FOR, "Waiting"));
    }
    if task.is_delegated {
        out.push((GLYPH_DELEGATED, "Delegated"));
    }
    out
}

/// Build one styled line per GTD badge — used for the right-hand stacked
/// column in the Info pane location block. Each line is `glyph + space + label`
/// so the caller can right-align with `Alignment::Right` and the badges line
/// up neatly down the column.
pub(super) fn build_gtd_lines_stacked(
    boxes: &[(&'static str, &'static str)],
    theme: &theme::Theme,
) -> Vec<Line<'static>> {
    let glyph_style = Style::default().fg(theme.accent_primary);
    let label_style = Style::default().fg(theme.text_secondary);
    boxes
        .iter()
        .map(|(glyph, label)| {
            Line::from(vec![
                Span::styled(format!("{glyph} "), glyph_style),
                Span::styled((*label).to_string(), label_style),
            ])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{build_gtd_lines_stacked, gtd_boxes_for_task};
    use crate::models::Task;

    fn task_with_flags(flags: &[&str]) -> Task {
        let mut v = serde_json::json!({"id": "t1", "title": "Test"});
        for f in flags {
            v[*f] = serde_json::json!(true);
        }
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn no_gtd_flags_returns_empty() {
        let t = task_with_flags(&[]);
        assert!(gtd_boxes_for_task(&t).is_empty());
    }

    #[test]
    fn each_flag_maps_to_distinct_box_in_isolation() {
        let cases = [
            ("isInInbox", "Inbox"),
            ("isInToday", "Today"),
            ("isScheduled", "Upcoming"),
            ("isAnytime", "Anytime"),
            ("isInSomedayMaybe", "Someday"),
            ("isWaitingFor", "Waiting"),
            ("isDelegated", "Delegated"),
        ];
        for (flag, label) in cases {
            let t = task_with_flags(&[flag]);
            let boxes = gtd_boxes_for_task(&t);
            assert_eq!(boxes.len(), 1, "{flag} should produce 1 box");
            assert_eq!(boxes[0].1, label, "{flag} should map to {label}");
        }
    }

    #[test]
    fn inbox_is_suppressed_when_specific_box_also_set() {
        // Today, Upcoming, Someday, Waiting, Delegated all suppress Inbox.
        for specific in [
            "isInToday",
            "isScheduled",
            "isInSomedayMaybe",
            "isWaitingFor",
            "isDelegated",
        ] {
            let t = task_with_flags(&["isInInbox", specific]);
            let labels: Vec<&str> = gtd_boxes_for_task(&t).iter().map(|(_, l)| *l).collect();
            assert!(
                !labels.contains(&"Inbox"),
                "{specific} should suppress Inbox, got {labels:?}"
            );
        }
    }

    #[test]
    fn anytime_is_suppressed_when_specific_box_also_set() {
        for specific in [
            "isInToday",
            "isScheduled",
            "isInSomedayMaybe",
            "isWaitingFor",
            "isDelegated",
        ] {
            let t = task_with_flags(&["isAnytime", specific]);
            let labels: Vec<&str> = gtd_boxes_for_task(&t).iter().map(|(_, l)| *l).collect();
            assert!(
                !labels.contains(&"Anytime"),
                "{specific} should suppress Anytime, got {labels:?}"
            );
        }
    }

    #[test]
    fn inbox_alone_still_displays() {
        let t = task_with_flags(&["isInInbox"]);
        let labels: Vec<&str> = gtd_boxes_for_task(&t).iter().map(|(_, l)| *l).collect();
        assert_eq!(labels, vec!["Inbox"]);
    }

    #[test]
    fn anytime_alone_still_displays() {
        let t = task_with_flags(&["isAnytime"]);
        let labels: Vec<&str> = gtd_boxes_for_task(&t).iter().map(|(_, l)| *l).collect();
        assert_eq!(labels, vec!["Anytime"]);
    }

    #[test]
    fn inbox_and_anytime_together_with_no_specific_box_both_display() {
        let t = task_with_flags(&["isInInbox", "isAnytime"]);
        let labels: Vec<&str> = gtd_boxes_for_task(&t).iter().map(|(_, l)| *l).collect();
        assert_eq!(labels, vec!["Inbox", "Anytime"]);
    }

    #[test]
    fn today_alone_displays_just_today() {
        let t = task_with_flags(&["isInToday"]);
        let labels: Vec<&str> = gtd_boxes_for_task(&t).iter().map(|(_, l)| *l).collect();
        assert_eq!(labels, vec!["Today"]);
    }

    #[test]
    fn realistic_inbox_today_anytime_collapses_to_today() {
        // Mirrors the screenshot: backend left isInInbox + isAnytime set
        // when the user moved the task to Today. Display should show only Today.
        let t = task_with_flags(&["isInInbox", "isInToday", "isAnytime"]);
        let labels: Vec<&str> = gtd_boxes_for_task(&t).iter().map(|(_, l)| *l).collect();
        assert_eq!(labels, vec!["Today"]);
    }

    #[test]
    fn upcoming_with_anytime_collapses_to_upcoming() {
        let t = task_with_flags(&["isScheduled", "isAnytime"]);
        let labels: Vec<&str> = gtd_boxes_for_task(&t).iter().map(|(_, l)| *l).collect();
        assert_eq!(labels, vec!["Upcoming"]);
    }

    #[test]
    fn box_order_is_stable_when_multiple_specific_flags_set() {
        // Two specific flags can legitimately co-exist (e.g. Today + Waiting
        // For). Order in the output is fixed regardless of source flag order.
        let t = task_with_flags(&[
            "isDelegated",
            "isWaitingFor",
            "isInSomedayMaybe",
            "isScheduled",
            "isInToday",
        ]);
        let labels: Vec<&str> = gtd_boxes_for_task(&t).iter().map(|(_, l)| *l).collect();
        assert_eq!(
            labels,
            vec!["Today", "Upcoming", "Someday", "Waiting", "Delegated"],
        );
    }

    #[test]
    fn build_gtd_lines_stacked_empty_returns_no_lines() {
        let theme = crate::theme::get_theme("catppuccin-mocha");
        let lines = build_gtd_lines_stacked(&[], theme);
        assert!(lines.is_empty());
    }

    #[test]
    fn build_gtd_lines_stacked_one_line_per_box() {
        let theme = crate::theme::get_theme("catppuccin-mocha");
        let boxes = vec![("\u{F04CE}", "Today"), ("\u{F01D9}", "Anytime")];
        let lines = build_gtd_lines_stacked(&boxes, theme);
        assert_eq!(lines.len(), 2);
    }

    #[test]
    fn build_gtd_lines_stacked_each_line_width_is_glyph_space_label() {
        let theme = crate::theme::get_theme("catppuccin-mocha");
        let boxes = vec![("\u{F04CE}", "Today")];
        let lines = build_gtd_lines_stacked(&boxes, theme);
        // glyph(1) + space(1) + Today(5) = 7 cells
        assert_eq!(lines[0].width(), 7);
    }

    // Tests for `byte_cursor_to_char_index` live with the implementation
    // in `super::text_cursor`. Tests for `count_glyph` and the GTD-box
    // glyph mapping live with the implementations in `super::glyphs`.

    #[test]
    fn build_gtd_lines_stacked_widths_independent_per_label() {
        let theme = crate::theme::get_theme("catppuccin-mocha");
        let boxes = vec![
            ("\u{F01F0}", "Inbox"),     // 2 + 5 = 7
            ("\u{F0004}", "Delegated"), // 2 + 9 = 11
        ];
        let lines = build_gtd_lines_stacked(&boxes, theme);
        assert_eq!(lines[0].width(), 7);
        assert_eq!(lines[1].width(), 11);
    }
}

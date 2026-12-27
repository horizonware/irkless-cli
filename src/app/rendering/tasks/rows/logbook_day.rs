//! The Logbook's per-row completion day. Its headings are calendar periods
//! (`core::calendar_periods`), so each task and project row names its own
//! completion day, condensed, at the right edge (web `showCompletionDate`).

use ratatui::{
    style::{Modifier, Style},
    text::Span,
};
use unicode_width::UnicodeWidthStr;

use crate::app::App;
use crate::core::date_condense::{condensed_day, local_today};

/// A Logbook row's completion day, condensed (`17 Jul`, `17 Jul 2025`), by
/// the same day reading as its heading (`App::parse_completed_date`); `None`
/// outside the Logbook.
pub(super) fn logbook_completion_day(
    logbook_view: bool,
    completed_at: Option<&str>,
) -> Option<String> {
    if !logbook_view {
        return None;
    }
    let day = App::parse_completed_date(completed_at?)?;
    Some(condensed_day(day, local_today()))
}

impl App {
    /// `day` right-aligned to the pane edge in the tertiary colour, after
    /// `left_width` cells of row (at least one space between).
    pub(super) fn trailing_day_spans(
        &self,
        day: String,
        available_width: usize,
        left_width: usize,
        dim: Modifier,
    ) -> [Span<'static>; 2] {
        let pad = available_width
            .saturating_sub(left_width + day.width())
            .max(1);
        [
            Span::raw(" ".repeat(pad)),
            Span::styled(
                day,
                Style::default()
                    .fg(self.current_theme.text_tertiary)
                    .add_modifier(dim),
            ),
        ]
    }
}

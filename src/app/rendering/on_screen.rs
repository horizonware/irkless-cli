//! Which rows of a long list a frame has to build.

use ratatui::{layout::Rect, widgets::ListState};

/// The rows the list can show, so a long list costs no more than a screenful.
/// Every row is one line high, off screen too, which is all the list needs of
/// the others to place these.
pub(super) struct OnScreen {
    offset: usize,
    selected: Option<usize>,
    height: usize,
}

impl OnScreen {
    /// For a list drawn inside `area`. Ratatui starts at the offset
    /// and moves it just enough to show the selected row.
    pub(super) fn of(state: &ListState, rows: usize, area: Rect) -> Self {
        let last = rows.saturating_sub(1);
        Self {
            offset: state.offset().min(last),
            selected: state.selected().map(|row| row.min(last)),
            height: usize::from(area.height),
        }
    }

    pub(super) fn may_show(&self, row: usize) -> bool {
        (self.offset..self.offset + self.height).contains(&row)
            || (self.selected).is_some_and(|selected| row.abs_diff(selected) < self.height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{
        Terminal,
        backend::TestBackend,
        widgets::{Block, List, ListItem},
    };

    /// The list drawn from the rows that may show looks like the one drawn
    /// from all of them, and scrolls to the same place.
    #[test]
    fn leaving_out_the_other_rows_changes_nothing() {
        let draw = |rows: usize, offset: usize, selected: Option<usize>, all: bool| {
            let mut terminal = Terminal::new(TestBackend::new(12, 7)).unwrap();
            let mut state = ListState::default()
                .with_offset(offset)
                .with_selected(selected);
            terminal
                .draw(|f| {
                    let on_screen = OnScreen::of(&state, rows, f.area());
                    let items = (0..rows).map(|row| {
                        if all || on_screen.may_show(row) {
                            ListItem::new(format!("row {row}"))
                        } else {
                            ListItem::new("")
                        }
                    });
                    let list = List::new(items).block(Block::bordered());
                    f.render_stateful_widget(list, f.area(), &mut state);
                })
                .unwrap();
            (terminal.backend().buffer().clone(), state)
        };
        for rows in [0, 1, 4, 5, 6, 40] {
            for offset in [0, 1, 4, 20, 36, 39, 50] {
                for selected in (0..44).map(Some).chain([None]) {
                    assert_eq!(
                        draw(rows, offset, selected, false),
                        draw(rows, offset, selected, true),
                        "{rows} rows from {offset}, {selected:?} selected"
                    );
                }
            }
        }
    }

    #[test]
    fn a_long_list_builds_about_a_screenful() {
        let state = ListState::default()
            .with_offset(3000)
            .with_selected(Some(3010));
        let on_screen = OnScreen::of(&state, 5000, Rect::new(0, 0, 80, 50));
        let built = (0..5000).filter(|row| on_screen.may_show(*row)).count();
        assert!(built <= 150, "{built}");
    }
}

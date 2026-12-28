//! The cursors when the data under them is replaced by something the user
//! didn't do: another window's change or a pull. They stay on the same items,
//! not on the same row numbers.
//!
//! If the selected item left the list, the cursor goes to its neighbour. The
//! user may already be pressing a key meant for the item that was there, so
//! for a moment the keys that would act on the neighbour do nothing but say
//! so ([`App::holds_key_back`]). Moving about, other views and new tasks work
//! as always, and so does everything once that moment has passed.

use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{App, DisplayItem, InfoItem, InputMode, SidebarItem, SidebarView};

/// How long a key may still be meant for the item that went away.
const ON_ITS_WAY: Duration = Duration::from_millis(800);
/// After a key was held back: how long the keyboard has to be quiet. What
/// follows `e` is text for a form that didn't open, not commands.
const QUIET: Duration = Duration::from_millis(500);
/// The longest that goes on without a pause while one key repeats. Other keys
/// are typing, which is held for as long as it goes on.
const AT_MOST: Duration = Duration::from_secs(2);

/// What a task-pane row shows, whatever its place in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RowKey {
    Task(String),
    Project(String),
}

impl RowKey {
    /// `None` for a row the cursor never rests on.
    pub(crate) fn of(item: &DisplayItem, grouped: bool) -> Option<Self> {
        if !item.is_selectable(grouped) {
            return None;
        }
        match item {
            DisplayItem::Task(task) => Some(Self::Task(task.id.clone())),
            DisplayItem::TrashedProject(project)
            | DisplayItem::LoggedProject(project)
            | DisplayItem::SomedayProject(project) => Some(Self::Project(project.id.clone())),
            _ => None,
        }
    }
}

/// An info-pane row.
#[derive(Clone, Debug, PartialEq, Eq)]
enum InfoKey {
    Notes,
    Attachment(String),
    AttachFile,
}

/// Where the cursors are, by what they are on.
pub(crate) struct Place {
    view: SidebarView,
    sidebar: Vec<SidebarItem>,
    sidebar_at: usize,
    rows: Vec<Option<RowKey>>,
    row_at: Option<usize>,
    info: Option<InfoKey>,
}

/// What went away from under a cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lost {
    /// A row; the view is the same.
    Row,
    /// The selected view: another one shows now.
    View,
}

/// Holds back the keys that may be meant for an item that went away.
#[derive(Default)]
pub(crate) struct PlaceGuard {
    lost: Option<Lost>,
    /// `None` while a form or prompt is open: the time starts after it.
    until: Option<Instant>,
    /// A key that opens something to type in was held back; what is typed on
    /// belongs to it.
    holding: bool,
    /// When the first such key was.
    held_since: Option<Instant>,
    /// The last one; another than that starts the time again.
    last_held: Option<KeyCode>,
    /// The rows before they last moved by themselves, and when that was.
    moved: Option<(Instant, Vec<Option<RowKey>>)>,
}

impl PlaceGuard {
    fn lost_at(&mut self, now: Instant) -> Option<Lost> {
        let lost = self.lost?;
        if now < *self.until.get_or_insert(now + ON_ITS_WAY) {
            return Some(lost);
        }
        self.end_hold();
        None
    }

    /// No key is held back any more.
    fn end_hold(&mut self) {
        let moved = self.moved.take();
        *self = Self {
            moved,
            ..Self::default()
        };
    }

    /// The user went to another list: what comes is meant for that. Not if
    /// the view itself went: the next one down is another than they expect.
    pub(crate) fn end_for_another_list(&mut self) {
        // Those rows were the other list's.
        self.moved = None;
        if self.lost == Some(Lost::Row) {
            *self = Self::default();
        }
    }

    /// As if the first key had been held back `ago`.
    #[cfg(test)]
    fn held_first(&mut self, ago: Duration) {
        self.held_since = Instant::now().checked_sub(ago);
    }

    #[cfg(test)]
    pub(crate) fn expire(&mut self) {
        self.until = self.until.map(|_| Instant::now());
        self.moved = None;
    }
}

impl App {
    /// Where the cursors are now; for [`App::return_to`].
    pub(crate) fn place(&self) -> Place {
        Place {
            view: self.sidebar.view.clone(),
            sidebar: self.sidebar.items.clone(),
            sidebar_at: self.sidebar.index,
            rows: self.row_keys(),
            row_at: self.task_list.state.selected(),
            info: self.info_key(),
        }
    }

    pub(crate) fn row_keys(&self) -> Vec<Option<RowKey>> {
        let grouped = self.status_grouping_active();
        let items = self.get_grouped_tasks();
        items.iter().map(|i| RowKey::of(i, grouped)).collect()
    }

    fn info_key(&self) -> Option<InfoKey> {
        match self.info.items.get(self.info.state.selected()?)? {
            InfoItem::Notes => Some(InfoKey::Notes),
            InfoItem::AttachFile => Some(InfoKey::AttachFile),
            InfoItem::Attachment(at) => {
                let files = self.attachments_of(&self.info_parent()?);
                files.get(*at).map(|a| InfoKey::Attachment(a.id.clone()))
            }
        }
    }

    /// Put the cursors back after the data was replaced without the user
    /// having done it. Where something selected is gone, its neighbour is
    /// selected and the keys meant for it are held back.
    pub(crate) fn return_to(&mut self, place: &Place) {
        if self.sidebar.view != place.view {
            return;
        }
        let mut lost = None;
        let same_view = match self.nearest_sidebar_row(place) {
            Some((at, item_found)) => {
                self.sidebar.index = at;
                if !item_found || self.slot_changed(place, at) {
                    lost = Some(Lost::View);
                }
                item_found
            }
            None => {
                lost = (!place.sidebar.is_empty()).then_some(Lost::View);
                true
            }
        };
        let rows = self.row_keys();
        if same_view {
            if let Some((at, found)) = nearest_row(place, &rows) {
                self.task_list.state.select(Some(at));
                if !found && self.selected_column != 0 {
                    lost = lost.or(Some(Lost::Row));
                }
            }
        } else {
            let first = rows.iter().position(Option::is_some);
            self.task_list.state.select(Some(first.unwrap_or(0)));
        }
        self.update_info_items();
        let info_kept = self.return_to_info_row(place);
        if !info_kept && self.selected_column == 2 {
            lost = lost.or(Some(Lost::Row));
        }
        if rows != place.rows {
            self.click.forget();
            self.place_guard.moved = Some((Instant::now(), place.rows.clone()));
        }
        if let Some(lost) = lost {
            let now = matches!(self.input_mode, InputMode::Normal).then(Instant::now);
            self.place_guard.lost = Some(lost);
            self.place_guard.until = now.map(|now| now + ON_ITS_WAY);
            if self.chord.m || self.chord.c {
                // The first half of a chord for the item that went.
                self.chord.clear();
                self.place_guard.holding = true;
            }
        }
    }

    /// [`Self::return_to`] after a change of the user's own, such as an undo:
    /// it holds no key back, and ends no waiting either.
    pub(crate) fn return_to_after_own_change(&mut self, place: &Place) {
        let guard = std::mem::take(&mut self.place_guard);
        self.return_to(place);
        self.place_guard = guard;
    }

    /// The row of the sidebar item that was selected and `true`, else its
    /// nearest neighbour that is still there.
    fn nearest_sidebar_row(&self, place: &Place) -> Option<(usize, bool)> {
        nearest(&place.sidebar, place.sidebar_at, |old, _| {
            (!old.is_non_selectable())
                .then(|| {
                    self.sidebar
                        .items
                        .iter()
                        .position(|new| new.is_same_row(old))
                })
                .flatten()
        })
    }

    /// Today or a plan took the place of the other in the selected slot row.
    fn slot_changed(&self, place: &Place, at: usize) -> bool {
        let slot = |item: Option<&SidebarItem>| match item {
            Some(SidebarItem::Plan(id)) => Some(Some(id.clone())),
            Some(SidebarItem::Today) => Some(None),
            _ => None,
        };
        slot(self.sidebar.items.get(at)) != slot(place.sidebar.get(place.sidebar_at))
    }

    /// `false`: the info row that was selected is gone.
    fn return_to_info_row(&mut self, place: &Place) -> bool {
        let Some(info) = &place.info else { return true };
        let selected = self.info.state.selected();
        for at in 0..self.info.items.len() {
            self.info.state.select(Some(at));
            if self.info_key().as_ref() == Some(info) {
                return true;
            }
        }
        self.info.state.select(selected);
        false
    }

    /// In Normal mode, first thing: whether `key` may be meant for an item
    /// that just went away. It then does nothing, and the status line says so.
    pub(crate) fn holds_key_back(&mut self, key: KeyEvent) -> bool {
        let in_lists = matches!(self.input_mode, InputMode::Normal)
            && !self.theme_picker.visible
            && !self.show_help;
        if !in_lists {
            return false;
        }
        let now = Instant::now();
        let Some(lost) = self.place_guard.lost_at(now) else {
            return false;
        };
        if self.place_guard.holding && key.code == KeyCode::Esc {
            self.place_guard.end_hold();
            return false;
        }
        // Undo and quick add are no text.
        let is_command = key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('z' | 'n'));
        let may_be_text = self.place_guard.holding && !is_command;
        let passes = if may_be_text {
            only_moves(key)
        } else {
            self.is_not_for_the_selected_item(key, lost)
        };
        if passes {
            return false;
        }
        let guard = &mut self.place_guard;
        if guard.holding || !acts_at_once(key) {
            guard.holding = true;
            if guard.last_held.replace(key.code) != Some(key.code) {
                guard.held_since = Some(now);
            }
            let at_most = *guard.held_since.get_or_insert(now) + AT_MOST;
            guard.until = guard.until.max(Some((now + QUIET).min(at_most)));
        }
        self.chord.clear();
        self.say_held_back();
        true
    }

    /// A click that changes the item under the pointer, on a list that moved
    /// just now: `true` when another item was there a moment ago.
    pub(crate) fn holds_click_back(&mut self, row: usize) -> bool {
        let now = Instant::now();
        let Some((at, rows)) = &self.place_guard.moved else {
            return false;
        };
        let is_recent = now.duration_since(*at) < ON_ITS_WAY;
        if !is_recent || rows.get(row) == self.row_keys().get(row) {
            return false;
        }
        self.say_held_back();
        true
    }

    /// [`Self::holds_click_back`] for what acts on the selected view.
    pub(crate) fn holds_view_click_back(&mut self) -> bool {
        let is_lost = self.place_guard.lost_at(Instant::now()) == Some(Lost::View);
        if is_lost {
            self.say_held_back();
        }
        is_lost
    }

    /// What was open has closed: the time the keys are held back starts.
    pub(crate) fn start_waiting_after_a_form(&mut self) {
        let guard = &mut self.place_guard;
        let is_due = guard.lost.is_some() && guard.until.is_none();
        if is_due && matches!(self.input_mode, InputMode::Normal) {
            guard.until = Some(Instant::now() + ON_ITS_WAY);
        }
    }

    fn say_held_back(&mut self) {
        self.undo.feedback = Some(
            "The list changed under the cursor, so that did nothing. Pause or press Esc, then go on"
                .to_string(),
        );
    }

    /// The keys that act on no selected item: moving, folding, views, filters
    /// and, if only a row went, new tasks. All others are held back, those
    /// not listed too.
    fn is_not_for_the_selected_item(&self, key: KeyEvent, lost: Lost) -> bool {
        let same_view = lost == Lost::Row;
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('n') => return same_view,
                KeyCode::Char('z' | 'y' | 'r' | 'l' | 'k') => return true,
                // With any other key Ctrl makes no difference.
                _ => {}
            }
        }
        if key.modifiers.contains(KeyModifiers::ALT) {
            return false;
        }
        if only_moves(key) {
            return true;
        }
        let KeyCode::Char(c) = key.code else {
            return false;
        };
        if self.chord.z || self.chord.g {
            return true;
        }
        if self.chord.c {
            return matches!(c, 'A' | 'P' | 'T') && same_view;
        }
        match c {
            'q'
            | '?'
            | 'T'
            | '/'
            | ';'
            | 'j'
            | 'k'
            | 'h'
            | 'l'
            | 'g'
            | 'G'
            | 'H'
            | 'L'
            | '<'
            | '>'
            | '['
            | ']'
            | 'z'
            | '1'..='7'
            | 't'
            | 'i'
            | 's'
            | 'w'
            | 'd'
            | 'a'
            | 'A'
            | 'o'
            | 'c'
            | 'F'
            | 'O'
            | 'S'
            | 'v'
            | 'r'
            | 'P' => true,
            // Restores a trashed row where there are any.
            'u' => !self.is_trash_view() && self.focused_deleted_departure().is_none(),
            'n' | 'N' | 'C' => same_view,
            _ => false,
        }
    }
}

/// The keys that change the selected item there and then: no text follows.
const fn acts_at_once(key: KeyEvent) -> bool {
    matches!(
        key.code,
        KeyCode::Char('f' | ' ' | 'x' | '*' | 'J' | 'K' | 'p')
    )
}

const fn only_moves(key: KeyEvent) -> bool {
    matches!(
        key.code,
        KeyCode::Up
            | KeyCode::Down
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Home
            | KeyCode::End
            | KeyCode::Tab
            | KeyCode::BackTab
            | KeyCode::Esc
            | KeyCode::Modifier(_)
    )
}

/// The row of the selected item and `true`, else its nearest neighbour that
/// is still listed. A task listed twice: the row nearest to where it was.
fn nearest_row(place: &Place, rows: &[Option<RowKey>]) -> Option<(usize, bool)> {
    let selected = place.row_at?;
    // On a header, or an empty list: nothing to go back to.
    place.rows.get(selected)?.as_ref()?;
    nearest(&place.rows, selected, |key, was_at| {
        key.as_ref()?;
        let same = rows.iter().enumerate().filter(|(_, new)| *new == key);
        same.map(|(at, _)| at).min_by_key(|at| at.abs_diff(was_at))
    })
}

/// `find` for `old[at]` (`true`), else for what followed it, else for what
/// was before it, nearest first.
fn nearest<T>(
    old: &[T],
    at: usize,
    find: impl Fn(&T, usize) -> Option<usize>,
) -> Option<(usize, bool)> {
    let find_old = |i: usize| find(old.get(i)?, i);
    if let Some(new) = find_old(at) {
        return Some((new, true));
    }
    let after = (at + 1..old.len()).find_map(find_old);
    let before = || (0..at.min(old.len())).rev().find_map(find_old);
    after.or_else(before).map(|new| (new, false))
}

#[cfg(test)]
mod tests;

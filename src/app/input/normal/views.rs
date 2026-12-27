//! GTD-list shortcuts (`t` `i` `u` `s` `w` `d`), the numbered
//! sidebar-view switches (`1`-`7`) and `g t` (go to the task's tag).

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::{App, ForecastInterval, GtdFlag, LogbookDateFilter, SidebarItem, SidebarView};

impl App {
    /// GTD-list shortcuts and the numbered sidebar-view switches.
    ///
    /// Returns `true` when the key was consumed.
    pub(super) fn handle_view_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            // View history (`cli-view-history`), either pane.
            KeyCode::Char('[') => self.step_view_history(true),
            KeyCode::Char(']') => self.step_view_history(false),
            // GTD navigation shortcuts (or mark prefix second-key)
            KeyCode::Char('t') => {
                if self.chord.g {
                    // `g t`: jump to the focused task's tag (`nav::tag_jump`).
                    self.chord.g = false;
                    self.chord.m = false;
                    self.start_tag_jump();
                } else if self.chord.m {
                    self.chord.m = false;
                    self.dispatch_mark(GtdFlag::Today);
                } else {
                    self.goto_gtd_view(&SidebarItem::Today);
                }
            }
            KeyCode::Char('i') => {
                if self.chord.m {
                    self.chord.m = false;
                    self.dispatch_mark(GtdFlag::Inbox);
                } else {
                    self.goto_gtd_view(&SidebarItem::Inbox);
                }
            }
            KeyCode::Char('u') => {
                self.chord.m = false;
                self.goto_gtd_view(&SidebarItem::Scheduled);
            }
            KeyCode::Char('s') => {
                if self.chord.m {
                    self.chord.m = false;
                    self.dispatch_mark(GtdFlag::SomedayMaybe);
                } else {
                    self.goto_gtd_view(&SidebarItem::SomedayMaybe);
                }
            }
            KeyCode::Char('w') => {
                if self.chord.m {
                    self.chord.m = false;
                    self.dispatch_mark(GtdFlag::WaitingFor);
                } else {
                    self.goto_gtd_view(&SidebarItem::WaitingFor);
                }
            }
            KeyCode::Char('d') => {
                if self.chord.m {
                    self.chord.m = false;
                    self.dispatch_mark(GtdFlag::Delegated);
                } else {
                    self.goto_gtd_view(&SidebarItem::Delegated);
                }
            }
            KeyCode::Char('1') if key.modifiers.is_empty() => {
                if self.sidebar.view != SidebarView::Lists {
                    self.sidebar.view = SidebarView::Lists;
                    self.rebuild_sidebar();
                    self.save_workspace();
                }
            }
            KeyCode::Char('2') if key.modifiers.is_empty() => {
                if self.sidebar.view != SidebarView::Tags {
                    self.sidebar.view = SidebarView::Tags;
                    self.rebuild_sidebar();
                    self.save_workspace();
                }
            }
            KeyCode::Char('3') if key.modifiers.is_empty() => {
                if self.sidebar.view != SidebarView::Review {
                    self.sidebar.view = SidebarView::Review;
                    self.rebuild_sidebar();
                    self.save_workspace();
                }
            }
            KeyCode::Char('4') if key.modifiers.is_empty() => {
                if self.sidebar.view != SidebarView::Forecast {
                    self.sidebar.view = SidebarView::Forecast;
                    self.forecast.interval = ForecastInterval::Next14Days;
                    self.forecast.extend_weeks = 0;
                    self.rebuild_sidebar();
                    self.save_workspace();
                    // Select the default interval
                    if let Some(idx) = self.sidebar.items.iter().position(|item| {
                        matches!(
                            item,
                            SidebarItem::ForecastInterval(ForecastInterval::Next14Days, _)
                        )
                    }) {
                        self.sidebar.index = idx;
                    }
                }
            }
            KeyCode::Char('5') if key.modifiers.is_empty() => {
                if self.sidebar.view != SidebarView::Collections {
                    self.sidebar.view = SidebarView::Collections;
                    self.rebuild_sidebar();
                    self.save_workspace();
                    self.sidebar.index = 0;
                }
            }
            KeyCode::Char('6') if key.modifiers.is_empty() => {
                if self.sidebar.view != SidebarView::Logbook {
                    self.sidebar.view = SidebarView::Logbook;
                    self.rebuild_sidebar();
                    self.save_workspace();
                    // Select "All Logged" by default (last item)
                    if let Some(idx) = self.sidebar.items.iter().position(|item| {
                        matches!(item, SidebarItem::LogbookFilter(LogbookDateFilter::All, ..))
                    }) {
                        self.sidebar.index = idx;
                    }
                }
            }
            KeyCode::Char('7') if key.modifiers.is_empty() => self.enter_trash_view(),
            _ => return false,
        }
        true
    }
}

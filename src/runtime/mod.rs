//! TUI runtime boundary.

mod event_loop;
mod mutations;
mod screen;
mod transfer_ui;

pub(crate) use event_loop::{finish_tui, run_event_loop, setup_terminal};
pub(crate) use mutations::{MockHandler, StoreHandler};

//! TUI runtime boundary.

mod event_loop;
mod input;
mod mutations;
mod screen;
mod transfer_ui;

pub(crate) use event_loop::{finish_tui, run_event_loop, setup_terminal};
pub(crate) use input::Input;
pub(crate) use mutations::{MockHandler, StoreHandler};

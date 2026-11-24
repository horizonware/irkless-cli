//! TUI runtime boundary.

mod event_loop;
mod mutations;

pub(crate) use event_loop::{restore_terminal, run_event_loop, setup_terminal};
pub(crate) use mutations::{MockHandler, StoreHandler};

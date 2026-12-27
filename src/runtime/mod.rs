//! TUI runtime boundary.

mod event_loop;
mod mutations;
mod sync_events;

pub(crate) use event_loop::{finish_tui, run_event_loop, setup_terminal};
#[cfg(test)]
pub(crate) use mutations::process_next_mutation;
pub(crate) use mutations::{MockHandler, StoreHandler};

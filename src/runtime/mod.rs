//! TUI runtime boundary.

mod event_loop;
mod mutations;
mod sync_events;

pub(crate) use event_loop::{finish_tui, run_event_loop, setup_terminal};
pub(crate) use mutations::{MockHandler, StoreHandler};
#[cfg(test)]
pub(crate) use mutations::{MutationHandler, process_next_mutation};

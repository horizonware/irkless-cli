//! TUI runtime boundary.

mod event_loop;
mod input;
mod mutations;
mod screen;
mod sync_events;
mod transfer_ui;

pub(crate) use event_loop::{finish_tui, run_event_loop, setup_terminal};
pub(crate) use input::Input;
#[cfg(test)]
pub(crate) use mutations::{
    Foreground, MutationHandler, Wish, process_next_mutation, process_next_mutation_in,
};
pub(crate) use mutations::{MockHandler, StoreHandler};

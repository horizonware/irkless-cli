//! The shared recurrence engine, ported from the reference
//! (`frontend/src/utils/recurrence/`; PHP port in the backend) and pinned by
//! the cross-port conformance fixtures (`conformance.rs`). Pure date maths:
//! no clock, terminal, store, JSON or HTTP.
//!
//! | Op (fixture file) | Items |
//! |---|---|
//! | `parse` / `format` | [`parse_rule`], [`format_rule`] → [`Rule`] |
//! | `occurrences` | [`occurrences`] over a [`Window`]; `explicit_rule` |
//! | `afterCompletion` | [`next_after_completion`] |
//! | `datesFor` | [`dates_for`] → `OccurrenceDates`, `lead_days`, [`parse_anchor`] |
//! | `materialise` | [`slots_to_materialise`], [`initial_materialised_through`], [`next_projected_slot`], [`rebase`] |
//! | `identity` | not ported: UUIDv5 needs SHA-1, and only the server mints occurrence ids |
//!
//! Every refusal is a `RecurrenceError` whose [`ErrorCode`] is the
//! contract string. Dates are [`chrono::NaiveDate`] limited to years
//! 1..=9999; arithmetic runs on day numbers (`date.rs`).

// future: only the repeat preview calls the engine so far; the Forecast
// recurrence ghosts will use occurrences / next_projected_slot.
#![cfg_attr(not(test), allow(dead_code, unused_imports))]

mod date;
mod dates;
mod error;
mod expand;
mod materialise;
mod rule;

#[cfg(test)]
mod conformance;
#[cfg(test)]
mod tests;

pub(crate) use date::{format_iso, parse_iso};
pub(crate) use dates::{dates_for, lead_days, next_after_completion, parse_anchor};
pub(crate) use error::ErrorCode;
pub(crate) use expand::{Window, occurrences};
pub(crate) use materialise::{
    MaterialiseInput, initial_materialised_through, next_projected_slot, rebase,
    slots_to_materialise,
};
pub(crate) use rule::{ByDay, Freq, Rule, format_rule, parse_rule};

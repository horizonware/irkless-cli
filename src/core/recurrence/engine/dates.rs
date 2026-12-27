//! Dates derived from one slot (reference `dates.ts`, "due-first") and the
//! after-completion step (reference `afterCompletion.ts`).
//!
//! - due-anchored:   due = slot,   start = slot − offset ("show n days before")
//! - start-anchored: start = slot, due = slot + offset ("deadline n days after")
//! - offset `None`: only the anchor date exists; offset 0: both on the slot.

use chrono::NaiveDate;

use super::super::Anchor;
use super::date::{add_days, add_months, add_years};
use super::error::{ErrorCode, Result, bad};
use super::rule::{Freq, Rule, validate_rule};

/// The start / due dates of one occurrence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OccurrenceDates {
    pub(crate) start: Option<NaiveDate>,
    pub(crate) due: Option<NaiveDate>,
}

impl OccurrenceDates {
    /// The date the row first appears on: `start ?? due`.
    // future: conformance-only until after-completion / rule writes run client-side.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn show(self) -> Option<NaiveDate> {
        self.start.or(self.due)
    }
}

/// A strict `dateAnchor` (`due_date` / `start_date`); anything else is
/// `invalidArgument` (unlike [`Anchor::from_wire`], which defaults to due).
// future: conformance-only until after-completion / rule writes run client-side.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn parse_anchor(text: &str) -> Result<Anchor> {
    [Anchor::Due, Anchor::Start]
        .into_iter()
        .find(|a| a.wire() == text)
        .map_or_else(
            || {
                bad(
                    ErrorCode::InvalidArgument,
                    format!("unknown date anchor: {text:?}"),
                )
            },
            Ok,
        )
}

fn check_offset(offset_days: Option<i64>) -> Result<()> {
    if offset_days.is_some_and(|n| n < 0) {
        return bad(
            ErrorCode::InvalidArgument,
            "the date offset must be a non-negative integer or null",
        );
    }
    Ok(())
}

pub(crate) fn dates_for(
    slot: NaiveDate,
    anchor: Anchor,
    offset_days: Option<i64>,
) -> Result<OccurrenceDates> {
    check_offset(offset_days)?;
    Ok(match anchor {
        Anchor::Due => OccurrenceDates {
            start: offset_days.map(|n| add_days(slot, -n)).transpose()?,
            due: Some(add_days(slot, 0)?),
        },
        Anchor::Start => OccurrenceDates {
            start: Some(add_days(slot, 0)?),
            due: offset_days.map(|n| add_days(slot, n)).transpose()?,
        },
    })
}

/// Days before the slot at which the row shows up (only a due-anchored
/// series with an offset has any).
pub(crate) fn lead_days(anchor: Anchor, offset_days: Option<i64>) -> Result<i64> {
    check_offset(offset_days)?;
    Ok(match (anchor, offset_days) {
        (Anchor::Due, Some(n)) => n,
        _ => 0,
    })
}

/// After-completion mode: `completed_on` + INTERVAL × FREQ, clamped like the
/// schedule (31 Jan + 1 month = 28/29 Feb). BY* parts are ignored; COUNT is
/// the caller's business; a next date past UNTIL ends the series (`None`).
// future: conformance-only until after-completion / rule writes run client-side.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn next_after_completion(
    input: &Rule,
    completed_on: NaiveDate,
) -> Result<Option<NaiveDate>> {
    let rule = validate_rule(input)?;
    let next = match rule.freq {
        Freq::Daily => add_days(completed_on, rule.interval)?,
        Freq::Weekly => add_days(completed_on, 7 * rule.interval)?,
        Freq::Monthly => add_months(completed_on, rule.interval)?,
        Freq::Yearly => add_years(completed_on, rule.interval)?,
    };
    Ok(rule.until.is_none_or(|until| next <= until).then_some(next))
}

//! Pure materialisation maths for fixed-schedule series (reference
//! `materialise.ts`). No I/O: callers pass what exists and create what comes
//! back. The server materialises instances; the CLI uses these to project
//! (e.g. the next slot of a series) without guessing.

use chrono::NaiveDate;

use super::super::Anchor;
use super::date::{add_days, to_days};
use super::dates::lead_days;
use super::error::{ErrorCode, Result, bad};
use super::expand::{Window, explicit_rule, occurrences};
use super::rule::{Rule, validate_rule};

/// At most this many missed slots become rows in one catch-up; older ones
/// become exdates.
pub(crate) const CATCHUP_CAP: i64 = 14;

/// What exists for one series when a catch-up runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MaterialiseInput {
    pub(crate) rule: Rule,
    pub(crate) dtstart: NaiveDate,
    /// Slots already skipped.
    pub(crate) exdates: Vec<NaiveDate>,
    /// Every slot up to and including it has been dealt with; `None` = never run.
    pub(crate) materialised_through: Option<NaiveDate>,
    /// The user's calendar date today.
    pub(crate) local_today: NaiveDate,
    pub(crate) anchor: Anchor,
    /// The series' date offset (`None` = only the anchor date exists).
    pub(crate) offset: Option<i64>,
    /// Slots that already have a row (any state).
    pub(crate) existing_slots: Vec<NaiveDate>,
    /// Defaults to [`CATCHUP_CAP`]; must be ≥ 1.
    pub(crate) cap: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Materialised {
    /// Slots to create, ascending.
    pub(crate) slots: Vec<NaiveDate>,
    /// Missed slots beyond the cap, to append to the series' exdates.
    pub(crate) new_exdates: Vec<NaiveDate>,
    /// The new cursor (never earlier than the one passed in).
    pub(crate) materialised_through: NaiveDate,
}

pub(crate) fn slots_to_materialise(input: &MaterialiseInput) -> Result<Materialised> {
    let cap = input.cap.unwrap_or(CATCHUP_CAP);
    if cap < 1 {
        return bad(ErrorCode::InvalidArgument, "cap must be a positive integer");
    }
    let rule = validate_rule(&input.rule)?;
    to_days(input.dtstart)?;
    to_days(input.local_today)?;
    let lead = lead_days(input.anchor, input.offset)?;

    // showDate <= today  <=>  slot <= today + lead
    let to = add_days(input.local_today, lead)?;
    let cursor = input.materialised_through;
    let from = match cursor {
        Some(c) => add_days(c, 1)?,
        None => input.dtstart,
    };
    let through = cursor.map_or(to, |c| c.max(to));
    if from > to {
        return Ok(Materialised {
            slots: Vec::new(),
            new_exdates: Vec::new(),
            materialised_through: through,
        });
    }
    let window = Window {
        from: Some(from),
        to: Some(to),
        ..Window::default()
    };
    // Range-checked like the reference's day-number sets.
    for slot in input.exdates.iter().chain(&input.existing_slots) {
        to_days(*slot)?;
    }
    let mut due = occurrences(&rule, input.dtstart, &window)?;
    due.retain(|slot| !input.exdates.contains(slot) && !input.existing_slots.contains(slot));
    let dropped = due
        .len()
        .saturating_sub(usize::try_from(cap).unwrap_or(usize::MAX));
    let slots = due.split_off(dropped);
    Ok(Materialised {
        slots,
        new_exdates: due,
        materialised_through: through,
    })
}

/// `max(filled_slot, next − 1, local_today − 1)`: neither create nor edit
/// back-fills past slots.
pub(crate) fn initial_materialised_through(
    filled_slot: Option<NaiveDate>,
    next: NaiveDate,
    local_today: NaiveDate,
) -> Result<NaiveDate> {
    let cursor = add_days(next, -1)?.max(add_days(local_today, -1)?);
    Ok(match filled_slot {
        Some(slot) => {
            to_days(slot)?;
            cursor.max(slot)
        }
        None => cursor,
    })
}

/// First slot after `latest_real_slot` that isn't skipped (the first slot on
/// or after `dtstart` when there is no real occurrence yet); `None` when the
/// series has ended.
pub(crate) fn next_projected_slot(
    rule: &Rule,
    dtstart: NaiveDate,
    exdates: &[NaiveDate],
    latest_real_slot: Option<NaiveDate>,
) -> Result<Option<NaiveDate>> {
    let window = Window {
        after: latest_real_slot,
        limit: Some(1),
        exdates: exdates.to_vec(),
        ..Window::default()
    };
    Ok(occurrences(rule, dtstart, &window)?.into_iter().next())
}

/// A series moved to a new `dtstart` by [`rebase`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rebased {
    pub(crate) rule: Rule,
    pub(crate) dtstart: NaiveDate,
    pub(crate) exdates: Vec<NaiveDate>,
}

/// Move `dtstart` forward to `next` (a slot of the series) without changing
/// the schedule from `next` on: dtstart-derived defaults are written out,
/// COUNT drops by the slots before `next` (skipped ones included), exdates
/// before `next` are dropped. `None` when the series ends before `next`;
/// otherwise `next` must be a slot (`invalidArgument`).
pub(crate) fn rebase(
    input: &Rule,
    dtstart: NaiveDate,
    exdates: &[NaiveDate],
    next: NaiveDate,
) -> Result<Option<Rebased>> {
    let rule = explicit_rule(input, dtstart)?;
    to_days(next)?;
    if next < dtstart {
        return bad(ErrorCode::InvalidArgument, "cannot rebase before dtstart");
    }
    let from_next = Window {
        from: Some(next),
        limit: Some(1),
        ..Window::default()
    };
    let Some(slot) = occurrences(&rule, dtstart, &from_next)?.into_iter().next() else {
        return Ok(None); // the series ends before `next`
    };
    if slot != next {
        return bad(
            ErrorCode::InvalidArgument,
            format!("{next} is not a slot of the series"),
        );
    }
    let count = match rule.count {
        Some(count) if next != dtstart => {
            let before = Window {
                to: Some(add_days(next, -1)?),
                ..Window::default()
            };
            let used = occurrences(&rule, dtstart, &before)?.len();
            Some(count - i64::try_from(used).unwrap_or(i64::MAX))
        }
        other => other,
    };
    for date in exdates {
        to_days(*date)?;
    }
    Ok(Some(Rebased {
        rule: Rule { count, ..rule },
        dtstart: next,
        exdates: exdates.iter().copied().filter(|d| *d >= next).collect(),
    }))
}

//! Repeat projections ("ghosts"): the future occurrences of a schedule-mode
//! series that have no row yet, computed from the rule on demand (web
//! `frontend/src/services/domain/recurrence/project.ts` + `ghosts.ts`, guide
//! `app/docs/guides/recurrence-feature-guide.md` §4.6). Client-only: a ghost
//! is never stored, synced, selected or counted. Pure: callers pass `today`.
//!
//! The CLI Forecast places a ghost by its **due date**, the web Forecast's
//! default (`forecastShowStartDates: false`); one without a due date has no
//! place there.

use std::collections::{HashMap, HashSet};

use chrono::{Days, Months, NaiveDate};

use super::Anchor;
use super::engine::{Rule, Window, dates_for, lead_days, occurrences, parse_iso, parse_rule};
use crate::models::{RecurrenceRule, RepeatMode, Task};

/// Ghosts per series in one window (web `MAX_PROJECTED_PER_SERIES`).
pub(crate) const MAX_PER_SERIES: i64 = 30;

/// How far ahead the open-ended Future view projects (web `upcomingHorizon`,
/// 2 years).
const HORIZON_MONTHS: u32 = 24;

/// One projected occurrence of a series.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ghost {
    pub(crate) template_id: String,
    /// The slot it would fill.
    pub(crate) slot: NaiveDate,
    pub(crate) start: Option<NaiveDate>,
    pub(crate) due: Option<NaiveDate>,
}

/// An inclusive window on the due date a ghost is placed by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GhostWindow {
    pub(crate) from: NaiveDate,
    pub(crate) to: NaiveDate,
    /// The user's calendar date: a ghost always shows after it.
    pub(crate) today: NaiveDate,
}

/// `today` + 2 years: the end of the Future view's projection.
pub(crate) fn horizon(today: NaiveDate) -> NaiveDate {
    today
        .checked_add_months(Months::new(HORIZON_MONTHS))
        .unwrap_or(NaiveDate::MAX)
}

/// The ghosts of every series in `rows` placed inside `window` whose open
/// occurrence passes `matches` (the view's filters), each with that
/// occurrence as a display-only [`Task`] (web `ghostAsTask`), ordered by due
/// date, slot, then template id.
///
/// `rows` must hold every row the series own, trashed ones included: a
/// trashed or completed occurrence still consumed its slot.
pub(crate) fn project_forecast<'a>(
    rows: impl IntoIterator<Item = &'a Task>,
    window: &GhostWindow,
    matches: impl Fn(&Task) -> bool,
) -> Vec<(Ghost, Task)> {
    let mut templates: Vec<&Task> = Vec::new();
    let mut occurrences_of: HashMap<&str, Vec<&Task>> = HashMap::new();
    for row in rows {
        if is_series_template(row) {
            templates.push(row);
        } else if !row.is_template
            && let Some(template_id) = row.template_id.as_deref()
        {
            occurrences_of.entry(template_id).or_default().push(row);
        }
    }
    let mut out = Vec::new();
    for template in templates {
        let rows = occurrences_of
            .get(template.id.as_str())
            .map_or(&[][..], Vec::as_slice);
        for ghost in project_series(template, rows, window) {
            let task = ghost_as_task(template, &ghost);
            if matches(&task) {
                out.push((ghost, task));
            }
        }
    }
    out.sort_by(|(a, _), (b, _)| {
        (a.due, a.slot, &a.template_id).cmp(&(b.due, b.slot, &b.template_id))
    });
    out
}

/// The ghosts of one series placed inside `window`. Nothing for a template
/// that is trashed, stopped, after-completion, unreadable, or stored before
/// the CLI kept `exdates` (fail closed: its skips are unknown).
pub(crate) fn project_series(template: &Task, rows: &[&Task], window: &GhostWindow) -> Vec<Ghost> {
    let Some(series) = Series::of(template) else {
        return Vec::new();
    };
    series.project(rows, window).unwrap_or_default()
}

/// A series master row: a template that isn't a checklist row (web
/// `isSeriesTemplate`).
fn is_series_template(task: &Task) -> bool {
    task.is_template && task.parent_id.is_none() && task.recurrence.is_some()
}

/// The open occurrence a ghost would become, for the view's filters and the
/// row renderer only: never stored, listed as a task or selectable.
fn ghost_as_task(template: &Task, ghost: &Ghost) -> Task {
    let mut task = template.clone();
    task.id = format!("ghost:{}:{}", ghost.template_id, ghost.slot);
    task.is_template = false;
    task.is_recurring = true;
    task.template_id = Some(ghost.template_id.clone());
    task.occurrence_date = Some(iso(ghost.slot));
    task.start_date = ghost.start.map(iso);
    task.due_date = ghost.due.map(iso);
    task.is_completed = false;
    task.completion = None;
    task.completed_at = None;
    task.is_logged = false;
    task.is_trashed = false;
    task.is_overdue = false;
    task.parent_id = None;
    task.recurrence = None;
    task.subtasks = Vec::new();
    task
}

/// A template's rule, ready to expand.
struct Series<'a> {
    template_id: &'a str,
    rule: Rule,
    dtstart: NaiveDate,
    anchor: Anchor,
    offset: Option<i64>,
    exdates: Vec<NaiveDate>,
}

impl<'a> Series<'a> {
    fn of(template: &'a Task) -> Option<Self> {
        if !is_series_template(template) || template.is_trashed {
            return None;
        }
        let r = template.recurrence.as_ref()?;
        if r.repeat_mode != RepeatMode::Schedule || r.stopped_at.is_some() {
            return None;
        }
        let exdates = r.exdates.as_ref()?.iter().filter_map(|d| day(d)).collect();
        Some(Self {
            template_id: &template.id,
            rule: rule_of(r)?,
            dtstart: day(r.dtstart.as_deref()?)?,
            anchor: Anchor::from_wire(r.date_anchor.as_deref()),
            offset: r.date_offset_days,
            exdates,
        })
    }

    /// The slot a row fills: its `occurrenceDate`, else (a legacy row, or one
    /// cached before the CLI kept the field) its anchor date. Counting such a
    /// row can only hide a ghost, never show a slot twice.
    fn slot_of(&self, row: &Task) -> Option<NaiveDate> {
        row.occurrence_date.as_deref().and_then(day).or_else(|| {
            let anchor_date = match self.anchor {
                Anchor::Due => row.due_date.as_deref(),
                Anchor::Start => row.start_date.as_deref(),
            };
            anchor_date.and_then(day)
        })
    }

    /// `None` when the engine refuses the rule (it then has no ghosts).
    fn project(&self, rows: &[&Task], window: &GhostWindow) -> Option<Vec<Ghost>> {
        let taken: HashSet<NaiveDate> = rows.iter().filter_map(|r| self.slot_of(r)).collect();
        let latest = taken.iter().max().copied();
        // A ghost shows after today: slot > today + lead. The slot window is
        // the placement window widened by the offset either side.
        let lead = u64::try_from(lead_days(self.anchor, self.offset).ok()?).ok()?;
        let widen = Days::new(u64::try_from(self.offset.unwrap_or(0)).ok()?);
        let first = window.today.checked_add_days(Days::new(lead + 1))?;
        let from = first.max(window.from.checked_sub_days(widen)?);
        let to = window.to.checked_add_days(widen).unwrap_or(NaiveDate::MAX);
        if from > to {
            return Some(Vec::new());
        }
        let slots = occurrences(
            &self.rule,
            self.dtstart,
            &Window {
                from: Some(from),
                to: Some(to),
                after: latest,
                limit: Some(MAX_PER_SERIES),
                exdates: self.exdates.clone(),
            },
        )
        .ok()?;
        let mut ghosts = Vec::new();
        for slot in slots {
            if taken.contains(&slot) {
                continue;
            }
            let dates = dates_for(slot, self.anchor, self.offset).ok()?;
            if dates
                .due
                .is_some_and(|due| due >= window.from && due <= window.to)
            {
                ghosts.push(Ghost {
                    template_id: self.template_id.to_string(),
                    slot,
                    start: dates.start,
                    due: dates.due,
                });
            }
        }
        Some(ghosts)
    }
}

/// The rule a stored recurrence describes (web `ruleOf`): the RRULE, with
/// the separate `count` / `until` keys winning when either is set (`count`
/// over `until`).
fn rule_of(r: &RecurrenceRule) -> Option<Rule> {
    let mut rule = parse_rule(&r.rrule_string).ok()?;
    let until = r.until.as_deref().and_then(day);
    if r.count.is_some() || until.is_some() {
        rule.count = r.count;
        rule.until = if r.count.is_some() { None } else { until };
    }
    Some(rule)
}

/// The calendar date of a stored `YYYY-MM-DD` (or datetime) string.
fn day(text: &str) -> Option<NaiveDate> {
    parse_iso(text.get(..10)?).ok()
}

fn iso(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

#[cfg(test)]
mod tests;

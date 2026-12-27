//! The RRULE subset (reference `rule.ts`): the [`Rule`] value,
//! [`parse_rule`] (canonical and legacy strings) and [`format_rule`] (the
//! canonical string).
//!
//! Canonical string: `FREQ;INTERVAL;BYDAY;BYMONTHDAY;BYMONTH;BYSETPOS;COUNT|UNTIL`.
//! `INTERVAL` only when > 1; `WKST=MO` implied, never written; `UNTIL` as
//! `YYYYMMDD`. Parts the rule leaves out default from `dtstart` at expansion
//! (see `expand.rs`).
//!
//! Numbers are `i64` like the reference's: range checks live in
//! [`validate_rule`], whose check ORDER is part of the contract (it decides
//! which error code a rule with several faults gets).

use chrono::{NaiveDate, Weekday};

use super::date::{MAX_YEAR, MIN_YEAR, try_parse_iso};
use super::error::{ErrorCode, Result, bad};
use chrono::Datelike;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

impl Freq {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Daily => "DAILY",
            Self::Weekly => "WEEKLY",
            Self::Monthly => "MONTHLY",
            Self::Yearly => "YEARLY",
        }
    }

    /// `DAILY` … `YEARLY` (exact, upper case), else `None`.
    pub(crate) fn from_code(code: &str) -> Option<Self> {
        [Self::Daily, Self::Weekly, Self::Monthly, Self::Yearly]
            .into_iter()
            .find(|f| f.as_str() == code)
    }
}

/// Weekday codes, Monday first (index = weekday number, Monday = 0).
const WEEKDAY_CODES: [(&str, Weekday); 7] = [
    ("MO", Weekday::Mon),
    ("TU", Weekday::Tue),
    ("WE", Weekday::Wed),
    ("TH", Weekday::Thu),
    ("FR", Weekday::Fri),
    ("SA", Weekday::Sat),
    ("SU", Weekday::Sun),
];

/// The RFC 5545 two-letter code of a weekday.
// future: conformance-only until after-completion / rule writes run client-side.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn weekday_code(day: Weekday) -> &'static str {
    WEEKDAY_CODES[day.num_days_from_monday() as usize].0
}

/// `MO` … `SU`, else `None`.
// future: conformance-only until after-completion / rule writes run client-side.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn weekday_from_code(code: &str) -> Option<Weekday> {
    WEEKDAY_CODES
        .iter()
        .find(|(c, _)| *c == code)
        .map(|(_, d)| *d)
}

/// One BYDAY entry: `n` `None` = every such weekday; ±k = the k-th
/// (negative: from the end) of the month.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ByDay {
    pub(crate) n: Option<i64>,
    pub(crate) day: Weekday,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rule {
    pub(crate) freq: Freq,
    /// 1..=999.
    pub(crate) interval: i64,
    /// Weekly: the weekday set. Monthly/yearly: one ordinal entry, or
    /// (monthly) Mon–Fri with `by_set_pos`.
    pub(crate) by_day: Vec<ByDay>,
    /// 1..=31 or -1 (last day).
    pub(crate) by_month_day: Option<i64>,
    /// 1..=12 (yearly).
    pub(crate) by_month: Option<i64>,
    /// 1 or -1; only with monthly "first/last weekday".
    pub(crate) by_set_pos: Option<i64>,
    /// 1..=999 slots counted from dtstart (skipped slots count); xor `until`.
    pub(crate) count: Option<i64>,
    /// Inclusive end date; xor `count`.
    pub(crate) until: Option<NaiveDate>,
}

impl Rule {
    /// A rule with only `freq` set (interval 1, every other part absent).
    /// Unvalidated: pass it through [`validate_rule`] or an engine op.
    pub(crate) const fn new(freq: Freq) -> Self {
        Self {
            freq,
            interval: 1,
            by_day: Vec::new(),
            by_month_day: None,
            by_month: None,
            by_set_pos: None,
            count: None,
            until: None,
        }
    }
}

pub(super) const MAX_INTERVAL: i64 = 999;
pub(super) const MAX_COUNT: i64 = 999;
const ORDINALS: [i64; 5] = [1, 2, 3, 4, -1];
const WEEKDAYS_ONLY: [Weekday; 5] = [
    Weekday::Mon,
    Weekday::Tue,
    Weekday::Wed,
    Weekday::Thu,
    Weekday::Fri,
];
const KNOWN_PARTS: [&str; 9] = [
    "FREQ",
    "INTERVAL",
    "BYDAY",
    "BYMONTHDAY",
    "BYMONTH",
    "BYSETPOS",
    "COUNT",
    "UNTIL",
    "WKST",
];

/// Validate and normalise (BYDAY de-duplicated and sorted Monday-first).
pub(crate) fn validate_rule(rule: &Rule) -> Result<Rule> {
    validate_values(rule)?;
    let mut by_day: Vec<ByDay> = Vec::new();
    for entry in &rule.by_day {
        if !by_day.contains(entry) {
            by_day.push(*entry);
        }
    }
    by_day.sort_by_key(|e| (e.day.num_days_from_monday(), e.n.unwrap_or(0)));
    validate_shape(rule, &by_day)?;
    Ok(Rule {
        by_day,
        ..rule.clone()
    })
}

/// Per-part ranges, in the reference's order.
fn validate_values(rule: &Rule) -> Result<()> {
    use ErrorCode::{InvalidCombination, InvalidValue};
    if !(1..=MAX_INTERVAL).contains(&rule.interval) {
        return bad(InvalidValue, format!("INTERVAL must be 1..{MAX_INTERVAL}"));
    }
    if rule.count.is_some_and(|c| !(1..=MAX_COUNT).contains(&c)) {
        return bad(InvalidValue, format!("COUNT must be 1..{MAX_COUNT}"));
    }
    if rule
        .until
        .is_some_and(|u| !(MIN_YEAR..=MAX_YEAR).contains(&i64::from(u.year())))
    {
        return bad(InvalidValue, "UNTIL must be a date in years 1..9999");
    }
    if rule.count.is_some() && rule.until.is_some() {
        return bad(InvalidCombination, "COUNT and UNTIL are mutually exclusive");
    }
    if rule
        .by_month_day
        .is_some_and(|d| d == 0 || !(-1..=31).contains(&d))
    {
        return bad(InvalidValue, "BYMONTHDAY must be 1..31 or -1");
    }
    if rule.by_month.is_some_and(|m| !(1..=12).contains(&m)) {
        return bad(InvalidValue, "BYMONTH must be 1..12");
    }
    if rule.by_set_pos.is_some_and(|p| p != 1 && p != -1) {
        return bad(InvalidValue, "BYSETPOS must be 1 or -1");
    }
    if rule
        .by_day
        .iter()
        .any(|e| e.n.is_some_and(|n| !ORDINALS.contains(&n)))
    {
        return bad(InvalidValue, "a BYDAY ordinal must be 1, 2, 3, 4 or -1");
    }
    Ok(())
}

/// Which parts a FREQ allows, and how they combine.
fn validate_shape(rule: &Rule, by_day: &[ByDay]) -> Result<()> {
    use ErrorCode::{InvalidCombination, InvalidValue, PartNotAllowed};
    use Freq::{Daily, Monthly, Weekly, Yearly};
    let freq = rule.freq;
    let allowed = |name: &str, present: bool, freqs: &[Freq]| -> Result<()> {
        if present && !freqs.contains(&freq) {
            return bad(
                PartNotAllowed,
                format!("{name} is not allowed with FREQ={}", freq.as_str()),
            );
        }
        Ok(())
    };
    allowed("BYDAY", !by_day.is_empty(), &[Weekly, Monthly, Yearly])?;
    allowed(
        "BYMONTHDAY",
        rule.by_month_day.is_some(),
        &[Monthly, Yearly],
    )?;
    allowed("BYMONTH", rule.by_month.is_some(), &[Yearly])?;
    allowed("BYSETPOS", rule.by_set_pos.is_some(), &[Monthly])?;

    let has_ordinal = by_day.iter().any(|e| e.n.is_some());
    if freq == Weekly && has_ordinal {
        return bad(
            PartNotAllowed,
            "a weekly BYDAY takes plain weekdays, not ordinals",
        );
    }
    if freq == Daily || freq == Weekly {
        return Ok(());
    }
    if !by_day.is_empty() && rule.by_month_day.is_some() {
        return bad(
            InvalidCombination,
            "BYDAY and BYMONTHDAY are mutually exclusive",
        );
    }
    if has_ordinal {
        if by_day.len() != 1 {
            return bad(InvalidValue, "only one ordinal BYDAY entry is supported");
        }
        if rule.by_set_pos.is_some() {
            return bad(
                InvalidCombination,
                "BYSETPOS cannot be combined with an ordinal BYDAY",
            );
        }
    } else if !by_day.is_empty() {
        if freq == Yearly {
            return bad(
                InvalidValue,
                "a yearly BYDAY needs an ordinal (e.g. 2TU, -1FR)",
            );
        }
        if rule.by_set_pos.is_none() {
            return bad(
                InvalidCombination,
                "a monthly plain-weekday BYDAY needs BYSETPOS (1 or -1)",
            );
        }
        if !by_day.iter().map(|e| e.day).eq(WEEKDAYS_ONLY) {
            return bad(
                InvalidCombination,
                "BYSETPOS is only supported with BYDAY=MO,TU,WE,TH,FR",
            );
        }
    } else if rule.by_set_pos.is_some() {
        return bad(InvalidCombination, "BYSETPOS needs BYDAY=MO,TU,WE,TH,FR");
    }
    Ok(())
}

// ─── parse ──────────────────────────────────────────────────────────────────

/// `^[+-]?\d+$` → the number (saturating, so an absurd value still fails the
/// range check in [`validate_rule`] rather than here).
fn integer(name: &str, value: &str) -> Result<i64> {
    let (negative, digits) = match value.as_bytes().first() {
        Some(b'-') => (true, &value[1..]),
        Some(b'+') => (false, &value[1..]),
        _ => (false, value),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return bad(
            ErrorCode::InvalidValue,
            format!("{name} must be an integer, got {value:?}"),
        );
    }
    let magnitude = digits.parse::<i64>().unwrap_or(i64::MAX);
    Ok(if negative { -magnitude } else { magnitude })
}

fn single_integer(name: &str, value: &str) -> Result<i64> {
    if value.contains(',') {
        return bad(
            ErrorCode::InvalidValue,
            format!("{name} takes a single value"),
        );
    }
    integer(name, value)
}

/// `YYYYMMDD`, `YYYYMMDDTHHMMSS[Z]` or `YYYY-MM-DD`.
fn parse_until(value: &str) -> Result<NaiveDate> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let iso = if value.len() >= 8 && value.is_char_boundary(8) && digits(&value[..8]) {
        let rest = &value[8..];
        let time_ok = rest.is_empty()
            || rest.strip_prefix('T').is_some_and(|t| {
                let t = t.strip_suffix('Z').unwrap_or(t);
                t.len() == 6 && digits(t)
            });
        time_ok.then(|| format!("{}-{}-{}", &value[..4], &value[4..6], &value[6..8]))
    } else {
        Some(value.to_string())
    };
    match iso.as_deref().and_then(try_parse_iso) {
        Some(date) => Ok(date),
        None => bad(
            ErrorCode::InvalidValue,
            format!("UNTIL must be a date, got {value:?}"),
        ),
    }
}

fn parse_by_day(value: &str) -> Result<Vec<ByDay>> {
    value.split(',').map(parse_by_day_entry).collect()
}

/// `^([+-]?\d{1,2})?(MO|TU|WE|TH|FR|SA|SU)$`.
fn parse_by_day_entry(token: &str) -> Result<ByDay> {
    let entry = WEEKDAY_CODES.iter().find_map(|(code, day)| {
        let prefix = token.strip_suffix(code)?;
        if prefix.is_empty() {
            return Some(ByDay { n: None, day: *day });
        }
        let digits = prefix.strip_prefix(['+', '-']).unwrap_or(prefix);
        let ok = (1..=2).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit());
        let n = if ok { prefix.parse::<i64>().ok() } else { None };
        n.map(|n| ByDay {
            n: Some(n),
            day: *day,
        })
    });
    entry.map_or_else(
        || {
            bad(
                ErrorCode::InvalidValue,
                format!("invalid BYDAY entry: {token:?}"),
            )
        },
        Ok,
    )
}

/// The `KEY=VALUE` parts of a rule body (upper-cased), refusing malformed,
/// unknown and repeated parts in the reference's order.
fn split_parts(body: &str) -> Result<Vec<(String, String)>> {
    let mut parts: Vec<(String, String)> = Vec::new();
    for raw in body.split(';') {
        let segment = raw.trim();
        if segment.is_empty() {
            continue;
        }
        let eq = segment.find('=').unwrap_or(0);
        if eq == 0 || eq == segment.len() - 1 {
            return bad(
                ErrorCode::Malformed,
                format!("expected KEY=VALUE, got {segment:?}"),
            );
        }
        let key = segment[..eq].trim().to_uppercase();
        let value = segment[eq + 1..].trim().to_uppercase();
        if value.is_empty() {
            return bad(ErrorCode::Malformed, format!("{key} has no value"));
        }
        if !KNOWN_PARTS.contains(&key.as_str()) {
            return bad(
                ErrorCode::UnsupportedPart,
                format!("unsupported rule part: {key}"),
            );
        }
        if parts.iter().any(|(k, _)| *k == key) {
            return bad(ErrorCode::DuplicatePart, format!("{key} appears twice"));
        }
        parts.push((key, value));
    }
    Ok(parts)
}

/// Parse an RRULE string: the canonical form and the legacy forms (bare
/// `FREQ=YEARLY`, embedded `COUNT=`/`UNTIL=`, optional `RRULE:` prefix, any
/// case, any part order, `INTERVAL=1`). Anything outside the subset is a
/// typed refusal.
pub(crate) fn parse_rule(text: &str) -> Result<Rule> {
    let mut body = text.trim();
    if body
        .get(..6)
        .is_some_and(|p| p.eq_ignore_ascii_case("rrule:"))
    {
        body = body[6..].trim();
    }
    if body.is_empty() {
        return bad(ErrorCode::Malformed, "empty rule");
    }
    let parts = split_parts(body)?;
    if parts.is_empty() {
        return bad(ErrorCode::Malformed, "empty rule");
    }
    let get = |key: &str| {
        parts
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    let Some(freq_text) = get("FREQ") else {
        return bad(ErrorCode::MissingFreq, "FREQ is required");
    };
    let Some(freq) = Freq::from_code(freq_text) else {
        return bad(
            ErrorCode::UnsupportedFreq,
            format!("unsupported FREQ: {freq_text}"),
        );
    };
    if get("WKST").is_some_and(|w| w != "MO") {
        return bad(ErrorCode::UnsupportedPart, "only WKST=MO is supported");
    }
    let single = |key: &str| get(key).map(|v| single_integer(key, v)).transpose();
    let rule = Rule {
        freq,
        interval: single("INTERVAL")?.unwrap_or(1),
        by_day: get("BYDAY")
            .map(parse_by_day)
            .transpose()?
            .unwrap_or_default(),
        by_month_day: single("BYMONTHDAY")?,
        by_month: single("BYMONTH")?,
        by_set_pos: single("BYSETPOS")?,
        count: single("COUNT")?,
        until: get("UNTIL").map(parse_until).transpose()?,
    };
    validate_rule(&rule)
}

// ─── format ─────────────────────────────────────────────────────────────────

/// The canonical string of a rule (validates first).
// future: conformance-only until after-completion / rule writes run client-side.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn format_rule(input: &Rule) -> Result<String> {
    let rule = validate_rule(input)?;
    let mut out = vec![format!("FREQ={}", rule.freq.as_str())];
    if rule.interval > 1 {
        out.push(format!("INTERVAL={}", rule.interval));
    }
    if !rule.by_day.is_empty() {
        let days: Vec<String> = rule
            .by_day
            .iter()
            .map(|e| {
                let n = e.n.map(|n| n.to_string()).unwrap_or_default();
                format!("{n}{}", weekday_code(e.day))
            })
            .collect();
        out.push(format!("BYDAY={}", days.join(",")));
    }
    if let Some(d) = rule.by_month_day {
        out.push(format!("BYMONTHDAY={d}"));
    }
    if let Some(m) = rule.by_month {
        out.push(format!("BYMONTH={m}"));
    }
    if let Some(p) = rule.by_set_pos {
        out.push(format!("BYSETPOS={p}"));
    }
    if let Some(c) = rule.count {
        out.push(format!("COUNT={c}"));
    }
    if let Some(u) = rule.until {
        out.push(format!("UNTIL={}", u.format("%Y%m%d")));
    }
    Ok(out.join(";"))
}

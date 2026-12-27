//! State and edit logic of the Repeat editor (`add-cli-repeat-rules`). Pure:
//! no terminal, store or HTTP. Keys are routed in `input/repeat_form.rs`,
//! drawn in `rendering/modals/repeat_form.rs`.
//!
//! The first field is free text ([`nl::parse`]); a good parse live-fills the
//! structured fields. Every structured edit rebuilds a [`RepeatConfig`], and
//! [`RepeatFormState::outcome`] decides what Enter does: nothing (unchanged),
//! an error, or a config to send.

use chrono::{Datelike, NaiveDate};

use crate::core::nl_date::{self, DateInput};
use crate::core::recurrence::{
    Anchor, End, Frequency, Invalid, Mode, MonthlyPattern, ParsedRule, Preview, RepeatConfig, nl,
    parse_rule, preview, summary, validate,
};
use crate::models::RecurrenceRule;

/// Weekday display order (Mon first); values are the server's 0=Sun.
const WEEK_ORDER: [u8; 7] = [1, 2, 3, 4, 5, 6, 0];
const WEEKDAY_LETTERS: [&str; 7] = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];
const WEEK_CHOICES: [i8; 5] = [1, 2, 3, 4, -1];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RepeatField {
    Text,
    Mode,
    Every,
    Weekdays,
    Monthly,
    Ends,
    ShowOn,
    Early,
}

/// What the task has now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Existing {
    None,
    Rule(RepeatConfig),
    /// An RRULE outside the modelled subset (raw text).
    Custom(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EndKind {
    Never,
    Count,
    Date,
}

/// What Enter does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Nothing changed: close without sending.
    Unchanged,
    /// Show this on the form; keep it open.
    Invalid(String),
    Save(RepeatConfig),
}

#[derive(Debug, Clone)]
pub(crate) struct RepeatFormState {
    /// Where the PUT goes: the template's id, or the task's own id.
    pub target_id: String,
    /// The task the user opened the editor on (may be an instance).
    pub focus_id: String,
    pub title: String,
    pub timezone: String,
    pub existing: Existing,
    pub cfg: RepeatConfig,
    pub text: String,
    pub hint: Option<&'static str>,
    pub field: RepeatField,
    pub weekday_cursor: usize,
    pub every_buf: String,
    pub end_buf: String,
    pub early_buf: String,
    end_kind: EndKind,
    end_error: Option<&'static str>,
    /// Any edit since opening (a new rule needs one; a custom rule is only
    /// replaced after one).
    pub touched: bool,
    /// Waiting on the *Stop repeating?* confirm.
    pub confirm_stop: bool,
    pub error: Option<String>,
    /// The editor was opened from the task form and returns to it.
    pub return_to_form: bool,
    /// Preview start: the task's date, else today.
    pub from: NaiveDate,
}

impl RepeatFormState {
    pub(crate) fn new(
        target_id: String,
        focus_id: String,
        title: String,
        rule: Option<&RecurrenceRule>,
        fallback_timezone: String,
        from: NaiveDate,
    ) -> Self {
        let (existing, cfg) = match rule.map(parse_rule) {
            Some(ParsedRule::Config(cfg)) => (Existing::Rule(cfg.clone()), cfg),
            Some(ParsedRule::Custom(raw)) => (Existing::Custom(raw), RepeatConfig::default()),
            None => (Existing::None, RepeatConfig::default()),
        };
        // Editing keeps the template's own zone.
        let timezone = rule
            .and_then(|r| r.timezone.clone())
            .filter(|z| !z.trim().is_empty())
            .unwrap_or(fallback_timezone);
        let mut state = Self {
            target_id,
            focus_id,
            title,
            timezone,
            existing,
            cfg,
            text: String::new(),
            hint: None,
            field: RepeatField::Text,
            weekday_cursor: 0,
            every_buf: String::new(),
            end_buf: String::new(),
            early_buf: String::new(),
            end_kind: EndKind::Never,
            end_error: None,
            touched: false,
            confirm_stop: false,
            error: None,
            return_to_form: false,
            from,
        };
        state.sync_buffers();
        state
    }

    /// Does the task repeat already (Stop is offered)?
    pub(crate) const fn repeats(&self) -> bool {
        !matches!(self.existing, Existing::None)
    }

    fn sync_buffers(&mut self) {
        self.every_buf = match self.cfg.mode {
            Mode::AfterCompletion { interval_days } => interval_days.to_string(),
            Mode::Schedule => self.cfg.interval.to_string(),
        };
        self.early_buf = self.cfg.offset_days.to_string();
        (self.end_kind, self.end_buf) = match self.cfg.end {
            End::Never => (EndKind::Never, String::new()),
            End::AfterCount(n) => (EndKind::Count, n.to_string()),
            End::OnDate(d) => (EndKind::Date, nl_date::to_iso(d)),
        };
        self.end_error = None;
    }

    /// The fields the current mode shows, in order.
    pub(crate) fn fields(&self) -> Vec<RepeatField> {
        let schedule = self.cfg.mode == Mode::Schedule;
        let mut out = vec![RepeatField::Text, RepeatField::Mode, RepeatField::Every];
        if schedule && self.cfg.frequency == Frequency::Weekly {
            out.push(RepeatField::Weekdays);
        }
        if schedule && self.cfg.frequency == Frequency::Monthly {
            out.push(RepeatField::Monthly);
        }
        out.extend([RepeatField::Ends, RepeatField::ShowOn, RepeatField::Early]);
        out
    }

    pub(crate) fn move_field(&mut self, delta: isize) {
        let fields = self.fields();
        let at = fields.iter().position(|f| *f == self.field).unwrap_or(0);
        let next = at.saturating_add_signed(delta).min(fields.len() - 1);
        self.field = fields[next];
    }

    fn touch(&mut self) {
        self.touched = true;
        self.error = None;
    }

    // -- free text ----------------------------------------------------------

    pub(crate) fn set_text(&mut self, text: String, today: NaiveDate) {
        self.text = text;
        self.touch();
        if self.text.trim().is_empty() {
            self.hint = None;
            return;
        }
        match nl::parse(&self.text, today) {
            Ok(parsed) => {
                self.hint = None;
                let RepeatConfig {
                    anchor,
                    offset_days,
                    ..
                } = self.cfg;
                self.cfg = RepeatConfig {
                    anchor,
                    offset_days,
                    ..parsed
                };
                self.sync_buffers();
            }
            Err(hint) => self.hint = Some(hint),
        }
    }

    // -- structured edits ---------------------------------------------------

    pub(crate) fn type_char(&mut self, c: char, today: NaiveDate) {
        match self.field {
            RepeatField::Text => {
                let mut text = std::mem::take(&mut self.text);
                text.push(c);
                self.set_text(text, today);
            }
            RepeatField::Every if c.is_ascii_digit() => {
                push_digit(&mut self.every_buf, c, NUMBER_DIGITS);
                self.apply_every();
            }
            RepeatField::Early if c.is_ascii_digit() => {
                push_digit(&mut self.early_buf, c, EARLY_DIGITS);
                self.cfg.offset_days = self.early_buf.parse().unwrap_or(0);
                self.touch();
            }
            RepeatField::Ends if self.end_kind == EndKind::Count && c.is_ascii_digit() => {
                push_digit(&mut self.end_buf, c, NUMBER_DIGITS);
                self.apply_end(today);
            }
            RepeatField::Ends if self.end_kind == EndKind::Date => {
                self.end_buf.push(c);
                self.apply_end(today);
            }
            RepeatField::Weekdays if c == ' ' => self.toggle_weekday(),
            RepeatField::Monthly => match c {
                ' ' => self.toggle_monthly_kind(),
                '[' => self.nudge_nth_weekday(-1),
                ']' => self.nudge_nth_weekday(1),
                _ => {}
            },
            RepeatField::Mode | RepeatField::ShowOn if c == ' ' => self.nudge(1, today),
            _ => {}
        }
    }

    /// Pasted text (`app::input::paste`): only into the fields that take
    /// typed text, filtered as typing filters it, with the field's re-parse
    /// run once. Choice fields (where a typed char is a command) drop it, and
    /// so does the stop-repeating confirm.
    pub(crate) fn paste_str(&mut self, text: &str, today: NaiveDate) {
        if self.confirm_stop {
            return;
        }
        let digits: Vec<char> = text.chars().filter(char::is_ascii_digit).collect();
        let push_digits = |buf: &mut String, max_len: usize| {
            digits.iter().for_each(|&c| push_digit(buf, c, max_len));
        };
        match self.field {
            RepeatField::Text => {
                let mut buf = std::mem::take(&mut self.text);
                buf.push_str(text);
                self.set_text(buf, today);
            }
            RepeatField::Every if !digits.is_empty() => {
                push_digits(&mut self.every_buf, NUMBER_DIGITS);
                self.apply_every();
            }
            RepeatField::Early if !digits.is_empty() => {
                push_digits(&mut self.early_buf, EARLY_DIGITS);
                self.cfg.offset_days = self.early_buf.parse().unwrap_or(0);
                self.touch();
            }
            RepeatField::Ends if self.end_kind == EndKind::Count && !digits.is_empty() => {
                push_digits(&mut self.end_buf, NUMBER_DIGITS);
                self.apply_end(today);
            }
            RepeatField::Ends if self.end_kind == EndKind::Date => {
                self.end_buf.push_str(text);
                self.apply_end(today);
            }
            RepeatField::Every
            | RepeatField::Early
            | RepeatField::Ends
            | RepeatField::Mode
            | RepeatField::Weekdays
            | RepeatField::Monthly
            | RepeatField::ShowOn => {}
        }
    }

    pub(crate) fn backspace(&mut self, today: NaiveDate) {
        match self.field {
            RepeatField::Text => {
                let mut text = std::mem::take(&mut self.text);
                text.pop();
                self.set_text(text, today);
            }
            RepeatField::Every => {
                self.every_buf.pop();
                self.apply_every();
            }
            RepeatField::Early => {
                self.early_buf.pop();
                self.cfg.offset_days = self.early_buf.parse().unwrap_or(0);
                self.touch();
            }
            RepeatField::Ends if self.end_kind != EndKind::Never => {
                self.end_buf.pop();
                self.apply_end(today);
            }
            _ => {}
        }
    }

    /// Left (-1) / Right (+1).
    pub(crate) fn nudge(&mut self, delta: i32, today: NaiveDate) {
        match self.field {
            RepeatField::Mode => self.toggle_mode(),
            RepeatField::Every => self.cycle_unit(delta),
            RepeatField::Weekdays => {
                let n = WEEK_ORDER.len() as i32;
                self.weekday_cursor = (self.weekday_cursor as i32 + delta).rem_euclid(n) as usize;
            }
            RepeatField::Monthly => self.nudge_monthly(delta),
            RepeatField::Ends => self.cycle_end(delta, today),
            RepeatField::ShowOn => {
                self.cfg.anchor = match self.cfg.anchor {
                    Anchor::Due => Anchor::Start,
                    Anchor::Start => Anchor::Due,
                };
                self.touch();
            }
            RepeatField::Early => {
                let n = i64::from(self.cfg.offset_days) + i64::from(delta);
                self.cfg.offset_days = u32::try_from(n.max(0)).unwrap_or(0);
                self.early_buf = self.cfg.offset_days.to_string();
                self.touch();
            }
            RepeatField::Text => {}
        }
    }

    fn apply_every(&mut self) {
        let n: u32 = self.every_buf.parse().unwrap_or(0);
        match &mut self.cfg.mode {
            Mode::AfterCompletion { interval_days } => *interval_days = n,
            Mode::Schedule => self.cfg.interval = n,
        }
        self.touch();
    }

    fn toggle_mode(&mut self) {
        let n: u32 = self.every_buf.parse().unwrap_or(1).max(1);
        self.cfg.mode = match self.cfg.mode {
            Mode::Schedule => Mode::AfterCompletion { interval_days: n },
            Mode::AfterCompletion { .. } => Mode::Schedule,
        };
        if self.cfg.mode == Mode::Schedule {
            self.cfg.interval = n;
        }
        self.touch();
        self.sync_buffers_keep_end();
    }

    fn sync_buffers_keep_end(&mut self) {
        let (kind, buf, err) = (self.end_kind, self.end_buf.clone(), self.end_error);
        self.sync_buffers();
        (self.end_kind, self.end_buf, self.end_error) = (kind, buf, err);
    }

    fn cycle_unit(&mut self, delta: i32) {
        if self.cfg.mode != Mode::Schedule {
            return; // after-completion is always days
        }
        const UNITS: [Frequency; 4] = [
            Frequency::Daily,
            Frequency::Weekly,
            Frequency::Monthly,
            Frequency::Yearly,
        ];
        let at = UNITS
            .iter()
            .position(|f| *f == self.cfg.frequency)
            .unwrap_or(0) as i32;
        self.cfg.frequency = UNITS[(at + delta).rem_euclid(4) as usize];
        match self.cfg.frequency {
            Frequency::Weekly if self.cfg.weekdays.is_empty() => {
                self.cfg.weekdays = vec![weekday_number(self.from)];
            }
            Frequency::Monthly => {
                self.cfg.monthly = MonthlyPattern::DayOfMonth(self.from.day());
            }
            _ => {}
        }
        self.touch();
    }

    fn toggle_weekday(&mut self) {
        let day = WEEK_ORDER[self.weekday_cursor];
        if let Some(at) = self.cfg.weekdays.iter().position(|d| *d == day) {
            self.cfg.weekdays.remove(at);
        } else {
            self.cfg.weekdays.push(day);
            self.cfg.weekdays.sort_by_key(|d| (*d + 6) % 7); // Mon first
        }
        self.touch();
    }

    fn toggle_monthly_kind(&mut self) {
        self.cfg.monthly = match self.cfg.monthly {
            MonthlyPattern::DayOfMonth(_) => MonthlyPattern::NthWeekday {
                week: 1,
                weekday: weekday_number(self.from),
            },
            MonthlyPattern::NthWeekday { .. } => MonthlyPattern::DayOfMonth(self.from.day()),
        };
        self.touch();
    }

    fn nudge_monthly(&mut self, delta: i32) {
        match self.cfg.monthly {
            MonthlyPattern::DayOfMonth(d) => {
                let next = (d as i32 - 1 + delta).rem_euclid(31) + 1;
                self.cfg.monthly = MonthlyPattern::DayOfMonth(next as u32);
            }
            MonthlyPattern::NthWeekday { week, weekday } => {
                let at = WEEK_CHOICES.iter().position(|w| *w == week).unwrap_or(0) as i32;
                let next = WEEK_CHOICES[(at + delta).rem_euclid(5) as usize];
                self.cfg.monthly = MonthlyPattern::NthWeekday {
                    week: next,
                    weekday,
                };
            }
        }
        self.touch();
    }

    fn nudge_nth_weekday(&mut self, delta: i32) {
        if let MonthlyPattern::NthWeekday { week, weekday } = self.cfg.monthly {
            let next = (i32::from(weekday) + delta).rem_euclid(7) as u8;
            self.cfg.monthly = MonthlyPattern::NthWeekday {
                week,
                weekday: next,
            };
            self.touch();
        }
    }

    fn cycle_end(&mut self, delta: i32, today: NaiveDate) {
        const KINDS: [EndKind; 3] = [EndKind::Never, EndKind::Count, EndKind::Date];
        let at = KINDS.iter().position(|k| *k == self.end_kind).unwrap_or(0) as i32;
        self.end_kind = KINDS[(at + delta).rem_euclid(3) as usize];
        self.end_buf = match self.end_kind {
            EndKind::Never => String::new(),
            EndKind::Count => "5".to_string(),
            EndKind::Date => nl_date::to_iso(today + chrono::Duration::days(90)),
        };
        self.apply_end(today);
    }

    fn apply_end(&mut self, today: NaiveDate) {
        self.end_error = None;
        self.cfg.end = match self.end_kind {
            EndKind::Never => End::Never,
            EndKind::Count => End::AfterCount(self.end_buf.parse().unwrap_or(0)),
            EndKind::Date => match nl_date::interpret(&self.end_buf, today) {
                DateInput::Resolved(d) => End::OnDate(d),
                DateInput::Empty | DateInput::Unparsed => {
                    self.end_error = Some("Couldn't read that end date");
                    End::Never
                }
            },
        };
        self.touch();
    }

    // -- result -------------------------------------------------------------

    /// What Enter does now.
    pub(crate) fn outcome(&self, today: NaiveDate) -> Outcome {
        if !self.touched {
            return match self.existing {
                Existing::None => Outcome::Invalid("Describe how it repeats first".to_string()),
                _ => Outcome::Unchanged,
            };
        }
        if let Some(hint) = self.hint {
            return Outcome::Invalid(hint.to_string());
        }
        if let Some(err) = self.end_error {
            return Outcome::Invalid(err.to_string());
        }
        if let Err(bad) = validate(&self.cfg, today) {
            return Outcome::Invalid(invalid_text(bad));
        }
        if matches!(&self.existing, Existing::Rule(old) if *old == self.cfg) {
            return Outcome::Unchanged;
        }
        Outcome::Save(self.cfg.clone())
    }

    /// The summary of the form as it stands (`None` while it has nothing
    /// valid to say).
    pub(crate) fn summary_line(&self, today: NaiveDate) -> Option<String> {
        (self.hint.is_none() && validate(&self.cfg, today).is_ok()).then(|| summary(&self.cfg))
    }

    /// `Next: 14 Oct, 16 Oct, 21 Oct` or the after-completion wording.
    pub(crate) fn preview_line(&self, today: NaiveDate) -> Option<String> {
        self.summary_line(today)?;
        Some(match preview(&self.cfg, self.from.max(today), 3) {
            Preview::AfterEachCompletion(text) => text,
            Preview::Dates(dates) if dates.is_empty() => "No more dates".to_string(),
            Preview::Dates(dates) => {
                let list: Vec<String> = dates
                    .iter()
                    .map(|d| d.format("%a %-d %b").to_string())
                    .collect();
                format!("Next: {}", list.join(", "))
            }
        })
    }

    /// `Mo Tu [We] …`-style letters for the weekday field, with selection.
    pub(crate) fn weekday_cells(&self) -> Vec<(&'static str, bool)> {
        WEEK_ORDER
            .iter()
            .map(|d| {
                (
                    WEEKDAY_LETTERS[usize::from(*d)],
                    self.cfg.weekdays.contains(d),
                )
            })
            .collect()
    }

    pub(crate) fn end_label(&self) -> String {
        match self.end_kind {
            EndKind::Never => "never".to_string(),
            EndKind::Count => format!("after {} times", self.end_buf),
            EndKind::Date => match self.cfg.end {
                End::OnDate(d) => format!("on {}", d.format("%-d %b %Y")),
                _ => format!("on {}?", self.end_buf),
            },
        }
    }
}

/// Digits the interval / day-gap and repeat-count fields take: the server
/// caps them at 999.
const NUMBER_DIGITS: usize = 3;
/// Digits the "show early" field takes.
const EARLY_DIGITS: usize = 4;

fn push_digit(buf: &mut String, c: char, max_len: usize) {
    if buf.len() < max_len {
        if buf == "0" {
            buf.clear();
        }
        buf.push(c);
    }
}

fn invalid_text(bad: Invalid) -> String {
    bad.message().to_string()
}

/// Weekday number as the server counts it (0 = Sunday).
fn weekday_number(date: NaiveDate) -> u8 {
    (date.weekday().num_days_from_sunday()) as u8
}

//! Task options — the `onComplete` follow-up actions (`cli-task-options`).
//!
//! Pure: typed reads over the verbatim `options` object, token expansion,
//! the follow-up a `createTask` action produces, the "unmodified follow-up"
//! predicate, and the whole-object writer. The completion post-step that
//! runs them lives in `apply`. Mirrors the web's
//! `services/domain/task-options.ts` (web D3–D5); the CLI deviations are in
//! the change's design (D2: area follows project, D3: `DD/MM/YYYY` dates).

mod apply;

pub(crate) use apply::{apply_on_complete, follow_up_content_eq, is_follow_up};

use chrono::{DateTime, Local, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::core::gtd::{self, GtdStatus};
use crate::core::month;
use crate::core::workspace::WorkspaceData;
use crate::models::Task;

/// Server `TaskOptions::MAX_TITLE`.
pub(crate) const TITLE_MAX: usize = 255;
/// Server `TaskOptions::MAX_NOTES`.
pub(crate) const NOTES_MAX: usize = 10_000;
/// Server `TaskOptions::MAX_DUE_OFFSET_DAYS`.
pub(crate) const DUE_OFFSET_MAX: u32 = 365;
/// Title used when a template expands to nothing.
pub(crate) const UNTITLED: &str = "Untitled follow-up";

const CREATE_TASK: &str = "createTask";

/// A follow-up's target list — the server's `GTD_TARGETS` wire names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum FollowUpList {
    #[default]
    Inbox,
    Today,
    Anytime,
    Someday,
    WaitingFor,
    Delegated,
}

impl FollowUpList {
    /// Editor cycle order.
    pub(crate) const ALL: [Self; 6] = [
        Self::Inbox,
        Self::Today,
        Self::Anytime,
        Self::Someday,
        Self::WaitingFor,
        Self::Delegated,
    ];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Inbox => "Inbox",
            Self::Today => "Today",
            Self::Anytime => "Anytime",
            Self::Someday => "Someday",
            Self::WaitingFor => "Waiting For",
            Self::Delegated => "Delegated",
        }
    }

    pub(crate) const fn status(self) -> GtdStatus {
        match self {
            Self::Inbox => GtdStatus::Inbox,
            Self::Today => GtdStatus::Today,
            Self::Anytime => GtdStatus::Anytime,
            Self::Someday => GtdStatus::Someday,
            Self::WaitingFor => GtdStatus::Waiting,
            Self::Delegated => GtdStatus::Delegated,
        }
    }

    /// The next (`forward`) or previous list, wrapping.
    pub(crate) fn cycle(self, forward: bool) -> Self {
        let i = Self::ALL.iter().position(|l| *l == self).unwrap_or(0);
        let n = Self::ALL.len();
        Self::ALL[if forward {
            (i + 1) % n
        } else {
            (i + n - 1) % n
        }]
    }
}

const fn yes() -> bool {
    true
}

/// `inherit` — every switch defaults to on (absent object or key).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Inherit {
    #[serde(default = "yes")]
    pub project: bool,
    #[serde(default = "yes")]
    pub area: bool,
    #[serde(default = "yes")]
    pub tags: bool,
}

impl Default for Inherit {
    fn default() -> Self {
        Self {
            project: true,
            area: true,
            tags: true,
        }
    }
}

/// One `onComplete` entry of type `createTask`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CreateTaskAction {
    pub gtd: FollowUpList,
    pub title: String,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub inherit: Inherit,
    #[serde(default)]
    pub flagged: bool,
    #[serde(default)]
    pub due_offset_days: Option<u32>,
}

impl Default for CreateTaskAction {
    /// The editor's defaults: Inbox, `{title}`, inherit everything.
    fn default() -> Self {
        Self {
            gtd: FollowUpList::Inbox,
            title: "{title}".to_string(),
            notes: None,
            inherit: Inherit::default(),
            flagged: false,
            due_offset_days: None,
        }
    }
}

impl CreateTaskAction {
    /// The first rule the server would reject, naming the field.
    pub(crate) fn validation_error(&self) -> Option<&'static str> {
        let title = self.title.trim();
        if title.is_empty() {
            return Some("Title is required");
        }
        if self.title.chars().count() > TITLE_MAX {
            return Some("Title is over 255 characters");
        }
        if self
            .notes
            .as_ref()
            .is_some_and(|n| n.chars().count() > NOTES_MAX)
        {
            return Some("Notes are over 10000 characters");
        }
        if self.due_offset_days.is_some_and(|d| d > DUE_OFFSET_MAX) {
            return Some("Due in must be 0–365 days");
        }
        None
    }

    /// One-line form summary: `→ Waiting For · Chase: {title}`.
    pub(crate) fn summary(&self) -> String {
        format!("→ {} · {}", self.gtd.label(), self.title)
    }

    /// Known keys written into an entry object, keeping the entry's others.
    fn write_into(&self, entry: &mut Map<String, Value>) {
        entry.insert("type".into(), Value::String(CREATE_TASK.into()));
        entry.insert(
            "gtd".into(),
            serde_json::to_value(self.gtd).unwrap_or(Value::Null),
        );
        entry.insert("title".into(), Value::String(self.title.clone()));
        match &self.notes {
            Some(notes) if !notes.is_empty() => {
                entry.insert("notes".into(), Value::String(notes.clone()));
            }
            _ => {
                entry.remove("notes");
            }
        }
        entry.insert(
            "inherit".into(),
            serde_json::to_value(self.inherit).unwrap_or(Value::Null),
        );
        entry.insert("flagged".into(), Value::Bool(self.flagged));
        match self.due_offset_days {
            Some(days) => {
                entry.insert("dueOffsetDays".into(), Value::from(days));
            }
            None => {
                entry.remove("dueOffsetDays");
            }
        }
    }
}

/// `createTask` actions of an options object, with their `onComplete`
/// index. Entries of another type, or that do not parse, are skipped (and
/// left untouched by every writer).
pub(crate) fn parse_actions(options: Option<&Value>) -> Vec<(usize, CreateTaskAction)> {
    let Some(entries) = options
        .and_then(|o| o.get("onComplete"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e.get("type").and_then(Value::as_str) == Some(CREATE_TASK))
        .filter_map(|(i, e)| {
            serde_json::from_value::<CreateTaskAction>(e.clone())
                .ok()
                .map(|a| (i, a))
        })
        .collect()
}

/// The origin stamp a follow-up carries: `(source id, completed at)`.
pub(crate) fn origin_of(task: &Task) -> Option<(&str, Option<&str>)> {
    let origin = task.options.as_ref()?.get("origin")?;
    if origin.get("type").and_then(Value::as_str) != Some("onComplete") {
        return None;
    }
    let source = origin.get("taskId").and_then(Value::as_str)?;
    Some((source, origin.get("at").and_then(Value::as_str)))
}

impl Task {
    /// The first `createTask` action — the one the form edits.
    pub(crate) fn on_complete_action(&self) -> Option<CreateTaskAction> {
        parse_actions(self.options.as_ref())
            .into_iter()
            .next()
            .map(|(_, a)| a)
    }

    /// Whole-object writer (design D5): the first `createTask` entry is
    /// replaced in place (its unknown keys kept), removed on `None`, or
    /// appended when there is none. Every other entry, key and `origin` is
    /// untouched; an emptied `onComplete` is dropped and an empty object is
    /// written as `null`. Marks the options for sending.
    pub(crate) fn set_on_complete_action(&mut self, action: Option<&CreateTaskAction>) {
        if self.on_complete_action().as_ref() == action {
            return;
        }
        let first = parse_actions(self.options.as_ref())
            .first()
            .map(|(i, _)| *i);
        let mut object = match self.options.take() {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        };
        let mut entries = match object.remove("onComplete") {
            Some(Value::Array(entries)) => entries,
            _ => Vec::new(),
        };
        match (first, action) {
            (Some(i), Some(action)) => {
                if let Some(Value::Object(entry)) = entries.get_mut(i) {
                    action.write_into(entry);
                }
            }
            (Some(i), None) => {
                entries.remove(i);
            }
            (None, Some(action)) => {
                let mut entry = Map::new();
                action.write_into(&mut entry);
                entries.push(Value::Object(entry));
            }
            (None, None) => {}
        }
        if !entries.is_empty() {
            object.insert("onComplete".into(), Value::Array(entries));
        }
        self.options = (!object.is_empty()).then_some(Value::Object(object));
        self.options_edited = true;
    }
}

/// Values the six tokens expand to.
pub(crate) struct TokenSource<'a> {
    pub title: &'a str,
    pub notes: Option<&'a str>,
    pub project: Option<&'a str>,
    pub area: Option<&'a str>,
    pub due: Option<&'a str>,
    pub completed_at: Option<&'a str>,
}

/// `DD/MM/YYYY` of a stored date. A bare/`T00:00:00Z` date is a calendar
/// date and is not shifted; any other timestamp is an instant shown in local
/// time.
pub(crate) fn format_date(value: &str) -> String {
    local_date(value).map_or_else(String::new, |d| d.format("%d/%m/%Y").to_string())
}

fn local_date(value: &str) -> Option<NaiveDate> {
    if value.len() == 10 || value.ends_with("T00:00:00Z") {
        return NaiveDate::parse_from_str(value.get(..10)?, "%Y-%m-%d").ok();
    }
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|d| d.with_timezone(&Local).date_naive())
}

/// Replace the six known tokens (design D3). Unknown tokens stay literal,
/// missing values expand to nothing, runs of spaces/tabs collapse, and each
/// line and the whole are trimmed — the web's `expandTokens`.
pub(crate) fn expand_tokens(template: &str, source: &TokenSource<'_>) -> String {
    let due = source.due.map(format_date);
    let completed = source.completed_at.map(format_date);
    let pairs: [(&str, &str); 6] = [
        ("{title}", source.title),
        ("{notes}", source.notes.unwrap_or("")),
        ("{project}", source.project.unwrap_or("")),
        ("{area}", source.area.unwrap_or("")),
        ("{due}", due.as_deref().unwrap_or("")),
        ("{completedDate}", completed.as_deref().unwrap_or("")),
    ];
    // Single pass so an expanded value that itself contains a token is not
    // expanded again.
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    'scan: while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let tail = &rest[open..];
        for (token, value) in pairs {
            if let Some(after) = tail.strip_prefix(token) {
                out.push_str(value);
                rest = after;
                continue 'scan;
            }
        }
        out.push('{');
        rest = &tail[1..];
    }
    out.push_str(rest);
    collapse_whitespace(&out)
}

fn collapse_whitespace(text: &str) -> String {
    let lines: Vec<String> = text
        .split('\n')
        .map(|line| {
            let mut out = String::with_capacity(line.len());
            let mut run = 0usize;
            for c in line.chars() {
                if c == ' ' || c == '\t' {
                    run += 1;
                    if run == 1 {
                        out.push(c);
                    } else if run == 2 {
                        out.pop();
                        out.push(' ');
                    }
                } else {
                    run = 0;
                    out.push(c);
                }
            }
            out.trim_matches(' ').to_string()
        })
        .collect();
    lines.join("\n").trim().to_string()
}

fn truncate_chars(text: String, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => text[..cut].to_string(),
        None => text,
    }
}

fn project_name<'a>(ws: &'a WorkspaceData, task: &'a Task) -> Option<&'a str> {
    let id = task.project_id.as_deref()?;
    ws.projects
        .iter()
        .find(|p| p.id == id)
        .map(|p| p.name.as_str())
        .or(task.project_name.as_deref())
}

fn area_name<'a>(ws: &'a WorkspaceData, task: &'a Task) -> Option<&'a str> {
    let id = task.area_id.as_deref()?;
    ws.areas
        .iter()
        .find(|a| a.id == id)
        .map(|a| a.name.as_str())
        .or(task.area_name.as_deref())
}

/// Expanded `(title, notes)` for `source` completed at `completed_at`.
pub(crate) fn expand_for(
    source: &Task,
    action: &CreateTaskAction,
    ws: &WorkspaceData,
    completed_at: &str,
) -> (String, Option<String>) {
    let tokens = TokenSource {
        title: &source.title,
        notes: source.notes.as_deref(),
        project: project_name(ws, source),
        area: area_name(ws, source),
        due: source.due_date.as_deref(),
        completed_at: Some(completed_at),
    };
    let mut title = truncate_chars(expand_tokens(&action.title, &tokens), TITLE_MAX);
    if title.is_empty() {
        title = UNTITLED.to_string();
    }
    let notes = action
        .notes
        .as_deref()
        .map(|n| expand_tokens(n, &tokens))
        .filter(|n| !n.is_empty());
    (title, notes)
}

/// Local calendar day of `completed_at` plus `days`, as a stored date.
fn due_from(completed_at: &str, days: u32) -> Option<String> {
    let day = month::add_days(local_date(completed_at)?, i64::from(days))?;
    Some(format!("{}T00:00:00Z", day.format("%Y-%m-%d")))
}

/// The follow-up `action` produces for `source` (design D2 / web D3):
/// always a root, never completed, `options = { origin }` so it never
/// chains. The status is applied last, so an Inbox follow-up drops its
/// inherited project/area (the CLI's inbox rule).
pub(crate) fn build_follow_up(
    source: &Task,
    action: &CreateTaskAction,
    ws: &WorkspaceData,
    completed_at: &str,
    rank: String,
) -> Task {
    let (title, notes) = expand_for(source, action, ws, completed_at);
    let project_id = source.project_id.clone().filter(|_| action.inherit.project);
    let area_id = match &project_id {
        // Area follows the project (web rule), whatever `inherit.area` says.
        Some(pid) => ws
            .projects
            .iter()
            .find(|p| &p.id == pid)
            .and_then(|p| p.area_id.clone())
            .or_else(|| source.area_id.clone()),
        None => source.area_id.clone().filter(|_| action.inherit.area),
    };
    let mut task = Task {
        id: uuid::Uuid::new_v4().to_string(),
        title,
        notes,
        order: Some(rank),
        project_id,
        area_id,
        tags: if action.inherit.tags {
            source.tags.clone()
        } else {
            Vec::new()
        },
        is_flagged: action.flagged,
        due_date: action
            .due_offset_days
            .and_then(|d| due_from(completed_at, d)),
        created_at: Some(completed_at.to_string()),
        updated_at: Some(completed_at.to_string()),
        options: Some(serde_json::json!({
            "origin": { "type": "onComplete", "taskId": source.id, "at": completed_at }
        })),
        options_edited: true,
        ..Task::default()
    };
    gtd::apply_status(&mut task, action.gtd.status());
    task
}

/// Unmodified = title, notes and GTD status still equal what `action`
/// produces for `source` now, anchored on the follow-up's own `origin.at`
/// (web D4). Anything else — date fields, tags — may change freely.
pub(crate) fn is_unmodified(
    follow_up: &Task,
    source: &Task,
    action: &CreateTaskAction,
    ws: &WorkspaceData,
) -> bool {
    let at = origin_of(follow_up)
        .and_then(|(_, at)| at)
        .unwrap_or_default();
    let (title, notes) = expand_for(source, action, ws, at);
    let mut flags = Task::default();
    gtd::apply_status(&mut flags, action.gtd.status());
    follow_up.title == title
        && follow_up.notes.as_deref().filter(|n| !n.is_empty()) == notes.as_deref()
        && follow_up.is_in_inbox == flags.is_in_inbox
        && follow_up.is_in_today == flags.is_in_today
        && follow_up.is_anytime == flags.is_anytime
        && follow_up.is_in_someday_maybe == flags.is_in_someday_maybe
        && follow_up.is_waiting_for == flags.is_waiting_for
        && follow_up.is_delegated == flags.is_delegated
}

#[cfg(test)]
mod tests;

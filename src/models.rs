//! Data models for the Irkless API.
//!
//! Contains entity types (Task, Project, Area, Tag, etc.). Endpoint-specific
//! wire types live in `api::wire`; the target environment in `environment`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct User {
    pub id: String,
    /// Shown by `irkless status`, so made safe to print as it is read.
    #[serde(deserialize_with = "printable_line")]
    pub email: String,
}

fn printable_line<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    String::deserialize(deserializer).map(|text| crate::core::sanitize::sanitize_line(&text))
}

#[derive(Debug, Default, Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Area {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub order: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    /// `#RRGGBB` cue colour, or `None` for no cue. Set on the web only: the
    /// CLI stores and displays it but never sends it (see `AreaApiPayload`).
    #[serde(default)]
    pub cue_color: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Tag {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub custom_color: Option<String>,
    #[serde(default)]
    pub text_color: Option<String>,
    /// Legacy web palette class (`tag_colour_1`..`tag_colour_6`). Read-only:
    /// it only lets old tags render in colour ([`Tag::display_color`]) and is
    /// never sent (`TagApiPayload`).
    #[serde(default)]
    pub color_style_class: Option<String>,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    /// Typed along with a task and not saved yet (`commands::save_typed_tags`).
    #[serde(skip)]
    pub is_typed: bool,
}

impl Tag {
    /// A new tag for a name typed along with a task: no colour, no parent.
    pub(crate) fn typed(name: String) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            is_typed: true,
            ..Self::default()
        }
    }

    /// Whether this is the copy on a task of a tag that was never stored nor
    /// sent. Up to 0.2.1 a tag typed along with a task was left like that, in
    /// these colours. No other tag has them: the server writes the text
    /// colour itself, in capitals.
    pub(crate) fn was_never_stored(&self) -> bool {
        self.custom_color.as_deref() == Some("#6b7280")
            && self.text_color.as_deref() == Some("#ffffff")
            && self.created_at.is_none()
    }

    /// The colour to draw this tag in: its `customColor`, else the hue of its
    /// legacy `colorStyleClass` (web `tag-colors.css`).
    pub(crate) fn display_color(&self) -> Option<&str> {
        self.custom_color
            .as_deref()
            .or_else(|| match self.color_style_class.as_deref()? {
                "tag_colour_1" => Some("#EF4444"),
                "tag_colour_2" => Some("#F59E0B"),
                "tag_colour_3" => Some("#10B981"),
                "tag_colour_4" => Some("#3B82F6"),
                "tag_colour_5" => Some("#8B5CF6"),
                "tag_colour_6" => Some("#EC4899"),
                _ => None,
            })
    }
}

/// A saved smart-filter ("collection"). Creatable/editable in the CLI
/// (`InputMode::CollectionForm`) and the web app; `filterRules` are
/// evaluated locally by `query::collections` with web-parity semantics
/// (typed rule model: `core::collection_rules`).
#[derive(Debug, Default, Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Collection {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub icon: Option<String>,
    /// Filter definition, evaluated locally by `query::collections` with
    /// the same semantics as the web frontend's client-side matcher.
    #[serde(default)]
    pub filter_rules: Option<serde_json::Value>,
    #[serde(default)]
    pub match_logic: Option<String>,
    #[serde(default)]
    pub sort_order: i64,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

/// A named set of member tasks and projects (`cli-plans`). At most one plan
/// is active (server `isActive`); it occupies the Today slot in every client.
/// Membership never writes the task. Every write is the whole object
/// (`PUT /api/plans/{id}`); `options` round-trips verbatim so keys this
/// client does not know survive.
#[derive(Debug, Default, Deserialize, Serialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Plan {
    pub id: String,
    pub name: String,
    /// Web glyph name (`PLAN_ICONS`); `None` = the default glyph.
    #[serde(default)]
    pub glyph: Option<String>,
    /// Opaque options object (`includeDue`, plus anything a newer client
    /// added). Read through `core::plans`, never rebuilt field by field.
    #[serde(default)]
    pub options: Option<serde_json::Value>,
    #[serde(default)]
    pub sort_order: i64,
    #[serde(default)]
    pub is_active: bool,
    #[serde(default)]
    pub task_ids: Vec<String>,
    #[serde(default)]
    pub project_ids: Vec<String>,
    /// Server tombstone: a delta row with this set removes the plan.
    #[serde(default)]
    pub deleted_at: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Attachment {
    pub id: String,
    pub filename: Option<String>,
    pub file_path: Option<String>,
    pub thumbnail_path: Option<String>,
    pub mime_type: Option<String>,
    pub size: Option<i64>,
    /// When the file will expire (ISO 8601); null until the owner is
    /// completed and logged. Absent on old servers.
    #[serde(default)]
    pub expires_at: Option<String>,
    /// When the file expired. Set means a stub: no file, no thumbnail.
    #[serde(default)]
    pub expired_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum TaskType {
    Task,
    Header,
}

#[derive(Debug, Default, Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Project {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub area_id: Option<String>,
    #[serde(default)]
    pub area_name: Option<String>,
    #[serde(default)]
    pub order: Option<String>,
    #[serde(default)]
    pub review_interval: Option<i32>,
    #[serde(default)]
    pub last_reviewed_at: Option<String>,
    #[serde(default)]
    pub next_review_date: Option<String>,
    #[serde(default)]
    pub is_overdue_for_review: bool,
    #[serde(default)]
    pub is_due_soon_for_review: bool,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    /// Soft-deleted: hidden from every live surface, shown only in Trash.
    #[serde(default)]
    pub is_trashed: bool,
    /// Server-stamped on the false→true transition (RFC 3339). Sort key and
    /// retention input; `None` until the trash has round-tripped.
    #[serde(default)]
    pub trashed_at: Option<String>,
    /// Client-generated UUID shared by every row trashed in one gesture.
    #[serde(default)]
    pub trashed_batch_id: Option<String>,
    /// Completion state: sent only when the CLI itself completed, logged or
    /// reopened the project (`edits.completion`), so a stale cache can never
    /// un-complete or un-log a project the web finished.
    #[serde(default)]
    pub is_completed: bool,
    #[serde(default)]
    pub completed_at: Option<String>,
    /// Logged projects appear only in the Logbook (web parity).
    #[serde(default)]
    pub is_logged: bool,
    /// The web's project notes (not `description`, which no client edits).
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub is_flagged: bool,
    /// Project Someday/Maybe: sent only when the CLI changed it
    /// (`edits.someday`), so a stale cache can never move a project the web
    /// changed.
    #[serde(default)]
    pub is_someday_maybe: bool,
    /// Project dates are server DATE columns; the CLI writes `YYYY-MM-DD` and
    /// reads whatever the API returns (date or date-time).
    #[serde(default)]
    pub start_date: Option<String>,
    #[serde(default)]
    pub due_date: Option<String>,
    /// Local-only marker of which web-edited fields the CLI changed, so the
    /// next upsert sends just those (pass-through hazard 1). Stored with the
    /// row, never sent, absent from server copies — so an adopted push
    /// response clears it.
    #[serde(
        default,
        rename = "_edits",
        skip_serializing_if = "ProjectEdits::is_empty"
    )]
    pub edits: ProjectEdits,
    /// Write-only create hint of a task ⇄ project conversion; see
    /// [`CopyAttachmentsFrom`].
    #[serde(
        default,
        rename = "_copyAttachmentsFrom",
        skip_serializing_if = "Option::is_none"
    )]
    pub copy_attachments_from: Option<CopyAttachmentsFrom>,
}

/// The conversion source whose attachments the server copies onto a row it
/// creates (`copyAttachmentsFrom`, task-project-conversion guide §5). Stored
/// with the new row until its create is adopted — the server copy has no
/// such key — and honoured by the server only on the PUT that creates it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CopyAttachmentsFrom {
    #[serde(rename = "type")]
    pub kind: CopySource,
    pub id: String,
}

/// Which kind of row a conversion copies attachments from (`type` on the
/// wire). A value this build doesn't know round-trips as `Other`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(from = "String", into = "String")]
pub(crate) enum CopySource {
    Task,
    Project,
    Other(String),
}

impl From<String> for CopySource {
    fn from(s: String) -> Self {
        match s.as_str() {
            "task" => Self::Task,
            "project" => Self::Project,
            _ => Self::Other(s),
        }
    }
}

impl From<CopySource> for String {
    fn from(kind: CopySource) -> Self {
        match kind {
            CopySource::Task => "task".to_string(),
            CopySource::Project => "project".to_string(),
            CopySource::Other(s) => s,
        }
    }
}

/// Which optional project fields the CLI edited since the last adopted push.
#[derive(Debug, Default, Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProjectEdits {
    #[serde(default, skip_serializing_if = "is_false")]
    pub notes: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub flag: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub start: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub due: bool,
    /// `isSomedayMaybe`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub someday: bool,
    /// `isCompleted`, `completedAt` and `isLogged`, sent together.
    #[serde(default, skip_serializing_if = "is_false")]
    pub completion: bool,
}

impl ProjectEdits {
    pub(crate) const fn is_empty(&self) -> bool {
        !(self.notes || self.flag || self.start || self.due || self.someday || self.completion)
    }

    /// Marks every field whose value differs between `before` and `after`.
    pub(crate) fn mark_changed(&mut self, before: &Project, after: &Project) {
        self.notes |= before.notes != after.notes;
        self.flag |= before.is_flagged != after.is_flagged;
        self.start |= before.start_date != after.start_date;
        self.due |= before.due_date != after.due_date;
        self.someday |= before.is_someday_maybe != after.is_someday_maybe;
        self.completion |= before.is_completed != after.is_completed
            || before.completed_at != after.completed_at
            || before.is_logged != after.is_logged;
    }
}

/// A task's repeat rule, as the server serialises it on the template row
/// (observed on dev 2026-10-13). Wire mirror only; the editor works on
/// `core::recurrence::RepeatConfig`.
#[derive(Debug, Default, Deserialize, Serialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecurrenceRule {
    #[serde(default)]
    pub repeat_mode: RepeatMode,
    /// RFC 5545 subset, e.g. `FREQ=WEEKLY;BYDAY=MO,TH`. Stale in
    /// `on_completion` mode: `completion_interval_days` wins there.
    #[serde(default)]
    pub rrule_string: String,
    #[serde(default)]
    pub completion_interval_days: Option<i64>,
    /// `due_date` | `start_date`.
    #[serde(default)]
    pub date_anchor: Option<String>,
    #[serde(default)]
    pub date_offset_days: Option<i64>,
    #[serde(default)]
    pub dtstart: Option<String>,
    #[serde(default)]
    pub until: Option<String>,
    #[serde(default)]
    pub count: Option<i64>,
    #[serde(default)]
    pub timezone: Option<String>,
    /// Skipped slots (`YYYY-MM-DD`). The server always sends the key (an
    /// empty list when nothing is skipped). `None` = a row stored before the
    /// CLI kept it: unknown, so Forecast projects nothing for the series
    /// (fail closed, `cli-forecast-ghosts`). Read-only, like the whole rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exdates: Option<Vec<String>>,
    /// When the series was stopped (an instant); `None` = running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_at: Option<String>,
}

/// How a repeat rule fires (`repeatMode`). Absent on the wire → empty
/// `Other`, so it serialises back as `""` exactly as the string field did; a
/// mode this build doesn't know round-trips too.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(from = "String", into = "String")]
pub(crate) enum RepeatMode {
    /// Fires on the rrule's calendar.
    Schedule,
    /// Fires `completionIntervalDays` after each completion.
    OnCompletion,
    Other(String),
}

impl Default for RepeatMode {
    fn default() -> Self {
        Self::Other(String::new())
    }
}

impl From<String> for RepeatMode {
    fn from(s: String) -> Self {
        match s.as_str() {
            "schedule" => Self::Schedule,
            "on_completion" => Self::OnCompletion,
            _ => Self::Other(s),
        }
    }
}

impl From<RepeatMode> for String {
    fn from(mode: RepeatMode) -> Self {
        match mode {
            RepeatMode::Schedule => "schedule".to_string(),
            RepeatMode::OnCompletion => "on_completion".to_string(),
            RepeatMode::Other(s) => s,
        }
    }
}

/// A task reminder as `TaskPresenter` serialises it. The CLI only carries
/// these through; it never edits them.
///
/// Field order is the keys' sorted order, which is how the former
/// `serde_json::Value` wrote them, so known shapes stay byte-identical.
/// Keys this build doesn't know are kept in `extra` (written after the
/// known ones).
#[derive(Debug, Default, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Reminder {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub is_sent: bool,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub scheduled_at: Option<String>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Default, Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Task {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub is_completed: bool,
    #[serde(default)]
    pub completion: Option<f32>,
    #[serde(default)]
    pub order: Option<String>,
    pub project_id: Option<String>,
    #[serde(default)]
    pub project_name: Option<String>,
    pub area_id: Option<String>,
    #[serde(default)]
    pub area_name: Option<String>,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub start_date: Option<String>,
    #[serde(default)]
    pub due_date: Option<String>,
    #[serde(default)]
    pub completed_at: Option<String>,
    #[serde(default)]
    pub is_flagged: bool,
    #[serde(default)]
    pub is_in_today: bool,
    #[serde(default)]
    pub is_in_someday_maybe: bool,
    #[serde(default)]
    pub is_in_inbox: bool,
    #[serde(default)]
    pub is_overdue: bool,
    #[serde(default)]
    pub is_anytime: bool,
    #[serde(default)]
    pub is_scheduled: bool,
    #[serde(default)]
    pub is_waiting_for: bool,
    #[serde(default)]
    pub is_delegated: bool,
    #[serde(default)]
    pub is_recurring: bool,
    #[serde(default)]
    pub is_template: bool,
    /// Id of the recurrence template this instance was generated from.
    /// Absent on non-recurring tasks and on the template itself; shared by
    /// every generated instance of one series (the collapse grouping key).
    #[serde(default)]
    pub template_id: Option<String>,
    /// 1-based position of this instance within its series (1 = first
    /// generated instance). Absent on non-recurring tasks.
    #[serde(default)]
    pub instance_number: Option<i32>,
    /// The series slot (`YYYY-MM-DD`) this occurrence fills, which its dates
    /// may since have moved away from. Absent on ordinary tasks, templates,
    /// rows from before slots existed and rows stored before the CLI kept
    /// it. Read-only: `task_to_api_json` never sends it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurrence_date: Option<String>,
    /// The repeat rule. Present on the hidden **template** row only (read via
    /// `/sync/*`); instances carry `template_id` instead. Read-only on the
    /// wire: rule writes go through `PUT /api/tasks/{id}/recurrence`, never the
    /// task payload (`sync::payload::task_to_api_json` ignores it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recurrence: Option<RecurrenceRule>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub tags: Vec<Tag>,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub subtasks: Vec<String>,
    #[serde(default)]
    pub reminders: Vec<Reminder>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub is_logged: bool,
    #[serde(default)]
    pub logged_area_name: Option<String>,
    #[serde(default)]
    pub logged_project_name: Option<String>,
    /// Parent title the server captured when this subtask was logged. The
    /// Logbook breadcrumb reads it and never resolves the live parent.
    /// Read-only: never sent on an upsert.
    #[serde(default)]
    pub logged_parent_title: Option<String>,
    /// The web's per-task options object, kept verbatim (unknown keys
    /// included). The CLI reads only `subtaskCompletion`; the payload omits
    /// the object unless `options_edited` is set.
    #[serde(default)]
    pub options: Option<serde_json::Value>,
    /// Local-only marker: the task form changed `options`, so the next
    /// upsert sends the whole object. Stored with the row (a restart before
    /// the push keeps it), never sent, and absent from server copies — so an
    /// adopted push response clears it.
    #[serde(default, rename = "_optionsEdited", skip_serializing_if = "is_false")]
    pub options_edited: bool,
    /// API discriminator. Absent/default means a regular task; headers are
    /// visual-only dividers inside project/area views.
    #[serde(default, rename = "type")]
    pub task_type: Option<TaskType>,
    /// Soft-deleted: hidden from every live surface, shown only in Trash.
    #[serde(default)]
    pub is_trashed: bool,
    /// Server-stamped on the false→true transition (RFC 3339). Sort key and
    /// retention input; `None` until the trash has round-tripped.
    #[serde(default)]
    pub trashed_at: Option<String>,
    /// Client-generated UUID shared by every row trashed in one gesture.
    #[serde(default)]
    pub trashed_batch_id: Option<String>,
    /// Display-only marker (subtask-context QoL): true on a faded parent row
    /// injected into a view solely because one of its subtasks matched the
    /// view's filter. Set only on display-list clones — never on store
    /// entities, never serialized or synced. On these clones `subtasks` is
    /// overwritten with the ids of only the view-matching children.
    #[serde(skip)]
    pub is_context_parent: bool,
    /// Display-only marker (`cli-inbox-departures`): true on a Left Inbox
    /// row's clone, so it fades and carries its reason while the same task's
    /// live row (a completed one is listed in both) does not. Never on store
    /// entities, never serialized or synced.
    #[serde(skip)]
    pub is_inbox_departure: bool,
    /// Write-only create hint of a task ⇄ project conversion; see
    /// [`CopyAttachmentsFrom`].
    #[serde(
        default,
        rename = "_copyAttachmentsFrom",
        skip_serializing_if = "Option::is_none"
    )]
    pub copy_attachments_from: Option<CopyAttachmentsFrom>,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's skip_serializing_if passes &T
const fn is_false(value: &bool) -> bool {
    !*value
}

impl Task {
    /// True when this row is a visual-only header, not a real task.
    pub(crate) const fn is_header(&self) -> bool {
        matches!(self.task_type, Some(TaskType::Header))
    }

    /// `options.subtaskCompletion == "independent"`: the parent's completion
    /// is its own, and subtask events never change it. Absent, `null`, `{}`
    /// and `"mirror"` all mean the default mirror.
    pub(crate) fn is_completion_independent(&self) -> bool {
        self.options
            .as_ref()
            .and_then(|o| o.get("subtaskCompletion"))
            .and_then(serde_json::Value::as_str)
            == Some("independent")
    }

    /// Set or clear the independent option, keeping every other key of the
    /// options object. Mirror is written by removing the key; an object left
    /// empty stays `{}` (the server treats it as default). Marks the options
    /// for sending on the next upsert.
    pub(crate) fn set_completion_independent(&mut self, independent: bool) {
        if self.is_completion_independent() == independent {
            return;
        }
        let mut object = match self.options.take() {
            Some(serde_json::Value::Object(map)) => map,
            _ => serde_json::Map::new(),
        };
        if independent {
            object.insert(
                "subtaskCompletion".to_string(),
                serde_json::Value::String("independent".to_string()),
            );
        } else {
            object.remove("subtaskCompletion");
        }
        self.options = Some(serde_json::Value::Object(object));
        self.options_edited = true;
    }
}

#[cfg(test)]
mod tests;

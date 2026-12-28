//! Reusable Irkless domain primitives shared by CLI-facing code and future clients.
//!
//! This module intentionally avoids terminal, filesystem, and HTTP concerns. The
//! first extraction step keeps existing behaviour in place while moving entity
//! identity, sync metadata, and workspace snapshots out of adapter-specific code.

pub(crate) mod account;
pub(crate) mod area_cue;
pub(crate) mod attachment_open;
pub(crate) mod attachment_save;
pub(crate) mod attachments;
pub(crate) mod calendar_periods;
pub(crate) mod capture;
pub(crate) mod collection_rules;
pub(crate) mod collection_summary;
pub(crate) mod commands;
pub(crate) mod date_condense;
pub(crate) mod entity;
pub(crate) mod focus;
pub(crate) mod gtd;
pub(crate) mod inbox_watch;
pub(crate) mod keymap;
pub(crate) mod links;
pub(crate) mod month;
pub(crate) mod nl_date;
pub(crate) mod plans;
pub(crate) mod project_state;
pub(crate) mod quick_add;
pub(crate) mod rank;
pub(crate) mod recurrence;
pub(crate) mod sanitize;
pub(crate) mod status_groups;
pub(crate) mod subtasks;
pub(crate) mod sync_metadata;
pub(crate) mod tag_tree;
pub(crate) mod task_options;
pub(crate) mod text_wrap;
pub(crate) mod view_prefs;
pub(crate) mod wide_periods;
pub(crate) mod workspace;

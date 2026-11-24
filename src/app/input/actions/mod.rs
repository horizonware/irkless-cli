//! Keys of the task and project actions that open a prompt or mode: bulk
//! actions on marked tasks, parent/project completion, delete confirmation,
//! task ⇄ project conversion, move, reorder, the defer prompt, and plans.

pub(super) mod bulk;
pub(super) mod complete_parent;
pub(super) mod complete_project;
pub(super) mod confirm_delete;
pub(super) mod convert;
pub(super) mod defer_prompt;
pub(super) mod move_task;
pub(super) mod plans;
pub(super) mod reorder;

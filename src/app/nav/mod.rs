//! Moving around: selection and list cursors, the info-pane rows, search
//! results, Leap, the sidebar rows per view, Trash's Back control, `[`/`]`
//! view history and the `g t` jump to a task's tag.

pub(super) mod info_pane;
pub(crate) mod keep_place;
pub(super) mod leap;
pub(crate) mod list_nav;
pub(super) mod search_nav;
pub(super) mod selection;
pub(super) mod sidebar_build;
pub(crate) mod tag_jump;
pub(super) mod trash_nav;
pub(crate) mod view_history;

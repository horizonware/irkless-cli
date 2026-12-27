//! The state `App` is made of: the entity cache, the grouped UI state, modal
//! and prompt state, the mutation queue, and the view vocabulary the panes
//! render.

pub(super) mod data;
pub(super) mod modal_state;
pub(super) mod pending;
pub(super) mod preview_cache;
pub(super) mod ui_groups;
pub(super) mod ui_state;
pub(super) mod view_types;

//! Form and picker state: the collection, project and tag forms, the task
//! form's field/focus state and Follow-up draft, and the emoji picker. Their
//! key handlers live in `input`, their drawing in `rendering`.

pub(super) mod area_form;
pub(super) mod collection_form;
pub(super) mod emoji_picker;
pub(crate) mod follow_up;
pub(super) mod project_form;
pub(crate) mod sent;
pub(super) mod tag_form;
pub(super) mod task_form_state;

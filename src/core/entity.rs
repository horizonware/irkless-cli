//! Entity identity and typed entity names used by storage and API boundaries.

use crate::models::{Area, Collection, Plan, Project, Tag, Task};

/// Stable entity buckets used by local stores and remote sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum EntityKind {
    Tasks,
    Projects,
    Areas,
    Tags,
    Collections,
    Plans,
}

impl EntityKind {
    /// Local JSON bucket name used by the CLI store.
    pub(crate) const ALL: [Self; 6] = [
        Self::Tasks,
        Self::Projects,
        Self::Areas,
        Self::Tags,
        Self::Collections,
        Self::Plans,
    ];

    pub(crate) const fn as_store_name(self) -> &'static str {
        match self {
            Self::Tasks => "tasks",
            Self::Projects => "projects",
            Self::Areas => "areas",
            Self::Tags => "tags",
            Self::Collections => "collections",
            Self::Plans => "plans",
        }
    }

    /// Backend URL segment used by generic entity sync endpoints.
    pub(crate) const fn as_api_path(self) -> &'static str {
        match self {
            Self::Tasks => "tasks",
            Self::Projects => "projects",
            Self::Areas => "areas",
            Self::Tags => "tags",
            Self::Collections => "collections",
            Self::Plans => "plans",
        }
    }
}

/// Trait for entities that carry a stable backend/client ID.
pub(crate) trait HasId {
    fn id(&self) -> &str;
}

impl HasId for Task {
    fn id(&self) -> &str {
        &self.id
    }
}

impl HasId for Project {
    fn id(&self) -> &str {
        &self.id
    }
}

impl HasId for Area {
    fn id(&self) -> &str {
        &self.id
    }
}

impl HasId for Tag {
    fn id(&self) -> &str {
        &self.id
    }
}

impl HasId for Collection {
    fn id(&self) -> &str {
        &self.id
    }
}

impl HasId for Plan {
    fn id(&self) -> &str {
        &self.id
    }
}

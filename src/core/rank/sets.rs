//! Entities → contract rows, and the one display-order comparator.
//!
//! A rank set is EVERY locally held row of an entity type — live, completed,
//! logged, trashed, templates, recurring instances (spec "Rank Sequences Per
//! User"): callers pass `WorkspaceCache::ranked_tasks()` /
//! `ranked_projects()` / the areas, never a view's visible rows. Rows pending
//! a purge never reach the cache (the store filters tombstones), so they are
//! not members either.

use std::cmp::Ordering;

use super::gap::{RankRow, compare_by_rank as compare_raw};
use super::key::canonicalise;
use crate::models::{Area, Project, Task};

/// Anything that carries a rank (tasks, projects, areas).
pub(crate) trait Rankable {
    fn rank_id(&self) -> &str;
    fn rank(&self) -> Option<&str>;
    fn rank_created_at(&self) -> Option<&str>;
    /// Tasks only: the parent task id.
    fn rank_parent_id(&self) -> Option<&str> {
        None
    }
}

impl Rankable for Task {
    fn rank_id(&self) -> &str {
        &self.id
    }
    fn rank(&self) -> Option<&str> {
        self.order.as_deref()
    }
    fn rank_created_at(&self) -> Option<&str> {
        self.created_at.as_deref()
    }
    fn rank_parent_id(&self) -> Option<&str> {
        self.parent_id.as_deref().filter(|p| !p.is_empty())
    }
}

impl Rankable for Project {
    fn rank_id(&self) -> &str {
        &self.id
    }
    fn rank(&self) -> Option<&str> {
        self.order.as_deref()
    }
    fn rank_created_at(&self) -> Option<&str> {
        self.created_at.as_deref()
    }
}

impl Rankable for Area {
    fn rank_id(&self) -> &str {
        &self.id
    }
    fn rank(&self) -> Option<&str> {
        self.order.as_deref()
    }
    fn rank_created_at(&self) -> Option<&str> {
        self.created_at.as_deref()
    }
}

impl<T: Rankable + ?Sized> Rankable for &T {
    fn rank_id(&self) -> &str {
        (**self).rank_id()
    }
    fn rank(&self) -> Option<&str> {
        (**self).rank()
    }
    fn rank_created_at(&self) -> Option<&str> {
        (**self).rank_created_at()
    }
    fn rank_parent_id(&self) -> Option<&str> {
        (**self).rank_parent_id()
    }
}

impl<T: Rankable + ?Sized> Rankable for Box<T> {
    fn rank_id(&self) -> &str {
        (**self).rank_id()
    }
    fn rank(&self) -> Option<&str> {
        (**self).rank()
    }
    fn rank_created_at(&self) -> Option<&str> {
        (**self).rank_created_at()
    }
    fn rank_parent_id(&self) -> Option<&str> {
        (**self).rank_parent_id()
    }
}

/// Display order (spec "Display Order Tie-Break"): rank value → `createdAt`
/// → `id`; rows without a valid rank last. Use for EVERY manual-order sort.
pub(crate) fn compare_by_rank<A: Rankable + ?Sized, B: Rankable + ?Sized>(
    a: &A,
    b: &B,
) -> Ordering {
    compare_raw(
        a.rank(),
        a.rank_created_at(),
        a.rank_id(),
        b.rank(),
        b.rank_created_at(),
        b.rank_id(),
    )
}

/// Rank VALUE comparison of two stored ranks (no tie-break); a missing or
/// invalid rank sorts after every valid one.
pub(crate) fn compare_rank_values(a: Option<&str>, b: Option<&str>) -> Ordering {
    compare_raw(a, None, "", b, None, "")
}

/// Contract row for a stored entity: canonical rank (`None` when absent / invalid).
pub(crate) fn to_rank_row<T: Rankable + ?Sized>(row: &T) -> RankRow {
    RankRow {
        id: row.rank_id().to_string(),
        rank: row.rank().and_then(canonicalise),
        parent_id: row.rank_parent_id().map(str::to_string),
        created_at: row.rank_created_at().map(str::to_string),
    }
}

/// Contract rows for a whole rank set.
pub(crate) fn rank_rows<'a, T, I>(rows: I) -> Vec<RankRow>
where
    T: Rankable + ?Sized + 'a,
    I: IntoIterator<Item = &'a T>,
{
    rows.into_iter().map(|row| to_rank_row(row)).collect()
}

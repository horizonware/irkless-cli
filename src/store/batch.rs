//! All-or-nothing writes across entity files: one [`Batch`] = one local
//! save of a whole `ChangeSet`.
//!
//! Each op runs against an in-memory copy of its file (loaded on first
//! touch), with exactly the single-op semantics of `Store::add_entity` /
//! `update_entity` / `mark_deleted`. [`Batch::commit`] then writes every
//! touched file's `.tmp` first and renames only once they all landed; a
//! failed rename puts the already-renamed files back. Nothing is written
//! before `commit`, so dropping a batch (or an op error) writes nothing.
//!
//! The data lock is held from the first load until the batch is gone, so no
//! other process changes a staged file, or whose data it is, before the last
//! rename (or the last file put back).

use anyhow::{Context, Result};
use std::fs;
use std::path::PathBuf;

use super::{Store, StoredEntity, WithSync, add_in, mark_deleted_in, update_in};
use crate::core::entity::EntityKind;
use crate::file_lock::Held;
use crate::fs_security::set_private_file_permissions;
use crate::models::{Area, Collection, Plan, Project, Tag, Task};

/// One entity file staged in memory.
pub(crate) struct Staged<T> {
    entities: Vec<WithSync<T>>,
    dirty: bool,
}

/// Pending writes across the entity files, applied by [`Batch::commit`].
pub(crate) struct Batch<'s> {
    store: &'s Store,
    held: Option<Held>,
    tasks: Option<Staged<Task>>,
    projects: Option<Staged<Project>>,
    areas: Option<Staged<Area>>,
    tags: Option<Staged<Tag>>,
    plans: Option<Staged<Plan>>,
    /// Test hook: make the rename of this kind's file fail.
    #[cfg(test)]
    pub(super) fail_rename_of: Option<EntityKind>,
}

/// An entity kind a [`Batch`] can stage: its slot (the file is `KIND`'s).
pub(crate) trait Batched: StoredEntity {
    fn slot<'b>(batch: &'b mut Batch<'_>) -> &'b mut Option<Staged<Self>>;
}

/// The one place an entity type is registered with the store: its
/// [`StoredEntity`] file and, with a slot field, its [`Batched`] slot.
macro_rules! batched {
    ($ty:ty, $kind:expr) => {
        impl StoredEntity for $ty {
            const KIND: EntityKind = $kind;
        }
    };
    ($ty:ty, $kind:expr, $field:ident) => {
        batched!($ty, $kind);
        impl Batched for $ty {
            fn slot<'b>(batch: &'b mut Batch<'_>) -> &'b mut Option<Staged<Self>> {
                &mut batch.$field
            }
        }
    };
}

batched!(Task, EntityKind::Tasks, tasks);
batched!(Project, EntityKind::Projects, projects);
batched!(Area, EntityKind::Areas, areas);
batched!(Tag, EntityKind::Tags, tags);
batched!(Plan, EntityKind::Plans, plans);
// Collections are never part of a ChangeSet, so they have no batch slot.
batched!(Collection, EntityKind::Collections);

/// A serialised file ready to swap in, with what to put back if a later
/// rename fails.
struct Prepared {
    #[cfg_attr(not(test), allow(dead_code))]
    kind: EntityKind,
    path: PathBuf,
    tmp: PathBuf,
    json: String,
    /// The file's bytes before the batch; `None` when it didn't exist.
    original: Option<String>,
}

impl Store {
    /// Start an all-or-nothing write across entity files.
    pub(crate) const fn batch(&self) -> Batch<'_> {
        Batch {
            store: self,
            held: None,
            tasks: None,
            projects: None,
            areas: None,
            tags: None,
            plans: None,
            #[cfg(test)]
            fail_rename_of: None,
        }
    }
}

impl Batch<'_> {
    fn staged<T: Batched>(&mut self) -> Result<&mut Staged<T>> {
        let store = self.store;
        self.hold()?;
        let slot = T::slot(self);
        if slot.is_none() {
            *slot = Some(Staged {
                entities: store.load::<T>()?,
                dirty: false,
            });
        }
        slot.as_mut()
            .context("staged entity file vanished after loading")
    }

    fn hold(&mut self) -> Result<()> {
        if self.held.is_none() {
            self.held = Some(self.store.hold()?);
        }
        Ok(())
    }

    /// `Store::add_entity`, staged.
    pub(crate) fn add<T: Batched>(&mut self, entity: T) -> Result<bool> {
        let staged = self.staged::<T>()?;
        let added = add_in(&mut staged.entities, entity);
        staged.dirty |= added;
        Ok(added)
    }

    /// `Store::update_entity`, staged.
    pub(crate) fn update<T: Batched>(
        &mut self,
        id: &str,
        updater: impl FnOnce(&mut T),
    ) -> Result<Option<T>> {
        let staged = self.staged::<T>()?;
        let updated = update_in(&mut staged.entities, id, updater);
        staged.dirty |= updated.is_some();
        Ok(updated)
    }

    /// `Store::mark_deleted`, staged.
    pub(crate) fn mark_deleted<T: Batched>(&mut self, id: &str) -> Result<bool> {
        let staged = self.staged::<T>()?;
        let found = mark_deleted_in(&mut staged.entities, id);
        staged.dirty |= found;
        Ok(found)
    }

    /// Write every touched file, or none of them.
    pub(crate) fn commit(mut self) -> Result<()> {
        self.hold()?;
        self.store.guard.check()?;
        let mut prepared = Vec::new();
        self.prepare(self.tasks.as_ref(), &mut prepared)?;
        self.prepare(self.projects.as_ref(), &mut prepared)?;
        self.prepare(self.areas.as_ref(), &mut prepared)?;
        self.prepare(self.tags.as_ref(), &mut prepared)?;
        self.prepare(self.plans.as_ref(), &mut prepared)?;

        // Phase 1: every temp file, before any real file changes.
        for (i, p) in prepared.iter().enumerate() {
            let written = fs::write(&p.tmp, &p.json)
                .with_context(|| format!("Failed to write temp file {}", p.tmp.display()))
                .and_then(|()| {
                    set_private_file_permissions(&p.tmp).with_context(|| {
                        format!("Failed to set private mode on {}", p.tmp.display())
                    })
                });
            if let Err(e) = written {
                for done in &prepared[..=i] {
                    let _ = fs::remove_file(&done.tmp);
                }
                return Err(e);
            }
        }

        // Phase 2: swap them in. A rename failing here is rare (same
        // directory); put back what was already swapped so the files still
        // agree with each other.
        for (i, p) in prepared.iter().enumerate() {
            let renamed = self.rename(p);
            if let Err(e) = renamed {
                for left in &prepared[i..] {
                    let _ = fs::remove_file(&left.tmp);
                }
                for done in prepared[..i].iter().rev() {
                    roll_back(done);
                }
                return Err(e);
            }
            // The temp file was already made private and rename keeps its
            // mode; failing here would strand a half-swapped batch.
            if let Err(e) = set_private_file_permissions(&p.path) {
                log::warn!("Failed to set private mode on {}: {e:#}", p.path.display());
            }
        }
        Ok(())
    }

    fn rename(&self, p: &Prepared) -> Result<()> {
        #[cfg(test)]
        if self.fail_rename_of == Some(p.kind) {
            anyhow::bail!("injected rename failure for {}", p.path.display());
        }
        fs::rename(&p.tmp, &p.path).with_context(|| {
            format!(
                "Failed to rename {} to {}",
                p.tmp.display(),
                p.path.display()
            )
        })
    }

    fn prepare<T: Batched>(
        &self,
        staged: Option<&Staged<T>>,
        out: &mut Vec<Prepared>,
    ) -> Result<()> {
        let Some(staged) = staged.filter(|s| s.dirty) else {
            return Ok(());
        };
        let path = self.store.entity_path(T::KIND);
        let json = serde_json::to_string_pretty(&staged.entities)
            .context("Failed to serialize entities to JSON")?;
        let original = match fs::read_to_string(&path) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                return Err(e).with_context(|| format!("Failed to read {}", path.display()));
            }
        };
        out.push(Prepared {
            kind: T::KIND,
            tmp: path.with_extension("tmp"),
            path,
            json,
            original,
        });
        Ok(())
    }
}

/// Restore one already-swapped file to its pre-batch bytes (best effort:
/// the commit is failing anyway, and the error is what gets reported).
fn roll_back(p: &Prepared) {
    let restored = match &p.original {
        Some(text) => super::atomic_write_str(&p.path, text),
        None => fs::remove_file(&p.path).map_err(anyhow::Error::from),
    };
    if let Err(e) = restored {
        log::error!(
            "Failed to roll back {} after a failed batch write: {e:#}",
            p.path.display()
        );
    }
}

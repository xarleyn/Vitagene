use super::*;
use std::fs;
use std::path::Path;

use super::WorldRepository;
use crate::cas::{CasLimits, CasStore};
use crate::catalog::{CATALOG_FILENAME, Catalog};
use crate::error::PersistenceError;
use crate::retention::RepoLimits;

impl WorldRepository {
    /// Open or initialize a world repository at `world_dir`.
    /// Also reads pre-paging local sections up to the joined section limit.
    pub fn open(world_dir: impl AsRef<Path>) -> Result<Self, PersistenceError> {
        let mut repo = Self::open_with_limits(world_dir, CasLimits::default())?;
        repo.cas.enable_legacy_section_reads();
        Ok(repo)
    }

    /// Open or initialize a world repository with explicit CAS limits.
    pub fn open_with_limits(
        world_dir: impl AsRef<Path>,
        limits: CasLimits,
    ) -> Result<Self, PersistenceError> {
        Self::open_with_config(world_dir, limits, RepoLimits::default())
    }

    /// Open or initialize a world repository with explicit CAS limits and
    /// repository soft/hard quota configuration.
    pub fn open_with_config(
        world_dir: impl AsRef<Path>,
        cas_limits: CasLimits,
        repo_limits: RepoLimits,
    ) -> Result<Self, PersistenceError> {
        let world_dir = world_dir.as_ref().to_path_buf();
        fs::create_dir_all(&world_dir).map_err(|e| PersistenceError::io(&world_dir, e))?;
        for sub in ["objects", "staging", "locks", "exports"] {
            let path = world_dir.join(sub);
            fs::create_dir_all(&path).map_err(|e| PersistenceError::io(&path, e))?;
        }
        let cas = CasStore::with_limits(&world_dir, cas_limits)?;
        let catalog = Catalog::open(&world_dir.join(CATALOG_FILENAME))?;
        Ok(Self {
            world_dir,
            cas,
            catalog,
            writer_lock: Mutex::new(()),
            repo_limits: Mutex::new(repo_limits),
        })
    }

    /// Open or initialize `root/worlds/<world-id-hex>/`.
    pub fn open_in_root(
        root: impl AsRef<Path>,
        world_id: WorldId,
    ) -> Result<Self, PersistenceError> {
        let dir = root.as_ref().join("worlds").join(world_id.to_hex());
        Self::open(dir)
    }

    pub fn world_dir(&self) -> &Path {
        &self.world_dir
    }

    pub fn cas(&self) -> &CasStore {
        &self.cas
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    pub(crate) fn writer_guard(&self) -> Result<std::sync::MutexGuard<'_, ()>, PersistenceError> {
        self.writer_lock
            .lock()
            .map_err(|_| PersistenceError::LockPoisoned)
    }

    /// Replace the repository soft/hard quota configuration.
    pub fn set_repo_limits(&self, limits: RepoLimits) -> Result<(), PersistenceError> {
        let mut guard = self
            .repo_limits
            .lock()
            .map_err(|_| PersistenceError::LockPoisoned)?;
        *guard = limits;
        Ok(())
    }

    /// Current repository soft/hard quota configuration.
    pub fn repo_limits(&self) -> Result<RepoLimits, PersistenceError> {
        let guard = self
            .repo_limits
            .lock()
            .map_err(|_| PersistenceError::LockPoisoned)?;
        Ok(*guard)
    }
}

use super::*;
use vitagene_protocol::{BranchId, CheckpointId};

use super::{BranchInfo, CheckpointFilter, CheckpointSummary, WorldRepository};
use crate::error::PersistenceError;

impl WorldRepository {
    /// List checkpoints with catalog-level filters.
    pub fn list_checkpoints(
        &self,
        filter: &CheckpointFilter,
    ) -> Result<Vec<CheckpointSummary>, PersistenceError> {
        let rows = self.catalog.checkpoint_rows()?;
        let all_tags = self.catalog.all_tags()?;
        let mut out = Vec::new();
        for row in rows {
            if !filter.include_pruned && row.status != CheckpointStatus::Committed {
                continue;
            }
            if let Some(branch) = filter.branch_id
                && row.branch_id != branch
            {
                continue;
            }
            if let Some(min) = filter.tick_min
                && row.tick < min
            {
                continue;
            }
            if let Some(max) = filter.tick_max
                && row.tick > max
            {
                continue;
            }
            if let Some(pinned) = filter.pinned
                && row.pinned != pinned
            {
                continue;
            }
            let tags = all_tags.get(&row.id).cloned().unwrap_or_default();
            if let Some(tag) = &filter.tag
                && !tags.contains(tag)
            {
                continue;
            }
            let manifest = self.read_manifest_object(row.id)?;
            if let Some(reason) = filter.reason
                && !manifest.reasons.contains(&reason)
            {
                continue;
            }
            out.push(CheckpointSummary {
                id: row.id,
                world_id: row.world_id,
                branch_id: row.branch_id,
                parent_id: row.parent_id,
                tick: row.tick,
                created_at: row.created_at,
                state_hash: row.state_hash,
                status: row.status,
                pinned: row.pinned,
                tags,
                reasons: manifest.reasons,
            });
        }
        Ok(out)
    }

    /// Current head of a branch (`Ok(None)` if the branch exists with no head;
    /// `BranchNotFound` if the branch is unknown).
    pub fn branch_head(
        &self,
        branch_id: BranchId,
    ) -> Result<Option<CheckpointId>, PersistenceError> {
        let branch = self
            .catalog
            .branch_row(branch_id)?
            .ok_or(PersistenceError::BranchNotFound { branch_id })?;
        Ok(branch.head_checkpoint)
    }

    /// List all branches in the catalog.
    pub fn list_branches(&self) -> Result<Vec<BranchInfo>, PersistenceError> {
        self.catalog.branch_rows()
    }

    /// Create a named branch pointing at an existing checkpoint (or empty).
    /// When `head_checkpoint` is `Some`, both head and fork checkpoint point
    /// to it so later commits invalidate the old head via CAS.
    pub fn create_branch(
        &self,
        branch_id: BranchId,
        name: &str,
        head_checkpoint: Option<CheckpointId>,
    ) -> Result<(), PersistenceError> {
        let _writer = self.writer_guard()?;
        let world_id = self.catalog.world_id()?.ok_or_else(|| {
            PersistenceError::InvalidRequest(
                "cannot create a branch before the first commit registers the world".to_owned(),
            )
        })?;
        self.catalog
            .insert_branch(branch_id, world_id, name, head_checkpoint, head_checkpoint)
    }

    pub fn add_tag(&self, id: CheckpointId, tag: &str) -> Result<(), PersistenceError> {
        self.catalog.add_tag(id, tag)
    }

    /// Soft-delete (prune) a checkpoint after verifying it is not a branch
    /// head, fork checkpoint, or pinned. The checkpoint row/tags remain in the
    /// catalog with status `pruned`; its unreferenced objects become GC
    /// candidates after the next retention/GC pass.
    pub fn delete_checkpoint(&self, id: CheckpointId) -> Result<(), PersistenceError> {
        let _writer = self.writer_guard()?;
        self.catalog.prune_checkpoints(&[id])?;
        Ok(())
    }

    /// Alias for [`WorldRepository::delete_checkpoint`].
    pub fn prune_checkpoint(&self, id: CheckpointId) -> Result<(), PersistenceError> {
        self.delete_checkpoint(id)
    }

    /// Soft-delete several checkpoints atomically; refuses if any is pinned,
    /// a branch head, or a fork checkpoint.
    pub fn delete_checkpoints(
        &self,
        ids: &[CheckpointId],
    ) -> Result<Vec<CheckpointId>, PersistenceError> {
        let _writer = self.writer_guard()?;
        self.catalog.prune_checkpoints(ids)
    }

    pub fn remove_tag(&self, id: CheckpointId, tag: &str) -> Result<bool, PersistenceError> {
        self.catalog.remove_tag(id, tag)
    }

    pub fn list_tags(&self, id: CheckpointId) -> Result<Vec<String>, PersistenceError> {
        if self.catalog.checkpoint_row(id)?.is_none() {
            return Err(PersistenceError::CheckpointNotFound { id });
        }
        self.catalog.tags_for(id)
    }

    pub fn set_pinned(&self, id: CheckpointId, pinned: bool) -> Result<(), PersistenceError> {
        self.catalog.set_pinned(id, pinned)
    }

    pub fn is_pinned(&self, id: CheckpointId) -> Result<bool, PersistenceError> {
        let row = self
            .catalog
            .checkpoint_row(id)?
            .ok_or(PersistenceError::CheckpointNotFound { id })?;
        Ok(row.pinned)
    }
}

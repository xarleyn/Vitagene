use vitagene_protocol::{BranchId, CheckpointId};

use super::lca;
use super::{
    BranchCompareReport, BranchIdentity, CheckpointDiff, CheckpointIdentity, DiffOptions, v1, v2,
};
use crate::catalog::CheckpointRow;
use crate::error::PersistenceError;
use crate::repository::{LoadedSnapshot, WorldRepository};

fn identity(row: &CheckpointRow, snapshot_schema_version: u16) -> CheckpointIdentity {
    CheckpointIdentity {
        checkpoint_id: row.id,
        world_id: row.world_id,
        branch_id: row.branch_id,
        parent_id: row.parent_id,
        tick: row.tick,
        state_hash: row.state_hash,
        snapshot_schema_version,
    }
}

impl WorldRepository {
    /// Compare two checkpoints read-only, with structured collection diffs and
    /// LCA/divergence metadata. Both checkpoints must belong to the same world.
    pub fn diff_checkpoints(
        &self,
        left_id: CheckpointId,
        right_id: CheckpointId,
        options: DiffOptions,
    ) -> Result<CheckpointDiff, PersistenceError> {
        let left_row = self
            .catalog()
            .checkpoint_row(left_id)?
            .ok_or(PersistenceError::CheckpointNotFound { id: left_id })?;
        let right_row = self
            .catalog()
            .checkpoint_row(right_id)?
            .ok_or(PersistenceError::CheckpointNotFound { id: right_id })?;
        if left_row.world_id != right_row.world_id {
            return Err(PersistenceError::WorldMismatch {
                expected: left_row.world_id,
                actual: right_row.world_id,
            });
        }

        let left_loaded = self.load_checkpoint_unified(left_id)?;
        let right_loaded = self.load_checkpoint_unified(right_id)?;
        let ancestor = lca::ancestor_info(self.catalog(), &left_row, &right_row)?;

        let collections = match (&left_loaded.snapshot, &right_loaded.snapshot) {
            (LoadedSnapshot::V1(left), LoadedSnapshot::V1(right)) => {
                v1::diff_v1(left, right, options)
            }
            (LoadedSnapshot::V2(left), LoadedSnapshot::V2(right)) => {
                v2::diff_v2(left, right, options)
            }
            (left, right) => {
                let left_version = match left {
                    LoadedSnapshot::V1(_) => 1,
                    LoadedSnapshot::V2(_) => 2,
                };
                let right_version = match right {
                    LoadedSnapshot::V1(_) => 1,
                    LoadedSnapshot::V2(_) => 2,
                };
                return Err(PersistenceError::InvalidRequest(format!(
                    "cannot diff snapshots with different schema versions: v{left_version} vs v{right_version}"
                )));
            }
        };
        let total_changes = collections.iter().map(|diff| diff.total_entries).sum();
        let snapshots_equal = collections.iter().all(|diff| !diff.changed);
        let left_identity = identity(&left_row, left_loaded.manifest.snapshot_schema_version);
        let right_identity = identity(&right_row, right_loaded.manifest.snapshot_schema_version);

        Ok(CheckpointDiff {
            state_hash_equal: left_identity.state_hash == right_identity.state_hash,
            snapshots_equal,
            left: left_identity,
            right: right_identity,
            ancestor,
            collections,
            total_changes,
        })
    }

    /// Compare the current heads of two branches read-only.
    pub fn compare_branches(
        &self,
        left_branch_id: BranchId,
        right_branch_id: BranchId,
        options: DiffOptions,
    ) -> Result<BranchCompareReport, PersistenceError> {
        let left_branch =
            self.catalog()
                .branch_row(left_branch_id)?
                .ok_or(PersistenceError::BranchNotFound {
                    branch_id: left_branch_id,
                })?;
        let right_branch = self.catalog().branch_row(right_branch_id)?.ok_or(
            PersistenceError::BranchNotFound {
                branch_id: right_branch_id,
            },
        )?;
        let left_head = left_branch.head_checkpoint.ok_or_else(|| {
            PersistenceError::InvalidRequest(format!(
                "branch {left_branch_id} has no head checkpoint"
            ))
        })?;
        let right_head = right_branch.head_checkpoint.ok_or_else(|| {
            PersistenceError::InvalidRequest(format!(
                "branch {right_branch_id} has no head checkpoint"
            ))
        })?;
        let diff = self.diff_checkpoints(left_head, right_head, options)?;
        let left_identity = BranchIdentity {
            branch_id: left_branch.id,
            name: left_branch.name,
            head_checkpoint_id: left_branch.head_checkpoint,
            fork_checkpoint_id: left_branch.fork_checkpoint,
            head_tick: Some(diff.left.tick),
            head_state_hash: Some(diff.left.state_hash),
        };
        let right_identity = BranchIdentity {
            branch_id: right_branch.id,
            name: right_branch.name,
            head_checkpoint_id: right_branch.head_checkpoint,
            fork_checkpoint_id: right_branch.fork_checkpoint,
            head_tick: Some(diff.right.tick),
            head_state_hash: Some(diff.right.state_hash),
        };
        Ok(BranchCompareReport {
            left_branch: left_identity,
            right_branch: right_identity,
            diff,
        })
    }
}

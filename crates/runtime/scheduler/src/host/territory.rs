//! An expansion forks an exact checkpoint at a committed tick boundary.
//! No simulation state changes until the new branch has a durable head.
use super::*;

fn save_error(error: PersistenceError) -> SimErrorV1 {
    let detail = format!("Не удалось сохранить мир при расширении — {error}");
    protocol_error(SimErrorCode::PersistenceFailure, false, detail)
}

fn prepare_error(error: crate::SimError) -> SimErrorV1 {
    let detail = match error {
        crate::SimError::Snapshot(message) => message,
        other => format!("Не удалось расширить мир — {other}"),
    };
    protocol_error(SimErrorCode::InvalidState, false, detail)
}

impl HostCore {
    pub(super) fn expand_territory(
        &mut self,
        side: u8,
        epoch: u64,
    ) -> Result<ForkResultV1, SimErrorV1> {
        if self.world_epoch != epoch || self.sim.config().territory_side != side {
            return Err(protocol_error(
                SimErrorCode::InvalidState,
                false,
                "Мир изменился. Откройте панель заново",
            ));
        }
        if !matches!(self.state, SimState::Paused | SimState::Running)
            || self.pending_step.is_some()
        {
            return Err(protocol_error(
                SimErrorCode::Busy,
                true,
                "Дождитесь завершения текущего действия",
            ));
        }
        let persistence = self.persistence.as_ref().ok_or_else(|| {
            protocol_error(
                SimErrorCode::CheckpointUnavailable,
                false,
                "Для расширения требуется доступное хранилище сохранений",
            )
        })?;
        if !persistence.pending_saves.is_empty() {
            return Err(protocol_error(
                SimErrorCode::Busy,
                true,
                "Дождитесь завершения сохранения",
            ));
        }
        let repo = &persistence.repo;
        let budget = self.limits.save_restore_work_budget;
        let limit = repo.cas().limits().max_raw_bytes;
        self.sim.check_snapshot_capture(limit, budget, "Nexus")?;
        let source = self
            .sim
            .to_snapshot_v2_complete(self.world_id)
            .map_err(prepare_error)?;
        let mut expanded = Simulation::from_snapshot_v2(&source).map_err(prepare_error)?;
        expanded
            .set_execution_runtime(self.sim.execution_runtime())
            .map_err(prepare_error)?;
        expanded.expand_ring(side).map_err(prepare_error)?;
        expanded.check_snapshot_capture(limit, budget, "Nexus")?;

        // Save both sides of the transition. A failure during the second CAS
        // leaves a recoverable original and never activates the new branch.
        let metrics = self.generation_metrics_v1();
        let head = match repo.branch_head(self.branch_id) {
            Ok(head) => head,
            Err(PersistenceError::BranchNotFound { .. }) => None,
            Err(error) => return Err(save_error(error)),
        };
        let mut original = CommitRequest::manual(self.branch_id, head, HOST_ENGINE_BUILD_ID)
            .with_generation_metrics(metrics.clone())
            .with_journal_cursor(self.journal_cursor_v1());
        if head.is_none() {
            original = original.with_branch_name(format!("branch-{}", self.branch_id.to_hex()));
        }
        let parent = repo
            .commit_snapshot_v2(&source, original)
            .map_err(save_error)?;
        drop(source);
        let side = expanded.config().territory_side;
        let existing: BTreeSet<BranchId> = repo
            .list_branches()
            .map_err(save_error)?
            .into_iter()
            .map(|branch| branch.id)
            .collect();
        let name = format!(
            "Nexus {side}×{side} · {} · {}",
            self.tick_u64(),
            existing.len()
        );
        let next = derive_fork_branch_id(self.world_id, self.branch_id, parent, &name, &existing);
        let request = CommitRequest::manual(next, None, HOST_ENGINE_BUILD_ID)
            .with_branch_name(name)
            .with_parent(Some(parent))
            .with_reasons(vec![CheckpointReason::BranchFork])
            .with_generation_metrics(metrics);
        let snapshot = expanded
            .to_snapshot_v2_complete(self.world_id)
            .map_err(prepare_error)?;
        let checkpoint_id = repo
            .commit_snapshot_v2(&snapshot, request)
            .map_err(save_error)?;
        drop(snapshot);
        self.sim = expanded;
        self.gas_monitor = crate::GasMonitor::new(&self.sim);
        self.branch_id = next;
        self.state = SimState::Paused;
        self.world_epoch = self.world_epoch.saturating_add(1);
        self.revision = self.revision.saturating_add(1);
        self.clear_session_state();
        self.sync_identity();
        self.push_state_event(SimState::Paused);
        Ok(ForkResultV1 {
            checkpoint_id,
            branch_id: next,
            world_epoch: self.world_epoch,
            tick: self.tick_u64(),
            revision: self.revision,
        })
    }
}

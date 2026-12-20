use super::*;
use vitagene_protocol::snapshot_v2::{
    MAX_PAGE_RAW_BYTES, V2_FIELD_CHANNEL_COUNT, V2_MAX_CELLS, check_instruction_history_count,
    largest_section_object,
};

#[cfg(test)]
#[path = "../../tests/unit/host_snapshot_size_tests.rs"]
mod snapshot_size_tests;

// The same ancestor can occur in multiple components. Each occurrence is
// stored separately, even when the histories are identical.
fn predecessor_count(lengths: impl Iterator<Item = usize>) -> u64 {
    lengths.fold(0u64, |sum, len| sum.saturating_add(len as u64))
}

// Mirrors OrganismStateV2::encode_payload before physical paging.
fn evolution_state_v2_bytes(sim: &Simulation, predecessors: u64) -> u64 {
    const VERSION: u64 = size_of::<u16>() as u64;
    const COUNT: u64 = size_of::<u32>() as u64;
    const ID: u64 = size_of::<u64>() as u64;
    const HEADER: u64 = VERSION + ID + 2 * COUNT; // allocator, components, edges
    const COMPONENT: u64 = 2 * ID + 2 * COUNT; // id, creation tick, two lists
    let graph = sim.components();
    HEADER
        .saturating_add(COMPONENT.saturating_mul(graph.component_count() as u64))
        .saturating_add(ID.saturating_mul(graph.cell_count() as u64))
        .saturating_add(ID.saturating_mul(predecessors))
        .saturating_add((2 * ID).saturating_mul(graph.edge_count() as u64))
}

fn check_cell_limit(field: &'static str, count: u64) -> Result<(), SimErrorV1> {
    if count > V2_MAX_CELLS as u64 {
        let error = vitagene_protocol::ProtocolError::LengthLimitExceeded {
            field,
            actual: count,
            limit: V2_MAX_CELLS as u64,
        };
        return Err(protocol_error(
            SimErrorCode::PersistenceFailure,
            false,
            error.to_string(),
        ));
    }
    Ok(())
}

fn check_raw_size(kind: &str, bytes: u64, max_raw_bytes: u64) -> Result<(), SimErrorV1> {
    let bytes = largest_section_object(bytes)
        .map_err(|e| protocol_error(SimErrorCode::PersistenceFailure, false, e.to_string()))?;
    if bytes > max_raw_bytes {
        return Err(protocol_error(
            SimErrorCode::NoSpace,
            false,
            format!("uncompressed {kind} v2 requires {bytes} bytes, CAS limit is {max_raw_bytes}"),
        ));
    }
    Ok(())
}

// FieldStateV2::encode_payload writes all scalar buffers, flow, both organic
// grids and per-channel sinks before paging.
fn field_tile_v2_bytes(area: u64, channels: u64) -> u64 {
    const COUNT: u64 = size_of::<u32>() as u64;
    const SCALAR: u64 = size_of::<i32>() as u64;
    const WIDE: u64 = size_of::<i64>() as u64;
    // Version, dimensions, channel count and four trailing vector lengths.
    const HEADER: u64 = size_of::<u16>() as u64 + 2 * COUNT + 1 + 4 * COUNT;
    // Index, two scalar buffer lengths and one chemistry sink.
    const PER_CHANNEL: u64 = 1 + 2 * COUNT + WIDE;
    const FLOW_AND_ORGANICS: u64 = 2 * SCALAR + 2 * WIDE;
    let per_cell = FLOW_AND_ORGANICS.saturating_add((2 * SCALAR).saturating_mul(channels));
    HEADER
        .saturating_add(PER_CHANNEL.saturating_mul(channels))
        .saturating_add(per_cell.saturating_mul(area))
}

fn genome_work(lengths: impl Iterator<Item = usize>) -> u64 {
    lengths.fold(0u64, |work, len| {
        work.saturating_add((len as u64).div_ceil(64))
    })
}

// Keep the deployed Restore/Fork costs. Save must be able to compute the
// exact same charge from borrowed world data before copying the snapshot.
struct SnapshotWork {
    cells: usize,
    vm_states: usize,
    bonds: usize,
    field_area: u64,
    channels: u64,
    genome_blocks: u64,
    predecessors: u64,
    counters: usize,
}

impl SnapshotWork {
    fn estimate(self) -> u64 {
        // Two work units per scalar in each channel's current and next buffers.
        let field_work = self
            .field_area
            .saturating_mul(self.channels)
            .saturating_mul(4);
        (self.cells as u64)
            .saturating_add(self.vm_states as u64)
            .saturating_add((self.bonds as u64).saturating_mul(2))
            .saturating_add(field_work)
            .saturating_add(self.genome_blocks)
            .saturating_add(self.predecessors)
            .saturating_add(self.counters as u64)
    }
}

fn snapshot_work_estimate(snapshot: &WorldSnapshotV2) -> u64 {
    // The v2 decoder validates both buffers of every channel against this area.
    SnapshotWork {
        cells: snapshot.cells.cells.len(),
        vm_states: snapshot.vm.states.len(),
        bonds: snapshot.bonds.bonds.len(),
        field_area: u64::from(snapshot.fields.width) * u64::from(snapshot.fields.height),
        channels: snapshot.fields.channels.len() as u64,
        genome_blocks: genome_work(
            snapshot
                .genomes
                .entries
                .iter()
                .map(|entry| entry.bytes.len()),
        ),
        predecessors: predecessor_count(
            snapshot
                .organisms
                .components
                .iter()
                .map(|c| c.predecessors.len()),
        ),
        counters: snapshot
            .scheduler
            .long_state
            .as_ref()
            .map_or(0, |state| state.cell_instructions.len()),
    }
    .estimate()
}

impl Simulation {
    fn current_snapshot_work_estimate(&self, max_raw_bytes: u64) -> Result<u64, SimErrorV1> {
        let counters = self.instruction_counts.len();
        check_instruction_history_count(counters)
            .map_err(|e| protocol_error(SimErrorCode::PersistenceFailure, false, e.to_string()))?;
        if counters > V2_MAX_CELLS {
            check_raw_size("SchedulerState", MAX_PAGE_RAW_BYTES, max_raw_bytes)?;
        }
        let predecessors =
            predecessor_count(self.components().components().map(|c| c.predecessors.len()));
        check_raw_size(
            "EvolutionState",
            evolution_state_v2_bytes(self, predecessors),
            max_raw_bytes,
        )?;
        let world = self.world();
        let field_area = u64::from(world.width_cells()) * u64::from(world.height_cells());
        check_cell_limit("field_cells", field_area)?;
        // The first signal species already has a base field channel.
        let channels = (V2_FIELD_CHANNEL_COUNT - 1 + world.signal_channel_count()) as u64;
        check_raw_size(
            "FieldTile",
            field_tile_v2_bytes(field_area, channels),
            max_raw_bytes,
        )?;
        Ok(SnapshotWork {
            cells: self.cells().len(),
            vm_states: self.vm_states.len(),
            bonds: self.bonds().len(),
            field_area,
            channels,
            genome_blocks: genome_work(self.genomes().iter_bytes().map(|(_, bytes)| bytes.len())),
            predecessors,
            counters,
        }
        .estimate())
    }

    pub(super) fn check_snapshot_capture(
        &self,
        max_raw_bytes: u64,
        budget: u64,
        operation: &str,
    ) -> Result<(), SimErrorV1> {
        let work = self.current_snapshot_work_estimate(max_raw_bytes)?;
        if work > budget {
            return Err(protocol_error(
                SimErrorCode::QuotaExceeded,
                true,
                format!(
                    "snapshot work budget exceeded for {operation}: estimated {work} > {budget}"
                ),
            ));
        }
        Ok(())
    }
}

impl HostCore {
    pub(super) fn generation_metrics_v1(&self) -> GenerationMetricsV1 {
        let mut depths: Vec<u32> = self
            .sim
            .cells()
            .iter()
            .map(|cell| cell.birth_depth)
            .collect();
        depths.sort_unstable();
        let population = depths.len() as u64;
        let median_birth_depth_q16_16 = if depths.is_empty() {
            None
        } else if depths.len() % 2 == 1 {
            Some(i64::from(depths[depths.len() / 2]) * 65_536)
        } else {
            let left = i64::from(depths[depths.len() / 2 - 1]);
            let right = i64::from(depths[depths.len() / 2]);
            Some((left + right) * 32_768)
        };
        let p95_birth_depth = if depths.is_empty() {
            0
        } else {
            let rank = (depths.len() * 95).div_ceil(100).max(1);
            depths[rank.saturating_sub(1).min(depths.len() - 1)]
        };
        let max_birth_depth = depths.last().copied().unwrap_or(0);
        GenerationMetricsV1 {
            population,
            median_birth_depth_q16_16,
            p95_birth_depth,
            max_birth_depth,
            median_depth_high_water_q16_16: median_birth_depth_q16_16,
            max_depth_high_water: max_birth_depth,
        }
    }

    pub(super) fn journal_cursor_v1(&self) -> JournalCursorV1 {
        let metadata = self.sim.replay_log().metadata();
        JournalCursorV1 {
            segment_index: metadata.sealed_segment_count,
            record_offset: metadata.active_record_count,
            sequence: metadata.last_seq.unwrap_or(0),
        }
    }

    pub(super) fn handle_save_command(
        &mut self,
        request: SimRequestV1,
        reply_tx: SyncSender<SimReplyV1>,
        cmd: SaveCommandV1,
    ) {
        if let Err(error) = cmd.validate() {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::InvalidPayload,
                false,
                format!("invalid Save payload: {error}"),
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        match self.state {
            SimState::Restoring => {
                let reply = self.error_reply(
                    &request,
                    SimStatus::Rejected,
                    SimErrorCode::Busy,
                    true,
                    "cannot save while restoring",
                );
                self.respond_now(&request, reply_tx, reply);
                return;
            }
            SimState::Error => {
                let reply = self.error_reply(
                    &request,
                    SimStatus::Rejected,
                    SimErrorCode::InvalidState,
                    false,
                    "cannot save in error state",
                );
                self.respond_now(&request, reply_tx, reply);
                return;
            }
            _ => {}
        }
        let Some(persistence) = self.persistence.as_ref() else {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::InvalidState,
                false,
                "Save/checkpoint persistence is not implemented by the stage-3 scheduler host",
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        };
        if let Err(error) = self.check_cancelled() {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                error.code,
                error.retryable,
                error.detail,
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        if persistence.pending_saves.len() >= self.limits.max_pending_jobs {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::QuotaExceeded,
                true,
                format!(
                    "pending checkpoint job limit exceeded: max {}",
                    self.limits.max_pending_jobs
                ),
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        if let Err(error) = self.sim.check_snapshot_capture(
            persistence.repo.cas().limits().max_raw_bytes,
            self.limits.save_restore_work_budget,
            "Save",
        ) {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                error.code,
                error.retryable,
                error.detail,
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        let capture_tick = self.tick_u64();
        let job_id = {
            let persistence = self.persistence.as_mut().expect("checked above");
            let job_id = persistence.next_job_id;
            persistence.next_job_id = persistence.next_job_id.saturating_add(1);
            job_id
        };
        self.push_event(SimEventPayloadV1::CheckpointStarted(
            CheckpointStartedEventV1 {
                job_id: JobId(job_id),
                capture_tick,
            },
        ));
        let snapshot = match self.sim.to_snapshot_v2_complete(self.world_id) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                let error = protocol_error(
                    SimErrorCode::PersistenceFailure,
                    false,
                    format!("snapshot capture failed: {error}"),
                );
                let status = JobStatusV1 {
                    job_id: JobId(job_id),
                    state: JobStateV1::Failed,
                    capture_tick: Some(capture_tick),
                    checkpoint_id: None,
                    error: Some(error.clone()),
                };
                if let Some(persistence) = self.persistence.as_mut() {
                    persistence.record_job(status);
                }
                self.push_checkpoint_failed(JobId(job_id), &error);
                let mut reply = self.base_reply(&request, SimStatus::Failed);
                reply.accepted_at_tick = Some(capture_tick);
                reply.applied_at_tick = Some(capture_tick);
                reply.body = SimReplyBodyV1::Error(error);
                self.respond_now(&request, reply_tx, reply);
                return;
            }
        };
        if let Err(error) = self.check_cancelled() {
            let status = JobStatusV1 {
                job_id: JobId(job_id),
                state: JobStateV1::Failed,
                capture_tick: Some(capture_tick),
                checkpoint_id: None,
                error: Some(error.clone()),
            };
            if let Some(persistence) = self.persistence.as_mut() {
                persistence.record_job(status);
            }
            self.push_checkpoint_failed(JobId(job_id), &error);
            let mut reply = self.base_reply(&request, SimStatus::Cancelled);
            reply.accepted_at_tick = Some(capture_tick);
            reply.applied_at_tick = Some(capture_tick);
            reply.body = SimReplyBodyV1::Error(error);
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        let metrics = self.generation_metrics_v1();
        let journal_cursor = self.journal_cursor_v1();
        let queued = JobStatusV1 {
            job_id: JobId(job_id),
            state: JobStateV1::Queued,
            capture_tick: Some(capture_tick),
            checkpoint_id: None,
            error: None,
        };
        {
            let persistence = self.persistence.as_mut().expect("checked above");
            persistence.record_job(queued.clone());
            persistence.pending_saves.push_back(PendingSave {
                job_id,
                snapshot,
                branch_id: self.branch_id,
                reason: cmd.reason,
                pinned: cmd.pin,
                label: cmd.label,
                capture_tick,
                metrics,
                journal_cursor,
                cancel: self.active_cancel.clone(),
            });
        }
        let mut reply =
            self.result_reply(&request, SimStatus::Accepted, SimReplyResultV1::Job(queued));
        reply.accepted_at_tick = Some(capture_tick);
        reply.applied_at_tick = None;
        reply.effective_from_tick = Some(capture_tick);
        self.respond_now(&request, reply_tx, reply);
    }

    /// Commits queued Save jobs at a committed tick boundary. Called by the
    /// host worker between request handling/ticks; a failed commit records a
    /// Failed job and leaves the previous world and repository head intact.
    pub(super) fn pump_pending_saves(&mut self) {
        while let Some(save) = self
            .persistence
            .as_mut()
            .and_then(|persistence| persistence.pending_saves.pop_front())
        {
            if save.cancel.is_cancelled() {
                let error = protocol_error(
                    SimErrorCode::Busy,
                    true,
                    "save cancelled before commit; repository unchanged",
                );
                let status = JobStatusV1 {
                    job_id: JobId(save.job_id),
                    state: JobStateV1::Failed,
                    capture_tick: Some(save.capture_tick),
                    checkpoint_id: None,
                    error: Some(error.clone()),
                };
                if let Some(persistence) = self.persistence.as_mut() {
                    persistence.record_job(status);
                }
                self.push_checkpoint_failed(JobId(save.job_id), &error);
                continue;
            }
            if let Some(persistence) = self.persistence.as_mut()
                && let Some(job) = persistence.jobs.get_mut(&save.job_id)
            {
                job.state = JobStateV1::Writing;
            }
            let result: Result<CheckpointId, PersistenceError> = (|| {
                let persistence = self
                    .persistence
                    .as_mut()
                    .expect("pending save requires repo");
                let (expected_head, branch_name) =
                    match persistence.repo.branch_head(save.branch_id) {
                        Ok(head) => (head, None),
                        Err(PersistenceError::BranchNotFound { .. }) => {
                            (None, Some(format!("branch-{}", save.branch_id.to_hex())))
                        }
                        Err(error) => return Err(error),
                    };
                let mut request =
                    CommitRequest::manual(save.branch_id, expected_head, HOST_ENGINE_BUILD_ID)
                        .with_reasons(vec![save.reason])
                        .with_pinned(save.pinned)
                        .with_generation_metrics(save.metrics.clone())
                        .with_journal_cursor(save.journal_cursor);
                if let Some(name) = branch_name {
                    request = request.with_branch_name(name);
                }
                persistence.repo.commit_snapshot_v2(&save.snapshot, request)
            })();
            match result {
                Ok(checkpoint_id) => {
                    let status = JobStatusV1 {
                        job_id: JobId(save.job_id),
                        state: JobStateV1::Committed,
                        capture_tick: Some(save.capture_tick),
                        checkpoint_id: Some(checkpoint_id),
                        error: None,
                    };
                    if let Some(persistence) = self.persistence.as_mut() {
                        persistence.record_job(status);
                        persistence.record_label(checkpoint_id, save.label);
                    }
                    self.push_event(SimEventPayloadV1::CheckpointCompleted(
                        CheckpointCompletedEventV1 {
                            job_id: JobId(save.job_id),
                            checkpoint_id,
                            captured_tick: save.capture_tick,
                        },
                    ));
                }
                Err(error) => {
                    let sim_error =
                        persistence_error_to_sim(&error, SimErrorCode::CheckpointUnavailable);
                    let status = JobStatusV1 {
                        job_id: JobId(save.job_id),
                        state: JobStateV1::Failed,
                        capture_tick: Some(save.capture_tick),
                        checkpoint_id: None,
                        error: Some(sim_error.clone()),
                    };
                    if let Some(persistence) = self.persistence.as_mut() {
                        persistence.record_job(status);
                    }
                    self.push_checkpoint_failed(JobId(save.job_id), &sim_error);
                }
            }
        }
    }

    pub(super) fn handle_restore_command(
        &mut self,
        request: SimRequestV1,
        reply_tx: SyncSender<SimReplyV1>,
        cmd: RestoreCommandV1,
    ) {
        match self.state {
            SimState::Running | SimState::Stepping => {
                let reply = self.error_reply(
                    &request,
                    SimStatus::Rejected,
                    SimErrorCode::InvalidState,
                    false,
                    "restore/fork requires the paused state",
                );
                self.respond_now(&request, reply_tx, reply);
                return;
            }
            SimState::Restoring => {
                let reply = self.error_reply(
                    &request,
                    SimStatus::Rejected,
                    SimErrorCode::Busy,
                    true,
                    "cannot restore/fork while restoring",
                );
                self.respond_now(&request, reply_tx, reply);
                return;
            }
            _ => {}
        }
        if self.persistence.is_none() {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::CheckpointUnavailable,
                false,
                "checkpoint persistence is not implemented by the stage-3 scheduler host",
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        if let Err(error) = self.check_cancelled() {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                error.code,
                error.retryable,
                error.detail,
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        let old_state = self.state;
        let old_tick = self.tick_u64();
        self.state = SimState::Restoring;
        let host_limits = self.limits.clone();
        let cancel = self.active_cancel.clone();
        let loaded: Result<Simulation, SimErrorV1> = (|| {
            if cancel.is_cancelled() {
                return Err(limits::cancelled_error());
            }
            let persistence = self.persistence.as_ref().expect("checked above");
            let manifest = persistence
                .repo
                .load_manifest(cmd.checkpoint_id)
                .map_err(|error| {
                    persistence_error_to_sim(&error, SimErrorCode::CheckpointUnavailable)
                })?;
            if manifest.world_id != self.world_id {
                return Err(protocol_error(
                    SimErrorCode::CheckpointUnavailable,
                    false,
                    "checkpoint belongs to a different world",
                ));
            }
            if manifest.branch_id != self.branch_id {
                let branch = persistence
                    .repo
                    .list_branches()
                    .map_err(|error| {
                        persistence_error_to_sim(&error, SimErrorCode::CheckpointUnavailable)
                    })?
                    .into_iter()
                    .find(|branch| branch.id == self.branch_id);
                let is_branch_root = branch.is_some_and(|branch| {
                    branch.head_checkpoint == Some(cmd.checkpoint_id)
                        || branch.fork_checkpoint == Some(cmd.checkpoint_id)
                });
                if !is_branch_root {
                    return Err(protocol_error(
                        SimErrorCode::CheckpointUnavailable,
                        false,
                        "restore requires a checkpoint of the active branch; use Fork",
                    ));
                }
            }
            if manifest.snapshot_schema_version != vitagene_protocol::V2_SCHEMA_VERSION {
                return Err(protocol_error(
                    SimErrorCode::PersistenceFailure,
                    false,
                    format!(
                        "live restore requires a v2 snapshot (checkpoint schema v{})",
                        manifest.snapshot_schema_version
                    ),
                ));
            }
            let snapshot = persistence
                .repo
                .load_checkpoint_v2(cmd.checkpoint_id)
                .map_err(|error| {
                    persistence_error_to_sim(&error, SimErrorCode::CheckpointUnavailable)
                })?;
            if cancel.is_cancelled() {
                return Err(limits::cancelled_error());
            }
            let work = snapshot_work_estimate(&snapshot);
            if work > host_limits.save_restore_work_budget {
                return Err(protocol_error(
                    SimErrorCode::QuotaExceeded,
                    true,
                    format!(
                        "snapshot work budget exceeded for Restore: estimated {work} > {}",
                        host_limits.save_restore_work_budget
                    ),
                ));
            }
            let restored = Simulation::from_snapshot_v2(&snapshot).map_err(|error| {
                protocol_error(
                    SimErrorCode::PersistenceFailure,
                    false,
                    format!("restore failed: {error}"),
                )
            })?;
            if cancel.is_cancelled() {
                return Err(limits::cancelled_error());
            }
            Ok(restored)
        })();
        match loaded {
            Ok(restored) => {
                self.sim = restored;
                self.gas_monitor = crate::GasMonitor::new(&self.sim);
                self.state = SimState::Paused;
                self.world_epoch = self.world_epoch.saturating_add(1);
                self.revision = self.revision.saturating_add(1);
                self.clear_session_state();
                self.sync_identity();
                self.push_state_event(SimState::Paused);
                let tick = self.tick_u64();
                let mut reply = self.result_reply(
                    &request,
                    SimStatus::Completed,
                    SimReplyResultV1::Restore(RestoreResultV1 {
                        checkpoint_id: cmd.checkpoint_id,
                        branch_id: self.branch_id,
                        world_epoch: self.world_epoch,
                        tick,
                        revision: self.revision,
                    }),
                );
                reply.accepted_at_tick = Some(old_tick);
                reply.applied_at_tick = Some(tick);
                reply.effective_from_tick = Some(tick);
                self.respond_now(&request, reply_tx, reply);
            }
            Err(error) => {
                self.state = old_state;
                let ticket = self.tick_u64();
                let mut reply = self.base_reply(&request, SimStatus::Failed);
                reply.accepted_at_tick = Some(old_tick);
                reply.applied_at_tick = Some(ticket);
                reply.body = SimReplyBodyV1::Error(error);
                self.respond_now(&request, reply_tx, reply);
            }
        }
    }

    pub(super) fn handle_fork_command(
        &mut self,
        request: SimRequestV1,
        reply_tx: SyncSender<SimReplyV1>,
        cmd: ForkCommandV1,
    ) {
        if let Err(error) = cmd.validate() {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::InvalidPayload,
                false,
                format!("invalid Fork payload: {error}"),
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        if cmd.branch_name.len() > 128 {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::InvalidPayload,
                false,
                "branch_name exceeds the persistence catalog limit of 128 bytes",
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        match self.state {
            SimState::Running | SimState::Stepping => {
                let reply = self.error_reply(
                    &request,
                    SimStatus::Rejected,
                    SimErrorCode::InvalidState,
                    false,
                    "restore/fork requires the paused state",
                );
                self.respond_now(&request, reply_tx, reply);
                return;
            }
            SimState::Restoring => {
                let reply = self.error_reply(
                    &request,
                    SimStatus::Rejected,
                    SimErrorCode::Busy,
                    true,
                    "cannot restore/fork while restoring",
                );
                self.respond_now(&request, reply_tx, reply);
                return;
            }
            _ => {}
        }
        if self.persistence.is_none() {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::CheckpointUnavailable,
                false,
                "checkpoint persistence is not implemented by the stage-3 scheduler host",
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        if let Err(error) = self.check_cancelled() {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                error.code,
                error.retryable,
                error.detail,
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        let old_state = self.state;
        let old_tick = self.tick_u64();
        self.state = SimState::Restoring;
        let host_limits = self.limits.clone();
        let cancel = self.active_cancel.clone();
        let loaded: Result<(Simulation, BranchId), SimErrorV1> = (|| {
            if cancel.is_cancelled() {
                return Err(limits::cancelled_error());
            }
            let persistence = self.persistence.as_ref().expect("checked above");
            let manifest = persistence
                .repo
                .load_manifest(cmd.checkpoint_id)
                .map_err(|error| {
                    persistence_error_to_sim(&error, SimErrorCode::CheckpointUnavailable)
                })?;
            if manifest.world_id != self.world_id {
                return Err(protocol_error(
                    SimErrorCode::CheckpointUnavailable,
                    false,
                    "checkpoint belongs to a different world",
                ));
            }
            if manifest.snapshot_schema_version != vitagene_protocol::V2_SCHEMA_VERSION {
                return Err(protocol_error(
                    SimErrorCode::PersistenceFailure,
                    false,
                    format!(
                        "fork requires a v2 snapshot (checkpoint schema v{})",
                        manifest.snapshot_schema_version
                    ),
                ));
            }
            let snapshot = persistence
                .repo
                .load_checkpoint_v2(cmd.checkpoint_id)
                .map_err(|error| {
                    persistence_error_to_sim(&error, SimErrorCode::CheckpointUnavailable)
                })?;
            if cancel.is_cancelled() {
                return Err(limits::cancelled_error());
            }
            let work = snapshot_work_estimate(&snapshot);
            if work > host_limits.save_restore_work_budget {
                return Err(protocol_error(
                    SimErrorCode::QuotaExceeded,
                    true,
                    format!(
                        "snapshot work budget exceeded for Fork: estimated {work} > {}",
                        host_limits.save_restore_work_budget
                    ),
                ));
            }
            let restored = Simulation::from_snapshot_v2(&snapshot).map_err(|error| {
                protocol_error(
                    SimErrorCode::PersistenceFailure,
                    false,
                    format!("fork restore failed: {error}"),
                )
            })?;
            if cancel.is_cancelled() {
                return Err(limits::cancelled_error());
            }
            let existing: BTreeSet<BranchId> = persistence
                .repo
                .list_branches()
                .map_err(|error| {
                    persistence_error_to_sim(&error, SimErrorCode::CheckpointUnavailable)
                })?
                .into_iter()
                .map(|branch| branch.id)
                .collect();
            let new_branch_id = derive_fork_branch_id(
                self.world_id,
                self.branch_id,
                cmd.checkpoint_id,
                &cmd.branch_name,
                &existing,
            );
            if cancel.is_cancelled() {
                return Err(limits::cancelled_error());
            }
            persistence
                .repo
                .create_branch(new_branch_id, &cmd.branch_name, Some(cmd.checkpoint_id))
                .map_err(|error| {
                    persistence_error_to_sim(&error, SimErrorCode::CheckpointUnavailable)
                })?;
            Ok((restored, new_branch_id))
        })();
        match loaded {
            Ok((restored, new_branch_id)) => {
                self.sim = restored;
                self.gas_monitor = crate::GasMonitor::new(&self.sim);
                self.branch_id = new_branch_id;
                self.state = SimState::Paused;
                self.world_epoch = self.world_epoch.saturating_add(1);
                self.revision = self.revision.saturating_add(1);
                self.clear_session_state();
                self.sync_identity();
                self.push_state_event(SimState::Paused);
                let tick = self.tick_u64();
                let mut reply = self.result_reply(
                    &request,
                    SimStatus::Completed,
                    SimReplyResultV1::Fork(ForkResultV1 {
                        checkpoint_id: cmd.checkpoint_id,
                        branch_id: self.branch_id,
                        world_epoch: self.world_epoch,
                        tick,
                        revision: self.revision,
                    }),
                );
                reply.accepted_at_tick = Some(old_tick);
                reply.applied_at_tick = Some(tick);
                reply.effective_from_tick = Some(tick);
                self.respond_now(&request, reply_tx, reply);
            }
            Err(error) => {
                self.state = old_state;
                let ticket = self.tick_u64();
                let mut reply = self.base_reply(&request, SimStatus::Failed);
                reply.accepted_at_tick = Some(old_tick);
                reply.applied_at_tick = Some(ticket);
                reply.body = SimReplyBodyV1::Error(error);
                self.respond_now(&request, reply_tx, reply);
            }
        }
    }

    pub(super) fn encode_checkpoint_cursor(
        &self,
        branch_id: BranchId,
        tick: u64,
        checkpoint_id: CheckpointId,
    ) -> Vec<u8> {
        let mut out = Vec::with_capacity(CHECKPOINT_CURSOR_LEN);
        out.extend_from_slice(CHECKPOINT_CURSOR_MAGIC);
        out.extend_from_slice(branch_id.as_bytes());
        out.extend_from_slice(&self.world_epoch.to_le_bytes());
        out.extend_from_slice(&tick.to_le_bytes());
        out.extend_from_slice(checkpoint_id.as_digest().as_bytes());
        out
    }

    pub(super) fn parse_checkpoint_cursor(
        &self,
        cursor: &[u8],
        branch_id: BranchId,
    ) -> Result<(u64, CheckpointId), SimErrorV1> {
        if cursor.len() != CHECKPOINT_CURSOR_LEN || &cursor[0..4] != CHECKPOINT_CURSOR_MAGIC {
            return Err(invalid_payload("invalid GetCheckpoints cursor"));
        }
        if &cursor[4..20] != branch_id.as_bytes().as_slice() {
            return Err(protocol_error(
                SimErrorCode::StaleSnapshot,
                true,
                "GetCheckpoints cursor does not match the branch",
            ));
        }
        let epoch = read_u64_le(cursor, 20)?;
        if epoch != self.world_epoch {
            return Err(protocol_error(
                SimErrorCode::StaleSnapshot,
                true,
                "GetCheckpoints cursor does not match the world epoch",
            ));
        }
        let tick = read_u64_le(cursor, 28)?;
        let id_bytes: [u8; 32] = cursor[36..68]
            .try_into()
            .map_err(|_| invalid_payload("invalid GetCheckpoints cursor id"))?;
        Ok((tick, CheckpointId::from_bytes(id_bytes)))
    }

    pub(super) fn query_checkpoints(
        &self,
        query: &vitagene_protocol::sim::GetCheckpointsQueryV1,
    ) -> Result<SimReplyResultV1, SimErrorV1> {
        query
            .page
            .validate()
            .map_err(|error| invalid_payload(format!("invalid page: {error}")))?;
        let Some(persistence) = self.persistence.as_ref() else {
            return Err(not_found(
                "checkpoint catalog is not implemented by the stage-3 scheduler host",
            ));
        };
        let filter = CheckpointFilter {
            branch_id: Some(query.branch_id),
            ..CheckpointFilter::default()
        };
        let rows = persistence
            .repo
            .list_checkpoints(&filter)
            .map_err(|error| persistence_error_to_sim(&error, SimErrorCode::NotFound))?;
        let mut summaries = Vec::with_capacity(rows.len());
        for row in rows {
            self.charge_query_work(1)?;
            let manifest = persistence
                .repo
                .load_manifest(row.id)
                .map_err(|error| persistence_error_to_sim(&error, SimErrorCode::NotFound))?;
            let label = persistence.labels.get(&row.id).cloned();
            let summary = CheckpointSummaryV1::from_manifest(&manifest, label, row.pinned)
                .map_err(|error| {
                    protocol_error(
                        SimErrorCode::PersistenceFailure,
                        false,
                        format!("invalid checkpoint summary: {error}"),
                    )
                })?;
            summaries.push(summary);
        }
        summaries.sort_by_key(|summary| (summary.tick, summary.checkpoint_id));
        let after = match &query.page.cursor {
            Some(cursor) => Some(self.parse_checkpoint_cursor(cursor, query.branch_id)?),
            None => None,
        };
        if let Some((after_tick, after_id)) = after {
            summaries
                .retain(|summary| (summary.tick, summary.checkpoint_id) > (after_tick, after_id));
        }
        let limit = query.page.limit as usize;
        let has_more = summaries.len() > limit;
        if has_more {
            summaries.truncate(limit);
        }
        let next_cursor = if has_more {
            summaries.last().map(|last| {
                self.encode_checkpoint_cursor(query.branch_id, last.tick, last.checkpoint_id)
            })
        } else {
            None
        };
        let list = CheckpointListV1 {
            branch_id: query.branch_id,
            checkpoints: summaries,
            next_cursor,
        };
        list.validate()
            .map_err(|error| invalid_payload(format!("invalid CheckpointListV1: {error}")))?;
        Ok(SimReplyResultV1::Checkpoints(list))
    }

    pub(super) fn query_checkpoint(
        &self,
        checkpoint_id: CheckpointId,
    ) -> Result<SimReplyResultV1, SimErrorV1> {
        let Some(persistence) = self.persistence.as_ref() else {
            return Err(protocol_error(
                SimErrorCode::CheckpointUnavailable,
                false,
                "checkpoint persistence is not implemented by the stage-3 scheduler host",
            ));
        };
        let row = persistence
            .repo
            .catalog()
            .checkpoint_row(checkpoint_id)
            .map_err(|error| persistence_error_to_sim(&error, SimErrorCode::NotFound))?
            .ok_or_else(|| not_found(format!("checkpoint {checkpoint_id} not found")))?;
        if row.status != CheckpointStatus::Committed {
            return Err(protocol_error(
                SimErrorCode::CheckpointUnavailable,
                false,
                format!("checkpoint {checkpoint_id} is pruned"),
            ));
        }
        let manifest = persistence
            .repo
            .load_manifest(checkpoint_id)
            .map_err(|error| persistence_error_to_sim(&error, SimErrorCode::NotFound))?;
        let label = persistence.labels.get(&checkpoint_id).cloned();
        let summary =
            CheckpointSummaryV1::from_manifest(&manifest, label, row.pinned).map_err(|error| {
                protocol_error(
                    SimErrorCode::PersistenceFailure,
                    false,
                    format!("invalid checkpoint summary: {error}"),
                )
            })?;
        Ok(SimReplyResultV1::Checkpoint(Box::new(summary)))
    }

    pub(super) fn query_job(&self, job_id: JobId) -> Result<SimReplyResultV1, SimErrorV1> {
        let Some(persistence) = self.persistence.as_ref() else {
            return Err(not_found(
                "checkpoint jobs are not implemented by the stage-3 scheduler host",
            ));
        };
        let status = persistence
            .jobs
            .get(&job_id.as_u64())
            .cloned()
            .ok_or_else(|| not_found(format!("job {} not found", job_id.as_u64())))?;
        Ok(SimReplyResultV1::Job(status))
    }

    pub(super) fn control_state(&self) -> ControlStateV1 {
        ControlStateV1 {
            state: self.state,
            tick: self.tick_u64(),
            speed_numerator: self.speed_numerator,
            speed_denominator: self.speed_denominator,
        }
    }

    pub(super) fn build_step_reply(
        &self,
        pending: &PendingStep,
        stop_reason: StepStopReasonV1,
        status: SimStatus,
    ) -> SimReplyV1 {
        let tick = self.tick_u64();
        let mut reply = self.result_reply(
            &pending.request,
            status,
            SimReplyResultV1::Step(StepResultV1 {
                requested_count: pending.requested,
                completed_count: pending.completed,
                stop_reason,
                tick,
                state: self.state,
            }),
        );
        reply.accepted_at_tick = Some(pending.accepted_tick);
        reply.applied_at_tick = Some(tick);
        reply.effective_from_tick = Some(tick);
        reply
    }

    pub(super) fn check_snapshot(&self, snapshot: &SnapshotRefV1) -> Result<(), SimErrorV1> {
        snapshot
            .validate()
            .map_err(|error| invalid_payload(format!("invalid SnapshotRefV1: {error}")))?;
        let tick = self.tick_u64();
        if snapshot.world_epoch != self.world_epoch
            || snapshot.branch_id != self.branch_id
            || snapshot.tick != tick
            || snapshot.revision != self.revision
            || snapshot.snapshot_token.is_some()
        {
            return Err(protocol_error(
                SimErrorCode::StaleSnapshot,
                true,
                format!(
                    "snapshot does not match committed state (tick {tick}, revision {})",
                    self.revision
                ),
            ));
        }
        Ok(())
    }
}

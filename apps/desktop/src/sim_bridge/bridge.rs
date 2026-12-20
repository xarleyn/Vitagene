#[allow(unused_imports)]
use super::*;

fn resolve_repository_dir(config: &BridgeConfig) -> Result<PathBuf, SimErrorV1> {
    match &config.repository_path {
        Some(path) => Ok(path.clone()),
        None => default_repository_dir().map_err(|error| SimErrorV1 {
            code: SimErrorCode::PersistenceFailure,
            retryable: false,
            detail: format!("cannot resolve Vitagene data dir: {error}"),
        }),
    }
}

impl SimBridge {
    /// Spawns the bridge over the real `vitagene-scheduler` host (default
    /// Genesis G0 phototroph world, seed 42, 8 founders). Desktop startup uses
    /// [`Self::spawn_living_scenario`]; this remains for explicit tools/tests.
    #[allow(dead_code)]
    pub fn spawn_scheduler() -> Result<Self, SimErrorV1> {
        Self::spawn_scheduler_with_config(BridgeConfig::default())
    }

    /// Spawns the real scheduler bridge with an explicit bridge configuration.
    /// The host is backed by a `WorldRepository` at `config.repository_path`
    /// (or [`default_repository_dir`] when `None`); a catalog open failure
    /// falls back to the real host with an honest `CheckpointUnavailable`
    /// status instead of panicking.
    pub fn spawn_scheduler_with_config(config: BridgeConfig) -> Result<Self, SimErrorV1> {
        let repository_dir = resolve_repository_dir(&config)?;
        let backend = SchedulerBackend::connect_with_repository_dir(&repository_dir)?;
        Ok(Self::spawn(Box::new(backend), config))
    }

    /// Spawns the desktop startup bridge on the real scheduler host with the
    /// embedded Open Lagoon scenario and
    /// the default on-disk checkpoint repository.
    pub fn spawn_living_scenario() -> Result<Self, SimErrorV1> {
        Self::spawn_living_scenario_with_config(BridgeConfig::default())
    }

    /// Configuration-parameterized variant of [`Self::spawn_living_scenario`]
    /// (tests/custom repository paths).
    pub fn spawn_living_scenario_with_config(config: BridgeConfig) -> Result<Self, SimErrorV1> {
        let repository_dir = resolve_repository_dir(&config)?;
        let backend = SchedulerBackend::connect_living_with_repository_dir(&repository_dir)?;
        Ok(Self::spawn(Box::new(backend), config))
    }

    /// Spawns the protocol bridge with the deterministic synthetic demo backend
    /// (explicit fallback/tests only; labelled `"SYNTHETIC DEMO"`).
    pub fn spawn_demo(cell_count: usize) -> Self {
        Self::spawn_demo_with_config(cell_count, BridgeConfig::default())
    }

    /// Spawns the demo bridge with an explicit configuration (tests/tuning).
    pub fn spawn_demo_with_config(cell_count: usize, config: BridgeConfig) -> Self {
        Self::spawn(Box::new(DemoFrameBackend::new(cell_count)), config)
    }

    /// Spawns a bridge worker thread owning `source`.
    ///
    /// This is the seam for a future `SchedulerBackend`: pass a `FrameSource`
    /// adapter that forwards protocol commands to the scheduler and emits the
    /// scheduler's `SimFrameV1` frames.
    pub fn spawn(source: Box<dyn FrameSource>, config: BridgeConfig) -> Self {
        let source_label = source.label();
        let checkpoint_support = source.checkpoint_support();
        let frame_rate_hz = if config.frame_rate_hz == 0 {
            DEFAULT_FRAME_RATE_HZ
        } else {
            config.frame_rate_hz.clamp(1, SIM_MAX_FRAME_RATE_HZ)
        };
        let command_queue_capacity = config.command_queue_capacity.max(1);
        let config = BridgeConfig {
            frame_rate_hz,
            command_queue_capacity,
            repository_path: config.repository_path,
        };
        let shared = Arc::new(Mutex::new(BridgeShared::new(
            source_label,
            checkpoint_support,
        )));
        let (command_tx, command_rx) = mpsc::sync_channel(command_queue_capacity);
        let worker_shared = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name("vitagene-simbridge".to_owned())
            .spawn(move || worker_loop(source, command_rx, worker_shared, config))
            .expect("failed to spawn sim bridge worker");
        Self {
            command_tx: Some(command_tx),
            shared,
            worker: Some(worker),
            source_label,
            next_query_id: AtomicU64::new(1),
            next_v2_id: AtomicU64::new(1),
        }
    }

    /// Honest backend label (`"VITAGENE SCHEDULER · HEADLESS CORE"` for the
    /// real source, `"SYNTHETIC DEMO"` for the explicit demo fallback).
    pub fn source_label(&self) -> &'static str {
        self.source_label
    }

    /// Submits a read-only protocol query to the bridge worker. Returns the
    /// UI-side correlation `request_id`; poll [`SimBridge::take_query_results`]
    /// for the correlated reply. Never blocks on the scheduler.
    pub fn query(&self, query: SimQueryV1) -> Result<u128, SimErrorV1> {
        let request_id = u128::from(self.next_query_id.fetch_add(1, Ordering::Relaxed));
        self.command(BridgeCommand::Query { request_id, query })?;
        Ok(request_id)
    }

    /// Convenience wrapper for a `GetCell` query bound to `snapshot`.
    pub fn get_cell(&self, snapshot: SnapshotRefV1, cell_id: u64) -> Result<u128, SimErrorV1> {
        self.query(SimQueryV1::GetCell(GetCellQueryV1 { snapshot, cell_id }))
    }

    /// Convenience wrapper for a `GetGenome` query (read-only Genome Viewer).
    pub fn get_genome(&self, genome: GenomeRefV1) -> Result<u128, SimErrorV1> {
        self.query(SimQueryV1::GetGenome(GetGenomeQueryV1 { genome }))
    }

    /// Convenience wrapper for a `DisassembleGenome` query.
    pub fn disassemble_genome(&self, genome: GenomeRefV1) -> Result<u128, SimErrorV1> {
        self.query(SimQueryV1::DisassembleGenome(DisassembleGenomeQueryV1 {
            genome,
        }))
    }

    /// Convenience wrapper for a `GetTrace` page query.
    pub fn get_trace(
        &self,
        subscription_id: SubscriptionId,
        limit: u32,
        cursor: Option<Vec<u8>>,
    ) -> Result<u128, SimErrorV1> {
        self.query(SimQueryV1::GetTrace(GetTraceQueryV1 {
            subscription_id,
            page: PageRequestV1 { limit, cursor },
        }))
    }

    /// Submits a correlated checkpoint command (`Save`/`Restore`/`Fork`).
    /// Poll [`SimBridge::take_checkpoint_results`] for the correlated reply.
    pub(super) fn checkpoint_command(&self, command: SimCommandV1) -> Result<u128, SimErrorV1> {
        let request_id = u128::from(self.next_query_id.fetch_add(1, Ordering::Relaxed));
        self.command(BridgeCommand::CheckpointCommand {
            request_id,
            command,
        })?;
        Ok(request_id)
    }

    /// `Save { reason, label, pin }`: returns the request id; the correlated
    /// `CheckpointReply` carries `JobStatusV1` (`Queued`/`Writing`/
    /// `Committed`/`Failed`) once the host accepts the job.
    pub fn save_checkpoint(&self, command: SaveCommandV1) -> Result<u128, SimErrorV1> {
        self.checkpoint_command(SimCommandV1::Save(command))
    }

    /// `Restore { checkpoint_id }`: returns the request id; the correlated
    /// reply carries the host `RestoreResultV1` or a typed error.
    pub fn restore_checkpoint(&self, command: RestoreCommandV1) -> Result<u128, SimErrorV1> {
        self.checkpoint_command(SimCommandV1::Restore(command))
    }

    /// `Fork { checkpoint_id, branch_name }`: returns the request id; the
    /// correlated reply carries `ForkResultV1` or a typed error.
    pub fn fork_checkpoint(&self, command: ForkCommandV1) -> Result<u128, SimErrorV1> {
        self.checkpoint_command(SimCommandV1::Fork(command))
    }

    /// `GetJob`: correlated job status query.
    pub fn get_job(&self, job_id: JobId) -> Result<u128, SimErrorV1> {
        self.query(SimQueryV1::GetJob(GetJobQueryV1 { job_id }))
    }

    /// `GetCheckpoints`: correlated checkpoint list page for `branch_id`.
    pub fn get_checkpoints(
        &self,
        branch_id: BranchId,
        limit: u32,
        cursor: Option<Vec<u8>>,
    ) -> Result<u128, SimErrorV1> {
        self.query(SimQueryV1::GetCheckpoints(GetCheckpointsQueryV1 {
            branch_id,
            page: PageRequestV1 { limit, cursor },
        }))
    }

    /// `GetCheckpoint`: correlated checkpoint summary query.
    pub fn get_checkpoint(&self, checkpoint_id: CheckpointId) -> Result<u128, SimErrorV1> {
        self.query(SimQueryV1::GetCheckpoint(GetCheckpointQueryV1 {
            checkpoint_id,
        }))
    }

    /// Drains correlated query replies since the previous call.
    pub fn take_query_results(&self) -> Vec<QueryReply> {
        lock(&self.shared).query_results.drain(..).collect()
    }

    /// Submits a correlated debugger protocol command. Poll
    /// [`SimBridge::take_debug_results`] / [`SimBridge::take_debug_events`].
    pub fn debug_command(&self, command: SimCommandV1) -> Result<u128, SimErrorV1> {
        let request_id = u128::from(self.next_query_id.fetch_add(1, Ordering::Relaxed));
        self.command(BridgeCommand::DebugCommand {
            request_id,
            command,
        })?;
        Ok(request_id)
    }

    /// `SubscribeTrace`: install a per-subscription trace ring for `filter`.
    pub fn subscribe_trace(
        &self,
        filter: TraceFilterV1,
        capacity: u32,
    ) -> Result<u128, SimErrorV1> {
        self.debug_command(SimCommandV1::SubscribeTrace(SubscribeTraceCommandV1 {
            filter,
            capacity,
        }))
    }

    /// `UnsubscribeTrace`: drop a trace subscription (and stop capturing its cells).
    pub fn unsubscribe_trace(&self, subscription_id: SubscriptionId) -> Result<u128, SimErrorV1> {
        self.debug_command(SimCommandV1::UnsubscribeTrace(UnsubscribeTraceCommandV1 {
            subscription_id,
        }))
    }

    /// `SetBreakpoint`: arm a boundary-evaluated v1 breakpoint.
    pub fn set_breakpoint(
        &self,
        spec: BreakpointSpecV1,
        enabled: bool,
    ) -> Result<u128, SimErrorV1> {
        self.debug_command(SimCommandV1::SetBreakpoint(SetBreakpointCommandV1 {
            spec,
            enabled,
        }))
    }

    /// `RemoveBreakpoint`: remove a breakpoint by ID.
    pub fn remove_breakpoint(&self, breakpoint_id: BreakpointId) -> Result<u128, SimErrorV1> {
        self.debug_command(SimCommandV1::RemoveBreakpoint(RemoveBreakpointCommandV1 {
            breakpoint_id,
        }))
    }

    /// Drains correlated debugger command replies since the previous call.
    pub fn take_debug_results(&self) -> Vec<DebugReply> {
        lock(&self.shared).debug_results.drain(..).collect()
    }

    /// Drains correlated checkpoint command replies since the previous call.
    pub fn take_checkpoint_results(&self) -> Vec<CheckpointReply> {
        lock(&self.shared).checkpoint_results.drain(..).collect()
    }

    /// Drains observational scheduler events since the previous call.
    pub fn take_debug_events(&self) -> Vec<SimEventV1> {
        lock(&self.shared).debug_events.drain(..).collect()
    }

    /// Drains the bounded VFX/observable event stream since the previous call
    /// together with loss and reset counters (ADR-0025).
    pub fn take_vfx_events(&self) -> VfxEventBatch {
        lock(&self.shared).take_vfx_events()
    }

    #[cfg(test)]
    pub(crate) fn record_event_for_test(&self, event: SimEventV1) {
        lock(&self.shared).record_event(event);
    }

    #[cfg(test)]
    pub(crate) fn record_gap_for_test(&self, last_frame_id: u64, next_available_frame_id: u64) {
        let subscription_id = lock(&self.shared)
            .subscription
            .map(|subscription| subscription.subscription_id)
            .unwrap_or(SubscriptionId(0));
        lock(&self.shared).record_source_gap(FrameGapEventV1 {
            subscription_id,
            last_frame_id,
            next_available_frame_id,
        });
    }

    #[cfg(test)]
    pub(crate) fn reset_world_for_test(&self, tick: u64, revision: u64) {
        lock(&self.shared).reset_for_world_activation(tick, revision, SimState::Paused);
    }

    /// Current worker/core state projection.
    pub fn status(&self) -> BridgeStatus {
        lock(&self.shared).status()
    }

    /// Never combine a frame with limits from another world or restore epoch.
    pub(crate) fn world_configuration(
        &self,
        frame: &SimFrameV1,
    ) -> Option<Arc<vitagene_protocol::snapshot_v2::WorldConfigV2>> {
        let state = lock(&self.shared);
        let (branch, epoch, config) = state.world_config.as_ref()?;
        (config.world_id == frame.world_id
            && *branch == frame.branch_id
            && *epoch == frame.world_epoch)
            .then(|| Arc::clone(config))
    }

    /// Drains the latest full frame slot. Never blocks on the worker.
    #[cfg(test)]
    pub fn poll_frame(&self) -> Option<FrameDelivery> {
        lock(&self.shared).take_latest()
    }

    #[cfg(test)]
    pub(crate) fn poll_frame_with_gas(&self) -> Option<(FrameDelivery, Option<Arc<GasReport>>)> {
        lock(&self.shared).take_latest_with_gas()
    }

    pub(crate) fn poll_frame_with_observations(
        &self,
    ) -> Option<(FrameDelivery, Option<Arc<LocalObservations>>)> {
        lock(&self.shared).take_latest_with_observations()
    }

    /// Drains explicit bridge notices (gaps, stale/invalid frames, errors, resync).
    pub fn drain_notices(&self) -> Vec<BridgeNotice> {
        lock(&self.shared).notices.drain(..).collect()
    }

    pub(super) fn send_command(
        &self,
        command: BridgeCommand,
        allow_trusted_approve: bool,
    ) -> Result<CommandOutcome, SimErrorV1> {
        if !allow_trusted_approve && matches!(command, BridgeCommand::V2TrustedApprove { .. }) {
            let err = sim_error(
                SimErrorCode::InvalidArgument,
                false,
                "trusted approval is only available through SimBridge::v2_trusted_approve",
            );
            lock(&self.shared).record_ui_error(err.clone());
            return Err(err);
        }
        let Some(command_tx) = self.command_tx.as_ref() else {
            return Err(sim_error(
                SimErrorCode::Internal,
                false,
                "bridge command channel is closed",
            ));
        };
        let mut shared = lock(&self.shared);
        if shared.worker_stopped {
            let err = sim_error(SimErrorCode::Internal, false, "bridge worker is stopped");
            shared.record_ui_error(err.clone());
            return Err(err);
        }
        let outcome = match shared.validate_ui(&command) {
            Ok(outcome) => outcome,
            Err(error) => {
                shared.record_ui_error(error.clone());
                return Err(error);
            }
        };
        if outcome != CommandOutcome::Queued {
            return Ok(outcome);
        }
        match command_tx.try_send(command.clone()) {
            Ok(()) => {
                shared.mark_pending(&command);
                Ok(CommandOutcome::Queued)
            }
            Err(TrySendError::Full(_)) => {
                let err = sim_error(SimErrorCode::Busy, true, "bridge command queue is full");
                shared.record_ui_error(err.clone());
                Err(err)
            }
            Err(TrySendError::Disconnected(_)) => {
                shared.worker_stopped = true;
                let err = sim_error(
                    SimErrorCode::Internal,
                    false,
                    "bridge worker is not running",
                );
                shared.record_ui_error(err.clone());
                Err(err)
            }
        }
    }

    /// Submits a protocol-typed command to the bounded worker queue.
    pub fn command(&self, command: BridgeCommand) -> Result<CommandOutcome, SimErrorV1> {
        self.send_command(command, false)
    }

    pub(super) fn next_v2_request_id(&self) -> u128 {
        u128::from(self.next_v2_id.fetch_add(1, Ordering::Relaxed))
    }

    pub(super) fn send_v2_command(&self, command: BridgeCommand) -> Result<(), V2BridgeError> {
        self.send_command(command, false)
            .map_err(V2BridgeError::Sim)?;
        Ok(())
    }
}

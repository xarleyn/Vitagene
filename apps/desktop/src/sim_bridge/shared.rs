#[allow(unused_imports)]
use super::*;

/// Capacity of the UI VFX event queue. Matches the protocol event batch limit
/// (`SIM_MAX_EVENT_BATCH`) and is independent of the small 256-entry debugger
/// event ring.
pub(crate) const MAX_VFX_EVENTS: usize = 1024;

fn is_vfx_observable_event(event: &SimEventV1) -> bool {
    matches!(
        event.payload,
        SimEventPayloadV1::CellAttack(_)
            | SimEventPayloadV1::CellDamage(_)
            | SimEventPayloadV1::CellTransfer(_)
            | SimEventPayloadV1::TransmissionImpulse(_)
            | SimEventPayloadV1::TransmissionFire(_)
            | SimEventPayloadV1::TransmissionPlasticity(_)
            | SimEventPayloadV1::SignalEmit(_)
            | SimEventPayloadV1::CellDied(_)
    )
}

pub(super) struct BridgeShared {
    pub(super) world_config: Option<(
        BranchId,
        u64,
        Arc<vitagene_protocol::snapshot_v2::WorldConfigV2>,
    )>,
    pub(super) source_label: &'static str,
    pub(super) checkpoint_support: CheckpointSupport,
    pub(super) state: SimState,
    pub(super) pending: PendingFlags,
    pub(super) speed_numerator: u32,
    pub(super) speed_denominator: u32,
    pub(super) tick: u64,
    pub(super) revision: u64,
    pub(super) context: Option<FrameContext>,
    pub(super) last_frame_id: Option<u64>,
    pub(super) subscription: Option<FrameSubscriptionV1>,
    pub(super) slot: Option<Arc<SimFrameV1>>,
    slot_observations: Option<Arc<LocalObservations>>,
    /// Latest source discontinuity crossed by the unread frame. Ordinary
    /// slot overwrites preserve this until the UI takes the frame.
    slot_gap: Option<FrameGapEventV1>,
    /// An explicit report may precede the next available frame.
    announced_gap: Option<FrameGapEventV1>,
    /// The initial stream starts at 1. Restore/fork instead establishes
    /// its own baseline with the first frame of the new subscription.
    delivery_cursor: Option<u64>,
    pub(super) frames_published: u64,
    pub(super) frames_delivered: u64,
    pub(super) coalesced_frames: u64,
    pub(super) frame_gap_count: u64,
    pub(super) host_publication: FramePublicationStats,
    pub(super) stale_frames: u64,
    pub(super) invalid_frames: u64,
    pub(super) resync_requests: u64,
    pub(super) command_errors: u64,
    pub(super) last_error: Option<SimErrorV1>,
    pub(super) notices: VecDeque<BridgeNotice>,
    pub(super) query_results: VecDeque<QueryReply>,
    pub(super) debug_results: VecDeque<DebugReply>,
    pub(super) checkpoint_results: VecDeque<CheckpointReply>,
    pub(super) v2_results: VecDeque<V2Reply>,
    pub(super) debug_events: VecDeque<SimEventV1>,
    /// Separate bounded VFX/observable event stream (ADR-0025). Independent
    /// from `debug_events` so debugger traffic cannot evict visual events.
    pub(super) vfx_events: VecDeque<SimEventV1>,
    pub(super) vfx_lost_total: u64,
    pub(super) vfx_lost_reported: u64,
    pub(super) vfx_reset_generation: u64,
    pub(super) worker_stopped: bool,
}

impl BridgeShared {
    pub(super) fn new(source_label: &'static str, checkpoint_support: CheckpointSupport) -> Self {
        Self {
            world_config: None,
            source_label,
            checkpoint_support,
            state: SimState::Paused,
            pending: PendingFlags::default(),
            speed_numerator: 1,
            speed_denominator: 1,
            tick: 0,
            revision: 0,
            context: None,
            last_frame_id: None,
            subscription: None,
            slot: None,
            slot_observations: None,
            slot_gap: None,
            announced_gap: None,
            delivery_cursor: Some(0),
            frames_published: 0,
            frames_delivered: 0,
            coalesced_frames: 0,
            frame_gap_count: 0,
            host_publication: FramePublicationStats::default(),
            stale_frames: 0,
            invalid_frames: 0,
            resync_requests: 0,
            command_errors: 0,
            last_error: None,
            notices: VecDeque::new(),
            query_results: VecDeque::new(),
            debug_results: VecDeque::new(),
            checkpoint_results: VecDeque::new(),
            v2_results: VecDeque::new(),
            debug_events: VecDeque::new(),
            vfx_events: VecDeque::new(),
            vfx_lost_total: 0,
            vfx_lost_reported: 0,
            vfx_reset_generation: 0,
            worker_stopped: false,
        }
    }

    pub(super) fn record_query_result(
        &mut self,
        request_id: u128,
        result: Result<SimReplyResultV1, SimErrorV1>,
    ) {
        const MAX_QUERY_RESULTS: usize = 32;
        if self.query_results.len() >= MAX_QUERY_RESULTS {
            self.query_results.pop_front();
        }
        self.query_results
            .push_back(QueryReply { request_id, result });
    }

    pub(super) fn record_debug_result(
        &mut self,
        request_id: u128,
        result: Result<Option<SimReplyResultV1>, SimErrorV1>,
    ) {
        const MAX_DEBUG_RESULTS: usize = 64;
        if self.debug_results.len() >= MAX_DEBUG_RESULTS {
            self.debug_results.pop_front();
        }
        self.debug_results
            .push_back(DebugReply { request_id, result });
    }

    pub(super) fn record_checkpoint_result(
        &mut self,
        request_id: u128,
        result: Result<Option<SimReplyResultV1>, SimErrorV1>,
    ) {
        const MAX_CHECKPOINT_RESULTS: usize = 64;
        if self.checkpoint_results.len() >= MAX_CHECKPOINT_RESULTS {
            self.checkpoint_results.pop_front();
        }
        self.checkpoint_results
            .push_back(CheckpointReply { request_id, result });
    }

    pub(super) fn record_v2_result(
        &mut self,
        request_id: u128,
        result: Result<V2BridgeResult, V2BridgeError>,
    ) {
        const MAX_V2_RESULTS: usize = 128;
        if self.v2_results.len() >= MAX_V2_RESULTS {
            self.v2_results.pop_front();
        }
        self.v2_results.push_back(V2Reply { request_id, result });
    }

    pub(super) fn reset_for_world_activation(&mut self, tick: u64, revision: u64, state: SimState) {
        // Restore/Fork switch world_epoch (and possibly branch_id): old frames
        // and the old protocol FrameContext are invalid. The host clears its
        // subscription; the worker re-subscribes and the next Full frame
        // establishes the new context. Never keep a pre-restore frame in the
        // latest slot.
        self.context = None;
        self.world_config = None;
        self.slot = None;
        self.slot_observations = None;
        self.slot_gap = None;
        self.announced_gap = None;
        self.delivery_cursor = None;
        self.notices
            .retain(|notice| !matches!(notice, BridgeNotice::FrameGap(_)));
        self.last_frame_id = None;
        self.tick = tick;
        self.revision = revision;
        self.state = state;
        self.pending = PendingFlags::default();
        self.subscription = None;
        self.reset_vfx_stream();
        self.clear_last_error_nonfatal();
    }

    pub(super) fn record_event(&mut self, event: SimEventV1) {
        const MAX_DEBUG_EVENTS: usize = 256;
        if let SimEventPayloadV1::FrameGap(gap) = &event.payload
            && self.context.is_none_or(|active| {
                active.world_id == event.world_id
                    && active.branch_id == event.branch_id
                    && active.world_epoch == event.world_epoch
            })
        {
            self.record_source_gap(*gap);
        }
        if self.debug_events.len() >= MAX_DEBUG_EVENTS {
            self.debug_events.pop_front();
        }
        if is_vfx_observable_event(&event) {
            if self.vfx_events.len() >= MAX_VFX_EVENTS {
                self.vfx_events.pop_front();
                self.vfx_lost_total = self.vfx_lost_total.saturating_add(1);
            }
            self.vfx_events.push_back(event.clone());
        }
        self.debug_events.push_back(event);
    }

    /// Clears pending VFX events and bumps the reset generation so the UI
    /// drops active effects instead of stitching across a gap.
    pub(super) fn reset_vfx_stream(&mut self) {
        self.vfx_events.clear();
        self.vfx_reset_generation = self.vfx_reset_generation.wrapping_add(1);
    }

    pub(super) fn take_vfx_events(&mut self) -> VfxEventBatch {
        let events = self.vfx_events.drain(..).collect();
        let lost_events = self.vfx_lost_total.saturating_sub(self.vfx_lost_reported);
        self.vfx_lost_reported = self.vfx_lost_total;
        VfxEventBatch {
            events,
            lost_events,
            reset_generation: self.vfx_reset_generation,
        }
    }

    pub(super) fn status(&self) -> BridgeStatus {
        BridgeStatus {
            source_label: self.source_label,
            checkpoint_support: self.checkpoint_support.clone(),
            state: self.state,
            pending: self.pending,
            speed_numerator: self.speed_numerator,
            speed_denominator: self.speed_denominator,
            tick: self.tick,
            revision: self.revision,
            world_id: self.context.map(|ctx| ctx.world_id),
            branch_id: self.context.map(|ctx| ctx.branch_id),
            world_epoch: self.context.map(|ctx| ctx.world_epoch),
            subscription: self.subscription,
            last_frame_id: self.last_frame_id,
            frames_published: self.frames_published,
            frames_delivered: self.frames_delivered,
            coalesced_frames: self.coalesced_frames,
            frame_gap_count: self.frame_gap_count,
            host_publication: self.host_publication,
            stale_frames: self.stale_frames,
            invalid_frames: self.invalid_frames,
            resync_requests: self.resync_requests,
            command_errors: self.command_errors,
            last_error: self.last_error.clone(),
            worker_stopped: self.worker_stopped,
        }
    }

    pub(super) fn push_notice(&mut self, notice: BridgeNotice) {
        const MAX_NOTICES: usize = 64;
        if self.notices.len() >= MAX_NOTICES {
            self.notices.pop_front();
        }
        self.notices.push_back(notice);
    }

    pub(super) fn validate_payload(command: &BridgeCommand) -> Result<(), SimErrorV1> {
        match command {
            BridgeCommand::Step(step) => step
                .validate()
                .map_err(|err| sim_error(SimErrorCode::InvalidPayload, false, err.to_string())),
            BridgeCommand::SetSpeed(speed) => speed
                .validate()
                .map_err(|err| sim_error(SimErrorCode::InvalidPayload, false, err.to_string())),
            BridgeCommand::CheckpointCommand { command, .. } => match command {
                SimCommandV1::Save(save) => save
                    .validate()
                    .map_err(|err| sim_error(SimErrorCode::InvalidPayload, false, err.to_string())),
                SimCommandV1::Fork(fork) => fork
                    .validate()
                    .map_err(|err| sim_error(SimErrorCode::InvalidPayload, false, err.to_string())),
                SimCommandV1::Restore(_) => Ok(()),
                other => Err(sim_error(
                    SimErrorCode::InvalidPayload,
                    false,
                    format!("unsupported checkpoint command: {other:?}"),
                )),
            },
            BridgeCommand::V2Request { payload, .. } => {
                let validated = match payload {
                    SimV2RequestPayloadV1::Propose(propose) => propose.validate(),
                    SimV2RequestPayloadV1::Approve(approve) => approve.validate(),
                    SimV2RequestPayloadV1::Execute(execute) => execute.validate(),
                };
                validated
                    .map_err(|err| sim_error(SimErrorCode::InvalidPayload, false, err.to_string()))
            }
            BridgeCommand::V2Query { payload, .. } => payload
                .validate()
                .map_err(|err| sim_error(SimErrorCode::InvalidPayload, false, err.to_string())),
            BridgeCommand::V2TrustedApprove { request, .. } => request
                .validate()
                .map_err(|err| sim_error(SimErrorCode::InvalidPayload, false, err.to_string())),
            _ => Ok(()),
        }
    }

    /// Protocol state-availability rules, independent of pending flags.
    pub(super) fn validate_state_only(&self, command: &BridgeCommand) -> Result<(), SimErrorV1> {
        Self::validate_payload(command)?;
        match command {
            BridgeCommand::Play => match self.state {
                SimState::Paused | SimState::Running => Ok(()),
                SimState::Stepping | SimState::Restoring => Err(sim_error(
                    SimErrorCode::Busy,
                    true,
                    "play is unavailable during an active transition",
                )),
                SimState::Error => Err(sim_error(
                    SimErrorCode::RecoveryRequired,
                    false,
                    "play requires restoring a valid world first",
                )),
            },
            BridgeCommand::Pause => match self.state {
                SimState::Running | SimState::Paused => Ok(()),
                SimState::Stepping | SimState::Restoring => Err(sim_error(
                    SimErrorCode::Busy,
                    true,
                    "pause is unavailable during an active transition",
                )),
                SimState::Error => Err(sim_error(
                    SimErrorCode::InvalidState,
                    false,
                    "pause is unavailable in error state",
                )),
            },
            BridgeCommand::Step(_) => match self.state {
                SimState::Paused => Ok(()),
                SimState::Stepping | SimState::Restoring => Err(sim_error(
                    SimErrorCode::Busy,
                    true,
                    "step is unavailable during an active transition",
                )),
                SimState::Running | SimState::Error => Err(sim_error(
                    SimErrorCode::InvalidState,
                    false,
                    "step requires the paused state",
                )),
            },
            BridgeCommand::SetSpeed(_) => match self.state {
                SimState::Paused | SimState::Running | SimState::Stepping => Ok(()),
                SimState::Restoring => Err(sim_error(
                    SimErrorCode::Busy,
                    true,
                    "set speed is unavailable while restoring",
                )),
                SimState::Error => Err(sim_error(
                    SimErrorCode::InvalidState,
                    false,
                    "set speed is unavailable in error state",
                )),
            },
            BridgeCommand::CheckpointCommand { command, .. } => match command {
                SimCommandV1::Save(_) => match self.state {
                    SimState::Paused | SimState::Running | SimState::Stepping => Ok(()),
                    SimState::Restoring => Err(sim_error(
                        SimErrorCode::Busy,
                        true,
                        "save is unavailable while restoring",
                    )),
                    SimState::Error => Err(sim_error(
                        SimErrorCode::InvalidState,
                        false,
                        "save is unavailable in error state",
                    )),
                },
                SimCommandV1::Restore(_) | SimCommandV1::Fork(_) => match self.state {
                    SimState::Paused | SimState::Error => Ok(()),
                    SimState::Running | SimState::Stepping => Err(sim_error(
                        SimErrorCode::InvalidState,
                        false,
                        "restore/fork requires the paused state",
                    )),
                    SimState::Restoring => Err(sim_error(
                        SimErrorCode::Busy,
                        true,
                        "cannot restore/fork while restoring",
                    )),
                },
                _ => Ok(()),
            },
            BridgeCommand::Query { .. }
            | BridgeCommand::DebugCommand { .. }
            | BridgeCommand::V2Request { .. }
            | BridgeCommand::V2Query { .. }
            | BridgeCommand::V2TrustedApprove { .. }
            | BridgeCommand::ExpandWorld { .. }
            | BridgeCommand::V2Admin { .. } => Ok(()),
            BridgeCommand::RequestKeyframe => match self.state {
                SimState::Paused | SimState::Running | SimState::Stepping => Ok(()),
                SimState::Restoring => Err(sim_error(
                    SimErrorCode::Busy,
                    true,
                    "keyframe request is unavailable while restoring",
                )),
                SimState::Error => Err(sim_error(
                    SimErrorCode::InvalidState,
                    false,
                    "keyframe request is unavailable in error state",
                )),
            },
            BridgeCommand::Shutdown => Ok(()),
        }
    }

    /// UI-side validation including pending flags and no-op detection.
    pub(super) fn validate_ui(
        &self,
        command: &BridgeCommand,
    ) -> Result<CommandOutcome, SimErrorV1> {
        Self::validate_payload(command)?;
        if self.pending.any() {
            match command {
                BridgeCommand::SetSpeed(_)
                | BridgeCommand::Query { .. }
                | BridgeCommand::DebugCommand { .. }
                | BridgeCommand::CheckpointCommand { .. }
                | BridgeCommand::V2Request { .. }
                | BridgeCommand::V2Query { .. }
                | BridgeCommand::V2TrustedApprove { .. }
                | BridgeCommand::V2Admin { .. }
                | BridgeCommand::Shutdown => {}
                _ => return Ok(CommandOutcome::IgnoredPending),
            }
        }
        match command {
            BridgeCommand::Play if self.state == SimState::Running => {
                return Ok(CommandOutcome::IgnoredNoOp);
            }
            BridgeCommand::Pause if self.state == SimState::Paused => {
                return Ok(CommandOutcome::IgnoredNoOp);
            }
            _ => {}
        }
        self.validate_state_only(command)?;
        Ok(CommandOutcome::Queued)
    }

    pub(super) fn mark_pending(&mut self, command: &BridgeCommand) {
        match command {
            BridgeCommand::ExpandWorld { .. } => self.pending.resyncing = true,
            BridgeCommand::Play => self.pending.starting = true,
            BridgeCommand::Pause => self.pending.pausing = true,
            BridgeCommand::Step(_) => self.pending.stepping = true,
            BridgeCommand::RequestKeyframe => self.pending.resyncing = true,
            BridgeCommand::SetSpeed(_)
            | BridgeCommand::Query { .. }
            | BridgeCommand::DebugCommand { .. }
            | BridgeCommand::CheckpointCommand { .. }
            | BridgeCommand::V2Request { .. }
            | BridgeCommand::V2Query { .. }
            | BridgeCommand::V2TrustedApprove { .. }
            | BridgeCommand::V2Admin { .. }
            | BridgeCommand::Shutdown => {}
        }
    }

    pub(super) fn clear_pending_for(&mut self, command: &BridgeCommand) {
        match command {
            BridgeCommand::ExpandWorld { .. } => self.pending.resyncing = false,
            BridgeCommand::Play => self.pending.starting = false,
            BridgeCommand::Pause => {
                self.pending.pausing = false;
                self.pending.starting = false;
            }
            BridgeCommand::Step(_) => {
                self.pending.stepping = false;
                self.pending.starting = false;
            }
            BridgeCommand::RequestKeyframe => self.pending.resyncing = false,
            BridgeCommand::SetSpeed(_)
            | BridgeCommand::Query { .. }
            | BridgeCommand::DebugCommand { .. }
            | BridgeCommand::CheckpointCommand { .. }
            | BridgeCommand::V2Request { .. }
            | BridgeCommand::V2Query { .. }
            | BridgeCommand::V2TrustedApprove { .. }
            | BridgeCommand::V2Admin { .. } => {}
            BridgeCommand::Shutdown => self.pending = PendingFlags::default(),
        }
    }

    pub(super) fn record_command_error(&mut self, error: SimErrorV1) {
        self.command_errors += 1;
        if error.code == SimErrorCode::Internal {
            self.state = SimState::Error;
            self.pending = PendingFlags::default();
        }
        self.last_error = Some(error.clone());
        self.push_notice(BridgeNotice::CommandError(error));
    }

    pub(super) fn record_ui_error(&mut self, error: SimErrorV1) {
        self.command_errors += 1;
        self.last_error = Some(error.clone());
        self.push_notice(BridgeNotice::CommandError(error));
    }

    pub(super) fn clear_last_error_nonfatal(&mut self) {
        if self
            .last_error
            .as_ref()
            .is_some_and(|e| e.code != SimErrorCode::Internal)
        {
            self.last_error = None;
        }
    }

    pub(super) fn apply_speed(&mut self, numerator: u32, denominator: u32) -> bool {
        if numerator == 0 || denominator == 0 {
            let err = sim_error(
                SimErrorCode::InvalidPayload,
                false,
                "speed numerator/denominator must be non-zero",
            );
            self.record_command_error(err);
            return false;
        }
        self.speed_numerator = numerator;
        self.speed_denominator = denominator;
        true
    }

    pub(super) fn apply_control_fields(&mut self, control: ControlStateV1) -> bool {
        if control.speed_numerator == 0 || control.speed_denominator == 0 {
            let err = sim_error(
                SimErrorCode::InvalidPayload,
                false,
                "control state reported zero speed",
            );
            self.record_command_error(err);
            return false;
        }
        self.state = control.state;
        self.tick = control.tick;
        self.speed_numerator = control.speed_numerator;
        self.speed_denominator = control.speed_denominator;
        true
    }

    pub(super) fn complete_command(
        &mut self,
        command: &BridgeCommand,
        result: Result<SimReplyResultV1, SimErrorV1>,
    ) {
        let reply = match result {
            Ok(reply) => reply,
            Err(error) => {
                self.clear_pending_for(command);
                self.record_command_error(error);
                return;
            }
        };
        match (command, reply) {
            (BridgeCommand::Play, SimReplyResultV1::Control(control)) => {
                self.pending.starting = false;
                if self.apply_control_fields(control) {
                    self.clear_last_error_nonfatal();
                }
            }
            (BridgeCommand::Pause, SimReplyResultV1::Control(control)) => {
                self.pending.pausing = false;
                self.pending.starting = false;
                if self.apply_control_fields(control) {
                    self.clear_last_error_nonfatal();
                }
            }
            (BridgeCommand::Step(_), SimReplyResultV1::Step(step)) => {
                self.state = step.state;
                self.tick = step.tick;
                self.pending.stepping = false;
                self.pending.starting = false;
                self.clear_last_error_nonfatal();
            }
            (BridgeCommand::SetSpeed(_), SimReplyResultV1::Speed(speed)) => {
                if self.apply_speed(speed.numerator, speed.denominator) {
                    self.clear_last_error_nonfatal();
                }
            }
            (BridgeCommand::RequestKeyframe, SimReplyResultV1::Keyframe(key)) => {
                match self.subscription {
                    Some(subscription) if subscription.subscription_id == key.subscription_id => {
                        self.resync_requests += 1;
                        self.pending.resyncing = false;
                        self.clear_last_error_nonfatal();
                    }
                    _ => {
                        self.pending.resyncing = false;
                        let err = sim_error(
                            SimErrorCode::NotFound,
                            false,
                            "keyframe reply referenced an unknown subscription",
                        );
                        self.record_command_error(err);
                    }
                }
            }
            (
                BridgeCommand::Query { .. }
                | BridgeCommand::DebugCommand { .. }
                | BridgeCommand::CheckpointCommand { .. }
                | BridgeCommand::V2Request { .. }
                | BridgeCommand::V2Query { .. }
                | BridgeCommand::V2TrustedApprove { .. }
                | BridgeCommand::V2Admin { .. },
                _,
            ) => {}
            _ => {
                self.clear_pending_for(command);
                let err = sim_error(
                    SimErrorCode::Internal,
                    false,
                    format!("unexpected reply variant for {command:?}"),
                );
                self.record_command_error(err);
            }
        }
    }

    pub(super) fn apply_control(&mut self, control: ControlStateV1) {
        let valid = self.apply_control_fields(control);
        self.pending = PendingFlags::default();
        if valid {
            self.clear_last_error_nonfatal();
        }
    }

    fn frame_subscription_id(&self) -> SubscriptionId {
        self.subscription
            .map(|subscription| subscription.subscription_id)
            .unwrap_or(SubscriptionId(0))
    }

    pub(super) fn record_source_gap(&mut self, gap: FrameGapEventV1) {
        if gap.subscription_id != self.frame_subscription_id() {
            return;
        }
        if gap.next_available_frame_id <= gap.last_frame_id {
            let err = sim_error(
                SimErrorCode::InvalidPayload,
                false,
                "source reported an invalid frame gap",
            );
            self.record_command_error(err);
            return;
        }
        // The source can report the same jump before or after its frame.
        // Never reset effects twice, or attach a late report to a later poll.
        let next = gap.next_available_frame_id;
        if self.delivery_cursor.is_some_and(|id| id >= next)
            || self
                .slot_gap
                .is_some_and(|seen| seen.next_available_frame_id >= next)
            || self
                .announced_gap
                .is_some_and(|seen| seen.next_available_frame_id >= next)
        {
            return;
        }
        if self.last_frame_id.is_some_and(|id| id >= next) {
            self.slot_gap = Some(gap);
        } else {
            self.announced_gap = Some(gap);
        }
        self.frame_gap_count += 1;
        self.reset_vfx_stream();
        self.push_notice(BridgeNotice::FrameGap(gap));
    }

    pub(super) fn record_source_error(&mut self, error: SimErrorV1) {
        self.state = SimState::Error;
        self.pending = PendingFlags::default();
        self.last_error = Some(error.clone());
        self.push_notice(BridgeNotice::SourceError(error));
    }

    #[cfg(test)]
    pub(super) fn accept_frame(
        &mut self,
        frame: SimFrameV1,
    ) -> Result<Arc<SimFrameV1>, FrameRejection> {
        self.accept_frame_with_gas(frame, None)
    }

    #[cfg(test)]
    pub(super) fn accept_frame_with_gas(
        &mut self,
        frame: SimFrameV1,
        gas: Option<Arc<GasReport>>,
    ) -> Result<Arc<SimFrameV1>, FrameRejection> {
        let observations = Arc::new(LocalObservations {
            tick: frame.tick,
            gas,
            ..Default::default()
        });
        self.accept_frame_with_observations(frame, Some(observations))
    }

    /// A rejected frame must not replace the previous frame's observations.
    pub(super) fn accept_frame_with_observations(
        &mut self,
        frame: SimFrameV1,
        observations: Option<Arc<LocalObservations>>,
    ) -> Result<Arc<SimFrameV1>, FrameRejection> {
        let frame_id = frame.frame_id;
        let tick = frame.tick;
        let revision = frame.revision;
        if let Err(error) = frame.validate() {
            let detail = error.to_string();
            self.invalid_frames += 1;
            self.push_notice(BridgeNotice::InvalidFrame {
                frame_id,
                detail: detail.clone(),
            });
            return Err(FrameRejection::Invalid(detail));
        }

        if let Some(active) = self.context {
            let stale = |reason: StaleReason| FrameRejection::Stale {
                reason,
                frame_id,
                tick,
                revision,
            };
            if frame.world_id != active.world_id {
                self.stale_frames += 1;
                let rejection = stale(StaleReason::WorldIdMismatch);
                if let FrameRejection::Stale { reason, .. } = rejection {
                    self.push_notice(BridgeNotice::StaleFrame {
                        reason,
                        frame_id,
                        tick,
                        revision,
                    });
                }
                return Err(rejection);
            }
            if frame.branch_id != active.branch_id {
                self.stale_frames += 1;
                let rejection = stale(StaleReason::BranchIdMismatch);
                if let FrameRejection::Stale { reason, .. } = rejection {
                    self.push_notice(BridgeNotice::StaleFrame {
                        reason,
                        frame_id,
                        tick,
                        revision,
                    });
                }
                return Err(rejection);
            }
            if frame.world_epoch != active.world_epoch {
                self.stale_frames += 1;
                let rejection = stale(StaleReason::EpochMismatch);
                if let FrameRejection::Stale { reason, .. } = rejection {
                    self.push_notice(BridgeNotice::StaleFrame {
                        reason,
                        frame_id,
                        tick,
                        revision,
                    });
                }
                return Err(rejection);
            }
            let reason = if self
                .last_frame_id
                .is_some_and(|last_frame_id| frame_id <= last_frame_id)
            {
                Some(StaleReason::FrameIdNotAdvancing)
            } else if revision < active.revision {
                Some(StaleReason::RevisionRegressed)
            } else if tick < active.tick {
                Some(StaleReason::TickRegressed)
            } else if revision == active.revision && tick != active.tick {
                Some(StaleReason::TickRevisionMismatch)
            } else {
                None
            };
            if let Some(reason) = reason {
                self.stale_frames += 1;
                self.push_notice(BridgeNotice::StaleFrame {
                    reason,
                    frame_id,
                    tick,
                    revision,
                });
                return Err(stale(reason));
            }
        }

        // Compare accepted source IDs before replacing the UI slot. A jump
        // 6 -> 8 followed by 9 must still snap on delivery of frame 9.
        if let Some(gap) = self
            .announced_gap
            .take_if(|gap| gap.next_available_frame_id <= frame_id)
        {
            self.slot_gap = Some(gap);
        } else if let Some(last_frame_id) = self.last_frame_id.or(self.delivery_cursor)
            && frame_id > last_frame_id.saturating_add(1)
        {
            self.slot_gap = Some(FrameGapEventV1 {
                subscription_id: self.frame_subscription_id(),
                last_frame_id,
                next_available_frame_id: frame_id,
            });
            self.frame_gap_count += 1;
            self.reset_vfx_stream();
        }
        self.context = Some(FrameContext::from_frame(&frame));
        self.last_frame_id = Some(frame_id);
        self.tick = tick;
        self.revision = revision;
        if frame.summary.speed_numerator != 0 && frame.summary.speed_denominator != 0 {
            self.speed_numerator = frame.summary.speed_numerator;
            self.speed_denominator = frame.summary.speed_denominator;
        }
        if !self.pending.any() {
            self.state = frame.summary.state;
        }

        let frame = Arc::new(frame);
        if self.slot.is_some() {
            self.coalesced_frames += 1;
        }
        self.slot = Some(Arc::clone(&frame));
        self.slot_observations = observations.filter(|r| {
            r.tick == tick
                && r.gas
                    .as_ref()
                    .is_none_or(|gas| gas.end_tick == tick && gas.start_tick <= tick)
        });
        self.frames_published += 1;
        Ok(frame)
    }

    #[cfg(test)]
    pub(super) fn take_latest(&mut self) -> Option<FrameDelivery> {
        self.take_latest_with_gas().map(|(delivery, _)| delivery)
    }

    #[cfg(test)]
    pub(super) fn take_latest_with_gas(
        &mut self,
    ) -> Option<(FrameDelivery, Option<Arc<GasReport>>)> {
        self.take_latest_with_observations()
            .map(|(delivery, r)| (delivery, r.and_then(|r| r.gas.clone())))
    }

    pub(super) fn take_latest_with_observations(
        &mut self,
    ) -> Option<(FrameDelivery, Option<Arc<LocalObservations>>)> {
        let frame = self.slot.take()?;
        let gap = self.slot_gap.take();
        self.delivery_cursor = Some(frame.frame_id);
        self.frames_delivered += 1;
        Some((FrameDelivery { frame, gap }, self.slot_observations.take()))
    }
}

#[allow(unused_imports)]
use super::*;

// ---------------------------------------------------------------------------
// Worker loop
// ---------------------------------------------------------------------------

pub(super) fn process_outputs(
    shared: &Arc<Mutex<BridgeShared>>,
    outputs: Vec<SourceOutput>,
) -> Option<String> {
    let mut resync_reason = None;
    for output in outputs {
        match output {
            SourceOutput::HostPublicationStats(stats) => lock(shared).host_publication = stats,
            SourceOutput::Frame(frame) => {
                accept_frame(shared, frame, None, &mut resync_reason);
            }
            SourceOutput::FrameWithObservations(frame, report) => {
                accept_frame(shared, frame, Some(report), &mut resync_reason);
            }
            SourceOutput::Control(control) => lock(shared).apply_control(control),
            SourceOutput::FrameGap(gap) => lock(shared).record_source_gap(gap),
            SourceOutput::Event(event) => lock(shared).record_event(event),
            SourceOutput::Error(error) => lock(shared).record_source_error(error),
        }
    }
    resync_reason
}

fn accept_frame(
    shared: &Mutex<BridgeShared>,
    frame: SimFrameV1,
    observations: Option<Arc<LocalObservations>>,
    resync_reason: &mut Option<String>,
) {
    let result = lock(shared).accept_frame_with_observations(frame, observations);
    if let Err(rejection) = result
        && resync_reason.is_none()
    {
        *resync_reason = Some(match rejection {
            FrameRejection::Invalid(detail) => format!("invalid frame rejected: {detail}"),
            FrameRejection::Stale { reason, .. } => {
                format!("stale frame rejected: {}", reason.label())
            }
        });
    }
}

pub(super) fn finish_outputs(
    source: &mut dyn FrameSource,
    shared: &Arc<Mutex<BridgeShared>>,
    outputs: Vec<SourceOutput>,
    allow_resync: bool,
) {
    let Some(reason) = process_outputs(shared, outputs) else {
        return;
    };
    if !allow_resync {
        return;
    }
    let Some(subscription) = lock(shared).subscription else {
        return;
    };
    let request = RequestKeyframeCommandV1 {
        subscription_id: subscription.subscription_id,
    };
    let mut outputs = Vec::new();
    let reply = {
        let mut emit = |output: SourceOutput| outputs.push(output);
        source.apply_command(SimCommandV1::RequestKeyframe(request), &mut emit)
    };
    {
        let mut state = lock(shared);
        match reply {
            Ok(SimReplyResultV1::Keyframe(_)) => {
                state.resync_requests += 1;
                let count = state.resync_requests;
                state.push_notice(BridgeNotice::Resync { reason, count });
            }
            Ok(_) => {
                let err = sim_error(
                    SimErrorCode::Internal,
                    false,
                    "keyframe request returned an unexpected reply",
                );
                state.record_command_error(err);
            }
            Err(error) => state.record_command_error(error),
        }
    }
    let _ = process_outputs(shared, outputs);
}

pub(super) fn apply_checkpoint_command(
    source: &mut dyn FrameSource,
    shared: &Arc<Mutex<BridgeShared>>,
    command: SimCommandV1,
    frame_rate_hz: u16,
) -> Result<Option<SimReplyResultV1>, SimErrorV1> {
    {
        let state = lock(shared);
        let wrapper = BridgeCommand::CheckpointCommand {
            request_id: 0,
            command: command.clone(),
        };
        state.validate_state_only(&wrapper)?;
    }
    let activates_world = matches!(command, SimCommandV1::Restore(_) | SimCommandV1::Fork(_));
    let mut outputs = Vec::new();
    let result = {
        let mut emit = |output: SourceOutput| outputs.push(output);
        source.apply_command(command, &mut emit)
    };
    let result = match result {
        Ok(result) => result,
        Err(error) => {
            finish_outputs(source, shared, outputs, false);
            return Err(error);
        }
    };
    let activation = match &result {
        SimReplyResultV1::Restore(restore) => Some((restore.tick, restore.revision)),
        SimReplyResultV1::Fork(fork) => Some((fork.tick, fork.revision)),
        _ => None,
    };
    if let Some((tick, revision)) = activation {
        debug_assert!(activates_world);
        activate_world(source, shared, frame_rate_hz, outputs, tick, revision);
    } else {
        finish_outputs(source, shared, outputs, true);
    }
    Ok(Some(result))
}

fn activate_world(
    source: &mut dyn FrameSource,
    shared: &Arc<Mutex<BridgeShared>>,
    frame_rate_hz: u16,
    outputs: Vec<SourceOutput>,
    tick: u64,
    revision: u64,
) {
    lock(shared).reset_for_world_activation(tick, revision, SimState::Paused);
    finish_outputs(source, shared, outputs, false);
    // The host clears its frame subscription on Restore/Fork (epoch
    // change); re-subscribe so the new world publishes an authoritative
    // Full frame establishing branch/epoch/tick/revision/state.
    let subscribe = SubscribeFramesCommandV1 {
        max_rate_hz: frame_rate_hz.clamp(1, SIM_MAX_FRAME_RATE_HZ),
        frame_kind: FrameKindV1::Full,
    };
    let mut sub_outputs = Vec::new();
    let sub_reply = {
        let mut emit = |output: SourceOutput| sub_outputs.push(output);
        source.apply_command(SimCommandV1::SubscribeFrames(subscribe), &mut emit)
    };
    match sub_reply {
        Ok(SimReplyResultV1::FrameSubscription(subscription)) => {
            let config = source.world_configuration();
            {
                let mut state = lock(shared);
                state.subscription = Some(subscription);
                state.world_config = config;
            }
            source.attach_subscription(subscription);
            finish_outputs(source, shared, sub_outputs, true);
        }
        Ok(_) => {
            let error = sim_error(
                SimErrorCode::Internal,
                false,
                "re-subscribe after restore/fork returned an unexpected reply",
            );
            lock(shared).record_source_error(error);
            finish_outputs(source, shared, sub_outputs, false);
        }
        Err(error) => {
            lock(shared).record_source_error(error);
            finish_outputs(source, shared, sub_outputs, false);
        }
    }
}

pub(super) fn handle_worker_command(
    source: &mut dyn FrameSource,
    shared: &Arc<Mutex<BridgeShared>>,
    command: BridgeCommand,
    frame_rate_hz: u16,
) -> bool {
    if matches!(command, BridgeCommand::Shutdown) {
        let mut state = lock(shared);
        state.pending = PendingFlags::default();
        state.worker_stopped = true;
        return false;
    }

    // Read-only queries bypass the control-command pending/state matrix: they
    // are correlated by request_id and executed synchronously on the worker.
    let command = match command {
        BridgeCommand::ExpandWorld { side, epoch } => {
            let result = source.expand_territory(side, epoch);
            if let Ok((tick, revision)) = result {
                activate_world(source, shared, frame_rate_hz, Vec::new(), tick, revision);
            }
            lock(shared).clear_pending_for(&command);
            crate::lan::finish_expansion(result.err().map(|error| error.detail));
            return true;
        }
        BridgeCommand::Query { request_id, query } => {
            let result = source.apply_query(query);
            lock(shared).record_query_result(request_id, result);
            return true;
        }
        BridgeCommand::DebugCommand {
            request_id,
            command,
        } => {
            let mut outputs = Vec::new();
            let result = {
                let mut emit = |output: SourceOutput| outputs.push(output);
                source.apply_debug_command(command, &mut emit)
            };
            lock(shared).record_debug_result(request_id, result);
            finish_outputs(source, shared, outputs, false);
            return true;
        }
        BridgeCommand::CheckpointCommand {
            request_id,
            command,
        } => {
            let result = apply_checkpoint_command(source, shared, command, frame_rate_hz);
            lock(shared).record_checkpoint_result(request_id, result);
            return true;
        }
        BridgeCommand::V2Request {
            request_id,
            claimed_actor,
            skill,
            payload,
        } => {
            let mut outputs = Vec::new();
            let result = {
                let mut emit = |output: SourceOutput| outputs.push(output);
                source.apply_v2_request(request_id, claimed_actor, skill, payload, &mut emit)
            };
            lock(shared).record_v2_result(request_id, result);
            finish_outputs(source, shared, outputs, false);
            return true;
        }
        BridgeCommand::V2Query {
            request_id,
            payload,
            mode,
        } => {
            let mut outputs = Vec::new();
            let result = {
                let mut emit = |output: SourceOutput| outputs.push(output);
                source.apply_v2_query(request_id, payload, mode, &mut emit)
            };
            lock(shared).record_v2_result(request_id, result);
            finish_outputs(source, shared, outputs, false);
            return true;
        }
        BridgeCommand::V2TrustedApprove {
            request_id,
            request,
        } => {
            let mut outputs = Vec::new();
            let result = {
                let mut emit = |output: SourceOutput| outputs.push(output);
                source.apply_v2_trusted_approve(request_id, *request, &mut emit)
            };
            lock(shared).record_v2_result(request_id, result);
            finish_outputs(source, shared, outputs, false);
            return true;
        }
        BridgeCommand::V2Admin { request_id, op } => {
            let mut outputs = Vec::new();
            let result = {
                let mut emit = |output: SourceOutput| outputs.push(output);
                source.apply_v2_admin(op, &mut emit)
            };
            lock(shared).record_v2_result(request_id, result);
            finish_outputs(source, shared, outputs, false);
            return true;
        }
        other => other,
    };

    let sim_command = {
        let mut state = lock(shared);
        if let Err(error) = state.validate_state_only(&command) {
            state.clear_pending_for(&command);
            state.record_command_error(error);
            return true;
        }
        match &command {
            BridgeCommand::Play => SimCommandV1::Play,
            BridgeCommand::Pause => SimCommandV1::Pause,
            BridgeCommand::Step(step) => SimCommandV1::Step(*step),
            BridgeCommand::SetSpeed(speed) => SimCommandV1::SetSpeed(*speed),
            BridgeCommand::RequestKeyframe => {
                let Some(subscription) = state.subscription else {
                    state.clear_pending_for(&command);
                    let err = sim_error(SimErrorCode::NotFound, false, "no frame subscription yet");
                    state.record_command_error(err);
                    return true;
                };
                SimCommandV1::RequestKeyframe(RequestKeyframeCommandV1 {
                    subscription_id: subscription.subscription_id,
                })
            }
            BridgeCommand::Query { .. }
            | BridgeCommand::DebugCommand { .. }
            | BridgeCommand::CheckpointCommand { .. }
            | BridgeCommand::V2Request { .. }
            | BridgeCommand::V2Query { .. }
            | BridgeCommand::V2TrustedApprove { .. }
            | BridgeCommand::V2Admin { .. }
            | BridgeCommand::ExpandWorld { .. }
            | BridgeCommand::Shutdown => return false,
        }
    };

    let mut outputs = Vec::new();
    let reply = {
        let mut emit = |output: SourceOutput| outputs.push(output);
        source.apply_command(sim_command, &mut emit)
    };
    lock(shared).complete_command(&command, reply);
    finish_outputs(source, shared, outputs, true);
    true
}

pub(super) fn worker_loop(
    mut source: Box<dyn FrameSource>,
    rx: Receiver<BridgeCommand>,
    shared: Arc<Mutex<BridgeShared>>,
    config: BridgeConfig,
) {
    // Establish the frame subscription first (protocol session setup).
    let subscribe = SubscribeFramesCommandV1 {
        max_rate_hz: config.frame_rate_hz,
        frame_kind: FrameKindV1::Full,
    };
    let mut outputs = Vec::new();
    let reply = {
        let mut emit = |output: SourceOutput| outputs.push(output);
        source.apply_command(SimCommandV1::SubscribeFrames(subscribe), &mut emit)
    };
    match reply {
        Ok(SimReplyResultV1::FrameSubscription(subscription)) => {
            let config = source.world_configuration();
            {
                let mut state = lock(&shared);
                state.subscription = Some(subscription);
                state.world_config = config;
            }
            source.attach_subscription(subscription);
        }
        Ok(_) => {
            let err = sim_error(
                SimErrorCode::Internal,
                false,
                "subscribe frames returned an unexpected reply",
            );
            let mut state = lock(&shared);
            state.record_source_error(err);
            state.worker_stopped = true;
            return;
        }
        Err(error) => {
            let mut state = lock(&shared);
            state.record_source_error(error);
            state.worker_stopped = true;
            return;
        }
    }
    finish_outputs(&mut *source, &shared, outputs, true);

    let poll_rate_hz = source.poll_rate_hz(config.frame_rate_hz).max(1);
    let frame_interval = Duration::from_secs_f64(1.0 / f64::from(poll_rate_hz));
    let mut last_poll = Instant::now();
    let mut next_poll = last_poll;

    'worker: loop {
        let running = lock(&shared).state == SimState::Running;
        let command = if running {
            let now = Instant::now();
            if now >= next_poll {
                match rx.try_recv() {
                    Ok(command) => Some(command),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => break 'worker,
                }
            } else {
                match rx.recv_timeout(next_poll.saturating_duration_since(now)) {
                    Ok(command) => Some(command),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break 'worker,
                }
            }
        } else {
            match rx.recv() {
                Ok(command) => {
                    // Do not let a long pause count as elapsed simulation time.
                    last_poll = Instant::now();
                    next_poll = last_poll;
                    Some(command)
                }
                Err(_) => break 'worker,
            }
        };

        if let Some(command) = command {
            if !handle_worker_command(&mut *source, &shared, command, config.frame_rate_hz) {
                break 'worker;
            }
            loop {
                match rx.try_recv() {
                    Ok(command) => {
                        if !handle_worker_command(
                            &mut *source,
                            &shared,
                            command,
                            config.frame_rate_hz,
                        ) {
                            break 'worker;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => break 'worker,
                }
            }
        }

        let running = lock(&shared).state == SimState::Running;
        if running {
            let now = Instant::now();
            if now >= next_poll {
                let elapsed = now.saturating_duration_since(last_poll);
                last_poll = now;
                // Keep the poll phase aligned to the prior deadline instead of
                // `now + interval`: OS sleep overshoot would otherwise drift
                // below the host's 30 Hz publication rate and coalesce frames.
                next_poll += frame_interval;
                while next_poll <= now {
                    next_poll += frame_interval;
                }
                let mut outputs = Vec::new();
                {
                    let mut emit = |output: SourceOutput| outputs.push(output);
                    source.poll(elapsed, &mut emit);
                }
                finish_outputs(&mut *source, &shared, outputs, true);
            }
        } else {
            last_poll = Instant::now();
            next_poll = last_poll;
        }
    }

    let mut state = lock(&shared);
    state.worker_stopped = true;
    state.pending = PendingFlags::default();
}

// ---------------------------------------------------------------------------
// Public bridge handle
// ---------------------------------------------------------------------------

/// UI-facing handle to a bridge worker thread and its latest-frame slot.
pub struct SimBridge {
    pub(super) command_tx: Option<SyncSender<BridgeCommand>>,
    pub(super) shared: Arc<Mutex<BridgeShared>>,
    pub(super) worker: Option<JoinHandle<()>>,
    pub(super) source_label: &'static str,
    pub(super) next_query_id: AtomicU64,
    pub(super) next_v2_id: AtomicU64,
}

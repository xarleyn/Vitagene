use super::*;

impl HostCore {
    pub(super) fn handle_request(
        &mut self,
        request: SimRequestV1,
        reply_tx: SyncSender<SimReplyV1>,
    ) {
        if request.protocol_major != SIM_PROTOCOL_MAJOR_V1
            || request.protocol_minor != SIM_PROTOCOL_MINOR_V1
        {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::UnsupportedVersion,
                false,
                format!(
                    "unsupported protocol version {}.{}",
                    request.protocol_major, request.protocol_minor
                ),
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }

        if let Err(error) = self.take_rate_limit_slot() {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                error.code,
                error.retryable,
                error.detail,
            );
            let _ = reply_tx.try_send(reply);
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
            let _ = reply_tx.try_send(reply);
            return;
        }

        let key = (request.session_id, request.request_id);
        if let Some((cached_request, cached_reply)) = self.cache.get(&key) {
            if cached_request == &request {
                let _ = reply_tx.try_send(cached_reply.clone());
            } else {
                let reply = self.error_reply(
                    &request,
                    SimStatus::Rejected,
                    SimErrorCode::RequestIdConflict,
                    false,
                    "request_id was already used with a different payload or envelope",
                );
                let _ = reply_tx.try_send(reply);
            }
            return;
        }

        if request.world_id != self.world_id {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::NotFound,
                false,
                "unknown world_id",
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        if request.branch_id != self.branch_id || request.world_epoch != self.world_epoch {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::StaleEpoch,
                true,
                format!(
                    "stale branch/epoch (expected branch {}, epoch {})",
                    self.branch_id, self.world_epoch
                ),
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        if let Some(expected_revision) = request.expected_revision
            && expected_revision != self.revision
        {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::RevisionConflict,
                true,
                format!(
                    "expected_revision {expected_revision} does not match current revision {}",
                    self.revision
                ),
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        if let Some(expected_tick) = request.expected_tick
            && expected_tick != self.tick_u64()
        {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::StaleSnapshot,
                true,
                format!(
                    "expected_tick {expected_tick} does not match current tick {}",
                    self.tick_u64()
                ),
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }

        match request.message.clone() {
            SimRequestMessageV1::Command(command) => {
                self.handle_command(request, reply_tx, command);
            }
            SimRequestMessageV1::Query(query) => {
                self.begin_query_budget();
                let reply = match self.handle_query(query) {
                    Ok(result) => {
                        let mut reply = self.result_reply(&request, SimStatus::Completed, result);
                        reply.applied_at_tick = None;
                        reply
                    }
                    Err(error) => self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        error.code,
                        error.retryable,
                        error.detail,
                    ),
                };
                self.respond_now(&request, reply_tx, reply);
            }
        }
    }

    pub(super) fn validate_speed_command(cmd: &SetSpeedCommandV1) -> Result<(), SimErrorV1> {
        cmd.validate()
            .map_err(|err| invalid_payload(format!("invalid SetSpeed payload: {err}")))
    }

    pub(super) fn handle_command(
        &mut self,
        request: SimRequestV1,
        reply_tx: SyncSender<SimReplyV1>,
        command: SimCommandV1,
    ) {
        match command {
            SimCommandV1::Play => match self.state {
                SimState::Paused => {
                    let tick = self.tick_u64();
                    self.state = SimState::Running;
                    self.push_state_event(SimState::Running);
                    if self.subscription.is_some() {
                        self.publish_frame(SimState::Running);
                    }
                    let mut reply = self.result_reply(
                        &request,
                        SimStatus::Applied,
                        SimReplyResultV1::Control(self.control_state()),
                    );
                    reply.accepted_at_tick = Some(tick);
                    reply.applied_at_tick = Some(tick);
                    reply.effective_from_tick = Some(tick.saturating_add(1));
                    self.respond_now(&request, reply_tx, reply);
                }
                SimState::Running => {
                    let tick = self.tick_u64();
                    let mut reply = self.result_reply(
                        &request,
                        SimStatus::Completed,
                        SimReplyResultV1::Control(self.control_state()),
                    );
                    reply.accepted_at_tick = Some(tick);
                    self.respond_now(&request, reply_tx, reply);
                }
                SimState::Stepping | SimState::Restoring => {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::Busy,
                        true,
                        "cannot play while a transition is in progress",
                    );
                    self.respond_now(&request, reply_tx, reply);
                }
                SimState::Error => {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::RecoveryRequired,
                        false,
                        "play requires restoring a valid world first",
                    );
                    self.respond_now(&request, reply_tx, reply);
                }
            },
            SimCommandV1::Pause => match self.state {
                SimState::Running => {
                    let tick = self.tick_u64();
                    self.state = SimState::Paused;
                    self.push_state_event(SimState::Paused);
                    if self.subscription.is_some() {
                        self.publish_frame(SimState::Paused);
                    }
                    let mut reply = self.result_reply(
                        &request,
                        SimStatus::Applied,
                        SimReplyResultV1::Control(self.control_state()),
                    );
                    reply.accepted_at_tick = Some(tick);
                    reply.applied_at_tick = Some(tick);
                    reply.effective_from_tick = Some(tick);
                    self.respond_now(&request, reply_tx, reply);
                }
                SimState::Paused => {
                    let tick = self.tick_u64();
                    let mut reply = self.result_reply(
                        &request,
                        SimStatus::Completed,
                        SimReplyResultV1::Control(self.control_state()),
                    );
                    reply.accepted_at_tick = Some(tick);
                    self.respond_now(&request, reply_tx, reply);
                }
                SimState::Stepping | SimState::Restoring => {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::Busy,
                        true,
                        "cannot pause while a transition is in progress",
                    );
                    self.respond_now(&request, reply_tx, reply);
                }
                SimState::Error => {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::InvalidState,
                        false,
                        "cannot pause in error state",
                    );
                    self.respond_now(&request, reply_tx, reply);
                }
            },
            SimCommandV1::Step(cmd) => {
                if let Err(error) = cmd.validate() {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::InvalidPayload,
                        false,
                        format!("invalid Step payload: {error}"),
                    );
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                match self.state {
                    SimState::Paused => {
                        let accepted_tick = self.tick_u64();
                        self.state = SimState::Stepping;
                        self.pending_step = Some(PendingStep {
                            request,
                            reply: reply_tx,
                            requested: cmd.count,
                            completed: 0,
                            accepted_tick,
                            cancel: self.active_cancel.clone(),
                        });
                        self.push_state_event(SimState::Stepping);
                    }
                    SimState::Stepping | SimState::Restoring => {
                        let reply = self.error_reply(
                            &request,
                            SimStatus::Rejected,
                            SimErrorCode::Busy,
                            true,
                            "cannot step while a transition is in progress",
                        );
                        self.respond_now(&request, reply_tx, reply);
                    }
                    SimState::Running | SimState::Error => {
                        let reply = self.error_reply(
                            &request,
                            SimStatus::Rejected,
                            SimErrorCode::InvalidState,
                            false,
                            "step is only valid while paused",
                        );
                        self.respond_now(&request, reply_tx, reply);
                    }
                }
            }
            SimCommandV1::CancelStep => match self.state {
                SimState::Stepping => {
                    let Some(pending) = self.pending_step.take() else {
                        let reply = self.error_reply(
                            &request,
                            SimStatus::Rejected,
                            SimErrorCode::Internal,
                            false,
                            "stepping state has no pending Step request",
                        );
                        self.respond_now(&request, reply_tx, reply);
                        return;
                    };
                    let tick = self.tick_u64();
                    self.state = SimState::Paused;
                    self.push_state_event(SimState::Paused);
                    let (stop_reason, step_status) = if pending.completed < pending.requested {
                        (StepStopReasonV1::Cancelled, SimStatus::Cancelled)
                    } else {
                        (StepStopReasonV1::Completed, SimStatus::Completed)
                    };
                    let step_reply = self.build_step_reply(&pending, stop_reason, step_status);
                    self.cache_insert(&pending.request, &step_reply);
                    let _ = pending.reply.try_send(step_reply);
                    self.publish_frame(SimState::Paused);
                    let mut reply = self.result_reply(
                        &request,
                        SimStatus::Applied,
                        SimReplyResultV1::Control(self.control_state()),
                    );
                    reply.accepted_at_tick = Some(tick);
                    reply.applied_at_tick = Some(tick);
                    reply.effective_from_tick = Some(tick);
                    self.respond_now(&request, reply_tx, reply);
                }
                _ => {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::InvalidState,
                        false,
                        "cancel step requires the stepping state",
                    );
                    self.respond_now(&request, reply_tx, reply);
                }
            },
            SimCommandV1::SetSpeed(cmd) => {
                if let Err(error) = Self::validate_speed_command(&cmd) {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::InvalidPayload,
                        false,
                        error.detail,
                    );
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                match self.state {
                    SimState::Paused | SimState::Running | SimState::Stepping => {
                        let tick = self.tick_u64();
                        self.speed_numerator = cmd.numerator;
                        self.speed_denominator = cmd.denominator;
                        let mut reply = self.result_reply(
                            &request,
                            SimStatus::Applied,
                            SimReplyResultV1::Speed(SpeedResultV1 {
                                numerator: cmd.numerator,
                                denominator: cmd.denominator,
                            }),
                        );
                        reply.accepted_at_tick = Some(tick);
                        reply.applied_at_tick = Some(tick);
                        reply.effective_from_tick = Some(tick.saturating_add(1));
                        self.respond_now(&request, reply_tx, reply);
                    }
                    SimState::Restoring => {
                        let reply = self.error_reply(
                            &request,
                            SimStatus::Rejected,
                            SimErrorCode::Busy,
                            true,
                            "cannot change speed while restoring",
                        );
                        self.respond_now(&request, reply_tx, reply);
                    }
                    SimState::Error => {
                        let reply = self.error_reply(
                            &request,
                            SimStatus::Rejected,
                            SimErrorCode::InvalidState,
                            false,
                            "cannot change speed in error state",
                        );
                        self.respond_now(&request, reply_tx, reply);
                    }
                }
            }
            SimCommandV1::SubscribeFrames(cmd) => {
                if let Err(error) = cmd.validate() {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::InvalidPayload,
                        false,
                        format!("invalid SubscribeFrames payload: {error}"),
                    );
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                if cmd.frame_kind != FrameKindV1::Full {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::InvalidPayload,
                        false,
                        "v1 supports Full frame subscriptions only",
                    );
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                match self.state {
                    SimState::Paused | SimState::Running | SimState::Stepping => {
                        let tick = self.tick_u64();
                        let subscription = FrameSubscriptionV1 {
                            subscription_id: SubscriptionId(self.next_subscription_id),
                            frame_kind: cmd.frame_kind,
                            max_rate_hz: cmd.max_rate_hz,
                        };
                        self.next_subscription_id = self.next_subscription_id.saturating_add(1);
                        self.subscription = Some(subscription);
                        self.publish_frame(self.state);
                        let mut reply = self.result_reply(
                            &request,
                            SimStatus::Applied,
                            SimReplyResultV1::FrameSubscription(subscription),
                        );
                        reply.accepted_at_tick = Some(tick);
                        reply.applied_at_tick = Some(tick);
                        reply.effective_from_tick = Some(tick);
                        self.respond_now(&request, reply_tx, reply);
                    }
                    SimState::Restoring => {
                        let reply = self.error_reply(
                            &request,
                            SimStatus::Rejected,
                            SimErrorCode::Busy,
                            true,
                            "cannot subscribe frames while restoring",
                        );
                        self.respond_now(&request, reply_tx, reply);
                    }
                    SimState::Error => {
                        let reply = self.error_reply(
                            &request,
                            SimStatus::Rejected,
                            SimErrorCode::InvalidState,
                            false,
                            "cannot subscribe frames in error state",
                        );
                        self.respond_now(&request, reply_tx, reply);
                    }
                }
            }
            SimCommandV1::RequestKeyframe(cmd) => match self.state {
                SimState::Restoring => {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::Busy,
                        true,
                        "cannot request a keyframe while restoring",
                    );
                    self.respond_now(&request, reply_tx, reply);
                }
                SimState::Error => {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::InvalidState,
                        false,
                        "cannot request a keyframe in error state",
                    );
                    self.respond_now(&request, reply_tx, reply);
                }
                _ => match self.subscription {
                    Some(subscription) if subscription.subscription_id == cmd.subscription_id => {
                        let tick = self.tick_u64();
                        self.publish_frame(self.state);
                        let mut reply = self.result_reply(
                            &request,
                            SimStatus::Applied,
                            SimReplyResultV1::Keyframe(KeyframeResultV1 {
                                subscription_id: cmd.subscription_id,
                            }),
                        );
                        reply.accepted_at_tick = Some(tick);
                        reply.applied_at_tick = Some(tick);
                        reply.effective_from_tick = Some(tick);
                        self.respond_now(&request, reply_tx, reply);
                    }
                    _ => {
                        let reply = self.error_reply(
                            &request,
                            SimStatus::Rejected,
                            SimErrorCode::NotFound,
                            false,
                            "unknown frame subscription",
                        );
                        self.respond_now(&request, reply_tx, reply);
                    }
                },
            },
            SimCommandV1::Save(cmd) => self.handle_save_command(request, reply_tx, cmd),
            SimCommandV1::Restore(cmd) => self.handle_restore_command(request, reply_tx, cmd),
            SimCommandV1::Fork(cmd) => self.handle_fork_command(request, reply_tx, cmd),
            SimCommandV1::SubscribeTrace(cmd) => {
                if let Err(error) = cmd.validate() {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::InvalidPayload,
                        false,
                        format!("invalid SubscribeTrace payload: {error}"),
                    );
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                if let Err((status, code, retryable, detail)) = self.ensure_debug_state() {
                    let reply = self.error_reply(&request, status, code, retryable, detail);
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                let tick = self.tick_u64();
                let accounted = HostLimits::trace_ring_accounted_bytes(cmd.capacity);
                let existing_bytes: u64 = self
                    .trace_subscriptions
                    .values()
                    .map(|subscription| {
                        HostLimits::trace_ring_accounted_bytes(subscription.capacity)
                    })
                    .sum();
                if self.trace_subscriptions.len() >= self.limits.max_trace_subscriptions {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::QuotaExceeded,
                        false,
                        format!(
                            "trace subscription limit exceeded: max {} concurrent subscriptions",
                            self.limits.max_trace_subscriptions
                        ),
                    );
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                if existing_bytes.saturating_add(accounted) > self.limits.max_trace_ring_bytes {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::QuotaExceeded,
                        false,
                        format!(
                            "trace ring memory limit exceeded: {} + {} > {} accounted bytes",
                            existing_bytes, accounted, self.limits.max_trace_ring_bytes
                        ),
                    );
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                let subscription_id = SubscriptionId(self.next_subscription_id);
                self.next_subscription_id = self.next_subscription_id.saturating_add(1);
                let capacity = cmd.capacity;
                self.trace_subscriptions.insert(
                    subscription_id.as_u64(),
                    TraceSubscriptionState::new(subscription_id, cmd.filter, capacity),
                );
                self.sync_capture_plan();
                let mut reply = self.result_reply(
                    &request,
                    SimStatus::Applied,
                    SimReplyResultV1::TraceSubscription(TraceSubscriptionV1 {
                        subscription_id,
                        capacity,
                    }),
                );
                reply.accepted_at_tick = Some(tick);
                reply.applied_at_tick = Some(tick);
                reply.effective_from_tick = Some(tick.saturating_add(1));
                self.respond_now(&request, reply_tx, reply);
            }
            SimCommandV1::UnsubscribeTrace(cmd) => {
                if let Err((status, code, retryable, detail)) = self.ensure_debug_state() {
                    let reply = self.error_reply(&request, status, code, retryable, detail);
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                let tick = self.tick_u64();
                if self
                    .trace_subscriptions
                    .remove(&cmd.subscription_id.as_u64())
                    .is_none()
                {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::NotFound,
                        false,
                        "unknown trace subscription",
                    );
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                self.sync_capture_plan();
                let mut reply = self.empty_reply(&request, SimStatus::Completed);
                reply.accepted_at_tick = Some(tick);
                reply.applied_at_tick = Some(tick);
                reply.effective_from_tick = Some(tick);
                self.respond_now(&request, reply_tx, reply);
            }
            SimCommandV1::SetBreakpoint(cmd) => {
                if let Err((status, code, retryable, detail)) = self.ensure_debug_state() {
                    let reply = self.error_reply(&request, status, code, retryable, detail);
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                if self.breakpoints.len() >= self.limits.max_breakpoints {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::QuotaExceeded,
                        false,
                        format!(
                            "breakpoint limit exceeded: max {} breakpoints",
                            self.limits.max_breakpoints
                        ),
                    );
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                let tick = self.tick_u64();
                let breakpoint_id = BreakpointId(self.next_breakpoint_id);
                self.next_breakpoint_id = self.next_breakpoint_id.saturating_add(1);
                self.breakpoints.insert(
                    breakpoint_id.as_u64(),
                    BreakpointEntry {
                        id: breakpoint_id,
                        spec: cmd.spec,
                        enabled: cmd.enabled,
                    },
                );
                self.sync_capture_plan();
                let mut reply = self.result_reply(
                    &request,
                    SimStatus::Applied,
                    SimReplyResultV1::Breakpoint(BreakpointResultV1 { breakpoint_id }),
                );
                reply.accepted_at_tick = Some(tick);
                reply.applied_at_tick = Some(tick);
                reply.effective_from_tick = Some(tick.saturating_add(1));
                self.respond_now(&request, reply_tx, reply);
            }
            SimCommandV1::RemoveBreakpoint(cmd) => {
                if let Err((status, code, retryable, detail)) = self.ensure_debug_state() {
                    let reply = self.error_reply(&request, status, code, retryable, detail);
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                let tick = self.tick_u64();
                if self
                    .breakpoints
                    .remove(&cmd.breakpoint_id.as_u64())
                    .is_none()
                {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::NotFound,
                        false,
                        "unknown breakpoint id",
                    );
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                self.sync_capture_plan();
                let mut reply = self.empty_reply(&request, SimStatus::Completed);
                reply.accepted_at_tick = Some(tick);
                reply.applied_at_tick = Some(tick);
                reply.effective_from_tick = Some(tick);
                self.respond_now(&request, reply_tx, reply);
            }
        }
    }
}

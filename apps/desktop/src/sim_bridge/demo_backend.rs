#[allow(unused_imports)]
use super::*;

pub(super) fn v2_unavailable() -> V2BridgeError {
    V2BridgeError::Sim(sim_error(
        SimErrorCode::CheckpointUnavailable,
        false,
        "protocol v2 interventions require a repository-backed scheduler host",
    ))
}

pub(super) fn v2_query_unavailable() -> V2BridgeError {
    V2BridgeError::Sim(sim_error(
        SimErrorCode::CheckpointUnavailable,
        false,
        "protocol v2.1 queries require the scheduler host; this frame source does not support them",
    ))
}

// ---------------------------------------------------------------------------
// Synthetic demo backend
// ---------------------------------------------------------------------------

/// Deterministic synthetic backend implementing the protocol command subset
/// and emitting protocol [`SimFrameV1`] full frames from [`DemoWorld`].
///
/// `Play`/`Pause`/`Step`/`SetSpeed` behave like the protocol scheduling
/// subset: speed only scales how many synthetic ticks elapse per real second
/// (base 30 ticks/s × rational speed); frame content at a given tick is
/// deterministic and independent of speed.
pub struct DemoFrameBackend {
    pub(super) world: DemoWorld,
    pub(super) state: SimState,
    pub(super) tick: u64,
    pub(super) revision: u64,
    pub(super) speed_numerator: u32,
    pub(super) speed_denominator: u32,
    pub(super) next_frame_id: u64,
    pub(super) subscription: Option<FrameSubscriptionV1>,
    pub(super) tick_accumulator: f64,
}

impl DemoFrameBackend {
    /// Builds a paused demo backend with `cell_count` cells and speed `1/1`.
    pub fn new(cell_count: usize) -> Self {
        Self {
            world: DemoWorld::new(cell_count),
            state: SimState::Paused,
            tick: 0,
            revision: 0,
            speed_numerator: 1,
            speed_denominator: 1,
            next_frame_id: 1,
            subscription: None,
            tick_accumulator: 0.0,
        }
    }

    pub(super) fn build_next_frame(&mut self) -> SimFrameV1 {
        let frame_id = self.next_frame_id;
        self.next_frame_id += 1;
        self.world.build_frame(
            frame_id,
            self.tick,
            self.revision,
            self.state,
            self.speed_numerator,
            self.speed_denominator,
        )
    }

    pub(super) fn control_state(&self) -> ControlStateV1 {
        ControlStateV1 {
            state: self.state,
            tick: self.tick,
            speed_numerator: self.speed_numerator,
            speed_denominator: self.speed_denominator,
        }
    }
}

impl FrameSource for DemoFrameBackend {
    fn label(&self) -> &'static str {
        "SYNTHETIC DEMO"
    }

    fn apply_command(
        &mut self,
        command: SimCommandV1,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<SimReplyResultV1, SimErrorV1> {
        match command {
            SimCommandV1::SubscribeFrames(cmd) => {
                cmd.validate().map_err(|err| {
                    sim_error(SimErrorCode::InvalidPayload, false, err.to_string())
                })?;
                let subscription_id = self
                    .subscription
                    .map(|subscription| subscription.subscription_id)
                    .unwrap_or(SubscriptionId(1));
                let subscription = FrameSubscriptionV1 {
                    subscription_id,
                    frame_kind: FrameKindV1::Full,
                    max_rate_hz: cmd.max_rate_hz,
                };
                self.subscription = Some(subscription);
                emit(SourceOutput::Frame(self.build_next_frame()));
                Ok(SimReplyResultV1::FrameSubscription(subscription))
            }
            SimCommandV1::RequestKeyframe(cmd) => {
                let Some(subscription) = self.subscription else {
                    return Err(sim_error(
                        SimErrorCode::NotFound,
                        false,
                        "no active frame subscription",
                    ));
                };
                if subscription.subscription_id != cmd.subscription_id {
                    return Err(sim_error(
                        SimErrorCode::NotFound,
                        false,
                        "unknown frame subscription",
                    ));
                }
                emit(SourceOutput::Frame(self.build_next_frame()));
                Ok(SimReplyResultV1::Keyframe(KeyframeResultV1 {
                    subscription_id: cmd.subscription_id,
                }))
            }
            SimCommandV1::Play => match self.state {
                SimState::Paused | SimState::Running => {
                    self.state = SimState::Running;
                    self.tick_accumulator = 0.0;
                    Ok(SimReplyResultV1::Control(self.control_state()))
                }
                SimState::Stepping | SimState::Restoring => Err(sim_error(
                    SimErrorCode::Busy,
                    true,
                    "cannot play while a transition is in progress",
                )),
                SimState::Error => Err(sim_error(
                    SimErrorCode::RecoveryRequired,
                    false,
                    "play requires restoring a valid world first",
                )),
            },
            SimCommandV1::Pause => match self.state {
                SimState::Running | SimState::Paused => {
                    self.state = SimState::Paused;
                    self.tick_accumulator = 0.0;
                    Ok(SimReplyResultV1::Control(self.control_state()))
                }
                SimState::Stepping | SimState::Restoring => Err(sim_error(
                    SimErrorCode::Busy,
                    true,
                    "cannot pause while a transition is in progress",
                )),
                SimState::Error => Err(sim_error(
                    SimErrorCode::InvalidState,
                    false,
                    "cannot pause in error state",
                )),
            },
            SimCommandV1::Step(cmd) => {
                cmd.validate().map_err(|err| {
                    sim_error(SimErrorCode::InvalidPayload, false, err.to_string())
                })?;
                match self.state {
                    SimState::Paused => {
                        let count = u64::from(cmd.count);
                        self.state = SimState::Stepping;
                        self.tick += count;
                        self.revision += count;
                        self.state = SimState::Paused;
                        self.tick_accumulator = 0.0;
                        emit(SourceOutput::Frame(self.build_next_frame()));
                        Ok(SimReplyResultV1::Step(StepResultV1 {
                            requested_count: cmd.count,
                            completed_count: cmd.count,
                            stop_reason: StepStopReasonV1::Completed,
                            tick: self.tick,
                            state: self.state,
                        }))
                    }
                    SimState::Stepping | SimState::Restoring => Err(sim_error(
                        SimErrorCode::Busy,
                        true,
                        "cannot step while a transition is in progress",
                    )),
                    SimState::Running | SimState::Error => Err(sim_error(
                        SimErrorCode::InvalidState,
                        false,
                        "step is only valid while paused",
                    )),
                }
            }
            SimCommandV1::SetSpeed(cmd) => {
                cmd.validate().map_err(|err| {
                    sim_error(SimErrorCode::InvalidPayload, false, err.to_string())
                })?;
                match self.state {
                    SimState::Paused | SimState::Running | SimState::Stepping => {
                        self.speed_numerator = cmd.numerator;
                        self.speed_denominator = cmd.denominator;
                        Ok(SimReplyResultV1::Speed(SpeedResultV1 {
                            numerator: cmd.numerator,
                            denominator: cmd.denominator,
                        }))
                    }
                    SimState::Restoring => Err(sim_error(
                        SimErrorCode::Busy,
                        true,
                        "cannot change speed while restoring",
                    )),
                    SimState::Error => Err(sim_error(
                        SimErrorCode::InvalidState,
                        false,
                        "cannot change speed in error state",
                    )),
                }
            }
            other => Err(sim_error(
                SimErrorCode::InvalidState,
                false,
                format!(
                    "command {} is not supported by the synthetic demo backend",
                    other.id()
                ),
            )),
        }
    }

    fn poll(&mut self, elapsed: Duration, emit: &mut dyn FnMut(SourceOutput)) {
        if self.state != SimState::Running || self.subscription.is_none() {
            return;
        }
        if elapsed.is_zero() {
            return;
        }
        let seconds = elapsed.as_secs_f64().min(0.25);
        let ticks = seconds
            * f64::from(DEMO_TICK_HZ)
            * (f64::from(self.speed_numerator) / f64::from(self.speed_denominator));
        self.tick_accumulator += ticks;
        let whole = self.tick_accumulator.floor();
        if whole < 1.0 {
            return;
        }
        self.tick_accumulator -= whole;
        let advance = (whole as u64).min(MAX_DEMO_TICKS_PER_POLL);
        self.tick += advance;
        self.revision += advance;
        emit(SourceOutput::Frame(self.build_next_frame()));
    }

    fn attach_subscription(&mut self, subscription: FrameSubscriptionV1) {
        self.subscription = Some(subscription);
    }

    fn checkpoint_support(&self) -> CheckpointSupport {
        CheckpointSupport::Unavailable(
            "synthetic demo backend does not expose checkpoint persistence".to_owned(),
        )
    }
}

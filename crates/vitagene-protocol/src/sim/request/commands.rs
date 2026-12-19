use super::*;

// ---------------------------------------------------------------------------
// Command payloads
// ---------------------------------------------------------------------------

/// `Step { count }`: executes exactly `count` base ticks from `Paused` unless
/// stopped by breakpoint/cancel/error (`count` in `1..=1_000_000`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepCommandV1 {
    pub count: u32,
}

impl StepCommandV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !(1..=SIM_MAX_STEP_COUNT).contains(&self.count) {
            return Err(ProtocolError::InvalidPayload(format!(
                "step count {} out of range 1..={SIM_MAX_STEP_COUNT}",
                self.count
            )));
        }
        Ok(())
    }
}

/// `SetSpeed { numerator, denominator }`: changes only real-time scheduling,
/// never tick dt, phase order, budgets or RNG. Both fields must be non-zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetSpeedCommandV1 {
    pub numerator: u32,
    pub denominator: u32,
}

impl SetSpeedCommandV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.numerator == 0 || self.denominator == 0 {
            return Err(ProtocolError::InvalidPayload(
                "speed numerator and denominator must be non-zero".to_owned(),
            ));
        }
        Ok(())
    }
}

/// `Save { reason, label, pin }`: requests a checkpoint of the committed state
/// at the next tick boundary. `label`/`pin` are catalog metadata, not part of
/// the manifest or state hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveCommandV1 {
    pub reason: CheckpointReason,
    pub label: Option<String>,
    pub pin: bool,
}

impl SaveCommandV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_optional_non_empty_str(&self.label, SIM_MAX_LABEL_BYTES, "label")
    }
}

/// `Restore { checkpoint_id }`: atomically loads a checkpoint of the active
/// branch, bumps `world_epoch`, advances the monotonic session `revision` by
/// one for activation (never resetting it), and starts `Paused`.
/// A failed restore leaves the previous world valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestoreCommandV1 {
    pub checkpoint_id: CheckpointId,
}

/// `Fork { checkpoint_id, branch_name }`: creates a new branch at the given
/// checkpoint and activates it (branch switch bumps `world_epoch`, starts
/// `Paused`). The source branch is not modified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkCommandV1 {
    pub checkpoint_id: CheckpointId,
    pub branch_name: String,
}

impl ForkCommandV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_non_empty_str(&self.branch_name, SIM_MAX_BRANCH_NAME_BYTES, "branch_name")
    }
}

/// `SubscribeFrames { max_rate_hz, frame_kind }`: subscribes the session to
/// derived Full frames (`frame_kind` must be `Full`; rate in `1..=240`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubscribeFramesCommandV1 {
    pub max_rate_hz: u16,
    pub frame_kind: FrameKindV1,
}

impl SubscribeFramesCommandV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !(1..=SIM_MAX_FRAME_RATE_HZ).contains(&self.max_rate_hz) {
            return Err(ProtocolError::InvalidPayload(format!(
                "frame rate {} out of range 1..={SIM_MAX_FRAME_RATE_HZ}",
                self.max_rate_hz
            )));
        }
        Ok(())
    }
}

/// `RequestKeyframe { subscription_id }`: requests that the next frame
/// delivered on the subscription is a Full frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestKeyframeCommandV1 {
    pub subscription_id: SubscriptionId,
}

/// `SubscribeTrace { filter, capacity }`: trace filter with a per-subscription
/// ring buffer (`capacity` in `1..=262144`, default 16384).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscribeTraceCommandV1 {
    pub filter: TraceFilterV1,
    pub capacity: u32,
}

impl SubscribeTraceCommandV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.filter.validate()?;
        if !(1..=SIM_MAX_TRACE_RING_CAPACITY).contains(&self.capacity) {
            return Err(ProtocolError::InvalidPayload(format!(
                "trace capacity {} out of range 1..={SIM_MAX_TRACE_RING_CAPACITY}",
                self.capacity
            )));
        }
        Ok(())
    }
}

/// `UnsubscribeTrace { subscription_id }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnsubscribeTraceCommandV1 {
    pub subscription_id: SubscriptionId,
}

/// `SetBreakpoint { spec, enabled }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetBreakpointCommandV1 {
    pub spec: BreakpointSpecV1,
    pub enabled: bool,
}

/// `RemoveBreakpoint { breakpoint_id }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoveBreakpointCommandV1 {
    pub breakpoint_id: BreakpointId,
}

/// Typed command payload; the variant determines the wire `message_type`
/// ([`CommandId`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimCommandV1 {
    Play,
    Pause,
    Step(StepCommandV1),
    SetSpeed(SetSpeedCommandV1),
    CancelStep,
    Save(SaveCommandV1),
    Restore(RestoreCommandV1),
    Fork(ForkCommandV1),
    SubscribeFrames(SubscribeFramesCommandV1),
    RequestKeyframe(RequestKeyframeCommandV1),
    SubscribeTrace(SubscribeTraceCommandV1),
    UnsubscribeTrace(UnsubscribeTraceCommandV1),
    SetBreakpoint(SetBreakpointCommandV1),
    RemoveBreakpoint(RemoveBreakpointCommandV1),
}

impl SimCommandV1 {
    pub const fn id(&self) -> CommandId {
        match self {
            Self::Play => CommandId::Play,
            Self::Pause => CommandId::Pause,
            Self::Step(_) => CommandId::Step,
            Self::SetSpeed(_) => CommandId::SetSpeed,
            Self::CancelStep => CommandId::CancelStep,
            Self::Save(_) => CommandId::Save,
            Self::Restore(_) => CommandId::Restore,
            Self::Fork(_) => CommandId::Fork,
            Self::SubscribeFrames(_) => CommandId::SubscribeFrames,
            Self::RequestKeyframe(_) => CommandId::RequestKeyframe,
            Self::SubscribeTrace(_) => CommandId::SubscribeTrace,
            Self::UnsubscribeTrace(_) => CommandId::UnsubscribeTrace,
            Self::SetBreakpoint(_) => CommandId::SetBreakpoint,
            Self::RemoveBreakpoint(_) => CommandId::RemoveBreakpoint,
        }
    }

    pub(crate) fn encode_payload(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        match self {
            Self::Play | Self::Pause | Self::CancelStep => {}
            Self::Step(cmd) => {
                cmd.validate()?;
                enc.write_u32(cmd.count);
            }
            Self::SetSpeed(cmd) => {
                cmd.validate()?;
                enc.write_u32(cmd.numerator);
                enc.write_u32(cmd.denominator);
            }
            Self::Save(cmd) => {
                cmd.validate()?;
                enc.write_u16(cmd.reason.as_u16());
                write_option_string(enc, cmd.label.as_deref(), SIM_MAX_LABEL_BYTES, "label")?;
                enc.write_bool(cmd.pin);
            }
            Self::Restore(cmd) => {
                enc.write_digest(cmd.checkpoint_id.as_digest());
            }
            Self::Fork(cmd) => {
                cmd.validate()?;
                enc.write_digest(cmd.checkpoint_id.as_digest());
                enc.write_str_u32(&cmd.branch_name, SIM_MAX_BRANCH_NAME_BYTES, "branch_name")?;
            }
            Self::SubscribeFrames(cmd) => {
                cmd.validate()?;
                enc.write_u16(cmd.max_rate_hz);
                enc.write_u16(cmd.frame_kind.as_u16());
            }
            Self::RequestKeyframe(cmd) => {
                enc.write_u64(cmd.subscription_id.as_u64());
            }
            Self::SubscribeTrace(cmd) => {
                cmd.validate()?;
                cmd.filter.encode_into(enc)?;
                enc.write_u32(cmd.capacity);
            }
            Self::UnsubscribeTrace(cmd) => {
                enc.write_u64(cmd.subscription_id.as_u64());
            }
            Self::SetBreakpoint(cmd) => {
                cmd.spec.encode_into(enc);
                enc.write_bool(cmd.enabled);
            }
            Self::RemoveBreakpoint(cmd) => {
                enc.write_u64(cmd.breakpoint_id.as_u64());
            }
        }
        Ok(())
    }
}

pub(crate) fn decode_command_payload(
    dec: &mut Decoder<'_>,
    id: CommandId,
) -> Result<SimCommandV1, ProtocolError> {
    Ok(match id {
        CommandId::Play => SimCommandV1::Play,
        CommandId::Pause => SimCommandV1::Pause,
        CommandId::Step => {
            let cmd = StepCommandV1 {
                count: dec.read_u32()?,
            };
            cmd.validate()?;
            SimCommandV1::Step(cmd)
        }
        CommandId::SetSpeed => {
            let cmd = SetSpeedCommandV1 {
                numerator: dec.read_u32()?,
                denominator: dec.read_u32()?,
            };
            cmd.validate()?;
            SimCommandV1::SetSpeed(cmd)
        }
        CommandId::CancelStep => SimCommandV1::CancelStep,
        CommandId::Save => {
            let reason = CheckpointReason::from_u16(dec.read_u16()?)?;
            let label = read_option_string(dec, SIM_MAX_LABEL_BYTES, "label")?;
            let pin = dec.read_bool()?;
            let cmd = SaveCommandV1 { reason, label, pin };
            cmd.validate()?;
            SimCommandV1::Save(cmd)
        }
        CommandId::Restore => SimCommandV1::Restore(RestoreCommandV1 {
            checkpoint_id: read_checkpoint_id(dec)?,
        }),
        CommandId::Fork => {
            let checkpoint_id = read_checkpoint_id(dec)?;
            let branch_name = dec.read_string_u32(SIM_MAX_BRANCH_NAME_BYTES, "branch_name")?;
            let cmd = ForkCommandV1 {
                checkpoint_id,
                branch_name,
            };
            cmd.validate()?;
            SimCommandV1::Fork(cmd)
        }
        CommandId::SubscribeFrames => {
            let max_rate_hz = dec.read_u16()?;
            let frame_kind = FrameKindV1::from_u16(dec.read_u16()?)?;
            let cmd = SubscribeFramesCommandV1 {
                max_rate_hz,
                frame_kind,
            };
            cmd.validate()?;
            SimCommandV1::SubscribeFrames(cmd)
        }
        CommandId::RequestKeyframe => SimCommandV1::RequestKeyframe(RequestKeyframeCommandV1 {
            subscription_id: SubscriptionId(dec.read_u64()?),
        }),
        CommandId::SubscribeTrace => {
            let filter = TraceFilterV1::decode_from(dec)?;
            let capacity = dec.read_u32()?;
            let cmd = SubscribeTraceCommandV1 { filter, capacity };
            cmd.validate()?;
            SimCommandV1::SubscribeTrace(cmd)
        }
        CommandId::UnsubscribeTrace => SimCommandV1::UnsubscribeTrace(UnsubscribeTraceCommandV1 {
            subscription_id: SubscriptionId(dec.read_u64()?),
        }),
        CommandId::SetBreakpoint => {
            let spec = BreakpointSpecV1::decode_from(dec)?;
            let enabled = dec.read_bool()?;
            SimCommandV1::SetBreakpoint(SetBreakpointCommandV1 { spec, enabled })
        }
        CommandId::RemoveBreakpoint => SimCommandV1::RemoveBreakpoint(RemoveBreakpointCommandV1 {
            breakpoint_id: BreakpointId(dec.read_u64()?),
        }),
    })
}

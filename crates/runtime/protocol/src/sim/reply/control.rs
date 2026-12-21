use super::*;

// ---------------------------------------------------------------------------
// Gateway error and status results
// ---------------------------------------------------------------------------

/// Typed domain/gateway error carried by `Rejected`/`Failed` replies, job
/// failures, events and `SimulationError`. Codec failures use
/// [`ProtocolError`] instead; this type never carries codec errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimErrorV1 {
    pub code: SimErrorCode,
    pub retryable: bool,
    pub detail: String,
}

impl SimErrorV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.detail.len() > SIM_MAX_DETAIL_BYTES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "error.detail",
                actual: self.detail.len() as u64,
                limit: SIM_MAX_DETAIL_BYTES as u64,
            });
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.code.as_u16());
        enc.write_bool(self.retryable);
        enc.write_str_u32(&self.detail, SIM_MAX_DETAIL_BYTES, "error.detail")
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let code = SimErrorCode::from_u16(dec.read_u16()?)?;
        let retryable = dec.read_bool()?;
        let detail = dec.read_string_u32(SIM_MAX_DETAIL_BYTES, "error.detail")?;
        Ok(Self {
            code,
            retryable,
            detail,
        })
    }
}

/// Current simulation control state returned by `Play`/`Pause`/`CancelStep`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlStateV1 {
    pub state: SimState,
    pub tick: u64,
    pub speed_numerator: u32,
    pub speed_denominator: u32,
}

impl ControlStateV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.speed_numerator == 0 || self.speed_denominator == 0 {
            return Err(ProtocolError::InvalidPayload(
                "control state speed must be non-zero".to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.state.as_u16());
        enc.write_u64(self.tick);
        enc.write_u32(self.speed_numerator);
        enc.write_u32(self.speed_denominator);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            state: SimState::from_u16(dec.read_u16()?)?,
            tick: dec.read_u64()?,
            speed_numerator: dec.read_u32()?,
            speed_denominator: dec.read_u32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Result of `Step`: completed count, stop reason and state after stepping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepResultV1 {
    pub requested_count: u32,
    pub completed_count: u32,
    pub stop_reason: StepStopReasonV1,
    pub tick: u64,
    pub state: SimState,
}

impl StepResultV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !(1..=SIM_MAX_STEP_COUNT).contains(&self.requested_count) {
            return Err(ProtocolError::InvalidPayload(format!(
                "step requested_count {} out of range 1..={SIM_MAX_STEP_COUNT}",
                self.requested_count
            )));
        }
        if self.completed_count > self.requested_count {
            return Err(ProtocolError::InvalidPayload(
                "step completed_count exceeds requested_count".to_owned(),
            ));
        }
        match self.stop_reason {
            StepStopReasonV1::Completed => {
                if self.completed_count != self.requested_count {
                    return Err(ProtocolError::InvalidPayload(
                        "completed step must report completed_count == requested_count".to_owned(),
                    ));
                }
            }
            StepStopReasonV1::Breakpoint | StepStopReasonV1::Cancelled => {
                if self.completed_count >= self.requested_count {
                    return Err(ProtocolError::InvalidPayload(
                        "early-stopped step must report completed_count < requested_count"
                            .to_owned(),
                    ));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u32(self.requested_count);
        enc.write_u32(self.completed_count);
        enc.write_u16(self.stop_reason.as_u16());
        enc.write_u64(self.tick);
        enc.write_u16(self.state.as_u16());
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            requested_count: dec.read_u32()?,
            completed_count: dec.read_u32()?,
            stop_reason: StepStopReasonV1::from_u16(dec.read_u16()?)?,
            tick: dec.read_u64()?,
            state: SimState::from_u16(dec.read_u16()?)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Result of `SetSpeed`: the new real-time scheduling fraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeedResultV1 {
    pub numerator: u32,
    pub denominator: u32,
}

impl SpeedResultV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.numerator == 0 || self.denominator == 0 {
            return Err(ProtocolError::InvalidPayload(
                "speed numerator and denominator must be non-zero".to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u32(self.numerator);
        enc.write_u32(self.denominator);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            numerator: dec.read_u32()?,
            denominator: dec.read_u32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Result of a successful `Restore`: new `branch_id` and incremented
/// `world_epoch`, plus the restored tick/revision and source checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestoreResultV1 {
    pub checkpoint_id: CheckpointId,
    pub branch_id: BranchId,
    pub world_epoch: u64,
    pub tick: u64,
    pub revision: u64,
}

impl RestoreResultV1 {
    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_digest(self.checkpoint_id.as_digest());
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u64(self.world_epoch);
        enc.write_u64(self.tick);
        enc.write_u64(self.revision);
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            checkpoint_id: read_checkpoint_id(dec)?,
            branch_id: read_branch_id(dec)?,
            world_epoch: dec.read_u64()?,
            tick: dec.read_u64()?,
            revision: dec.read_u64()?,
        })
    }
}

/// Result of a successful `Fork`: newly created/activated branch, source
/// checkpoint and the new `world_epoch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForkResultV1 {
    pub checkpoint_id: CheckpointId,
    pub branch_id: BranchId,
    pub world_epoch: u64,
    pub tick: u64,
    pub revision: u64,
}

impl ForkResultV1 {
    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_digest(self.checkpoint_id.as_digest());
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u64(self.world_epoch);
        enc.write_u64(self.tick);
        enc.write_u64(self.revision);
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            checkpoint_id: read_checkpoint_id(dec)?,
            branch_id: read_branch_id(dec)?,
            world_epoch: dec.read_u64()?,
            tick: dec.read_u64()?,
            revision: dec.read_u64()?,
        })
    }
}

/// Result of `SubscribeFrames`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameSubscriptionV1 {
    pub subscription_id: SubscriptionId,
    pub frame_kind: FrameKindV1,
    pub max_rate_hz: u16,
}

impl FrameSubscriptionV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !(1..=SIM_MAX_FRAME_RATE_HZ).contains(&self.max_rate_hz) {
            return Err(ProtocolError::InvalidPayload(format!(
                "frame rate {} out of range 1..={SIM_MAX_FRAME_RATE_HZ}",
                self.max_rate_hz
            )));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.subscription_id.as_u64());
        enc.write_u16(self.frame_kind.as_u16());
        enc.write_u16(self.max_rate_hz);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            subscription_id: SubscriptionId(dec.read_u64()?),
            frame_kind: FrameKindV1::from_u16(dec.read_u16()?)?,
            max_rate_hz: dec.read_u16()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Result of `RequestKeyframe`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyframeResultV1 {
    pub subscription_id: SubscriptionId,
}

impl KeyframeResultV1 {
    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u64(self.subscription_id.as_u64());
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            subscription_id: SubscriptionId(dec.read_u64()?),
        })
    }
}

/// Result of `SubscribeTrace`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraceSubscriptionV1 {
    pub subscription_id: SubscriptionId,
    pub capacity: u32,
}

impl TraceSubscriptionV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !(1..=SIM_MAX_TRACE_RING_CAPACITY).contains(&self.capacity) {
            return Err(ProtocolError::InvalidPayload(format!(
                "trace capacity {} out of range 1..={SIM_MAX_TRACE_RING_CAPACITY}",
                self.capacity
            )));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.subscription_id.as_u64());
        enc.write_u32(self.capacity);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            subscription_id: SubscriptionId(dec.read_u64()?),
            capacity: dec.read_u32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Result of `SetBreakpoint`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BreakpointResultV1 {
    pub breakpoint_id: BreakpointId,
}

impl BreakpointResultV1 {
    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u64(self.breakpoint_id.as_u64());
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            breakpoint_id: BreakpointId(dec.read_u64()?),
        })
    }
}

/// Unified asynchronous save job status (`queued`/`writing`/`committed`/
/// `failed`), returned by `Save` and `GetJob` and reflected in checkpoint
/// events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobStatusV1 {
    pub job_id: JobId,
    pub state: JobStateV1,
    pub capture_tick: Option<u64>,
    pub checkpoint_id: Option<CheckpointId>,
    pub error: Option<SimErrorV1>,
}

impl JobStatusV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self.state {
            JobStateV1::Committed => {
                if self.checkpoint_id.is_none() {
                    return Err(ProtocolError::InvalidPayload(
                        "committed job requires checkpoint_id".to_owned(),
                    ));
                }
                if self.error.is_some() {
                    return Err(ProtocolError::InvalidPayload(
                        "committed job must not carry error".to_owned(),
                    ));
                }
            }
            JobStateV1::Failed => {
                if self.error.is_none() {
                    return Err(ProtocolError::InvalidPayload(
                        "failed job requires error".to_owned(),
                    ));
                }
                if self.checkpoint_id.is_some() {
                    return Err(ProtocolError::InvalidPayload(
                        "failed job must not carry checkpoint_id".to_owned(),
                    ));
                }
            }
            JobStateV1::Queued | JobStateV1::Writing => {
                if self.checkpoint_id.is_some() {
                    return Err(ProtocolError::InvalidPayload(
                        "in-progress job must not carry checkpoint_id".to_owned(),
                    ));
                }
                if self.error.is_some() {
                    return Err(ProtocolError::InvalidPayload(
                        "in-progress job must not carry error".to_owned(),
                    ));
                }
            }
        }
        if let Some(error) = &self.error {
            error.validate()?;
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.job_id.as_u64());
        enc.write_u16(self.state.as_u16());
        write_option_u64(enc, self.capture_tick);
        write_option_checkpoint(enc, self.checkpoint_id);
        match &self.error {
            Some(error) => {
                enc.write_option_tag(true);
                error.encode_into(enc)?;
            }
            None => enc.write_option_tag(false),
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let job_id = JobId(dec.read_u64()?);
        let state = JobStateV1::from_u16(dec.read_u16()?)?;
        let capture_tick = read_option_u64(dec)?;
        let checkpoint_id = read_option_checkpoint(dec)?;
        let error = if dec.read_option_tag()? {
            Some(SimErrorV1::decode_from(dec)?)
        } else {
            None
        };
        let value = Self {
            job_id,
            state,
            capture_tick,
            checkpoint_id,
            error,
        };
        value.validate()?;
        Ok(value)
    }
}

use super::*;

// ---------------------------------------------------------------------------
// Typed reply result
// ---------------------------------------------------------------------------

/// Typed successful result payload. The variant must be compatible with the
/// reply `message_type` (see [`SimReplyResultV1::is_compatible_with`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimReplyResultV1 {
    Control(ControlStateV1),
    Step(StepResultV1),
    Speed(SpeedResultV1),
    Job(JobStatusV1),
    Restore(RestoreResultV1),
    Fork(ForkResultV1),
    FrameSubscription(FrameSubscriptionV1),
    Keyframe(KeyframeResultV1),
    TraceSubscription(TraceSubscriptionV1),
    Breakpoint(BreakpointResultV1),
    WorldSummary(WorldSummaryV1),
    Cell(CellDetailsV1),
    Cells(CellPageResultV1),
    Genome(GenomeResultV1),
    Disassembly(DisassemblyResultV1),
    Checkpoints(CheckpointListV1),
    Checkpoint(Box<CheckpointSummaryV1>),
    Capabilities(CapabilitiesV1),
    TracePage(TracePageV1),
}

impl SimReplyResultV1 {
    /// Whether this result variant may answer a request with `message_type`.
    pub fn is_compatible_with(&self, message_type: u16) -> bool {
        match self {
            Self::Control(_) => matches!(
                CommandId::from_u16(message_type),
                Ok(CommandId::Play | CommandId::Pause | CommandId::CancelStep)
            ),
            Self::Step(_) => message_type == CommandId::Step.as_u16(),
            Self::Speed(_) => message_type == CommandId::SetSpeed.as_u16(),
            Self::Job(_) => {
                message_type == CommandId::Save.as_u16() || message_type == QueryId::GetJob.as_u16()
            }
            Self::Restore(_) => message_type == CommandId::Restore.as_u16(),
            Self::Fork(_) => message_type == CommandId::Fork.as_u16(),
            Self::FrameSubscription(_) => message_type == CommandId::SubscribeFrames.as_u16(),
            Self::Keyframe(_) => message_type == CommandId::RequestKeyframe.as_u16(),
            Self::TraceSubscription(_) => message_type == CommandId::SubscribeTrace.as_u16(),
            Self::Breakpoint(_) => message_type == CommandId::SetBreakpoint.as_u16(),
            Self::WorldSummary(_) => message_type == QueryId::GetWorldSummary.as_u16(),
            Self::Cell(_) => message_type == QueryId::GetCell.as_u16(),
            Self::Cells(_) => message_type == QueryId::GetCells.as_u16(),
            Self::Genome(_) => message_type == QueryId::GetGenome.as_u16(),
            Self::Disassembly(_) => message_type == QueryId::DisassembleGenome.as_u16(),
            Self::Checkpoints(_) => message_type == QueryId::GetCheckpoints.as_u16(),
            Self::Checkpoint(_) => message_type == QueryId::GetCheckpoint.as_u16(),
            Self::Capabilities(_) => message_type == QueryId::GetCapabilities.as_u16(),
            Self::TracePage(_) => message_type == QueryId::GetTrace.as_u16(),
        }
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        match self {
            Self::Control(v) => v.encode_into(enc),
            Self::Step(v) => v.encode_into(enc),
            Self::Speed(v) => v.encode_into(enc),
            Self::Job(v) => v.encode_into(enc),
            Self::Restore(v) => {
                v.encode_into(enc);
                Ok(())
            }
            Self::Fork(v) => {
                v.encode_into(enc);
                Ok(())
            }
            Self::FrameSubscription(v) => v.encode_into(enc),
            Self::Keyframe(v) => {
                v.encode_into(enc);
                Ok(())
            }
            Self::TraceSubscription(v) => v.encode_into(enc),
            Self::Breakpoint(v) => {
                v.encode_into(enc);
                Ok(())
            }
            Self::WorldSummary(v) => v.encode_into(enc),
            Self::Cell(v) => v.encode_into(enc),
            Self::Cells(v) => v.encode_into(enc),
            Self::Genome(v) => v.encode_into(enc),
            Self::Disassembly(v) => v.encode_into(enc),
            Self::Checkpoints(v) => v.encode_into(enc),
            Self::Checkpoint(v) => v.encode_into(enc),
            Self::Capabilities(v) => v.encode_into(enc),
            Self::TracePage(v) => v.encode_into(enc),
        }
    }

    pub(crate) fn decode_for(
        dec: &mut Decoder<'_>,
        message_type: u16,
    ) -> Result<Self, ProtocolError> {
        if let Ok(id) = CommandId::from_u16(message_type) {
            return match id {
                CommandId::Play | CommandId::Pause | CommandId::CancelStep => {
                    Ok(Self::Control(ControlStateV1::decode_from(dec)?))
                }
                CommandId::Step => Ok(Self::Step(StepResultV1::decode_from(dec)?)),
                CommandId::SetSpeed => Ok(Self::Speed(SpeedResultV1::decode_from(dec)?)),
                CommandId::Save => Ok(Self::Job(JobStatusV1::decode_from(dec)?)),
                CommandId::Restore => Ok(Self::Restore(RestoreResultV1::decode_from(dec)?)),
                CommandId::Fork => Ok(Self::Fork(ForkResultV1::decode_from(dec)?)),
                CommandId::SubscribeFrames => Ok(Self::FrameSubscription(
                    FrameSubscriptionV1::decode_from(dec)?,
                )),
                CommandId::RequestKeyframe => {
                    Ok(Self::Keyframe(KeyframeResultV1::decode_from(dec)?))
                }
                CommandId::SubscribeTrace => Ok(Self::TraceSubscription(
                    TraceSubscriptionV1::decode_from(dec)?,
                )),
                CommandId::SetBreakpoint => {
                    Ok(Self::Breakpoint(BreakpointResultV1::decode_from(dec)?))
                }
                CommandId::UnsubscribeTrace | CommandId::RemoveBreakpoint => {
                    Err(ProtocolError::InvalidPayload(format!(
                        "no result payload defined for message_type 0x{message_type:04x}"
                    )))
                }
            };
        }
        if let Ok(id) = QueryId::from_u16(message_type) {
            return match id {
                QueryId::GetWorldSummary => {
                    Ok(Self::WorldSummary(WorldSummaryV1::decode_from(dec)?))
                }
                QueryId::GetCell => Ok(Self::Cell(CellDetailsV1::decode_from(dec)?)),
                QueryId::GetCells => Ok(Self::Cells(CellPageResultV1::decode_from(dec)?)),
                QueryId::GetGenome => Ok(Self::Genome(GenomeResultV1::decode_from(dec)?)),
                QueryId::DisassembleGenome => {
                    Ok(Self::Disassembly(DisassemblyResultV1::decode_from(dec)?))
                }
                QueryId::GetCheckpoints => {
                    Ok(Self::Checkpoints(CheckpointListV1::decode_from(dec)?))
                }
                QueryId::GetCheckpoint => Ok(Self::Checkpoint(Box::new(
                    CheckpointSummaryV1::decode_from(dec)?,
                ))),
                QueryId::GetJob => Ok(Self::Job(JobStatusV1::decode_from(dec)?)),
                QueryId::GetCapabilities => {
                    Ok(Self::Capabilities(CapabilitiesV1::decode_from(dec)?))
                }
                QueryId::GetTrace => Ok(Self::TracePage(TracePageV1::decode_from(dec)?)),
            };
        }
        Err(ProtocolError::UnknownMessageType(message_type))
    }
}

/// Reply body: empty success, typed result or typed error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimReplyBodyV1 {
    Empty,
    Result(SimReplyResultV1),
    Error(SimErrorV1),
}

/// Simulation Gateway reply envelope v1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimReplyV1 {
    pub request_id: u128,
    pub message_type: u16,
    pub world_epoch: u64,
    pub branch_id: BranchId,
    pub revision: u64,
    pub status: SimStatus,
    pub accepted_at_tick: Option<u64>,
    pub applied_at_tick: Option<u64>,
    pub effective_from_tick: Option<u64>,
    pub body: SimReplyBodyV1,
}

impl SimReplyV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !is_known_message_type(self.message_type) {
            return Err(ProtocolError::UnknownMessageType(self.message_type));
        }
        match (&self.status, &self.body) {
            (SimStatus::Rejected | SimStatus::Failed, SimReplyBodyV1::Error(error)) => {
                error.validate()?;
            }
            (SimStatus::Rejected | SimStatus::Failed, _) => {
                return Err(ProtocolError::InvalidPayload(
                    "Rejected/Failed reply must carry an error body".to_owned(),
                ));
            }
            (_, SimReplyBodyV1::Error(_)) => {
                return Err(ProtocolError::InvalidPayload(
                    "error body requires Rejected or Failed status".to_owned(),
                ));
            }
            (_, SimReplyBodyV1::Result(result)) => {
                if !result.is_compatible_with(self.message_type) {
                    return Err(ProtocolError::InvalidPayload(format!(
                        "reply result is not compatible with message_type 0x{:04x}",
                        self.message_type
                    )));
                }
            }
            (_, SimReplyBodyV1::Empty) => {}
        }
        Ok(())
    }

    /// Canonical reply body bytes (without top-level `SimMessageV1` framing).
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(128);
        self.encode_into(&mut enc)?;
        Ok(enc.into_bytes())
    }

    /// Decode standalone reply body bytes; trailing bytes are rejected.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let value = Self::decode_from(&mut dec)?;
        dec.finish()?;
        Ok(value)
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u128(self.request_id);
        enc.write_u16(self.message_type);
        enc.write_u64(self.world_epoch);
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u64(self.revision);
        enc.write_u16(self.status.as_u16());
        write_option_u64(enc, self.accepted_at_tick);
        write_option_u64(enc, self.applied_at_tick);
        write_option_u64(enc, self.effective_from_tick);
        match &self.body {
            SimReplyBodyV1::Empty => enc.write_u8(0),
            SimReplyBodyV1::Result(result) => {
                enc.write_u8(1);
                result.encode_into(enc)?;
            }
            SimReplyBodyV1::Error(error) => {
                enc.write_u8(2);
                error.encode_into(enc)?;
            }
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let request_id = dec.read_u128()?;
        let message_type = dec.read_u16()?;
        if !is_known_message_type(message_type) {
            return Err(ProtocolError::UnknownMessageType(message_type));
        }
        let world_epoch = dec.read_u64()?;
        let branch_id = read_branch_id(dec)?;
        let revision = dec.read_u64()?;
        let status = SimStatus::from_u16(dec.read_u16()?)?;
        let accepted_at_tick = read_option_u64(dec)?;
        let applied_at_tick = read_option_u64(dec)?;
        let effective_from_tick = read_option_u64(dec)?;
        let body_tag = dec.read_u8()?;
        let body = match body_tag {
            0 => SimReplyBodyV1::Empty,
            1 => SimReplyBodyV1::Result(SimReplyResultV1::decode_for(dec, message_type)?),
            2 => SimReplyBodyV1::Error(SimErrorV1::decode_from(dec)?),
            other => {
                return Err(ProtocolError::InvalidEnumValue {
                    name: "SimReplyBodyTag",
                    value: other as u64,
                });
            }
        };
        let value = Self {
            request_id,
            message_type,
            world_epoch,
            branch_id,
            revision,
            status,
            accepted_at_tick,
            applied_at_tick,
            effective_from_tick,
            body,
        };
        value.validate()?;
        Ok(value)
    }
}

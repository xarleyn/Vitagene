use super::*;

// ---------------------------------------------------------------------------
// Request / reply envelopes and top-level framing
// ---------------------------------------------------------------------------

/// Typed v2 request payload; the variant determines the wire `request_type`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimV2RequestPayloadV1 {
    Propose(Box<ProposeInterventionV1>),
    Approve(Box<ApproveProposalV1>),
    Execute(Box<InterventionExecuteV1>),
}

impl SimV2RequestPayloadV1 {
    pub const fn request_type(&self) -> SimV2RequestType {
        match self {
            Self::Propose(_) => SimV2RequestType::ProposeIntervention,
            Self::Approve(_) => SimV2RequestType::ApproveProposal,
            Self::Execute(_) => SimV2RequestType::ExecuteIntervention,
        }
    }

    /// Preconditions carried by the payload, if this request type has them.
    pub fn preconditions(&self) -> Option<&PreconditionsV1> {
        match self {
            Self::Propose(propose) => Some(&propose.preconditions),
            Self::Approve(_) => None,
            Self::Execute(execute) => Some(&execute.expected),
        }
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            Self::Propose(propose) => propose.validate(),
            Self::Approve(approve) => approve.validate(),
            Self::Execute(execute) => execute.validate(),
        }
    }

    pub(crate) fn encode_payload(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        match self {
            Self::Propose(propose) => propose.encode_into(enc),
            Self::Approve(approve) => approve.encode_into(enc),
            Self::Execute(execute) => execute.encode_into(enc),
        }
    }

    pub(crate) fn decode_payload(
        dec: &mut Decoder<'_>,
        request_type: SimV2RequestType,
    ) -> Result<Self, ProtocolError> {
        match request_type {
            SimV2RequestType::ProposeIntervention => Ok(Self::Propose(Box::new(
                ProposeInterventionV1::decode_from(dec)?,
            ))),
            SimV2RequestType::ApproveProposal => Ok(Self::Approve(Box::new(
                ApproveProposalV1::decode_from(dec)?,
            ))),
            SimV2RequestType::ExecuteIntervention => Ok(Self::Execute(Box::new(
                InterventionExecuteV1::decode_from(dec)?,
            ))),
        }
    }
}

/// Simulation Gateway v2 extension request envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimV2Request {
    pub protocol_major: u16,
    pub protocol_minor: u16,
    pub request_id: u128,
    pub session_id: u128,
    pub claimed_actor: ActorId,
    pub skill: Option<SkillRefV1>,
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub world_epoch: u64,
    pub revision: u64,
    pub payload: SimV2RequestPayloadV1,
}

impl SimV2Request {
    /// Wire `request_type` derived from the typed payload.
    pub const fn message_type(&self) -> u16 {
        self.payload.request_type().as_u16()
    }

    /// Validate versions, payload invariants and envelope/precondition
    /// world/branch/epoch binding.
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.protocol_major != SIM_V2_PROTOCOL_MAJOR
            || self.protocol_minor != SIM_V2_PROTOCOL_MINOR
        {
            return Err(ProtocolError::UnsupportedProtocolVersion {
                major: self.protocol_major,
                minor: self.protocol_minor,
            });
        }
        self.claimed_actor.validate()?;
        if let Some(skill) = &self.skill {
            skill.validate()?;
        }
        self.payload.validate()?;
        if let Some(preconditions) = self.payload.preconditions()
            && (preconditions.world_id != self.world_id
                || preconditions.branch_id != self.branch_id
                || preconditions.world_epoch != self.world_epoch)
        {
            return Err(ProtocolError::InvalidPayload(
                "request envelope world/branch/epoch must match payload preconditions".to_owned(),
            ));
        }
        Ok(())
    }

    /// Canonical request body bytes (without top-level [`SimV2Message`]
    /// framing).
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(192);
        self.encode_into(&mut enc)?;
        Ok(enc.into_bytes())
    }

    /// Decode standalone request body bytes; trailing bytes are rejected.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let value = Self::decode_from(&mut dec)?;
        dec.finish()?;
        Ok(value)
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.protocol_major);
        enc.write_u16(self.protocol_minor);
        enc.write_u128(self.request_id);
        enc.write_u128(self.session_id);
        self.claimed_actor.encode_into(enc)?;
        match &self.skill {
            Some(skill) => {
                enc.write_option_tag(true);
                skill.encode_into(enc)?;
            }
            None => enc.write_option_tag(false),
        }
        enc.write_raw(self.world_id.as_bytes());
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u64(self.world_epoch);
        enc.write_u64(self.revision);
        let request_type = self.payload.request_type();
        enc.write_u16(request_type.as_u16());
        self.payload.encode_payload(enc)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let protocol_major = dec.read_u16()?;
        let protocol_minor = dec.read_u16()?;
        if protocol_major != SIM_V2_PROTOCOL_MAJOR || protocol_minor != SIM_V2_PROTOCOL_MINOR {
            return Err(ProtocolError::UnsupportedProtocolVersion {
                major: protocol_major,
                minor: protocol_minor,
            });
        }
        let request_id = dec.read_u128()?;
        let session_id = dec.read_u128()?;
        let claimed_actor = ActorId::decode_from(dec)?;
        let skill = if dec.read_option_tag()? {
            Some(SkillRefV1::decode_from(dec)?)
        } else {
            None
        };
        let world_id = read_world_id(dec)?;
        let branch_id = read_branch_id(dec)?;
        let world_epoch = dec.read_u64()?;
        let revision = dec.read_u64()?;
        let request_type_raw = dec.read_u16()?;
        let request_type = SimV2RequestType::from_u16(request_type_raw)
            .map_err(|_| ProtocolError::UnknownMessageType(request_type_raw))?;
        let payload = SimV2RequestPayloadV1::decode_payload(dec, request_type)?;
        let value = Self {
            protocol_major,
            protocol_minor,
            request_id,
            session_id,
            claimed_actor,
            skill,
            world_id,
            branch_id,
            world_epoch,
            revision,
            payload,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Typed v2 reply result; compatible with the echoed request type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimV2ReplyResultV1 {
    ProposalReceipt(Box<ProposalReceiptV1>),
    Approval(Box<ApprovalV1>),
    InterventionApplied(Box<InterventionAppliedV1>),
}

impl SimV2ReplyResultV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            Self::ProposalReceipt(receipt) => receipt.proposal.validate(),
            Self::Approval(approval) => approval.validate(),
            Self::InterventionApplied(applied) => applied.validate(),
        }
    }

    pub fn is_compatible_with(&self, message_type: u16) -> bool {
        match self {
            Self::ProposalReceipt(_) => {
                message_type == SimV2RequestType::ProposeIntervention.as_u16()
            }
            Self::Approval(_) => message_type == SimV2RequestType::ApproveProposal.as_u16(),
            Self::InterventionApplied(_) => {
                message_type == SimV2RequestType::ExecuteIntervention.as_u16()
            }
        }
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        match self {
            Self::ProposalReceipt(receipt) => {
                enc.write_u8(1);
                receipt.encode_into(enc)
            }
            Self::Approval(approval) => {
                enc.write_u8(2);
                approval.encode_into(enc)
            }
            Self::InterventionApplied(applied) => {
                enc.write_u8(3);
                applied.encode_into(enc)
            }
        }
    }

    pub(crate) fn decode_from(
        dec: &mut Decoder<'_>,
        message_type: u16,
    ) -> Result<Self, ProtocolError> {
        let tag = dec.read_u8()?;
        let result = match tag {
            1 => Self::ProposalReceipt(Box::new(ProposalReceiptV1::decode_from(dec)?)),
            2 => Self::Approval(Box::new(ApprovalV1::decode_from(dec)?)),
            3 => Self::InterventionApplied(Box::new(InterventionAppliedV1::decode_from(dec)?)),
            other => {
                return Err(ProtocolError::InvalidEnumValue {
                    name: "SimV2ReplyResultV1",
                    value: other as u64,
                });
            }
        };
        if !result.is_compatible_with(message_type) {
            return Err(ProtocolError::InvalidPayload(format!(
                "reply result is not compatible with message_type 0x{message_type:04x}"
            )));
        }
        result.validate()?;
        Ok(result)
    }
}

/// Reply body: empty success, typed result or typed error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimV2ReplyBodyV1 {
    Empty,
    Result(SimV2ReplyResultV1),
    Error(SimV2ErrorV1),
}

/// Simulation Gateway v2 extension reply envelope (mirrors v1 status/tick
/// correlation while carrying v2 result and error types).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimV2Reply {
    pub request_id: u128,
    pub message_type: u16,
    pub world_epoch: u64,
    pub branch_id: BranchId,
    pub revision: u64,
    pub status: SimStatus,
    pub accepted_at_tick: Option<u64>,
    pub applied_at_tick: Option<u64>,
    pub effective_from_tick: Option<u64>,
    pub body: SimV2ReplyBodyV1,
}

fn is_known_v2_request_type(value: u16) -> bool {
    SimV2RequestType::from_u16(value).is_ok()
}

impl SimV2Reply {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !is_known_v2_request_type(self.message_type) {
            return Err(ProtocolError::UnknownMessageType(self.message_type));
        }
        match (&self.status, &self.body) {
            (SimStatus::Rejected | SimStatus::Failed, SimV2ReplyBodyV1::Error(error)) => {
                error.validate()?;
            }
            (SimStatus::Rejected | SimStatus::Failed, _) => {
                return Err(ProtocolError::InvalidPayload(
                    "Rejected/Failed reply must carry an error body".to_owned(),
                ));
            }
            (_, SimV2ReplyBodyV1::Error(_)) => {
                return Err(ProtocolError::InvalidPayload(
                    "error body requires Rejected or Failed status".to_owned(),
                ));
            }
            (_, SimV2ReplyBodyV1::Result(result)) => {
                if !result.is_compatible_with(self.message_type) {
                    return Err(ProtocolError::InvalidPayload(format!(
                        "reply result is not compatible with message_type 0x{:04x}",
                        self.message_type
                    )));
                }
                result.validate()?;
            }
            (_, SimV2ReplyBodyV1::Empty) => {}
        }
        Ok(())
    }

    /// Canonical reply body bytes (without top-level [`SimV2Message`]
    /// framing).
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(160);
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
            SimV2ReplyBodyV1::Empty => enc.write_u8(0),
            SimV2ReplyBodyV1::Result(result) => {
                enc.write_u8(1);
                result.encode_into(enc)?;
            }
            SimV2ReplyBodyV1::Error(error) => {
                enc.write_u8(2);
                error.encode_into(enc)?;
            }
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let request_id = dec.read_u128()?;
        let message_type = dec.read_u16()?;
        if !is_known_v2_request_type(message_type) {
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
            0 => SimV2ReplyBodyV1::Empty,
            1 => SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::decode_from(dec, message_type)?),
            2 => SimV2ReplyBodyV1::Error(SimV2ErrorV1::decode_from(dec)?),
            other => {
                return Err(ProtocolError::InvalidEnumValue {
                    name: "SimV2ReplyBodyTag",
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

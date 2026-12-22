use super::*;

// ---------------------------------------------------------------------------
// Request / reply envelopes and top-level framing
// ---------------------------------------------------------------------------

/// v2 query request envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimV2QueryRequest {
    pub protocol_major: u16,
    pub protocol_minor: u16,
    pub request_id: u128,
    pub session_id: u128,
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub world_epoch: u64,
    pub revision: u64,
    pub payload: SimV2QueryPayloadV1,
}

impl SimV2QueryRequest {
    /// Wire `query_id` derived from the typed payload.
    pub const fn message_type(&self) -> u16 {
        self.payload.query_id().as_u16()
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.protocol_major != SIM_V2_QUERY_PROTOCOL_MAJOR
            || self.protocol_minor != self.payload.query_id().protocol_minor()
        {
            return Err(ProtocolError::UnsupportedProtocolVersion {
                major: self.protocol_major,
                minor: self.protocol_minor,
            });
        }
        self.payload.validate()?;
        let snapshot = self.payload.snapshot();
        if snapshot.world_epoch != self.world_epoch || snapshot.branch_id != self.branch_id {
            return Err(ProtocolError::InvalidPayload(
                "request envelope world_epoch/branch_id must match SnapshotRefV1".to_owned(),
            ));
        }
        Ok(())
    }

    /// Canonical request body bytes (without top-level framing).
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(192);
        self.encode_into(&mut enc)?;
        check_message_size(enc.len(), "sim_v2_queries.request")?;
        Ok(enc.into_bytes())
    }

    /// Decode standalone request body bytes; trailing bytes are rejected.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        check_message_size(bytes.len(), "sim_v2_queries.request")?;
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
        enc.write_raw(self.world_id.as_bytes());
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u64(self.world_epoch);
        enc.write_u64(self.revision);
        enc.write_u16(self.payload.query_id().as_u16());
        self.payload.encode_payload(enc)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let protocol_major = dec.read_u16()?;
        let protocol_minor = dec.read_u16()?;
        if protocol_major != SIM_V2_QUERY_PROTOCOL_MAJOR
            || !matches!(
                protocol_minor,
                SIM_V2_QUERY_PROTOCOL_MINOR
                    | LEADERBOARD_MINOR
                    | ENERGY_LEDGER_MINOR
                    | LINEAGE_EXPLORER_MINOR
            )
        {
            return Err(ProtocolError::UnsupportedProtocolVersion {
                major: protocol_major,
                minor: protocol_minor,
            });
        }
        let request_id = dec.read_u128()?;
        let session_id = dec.read_u128()?;
        let world_id = read_world_id(dec)?;
        let branch_id = read_branch_id(dec)?;
        let world_epoch = dec.read_u64()?;
        let revision = dec.read_u64()?;
        let query_type_raw = dec.read_u16()?;
        let query_id = SimV2QueryId::from_u16(query_type_raw)
            .map_err(|_| ProtocolError::UnknownMessageType(query_type_raw))?;
        let payload = SimV2QueryPayloadV1::decode_payload(dec, query_id)?;
        let value = Self {
            protocol_major,
            protocol_minor,
            request_id,
            session_id,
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

/// Reply body: empty success, typed result or typed error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimV2QueryReplyBodyV1 {
    Empty,
    Result(SimV2QueryResultV1),
    Error(SimV2ErrorV1),
}

/// v2 query reply envelope (mirrors v1/v2 status/tick correlation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimV2QueryReply {
    pub request_id: u128,
    pub message_type: u16,
    pub world_epoch: u64,
    pub branch_id: BranchId,
    pub revision: u64,
    pub status: SimStatus,
    pub accepted_at_tick: Option<u64>,
    pub applied_at_tick: Option<u64>,
    pub effective_from_tick: Option<u64>,
    pub body: SimV2QueryReplyBodyV1,
}

impl SimV2QueryReply {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        let query_id = SimV2QueryId::from_u16(self.message_type)
            .map_err(|_| ProtocolError::UnknownMessageType(self.message_type))?;
        match (&self.status, &self.body) {
            (SimStatus::Rejected | SimStatus::Failed, SimV2QueryReplyBodyV1::Error(error)) => {
                error.validate()?;
            }
            (SimStatus::Rejected | SimStatus::Failed, _) => {
                return Err(ProtocolError::InvalidPayload(
                    "Rejected/Failed reply must carry an error body".to_owned(),
                ));
            }
            (_, SimV2QueryReplyBodyV1::Error(_)) => {
                return Err(ProtocolError::InvalidPayload(
                    "error body requires Rejected or Failed status".to_owned(),
                ));
            }
            (_, SimV2QueryReplyBodyV1::Result(result)) => {
                if !result.is_compatible_with(query_id) {
                    return Err(ProtocolError::InvalidPayload(format!(
                        "reply result type 0x{:04x} is not compatible with query 0x{:04x}",
                        result.result_type().as_u16(),
                        self.message_type
                    )));
                }
                result.validate()?;
            }
            (_, SimV2QueryReplyBodyV1::Empty) => {}
        }
        Ok(())
    }

    /// Canonical reply body bytes (without top-level framing).
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(192);
        self.encode_into(&mut enc)?;
        check_message_size(enc.len(), "sim_v2_queries.reply")?;
        Ok(enc.into_bytes())
    }

    /// Decode standalone reply body bytes; trailing bytes are rejected.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        check_message_size(bytes.len(), "sim_v2_queries.reply")?;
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
            SimV2QueryReplyBodyV1::Empty => enc.write_u8(0),
            SimV2QueryReplyBodyV1::Result(result) => {
                enc.write_u8(1);
                result.encode_into(enc)?;
            }
            SimV2QueryReplyBodyV1::Error(error) => {
                enc.write_u8(2);
                encode_sim_v2_error(enc, error)?;
            }
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let request_id = dec.read_u128()?;
        let message_type = dec.read_u16()?;
        if SimV2QueryId::from_u16(message_type).is_err() {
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
            0 => SimV2QueryReplyBodyV1::Empty,
            1 => {
                let result_type_raw = dec.read_u16()?;
                let result_type = SimV2QueryResultType::from_u16(result_type_raw)?;
                let result = SimV2QueryResultV1::decode_for(dec, result_type)?;
                SimV2QueryReplyBodyV1::Result(result)
            }
            2 => SimV2QueryReplyBodyV1::Error(decode_sim_v2_error(dec)?),
            other => {
                return Err(ProtocolError::InvalidEnumValue {
                    name: "SimV2QueryReplyBodyTag",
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

/// Top-level framed v2 query message. Framing header:
/// `kind: u16` ([`SimV2QueryMessageKind`]), `schema_version: u16 = 1`, `body`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimV2QueryMessage {
    Request(Box<SimV2QueryRequest>),
    Reply(Box<SimV2QueryReply>),
}

impl From<SimV2QueryRequest> for SimV2QueryMessage {
    fn from(value: SimV2QueryRequest) -> Self {
        Self::Request(Box::new(value))
    }
}

impl From<SimV2QueryReply> for SimV2QueryMessage {
    fn from(value: SimV2QueryReply) -> Self {
        Self::Reply(Box::new(value))
    }
}

impl SimV2QueryMessage {
    pub const fn kind(&self) -> SimV2QueryMessageKind {
        match self {
            Self::Request(_) => SimV2QueryMessageKind::Request,
            Self::Reply(_) => SimV2QueryMessageKind::Reply,
        }
    }

    /// Canonical framed bytes for the wire.
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(256);
        enc.write_u16(self.kind().as_u16());
        enc.write_u16(SIM_V2_QUERY_MESSAGE_SCHEMA_VERSION);
        match self {
            Self::Request(request) => request.encode_into(&mut enc)?,
            Self::Reply(reply) => reply.encode_into(&mut enc)?,
        }
        check_message_size(enc.len(), "sim_v2_queries.message")?;
        Ok(enc.into_bytes())
    }

    /// Decode framed bytes; unknown kinds/schema versions and trailing bytes
    /// are typed errors.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        check_message_size(bytes.len(), "sim_v2_queries.message")?;
        let mut dec = Decoder::new(bytes);
        let kind_raw = dec.read_u16()?;
        let kind = SimV2QueryMessageKind::from_u16(kind_raw)
            .map_err(|_| ProtocolError::UnknownMessageKind(kind_raw))?;
        let schema_version = dec.read_u16()?;
        if schema_version != SIM_V2_QUERY_MESSAGE_SCHEMA_VERSION {
            return Err(ProtocolError::UnsupportedMessageSchemaVersion {
                message: "sim_v2_queries.message",
                version: schema_version,
            });
        }
        let message = match kind {
            SimV2QueryMessageKind::Request => {
                Self::Request(Box::new(SimV2QueryRequest::decode_from(&mut dec)?))
            }
            SimV2QueryMessageKind::Reply => {
                Self::Reply(Box::new(SimV2QueryReply::decode_from(&mut dec)?))
            }
        };
        dec.finish()?;
        Ok(message)
    }
}

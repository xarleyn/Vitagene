use super::*;

// ---------------------------------------------------------------------------
// Request envelope
// ---------------------------------------------------------------------------

/// Typed request message: either a command or a query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimRequestMessageV1 {
    Command(SimCommandV1),
    Query(SimQueryV1),
}

impl SimRequestMessageV1 {
    /// Wire `message_type` (a [`CommandId`] or [`QueryId`] numeric code).
    pub const fn message_type(&self) -> u16 {
        match self {
            Self::Command(cmd) => cmd.id().as_u16(),
            Self::Query(query) => query.id().as_u16(),
        }
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        enc.write_u16(self.message_type());
        match self {
            Self::Command(cmd) => cmd.encode_payload(enc),
            Self::Query(query) => query.encode_payload(enc),
        }
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let message_type = dec.read_u16()?;
        if (SIM_COMMAND_ID_START..=SIM_COMMAND_ID_END).contains(&message_type) {
            let id = CommandId::from_u16(message_type)
                .map_err(|_| ProtocolError::UnknownMessageType(message_type))?;
            Ok(Self::Command(decode_command_payload(dec, id)?))
        } else if (SIM_QUERY_ID_START..=SIM_QUERY_ID_END).contains(&message_type) {
            let id = QueryId::from_u16(message_type)
                .map_err(|_| ProtocolError::UnknownMessageType(message_type))?;
            Ok(Self::Query(decode_query_payload(dec, id)?))
        } else {
            Err(ProtocolError::UnknownMessageType(message_type))
        }
    }
}

/// Simulation Gateway request envelope v1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimRequestV1 {
    pub protocol_major: u16,
    pub protocol_minor: u16,
    pub request_id: u128,
    pub session_id: u128,
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub world_epoch: u64,
    pub revision: u64,
    pub expected_tick: Option<u64>,
    pub expected_revision: Option<u64>,
    pub message: SimRequestMessageV1,
}

impl SimRequestV1 {
    /// Convenience constructor for a v1 command request.
    pub fn command(
        request_id: u128,
        session_id: u128,
        world_id: WorldId,
        branch_id: BranchId,
        world_epoch: u64,
        revision: u64,
        command: SimCommandV1,
    ) -> Self {
        Self {
            protocol_major: SIM_PROTOCOL_MAJOR_V1,
            protocol_minor: SIM_PROTOCOL_MINOR_V1,
            request_id,
            session_id,
            world_id,
            branch_id,
            world_epoch,
            revision,
            expected_tick: None,
            expected_revision: None,
            message: SimRequestMessageV1::Command(command),
        }
    }

    /// Convenience constructor for a v1 query request.
    pub fn query(
        request_id: u128,
        session_id: u128,
        world_id: WorldId,
        branch_id: BranchId,
        world_epoch: u64,
        revision: u64,
        query: SimQueryV1,
    ) -> Self {
        Self {
            protocol_major: SIM_PROTOCOL_MAJOR_V1,
            protocol_minor: SIM_PROTOCOL_MINOR_V1,
            request_id,
            session_id,
            world_id,
            branch_id,
            world_epoch,
            revision,
            expected_tick: None,
            expected_revision: None,
            message: SimRequestMessageV1::Query(query),
        }
    }

    /// Wire `message_type` of this request.
    pub const fn message_type(&self) -> u16 {
        self.message.message_type()
    }

    /// Canonical request body bytes (without the top-level `SimMessageV1`
    /// kind/schema framing).
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(128);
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
        if self.protocol_major != SIM_PROTOCOL_MAJOR_V1
            || self.protocol_minor != SIM_PROTOCOL_MINOR_V1
        {
            return Err(ProtocolError::UnsupportedProtocolVersion {
                major: self.protocol_major,
                minor: self.protocol_minor,
            });
        }
        enc.write_u16(self.protocol_major);
        enc.write_u16(self.protocol_minor);
        enc.write_u128(self.request_id);
        enc.write_u128(self.session_id);
        enc.write_raw(self.world_id.as_bytes());
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u64(self.world_epoch);
        enc.write_u64(self.revision);
        write_option_u64(enc, self.expected_tick);
        write_option_u64(enc, self.expected_revision);
        self.message.encode_into(enc)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let protocol_major = dec.read_u16()?;
        let protocol_minor = dec.read_u16()?;
        if protocol_major != SIM_PROTOCOL_MAJOR_V1 || protocol_minor != SIM_PROTOCOL_MINOR_V1 {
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
        let expected_tick = read_option_u64(dec)?;
        let expected_revision = read_option_u64(dec)?;
        let message = SimRequestMessageV1::decode_from(dec)?;
        Ok(Self {
            protocol_major,
            protocol_minor,
            request_id,
            session_id,
            world_id,
            branch_id,
            world_epoch,
            revision,
            expected_tick,
            expected_revision,
            message,
        })
    }
}

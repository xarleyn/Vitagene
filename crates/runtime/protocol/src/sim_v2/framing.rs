use super::*;

// ---------------------------------------------------------------------------
// Top-level v2 message framing
// ---------------------------------------------------------------------------

/// Top-level framed extension message. Framing header:
/// `kind: u16` ([`SimV2MessageKindV1`]), `schema_version: u16 = 1`, `body`.
/// Kind values are permanently disjoint from v1 `SimMessageV1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimV2Message {
    Request(Box<SimV2Request>),
    Reply(Box<SimV2Reply>),
}

impl From<SimV2Request> for SimV2Message {
    fn from(value: SimV2Request) -> Self {
        Self::Request(Box::new(value))
    }
}

impl From<SimV2Reply> for SimV2Message {
    fn from(value: SimV2Reply) -> Self {
        Self::Reply(Box::new(value))
    }
}

impl SimV2Message {
    pub const fn kind(&self) -> SimV2MessageKindV1 {
        match self {
            Self::Request(_) => SimV2MessageKindV1::Request,
            Self::Reply(_) => SimV2MessageKindV1::Reply,
        }
    }

    /// Canonical framed bytes for the wire.
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(256);
        enc.write_u16(self.kind().as_u16());
        enc.write_u16(SIM_V2_MESSAGE_SCHEMA_VERSION);
        match self {
            Self::Request(request) => request.encode_into(&mut enc)?,
            Self::Reply(reply) => reply.encode_into(&mut enc)?,
        }
        Ok(enc.into_bytes())
    }

    /// Decode framed bytes; unknown kinds/schema versions and trailing bytes
    /// are typed errors.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let kind_raw = dec.read_u16()?;
        let kind = SimV2MessageKindV1::from_u16(kind_raw)
            .map_err(|_| ProtocolError::UnknownMessageKind(kind_raw))?;
        let schema_version = dec.read_u16()?;
        if schema_version != SIM_V2_MESSAGE_SCHEMA_VERSION {
            return Err(ProtocolError::UnsupportedMessageSchemaVersion {
                message: "sim_v2.message",
                version: schema_version,
            });
        }
        let message = match kind {
            SimV2MessageKindV1::Request => {
                Self::Request(Box::new(SimV2Request::decode_from(&mut dec)?))
            }
            SimV2MessageKindV1::Reply => Self::Reply(Box::new(SimV2Reply::decode_from(&mut dec)?)),
        };
        dec.finish()?;
        Ok(message)
    }
}

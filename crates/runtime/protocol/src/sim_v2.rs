//! Simulation Gateway protocol v2 extension: external interventions and
//! agent provenance.
//!
//! This module is a **versioned extension** layered next to the untouched v1
//! protocol ([`crate::sim`]). It adds:
//! - a separate top-level framed message envelope [`SimV2Message`] with
//!   permanent message kinds `0x0201` (request) and `0x0202` (reply);
//! - the two-phase intervention flow: propose → trusted-UI approve → execute;
//! - intervention payloads [`InjectGenomeProposalV1`],
//!   [`ReplaceGenomeResetVmProposalV1`] and [`EditEnvironmentProposalV1`];
//! - actor/proposal/approval/idempotency identifiers and sidecar
//!   [`ProvenanceRecordV1`];
//! - a v2 error wrapper that reuses v1 [`SimErrorCode`] where possible and
//!   versions only the extension-specific codes.
//!
//! v1 wire layouts, registries, fixtures and behavior are not modified. A v1
//! decoder rejects v2 top-level kinds with `UnknownMessageKind`, and a v2
//! decoder rejects v1 kinds the same way. No v2 type is part of
//! `ManifestV1`, `WorldSnapshot`, `state_hash` or `ObjectKind`.
//!
//! Wire layout of [`SimV2Request`] (strict canonical positional, little-endian):
//! ```text
//! protocol_major: u16 = 2
//! protocol_minor: u16 = 0
//! request_id: u128             // session-scoped correlation/dedup (v1 style)
//! session_id: u128
//! claimed_actor: ActorId       // bounded string, host-side sidecar verified
//! skill: option<SkillRefV1>
//! world_id: 16 bytes
//! branch_id: 16 bytes
//! world_epoch: u64
//! revision: u64
//! request_type: u16            // SimV2RequestType (0x3001..=0x3FFF)
//! payload                      // typed by request_type
//! ```
//! Approval is always single-use, expiring and bound to `(proposal_id,
//! content_hash)`; the proposal content hash is BLAKE3 over domain
//! [`SIM_V2_PROPOSAL_CONTENT_HASH_DOMAIN`] and canonical `preconditions ||
//! idempotency_key || intervention` bytes.

use std::fmt;

use crate::canonical::{Decoder, Encoder};
use crate::dto::{GenomeV1, MAX_GENOME_BYTES};
use crate::error::ProtocolError;
use crate::ids::{BranchId, CheckpointId, Digest, WorldId, from_hex, to_hex};
use crate::sim::{
    GenomeRefV1, read_branch_id, read_checkpoint_id, read_option_string, read_option_u64,
    read_world_id, write_option_string, write_option_u64,
};
use crate::sim::{SIM_MAX_DETAIL_BYTES, SimErrorCode, SimStatus};

// ---------------------------------------------------------------------------
// Bounded strings and 16-byte IDs
// ---------------------------------------------------------------------------

fn validate_bounded_text(
    value: &str,
    max_len: usize,
    field: &'static str,
) -> Result<(), ProtocolError> {
    if value.is_empty() {
        return Err(ProtocolError::InvalidPayload(format!(
            "{field} must not be empty"
        )));
    }
    if value.len() > max_len {
        return Err(ProtocolError::LengthLimitExceeded {
            field,
            actual: value.len() as u64,
            limit: max_len as u64,
        });
    }
    if value.chars().any(char::is_control) {
        return Err(ProtocolError::InvalidPayload(format!(
            "{field} must not contain control characters"
        )));
    }
    Ok(())
}

macro_rules! bounded_string_id {
    ($(#[$meta:meta])* $name:ident, $max:expr, $field:literal) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            /// Maximum UTF-8 byte length.
            pub const MAX_BYTES: usize = $max;

            /// Validate and wrap a bounded opaque text identifier.
            pub fn new(value: impl Into<String>) -> Result<Self, ProtocolError> {
                let value = value.into();
                validate_bounded_text(&value, $max, $field)?;
                Ok(Self(value))
            }

            /// Borrow the text value.
            pub fn as_str(&self) -> &str {
                &self.0
            }

            /// Consume into the inner string.
            pub fn into_string(self) -> String {
                self.0
            }

            fn validate(&self) -> Result<(), ProtocolError> {
                validate_bounded_text(&self.0, $max, $field)
            }

            pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
                self.validate()?;
                enc.write_str_u32(&self.0, $max, $field)
            }

            pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
                let value = dec.read_string_u32($max, $field)?;
                Self::new(value)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }
    };
}

bounded_string_id!(
    /// Claimed/verified actor identifier (local OS user, agent handle or role).
    ActorId,
    SIM_V2_MAX_ACTOR_ID_BYTES,
    "actor_id"
);
bounded_string_id!(
    /// Optional developer-skill identifier metadata (never grants authority).
    SkillId,
    SIM_V2_MAX_SKILL_ID_BYTES,
    "skill_id"
);
bounded_string_id!(
    /// Durable idempotency key for intervention execution, independent from
    /// the v1 session-scoped `request_id`.
    IdempotencyKey,
    SIM_V2_MAX_IDEMPOTENCY_KEY_BYTES,
    "idempotency_key"
);

macro_rules! v2_id16 {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub [u8; 16]);

        impl $name {
            pub const LEN: usize = 16;

            pub const fn from_bytes(bytes: [u8; 16]) -> Self {
                Self(bytes)
            }

            pub const fn as_bytes(&self) -> &[u8; 16] {
                &self.0
            }

            pub fn to_hex(&self) -> String {
                to_hex(&self.0)
            }

            pub fn from_hex(s: &str) -> Result<Self, ProtocolError> {
                let bytes = from_hex(s, 16)?;
                let mut out = [0u8; 16];
                out.copy_from_slice(&bytes);
                Ok(Self(out))
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.to_hex())
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.to_hex())
            }
        }
    };
}

v2_id16!(
    /// Host-assigned opaque proposal identifier (16 bytes).
    ProposalId
);
v2_id16!(
    /// Host-assigned opaque approval identifier (16 bytes).
    ApprovalId
);

/// Optional developer-skill metadata attached to a request or provenance
/// record. Skills never grant authority; policy is enforced by the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillRefV1 {
    pub skill_id: SkillId,
    pub version: Option<String>,
}

impl SkillRefV1 {
    /// Construct and validate a skill reference.
    pub fn new(skill_id: SkillId, version: Option<String>) -> Result<Self, ProtocolError> {
        let value = Self { skill_id, version };
        value.validate()?;
        Ok(value)
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        self.skill_id.validate()?;
        if let Some(version) = &self.version {
            validate_bounded_text(version, SIM_V2_MAX_SKILL_VERSION_BYTES, "skill.version")?;
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.skill_id.encode_into(enc)?;
        write_option_string(
            enc,
            self.version.as_deref(),
            SIM_V2_MAX_SKILL_VERSION_BYTES,
            "skill.version",
        )
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let skill_id = SkillId::decode_from(dec)?;
        let version = read_option_string(dec, SIM_V2_MAX_SKILL_VERSION_BYTES, "skill.version")?;
        let value = Self { skill_id, version };
        value.validate()?;
        Ok(value)
    }
}

/// Client identity as recorded by the host sidecar: either the actor only
/// claimed it on the wire, or the local trusted host verified it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientIdentityV1 {
    Claimed(ActorId),
    Verified { actor: ActorId, verifier: ActorId },
}

impl ClientIdentityV1 {
    /// Effective actor identifier (claimed or verified).
    pub fn actor(&self) -> &ActorId {
        match self {
            Self::Claimed(actor) | Self::Verified { actor, .. } => actor,
        }
    }

    /// Whether the host verified the claimed actor identity.
    pub fn is_verified(&self) -> bool {
        matches!(self, Self::Verified { .. })
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        match self {
            Self::Claimed(actor) => {
                enc.write_u8(1);
                actor.encode_into(enc)
            }
            Self::Verified { actor, verifier } => {
                enc.write_u8(2);
                actor.encode_into(enc)?;
                verifier.encode_into(enc)
            }
        }
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let tag = dec.read_u8()?;
        match tag {
            1 => Ok(Self::Claimed(ActorId::decode_from(dec)?)),
            2 => {
                let actor = ActorId::decode_from(dec)?;
                let verifier = ActorId::decode_from(dec)?;
                Ok(Self::Verified { actor, verifier })
            }
            other => Err(ProtocolError::InvalidEnumValue {
                name: "ClientIdentityV1",
                value: other as u64,
            }),
        }
    }
}

fn validate_origin_for_provenance(
    kind: ProvenanceKindV1,
    origin: SelectionOriginV1,
    field: &'static str,
) -> Result<(), ProtocolError> {
    let allowed = match kind {
        ProvenanceKindV1::ArtificialGenomeInjection
        | ProvenanceKindV1::ArtificialGenomeReplacement => matches!(
            origin,
            SelectionOriginV1::UserDirected | SelectionOriginV1::Mixed
        ),
        ProvenanceKindV1::EnvironmentEdit => matches!(
            origin,
            SelectionOriginV1::UserDirected
                | SelectionOriginV1::Mixed
                | SelectionOriginV1::ScenarioDirected
        ),
    };
    if !allowed {
        return Err(ProtocolError::InvalidPayload(format!(
            "{field} selection_origin {origin} is not allowed for provenance {kind}"
        )));
    }
    Ok(())
}

fn validate_delta_for_provenance(
    kind: ProvenanceKindV1,
    delta: ExternalConservationDeltaV1,
    field: &'static str,
) -> Result<(), ProtocolError> {
    match kind {
        ProvenanceKindV1::ArtificialGenomeInjection => {
            if delta.matter_raw <= 0 || delta.energy_raw <= 0 {
                return Err(ProtocolError::InvalidPayload(format!(
                    "{field} injection must log positive external matter and energy"
                )));
            }
        }
        ProvenanceKindV1::ArtificialGenomeReplacement => {
            if !delta.is_zero() {
                return Err(ProtocolError::InvalidPayload(format!(
                    "{field} genome replacement must not change external mass/energy"
                )));
            }
        }
        ProvenanceKindV1::EnvironmentEdit => {}
    }
    Ok(())
}

mod approval;
mod error;
mod framing;
mod limits;
mod message;
mod preconditions;
mod proposal;
mod provenance;
mod registry;

pub use approval::*;
pub use error::*;
pub use framing::*;
pub use limits::*;
pub use message::*;
pub use preconditions::*;
pub use proposal::*;
pub use provenance::*;
pub use registry::*;

#[cfg(test)]
#[path = "../tests/unit/sim_v2.rs"]
mod tests;

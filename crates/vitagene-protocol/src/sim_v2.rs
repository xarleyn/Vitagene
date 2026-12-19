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
// Versions, domains and limits
// ---------------------------------------------------------------------------

/// Protocol major version carried by [`SimV2Request`].
pub const SIM_V2_PROTOCOL_MAJOR: u16 = 2;
/// Protocol minor version carried by [`SimV2Request`] (strict: no other minor).
pub const SIM_V2_PROTOCOL_MINOR: u16 = 0;
/// Top-level [`SimV2Message`] framing schema version.
pub const SIM_V2_MESSAGE_SCHEMA_VERSION: u16 = 1;
/// Sidecar [`ProvenanceRecordV1`] schema version.
pub const SIM_V2_PROVENANCE_SCHEMA_VERSION: u16 = 1;
/// BLAKE3 domain separator for canonical proposal content hashes.
pub const SIM_V2_PROPOSAL_CONTENT_HASH_DOMAIN: &[u8] = b"VGV2PROP1";

/// Maximum UTF-8 byte length of an [`ActorId`].
pub const SIM_V2_MAX_ACTOR_ID_BYTES: usize = 128;
/// Maximum UTF-8 byte length of a [`SkillId`].
pub const SIM_V2_MAX_SKILL_ID_BYTES: usize = 128;
/// Maximum UTF-8 byte length of an optional skill version string.
pub const SIM_V2_MAX_SKILL_VERSION_BYTES: usize = 64;
/// Maximum UTF-8 byte length of an [`IdempotencyKey`].
pub const SIM_V2_MAX_IDEMPOTENCY_KEY_BYTES: usize = 128;
/// Maximum UTF-8 byte length of an environment-edit audit label.
pub const SIM_V2_MAX_AUDIT_LABEL_BYTES: usize = 128;
/// Maximum number of operations in one [`EditEnvironmentProposalV1`].
pub const SIM_V2_MAX_ENV_OPS: usize = 64;
/// Maximum byte length of the embedded canonical [`GenomeV1`] payload
/// (`2` schema + `4` ISA + `4` length prefix + `MAX_GENOME_BYTES` bytes).
pub const SIM_V2_MAX_GENOME_PAYLOAD_BYTES: usize = MAX_GENOME_BYTES + 10;

// ---------------------------------------------------------------------------
// Permanent v2 registries
// ---------------------------------------------------------------------------

macro_rules! v2_u16_registry {
    (
        $(#[$enum_meta:meta])*
        pub enum $name:ident {
            $(
                $(#[$variant_meta:meta])*
                $variant:ident = $value:literal
            ),+ $(,)?
        }
    ) => {
        $(#[$enum_meta])*
        #[repr(u16)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name {
            $(
                $(#[$variant_meta])*
                $variant = $value,
            )+
        }

        impl $name {
            /// All defined values of this registry.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// Numeric wire/registry ID.
            pub const fn as_u16(self) -> u16 {
                self as u16
            }

            /// Permanent registry name for diagnostics/spec tables.
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => stringify!($variant),)+
                }
            }

            /// Resolve a numeric ID; unknown IDs are a typed decode error.
            pub fn from_u16(value: u16) -> Result<Self, ProtocolError> {
                match value {
                    $($value => Ok(Self::$variant),)+
                    other => Err(ProtocolError::InvalidEnumValue {
                        name: stringify!($name),
                        value: other as u64,
                    }),
                }
            }
        }

        impl TryFrom<u16> for $name {
            type Error = ProtocolError;

            fn try_from(value: u16) -> Result<Self, ProtocolError> {
                Self::from_u16(value)
            }
        }

        impl From<$name> for u16 {
            fn from(value: $name) -> Self {
                value.as_u16()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.name())
            }
        }
    };
}

v2_u16_registry! {
    /// Top-level framed message kinds for the v2 extension namespace.
    ///
    /// These values are permanent and disjoint from v1
    /// [`crate::sim::SimMessageKindV1`] (`1..=4`). v1 decoders reject them as
    /// `UnknownMessageKind`; v2 decoders reject v1 kinds.
    pub enum SimV2MessageKindV1 {
        Request = 0x0201,
        Reply = 0x0202,
    }
}

v2_u16_registry! {
    /// Request payload types in the v2 extension namespace
    /// (`0x3001..=0x3FFF`; `0x3004..=0x3FFF` reserved, never reused).
    pub enum SimV2RequestType {
        ProposeIntervention = 0x3001,
        ApproveProposal = 0x3002,
        ExecuteIntervention = 0x3003,
    }
}

v2_u16_registry! {
    /// Why an observed genome/cell state is attributed to selection.
    ///
    /// Always kept separate from [`ActorKindV1`] (who performed the action).
    /// External artificial interventions use `UserDirected`, `Mixed` or
    /// `ScenarioDirected` and are never `Evolved`.
    pub enum SelectionOriginV1 {
        Evolved = 1,
        UserDirected = 2,
        ScenarioDirected = 3,
        Mixed = 4,
        Unassessed = 5,
    }
}

v2_u16_registry! {
    /// Origin/kind of the client actor (who performed an intervention), kept
    /// separate from [`SelectionOriginV1`] and from selection statistics.
    pub enum ActorKindV1 {
        Human = 1,
        AiAgent = 2,
        Cli = 3,
        Scenario = 4,
        System = 5,
    }
}

v2_u16_registry! {
    /// Kind of sidecar provenance record. Artificial genome interventions are
    /// explicitly excluded from natural mutation statistics.
    pub enum ProvenanceKindV1 {
        ArtificialGenomeInjection = 1,
        ArtificialGenomeReplacement = 2,
        EnvironmentEdit = 3,
    }
}

v2_u16_registry! {
    /// Extension-specific domain error codes carried in [`SimV2ErrorV1`].
    ///
    /// Only failures without a v1 [`SimErrorCode`] equivalent live here;
    /// everything else reuses the v1 code via [`SimV2ErrorCode::Core`].
    pub enum SimV2ExtensionCode {
        TargetBusyWithPendingLifecycle = 1,
        GenomeIsaIncompatible = 2,
        ApprovalRequired = 3,
        ApprovalInvalid = 4,
        ApprovalExpired = 5,
        ApprovalAlreadyUsed = 6,
        IdempotencyConflict = 7,
        CheckpointBeforeNotDurable = 8,
        EnvironmentOperationUnsupported = 9,
        ProposalExpired = 10,
    }
}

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

            fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
                self.validate()?;
                enc.write_str_u32(&self.0, $max, $field)
            }

            fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.skill_id.encode_into(enc)?;
        write_option_string(
            enc,
            self.version.as_deref(),
            SIM_V2_MAX_SKILL_VERSION_BYTES,
            "skill.version",
        )
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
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

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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

// ---------------------------------------------------------------------------
// Shared precondition and conservation DTOs
// ---------------------------------------------------------------------------

/// Expected committed-state preconditions binding a proposal or execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreconditionsV1 {
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub world_epoch: u64,
    pub expected_tick: u64,
    pub expected_revision: u64,
    pub expected_state_hash: Option<Digest>,
}

impl PreconditionsV1 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_raw(self.world_id.as_bytes());
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u64(self.world_epoch);
        enc.write_u64(self.expected_tick);
        enc.write_u64(self.expected_revision);
        match &self.expected_state_hash {
            Some(digest) => {
                enc.write_option_tag(true);
                enc.write_digest(digest);
            }
            None => enc.write_option_tag(false),
        }
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let world_id = read_world_id(dec)?;
        let branch_id = read_branch_id(dec)?;
        let world_epoch = dec.read_u64()?;
        let expected_tick = dec.read_u64()?;
        let expected_revision = dec.read_u64()?;
        let expected_state_hash = if dec.read_option_tag()? {
            Some(dec.read_digest()?)
        } else {
            None
        };
        Ok(Self {
            world_id,
            branch_id,
            world_epoch,
            expected_tick,
            expected_revision,
            expected_state_hash,
        })
    }
}

/// Explicit external matter/energy delta logged by the conservation audit for
/// an intervention. Raw integer units (`1E = 65536 raw`, matter `1q = 65536
/// raw`); signed so sources and sinks are both representable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExternalConservationDeltaV1 {
    pub matter_raw: i64,
    pub energy_raw: i64,
}

impl ExternalConservationDeltaV1 {
    pub const fn new(matter_raw: i64, energy_raw: i64) -> Self {
        Self {
            matter_raw,
            energy_raw,
        }
    }

    pub const fn is_zero(&self) -> bool {
        self.matter_raw == 0 && self.energy_raw == 0
    }

    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_i64(self.matter_raw);
        enc.write_i64(self.energy_raw);
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            matter_raw: dec.read_i64()?,
            energy_raw: dec.read_i64()?,
        })
    }
}

// ---------------------------------------------------------------------------
// Genome embedding helpers
// ---------------------------------------------------------------------------

fn validate_genome(genome: &GenomeV1) -> Result<(), ProtocolError> {
    // Enforces the v1 Genome schema version and byte limit.
    let _ = genome.encode_payload()?;
    if genome.isa_version == 0 {
        return Err(ProtocolError::InvalidPayload(
            "genome isa_version must be non-zero".to_owned(),
        ));
    }
    if genome.genome_bytes.is_empty() {
        return Err(ProtocolError::InvalidPayload(
            "genome bytes must not be empty".to_owned(),
        ));
    }
    Ok(())
}

fn encode_genome(genome: &GenomeV1, enc: &mut Encoder) -> Result<(), ProtocolError> {
    validate_genome(genome)?;
    let payload = genome.encode_payload()?;
    enc.write_len_bytes_u32(&payload, SIM_V2_MAX_GENOME_PAYLOAD_BYTES, "genome_payload")
}

fn decode_genome(dec: &mut Decoder<'_>) -> Result<GenomeV1, ProtocolError> {
    let payload = dec.read_len_bytes_u32(SIM_V2_MAX_GENOME_PAYLOAD_BYTES, "genome_payload")?;
    let genome = GenomeV1::decode_payload(payload)?;
    validate_genome(&genome)?;
    Ok(genome)
}

fn validate_genome_ref(genome: &GenomeRefV1, field: &'static str) -> Result<(), ProtocolError> {
    if genome.isa_version == 0 {
        return Err(ProtocolError::InvalidPayload(format!(
            "{field}.isa_version must be non-zero"
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Intervention proposal payloads
// ---------------------------------------------------------------------------

/// Placement of a new founder cell in Q16.16 world coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpawnPlacementV1 {
    pub x_q16_16: i32,
    pub y_q16_16: i32,
    pub orientation_q16_16: i32,
}

impl SpawnPlacementV1 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_i32(self.x_q16_16);
        enc.write_i32(self.y_q16_16);
        enc.write_i32(self.orientation_q16_16);
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            x_q16_16: dec.read_i32()?,
            y_q16_16: dec.read_i32()?,
            orientation_q16_16: dec.read_i32()?,
        })
    }
}

/// `InjectGenome`: create a NEW founder cell from a validated immutable
/// genome at the committed tick boundary. Existing cells are never mutated.
/// Initial matter/energy are accounted as explicit external input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InjectGenomeProposalV1 {
    pub genome: GenomeV1,
    pub placement: SpawnPlacementV1,
    pub initial_matter_raw: u64,
    pub initial_energy_raw: u64,
    pub selection_origin: SelectionOriginV1,
}

impl InjectGenomeProposalV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_genome(&self.genome)?;
        if self.initial_matter_raw == 0 || self.initial_matter_raw > i64::MAX as u64 {
            return Err(ProtocolError::InvalidPayload(
                "inject_genome.initial_matter_raw must be in 1..=i64::MAX".to_owned(),
            ));
        }
        if self.initial_energy_raw == 0 || self.initial_energy_raw > i64::MAX as u64 {
            return Err(ProtocolError::InvalidPayload(
                "inject_genome.initial_energy_raw must be in 1..=i64::MAX".to_owned(),
            ));
        }
        if !matches!(
            self.selection_origin,
            SelectionOriginV1::UserDirected | SelectionOriginV1::Mixed
        ) {
            return Err(ProtocolError::InvalidPayload(
                "inject_genome selection_origin must be UserDirected or Mixed".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        encode_genome(&self.genome, enc)?;
        self.placement.encode_into(enc);
        enc.write_u64(self.initial_matter_raw);
        enc.write_u64(self.initial_energy_raw);
        enc.write_u16(self.selection_origin.as_u16());
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            genome: decode_genome(dec)?,
            placement: SpawnPlacementV1::decode_from(dec)?,
            initial_matter_raw: dec.read_u64()?,
            initial_energy_raw: dec.read_u64()?,
            selection_origin: SelectionOriginV1::from_u16(dec.read_u16()?)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `ReplaceGenomeResetVm`: replace the genome of an existing live cell with a
/// new validated immutable genome and reset its GeneVM state. Cell identity,
/// position, orientation, age, birth identity, bonds and remaining resources
/// are preserved. Live register/memory/IP edits are not expressible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplaceGenomeResetVmProposalV1 {
    pub cell_id: u64,
    pub expected_current_genome: GenomeRefV1,
    pub replacement_genome: GenomeV1,
    pub selection_origin: SelectionOriginV1,
}

impl ReplaceGenomeResetVmProposalV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_genome_ref(&self.expected_current_genome, "expected_current_genome")?;
        validate_genome(&self.replacement_genome)?;
        if !matches!(
            self.selection_origin,
            SelectionOriginV1::UserDirected | SelectionOriginV1::Mixed
        ) {
            return Err(ProtocolError::InvalidPayload(
                "replace_genome_reset_vm selection_origin must be UserDirected or Mixed".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.cell_id);
        self.expected_current_genome.encode_into(enc);
        encode_genome(&self.replacement_genome, enc)?;
        enc.write_u16(self.selection_origin.as_u16());
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            cell_id: dec.read_u64()?,
            expected_current_genome: GenomeRefV1::decode_from(dec)?,
            replacement_genome: decode_genome(dec)?,
            selection_origin: SelectionOriginV1::from_u16(dec.read_u16()?)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Minimal v1 allowlist of typed environment operations. There is no generic
/// field setter: only chunk-addressed light chunks and audited matter pulses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvironmentOperationV1 {
    /// Set a uniform Q16.16 target on one Light-layer chunk.
    SetLightChunk {
        field_id: u16,
        layer: u16,
        chunk_x: i32,
        chunk_y: i32,
        target_q16_16: i32,
    },
    /// Apply a signed matter source (`> 0`) or sink (`< 0`) pulse to one
    /// field chunk; `delta_q16_16` must be non-zero.
    ApplyMatterPulse {
        field_id: u16,
        layer: u16,
        chunk_x: i32,
        chunk_y: i32,
        delta_q16_16: i64,
    },
}

impl EnvironmentOperationV1 {
    fn validate(&self) -> Result<(), ProtocolError> {
        if let Self::ApplyMatterPulse { delta_q16_16, .. } = self
            && *delta_q16_16 == 0
        {
            return Err(ProtocolError::InvalidPayload(
                "environment ApplyMatterPulse delta_q16_16 must be non-zero".to_owned(),
            ));
        }
        Ok(())
    }

    fn tag(&self) -> u16 {
        match self {
            Self::SetLightChunk { .. } => 1,
            Self::ApplyMatterPulse { .. } => 2,
        }
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.tag());
        match self {
            Self::SetLightChunk {
                field_id,
                layer,
                chunk_x,
                chunk_y,
                target_q16_16,
            } => {
                enc.write_u16(*field_id);
                enc.write_u16(*layer);
                enc.write_i32(*chunk_x);
                enc.write_i32(*chunk_y);
                enc.write_i32(*target_q16_16);
            }
            Self::ApplyMatterPulse {
                field_id,
                layer,
                chunk_x,
                chunk_y,
                delta_q16_16,
            } => {
                enc.write_u16(*field_id);
                enc.write_u16(*layer);
                enc.write_i32(*chunk_x);
                enc.write_i32(*chunk_y);
                enc.write_i64(*delta_q16_16);
            }
        }
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let tag = dec.read_u16()?;
        let field_id = dec.read_u16()?;
        let layer = dec.read_u16()?;
        let chunk_x = dec.read_i32()?;
        let chunk_y = dec.read_i32()?;
        let value = match tag {
            1 => Self::SetLightChunk {
                field_id,
                layer,
                chunk_x,
                chunk_y,
                target_q16_16: dec.read_i32()?,
            },
            2 => Self::ApplyMatterPulse {
                field_id,
                layer,
                chunk_x,
                chunk_y,
                delta_q16_16: dec.read_i64()?,
            },
            other => {
                return Err(ProtocolError::InvalidEnumValue {
                    name: "EnvironmentOperationV1",
                    value: other as u64,
                });
            }
        };
        value.validate()?;
        Ok(value)
    }
}

/// `EditEnvironment`: allowlisted typed environment operations with explicit
/// declared external mass/energy delta and an audit label. Execution belongs
/// to a future scheduler implementation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditEnvironmentProposalV1 {
    pub operations: Vec<EnvironmentOperationV1>,
    pub declared_external_delta: ExternalConservationDeltaV1,
    pub audit_label: String,
    pub selection_origin: SelectionOriginV1,
}

impl EditEnvironmentProposalV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.operations.is_empty() {
            return Err(ProtocolError::InvalidPayload(
                "edit_environment requires at least one operation".to_owned(),
            ));
        }
        if self.operations.len() > SIM_V2_MAX_ENV_OPS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "edit_environment.operations",
                actual: self.operations.len() as u64,
                limit: SIM_V2_MAX_ENV_OPS as u64,
            });
        }
        for operation in &self.operations {
            operation.validate()?;
        }
        validate_bounded_text(
            &self.audit_label,
            SIM_V2_MAX_AUDIT_LABEL_BYTES,
            "edit_environment.audit_label",
        )?;
        if !matches!(
            self.selection_origin,
            SelectionOriginV1::UserDirected
                | SelectionOriginV1::Mixed
                | SelectionOriginV1::ScenarioDirected
        ) {
            return Err(ProtocolError::InvalidPayload(
                "edit_environment selection_origin must be UserDirected, Mixed or ScenarioDirected"
                    .to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_count_u32(
            self.operations.len(),
            SIM_V2_MAX_ENV_OPS,
            "edit_environment.operations",
        )?;
        for operation in &self.operations {
            operation.encode_into(enc)?;
        }
        self.declared_external_delta.encode_into(enc);
        enc.write_str_u32(
            &self.audit_label,
            SIM_V2_MAX_AUDIT_LABEL_BYTES,
            "edit_environment.audit_label",
        )?;
        enc.write_u16(self.selection_origin.as_u16());
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let count = dec.read_count_u32(SIM_V2_MAX_ENV_OPS, "edit_environment.operations")?;
        let mut operations = Vec::with_capacity(count);
        for _ in 0..count {
            operations.push(EnvironmentOperationV1::decode_from(dec)?);
        }
        let declared_external_delta = ExternalConservationDeltaV1::decode_from(dec)?;
        let audit_label =
            dec.read_string_u32(SIM_V2_MAX_AUDIT_LABEL_BYTES, "edit_environment.audit_label")?;
        let selection_origin = SelectionOriginV1::from_u16(dec.read_u16()?)?;
        let value = Self {
            operations,
            declared_external_delta,
            audit_label,
            selection_origin,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Typed intervention kind carried by a proposal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterventionKindV1 {
    InjectGenome(InjectGenomeProposalV1),
    ReplaceGenomeResetVm(ReplaceGenomeResetVmProposalV1),
    EditEnvironment(EditEnvironmentProposalV1),
}

impl InterventionKindV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            Self::InjectGenome(params) => params.validate(),
            Self::ReplaceGenomeResetVm(params) => params.validate(),
            Self::EditEnvironment(params) => params.validate(),
        }
    }

    /// Selection origin carried by the intervention payload.
    pub fn selection_origin(&self) -> SelectionOriginV1 {
        match self {
            Self::InjectGenome(params) => params.selection_origin,
            Self::ReplaceGenomeResetVm(params) => params.selection_origin,
            Self::EditEnvironment(params) => params.selection_origin,
        }
    }

    /// Sidecar provenance kind for this intervention.
    pub fn provenance_kind(&self) -> ProvenanceKindV1 {
        match self {
            Self::InjectGenome(_) => ProvenanceKindV1::ArtificialGenomeInjection,
            Self::ReplaceGenomeResetVm(_) => ProvenanceKindV1::ArtificialGenomeReplacement,
            Self::EditEnvironment(_) => ProvenanceKindV1::EnvironmentEdit,
        }
    }

    /// Canonical standalone intervention bytes (used for replay-journal input
    /// payloads and sidecar storage; contains no actor/approval metadata).
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(96);
        self.encode_into(&mut enc)?;
        Ok(enc.into_bytes())
    }

    /// Decode canonical standalone intervention bytes; trailing bytes are
    /// rejected.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let value = Self::decode_from(&mut dec)?;
        dec.finish()?;
        Ok(value)
    }

    fn tag(&self) -> u16 {
        match self {
            Self::InjectGenome(_) => 1,
            Self::ReplaceGenomeResetVm(_) => 2,
            Self::EditEnvironment(_) => 3,
        }
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.tag());
        match self {
            Self::InjectGenome(params) => params.encode_into(enc),
            Self::ReplaceGenomeResetVm(params) => params.encode_into(enc),
            Self::EditEnvironment(params) => params.encode_into(enc),
        }
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let tag = dec.read_u16()?;
        match tag {
            1 => Ok(Self::InjectGenome(InjectGenomeProposalV1::decode_from(
                dec,
            )?)),
            2 => Ok(Self::ReplaceGenomeResetVm(
                ReplaceGenomeResetVmProposalV1::decode_from(dec)?,
            )),
            3 => Ok(Self::EditEnvironment(
                EditEnvironmentProposalV1::decode_from(dec)?,
            )),
            other => Err(ProtocolError::InvalidEnumValue {
                name: "InterventionKindV1",
                value: other as u64,
            }),
        }
    }
}

/// Client request payload for `ProposeIntervention` (`0x3001`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposeInterventionV1 {
    pub preconditions: PreconditionsV1,
    pub idempotency_key: IdempotencyKey,
    pub intervention: InterventionKindV1,
}

impl ProposeInterventionV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.intervention.validate()
    }

    /// Compute the canonical proposal content hash (proposal IDs are excluded;
    /// preconditions, idempotency key and intervention are bound).
    pub fn compute_content_hash(&self) -> Result<Digest, ProtocolError> {
        compute_proposal_content_hash(
            &self.preconditions,
            &self.idempotency_key,
            &self.intervention,
        )
    }

    /// Finalize a validated draft with a host-assigned proposal ID.
    pub fn into_proposal(
        self,
        proposal_id: ProposalId,
    ) -> Result<InterventionProposalV1, ProtocolError> {
        self.validate()?;
        let content_hash = self.compute_content_hash()?;
        Ok(InterventionProposalV1 {
            proposal_id,
            content_hash,
            preconditions: self.preconditions,
            idempotency_key: self.idempotency_key,
            intervention: self.intervention,
        })
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.preconditions.encode_into(enc);
        self.idempotency_key.encode_into(enc)?;
        self.intervention.encode_into(enc)
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let preconditions = PreconditionsV1::decode_from(dec)?;
        let idempotency_key = IdempotencyKey::decode_from(dec)?;
        let intervention = InterventionKindV1::decode_from(dec)?;
        let value = Self {
            preconditions,
            idempotency_key,
            intervention,
        };
        value.validate()?;
        Ok(value)
    }
}

/// BLAKE3 content hash of a canonical proposal:
/// `BLAKE3("VGV2PROP1" || canonical(preconditions || idempotency_key ||
/// intervention))`. `proposal_id` is a host-assigned handle and is not part of
/// the hash.
pub fn compute_proposal_content_hash(
    preconditions: &PreconditionsV1,
    idempotency_key: &IdempotencyKey,
    intervention: &InterventionKindV1,
) -> Result<Digest, ProtocolError> {
    intervention.validate()?;
    let mut enc = Encoder::with_capacity(160);
    preconditions.encode_into(&mut enc);
    idempotency_key.encode_into(&mut enc)?;
    intervention.encode_into(&mut enc)?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(SIM_V2_PROPOSAL_CONTENT_HASH_DOMAIN);
    hasher.update(enc.as_bytes());
    Ok(Digest::from_bytes(*hasher.finalize().as_bytes()))
}

/// Canonical reviewed proposal returned by the host on `ProposeIntervention`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterventionProposalV1 {
    pub proposal_id: ProposalId,
    pub content_hash: Digest,
    pub preconditions: PreconditionsV1,
    pub idempotency_key: IdempotencyKey,
    pub intervention: InterventionKindV1,
}

impl InterventionProposalV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.intervention.validate()?;
        let computed = compute_proposal_content_hash(
            &self.preconditions,
            &self.idempotency_key,
            &self.intervention,
        )?;
        if computed != self.content_hash {
            return Err(ProtocolError::DigestMismatch {
                expected: self.content_hash,
                actual: computed,
            });
        }
        Ok(())
    }

    pub fn compute_content_hash(&self) -> Result<Digest, ProtocolError> {
        compute_proposal_content_hash(
            &self.preconditions,
            &self.idempotency_key,
            &self.intervention,
        )
    }

    /// Canonical standalone proposal bytes (sidecar storage / trusted UI
    /// review; proposal id and content hash are included).
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(160);
        self.encode_into(&mut enc)?;
        Ok(enc.into_bytes())
    }

    /// Decode canonical standalone proposal bytes; trailing bytes are
    /// rejected and the content hash is recomputed/verified.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let value = Self::decode_from(&mut dec)?;
        dec.finish()?;
        Ok(value)
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_raw(self.proposal_id.as_bytes());
        enc.write_digest(&self.content_hash);
        self.preconditions.encode_into(enc);
        self.idempotency_key.encode_into(enc)?;
        self.intervention.encode_into(enc)
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let proposal_id = ProposalId(dec.read_bytes(16)?.try_into().map_err(|_| {
            ProtocolError::InvalidPayload("proposal_id must be 16 bytes".to_owned())
        })?);
        let content_hash = dec.read_digest()?;
        let preconditions = PreconditionsV1::decode_from(dec)?;
        let idempotency_key = IdempotencyKey::decode_from(dec)?;
        let intervention = InterventionKindV1::decode_from(dec)?;
        let value = Self {
            proposal_id,
            content_hash,
            preconditions,
            idempotency_key,
            intervention,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Result of `ProposeIntervention`: validated proposal receipt. Trusted local
/// UI approval is required before execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposalReceiptV1 {
    pub proposal: InterventionProposalV1,
}

impl ProposalReceiptV1 {
    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.proposal.encode_into(enc)
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            proposal: InterventionProposalV1::decode_from(dec)?,
        })
    }
}

// ---------------------------------------------------------------------------
// Approval and execution
// ---------------------------------------------------------------------------

/// Request payload for `ApproveProposal` (`0x3002`). Only a trusted local UI
/// session is allowed by the host to issue it; the wire cannot prove this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApproveProposalV1 {
    pub proposal_id: ProposalId,
    pub content_hash: Digest,
    pub approver: ActorId,
    pub requested_expires_at_tick: Option<u64>,
}

impl ApproveProposalV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.approver.validate()
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_raw(self.proposal_id.as_bytes());
        enc.write_digest(&self.content_hash);
        self.approver.encode_into(enc)?;
        write_option_u64(enc, self.requested_expires_at_tick);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let proposal_id = ProposalId(dec.read_bytes(16)?.try_into().map_err(|_| {
            ProtocolError::InvalidPayload("proposal_id must be 16 bytes".to_owned())
        })?);
        let content_hash = dec.read_digest()?;
        let approver = ActorId::decode_from(dec)?;
        let requested_expires_at_tick = read_option_u64(dec)?;
        let value = Self {
            proposal_id,
            content_hash,
            approver,
            requested_expires_at_tick,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Host-issued trusted-UI approval. It is always single-use and expiring,
/// bound to `(proposal_id, content_hash)` and cannot be minted by an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalV1 {
    pub approval_id: ApprovalId,
    pub proposal_id: ProposalId,
    pub content_hash: Digest,
    pub approver: ActorId,
    pub issued_at_tick: u64,
    pub expires_at_tick: u64,
    pub single_use: bool,
}

impl ApprovalV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.approver.validate()?;
        if !self.single_use {
            return Err(ProtocolError::InvalidPayload(
                "approval must be single-use".to_owned(),
            ));
        }
        if self.expires_at_tick <= self.issued_at_tick {
            return Err(ProtocolError::InvalidPayload(
                "approval expires_at_tick must be greater than issued_at_tick".to_owned(),
            ));
        }
        Ok(())
    }

    /// Whether the approval is no longer valid at `tick`.
    pub const fn is_expired_at(&self, tick: u64) -> bool {
        tick >= self.expires_at_tick
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_raw(self.approval_id.as_bytes());
        enc.write_raw(self.proposal_id.as_bytes());
        enc.write_digest(&self.content_hash);
        self.approver.encode_into(enc)?;
        enc.write_u64(self.issued_at_tick);
        enc.write_u64(self.expires_at_tick);
        enc.write_bool(self.single_use);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let approval_id = ApprovalId(dec.read_bytes(16)?.try_into().map_err(|_| {
            ProtocolError::InvalidPayload("approval_id must be 16 bytes".to_owned())
        })?);
        let proposal_id = ProposalId(dec.read_bytes(16)?.try_into().map_err(|_| {
            ProtocolError::InvalidPayload("proposal_id must be 16 bytes".to_owned())
        })?);
        let content_hash = dec.read_digest()?;
        let approver = ActorId::decode_from(dec)?;
        let issued_at_tick = dec.read_u64()?;
        let expires_at_tick = dec.read_u64()?;
        let single_use = dec.read_bool()?;
        let value = Self {
            approval_id,
            proposal_id,
            content_hash,
            approver,
            issued_at_tick,
            expires_at_tick,
            single_use,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Minimal approval binding carried by an execution request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApprovalReferenceV1 {
    pub approval_id: ApprovalId,
    pub proposal_id: ProposalId,
    pub content_hash: Digest,
}

impl ApprovalReferenceV1 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_raw(self.approval_id.as_bytes());
        enc.write_raw(self.proposal_id.as_bytes());
        enc.write_digest(&self.content_hash);
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let approval_id = ApprovalId(dec.read_bytes(16)?.try_into().map_err(|_| {
            ProtocolError::InvalidPayload("approval_id must be 16 bytes".to_owned())
        })?);
        let proposal_id = ProposalId(dec.read_bytes(16)?.try_into().map_err(|_| {
            ProtocolError::InvalidPayload("proposal_id must be 16 bytes".to_owned())
        })?);
        let content_hash = dec.read_digest()?;
        Ok(Self {
            approval_id,
            proposal_id,
            content_hash,
        })
    }
}

/// Request payload for `ExecuteIntervention` (`0x3003`). The host verifies the
/// approval binding, durable idempotency key, preconditions and that a
/// checkpoint-before is durably `Committed` before applying at a committed tick
/// boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterventionExecuteV1 {
    pub proposal_id: ProposalId,
    pub content_hash: Digest,
    pub approval: ApprovalReferenceV1,
    pub idempotency_key: IdempotencyKey,
    pub expected: PreconditionsV1,
}

impl InterventionExecuteV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.approval.proposal_id != self.proposal_id {
            return Err(ProtocolError::InvalidPayload(
                "approval proposal_id does not match execute proposal_id".to_owned(),
            ));
        }
        if self.approval.content_hash != self.content_hash {
            return Err(ProtocolError::InvalidPayload(
                "approval content_hash does not match execute content_hash".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_raw(self.proposal_id.as_bytes());
        enc.write_digest(&self.content_hash);
        self.approval.encode_into(enc);
        self.idempotency_key.encode_into(enc)?;
        self.expected.encode_into(enc);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let proposal_id = ProposalId(dec.read_bytes(16)?.try_into().map_err(|_| {
            ProtocolError::InvalidPayload("proposal_id must be 16 bytes".to_owned())
        })?);
        let content_hash = dec.read_digest()?;
        let approval = ApprovalReferenceV1::decode_from(dec)?;
        let idempotency_key = IdempotencyKey::decode_from(dec)?;
        let expected = PreconditionsV1::decode_from(dec)?;
        let value = Self {
            proposal_id,
            content_hash,
            approval,
            idempotency_key,
            expected,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Typed outcome of an applied intervention.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterventionOutcomeV1 {
    InjectedGenome {
        cell_id: u64,
        genome: GenomeRefV1,
    },
    ReplacedGenomeResetVm {
        cell_id: u64,
        previous_genome: GenomeRefV1,
        new_genome: GenomeRefV1,
    },
    EditedEnvironment {
        operation_count: u32,
        audit_label: String,
    },
}

impl InterventionOutcomeV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            Self::InjectedGenome { genome, .. } => validate_genome_ref(genome, "genome"),
            Self::ReplacedGenomeResetVm {
                previous_genome,
                new_genome,
                ..
            } => {
                validate_genome_ref(previous_genome, "previous_genome")?;
                validate_genome_ref(new_genome, "new_genome")
            }
            Self::EditedEnvironment {
                operation_count,
                audit_label,
            } => {
                if *operation_count == 0 {
                    return Err(ProtocolError::InvalidPayload(
                        "edited_environment operation_count must be non-zero".to_owned(),
                    ));
                }
                validate_bounded_text(
                    audit_label,
                    SIM_V2_MAX_AUDIT_LABEL_BYTES,
                    "edited_environment.audit_label",
                )
            }
        }
    }

    fn tag(&self) -> u16 {
        match self {
            Self::InjectedGenome { .. } => 1,
            Self::ReplacedGenomeResetVm { .. } => 2,
            Self::EditedEnvironment { .. } => 3,
        }
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.tag());
        match self {
            Self::InjectedGenome { cell_id, genome } => {
                enc.write_u64(*cell_id);
                genome.encode_into(enc);
            }
            Self::ReplacedGenomeResetVm {
                cell_id,
                previous_genome,
                new_genome,
            } => {
                enc.write_u64(*cell_id);
                previous_genome.encode_into(enc);
                new_genome.encode_into(enc);
            }
            Self::EditedEnvironment {
                operation_count,
                audit_label,
            } => {
                enc.write_u32(*operation_count);
                enc.write_str_u32(
                    audit_label,
                    SIM_V2_MAX_AUDIT_LABEL_BYTES,
                    "edited_environment.audit_label",
                )?;
            }
        }
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let tag = dec.read_u16()?;
        let value = match tag {
            1 => Self::InjectedGenome {
                cell_id: dec.read_u64()?,
                genome: GenomeRefV1::decode_from(dec)?,
            },
            2 => Self::ReplacedGenomeResetVm {
                cell_id: dec.read_u64()?,
                previous_genome: GenomeRefV1::decode_from(dec)?,
                new_genome: GenomeRefV1::decode_from(dec)?,
            },
            3 => Self::EditedEnvironment {
                operation_count: dec.read_u32()?,
                audit_label: dec.read_string_u32(
                    SIM_V2_MAX_AUDIT_LABEL_BYTES,
                    "edited_environment.audit_label",
                )?,
            },
            other => {
                return Err(ProtocolError::InvalidEnumValue {
                    name: "InterventionOutcomeV1",
                    value: other as u64,
                });
            }
        };
        value.validate()?;
        Ok(value)
    }
}

/// Result of `ExecuteIntervention`: applied outcome, durable checkpoints and
/// explicit external delta. `counts_as_natural_mutation` is always `false`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterventionAppliedV1 {
    pub proposal_id: ProposalId,
    pub approval_id: ApprovalId,
    pub idempotency_key: IdempotencyKey,
    pub provenance_kind: ProvenanceKindV1,
    pub selection_origin: SelectionOriginV1,
    pub external_delta: ExternalConservationDeltaV1,
    pub outcome: InterventionOutcomeV1,
    pub checkpoint_before: CheckpointId,
    pub checkpoint_after: CheckpointId,
    pub counts_as_natural_mutation: bool,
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

impl InterventionAppliedV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.counts_as_natural_mutation {
            return Err(ProtocolError::InvalidPayload(
                "external interventions must not count as natural mutation".to_owned(),
            ));
        }
        if self.provenance_kind != self.outcome_provenance_kind() {
            return Err(ProtocolError::InvalidPayload(
                "provenance_kind does not match intervention outcome".to_owned(),
            ));
        }
        validate_origin_for_provenance(self.provenance_kind, self.selection_origin, "outcome")?;
        validate_delta_for_provenance(self.provenance_kind, self.external_delta, "outcome")?;
        self.outcome.validate()
    }

    /// Canonical standalone applied-result bytes (used as the durable
    /// idempotency cached result payload).
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(192);
        self.encode_into(&mut enc)?;
        Ok(enc.into_bytes())
    }

    /// Decode canonical standalone applied-result bytes; trailing bytes are
    /// rejected.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let value = Self::decode_from(&mut dec)?;
        dec.finish()?;
        Ok(value)
    }

    fn outcome_provenance_kind(&self) -> ProvenanceKindV1 {
        match self.outcome {
            InterventionOutcomeV1::InjectedGenome { .. } => {
                ProvenanceKindV1::ArtificialGenomeInjection
            }
            InterventionOutcomeV1::ReplacedGenomeResetVm { .. } => {
                ProvenanceKindV1::ArtificialGenomeReplacement
            }
            InterventionOutcomeV1::EditedEnvironment { .. } => ProvenanceKindV1::EnvironmentEdit,
        }
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_raw(self.proposal_id.as_bytes());
        enc.write_raw(self.approval_id.as_bytes());
        self.idempotency_key.encode_into(enc)?;
        enc.write_u16(self.provenance_kind.as_u16());
        enc.write_u16(self.selection_origin.as_u16());
        self.external_delta.encode_into(enc);
        self.outcome.encode_into(enc)?;
        enc.write_digest(self.checkpoint_before.as_digest());
        enc.write_digest(self.checkpoint_after.as_digest());
        enc.write_bool(self.counts_as_natural_mutation);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let proposal_id = ProposalId(dec.read_bytes(16)?.try_into().map_err(|_| {
            ProtocolError::InvalidPayload("proposal_id must be 16 bytes".to_owned())
        })?);
        let approval_id = ApprovalId(dec.read_bytes(16)?.try_into().map_err(|_| {
            ProtocolError::InvalidPayload("approval_id must be 16 bytes".to_owned())
        })?);
        let idempotency_key = IdempotencyKey::decode_from(dec)?;
        let provenance_kind = ProvenanceKindV1::from_u16(dec.read_u16()?)?;
        let selection_origin = SelectionOriginV1::from_u16(dec.read_u16()?)?;
        let external_delta = ExternalConservationDeltaV1::decode_from(dec)?;
        let outcome = InterventionOutcomeV1::decode_from(dec)?;
        let checkpoint_before = read_checkpoint_id(dec)?;
        let checkpoint_after = read_checkpoint_id(dec)?;
        let counts_as_natural_mutation = dec.read_bool()?;
        let value = Self {
            proposal_id,
            approval_id,
            idempotency_key,
            provenance_kind,
            selection_origin,
            external_delta,
            outcome,
            checkpoint_before,
            checkpoint_after,
            counts_as_natural_mutation,
        };
        value.validate()?;
        Ok(value)
    }
}

// ---------------------------------------------------------------------------
// Errors: reuse core codes, version extension codes
// ---------------------------------------------------------------------------

/// Error code in v2 replies: either an existing v1 [`SimErrorCode`] or a
/// v2-only [`SimV2ExtensionCode`]. There is no parallel 23-code taxonomy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SimV2ErrorCode {
    Core(SimErrorCode),
    Extension(SimV2ExtensionCode),
}

impl SimV2ErrorCode {
    pub const fn core(code: SimErrorCode) -> Self {
        Self::Core(code)
    }

    pub const fn extension(code: SimV2ExtensionCode) -> Self {
        Self::Extension(code)
    }

    pub const fn core_code(self) -> Option<SimErrorCode> {
        match self {
            Self::Core(code) => Some(code),
            Self::Extension(_) => None,
        }
    }

    pub const fn extension_code(self) -> Option<SimV2ExtensionCode> {
        match self {
            Self::Core(_) => None,
            Self::Extension(code) => Some(code),
        }
    }

    fn encode_into(&self, enc: &mut Encoder) {
        match self {
            Self::Core(code) => {
                enc.write_u8(0);
                enc.write_u16(code.as_u16());
            }
            Self::Extension(code) => {
                enc.write_u8(1);
                enc.write_u16(code.as_u16());
            }
        }
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let space = dec.read_u8()?;
        match space {
            0 => Ok(Self::Core(SimErrorCode::from_u16(dec.read_u16()?)?)),
            1 => Ok(Self::Extension(SimV2ExtensionCode::from_u16(
                dec.read_u16()?,
            )?)),
            other => Err(ProtocolError::InvalidEnumValue {
                name: "SimV2ErrorCodeSpace",
                value: other as u64,
            }),
        }
    }
}

impl fmt::Display for SimV2ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Core(code) => write!(f, "core:{code}"),
            Self::Extension(code) => write!(f, "extension:{code}"),
        }
    }
}

/// Domain/gateway error carried by v2 replies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimV2ErrorV1 {
    pub code: SimV2ErrorCode,
    pub retryable: bool,
    pub detail: String,
}

impl SimV2ErrorV1 {
    pub fn core(code: SimErrorCode, retryable: bool, detail: impl Into<String>) -> Self {
        Self {
            code: SimV2ErrorCode::Core(code),
            retryable,
            detail: detail.into(),
        }
    }

    pub fn extension(code: SimV2ExtensionCode, retryable: bool, detail: impl Into<String>) -> Self {
        Self {
            code: SimV2ErrorCode::Extension(code),
            retryable,
            detail: detail.into(),
        }
    }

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

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.code.encode_into(enc);
        enc.write_bool(self.retryable);
        enc.write_str_u32(&self.detail, SIM_MAX_DETAIL_BYTES, "error.detail")
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let code = SimV2ErrorCode::decode_from(dec)?;
        let retryable = dec.read_bool()?;
        let detail = dec.read_string_u32(SIM_MAX_DETAIL_BYTES, "error.detail")?;
        let value = Self {
            code,
            retryable,
            detail,
        };
        value.validate()?;
        Ok(value)
    }
}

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

    fn encode_payload(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        match self {
            Self::Propose(propose) => propose.encode_into(enc),
            Self::Approve(approve) => approve.encode_into(enc),
            Self::Execute(execute) => execute.encode_into(enc),
        }
    }

    fn decode_payload(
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

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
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

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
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

    fn decode_from(dec: &mut Decoder<'_>, message_type: u16) -> Result<Self, ProtocolError> {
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

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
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

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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

// ---------------------------------------------------------------------------
// Sidecar provenance record
// ---------------------------------------------------------------------------

/// Sidecar provenance/audit record for an applied artificial intervention.
///
/// This is **not** part of `WorldSnapshot`, `ManifestV1`, `state_hash`, the
/// replay journal payload or `.vgo`/`.vgs` v1 object kinds. It stores only
/// bounded identifiers/metadata; prompts, secrets and free-form model content
/// are never fields of this record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenanceRecordV1 {
    pub schema_version: u16,
    pub provenance_kind: ProvenanceKindV1,
    pub actor_id: ActorId,
    pub actor_kind: ActorKindV1,
    pub client_identity: ClientIdentityV1,
    pub skill: Option<SkillRefV1>,
    pub session_id: u128,
    pub proposal_id: ProposalId,
    pub approval: ApprovalReferenceV1,
    pub idempotency_key: IdempotencyKey,
    pub content_hash: Digest,
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub world_epoch: u64,
    pub applied_at_tick: u64,
    pub revision: u64,
    pub selection_origin: SelectionOriginV1,
    pub external_delta: ExternalConservationDeltaV1,
    pub counts_as_natural_mutation: bool,
}

impl ProvenanceRecordV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.schema_version != SIM_V2_PROVENANCE_SCHEMA_VERSION {
            return Err(ProtocolError::UnsupportedMessageSchemaVersion {
                message: "sim_v2.provenance",
                version: self.schema_version,
            });
        }
        if self.counts_as_natural_mutation {
            return Err(ProtocolError::InvalidPayload(
                "provenance for artificial interventions must not count as natural mutation"
                    .to_owned(),
            ));
        }
        if self.client_identity.actor() != &self.actor_id {
            return Err(ProtocolError::InvalidPayload(
                "provenance actor_id must match client_identity actor".to_owned(),
            ));
        }
        if self.approval.content_hash != self.content_hash {
            return Err(ProtocolError::InvalidPayload(
                "provenance approval content_hash must match content_hash".to_owned(),
            ));
        }
        if let Some(skill) = &self.skill {
            skill.validate()?;
        }
        validate_origin_for_provenance(self.provenance_kind, self.selection_origin, "provenance")?;
        validate_delta_for_provenance(self.provenance_kind, self.external_delta, "provenance")?;
        self.actor_id.validate()?;
        self.idempotency_key.validate()
    }

    /// Canonical sidecar bytes of this provenance record.
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(256);
        self.encode_into(&mut enc)?;
        Ok(enc.into_bytes())
    }

    /// Decode canonical sidecar bytes; trailing bytes are rejected.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let value = Self::decode_from(&mut dec)?;
        dec.finish()?;
        Ok(value)
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.schema_version);
        enc.write_u16(self.provenance_kind.as_u16());
        self.actor_id.encode_into(enc)?;
        enc.write_u16(self.actor_kind.as_u16());
        self.client_identity.encode_into(enc)?;
        match &self.skill {
            Some(skill) => {
                enc.write_option_tag(true);
                skill.encode_into(enc)?;
            }
            None => enc.write_option_tag(false),
        }
        enc.write_u128(self.session_id);
        enc.write_raw(self.proposal_id.as_bytes());
        self.approval.encode_into(enc);
        self.idempotency_key.encode_into(enc)?;
        enc.write_digest(&self.content_hash);
        enc.write_raw(self.world_id.as_bytes());
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u64(self.world_epoch);
        enc.write_u64(self.applied_at_tick);
        enc.write_u64(self.revision);
        enc.write_u16(self.selection_origin.as_u16());
        self.external_delta.encode_into(enc);
        enc.write_bool(self.counts_as_natural_mutation);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let schema_version = dec.read_u16()?;
        let provenance_kind = ProvenanceKindV1::from_u16(dec.read_u16()?)?;
        let actor_id = ActorId::decode_from(dec)?;
        let actor_kind = ActorKindV1::from_u16(dec.read_u16()?)?;
        let client_identity = ClientIdentityV1::decode_from(dec)?;
        let skill = if dec.read_option_tag()? {
            Some(SkillRefV1::decode_from(dec)?)
        } else {
            None
        };
        let session_id = dec.read_u128()?;
        let proposal_id = ProposalId(dec.read_bytes(16)?.try_into().map_err(|_| {
            ProtocolError::InvalidPayload("proposal_id must be 16 bytes".to_owned())
        })?);
        let approval = ApprovalReferenceV1::decode_from(dec)?;
        let idempotency_key = IdempotencyKey::decode_from(dec)?;
        let content_hash = dec.read_digest()?;
        let world_id = read_world_id(dec)?;
        let branch_id = read_branch_id(dec)?;
        let world_epoch = dec.read_u64()?;
        let applied_at_tick = dec.read_u64()?;
        let revision = dec.read_u64()?;
        let selection_origin = SelectionOriginV1::from_u16(dec.read_u16()?)?;
        let external_delta = ExternalConservationDeltaV1::decode_from(dec)?;
        let counts_as_natural_mutation = dec.read_bool()?;
        let value = Self {
            schema_version,
            provenance_kind,
            actor_id,
            actor_kind,
            client_identity,
            skill,
            session_id,
            proposal_id,
            approval,
            idempotency_key,
            content_hash,
            world_id,
            branch_id,
            world_epoch,
            applied_at_tick,
            revision,
            selection_origin,
            external_delta,
            counts_as_natural_mutation,
        };
        value.validate()?;
        Ok(value)
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v2_registries_are_stable_and_separate() {
        assert_eq!(SimV2MessageKindV1::Request.as_u16(), 0x0201);
        assert_eq!(SimV2MessageKindV1::Reply.as_u16(), 0x0202);
        assert_eq!(SimV2RequestType::ProposeIntervention.as_u16(), 0x3001);
        assert_eq!(SimV2RequestType::ApproveProposal.as_u16(), 0x3002);
        assert_eq!(SimV2RequestType::ExecuteIntervention.as_u16(), 0x3003);
        assert!(SimV2RequestType::from_u16(0x3000).is_err());
        assert!(SimV2RequestType::from_u16(0x3004).is_err());
        assert!(SimV2RequestType::from_u16(0x0001).is_err());
        for kind in SimV2MessageKindV1::ALL {
            assert!(crate::sim::SimMessageKindV1::from_u16(kind.as_u16()).is_err());
            assert!(crate::sim::CommandId::from_u16(kind.as_u16()).is_err());
            assert!(crate::sim::QueryId::from_u16(kind.as_u16()).is_err());
        }
        for origin in SelectionOriginV1::ALL {
            assert_eq!(
                SelectionOriginV1::from_u16(origin.as_u16()).unwrap(),
                *origin
            );
        }
        for kind in ProvenanceKindV1::ALL {
            assert_eq!(ProvenanceKindV1::from_u16(kind.as_u16()).unwrap(), *kind);
        }
        for code in SimV2ExtensionCode::ALL {
            assert_eq!(SimV2ExtensionCode::from_u16(code.as_u16()).unwrap(), *code);
        }
        assert_eq!(
            SimV2ExtensionCode::TargetBusyWithPendingLifecycle.as_u16(),
            1
        );
        assert_eq!(SimV2ExtensionCode::ProposalExpired.as_u16(), 10);
    }

    #[test]
    fn bounded_ids_validate_limits_and_control_chars() {
        assert!(ActorId::new("").is_err());
        assert!(ActorId::new("a".repeat(SIM_V2_MAX_ACTOR_ID_BYTES)).is_ok());
        assert!(ActorId::new("a".repeat(SIM_V2_MAX_ACTOR_ID_BYTES + 1)).is_err());
        assert!(ActorId::new("bad\nactor").is_err());
        assert!(IdempotencyKey::new("k".repeat(SIM_V2_MAX_IDEMPOTENCY_KEY_BYTES)).is_ok());
        assert!(IdempotencyKey::new("k".repeat(SIM_V2_MAX_IDEMPOTENCY_KEY_BYTES + 1)).is_err());
        assert!(ProposalId::from_hex("00112233445566778899aabbccddeeff").is_ok());
        assert!(ProposalId::from_hex("00").is_err());
    }
}

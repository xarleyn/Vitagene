use super::*;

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

//! Vitagene protocol: canonical binary codec, versioned DTOs, type registry,
//! `.vgo` envelope header/digest validation, manifests and `.vgs` wire types.
//!
//! # Boundary
//! This crate does not depend on `vitagene-persistence` or any simulation
//! crate. It owns:
//! - canonical little-endian primitives ([`canonical`]);
//! - permanent kind IDs and schema versions ([`registry`]);
//! - canonical content digest and `.vgo` header/envelope framing validation
//!   ([`vgo`]);
//! - v1 snapshot DTOs, manifest, state hash, and snapshot section codecs
//!   ([`dto`], [`manifest`], [`snapshot`]);
//! - `.vgs` container wire types and constants ([`vgs`]).
//!
//! Zstandard compression/decompression and the CAS/catalog live in
//! `vitagene-persistence`.
#![forbid(unsafe_code)]

pub mod canonical;
pub mod dto;
pub mod error;
pub mod ids;
pub mod manifest;
pub mod registry;
pub mod snapshot;
pub mod vgo;
pub mod vgs;

pub use canonical::{Decoder, Encoder};
pub use dto::{
    AnalyticsSegmentV1, BondPageV1, CellPageV1, EvolutionStateV1, FieldTileV1, GenomeV1,
    JournalSegmentV1, LineageSegmentV1, PhysicsStateV1, RngStateV1, SchedulerStateV1, VmPageV1,
    WorldConfigV1,
};
pub use error::ProtocolError;
pub use ids::{BranchId, CheckpointId, Digest, WorldId};
pub use manifest::{
    CheckpointReason, GenerationMetricsV1, JournalCursorV1, ManifestBuildParams, ManifestV1,
    SectionDescriptorV1, compute_state_hash,
};
pub use registry::{
    DEFAULT_MAX_COMPRESSED_OBJECT_BYTES, DEFAULT_MAX_RAW_OBJECT_BYTES, ObjectKind,
    V1_SCHEMA_VERSION, VGO_CODEC_ZSTD, VGO_ENVELOPE_VERSION_V1, VGO_HEADER_LEN, VGO_MAGIC,
    VersionRegistry,
};
pub use snapshot::{EncodedSection, SnapshotFixture, WorldSnapshot};
pub use vgo::{VgoEnvelope, VgoHeader, VgoLimits, compute_content_digest, encode_vgo_object};

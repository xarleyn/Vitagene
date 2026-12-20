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
pub mod career;
pub mod dto;
pub mod error;
pub mod ids;
pub mod leaderboard_archive;
pub mod manifest;
pub mod migration_v2;
pub mod registry;
pub mod sim;
pub mod sim_v2;
pub mod sim_v2_queries;
pub mod snapshot;
pub mod snapshot_v2;
pub mod state_root_v2;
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
pub use migration_v2::{
    Compatibility, MigrationCompatibility, MigrationError, MigrationIssue, V1ToV2MigrationPolicy,
    V1ToV2MigrationResult, migrate_v1_to_v2,
};
pub use registry::{
    DEFAULT_MAX_COMPRESSED_OBJECT_BYTES, DEFAULT_MAX_RAW_OBJECT_BYTES, ObjectKind,
    PAGED_SECTION_SCHEMA, V1_SCHEMA_VERSION, V2_SCHEMA_VERSION, VGO_CODEC_ZSTD,
    VGO_ENVELOPE_VERSION_V1, VGO_HEADER_LEN, VGO_MAGIC, VersionRegistry, supports_v2_schema,
    supports_v2_section,
};
pub use sim::{
    BreakpointSpecV1, CommandId, EventType, FrameKindV1, JobId, JobStateV1, JobStatusV1,
    PageRequestV1, QueryId, SimCommandV1, SimErrorCode, SimErrorV1, SimEventBatchV1, SimEventV1,
    SimFrameV1, SimMessageKindV1, SimMessageV1, SimQueryV1, SimReplyBodyV1, SimReplyResultV1,
    SimReplyV1, SimRequestV1, SimState, SimStatus, SnapshotRefV1,
};
pub use sim_v2_queries::{
    ActionIntentPayloadV1, AnalyticsViewV1, BranchesViewV1, CellPhenotypeSlotV1, CellVmViewV1,
    DetectorStateV1, FieldTilesResultV1, GenomeSlotV1, GetPhenotypeQueryV1,
    GetPhenotypeTableQueryV1, LineageViewV1, MilestonesResultV1, OrganismViewV1, PhenotypeResultV1,
    PhenotypeSlotV1, PhenotypeTableV1, PhenotypeTargetV1, SimV2QueryId, SimV2QueryMessage,
    SimV2QueryMessageKind, SimV2QueryReply, SimV2QueryReplyBodyV1, SimV2QueryRequest,
    SimV2QueryResultType, SimV2QueryResultV1, TraceEntryV2, TracePageV2, VisualPhenotypeV1,
};
pub use snapshot::{EncodedSection, SnapshotFixture, WorldSnapshot};
pub use snapshot_v2::{WorldSnapshotV2, fixture_manifest_params_v2};
pub use state_root_v2::{
    CollectionDivergence, LogicalKeyV2, STATE_ROOT_V2_ALGORITHM_VERSION,
    STATE_ROOT_V2_COLLECTION_DOMAIN, STATE_ROOT_V2_DIFF_HONESTY_CAVEAT, STATE_ROOT_V2_DIFF_SCHEMA,
    STATE_ROOT_V2_DIFF_SCHEMA_VERSION, STATE_ROOT_V2_DOMAIN, STATE_ROOT_V2_LEAF_DOMAIN,
    StateRootCollectionInputV2, StateRootCollectionKind, StateRootCollectionV2,
    StateRootLeafDivergence, StateRootV2, StateRootV2Builder, StateRootV2DiffReport,
    StateRootV2Error, compute_state_root_v2_from_collections, diff_state_root_v2, state_root_v2,
};
pub use vgo::{VgoEnvelope, VgoHeader, VgoLimits, compute_content_digest, encode_vgo_object};
pub use vgs::{
    VGIX_VERSION_V1, VGIX_VERSION_V2, VGS_KNOWN_FLAGS_MASK_V1, VGS_KNOWN_FLAGS_MASK_V2,
    VGS_MAJOR_V1, VGS_MAJOR_V2, VGS_MINOR_V1, VgsBranchMetadata, VgsFooter, VgsHeader, VgsIndex,
    VgsIndexEntry, VgsIndexV2, VgsLimits,
};

//! Explicit semantic migration of a v1 snapshot DTO into the additive v2
//! snapshot schema.
//!
//! The migration is **lossless-only**: every authoritative v1 field must map
//! to a v2 field (possibly through a deterministic derived representation)
//! and v2-only configuration fields are supplied explicitly through
//! [`V1ToV2MigrationPolicy::target_config`]. If any v1 value has no lossless
//! v2 representation, the function returns
//! [`MigrationError::LosslessImpossible`] listing every offending field instead
//! of truncating, inventing or silently dropping data.
//!
//! The original v1 snapshot/manifest is never modified. Structural
//! compatibility (can be represented/loaded as v2) is reported separately from
//! behavioural compatibility (whether continuing evolution is guaranteed to be
//! bit-identical): a schema migration is structurally complete but never claims
//! behavioural equivalence.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use thiserror::Error;

use crate::dto::{FIELD_TILE_HEIGHT, FIELD_TILE_VALUES, FIELD_TILE_WIDTH, GenomeV1, TopologyV1};
use crate::error::ProtocolError;
use crate::ids::Digest;
use crate::manifest::ManifestV1;
use crate::registry::{ObjectKind, V1_SCHEMA_VERSION};
use crate::snapshot::WorldSnapshot;
use crate::snapshot_v2::{
    BondPageV2, BondStateV2, CellLifecycleV2, CellPageV2, CellStateV2, CmpFlagsV2,
    FieldChannelBufferV2, FieldStateV2, GenomeEntryV2, GenomeStoreV2, HeadingV2, LineageEdgeV2,
    LineageRecordV2, LineageStateV2, OrganismComponentV2, OrganismEdgeV2, OrganismStateV2,
    PhysicsBodyV2, PhysicsRemaindersV2, PhysicsStateV2, ReplayInputRecordV2, ReplaySegmentV2,
    ReplayStateV2, RngStateV2, RngStreamStateV2, SchedulerStateV2, SimCountersV2,
    V2_CELL_BOND_SLOTS, V2_FIELD_CHANNEL_COUNT, V2_MAX_CELLS, V2_MAX_REPLAY_PAYLOAD_BYTES,
    V2_VM_COST_COUNT, V2_VM_MEMORY_BYTES, V2_VM_REGISTER_COUNT, Vec2RawV2, VmPageV2, VmStateV2,
    WorldConfigV2, WorldSnapshotV2,
};
use crate::vgo::compute_content_digest;

mod config;
mod fields;
mod genomes;
mod lineage;
mod migrate;
mod replay;
mod rng;
mod state;
mod structural;
mod types;

pub use migrate::migrate_v1_to_v2;
pub use types::*;

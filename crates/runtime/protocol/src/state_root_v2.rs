//! Placement-independent canonical logical `StateRootHash` v2 (ADR-0022).
//!
//! This module implements a **new** versioned root over logical collections of
//! authoritative state. It does not modify the frozen v1 manifest
//! `state_hash` (`VGSTATE1`), the runtime `vitagene-sim-state-v1` hash,
//! `ManifestV1`, `.vgo`/`.vgs` v1/v2 containers, or any existing golden bytes.
//!
//! # Formula
//!
//! ```text
//! root_domain       = b"vitagene-state-root-v2"
//! leaf_domain       = b"vitagene-state-root-v2/leaf"
//! collection_domain = b"vitagene-state-root-v2/collection"
//!
//! leaf_digest(kind, key, value) =
//!     BLAKE3(leaf_domain || kind_le_u16
//!            || key_len_le_u32 || key
//!            || value_len_le_u32 || value)
//! collection_digest(kind, schema_version, leaves sorted by canonical key) =
//!     BLAKE3(collection_domain || kind_le_u16 || schema_version_le_u16
//!            || leaf_count_le_u32 || leaf_digest_1 || ... || leaf_digest_n)
//! descriptor = kind_le_u16 || schema_version_le_u16 || leaf_count_le_u32
//!              || collection_digest[32]
//! root = BLAKE3(root_domain || algorithm_version_le_u16
//!               || collection_count_le_u32
//!               || descriptor_1 || ... )   // sorted by collection kind
//! ```
//!
//! All required logical collections are always present in the root (empty
//! collections contribute `leaf_count = 0`). Keys are typed and sorted by
//! numeric value (signed field block coordinates use signed numeric ordering,
//! not raw little-endian byte comparison). Page/tile/chunk layout, collection
//! capacities, `HashMap`/insertion order, workers, caches, replay journal and
//! analytics do not enter the root.

use std::collections::BTreeMap;
use std::fmt;

use thiserror::Error;

use crate::error::ProtocolError;
use crate::ids::{Digest, to_hex};
use crate::snapshot_v2::WorldSnapshotV2;

/// Domain prefix separating `StateRootHash` v2 from all v1 hashes/objects.
pub const STATE_ROOT_V2_DOMAIN: &[u8] = b"vitagene-state-root-v2";
/// Domain prefix for one canonical logical leaf.
pub const STATE_ROOT_V2_LEAF_DOMAIN: &[u8] = b"vitagene-state-root-v2/leaf";
/// Domain prefix for one logical collection digest.
pub const STATE_ROOT_V2_COLLECTION_DOMAIN: &[u8] = b"vitagene-state-root-v2/collection";
/// Algorithm version embedded in the root preimage.
pub const STATE_ROOT_V2_ALGORITHM_VERSION: u16 = 2;
/// Logical schema version of every collection currently defined for root v2.
pub const STATE_ROOT_V2_COLLECTION_SCHEMA_VERSION: u16 = 1;
/// Fixed logical field block width in field cells (specification constant, not
/// runtime `chunk_size`).
pub const STATE_ROOT_V2_FIELD_BLOCK_WIDTH: u32 = 64;
/// Fixed logical field block height in field cells.
pub const STATE_ROOT_V2_FIELD_BLOCK_HEIGHT: u32 = 64;
/// Logical field layer code for the current buffer of base scalar channel 0.
/// Channel `c` current buffer uses `FIELD_LAYER_CHANNEL_CURRENT(c) = c * 2`;
/// next buffer uses `FIELD_LAYER_CHANNEL_NEXT(c) = c * 2 + 1`.
pub const FIELD_LAYER_FLOW: u16 = 44;
/// Logical field layer code for the organic fuel grid.
pub const FIELD_LAYER_ORGANIC_FUEL: u16 = 45;
/// Logical field layer code for the organic detritus grid.
pub const FIELD_LAYER_ORGANIC_DETRITUS: u16 = 46;
/// Schema identifier of state-root diff reports.
pub const STATE_ROOT_V2_DIFF_SCHEMA: &str = "vitagene.state-root-v2.diff";
/// Schema version of state-root diff reports.
pub const STATE_ROOT_V2_DIFF_SCHEMA_VERSION: u32 = 1;
/// Honest caveat attached to every first-divergence report.
pub const STATE_ROOT_V2_DIFF_HONESTY_CAVEAT: &str = "First divergent collection/leaf is the first difference in canonical root order at the compared snapshot boundary; it identifies where the logical states differ, not the earliest causal tick or the field that originally produced the divergence.";

/// Permanently reserved logical collection kinds for `StateRootHash` v2.
///
/// IDs are never reused. Adding a collection, changing a key/value layout or
/// changing ordering requires a new root domain/algorithm version and ADR.
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StateRootCollectionKind {
    WorldConfig = 1,
    SchedulerControl = 2,
    SchedulerCounters = 3,
    AuditLedger = 4,
    Allocator = 5,
    Cell = 6,
    VmState = 7,
    Bond = 8,
    TransmissionJunction = 9,
    Genome = 10,
    LineageEvent = 11,
    RngStream = 12,
    PhysicsState = 13,
    PhysicsBody = 14,
    FieldState = 15,
    FieldBlock = 16,
    PendingAction = 17,
    DivideRequest = 18,
    Heading = 19,
    PendingAttach = 20,
    PendingHgt = 21,
    Reinforcement = 22,
    Reservation = 23,
    OrganismComponent = 24,
    OrganismEdge = 25,
    CareerState = 26,
    CareerRecord = 27,
    InstructionCounter = 28,
}

impl StateRootCollectionKind {
    /// All required logical collections in canonical numeric order.
    pub const ALL: [StateRootCollectionKind; 28] = [
        Self::WorldConfig,
        Self::SchedulerControl,
        Self::SchedulerCounters,
        Self::AuditLedger,
        Self::Allocator,
        Self::Cell,
        Self::VmState,
        Self::Bond,
        Self::TransmissionJunction,
        Self::Genome,
        Self::LineageEvent,
        Self::RngStream,
        Self::PhysicsState,
        Self::PhysicsBody,
        Self::FieldState,
        Self::FieldBlock,
        Self::PendingAction,
        Self::DivideRequest,
        Self::Heading,
        Self::PendingAttach,
        Self::PendingHgt,
        Self::Reinforcement,
        Self::Reservation,
        Self::OrganismComponent,
        Self::OrganismEdge,
        Self::CareerState,
        Self::CareerRecord,
        Self::InstructionCounter,
    ];

    /// Resolves a permanent numeric collection ID.
    pub fn from_u16(value: u16) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_u16() == value)
    }

    /// Numeric permanent ID stored in the root preimage.
    pub const fn as_u16(self) -> u16 {
        self as u16
    }

    /// Stable lower-case name for diagnostics and reports.
    pub const fn name(self) -> &'static str {
        match self {
            Self::WorldConfig => "WorldConfig",
            Self::SchedulerControl => "SchedulerControl",
            Self::SchedulerCounters => "SchedulerCounters",
            Self::AuditLedger => "AuditLedger",
            Self::Allocator => "Allocator",
            Self::Cell => "Cell",
            Self::VmState => "VmState",
            Self::Bond => "Bond",
            Self::TransmissionJunction => "TransmissionJunction",
            Self::Genome => "Genome",
            Self::LineageEvent => "LineageEvent",
            Self::RngStream => "RngStream",
            Self::PhysicsState => "PhysicsState",
            Self::PhysicsBody => "PhysicsBody",
            Self::FieldState => "FieldState",
            Self::FieldBlock => "FieldBlock",
            Self::PendingAction => "PendingAction",
            Self::DivideRequest => "DivideRequest",
            Self::Heading => "Heading",
            Self::PendingAttach => "PendingAttach",
            Self::PendingHgt => "PendingHgt",
            Self::Reinforcement => "Reinforcement",
            Self::Reservation => "Reservation",
            Self::OrganismComponent => "OrganismComponent",
            Self::OrganismEdge => "OrganismEdge",
            Self::CareerState => "CareerState",
            Self::CareerRecord => "CareerRecord",
            Self::InstructionCounter => "InstructionCounter",
        }
    }

    /// Logical schema version of this collection for root v2.
    pub const fn schema_version(self) -> u16 {
        STATE_ROOT_V2_COLLECTION_SCHEMA_VERSION
    }

    fn is_singleton(self) -> bool {
        matches!(
            self,
            Self::WorldConfig
                | Self::SchedulerControl
                | Self::SchedulerCounters
                | Self::AuditLedger
                | Self::PhysicsState
                | Self::FieldState
                | Self::CareerState
        )
    }

    fn is_pair_keyed(self) -> bool {
        matches!(
            self,
            Self::PendingAction | Self::OrganismEdge | Self::InstructionCounter
        )
    }

    fn accepts_key(self, key: LogicalKeyV2) -> bool {
        if self.is_singleton() {
            matches!(key, LogicalKeyV2::Singleton)
        } else if self.is_pair_keyed() {
            matches!(key, LogicalKeyV2::Pair(_, _))
        } else if self == Self::FieldBlock {
            matches!(key, LogicalKeyV2::FieldBlock { .. })
        } else {
            matches!(key, LogicalKeyV2::Id(_))
        }
    }
}

/// Stable logical field layer code for a scalar/signal channel current buffer.
pub const fn field_layer_channel_current(channel_index: u16) -> u16 {
    channel_index * 2
}

/// Stable logical field layer code for a scalar/signal channel next buffer.
pub const fn field_layer_channel_next(channel_index: u16) -> u16 {
    channel_index * 2 + 1
}

/// Typed canonical logical key for one root collection leaf.
///
/// Ordering is by Rust derived numeric order (singleton < id < pair < signed
/// field block tuple), not by raw little-endian key bytes. Key bytes themselves
/// are canonical little-endian fixed-width encodings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LogicalKeyV2 {
    /// Empty key for singleton collections.
    Singleton,
    /// Single unsigned identifier (`CellId`, `BondId`, `GenomeId`, event id,
    /// stream id, allocator kind, reservation id, ...).
    Id(u64),
    /// Canonical tuple key `(first, second)` (FIFO queue index, organism edge
    /// endpoints, instruction counter scope/cell).
    Pair(u64, u64),
    /// Logical field block key: stable layer code plus signed block origin.
    FieldBlock {
        layer: u16,
        block_y: i64,
        block_x: i64,
    },
}

impl LogicalKeyV2 {
    /// Canonical little-endian key bytes used in the leaf preimage.
    pub fn encode(&self) -> Vec<u8> {
        match *self {
            Self::Singleton => Vec::new(),
            Self::Id(id) => id.to_le_bytes().to_vec(),
            Self::Pair(first, second) => {
                let mut out = Vec::with_capacity(16);
                out.extend_from_slice(&first.to_le_bytes());
                out.extend_from_slice(&second.to_le_bytes());
                out
            }
            Self::FieldBlock {
                layer,
                block_y,
                block_x,
            } => {
                let mut out = Vec::with_capacity(18);
                out.extend_from_slice(&layer.to_le_bytes());
                out.extend_from_slice(&block_y.to_le_bytes());
                out.extend_from_slice(&block_x.to_le_bytes());
                out
            }
        }
    }

    /// Lowercase hex of the canonical key bytes for reports.
    pub fn to_hex(&self) -> String {
        to_hex(&self.encode())
    }
}

/// Typed errors of the `StateRootHash` v2 API.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum StateRootV2Error {
    /// Underlying snapshot codec/validation error.
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
    /// Root algorithm/domain version is not supported by this build.
    #[error("unsupported state root algorithm version: {0}")]
    UnsupportedAlgorithmVersion(u16),
    /// Unknown permanent collection kind ID.
    #[error("unknown state root collection kind: {0}")]
    UnknownCollectionKind(u16),
    /// Required logical collection was absent from input.
    #[error("missing required state root collection: {0}")]
    MissingCollection(&'static str),
    /// Duplicate logical collection in input.
    #[error("duplicate state root collection: {0}")]
    DuplicateCollection(&'static str),
    /// Collection schema version is not supported by this root version.
    #[error("unsupported schema version {version} for state root collection {collection}")]
    UnsupportedCollectionSchemaVersion {
        collection: &'static str,
        version: u16,
    },
    /// Two leaves shared the same canonical key inside one collection.
    #[error("duplicate key in state root collection {collection}: {key}")]
    DuplicateKey {
        collection: &'static str,
        key: String,
    },
    /// Key shape was not valid for the target collection.
    #[error("non-canonical key for state root collection {collection}")]
    NonCanonicalKey { collection: &'static str },
    /// A required authoritative field/collection could not be captured.
    #[error("snapshot incomplete for state root v2: {field}")]
    SnapshotIncomplete { field: String },
    /// Snapshot logic is internally inconsistent for root leaf construction.
    #[error("invalid logical state for state root v2: {0}")]
    InvalidLogicalState(String),
    /// A length did not fit the `u32` canonical prefix.
    #[error("length overflow for {0}")]
    LengthOverflow(&'static str),
}

/// Computed digest descriptor for one logical collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateRootCollectionV2 {
    pub kind: StateRootCollectionKind,
    pub schema_version: u16,
    pub leaf_count: u32,
    pub digest: Digest,
}

/// Result of computing the placement-independent logical state root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateRootV2 {
    algorithm_version: u16,
    collections: Vec<StateRootCollectionV2>,
    root: Digest,
}

impl StateRootV2 {
    /// Computes the root from a v2 snapshot DTO.
    pub fn from_snapshot(snapshot: &WorldSnapshotV2) -> Result<Self, StateRootV2Error> {
        crate::state_root_v2::snapshot::compute_from_snapshot(snapshot)
    }

    /// Algorithm version embedded in this root (`2`).
    pub const fn algorithm_version(&self) -> u16 {
        self.algorithm_version
    }

    /// Canonical 256-bit logical state root.
    pub const fn root(&self) -> Digest {
        self.root
    }

    /// Alias of [`StateRootV2::root`].
    pub const fn digest(&self) -> Digest {
        self.root
    }

    /// Lowercase hex of the root digest.
    pub fn root_hex(&self) -> String {
        self.root.to_hex()
    }

    /// Collection descriptors in canonical numeric kind order.
    pub fn collections(&self) -> &[StateRootCollectionV2] {
        &self.collections
    }

    /// Looks up one collection descriptor by kind.
    pub fn collection(&self, kind: StateRootCollectionKind) -> Option<&StateRootCollectionV2> {
        self.collections.iter().find(|entry| entry.kind == kind)
    }

    /// Validates a requested algorithm version before decoding/comparing.
    pub fn verify_algorithm_version(version: u16) -> Result<(), StateRootV2Error> {
        if version == STATE_ROOT_V2_ALGORITHM_VERSION {
            Ok(())
        } else {
            Err(StateRootV2Error::UnsupportedAlgorithmVersion(version))
        }
    }

    /// First collection descriptor difference between two computed roots.
    pub fn first_collection_divergence(&self, other: &Self) -> Option<CollectionDivergence> {
        if self.algorithm_version != other.algorithm_version {
            return Some(CollectionDivergence {
                kind: StateRootCollectionKind::WorldConfig,
                collection_name: "algorithm",
                divergence: "algorithm_version_changed",
                left_schema_version: None,
                right_schema_version: None,
                left_leaf_count: None,
                right_leaf_count: None,
                left_digest: None,
                right_digest: None,
            });
        }
        for kind in StateRootCollectionKind::ALL {
            let left = self.collection(kind);
            let right = other.collection(kind);
            if left == right {
                continue;
            }
            return Some(match (left, right) {
                (Some(left), Some(right)) => {
                    let divergence = if left.schema_version != right.schema_version {
                        "schema_version_changed"
                    } else if left.leaf_count != right.leaf_count {
                        "leaf_count_changed"
                    } else {
                        "digest_changed"
                    };
                    CollectionDivergence {
                        kind,
                        collection_name: kind.name(),
                        divergence,
                        left_schema_version: Some(left.schema_version),
                        right_schema_version: Some(right.schema_version),
                        left_leaf_count: Some(left.leaf_count),
                        right_leaf_count: Some(right.leaf_count),
                        left_digest: Some(left.digest),
                        right_digest: Some(right.digest),
                    }
                }
                (Some(left), None) => CollectionDivergence {
                    kind,
                    collection_name: kind.name(),
                    divergence: "missing_in_right",
                    left_schema_version: Some(left.schema_version),
                    right_schema_version: None,
                    left_leaf_count: Some(left.leaf_count),
                    right_leaf_count: None,
                    left_digest: Some(left.digest),
                    right_digest: None,
                },
                (None, Some(right)) => CollectionDivergence {
                    kind,
                    collection_name: kind.name(),
                    divergence: "missing_in_left",
                    left_schema_version: None,
                    right_schema_version: Some(right.schema_version),
                    left_leaf_count: None,
                    right_leaf_count: Some(right.leaf_count),
                    left_digest: None,
                    right_digest: Some(right.digest),
                },
                (None, None) => unreachable!("equal collections skipped above"),
            });
        }
        if self.root != other.root {
            // Defensive: same descriptors but different root cannot happen
            // unless the master domain/algorithm changed; report explicitly.
            return Some(CollectionDivergence {
                kind: StateRootCollectionKind::WorldConfig,
                collection_name: "root",
                divergence: "root_changed",
                left_schema_version: None,
                right_schema_version: None,
                left_leaf_count: None,
                right_leaf_count: None,
                left_digest: Some(self.root),
                right_digest: Some(other.root),
            });
        }
        None
    }
}

impl fmt::Display for StateRootV2 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.root.to_hex())
    }
}

/// One collection-level divergence descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionDivergence {
    pub kind: StateRootCollectionKind,
    pub collection_name: &'static str,
    /// `algorithm_version_changed`, `schema_version_changed`,
    /// `leaf_count_changed`, `digest_changed`, `missing_in_left`,
    /// `missing_in_right` or `root_changed`.
    pub divergence: &'static str,
    pub left_schema_version: Option<u16>,
    pub right_schema_version: Option<u16>,
    pub left_leaf_count: Option<u32>,
    pub right_leaf_count: Option<u32>,
    pub left_digest: Option<Digest>,
    pub right_digest: Option<Digest>,
}

/// One leaf-level divergence descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateRootLeafDivergence {
    pub collection: StateRootCollectionKind,
    pub collection_name: &'static str,
    pub schema_version_left: Option<u16>,
    pub schema_version_right: Option<u16>,
    pub key: LogicalKeyV2,
    pub key_hex: String,
    /// `schema_version_changed`, `value_changed`, `missing_in_left` or
    /// `missing_in_right`.
    pub divergence: &'static str,
    pub left_leaf_digest: Option<Digest>,
    pub right_leaf_digest: Option<Digest>,
}

/// Deterministic first-divergence report for two logical states.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateRootV2DiffReport {
    pub schema: &'static str,
    pub schema_version: u32,
    pub left_root: Digest,
    pub right_root: Digest,
    pub equal: bool,
    pub first_collection_divergence: Option<CollectionDivergence>,
    pub first_leaf_divergence: Option<StateRootLeafDivergence>,
    pub honesty_caveat: &'static str,
}

impl StateRootV2DiffReport {
    /// Deterministic human-readable text form.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "state-root-v2 diff: equal={} left_root={} right_root={}\n",
            self.equal,
            self.left_root.to_hex(),
            self.right_root.to_hex()
        ));
        match &self.first_collection_divergence {
            Some(div) => out.push_str(&format!(
                "first_collection_divergence: kind={} name={} divergence={}\n",
                div.kind.as_u16(),
                div.collection_name,
                div.divergence
            )),
            None => out.push_str("first_collection_divergence: none\n"),
        }
        match &self.first_leaf_divergence {
            Some(div) => out.push_str(&format!(
                "first_leaf_divergence: collection={} key={} divergence={} left_leaf={} right_leaf={}\n",
                div.collection_name,
                div.key_hex,
                div.divergence,
                div.left_leaf_digest
                    .map(|d| d.to_hex())
                    .unwrap_or_else(|| "none".to_owned()),
                div.right_leaf_digest
                    .map(|d| d.to_hex())
                    .unwrap_or_else(|| "none".to_owned())
            )),
            None => out.push_str("first_leaf_divergence: none\n"),
        }
        out.push_str(&format!("caveat: {}\n", self.honesty_caveat));
        out
    }

    /// Deterministic pretty JSON form (trailing newline included).
    pub fn to_json_pretty(&self) -> String {
        let collection = self.first_collection_divergence.as_ref().map(|div| {
            serde_json::json!({
                "kind": div.kind.as_u16(),
                "name": div.collection_name,
                "divergence": div.divergence,
                "left_schema_version": div.left_schema_version,
                "right_schema_version": div.right_schema_version,
                "left_leaf_count": div.left_leaf_count,
                "right_leaf_count": div.right_leaf_count,
                "left_digest": div.left_digest.map(|d| d.to_hex()),
                "right_digest": div.right_digest.map(|d| d.to_hex()),
            })
        });
        let leaf = self.first_leaf_divergence.as_ref().map(|div| {
            serde_json::json!({
                "collection_kind": div.collection.as_u16(),
                "collection": div.collection_name,
                "schema_version_left": div.schema_version_left,
                "schema_version_right": div.schema_version_right,
                "key_hex": div.key_hex,
                "divergence": div.divergence,
                "left_leaf_digest": div.left_leaf_digest.map(|d| d.to_hex()),
                "right_leaf_digest": div.right_leaf_digest.map(|d| d.to_hex()),
            })
        });
        let value = serde_json::json!({
            "schema": self.schema,
            "schema_version": self.schema_version,
            "equal": self.equal,
            "left_root": self.left_root.to_hex(),
            "right_root": self.right_root.to_hex(),
            "first_collection_divergence": collection,
            "first_leaf_divergence": leaf,
            "honesty_caveat": self.honesty_caveat,
        });
        let mut text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_owned());
        text.push('\n');
        text
    }
}

/// Low-level collection input for formula/golden tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateRootCollectionInputV2 {
    pub kind: StateRootCollectionKind,
    pub schema_version: u16,
    pub leaves: Vec<(LogicalKeyV2, Vec<u8>)>,
}

/// Computes a root from explicit collection inputs using the v2 formula.
///
/// Input collection order and leaf order are normalized: collections are
/// sorted by kind and leaves by typed canonical key. Missing required
/// collections, duplicate collections/keys, wrong key shapes and unsupported
/// schema/algorithm versions are rejected with typed errors.
pub fn compute_state_root_v2_from_collections(
    algorithm_version: u16,
    collections: &[StateRootCollectionInputV2],
) -> Result<StateRootV2, StateRootV2Error> {
    StateRootV2::verify_algorithm_version(algorithm_version)?;
    let mut by_kind: BTreeMap<StateRootCollectionKind, &StateRootCollectionInputV2> =
        BTreeMap::new();
    for collection in collections {
        if by_kind.insert(collection.kind, collection).is_some() {
            return Err(StateRootV2Error::DuplicateCollection(
                collection.kind.name(),
            ));
        }
    }
    let mut leaves_by_kind: BTreeMap<StateRootCollectionKind, BTreeMap<LogicalKeyV2, Vec<u8>>> =
        BTreeMap::new();
    for kind in StateRootCollectionKind::ALL {
        let input = by_kind
            .get(&kind)
            .ok_or(StateRootV2Error::MissingCollection(kind.name()))?;
        if input.schema_version != kind.schema_version() {
            return Err(StateRootV2Error::UnsupportedCollectionSchemaVersion {
                collection: kind.name(),
                version: input.schema_version,
            });
        }
        let mut leaves = BTreeMap::new();
        for (key, value) in &input.leaves {
            if !kind.accepts_key(*key) {
                return Err(StateRootV2Error::NonCanonicalKey {
                    collection: kind.name(),
                });
            }
            if leaves.insert(*key, value.clone()).is_some() {
                return Err(StateRootV2Error::DuplicateKey {
                    collection: kind.name(),
                    key: key.to_hex(),
                });
            }
        }
        leaves_by_kind.insert(kind, leaves);
    }
    compute_leaf_maps(&leaves_by_kind)
}

pub(crate) fn compute_leaf_maps(
    leaves_by_kind: &BTreeMap<StateRootCollectionKind, BTreeMap<LogicalKeyV2, Vec<u8>>>,
) -> Result<StateRootV2, StateRootV2Error> {
    let mut collections = Vec::with_capacity(StateRootCollectionKind::ALL.len());
    for kind in StateRootCollectionKind::ALL {
        let leaves = leaves_by_kind
            .get(&kind)
            .ok_or(StateRootV2Error::MissingCollection(kind.name()))?;
        let leaf_count = u32::try_from(leaves.len())
            .map_err(|_| StateRootV2Error::LengthOverflow("leaf_count"))?;
        let schema_version = kind.schema_version();
        let mut hasher = blake3::Hasher::new();
        hasher.update(STATE_ROOT_V2_COLLECTION_DOMAIN);
        hasher.update(&kind.as_u16().to_le_bytes());
        hasher.update(&schema_version.to_le_bytes());
        hasher.update(&leaf_count.to_le_bytes());
        for (key, value) in leaves {
            let key_bytes = key.encode();
            let key_len = u32::try_from(key_bytes.len())
                .map_err(|_| StateRootV2Error::LengthOverflow("key"))?;
            let value_len = u32::try_from(value.len())
                .map_err(|_| StateRootV2Error::LengthOverflow("value"))?;
            let mut leaf = blake3::Hasher::new();
            leaf.update(STATE_ROOT_V2_LEAF_DOMAIN);
            leaf.update(&kind.as_u16().to_le_bytes());
            leaf.update(&key_len.to_le_bytes());
            leaf.update(&key_bytes);
            leaf.update(&value_len.to_le_bytes());
            leaf.update(value);
            hasher.update(leaf.finalize().as_bytes());
        }
        let digest = Digest::from_bytes(*hasher.finalize().as_bytes());
        collections.push(StateRootCollectionV2 {
            kind,
            schema_version,
            leaf_count,
            digest,
        });
    }

    let collection_count = u32::try_from(collections.len())
        .map_err(|_| StateRootV2Error::LengthOverflow("collection_count"))?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(STATE_ROOT_V2_DOMAIN);
    hasher.update(&STATE_ROOT_V2_ALGORITHM_VERSION.to_le_bytes());
    hasher.update(&collection_count.to_le_bytes());
    for collection in &collections {
        hasher.update(&collection.kind.as_u16().to_le_bytes());
        hasher.update(&collection.schema_version.to_le_bytes());
        hasher.update(&collection.leaf_count.to_le_bytes());
        hasher.update(collection.digest.as_bytes());
    }
    let root = Digest::from_bytes(*hasher.finalize().as_bytes());
    Ok(StateRootV2 {
        algorithm_version: STATE_ROOT_V2_ALGORITHM_VERSION,
        collections,
        root,
    })
}

/// Convenience builder for golden vectors and deterministic tooling.
#[derive(Debug, Clone)]
pub struct StateRootV2Builder {
    leaves_by_kind: BTreeMap<StateRootCollectionKind, BTreeMap<LogicalKeyV2, Vec<u8>>>,
}

impl Default for StateRootV2Builder {
    fn default() -> Self {
        Self::new()
    }
}

impl StateRootV2Builder {
    /// Starts with all required collections present and empty.
    pub fn new() -> Self {
        let mut leaves_by_kind = BTreeMap::new();
        for kind in StateRootCollectionKind::ALL {
            leaves_by_kind.insert(kind, BTreeMap::new());
        }
        Self { leaves_by_kind }
    }

    /// Adds one canonical leaf. Duplicate keys are rejected, not overwritten.
    pub fn add_leaf(
        &mut self,
        kind: StateRootCollectionKind,
        key: LogicalKeyV2,
        value: Vec<u8>,
    ) -> Result<(), StateRootV2Error> {
        if !kind.accepts_key(key) {
            return Err(StateRootV2Error::NonCanonicalKey {
                collection: kind.name(),
            });
        }
        let collection = self
            .leaves_by_kind
            .get_mut(&kind)
            .ok_or(StateRootV2Error::MissingCollection(kind.name()))?;
        if collection.insert(key, value).is_some() {
            return Err(StateRootV2Error::DuplicateKey {
                collection: kind.name(),
                key: key.to_hex(),
            });
        }
        Ok(())
    }

    /// Computes the final root and collection digests.
    pub fn build(self) -> Result<StateRootV2, StateRootV2Error> {
        compute_leaf_maps(&self.leaves_by_kind)
    }
}

/// Computes the placement-independent root directly from a v2 snapshot.
pub fn state_root_v2(snapshot: &WorldSnapshotV2) -> Result<StateRootV2, StateRootV2Error> {
    StateRootV2::from_snapshot(snapshot)
}

/// Computes a deterministic first-divergence report between two snapshots.
pub fn diff_state_root_v2(
    left: &WorldSnapshotV2,
    right: &WorldSnapshotV2,
) -> Result<StateRootV2DiffReport, StateRootV2Error> {
    let left_leaves = crate::state_root_v2::snapshot::collect_leaves(left)?;
    let right_leaves = crate::state_root_v2::snapshot::collect_leaves(right)?;
    let left_root = compute_leaf_maps(&left_leaves)?;
    let right_root = compute_leaf_maps(&right_leaves)?;
    let first_collection_divergence = left_root.first_collection_divergence(&right_root);
    let mut first_leaf_divergence = None;
    for kind in StateRootCollectionKind::ALL {
        let empty = BTreeMap::new();
        let left_collection = left_leaves.get(&kind).unwrap_or(&empty);
        let right_collection = right_leaves.get(&kind).unwrap_or(&empty);
        if left_collection == right_collection {
            continue;
        }
        let mut keys: Vec<LogicalKeyV2> = left_collection
            .keys()
            .chain(right_collection.keys())
            .copied()
            .collect();
        keys.sort();
        keys.dedup();
        for key in keys {
            let left_value = left_collection.get(&key);
            let right_value = right_collection.get(&key);
            if left_value == right_value {
                continue;
            }
            let left_leaf = left_value.map(|value| leaf_digest(kind, key, value));
            let right_leaf = right_value.map(|value| leaf_digest(kind, key, value));
            let divergence = match (left_value, right_value) {
                (Some(_), Some(_)) => "value_changed",
                (Some(_), None) => "missing_in_right",
                (None, Some(_)) => "missing_in_left",
                (None, None) => unreachable!(),
            };
            first_leaf_divergence = Some(StateRootLeafDivergence {
                collection: kind,
                collection_name: kind.name(),
                schema_version_left: Some(kind.schema_version()),
                schema_version_right: Some(kind.schema_version()),
                key,
                key_hex: key.to_hex(),
                divergence,
                left_leaf_digest: left_leaf,
                right_leaf_digest: right_leaf,
            });
            break;
        }
        if first_leaf_divergence.is_some() {
            break;
        }
    }
    Ok(StateRootV2DiffReport {
        schema: STATE_ROOT_V2_DIFF_SCHEMA,
        schema_version: STATE_ROOT_V2_DIFF_SCHEMA_VERSION,
        left_root: left_root.root(),
        right_root: right_root.root(),
        equal: left_root.root() == right_root.root(),
        first_collection_divergence,
        first_leaf_divergence,
        honesty_caveat: STATE_ROOT_V2_DIFF_HONESTY_CAVEAT,
    })
}

pub(crate) fn leaf_digest(
    kind: StateRootCollectionKind,
    key: LogicalKeyV2,
    value: &[u8],
) -> Digest {
    let key_bytes = key.encode();
    let mut leaf = blake3::Hasher::new();
    leaf.update(STATE_ROOT_V2_LEAF_DOMAIN);
    leaf.update(&kind.as_u16().to_le_bytes());
    leaf.update(&(key_bytes.len() as u32).to_le_bytes());
    leaf.update(&key_bytes);
    leaf.update(&(value.len() as u32).to_le_bytes());
    leaf.update(value);
    Digest::from_bytes(*leaf.finalize().as_bytes())
}

impl WorldSnapshotV2 {
    /// Computes the placement-independent `StateRootHash` v2 for this snapshot.
    pub fn state_root_v2(&self) -> Result<StateRootV2, StateRootV2Error> {
        StateRootV2::from_snapshot(self)
    }
}

mod fields;
mod snapshot;

//! Semantic Level-of-Detail (LOD) v0 read-only reports.
//!
//! This module is an agent/heads-up UI view over already tracked scheduler
//! state. It never mutates the simulation, never consumes RNG and never
//! changes [`Simulation::state_hash`]. The ladder is explicit:
//!
//! * **L0 `world`** — population/conservation summary, derived mean energy,
//!   birth-depth aggregates and organism count; untracked fields are reported
//!   as `Unavailable` with a reason.
//! * **L1 `chunks`** — deterministic per-chunk aggregates over the world chunk
//!   grid (including empty chunks) sorted ascending by `(chunk_x, chunk_y)`.
//! * **L2 `cells`** — paginated cells sorted ascending by `CellId`; `limit` is
//!   validated to `1..=4096` (default 256) and `offset` is a simple row offset.
//! * **L3 `cell_detail`** — one cell projection (explicitly requested or the
//!   lowest live `CellId`) with tracked pools plus honest `Unavailable`
//!   entries for fields not exposed by scheduler v0.
//!
//! # JSON conventions
//!
//! * Plain fields are direct projections of tracked state.
//! * Computed/converted values use [`LodValue::Available`] with
//!   `derived: true`; missing/untracked values use [`LodValue::Unavailable`]
//!   with a stable reason string instead of a fabricated zero.
//! * Energy is reported in raw Q16.16 (`1u = 256 raw`, `1E = 65_536 raw`);
//!   `energy_e_q16` is the raw Q16.16 value in `E` units. Matter pools are raw
//!   Q16.16 `q` (`1q = 65_536 raw`). Genomes are referenced by a lowercase hex
//!   BLAKE3 digest prefix of [`LOD_GENOME_PREFIX_HEX_LEN`] characters.

use std::collections::BTreeMap;

use serde::Serialize;
use vitagene_cell::LifecycleState;
use vitagene_cell::units::{E_RAW, Q_RAW, U_RAW, raw_to_u_floor};
use vitagene_core::{CellId, GenomeId};

use crate::sim::Simulation;

mod report;
pub use report::build_lod_report;

/// Schema identifier of semantic LOD JSON documents.
pub const LOD_SCHEMA: &str = "vitagene.semantic-lod";
/// Version of the semantic LOD layout.
pub const LOD_SCHEMA_VERSION: u32 = 1;
/// Default page limit for L2 cells.
pub const LOD_DEFAULT_CELL_LIMIT: u32 = 256;
/// Maximum accepted page limit for L2 cells (matches protocol v1 pages).
pub const LOD_MAX_CELL_LIMIT: u32 = 4_096;
/// Number of lowercase hex characters used for genome digest prefixes.
pub const LOD_GENOME_PREFIX_HEX_LEN: usize = 16;

/// Explicit semantic LOD levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LodLevel {
    /// L0 world summary and conservation overview.
    World,
    /// L1 deterministic per-chunk aggregates.
    Chunks,
    /// L2 paginated cell list.
    Cells,
    /// L3 single-cell detail projection.
    CellDetail,
}

impl LodLevel {
    /// All supported levels in ascending order.
    pub const ALL: [LodLevel; 4] = [
        LodLevel::World,
        LodLevel::Chunks,
        LodLevel::Cells,
        LodLevel::CellDetail,
    ];

    /// Numeric level (`0..=3`).
    pub const fn number(self) -> u8 {
        match self {
            LodLevel::World => 0,
            LodLevel::Chunks => 1,
            LodLevel::Cells => 2,
            LodLevel::CellDetail => 3,
        }
    }

    /// Stable snake_case level name.
    pub const fn name(self) -> &'static str {
        match self {
            LodLevel::World => "world",
            LodLevel::Chunks => "chunks",
            LodLevel::Cells => "cells",
            LodLevel::CellDetail => "cell_detail",
        }
    }

    /// Parses a numeric level (`0..=3`) or a level name.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "0" | "world" | "l0" => Some(LodLevel::World),
            "1" | "chunks" | "chunk" | "regions" | "l1" => Some(LodLevel::Chunks),
            "2" | "cells" | "cell_page" | "l2" => Some(LodLevel::Cells),
            "3" | "cell_detail" | "detail" | "l3" => Some(LodLevel::CellDetail),
            _ => None,
        }
    }

    /// Converts a numeric level into [`LodLevel`].
    pub const fn from_number(value: u8) -> Option<Self> {
        match value {
            0 => Some(LodLevel::World),
            1 => Some(LodLevel::Chunks),
            2 => Some(LodLevel::Cells),
            3 => Some(LodLevel::CellDetail),
            _ => None,
        }
    }
}

impl TryFrom<u8> for LodLevel {
    type Error = LodError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::from_number(value).ok_or(LodError::InvalidLevel(value))
    }
}

/// Invalid LOD query parameters.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LodError {
    /// Level is outside `0..=3`.
    #[error("invalid LOD level {0}: expected 0..=3")]
    InvalidLevel(u8),
    /// Cell page limit is zero or exceeds [`LOD_MAX_CELL_LIMIT`].
    #[error("invalid LOD cell page limit {0}: expected 1..={LOD_MAX_CELL_LIMIT}")]
    InvalidLimit(u32),
}

/// Read-only LOD request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LodQuery {
    /// Requested level.
    pub level: LodLevel,
    /// Row offset for L2 cells.
    pub offset: u32,
    /// Page limit for L2 cells (`1..=LOD_MAX_CELL_LIMIT`).
    pub limit: u32,
    /// Optional target cell for L3 cell detail.
    pub cell_id: Option<CellId>,
}

impl Default for LodQuery {
    fn default() -> Self {
        Self::world()
    }
}

impl LodQuery {
    /// L0 world query.
    pub const fn world() -> Self {
        Self {
            level: LodLevel::World,
            offset: 0,
            limit: LOD_DEFAULT_CELL_LIMIT,
            cell_id: None,
        }
    }

    /// L1 chunk-query.
    pub const fn chunks() -> Self {
        Self {
            level: LodLevel::Chunks,
            offset: 0,
            limit: LOD_DEFAULT_CELL_LIMIT,
            cell_id: None,
        }
    }

    /// L2 cells page query.
    pub const fn cells(offset: u32, limit: u32) -> Self {
        Self {
            level: LodLevel::Cells,
            offset,
            limit,
            cell_id: None,
        }
    }

    /// L3 cell detail query (lowest live `CellId` when `cell_id` is `None`).
    pub const fn cell_detail(cell_id: Option<CellId>) -> Self {
        Self {
            level: LodLevel::CellDetail,
            offset: 0,
            limit: LOD_DEFAULT_CELL_LIMIT,
            cell_id,
        }
    }

    /// Query with default page fields for a level.
    pub const fn for_level(level: LodLevel) -> Self {
        Self {
            level,
            offset: 0,
            limit: LOD_DEFAULT_CELL_LIMIT,
            cell_id: None,
        }
    }

    /// Validates query limits.
    pub fn validate(&self) -> Result<(), LodError> {
        if self.limit == 0 || self.limit > LOD_MAX_CELL_LIMIT {
            return Err(LodError::InvalidLimit(self.limit));
        }
        Ok(())
    }
}

/// A tracked or derived value, or an explicit unavailability reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LodValue<T> {
    /// Value is available; `derived` is true when computed for the view.
    Available {
        /// Actual value.
        value: T,
        /// True when computed/aggregated/converted, not stored directly.
        derived: bool,
    },
    /// Value is not available; never fabricated as zero.
    Unavailable {
        /// Stable human-readable reason.
        reason: &'static str,
    },
}

impl<T> LodValue<T> {
    /// Direct projection of tracked state.
    pub fn tracked(value: T) -> Self {
        LodValue::Available {
            value,
            derived: false,
        }
    }

    /// Computed/aggregated/converted value.
    pub fn derived(value: T) -> Self {
        LodValue::Available {
            value,
            derived: true,
        }
    }

    /// Explicit unavailability with a reason.
    pub const fn unavailable(reason: &'static str) -> Self {
        LodValue::Unavailable { reason }
    }

    /// True when a value is present.
    pub const fn is_available(&self) -> bool {
        matches!(self, LodValue::Available { .. })
    }

    /// Borrows the contained value when available.
    pub const fn as_value(&self) -> Option<&T> {
        match self {
            LodValue::Available { value, .. } => Some(value),
            LodValue::Unavailable { .. } => None,
        }
    }
}

/// A field that is not tracked/available in the current LOD v0 view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct UnavailableField {
    /// Field name.
    pub field: &'static str,
    /// Why the field is unavailable.
    pub reason: &'static str,
}

/// Explicit unit conventions of the report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LodUnits {
    /// Raw energy integer units per `u`.
    pub energy_raw_per_u: i64,
    /// Raw energy integer units per `E`.
    pub energy_raw_per_e: i64,
    /// Raw matter integer units per `q`.
    pub matter_raw_per_q: i64,
    /// Fixed-point note for consumers.
    pub representation: &'static str,
}

impl LodUnits {
    /// v1 unit table.
    pub const fn v1() -> Self {
        Self {
            energy_raw_per_u: U_RAW,
            energy_raw_per_e: E_RAW,
            matter_raw_per_q: Q_RAW,
            representation: "integer Q16.16 raw fixed point; energy_e_q16 equals raw in E units; positions/radii are raw Q16.16 world units",
        }
    }
}

/// Derived energy reading in explicit raw/u/E units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct EnergyReading {
    /// Raw Q16.16 energy.
    pub raw: i64,
    /// Energy in integer `u` (floor toward zero).
    pub u: i64,
    /// Energy in `E` as Q16.16 (same numeric encoding as `raw`).
    pub e_q16: i64,
}

impl EnergyReading {
    /// Builds a reading from raw Q16.16 energy.
    pub const fn from_raw(raw: i64) -> Self {
        Self {
            raw,
            u: raw_to_u_floor(raw),
            e_q16: raw,
        }
    }
}

/// Raw fixed-point 2D vector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Vec2Raw {
    /// X component (Q16.16 raw).
    pub x_raw: i32,
    /// Y component (Q16.16 raw).
    pub y_raw: i32,
}

/// Cell bounds in raw Q16.16 world coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct BoundsLod {
    /// Minimum X extent including radius.
    pub min_x_raw: i32,
    /// Minimum Y extent including radius.
    pub min_y_raw: i32,
    /// Maximum X extent including radius.
    pub max_x_raw: i32,
    /// Maximum Y extent including radius.
    pub max_y_raw: i32,
    /// Largest radius observed.
    pub max_radius_raw: i32,
}

impl From<crate::audit::WorldBounds> for BoundsLod {
    fn from(bounds: crate::audit::WorldBounds) -> Self {
        Self {
            min_x_raw: bounds.min_x_raw,
            min_y_raw: bounds.min_y_raw,
            max_x_raw: bounds.max_x_raw,
            max_y_raw: bounds.max_y_raw,
            max_radius_raw: bounds.max_radius_raw,
        }
    }
}

/// Top-level semantic LOD report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LodReport {
    /// Fixed schema identifier.
    pub schema: &'static str,
    /// Schema version.
    pub schema_version: u32,
    /// Numeric level (`0..=3`).
    pub level: u8,
    /// Stable level name.
    pub level_name: &'static str,
    /// Always true: computing this report is read-only.
    pub read_only: bool,
    /// Always false: this is a derived view, not simulation state.
    pub authoritative: bool,
    /// Reported committed tick.
    pub tick: u64,
    /// Canonical state hash at the reported tick (hex).
    pub state_hash: String,
    /// Explicit unit table.
    pub units: LodUnits,
    /// Level-specific payload.
    pub data: LodData,
}

/// Level-specific LOD payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum LodData {
    /// L0 world summary.
    World(WorldLod),
    /// L1 chunk aggregates.
    Chunks(ChunksLod),
    /// L2 cell page.
    Cells(CellsLod),
    /// L3 cell detail.
    CellDetail(CellDetailLod),
}

/// L0 world summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorldLod {
    /// Live cells.
    pub live_cells: u32,
    /// Successful divisions since genesis.
    pub births: u64,
    /// Deaths since genesis.
    pub deaths: u64,
    /// Interned genomes.
    pub genomes: usize,
    /// Registered lineage nodes.
    pub lineage_nodes: usize,
    /// Active bonds.
    pub bonds: usize,
    /// Free energy inside cells (raw Q16.16).
    pub free_energy_raw: i64,
    /// Total tracked matter (raw q).
    pub matter_total_raw: i64,
    /// Cumulative heat sink (raw Q16.16).
    pub heat_raw: i64,
    /// Cumulative external energy input (raw Q16.16).
    pub external_energy_input_raw: i64,
    /// Matter audit residual (raw q); zero means closed.
    pub matter_residual_raw: i64,
    /// Energy audit residual (raw Q16.16); zero means closed.
    pub energy_residual_raw: i64,
    /// True when both audit residuals are zero.
    pub balanced: bool,
    /// Live-cell bounds; `None` when the population is empty.
    pub bounds: Option<BoundsLod>,
    /// Mean free energy per live cell (derived); unavailable when empty.
    pub mean_energy: LodValue<EnergyReading>,
    /// Maximum live-cell birth depth (derived); unavailable when empty.
    pub max_birth_depth: LodValue<u32>,
    /// Exact doubled median birth depth of live cells (derived).
    pub median_birth_depth_x2: LodValue<u64>,
    /// Connected-component count from the component tracker (derived).
    pub organism_count: LodValue<u32>,
    /// Species clustering count (not tracked in scheduler v1).
    pub species_count: LodValue<u32>,
    /// Additional fields unavailable in LOD v0.
    pub unavailable: Vec<UnavailableField>,
}

/// L1 chunk aggregates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChunksLod {
    /// Chunk side length in field cells.
    pub chunk_size: u32,
    /// Chunk columns.
    pub chunks_x: u32,
    /// Chunk rows.
    pub chunks_y: u32,
    /// Total chunks in the grid.
    pub chunk_count: usize,
    /// Chunks sorted ascending by `(chunk_x, chunk_y)`.
    pub chunks: Vec<ChunkLod>,
    /// Fields unavailable in L1.
    pub unavailable: Vec<UnavailableField>,
}

/// One deterministic chunk aggregate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChunkLod {
    /// Chunk X index.
    pub chunk_x: u32,
    /// Chunk Y index.
    pub chunk_y: u32,
    /// Cells attributed to this chunk by nearest field cell.
    pub cell_count: u32,
    /// Mean cell energy (derived); unavailable for empty chunks.
    pub mean_energy: LodValue<EnergyReading>,
    /// Digest prefix of the most frequent genome (derived).
    pub dominant_genome_digest_prefix: LodValue<String>,
    /// Bounds of cells in this chunk (derived); unavailable when empty.
    pub bounds: LodValue<BoundsLod>,
}

/// L2 cell page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CellsLod {
    /// Requested row offset.
    pub offset: u32,
    /// Requested page limit.
    pub limit: u32,
    /// Total cells in the store.
    pub total_cells: u32,
    /// Cells returned in this page.
    pub returned: u32,
    /// True when more rows follow this page.
    pub has_more: bool,
    /// Simple next offset when `has_more` is true.
    pub next_offset: Option<u32>,
    /// Cells sorted ascending by `CellId`.
    pub cells: Vec<CellLod>,
    /// Cell-level fields unavailable at LOD v0.
    pub unavailable: Vec<UnavailableField>,
}

/// One cell in an L2 page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CellLod {
    /// Stable cell id.
    pub cell_id: u64,
    /// Position (raw Q16.16 world units).
    pub position_raw: Vec2Raw,
    /// Cell radius (raw Q16.16 world units).
    pub radius_raw: i32,
    /// Tracked raw energy.
    pub energy_raw: i32,
    /// Energy in integer `u` (derived conversion).
    pub energy_u: LodValue<i64>,
    /// Energy in `E` as Q16.16 (derived conversion).
    pub energy_e_q16: LodValue<i32>,
    /// Age in base ticks.
    pub age_ticks: u64,
    /// Vertical birth depth.
    pub birth_depth: u32,
    /// Genome digest prefix (derived); unavailable if digest is missing.
    pub genome_digest_prefix: LodValue<String>,
    /// Alive flag.
    pub alive: bool,
}

/// L3 single-cell detail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CellDetailLod {
    /// Requested cell id, if any.
    pub requested_cell_id: Option<u64>,
    /// Resolved cell id, if available.
    pub resolved_cell_id: Option<u64>,
    /// Cell projection or unavailable reason.
    pub cell: LodValue<CellDetail>,
    /// Deep fields unavailable at LOD v0.
    pub unavailable: Vec<UnavailableField>,
}

/// Tracked matter pools (raw Q16.16 `q`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct MatterPoolsLod {
    /// Nutrients `N`.
    pub n_raw: i32,
    /// Organic fuel `F`.
    pub f_raw: i32,
    /// Biomass `B`.
    pub b_raw: i32,
    /// Membrane `M`.
    pub m_raw: i32,
    /// Detritus `D`.
    pub d_raw: i32,
    /// Toxin `X`.
    pub x_raw: i32,
}

/// Detailed tracked cell fields plus explicit derived projections.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CellDetail {
    /// Stable cell id.
    pub cell_id: u64,
    /// Position (raw Q16.16 world units).
    pub position_raw: Vec2Raw,
    /// Velocity (raw Q16.16 world units per tick).
    pub velocity_raw: Vec2Raw,
    /// Cell radius (raw Q16.16 world units).
    pub radius_raw: i32,
    /// Tracked raw energy.
    pub energy_raw: i32,
    /// Energy in integer `u` (derived conversion).
    pub energy_u: LodValue<i64>,
    /// Energy in `E` as Q16.16 (derived conversion).
    pub energy_e_q16: LodValue<i32>,
    /// Age in base ticks.
    pub age_ticks: u64,
    /// Birth tick.
    pub birth_tick: u64,
    /// Vertical birth depth.
    pub birth_depth: u32,
    /// Interned genome handle.
    pub genome_id: u64,
    /// Genome digest prefix (derived); unavailable if digest is missing.
    pub genome_digest_prefix: LodValue<String>,
    /// Tracked matter pools (raw q).
    pub pools_raw: MatterPoolsLod,
    /// Membrane integrity (Q16.16 raw).
    pub membrane_integrity_raw: i32,
    /// Accumulated damage (Q16.16 raw).
    pub damage_raw: i32,
    /// Light accumulator (Q16.16 raw).
    pub light_accumulator_raw: i32,
    /// Alive flag.
    pub alive: bool,
    /// Lifecycle state name.
    pub lifecycle: &'static str,
    /// Connected-component organism id (derived); unavailable if not tracked.
    pub organism_id: LodValue<u64>,
}

#[cfg(test)]
#[path = "../tests/unit/lod_tests.rs"]
mod tests;

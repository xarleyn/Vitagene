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

impl Simulation {
    /// Builds a read-only semantic LOD report for `query`.
    ///
    /// Never mutates state, consumes RNG or changes [`Simulation::state_hash`].
    pub fn lod_view(&self, query: &LodQuery) -> Result<LodReport, LodError> {
        build_lod_report(self, query)
    }
}

/// Builds a read-only semantic LOD report for `query`.
pub fn build_lod_report(sim: &Simulation, query: &LodQuery) -> Result<LodReport, LodError> {
    query.validate()?;
    let data = match query.level {
        LodLevel::World => LodData::World(world_lod(sim)),
        LodLevel::Chunks => LodData::Chunks(chunks_lod(sim)),
        LodLevel::Cells => LodData::Cells(cells_lod(sim, query)),
        LodLevel::CellDetail => LodData::CellDetail(cell_detail_lod(sim, query)),
    };
    Ok(LodReport {
        schema: LOD_SCHEMA,
        schema_version: LOD_SCHEMA_VERSION,
        level: query.level.number(),
        level_name: query.level.name(),
        read_only: true,
        authoritative: false,
        tick: sim.tick().get(),
        state_hash: sim.state_hash_hex(),
        units: LodUnits::v1(),
        data,
    })
}

fn world_lod(sim: &Simulation) -> WorldLod {
    let summary = sim.summary();
    let mut cell_count = 0u64;
    let mut energy_sum: i64 = 0;
    let mut depths = Vec::new();
    for cell in sim.cells().iter() {
        cell_count += 1;
        energy_sum = energy_sum.saturating_add(i64::from(cell.energy_raw));
        depths.push(cell.birth_depth);
    }
    let (mean_energy, max_birth_depth, median_birth_depth_x2) = if cell_count == 0 {
        (
            LodValue::unavailable("no live cells"),
            LodValue::unavailable("no live cells"),
            LodValue::unavailable("no live cells"),
        )
    } else {
        let count_i64 = i64::try_from(cell_count).unwrap_or(i64::MAX);
        let mean_raw = energy_sum / count_i64;
        depths.sort_unstable();
        let max_depth = depths.last().copied().unwrap_or(0);
        let n = depths.len();
        let median_x2 = if n % 2 == 1 {
            u64::from(depths[n / 2]).saturating_mul(2)
        } else {
            u64::from(depths[n / 2 - 1]).saturating_add(u64::from(depths[n / 2]))
        };
        (
            LodValue::derived(EnergyReading::from_raw(mean_raw)),
            LodValue::derived(max_depth),
            LodValue::derived(median_x2),
        )
    };
    let organism_count = u32::try_from(sim.components().component_count()).unwrap_or(u32::MAX);
    WorldLod {
        live_cells: summary.live_cells,
        births: summary.births,
        deaths: summary.deaths,
        genomes: summary.genomes,
        lineage_nodes: summary.lineage_nodes,
        bonds: summary.bonds,
        free_energy_raw: summary.free_energy_raw,
        matter_total_raw: summary.matter_total_raw,
        heat_raw: summary.heat_raw,
        external_energy_input_raw: summary.external_energy_input_raw,
        matter_residual_raw: summary.matter_residual_raw,
        energy_residual_raw: summary.energy_residual_raw,
        balanced: summary.balanced,
        bounds: summary.bounds.map(BoundsLod::from),
        mean_energy,
        max_birth_depth,
        median_birth_depth_x2,
        organism_count: LodValue::derived(organism_count),
        species_count: LodValue::unavailable("species clustering is not tracked in scheduler v1"),
        unavailable: vec![
            UnavailableField {
                field: "behavioral_metrics",
                reason: "per-action/behavior metrics are not part of the scheduler v0 semantic summary",
            },
            UnavailableField {
                field: "energy_ledger_breakdown",
                reason: "only the aggregate conservation audit is exposed at LOD v0",
            },
            UnavailableField {
                field: "field_channel_summary",
                reason: "per-channel field totals are not exposed by the LOD v0 world view",
            },
        ],
    }
}

#[derive(Default)]
struct ChunkAccumulator {
    cell_count: u32,
    energy_sum_raw: i64,
    genome_counts: BTreeMap<GenomeId, u64>,
    min_x: Option<i64>,
    min_y: Option<i64>,
    max_x: Option<i64>,
    max_y: Option<i64>,
    max_radius: i64,
}

impl ChunkAccumulator {
    fn push(&mut self, cell: &vitagene_cell::Cell) {
        self.cell_count = self.cell_count.saturating_add(1);
        self.energy_sum_raw = self
            .energy_sum_raw
            .saturating_add(i64::from(cell.energy_raw));
        *self.genome_counts.entry(cell.genome).or_insert(0) += 1;
        let x = i64::from(cell.position.x.raw());
        let y = i64::from(cell.position.y.raw());
        let r = i64::from(cell.radius.raw().max(0));
        let min_x = x.saturating_sub(r);
        let max_x = x.saturating_add(r);
        let min_y = y.saturating_sub(r);
        let max_y = y.saturating_add(r);
        self.min_x = Some(self.min_x.map_or(min_x, |value| value.min(min_x)));
        self.min_y = Some(self.min_y.map_or(min_y, |value| value.min(min_y)));
        self.max_x = Some(self.max_x.map_or(max_x, |value| value.max(max_x)));
        self.max_y = Some(self.max_y.map_or(max_y, |value| value.max(max_y)));
        self.max_radius = self.max_radius.max(r);
    }
}

fn chunks_lod(sim: &Simulation) -> ChunksLod {
    let world = sim.world();
    let chunk_size = world.chunk_size().max(1);
    let chunks_x = world.chunks_x();
    let chunks_y = world.chunks_y();
    let chunk_count = world.chunk_count();
    let mut accumulators: Vec<ChunkAccumulator> = (0..chunk_count)
        .map(|_| ChunkAccumulator::default())
        .collect();
    for cell in sim.cells().iter() {
        let (field_x, field_y) = world
            .world_to_cell(world.normalize_position(cell.position))
            .unwrap_or((0, 0));
        let chunk_x = (field_x / chunk_size).min(chunks_x.saturating_sub(1));
        let chunk_y = (field_y / chunk_size).min(chunks_y.saturating_sub(1));
        let index = chunk_y as usize * chunks_x as usize + chunk_x as usize;
        if let Some(accumulator) = accumulators.get_mut(index) {
            accumulator.push(cell);
        }
    }
    let mut chunks = Vec::with_capacity(chunk_count);
    for (index, acc) in accumulators.iter().enumerate() {
        let chunk_x = (index % chunks_x as usize) as u32;
        let chunk_y = (index / chunks_x as usize) as u32;
        let count_i64 = i64::from(acc.cell_count);
        let mean_energy = if acc.cell_count == 0 {
            LodValue::unavailable("chunk has no live cells")
        } else {
            LodValue::derived(EnergyReading::from_raw(acc.energy_sum_raw / count_i64))
        };
        let dominant_genome_digest_prefix = dominant_prefix(sim, acc);
        let bounds = if acc.cell_count == 0 {
            LodValue::unavailable("chunk has no live cells")
        } else {
            LodValue::derived(BoundsLod {
                min_x_raw: clamp_i64_to_i32(acc.min_x.unwrap_or(0)),
                min_y_raw: clamp_i64_to_i32(acc.min_y.unwrap_or(0)),
                max_x_raw: clamp_i64_to_i32(acc.max_x.unwrap_or(0)),
                max_y_raw: clamp_i64_to_i32(acc.max_y.unwrap_or(0)),
                max_radius_raw: clamp_i64_to_i32(acc.max_radius),
            })
        };
        chunks.push(ChunkLod {
            chunk_x,
            chunk_y,
            cell_count: acc.cell_count,
            mean_energy,
            dominant_genome_digest_prefix,
            bounds,
        });
    }
    chunks.sort_by_key(|chunk| (chunk.chunk_x, chunk.chunk_y));
    ChunksLod {
        chunk_size,
        chunks_x,
        chunks_y,
        chunk_count,
        chunks,
        unavailable: vec![
            UnavailableField {
                field: "field_channel_means",
                reason: "per-chunk field channel aggregates are not tracked by scheduler v0 LOD",
            },
            UnavailableField {
                field: "species_composition",
                reason: "species clustering is not tracked in scheduler v1",
            },
        ],
    }
}

fn dominant_prefix(sim: &Simulation, acc: &ChunkAccumulator) -> LodValue<String> {
    if acc.cell_count == 0 {
        return LodValue::unavailable("chunk has no live cells");
    }
    let mut best: Option<(u64, [u8; 32])> = None;
    for (genome_id, &count) in &acc.genome_counts {
        if let Some(digest) = sim.genomes().get_digest(*genome_id) {
            let replace = match best {
                None => true,
                Some((best_count, best_digest)) => {
                    count > best_count || (count == best_count && digest < best_digest)
                }
            };
            if replace {
                best = Some((count, digest));
            }
        }
    }
    match best {
        Some((_, digest)) => LodValue::derived(hex_prefix(&digest, LOD_GENOME_PREFIX_HEX_LEN)),
        None => LodValue::unavailable("genome digest not found in genome store"),
    }
}

fn cells_lod(sim: &Simulation, query: &LodQuery) -> CellsLod {
    let total_cells = u32::try_from(sim.cells().len()).unwrap_or(u32::MAX);
    let start = usize::try_from(query.offset).unwrap_or(usize::MAX);
    let limit = query.limit as usize;
    let cells: Vec<CellLod> = sim
        .cells()
        .iter()
        .skip(start)
        .take(limit)
        .map(|cell| CellLod {
            cell_id: cell.id.raw(),
            position_raw: Vec2Raw {
                x_raw: cell.position.x.raw(),
                y_raw: cell.position.y.raw(),
            },
            radius_raw: cell.radius.raw(),
            energy_raw: cell.energy_raw,
            energy_u: LodValue::derived(raw_to_u_floor(i64::from(cell.energy_raw))),
            energy_e_q16: LodValue::derived(cell.energy_raw),
            age_ticks: cell.age_ticks,
            birth_depth: cell.birth_depth,
            genome_digest_prefix: genome_prefix(sim, cell.genome),
            alive: cell.is_alive(),
        })
        .collect();
    let returned = u32::try_from(cells.len()).unwrap_or(u32::MAX);
    let has_more = query.offset as u64 + u64::from(returned) < u64::from(total_cells);
    let next_offset = if has_more {
        query.offset.checked_add(returned)
    } else {
        None
    };
    CellsLod {
        offset: query.offset,
        limit: query.limit,
        total_cells,
        returned,
        has_more,
        next_offset,
        cells,
        unavailable: cell_page_unavailable(),
    }
}

fn cell_page_unavailable() -> Vec<UnavailableField> {
    vec![
        UnavailableField {
            field: "vm_state",
            reason: "GeneVM registers, memory, fuel and faults are not tracked by LOD v0 cell pages",
        },
        UnavailableField {
            field: "sensors",
            reason: "sensor inputs are not tracked by LOD v0 cell pages",
        },
        UnavailableField {
            field: "action_resolution",
            reason: "action results, rejection reasons and reservations are not tracked by LOD v0 cell pages",
        },
        UnavailableField {
            field: "species",
            reason: "species assignment/clustering is not tracked in scheduler v1",
        },
        UnavailableField {
            field: "lineage_history",
            reason: "per-cell lineage history is not embedded in LOD v0 cell pages",
        },
    ]
}

fn cell_detail_lod(sim: &Simulation, query: &LodQuery) -> CellDetailLod {
    let requested_cell_id = query.cell_id.map(CellId::raw);
    let selected = match query.cell_id {
        Some(id) => sim.cells().get(id),
        None => sim.cells().iter().next(),
    };
    let (resolved_cell_id, cell) = match selected {
        Some(cell) => {
            let detail = cell_detail(sim, cell);
            (Some(cell.id.raw()), LodValue::tracked(detail))
        }
        None => {
            let reason = if query.cell_id.is_some() {
                "cell not found at the reported tick"
            } else {
                "no live cells"
            };
            (None, LodValue::unavailable(reason))
        }
    };
    CellDetailLod {
        requested_cell_id,
        resolved_cell_id,
        cell,
        unavailable: vec![
            UnavailableField {
                field: "vm_state",
                reason: "GeneVM registers, memory, fuel and faults are not tracked by LOD v0 (GetCellVm is unavailable in gateway v1)",
            },
            UnavailableField {
                field: "sensors",
                reason: "sensor inputs are not tracked by LOD v0",
            },
            UnavailableField {
                field: "action_resolution",
                reason: "action results, rejection reasons and reservations are not tracked by LOD v0",
            },
            UnavailableField {
                field: "lineage_history",
                reason: "per-cell lineage history is not embedded in LOD v0",
            },
            UnavailableField {
                field: "species",
                reason: "species assignment/clustering is not tracked in scheduler v1",
            },
            UnavailableField {
                field: "energy_ledger",
                reason: "the full per-cell energy/matter ledger is not exposed as a protocol DTO in v1",
            },
        ],
    }
}

fn cell_detail(sim: &Simulation, cell: &vitagene_cell::Cell) -> CellDetail {
    let organism_id = match sim.components().component_of(cell.id) {
        Some(id) => LodValue::derived(id.raw()),
        None => LodValue::unavailable("cell is not present in the connected-component tracker"),
    };
    CellDetail {
        cell_id: cell.id.raw(),
        position_raw: Vec2Raw {
            x_raw: cell.position.x.raw(),
            y_raw: cell.position.y.raw(),
        },
        velocity_raw: Vec2Raw {
            x_raw: cell.velocity.x.raw(),
            y_raw: cell.velocity.y.raw(),
        },
        radius_raw: cell.radius.raw(),
        energy_raw: cell.energy_raw,
        energy_u: LodValue::derived(raw_to_u_floor(i64::from(cell.energy_raw))),
        energy_e_q16: LodValue::derived(cell.energy_raw),
        age_ticks: cell.age_ticks,
        birth_tick: cell.birth_tick.get(),
        birth_depth: cell.birth_depth,
        genome_id: cell.genome.raw(),
        genome_digest_prefix: genome_prefix(sim, cell.genome),
        pools_raw: MatterPoolsLod {
            n_raw: cell.n_raw,
            f_raw: cell.f_raw,
            b_raw: cell.b_raw,
            m_raw: cell.m_raw,
            d_raw: cell.d_raw,
            x_raw: cell.x_raw,
        },
        membrane_integrity_raw: cell.membrane_integrity_raw,
        damage_raw: cell.damage_raw,
        light_accumulator_raw: cell.light_accumulator_raw,
        alive: cell.is_alive(),
        lifecycle: lifecycle_name(&cell.lifecycle),
        organism_id,
    }
}

fn lifecycle_name(state: &LifecycleState) -> &'static str {
    match state {
        LifecycleState::Active => "active",
        LifecycleState::Replicating { .. } => "replicating",
        LifecycleState::ReadyToDivide { .. } => "ready_to_divide",
        LifecycleState::Dead { .. } => "dead",
    }
}

fn genome_prefix(sim: &Simulation, genome: GenomeId) -> LodValue<String> {
    match sim.genomes().get_digest(genome) {
        Some(digest) => LodValue::derived(hex_prefix(&digest, LOD_GENOME_PREFIX_HEX_LEN)),
        None => LodValue::unavailable("genome digest not found in genome store"),
    }
}

fn hex_prefix(bytes: &[u8], hex_chars: usize) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(hex_chars);
    for byte in bytes {
        if out.len() >= hex_chars {
            break;
        }
        out.push(HEX[usize::from(byte >> 4)] as char);
        if out.len() >= hex_chars {
            break;
        }
        out.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    out
}

fn clamp_i64_to_i32(value: i64) -> i32 {
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SimConfig;
    use crate::host::G0_PHOTOTROPH_ASM;

    fn g0_sim() -> Simulation {
        Simulation::from_asm(SimConfig::default(), G0_PHOTOTROPH_ASM).expect("g0 sim")
    }

    #[test]
    fn level_ladder_is_explicit_and_parses() {
        assert_eq!(LodLevel::ALL.len(), 4);
        for level in LodLevel::ALL {
            assert_eq!(LodLevel::from_number(level.number()), Some(level));
            assert_eq!(LodLevel::parse(&level.number().to_string()), Some(level));
            assert_eq!(LodLevel::parse(level.name()), Some(level));
        }
        assert_eq!(LodLevel::try_from(4u8), Err(LodError::InvalidLevel(4)));
        assert!(LodLevel::parse("9").is_none());
    }

    #[test]
    fn lod_world_report_has_units_derived_flags_and_unavailable() {
        let sim = g0_sim();
        let report = sim.lod_view(&LodQuery::world()).unwrap();
        assert_eq!(report.schema, LOD_SCHEMA);
        assert_eq!(report.schema_version, 1);
        assert_eq!(report.level, 0);
        assert_eq!(report.level_name, "world");
        assert!(report.read_only);
        assert!(!report.authoritative);
        assert_eq!(report.tick, 0);
        assert_eq!(report.state_hash, sim.state_hash_hex());
        assert_eq!(report.units.energy_raw_per_u, 256);
        assert_eq!(report.units.energy_raw_per_e, 65_536);
        assert_eq!(report.units.matter_raw_per_q, 65_536);
        let LodData::World(world) = &report.data else {
            panic!("expected world data");
        };
        assert_eq!(world.live_cells, 8);
        assert_eq!(world.births, 0);
        assert_eq!(world.deaths, 0);
        assert!(world.balanced);
        assert_eq!(world.mean_energy.as_value().map(|e| e.raw), Some(131_072));
        assert_eq!(world.mean_energy.as_value().map(|e| e.u), Some(512));
        assert!(matches!(
            &world.mean_energy,
            LodValue::Available { derived: true, .. }
        ));
        assert_eq!(world.max_birth_depth.as_value().copied(), Some(0));
        assert_eq!(world.median_birth_depth_x2.as_value().copied(), Some(0));
        assert!(matches!(
            &world.species_count,
            LodValue::Unavailable { reason } if reason.contains("not tracked")
        ));
        assert!(!world.unavailable.is_empty());
        // The data serializes with explicit derived and unavailable tags.
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["data"]["mean_energy"]["derived"], true);
        assert_eq!(json["data"]["species_count"]["status"], "unavailable");
        assert!(json["data"]["species_count"]["reason"].is_string());
    }

    #[test]
    fn lod_world_unavailable_for_empty_population() {
        let mut sim = g0_sim();
        for id in sim.cells().ids().collect::<Vec<_>>() {
            sim.kill_cell(id, vitagene_cell::DeathCause::MaintenanceUnpaid)
                .unwrap();
        }
        // kill_cell only removes; simulate an empty store check through public
        // world report (bounds none, derived fields unavailable).
        let report = sim.lod_view(&LodQuery::world()).unwrap();
        let LodData::World(world) = report.data else {
            panic!("expected world data");
        };
        assert_eq!(world.live_cells, 0);
        assert!(world.bounds.is_none());
        assert!(world.mean_energy.as_value().is_none());
        assert!(matches!(
            world.mean_energy,
            LodValue::Unavailable { reason } if reason == "no live cells"
        ));
        assert!(matches!(
            world.max_birth_depth,
            LodValue::Unavailable { reason } if reason == "no live cells"
        ));
        assert!(matches!(
            world.median_birth_depth_x2,
            LodValue::Unavailable { reason } if reason == "no live cells"
        ));
    }

    #[test]
    fn lod_is_read_only_and_deterministic_for_all_levels() {
        let mut sim = g0_sim();
        sim.run_ticks(12).unwrap();
        let before_hash = sim.state_hash();
        let before_counters = sim.counters().clone();
        let queries = [
            LodQuery::world(),
            LodQuery::chunks(),
            LodQuery::cells(0, 4),
            LodQuery::cell_detail(Some(CellId::new(1))),
        ];
        for query in &queries {
            let first = sim.lod_view(query).unwrap();
            let second = sim.lod_view(query).unwrap();
            assert_eq!(first, second);
            let json_a = serde_json::to_string(&first).unwrap();
            let json_b = serde_json::to_string(&second).unwrap();
            assert_eq!(json_a, json_b);
        }
        assert_eq!(sim.state_hash(), before_hash);
        assert_eq!(sim.counters(), &before_counters);
        assert_eq!(sim.tick().get(), 12);

        // A clone-like independent run that computes LOD does not affect the
        // next steps: two identical runs, only one reads LOD between steps.
        let mut control = g0_sim();
        control.run_ticks(12).unwrap();
        let mut observed = g0_sim();
        observed.run_ticks(12).unwrap();
        for query in &queries {
            let _ = observed.lod_view(query).unwrap();
        }
        assert_eq!(observed.state_hash(), control.state_hash());
        observed.run_ticks(6).unwrap();
        control.run_ticks(6).unwrap();
        assert_eq!(observed.state_hash(), control.state_hash());
    }

    #[test]
    fn lod_chunks_are_sorted_and_aggregate_cells() {
        let config = SimConfig {
            initial_cells: 1,
            ..SimConfig::default()
        };
        let sim = Simulation::from_asm(config, G0_PHOTOTROPH_ASM).expect("g0 sim");
        let report = sim.lod_view(&LodQuery::chunks()).unwrap();
        let LodData::Chunks(chunks) = report.data else {
            panic!("expected chunks data");
        };
        assert_eq!(chunks.chunk_size, 16);
        assert_eq!(chunks.chunks_x, 2);
        assert_eq!(chunks.chunks_y, 2);
        assert_eq!(chunks.chunk_count, 4);
        assert_eq!(chunks.chunks.len(), 4);
        let keys: Vec<(u32, u32)> = chunks
            .chunks
            .iter()
            .map(|chunk| (chunk.chunk_x, chunk.chunk_y))
            .collect();
        let mut sorted = keys.clone();
        sorted.sort_unstable();
        assert_eq!(keys, sorted);
        assert_eq!(
            chunks
                .chunks
                .iter()
                .map(|chunk| chunk.cell_count)
                .sum::<u32>(),
            1
        );
        let empty = chunks.chunks.iter().find(|chunk| chunk.cell_count == 0);
        assert!(empty.is_some());
        if let Some(chunk) = empty {
            assert!(matches!(
                chunk.mean_energy,
                LodValue::Unavailable { reason } if reason == "chunk has no live cells"
            ));
            assert!(matches!(
                chunk.dominant_genome_digest_prefix,
                LodValue::Unavailable { .. }
            ));
            assert!(matches!(chunk.bounds, LodValue::Unavailable { .. }));
        }
        let populated = chunks
            .chunks
            .iter()
            .find(|chunk| chunk.cell_count > 0)
            .unwrap();
        let prefix = populated.dominant_genome_digest_prefix.as_value().unwrap();
        assert_eq!(prefix.len(), LOD_GENOME_PREFIX_HEX_LEN);
        assert!(prefix.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(matches!(
            populated.dominant_genome_digest_prefix,
            LodValue::Available { derived: true, .. }
        ));
        let mean = populated.mean_energy.as_value().unwrap();
        assert_eq!(mean.raw, 131_072);
        assert_eq!(mean.u, 512);
        assert_eq!(mean.e_q16, 131_072);
    }

    #[test]
    fn lod_cells_page_is_sorted_validated_and_paginated() {
        let sim = g0_sim();
        let all = sim.lod_view(&LodQuery::cells(0, 100)).unwrap();
        let LodData::Cells(page) = all.data else {
            panic!("expected cells data");
        };
        assert_eq!(page.total_cells, 8);
        assert_eq!(page.returned, 8);
        assert!(!page.has_more);
        assert_eq!(page.next_offset, None);
        let ids: Vec<u64> = page.cells.iter().map(|cell| cell.cell_id).collect();
        assert_eq!(ids, (1..=8).collect::<Vec<_>>());
        let first = &page.cells[0];
        assert_eq!(first.energy_raw, 131_072);
        assert_eq!(first.energy_u.as_value().copied(), Some(512));
        assert_eq!(first.energy_e_q16.as_value().copied(), Some(131_072));
        assert!(matches!(
            first.energy_u,
            LodValue::Available { derived: true, .. }
        ));
        assert_eq!(first.age_ticks, 0);
        assert_eq!(first.birth_depth, 0);
        assert!(first.alive);
        let prefix = first.genome_digest_prefix.as_value().unwrap();
        assert_eq!(prefix.len(), LOD_GENOME_PREFIX_HEX_LEN);

        let page2 = sim.lod_view(&LodQuery::cells(3, 2)).unwrap();
        let LodData::Cells(page2) = page2.data else {
            panic!("expected cells data");
        };
        assert_eq!(page2.offset, 3);
        assert_eq!(page2.returned, 2);
        assert!(page2.has_more);
        assert_eq!(page2.next_offset, Some(5));
        assert_eq!(
            page2
                .cells
                .iter()
                .map(|cell| cell.cell_id)
                .collect::<Vec<_>>(),
            vec![4, 5]
        );

        let tail = sim.lod_view(&LodQuery::cells(7, 2)).unwrap();
        let LodData::Cells(tail) = tail.data else {
            panic!("expected cells data");
        };
        assert_eq!(tail.returned, 1);
        assert!(!tail.has_more);
        assert_eq!(tail.cells[0].cell_id, 8);

        let beyond = sim.lod_view(&LodQuery::cells(99, 2)).unwrap();
        let LodData::Cells(beyond) = beyond.data else {
            panic!("expected cells data");
        };
        assert_eq!(beyond.returned, 0);
        assert!(!beyond.has_more);
        assert_eq!(beyond.next_offset, None);
        assert!(beyond.cells.is_empty());

        assert_eq!(
            sim.lod_view(&LodQuery::cells(0, 0)).unwrap_err(),
            LodError::InvalidLimit(0)
        );
        assert_eq!(
            sim.lod_view(&LodQuery::cells(0, LOD_MAX_CELL_LIMIT + 1))
                .unwrap_err(),
            LodError::InvalidLimit(LOD_MAX_CELL_LIMIT + 1)
        );
    }

    #[test]
    fn lod_cell_detail_reports_tracked_fields_and_honest_gaps() {
        let sim = g0_sim();
        let report = sim
            .lod_view(&LodQuery::cell_detail(Some(CellId::new(2))))
            .unwrap();
        let LodData::CellDetail(detail) = report.data else {
            panic!("expected cell detail data");
        };
        assert_eq!(detail.requested_cell_id, Some(2));
        assert_eq!(detail.resolved_cell_id, Some(2));
        let cell = detail.cell.as_value().unwrap();
        assert_eq!(cell.cell_id, 2);
        assert_eq!(cell.birth_depth, 0);
        assert_eq!(cell.lifecycle, "active");
        assert!(cell.alive);
        assert_eq!(cell.pools_raw.b_raw, 8 * 65_536);
        assert_eq!(cell.energy_u.as_value().copied(), Some(512));
        assert!(
            detail
                .unavailable
                .iter()
                .any(|field| field.field == "vm_state")
        );
        assert!(
            detail
                .unavailable
                .iter()
                .any(|field| field.field == "sensors")
        );

        let default_report = sim.lod_view(&LodQuery::cell_detail(None)).unwrap();
        let LodData::CellDetail(default_detail) = default_report.data else {
            panic!("expected cell detail data");
        };
        assert_eq!(default_detail.requested_cell_id, None);
        assert_eq!(default_detail.resolved_cell_id, Some(1));

        let missing = sim
            .lod_view(&LodQuery::cell_detail(Some(CellId::new(99))))
            .unwrap();
        let LodData::CellDetail(missing) = missing.data else {
            panic!("expected cell detail data");
        };
        assert_eq!(missing.requested_cell_id, Some(99));
        assert_eq!(missing.resolved_cell_id, None);
        assert!(matches!(
            missing.cell,
            LodValue::Unavailable { reason } if reason == "cell not found at the reported tick"
        ));
    }
}

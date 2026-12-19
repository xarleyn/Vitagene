//! Bounded, deterministic, non-authoritative viewport frame capture (VIT-101).
//!
//! This module is the prototype from ADR-0020 for 100k-scale viewport
//! capture. It keeps the v1 `SimFrameV1` Full wire layout unchanged while
//! making capture cost explicit:
//!
//! * [`ViewportCaptureLimits`] bounds cells, bonds, capture-owned heap/wire
//!   bytes and a deterministic work budget (one work unit per scanned cell or
//!   bond plus one unit for frame finalization).
//! * [`CooperativeViewportCapture`] advances capture in deterministic work
//!   slices; it never mutates simulation state, RNG streams, `state_hash` or
//!   persistence.
//! * Limit overflow returns a typed [`ViewportCaptureError`] and
//!   [`capture_viewport_or_gap`] maps it to a v1-compatible
//!   [`ViewportFrameGap`] / [`FrameGapEventV1`] without panicking.
//! * [`BoundedFrameQueue`] is a non-blocking, bounded latest-frame queue
//!   (coalesces the oldest frame and reports its id so the caller can emit a
//!   `FrameGap`).
//!
//! Capture output is deterministic for a fixed committed tick, header and
//! limits, independent of how many work slices are used. No wall-clock value
//! is consulted here; timings belong to tests/benchmarks.

use std::collections::VecDeque;
use std::fmt;

use vitagene_cell::Cell;
pub use vitagene_protocol::sim::SubscriptionId;
use vitagene_protocol::sim::{
    FrameBondV1, FrameCellV1, FrameGapEventV1, FrameKindV1, FrameSummaryV1,
    SIM_FRAME_SCHEMA_VERSION_V1, SIM_MAX_FRAME_BONDS, SIM_MAX_FRAME_BYTES, SIM_MAX_FRAME_CELLS,
    SimFrameV1, SimState,
};
use vitagene_protocol::{BranchId, WorldId};

use crate::phenotype::PhenotypeCache;
use crate::sim::Simulation;

/// Default per-frame cell cap: matches the v1 `SimFrameV1` wire limit.
pub const DEFAULT_VIEWPORT_MAX_CELLS: usize = SIM_MAX_FRAME_CELLS;
/// Default per-frame bond cap: matches the v1 `SimFrameV1` wire limit.
pub const DEFAULT_VIEWPORT_MAX_BONDS: usize = SIM_MAX_FRAME_BONDS;
/// Default per-frame byte cap: matches the v1 canonical frame-body limit.
///
/// The prototype accounts the larger of (a) capture-owned heap bytes
/// (`capacity * size_of` for cells, bonds and birth-depth scratch) and (b)
/// the conservative canonical wire estimate (`128 + cells * 46 + bonds * 36`).
/// Both must fit this single budget.
pub const DEFAULT_VIEWPORT_MAX_FRAME_BYTES: usize = SIM_MAX_FRAME_BYTES;
/// Default deterministic work budget (cells + bonds + one finalize unit).
pub const DEFAULT_VIEWPORT_MAX_WORK_UNITS: u64 = 2_000_000;
/// Minimum accepted byte budget so even an empty frame header fits.
pub const MIN_VIEWPORT_FRAME_BYTES: usize = 256;
/// Canonical frame body bytes excluding cells/bonds/tiles (conservative).
const FRAME_HEADER_WIRE_BYTES: usize = 128;
/// Canonical wire bytes per cell in `SimFrameV1`.
const FRAME_CELL_WIRE_BYTES: usize = 46;
/// Canonical wire bytes per bond in `SimFrameV1`.
const FRAME_BOND_WIRE_BYTES: usize = 36;
/// Default bounded queue capacity for rendered viewport frames.
pub const DEFAULT_VIEWPORT_QUEUE_FRAMES: usize = 2;

/// Explicit host-local limits for one viewport frame capture.
///
/// These are presentation policy, never persisted and never part of
/// `state_hash`; changing them changes only which frames are deliverable, not
/// the committed simulation state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewportCaptureLimits {
    /// Maximum cells included in one frame.
    pub max_cells: usize,
    /// Maximum bonds included in one frame.
    pub max_bonds: usize,
    /// Maximum accounted capture-owned bytes per frame (heap and wire bound).
    pub max_frame_bytes: usize,
    /// Maximum deterministic work units for one complete capture.
    pub max_work_units: u64,
}

impl Default for ViewportCaptureLimits {
    fn default() -> Self {
        Self {
            max_cells: DEFAULT_VIEWPORT_MAX_CELLS,
            max_bonds: DEFAULT_VIEWPORT_MAX_BONDS,
            max_frame_bytes: DEFAULT_VIEWPORT_MAX_FRAME_BYTES,
            max_work_units: DEFAULT_VIEWPORT_MAX_WORK_UNITS,
        }
    }
}

impl ViewportCaptureLimits {
    /// Rejects empty/out-of-range limits with a typed error.
    pub fn validate(&self) -> Result<(), ViewportCaptureError> {
        if self.max_cells == 0 {
            return Err(ViewportCaptureError::InvalidLimits(
                "max_cells must be greater than zero",
            ));
        }
        if self.max_cells > SIM_MAX_FRAME_CELLS {
            return Err(ViewportCaptureError::InvalidLimits(
                "max_cells exceeds v1 SimFrameV1 limit",
            ));
        }
        if self.max_bonds == 0 {
            return Err(ViewportCaptureError::InvalidLimits(
                "max_bonds must be greater than zero",
            ));
        }
        if self.max_bonds > SIM_MAX_FRAME_BONDS {
            return Err(ViewportCaptureError::InvalidLimits(
                "max_bonds exceeds v1 SimFrameV1 limit",
            ));
        }
        if self.max_frame_bytes < MIN_VIEWPORT_FRAME_BYTES {
            return Err(ViewportCaptureError::InvalidLimits(
                "max_frame_bytes below minimum frame header size",
            ));
        }
        if self.max_frame_bytes > SIM_MAX_FRAME_BYTES {
            return Err(ViewportCaptureError::InvalidLimits(
                "max_frame_bytes exceeds v1 SimFrameV1 limit",
            ));
        }
        if self.max_work_units == 0 {
            return Err(ViewportCaptureError::InvalidLimits(
                "max_work_units must be greater than zero",
            ));
        }
        Ok(())
    }

    /// Conservative canonical wire-byte estimate for the given counts.
    pub const fn wire_bytes_estimate(cells: usize, bonds: usize) -> usize {
        FRAME_HEADER_WIRE_BYTES
            .saturating_add(cells.saturating_mul(FRAME_CELL_WIRE_BYTES))
            .saturating_add(bonds.saturating_mul(FRAME_BOND_WIRE_BYTES))
    }

    /// Capture-owned heap bytes for exact-capacity vectors of the given counts.
    pub fn heap_bytes_for(cells: usize, bonds: usize) -> usize {
        cells
            .saturating_mul(
                std::mem::size_of::<FrameCellV1>().saturating_add(std::mem::size_of::<u32>()),
            )
            .saturating_add(bonds.saturating_mul(std::mem::size_of::<FrameBondV1>()))
    }
}

/// Header metadata supplied by the host for a derived frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewportFrameHeader {
    pub frame_id: u64,
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub world_epoch: u64,
    pub revision: u64,
    pub state: SimState,
    pub speed_numerator: u32,
    pub speed_denominator: u32,
}

impl ViewportFrameHeader {
    /// Paused 1x frame header for a revision/tick boundary.
    pub const fn paused(
        frame_id: u64,
        world_id: WorldId,
        branch_id: BranchId,
        revision: u64,
    ) -> Self {
        Self {
            frame_id,
            world_id,
            branch_id,
            world_epoch: 0,
            revision,
            state: SimState::Paused,
            speed_numerator: 1,
            speed_denominator: 1,
        }
    }

    /// Validates header fields that `SimFrameV1::validate` would reject.
    pub fn validate(&self) -> Result<(), ViewportCaptureError> {
        if self.frame_id == 0 {
            return Err(ViewportCaptureError::InvalidHeader(
                "frame_id must be non-zero",
            ));
        }
        if self.speed_numerator == 0 || self.speed_denominator == 0 {
            return Err(ViewportCaptureError::InvalidHeader(
                "frame summary speed must be non-zero",
            ));
        }
        Ok(())
    }
}

/// Typed bounded-capture failure. Overflow is reported, never a panic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewportCaptureError {
    /// Invalid capture limits.
    InvalidLimits(&'static str),
    /// Invalid frame header metadata.
    InvalidHeader(&'static str),
    /// Invalid cooperative slice size.
    InvalidWorkSlice(&'static str),
    /// Live cells exceed the configured frame cell cap.
    CellLimitExceeded { limit: usize, actual: usize },
    /// Live bonds exceed the configured frame bond cap.
    BondLimitExceeded { limit: usize, actual: usize },
    /// Frame would exceed the configured byte budget.
    ByteLimitExceeded { limit: usize, required: usize },
    /// Capture needs more deterministic work units than the budget allows.
    WorkBudgetExceeded { limit: u64, required: u64 },
    /// Simulation advanced past the tick pinned by a cooperative capture.
    StaleTick {
        started_tick: u64,
        current_tick: u64,
    },
    /// Captured frame failed `SimFrameV1::validate`.
    Protocol(String),
    /// Invalid bounded queue capacity.
    InvalidQueueCapacity,
}

impl ViewportCaptureError {
    /// Stable machine-readable reason code (used in docs/tests/diagnostics).
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidLimits(_) => "invalid_limits",
            Self::InvalidHeader(_) => "invalid_header",
            Self::InvalidWorkSlice(_) => "invalid_work_slice",
            Self::CellLimitExceeded { .. } => "cell_limit",
            Self::BondLimitExceeded { .. } => "bond_limit",
            Self::ByteLimitExceeded { .. } => "byte_limit",
            Self::WorkBudgetExceeded { .. } => "work_budget",
            Self::StaleTick { .. } => "stale_tick",
            Self::Protocol(_) => "protocol",
            Self::InvalidQueueCapacity => "invalid_queue_capacity",
        }
    }

    /// True for deterministic resource-limit or stale-tick overflow reasons
    /// that the host should surface as a `FrameGap` rather than an error.
    pub const fn is_gap_reason(&self) -> bool {
        matches!(
            self,
            Self::CellLimitExceeded { .. }
                | Self::BondLimitExceeded { .. }
                | Self::ByteLimitExceeded { .. }
                | Self::WorkBudgetExceeded { .. }
                | Self::StaleTick { .. }
        )
    }
}

impl fmt::Display for ViewportCaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLimits(detail) => write!(f, "invalid viewport capture limits: {detail}"),
            Self::InvalidHeader(detail) => write!(f, "invalid viewport frame header: {detail}"),
            Self::InvalidWorkSlice(detail) => {
                write!(f, "invalid viewport capture work slice: {detail}")
            }
            Self::CellLimitExceeded { limit, actual } => {
                write!(f, "viewport frame cell limit exceeded: {actual} > {limit}")
            }
            Self::BondLimitExceeded { limit, actual } => {
                write!(f, "viewport frame bond limit exceeded: {actual} > {limit}")
            }
            Self::ByteLimitExceeded { limit, required } => {
                write!(
                    f,
                    "viewport frame byte limit exceeded: {required} > {limit}"
                )
            }
            Self::WorkBudgetExceeded { limit, required } => {
                write!(
                    f,
                    "viewport capture work budget exceeded: {required} > {limit}"
                )
            }
            Self::StaleTick {
                started_tick,
                current_tick,
            } => write!(
                f,
                "viewport capture started at tick {started_tick} but simulation is at tick {current_tick}"
            ),
            Self::Protocol(detail) => {
                write!(f, "captured viewport frame failed validation: {detail}")
            }
            Self::InvalidQueueCapacity => write!(f, "viewport frame queue capacity must be > 0"),
        }
    }
}

impl std::error::Error for ViewportCaptureError {}

/// Deterministic accounting for one captured frame (no timings).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewportCaptureMetrics {
    pub cells_scanned: u64,
    pub bonds_scanned: u64,
    pub cells_included: usize,
    pub bonds_included: usize,
    pub work_units: u64,
    pub accounted_bytes: usize,
    pub wire_bytes_estimate: usize,
}

/// A validated v1-compatible frame produced by bounded capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedViewportFrame {
    pub frame: SimFrameV1,
    pub metrics: ViewportCaptureMetrics,
}

/// FrameGap notice for a skipped/omitted frame, compatible with v1 semantics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewportFrameGap {
    pub subscription_id: SubscriptionId,
    pub last_frame_id: u64,
    pub next_available_frame_id: u64,
    pub error: ViewportCaptureError,
}

impl ViewportFrameGap {
    /// Builds a gap notice for a failed capture of `failed_frame_id`.
    ///
    /// `next_available_frame_id` is at least `last_frame_id + 1` and always
    /// greater than `last_frame_id`; `failed_frame_id + 1` is used when the
    /// failed id is ahead of the last delivered id.
    pub fn from_capture_error(
        subscription_id: SubscriptionId,
        last_frame_id: u64,
        failed_frame_id: u64,
        error: ViewportCaptureError,
    ) -> Self {
        let next_available_frame_id = failed_frame_id
            .saturating_add(1)
            .max(last_frame_id.saturating_add(1));
        Self {
            subscription_id,
            last_frame_id,
            next_available_frame_id,
            error,
        }
    }

    /// Converts to the unchanged v1 `FrameGapEventV1` event.
    pub fn to_protocol_event(&self) -> FrameGapEventV1 {
        FrameGapEventV1 {
            subscription_id: self.subscription_id,
            last_frame_id: self.last_frame_id,
            next_available_frame_id: self.next_available_frame_id,
        }
    }
}

/// Outcome of bounded capture with gap mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewportCaptureOutcome {
    Frame(Box<CapturedViewportFrame>),
    Gap(ViewportFrameGap),
}

/// Cooperative slice progress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureProgress {
    InProgress {
        work_done: u64,
        cells_done: usize,
        bonds_done: usize,
    },
    Complete(Box<CapturedViewportFrame>),
}

/// Builds one `FrameCellV1` row exactly like the v1 reference builder.
fn build_cell_row(
    sim: &Simulation,
    cell: &Cell,
    phenotype_cache: &mut PhenotypeCache,
) -> FrameCellV1 {
    FrameCellV1 {
        cell_id: cell.id.raw(),
        render_id: cell.id.raw(),
        x_q16_16: cell.position.x.raw(),
        y_q16_16: cell.position.y.raw(),
        vx_q16_16: cell.velocity.x.raw(),
        vy_q16_16: cell.velocity.y.raw(),
        radius_q16_16: cell.radius.raw(),
        energy_q16_16: cell.energy_raw,
        kind: sim
            .genomes
            .get_digest(cell.genome)
            .map_or(0, |digest| u16::from_le_bytes([digest[0], digest[1]])),
        visual_flags: activity_flags(sim, cell),
        phenotype_color_index: phenotype_cache
            .resolve(&sim.genomes, cell.genome)
            .map_or(0, |entry| entry.color_index),
    }
}

/// Mirrors the v1 `Simulation::activity_flags` presentation mapping.
fn activity_flags(sim: &Simulation, cell: &Cell) -> u16 {
    let now = sim.tick.get();
    let duration = u64::from(sim.config.cadence.base_hz).div_ceil(2);
    let recent = |tick| tick != 0 && now.saturating_sub(tick) < duration;
    let mut flags = FrameCellV1::ACTIVITY_AVAILABLE;
    if let Some(a) = sim.activity.get(&cell.id) {
        for (at, bit) in [
            (a.light, FrameCellV1::LIGHT_CAPTURE),
            (a.feeding, FrameCellV1::CONTACT_FEED),
            (a.strike, FrameCellV1::STRIKE),
            (a.transfer, FrameCellV1::TRANSFER),
            (a.recycling, FrameCellV1::RECYCLE),
        ] {
            if recent(at) {
                flags |= bit;
            }
        }
    }
    if recent(cell.birth_tick.get()) {
        flags |= FrameCellV1::NEWBORN;
    }
    if cell.damage_raw > 0 {
        flags |= FrameCellV1::DAMAGED;
    }
    if sim.bonds.slots(cell.id).iter().any(Option::is_some) {
        flags |= FrameCellV1::LINKED;
    }
    flags
}

/// Mirrors the v1 `Simulation::snapshot_frame` bond row mapping.
fn build_bond_row(bond_id: vitagene_core::BondId, bond: &vitagene_physics::Bond) -> FrameBondV1 {
    FrameBondV1 {
        bond_id: bond_id.raw(),
        cell_a_id: bond.cell_a.raw(),
        cell_b_id: bond.cell_b.raw(),
        rest_length_q16_16: bond.rest_length.raw(),
        strain_q16_16: i32::try_from(bond.strain_ticks.saturating_mul(65_536)).unwrap_or(i32::MAX),
        kind: 0,
        visual_flags: 0,
    }
}

/// Cooperative bounded capture pinned to one committed tick.
#[derive(Debug)]
pub struct CooperativeViewportCapture {
    header: ViewportFrameHeader,
    limits: ViewportCaptureLimits,
    started_tick: u64,
    live_cells: usize,
    live_bonds: usize,
    cells: Vec<FrameCellV1>,
    bonds: Vec<FrameBondV1>,
    depths: Vec<u32>,
    cell_cursor: usize,
    bond_cursor: usize,
    work_done: u64,
    accounted_bytes: usize,
    wire_bytes_estimate: usize,
    phenotype_cache: Option<PhenotypeCache>,
}

impl CooperativeViewportCapture {
    /// Validates limits/header, pins the current tick and preallocates bounded
    /// vectors. No frame is built until [`Self::advance`] completes.
    pub fn new(
        sim: &Simulation,
        header: ViewportFrameHeader,
        limits: ViewportCaptureLimits,
    ) -> Result<Self, ViewportCaptureError> {
        limits.validate()?;
        header.validate()?;
        let live_cells = sim.cells.len();
        let live_bonds = sim.bonds.len();
        if live_cells > limits.max_cells {
            return Err(ViewportCaptureError::CellLimitExceeded {
                limit: limits.max_cells,
                actual: live_cells,
            });
        }
        if live_bonds > limits.max_bonds {
            return Err(ViewportCaptureError::BondLimitExceeded {
                limit: limits.max_bonds,
                actual: live_bonds,
            });
        }
        let required_work = (live_cells as u64)
            .saturating_add(live_bonds as u64)
            .saturating_add(1);
        if required_work > limits.max_work_units {
            return Err(ViewportCaptureError::WorkBudgetExceeded {
                limit: limits.max_work_units,
                required: required_work,
            });
        }
        let heap_bytes = ViewportCaptureLimits::heap_bytes_for(live_cells, live_bonds);
        let wire_bytes_estimate =
            ViewportCaptureLimits::wire_bytes_estimate(live_cells, live_bonds);
        let required_bytes = heap_bytes.max(wire_bytes_estimate);
        if required_bytes > limits.max_frame_bytes {
            return Err(ViewportCaptureError::ByteLimitExceeded {
                limit: limits.max_frame_bytes,
                required: required_bytes,
            });
        }
        let accounted_bytes = required_bytes;
        let cells = Vec::with_capacity(live_cells);
        let bonds = Vec::with_capacity(live_bonds);
        let depths = Vec::with_capacity(live_cells);
        Ok(Self {
            header,
            limits,
            started_tick: sim.tick.get(),
            live_cells,
            live_bonds,
            cells,
            bonds,
            depths,
            cell_cursor: 0,
            bond_cursor: 0,
            work_done: 0,
            accounted_bytes,
            wire_bytes_estimate,
            phenotype_cache: Some(PhenotypeCache::new()),
        })
    }

    /// Limits used by this capture.
    pub const fn limits(&self) -> ViewportCaptureLimits {
        self.limits
    }

    /// Tick pinned when the capture started.
    pub const fn started_tick(&self) -> u64 {
        self.started_tick
    }

    /// Total deterministic work units required by the pinned state.
    pub const fn required_work_units(&self) -> u64 {
        (self.live_cells as u64)
            .saturating_add(self.live_bonds as u64)
            .saturating_add(1)
    }

    /// Advances capture by at most `slice_work_units` deterministic units.
    pub fn advance(
        &mut self,
        sim: &Simulation,
        slice_work_units: u64,
    ) -> Result<CaptureProgress, ViewportCaptureError> {
        if slice_work_units == 0 {
            return Err(ViewportCaptureError::InvalidWorkSlice(
                "slice_work_units must be greater than zero",
            ));
        }
        if sim.tick.get() != self.started_tick {
            return Err(ViewportCaptureError::StaleTick {
                started_tick: self.started_tick,
                current_tick: sim.tick.get(),
            });
        }
        let mut remaining = slice_work_units;
        while remaining > 0 {
            if self.cell_cursor < self.live_cells {
                let take = remaining.min((self.live_cells - self.cell_cursor) as u64) as usize;
                let mut cache = self.phenotype_cache.take().unwrap_or_default();
                for cell in sim.cells.iter().skip(self.cell_cursor).take(take) {
                    self.cells.push(build_cell_row(sim, cell, &mut cache));
                    self.depths.push(cell.birth_depth);
                }
                self.phenotype_cache = Some(cache);
                self.cell_cursor += take;
                self.work_done = self.work_done.saturating_add(take as u64);
                remaining -= take as u64;
                if take == 0 {
                    break;
                }
                continue;
            }
            if self.bond_cursor < self.live_bonds {
                let take = remaining.min((self.live_bonds - self.bond_cursor) as u64) as usize;
                for (bond_id, bond) in sim.bonds.iter().skip(self.bond_cursor).take(take) {
                    self.bonds.push(build_bond_row(bond_id, bond));
                }
                self.bond_cursor += take;
                self.work_done = self.work_done.saturating_add(take as u64);
                remaining -= take as u64;
                if take == 0 {
                    break;
                }
                continue;
            }
            // Finalize costs one deterministic work unit.
            self.work_done = self.work_done.saturating_add(1);
            self.depths.sort_unstable();
            let median_birth_depth_q16_16 = if self.depths.is_empty() {
                None
            } else if self.depths.len() % 2 == 1 {
                Some(i64::from(self.depths[self.depths.len() / 2]) * 65_536)
            } else {
                let left = i64::from(self.depths[self.depths.len() / 2 - 1]);
                let right = i64::from(self.depths[self.depths.len() / 2]);
                Some((left + right) * 32_768)
            };
            let max_birth_depth = self.depths.last().copied().unwrap_or(0);
            let base_hz = i128::from(sim.config.cadence.base_hz.max(1));
            let sim_time_q32_32 = ((i128::from(self.started_tick) << 32) / base_hz)
                .clamp(i128::from(i64::MIN), i128::from(i64::MAX))
                as i64;
            let summary = FrameSummaryV1 {
                cell_count: u32::try_from(self.cells.len()).unwrap_or(u32::MAX),
                bond_count: u32::try_from(self.bonds.len()).unwrap_or(u32::MAX),
                field_tile_count: 0,
                state: self.header.state,
                speed_numerator: self.header.speed_numerator,
                speed_denominator: self.header.speed_denominator,
                sim_time_q32_32,
                median_birth_depth_q16_16,
                max_birth_depth,
            };
            let frame = SimFrameV1 {
                schema_version: SIM_FRAME_SCHEMA_VERSION_V1,
                frame_id: self.header.frame_id,
                frame_kind: FrameKindV1::Full,
                base_frame_id: None,
                world_id: self.header.world_id,
                branch_id: self.header.branch_id,
                world_epoch: self.header.world_epoch,
                revision: self.header.revision,
                tick: self.started_tick,
                summary,
                cells: std::mem::take(&mut self.cells),
                bonds: std::mem::take(&mut self.bonds),
                field_tiles: Vec::new(),
            };
            frame
                .validate()
                .map_err(|error| ViewportCaptureError::Protocol(error.to_string()))?;
            let metrics = ViewportCaptureMetrics {
                cells_scanned: self.live_cells as u64,
                bonds_scanned: self.live_bonds as u64,
                cells_included: frame.cells.len(),
                bonds_included: frame.bonds.len(),
                work_units: self.work_done,
                accounted_bytes: self.accounted_bytes,
                wire_bytes_estimate: self.wire_bytes_estimate,
            };
            return Ok(CaptureProgress::Complete(Box::new(CapturedViewportFrame {
                frame,
                metrics,
            })));
        }
        Ok(CaptureProgress::InProgress {
            work_done: self.work_done,
            cells_done: self.cell_cursor,
            bonds_done: self.bond_cursor,
        })
    }
}

impl Simulation {
    /// One-shot bounded capture of a v1-compatible Full viewport frame.
    ///
    /// Never mutates authoritative state, RNG streams or `state_hash`. On
    /// limit overflow returns a typed [`ViewportCaptureError`] without panic.
    pub fn capture_viewport_frame(
        &self,
        header: ViewportFrameHeader,
        limits: ViewportCaptureLimits,
    ) -> Result<CapturedViewportFrame, ViewportCaptureError> {
        let mut capture = CooperativeViewportCapture::new(self, header, limits)?;
        let budget = capture.required_work_units().max(1);
        match capture.advance(self, budget)? {
            CaptureProgress::Complete(captured) => Ok(*captured),
            CaptureProgress::InProgress { .. } => Err(ViewportCaptureError::Protocol(
                "cooperative capture did not complete within its full work budget".to_owned(),
            )),
        }
    }

    /// Captures a frame or returns a `FrameGap` notice for limit/stale-tick
    /// overflow. Invalid configuration/header errors are still returned as
    /// typed errors because they are caller bugs, not transport gaps.
    pub fn capture_viewport_or_gap(
        &self,
        header: ViewportFrameHeader,
        limits: ViewportCaptureLimits,
        subscription_id: SubscriptionId,
        last_frame_id: u64,
    ) -> Result<ViewportCaptureOutcome, ViewportCaptureError> {
        match self.capture_viewport_frame(header, limits) {
            Ok(captured) => Ok(ViewportCaptureOutcome::Frame(Box::new(captured))),
            Err(error) if error.is_gap_reason() => Ok(ViewportCaptureOutcome::Gap(
                ViewportFrameGap::from_capture_error(
                    subscription_id,
                    last_frame_id,
                    header.frame_id,
                    error,
                ),
            )),
            Err(error) => Err(error),
        }
    }
}

/// Non-blocking push result for [`BoundedFrameQueue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameQueuePushOutcome {
    Enqueued {
        depth: usize,
    },
    /// Queue was full; the oldest frame was dropped and its id reported.
    Coalesced {
        dropped_frame_id: u64,
        depth: usize,
    },
}

/// Queue statistics (ephemeral diagnostics).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrameQueueStats {
    pub enqueued: u64,
    pub popped: u64,
    pub coalesced_drops: u64,
    pub max_depth: usize,
}

/// Bounded latest-frames queue. `push` never blocks: at capacity it drops the
/// oldest frame and reports its id so the host can emit a `FrameGap`.
#[derive(Debug)]
pub struct BoundedFrameQueue {
    capacity: usize,
    frames: VecDeque<SimFrameV1>,
    stats: FrameQueueStats,
}

impl BoundedFrameQueue {
    /// Creates a queue with `capacity > 0`.
    pub fn new(capacity: usize) -> Result<Self, ViewportCaptureError> {
        if capacity == 0 {
            return Err(ViewportCaptureError::InvalidQueueCapacity);
        }
        Ok(Self {
            capacity,
            frames: VecDeque::with_capacity(capacity),
            stats: FrameQueueStats::default(),
        })
    }

    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub const fn stats(&self) -> FrameQueueStats {
        self.stats
    }

    /// Pushes a frame without blocking; coalesces the oldest at capacity.
    pub fn push(&mut self, frame: SimFrameV1) -> FrameQueuePushOutcome {
        if self.frames.len() >= self.capacity {
            let dropped = self
                .frames
                .pop_front()
                .expect("capacity is validated > 0 and queue is full");
            let dropped_frame_id = dropped.frame_id;
            self.frames.push_back(frame);
            self.stats.coalesced_drops = self.stats.coalesced_drops.saturating_add(1);
            self.stats.enqueued = self.stats.enqueued.saturating_add(1);
            FrameQueuePushOutcome::Coalesced {
                dropped_frame_id,
                depth: self.frames.len(),
            }
        } else {
            self.frames.push_back(frame);
            self.stats.enqueued = self.stats.enqueued.saturating_add(1);
            self.stats.max_depth = self.stats.max_depth.max(self.frames.len());
            FrameQueuePushOutcome::Enqueued {
                depth: self.frames.len(),
            }
        }
    }

    /// Pops the oldest queued frame.
    pub fn pop(&mut self) -> Option<SimFrameV1> {
        let frame = self.frames.pop_front();
        if frame.is_some() {
            self.stats.popped = self.stats.popped.saturating_add(1);
        }
        frame
    }

    /// Drops all queued frames; returns how many were dropped.
    pub fn clear(&mut self) -> usize {
        let dropped = self.frames.len();
        self.frames.clear();
        dropped
    }
}

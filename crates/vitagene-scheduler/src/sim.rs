//! Deterministic headless simulation orchestrator (fixed 60 Hz tick, 8 phases).
//!
//! # Tick contract (ADR-0006)
//! Tick 0 is the fully materialized initial state. [`Simulation::step`]
//! advances to tick 1 first; every phase checks [`Tick::is_due`] against the
//! configured cadence. With defaults:
//!
//! | Tick | Due phases (in pipeline order) |
//! | --- | --- |
//! | every tick | maintenance (metabolism stage), physics (if physics_hz), commit |
//! | 2, 4, 6, ... | perception + GeneVM + action resolution + evolution (30 Hz) |
//! | 3, 6, 9, ... | environment / chemistry fields (20 Hz) |
//! | 6, 12, 18, ... | light accumulator + metabolic intents (10 Hz) |
//! | 60, 120, ... | statistics / metrics sample (1 Hz) |
//!
//! Pipeline order per processed tick:
//! 1. **Environment**: chemistry step (`20 Hz`) with conservation check.
//! 2. **Perception + GeneVM** (`30 Hz`): for live cells in ascending `CellId`
//!    order build [`SenseInputs`], seed VM fuel from `cell.energy_raw`,
//!    execute [`GeneVm::run_tick`], write remaining fuel back to
//!    `cell.energy_raw`, and record the difference as heat (no double charge).
//!    Metabolic intents (`ABSORB`/`SYNTHESIZE`/`CONVERT`) are queued into the
//!    pending metabolic window; all other intents become canonical
//!    [`ActionEnvelope`]s.
//! 3. **Action resolution** (`30 Hz`): non-metabolic envelopes are ordered by
//!    priority desc, `CellId` asc, tick asc, `action_ordinal` asc. `REPLICATE`
//!    validates and calls [`CellStore::start_replication`] (copy cost charged
//!    by `vitagene-cell` and recorded as heat); `DIVIDE` is accepted only when
//!    the cell is already `ReadyToDivide` and records a division request for
//!    the evolution stage. `EXPRESS`/`SILENCE`/`RECEIVE` are internal VM
//!    effects already applied in the VM tick (accepted no-ops; `RECEIVE`
//!    counts). Scheduler-owned physical mechanics resolve deterministically
//!    and charge energy into `heat_raw`: `MOVE`/`ROTATE`/`THRUST`,
//!    `ATTACH` (mutual intents batched through `resolve_attach_requests` at
//!    phase end) / `DETACH` / `TRANSFER` over bonds, `EMIT`/`RECEIVE` via the
//!    `Signal` field, `REPAIR`, and `EXCHANGE`/`INTEGRATE` HGT with lineage
//!    provenance. `REINFORCE`/`DIGEST`/`PUNCTURE` are rejected atomically as
//!    unsupported.
//! 4. **Metabolism, maintenance & bond upkeep**: every base tick advances age,
//!    charges basal maintenance (`cell.maintenance_cost_raw`, death on
//!    failure), charges bond upkeep when due (`charge_bond_upkeep`, rupture on
//!    failure), and sweeps unviable cells (energy <= 0, ruptured membrane,
//!    damage limit).
//!    On `10 Hz` metabolic ticks: add local light to each cell accumulator, then
//!    apply pending metabolic envelopes. Cells are ordered by highest pending
//!    intent priority descending, then `CellId` ascending; within one cell,
//!    intents execute as `ABSORB` (channel ascending) followed by reactions in
//!    the v1 catalog execution order `0, 2, 1, 3, 4, 5, 6, 8`, at most one
//!    quantum per reaction kind (and one per absorbed channel) per cell per
//!    metabolic tick. The earliest (tick, ordinal) pending intent per key wins;
//!    later duplicates are counted as deduplicated. Each intent is applied
//!    through [`vitagene_metabolism::apply_intent`] with [`WorldEnv`] backed by
//!    world fields + local organic grids. Reaction `heat_raw` and
//!    `external_energy_raw` are accumulated in the audit ledger.
//! 5. **Physics** (`60 Hz`): sync body pos/vel/radius/mass from cells, step
//!    [`step_physics_with_flow`], sync back and update the world spatial
//!    index. Physics rupture heat is diagnostic only (not part of `U`).
//! 6. **Evolution** (`30 Hz`): advance every cell's replication state machine
//!    via [`CellStore::advance_replication`]; for `ReadyToDivide` cells with a
//!    validated `DIVIDE` request, plan a daughter spawn with
//!    [`plan_division_spawn`] (16 directions, non-overlap, walls/torus), reject
//!    at `max_cells` or insufficient division energy, produce the child genome
//!    via [`reproduce_genome`], then call [`CellStore::divide`] with a real
//!    non-overlap placement predicate. On success: division cost is recorded
//!    as heat, the child body/VmState/ComponentTracker entry is added, and a
//!    mutated genome gets a lineage mutation record (unchanged genomes reuse
//!    the parent's genome node and mark it extant).
//! 7. **Commit/statistics** (`1 Hz`): build [`PopulationMetrics`] and push a
//!    time-series row. State hash is computed on demand from canonical state.
//!
//! # Death and matter return
//! Any death uses [`CellStore::kill_cell`] / `charge_maintenance` outcome:
//! `B+M+F+D -> detritus grid at the cell's field cell`, `N -> local Nutrients
//! field cell`, `X -> local Toxins field cell`, remaining free energy and the
//! `F -> D` potential loss go to `heat_raw`.
//!
//! # Units
//! All state is integer/raw Q16.16. Energy: `1u = 256 raw`, `1E = 65_536 raw`.
//! Matter: `1q = 65_536 raw`. Sense channel mapping is documented at
//! [`build_sense_inputs`]; notably `SENSE ENERGY` reports cell energy in
//! Q16.16 `u` units (`energy_raw * 256`) so promoter thresholds like
//! `WHEN ENERGY >= 1536` compare against whole `u`.

use std::collections::{BTreeMap, BTreeSet};

use vitagene_analytics::{
    CellObservation, FieldTotal, MetricsTimeSeries, PopulationMetrics, PopulationSample,
};
use vitagene_cell::units::{Q_RAW, U_RAW};
use vitagene_cell::{
    Cell, CellConfig, CellStore, DeathCause, DeathOutcome, MaintenanceOutcome, ReplicationAdvance,
};
use vitagene_chemistry::{Chemistry, StepReport};
use vitagene_core::{
    BondId, CellId, Fx, GenomeId, OrganismId, Pcg32, STREAM_MUTATION, STREAM_SIMULATION, Tick, Vec2,
};
use vitagene_evolution::{lineage_mutation_kind, reproduce_genome};
use vitagene_genevm::{ActionIntent, CellActions, GeneVm, SenseInputs, VmState};
use vitagene_genome::{Channel, Genome, GenomeStore, ScanChannel, assemble};
use vitagene_lineage::{LineageGraph, LineageId, MutationKind as LineageMutationKind};
use vitagene_metabolism::{
    MetabolicEffect, ReactionCatalog, ResourceKind, TestEnvironment, accumulate_light, apply_intent,
};
use vitagene_morphogenesis::{
    AttachRequest, CellBalance, ComponentTracker, DivisionPlacement, bond_upkeep_due,
    charge_bond_upkeep, detach_pair, division_direction, plan_division_spawn,
    resolve_attach_requests, spawn_daughter_body,
};
use vitagene_physics::{
    BondStore, PhysicsBody, PhysicsConfig, mass_for_components, radius_from_components,
    step_physics_with_flow,
};
use vitagene_replay::{ExternalInputKind, InputRecord, Phase, ReplayLog};
use vitagene_world::{FieldChannel, World, WorldError};

use crate::actions::{
    ActionEnvelope, MetabolicKey, is_metabolic_intent, metabolic_key, order_action_envelopes,
};
use crate::audit::{BalanceAudit, MATTER_RESOURCE_COUNT, SimCounters, SimSummary, WorldBounds};
use crate::capture::{
    CapturedActivation, CapturedDeath, CapturedDivision, TickCapture, TickCapturePlan,
    entry_from_step, promoter_reason_for_activation,
};
use crate::config::{CadenceConfig, HEADING_FULL_TURN_RAW, LIGHT_FULL_RAW, SimConfig};
use crate::env::{WorldEnv, field_cell_coords, sample_local_light_raw};
use crate::error::SimError;
use vitagene_protocol::sim_v2_queries::SimV2PromoterReason;

/// Lineage tag assigned to the founder lineage (all descendants of the
/// initially interned genome via vertical inheritance).
pub const FOUNDER_LINEAGE_ID: LineageId = LineageId(1);

/// Maximum pending metabolic intents retained per cell between two metabolic
/// ticks. Bounds memory under multi-intent genomes; excess intents are dropped
/// and counted as metabolic rejections.
pub const PENDING_METABOLIC_LIMIT: usize = 64;

/// Staged horizontal gene transfer acquired by a successful `EXCHANGE` and
/// waiting for the recipient's next `INTEGRATE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PendingHgt {
    /// Genome of the donor cell at exchange time.
    pub donor_genome: GenomeId,
    /// Donor cell that supplied the fragment.
    pub donor_cell: CellId,
    /// Tick at which the exchange was resolved.
    pub tick: Tick,
}

/// Deterministic lattice placement for founder cells at tick 0.
///
/// Places `count` positions on a centered column-major-by-row grid (row-major
/// fill) with the given spacing, normalized under the world boundary. With
/// `count == 0` returns an empty vector.
pub fn founder_positions(count: u32, world: &World, spacing: Fx) -> Vec<Vec2> {
    if count == 0 {
        return Vec::new();
    }
    let n = count as usize;
    let mut cols = 1usize;
    while cols.saturating_mul(cols) < n {
        cols += 1;
    }
    let rows = n.div_ceil(cols);
    let extent = world.world_size();
    let spacing_raw = i64::from(spacing.raw());
    let block_w = spacing_raw.saturating_mul(cols.saturating_sub(1) as i64);
    let block_h = spacing_raw.saturating_mul(rows.saturating_sub(1) as i64);
    let origin_x = (i64::from(extent.x.raw()).saturating_sub(block_w)) / 2;
    let origin_y = (i64::from(extent.y.raw()).saturating_sub(block_h)) / 2;
    let mut out = Vec::with_capacity(n);
    for index in 0..n {
        let col = (index % cols) as i64;
        let row = (index / cols) as i64;
        let x = origin_x.saturating_add(col.saturating_mul(spacing_raw));
        let y = origin_y.saturating_add(row.saturating_mul(spacing_raw));
        let x = x.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        let y = y.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        out.push(world.normalize_position(Vec2::new(Fx::from_raw(x), Fx::from_raw(y))));
    }
    out
}

/// Radius of a cell derived from structural pools `B + M` in raw q.
pub fn cell_radius(cell: &Cell, config: &PhysicsConfig) -> Fx {
    radius_from_components(
        Fx::from_raw(cell.b_raw.max(0)),
        Fx::from_raw(cell.m_raw.max(0)),
        config,
    )
}

/// Inertial mass of a cell derived from all matter pools in raw q.
pub fn cell_mass(cell: &Cell, config: &PhysicsConfig) -> Fx {
    mass_for_components(
        Fx::from_raw(cell.b_raw.max(0)),
        Fx::from_raw(cell.m_raw.max(0)),
        Fx::from_raw(cell.f_raw.max(0)),
        Fx::from_raw(cell.n_raw.max(0)),
        Fx::from_raw(cell.x_raw.max(0)),
        config,
    )
}

/// Builds the deterministic sensory input snapshot for one cell from local
/// fields, cell state and interpolated field gradients.
///
/// Channel mapping (Q16.16 raw values):
/// * `NUTRIENTS` (0): local `Nutrients` field sample (Q16.16 `q`).
/// * `ENERGY` (1): cell free energy in Q16.16 `u` units (`energy_raw * 256`).
/// * `LIGHT` (2), `TEMPERATURE` (3), `OXYGEN` (4), `TOXINS` (5),
///   `SIGNAL` (11), `PHEROMONE` (12): local field samples (bilinear).
/// * `BIOMASS` (6): cell `b_raw` (Q16.16 `q`).
/// * `WATER` (7): 0 (unused).
/// * `INTEGRITY` (8): `membrane_integrity_raw`.
/// * `AGE` (9): age in Q16.16 ticks.
/// * `NEIGHBORS` (10): nearby live cell count in Q16.16, from the world
///   spatial index within `3 * radius`.
/// * `DAMAGE` (13): `damage_raw`.
/// * `WASTE` (14): cell detritus pool `d_raw`.
/// * `KIN` (15): 0 (unused; kin recognition is a later stage).
///
/// Gradients for field-backed channels are the X central difference
/// `sample(pos + cell_size) - sample(pos - cell_size)` in raw Q16.16.
/// `ScanChannel::Neighbors`, `Food`, `Danger`, `Signal` are filled from the
/// same local observations; other scan slots are zero. Every `RECEIVE` slot
/// (`0..16`) carries the local bilinear `Signal` field sample (v1 has a single
/// physical signal channel).
pub fn build_sense_inputs(world: &World, cell: &Cell, tick: Tick) -> SenseInputs {
    let pos = cell.position;
    let mut inputs = SenseInputs::new();

    let local_n = world.sample_field(FieldChannel::Nutrients, pos);
    let local_light = world.sample_field(FieldChannel::Light, pos);
    let local_temp = world.sample_field(FieldChannel::Temperature, pos);
    let local_o2 = world.sample_field(FieldChannel::Oxygen, pos);
    let local_tox = world.sample_field(FieldChannel::Toxins, pos);
    let local_signal = world.sample_field(FieldChannel::Signal, pos);

    let energy_u_q16 =
        (i64::from(cell.energy_raw.max(0)) * 256).clamp(0, i64::from(i32::MAX)) as i32;
    inputs.set_channel(Channel::Nutrients, local_n.raw());
    inputs.set_channel(Channel::Energy, energy_u_q16);
    inputs.set_channel(Channel::Light, local_light.raw());
    inputs.set_channel(Channel::Temperature, local_temp.raw());
    inputs.set_channel(Channel::Oxygen, local_o2.raw());
    inputs.set_channel(Channel::Toxins, local_tox.raw());
    inputs.set_channel(Channel::Biomass, cell.b_raw);
    inputs.set_channel(Channel::Water, 0);
    inputs.set_channel(Channel::Integrity, cell.membrane_integrity_raw);
    let age_q16 =
        (cell.age_at(tick).min((i32::MAX as u64) / 65_536) as i64).saturating_mul(65_536) as i32;
    inputs.set_channel(Channel::Age, age_q16);
    let query_radius = cell.radius.max(Fx::ZERO).saturating_mul_int(3);
    let neighbors = world
        .query_radius(pos, query_radius)
        .into_iter()
        .filter(|id| *id != cell.id)
        .count()
        .min(32_767);
    let neighbors_q16 = (neighbors as i64 * 65_536) as i32;
    inputs.set_channel(Channel::Neighbors, neighbors_q16);
    inputs.set_channel(Channel::Signal, local_signal.raw());
    inputs.set_channel(Channel::Pheromone, local_signal.raw());
    inputs.set_channel(Channel::Damage, cell.damage_raw);
    inputs.set_channel(Channel::Waste, cell.d_raw);
    inputs.set_channel(Channel::Kin, 0);

    inputs.set_gradient(
        Channel::Nutrients,
        field_gradient_raw(world, FieldChannel::Nutrients, pos),
    );
    inputs.set_gradient(
        Channel::Light,
        field_gradient_raw(world, FieldChannel::Light, pos),
    );
    inputs.set_gradient(
        Channel::Temperature,
        field_gradient_raw(world, FieldChannel::Temperature, pos),
    );
    inputs.set_gradient(
        Channel::Oxygen,
        field_gradient_raw(world, FieldChannel::Oxygen, pos),
    );
    inputs.set_gradient(
        Channel::Toxins,
        field_gradient_raw(world, FieldChannel::Toxins, pos),
    );
    inputs.set_gradient(
        Channel::Signal,
        field_gradient_raw(world, FieldChannel::Signal, pos),
    );
    inputs.set_gradient(
        Channel::Pheromone,
        field_gradient_raw(world, FieldChannel::Signal, pos),
    );

    inputs.set_scan(ScanChannel::Neighbors, neighbors_q16);
    inputs.set_scan(ScanChannel::Food, local_n.raw());
    inputs.set_scan(ScanChannel::Danger, local_tox.raw());
    inputs.set_scan(ScanChannel::Signal, local_signal.raw());
    // v1 exposes one physical diffusible Signal field; every 4-bit RECEIVE
    // slot windows the same local bilinear sample.
    let signal_raw = local_signal.raw();
    for slot in 0..16 {
        inputs.set_received_signal(slot, signal_raw);
    }
    inputs
}

fn field_gradient_raw(world: &World, channel: FieldChannel, pos: Vec2) -> i32 {
    let step = world.cell_size();
    let plus = world.sample_field(channel, Vec2::new(pos.x.saturating_add(step), pos.y));
    let minus = world.sample_field(channel, Vec2::new(pos.x.saturating_sub(step), pos.y));
    plus.raw().saturating_sub(minus.raw())
}

struct Totals {
    matter: [i64; MATTER_RESOURCE_COUNT],
    matter_cells: i64,
    matter_fields: i64,
    matter_organic: i64,
    detritus_pool: i64,
    free_energy: i64,
    weighted_matter: i128,
    potential: i64,
    total_matter: i64,
}

/// Converts the global weighted matter sum `sum(matter_raw * potential_u_per_q)`
/// into raw Q16.16 chemical potential energy.
///
/// This is the single global potential function used by the conservation
/// audit and by phase transitions. Rounding once over the aggregate stock
/// (instead of once per resource kind) makes the per-transition potential
/// deltas consistent with the audited pool: transferring matter between
/// resources with equal potential (`B`/`M`/`D` all 48u/q) no longer drifts by
/// one raw unit per event.
pub(crate) fn potential_from_weighted_matter(weighted_matter: i128) -> i64 {
    let scale = i128::from(Q_RAW / U_RAW);
    let potential = weighted_matter / scale;
    potential.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

fn weighted_matter_of(matter: &[i64; MATTER_RESOURCE_COUNT]) -> i128 {
    let mut weighted = 0i128;
    for resource in ResourceKind::ALL {
        weighted += i128::from(matter[resource.index()]) * i128::from(resource.potential_u_per_q());
    }
    weighted
}

fn cell_matter_snapshot(cell: &Cell) -> ([i64; MATTER_RESOURCE_COUNT], i64) {
    let matter = [
        i64::from(cell.n_raw.max(0)),
        i64::from(cell.f_raw.max(0)),
        i64::from(cell.b_raw.max(0)),
        i64::from(cell.m_raw.max(0)),
        i64::from(cell.d_raw.max(0)),
        i64::from(cell.x_raw.max(0)),
    ];
    let energy = i64::from(cell.energy_raw.max(0));
    (matter, energy)
}

/// Deterministic headless simulation world.
///
/// See the module documentation for the tick pipeline and conservation audit.
/// All state is integer/Q16.16; iteration order is ascending stable IDs.
pub struct Simulation {
    pub(crate) config: SimConfig,
    pub(crate) tick: Tick,
    pub(crate) world: World,
    pub(crate) cells: CellStore,
    pub(crate) bodies: Vec<PhysicsBody>,
    pub(crate) bonds: BondStore,
    pub(crate) genomes: GenomeStore,
    pub(crate) chemistry: Chemistry,
    pub(crate) catalog: ReactionCatalog,
    pub(crate) components: ComponentTracker,
    pub(crate) lineage: LineageGraph,
    pub(crate) vm_states: BTreeMap<CellId, VmState>,
    pub(crate) vm_slot: Option<GeneVm>,
    pub(crate) action_buf: CellActions,
    pub(crate) pending_metabolic: BTreeMap<CellId, Vec<ActionEnvelope>>,
    pub(crate) divide_requests: BTreeSet<CellId>,
    pub(crate) headings: BTreeMap<CellId, i32>,
    pub(crate) pending_attach: BTreeMap<CellId, AttachRequest>,
    pub(crate) pending_hgt: BTreeMap<CellId, PendingHgt>,
    pub(crate) organic_fuel: Vec<i64>,
    pub(crate) organic_detritus: Vec<i64>,
    /// Exact global matter weight `sum(matter_raw * potential_u_per_q)`.
    /// Derived from cells/fields/organic grids; maintained incrementally so
    /// phase transitions can compute the audited potential delta in O(1).
    pub(crate) weighted_matter_sum: i128,
    pub(crate) stream_simulation: Pcg32,
    pub(crate) rng_mutation: Pcg32,
    pub(crate) replay: ReplayLog,
    pub(crate) metrics: MetricsTimeSeries,
    pub(crate) last_metrics: Option<PopulationMetrics>,
    pub(crate) counters: SimCounters,
    pub(crate) initial_matter_raw: i64,
    pub(crate) initial_energy_pool_raw: i64,
    pub(crate) heat_raw: i64,
    pub(crate) external_energy_input_raw: i64,
    pub(crate) external_matter_input_raw: i64,
    pub(crate) matter_decay_sink_raw: i64,
    pub(crate) last_chemistry_report: Option<StepReport>,
    pub(crate) capture_plan: TickCapturePlan,
    pub(crate) tick_capture: TickCapture,
}

impl std::fmt::Debug for Simulation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Simulation")
            .field("tick", &self.tick)
            .field("cells", &self.cells.len())
            .field("genomes", &self.genomes.len())
            .field("heat_raw", &self.heat_raw)
            .finish()
    }
}

impl Simulation {
    /// Creates a tick-0 simulation from a validated config and decoded founder
    /// genome.
    ///
    /// All initial cells reference the interned founder `GenomeId`; the
    /// founder is registered in the lineage graph and as a replay scenario
    /// input record. `config.initial_cells` founders are spawned on the
    /// deterministic lattice from [`founder_positions`].
    pub fn new(config: SimConfig, founder_genome: &Genome) -> Result<Self, SimError> {
        config.validate()?;
        let world = World::new(config.world)?;
        let chemistry = Chemistry::new(config.chemistry)?;
        let catalog = ReactionCatalog::default_v1();
        catalog.validate(&config.metabolism)?;
        let interval = if config.cadence.statistics_hz == 0 {
            0
        } else {
            u64::from(
                config
                    .cadence
                    .base_hz
                    .checked_div(config.cadence.statistics_hz)
                    .unwrap_or(0)
                    .max(1),
            )
        };
        let metrics = match config.metrics_max_rows {
            Some(max_rows) => MetricsTimeSeries::bounded(interval, max_rows),
            None => MetricsTimeSeries::new(interval),
        };
        let seed = config.seed;
        let initial_cells = config.initial_cells;
        let spacing = config.initial_spacing;
        let vm = GeneVm::with_fuel(config.vm.clone(), 0);
        let sim = Self {
            config,
            tick: Tick::ZERO,
            world,
            cells: CellStore::new(),
            bodies: Vec::new(),
            bonds: BondStore::new(),
            genomes: GenomeStore::new(),
            chemistry,
            catalog,
            components: ComponentTracker::new(),
            lineage: LineageGraph::new(),
            vm_states: BTreeMap::new(),
            vm_slot: Some(vm),
            action_buf: CellActions::new(),
            pending_metabolic: BTreeMap::new(),
            divide_requests: BTreeSet::new(),
            headings: BTreeMap::new(),
            pending_attach: BTreeMap::new(),
            pending_hgt: BTreeMap::new(),
            organic_fuel: Vec::new(),
            organic_detritus: Vec::new(),
            weighted_matter_sum: 0,
            stream_simulation: Pcg32::new(seed, u64::from(STREAM_SIMULATION)),
            rng_mutation: Pcg32::new(seed, u64::from(STREAM_MUTATION)),
            replay: ReplayLog::with_default_limits(),
            metrics,
            last_metrics: None,
            counters: SimCounters::default(),
            initial_matter_raw: 0,
            initial_energy_pool_raw: 0,
            heat_raw: 0,
            external_energy_input_raw: 0,
            external_matter_input_raw: 0,
            matter_decay_sink_raw: 0,
            last_chemistry_report: None,
            capture_plan: TickCapturePlan::default(),
            tick_capture: TickCapture::default(),
        };
        let mut sim = sim;
        sim.initialize_fields()?;
        let genome_id = sim.genomes.intern_genome(founder_genome)?;
        let positions = founder_positions(initial_cells, &sim.world, spacing);
        for position in positions {
            sim.spawn_cell_at(genome_id, position)?;
        }
        let totals = sim.compute_totals();
        sim.weighted_matter_sum = totals.weighted_matter;
        sim.initial_matter_raw = totals.total_matter;
        sim.initial_energy_pool_raw = totals.free_energy.saturating_add(totals.potential);
        let payload = genesis_digest_bytes(&sim.config, genome_id);
        let seq = sim.replay.next_seq();
        sim.replay.append(InputRecord::new(
            seq,
            Tick::ZERO,
            Phase::INTAKE,
            ExternalInputKind::ScenarioChange,
            payload,
        ))?;
        Ok(sim)
    }

    /// Assembles `source` and creates a tick-0 simulation with it as founder.
    pub fn from_asm(config: SimConfig, source: &str) -> Result<Self, SimError> {
        let genome = assemble(source)?;
        Self::new(config, &genome)
    }

    /// Decodes canonical VGEN bytes and creates a tick-0 simulation with the
    /// genome as founder.
    pub fn from_genome_bytes(config: SimConfig, bytes: &[u8]) -> Result<Self, SimError> {
        let genome = Genome::decode(bytes)?;
        Self::new(config, &genome)
    }

    /// Spawns an additional founder-depth cell at tick 0.
    ///
    /// Only allowed before the first [`Simulation::step`] so that the tick-0
    /// initial conservation ledger includes the cell. Later births happen only
    /// through validated evolution division.
    pub fn spawn_cell_at(&mut self, genome: GenomeId, position: Vec2) -> Result<CellId, SimError> {
        if self.tick != Tick::ZERO || self.counters.ticks_stepped != 0 {
            return Err(SimError::Invariant(
                "spawn_cell_at is only allowed at tick 0 before stepping",
            ));
        }
        if !self.genomes.contains(genome) {
            return Err(SimError::MissingGenome(genome));
        }
        let normalized = self.world.normalize_position(position);
        let cell_id = self
            .cells
            .spawn(genome, normalized, self.tick, &self.config.cell)?;
        let physics = self.config.physics;
        let (radius, mass) = {
            let cell = self
                .cells
                .get_mut(cell_id)
                .ok_or(SimError::MissingCell(cell_id))?;
            cell.position = normalized;
            cell.radius = cell_radius(cell, &physics);
            (cell.radius, cell_mass(cell, &physics))
        };
        self.world
            .insert_cell(cell_id, normalized)
            .map_err(|error| SimError::World(WorldError::Spatial(error)))?;
        self.insert_body_sorted(PhysicsBody::new(cell_id, normalized, radius, mass));
        self.vm_states.insert(cell_id, VmState::new(0));
        self.headings.insert(cell_id, 0);
        let _ = self.components.add_cell(cell_id, self.tick);
        if !self.lineage.contains(genome) {
            let digest = self.genomes.get_digest(genome);
            self.lineage
                .add_founder(genome, self.tick, cell_id, FOUNDER_LINEAGE_ID, digest)?;
        } else {
            let _ = self.lineage.mark_extant(genome);
        }
        // Tick-0 spawning is part of the initial state: refresh the initial
        // conservation ledger so it includes the new founder's energy/matter.
        if self.tick == Tick::ZERO && self.counters.ticks_stepped == 0 {
            let totals = self.compute_totals();
            self.weighted_matter_sum = totals.weighted_matter;
            self.initial_matter_raw = totals.total_matter;
            self.initial_energy_pool_raw = totals.free_energy.saturating_add(totals.potential);
        }
        Ok(cell_id)
    }

    fn initialize_fields(&mut self) -> Result<(), SimError> {
        let width = self.world.width_cells();
        let height = self.world.height_cells();
        for channel in FieldChannel::ALL {
            self.world.fill_field(channel, Fx::ZERO);
        }
        let light = self.config.light_uniform_raw;
        let gradient = self.config.light_gradient_raw_per_cell;
        let light_gradient = self.config.light_gradient;
        let light_cycle = self.config.light_cycle;
        let nutrient_patches = self.config.nutrient_patches;
        if let Some(cycle) = light_cycle {
            self.world.fill_field(
                FieldChannel::Light,
                Fx::from_raw(cycle.level_raw_at(Tick::ZERO)),
            );
        } else if let Some(linear) = light_gradient {
            for y in 0..height {
                for x in 0..width {
                    let raw = crate::config::light_gradient_raw_at(&linear, width, height, x, y);
                    self.world
                        .set_field(FieldChannel::Light, x, y, Fx::from_raw(raw));
                }
            }
        } else if gradient == 0 {
            self.world
                .fill_field(FieldChannel::Light, Fx::from_raw(light));
        } else {
            for y in 0..height {
                for x in 0..width {
                    let raw = i64::from(light) + i64::from(gradient) * i64::from(x);
                    let clamped = raw.clamp(0, i64::from(LIGHT_FULL_RAW)) as i32;
                    self.world
                        .set_field(FieldChannel::Light, x, y, Fx::from_raw(clamped));
                }
            }
        }
        if let Some(patches) = nutrient_patches {
            self.world
                .fill_field(FieldChannel::Nutrients, Fx::from_raw(patches.outside_raw));
            let centers = crate::config::nutrient_patch_centers(&patches, width, height);
            let radius_sq = i64::from(patches.radius) * i64::from(patches.radius);
            for &(cx, cy) in &centers {
                let r = i64::from(patches.radius);
                let y_start = i64::from(cy).saturating_sub(r).max(0) as u32;
                let y_end = (i64::from(cy) + r).min(i64::from(height) - 1);
                let x_start = i64::from(cx).saturating_sub(r).max(0) as u32;
                let x_end = (i64::from(cx) + r).min(i64::from(width) - 1);
                for y in y_start..=y_end as u32 {
                    for x in x_start..=x_end as u32 {
                        let dx = i64::from(x) - i64::from(cx);
                        let dy = i64::from(y) - i64::from(cy);
                        if dx * dx + dy * dy <= radius_sq {
                            self.world.set_field(
                                FieldChannel::Nutrients,
                                x,
                                y,
                                Fx::from_raw(patches.inside_raw),
                            );
                        }
                    }
                }
            }
        } else {
            self.world.fill_field(
                FieldChannel::Nutrients,
                Fx::from_raw(self.config.nutrients_uniform_raw),
            );
        }
        self.world.fill_field(
            FieldChannel::Toxins,
            Fx::from_raw(self.config.toxins_uniform_raw),
        );
        self.world.fill_field(
            FieldChannel::Temperature,
            Fx::from_raw(self.config.temperature_uniform_raw),
        );
        let total_fields = width as usize * height as usize;
        self.organic_fuel = vec![self.config.initial_fuel_raw_per_cell; total_fields];
        self.organic_detritus = vec![self.config.initial_detritus_raw_per_cell; total_fields];
        Ok(())
    }

    pub(crate) fn insert_body_sorted(&mut self, body: PhysicsBody) {
        match self.bodies.last() {
            Some(last) if last.id < body.id => self.bodies.push(body),
            None => self.bodies.push(body),
            _ => {
                let index = self.bodies.partition_point(|b| b.id < body.id);
                self.bodies.insert(index, body);
            }
        }
    }

    /// Advances the simulation by one processed base tick.
    ///
    /// Debugger capture (`tick_capture`) is cleared at the start of every step
    /// and also discarded when the step fails, so partial mid-tick captures
    /// never escape to the host.
    pub fn step(&mut self) -> Result<(), SimError> {
        self.tick_capture = TickCapture::default();
        let result = self.step_inner();
        if result.is_err() {
            self.tick_capture = TickCapture::default();
        }
        result
    }

    fn step_inner(&mut self) -> Result<(), SimError> {
        let next = self.tick.checked_next().ok_or(SimError::TickOverflow)?;
        self.tick = next;
        if let Some(cycle) = self.config.light_cycle {
            self.world
                .fill_field(FieldChannel::Light, Fx::from_raw(cycle.level_raw_at(next)));
        }
        let cadence = self.config.cadence;
        if cadence.is_due(next, cadence.environment_hz) {
            self.environment_phase()?;
        }
        if cadence.is_due(next, cadence.genevm_hz) {
            self.vm_and_actions_phase()?;
        }
        self.metabolism_phase()?;
        self.bond_upkeep_phase()?;
        if cadence.is_due(next, cadence.physics_hz) {
            self.physics_phase()?;
        }
        if cadence.is_due(next, cadence.evolution_hz) {
            self.evolution_phase()?;
        }
        if cadence.is_due(next, cadence.statistics_hz) {
            self.statistics_phase()?;
        }
        self.counters.ticks_stepped = self.counters.ticks_stepped.saturating_add(1);
        Ok(())
    }

    /// Steps `ticks` base ticks sequentially.
    pub fn run_ticks(&mut self, ticks: u64) -> Result<(), SimError> {
        for _ in 0..ticks {
            self.step()?;
        }
        Ok(())
    }

    // -----------------------------------------------------------------
    // Phases
    // -----------------------------------------------------------------

    fn environment_phase(&mut self) -> Result<(), SimError> {
        let report = self.chemistry.step(&mut self.world)?;
        if !report.is_conserved() {
            return Err(SimError::ChemistryNotConserved {
                tick: self.tick,
                imbalance_raw: report.max_abs_imbalance_raw(),
            });
        }
        for channel in [FieldChannel::Nutrients, FieldChannel::Toxins] {
            let sink = report.audit(channel).sink_raw;
            if sink != 0 {
                self.matter_decay_sink_raw = self
                    .matter_decay_sink_raw
                    .checked_add(sink)
                    .ok_or(SimError::Overflow("matter decay sink"))?;
            }
        }
        self.counters.chemistry_steps += 1;
        self.last_chemistry_report = Some(report);
        Ok(())
    }

    fn vm_and_actions_phase(&mut self) -> Result<(), SimError> {
        let tick = self.tick;
        let ids: Vec<CellId> = self.cells.ids().collect();
        let mut outgoing_metabolic: Vec<ActionEnvelope> = Vec::new();
        let mut resolved: Vec<ActionEnvelope> = Vec::new();

        for id in ids {
            let Some(cell) = self.cells.get(id) else {
                continue;
            };
            if !cell.is_alive() {
                continue;
            }
            let genome_id = cell.genome;
            let inputs = build_sense_inputs(&self.world, cell, tick);
            let capture_instructions = self.capture_plan.needs_instructions(id);
            let mut vm = self
                .vm_slot
                .take()
                .ok_or(SimError::Invariant("VM scratch slot missing"))?;
            let mut state = self
                .vm_states
                .remove(&id)
                .unwrap_or_else(|| VmState::new(0));
            let energy_before = self.cells.get(id).map(|c| c.energy_raw.max(0)).unwrap_or(0);
            state.fuel = energy_before;
            vm.state = state;
            vm.clear_trace();
            let (executed_instructions, faults) = {
                let Some(genome) = self.genomes.get(genome_id) else {
                    self.vm_slot = Some(vm);
                    return Err(SimError::MissingGenome(genome_id));
                };
                if capture_instructions {
                    // Only subscribed cells (and cells targeted by active
                    // breakpoints) run through single-instruction stepping so
                    // debugger capture can compute per-instruction deltas. The
                    // VM tick still runs to its natural completed boundary.
                    let mut executed = 0u32;
                    let mut faults = 0u32;
                    let instruction_budget = self.config.vm.instructions_per_tick;
                    let mut last_promoter_reason: Option<SimV2PromoterReason> = None;
                    loop {
                        let before = vm.state.clone();
                        let executed_before = executed;
                        let outcome = vm.step_instruction(genome, &inputs, &mut self.action_buf);
                        if let Some(gene) = outcome.gene_activated {
                            last_promoter_reason =
                                Some(promoter_reason_for_activation(genome, gene));
                            self.tick_capture.activations.push(CapturedActivation {
                                cell_id: id.raw(),
                                gene_index: gene,
                            });
                        }
                        if outcome.executed {
                            executed = executed.saturating_add(1);
                            if outcome.fault {
                                faults = faults.saturating_add(1);
                            }
                            let budget_before = instruction_budget.saturating_sub(executed_before);
                            let budget_after = instruction_budget.saturating_sub(executed);
                            let entry = entry_from_step(
                                tick.get(),
                                id,
                                genome_id,
                                &before,
                                &vm.state,
                                &outcome,
                                budget_before,
                                budget_after,
                                last_promoter_reason.unwrap_or(SimV2PromoterReason::NotEvaluated),
                            );
                            self.tick_capture.entries.push(entry);
                        }
                        if outcome.tick_finished {
                            break;
                        }
                    }
                    (executed, faults)
                } else {
                    let report = vm.run_tick(genome, &inputs, &mut self.action_buf);
                    (report.executed_instructions, report.faults)
                }
            };
            let fuel_after = vm.state.fuel.max(0);
            let new_state = std::mem::replace(&mut vm.state, VmState::new(0));
            self.vm_slot = Some(vm);
            self.vm_states.insert(id, new_state);
            if let Some(cell) = self.cells.get_mut(id) {
                cell.energy_raw = fuel_after;
            }
            let spent = i64::from(energy_before).saturating_sub(i64::from(fuel_after));
            if spent > 0 {
                self.heat_raw = self
                    .heat_raw
                    .checked_add(spent)
                    .ok_or(SimError::Overflow("heat"))?;
                self.counters.vm_energy_spent_raw =
                    self.counters.vm_energy_spent_raw.saturating_add(spent);
            }
            self.counters.vm_ticks += 1;
            self.counters.vm_instructions = self
                .counters
                .vm_instructions
                .saturating_add(u64::from(executed_instructions));
            self.counters.vm_faults = self.counters.vm_faults.saturating_add(u64::from(faults));

            for (ordinal, intent) in self.action_buf.as_slice().iter().enumerate() {
                let ordinal = u16::try_from(ordinal).unwrap_or(u16::MAX);
                let envelope = ActionEnvelope::new(tick, id, ordinal, *intent);
                self.counters.action_envelopes = self.counters.action_envelopes.saturating_add(1);
                if is_metabolic_intent(intent) {
                    outgoing_metabolic.push(envelope);
                } else {
                    resolved.push(envelope);
                }
            }
        }

        for envelope in outgoing_metabolic {
            let entry = self
                .pending_metabolic
                .entry(envelope.source_cell)
                .or_default();
            if entry.len() < PENDING_METABOLIC_LIMIT {
                entry.push(envelope);
            } else {
                self.counters.metabolic_rejected += 1;
            }
        }
        order_action_envelopes(&mut resolved);
        for envelope in &resolved {
            self.resolve_non_metabolic_envelope(envelope)?;
        }
        self.resolve_attach_batch()?;
        Ok(())
    }

    fn resolve_non_metabolic_envelope(
        &mut self,
        envelope: &ActionEnvelope,
    ) -> Result<(), SimError> {
        let cell_id = envelope.source_cell;
        match envelope.intent {
            ActionIntent::Replicate => {
                let Some(cell) = self.cells.get(cell_id) else {
                    self.counters.replication_rejections += 1;
                    return Ok(());
                };
                if !cell.is_alive() {
                    self.counters.replication_rejections += 1;
                    return Ok(());
                }
                let genome_id = cell.genome;
                let Some(genome) = self.genomes.get(genome_id) else {
                    return Err(SimError::MissingGenome(genome_id));
                };
                let length = u32::try_from(genome.instruction_count()).unwrap_or(u32::MAX);
                let cell_cfg = &self.config.cell;
                match self
                    .cells
                    .start_replication(cell_id, self.tick, length, cell_cfg)
                {
                    Ok(start) => {
                        self.counters.replication_starts += 1;
                        self.counters.replication_energy_spent_raw = self
                            .counters
                            .replication_energy_spent_raw
                            .saturating_add(start.copy_cost_raw);
                        self.heat_raw = self
                            .heat_raw
                            .checked_add(start.copy_cost_raw)
                            .ok_or(SimError::Overflow("heat"))?;
                    }
                    Err(_) => {
                        self.counters.replication_rejections += 1;
                    }
                }
            }
            ActionIntent::Divide => {
                let Some(cell) = self.cells.get(cell_id) else {
                    self.counters.action_rejected += 1;
                    return Ok(());
                };
                if !cell.is_alive() {
                    self.counters.action_rejected += 1;
                    return Ok(());
                }
                if cell.is_ready_to_divide() {
                    self.divide_requests.insert(cell_id);
                } else {
                    // A DIVIDE intent emitted on the base tick whose copying
                    // completes is validated by advancing the deterministic
                    // CellStore replication state machine to this tick; if it
                    // becomes ReadyToDivide the request is accepted.
                    let completes_now = match cell.lifecycle {
                        vitagene_cell::LifecycleState::Replicating {
                            started_tick,
                            duration_ticks,
                            ..
                        } => {
                            started_tick.get().saturating_add(u64::from(duration_ticks))
                                <= self.tick.get()
                        }
                        _ => false,
                    };
                    if completes_now {
                        let cell_cfg = &self.config.cell;
                        match self.cells.advance_replication(cell_id, self.tick, cell_cfg) {
                            Ok(ReplicationAdvance::Ready { .. }) => {
                                self.divide_requests.insert(cell_id);
                            }
                            Ok(_) | Err(_) => {
                                self.counters.action_rejected += 1;
                            }
                        }
                    } else {
                        self.counters.action_rejected += 1;
                    }
                }
            }
            ActionIntent::Express { .. } | ActionIntent::Silence { .. } => {
                // Already applied inside the VM tick (epigenome update);
                // scheduler accepts as no-op.
            }
            ActionIntent::Receive { .. } => {
                // Already read inside the VM tick from the local Signal field.
                self.counters.receives = self.counters.receives.saturating_add(1);
            }
            ActionIntent::Move { heading, distance } => {
                self.handle_move(cell_id, heading, distance)?;
            }
            ActionIntent::Rotate { delta } => {
                self.handle_rotate(cell_id, delta)?;
            }
            ActionIntent::Thrust { force } => {
                self.handle_thrust(cell_id, force)?;
            }
            ActionIntent::Attach { target } => {
                self.handle_attach(cell_id, target)?;
            }
            ActionIntent::Detach { target } => {
                self.handle_detach(cell_id, target)?;
            }
            ActionIntent::Transfer {
                substance,
                amount,
                target,
            } => {
                self.handle_transfer(cell_id, substance, amount, target)?;
            }
            ActionIntent::Emit { channel, strength } => {
                self.handle_emit(cell_id, channel, strength)?;
            }
            ActionIntent::Repair { amount } => {
                self.handle_repair(cell_id, amount)?;
            }
            ActionIntent::Exchange { partner } => {
                self.handle_exchange(cell_id, partner)?;
            }
            ActionIntent::Integrate { locus } => {
                self.handle_integrate(cell_id, locus)?;
            }
            ActionIntent::Absorb { .. }
            | ActionIntent::Synthesize { .. }
            | ActionIntent::Convert { .. } => {
                // Metabolic intents never enter the non-metabolic resolver.
                self.reject_mechanical_action();
            }
            ActionIntent::Reinforce { .. }
            | ActionIntent::Digest { .. }
            | ActionIntent::Puncture { .. } => {
                // Not implemented in this vertical slice; rejected atomically.
                self.counters.action_rejected += 1;
                self.counters.unsupported_actions += 1;
            }
        }
        Ok(())
    }

    // -----------------------------------------------------------------
    // Mechanics (MOVE/ROTATE/THRUST, bonds, transport, signaling, HGT)
    // -----------------------------------------------------------------

    fn reject_mechanical_action(&mut self) {
        self.counters.action_rejected = self.counters.action_rejected.saturating_add(1);
    }

    fn heading_of(&self, cell_id: CellId) -> i32 {
        self.headings.get(&cell_id).copied().unwrap_or(0)
    }

    fn heading_direction_index(heading_raw: i32) -> u8 {
        ((heading_raw >> 12) & 15) as u8
    }

    /// Checks liveness and deducts `cost_raw` energy, crediting it to heat.
    fn spend_action_energy(&mut self, cell_id: CellId, cost_raw: i64) -> Result<bool, SimError> {
        if cost_raw < 0 {
            return Ok(false);
        }
        let Some(cell) = self.cells.get_mut(cell_id) else {
            return Ok(false);
        };
        if !cell.is_alive() || i64::from(cell.energy_raw) < cost_raw {
            return Ok(false);
        }
        cell.energy_raw -= cost_raw as i32;
        self.heat_raw = self
            .heat_raw
            .checked_add(cost_raw)
            .ok_or(SimError::Overflow("heat"))?;
        Ok(true)
    }

    fn cell_is_live(&self, cell_id: CellId) -> bool {
        self.cells.get(cell_id).is_some_and(Cell::is_alive)
    }

    /// Deterministic neighbor list within `partner_search_radius`, sorted by
    /// `(distance_sq, CellId)`. With `only_bonded`, only bonded partners are
    /// included.
    fn selector_candidates(&self, cell_id: CellId, only_bonded: bool) -> Vec<CellId> {
        let Some(cell) = self.cells.get(cell_id) else {
            return Vec::new();
        };
        let radius = self.config.mechanics.partner_search_radius;
        let radius_sq = i128::from(radius.raw()) * i128::from(radius.raw());
        let mut candidates: Vec<(i128, CellId)> = Vec::new();
        for other_id in self.world.query_radius(cell.position, radius) {
            if other_id == cell_id {
                continue;
            }
            let Some(other) = self.cells.get(other_id) else {
                continue;
            };
            if !other.is_alive() {
                continue;
            }
            if only_bonded && !self.bonds.has_bond(cell_id, other_id) {
                continue;
            }
            let delta = self.world.min_image_delta(cell.position, other.position);
            let dx = i128::from(delta.x.raw());
            let dy = i128::from(delta.y.raw());
            let dist_sq = dx * dx + dy * dy;
            if dist_sq <= radius_sq {
                candidates.push((dist_sq, other_id));
            }
        }
        candidates.sort_unstable();
        candidates.into_iter().map(|(_, id)| id).collect()
    }

    /// Resolves a Q16.16 selector as a non-negative rank into the neighbor
    /// list. Negative selectors and out-of-range ranks fail.
    fn resolve_partner_selector(
        &self,
        cell_id: CellId,
        selector: i32,
        only_bonded: bool,
    ) -> Option<CellId> {
        if selector < 0 {
            return None;
        }
        let rank = (selector as u32 >> 16) as usize;
        self.selector_candidates(cell_id, only_bonded)
            .get(rank)
            .copied()
    }

    fn sync_body_position(&mut self, cell_id: CellId, pos: Vec2) {
        if let Ok(index) = self.bodies.binary_search_by_key(&cell_id, |body| body.id) {
            self.bodies[index].pos = pos;
        }
    }

    fn sync_body_velocity(&mut self, cell_id: CellId, vel: Vec2) {
        if let Ok(index) = self.bodies.binary_search_by_key(&cell_id, |body| body.id) {
            self.bodies[index].vel = vel;
        }
    }

    fn handle_move(
        &mut self,
        cell_id: CellId,
        heading: i32,
        distance: i32,
    ) -> Result<(), SimError> {
        if distance <= 0 || !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let max_distance = self.config.mechanics.move_max_distance.raw().max(0);
        let distance_raw = distance.min(max_distance);
        if distance_raw <= 0 {
            self.reject_mechanical_action();
            return Ok(());
        }
        let mech = self.config.mechanics;
        let cost_raw = proportional_energy_cost_raw(
            mech.move_base_cost_raw,
            mech.move_per_unit_cost_raw,
            distance_raw,
        );
        let Some(cell) = self.cells.get(cell_id) else {
            self.reject_mechanical_action();
            return Ok(());
        };
        let from = cell.position;
        let old_velocity = cell.velocity;
        let distance_fx = Fx::from_raw(distance_raw);
        let direction = division_direction(Self::heading_direction_index(heading));
        let offset = Vec2::new(
            direction.x.saturating_mul(distance_fx),
            direction.y.saturating_mul(distance_fx),
        );
        let target = self.world.normalize_position(from.saturating_add(offset));
        if !self.spend_action_energy(cell_id, cost_raw)? {
            self.reject_mechanical_action();
            return Ok(());
        }
        self.world
            .move_cell(cell_id, target)
            .map_err(|error| SimError::World(WorldError::Spatial(error)))?;
        if let Some(cell) = self.cells.get_mut(cell_id) {
            cell.position = target;
            cell.velocity = old_velocity;
        }
        self.sync_body_position(cell_id, target);
        self.counters.moves = self.counters.moves.saturating_add(1);
        self.counters.move_energy_spent_raw =
            self.counters.move_energy_spent_raw.saturating_add(cost_raw);
        Ok(())
    }

    fn handle_rotate(&mut self, cell_id: CellId, delta: i32) -> Result<(), SimError> {
        if delta == 0 || !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let cost_raw = i64::from(self.config.mechanics.rotate_cost_raw);
        if !self.spend_action_energy(cell_id, cost_raw)? {
            self.reject_mechanical_action();
            return Ok(());
        }
        let current = i64::from(self.heading_of(cell_id));
        let full = i64::from(HEADING_FULL_TURN_RAW.max(1));
        let updated = (current + i64::from(delta)).rem_euclid(full) as i32;
        self.headings.insert(cell_id, updated);
        self.counters.rotates = self.counters.rotates.saturating_add(1);
        self.counters.rotate_energy_spent_raw = self
            .counters
            .rotate_energy_spent_raw
            .saturating_add(cost_raw);
        Ok(())
    }

    fn handle_thrust(&mut self, cell_id: CellId, force: i32) -> Result<(), SimError> {
        if force == 0 || !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let mech = self.config.mechanics;
        let max_force = mech.thrust_max_force.raw().max(0);
        let clamped = force.clamp(-max_force, max_force);
        if clamped == 0 {
            self.reject_mechanical_action();
            return Ok(());
        }
        let magnitude = clamped.abs();
        let cost_raw = proportional_energy_cost_raw(
            mech.thrust_base_cost_raw,
            mech.thrust_per_force_cost_raw,
            magnitude,
        );
        let Some(velocity_before) = self.cells.get(cell_id).map(|c| c.velocity) else {
            self.reject_mechanical_action();
            return Ok(());
        };
        if !self.spend_action_energy(cell_id, cost_raw)? {
            self.reject_mechanical_action();
            return Ok(());
        }
        let direction = division_direction(Self::heading_direction_index(self.heading_of(cell_id)));
        let force_fx = Fx::from_raw(clamped);
        let delta = Vec2::new(
            direction.x.saturating_mul(force_fx),
            direction.y.saturating_mul(force_fx),
        );
        let mut velocity = velocity_before.saturating_add(delta);
        let max_speed = self.config.physics.max_speed;
        if velocity.length() > max_speed && max_speed > Fx::ZERO {
            velocity = velocity.normalized_or_zero().scale(max_speed);
        }
        if let Some(cell) = self.cells.get_mut(cell_id) {
            cell.velocity = velocity;
        }
        self.sync_body_velocity(cell_id, velocity);
        self.counters.thrusts = self.counters.thrusts.saturating_add(1);
        self.counters.thrust_energy_spent_raw = self
            .counters
            .thrust_energy_spent_raw
            .saturating_add(cost_raw);
        Ok(())
    }

    fn handle_attach(&mut self, cell_id: CellId, target: i32) -> Result<(), SimError> {
        if !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let Some(partner) = self.resolve_partner_selector(cell_id, target, false) else {
            self.reject_mechanical_action();
            return Ok(());
        };
        let tick = self.tick;
        self.pending_attach
            .insert(cell_id, AttachRequest::new(cell_id, partner, tick));
        self.counters.attach_requests = self.counters.attach_requests.saturating_add(1);
        Ok(())
    }

    fn clear_bond_slots_for(&mut self, cell_a: CellId, cell_b: CellId, bond_id: BondId) {
        for cell_id in [cell_a, cell_b] {
            if let Some(cell) = self.cells.get_mut(cell_id) {
                for slot in cell.bond_slots.iter_mut() {
                    if *slot == Some(bond_id) {
                        *slot = None;
                    }
                }
            }
        }
    }

    fn handle_detach(&mut self, cell_id: CellId, target: i32) -> Result<(), SimError> {
        if !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let Some(partner) = self.resolve_partner_selector(cell_id, target, true) else {
            self.reject_mechanical_action();
            return Ok(());
        };
        let Some(event) = detach_pair(&mut self.bonds, cell_id, partner, self.tick) else {
            self.reject_mechanical_action();
            return Ok(());
        };
        self.clear_bond_slots_for(event.cell_a, event.cell_b, event.bond_id);
        self.components.remove_bond(event.cell_a, event.cell_b);
        let _ = self.components.resolve_removals(self.tick);
        self.counters.detaches = self.counters.detaches.saturating_add(1);
        Ok(())
    }

    fn handle_transfer(
        &mut self,
        cell_id: CellId,
        substance: u8,
        amount: i32,
        target: i32,
    ) -> Result<(), SimError> {
        if amount <= 0 || !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let Some(resource) = ResourceKind::from_channel(substance) else {
            self.reject_mechanical_action();
            return Ok(());
        };
        let Some(partner) = self.resolve_partner_selector(cell_id, target, true) else {
            self.reject_mechanical_action();
            return Ok(());
        };
        if !self.cell_is_live(partner) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let amount_raw = i64::from(amount);
        let capacity = self
            .config
            .metabolism
            .capacity_raw(resource)
            .min(i64::from(i32::MAX));
        let source_pool = self
            .cells
            .get(cell_id)
            .map(|cell| cell_pool_raw(cell, resource))
            .unwrap_or(0);
        let target_pool = self
            .cells
            .get(partner)
            .map(|cell| cell_pool_raw(cell, resource))
            .unwrap_or(0);
        if i64::from(source_pool) < amount_raw || i64::from(target_pool) + amount_raw > capacity {
            self.reject_mechanical_action();
            return Ok(());
        }
        let cost_raw = i64::from(self.config.mechanics.transfer_cost_raw);
        if !self.spend_action_energy(cell_id, cost_raw)? {
            self.reject_mechanical_action();
            return Ok(());
        }
        if let Some(source) = self.cells.get_mut(cell_id) {
            set_cell_pool_raw(source, resource, source_pool - amount);
        }
        if let Some(destination) = self.cells.get_mut(partner) {
            set_cell_pool_raw(destination, resource, target_pool + amount);
        }
        self.counters.transfers = self.counters.transfers.saturating_add(1);
        self.counters.transfer_energy_spent_raw = self
            .counters
            .transfer_energy_spent_raw
            .saturating_add(cost_raw);
        Ok(())
    }

    fn handle_emit(&mut self, cell_id: CellId, channel: u8, strength: i32) -> Result<(), SimError> {
        if strength <= 0 || channel >= 16 || !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let mech = self.config.mechanics;
        let max_strength = mech.emit_max_strength.raw().max(0);
        let clamped = strength.min(max_strength);
        if clamped <= 0 {
            self.reject_mechanical_action();
            return Ok(());
        }
        let cost_raw = proportional_energy_cost_raw(
            mech.emit_base_cost_raw,
            mech.emit_per_strength_cost_raw,
            clamped,
        );
        let Some(pos) = self.cells.get(cell_id).map(|cell| cell.position) else {
            self.reject_mechanical_action();
            return Ok(());
        };
        if !self.spend_action_energy(cell_id, cost_raw)? {
            self.reject_mechanical_action();
            return Ok(());
        }
        let (fx, fy, _) = field_cell_coords(&self.world, pos);
        let current = i64::from(self.world.get_field(FieldChannel::Signal, fx, fy).raw());
        let updated = current
            .saturating_add(i64::from(clamped))
            .clamp(0, i64::from(i32::MAX)) as i32;
        self.world
            .set_field(FieldChannel::Signal, fx, fy, Fx::from_raw(updated));
        self.counters.emits = self.counters.emits.saturating_add(1);
        self.counters.emit_energy_spent_raw =
            self.counters.emit_energy_spent_raw.saturating_add(cost_raw);
        Ok(())
    }

    fn handle_repair(&mut self, cell_id: CellId, amount: i32) -> Result<(), SimError> {
        if amount <= 0 || !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let Some(cell) = self.cells.get(cell_id) else {
            self.reject_mechanical_action();
            return Ok(());
        };
        let actual = amount.min(cell.damage_raw.max(0));
        if actual <= 0 {
            self.reject_mechanical_action();
            return Ok(());
        }
        let cost_raw = self.config.cell.repair_cost_raw(actual);
        if cost_raw <= 0 || cost_raw > i64::from(i32::MAX) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let outcome = match self
            .cells
            .get_mut(cell_id)
            .map(|cell| cell.repair(actual, cost_raw as i32))
        {
            Some(Ok(outcome)) => outcome,
            _ => {
                self.reject_mechanical_action();
                return Ok(());
            }
        };
        self.heat_raw = self
            .heat_raw
            .checked_add(i64::from(outcome.energy_paid_raw))
            .ok_or(SimError::Overflow("heat"))?;
        self.counters.repairs = self.counters.repairs.saturating_add(1);
        self.counters.repair_energy_spent_raw = self
            .counters
            .repair_energy_spent_raw
            .saturating_add(i64::from(outcome.energy_paid_raw));
        Ok(())
    }

    fn handle_exchange(&mut self, cell_id: CellId, partner_selector: i32) -> Result<(), SimError> {
        if !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        }
        let Some(partner) = self.resolve_partner_selector(cell_id, partner_selector, false) else {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        };
        let (Some(source), Some(target)) = (self.cells.get(cell_id), self.cells.get(partner))
        else {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        };
        if !target.is_alive() || partner == cell_id {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        }
        let delta = self.world.min_image_delta(source.position, target.position);
        let dx = i128::from(delta.x.raw());
        let dy = i128::from(delta.y.raw());
        let dist_sq = dx * dx + dy * dy;
        let factor = self.config.mechanics.hgt_contact_factor;
        let radius_sum = source.radius.saturating_add(target.radius);
        let max_distance = factor.saturating_mul(radius_sum);
        let max_raw = i128::from(max_distance.raw().max(0));
        if max_raw <= 0 || dist_sq > max_raw * max_raw {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        }
        let donor_genome = target.genome;
        if !self.genomes.contains(donor_genome) {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        }
        let cost_raw = i64::from(self.config.mechanics.hgt_exchange_cost_raw);
        if !self.spend_action_energy(cell_id, cost_raw)? {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        }
        self.pending_hgt.insert(
            cell_id,
            PendingHgt {
                donor_genome,
                donor_cell: partner,
                tick: self.tick,
            },
        );
        self.counters.hgt_exchanges = self.counters.hgt_exchanges.saturating_add(1);
        self.counters.hgt_energy_spent_raw =
            self.counters.hgt_energy_spent_raw.saturating_add(cost_raw);
        Ok(())
    }

    fn handle_integrate(&mut self, cell_id: CellId, locus: u16) -> Result<(), SimError> {
        if !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        }
        let Some(pending) = self.pending_hgt.get(&cell_id).copied() else {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        };
        let Some(recipient_id) = self.cells.get(cell_id).map(|cell| cell.genome) else {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        };
        let (Some(recipient), Some(donor)) = (
            self.genomes.get(recipient_id).cloned(),
            self.genomes.get(pending.donor_genome).cloned(),
        ) else {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        };
        let Some(recombined) = splice_hgt_genome(&recipient, &donor, locus) else {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        };
        if recombined == donor {
            // Avoid a self-referential donor edge in the lineage DAG.
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        }
        let cost_raw = i64::from(self.config.mechanics.hgt_integrate_cost_raw);
        if !self.spend_action_energy(cell_id, cost_raw)? {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        }
        let new_genome_id = self.genomes.intern_genome(&recombined)?;
        let digest = self.genomes.get_digest(new_genome_id);
        self.lineage.add_hgt_transfer(
            new_genome_id,
            recipient_id,
            &[pending.donor_genome],
            self.tick,
            cell_id,
            FOUNDER_LINEAGE_ID,
            digest,
        )?;
        if let Some(cell) = self.cells.get_mut(cell_id) {
            cell.genome = new_genome_id;
        }
        if !self.cells.iter().any(|cell| cell.genome == recipient_id) {
            let _ = self.lineage.mark_extinct(recipient_id);
        }
        self.pending_hgt.remove(&cell_id);
        self.counters.hgt_integrations = self.counters.hgt_integrations.saturating_add(1);
        self.counters.hgt_energy_spent_raw =
            self.counters.hgt_energy_spent_raw.saturating_add(cost_raw);
        Ok(())
    }

    fn resolve_attach_batch(&mut self) -> Result<(), SimError> {
        if self.pending_attach.is_empty() {
            return Ok(());
        }
        let tick = self.tick;
        let morpho = self.config.morphogenesis_config();
        let window = morpho.attach_intent_window_ticks;
        self.pending_attach.retain(|_, request| {
            request.tick <= tick && tick.get().saturating_sub(request.tick.get()) <= window
        });
        if self.pending_attach.is_empty() {
            return Ok(());
        }
        let requests: Vec<AttachRequest> = self.pending_attach.values().copied().collect();
        let mut balances: BTreeMap<CellId, CellBalance> = BTreeMap::new();
        for cell in self.cells.iter() {
            if cell.is_alive() {
                balances.insert(
                    cell.id,
                    CellBalance::new(
                        Fx::from_raw(cell.energy_raw.max(0)),
                        Fx::from_raw(cell.free_biomass_raw().max(0)),
                    ),
                );
            }
        }
        let report = resolve_attach_requests(
            &self.world,
            &self.bodies,
            &mut self.bonds,
            &mut balances,
            &requests,
            &morpho,
            tick,
        )?;
        let mut total_energy_spent = 0i64;
        let mut matter_deposits: Vec<(u32, u32, i64)> = Vec::new();
        for (&id, balance) in &balances {
            let Some(position) = self.cells.get(id).map(|cell| cell.position) else {
                continue;
            };
            let old_energy = self
                .cells
                .get(id)
                .map(|cell| i64::from(cell.energy_raw.max(0)))
                .unwrap_or(0);
            let new_energy = i64::from(balance.energy.raw().max(0));
            if new_energy < old_energy {
                let delta = old_energy - new_energy;
                if let Some(cell) = self.cells.get_mut(id) {
                    cell.energy_raw = new_energy as i32;
                }
                total_energy_spent = total_energy_spent.saturating_add(delta);
            }
            let old_matter = self
                .cells
                .get(id)
                .map(|cell| i64::from(cell.b_raw.max(0)))
                .unwrap_or(0);
            let new_matter = i64::from(balance.matter.raw().max(0));
            if new_matter < old_matter {
                let delta = old_matter - new_matter;
                if let Some(cell) = self.cells.get_mut(id) {
                    cell.b_raw = new_matter as i32;
                }
                let (fx, fy, _) = field_cell_coords(&self.world, position);
                matter_deposits.push((fx, fy, delta));
            }
        }
        if total_energy_spent > 0 {
            self.heat_raw = self
                .heat_raw
                .checked_add(total_energy_spent)
                .ok_or(SimError::Overflow("heat"))?;
            self.counters.attach_energy_spent_raw = self
                .counters
                .attach_energy_spent_raw
                .saturating_add(total_energy_spent);
        }
        let width = self.world.width_cells() as usize;
        for (fx, fy, delta) in matter_deposits {
            let grid_index = fy as usize * width + fx as usize;
            if let Some(slot) = self.organic_detritus.get_mut(grid_index) {
                *slot = slot
                    .checked_add(delta)
                    .ok_or(SimError::Overflow("organic detritus"))?;
            }
        }
        for bond in &report.formed {
            let bond_id = bond.bond_id;
            if let Some(cell_a) = self.cells.get_mut(bond.cell_a) {
                let _ = cell_a.attach_bond(bond.slot_a as usize, bond_id);
            }
            if let Some(cell_b) = self.cells.get_mut(bond.cell_b) {
                let _ = cell_b.attach_bond(bond.slot_b as usize, bond_id);
            }
            let _ = self.components.add_bond(bond.cell_a, bond.cell_b, tick);
            self.pending_attach.remove(&bond.cell_a);
            self.pending_attach.remove(&bond.cell_b);
            self.counters.attaches = self.counters.attaches.saturating_add(1);
        }
        for rejection in &report.rejected {
            self.pending_attach.remove(&rejection.cell_a);
            self.pending_attach.remove(&rejection.cell_b);
            self.counters.attach_rejections = self.counters.attach_rejections.saturating_add(1);
            self.reject_mechanical_action();
        }
        Ok(())
    }

    fn bond_upkeep_phase(&mut self) -> Result<(), SimError> {
        let morpho = self.config.morphogenesis_config();
        if self.bonds.is_empty() || !bond_upkeep_due(self.tick, &morpho) {
            return Ok(());
        }
        let mut balances: BTreeMap<CellId, CellBalance> = BTreeMap::new();
        for cell in self.cells.iter() {
            if cell.is_alive() {
                balances.insert(
                    cell.id,
                    CellBalance::new(Fx::from_raw(cell.energy_raw.max(0)), Fx::ZERO),
                );
            }
        }
        let report = charge_bond_upkeep(&mut self.bonds, &mut balances, &morpho, self.tick)?;
        if !report.applied {
            return Ok(());
        }
        let mut total_spent = 0i64;
        for (&id, balance) in &balances {
            let Some(cell) = self.cells.get_mut(id) else {
                continue;
            };
            let old_energy = i64::from(cell.energy_raw.max(0));
            let new_energy = i64::from(balance.energy.raw().max(0));
            if new_energy < old_energy {
                let delta = old_energy - new_energy;
                cell.energy_raw = new_energy as i32;
                total_spent = total_spent.saturating_add(delta);
            }
        }
        if total_spent > 0 {
            self.heat_raw = self
                .heat_raw
                .checked_add(total_spent)
                .ok_or(SimError::Overflow("heat"))?;
        }
        self.counters.bond_upkeep_energy_spent_raw = self
            .counters
            .bond_upkeep_energy_spent_raw
            .saturating_add(total_spent);
        self.counters.bond_upkeep_charged = self
            .counters
            .bond_upkeep_charged
            .saturating_add(u64::from(report.charged_bonds));
        for event in &report.ruptured_bonds {
            self.clear_bond_slots_for(event.cell_a, event.cell_b, event.bond_id);
            self.components.remove_bond(event.cell_a, event.cell_b);
            self.counters.bond_upkeep_ruptures =
                self.counters.bond_upkeep_ruptures.saturating_add(1);
        }
        if !report.ruptured_bonds.is_empty() {
            let _ = self.components.resolve_removals(self.tick);
        }
        Ok(())
    }

    fn metabolism_phase(&mut self) -> Result<(), SimError> {
        let metabolic_due = self
            .config
            .cadence
            .is_due(self.tick, self.config.cadence.metabolism_hz);
        if metabolic_due {
            self.counters.metabolism_steps += 1;
            self.accumulate_light_for_cells();
            self.apply_pending_metabolic()?;
        }
        let cell_cfg = self.config.cell.clone();
        self.maintenance_and_sweep(&cell_cfg)?;
        Ok(())
    }

    fn accumulate_light_for_cells(&mut self) {
        let ids: Vec<CellId> = self.cells.ids().collect();
        for id in ids {
            let Some(pos) = self.cells.get(id).map(|c| c.position) else {
                continue;
            };
            let light_raw = sample_local_light_raw(&self.world, pos);
            let env = TestEnvironment::new().with_light_raw(light_raw);
            if let Some(cell) = self.cells.get_mut(id)
                && cell.is_alive()
            {
                let _ = accumulate_light(cell, &env);
            }
        }
    }

    fn apply_pending_metabolic(&mut self) -> Result<(), SimError> {
        let pending = std::mem::take(&mut self.pending_metabolic);
        if pending.is_empty() {
            return Ok(());
        }
        // Cell order: highest pending intent priority descending, then CellId
        // ascending. Within one cell, intents execute as Absorb (channel asc)
        // followed by reactions in the catalog's canonical execution order
        // (0, 2, 1, 3, 4, 5, 6, 8), at most one quantum per reaction kind and
        // one absorption per resource channel. The first (earliest tick /
        // lowest ordinal) pending intent for each key wins.
        let mut cell_order: Vec<(CellId, u8)> = pending
            .iter()
            .map(|(cell_id, list)| {
                let priority = list.iter().map(ActionEnvelope::priority).max().unwrap_or(0);
                (*cell_id, priority)
            })
            .collect();
        cell_order.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        for (cell_id, _priority) in cell_order {
            let Some(cell) = self.cells.get(cell_id) else {
                continue;
            };
            if !cell.is_alive() {
                continue;
            }
            let Some(list) = pending.get(&cell_id) else {
                continue;
            };
            let mut first_by_key: BTreeMap<MetabolicKey, &ActionEnvelope> = BTreeMap::new();
            for envelope in list {
                match metabolic_key(&self.catalog, &envelope.intent) {
                    Ok(key) => match first_by_key.entry(key) {
                        std::collections::btree_map::Entry::Occupied(_) => {
                            self.counters.metabolic_deduplicated += 1;
                        }
                        std::collections::btree_map::Entry::Vacant(slot) => {
                            slot.insert(envelope);
                        }
                    },
                    Err(_) => {
                        self.counters.metabolic_rejected += 1;
                    }
                }
            }
            let execution_positions: Vec<u8> = self.catalog.execution_order().to_vec();
            let mut ordered: Vec<(MetabolicKey, &ActionEnvelope)> =
                first_by_key.into_iter().collect();
            ordered.sort_by_key(|(key, _)| match key {
                MetabolicKey::Absorb(channel) => (0u8, *channel),
                MetabolicKey::Reaction(reaction_id) => {
                    let rank = execution_positions
                        .iter()
                        .position(|id| id == reaction_id)
                        .map_or(u8::MAX, |index| index as u8);
                    (1u8, rank)
                }
            });
            for (key, envelope) in ordered {
                // Re-check liveness: nothing in v1 metabolism kills the cell,
                // but keep the invariant explicit.
                let Some(pos) = self.cells.get(cell_id).map(|c| c.position) else {
                    break;
                };
                let (fx, fy, _index) = field_cell_coords(&self.world, pos);
                let light_raw = sample_local_light_raw(&self.world, pos);
                let result = {
                    let cell = self
                        .cells
                        .get_mut(cell_id)
                        .ok_or(SimError::MissingCell(cell_id))?;
                    let mut env = WorldEnv::new(
                        &mut self.world,
                        &mut self.organic_fuel,
                        &mut self.organic_detritus,
                        fx,
                        fy,
                        light_raw,
                    );
                    apply_intent(
                        cell,
                        &envelope.intent,
                        &mut env,
                        &self.catalog,
                        &self.config.metabolism,
                    )
                };
                let _ = key;
                match result {
                    Ok(effects) => {
                        self.counters.metabolic_applied += 1;
                        for effect in effects {
                            if let MetabolicEffect::Reaction(reaction) = effect {
                                self.heat_raw = self
                                    .heat_raw
                                    .checked_add(reaction.heat_raw)
                                    .ok_or(SimError::Overflow("heat"))?;
                                self.external_energy_input_raw = self
                                    .external_energy_input_raw
                                    .checked_add(reaction.external_energy_raw)
                                    .ok_or(SimError::Overflow("external energy"))?;
                                // Reactions transmute matter between resource
                                // kinds. Track the exact weighted matter delta
                                // from every input/output leg.
                                let mut weight_delta = 0i128;
                                for (resource, amount) in reaction
                                    .cell_inputs
                                    .iter()
                                    .chain(reaction.local_inputs.iter())
                                {
                                    weight_delta -= i128::from(*amount)
                                        * i128::from(resource.potential_u_per_q());
                                }
                                for (resource, amount) in reaction
                                    .cell_outputs
                                    .iter()
                                    .chain(reaction.local_outputs.iter())
                                {
                                    weight_delta += i128::from(*amount)
                                        * i128::from(resource.potential_u_per_q());
                                }
                                self.weighted_matter_sum += weight_delta;
                            }
                        }
                    }
                    Err(_) => {
                        self.counters.metabolic_rejected += 1;
                    }
                }
            }
        }
        Ok(())
    }

    fn maintenance_and_sweep(&mut self, cell_cfg: &CellConfig) -> Result<(), SimError> {
        let ids: Vec<CellId> = self.cells.ids().collect();
        for id in ids {
            let Some((pos, genome, matter_snapshot, energy_snapshot)) =
                self.cells.get(id).map(|c| {
                    let (matter, energy) = cell_matter_snapshot(c);
                    (c.position, c.genome, matter, energy)
                })
            else {
                continue;
            };
            if let Some(cell) = self.cells.get_mut(id) {
                cell.advance_age(1);
            }
            match self.cells.charge_maintenance(id, cell_cfg) {
                Ok(MaintenanceOutcome::Paid { cost_raw }) => {
                    let cost = i64::from(cost_raw);
                    self.heat_raw = self
                        .heat_raw
                        .checked_add(cost)
                        .ok_or(SimError::Overflow("heat"))?;
                    self.counters.maintenance_paid_raw =
                        self.counters.maintenance_paid_raw.saturating_add(cost);
                }
                Ok(MaintenanceOutcome::Died(outcome)) => {
                    self.finish_death(
                        id,
                        pos,
                        genome,
                        &outcome,
                        &matter_snapshot,
                        energy_snapshot,
                    )?;
                }
                Err(_) => {}
            }
        }
        self.sweep_unviable(cell_cfg)?;
        Ok(())
    }

    fn sweep_unviable(&mut self, cell_cfg: &CellConfig) -> Result<(), SimError> {
        let ids: Vec<CellId> = self.cells.ids().collect();
        for id in ids {
            let Some(cell) = self.cells.get(id) else {
                continue;
            };
            if !cell.is_alive() {
                continue;
            }
            let cause = if cell.energy_raw <= 0 {
                Some(DeathCause::MaintenanceUnpaid)
            } else if cell.membrane_integrity_raw <= 0 {
                Some(DeathCause::MembraneRuptured)
            } else if cell.damage_raw >= cell_cfg.max_damage_raw.max(1) {
                Some(DeathCause::DamageLimitExceeded)
            } else {
                None
            };
            if let Some(cause) = cause {
                let _ = self.kill_cell(id, cause)?;
            }
        }
        Ok(())
    }

    /// Kills a live cell, returns resources to local pools, and records death.
    pub fn kill_cell(
        &mut self,
        id: CellId,
        cause: DeathCause,
    ) -> Result<Option<DeathOutcome>, SimError> {
        let Some(cell) = self.cells.get(id) else {
            return Ok(None);
        };
        if !cell.is_alive() {
            return Ok(None);
        }
        let pos = cell.position;
        let genome = cell.genome;
        let (matter_snapshot, energy_snapshot) = cell_matter_snapshot(cell);
        let mut outcome = self.cells.kill_cell(id, cause)?;
        let local_heat = outcome.heat_raw;
        let exact_heat =
            self.finish_death(id, pos, genome, &outcome, &matter_snapshot, energy_snapshot)?;
        // Keep the returned diagnosis aligned with the exact ledger heat.
        // The cell crate's local conversion potential is rounded per cell;
        // the scheduler ledger rounds the global weighted matter stock, so
        // fractional-F deaths may differ by one raw unit.
        outcome.heat_raw = exact_heat;
        outcome.energy_out_raw = outcome
            .energy_out_raw
            .saturating_sub(local_heat)
            .saturating_add(exact_heat);
        Ok(Some(outcome))
    }

    fn finish_death(
        &mut self,
        id: CellId,
        pos: Vec2,
        genome: GenomeId,
        outcome: &DeathOutcome,
        matter_snapshot: &[i64; MATTER_RESOURCE_COUNT],
        energy_snapshot: i64,
    ) -> Result<i64, SimError> {
        let mut added_matter = [0i64; MATTER_RESOURCE_COUNT];
        added_matter[ResourceKind::Nutrients.index()] = outcome.to_field_nutrients_q;
        added_matter[ResourceKind::Detritus.index()] = outcome.to_detritus_q;
        added_matter[ResourceKind::Toxin.index()] = outcome.to_field_toxin_q;
        let weighted_before = self.weighted_matter_sum;
        let weighted_after = weighted_before - weighted_matter_of(matter_snapshot)
            + weighted_matter_of(&added_matter);
        let potential_before = potential_from_weighted_matter(weighted_before);
        let potential_after = potential_from_weighted_matter(weighted_after);
        let heat = energy_snapshot
            .checked_add(potential_before)
            .and_then(|value| value.checked_sub(potential_after))
            .ok_or(SimError::Overflow("heat"))?;
        debug_assert!(
            heat >= 0,
            "death heat must be non-negative: energy={energy_snapshot} \
             potential_before={potential_before} potential_after={potential_after}"
        );
        self.weighted_matter_sum = weighted_after;
        let (fx, fy, index) = field_cell_coords(&self.world, pos);
        self.add_field_raw(
            FieldChannel::Nutrients,
            fx,
            fy,
            outcome.to_field_nutrients_q,
        )?;
        self.add_field_raw(FieldChannel::Toxins, fx, fy, outcome.to_field_toxin_q)?;
        {
            let slot = self
                .organic_detritus
                .get_mut(index)
                .ok_or(SimError::Invariant("detritus grid index"))?;
            *slot = slot
                .checked_add(outcome.to_detritus_q)
                .ok_or(SimError::Overflow("organic detritus"))?;
        }
        self.heat_raw = self
            .heat_raw
            .checked_add(heat)
            .ok_or(SimError::Overflow("heat"))?;
        self.world.remove_cell(id);
        if let Some(position) = self.bodies.iter().position(|b| b.id == id) {
            self.bodies.remove(position);
        }
        let bond_ids: Vec<BondId> = self
            .bonds
            .iter()
            .filter(|(_, bond)| bond.contains(id))
            .map(|(bond_id, _)| bond_id)
            .collect();
        for bond_id in bond_ids {
            if let Some(bond) = self.bonds.remove(bond_id) {
                self.clear_bond_slots_for(bond.cell_a, bond.cell_b, bond_id);
                self.components.remove_bond(bond.cell_a, bond.cell_b);
            }
        }
        self.components.remove_cell(id);
        let _ = self.components.resolve_removals(self.tick);
        self.vm_states.remove(&id);
        self.pending_metabolic.remove(&id);
        self.divide_requests.remove(&id);
        self.headings.remove(&id);
        self.pending_attach.remove(&id);
        self.pending_attach
            .retain(|_, request| request.partner != id);
        self.pending_hgt.remove(&id);
        self.tick_capture.dead_cells.insert(id.raw());
        self.tick_capture.deaths.push(CapturedDeath {
            tick: self.tick.get(),
            cell_id: id.raw(),
            genome_id: genome,
        });
        self.counters.deaths += 1;
        self.counters.last_death_tick = Some(self.tick);
        if !self.cells.iter().any(|cell| cell.genome == genome) {
            let _ = self.lineage.mark_extinct(genome);
        }
        Ok(heat)
    }

    fn add_field_raw(
        &mut self,
        channel: FieldChannel,
        x: u32,
        y: u32,
        delta_raw: i64,
    ) -> Result<(), SimError> {
        if delta_raw == 0 {
            return Ok(());
        }
        let current = i64::from(self.world.get_field(channel, x, y).raw());
        let updated = current
            .checked_add(delta_raw)
            .ok_or(SimError::Overflow("field"))?;
        let raw = i32::try_from(updated).map_err(|_| SimError::Overflow("field"))?;
        self.world.set_field(channel, x, y, Fx::from_raw(raw));
        Ok(())
    }

    fn physics_phase(&mut self) -> Result<(), SimError> {
        let physics = self.config.physics;
        for index in 0..self.bodies.len() {
            let id = self.bodies[index].id;
            let Some(cell) = self.cells.get(id) else {
                continue;
            };
            let radius = cell_radius(cell, &physics);
            let mass = cell_mass(cell, &physics);
            let pos = cell.position;
            let vel = cell.velocity;
            let alive = cell.is_alive();
            {
                let body = &mut self.bodies[index];
                body.pos = pos;
                body.vel = vel;
                body.radius = radius;
                body.mass = mass;
                body.alive = alive;
            }
            if let Some(cell_mut) = self.cells.get_mut(id) {
                cell_mut.radius = radius;
            }
        }
        let report = step_physics_with_flow(
            &self.world,
            &mut self.bodies,
            &mut self.bonds,
            &physics,
            self.tick,
        )?;
        self.counters.physics_steps += 1;
        self.counters.physics_heat_raw = self
            .counters
            .physics_heat_raw
            .saturating_add(i64::from(report.total_heat.raw()));
        for index in 0..self.bodies.len() {
            let (id, pos, vel, radius) = {
                let body = &self.bodies[index];
                (body.id, body.pos, body.vel, body.radius)
            };
            if let Some(cell) = self.cells.get_mut(id) {
                cell.position = pos;
                cell.velocity = vel;
                cell.radius = radius;
            }
            self.world
                .move_cell(id, pos)
                .map_err(|error| SimError::World(WorldError::Spatial(error)))?;
        }
        for event in &report.ruptured_bonds {
            self.bonds.remove(event.bond_id);
            self.clear_bond_slots_for(event.cell_a, event.cell_b, event.bond_id);
            self.components.remove_bond(event.cell_a, event.cell_b);
        }
        if !report.ruptured_bonds.is_empty() {
            let _ = self.components.resolve_removals(self.tick);
        }
        Ok(())
    }

    fn evolution_phase(&mut self) -> Result<(), SimError> {
        self.counters.evolution_steps += 1;
        let cell_cfg = self.config.cell.clone();
        let ids: Vec<CellId> = self.cells.ids().collect();
        let mut to_divide: Vec<CellId> = Vec::new();
        for id in ids {
            let Some(cell) = self.cells.get(id) else {
                continue;
            };
            if !cell.is_alive() {
                continue;
            }
            match self.cells.advance_replication(id, self.tick, &cell_cfg) {
                Ok(ReplicationAdvance::Ready { .. }) => {
                    if self.divide_requests.contains(&id) {
                        to_divide.push(id);
                    }
                }
                Ok(_) => {}
                Err(vitagene_cell::CellError::CellNotFound(_))
                | Err(vitagene_cell::CellError::CellDead(_)) => {}
                Err(error) => return Err(SimError::Cell(error)),
            }
        }
        for id in to_divide {
            self.try_divide_cell(id)?;
        }
        self.divide_requests.clear();
        Ok(())
    }

    fn try_divide_cell(&mut self, parent_id: CellId) -> Result<(), SimError> {
        let Some(parent) = self.cells.get(parent_id).cloned() else {
            return Ok(());
        };
        if !parent.is_alive() || !parent.is_ready_to_divide() {
            return Ok(());
        }
        self.counters.division_attempts += 1;
        let physics = self.config.physics;
        let morpho = self.config.morphogenesis_config();
        let reserve_b = parent.reserved_b_raw().max(0);
        let reserve_m = parent.reserved_m_raw().max(0);
        let parent_b_after = (parent.b_raw - reserve_b).max(0);
        let parent_m_after = (parent.m_raw - reserve_m).max(0);
        let parent_radius_after = radius_from_components(
            Fx::from_raw(parent_b_after),
            Fx::from_raw(parent_m_after),
            &physics,
        );
        let daughter_radius =
            radius_from_components(Fx::from_raw(reserve_b), Fx::from_raw(reserve_m), &physics);
        let placement = plan_division_spawn(
            &self.world,
            &self.bodies,
            parent_id,
            parent_radius_after,
            daughter_radius,
            None,
            &morpho,
        )?;
        let position = match placement {
            DivisionPlacement::Ready { position, .. } => position,
            DivisionPlacement::NoSpace => {
                self.counters.division_rejections += 1;
                return Ok(());
            }
        };
        let division_cost = i64::from(self.config.cell.division_cost_raw.max(0));
        let min_daughter = i64::from(self.config.cell.min_daughter_energy_raw.max(0));
        if i64::from(parent.energy_raw) < division_cost + 2 * min_daughter {
            self.counters.division_rejections += 1;
            return Ok(());
        }
        if self.cells.len() as u64 >= u64::from(self.config.max_cells) {
            self.counters.division_rejections += 1;
            return Ok(());
        }
        let offspring = reproduce_genome(
            &mut self.genomes,
            parent.genome,
            &self.config.offspring,
            &mut self.rng_mutation,
        )?;
        let world_ref = &self.world;
        let bodies_ref = &self.bodies;
        let has_space = |candidate: &Cell| -> bool {
            if candidate.position != position {
                return false;
            }
            let candidate_radius = radius_from_components(
                Fx::from_raw(candidate.b_raw.max(0)),
                Fx::from_raw(candidate.m_raw.max(0)),
                &physics,
            );
            if candidate_radius <= Fx::ZERO {
                return false;
            }
            for body in bodies_ref.iter() {
                if !body.alive || body.id == parent_id {
                    continue;
                }
                let delta = world_ref.min_image_delta(candidate.position, body.pos);
                let dx = i128::from(delta.x.raw());
                let dy = i128::from(delta.y.raw());
                let dist_sq = dx * dx + dy * dy;
                let min_r = body.radius.saturating_add(candidate_radius);
                let r = i128::from(min_r.raw());
                if r > 0 && dist_sq < r * r {
                    return false;
                }
            }
            true
        };
        let outcome = self.cells.divide(
            parent_id,
            self.tick,
            offspring.genome_id,
            position,
            has_space,
            &self.config.cell,
        );
        match outcome {
            Ok(outcome) => {
                self.heat_raw = self
                    .heat_raw
                    .checked_add(division_cost)
                    .ok_or(SimError::Overflow("heat"))?;
                self.counters.division_energy_spent_raw = self
                    .counters
                    .division_energy_spent_raw
                    .saturating_add(division_cost);
                self.counters.births += 1;
                self.counters.last_birth_tick = Some(self.tick);
                self.tick_capture.dividing_cells.insert(parent_id.raw());
                if offspring.mutated {
                    self.counters.mutation_events += 1;
                }
                let child = outcome.child;
                self.tick_capture.divisions.push(CapturedDivision {
                    tick: self.tick.get(),
                    parent_cell_id: parent_id.raw(),
                    child_cell_id: child.id.raw(),
                    parent_genome_id: parent.genome,
                    child_genome_id: child.genome,
                });
                if let Some(cell) = self.cells.get_mut(parent_id) {
                    cell.radius = parent_radius_after;
                }
                if let Some(cell) = self.cells.get_mut(child.id) {
                    cell.radius = daughter_radius;
                    cell.position = position;
                }
                let child_mass = mass_for_components(
                    Fx::from_raw(child.b_raw.max(0)),
                    Fx::from_raw(child.m_raw.max(0)),
                    Fx::from_raw(child.f_raw.max(0)),
                    Fx::from_raw(child.n_raw.max(0)),
                    Fx::from_raw(child.x_raw.max(0)),
                    &physics,
                );
                let body = spawn_daughter_body(child.id, position, daughter_radius, child_mass);
                self.insert_body_sorted(body);
                self.world
                    .insert_cell(child.id, position)
                    .map_err(|error| SimError::World(WorldError::Spatial(error)))?;
                self.vm_states.insert(child.id, VmState::new(0));
                self.pending_metabolic.remove(&child.id);
                let inherited_heading = self.heading_of(parent_id);
                self.headings.insert(child.id, inherited_heading);
                let _ = self.components.add_cell(child.id, self.tick);
                if offspring.mutated {
                    if !self.lineage.contains(offspring.genome_id) {
                        if !self.lineage.contains(parent.genome) {
                            let digest = self.genomes.get_digest(parent.genome);
                            self.lineage.add_root(
                                parent.genome,
                                Tick::ZERO,
                                parent_id,
                                FOUNDER_LINEAGE_ID,
                                digest,
                            )?;
                        }
                        let kind = offspring
                            .mutation_kind
                            .map(lineage_mutation_kind)
                            .unwrap_or(LineageMutationKind::Point);
                        let digest = self.genomes.get_digest(offspring.genome_id);
                        self.lineage.add_mutation(
                            offspring.genome_id,
                            &[parent.genome],
                            kind,
                            self.tick,
                            child.id,
                            FOUNDER_LINEAGE_ID,
                            digest,
                        )?;
                    }
                } else {
                    let _ = self.lineage.mark_extant(offspring.genome_id);
                }
            }
            Err(_) => {
                self.counters.division_rejections += 1;
            }
        }
        Ok(())
    }

    fn statistics_phase(&mut self) -> Result<(), SimError> {
        let tick = self.tick;
        let mut observations: Vec<CellObservation> = Vec::with_capacity(self.cells.len());
        for cell in self.cells.iter() {
            let organism_id = self
                .components
                .component_of(cell.id)
                .unwrap_or(OrganismId(cell.id.raw()));
            observations.push(CellObservation {
                cell_id: cell.id,
                genome_id: cell.genome,
                organism_id,
                birth_depth: cell.birth_depth,
                energy: Fx::from_raw(cell.energy_raw),
                age: cell.age_at(tick),
                kind: 0,
            });
        }
        let mut field_totals: Vec<FieldTotal> = Vec::with_capacity(FieldChannel::COUNT);
        for channel in FieldChannel::ALL {
            let raw = self
                .world
                .field_total_raw(channel)
                .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
            field_totals.push(FieldTotal {
                field_id: channel.index() as u16,
                total: Fx::from_raw(raw),
            });
        }
        let sample =
            PopulationSample::from_cells(tick, observations).with_field_totals(&field_totals);
        let metrics = PopulationMetrics::from_sample(&sample);
        self.metrics.record_metrics(&metrics);
        self.last_metrics = Some(metrics);
        self.counters.stats_samples += 1;
        Ok(())
    }

    // -----------------------------------------------------------------
    // Audit / summary
    // -----------------------------------------------------------------

    fn compute_totals(&self) -> Totals {
        let mut matter = [0i64; MATTER_RESOURCE_COUNT];
        let mut matter_cells = 0i64;
        let mut free_energy = 0i64;
        for cell in self.cells.iter() {
            matter[0] += i64::from(cell.n_raw);
            matter[1] += i64::from(cell.f_raw);
            matter[2] += i64::from(cell.b_raw);
            matter[3] += i64::from(cell.m_raw);
            matter[4] += i64::from(cell.d_raw);
            matter[5] += i64::from(cell.x_raw);
            matter_cells += i64::from(cell.n_raw)
                + i64::from(cell.f_raw)
                + i64::from(cell.b_raw)
                + i64::from(cell.m_raw)
                + i64::from(cell.d_raw)
                + i64::from(cell.x_raw);
            free_energy += i64::from(cell.energy_raw);
        }
        let fields_n = self.world.field_total_raw(FieldChannel::Nutrients);
        let fields_x = self.world.field_total_raw(FieldChannel::Toxins);
        matter[0] += fields_n;
        matter[5] += fields_x;
        let organic_fuel_total: i64 = self.organic_fuel.iter().copied().sum();
        let detritus_pool: i64 = self.organic_detritus.iter().copied().sum();
        matter[1] += organic_fuel_total;
        matter[4] += detritus_pool;
        let matter_fields = fields_n + fields_x;
        let matter_organic = organic_fuel_total + detritus_pool;
        let mut total_matter = 0i64;
        for raw in matter {
            total_matter += raw;
        }
        let weighted_matter = weighted_matter_of(&matter);
        let potential = potential_from_weighted_matter(weighted_matter);
        Totals {
            matter,
            matter_cells,
            matter_fields,
            matter_organic,
            detritus_pool,
            free_energy,
            weighted_matter,
            potential,
            total_matter,
        }
    }

    fn compute_bounds(&self) -> Option<WorldBounds> {
        let mut iter = self.cells.iter();
        let first = iter.next()?;
        let r = i64::from(first.radius.raw().max(0));
        let mut min_x = i64::from(first.position.x.raw()) - r;
        let mut max_x = i64::from(first.position.x.raw()) + r;
        let mut min_y = i64::from(first.position.y.raw()) - r;
        let mut max_y = i64::from(first.position.y.raw()) + r;
        let mut max_radius = i64::from(first.radius.raw().max(0));
        for cell in iter {
            let r = i64::from(cell.radius.raw().max(0));
            let x = i64::from(cell.position.x.raw());
            let y = i64::from(cell.position.y.raw());
            min_x = min_x.min(x - r);
            max_x = max_x.max(x + r);
            min_y = min_y.min(y - r);
            max_y = max_y.max(y + r);
            max_radius = max_radius.max(r);
        }
        let clamp = |value: i64| value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        Some(WorldBounds {
            min_x_raw: clamp(min_x),
            min_y_raw: clamp(min_y),
            max_x_raw: clamp(max_x),
            max_y_raw: clamp(max_y),
            max_radius_raw: clamp(max_radius),
        })
    }

    /// Computes the exact matter and energy conservation audit for the
    /// current committed tick.
    pub fn audit(&self) -> BalanceAudit {
        let totals = self.compute_totals();
        debug_assert_eq!(
            self.weighted_matter_sum, totals.weighted_matter,
            "derived weighted matter cache out of sync"
        );
        let matter_residual = totals
            .total_matter
            .saturating_add(self.matter_decay_sink_raw)
            .saturating_sub(self.initial_matter_raw)
            .saturating_sub(self.external_matter_input_raw);
        let energy_pool = totals.free_energy.saturating_add(totals.potential);
        let energy_residual = self
            .initial_energy_pool_raw
            .saturating_add(self.external_energy_input_raw)
            .saturating_sub(energy_pool)
            .saturating_sub(self.heat_raw);
        BalanceAudit {
            tick: self.tick,
            live_cells: u32::try_from(self.cells.len()).unwrap_or(u32::MAX),
            matter_by_resource: totals.matter,
            matter_cells_raw: totals.matter_cells,
            matter_fields_raw: totals.matter_fields,
            matter_organic_raw: totals.matter_organic,
            matter_detritus_pool_raw: totals.detritus_pool,
            matter_total_raw: totals.total_matter,
            matter_initial_raw: self.initial_matter_raw,
            external_matter_input_raw: self.external_matter_input_raw,
            matter_decay_sink_raw: self.matter_decay_sink_raw,
            matter_residual_raw: matter_residual,
            cell_free_energy_raw: totals.free_energy,
            potential_raw: totals.potential,
            energy_pool_raw: energy_pool,
            initial_energy_pool_raw: self.initial_energy_pool_raw,
            external_energy_input_raw: self.external_energy_input_raw,
            heat_raw: self.heat_raw,
            energy_residual_raw: energy_residual,
            balanced: matter_residual == 0 && energy_residual == 0,
            bounds: self.compute_bounds(),
        }
    }

    /// Builds the compact CLI/status summary (audit + counters + metrics).
    pub fn summary(&self) -> SimSummary {
        let audit = self.audit();
        SimSummary {
            tick: self.tick,
            live_cells: audit.live_cells,
            births: self.counters.births,
            deaths: self.counters.deaths,
            genomes: self.genomes.len(),
            lineage_nodes: self.lineage.len(),
            bonds: self.bonds.len(),
            free_energy_raw: audit.cell_free_energy_raw,
            matter_total_raw: audit.matter_total_raw,
            heat_raw: audit.heat_raw,
            external_energy_input_raw: audit.external_energy_input_raw,
            matter_residual_raw: audit.matter_residual_raw,
            energy_residual_raw: audit.energy_residual_raw,
            balanced: audit.balanced,
            bounds: audit.bounds,
            last_birth_tick: self.counters.last_birth_tick,
            median_birth_depth_raw: self
                .last_metrics
                .as_ref()
                .and_then(|metrics| metrics.median_birth_depth)
                .map(|value| value.raw()),
            max_birth_depth: self
                .last_metrics
                .as_ref()
                .and_then(|metrics| metrics.max_birth_depth),
        }
    }

    // -----------------------------------------------------------------
    // Accessors
    // -----------------------------------------------------------------

    /// Recomputes the derived weighted-matter cache from authoritative state.
    pub(crate) fn recompute_weighted_matter_sum(&self) -> i128 {
        self.compute_totals().weighted_matter
    }

    /// Current committed tick (0 at construction).
    pub fn tick(&self) -> Tick {
        self.tick
    }

    /// Simulation configuration.
    pub fn config(&self) -> &SimConfig {
        &self.config
    }

    /// Cadence configuration (convenience).
    pub fn cadence(&self) -> &CadenceConfig {
        &self.config.cadence
    }

    /// World fields, flow field and spatial index.
    pub fn world(&self) -> &World {
        &self.world
    }

    /// Cell store in ascending `CellId` order.
    pub fn cells(&self) -> &CellStore {
        &self.cells
    }

    /// Physics bodies sorted by `CellId`.
    pub fn bodies(&self) -> &[PhysicsBody] {
        &self.bodies
    }

    /// Active bond store.
    pub fn bonds(&self) -> &BondStore {
        &self.bonds
    }

    /// Interned genome store.
    pub fn genomes(&self) -> &GenomeStore {
        &self.genomes
    }

    /// Chemistry driver and cumulative sinks.
    pub fn chemistry(&self) -> &Chemistry {
        &self.chemistry
    }

    /// Validated v1 reaction catalog.
    pub fn catalog(&self) -> &ReactionCatalog {
        &self.catalog
    }

    /// Connected-component tracker (derived stable organism IDs).
    pub fn components(&self) -> &ComponentTracker {
        &self.components
    }

    /// Lineage DAG of genome origins and mutations.
    pub fn lineage(&self) -> &LineageGraph {
        &self.lineage
    }

    /// Scheduler counters (births, deaths, rejections, phase counts).
    pub fn counters(&self) -> &SimCounters {
        &self.counters
    }

    /// Analytics metrics time series.
    pub fn metrics(&self) -> &MetricsTimeSeries {
        &self.metrics
    }

    /// Most recent 1 Hz population metrics sample, if any.
    pub fn last_metrics(&self) -> Option<&PopulationMetrics> {
        self.last_metrics.as_ref()
    }

    /// Replay external-input journal (seeded with the genesis scenario record).
    pub fn replay_log(&self) -> &ReplayLog {
        &self.replay
    }

    /// Per-cell GeneVM architectural state at the last VM tick, if live.
    pub fn vm_state(&self, id: CellId) -> Option<&VmState> {
        self.vm_states.get(&id)
    }

    /// Installs the debugger capture plan used by subsequent steps. Cells not
    /// listed keep the untraced `GeneVm::run_tick` path and `trace_capacity=0`.
    pub fn set_capture_plan(&mut self, plan: TickCapturePlan) {
        self.capture_plan = plan;
    }

    /// Current debugger capture plan.
    pub fn capture_plan(&self) -> &TickCapturePlan {
        &self.capture_plan
    }

    /// Capture collected during the last completed step.
    pub fn tick_capture(&self) -> &TickCapture {
        &self.tick_capture
    }

    /// Takes the capture of the last completed step, leaving an empty capture.
    pub fn take_tick_capture(&mut self) -> TickCapture {
        std::mem::take(&mut self.tick_capture)
    }

    /// Last 20 Hz chemistry step report, if any.
    pub fn last_chemistry_report(&self) -> Option<&StepReport> {
        self.last_chemistry_report.as_ref()
    }

    /// Local organic fuel grid (`F`) raw values per field cell.
    pub fn organic_fuel(&self) -> &[i64] {
        &self.organic_fuel
    }

    /// Local detritus grid (`D`) raw values per field cell.
    pub fn organic_detritus(&self) -> &[i64] {
        &self.organic_detritus
    }

    /// Cumulative heat sink in raw Q16.16 energy.
    pub fn heat_raw(&self) -> i64 {
        self.heat_raw
    }

    /// Cumulative external energy input in raw Q16.16 energy.
    pub fn external_energy_input_raw(&self) -> i64 {
        self.external_energy_input_raw
    }

    /// Cumulative explicit external matter input/sink from audited v2
    /// interventions in raw q units.
    pub fn external_matter_input_raw(&self) -> i64 {
        self.external_matter_input_raw
    }

    /// Number of pending metabolic envelopes awaiting the next 10 Hz tick.
    pub fn pending_metabolic_count(&self) -> usize {
        self.pending_metabolic.values().map(Vec::len).sum()
    }

    /// Current orientation heading of a live cell in raw Q16.16 turns
    /// (`1.0 = 65_536 = one full revolution`; new founders start at 0).
    pub fn cell_heading_raw(&self, id: CellId) -> Option<i32> {
        self.headings.get(&id).copied()
    }

    /// Genome staged by a successful `EXCHANGE` for `id`, pending `INTEGRATE`.
    pub fn pending_hgt_genome(&self, id: CellId) -> Option<GenomeId> {
        self.pending_hgt
            .get(&id)
            .map(|pending| pending.donor_genome)
    }
}

/// Rounded-up proportional energy cost `base + ceil(per_unit * amount / 1.0)`
/// in raw Q16.16 energy, saturating instead of overflowing.
fn proportional_energy_cost_raw(base_raw: i32, per_unit_raw: i32, amount_raw: i32) -> i64 {
    let base = i128::from(base_raw.max(0));
    let per = i128::from(per_unit_raw.max(0));
    let amount = i128::from(amount_raw.max(0));
    let extra = (per.saturating_mul(amount).saturating_add(65_535)) / 65_536;
    let total = base.saturating_add(extra);
    i64::try_from(total).unwrap_or(i64::MAX)
}

fn cell_pool_raw(cell: &Cell, resource: ResourceKind) -> i32 {
    match resource {
        ResourceKind::Nutrients => cell.n_raw,
        ResourceKind::Fuel => cell.f_raw,
        ResourceKind::Biomass => cell.b_raw,
        ResourceKind::Membrane => cell.m_raw,
        ResourceKind::Detritus => cell.d_raw,
        ResourceKind::Toxin => cell.x_raw,
    }
}

fn set_cell_pool_raw(cell: &mut Cell, resource: ResourceKind, value: i32) {
    match resource {
        ResourceKind::Nutrients => cell.n_raw = value,
        ResourceKind::Fuel => cell.f_raw = value,
        ResourceKind::Biomass => cell.b_raw = value,
        ResourceKind::Membrane => cell.m_raw = value,
        ResourceKind::Detritus => cell.d_raw = value,
        ResourceKind::Toxin => cell.x_raw = value,
    }
}

/// Deterministically splices one donor gene into the recipient genome at
/// `locus`: the donor gene is selected by `locus % donor.genes.len()`; the
/// recipient insertion slot is `locus % (recipient.genes.len() + 1)` when the
/// resulting genome validates within canonical format limits, otherwise the
/// recipient slot `locus % recipient.genes.len()` is replaced. Returns `None`
/// when no changed, valid genome can be produced.
fn splice_hgt_genome(recipient: &Genome, donor: &Genome, locus: u16) -> Option<Genome> {
    if recipient.genes.is_empty() || donor.genes.is_empty() {
        return None;
    }
    let donor_index = (locus as usize) % donor.genes.len();
    let transferred = donor.genes[donor_index].clone();
    let mut candidate = recipient.clone();
    let insert_at = (locus as usize) % (candidate.genes.len() + 1);
    candidate.genes.insert(insert_at, transferred.clone());
    if candidate.validate().is_err() {
        candidate = recipient.clone();
        if candidate.genes.is_empty() {
            return None;
        }
        let replace_at = (locus as usize) % candidate.genes.len();
        candidate.genes[replace_at] = transferred;
        if candidate.validate().is_err() {
            return None;
        }
    }
    if candidate == *recipient {
        return None;
    }
    Some(candidate)
}

fn genesis_digest_bytes(config: &SimConfig, founder: GenomeId) -> Vec<u8> {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"vitagene-genesis-v1");
    hasher.update(&config.seed.to_le_bytes());
    hasher.update(&config.world.width_cells.to_le_bytes());
    hasher.update(&config.world.height_cells.to_le_bytes());
    hasher.update(&config.world.cell_size.raw().to_le_bytes());
    hasher.update(&config.initial_cells.to_le_bytes());
    hasher.update(&config.max_cells.to_le_bytes());
    hasher.update(&founder.raw().to_le_bytes());
    hasher.update(&config.light_uniform_raw.to_le_bytes());
    hasher.update(&config.nutrients_uniform_raw.to_le_bytes());
    match config.light_gradient {
        Some(gradient) => {
            hasher.update(b"light_gradient");
            hasher.update(&gradient.min_raw.to_le_bytes());
            hasher.update(&gradient.max_raw.to_le_bytes());
            hasher.update(&[match gradient.axis {
                crate::config::LightAxis::X => 0,
                crate::config::LightAxis::Y => 1,
            }]);
        }
        None => {
            hasher.update(b"no_light_gradient");
        }
    }
    if let Some(cycle) = config.light_cycle {
        hasher.update(b"light_cycle");
        hasher.update(&cycle.period_ticks.to_le_bytes());
        hasher.update(&cycle.on_ticks.to_le_bytes());
        hasher.update(&cycle.on_level_raw.to_le_bytes());
        hasher.update(&cycle.off_level_raw.to_le_bytes());
    } else {
        hasher.update(b"no_light_cycle");
    }
    match config.nutrient_patches {
        Some(patches) => {
            hasher.update(b"nutrient_patches");
            hasher.update(&patches.seed.to_le_bytes());
            hasher.update(&patches.count.to_le_bytes());
            hasher.update(&patches.radius.to_le_bytes());
            hasher.update(&patches.inside_raw.to_le_bytes());
            hasher.update(&patches.outside_raw.to_le_bytes());
        }
        None => {
            hasher.update(b"no_nutrient_patches");
        }
    }
    hasher.finalize().as_bytes().to_vec()
}

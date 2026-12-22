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
//!    via [`Cell::advance_replication`]; for `ReadyToDivide` cells with a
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
//! Every death uses [`Cell::preview_death_with_config`] and checks the
//! entire return against the destination capacities before removing the cell:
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

use vitagene_analytics::{CellObservation, MetricsTimeSeries, PopulationMetrics};
use vitagene_cell::envelope::Q16_ONE_RAW;
use vitagene_cell::units::Q_RAW;
pub(crate) use vitagene_cell::units::potential_from_weighted_matter;
use vitagene_cell::{
    Cell, CellConfig, CellStore, DeathCause, DeathOutcome, PhenotypeMechanicsConfig,
    ReplicationAdvance,
};
use vitagene_chemistry::{Chemistry, StepReport};
use vitagene_core::{
    BondId, CellId, Fx, GenomeId, OrganismId, Pcg32, STREAM_MUTATION, STREAM_SIMULATION, Tick, Vec2,
};
use vitagene_evolution::{recombine_genomes_with_crossover, reproduce_genome};
use vitagene_genevm::{ActionIntent, CellActions, GeneVm, SenseInputs, VmState};
use vitagene_genome::{
    Channel, Genome, GenomeStore, ScanChannel, SensorReads, assemble, integrate_donor_gene,
};
use vitagene_lineage::{LineageGraph, LineageId, MutationKind as LineageMutationKind};
use vitagene_metabolism::{
    ReactionCatalog, ResourceKind, TestEnvironment, accumulate_light, apply_intent_compact,
};
use vitagene_morphogenesis::{
    AttachRequest, CellBalance, ComponentTracker, DivisionPlacement, DivisionSearch,
    MorphogenesisConfig, MorphogenesisError, bond_upkeep_due, charge_bond_upkeep, detach_pair,
    division_direction, resolve_attach_requests, spawn_daughter_body,
};
use vitagene_physics::{
    BondStore, PhysicsBody, PhysicsConfig, mass_for_components, radius_from_components,
    step_physics_with_flow,
};
use vitagene_replay::{ExternalInputKind, InputRecord, Phase, ReplayLog};
use vitagene_signaling::JunctionState;
use vitagene_world::{FieldChannel, World, WorldError};

use self::surface::KinProfileTable;
use crate::actions::{
    ActionEnvelope, MetabolicKey, ReservationKey, ReservationLedger, ReservationRequest,
    is_metabolic_intent, metabolic_key, order_action_envelopes,
};
use crate::audit::{BalanceAudit, MATTER_RESOURCE_COUNT, SimCounters, SimSummary, WorldBounds};
use crate::capture::{
    CapturedActivation, CapturedConjugation, CapturedDeath, CapturedDivision, CapturedGeneTransfer,
    TickCapture, TickCapturePlan, entry_from_step, promoter_reason_for_activation,
};
use crate::config::{CadenceConfig, HEADING_FULL_TURN_RAW, LIGHT_FULL_RAW, SimConfig};
use crate::env::{WorldEnv, field_cell_coords, sample_local_light_raw};
use crate::error::SimError;
use crate::runtime::ExecutionRuntime;
use crate::surface::{CompatibilityAction, KinProfile, SurfaceMarkers};
use vitagene_protocol::sim_v2_queries::SimV2PromoterReason;

/// Lineage tag assigned to the founder lineage (all descendants of the
/// initially interned genome via vertical inheritance).
pub const FOUNDER_LINEAGE_ID: LineageId = LineageId(1);

/// Maximum pending metabolic intents retained per cell between two metabolic
/// ticks. Bounds memory under multi-intent genomes; excess intents are dropped
/// and counted as metabolic rejections.
pub const PENDING_METABOLIC_LIMIT: usize = 64;

/// Dense `CellId -> body index` lookup used by evolution-phase division checks
/// while ids are reasonably compact; falls back to binary search otherwise.
pub(crate) struct BodyIndex {
    dense: Option<Vec<u32>>,
}

impl BodyIndex {
    pub(crate) fn build(bodies: &[PhysicsBody]) -> Self {
        let Some(max_id) = bodies.iter().map(|body| body.id.raw()).max() else {
            return Self { dense: None };
        };
        let limit = (bodies.len() as u64).saturating_mul(8).saturating_add(256);
        if max_id > limit || max_id > u32::MAX as u64 {
            return Self { dense: None };
        }
        let mut dense = vec![0u32; max_id as usize + 1];
        for (index, body) in bodies.iter().enumerate() {
            let slot = body.id.raw() as usize;
            if slot < dense.len() {
                dense[slot] = u32::try_from(index + 1).unwrap_or(0);
            }
        }
        Self { dense: Some(dense) }
    }

    fn get<'a>(&self, bodies: &'a [PhysicsBody], id: CellId) -> Option<&'a PhysicsBody> {
        if let Some(dense) = &self.dense
            && let Ok(slot) = usize::try_from(id.raw())
            && let Some(&encoded) = dense.get(slot)
            && encoded != 0
        {
            return bodies.get(encoded as usize - 1);
        }
        // Newly appended children (after index construction) and sparse ids
        // fall back to binary search over the current sorted body slice.
        bodies
            .binary_search_by_key(&id, |body| body.id)
            .ok()
            .map(|index| &bodies[index])
    }
}

/// One canonical chunk of cells assigned to a VM worker thread.
struct VmChunkTask<'a> {
    index: usize,
    cells: &'a [&'a Cell],
    states: &'a mut [VmState],
}

/// Scalar per-cell outcome produced by a VM worker.
struct VmLaneOut {
    executed_instructions: u32,
    faults: u32,
    fuel_after: i32,
    action_count: u32,
}

/// Deterministic output of one VM work chunk, merged in `chunk_index` order.
struct VmChunkOutput {
    chunk_index: usize,
    lanes: Vec<VmLaneOut>,
    actions: Vec<ActionIntent>,
}

/// Runs independent GeneVM lanes for one worker. Reads immutable world,
/// genome and cell snapshots only and writes into its disjoint state/result
/// slices; no shared mutable state or RNG is touched.
#[derive(Clone, Copy)]
struct SurfaceSenseContext<'a> {
    sensor_radius: Fx,
    kin_relatedness_threshold_q16: i32,
    profiles: &'a KinProfileTable,
    transmission_receive_slot: Option<u8>,
    transmission_potentials: &'a BTreeMap<CellId, i32>,
    obstructions: &'a BTreeMap<CellId, u8>,
    reinforcements: &'a BTreeMap<CellId, Reinforcement>,
    tissue: tissue::TissueContext<'a>,
}

impl SurfaceSenseContext<'_> {
    fn sense(
        self,
        world: &World,
        cell: &Cell,
        tick: Tick,
        ruleset: crate::Ruleset,
        reads: SensorReads,
    ) -> SenseInputs {
        let transmission_receive = self
            .transmission_receive_slot
            .filter(|_| reads.signals())
            .map(|slot| {
                (
                    slot,
                    self.transmission_potentials
                        .get(&cell.id)
                        .copied()
                        .unwrap_or(0),
                )
            });
        sense_inputs_for_context(
            world,
            cell,
            tick,
            ruleset,
            self.sensor_radius,
            self.kin_relatedness_threshold_q16,
            reads_kin(reads).then(|| batch_relatedness(self.profiles, cell.id)),
            transmission_receive,
            Some(self.obstructions),
            Some(self.reinforcements),
            Some(self.tissue),
            reads,
        )
    }
}

fn run_vm_chunk_tasks(
    tasks: Vec<VmChunkTask<'_>>,
    world: &World,
    genomes: &GenomeStore,
    vm_config: &vitagene_genevm::VmConfig,
    ruleset: crate::Ruleset,
    tick: Tick,
    surface: SurfaceSenseContext<'_>,
) -> Vec<VmChunkOutput> {
    let mut vm = GeneVm::with_fuel(vm_config.clone(), 0);
    let mut actions = CellActions::with_limit(vm_config.max_actions_per_tick);
    let mut outputs = Vec::with_capacity(tasks.len());
    for task in tasks {
        let VmChunkTask {
            index,
            cells,
            states,
        } = task;
        let mut lanes = Vec::with_capacity(cells.len());
        let mut chunk_actions = Vec::new();
        for (lane, cell) in cells.iter().enumerate() {
            let (genome, reads) = genomes
                .get_with_reads(cell.genome)
                .expect("genome presence prechecked before parallel VM phase");
            let energy_before = cell.energy_raw.max(0);
            let inputs = surface.sense(world, cell, tick, ruleset, reads);
            let state_slot = &mut states[lane];
            std::mem::swap(&mut vm.state, state_slot);
            vm.state.fuel = energy_before;
            vm.clear_trace();
            let report = vm.run_tick_summary(genome, &inputs, &mut actions);
            let fuel_after = vm.state.fuel.max(0);
            std::mem::swap(&mut vm.state, state_slot);
            let action_count = u32::try_from(actions.as_slice().len()).unwrap_or(u32::MAX);
            chunk_actions.extend_from_slice(actions.as_slice());
            lanes.push(VmLaneOut {
                executed_instructions: report.executed_instructions,
                faults: report.faults,
                fuel_after,
                action_count,
            });
        }
        outputs.push(VmChunkOutput {
            chunk_index: index,
            lanes,
            actions: chunk_actions,
        });
    }
    outputs
}

/// Active `REINFORCE` membrane protection on one cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Reinforcement {
    /// Remaining protection in Q16.16 damage units.
    pub amount_raw: i32,
    /// Tick at which the protection expires (captured at maintenance).
    pub expires_tick: Tick,
}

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
    crate::founder_layout::centered_lattice(count, world.world_size(), spacing)
        .map(|position| world.normalize_position(position))
        .collect()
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

/// Samples a bare world: fields, geometry, cell state and field gradients.
/// A bare world lacks profiles, configured sensor radius and bond inputs.
/// For live VM observations use [`Simulation::sense_inputs`] instead.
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
/// * `KIN` (15) and kin scan slots are unavailable and left at zero.
///
/// Gradients for field-backed channels are the X central difference
/// `sample(pos + cell_size) - sample(pos - cell_size)` in raw Q16.16.
/// `ScanChannel::Neighbors`, `Food`, `Danger`, `Signal` are filled from the
/// same local observations. `NearestDist` and `NearestDir` use the default
/// surface sensor radius. Every `RECEIVE` slot
/// (`0..16`) is resolved through `world.signaling().receive_target(slot)` to a
/// configured receptor's signal species and carries that species' local
/// bilinear sample (unmapped slots read zero; the default legacy configuration
/// maps every slot to species `0`, the existing `Signal` field channel).
pub fn build_field_inputs(world: &World, cell: &Cell, tick: Tick) -> SenseInputs {
    sense_inputs_for(world, cell, tick, crate::Ruleset::Ecology)
}

pub(crate) fn sense_inputs_for(
    world: &World,
    cell: &Cell,
    tick: Tick,
    ruleset: crate::Ruleset,
) -> SenseInputs {
    sense_inputs_for_context(
        world,
        cell,
        tick,
        ruleset,
        Fx::from_raw(crate::config::DEFAULT_SURFACE_SENSOR_RADIUS_RAW),
        crate::config::DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16,
        None::<fn(CellId) -> Option<i32>>,
        None,
        None,
        None,
        None,
        SensorReads::ALL,
    )
}

fn reads_kin(reads: SensorReads) -> bool {
    reads.channel(Channel::Kin)
        || reads.scan(ScanChannel::Kin)
        || reads.scan(ScanChannel::KinMax)
        || reads.scan(ScanChannel::KinCount)
        || reads.scan(ScanChannel::KinNearestDist)
        || reads.scan(ScanChannel::KinNearestDir)
        || reads.scan(ScanChannel::NonKinNearestDist)
        || reads.scan(ScanChannel::NonKinNearestDir)
        || reads.scan(ScanChannel::KinAvg)
        || reads.scan(ScanChannel::KinStrangerMin)
}

fn reads_local_fields(reads: SensorReads) -> bool {
    reads.channel(Channel::Nutrients)
        || reads.channel(Channel::Light)
        || reads.channel(Channel::Temperature)
        || reads.channel(Channel::Oxygen)
        || reads.channel(Channel::Toxins)
        || reads.channel(Channel::Signal)
        || reads.channel(Channel::Pheromone)
        || reads.scan(ScanChannel::Food)
        || reads.scan(ScanChannel::Danger)
        || reads.scan(ScanChannel::Signal)
        || reads.signals()
}

fn scan_heading_toward(world: &World, from: Vec2, to: Vec2) -> i32 {
    let delta = world.min_image_delta(from, to);
    let mut best = i64::MIN;
    let mut heading = 0;
    let directions = vitagene_morphogenesis::DIVISION_DIRECTIONS;
    for (index, dir) in directions.iter().enumerate() {
        let score = i64::from(delta.x.raw()) * i64::from(dir.x.raw())
            + i64::from(delta.y.raw()) * i64::from(dir.y.raw());
        if score > best {
            best = score;
            heading = index as i32 * HEADING_FULL_TURN_RAW / directions.len() as i32;
        }
    }
    heading
}

fn batch_relatedness(
    profiles: &KinProfileTable,
    id: CellId,
) -> impl Fn(CellId) -> Option<i32> + '_ {
    let own = profiles.get(&id);
    move |other| Some(own?.relatedness_q16(profiles.get(&other)?))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn sense_inputs_for_context(
    world: &World,
    cell: &Cell,
    tick: Tick,
    ruleset: crate::Ruleset,
    sensor_radius: Fx,
    kin_relatedness_threshold_q16: i32,
    relatedness: Option<impl Fn(CellId) -> Option<i32>>,
    transmission_receive: Option<(u8, i32)>,
    obstructions: Option<&BTreeMap<CellId, u8>>,
    reinforcements: Option<&BTreeMap<CellId, Reinforcement>>,
    tissue_context: Option<tissue::TissueContext<'_>>,
    reads: SensorReads,
) -> SenseInputs {
    let pos = cell.position;
    let mut inputs = SenseInputs::new();
    let mut kin_q16 = 0i32;

    const SENSE_FIELDS: [FieldChannel; 6] = [
        FieldChannel::Nutrients,
        FieldChannel::Light,
        FieldChannel::Temperature,
        FieldChannel::Oxygen,
        FieldChannel::Toxins,
        FieldChannel::Signal,
    ];
    let mut local = [0i32; 6];
    if reads_local_fields(reads) {
        world.sample_fields_selected_raw(pos, &SENSE_FIELDS, &mut local);
    }
    let local_n = Fx::from_raw(local[0]);
    let local_light = Fx::from_raw(local[1]);
    let local_temp = Fx::from_raw(local[2]);
    let local_o2 = Fx::from_raw(local[3]);
    let local_tox = Fx::from_raw(local[4]);
    let local_signal = Fx::from_raw(local[5]);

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
    let search = ruleset.uses_ecology()
        && (reads_kin(reads)
            || reads.scan(ScanChannel::NearestDist)
            || reads.scan(ScanChannel::NearestDir)
            || reads.channel(Channel::Neighbors)
            || reads.scan(ScanChannel::Neighbors));
    let neighbors =
        if !search && !reads.channel(Channel::Neighbors) && !reads.scan(ScanChannel::Neighbors) {
            0
        } else if !search {
            world.count_cells_within_radius_excluding(pos, query_radius, cell.id)
        } else {
            let search = sensor_radius;
            let nearby_sq = i128::from(query_radius.raw()).pow(2);
            let search_sq = i128::from(search.raw()).pow(2);
            let mut nearest: Option<(i128, CellId, i32)> = None;
            let mut nearest_kin: Option<(i128, CellId)> = None;
            let mut nearest_nonkin: Option<(i128, CellId)> = None;
            let mut kin_count = 0usize;
            let mut kin_max = 0i32;
            let mut kin_min: Option<i32> = None;
            let mut kin_sum = 0i64;
            let mut kin_neighbors = 0usize;
            let mut count = 0usize;
            world.any_cell_within_radius(pos, search.max(query_radius), Some(cell.id), |id, sq| {
                count += usize::from(sq <= nearby_sq);
                if sq <= search_sq {
                    let related = relatedness.as_ref().and_then(|lookup| lookup(id));
                    if nearest.is_none_or(|(nsq, nid, _)| (sq, id) < (nsq, nid)) {
                        nearest = Some((sq, id, related.unwrap_or(0)));
                    }
                    // Geometry alone is insufficient to classify a stranger.
                    let Some(related_q16) = related else {
                        return false;
                    };
                    kin_neighbors += 1;
                    kin_sum += i64::from(related_q16);
                    kin_max = kin_max.max(related_q16);
                    kin_min = Some(kin_min.map_or(related_q16, |min| min.min(related_q16)));
                    if related_q16 >= kin_relatedness_threshold_q16 {
                        kin_count += 1;
                        if nearest_kin.is_none_or(|(nsq, nid)| (sq, id) < (nsq, nid)) {
                            nearest_kin = Some((sq, id));
                        }
                    } else if nearest_nonkin.is_none_or(|(nsq, nid)| (sq, id) < (nsq, nid)) {
                        nearest_nonkin = Some((sq, id));
                    }
                }
                false
            });
            if let Some((sq, id, related_q16)) = nearest
                && let Some(other) = world.cell_position(id)
            {
                inputs.set_scan(ScanChannel::NearestDist, sq.isqrt() as i32);
                inputs.set_scan(
                    ScanChannel::NearestDir,
                    scan_heading_toward(world, pos, other),
                );
                kin_q16 = related_q16;
                inputs.set_scan(ScanChannel::Kin, kin_q16);
            }
            if let Some((sq, id)) = nearest_kin
                && let Some(other) = world.cell_position(id)
            {
                inputs.set_scan(ScanChannel::KinNearestDist, sq.isqrt() as i32);
                inputs.set_scan(
                    ScanChannel::KinNearestDir,
                    scan_heading_toward(world, pos, other),
                );
            }
            if let Some((sq, id)) = nearest_nonkin
                && let Some(other) = world.cell_position(id)
            {
                inputs.set_scan(ScanChannel::NonKinNearestDist, sq.isqrt() as i32);
                inputs.set_scan(
                    ScanChannel::NonKinNearestDir,
                    scan_heading_toward(world, pos, other),
                );
            }
            inputs.set_scan(ScanChannel::KinMax, kin_max);
            let kin_count_q16 = (kin_count.min(32_767) as i64 * 65_536) as i32;
            inputs.set_scan(ScanChannel::KinCount, kin_count_q16);
            let kin_avg = if kin_neighbors == 0 {
                0
            } else {
                (kin_sum / kin_neighbors as i64) as i32
            };
            inputs.set_scan(ScanChannel::KinAvg, kin_avg);
            if relatedness.is_some() {
                inputs.set_scan(ScanChannel::KinStrangerMin, kin_min.unwrap_or(Fx::ONE_RAW));
            }
            count
        }
        .min(32_767);
    let neighbors_q16 = (neighbors as i64 * 65_536) as i32;
    inputs.set_channel(Channel::Neighbors, neighbors_q16);
    inputs.set_channel(Channel::Signal, local_signal.raw());
    inputs.set_channel(Channel::Pheromone, local_signal.raw());
    inputs.set_channel(Channel::Damage, cell.damage_raw);
    inputs.set_channel(Channel::Waste, cell.d_raw);
    inputs.set_channel(Channel::Kin, kin_q16);

    // Gradients share the plus/minus coordinate computation across channels;
    // per-channel differences are identical to calling `sample_field` twice.
    if reads.gradients() {
        let step = world.cell_size();
        let (plus_pos, minus_pos) = if ruleset.uses_v3_mechanics() {
            let offset = Vec2::new(step, Fx::ZERO);
            (
                world.offset_position(pos, offset),
                world.offset_position(pos, -offset),
            )
        } else {
            (
                Vec2::new(pos.x.saturating_add(step), pos.y),
                Vec2::new(pos.x.saturating_sub(step), pos.y),
            )
        };
        let mut plus = [0i32; 6];
        let mut minus = [0i32; 6];
        world.sample_fields_selected_raw(plus_pos, &SENSE_FIELDS, &mut plus);
        world.sample_fields_selected_raw(minus_pos, &SENSE_FIELDS, &mut minus);
        let gradient = |slot: usize| -> i32 { plus[slot].saturating_sub(minus[slot]) };
        inputs.set_gradient(Channel::Nutrients, gradient(0));
        inputs.set_gradient(Channel::Light, gradient(1));
        inputs.set_gradient(Channel::Temperature, gradient(2));
        inputs.set_gradient(Channel::Oxygen, gradient(3));
        inputs.set_gradient(Channel::Toxins, gradient(4));
        let signal_gradient = gradient(5);
        inputs.set_gradient(Channel::Signal, signal_gradient);
        inputs.set_gradient(Channel::Pheromone, signal_gradient);
    }

    inputs.set_scan(ScanChannel::Neighbors, neighbors_q16);
    inputs.set_scan(ScanChannel::Food, local_n.raw());
    inputs.set_scan(ScanChannel::Danger, local_tox.raw());
    inputs.set_scan(ScanChannel::Signal, local_signal.raw());
    let tissue = tissue_context.and_then(|ctx| ctx.traces.get(&cell.id));
    let gap = tissue.filter(|t| t.gap_until > tick.get());
    if gap.is_some() {
        inputs.set_scan(ScanChannel::Empty, Fx::ONE.raw());
    }
    if !reads.signals() {
        return inputs;
    }
    // Each RECEIVE slot is routed through configured receptors. Species `0`
    // reuses the already sampled legacy Signal value; extra species are
    // sampled lazily once per input build.
    let signaling = world.signaling();
    let mut sampled_signal = [0i32; vitagene_signaling::MAX_SIGNAL_CHANNELS];
    let mut sampled_signal_ready = [false; vitagene_signaling::MAX_SIGNAL_CHANNELS];
    sampled_signal[0] = local_signal.raw();
    sampled_signal_ready[0] = true;
    for slot in 0..16 {
        let value = match signaling.receive_target(slot as u8) {
            Some(species) => {
                let index = species as usize;
                if !sampled_signal_ready[index] {
                    sampled_signal[index] = world.sample_signal_field(species, pos).raw();
                    sampled_signal_ready[index] = true;
                }
                sampled_signal[index]
            }
            None => 0,
        };
        inputs.set_received_signal(slot, value);
    }
    // When bond-mediated neural transmission is enabled, the configured
    // receiving slot exposes the cell's aggregated junction potential instead
    // of the chemical field sample (the VIT-108 route was validated to point
    // at the same configured species).
    if let Some((slot, potential_raw)) = transmission_receive {
        inputs.set_received_signal(usize::from(slot), potential_raw);
    }
    if ruleset.senses_obstacles() {
        let mask = obstructions
            .and_then(|m| m.get(&cell.id))
            .copied()
            .unwrap_or_default();
        inputs.set_received_signal(
            usize::from(crate::config::IMPACT_RECEPTOR),
            Fx::from_int(i32::from(mask)).raw(),
        );
    }
    if ruleset.uses_toxin_respiration() {
        let remaining = reinforcements
            .and_then(|m| m.get(&cell.id))
            .filter(|r| tick < r.expires_tick)
            .map_or(0, |r| r.amount_raw.max(0));
        inputs.set_received_signal(usize::from(crate::config::SHIELD_RECEPTOR), remaining);
    }
    if ruleset.uses_living_membrane() {
        let hit = tissue.is_some_and(|t| t.impact_until > tick.get());
        inputs.set_received_signal(
            usize::from(crate::config::IMPACT_RECEPTOR),
            if hit { Fx::ONE.raw() } else { 0 },
        );
    }
    if ruleset.uses_wound_closure() {
        if ruleset.uses_circulation() {
            let beat = tissue_context
                .is_some_and(|ctx| ctx.cadence.is_due(tick, ctx.cadence.metabolism_hz));
            inputs.set_received_signal(
                usize::from(crate::config::METABOLIC_BEAT_RECEPTOR),
                if beat { Fx::ONE.raw() } else { 0 },
            );
        }
        use crate::config::{
            FREE_MEMBRANE_RECEPTOR, GAP_DIRECTION_RECEPTOR, GAP_DISTANCE_RECEPTOR, SUPPLY_RECEPTOR,
        };
        let (distance, direction) = gap.map_or((0, 0), |trace| {
            (
                world.min_image_delta(pos, trace.site).length().raw(),
                scan_heading_toward(world, pos, trace.site),
            )
        });
        let demand = tissue_context.map_or(0, |ctx| ctx.demand(cell.id, tick));
        inputs.set_received_signal(
            usize::from(FREE_MEMBRANE_RECEPTOR),
            cell.free_membrane_raw(),
        );
        inputs.set_received_signal(usize::from(SUPPLY_RECEPTOR), demand);
        inputs.set_received_signal(usize::from(GAP_DISTANCE_RECEPTOR), distance);
        inputs.set_received_signal(usize::from(GAP_DIRECTION_RECEPTOR), direction);
    }
    inputs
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

fn weighted_matter_of(matter: &[i64; MATTER_RESOURCE_COUNT]) -> i128 {
    let mut weighted = 0i128;
    for resource in ResourceKind::ALL {
        weighted += i128::from(matter[resource.index()]) * i128::from(resource.potential_u_per_q());
    }
    weighted
}

fn cell_matter_snapshot(
    cell: &Cell,
    phenotype: &PhenotypeMechanicsConfig,
) -> ([i64; MATTER_RESOURCE_COUNT], i64) {
    let matter = [
        i64::from(cell.n_raw.max(0)),
        i64::from(cell.f_raw.max(0)),
        i64::from(cell.b_raw.max(0)),
        i64::from(cell.m_raw.max(0)).saturating_add(cell.envelope_mass_raw(phenotype)),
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
    pub(crate) careers: career::CareerLedger,
    pub(crate) config: SimConfig,
    pub(crate) tick: Tick,
    pub(crate) world: World,
    pub(crate) cells: CellStore,
    pub(crate) bodies: Vec<PhysicsBody>,
    pub(crate) bonds: BondStore,
    /// Per-bond neural-like junction state (VIT-114; empty unless enabled).
    pub(crate) transmission_junctions: BTreeMap<BondId, JunctionState>,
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
    /// Pending directional contacts, read once per VM phase (ADR-0052).
    pub(crate) obstructions: BTreeMap<CellId, u8>,
    pub(crate) pending_attach: BTreeMap<CellId, AttachRequest>,
    pub(crate) pending_hgt: BTreeMap<CellId, PendingHgt>,
    pub(crate) reinforcements: BTreeMap<CellId, Reinforcement>,
    pub(crate) tissue: BTreeMap<CellId, TissueTrace>,
    /// Deterministic resource/attachment reservation ledger for conflict
    /// resolution and pending staged operations (ADR-0010).
    pub(crate) reservations: ReservationLedger,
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
    /// Widened global VM instruction counter (ADR-0022 long universes).
    /// The legacy `counters.vm_instructions: u64` mirror and old
    /// `Simulation::state_hash()` stay byte-identical; this field is carried
    /// by the additive v2 scheduler long-state extension and StateRootHash v2.
    pub(crate) vm_instructions_u128: u128,
    /// Per-cell scoped instruction counters (`CellId` ascending), carried by
    /// the additive v2 scheduler long-state extension and StateRootHash v2.
    pub(crate) instruction_counts: BTreeMap<CellId, u128>,
    pub(crate) initial_matter_raw: i64,
    pub(crate) initial_energy_pool_raw: i64,
    pub(crate) heat_raw: i64,
    pub(crate) external_energy_input_raw: i64,
    pub(crate) external_matter_input_raw: i64,
    pub(crate) matter_decay_sink_raw: i64,
    pub(crate) last_chemistry_report: Option<StepReport>,
    pub(crate) capture_plan: TickCapturePlan,
    pub(crate) tick_capture: TickCapture,
    pub(crate) gas_activity: crate::GasActivity,
    pub(crate) activity: BTreeMap<CellId, crate::frame::Activity>,
    /// Ephemeral derived phenotype cache (`GenomeId -> PhenotypeV1`). Not
    /// authoritative state, never hashed, persisted or RNG-consuming; rebuilt
    /// deterministically on restore.
    pub(crate) phenotype_cache: std::sync::Mutex<crate::phenotype::PhenotypeCache>,
    /// Ephemeral execution plan (not authoritative state, never hashed or
    /// persisted in snapshots).
    pub(crate) runtime: ExecutionRuntime,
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

mod abiotic;
mod career;
use career::credit;
mod actions;
mod audit;
mod circulation;
mod construction;
mod currents;
pub use currents::straits_current_at;
mod straits;
pub use straits::straits_reef;
pub(crate) use straits::valid_obstruction;
mod envelope;
mod evolution;
#[cfg(test)]
#[path = "../tests/unit/execution_plan_tests.rs"]
mod execution_plan_tests;
#[cfg(feature = "virtual-cluster")]
mod expansion;
mod lifecycle;
mod migrating_resources;
#[cfg(feature = "virtual-cluster")]
mod regional_fields;
#[cfg(feature = "virtual-cluster")]
mod regional_physics;
#[cfg(feature = "virtual-cluster")]
pub mod regions;
pub use migrating_resources::straits_nutrient_direction;
mod seasons;
pub use seasons::SeasonalPhase;
#[cfg(test)]
#[path = "../tests/unit/sensor_read_tests.rs"]
mod sensor_read_tests;
mod step;
use step::StepProbe;
pub use step::StepStage;
mod surface;
mod tissue;
pub(crate) use tissue::TissueTrace;
mod dormancy;
#[cfg(test)]
#[path = "../tests/unit/toxin_respiration.rs"]
mod toxin_respiration;
mod transmission;
#[cfg(feature = "virtual-cluster")]
pub mod virtual_cluster;
mod vm;

#[derive(Clone, Copy, Default)]
pub(crate) struct PlacementLimits {
    pub(crate) gap: Option<Vec2>,
    pub(crate) reefs: bool,
}

/// Spatial-index accelerated placement with the same geometry as the
/// linear reference. The maximum live radius bounds the broad phase.
pub(crate) fn plan_division_spawn_indexed(
    world: &World,
    bodies: &[PhysicsBody],
    body_index: &BodyIndex,
    search: DivisionSearch,
    config: &MorphogenesisConfig,
    max_body_radius: Fx,
    limits: PlacementLimits,
) -> Result<DivisionPlacement, MorphogenesisError> {
    let parent = body_index.get(bodies, search.parent_id);
    let query_radius = search.daughter_radius.saturating_add(max_body_radius);
    search.plan_with(world, parent, config, |candidate| {
        // A bud intended for a wound must cover its origin. Never redirect
        // failed repair to an unrelated free site outside the tissue.
        if limits.gap.is_some_and(|site| {
            tissue::distance_sq(world, candidate, site)
                > i128::from(search.daughter_radius.raw()).pow(2)
        }) {
            return true;
        }
        if limits.reefs
            && parent.is_some_and(|p| {
                !straits::clear(world, p.pos, world.min_image_delta(p.pos, candidate))
            })
        {
            return true;
        }
        world.any_cell_within_radius(
            candidate,
            query_radius,
            Some(search.parent_id),
            |other_id, d_sq| {
                let Some(other) = body_index.get(bodies, other_id) else {
                    return false;
                };
                if !other.alive || other.id == search.parent_id {
                    return false;
                }
                let min_r = other.radius.saturating_add(search.daughter_radius);
                let r_raw = i128::from(min_r.raw());
                r_raw > 0 && d_sq < r_raw * r_raw
            },
        )
    })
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

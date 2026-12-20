//! Conservation audit, scheduler counters, and CLI-facing summary types.

use vitagene_core::Tick;
use vitagene_metabolism::ResourceKind;

/// Number of v1 matter resources tracked in [`BalanceAudit::matter_by_resource`].
pub const MATTER_RESOURCE_COUNT: usize = ResourceKind::COUNT;

/// Deterministic scheduler counters (part of the state hash).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SimCounters {
    /// Base ticks stepped since construction (`tick` equals this value at commit).
    pub ticks_stepped: u64,
    /// Successful cell divisions (births).
    pub births: u64,
    /// Cell deaths (resource return applied).
    pub deaths: u64,
    /// Replication copy phases started successfully (`REPLICATE` validated).
    pub replication_starts: u64,
    /// `REPLICATE` intents rejected (preconditions not met / already replicating).
    pub replication_rejections: u64,
    /// Division attempts from `ReadyToDivide` cells with a validated `DIVIDE`.
    pub division_attempts: u64,
    /// Division attempts rejected (no space, low energy, cap, cell error).
    pub division_rejections: u64,
    /// Mutated offspring genomes interned.
    pub mutation_events: u64,
    /// Tick of the most recent birth, if any.
    pub last_birth_tick: Option<Tick>,
    /// Tick of the most recent death, if any.
    pub last_death_tick: Option<Tick>,
    /// Number of GeneVM cell ticks executed.
    pub vm_ticks: u64,
    /// Total GeneVM instructions executed.
    pub vm_instructions: u64,
    /// Total GeneVM faults observed (non-fatal).
    pub vm_faults: u64,
    /// Raw energy spent as VM fuel (also recorded as heat).
    pub vm_energy_spent_raw: i64,
    /// Action envelopes created from VM intents.
    pub action_envelopes: u64,
    /// Non-metabolic intents rejected (unsupported or invalid).
    pub action_rejected: u64,
    /// Raw energy spent on replication copying (recorded as heat).
    pub replication_energy_spent_raw: i64,
    /// Raw energy spent on physical division costs (recorded as heat).
    pub division_energy_spent_raw: i64,
    /// Raw energy spent on basal maintenance (recorded as heat).
    pub maintenance_paid_raw: i64,
    /// Metabolic intents applied successfully.
    pub metabolic_applied: u64,
    /// Metabolic intents rejected atomically by metabolism/validation.
    pub metabolic_rejected: u64,
    /// Duplicate metabolic intents skipped by 1q-per-reaction-per-tick dedup.
    pub metabolic_deduplicated: u64,
    /// Unsupported physical-action intents (`REINFORCE`/`DIGEST`/`PUNCTURE`).
    pub unsupported_actions: u64,
    /// Successful `MOVE` intents.
    pub moves: u64,
    /// Successful `ROTATE` intents.
    pub rotates: u64,
    /// Successful `THRUST` intents.
    pub thrusts: u64,
    /// `ATTACH` requests accepted into the mutual-intent resolver.
    pub attach_requests: u64,
    /// Bonds formed by mutual `ATTACH`.
    pub attaches: u64,
    /// Mutual `ATTACH` pairs rejected by the resolver.
    pub attach_rejections: u64,
    /// Successful one-sided `DETACH` intents.
    pub detaches: u64,
    /// Successful `TRANSFER` intents.
    pub transfers: u64,
    /// Successful `EMIT` intents.
    pub emits: u64,
    /// Accepted `RECEIVE` intents (read-only no-op after VM).
    pub receives: u64,
    /// Successful `REPAIR` intents.
    pub repairs: u64,
    /// Successful `EXCHANGE` (HGT fragment acquisition) intents.
    pub hgt_exchanges: u64,
    /// Successful `INTEGRATE` (HGT genome integration) intents.
    pub hgt_integrations: u64,
    /// Rejected `EXCHANGE`/`INTEGRATE` intents.
    pub hgt_rejections: u64,
    /// Bonds whose upkeep was successfully charged on a due tick.
    pub bond_upkeep_charged: u64,
    /// Bonds ruptured because a side could not pay upkeep.
    pub bond_upkeep_ruptures: u64,
    /// Raw energy spent on `MOVE` (recorded as heat).
    pub move_energy_spent_raw: i64,
    /// Raw energy spent on `ROTATE` (recorded as heat).
    pub rotate_energy_spent_raw: i64,
    /// Raw energy spent on `THRUST` (recorded as heat).
    pub thrust_energy_spent_raw: i64,
    /// Raw energy spent on bond creation via `ATTACH` (recorded as heat).
    pub attach_energy_spent_raw: i64,
    /// Raw energy spent on `TRANSFER` (recorded as heat).
    pub transfer_energy_spent_raw: i64,
    /// Raw energy spent on `EMIT` (recorded as heat).
    pub emit_energy_spent_raw: i64,
    /// Raw energy spent on `REPAIR` (recorded as heat).
    pub repair_energy_spent_raw: i64,
    /// Raw energy spent on `EXCHANGE`/`INTEGRATE` (recorded as heat).
    pub hgt_energy_spent_raw: i64,
    /// Raw energy spent on bond upkeep (recorded as heat).
    pub bond_upkeep_energy_spent_raw: i64,
    /// Environment/chemistry field steps executed (20 Hz cadence).
    pub chemistry_steps: u64,
    /// Metabolic ticks executed (10 Hz cadence, light accumulator + reactions).
    pub metabolism_steps: u64,
    /// Evolution phase steps executed (30 Hz cadence).
    pub evolution_steps: u64,
    /// Physics steps executed (60 Hz cadence).
    pub physics_steps: u64,
    /// Statistics samples recorded (1 Hz cadence).
    pub stats_samples: u64,
    /// Diagnostic physics dissipation sum (`PhysicsStepReport::total_heat`, raw Fx).
    /// Not part of the chemical energy audit (kinetic energy is not in `U`).
    pub physics_heat_raw: i64,
    /// Successful `PUNCTURE` actions (ruleset 2).
    pub punctures: u64,
    /// Successful `DIGEST` actions (ruleset 2).
    pub digests: u64,
    /// Successful `REINFORCE` actions (ruleset 2).
    pub reinforces: u64,
    /// Successful material toxin excretions via `EMIT TOXINS` (ruleset 2).
    pub toxin_excretions: u64,
    /// Total toxin `X` moved from cells to the Toxins field (raw Q16.16 q).
    pub toxin_excreted_raw: i64,
    /// Total damage applied to cells by local Toxins field exposure (Q16.16).
    pub toxin_damage_raw: i64,
    /// Total incoming damage absorbed by active `REINFORCE` protection (Q16.16).
    pub damage_mitigated_raw: i64,
    /// Raw energy spent on successful `PUNCTURE` actions (charged to heat).
    pub puncture_energy_spent_raw: i64,
    /// Raw energy spent on successful `DIGEST` actions (charged to heat).
    pub digest_energy_spent_raw: i64,
    /// Raw energy spent on successful `REINFORCE` actions (charged to heat).
    pub reinforce_energy_spent_raw: i64,
    /// Raw energy spent on successful toxin excretion actions (charged to heat).
    pub toxin_excretion_energy_spent_raw: i64,
    /// All contact intents rejected by marker compatibility/immune recognition.
    pub surface_compatibility_rejections: u64,
    /// `ATTACH` requests rejected by marker compatibility.
    pub attach_surface_rejections: u64,
    /// `EXCHANGE` intents rejected by marker compatibility.
    pub exchange_surface_rejections: u64,
    /// `PUNCTURE`/`DIGEST` intents rejected by immune marker recognition.
    pub immune_rejections: u64,
    /// Successful bond-mediated neural `EMIT` intents (VIT-114).
    pub transmission_emits: u64,
    /// Junction impulses enqueued into deterministic delay rings.
    pub transmission_impulses_queued: u64,
    /// Junction impulses delivered when their delay elapsed.
    pub transmission_impulses_delivered: u64,
    /// Junction impulses dropped because a delay ring was full.
    pub transmission_impulses_dropped: u64,
    /// Postsynaptic threshold firings (one per crossing junction direction).
    pub transmission_fires: u64,
    /// Applied activity-dependent junction weight updates.
    pub transmission_plasticity_updates: u64,
    /// Weight updates that increased the signed weight.
    pub transmission_plasticity_strengthened: u64,
    /// Weight updates that decreased the signed weight.
    pub transmission_plasticity_weakened: u64,
    /// Rejected neural `EMIT` intents (no bond, bad strength, no energy).
    pub transmission_rejections: u64,
    /// Raw energy spent on successful neural `EMIT` transmission costs.
    pub transmission_energy_spent_raw: i64,
    /// Junction-side maintenance charges paid.
    pub transmission_maintenance_charged: u64,
    /// Raw energy spent on junction maintenance (recorded as heat).
    pub transmission_maintenance_energy_spent_raw: i64,
    /// Raw energy spent on plasticity updates (recorded as heat).
    pub transmission_plasticity_energy_spent_raw: i64,
    /// Detritus processed by abiotic decomposition, including the fraction
    /// retained as toxin under ruleset 6 (raw Q16.16 q, VIT-113/232).
    pub decomposition_processed_raw: i64,
    /// Total thermal damage applied to cells by local Temperature exposure
    /// (Q16.16 damage units, VIT-113).
    pub thermal_damage_raw: i64,
    /// Metabolic reaction attempts deterministically deferred because the
    /// local temperature reaction gate was closed (VIT-113).
    pub metabolic_temperature_deferred: u64,
    /// Counters of successful unary mutations by `MutationKind::ALL` index
    /// (VGEN v2 observability; zero for legacy worlds without mutations).
    pub mutation_kind_counts: [u64; 9],
    /// Successful crossover-hook mutation events (VIT-111).
    pub crossover_mutations: u64,
    /// Raw energy/heat charged for genome copy fidelity at division (VIT-111).
    pub fidelity_energy_spent_raw: i64,
    /// Successful obligate conjugation/crossover events (VIT-112).
    pub conjugation_crossovers: u64,
    /// Extra raw energy/heat charged for conjugation crossover recombination
    /// (VIT-112; excludes the base `EXCHANGE`/`INTEGRATE` costs, which remain
    /// in `hgt_energy_spent_raw`).
    pub conjugation_energy_spent_raw: i64,
    /// Successful divisions with non-reset epigenome inheritance
    /// (`Symmetric`/`Asymmetric`, VIT-110).
    pub epigenome_inheritance_events: u64,
    /// Total epigenome mark loci copied/partitioned by inheritance (VIT-110).
    pub epigenome_inheritance_marks: u64,
    /// Raw energy/heat charged for epigenome mark inheritance (VIT-110).
    pub epigenome_inheritance_energy_spent_raw: i64,
    /// Successful divisions oriented by the parent's heading (VIT-110).
    pub oriented_divisions: u64,
    /// Raw energy spent building envelope thickness (VIT-87, recorded as heat).
    pub envelope_build_energy_spent_raw: i64,
    /// Raw energy paid for envelope maintenance (VIT-87, recorded as heat).
    pub envelope_maint_paid_raw: i64,
    /// Metabolic ticks where phenotype/envelope maintenance was unpaid (VIT-87).
    pub envelope_maint_unpaid_ticks: u64,
    /// Total envelope thickness degraded by unpaid maintenance in Q16.16
    /// units (VIT-87).
    pub envelope_thickness_degraded_q16: u64,
    /// Raw energy charged by `REPAIR` for wall integrity restoration (VIT-87).
    pub envelope_repair_energy_spent_raw: i64,
    /// Raw energy paid for pigment maintenance (VIT-89, recorded as heat).
    pub pigment_maint_paid_raw: i64,
    /// Metabolic ticks where pigment maintenance was unpaid (VIT-89).
    pub pigment_maint_unpaid_ticks: u64,
    /// Total photodamage applied to cells (Q16.16 damage units, VIT-89).
    pub photodamage_applied_raw: i64,
    /// Total toxin damage applied to cells (Q16.16 damage units, VIT-89).
    pub toxin_damage_applied_raw: i64,
    /// Successful/accepted `PUNCTURE` attempts (ruleset 2, VIT-89).
    pub puncture_attempts: u64,
    /// Total `PUNCTURE` damage applied to target cells (Q16.16, VIT-89).
    pub puncture_damage_applied_raw: i64,
    /// Total `DIGEST` damage applied to target cells (Q16.16, VIT-89).
    pub digest_damage_applied_raw: i64,
}

/// Axis-aligned world-space bounds of live cells including radius (raw Q16.16).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorldBounds {
    /// Minimum X extent (`min(pos.x - radius)`).
    pub min_x_raw: i32,
    /// Minimum Y extent (`min(pos.y - radius)`).
    pub min_y_raw: i32,
    /// Maximum X extent (`max(pos.x + radius)`).
    pub max_x_raw: i32,
    /// Maximum Y extent (`max(pos.y + radius)`).
    pub max_y_raw: i32,
    /// Largest cell radius observed.
    pub max_radius_raw: i32,
}

/// Exact conservation audit of the current tick.
///
/// # Matter
///
/// The v1 matter registry covers `N` (Nutrients field and cells), `F`
/// (organic fuel grid and cells), `B` (cells), `M` (cells), `D` (detritus
/// grid and cells), and `X` (Toxins field and cells). Total matter is the sum
/// over resources and buckets. The matter balance identity is
/// `matter_residual_raw = matter_total_raw + matter_decay_sink_raw -
/// matter_initial_raw - external_matter_input_raw`; zero means closed.
/// `external_matter_input_raw` is the cumulative explicit external matter
/// delta applied by audited protocol-v2 interventions.
///
/// # Energy
///
/// `energy_pool_raw = sum(cell.energy_raw) + potential_raw`, where the
/// chemical potential is computed once from the global weighted matter stock
/// `W = sum_r matter_raw[r] * potential_u_per_q[r]` as
/// `potential_raw = trunc(W / (Q_RAW / U_RAW))`. Using one aggregate potential
/// (instead of flooring each resource kind separately) keeps
/// `B`/`M`/`D` transfers rounding-neutral and lets the ledger match exact
/// transition deltas. The balance identity is:
///
/// ```text
/// initial_energy_pool_raw + external_energy_input_raw
///     - energy_pool_raw - heat_raw = energy_residual_raw
/// ```
///
/// External input is counted when photosynthesis executes
/// (`ReactionEffect::external_energy_raw`); heat accumulates reaction heat,
/// maintenance, VM fuel, replication/division costs, and death heat. Zero
/// residual means the energy ledger closes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BalanceAudit {
    /// Tick of the audit.
    pub tick: Tick,
    /// Live cell count.
    pub live_cells: u32,
    /// Aggregate matter per resource in [`ResourceKind::ALL`] order (raw q).
    pub matter_by_resource: [i64; MATTER_RESOURCE_COUNT],
    /// Matter held inside live cells (raw q).
    pub matter_cells_raw: i64,
    /// Matter in the Nutrients + Toxins world fields (raw q).
    pub matter_fields_raw: i64,
    /// Matter in scheduler organic fuel + detritus grids (raw q).
    pub matter_organic_raw: i64,
    /// Detritus grid total alone (raw q, subset of `matter_organic_raw`).
    pub matter_detritus_pool_raw: i64,
    /// Total matter across cells, fields and organic grids (raw q).
    pub matter_total_raw: i64,
    /// Initial total matter captured at tick 0 (raw q).
    pub matter_initial_raw: i64,
    /// Cumulative explicit external matter input/sink from audited v2
    /// interventions (signed raw q delta).
    pub external_matter_input_raw: i64,
    /// Cumulative chemistry decay sink on matter channels (always 0 in v1; decay on N/X is rejected).
    pub matter_decay_sink_raw: i64,
    /// `matter_total_raw + matter_decay_sink_raw - matter_initial_raw -
    /// external_matter_input_raw`.
    pub matter_residual_raw: i64,
    /// Total free energy inside live cells (raw Q16.16 energy).
    pub cell_free_energy_raw: i64,
    /// Chemical potential of all matter in the world (raw Q16.16 energy),
    /// rounded once from the global weighted matter stock.
    pub potential_raw: i64,
    /// Free energy + chemical potential.
    pub energy_pool_raw: i64,
    /// Initial energy pool captured at tick 0.
    pub initial_energy_pool_raw: i64,
    /// Cumulative external energy input (photosynthesis light quanta).
    pub external_energy_input_raw: i64,
    /// Cumulative irreversible heat sink (energy spent + reaction/death heat).
    pub heat_raw: i64,
    /// `initial_energy_pool_raw + external_energy_input_raw - energy_pool_raw - heat_raw`.
    pub energy_residual_raw: i64,
    /// True when both residuals are exactly zero.
    pub balanced: bool,
    /// Cell bounds, or `None` when the population is empty.
    pub bounds: Option<WorldBounds>,
}

/// Compact CLI/status summary for a simulation tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimSummary {
    /// Current committed tick.
    pub tick: Tick,
    /// Live cells.
    pub live_cells: u32,
    /// Successful divisions since tick 0.
    pub births: u64,
    /// Deaths since tick 0.
    pub deaths: u64,
    /// Interned genomes in the store.
    pub genomes: usize,
    /// Registered lineage nodes.
    pub lineage_nodes: usize,
    /// Active bonds.
    pub bonds: usize,
    /// Free cell energy (raw Q16.16 energy).
    pub free_energy_raw: i64,
    /// Total matter across all buckets (raw q).
    pub matter_total_raw: i64,
    /// Cumulative heat sink (raw Q16.16 energy).
    pub heat_raw: i64,
    /// Cumulative external energy input (raw Q16.16 energy).
    pub external_energy_input_raw: i64,
    /// Matter residual; zero means balanced.
    pub matter_residual_raw: i64,
    /// Energy residual; zero means balanced.
    pub energy_residual_raw: i64,
    /// True when both audit residuals are zero.
    pub balanced: bool,
    /// Bounds of live cells, if any.
    pub bounds: Option<WorldBounds>,
    /// Tick of the first/last birth, if any.
    pub last_birth_tick: Option<Tick>,
    /// Median birth depth of live cells in Q16.16 raw (from last/current metrics).
    pub median_birth_depth_raw: Option<i32>,
    /// Maximum birth depth of live cells.
    pub max_birth_depth: Option<u32>,
    /// Cumulative marker-compatibility/immune rejections.
    pub surface_compatibility_rejections: u64,
}

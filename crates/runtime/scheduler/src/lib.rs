//! Vitagene scheduler subsystem: deterministic fixed-step headless simulation.
//!
//! # Overview
//! * [`SimConfig`] collects world, field, cadence, cell, metabolism, VM,
//!   physics, morphogenesis, [`MechanicsConfig`], offspring and sampling
//!   configuration with validation and a small Genesis-like
//!   [`SimConfig::default`].
//! * [`Simulation`] owns the world, cell/genome stores, physics bodies and
//!   bonds, morphogenesis component tracker, chemistry fields, per-cell
//!   GeneVM state, RNG streams, lineage graph, analytics metrics, replay log,
//!   and conservation ledger. Tick 0 is the fully materialized initial state;
//!   the first processed tick is 1.
//! * [`Simulation::state_hash`] / [`Simulation::state_hash_hex`] produce a
//!   canonical BLAKE3-256 digest of authoritative state.
//! * [`Simulation::snapshot_frame`] builds a validated protocol v1
//!   [`vitagene_protocol::SimFrameV1`].
//! * [`Simulation::audit`] and [`Simulation::summary`] expose exact matter and
//!   energy conservation accounting plus birth/death/population counters.
//! * Scheduler mechanics resolve decoded GeneVM intents deterministically:
//!   `MOVE`/`ROTATE`/`THRUST`, mutual `ATTACH` and `DETACH` bonds with upkeep,
//!   bond-gated `TRANSFER`, `EMIT`/`RECEIVE` over the `Signal` field, `REPAIR`,
//!   and `EXCHANGE`/`INTEGRATE` HGT recorded in the lineage DAG. Energy costs
//!   are deducted from cells and recorded as heat; matter transfers preserve
//!   the exact audit.
//!
//! The crate is headless, deterministic (integer/Q16.16 only, no floats in
//! state, no `HashMap` iteration in state/output), and forbids unsafe code.
//!
//! # Cadences (defaults)
//! Base tick 60 Hz; environment/chemistry 20 Hz (every 3rd tick); perception,
//! GeneVM, action resolution and evolution 30 Hz (every 2nd tick); metabolism
//! and light accumulator 10 Hz (every 6th tick); physics 60 Hz; statistics
//! 1 Hz (every 60th tick). Basal maintenance is charged every base tick.
#![forbid(unsafe_code)]

mod actions;
mod audit;
mod capture;
mod chronicle;
pub use chronicle::{
    Chronicle as EvolutionMonitor, EvolutionChronicle, MutationFamily, ProgramChange,
};
mod config;
#[cfg(test)]
#[path = "../tests/unit/ecology_tests.rs"]
mod ecology_tests;
mod env;
mod error;
mod extinction;
pub use extinction::{ExtinctionReport, FeedingPeriod, GenomePeak, PopulationRecord};
mod founder_layout;
mod frame;
mod gas;
mod gas_report;
#[cfg(test)]
#[path = "../tests/unit/gas_transport.rs"]
mod gas_transport;
pub use config::MAX_GAS_PATCHES;
pub use gas::{
    GasActivity, GasBite, GasFailure, GasFlow, GasInventory, REACTION_PHOTOOXIDATION, ToxinUptake,
};
pub use gas_report::{GAS_TILE_SIZE, GasMonitor, GasRegion, GasReport};
pub use vitagene_world::FieldChannel as ScenarioFieldChannel;
mod hash;
pub mod host;
mod intervention;
pub mod lod;
mod phenotype;
mod replay;
mod runtime;
mod sim;
#[cfg(feature = "virtual-cluster")]
pub use sim::{regions, virtual_cluster};
pub mod snapshot_v2;
mod surface;
pub mod viewport_capture;

#[cfg(test)]
#[path = "../tests/unit/abiotic_tests.rs"]
mod abiotic_tests;
#[cfg(test)]
#[path = "../tests/unit/combat_tests.rs"]
mod combat_tests;
#[cfg(test)]
#[path = "../tests/unit/envelope_tests.rs"]
mod envelope_tests;
#[cfg(test)]
#[path = "../tests/unit/mechanics_tests.rs"]
mod mechanics_tests;
#[cfg(test)]
#[path = "../tests/unit/mutation_v2_tests.rs"]
mod mutation_v2_tests;
#[cfg(test)]
#[path = "../tests/unit/phenotype_tests.rs"]
mod phenotype_tests;
#[cfg(test)]
#[path = "../tests/unit/replay_tests.rs"]
mod replay_tests;
#[cfg(test)]
#[path = "../tests/unit/signaling_tests.rs"]
mod signaling_tests;
#[cfg(test)]
#[path = "../tests/unit/snapshot_v2_tests.rs"]
mod snapshot_v2_tests;
#[cfg(test)]
#[path = "../tests/unit/surface_tests.rs"]
mod surface_tests;
#[cfg(test)]
#[path = "../tests/unit/tests.rs"]
mod tests;
#[cfg(test)]
#[path = "../tests/unit/transmission_tests.rs"]
mod transmission_tests;
#[cfg(test)]
#[path = "../tests/unit/vfx_capture_tests.rs"]
mod vfx_capture_tests;
#[cfg(test)]
#[path = "../tests/unit/vfx_events_tests.rs"]
mod vfx_events_tests;
#[cfg(test)]
#[path = "../tests/unit/viewport_capture_tests.rs"]
mod viewport_capture_tests;
#[cfg(test)]
#[path = "../tests/unit/vit89_tests.rs"]
mod vit89_tests;
#[cfg(test)]
#[path = "../tests/unit/vit_110_tests.rs"]
mod vit_110_tests;
#[cfg(test)]
#[path = "../tests/unit/vit_112_tests.rs"]
mod vit_112_tests;
#[cfg(test)]
#[path = "../tests/unit/vit_29_tests.rs"]
mod vit_29_tests;

pub use actions::{
    ActionConflictClass, ActionEnvelope, ActionTarget, MetabolicKey, PRIORITY_ABSORB,
    PRIORITY_CONVERT, PRIORITY_DIVIDE, PRIORITY_REPAIR, PRIORITY_REPLICATE, PRIORITY_SYNTHESIZE,
    Reservation, ReservationError, ReservationKey, ReservationKind, ReservationLedger,
    ReservationRequest, action_conflict_class, action_target, encode_envelope, encode_intent,
    intent_priority, is_metabolic_intent, metabolic_key, order_action_envelopes,
};
pub use audit::{BalanceAudit, MATTER_RESOURCE_COUNT, SimCounters, SimSummary, WorldBounds};
pub use capture::{
    CapturedActivation, CapturedCompatibilityRejection, CapturedConjugation, CapturedContact,
    CapturedDamage, CapturedDeath, CapturedDivision, CapturedExcretion, CapturedMemoryDelta,
    CapturedRegisterDelta, CapturedReinforcement, CapturedSignalEmit, CapturedToxinDamage,
    CapturedTraceEntry, CapturedTransfer, CapturedTransmission, CapturedTransmissionFire,
    CapturedTransmissionPlasticity, DamageKind, TickCapture, TickCapturePlan,
};
pub use config::{
    AbioticConfig, CadenceConfig, CombatConfig, ConjugationConfig,
    DEFAULT_CONJUGATION_CROSSOVER_COST_RAW, DEFAULT_DECOMPOSITION_RATE_Q16_RAW,
    DEFAULT_DIVISION_CHILD_SHARE_Q16, DEFAULT_EMIT_BASE_COST_RAW, DEFAULT_EMIT_MAX_STRENGTH_RAW,
    DEFAULT_EMIT_PER_STRENGTH_COST_RAW, DEFAULT_EPIGENOME_INHERITANCE_COST_PER_MARK_RAW,
    DEFAULT_HGT_CONTACT_FACTOR_RAW, DEFAULT_HGT_EXCHANGE_COST_RAW, DEFAULT_HGT_INTEGRATE_COST_RAW,
    DEFAULT_INITIAL_CELLS, DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16, DEFAULT_LIGHT_RAW,
    DEFAULT_MAX_CELLS, DEFAULT_MOVE_BASE_COST_RAW, DEFAULT_MOVE_MAX_DISTANCE_RAW,
    DEFAULT_MOVE_PER_UNIT_COST_RAW, DEFAULT_NUTRIENTS_RAW, DEFAULT_PARTNER_SEARCH_RADIUS_RAW,
    DEFAULT_REINFORCE_BASE_COST_RAW, DEFAULT_REINFORCE_DURATION_TICKS,
    DEFAULT_REINFORCE_MAX_AMOUNT_RAW, DEFAULT_REINFORCE_PER_AMOUNT_COST_RAW,
    DEFAULT_ROTATE_COST_RAW, DEFAULT_SPACING_RAW, DEFAULT_SURFACE_MIN_SIMILARITY_RAW,
    DEFAULT_SURFACE_SENSOR_RADIUS_RAW, DEFAULT_TEMPERATURE_MAINTENANCE_SLOPE_RAW,
    DEFAULT_TEMPERATURE_REACTION_MIN_FACTOR_RAW, DEFAULT_TEMPERATURE_REFERENCE_RAW,
    DEFAULT_TEMPERATURE_SAFE_MAX_RAW, DEFAULT_TEMPERATURE_SAFE_MIN_RAW,
    DEFAULT_THERMAL_DAMAGE_PER_SPAN_RAW, DEFAULT_THRUST_BASE_COST_RAW,
    DEFAULT_THRUST_MAX_FORCE_RAW, DEFAULT_THRUST_PER_FORCE_COST_RAW,
    DEFAULT_TOXIN_DAMAGE_PER_Q_TICK_RAW, DEFAULT_TOXIN_EXCRETION_BASE_COST_RAW,
    DEFAULT_TOXIN_EXCRETION_MAX_RAW, DEFAULT_TOXIN_EXCRETION_PER_Q_COST_RAW,
    DEFAULT_TRANSFER_COST_RAW, DEFAULT_WORLD_CELLS, DESKTOP_LIVING_INITIAL_CELLS,
    DESKTOP_LIVING_MAX_CELLS, DESKTOP_LIVING_MUTATION_RATE_PPM, DESKTOP_LIVING_WORLD_CELLS,
    DifferentiationConfig, EVOLUTION_TICK_HZ, HEADING_FULL_TURN_RAW, LIGHT_FULL_RAW, LightAxis,
    LightCycle, LightGradient, MechanicsConfig, NUTRIENT_PATCH_STREAM, NutrientPatchPattern,
    Ruleset, SimConfig, SimConfigError, TEMPERATURE_PATCH_STREAM, TOXIN_EXCRETION_CHANNEL,
    TOXIN_PATCH_STREAM, TemperatureConfig, TemperatureCycle, TemperaturePatchPattern,
    ToxinPatchPattern, light_gradient_raw_at, nutrient_patch_centers, temperature_patch_centers,
    toxin_patch_centers,
};
pub use env::{WorldEnv, field_cell_coords, sample_local_light_raw};
pub use error::SimError;
pub use founder_layout::{FounderPosition, four_shoals};
pub use host::{
    CAP_ALL, CAP_INTERVENTION, CAP_INTERVENTION_EXECUTE, CAP_INTERVENTION_EXECUTE_EDIT_ENVIRONMENT,
    CAP_INTERVENTION_EXECUTE_INJECT_GENOME, CAP_INTERVENTION_EXECUTE_REPLACE_GENOME,
    CAP_INTERVENTION_PROPOSE, CAP_INTERVENTION_WILDCARD, CancelToken, DEFAULT_MAX_BREAKPOINTS,
    DEFAULT_MAX_PENDING_JOBS, DEFAULT_MAX_PENDING_REQUESTS, DEFAULT_MAX_REQUESTS_PER_WINDOW,
    DEFAULT_MAX_TRACE_RING_BYTES, DEFAULT_MAX_TRACE_SUBSCRIPTIONS, DEFAULT_QUERY_WORK_BUDGET,
    DEFAULT_RATE_LIMIT_WINDOW_MS, DEFAULT_SAVE_RESTORE_WORK_BUDGET, DEFAULT_STEP_TICK_BUDGET,
    G0_PHOTOTROPH_ASM, HOST_BRANCH_ID, HOST_WORLD_EPOCH, HOST_WORLD_ID, HostLimits,
    QUOTA_SCOPE_ACTOR_PREFIX, QUOTA_UNIT_REQUEST_COUNT, SimHost, TrustedUiContext,
    default_genesis_simulation, desktop_living_simulation, spawn_desktop_living,
    spawn_desktop_living_with_repository,
};
pub use phenotype::{
    CachedPhenotype, PhenotypeCache, PhenotypeCacheStats, phenotype_rgb8, visual_phenotype,
    visual_phenotype_for_genome,
};
pub use replay::{
    ReplayCompatibilityCheck, ReplayEngineError, ReplayRunOptions, ReplayRunOutcome,
    apply_replay_input, compatibility_from_manifest, compatibility_from_snapshot,
    ruleset_hash_for_config, run_replay, runtime_replay_compatibility,
    validate_replay_compatibility,
};
pub use runtime::ExecutionRuntime;
#[cfg(feature = "phase-timings")]
pub use sim::StepStage;
pub use sim::{
    FOUNDER_LINEAGE_ID, PENDING_METABOLIC_LIMIT, SeasonalPhase, Simulation, build_field_inputs,
    cell_mass, cell_radius, founder_positions, straits_current_at, straits_nutrient_direction,
    straits_reef,
};

/// Compatibility wrapper for bare-world sampling, without kin or bond inputs.
#[deprecated(
    note = "use Simulation::sense_inputs for live cells or build_field_inputs for a bare World"
)]
pub fn build_sense_inputs(
    world: &vitagene_world::World,
    cell: &vitagene_cell::Cell,
    tick: vitagene_core::Tick,
) -> vitagene_genevm::SenseInputs {
    build_field_inputs(world, cell, tick)
}
pub use surface::{
    CompatibilityAction, KinProfile, SURFACE_SIMILARITY_ONE_RAW, SurfaceMarkers, marker_fingerprint,
};
pub use vitagene_cell::PhenotypeMechanicsConfig;
pub use vitagene_evolution::DEFAULT_KIN_MUTATION_PROBABILITY_PPM;

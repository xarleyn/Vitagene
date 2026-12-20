//! Canonical deterministic run manifest for headless simulations.
//!
//! All fields except the optional trailing `runtime` object are deterministic:
//! they depend only on the CLI arguments, scenario file, genome source and the
//! authoritative simulation state. Nested struct serialization order is fixed
//! and no `HashMap` iteration is used, so repeated runs with the same inputs
//! produce byte-identical JSON (and with `--no-timing` the whole document is
//! byte-identical).

use serde::Serialize;
use vitagene_core::Pcg32;
use vitagene_genome::ISA_VERSION;
use vitagene_protocol::V1_SCHEMA_VERSION;
use vitagene_scheduler::{
    BalanceAudit, DEFAULT_KIN_MUTATION_PROBABILITY_PPM, DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16,
    LightAxis, SimConfig, SimCounters, SimSummary, Simulation,
};
use vitagene_world::FieldChannel;

/// Schema identifier of the headless run manifest.
pub const MANIFEST_SCHEMA: &str = "vitagene.run-manifest";
/// Version of the run manifest layout.
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;

/// Metadata supplied by the CLI runner to build a manifest.
pub struct ManifestMeta<'a> {
    /// Absent only for explicit legacy exports.
    pub genesis_binding_v1: Option<String>,
    /// Scenario name (`default` when no scenario file was used).
    pub scenario_name: &'a str,
    /// Scenario file path as given on the CLI, if any.
    pub scenario_path: Option<&'a str>,
    /// Scenario description, if provided.
    pub description: Option<&'a str>,
    /// Scenario JSON schema version (1 when omitted/default).
    pub scenario_schema_version: u32,
    /// Planned seed series from scenario metadata (possibly empty).
    pub seeds_planned: &'a [u64],
    /// Requested number of ticks to simulate (after CLI overrides).
    pub ticks: u64,
    /// Summary print cadence in ticks (metadata only).
    pub summary_every: u64,
    /// Ordered tick-zero roster, including extinct founders and repeated slots.
    pub founders: Vec<GenomeRefInfo>,
    /// Tick-zero founder positions in CellId order (raw Q16.16 world units).
    pub founder_positions: &'a [vitagene_core::Vec2],
}

/// Full deterministic run manifest plus optional runtime block.
#[derive(Debug, Clone, Serialize)]
pub struct RunManifest {
    /// Fixed schema identifier.
    pub schema: &'static str,
    /// Manifest schema version.
    pub schema_version: u32,
    /// Engine and format version identifiers.
    pub engine: EngineInfo,
    /// Scenario name and metadata.
    pub scenario: ScenarioInfo,
    /// Master RNG seed actually used.
    pub seed: u64,
    /// Requested ticks executed by the run.
    pub ticks: u64,
    /// Effective world/field/chemistry configuration summary.
    pub world: WorldInfo,
    /// Founder genome reference and BLAKE3 digests.
    pub genomes: Vec<GenomeRefInfo>,
    /// Final simulation summary.
    pub final_summary: FinalSummaryInfo,
    /// Full conservation audit.
    pub audit: AuditInfo,
    /// Deterministic scheduler counters.
    pub counters: CountersInfo,
    /// Replay journal summary and cursor.
    pub replay: ReplayInfo,
    /// Canonical BLAKE3-256 state hash (hex).
    pub state_hash: String,
    /// Historical genesis record digest. Early records use local genome IDs.
    pub genesis_digest: String,
    /// BLAKE3 of the canonical configuration, first founder and genesis record.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub genesis_binding_v1: Option<String>,
    /// Non-deterministic runtime information (omitted with `--no-timing`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime: Option<RuntimeInfo>,
}

/// Engine/version identifiers embedded in the manifest.
#[derive(Debug, Clone, Serialize)]
pub struct EngineInfo {
    /// CLI binary name.
    pub name: &'static str,
    /// CLI crate version.
    pub version: &'static str,
    /// Vitagene genome ISA version (v1 = 45 opcodes).
    pub isa_version: u16,
    /// Canonical genome format version (VGEN format 1).
    pub genome_format_version: u16,
    pub ruleset_version: u32,
    /// Simulation protocol schema version (v1).
    pub protocol_schema_version: u16,
    /// Protocol name.
    pub sim_protocol: &'static str,
    /// State hash algorithm.
    pub state_hash_algorithm: &'static str,
    /// Deterministic RNG algorithm.
    pub rng_algorithm: &'static str,
    /// Deterministic RNG derivation version.
    pub rng_version: u32,
}

/// Scenario identity and planned-seed metadata.
#[derive(Debug, Clone, Serialize)]
pub struct ScenarioInfo {
    /// Scenario name.
    pub name: String,
    /// Scenario JSON schema version (`1` when the field is omitted).
    pub schema_version: u32,
    /// Scenario JSON path as passed on the CLI (never includes runtime time).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Optional free-form scenario description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Planned seed series from scenario metadata.
    pub seeds_planned: Vec<u64>,
    /// Summary print cadence in ticks.
    pub summary_every: u64,
}

/// Geometry and field configuration summary.
#[derive(Debug, Clone, Serialize)]
pub struct WorldInfo {
    /// Field grid width in cells.
    pub width_cells: u32,
    /// Field grid height in cells.
    pub height_cells: u32,
    /// Field cell size in world units (Q16.16 raw).
    pub cell_size_q16: i32,
    /// Field chunk side length in cells.
    pub chunk_size: u32,
    /// Spatial index bucket size (Q16.16 raw).
    pub spatial_cell_size_q16: i32,
    /// Boundary topology (`toroidal` or `walled`).
    pub boundary: &'static str,
    /// Founder cell count.
    pub initial_cells: u32,
    /// Live-cell cap.
    pub max_cells: u32,
    /// Founder spacing in world units (Q16.16 raw).
    pub initial_spacing_q16: i32,
    /// Light field configuration.
    pub light: LightInfo,
    /// Nutrient field configuration.
    pub nutrients: NutrientInfo,
    /// Initial uniform toxin field (raw Q16.16 q).
    pub toxins_q16: i32,
    /// Initial uniform temperature field (raw Q16.16).
    pub temperature_q16: i32,
    /// Initial local organic fuel per field cell (raw Q16.16 q).
    pub initial_fuel_raw_per_cell: i64,
    /// Initial local organic detritus per field cell (raw Q16.16 q).
    pub initial_detritus_raw_per_cell: i64,
    /// Tick-zero founder positions in roster/CellId order (raw Q16.16).
    pub founder_positions_q16: Vec<FounderPositionInfo>,
    /// VIT-113 abiotic configuration summary.
    pub abiotic: AbioticInfo,
    /// Chemistry diffusion/decay/advection summary.
    pub chemistry: ChemistryInfo,
    /// Subsystem cadences in Hz.
    pub cadence: CadenceInfo,
    /// Offspring mutation configuration.
    pub mutation: MutationInfo,
    /// Non-default kin-recognition configuration (omitted at legacy defaults).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kin: Option<KinInfo>,
}

/// Light field configuration summary.
#[derive(Debug, Clone, Serialize)]
pub struct LightInfo {
    /// Uniform base light (raw Q16.16).
    pub uniform_q16: i32,
    /// Legacy per-column gradient per cell (raw Q16.16).
    pub gradient_per_cell_q16: i32,
    /// Optional linear gradient.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gradient: Option<LightGradientInfo>,
    /// Optional periodic light cycle.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cycle: Option<LightCycleInfo>,
}

/// Linear light gradient summary.
#[derive(Debug, Clone, Serialize)]
pub struct LightGradientInfo {
    /// Light at coordinate 0 (raw Q16.16).
    pub min_q16: i32,
    /// Light at last coordinate along `axis` (raw Q16.16).
    pub max_q16: i32,
    /// Axis (`x` or `y`).
    pub axis: &'static str,
}

/// Periodic light schedule summary.
#[derive(Debug, Clone, Serialize)]
pub struct LightCycleInfo {
    /// Period in base ticks.
    pub period_ticks: u64,
    /// Bright ticks at start of period.
    pub on_ticks: u64,
    /// Bright level (raw Q16.16).
    pub on_level_q16: i32,
    /// Dark level (raw Q16.16).
    pub off_level_q16: i32,
}

/// Nutrient field configuration summary.
#[derive(Debug, Clone, Serialize)]
pub struct NutrientInfo {
    /// Uniform base nutrients (raw Q16.16 q).
    pub uniform_q16: i32,
    /// Optional deterministic nutrient patches.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub patches: Option<NutrientPatchInfo>,
}

/// Nutrient patch pattern summary.
#[derive(Debug, Clone, Serialize)]
pub struct NutrientPatchInfo {
    /// Placement seed.
    pub seed: u64,
    /// Number of patches.
    pub count: u32,
    /// Patch radius in field cells.
    pub radius: u32,
    /// Inside-patch level (raw Q16.16 q).
    pub inside_q16: i32,
    /// Background level (raw Q16.16 q).
    pub outside_q16: i32,
}

/// Founder initial position (raw Q16.16 world units).
#[derive(Debug, Clone, Serialize)]
pub struct FounderPositionInfo {
    pub x_q16: i32,
    pub y_q16: i32,
}

/// Generic deterministic patch summary for toxin/temperature fields.
#[derive(Debug, Clone, Serialize)]
pub struct FieldPatchInfo {
    pub seed: u64,
    pub count: u32,
    pub radius: u32,
    pub inside_q16: i32,
    pub outside_q16: i32,
}

/// Periodic temperature cycle summary.
#[derive(Debug, Clone, Serialize)]
pub struct TemperatureCycleInfo {
    pub period_ticks: u64,
    pub high_ticks: u64,
    pub high_level_q16: i32,
    pub low_level_q16: i32,
}

/// Temperature-response configuration summary.
#[derive(Debug, Clone, Serialize)]
pub struct TemperatureConfigInfo {
    pub reference_q16: i32,
    pub safe_min_q16: i32,
    pub safe_max_q16: i32,
    pub reaction_min_factor_q16: i32,
    pub maintenance_slope_q16: i32,
    pub thermal_damage_per_span_raw: i32,
}

/// VIT-113 abiotic environment summary.
#[derive(Debug, Clone, Serialize)]
pub struct AbioticInfo {
    pub decomposition_rate_q16: i32,
    pub oxygen_q16: i32,
    pub carbon_dioxide_q16: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oxygen_patches: Option<FieldPatchInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub carbon_dioxide_patches: Option<FieldPatchInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub toxin_patches: Option<FieldPatchInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature_patches: Option<FieldPatchInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature_cycle: Option<TemperatureCycleInfo>,
    pub temperature: TemperatureConfigInfo,
}

/// Chemistry diffusion/decay/advection summary in `FieldChannel::ALL` order.
#[derive(Debug, Clone, Serialize)]
pub struct ChemistryInfo {
    /// Diffusion rates in raw Q16.16 per field channel.
    pub diffusion_rates_q16: Vec<i32>,
    /// Decay rates in raw Q16.16 per field channel.
    pub decay_rates_q16: Vec<i32>,
    /// Advection strength in raw Q16.16.
    pub advection_strength_q16: i32,
}

/// Cadence summary in Hz.
#[derive(Debug, Clone, Serialize)]
pub struct CadenceInfo {
    /// Base simulation rate.
    pub base_hz: u32,
    /// Environment/chemistry rate.
    pub environment_hz: u32,
    /// Perception rate.
    pub perception_hz: u32,
    /// GeneVM rate.
    pub genevm_hz: u32,
    /// Metabolism rate.
    pub metabolism_hz: u32,
    /// Physics rate.
    pub physics_hz: u32,
    /// Evolution rate.
    pub evolution_hz: u32,
    /// Statistics rate.
    pub statistics_hz: u32,
}

/// Offspring mutation summary.
#[derive(Debug, Clone, Serialize)]
pub struct MutationInfo {
    /// Whether mutation is enabled.
    pub enabled: bool,
    /// Mutation probability in ppm.
    pub rate_ppm: u32,
}

/// Effective kin-recognition configuration summary.
///
/// The manifest omits this object when both fields equal the legacy defaults
/// (`32_768` and `5_000`), so default manifests stay byte-identical.
#[derive(Debug, Clone, Serialize)]
pub struct KinInfo {
    /// Relatedness threshold (`r >= threshold` means kin), Q16.16.
    pub relatedness_threshold_q16: i32,
    /// `KIN1` mutation retarget probability per division, ppm.
    pub mutation_probability_ppm: u32,
}

/// Founder genome reference.
#[derive(Debug, Clone, Serialize)]
pub struct GenomeRefInfo {
    /// Role in the run (`founder`).
    pub role: &'static str,
    /// Resolved path printed by the CLI.
    pub path: String,
    /// BLAKE3 digest of the assembly source bytes (hex).
    pub source_blake3: String,
    /// BLAKE3 digest of the canonical VGEN bytes interned in the store (hex).
    pub canonical_blake3: String,
    /// Total assembled instruction count.
    pub instructions: usize,
    /// Gene count.
    pub genes: usize,
}

/// Optional cell bounds summary.
#[derive(Debug, Clone, Serialize)]
pub struct BoundsInfo {
    /// Minimum X extent including radius (raw Q16.16).
    pub min_x_raw: i32,
    /// Minimum Y extent including radius (raw Q16.16).
    pub min_y_raw: i32,
    /// Maximum X extent including radius (raw Q16.16).
    pub max_x_raw: i32,
    /// Maximum Y extent including radius (raw Q16.16).
    pub max_y_raw: i32,
    /// Maximum live cell radius (raw Q16.16).
    pub max_radius_raw: i32,
}

/// Final summary block.
#[derive(Debug, Clone, Serialize)]
pub struct FinalSummaryInfo {
    /// Final committed tick.
    pub tick: u64,
    /// Live cells.
    pub live_cells: u32,
    /// Successful divisions.
    pub births: u64,
    /// Deaths.
    pub deaths: u64,
    /// Interned genomes.
    pub genomes: usize,
    /// Registered lineage nodes.
    pub lineage_nodes: usize,
    /// Active bonds.
    pub bonds: usize,
    /// Free cell energy (raw Q16.16).
    pub free_energy_raw: i64,
    /// Total matter (raw q).
    pub matter_total_raw: i64,
    /// Cumulative heat (raw Q16.16).
    pub heat_raw: i64,
    /// Cumulative external energy input (raw Q16.16).
    pub external_energy_input_raw: i64,
    /// Matter residual (raw q).
    pub matter_residual_raw: i64,
    /// Energy residual (raw Q16.16).
    pub energy_residual_raw: i64,
    /// True when both residuals are zero.
    pub balanced: bool,
    /// Last birth tick.
    pub last_birth_tick: Option<u64>,
    /// Median birth depth (raw Q16.16).
    pub median_birth_depth_raw: Option<i32>,
    /// Maximum birth depth.
    pub max_birth_depth: Option<u32>,
    /// Live-cell bounds.
    pub bounds: Option<BoundsInfo>,
}

/// Full conservation audit block.
#[derive(Debug, Clone, Serialize)]
pub struct AuditInfo {
    /// Audit tick.
    pub tick: u64,
    /// Live cells.
    pub live_cells: u32,
    /// Matter per resource in `ResourceKind::ALL` order (raw q).
    pub matter_by_resource: Vec<i64>,
    /// Matter in live cells (raw q).
    pub matter_cells_raw: i64,
    /// Matter in world fields (raw q).
    pub matter_fields_raw: i64,
    /// Matter in scheduler organic grids (raw q).
    pub matter_organic_raw: i64,
    /// Detritus grid total alone (raw q).
    pub matter_detritus_pool_raw: i64,
    /// Total matter (raw q).
    pub matter_total_raw: i64,
    /// Initial total matter (raw q).
    pub matter_initial_raw: i64,
    /// Cumulative matter decay sink (raw q).
    pub matter_decay_sink_raw: i64,
    /// Matter residual (raw q).
    pub matter_residual_raw: i64,
    /// Free energy in live cells (raw Q16.16).
    pub cell_free_energy_raw: i64,
    /// Chemical potential of matter (raw Q16.16).
    pub potential_raw: i64,
    /// Free energy + potential (raw Q16.16).
    pub energy_pool_raw: i64,
    /// Initial energy pool (raw Q16.16).
    pub initial_energy_pool_raw: i64,
    /// Cumulative external energy input (raw Q16.16).
    pub external_energy_input_raw: i64,
    /// Cumulative irreversible heat sink (raw Q16.16).
    pub heat_raw: i64,
    /// Energy residual (raw Q16.16).
    pub energy_residual_raw: i64,
    /// True when both residuals are exactly zero.
    pub balanced: bool,
}

/// Deterministic scheduler counters block.
#[derive(Debug, Clone, Serialize)]
pub struct CountersInfo {
    /// Base ticks stepped.
    pub ticks_stepped: u64,
    /// Births.
    pub births: u64,
    /// Deaths.
    pub deaths: u64,
    /// Replication starts.
    pub replication_starts: u64,
    /// Replication rejections.
    pub replication_rejections: u64,
    /// Division attempts.
    pub division_attempts: u64,
    /// Division rejections.
    pub division_rejections: u64,
    /// Mutation events.
    pub mutation_events: u64,
    /// Last birth tick.
    pub last_birth_tick: Option<u64>,
    /// Last death tick.
    pub last_death_tick: Option<u64>,
    /// GeneVM cell ticks.
    pub vm_ticks: u64,
    /// GeneVM instructions executed.
    pub vm_instructions: u64,
    /// GeneVM faults.
    pub vm_faults: u64,
    /// VM fuel spent (raw Q16.16).
    pub vm_energy_spent_raw: i64,
    /// Action envelopes.
    pub action_envelopes: u64,
    /// Rejected non-metabolic actions.
    pub action_rejected: u64,
    /// Replication energy spent (raw Q16.16).
    pub replication_energy_spent_raw: i64,
    /// Division energy spent (raw Q16.16).
    pub division_energy_spent_raw: i64,
    /// Maintenance paid (raw Q16.16).
    pub maintenance_paid_raw: i64,
    /// Metabolic intents applied.
    pub metabolic_applied: u64,
    /// Metabolic intents rejected.
    pub metabolic_rejected: u64,
    /// Metabolic intents deduplicated.
    pub metabolic_deduplicated: u64,
    /// Unsupported physical actions.
    pub unsupported_actions: u64,
    /// Chemistry steps.
    pub chemistry_steps: u64,
    /// Metabolic ticks.
    pub metabolism_steps: u64,
    /// Evolution phase steps.
    pub evolution_steps: u64,
    /// Physics steps.
    pub physics_steps: u64,
    /// Statistics samples.
    pub stats_samples: u64,
    /// Diagnostic physics heat (raw Fx).
    pub physics_heat_raw: i64,
}

/// Replay journal summary and cursor block.
#[derive(Debug, Clone, Serialize)]
pub struct ReplayInfo {
    /// Total records (sealed + active).
    pub total_records: u64,
    /// Sealed segment count.
    pub sealed_segments: u64,
    /// Active (unsealed) record count.
    pub active_records: u64,
    /// Raw bytes in sealed segments.
    pub sealed_bytes: u64,
    /// Raw bytes in active segment.
    pub active_bytes: u64,
    /// Replay cursor position.
    pub cursor: u64,
    /// Next sequence number.
    pub next_seq: u64,
    /// First record sequence.
    pub first_seq: Option<u64>,
    /// Last record sequence.
    pub last_seq: Option<u64>,
    /// First record tick.
    pub first_tick: Option<u64>,
    /// Last record tick.
    pub last_tick: Option<u64>,
}

/// Non-deterministic runtime block (kept last and optional).
#[derive(Debug, Clone, Serialize)]
pub struct RuntimeInfo {
    /// Wall-clock elapsed time in whole milliseconds.
    pub elapsed_ms: u64,
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn axis_name(axis: LightAxis) -> &'static str {
    match axis {
        LightAxis::X => "x",
        LightAxis::Y => "y",
    }
}

fn bounds_info(bounds: Option<vitagene_scheduler::WorldBounds>) -> Option<BoundsInfo> {
    bounds.map(|bounds| BoundsInfo {
        min_x_raw: bounds.min_x_raw,
        min_y_raw: bounds.min_y_raw,
        max_x_raw: bounds.max_x_raw,
        max_y_raw: bounds.max_y_raw,
        max_radius_raw: bounds.max_radius_raw,
    })
}

/// Builds the canonical manifest from the finished simulation and CLI metadata.
pub fn build_run_manifest(
    sim: &Simulation,
    meta: &ManifestMeta<'_>,
    runtime: Option<RuntimeInfo>,
) -> RunManifest {
    let config = sim.config();
    let summary = sim.summary();
    let audit = sim.audit();
    let counters = sim.counters();
    let replay = sim.replay_log().summary();
    let replay_log = sim.replay_log();
    RunManifest {
        schema: MANIFEST_SCHEMA,
        schema_version: MANIFEST_SCHEMA_VERSION,
        engine: EngineInfo {
            name: "vitagene-headless",
            version: env!("CARGO_PKG_VERSION"),
            isa_version: ISA_VERSION,
            genome_format_version: 1,
            ruleset_version: config.ruleset as u32,
            protocol_schema_version: V1_SCHEMA_VERSION,
            sim_protocol: "sim-protocol-v1",
            state_hash_algorithm: "blake3-256",
            rng_algorithm: Pcg32::ALGORITHM,
            rng_version: Pcg32::VERSION,
        },
        scenario: ScenarioInfo {
            name: meta.scenario_name.to_owned(),
            schema_version: meta.scenario_schema_version,
            path: meta.scenario_path.map(str::to_owned),
            description: meta.description.map(str::to_owned),
            seeds_planned: meta.seeds_planned.to_vec(),
            summary_every: meta.summary_every,
        },
        seed: config.seed,
        ticks: meta.ticks,
        world: world_info(config, meta.founder_positions),
        genomes: meta.founders.clone(),
        final_summary: final_summary_info(&summary),
        audit: audit_info(&audit),
        counters: counters_info(counters),
        replay: ReplayInfo {
            total_records: replay.total_records,
            sealed_segments: replay.sealed_segments,
            active_records: replay.active_records,
            sealed_bytes: replay.sealed_bytes,
            active_bytes: replay.active_bytes,
            cursor: replay.cursor,
            next_seq: replay_log.next_seq(),
            first_seq: replay.first_seq,
            last_seq: replay.last_seq,
            first_tick: replay.first_tick.map(|tick| tick.get()),
            last_tick: replay.last_tick.map(|tick| tick.get()),
        },
        state_hash: sim.state_hash_hex(),
        genesis_digest: sim.genesis_digest_hex(),
        genesis_binding_v1: meta.genesis_binding_v1.clone(),
        runtime,
    }
}

fn world_info(config: &SimConfig, founder_positions: &[vitagene_core::Vec2]) -> WorldInfo {
    WorldInfo {
        width_cells: config.world.width_cells,
        height_cells: config.world.height_cells,
        cell_size_q16: config.world.cell_size.raw(),
        chunk_size: config.world.chunk_size,
        spatial_cell_size_q16: config.world.spatial_cell_size.raw(),
        boundary: if config.world.boundary.is_toroidal() {
            "toroidal"
        } else {
            "walled"
        },
        initial_cells: config.initial_cells,
        max_cells: config.max_cells,
        initial_spacing_q16: config.initial_spacing.raw(),
        light: LightInfo {
            uniform_q16: config.light_uniform_raw,
            gradient_per_cell_q16: config.light_gradient_raw_per_cell,
            gradient: config.light_gradient.map(|gradient| LightGradientInfo {
                min_q16: gradient.min_raw,
                max_q16: gradient.max_raw,
                axis: axis_name(gradient.axis),
            }),
            cycle: config.light_cycle.map(|cycle| LightCycleInfo {
                period_ticks: cycle.period_ticks,
                on_ticks: cycle.on_ticks,
                on_level_q16: cycle.on_level_raw,
                off_level_q16: cycle.off_level_raw,
            }),
        },
        nutrients: NutrientInfo {
            uniform_q16: config.nutrients_uniform_raw,
            patches: config.nutrient_patches.map(|patches| NutrientPatchInfo {
                seed: patches.seed,
                count: patches.count,
                radius: patches.radius,
                inside_q16: patches.inside_raw,
                outside_q16: patches.outside_raw,
            }),
        },
        toxins_q16: config.toxins_uniform_raw,
        temperature_q16: config.temperature_uniform_raw,
        initial_fuel_raw_per_cell: config.initial_fuel_raw_per_cell,
        initial_detritus_raw_per_cell: config.initial_detritus_raw_per_cell,
        founder_positions_q16: founder_positions
            .iter()
            .map(|position| FounderPositionInfo {
                x_q16: position.x.raw(),
                y_q16: position.y.raw(),
            })
            .collect(),
        abiotic: AbioticInfo {
            decomposition_rate_q16: config.abiotic.decomposition_rate_q16.raw(),
            oxygen_q16: config.abiotic.oxygen_uniform_raw,
            carbon_dioxide_q16: config.abiotic.carbon_dioxide_uniform_raw,
            oxygen_patches: config.abiotic.oxygen_patches.map(|p| FieldPatchInfo {
                seed: p.seed,
                count: p.count,
                radius: p.radius,
                inside_q16: p.inside_raw,
                outside_q16: p.outside_raw,
            }),
            carbon_dioxide_patches: config
                .abiotic
                .carbon_dioxide_patches
                .map(|p| FieldPatchInfo {
                    seed: p.seed,
                    count: p.count,
                    radius: p.radius,
                    inside_q16: p.inside_raw,
                    outside_q16: p.outside_raw,
                }),
            toxin_patches: config.abiotic.toxin_patches.map(|p| FieldPatchInfo {
                seed: p.seed,
                count: p.count,
                radius: p.radius,
                inside_q16: p.inside_raw,
                outside_q16: p.outside_raw,
            }),
            temperature_patches: config.abiotic.temperature_patches.map(|p| FieldPatchInfo {
                seed: p.seed,
                count: p.count,
                radius: p.radius,
                inside_q16: p.inside_raw,
                outside_q16: p.outside_raw,
            }),
            temperature_cycle: config
                .abiotic
                .temperature_cycle
                .map(|c| TemperatureCycleInfo {
                    period_ticks: c.period_ticks,
                    high_ticks: c.high_ticks,
                    high_level_q16: c.high_level_raw,
                    low_level_q16: c.low_level_raw,
                }),
            temperature: TemperatureConfigInfo {
                reference_q16: config.abiotic.temperature.reference_raw,
                safe_min_q16: config.abiotic.temperature.safe_min_raw,
                safe_max_q16: config.abiotic.temperature.safe_max_raw,
                reaction_min_factor_q16: config.abiotic.temperature.reaction_min_factor_raw,
                maintenance_slope_q16: config.abiotic.temperature.maintenance_slope_raw,
                thermal_damage_per_span_raw: config.abiotic.temperature.thermal_damage_per_span_raw,
            },
        },
        chemistry: ChemistryInfo {
            diffusion_rates_q16: FieldChannel::ALL
                .iter()
                .map(|channel| config.chemistry.diffusion_rate(*channel).raw())
                .collect(),
            decay_rates_q16: FieldChannel::ALL
                .iter()
                .map(|channel| config.chemistry.decay_rate(*channel).raw())
                .collect(),
            advection_strength_q16: config.chemistry.advection_strength.raw(),
        },
        cadence: CadenceInfo {
            base_hz: config.cadence.base_hz,
            environment_hz: config.cadence.environment_hz,
            perception_hz: config.cadence.perception_hz,
            genevm_hz: config.cadence.genevm_hz,
            metabolism_hz: config.cadence.metabolism_hz,
            physics_hz: config.cadence.physics_hz,
            evolution_hz: config.cadence.evolution_hz,
            statistics_hz: config.cadence.statistics_hz,
        },
        mutation: MutationInfo {
            enabled: config.offspring.mutation_enabled,
            rate_ppm: config.offspring.mutation_rate_ppm,
        },
        kin: kin_info(config),
    }
}

fn kin_info(config: &SimConfig) -> Option<KinInfo> {
    let relatedness_threshold_q16 = config.mechanics.kin_relatedness_threshold_q16;
    let mutation_probability_ppm = config.offspring.kin_mutation_probability_ppm;
    if relatedness_threshold_q16 == DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16
        && mutation_probability_ppm == DEFAULT_KIN_MUTATION_PROBABILITY_PPM
    {
        None
    } else {
        Some(KinInfo {
            relatedness_threshold_q16,
            mutation_probability_ppm,
        })
    }
}

fn final_summary_info(summary: &SimSummary) -> FinalSummaryInfo {
    FinalSummaryInfo {
        tick: summary.tick.get(),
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
        last_birth_tick: summary.last_birth_tick.map(|tick| tick.get()),
        median_birth_depth_raw: summary.median_birth_depth_raw,
        max_birth_depth: summary.max_birth_depth,
        bounds: bounds_info(summary.bounds),
    }
}

fn audit_info(audit: &BalanceAudit) -> AuditInfo {
    AuditInfo {
        tick: audit.tick.get(),
        live_cells: audit.live_cells,
        matter_by_resource: audit.matter_by_resource.to_vec(),
        matter_cells_raw: audit.matter_cells_raw,
        matter_fields_raw: audit.matter_fields_raw,
        matter_organic_raw: audit.matter_organic_raw,
        matter_detritus_pool_raw: audit.matter_detritus_pool_raw,
        matter_total_raw: audit.matter_total_raw,
        matter_initial_raw: audit.matter_initial_raw,
        matter_decay_sink_raw: audit.matter_decay_sink_raw,
        matter_residual_raw: audit.matter_residual_raw,
        cell_free_energy_raw: audit.cell_free_energy_raw,
        potential_raw: audit.potential_raw,
        energy_pool_raw: audit.energy_pool_raw,
        initial_energy_pool_raw: audit.initial_energy_pool_raw,
        external_energy_input_raw: audit.external_energy_input_raw,
        heat_raw: audit.heat_raw,
        energy_residual_raw: audit.energy_residual_raw,
        balanced: audit.balanced,
    }
}

fn counters_info(counters: &SimCounters) -> CountersInfo {
    CountersInfo {
        ticks_stepped: counters.ticks_stepped,
        births: counters.births,
        deaths: counters.deaths,
        replication_starts: counters.replication_starts,
        replication_rejections: counters.replication_rejections,
        division_attempts: counters.division_attempts,
        division_rejections: counters.division_rejections,
        mutation_events: counters.mutation_events,
        last_birth_tick: counters.last_birth_tick.map(|tick| tick.get()),
        last_death_tick: counters.last_death_tick.map(|tick| tick.get()),
        vm_ticks: counters.vm_ticks,
        vm_instructions: counters.vm_instructions,
        vm_faults: counters.vm_faults,
        vm_energy_spent_raw: counters.vm_energy_spent_raw,
        action_envelopes: counters.action_envelopes,
        action_rejected: counters.action_rejected,
        replication_energy_spent_raw: counters.replication_energy_spent_raw,
        division_energy_spent_raw: counters.division_energy_spent_raw,
        maintenance_paid_raw: counters.maintenance_paid_raw,
        metabolic_applied: counters.metabolic_applied,
        metabolic_rejected: counters.metabolic_rejected,
        metabolic_deduplicated: counters.metabolic_deduplicated,
        unsupported_actions: counters.unsupported_actions,
        chemistry_steps: counters.chemistry_steps,
        metabolism_steps: counters.metabolism_steps,
        evolution_steps: counters.evolution_steps,
        physics_steps: counters.physics_steps,
        stats_samples: counters.stats_samples,
        physics_heat_raw: counters.physics_heat_raw,
    }
}

/// Serializes a manifest as pretty canonical JSON with a trailing newline.
pub fn manifest_to_json(manifest: &RunManifest) -> Result<String, String> {
    let mut json = serde_json::to_string_pretty(manifest)
        .map_err(|error| format!("failed to serialize run manifest: {error}"))?;
    json.push('\n');
    Ok(json)
}

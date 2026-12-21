//! Stateful property/model-based invariant harness for the deterministic
//! scheduler (VIT-100).

#![allow(clippy::field_reassign_with_default)]
//!
//! The harness generates only *valid* small configurations and scenarios
//! (world/chunk geometry, founders, light uniform/gradient/cycle, nutrient
//! patches, mutations, G0/G1/G2/bond genomes, seeds and tick counts), then runs
//! two independent simulations in lockstep and checks:
//!
//! * no panic / no error while stepping;
//! * `live_cells <= max_cells` and `live == founders + births - deaths`;
//! * monotonic scheduler counters and exact cadence/tick bookkeeping;
//! * exact matter/energy audit closure (`audit.balanced`, residuals within
//!   `AUDIT_TOLERANCE_RAW`, which is zero by ADR-0009);
//! * same seed/config/scenario -> identical `state_hash` at every tick;
//! * snapshot v2 roundtrip (section/manifest codec included) at a random tick
//!   preserves `state_hash`, audit, pending state and continuation hashes;
//! * replay journal sequence/tick monotonicity, cursor bounds and snapshot
//!   restore equality at every tick;
//! * extinction never resurrects without intervention.
//!
//! Failures include the minimal reproducer context (seed, scenario, ticks,
//! snapshot tick, config and a ready-to-run `cargo test` command). The
//! validation helpers are also unit-tested against artificial violations so
//! audit/determinism/roundtrip regressions are guaranteed to be reported at
//! the first tick with the minimal seed/config.

use std::collections::BTreeMap;

use proptest::prelude::*;
use vitagene_cell::units::u_raw;
use vitagene_core::{Fx, Tick};
use vitagene_genome::{Genome, assemble};
use vitagene_protocol::snapshot_v2::WorldSnapshotV2;
use vitagene_protocol::{ManifestV1, fixture_manifest_params_v2};
use vitagene_replay::{JournalSummary, ReplayLog, ReplayLogSnapshot};
use vitagene_scheduler::{
    HOST_BRANCH_ID, HOST_WORLD_ID, LIGHT_FULL_RAW, LightAxis, LightCycle, LightGradient,
    NutrientPatchPattern, SimConfig, Simulation,
};
use vitagene_world::WorldConfig;

const G0_ASM: &str = include_str!("../../../../assets/genomes/reference/g0_phototroph.asm");
const G1_ASM: &str = include_str!("../../../../assets/genomes/reference/g1_dark_response.asm");
const G2_ASM: &str = include_str!("../../../../assets/genomes/reference/g2_detritivore.asm");
const JOIN_ASM: &str = "GENE Join\n    LOAD R0, #0\n    ATTACH R0\n    SILENCE Join\nEND\n";
const IDLE_ASM: &str = "GENE Idle\n    HALT\nEND\n";

/// Exact conservation tolerance in raw units. ADR-0009 requires exact closure,
/// so the tolerance is zero; keeping it explicit makes any future relaxation a
/// visible policy decision rather than an accidental weakening.
const AUDIT_TOLERANCE_RAW: i64 = 0;

/// Fixed regression seeds for the known economy/scenario audit cases.
/// `prom512` mirrors the VIT-76 regression (seed 42, first bad tick 2143),
/// `S2` mirrors `assets/scenarios/s2_patchy_nutrients.json` (seed 2000), and `S3`
/// mirrors `assets/scenarios/s3_periodic_stress.json` (seed 3000).
const REGRESSION_PROM512_SEED: u64 = 42;
const REGRESSION_S2_SEED: u64 = 2000;
const REGRESSION_S3_SEED: u64 = 3000;

// ---------------------------------------------------------------------------
// Reproducer context and pure invariant checks (also used by violation tests)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct ReproContext {
    scenario: &'static str,
    seed: u64,
    ticks: u64,
    snapshot_tick: u64,
    config: SimConfig,
}

impl ReproContext {
    fn command(&self) -> String {
        format!(
            "cargo test -p vitagene-scheduler --test proptest_invariants -- --nocapture \
             # scenario={} seed={} ticks={} snapshot_tick={}",
            self.scenario, self.seed, self.ticks, self.snapshot_tick
        )
    }

    fn failure(&self, tick: Option<u64>, message: &str) -> String {
        format!(
            "VIT-100 invariant violation: {message}\n\
             minimal_repro: scenario={} seed={} ticks={} snapshot_tick={} first_tick={:?}\n\
             config={:?}\n\
             command={}",
            self.scenario,
            self.seed,
            self.ticks,
            self.snapshot_tick,
            tick,
            self.config,
            self.command()
        )
    }
}

fn hash_hex(hash: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for byte in hash {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn check_audit(
    ctx: &ReproContext,
    tick: u64,
    balanced: bool,
    matter_residual_raw: i64,
    energy_residual_raw: i64,
) -> Result<(), String> {
    if !balanced
        || matter_residual_raw.abs() > AUDIT_TOLERANCE_RAW
        || energy_residual_raw.abs() > AUDIT_TOLERANCE_RAW
    {
        return Err(ctx.failure(
            Some(tick),
            &format!(
                "audit not closed: balanced={balanced} \
                 matter_residual_raw={matter_residual_raw} \
                 energy_residual_raw={energy_residual_raw} \
                 tolerance={AUDIT_TOLERANCE_RAW}"
            ),
        ));
    }
    Ok(())
}

fn check_live_cells(
    ctx: &ReproContext,
    tick: u64,
    live_cells: u32,
    store_len: usize,
    births: u64,
    deaths: u64,
) -> Result<(), String> {
    if live_cells > ctx.config.max_cells {
        return Err(ctx.failure(
            Some(tick),
            &format!(
                "live_cells {live_cells} exceeds max_cells {}",
                ctx.config.max_cells
            ),
        ));
    }
    if live_cells as usize != store_len {
        return Err(ctx.failure(
            Some(tick),
            &format!("audit live_cells {live_cells} != cell store len {store_len}"),
        ));
    }
    let expected = i64::from(ctx.config.initial_cells) + births as i64 - deaths as i64;
    if expected != i64::from(live_cells) {
        return Err(ctx.failure(
            Some(tick),
            &format!(
                "population ledger mismatch: founders={} births={births} deaths={deaths} \
                 expected_live={expected} actual_live={live_cells}",
                ctx.config.initial_cells
            ),
        ));
    }
    Ok(())
}

fn check_determinism(
    ctx: &ReproContext,
    tick: u64,
    expected_hash: &[u8; 32],
    actual_hash: &[u8; 32],
) -> Result<(), String> {
    if expected_hash != actual_hash {
        return Err(ctx.failure(
            Some(tick),
            &format!(
                "state_hash determinism mismatch: expected={} actual={}",
                hash_hex(expected_hash),
                hash_hex(actual_hash)
            ),
        ));
    }
    Ok(())
}

fn check_roundtrip(
    ctx: &ReproContext,
    tick: u64,
    expected_hash: &[u8; 32],
    restored_hash: &[u8; 32],
) -> Result<(), String> {
    if expected_hash != restored_hash {
        return Err(ctx.failure(
            Some(tick),
            &format!(
                "snapshot v2 roundtrip hash mismatch: expected={} restored={}",
                hash_hex(expected_hash),
                hash_hex(restored_hash)
            ),
        ));
    }
    Ok(())
}

fn check_replay_restore(
    ctx: &ReproContext,
    tick: u64,
    expected: &ReplayLogSnapshot,
    restored: &ReplayLogSnapshot,
    expected_summary: &JournalSummary,
    restored_summary: &JournalSummary,
) -> Result<(), String> {
    if expected != restored || expected_summary != restored_summary {
        return Err(ctx.failure(
            Some(tick),
            &format!(
                "replay journal restore mismatch: snapshot_equal={} summary_equal={} \
                 expected={expected_summary} restored={restored_summary}",
                expected == restored,
                expected_summary == restored_summary
            ),
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Counter snapshot and checks
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CounterSnapshot {
    ticks_stepped: u64,
    births: u64,
    deaths: u64,
    replication_starts: u64,
    replication_rejections: u64,
    division_attempts: u64,
    division_rejections: u64,
    mutation_events: u64,
    vm_ticks: u64,
    vm_instructions: u64,
    vm_faults: u64,
    action_envelopes: u64,
    action_rejected: u64,
    metabolic_applied: u64,
    metabolic_rejected: u64,
    metabolic_deduplicated: u64,
    unsupported_actions: u64,
    moves: u64,
    rotates: u64,
    thrusts: u64,
    attach_requests: u64,
    attaches: u64,
    attach_rejections: u64,
    detaches: u64,
    transfers: u64,
    emits: u64,
    receives: u64,
    repairs: u64,
    hgt_exchanges: u64,
    hgt_integrations: u64,
    hgt_rejections: u64,
    bond_upkeep_charged: u64,
    bond_upkeep_ruptures: u64,
    chemistry_steps: u64,
    metabolism_steps: u64,
    evolution_steps: u64,
    physics_steps: u64,
    stats_samples: u64,
    maintenance_paid_raw: i64,
    vm_energy_spent_raw: i64,
    replication_energy_spent_raw: i64,
    division_energy_spent_raw: i64,
}

impl CounterSnapshot {
    fn from_sim(sim: &Simulation) -> Self {
        let c = sim.counters();
        Self {
            ticks_stepped: c.ticks_stepped,
            births: c.births,
            deaths: c.deaths,
            replication_starts: c.replication_starts,
            replication_rejections: c.replication_rejections,
            division_attempts: c.division_attempts,
            division_rejections: c.division_rejections,
            mutation_events: c.mutation_events,
            vm_ticks: c.vm_ticks,
            vm_instructions: c.vm_instructions,
            vm_faults: c.vm_faults,
            action_envelopes: c.action_envelopes,
            action_rejected: c.action_rejected,
            metabolic_applied: c.metabolic_applied,
            metabolic_rejected: c.metabolic_rejected,
            metabolic_deduplicated: c.metabolic_deduplicated,
            unsupported_actions: c.unsupported_actions,
            moves: c.moves,
            rotates: c.rotates,
            thrusts: c.thrusts,
            attach_requests: c.attach_requests,
            attaches: c.attaches,
            attach_rejections: c.attach_rejections,
            detaches: c.detaches,
            transfers: c.transfers,
            emits: c.emits,
            receives: c.receives,
            repairs: c.repairs,
            hgt_exchanges: c.hgt_exchanges,
            hgt_integrations: c.hgt_integrations,
            hgt_rejections: c.hgt_rejections,
            bond_upkeep_charged: c.bond_upkeep_charged,
            bond_upkeep_ruptures: c.bond_upkeep_ruptures,
            chemistry_steps: c.chemistry_steps,
            metabolism_steps: c.metabolism_steps,
            evolution_steps: c.evolution_steps,
            physics_steps: c.physics_steps,
            stats_samples: c.stats_samples,
            maintenance_paid_raw: c.maintenance_paid_raw,
            vm_energy_spent_raw: c.vm_energy_spent_raw,
            replication_energy_spent_raw: c.replication_energy_spent_raw,
            division_energy_spent_raw: c.division_energy_spent_raw,
        }
    }
}

fn check_counters(
    ctx: &ReproContext,
    tick: u64,
    prev: &CounterSnapshot,
    now: &CounterSnapshot,
) -> Result<(), String> {
    macro_rules! check_u64 {
        ($field:ident) => {
            if now.$field < prev.$field {
                return Err(ctx.failure(
                    Some(tick),
                    &format!(
                        "counter {} regressed: {} -> {}",
                        stringify!($field),
                        prev.$field,
                        now.$field
                    ),
                ));
            }
        };
    }
    macro_rules! check_i64 {
        ($field:ident) => {
            if now.$field < prev.$field {
                return Err(ctx.failure(
                    Some(tick),
                    &format!(
                        "counter {} regressed: {} -> {}",
                        stringify!($field),
                        prev.$field,
                        now.$field
                    ),
                ));
            }
        };
    }

    check_u64!(ticks_stepped);
    check_u64!(births);
    check_u64!(deaths);
    check_u64!(replication_starts);
    check_u64!(replication_rejections);
    check_u64!(division_attempts);
    check_u64!(division_rejections);
    check_u64!(mutation_events);
    check_u64!(vm_ticks);
    check_u64!(vm_instructions);
    check_u64!(vm_faults);
    check_u64!(action_envelopes);
    check_u64!(action_rejected);
    check_u64!(metabolic_applied);
    check_u64!(metabolic_rejected);
    check_u64!(metabolic_deduplicated);
    check_u64!(unsupported_actions);
    check_u64!(moves);
    check_u64!(rotates);
    check_u64!(thrusts);
    check_u64!(attach_requests);
    check_u64!(attaches);
    check_u64!(attach_rejections);
    check_u64!(detaches);
    check_u64!(transfers);
    check_u64!(emits);
    check_u64!(receives);
    check_u64!(repairs);
    check_u64!(hgt_exchanges);
    check_u64!(hgt_integrations);
    check_u64!(hgt_rejections);
    check_u64!(bond_upkeep_charged);
    check_u64!(bond_upkeep_ruptures);
    check_u64!(chemistry_steps);
    check_u64!(metabolism_steps);
    check_u64!(evolution_steps);
    check_u64!(physics_steps);
    check_u64!(stats_samples);
    check_i64!(maintenance_paid_raw);
    check_i64!(vm_energy_spent_raw);
    check_i64!(replication_energy_spent_raw);
    check_i64!(division_energy_spent_raw);

    if now.ticks_stepped != tick {
        return Err(ctx.failure(
            Some(tick),
            &format!(
                "ticks_stepped {} does not match tick {tick}",
                now.ticks_stepped
            ),
        ));
    }
    Ok(())
}

fn validate_replay_log(ctx: &ReproContext, tick: u64, log: &ReplayLog) -> Result<(), String> {
    let snapshot = log.snapshot();
    let restored = ReplayLog::restore(&snapshot)
        .map_err(|e| ctx.failure(Some(tick), &format!("replay restore failed: {e}")))?;
    check_replay_restore(
        ctx,
        tick,
        &snapshot,
        &restored.snapshot(),
        &log.summary(),
        &restored.summary(),
    )?;
    // Binary segments contain the journal and cursor, never the JSONL header.
    // Compare all derived indexes here; a full world restore below must also
    // reconstruct the original binding from the config and genome store.
    if restored.metadata() != log.metadata() {
        return Err(ctx.failure(
            Some(tick),
            "restored replay indexes differ from the live log",
        ));
    }
    if restored.genesis_binding_v1().is_some() || restored.compatibility().is_some() {
        return Err(ctx.failure(
            Some(tick),
            "binary replay segments invented header metadata",
        ));
    }
    if log.genesis_binding_v1().is_none() {
        return Err(ctx.failure(Some(tick), "simulation journal lost its genesis binding"));
    }
    let total = log.total_records();
    if log.cursor() > total {
        return Err(ctx.failure(
            Some(tick),
            &format!(
                "replay cursor {} exceeds total records {total}",
                log.cursor()
            ),
        ));
    }
    if restored.cursor() != log.cursor() {
        return Err(ctx.failure(
            Some(tick),
            &format!(
                "replay cursor changed across restore: {} -> {}",
                log.cursor(),
                restored.cursor()
            ),
        ));
    }
    // Cursor roundtrip at a moved position (exercise non-zero cursor restore).
    let probe_cursor = total.min(1);
    let mut moved = restored.clone();
    moved
        .set_cursor(probe_cursor)
        .map_err(|e| ctx.failure(Some(tick), &format!("replay set_cursor failed: {e}")))?;
    let moved_snapshot = moved.snapshot();
    let again = ReplayLog::restore(&moved_snapshot)
        .map_err(|e| ctx.failure(Some(tick), &format!("replay cursor restore failed: {e}")))?;
    if again.cursor() != probe_cursor
        || again.snapshot() != moved_snapshot
        || again.summary() != moved.summary()
    {
        return Err(ctx.failure(
            Some(tick),
            &format!("replay cursor roundtrip mismatch at cursor={probe_cursor}"),
        ));
    }

    let summary = log.summary();
    if summary.total_records != total || summary.cursor != log.cursor() {
        return Err(ctx.failure(
            Some(tick),
            &format!(
                "replay summary mismatch: total_records={} cursor={} expected_total={total} expected_cursor={}",
                summary.total_records,
                summary.cursor,
                log.cursor()
            ),
        ));
    }
    let mut prev_seq: Option<u64> = None;
    let mut prev_tick: Option<Tick> = None;
    let mut first_seq = None;
    let mut last_seq = None;
    let mut first_tick = None;
    let mut last_tick = None;
    let mut count = 0u64;
    for record in log.records() {
        if let Some(prev) = prev_seq
            && record.seq <= prev
        {
            return Err(ctx.failure(
                Some(tick),
                &format!(
                    "replay sequence not strictly increasing: {} after {prev}",
                    record.seq
                ),
            ));
        }
        if let Some(prev) = prev_tick
            && record.tick < prev
        {
            return Err(ctx.failure(
                Some(tick),
                &format!(
                    "replay tick decreased: {} after {}",
                    record.tick.get(),
                    prev.get()
                ),
            ));
        }
        prev_seq = Some(record.seq);
        prev_tick = Some(record.tick);
        first_seq.get_or_insert(record.seq);
        last_seq = Some(record.seq);
        first_tick.get_or_insert(record.tick);
        last_tick = Some(record.tick);
        count = count.saturating_add(1);
    }
    if count != total {
        return Err(ctx.failure(
            Some(tick),
            &format!("replay iterator yielded {count} records, total_records={total}"),
        ));
    }
    if total == 0 {
        return Err(ctx.failure(
            Some(tick),
            "replay log must contain at least the genesis scenario record",
        ));
    }
    if summary.first_seq != first_seq
        || summary.last_seq != last_seq
        || summary.first_tick != first_tick
        || summary.last_tick != last_tick
    {
        return Err(ctx.failure(
            Some(tick),
            &format!(
                "replay summary bounds mismatch: {summary} vs seq=({first_seq:?}..={last_seq:?}) tick=({first_tick:?}..={last_tick:?})"
            ),
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Case generation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct CaseInput {
    seed: u64,
    initial_cells: u32,
    extra_max_cells: u32,
    width: u32,
    height: u32,
    chunk_size: u32,
    genome_choice: u8,
    light_mode: u8,
    light_a: i32,
    light_b: i32,
    nutrient_patches: bool,
    nutrient_extra: u32,
    mutation_enabled: bool,
    mutation_choice: u32,
    ticks: u64,
}

fn arb_case_input() -> impl Strategy<Value = CaseInput> {
    let base = (
        any::<u64>(),
        1u32..=4,
        0u32..=8,
        8u32..=18,
        8u32..=18,
        prop_oneof![Just(4u32), Just(8u32), Just(16u32)],
        0u8..=3, // G0, G1, G2, Join
    );
    let env = (
        0u8..=2, // uniform, gradient, cycle
        any::<i32>(),
        any::<i32>(),
        any::<bool>(),
        0u32..=8,
        any::<bool>(),
        0u32..=2,
        prop_oneof![3 => 1u64..=12, 1 => 96u64..=124],
    );
    (base, env).prop_map(
        |(
            (seed, initial_cells, extra_max_cells, width, height, chunk_size, genome_choice),
            (
                light_mode,
                light_a,
                light_b,
                nutrient_patches,
                nutrient_extra,
                mutation_enabled,
                mutation_choice,
                ticks,
            ),
        )| {
            CaseInput {
                seed,
                initial_cells,
                extra_max_cells,
                width,
                height,
                chunk_size,
                genome_choice,
                light_mode,
                light_a,
                light_b,
                nutrient_patches,
                nutrient_extra,
                mutation_enabled,
                mutation_choice,
                ticks,
            }
        },
    )
}

fn level_from_choice(choice: i32, steps: &[i32; 4]) -> i32 {
    steps[choice.rem_euclid(4) as usize]
}

struct BuiltCase {
    ctx: ReproContext,
    genomes: Vec<Genome>,
}

fn build_case(input: &CaseInput) -> BuiltCase {
    let scenario: &'static str = match input.genome_choice {
        0 => "scheduler_g0",
        1 => "scheduler_g1",
        2 => "scheduler_g2",
        _ => "scheduler_bond_attach",
    };
    let mut initial_cells = input.initial_cells;
    if input.genome_choice == 3 && initial_cells < 2 {
        initial_cells = 2;
    }
    let max_cells = initial_cells.saturating_add(input.extra_max_cells);
    let mut config = SimConfig {
        seed: input.seed,
        initial_cells,
        max_cells,
        world: WorldConfig::new(input.width, input.height, Fx::ONE)
            .with_chunk_size(input.chunk_size),
        initial_spacing: if input.genome_choice == 3 {
            Fx::from_ratio(3, 2)
        } else {
            Fx::from_ratio(2, 1)
        },
        metrics_max_rows: Some(16),
        ..SimConfig::default()
    };
    config.offspring.mutation_enabled = input.mutation_enabled;
    config.offspring.mutation_rate_ppm = if input.mutation_enabled {
        [50_000u32, 250_000, 500_000][input.mutation_choice.rem_euclid(3) as usize]
    } else {
        0
    };

    let levels = [0, 16_384, 32_768, LIGHT_FULL_RAW];
    match input.light_mode {
        0 => {
            config.light_uniform_raw = level_from_choice(input.light_a, &levels);
            config.light_gradient = None;
            config.light_cycle = None;
        }
        1 => {
            let min_raw = level_from_choice(input.light_a, &levels);
            let max_raw = level_from_choice(input.light_b, &levels);
            config.light_uniform_raw = 0;
            config.light_gradient = Some(LightGradient {
                min_raw,
                max_raw,
                axis: if input.light_b & 1 == 0 {
                    LightAxis::X
                } else {
                    LightAxis::Y
                },
            });
            config.light_cycle = None;
        }
        _ => {
            let period_ticks = 20 + u64::from(input.light_b.unsigned_abs() % 60);
            let on_ticks = (input.light_a.unsigned_abs() as u64) % (period_ticks + 1);
            config.light_uniform_raw = 0;
            config.light_gradient = None;
            config.light_cycle = Some(LightCycle {
                period_ticks,
                on_ticks,
                on_level_raw: LIGHT_FULL_RAW,
                off_level_raw: 0,
            });
        }
    }

    match input.light_a.rem_euclid(4) {
        0 => config.light_gradient_raw_per_cell = 0,
        value => config.light_gradient_raw_per_cell = if value == 1 { 64 } else { 0 },
    }
    // Gradient/cycle validation rejects a nonzero per-cell gradient together
    // with a gradient or cycle; keep them mutually exclusive.
    if input.light_mode != 0 {
        config.light_gradient_raw_per_cell = 0;
    }

    if input.nutrient_patches {
        let count = 1 + input.nutrient_extra.rem_euclid(3);
        let radius = 1 + input.nutrient_extra.rem_euclid(3);
        config.nutrients_uniform_raw = 0;
        config.nutrient_patches = Some(NutrientPatchPattern {
            seed: input.seed ^ 0xA5A5_5A5A_1234_5678,
            count,
            radius,
            inside_raw: (4 + input.nutrient_extra.rem_euclid(5)) as i32 * 65_536,
            outside_raw: (input.nutrient_extra.rem_euclid(2)) as i32 * 65_536,
        });
    } else {
        let q = [0i32, 4, 8, 24][input.nutrient_extra.rem_euclid(4) as usize];
        config.nutrients_uniform_raw = q * 65_536;
        config.nutrient_patches = None;
    }

    if input.genome_choice == 2 {
        // G2 digests local detritus; keep some detritus available on most
        // cases so both gains and starvation are exercised.
        config.initial_detritus_raw_per_cell = if input.nutrient_extra.is_multiple_of(2) {
            8 * 65_536
        } else {
            0
        };
    }
    config.initial_fuel_raw_per_cell = if input.genome_choice == 0 || input.genome_choice == 1 {
        (input.nutrient_extra.rem_euclid(2)) as i64 * 4 * 65_536
    } else {
        0
    };
    config.toxins_uniform_raw = 0;
    config.temperature_uniform_raw = 0;

    // Only valid small configs are generated; fail loudly if the strategy ever
    // drifts out of sync with validation.
    let snapshot_tick = if input.ticks == 0 {
        0
    } else {
        input.seed % input.ticks
    };
    let ctx = ReproContext {
        scenario,
        seed: input.seed,
        ticks: input.ticks,
        snapshot_tick,
        config,
    };

    let genomes = match input.genome_choice {
        0 => vec![assemble(G0_ASM).unwrap()],
        1 => vec![assemble(G1_ASM).unwrap()],
        2 => vec![assemble(G2_ASM).unwrap()],
        _ => vec![assemble(JOIN_ASM).unwrap(), assemble(JOIN_ASM).unwrap()],
    };
    BuiltCase { ctx, genomes }
}

fn build_simulation(built: &BuiltCase) -> Result<Simulation, String> {
    built.ctx.config.validate().map_err(|e| {
        built
            .ctx
            .failure(Some(0), &format!("generated config invalid: {e}"))
    })?;
    let sim = if built.genomes.len() == 1 {
        Simulation::new(built.ctx.config.clone(), &built.genomes[0])
    } else {
        Simulation::new_with_founders(built.ctx.config.clone(), &built.genomes)
    };
    sim.map_err(|e| {
        built
            .ctx
            .failure(Some(0), &format!("simulation construction failed: {e}"))
    })
}

// ---------------------------------------------------------------------------
// Snapshot v2 roundtrip through the protocol manifest/section codec
// ---------------------------------------------------------------------------

fn roundtrip_snapshot(
    ctx: &ReproContext,
    sim: &Simulation,
    tick: u64,
) -> Result<Simulation, String> {
    let snapshot = sim
        .to_snapshot_v2(HOST_WORLD_ID)
        .map_err(|e| ctx.failure(Some(tick), &format!("to_snapshot_v2 failed: {e}")))?;
    let sections = snapshot
        .encode_sections()
        .map_err(|e| ctx.failure(Some(tick), &format!("snapshot encode_sections failed: {e}")))?;
    let manifest = snapshot
        .build_manifest(&sections, fixture_manifest_params_v2(HOST_BRANCH_ID, None))
        .map_err(|e| ctx.failure(Some(tick), &format!("snapshot build_manifest failed: {e}")))?;
    if manifest.state_hash
        != snapshot
            .state_hash()
            .map_err(|e| ctx.failure(Some(tick), &format!("snapshot state_hash failed: {e}")))?
    {
        return Err(ctx.failure(
            Some(tick),
            "snapshot manifest state hash differs from snapshot state hash",
        ));
    }
    let manifest_bytes = manifest
        .encode_payload()
        .map_err(|e| ctx.failure(Some(tick), &format!("manifest encode_payload failed: {e}")))?;
    let decoded_manifest = ManifestV1::decode_payload(&manifest_bytes)
        .map_err(|e| ctx.failure(Some(tick), &format!("manifest decode_payload failed: {e}")))?;
    if decoded_manifest != manifest {
        return Err(ctx.failure(Some(tick), "manifest payload roundtrip mismatch"));
    }
    decoded_manifest.verify_state_hash().map_err(|e| {
        ctx.failure(
            Some(tick),
            &format!("manifest verify_state_hash failed: {e}"),
        )
    })?;
    let payloads: BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
        .iter()
        .map(|section| {
            (
                (section.kind.as_u16(), section.logical_key.clone()),
                section.canonical_payload.clone(),
            )
        })
        .collect();
    let decoded_snapshot = {
        let decoded = WorldSnapshotV2::from_manifest_sections(&decoded_manifest, &payloads)
            .map_err(|e| {
                ctx.failure(
                    Some(tick),
                    &format!("WorldSnapshotV2::from_manifest_sections failed: {e}"),
                )
            })?;
        if decoded != snapshot {
            return Err(ctx.failure(
                Some(tick),
                "snapshot v2 section/manifest roundtrip changed the DTO",
            ));
        }
        decoded
    };
    let restored = Simulation::from_snapshot_v2(&decoded_snapshot)
        .map_err(|e| ctx.failure(Some(tick), &format!("from_snapshot_v2 failed: {e}")))?;
    check_roundtrip(ctx, tick, &sim.state_hash(), &restored.state_hash())?;
    if restored.tick() != sim.tick() {
        return Err(ctx.failure(
            Some(tick),
            &format!(
                "restored tick {} != original tick {}",
                restored.tick().get(),
                sim.tick().get()
            ),
        ));
    }
    if restored.audit() != sim.audit() {
        return Err(ctx.failure(Some(tick), "restored audit differs from original audit"));
    }
    if restored.replay_log() != sim.replay_log() {
        return Err(ctx.failure(
            Some(tick),
            "restored replay journal or genesis binding differs from original",
        ));
    }
    if restored.pending_metabolic_count() != sim.pending_metabolic_count() {
        return Err(ctx.failure(
            Some(tick),
            &format!(
                "restored pending_metabolic_count {} != original {}",
                restored.pending_metabolic_count(),
                sim.pending_metabolic_count()
            ),
        ));
    }
    if restored.bonds().len() != sim.bonds().len() {
        return Err(ctx.failure(
            Some(tick),
            &format!(
                "restored bond count {} != original {}",
                restored.bonds().len(),
                sim.bonds().len()
            ),
        ));
    }
    if restored.cells().len() != sim.cells().len() {
        return Err(ctx.failure(
            Some(tick),
            &format!(
                "restored cell count {} != original {}",
                restored.cells().len(),
                sim.cells().len()
            ),
        ));
    }
    for (cell_a, cell_b) in sim.cells().iter().zip(restored.cells().iter()) {
        if cell_a.id != cell_b.id
            || cell_a.lifecycle != cell_b.lifecycle
            || cell_a.bond_slots != cell_b.bond_slots
        {
            return Err(ctx.failure(
                Some(tick),
                &format!("restored cell {} differs from original", cell_a.id.0),
            ));
        }
    }
    Ok(restored)
}

// ---------------------------------------------------------------------------
// Stateful invariant execution
// ---------------------------------------------------------------------------

fn validate_observation(
    ctx: &ReproContext,
    tick: u64,
    sim: &Simulation,
    prev_counters: &mut CounterSnapshot,
) -> Result<(), String> {
    let audit = sim.audit();
    check_audit(
        ctx,
        tick,
        audit.balanced,
        audit.matter_residual_raw,
        audit.energy_residual_raw,
    )?;
    check_live_cells(
        ctx,
        tick,
        audit.live_cells,
        sim.cells().len(),
        sim.counters().births,
        sim.counters().deaths,
    )?;
    let now_counters = CounterSnapshot::from_sim(sim);
    check_counters(ctx, tick, prev_counters, &now_counters)?;
    *prev_counters = now_counters;
    validate_replay_log(ctx, tick, sim.replay_log())?;
    Ok(())
}

fn run_stateful_case(input: &CaseInput) -> Result<(), String> {
    let built = build_case(input);
    let ctx = &built.ctx;
    let ticks = ctx.ticks;
    let snapshot_tick = ctx.snapshot_tick;
    if ticks == 0 || snapshot_tick >= ticks {
        return Err(ctx.failure(
            Some(snapshot_tick),
            "test generator must choose 1..ticks for snapshot_tick",
        ));
    }
    let mut sim_a = build_simulation(&built)?;
    let mut sim_b = build_simulation(&built)?;
    check_determinism(ctx, 0, &sim_a.state_hash(), &sim_b.state_hash())?;
    let mut prev_a = CounterSnapshot::from_sim(&sim_a);
    let mut prev_b = CounterSnapshot::from_sim(&sim_b);
    validate_observation(ctx, 0, &sim_a, &mut prev_a)?;
    validate_observation(ctx, 0, &sim_b, &mut prev_b)?;

    // Phase 1: lockstep deterministic run up to the random snapshot tick.
    for tick in 1..=snapshot_tick {
        sim_a
            .step()
            .map_err(|e| ctx.failure(Some(tick), &format!("sim_a step failed: {e}")))?;
        sim_b
            .step()
            .map_err(|e| ctx.failure(Some(tick), &format!("sim_b step failed: {e}")))?;
        check_determinism(ctx, tick, &sim_a.state_hash(), &sim_b.state_hash())?;
        validate_observation(ctx, tick, &sim_a, &mut prev_a)?;
        validate_observation(ctx, tick, &sim_b, &mut prev_b)?;
        if sim_a.audit() != sim_b.audit() || sim_a.counters() != sim_b.counters() {
            return Err(ctx.failure(Some(tick), "deterministic twin audit/counters diverged"));
        }
        if sim_a.replay_log() != sim_b.replay_log() {
            return Err(ctx.failure(Some(tick), "deterministic twin replay journal diverged"));
        }
    }

    // Snapshot v2 roundtrip at the random tick.
    let mut restored = roundtrip_snapshot(ctx, &sim_a, snapshot_tick)?;
    let mut prev_restored = CounterSnapshot::from_sim(&restored);
    validate_observation(ctx, snapshot_tick, &restored, &mut prev_restored)?;
    if restored.replay_log() != sim_a.replay_log() {
        return Err(ctx.failure(
            Some(snapshot_tick),
            "restored replay snapshot lost after validation",
        ));
    }
    // Pending/bond/chunk boundary coverage is asserted where the scenario is
    // expected to produce it; the snapshot DTO equality above already carries
    // every pending queue and bond slot through the roundtrip.
    if restored.pending_metabolic_count() != sim_a.pending_metabolic_count()
        || restored.bonds().len() != sim_a.bonds().len()
    {
        return Err(ctx.failure(
            Some(snapshot_tick),
            "pending metabolic or bond state changed across snapshot roundtrip",
        ));
    }

    // Phase 2: continue uninterrupted twin vs restored run from the snapshot.
    for tick in (snapshot_tick + 1)..=ticks {
        sim_b.step().map_err(|e| {
            ctx.failure(Some(tick), &format!("uninterrupted twin step failed: {e}"))
        })?;
        restored.step().map_err(|e| {
            ctx.failure(
                Some(tick),
                &format!("restored continuation step failed: {e}"),
            )
        })?;
        check_determinism(ctx, tick, &sim_b.state_hash(), &restored.state_hash())?;
        validate_observation(ctx, tick, &sim_b, &mut prev_b)?;
        validate_observation(ctx, tick, &restored, &mut prev_restored)?;
        if sim_b.audit() != restored.audit() || sim_b.counters() != restored.counters() {
            return Err(ctx.failure(
                Some(tick),
                "restored continuation audit/counters differ from uninterrupted run",
            ));
        }
        if sim_b.replay_log() != restored.replay_log() {
            return Err(ctx.failure(
                Some(tick),
                "restored continuation replay journal differs from uninterrupted run",
            ));
        }
    }
    // The original run is also deterministically identical to the restored
    // continuation because sim_a == sim_b at snapshot_tick and restored
    // equalled sim_a before continuing.
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn prop_scheduler_stateful_invariants(input in arb_case_input()) {
        match run_stateful_case(&input) {
            Ok(()) => {}
            Err(message) => return Err(TestCaseError::fail(message)),
        }
    }
}

// ---------------------------------------------------------------------------
// Extinction is absorbing without intervention
// ---------------------------------------------------------------------------

fn run_extinction_case(seed: u64, initial_cells: u32, maintenance_u: i32) -> Result<(), String> {
    let mut config = SimConfig {
        seed,
        initial_cells,
        max_cells: initial_cells + 2,
        world: WorldConfig::new(8, 8, Fx::ONE).with_chunk_size(4),
        initial_spacing: Fx::from_ratio(2, 1),
        light_uniform_raw: 0,
        nutrients_uniform_raw: 0,
        toxins_uniform_raw: 0,
        temperature_uniform_raw: 0,
        initial_fuel_raw_per_cell: 0,
        initial_detritus_raw_per_cell: 0,
        metrics_max_rows: Some(8),
        ..SimConfig::default()
    };
    config.cell.maintenance_cost_raw = u_raw(maintenance_u);
    config.offspring.mutation_enabled = false;
    config.offspring.mutation_rate_ppm = 0;
    let ctx = ReproContext {
        scenario: "extinction_idle_starvation",
        seed,
        ticks: 30,
        snapshot_tick: 0,
        config: config.clone(),
    };
    config
        .validate()
        .map_err(|e| ctx.failure(Some(0), &format!("extinction config invalid: {e}")))?;
    let mut sim = Simulation::from_asm(config.clone(), IDLE_ASM)
        .map_err(|e| ctx.failure(Some(0), &format!("extinction sim build failed: {e}")))?;
    let mut twin = Simulation::from_asm(config, IDLE_ASM)
        .map_err(|e| ctx.failure(Some(0), &format!("extinction twin build failed: {e}")))?;
    let mut prev = CounterSnapshot::from_sim(&sim);
    let mut extinct_tick = None;
    for tick in 1..=30u64 {
        sim.step()
            .map_err(|e| ctx.failure(Some(tick), &format!("extinction step failed: {e}")))?;
        twin.step()
            .map_err(|e| ctx.failure(Some(tick), &format!("extinction twin step failed: {e}")))?;
        check_determinism(&ctx, tick, &sim.state_hash(), &twin.state_hash())?;
        validate_observation(&ctx, tick, &sim, &mut prev)?;
        if sim.audit().live_cells == 0 {
            extinct_tick = Some(tick);
            break;
        }
    }
    let extinct_tick = extinct_tick.ok_or_else(|| {
        ctx.failure(
            None,
            "population did not go extinct within 30 ticks of high maintenance",
        )
    })?;
    let deaths_at_extinction = sim.counters().deaths;
    let births_at_extinction = sim.counters().births;
    if births_at_extinction != 0 {
        return Err(ctx.failure(
            Some(extinct_tick),
            "idle starvation scenario unexpectedly produced births",
        ));
    }
    for step in 1..=6u64 {
        let tick = extinct_tick + step;
        sim.step()
            .map_err(|e| ctx.failure(Some(tick), &format!("post-extinction step failed: {e}")))?;
        twin.step().map_err(|e| {
            ctx.failure(
                Some(tick),
                &format!("post-extinction twin step failed: {e}"),
            )
        })?;
        check_determinism(&ctx, tick, &sim.state_hash(), &twin.state_hash())?;
        validate_observation(&ctx, tick, &sim, &mut prev)?;
        let audit = sim.audit();
        if audit.live_cells != 0 || !sim.cells().is_empty() {
            return Err(ctx.failure(
                Some(tick),
                &format!(
                    "extinction resurrected without intervention: live_cells={} store_len={}",
                    audit.live_cells,
                    sim.cells().len()
                ),
            ));
        }
        if sim.counters().births != births_at_extinction
            || sim.counters().deaths != deaths_at_extinction
        {
            return Err(ctx.failure(
                Some(tick),
                &format!(
                    "post-extinction counters changed: births {} -> {} deaths {} -> {}",
                    births_at_extinction,
                    sim.counters().births,
                    deaths_at_extinction,
                    sim.counters().deaths
                ),
            ));
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn prop_extinction_is_absorbing_without_intervention(
        seed in any::<u64>(),
        initial_cells in 1u32..=3,
        maintenance_u in 64i32..=400,
    ) {
        match run_extinction_case(seed, initial_cells, maintenance_u) {
            Ok(()) => {}
            Err(message) => return Err(TestCaseError::fail(message)),
        }
    }
}

// ---------------------------------------------------------------------------
// Artificial-violation regression tests (AC: caught with minimal reproducer)
// ---------------------------------------------------------------------------

fn minimal_repro_context(scenario: &'static str, seed: u64) -> ReproContext {
    let config = SimConfig {
        seed,
        initial_cells: 1,
        max_cells: 1,
        world: WorldConfig::new(8, 8, Fx::ONE).with_chunk_size(4),
        initial_spacing: Fx::from_ratio(2, 1),
        light_uniform_raw: 0,
        nutrients_uniform_raw: 0,
        initial_fuel_raw_per_cell: 0,
        initial_detritus_raw_per_cell: 0,
        ..SimConfig::default()
    };
    ReproContext {
        scenario,
        seed,
        ticks: 1,
        snapshot_tick: 0,
        config,
    }
}

fn assert_repro_contains(message: &str, ctx: &ReproContext, tick: u64) {
    assert!(message.contains("VIT-100 invariant violation"), "{message}");
    assert!(message.contains(&format!("seed={}", ctx.seed)), "{message}");
    assert!(
        message.contains(&format!("scenario={}", ctx.scenario)),
        "{message}"
    );
    assert!(
        message.contains(&format!("first_tick=Some({tick})")),
        "{message}"
    );
    assert!(message.contains("config="), "{message}");
    assert!(
        message.contains("cargo test -p vitagene-scheduler --test proptest_invariants"),
        "{message}"
    );
}

#[test]
fn artificial_audit_violation_is_caught_at_first_tick_with_minimal_repro() {
    let ctx = minimal_repro_context("artificial_audit_violation", 7);
    assert!(check_audit(&ctx, 1, true, 0, 0).is_ok());
    let err = check_audit(&ctx, 1, false, 1, -2).expect_err("unbalanced audit must be rejected");
    assert_repro_contains(&err, &ctx, 1);
    assert!(err.contains("matter_residual_raw=1"), "{err}");
    assert!(err.contains("energy_residual_raw=-2"), "{err}");
}

#[test]
fn artificial_determinism_violation_is_caught_at_first_tick_with_minimal_repro() {
    let ctx = minimal_repro_context("artificial_determinism_violation", 7);
    let hash = [0u8; 32];
    assert!(check_determinism(&ctx, 1, &hash, &hash).is_ok());
    let other = [1u8; 32];
    let err = check_determinism(&ctx, 1, &hash, &other)
        .expect_err("state hash mismatch must be rejected");
    assert_repro_contains(&err, &ctx, 1);
    assert!(err.contains("state_hash determinism mismatch"), "{err}");
    assert!(err.contains(&hash_hex(&hash)), "{err}");
    assert!(err.contains(&hash_hex(&other)), "{err}");
}

#[test]
fn artificial_roundtrip_violation_is_caught_at_first_tick_with_minimal_repro() {
    let ctx = minimal_repro_context("artificial_roundtrip_violation", 7);
    let hash = [2u8; 32];
    assert!(check_roundtrip(&ctx, 1, &hash, &hash).is_ok());
    let other = [3u8; 32];
    let err = check_roundtrip(&ctx, 1, &hash, &other)
        .expect_err("snapshot roundtrip hash mismatch must be rejected");
    assert_repro_contains(&err, &ctx, 1);
    assert!(err.contains("snapshot v2 roundtrip hash mismatch"), "{err}");
}

// ---------------------------------------------------------------------------
// Fixed regression seeds: prom512 / S2 / S3 audit cases
// ---------------------------------------------------------------------------

fn prom512_config() -> SimConfig {
    let mut config = SimConfig {
        seed: REGRESSION_PROM512_SEED,
        initial_cells: 8,
        max_cells: 4096,
        world: WorldConfig::new(32, 32, Fx::ONE).with_chunk_size(16),
        initial_spacing: Fx::from_raw(262_144),
        light_uniform_raw: 65_536,
        nutrients_uniform_raw: 1_572_864,
        toxins_uniform_raw: 0,
        temperature_uniform_raw: 0,
        initial_fuel_raw_per_cell: 0,
        initial_detritus_raw_per_cell: 0,
        ..SimConfig::default()
    };
    config.offspring.mutation_enabled = false;
    config.offspring.mutation_rate_ppm = 0;
    config
}

fn prom512_sim() -> Simulation {
    let asm = G0_ASM.replace("WHEN ENERGY >= 1500", "WHEN ENERGY >= 512");
    Simulation::from_asm(prom512_config(), &asm).expect("prom512 simulation builds")
}

#[test]
fn regression_seed_prom512_audit_closes_through_tick_2143_and_2200() {
    let mut sim = prom512_sim();
    for tick in 1..=2200u64 {
        sim.step().unwrap();
        let audit = sim.audit();
        assert!(
            audit.balanced
                && audit.matter_residual_raw.abs() <= AUDIT_TOLERANCE_RAW
                && audit.energy_residual_raw.abs() <= AUDIT_TOLERANCE_RAW,
            "prom512 seed {} unbalanced at tick {tick}: matter_residual={} energy_residual={} live={} births={} deaths={}",
            REGRESSION_PROM512_SEED,
            audit.matter_residual_raw,
            audit.energy_residual_raw,
            audit.live_cells,
            sim.counters().births,
            sim.counters().deaths
        );
        assert!(audit.live_cells <= sim.config().max_cells);
        if tick == 2143 {
            // VIT-89: G0 now carries a PHN1 cassette, so functional pigment
            // maintenance/antenna effects shift the population trajectory;
            // exact audit closure remains the regression invariant.
            assert_eq!(audit.live_cells, 139);
            assert_eq!(sim.counters().births, 446);
            assert_eq!(sim.counters().deaths, 315);
        }
    }
    assert!(sim.audit().live_cells > 0);
}

fn s2_config() -> SimConfig {
    SimConfig {
        seed: REGRESSION_S2_SEED,
        initial_cells: 8,
        max_cells: 128,
        world: WorldConfig::new(32, 32, Fx::ONE).with_chunk_size(16),
        initial_spacing: Fx::from_raw(262_144),
        light_uniform_raw: 65_536,
        nutrients_uniform_raw: 131_072,
        nutrient_patches: Some(NutrientPatchPattern {
            seed: REGRESSION_S2_SEED,
            count: 4,
            radius: 4,
            inside_raw: 4_194_304,
            outside_raw: 131_072,
        }),
        toxins_uniform_raw: 0,
        temperature_uniform_raw: 0,
        initial_fuel_raw_per_cell: 0,
        initial_detritus_raw_per_cell: 0,
        ..SimConfig::default()
    }
}

fn s3_config() -> SimConfig {
    let mut config = SimConfig {
        seed: REGRESSION_S3_SEED,
        initial_cells: 8,
        max_cells: 128,
        world: WorldConfig::new(32, 32, Fx::ONE).with_chunk_size(16),
        initial_spacing: Fx::from_raw(262_144),
        light_uniform_raw: 0,
        light_cycle: Some(LightCycle {
            period_ticks: 600,
            on_ticks: 480,
            on_level_raw: 65_536,
            off_level_raw: 0,
        }),
        nutrients_uniform_raw: 1_572_864,
        toxins_uniform_raw: 0,
        temperature_uniform_raw: 0,
        initial_fuel_raw_per_cell: 0,
        initial_detritus_raw_per_cell: 0,
        ..SimConfig::default()
    };
    config.offspring.mutation_enabled = false;
    config.offspring.mutation_rate_ppm = 0;
    config
}

fn run_fixed_regression(label: &'static str, config: SimConfig, ticks: u64) -> Simulation {
    let ctx = ReproContext {
        scenario: label,
        seed: config.seed,
        ticks,
        snapshot_tick: 0,
        config: config.clone(),
    };
    config
        .validate()
        .expect("fixed regression config validates");
    let mut a = Simulation::from_asm(config.clone(), G0_ASM).expect("regression sim builds");
    let mut b = Simulation::from_asm(config.clone(), G0_ASM).expect("regression twin builds");
    let mut prev = CounterSnapshot::from_sim(&a);
    check_determinism(&ctx, 0, &a.state_hash(), &b.state_hash()).unwrap();
    for tick in 1..=ticks {
        a.step().expect("regression step");
        b.step().expect("regression twin step");
        check_determinism(&ctx, tick, &a.state_hash(), &b.state_hash()).unwrap();
        let audit = a.audit();
        assert!(
            audit.balanced
                && audit.matter_residual_raw.abs() <= AUDIT_TOLERANCE_RAW
                && audit.energy_residual_raw.abs() <= AUDIT_TOLERANCE_RAW,
            "{label} seed {} unbalanced at tick {tick}: matter_residual={} energy_residual={} live={}",
            config.seed,
            audit.matter_residual_raw,
            audit.energy_residual_raw,
            audit.live_cells
        );
        assert!(audit.live_cells <= config.max_cells);
        validate_observation(&ctx, tick, &a, &mut prev).unwrap();
    }
    a
}

#[test]
fn regression_seed_s2_patchy_nutrients_audit_closes() {
    let sim = run_fixed_regression("regression_s2_patchy_nutrients", s2_config(), 180);
    assert!(sim.audit().balanced);
}

#[test]
fn regression_seed_s3_periodic_stress_audit_closes() {
    let sim = run_fixed_regression("regression_s3_periodic_stress", s3_config(), 600);
    assert!(sim.audit().balanced);
}

// ---------------------------------------------------------------------------
// Boundary-focused snapshot checks (chunk / bond / pending queues)
// ---------------------------------------------------------------------------

#[test]
fn snapshot_roundtrip_at_bond_and_pending_boundaries() {
    // Bond boundary: two adjacent JOIN founders form a bond early; snapshot at
    // ticks 2, 3 and 5 exercises bond slots and pending attach staging.
    let mut bond_config = SimConfig {
        seed: 101,
        initial_cells: 2,
        max_cells: 8,
        world: WorldConfig::new(10, 9, Fx::ONE).with_chunk_size(4),
        initial_spacing: Fx::from_ratio(3, 2),
        light_uniform_raw: 65_536,
        nutrients_uniform_raw: 8 * 65_536,
        ..SimConfig::default()
    };
    bond_config.offspring.mutation_enabled = false;
    bond_config.offspring.mutation_rate_ppm = 0;
    let ctx = ReproContext {
        scenario: "boundary_bond_state",
        seed: bond_config.seed,
        ticks: 5,
        snapshot_tick: 3,
        config: bond_config.clone(),
    };
    let join = assemble(JOIN_ASM).unwrap();
    let mut sim =
        Simulation::new_with_founders(bond_config.clone(), &[join.clone(), join]).unwrap();
    let mut saw_bond = false;
    let mut saw_pending = false;
    for tick in 1..=5u64 {
        sim.step().unwrap();
        if !sim.bonds().is_empty() {
            saw_bond = true;
        }
        if sim.pending_metabolic_count() > 0 {
            saw_pending = true;
        }
        let restored = roundtrip_snapshot(&ctx, &sim, tick).unwrap();
        assert_eq!(restored.bonds().len(), sim.bonds().len());
        assert_eq!(
            restored.pending_metabolic_count(),
            sim.pending_metabolic_count()
        );
    }
    assert!(saw_bond, "JOIN scenario must form at least one bond");
    let _ = saw_pending;

    // Pending-metabolic boundary: G0 queues metabolic intents on 30 Hz ticks
    // (e.g. tick 2/4) that are consumed on 10 Hz ticks (tick 6); snapshot at
    // those ticks must preserve the pending queue and chunk layout.
    let mut g0_config = SimConfig {
        seed: 202,
        initial_cells: 2,
        max_cells: 8,
        world: WorldConfig::new(11, 13, Fx::ONE).with_chunk_size(4),
        initial_spacing: Fx::from_ratio(2, 1),
        light_uniform_raw: 65_536,
        nutrients_uniform_raw: 8 * 65_536,
        ..SimConfig::default()
    };
    g0_config.offspring.mutation_enabled = false;
    g0_config.offspring.mutation_rate_ppm = 0;
    let ctx = ReproContext {
        scenario: "boundary_pending_queues",
        seed: g0_config.seed,
        ticks: 6,
        snapshot_tick: 2,
        config: g0_config.clone(),
    };
    let mut sim = Simulation::from_asm(g0_config, G0_ASM).unwrap();
    let mut saw_pending_g0 = false;
    for tick in 1..=6u64 {
        sim.step().unwrap();
        if sim.pending_metabolic_count() > 0 {
            saw_pending_g0 = true;
        }
        if tick == 2 || tick == 4 || tick == 6 {
            let restored = roundtrip_snapshot(&ctx, &sim, tick).unwrap();
            assert_eq!(
                restored.pending_metabolic_count(),
                sim.pending_metabolic_count()
            );
            assert_eq!(restored.state_hash(), sim.state_hash());
        }
    }
    assert!(
        saw_pending_g0,
        "G0 must queue pending metabolic intents between 30 Hz and 10 Hz ticks"
    );
}

/// Regression test for the VIT-100 finding fixed in VIT-94:
/// `BondPageV2::decode_payload` must accept non-empty bond sections whose
/// canonical bond record is 42 bytes (not reserve 54 per bond).
#[test]
fn snapshot_v2_bond_section_decoder_reproducer() {
    let mut config = SimConfig {
        seed: 404,
        initial_cells: 2,
        max_cells: 4,
        world: WorldConfig::new(10, 9, Fx::ONE).with_chunk_size(4),
        initial_spacing: Fx::from_ratio(3, 2),
        light_uniform_raw: 65_536,
        nutrients_uniform_raw: 8 * 65_536,
        ..SimConfig::default()
    };
    config.offspring.mutation_enabled = false;
    config.offspring.mutation_rate_ppm = 0;
    let join = assemble(JOIN_ASM).unwrap();
    let mut sim = Simulation::new_with_founders(config, &[join.clone(), join]).unwrap();
    sim.step().unwrap();
    sim.step().unwrap();
    assert_eq!(sim.bonds().len(), 1, "reproducer requires an active bond");
    let snapshot = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    let sections = snapshot.encode_sections().unwrap();
    let bond_section = sections
        .iter()
        .find(|section| section.kind == vitagene_protocol::ObjectKind::BondPage)
        .expect("bond section present");
    let decoded =
        vitagene_protocol::snapshot_v2::BondPageV2::decode_payload(&bond_section.canonical_payload)
            .expect("bond section must decode after the 42-byte record fix");
    assert_eq!(decoded, snapshot.bonds);
    assert_eq!(decoded.bonds.len(), 1);
    // Direct v2 DTO restore still preserves the bond state.
    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.bonds().len(), 1);
    assert_eq!(restored.state_hash(), sim.state_hash());
}

#[test]
fn snapshot_roundtrip_handles_chunk_boundaries_and_odd_world_sizes() {
    // Dimensions intentionally not multiples of the chunk size (11x13 / 4).
    let mut config = SimConfig {
        seed: 303,
        initial_cells: 3,
        max_cells: 16,
        world: WorldConfig::new(11, 13, Fx::ONE).with_chunk_size(4),
        initial_spacing: Fx::from_ratio(3, 1),
        light_uniform_raw: 32_768,
        nutrients_uniform_raw: 6 * 65_536,
        ..SimConfig::default()
    };
    config.offspring.mutation_enabled = true;
    config.offspring.mutation_rate_ppm = 250_000;
    let ctx = ReproContext {
        scenario: "boundary_chunk_edges",
        seed: config.seed,
        ticks: 8,
        snapshot_tick: 7,
        config: config.clone(),
    };
    let mut sim = Simulation::new_with_founders(
        config,
        &[assemble(G0_ASM).unwrap(), assemble(G1_ASM).unwrap()],
    )
    .unwrap();
    sim.run_ticks(8).unwrap();
    let restored = roundtrip_snapshot(&ctx, &sim, 8).unwrap();
    let mut original = sim;
    let mut continued = restored;
    for _ in 0..6 {
        original.step().unwrap();
        continued.step().unwrap();
        assert_eq!(continued.state_hash(), original.state_hash());
    }
}

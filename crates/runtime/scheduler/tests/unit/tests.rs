//! Scheduler integration tests (in-crate so private helpers can also be
//! exercised where useful). Tests are intentionally small and fast.

#![allow(clippy::field_reassign_with_default)]

use super::*;
use vitagene_cell::units::u_raw;
use vitagene_cell::{Cell, CellConfig, DeathCause};
use vitagene_chemistry::ChemistryConfig;
use vitagene_core::{CellId, Fx, GenomeId, Tick, Vec2};
use vitagene_evolution::OffspringConfig;
use vitagene_genevm::SenseInputs;
use vitagene_lineage::LineageFate;
use vitagene_protocol::sim::SimFrameV1;
use vitagene_protocol::{BranchId, WorldId};
use vitagene_world::{FieldChannel, World, WorldConfig};

const G0_ASM: &str = include_str!("../../../../../assets/genomes/reference/g0_phototroph.asm");
const G1_ASM: &str = include_str!("../../../../../assets/genomes/reference/g1_dark_response.asm");
const G2_ASM: &str = include_str!("../../../../../assets/genomes/reference/g2_detritivore.asm");
const IDLE_ASM: &str = "GENE Idle\n    HALT\nEND\n";

fn idle_sim(mut config: SimConfig) -> Simulation {
    if config.initial_cells == 0 {
        config.initial_cells = 1;
    }
    Simulation::from_asm(config, IDLE_ASM).expect("idle simulation builds")
}

fn g0_sim(mut config: SimConfig) -> Simulation {
    if config.initial_cells == 0 {
        config.initial_cells = 1;
    }
    Simulation::from_asm(config, G0_ASM).expect("g0 simulation builds")
}

/// Steps one tick and asserts the exact conservation audit closes.
fn step_checked(sim: &mut Simulation) {
    sim.step().unwrap();
    let audit = sim.audit();
    assert!(
        audit.balanced,
        "audit unbalanced at tick {}: matter_residual={} energy_residual={} (heat={} external={} pool={})",
        sim.tick(),
        audit.matter_residual_raw,
        audit.energy_residual_raw,
        audit.heat_raw,
        audit.external_energy_input_raw,
        audit.energy_pool_raw
    );
}

#[test]
fn tick_zero_is_materialized_initial_state_and_hash_is_stable() {
    let config = SimConfig::default();
    config.validate().unwrap();
    let a = g0_sim(config.clone());
    let b = g0_sim(config.clone());
    let c = g0_sim(SimConfig {
        seed: config.seed + 1,
        ..config.clone()
    });

    assert_eq!(a.tick(), Tick::ZERO);
    assert_eq!(a.cells().len(), 8);
    assert_eq!(a.bodies().len(), 8);
    assert_eq!(a.genomes().len(), 1);
    assert_eq!(a.lineage().len(), 1);
    assert_eq!(a.bonds().len(), 0);
    assert_eq!(a.counters().ticks_stepped, 0);
    assert_eq!(a.counters().vm_ticks, 0);
    assert_eq!(a.metrics().len(), 0);
    assert!(a.last_metrics().is_none());
    assert_eq!(a.replay_log().total_records(), 1);

    let audit = a.audit();
    assert_eq!(audit.tick, Tick::ZERO);
    assert_eq!(audit.live_cells, 8);
    assert_eq!(audit.matter_residual_raw, 0);
    assert_eq!(audit.energy_residual_raw, 0);
    assert_eq!(audit.external_energy_input_raw, 0);
    assert_eq!(audit.heat_raw, 0);
    assert!(audit.balanced);
    assert!(audit.bounds.is_some());
    // Default initial cell state: 512u energy, 8q B, 4q M per cell.
    for cell in a.cells().iter() {
        assert_eq!(cell.energy_raw, u_raw(512));
        assert_eq!(cell.b_raw, 8 * 65_536);
        assert_eq!(cell.m_raw, 4 * 65_536);
        assert_eq!(cell.birth_depth, 0);
        assert_eq!(cell.birth_tick, Tick::ZERO);
    }
    assert_eq!(
        audit.matter_by_resource[2],
        8 * 8 * 65_536,
        "8 cells x 8q biomass"
    );
    assert_eq!(
        audit.matter_by_resource[3],
        8 * 4 * 65_536,
        "8 cells x 4q membrane"
    );

    assert_eq!(a.state_hash(), b.state_hash());
    assert_eq!(a.state_hash_hex().len(), 64);
    assert_ne!(
        a.state_hash(),
        c.state_hash(),
        "seed must affect the tick-0 hash"
    );
    assert_eq!(a.state_hash_hex(), a.state_hash_hex());
}

#[test]
fn first_processed_tick_is_one_and_cadences_follow_is_due() {
    let mut sim = idle_sim(SimConfig {
        initial_cells: 1,
        ..SimConfig::default()
    });
    assert_eq!(sim.tick(), Tick::ZERO);
    assert_eq!(sim.counters().physics_steps, 0);

    // Tick 1: physics + maintenance only; no VM/metabolism/chemistry/stats.
    step_checked(&mut sim);
    assert_eq!(sim.tick(), Tick(1));
    let c = sim.counters();
    assert_eq!(c.ticks_stepped, 1);
    assert_eq!(c.physics_steps, 1);
    assert_eq!(c.chemistry_steps, 0);
    assert_eq!(c.vm_ticks, 0);
    assert_eq!(c.metabolism_steps, 0);
    assert_eq!(c.evolution_steps, 0);
    assert_eq!(c.stats_samples, 0);

    // Tick 2: first 30 Hz VM/action/evolution tick.
    step_checked(&mut sim);
    assert_eq!(sim.tick(), Tick(2));
    assert_eq!(sim.counters().vm_ticks, 1);
    assert_eq!(sim.counters().evolution_steps, 1);
    assert_eq!(sim.counters().chemistry_steps, 0);
    assert_eq!(sim.counters().metabolism_steps, 0);

    // Tick 3: first 20 Hz chemistry step.
    step_checked(&mut sim);
    assert_eq!(sim.counters().chemistry_steps, 1);
    let report = sim.last_chemistry_report().expect("chemistry report");
    assert!(report.is_conserved());
    assert!(report.diffusion_applied);

    // Tick 6: first 10 Hz metabolic tick.
    sim.run_ticks(3).unwrap();
    assert_eq!(sim.tick(), Tick(6));
    assert_eq!(sim.counters().chemistry_steps, 2);
    assert_eq!(sim.counters().vm_ticks, 3);
    assert_eq!(sim.counters().evolution_steps, 3);
    assert_eq!(sim.counters().metabolism_steps, 1);
    assert_eq!(sim.counters().physics_steps, 6);
    assert_eq!(sim.counters().stats_samples, 0);
    assert!(sim.audit().balanced);

    // Tick 60: first 1 Hz statistics sample.
    for _ in 6..60 {
        step_checked(&mut sim);
    }
    assert_eq!(sim.tick(), Tick(60));
    assert_eq!(sim.counters().chemistry_steps, 20);
    assert_eq!(sim.counters().vm_ticks, 30);
    assert_eq!(sim.counters().evolution_steps, 30);
    assert_eq!(sim.counters().metabolism_steps, 10);
    assert_eq!(sim.counters().physics_steps, 60);
    assert_eq!(sim.counters().stats_samples, 1);
    assert_eq!(sim.metrics().len(), 1);
    let metrics = sim.last_metrics().expect("metrics at 1 Hz");
    assert_eq!(metrics.tick, Tick(60));
    assert_eq!(metrics.cell_count, 1);
    assert_eq!(metrics.unique_genomes, 1);
    assert!(metrics.field_totals.iter().any(|t| t.field_id == 0));
    // Running to tick 120 records a second sample.
    for _ in 60..120 {
        step_checked(&mut sim);
    }
    assert_eq!(sim.counters().stats_samples, 2);
    assert_eq!(sim.metrics().len(), 2);
}

#[test]
fn deterministic_rerun_same_hash_and_different_seed_differs() {
    // Same seed/config/ticks -> identical hash at tick 0, 60 and 120.
    let mut config = SimConfig::default();
    config.initial_cells = 4;
    config.seed = 1234;
    let mut a = g0_sim(config.clone());
    let mut b = g0_sim(config.clone());
    assert_eq!(a.state_hash(), b.state_hash());
    a.run_ticks(60).unwrap();
    b.run_ticks(60).unwrap();
    assert_eq!(a.state_hash(), b.state_hash());
    a.run_ticks(60).unwrap();
    b.run_ticks(60).unwrap();
    assert_eq!(a.state_hash(), b.state_hash());
    assert_eq!(a.tick(), Tick(120));

    let mut c = g0_sim(SimConfig {
        seed: 1235,
        ..config
    });
    c.run_ticks(120).unwrap();
    assert_ne!(a.state_hash(), c.state_hash());
    assert_eq!(a.counters(), b.counters());
}

#[test]
fn vm_energy_conservation_no_double_charge() {
    let mut config = SimConfig::default();
    config.initial_cells = 1;
    let mut sim = idle_sim(config);
    let start_energy = i64::from(u_raw(512));
    assert_eq!(
        sim.cells()
            .get(vitagene_core::CellId(1))
            .unwrap()
            .energy_raw as i64,
        start_energy
    );

    // Tick 1: maintenance 1u = 256 raw; VM not due.
    step_checked(&mut sim);
    let after1 = i64::from(
        sim.cells()
            .get(vitagene_core::CellId(1))
            .unwrap()
            .energy_raw,
    );
    assert_eq!(after1, start_energy - 256);
    assert_eq!(sim.counters().maintenance_paid_raw, 256);
    assert_eq!(sim.counters().vm_energy_spent_raw, 0);
    assert_eq!(sim.heat_raw(), 256);

    // Tick 2: VM activation 1u + HALT 1u = 2u = 512 raw; maintenance 1u = 256.
    step_checked(&mut sim);
    let id = vitagene_core::CellId(1);
    let cell = sim.cells().get(id).unwrap();
    assert_eq!(cell.energy_raw as i64, start_energy - 4 * 256);
    assert_eq!(sim.counters().vm_energy_spent_raw, 512);
    assert_eq!(sim.counters().maintenance_paid_raw, 512);
    assert_eq!(sim.heat_raw(), 1024);
    assert_eq!(sim.counters().vm_ticks, 1);
    assert_eq!(
        sim.counters().vm_instructions,
        1,
        "one HALT instruction executes"
    );
    assert_eq!(sim.counters().vm_faults, 0);
    // VM state fuel reflects post-VM fuel before maintenance of the same tick:
    // start - tick1 maintenance (256) - VM cost (512) = 130304 raw.
    assert_eq!(
        sim.vm_state(id).unwrap().fuel,
        (start_energy - 3 * 256) as i32
    );
    // Energy removed from the cell equals heat recorded (no double charge).
    let audit = sim.audit();
    assert_eq!(audit.energy_residual_raw, 0);
    assert_eq!(audit.matter_residual_raw, 0);
    assert!(audit.balanced);
    assert_eq!(audit.heat_raw, start_energy - audit.cell_free_energy_raw);
}

#[test]
fn first_division_of_g0_phototroph_within_120_ticks_and_audit_closes() {
    let mut config = SimConfig::default();
    config.initial_cells = 1;
    let mut sim = g0_sim(config);
    let mut first_birth = None;
    for _ in 0..120 {
        step_checked(&mut sim);
        if first_birth.is_none() && sim.counters().births > 0 {
            first_birth = Some(sim.tick());
        }
    }
    let first_birth = first_birth.expect("G0 must divide within 120 ticks");
    assert_eq!(first_birth, Tick(104));
    assert!(sim.counters().replication_starts >= 1);
    assert!(sim.counters().division_attempts >= 1);
    assert!(sim.counters().replication_rejections >= 1);
    assert_eq!(
        sim.counters().births,
        1,
        "single cell world has one birth in 120 ticks"
    );
    assert_eq!(sim.cells().len(), 2);
    assert_eq!(sim.genomes().len(), 1, "no mutation by default");
    assert_eq!(sim.lineage().len(), 1);
    let depths: Vec<u32> = sim.cells().iter().map(|c| c.birth_depth).collect();
    assert!(depths.contains(&0) && depths.contains(&1));
    let child = sim
        .cells()
        .iter()
        .find(|c| c.birth_depth == 1)
        .expect("child depth 1");
    assert_eq!(child.birth_tick, first_birth);
    assert_eq!(
        child.age_at(sim.tick()),
        sim.tick().get() - first_birth.get()
    );
    let audit = sim.audit();
    assert!(audit.balanced);
    assert!(
        audit.external_energy_input_raw > 0,
        "photosynthesis consumed light"
    );
    assert!(audit.heat_raw > 0);
    assert!(sim.last_chemistry_report().is_some());
}

#[test]
fn full_world_expires_copy_reserves_before_rejecting_ready_divisions() {
    use vitagene_cell::LifecycleState;

    let mut sim = idle_sim(SimConfig {
        initial_cells: 5,
        max_cells: 5,
        ..SimConfig::default()
    });
    // Stale IDs, active cells and expired copies precede, separate and
    // follow the two requests that are still ready on evolution tick 2.
    let ids: Vec<_> = sim.cells.ids().collect();
    for (index, &id) in ids.iter().enumerate() {
        if index != 2 {
            sim.cells.get_mut(id).unwrap().lifecycle = LifecycleState::ReadyToDivide {
                started_tick: Tick(0),
                ready_tick: Tick(1),
                expires_tick: Tick(if index % 2 == 0 { 2 } else { 10 }),
                genome_len_instructions: 1,
                duration_ticks: 1,
                reserved_b_raw: 8 * Fx::ONE_RAW,
                reserved_m_raw: 4 * Fx::ONE_RAW,
            };
        }
        sim.divide_requests.insert(id);
        sim.reservations.ensure_division(id, Tick(0), 1).unwrap();
    }
    sim.divide_requests.insert(CellId(u64::MAX));
    let rng = sim.rng_mutation;
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(sim.counters().division_attempts, 2);
    assert_eq!(sim.counters().division_rejections, 2);
    assert_eq!(sim.reservations.released_count(), 5);
    assert_eq!(sim.counters().births, 0);
    assert_eq!(sim.rng_mutation, rng);
    assert!(sim.reservations.is_empty() && sim.divide_requests.is_empty());
    for (index, &id) in ids.iter().enumerate() {
        let cell = sim.cells.get(id).unwrap();
        assert_eq!(cell.is_ready_to_divide(), index % 2 != 0);
        assert_eq!(
            cell.reserved_m_raw(),
            if index % 2 == 0 { 0 } else { 4 * Fx::ONE_RAW }
        );
    }
}

#[test]
fn division_at_capacity_preserves_mutation_stream_and_releases_only_rejected_requests() {
    for cap in [8, 9] {
        let mut sim = g0_sim(SimConfig {
            initial_cells: 8,
            max_cells: cap,
            offspring: OffspringConfig::with_mutation(1_000_000),
            ..SimConfig::default()
        });
        let initial_rng = sim.rng_mutation;
        for _ in 0..120 {
            step_checked(&mut sim);
            if sim.counters().division_attempts > 0 {
                break;
            }
        }
        let births = u64::from(cap - 8);
        assert_eq!(sim.counters().division_attempts, 8);
        assert_eq!(sim.counters().births, births);
        assert_eq!(sim.counters().division_rejections, 8 - births);
        assert_eq!(sim.rng_mutation == initial_rng, births == 0);
        assert_eq!(sim.reservation_ledger().settled_count(), births);
        assert_eq!(sim.reservation_ledger().released_count(), 8 - births);
        assert!(sim.reservation_ledger().is_empty());
        assert!(sim.divide_requests.is_empty());
        assert_eq!(sim.cells().len(), cap as usize);
        let snapshot = sim.to_snapshot_v2_complete(crate::HOST_WORLD_ID).unwrap();
        let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
        let stream = sim.rng_mutation;
        for _ in 0..6 {
            step_checked(&mut sim);
            step_checked(&mut restored);
            assert_eq!(sim.state_hash(), restored.state_hash());
            assert_eq!(sim.counters(), restored.counters());
        }
        assert!(sim.counters().division_rejections > 8 - births);
        assert_eq!(sim.rng_mutation, stream);
    }
}

#[test]
fn g0_eight_cells_default_world_divides_by_tick_120_and_stays_balanced() {
    let mut sim = g0_sim(SimConfig::default());
    for tick in 1..=120 {
        step_checked(&mut sim);
        assert_eq!(sim.counters().births, if tick < 104 { 0 } else { 8 });
    }
    assert_eq!(sim.tick(), Tick(120));
    assert_eq!(
        sim.counters().births,
        8,
        "every founder divides by tick 120"
    );
    assert_eq!(sim.cells().len(), 16);
    assert_eq!(sim.counters().deaths, 0);
    let audit = sim.audit();
    assert!(audit.balanced);
    assert_eq!(audit.matter_residual_raw, 0);
    assert_eq!(audit.energy_residual_raw, 0);
}

#[test]
fn mutation_enabled_interns_child_genome_and_registers_lineage() {
    let mut config = SimConfig::default();
    config.initial_cells = 1;
    config.offspring = OffspringConfig::with_mutation(1_000_000);
    let mut sim = g0_sim(config);
    for _ in 0..110 {
        step_checked(&mut sim);
    }
    assert!(sim.counters().births >= 1);
    assert!(sim.counters().mutation_events >= 1);
    assert!(sim.genomes().len() >= 2);
    assert!(sim.lineage().len() >= 2);
    let mutated_child = sim
        .cells()
        .iter()
        .find(|c| c.birth_depth == 1 && c.genome != sim.lineage().iter().next().unwrap().genome_id)
        .expect("mutated child with new genome id");
    let record = sim
        .lineage()
        .record(mutated_child.genome)
        .expect("lineage record");
    assert_eq!(record.birth_depth, 1);
    assert!(!record.mutation_kind.is_origin());
    assert_eq!(record.parent_genome_ids.len(), 1);
    assert_eq!(record.tick, mutated_child.birth_tick);
    assert_eq!(record.cell_id, mutated_child.id);
    assert!(record.genome_digest.is_some());
    assert!(sim.audit().balanced);
}

#[test]
fn death_returns_resources_to_detritus_and_fields_and_audit_closes() {
    let mut config = SimConfig::default();
    config.initial_cells = 1;
    // 3u start: tick 1 maintenance 1u -> 2u; tick 2 VM HALT costs 2u -> 0u;
    // tick 2 maintenance cannot be paid -> death by MaintenanceUnpaid.
    config.cell = CellConfig {
        initial_energy_raw: 3 * 256,
        ..CellConfig::default()
    };
    let mut sim = idle_sim(config.clone());
    let initial_audit = sim.audit();
    let detritus_before: i64 = sim.organic_detritus().iter().sum();
    assert_eq!(sim.cells().len(), 1);
    step_checked(&mut sim);
    assert_eq!(sim.cells().len(), 1);
    step_checked(&mut sim);
    assert_eq!(sim.tick(), Tick(2));
    assert_eq!(sim.cells().len(), 0);
    assert_eq!(sim.bodies().len(), 0);
    assert_eq!(sim.counters().deaths, 1);
    assert_eq!(sim.counters().last_death_tick, Some(Tick(2)));
    assert_eq!(sim.counters().last_birth_tick, None);
    assert_eq!(
        sim.lineage().iter().next().unwrap().fate,
        LineageFate::Extinct
    );
    let detritus_after: i64 = sim.organic_detritus().iter().sum();
    assert_eq!(
        detritus_after - detritus_before,
        12 * 65_536,
        "B=8q + M=4q returned to detritus as 12q"
    );
    let audit = sim.audit();
    assert!(audit.balanced);
    assert_eq!(audit.matter_residual_raw, 0);
    assert_eq!(audit.energy_residual_raw, 0);
    assert_eq!(audit.cell_free_energy_raw, 0);
    assert_eq!(audit.live_cells, 0);
    assert!(audit.bounds.is_none());
    // All initial free energy (3u) of the dead cell was spent on maintenance
    // + VM and recorded as heat; death had zero remaining energy to add.
    assert_eq!(audit.heat_raw, 3 * 256);
    assert_eq!(audit.heat_raw - initial_audit.heat_raw, 3 * 256);
    assert_eq!(
        audit.matter_by_resource[4],
        initial_audit.matter_by_resource[2] + initial_audit.matter_by_resource[3]
    );
    assert_eq!(sim.counters().maintenance_paid_raw, 256);
    assert_eq!(sim.counters().vm_energy_spent_raw, 2 * 256);
    let summary = sim.summary();
    assert_eq!(summary.deaths, 1);
    assert_eq!(summary.live_cells, 0);
    assert!(summary.balanced);
}

#[test]
fn mass_death_field_overflow_preserves_the_last_cell_and_both_ledgers() {
    for (channel, amount) in [(FieldChannel::Nutrients, 11), (FieldChannel::Toxins, 13)] {
        let mut sim = idle_sim(SimConfig::default());
        let ids: Vec<_> = sim.cells.ids().collect();
        let last = *ids.last().unwrap();
        let position = sim.cells.get(last).unwrap().position;
        let (x, y, _) = field_cell_coords(sim.world(), position);
        let accepted = i32::try_from(ids.len() - 1).unwrap();
        // All but one death fit. X overflow must not return N either.
        sim.world
            .set_field(channel, x, y, Fx::from_raw(i32::MAX - accepted * amount));
        for id in ids {
            let cell = sim.cells.get_mut(id).unwrap();
            cell.energy_raw = 0;
            cell.n_raw = 11;
            cell.x_raw = 13;
            cell.f_raw = 17;
            cell.position = position;
            sim.bodies.iter_mut().find(|b| b.id == id).unwrap().pos = position;
            sim.world.move_cell(id, position).unwrap();
        }
        sim.weighted_matter_sum = sim.recompute_weighted_matter_sum();
        let baseline = sim.audit();
        sim.initial_matter_raw = baseline.matter_total_raw;
        sim.initial_energy_pool_raw = baseline.energy_pool_raw;
        assert!(sim.audit().balanced);

        assert!(matches!(sim.step(), Err(SimError::Overflow("field"))));
        assert_eq!(sim.counters().deaths, accepted as u64);
        assert_eq!(sim.world.get_field(channel, x, y).raw(), i32::MAX);
        assert!(
            sim.cells.contains(last),
            "lost cell on {channel:?} overflow"
        );
        assert_eq!(sim.cells.len(), 1);
        assert_eq!(sim.bodies.len(), 1);
        assert_eq!(sim.bodies[0].id, last);
        assert_eq!(sim.world.cell_position(last), Some(position));
        assert!(sim.vm_states.contains_key(&last));
        let before_retry = sim.audit();
        assert!(before_retry.balanced);
        let hash = sim.state_hash();
        assert!(matches!(
            sim.kill_cell(last, DeathCause::Environmental),
            Err(SimError::Overflow("field"))
        ));
        assert_eq!(sim.state_hash(), hash);
        assert_eq!(sim.audit(), before_retry);
    }
}

#[test]
fn explicit_kill_cell_with_fuel_returns_detritus_and_heat() {
    // Run G0 until B and M capacities are full and F accumulates (> 0), then
    // kill it explicitly: F -> D loses 16u/q potential as recorded heat.
    let mut config = SimConfig::default();
    config.initial_cells = 1;
    let mut sim = g0_sim(config);
    sim.run_ticks(100).unwrap();
    let id = vitagene_core::CellId(1);
    let f_before = sim.cells().get(id).unwrap().f_raw;
    assert!(
        f_before > 0,
        "cell should hold free F after capacities fill"
    );
    assert_eq!(sim.counters().births, 0, "no division by tick 100");
    let before = sim.audit();
    let outcome = sim
        .kill_cell(id, DeathCause::Environmental)
        .unwrap()
        .unwrap();
    assert!(outcome.is_conserved());
    assert_eq!(outcome.cause, DeathCause::Environmental);
    assert!(outcome.heat_raw > 0);
    let after = sim.audit();
    assert!(after.balanced);
    assert_eq!(after.matter_residual_raw, 0);
    assert_eq!(after.energy_residual_raw, 0);
    assert_eq!(after.live_cells, 0);
    assert_eq!(sim.counters().deaths, 1);
    assert_eq!(
        after.heat_raw - before.heat_raw,
        outcome.heat_raw,
        "death heat recorded exactly once"
    );
    assert!(
        sim.kill_cell(id, DeathCause::Environmental)
            .unwrap()
            .is_none(),
        "second kill returns None (no double release)"
    );
}

#[test]
fn action_conflict_two_cells_same_field_cell_order_independent() {
    // Field cells are 4 world units wide; both cells sit in field cell (0,0)
    // which holds exactly 1q of nutrients. Both try to ABSORB 1q on the same
    // metabolic tick; CellId(1) wins (priority tie -> CellId ascending).
    let genome = "GENE Grab\n    ABSORB 0, 1\nEND\n";
    let mut base = SimConfig::default();
    base.initial_cells = 0;
    base.world = WorldConfig::new(8, 8, Fx::from_int(4)).with_chunk_size(8);
    base.light_uniform_raw = 0;
    base.nutrients_uniform_raw = 65_536; // exactly 1q per field cell
    base.initial_spacing = Fx::from_int(1);
    let p1 = Vec2::new(Fx::from_raw(131_072), Fx::from_raw(131_072)); // 2.0, 2.0
    let p2 = Vec2::new(Fx::from_raw(240_000), Fx::from_raw(131_072)); // ~3.66, 2.0 -> same field cell (0,0)

    let mut sim = Simulation::from_asm(base.clone(), genome).unwrap();
    let g = sim.genomes().iter().next().unwrap().0;
    let c1 = sim.spawn_cell_at(g, p1).unwrap();
    let c2 = sim.spawn_cell_at(g, p2).unwrap();
    assert_eq!((c1.raw(), c2.raw()), (1, 2));
    assert_eq!(sim.counters().ticks_stepped, 0);

    for _ in 0..6 {
        step_checked(&mut sim);
    }
    assert_eq!(sim.tick(), Tick(6));
    let n1 = sim.cells().get(c1).unwrap().n_raw;
    let n2 = sim.cells().get(c2).unwrap().n_raw;
    assert_eq!(n1, 65_536, "lower CellId absorbs the full 1q");
    assert_eq!(
        n2, 0,
        "second cell is rejected atomically (no partial/free gain)"
    );
    let nutrients = sim.world().get_field(FieldChannel::Nutrients, 0, 0).raw();
    assert_eq!(nutrients, 0);
    assert_eq!(sim.counters().metabolic_applied, 1);
    assert!(sim.counters().metabolic_rejected >= 1);
    assert!(sim.audit().balanced);

    // Reversing physical placement while keeping CellIds identical must not
    // change the outcome: CellId(1) still wins, CellId(2) gets nothing.
    let mut sim_rev = Simulation::from_asm(base, genome).unwrap();
    let g = sim_rev.genomes().iter().next().unwrap().0;
    let d1 = sim_rev.spawn_cell_at(g, p2).unwrap();
    let d2 = sim_rev.spawn_cell_at(g, p1).unwrap();
    for _ in 0..6 {
        step_checked(&mut sim_rev);
    }
    assert_eq!(sim_rev.cells().get(d1).unwrap().n_raw, 65_536);
    assert_eq!(sim_rev.cells().get(d2).unwrap().n_raw, 0);
    let total_absorbed_rev =
        sim_rev.cells().get(d1).unwrap().n_raw + sim_rev.cells().get(d2).unwrap().n_raw;
    assert_eq!(total_absorbed_rev, 65_536);
}

#[test]
fn chemistry_cadence_diffusion_conserves_fields() {
    let mut config = SimConfig::default();
    config.initial_cells = 0;
    // Ramp from 4096 raw at x=0 (4096 per field cell, clamped to 1.0 = 65536).
    config.light_uniform_raw = 4096;
    config.light_gradient_raw_per_cell = 4096;
    let mut sim = Simulation::from_asm(config, G0_ASM).unwrap();
    let before_total = sim.world().field_total_raw(FieldChannel::Light);
    let before_x0 = sim.world().get_field(FieldChannel::Light, 0, 0).raw();
    let before_x1 = sim.world().get_field(FieldChannel::Light, 1, 0).raw();
    let before_last = sim
        .world()
        .get_field(FieldChannel::Light, sim.world().width_cells() - 1, 0)
        .raw();
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(
        sim.counters().chemistry_steps,
        0,
        "no chemistry before tick 3"
    );
    step_checked(&mut sim);
    assert_eq!(sim.counters().chemistry_steps, 1);
    let report = *sim.last_chemistry_report().unwrap();
    assert!(report.is_conserved());
    assert!(report.diffusion_applied);
    let after_total = sim.world().field_total_raw(FieldChannel::Light);
    assert_eq!(
        before_total, after_total,
        "diffusion conserves the Light field total"
    );
    let after_x0 = sim.world().get_field(FieldChannel::Light, 0, 0).raw();
    let after_x1 = sim.world().get_field(FieldChannel::Light, 1, 0).raw();
    let after_last = sim
        .world()
        .get_field(FieldChannel::Light, sim.world().width_cells() - 1, 0)
        .raw();
    assert_ne!(
        before_x0, after_x0,
        "low edge should gain from its neighbour"
    );
    // On a linear ramp interior cells have zero second difference, so the
    // Jacobi diffusion stencil leaves x=1..width-2 unchanged; the toroidal
    // wrap edges x=0 and x=width-1 carry all the flux.
    assert_eq!(before_x1, after_x1, "linear ramp interior is stationary");
    assert_ne!(
        before_last, after_last,
        "high edge should lose toward its neighbour"
    );
    assert!(sim.audit().balanced);
}

#[test]
fn snapshot_frame_validates_encodes_and_roundtrips() {
    let mut sim = g0_sim(SimConfig::default());
    sim.run_ticks(120).unwrap();
    let world_id = WorldId::from_u128(0x1234);
    let branch_id = BranchId::from_u128(0x5678);
    let frame = sim
        .snapshot_frame(9, world_id, branch_id, 120)
        .expect("frame builds");
    frame.validate().unwrap();
    assert_eq!(frame.tick, 120);
    assert_eq!(frame.cells.len(), sim.cells().len());
    assert_eq!(frame.cells.len(), 16);
    assert_eq!(frame.summary.cell_count as usize, frame.cells.len());
    assert_eq!(frame.summary.bond_count as usize, 0);
    assert_eq!(frame.summary.field_tile_count, 0);
    assert_eq!(frame.summary.max_birth_depth, 1);
    assert!(frame.summary.median_birth_depth_q16_16.is_some());
    assert!(frame.cells.windows(2).all(|w| w[0].cell_id < w[1].cell_id));
    let encoded = frame.encode().unwrap();
    let decoded = SimFrameV1::decode(&encoded).unwrap();
    assert_eq!(decoded, frame);
    assert_eq!(frame.encode().unwrap(), encoded);
    // frame_id 0 is invalid.
    assert!(sim.snapshot_frame(0, world_id, branch_id, 120).is_err());
    // At tick 0 with no cells, empty frame is valid.
    let mut empty_cfg = SimConfig::default();
    empty_cfg.initial_cells = 0;
    let empty = Simulation::from_asm(empty_cfg, G0_ASM).unwrap();
    let empty_frame = empty.snapshot_frame(1, world_id, branch_id, 0).unwrap();
    assert!(empty_frame.cells.is_empty());
    assert_eq!(empty_frame.summary.median_birth_depth_q16_16, None);
}

#[test]
fn config_validation_rejects_bad_configs() {
    let mut cfg = SimConfig::default();
    cfg.max_cells = 0;
    assert!(matches!(cfg.validate(), Err(SimConfigError::ZeroMaxCells)));
    let mut cfg = SimConfig::default();
    cfg.initial_cells = 100;
    cfg.max_cells = 10;
    assert!(matches!(
        cfg.validate(),
        Err(SimConfigError::InitialCellsExceedMax { .. })
    ));
    let mut cfg = SimConfig::default();
    cfg.light_uniform_raw = 70_000;
    assert!(matches!(
        cfg.validate(),
        Err(SimConfigError::InvalidLight(_))
    ));
    let mut cfg = SimConfig::default();
    cfg.nutrients_uniform_raw = -1;
    assert!(matches!(
        cfg.validate(),
        Err(SimConfigError::NegativeFieldValue(_))
    ));
    let mut cfg = SimConfig::default();
    cfg.chemistry = cfg
        .chemistry
        .with_decay_rate(FieldChannel::Nutrients, Fx::from_raw(256));
    assert!(matches!(
        cfg.validate(),
        Err(SimConfigError::MatterDecayUnsupported)
    ));
    let mut cfg = SimConfig::default();
    cfg.chemistry =
        ChemistryConfig::default().with_diffusion_rate(FieldChannel::Light, Fx::from_int(2));
    assert!(cfg.validate().is_err(), "chemistry validates rate range");
    let mut cfg = SimConfig::default();
    cfg.cadence.genevm_hz = 60;
    cfg.cadence.perception_hz = 30;
    assert!(matches!(
        cfg.validate(),
        Err(SimConfigError::InvalidCadence(_))
    ));
    let mut cfg = SimConfig::default();
    cfg.cadence.physics_hz = 30;
    assert!(matches!(
        cfg.validate(),
        Err(SimConfigError::InvalidCadence(_))
    ));
    let mut cfg = SimConfig::default();
    cfg.offspring = OffspringConfig::with_mutation(vitagene_evolution::MUTATION_RATE_SCALE + 1);
    assert!(cfg.validate().is_err());
    let mut cfg = SimConfig::default();
    cfg.vm.instructions_per_tick = 0;
    assert!(matches!(
        cfg.validate(),
        Err(SimConfigError::InvalidVmConfig)
    ));
}

#[test]
fn spawn_cell_at_is_tick_zero_only_and_requires_known_genome() {
    let mut cfg = SimConfig::default();
    cfg.initial_cells = 0;
    let mut sim = Simulation::from_asm(cfg, G0_ASM).unwrap();
    let g = sim.genomes().iter().next().unwrap().0;
    assert!(
        sim.spawn_cell_at(vitagene_core::GenomeId(999), Vec2::ZERO)
            .is_err()
    );
    let id = sim
        .spawn_cell_at(g, Vec2::new(Fx::from_int(2), Fx::from_int(2)))
        .unwrap();
    assert_eq!(id.raw(), 1);
    sim.step().unwrap();
    assert!(
        sim.spawn_cell_at(g, Vec2::new(Fx::from_int(3), Fx::from_int(3)))
            .is_err()
    );
}

#[test]
fn sense_channels_expose_energy_light_biomass_for_promoters() {
    // Direct unit check of channel mapping used by promoters.
    let sim = g0_sim(SimConfig::default());
    let cell = sim.cells().iter().next().unwrap();
    let inputs = sim.sense_inputs(cell.id).unwrap();
    let energy = vitagene_genome::Channel::Energy.as_u8() as usize;
    assert_eq!(
        inputs.channels[energy],
        cell.energy_raw * 256,
        "ENERGY channel is cell energy in Q16.16 u"
    );
    let biomass = vitagene_genome::Channel::Biomass.as_u8() as usize;
    assert_eq!(inputs.channels[biomass], cell.b_raw);
    let light = vitagene_genome::Channel::Light.as_u8() as usize;
    assert_eq!(
        inputs.channels[light], 65_536,
        "default uniform light = 1.0"
    );
    let nutrients = vitagene_genome::Channel::Nutrients.as_u8() as usize;
    assert_eq!(
        inputs.channels[nutrients],
        24 * 65_536,
        "default nutrients = 24q"
    );
    let neighbors = vitagene_genome::Channel::Neighbors.as_u8() as usize;
    assert_eq!(
        inputs.channels[neighbors], 0,
        "founders spaced 4 > 3*radius"
    );
}

#[test]
fn library_is_deterministic_with_populated_pending_state_hashes() {
    // Verify that state hashes at non-metabolic ticks (where pending
    // metabolic envelopes exist) are deterministic across runs.
    let mut cfg = SimConfig::default();
    cfg.initial_cells = 2;
    let mut a = g0_sim(cfg.clone());
    let mut b = g0_sim(cfg);
    for _ in 0..4 {
        a.step().unwrap();
        b.step().unwrap();
    }
    assert_eq!(a.tick(), Tick(4));
    assert!(
        a.pending_metabolic_count() > 0,
        "tick 4 has pending VM intents"
    );
    assert_eq!(a.state_hash(), b.state_hash());
    // Different construction paths with identical state (from_asm twice) agree.
    assert_eq!(a.state_hash_hex(), b.state_hash_hex());
}

#[test]
fn g1_under_light_grows_and_divides_with_closed_audit() {
    let mut config = SimConfig::default();
    config.initial_cells = 1;
    let mut sim = Simulation::from_asm(config, G1_ASM).expect("G1 assembles and builds");
    let genomes = sim.genomes();
    let first = genomes.iter().next().map(|(_, g)| g).unwrap();
    assert_eq!(first.instruction_count(), 12);
    assert_eq!(first.genes.len(), 3);
    let initial_energy = sim.cells().iter().next().expect("founder cell").energy_raw;
    for _ in 0..200 {
        step_checked(&mut sim);
    }
    assert!(
        sim.counters().births >= 1,
        "G1 must divide under full light; counters={:?}",
        sim.counters()
    );
    assert!(sim.cells().len() >= 2);
    assert!(sim.counters().deaths == 0);
    assert!(sim.audit().external_energy_input_raw > 0);
    assert!(sim.audit().cell_free_energy_raw >= i64::from(initial_energy));
    assert!(sim.audit().balanced);
}

#[test]
fn g1_darkness_saves_energy_and_survives_longer_than_g0() {
    let dark = SimConfig {
        initial_cells: 1,
        light_uniform_raw: 0,
        nutrients_uniform_raw: 0,
        ..SimConfig::default()
    };

    let mut g0 = Simulation::from_asm(dark.clone(), G0_ASM).expect("G0 builds");
    let mut g0_death = None;
    for _ in 0..600 {
        step_checked(&mut g0);
        if g0.cells().is_empty() {
            g0_death = g0.counters().last_death_tick;
            break;
        }
    }
    let g0_death = g0_death.expect("G0 starves in darkness");
    let g0_vm_spent = g0.counters().vm_energy_spent_raw;

    let mut g1 = Simulation::from_asm(dark, G1_ASM).expect("G1 builds");
    let mut g1_death = None;
    for _ in 0..600 {
        step_checked(&mut g1);
        if g1.cells().is_empty() {
            g1_death = g1.counters().last_death_tick;
            break;
        }
    }
    let g1_death = g1_death.expect("G1 starves in darkness");
    let g1_vm_spent = g1.counters().vm_energy_spent_raw;

    assert!(
        g1_death > Tick(g0_death.get() + 100),
        "G1 should idle far longer than G0: g0_death={g0_death:?} g1_death={g1_death:?}"
    );
    assert!(
        g1_vm_spent < g0_vm_spent,
        "G1 should spend less VM energy: g0={g0_vm_spent} g1={g1_vm_spent}"
    );
    assert!(g0.audit().balanced && g1.audit().balanced);
    assert_eq!(g1.audit().matter_residual_raw, 0);
    assert_eq!(g1.audit().energy_residual_raw, 0);
}

#[test]
fn g1_dim_light_branch_idles_without_reactions() {
    let mut config = SimConfig::default();
    config.initial_cells = 1;
    config.light_uniform_raw = 6_554; // 0.1: promoter active, body threshold 0.25 not met
    config.nutrients_uniform_raw = 0;
    let mut sim = Simulation::from_asm(config, G1_ASM).expect("G1 builds");
    for _ in 0..30 {
        step_checked(&mut sim);
    }
    assert_eq!(sim.counters().metabolic_applied, 0);
    assert_eq!(sim.audit().external_energy_input_raw, 0);
    assert_eq!(sim.cells().len(), 1);
    assert!(sim.counters().vm_energy_spent_raw > 0);
    assert!(sim.audit().balanced);
}

#[test]
fn g2_detritivore_gains_energy_with_detritus_and_dies_without() {
    let fed_config = SimConfig {
        initial_cells: 1,
        light_uniform_raw: 0,
        nutrients_uniform_raw: 0,
        initial_detritus_raw_per_cell: 64 * 65_536,
        ..SimConfig::default()
    };
    let mut fed = Simulation::from_asm(fed_config.clone(), G2_ASM).expect("G2 builds");
    let first = fed.genomes().iter().next().map(|(_, g)| g).unwrap();
    assert_eq!(first.instruction_count(), 4);
    assert_eq!(first.genes.len(), 2);
    let start_energy = fed.cells().iter().next().unwrap().energy_raw;
    let start_detritus: i64 = fed.organic_detritus().iter().sum();
    for _ in 0..200 {
        step_checked(&mut fed);
    }
    let fed_cell = fed.cells().iter().next().expect("G2 survives on detritus");
    assert_eq!(fed.counters().deaths, 0);
    assert!(
        fed_cell.energy_raw > start_energy,
        "G2 must gain energy from detritus: start={start_energy} now={}",
        fed_cell.energy_raw
    );
    assert!(fed.counters().metabolic_applied >= 30);
    let end_detritus: i64 = fed.organic_detritus().iter().sum();
    assert!(end_detritus < start_detritus, "digestion consumed local D");
    assert_eq!(fed.audit().external_energy_input_raw, 0);
    assert!(fed.audit().balanced);

    let starved_config = SimConfig {
        initial_detritus_raw_per_cell: 0,
        ..fed_config
    };
    let mut starved = Simulation::from_asm(starved_config, G2_ASM).expect("G2 builds");
    for _ in 0..200 {
        step_checked(&mut starved);
    }
    assert_eq!(starved.cells().len(), 0, "G2 dies without detritus");
    assert_eq!(starved.counters().deaths, 1);
    assert_eq!(starved.counters().metabolic_applied, 0);
    assert!(starved.audit().balanced);
}

#[test]
fn light_gradient_pattern_is_exact_deterministic_and_audit_closes() {
    let gradient = LightGradient {
        min_raw: 0,
        max_raw: 65_536,
        axis: LightAxis::X,
    };
    let config = SimConfig {
        initial_cells: 1,
        world: WorldConfig::new(5, 3, Fx::ONE).with_chunk_size(2),
        light_gradient: Some(gradient),
        ..SimConfig::default()
    };
    let mut a = g0_sim(config.clone());
    let mut b = g0_sim(config);
    for y in 0..3 {
        for x in 0..5 {
            let expected = (x as i32) * 16_384;
            let actual = a.world().get_field(FieldChannel::Light, x, y).raw();
            assert_eq!(actual, expected, "gradient at ({x},{y})");
            assert_eq!(
                actual,
                light_gradient_raw_at(&gradient, 5, 3, x, y),
                "gradient helper at ({x},{y})"
            );
        }
    }
    step_checked(&mut a);
    step_checked(&mut b);
    assert_eq!(a.state_hash(), b.state_hash());
    assert_eq!(a.world().get_field(FieldChannel::Light, 0, 0).raw(), 0);
    assert_eq!(a.world().get_field(FieldChannel::Light, 4, 2).raw(), 65_536);

    // Y-axis gradient endpoints and midpoint.
    let y_gradient = LightGradient {
        min_raw: 6_554,
        max_raw: 65_536,
        axis: LightAxis::Y,
    };
    assert_eq!(light_gradient_raw_at(&y_gradient, 4, 5, 0, 0), 6_554);
    assert_eq!(light_gradient_raw_at(&y_gradient, 4, 5, 0, 4), 65_536);
    assert_eq!(light_gradient_raw_at(&y_gradient, 4, 5, 0, 2), 36_045);

    // Short G0 run with a gradient in the default-sized world stays balanced.
    let mut run_config = SimConfig {
        light_gradient: Some(gradient),
        ..SimConfig::default()
    };
    run_config.initial_cells = 8;
    let mut sim = g0_sim(run_config);
    for _ in 0..30 {
        step_checked(&mut sim);
    }
    assert!(sim.audit().balanced);
    assert_eq!(sim.audit().matter_residual_raw, 0);
    assert_eq!(sim.audit().energy_residual_raw, 0);
}

#[test]
fn nutrient_patch_pattern_is_exact_deterministic_and_audit_closes() {
    let pattern = NutrientPatchPattern {
        seed: 123,
        count: 4,
        radius: 4,
        inside_raw: 64 * 65_536,
        outside_raw: 2 * 65_536,
    };
    let config = SimConfig {
        initial_cells: 1,
        world: WorldConfig::new(64, 64, Fx::ONE).with_chunk_size(16),
        light_uniform_raw: 0,
        nutrients_uniform_raw: 0,
        nutrient_patches: Some(pattern),
        ..SimConfig::default()
    };
    let a = idle_sim(config.clone());
    let b = idle_sim(config);
    let centers = nutrient_patch_centers(&pattern, 64, 64);
    assert_eq!(centers.len(), 4);
    for &(cx, cy) in &centers {
        assert_eq!(
            a.world().get_field(FieldChannel::Nutrients, cx, cy).raw(),
            pattern.inside_raw,
            "center ({cx},{cy}) is inside a patch"
        );
    }
    let mut inside_cells = 0usize;
    let mut outside_sample = None;
    for y in 0..64 {
        for x in 0..64 {
            let in_patch = centers.iter().any(|&(cx, cy)| {
                let dx = i64::from(x) - i64::from(cx);
                let dy = i64::from(y) - i64::from(cy);
                dx * dx + dy * dy <= i64::from(pattern.radius) * i64::from(pattern.radius)
            });
            let value = a.world().get_field(FieldChannel::Nutrients, x, y).raw();
            if in_patch {
                assert_eq!(value, pattern.inside_raw);
                inside_cells += 1;
            } else {
                assert_eq!(value, pattern.outside_raw);
                outside_sample.get_or_insert((x, y));
            }
        }
    }
    assert!(inside_cells > 0);
    assert!(outside_sample.is_some());
    assert_eq!(a.state_hash(), b.state_hash());

    // Short G0 run with patchy nutrients stays balanced.
    let run_config = SimConfig {
        initial_cells: 8,
        nutrient_patches: Some(NutrientPatchPattern {
            seed: 7,
            count: 8,
            radius: 4,
            inside_raw: 64 * 65_536,
            outside_raw: 2 * 65_536,
        }),
        ..SimConfig::default()
    };
    let mut sim = g0_sim(run_config);
    for _ in 0..60 {
        step_checked(&mut sim);
    }
    assert!(sim.audit().balanced);
    assert_eq!(sim.audit().matter_residual_raw, 0);
    assert_eq!(sim.audit().energy_residual_raw, 0);
}

#[test]
fn light_cycle_pattern_is_exact_at_ticks_deterministic_and_audit_closes() {
    let cycle = LightCycle {
        period_ticks: 12,
        on_ticks: 8,
        on_level_raw: 65_536,
        off_level_raw: 0,
    };
    let config = SimConfig {
        initial_cells: 1,
        world: WorldConfig::new(8, 8, Fx::ONE).with_chunk_size(4),
        light_cycle: Some(cycle),
        ..SimConfig::default()
    };
    let mut a = idle_sim(config.clone());
    let mut b = idle_sim(config);
    assert_eq!(cycle.level_raw_at(Tick(0)), 65_536);
    assert_eq!(cycle.level_raw_at(Tick(7)), 65_536);
    assert_eq!(cycle.level_raw_at(Tick(8)), 0);
    assert_eq!(cycle.level_raw_at(Tick(11)), 0);
    assert_eq!(cycle.level_raw_at(Tick(12)), 65_536);

    for tick in 1..=24u64 {
        step_checked(&mut a);
        step_checked(&mut b);
        let expected = if tick % 12 < 8 { 65_536 } else { 0 };
        for &(x, y) in &[(0u32, 0u32), (3, 5), (7, 7)] {
            assert_eq!(
                a.world().get_field(FieldChannel::Light, x, y).raw(),
                expected,
                "light cycle at tick {tick} cell ({x},{y})"
            );
        }
    }
    assert_eq!(a.state_hash(), b.state_hash());
    assert!(a.audit().balanced);

    // Short G0 run across bright/dark phases with default-sized world.
    let run_config = SimConfig {
        initial_cells: 8,
        light_cycle: Some(LightCycle {
            period_ticks: 12,
            on_ticks: 8,
            on_level_raw: 65_536,
            off_level_raw: 0,
        }),
        ..SimConfig::default()
    };
    let mut sim = g0_sim(run_config);
    for tick in 1..=48u64 {
        step_checked(&mut sim);
        let expected = if tick % 12 < 8 { 65_536 } else { 0 };
        assert_eq!(
            sim.world().get_field(FieldChannel::Light, 0, 0).raw(),
            expected
        );
    }
    assert!(sim.audit().balanced);
    assert_eq!(sim.audit().matter_residual_raw, 0);
    assert_eq!(sim.audit().energy_residual_raw, 0);
}

#[test]
fn config_validation_rejects_bad_patterns() {
    let mut cfg = SimConfig::default();
    cfg.light_gradient = Some(LightGradient {
        min_raw: 0,
        max_raw: 70_000,
        axis: LightAxis::X,
    });
    assert!(cfg.validate().is_err());

    let mut cfg = SimConfig::default();
    cfg.light_cycle = Some(LightCycle {
        period_ticks: 0,
        on_ticks: 0,
        on_level_raw: 0,
        off_level_raw: 0,
    });
    assert!(cfg.validate().is_err());

    let mut cfg = SimConfig::default();
    cfg.light_cycle = Some(LightCycle {
        period_ticks: 10,
        on_ticks: 11,
        on_level_raw: 65_536,
        off_level_raw: 0,
    });
    assert!(cfg.validate().is_err());

    let mut cfg = SimConfig::default();
    cfg.light_gradient = Some(LightGradient {
        min_raw: 0,
        max_raw: 65_536,
        axis: LightAxis::X,
    });
    cfg.light_cycle = Some(LightCycle {
        period_ticks: 10,
        on_ticks: 5,
        on_level_raw: 65_536,
        off_level_raw: 0,
    });
    assert!(cfg.validate().is_err());

    let mut cfg = SimConfig::default();
    cfg.nutrient_patches = Some(NutrientPatchPattern {
        seed: 1,
        count: 0,
        radius: 4,
        inside_raw: 65_536,
        outside_raw: 0,
    });
    assert!(cfg.validate().is_err());

    let mut cfg = SimConfig::default();
    cfg.nutrient_patches = Some(NutrientPatchPattern {
        seed: 1,
        count: 1,
        radius: 4,
        inside_raw: 65_536,
        outside_raw: -1,
    });
    assert!(cfg.validate().is_err());
}

/// Fast regression for the P0 energy-residual bug (VIT-76): fractional `F`
/// converted to `D` on death must use the exact global audited potential
/// delta, not a per-cell rounded potential.
///
/// Before the fix, `cell F = 5 raw` + existing detritus `5 raw` made the
/// decimal potential floor absorb 1 extra raw after death and produced
/// `energy_residual_raw = -1`.
#[test]
fn fractional_fuel_death_uses_global_potential_delta_and_closes_audit() {
    let mut config = SimConfig::default();
    config.initial_cells = 1;
    config.world = WorldConfig::new(8, 8, Fx::ONE).with_chunk_size(8);
    config.light_uniform_raw = 0;
    config.nutrients_uniform_raw = 0;
    config.toxins_uniform_raw = 0;
    config.initial_fuel_raw_per_cell = 0;
    config.initial_detritus_raw_per_cell = 0;
    // Fuel and background detritus in raw units, then the marginal potential
    // of that fuel before/after conversion. E.g. (5, 1) gives 368/256 -> 288/256,
    // whereas (1, 4) gives 256/256 -> 240/256. The background is never credited
    // to the cell, even when its own potential is nonzero (17 raw of D).
    for (fuel, background, before_fuel, after_fuel) in
        [(5, 1, 1, 1), (1, 4, 1, 0), (5, 5, 2, 1), (5, 17, 1, 1)]
    {
        let mut sim = idle_sim(config.clone());
        let id = CellId(1);
        let cell = sim.cells.get_mut(id).unwrap();
        cell.f_raw = fuel;
        let energy = i64::from(cell.energy_raw);
        let biomass_and_membrane = i64::from(u_raw(12 * 48));
        let position = cell.position;
        let (_, _, index) = field_cell_coords(sim.world(), position);
        sim.organic_detritus[index] = background;
        sim.weighted_matter_sum = sim.recompute_weighted_matter_sum();
        let baseline = sim.audit();
        sim.initial_matter_raw = baseline.matter_total_raw;
        sim.initial_energy_pool_raw = baseline.energy_pool_raw;
        let before = sim.audit();
        assert!(before.balanced);

        let outcome = sim
            .kill_cell(id, DeathCause::Environmental)
            .unwrap()
            .expect("live cell dies");
        let after = sim.audit();
        assert_eq!(after.matter_residual_raw, 0);
        assert_eq!(after.energy_residual_raw, 0);
        assert!(after.balanced);
        assert_eq!(after.heat_raw - before.heat_raw, outcome.heat_raw);
        assert_eq!(outcome.heat_raw, energy + before_fuel - after_fuel);
        assert!(
            outcome.is_conserved(),
            "F={fuel} D={background}: {outcome:?}"
        );
        assert_eq!(
            outcome.energy_in_raw,
            energy + biomass_and_membrane + before_fuel
        );
        assert_eq!(
            outcome.energy_out_raw,
            outcome.heat_raw + biomass_and_membrane + after_fuel
        );
    }
}

fn prom512_config() -> SimConfig {
    let mut config = SimConfig {
        seed: 42,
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

/// Regression reproducing VIT-76 prom512: first unbalanced tick was 2143
/// (`live=138`, `deaths=302`, `births=432`, `energy_residual_raw=-1`).
#[test]
fn prom512_growth_audit_closes_through_tick_2143_and_2200() {
    let mut sim = prom512_sim();
    for tick in 1..=2200u64 {
        sim.step().unwrap();
        let audit = sim.audit();
        assert!(
            audit.balanced,
            "audit unbalanced at tick {tick}: matter_residual={} energy_residual={} live={} births={} deaths={}",
            audit.matter_residual_raw,
            audit.energy_residual_raw,
            audit.live_cells,
            sim.counters().births,
            sim.counters().deaths
        );
        if tick == 2143 {
            // VIT-89: G0 now carries a PHN1 cassette, so functional pigment
            // maintenance/antenna effects shift the population trajectory;
            // exact audit closure remains the regression invariant.
            assert_eq!(audit.live_cells, 139);
            assert_eq!(sim.counters().births, 446);
            assert_eq!(sim.counters().deaths, 315);
        }
    }
    let audit = sim.audit();
    assert_eq!(audit.energy_residual_raw, 0);
    assert_eq!(audit.matter_residual_raw, 0);
    assert!(audit.live_cells > 0, "population still alive at tick 2200");
}

/// Long VIT-76 regression: 4000-tick prom512 run with the same seed/config
/// used for the calibration defect (extinction by tick 4000 in the report),
/// checked every tick for exact audit closure and deterministic rerun hashes.
/// Ignored by default because two 4000-tick debug runs take ~20 s.
#[test]
#[ignore = "long: 4000-tick prom512 determinism/audit run (~20s debug)"]
fn prom512_long_4000_ticks_balanced_and_deterministic() {
    let mut a = prom512_sim();
    let mut b = prom512_sim();
    for tick in 1..=4000u64 {
        a.step().unwrap();
        b.step().unwrap();
        let audit = a.audit();
        assert!(
            audit.balanced,
            "audit unbalanced at tick {tick}: energy_residual={} matter_residual={}",
            audit.energy_residual_raw, audit.matter_residual_raw
        );
        assert_eq!(a.audit(), b.audit());
        if tick % 500 == 0 {
            assert_eq!(a.state_hash(), b.state_hash());
        }
    }
    assert_eq!(a.state_hash(), b.state_hash());
    assert_eq!(a.counters(), b.counters());
}

#[test]
fn execution_runtime_validation_and_ephemeral_attachment() {
    assert!(ExecutionRuntime::new(0, 64).is_err());
    assert!(ExecutionRuntime::new(1, 0).is_err());
    let runtime = ExecutionRuntime::new(4, 7).unwrap();
    assert_eq!(runtime.workers, 4);
    assert_eq!(runtime.chunk_size, 7);
    assert!(runtime.is_parallel());
    assert!(!ExecutionRuntime::new(1, 7).unwrap().is_parallel());

    let config = SimConfig {
        initial_cells: 1,
        ..SimConfig::default()
    };
    let mut a = g0_sim(config.clone());
    let mut b = g0_sim(config);
    a.set_execution_runtime(runtime).unwrap();
    assert_eq!(a.execution_runtime(), runtime);
    assert!(b.set_workers(0).is_err());
    for _ in 0..4 {
        a.step().unwrap();
        b.step().unwrap();
    }
    assert_eq!(a.state_hash(), b.state_hash());
    assert_eq!(a.counters(), b.counters());
}

fn parallel_evolving_config(initial_cells: u32, world_side: u32, max_cells: u32) -> SimConfig {
    let mut config = SimConfig::default();
    config.seed = 42;
    config.initial_cells = initial_cells;
    config.max_cells = max_cells;
    config.world = WorldConfig::new(world_side, world_side, Fx::ONE).with_chunk_size(16);
    config.initial_spacing = Fx::from_int(4);
    config.offspring.mutation_enabled = true;
    config.offspring.mutation_rate_ppm = 250_000;
    config
}

#[test]
fn parallel_vm_state_hash_equal_across_workers_and_chunks() {
    let config = parallel_evolving_config(32, 64, 512);
    let checkpoints = [60u64, 125u64];
    let mut reference = Simulation::from_asm(config.clone(), G0_ASM).unwrap();
    reference
        .set_execution_runtime(ExecutionRuntime::new(1, 64).unwrap())
        .unwrap();
    let mut expected = Vec::new();
    let mut last = 0u64;
    for checkpoint in checkpoints {
        reference.run_ticks(checkpoint - last).unwrap();
        last = checkpoint;
        assert!(reference.audit().balanced);
        expected.push((reference.state_hash(), reference.counters().clone()));
    }
    assert!(
        reference.counters().births > 0,
        "parallel matrix scenario must exercise divisions"
    );
    assert!(
        reference.counters().mutation_events > 0,
        "parallel matrix scenario must exercise mutations"
    );

    for workers in [1u32, 2, 4, 8] {
        for chunk_size in [1u32, 7, 64, 256] {
            let mut sim = Simulation::from_asm(config.clone(), G0_ASM).unwrap();
            sim.set_execution_runtime(ExecutionRuntime::new(workers, chunk_size).unwrap())
                .unwrap();
            let mut last = 0u64;
            for (index, checkpoint) in checkpoints.iter().enumerate() {
                sim.run_ticks(checkpoint - last).unwrap();
                last = *checkpoint;
                assert_eq!(
                    sim.state_hash(),
                    expected[index].0,
                    "state hash mismatch at tick {checkpoint} for workers={workers} chunk={chunk_size}"
                );
                assert_eq!(
                    *sim.counters(),
                    expected[index].1,
                    "counter mismatch at tick {checkpoint} for workers={workers} chunk={chunk_size}"
                );
            }
            assert!(sim.audit().balanced);
        }
    }

    // Repeated execution with the same parallel plan is deterministic.
    let mut first = Simulation::from_asm(config.clone(), G0_ASM).unwrap();
    first
        .set_execution_runtime(ExecutionRuntime::new(8, 7).unwrap())
        .unwrap();
    let mut second = Simulation::from_asm(config, G0_ASM).unwrap();
    second
        .set_execution_runtime(ExecutionRuntime::new(8, 7).unwrap())
        .unwrap();
    first.run_ticks(60).unwrap();
    second.run_ticks(60).unwrap();
    assert_eq!(first.state_hash(), second.state_hash());
    assert_eq!(first.counters(), second.counters());
}

#[test]
fn parallel_vm_chunk_size_256_engages_multiple_chunks_deterministically() {
    let config = parallel_evolving_config(300, 192, 700);
    let mut reference = Simulation::from_asm(config.clone(), G0_ASM).unwrap();
    reference.run_ticks(6).unwrap();
    let expected = reference.state_hash();
    assert!(reference.cells().len() >= 300);
    for workers in [1u32, 2, 4, 8] {
        for chunk_size in [1u32, 7, 64, 256] {
            let mut sim = Simulation::from_asm(config.clone(), G0_ASM).unwrap();
            sim.set_execution_runtime(ExecutionRuntime::new(workers, chunk_size).unwrap())
                .unwrap();
            sim.run_ticks(6).unwrap();
            assert_eq!(
                sim.state_hash(),
                expected,
                "hash mismatch workers={workers} chunk={chunk_size}"
            );
            assert_eq!(sim.counters(), reference.counters());
            assert!(sim.audit().balanced);
        }
    }
}

fn reference_sense_inputs(world: &World, cell: &Cell, tick: Tick) -> SenseInputs {
    use vitagene_genome::{Channel, ScanChannel};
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
    let step = world.cell_size();
    let grad = |channel: FieldChannel| -> i32 {
        let plus = world.sample_field(channel, Vec2::new(pos.x.saturating_add(step), pos.y));
        let minus = world.sample_field(channel, Vec2::new(pos.x.saturating_sub(step), pos.y));
        plus.raw().saturating_sub(minus.raw())
    };
    inputs.set_gradient(Channel::Nutrients, grad(FieldChannel::Nutrients));
    inputs.set_gradient(Channel::Light, grad(FieldChannel::Light));
    inputs.set_gradient(Channel::Temperature, grad(FieldChannel::Temperature));
    inputs.set_gradient(Channel::Oxygen, grad(FieldChannel::Oxygen));
    inputs.set_gradient(Channel::Toxins, grad(FieldChannel::Toxins));
    inputs.set_gradient(Channel::Signal, grad(FieldChannel::Signal));
    inputs.set_gradient(Channel::Pheromone, grad(FieldChannel::Signal));
    inputs.set_scan(ScanChannel::Neighbors, neighbors_q16);
    inputs.set_scan(ScanChannel::Food, local_n.raw());
    inputs.set_scan(ScanChannel::Danger, local_tox.raw());
    inputs.set_scan(ScanChannel::Signal, local_signal.raw());
    for slot in 0..16 {
        inputs.set_received_signal(slot, local_signal.raw());
    }
    inputs
}

#[test]
fn optimized_sense_inputs_match_reference_sampling_and_neighbor_count() {
    use vitagene_world::Boundary;
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        let world_config = WorldConfig {
            width_cells: 24,
            height_cells: 20,
            cell_size: Fx::ONE,
            chunk_size: 8,
            boundary,
            spatial_cell_size: Fx::ONE,
        };
        let mut world = World::new(world_config).unwrap();
        for channel in FieldChannel::ALL {
            for y in 0..20u32 {
                for x in 0..24u32 {
                    let raw = ((x as i32 * 17 + y as i32 * 31 + channel.index() as i32 * 101)
                        % 4096)
                        - 2048;
                    world.set_field(channel, x, y, Fx::from_raw(raw));
                }
            }
        }
        let mut cell = Cell::new(
            CellId(7),
            GenomeId(1),
            Vec2::new(Fx::from_raw(11_111), Fx::from_raw(93_211)),
            Tick::ZERO,
            0,
            &CellConfig::default(),
        );
        cell.energy_raw = 1234;
        cell.damage_raw = 33;
        cell.d_raw = 4;
        for index in 1..=25u64 {
            let id = CellId(index + 100);
            let pos = Vec2::new(
                Fx::from_raw(((index as i32 * 7333) % 1_560_000) + 1000),
                Fx::from_raw(((index as i32 * 12113) % 1_300_000) + 1000),
            );
            world.insert_cell(id, pos).unwrap();
        }
        world.insert_cell(cell.id, cell.position).unwrap();
        let optimized = build_field_inputs(&world, &cell, Tick(12));
        let mut reference = reference_sense_inputs(&world, &cell, Tick(12));
        assert_eq!(
            crate::sim::sense_inputs_for(&world, &cell, Tick(12), crate::Ruleset::Legacy),
            reference
        );
        // The sixth inserted neighbour is nearest under either boundary.
        let pos = world.cell_position(CellId(106)).unwrap();
        let delta = world.min_image_delta(cell.position, pos);
        let distance = (i64::from(delta.x.raw()).pow(2) + i64::from(delta.y.raw()).pow(2)).isqrt();
        reference.set_scan(vitagene_genome::ScanChannel::NearestDist, distance as i32);
        reference.set_scan(vitagene_genome::ScanChannel::NearestDir, 15 * 4096);
        // A bare world cannot classify a neighbor as kin or stranger.
        assert_eq!(optimized, reference, "boundary={boundary:?}");
    }
}

#[test]
fn accelerated_division_placement_matches_linear_reference() {
    use crate::sim::{BodyIndex, plan_division_spawn_indexed};
    use vitagene_morphogenesis::{DivisionSearch, MorphogenesisConfig};
    use vitagene_physics::PhysicsBody;
    use vitagene_world::Boundary;

    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        let world = World::new(WorldConfig {
            width_cells: 32,
            height_cells: 28,
            cell_size: Fx::ONE,
            chunk_size: 8,
            boundary,
            spatial_cell_size: Fx::ONE,
        })
        .unwrap();
        let config = MorphogenesisConfig::default();
        let mut bodies = Vec::new();
        for index in 1..=48u64 {
            let x = Fx::from_raw((index as i32 * 43_123) % (32 * 65_536));
            let y = Fx::from_raw((index as i32 * 71_777) % (28 * 65_536));
            let radius = Fx::from_raw(40_000 + (index as i32 % 5) * 7_000);
            let body = PhysicsBody::new(CellId(index), Vec2::new(x, y), radius, Fx::ONE);
            bodies.push(body);
        }
        bodies.sort_by_key(|body| body.id);
        let mut spatial_world = world.clone();
        for body in &bodies {
            spatial_world.insert_cell(body.id, body.pos).unwrap();
        }
        let max_radius = bodies.iter().map(|body| body.radius).max().unwrap();
        let body_index = BodyIndex::build(&bodies);
        for parent in &bodies {
            for (parent_after, daughter) in [
                (Fx::from_raw(35_000), Fx::from_raw(25_000)),
                (Fx::from_raw(40_000), Fx::from_raw(55_000)),
            ] {
                for check_parent_clearance in [false, true] {
                    let search = DivisionSearch {
                        parent_id: parent.id,
                        parent_radius_after: parent_after,
                        daughter_radius: daughter,
                        preferred_direction: None,
                        check_parent_clearance,
                    };
                    let linear = search
                        .plan_linear(&spatial_world, &bodies, &config)
                        .unwrap();
                    let indexed = plan_division_spawn_indexed(
                        &spatial_world,
                        &bodies,
                        &body_index,
                        search,
                        &config,
                        max_radius,
                        Default::default(),
                    )
                    .unwrap();
                    assert_eq!(
                        indexed, linear,
                        "placement mismatch boundary={boundary:?} parent={:?}",
                        parent.id
                    );
                }
            }
        }
    }
}

#[test]
fn spatial_count_and_any_match_query_radius_across_boundaries() {
    use vitagene_world::Boundary;
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        let world_config = WorldConfig {
            width_cells: 20,
            height_cells: 16,
            cell_size: Fx::ONE,
            chunk_size: 8,
            boundary,
            spatial_cell_size: Fx::ONE,
        };
        let mut world = World::new(world_config).unwrap();
        for index in 1..=64u64 {
            let x = Fx::from_raw(((index as i32 * 19_999) % (20 * 65_536)).clamp(0, 20 * 65_536));
            let y = Fx::from_raw(((index as i32 * 31_337) % (16 * 65_536)).clamp(0, 16 * 65_536));
            world.insert_cell(CellId(index), Vec2::new(x, y)).unwrap();
        }
        for probe in 0..32u64 {
            let center = Vec2::new(
                Fx::from_raw((probe as i32 * 27_777) % (20 * 65_536)),
                Fx::from_raw((probe as i32 * 17_111) % (16 * 65_536)),
            );
            for radius_raw in [0i32, 1, 30_000, 90_000, 300_000, 2_000_000] {
                let radius = Fx::from_raw(radius_raw);
                let hits = world.query_radius(center, radius);
                let exclude = if probe % 2 == 0 {
                    Some(CellId((probe % 64) + 1))
                } else {
                    None
                };
                let expected_count = hits.iter().filter(|id| Some(**id) != exclude).count();
                assert_eq!(
                    world.count_cells_within_radius_excluding(
                        center,
                        radius,
                        exclude.unwrap_or(CellId(u64::MAX))
                    ),
                    expected_count,
                    "count mismatch boundary={boundary:?} probe={probe} radius={radius_raw}"
                );
                let target = hits.first().copied();
                let any = world
                    .any_cell_within_radius(center, radius, exclude, |id, _| Some(id) == target);
                assert_eq!(
                    any,
                    target.is_some_and(|target| Some(target) != exclude),
                    "any mismatch boundary={boundary:?} probe={probe} radius={radius_raw}"
                );
            }
        }
    }
}

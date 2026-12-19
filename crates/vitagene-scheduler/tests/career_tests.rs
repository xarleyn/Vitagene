//! VIT-138 scheduler career ledger integration tests: birth/injection, age,
//! actions, death/censoring, bounded archive/eviction, snapshot restore
//! continuation, old-save partial observation and VIT-87 envelope counters.

#![allow(clippy::field_reassign_with_default)]

use vitagene_cell::DeathCause;
use vitagene_core::{Fx, Vec2};
use vitagene_genevm::ActionIntent;
use vitagene_genome::PhenotypeV1;
use vitagene_protocol::career::{CareerCounters, DEFAULT_ARCHIVE, MAX_ARCHIVE};
use vitagene_protocol::{Digest, sim::GenomeRefV1};
use vitagene_scheduler::{ActionEnvelope, G0_PHOTOTROPH_ASM, HOST_WORLD_ID, SimConfig, Simulation};
use vitagene_world::WorldConfig;

const IDLE_ASM: &str = "GENE Idle\n    HALT\nEND\n";

fn spawn_config(initial_cells: u32) -> SimConfig {
    let mut config = SimConfig::default();
    config.initial_cells = initial_cells;
    config.max_cells = 16;
    config.world = WorldConfig::new(8, 8, Fx::from_int(4)).with_chunk_size(8);
    config.light_uniform_raw = 0;
    config.nutrients_uniform_raw = 0;
    config.toxins_uniform_raw = 0;
    config.initial_fuel_raw_per_cell = 0;
    config.initial_detritus_raw_per_cell = 0;
    config
}

fn step_checked(sim: &mut Simulation) {
    sim.step().unwrap();
    let audit = sim.audit();
    assert!(
        audit.balanced,
        "audit unbalanced at tick {}: matter={} energy={}",
        sim.tick().get(),
        audit.matter_residual_raw,
        audit.energy_residual_raw
    );
    assert_eq!(audit.matter_residual_raw, 0);
    assert_eq!(audit.energy_residual_raw, 0);
}

fn run_checked(sim: &mut Simulation, ticks: u64) {
    for _ in 0..ticks {
        step_checked(sim);
    }
}

fn spawn_idle(sim: &mut Simulation, x: i32, y: i32) -> vitagene_core::CellId {
    let genome = sim.genomes().iter().next().expect("founder genome").0;
    sim.spawn_cell_at(genome, Vec2::new(Fx::from_int(x), Fx::from_int(y)))
        .expect("spawn idle cell")
}

fn hex_bytes(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn asm_with_wall(wall_thickness: u16) -> String {
    let phenotype = PhenotypeV1 {
        wall_thickness,
        ..PhenotypeV1::default()
    };
    let cassette = phenotype.encode_cassette();
    format!(
        "NONCODING {}\nGENE Wall\n    HALT\nEND\n",
        hex_bytes(&cassette)
    )
}

fn wall_config() -> SimConfig {
    let mut config = SimConfig {
        initial_cells: 1,
        max_cells: 16,
        seed: 42,
        world: WorldConfig::new(8, 8, Fx::ONE).with_chunk_size(8),
        light_uniform_raw: 0,
        nutrients_uniform_raw: 24 * 65_536,
        toxins_uniform_raw: 0,
        initial_fuel_raw_per_cell: 0,
        initial_detritus_raw_per_cell: 0,
        ..SimConfig::default()
    };
    config.cell.initial_energy_raw = 4_000 * 256;
    config.vm.gene_activation_base_cost = 0;
    config.vm.fault_cost = 0;
    config.vm.costs = [0; 64];
    config
}

#[test]
fn founder_birth_division_age_and_exact_spend_counters() {
    let config = SimConfig {
        initial_cells: 1,
        max_cells: 16,
        ..SimConfig::default()
    };
    let mut sim = Simulation::from_asm(config.clone(), G0_PHOTOTROPH_ASM).unwrap();
    let founder = sim.cells().iter().next().expect("founder").id;
    let founder_record = sim.career(founder).expect("founder career").clone();
    assert_eq!(founder_record.cell_id, founder.raw());
    assert_eq!(founder_record.parent, None);
    assert_eq!(founder_record.birth_depth, 0);
    assert_eq!(founder_record.birth_tick, 0);
    assert_eq!(founder_record.observed_from, 0);
    assert_eq!(founder_record.age_ticks, 0);
    assert_eq!(founder_record.death, None);
    assert!(founder_record.censored());
    assert!(!founder_record.partial());
    assert_eq!(founder_record.counts, CareerCounters::default());
    assert_eq!(sim.careers().count(), 1);
    assert_eq!(sim.careers_evicted(), 0);
    assert_eq!(sim.career_retention(), DEFAULT_ARCHIVE);

    let mut first_birth = None;
    for _ in 0..150 {
        step_checked(&mut sim);
        if sim.cells().len() >= 2 {
            first_birth = Some(sim.tick());
            break;
        }
    }
    let birth_tick = first_birth.expect("G0 founder must divide within bound");
    assert_eq!(sim.counters().births, 1);
    assert_eq!(sim.cells().len(), 2);

    let child = sim
        .cells()
        .iter()
        .find(|cell| cell.birth_depth == 1)
        .expect("child cell");
    let parent_record = sim.career(founder).expect("live parent career").clone();
    let child_record = sim.career(child.id).expect("child career").clone();
    assert_eq!(child_record.parent, Some(founder.raw()));
    assert_eq!(child_record.birth_depth, 1);
    assert_eq!(child_record.birth_tick, birth_tick.get());
    assert_eq!(child_record.observed_from, birth_tick.get());
    assert_eq!(child_record.age_ticks, child.age_ticks);
    assert_eq!(child_record.lineage_id, parent_record.lineage_id);
    assert!(child_record.censored());
    assert!(!child_record.partial());
    assert_eq!(parent_record.counts.offspring, 1);
    assert_eq!(parent_record.counts.mutations, 0);
    assert!(parent_record.counts.division_raw > 0);
    assert_eq!(
        parent_record.age_ticks,
        sim.cells().get(founder).unwrap().age_ticks
    );
    assert_eq!(child_record.genome, parent_record.genome);

    let mut live_totals = CareerCounters::default();
    for career in sim.careers().filter(|career| career.death.is_none()) {
        live_totals.merge(&career.counts);
    }
    let counters = sim.counters();
    assert_eq!(
        live_totals.vm_raw,
        u64::try_from(counters.vm_energy_spent_raw).unwrap()
    );
    assert_eq!(
        live_totals.maintenance_raw,
        u64::try_from(counters.maintenance_paid_raw).unwrap()
    );
    let division_spend = counters.replication_energy_spent_raw
        + counters.division_energy_spent_raw
        + counters.fidelity_energy_spent_raw
        + counters.epigenome_inheritance_energy_spent_raw;
    assert_eq!(
        live_totals.division_raw,
        u64::try_from(division_spend).unwrap()
    );
    assert!(
        live_totals.reactions > 0,
        "G0 metabolism reactions are observed"
    );
    assert_eq!(
        live_totals.external_raw,
        u64::try_from(sim.external_energy_input_raw()).unwrap(),
        "observed external energy income is exact"
    );
    assert!(live_totals.useful_raw > 0);

    // Deterministic twin run produces identical state and career snapshot.
    let mut twin = Simulation::from_asm(config, G0_PHOTOTROPH_ASM).unwrap();
    run_checked(&mut twin, birth_tick.get());
    assert_eq!(twin.state_hash(), sim.state_hash());
    assert_eq!(twin.career_snapshot(), sim.career_snapshot());
}

#[test]
fn all_death_causes_map_to_stable_codes() {
    let causes = [
        DeathCause::MaintenanceUnpaid,
        DeathCause::MembraneRuptured,
        DeathCause::DamageLimitExceeded,
        DeathCause::BiomassCollapsed,
        DeathCause::Environmental,
        DeathCause::ToxinDamage,
        DeathCause::UserCommand,
    ];
    let mut sim = Simulation::from_asm(spawn_config(0), IDLE_ASM).unwrap();
    for (index, cause) in causes.into_iter().enumerate() {
        let id = spawn_idle(&mut sim, 2 + index as i32, 2);
        assert!(sim.kill_cell(id, cause).unwrap().is_some());
        assert_eq!(
            sim.career(id).unwrap().death,
            Some((0, u8::try_from(index + 1).unwrap()))
        );
    }
    assert_eq!(sim.careers().count(), 7);
    assert_eq!(sim.careers_evicted(), 0);
    assert_eq!(sim.counters().deaths, 7);
    assert_eq!(sim.audit().matter_residual_raw, 0);
}

#[test]
fn career_ledger_is_deterministic_across_worker_counts() {
    let config = SimConfig {
        initial_cells: 4,
        max_cells: 16,
        seed: 7,
        ..SimConfig::default()
    };
    let mut single = Simulation::from_asm(config.clone(), G0_PHOTOTROPH_ASM).unwrap();
    let mut multi = Simulation::from_asm(config, G0_PHOTOTROPH_ASM).unwrap();
    multi.set_workers(2).unwrap();
    run_checked(&mut single, 30);
    run_checked(&mut multi, 30);
    assert_eq!(single.state_hash(), multi.state_hash());
    assert_eq!(single.career_snapshot(), multi.career_snapshot());
}

#[test]
fn mutated_child_keeps_lineage_and_records_parent_mutation() {
    let mut config = SimConfig {
        initial_cells: 1,
        max_cells: 16,
        ..SimConfig::default()
    };
    config.offspring.mutation_enabled = true;
    config.offspring.mutation_rate_ppm = 1_000_000;
    let mut sim = Simulation::from_asm(config, G0_PHOTOTROPH_ASM).unwrap();
    let founder = sim.cells().iter().next().expect("founder").id;
    let founder_genome = sim.cells().get(founder).expect("founder cell").genome;
    for _ in 0..150 {
        step_checked(&mut sim);
        if sim.cells().len() >= 2 {
            break;
        }
    }
    assert!(sim.cells().len() >= 2, "mutated G0 founder must divide");
    let parent = sim.career(founder).expect("parent").clone();
    let child = sim
        .cells()
        .iter()
        .find(|cell| cell.birth_depth == 1 && cell.genome != founder_genome)
        .or_else(|| sim.cells().iter().find(|cell| cell.birth_depth == 1))
        .expect("child");
    let child_record = sim.career(child.id).expect("child career").clone();
    assert_eq!(child_record.parent, Some(founder.raw()));
    assert_eq!(child_record.lineage_id, parent.lineage_id);
    assert!(parent.counts.mutations >= 1);
    assert_ne!(
        child_record.genome, parent.genome,
        "mutated child carries its own last genome; parent keeps its own"
    );
    assert_eq!(sim.careers().count(), 2);
}

#[test]
fn actions_attempts_and_retention_are_observation_only() {
    let config = spawn_config(0);
    let mut sim = Simulation::from_asm(config, IDLE_ASM).unwrap();
    let id = spawn_idle(&mut sim, 2, 2);
    let energy_before = i64::from(sim.cells().get(id).unwrap().energy_raw);
    let heat_before = sim.heat_raw();
    let rotate_cost = i64::from(sim.config().mechanics.rotate_cost_raw);
    assert!(rotate_cost > 0);

    sim.resolve_action_envelopes(&[ActionEnvelope::new(
        sim.tick(),
        id,
        0,
        ActionIntent::Rotate { delta: 16_384 },
    )])
    .unwrap();
    let energy_after = i64::from(sim.cells().get(id).unwrap().energy_raw);
    assert_eq!(energy_before - energy_after, rotate_cost);
    assert_eq!(sim.heat_raw() - heat_before, rotate_cost);
    assert_eq!(sim.counters().rotates, 1);
    assert_eq!(sim.counters().rotate_energy_spent_raw, rotate_cost);

    let record = sim.career(id).expect("career").clone();
    assert_eq!(record.counts.actions, 1);
    assert_eq!(record.counts.movement_raw, rotate_cost as u64);
    assert_eq!(record.counts.spent_raw(), rotate_cost as u64);
    assert_eq!(record.counts.actions_raw, 0);

    // A rejected repair still counts as an attempt but spends nothing.
    sim.resolve_action_envelopes(&[ActionEnvelope::new(
        sim.tick(),
        id,
        0,
        ActionIntent::Repair { amount: 16 },
    )])
    .unwrap();
    let record = sim.career(id).expect("career").clone();
    assert_eq!(record.counts.actions, 2);
    assert_eq!(record.counts.repair_attempts, 1);
    assert_eq!(record.counts.repairs, 0);
    assert_eq!(record.counts.repair_raw, 0);
    assert_eq!(record.counts.spent_raw(), rotate_cost as u64);
    assert_eq!(
        i64::from(sim.cells().get(id).unwrap().energy_raw),
        energy_after
    );

    // Retention changes are observation-only for state_hash.
    let hash_before_retention = sim.state_hash();
    sim.set_career_retention(8).unwrap();
    assert_eq!(sim.career_retention(), 8);
    assert_eq!(sim.state_hash(), hash_before_retention);

    let before_bad = sim.career(id).unwrap().counts.clone();
    sim.resolve_action_envelopes(&[ActionEnvelope::new(
        sim.tick(),
        id,
        0,
        ActionIntent::Rotate { delta: 16_384 },
    )])
    .unwrap();
    let after_bad = sim.career(id).unwrap().counts.clone();
    assert_eq!(after_bad.actions, before_bad.actions + 1);
    assert_eq!(
        after_bad.movement_raw,
        before_bad.movement_raw + rotate_cost as u64
    );
    assert!(sim.set_career_retention(MAX_ARCHIVE + 1).is_err());
    assert_eq!(sim.career_retention(), 8);
    assert!(sim.audit().balanced);
}

#[test]
fn death_records_cause_matter_and_energy_then_archive_evicts_bounded() {
    let config = spawn_config(0);
    let mut sim = Simulation::from_asm(config, IDLE_ASM).unwrap();
    let id1 = spawn_idle(&mut sim, 2, 2);
    let id2 = spawn_idle(&mut sim, 3, 2);
    let id3 = spawn_idle(&mut sim, 4, 2);
    sim.set_career_retention(2).unwrap();
    assert_eq!(sim.career_retention(), 2);

    let cell1 = sim.cells().get(id1).unwrap().clone();
    let matter1 = i64::from(cell1.n_raw.max(0))
        + i64::from(cell1.f_raw.max(0))
        + i64::from(cell1.b_raw.max(0))
        + i64::from(cell1.m_raw.max(0))
        + i64::from(cell1.d_raw.max(0))
        + i64::from(cell1.x_raw.max(0));
    let energy1 = i64::from(cell1.energy_raw.max(0));
    assert!(
        sim.kill_cell(id1, DeathCause::UserCommand)
            .unwrap()
            .is_some()
    );
    let dead1 = sim.career(id1).expect("archived death").clone();
    assert_eq!(dead1.death, Some((0, 7)));
    assert_eq!(dead1.counts.lost_raw, matter1 as u64);
    assert_eq!(dead1.counts.energy_lost_raw, energy1 as u64);
    assert!(!dead1.censored());
    assert!(!dead1.partial());
    assert_eq!(sim.careers_evicted(), 0);

    step_checked(&mut sim); // tick 1
    assert!(
        sim.kill_cell(id2, DeathCause::UserCommand)
            .unwrap()
            .is_some()
    );
    assert_eq!(sim.career(id2).unwrap().death, Some((1, 7)));

    step_checked(&mut sim); // tick 2
    assert!(
        sim.kill_cell(id3, DeathCause::UserCommand)
            .unwrap()
            .is_some()
    );
    assert_eq!(sim.career(id3).unwrap().death, Some((2, 7)));
    assert!(
        sim.kill_cell(id3, DeathCause::UserCommand)
            .unwrap()
            .is_none(),
        "second death is a no-op"
    );

    assert_eq!(sim.careers_evicted(), 1);
    assert!(sim.career(id1).is_none(), "oldest death was evicted");
    assert_eq!(sim.career(id2).unwrap().death, Some((1, 7)));
    assert_eq!(sim.career(id3).unwrap().death, Some((2, 7)));
    assert_eq!(sim.careers().count(), 2);
    assert_eq!(sim.counters().deaths, 3);
    let snapshot = sim.career_snapshot();
    assert_eq!(snapshot.capacity, 2);
    assert_eq!(snapshot.evicted, 1);
    assert!(snapshot.live.is_empty());
    assert_eq!(snapshot.archived.len(), 2);
    assert_eq!(snapshot.archived[0].cell_id, id2.raw());
    assert_eq!(snapshot.archived[1].cell_id, id3.raw());
    snapshot.validate(sim.tick().get()).unwrap();

    let hash_before_trim = sim.state_hash();
    sim.set_career_retention(1).unwrap();
    assert_eq!(sim.careers_evicted(), 2);
    assert!(sim.career(id2).is_none());
    assert!(sim.career(id3).is_some());
    assert_eq!(sim.state_hash(), hash_before_trim);
    sim.set_career_retention(0).unwrap();
    assert_eq!(sim.careers_evicted(), 3);
    assert_eq!(sim.careers().count(), 0);
    assert_eq!(sim.state_hash(), hash_before_trim);
    // Bounded retention accepts capacities back up to MAX_ARCHIVE.
    sim.set_career_retention(MAX_ARCHIVE).unwrap();
}

#[test]
fn snapshot_v2_restore_preserves_archive_retention_and_continuation() {
    let config = spawn_config(0);
    let mut sim = Simulation::from_asm(config, IDLE_ASM).unwrap();
    let id1 = spawn_idle(&mut sim, 2, 2);
    let id2 = spawn_idle(&mut sim, 3, 2);
    let id3 = spawn_idle(&mut sim, 4, 2);
    let id4 = spawn_idle(&mut sim, 5, 2);
    sim.set_career_retention(2).unwrap();
    sim.kill_cell(id1, DeathCause::UserCommand).unwrap();
    step_checked(&mut sim);
    sim.kill_cell(id2, DeathCause::UserCommand).unwrap();
    step_checked(&mut sim);
    sim.kill_cell(id3, DeathCause::UserCommand).unwrap();
    sim.resolve_action_envelopes(&[ActionEnvelope::new(
        sim.tick(),
        id4,
        0,
        ActionIntent::Rotate { delta: 8_192 },
    )])
    .unwrap();
    assert_eq!(sim.careers_evicted(), 1);
    let expected_snapshot = sim.career_snapshot();
    assert_eq!(expected_snapshot.live.len(), 1);
    assert_eq!(expected_snapshot.archived.len(), 2);
    assert_eq!(expected_snapshot.live[0].cell_id, id4.raw());
    assert_eq!(expected_snapshot.live[0].counts.actions, 1);
    assert_eq!(expected_snapshot.archived[0].cell_id, id2.raw());
    assert_eq!(expected_snapshot.archived[1].cell_id, id3.raw());

    let snapshot = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    assert_eq!(
        snapshot.scheduler.careers.as_ref(),
        Some(&expected_snapshot)
    );
    let encoded = snapshot.scheduler.encode_payload().unwrap();
    assert_eq!(
        vitagene_protocol::snapshot_v2::SchedulerStateV2::decode_payload(&encoded).unwrap(),
        snapshot.scheduler
    );
    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_hash(), sim.state_hash());
    assert_eq!(restored.career_snapshot(), expected_snapshot);
    assert_eq!(restored.career_retention(), 2);
    assert_eq!(restored.careers_evicted(), 1);
    assert!(restored.career(id1).is_none());
    assert_eq!(restored.career(id4).unwrap().observed_from, 0);
    assert!(!restored.career(id4).unwrap().partial());

    let mut uninterrupted = sim;
    let mut continued = restored;
    for _ in 0..5 {
        step_checked(&mut uninterrupted);
        step_checked(&mut continued);
        assert_eq!(continued.state_hash(), uninterrupted.state_hash());
        assert_eq!(continued.career_snapshot(), uninterrupted.career_snapshot());
    }
    let kill = uninterrupted
        .kill_cell(id4, DeathCause::UserCommand)
        .unwrap();
    assert!(kill.is_some());
    assert!(
        continued
            .kill_cell(id4, DeathCause::UserCommand)
            .unwrap()
            .is_some()
    );
    assert_eq!(continued.state_hash(), uninterrupted.state_hash());
    assert_eq!(continued.career_snapshot(), uninterrupted.career_snapshot());
    assert_eq!(continued.careers_evicted(), 2);
    assert!(continued.career(id2).is_none());
    assert_eq!(
        continued.career(id4).unwrap().death,
        uninterrupted.career(id4).unwrap().death
    );
    assert!(uninterrupted.audit().balanced && continued.audit().balanced);
}

#[test]
fn old_snapshot_without_careers_restores_partial_observation() {
    let config = SimConfig {
        initial_cells: 1,
        max_cells: 16,
        ..SimConfig::default()
    };
    let mut sim = Simulation::from_asm(config, G0_PHOTOTROPH_ASM).unwrap();
    let founder = sim.cells().iter().next().expect("founder").id;
    run_checked(&mut sim, 12);
    let saved_age = sim.cells().get(founder).unwrap().age_ticks;
    let saved_hash = sim.state_hash();

    let mut old = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    old.scheduler.careers = None;
    let old_payload = old.scheduler.encode_payload().unwrap();
    assert_eq!(
        vitagene_protocol::snapshot_v2::SchedulerStateV2::decode_payload(&old_payload)
            .unwrap()
            .careers,
        None
    );
    let restored = Simulation::from_snapshot_v2(&old).unwrap();
    assert_eq!(restored.state_hash(), saved_hash);
    let record = restored
        .career(founder)
        .expect("rebuilt live career")
        .clone();
    assert_eq!(record.birth_tick, 0);
    assert_eq!(record.observed_from, 12);
    assert_eq!(record.age_ticks, saved_age);
    assert_eq!(record.parent, None);
    assert!(record.partial());
    assert!(record.censored());
    assert_eq!(record.counts, CareerCounters::default());
    assert_eq!(restored.careers_evicted(), restored.counters().deaths);

    let mut uninterrupted = sim;
    let mut continued = restored;
    let base_uninterrupted = uninterrupted.career(founder).unwrap().counts.clone();
    let base_continued = continued.career(founder).unwrap().counts.clone();
    for _ in 0..20 {
        step_checked(&mut uninterrupted);
        step_checked(&mut continued);
        assert_eq!(continued.state_hash(), uninterrupted.state_hash());
    }
    let after_uninterrupted = uninterrupted.career(founder).unwrap().counts.clone();
    let after_continued = continued.career(founder).unwrap().counts.clone();
    let base_u: Vec<_> = base_uninterrupted.fields().collect();
    let base_r: Vec<_> = base_continued.fields().collect();
    let after_u: Vec<_> = after_uninterrupted.fields().collect();
    let after_r: Vec<_> = after_continued.fields().collect();
    for (((name, u0), (_, r0)), ((_, u1), (_, r1))) in base_u
        .iter()
        .zip(base_r.iter())
        .zip(after_u.iter().zip(after_r.iter()))
    {
        assert_eq!(
            u1.saturating_sub(*u0),
            r1.saturating_sub(*r0),
            "career counter increment mismatch for {name}"
        );
    }
    assert_eq!(
        continued.career(founder).unwrap().observed_from,
        12,
        "old-save observation start is preserved"
    );
    assert!(continued.career(founder).unwrap().partial());
    assert_eq!(
        continued.career(founder).unwrap().age_ticks,
        uninterrupted.career(founder).unwrap().age_ticks
    );
}

#[test]
fn old_snapshot_counts_unarchived_deaths_as_evicted() {
    let config = spawn_config(2);
    let mut sim = Simulation::from_asm(config, IDLE_ASM).unwrap();
    let first = sim.cells().iter().next().expect("first").id;
    sim.kill_cell(first, DeathCause::UserCommand).unwrap();
    run_checked(&mut sim, 2);
    let survivor = sim.cells().iter().next().expect("survivor").id;
    assert_eq!(sim.counters().deaths, 1);

    let mut old = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    old.scheduler.careers = None;
    let restored = Simulation::from_snapshot_v2(&old).unwrap();
    assert_eq!(restored.careers_evicted(), 1);
    assert!(restored.career(first).is_none());
    assert_eq!(restored.careers().count(), 1);
    let survivor_record = restored.career(survivor).expect("survivor career");
    assert_eq!(survivor_record.observed_from, 2);
    assert!(survivor_record.partial());
    assert_eq!(survivor_record.age_ticks, 2);
    assert!(restored.audit().balanced);
}

#[test]
fn wall_and_envelope_spends_are_in_career_counters_and_death_mass() {
    let config = wall_config();
    let mut sim = Simulation::from_asm(config.clone(), &asm_with_wall(u16::MAX)).unwrap();
    let id = sim.cells().iter().next().expect("wall founder").id;
    let energy_before = i64::from(sim.cells().get(id).unwrap().energy_raw);
    run_checked(&mut sim, 60);
    let energy_after = i64::from(sim.cells().get(id).unwrap().energy_raw);
    let counters = sim.counters().clone();
    assert!(counters.envelope_build_energy_spent_raw > 0);
    assert!(counters.envelope_maint_paid_raw > 0);
    let record = sim.career(id).expect("career").clone();
    assert_eq!(
        record.counts.envelope_raw,
        u64::try_from(counters.envelope_build_energy_spent_raw).unwrap()
            + u64::try_from(counters.envelope_maint_paid_raw).unwrap()
    );
    assert_eq!(
        record.counts.maintenance_raw,
        u64::try_from(counters.maintenance_paid_raw).unwrap()
    );
    assert_eq!(
        record.counts.vm_raw,
        u64::try_from(counters.vm_energy_spent_raw).unwrap()
    );
    let expected_spent = counters.vm_energy_spent_raw
        + counters.maintenance_paid_raw
        + counters.envelope_build_energy_spent_raw
        + counters.envelope_maint_paid_raw
        + counters.envelope_repair_energy_spent_raw;
    assert_eq!(
        record.counts.spent_raw(),
        u64::try_from(expected_spent).unwrap()
    );
    assert_eq!(
        energy_before - energy_after,
        i64::try_from(record.counts.spent_raw()).unwrap()
    );

    // A walled world's course and career counters survive snapshot restore
    // and continue deterministically.
    let snapshot = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_hash(), sim.state_hash());
    assert_eq!(restored.career_snapshot(), sim.career_snapshot());
    assert_eq!(
        restored.cells().get(id).unwrap().envelope_q16,
        sim.cells().get(id).unwrap().envelope_q16
    );
    for _ in 0..6 {
        step_checked(&mut sim);
        step_checked(&mut restored);
        assert_eq!(restored.state_hash(), sim.state_hash());
        assert_eq!(restored.career_snapshot(), sim.career_snapshot());
    }

    let record = sim.career(id).expect("career").clone();
    let cell_before = sim.cells().get(id).unwrap().clone();
    let matter_before = cell_before.total_matter_raw_with(&config.phenotype);
    let energy_snapshot = i64::from(cell_before.energy_raw.max(0));
    let lost_before = record.counts.lost_raw;
    let energy_lost_before = record.counts.energy_lost_raw;
    let tick = sim.tick().get();
    sim.kill_cell(id, DeathCause::Environmental).unwrap();
    let dead = sim.career(id).expect("dead wall career").clone();
    assert_eq!(dead.death, Some((tick, 5)));
    assert_eq!(
        dead.counts.lost_raw,
        lost_before + u64::try_from(matter_before).unwrap()
    );
    assert_eq!(
        dead.counts.energy_lost_raw,
        energy_lost_before + u64::try_from(energy_snapshot).unwrap()
    );
    assert!(sim.audit().balanced);
}

#[test]
fn restore_reconciles_stale_career_genome_and_rejects_identity_mismatch() {
    let config = spawn_config(1);
    let mut sim = Simulation::from_asm(config, IDLE_ASM).unwrap();
    let id = sim.cells().iter().next().expect("founder").id;
    run_checked(&mut sim, 2);
    let original_genome = sim.career(id).unwrap().genome.clone();
    let snapshot = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();

    // A career record observing an older genome (e.g. test-only direct cell
    // genome edit) is reconciled to the authoritative cells section.
    let mut stale = snapshot.clone();
    let stale_genome =
        GenomeRefV1::new(original_genome.isa_version, Digest::from_bytes([0xAB; 32]));
    assert_ne!(stale_genome, original_genome);
    stale.scheduler.careers.as_mut().unwrap().live[0].genome = stale_genome;
    let restored = Simulation::from_snapshot_v2(&stale).unwrap();
    assert_eq!(restored.career(id).unwrap().genome, original_genome);
    assert_eq!(restored.state_hash(), sim.state_hash());

    // Genuine identity drift (birth depth) still fails restore.
    let mut bad_identity = snapshot.clone();
    bad_identity.scheduler.careers.as_mut().unwrap().live[0].birth_depth += 1;
    let err = Simulation::from_snapshot_v2(&bad_identity).unwrap_err();
    assert!(
        err.to_string().contains("career identity mismatch"),
        "unexpected error: {err}"
    );

    // Protocol-level malformed career rows are rejected before restore.
    let mut bad_archived = snapshot.clone();
    bad_archived.scheduler.careers.as_mut().unwrap().live[0].death = Some((1, 1));
    assert!(Simulation::from_snapshot_v2(&bad_archived).is_err());
}

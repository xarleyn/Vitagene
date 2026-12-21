//! VIT-111 VGEN v2 mutator locus, copy-fidelity cost and snapshot tests.

#![allow(clippy::field_reassign_with_default)]

use super::*;
use tempfile::TempDir;
use vitagene_cell::LifecycleState;
use vitagene_core::{CellId, Tick};
use vitagene_evolution::{
    DEFAULT_FIDELITY_COST_PER_FULL_RAW, MUTATION_RATE_SCALE, OffspringConfig,
};
use vitagene_genome::{FIDELITY_SCALE, Genome, MutationKind, MutatorLocus, assemble};
use vitagene_lineage::MutationKind as LineageMutationKind;
use vitagene_persistence::{CommitRequest, VgsImportOptions, WorldRepository};
use vitagene_protocol::CheckpointReason;
use vitagene_protocol::snapshot_v2::{SchedulerStateV2, WorldConfigV2};

const G0_ASM: &str = include_str!("../../../../../assets/genomes/reference/g0_phototroph.asm");
const HOLD_ASM: &str = "GENE Hold\n    HALT\nEND\n";

fn step_checked(sim: &mut Simulation) {
    sim.step().unwrap();
    let audit = sim.audit();
    assert!(
        audit.balanced,
        "unbalanced at tick {}: matter={} energy={} heat={} pool={}",
        sim.tick(),
        audit.matter_residual_raw,
        audit.energy_residual_raw,
        audit.heat_raw,
        audit.energy_pool_raw
    );
}

fn spectrum_only(kind: MutationKind, weight: u16) -> MutatorLocus {
    let mut weights = [0u16; 9];
    weights[kind.index()] = weight;
    MutatorLocus::weighted(0, weights, 0)
}

fn ready_division_config(fidelity_cost_per_full_raw: i32) -> SimConfig {
    let mut config = SimConfig {
        initial_cells: 1,
        max_cells: 16,
        ..SimConfig::default()
    };
    config.cell = vitagene_cell::CellConfig {
        initial_energy_raw: 2_000 * 256,
        initial_biomass_raw: 16 * 65_536,
        initial_membrane_raw: 8 * 65_536,
        ..vitagene_cell::CellConfig::default()
    };
    config.offspring = OffspringConfig {
        mutation_enabled: false,
        mutation_rate_ppm: 0,
        fidelity_cost_per_full_raw,
        ..OffspringConfig::default()
    };
    config
}

fn run_ready_division(genome: &Genome, fidelity_cost_per_full_raw: i32) -> (Simulation, CellId) {
    let config = ready_division_config(fidelity_cost_per_full_raw);
    let mut sim = Simulation::new(config, genome).unwrap();
    let parent_id = sim.cells().iter().next().expect("founder cell").id;
    let cell = sim.cells.get_mut(parent_id).unwrap();
    cell.lifecycle = LifecycleState::ReadyToDivide {
        started_tick: Tick(0),
        ready_tick: Tick(0),
        expires_tick: Tick(100_000),
        genome_len_instructions: 2,
        duration_ticks: 1,
        reserved_b_raw: 8 * 65_536,
        reserved_m_raw: 4 * 65_536,
    };
    sim.divide_requests.insert(parent_id);
    for _ in 0..6 {
        step_checked(&mut sim);
    }
    assert_eq!(sim.counters().births, 1, "exactly one manual division");
    (sim, parent_id)
}

#[test]
fn higher_fidelity_pays_measurable_division_energy_and_heat_with_balanced_audit() {
    let legacy = assemble(HOLD_ASM).unwrap();
    let half_fidelity_locus = MutatorLocus::uniform(FIDELITY_SCALE / 2);
    let high = legacy.clone().with_mutator_locus(half_fidelity_locus);
    assert_eq!(legacy.effective_mutator_locus().fidelity_q16, 0);
    let expected_cost =
        half_fidelity_locus.fidelity_cost_raw(i64::from(DEFAULT_FIDELITY_COST_PER_FULL_RAW));
    assert!(expected_cost > 0);

    let (low_sim, low_parent) = run_ready_division(&legacy, DEFAULT_FIDELITY_COST_PER_FULL_RAW);
    let (high_sim, high_parent) = run_ready_division(&high, DEFAULT_FIDELITY_COST_PER_FULL_RAW);

    assert_eq!(low_sim.counters().fidelity_energy_spent_raw, 0);
    assert_eq!(high_sim.counters().fidelity_energy_spent_raw, expected_cost);
    assert_eq!(
        high_sim.heat_raw - low_sim.heat_raw,
        expected_cost,
        "fidelity cost must be charged as heat on top of identical behavior"
    );
    assert!(
        high_sim.heat_raw > low_sim.heat_raw,
        "higher fidelity must spend measurable extra heat"
    );
    let low_parent_cell = low_sim.cells().get(low_parent).unwrap();
    let high_parent_cell = high_sim.cells().get(high_parent).unwrap();
    assert_eq!(
        i64::from(low_parent_cell.energy_raw) - i64::from(high_parent_cell.energy_raw),
        expected_cost,
        "extra fidelity cost is deducted from the parent cell energy"
    );
    // Both worlds are exactly conserved and continue deterministically.
    assert!(low_sim.audit().balanced);
    assert!(high_sim.audit().balanced);
    assert_eq!(low_sim.audit().energy_residual_raw, 0);
    assert_eq!(high_sim.audit().energy_residual_raw, 0);
    assert_eq!(low_sim.audit().matter_residual_raw, 0);
    assert_eq!(high_sim.audit().matter_residual_raw, 0);
    assert_eq!(high_sim.counters().division_energy_spent_raw, 64 * 256);
    assert_eq!(low_sim.counters().division_energy_spent_raw, 64 * 256);
}

#[test]
fn different_mutator_loci_same_seed_reproducibly_differ_in_spectrum_and_frequency() {
    let base = assemble(G0_ASM).unwrap();
    let point_genome = base
        .clone()
        .with_mutator_locus(spectrum_only(MutationKind::Point, 100));
    let insertion_genome = base
        .clone()
        .with_mutator_locus(spectrum_only(MutationKind::Insertion, 100));
    let half_genome = base
        .clone()
        .with_mutator_locus(MutatorLocus::uniform(FIDELITY_SCALE / 2));

    let run = |genome: &Genome, seed: u64, ticks: u64| -> Simulation {
        let mut config = SimConfig {
            seed,
            initial_cells: 2,
            max_cells: 32,
            ..SimConfig::default()
        };
        config.offspring = OffspringConfig {
            mutation_enabled: true,
            mutation_rate_ppm: MUTATION_RATE_SCALE,
            fidelity_cost_per_full_raw: DEFAULT_FIDELITY_COST_PER_FULL_RAW,
            ..OffspringConfig::default()
        };
        let mut sim = Simulation::new(config, genome).unwrap();
        for _ in 0..ticks {
            step_checked(&mut sim);
        }
        sim
    };

    let point_a = run(&point_genome, 11, 420);
    let point_b = run(&point_genome, 11, 420);
    assert_eq!(point_a.state_hash(), point_b.state_hash());
    assert_eq!(point_a.counters(), point_b.counters());
    assert!(point_a.counters().births > 0);
    assert!(point_a.counters().mutation_events > 0);
    assert_eq!(
        point_a.counters().mutation_kind_counts[MutationKind::Point.index()],
        point_a.counters().mutation_events
    );
    assert!(
        point_a
            .counters()
            .mutation_kind_counts
            .iter()
            .enumerate()
            .all(|(idx, count)| idx == MutationKind::Point.index() || *count == 0)
    );
    for record in point_a.lineage().iter() {
        if !record.mutation_kind.is_origin() {
            assert_eq!(record.mutation_kind, LineageMutationKind::Point);
        }
    }

    let insert = run(&insertion_genome, 11, 420);
    assert!(insert.counters().mutation_events > 0);
    assert_eq!(
        insert.counters().mutation_kind_counts[MutationKind::Insertion.index()],
        insert.counters().mutation_events
    );
    assert!(
        insert
            .counters()
            .mutation_kind_counts
            .iter()
            .enumerate()
            .all(|(idx, count)| idx == MutationKind::Insertion.index() || *count == 0)
    );
    assert_ne!(
        point_a.counters().mutation_kind_counts,
        insert.counters().mutation_kind_counts
    );
    // Different spectra consume different RNG streams and thus intern
    // different genome sets; the same seed remains reproducible.
    assert_ne!(point_a.state_hash(), insert.state_hash());

    let half_a = run(&half_genome, 11, 420);
    let half_b = run(&half_genome, 11, 420);
    assert_eq!(half_a.state_hash(), half_b.state_hash());
    assert_eq!(half_a.counters(), half_b.counters());
    assert!(
        point_a.counters().mutation_events > half_a.counters().mutation_events,
        "higher fidelity must lower mutation frequency: low={} high={}",
        point_a.counters().mutation_events,
        half_a.counters().mutation_events
    );
    assert!(half_a.counters().fidelity_energy_spent_raw > 0);
    assert!(
        half_a.counters().mutation_kind_counts.iter().sum::<u64>()
            + half_a.counters().crossover_mutations
            == half_a.counters().mutation_events
    );
    assert!(half_a.audit().balanced);
}

#[test]
fn vgen_v2_locus_is_inherited_across_generations_and_snapshot_roundtrips() {
    let locus = MutatorLocus::weighted(FIDELITY_SCALE / 2, [4, 1, 1, 1, 1, 1, 1, 2, 1], 2);
    let founder = assemble(G0_ASM).unwrap().with_mutator_locus(locus);
    assert_eq!(founder.format_version(), vitagene_genome::FORMAT_VERSION_V2);
    let mut config = SimConfig {
        seed: 2026,
        initial_cells: 1,
        max_cells: 32,
        ..SimConfig::default()
    };
    config.offspring = OffspringConfig {
        mutation_enabled: true,
        mutation_rate_ppm: MUTATION_RATE_SCALE,
        fidelity_cost_per_full_raw: 12_345,
        ..OffspringConfig::default()
    };
    let mut sim = Simulation::new(config.clone(), &founder).unwrap();
    for _ in 0..420 {
        step_checked(&mut sim);
    }
    assert!(sim.counters().births >= 2);
    assert!(sim.counters().mutation_events > 0);
    assert!(sim.counters().fidelity_energy_spent_raw > 0);
    assert_eq!(
        sim.counters().mutation_kind_counts.iter().sum::<u64>()
            + sim.counters().crossover_mutations,
        sim.counters().mutation_events
    );
    for (_, genome) in sim.genomes().iter() {
        assert_eq!(genome.mutator_locus(), Some(locus));
        assert!(Genome::decode(&genome.encode().unwrap()).is_ok());
    }
    assert!(
        sim.lineage()
            .iter()
            .any(|record| !record.mutation_kind.is_origin()),
        "real run must record at least one mutation lineage node"
    );
    for record in sim.lineage().iter() {
        if !record.mutation_kind.is_origin() {
            assert!(
                [
                    LineageMutationKind::Point,
                    LineageMutationKind::Substitution,
                    LineageMutationKind::Insertion,
                    LineageMutationKind::Deletion,
                    LineageMutationKind::DuplicationSegment,
                    LineageMutationKind::Inversion,
                    LineageMutationKind::Translocation,
                    LineageMutationKind::Regulatory,
                    LineageMutationKind::GenomeDuplication,
                ]
                .contains(&record.mutation_kind)
            );
        }
    }

    let expected_hash = sim.state_hash();
    let snapshot = sim.to_snapshot_v2(crate::host::HOST_WORLD_ID).unwrap();
    assert_eq!(
        snapshot.world_config.offspring.fidelity_cost_per_full_raw,
        Some(12_345)
    );
    let mutation_dto = snapshot
        .scheduler
        .mutation
        .as_ref()
        .expect("scheduler mutation extension present");
    assert_eq!(
        mutation_dto.mutation_kind_counts,
        sim.counters().mutation_kind_counts
    );
    assert_eq!(
        mutation_dto.fidelity_energy_spent_raw,
        sim.counters().fidelity_energy_spent_raw
    );
    // Canonical DTO codec round-trips both additive extensions.
    let cfg_bytes = snapshot.world_config.encode_payload().unwrap();
    assert_eq!(
        WorldConfigV2::decode_payload(&cfg_bytes).unwrap(),
        snapshot.world_config
    );
    let sched_bytes = snapshot.scheduler.encode_payload().unwrap();
    assert_eq!(
        SchedulerStateV2::decode_payload(&sched_bytes).unwrap(),
        snapshot.scheduler
    );

    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_hash(), expected_hash);
    assert_eq!(restored.counters(), sim.counters());
    assert_eq!(restored.audit(), sim.audit());

    let mut uninterrupted = sim;
    let mut continued = restored;
    for _ in 0..80 {
        step_checked(&mut uninterrupted);
        step_checked(&mut continued);
        assert_eq!(continued.state_hash(), uninterrupted.state_hash());
    }
    assert_eq!(continued.state_hash(), uninterrupted.state_hash());
    assert_eq!(continued.counters(), uninterrupted.counters());
    for (_, genome) in continued.genomes().iter() {
        assert_eq!(genome.mutator_locus(), Some(locus));
    }

    // Determinism from genesis with the identical seed/config/genome.
    let mut twin = Simulation::new(config, &founder).unwrap();
    for _ in 0..420 {
        step_checked(&mut twin);
    }
    assert_eq!(twin.state_hash(), expected_hash);
}

#[test]
fn forced_divisions_inherit_locus_across_multiple_generations_and_snapshot() {
    let locus = spectrum_only(MutationKind::Point, 100);
    let founder = assemble(HOLD_ASM).unwrap().with_mutator_locus(locus);
    let mut config = ready_division_config(DEFAULT_FIDELITY_COST_PER_FULL_RAW);
    config.cell.initial_energy_raw = 64_000 * 256;
    config.offspring.mutation_enabled = true;
    config.offspring.mutation_rate_ppm = MUTATION_RATE_SCALE;
    let mut sim = Simulation::new(config, &founder).unwrap();
    let mut parent_id = sim.cells().iter().next().unwrap().id;
    let mut depths = Vec::new();
    for generation in 1..=4u32 {
        {
            let cell = sim.cells.get_mut(parent_id).unwrap();
            cell.lifecycle = LifecycleState::ReadyToDivide {
                started_tick: sim.tick,
                ready_tick: sim.tick,
                expires_tick: Tick(sim.tick.get() + 100_000),
                genome_len_instructions: 1,
                duration_ticks: 1,
                reserved_b_raw: 8 * 65_536,
                reserved_m_raw: 4 * 65_536,
            };
        }
        let births_before = sim.counters().births;
        let mutations_before = sim.counters().mutation_events;
        sim.divide_requests.insert(parent_id);
        step_checked(&mut sim);
        step_checked(&mut sim);
        assert_eq!(sim.counters().births, births_before + 1);
        assert_eq!(sim.counters().mutation_events, mutations_before + 1);
        let child = sim
            .cells()
            .iter()
            .filter(|cell| cell.birth_depth == generation)
            .max_by_key(|cell| cell.id)
            .expect("new daughter");
        depths.push(child.birth_depth);
        assert_eq!(
            sim.genomes().get(child.genome).unwrap().mutator_locus(),
            Some(locus)
        );
        parent_id = child.id;
    }
    assert_eq!(depths, vec![1, 2, 3, 4]);
    assert_eq!(sim.counters().mutation_events, 4);
    assert_eq!(
        sim.counters().mutation_kind_counts[MutationKind::Point.index()],
        4
    );
    assert_eq!(sim.counters().fidelity_energy_spent_raw, 0);
    assert!(sim.audit().balanced);
    let max_depth = sim
        .lineage()
        .iter()
        .map(|record| record.birth_depth)
        .max()
        .unwrap_or(0);
    assert_eq!(max_depth, 4);
    for record in sim.lineage().iter() {
        if !record.mutation_kind.is_origin() {
            assert_eq!(record.mutation_kind, LineageMutationKind::Point);
        }
    }
    let expected_hash = sim.state_hash();
    let snapshot = sim.to_snapshot_v2(crate::host::HOST_WORLD_ID).unwrap();
    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_hash(), expected_hash);
    assert_eq!(restored.counters(), sim.counters());
    assert_eq!(
        restored
            .lineage()
            .iter()
            .map(|record| record.birth_depth)
            .max(),
        Some(4)
    );
    for (_, genome) in restored.genomes().iter() {
        assert_eq!(genome.mutator_locus(), Some(locus));
    }
    assert!(restored.audit().balanced);
}

#[test]
fn vgen_v2_snapshot_persists_through_repository_and_vgs_roundtrip() {
    let locus = MutatorLocus::uniform(FIDELITY_SCALE / 4);
    let founder = assemble(G0_ASM).unwrap().with_mutator_locus(locus);
    let mut config = SimConfig {
        seed: 77,
        initial_cells: 1,
        max_cells: 16,
        ..SimConfig::default()
    };
    config.offspring = OffspringConfig {
        mutation_enabled: true,
        mutation_rate_ppm: 500_000,
        fidelity_cost_per_full_raw: DEFAULT_FIDELITY_COST_PER_FULL_RAW,
        ..OffspringConfig::default()
    };
    let mut sim = Simulation::new(config, &founder).unwrap();
    for _ in 0..140 {
        step_checked(&mut sim);
    }
    assert!(sim.counters().mutation_events > 0);
    let expected_hash = sim.state_hash();
    let snapshot = sim.to_snapshot_v2(crate::host::HOST_WORLD_ID).unwrap();

    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let checkpoint_id = repo
        .commit_snapshot_v2(
            &snapshot,
            CommitRequest::manual(crate::host::HOST_BRANCH_ID, None, "vitagene-test")
                .with_reasons(vec![CheckpointReason::Manual]),
        )
        .unwrap();
    let loaded = repo.load_checkpoint_v2(checkpoint_id).unwrap();
    let restored = Simulation::from_snapshot_v2(&loaded).unwrap();
    assert_eq!(restored.state_hash(), expected_hash);
    assert_eq!(restored.counters(), sim.counters());
    assert!(repo.verify(true).unwrap().is_ok());

    let vgs_path = dir.path().join("vgen_v2_roundtrip.vgs");
    repo.export_vgs_v2(&[checkpoint_id], &vgs_path).unwrap();
    let imported_dir = TempDir::new().unwrap();
    let imported_repo = WorldRepository::open(imported_dir.path()).unwrap();
    let summary = imported_repo
        .import_vgs(&vgs_path, &VgsImportOptions::default())
        .unwrap();
    assert!(summary.root_count > 0);
    assert!(summary.checkpoints_inserted > 0);
    let imported_loaded = imported_repo.load_checkpoint_v2(checkpoint_id).unwrap();
    let imported_restored = Simulation::from_snapshot_v2(&imported_loaded).unwrap();
    assert_eq!(imported_restored.state_hash(), expected_hash);
    assert_eq!(imported_restored.counters(), sim.counters());
    for (_, genome) in imported_restored.genomes().iter() {
        assert_eq!(genome.mutator_locus(), Some(locus));
    }
}

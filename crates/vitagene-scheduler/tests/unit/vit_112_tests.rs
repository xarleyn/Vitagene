//! VIT-112 scheduler tests: HGT constant-pool remap, repeated lineage event
//! ids, birth depth conservation and deterministic conjugation/crossover.

#![allow(clippy::field_reassign_with_default)]

use super::*;
use vitagene_cell::LifecycleState;
use vitagene_core::{CellId, Fx, GenomeId, Pcg32, STREAM_MUTATION, Tick, Vec2};
use vitagene_evolution::{
    DEFAULT_FIDELITY_COST_PER_FULL_RAW, MUTATION_RATE_SCALE, OffspringConfig, reproduce_genome,
};
use vitagene_genevm::{CellActions, GeneVm, SenseInputs, VmConfig};
use vitagene_genome::{Genome, GenomeStore, MutationKind, MutatorLocus, assemble};
use vitagene_lineage::{EdgeKind, MutationKind as LineageMutationKind};
use vitagene_protocol::snapshot_v2::{
    ConjugationConfigV2, LineageStateV2, SchedulerConjugationV2, SchedulerStateV2, WorldConfigV2,
};
use vitagene_world::WorldConfig;

const STEAL_ASM: &str =
    "GENE Steal\n    LOAD R0, #0\n    EXCHANGE R0\n    INTEGRATE 1\n    SILENCE Steal\nEND\n";
const DONOR_ASM: &str = "GENE Borrow\n    HALT\nEND\n";

const RECIPIENT_POOL_ASM: &str =
    "GENE Host\n    LOAD R0, #0\n    EXCHANGE R0\n    INTEGRATE 1\n    SILENCE Host\nEND\n";
const DONOR_POOL_ASM: &str = "CONST 0\nGENE BorrowPool\n    LOAD R1, POOL[0]\n    HALT\nEND\n";

const CROSSOVER_RECIPIENT_ASM: &str = "\
MUTATOR FIDELITY 0 CROSSOVER 2 WEIGHTS 1 1 1 1 1 1 1 1 1
GENE Host
    LOAD R0, #0
    EXCHANGE R0
    INTEGRATE 1
    SILENCE Host
    HALT
END
GENE MarkHost
    HALT
END
";

const CROSSOVER_DONOR_ASM: &str = "\
MUTATOR FIDELITY 0 CROSSOVER 2 WEIGHTS 1 1 1 1 1 1 1 1 1
GENE DonorA
    HALT
END
GENE DonorB
    HALT
END
";

fn base_config() -> SimConfig {
    let mut config = SimConfig::default();
    config.initial_cells = 0;
    config.world = WorldConfig::new(8, 8, Fx::from_int(4)).with_chunk_size(8);
    config.light_uniform_raw = 0;
    config.nutrients_uniform_raw = 0;
    config.initial_fuel_raw_per_cell = 0;
    config.initial_detritus_raw_per_cell = 0;
    config
}

fn step_checked(sim: &mut Simulation) {
    sim.step().unwrap();
    let audit = sim.audit();
    assert!(
        audit.balanced,
        "audit unbalanced at tick {}: matter_residual={} energy_residual={} heat={} pool={}",
        sim.tick(),
        audit.matter_residual_raw,
        audit.energy_residual_raw,
        audit.heat_raw,
        audit.energy_pool_raw
    );
}

fn intern_asm(sim: &mut Simulation, asm: &str) -> GenomeId {
    let genome: Genome = assemble(asm).expect("asm assembles");
    sim.genomes.intern_genome(&genome).expect("intern")
}

#[test]
fn integrating_at_zero_keeps_the_previous_mark_on_its_gene_in_ruleset_three() {
    let host = assemble(
        "GENE Flag PRIORITY 0\n LOAD R6, #7\n HALT\nEND\n\
         GENE Host PRIORITY 20 WHEN AGE < 3\n SILENCE Flag\n EXCHANGE R0\n INTEGRATE 0\n HALT\nEND\n"
    ).unwrap();
    let donor = assemble("GENE Borrow\n LOAD R7, #9\n HALT\nEND\n").unwrap();
    for ruleset in [Ruleset::Legacy, Ruleset::Ecology, Ruleset::EcologyV3] {
        let mut config = base_config();
        config.initial_cells = 2;
        config.ruleset = ruleset;
        let mut sim = Simulation::new_with_founders_at(
            config,
            &[host.clone(), donor.clone()],
            Some(&[
                Vec2::from_ints(2, 2),
                Vec2::new(Fx::from_ratio(7, 2), Fx::from_int(2)),
            ]),
        )
        .unwrap();
        for _ in 0..2 {
            step_checked(&mut sim);
        }
        let cell = CellId(1);
        assert_eq!(sim.counters().hgt_integrations, 1);
        let genome = sim
            .genomes()
            .get(sim.cells().get(cell).unwrap().genome)
            .unwrap();
        assert_eq!(genome.genes[0].name, "Borrow");
        assert_eq!(genome.genes[1].name, "Flag");
        let mask = sim.vm_states[&cell].epigenome.mask();
        if ruleset == Ruleset::EcologyV3 {
            assert_eq!(mask, &[true, false, true]);
        } else {
            assert_eq!(mask, &[false, true]);
        }
        let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
        let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
        restored.set_workers(2).unwrap();
        for _ in 0..2 {
            step_checked(&mut sim);
            step_checked(&mut restored);
            assert_eq!(sim.state_hash(), restored.state_hash());
            assert!(
                sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap()
                    == restored.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap()
            );
        }
        let expected = if ruleset == Ruleset::EcologyV3 {
            [0, 9 * Fx::ONE_RAW]
        } else {
            [7 * Fx::ONE_RAW, 0]
        };
        assert_eq!(&sim.vm_states[&cell].registers[6..8], &expected);
    }
}

#[test]
fn checked_conjugation_preserves_marks_rng_and_costs_including_full_pool_rejection() {
    let source = "MUTATOR FIDELITY 0 CROSSOVER 2 WEIGHTS 1 1 1 1 1 1 1 1 1\n\
        GENE Host PRIORITY 20\n SILENCE Host\n SILENCE Old\n EXCHANGE R0\n INTEGRATE 0\nEND\n\
        GENE Old\n LOAD R5, #4\nEND\n";
    let donor = assemble(
        "MUTATOR FIDELITY 0 CROSSOVER 2 WEIGHTS 1 1 1 1 1 1 1 1 1\n\
        CONST 7\nGENE Borrow WHEN ACTIVE:0 == 1\n LOAD R7, POOL[0]\nEND\n",
    )
    .unwrap();
    for full in [false, true] {
        let mut host = assemble(source).unwrap();
        if full {
            host.constants = vec![1; vitagene_genome::MAX_CONSTANTS];
        }
        let mut chosen = None;
        for seed in 1..=512 {
            let mut cfg = base_config();
            cfg.seed = seed;
            cfg.ruleset = Ruleset::EcologyV3;
            cfg.conjugation.enabled = true;
            cfg.initial_cells = 2;
            let sim = Simulation::new_with_founders_at(
                cfg,
                &[host.clone(), donor.clone()],
                Some(&[
                    Vec2::from_ints(2, 2),
                    Vec2::new(Fx::from_ratio(7, 2), Fx::from_int(2)),
                ]),
            )
            .unwrap();
            let mut expected_rng = sim.rng_mutation;
            let old = vitagene_evolution::recombine_genomes_with_crossover(
                &host,
                &donor,
                &mut expected_rng,
            );
            if old.genes.len() == 2 && old.genes[0].name == "Host" && old.genes[1].name == "Borrow"
            {
                chosen = Some((sim, expected_rng));
                break;
            }
        }
        let (mut sim, expected_rng) = chosen.unwrap();
        let before = sim.lineage().clone();
        let id = CellId(1);
        for _ in 0..2 {
            step_checked(&mut sim);
        }
        assert_eq!(sim.rng_mutation, expected_rng);
        assert_eq!(sim.counters().hgt_exchanges, 1);
        assert_eq!(sim.counters().hgt_integrations, u64::from(!full));
        assert_eq!(sim.counters().hgt_rejections, u64::from(full));
        assert_eq!(
            sim.counters().hgt_energy_spent_raw,
            if full { 128 } else { 128 + 512 }
        );
        assert_eq!(
            sim.counters().conjugation_energy_spent_raw,
            if full {
                0
            } else {
                i64::from(DEFAULT_CONJUGATION_CROSSOVER_COST_RAW)
            }
        );
        if full {
            assert_eq!(sim.lineage(), &before);
            assert_eq!(sim.genomes().len(), 2);
        }
        assert_eq!(sim.vm_states[&id].epigenome.mask(), &[false, !full]);
        let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
        let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
        restored.set_workers(2).unwrap();
        for _ in 0..2 {
            step_checked(&mut sim);
            step_checked(&mut restored);
            assert_eq!(sim.state_hash(), restored.state_hash());
            assert!(
                sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap()
                    == restored.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap()
            );
        }
        assert_eq!(
            sim.vm_states[&id].register(7),
            if full { 0 } else { 7 * Fx::ONE_RAW }
        );
    }
}

#[test]
fn hgt_integrate_remaps_donor_pool_and_executes_without_invalid_address() {
    let mut recipient = assemble(RECIPIENT_POOL_ASM).expect("recipient asm");
    recipient.constants = vec![42];
    let mut donor = assemble(DONOR_POOL_ASM).expect("donor asm");
    donor.constants = vec![7];
    assert!(recipient.validate().is_ok());
    assert!(donor.validate().is_ok());

    let mut sim = Simulation::new(base_config(), &recipient).expect("sim builds");
    let recipient_id = sim.genomes.intern_genome(&recipient).unwrap();
    let donor_id = sim.genomes.intern_genome(&donor).unwrap();
    let recipient_cell = sim
        .spawn_cell_at(recipient_id, Vec2::new(Fx::from_int(2), Fx::from_int(2)))
        .unwrap();
    let donor_cell = sim
        .spawn_cell_at(
            donor_id,
            Vec2::new(Fx::from_raw(3 * 65_536 + 32_768), Fx::from_int(2)),
        )
        .unwrap();
    step_checked(&mut sim);
    step_checked(&mut sim);

    assert_eq!(sim.counters().hgt_exchanges, 1);
    assert_eq!(sim.counters().hgt_integrations, 1);
    assert_eq!(sim.counters().hgt_energy_spent_raw, 128 + 512);
    let child_id = sim.cells().get(recipient_cell).unwrap().genome;
    assert_ne!(child_id, recipient_id);
    assert_ne!(child_id, donor_id);
    assert_eq!(sim.cells().get(donor_cell).unwrap().genome, donor_id);
    assert_eq!(sim.genomes().get(recipient_id), Some(&recipient));
    assert_eq!(sim.genomes().get(donor_id), Some(&donor));

    let child = sim.genomes().get(child_id).expect("child genome").clone();
    assert!(child.validate().is_ok());
    assert!(child.constants.contains(&7));
    let borrowed = child
        .genes
        .iter()
        .find(|gene| gene.name == "BorrowPool")
        .expect("donor gene present");
    let load_index = borrowed
        .instructions
        .iter()
        .find(|insn| insn.opcode() == Some(vitagene_genome::Opcode::Load) && insn.rb() == 1)
        .map(|insn| insn.imm14_raw() as usize)
        .expect("pool load present");
    assert_eq!(child.constants[load_index], 7);

    // Execute the remapped donor gene in the recipient constant-pool context:
    // it must load 7 (raw) with zero faults, never InvalidAddress.
    let mut single = Genome::new(vec![borrowed.clone()]);
    single.constants = child.constants.clone();
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10_000);
    let report = vm.run_tick(&single, &SenseInputs::new(), &mut CellActions::new());
    assert_eq!(report.faults, 0);
    assert_eq!(vm.state.register(1), 7);
    assert_ne!(
        vm.state.last_fault,
        Some(vitagene_genevm::FaultKind::InvalidAddress)
    );

    // The full child genome also runs cleanly through the VM.
    let mut full_vm = GeneVm::with_fuel(VmConfig::default(), 10_000);
    let full_report = full_vm.run_tick(&child, &SenseInputs::new(), &mut CellActions::new());
    assert_eq!(full_report.faults, 0);
    assert_eq!(full_vm.state.register(1), 7);
}

#[test]
fn late_convergence_preserves_a_child_born_before_the_second_parent_occurrence() {
    use vitagene_persistence::{CommitRequest, WorldRepository};

    let mut weights = [0u16; 9];
    weights[MutationKind::GenomeDuplication.index()] = 1;
    let original = assemble("GENE Basal\n    HALT\nEND\n")
        .unwrap()
        .with_mutator_locus(MutatorLocus::weighted(0, weights, 0));
    let mut cfg = base_config();
    cfg.initial_cells = 2;
    cfg.max_cells = 4;
    cfg.initial_spacing = Fx::from_int(8);
    cfg.cell.initial_energy_raw = 2_000 * 256;
    cfg.cell.initial_biomass_raw = 16 * 65_536;
    cfg.cell.initial_membrane_raw = 8 * 65_536;
    cfg.offspring = OffspringConfig::with_mutation(MUTATION_RATE_SCALE);
    let mut store = GenomeStore::new();
    let a = store.intern_genome(&original).unwrap();
    let mut rng = Pcg32::new(cfg.seed, u64::from(STREAM_MUTATION));
    let b = reproduce_genome(&mut store, a, &cfg.offspring, &mut rng).unwrap();
    let duplicate = store.get(b.genome_id).unwrap().clone();
    let mut sim = Simulation::new_with_founders(cfg, &[original, duplicate]).unwrap();
    let b_id = sim.cells().get(CellId(2)).unwrap().genome;
    // B -> C first. A -> B later must not retroactively deepen C.
    for id in [CellId(2), CellId(1)] {
        sim.cells.get_mut(id).unwrap().lifecycle = LifecycleState::ReadyToDivide {
            started_tick: Tick(0),
            ready_tick: Tick(0),
            expires_tick: Tick(100),
            genome_len_instructions: 1,
            duration_ticks: 1,
            reserved_b_raw: 8 * 65_536,
            reserved_m_raw: 4 * 65_536,
        };
        sim.divide_requests.insert(id);
        step_checked(&mut sim);
        step_checked(&mut sim);
    }
    assert_eq!(sim.counters().births, 2);
    assert_eq!(sim.cells().get(CellId(4)).unwrap().genome, b_id);
    let c_id = sim.cells().get(CellId(3)).unwrap().genome;
    assert_eq!(sim.lineage().records_for_genome(b_id).len(), 2);
    assert_eq!(sim.lineage().depth_of(c_id), Some(1));
    let snapshot = sim.to_snapshot_v2_complete(crate::HOST_WORLD_ID).unwrap();
    let dir = tempfile::TempDir::new().unwrap();
    let request = CommitRequest::manual(crate::HOST_BRANCH_ID, None, "late-convergence");
    let id = WorldRepository::open(dir.path())
        .unwrap()
        .commit_snapshot_v2(&snapshot, request)
        .unwrap();
    let saved = WorldRepository::open(dir.path())
        .unwrap()
        .load_checkpoint_v2(id)
        .unwrap();
    assert_eq!(saved, snapshot);
    let mut restored = Simulation::from_snapshot_v2(&saved).unwrap();
    assert!(
        restored
            .to_snapshot_v2_complete(crate::HOST_WORLD_ID)
            .unwrap()
            == snapshot
    );
    for _ in 0..12 {
        step_checked(&mut sim);
        step_checked(&mut restored);
        assert_eq!(sim.state_hash(), restored.state_hash());
        assert_eq!(sim.counters(), restored.counters());
    }
    assert_eq!(
        sim.to_snapshot_v2_complete(crate::HOST_WORLD_ID).unwrap(),
        restored
            .to_snapshot_v2_complete(crate::HOST_WORLD_ID)
            .unwrap()
    );
}

#[test]
fn repeated_vertical_mutation_events_keep_unique_ids_depths_and_snapshot_hash() {
    let mut weights = [0u16; 9];
    weights[MutationKind::Point.index()] = 1;
    let locus = MutatorLocus::weighted(0, weights, 0);
    let parent_genome = assemble("GENE A\n    HALT\nEND\n")
        .expect("parent asm")
        .with_mutator_locus(locus);

    let mut config = base_config();
    config.seed = 77;
    config.initial_cells = 2;
    config.max_cells = 16;
    config.cell.initial_energy_raw = 2_000 * 256;
    config.cell.initial_biomass_raw = 16 * 65_536;
    config.cell.initial_membrane_raw = 8 * 65_536;
    config.offspring = OffspringConfig {
        mutation_enabled: true,
        mutation_rate_ppm: MUTATION_RATE_SCALE,
        fidelity_cost_per_full_raw: DEFAULT_FIDELITY_COST_PER_FULL_RAW,
        ..OffspringConfig::default()
    };

    // Predict the deterministic first mutation of the parent with the same
    // stateful mutation stream the simulation will use.
    let mut store = GenomeStore::new();
    let test_parent_id = store.intern_genome(&parent_genome).unwrap();
    let mut rng = Pcg32::new(config.seed, u64::from(STREAM_MUTATION));
    let expected = reproduce_genome(&mut store, test_parent_id, &config.offspring, &mut rng)
        .expect("expected offspring");
    assert!(expected.mutated, "spectrum-only point locus must mutate");
    let child_genome = store.get(expected.genome_id).unwrap().clone();

    let mut sim = Simulation::new_with_founders(
        config.clone(),
        &[parent_genome.clone(), child_genome.clone()],
    )
    .expect("sim builds");
    let parent_genome_id = sim
        .genomes()
        .iter()
        .find(|(_, genome)| **genome == parent_genome)
        .map(|(id, _)| id)
        .expect("parent interned");
    let child_genome_id = sim
        .genomes()
        .iter()
        .find(|(_, genome)| **genome == child_genome)
        .map(|(id, _)| id)
        .expect("convergent child interned");
    assert_eq!(
        sim.lineage().records_for_genome(child_genome_id).len(),
        1,
        "convergent genome starts as a founder occurrence"
    );
    let parent_cell = sim
        .cells()
        .iter()
        .find(|cell| cell.genome == parent_genome_id)
        .expect("parent cell")
        .id;
    {
        let cell = sim.cells.get_mut(parent_cell).expect("parent cell mutable");
        cell.lifecycle = LifecycleState::ReadyToDivide {
            started_tick: Tick(0),
            ready_tick: Tick(0),
            expires_tick: Tick(100_000),
            genome_len_instructions: 2,
            duration_ticks: 1,
            reserved_b_raw: 8 * 65_536,
            reserved_m_raw: 4 * 65_536,
        };
    }
    sim.divide_requests.insert(parent_cell);
    for _ in 0..6 {
        step_checked(&mut sim);
    }
    assert_eq!(sim.counters().births, 1);

    let records: Vec<_> = sim.lineage().records_for_genome(child_genome_id);
    assert_eq!(records.len(), 2, "both occurrences must be recorded");
    assert_ne!(records[0].event_id, records[1].event_id);
    let point_record = records
        .iter()
        .find(|record| record.mutation_kind == LineageMutationKind::Point)
        .expect("vertical mutation event recorded");
    assert_eq!(point_record.parent_genome_ids, vec![parent_genome_id]);
    assert_eq!(point_record.birth_depth, 1);
    assert!(
        records
            .iter()
            .any(|record| record.mutation_kind == LineageMutationKind::Founder)
    );

    let event_ids: std::collections::BTreeSet<u64> =
        records.iter().map(|record| record.event_id.raw()).collect();
    let expected_hash = sim.state_hash();
    let snapshot = sim.to_snapshot_v2(crate::host::HOST_WORLD_ID).unwrap();
    assert_eq!(
        snapshot
            .lineage
            .records
            .iter()
            .filter(|record| record.genome_id == child_genome_id.raw())
            .count(),
        2
    );
    let lineage_payload = snapshot.lineage.encode_payload().unwrap();
    let decoded = LineageStateV2::decode_payload(&lineage_payload).unwrap();
    assert_eq!(decoded, snapshot.lineage);
    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_hash(), expected_hash);
    let restored_ids: std::collections::BTreeSet<u64> = restored
        .lineage()
        .records_for_genome(child_genome_id)
        .iter()
        .map(|record| record.event_id.raw())
        .collect();
    assert_eq!(restored_ids, event_ids);
    assert_eq!(
        restored.lineage().records_for_genome(child_genome_id).len(),
        2
    );

    let mut uninterrupted = sim;
    let mut continued = restored;
    for _ in 0..4 {
        step_checked(&mut uninterrupted);
        step_checked(&mut continued);
        assert_eq!(continued.state_hash(), uninterrupted.state_hash());
    }
}

#[test]
fn identical_program_exchange_cannot_publish_a_duplicate_parent_or_abort_a_tick() {
    for (source, crossover, seed) in std::iter::once((STEAL_ASM, false, 42))
        .chain((1..=16).map(|seed| (CROSSOVER_RECIPIENT_ASM, true, seed)))
    {
        let mut cfg = base_config();
        cfg.seed = seed;
        cfg.conjugation.enabled = crossover;
        let mut sim = Simulation::from_asm(cfg, source).unwrap();
        let genome = sim.genomes().iter().next().unwrap().0;
        for x in [2 * 65_536, 3 * 65_536 + 32_768] {
            sim.spawn_cell_at(genome, Vec2::new(Fx::from_raw(x), Fx::from_int(2)))
                .unwrap();
        }
        let before = sim.lineage().clone();
        let mut expected = sim.rng_mutation;
        if crossover {
            let program = sim.genomes().get(genome).unwrap();
            for _ in 0..2 {
                vitagene_evolution::recombine_genomes_with_crossover(
                    program,
                    program,
                    &mut expected,
                );
            }
        }
        step_checked(&mut sim);
        step_checked(&mut sim);
        assert_eq!(sim.counters().hgt_exchanges, 2);
        assert_eq!(sim.counters().hgt_integrations, 0);
        assert_eq!(sim.counters().hgt_rejections, 2);
        assert_eq!(sim.counters().hgt_energy_spent_raw, 2 * 128);
        assert_eq!(sim.counters().conjugation_crossovers, 0);
        assert_eq!(sim.counters().conjugation_energy_spent_raw, 0);
        assert_eq!(sim.rng_mutation, expected);
        assert_eq!(sim.genomes().iter().count(), 1);
        assert_eq!(sim.lineage(), &before);
        let snapshot = sim.to_snapshot_v2_complete(crate::HOST_WORLD_ID).unwrap();
        let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
        step_checked(&mut sim);
        step_checked(&mut restored);
        assert_eq!(sim.state_hash(), restored.state_hash());
    }
}

#[test]
fn extinct_program_returning_by_hgt_is_marked_living_in_ruleset_three() {
    use vitagene_lineage::LineageFate;
    let host = assemble(STEAL_ASM).unwrap();
    let donor = assemble(DONOR_ASM).unwrap();
    let result = vitagene_genome::integrate_donor_gene(&host, &donor, 1).unwrap();
    for ruleset in [Ruleset::Ecology, Ruleset::EcologyV3] {
        let mut config = base_config();
        config.ruleset = ruleset;
        config.initial_cells = 3;
        let mut sim = Simulation::new_with_founders_at(
            config,
            &[host.clone(), donor.clone(), result.clone()],
            Some(&[
                Vec2::from_ints(2, 2),
                Vec2::new(Fx::from_ratio(7, 2), Fx::from_int(2)),
                Vec2::from_ints(16, 16),
            ]),
        )
        .unwrap();
        let program = sim.cells().get(CellId(3)).unwrap().genome;
        sim.kill_cell(CellId(3), vitagene_cell::DeathCause::UserCommand)
            .unwrap();
        assert_eq!(sim.lineage().fate_of(program), Some(LineageFate::Extinct));
        step_checked(&mut sim);
        step_checked(&mut sim);
        assert_eq!(sim.cells().get(CellId(1)).unwrap().genome, program);
        let records = sim.lineage().records_for_genome(program);
        assert_eq!(records.len(), 2);
        assert_eq!(
            records[0].fate,
            if ruleset == Ruleset::EcologyV3 {
                LineageFate::Extant
            } else {
                LineageFate::Extinct
            }
        );
        assert_eq!(records[1].fate, LineageFate::Extant);
        let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
        let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
        assert_eq!(sim.lineage(), restored.lineage());
        assert_eq!(sim.state_hash(), restored.state_hash());
    }
}

#[test]
fn repeated_hgt_occurrences_of_same_genome_keep_unique_ids_and_stable_depth() {
    let mut sim = Simulation::from_asm(base_config(), STEAL_ASM).expect("sim builds");
    let recipient_id = sim.genomes().iter().next().expect("recipient").0;
    let donor_id = intern_asm(&mut sim, DONOR_ASM);
    let recipient_one = sim
        .spawn_cell_at(recipient_id, Vec2::new(Fx::from_int(2), Fx::from_int(2)))
        .unwrap();
    let donor_cell = sim
        .spawn_cell_at(
            donor_id,
            Vec2::new(Fx::from_raw(3 * 65_536 + 32_768), Fx::from_int(2)),
        )
        .unwrap();
    let recipient_two = sim
        .spawn_cell_at(recipient_id, Vec2::new(Fx::from_int(5), Fx::from_int(2)))
        .unwrap();
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(sim.counters().hgt_exchanges, 2);
    assert_eq!(sim.counters().hgt_integrations, 2);
    let child_one = sim.cells().get(recipient_one).unwrap().genome;
    let child_two = sim.cells().get(recipient_two).unwrap().genome;
    assert_eq!(
        child_one, child_two,
        "same deterministic integration result"
    );
    assert_ne!(sim.cells().get(donor_cell).unwrap().genome, child_one);

    let records: Vec<_> = sim.lineage().records_for_genome(child_one);
    assert_eq!(records.len(), 2);
    assert_ne!(records[0].event_id, records[1].event_id);
    for record in &records {
        assert_eq!(
            record.mutation_kind,
            LineageMutationKind::HorizontalTransfer
        );
        assert_eq!(record.birth_depth, 1, "HGT donor must not increase depth");
        assert!(
            record
                .hgt_edges()
                .iter()
                .any(|edge| edge.parent_genome_id == donor_id)
        );
        assert_eq!(record.vertical_parent_ids(), &[recipient_id]);
    }

    let expected_hash = sim.state_hash();
    let snapshot = sim.to_snapshot_v2(crate::host::HOST_WORLD_ID).unwrap();
    let lineage_payload = snapshot.lineage.encode_payload().unwrap();
    assert_eq!(
        LineageStateV2::decode_payload(&lineage_payload).unwrap(),
        snapshot.lineage
    );
    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_hash(), expected_hash);
    assert_eq!(restored.lineage().records_for_genome(child_one).len(), 2);
    let restored_ids: std::collections::BTreeSet<u64> = restored
        .lineage()
        .records_for_genome(child_one)
        .iter()
        .map(|record| record.event_id.raw())
        .collect();
    let original_ids: std::collections::BTreeSet<u64> =
        records.iter().map(|record| record.event_id.raw()).collect();
    assert_eq!(restored_ids, original_ids);
}

fn spawn_conjugation_pair(
    seed: u64,
    enabled: bool,
) -> (Simulation, GenomeId, GenomeId, CellId, CellId) {
    let mut config = base_config();
    config.seed = seed;
    config.conjugation = ConjugationConfig {
        enabled,
        ..ConjugationConfig::default()
    };
    let recipient_genome = assemble(CROSSOVER_RECIPIENT_ASM).expect("recipient asm");
    let donor_genome = assemble(CROSSOVER_DONOR_ASM).expect("donor asm");
    let mut sim = Simulation::new(config, &recipient_genome).expect("sim builds");
    let recipient_id = sim
        .genomes()
        .iter()
        .find(|(_, genome)| **genome == recipient_genome)
        .map(|(id, _)| id)
        .expect("recipient interned");
    let donor_id = sim
        .genomes
        .intern_genome(&donor_genome)
        .expect("donor interned");
    let recipient_cell = sim
        .spawn_cell_at(recipient_id, Vec2::new(Fx::from_int(2), Fx::from_int(2)))
        .unwrap();
    let donor_cell = sim
        .spawn_cell_at(
            donor_id,
            Vec2::new(Fx::from_raw(3 * 65_536 + 32_768), Fx::from_int(2)),
        )
        .unwrap();
    (sim, recipient_id, donor_id, recipient_cell, donor_cell)
}

fn crossover_child_has_both_parents(sim: &Simulation, recipient_cell: CellId) -> bool {
    let Some(cell) = sim.cells().get(recipient_cell) else {
        return false;
    };
    let Some(genome) = sim.genomes().get(cell.genome) else {
        return false;
    };
    let has_recipient = genome
        .genes
        .iter()
        .any(|gene| gene.name == "Host" || gene.name == "MarkHost");
    let has_donor = genome
        .genes
        .iter()
        .any(|gene| gene.name == "DonorA" || gene.name == "DonorB");
    has_recipient && has_donor
}

#[test]
fn conjugation_crossover_is_deterministic_lineage_balanced_and_snapshot_safe() {
    // Find a deterministic seed whose crossover split includes genes from both
    // parents (VIT-111 mutate_crossover draws split points from STREAM_MUTATION).
    let mut chosen_seed = None;
    for seed in 1..=512u64 {
        let (mut sim, _recipient_id, _donor_id, recipient_cell, _donor_cell) =
            spawn_conjugation_pair(seed, true);
        step_checked(&mut sim);
        step_checked(&mut sim);
        if crossover_child_has_both_parents(&sim, recipient_cell) {
            chosen_seed = Some(seed);
            break;
        }
    }
    let seed = chosen_seed.expect("some seed yields a mixed crossover child");

    let (mut sim, recipient_id, donor_id, recipient_cell, donor_cell) =
        spawn_conjugation_pair(seed, true);
    let crossover_cost = i64::from(DEFAULT_CONJUGATION_CROSSOVER_COST_RAW);
    step_checked(&mut sim);
    step_checked(&mut sim);

    let child_id = sim.cells().get(recipient_cell).unwrap().genome;
    assert_ne!(child_id, recipient_id);
    assert_ne!(child_id, donor_id);
    assert_eq!(sim.cells().get(donor_cell).unwrap().genome, donor_id);
    let child = sim.genomes().get(child_id).expect("child genome").clone();
    assert!(child.validate().is_ok());
    assert!(
        child
            .genes
            .iter()
            .any(|gene| gene.name == "Host" || gene.name == "MarkHost")
    );
    assert!(
        child
            .genes
            .iter()
            .any(|gene| gene.name == "DonorA" || gene.name == "DonorB")
    );
    assert_eq!(
        child.mutator_locus(),
        sim.genomes().get(recipient_id).unwrap().mutator_locus()
    );

    assert_eq!(sim.counters().hgt_exchanges, 1);
    assert_eq!(sim.counters().hgt_integrations, 1);
    assert_eq!(sim.counters().hgt_energy_spent_raw, 128 + 512);
    assert_eq!(sim.counters().conjugation_crossovers, 1);
    assert_eq!(sim.counters().conjugation_energy_spent_raw, crossover_cost);
    assert!(sim.audit().balanced);

    let capture = sim.tick_capture();
    assert_eq!(capture.conjugations.len(), 1);
    assert_eq!(capture.conjugations[0].recipient_cell, recipient_cell);
    assert_eq!(capture.conjugations[0].donor_cell, donor_cell);
    assert_eq!(capture.conjugations[0].recipient_genome, recipient_id);
    assert_eq!(capture.conjugations[0].donor_genome, donor_id);
    assert_eq!(capture.conjugations[0].child_genome, child_id);
    assert_eq!(capture.conjugations[0].crossover_cost_raw, crossover_cost);

    let record = sim.lineage().record(child_id).expect("crossover record");
    assert_eq!(record.mutation_kind, LineageMutationKind::Crossover);
    assert_eq!(record.birth_depth, 1, "max(0,0)+1 for founder parents");
    assert_eq!(record.edges.len(), 2);
    assert!(
        record
            .edges
            .iter()
            .all(|edge| edge.kind == EdgeKind::Crossover)
    );
    let edge_parents: std::collections::BTreeSet<GenomeId> = record
        .edges
        .iter()
        .map(|edge| edge.parent_genome_id)
        .collect();
    let expected_parents: std::collections::BTreeSet<GenomeId> =
        [recipient_id, donor_id].into_iter().collect();
    assert_eq!(edge_parents, expected_parents);
    assert_eq!(record.vertical_parent_ids().len(), 2);

    // Legacy conjugation-disabled path keeps HGT fragment semantics and pays
    // no crossover heat; both paths conserve energy.
    let (mut legacy, legacy_recipient, legacy_donor, legacy_cell, _) =
        spawn_conjugation_pair(seed, false);
    step_checked(&mut legacy);
    step_checked(&mut legacy);
    assert_eq!(legacy.counters().conjugation_crossovers, 0);
    assert_eq!(legacy.counters().conjugation_energy_spent_raw, 0);
    let legacy_child_id = legacy.cells().get(legacy_cell).unwrap().genome;
    let legacy_record = legacy
        .lineage()
        .record(legacy_child_id)
        .expect("HGT record");
    assert_eq!(
        legacy_record.mutation_kind,
        LineageMutationKind::HorizontalTransfer
    );
    assert!(
        legacy_record
            .edges
            .iter()
            .all(|edge| edge.kind != EdgeKind::Crossover)
    );
    assert_eq!(legacy_record.birth_depth, 1);
    assert_eq!(
        legacy.genomes().get(legacy_child_id).unwrap().genes.len(),
        3
    );
    assert_eq!(
        legacy.genomes().get(legacy_recipient).unwrap().genes.len(),
        2
    );
    assert!(
        legacy_record
            .hgt_edges()
            .iter()
            .any(|edge| edge.parent_genome_id == legacy_donor)
    );
    assert_eq!(
        sim.heat_raw() - legacy.heat_raw(),
        crossover_cost,
        "extra crossover energy must be charged to heat"
    );

    // Same seed deterministic rerun.
    let (mut repeat, _, repeat_donor, repeat_cell, _) = spawn_conjugation_pair(seed, true);
    step_checked(&mut repeat);
    step_checked(&mut repeat);
    assert_eq!(repeat.cells().get(repeat_cell).unwrap().genome, child_id);
    assert_eq!(
        repeat.genomes().get(child_id),
        Some(&child),
        "same seed must yield the same interned child genome"
    );
    assert_eq!(repeat.state_hash(), sim.state_hash());
    assert_eq!(repeat.counters(), sim.counters());
    let _ = repeat_donor;

    // Snapshot v2 additive extensions roundtrip and restore to the same hash.
    let expected_hash = sim.state_hash();
    let snapshot = sim.to_snapshot_v2(crate::host::HOST_WORLD_ID).unwrap();
    assert_eq!(
        snapshot.world_config.conjugation,
        Some(ConjugationConfigV2 {
            enabled: true,
            crossover_cost_raw: DEFAULT_CONJUGATION_CROSSOVER_COST_RAW,
        })
    );
    let config_bytes = snapshot.world_config.encode_payload().unwrap();
    assert_eq!(
        WorldConfigV2::decode_payload(&config_bytes).unwrap(),
        snapshot.world_config
    );
    let scheduler_conj = snapshot
        .scheduler
        .conjugation
        .expect("scheduler conjugation extension present");
    assert_eq!(
        scheduler_conj,
        SchedulerConjugationV2 {
            conjugation_crossovers: 1,
            conjugation_energy_spent_raw: crossover_cost,
        }
    );
    let scheduler_bytes = snapshot.scheduler.encode_payload().unwrap();
    assert_eq!(
        SchedulerStateV2::decode_payload(&scheduler_bytes).unwrap(),
        snapshot.scheduler
    );
    let lineage_bytes = snapshot.lineage.encode_payload().unwrap();
    assert_eq!(
        LineageStateV2::decode_payload(&lineage_bytes).unwrap(),
        snapshot.lineage
    );
    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_hash(), expected_hash);
    let restored_record = restored
        .lineage()
        .record(child_id)
        .expect("restored record");
    assert_eq!(
        restored_record.mutation_kind,
        LineageMutationKind::Crossover
    );
    assert_eq!(restored_record.edges.len(), 2);

    let mut uninterrupted = sim;
    let mut continued = restored;
    for _ in 0..4 {
        step_checked(&mut uninterrupted);
        step_checked(&mut continued);
        assert_eq!(continued.state_hash(), uninterrupted.state_hash());
    }
}

#[test]
fn conjugation_config_validation_rejects_negative_cost() {
    let mut config = base_config();
    config.conjugation.crossover_cost_raw = -1;
    assert!(matches!(
        config.validate(),
        Err(SimConfigError::InvalidMechanics(_))
    ));
    let mut config = base_config();
    config.conjugation.enabled = true;
    assert!(config.validate().is_ok());
    assert!(!config.conjugation.is_default());
}

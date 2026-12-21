//! Compare each possible ISA v1 sensor operand with complete debugger input.
use super::*;
use vitagene_genome::{CompareOp, Condition, Gene, Instruction, Opcode};

fn derived(program: &Genome) -> SensorReads {
    let mut store = GenomeStore::new();
    let id = store.intern_genome(program).unwrap();
    let reads = store.get_with_reads(id).unwrap().1;
    let mut decoded = GenomeStore::new();
    let from_bytes = decoded.intern(&program.encode().unwrap()).unwrap();
    assert_eq!(reads, decoded.get_with_reads(from_bytes).unwrap().1);
    let reloaded = GenomeStore::from_snapshot(store.export_snapshot()).unwrap();
    assert_eq!(reloaded.get_with_reads(id), Some((program, reads)));
    reads
}

fn program(opcode: Opcode, slot: u8) -> Genome {
    let read = Instruction::encode(opcode, 0, slot, 0, 0);
    Genome::new(vec![Gene::new("Probe", vec![read])])
}

#[test]
fn kin_profiles_match_direct_derivation_for_every_mask_of_a_shared_genome() {
    let genome = assemble(
        "GENE A\n HALT\nEND\nGENE B\n HALT\nEND\nGENE C\n HALT\nEND\n\
         GENE D\n HALT\nEND\nGENE E\n HALT\nEND\nGENE F\n HALT\nEND\n",
    )
    .unwrap();
    let masks = 1u32 << genome.genes.len();
    let cfg = SimConfig {
        initial_cells: masks + 3,
        ..SimConfig::default()
    };
    let mut sim = Simulation::new(cfg, &genome).unwrap();
    for (bits, state) in sim.vm_states.values_mut().take(masks as usize).enumerate() {
        state.epigenome.active = (0..genome.genes.len())
            .map(|i| bits & (1 << i) != 0)
            .collect();
    }
    let long = CellId(u64::from(masks) + 1);
    let short = CellId(long.raw() + 1);
    let missing = CellId(short.raw() + 1);
    let mut extra = vec![false; genome.genes.len()];
    extra.push(true);
    sim.vm_states.get_mut(&long).unwrap().epigenome.active = extra;
    sim.vm_states.get_mut(&short).unwrap().epigenome.active = vec![false];
    sim.vm_states.remove(&missing);

    let profiles = sim.kin_profile_table();
    assert_eq!(profiles.len(), sim.cells.len());
    for (id, cached) in &profiles {
        assert_eq!(cached.as_ref(), &sim.kin_profile(*id).unwrap(), "{id}");
    }
    assert!(std::sync::Arc::ptr_eq(
        &profiles[&long],
        &profiles[&CellId(1)]
    ));
    assert_eq!(profiles[&short].surface.len(), genome.genes.len() - 1);
    assert_eq!(profiles[&missing].surface.len(), genome.genes.len());
    assert_eq!(
        batch_relatedness(&profiles, long)(CellId(1)),
        Some(Fx::ONE_RAW)
    );
    assert_eq!(batch_relatedness(&profiles, long)(CellId(0)), None);
}

#[test]
fn kin_scan_precedes_silencing_but_nonkin_selector_observes_it_across_a_seam() {
    const FAMILY: &str = "NONCODING 4B494E31010001A102A103A104A105A106A107A108A1";
    let programs = [
        // Runs first. Its marker is visible to the scanner until the next VM phase.
        assemble("GENE Echo\n SILENCE Echo\nEND\n").unwrap(),
        assemble(&format!("{FAMILY}\nGENE Relative\n HALT\nEND\n")).unwrap(),
        assemble(&format!(
            "{FAMILY}\nGENE Echo\n SCAN KIN_COUNT -> R0\n SCAN NONKIN_NEAREST_DIR -> R1\n\
             LOAD R2, 0.000030517578125\n LOAD R3, #1\n DIGEST R2, R3\n DIGEST R2, R3\nEND\n"
        ))
        .unwrap(),
        // Same active name as the scanner but a completely different KIN1 cassette.
        assemble("NONCODING 4B494E310100015A025A035A045A055A065A075A085A\nGENE Echo\n HALT\nEND\n")
            .unwrap(),
    ];
    let positions = [
        Vec2::from_ints(2, 4),
        Vec2::from_ints(0, 6),
        Vec2::from_ints(0, 4),
        Vec2::from_ints(14, 4),
    ];
    let mut cfg = SimConfig {
        initial_cells: positions.len() as u32,
        ruleset: crate::Ruleset::Ecology,
        world: vitagene_world::WorldConfig::new(16, 16, Fx::ONE).with_chunk_size(8),
        ..SimConfig::default()
    };
    cfg.physics.contact_stiffness = Fx::ZERO;
    cfg.physics.contact_damping = Fx::ZERO;
    let source = CellId(3);
    for workers in [1, 4] {
        let mut sim =
            Simulation::new_with_founders_at(cfg.clone(), &programs, Some(&positions)).unwrap();
        sim.set_execution_runtime(ExecutionRuntime::new(workers, 1).unwrap())
            .unwrap();
        sim.run_ticks(2).unwrap();
        let vm = sim.vm_state(source).unwrap();
        assert_eq!(vm.register(0), 2 * Fx::ONE_RAW);
        assert_eq!(vm.register(1), Fx::HALF.raw()); // west, across the seam
        assert_eq!(sim.tick_capture().contacts.len(), 2);
        for contact in &sim.tick_capture().contacts {
            assert_eq!((contact.source, contact.target), (source, CellId(1)));
            assert!(contact.digest && contact.energy_received_raw > 0);
        }
        assert!(sim.audit().balanced);
        // All distances tie. The second stranger is west, the first is east.
        for (selector, expected) in [(0, 1), (1, 2), (2, 1), (3, 2), (4, 1), (Fx::ONE_RAW | 2, 4)] {
            assert_eq!(
                sim.resolve_partner_selector(source, selector, false),
                Some(CellId(expected))
            );
        }
    }
}

#[test]
fn all_promoters_and_opcodes_are_considered_even_for_silenced_genes() {
    let energy = derived(&assemble(crate::G0_PHOTOTROPH_ASM).unwrap());
    assert!(energy.channel(Channel::Energy));
    assert!(!reads_kin(energy));
    assert!(!reads_local_fields(energy));
    assert!(!energy.gradients() && !energy.signals());
    assert!(!energy.channel(Channel::Neighbors));
    let mut genome = assemble(
        "GENE Off PRIORITY 20\n SILENCE Next\nEND\nGENE Next WHEN ACTIVE:0 == 1\n HALT\nEND\n",
    )
    .unwrap();
    assert_eq!(derived(&genome), SensorReads::default());
    genome.genes[1]
        .promoter
        .conditions
        .push(Condition::channel(Channel::Kin, CompareOp::Ge, 1));
    assert!(reads_kin(derived(&genome)));
    genome.genes[1]
        .instructions
        .push(Instruction::from_word(u32::MAX));
    assert_eq!(derived(&genome), SensorReads::ALL);
    for op in Opcode::ALL {
        let reads = derived(&program(op, 1));
        assert_eq!(
            reads != SensorReads::default(),
            matches!(
                op,
                Opcode::Sense | Opcode::Gradient | Opcode::Receive | Opcode::Scan
            ),
            "{op:?}"
        );
    }
}

#[test]
fn every_readable_slot_matches_full_inputs_at_a_torus_seam_and_after_rounding() {
    for ruleset in [
        crate::Ruleset::Legacy,
        crate::Ruleset::Ecology,
        crate::Ruleset::EcologyV3,
    ] {
        let cfg = SimConfig {
            initial_cells: 3,
            world: vitagene_world::WorldConfig::new(16, 16, Fx::ONE).with_chunk_size(8),
            ruleset,
            ..SimConfig::default()
        };
        let origin = Vec2::new(Fx::from_ratio(1, 4), Fx::from_ratio(9, 2));
        let positions = [origin, Vec2::from_ints(15, 4), Vec2::from_ints(2, 5)];
        let mut sim =
            Simulation::new_with_founders_at(cfg, &[program(Opcode::Halt, 0)], Some(&positions))
                .unwrap();
        for channel in FieldChannel::ALL {
            for x in 0..16 {
                for y in 0..16 {
                    let raw = 1 + 73 * x + 19 * y + 523 * channel.index() as u32;
                    sim.world.set_field(channel, x, y, Fx::from_raw(raw as i32));
                }
            }
        }
        let mut cell = sim.cells.get(CellId(1)).unwrap().clone();
        cell.energy_raw = i32::MAX;
        cell.damage_raw = 19;
        cell.d_raw = 123;
        let make = |reads: SensorReads| {
            sense_inputs_for_context(
                &sim.world,
                &cell,
                Tick(99_999),
                ruleset,
                Fx::from_int(4),
                Fx::HALF.raw(),
                reads_kin(reads)
                    .then_some(|other| Some(if other == CellId(2) { 55_555 } else { 100 })),
                Some((13, -123_456)),
                None,
                None,
                None,
                reads,
            )
        };
        let full = make(SensorReads::ALL);
        assert_eq!(full.channel_value(Channel::Energy), i32::MAX);
        assert_eq!(full.channel_value(Channel::Age), 32_767 * Fx::ONE_RAW);
        assert_eq!(full.channel_value(Channel::Neighbors), 2 * Fx::ONE_RAW);
        assert_ne!(full.gradient_value(Channel::Light), 0);
        assert_eq!(full.received_signals[13], -123_456);
        if ruleset.uses_ecology() {
            assert_eq!(full.kin_similarity(), 55_555);
            assert_eq!(full.scan_value(ScanChannel::KinStrangerMin), 100);
        }
        for slot in 0..16u8 {
            let channel = Channel::from_u8(slot).unwrap();
            let scan = ScanChannel::from_u8(slot).unwrap();
            let sense = make(derived(&program(Opcode::Sense, slot)));
            let gradient = make(derived(&program(Opcode::Gradient, slot)));
            let scanned = make(derived(&program(Opcode::Scan, slot)));
            let received = make(derived(&program(Opcode::Receive, slot)));
            let mut conditional = program(Opcode::Halt, 0);
            conditional.genes[0]
                .promoter
                .conditions
                .push(Condition::channel(channel, CompareOp::Ge, 1));
            let promoter = make(derived(&conditional));
            assert_eq!(
                sense.channel_value(channel),
                full.channel_value(channel),
                "{channel:?}"
            );
            assert_eq!(
                promoter.channel_value(channel),
                full.channel_value(channel),
                "{channel:?}"
            );
            assert_eq!(
                gradient.gradient_value(channel),
                full.gradient_value(channel),
                "{channel:?}"
            );
            assert_eq!(scanned.scan_value(scan), full.scan_value(scan), "{scan:?}");
            assert_eq!(
                received.received_signals[slot as usize],
                full.received_signals[slot as usize]
            );
        }
    }
}

#[test]
fn wide_offset_gradient_samples_the_same_column_in_both_directions() {
    use crate::Ruleset::{Ecology, EcologyV3, Legacy};
    use vitagene_world::{Boundary, WorldConfig};

    // On a two-column torus, both one-step probes from the second center
    // must reach the first center even if the positive sum exceeds Q16.16.
    for boundary in [Boundary::Walled, Boundary::Toroidal] {
        let cfg = SimConfig {
            initial_cells: 1,
            world: WorldConfig::new(2, 1, Fx::from_int(16_383)).with_boundary(boundary),
            ..SimConfig::default()
        };
        let pos = Vec2::new(Fx::from_ratio(49_149, 2), Fx::ONE);
        let mut sim =
            Simulation::new_with_founders_at(cfg, &[program(Opcode::Gradient, 2)], Some(&[pos]))
                .unwrap();
        sim.world.set_field(FieldChannel::Light, 0, 0, Fx::ZERO);
        sim.world.set_field(FieldChannel::Light, 1, 0, Fx::ONE);
        let cell = sim.cells.get(CellId(1)).unwrap();
        let gradient = |ruleset| {
            sense_inputs_for(&sim.world, cell, Tick(0), ruleset).gradient_value(Channel::Light)
        };
        let old = sim
            .world
            .sample_field(FieldChannel::Light, Vec2::new(Fx::MAX, pos.y))
            .raw();
        assert_ne!(old, 0);
        assert_eq!(gradient(Legacy), old);
        assert_eq!(gradient(Ecology), old);
        assert_eq!(
            gradient(EcologyV3),
            if boundary == Boundary::Toroidal {
                0
            } else {
                Fx::ONE_RAW
            }
        );
    }
}

#[test]
fn ordered_slots_and_sparse_fallback_match_full_perception_after_gaps_in_all_three_maps() {
    let make = || {
        let config = SimConfig {
            initial_cells: 8,
            max_cells: 32,
            ..SimConfig::default()
        };
        let mut sim = Simulation::from_asm(config, crate::G0_PHOTOTROPH_ASM).unwrap();
        sim.run_ticks(2).unwrap();
        sim.kill_cell(CellId(3), DeathCause::UserCommand).unwrap();
        sim
    };
    for missing in [false, true] {
        let (mut reference, mut fast) = (make(), make());
        reference.capture_plan.instruction_cells.insert(CellId(1));
        for sim in [&mut fast, &mut reference] {
            if missing {
                for id in [CellId(1), CellId(4), CellId(8)] {
                    sim.vm_states.remove(&id);
                    sim.instruction_counts.remove(&id);
                    sim.pending_metabolic.remove(&id);
                }
            }
            // Extra entries sort before, inside and after the live range.
            for id in [CellId(0), CellId(3), CellId(99)] {
                sim.vm_states.insert(id, VmState::new(0));
                sim.instruction_counts.insert(id, u128::MAX);
                sim.pending_metabolic.entry(id).or_default();
            }
        }
        for _ in 0..10 {
            reference.step().unwrap();
            fast.step().unwrap();
            assert_eq!(fast.state_hash(), reference.state_hash());
            assert_eq!(fast.vm_states, reference.vm_states);
            assert_eq!(fast.instruction_counts, reference.instruction_counts);
            assert_eq!(fast.pending_metabolic, reference.pending_metabolic);
            assert_eq!(fast.career_snapshot(), reference.career_snapshot());
            assert_eq!(fast.counters(), reference.counters());
            assert_eq!(fast.audit(), reference.audit());
        }
    }
}

#[test]
fn mutating_population_matches_complete_perception_through_birth_and_reload() {
    let mut cfg = SimConfig {
        initial_cells: 8,
        max_cells: 32,
        initial_spacing: Fx::from_int(6),
        ..SimConfig::default()
    };
    cfg.offspring.mutation_enabled = true;
    cfg.offspring.mutation_rate_ppm = vitagene_evolution::MUTATION_RATE_SCALE;
    let create = || Simulation::from_asm(cfg.clone(), crate::G0_PHOTOTROPH_ASM).unwrap();
    let (mut reference, mut fast, mut parallel) = (create(), create(), create());
    reference.capture_plan.instruction_cells.insert(CellId(1));
    let runtime = ExecutionRuntime::new(4, 2).unwrap();
    parallel.set_execution_runtime(runtime).unwrap();
    for tick in 1..=132 {
        reference.step().unwrap();
        fast.step().unwrap();
        parallel.step().unwrap();
        if matches!(tick, 1 | 2 | 6 | 100 | 103..=106 | 120..=126 | 132) {
            let expected = reference
                .to_snapshot_v2_complete(crate::HOST_WORLD_ID)
                .unwrap();
            for actual in [&fast, &parallel] {
                assert_eq!(reference.state_hash(), actual.state_hash(), "tick={tick}");
                assert_eq!(reference.audit(), actual.audit());
                assert!(actual.audit().balanced);
                assert!(
                    actual
                        .to_snapshot_v2_complete(crate::HOST_WORLD_ID)
                        .unwrap()
                        == expected
                );
            }
            if tick == 105 {
                parallel = Simulation::from_snapshot_v2(&expected).unwrap();
                parallel.set_execution_runtime(runtime).unwrap();
            }
        }
    }
    assert!(fast.counters().births > 0);
    assert!(fast.counters().mutation_events > 0);
}

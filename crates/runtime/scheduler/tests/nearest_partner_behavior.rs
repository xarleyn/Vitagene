//! VIT-148: run the documented GeneVM program against the real scheduler.

use vitagene_core::{CellId, Fx, Vec2};
use vitagene_genome::{ScanChannel, assemble};
use vitagene_scheduler::{MechanicsConfig, Ruleset, SimConfig, Simulation};
use vitagene_world::{Boundary, WorldConfig};

const OBSERVER: CellId = CellId(1);
const REST: &str = "GENE Rest\n    HALT\nEND\n";

fn example() -> &'static str {
    include_str!("../../../../docs/isa-v1.md")
        .split("```asm")
        .filter_map(|block| block.trim_start().split_once("```"))
        .find_map(|(source, _)| source.starts_with("GENE RoamOrFeed").then_some(source))
        .expect("documented RoamOrFeed example")
}

fn pos(x: i32, y: i32) -> Vec2 {
    Vec2::new(Fx::from_int(x), Fx::from_int(y))
}

fn build(mut config: SimConfig, founders: &[(&str, Vec2)]) -> Simulation {
    config.initial_cells = founders.len() as u32;
    // Keep initial overlaps and equal distances intact until the first VM tick.
    config.physics.contact_stiffness = Fx::ZERO;
    config.physics.contact_damping = Fx::ZERO;
    let (genomes, positions): (Vec<_>, Vec<_>) = founders
        .iter()
        .map(|(source, position)| (assemble(source).expect("assembly"), *position))
        .unzip();
    Simulation::new_with_founders_at(config, &genomes, Some(&positions)).expect("test world")
}

fn vm_step(sim: &mut Simulation) {
    let previous = sim.vm_state(OBSERVER).map_or(0, |vm| vm.tick);
    for _ in 0..sim.cadence().base_hz {
        sim.step().unwrap();
        assert!(sim.audit().balanced);
        assert_eq!(sim.counters().vm_faults, 0);
        if sim.vm_state(OBSERVER).is_some_and(|vm| vm.tick > previous) {
            return;
        }
    }
    panic!("expected at least one VM tick per second");
}

#[test]
fn example_roams_without_a_target_and_feeds_only_at_positive_close_range() {
    let actor = (example(), pos(8, 8));
    let mut alone = build(SimConfig::default(), &[actor]);
    let empty = alone.sense_inputs(OBSERVER).unwrap();
    assert_eq!(empty.scan_value(ScanChannel::NearestDist), 0);
    assert_eq!(empty.scan_value(ScanChannel::Neighbors), 0);
    vm_step(&mut alone);
    assert_eq!(alone.vm_state(OBSERVER).unwrap().registers[6], 0);
    assert_eq!(alone.counters().moves, 1);
    assert!(alone.tick_capture().contacts.is_empty());

    let mut overlap = build(SimConfig::default(), &[actor, (REST, actor.1)]);
    let same = overlap.sense_inputs(OBSERVER).unwrap();
    assert_eq!(same.scan_value(ScanChannel::NearestDist), 0);
    assert_eq!(same.scan_value(ScanChannel::NearestDir), 0);
    assert_eq!(same.scan_value(ScanChannel::Neighbors), Fx::ONE.raw());
    vm_step(&mut overlap);
    assert_eq!(overlap.counters().moves, 1);
    assert!(overlap.tick_capture().contacts.is_empty());

    let mut near = build(SimConfig::default(), &[actor, (REST, pos(10, 8))]);
    vm_step(&mut near);
    assert_eq!(
        near.vm_state(OBSERVER).unwrap().registers[6],
        Fx::from_int(2).raw()
    );
    assert_eq!(near.counters().moves, 0);
    let [hit] = near.tick_capture().contacts.as_slice() else {
        panic!("one feeding contact expected");
    };
    assert!(hit.digest && hit.energy_received_raw > 0);
    assert_eq!((hit.source, hit.target), (OBSERVER, CellId(2)));
}

#[test]
fn sensor_uses_world_units_inclusive_radius_and_the_shortest_displacement() {
    let config = SimConfig {
        world: WorldConfig::new(8, 8, Fx::from_int(4)).with_chunk_size(8),
        ..SimConfig::default()
    };
    let actor = (example(), pos(1, 8));
    let radius = config.mechanics.surface_sensor_radius;
    assert_eq!(radius, Fx::from_int(6));
    let edge = actor.1.x.saturating_add(radius);
    let mut at_edge = build(config.clone(), &[actor, (REST, Vec2::new(edge, actor.1.y))]);
    let inputs = at_edge.sense_inputs(OBSERVER).unwrap();
    assert_eq!(inputs.scan_value(ScanChannel::NearestDist), radius.raw());
    assert_eq!(inputs.scan_value(ScanChannel::Neighbors), 0);
    vm_step(&mut at_edge);
    assert_eq!(at_edge.counters().moves, 1);
    assert!(at_edge.tick_capture().contacts.is_empty());
    let outside = Vec2::new(edge.saturating_add(Fx::from_raw(1)), actor.1.y);
    let beyond = build(config.clone(), &[actor, (REST, outside)]);
    assert_eq!(
        beyond
            .sense_inputs(OBSERVER)
            .unwrap()
            .scan_value(ScanChannel::NearestDist),
        0
    );

    let pair = [actor, (REST, pos(31, 8))];
    let wrapped = build(config.clone(), &pair);
    let inputs = wrapped.sense_inputs(OBSERVER).unwrap();
    assert_eq!(
        inputs.scan_value(ScanChannel::NearestDist),
        Fx::from_int(2).raw()
    );
    assert_eq!(inputs.scan_value(ScanChannel::NearestDir), Fx::HALF.raw());
    let walled = build(
        SimConfig {
            world: config.world.with_boundary(Boundary::Walled),
            ..config
        },
        &pair,
    );
    assert_eq!(
        walled
            .sense_inputs(OBSERVER)
            .unwrap()
            .scan_value(ScanChannel::NearestDist),
        0
    );
}

#[test]
fn visible_target_is_not_automatically_a_selector_candidate() {
    let config = SimConfig {
        mechanics: MechanicsConfig {
            partner_search_radius: Fx::ONE,
            ..MechanicsConfig::default()
        },
        ..SimConfig::default()
    };
    let mut sim = build(config, &[(example(), pos(8, 8)), (REST, pos(10, 8))]);
    vm_step(&mut sim);
    assert_eq!(
        sim.vm_state(OBSERVER).unwrap().registers[6],
        Fx::from_int(2).raw()
    );
    assert_eq!(sim.counters().moves, 0);
    assert_eq!(sim.counters().action_rejected, 1);
    assert!(sim.tick_capture().contacts.is_empty());
}

#[test]
fn rank_is_resolved_before_contact_without_retrying_a_nearer_target() {
    for (instruction, distance, expected) in [
        ("PUNCTURE 1", 2, Some(CellId(3))),
        ("DIGEST 1, 1", 3, None),
        ("DIGEST 2, 1", 2, None),
    ] {
        let source = format!("GENE Test\n    {instruction}\nEND\n");
        let mut sim = build(
            SimConfig::default(),
            &[
                (&source, pos(8, 8)),
                (REST, pos(9, 8)),
                (REST, pos(8, 8 + distance)),
            ],
        );
        vm_step(&mut sim);
        assert_eq!(
            sim.tick_capture().contacts.first().map(|hit| hit.target),
            expected
        );
        assert_eq!(
            sim.counters().action_rejected,
            u64::from(expected.is_none())
        );
    }
}

#[test]
fn transfer_rank_counts_existing_bonds_only_and_cannot_use_a_pending_attach() {
    let donor = "GENE Give\n    ATTACH 1\n    TRANSFER 1, 0, 2\nEND\n";
    let peer = "GENE Join\n    ATTACH 1\nEND\n";
    let mut sim = build(
        SimConfig::default(),
        &[(donor, pos(8, 8)), (REST, pos(9, 8)), (peer, pos(10, 8))],
    );
    vm_step(&mut sim);
    assert_eq!(sim.counters().transfers, 0);
    assert!(sim.bonds().has_bond(OBSERVER, CellId(3)));
    let biomass = |sim: &Simulation, id| sim.cells().get(CellId(id)).unwrap().b_raw;
    let before = [biomass(&sim, 2), biomass(&sim, 3)];
    vm_step(&mut sim);
    assert_eq!(sim.counters().transfers, 1);
    assert_eq!(biomass(&sim, 2), before[0]);
    assert_eq!(biomass(&sim, 3), before[1] + Fx::ONE.raw());
}

#[test]
fn bonded_transfer_across_a_corner_preserves_matter_and_charges_once() {
    let donor = "GENE Give\n    ATTACH 0\n    TRANSFER 1, 0, 2\nEND\n";
    let peer = "GENE Join\n    ATTACH 0\nEND\n";
    // Both axes end in partial index buckets. The short diagonal is (1, 1).
    let a = Vec2::new(Fx::HALF, Fx::HALF);
    let b = Vec2::new(Fx::from_ratio(25, 2), Fx::from_ratio(33, 2));
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        for (from, to) in [(a, b), (b, a)] {
            let config = SimConfig {
                world: WorldConfig::new(13, 17, Fx::ONE)
                    .with_chunk_size(8)
                    .with_boundary(boundary),
                ..SimConfig::default()
            };
            let cost = i64::from(config.mechanics.transfer_cost_raw);
            let mut sim = build(config, &[(donor, from), (peer, to)]);
            let bonded = boundary == Boundary::Toroidal;
            vm_step(&mut sim);
            assert_eq!(sim.bonds().has_bond(OBSERVER, CellId(2)), bonded);
            assert!(sim.tick_capture().transfers.is_empty());
            let biomass = |sim: &Simulation, id| sim.cells().get(CellId(id)).unwrap().b_raw;
            let before = [biomass(&sim, 1), biomass(&sim, 2)];
            let matter = sim.audit().matter_total_raw;
            vm_step(&mut sim);
            let moved = if bonded { Fx::ONE.raw() } else { 0 };
            assert_eq!(biomass(&sim, 1), before[0] - moved);
            assert_eq!(biomass(&sim, 2), before[1] + moved);
            assert_eq!(sim.audit().matter_total_raw, matter);
            assert_eq!(sim.counters().transfers, u64::from(bonded));
            assert_eq!(
                sim.counters().transfer_energy_spent_raw,
                cost * i64::from(bonded)
            );
            let transfers = &sim.tick_capture().transfers;
            assert_eq!(transfers.len(), usize::from(bonded));
            if let Some(event) = transfers.first() {
                assert_eq!((event.source, event.target), (OBSERVER, CellId(2)));
                assert!(event.bond_id.is_some());
                assert_eq!(
                    (event.substance, event.amount_raw),
                    (2, u64::try_from(moved).unwrap())
                );
            }
        }
    }
}

#[test]
fn scavenger_collects_only_the_leftovers_of_a_real_kill_and_digests_in_darkness() {
    use vitagene_protocol::sim::FrameCellV1;
    use vitagene_scheduler::{HOST_BRANCH_ID, HOST_WORLD_ID, field_cell_coords};

    // Take one bite, then rupture the same prey. The nearby collector
    // cannot photosynthesize in this world. No organic matter is seeded.
    let attack =
        "GENE Once\n LOAD R1, #1\n DIGEST R0, R1\n PUNCTURE R0\n PUNCTURE R0\n SILENCE Once\nEND\n";
    let skimmer = vitagene_scheduler::host::REFERENCE_GENOMES[22].1;
    let prey = pos(9, 8);
    let collector = CellId(3);
    let mut sim = build(
        SimConfig {
            light_uniform_raw: 0,
            nutrients_uniform_raw: 0,
            ..SimConfig::default()
        },
        &[
            (attack, pos(8, 8)),
            (REST, prey),
            (skimmer, Vec2::new(prey.x + Fx::HALF, prey.y)),
        ],
    );
    let (_, _, site) = field_cell_coords(sim.world(), prey);
    let q = i64::from(Fx::ONE.raw());
    assert_eq!(sim.audit().matter_detritus_pool_raw, 0);
    vm_step(&mut sim);
    assert!(sim.cells().get(CellId(2)).is_none());
    assert_eq!(sim.counters().digests, 1);
    // 8 biomass + 4 membrane, less the 2 + 1 already taken by the attacker.
    assert_eq!(sim.organic_detritus()[site], 9 * q);
    assert_eq!(sim.audit().matter_detritus_pool_raw, 9 * q);
    sim.run_ticks(4).unwrap();
    assert_eq!(sim.organic_detritus()[site], 5 * q);
    let before = sim.cells().get(collector).unwrap();
    assert_eq!(i64::from(before.d_raw), 4 * q);
    let energy = before.energy_raw;
    sim.run_ticks(6).unwrap();
    let after = sim.cells().get(collector).unwrap();
    assert_eq!(i64::from(after.d_raw), 3 * q);
    assert!(after.energy_raw > energy);
    assert_eq!(sim.organic_detritus()[site], 5 * q);
    let frame = sim
        .snapshot_frame(1, HOST_WORLD_ID, HOST_BRANCH_ID, 0)
        .unwrap();
    let flags = frame
        .cells
        .iter()
        .find(|c| c.cell_id == collector.raw())
        .unwrap()
        .visual_flags;
    assert_ne!(flags & FrameCellV1::RECYCLE, 0);
    assert_eq!(
        flags & (FrameCellV1::LIGHT_CAPTURE | FrameCellV1::CONTACT_FEED),
        0
    );
    assert_eq!(sim.external_energy_input_raw(), 0);
    assert!(sim.audit().balanced);
}

#[test]
fn legacy_keeps_nearest_slots_empty_and_rejects_both_contact_intents() {
    let source = "GENE Test\n    SCAN NEAREST_DIST -> R6\n    DIGEST 0, 1\n    PUNCTURE 0\nEND\n";
    let mut sim = build(
        SimConfig {
            ruleset: Ruleset::Legacy,
            ..SimConfig::default()
        },
        &[(source, pos(8, 8)), (REST, pos(8, 10))],
    );
    let inputs = sim.sense_inputs(OBSERVER).unwrap();
    assert_eq!(inputs.scan_value(ScanChannel::Neighbors), Fx::ONE.raw());
    assert_eq!(inputs.scan_value(ScanChannel::NearestDist), 0);
    assert_eq!(inputs.scan_value(ScanChannel::NearestDir), 0);
    vm_step(&mut sim);
    assert_eq!(sim.vm_state(OBSERVER).unwrap().registers[6], 0);
    assert_eq!(sim.counters().unsupported_actions, 2);
    assert!(sim.tick_capture().contacts.is_empty());
}

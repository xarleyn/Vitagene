//! Straits. Check the same geography at every entry point.
use super::*;
use crate::{HOST_WORLD_ID, Ruleset};
use vitagene_protocol::dto::GenomeV1;
use vitagene_protocol::sim_v2::{
    InjectGenomeProposalV1, InterventionKindV1, SelectionOriginV1, SpawnPlacementV1,
};
use vitagene_world::WorldConfig;

const SIDE: u32 = 96;
const WATER: Vec2 = Vec2::from_ints(55, 156);
const ROCK: Vec2 = Vec2::from_ints(58, 156);
const GENE: &str = "GENE East\n LOAD R1, #2\n MOVE R0, R1\nEND\n";
const SCOUT: &str = include_str!("../../../../../assets/genomes/navigation/reef_scout.asm");

fn contact(sim: &Simulation, id: CellId) -> i32 {
    sim.sense_inputs(id).unwrap().received_signals[usize::from(crate::config::IMPACT_RECEPTOR)]
}

#[test]
fn obstacle_contacts_distinguish_pressure_sliding_and_free_crossings() {
    let id = CellId(1);
    let mut cfg = config(Ruleset::EcologyV10);
    cfg.world.boundary = Boundary::Walled;
    let mut walls = Simulation::new_with_founders_at(
        cfg.clone(),
        &[assemble(GENE).unwrap()],
        Some(&[Vec2::from_ints(1, 1)]),
    )
    .unwrap();
    assert_eq!(contact(&walls, id), 0);
    walls.handle_move(id, Fx::HALF.raw(), Fx::ONE_RAW).unwrap();
    assert_eq!(contact(&walls, id), 4 * Fx::ONE_RAW);
    walls
        .handle_move(id, 3 * Fx::ONE_RAW / 4, 2 * Fx::ONE_RAW)
        .unwrap();
    assert_eq!(walls.bodies[0].pos, Vec2::ZERO);
    assert_eq!(contact(&walls, id), 12 * Fx::ONE_RAW);
    assert!(walls.audit().balanced);

    let mut seam = launch(Ruleset::EcologyV10, Vec2::from_ints(1, 1)).unwrap();
    seam.handle_move(id, Fx::HALF.raw(), 2 * Fx::ONE_RAW)
        .unwrap();
    assert_eq!(seam.bodies[0].pos.x, Fx::from_int(767));
    assert_eq!(contact(&seam, id), 0);

    let mut slide = launch(Ruleset::EcologyV10, WATER).unwrap();
    slide
        .handle_move(id, Fx::ONE_RAW / 8, 2 * Fx::ONE_RAW)
        .unwrap();
    assert_eq!(slide.bodies[0].pos.x, WATER.x);
    assert!(slide.bodies[0].pos.y > WATER.y);
    assert_eq!(contact(&slide, id), 16 * Fx::ONE_RAW);
    assert_eq!(slide.counters.moves, 1);
    assert!(slide.counters.move_energy_spent_raw > 0 && slide.audit().balanced);

    let mut old = launch(Ruleset::EcologyV8, WATER).unwrap();
    old.handle_move(id, 0, 2 * Fx::ONE_RAW).unwrap();
    assert_eq!(
        old.counters.move_energy_spent_raw,
        slide.counters.move_energy_spent_raw
    );
    assert_eq!(contact(&old, id), 0);

    let mut denied = launch(Ruleset::EcologyV10, WATER).unwrap();
    denied.handle_move(id, 0, 0).unwrap();
    let cell = denied.cells.get_mut(id).unwrap();
    denied.initial_energy_pool_raw -= i64::from(cell.energy_raw) - 1;
    cell.energy_raw = 1;
    denied.handle_move(id, 0, 2 * Fx::ONE_RAW).unwrap();
    assert_eq!(denied.counters.moves, 0);
    assert_eq!(contact(&denied, id), 0);
    assert!(denied.audit().balanced);

    cfg.transmission.enabled = true;
    cfg.transmission.receive_slot = crate::config::IMPACT_RECEPTOR;
    assert!(cfg.validate().is_err());
}

#[test]
fn a_wall_stops_the_scout_and_a_torus_wraps_it_without_turning() {
    let id = CellId(1);
    for boundary in [Boundary::Walled, Boundary::Toroidal] {
        let mut cfg = config(Ruleset::EcologyV10);
        cfg.world.boundary = boundary;
        let start = Vec2::new(cfg.world.world_width() - Fx::HALF, Fx::from_int(10));
        let mut sim =
            Simulation::new_with_founders_at(cfg, &[assemble(SCOUT).unwrap()], Some(&[start]))
                .unwrap();
        sim.world.flow_mut().data_mut().fill(Vec2::ZERO);
        sim.run_ticks(2).unwrap();
        let walled = boundary.is_walled();
        let expected = if walled { Fx::ONE_RAW } else { 0 };
        assert_eq!(contact(&sim, id), expected);
        assert_eq!(sim.vm_state(id).unwrap().register(2), 0);
        sim.run_ticks(2).unwrap();
        let vm = sim.vm_state(id).unwrap();
        assert_eq!(vm.register(8), expected);
        assert_eq!(vm.register(2), expected / 2);
        let end = if walled {
            sim.world.world_size().x - Fx::ONE
        } else {
            Fx::ONE + Fx::HALF
        };
        assert_eq!(sim.cells.get(id).unwrap().position.x, end);
        assert_eq!(contact(&sim, id), 0);
        assert!(sim.audit().balanced);
    }
}

#[test]
fn passive_reef_pressure_reaches_exactly_one_vm_phase() {
    let id = CellId(1);
    let cfg = config(Ruleset::EcologyV10);
    let probe = assemble("GENE Touch\n RECEIVE 15 -> R8\nEND").unwrap();
    let pos = Vec2::new(Fx::from_raw(56 * Fx::ONE_RAW - 1), WATER.y);
    let mut sim = Simulation::new_with_founders_at(cfg, &[probe], Some(&[pos])).unwrap();
    sim.world.flow_mut().data_mut().fill(Vec2::ZERO);
    sim.cells.get_mut(id).unwrap().velocity = Vec2::from_ints(1, 0);
    sim.step().unwrap();
    assert_eq!(sim.bodies[0].pos, pos);
    assert_eq!(sim.bodies[0].vel.x, Fx::ZERO);
    assert_eq!(contact(&sim, id), 16 * Fx::ONE_RAW);
    sim.step().unwrap();
    assert_eq!(sim.vm_state(id).unwrap().register(8), 16 * Fx::ONE_RAW);
    assert_eq!(contact(&sim, id), 0);
    sim.run_ticks(2).unwrap();
    assert_eq!(sim.vm_state(id).unwrap().register(8), 0);
    assert!(sim.audit().balanced);
}

#[test]
fn reef_scout_turns_only_after_contact_and_restores_between_strokes() {
    use vitagene_protocol::snapshot_v2::SchedulerStateV2;
    let mut cfg = config(Ruleset::EcologyV10);
    cfg.initial_cells = 2;
    let id = CellId(1);
    let start = Vec2::new(WATER.x + Fx::HALF, WATER.y);
    let positions = [start, Vec2::from_ints(30, 30)];
    let make = |src: &str| {
        Simulation::new_with_founders_at(cfg.clone(), &[assemble(src).unwrap()], Some(&positions))
            .unwrap()
    };
    let mut sim = make(SCOUT);
    let mut blind = make(&SCOUT.replace("RECEIVE 15", "RECEIVE 14"));
    sim.run_ticks(2).unwrap();
    blind.run_ticks(2).unwrap();
    assert_eq!(contact(&sim, id), 16 * Fx::ONE_RAW);
    assert_eq!(contact(&sim, CellId(2)), 0);
    assert_eq!(sim.vm_state(id).unwrap().register(8), 0);
    let before = sim.state_hash();
    let root = sim.state_root_v2(HOST_WORLD_ID).unwrap().root();
    let mut snap = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let bytes = snap.scheduler.encode_payload().unwrap();
    snap.scheduler = SchedulerStateV2::decode_payload(&bytes).unwrap();
    assert_eq!(snap.scheduler.encode_payload().unwrap(), bytes);
    let mut parallel = Simulation::from_snapshot_v2(&snap).unwrap();
    assert_eq!(parallel.state_hash(), before);
    assert_eq!(parallel.state_root_v2(HOST_WORLD_ID).unwrap().root(), root);
    parallel
        .set_execution_runtime(ExecutionRuntime::new(2, 1).unwrap())
        .unwrap();
    let mut traced = Simulation::from_snapshot_v2(&snap).unwrap();
    traced.set_capture_plan(TickCapturePlan {
        instruction_cells: [id].into_iter().collect(),
    });
    let x = sim.cells.get(id).unwrap().position.x;
    for _ in 0..2 {
        for world in [&mut sim, &mut parallel, &mut traced, &mut blind] {
            world.step().unwrap();
            assert!(world.audit().balanced);
        }
        assert_eq!(sim.state_hash(), parallel.state_hash());
        assert_eq!(sim.state_hash(), traced.state_hash());
    }
    assert_eq!(sim.vm_state(id).unwrap().register(8), 16 * Fx::ONE_RAW);
    assert_eq!(sim.vm_state(id).unwrap().register(2), Fx::HALF.raw());
    assert!(sim.cells.get(id).unwrap().position.x < x - Fx::HALF);
    assert!(blind.cells.get(id).unwrap().position.x > x - Fx::HALF);
    assert_eq!(contact(&sim, id), 0);
    assert_eq!(contact(&blind, id), 16 * Fx::ONE_RAW);

    // A changed contact alone must affect both hashes.
    let mut cleared = Simulation::from_snapshot_v2(&snap).unwrap();
    cleared.obstructions.clear();
    assert_ne!(cleared.state_hash(), before);
    assert_ne!(cleared.state_root_v2(HOST_WORLD_ID).unwrap().root(), root);
    let first = snap.scheduler.obstructions[0];
    snap.scheduler.obstructions.push(first);
    assert!(snap.scheduler.encode_payload().is_err());
    assert!(Simulation::from_snapshot_v2(&snap).is_err());
    snap.scheduler.obstructions.pop();
    for (owner, mask) in [(1, 0), (1, 1), (99, 16)] {
        let entry = &mut snap.scheduler.obstructions[0];
        entry.cell_id = owner;
        entry.mask = mask;
        assert!(Simulation::from_snapshot_v2(&snap).is_err());
    }
    let mark = bytes.windows(4).position(|w| w == b"BUM1").unwrap();
    for count in [0u32, u32::MAX] {
        let mut bad = bytes.clone();
        bad[mark + 4..mark + 8].copy_from_slice(&count.to_le_bytes());
        assert!(SchedulerStateV2::decode_payload(&bad).is_err());
    }
    assert!(SchedulerStateV2::decode_payload(&bytes[..mark + 16]).is_err());
}

fn config(rules: Ruleset) -> SimConfig {
    let mut cfg = SimConfig {
        initial_cells: 1,
        world: WorldConfig::new(SIDE, SIDE, Fx::from_int(8)).with_chunk_size(16),
        ..SimConfig::default()
    };
    cfg.world.boundary = Boundary::Toroidal;
    cfg.set_ruleset_profile(rules);
    cfg
}
fn launch(rules: Ruleset, pos: Vec2) -> Result<Simulation, SimError> {
    Simulation::new_with_founders_at(config(rules), &[assemble(GENE).unwrap()], Some(&[pos]))
}

#[test]
fn explicit_founders_external_injections_and_checkpoints_respect_reefs() {
    assert!(launch(Ruleset::EcologyV8, ROCK).is_err());
    let mut sim = launch(Ruleset::EcologyV8, WATER).unwrap();
    let before = sim.state_hash();
    let genome = sim.cells().iter().next().unwrap().genome;
    assert!(sim.is_reef(ROCK));
    assert!(!sim.is_reef(WATER));
    assert!(sim.spawn_cell_at(genome, ROCK).is_err());
    let inject = InterventionKindV1::InjectGenome(InjectGenomeProposalV1 {
        genome: GenomeV1::new(
            u32::from(vitagene_genome::ISA_VERSION),
            assemble(GENE).unwrap().encode().unwrap(),
        ),
        placement: SpawnPlacementV1 {
            x_q16_16: ROCK.x.raw() + sim.world.world_size().x.raw(),
            y_q16_16: ROCK.y.raw(),
            orientation_q16_16: 0,
        },
        initial_matter_raw: 4096,
        initial_energy_raw: 65536,
        selection_origin: SelectionOriginV1::UserDirected,
    });
    let err = sim.apply_intervention(&inject).unwrap_err();
    assert!(matches!(
        err,
        crate::intervention::InterventionError::ValueOutOfRange("inject.placement.reef")
    ));
    assert_eq!(before, sim.state_hash());
    let mut snap = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    snap.cells.cells[0].position_x_raw = ROCK.x.raw();
    let err = Simulation::from_snapshot_v2(&snap).err().unwrap();
    assert!(err.to_string().contains("reef"), "{err}");
    assert!(!launch(Ruleset::EcologyV6, ROCK).unwrap().is_reef(ROCK));
}

#[test]
fn a_blocked_stroke_is_paid_and_preserves_the_spatial_index() {
    let mut sim = launch(Ruleset::EcologyV8, WATER).unwrap();
    let mut other = launch(Ruleset::EcologyV6, WATER).unwrap();
    for world in [&mut sim, &mut other] {
        world
            .handle_move(CellId(1), 0, Fx::from_int(2).raw())
            .unwrap();
        assert_eq!(world.counters().moves, 1);
        assert!(world.counters().move_energy_spent_raw > 0);
        let pos = world.cells().get(CellId(1)).unwrap().position;
        assert_eq!(world.bodies[0].pos, pos);
        assert!(
            world
                .world
                .any_cell_within_radius(pos, Fx::ONE, None, |id, _| id == CellId(1))
        );
        assert!(world.audit().balanced);
    }
    assert_eq!(
        sim.counters().move_energy_spent_raw,
        other.counters().move_energy_spent_raw
    );
    assert_eq!(sim.bodies[0].pos, WATER);
    assert_eq!(other.bodies[0].pos, Vec2::from_ints(57, 156));
}

#[test]
fn a_reef_rejects_the_first_division_site_but_leaves_the_other_angles_open() {
    let sim = launch(Ruleset::EcologyV8, WATER).unwrap();
    let bodies = &sim.bodies;
    let index = BodyIndex::build(bodies);
    let search = DivisionSearch {
        parent_id: CellId(1),
        parent_radius_after: Fx::ONE,
        daughter_radius: Fx::ONE,
        preferred_direction: Some(0),
        check_parent_clearance: true,
    };
    let plan = |reefs| {
        plan_division_spawn_indexed(
            &sim.world,
            bodies,
            &index,
            search,
            &sim.config().morphogenesis_config(),
            Fx::ONE,
            PlacementLimits { gap: None, reefs },
        )
        .unwrap()
    };
    let DivisionPlacement::Ready {
        position,
        direction_index,
    } = plan(false)
    else {
        panic!("no control site")
    };
    assert_eq!(direction_index, 0);
    assert!(sim.is_reef(position));
    let DivisionPlacement::Ready {
        position,
        direction_index,
    } = plan(true)
    else {
        panic!("no water site")
    };
    assert_ne!(direction_index, 0);
    assert!(!sim.is_reef(position));
}

#[test]
fn travel_cannot_tunnel_and_can_slide_or_cross_the_world_seam() {
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        let mut cfg = config(Ruleset::EcologyV8).world;
        cfg.boundary = boundary;
        let world = World::new(cfg).unwrap();
        assert!(!clear(&world, WATER, Vec2::from_ints(220, 0)));
        assert_eq!(travel(&world, WATER, Vec2::from_ints(220, 0)), WATER);
        assert_eq!(
            travel(&world, WATER, Vec2::from_ints(2, 1)),
            Vec2::from_ints(55, 157)
        );
        assert_eq!(
            travel(&world, Vec2::from_ints(1, 1), Vec2::from_ints(-2, 0)),
            Vec2::from_ints(
                if boundary == Boundary::Toroidal {
                    767
                } else {
                    0
                },
                1
            )
        );
        // At the SW corner of a single reef site both diagonally
        // opposite centers are water, but an incident site is a rock.
        let mut checked = false;
        for y in 1..SIDE {
            for x in 1..SIDE {
                if straits_reef(SIDE, SIDE, x, y)
                    && !straits_reef(SIDE, SIDE, x - 1, y)
                    && !straits_reef(SIDE, SIDE, x, y - 1)
                {
                    let p = Vec2::from_ints(x as i32 * 8 - 4, y as i32 * 8 + 4);
                    assert!(!clear(&world, p, Vec2::from_ints(8, -8)));
                    checked = true;
                }
            }
        }
        assert!(checked);
    }
}

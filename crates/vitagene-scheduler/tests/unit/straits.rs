//! Ruleset 8. Check the same geography at every entry point.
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

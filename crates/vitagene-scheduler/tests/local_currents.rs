//! ADR-0043. Motion through the scheduler's normal flow-relative physics.

use vitagene_core::{CellId, Fx, Vec2};
use vitagene_genome::assemble;
use vitagene_scheduler::{
    HOST_WORLD_ID, Ruleset, SimConfig, Simulation, straits_current_at, straits_reef,
};
use vitagene_world::WorldConfig;

const Q: i32 = Fx::ONE_RAW;
const OPEN: u32 = 24;
const CELL: i32 = 8;
const IDLE: &str = "GENE Idle WHEN ENERGY < 1\n    HALT\nEND\n";
const EAST: &str = "GENE East\n    LOAD R1, 0.125\n    MOVE R0, R1\nEND\n";

fn config(rules: Ruleset, side: u32) -> SimConfig {
    let mut cfg = SimConfig {
        seed: 0,
        initial_cells: 1,
        world: WorldConfig::new(side, side, Fx::from_int(CELL)).with_chunk_size(8),
        ..SimConfig::default()
    };
    cfg.set_ruleset_profile(rules);
    cfg
}

fn launch(cfg: SimConfig, source: &str, position: Vec2) -> Simulation {
    Simulation::new_with_founders_at(cfg, &[assemble(source).unwrap()], Some(&[position])).unwrap()
}

#[test]
fn field_is_periodic_balanced_and_bounded_on_rectangular_open_water() {
    for (width, height) in [(1, 1), (2, 3), (17, 26), (31, 127)] {
        for seed in [0, 43, u64::MAX] {
            for tick in [0, 29, 30, 1199, 2_370] {
                let mut sum = (0_i64, 0_i64);
                for y in 0..height {
                    for x in 0..width {
                        let at = |t| straits_current_at(seed, t, width, height, x, y);
                        let v = at(tick);
                        let opposite = at(tick + 1_200);
                        assert_eq!(v, at(tick + 2_400));
                        assert_eq!(v.saturating_add(opposite), Vec2::ZERO);
                        assert!(v.x.raw().abs() <= 4 * Q && v.y.raw().abs() <= 4 * Q);
                        sum.0 += i64::from(v.x.raw());
                        sum.1 += i64::from(v.y.raw());
                    }
                }
                assert_eq!(sum, (0, 0));
            }
        }
    }
    let at = |x, y| straits_current_at(0, 0, OPEN, OPEN, x, y);
    assert_eq!(at(6, 12), Vec2::from_ints(4, 0));
    assert_eq!(at(6, 0), Vec2::from_ints(-4, 0));
    assert_eq!(at(0, 6), Vec2::from_ints(0, -4));
    assert_eq!(at(12, 6), Vec2::from_ints(0, 4));
    assert_ne!(at(6, 12), straits_current_at(43, 0, OPEN, OPEN, 6, 12));
    assert_eq!(straits_current_at(0, 0, 0, 0, 0, 0), Vec2::ZERO);
    assert_eq!(straits_current_at(0, 0, OPEN, OPEN, OPEN, 0), Vec2::ZERO);
    let last = u64::MAX;
    assert_eq!(
        straits_current_at(last, last, OPEN, OPEN, 0, 0),
        straits_current_at(last, last % 2_400, OPEN, OPEN, 0, 0)
    );
}

#[test]
fn legacy_profiles_keep_still_water_and_straits_require_no_bulk_advection() {
    for profile in [
        Ruleset::Legacy,
        Ruleset::Ecology,
        Ruleset::EcologyV3,
        Ruleset::EcologyV4,
        Ruleset::EcologyV5,
        Ruleset::EcologyV6,
    ] {
        let pos = Vec2::from_ints(52, 100);
        let mut sim = launch(config(profile, OPEN), IDLE, pos);
        for _ in 0..2 {
            assert!(sim.world().flow().data().iter().all(|v| *v == Vec2::ZERO));
            sim.run_ticks(30).unwrap();
        }
        assert_eq!(sim.cells().get(CellId(1)).unwrap().position, pos);
    }
    let mut cfg = config(Ruleset::EcologyV8, OPEN);
    cfg.chemistry = cfg.chemistry.with_advection_strength(Fx::from_raw(1));
    assert!(cfg.validate().is_err());
}

#[test]
fn opposing_currents_change_travel_without_changing_the_price_of_move() {
    let east = Vec2::from_ints(52, 100);
    let west = Vec2::from_ints(52, 4);
    let travel = |rules, source: &str, start| {
        let mut sim = launch(config(rules, OPEN), source, start);
        assert_eq!(sim.config().chemistry.advection_strength, Fx::ZERO);
        let initial = sim.gas_inventory().unwrap().closed_sums();
        sim.run_ticks(60).unwrap();
        let cell = sim.cells().get(CellId(1)).unwrap();
        let delta = sim.world().min_image_delta(start, cell.position);
        let c = sim.counters();
        assert!(sim.audit().balanced);
        assert_eq!(sim.gas_inventory().unwrap().closed_sums(), initial);
        println!(
            "{rules:?} y={} moves={} dx_raw={} dy_raw={} move_energy_raw={} energy_left_raw={}",
            start.y.raw() / Q,
            c.moves,
            delta.x.raw(),
            delta.y.raw(),
            c.move_energy_spent_raw,
            cell.energy_raw
        );
        (
            delta.x.raw(),
            (c.moves, c.move_energy_spent_raw, cell.energy_raw),
        )
    };
    let (still, _) = travel(Ruleset::EcologyV6, IDLE, east);
    let (drift, cost) = travel(Ruleset::EcologyV8, IDLE, east);
    let (back, other_cost) = travel(Ruleset::EcologyV8, IDLE, west);
    assert_eq!(still, 0);
    assert_eq!((drift, back), (146_798, -146_794));
    assert_eq!(cost, other_cost);
    assert_eq!((cost.0, cost.1), (0, 0));
    let (plain, paid) = travel(Ruleset::EcologyV6, EAST, east);
    let (with, a) = travel(Ruleset::EcologyV8, EAST, east);
    let (against, b) = travel(Ruleset::EcologyV8, EAST, west);
    assert_eq!(a, b);
    assert_eq!(paid, a);
    assert_eq!(paid.0, 30);
    assert_eq!(paid.1, 2_880);
    assert_eq!(plain, 30 * Q / 8);
    assert_eq!((against, with), (98_971, 392_531));
}

#[test]
fn current_wraps_a_passive_cell_and_its_spatial_index_across_the_torus() {
    let edge = OPEN as i32 * CELL * Q;
    let pos = Vec2::new(Fx::from_raw(edge - Q / 4), Fx::from_int(100));
    let mut sim = launch(config(Ruleset::EcologyV8, OPEN), IDLE, pos);
    let wrapped = Vec2::new(Fx::from_raw(-Q / 4), pos.y);
    assert_eq!(
        sim.world().sample_flow(pos),
        sim.world().sample_flow(wrapped)
    );
    sim.run_ticks(30).unwrap();
    let end = sim.cells().get(CellId(1)).unwrap().position;
    assert!((0..Q).contains(&end.x.raw()));
    assert_eq!(sim.world().cell_position(CellId(1)), Some(end));
    assert!(sim.world().min_image_delta(pos, end).x.raw() > Q / 4);
    assert!(sim.audit().balanced);
}

#[test]
fn passive_drift_stops_at_a_reef_and_can_slide_along_its_edge() {
    // At seed zero, row 24 has the strongest eastbound current on this map.
    let row = 24;
    let reef = (1..96).find(|&x| straits_reef(96, 96, x, row)).unwrap();
    let boundary = reef as i32 * CELL * Q;
    let pos = Vec2::new(
        Fx::from_raw(boundary - Q / 8),
        Fx::from_int(row as i32 * CELL + CELL / 2),
    );
    let mut sim = launch(config(Ruleset::EcologyV8, 96), IDLE, pos);
    assert!(sim.world().sample_flow(pos).x > Fx::ONE);
    assert!(sim.is_reef(Vec2::new(Fx::from_raw(boundary), pos.y)));
    let mut advancing = false;
    let mut blocked = None;
    for _ in 0..60 {
        sim.step().unwrap();
        let body = sim.cells().get(CellId(1)).unwrap();
        assert!(body.position.x.raw() < boundary);
        assert!(!sim.is_reef(body.position));
        assert_eq!(sim.world().cell_position(body.id), Some(body.position));
        if body.velocity.x > Fx::ZERO {
            advancing = true;
        } else if advancing && body.velocity.x == Fx::ZERO {
            blocked.get_or_insert((sim.tick().get(), body.position.y));
        }
    }
    let (tick, y) = blocked.expect("normal velocity should vanish at the first contact");
    let end = sim.cells().get(CellId(1)).unwrap().position;
    assert_ne!(end.y, y);
    assert_eq!(sim.counters().moves, 0);
    assert!(sim.audit().balanced);
    println!(
        "reef=({reef},{row}) contact={tick} x_gap_raw={} slide_raw={}",
        boundary - end.x.raw(),
        end.y.raw() - y.raw()
    );
}

#[test]
fn grid_and_ui_agree_at_every_site_including_reefs() {
    let mut cfg = config(Ruleset::EcologyV8, 96);
    cfg.seed = 43;
    cfg.initial_cells = 0;
    let mut sim = Simulation::from_asm(cfg, IDLE).unwrap();
    for tick in [0, 29, 30] {
        sim.run_ticks(tick - sim.tick().get()).unwrap();
        let mut rocks = 0;
        let mut directions = [false; 4];
        for y in 0..96 {
            for x in 0..96 {
                let field = sim.world();
                let ui = straits_current_at(43, tick, 96, 96, x, y);
                assert_eq!(ui, field.get_flow(x, y));
                assert_eq!(ui, field.sample_flow(field.cell_center(x, y).unwrap()));
                if straits_reef(96, 96, x, y) {
                    assert_eq!(ui, Vec2::ZERO);
                    rocks += 1;
                } else {
                    directions[2 * usize::from(ui.x > Fx::ZERO) + usize::from(ui.y > Fx::ZERO)] =
                        true;
                }
            }
        }
        assert!(rocks > 0 && directions.iter().all(|d| *d));
    }
}

#[test]
fn non_square_maps_sample_the_same_grid_at_different_spacings() {
    let (width, height) = (37, 65);
    for cell_size in [Fx::ONE, Fx::from_ratio(7, 2), Fx::from_int(16)] {
        let mut cfg = config(Ruleset::EcologyV8, OPEN);
        cfg.world = WorldConfig::new(width, height, cell_size).with_chunk_size(8);
        cfg.initial_cells = 0;
        cfg.seed = 33;
        let mut sim = Simulation::from_asm(cfg, IDLE).unwrap();
        sim.run_ticks(31).unwrap();
        for y in 0..height {
            for x in 0..width {
                let center = sim.world().cell_center(x, y).unwrap();
                assert_eq!(
                    sim.world().sample_flow(center),
                    straits_current_at(33, 31, width, height, x, y)
                );
            }
        }
    }
}

#[test]
fn checkpoint_preserves_current_phase_and_residual_velocity_across_a_full_cycle() {
    let mut cfg = config(Ruleset::EcologyV8, OPEN);
    cfg.cell.initial_energy_raw = cfg.metabolism.max_energy_raw as i32;
    let pos = Vec2::from_ints(52, 100);
    let mut sim = launch(cfg, IDLE, pos);
    let original = sim.world().flow().data().to_vec();
    let gases = sim.gas_inventory().unwrap().closed_sums();
    sim.run_ticks(29).unwrap();
    let mut snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    restored.set_workers(2).unwrap();
    assert_eq!(restored.state_hash(), sim.state_hash());
    snapshot.fields.flow[0].x_raw += 1;
    assert!(Simulation::from_snapshot_v2(&snapshot).is_err());
    for tick in 30..=2_400 {
        sim.step().unwrap();
        restored.step().unwrap();
        let v = sim.cells().get(CellId(1)).unwrap().velocity;
        let limit = i64::from(sim.config().physics.max_speed.raw());
        assert!(i64::from(v.x.raw()).pow(2) + i64::from(v.y.raw()).pow(2) <= limit.pow(2));
        if tick % 30 == 0 {
            assert_eq!(sim.state_hash(), restored.state_hash());
            assert!(sim.audit().balanced);
            assert_eq!(sim.gas_inventory().unwrap().closed_sums(), gases);
            if tick == 30 {
                assert_ne!(sim.world().flow().data(), original);
            }
        }
    }
    assert_eq!(sim.world().flow().data(), original);
    assert_eq!(sim.counters().moves, 0);
}

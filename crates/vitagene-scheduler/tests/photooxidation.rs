//! ADR-0037. Environmental X oxidation with no cellular source or sink.
use vitagene_cell::units::{POTENTIAL_D_U_PER_Q, POTENTIAL_X_U_PER_Q, Q_RAW, U_RAW};
use vitagene_core::Fx;
use vitagene_metabolism::REACTION_DECOMPOSITION;
use vitagene_scheduler::{
    GAS_TILE_SIZE, GasFailure, GasMonitor, HOST_WORLD_ID, LightCycle, REACTION_PHOTOOXIDATION,
    Ruleset, SimConfig, Simulation,
};
use vitagene_world::{FieldChannel as Field, WorldConfig};

const Q: i32 = Fx::ONE_RAW;
const SIDE: u32 = 8;
const SITES: i64 = (SIDE * SIDE) as i64;
const ENV: u64 = 3;
const HALT: &str = "GENE Idle\n    HALT\nEND\n";

fn config() -> SimConfig {
    let mut cfg = SimConfig {
        world: WorldConfig::new(SIDE, SIDE, Fx::ONE).with_chunk_size(4),
        initial_cells: 0,
        toxins_uniform_raw: Q,
        light_uniform_raw: Q,
        nutrients_uniform_raw: 0,
        ..SimConfig::default()
    };
    cfg.set_ruleset_profile(Ruleset::EcologyV5);
    cfg.abiotic.oxygen_uniform_raw = Q;
    cfg.abiotic.carbon_dioxide_uniform_raw = 0;
    cfg.abiotic.decomposition_rate_q16 = Fx::ZERO;
    cfg
}

fn gradient() -> SimConfig {
    let mut cfg = config();
    cfg.world = WorldConfig::new(2 * GAS_TILE_SIZE, GAS_TILE_SIZE, Fx::ONE).with_chunk_size(4);
    // At full light 1q X requests 32 raw units. Fade to zero at the tile edge.
    cfg.light_gradient_raw_per_cell = -Q / GAS_TILE_SIZE as i32;
    cfg
}

#[test]
fn gradient_oxidizes_only_the_lit_tile_and_reports_the_actual_sites() {
    let mut cfg = gradient();
    // Keep the entire second tile dark, including its toroidal boundary.
    cfg.chemistry = cfg.chemistry.with_diffusion_rate(Field::Light, Fx::ZERO);
    let mut sim = Simulation::from_asm(cfg, HALT).unwrap();
    let closed = sim.gas_inventory().unwrap().closed_sums();
    let mut monitor = GasMonitor::new(&sim).unwrap();
    for _ in 0..ENV {
        sim.step().unwrap();
        monitor.observe(&sim);
    }

    let mut oxidized = 0;
    for y in 0..GAS_TILE_SIZE {
        for x in 0..2 * GAS_TILE_SIZE {
            let dose = (32 * GAS_TILE_SIZE.saturating_sub(x) / GAS_TILE_SIZE) as i32;
            oxidized += i64::from(dose);
            for (field, expected) in [
                (Field::Toxins, Q - dose),
                (Field::Oxygen, Q - dose),
                (Field::Nutrients, dose),
                (Field::CarbonDioxide, dose),
            ] {
                assert_eq!(
                    sim.world().get_field(field, x, y).raw(),
                    expected,
                    "{field:?} at {x},{y}"
                );
            }
        }
    }
    let flows = &sim.gas_activity().flows;
    assert_eq!(flows.len(), (GAS_TILE_SIZE * GAS_TILE_SIZE) as usize);
    assert!(flows.iter().all(|f| f.x < GAS_TILE_SIZE
        && f.y < GAS_TILE_SIZE
        && f.reaction_id == REACTION_PHOTOOXIDATION
        && f.failure.is_none()));
    let report = monitor.report(&sim);
    let lit = report.region(GAS_TILE_SIZE - 1, 0).unwrap();
    let dark = report.region(GAS_TILE_SIZE, 0).unwrap();
    assert_eq!(lit.photooxidized_raw, oxidized);
    assert_eq!(lit.returned_nutrients_raw, oxidized);
    assert_eq!(dark.photooxidized_raw, 0);
    assert_eq!(dark.consumed_raw, 0);
    assert_eq!(dark.last_failure, None);
    assert_eq!(report.total.photooxidized_raw, oxidized);
    assert_eq!(sim.gas_inventory().unwrap().closed_sums(), closed);
    assert!(sim.audit().balanced);
}

#[test]
fn light_diffusing_over_the_seam_is_available_in_the_same_environment_step() {
    let mut sim = Simulation::from_asm(gradient(), HALT).unwrap();
    let edge = 2 * GAS_TILE_SIZE - 1;
    assert_eq!(sim.world().get_field(Field::Light, edge, 0), Fx::ZERO);
    sim.run_ticks(ENV).unwrap();
    // Light spreads one column into the dark tile from either side. The
    // amount is below the first full raw dose, so the positive minimum applies.
    for x in [GAS_TILE_SIZE, edge] {
        assert!(sim.world().get_field(Field::Light, x, 0) > Fx::ZERO);
        assert_eq!(sim.world().get_field(Field::Toxins, x, 0).raw(), Q - 1);
    }
    assert_eq!(sim.world().get_field(Field::Toxins, edge - 1, 0).raw(), Q);
    assert!(sim.audit().balanced);
}

#[test]
fn detritus_gets_first_claim_on_the_last_local_oxygen() {
    // One quantum of detritus at rate 7/65536 requests exactly 7 raw units.
    // X requests 32. Test shortage, exact exhaustion and a partial remainder.
    for (oxygen, decomposed, oxidized) in [(5, 5, 0), (7, 7, 0), (10, 7, 3)] {
        let mut cfg = config();
        cfg.initial_detritus_raw_per_cell = Q_RAW;
        cfg.abiotic.decomposition_rate_q16 = Fx::from_raw(7);
        cfg.abiotic.oxygen_uniform_raw = oxygen;
        let mut sim = Simulation::from_asm(cfg, HALT).unwrap();
        let closed = sim.gas_inventory().unwrap().closed_sums();
        let mut monitor = GasMonitor::new(&sim).unwrap();
        for _ in 0..ENV {
            sim.step().unwrap();
            monitor.observe(&sim);
        }
        let failure = (oxidized == 0).then_some(GasFailure::Oxygen);
        let flows = &sim.gas_activity().flows;
        assert_eq!(flows.len(), (2 * SITES) as usize);
        for (reaction, amount, reason) in [
            (REACTION_DECOMPOSITION, decomposed, None),
            (REACTION_PHOTOOXIDATION, oxidized, failure),
        ] {
            let matching = flows.iter().filter(|f| {
                f.reaction_id == reaction
                    && f.amount_raw == amount
                    && f.failure == reason
                    && f.cell_id.is_none()
            });
            assert_eq!(matching.count(), SITES as usize);
        }
        let report = monitor.report(&sim);
        assert_eq!(report.total.oxygen_raw, 0);
        assert_eq!(report.total.carbon_dioxide_raw, SITES * i64::from(oxygen));
        assert_eq!(
            report.total.returned_nutrients_raw,
            SITES * i64::from(oxygen)
        );
        assert_eq!(report.total.detritus_raw, SITES * (Q_RAW - decomposed));
        assert_eq!(report.total.toxins_raw, SITES * (Q_RAW - oxidized));
        assert_eq!(report.total.photooxidized_raw, SITES * oxidized);
        assert_eq!(report.total.last_failure, failure);
        assert_eq!(
            sim.counters().decomposition_processed_raw,
            SITES * decomposed
        );
        let audit = sim.audit();
        let heat = SITES * (decomposed * POTENTIAL_D_U_PER_Q + oxidized * POTENTIAL_X_U_PER_Q);
        assert_eq!(audit.heat_raw, heat * U_RAW / Q_RAW);
        assert!(audit.balanced);
        assert_eq!(sim.gas_inventory().unwrap().closed_sums(), closed);
    }
}

#[test]
fn oxidation_is_local_limited_and_accounted_as_heat() {
    // light, X, O2, free N and CO2 room, expected converted raw amount, failure
    for (light, x, oxygen, n_room, c_room, expected, failure) in [
        (Q, Q, Q, Q, Q, 32, None),
        (Q / 2, Q, Q, Q, Q, 16, None),
        (0, Q, Q, Q, Q, 0, None),
        (Q, 0, Q, Q, Q, 0, None),
        (Q, 1, Q, Q, Q, 1, None),
        (Q, Q, 5, Q, Q, 5, None),
        (Q, Q, Q, 7, Q, 7, None),
        (Q, Q, Q, Q, 3, 3, None),
        (Q, Q, 0, Q, Q, 0, Some(GasFailure::Oxygen)),
        (Q, Q, Q, Q, 0, 0, Some(GasFailure::GasCapacity)),
        (Q, Q, Q, 0, Q, 0, Some(GasFailure::Reaction)),
    ] {
        let mut cfg = config();
        cfg.light_uniform_raw = light;
        cfg.toxins_uniform_raw = x;
        cfg.abiotic.oxygen_uniform_raw = oxygen;
        cfg.nutrients_uniform_raw = i32::MAX - n_room;
        cfg.abiotic.carbon_dioxide_uniform_raw = i32::MAX - c_room;
        let mut sim = Simulation::from_asm(cfg, HALT).unwrap();
        let before = sim.gas_inventory().unwrap();
        let mut monitor = GasMonitor::new(&sim).unwrap();
        for _ in 0..ENV {
            sim.step().unwrap();
            monitor.observe(&sim);
        }
        let after = sim.gas_inventory().unwrap();
        let amount = SITES * i64::from(expected);
        assert_eq!(before.closed_sums(), after.closed_sums());
        assert_eq!(before.oxygen_raw - after.oxygen_raw, amount);
        assert_eq!(after.nutrients_raw - before.nutrients_raw, amount);
        assert_eq!(
            sim.world().get_field(Field::Toxins, 0, 0).raw(),
            x - expected
        );
        let audit = sim.audit();
        assert!(audit.balanced);
        assert_eq!(audit.heat_raw, amount * 32 * 256 / i64::from(Q));
        assert_eq!(audit.matter_decay_sink_raw, 0);
        assert_eq!(audit.external_energy_input_raw, 0);
        assert_eq!(sim.counters().decomposition_processed_raw, 0);
        let report = monitor.report(&sim);
        assert_eq!(report.total.last_failure, failure);
        assert_eq!(report.total.returned_nutrients_raw, amount);
        assert_eq!(report.total.consumed_raw, amount);
        assert_eq!(report.total.detoxified_raw, 0);
        assert_eq!(report.total.photooxidized_raw, amount);
        assert_eq!(report.region(0, 0).unwrap().photooxidized_raw, amount);
        assert_eq!(report.total.oxygen_inflow_raw, 0);
        assert_eq!(report.total.carbon_dioxide_inflow_raw, 0);
        assert!(
            sim.gas_activity()
                .flows
                .iter()
                .all(|flow| flow.cell_id.is_none()
                    && flow.reaction_id == REACTION_PHOTOOXIDATION
                    && flow.amount_raw == i64::from(expected)
                    && flow.failure == failure)
        );
    }
}

#[test]
fn dusk_stops_oxidation_and_snapshot_resumes_at_dawn() {
    let mut cfg = config();
    cfg.light_cycle = Some(LightCycle {
        period_ticks: 12,
        on_ticks: 6,
        on_level_raw: Q,
        off_level_raw: 0,
    });
    let mut sim = Simulation::from_asm(cfg.clone(), HALT).unwrap();
    cfg.set_ruleset_profile(Ruleset::EcologyV4);
    let mut legacy = Simulation::from_asm(cfg, HALT).unwrap();
    sim.run_ticks(ENV).unwrap();
    let dusk = sim.world().field_total_raw(Field::Toxins);
    assert_eq!(dusk, SITES * i64::from(Q - 32));
    sim.run_ticks(2 * ENV).unwrap();
    assert_eq!(sim.world().field_total_raw(Field::Toxins), dusk);
    let mut snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    assert_eq!(snapshot.world_config.ruleset_version, 5);
    let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    snapshot.world_config.gas_cycle = None;
    assert!(snapshot.world_config.encode_payload().is_err());
    assert!(Simulation::from_snapshot_v2(&snapshot).is_err());
    for _ in 0..ENV {
        sim.step().unwrap();
        restored.step().unwrap();
        assert_eq!(sim.state_hash(), restored.state_hash());
        assert_eq!(sim.gas_activity(), restored.gas_activity());
    }
    assert_eq!(
        sim.world().field_total_raw(Field::Toxins),
        dusk - SITES * 31
    );
    legacy.run_ticks(4 * ENV).unwrap();
    assert_eq!(
        legacy.world().field_total_raw(Field::Toxins),
        SITES * i64::from(Q)
    );
    assert_ne!(legacy.state_hash(), sim.state_hash());
    assert_eq!(
        sim.state_hash_hex(),
        "da33ed2c8a32e407d530dd15b2f4a2f2c688cf1ffa082ebe528ee554319c027e"
    );
}

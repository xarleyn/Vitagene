//! ADR-0040. Isolate the seasonal sources and check the closed ledgers.
use vitagene_cell::units::{
    POTENTIAL_D_U_PER_Q, POTENTIAL_X_U_PER_Q, Q_RAW, potential_from_weighted_matter, u_to_raw,
};
use vitagene_core::{Fx, Tick};
use vitagene_metabolism::{REACTION_DECOMPOSITION, REACTION_PHOTOSYNTHESIS};
use vitagene_scheduler::{
    ExecutionRuntime, G0_PHOTOTROPH_ASM, GasMonitor, HOST_WORLD_ID, LightAxis, LightCycle,
    LightGradient, REACTION_PHOTOOXIDATION, Ruleset, SimConfig, Simulation,
};
use vitagene_world::{Boundary, FieldChannel as Field, WorldConfig};

const Q: i32 = Fx::ONE_RAW;
const SIDE: u32 = 16;
const SITES: i64 = (SIDE * SIDE) as i64;
const DAY: u64 = 12;
const SEASON: u64 = 4 * DAY;
const PLUME: u64 = 2 * SEASON;
const YEAR: u64 = 4 * SEASON;
const DARK: u64 = 8;
const HALT: &str = "GENE Idle\n    HALT\nEND\n";

fn config() -> SimConfig {
    let mut cfg = SimConfig {
        world: WorldConfig::new(SIDE, SIDE, Fx::ONE).with_chunk_size(4),
        initial_cells: 0,
        initial_detritus_raw_per_cell: 64 * Q_RAW,
        light_cycle: Some(LightCycle {
            period_ticks: DAY,
            on_ticks: DARK,
            on_level_raw: Q,
            off_level_raw: 0,
        }),
        nutrients_uniform_raw: 24 * Q,
        ..SimConfig::default()
    };
    cfg.set_ruleset_profile(Ruleset::EcologyV6);
    cfg.abiotic.oxygen_uniform_raw = 96 * Q;
    cfg.abiotic.carbon_dioxide_uniform_raw = 24 * Q;
    cfg.abiotic.decomposition_rate_q16 = Fx::from_raw(128);
    cfg
}

fn flux(sim: &Simulation, reaction: u8) -> i64 {
    sim.gas_activity()
        .flows
        .iter()
        .filter(|flow| flow.reaction_id == reaction)
        .map(|flow| flow.amount_raw)
        .sum()
}

fn assert_closed(sim: &Simulation, start: [i128; 3]) {
    let audit = sim.audit();
    assert_eq!(audit.energy_residual_raw, 0);
    assert_eq!(audit.matter_residual_raw, 0);
    assert!(audit.balanced);
    assert_eq!(sim.gas_inventory().unwrap().closed_sums(), start);
}

#[test]
fn light_moves_from_genesis_and_night_clears_both_buffers() {
    let mut cfg = config();
    cfg.chemistry = cfg.chemistry.with_diffusion_rate(Field::Light, Fx::ZERO);
    let mut sim = Simulation::from_asm(cfg.clone(), HALT).unwrap();
    let initial = sim.seasonal_phase().unwrap();
    assert_eq!(initial, cfg.seasonal_phase_at(Tick(YEAR)).unwrap());
    assert_eq!(initial.season_ticks, SEASON);
    assert_eq!(initial.light_radius, SIDE / 4);
    let first = sim.world().fields().current(Field::Light).to_vec();
    assert!(first.contains(&Fx::from_raw(5 * Q / 8)));
    for (x, y) in [initial.light_center, initial.second_light_center] {
        assert_eq!(sim.world().get_field(Field::Light, x, y), Fx::ONE);
    }
    // At 16x16 the first shift is still less than one field cell.
    sim.run_ticks(DAY / 2).unwrap();
    assert_ne!(sim.world().fields().current(Field::Light), first);
    assert_ne!(
        sim.seasonal_phase().unwrap().light_center,
        initial.light_center
    );
    sim.run_ticks(DARK - DAY / 2).unwrap();
    for _ in DARK..DAY {
        let fields = sim.world().fields();
        assert!(fields.current(Field::Light).iter().all(|v| *v == Fx::ZERO));
        assert!(fields.next(Field::Light).iter().all(|v| *v == Fx::ZERO));
        sim.step().unwrap();
    }
    assert!(sim.world().field_total_raw(Field::Light) > 0);
    cfg.seed += 1;
    assert_ne!(
        cfg.seasonal_phase_at(Tick::ZERO).unwrap().light_center,
        initial.light_center
    );
}

#[test]
fn no_cycle_retains_the_configured_gradient_and_uses_a_calendar_only() {
    let mut cfg = config();
    cfg.light_cycle = None;
    cfg.light_gradient = Some(LightGradient {
        min_raw: 0,
        max_raw: Q / 2,
        axis: LightAxis::X,
    });
    cfg.chemistry = cfg.chemistry.with_diffusion_rate(Field::Light, Fx::ZERO);
    // mix64(0) = 0. Only periodic geometry lights the opposite border.
    cfg.seed = 0;
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        cfg.world.boundary = boundary;
        let mut sim = Simulation::from_asm(cfg.clone(), HALT).unwrap();
        let phase = sim.seasonal_phase().unwrap();
        assert_eq!(phase.season_ticks, 1200);
        assert_eq!(phase.light_center, (0, 0));
        let last = sim.world().get_field(Field::Light, SIDE - 1, 0).raw();
        assert_eq!(
            last,
            if boundary.is_toroidal() {
                Q / 2
            } else {
                5 * Q / 16
            }
        );
        sim.run_ticks(250).unwrap();
        assert_eq!(sim.world().get_field(Field::Light, 0, 0), Fx::ZERO);
        assert!(sim.world().field_total_raw(Field::Light) > 0);
        assert!(
            sim.world()
                .fields()
                .current(Field::Light)
                .iter()
                .all(|v| v.raw() <= Q / 2)
        );
    }
}

#[test]
fn plume_keeps_organic_x_local_and_returns_only_mineralized_matter_to_n() {
    // A 16x16 torus has exactly 29 sites within radius 3. At darkness we
    // can observe release alone, including fractional and capacity bounds.
    const PLUME_SITES: i64 = 29;
    for (rate, x_room) in [(128, Q), (4096, Q), (128, 7), (128, 0)] {
        let mut cfg = config();
        cfg.light_cycle.as_mut().unwrap().on_ticks = 0;
        cfg.abiotic.decomposition_rate_q16 = Fx::from_raw(rate);
        cfg.toxins_uniform_raw = i32::MAX - x_room;
        let mut sim = Simulation::from_asm(cfg, HALT).unwrap();
        let closed = sim.gas_inventory().unwrap().closed_sums();
        sim.run_ticks(PLUME - 1).unwrap();
        assert_eq!(
            sim.world().field_total_raw(Field::Toxins),
            SITES * i64::from(i32::MAX - x_room)
        );
        let mut monitor = GasMonitor::new(&sim).unwrap();
        let before = sim.audit();
        let detritus = sim.organic_detritus()[0];
        let admitted = detritus * i64::from(rate) / Q_RAW;
        let site_x = (admitted / 4).min(Q_RAW / 8).min(i64::from(x_room));
        let released = site_x * PLUME_SITES;
        let mineralized = admitted * SITES - released;
        let processed = sim.counters().decomposition_processed_raw;
        sim.step().unwrap();
        monitor.observe(&sim);
        let phase = sim.seasonal_phase().unwrap();
        let (x, y) = phase.toxin_center.unwrap();
        let at = |x, y| {
            i64::from(sim.world().get_field(Field::Toxins, x, y).raw())
                - i64::from(i32::MAX - x_room)
        };
        assert_eq!(at(x, y), site_x);
        assert_eq!(at((x + SIDE / 2) % SIDE, y), 0);
        assert_eq!(
            sim.counters().decomposition_processed_raw - processed,
            admitted * SITES
        );
        assert_eq!(sim.gas_activity().seasonal_toxin_raw, released);
        assert_eq!(flux(&sim, REACTION_DECOMPOSITION), mineralized);
        assert_eq!(flux(&sim, REACTION_PHOTOOXIDATION), 0);
        let report = monitor.report(&sim);
        assert_eq!(report.total.returned_nutrients_raw, mineralized);
        assert_eq!(report.total.consumed_raw, mineralized);
        assert_eq!(report.total.oxygen_inflow_raw, 0);
        assert_eq!(report.total.carbon_dioxide_inflow_raw, 0);
        let after = sim.audit();
        let expected = (detritus - admitted) * SITES * POTENTIAL_D_U_PER_Q
            + (SITES * i64::from(i32::MAX - x_room) + released) * POTENTIAL_X_U_PER_Q;
        assert_eq!(
            after.potential_raw,
            potential_from_weighted_matter(i128::from(expected))
        );
        assert_eq!(
            after.heat_raw - before.heat_raw,
            before.potential_raw - after.potential_raw
        );
        assert_eq!(sim.external_energy_input_raw(), 0);
        assert_closed(&sim, closed);
        sim.step().unwrap();
        assert_eq!(sim.gas_activity().seasonal_toxin_raw, 0);
    }
}

#[test]
fn local_oxygen_limits_the_gross_dose_but_only_n_consumes_it() {
    let mut cfg = config();
    cfg.light_cycle = Some(LightCycle {
        period_ticks: 1,
        on_ticks: 0,
        on_level_raw: Q,
        off_level_raw: 0,
    });
    // At rate 1/65536, 16q loses 16 and 15 raw units at ticks 3 and 6.
    // Only 9 oxygen units remain when the first plume step is due at tick 9.
    cfg.initial_detritus_raw_per_cell = 16 * Q_RAW;
    cfg.abiotic.decomposition_rate_q16 = Fx::from_raw(1);
    cfg.abiotic.oxygen_uniform_raw = 16 + 15 + 9;
    let mut sim = Simulation::from_asm(cfg, HALT).unwrap();
    let closed = sim.gas_inventory().unwrap().closed_sums();
    sim.run_ticks(9).unwrap();
    let (x, y) = sim.seasonal_phase().unwrap().toxin_center.unwrap();
    assert_eq!(sim.world().get_field(Field::Toxins, x, y).raw(), 2);
    assert_eq!(sim.world().get_field(Field::Oxygen, x, y).raw(), 2);
    assert_eq!(
        sim.world()
            .get_field(Field::Oxygen, (x + SIDE / 2) % SIDE, y),
        Fx::ZERO
    );
    assert_eq!(
        sim.counters().decomposition_processed_raw,
        (16 + 15 + 9) * SITES
    );
    assert_closed(&sim, closed);
}

#[test]
fn no_toxin_subsidy_if_the_detritus_transaction_is_blocked() {
    let base = config();
    let mut cases = vec![base; 6];
    cases[0].initial_detritus_raw_per_cell = 0;
    cases[1].abiotic.decomposition_rate_q16 = Fx::ZERO;
    cases[2].abiotic.oxygen_uniform_raw = 0;
    cases[3].abiotic.carbon_dioxide_uniform_raw = i32::MAX;
    cases[4].nutrients_uniform_raw = i32::MAX;
    // A one-raw-unit admission does not round up to a free unit of X.
    cases[5].initial_detritus_raw_per_cell = 100;
    for cfg in cases {
        let mut sim = Simulation::from_asm(cfg, HALT).unwrap();
        let closed = sim.gas_inventory().unwrap().closed_sums();
        sim.run_ticks(PLUME - 1).unwrap();
        for _ in 0..SEASON {
            sim.step().unwrap();
            assert!(sim.seasonal_phase().unwrap().toxin_center.is_some());
            assert_eq!(sim.gas_activity().seasonal_toxin_raw, 0);
            assert_eq!(sim.world().field_total_raw(Field::Toxins), 0);
        }
        assert_closed(&sim, closed);
    }
}

#[test]
fn replay_and_mid_plume_restore_preserve_every_tick_through_the_next_year() {
    let mut cfg = config();
    cfg.initial_cells = 4;
    let mut sim = Simulation::from_asm(cfg.clone(), G0_PHOTOTROPH_ASM).unwrap();
    let mut replay = Simulation::from_asm(cfg, G0_PHOTOTROPH_ASM).unwrap();
    replay
        .set_execution_runtime(ExecutionRuntime::new(2, 1).unwrap())
        .unwrap();
    let mut restored: Option<Simulation> = None;
    let closed = sim.gas_inventory().unwrap().closed_sums();
    let mut x = 0;
    let mut oxidized = 0;
    for tick in 1..=YEAR + DAY {
        sim.step().unwrap();
        replay.step().unwrap();
        assert_closed(&sim, closed);
        assert_eq!(sim.state_hash(), replay.state_hash(), "repeat at {tick}");
        assert_eq!(sim.gas_activity(), replay.gas_activity());
        let released = sim.gas_activity().seasonal_toxin_raw;
        if !(PLUME..PLUME + SEASON).contains(&tick) {
            assert_eq!(released, 0);
        }
        x += released;
        oxidized += flux(&sim, REACTION_PHOTOOXIDATION);
        if tick == PLUME + SEASON / 2 {
            assert!(released > 0);
            let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
            assert_eq!(snapshot.world_config.ruleset_version, 6);
            let resumed = Simulation::from_snapshot_v2(&snapshot).unwrap();
            assert_eq!(resumed.gas_activity().seasonal_toxin_raw, 0);
            restored = Some(resumed);
        } else if let Some(other) = &mut restored {
            other.step().unwrap();
            assert_eq!(sim.gas_activity(), other.gas_activity());
        }
        if let Some(other) = &restored {
            assert_eq!(sim.seasonal_phase(), other.seasonal_phase());
            assert_eq!(sim.state_hash(), other.state_hash(), "resume at {tick}");
        }
    }
    assert!(x > 0 && oxidized > 0);
    assert_eq!(sim.world().field_total_raw(Field::Toxins), x - oxidized);
    assert_eq!(
        sim.state_hash_hex(),
        "92e4e8f15c8d0e36f5d96f92a09964be9a500eafe616ab91ba2ffd00d2d6c9cd"
    );
}

#[test]
fn earlier_profiles_keep_their_unchanged_uniform_light_cycle() {
    for version in 1..=5 {
        let mut cfg = config();
        cfg.set_ruleset_profile(Ruleset::from_version(version).unwrap());
        let mut sim = Simulation::from_asm(cfg.clone(), HALT).unwrap();
        for _ in 0..YEAR {
            sim.step().unwrap();
            assert!(sim.seasonal_phase().is_none());
            let level = cfg.light_cycle.unwrap().level_raw_at(sim.tick());
            assert_eq!(
                sim.world().field_total_raw(Field::Light),
                i64::from(level) * SITES
            );
            assert_eq!(sim.gas_activity().seasonal_toxin_raw, 0);
        }
        assert!(sim.audit().balanced);
        assert_eq!(sim.world().field_total_raw(Field::Toxins), 0);
    }
}

#[test]
#[ignore = "ADR-0040 full year at 96x96 with 64 stationary light probes"]
fn measure_seasonal_year() {
    let control = probe_year(0, false);
    let unprotected = probe_year(16, false);
    let repaired = probe_year(16, true);
    assert!(control[1] > control[0] && control[0] > control[3]);
    assert_eq!(unprotected[..2], control[..2]);
    assert_eq!(repaired, control);
}

fn probe_year(detritus_q: i64, repair: bool) -> [i64; 4] {
    // Use real paid GeneVM requests with no feeding, division or motility.
    // The energy ceiling must not turn a full store into a light shortage.
    const PROBE: &str =
        "GENE Cycle\n    LOAD R0, #1\n    CONVERT R0, 0, 1\n    CONVERT R0, 1, 0\nEND\n";
    const FULL_DAY: u64 = 300;
    const SUNSET: u64 = 240;
    const PROBES: u32 = 64;
    const GRID: u32 = 96;
    const FIELD_SIZE: i32 = 8;
    let mut cfg = config();
    cfg.world = WorldConfig::new(GRID, GRID, Fx::from_int(FIELD_SIZE)).with_chunk_size(16);
    cfg.initial_cells = PROBES;
    cfg.max_cells = PROBES;
    cfg.initial_spacing = Fx::from_int(FIELD_SIZE * (GRID / PROBES.isqrt()) as i32);
    cfg.metabolism.max_energy_raw = u_to_raw(150_000);
    cfg.initial_detritus_raw_per_cell = detritus_q * Q_RAW;
    cfg.light_cycle = Some(LightCycle {
        period_ticks: FULL_DAY,
        on_ticks: SUNSET,
        on_level_raw: Q,
        off_level_raw: 0,
    });
    let mut genome = PROBE.to_owned();
    if repair {
        genome.push_str("GENE Mend WHEN DAMAGE >= 0.03125\n    REPAIR R0\nEND\n");
    }
    let mut sim = Simulation::from_asm(cfg, &genome).unwrap();
    let closed = sim.gas_inventory().unwrap().closed_sums();
    let mut photosynthesis = [0; 4];
    let mut released = [0; 4];
    let mut oxidized = [0; 4];
    let mut peak = [0; 4];
    let mut total_x = 0;
    for tick in 1..16 * FULL_DAY {
        sim.step().unwrap();
        let season = usize::from(sim.seasonal_phase().unwrap().index);
        photosynthesis[season] += flux(&sim, REACTION_PHOTOSYNTHESIS);
        let emitted = sim.gas_activity().seasonal_toxin_raw;
        released[season] += emitted;
        peak[season] = emitted.max(peak[season]);
        let converted = flux(&sim, REACTION_PHOTOOXIDATION);
        oxidized[season] += converted;
        total_x += emitted - converted;
        if tick % FULL_DAY >= SUNSET {
            assert_eq!(sim.world().field_total_raw(Field::Light), 0);
            assert_eq!(converted, 0);
        }
        if (tick + 1).is_multiple_of(FULL_DAY) {
            assert_closed(&sim, closed);
            assert_eq!(sim.world().field_total_raw(Field::Toxins), total_x);
        }
    }
    let counts = sim.counters();
    println!(
        "detritus_q={detritus_q} repair={repair} deaths={} repairs={} repair_energy_raw={} toxin_damage_raw={}",
        counts.deaths, counts.repairs, counts.repair_energy_spent_raw, counts.toxin_damage_raw
    );
    println!(
        "photosynthesis_q={:?}",
        photosynthesis.map(|raw| raw / Q_RAW)
    );
    println!("emitted_raw={released:?} peak_raw={peak:?} oxidized_raw={oxidized:?}");
    println!("final_x_raw={total_x} hash={}", sim.state_hash_hex());
    assert_eq!(counts.births, 0);
    assert_eq!(counts.deaths > 0, detritus_q > 0 && !repair);
    assert_eq!(counts.repair_energy_spent_raw > 0, repair);
    assert_eq!(released[0] + released[1] + released[3], 0);
    if detritus_q > 0 {
        assert!(released[2] > 0 && oxidized[2] > 0 && oxidized[3] > 0);
    } else {
        assert_eq!(released[2], 0);
    }
    photosynthesis
}

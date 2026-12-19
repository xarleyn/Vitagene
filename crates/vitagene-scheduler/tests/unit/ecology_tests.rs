use crate::host::{HOST_BRANCH_ID, HOST_WORLD_ID, REFERENCE_GENOMES};
use crate::*;
use vitagene_core::{Fx, Tick, Vec2};
use vitagene_genome::{ScanChannel, assemble};
use vitagene_protocol::sim::FrameCellV1;

const PASSIVE: &str = "GENE Rest WHEN ENERGY > 5000\n    HALT\nEND\n";
const BITE: &str = "GENE Feed\n    LOAD R1, #1\n    DIGEST R0, R1\nEND\n";
const STRIKE: &str = "GENE Break\n    PUNCTURE R0\nEND\n";

fn culture(sources: &[&str], spacing: Fx) -> Simulation {
    let founders = sources
        .iter()
        .map(|s| assemble(s).unwrap())
        .collect::<Vec<_>>();
    Simulation::new_with_founders(
        SimConfig {
            initial_cells: sources.len() as u32,
            initial_spacing: spacing,
            light_uniform_raw: 0,
            nutrients_uniform_raw: 0,
            ..SimConfig::default()
        },
        &founders,
    )
    .unwrap()
}

fn step(sim: &mut Simulation) {
    sim.step().unwrap();
    let audit = sim.audit();
    assert!(audit.balanced, "tick {}: {audit:?}", sim.tick());
}

#[test]
fn attack_requires_contact_and_pays_for_damage_and_growth() {
    for source in [STRIKE, BITE] {
        let mut sim = culture(&[source, PASSIVE], Fx::from_int(3));
        step(&mut sim);
        step(&mut sim);
        assert!(sim.tick_capture().contacts.is_empty());
        assert_eq!(sim.cells().iter().last().unwrap().damage_raw, 0);
        let mut sim = culture(&[source, PASSIVE], Fx::from_int(2));
        // A puncture tears the membrane on hit two. Three meals exhaust
        // the passive target's initial 512u before its membrane ruptures.
        let steps = if source == STRIKE { 4 } else { 6 };
        for tick in 1..=steps {
            step(&mut sim);
            if tick == 2 {
                let event = sim.tick_capture().contacts[0];
                assert_eq!(event.digest, source == BITE);
                if source == BITE {
                    assert_eq!(event.energy_received_raw, 144 * 256);
                    assert_eq!((event.biomass_raw, event.membrane_raw), (2 * 65536, 65536));
                } else {
                    assert_eq!(event.energy_received_raw, 0);
                    assert_eq!(event.damage_raw, Fx::HALF.raw());
                }
            }
            if tick < steps {
                assert_eq!(sim.cells().len(), 2);
            }
        }
        assert_eq!(sim.cells().len(), 1);
        assert_eq!(sim.counters().unsupported_actions, 0);
        assert_eq!(sim.tick_capture().contacts[0].ruptured, source == STRIKE);
        assert_eq!(sim.external_energy_input_raw(), 0);
    }
}

#[test]
fn obligate_feeder_reproduces_without_light_only_if_prey_is_available() {
    let hunter = REFERENCE_GENOMES[10].1;
    let mut alone = culture(&[hunter], Fx::from_int(3));
    alone.run_ticks(600).unwrap();
    assert!(alone.cells().is_empty());
    assert_eq!(alone.counters().births, 0);

    let mut sources = [PASSIVE; 25];
    sources[12] = hunter;
    let mut sim = culture(&sources, Fx::from_int(3));
    let mut harvest = 0i64;
    for _ in 0..200 {
        step(&mut sim);
        for bite in &sim.tick_capture().contacts {
            harvest += i64::from(bite.energy_received_raw);
        }
        if sim.counters().births > 0 {
            break;
        }
    }
    assert!(harvest > 0);
    assert_eq!(sim.external_energy_input_raw(), 0);
    assert!(
        sim.counters().births > 0,
        "harvest={harvest} {:?}",
        sim.summary()
    );
}

#[test]
fn nearest_uses_wrapped_displacement_and_id_ties() {
    let mut sim = Simulation::from_asm(
        SimConfig {
            initial_cells: 0,
            ..SimConfig::default()
        },
        PASSIVE,
    )
    .unwrap();
    let genome = sim.genomes().iter().next().unwrap().0;
    let first = sim
        .spawn_cell_at(genome, Vec2::new(Fx::ONE, Fx::ONE))
        .unwrap();
    let scan = |sim: &Simulation| {
        build_sense_inputs(sim.world(), sim.cells().get(first).unwrap(), Tick::ZERO)
    };
    assert_eq!(scan(&sim).scan_value(ScanChannel::NearestDist), 0);
    sim.spawn_cell_at(genome, Vec2::new(Fx::from_int(31), Fx::ONE))
        .unwrap();
    sim.spawn_cell_at(genome, Vec2::new(Fx::from_int(3), Fx::ONE))
        .unwrap();
    assert_eq!(
        scan(&sim).scan_value(ScanChannel::NearestDist),
        Fx::from_int(2).raw()
    );
    assert_eq!(
        scan(&sim).scan_value(ScanChannel::NearestDir),
        Fx::HALF.raw()
    );
}

#[test]
fn living_world_reports_successes_and_survives_exact_restore() {
    let mut sim = desktop_living_simulation().unwrap();
    assert_eq!(sim.genomes().len(), 15);
    let mut flags = 0;
    let mut ruptures = 0;
    for n in 1..=300 {
        step(&mut sim);
        ruptures += sim
            .tick_capture()
            .contacts
            .iter()
            .filter(|e| e.ruptured)
            .count();
        if n % 6 == 0 {
            let frame = sim
                .snapshot_frame(n, HOST_WORLD_ID, HOST_BRANCH_ID, n)
                .unwrap();
            for cell in frame.cells {
                flags |= cell.visual_flags;
            }
        }
    }
    for flag in [
        FrameCellV1::LIGHT_CAPTURE,
        FrameCellV1::CONTACT_FEED,
        FrameCellV1::NEWBORN,
        FrameCellV1::LINKED,
        FrameCellV1::TRANSFER,
    ] {
        assert_ne!(flags & flag, 0, "missing flag {flag}");
    }
    assert!(ruptures > 0 && sim.counters().births > 0);
    let snapshot = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(sim.state_hash(), restored.state_hash());
    restored.set_workers(2).unwrap();
    for _ in 0..60 {
        step(&mut sim);
        step(&mut restored);
    }
    assert_eq!(sim.state_hash(), restored.state_hash());
    // VIT-89: reference genomes carry PHN1 cassettes, so functional pigment
    // maintenance/antenna/protection updates this ecology golden hash.
    assert_eq!(
        sim.state_hash_hex(),
        "3ef8b1d1bee92a0a25ae7e6ff5592f5727d20c52848465389329345599dca0e6"
    );
}

#[test]
fn mutual_attachment_never_spends_reserved_daughter_mass() {
    let source = "GENE Join\n    ATTACH R0\n    REPLICATE\nEND\n";
    let mut config = SimConfig {
        initial_cells: 2,
        initial_spacing: Fx::from_ratio(29, 10),
        ..SimConfig::default()
    };
    config.cell.initial_biomass_raw = config.cell.replication_min_biomass_raw;
    config.cell.initial_membrane_raw = config.cell.replication_min_membrane_raw;
    config.cell.initial_energy_raw = config.cell.replication_min_energy_raw * 2;
    let mut sim = Simulation::from_asm(config, source).unwrap();
    step(&mut sim);
    step(&mut sim);
    assert_eq!(sim.bonds().len(), 1);
    for cell in sim.cells().iter() {
        assert!(cell.reserved_b_raw() > 0);
        assert_eq!(cell.b_raw, sim.config().cell.initial_biomass_raw);
    }
}

#[test]
fn legacy_checkpoint_keeps_inert_contact_and_constant_maintenance() {
    let mut sim = culture(&[STRIKE, PASSIVE], Fx::from_int(2));
    sim.config.ruleset = Ruleset::Legacy;
    sim.run_ticks(2).unwrap();
    let snapshot = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    restored.run_ticks(6).unwrap();
    assert_eq!(restored.cells().len(), 2);
    assert_eq!(restored.counters().unsupported_actions, 4);
    assert_eq!(Ruleset::Legacy.maintenance_at(256, 6000), 256);
    assert_eq!(Ruleset::Ecology.maintenance_at(256, 2519), 256);
    assert_eq!(Ruleset::Ecology.maintenance_at(256, 2520), 512);
}

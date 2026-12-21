//! VIT-158: behavioral tests for kin-aware reference genomes g16/g17/g18.
//!
//! Builds small `Ruleset::Ecology` worlds with the real reference genomes:
//! g16 family hunter (NonKinOnly), g17 swarm (KinOnly + family signal) and
//! g18 mimic/cheater (shared KIN1 family A, Any selector). Verifies kin
//! sparing/attacking in crowds, swarm cohesion/attachment, green-beard
//! vulnerability, determinism, balanced audits and legacy inertness.

#![allow(clippy::field_reassign_with_default)]

use vitagene_chemistry::ChemistryConfig;
use vitagene_core::{CellId, Fx, Vec2};
use vitagene_genome::{Kin1Cassette, ScanChannel, assemble};
use vitagene_scheduler::{Ruleset, SimConfig, Simulation};
use vitagene_world::WorldConfig;

const G16_ASM: &str = include_str!("../../../../assets/genomes/reference/g16_family_hunter.asm");
const G17_ASM: &str = include_str!("../../../../assets/genomes/reference/g17_swarm.asm");
const G18_ASM: &str = include_str!("../../../../assets/genomes/reference/g18_mimic.asm");

const PASSIVE_ASM: &str = "GENE Rest\n    HALT\nEND\n";

const FAMILY_A: [u16; 8] = [
    0xA101, 0xA102, 0xA103, 0xA104, 0xA105, 0xA106, 0xA107, 0xA108,
];
const FAMILY_B: [u16; 8] = [
    0xB101, 0xB102, 0xB103, 0xB104, 0xB105, 0xB106, 0xB107, 0xB108,
];

fn base_config() -> SimConfig {
    let mut config = SimConfig::default();
    config.initial_cells = 0;
    config.world = WorldConfig::new(8, 8, Fx::from_int(4)).with_chunk_size(8);
    config.light_uniform_raw = 0;
    config.nutrients_uniform_raw = 0;
    config.initial_fuel_raw_per_cell = 0;
    config.initial_detritus_raw_per_cell = 0;
    config.chemistry = ChemistryConfig::default();
    // Keep spawned cells at their exact test positions so distance and
    // direction assertions are not perturbed by contact forces.
    config.physics.contact_stiffness = Fx::ZERO;
    config.physics.contact_damping = Fx::ZERO;
    config
}

/// Realistic living defaults (headless genesis): full light, 24q nutrients
/// per field cell, default physics/contact, Ecology rules.
fn living_config() -> SimConfig {
    let mut config = SimConfig::default();
    config.ruleset = Ruleset::Ecology;
    config
}

fn pos(x: i32, y: i32) -> Vec2 {
    Vec2::new(Fx::from_int(x), Fx::from_int(y))
}

fn kin_genome(source: &str, loci: [u16; 8]) -> vitagene_genome::Genome {
    assemble(source)
        .expect("test genome assembles")
        .with_kin1_cassette(&Kin1Cassette::from_loci(loci))
}

fn build(
    config: SimConfig,
    genomes: &[&vitagene_genome::Genome],
    positions: &[Vec2],
) -> Simulation {
    let mut config = config;
    config.initial_cells = positions.len() as u32;
    let owned: Vec<vitagene_genome::Genome> =
        genomes.iter().map(|genome| (*genome).clone()).collect();
    Simulation::new_with_founders_at(config, &owned, Some(positions)).expect("sim builds")
}

fn step_checked(sim: &mut Simulation) {
    sim.step().expect("step succeeds");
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

fn position(sim: &Simulation, id: CellId) -> Vec2 {
    sim.cells().get(id).expect("live cell").position
}

fn dist_sq_raw(a: Vec2, b: Vec2) -> i128 {
    let dx = i128::from(a.x.raw()) - i128::from(b.x.raw());
    let dy = i128::from(a.y.raw()) - i128::from(b.y.raw());
    dx * dx + dy * dy
}

#[test]
fn family_hunter_spares_kin_and_damages_nonkin() {
    let hunter = assemble(G16_ASM).expect("g16 assembles");
    let kin = kin_genome(PASSIVE_ASM, FAMILY_A);
    let nonkin = kin_genome(PASSIVE_ASM, FAMILY_B);
    let mut sim = build(
        base_config(),
        &[&hunter, &kin, &nonkin],
        &[pos(10, 10), pos(11, 10), pos(10, 11)],
    );
    assert_eq!(sim.relatedness_q16(CellId(1), CellId(2)), Some(65_536));
    assert_eq!(sim.relatedness_q16(CellId(1), CellId(3)), Some(0));

    // Control: the same kin cell without the hunter spends only basal
    // maintenance/VM costs over the same ticks.
    let mut control = build(base_config(), &[&kin], &[pos(11, 10)]);

    let mut hits = Vec::new();
    for _ in 0..4 {
        step_checked(&mut sim);
        step_checked(&mut control);
        for contact in &sim.tick_capture().contacts {
            hits.push((
                contact.source,
                contact.target,
                contact.digest,
                contact.damage_raw,
            ));
        }
    }

    assert!(!hits.is_empty(), "g16 must attack the nearby non-kin");
    assert!(
        hits.iter()
            .all(|(source, target, _, _)| *source == CellId(1) && *target == CellId(3)),
        "g16 must only hit non-kin id 3, got {hits:?}"
    );
    assert!(hits.iter().any(|(_, _, _, damage)| *damage > 0));
    assert!(hits.iter().any(|(_, _, digest, _)| *digest));
    assert!(hits.iter().any(|(_, _, digest, _)| !*digest));
    assert!(sim.counters().punctures > 0);
    assert!(sim.counters().digests > 0);

    // Family A kin is untouched: no damage, full integrity, same energy as
    // the unexposed control (no drain caused by the hunter).
    let kin_cell = sim.cells().get(CellId(2)).expect("kin alive");
    let control_kin = control.cells().get(CellId(1)).expect("control kin alive");
    assert_eq!(kin_cell.membrane_integrity_raw, Fx::ONE.raw());
    assert_eq!(kin_cell.damage_raw, 0);
    assert_eq!(
        kin_cell.energy_raw, control_kin.energy_raw,
        "hunter must not drain kin energy"
    );

    // Family B non-kin took damage or died from g16.
    if let Some(cell) = sim.cells().get(CellId(3)) {
        assert!(
            cell.damage_raw > 0 || cell.membrane_integrity_raw < Fx::ONE.raw() || !cell.is_alive()
        );
    } // None: killed and removed by the scheduler
}

#[test]
fn nonkin_selector_skips_closer_kin_in_crowd() {
    let hunter = assemble(G16_ASM).expect("g16 assembles");
    let kin = kin_genome(PASSIVE_ASM, FAMILY_A);
    let nonkin = kin_genome(PASSIVE_ASM, FAMILY_B);
    let mut sim = build(
        base_config(),
        &[&hunter, &kin, &nonkin],
        &[pos(10, 10), pos(11, 10), pos(12, 10)],
    );

    // Kin is closer (1 wu) than non-kin (2 wu), both inside contact reach.
    let inputs = sim.sense_inputs(CellId(1)).expect("hunter sense");
    assert_eq!(inputs.scan_value(ScanChannel::KinCount), 65_536);
    assert_eq!(inputs.scan_value(ScanChannel::KinMax), 65_536);
    assert_eq!(
        inputs.scan_value(ScanChannel::KinNearestDist),
        Fx::from_int(1).raw()
    );
    assert_eq!(
        inputs.scan_value(ScanChannel::NonKinNearestDist),
        Fx::from_int(2).raw()
    );
    assert_eq!(
        inputs.scan_value(ScanChannel::KinNearestDir),
        0,
        "kin lies east"
    );

    let mut hits = Vec::new();
    for _ in 0..3 {
        step_checked(&mut sim);
        for contact in &sim.tick_capture().contacts {
            hits.push((contact.source, contact.target));
        }
    }
    assert!(!hits.is_empty());
    assert!(
        hits.iter()
            .all(|(source, target)| *source == CellId(1) && *target == CellId(3)),
        "NonKinOnly selector must skip the closer kin id 2, got {hits:?}"
    );
    let kin_cell = sim.cells().get(CellId(2)).expect("closer kin alive");
    assert_eq!(kin_cell.membrane_integrity_raw, Fx::ONE.raw());
    assert_eq!(kin_cell.damage_raw, 0);
    if let Some(cell) = sim.cells().get(CellId(3)) {
        assert!(cell.damage_raw > 0);
    } // None: killed
}

#[test]
fn swarm_cohesion_moves_toward_kin_not_stranger() {
    let swarm = assemble(G17_ASM).expect("g17 assembles");
    let stranger = kin_genome(PASSIVE_ASM, FAMILY_A);
    let mut sim = build(
        base_config(),
        &[&swarm, &swarm, &stranger],
        &[pos(10, 10), pos(14, 10), pos(10, 8)],
    );

    // g17 id 1: kin at 4 wu east, stranger at 2 wu south (closer).
    let inputs = sim.sense_inputs(CellId(1)).expect("swarm sense");
    assert_eq!(inputs.scan_value(ScanChannel::KinCount), 65_536);
    assert_eq!(inputs.scan_value(ScanChannel::KinMax), 65_536);
    assert_eq!(
        inputs.scan_value(ScanChannel::KinNearestDist),
        Fx::from_int(4).raw()
    );
    assert_eq!(
        inputs.scan_value(ScanChannel::KinNearestDir),
        0,
        "kin lies east"
    );
    assert_eq!(
        inputs.scan_value(ScanChannel::NonKinNearestDist),
        Fx::from_int(2).raw()
    );

    let kin_before = dist_sq_raw(position(&sim, CellId(1)), position(&sim, CellId(2)));
    let stranger_before = dist_sq_raw(position(&sim, CellId(1)), position(&sim, CellId(3)));
    let start = position(&sim, CellId(1));

    for _ in 0..2 {
        step_checked(&mut sim);
    }

    let moved = position(&sim, CellId(1));
    assert!(
        moved.x.raw() > start.x.raw(),
        "swarm cell must move east toward kin: {start:?} -> {moved:?}"
    );
    assert_eq!(
        moved.y.raw(),
        start.y.raw(),
        "swarm cell must not turn south toward the stranger"
    );
    let kin_after = dist_sq_raw(position(&sim, CellId(1)), position(&sim, CellId(2)));
    let stranger_after = dist_sq_raw(position(&sim, CellId(1)), position(&sim, CellId(3)));
    assert!(
        kin_after < kin_before,
        "kin cohesion: distance to kin must shrink ({kin_before} -> {kin_after})"
    );
    assert!(
        stranger_after > stranger_before,
        "distance to the stranger must grow ({stranger_before} -> {stranger_after})"
    );
    assert!(sim.bonds().is_empty(), "no bond yet at 4 wu separation");
    assert_eq!(sim.counters().attach_requests, 0);
}

#[test]
fn swarm_attaches_only_to_kin_even_in_mixed_contact() {
    let swarm = assemble(G17_ASM).expect("g17 assembles");
    let stranger = kin_genome(PASSIVE_ASM, FAMILY_A);
    let mut sim = build(
        base_config(),
        &[&swarm, &swarm, &stranger],
        &[pos(10, 10), pos(11, 10), pos(10, 11)],
    );

    for _ in 0..4 {
        step_checked(&mut sim);
    }

    assert!(
        sim.bonds().has_bond(CellId(1), CellId(2)),
        "kin bond formed"
    );
    assert!(!sim.bonds().has_bond(CellId(1), CellId(3)));
    assert!(!sim.bonds().has_bond(CellId(2), CellId(3)));
    assert_eq!(sim.bonds().len(), 1);
    assert_eq!(sim.counters().attaches, 1);
    assert!(sim.counters().attach_requests >= 2);
    assert!(sim.counters().emits > 0, "family signal emitted");
    assert!(
        sim.world().signal_total_raw(0) > 0,
        "signal field populated"
    );
    let stranger_cell = sim.cells().get(CellId(3)).expect("stranger alive");
    assert_eq!(stranger_cell.membrane_integrity_raw, Fx::ONE.raw());
    assert_eq!(stranger_cell.damage_raw, 0);
}

#[test]
fn swarm_without_kin_does_not_attach_or_follow_stranger() {
    let swarm = assemble(G17_ASM).expect("g17 assembles");
    let stranger = kin_genome(PASSIVE_ASM, FAMILY_A);
    let mut sim = build(
        base_config(),
        &[&swarm, &stranger],
        &[pos(10, 10), pos(9, 10)],
    );

    let inputs = sim.sense_inputs(CellId(1)).expect("swarm sense");
    assert_eq!(inputs.scan_value(ScanChannel::KinCount), 0);
    assert_eq!(
        inputs.scan_value(ScanChannel::NonKinNearestDist),
        Fx::from_int(1).raw()
    );

    let stranger_before = position(&sim, CellId(2));
    let start = position(&sim, CellId(1));
    for _ in 0..3 {
        step_checked(&mut sim);
    }
    assert!(sim.bonds().is_empty());
    assert_eq!(sim.counters().attaches, 0);
    assert_eq!(sim.counters().attach_requests, 0);
    let moved = position(&sim, CellId(1));
    let stranger_after = position(&sim, CellId(2));
    assert_eq!(stranger_after.x.raw(), stranger_before.x.raw());
    assert_eq!(stranger_after.y.raw(), stranger_before.y.raw());
    assert!(
        dist_sq_raw(moved, stranger_after) > dist_sq_raw(start, stranger_before),
        "dispersion moves away from the stranger, not toward it"
    );
}

#[test]
fn swarm_group_grows_divides_and_survives_default_world() {
    let swarm = assemble(G17_ASM).expect("g17 assembles");
    let positions: Vec<Vec2> = (0..8)
        .map(|i| pos(4 + (i % 4) * 4, 4 + (i / 4) * 4))
        .collect();
    let mut sim = build(living_config(), &[&swarm], &positions);
    let mut twin = build(living_config(), &[&swarm], &positions);

    let mut cell_ticks = 0u64;
    let mut max_energy_u = 0i64;
    let mut first_birth = None;
    let mut live_at_1000 = 0usize;
    for tick in 1..=1200u64 {
        step_checked(&mut sim);
        twin.step().expect("twin step succeeds");
        if tick % 100 == 0 || tick == 1200 {
            assert_eq!(
                sim.state_hash(),
                twin.state_hash(),
                "state_hash diverged at tick {tick}"
            );
        }
        cell_ticks += sim.cells().len() as u64;
        for cell in sim.cells().iter() {
            max_energy_u = max_energy_u.max(i64::from(cell.energy_raw) / 256);
        }
        if first_birth.is_none() && sim.counters().births > 0 {
            first_birth = Some(sim.tick().get());
        }
        if tick == 1000 {
            live_at_1000 = sim.cells().len();
        }
    }

    let counters = sim.counters();
    // Observed (default seed): first birth 124, live 74 at tick 1000,
    // live 25 at tick 1200, births 137, deaths 120, max energy 2015u,
    // attach_requests 1622, emits 46, cell_ticks 75766.
    assert!(
        first_birth.is_some_and(|tick| tick <= 200),
        "g17 group should divide within 200 ticks, got {first_birth:?}"
    );
    assert!(counters.births > 0, "g17 kin group must produce births");
    assert!(
        live_at_1000 > 0,
        "g17 kin group must keep a live population at tick 1000"
    );
    assert!(
        !sim.cells().is_empty(),
        "g17 kin group must still be alive at tick 1200 like g0"
    );
    assert!(
        max_energy_u >= 1536,
        "g17 must reach the CellStore replication threshold, max {max_energy_u}u"
    );
    assert!(counters.attaches > 0, "kin group should form bonds");
    let threshold = sim.config().mechanics.kin_relatedness_threshold_q16;
    for bond in sim.bonds().bonds() {
        let relatedness = sim
            .relatedness_q16(bond.cell_a, bond.cell_b)
            .expect("bond endpoints live");
        assert!(
            relatedness >= threshold,
            "bond {}–{} must be kin-only, got r={relatedness}",
            bond.cell_a.raw(),
            bond.cell_b.raw()
        );
    }
    assert!(
        !sim.bonds().is_empty(),
        "swarm should still hold kin bonds at tick 1200"
    );
    assert!(
        counters.attach_requests <= cell_ticks / 20,
        "attach_requests {} must stay bounded by cells*ticks/20 = {}",
        counters.attach_requests,
        cell_ticks / 20
    );
    assert!(
        counters.emits <= cell_ticks / 20,
        "emits {} must stay bounded by cells*ticks/20 = {}",
        counters.emits,
        cell_ticks / 20
    );
    let audit = sim.audit();
    assert!(audit.balanced);
    assert_eq!(audit.matter_residual_raw, 0);
    assert_eq!(audit.energy_residual_raw, 0);
    assert_eq!(sim.state_hash(), twin.state_hash());
}

#[test]
fn swarm_isolated_grows_and_divides_in_default_world() {
    let swarm = assemble(G17_ASM).expect("g17 assembles");
    let mut sim = build(living_config(), &[&swarm], &[pos(16, 16)]);
    let mut first_birth = None;
    let mut max_energy_u = 0i64;
    for _ in 0..1000 {
        step_checked(&mut sim);
        for cell in sim.cells().iter() {
            max_energy_u = max_energy_u.max(i64::from(cell.energy_raw) / 256);
        }
        if first_birth.is_none() && sim.counters().births > 0 {
            first_birth = Some(sim.tick().get());
        }
    }
    let counters = sim.counters();
    // Observed (default seed): first birth 124, births 121, deaths 9,
    // live 113 at tick 1000, max energy 1989u.
    assert!(
        first_birth.is_some_and(|tick| tick <= 200),
        "isolated g17 should divide within 200 ticks, got {first_birth:?}"
    );
    assert!(
        counters.births >= 4,
        "isolated g17 should keep dividing, births={}",
        counters.births
    );
    assert!(
        !sim.cells().is_empty(),
        "isolated g17 lineage must survive to tick 1000"
    );
    assert!(
        max_energy_u >= 1536,
        "isolated g17 must reach replication energy, max {max_energy_u}u"
    );
    assert!(sim.audit().balanced);
}

#[test]
fn swarm_attach_and_emit_attempts_are_bounded() {
    let swarm = assemble(G17_ASM).expect("g17 assembles");
    let positions: Vec<Vec2> = (0..6)
        .map(|i| pos(6 + (i % 3) * 3, 8 + (i / 3) * 3))
        .collect();
    let mut sim = build(living_config(), &[&swarm], &positions);
    let mut cell_ticks = 0u64;
    for _ in 0..190 {
        step_checked(&mut sim);
        cell_ticks += sim.cells().len() as u64;
    }
    let counters = sim.counters();
    // Observed: births 6, attaches 4, attach_requests 30, emits 6 (versus
    // ~450 requests in 190 ticks from the old every-VM-tick ATTACH logic).
    let cells = 6u64;
    let ticks = 190u64;
    assert!(counters.attaches > 0, "kin cluster must attach");
    assert!(counters.emits > 0, "kin cluster must emit family signal");
    assert!(
        counters.attach_requests <= cells * ticks / 20,
        "attach_requests={} exceeds cells*ticks/20={}",
        counters.attach_requests,
        cells * ticks / 20
    );
    assert!(
        counters.attach_requests <= cell_ticks / 20,
        "attach_requests={} exceeds cell_ticks/20={}",
        counters.attach_requests,
        cell_ticks / 20
    );
    assert!(
        counters.emits <= cells * ticks / 20,
        "emits={} exceeds cells*ticks/20={}",
        counters.emits,
        cells * ticks / 20
    );
    assert!(
        counters.emits * 10 < counters.vm_ticks,
        "emits={} must be far below per-cell VM ticks={}",
        counters.emits,
        counters.vm_ticks
    );
    assert!(
        counters.moves <= cells * ticks / 20,
        "moves={} exceeds cells*ticks/20={}",
        counters.moves,
        cells * ticks / 20
    );
}

#[test]
fn swarm_bonds_only_kin_and_spares_stranger_in_lit_world() {
    let swarm = assemble(G17_ASM).expect("g17 assembles");
    let stranger = kin_genome(PASSIVE_ASM, FAMILY_A);
    let positions = [
        Vec2::new(Fx::from_int(10), Fx::from_int(10)),
        Vec2::new(Fx::from_ratio(122, 10), Fx::from_int(10)),
        Vec2::new(Fx::from_ratio(144, 10), Fx::from_int(10)),
        Vec2::new(Fx::from_int(10), Fx::from_ratio(122, 10)),
    ];
    let mut sim = build(
        living_config(),
        &[&swarm, &swarm, &swarm, &stranger],
        &positions,
    );
    for _ in 0..190 {
        step_checked(&mut sim);
    }
    let threshold = sim.config().mechanics.kin_relatedness_threshold_q16;
    assert_eq!(sim.relatedness_q16(CellId(1), CellId(4)), Some(0));
    assert!(sim.counters().attaches > 0);
    assert!(!sim.bonds().is_empty());
    for bond in sim.bonds().bonds() {
        assert_ne!(bond.cell_a, CellId(4), "stranger must never be bonded");
        assert_ne!(bond.cell_b, CellId(4), "stranger must never be bonded");
        let relatedness = sim
            .relatedness_q16(bond.cell_a, bond.cell_b)
            .expect("bond endpoints live");
        assert!(
            relatedness >= threshold,
            "bond must join kin, got r={relatedness}"
        );
    }
    let stranger_cell = sim.cells().get(CellId(4)).expect("stranger alive");
    assert_eq!(stranger_cell.membrane_integrity_raw, Fx::ONE.raw());
    assert_eq!(stranger_cell.damage_raw, 0);
    assert!(sim.counters().births > 0, "g17 cluster should divide");
}

#[test]
fn mimic_family_a_exploits_green_beard_trust() {
    let hunter = assemble(G16_ASM).expect("g16 assembles");
    let mimic = assemble(G18_ASM).expect("g18 assembles");
    let mut sim = build(
        base_config(),
        &[&hunter, &mimic],
        &[pos(10, 10), pos(11, 10)],
    );

    // Both carry the identical KIN1 family A cassette.
    assert_eq!(sim.relatedness_q16(CellId(1), CellId(2)), Some(65_536));

    let mut hits = Vec::new();
    for _ in 0..2 {
        step_checked(&mut sim);
        for contact in &sim.tick_capture().contacts {
            hits.push((contact.source, contact.target, contact.damage_raw));
        }
    }
    assert!(!hits.is_empty(), "mimic must attack its kin-facing host");
    assert!(
        hits.iter()
            .all(|(source, target, damage)| *source == CellId(2)
                && *target == CellId(1)
                && *damage > 0),
        "only g18 may strike g16; g16 must spare family-A g18: {hits:?}"
    );
    assert!(sim.counters().punctures > 0);
    assert!(sim.counters().digests > 0);

    let mimic_cell = sim.cells().get(CellId(2)).expect("mimic alive");
    assert_eq!(mimic_cell.membrane_integrity_raw, Fx::ONE.raw());
    assert_eq!(mimic_cell.damage_raw, 0);
    // g16 was damaged by the mimic (or killed if both strikes landed).
    if let Some(cell) = sim.cells().get(CellId(1)) {
        assert!(
            cell.damage_raw > 0 || cell.membrane_integrity_raw < Fx::ONE.raw() || !cell.is_alive()
        );
    } // None: killed and removed
}

fn mixed_world(ruleset: Ruleset) -> Simulation {
    let g16 = assemble(G16_ASM).expect("g16");
    let g17 = assemble(G17_ASM).expect("g17");
    let g18 = assemble(G18_ASM).expect("g18");
    let passive_a = kin_genome(PASSIVE_ASM, FAMILY_A);
    let passive_b = kin_genome(PASSIVE_ASM, FAMILY_B);
    let mut config = base_config();
    config.ruleset = ruleset;
    build(
        config,
        &[&g16, &g17, &g18, &passive_a, &passive_b],
        &[
            pos(10, 10),
            pos(20, 10),
            pos(10, 20),
            pos(11, 10),
            pos(10, 11),
        ],
    )
}

#[test]
fn kin_reference_behavior_is_deterministic_and_balanced() {
    let mut first = mixed_world(Ruleset::Ecology);
    let mut second = mixed_world(Ruleset::Ecology);
    let mut hashes_a = Vec::new();
    let mut hashes_b = Vec::new();
    for _ in 0..4 {
        step_checked(&mut first);
        step_checked(&mut second);
        hashes_a.push(first.state_hash());
        hashes_b.push(second.state_hash());
        assert_eq!(hashes_a.last(), hashes_b.last());
    }
    assert_eq!(hashes_a, hashes_b);
    assert_eq!(first.state_hash(), second.state_hash());
}

#[test]
fn legacy_ruleset_keeps_kin_reference_contacts_inert() {
    let mut legacy_a = mixed_world(Ruleset::Legacy);
    let mut legacy_b = mixed_world(Ruleset::Legacy);
    let mut hashes_a = Vec::new();
    let mut hashes_b = Vec::new();
    for _ in 0..4 {
        step_checked(&mut legacy_a);
        step_checked(&mut legacy_b);
        hashes_a.push(legacy_a.state_hash());
        hashes_b.push(legacy_b.state_hash());
        assert!(
            legacy_a.tick_capture().contacts.is_empty(),
            "legacy ruleset must ignore contact attacks"
        );
        assert!(legacy_a.bonds().is_empty(), "legacy must form no bonds");
    }
    assert_eq!(hashes_a, hashes_b);
    assert_eq!(legacy_a.state_hash(), legacy_b.state_hash());
    assert!(legacy_a.bonds().is_empty());
    assert_eq!(legacy_a.counters().attaches, 0);
    assert_eq!(legacy_a.counters().punctures, 0);
    assert_eq!(legacy_a.counters().digests, 0);
    for id in 1..=5 {
        let cell = legacy_a
            .cells()
            .get(CellId(id))
            .unwrap_or_else(|| panic!("legacy cell {id} alive"));
        assert_eq!(cell.membrane_integrity_raw, Fx::ONE.raw());
        assert_eq!(cell.damage_raw, 0);
    }
}

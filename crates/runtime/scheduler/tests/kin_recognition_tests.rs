//! VIT-156: kin-aware SCAN slots and partner-selector flags.
#![allow(clippy::field_reassign_with_default)]

use vitagene_chemistry::ChemistryConfig;
use vitagene_core::{CellId, Fx, Tick, Vec2};
use vitagene_genome::{ScanChannel, assemble, format_q16};
use vitagene_scheduler::{
    DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16, HOST_WORLD_ID, Ruleset, SimConfig, Simulation,
};
use vitagene_world::{Boundary, WorldConfig};

const PASSIVE_A: &str = "GENE Alpha\n    HALT\nEND\n";
const PASSIVE_AB: &str = "GENE Alpha\n    HALT\nEND\nGENE Beta\n    HALT\nEND\n";
const PASSIVE_AC: &str = "GENE Alpha\n    HALT\nEND\nGENE Gamma\n    HALT\nEND\n";
const PASSIVE_C: &str = "GENE Gamma\n    HALT\nEND\n";
const PASSIVE_CD: &str = "GENE Gamma\n    HALT\nEND\nGENE Delta\n    HALT\nEND\n";

fn base_config() -> SimConfig {
    let mut config = SimConfig::default();
    config.initial_cells = 0;
    config.world = WorldConfig::new(8, 8, Fx::from_int(4)).with_chunk_size(8);
    config.light_uniform_raw = 0;
    config.nutrients_uniform_raw = 0;
    config.initial_fuel_raw_per_cell = 0;
    config.initial_detritus_raw_per_cell = 0;
    config.chemistry = ChemistryConfig::default();
    // Keep spawned cells at their exact test positions so rank/tie-break
    // expectations are not perturbed by contact forces.
    config.physics.contact_stiffness = Fx::ZERO;
    config.physics.contact_damping = Fx::ZERO;
    config
}

fn pos(x: i32, y: i32) -> Vec2 {
    Vec2::new(Fx::from_int(x), Fx::from_int(y))
}

fn build(config: SimConfig, genomes: &[&str], positions: &[Vec2]) -> Simulation {
    let decoded: Vec<_> = genomes
        .iter()
        .map(|source| assemble(source).expect("genome assembles"))
        .collect();
    let mut config = config;
    config.initial_cells = positions.len() as u32;
    Simulation::new_with_founders_at(config, &decoded, Some(positions)).expect("sim builds")
}

fn scan(sim: &Simulation, id: CellId, channel: ScanChannel) -> i32 {
    sim.sense_inputs(id)
        .expect("live cell sense")
        .scan_value(channel)
}

fn step(sim: &mut Simulation) {
    sim.step().expect("step succeeds");
    assert!(sim.audit().balanced);
}

fn selector(rank: u16, flags: u16) -> String {
    let raw = ((u32::from(rank)) << 16 | u32::from(flags)) as i32;
    format_q16(raw)
}

#[test]
fn kin_scan_slots_aggregate_kin_and_nonkin_neighbors() {
    let mut config = base_config();
    config.initial_cells = 4;
    config.world = WorldConfig::new(8, 8, Fx::from_int(4))
        .with_chunk_size(8)
        .with_boundary(Boundary::Walled);
    let sim = build(
        config,
        &[PASSIVE_AB, PASSIVE_AB, PASSIVE_CD, PASSIVE_AC],
        &[pos(2, 2), pos(4, 2), pos(5, 2), pos(2, 6)],
    );
    let source = CellId(1);
    let inputs = sim.sense_inputs(source).unwrap();
    assert_eq!(inputs.scan_value(ScanChannel::Kin), 65_536);
    assert_eq!(
        inputs.scan_value(ScanChannel::NearestDist),
        Fx::from_int(2).raw()
    );
    assert_eq!(inputs.scan_value(ScanChannel::NearestDir), 0);
    assert_eq!(inputs.scan_value(ScanChannel::KinMax), 65_536);
    assert_eq!(inputs.scan_value(ScanChannel::KinCount), 65_536);
    assert_eq!(
        inputs.scan_value(ScanChannel::KinNearestDist),
        Fx::from_int(2).raw()
    );
    assert_eq!(inputs.scan_value(ScanChannel::KinNearestDir), 0);
    assert_eq!(
        inputs.scan_value(ScanChannel::NonKinNearestDist),
        Fx::from_int(3).raw()
    );
    assert_eq!(inputs.scan_value(ScanChannel::NonKinNearestDir), 0);
    // (65536 + 0 + 21845) / 3 = 29127.
    assert_eq!(inputs.scan_value(ScanChannel::KinAvg), 29_127);
    assert_eq!(inputs.scan_value(ScanChannel::KinStrangerMin), 0);
}

#[test]
fn kin_threshold_changes_kin_slots_and_validates_range() {
    let mut config = base_config();
    config.mechanics.kin_relatedness_threshold_q16 = 16_384;
    config.world = WorldConfig::new(8, 8, Fx::from_int(4))
        .with_chunk_size(8)
        .with_boundary(Boundary::Walled);
    let sim = build(
        config,
        &[PASSIVE_AB, PASSIVE_AB, PASSIVE_CD, PASSIVE_AC],
        &[pos(2, 2), pos(4, 2), pos(5, 2), pos(2, 6)],
    );
    let source = CellId(1);
    // Clone (1.0) and related AC (0.333) are kin; unrelated CD is non-kin.
    assert_eq!(scan(&sim, source, ScanChannel::KinCount), 2 * 65_536);
    assert_eq!(
        scan(&sim, source, ScanChannel::NonKinNearestDist),
        Fx::from_int(3).raw()
    );
    assert_eq!(scan(&sim, source, ScanChannel::KinAvg), 29_127);
    assert_eq!(scan(&sim, source, ScanChannel::KinMax), 65_536);
    assert_eq!(scan(&sim, source, ScanChannel::KinStrangerMin), 0);

    let defaults = SimConfig::default();
    assert_eq!(
        defaults.mechanics.kin_relatedness_threshold_q16,
        DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16
    );
    for valid in [0, 32_768, 65_536] {
        let mut cfg = SimConfig::default();
        cfg.mechanics.kin_relatedness_threshold_q16 = valid;
        assert!(cfg.validate().is_ok(), "threshold {valid}");
    }
    for invalid in [-1, 65_537, i32::MAX] {
        let mut cfg = SimConfig::default();
        cfg.mechanics.kin_relatedness_threshold_q16 = invalid;
        assert!(cfg.validate().is_err(), "threshold {invalid}");
    }
}

#[test]
fn absent_neighbors_use_documented_sentinels_and_legacy_slots_stay_zero() {
    let config = base_config();
    let mut sim = build(
        config,
        &["GENE Probe\n    SCAN KIN_MAX -> R1\n    SCAN KIN_STRANGER_MIN -> R2\n    HALT\nEND\n"],
        &[pos(2, 2)],
    );
    let probe = CellId(1);
    let inputs = sim.sense_inputs(probe).unwrap();
    assert_eq!(inputs.scan_value(ScanChannel::Kin), 0);
    assert_eq!(inputs.scan_value(ScanChannel::NearestDist), 0);
    assert_eq!(inputs.scan_value(ScanChannel::NearestDir), 0);
    assert_eq!(inputs.scan_value(ScanChannel::KinMax), 0);
    assert_eq!(inputs.scan_value(ScanChannel::KinCount), 0);
    assert_eq!(inputs.scan_value(ScanChannel::KinNearestDist), 0);
    assert_eq!(inputs.scan_value(ScanChannel::KinNearestDir), 0);
    assert_eq!(inputs.scan_value(ScanChannel::NonKinNearestDist), 0);
    assert_eq!(inputs.scan_value(ScanChannel::NonKinNearestDir), 0);
    assert_eq!(inputs.scan_value(ScanChannel::KinAvg), 0);
    assert_eq!(inputs.scan_value(ScanChannel::KinStrangerMin), 65_536);
    step(&mut sim);
    step(&mut sim);
    let vm = sim.vm_state(probe).unwrap();
    assert_eq!(vm.faults, 0);
    assert_eq!(vm.register(1), 0);
    assert_eq!(vm.register(2), 65_536);

    // Legacy keeps all surface/kin scan slots zero, including the stranger
    // sentinel.
    let mut legacy = base_config();
    legacy.ruleset = Ruleset::Legacy;
    let sim = build(legacy, &[PASSIVE_AB, PASSIVE_AB], &[pos(2, 2), pos(4, 2)]);
    let inputs = sim.sense_inputs(CellId(1)).unwrap();
    for channel in [
        ScanChannel::Kin,
        ScanChannel::NearestDist,
        ScanChannel::NearestDir,
        ScanChannel::KinMax,
        ScanChannel::KinCount,
        ScanChannel::KinNearestDist,
        ScanChannel::KinNearestDir,
        ScanChannel::NonKinNearestDist,
        ScanChannel::NonKinNearestDir,
        ScanChannel::KinAvg,
        ScanChannel::KinStrangerMin,
    ] {
        assert_eq!(
            inputs.scan_value(channel),
            0,
            "legacy surface/kin scan {:?} must stay zero",
            channel
        );
    }
}

#[test]
fn kin_scan_ties_resolve_by_distance_then_cell_id_deterministically() {
    let config = base_config();
    let build_tie = || {
        let sim = build(
            config.clone(),
            &[PASSIVE_AB, PASSIVE_AB, PASSIVE_AB, PASSIVE_CD, PASSIVE_CD],
            &[
                pos(10, 10),
                pos(8, 10),
                pos(12, 10),
                pos(10, 8),
                pos(10, 12),
            ],
        );
        let source = CellId(1);
        sim.sense_inputs(source).unwrap()
    };
    let a = build_tie();
    let b = build_tie();
    for channel in [
        ScanChannel::KinMax,
        ScanChannel::KinCount,
        ScanChannel::KinNearestDist,
        ScanChannel::KinNearestDir,
        ScanChannel::NonKinNearestDist,
        ScanChannel::NonKinNearestDir,
        ScanChannel::KinAvg,
        ScanChannel::KinStrangerMin,
    ] {
        assert_eq!(a.scan_value(channel), b.scan_value(channel));
    }
    // West kin id 2 and east kin id 3 tie at distance 2; lower CellId wins
    // (west = direction index 8 -> 8 * 4096).
    assert_eq!(a.scan_value(ScanChannel::KinNearestDir), 8 * 4096);
    assert_eq!(
        a.scan_value(ScanChannel::KinNearestDist),
        Fx::from_int(2).raw()
    );
    // North non-kin id 4 and south non-kin id 5 tie; lower CellId wins
    // (north = -Y -> direction index 12).
    assert_eq!(a.scan_value(ScanChannel::NonKinNearestDir), 12 * 4096);
    assert_eq!(
        a.scan_value(ScanChannel::NonKinNearestDist),
        Fx::from_int(2).raw()
    );
    assert_eq!(a.scan_value(ScanChannel::KinCount), 2 * 65_536);
    assert_eq!(a.scan_value(ScanChannel::KinAvg), 32_768);
    assert_eq!(a.scan_value(ScanChannel::KinStrangerMin), 0);
}

fn attacker_genome(instruction: &str) -> String {
    // Marker sets come from active gene names; `Alpha` matches `PASSIVE_A`.
    format!("GENE Alpha\n    {instruction}\n    HALT\nEND\n")
}

fn run_contacts(genomes: &[&str], positions: &[Vec2], ticks: u64) -> (Simulation, Vec<CellId>) {
    let config = base_config();
    let mut sim = build(config, genomes, positions);
    let mut targets = Vec::new();
    for _ in 0..ticks {
        step(&mut sim);
        for contact in &sim.tick_capture().contacts {
            if contact.source == CellId(1) {
                targets.push(contact.target);
            }
        }
    }
    (sim, targets)
}

#[test]
fn partner_selector_modes_filter_crowd_candidates() {
    // id 1 hunter {Alpha}; id 2 non-kin earlier CellId; id 3 kin clone.
    // All distances equal 1.0 so distance ordering alone prefers id 2.
    let source = attacker_genome(&format!("PUNCTURE {}", selector(0, 0)));
    let (sim, targets) = run_contacts(
        &[&source, PASSIVE_C, PASSIVE_A],
        &[pos(2, 2), pos(1, 2), pos(3, 2)],
        2,
    );
    assert!(!targets.is_empty());
    assert!(!targets.is_empty());
    assert!(
        targets.iter().all(|&id| id == CellId(2)),
        "targets: {targets:?}"
    );
    assert_eq!(sim.counters().punctures, targets.len() as u64);
    assert_eq!(
        sim.cells().get(CellId(3)).unwrap().membrane_integrity_raw,
        Fx::ONE.raw()
    );

    // KinOnly (flags=1): skip the closer/lower-id non-kin and hit the clone.
    let source = attacker_genome(&format!("PUNCTURE {}", selector(0, 1)));
    let (_sim, targets) = run_contacts(
        &[&source, PASSIVE_C, PASSIVE_A],
        &[pos(2, 2), pos(1, 2), pos(3, 2)],
        2,
    );
    assert!(!targets.is_empty());
    assert!(targets.iter().all(|&id| id == CellId(3)));

    // NonKinOnly (flags=2): hit the non-kin even when the kin clone is closer
    // in CellId order.
    let source = attacker_genome(&format!("PUNCTURE {}", selector(0, 2)));
    let (_sim, targets) = run_contacts(
        &[&source, PASSIVE_A, PASSIVE_A, PASSIVE_C],
        &[pos(2, 2), pos(3, 2), pos(1, 2), pos(2, 3)],
        2,
    );
    assert!(!targets.is_empty());
    assert!(targets.iter().all(|&id| id == CellId(4)));

    // ClosestKin (flags=3): nearest kin, same target as KinOnly rank 0.
    let source = attacker_genome(&format!("PUNCTURE {}", selector(0, 3)));
    let (_sim, targets) = run_contacts(
        &[&source, PASSIVE_C, PASSIVE_A, PASSIVE_A],
        &[pos(2, 2), pos(1, 2), pos(2, 3), pos(3, 2)],
        2,
    );
    assert!(!targets.is_empty());
    // Kin at (3,2) and (2,3) are both distance 1; id 3 is the lower CellId.
    assert!(targets.iter().all(|&id| id == CellId(3)));

    // MostDifferent (flags=4): minimal relatedness; equal-r strangers tie-break
    // by (distance, CellId).
    let source = attacker_genome(&format!("PUNCTURE {}", selector(0, 4)));
    let (_sim, targets) = run_contacts(
        &[&source, PASSIVE_A, PASSIVE_C, PASSIVE_CD, PASSIVE_AC],
        &[pos(2, 2), pos(3, 2), pos(2, 3), pos(2, 1), pos(1, 2)],
        2,
    );
    assert!(!targets.is_empty());
    assert!(targets.iter().all(|&id| id == CellId(3)));
}

#[test]
fn legacy_rank_selector_and_invalid_flags() {
    // flags=0 rank=1 (selector raw 65536 = Q16.16 1.0) selects the second
    // nearest candidate, preserving the old rank encoding.
    let source = attacker_genome("PUNCTURE 1");
    let (_sim, targets) = run_contacts(
        &[&source, PASSIVE_A, PASSIVE_A],
        &[pos(2, 2), pos(3, 2), pos(1, 2)],
        2,
    );
    assert!(!targets.is_empty());
    assert!(targets.iter().all(|&id| id == CellId(3)));

    for invalid in [
        selector(0, 8),      // reserved bit [3] set
        selector(1, 0x8000), // reserved high flag bit set
        selector(0, 5),      // unknown mode > 4
        format_q16(-1),      // negative selector
    ] {
        let source = attacker_genome(&format!("PUNCTURE {invalid}"));
        let (sim, targets) = run_contacts(
            &[&source, PASSIVE_A, PASSIVE_A],
            &[pos(2, 2), pos(3, 2), pos(1, 2)],
            2,
        );
        assert!(targets.is_empty(), "selector {invalid} must be rejected");
        assert_eq!(sim.counters().punctures, 0);
        assert!(sim.counters().action_rejected > 0);
        assert!(sim.counters().vm_faults == 0);
    }
}

#[test]
fn kin_only_attach_builds_bonds_only_with_kin() {
    let attacher = format!("GENE Alpha\n    ATTACH {}\n    HALT\nEND\n", selector(0, 1));
    let mut sim = build(
        base_config(),
        &[&attacher, PASSIVE_C, &attacher],
        &[pos(2, 2), pos(3, 2), pos(2, 3)],
    );
    for _ in 0..4 {
        step(&mut sim);
    }
    assert!(sim.bonds().has_bond(CellId(1), CellId(3)));
    assert!(!sim.bonds().has_bond(CellId(1), CellId(2)));
    assert_eq!(sim.bonds().len(), 1);
    assert_eq!(sim.counters().attaches, 1);
}

#[test]
fn incompatible_pending_attach_preserves_an_unrelated_mutual_pair_in_either_id_order() {
    let applicant = "\
GENE Alpha WHEN AGE < 3
    ATTACH R0
    HALT
END
GENE Switch WHEN AGE >= 3
    SILENCE Alpha
    HALT
END
";
    let partner = "GENE Alpha WHEN AGE >= 3\n    ATTACH R0\n    HALT\nEND\n";
    let left = Vec2::new(Fx::from_ratio(7, 4), Fx::from_int(2));
    let middle = pos(4, 2);
    let right = pos(6, 2);
    // A is 2.25 from B. B and C are each other's nearest neighbors at 2.
    // Vary only the IDs, so the stale request is checked first or last.
    for (a, c, genomes, positions) in [
        (
            CellId(1),
            CellId(3),
            [applicant, partner, partner],
            [left, middle, right],
        ),
        (
            CellId(3),
            CellId(1),
            [partner, partner, applicant],
            [right, middle, left],
        ),
    ] {
        let b = CellId(2);
        let mut config = base_config();
        config.ruleset = Ruleset::EcologyV3;
        config.mechanics.surface_compatibility_enabled = true;
        let mut sim = build(config, &genomes, &positions);

        // Tick 2: {Alpha, Switch} and {Alpha} meet the 0.5 threshold.
        step(&mut sim);
        step(&mut sim);
        assert_eq!(sim.relatedness_q16(a, b), Some(32_768));
        assert_eq!(sim.counters().attach_requests, 1);
        assert!(sim.reservation_ledger().contains_key(
            &vitagene_scheduler::ReservationKey::Attachment {
                source: a,
                target: b,
            }
        ));

        // Tick 4: A silences Alpha while its original request is still in
        // the two-tick window. Only A -> B should be rejected.
        step(&mut sim);
        step(&mut sim);
        assert_eq!(sim.relatedness_q16(a, b), Some(0));
        assert_eq!(sim.relatedness_q16(b, c), Some(65_536));
        assert_eq!(sim.counters().attach_requests, 3);
        let denied = &sim.tick_capture().compatibility_rejections;
        assert_eq!(denied.len(), 1);
        assert_eq!((denied[0].source, denied[0].target), (a, b));
        assert!(
            sim.bonds().has_bond(b, c),
            "A={a} must not cancel {b} <-> {c}"
        );
        let ledger = sim.reservation_ledger();
        assert!(ledger.is_empty());
        assert_eq!(ledger.released_count(), 1);
        assert_eq!(ledger.settled_count(), 2);
    }
}

#[test]
fn exchange_kin_and_nonkin_filters_stage_expected_donor() {
    let kin_exchange = format!(
        "GENE Alpha\n    EXCHANGE {}\n    HALT\nEND\n",
        selector(0, 1)
    );
    let mut sim = build(
        base_config(),
        &[&kin_exchange, PASSIVE_C, PASSIVE_A],
        &[pos(2, 2), pos(3, 2), pos(2, 3)],
    );
    let kin_genome = sim.cells().get(CellId(3)).unwrap().genome;
    let nonkin_genome = sim.cells().get(CellId(2)).unwrap().genome;
    for _ in 0..2 {
        step(&mut sim);
    }
    assert_eq!(sim.counters().hgt_exchanges, 1);
    assert_eq!(sim.pending_hgt_genome(CellId(1)), Some(kin_genome));
    assert_ne!(kin_genome, nonkin_genome);

    let nonkin_exchange = format!(
        "GENE Alpha\n    EXCHANGE {}\n    HALT\nEND\n",
        selector(0, 2)
    );
    let mut sim = build(
        base_config(),
        &[&nonkin_exchange, PASSIVE_C, PASSIVE_A],
        &[pos(2, 2), pos(3, 2), pos(2, 3)],
    );
    let kin_genome = sim.cells().get(CellId(3)).unwrap().genome;
    let nonkin_genome = sim.cells().get(CellId(2)).unwrap().genome;
    for _ in 0..2 {
        step(&mut sim);
    }
    assert_eq!(sim.counters().hgt_exchanges, 1);
    assert_eq!(sim.pending_hgt_genome(CellId(1)), Some(nonkin_genome));
    assert_ne!(kin_genome, nonkin_genome);
}

#[test]
fn threshold_config_changes_state_hash_deterministically_and_default_roundtrips() {
    let run = |threshold: i32| {
        let mut config = base_config();
        config.mechanics.kin_relatedness_threshold_q16 = threshold;
        let source = "GENE Alpha\n    SCAN KIN_COUNT -> R1\n    HALT\nEND\n".to_string();
        let mut sim = build(config, &[&source, PASSIVE_AC], &[pos(2, 2), pos(4, 2)]);
        step(&mut sim);
        step(&mut sim);
        sim
    };
    let default_a = run(DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16);
    let default_b = run(DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16);
    assert_eq!(default_a.state_hash(), default_b.state_hash());
    let lowered_a = run(16_384);
    let lowered_b = run(16_384);
    assert_eq!(lowered_a.state_hash(), lowered_b.state_hash());
    assert_ne!(default_a.state_hash(), lowered_a.state_hash());
    let snapshot = default_a.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_hash(), default_a.state_hash());
    // Parallel worker execution sees the same threshold-sensitive inputs.
    let mut parallel = run(DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16);
    let serial_hash = parallel.state_hash();
    parallel.set_workers(2).unwrap();
    step(&mut parallel);
    let mut serial_continue = run(DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16);
    step(&mut serial_continue);
    assert_eq!(parallel.state_hash(), serial_continue.state_hash());
    assert_ne!(serial_hash, parallel.state_hash());
}

#[test]
fn live_inputs_match_vm_kin_channels_for_identical_neighbors() {
    let source = "GENE Probe\n    SCAN KIN -> R0\n    SENSE KIN -> R1\nEND\n";
    let mut sim = Simulation::from_asm(
        SimConfig {
            initial_cells: 2,
            ..SimConfig::default()
        },
        source,
    )
    .unwrap();
    let id = sim.cells().iter().next().unwrap().id;
    let inputs = sim.sense_inputs(id).unwrap();
    let expected = [
        inputs.scan_value(ScanChannel::Kin),
        inputs.channel_value(vitagene_genome::Channel::Kin),
    ];
    assert_eq!(expected, [Fx::ONE_RAW; 2]);
    sim.run_ticks(2).unwrap();
    assert_eq!(&sim.vm_state(id).unwrap().registers[..2], &expected);
    assert!(sim.audit().balanced);
}

#[test]
fn large_population_sense_smoke_is_local_and_deterministic() {
    // 50x50 = 2500 cells in one pass each exercises the local index path
    // without relying on a global scan.
    let mut config = base_config();
    config.world = WorldConfig::new(64, 64, Fx::from_int(1)).with_chunk_size(16);
    let mut positions = Vec::with_capacity(2500);
    for row in 0..50 {
        for col in 0..50 {
            positions.push(pos(2 + col, 2 + row));
        }
    }
    let sim = build(config, &[PASSIVE_AB], &positions);
    let first = sim.cells().iter().next().unwrap().id;
    let cell = sim.cells().get(first).unwrap();
    let a = sim.sense_inputs(first).unwrap();
    let b = sim.sense_inputs(first).unwrap();
    for channel in ScanChannel::ALL {
        assert_eq!(a.scan_value(channel), b.scan_value(channel));
    }
    assert!(a.scan_value(ScanChannel::KinNearestDist) > 0);
    assert_eq!(a.scan_value(ScanChannel::NonKinNearestDist), 0);
    assert_eq!(a.scan_value(ScanChannel::KinStrangerMin), Fx::ONE_RAW);
    let fields = vitagene_scheduler::build_field_inputs(sim.world(), cell, Tick::ZERO);
    assert_eq!(
        fields.scan_value(ScanChannel::NearestDist),
        a.scan_value(ScanChannel::NearestDist)
    );
    assert_eq!(fields.scan_value(ScanChannel::NonKinNearestDist), 0);
}

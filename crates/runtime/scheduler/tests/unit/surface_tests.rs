//! VIT-109 surface identity, kin/nearest sensors and marker compatibility.
#![allow(clippy::field_reassign_with_default)]
use super::*;
use vitagene_chemistry::ChemistryConfig;
use vitagene_core::{CellId, Fx, GenomeId, Vec2};
use vitagene_genevm::Epigenome;
use vitagene_genome::{ScanChannel, assemble};
use vitagene_world::{Boundary, WorldConfig};
const PASSIVE_AB: &str = "GENE Alpha\n    HALT\nEND\nGENE Beta\n    HALT\nEND\n";
const PASSIVE_A: &str = "GENE Alpha\n    HALT\nEND\n";
const PASSIVE_CD: &str = "GENE Gamma\n    HALT\nEND\nGENE Delta\n    HALT\nEND\n";
const PASSIVE_AC: &str = "GENE Alpha\n    HALT\nEND\nGENE Gamma\n    HALT\nEND\n";
const PASSIVE_C: &str = "GENE Gamma\n    HALT\nEND\n";
const SCAN_KIN_ASM: &str = "GENE Alpha\n    SCAN KIN -> R1\n    HALT\nEND\n";
const SILENCE_B_ASM: &str =
    "GENE Alpha\n    HALT\nEND\nGENE Beta\n    SILENCE Beta\n    HALT\nEND\n";
const JOIN_A: &str = "GENE Alpha\n    ATTACH R0\n    HALT\nEND\n";
const JOIN_B: &str = "GENE Gamma\n    ATTACH R0\n    HALT\nEND\n";
const EXCHANGE_A: &str = "GENE Alpha\n    EXCHANGE R0\n    HALT\nEND\n";
const PUNCTURE_A: &str = "GENE Alpha\n    PUNCTURE R0\n    HALT\nEND\n";
const DIGEST_A: &str = "GENE Alpha\n    LOAD R1, #1\n    DIGEST R0, R1\n    HALT\nEND\n";
fn base_config() -> SimConfig {
    let mut config = SimConfig::default();
    config.initial_cells = 0;
    config.world = WorldConfig::new(8, 8, Fx::from_int(4)).with_chunk_size(8);
    config.light_uniform_raw = 0;
    config.nutrients_uniform_raw = 0;
    config.initial_fuel_raw_per_cell = 0;
    config.initial_detritus_raw_per_cell = 0;
    config.chemistry = ChemistryConfig::default();
    config
}
fn intern_asm(sim: &mut Simulation, asm: &str) -> GenomeId {
    let genome = assemble(asm).expect("asm assembles");
    sim.genomes.intern_genome(&genome).expect("intern")
}
fn spawn_two(
    config: SimConfig,
    asm1: &str,
    asm2: &str,
    p1: Vec2,
    p2: Vec2,
) -> (Simulation, CellId, CellId) {
    let mut sim = Simulation::from_asm(config, asm1).expect("sim builds");
    let g1 = sim.genomes.iter().next().expect("founder").0;
    let id1 = sim.spawn_cell_at(g1, p1).expect("spawn c1");
    let g2 = intern_asm(&mut sim, asm2);
    let id2 = sim.spawn_cell_at(g2, p2).expect("spawn c2");
    (sim, id1, id2)
}
fn step_checked(sim: &mut Simulation) {
    sim.step().unwrap();
    let audit = sim.audit();
    assert!(
        audit.balanced,
        "unbalanced at tick {}: {audit:?}",
        sim.tick()
    );
}
fn pos(x: i32, y: i32) -> Vec2 {
    Vec2::new(Fx::from_int(x), Fx::from_int(y))
}
fn config_clone_no_neighbor() -> SimConfig {
    let mut config = base_config();
    config.world = WorldConfig::new(8, 8, Fx::from_int(4))
        .with_chunk_size(8)
        .with_boundary(Boundary::Walled);
    config
}
#[test]
fn marker_similarity_self_clone_related_unrelated_is_deterministic_q16() {
    let a = assemble(PASSIVE_AB).unwrap();
    let clone = assemble(PASSIVE_AB).unwrap();
    let related = assemble(PASSIVE_AC).unwrap();
    let unrelated = assemble(PASSIVE_CD).unwrap();
    let empty = assemble(PASSIVE_A).unwrap();
    let mask_all = Epigenome::new(a.genes.len());
    let mark_a = SurfaceMarkers::from_genome(&a, &mask_all);
    let mark_clone = SurfaceMarkers::from_genome(&clone, &mask_all);
    let mark_related = SurfaceMarkers::from_genome(&related, &mask_all);
    let mark_unrelated = SurfaceMarkers::from_genome(&unrelated, &mask_all);
    assert_eq!(mark_a.len(), 2);
    assert_eq!(mark_a.similarity_q16(&mark_a), 65_536);
    assert_eq!(mark_a.similarity_q16(&mark_clone), 65_536);
    // Shared Alpha, union {Alpha,Beta,Gamma}: floor(65536 / 3) = 21845.
    assert_eq!(mark_a.similarity_q16(&mark_related), 21_845);
    assert_eq!(mark_a.similarity_q16(&mark_unrelated), 0);
    assert_eq!(mark_unrelated.similarity_q16(&mark_a), 0);
    assert_eq!(mark_a.identity_hash(), mark_clone.identity_hash());
    assert_ne!(mark_a.identity_hash(), mark_related.identity_hash());
    // Empty set is an explicit identity; identical empty masks compare 1.0.
    let mut empty_mask = Epigenome::new(empty.genes.len());
    for index in 0..empty_mask.active.len() {
        empty_mask.set_active(index, false);
    }
    let mark_empty = SurfaceMarkers::from_genome(&empty, &empty_mask);
    assert!(mark_empty.is_empty());
    assert_eq!(mark_empty.similarity_q16(&mark_empty), 65_536);
    // Repeatable across runs.
    for _ in 0..4 {
        let again = SurfaceMarkers::from_genome(&a, &mask_all);
        assert_eq!(again.similarity_q16(&mark_related), 21_845);
        assert_eq!(again.identity_hash(), mark_a.identity_hash());
    }
}
#[test]
fn markers_follow_epigenome_and_genome_inheritance() {
    let genome = assemble(PASSIVE_AB).unwrap();
    let all = SurfaceMarkers::from_genome(&genome, &Epigenome::new(genome.genes.len()));
    let mut silenced = Epigenome::new(genome.genes.len());
    silenced.set_active(1, false);
    let changed = SurfaceMarkers::from_genome(&genome, &silenced);
    assert_eq!(all.len(), 2);
    assert_eq!(changed.len(), 1);
    assert_ne!(all.identity_hash(), changed.identity_hash());
    assert_eq!(all.similarity_q16(&changed), 32_768);
    // A real VM tick applies SILENCE and changes the cell's surface set.
    let (mut sim, id1, id2) = spawn_two(
        base_config(),
        SILENCE_B_ASM,
        SILENCE_B_ASM,
        pos(2, 2),
        pos(3, 2),
    );
    let before1 = sim.surface_markers(id1).unwrap();
    let before2 = sim.surface_markers(id2).unwrap();
    assert_eq!(before1.len(), 2);
    assert_eq!(before1, before2);
    step_checked(&mut sim);
    step_checked(&mut sim);
    let after1 = sim.surface_markers(id1).unwrap();
    let after2 = sim.surface_markers(id2).unwrap();
    assert_eq!(after1.len(), 1);
    assert_eq!(after1, after2);
    assert_ne!(before1, after1);
    assert_eq!(sim.surface_similarity_q16(id1, id2), Some(65_536));
}
#[test]
fn scan_kin_and_channel_kin_report_nearest_marker_similarity_q16() {
    let config = base_config();
    // Clone pair: both share marker Alpha -> 1.0.
    let mut sim = Simulation::from_asm(config.clone(), SCAN_KIN_ASM).unwrap();
    let g1 = sim.genomes.iter().next().unwrap().0;
    let id1 = sim.spawn_cell_at(g1, pos(2, 2)).unwrap();
    let id2 = sim.spawn_cell_at(g1, pos(4, 2)).unwrap();
    let inputs = sim.sense_inputs(id1).unwrap();
    assert_eq!(inputs.scan_value(ScanChannel::Kin), 65_536);
    assert_eq!(inputs.channel_value(vitagene_genome::Channel::Kin), 65_536);
    assert_eq!(
        inputs.scan_value(ScanChannel::NearestDist),
        Fx::from_int(2).raw()
    );
    assert_eq!(inputs.scan_value(ScanChannel::NearestDir), 0);
    // Actual SCAN executes through GeneVM and reads the same Q16.16 value.
    step_checked(&mut sim);
    step_checked(&mut sim);
    let id2_vm = sim.vm_state(id2).unwrap();
    assert_eq!(id2_vm.register(1), 65_536);
    let id1_vm = sim.vm_state(id1).unwrap();
    assert_eq!(id1_vm.register(1), 65_536);
    // Unrelated marker sets: source Alpha, target Gamma -> 0.
    let (mut unrelated, src, _tgt) =
        spawn_two(base_config(), SCAN_KIN_ASM, PASSIVE_C, pos(2, 2), pos(4, 2));
    let inputs = unrelated.sense_inputs(src).unwrap();
    assert_eq!(inputs.scan_value(ScanChannel::Kin), 0);
    assert_eq!(inputs.channel_value(vitagene_genome::Channel::Kin), 0);
    step_checked(&mut unrelated);
    step_checked(&mut unrelated);
    assert_eq!(unrelated.vm_state(src).unwrap().register(1), 0);
    // Related marker set: Alpha vs {Alpha,Gamma} -> 1/2 = 32768.
    let (related, src, _tgt) = spawn_two(
        base_config(),
        SCAN_KIN_ASM,
        PASSIVE_AC,
        pos(2, 2),
        pos(4, 2),
    );
    let inputs = related.sense_inputs(src).unwrap();
    assert_eq!(inputs.scan_value(ScanChannel::Kin), 32_768);
}
#[test]
fn nearest_scan_handles_torus_walled_ties_and_absent_neighbors() {
    // Toroidal wrap: west neighbor at x=31 is distance 2 west of x=1.
    let mut torus = Simulation::from_asm(
        SimConfig {
            initial_cells: 0,
            ..SimConfig::default()
        },
        PASSIVE_A,
    )
    .unwrap();
    let genome = torus.genomes.iter().next().unwrap().0;
    let first = torus
        .spawn_cell_at(genome, Vec2::new(Fx::ONE, Fx::ONE))
        .unwrap();
    let no_neighbor = torus.sense_inputs(first).unwrap();
    assert_eq!(no_neighbor.scan_value(ScanChannel::NearestDist), 0);
    assert_eq!(no_neighbor.scan_value(ScanChannel::NearestDir), 0);
    assert_eq!(no_neighbor.scan_value(ScanChannel::Kin), 0);
    // Executing SCAN instructions with no neighbor reads zero without faults.
    let mut scan_sim = Simulation::from_asm(
        config_clone_no_neighbor(),
        "GENE Probe\n    SCAN NEAREST_DIST -> R1\n    SCAN NEAREST_DIR -> R2\n    SCAN KIN -> R3\n    HALT\nEND\n",
    )
    .unwrap();
    let probe_genome = scan_sim.genomes.iter().next().unwrap().0;
    let probe = scan_sim
        .spawn_cell_at(probe_genome, Vec2::new(Fx::ONE, Fx::ONE))
        .unwrap();
    step_checked(&mut scan_sim);
    step_checked(&mut scan_sim);
    let probe_vm = scan_sim.vm_state(probe).unwrap();
    assert_eq!(probe_vm.faults, 0);
    assert_eq!(probe_vm.register(1), 0);
    assert_eq!(probe_vm.register(2), 0);
    assert_eq!(probe_vm.register(3), 0);
    let wrapped = torus
        .spawn_cell_at(genome, Vec2::new(Fx::from_int(31), Fx::ONE))
        .unwrap();
    let wrapped_inputs = torus.sense_inputs(first).unwrap();
    assert_eq!(
        wrapped_inputs.scan_value(ScanChannel::NearestDist),
        Fx::from_int(2).raw()
    );
    assert_eq!(
        wrapped_inputs.scan_value(ScanChannel::NearestDir),
        Fx::HALF.raw()
    );
    // Exact distance tie resolves by lower CellId: the wrapped id 1 wins over
    // the east id 2 even before the east cell is added.
    let east = torus
        .spawn_cell_at(genome, Vec2::new(Fx::from_int(3), Fx::ONE))
        .unwrap();
    assert!(wrapped != east);
    let tie_inputs = torus.sense_inputs(first).unwrap();
    assert_eq!(
        tie_inputs.scan_value(ScanChannel::NearestDist),
        Fx::from_int(2).raw()
    );
    assert_eq!(
        tie_inputs.scan_value(ScanChannel::NearestDir),
        Fx::HALF.raw()
    );
    // Walled world: the far x=31 cell does not wrap; the nearest is east at x=3.
    let mut walled_config = base_config();
    walled_config.world = WorldConfig::new(8, 8, Fx::from_int(4))
        .with_chunk_size(8)
        .with_boundary(Boundary::Walled);
    let (walled, id_a, id_b) = spawn_two(
        walled_config,
        PASSIVE_A,
        PASSIVE_A,
        Vec2::new(Fx::ONE, Fx::ONE),
        Vec2::new(Fx::from_int(3), Fx::ONE),
    );
    let inputs = walled.sense_inputs(id_a).unwrap();
    assert_eq!(
        inputs.scan_value(ScanChannel::NearestDist),
        Fx::from_int(2).raw()
    );
    assert_eq!(inputs.scan_value(ScanChannel::NearestDir), 0);
    assert_eq!(inputs.scan_value(ScanChannel::Kin), 65_536);
    assert!(walled.cells().get(id_b).is_some());
    // Direction convention matches MOVE headings on all four cardinals.
    let mut dir_config = base_config();
    dir_config.initial_cells = 0;
    let mut sim = Simulation::from_asm(dir_config, PASSIVE_A).unwrap();
    let genome = sim.genomes.iter().next().unwrap().0;
    let origin = sim.spawn_cell_at(genome, pos(10, 10)).unwrap();
    let west = sim.spawn_cell_at(genome, pos(6, 10)).unwrap();
    assert!(west != origin);
    let inputs = sim.sense_inputs(origin).unwrap();
    assert_eq!(inputs.scan_value(ScanChannel::NearestDir), 8 * 4096); // -X
    let mut sim2 = Simulation::from_asm(
        SimConfig {
            initial_cells: 0,
            ..SimConfig::default()
        },
        PASSIVE_A,
    )
    .unwrap();
    let genome = sim2.genomes.iter().next().unwrap().0;
    let origin = sim2.spawn_cell_at(genome, pos(10, 10)).unwrap();
    sim2.spawn_cell_at(genome, pos(10, 6)).unwrap();
    assert_eq!(
        sim2.sense_inputs(origin)
            .unwrap()
            .scan_value(ScanChannel::NearestDir),
        12 * 4096 // -Y
    );
}
#[test]
fn attach_compatibility_allow_deny_and_disabled_v1_behavior() {
    // Compatible clones: both markers {Alpha} -> ATTACH forms a bond.
    let (mut sim, _a, _b) = spawn_two(base_config(), JOIN_A, JOIN_A, pos(2, 2), pos(4, 2));
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(sim.bonds().len(), 1);
    assert_eq!(sim.counters().attaches, 1);
    assert_eq!(sim.counters().attach_surface_rejections, 0);
    // Incompatible {Alpha} vs {Gamma} rejected when compatibility enabled.
    let mut config = base_config();
    config.mechanics.surface_compatibility_enabled = true;
    let (mut denied, _a, _b) = spawn_two(config.clone(), JOIN_A, JOIN_B, pos(2, 2), pos(4, 2));
    step_checked(&mut denied);
    step_checked(&mut denied);
    assert_eq!(denied.bonds().len(), 0);
    assert_eq!(denied.counters().attaches, 0);
    assert_eq!(denied.counters().attach_surface_rejections, 2);
    assert_eq!(denied.counters().surface_compatibility_rejections, 2);
    assert!(!denied.tick_capture().compatibility_rejections.is_empty());
    assert!(
        denied
            .tick_capture()
            .compatibility_rejections
            .iter()
            .all(|event| event.action == CompatibilityAction::Attach)
    );
    // Disabled compatibility preserves v1: mismatched markers still attach.
    let (mut legacy, _a, _b) = spawn_two(base_config(), JOIN_A, JOIN_B, pos(2, 2), pos(4, 2));
    step_checked(&mut legacy);
    step_checked(&mut legacy);
    assert_eq!(legacy.bonds().len(), 1);
    assert_eq!(legacy.counters().attach_surface_rejections, 0);
}
#[test]
fn exchange_compatibility_allow_deny_and_disabled_v1_behavior() {
    let mut config = base_config();
    config.mechanics.surface_compatibility_enabled = true;
    // Source {Alpha}, target {Alpha,Beta}: Jaccard 1/2 = 0.5 passes default.
    let (mut allowed, source, _target) =
        spawn_two(config.clone(), EXCHANGE_A, PASSIVE_AB, pos(2, 2), pos(3, 2));
    step_checked(&mut allowed);
    step_checked(&mut allowed);
    assert_eq!(allowed.counters().hgt_exchanges, 1);
    assert!(allowed.pending_hgt_genome(source).is_some());
    assert_eq!(allowed.counters().exchange_surface_rejections, 0);
    // Source {Alpha}, target {Gamma,Delta}: 0 rejects before cost/staging.
    let (mut denied, source, _target) =
        spawn_two(config.clone(), EXCHANGE_A, PASSIVE_CD, pos(2, 2), pos(3, 2));
    step_checked(&mut denied);
    step_checked(&mut denied);
    assert_eq!(denied.counters().hgt_exchanges, 0);
    assert_eq!(denied.counters().hgt_rejections, 1);
    assert_eq!(denied.counters().exchange_surface_rejections, 1);
    assert_eq!(denied.counters().surface_compatibility_rejections, 1);
    assert!(denied.pending_hgt_genome(source).is_none());
    // Disabled compatibility preserves v1 acceptance.
    let (mut legacy, source, _target) =
        spawn_two(base_config(), EXCHANGE_A, PASSIVE_CD, pos(2, 2), pos(3, 2));
    step_checked(&mut legacy);
    step_checked(&mut legacy);
    assert_eq!(legacy.counters().hgt_exchanges, 1);
    assert!(legacy.pending_hgt_genome(source).is_some());
    assert_eq!(legacy.counters().exchange_surface_rejections, 0);
}
#[test]
fn puncture_and_digest_compatibility_immune_allow_deny_and_disabled_v1() {
    let mut config = base_config();
    config.mechanics.surface_compatibility_enabled = true;
    // Compatible puncture: {Alpha} vs {Alpha,Beta} = 0.5 passes threshold 0.5.
    let (mut allowed, _attacker, target) =
        spawn_two(config.clone(), PUNCTURE_A, PASSIVE_AB, pos(2, 2), pos(3, 2));
    step_checked(&mut allowed);
    step_checked(&mut allowed);
    assert_eq!(allowed.counters().punctures, 1);
    assert_eq!(allowed.counters().immune_rejections, 0);
    assert_eq!(
        allowed.cells().get(target).unwrap().membrane_integrity_raw,
        Fx::from_int(1).raw() / 2
    );
    // Incompatible puncture: immune rejection before damage or cost.
    let (mut denied, _attacker, target) =
        spawn_two(config.clone(), PUNCTURE_A, PASSIVE_CD, pos(2, 2), pos(3, 2));
    step_checked(&mut denied);
    step_checked(&mut denied);
    assert_eq!(denied.counters().punctures, 0);
    assert_eq!(denied.counters().immune_rejections, 1);
    assert_eq!(denied.counters().surface_compatibility_rejections, 1);
    assert_eq!(denied.cells().get(target).unwrap().damage_raw, 0);
    assert!(
        denied
            .tick_capture()
            .compatibility_rejections
            .iter()
            .any(|event| event.action == CompatibilityAction::Puncture)
    );
    // Compatible digest passes; incompatible digest is an immune rejection.
    let (mut digest_ok, _attacker, _target) =
        spawn_two(config.clone(), DIGEST_A, PASSIVE_AB, pos(2, 2), pos(3, 2));
    step_checked(&mut digest_ok);
    step_checked(&mut digest_ok);
    assert_eq!(digest_ok.counters().digests, 1);
    let (mut digest_denied, _attacker, _target) =
        spawn_two(config.clone(), DIGEST_A, PASSIVE_CD, pos(2, 2), pos(3, 2));
    step_checked(&mut digest_denied);
    step_checked(&mut digest_denied);
    assert_eq!(digest_denied.counters().digests, 0);
    assert_eq!(digest_denied.counters().immune_rejections, 1);
    // Configurable threshold: raising puncture above 0.5 rejects the pair.
    let mut strict = config.clone();
    strict.combat.puncture_min_surface_similarity_raw = 49_152; // 0.75
    let (mut strict_sim, _attacker, target) =
        spawn_two(strict, PUNCTURE_A, PASSIVE_AB, pos(2, 2), pos(3, 2));
    step_checked(&mut strict_sim);
    step_checked(&mut strict_sim);
    assert_eq!(strict_sim.counters().punctures, 0);
    assert_eq!(strict_sim.counters().immune_rejections, 1);
    assert_eq!(strict_sim.cells().get(target).unwrap().damage_raw, 0);
    // Disabled compatibility preserves v1: mismatched markers still hit.
    let (mut legacy, _attacker, _target) =
        spawn_two(base_config(), PUNCTURE_A, PASSIVE_CD, pos(2, 2), pos(3, 2));
    step_checked(&mut legacy);
    step_checked(&mut legacy);
    assert_eq!(legacy.counters().punctures, 1);
    assert_eq!(legacy.counters().immune_rejections, 0);
}
#[test]
fn surface_determinism_snapshot_roundtrip_and_additive_legacy_compatibility() {
    let mut config = base_config();
    config.mechanics.surface_compatibility_enabled = true;
    let run = |config: SimConfig| {
        let (mut sim, attacker, target) =
            spawn_two(config, PUNCTURE_A, PASSIVE_CD, pos(2, 2), pos(3, 2));
        step_checked(&mut sim);
        step_checked(&mut sim);
        (sim, attacker, target)
    };
    let (sim, attacker, target) = run(config.clone());
    assert!(sim.counters().immune_rejections >= 1);
    let expected_hash = sim.state_hash();
    let snapshot = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    assert!(snapshot.world_config.surface.is_some());
    assert!(snapshot.scheduler.surface.is_some());
    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_hash(), expected_hash);
    assert_eq!(
        restored.surface_markers(attacker),
        sim.surface_markers(attacker)
    );
    assert_eq!(
        restored.surface_markers(target),
        sim.surface_markers(target)
    );
    assert_eq!(restored.counters(), sim.counters());
    let mut uninterrupted = sim;
    let mut continued = restored;
    for _ in 0..12 {
        step_checked(&mut uninterrupted);
        step_checked(&mut continued);
        assert_eq!(continued.state_hash(), uninterrupted.state_hash());
    }
    let (twin, _, _) = run(config);
    assert_eq!(twin.state_hash(), expected_hash);
    // Default (disabled/default surface config) keeps the additive extension
    // absent and the same legacy hash as a twin with no compatibility activity.
    let (default_a, _, _) = spawn_two(base_config(), PUNCTURE_A, PASSIVE_CD, pos(2, 2), pos(3, 2));
    let (mut default_b, _, _) =
        spawn_two(base_config(), PUNCTURE_A, PASSIVE_CD, pos(2, 2), pos(3, 2));
    let mut default_a = default_a;
    step_checked(&mut default_a);
    step_checked(&mut default_a);
    step_checked(&mut default_b);
    step_checked(&mut default_b);
    assert_eq!(default_a.state_hash(), default_b.state_hash());
    assert_ne!(default_a.state_hash(), expected_hash);
    let default_snapshot = default_a.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    assert!(default_snapshot.world_config.surface.is_none());
    assert!(default_snapshot.scheduler.surface.is_none());
    // Changing the sensor radius alone activates the additive snapshot config.
    let mut radius_config = base_config();
    radius_config.mechanics.surface_sensor_radius = Fx::from_int(5);
    let (mut rs, _, _) = spawn_two(radius_config, PASSIVE_A, PASSIVE_A, pos(2, 2), pos(3, 2));
    assert_eq!(
        rs.sense_inputs(CellId(1))
            .unwrap()
            .scan_value(ScanChannel::NearestDist),
        Fx::ONE.raw()
    );
    step_checked(&mut rs);
    let rs_snapshot = rs.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    assert!(rs_snapshot.world_config.surface.is_some());
    assert_eq!(
        Simulation::from_snapshot_v2(&rs_snapshot)
            .unwrap()
            .config()
            .mechanics
            .surface_sensor_radius,
        Fx::from_int(5)
    );
    // Spatially distant cells are outside the local sensor radius and do not
    // affect nearest/kin results (spatial-index query, no global scan).
    let mut far_config = base_config();
    far_config.world = WorldConfig::new(32, 32, Fx::from_int(1))
        .with_chunk_size(8)
        .with_boundary(Boundary::Walled);
    let mut far_sim = Simulation::from_asm(far_config, PASSIVE_A).unwrap();
    let genome = far_sim.genomes.iter().next().unwrap().0;
    let local = far_sim.spawn_cell_at(genome, pos(2, 2)).unwrap();
    far_sim.spawn_cell_at(genome, pos(3, 2)).unwrap();
    for index in 0..256 {
        let x = 10 + (index % 16);
        let y = 10 + (index / 16);
        far_sim.spawn_cell_at(genome, pos(x, y)).unwrap();
    }
    let inputs = far_sim.sense_inputs(local).unwrap();
    assert_eq!(inputs.scan_value(ScanChannel::NearestDist), Fx::ONE.raw());
    assert_eq!(inputs.scan_value(ScanChannel::NearestDir), 0);
    assert_eq!(inputs.scan_value(ScanChannel::Kin), 65_536);
}

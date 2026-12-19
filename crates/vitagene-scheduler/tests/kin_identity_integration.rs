//! VIT-157: KIN1 relatedness integration in scheduler sensing, selectors,
//! compatibility, snapshot extension v11 and offspring mutation.

#![allow(clippy::field_reassign_with_default)]

use vitagene_chemistry::ChemistryConfig;
use vitagene_core::{CellId, Fx, Vec2};
use vitagene_evolution::{
    DEFAULT_KIN_MUTATION_PROBABILITY_PPM, MUTATION_RATE_SCALE, OffspringConfig,
};
use vitagene_genevm::Epigenome;
use vitagene_genome::{
    Kin1Cassette, MutationKind, MutatorLocus, ScanChannel, assemble, format_q16,
};
use vitagene_protocol::snapshot_v2::KinRecognitionConfigV2;
use vitagene_scheduler::{
    DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16, HOST_WORLD_ID, KinProfile, Ruleset, SimConfig,
    Simulation,
};
use vitagene_world::WorldConfig;

const KIN_A: [u16; 8] = [1, 1, 1, 1, 1, 1, 1, 1];
const KIN_B: [u16; 8] = [2, 2, 2, 2, 2, 2, 2, 2];
const KIN_HALF_A: [u16; 8] = [1, 1, 1, 1, 2, 2, 2, 2];

fn base_config() -> SimConfig {
    let mut config = SimConfig::default();
    config.initial_cells = 0;
    config.world = WorldConfig::new(8, 8, Fx::from_int(4)).with_chunk_size(8);
    config.light_uniform_raw = 0;
    config.nutrients_uniform_raw = 0;
    config.initial_fuel_raw_per_cell = 0;
    config.initial_detritus_raw_per_cell = 0;
    config.chemistry = ChemistryConfig::default();
    config.physics.contact_stiffness = Fx::ZERO;
    config.physics.contact_damping = Fx::ZERO;
    config
}

fn pos(x: i32, y: i32) -> Vec2 {
    Vec2::new(Fx::from_int(x), Fx::from_int(y))
}

fn kin_genome(source: &str, loci: [u16; 8]) -> vitagene_genome::Genome {
    assemble(source)
        .expect("genome assembles")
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

fn step(sim: &mut Simulation) {
    sim.step().expect("step succeeds");
    assert!(sim.audit().balanced);
}

fn selector(rank: u16, flags: u16) -> String {
    let raw = ((u32::from(rank)) << 16 | u32::from(flags)) as i32;
    format_q16(raw)
}

fn scan(sim: &Simulation, id: CellId, channel: ScanChannel) -> i32 {
    sim.sense_inputs(id)
        .expect("live cell sense")
        .scan_value(channel)
}

#[test]
fn kin_profile_prefers_kin1_and_falls_back_to_surface_jaccard() {
    let alpha = kin_genome("GENE Alpha\n    HALT\nEND\n", KIN_A);
    let alpha_nonkin = kin_genome("GENE Alpha\n    HALT\nEND\n", KIN_B);
    let gamma_half = kin_genome("GENE Gamma\n    HALT\nEND\n", KIN_HALF_A);
    let plain_alpha = assemble("GENE Alpha\n    HALT\nEND\n").unwrap();

    let sim = build(
        base_config(),
        &[&alpha, &alpha_nonkin, &gamma_half, &plain_alpha],
        &[pos(2, 2), pos(4, 2), pos(2, 6), pos(4, 6)],
    );
    let source = CellId(1);
    let other_kin = CellId(2);
    let half = CellId(3);
    let plain = CellId(4);

    let profile = sim.kin_profile(source).unwrap();
    assert!(profile.has_kin1());
    assert_eq!(profile.kin1(), Some(Kin1Cassette::from_loci(KIN_A)));
    assert_eq!(profile.relatedness_q16(&profile), 65_536);
    assert_eq!(profile.similarity_q16(&profile), 65_536);

    // Both cells have KIN1: relatedness ignores surface genes. The non-kin
    // cell shares the exact surface marker Alpha (Jaccard 1.0) but disjoint KIN1.
    assert_eq!(sim.surface_similarity_q16(source, other_kin), Some(65_536));
    assert_eq!(sim.relatedness_q16(source, other_kin), Some(0));
    assert_eq!(
        profile.relatedness_q16(&sim.kin_profile(other_kin).unwrap()),
        0
    );
    // Four matching KIN1 loci = 32768 regardless of disjoint surface markers.
    assert_eq!(sim.surface_similarity_q16(source, half), Some(0));
    assert_eq!(sim.relatedness_q16(source, half), Some(32_768));
    // One side lacks KIN1: fallback to legacy surface Jaccard.
    assert!(!sim.kin_profile(plain).unwrap().has_kin1());
    assert_eq!(sim.surface_similarity_q16(source, plain), Some(65_536));
    assert_eq!(sim.relatedness_q16(source, plain), Some(65_536));
    assert_eq!(sim.relatedness_q16(other_kin, plain), Some(65_536));

    // Direct KinProfile construction matches the per-cell profile.
    let direct = KinProfile::from_genome(&alpha, &Epigenome::default());
    assert_eq!(direct, profile);
}

#[test]
fn kin1_relatedness_drives_scan_slots_channel_and_both_vm_paths() {
    let mut config = base_config();
    config.world = WorldConfig::new(8, 8, Fx::from_int(4)).with_chunk_size(8);
    let source = kin_genome(
        "GENE Probe\n    SCAN KIN -> R1\n    SENSE KIN -> R2\n    SCAN KIN_COUNT -> R3\n    HALT\nEND\n",
        KIN_A,
    );
    let sibling = kin_genome("GENE Gamma\n    HALT\nEND\n", KIN_HALF_A);
    let nonkin = kin_genome("GENE Alpha\n    HALT\nEND\n", KIN_B);
    let mut sim = build(
        config.clone(),
        &[&source, &sibling, &nonkin],
        &[pos(2, 2), pos(4, 2), pos(2, 5)],
    );
    let source_id = CellId(1);
    let sibling_id = CellId(2);
    let nonkin_id = CellId(3);

    let inputs = sim.sense_inputs(source_id).unwrap();
    assert_eq!(inputs.scan_value(ScanChannel::Kin), 32_768);
    assert_eq!(inputs.scan_value(ScanChannel::KinMax), 32_768);
    assert_eq!(inputs.scan_value(ScanChannel::KinCount), 65_536);
    assert_eq!(inputs.scan_value(ScanChannel::KinNearestDist), 2 * 65_536);
    assert_eq!(
        inputs.scan_value(ScanChannel::NonKinNearestDist),
        3 * 65_536
    );
    assert_eq!(inputs.scan_value(ScanChannel::KinAvg), 16_384);
    assert_eq!(inputs.scan_value(ScanChannel::KinStrangerMin), 0);
    assert_eq!(inputs.channel_value(vitagene_genome::Channel::Kin), 32_768);
    assert_eq!(scan(&sim, source_id, ScanChannel::Kin), 32_768);
    assert_eq!(sim.relatedness_q16(source_id, sibling_id), Some(32_768));
    assert_eq!(sim.relatedness_q16(source_id, nonkin_id), Some(0));

    // Sequential VM path executes the same values.
    step(&mut sim);
    step(&mut sim);
    let serial_vm = sim.vm_state(source_id).unwrap();
    assert_eq!(serial_vm.register(1), 32_768);
    assert_eq!(serial_vm.register(2), 32_768);
    assert_eq!(serial_vm.register(3), 65_536);
    let serial_hash = sim.state_hash();

    // Parallel VM path sees identical inputs, registers and state hash.
    let mut parallel = build(
        config,
        &[&source, &sibling, &nonkin],
        &[pos(2, 2), pos(4, 2), pos(2, 5)],
    );
    parallel.set_workers(2).unwrap();
    step(&mut parallel);
    step(&mut parallel);
    let parallel_vm = parallel.vm_state(source_id).unwrap();
    assert_eq!(parallel_vm.register(1), 32_768);
    assert_eq!(parallel_vm.register(2), 32_768);
    assert_eq!(parallel_vm.register(3), 65_536);
    assert_eq!(parallel.state_hash(), serial_hash);

    // Legacy ruleset keeps kin slots and Channel::Kin at zero even with KIN1.
    let mut legacy = base_config();
    legacy.ruleset = Ruleset::Legacy;
    let legacy_sim = build(
        legacy,
        &[&source, &sibling, &nonkin],
        &[pos(2, 2), pos(4, 2), pos(2, 5)],
    );
    let legacy_inputs = legacy_sim.sense_inputs(source_id).unwrap();
    for channel in [
        ScanChannel::Kin,
        ScanChannel::KinMax,
        ScanChannel::KinCount,
        ScanChannel::KinNearestDist,
        ScanChannel::KinNearestDir,
        ScanChannel::NonKinNearestDist,
        ScanChannel::NonKinNearestDir,
        ScanChannel::KinAvg,
        ScanChannel::KinStrangerMin,
    ] {
        assert_eq!(legacy_inputs.scan_value(channel), 0, "{channel:?}");
    }
    assert_eq!(
        legacy_inputs.channel_value(vitagene_genome::Channel::Kin),
        0
    );
}

#[test]
fn selector_nonkin_only_skips_kin1_clone_with_identical_surface() {
    let source = kin_genome(
        &format!(
            "GENE Alpha\n    PUNCTURE {}\n    HALT\nEND\n",
            selector(0, 2)
        ),
        KIN_A,
    );
    let kin_clone = kin_genome("GENE Alpha\n    HALT\nEND\n", KIN_A);
    // Same surface marker Alpha, but disjoint KIN1 -> non-kin by KIN1 metric.
    let nonkin_same_surface = kin_genome("GENE Alpha\n    HALT\nEND\n", KIN_B);
    let mut sim = build(
        base_config(),
        &[&source, &kin_clone, &nonkin_same_surface],
        &[pos(2, 2), pos(3, 2), pos(2, 3)],
    );
    for _ in 0..2 {
        step(&mut sim);
    }
    let contacts: Vec<_> = sim
        .tick_capture()
        .contacts
        .iter()
        .filter(|contact| contact.source == CellId(1))
        .map(|contact| contact.target)
        .collect();
    assert!(!contacts.is_empty());
    assert!(
        contacts.iter().all(|&target| target == CellId(3)),
        "NonKinOnly must hit KIN1 non-kin id 3, got {contacts:?}"
    );
    assert_eq!(sim.counters().punctures, contacts.len() as u64);
    assert_eq!(
        sim.cells().get(CellId(2)).unwrap().membrane_integrity_raw,
        Fx::ONE.raw()
    );

    // KinOnly picks the KIN1 clone even though its surface is disjoint from
    // another candidate with the same surface marker.
    let source_kin_only = kin_genome(
        &format!(
            "GENE Alpha\n    PUNCTURE {}\n    HALT\nEND\n",
            selector(0, 1)
        ),
        KIN_A,
    );
    let nonkin_closer = kin_genome("GENE Gamma\n    HALT\nEND\n", KIN_B);
    let kin_same_surface = kin_genome("GENE Alpha\n    HALT\nEND\n", KIN_A);
    let mut sim = build(
        base_config(),
        &[&source_kin_only, &nonkin_closer, &kin_same_surface],
        &[pos(2, 2), pos(3, 2), pos(2, 3)],
    );
    for _ in 0..2 {
        step(&mut sim);
    }
    let contacts: Vec<_> = sim
        .tick_capture()
        .contacts
        .iter()
        .filter(|contact| contact.source == CellId(1))
        .map(|contact| contact.target)
        .collect();
    assert!(!contacts.is_empty());
    assert!(contacts.iter().all(|&target| target == CellId(3)));
}

#[test]
fn surface_compatibility_uses_kin1_relatedness_when_both_have_cassette() {
    // Disjoint KIN1 but identical surface marker: compatibility rejects.
    let mut config = base_config();
    config.mechanics.surface_compatibility_enabled = true;
    let source = kin_genome("GENE Alpha\n    PUNCTURE 0\n    HALT\nEND\n", KIN_A);
    let target = kin_genome("GENE Alpha\n    HALT\nEND\n", KIN_B);
    let mut sim = build(config.clone(), &[&source, &target], &[pos(2, 2), pos(3, 2)]);
    for _ in 0..2 {
        step(&mut sim);
    }
    assert!(sim.counters().immune_rejections >= 1);
    assert_eq!(sim.counters().punctures, 0);
    assert_eq!(
        sim.cells().get(CellId(2)).unwrap().membrane_integrity_raw,
        Fx::ONE.raw()
    );

    // Identical KIN1 but disjoint surface markers: compatibility allows.
    let kin_target = kin_genome("GENE Gamma\n    HALT\nEND\n", KIN_A);
    let mut sim = build(config, &[&source, &kin_target], &[pos(2, 2), pos(3, 2)]);
    for _ in 0..2 {
        step(&mut sim);
    }
    assert_eq!(sim.counters().immune_rejections, 0);
    assert!(sim.counters().punctures >= 1);
    assert!(sim.cells().get(CellId(2)).unwrap().membrane_integrity_raw < Fx::ONE.raw());
}

#[test]
fn snapshot_v11_roundtrips_non_default_kin_configuration_and_hash() {
    let genome = kin_genome("GENE A\n    HALT\nEND\n", KIN_A);
    let mut config = base_config();
    config.initial_cells = 1;
    config.mechanics.kin_relatedness_threshold_q16 = 16_384;
    config.offspring.kin_mutation_probability_ppm = 20_000;
    let mut sim = build(config.clone(), &[&genome], &[pos(2, 2)]);
    step(&mut sim);
    step(&mut sim);

    let snapshot = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    assert_eq!(
        snapshot.world_config.kin,
        Some(KinRecognitionConfigV2 {
            relatedness_threshold_q16: 16_384,
            mutation_probability_ppm: 20_000,
        })
    );
    let payload = snapshot.world_config.encode_payload().unwrap();
    assert_eq!(
        vitagene_protocol::snapshot_v2::WorldConfigV2::decode_payload(&payload).unwrap(),
        snapshot.world_config
    );
    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(
        restored.config().mechanics.kin_relatedness_threshold_q16,
        16_384
    );
    assert_eq!(
        restored.config().offspring.kin_mutation_probability_ppm,
        20_000
    );
    assert_eq!(restored.state_hash(), sim.state_hash());

    // Default kin config keeps the snapshot extension absent and legacy hash
    // independent of non-default ppm/threshold.
    let mut default_config = base_config();
    default_config.initial_cells = 1;
    let default_sim = build(default_config.clone(), &[&genome], &[pos(2, 2)]);
    let default_snapshot = default_sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    assert!(default_snapshot.world_config.kin.is_none());
    assert_eq!(
        default_sim.config().mechanics.kin_relatedness_threshold_q16,
        DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16
    );
    assert_eq!(
        default_sim.config().offspring.kin_mutation_probability_ppm,
        DEFAULT_KIN_MUTATION_PROBABILITY_PPM
    );

    // Changing only the kin mutation probability changes the state hash and
    // is persisted through the v11 snapshot extension.
    let mut ppm_config = default_config;
    ppm_config.offspring.kin_mutation_probability_ppm = 25_000;
    let ppm_sim = build(ppm_config, &[&genome], &[pos(2, 2)]);
    assert_ne!(ppm_sim.state_hash(), default_sim.state_hash());
    let ppm_snapshot = ppm_sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    assert_eq!(
        ppm_snapshot.world_config.kin,
        Some(KinRecognitionConfigV2 {
            relatedness_threshold_q16: DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16,
            mutation_probability_ppm: 25_000,
        })
    );
    let ppm_restored = Simulation::from_snapshot_v2(&ppm_snapshot).unwrap();
    assert_eq!(
        ppm_restored.config().offspring.kin_mutation_probability_ppm,
        25_000
    );
    assert_eq!(ppm_restored.state_hash(), ppm_sim.state_hash());
}

fn grow_genome(loci: [u16; 8]) -> vitagene_genome::Genome {
    let mut weights = [0u16; 9];
    weights[MutationKind::Point.index()] = 1;
    let source = "GENE Grow\n    REPLICATE\n    DIVIDE\n    HALT\nEND\n";
    assemble(source)
        .unwrap()
        .with_mutator_locus(MutatorLocus::weighted(0, weights, 0))
        .with_kin1_cassette(&Kin1Cassette::from_loci(loci))
}

fn divide_once(ppm: u32) -> (Simulation, vitagene_genome::Genome, vitagene_genome::Genome) {
    let mut config = base_config();
    config.initial_cells = 1;
    config.max_cells = 16;
    config.cell.initial_energy_raw = 2_000 * 256;
    config.cell.initial_biomass_raw = 16 * 65_536;
    config.cell.initial_membrane_raw = 8 * 65_536;
    config.offspring = OffspringConfig {
        mutation_enabled: true,
        mutation_rate_ppm: MUTATION_RATE_SCALE,
        fidelity_cost_per_full_raw: vitagene_evolution::DEFAULT_FIDELITY_COST_PER_FULL_RAW,
        kin_mutation_probability_ppm: ppm,
    };
    let genome = grow_genome([10, 20, 30, 40, 50, 60, 70, 80]);
    let mut sim = Simulation::new(config, &genome).unwrap();
    let parent_id = sim.cells().iter().next().unwrap().id;
    let parent_genome = sim.cells().get(parent_id).unwrap().genome;
    for _ in 0..120 {
        step(&mut sim);
        if sim.counters().births > 0 {
            break;
        }
    }
    assert!(sim.counters().births > 0, "division must occur");
    let child = sim
        .cells()
        .iter()
        .find(|cell| cell.id != parent_id)
        .expect("child cell");
    let child_genome_id = child.genome;
    let parent = sim.genomes().get(parent_genome).unwrap().clone();
    let child_genome = sim.genomes().get(child_genome_id).unwrap().clone();
    (sim, parent, child_genome)
}

#[test]
fn scheduler_offspring_mutation_retargets_kin1_deterministically() {
    let (sim_full_a, parent, child_full_a) = divide_once(MUTATION_RATE_SCALE);
    let (sim_full_b, _, child_full_b) = divide_once(MUTATION_RATE_SCALE);
    assert_eq!(sim_full_a.state_hash(), sim_full_b.state_hash());
    assert_eq!(child_full_a, child_full_b);
    assert_eq!(child_full_a.genes, parent.genes);
    let parent_kin = parent.kin1().unwrap();
    let child_kin = child_full_a.kin1().unwrap();
    assert_ne!(child_kin, parent_kin);
    let changed = parent_kin
        .loci()
        .into_iter()
        .zip(child_kin.loci())
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(changed, 1);

    let (_sim_zero_a, parent_zero, child_zero_a) = divide_once(0);
    let (_sim_zero_b, _, child_zero_b) = divide_once(0);
    assert_eq!(child_zero_a, child_zero_b);
    assert_eq!(child_zero_a.kin1(), parent_zero.kin1());
    assert_ne!(child_zero_a.genes, parent_zero.genes);
}

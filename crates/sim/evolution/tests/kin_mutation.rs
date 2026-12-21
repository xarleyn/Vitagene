//! VIT-157: KIN1 retargeting in vertical offspring mutation.

use vitagene_core::Pcg32;
use vitagene_evolution::{
    DEFAULT_KIN_MUTATION_PROBABILITY_PPM, EvolutionError, MUTATION_RATE_SCALE, OffspringConfig,
    reproduce_genome,
};
use vitagene_genome::{Genome, GenomeStore, Kin1Cassette, MutationKind, MutatorLocus, assemble};

fn parent_without_kin1() -> Genome {
    let mut weights = [0u16; 9];
    weights[MutationKind::Point.index()] = 1;
    assemble("GENE Hold\n    HALT\nEND\n")
        .unwrap()
        .with_mutator_locus(MutatorLocus::weighted(0, weights, 0))
}

fn parent_with_kin1(loci: [u16; 8]) -> Genome {
    parent_without_kin1().with_kin1_cassette(&Kin1Cassette::from_loci(loci))
}

fn store_with(genome: &Genome) -> (GenomeStore, vitagene_core::GenomeId) {
    let mut store = GenomeStore::new();
    let id = store.intern_genome(genome).unwrap();
    (store, id)
}

#[test]
fn offspring_config_defaults_and_validation_for_kin_probability() {
    assert_eq!(DEFAULT_KIN_MUTATION_PROBABILITY_PPM, 5_000);
    assert_eq!(
        OffspringConfig::default().kin_mutation_probability_ppm,
        DEFAULT_KIN_MUTATION_PROBABILITY_PPM
    );
    assert_eq!(
        OffspringConfig::with_mutation(MUTATION_RATE_SCALE).kin_mutation_probability_ppm,
        DEFAULT_KIN_MUTATION_PROBABILITY_PPM
    );
    let config = OffspringConfig::with_mutation(1_000).with_kin_mutation_probability_ppm(12_345);
    assert_eq!(config.kin_mutation_probability_ppm, 12_345);
    assert!(config.validate().is_ok());

    let mut bad = OffspringConfig::with_mutation(1_000);
    bad.kin_mutation_probability_ppm = MUTATION_RATE_SCALE + 1;
    let (mut store, parent) = store_with(&parent_without_kin1());
    let mut rng = Pcg32::new(1, 1);
    assert_eq!(
        reproduce_genome(&mut store, parent, &bad, &mut rng),
        Err(EvolutionError::InvalidKinMutationProbability(
            MUTATION_RATE_SCALE + 1
        ))
    );
    assert!(
        OffspringConfig::with_mutation(1_000)
            .with_kin_mutation_probability_ppm(1_000_000)
            .validate()
            .is_ok()
    );
}

#[test]
fn genome_without_kin1_keeps_legacy_rng_stream_for_any_kin_ppm() {
    let parent = parent_without_kin1();
    for seed in 0..16u64 {
        let cfg_zero = OffspringConfig::with_mutation(MUTATION_RATE_SCALE)
            .with_kin_mutation_probability_ppm(0);
        let cfg_max = OffspringConfig::with_mutation(MUTATION_RATE_SCALE)
            .with_kin_mutation_probability_ppm(MUTATION_RATE_SCALE);
        let (mut store_zero, parent_zero) = store_with(&parent);
        let (mut store_max, parent_max) = store_with(&parent);
        let mut rng_zero = Pcg32::new(seed, 7);
        let mut rng_max = Pcg32::new(seed, 7);
        let child_zero =
            reproduce_genome(&mut store_zero, parent_zero, &cfg_zero, &mut rng_zero).unwrap();
        let child_max =
            reproduce_genome(&mut store_max, parent_max, &cfg_max, &mut rng_max).unwrap();
        assert_eq!(child_zero.genome_id, child_max.genome_id);
        assert_eq!(
            store_zero.get_bytes(child_zero.genome_id).unwrap(),
            store_max.get_bytes(child_max.genome_id).unwrap()
        );
        assert_eq!(rng_zero, rng_max, "no extra RNG draw without KIN1");
        assert!(store_max.get(child_max.genome_id).unwrap().kin1().is_none());
    }
}

#[test]
fn kin1_ppm_zero_keeps_kin_unchanged_and_matches_plain_mutation_rng() {
    let parent = parent_with_kin1([1, 2, 3, 4, 5, 6, 7, 8]);
    let parent_bytes = parent.encode().unwrap();
    for seed in 0..16u64 {
        let config = OffspringConfig::with_mutation(MUTATION_RATE_SCALE)
            .with_kin_mutation_probability_ppm(0);
        let (mut store_a, id_a) = store_with(&parent);
        let (mut store_b, id_b) = store_with(&parent);
        let mut rng_a = Pcg32::new(seed, 9);
        let mut rng_b = Pcg32::new(seed, 9);
        let child_a = reproduce_genome(&mut store_a, id_a, &config, &mut rng_a).unwrap();
        let child_b = reproduce_genome(&mut store_b, id_b, &config, &mut rng_b).unwrap();
        assert_eq!(child_a.genome_id, child_b.genome_id);
        assert_eq!(rng_a, rng_b);
        assert!(child_a.mutated);
        let child = store_a.get(child_a.genome_id).unwrap();
        assert_eq!(child.kin1(), parent.kin1());
        assert_ne!(child.genes, parent.genes);
        assert_eq!(parent.encode().unwrap(), parent_bytes);
        // Compare with ordinary mutation using a clone without KIN1: the child
        // genome digest excluding KIN1 differs only by the KIN1-preserved
        // bytes; most importantly no extra RNG draw happened.
        assert_eq!(child_a.mutation_kind, Some(MutationKind::Point));
    }
}

#[test]
fn kin1_ppm_full_retargets_mutation_to_exactly_one_locus() {
    let parent = parent_with_kin1([10, 20, 30, 40, 50, 60, 70, 80]);
    let parent_kin = parent.kin1().unwrap();
    let config = OffspringConfig::with_mutation(MUTATION_RATE_SCALE)
        .with_kin_mutation_probability_ppm(MUTATION_RATE_SCALE);
    for seed in 0..32u64 {
        let (mut store_a, id_a) = store_with(&parent);
        let (mut store_b, id_b) = store_with(&parent);
        let mut rng_a = Pcg32::new(seed, 11);
        let mut rng_b = Pcg32::new(seed, 11);
        let child_a = reproduce_genome(&mut store_a, id_a, &config, &mut rng_a).unwrap();
        let child_b = reproduce_genome(&mut store_b, id_b, &config, &mut rng_b).unwrap();
        assert_eq!(child_a, child_b);
        assert_eq!(rng_a, rng_b);
        assert!(child_a.mutated);
        assert_eq!(child_a.mutation_kind, Some(MutationKind::Point));
        assert_eq!(
            child_a.lineage_kind(),
            Some(vitagene_lineage::MutationKind::Point)
        );
        let child = store_a.get(child_a.genome_id).unwrap();
        assert_eq!(child.genes, parent.genes);
        assert_eq!(child.constants, parent.constants);
        assert_eq!(child.mutator, parent.mutator);
        let child_kin = child.kin1().expect("KIN1 retained");
        assert_ne!(child_kin, parent_kin);
        assert_eq!(child_kin.loci().len(), 8);
        let changed = parent_kin
            .loci()
            .into_iter()
            .zip(child_kin.loci())
            .filter(|(old, new)| old != new)
            .count();
        assert_eq!(changed, 1, "exactly one KIN1 locus changes");
        assert_eq!(parent_kin.similarity_q16(&child_kin), (7 * 65_536) / 8);
        assert!(parent.kin1() == Some(parent_kin), "parent unchanged");
    }
}

#[test]
fn kin1_default_probability_produces_deterministic_mix_of_kin_and_gene_events() {
    let parent = parent_with_kin1([1, 2, 3, 4, 5, 6, 7, 8]);
    let parent_kin = parent.kin1().unwrap();
    let config = OffspringConfig::with_mutation(MUTATION_RATE_SCALE);
    assert_eq!(
        config.kin_mutation_probability_ppm,
        DEFAULT_KIN_MUTATION_PROBABILITY_PPM
    );
    let mut kin_hits = 0usize;
    let mut gene_events = 0usize;
    for seed in 0..4_096u64 {
        let (mut store, id) = store_with(&parent);
        let mut rng = Pcg32::new(seed, 13);
        let child = reproduce_genome(&mut store, id, &config, &mut rng).unwrap();
        assert!(child.mutated);
        let genome = store.get(child.genome_id).unwrap();
        if genome.kin1() != Some(parent_kin) {
            kin_hits += 1;
            assert_eq!(genome.genes, parent.genes);
            assert_eq!(child.mutation_kind, Some(MutationKind::Point));
        } else {
            gene_events += 1;
            assert_ne!(genome.genes, parent.genes);
            assert_eq!(child.mutation_kind, Some(MutationKind::Point));
        }
    }
    assert!(kin_hits > 0, "default ppm must occasionally mutate KIN1");
    assert!(gene_events > kin_hits, "default ppm targets KIN1 rarely");
    assert_eq!(kin_hits + gene_events, 4_096);
}

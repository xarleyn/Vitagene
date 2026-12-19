use super::*;
use vitagene_genome::assemble;

fn store_with_parent() -> (GenomeStore, GenomeId) {
    let genome =
        assemble("GENE Metabolize\n    CONVERT 1, 0, 1\n    SYNTHESIZE 2, 1\n    HALT\nEND\n")
            .unwrap();
    let mut store = GenomeStore::new();
    let id = store.intern_genome(&genome).unwrap();
    (store, id)
}

#[test]
fn default_disables_mutation_and_keeps_parent_bytes() {
    let (mut store, parent) = store_with_parent();
    let before = store.get_bytes(parent).unwrap().to_vec();
    let mut rng = Pcg32::new(7, 3);
    let rng_before = rng;
    let result =
        reproduce_genome(&mut store, parent, &OffspringConfig::default(), &mut rng).unwrap();
    assert_eq!(result.genome_id, parent);
    assert!(!result.mutated);
    assert_eq!(result.mutation_kind, None);
    assert_eq!(rng, rng_before, "disabled mutation must not advance stream");
    assert_eq!(store.len(), 1);
    assert_eq!(store.get_bytes(parent).unwrap(), before.as_slice());
}

#[test]
fn always_mutating_rate_interns_new_valid_genome() {
    let (mut store, parent) = store_with_parent();
    let parent_bytes = store.get_bytes(parent).unwrap().to_vec();
    let mut rng = Pcg32::new(42, 11);
    let config = OffspringConfig::with_mutation(MUTATION_RATE_SCALE);
    let result = reproduce_genome(&mut store, parent, &config, &mut rng).unwrap();
    assert!(result.mutated);
    assert_ne!(result.genome_id, parent);
    assert!(result.mutation_kind.is_some());
    assert_eq!(store.len(), 2);
    assert_eq!(store.get_bytes(parent).unwrap(), parent_bytes.as_slice());
    assert!(store.get(result.genome_id).is_some());
    // Original parent unchanged, child canonical bytes interned.
    assert_eq!(
        store.get_digest(result.genome_id),
        Some(vitagene_genome::store::digest_bytes(
            store.get_bytes(result.genome_id).unwrap()
        ))
    );
}

#[test]
fn reproduction_is_deterministic_for_same_rng_stream() {
    let (mut store_a, parent_a) = store_with_parent();
    let (mut store_b, parent_b) = store_with_parent();
    let config = OffspringConfig::with_mutation(500_000);
    let mut rng_a = Pcg32::new(99, 5);
    let mut rng_b = Pcg32::new(99, 5);
    for _ in 0..32 {
        let a = reproduce_genome(&mut store_a, parent_a, &config, &mut rng_a).unwrap();
        let b = reproduce_genome(&mut store_b, parent_b, &config, &mut rng_b).unwrap();
        assert_eq!(a, b);
    }
    assert_eq!(rng_a, rng_b);
    assert_eq!(store_a.len(), store_b.len());
    let bytes_a: Vec<Vec<u8>> = store_a
        .iter_bytes()
        .map(|(_, bytes)| bytes.to_vec())
        .collect();
    let bytes_b: Vec<Vec<u8>> = store_b
        .iter_bytes()
        .map(|(_, bytes)| bytes.to_vec())
        .collect();
    assert_eq!(bytes_a, bytes_b);
}

#[test]
fn invalid_inputs_are_typed_errors() {
    let (mut store, parent) = store_with_parent();
    let mut rng = Pcg32::new(1, 1);
    let bad = OffspringConfig::with_mutation(MUTATION_RATE_SCALE + 1);
    assert_eq!(
        reproduce_genome(&mut store, parent, &bad, &mut rng),
        Err(EvolutionError::InvalidMutationRate(MUTATION_RATE_SCALE + 1))
    );
    let missing = GenomeId(999);
    assert_eq!(
        reproduce_genome(
            &mut store,
            missing,
            &OffspringConfig::no_mutation(),
            &mut rng
        ),
        Err(EvolutionError::UnknownParentGenome(missing))
    );
}

#[test]
fn lineage_mapping_covers_every_kind() {
    assert_eq!(
        lineage_mutation_kind(MutationKind::Point),
        LineageMutationKind::Point
    );
    assert_eq!(
        lineage_mutation_kind(MutationKind::Duplication),
        LineageMutationKind::DuplicationSegment
    );
    assert_eq!(
        lineage_mutation_kind(MutationKind::GenomeDuplication),
        LineageMutationKind::GenomeDuplication
    );
    for kind in MutationKind::ALL {
        let mapped = lineage_mutation_kind(kind);
        assert!(!mapped.is_origin());
    }
}

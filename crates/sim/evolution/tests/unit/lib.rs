use super::*;
use vitagene_genome::{FIDELITY_SCALE, Genome, MutatorLocus, MutatorLocusError, assemble};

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

fn parent_with_locus(locus: MutatorLocus) -> Genome {
    assemble("GENE Metabolize\n    CONVERT 1, 0, 1\n    SYNTHESIZE 2, 1\n    HALT\nEND\n")
        .unwrap()
        .with_mutator_locus(locus)
}

fn store_with_genome(genome: &Genome) -> (GenomeStore, GenomeId) {
    let mut store = GenomeStore::new();
    let id = store.intern_genome(genome).unwrap();
    (store, id)
}

fn weights_with_only(kind: MutationKind, weight: u16) -> [u16; 9] {
    let mut weights = [0u16; 9];
    weights[kind.index()] = weight;
    weights
}

#[test]
fn spectrum_follows_mutator_locus_reproducibly_from_same_seed() {
    let point_only = MutatorLocus::weighted(0, weights_with_only(MutationKind::Point, 100), 0);
    let insert_only = MutatorLocus::weighted(0, weights_with_only(MutationKind::Insertion, 100), 0);
    let config = OffspringConfig::with_mutation(MUTATION_RATE_SCALE);
    let run = |locus: MutatorLocus| -> Vec<Option<MutationKind>> {
        let (mut store, parent) = store_with_genome(&parent_with_locus(locus));
        let mut rng = Pcg32::new(0xA11CE, 17);
        (0..64)
            .map(|_| {
                let result = reproduce_genome(&mut store, parent, &config, &mut rng).unwrap();
                result.mutation_kind
            })
            .collect()
    };
    let point_a = run(point_only);
    let point_b = run(point_only);
    let insert_a = run(insert_only);
    let insert_b = run(insert_only);
    assert_eq!(point_a, point_b);
    assert_eq!(insert_a, insert_b);
    assert!(
        point_a
            .iter()
            .all(|kind| *kind == Some(MutationKind::Point))
    );
    assert!(
        insert_a
            .iter()
            .all(|kind| *kind == Some(MutationKind::Insertion))
    );
    assert_ne!(point_a, insert_a);
}

#[test]
fn higher_fidelity_lowers_mutation_frequency_and_costs_energy() {
    let low_locus = MutatorLocus::uniform(0);
    let high_locus = MutatorLocus::uniform(3 * FIDELITY_SCALE / 4);
    let config = OffspringConfig::with_mutation(MUTATION_RATE_SCALE);
    let run = |locus: MutatorLocus| -> (u64, u64, i64) {
        let (mut store, parent) = store_with_genome(&parent_with_locus(locus));
        let mut rng = Pcg32::new(0xBEEF, 23);
        let mut events = 0u64;
        let mut cost = 0i64;
        for _ in 0..2_000 {
            let result = reproduce_genome(&mut store, parent, &config, &mut rng).unwrap();
            if result.mutated {
                events += 1;
            }
            cost = result.fidelity_cost_raw;
        }
        (events, store.len() as u64, cost)
    };
    let low_a = run(low_locus);
    let low_b = run(low_locus);
    let high_a = run(high_locus);
    let high_b = run(high_locus);
    assert_eq!(low_a, low_b, "low-fidelity run is deterministic");
    assert_eq!(high_a, high_b, "high-fidelity run is deterministic");
    assert!(
        low_a.0 > high_a.0,
        "higher fidelity must lower mutation frequency: low={} high={}",
        low_a.0,
        high_a.0
    );
    assert!(
        high_a.0 > 0,
        "high fidelity must not suppress mutation entirely"
    );
    assert_eq!(low_a.2, 0);
    assert!(high_a.2 > 0, "higher fidelity must report measurable cost");
    assert_eq!(
        high_a.2,
        i64::from(DEFAULT_FIDELITY_COST_PER_FULL_RAW) * 3 / 4
    );
    // Fidelity is monotone and perfect fidelity has zero probability and max cost.
    let perfect = MutatorLocus::uniform(FIDELITY_SCALE);
    assert_eq!(perfect.effective_mutation_rate_ppm(MUTATION_RATE_SCALE), 0);
    assert_eq!(
        perfect.fidelity_cost_raw(i64::from(DEFAULT_FIDELITY_COST_PER_FULL_RAW)),
        i64::from(DEFAULT_FIDELITY_COST_PER_FULL_RAW)
    );
    let (mut store, parent) = store_with_genome(&parent_with_locus(perfect));
    let mut rng = Pcg32::new(5, 9);
    let before = rng;
    let result = reproduce_genome(&mut store, parent, &config, &mut rng).unwrap();
    assert!(!result.mutated);
    assert_eq!(rng, before, "zero effective rate must not advance RNG");
    assert_eq!(
        result.fidelity_cost_raw,
        i64::from(DEFAULT_FIDELITY_COST_PER_FULL_RAW)
    );
}

#[test]
fn fixed_seed_kind_profile_is_exact_and_deterministic_via_counters() {
    let locus = MutatorLocus::weighted(0, [1, 2, 3, 4, 5, 6, 7, 8, 9], 2);
    let total = locus.total_weight(true);
    let mut exact = [0u64; 9];
    let mut exact_crossover = 0u64;
    for draw in 0..total {
        match locus.choice_for_draw(draw, true).unwrap() {
            MutationChoice::Kind(kind) => exact[kind.index()] += 1,
            MutationChoice::Crossover => exact_crossover += 1,
        }
    }
    assert_eq!(exact, [1, 2, 3, 4, 5, 6, 7, 8, 9]);
    assert_eq!(exact_crossover, 2);

    // Fixed seed, fixed stream: draw counters are reproducible and match a
    // direct replay of the same unbiased Pcg32 draws.
    let mut counters_a = [0u64; 9];
    let mut counters_b = [0u64; 9];
    let mut crossover_a = 0u64;
    let mut rng_a = Pcg32::new(0xFEED, 31);
    let mut rng_b = Pcg32::new(0xFEED, 31);
    for _ in 0..total * 500 {
        let draw_a = rng_a.next_bounded_u32(total);
        let draw_b = rng_b.next_bounded_u32(total);
        assert_eq!(draw_a, draw_b);
        match locus.choice_for_draw(draw_a, true).unwrap() {
            MutationChoice::Kind(kind) => {
                counters_a[kind.index()] += 1;
                counters_b[kind.index()] += 1;
            }
            MutationChoice::Crossover => crossover_a += 1,
        }
    }
    assert_eq!(counters_a, counters_b);
    assert!(crossover_a > 0);
    let total_observed: u64 = counters_a.iter().sum::<u64>() + crossover_a;
    assert_eq!(total_observed, u64::from(total) * 500);
    for (observed, weight) in counters_a.iter().zip(locus.weights) {
        let expected_share = u64::from(weight) * 500;
        assert!(*observed > 0 || weight == 0);
        // Deterministic fixed-seed sampling must preserve the profile ordering.
        if weight >= 8 {
            assert!(
                *observed >= expected_share / 2,
                "{observed} vs {expected_share}"
            );
        }
    }
}

#[test]
fn crossover_hook_is_weighted_deterministic_and_inherits_primary_locus() {
    let locus = MutatorLocus::weighted(
        FIDELITY_SCALE / 4,
        weights_with_only(MutationKind::Point, 1),
        2,
    );
    let parent_genome = parent_with_locus(locus);
    let donor_genome = assemble("GENE Donor\n    HALT\nEND\n").unwrap();
    let (mut store, parent) = store_with_genome(&parent_genome);
    let donor = store.intern_genome(&donor_genome).unwrap();
    let config = OffspringConfig::with_mutation(MUTATION_RATE_SCALE);
    let mut rng = Pcg32::new(0xCAFE, 41);
    let mut crossover_events = 0u64;
    let mut point_events = 0u64;
    let mut unchanged_events = 0u64;
    const RUNS: u64 = 256;
    for _ in 0..RUNS {
        let result =
            reproduce_genome_with_crossover(&mut store, parent, donor, &config, &mut rng).unwrap();
        if result.crossover_used {
            crossover_events += 1;
            assert_eq!(result.mutation_kind, None);
            assert_eq!(result.lineage_kind(), Some(LineageMutationKind::Crossover));
        } else if let Some(kind) = result.mutation_kind {
            assert_eq!(kind, MutationKind::Point);
            point_events += 1;
        } else {
            unchanged_events += 1;
        }
        if result.mutated {
            let child = store.get(result.genome_id).unwrap();
            assert_eq!(child.mutator_locus(), Some(locus));
            assert!(Genome::decode(&child.encode().unwrap()).is_ok());
        }
    }
    assert!(crossover_events > 0, "crossover hook must be reachable");
    assert!(point_events > 0);
    assert_eq!(crossover_events + point_events + unchanged_events, RUNS);

    // Replay from the same state produces identical event counters.
    let (mut store_replay, parent_replay) = store_with_genome(&parent_genome);
    let donor_replay = store_replay.intern_genome(&donor_genome).unwrap();
    let mut rng_replay = Pcg32::new(0xCAFE, 41);
    let mut crossover_replay = 0u64;
    let mut point_replay = 0u64;
    let mut unchanged_replay = 0u64;
    for _ in 0..RUNS {
        let result = reproduce_genome_with_crossover(
            &mut store_replay,
            parent_replay,
            donor_replay,
            &config,
            &mut rng_replay,
        )
        .unwrap();
        if result.crossover_used {
            crossover_replay += 1;
        } else if result.mutation_kind.is_some() {
            point_replay += 1;
        } else {
            unchanged_replay += 1;
        }
    }
    assert_eq!(crossover_replay, crossover_events);
    assert_eq!(point_replay, point_events);
    assert_eq!(unchanged_replay, unchanged_events);
    assert_eq!(rng, rng_replay);

    let mut missing_store = GenomeStore::new();
    let missing_parent = missing_store.intern_genome(&parent_genome).unwrap();
    assert_eq!(
        reproduce_genome_with_crossover(
            &mut missing_store,
            missing_parent,
            GenomeId(99),
            &config,
            &mut Pcg32::new(1, 1),
        ),
        Err(EvolutionError::UnknownDonorGenome(GenomeId(99)))
    );
}

#[test]
fn mutator_locus_is_inherited_across_multiple_generations() {
    let locus = MutatorLocus::weighted(32_000, [3, 2, 2, 1, 1, 1, 1, 2, 1], 4);
    let (mut store, mut parent) = store_with_genome(&parent_with_locus(locus));
    let config = OffspringConfig::with_mutation(MUTATION_RATE_SCALE);
    let mut rng = Pcg32::new(0x1234_5678, 51);
    let mut kinds = Vec::new();
    let mut attempts = 0usize;
    while kinds.len() < 6 && attempts < 128 {
        attempts += 1;
        let result = reproduce_genome(&mut store, parent, &config, &mut rng).unwrap();
        if !result.mutated {
            continue;
        }
        let child = store.get(result.genome_id).unwrap();
        assert_eq!(child.mutator_locus(), Some(locus));
        assert_eq!(
            child.effective_mutator_locus(),
            locus,
            "locus must be inherited unchanged"
        );
        assert!(result.lineage_kind().is_some());
        kinds.push(
            result
                .mutation_kind
                .expect("unary event in non-crossover run"),
        );
        parent = result.genome_id;
    }
    assert_eq!(kinds.len(), 6);
    assert!(attempts <= 128);
    assert!(store.len() >= 7);
    // Every lineage-mapped kind is a non-origin vertical mutation.
    for kind in kinds {
        assert!(!lineage_mutation_kind(kind).is_origin());
    }
}

#[test]
fn vgen_v1_and_explicit_v2_default_locus_have_same_effective_evolution() {
    let v1_genome =
        assemble("GENE Metabolize\n    CONVERT 1, 0, 1\n    SYNTHESIZE 2, 1\n    HALT\nEND\n")
            .unwrap();
    let v2_genome = v1_genome.to_v2();
    assert_eq!(v1_genome.effective_mutator_locus(), MutatorLocus::default());
    assert_eq!(v2_genome.effective_mutator_locus(), MutatorLocus::default());

    let config = OffspringConfig::with_mutation(500_000);
    let (mut store_v1, parent_v1) = store_with_genome(&v1_genome);
    let (mut store_v2, parent_v2) = store_with_genome(&v2_genome);
    let mut rng_v1 = Pcg32::new(77, 7);
    let mut rng_v2 = Pcg32::new(77, 7);
    let result_v1 = reproduce_genome(&mut store_v1, parent_v1, &config, &mut rng_v1).unwrap();
    let result_v2 = reproduce_genome(&mut store_v2, parent_v2, &config, &mut rng_v2).unwrap();
    assert_eq!(result_v1.mutated, result_v2.mutated);
    assert_eq!(result_v1.mutation_kind, result_v2.mutation_kind);
    assert_eq!(result_v1.fidelity_cost_raw, 0);
    assert_eq!(result_v2.fidelity_cost_raw, 0);
    assert_eq!(rng_v1, rng_v2);
    let bytes_v1 = store_v1.get_bytes(result_v1.genome_id).unwrap();
    let bytes_v2 = store_v2.get_bytes(result_v2.genome_id).unwrap();
    assert_eq!(u16::from_le_bytes([bytes_v1[4], bytes_v1[5]]), 1);
    assert_eq!(u16::from_le_bytes([bytes_v2[4], bytes_v2[5]]), 2);
    let decoded_v1 = Genome::decode(bytes_v1).unwrap();
    let decoded_v2 = Genome::decode(bytes_v2).unwrap();
    assert_eq!(decoded_v1.genes, decoded_v2.genes);
    assert_eq!(decoded_v1.constants, decoded_v2.constants);
    assert_eq!(decoded_v1.noncoding, decoded_v2.noncoding);
}

#[test]
fn invalid_fidelity_config_and_locus_errors_are_typed() {
    let (mut store, parent) = store_with_genome(&parent_with_locus(MutatorLocus::default()));
    let mut config = OffspringConfig::with_mutation(1000);
    config.fidelity_cost_per_full_raw = -1;
    let mut rng = Pcg32::new(1, 1);
    assert_eq!(
        reproduce_genome(&mut store, parent, &config, &mut rng),
        Err(EvolutionError::InvalidFidelityCost(-1))
    );
    assert_eq!(
        MutatorLocus::uniform(FIDELITY_SCALE + 1).validate(),
        Err(MutatorLocusError::FidelityOutOfRange(FIDELITY_SCALE + 1))
    );
}

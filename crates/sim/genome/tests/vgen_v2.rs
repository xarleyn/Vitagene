//! VGEN v2 mutator locus, canonical encoding, migration and mutation safety.

use proptest::prelude::*;
use vitagene_genome::*;

const BASE_ASM: &str = "\
GENE Metabolize
    SENSE NUTRIENTS -> R0
    GRADIENT NUTRIENTS -> R1
    CMP R0, 20
    JGE Consume
    ROTATE R1
    THRUST 0.8
    HALT
Consume:
    ABSORB NUTRIENTS, 5
    HALT
END
GENE Copy
    REPLICATE
    DIVIDE
    HALT
END
";

const MUTATOR_ASM: &str = "\
MUTATOR FIDELITY 0.75 CROSSOVER 3 WEIGHTS 1 2 3 4 5 6 7 8 9
GENE A
    HALT
END
";

fn base_genome() -> Genome {
    assemble(BASE_ASM).unwrap()
}

#[test]
fn vgen_v1_bytes_stay_legacy_canonical_and_decodable() {
    let genome = base_genome();
    assert_eq!(genome.format_version(), FORMAT_VERSION_V1);
    assert_eq!(genome.mutator_locus(), None);
    let bytes = genome.encode().unwrap();
    assert_eq!(&bytes[0..4], b"VGEN");
    assert_eq!(&bytes[4..6], &FORMAT_VERSION_V1.to_le_bytes());
    assert_eq!(&bytes[6..8], &ISA_VERSION.to_le_bytes());

    let decoded = Genome::decode(&bytes).unwrap();
    assert_eq!(decoded, genome);
    assert_eq!(decoded.mutator_locus(), None);
    assert_eq!(Genome::decode_v1(&bytes).unwrap(), genome);
    assert_eq!(decoded.encode().unwrap(), bytes);

    // Legacy disassembly carries no MUTATOR directive.
    let text = disassemble(&genome);
    assert!(!text.contains("MUTATOR"));
    assert_eq!(assemble(&text).unwrap(), genome);
}

#[test]
fn mutator_directive_is_canonical_v2_and_disassembles_losslessly() {
    let genome = assemble(MUTATOR_ASM).unwrap();
    assert_eq!(genome.format_version(), FORMAT_VERSION_V2);
    let locus = genome.mutator_locus().expect("explicit v2 locus");
    assert_eq!(locus.fidelity_q16, 49_152);
    assert_eq!(locus.crossover_weight, 3);
    assert_eq!(locus.weights, [1, 2, 3, 4, 5, 6, 7, 8, 9]);
    assert_eq!(locus, genome.effective_mutator_locus());

    let bytes = genome.encode().unwrap();
    assert_eq!(&bytes[4..6], &FORMAT_VERSION_V2.to_le_bytes());
    assert_eq!(&bytes[6..8], &ISA_VERSION.to_le_bytes());
    let decoded = Genome::decode(&bytes).unwrap();
    assert_eq!(decoded, genome);
    assert_eq!(decoded.encode().unwrap(), bytes);
    assert_eq!(
        Genome::decode_v1(&bytes),
        Err(GenomeError::NotV1Genome { actual: 2 })
    );

    let text = disassemble(&genome);
    assert!(text.contains("MUTATOR FIDELITY 0.75 CROSSOVER 3 WEIGHTS 1 2 3 4 5 6 7 8 9"));
    let reassembled = assemble(&text).unwrap();
    assert_eq!(reassembled, genome);
    assert_eq!(reassembled.encode().unwrap(), bytes);
}

#[test]
fn mutator_validation_and_assembly_errors_are_typed() {
    assert!(
        assemble(
            "MUTATOR FIDELITY 1.5 CROSSOVER 0 WEIGHTS 1 1 1 1 1 1 1 1 1\nGENE A\n HALT\nEND\n"
        )
        .is_err()
    );
    assert!(
        assemble(
            "MUTATOR FIDELITY 0.5 CROSSOVER 0 WEIGHTS 0 0 0 0 0 0 0 0 0\nGENE A\n HALT\nEND\n"
        )
        .is_err()
    );
    assert!(
        assemble("MUTATOR FIDELITY 0.5 CROSSOVER 0 WEIGHTS 1 1 1\nGENE A\n HALT\nEND\n").is_err()
    );
    assert!(
        assemble("MUTATOR FIDELITY 2 CROSSOVER 0 WEIGHTS 1 1 1 1 1 1 1 1 1\nGENE A\n HALT\nEND\n")
            .is_err()
    );

    let mut genome = assemble(MUTATOR_ASM).unwrap();
    genome.mutator = Some(MutatorLocus {
        fidelity_q16: FIDELITY_SCALE + 1,
        ..MutatorLocus::default()
    });
    assert!(matches!(
        genome.validate(),
        Err(GenomeError::InvalidMutatorLocus(
            MutatorLocusError::FidelityOutOfRange(_)
        ))
    ));
    genome.mutator = Some(MutatorLocus {
        weights: [0; MUTATION_KIND_COUNT],
        ..MutatorLocus::default()
    });
    assert_eq!(
        genome.validate(),
        Err(GenomeError::InvalidMutatorLocus(
            MutatorLocusError::ZeroUnaryWeight
        ))
    );
}

#[test]
fn explicit_v1_to_v2_migration_rule_is_stable_and_idempotent_on_v2_input() {
    let v1_genome = base_genome();
    let v1_bytes = v1_genome.encode().unwrap();
    let v2_bytes = Genome::migrate_v1_to_v2(&v1_bytes).unwrap();
    assert_eq!(&v2_bytes[4..6], &FORMAT_VERSION_V2.to_le_bytes());
    let v2_genome = Genome::decode(&v2_bytes).unwrap();
    assert_eq!(v2_genome.mutator_locus(), Some(MutatorLocus::default()));
    assert_eq!(v2_genome.effective_mutator_locus(), MutatorLocus::default());
    assert_eq!(v2_genome.encode().unwrap(), v2_bytes);
    assert_eq!(v1_genome.encode_v2().unwrap(), v2_bytes);
    assert_eq!(v1_genome.to_v2().encode().unwrap(), v2_bytes);
    assert_eq!(
        Genome::decode(&v1_bytes).unwrap(),
        v1_genome,
        "v1 bytes are read unchanged without silent rewrite"
    );
    assert_eq!(
        Genome::decode_v1(&v2_bytes),
        Err(GenomeError::NotV1Genome { actual: 2 })
    );
    assert_eq!(
        Genome::migrate_v1_to_v2(&v2_bytes),
        Err(GenomeError::NotV1Genome { actual: 2 })
    );

    // Migrated v2 bytes are canonical for the content-addressed store.
    let mut store = GenomeStore::new();
    let id = store.intern(&v2_bytes).unwrap();
    assert_eq!(store.get(id), Some(&v2_genome));
    assert_eq!(store.get_bytes(id), Some(v2_bytes.as_slice()));
    assert_ne!(
        id,
        store.intern(&v1_bytes).unwrap(),
        "legacy v1 and explicit v2 default-locus genomes have distinct digests"
    );
}

#[test]
fn malformed_v2_mutator_blocks_are_rejected_without_panic() {
    let genome = assemble(MUTATOR_ASM).unwrap();
    let valid = genome.encode().unwrap();
    let block_start = valid.len() - (4 + 2 + 4 + 2 + MUTATION_KIND_COUNT * 2);
    assert_eq!(&valid[block_start..block_start + 4], &LOCUS_BLOCK_MAGIC);

    let mut bad_magic = valid.clone();
    bad_magic[block_start] = b'X';
    assert_eq!(
        Genome::decode(&bad_magic),
        Err(GenomeError::InvalidMutatorBlockMagic)
    );

    let mut bad_version = valid.clone();
    bad_version[block_start + 4..block_start + 6].copy_from_slice(&9u16.to_le_bytes());
    assert_eq!(
        Genome::decode(&bad_version),
        Err(GenomeError::UnsupportedMutatorBlockVersion(9))
    );

    let mut bad_fidelity = valid.clone();
    bad_fidelity[block_start + 6..block_start + 10]
        .copy_from_slice(&(FIDELITY_SCALE + 1).to_le_bytes());
    assert!(matches!(
        Genome::decode(&bad_fidelity),
        Err(GenomeError::InvalidMutatorLocus(
            MutatorLocusError::FidelityOutOfRange(_)
        ))
    ));

    let mut zero_weights = valid.clone();
    for index in 0..MUTATION_KIND_COUNT {
        let offset = block_start + 12 + index * 2;
        zero_weights[offset..offset + 2].copy_from_slice(&0u16.to_le_bytes());
    }
    assert_eq!(
        Genome::decode(&zero_weights),
        Err(GenomeError::InvalidMutatorLocus(
            MutatorLocusError::ZeroUnaryWeight
        ))
    );

    let mut trailing = valid.clone();
    trailing.push(0);
    assert!(matches!(
        Genome::decode(&trailing),
        Err(GenomeError::TrailingBytes(_))
    ));
    for cut in 0..valid.len() {
        assert!(Genome::decode(&valid[..cut]).is_err());
    }
}

#[test]
fn mutation_profile_mapping_and_fidelity_formulas_are_exact() {
    let lhs = MutatorLocus::weighted(0, [1, 2, 3, 4, 5, 6, 7, 8, 9], 4);
    lhs.validate().unwrap();
    let unary_total = lhs.unary_weight();
    assert_eq!(unary_total, 45);
    assert_eq!(lhs.total_weight(false), 45);
    assert_eq!(lhs.total_weight(true), 49);

    let mut counts = [0u64; MUTATION_KIND_COUNT];
    let mut crossover = 0u64;
    for draw in 0..lhs.total_weight(true) {
        match lhs.choice_for_draw(draw, true).unwrap() {
            MutationChoice::Kind(kind) => counts[kind.index()] += 1,
            MutationChoice::Crossover => crossover += 1,
        }
    }
    assert_eq!(counts, [1, 2, 3, 4, 5, 6, 7, 8, 9]);
    assert_eq!(crossover, 4);
    assert_eq!(lhs.choice_for_draw(45, false), None);
    assert_eq!(
        lhs.choice_for_draw(45, true),
        Some(MutationChoice::Crossover)
    );
    assert_eq!(lhs.choice_for_draw(49, true), None);

    let default = MutatorLocus::default();
    assert!(default.validate().is_ok());
    assert_eq!(default.effective_mutation_rate_ppm(1_000_000), 1_000_000);
    let half = MutatorLocus::uniform(FIDELITY_SCALE / 2);
    assert_eq!(half.effective_mutation_rate_ppm(1_000_000), 500_000);
    let perfect = MutatorLocus::uniform(FIDELITY_SCALE);
    assert_eq!(perfect.effective_mutation_rate_ppm(1_000_000), 0);
    assert_eq!(perfect.effective_mutation_rate_ppm(20_000), 0);
    assert!(
        half.effective_mutation_rate_ppm(20_000) <= default.effective_mutation_rate_ppm(20_000)
    );
    assert_eq!(default.fidelity_cost_raw(8_192), 0);
    assert_eq!(half.fidelity_cost_raw(8_192), 4_096);
    assert_eq!(perfect.fidelity_cost_raw(8_192), 8_192);
    // Any positive fidelity has a measurable >= 1 raw cost.
    assert_eq!(MutatorLocus::uniform(1).fidelity_cost_raw(1), 1);
    assert!(lhs.select(&mut SplitMix64::new(9), true).is_some());
}

#[test]
fn mutations_inherit_the_mutator_locus_and_crossover_uses_primary_parent() {
    let locus = MutatorLocus::weighted(40_000, [1, 2, 3, 4, 5, 6, 7, 8, 9], 2);
    let parent = base_genome().with_mutator_locus(locus);
    let other_locus = MutatorLocus::weighted(0, [9, 8, 7, 6, 5, 4, 3, 2, 1], 0);
    let donor = assemble("GENE Donor\n    HALT\nEND\n")
        .unwrap()
        .with_mutator_locus(other_locus);
    let mut rng = SplitMix64::new(0x5151);
    for kind in MutationKind::ALL {
        let child = parent.mutate(kind, &mut rng);
        assert_eq!(child.mutator_locus(), Some(locus), "kind {kind:?}");
        assert!(child.validate().is_ok());
        let bytes = child.encode().unwrap();
        assert_eq!(&bytes[4..6], &FORMAT_VERSION_V2.to_le_bytes());
        assert_eq!(Genome::decode(&bytes).unwrap(), child);
        assert!(disassemble(&child).contains("MUTATOR"));
    }
    let crossed = parent.mutate_crossover(&donor, &mut rng);
    assert_eq!(crossed.mutator_locus(), Some(locus));
    assert!(crossed.validate().is_ok());
    let exchanged = parent.mutate_fragment_exchange(&donor, &mut rng);
    assert_eq!(exchanged.mutator_locus(), Some(locus));
    assert!(exchanged.validate().is_ok());
    let doubled = parent.mutate_genome_duplication();
    assert_eq!(doubled.mutator_locus(), Some(locus));
    assert!(doubled.validate().is_ok());
    let random = parent.mutate_random(&mut rng);
    assert_eq!(random.mutator_locus(), Some(locus));
    assert!(random.validate().is_ok());
}

#[test]
fn genome_format_descriptor_documents_vgen_v2() {
    let descriptor = genome_format_descriptor();
    assert_eq!(descriptor.format_version_v1, 1);
    assert_eq!(descriptor.format_version_v2, 2);
    assert_eq!(descriptor.isa_version, 1);
    assert_eq!(descriptor.mutator_block_magic, *b"MUT1");
    assert_eq!(descriptor.mutator_block_version, 1);
    assert_eq!(descriptor.mutation_kind_count, 9);
    assert_eq!(descriptor.default_weights, [1; 9]);
    assert_eq!(descriptor.fidelity_scale, 65_536);
    assert!(descriptor.weighted_crossover_hook);
    for (kind, name) in MutationKind::ALL.iter().zip(descriptor.mutation_kind_names) {
        assert_eq!(mutation_kind_name(*kind), name);
        assert_eq!(
            kind.index(),
            MutationKind::ALL.iter().position(|k| k == kind).unwrap()
        );
        assert_eq!(MutationKind::from_index(kind.index()), Some(*kind));
    }
    assert_eq!(mutation_choice_name(MutationChoice::Crossover), "crossover");
}

proptest! {
    #[test]
    fn proptest_v2_mutations_always_produce_valid_decodable_genomes(
        fidelity in 0u32..=FIDELITY_SCALE,
        base_weight in 1u16..=40,
        weights_raw in prop::collection::vec(0u16..=40, MUTATION_KIND_COUNT),
        crossover in 0u16..=40,
        seed in any::<u64>(),
        steps in 1usize..=20,
    ) {
        let mut weights = [0u16; MUTATION_KIND_COUNT];
        weights[0] = base_weight;
        for (slot, extra) in weights.iter_mut().skip(1).zip(weights_raw) {
            *slot = extra;
        }
        let locus = MutatorLocus::weighted(fidelity, weights, crossover);
        let mut genome = assemble(BASE_ASM).unwrap().with_mutator_locus(locus);
        let donor = assemble("GENE D\n    HALT\nEND\n").unwrap();
        let mut rng = SplitMix64::new(seed);
        for step in 0..steps {
            let choice = step % 11;
            genome = match choice {
                0..=8 => genome.mutate(MutationKind::ALL[choice], &mut rng),
                9 => genome.mutate_crossover(&donor, &mut rng),
                _ => genome.mutate_random(&mut rng),
            };
            prop_assert_eq!(genome.mutator_locus(), Some(locus));
            prop_assert!(genome.validate().is_ok());
            prop_assert!(genome.instruction_count() <= MAX_INSTRUCTIONS);
            prop_assert!(genome.genes.len() <= MAX_GENES);
            let bytes = genome.encode().unwrap();
            prop_assert_eq!(&bytes[4..6], &FORMAT_VERSION_V2.to_le_bytes());
            let decoded = Genome::decode(&bytes).unwrap();
            prop_assert_eq!(decoded.clone(), genome.clone());
            let text = disassemble(&decoded);
            prop_assert_eq!(assemble(&text).unwrap(), decoded);
        }
    }
}

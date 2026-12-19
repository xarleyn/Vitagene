//! Heritable neutral KIN1 identity cassette tests (VIT-157).

use vitagene_genome::*;

fn base_genome() -> Genome {
    assemble("GENE A\n    HALT\nEND\n").unwrap()
}

fn with_noncoding(noncoding: Vec<u8>) -> Genome {
    let mut genome = base_genome();
    genome.noncoding = noncoding;
    genome
}

fn sample_kin() -> Kin1Cassette {
    Kin1Cassette::from_loci([1, 2, 3, 4, 5, 6, 7, 8])
}

fn sample_phn1() -> PhenotypeV1 {
    PhenotypeV1 {
        pigment_warm: 32768,
        pigment_cool: 49152,
        pigment_dark: 4096,
        pigment_sat: 49152,
        wall_thickness: 16384,
        wall_waviness: 8192,
        shape_class: 2,
        shape_param: 1000,
    }
}

#[test]
fn kin1_layout_and_roundtrip() {
    assert_eq!(KIN1_MAGIC, *b"KIN1");
    assert_eq!(KIN1_VERSION, 1);
    assert_eq!(KIN1_FLAGS_V1, 0);
    assert_eq!(KIN1_LOCI, 8);
    assert_eq!(KIN1_CASSETTE_LEN, 22);
    assert_eq!(KIN1_CASSETTE_LEN, 4 + 1 + 1 + 8 * 2);

    let cassette = sample_kin();
    assert_eq!(cassette.loci(), [1, 2, 3, 4, 5, 6, 7, 8]);
    assert!(!cassette.is_default());

    let bytes = cassette.encode();
    assert_eq!(bytes.len(), 22);
    assert_eq!(&bytes[0..4], b"KIN1");
    assert_eq!(bytes[4], 1);
    assert_eq!(bytes[5], 0);
    for (index, locus) in [1u16, 2, 3, 4, 5, 6, 7, 8].into_iter().enumerate() {
        let at = 6 + index * 2;
        assert_eq!(&bytes[at..at + 2], &locus.to_le_bytes());
    }
    assert_eq!(cassette.to_bytes(), bytes);
    assert_eq!(cassette.format_hex(), expected_hex(&bytes));

    let decoded = Kin1Cassette::decode_from_noncoding(&bytes).unwrap();
    assert_eq!(decoded, cassette);
    let genome = with_noncoding(bytes.to_vec());
    assert_eq!(Kin1Cassette::decode(&genome), Some(cassette));
    assert_eq!(genome.kin1(), Some(cassette));

    let default = Kin1Cassette::default();
    assert!(default.is_default());
    assert_eq!(default.loci(), KIN1_DEFAULT_LOCI);
    assert_eq!(
        Kin1Cassette::from_loci(KIN1_DEFAULT_LOCI).encode(),
        default.encode()
    );
    assert_eq!(
        Kin1Cassette::decode_from_noncoding(&default.encode()),
        Some(default)
    );

    // Trailing bytes outside the cassette are ignored.
    let mut with_tail = bytes.to_vec();
    with_tail.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
    assert_eq!(
        Kin1Cassette::decode_from_noncoding(&with_tail),
        Some(cassette)
    );
}

fn expected_hex(bytes: &[u8]) -> String {
    let mut out = String::new();
    for byte in bytes {
        out.push_str(&format!("{byte:02X}"));
    }
    out
}

#[test]
fn kin1_coexists_with_leading_phn1_cassette() {
    let phenotype = sample_phn1();
    let kin = sample_kin();
    let phn1 = phenotype.encode_cassette();

    // Helper preserves PHN1 at offset 0 and installs KIN1 right after it.
    let combined = kin.prepend_to_noncoding(&phn1);
    assert_eq!(combined.len(), PHN1_CASSETTE_LEN + KIN1_CASSETTE_LEN);
    assert_eq!(&combined[..PHN1_CASSETTE_LEN], &phn1);
    assert_eq!(&combined[PHN1_CASSETTE_LEN..], &kin.encode());
    assert_eq!(PhenotypeV1::decode_cassette(&combined), Some(phenotype));
    assert_eq!(Kin1Cassette::decode_from_noncoding(&combined), Some(kin));
    assert_eq!(with_kin1_cassette(&phn1, &kin), combined);

    // Both decode from the same genome; trailing bytes stay ignored.
    let mut tail = combined.clone();
    tail.extend_from_slice(&[0x01, 0x02, 0x03]);
    let genome = with_noncoding(tail.clone());
    assert_eq!(genome.phenotype(), phenotype);
    assert_eq!(Kin1Cassette::decode(&genome), Some(kin));
    assert_eq!(Kin1Cassette::decode_from_noncoding(&tail), Some(kin));

    // Replacing an existing KIN1 after PHN1 replaces only the 22-byte slot.
    let replacement = Kin1Cassette::from_loci([9, 8, 7, 6, 5, 4, 3, 2]);
    let replaced = replacement.prepend_to_noncoding(&tail);
    assert_eq!(replaced.len(), tail.len());
    assert_eq!(&replaced[..PHN1_CASSETTE_LEN], &phn1);
    assert_eq!(
        &replaced[PHN1_CASSETTE_LEN..PHN1_CASSETTE_LEN + KIN1_CASSETTE_LEN],
        &replacement.encode()
    );
    assert_eq!(
        &replaced[PHN1_CASSETTE_LEN + KIN1_CASSETTE_LEN..],
        &[0x01, 0x02, 0x03]
    );
    assert_eq!(PhenotypeV1::decode_cassette(&replaced), Some(phenotype));
    assert_eq!(
        Kin1Cassette::decode_from_noncoding(&replaced),
        Some(replacement)
    );

    // PHN1-only genomes still have no KIN1; KIN1-only genomes get no PHN1.
    assert_eq!(Kin1Cassette::decode_from_noncoding(&phn1), None);
    assert_eq!(PhenotypeV1::decode_cassette(&kin.encode()), None);

    // Assembler/disassembler round-trip preserves PHN1||KIN1 raw bytes.
    let genome = with_noncoding(combined.clone());
    let text = disassemble(&genome);
    let reassembled = assemble(&text).unwrap();
    assert_eq!(reassembled.noncoding, combined);
    assert_eq!(reassembled.phenotype(), phenotype);
    assert_eq!(reassembled.kin1(), Some(kin));

    // Builder helper on Genome matches free helper.
    let built = base_genome().with_kin1_cassette(&kin);
    assert_eq!(built.kin1(), Some(kin));
    assert_eq!(built.noncoding, kin.encode());
}

#[test]
fn kin1_absent_invalid_or_truncated_returns_none() {
    let valid = sample_kin().encode();

    // Absent / legacy payload.
    assert_eq!(Kin1Cassette::decode_from_noncoding(&[]), None);
    assert_eq!(
        Kin1Cassette::decode(&with_noncoding(vec![0xAA, 0xBB])),
        None
    );

    // Truncated cassette (length < 22).
    for len in 0..KIN1_CASSETTE_LEN {
        assert_eq!(
            Kin1Cassette::decode_from_noncoding(&valid[..len]),
            None,
            "truncated length {len}"
        );
    }

    // Wrong magic.
    let mut wrong_magic = valid;
    wrong_magic[0..4].copy_from_slice(b"KIN2");
    assert_eq!(Kin1Cassette::decode_from_noncoding(&wrong_magic), None);

    // Unknown version.
    let mut bad_version = valid;
    bad_version[4] = KIN1_VERSION + 1;
    assert_eq!(Kin1Cassette::decode_from_noncoding(&bad_version), None);

    // Non-zero reserved flags.
    let mut bad_flags = valid;
    bad_flags[5] = 1;
    assert_eq!(Kin1Cassette::decode_from_noncoding(&bad_flags), None);

    // Magic in the middle of arbitrary bytes is not scanned/recognized.
    let mut embedded = vec![0x00, 0x11, 0x22];
    embedded.extend_from_slice(&valid);
    assert_eq!(Kin1Cassette::decode_from_noncoding(&embedded), None);

    // PHN1 followed by a truncated KIN1 is invalid, but PHN1 still decodes.
    let phn1 = sample_phn1().encode_cassette();
    let mut truncated_after_phn1 = phn1.to_vec();
    truncated_after_phn1.extend_from_slice(&valid[..KIN1_CASSETTE_LEN - 1]);
    assert_eq!(
        Kin1Cassette::decode_from_noncoding(&truncated_after_phn1),
        None
    );
    assert_eq!(
        PhenotypeV1::decode_cassette(&truncated_after_phn1),
        Some(sample_phn1())
    );

    // Oversized noncoding is rejected without panicking.
    let mut oversized = valid.to_vec();
    oversized.resize(MAX_NONCODING_BYTES + 1, 0);
    assert_eq!(Kin1Cassette::decode_from_noncoding(&oversized), None);

    // Explicit installation truncates only the tail to stay within bounds.
    let max_tail = vec![0xAB; MAX_NONCODING_BYTES];
    let bounded = sample_kin().prepend_to_noncoding(&max_tail);
    assert_eq!(bounded.len(), MAX_NONCODING_BYTES);
    assert_eq!(
        Kin1Cassette::decode_from_noncoding(&bounded),
        Some(sample_kin())
    );

    // Invalid decode is not a genome error: the raw bytes still validate and
    // round-trip through the canonical genome format.
    let genome = with_noncoding(truncated_after_phn1);
    assert!(genome.validate().is_ok());
    let bytes = genome.encode().unwrap();
    assert_eq!(Genome::decode(&bytes).unwrap(), genome);
}

#[test]
fn kin1_similarity_is_floored_q16_and_symmetric() {
    let a = Kin1Cassette::from_loci([1, 2, 3, 4, 5, 6, 7, 8]);
    let same = Kin1Cassette::from_loci([1, 2, 3, 4, 5, 6, 7, 8]);
    let zero = Kin1Cassette::from_loci([9, 10, 11, 12, 13, 14, 15, 16]);
    let half = Kin1Cassette::from_loci([1, 2, 3, 4, 9, 10, 11, 12]);

    assert_eq!(a.similarity_q16(&same), Q16_ONE);
    assert_eq!(a.similarity_q16(&same), 65_536);
    assert_eq!(a.similarity_q16(&zero), 0);
    assert_eq!(a.similarity_q16(&half), 32_768);

    for matched in 0..=KIN1_LOCI {
        let mut loci = [99u16; KIN1_LOCI];
        for (index, locus) in loci.iter_mut().enumerate().take(matched) {
            *locus = a.loci()[index];
        }
        let b = Kin1Cassette::from_loci(loci);
        let expected = (matched as i32 * Q16_ONE) / KIN1_LOCI as i32;
        assert_eq!(a.similarity_q16(&b), expected, "matched {matched}");
        assert_eq!(b.similarity_q16(&a), expected, "symmetry {matched}");
    }

    // Default cassettes are identical to each other.
    assert_eq!(
        Kin1Cassette::default().similarity_q16(&Kin1Cassette::default()),
        Q16_ONE
    );
}

#[test]
fn kin1_identity_digest_is_deterministic_and_distinct() {
    let a = sample_kin();
    let b = Kin1Cassette::from_loci([1, 2, 3, 4, 5, 6, 7, 9]);
    let c = Kin1Cassette::from_loci([9, 2, 3, 4, 5, 6, 7, 8]);

    assert_eq!(a.identity_hash(), a.digest());
    assert_eq!(a.digest(), sample_kin().digest());
    assert_ne!(a.digest(), b.digest());
    assert_ne!(a.digest(), c.digest());
    assert_ne!(Kin1Cassette::default().digest(), a.digest());
    assert_eq!(
        KIN1_IDENTITY_HASH_DOMAIN,
        b"vitagene-kin1-identity-v1".as_slice()
    );

    // Digest depends only on the 16 alleles/canonical 22 bytes, not on the
    // surrounding noncoding payload or genome genes.
    let mut payload = a.encode().to_vec();
    payload.extend_from_slice(&[0xFF, 0xEE, 0xDD]);
    assert_eq!(Kin1Cassette::decode_from_noncoding(&payload), Some(a));
    let genome_with_tail = with_noncoding(payload);
    assert_eq!(genome_with_tail.kin1().unwrap().digest(), a.digest());
}

#[test]
fn kin1_survives_standard_mutations_and_never_arises_spontaneously() {
    let kin = sample_kin();
    let mut parent = with_noncoding(kin.encode().to_vec());
    parent.mutator = Some(MutatorLocus::uniform(DEFAULT_FIDELITY_Q16));
    let parent_noncoding = parent.noncoding.clone();

    for kind in MutationKind::ALL {
        let child = parent.mutate(kind, &mut SplitMix64::new(0x51A7));
        assert_eq!(
            child.noncoding, parent_noncoding,
            "standard {kind:?} must preserve KIN1 bytes"
        );
        assert_eq!(child.kin1(), Some(kin), "{kind:?}");
        assert_eq!(child.kin1().unwrap().similarity_q16(&kin), Q16_ONE);
    }
    for seed in 0..32u64 {
        let child = parent.mutate_random(&mut SplitMix64::new(seed));
        assert_eq!(child.noncoding, parent_noncoding);
        assert_eq!(child.kin1(), Some(kin));
    }

    // Genome without KIN1 never acquires one through standard unary mutations,
    // mutate_kin1_locus, or probability helpers.
    let plain = base_genome();
    let plain_noncoding = plain.noncoding.clone();
    for kind in MutationKind::ALL {
        let child = plain.mutate(kind, &mut SplitMix64::new(7));
        assert_eq!(child.noncoding, plain_noncoding);
        assert_eq!(Kin1Cassette::decode(&child), None);
    }
    for seed in 0..16u64 {
        let child = plain.mutate_kin1_locus(&mut SplitMix64::new(seed));
        assert_eq!(child, plain);
        let child =
            plain.mutate_kin1_with_probability(KIN1_MUTATION_PPM_SCALE, &mut SplitMix64::new(seed));
        assert_eq!(child, plain);
        let child = plain.mutate_random_with_kin1_probability(
            KIN1_MUTATION_PPM_SCALE,
            &mut SplitMix64::new(seed),
        );
        assert_eq!(Kin1Cassette::decode(&child), None);
    }

    // No RNG consumed when there is nothing to target.
    let mut calls = 0u64;
    let mut rng = FnRng(|| {
        calls += 1;
        0
    });
    assert_eq!(plain.mutate_kin1_locus(&mut rng), plain);
    assert_eq!(
        plain.mutate_kin1_with_probability(KIN1_MUTATION_PPM_SCALE, &mut rng),
        plain
    );
    assert_eq!(calls, 0, "missing KIN1 must not draw RNG");

    // Genomes with PHN1 + KIN1 keep both under standard mutations.
    let phenotype = sample_phn1();
    let combined = kin.prepend_to_noncoding(&phenotype.encode_cassette());
    let parent = with_noncoding(combined.clone());
    for kind in MutationKind::ALL {
        let child = parent.mutate(kind, &mut SplitMix64::new(11));
        assert_eq!(child.noncoding, combined, "{kind:?}");
        assert_eq!(child.phenotype(), phenotype);
        assert_eq!(child.kin1(), Some(kin));
    }
}

#[test]
fn kin1_locus_mutation_changes_one_allele_deterministically() {
    let phenotype = sample_phn1();
    let kin = sample_kin();
    let combined = kin.prepend_to_noncoding(&phenotype.encode_cassette());
    let parent = with_noncoding(combined.clone());
    let parent_digest = kin.digest();

    let child_a = parent.mutate_kin1_locus(&mut SplitMix64::new(123));
    let child_b = parent.mutate_kin1_locus(&mut SplitMix64::new(123));
    assert_eq!(child_a, child_b);
    assert!(child_a.validate().is_ok());
    assert_eq!(child_a.genes, parent.genes);
    assert_eq!(child_a.constants, parent.constants);
    assert_eq!(child_a.mutator, parent.mutator);
    assert_eq!(child_a.phenotype(), phenotype);
    assert_eq!(
        &child_a.noncoding[..PHN1_CASSETTE_LEN],
        &combined[..PHN1_CASSETTE_LEN]
    );

    let child_kin = child_a.kin1().expect("child must keep a valid KIN1");
    assert_ne!(child_kin, kin);
    let mut changed = 0usize;
    for (old, new) in kin.loci().into_iter().zip(child_kin.loci()) {
        if old != new {
            changed += 1;
        }
    }
    assert_eq!(changed, 1, "exactly one allele must change");
    assert_ne!(child_kin.digest(), parent_digest);
    assert_eq!(
        parent.kin1().unwrap().similarity_q16(&child_kin),
        (7 * Q16_ONE) / KIN1_LOCI as i32
    );

    // Every locus can be hit and every mutation actually changes the allele.
    let mut seen_loci = [false; KIN1_LOCI];
    for seed in 0..256u64 {
        let child = parent.mutate_kin1_locus(&mut SplitMix64::new(seed));
        let child_kin = child.kin1().unwrap();
        assert_ne!(child_kin, kin);
        let mut changed_index = None;
        let mut changes = 0usize;
        for (index, (old, new)) in kin.loci().into_iter().zip(child_kin.loci()).enumerate() {
            if old != new {
                changed_index = Some(index);
                changes += 1;
            }
        }
        assert_eq!(changes, 1);
        seen_loci[changed_index.unwrap()] = true;
    }
    assert!(seen_loci.iter().all(|seen| *seen), "all loci reachable");

    // Probability helper: zero = clone without RNG; >= scale = always mutate.
    let mut calls = 0u64;
    let mut rng = FnRng(|| {
        calls += 1;
        42
    });
    assert_eq!(parent.mutate_kin1_with_probability(0, &mut rng), parent);
    assert_eq!(calls, 0);
    for ppm in [
        KIN1_MUTATION_PPM_SCALE,
        KIN1_MUTATION_PPM_SCALE + 1,
        u32::MAX,
    ] {
        let child = parent.mutate_kin1_with_probability(ppm, &mut SplitMix64::new(3));
        assert_ne!(child, parent);
        assert_ne!(child.kin1(), Some(kin));
        assert_eq!(child.phenotype(), phenotype);
    }

    let mut hits = 0;
    let mut misses = 0;
    for seed in 0..128u64 {
        let child = parent.mutate_kin1_with_probability(500_000, &mut SplitMix64::new(seed));
        if child == parent {
            misses += 1;
            assert_eq!(child.noncoding, parent.noncoding);
        } else {
            hits += 1;
            assert_eq!(child.kin1().unwrap().similarity_q16(&kin), 57_344);
        }
        assert!(child.validate().is_ok());
    }
    assert!(hits > 0 && misses > 0);

    // Combined helpers retarget only when KIN1 exists; legacy genomes keep
    // the exact ordinary mutation.
    let with_kin = parent.mutate_with_kin1_probability(
        MutationKind::Point,
        KIN1_MUTATION_PPM_SCALE,
        &mut SplitMix64::new(5),
    );
    assert_eq!(with_kin.kin1().unwrap().similarity_q16(&kin), 57_344);
    let legacy_mutated =
        parent.mutate_with_kin1_probability(MutationKind::Point, 0, &mut SplitMix64::new(5));
    assert_eq!(legacy_mutated, parent.mutate_point(&mut SplitMix64::new(5)));
    let plain = base_genome();
    assert_eq!(
        plain.mutate_with_kin1_probability(
            MutationKind::Point,
            KIN1_MUTATION_PPM_SCALE,
            &mut SplitMix64::new(5)
        ),
        plain.mutate_point(&mut SplitMix64::new(5))
    );
}

#[test]
fn kin1_crossover_recombines_alleles_and_preserves_phn1_layout() {
    let a = Kin1Cassette::from_loci([1, 1, 1, 1, 1, 1, 1, 1]);
    let b = Kin1Cassette::from_loci([2, 2, 2, 2, 2, 2, 2, 2]);
    let phenotype_a = sample_phn1();
    let phenotype_b = PhenotypeV1 {
        shape_class: 4,
        pigment_warm: 1234,
        ..PhenotypeV1::default()
    };
    let noncoding_a = a.prepend_to_noncoding(&phenotype_a.encode_cassette());
    let noncoding_b = b.prepend_to_noncoding(&phenotype_b.encode_cassette());
    let parent_a = with_noncoding(noncoding_a.clone());
    let parent_b = with_noncoding(noncoding_b.clone());

    let mut saw_prefix_a_suffix_b = false;
    let mut saw_pure = false;
    for seed in 0..64u64 {
        let child_a = parent_a.mutate_crossover(&parent_b, &mut SplitMix64::new(seed));
        let child_b = parent_a.mutate_crossover(&parent_b, &mut SplitMix64::new(seed));
        assert_eq!(child_a, child_b);
        assert!(child_a.validate().is_ok());
        let child_kin = child_a.kin1().unwrap();
        let loci = child_kin.loci();

        // Single split point: prefix from A (all 1), suffix from B (all 2).
        let split = loci.iter().take_while(|locus| **locus == 1).count();
        assert!(loci[..split].iter().all(|locus| *locus == 1));
        assert!(loci[split..].iter().all(|locus| *locus == 2));
        if split > 0 && split < KIN1_LOCI {
            saw_prefix_a_suffix_b = true;
        }
        if split == 0 || split == KIN1_LOCI {
            saw_pure = true;
        }

        // PHN1 layout comes from one whole parent, so both cassettes decode.
        let ph = child_a.phenotype();
        assert!(ph == phenotype_a || ph == phenotype_b);
        assert_eq!(ph, child_a.phenotype());
        assert_eq!(parent_a.noncoding, noncoding_a);
        assert_eq!(parent_b.noncoding, noncoding_b);
    }
    assert!(saw_prefix_a_suffix_b, "crossover must mix KIN1 alleles");
    assert!(saw_pure, "some splits inherit a pure parental cassette");

    // With only one parent carrying KIN1 the child noncoding is copied from a
    // single parent as before (no spontaneous mixing).
    let plain_parent = with_noncoding(vec![0xAA, 0xBB]);
    for seed in 0..16u64 {
        let child = parent_a.mutate_crossover(&plain_parent, &mut SplitMix64::new(seed));
        assert!(
            child.noncoding == noncoding_a || child.noncoding == plain_parent.noncoding,
            "legacy noncoding inheritance preserved"
        );
    }

    // Legacy crossover without KIN1 keeps noncoding selection unchanged.
    let legacy_a = with_noncoding(vec![1, 2, 3]);
    let legacy_b = with_noncoding(vec![4, 5, 6]);
    for seed in 0..16u64 {
        let child = legacy_a.mutate_crossover(&legacy_b, &mut SplitMix64::new(seed));
        assert!(child.noncoding == legacy_a.noncoding || child.noncoding == legacy_b.noncoding);
    }
}

#[test]
fn kin1_fragment_exchange_transfers_contiguous_alleles_or_whole_cassette() {
    let recipient_kin = Kin1Cassette::from_loci([10, 10, 10, 10, 10, 10, 10, 10]);
    let donor_kin = Kin1Cassette::from_loci([20, 20, 20, 20, 20, 20, 20, 20]);
    let phenotype = sample_phn1();
    let recipient_noncoding = recipient_kin.prepend_to_noncoding(&phenotype.encode_cassette());
    let recipient = with_noncoding(recipient_noncoding.clone());
    let donor = with_noncoding(donor_kin.encode().to_vec());

    let mut saw_partial = false;
    for seed in 0..64u64 {
        let child = recipient.mutate_fragment_exchange(&donor, &mut SplitMix64::new(seed));
        let child_kin = child.kin1().unwrap();
        let loci = child_kin.loci();

        // Recipient alleles are 10, transferred donor alleles are 20; the
        // donor contribution is one contiguous block of loci.
        let mut in_donor = false;
        let mut left_donor = false;
        let mut donor_count = 0usize;
        for locus in loci {
            assert!(locus == 10 || locus == 20, "unexpected allele {locus}");
            if locus == 20 {
                assert!(!left_donor, "donor block must be contiguous");
                in_donor = true;
                donor_count += 1;
            } else if in_donor {
                left_donor = true;
            }
        }
        assert!(donor_count >= 1, "HGT must transfer at least one locus");
        if donor_count < KIN1_LOCI {
            saw_partial = true;
        }
        assert_eq!(child.phenotype(), phenotype, "recipient PHN1 stays intact");
        assert!(child.validate().is_ok());
        assert_eq!(donor.noncoding, donor_kin.encode());
        assert_eq!(recipient.noncoding, recipient_noncoding);
    }
    assert!(saw_partial, "HGT produces mosaic KIN1");

    // Recipient without KIN1 acquires the donor cassette through HGT.
    let plain = with_noncoding(vec![0xAA, 0xBB]);
    let acquired = plain.mutate_fragment_exchange(&donor, &mut SplitMix64::new(9));
    assert_eq!(acquired.kin1(), Some(donor_kin));
    assert_eq!(
        &acquired.noncoding[..KIN1_CASSETTE_LEN],
        &donor_kin.encode()
    );
    assert_eq!(&acquired.noncoding[KIN1_CASSETTE_LEN..], &[0xAA, 0xBB]);
    assert_eq!(plain.noncoding, vec![0xAA, 0xBB]);

    // Donor without KIN1 leaves recipient noncoding untouched.
    let legacy_donor = with_noncoding(vec![0xCC]);
    for seed in 0..16u64 {
        let child = recipient.mutate_fragment_exchange(&legacy_donor, &mut SplitMix64::new(seed));
        assert_eq!(child.noncoding, recipient_noncoding);
        assert_eq!(child.kin1(), Some(recipient_kin));
    }
}

#[test]
fn kin1_offspring_with_unchanged_cassette_recognizes_as_kin() {
    let kin = sample_kin();
    let parent = with_noncoding(kin.encode().to_vec());
    let offspring = parent.mutate_point(&mut SplitMix64::new(77));
    assert_eq!(offspring.kin1(), parent.kin1());
    assert_eq!(
        offspring
            .kin1()
            .unwrap()
            .similarity_q16(&parent.kin1().unwrap()),
        Q16_ONE
    );
    assert_eq!(
        offspring.kin1().unwrap().digest(),
        parent.kin1().unwrap().digest()
    );
}

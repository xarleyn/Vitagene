//! PHN1 phenotype cassette decode/encode, digest and mutation tests (VIT-82).

use proptest::prelude::*;
use vitagene_genome::*;

const BASE_ASM: &str = "\
GENE Metabolize
    SENSE NUTRIENTS -> R0
    HALT
END
";

/// Golden PHN1 cassette:
/// warm=0x1234, cool=0x5678, dark=0x9ABC, sat=0xDEF0,
/// wall_thickness=0x0F1E, wall_waviness=0x2D3C, shape_class=3 (Rod),
/// shape_param=0x4B5A.
const GOLDEN_CASSETTE: [u8; PHN1_CASSETTE_LEN] = [
    b'P', b'H', b'N', b'1', // magic
    1, 0, // version, flags
    0x34, 0x12, // pigment_warm
    0x78, 0x56, // pigment_cool
    0xBC, 0x9A, // pigment_dark
    0xF0, 0xDE, // pigment_sat
    0x1E, 0x0F, // wall_thickness
    0x3C, 0x2D, // wall_waviness
    3,    // shape_class
    0x5A, 0x4B, // shape_param
    0, 0, // reserved
];

const GOLDEN_CASSETTE_HEX: &str = "50484e31010034127856bc9af0de1e0f3c2d035a4b0000";

const GOLDEN_FIELDS: [u8; PHENOTYPE_DECODED_FIELDS_LEN] = [
    0x34, 0x12, 0x78, 0x56, 0xBC, 0x9A, 0xF0, 0xDE, 0x1E, 0x0F, 0x3C, 0x2D, 3, 0x5A, 0x4B,
];

const GOLDEN_DIGEST_HEX: &str = "d7ccd9be7a7662cb0000eced63aff2a24fa074dbe0076c86ba34f904a1da8361";
const DEFAULT_DIGEST_HEX: &str = "06488b523a6363aca43767e1b700e6d80dd6bc606dcd4e1548de104dc4b0d612";

fn golden_phenotype() -> PhenotypeV1 {
    PhenotypeV1 {
        pigment_warm: 0x1234,
        pigment_cool: 0x5678,
        pigment_dark: 0x9ABC,
        pigment_sat: 0xDEF0,
        wall_thickness: 0x0F1E,
        wall_waviness: 0x2D3C,
        shape_class: 3,
        shape_param: 0x4B5A,
    }
}

fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0F) as usize] as char);
    }
    out
}

fn base_genome() -> Genome {
    assemble(BASE_ASM).unwrap()
}

fn genome_with_noncoding(noncoding: Vec<u8>) -> Genome {
    let mut genome = base_genome();
    genome.noncoding = noncoding;
    genome
}

fn valid_phn1_header() -> [u8; PHN1_CASSETTE_LEN] {
    let mut bytes = [0u8; PHN1_CASSETTE_LEN];
    bytes[0..4].copy_from_slice(&PHN1_MAGIC);
    bytes[4] = PHN1_VERSION;
    bytes
}

#[test]
fn phn1_golden_vector_decodes_encodes_and_digests() {
    assert_eq!(PHN1_CASSETTE_LEN, 23);
    assert_eq!(PHN1_MAGIC, *b"PHN1");
    assert_eq!(PHN1_VERSION, 1);
    assert_eq!(PHN1_FLAGS_V1, 0);
    assert_eq!(PHN1_RESERVED_V1, 0);
    assert_eq!(PHENOTYPE_PALETTE_VERSION, 1);
    assert_eq!(SHAPE_CLASS_MAX, 4);
    assert_eq!(
        SHAPE_CLASS_NAMES,
        ["Round", "Wavy", "Lobed", "Rod", "Polygon"]
    );

    let phenotype = PhenotypeV1::decode_cassette(&GOLDEN_CASSETTE).expect("valid golden PHN1");
    assert_eq!(phenotype, golden_phenotype());
    assert_eq!(phenotype.encode_cassette(), GOLDEN_CASSETTE);
    assert_eq!(phenotype.to_fields_le(), GOLDEN_FIELDS);
    assert_eq!(to_hex(&GOLDEN_CASSETTE), GOLDEN_CASSETTE_HEX);

    // Decoding and encoding via the genome non-coding view.
    let genome = genome_with_noncoding(GOLDEN_CASSETTE.to_vec());
    assert_eq!(genome.phenotype(), phenotype);
    assert_eq!(genome.phenotype(), genome.phenotype());
    assert_eq!(genome.phenotype_digest(), phenotype.phenotype_digest());
    assert_eq!(
        genome.phenotype_digest_with_palette(1),
        phenotype.phenotype_digest_with_palette(1)
    );

    // Digest golden vector (fixed input: b"VPHN1" || 1u16_le || fields_le).
    let digest = phenotype.phenotype_digest();
    let digest_hex = to_hex(&digest);
    assert_eq!(
        digest_hex, GOLDEN_DIGEST_HEX,
        "golden phenotype digest changed"
    );
    assert_eq!(
        to_hex(&PhenotypeV1::default().phenotype_digest()),
        DEFAULT_DIGEST_HEX
    );
    assert_eq!(
        phenotype.phenotype_digest(),
        phenotype_digest(&phenotype, PHENOTYPE_PALETTE_VERSION)
    );

    // Assembly NONCODING directive carries the same cassette bytes.
    let source = format!(
        "NONCODING {GOLDEN_CASSETTE_HEX}\n{GENE}",
        GENE = "GENE A\n    HALT\nEND\n"
    );
    let assembled = assemble(&source).unwrap();
    assert_eq!(assembled.noncoding, GOLDEN_CASSETTE);
    assert_eq!(assembled.phenotype(), phenotype);
    let disassembled = disassemble(&assembled);
    assert!(disassembled.contains("NONCODING PHN1"));
    assert_eq!(assemble(&disassembled).unwrap().noncoding, GOLDEN_CASSETTE);
}

#[test]
fn phn1_decode_clamps_bounds_and_ignores_trailing_bytes() {
    // Boundary values: all u16 loci at max survive unchanged.
    let mut max_cassette = [0xFFu8; PHN1_CASSETTE_LEN];
    max_cassette[0..4].copy_from_slice(&PHN1_MAGIC);
    max_cassette[4] = PHN1_VERSION;
    max_cassette[5] = PHN1_FLAGS_V1;
    max_cassette[18] = SHAPE_CLASS_MAX;
    max_cassette[21..23].copy_from_slice(&PHN1_RESERVED_V1.to_le_bytes());
    let max_phenotype = PhenotypeV1::decode_cassette(&max_cassette).unwrap();
    assert_eq!(max_phenotype.pigment_warm, u16::MAX);
    assert_eq!(max_phenotype.pigment_cool, u16::MAX);
    assert_eq!(max_phenotype.pigment_dark, u16::MAX);
    assert_eq!(max_phenotype.pigment_sat, u16::MAX);
    assert_eq!(max_phenotype.wall_thickness, u16::MAX);
    assert_eq!(max_phenotype.wall_waviness, u16::MAX);
    assert_eq!(max_phenotype.shape_class, SHAPE_CLASS_MAX);
    assert_eq!(max_phenotype.shape_param, u16::MAX);
    assert_eq!(max_phenotype.encode_cassette(), max_cassette);

    // Shape class valid range 0..=4 is preserved; values above clamp to 4.
    for shape in 0..=SHAPE_CLASS_MAX {
        let mut cassette = valid_phn1_header();
        cassette[18] = shape;
        let decoded = PhenotypeV1::decode_cassette(&cassette).unwrap();
        assert_eq!(decoded.shape_class, shape);
        assert_eq!(decoded.encode_cassette()[18], shape);
    }
    for out_of_range in [5u8, 6, 100, 255] {
        let mut cassette = valid_phn1_header();
        cassette[18] = out_of_range;
        let decoded = PhenotypeV1::decode_cassette(&cassette).unwrap();
        assert_eq!(decoded.shape_class, SHAPE_CLASS_MAX);
        assert_eq!(decoded.encode_cassette()[18], SHAPE_CLASS_MAX);
        let raw = PhenotypeV1 {
            shape_class: out_of_range,
            ..PhenotypeV1::default()
        };
        assert_eq!(raw.clamped().shape_class, SHAPE_CLASS_MAX);
    }

    // Trailing bytes after the fixed 23-byte cassette are outside the cassette
    // and ignored by decode/encode while remaining part of noncoding/genome.
    let mut with_tail = GOLDEN_CASSETTE.to_vec();
    with_tail.extend_from_slice(&[0xAA, 0xBB, 0xCC, 0xDD]);
    assert_eq!(
        PhenotypeV1::decode_cassette(&with_tail),
        Some(golden_phenotype())
    );
    assert_eq!(PhenotypeV1::from_noncoding(&with_tail), golden_phenotype());
    assert_eq!(
        genome_with_noncoding(with_tail.clone()).phenotype(),
        golden_phenotype()
    );
    assert_eq!(
        golden_phenotype().encode_cassette().len(),
        PHN1_CASSETTE_LEN
    );
}

#[test]
fn phn1_invalid_truncated_and_oversized_inputs_fall_back_to_default() {
    let default = PhenotypeV1::default();
    assert_eq!(
        default,
        PhenotypeV1 {
            pigment_warm: 0,
            pigment_cool: 0,
            pigment_dark: 0,
            pigment_sat: 0,
            wall_thickness: 0,
            wall_waviness: 0,
            shape_class: 0,
            shape_param: 0,
        }
    );

    // Absent or arbitrary non-coding bytes.
    for bytes in [
        vec![],
        vec![0; 22],
        vec![0xFF; 64],
        b"NOTAPHN1CASSETTE00000000".to_vec(),
        b"PHN1".to_vec(),
    ] {
        assert_eq!(PhenotypeV1::decode_cassette(&bytes), None);
        assert_eq!(PhenotypeV1::from_noncoding(&bytes), default);
        assert_eq!(genome_with_noncoding(bytes).phenotype(), default);
    }

    // Every strict truncation of a valid cassette falls back to default.
    for cut in 0..PHN1_CASSETTE_LEN {
        let truncated = &GOLDEN_CASSETTE[..cut];
        assert_eq!(PhenotypeV1::decode_cassette(truncated), None, "cut={cut}");
        assert_eq!(PhenotypeV1::from_noncoding(truncated), default, "cut={cut}");
    }

    // Wrong version, non-zero flags and non-zero reserved are invalid.
    let mut wrong_version = GOLDEN_CASSETTE;
    wrong_version[4] = 2;
    let mut wrong_flags = GOLDEN_CASSETTE;
    wrong_flags[5] = 1;
    let mut wrong_reserved = GOLDEN_CASSETTE;
    wrong_reserved[21] = 1;
    for invalid in [wrong_version, wrong_flags, wrong_reserved] {
        assert_eq!(PhenotypeV1::decode_cassette(&invalid), None);
        assert_eq!(PhenotypeV1::from_noncoding(&invalid), default);
        assert_eq!(genome_with_noncoding(invalid.to_vec()).phenotype(), default);
    }

    // Oversized non-coding region: fallback default, never panic, even when the
    // first 23 bytes are a valid cassette.
    let oversized = {
        let mut bytes = vec![0u8; MAX_NONCODING_BYTES + 1];
        bytes[..PHN1_CASSETTE_LEN].copy_from_slice(&GOLDEN_CASSETTE);
        bytes
    };
    assert_eq!(PhenotypeV1::decode_cassette(&oversized), None);
    assert_eq!(PhenotypeV1::from_noncoding(&oversized), default);
    let invalid_genome = genome_with_noncoding(oversized);
    assert_eq!(invalid_genome.phenotype(), default);
    assert_eq!(
        invalid_genome.phenotype_digest(),
        default.phenotype_digest()
    );

    // A genome without noncoding gets the same neutral default and digest.
    assert_eq!(base_genome().phenotype(), default);
    assert_eq!(base_genome().phenotype_digest(), default.phenotype_digest());
}

#[test]
fn phenotype_loci_convert_from_q0_16_to_q16_16_per_adr_0013() {
    assert_eq!(q0_16_to_q16(0), 0);
    assert_eq!(q0_16_to_q16(1), 1);
    assert_eq!(q0_16_to_q16(u16::MAX), Q16_ONE);
    let mut previous = 0;
    for locus in 0..=u16::MAX {
        let q16 = q0_16_to_q16(locus);
        assert!(q16 >= previous);
        assert!((0..=Q16_ONE).contains(&q16));
        previous = q16;
    }
}

#[test]
fn phenotype_digest_changes_with_fields_and_palette_and_is_deterministic() {
    let base = golden_phenotype();
    assert_eq!(base.phenotype_digest(), base.phenotype_digest());
    assert_eq!(
        base.phenotype_digest(),
        base.phenotype_digest_with_palette(PHENOTYPE_PALETTE_VERSION)
    );

    let mutations: [PhenotypeV1; 8] = [
        PhenotypeV1 {
            pigment_warm: base.pigment_warm ^ 1,
            ..base
        },
        PhenotypeV1 {
            pigment_cool: base.pigment_cool ^ 1,
            ..base
        },
        PhenotypeV1 {
            pigment_dark: base.pigment_dark ^ 1,
            ..base
        },
        PhenotypeV1 {
            pigment_sat: base.pigment_sat ^ 1,
            ..base
        },
        PhenotypeV1 {
            wall_thickness: base.wall_thickness ^ 1,
            ..base
        },
        PhenotypeV1 {
            wall_waviness: base.wall_waviness ^ 1,
            ..base
        },
        PhenotypeV1 {
            shape_class: 4,
            ..base
        },
        PhenotypeV1 {
            shape_param: base.shape_param ^ 1,
            ..base
        },
    ];
    let mut digests = vec![base.phenotype_digest()];
    for changed in mutations {
        let digest = changed.phenotype_digest();
        assert!(!digests.contains(&digest), "digest collision");
        digests.push(digest);
    }

    // Palette version participates in the digest.
    let palette_2 = base.phenotype_digest_with_palette(2);
    let palette_0 = base.phenotype_digest_with_palette(0);
    assert_ne!(palette_0, base.phenotype_digest());
    assert_ne!(palette_2, base.phenotype_digest());
    assert_ne!(palette_0, palette_2);
    assert_eq!(palette_2, phenotype_digest(&base, 2));

    // Clamped shape_class hashes identically to its canonical value.
    let clamped = PhenotypeV1 {
        shape_class: 99,
        ..PhenotypeV1::default()
    };
    let canonical = PhenotypeV1 {
        shape_class: SHAPE_CLASS_MAX,
        ..PhenotypeV1::default()
    };
    assert_eq!(clamped.phenotype_digest(), canonical.phenotype_digest());
    assert_eq!(canonical.to_fields_le()[12], SHAPE_CLASS_MAX);

    // Phenotype remains a derived view: genome VGEN v1 encoding still includes
    // noncoding bytes verbatim, validates and round-trips without a format
    // change or mutator locus.
    let genome = genome_with_noncoding(GOLDEN_CASSETTE.to_vec());
    assert_eq!(genome.format_version(), FORMAT_VERSION_V1);
    assert_eq!(genome.mutator_locus(), None);
    let bytes = genome.encode().unwrap();
    assert_eq!(&bytes[0..4], b"VGEN");
    assert_eq!(&bytes[4..6], &FORMAT_VERSION_V1.to_le_bytes());
    let decoded = Genome::decode(&bytes).unwrap();
    assert_eq!(decoded, genome);
    assert_eq!(decoded.phenotype(), golden_phenotype());
    assert_eq!(decoded.encode().unwrap(), bytes);
}

#[test]
fn phenotype_mutations_change_cassette_and_preserve_other_genome_state() {
    let parent = genome_with_noncoding(GOLDEN_CASSETTE.to_vec());
    let parent_phenotype = parent.phenotype();

    for mode in PhenotypeMutationKind::ALL {
        assert_eq!(PhenotypeMutationKind::from_index(mode.index()), Some(mode));
        assert_eq!(PhenotypeMutationKind::ALL[mode.index()], mode);
        assert_eq!(PhenotypeMutationKind::from_index(3), None);
        assert!(!mode.name().is_empty());

        let mut rng = SplitMix64::new(0xC0FFEE);
        for seed in 0..24u64 {
            let mut rng_a = SplitMix64::new(seed);
            let child_a = parent.mutate_phenotype(mode, &mut rng_a);
            let mut rng_b = SplitMix64::new(seed);
            let child_b = parent.mutate_phenotype(mode, &mut rng_b);
            assert_eq!(child_a, child_b, "mode {mode:?} seed {seed} determinism");
            assert!(child_a.validate().is_ok());
            assert_eq!(child_a.genes, parent.genes);
            assert_eq!(child_a.constants, parent.constants);
            assert_eq!(child_a.mutator_locus(), parent.mutator_locus());
            let bytes = child_a.encode().unwrap();
            assert_eq!(Genome::decode(&bytes).unwrap(), child_a);
            assert!(
                PhenotypeV1::decode_cassette(&child_a.noncoding).is_some(),
                "child must carry a valid PHN1 cassette"
            );
            assert_ne!(
                child_a.phenotype(),
                parent_phenotype,
                "mode {mode:?} seed {seed}"
            );
            assert_ne!(child_a.phenotype_digest(), parent.phenotype_digest());
        }
        // Mutating the same genome repeatedly with one RNG remains valid.
        for _ in 0..32 {
            let child = parent.mutate_phenotype(mode, &mut rng);
            assert!(child.validate().is_ok());
            assert_ne!(child.phenotype(), parent_phenotype);
        }
    }
}

#[test]
fn phenotype_mutation_preserves_trailing_noncoding_and_creates_or_repairs_cassette() {
    // Valid cassette + trailing noncoding bytes: tail stays byte-identical.
    let mut with_tail = GOLDEN_CASSETTE.to_vec();
    with_tail.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
    let parent = genome_with_noncoding(with_tail);
    for mode in PhenotypeMutationKind::ALL {
        let child = parent.mutate_phenotype(mode, &mut SplitMix64::new(7));
        assert_eq!(child.noncoding.len(), PHN1_CASSETTE_LEN + 4);
        assert_eq!(
            &child.noncoding[PHN1_CASSETTE_LEN..],
            &[0xDE, 0xAD, 0xBE, 0xEF]
        );
        assert!(PhenotypeV1::decode_cassette(&child.noncoding).is_some());
        assert_ne!(child.phenotype(), parent.phenotype());
    }

    // Corrupt leading PHN1 header: repaired in place, 23-byte prefix replaced,
    // trailing bytes preserved.
    let mut corrupt = GOLDEN_CASSETTE.to_vec();
    corrupt[4] = 9; // unsupported version
    corrupt.extend_from_slice(&[1, 2, 3]);
    let mut repaired = genome_with_noncoding(corrupt)
        .mutate_phenotype(PhenotypeMutationKind::Point, &mut SplitMix64::new(11));
    assert_eq!(repaired.noncoding.len(), PHN1_CASSETTE_LEN + 3);
    assert_eq!(&repaired.noncoding[PHN1_CASSETTE_LEN..], &[1, 2, 3]);
    assert!(PhenotypeV1::decode_cassette(&repaired.noncoding).is_some());
    assert_ne!(repaired.phenotype(), PhenotypeV1::default());
    repaired.noncoding.truncate(PHN1_CASSETTE_LEN);
    assert!(PhenotypeV1::decode_cassette(&repaired.noncoding).is_some());

    // No cassette: a fresh cassette is created from default and mutated, so
    // the offspring differs from the parent's default phenotype.
    for mode in PhenotypeMutationKind::ALL {
        let plain = base_genome();
        assert_eq!(plain.phenotype(), PhenotypeV1::default());
        let child = plain.mutate_phenotype(mode, &mut SplitMix64::new(13));
        assert!(child.validate().is_ok());
        assert!(PhenotypeV1::decode_cassette(&child.noncoding).is_some());
        assert_ne!(child.phenotype(), PhenotypeV1::default());
        assert_eq!(plain.noncoding, Vec::<u8>::new(), "parent unchanged");
    }

    // Neighboring non-cassette noncoding bytes are preserved after prepending
    // a fresh cassette.
    let plain_tail = genome_with_noncoding(vec![0x00, 0xFF, 0x10]);
    let child = plain_tail.mutate_phenotype(PhenotypeMutationKind::Locus, &mut SplitMix64::new(17));
    assert_eq!(child.noncoding.len(), PHN1_CASSETTE_LEN + 3);
    assert_eq!(&child.noncoding[PHN1_CASSETTE_LEN..], &[0x00, 0xFF, 0x10]);
    assert!(PhenotypeV1::decode_cassette(&child.noncoding).is_some());

    // Maximum-size noncoding region stays within the canonical limit while
    // receiving a valid cassette at its start.
    let max_noncoding = genome_with_noncoding(vec![0xAB; MAX_NONCODING_BYTES]);
    let child =
        max_noncoding.mutate_phenotype(PhenotypeMutationKind::Inversion, &mut SplitMix64::new(19));
    assert!(child.validate().is_ok());
    assert_eq!(child.noncoding.len(), MAX_NONCODING_BYTES);
    assert!(PhenotypeV1::decode_cassette(&child.noncoding).is_some());
    assert_ne!(child.phenotype(), PhenotypeV1::default());
}

#[test]
fn phenotype_mutation_probability_config_and_legacy_behavior() {
    let parent = genome_with_noncoding(GOLDEN_CASSETTE.to_vec());
    let parent_digest = parent.encode().unwrap();

    // Probability 0 never mutates and consumes no RNG.
    let mut calls = 0u64;
    let mut rng = FnRng(|| {
        calls += 1;
        42
    });
    for mode in PhenotypeMutationKind::ALL {
        let child = parent.mutate_phenotype_with_probability(mode, 0, &mut rng);
        assert_eq!(child, parent);
    }
    assert_eq!(calls, 0, "disabled phenotype mutation must not draw RNG");

    // Probability >= scale always mutates; values above scale clamp.
    for mode in PhenotypeMutationKind::ALL {
        for ppm in [
            PHENOTYPE_MUTATION_PPM_SCALE,
            PHENOTYPE_MUTATION_PPM_SCALE + 1,
            u32::MAX,
        ] {
            let child =
                parent.mutate_phenotype_with_probability(mode, ppm, &mut SplitMix64::new(3));
            assert_ne!(child, parent);
            assert_ne!(child.phenotype(), parent.phenotype());
            assert_eq!(child.genes, parent.genes);
        }
    }

    // Deterministic probabilistic targeting: misses are identical clones,
    // hits mutate only the cassette; same seed reproduces the same outcome.
    let config = PhenotypeMutationConfig::new(PhenotypeMutationKind::Point, 500_000);
    assert_eq!(config.probability_ppm, 500_000);
    assert!(!config.is_disabled());
    assert_eq!(
        PhenotypeMutationConfig::new(PhenotypeMutationKind::Locus, u32::MAX).probability_ppm,
        PHENOTYPE_MUTATION_PPM_SCALE
    );
    assert_eq!(
        PhenotypeMutationConfig::new(PhenotypeMutationKind::Point, 0),
        PhenotypeMutationConfig::default()
    );
    assert!(PhenotypeMutationConfig::default().is_disabled());

    let mut hits = 0;
    let mut misses = 0;
    for seed in 0..128u64 {
        let mut rng_a = SplitMix64::new(seed);
        let child = parent.mutate_phenotype_with_probability(
            PhenotypeMutationKind::Point,
            500_000,
            &mut rng_a,
        );
        let mut rng_b = SplitMix64::new(seed);
        let repeat = parent.mutate_phenotype_with_probability(
            PhenotypeMutationKind::Point,
            500_000,
            &mut rng_b,
        );
        assert_eq!(child, repeat);
        assert!(child.validate().is_ok());
        if child == parent {
            misses += 1;
            assert_eq!(child.phenotype(), parent.phenotype());
            assert_eq!(child.noncoding, parent.noncoding);
        } else {
            hits += 1;
            assert_eq!(child.genes, parent.genes);
            assert_eq!(child.constants, parent.constants);
            assert_ne!(child.phenotype(), parent.phenotype());
            assert!(PhenotypeV1::decode_cassette(&child.noncoding).is_some());
            // A daughter with a cassette mutation inherits everything else.
        }
    }
    assert!(hits > 0, "expected some probabilistic cassette mutations");
    assert!(misses > 0, "expected some unchanged daughters");

    // Combined standard+phenotype config: cassette target hits leave genes
    // untouched; misses use the ordinary mutation kind.
    let mut combined_hits = 0;
    let mut combined_misses = 0;
    for seed in 0..128u64 {
        let child = parent.mutate_with_phenotype_config(
            MutationKind::Substitution,
            config,
            &mut SplitMix64::new(seed),
        );
        if child.noncoding != parent.noncoding {
            combined_hits += 1;
            assert_eq!(child.genes, parent.genes);
            assert_ne!(child.phenotype(), parent.phenotype());
        } else {
            combined_misses += 1;
            assert_eq!(child.phenotype(), parent.phenotype());
        }
    }
    assert!(combined_hits > 0 && combined_misses > 0);

    // Disabled config preserves exact legacy mutation behavior and RNG stream
    // for every standard MutationKind (including weighted mutate_random).
    let disabled = PhenotypeMutationConfig::default();
    for seed in 0..8u64 {
        for kind in MutationKind::ALL {
            let mut legacy_rng = SplitMix64::new(seed);
            let legacy = parent.mutate(kind, &mut legacy_rng);
            let mut configured_rng = SplitMix64::new(seed);
            let configured =
                parent.mutate_with_phenotype_config(kind, disabled, &mut configured_rng);
            assert_eq!(configured, legacy, "kind {kind:?} seed {seed}");
            // Standard mutations never touch the cassette.
            assert_eq!(configured.noncoding, parent.noncoding);
            // Remaining RNG streams stay in lockstep as well.
            assert_eq!(legacy_rng.next_u64(), configured_rng.next_u64());
        }
        let mut legacy_rng = SplitMix64::new(seed);
        let legacy = parent.mutate_random(&mut legacy_rng);
        let mut configured_rng = SplitMix64::new(seed);
        let configured = parent.mutate_random_with_phenotype_config(disabled, &mut configured_rng);
        assert_eq!(configured, legacy);
        assert_eq!(configured.noncoding, parent.noncoding);
        assert_eq!(legacy_rng.next_u64(), configured_rng.next_u64());
    }

    // Configured mode is used when targeting hits; probability 1.0 retargets
    // any standard mutation kind to the cassette without touching genes.
    let always_locus =
        PhenotypeMutationConfig::new(PhenotypeMutationKind::Locus, PHENOTYPE_MUTATION_PPM_SCALE);
    let child = parent.mutate_with_phenotype_config(
        MutationKind::Substitution,
        always_locus,
        &mut SplitMix64::new(5),
    );
    assert_eq!(child.genes, parent.genes);
    assert_ne!(child.phenotype(), parent.phenotype());
    let random_child =
        parent.mutate_random_with_phenotype_config(always_locus, &mut SplitMix64::new(5));
    assert_eq!(random_child.genes, parent.genes);
    assert_ne!(random_child.phenotype(), parent.phenotype());

    // Sanitized config clamps invalid ppm.
    let raw = PhenotypeMutationConfig {
        probability_ppm: u32::MAX,
        kind: PhenotypeMutationKind::Inversion,
    };
    assert_eq!(
        raw.sanitized().probability_ppm,
        PHENOTYPE_MUTATION_PPM_SCALE
    );
    assert_eq!(parent.encode().unwrap(), parent_digest);
    assert_eq!(parent.noncoding, GOLDEN_CASSETTE.to_vec());
}

#[test]
fn hgt_crossover_and_integration_inherit_and_never_mutate_cassette() {
    let recipient = genome_with_noncoding(GOLDEN_CASSETTE.to_vec());
    let donor_cassette = PhenotypeV1 {
        pigment_warm: 100,
        pigment_cool: 200,
        pigment_dark: 300,
        pigment_sat: 400,
        wall_thickness: 500,
        wall_waviness: 600,
        shape_class: 1,
        shape_param: 700,
    };
    let mut donor = assemble("GENE Transfer\n    HALT\nEND\n").unwrap();
    donor.noncoding = donor_cassette.encode_cassette().to_vec();
    let recipient_phenotype = recipient.phenotype();
    let donor_phenotype = donor.phenotype();
    let recipient_before = recipient.clone();
    let donor_before = donor.clone();

    // Fragment exchange / HGT keeps the recipient noncoding cassette.
    for seed in 0..16u64 {
        let child = recipient.mutate_fragment_exchange(&donor, &mut SplitMix64::new(seed));
        assert_eq!(child.noncoding, recipient.noncoding);
        assert_eq!(child.phenotype(), recipient_phenotype);
        assert!(child.validate().is_ok());
    }

    // Explicit donor-gene integration preserves each recipient's cassette.
    let mut integrated = 0;
    for locus in 0..8u16 {
        let child = integrate_donor_gene(&recipient, &donor, locus)
            .expect("donor gene integrates into recipient");
        assert_eq!(child.noncoding, recipient.noncoding);
        assert_eq!(child.phenotype(), recipient_phenotype);
        integrated += 1;
        let reverse = integrate_donor_gene(&donor, &recipient, locus)
            .expect("recipient gene integrates into donor");
        assert_eq!(reverse.noncoding, donor.noncoding);
        assert_eq!(reverse.phenotype(), donor_phenotype);
        integrated += 1;
    }
    assert_eq!(integrated, 16);
    let remapped = remap_donor_gene_at(&recipient, &donor, 0, 1, true).unwrap();
    assert_eq!(remapped.noncoding, recipient.noncoding);
    assert_eq!(remapped.phenotype(), recipient_phenotype);

    // Crossover picks one whole parent noncoding region, so the cassette is
    // inherited intact from exactly one parent and digest matches that parent.
    let mut saw_recipient = false;
    let mut saw_donor = false;
    for seed in 0..64u64 {
        let child = recipient.mutate_crossover(&donor, &mut SplitMix64::new(seed));
        assert!(child.validate().is_ok());
        let inherited_recipient = child.noncoding == recipient.noncoding;
        let inherited_donor = child.noncoding == donor.noncoding;
        assert!(inherited_recipient ^ inherited_donor, "seed {seed}");
        if inherited_recipient {
            saw_recipient = true;
            assert_eq!(child.phenotype(), recipient_phenotype);
            assert_eq!(child.phenotype_digest(), recipient.phenotype_digest());
        } else {
            saw_donor = true;
            assert_eq!(child.phenotype(), donor_phenotype);
            assert_eq!(child.phenotype_digest(), donor.phenotype_digest());
        }
    }
    assert!(
        saw_recipient && saw_donor,
        "crossover should observe both noncoding branches"
    );

    // Standard mutation kinds leave the cassette byte-identical; only explicit
    // PHN1 mutation methods change it.
    for seed in 0..8u64 {
        for kind in MutationKind::ALL {
            let child = recipient.mutate(kind, &mut SplitMix64::new(seed));
            assert_eq!(
                child.noncoding, recipient.noncoding,
                "standard mutation {kind:?} must not alter PHN1"
            );
            assert_eq!(child.phenotype(), recipient_phenotype);
        }
    }

    assert_eq!(recipient, recipient_before, "recipient must not be mutated");
    assert_eq!(donor, donor_before, "donor must not be mutated");
}

proptest! {
    #[test]
    fn proptest_phn1_decode_and_mutations_never_panic(
        noncoding in prop::collection::vec(any::<u8>(), 0..320),
        seed in any::<u64>(),
    ) {
        let decoded = PhenotypeV1::from_noncoding(&noncoding);
        prop_assert!(decoded.shape_class <= SHAPE_CLASS_MAX);
        prop_assert_eq!(decoded, decoded.clamped());
        let noncoding_len = noncoding.len();
        let mut genome = base_genome();
        genome.noncoding = noncoding;
        let parent_phenotype = genome.phenotype();
        let mut rng = SplitMix64::new(seed);
        for mode in PhenotypeMutationKind::ALL {
            let child = genome.mutate_phenotype(mode, &mut rng);
            prop_assert!(child.validate().is_ok());
            prop_assert_ne!(child.phenotype(), parent_phenotype);
            prop_assert!(PhenotypeV1::decode_cassette(&child.noncoding).is_some());
            prop_assert!(child.noncoding.len() <= MAX_NONCODING_BYTES);
            if noncoding_len <= MAX_NONCODING_BYTES - PHN1_CASSETTE_LEN {
                prop_assert!(child.noncoding.len() >= PHN1_CASSETTE_LEN);
            }
            let bytes = child.encode().unwrap();
            prop_assert_eq!(Genome::decode(&bytes).unwrap(), child);
        }
    }
}

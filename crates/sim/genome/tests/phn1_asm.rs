//! PHN1 assembly syntax and reference-genome cassette tests (VIT-85).

use vitagene_genome::*;

const G0_ASM: &str = include_str!("../../../../assets/genomes/reference/g0_phototroph.asm");
const G1_ASM: &str = include_str!("../../../../assets/genomes/reference/g1_dark_response.asm");
const G2_ASM: &str = include_str!("../../../../assets/genomes/reference/g2_detritivore.asm");
const G3_ASM: &str = include_str!("../../../../assets/genomes/reference/g3_sunseed.asm");
const G4_ASM: &str = include_str!("../../../../assets/genomes/reference/g4_drifter.asm");
const G5_ASM: &str = include_str!("../../../../assets/genomes/reference/g5_skittish.asm");
const G6_ASM: &str = include_str!("../../../../assets/genomes/reference/g6_filament.asm");
const G7_ASM: &str = include_str!("../../../../assets/genomes/reference/g7_rosette.asm");
const G8_ASM: &str = include_str!("../../../../assets/genomes/reference/g8_recycler.asm");
const G9_ASM: &str = include_str!("../../../../assets/genomes/reference/g9_reservoir.asm");
const G10_ASM: &str = include_str!("../../../../assets/genomes/reference/g10_stalker.asm");
const G11_ASM: &str = include_str!("../../../../assets/genomes/reference/g11_ambush.asm");
const G12_ASM: &str = include_str!("../../../../assets/genomes/reference/g12_lancer.asm");
const G13_ASM: &str = include_str!("../../../../assets/genomes/reference/g13_reef.asm");
const G14_ASM: &str = include_str!("../../../../assets/genomes/reference/g14_tide.asm");
const G15_ASM: &str = include_str!("../../../../assets/genomes/reference/g15_siphon.asm");

fn reference_genomes() -> [(&'static str, Genome, PhenotypeV1); 3] {
    [
        (
            "g0_phototroph",
            assemble(G0_ASM).unwrap(),
            PhenotypeV1 {
                pigment_warm: 32768,
                pigment_cool: 49152,
                pigment_dark: 0,
                pigment_sat: 49152,
                wall_thickness: 16384,
                wall_waviness: 0,
                shape_class: 0,
                shape_param: 0,
            },
        ),
        (
            "g1_dark_response",
            assemble(G1_ASM).unwrap(),
            PhenotypeV1 {
                pigment_warm: 0,
                pigment_cool: 40960,
                pigment_dark: 32768,
                pigment_sat: 57344,
                wall_thickness: 4096,
                wall_waviness: 0,
                shape_class: 3,
                shape_param: 32768,
            },
        ),
        (
            "g2_detritivore",
            assemble(G2_ASM).unwrap(),
            PhenotypeV1 {
                pigment_warm: 49152,
                pigment_cool: 16384,
                pigment_dark: 16384,
                pigment_sat: 57344,
                wall_thickness: 8192,
                wall_waviness: 32768,
                shape_class: 1,
                shape_param: 16384,
            },
        ),
    ]
}

#[test]
fn reference_genomes_assemble_with_distinct_phn1_cassettes() {
    let genomes = reference_genomes();
    let mut digests = Vec::new();
    for (name, genome, expected) in &genomes {
        assert_eq!(genome.noncoding.len(), PHN1_CASSETTE_LEN, "{name}");
        let decoded = PhenotypeV1::decode_cassette(&genome.noncoding)
            .unwrap_or_else(|| panic!("{name} must carry a valid PHN1 cassette"));
        assert_eq!(decoded, *expected, "{name} phenotype");
        assert_eq!(genome.phenotype(), *expected, "{name} genome phenotype");
        assert_eq!(genome.noncoding, expected.encode_cassette(), "{name} bytes");
        assert_eq!(decoded.shape_class, expected.shape_class);
        digest_distinct(name, genome, &mut digests);
    }
    assert_eq!(digests.len(), 3);
    for i in 0..digests.len() {
        for j in (i + 1)..digests.len() {
            assert_ne!(digests[i], digests[j], "reference digests must differ");
        }
    }
    let default_digest = PhenotypeV1::default().phenotype_digest();
    for digest in &digests {
        assert_ne!(*digest, default_digest, "must not be neutral default");
    }
}

#[test]
fn all_reference_genomes_carry_valid_unique_phn1_cassettes() {
    let refs = [
        (
            "g0_phototroph",
            G0_ASM,
            "67651cb6fe27f3dfae856a351df0cffc599db79d5facc9a27e72fda41990408a",
        ),
        (
            "g1_dark_response",
            G1_ASM,
            "ceab9b9028f0a7fb6a3a08aca1940abcedbd80a13c8489522556a2d1a1dd297e",
        ),
        (
            "g2_detritivore",
            G2_ASM,
            "661d14d0a0f097ecf48d4d7c2912013287e8b4081f250d47ee740aaa523bdc77",
        ),
        (
            "g3_sunseed",
            G3_ASM,
            "b9d9a0c6253bec5eec7f5bbc2f5c213f16bf05d0ccd6eb11b9a7a6ba062b396a",
        ),
        (
            "g4_drifter",
            G4_ASM,
            "235e61d741feffcdf68cc3ab248121b432ad9d43b6dafb5558c89bad252249f7",
        ),
        (
            "g5_skittish",
            G5_ASM,
            "c3c54d7daa67c8db729756fde8f64f7e3fbb8a4eb6aaef085abb2ebcd82915c3",
        ),
        (
            "g6_filament",
            G6_ASM,
            "3f00089e05049989941b7d51fae6248d3931e0949fb416fcd7c3ff0887cb1580",
        ),
        (
            "g7_rosette",
            G7_ASM,
            "1d70f8a2e1fccff701fa0c2d87c628449205970d10d3ad00784eed452509b17b",
        ),
        (
            "g8_recycler",
            G8_ASM,
            "4893650a8bb949c6a0dc0f4ee3a9272446d8aa4b5599ef4d2a42417a184c29dd",
        ),
        (
            "g9_reservoir",
            G9_ASM,
            "80bb1ca9c6bed89bf428b28ef5039ac35167ea194aa4064f02806e47fb964a10",
        ),
        (
            "g10_stalker",
            G10_ASM,
            "5bbeabb5ffab328533928b57e9e709269193c4598a3983d9dd2c6ccbc832072f",
        ),
        (
            "g11_ambush",
            G11_ASM,
            "dc00cb7d15b1434957154405b1d3507acbe2793c133c05609a0cd94f7801cae0",
        ),
        (
            "g12_lancer",
            G12_ASM,
            "f638433e6dad4114b59fa1e6311bd215c0f4d91703aa85a6b8afb1b55bc08057",
        ),
        (
            "g13_reef",
            G13_ASM,
            "7c14f46ebfe17c6ef81c20b51610cb212090c8e1f95aef0f9e574c858736ee80",
        ),
        (
            "g14_tide",
            G14_ASM,
            "a82262db353c1ba49b7c6203bc48dd076d980db41a56738cd6fa7d005f330e95",
        ),
        (
            "g15_siphon",
            G15_ASM,
            "f658b991ad317077eb79de9138377e333f6f9eb20f90a8d030fc570987f818ba",
        ),
    ];
    let mut digests = std::collections::BTreeSet::new();
    for (name, asm, expected_digest) in refs {
        let genome = assemble(asm).unwrap();
        assert_eq!(genome.noncoding.len(), PHN1_CASSETTE_LEN, "{name}");
        let decoded = PhenotypeV1::decode_cassette(&genome.noncoding)
            .unwrap_or_else(|| panic!("{name} must carry a valid PHN1 cassette"));
        assert_eq!(decoded, genome.phenotype(), "{name}");
        assert_ne!(
            decoded,
            PhenotypeV1::default(),
            "{name} uses default phenotype"
        );
        let digest = genome.phenotype_digest();
        let hex = digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        assert!(
            digests.insert(digest),
            "duplicate phenotype digest for {name}"
        );
        assert_eq!(hex, expected_digest, "{name} phenotype digest");
    }
    assert_eq!(digests.len(), 16);
}

fn digest_distinct(name: &str, genome: &Genome, digests: &mut Vec<[u8; 32]>) {
    let digest = genome.phenotype_digest();
    assert_eq!(digest, genome.phenotype().phenotype_digest(), "{name}");
    assert_eq!(
        digest,
        phenotype_digest(&genome.phenotype(), PHENOTYPE_PALETTE_VERSION)
    );
    digests.push(digest);
}

#[test]
fn reference_genomes_preserve_instruction_counts_and_roundtrip() {
    let expected_totals = [
        (
            "g0_phototroph",
            3usize,
            7usize,
            "NONCODING PHN1 WARM 0.5 COOL 0.75 DARK 0 SAT 0.75 WALL 0.25 WAVINESS 0 SHAPE Round PARAM 0",
        ),
        (
            "g1_dark_response",
            3,
            12,
            "NONCODING PHN1 WARM 0 COOL 0.625 DARK 0.5 SAT 0.875 WALL 0.0625 WAVINESS 0 SHAPE Rod PARAM 32768",
        ),
        (
            "g2_detritivore",
            2,
            4,
            "NONCODING PHN1 WARM 0.75 COOL 0.25 DARK 0.25 SAT 0.875 WALL 0.125 WAVINESS 0.5 SHAPE Wavy PARAM 16384",
        ),
    ];
    for ((name, genome, _), (expected_name, genes, instructions, line)) in
        reference_genomes().iter().zip(expected_totals)
    {
        assert_eq!(*name, expected_name);
        assert_eq!(genome.genes.len(), genes, "{name} genes");
        let insn_count: usize = genome.genes.iter().map(|g| g.instructions.len()).sum();
        assert_eq!(insn_count, instructions, "{name} instructions");

        let bytes = genome.encode().unwrap();
        let decoded = Genome::decode(&bytes).unwrap();
        assert_eq!(decoded, *genome);
        assert_eq!(decoded.encode().unwrap(), bytes);

        let text = disassemble(genome);
        assert!(text.contains(line), "{name} canonical PHN1 line:\n{text}");
        let reassembled = assemble(&text).unwrap();
        assert_eq!(reassembled, *genome, "{name} text roundtrip");
        assert_eq!(reassembled.encode().unwrap(), bytes, "{name} bytes");
    }
}

#[test]
fn reference_cassettes_match_pinned_phenotype_digests() {
    // Pin the visual identity of each reference cassette (VIT-85). The digest
    // is palette-versioned and never part of state_hash.
    let expected = [
        (
            "g0_phototroph",
            "67651cb6fe27f3dfae856a351df0cffc599db79d5facc9a27e72fda41990408a",
        ),
        (
            "g1_dark_response",
            "ceab9b9028f0a7fb6a3a08aca1940abcedbd80a13c8489522556a2d1a1dd297e",
        ),
        (
            "g2_detritivore",
            "661d14d0a0f097ecf48d4d7c2912013287e8b4081f250d47ee740aaa523bdc77",
        ),
    ];
    for ((name, genome, _), (expected_name, expected_digest)) in
        reference_genomes().iter().zip(expected)
    {
        assert_eq!(*name, expected_name);
        let digest_hex = genome
            .phenotype_digest()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        assert_eq!(digest_hex, expected_digest, "{name} digest changed");
        assert_eq!(
            genome.phenotype_digest_with_palette(PHENOTYPE_PALETTE_VERSION),
            genome.phenotype_digest(),
            "{name}"
        );
    }
}

#[test]
fn noncoding_phn1_directive_defaults_fields_and_rejects_invalid_syntax() {
    let default_source = "NONCODING PHN1\nGENE A\n    HALT\nEND\n";
    let genome = assemble(default_source).unwrap();
    assert_eq!(genome.noncoding, PhenotypeV1::default().encode_cassette());
    assert_eq!(genome.phenotype(), PhenotypeV1::default());
    let text = disassemble(&genome);
    assert!(text.contains(
        "NONCODING PHN1 WARM 0 COOL 0 DARK 0 SAT 0 WALL 0 WAVINESS 0 SHAPE Round PARAM 0"
    ));
    assert_eq!(assemble(&text).unwrap(), genome);

    // Fields may be given in any order; names and keys are case-insensitive.
    let reordered = "noncoding phn1 shape polygon param 0x0003 wall 1.0 sat 0.5 cool 0.25 dark 0 warm 0.75\nGENE A\n    HALT\nEND\n";
    let genome = assemble(reordered).unwrap();
    let phenotype = genome.phenotype();
    assert_eq!(phenotype.pigment_warm, 49152);
    assert_eq!(phenotype.pigment_cool, 16384);
    assert_eq!(phenotype.pigment_dark, 0);
    assert_eq!(phenotype.pigment_sat, 32768);
    assert_eq!(phenotype.wall_thickness, 65535);
    assert_eq!(phenotype.shape_class, 4);
    assert_eq!(phenotype.shape_param, 3);

    let bad_sources = [
        "NONCODING PHN1 WARM 1.5\nGENE A\n    HALT\nEND\n",
        "NONCODING PHN1 WARM -0.1\nGENE A\n    HALT\nEND\n",
        "NONCODING PHN1 WARM\nGENE A\n    HALT\nEND\n",
        "NONCODING PHN1 WARM 0.5 WARM 0.25\nGENE A\n    HALT\nEND\n",
        "NONCODING PHN1 UNKNOWN 1\nGENE A\n    HALT\nEND\n",
        "NONCODING PHN1 SHAPE Star\nGENE A\n    HALT\nEND\n",
        "NONCODING PHN1 SHAPE 5\nGENE A\n    HALT\nEND\n",
        "NONCODING PHN1 PARAM 65536\nGENE A\n    HALT\nEND\n",
    ];
    for source in bad_sources {
        assert!(
            assemble(source).is_err(),
            "expected syntax error for:\n{source}"
        );
    }
}

#[test]
fn phn1_disassembly_preserves_trailing_bytes_and_noncanonical_cassettes() {
    // Valid canonical cassette followed by unrelated noncoding bytes.
    let phenotype = PhenotypeV1 {
        pigment_warm: 0x1234,
        shape_class: 2,
        shape_param: 0xABCD,
        ..PhenotypeV1::default()
    };
    let mut noncoding = phenotype.encode_cassette().to_vec();
    noncoding.extend_from_slice(&[0xAA, 0xBB, 0xCC]);
    let mut genome = assemble("GENE A\n    HALT\nEND\n").unwrap();
    genome.noncoding = noncoding.clone();
    let text = disassemble(&genome);
    assert!(text.contains("NONCODING PHN1 WARM"));
    assert!(text.contains("NONCODING AABBCC"));
    let reassembled = assemble(&text).unwrap();
    assert_eq!(reassembled.noncoding, noncoding);
    assert_eq!(reassembled.phenotype(), phenotype);

    // Non-canonical shape_class > 4 must stay byte-identical through disasm;
    // decoding still clamps to SHAPE_CLASS_MAX.
    let mut raw = PhenotypeV1::default().encode_cassette().to_vec();
    raw[18] = 9;
    genome.noncoding = raw.clone();
    assert_eq!(genome.phenotype().shape_class, SHAPE_CLASS_MAX);
    let text = disassemble(&genome);
    assert!(text.contains("NONCODING "), "fallback hex:\n{text}");
    let reassembled = assemble(&text).unwrap();
    assert_eq!(reassembled.noncoding, raw);
}

#[test]
fn phn1_q0_16_disassembly_roundtrips_every_raw_locus() {
    let template = assemble("GENE A\n    HALT\nEND\n").unwrap();
    for raw in 0..=u16::MAX {
        let phenotype = PhenotypeV1 {
            pigment_warm: raw,
            pigment_cool: u16::MAX - raw,
            pigment_dark: raw.rotate_left(5),
            pigment_sat: raw.rotate_right(3),
            wall_thickness: raw ^ 0xA5A5,
            wall_waviness: raw.wrapping_mul(31),
            shape_class: (raw % 5) as u8,
            shape_param: raw.rotate_left(9),
        };
        let mut genome = template.clone();
        genome.noncoding = phenotype.encode_cassette().to_vec();
        let text = disassemble(&genome);
        let reassembled = assemble(&text).unwrap_or_else(|error| {
            panic!("raw {raw} failed to reassemble: {error}\n{text}");
        });
        assert_eq!(reassembled, genome, "raw {raw} roundtrip");
    }
}

#[test]
fn reference_cassette_mutations_are_deterministic_and_keep_phn1() {
    let g0 = assemble(G0_ASM).unwrap();
    let parent_phenotype = g0.phenotype();
    let parent_digest = g0.phenotype_digest();

    for mode in PhenotypeMutationKind::ALL {
        let child_a = g0.mutate_phenotype(mode, &mut SplitMix64::new(42));
        let child_b = g0.mutate_phenotype(mode, &mut SplitMix64::new(42));
        assert_eq!(child_a, child_b, "deterministic {mode:?}");
        assert_eq!(child_a.noncoding.len(), PHN1_CASSETTE_LEN);
        assert!(PhenotypeV1::decode_cassette(&child_a.noncoding).is_some());
        assert_ne!(child_a.phenotype(), parent_phenotype);
        assert_ne!(child_a.phenotype_digest(), parent_digest);
        assert!(child_a.validate().is_ok());
    }

    // Standard unary mutations of the reference genome keep the cassette
    // intact; only explicit phenotype mutation methods change it.
    for kind in MutationKind::ALL {
        let child = g0.mutate(kind, &mut SplitMix64::new(7));
        assert_eq!(child.noncoding, g0.noncoding, "{kind:?} altered PHN1");
        assert_eq!(child.phenotype(), parent_phenotype, "{kind:?}");
    }
}

//! VIT-158: kin-aware reference genomes (`g16`, `g17`, `g18`).
//!
//! Verifies assembly/validation, canonical `PHN1 || KIN1` noncoding layout,
//! KIN1 family alleles and relatedness, exact Q16.16 selector literals, and
//! disassemble -> assemble round-trip for the three reference genomes.

use vitagene_genome::*;

const G16_ASM: &str = include_str!("../../../../assets/genomes/reference/g16_family_hunter.asm");
const G17_ASM: &str = include_str!("../../../../assets/genomes/reference/g17_swarm.asm");
const G18_ASM: &str = include_str!("../../../../assets/genomes/reference/g18_mimic.asm");

const FAMILY_A: [u16; 8] = [
    0xA101, 0xA102, 0xA103, 0xA104, 0xA105, 0xA106, 0xA107, 0xA108,
];
const FAMILY_S: [u16; 8] = [
    0x5A01, 0x5A02, 0x5A03, 0x5A04, 0x5A05, 0x5A06, 0x5A07, 0x5A08,
];

/// Raw Q16.16 selector literals embedded in the genomes: 1 = KinOnly,
/// 2 = NonKinOnly. They must parse exactly, not rounded.
const KIN_ONLY_LITERAL: &str = "0.0000152587890625";
const NONKIN_ONLY_LITERAL: &str = "0.000030517578125";

fn family_hex(loci: [u16; 8]) -> String {
    Kin1Cassette::from_loci(loci).format_hex()
}

#[test]
fn selector_q16_literals_parse_exactly_to_raw_flags() {
    assert_eq!(parse_q16(KIN_ONLY_LITERAL), Ok(1));
    assert_eq!(parse_q16(NONKIN_ONLY_LITERAL), Ok(2));
    // format_q16 emits the shortest round-tripping decimal, so verify the
    // round-trip instead of textual equality with the 16-digit literals.
    assert_eq!(parse_q16(&format_q16(1)), Ok(1));
    assert_eq!(parse_q16(&format_q16(2)), Ok(2));
}

#[test]
fn reference_kin_genomes_assemble_validate_and_carry_phn1_plus_kin1() {
    let genomes = [
        ("g16_family_hunter", G16_ASM, FAMILY_A, Some(2)),
        ("g17_swarm", G17_ASM, FAMILY_S, Some(1)),
        // g18 selects Any (raw 0), loaded as an immediate, not a pool literal.
        ("g18_mimic", G18_ASM, FAMILY_A, None),
    ];

    for (name, source, expected_loci, expected_selector) in genomes {
        let genome = assemble(source).unwrap_or_else(|error| panic!("{name}: {error}"));
        genome
            .validate()
            .unwrap_or_else(|error| panic!("{name}: invalid genome: {error}"));

        // Canonical PHN1 (23 bytes) || KIN1 (22 bytes) layout.
        assert_eq!(
            genome.noncoding.len(),
            PHN1_CASSETTE_LEN + KIN1_CASSETTE_LEN,
            "{name}: noncoding must hold PHN1 then KIN1"
        );
        let phenotype = PhenotypeV1::decode_cassette(&genome.noncoding)
            .unwrap_or_else(|| panic!("{name}: leading PHN1 cassette must decode"));
        assert!(
            phenotype != PhenotypeV1::default(),
            "{name}: non-default PHN1"
        );
        assert_eq!(genome.phenotype(), phenotype, "{name}");

        let cassette = Kin1Cassette::decode(&genome)
            .unwrap_or_else(|| panic!("{name}: KIN1 cassette must decode"));
        assert_eq!(cassette.loci(), expected_loci, "{name}: KIN1 alleles");
        assert_eq!(genome.kin1(), Some(cassette), "{name}");
        assert_eq!(
            &genome.noncoding[PHN1_CASSETTE_LEN..],
            &cassette.encode(),
            "{name}: KIN1 bytes follow PHN1"
        );
        assert_eq!(
            &genome.noncoding[..PHN1_CASSETTE_LEN],
            &phenotype.encode_cassette(),
            "{name}: PHN1 bytes lead noncoding"
        );

        // The inline raw NONCODING hex matches Kin1Cassette::format_hex().
        let expected_hex = family_hex(expected_loci);
        assert!(
            source.contains(&format!("NONCODING {expected_hex}")),
            "{name}: asm must embed canonical KIN1 hex {expected_hex}"
        );

        // The selector literal is parsed into the shared constant pool as
        // the exact raw Q16.16 value (1 = KinOnly, 2 = NonKinOnly).
        if let Some(expected_selector) = expected_selector {
            assert!(
                genome.constants.contains(&expected_selector),
                "{name}: constant pool must contain raw selector {expected_selector}, got {:?}",
                genome.constants
            );
        }

        // Every instruction decodes to a known ISA v1 opcode (no `.word`).
        assert!(!genome.genes.is_empty(), "{name}: has genes");
        for gene in &genome.genes {
            assert!(!gene.instructions.is_empty(), "{name}: empty gene");
            for instruction in &gene.instructions {
                assert!(
                    instruction.opcode().is_some(),
                    "{name}: unknown opcode in gene {}",
                    gene.name
                );
                assert!(
                    Opcode::ALL.contains(&instruction.opcode().unwrap()),
                    "{name}: opcode outside ISA v1"
                );
            }
        }

        // VGEN canonical bytes round-trip.
        let bytes = genome.encode().expect("encode");
        let decoded = Genome::decode(&bytes).expect("decode");
        assert_eq!(decoded, genome, "{name}: VGEN round-trip");

        // Disassemble -> assemble keeps every byte and the cassettes.
        let text = disassemble(&genome);
        assert!(
            text.contains("NONCODING PHN1"),
            "{name}: disassembler prints PHN1 line:\n{text}"
        );
        assert!(
            text.contains(&format!("NONCODING {expected_hex}")),
            "{name}: disassembler prints trailing KIN1 hex:\n{text}"
        );
        assert!(
            !text.contains(".word"),
            "{name}: valid reference genome must not fall back to .word:\n{text}"
        );
        let reassembled = assemble(&text).unwrap_or_else(|error| {
            panic!("{name}: disassembled text failed to reassemble: {error}\n{text}")
        });
        assert_eq!(reassembled, genome, "{name}: asm round-trip");
        assert_eq!(reassembled.noncoding, genome.noncoding, "{name}");
        assert_eq!(reassembled.encode().unwrap(), bytes, "{name}");
    }
}

#[test]
fn kin_families_relatedness_and_identity_hashes() {
    let g16 = assemble(G16_ASM).unwrap();
    let g17 = assemble(G17_ASM).unwrap();
    let g18 = assemble(G18_ASM).unwrap();

    let a16 = Kin1Cassette::decode(&g16).unwrap();
    let s17 = Kin1Cassette::decode(&g17).unwrap();
    let a18 = Kin1Cassette::decode(&g18).unwrap();

    assert_eq!(a16.loci(), FAMILY_A);
    assert_eq!(a18.loci(), FAMILY_A);
    assert_eq!(s17.loci(), FAMILY_S);

    // g16 and g18 share KIN1 family A (mimic/cheater green-beard).
    assert_eq!(a16.similarity_q16(&a18), 65_536);
    assert_eq!(a16.identity_hash(), a18.identity_hash());
    // g17 carries a distinct swarm family S: zero matched loci.
    assert_eq!(a16.similarity_q16(&s17), 0);
    assert_eq!(s17.similarity_q16(&a18), 0);
    assert_ne!(a16.identity_hash(), s17.identity_hash());
    assert_ne!(s17.identity_hash(), a18.identity_hash());

    // Distinct PHN1 phenotype digests across the three reference genomes.
    assert_ne!(g16.phenotype_digest(), g17.phenotype_digest());
    assert_ne!(g16.phenotype_digest(), g18.phenotype_digest());
    assert_ne!(g17.phenotype_digest(), g18.phenotype_digest());
}

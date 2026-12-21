//! VIT-112 HGT single-gene constant-pool / gene-reference remap tests.

use proptest::prelude::*;
use vitagene_genome::*;

fn pool_load_index(gene: &Gene) -> Option<usize> {
    gene.instructions.iter().find_map(|insn| {
        if insn.opcode() == Some(Opcode::Load) && insn.rb() == 1 {
            Some(insn.imm14_raw() as usize)
        } else {
            None
        }
    })
}

#[test]
fn integrate_donor_gene_remaps_donor_pool_constant_and_preserves_parents() {
    let mut recipient = assemble("CONST 0\nGENE Host\n    LOAD R1, POOL[0]\n    HALT\nEND\n")
        .expect("recipient asm");
    recipient.constants = vec![42];
    let mut donor =
        assemble("CONST 0\nGENE Borrow\n    LOAD R0, POOL[0]\n    HALT\nEND\n").expect("donor asm");
    donor.constants = vec![7];
    assert!(recipient.validate().is_ok());
    assert!(donor.validate().is_ok());

    let recipient_before = recipient.clone();
    let donor_before = donor.clone();
    let child = integrate_donor_gene(&recipient, &donor, 0).expect("integration succeeds");
    assert_eq!(recipient, recipient_before, "recipient must not be mutated");
    assert_eq!(donor, donor_before, "donor must not be mutated");
    assert!(child.validate().is_ok());
    assert_ne!(child, recipient);
    assert_ne!(child, donor);
    assert_eq!(child.constants, vec![42, 7]);
    assert_eq!(child.genes.len(), 2);
    assert_eq!(child.genes[0].name, "Borrow");
    assert_eq!(child.genes[1].name, "Host");
    let borrow_load = pool_load_index(&child.genes[0]).expect("LOAD POOL remains");
    assert_eq!(child.constants[borrow_load], 7);
    let host_load = pool_load_index(&child.genes[1]).expect("host LOAD POOL remains");
    assert_eq!(child.constants[host_load], 42);

    // The reference-error regression: donor POOL[0]=7 + LOAD POOL[0] after
    // INTEGRATE must resolve to 7 through the remapped recipient pool.
    let child_bytes = child.encode().expect("child encodes");
    let decoded = Genome::decode(&child_bytes).expect("child decodes");
    assert_eq!(decoded, child);
    let borrow_after_decode = pool_load_index(&decoded.genes[0]).expect("LOAD POOL remains");
    assert_eq!(decoded.constants[borrow_after_decode], 7);

    // VGEN v2 mutator locus on the recipient is inherited; donor locus is not
    // transferred. A legacy v1 recipient stays v1.
    let locus = MutatorLocus::weighted(123, [2, 1, 1, 1, 1, 1, 1, 1, 1], 1);
    let recipient_v2 = recipient.clone().with_mutator_locus(locus);
    let donor_v2 =
        donor.with_mutator_locus(MutatorLocus::weighted(0, [9, 9, 9, 9, 9, 9, 9, 9, 9], 0));
    let child_v2 = integrate_donor_gene(&recipient_v2, &donor_v2, 0).expect("v2 integration");
    assert_eq!(child_v2.mutator_locus(), Some(locus));
    let child_legacy = integrate_donor_gene(&recipient, &donor_v2, 0).expect("legacy integration");
    assert_eq!(child_legacy.mutator_locus(), None);
}

#[test]
fn integrate_donor_gene_remaps_gene_references_into_recipient_space() {
    let host = assemble("GENE H0\n    HALT\nEND\n").expect("host asm");
    let donor = assemble(
        "GENE D0\n    HALT\nEND\nGENE D1 WHEN ALL ACTIVE:1 == 1\n    SILENCE 1\n    EXPRESS 1\n    HALT\nEND\n",
    )
    .expect("donor asm");

    let inserted = remap_donor_gene_at(&host, &donor, 1, 1, true).expect("donor gene inserted");
    assert!(inserted.validate().is_ok());
    assert_eq!(inserted.genes.len(), 2);
    let transferred = &inserted.genes[1];
    assert_eq!(transferred.name, "D1");
    assert_eq!(
        transferred.promoter.conditions[0].source,
        ConditionSource::GeneActive(1)
    );
    for insn in &transferred.instructions {
        if matches!(insn.opcode(), Some(Opcode::Express) | Some(Opcode::Silence)) {
            assert_eq!(insn.imm14_raw() as usize, 1);
        }
    }

    // Existing recipient gene references at/after an insertion slot shift.
    let host_with_refs =
        assemble("GENE H0\n    EXPRESS 1\n    HALT\nEND\nGENE H1\n    SILENCE 0\n    HALT\nEND\n")
            .expect("host refs asm");
    let simple_donor = assemble("GENE D\n    HALT\nEND\n").expect("simple donor");
    let shifted = remap_donor_gene_at(&host_with_refs, &simple_donor, 0, 0, true)
        .expect("insertion succeeds");
    assert_eq!(shifted.genes.len(), 3);
    let express = shifted.genes[1]
        .instructions
        .iter()
        .find(|insn| insn.opcode() == Some(Opcode::Express))
        .expect("EXPRESS retained");
    assert_eq!(express.imm14_raw() as usize, 2);
    let silence = shifted.genes[2]
        .instructions
        .iter()
        .find(|insn| insn.opcode() == Some(Opcode::Silence))
        .expect("SILENCE retained");
    assert_eq!(silence.imm14_raw() as usize, 1);
}

#[test]
fn integrate_donor_gene_rejects_full_pool_overflow_instead_of_wrong_constant() {
    let mut recipient = assemble("GENE Host\n    HALT\nEND\n").expect("host asm");
    recipient.constants = vec![1; MAX_CONSTANTS];
    let mut donor =
        assemble("CONST 0\nGENE Donor\n    LOAD R0, POOL[0]\n    HALT\nEND\n").expect("donor asm");
    donor.constants = vec![7];
    assert!(integrate_donor_gene(&recipient, &donor, 0).is_none());
    assert_eq!(recipient.constants.len(), MAX_CONSTANTS);
}

#[test]
fn integrate_donor_gene_refuses_identical_replacement() {
    // At MAX_GENES insertion is impossible; replacing with the identical gene
    // yields the unchanged recipient, which integration must refuse.
    let mut source = String::new();
    for index in 0..MAX_GENES {
        source.push_str(&format!("GENE G{index}\n    HALT\nEND\n"));
    }
    let genome = assemble(&source).expect("asm");
    assert_eq!(genome.genes.len(), MAX_GENES);
    assert!(integrate_donor_gene(&genome, &genome, 0).is_none());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]
    #[test]
    fn proptest_integrate_donor_gene_random_genomes_and_loci(
        seed_recipient in any::<u64>(),
        seed_donor in any::<u64>(),
        locus in any::<u16>(),
        constant_a in -1000i32..1000,
        constant_b in -1000i32..1000,
    ) {
        let mut recipient = assemble(
            "CONST 1\nCONST 2\nGENE A\n    LOAD R0, POOL[0]\n    EXPRESS 1\n    HALT\nEND\nGENE B\n    LOAD R1, POOL[1]\n    SILENCE 0\n    HALT\nEND\n",
        ).unwrap();
        recipient.constants = vec![constant_a, constant_a.wrapping_add(1)];
        let mut donor = assemble(
            "CONST 3\nCONST 4\nGENE C\n    LOAD R2, POOL[1]\n    EXPRESS 1\n    HALT\nEND\nGENE D\n    LOAD R3, POOL[0]\n    HALT\nEND\n",
        ).unwrap();
        donor.constants = vec![constant_b, constant_b.wrapping_add(1)];

        let mut rng_recipient = SplitMix64::new(seed_recipient);
        for step in 0..(seed_recipient % 7) {
            let kind = MutationKind::ALL[(step as usize + seed_recipient as usize) % MutationKind::ALL.len()];
            recipient = recipient.mutate(kind, &mut rng_recipient);
        }
        let mut rng_donor = SplitMix64::new(seed_donor);
        for step in 0..(seed_donor % 7) {
            let kind = MutationKind::ALL[(step as usize + seed_donor as usize) % MutationKind::ALL.len()];
            donor = donor.mutate(kind, &mut rng_donor);
        }
        if seed_recipient & 1 == 0 {
            recipient = recipient.with_mutator_locus(MutatorLocus::weighted(
                0,
                [1, 2, 3, 4, 5, 6, 7, 8, 9],
                2,
            ));
        }

        let recipient_before = recipient.clone();
        let donor_before = donor.clone();
        if let Some(child) = integrate_donor_gene(&recipient, &donor, locus) {
            prop_assert!(child.validate().is_ok());
            prop_assert!(child != recipient);
            prop_assert!(child != donor);
            prop_assert!(child.genes.len() <= MAX_GENES);
            prop_assert!(child.instruction_count() <= MAX_INSTRUCTIONS);
            prop_assert!(child.constants.len() <= MAX_CONSTANTS);
            prop_assert_eq!(child.mutator_locus(), recipient.mutator_locus());
            let bytes = child.encode().unwrap();
            let decoded = Genome::decode(&bytes).unwrap();
            prop_assert_eq!(&decoded, &child);
            for gene in &child.genes {
                for condition in &gene.promoter.conditions {
                    if let ConditionSource::GeneActive(index) = condition.source {
                        prop_assert!((index as usize) < child.genes.len());
                    }
                }
                for insn in &gene.instructions {
                    match insn.opcode() {
                        Some(Opcode::Load) if insn.rb() == 1 => {
                            prop_assert!(
                                (insn.imm14_raw() as usize) < child.constants.len()
                            );
                        }
                        Some(Opcode::Express) | Some(Opcode::Silence) => {
                            prop_assert!(
                                (insn.imm14_raw() as usize) < child.genes.len()
                            );
                        }
                        _ => {}
                    }
                }
            }
            // Deterministic: repeating with the same inputs yields the same child.
            prop_assert_eq!(
                &integrate_donor_gene(&recipient, &donor, locus),
                &Some(child)
            );
        }
        prop_assert_eq!(recipient, recipient_before);
        prop_assert_eq!(donor, donor_before);
    }
}

//! Crossover must preserve the meaning of references in retained genes.

use vitagene_genome::{
    ConditionSource, FnRng, Genome, Instruction, MAX_CONSTANTS, Opcode, Q16_ONE, assemble,
};

fn cross(host: &Genome, donor: &Genome, host_prefix: u64, donor_skip: u64) -> Genome {
    // Neither fixture carries KIN1. Only the two cuts and the noncoding
    // choice should advance the mutation stream.
    let mut draws = [host_prefix, donor_skip, 0].into_iter();
    let mut rng = FnRng(|| draws.next().expect("unexpected crossover draw"));
    let child = host.checked_crossover(donor, &mut rng).unwrap().genome;
    assert_eq!(draws.next(), None);
    assert_eq!(Genome::decode(&child.encode().unwrap()).unwrap(), child);
    child
}

#[test]
fn crossover_moves_a_donor_self_promoter_with_its_silence_target() {
    let host = assemble("GENE H PRIORITY 20\n SILENCE 0\n HALT\nEND\n").unwrap();
    let donor =
        assemble("GENE D WHEN ALL ACTIVE:0 == 1\n LOAD R5, #9\n SILENCE 0\n HALT\nEND\n").unwrap();
    let child = cross(&host, &donor, 1, 0);
    let transferred = &child.genes[1];
    assert_eq!(transferred.name, "D");
    let silence = transferred.instructions[1];
    assert_eq!(silence.opcode(), Some(Opcode::Silence));
    assert_eq!(silence.imm14_raw(), 1);
    // H ran first and silenced itself. D's own marker is still active.
    assert!(transferred.promoter.is_satisfied(&[0; 16], &|i| i == 1));
    assert!(!transferred.promoter.is_satisfied(&[0; 16], &|i| i == 0));
}

#[test]
fn crossover_maps_a_surviving_donor_neighbor_after_both_cuts() {
    let host = assemble("GENE H\n HALT\nEND\nGENE Lost\n HALT\nEND\n").unwrap();
    let donor = assemble(
        "GENE D0\n HALT\nEND\nGENE D1\n HALT\nEND\nGENE D2\n HALT\nEND\n\
         GENE D3 WHEN ALL ACTIVE:2 == 1 AND ENERGY >= 1\n EXPRESS 2\n HALT\nEND\n",
    )
    .unwrap();
    // [H, Lost] + [D0, D1, D2, D3] -> [H, D2, D3]. D3 refers to D2.
    let child = cross(&host, &donor, 1, 2);
    assert_eq!(child.genes[1].name, "D2");
    let transferred = &child.genes[2];
    assert_eq!(transferred.name, "D3");
    let express = transferred.instructions[0];
    assert_eq!(express.opcode(), Some(Opcode::Express));
    assert_eq!(express.imm14_raw(), 1);
    assert_eq!(
        transferred.promoter.conditions[0].source,
        ConditionSource::GeneActive(1)
    );
    assert_eq!(
        transferred.promoter.conditions[1],
        donor.genes[3].promoter.conditions[1]
    );
}

fn pool_value(child: &Genome, gene: usize) -> i32 {
    let load = child.genes[gene].instructions[0];
    assert_eq!(load.opcode(), Some(Opcode::Load));
    assert_eq!(load.rb(), 1);
    child.constants[usize::from(load.imm14_raw())]
}

fn pool_parents() -> (Genome, Genome) {
    let host = assemble("CONST 1\nGENE H\n LOAD R1, POOL[0]\n HALT\nEND\n").unwrap();
    let donor = assemble("CONST 7\nGENE D\n LOAD R7, POOL[0]\n HALT\nEND\n").unwrap();
    (host, donor)
}

#[test]
fn crossover_preserves_distinct_values_at_the_same_parent_pool_index() {
    let (host, donor) = pool_parents();
    let child = cross(&host, &donor, 1, 0);
    assert_eq!(pool_value(&child, 0), Q16_ONE);
    assert_eq!(pool_value(&child, 1), 7 * Q16_ONE);
}

#[test]
fn crossover_reuses_a_matching_constant_at_the_end_of_a_full_pool() {
    let (mut host, donor) = pool_parents();
    host.constants.resize(MAX_CONSTANTS, Q16_ONE);
    host.constants[MAX_CONSTANTS - 1] = donor.constants[0];
    let child = cross(&host, &donor, 1, 0);
    assert_eq!(child.constants.len(), MAX_CONSTANTS);
    assert_eq!(pool_value(&child, 0), Q16_ONE);
    assert_eq!(pool_value(&child, 1), 7 * Q16_ONE);
}

#[test]
fn crossover_must_not_redirect_a_missing_constant_to_slot_zero_when_full() {
    let (mut host, donor) = pool_parents();
    // Every slot is distinct and referenced by a retained instruction.
    // Even compacting the pool cannot make room for the donor's value.
    host.constants = (0..MAX_CONSTANTS)
        .map(|index| -(index as i32) - 1)
        .collect();
    host.genes[0].instructions = (0..MAX_CONSTANTS)
        .map(|index| Instruction::encode_unsigned(Opcode::Load, 1, 0, 1, index as u16))
        .collect();
    host.validate().unwrap();
    let mut draws = [1, 0, 0].into_iter();
    let mut rng = FnRng(|| draws.next().unwrap());
    assert!(host.checked_crossover(&donor, &mut rng).is_none());
    assert_eq!(draws.next(), None);
    let mut draws = [1, 0, 0].into_iter();
    let legacy = host.mutate_crossover(&donor, &mut FnRng(|| draws.next().unwrap()));
    assert_eq!(pool_value(&legacy, 1), host.constants[0]);
}

#[test]
fn both_parents_use_their_new_self_index_for_a_removed_target() {
    let host =
        assemble("GENE H WHEN ACTIVE:1 == 1\n EXPRESS 1\nEND\nGENE X\n HALT\nEND\n").unwrap();
    let donor =
        assemble("GENE X\n HALT\nEND\nGENE D WHEN ACTIVE:0 == 1\n SILENCE 0\nEND\n").unwrap();
    let mut draws = [1, 1, 0].into_iter();
    let transfer = host
        .checked_crossover(&donor, &mut FnRng(|| draws.next().unwrap()))
        .unwrap();
    assert_eq!(transfer.recipient_indices, [Some(0), None]);
    for (index, gene) in transfer.genome.genes.iter().enumerate() {
        assert_eq!(
            gene.promoter.conditions[0].source,
            ConditionSource::GeneActive(index as u8)
        );
        assert_eq!(gene.instructions[0].imm14_raw(), index as u16);
    }
}

#[test]
fn transfer_marks_follow_source_positions_even_with_repeated_names_and_replacement() {
    use vitagene_genome::mutate::checked_gene_transfer;
    let host = assemble("GENE H\n HALT\nEND\nGENE X\n HALT\nEND\n").unwrap();
    let donor = assemble("GENE H\n LOAD R0, #1\nEND\n").unwrap();
    for insert in 0..=2 {
        let transfer = checked_gene_transfer(&host, &donor, insert).unwrap();
        let mut expected = vec![Some(0), Some(1)];
        expected.insert(usize::from(insert), None);
        assert_eq!(transfer.recipient_indices, expected);
    }
    let mut full = host;
    full.genes
        .resize(vitagene_genome::MAX_GENES, full.genes[0].clone());
    let transfer = checked_gene_transfer(&full, &donor, 1).unwrap();
    assert_eq!(transfer.genome.genes.len(), full.genes.len());
    assert_eq!(transfer.recipient_indices[1], None);
    assert_eq!(transfer.recipient_indices[2], Some(2));
}

#[test]
fn invalid_donor_pool_reference_cannot_become_a_valid_host_constant() {
    let (host, mut donor) = pool_parents();
    donor.constants.clear();
    assert!(vitagene_genome::mutate::checked_gene_transfer(&host, &donor, 0).is_none());
    let mut draws = [1, 0, 0].into_iter();
    assert!(
        host.checked_crossover(&donor, &mut FnRng(|| draws.next().unwrap()))
            .is_none()
    );
}

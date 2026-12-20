//! Safe deterministic genome mutation primitives.
//!
//! Every mutation clones the genome (genomes are immutable), applies a
//! bounded edit, re-clamps references into valid ranges and returns a genome
//! that still satisfies the canonical format limits. Mutations never panic on
//! empty or one-instruction genomes; impossible edits saturate to a valid
//! no-op or a minimal genome.
//!
//! Randomness is supplied through the [`MutationRng`] trait. A closure adapter
//! ([`FnRng`]) and a small deterministic [`SplitMix64`] generator are provided
//! so callers do not need an external RNG dependency.

use crate::genome::{
    CompareOp, Condition, ConditionSource, Gene, Genome, PromoterLogic, validate_gene_name,
};
use crate::isa::{
    Instruction, MAX_CONSTANTS, MAX_GENE_NAME_LEN, MAX_GENES, MAX_INSTRUCTIONS,
    MAX_NONCODING_BYTES, MAX_PROMOTER_CONDITIONS, Opcode, Q16_ONE,
};
use crate::kin::{KIN1_LOCI, KIN1_MUTATION_PPM_SCALE, Kin1Cassette, with_kin1_cassette};
use crate::mutator::MutationChoice;
use crate::phenotype::{
    PHENOTYPE_MUTATION_PPM_SCALE, PHN1_CASSETTE_LEN, PHN1_MAGIC, PhenotypeMutationConfig,
    PhenotypeMutationKind, PhenotypeV1, SHAPE_CLASS_MAX,
};

/// Minimal deterministic RNG interface required by mutations.
pub trait MutationRng {
    /// Return the next 64 random bits.
    fn next_u64(&mut self) -> u64;

    /// Uniform-ish value in `0..upper` (returns 0 when `upper <= 1`).
    fn below(&mut self, upper: usize) -> usize {
        if upper <= 1 {
            0
        } else {
            (self.next_u64() % upper as u64) as usize
        }
    }

    /// Random boolean.
    fn next_bool(&mut self) -> bool {
        self.next_u64() & 1 == 1
    }
}

impl<R: MutationRng + ?Sized> MutationRng for &mut R {
    fn next_u64(&mut self) -> u64 {
        (**self).next_u64()
    }
}

/// Adapter turning any `FnMut() -> u64` closure into a [`MutationRng`].
#[derive(Debug, Clone)]
pub struct FnRng<F>(pub F);

impl<F: FnMut() -> u64> MutationRng for FnRng<F> {
    fn next_u64(&mut self) -> u64 {
        (self.0)()
    }
}

/// Small deterministic SplitMix64 generator for tests and lineage seeds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    /// Create a generator from a 64-bit seed.
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }
}

impl MutationRng for SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// Unary mutation kinds supported by [`Genome::mutate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MutationKind {
    /// Flip one bit in an instruction operand field.
    Point,
    /// Replace one whole instruction with a random valid instruction.
    Substitution,
    /// Insert a random valid instruction.
    Insertion,
    /// Delete an instruction or (if a whole single-instruction gene) a gene.
    Deletion,
    /// Duplicate a random gene or tandem instruction segment.
    Duplication,
    /// Reverse an instruction segment.
    Inversion,
    /// Move an instruction segment within/between genes.
    Translocation,
    /// Mutate a gene's promoter (conditions and/or logic).
    Regulatory,
    /// Double the whole genome when limits allow.
    GenomeDuplication,
}

impl MutationKind {
    /// All unary kinds in deterministic order.
    pub const ALL: [MutationKind; 9] = [
        MutationKind::Point,
        MutationKind::Substitution,
        MutationKind::Insertion,
        MutationKind::Deletion,
        MutationKind::Duplication,
        MutationKind::Inversion,
        MutationKind::Translocation,
        MutationKind::Regulatory,
        MutationKind::GenomeDuplication,
    ];

    /// Index of this kind in [`MutationKind::ALL`].
    pub const fn index(self) -> usize {
        match self {
            MutationKind::Point => 0,
            MutationKind::Substitution => 1,
            MutationKind::Insertion => 2,
            MutationKind::Deletion => 3,
            MutationKind::Duplication => 4,
            MutationKind::Inversion => 5,
            MutationKind::Translocation => 6,
            MutationKind::Regulatory => 7,
            MutationKind::GenomeDuplication => 8,
        }
    }

    /// Decode a kind by its [`MutationKind::ALL`] index.
    pub const fn from_index(index: usize) -> Option<MutationKind> {
        match index {
            0 => Some(MutationKind::Point),
            1 => Some(MutationKind::Substitution),
            2 => Some(MutationKind::Insertion),
            3 => Some(MutationKind::Deletion),
            4 => Some(MutationKind::Duplication),
            5 => Some(MutationKind::Inversion),
            6 => Some(MutationKind::Translocation),
            7 => Some(MutationKind::Regulatory),
            8 => Some(MutationKind::GenomeDuplication),
            _ => None,
        }
    }
}

impl Genome {
    /// Apply a unary mutation kind using the supplied RNG.
    pub fn mutate(&self, kind: MutationKind, rng: &mut impl MutationRng) -> Genome {
        match kind {
            MutationKind::Point => self.mutate_point(rng),
            MutationKind::Substitution => self.mutate_substitution(rng),
            MutationKind::Insertion => self.mutate_insertion(rng),
            MutationKind::Deletion => self.mutate_deletion(rng),
            MutationKind::Duplication => self.mutate_duplication(rng),
            MutationKind::Inversion => self.mutate_inversion(rng),
            MutationKind::Translocation => self.mutate_translocation(rng),
            MutationKind::Regulatory => self.mutate_regulatory(rng),
            MutationKind::GenomeDuplication => self.mutate_genome_duplication(),
        }
    }

    /// Apply a unary mutation kind sampled from the genome's effective
    /// mutator-locus spectrum (uniform for VGEN v1 / the default locus).
    pub fn mutate_random(&self, rng: &mut impl MutationRng) -> Genome {
        let locus = self.effective_mutator_locus();
        match locus.select(rng, false) {
            Some(MutationChoice::Kind(kind)) => self.mutate(kind, rng),
            _ => self.clone(),
        }
    }

    /// Point mutation: flip one operand bit (bits `0..=25`) of a random instruction.
    pub fn mutate_point(&self, rng: &mut impl MutationRng) -> Genome {
        let mut out = self.clone();
        prepare_mutatable(&mut out);
        let gene_idx = rng.below(out.genes.len());
        let len = out.genes[gene_idx].instructions.len();
        let insn_idx = rng.below(len);
        let bit = rng.below(26) as u32;
        let word = out.genes[gene_idx].instructions[insn_idx].word() ^ (1u32 << bit);
        out.genes[gene_idx].instructions[insn_idx] = Instruction::from_word(word);
        finalize(out)
    }

    /// Substitution mutation: replace a random instruction with a random valid one.
    pub fn mutate_substitution(&self, rng: &mut impl MutationRng) -> Genome {
        let mut out = self.clone();
        prepare_mutatable(&mut out);
        let gene_idx = rng.below(out.genes.len());
        let len = out.genes[gene_idx].instructions.len();
        let insn_idx = rng.below(len);
        let insn = random_instruction(rng, insn_idx, len, out.genes.len(), out.constants.len());
        out.genes[gene_idx].instructions[insn_idx] = insn;
        finalize(out)
    }

    /// Insertion mutation: insert a random valid instruction into a random gene.
    pub fn mutate_insertion(&self, rng: &mut impl MutationRng) -> Genome {
        let mut out = self.clone();
        prepare_mutatable(&mut out);
        if out.instruction_count() >= MAX_INSTRUCTIONS {
            return finalize(out);
        }
        let gene_idx = rng.below(out.genes.len());
        let len = out.genes[gene_idx].instructions.len();
        let pos = rng.below(len + 1);
        let insn = random_instruction(rng, pos, len + 1, out.genes.len(), out.constants.len());
        out.genes[gene_idx].instructions.insert(pos, insn);
        finalize(out)
    }

    /// Deletion mutation: delete one instruction, or a single-instruction gene
    /// if other genes exist. Never empties the genome.
    pub fn mutate_deletion(&self, rng: &mut impl MutationRng) -> Genome {
        let mut out = self.clone();
        prepare_mutatable(&mut out);
        if out.instruction_count() <= 1 {
            return finalize(out);
        }
        let gene_idx = rng.below(out.genes.len());
        let len = out.genes[gene_idx].instructions.len();
        if len > 1 {
            let pos = rng.below(len);
            out.genes[gene_idx].instructions.remove(pos);
        } else if out.genes.len() > 1 {
            out.genes.remove(gene_idx);
            remap_gene_refs_after_removal(&mut out.genes, gene_idx);
        }
        finalize(out)
    }

    /// Duplication mutation: randomly duplicate a gene or a tandem instruction segment.
    pub fn mutate_duplication(&self, rng: &mut impl MutationRng) -> Genome {
        if rng.next_bool() {
            self.mutate_gene_duplication(rng)
        } else {
            self.mutate_segment_duplication(rng)
        }
    }

    /// Duplicate a random gene (when gene/instruction limits allow).
    pub fn mutate_gene_duplication(&self, rng: &mut impl MutationRng) -> Genome {
        let mut out = self.clone();
        prepare_mutatable(&mut out);
        let total = out.instruction_count();
        let gene_idx = rng.below(out.genes.len());
        let gene_len = out.genes[gene_idx].instructions.len();
        if out.genes.len() >= MAX_GENES || total + gene_len > MAX_INSTRUCTIONS {
            return finalize(out);
        }
        let mut copy = out.genes[gene_idx].clone();
        copy.name = duplicate_name(&copy.name, out.genes.len());
        // Copy's promoter gene-activity references follow the same index shift
        // as the rest of the genome, applied below to every gene.
        let insert_at = gene_idx + 1;
        out.genes.insert(insert_at, copy);
        let new_len = out.genes.len();
        shift_gene_refs_after_insert(&mut out.genes, insert_at, new_len);
        finalize(out)
    }

    /// Duplicate a random tandem instruction segment within a gene.
    pub fn mutate_segment_duplication(&self, rng: &mut impl MutationRng) -> Genome {
        let mut out = self.clone();
        prepare_mutatable(&mut out);
        let total = out.instruction_count();
        if total >= MAX_INSTRUCTIONS {
            return finalize(out);
        }
        let gene_idx = rng.below(out.genes.len());
        let len = out.genes[gene_idx].instructions.len();
        let start = rng.below(len);
        let max_seg = (len - start).min(MAX_INSTRUCTIONS - total);
        if max_seg == 0 {
            return finalize(out);
        }
        let seg_len = 1 + rng.below(max_seg);
        let segment: Vec<Instruction> =
            out.genes[gene_idx].instructions[start..start + seg_len].to_vec();
        let insert_at = start + seg_len;
        out.genes[gene_idx]
            .instructions
            .splice(insert_at..insert_at, segment);
        finalize(out)
    }

    /// Inversion mutation: reverse a random instruction segment inside a gene.
    pub fn mutate_inversion(&self, rng: &mut impl MutationRng) -> Genome {
        let mut out = self.clone();
        prepare_mutatable(&mut out);
        let gene_idx = rng.below(out.genes.len());
        let len = out.genes[gene_idx].instructions.len();
        if len >= 2 {
            let a = rng.below(len);
            let b = rng.below(len);
            if a != b {
                let start = a.min(b);
                let end = a.max(b) + 1;
                out.genes[gene_idx].instructions[start..end].reverse();
            }
        }
        finalize(out)
    }

    /// Translocation mutation: move an instruction segment within or between genes.
    pub fn mutate_translocation(&self, rng: &mut impl MutationRng) -> Genome {
        let mut out = self.clone();
        prepare_mutatable(&mut out);
        let candidates: Vec<usize> = out
            .genes
            .iter()
            .enumerate()
            .filter(|(_, gene)| gene.instructions.len() >= 2)
            .map(|(idx, _)| idx)
            .collect();
        if candidates.is_empty() {
            return finalize(out);
        }
        let source_idx = candidates[rng.below(candidates.len())];
        let src_len = out.genes[source_idx].instructions.len();
        let start = rng.below(src_len);
        let max_len = if start == 0 {
            src_len - 1
        } else {
            src_len - start
        };
        let seg_len = 1 + rng.below(max_len);
        let segment: Vec<Instruction> = out.genes[source_idx]
            .instructions
            .drain(start..start + seg_len)
            .collect();
        let target_idx = if out.genes.len() <= 1 {
            0
        } else {
            rng.below(out.genes.len())
        };
        let target_len = out.genes[target_idx].instructions.len();
        let insert_pos = rng.below(target_len + 1);
        out.genes[target_idx]
            .instructions
            .splice(insert_pos..insert_pos, segment);
        finalize(out)
    }

    /// Regulatory mutation: edit a gene's promoter conditions/logic.
    pub fn mutate_regulatory(&self, rng: &mut impl MutationRng) -> Genome {
        let mut out = self.clone();
        prepare_mutatable(&mut out);
        let gene_idx = rng.below(out.genes.len());
        let gene_count = out.genes.len();
        let action = rng.below(4);
        let promoter = &mut out.genes[gene_idx].promoter;
        match action {
            0 => {
                if promoter.conditions.len() < MAX_PROMOTER_CONDITIONS {
                    promoter.conditions.push(random_condition(rng, gene_count));
                } else if !promoter.conditions.is_empty() {
                    let idx = rng.below(promoter.conditions.len());
                    promoter.conditions[idx] = random_condition(rng, gene_count);
                }
            }
            1 => {
                if !promoter.conditions.is_empty() {
                    let idx = rng.below(promoter.conditions.len());
                    promoter.conditions.remove(idx);
                }
            }
            2 => {
                if promoter.conditions.is_empty() {
                    promoter.conditions.push(random_condition(rng, gene_count));
                } else {
                    let idx = rng.below(promoter.conditions.len());
                    promoter.conditions[idx] = random_condition(rng, gene_count);
                }
            }
            _ => {
                promoter.logic = match promoter.logic {
                    PromoterLogic::All => PromoterLogic::Any,
                    PromoterLogic::Any => PromoterLogic::All,
                };
            }
        }
        finalize(out)
    }

    /// Crossover: mix a prefix of `self` genes with a suffix of `other` genes.
    ///
    /// Constant-pool references in transferred genes are remapped into a merged
    /// constant pool and `EXPRESS`/`SILENCE` references are remapped to the
    /// resulting gene indexes. Limits are enforced.
    pub fn mutate_crossover(&self, other: &Genome, rng: &mut impl MutationRng) -> Genome {
        self.crossover(other, rng, false)
            .expect("legacy crossover always produces a genome")
            .0
    }

    /// Conjugation for ruleset 3 (ADR-0030). Return a map from every new
    /// position to its old recipient position, with unmarked donor genes.
    /// Return None if a retained pool load cannot preserve its value.
    /// A rejected transfer consumes exactly the same draws as the legacy path.
    pub fn checked_crossover(
        &self,
        other: &Genome,
        rng: &mut impl MutationRng,
    ) -> Option<GeneTransfer> {
        let (genome, kept) = self.crossover(other, rng, true)?;
        let recipient_indices = (0..genome.genes.len())
            .map(|i| (i < kept).then_some(i))
            .collect();
        Some(GeneTransfer {
            genome,
            recipient_indices,
        })
    }

    fn crossover(
        &self,
        other: &Genome,
        rng: &mut impl MutationRng,
        checked: bool,
    ) -> Option<(Genome, usize)> {
        let split_a = rng.below(self.genes.len() + 1);
        let split_b = rng.below(other.genes.len() + 1);

        let mut merged_constants = self.constants.clone();
        merged_constants.truncate(MAX_CONSTANTS);

        // Provenance: (from_other, original_index, gene)
        let mut selected: Vec<(bool, usize, Gene)> = Vec::new();
        for (idx, gene) in self.genes.iter().take(split_a).enumerate() {
            selected.push((false, idx, gene.clone()));
        }
        for (idx, gene) in other.genes.iter().skip(split_b).enumerate() {
            let mut cloned = gene.clone();
            // Rulesets 1 and 2 merge even constants of subsequently dropped
            // genes. Checked transfers only need the retained instructions.
            if !checked {
                remap_pool_refs(&mut cloned, &other.constants, &mut merged_constants);
            }
            selected.push((true, split_b + idx, cloned));
        }
        if selected.is_empty() {
            if let Some(gene) = self.genes.first() {
                selected.push((false, 0, gene.clone()));
            } else {
                selected.push((false, 0, minimal_gene("G0")));
            }
        }
        // Enforce gene-count and instruction limits before remapping references.
        while selected.len() > MAX_GENES {
            selected.pop();
        }
        let mut total: usize = selected.iter().map(|(_, _, g)| g.instructions.len()).sum();
        while total > MAX_INSTRUCTIONS && selected.len() > 1 {
            if let Some((_, _, gene)) = selected.pop() {
                total -= gene.instructions.len();
            }
        }
        if total > MAX_INSTRUCTIONS
            && let Some((_, _, gene)) = selected.first_mut()
        {
            gene.instructions.truncate(MAX_INSTRUCTIONS);
        }
        if selected.is_empty() {
            selected.push((false, 0, minimal_gene("G0")));
        }

        let mut map_a: Vec<Option<usize>> = vec![None; self.genes.len()];
        let mut map_b: Vec<Option<usize>> = vec![None; other.genes.len()];
        for (new_idx, (from_other, old_idx, _)) in selected.iter().enumerate() {
            if *from_other {
                if let Some(slot) = map_b.get_mut(*old_idx)
                    && slot.is_none()
                {
                    *slot = Some(new_idx);
                }
            } else if let Some(slot) = map_a.get_mut(*old_idx)
                && slot.is_none()
            {
                *slot = Some(new_idx);
            }
        }
        let gene_total = selected.len();
        let kept = selected.iter().take_while(|(other, _, _)| !other).count();
        let mut valid = true;
        let mut genes = Vec::with_capacity(selected.len());
        for (new_idx, (from_other, _, mut gene)) in selected.into_iter().enumerate() {
            let map = if from_other { &map_b } else { &map_a };
            if checked {
                if from_other {
                    valid &= pool_references_exist(&gene, &other.constants)
                        && remap_pool_refs_strict(
                            &mut gene,
                            &other.constants,
                            &mut merged_constants,
                        );
                } else {
                    valid &= pool_references_exist(&gene, &self.constants);
                }
            }
            remap_gene_refs_in_gene(&mut gene, map, new_idx, gene_total, checked);
            genes.push(gene);
        }
        let mut noncoding = if rng.next_bool() {
            self.noncoding.clone()
        } else {
            other.noncoding.clone()
        };
        // Recombine KIN1 alleles at a single split point when both parents
        // carry a valid cassette. The non-coding layout (for example PHN1)
        // still comes from the single parent selected above. Legacy genomes
        // without KIN1 consume the same RNG stream as before.
        if let (Some(self_kin), Some(other_kin)) =
            (Kin1Cassette::decode(self), Kin1Cassette::decode(other))
        {
            let split = rng.below(KIN1_LOCI + 1);
            let self_loci = self_kin.loci();
            let other_loci = other_kin.loci();
            let mut loci = [0u16; KIN1_LOCI];
            for (index, locus) in loci.iter_mut().enumerate() {
                *locus = if index < split {
                    self_loci[index]
                } else {
                    other_loci[index]
                };
            }
            noncoding = with_kin1_cassette(&noncoding, &Kin1Cassette::from_loci(loci));
        }
        let genome = Genome {
            genes,
            constants: merged_constants,
            noncoding,
            mutator: self.mutator,
        };
        valid.then(|| (finalize(genome), kept))
    }

    /// Fragment exchange / horizontal transfer: replace or receive one gene from `donor`.
    pub fn mutate_fragment_exchange(&self, donor: &Genome, rng: &mut impl MutationRng) -> Genome {
        let donor_source = if donor.genes.is_empty() {
            vec![minimal_gene("Donor0")]
        } else {
            donor.genes.clone()
        };
        let donor_idx = rng.below(donor_source.len());
        let mut transferred = donor_source[donor_idx].clone();
        let mut merged_constants = self.constants.clone();
        merged_constants.truncate(MAX_CONSTANTS);
        remap_pool_refs(&mut transferred, &donor.constants, &mut merged_constants);

        let mut genes = self.genes.clone();
        if genes.is_empty() {
            clamp_gene_refs_in_gene(&mut transferred, 0, 1);
            genes.push(transferred);
        } else {
            let can_insert = genes.len() < MAX_GENES
                && genes.iter().map(|g| g.instructions.len()).sum::<usize>()
                    + transferred.instructions.len()
                    <= MAX_INSTRUCTIONS;
            let replace = !can_insert || rng.next_bool();
            if replace {
                let target = rng.below(genes.len());
                clamp_gene_refs_in_gene(&mut transferred, 0, genes.len());
                // If donor gene itself exceeds the whole budget, truncate safely.
                if transferred.instructions.len() > MAX_INSTRUCTIONS {
                    transferred.instructions.truncate(MAX_INSTRUCTIONS);
                }
                genes[target] = transferred;
            } else {
                let pos = rng.below(genes.len() + 1);
                // Existing gene references shift with insertion.
                let new_len = genes.len() + 1;
                shift_gene_refs_after_insert(&mut genes, pos, new_len);
                genes.insert(pos, transferred);
                // Transferred gene has donor-space refs: clamp into the new genome.
                let total = genes.len();
                clamp_gene_refs_in_gene(&mut genes[pos], pos, total);
            }
        }
        // Horizontal transfer can also move KIN1 identity: with two cassettes
        // a contiguous block of donor alleles replaces the recipient block at
        // the same loci; a recipient without KIN1 receives the donor cassette.
        // Genomes whose donor has no KIN1 keep the old RNG/byte behavior.
        let noncoding = match Kin1Cassette::decode(donor) {
            Some(donor_kin) => match Kin1Cassette::decode(self) {
                Some(recipient_kin) => {
                    let mut loci = recipient_kin.loci();
                    let donor_loci = donor_kin.loci();
                    let start = rng.below(KIN1_LOCI);
                    let len = 1 + rng.below(KIN1_LOCI - start);
                    loci[start..start + len].copy_from_slice(&donor_loci[start..start + len]);
                    with_kin1_cassette(&self.noncoding, &Kin1Cassette::from_loci(loci))
                }
                None => with_kin1_cassette(&self.noncoding, &donor_kin),
            },
            None => self.noncoding.clone(),
        };
        let genome = Genome {
            genes,
            constants: merged_constants,
            noncoding,
            mutator: self.mutator,
        };
        finalize(genome)
    }

    /// Genome duplication: duplicate all genes if both gene and instruction limits allow.
    pub fn mutate_genome_duplication(&self) -> Genome {
        let mut out = self.clone();
        prepare_mutatable(&mut out);
        let gene_count = out.genes.len();
        let total = out.instruction_count();
        if gene_count * 2 > MAX_GENES || total * 2 > MAX_INSTRUCTIONS {
            return finalize(out);
        }
        let copies: Vec<Gene> = out
            .genes
            .iter()
            .map(|gene| {
                let mut copy = gene.clone();
                for cond in &mut copy.promoter.conditions {
                    if let ConditionSource::GeneActive(idx) = cond.source {
                        let shifted = (idx as usize + gene_count).min(255) as u8;
                        cond.source = ConditionSource::GeneActive(shifted);
                    }
                }
                for insn in &mut copy.instructions {
                    if let Some(op @ (Opcode::Express | Opcode::Silence)) = insn.opcode() {
                        let old = insn.imm14_raw() as usize;
                        let new_idx = old + gene_count;
                        *insn = Instruction::encode_unsigned(
                            op,
                            insn.rd(),
                            insn.ra(),
                            insn.rb(),
                            new_idx as u16,
                        );
                    }
                }
                copy
            })
            .collect();
        out.genes.extend(copies);
        finalize(out)
    }

    /// Apply one `PHN1` phenotype-cassette mutation unconditionally.
    ///
    /// If the genome has no valid cassette, a canonical cassette is created
    /// from [`PhenotypeV1::default`] first (repairing a corrupt leading
    /// `PHN1` prefix in place or prepending a fresh cassette before unrelated
    /// non-coding bytes). Every call changes the decoded phenotype. Genes,
    /// constants and the VGEN v2 mutator locus are untouched.
    pub fn mutate_phenotype(
        &self,
        kind: PhenotypeMutationKind,
        rng: &mut impl MutationRng,
    ) -> Genome {
        let mut out = self.clone();
        prepare_mutatable(&mut out);
        let base = out.phenotype();
        let (mut cassette, tail) = cassette_base_for_mutation(&out.noncoding);
        match kind {
            PhenotypeMutationKind::Point => mutate_cassette_point(&mut cassette, rng),
            PhenotypeMutationKind::Inversion => mutate_cassette_inversion(&mut cassette, base, rng),
            PhenotypeMutationKind::Locus => mutate_cassette_locus(&mut cassette, rng),
        }
        normalise_cassette(&mut cassette);
        out.noncoding = build_noncoding_with_cassette(&cassette, &tail);
        finalize(out)
    }

    /// Apply a `PHN1` cassette mutation with a configurable probability in
    /// parts per million (`0..=1_000_000`).
    ///
    /// Returns an identical clone (without consuming RNG) when the
    /// probability is zero, and always mutates when it is `1_000_000`.
    /// Otherwise one `rng.below(1_000_000)` draw decides whether to mutate.
    pub fn mutate_phenotype_with_probability(
        &self,
        kind: PhenotypeMutationKind,
        probability_ppm: u32,
        rng: &mut impl MutationRng,
    ) -> Genome {
        let config = PhenotypeMutationConfig::new(kind, probability_ppm);
        if phenotype_target_hit(config, rng) {
            self.mutate_phenotype(kind, rng)
        } else {
            self.clone()
        }
    }

    /// Apply a standard unary mutation or, with the configured probability,
    /// retarget the event to a `PHN1` cassette mutation.
    ///
    /// With `config.probability_ppm == 0` no probability draw is consumed and
    /// this is identical to [`Genome::mutate`], preserving existing RNG
    /// streams, mutation spectrum and VGEN bytes.
    pub fn mutate_with_phenotype_config(
        &self,
        kind: MutationKind,
        config: PhenotypeMutationConfig,
        rng: &mut impl MutationRng,
    ) -> Genome {
        let config = config.sanitized();
        if phenotype_target_hit(config, rng) {
            self.mutate_phenotype(config.kind, rng)
        } else {
            self.mutate(kind, rng)
        }
    }

    /// Apply a mutator-locus-sampled mutation or, with the configured
    /// probability, retarget the event to a `PHN1` cassette mutation.
    ///
    /// With `config.probability_ppm == 0` this is identical to
    /// [`Genome::mutate_random`] with no extra RNG draws.
    pub fn mutate_random_with_phenotype_config(
        &self,
        config: PhenotypeMutationConfig,
        rng: &mut impl MutationRng,
    ) -> Genome {
        let config = config.sanitized();
        if phenotype_target_hit(config, rng) {
            self.mutate_phenotype(config.kind, rng)
        } else {
            self.mutate_random(rng)
        }
    }

    /// Apply one `KIN1` kin-identity locus mutation unconditionally.
    ///
    /// Exactly one of the eight `u16` alleles is replaced with a different
    /// deterministic random value. Non-coding layout (`PHN1`, tails), genes,
    /// constants and the mutator locus are preserved. Genomes without a valid
    /// `KIN1` cassette are returned unchanged: unary mutations never
    /// spontaneously create a kin identity (use
    /// [`crate::kin::with_kin1_cassette`] explicitly to establish one).
    pub fn mutate_kin1_locus(&self, rng: &mut impl MutationRng) -> Genome {
        let Some(cassette) = Kin1Cassette::decode(self) else {
            return self.clone();
        };
        let mut loci = cassette.loci();
        let locus = rng.below(KIN1_LOCI);
        let old_value = loci[locus];
        let mut new_value = rng.below(u16::MAX as usize + 1) as u16;
        if new_value == old_value {
            new_value = old_value.wrapping_add(1);
        }
        loci[locus] = new_value;
        let mut out = self.clone();
        out.noncoding = with_kin1_cassette(&out.noncoding, &Kin1Cassette::from_loci(loci));
        finalize(out)
    }

    /// Apply a `KIN1` locus mutation with a configurable probability in parts
    /// per million (`0..=1_000_000`).
    ///
    /// A genome without a valid `KIN1` cassette, or a probability of zero,
    /// returns an identical clone without consuming RNG.
    pub fn mutate_kin1_with_probability(
        &self,
        probability_ppm: u32,
        rng: &mut impl MutationRng,
    ) -> Genome {
        if Kin1Cassette::decode(self).is_none() || !kin1_target_hit(probability_ppm, rng) {
            self.clone()
        } else {
            self.mutate_kin1_locus(rng)
        }
    }

    /// Apply a standard unary mutation or, with the configured probability,
    /// retarget the event to one `KIN1` locus mutation.
    ///
    /// With `probability_ppm == 0`, or for a genome without a valid `KIN1`
    /// cassette, no probability draw is consumed and this is identical to
    /// [`Genome::mutate`], preserving legacy RNG streams and behavior.
    pub fn mutate_with_kin1_probability(
        &self,
        kind: MutationKind,
        probability_ppm: u32,
        rng: &mut impl MutationRng,
    ) -> Genome {
        if Kin1Cassette::decode(self).is_some() && kin1_target_hit(probability_ppm, rng) {
            self.mutate_kin1_locus(rng)
        } else {
            self.mutate(kind, rng)
        }
    }

    /// Apply a mutator-locus-sampled mutation or, with the configured
    /// probability, retarget the event to one `KIN1` locus mutation.
    ///
    /// With `probability_ppm == 0`, or for a genome without a valid `KIN1`
    /// cassette, no probability draw is consumed and this is identical to
    /// [`Genome::mutate_random`].
    pub fn mutate_random_with_kin1_probability(
        &self,
        probability_ppm: u32,
        rng: &mut impl MutationRng,
    ) -> Genome {
        if Kin1Cassette::decode(self).is_some() && kin1_target_hit(probability_ppm, rng) {
            self.mutate_kin1_locus(rng)
        } else {
            self.mutate_random(rng)
        }
    }
}

fn kin1_target_hit(probability_ppm: u32, rng: &mut impl MutationRng) -> bool {
    if probability_ppm == 0 {
        false
    } else if probability_ppm >= KIN1_MUTATION_PPM_SCALE {
        true
    } else {
        rng.below(KIN1_MUTATION_PPM_SCALE as usize) < probability_ppm as usize
    }
}

fn phenotype_target_hit(config: PhenotypeMutationConfig, rng: &mut impl MutationRng) -> bool {
    if config.probability_ppm == 0 {
        false
    } else if config.probability_ppm >= PHENOTYPE_MUTATION_PPM_SCALE {
        true
    } else {
        rng.below(PHENOTYPE_MUTATION_PPM_SCALE as usize) < config.probability_ppm as usize
    }
}

fn cassette_base_for_mutation(noncoding: &[u8]) -> ([u8; PHN1_CASSETTE_LEN], Vec<u8>) {
    if let Some(phenotype) = PhenotypeV1::decode_cassette(noncoding) {
        let tail = if noncoding.len() >= PHN1_CASSETTE_LEN {
            noncoding[PHN1_CASSETTE_LEN..].to_vec()
        } else {
            Vec::new()
        };
        return (phenotype.encode_cassette(), tail);
    }
    let cassette = PhenotypeV1::default().encode_cassette();
    if noncoding.len() >= PHN1_CASSETTE_LEN && noncoding[0..4] == PHN1_MAGIC {
        // Corrupt leading PHN1 header: repair the fixed-size prefix in place.
        (cassette, noncoding[PHN1_CASSETTE_LEN..].to_vec())
    } else {
        // Absent or truncated cassette: prepend a fresh cassette before any
        // unrelated non-coding payload (kept after it within bounds).
        (cassette, noncoding.to_vec())
    }
}

fn build_noncoding_with_cassette(cassette: &[u8; PHN1_CASSETTE_LEN], tail: &[u8]) -> Vec<u8> {
    let max_tail = MAX_NONCODING_BYTES.saturating_sub(PHN1_CASSETTE_LEN);
    let keep = tail.len().min(max_tail);
    let mut out = Vec::with_capacity(PHN1_CASSETTE_LEN + keep);
    out.extend_from_slice(cassette);
    out.extend_from_slice(&tail[..keep]);
    out
}

const CASSETTE_PAYLOAD_START: usize = 6;
const CASSETTE_PAYLOAD_END: usize = 21;
const CASSETTE_SHAPE_CLASS_OFFSET: usize = 18;
const CASSETTE_U16_OFFSETS: [usize; 7] = [6, 8, 10, 12, 14, 16, 19];

fn normalise_cassette(cassette: &mut [u8; PHN1_CASSETTE_LEN]) {
    if cassette[CASSETTE_SHAPE_CLASS_OFFSET] > SHAPE_CLASS_MAX {
        cassette[CASSETTE_SHAPE_CLASS_OFFSET] = SHAPE_CLASS_MAX;
    }
    cassette[21] = 0;
    cassette[22] = 0;
}

fn flip_cassette_u16_bit(
    cassette: &mut [u8; PHN1_CASSETTE_LEN],
    offset: usize,
    rng: &mut impl MutationRng,
) {
    let value = u16::from_le_bytes([cassette[offset], cassette[offset + 1]]);
    let bit = rng.below(16) as u32;
    let new_value = value ^ (1u16 << bit);
    let bytes = new_value.to_le_bytes();
    cassette[offset] = bytes[0];
    cassette[offset + 1] = bytes[1];
}

fn mutate_cassette_shape_class(cassette: &mut [u8; PHN1_CASSETTE_LEN], rng: &mut impl MutationRng) {
    let old = cassette[CASSETTE_SHAPE_CLASS_OFFSET].min(SHAPE_CLASS_MAX);
    // Pick one of the four classes different from `old` in 0..=4.
    let pick = rng.below(SHAPE_CLASS_MAX as usize) as u8;
    let new_class = if pick >= old { pick + 1 } else { pick };
    cassette[CASSETTE_SHAPE_CLASS_OFFSET] = new_class;
}

fn mutate_cassette_point(cassette: &mut [u8; PHN1_CASSETTE_LEN], rng: &mut impl MutationRng) {
    let field = rng.below(CASSETTE_U16_OFFSETS.len() + 1);
    if field < CASSETTE_U16_OFFSETS.len() {
        flip_cassette_u16_bit(cassette, CASSETTE_U16_OFFSETS[field], rng);
    } else {
        mutate_cassette_shape_class(cassette, rng);
    }
}

fn mutate_cassette_locus(cassette: &mut [u8; PHN1_CASSETTE_LEN], rng: &mut impl MutationRng) {
    let field = rng.below(CASSETTE_U16_OFFSETS.len() + 1);
    if field < CASSETTE_U16_OFFSETS.len() {
        let offset = CASSETTE_U16_OFFSETS[field];
        let old_value = u16::from_le_bytes([cassette[offset], cassette[offset + 1]]);
        let mut new_value = rng.below(u16::MAX as usize + 1) as u16;
        if new_value == old_value {
            new_value = old_value.wrapping_add(1);
        }
        let bytes = new_value.to_le_bytes();
        cassette[offset] = bytes[0];
        cassette[offset + 1] = bytes[1];
    } else {
        mutate_cassette_shape_class(cassette, rng);
    }
}

fn mutate_cassette_inversion(
    cassette: &mut [u8; PHN1_CASSETTE_LEN],
    base: PhenotypeV1,
    rng: &mut impl MutationRng,
) {
    const PAYLOAD_LEN: usize = CASSETTE_PAYLOAD_END - CASSETTE_PAYLOAD_START;
    let start = rng.below(PAYLOAD_LEN - 1);
    let max_len = PAYLOAD_LEN - start;
    let len = 2 + rng.below(max_len - 1);
    let begin = CASSETTE_PAYLOAD_START + start;
    cassette[begin..begin + len].reverse();
    normalise_cassette(cassette);
    if PhenotypeV1::decode_cassette(cassette) == Some(base) {
        // Reversing a constant/zero payload (for example a fresh default
        // cassette) is a no-op; flip the pigment_warm LSB to guarantee a
        // distinct allele.
        cassette[CASSETTE_PAYLOAD_START] ^= 1;
    }
}

/// Deterministically integrates one donor gene into a recipient genome.
///
/// The donor gene is selected by `locus % donor.genes.len()`. The recipient
/// insertion slot is `locus % (recipient.genes.len() + 1)` when the resulting
/// genome is valid; otherwise the gene at `locus % recipient.genes.len()` is
/// replaced. The returned genome is validated and always differs from both
/// parents. Neither `recipient` nor `donor` is modified.
///
/// The donor gene is relocated into the recipient constant pool and gene
/// index space:
/// * every `LOAD Rd, POOL[idx]` reference is remapped to a recipient pool
///   slot holding the same raw constant (deduplicated, appended when needed);
///   if the pool is full and the constant is absent the splice is refused;
/// * `EXPRESS`/`SILENCE` operands and promoter `ACTIVE:` conditions pointing
///   at the transferred donor gene are remapped to its new recipient index;
///   other donor gene indexes are clamped into the recipient gene range;
/// * when inserting in the middle of the recipient, existing recipient gene
///   references at or after the insertion slot are shifted by one.
///
/// The recipient's VGEN v2 mutator locus is inherited unchanged (the donor
/// locus is not transferred). Returns `None` when no changed, valid genome can
/// be produced.
pub fn integrate_donor_gene(recipient: &Genome, donor: &Genome, locus: u16) -> Option<Genome> {
    plan_gene_transfer(recipient, donor, locus).map(|(genome, _, _)| genome)
}

/// A checked change of a living recipient's gene list (ADR-0030).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneTransfer {
    /// New immutable program.
    pub genome: Genome,
    /// Origin of each new gene. Donor genes have no recipient mark.
    pub recipient_indices: Vec<Option<usize>>,
}

/// As for single-gene HGT, with exact source positions for epigenetic
/// marks. Invalid pool loads must not become reads of unrelated values.
pub fn checked_gene_transfer(
    recipient: &Genome,
    donor: &Genome,
    locus: u16,
) -> Option<GeneTransfer> {
    let (genome, index, insert) = plan_gene_transfer(recipient, donor, locus)?;
    let transferred = &donor.genes[usize::from(locus) % donor.genes.len()];
    if !pool_references_exist(transferred, &donor.constants) {
        return None;
    }
    let mut recipient_indices: Vec<_> = (0..recipient.genes.len()).map(Some).collect();
    if insert {
        recipient_indices.insert(index, None);
    } else {
        recipient_indices[index] = None;
    }
    for &old in recipient_indices.iter().flatten() {
        if !pool_references_exist(&recipient.genes[old], &recipient.constants) {
            return None;
        }
    }
    Some(GeneTransfer {
        genome,
        recipient_indices,
    })
}

fn pool_references_exist(gene: &Gene, constants: &[i32]) -> bool {
    gene.instructions.iter().all(|i| {
        i.opcode() != Some(Opcode::Load)
            || i.rb() != 1
            || usize::from(i.imm14_raw()) < constants.len()
    })
}

fn plan_gene_transfer(
    recipient: &Genome,
    donor: &Genome,
    locus: u16,
) -> Option<(Genome, usize, bool)> {
    if recipient.genes.is_empty() || donor.genes.is_empty() {
        return None;
    }
    let donor_index = (locus as usize) % donor.genes.len();
    let insert_at = (locus as usize) % (recipient.genes.len() + 1);
    if let Some(candidate) = remap_donor_gene_at(recipient, donor, donor_index, insert_at, true)
        && candidate != *recipient
        && candidate.validate().is_ok()
    {
        return Some((candidate, insert_at, true));
    }
    let replace_at = (locus as usize) % recipient.genes.len();
    if let Some(candidate) = remap_donor_gene_at(recipient, donor, donor_index, replace_at, false)
        && candidate != *recipient
        && candidate.validate().is_ok()
    {
        return Some((candidate, replace_at, false));
    }
    None
}

/// Low-level single-gene remap: clone `recipient`, copy one donor gene into
/// `target_index` (inserting or replacing), remap its constant-pool and gene
/// references, and validate the result. Parent genomes are left untouched.
pub fn remap_donor_gene_at(
    recipient: &Genome,
    donor: &Genome,
    donor_gene_index: usize,
    target_index: usize,
    insert: bool,
) -> Option<Genome> {
    if donor_gene_index >= donor.genes.len() || recipient.genes.is_empty() {
        return None;
    }
    if recipient.constants.len() > MAX_CONSTANTS || recipient.genes.len() > MAX_GENES {
        return None;
    }
    let resulting_gene_count = if insert {
        recipient.genes.len().checked_add(1)?
    } else {
        recipient.genes.len()
    };
    if resulting_gene_count > MAX_GENES {
        return None;
    }
    let max_target = if insert {
        recipient.genes.len()
    } else {
        recipient.genes.len().saturating_sub(1)
    };
    if target_index > max_target {
        return None;
    }

    let mut transferred = donor.genes[donor_gene_index].clone();
    let mut merged_constants = recipient.constants.clone();
    if !remap_pool_refs_strict(&mut transferred, &donor.constants, &mut merged_constants) {
        return None;
    }
    remap_donor_gene_refs(
        &mut transferred,
        donor_gene_index,
        target_index,
        resulting_gene_count,
    );

    let mut genes = recipient.genes.clone();
    if insert {
        shift_gene_refs_after_insert(&mut genes, target_index, resulting_gene_count);
        genes.insert(target_index, transferred);
    } else {
        genes[target_index] = transferred;
    }
    let candidate = Genome {
        genes,
        constants: merged_constants,
        noncoding: recipient.noncoding.clone(),
        mutator: recipient.mutator,
    };
    candidate.validate().ok()?;
    Some(candidate)
}

fn merge_constant_strict(merged: &mut Vec<i32>, value: i32) -> Option<u16> {
    if let Some(pos) = merged.iter().position(|c| *c == value) {
        return Some(pos as u16);
    }
    if merged.len() >= MAX_CONSTANTS {
        return None;
    }
    merged.push(value);
    Some((merged.len() - 1) as u16)
}

fn remap_pool_refs_strict(
    gene: &mut Gene,
    source_constants: &[i32],
    merged: &mut Vec<i32>,
) -> bool {
    for insn in &mut gene.instructions {
        if let Some(Opcode::Load) = insn.opcode()
            && insn.rb() == 1
        {
            let old_idx = insn.imm14_raw() as usize;
            if old_idx < source_constants.len() {
                let value = source_constants[old_idx];
                let Some(new_idx) = merge_constant_strict(merged, value) else {
                    return false;
                };
                *insn = Instruction::encode_unsigned(
                    Opcode::Load,
                    insn.rd(),
                    insn.ra(),
                    insn.rb(),
                    new_idx,
                );
            }
        }
    }
    true
}

fn remap_donor_gene_refs(
    gene: &mut Gene,
    donor_index: usize,
    target_index: usize,
    resulting_gene_count: usize,
) {
    let max_index = resulting_gene_count.saturating_sub(1);
    for cond in &mut gene.promoter.conditions {
        if let ConditionSource::GeneActive(idx) = cond.source {
            let old = idx as usize;
            let mapped = if old == donor_index {
                target_index
            } else {
                old.min(max_index)
            };
            cond.source = ConditionSource::GeneActive(mapped.min(255) as u8);
        }
    }
    for insn in &mut gene.instructions {
        if let Some(op @ (Opcode::Express | Opcode::Silence)) = insn.opcode() {
            let old = insn.imm14_raw() as usize;
            let mapped = if old == donor_index {
                target_index
            } else {
                old.min(max_index)
            };
            *insn = Instruction::encode_unsigned(
                op,
                insn.rd(),
                insn.ra(),
                insn.rb(),
                mapped.min(max_index) as u16,
            );
        }
    }
}

fn finalize(mut genome: Genome) -> Genome {
    prepare_mutatable(&mut genome);
    sanitize_refs(&mut genome);
    genome
}

fn minimal_gene(name: &str) -> Gene {
    Gene::new(name, vec![Instruction::encode(Opcode::Halt, 0, 0, 0, 0)])
}

fn sanitize_gene_name(name: &str, index: usize) -> String {
    if validate_gene_name(name).is_ok() {
        return name.to_string();
    }
    let mut filtered: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if filtered.is_empty() {
        filtered = format!("G{index}");
    }
    if !filtered
        .chars()
        .next()
        .map(|c| c.is_ascii_alphabetic() || c == '_')
        .unwrap_or(false)
    {
        filtered.insert(0, 'G');
    }
    filtered.truncate(MAX_GENE_NAME_LEN);
    if filtered.is_empty() {
        "G0".to_string()
    } else {
        filtered
    }
}

fn duplicate_name(name: &str, existing_count: usize) -> String {
    let suffix = format!("_d{existing_count}");
    let base = if validate_gene_name(name).is_ok() {
        name
    } else {
        "G"
    };
    let max_base = MAX_GENE_NAME_LEN.saturating_sub(suffix.len());
    let mut out = base.chars().take(max_base).collect::<String>();
    if out.is_empty() {
        out.push('G');
    }
    out.push_str(&suffix);
    if validate_gene_name(&out).is_ok() {
        out
    } else {
        "G_dup".to_string()
    }
}

/// Ensure a genome is structurally mutatable and within hard limits.
fn prepare_mutatable(genome: &mut Genome) {
    if let Some(locus) = genome.mutator {
        let sanitized = locus.sanitized();
        genome.mutator = Some(sanitized);
    }
    if genome.genes.is_empty() {
        genome.genes.push(minimal_gene("G0"));
    }
    if genome.genes.len() > MAX_GENES {
        genome.genes.truncate(MAX_GENES);
    }
    for (index, gene) in genome.genes.iter_mut().enumerate() {
        if validate_gene_name(&gene.name).is_err() {
            gene.name = sanitize_gene_name(&gene.name, index);
        }
        if gene.expression_cost < 0 {
            gene.expression_cost = 0;
        }
        if gene.promoter.conditions.len() > MAX_PROMOTER_CONDITIONS {
            gene.promoter.conditions.truncate(MAX_PROMOTER_CONDITIONS);
        }
        for cond in &mut gene.promoter.conditions {
            if let ConditionSource::Channel(ch) = cond.source
                && ch >= 16
            {
                cond.source = ConditionSource::Channel(0);
            }
        }
        if gene.instructions.is_empty() {
            gene.instructions
                .push(Instruction::encode(Opcode::Halt, 0, 0, 0, 0));
        }
    }
    let total = genome.instruction_count();
    if total > MAX_INSTRUCTIONS {
        let mut excess = total - MAX_INSTRUCTIONS;
        for gene in genome.genes.iter_mut().rev() {
            if excess == 0 {
                break;
            }
            let removable = gene.instructions.len().saturating_sub(1);
            let remove = excess.min(removable);
            if remove > 0 {
                let new_len = gene.instructions.len() - remove;
                gene.instructions.truncate(new_len);
                excess -= remove;
            }
        }
    }
    if genome.constants.len() > MAX_CONSTANTS {
        genome.constants.truncate(MAX_CONSTANTS);
    }
    if genome.noncoding.len() > MAX_NONCODING_BYTES {
        genome.noncoding.truncate(MAX_NONCODING_BYTES);
    }
}

/// Clamp all instruction references into safe ranges.
fn sanitize_refs(genome: &mut Genome) {
    let gene_count = genome.genes.len();
    let constant_count = genome.constants.len();
    for gene in &mut genome.genes {
        let len = gene.instructions.len();
        for (pc, slot) in gene.instructions.iter_mut().enumerate() {
            let insn = *slot;
            let Some(op) = insn.opcode() else {
                continue;
            };
            match op {
                Opcode::Jmp | Opcode::Jeq | Opcode::Jne | Opcode::Jlt | Opcode::Jge => {
                    if len == 0 {
                        continue;
                    }
                    let raw_target = pc as i64 + 1 + insn.imm14() as i64;
                    let target = raw_target.clamp(0, len as i64 - 1) as usize;
                    if let Some(offset) = Instruction::jump_offset(pc, target) {
                        *slot = Instruction::encode(op, insn.rd(), insn.ra(), insn.rb(), offset);
                    }
                }
                Opcode::Express | Opcode::Silence => {
                    if gene_count == 0 {
                        continue;
                    }
                    let raw = insn.imm14_raw() as usize;
                    let target = raw.min(gene_count - 1);
                    if target != raw {
                        *slot = Instruction::encode_unsigned(
                            op,
                            insn.rd(),
                            insn.ra(),
                            insn.rb(),
                            target as u16,
                        );
                    }
                }
                Opcode::Integrate => {
                    if gene_count == 0 {
                        continue;
                    }
                    let raw = insn.imm14_raw() as usize;
                    let locus = raw.min(gene_count - 1);
                    if locus != raw {
                        *slot = Instruction::encode_unsigned(
                            op,
                            insn.rd(),
                            insn.ra(),
                            insn.rb(),
                            locus as u16,
                        );
                    }
                }
                Opcode::Load if insn.rb() == 1 => {
                    if constant_count == 0 {
                        continue;
                    }
                    let raw = insn.imm14_raw() as usize;
                    if raw >= constant_count {
                        *slot = Instruction::encode_unsigned(
                            op,
                            insn.rd(),
                            insn.ra(),
                            insn.rb(),
                            (constant_count - 1) as u16,
                        );
                    }
                }
                _ => {}
            }
        }
    }
}

fn shift_gene_refs_after_insert(genes: &mut [Gene], insert_at: usize, gene_count: usize) {
    for gene in genes.iter_mut() {
        for cond in &mut gene.promoter.conditions {
            if let ConditionSource::GeneActive(idx) = cond.source
                && idx as usize >= insert_at
            {
                let shifted = (idx as usize + 1).min(255) as u8;
                cond.source = ConditionSource::GeneActive(shifted);
            }
        }
        for insn in &mut gene.instructions {
            if let Some(op @ (Opcode::Express | Opcode::Silence)) = insn.opcode() {
                let old = insn.imm14_raw() as usize;
                if old >= insert_at {
                    let new_idx = (old + 1).min(gene_count.saturating_sub(1));
                    *insn = Instruction::encode_unsigned(
                        op,
                        insn.rd(),
                        insn.ra(),
                        insn.rb(),
                        new_idx as u16,
                    );
                }
            }
        }
    }
}

fn remap_gene_refs_after_removal(genes: &mut [Gene], removed: usize) {
    let gene_count = genes.len();
    if gene_count == 0 {
        return;
    }
    let fallback = removed.min(gene_count - 1);
    for gene in genes.iter_mut() {
        for cond in &mut gene.promoter.conditions {
            if let ConditionSource::GeneActive(idx) = cond.source {
                let old = idx as usize;
                let new_idx = if old > removed {
                    old - 1
                } else if old == removed {
                    fallback
                } else {
                    old
                };
                cond.source = ConditionSource::GeneActive(new_idx.min(255) as u8);
            }
        }
        for insn in &mut gene.instructions {
            if let Some(op @ (Opcode::Express | Opcode::Silence)) = insn.opcode() {
                let old = insn.imm14_raw() as usize;
                let new_idx = if old > removed {
                    old - 1
                } else if old == removed {
                    fallback
                } else {
                    old
                };
                *insn = Instruction::encode_unsigned(
                    op,
                    insn.rd(),
                    insn.ra(),
                    insn.rb(),
                    new_idx.min(gene_count - 1) as u16,
                );
            }
        }
    }
}

fn remap_gene_refs_in_gene(
    gene: &mut Gene,
    map: &[Option<usize>],
    self_index: usize,
    gene_count: usize,
    remap_promoter: bool,
) {
    let fallback = self_index.min(gene_count.saturating_sub(1));
    let remap = |old| {
        map.get(old)
            .copied()
            .flatten()
            .unwrap_or(fallback)
            .min(gene_count.saturating_sub(1))
    };
    if remap_promoter {
        for condition in &mut gene.promoter.conditions {
            if let ConditionSource::GeneActive(old) = condition.source {
                condition.source = ConditionSource::GeneActive(remap(usize::from(old)) as u8);
            }
        }
    }
    for insn in &mut gene.instructions {
        if let Some(op @ (Opcode::Express | Opcode::Silence)) = insn.opcode() {
            let old = insn.imm14_raw() as usize;
            let new_idx = remap(old);
            *insn =
                Instruction::encode_unsigned(op, insn.rd(), insn.ra(), insn.rb(), new_idx as u16);
        }
    }
}

fn clamp_gene_refs_in_gene(gene: &mut Gene, _self_index: usize, gene_count: usize) {
    let max_index = gene_count.saturating_sub(1);
    for insn in &mut gene.instructions {
        if let Some(op @ (Opcode::Express | Opcode::Silence)) = insn.opcode() {
            let old = insn.imm14_raw() as usize;
            let new_idx = old.min(max_index);
            *insn =
                Instruction::encode_unsigned(op, insn.rd(), insn.ra(), insn.rb(), new_idx as u16);
        }
    }
}

fn merge_constant(merged: &mut Vec<i32>, value: i32) -> u16 {
    if let Some(pos) = merged.iter().position(|c| *c == value) {
        return pos as u16;
    }
    if merged.len() < MAX_CONSTANTS {
        merged.push(value);
        (merged.len() - 1) as u16
    } else {
        0
    }
}

fn remap_pool_refs(gene: &mut Gene, source_constants: &[i32], merged: &mut Vec<i32>) {
    for insn in &mut gene.instructions {
        if let Some(Opcode::Load) = insn.opcode()
            && insn.rb() == 1
        {
            let old_idx = insn.imm14_raw() as usize;
            if old_idx < source_constants.len() {
                let value = source_constants[old_idx];
                let new_idx = merge_constant(merged, value);
                *insn = Instruction::encode_unsigned(
                    Opcode::Load,
                    insn.rd(),
                    insn.ra(),
                    insn.rb(),
                    new_idx,
                );
            }
        }
    }
}

fn random_condition(rng: &mut impl MutationRng, gene_count: usize) -> Condition {
    let source = if rng.next_bool() {
        let ch = rng.below(16) as u8;
        ConditionSource::Channel(ch)
    } else {
        let idx = rng.below(gene_count.max(1)) as u8;
        ConditionSource::GeneActive(idx)
    };
    let op = CompareOp::ALL[rng.below(CompareOp::ALL.len())];
    let threshold = (rng.below(201) as i32 - 100) * Q16_ONE;
    Condition {
        source,
        op,
        threshold,
    }
}

fn reg(rng: &mut impl MutationRng) -> u8 {
    rng.below(16) as u8
}

fn random_instruction(
    rng: &mut impl MutationRng,
    pc: usize,
    gene_len: usize,
    gene_count: usize,
    constant_count: usize,
) -> Instruction {
    use Opcode::*;
    let op = Opcode::ALL[rng.below(Opcode::ALL.len())];
    match op {
        Add | Sub | Mul | Div | Min | Max | And | Or => {
            Instruction::encode(op, reg(rng), reg(rng), reg(rng), 0)
        }
        Cmp => Instruction::encode(op, 0, reg(rng), reg(rng), 0),
        Not => Instruction::encode(op, reg(rng), reg(rng), 0, 0),
        Jmp | Jeq | Jne | Jlt | Jge => {
            let target = rng.below(gene_len.max(1));
            let offset = Instruction::jump_offset(pc, target).unwrap_or(0);
            Instruction::encode(op, 0, 0, 0, offset)
        }
        Skip | Halt | Replicate | Divide => Instruction::encode(op, 0, 0, 0, 0),
        Load => {
            let rd = reg(rng);
            match rng.below(3) {
                0 => {
                    let offset = rng.below(33) as i32 - 16;
                    Instruction::encode(Load, rd, reg(rng), 0, offset as i16)
                }
                1 => {
                    let idx = if constant_count > 0 {
                        rng.below(constant_count)
                    } else {
                        0
                    };
                    Instruction::encode_unsigned(Load, rd, 0, 1, idx as u16)
                }
                _ => {
                    let imm = rng.below(201) as i32 - 100;
                    Instruction::encode(Load, rd, 0, 2, imm as i16)
                }
            }
        }
        Store => {
            let offset = rng.below(33) as i32 - 16;
            Instruction::encode(Store, reg(rng), reg(rng), 0, offset as i16)
        }
        Inc | Dec => Instruction::encode(op, reg(rng), reg(rng), 0, 0),
        Sense | Gradient | Scan => Instruction::encode(op, reg(rng), reg(rng), 0, 0),
        Move => Instruction::encode(Move, 0, reg(rng), reg(rng), 0),
        Rotate | Thrust => Instruction::encode(op, 0, reg(rng), 0, 0),
        Absorb | Synthesize | Emit => Instruction::encode(op, 0, reg(rng), reg(rng), 0),
        Convert => Instruction::encode(Convert, reg(rng), reg(rng), reg(rng), 0),
        Receive => Instruction::encode(Receive, reg(rng), reg(rng), 0, 0),
        Attach | Detach | Repair | Reinforce | Puncture | Exchange => {
            Instruction::encode(op, 0, reg(rng), 0, 0)
        }
        Transfer => Instruction::encode(Transfer, reg(rng), reg(rng), reg(rng), 0),
        Digest => Instruction::encode(Digest, 0, reg(rng), reg(rng), 0),
        Express | Silence => {
            let idx = if gene_count > 0 {
                rng.below(gene_count)
            } else {
                0
            };
            Instruction::encode_unsigned(op, 0, 0, 0, idx as u16)
        }
        Integrate => {
            let locus = if gene_count > 0 {
                rng.below(gene_count)
            } else {
                0
            };
            Instruction::encode_unsigned(Integrate, 0, 0, 0, locus as u16)
        }
    }
}

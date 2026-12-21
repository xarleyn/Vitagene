//! Text assembler and disassembler for ISA v1 genomes.
//!
//! # Assembly syntax
//!
//! ```text
//! ; comments start with ';' or '//'
//! CONST <q16.16 literal>          ; optional, appends to genome constant pool
//! NONCODING <hex bytes>           ; optional, appends non-coding bytes
//! NONCODING PHN1 [WARM <q16.16>] [COOL <q16.16>] [DARK <q16.16>]
//!     [SAT <q16.16>] [WALL <q16.16>] [WAVINESS <q16.16>]
//!     [SHAPE Round|Wavy|Lobed|Rod|Polygon|0..=4] [PARAM <u16>]
//!                                 ; optional canonical 23-byte PHN1 cassette
//! MUTATOR FIDELITY <q16.16> CROSSOVER <u16> WEIGHTS <9 x u16>
//!                                 ; optional VGEN v2 mutator locus
//!
//! GENE <Name> [PRIORITY <i16>] [COST <q16.16>]
//!     [WHEN [ALL|ANY] <source> <op> <q16.16> [AND|OR <source> <op> <q16.16>]*]
//!     <label>:
//!     <instruction>
//!     .word <u32>
//! END
//! ```
//!
//! Registers are `R0..R15`. Channel operands are channel names
//! (`NUTRIENTS`, `ENERGY`, ...) or numeric ids `0..15`. Promoter condition
//! sources are channel names or `ACTIVE:<gene index>`.
//!
//! Pseudo-instructions: anywhere a register operand is expected, a Q16.16
//! numeric literal is accepted. The assembler picks a scratch register not
//! referenced by any instruction in that gene and expands the literal into a
//! `LOAD` (small integer immediate or constant-pool load) plus the register
//! form. This covers `CMP R0, 20`, `THRUST 0.8`, `ABSORB NUTRIENTS, 5`, etc.
//! Labels (`Consume:`) resolve to instruction indexes within the gene and are
//! encoded as relative jump offsets.

mod assembler;
mod disasm;
mod error;
mod parser;

pub use error::AsmError;

use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::fixed::format_q16;
use crate::genome::{ConditionSource, Genome, GenomeError, PromoterLogic};
use crate::isa::Channel;
use crate::phenotype::{PHN1_CASSETTE_LEN, PhenotypeV1, SHAPE_CLASS_NAMES, q0_16_to_q16};

use assembler::assemble_parsed;
use disasm::format_instruction;
use parser::parse_top_level;

/// Parse assembly source into a [`Genome`].
pub fn assemble(source: &str) -> Result<Genome, AsmError> {
    let parsed = parse_top_level(source)?;
    assemble_parsed(parsed)
}

/// Parse assembly source and encode it to canonical genome bytes.
pub fn assemble_to_bytes(source: &str) -> Result<Vec<u8>, AsmError> {
    let genome = assemble(source)?;
    Ok(genome.encode()?)
}

/// Disassemble a genome into readable, reassemblable assembly text.
///
/// For every valid genome, `assemble(&disassemble(g))` re-encodes to the same
/// canonical bytes (non-canonical instruction words are emitted as `.word`).
pub fn disassemble(genome: &Genome) -> String {
    let mut out = String::new();
    if let Some(locus) = genome.mutator {
        let _ = write!(
            out,
            "MUTATOR FIDELITY {} CROSSOVER {} WEIGHTS",
            format_q16(locus.fidelity_q16 as i32),
            locus.crossover_weight
        );
        for weight in locus.weights {
            let _ = write!(out, " {weight}");
        }
        let _ = writeln!(out);
    }
    for constant in &genome.constants {
        let _ = writeln!(out, "CONST {}", format_q16(*constant));
    }
    if !genome.constants.is_empty() {
        out.push('\n');
    }
    if genome.mutator.is_some() {
        out.push('\n');
    }
    if !genome.noncoding.is_empty() {
        let canonical_phn1 = (genome.noncoding.len() >= PHN1_CASSETTE_LEN)
            .then(|| PhenotypeV1::decode_cassette(&genome.noncoding))
            .flatten()
            .filter(|phenotype| {
                phenotype.encode_cassette().as_slice() == &genome.noncoding[..PHN1_CASSETTE_LEN]
            });
        if let Some(phenotype) = canonical_phn1 {
            let _ = writeln!(
                out,
                "NONCODING PHN1 WARM {} COOL {} DARK {} SAT {} WALL {} WAVINESS {} SHAPE {} PARAM {}",
                format_q16(q0_16_to_q16(phenotype.pigment_warm)),
                format_q16(q0_16_to_q16(phenotype.pigment_cool)),
                format_q16(q0_16_to_q16(phenotype.pigment_dark)),
                format_q16(q0_16_to_q16(phenotype.pigment_sat)),
                format_q16(q0_16_to_q16(phenotype.wall_thickness)),
                format_q16(q0_16_to_q16(phenotype.wall_waviness)),
                SHAPE_CLASS_NAMES[phenotype.shape_class as usize],
                phenotype.shape_param
            );
            if genome.noncoding.len() > PHN1_CASSETTE_LEN {
                out.push_str("NONCODING ");
                for byte in &genome.noncoding[PHN1_CASSETTE_LEN..] {
                    let _ = write!(out, "{byte:02X}");
                }
                out.push('\n');
            }
            out.push('\n');
        } else {
            out.push_str("NONCODING ");
            for byte in &genome.noncoding {
                let _ = write!(out, "{byte:02X}");
            }
            out.push_str("\n\n");
        }
    }
    for (gene_index, gene) in genome.genes.iter().enumerate() {
        if gene_index > 0 {
            out.push('\n');
        }
        let _ = write!(
            out,
            "GENE {} PRIORITY {} COST {}",
            gene.name,
            gene.priority,
            format_q16(gene.expression_cost)
        );
        if !gene.promoter.conditions.is_empty() || gene.promoter.logic == PromoterLogic::Any {
            let _ = write!(out, " WHEN {}", gene.promoter.logic.keyword());
            let joiner = match gene.promoter.logic {
                PromoterLogic::All => " AND ",
                PromoterLogic::Any => " OR ",
            };
            for (i, cond) in gene.promoter.conditions.iter().enumerate() {
                if i == 0 {
                    out.push(' ');
                } else {
                    out.push_str(joiner);
                }
                let source = match cond.source {
                    ConditionSource::Channel(idx) => Channel::from_u8(idx)
                        .map(|ch| ch.name().to_string())
                        .unwrap_or_else(|| idx.to_string()),
                    ConditionSource::GeneActive(idx) => format!("ACTIVE:{idx}"),
                };
                let _ = write!(
                    out,
                    "{source} {} {}",
                    cond.op.symbol(),
                    format_q16(cond.threshold)
                );
            }
        }
        out.push('\n');

        // Collect valid jump target positions so they can be labeled.
        let mut labels = BTreeSet::new();
        for (pc, insn) in gene.instructions.iter().enumerate() {
            if let Some(target) = insn.jump_target(pc, gene.instructions.len()) {
                labels.insert(target);
            }
        }
        for (pc, insn) in gene.instructions.iter().enumerate() {
            if labels.contains(&pc) {
                let _ = writeln!(out, "L{pc}:");
            }
            let text = format_instruction(*insn, pc, gene.instructions.len())
                .unwrap_or_else(|| format!(".word 0x{:08X}", insn.word()));
            let _ = writeln!(out, "    {text}");
        }
        out.push_str("END\n");
    }
    out
}

/// Decode canonical genome bytes and disassemble them.
pub fn disassemble_bytes(bytes: &[u8]) -> Result<String, GenomeError> {
    Ok(disassemble(&Genome::decode(bytes)?))
}

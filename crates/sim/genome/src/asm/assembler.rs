use std::collections::BTreeMap;

use crate::genome::{Gene, Genome, validate_gene_name};
use crate::isa::{
    IMM14_MAX, IMM14_MIN, Instruction, MAX_CONSTANTS, MAX_INSTRUCTIONS, Opcode, Q16_ONE,
};

use super::error::AsmError;
use super::parser::*;

// ---------------------------------------------------------------------------
// Per-gene assembly
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum JumpTarget {
    Label(String),
    Absolute(usize),
}

#[derive(Debug, Clone)]
struct JumpFixup {
    word_index: usize,
    pc: usize,
    target: JumpTarget,
    line: usize,
}

#[derive(Debug, Clone)]
struct GeneRefFixup {
    local_insn_index: usize,
    opcode: Opcode,
    name: String,
    line: usize,
}

struct GeneAsm<'a> {
    out: Vec<Instruction>,
    constants: &'a mut Vec<i32>,
    free_regs: Vec<u8>,
    gene_label: String,
    jump_fixups: Vec<JumpFixup>,
    gene_ref_fixups: Vec<GeneRefFixup>,
}

impl<'a> GeneAsm<'a> {
    fn new(constants: &'a mut Vec<i32>, free_regs: Vec<u8>, gene_name: &str) -> Self {
        Self {
            out: Vec::new(),
            constants,
            free_regs,
            gene_label: gene_name.to_string(),
            jump_fixups: Vec::new(),
            gene_ref_fixups: Vec::new(),
        }
    }

    fn load_constant(&mut self, reg: u8, value: i32, line: usize) -> Result<Instruction, AsmError> {
        if value % Q16_ONE == 0 {
            let int_val = value / Q16_ONE;
            if (IMM14_MIN..=IMM14_MAX).contains(&int_val) {
                return Ok(Instruction::encode(Opcode::Load, reg, 0, 2, int_val as i16));
            }
        }
        let index = if let Some(pos) = self.constants.iter().position(|c| *c == value) {
            pos
        } else {
            if self.constants.len() >= MAX_CONSTANTS {
                return Err(AsmError::limit(
                    line,
                    format!("constant pool exceeds {MAX_CONSTANTS} entries"),
                ));
            }
            self.constants.push(value);
            self.constants.len() - 1
        };
        Ok(Instruction::encode_unsigned(
            Opcode::Load,
            reg,
            0,
            1,
            index as u16,
        ))
    }

    fn resolve_values(&mut self, values: &[Value], line: usize) -> Result<Vec<u8>, AsmError> {
        let literals = values.iter().filter(|v| matches!(v, Value::Lit(_))).count();
        if self.free_regs.len() < literals {
            return Err(AsmError::limit(
                line,
                format!(
                    "pseudo-instruction needs {literals} free scratch register(s), but only {} are unused in gene {}",
                    self.free_regs.len(),
                    self.gene_label
                ),
            ));
        }
        let scratch: Vec<u8> = self.free_regs[..literals].to_vec();
        let mut scratch = scratch.into_iter();
        let mut regs = Vec::with_capacity(values.len());
        for value in values {
            match value {
                Value::Reg(reg) => regs.push(*reg),
                Value::Lit(q) => {
                    let reg = scratch.next().expect("scratch count checked");
                    let load = self.load_constant(reg, *q, line)?;
                    self.out.push(load);
                    regs.push(reg);
                }
            }
        }
        Ok(regs)
    }

    fn emit(&mut self, insn: Instruction) {
        self.out.push(insn);
    }
}

pub(super) fn assemble_parsed(parsed: ParsedSource) -> Result<Genome, AsmError> {
    let mut constants = parsed.constants;
    let mut genes: Vec<Gene> = Vec::with_capacity(parsed.genes.len());
    let mut all_gene_ref_fixups: Vec<(usize, GeneRefFixup)> = Vec::new();
    let mut total_instructions = 0usize;

    for source in parsed.genes {
        // Determine registers explicitly mentioned anywhere in the gene body.
        let mut used_mask: u16 = 0;
        for item in &source.items {
            if let BodyItem::Insn { tokens, .. } = item {
                for tok in &tokens[1..] {
                    if let Some(reg) = parse_register(tok) {
                        used_mask |= 1 << reg;
                    }
                }
            }
        }
        let free_regs: Vec<u8> = (0..16u8)
            .filter(|reg| used_mask & (1 << reg) == 0)
            .collect();

        let labels_line: BTreeMap<String, usize> = BTreeMap::new();
        let mut labels = labels_line;
        let mut asm = GeneAsm::new(&mut constants, free_regs, &source.name);

        for item in source.items {
            match item {
                BodyItem::Label { name, line } => {
                    if labels.contains_key(&name) {
                        return Err(AsmError::DuplicateLabel { line, label: name });
                    }
                    labels.insert(name, asm.out.len());
                }
                BodyItem::Word { word } => {
                    asm.out.push(Instruction::from_word(word));
                }
                BodyItem::Insn { tokens, line } => {
                    assemble_instruction(&mut asm, &tokens, line)?;
                }
            }
        }
        let gene_len = asm.out.len();
        if gene_len == 0 {
            return Err(AsmError::syntax(
                source.line,
                format!("gene {} has no instructions", source.name),
            ));
        }
        total_instructions = total_instructions.saturating_add(gene_len);
        if total_instructions > MAX_INSTRUCTIONS {
            return Err(AsmError::limit(
                source.line,
                format!("genome exceeds {MAX_INSTRUCTIONS} instructions"),
            ));
        }
        // Resolve jumps in this gene.
        for fixup in asm.jump_fixups {
            let target = match &fixup.target {
                JumpTarget::Label(label) => match labels.get(label) {
                    Some(pos) => *pos,
                    None => {
                        return Err(AsmError::UndefinedLabel {
                            line: fixup.line,
                            label: label.clone(),
                        });
                    }
                },
                JumpTarget::Absolute(pos) => *pos,
            };
            if target >= gene_len {
                return Err(AsmError::syntax(
                    fixup.line,
                    format!(
                        "jump target {target} is out of range for gene {} ({gene_len} instructions)",
                        source.name
                    ),
                ));
            }
            let offset = Instruction::jump_offset(fixup.pc, target).ok_or_else(|| {
                AsmError::syntax(fixup.line, "jump offset does not fit in 14 bits")
            })?;
            asm.out[fixup.word_index] = asm.out[fixup.word_index].with_imm14(offset);
        }
        let gene_index = genes.len();
        for mutation in asm.gene_ref_fixups {
            all_gene_ref_fixups.push((gene_index, mutation));
        }
        genes.push(Gene {
            name: source.name,
            promoter: source.promoter,
            priority: source.priority,
            expression_cost: source.expression_cost,
            instructions: asm.out,
        });
    }

    // Resolve gene-name references in EXPRESS / SILENCE.
    let mut name_counts: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for (idx, gene) in genes.iter().enumerate() {
        name_counts
            .entry(gene.name.clone())
            .and_modify(|(count, _)| *count += 1)
            .or_insert((1, idx));
    }
    for (gene_idx, fixup) in all_gene_ref_fixups {
        let (count, target_idx) =
            name_counts
                .get(&fixup.name)
                .copied()
                .ok_or_else(|| AsmError::UnknownGene {
                    line: fixup.line,
                    name: fixup.name.clone(),
                })?;
        if count > 1 {
            return Err(AsmError::syntax(
                fixup.line,
                format!("gene name `{}` is ambiguous", fixup.name),
            ));
        }
        genes[gene_idx].instructions[fixup.local_insn_index] =
            Instruction::encode_unsigned(fixup.opcode, 0, 0, 0, target_idx as u16);
    }

    let genome = Genome {
        genes,
        constants,
        noncoding: parsed.noncoding,
        mutator: parsed.mutator,
    };
    genome.validate()?;
    Ok(genome)
}

fn expect_count(
    mnemonic: &str,
    args: &[String],
    expected: usize,
    line: usize,
) -> Result<(), AsmError> {
    if args.len() != expected {
        return Err(AsmError::syntax(
            line,
            format!(
                "{mnemonic} expects {expected} operand(s), found {}",
                args.len()
            ),
        ));
    }
    Ok(())
}

fn assemble_instruction(
    asm: &mut GeneAsm<'_>,
    tokens: &[String],
    line: usize,
) -> Result<(), AsmError> {
    let mnemonic_tok = &tokens[0];
    let opcode = Opcode::from_mnemonic(mnemonic_tok).ok_or_else(|| AsmError::UnknownMnemonic {
        line,
        mnemonic: mnemonic_tok.clone(),
    })?;
    let args = &tokens[1..];
    let mnemonic = opcode.mnemonic();
    match opcode {
        Opcode::Add
        | Opcode::Sub
        | Opcode::Mul
        | Opcode::Div
        | Opcode::Min
        | Opcode::Max
        | Opcode::And
        | Opcode::Or => {
            expect_count(mnemonic, args, 3, line)?;
            let rd = parse_reg_required(&args[0], line)?;
            let a = parse_value(&args[1], line)?;
            let b = parse_value(&args[2], line)?;
            let regs = asm.resolve_values(&[a, b], line)?;
            asm.emit(Instruction::encode(opcode, rd, regs[0], regs[1], 0));
        }
        Opcode::Cmp => {
            expect_count(mnemonic, args, 2, line)?;
            let a = parse_value(&args[0], line)?;
            let b = parse_value(&args[1], line)?;
            let regs = asm.resolve_values(&[a, b], line)?;
            asm.emit(Instruction::encode(Opcode::Cmp, 0, regs[0], regs[1], 0));
        }
        Opcode::Not => {
            expect_count(mnemonic, args, 2, line)?;
            let rd = parse_reg_required(&args[0], line)?;
            let a = parse_value(&args[1], line)?;
            let regs = asm.resolve_values(&[a], line)?;
            asm.emit(Instruction::encode(Opcode::Not, rd, regs[0], 0, 0));
        }
        Opcode::Jmp | Opcode::Jeq | Opcode::Jne | Opcode::Jlt | Opcode::Jge => {
            expect_count(mnemonic, args, 1, line)?;
            let tok = &args[0];
            let target = if let Ok(pos) = tok.parse::<usize>() {
                JumpTarget::Absolute(pos)
            } else {
                validate_label(tok, line)?;
                JumpTarget::Label(tok.clone())
            };
            let word_index = asm.out.len();
            let pc = word_index;
            asm.emit(Instruction::encode(opcode, 0, 0, 0, 0));
            asm.jump_fixups.push(JumpFixup {
                word_index,
                pc,
                target,
                line,
            });
        }
        Opcode::Skip | Opcode::Halt | Opcode::Replicate | Opcode::Divide => {
            expect_count(mnemonic, args, 0, line)?;
            asm.emit(Instruction::encode(opcode, 0, 0, 0, 0));
        }
        Opcode::Load => {
            if args.len() < 2 {
                return Err(AsmError::syntax(
                    line,
                    "LOAD expects a destination register and an operand",
                ));
            }
            let rd = parse_reg_required(&args[0], line)?;
            let rest = &args[1..];
            if rest[0].eq_ignore_ascii_case("POOL") {
                if rest.len() != 4 || rest[1] != "[" || rest[3] != "]" {
                    return Err(AsmError::syntax(line, "expected POOL[index]"));
                }
                let idx = parse_unsigned_imm(&rest[2], line)?;
                if idx as usize >= asm.constants.len() {
                    return Err(AsmError::syntax(
                        line,
                        format!("constant pool index {idx} is out of range"),
                    ));
                }
                asm.emit(Instruction::encode_unsigned(Opcode::Load, rd, 0, 1, idx));
            } else if let Some(imm_tok) = rest[0].strip_prefix('#') {
                if rest.len() != 1 {
                    return Err(AsmError::syntax(
                        line,
                        "unexpected tokens after LOAD immediate",
                    ));
                }
                let imm = parse_signed_imm(imm_tok, line)?;
                asm.emit(Instruction::encode(Opcode::Load, rd, 0, 2, imm));
            } else if rest[0] == "[" {
                let (base, offset) = parse_mem_operand(rest, line)?;
                asm.emit(Instruction::encode(Opcode::Load, rd, base, 0, offset));
            } else if rest.len() == 1 {
                let value = parse_q16_literal(&rest[0], line)?;
                let insn = asm.load_constant(rd, value, line)?;
                asm.emit(insn);
            } else {
                return Err(AsmError::syntax(line, "malformed LOAD operand"));
            }
        }
        Opcode::Store => {
            if args.len() < 3 {
                return Err(AsmError::syntax(
                    line,
                    "STORE expects a source register and [base + offset]",
                ));
            }
            let src = parse_reg_required(&args[0], line)?;
            let rest = &args[1..];
            if rest[0] != "[" {
                return Err(AsmError::syntax(line, "STORE expects [base + offset]"));
            }
            let (base, offset) = parse_mem_operand(rest, line)?;
            asm.emit(Instruction::encode(Opcode::Store, src, base, 0, offset));
        }
        Opcode::Inc | Opcode::Dec => {
            let (rd, ra) = match args.len() {
                1 => {
                    let r = parse_reg_required(&args[0], line)?;
                    (r, r)
                }
                2 => (
                    parse_reg_required(&args[0], line)?,
                    parse_reg_required(&args[1], line)?,
                ),
                _ => {
                    return Err(AsmError::syntax(
                        line,
                        format!("{mnemonic} expects 1 or 2 register operands"),
                    ));
                }
            };
            asm.emit(Instruction::encode(opcode, rd, ra, 0, 0));
        }
        Opcode::Sense | Opcode::Gradient => {
            expect_count(mnemonic, args, 3, line)?;
            if args[1] != "->" {
                return Err(AsmError::syntax(
                    line,
                    format!("{mnemonic} syntax is `{mnemonic} CHANNEL -> Rd`"),
                ));
            }
            let channel = parse_channel(&args[0], line)?;
            let rd = parse_reg_required(&args[2], line)?;
            asm.emit(Instruction::encode(opcode, rd, channel, 0, 0));
        }
        Opcode::Scan => {
            expect_count(mnemonic, args, 3, line)?;
            if args[1] != "->" {
                return Err(AsmError::syntax(line, "SCAN syntax is `SCAN KIND -> Rd`"));
            }
            let kind = parse_scan_kind(&args[0], line)?;
            let rd = parse_reg_required(&args[2], line)?;
            asm.emit(Instruction::encode(Opcode::Scan, rd, kind, 0, 0));
        }
        Opcode::Move => {
            expect_count(mnemonic, args, 2, line)?;
            let a = parse_value(&args[0], line)?;
            let b = parse_value(&args[1], line)?;
            let regs = asm.resolve_values(&[a, b], line)?;
            asm.emit(Instruction::encode(Opcode::Move, 0, regs[0], regs[1], 0));
        }
        Opcode::Rotate
        | Opcode::Thrust
        | Opcode::Attach
        | Opcode::Detach
        | Opcode::Repair
        | Opcode::Reinforce
        | Opcode::Puncture
        | Opcode::Exchange => {
            expect_count(mnemonic, args, 1, line)?;
            let value = parse_value(&args[0], line)?;
            let regs = asm.resolve_values(&[value], line)?;
            asm.emit(Instruction::encode(opcode, 0, regs[0], 0, 0));
        }
        Opcode::Absorb | Opcode::Synthesize | Opcode::Emit => {
            expect_count(mnemonic, args, 2, line)?;
            let channel = parse_channel(&args[0], line)?;
            let value = parse_value(&args[1], line)?;
            let regs = asm.resolve_values(&[value], line)?;
            asm.emit(Instruction::encode(opcode, 0, channel, regs[0], 0));
        }
        Opcode::Convert => {
            expect_count(mnemonic, args, 3, line)?;
            let amount = parse_value(&args[0], line)?;
            let from = parse_channel(&args[1], line)?;
            let to = parse_channel(&args[2], line)?;
            let regs = asm.resolve_values(&[amount], line)?;
            asm.emit(Instruction::encode(Opcode::Convert, regs[0], from, to, 0));
        }
        Opcode::Receive => {
            expect_count(mnemonic, args, 3, line)?;
            if args[1] != "->" {
                return Err(AsmError::syntax(
                    line,
                    "RECEIVE syntax is `RECEIVE SLOT -> Rd`",
                ));
            }
            let slot = parse_u4(&args[0], line)?;
            let rd = parse_reg_required(&args[2], line)?;
            asm.emit(Instruction::encode(Opcode::Receive, rd, slot, 0, 0));
        }
        Opcode::Transfer => {
            expect_count(mnemonic, args, 3, line)?;
            let amount = parse_value(&args[0], line)?;
            let target = parse_value(&args[1], line)?;
            let substance = parse_channel(&args[2], line)?;
            let regs = asm.resolve_values(&[amount, target], line)?;
            asm.emit(Instruction::encode(
                Opcode::Transfer,
                regs[0],
                regs[1],
                substance,
                0,
            ));
        }
        Opcode::Digest => {
            expect_count(mnemonic, args, 2, line)?;
            let a = parse_value(&args[0], line)?;
            let b = parse_value(&args[1], line)?;
            let regs = asm.resolve_values(&[a, b], line)?;
            asm.emit(Instruction::encode(Opcode::Digest, 0, regs[0], regs[1], 0));
        }
        Opcode::Express | Opcode::Silence => {
            expect_count(mnemonic, args, 1, line)?;
            let tok = &args[0];
            if let Ok(idx) = tok.parse::<u16>() {
                if idx > 0x3FFF {
                    return Err(AsmError::syntax(
                        line,
                        format!("gene index {idx} does not fit in 14 bits"),
                    ));
                }
                asm.emit(Instruction::encode_unsigned(opcode, 0, 0, 0, idx));
            } else {
                validate_gene_name(tok).map_err(|reason| {
                    AsmError::syntax(line, format!("invalid gene name `{tok}`: {reason}"))
                })?;
                let local_insn_index = asm.out.len();
                asm.emit(Instruction::encode_unsigned(opcode, 0, 0, 0, 0));
                asm.gene_ref_fixups.push(GeneRefFixup {
                    local_insn_index,
                    opcode,
                    name: tok.clone(),
                    line,
                });
            }
        }
        Opcode::Integrate => {
            expect_count(mnemonic, args, 1, line)?;
            let locus = parse_unsigned_imm(&args[0], line)?;
            asm.emit(Instruction::encode_unsigned(
                Opcode::Integrate,
                0,
                0,
                0,
                locus,
            ));
        }
    }
    Ok(())
}

/// Parse `[ Rbase (+|-)? offset ]` tokens starting with `[`.
fn parse_mem_operand(tokens: &[String], line: usize) -> Result<(u8, i16), AsmError> {
    if tokens.first().map(String::as_str) != Some("[") {
        return Err(AsmError::syntax(line, "expected `[`"));
    }
    if tokens.last().map(String::as_str) != Some("]") {
        return Err(AsmError::syntax(line, "expected `]`"));
    }
    let inner = &tokens[1..tokens.len() - 1];
    if inner.is_empty() {
        return Err(AsmError::syntax(line, "empty memory operand"));
    }
    let base = parse_reg_required(&inner[0], line)?;
    let offset = if inner.len() == 1 {
        0
    } else if inner.len() == 3 {
        let sign = match inner[1].as_str() {
            "+" => 1i32,
            "-" => -1i32,
            other => {
                return Err(AsmError::syntax(
                    line,
                    format!("expected + or - in memory operand, found `{other}`"),
                ));
            }
        };
        let value = inner[2]
            .parse::<i32>()
            .map_err(|_| AsmError::syntax(line, format!("invalid memory offset `{}`", inner[2])))?;
        value
            .checked_mul(sign)
            .ok_or_else(|| AsmError::syntax(line, "memory offset overflow"))?
    } else {
        return Err(AsmError::syntax(
            line,
            "memory operand must be [Rbase] or [Rbase + offset]",
        ));
    };
    if !(IMM14_MIN..=IMM14_MAX).contains(&offset) {
        return Err(AsmError::syntax(
            line,
            format!("memory offset {offset} does not fit in 14 bits"),
        ));
    }
    Ok((base, offset as i16))
}

fn parse_signed_imm(tok: &str, line: usize) -> Result<i16, AsmError> {
    let value = tok
        .parse::<i32>()
        .map_err(|_| AsmError::syntax(line, format!("invalid immediate `{tok}`")))?;
    if !(IMM14_MIN..=IMM14_MAX).contains(&value) {
        return Err(AsmError::syntax(
            line,
            format!("immediate {value} does not fit in signed 14 bits"),
        ));
    }
    Ok(value as i16)
}

fn parse_unsigned_imm(tok: &str, line: usize) -> Result<u16, AsmError> {
    let value = tok
        .parse::<u16>()
        .map_err(|_| AsmError::syntax(line, format!("invalid unsigned immediate `{tok}`")))?;
    if value > 0x3FFF {
        return Err(AsmError::syntax(
            line,
            format!("immediate {value} does not fit in 14 bits"),
        ));
    }
    Ok(value)
}

fn parse_u4(tok: &str, line: usize) -> Result<u8, AsmError> {
    let value = tok
        .parse::<u8>()
        .map_err(|_| AsmError::syntax(line, format!("invalid 4-bit index `{tok}`")))?;
    if value > 15 {
        return Err(AsmError::syntax(
            line,
            format!("index {value} is out of range 0..15"),
        ));
    }
    Ok(value)
}

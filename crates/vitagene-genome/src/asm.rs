//! Text assembler and disassembler for ISA v1 genomes.
//!
//! # Assembly syntax
//!
//! ```text
//! ; comments start with ';' or '//'
//! CONST <q16.16 literal>          ; optional, appends to genome constant pool
//! NONCODING <hex bytes>           ; optional, appends non-coding bytes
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

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::fixed::{format_q16, parse_q16};
use crate::genome::{
    CompareOp, Condition, ConditionSource, Gene, Genome, GenomeError, Promoter, PromoterLogic,
    validate_gene_name,
};
use crate::isa::{
    Channel, IMM14_MAX, IMM14_MIN, Instruction, MAX_CONSTANTS, MAX_GENES, MAX_INSTRUCTIONS,
    MAX_NONCODING_BYTES, MAX_PROMOTER_CONDITIONS, Opcode, Q16_ONE, ScanChannel,
};

/// Diagnostic error returned by the assembler.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AsmError {
    /// General syntax error with source line number.
    #[error("line {line}: {message}")]
    Syntax {
        /// 1-based source line.
        line: usize,
        /// Human-readable message.
        message: String,
    },
    /// Mnemonic is not an ISA v1 opcode.
    #[error("line {line}: unknown mnemonic `{mnemonic}`")]
    UnknownMnemonic {
        /// 1-based source line.
        line: usize,
        /// Offending mnemonic.
        mnemonic: String,
    },
    /// Register token is not `R0..R15`.
    #[error("line {line}: invalid register `{text}`")]
    InvalidRegister {
        /// 1-based source line.
        line: usize,
        /// Offending token.
        text: String,
    },
    /// Numeric literal could not be parsed as Q16.16.
    #[error("line {line}: invalid literal `{text}`: {reason}")]
    InvalidLiteral {
        /// 1-based source line.
        line: usize,
        /// Offending token.
        text: String,
        /// Parse failure reason.
        reason: String,
    },
    /// Channel name or id was not recognized.
    #[error("line {line}: unknown channel `{text}`")]
    UnknownChannel {
        /// 1-based source line.
        line: usize,
        /// Offending token.
        text: String,
    },
    /// Jump target label was never defined in the gene.
    #[error("line {line}: undefined label `{label}`")]
    UndefinedLabel {
        /// 1-based source line.
        line: usize,
        /// Label name.
        label: String,
    },
    /// Label was defined more than once in the same gene.
    #[error("line {line}: duplicate label `{label}`")]
    DuplicateLabel {
        /// 1-based source line.
        line: usize,
        /// Label name.
        label: String,
    },
    /// `EXPRESS`/`SILENCE` referenced an unknown gene name.
    #[error("line {line}: unknown gene `{name}`")]
    UnknownGene {
        /// 1-based source line.
        line: usize,
        /// Gene name.
        name: String,
    },
    /// Assemble-time limit was exceeded.
    #[error("line {line}: {message}")]
    Limit {
        /// 1-based source line.
        line: usize,
        /// Limit description.
        message: String,
    },
    /// Final genome validation failed.
    #[error("genome validation failed: {0}")]
    Genome(#[from] GenomeError),
}

impl AsmError {
    fn syntax(line: usize, message: impl Into<String>) -> Self {
        AsmError::Syntax {
            line,
            message: message.into(),
        }
    }

    fn limit(line: usize, message: impl Into<String>) -> Self {
        AsmError::Limit {
            line,
            message: message.into(),
        }
    }
}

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
    for constant in &genome.constants {
        let _ = writeln!(out, "CONST {}", format_q16(*constant));
    }
    if !genome.constants.is_empty() {
        out.push('\n');
    }
    if !genome.noncoding.is_empty() {
        out.push_str("NONCODING ");
        for byte in &genome.noncoding {
            let _ = write!(out, "{byte:02X}");
        }
        out.push_str("\n\n");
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

// ---------------------------------------------------------------------------
// Parsing / tokenization
// ---------------------------------------------------------------------------

fn strip_comment(line: &str) -> &str {
    let semi = line.find(';');
    let slash = line.find("//");
    let end = match (semi, slash) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    match end {
        Some(pos) => &line[..pos],
        None => line,
    }
}

fn tokenize(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            i += 1;
            continue;
        }
        if c == ',' {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            i += 1;
            continue;
        }
        if c == '[' || c == ']' {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            tokens.push(c.to_string());
            i += 1;
            continue;
        }
        if c == '-' && i + 1 < chars.len() && chars[i + 1] == '>' {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            tokens.push("->".to_string());
            i += 2;
            continue;
        }
        current.push(c);
        i += 1;
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

#[derive(Debug, Clone)]
enum BodyItem {
    Label { name: String, line: usize },
    Insn { tokens: Vec<String>, line: usize },
    Word { word: u32 },
}

#[derive(Debug, Clone)]
struct GeneSource {
    line: usize,
    name: String,
    promoter: Promoter,
    priority: i16,
    expression_cost: i32,
    items: Vec<BodyItem>,
}

#[derive(Debug, Default)]
struct ParsedSource {
    constants: Vec<i32>,
    noncoding: Vec<u8>,
    genes: Vec<GeneSource>,
}

fn parse_top_level(source: &str) -> Result<ParsedSource, AsmError> {
    let mut parsed = ParsedSource::default();
    let mut current_gene: Option<GeneSource> = None;
    let mut current_line = 0usize;

    for (idx, raw_line) in source.lines().enumerate() {
        let line_no = idx + 1;
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        let tokens = tokenize(line);
        if tokens.is_empty() {
            continue;
        }
        let head = tokens[0].to_ascii_uppercase();
        if let Some(gene) = current_gene.as_mut() {
            match head.as_str() {
                "END" => {
                    if tokens.len() != 1 {
                        return Err(AsmError::syntax(line_no, "unexpected tokens after END"));
                    }
                    let finished = current_gene.take().expect("current gene exists");
                    parsed.genes.push(finished);
                    continue;
                }
                "GENE" => {
                    return Err(AsmError::syntax(
                        line_no,
                        "nested GENE block: missing END for previous gene",
                    ));
                }
                "CONST" | "NONCODING" => {
                    return Err(AsmError::syntax(
                        line_no,
                        format!("{head} directive is only allowed outside GENE blocks"),
                    ));
                }
                _ => {
                    parse_body_line(gene, &tokens, line_no)?;
                    continue;
                }
            }
        }
        match head.as_str() {
            "GENE" => {
                if parsed.genes.len() >= MAX_GENES {
                    return Err(AsmError::limit(
                        line_no,
                        format!("too many genes (max {MAX_GENES})"),
                    ));
                }
                let gene = parse_gene_header(&tokens, line_no)?;
                current_line = line_no;
                current_gene = Some(gene);
            }
            "END" => {
                return Err(AsmError::syntax(line_no, "END without matching GENE block"));
            }
            "CONST" => {
                if tokens.len() != 2 {
                    return Err(AsmError::syntax(line_no, "CONST expects one literal"));
                }
                if parsed.constants.len() >= MAX_CONSTANTS {
                    return Err(AsmError::limit(
                        line_no,
                        format!("too many constants (max {MAX_CONSTANTS})"),
                    ));
                }
                let value = parse_q16_literal(&tokens[1], line_no)?;
                parsed.constants.push(value);
            }
            "NONCODING" => {
                if tokens.len() > 2 {
                    return Err(AsmError::syntax(
                        line_no,
                        "NONCODING expects one hex string",
                    ));
                }
                let hex = if tokens.len() == 2 { &tokens[1] } else { "" };
                let bytes = decode_hex(hex, line_no)?;
                if parsed.noncoding.len() + bytes.len() > MAX_NONCODING_BYTES {
                    return Err(AsmError::limit(
                        line_no,
                        format!("non-coding region exceeds {MAX_NONCODING_BYTES} bytes"),
                    ));
                }
                parsed.noncoding.extend_from_slice(&bytes);
            }
            _ => {
                return Err(AsmError::syntax(
                    line_no,
                    format!("unexpected token `{}` outside GENE block", tokens[0]),
                ));
            }
        }
    }
    if current_gene.is_some() {
        return Err(AsmError::syntax(
            current_line,
            "unterminated GENE block (missing END)",
        ));
    }
    if parsed.genes.is_empty() {
        return Err(AsmError::syntax(
            1,
            "assembly input contains no GENE blocks",
        ));
    }
    Ok(parsed)
}

fn parse_body_line(
    gene: &mut GeneSource,
    tokens: &[String],
    line_no: usize,
) -> Result<(), AsmError> {
    let mut start = 0usize;
    if tokens[0].ends_with(':') {
        let name = &tokens[0][..tokens[0].len() - 1];
        validate_label(name, line_no)?;
        gene.items.push(BodyItem::Label {
            name: name.to_string(),
            line: line_no,
        });
        start = 1;
        if start >= tokens.len() {
            return Ok(());
        }
    }
    let rest = &tokens[start..];
    if rest[0].eq_ignore_ascii_case(".word") || rest[0].eq_ignore_ascii_case("WORD") {
        if rest.len() != 2 {
            return Err(AsmError::syntax(line_no, ".word expects one u32 value"));
        }
        let word = parse_u32_word(&rest[1], line_no)?;
        gene.items.push(BodyItem::Word { word });
        return Ok(());
    }
    gene.items.push(BodyItem::Insn {
        tokens: rest.to_vec(),
        line: line_no,
    });
    Ok(())
}

fn validate_label(name: &str, line: usize) -> Result<(), AsmError> {
    if name.is_empty() || name.len() > 64 {
        return Err(AsmError::syntax(line, "label must be 1..=64 characters"));
    }
    let mut chars = name.chars();
    let first = chars.next().unwrap_or('_');
    if !(first.is_ascii_alphabetic() || first == '_') {
        return Err(AsmError::syntax(line, format!("invalid label `{name}`")));
    }
    if chars.any(|c| !(c.is_ascii_alphanumeric() || c == '_')) {
        return Err(AsmError::syntax(line, format!("invalid label `{name}`")));
    }
    Ok(())
}

fn parse_gene_header(tokens: &[String], line: usize) -> Result<GeneSource, AsmError> {
    if tokens.len() < 2 {
        return Err(AsmError::syntax(line, "GENE expects a name"));
    }
    let name = tokens[1].clone();
    validate_gene_name(&name).map_err(|reason| {
        AsmError::syntax(line, format!("invalid gene name `{name}`: {reason}"))
    })?;
    let mut priority: i16 = 0;
    let mut expression_cost: i32 = 0;
    let mut promoter = Promoter::always();
    let mut i = 2;
    while i < tokens.len() {
        let attr = tokens[i].to_ascii_uppercase();
        match attr.as_str() {
            "PRIORITY" => {
                i += 1;
                let tok = tokens
                    .get(i)
                    .ok_or_else(|| AsmError::syntax(line, "PRIORITY expects an integer"))?;
                priority = tok.parse::<i16>().map_err(|_| {
                    AsmError::syntax(line, format!("invalid priority `{tok}` (expected i16)"))
                })?;
                i += 1;
            }
            "COST" => {
                i += 1;
                let tok = tokens
                    .get(i)
                    .ok_or_else(|| AsmError::syntax(line, "COST expects a Q16.16 literal"))?;
                expression_cost = parse_q16_literal(tok, line)?;
                if expression_cost < 0 {
                    return Err(AsmError::syntax(line, "COST must be non-negative"));
                }
                i += 1;
            }
            "WHEN" => {
                i += 1;
                let (new_promoter, next) = parse_when_clause(tokens, i, line)?;
                promoter = new_promoter;
                i = next;
            }
            other => {
                return Err(AsmError::syntax(
                    line,
                    format!("unknown GENE attribute `{other}`"),
                ));
            }
        }
    }
    Ok(GeneSource {
        line,
        name,
        promoter,
        priority,
        expression_cost,
        items: Vec::new(),
    })
}

fn parse_when_clause(
    tokens: &[String],
    mut i: usize,
    line: usize,
) -> Result<(Promoter, usize), AsmError> {
    let mut explicit_logic: Option<PromoterLogic> = None;
    if let Some(tok) = tokens.get(i) {
        match tok.to_ascii_uppercase().as_str() {
            "ALL" => {
                explicit_logic = Some(PromoterLogic::All);
                i += 1;
            }
            "ANY" => {
                explicit_logic = Some(PromoterLogic::Any);
                i += 1;
            }
            _ => {}
        }
    }
    let mut conditions = Vec::new();
    let mut join_logic: Option<PromoterLogic> = None;
    if i >= tokens.len() {
        if let Some(logic) = explicit_logic {
            return Ok((Promoter { logic, conditions }, i));
        }
        return Err(AsmError::syntax(line, "WHEN requires a condition"));
    }
    loop {
        if i + 2 >= tokens.len() {
            return Err(AsmError::syntax(
                line,
                "condition must be `<source> <op> <threshold>`",
            ));
        }
        let source_tok = &tokens[i];
        let op_tok = &tokens[i + 1];
        let threshold_tok = &tokens[i + 2];
        let source = parse_condition_source(source_tok, line)?;
        let op = CompareOp::from_symbol(op_tok)
            .ok_or_else(|| AsmError::syntax(line, format!("unknown comparator `{op_tok}`")))?;
        let threshold = parse_q16_literal(threshold_tok, line)?;
        conditions.push(Condition {
            source,
            op,
            threshold,
        });
        if conditions.len() > MAX_PROMOTER_CONDITIONS {
            return Err(AsmError::limit(
                line,
                format!("too many promoter conditions (max {MAX_PROMOTER_CONDITIONS})"),
            ));
        }
        i += 3;
        if i >= tokens.len() {
            break;
        }
        let join_tok = tokens[i].to_ascii_uppercase();
        let join = match join_tok.as_str() {
            "AND" => PromoterLogic::All,
            "OR" => PromoterLogic::Any,
            other => {
                return Err(AsmError::syntax(
                    line,
                    format!("expected AND or OR between conditions, found `{other}`"),
                ));
            }
        };
        if let Some(prev) = join_logic
            && prev != join
        {
            return Err(AsmError::syntax(
                line,
                "mixed AND/OR in one promoter is not supported; use ALL or ANY",
            ));
        }
        if let Some(explicit) = explicit_logic
            && explicit != join
        {
            return Err(AsmError::syntax(
                line,
                format!(
                    "promoter logic {} conflicts with {} joiner",
                    explicit.keyword(),
                    join.keyword()
                ),
            ));
        }
        join_logic = Some(join);
        i += 1;
        if i >= tokens.len() {
            return Err(AsmError::syntax(
                line,
                "trailing AND/OR without a condition",
            ));
        }
    }
    let logic = explicit_logic.or(join_logic).unwrap_or(PromoterLogic::All);
    Ok((Promoter { logic, conditions }, i))
}

fn parse_condition_source(tok: &str, line: usize) -> Result<ConditionSource, AsmError> {
    if let Some(prefix) = tok.get(..7)
        && prefix.eq_ignore_ascii_case("ACTIVE:")
    {
        let rest = &tok[7..];
        let idx = rest.parse::<u16>().map_err(|_| {
            AsmError::syntax(
                line,
                format!("ACTIVE source expects gene index 0..255, found `{rest}`"),
            )
        })?;
        if idx > u8::MAX as u16 {
            return Err(AsmError::syntax(
                line,
                format!("ACTIVE gene index {idx} out of range 0..255"),
            ));
        }
        return Ok(ConditionSource::GeneActive(idx as u8));
    }
    Ok(ConditionSource::Channel(parse_channel(tok, line)?))
}

fn parse_channel(tok: &str, line: usize) -> Result<u8, AsmError> {
    if let Some(ch) = Channel::from_name(tok) {
        return Ok(ch.as_u8());
    }
    if let Ok(num) = tok.parse::<u8>()
        && num < 16
    {
        return Ok(num);
    }
    Err(AsmError::UnknownChannel {
        line,
        text: tok.to_string(),
    })
}

fn parse_scan_kind(tok: &str, line: usize) -> Result<u8, AsmError> {
    if let Some(kind) = ScanChannel::from_name(tok) {
        return Ok(kind.as_u8());
    }
    if let Ok(num) = tok.parse::<u8>()
        && num < 16
    {
        return Ok(num);
    }
    Err(AsmError::syntax(line, format!("unknown scan kind `{tok}`")))
}

fn parse_q16_literal(tok: &str, line: usize) -> Result<i32, AsmError> {
    parse_q16(tok).map_err(|err| AsmError::InvalidLiteral {
        line,
        text: tok.to_string(),
        reason: err.to_string(),
    })
}

fn decode_hex(hex: &str, line: usize) -> Result<Vec<u8>, AsmError> {
    if !hex.len().is_multiple_of(2) {
        return Err(AsmError::syntax(
            line,
            "hex string must have an even length",
        ));
    }
    let bytes = hex.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let hi = hex_digit(pair[0])
            .ok_or_else(|| AsmError::syntax(line, "invalid hex digit in NONCODING directive"))?;
        let lo = hex_digit(pair[1])
            .ok_or_else(|| AsmError::syntax(line, "invalid hex digit in NONCODING directive"))?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn parse_u32_word(tok: &str, line: usize) -> Result<u32, AsmError> {
    let parsed = if let Some(hex) = tok.strip_prefix("0x").or_else(|| tok.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16)
    } else {
        tok.parse::<u32>()
    };
    parsed.map_err(|_| AsmError::syntax(line, format!("invalid 32-bit word `{tok}`")))
}

fn parse_register(tok: &str) -> Option<u8> {
    let bytes = tok.as_bytes();
    if bytes.len() < 2 || (bytes[0] != b'R' && bytes[0] != b'r') {
        return None;
    }
    let rest = &tok[1..];
    if !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let num = rest.parse::<u8>().ok()?;
    if num < 16 { Some(num) } else { None }
}

fn parse_reg_required(tok: &str, line: usize) -> Result<u8, AsmError> {
    parse_register(tok).ok_or_else(|| AsmError::InvalidRegister {
        line,
        text: tok.to_string(),
    })
}

#[derive(Debug, Clone, Copy)]
enum Value {
    Reg(u8),
    Lit(i32),
}

fn parse_value(tok: &str, line: usize) -> Result<Value, AsmError> {
    if let Some(reg) = parse_register(tok) {
        return Ok(Value::Reg(reg));
    }
    Ok(Value::Lit(parse_q16_literal(tok, line)?))
}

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

fn assemble_parsed(parsed: ParsedSource) -> Result<Genome, AsmError> {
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

// ---------------------------------------------------------------------------
// Disassembly formatting
// ---------------------------------------------------------------------------

fn format_instruction(insn: Instruction, pc: usize, gene_len: usize) -> Option<String> {
    let op = insn.opcode()?;
    let rd = insn.rd();
    let ra = insn.ra();
    let rb = insn.rb();
    let imm = insn.imm14();
    let imm_raw = insn.imm14_raw();
    let channel_name = |idx: u8| -> String {
        Channel::from_u8(idx)
            .map(|c| c.name().to_string())
            .unwrap_or_else(|| idx.to_string())
    };
    match op {
        Opcode::Add
        | Opcode::Sub
        | Opcode::Mul
        | Opcode::Div
        | Opcode::Min
        | Opcode::Max
        | Opcode::And
        | Opcode::Or => (imm_raw == 0).then(|| format!("{} R{rd}, R{ra}, R{rb}", op.mnemonic())),
        Opcode::Cmp => (rd == 0 && imm_raw == 0).then(|| format!("CMP R{ra}, R{rb}")),
        Opcode::Not => (rb == 0 && imm_raw == 0).then(|| format!("NOT R{rd}, R{ra}")),
        Opcode::Jmp | Opcode::Jeq | Opcode::Jne | Opcode::Jlt | Opcode::Jge => {
            if rd != 0 || ra != 0 || rb != 0 {
                return None;
            }
            let target = insn.jump_target(pc, gene_len)?;
            Some(format!("{} L{target}", op.mnemonic()))
        }
        Opcode::Skip | Opcode::Halt | Opcode::Replicate | Opcode::Divide => {
            (rd == 0 && ra == 0 && rb == 0 && imm_raw == 0).then(|| op.mnemonic().to_string())
        }
        Opcode::Load => match rb {
            0 => Some(format!("LOAD R{rd}, [R{ra} + {imm}]")),
            1 if ra == 0 => Some(format!("LOAD R{rd}, POOL[{imm_raw}]")),
            2 if ra == 0 => Some(format!("LOAD R{rd}, #{imm}")),
            _ => None,
        },
        Opcode::Store => (rb == 0).then(|| format!("STORE R{rd}, [R{ra} + {imm}]")),
        Opcode::Inc | Opcode::Dec => {
            (rb == 0 && imm_raw == 0).then(|| format!("{} R{rd}, R{ra}", op.mnemonic()))
        }
        Opcode::Sense | Opcode::Gradient => (rb == 0 && imm_raw == 0)
            .then(|| format!("{} {} -> R{rd}", op.mnemonic(), channel_name(ra))),
        Opcode::Scan => {
            if rb != 0 || imm_raw != 0 {
                None
            } else {
                let kind = ScanChannel::from_u8(ra)
                    .map(|k| k.name().to_string())
                    .unwrap_or_else(|| ra.to_string());
                Some(format!("SCAN {kind} -> R{rd}"))
            }
        }
        Opcode::Move => (rd == 0 && imm_raw == 0).then(|| format!("MOVE R{ra}, R{rb}")),
        Opcode::Rotate | Opcode::Thrust => {
            (rd == 0 && rb == 0 && imm_raw == 0).then(|| format!("{} R{ra}", op.mnemonic()))
        }
        Opcode::Absorb | Opcode::Synthesize | Opcode::Emit => (rd == 0 && imm_raw == 0)
            .then(|| format!("{} {}, R{rb}", op.mnemonic(), channel_name(ra))),
        Opcode::Convert => (imm_raw == 0)
            .then(|| format!("CONVERT R{rd}, {}, {}", channel_name(ra), channel_name(rb))),
        Opcode::Receive => (rb == 0 && imm_raw == 0).then(|| format!("RECEIVE {ra} -> R{rd}")),
        Opcode::Attach
        | Opcode::Detach
        | Opcode::Repair
        | Opcode::Reinforce
        | Opcode::Puncture
        | Opcode::Exchange => {
            (rd == 0 && rb == 0 && imm_raw == 0).then(|| format!("{} R{ra}", op.mnemonic()))
        }
        Opcode::Transfer => {
            (imm_raw == 0).then(|| format!("TRANSFER R{rd}, R{ra}, {}", channel_name(rb)))
        }
        Opcode::Digest => (rd == 0 && imm_raw == 0).then(|| format!("DIGEST R{ra}, R{rb}")),
        Opcode::Express | Opcode::Silence => {
            (rd == 0 && ra == 0 && rb == 0).then(|| format!("{} {imm_raw}", op.mnemonic()))
        }
        Opcode::Integrate => {
            (rd == 0 && ra == 0 && rb == 0).then(|| format!("INTEGRATE {imm_raw}"))
        }
    }
}

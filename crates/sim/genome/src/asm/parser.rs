use crate::fixed::parse_q16;
use crate::genome::{
    CompareOp, Condition, ConditionSource, Promoter, PromoterLogic, validate_gene_name,
};
use crate::isa::{
    Channel, MAX_CONSTANTS, MAX_GENES, MAX_NONCODING_BYTES, MAX_PROMOTER_CONDITIONS, Q16_ONE,
    ScanChannel,
};
use crate::mutator::{FIDELITY_SCALE, MUTATION_KIND_COUNT, MutatorLocus};
use crate::phenotype::{PhenotypeV1, SHAPE_CLASS_MAX, SHAPE_CLASS_NAMES};

use super::error::AsmError;

// ---------------------------------------------------------------------------
// Parsing / tokenization
// ---------------------------------------------------------------------------

pub(super) fn strip_comment(line: &str) -> &str {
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

pub(super) fn tokenize(line: &str) -> Vec<String> {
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
pub(super) enum BodyItem {
    Label { name: String, line: usize },
    Insn { tokens: Vec<String>, line: usize },
    Word { word: u32 },
}

#[derive(Debug, Clone)]
pub(super) struct GeneSource {
    pub(super) line: usize,
    pub(super) name: String,
    pub(super) promoter: Promoter,
    pub(super) priority: i16,
    pub(super) expression_cost: i32,
    pub(super) items: Vec<BodyItem>,
}

#[derive(Debug, Default)]
pub(super) struct ParsedSource {
    pub(super) constants: Vec<i32>,
    pub(super) noncoding: Vec<u8>,
    pub(super) mutator: Option<MutatorLocus>,
    pub(super) genes: Vec<GeneSource>,
}

pub(super) fn parse_top_level(source: &str) -> Result<ParsedSource, AsmError> {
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
                "CONST" | "NONCODING" | "MUTATOR" => {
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
                let bytes = if tokens.len() >= 2 && tokens[1].eq_ignore_ascii_case("PHN1") {
                    parse_phn1_directive(&tokens[1..], line_no)?
                } else {
                    if tokens.len() > 2 {
                        return Err(AsmError::syntax(
                            line_no,
                            "NONCODING expects one hex string or PHN1 <field value>...",
                        ));
                    }
                    let hex = if tokens.len() == 2 { &tokens[1] } else { "" };
                    decode_hex(hex, line_no)?
                };
                if parsed.noncoding.len() + bytes.len() > MAX_NONCODING_BYTES {
                    return Err(AsmError::limit(
                        line_no,
                        format!("non-coding region exceeds {MAX_NONCODING_BYTES} bytes"),
                    ));
                }
                parsed.noncoding.extend_from_slice(&bytes);
            }
            "MUTATOR" => {
                if parsed.mutator.is_some() {
                    return Err(AsmError::syntax(line_no, "duplicate MUTATOR directive"));
                }
                parsed.mutator = Some(parse_mutator_directive(&tokens, line_no)?);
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

fn parse_mutator_directive(tokens: &[String], line: usize) -> Result<MutatorLocus, AsmError> {
    // MUTATOR FIDELITY <q16.16> CROSSOVER <u16> WEIGHTS <9 x u16>
    let expected_len = 6 + MUTATION_KIND_COUNT;
    if tokens.len() != expected_len {
        return Err(AsmError::syntax(
            line,
            format!(
                "MUTATOR expects `MUTATOR FIDELITY <q16.16> CROSSOVER <u16> WEIGHTS <9 weights>` ({expected_len} tokens)"
            ),
        ));
    }
    if !tokens[1].eq_ignore_ascii_case("FIDELITY")
        || !tokens[3].eq_ignore_ascii_case("CROSSOVER")
        || !tokens[5].eq_ignore_ascii_case("WEIGHTS")
    {
        return Err(AsmError::syntax(
            line,
            "MUTATOR clause order must be FIDELITY <q16.16> CROSSOVER <u16> WEIGHTS <9 weights>",
        ));
    }
    let fidelity_raw = parse_q16_literal(&tokens[2], line)?;
    if !(0..=Q16_ONE).contains(&fidelity_raw) {
        return Err(AsmError::syntax(
            line,
            format!("MUTATOR FIDELITY must be within Q16.16 [0, 1], got {fidelity_raw} raw"),
        ));
    }
    let fidelity_q16 = fidelity_raw as u32;
    debug_assert!(fidelity_q16 <= FIDELITY_SCALE);
    let crossover_weight = tokens[4].parse::<u16>().map_err(|_| {
        AsmError::syntax(
            line,
            format!("invalid MUTATOR CROSSOVER weight `{}`", tokens[4]),
        )
    })?;
    let mut weights = [0u16; MUTATION_KIND_COUNT];
    for (index, weight) in weights.iter_mut().enumerate() {
        let token = &tokens[6 + index];
        *weight = token.parse::<u16>().map_err(|_| {
            AsmError::syntax(
                line,
                format!("invalid MUTATOR weight `{token}` at position {index}"),
            )
        })?;
    }
    let locus = MutatorLocus {
        fidelity_q16,
        weights,
        crossover_weight,
    };
    locus
        .validate()
        .map_err(|error| AsmError::syntax(line, format!("invalid mutator locus: {error}")))?;
    Ok(locus)
}

pub(super) fn parse_body_line(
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

pub(super) fn validate_label(name: &str, line: usize) -> Result<(), AsmError> {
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

pub(super) fn parse_gene_header(tokens: &[String], line: usize) -> Result<GeneSource, AsmError> {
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

pub(super) fn parse_when_clause(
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

pub(super) fn parse_condition_source(tok: &str, line: usize) -> Result<ConditionSource, AsmError> {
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

pub(super) fn parse_channel(tok: &str, line: usize) -> Result<u8, AsmError> {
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

pub(super) fn parse_scan_kind(tok: &str, line: usize) -> Result<u8, AsmError> {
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

pub(super) fn parse_q16_literal(tok: &str, line: usize) -> Result<i32, AsmError> {
    parse_q16(tok).map_err(|err| AsmError::InvalidLiteral {
        line,
        text: tok.to_string(),
        reason: err.to_string(),
    })
}

fn parse_phn1_directive(tokens: &[String], line: usize) -> Result<Vec<u8>, AsmError> {
    let mut phenotype = PhenotypeV1::default();
    let mut seen_warm = false;
    let mut seen_cool = false;
    let mut seen_dark = false;
    let mut seen_sat = false;
    let mut seen_wall = false;
    let mut seen_waviness = false;
    let mut seen_shape = false;
    let mut seen_param = false;

    let mut index = 1usize;
    while index < tokens.len() {
        let key = tokens[index].to_ascii_uppercase();
        let Some(value) = tokens.get(index + 1) else {
            return Err(AsmError::syntax(
                line,
                format!("PHN1 field `{}` expects a value", tokens[index]),
            ));
        };
        let duplicate = match key.as_str() {
            "WARM" => std::mem::replace(&mut seen_warm, true),
            "COOL" => std::mem::replace(&mut seen_cool, true),
            "DARK" => std::mem::replace(&mut seen_dark, true),
            "SAT" => std::mem::replace(&mut seen_sat, true),
            "WALL" => std::mem::replace(&mut seen_wall, true),
            "WAVINESS" => std::mem::replace(&mut seen_waviness, true),
            "SHAPE" => std::mem::replace(&mut seen_shape, true),
            "PARAM" => std::mem::replace(&mut seen_param, true),
            _ => {
                return Err(AsmError::syntax(
                    line,
                    format!(
                        "unknown PHN1 field `{}` (expected WARM, COOL, DARK, SAT, WALL, WAVINESS, SHAPE, PARAM)",
                        tokens[index]
                    ),
                ));
            }
        };
        if duplicate {
            return Err(AsmError::syntax(
                line,
                format!("duplicate PHN1 field `{key}`"),
            ));
        }
        match key.as_str() {
            "WARM" => phenotype.pigment_warm = parse_phn1_q0_16(value, line, "WARM")?,
            "COOL" => phenotype.pigment_cool = parse_phn1_q0_16(value, line, "COOL")?,
            "DARK" => phenotype.pigment_dark = parse_phn1_q0_16(value, line, "DARK")?,
            "SAT" => phenotype.pigment_sat = parse_phn1_q0_16(value, line, "SAT")?,
            "WALL" => phenotype.wall_thickness = parse_phn1_q0_16(value, line, "WALL")?,
            "WAVINESS" => phenotype.wall_waviness = parse_phn1_q0_16(value, line, "WAVINESS")?,
            "SHAPE" => phenotype.shape_class = parse_phn1_shape(value, line)?,
            "PARAM" => phenotype.shape_param = parse_phn1_u16(value, line, "PARAM")?,
            _ => unreachable!("key validated above"),
        }
        index += 2;
    }

    Ok(phenotype.encode_cassette().to_vec())
}

fn parse_phn1_q0_16(text: &str, line: usize, field: &str) -> Result<u16, AsmError> {
    let raw = parse_q16_literal(text, line)?;
    if !(0..=Q16_ONE).contains(&raw) {
        return Err(AsmError::syntax(
            line,
            format!("PHN1 {field} expects a Q16.16 value in [0, 1], got `{text}`"),
        ));
    }
    let locus = ((raw as u64 * u16::MAX as u64 + u16::MAX as u64) / Q16_ONE as u64) as u16;
    Ok(locus)
}

fn parse_phn1_shape(text: &str, line: usize) -> Result<u8, AsmError> {
    for (index, name) in SHAPE_CLASS_NAMES.iter().enumerate() {
        if text.eq_ignore_ascii_case(name) {
            return Ok(index as u8);
        }
    }
    if let Ok(value) = text.parse::<u8>()
        && value <= SHAPE_CLASS_MAX
    {
        return Ok(value);
    }
    Err(AsmError::syntax(
        line,
        format!(
            "unknown PHN1 SHAPE `{text}` (expected Round, Wavy, Lobed, Rod, Polygon or 0..={SHAPE_CLASS_MAX})"
        ),
    ))
}

fn parse_phn1_u16(text: &str, line: usize, field: &str) -> Result<u16, AsmError> {
    let parsed = if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        u16::from_str_radix(hex, 16)
    } else {
        text.parse::<u16>()
    };
    parsed.map_err(|_| {
        AsmError::syntax(
            line,
            format!("PHN1 {field} expects a raw u16 value, got `{text}`"),
        )
    })
}

pub(super) fn decode_hex(hex: &str, line: usize) -> Result<Vec<u8>, AsmError> {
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

pub(super) fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(super) fn parse_u32_word(tok: &str, line: usize) -> Result<u32, AsmError> {
    let parsed = if let Some(hex) = tok.strip_prefix("0x").or_else(|| tok.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16)
    } else {
        tok.parse::<u32>()
    };
    parsed.map_err(|_| AsmError::syntax(line, format!("invalid 32-bit word `{tok}`")))
}

pub(super) fn parse_register(tok: &str) -> Option<u8> {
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

pub(super) fn parse_reg_required(tok: &str, line: usize) -> Result<u8, AsmError> {
    parse_register(tok).ok_or_else(|| AsmError::InvalidRegister {
        line,
        text: tok.to_string(),
    })
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Value {
    Reg(u8),
    Lit(i32),
}

pub(super) fn parse_value(tok: &str, line: usize) -> Result<Value, AsmError> {
    if let Some(reg) = parse_register(tok) {
        return Ok(Value::Reg(reg));
    }
    Ok(Value::Lit(parse_q16_literal(tok, line)?))
}

//! Signature help for instructions and top-level directives.
//!
//! Signature help works from the raw source line up to the cursor so it also
//! works for incomplete lines that have no complete CST node yet. Unknown
//! mnemonics return `None`.

use super::analysis::{MAX_LABEL_NAME_LEN, mutation_kind_names};
use super::{SignatureHelp, SignatureParameter};
use crate::syntax::SourceSpan;
use vitagene_genome::Opcode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineTokenKind {
    Word,
    Arrow,
    Comma,
    BracketGroup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LineToken {
    kind: LineTokenKind,
    start: usize,
    end: usize,
}

pub(super) fn signature_help(source: &str, offset: usize) -> Option<SignatureHelp> {
    if offset > source.len() || !source.is_char_boundary(offset) {
        return None;
    }
    let (line_start, line_end) = line_bounds(source, offset);
    let line = source.get(line_start..line_end)?;
    let cursor = offset - line_start;
    if !line.is_char_boundary(cursor) {
        return None;
    }
    let comment = comment_start(line);
    if let Some(comment_start) = comment
        && cursor >= comment_start
    {
        return None;
    }
    let tokens = tokenize_line_prefix(line, cursor);

    let mut mnemonic_index = 0usize;
    if let Some(first) = tokens.first()
        && first.kind == LineTokenKind::Word
    {
        let text = line.get(first.start..first.end)?;
        if let Some(label) = text.strip_suffix(':')
            && is_valid_label(label)
        {
            mnemonic_index = 1;
        }
    }
    let mnemonic_token = *tokens.get(mnemonic_index)?;
    if mnemonic_token.kind != LineTokenKind::Word {
        return None;
    }
    let raw_mnemonic = line.get(mnemonic_token.start..mnemonic_token.end)?;

    let (mnemonic, label, description, parameters) = if is_directive_word(raw_mnemonic) {
        directive_spec(raw_mnemonic)?
    } else {
        let opcode = Opcode::from_mnemonic(raw_mnemonic)?;
        opcode_spec(opcode)?
    };

    let operand_tokens: Vec<LineToken> = tokens
        .iter()
        .skip(mnemonic_index + 1)
        .copied()
        .filter(|token| {
            matches!(
                token.kind,
                LineTokenKind::Word | LineTokenKind::BracketGroup
            )
        })
        .collect();

    let mut active_index: Option<usize> = None;
    let mut active_span: Option<SourceSpan> = None;
    if cursor > mnemonic_token.end {
        match tokens.last() {
            Some(last)
                if matches!(last.kind, LineTokenKind::Word | LineTokenKind::BracketGroup)
                    && last.end == cursor =>
            {
                let index = operand_tokens
                    .iter()
                    .position(|token| token.start == last.start && token.end == last.end)
                    .unwrap_or_else(|| operand_tokens.len().saturating_sub(1));
                active_index = Some(index);
                active_span = Some(SourceSpan::new(
                    line_start + last.start,
                    line_start + last.end,
                ));
            }
            Some(last) if last.kind == LineTokenKind::Arrow && last.end == cursor => {
                active_index = Some(operand_tokens.len());
            }
            Some(last) if last.kind == LineTokenKind::Comma && last.end == cursor => {
                let commas = tokens
                    .iter()
                    .rev()
                    .take_while(|token| token.kind == LineTokenKind::Comma)
                    .count();
                active_index = Some(if operand_tokens.is_empty() {
                    0
                } else {
                    operand_tokens.len() - 1 + commas.max(1)
                });
            }
            Some(last) if last.end < cursor => {
                if last.kind == LineTokenKind::Comma {
                    let commas = tokens
                        .iter()
                        .rev()
                        .take_while(|token| token.kind == LineTokenKind::Comma)
                        .count();
                    active_index = Some(if operand_tokens.is_empty() {
                        0
                    } else {
                        operand_tokens.len() - 1 + commas.max(1)
                    });
                } else {
                    active_index = Some(operand_tokens.len());
                }
            }
            Some(_) | None => {
                active_index = Some(operand_tokens.len());
            }
        }
    }
    let active_parameter = active_index.filter(|index| *index < parameters.len());
    let active_hint = active_parameter
        .and_then(|index| parameters.get(index))
        .map(|parameter| {
            format!(
                "{} ({}): {} [{}]",
                parameter.name,
                parameter.ty,
                parameter.description,
                if parameter.required {
                    "required"
                } else {
                    "optional"
                }
            )
        });
    let mnemonic_span = SourceSpan::new(
        line_start + mnemonic_token.start,
        line_start + mnemonic_token.end,
    );
    let signature_end = line_start + cursor.max(mnemonic_token.end);
    Some(SignatureHelp {
        mnemonic,
        label,
        description,
        parameters,
        active_parameter,
        active_hint,
        active_span,
        mnemonic_span,
        signature_span: SourceSpan::new(mnemonic_span.start, signature_end),
    })
}

fn line_bounds(source: &str, offset: usize) -> (usize, usize) {
    let bytes = source.as_bytes();
    let mut start = offset;
    while start > 0 && bytes[start - 1] != b'\n' && bytes[start - 1] != b'\r' {
        start -= 1;
    }
    let mut end = offset;
    while end < bytes.len() && bytes[end] != b'\n' && bytes[end] != b'\r' {
        end += 1;
    }
    (start, end)
}

fn comment_start(line: &str) -> Option<usize> {
    let semi = line.find(';');
    let slash = line.find("//");
    match (semi, slash) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn tokenize_line_prefix(line: &str, end: usize) -> Vec<LineToken> {
    let mut tokens = Vec::new();
    let mut i = 0usize;
    while i < end {
        let Some(ch) = line[i..].chars().next() else {
            break;
        };
        if ch.is_whitespace() {
            i += ch.len_utf8();
            continue;
        }
        if ch == ',' {
            tokens.push(LineToken {
                kind: LineTokenKind::Comma,
                start: i,
                end: i + 1,
            });
            i += 1;
            continue;
        }
        if ch == '-' && i + 1 < end && line.as_bytes()[i + 1] == b'>' {
            tokens.push(LineToken {
                kind: LineTokenKind::Arrow,
                start: i,
                end: i + 2,
            });
            i += 2;
            continue;
        }
        if ch == '[' {
            let start = i;
            let mut depth = 1usize;
            i += 1;
            while i < end {
                let Some(next) = line[i..].chars().next() else {
                    break;
                };
                if next == '[' {
                    depth += 1;
                } else if next == ']' {
                    depth = depth.saturating_sub(1);
                }
                i += next.len_utf8();
                if depth == 0 {
                    break;
                }
            }
            let merge_previous = tokens.last().is_some_and(|previous| {
                previous.kind == LineTokenKind::Word
                    && (previous.end == start
                        || line
                            .get(previous.start..previous.end)
                            .is_some_and(|word| word.eq_ignore_ascii_case("POOL")))
            });
            if merge_previous {
                if let Some(previous) = tokens.last_mut() {
                    previous.end = i;
                }
            } else {
                tokens.push(LineToken {
                    kind: LineTokenKind::BracketGroup,
                    start,
                    end: i,
                });
            }
            continue;
        }
        let start = i;
        while i < end {
            let Some(next) = line[i..].chars().next() else {
                break;
            };
            if next.is_whitespace() || next == ',' || next == '[' {
                break;
            }
            if next == '-' && i + 1 < end && line.as_bytes()[i + 1] == b'>' {
                break;
            }
            i += next.len_utf8();
        }
        if i == start {
            i += ch.len_utf8();
            continue;
        }
        tokens.push(LineToken {
            kind: LineTokenKind::Word,
            start,
            end: i,
        });
    }
    tokens
}

fn is_valid_label(label: &str) -> bool {
    if label.is_empty() || label.len() > MAX_LABEL_NAME_LEN {
        return false;
    }
    let mut chars = label.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn is_directive_word(raw: &str) -> bool {
    raw.eq_ignore_ascii_case(".word")
        || raw.eq_ignore_ascii_case("WORD")
        || raw.eq_ignore_ascii_case("CONST")
        || raw.eq_ignore_ascii_case("NONCODING")
        || raw.eq_ignore_ascii_case("MUTATOR")
}

fn make_parameter(
    index: usize,
    name: &str,
    ty: &str,
    description: &str,
    required: bool,
) -> SignatureParameter {
    SignatureParameter {
        index,
        name: name.to_string(),
        ty: ty.to_string(),
        description: description.to_string(),
        required,
    }
}

fn opcode_spec(opcode: Opcode) -> Option<(String, String, String, Vec<SignatureParameter>)> {
    let descriptor = opcode.descriptor();
    let label = descriptor.operands.to_string();
    let operand_shapes = descriptor
        .operands
        .strip_prefix(descriptor.mnemonic)
        .unwrap_or(descriptor.operands)
        .trim();
    let mut names: Vec<(String, bool)> = Vec::new();
    if operand_shapes.is_empty() {
        // No operands (`HALT`, `SKIP`, ...).
    } else if matches!(opcode, Opcode::Inc | Opcode::Dec) {
        let cleaned = operand_shapes.replace(['[', ']'], "");
        for (index, part) in cleaned.split(',').enumerate() {
            let name = part.trim();
            if !name.is_empty() {
                names.push((name.to_string(), index == 0));
            }
        }
    } else {
        for part in operand_shapes.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            if let Some((left, right)) = part.split_once("->") {
                let left = left.trim();
                let right = right.trim();
                if !left.is_empty() {
                    names.push((left.to_string(), true));
                }
                if !right.is_empty() {
                    names.push((right.to_string(), true));
                }
            } else {
                names.push((part.to_string(), true));
            }
        }
    }
    let parameters = names
        .into_iter()
        .enumerate()
        .map(|(index, (name, required))| {
            let (ty, description) = describe_operand(&name, opcode);
            make_parameter(index, &name, &ty, &description, required)
        })
        .collect();
    Some((
        descriptor.mnemonic.to_string(),
        label,
        descriptor.description.to_string(),
        parameters,
    ))
}

fn describe_operand(name: &str, opcode: Opcode) -> (String, String) {
    if name.contains("label|target") {
        return (
            "label or target index".to_string(),
            "Jump target: a label defined in the same gene (case-sensitive), or an absolute instruction index within the gene.".to_string(),
        );
    }
    if name.contains("gene|index") {
        return (
            "gene name or gene index".to_string(),
            "Gene name (must be unique in the genome) or unsigned 14-bit gene index addressing a `GENE` block in source order.".to_string(),
        );
    }
    if matches!(name, "CHANNEL" | "PRODUCT" | "FROM" | "TO" | "SUBSTANCE") {
        return (
            "channel".to_string(),
            "Channel name (`NUTRIENTS`, `ENERGY`, ..., `KIN`; case-insensitive) or numeric channel id `0..15`.".to_string(),
        );
    }
    if name == "KIND" {
        return (
            "scan channel".to_string(),
            "Scan kind name (`NEIGHBORS`, `KIN`, `NEAREST_DIST`, `NEAREST_DIR`, `SIGNAL`, `DANGER`, `FOOD`, `EMPTY`, `KIN_MAX`, `KIN_COUNT`, `KIN_NEAREST_DIST`, `KIN_NEAREST_DIR`, `NONKIN_NEAREST_DIST`, `NONKIN_NEAREST_DIR`, `KIN_AVG`, `KIN_STRANGER_MIN`) or numeric id `0..15`.".to_string(),
        );
    }
    if name == "slot" {
        return (
            "slot".to_string(),
            "4-bit signal slot index `0..15` for `RECEIVE SLOT -> Rd`.".to_string(),
        );
    }
    if name == "locus" {
        return (
            "unsigned immediate".to_string(),
            "Unsigned 14-bit locus value `0..=16383` for the `INTEGRATE` intent.".to_string(),
        );
    }
    if name.starts_with('R')
        && name.len() >= 2
        && name[1..].chars().all(|ch| ch.is_ascii_alphabetic())
    {
        let role = match name {
            "Rd" => {
                "destination register (`rd`); Q16.16 literals are accepted in value positions and expanded through a scratch register where the grammar allows a value"
            }
            "Rsrc" => "source register (`rd`)",
            "Rbase" => {
                "base address register (`ra`); RAM index is derived from the integer part of the base register"
            }
            "Ra" => {
                "register operand (`ra`); a Q16.16 literal is accepted in value positions and expanded through a scratch register"
            }
            "Rb" => {
                "register operand (`rb`); a Q16.16 literal is accepted in value positions and expanded through a scratch register"
            }
            "Rheading" => {
                "heading register (`ra`); a Q16.16 literal is accepted and expanded through a scratch register"
            }
            "Rdistance" => {
                "distance register (`rb`); a Q16.16 literal is accepted and expanded through a scratch register"
            }
            "Rdelta" => {
                "delta register (`ra`); a Q16.16 literal is accepted and expanded through a scratch register"
            }
            "Rforce" => {
                "force register (`ra`); a Q16.16 literal is accepted and expanded through a scratch register"
            }
            "Ramount" => {
                "amount register; a Q16.16 literal is accepted and expanded through a scratch register"
            }
            "Rtarget" => {
                "target register; a Q16.16 literal is accepted and expanded through a scratch register"
            }
            "Rstrength" => {
                "strength register; a Q16.16 literal is accepted and expanded through a scratch register"
            }
            "Rpartner" => {
                "partner register; a Q16.16 literal is accepted and expanded through a scratch register"
            }
            _ => {
                "general-purpose register `R0..R15`; a Q16.16 literal is accepted in value positions and expanded through a scratch register"
            }
        };
        return ("register".to_string(), format!("{role}."));
    }
    if name.contains('[')
        || name.contains("POOL[")
        || name.contains("#imm")
        || name.contains("literal")
    {
        if opcode == Opcode::Store {
            return (
                "memory operand".to_string(),
                "RAM operand `[Rbase + imm]`: base index from `Rbase >> 16` plus signed 14-bit offset, valid RAM words `0..15`.".to_string(),
            );
        }
        return (
            "memory/pool/immediate/literal".to_string(),
            "`[Rbase + imm]` RAM access (mode 0), `POOL[idx]` constant-pool access (mode 1), `#imm` signed 14-bit immediate (mode 2), or a Q16.16 literal expanded with a scratch `LOAD`.".to_string(),
        );
    }
    (
        "operand".to_string(),
        "Instruction operand defined by the shared ISA descriptor.".to_string(),
    )
}

fn directive_spec(raw: &str) -> Option<(String, String, String, Vec<SignatureParameter>)> {
    if raw.eq_ignore_ascii_case(".word") || raw.eq_ignore_ascii_case("WORD") {
        let mnemonic = if raw.starts_with('.') {
            ".word"
        } else {
            "WORD"
        };
        let parameters = vec![make_parameter(
            0,
            "value",
            "u32 word",
            "Raw 32-bit instruction word (decimal or 0x-prefixed hex); emitted verbatim.",
            true,
        )];
        return Some((
            mnemonic.to_string(),
            format!("{mnemonic} <u32>"),
            "Emit one raw 32-bit instruction word verbatim inside a `GENE ... END` block."
                .to_string(),
            parameters,
        ));
    }
    if raw.eq_ignore_ascii_case("CONST") {
        let parameters = vec![make_parameter(
            0,
            "value",
            "Q16.16 literal",
            "Integer or decimal literal appended to the shared genome constant pool.",
            true,
        )];
        return Some((
            "CONST".to_string(),
            "CONST <q16.16 literal>".to_string(),
            "Top-level directive: append one Q16.16 literal to the shared constant pool (`LOAD Rd, POOL[idx]`).".to_string(),
            parameters,
        ));
    }
    if raw.eq_ignore_ascii_case("NONCODING") {
        let parameters = vec![make_parameter(
            0,
            "hex",
            "hex bytes",
            "Even-length hex string appended to the non-coding region; may be omitted for an empty region.",
            false,
        )];
        return Some((
            "NONCODING".to_string(),
            "NONCODING [hex]".to_string(),
            "Top-level directive: append bytes to the non-coding region (max 4096 bytes)."
                .to_string(),
            parameters,
        ));
    }
    if raw.eq_ignore_ascii_case("MUTATOR") {
        let mut parameters = vec![
            make_parameter(
                0,
                "FIDELITY",
                "keyword",
                "Clause keyword introducing the copy-fidelity Q16.16 value.",
                true,
            ),
            make_parameter(
                1,
                "fidelity",
                "Q16.16",
                "Copy fidelity in Q16.16 within `[0, 1]` (`1.0 = 65536 raw`).",
                true,
            ),
            make_parameter(
                2,
                "CROSSOVER",
                "keyword",
                "Clause keyword introducing the crossover-hook weight.",
                true,
            ),
            make_parameter(3, "crossover", "u16", "Crossover-hook weight.", true),
            make_parameter(
                4,
                "WEIGHTS",
                "keyword",
                "Clause keyword introducing the nine unary mutation weights in canonical order.",
                true,
            ),
        ];
        for (offset, name) in mutation_kind_names().iter().enumerate() {
            parameters.push(make_parameter(
                5 + offset,
                name,
                "u16",
                &format!("Unary mutation weight for `{name}`."),
                true,
            ));
        }
        return Some((
            "MUTATOR".to_string(),
            "MUTATOR FIDELITY <q16.16> CROSSOVER <u16> WEIGHTS <9 x u16>".to_string(),
            "Top-level directive configuring the VGEN v2 mutator locus (at most one per genome)."
                .to_string(),
            parameters,
        ));
    }
    None
}

//! Hover content for every supported assembly element.

use super::analysis::{
    Analysis, ConditionInfo, DirectiveInfo, DirectiveKind, GeneInfo, LabelInfo, MAX_LABEL_NAME_LEN,
    enclosing_node_of_kind, instruction_operand_tokens, is_instruction_mnemonic,
    mutation_kind_names, parse_active_index, parse_opcode, parse_register_index,
    significant_tokens_in_span,
};
use super::{Hover, HoverInfo, SymbolKind, default_opcode_cost_u};
use crate::syntax::{Cst, CstNodeKind, SourceSpan, Token, TokenKind};
use vitagene_genome::{
    Channel, Opcode, Q16_ONE, REGISTER_COUNT, ScanChannel, format_q16, parse_q16,
};

/// `1u = 256 raw` on the Q16.16 energy/fuel scale (`docs/isa-v1.md` §1).
const RAW_PER_U: i64 = 256;
/// Sixteen scan input slots: `0..=7` named, `8..=15` reserved.
const SCAN_SLOT_COUNT: u8 = 16;
/// Sixteen signal slots for `RECEIVE`.
const SIGNAL_SLOT_COUNT: u8 = 16;

pub(super) fn hover_info(source: &str, offset: usize) -> Option<HoverInfo> {
    if offset > source.len() {
        return None;
    }
    let analysis = Analysis::new(source);
    let cst = &analysis.cst;
    let token = cst.token_at(offset)?.clone();
    if token.kind.is_trivia() || token.kind == TokenKind::Eof {
        return None;
    }
    let raw = token.text(source);
    let deepest = cst.node_at(offset);

    // -- instruction context ------------------------------------------------
    if let Some((instruction_node, info)) = find_instruction(cst, offset) {
        let operand_tokens = instruction_operand_tokens(cst, instruction_node);
        if is_instruction_mnemonic(cst, instruction_node, &token) {
            if let Some(opcode) = info.opcode {
                return Some(opcode_hover(&token, opcode));
            }
            if info.is_word {
                return Some(word_directive_hover(&token));
            }
            return None;
        }
        if let Some(position) = operand_tokens
            .iter()
            .position(|candidate| candidate.span == token.span)
            && position > 0
            && let Some(hover) = instruction_operand_hover(
                &analysis,
                &token,
                instruction_node,
                info.opcode,
                info.is_word,
                &operand_tokens,
                position,
            )
        {
            return Some(hover);
        }
    }

    // -- top-level directive context ---------------------------------------
    if let Some(node_index) = enclosing_from(cst, deepest, CstNodeKind::Directive)
        && let Some(directive) = analysis.directive_for_node(node_index)
    {
        if directive.keyword_span == token.span {
            return Some(directive_hover(&analysis, directive));
        }
        if let Some(hover) = directive_operand_hover(&analysis, directive, &token) {
            return Some(hover);
        }
    }

    // -- gene header context -------------------------------------------------
    if let Some(node_index) = enclosing_from(cst, deepest, CstNodeKind::GeneHeader) {
        let header_span = cst.node(node_index)?.span;
        let header_tokens = significant_tokens_in_span(cst, header_span);
        if header_tokens
            .get(1)
            .is_some_and(|name| name.span == token.span)
            && let Some(gene) = analysis.gene_for_node(node_index)
        {
            return Some(gene_hover(&analysis, &token, gene, true));
        }
        if token.kind == TokenKind::GeneActive {
            return Some(active_hover(&analysis, &token));
        }
        if token.kind == TokenKind::Number {
            let note = if let Some(attribute_node) =
                enclosing_from(cst, deepest, CstNodeKind::Attribute)
            {
                let attribute_tokens = significant_tokens_in_span(
                    cst,
                    cst.node(attribute_node)
                        .map(|node| node.span)
                        .unwrap_or(token.span),
                );
                let attribute_name = attribute_tokens
                    .first()
                    .map(|candidate| candidate.text(source).to_ascii_uppercase())
                    .unwrap_or_default();
                match attribute_name.as_str() {
                    "PRIORITY" => {
                        Some("Gene PRIORITY attribute: signed 16-bit integer (default 0).")
                    }
                    "COST" => Some(
                        "Gene COST attribute: non-negative Q16.16 expression cost (default 0).",
                    ),
                    _ => None,
                }
            } else if enclosing_from(cst, deepest, CstNodeKind::Promoter).is_some() {
                Some("Promoter condition threshold: Q16.16 value.")
            } else {
                None
            };
            if let Some(hover) = number_hover(&token, raw, note) {
                return Some(hover);
            }
        }
        if token.kind == TokenKind::Comparator {
            return Some(comparator_hover(&token, raw));
        }
    }

    // -- label definition context --------------------------------------------
    if let Some(node_index) = enclosing_from(cst, deepest, CstNodeKind::Label)
        && let Some(node) = cst.node(node_index)
        && node.span.contains_span(token.span)
    {
        let text = cst.node_text(node_index).unwrap_or(raw);
        let name = text.strip_suffix(':').unwrap_or(raw);
        let gene = analysis
            .gene_for_node(node_index)
            .or_else(|| analysis.gene_for_offset(token.span.start));
        if let Some(gene) = gene {
            return Some(label_hover(&analysis, token.span, name, gene, true));
        }
    }

    fallback_hover(&analysis, &token, raw)
}

fn find_instruction(cst: &Cst, offset: usize) -> Option<(usize, crate::syntax::InstructionInfo)> {
    let node = enclosing_node_of_kind(cst, offset, CstNodeKind::Instruction)?;
    let info = cst.instruction_info(node)?.clone();
    Some((node, info))
}

fn enclosing_from(cst: &Cst, mut current: Option<usize>, kind: CstNodeKind) -> Option<usize> {
    loop {
        let index = current?;
        if cst.node(index).is_some_and(|node| node.kind == kind) {
            return Some(index);
        }
        current = cst.parent(index);
    }
}

fn fallback_hover(analysis: &Analysis, token: &Token, raw: &str) -> Option<HoverInfo> {
    match token.kind {
        TokenKind::Register => register_hover(token, raw),
        TokenKind::Channel => {
            let channel = Channel::from_name(raw)?;
            Some(channel_hover(token, channel))
        }
        TokenKind::ScanChannel => {
            let channel = ScanChannel::from_name(raw)?;
            Some(scan_channel_hover(token, channel))
        }
        TokenKind::GeneActive => Some(active_hover(analysis, token)),
        TokenKind::Number => number_hover(token, raw, None),
        TokenKind::Mnemonic => {
            let opcode = parse_opcode(raw)?;
            Some(opcode_hover(token, opcode))
        }
        TokenKind::Directive => {
            if raw.eq_ignore_ascii_case(".word") {
                Some(word_directive_hover(token))
            } else {
                None
            }
        }
        TokenKind::Keyword => keyword_hover(analysis, token, raw),
        TokenKind::Identifier => {
            if raw.eq_ignore_ascii_case("POOL") {
                Some(simple_keyword_hover(
                    token,
                    "POOL",
                    "Constant-pool access mode for `LOAD Rd, POOL[idx]`: loads `constants[idx]` (unsigned 14-bit `imm14`, `rb = 1`).",
                ))
            } else {
                None
            }
        }
        TokenKind::Comparator => Some(comparator_hover(token, raw)),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn instruction_operand_hover(
    analysis: &Analysis,
    token: &Token,
    instruction_node: usize,
    opcode: Option<Opcode>,
    is_word: bool,
    operand_tokens: &[&Token],
    position: usize,
) -> Option<HoverInfo> {
    let source = analysis.source();
    let raw = token.text(source);
    if is_word {
        return word_operand_hover(token, raw, analysis, instruction_node);
    }
    let opcode = opcode?;
    let is_arg = |wanted: usize| -> bool {
        operand_tokens
            .get(wanted)
            .is_some_and(|candidate| candidate.span == token.span)
    };

    if opcode.is_jump() && is_arg(1) && token.kind != TokenKind::Punctuation {
        if raw.parse::<usize>().is_ok() {
            let mut note =
                "Jump target: absolute instruction index inside the current gene.".to_string();
            if let Some(gene) = analysis.gene_for_node(instruction_node) {
                if let Ok(target) = raw.parse::<usize>() {
                    if target < gene.instruction_count() {
                        note.push_str(&format!(
                            " Target instruction {} exists in gene `{}`.",
                            target, gene.name
                        ));
                    } else {
                        note.push_str(&format!(
                            " Target instruction {} is outside gene `{}` ({} instructions).",
                            target,
                            gene.name,
                            gene.instruction_count()
                        ));
                    }
                }
                let _ = &mut note;
            }
            return number_hover(token, raw, Some(&note));
        }
        if is_valid_label_name(raw) {
            let gene = analysis.gene_for_node(instruction_node)?;
            return Some(label_hover(analysis, token.span, raw, gene, false));
        }
        return None;
    }

    if matches!(opcode, Opcode::Express | Opcode::Silence)
        && is_arg(1)
        && token.kind != TokenKind::Punctuation
    {
        return Some(gene_reference_hover(analysis, token, raw));
    }

    if token.kind == TokenKind::Identifier && raw.eq_ignore_ascii_case("POOL") {
        return Some(simple_keyword_hover(
            token,
            "POOL",
            "Constant-pool access mode for `LOAD Rd, POOL[idx]`: loads `constants[idx]` (unsigned 14-bit `imm14`, `rb = 1`).",
        ));
    }

    if let Some(role) = channel_operand_role(opcode, operand_tokens, token, position)
        && token.kind == TokenKind::Number
        && let Ok(index) = raw.parse::<u8>()
    {
        match role {
            ChannelOperandRole::Channel if (usize::from(index)) < Channel::ALL.len() => {
                let channel = Channel::from_u8(index)?;
                return Some(channel_numeric_hover(token, channel, raw));
            }
            ChannelOperandRole::Scan if index < SCAN_SLOT_COUNT => {
                return Some(scan_numeric_hover(token, index, raw));
            }
            _ => {}
        }
    }

    if opcode == Opcode::Integrate
        && is_arg(1)
        && token.kind == TokenKind::Number
        && let Ok(index) = raw.parse::<u16>()
    {
        let note = format!(
            "INTEGRATE locus: unsigned 14-bit locus value {index} (valid range 0..=16383)."
        );
        return number_hover(token, raw, Some(&note));
    }

    if opcode == Opcode::Receive
        && is_arg(1)
        && token.kind == TokenKind::Number
        && let Ok(slot) = raw.parse::<u8>()
    {
        let note = if slot < SIGNAL_SLOT_COUNT {
            format!("RECEIVE signal slot {slot} (valid range 0..=15).")
        } else {
            format!("RECEIVE signal slot {slot} is out of range (valid range 0..=15).")
        };
        return number_hover(token, raw, Some(&note));
    }

    None
}

#[derive(Clone, Copy)]
enum ChannelOperandRole {
    Channel,
    Scan,
}

fn channel_operand_role(
    opcode: Opcode,
    tokens: &[&Token],
    token: &Token,
    position: usize,
) -> Option<ChannelOperandRole> {
    let arg = |index: usize| -> Option<&Token> { tokens.get(index).copied() };
    let is_token = |index: usize| arg(index).is_some_and(|candidate| candidate.span == token.span);
    let _ = position;
    match opcode {
        Opcode::Sense | Opcode::Gradient | Opcode::Absorb | Opcode::Synthesize | Opcode::Emit => {
            is_token(1).then_some(ChannelOperandRole::Channel)
        }
        Opcode::Scan => is_token(1).then_some(ChannelOperandRole::Scan),
        Opcode::Convert => {
            if is_token(1) {
                Some(ChannelOperandRole::Channel)
            } else {
                None
            }
        }
        Opcode::Transfer => is_token(3).then_some(ChannelOperandRole::Channel),
        _ => None,
    }
}

fn is_valid_label_name(name: &str) -> bool {
    if name.is_empty() || name.len() > MAX_LABEL_NAME_LEN {
        return false;
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

// ---------------------------------------------------------------------------
// Element hovers
// ---------------------------------------------------------------------------

fn opcode_hover(token: &Token, opcode: Opcode) -> HoverInfo {
    let descriptor = opcode.descriptor();
    let number = opcode.as_u8();
    let cost = default_opcode_cost_u(opcode);
    let mut markdown = String::new();
    markdown.push_str(&format!(
        "### `{}` — ISA v1 opcode {}\n\n",
        descriptor.mnemonic, number
    ));
    markdown.push_str(descriptor.description);
    markdown.push_str("\n\n");
    markdown.push_str(&format!("- **Category:** {:?}\n", descriptor.category));
    if descriptor.operands.is_empty() {
        markdown.push_str("- **Operands:** none\n");
    } else {
        markdown.push_str(&format!("- **Operands:** `{}`\n", descriptor.operands));
    }
    markdown.push_str(&format!("- **Encoding:** {}\n", descriptor.encoding));
    markdown.push_str(&format!("- **Flags:** {}\n", descriptor.flags.name()));
    markdown.push_str(&format!("- **Memory:** {}\n", descriptor.memory.name()));
    markdown.push_str(&format!(
        "- **Control flow:** {}\n",
        descriptor.control_flow.name()
    ));
    markdown.push_str(&format!("- **Default cost:** {} u\n", cost));
    markdown.push_str(&format!(
        "- **Can fault:** {}\n",
        if descriptor.can_fault() { "yes" } else { "no" }
    ));
    HoverInfo {
        hover: Hover::new(token.span, markdown),
        kind: SymbolKind::Opcode,
    }
}

fn register_hover(token: &Token, raw: &str) -> Option<HoverInfo> {
    let index = parse_register_index(raw)?;
    if usize::from(index) >= REGISTER_COUNT {
        return None;
    }
    let markdown = format!(
        "### Register `R{index}`\n\n\
- **Index:** {index} of {REGISTER_COUNT} (`R0..R{last}`)\n\
- **Role:** general-purpose 32-bit VM register storing raw Q16.16 fixed-point values (`i32`).\n\
- **Usage:** instruction operands address registers as `rd` (destination), `ra` and `rb` according to the opcode encoding.\n\
- **Lifetime:** part of the cell VM state; registers are not inherited on division.\n",
        last = REGISTER_COUNT.saturating_sub(1),
    );
    Some(HoverInfo {
        hover: Hover::new(token.span, markdown),
        kind: SymbolKind::Register,
    })
}

fn channel_role(channel: Channel) -> &'static str {
    match channel {
        Channel::Nutrients => "external nutrient concentration available to the cell",
        Channel::Energy => "cell energy level / energy reserves",
        Channel::Light => "ambient light level",
        Channel::Temperature => "ambient temperature",
        Channel::Oxygen => "environmental oxygen level",
        Channel::Toxins => "environmental toxin concentration",
        Channel::Biomass => "cell biomass / mass-related signal",
        Channel::Water => "environmental water availability",
        Channel::Integrity => "cell structural integrity",
        Channel::Age => "cell age",
        Channel::Neighbors => "number of neighboring cells",
        Channel::Signal => "signal field / received signal strength",
        Channel::Pheromone => "pheromone concentration",
        Channel::Damage => "accumulated cell damage",
        Channel::Waste => "waste / by-product concentration",
        Channel::Kin => "kin / relatedness signal",
    }
}

fn channel_hover(token: &Token, channel: Channel) -> HoverInfo {
    let markdown = format!(
        "### Channel `{}`\n\n\
- **Id:** {} (0..15)\n\
- **Role:** {}\n\
- **Usage:** named channel accepted by `SENSE`, `GRADIENT`, action/metabolic operands and promoter conditions; numeric ids `0..15` are equivalent.\n",
        channel.name(),
        channel.as_u8(),
        channel_role(channel),
    );
    HoverInfo {
        hover: Hover::new(token.span, markdown),
        kind: SymbolKind::Channel,
    }
}

fn channel_numeric_hover(token: &Token, channel: Channel, raw: &str) -> HoverInfo {
    let markdown = format!(
        "### Channel `{}` (from numeric id `{raw}`)\n\n\
- **Id:** {} (0..15)\n\
- **Role:** {}\n\
- **Canonical name:** `{}`\n",
        channel.name(),
        channel.as_u8(),
        channel_role(channel),
        channel.name(),
    );
    HoverInfo {
        hover: Hover::new(token.span, markdown),
        kind: SymbolKind::Channel,
    }
}

fn scan_channel_role(channel: ScanChannel) -> &'static str {
    match channel {
        ScanChannel::Neighbors => "number of neighbors returned by `SCAN`",
        ScanChannel::Kin => "similarity of the nearest local neighbor",
        ScanChannel::NearestDist => "distance to the nearest relevant object",
        ScanChannel::NearestDir => "direction to the nearest relevant object",
        ScanChannel::Signal => "signal strength in the scan result",
        ScanChannel::Danger => "danger level in the scan result",
        ScanChannel::Food => "food availability in the scan result",
        ScanChannel::Empty => "amount of empty space in the scan result",
        ScanChannel::KinMax => "maximum neighbor relatedness within the sensor radius",
        ScanChannel::KinCount => "number of related neighbors within the sensor radius",
        ScanChannel::KinNearestDist => "distance to the nearest related neighbor",
        ScanChannel::KinNearestDir => "direction to the nearest related neighbor",
        ScanChannel::NonKinNearestDist => "distance to the nearest unrelated neighbor",
        ScanChannel::NonKinNearestDir => "direction to the nearest unrelated neighbor",
        ScanChannel::KinAvg => "average neighbor relatedness within the sensor radius",
        ScanChannel::KinStrangerMin => "minimum neighbor relatedness (1.0 when alone)",
    }
}

fn scan_channel_hover(token: &Token, channel: ScanChannel) -> HoverInfo {
    let markdown = format!(
        "### Scan channel `{}`\n\n\
- **Id:** {} (0..15 named)\n\
- **Role:** {}\n\
- **Usage:** accepted by `SCAN KIND -> Rd`; numeric ids `0..15` are equivalent.\n",
        channel.name(),
        channel.as_u8(),
        scan_channel_role(channel),
    );
    HoverInfo {
        hover: Hover::new(token.span, markdown),
        kind: SymbolKind::ScanChannel,
    }
}

fn scan_numeric_hover(token: &Token, index: u8, raw: &str) -> HoverInfo {
    let markdown = if let Some(channel) = ScanChannel::from_u8(index) {
        format!(
            "### Scan channel `{}` (from numeric id `{raw}`)\n\n\
- **Id:** {index} (0..15)\n\
- **Role:** {}\n\
- **Canonical name:** `{}`\n",
            channel.name(),
            scan_channel_role(channel),
            channel.name(),
        )
    } else {
        format!(
            "### Unknown scan slot `{index}` (from numeric id `{raw}`)\n\n\
- **Id:** {index} (out of range 0..15)\n\
- **Behavior:** no named scan kind; valid `SCAN` accepts 0..15 only.\n",
        )
    };
    HoverInfo {
        hover: Hover::new(token.span, markdown),
        kind: SymbolKind::ScanChannel,
    }
}

fn gene_markdown(analysis: &Analysis, gene: &GeneInfo, duplicate_count: usize) -> String {
    let pos = analysis.position(gene.name_span.start);
    let mut out = String::new();
    out.push_str(&format!(
        "- **Gene index:** {} (0-based)\n\
- **Name:** `{}`\n\
- **Defined at:** line {}, column {}\n\
- **PRIORITY:** {} (default 0; higher priority activates first)\n\
- **COST (`expression_cost`):** raw `{}` = `{}` (Q16.16)\n\
- **Instructions:** {} source instruction(s), {} expected compiled word(s) from source expansion\n\
- **Promoter:** {}\n",
        gene.index,
        gene.name,
        pos.line,
        pos.column,
        gene.priority,
        gene.cost_raw,
        format_q16(gene.cost_raw),
        gene.instruction_count(),
        gene.expected_word_count,
        gene.promoter.summary(),
    ));
    if !gene.promoter.conditions.is_empty() {
        out.push_str("- **Promoter conditions:**\n");
        for condition in &gene.promoter.conditions {
            out.push_str(&format!("  - {}\n", condition_summary(condition)));
        }
    }
    if duplicate_count > 1 {
        out.push_str(&format!(
            "- **Ambiguity:** {} genes share this name; gene names are not unique in VGEN v1.\n",
            duplicate_count
        ));
    }
    out
}

fn condition_summary(condition: &ConditionInfo) -> String {
    let threshold = condition
        .threshold_raw
        .map(format_q16)
        .unwrap_or_else(|| condition.threshold_text.clone());
    format!(
        "`{} {} {}` (source span `{}..{}`)",
        condition.source_text,
        condition.operator_text,
        threshold,
        condition.span.start,
        condition.span.end
    )
}

fn gene_hover(
    analysis: &Analysis,
    token: &Token,
    gene: &GeneInfo,
    is_definition: bool,
) -> HoverInfo {
    let duplicates = analysis.genes_named(&gene.name).len();
    let mut markdown = String::new();
    markdown.push_str(&format!(
        "### Gene `{}`{}\n\n",
        gene.name,
        if is_definition { " (definition)" } else { "" }
    ));
    markdown.push_str(&gene_markdown(analysis, gene, duplicates));
    if !is_definition {
        markdown.push_str(&format!(
            "- **Definition:** line {}, column {}\n",
            analysis.position(gene.name_span.start).line,
            analysis.position(gene.name_span.start).column
        ));
    }
    HoverInfo {
        hover: Hover::new(token.span, markdown),
        kind: SymbolKind::Gene,
    }
}

fn gene_reference_hover(analysis: &Analysis, token: &Token, raw: &str) -> HoverInfo {
    let markdown;
    if let Ok(index) = raw.parse::<u16>() {
        let index_usize = usize::from(index);
        if index > 0x3FFF {
            markdown = format!(
                "### Gene reference `{raw}`\n\n- **Index value:** `{raw}` exceeds the 14-bit unsigned gene index range `0..=16383`.\n"
            );
        } else if let Some(gene) = analysis.gene_by_index(index_usize) {
            let duplicates = analysis.genes_named(&gene.name).len();
            markdown = format!(
                "### Gene reference index `{raw}`\n\nResolves to gene `{}` at index {}.\n\n{}",
                gene.name,
                gene.index,
                gene_markdown(analysis, gene, duplicates)
            );
        } else {
            markdown = format!(
                "### Gene reference index `{raw}`\n\n- **Resolved:** no gene at index {} (the source defines {} gene(s)).\n- **Note:** `EXPRESS`/`SILENCE` index operands are unsigned 14-bit gene indices from the assembled genome.\n",
                index_usize,
                analysis.genes.len()
            );
        }
    } else {
        let matches = analysis.genes_named(raw);
        match matches.as_slice() {
            [] => {
                markdown = format!(
                    "### Gene reference `{raw}`\n\n- **Resolved:** none; no `GENE {raw}` definition exists in this source.\n- **Note:** `EXPRESS`/`SILENCE <name>` requires a unique gene name; a gene index operand may be used instead.\n"
                );
            }
            [gene] => {
                markdown = format!(
                    "### Gene reference `{raw}`\n\nResolves to gene `{}` at index {}.\n\n{}",
                    gene.name,
                    gene.index,
                    gene_markdown(analysis, gene, 1)
                );
            }
            many => {
                let mut list = String::new();
                for gene in many {
                    let pos = analysis.position(gene.name_span.start);
                    list.push_str(&format!(
                        "  - index {} at line {}, column {}\n",
                        gene.index, pos.line, pos.column
                    ));
                }
                markdown = format!(
                    "### Gene reference `{raw}` (ambiguous)\n\n- **Definitions:** {} genes use this exact name (gene names are not unique in VGEN v1):\n{}- **Note:** the assembler rejects `EXPRESS`/`SILENCE <name>` when the name is ambiguous; use a gene index instead.\n",
                    many.len(),
                    list
                );
            }
        }
    }
    HoverInfo {
        hover: Hover::new(token.span, markdown),
        kind: SymbolKind::Gene,
    }
}

fn active_hover(analysis: &Analysis, token: &Token) -> HoverInfo {
    let raw = token.text(analysis.source());
    let Some(index) = parse_active_index(raw) else {
        return HoverInfo {
            hover: Hover::new(
                token.span,
                format!("### `{raw}`\n\nMalformed `ACTIVE:<index>` promoter source."),
            ),
            kind: SymbolKind::GeneActive,
        };
    };
    let mut markdown = format!(
        "### `ACTIVE:{index}` promoter condition source\n\n\
- **Source kind:** `GeneActive` (epigenome activity of gene index {index})\n\
- **Value:** Q16.16 `1.0` when gene {index} is active in the epigenome, otherwise `0.0`; compared against the condition threshold with the promoter comparator.\n"
    );
    if let Some(gene) = analysis.gene_by_index(index as usize) {
        let pos = analysis.position(gene.name_span.start);
        markdown.push_str(&format!(
            "- **Target gene:** `{}` (index {}) defined at line {}, column {}\n",
            gene.name, gene.index, pos.line, pos.column
        ));
        markdown.push_str(&format!(
            "  - Instructions: {}; promoter: {}\n",
            gene.instruction_count(),
            gene.promoter.summary()
        ));
    } else {
        markdown.push_str(&format!(
            "- **Target gene:** none; the source defines {} gene(s), so index {index} has no matching `GENE` block (the assembler accepts 0..=255 here).\n",
            analysis.genes.len()
        ));
    }
    HoverInfo {
        hover: Hover::new(token.span, markdown),
        kind: SymbolKind::GeneActive,
    }
}

fn label_hover(
    analysis: &Analysis,
    token_span: SourceSpan,
    name: &str,
    gene: &GeneInfo,
    is_definition: bool,
) -> HoverInfo {
    let cst = &analysis.cst;
    let uses = label_uses(analysis, gene, name);
    let definitions: Vec<&LabelInfo> = gene
        .labels
        .iter()
        .filter(|label| label.name == name)
        .collect();
    let mut markdown = String::new();
    markdown.push_str(&format!("### Label `{name}`\n\n"));
    if is_definition {
        if let Some(label) = definitions
            .iter()
            .find(|label| label.span == token_span)
            .or_else(|| definitions.first())
        {
            let pos = analysis.position(label.name_span.start);
            let instruction_index = gene.instruction_index_before(cst, label.span.start);
            let expected_word = gene.expected_words_before(cst, label.span.start);
            markdown.push_str(&format!(
                "- **Definition:** line {}, column {} in gene `{}` (index {})\n\
- **Next instruction index (CST):** {}\n\
- **Expected word offset (source expansion):** {}\n\
- **Uses in this gene:** {}\n",
                pos.line, pos.column, gene.name, gene.index, instruction_index, expected_word, uses
            ));
            if definitions.len() > 1 {
                markdown.push_str(&format!(
                    "- **Duplicate label:** {} definitions exist in this gene (assembly rejects duplicate labels).\n",
                    definitions.len()
                ));
            }
        }
    } else {
        let pos = analysis.position(token_span.start);
        markdown.push_str(&format!(
            "- **Usage:** line {}, column {} in gene `{}` (index {})\n",
            pos.line, pos.column, gene.name, gene.index
        ));
        match definitions.as_slice() {
            [] => {
                markdown.push_str(
                    "- **Resolved:** no definition in this gene. Labels are case-sensitive and scoped to the containing gene; `JMP`/conditional jumps only resolve labels defined in the same gene.\n",
                );
            }
            [label] => {
                let def_pos = analysis.position(label.name_span.start);
                let instruction_index = gene.instruction_index_before(cst, label.span.start);
                let expected_word = gene.expected_words_before(cst, label.span.start);
                markdown.push_str(&format!(
                    "- **Defined at:** line {}, column {} in the same gene (next instruction index {}, expected word offset {})\n\
- **Uses in this gene:** {}\n",
                    def_pos.line, def_pos.column, instruction_index, expected_word, uses
                ));
            }
            many => {
                markdown.push_str(&format!(
                    "- **Ambiguous:** {} definitions in this gene:\n",
                    many.len()
                ));
                for label in many {
                    let def_pos = analysis.position(label.name_span.start);
                    markdown.push_str(&format!(
                        "  - line {}, column {}\n",
                        def_pos.line, def_pos.column
                    ));
                }
            }
        }
    }
    HoverInfo {
        hover: Hover::new(token_span, markdown),
        kind: SymbolKind::Label,
    }
}

fn label_uses(analysis: &Analysis, gene: &GeneInfo, name: &str) -> usize {
    let cst = &analysis.cst;
    gene.instruction_nodes
        .iter()
        .filter(|&&node_index| {
            let Some(info) = cst.instruction_info(node_index) else {
                return false;
            };
            let Some(opcode) = info.opcode else {
                return false;
            };
            if !opcode.is_jump() {
                return false;
            }
            let tokens = instruction_operand_tokens(cst, node_index);
            tokens
                .get(1)
                .is_some_and(|token| token.text(cst.source()) == name)
        })
        .count()
}

fn number_hover(token: &Token, raw: &str, extra_note: Option<&str>) -> Option<HoverInfo> {
    let trimmed = raw.trim();
    let mut markdown = format!("### Literal `{trimmed}`\n\n");
    if let Ok(raw_q16) = parse_q16(trimmed) {
        let decimal = format_q16(raw_q16);
        let hex = format!("0x{:08X}", raw_q16 as u32);
        markdown.push_str(&format!(
            "- **Q16.16 decimal:** `{decimal}` (raw `{raw_q16}`)\n\
- **Raw hex (32-bit):** `{hex}`\n"
        ));
        if raw_q16 % Q16_ONE == 0 {
            let int_value = i64::from(raw_q16) / i64::from(Q16_ONE);
            markdown.push_str(&format!(
                "- **Integer value:** `{int_value}` (exact Q16.16)\n"
            ));
        }
        append_energy_units(&mut markdown, i64::from(raw_q16));
    } else {
        let parsed_unsigned = if let Some(hex) = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
        {
            u64::from_str_radix(hex, 16).ok()
        } else {
            trimmed.parse::<u64>().ok()
        };
        let value = parsed_unsigned?;
        markdown.push_str(&format!("- **Decimal:** `{value}`\n"));
        if value <= u64::from(u32::MAX) {
            markdown.push_str(&format!("- **Hex (32-bit):** `0x{:08X}`\n", value));
        }
        if value <= i64::from(i32::MAX) as u64 {
            let raw_q16 = value as i32;
            markdown.push_str(&format!(
                "- **Q16.16 interpretation:** raw `{raw_q16}` = `{}`\n",
                format_q16(raw_q16)
            ));
        } else {
            markdown.push_str(
                "- **Q16.16 interpretation:** outside the signed Q16.16 range (`i32` raw).\n",
            );
        }
        append_energy_units(&mut markdown, value as i64);
    }
    if let Some(note) = extra_note {
        markdown.push_str(&format!("- **Context:** {note}\n"));
    }
    Some(HoverInfo {
        hover: Hover::new(token.span, markdown),
        kind: SymbolKind::Number,
    })
}

fn append_energy_units(markdown: &mut String, raw: i64) {
    if raw % i64::from(Q16_ONE) == 0 {
        markdown.push_str(&format!(
            "- **Energy/fuel equivalent:** `{}` E (`1 E = 65536 raw`)\n",
            raw / i64::from(Q16_ONE)
        ));
    }
    if raw % RAW_PER_U == 0 {
        markdown.push_str(&format!(
            "- **Fuel units:** `{}` u (`1u = 256 raw`)\n",
            raw / RAW_PER_U
        ));
    }
}

fn keyword_hover(analysis: &Analysis, token: &Token, raw: &str) -> Option<HoverInfo> {
    match raw.to_ascii_uppercase().as_str() {
        "GENE" => Some(simple_keyword_hover(
            token,
            "GENE",
            "Starts a gene block: `GENE <Name> [PRIORITY <i16>] [COST <q16.16>] [WHEN [ALL|ANY] <cond> ...]`, closed by `END`. Gene names are 1..=32 ASCII identifier characters and are not guaranteed unique in VGEN v1.",
        )),
        "END" => Some(simple_keyword_hover(
            token,
            "END",
            "Closes the current `GENE` block. Every `GENE` requires a matching `END`.",
        )),
        "PRIORITY" => Some(simple_keyword_hover(
            token,
            "PRIORITY",
            "Gene activation priority attribute (`PRIORITY <i16>`, default 0). Genes are dispatched by descending priority, with gene index as tie-break.",
        )),
        "COST" => Some(simple_keyword_hover(
            token,
            "COST",
            "Gene expression cost attribute (`COST <q16.16>`, non-negative, default 0). Added as raw Q16.16 energy to the activation base cost whenever the gene is activated.",
        )),
        "WHEN" => Some(simple_keyword_hover(
            token,
            "WHEN",
            "Promoter clause: `WHEN [ALL|ANY] <source> <op> <threshold> [AND|OR <condition>]*` with at most 4 conditions. `<source>` is a channel name/id or `ACTIVE:<gene index>`; thresholds are Q16.16 literals. An empty promoter is always true.",
        )),
        "ALL" => Some(simple_keyword_hover(
            token,
            "ALL",
            "Promoter logic keyword: all conditions must hold (conjunction, default).",
        )),
        "ANY" => Some(simple_keyword_hover(
            token,
            "ANY",
            "Promoter logic keyword: at least one condition must hold (disjunction).",
        )),
        "AND" => Some(simple_keyword_hover(
            token,
            "AND",
            "Promoter condition joiner meaning `ALL` (all conditions must hold). Also an ISA mnemonic when used as the first token of an instruction.",
        )),
        "OR" => Some(simple_keyword_hover(
            token,
            "OR",
            "Promoter condition joiner meaning `ANY` (at least one condition must hold). Also an ISA mnemonic when used as the first token of an instruction.",
        )),
        "ACTIVE" => Some(simple_keyword_hover(
            token,
            "ACTIVE",
            "Prefix of the promoter source `ACTIVE:<index>`: value is Q16.16 `1.0` when the referenced gene is active in the epigenome, else `0.0`.",
        )),
        "CONST" => Some(simple_keyword_hover(
            token,
            "CONST",
            "Top-level directive outside `GENE ... END`: `CONST <q16.16>` appends one literal to the shared constant pool addressed by `LOAD Rd, POOL[idx]`.",
        )),
        "NONCODING" => Some(simple_keyword_hover(
            token,
            "NONCODING",
            "Top-level directive outside `GENE ... END`: `NONCODING <hex>` appends an even-length hex byte string to the non-coding region.",
        )),
        "MUTATOR" => Some(simple_keyword_hover(
            token,
            "MUTATOR",
            "Top-level directive outside `GENE ... END`: `MUTATOR FIDELITY <q16.16> CROSSOVER <u16> WEIGHTS <9 x u16>` configures the VGEN v2 mutator locus.",
        )),
        "WORD" => Some(word_directive_hover(token)),
        "FIDELITY" => Some(simple_keyword_hover(
            token,
            "FIDELITY",
            "`MUTATOR FIDELITY <q16.16>`: copy fidelity in Q16.16 within `[0, 1]` (`1.0 = 65536 raw`).",
        )),
        "CROSSOVER" => Some(simple_keyword_hover(
            token,
            "CROSSOVER",
            "`MUTATOR CROSSOVER <u16>`: weight of the weighted crossover hook in the mutator locus.",
        )),
        "WEIGHTS" => {
            let names = mutation_kind_names().join(", ");
            Some(simple_keyword_hover(
                token,
                "WEIGHTS",
                &format!(
                    "`MUTATOR WEIGHTS <9 x u16>`: unary mutation weights in canonical order: {names}."
                ),
            ))
        }
        _ => {
            let _ = analysis;
            None
        }
    }
}

fn simple_keyword_hover(token: &Token, title: &str, description: &str) -> HoverInfo {
    HoverInfo {
        hover: Hover::new(token.span, format!("### `{title}`\n\n{description}\n")),
        kind: SymbolKind::Keyword,
    }
}

fn comparator_hover(token: &Token, raw: &str) -> HoverInfo {
    let meaning = match raw {
        "<" => "less than",
        "<=" => "less than or equal",
        ">" => "greater than",
        ">=" => "greater than or equal",
        "==" => "equal",
        "!=" => "not equal",
        _ => "comparison operator",
    };
    HoverInfo {
        hover: Hover::new(
            token.span,
            format!(
                "### Comparator `{raw}`\n\nPromoter condition comparison: `source {raw} threshold` means {meaning} (signed raw Q16.16 values).\n"
            ),
        ),
        kind: SymbolKind::Keyword,
    }
}

fn word_directive_hover(token: &Token) -> HoverInfo {
    HoverInfo {
        hover: Hover::new(
            token.span,
            "### Directive `.word <u32>`\n\n\
- **Scope:** inside a `GENE ... END` block\n\
- **Purpose:** emit one raw 32-bit instruction word verbatim (`0x...` or decimal); unknown or non-canonical opcodes are preserved instead of replaced\n\
- **Alias:** `WORD` is accepted as an alias\n",
        ),
        kind: SymbolKind::Directive,
    }
}

fn word_operand_hover(
    token: &Token,
    raw: &str,
    _analysis: &Analysis,
    _instruction_node: usize,
) -> Option<HoverInfo> {
    let note = ".word operand: one raw 32-bit instruction word (decimal or 0x hex).";
    number_hover(token, raw, Some(note))
}

fn directive_hover(analysis: &Analysis, directive: &DirectiveInfo) -> HoverInfo {
    let source = analysis.source();
    let markdown = match directive.kind {
        DirectiveKind::Const => {
            let index_line = directive
                .constant_index
                .map(|index| format!("- **Constant pool index:** {index}\n"))
                .unwrap_or_default();
            let value_line = directive
                .value_raw
                .map(|raw| {
                    format!(
                        "- **Value:** raw `{raw}` = `{}` (Q16.16)\n",
                        format_q16(raw)
                    )
                })
                .unwrap_or_default();
            format!(
                "### Directive `CONST`\n\n\
- **Scope:** top level, outside `GENE ... END` blocks\n\
- **Purpose:** append one Q16.16 literal to the shared genome constant pool; `LOAD Rd, POOL[idx]` reads it with mode 1\n\
- **Operand:** one Q16.16 literal (integer or decimal)\n{index_line}{value_line}"
            )
        }
        DirectiveKind::Noncoding => {
            let hex = directive_operand_text(analysis, directive);
            let detail = hex
                .map(|text| describe_hex_operand(&text))
                .unwrap_or_else(|| "no hex operand (empty region)".to_string());
            format!(
                "### Directive `NONCODING`\n\n\
- **Scope:** top level, outside `GENE ... END` blocks\n\
- **Purpose:** append arbitrary bytes to the genome non-coding region (max 4096 bytes)\n\
- **Operand:** optional even-length hex string\n- **This directive:** {detail}\n"
            )
        }
        DirectiveKind::Mutator => {
            let mut markdown = String::from(
                "### Directive `MUTATOR`\n\n\
- **Scope:** top level, outside `GENE ... END` blocks (at most one)\n\
- **Purpose:** configure the VGEN v2 mutator locus\n\
- **Syntax:** `MUTATOR FIDELITY <q16.16> CROSSOVER <u16> WEIGHTS <9 x u16>`\n\
- **Weights order:** ",
            );
            markdown.push_str(&mutation_kind_names().join(", "));
            markdown.push('\n');
            let tokens = significant_tokens_in_span(&analysis.cst, directive.span);
            if tokens.len() > 6 {
                let fidelity = tokens.get(2).map(|token| token.text(source)).unwrap_or("");
                let crossover = tokens.get(4).map(|token| token.text(source)).unwrap_or("");
                markdown.push_str(&format!(
                    "- **This directive:** FIDELITY `{fidelity}`, CROSSOVER `{crossover}`\n"
                ));
            }
            markdown
        }
        DirectiveKind::Unknown => format!(
            "### Directive `{}`\n\nUnknown directive.",
            directive.keyword_text
        ),
    };
    HoverInfo {
        hover: Hover::new(directive.keyword_span, markdown),
        kind: SymbolKind::Directive,
    }
}

fn directive_operand_text(analysis: &Analysis, directive: &DirectiveInfo) -> Option<String> {
    let tokens = significant_tokens_in_span(&analysis.cst, directive.span);
    tokens
        .get(1)
        .map(|token| token.text(analysis.source()).to_string())
}

fn describe_hex_operand(text: &str) -> String {
    if text.len().is_multiple_of(2) && text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        let byte_count = text.len() / 2;
        let preview: String = text
            .as_bytes()
            .chunks(2)
            .take(8)
            .map(|pair| String::from_utf8_lossy(pair).to_ascii_uppercase())
            .collect::<Vec<_>>()
            .join(" ");
        if byte_count > 8 {
            format!("{byte_count} byte(s), starting with `{preview}` …")
        } else {
            format!("{byte_count} byte(s): `{preview}`")
        }
    } else if !text.len().is_multiple_of(2) {
        "invalid hex string: odd number of hex digits".to_string()
    } else {
        "invalid hex string: contains non-hex characters".to_string()
    }
}

fn directive_operand_hover(
    analysis: &Analysis,
    directive: &DirectiveInfo,
    token: &Token,
) -> Option<HoverInfo> {
    let source = analysis.source();
    let raw = token.text(source);
    let tokens = significant_tokens_in_span(&analysis.cst, directive.span);
    let is_operand = tokens
        .get(1)
        .is_some_and(|candidate| candidate.span == token.span);
    if !is_operand {
        // MUTATOR clause keywords and values.
        if directive.kind == DirectiveKind::Mutator {
            if let Some(hover) = keyword_hover(analysis, token, raw) {
                return Some(hover);
            }
            if token.kind == TokenKind::Number {
                let context = mutator_operand_context(analysis, directive, token);
                return number_hover(token, raw, context.as_deref());
            }
        }
        return None;
    }
    match directive.kind {
        DirectiveKind::Const => {
            let note = match directive.constant_index {
                Some(index) => format!(
                    "CONST operand: constant pool index {index} (raw {}).",
                    directive.value_raw.unwrap_or_default()
                ),
                None => "CONST operand: Q16.16 literal.".to_string(),
            };
            number_hover(token, raw, Some(&note))
        }
        DirectiveKind::Noncoding => Some(HoverInfo {
            hover: Hover::new(
                token.span,
                format!(
                    "### NONCODING hex operand\n\n- **Value:** `{raw}`\n- **Decoded:** {}\n- **Rule:** even number of hex digits; at most 4096 bytes in the non-coding region.\n",
                    describe_hex_operand(raw)
                ),
            ),
            kind: SymbolKind::Directive,
        }),
        DirectiveKind::Mutator => {
            if let Some(hover) = keyword_hover(analysis, token, raw) {
                return Some(hover);
            }
            if token.kind == TokenKind::Number {
                let context = mutator_operand_context(analysis, directive, token);
                return number_hover(token, raw, context.as_deref());
            }
            None
        }
        DirectiveKind::Unknown => None,
    }
}

fn mutator_operand_context(
    analysis: &Analysis,
    directive: &DirectiveInfo,
    token: &Token,
) -> Option<String> {
    let tokens = significant_tokens_in_span(&analysis.cst, directive.span);
    let position = tokens
        .iter()
        .position(|candidate| candidate.span == token.span)?;
    match position {
        2 => Some("MUTATOR FIDELITY: Q16.16 value in [0, 1] (1.0 = 65536 raw).".to_string()),
        4 => Some("MUTATOR CROSSOVER: u16 crossover-hook weight.".to_string()),
        6..=14 => {
            let kind = mutation_kind_names()
                .get(position - 6)
                .copied()
                .unwrap_or("weight");
            Some(format!(
                "MUTATOR WEIGHTS[{kind}]: u16 unary mutation weight."
            ))
        }
        _ => None,
    }
}

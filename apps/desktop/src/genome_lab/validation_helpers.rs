#[allow(unused_imports)]
use super::*;

/// Split a validation report into deterministic UI rows.
pub fn build_validation_view(report: &ValidationReport) -> ValidationView {
    let errors = report
        .errors
        .iter()
        .map(diagnostic_from_issue)
        .collect::<Vec<_>>();
    let warnings = report
        .warnings
        .iter()
        .map(diagnostic_from_issue)
        .collect::<Vec<_>>();
    let stats = report.stats.map(|stats| {
        format!(
            "{} genes · {} instructions · {} constants · {} noncoding bytes",
            stats.gene_count, stats.instruction_count, stats.constant_count, stats.noncoding_bytes
        )
    });
    ValidationView {
        valid: report.is_valid(),
        digest: report.digest,
        stats,
        errors,
        warnings,
    }
}

pub(super) fn diagnostic_from_issue(issue: &ValidationIssue) -> ValidationDiagnostic {
    let category = match issue.category {
        vitagene_genome_lab::ValidationCategory::Format => "Format",
        vitagene_genome_lab::ValidationCategory::Decode => "Decode",
        vitagene_genome_lab::ValidationCategory::Limits => "Limits",
        vitagene_genome_lab::ValidationCategory::Operands => "Operands",
        vitagene_genome_lab::ValidationCategory::Jumps => "Jumps",
        vitagene_genome_lab::ValidationCategory::Promoter => "Promoter",
        vitagene_genome_lab::ValidationCategory::Opcodes => "Opcodes",
        vitagene_genome_lab::ValidationCategory::Canonical => "Canonical",
    };
    let position = match &issue.kind {
        ValidationIssueKind::Assembly(error) => asm_error_line(error)
            .map(DiagnosticPosition::SourceLine)
            .unwrap_or(DiagnosticPosition::Unknown),
        ValidationIssueKind::Genome(_) => DiagnosticPosition::Genome,
        ValidationIssueKind::NonCanonicalEncoding { .. } => DiagnosticPosition::Genome,
        ValidationIssueKind::UnknownOpcode { gene, pc, .. }
        | ValidationIssueKind::InvalidJumpTarget { gene, pc, .. }
        | ValidationIssueKind::InvalidLoadMode { gene, pc, .. }
        | ValidationIssueKind::StoreNonZeroRb { gene, pc, .. }
        | ValidationIssueKind::ConstantIndexOutOfRange { gene, pc, .. }
        | ValidationIssueKind::GeneTargetOutOfRange { gene, pc, .. } => {
            DiagnosticPosition::Instruction {
                gene: *gene,
                pc: *pc,
            }
        }
        ValidationIssueKind::PromoterGeneTargetOutOfRange { gene, .. } => {
            DiagnosticPosition::Gene(*gene)
        }
    };
    ValidationDiagnostic {
        message: issue.message.clone(),
        category,
        position,
    }
}

pub(super) fn asm_error_line(error: &vitagene_genome::AsmError) -> Option<usize> {
    use vitagene_genome::AsmError;
    match error {
        AsmError::Syntax { line, .. }
        | AsmError::UnknownMnemonic { line, .. }
        | AsmError::InvalidRegister { line, .. }
        | AsmError::InvalidLiteral { line, .. }
        | AsmError::UnknownChannel { line, .. }
        | AsmError::UndefinedLabel { line, .. }
        | AsmError::DuplicateLabel { line, .. }
        | AsmError::UnknownGene { line, .. }
        | AsmError::Limit { line, .. } => Some(*line),
        AsmError::Genome(_) => None,
    }
}

pub(super) fn trace_event_to_fault(event: &TraceEvent) -> SandboxFaultView {
    SandboxFaultView {
        tick: event.tick,
        gene: event.gene,
        ip: event.ip,
        word: event.word,
        kind: event.fault_kind,
    }
}

pub(super) fn short_hex_bytes(bytes: &[u8], count: usize) -> String {
    let mut out = String::with_capacity(count * 2);
    for byte in bytes.iter().take(count) {
        out.push_str(&format!("{byte:02X}"));
    }
    out
}

/// Deterministically map source lines to compiled instructions.
///
/// The canonical disassembler emits one instruction per source line, so the
/// mapping is 1:1 for loaded drafts. User edits that expand pseudo-instructions
/// or fail assembly leave extra lines unmapped instead of guessing.
pub fn analyze_source(source: &str, compiled: Option<&AssembledGenome>) -> Vec<EditorLine> {
    let mut lines = Vec::new();
    let lines_iter: Vec<&str> = source.split('\n').collect();
    let mut in_gene: Option<usize> = None;
    let mut gene_counter: usize = 0;
    let mut gene_pc: usize = 0;
    for (index, raw) in lines_iter.iter().enumerate() {
        let number = index + 1;
        let raw_trim = raw.trim();
        let kind = if raw_trim.starts_with(';') || raw_trim.starts_with("//") {
            EditorLineKind::Comment
        } else {
            classify_line(strip_comment(raw).trim(), in_gene.is_some())
        };
        let mut instruction = None;
        match kind {
            EditorLineKind::GeneHeader => {
                in_gene = Some(gene_counter);
                gene_counter += 1;
                gene_pc = 0;
            }
            EditorLineKind::End => {
                in_gene = None;
            }
            EditorLineKind::Instruction => {
                if let Some(gene) = in_gene
                    && let Some(compiled) = compiled
                    && let Some(gene_data) = compiled.genome.genes.get(gene)
                    && let Some(insn) = gene_data.instructions.get(gene_pc)
                {
                    instruction = Some(LineInstructionRef {
                        gene: gene as u16,
                        gene_name_index: gene as u16,
                        pc: gene_pc as u32,
                        word: insn.word(),
                        opcode: insn.opcode(),
                    });
                }
                if in_gene.is_some() {
                    gene_pc += 1;
                }
            }
            _ => {}
        }
        lines.push(EditorLine {
            number,
            text: (*raw).to_string(),
            kind,
            instruction,
        });
    }
    lines
}

pub(super) fn strip_comment(line: &str) -> &str {
    let semi = line.find(';');
    let slash = line.find("//");
    match (semi, slash) {
        (Some(a), Some(b)) => &line[..a.min(b)],
        (Some(a), None) => &line[..a],
        (None, Some(b)) => &line[..b],
        (None, None) => line,
    }
}

pub(super) fn classify_line(trimmed: &str, in_gene: bool) -> EditorLineKind {
    if trimmed.is_empty() {
        return EditorLineKind::Blank;
    }
    if trimmed.starts_with(';') || trimmed.starts_with("//") {
        return EditorLineKind::Comment;
    }
    let upper = trimmed.to_ascii_uppercase();
    if trimmed.ends_with(':') && !trimmed.contains(char::is_whitespace) {
        return EditorLineKind::Label;
    }
    if upper == "GENE" || upper.starts_with("GENE ") {
        return EditorLineKind::GeneHeader;
    }
    if upper == "END" {
        return EditorLineKind::End;
    }
    if upper.starts_with("CONST ") || upper.starts_with("NONCODING ") || upper == "CONST" {
        return EditorLineKind::Directive;
    }
    if in_gene {
        return EditorLineKind::Instruction;
    }
    if trimmed.starts_with('.') {
        EditorLineKind::Instruction
    } else {
        EditorLineKind::Other
    }
}

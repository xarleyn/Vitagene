//! Genome Explorer core: synchronized Assembly, Raw words and Bit-fields
//! views plus guarded raw-word patching.
//!
//! The explorer is a headless, deterministic snapshot built from assembly
//! source text (CST + [`SourceMap`]) and the compiled [`Genome`] obtained from
//! the public `vitagene-genome` assembler. It never mutates the world, draft
//! state, RNG or `state_hash`, and it never invents compiled words:
//!
//! - when assembly succeeds, words and bit fields are decoded from the
//!   compiled genome and linked to source rows through a verified
//!   [`SourceMap`];
//! - when assembly fails, the Assembly view still exposes CST rows and parse/
//!   assembly diagnostics, while Raw words and Bit-fields report an honest
//!   [`ViewStatus::Unavailable`];
//! - when a compiled genome is supplied separately and its shape does not
//!   match the source, words are still decoded from the genome, but source
//!   links are reported as partial/unverified instead of guessed;
//! - unknown opcodes (`45..=63`) are preserved as raw words with a
//!   [`WordWarning::UnknownOpcode`] warning and never substituted.
//!
//! Patching returns [`PatchResult`] with source [`TextEdit`]s and warnings.
//! The document is never mutated implicitly; callers apply the edits through
//! [`PatchResult::apply_to_document`] or hand them to the host (Genome Lab).

mod decode;

pub use decode::{
    BitField, BitFieldKind, DecodedWord, NumberFormat, OPCODE_SHIFT, RA_SHIFT, RB_SHIFT, RD_SHIFT,
    WordWarning, decode_word, decode_word_at, format_field_binary, format_field_hex,
    format_word_hex,
};

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::Range;

use vitagene_genome::isa::{IMM14_MASK, IMM14_MAX, IMM14_MIN};
use vitagene_genome::{AsmError, Genome, Instruction, OpcodeCategory, assemble as genome_assemble};

use crate::buffer::TransactionKind;
use crate::document::EditorDocument;
use crate::language::TextEdit;
use crate::syntax::{
    Cst, CstNodeKind, InstructionMapEntry, ParseError, Parser, SourceMap, SourceSpan,
};

/// The three synchronized explorer presentations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExplorerView {
    /// Assembly source rows/nodes (directives, genes, labels, instructions).
    Assembly,
    /// Compiled 32-bit raw words in gene/pc order.
    RawWords,
    /// Decoded `opcode/rd/ra/rb/imm14` bit fields of a word.
    BitFields,
}

impl ExplorerView {
    /// All views in display order.
    pub const ALL: [ExplorerView; 3] = [
        ExplorerView::Assembly,
        ExplorerView::RawWords,
        ExplorerView::BitFields,
    ];

    /// Stable lowercase identifier.
    pub const fn name(self) -> &'static str {
        match self {
            ExplorerView::Assembly => "assembly",
            ExplorerView::RawWords => "raw_words",
            ExplorerView::BitFields => "bit_fields",
        }
    }
}

/// Availability of one explorer view.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ViewStatus {
    /// View data is complete and verified.
    #[default]
    Available,
    /// View is usable but some links/metadata are missing; the reason is
    /// explicit instead of being filled with guesses.
    Partial {
        /// Deterministic English reason.
        reason: String,
    },
    /// View cannot be populated from the current source/state.
    Unavailable {
        /// Deterministic English reason.
        reason: String,
    },
}

impl ViewStatus {
    /// True for `Available` and `Partial`.
    pub const fn is_available(&self) -> bool {
        !matches!(self, ViewStatus::Unavailable { .. })
    }

    /// True for `Unavailable`.
    pub const fn is_unavailable(&self) -> bool {
        matches!(self, ViewStatus::Unavailable { .. })
    }

    /// Reason for `Partial`/`Unavailable` statuses.
    pub fn reason(&self) -> Option<&str> {
        match self {
            ViewStatus::Available => None,
            ViewStatus::Partial { reason } | ViewStatus::Unavailable { reason } => Some(reason),
        }
    }
}

/// Kind of one assembly-view row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AssemblyRowKind {
    /// Top-level directive (`CONST`, `NONCODING`, `MUTATOR`).
    Directive,
    /// `GENE <Name> ...` header line.
    GeneHeader,
    /// Label definition inside a gene.
    Label,
    /// Instruction or `.word` pseudo-instruction inside a gene.
    Instruction,
    /// `END` line closing a gene.
    End,
}

impl AssemblyRowKind {
    /// Stable lowercase identifier.
    pub const fn name(self) -> &'static str {
        match self {
            AssemblyRowKind::Directive => "directive",
            AssemblyRowKind::GeneHeader => "gene_header",
            AssemblyRowKind::Label => "label",
            AssemblyRowKind::Instruction => "instruction",
            AssemblyRowKind::End => "end",
        }
    }
}

/// One row of the Assembly view derived from the lossless CST.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssemblyRow {
    /// Zero-based row index in [`ExplorerDocument::assembly_rows`].
    pub index: usize,
    /// Row kind.
    pub kind: AssemblyRowKind,
    /// CST node index backing this row.
    pub node_index: Option<usize>,
    /// Zero-based gene index for gene members.
    pub gene_index: Option<usize>,
    /// Gene name for gene members.
    pub gene_name: Option<String>,
    /// Compiled gene-local pc: first pc of a source instruction, or the next
    /// instruction pc for a label when the mapping is verified.
    pub pc: Option<usize>,
    /// Source byte span of the node/instruction (without trailing comment).
    pub source_span: SourceSpan,
    /// One-based source line.
    pub line: usize,
    /// Trimmed source text covered by the row.
    pub text: String,
    /// Global word indexes emitted by this source instruction.
    pub words: Vec<usize>,
    /// Expected compiled word count (instructions), or `0` for other rows.
    pub expected_words: usize,
    /// True for the `.word <u32>` directive.
    pub is_word_directive: bool,
    /// True for a multi-word pseudo-instruction expansion.
    pub is_pseudo: bool,
    /// True when the row has a verified compiled pc/word mapping.
    pub mapped: bool,
}

impl AssemblyRow {
    /// True when the row is an instruction or `.word` source node.
    pub const fn is_instruction(&self) -> bool {
        matches!(self.kind, AssemblyRowKind::Instruction)
    }

    /// True when `offset` lies inside the row source span.
    pub const fn contains_offset(&self, offset: usize) -> bool {
        self.source_span.contains_inclusive(offset)
    }
}

/// Per-gene metadata exposed by the explorer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExplorerGene {
    /// Zero-based gene index.
    pub index: usize,
    /// Gene name (compiled name when available, otherwise parsed header).
    pub name: String,
    /// CST `GENE` block node index.
    pub node_index: usize,
    /// Source span of the whole gene block.
    pub source_span: SourceSpan,
    /// One-based line of the `GENE` header.
    pub header_line: usize,
    /// Number of source instruction/`.word` nodes in the gene.
    pub source_instruction_count: usize,
    /// Compiled word count when the source mapping for this gene is verified.
    pub compiled_word_count: Option<usize>,
    /// Global index of the gene's first compiled word.
    pub first_global_word: Option<usize>,
    /// True when this gene's expansion matched the compiled gene length.
    pub verified: bool,
}

/// Source link for one compiled word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordSource {
    /// CST node index of the source instruction/`.word`.
    pub node_index: usize,
    /// Assembly-view row index.
    pub assembly_row: usize,
    /// Source span of the instruction/`.word` node.
    pub source_span: SourceSpan,
    /// One-based source line.
    pub line: usize,
    /// Zero-based position of this word inside a multi-word expansion.
    pub source_word_index: usize,
    /// Total compiled words emitted by the source node.
    pub source_word_count: usize,
    /// True when the source node is a `.word` directive.
    pub is_word_directive: bool,
    /// True when the source node is a multi-word pseudo-instruction.
    pub is_pseudo_expansion: bool,
}

/// One row of the Raw words view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawWordRow {
    /// Zero-based global word index across all genes in genome order.
    pub index: usize,
    /// Zero-based gene index.
    pub gene_index: usize,
    /// Gene name.
    pub gene_name: String,
    /// Zero-based gene-local compiled instruction index.
    pub pc: usize,
    /// Raw 32-bit ISA v1 word.
    pub raw_word: u32,
    /// Canonical `0xXXXXXXXX` formatting.
    pub hex: String,
    /// Decoded bit fields and descriptor metadata.
    pub decoded: DecodedWord,
    /// Unknown-opcode warning (also present in `decoded.warning`).
    pub warning: Option<WordWarning>,
    /// Verified source link, absent when the source map is unverified.
    pub source: Option<WordSource>,
}

impl RawWordRow {
    /// True when the raw opcode is outside ISA v1.
    pub const fn is_unknown_opcode(&self) -> bool {
        self.decoded.opcode.is_none()
    }

    /// Canonical mnemonic for known opcodes.
    pub fn mnemonic(&self) -> Option<&'static str> {
        self.decoded.mnemonic()
    }

    /// Functional category from the shared descriptor.
    pub fn category(&self) -> Option<OpcodeCategory> {
        self.decoded.category
    }

    /// True when the word came from a `.word` directive.
    pub fn is_word_directive(&self) -> bool {
        self.source
            .as_ref()
            .is_some_and(|source| source.is_word_directive)
    }

    /// True when the word is part of a multi-word pseudo expansion.
    pub fn is_pseudo_expansion(&self) -> bool {
        self.source
            .as_ref()
            .is_some_and(|source| source.is_pseudo_expansion)
    }

    /// Format the raw word in the requested base.
    pub fn format_word(&self, format: NumberFormat) -> String {
        self.decoded.format_word(format)
    }
}

/// Compiled instruction identity `(gene, pc)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InstructionId {
    /// Zero-based gene index.
    pub gene_index: usize,
    /// Zero-based gene-local instruction index.
    pub pc: usize,
}

/// Synchronized explorer selection token.
///
/// Selecting a source row, instruction, raw word or bit field normalizes the
/// related identifiers so every view can highlight the same target.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExplorerSelection {
    /// CST node index of the selected assembly row.
    pub assembly_node: Option<usize>,
    /// Row index in the Assembly view.
    pub assembly_row: Option<usize>,
    /// Source span of the linked instruction/row.
    pub source_span: Option<SourceSpan>,
    /// One-based source line of the linked instruction/row.
    pub source_line: Option<usize>,
    /// Zero-based gene index.
    pub gene_index: Option<usize>,
    /// Gene name.
    pub gene_name: Option<String>,
    /// Compiled pc of the selected word/instruction.
    pub pc: Option<usize>,
    /// Global word index of the selected word (first word of an expansion when
    /// a source row/instruction was selected).
    pub word_index: Option<usize>,
    /// Selected bit field of `word_index`.
    pub bit_field: Option<BitFieldKind>,
}

impl ExplorerSelection {
    /// True when nothing is selected.
    pub const fn is_empty(&self) -> bool {
        self.assembly_node.is_none()
            && self.assembly_row.is_none()
            && self.word_index.is_none()
            && self.bit_field.is_none()
    }

    /// Selected compiled instruction identity.
    pub fn instruction(&self) -> Option<InstructionId> {
        Some(InstructionId {
            gene_index: self.gene_index?,
            pc: self.pc?,
        })
    }
}

/// Selection-related flags derived from the current explorer state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SelectionFlags {
    /// Selection belongs to a multi-word pseudo-instruction.
    pub is_pseudo_expansion: bool,
    /// Selected source node is a `.word` directive.
    pub is_word_directive: bool,
    /// At least one related word has an unknown opcode.
    pub has_unknown_opcode: bool,
    /// Number of related words highlighted for this selection.
    pub word_count: usize,
    /// True when the source map was verified against the compiled genome.
    pub source_map_verified: bool,
}

/// Warning emitted by a raw-word patch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchWarning {
    /// The new word has an opcode outside ISA v1 and is written as `.word`.
    UnknownOpcode {
        /// Raw 6-bit opcode value.
        opcode: u8,
        /// Raw word preserved through `.word`.
        raw_word: u32,
    },
    /// A known opcode word is not canonically representable (reserved bits,
    /// invalid jump target, ...), so `.word` is required to preserve semantics.
    WordDirectiveRequired {
        /// Raw word preserved through `.word`.
        raw_word: u32,
    },
    /// Patching one word of a multi-word pseudo-instruction rewrote the whole
    /// source instruction into `.word` directives to preserve all words.
    PseudoExpansionRewritten {
        /// Number of words in the expansion, all emitted as `.word`.
        word_count: usize,
        /// Position of the patched word inside the expansion.
        source_word_index: usize,
    },
}

impl PatchWarning {
    /// Stable machine-readable warning code.
    pub const fn code(&self) -> &'static str {
        match self {
            PatchWarning::UnknownOpcode { .. } => "explorer.patch.unknown-opcode",
            PatchWarning::WordDirectiveRequired { .. } => "explorer.patch.word-directive-required",
            PatchWarning::PseudoExpansionRewritten { .. } => "explorer.patch.pseudo-expansion",
        }
    }

    /// Deterministic English message.
    pub fn message(&self) -> String {
        match self {
            PatchWarning::UnknownOpcode { opcode, raw_word } => format!(
                "unknown opcode {opcode}; preserved as .word {}",
                format_word_hex(*raw_word)
            ),
            PatchWarning::WordDirectiveRequired { raw_word } => format!(
                "word is not canonically representable as one mnemonic; preserved as .word {}",
                format_word_hex(*raw_word)
            ),
            PatchWarning::PseudoExpansionRewritten {
                word_count,
                source_word_index,
            } => format!(
                "pseudo-instruction of {word_count} words rewritten as .word directives (word {source_word_index})"
            ),
        }
    }
}

/// Guarded raw-word patch result for host/editor consumption.
///
/// The explorer never applies this implicitly; call
/// [`PatchResult::apply_to_document`] to apply it as one undo transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchResult {
    /// Patched global word index.
    pub word_index: usize,
    /// Compiled instruction identity.
    pub instruction: InstructionId,
    /// Word value before the patch.
    pub old_word: u32,
    /// Requested word value.
    pub new_word: u32,
    /// Word value re-assembled from the guarded candidate source.
    pub result_word: u32,
    /// Source edits in original-source byte coordinates.
    pub edits: Vec<TextEdit>,
    /// Source span replaced by the edits.
    pub source_span: SourceSpan,
    /// One-based source line of the replaced span.
    pub line: usize,
    /// Full content span of `line` in the original source.
    pub line_span: SourceSpan,
    /// Replacement text for `source_span`.
    pub replacement: String,
    /// True when the replacement uses one or more `.word` directives.
    pub used_word_directive: bool,
    /// False when the requested word equals the current word (no edits).
    pub changed: bool,
    /// True when the guarded re-assembly check passed.
    pub validated: bool,
    /// Warnings about unknown opcodes / `.word` fallback / pseudo rewrites.
    pub warnings: Vec<PatchWarning>,
}

impl PatchResult {
    /// Apply the patch edits to `document` as one atomic undo transaction.
    ///
    /// All edit ranges are validated before the document is touched. On any
    /// failure the original document, revision and history remain unchanged.
    /// Returns `true` when the document changed, `false` for a no-op patch.
    pub fn apply_to_document(&self, document: &mut EditorDocument) -> Result<bool, ExplorerError> {
        if !self.changed || self.edits.is_empty() {
            return Ok(false);
        }
        let source = document.source().to_string();
        let mut edits = self.edits.clone();
        edits.sort_by_key(|edit| (edit.range.start, edit.range.end));
        for edit in &edits {
            if edit.range.start > edit.range.end
                || edit.range.end > source.len()
                || !source.is_char_boundary(edit.range.start)
                || !source.is_char_boundary(edit.range.end)
            {
                return Err(ExplorerError::EditRejected {
                    reason: format!(
                        "edit range {}..{} is invalid for source length {}",
                        edit.range.start,
                        edit.range.end,
                        source.len()
                    ),
                });
            }
        }
        for pair in edits.windows(2) {
            if pair[1].range.start < pair[0].range.end {
                return Err(ExplorerError::EditRejected {
                    reason: "patch edits overlap".to_string(),
                });
            }
        }
        let mut expected = String::with_capacity(source.len());
        let mut cursor = 0usize;
        for edit in &edits {
            expected.push_str(&source[cursor..edit.range.start]);
            expected.push_str(&edit.replacement);
            cursor = edit.range.end;
        }
        expected.push_str(&source[cursor..]);

        let mut candidate = document.clone();
        candidate
            .buffer_mut()
            .begin_transaction(TransactionKind::Other);
        for edit in edits.iter().rev() {
            if candidate
                .buffer_mut()
                .replace(edit.range, &edit.replacement)
                .is_err()
            {
                return Err(ExplorerError::EditRejected {
                    reason: "text buffer rejected a patch edit".to_string(),
                });
            }
        }
        candidate.buffer_mut().end_transaction();
        if candidate.source() != expected {
            return Err(ExplorerError::EditRejected {
                reason: "patched buffer content does not match expected source".to_string(),
            });
        }
        *document = candidate;
        Ok(true)
    }
}

/// Apply a [`PatchResult`] to an [`EditorDocument`] as one undo transaction.
pub fn apply_patch_result(
    document: &mut EditorDocument,
    result: &PatchResult,
) -> Result<bool, ExplorerError> {
    result.apply_to_document(document)
}

/// Typed explorer or patch error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExplorerError {
    /// Global word index is outside the compiled word list.
    WordOutOfRange {
        /// Requested index.
        word_index: usize,
        /// Number of available words.
        word_count: usize,
    },
    /// The word has no verified source mapping (unverified map or missing
    /// compiled genome).
    WordNotMapped {
        /// Global word index.
        word_index: usize,
    },
    /// Optimistic `expected_word` guard failed.
    StaleWord {
        /// Global word index.
        word_index: usize,
        /// Word value expected by the caller.
        expected_word: u32,
        /// Current word value.
        actual_word: u32,
    },
    /// `(gene, pc)` is outside the compiled genome.
    InstructionOutOfRange {
        /// Zero-based gene index.
        gene_index: usize,
        /// Zero-based gene-local instruction index.
        pc: usize,
    },
    /// Raw field value exceeds the field width.
    FieldValueOutOfRange {
        /// Edited field.
        field: BitFieldKind,
        /// Supplied raw value.
        value: u32,
        /// Largest representable raw value.
        max: u32,
    },
    /// Signed `imm14` value lies outside `-8192..=8191`.
    Imm14OutOfRange {
        /// Supplied signed value.
        value: i32,
    },
    /// Source text could not be parsed as a 32-bit raw word.
    InvalidWordLiteral {
        /// Original input text.
        text: String,
    },
    /// Source text could not be parsed as a value for the given field.
    InvalidFieldLiteral {
        /// Edited field.
        field: BitFieldKind,
        /// Original input text.
        text: String,
    },
    /// A view cannot provide the requested operation in the current state.
    Unavailable {
        /// View that is unavailable.
        view: ExplorerView,
        /// Deterministic reason.
        reason: String,
    },
    /// Re-assembly/guard verification failed for the patched source.
    ValidationFailed {
        /// Global word index being patched.
        word_index: usize,
        /// Word value that was expected after re-assembly.
        expected_word: u32,
        /// Deterministic reason.
        reason: String,
    },
    /// Editing an [`EditorDocument`] failed validation.
    EditRejected {
        /// Deterministic reason.
        reason: String,
    },
}

impl fmt::Display for ExplorerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExplorerError::WordOutOfRange {
                word_index,
                word_count,
            } => write!(
                f,
                "word index {word_index} is out of range (word count {word_count})"
            ),
            ExplorerError::WordNotMapped { word_index } => {
                write!(f, "word index {word_index} has no verified source mapping")
            }
            ExplorerError::StaleWord {
                word_index,
                expected_word,
                actual_word,
            } => write!(
                f,
                "stale word {word_index}: expected {}, actual {}",
                format_word_hex(*expected_word),
                format_word_hex(*actual_word)
            ),
            ExplorerError::InstructionOutOfRange { gene_index, pc } => {
                write!(f, "instruction ({gene_index}, {pc}) is out of range")
            }
            ExplorerError::FieldValueOutOfRange { field, value, max } => write!(
                f,
                "field {} value {value} exceeds maximum {max}",
                field.name()
            ),
            ExplorerError::Imm14OutOfRange { value } => {
                write!(f, "signed imm14 value {value} is out of range")
            }
            ExplorerError::InvalidWordLiteral { text } => {
                write!(f, "invalid raw word literal `{text}`")
            }
            ExplorerError::InvalidFieldLiteral { field, text } => {
                write!(f, "invalid literal `{text}` for field {}", field.name())
            }
            ExplorerError::Unavailable { view, reason } => {
                write!(f, "view {} is unavailable: {reason}", view.name())
            }
            ExplorerError::ValidationFailed {
                word_index,
                expected_word,
                reason,
            } => write!(
                f,
                "patch validation failed for word {word_index} (expected {}): {reason}",
                format_word_hex(*expected_word)
            ),
            ExplorerError::EditRejected { reason } => {
                write!(f, "patch edit rejected: {reason}")
            }
        }
    }
}

impl std::error::Error for ExplorerError {}

/// Snapshot of the Genome Explorer for one assembly source and compiled genome.
#[derive(Debug, Clone)]
pub struct ExplorerDocument {
    source: String,
    cst: Cst,
    genome: Option<Genome>,
    assembly_error: Option<String>,
    source_map: SourceMap,
    genes: Vec<ExplorerGene>,
    assembly_rows: Vec<AssemblyRow>,
    words: Vec<RawWordRow>,
    gene_word_ranges: Vec<Range<usize>>,
    assembly_status: ViewStatus,
    raw_words_status: ViewStatus,
    bit_fields_status: ViewStatus,
    selection: ExplorerSelection,
}

impl PartialEq for ExplorerDocument {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source
            && self.cst == other.cst
            && self.genome == other.genome
            && self.assembly_error == other.assembly_error
            && self.source_map == other.source_map
            && self.genes == other.genes
            && self.assembly_rows == other.assembly_rows
            && self.words == other.words
            && self.gene_word_ranges == other.gene_word_ranges
            && self.assembly_status == other.assembly_status
            && self.raw_words_status == other.raw_words_status
            && self.bit_fields_status == other.bit_fields_status
            && self.selection == other.selection
    }
}

impl Eq for ExplorerDocument {}

impl ExplorerDocument {
    /// Build the explorer from assembly source through the public assembler.
    ///
    /// Assembly failure is recorded honestly: the Assembly view remains
    /// available, Raw words and Bit-fields become unavailable.
    pub fn from_source(source: impl Into<String>) -> Self {
        let source = source.into();
        let cst = Parser::new().parse(&source);
        match genome_assemble(&source) {
            Ok(genome) => Self::build(source, cst, Some(genome), None),
            Err(error) => Self::build(source, cst, None, Some(assembly_error_text(&error))),
        }
    }

    /// Build the explorer from assembly source and an already compiled
    /// genome. The [`SourceMap`] is still verified against the genome; on a
    /// shape mismatch source links are marked unverified.
    pub fn from_source_with_genome(source: impl Into<String>, genome: &Genome) -> Self {
        let source = source.into();
        let cst = Parser::new().parse(&source);
        Self::build(source, cst, Some(genome.clone()), None)
    }

    /// Build the explorer from an editor document's current source.
    pub fn from_document(document: &EditorDocument) -> Self {
        Self::from_source(document.source())
    }

    /// Build the explorer from a compiled genome via its canonical
    /// disassembly.
    pub fn from_genome(genome: &Genome) -> Self {
        let source = vitagene_genome::disassemble(genome);
        let cst = Parser::new().parse(&source);
        Self::build(source, cst, Some(genome.clone()), None)
    }

    fn build(
        source: String,
        cst: Cst,
        genome: Option<Genome>,
        assembly_error: Option<String>,
    ) -> Self {
        let source_map = SourceMap::build(&cst, genome.as_ref());

        let gene_word_ranges = genome
            .as_ref()
            .map(|genome| {
                let mut ranges = Vec::with_capacity(genome.genes.len());
                let mut global = 0usize;
                for gene in &genome.genes {
                    let start = global;
                    global = global.saturating_add(gene.instructions.len());
                    ranges.push(start..global);
                }
                ranges
            })
            .unwrap_or_default();

        let gene_nodes: Vec<(usize, SourceSpan)> = cst
            .nodes_of_kind(CstNodeKind::Gene)
            .map(|(index, node)| (index, node.span))
            .collect();

        let genes: Vec<ExplorerGene> = gene_nodes
            .iter()
            .copied()
            .enumerate()
            .map(|(gene_index, (node_index, span))| {
                let map_info = source_map.genes().get(gene_index);
                let compiled_name = genome
                    .as_ref()
                    .and_then(|genome| genome.genes.get(gene_index))
                    .map(|gene| gene.name.clone());
                let name = compiled_name.unwrap_or_else(|| parsed_gene_name(&cst, node_index));
                let verified = map_info.is_some_and(|info| info.verified);
                ExplorerGene {
                    index: gene_index,
                    name,
                    node_index,
                    source_span: span,
                    header_line: cst.line_index().line_of_offset(span.start),
                    source_instruction_count: map_info
                        .map_or(0, |info| info.source_instruction_count),
                    compiled_word_count: map_info.and_then(|info| info.compiled_word_count),
                    first_global_word: gene_word_ranges.get(gene_index).map(|range| range.start),
                    verified,
                }
            })
            .collect();

        let mut raw_rows: Vec<(SourceSpan, u8, AssemblyRowKind, usize)> = Vec::new();
        for (node_index, node) in cst.nodes().iter().enumerate() {
            let kind = match node.kind {
                CstNodeKind::Directive => AssemblyRowKind::Directive,
                CstNodeKind::GeneHeader => AssemblyRowKind::GeneHeader,
                CstNodeKind::Label => AssemblyRowKind::Label,
                CstNodeKind::Instruction => AssemblyRowKind::Instruction,
                CstNodeKind::End => AssemblyRowKind::End,
                _ => continue,
            };
            let rank = match kind {
                AssemblyRowKind::Directive => 0,
                AssemblyRowKind::GeneHeader => 1,
                AssemblyRowKind::Label => 2,
                AssemblyRowKind::Instruction => 3,
                AssemblyRowKind::End => 4,
            };
            raw_rows.push((node.span, rank, kind, node_index));
        }
        raw_rows.sort_by(|left, right| {
            left.0
                .start
                .cmp(&right.0.start)
                .then(left.1.cmp(&right.1))
                .then(left.0.end.cmp(&right.0.end))
        });

        let mut assembly_rows = Vec::with_capacity(raw_rows.len());
        let mut node_to_row: BTreeMap<usize, usize> = BTreeMap::new();
        for (row_index, (span, _rank, kind, node_index)) in raw_rows.into_iter().enumerate() {
            let gene_index = gene_nodes
                .iter()
                .position(|(_, gene_span)| gene_span.contains_span(span));
            let instruction_info = cst.instruction_info(node_index);
            let expected_words = if kind == AssemblyRowKind::Instruction {
                instruction_info
                    .map(|info| info.expected_word_count.max(1))
                    .unwrap_or(1)
            } else {
                0
            };
            let is_word_directive = kind == AssemblyRowKind::Instruction
                && instruction_info.is_some_and(|info| info.is_word);
            let is_pseudo =
                kind == AssemblyRowKind::Instruction && !is_word_directive && expected_words > 1;
            let lineage_name =
                gene_index.and_then(|index| genes.get(index).map(|g| g.name.clone()));
            let text = cst.node_text(node_index).unwrap_or("").trim().to_string();
            node_to_row.insert(node_index, row_index);
            assembly_rows.push(AssemblyRow {
                index: row_index,
                kind,
                node_index: Some(node_index),
                gene_index,
                gene_name: lineage_name,
                pc: None,
                source_span: span,
                line: cst.line_index().line_of_offset(span.start),
                text,
                words: Vec::new(),
                expected_words,
                is_word_directive,
                is_pseudo,
                mapped: false,
            });
        }

        let mut words: Vec<RawWordRow> = Vec::new();
        if let Some(genome) = &genome {
            let mut global = 0usize;
            for (gene_index, gene) in genome.genes.iter().enumerate() {
                let gene_len = gene.instructions.len();
                for (pc, instruction) in gene.instructions.iter().enumerate() {
                    let raw_word = instruction.word();
                    let decoded = decode_word_at(raw_word, pc, gene_len);
                    let warning = decoded.warning.clone();
                    let source = if source_map.is_verified() {
                        source_map
                            .entry_for_word(gene_index, pc)
                            .and_then(|entry| word_source_for_entry(entry, &cst, &node_to_row, pc))
                    } else {
                        None
                    };
                    words.push(RawWordRow {
                        index: global,
                        gene_index,
                        gene_name: gene.name.clone(),
                        pc,
                        raw_word,
                        hex: format_word_hex(raw_word),
                        decoded,
                        warning,
                        source,
                    });
                    global += 1;
                }
            }
        }

        // Fill instruction rows from verified map entries.
        if source_map.is_verified() {
            for row in &mut assembly_rows {
                if row.kind != AssemblyRowKind::Instruction {
                    continue;
                }
                let Some(node_index) = row.node_index else {
                    continue;
                };
                let Some(entry) = source_map.entry_for_node(node_index) else {
                    continue;
                };
                let Some(pc) = entry.pc else {
                    continue;
                };
                row.pc = Some(pc);
                if let Some(range) = gene_word_ranges.get(entry.gene_index) {
                    let start = range.start.saturating_add(pc);
                    let end = start.saturating_add(entry.expected_word_count.max(1));
                    if end <= range.end && end <= words.len() {
                        row.words = (start..end).collect();
                        row.mapped = true;
                    }
                }
            }
            // Resolve label rows to the pc of the next instruction in the gene.
            for row in &mut assembly_rows {
                if row.kind != AssemblyRowKind::Label {
                    continue;
                }
                let Some(gene_index) = row.gene_index else {
                    continue;
                };
                let next_pc = source_map
                    .entries()
                    .iter()
                    .filter(|entry| {
                        entry.gene_index == gene_index
                            && entry.pc.is_some()
                            && entry.source_span.start >= row.source_span.end
                    })
                    .min_by_key(|entry| entry.source_span.start)
                    .and_then(|entry| entry.pc);
                if next_pc.is_some() {
                    row.pc = next_pc;
                }
            }
        }

        let assembly_status = ViewStatus::Available;
        let (raw_words_status, bit_fields_status) = match (&genome, &assembly_error) {
            (None, error) => {
                let reason = error
                    .clone()
                    .unwrap_or_else(|| "compiled genome is unavailable".to_string());
                (
                    ViewStatus::Unavailable {
                        reason: reason.clone(),
                    },
                    ViewStatus::Unavailable { reason },
                )
            }
            (Some(_), _) => {
                let raw = if source_map.is_verified() {
                    ViewStatus::Available
                } else {
                    ViewStatus::Partial {
                        reason: "source map is unverified; word-to-source links are unavailable"
                            .to_string(),
                    }
                };
                (raw, ViewStatus::Available)
            }
        };

        Self {
            source,
            cst,
            genome,
            assembly_error,
            source_map,
            genes,
            assembly_rows,
            words,
            gene_word_ranges,
            assembly_status,
            raw_words_status,
            bit_fields_status,
            selection: ExplorerSelection::default(),
        }
    }

    // -- basic accessors ---------------------------------------------------

    /// Assembly source text this explorer was built from.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Lossless CST of the source.
    pub fn cst(&self) -> &Cst {
        &self.cst
    }

    /// Parser-recovery syntax errors.
    pub fn parse_errors(&self) -> &[ParseError] {
        self.cst.errors()
    }

    /// Compiled genome, if assembly succeeded.
    pub fn genome(&self) -> Option<&Genome> {
        self.genome.as_ref()
    }

    /// Assembler error message when assembly failed.
    pub fn assembly_error(&self) -> Option<&str> {
        self.assembly_error.as_deref()
    }

    /// Verified/unverified source-to-word mapping.
    pub fn source_map(&self) -> &SourceMap {
        &self.source_map
    }

    /// True when the source map matched the compiled genome exactly.
    pub fn is_source_map_verified(&self) -> bool {
        self.source_map.is_verified()
    }

    /// Availability of the Assembly view.
    pub fn assembly_status(&self) -> &ViewStatus {
        &self.assembly_status
    }

    /// Availability of the Raw words view.
    pub fn raw_words_status(&self) -> &ViewStatus {
        &self.raw_words_status
    }

    /// Availability of the Bit-fields view.
    pub fn bit_fields_status(&self) -> &ViewStatus {
        &self.bit_fields_status
    }

    /// Gene metadata in gene order.
    pub fn genes(&self) -> &[ExplorerGene] {
        &self.genes
    }

    /// Assembly rows in source order.
    pub fn assembly_rows(&self) -> &[AssemblyRow] {
        &self.assembly_rows
    }

    /// Assembly row by index.
    pub fn assembly_row(&self, row_index: usize) -> Option<&AssemblyRow> {
        self.assembly_rows.get(row_index)
    }

    /// Assembly row by CST node index.
    pub fn assembly_row_for_node(&self, node_index: usize) -> Option<&AssemblyRow> {
        self.assembly_rows
            .iter()
            .find(|row| row.node_index == Some(node_index))
    }

    /// Number of compiled words across all genes.
    pub fn word_count(&self) -> usize {
        self.words.len()
    }

    /// Raw-word rows in gene/pc (global) order.
    pub fn words(&self) -> &[RawWordRow] {
        &self.words
    }

    /// Alias for [`Self::words`].
    pub fn raw_words(&self) -> &[RawWordRow] {
        &self.words
    }

    /// Raw-word row by global index.
    pub fn word(&self, word_index: usize) -> Option<&RawWordRow> {
        self.words.get(word_index)
    }

    /// Decoded word by global index.
    pub fn decoded_word(&self, word_index: usize) -> Option<&DecodedWord> {
        self.words.get(word_index).map(|row| &row.decoded)
    }

    /// Decoded bit fields for a global word index.
    pub fn bitfields_for_word(&self, word_index: usize) -> Option<&[BitField]> {
        self.decoded_word(word_index)
            .map(|decoded| decoded.fields.as_slice())
    }

    // -- cross-view mapping queries ---------------------------------------

    /// Global word indexes emitted by source instructions overlapping `span`.
    ///
    /// For an empty span, the instruction containing `span.start` is used.
    /// Returns an empty list when the source map is unverified.
    pub fn words_for_source_span(&self, span: SourceSpan) -> Vec<usize> {
        if !self.source_map.is_verified() {
            return Vec::new();
        }
        let mut out = BTreeSet::new();
        for row in &self.assembly_rows {
            if row.kind != AssemblyRowKind::Instruction || row.words.is_empty() {
                continue;
            }
            let matches = if span.is_empty() {
                row.source_span.contains_inclusive(span.start)
            } else {
                row.source_span.start < span.end && span.start < row.source_span.end
            };
            if matches {
                for &word in &row.words {
                    out.insert(word);
                }
            }
        }
        out.into_iter().collect()
    }

    /// Source span of the instruction/`.word` that produced a global word.
    pub fn source_for_word(&self, word_index: usize) -> Option<SourceSpan> {
        self.words
            .get(word_index)?
            .source
            .as_ref()
            .map(|source| source.source_span)
    }

    /// Full verified source link for a global word.
    pub fn word_source(&self, word_index: usize) -> Option<&WordSource> {
        self.words.get(word_index)?.source.as_ref()
    }

    /// Assembly row index linked to a global word.
    pub fn assembly_row_for_word(&self, word_index: usize) -> Option<usize> {
        self.words
            .get(word_index)?
            .source
            .as_ref()
            .map(|source| source.assembly_row)
    }

    /// Global word index for compiled instruction `(gene_index, pc)`.
    pub fn word_for_instruction(&self, gene_index: usize, pc: usize) -> Option<usize> {
        let range = self.gene_word_ranges.get(gene_index)?;
        let word = range.start.checked_add(pc)?;
        (word < range.end).then_some(word)
    }

    /// Compiled instruction identity for a global word index.
    pub fn instruction_for_word(&self, word_index: usize) -> Option<InstructionId> {
        let row = self.words.get(word_index)?;
        Some(InstructionId {
            gene_index: row.gene_index,
            pc: row.pc,
        })
    }

    /// All global words belonging to the source instruction covering
    /// `(gene_index, pc)` (its whole pseudo expansion), or the single word
    /// when the source link is unavailable.
    pub fn words_for_instruction(&self, gene_index: usize, pc: usize) -> Vec<usize> {
        let Some(word_index) = self.word_for_instruction(gene_index, pc) else {
            return Vec::new();
        };
        self.related_words(word_index)
    }

    /// All global words sharing the same source instruction as `word_index`.
    pub fn related_words(&self, word_index: usize) -> Vec<usize> {
        let Some(row) = self.words.get(word_index) else {
            return Vec::new();
        };
        if let Some(source) = &row.source
            && let Some(assembly_row) = self.assembly_rows.get(source.assembly_row)
            && assembly_row.words.contains(&word_index)
        {
            return assembly_row.words.clone();
        }
        vec![word_index]
    }

    /// Assembly row index covering a byte offset, preferring the deepest
    /// instruction/node span and falling back to a row on the same line.
    pub fn assembly_row_index_at_offset(&self, offset: usize) -> Option<usize> {
        if offset > self.source.len() {
            return None;
        }
        if let Some((index, _)) = self
            .assembly_rows
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                !row.source_span.is_empty() && row.source_span.contains_inclusive(offset)
            })
            .min_by_key(|(_, row)| row.source_span.len())
        {
            return Some(index);
        }
        let line = self.cst.line_index().line_of_offset(offset);
        self.assembly_rows.iter().position(|row| row.line == line)
    }

    // -- synchronized selection -------------------------------------------

    /// Current synchronized selection token.
    pub fn selection(&self) -> &ExplorerSelection {
        &self.selection
    }

    /// Clear the selection.
    pub fn clear_selection(&mut self) {
        self.selection = ExplorerSelection::default();
    }

    /// Select an Assembly row by row index.
    pub fn select_assembly_row(&mut self, row_index: usize) -> Option<ExplorerSelection> {
        let row = self.assembly_rows.get(row_index)?.clone();
        let mut selection = ExplorerSelection {
            assembly_node: row.node_index,
            assembly_row: Some(row_index),
            source_span: Some(row.source_span),
            source_line: Some(row.line),
            gene_index: row.gene_index,
            gene_name: row.gene_name.clone(),
            pc: None,
            word_index: None,
            bit_field: None,
        };
        if row.kind == AssemblyRowKind::Instruction {
            selection.pc = row.pc;
            selection.word_index = row.words.first().copied();
        }
        self.selection = selection.clone();
        Some(selection)
    }

    /// Select an Assembly row by CST node index.
    pub fn select_assembly_node(&mut self, node_index: usize) -> Option<ExplorerSelection> {
        let row_index = self
            .assembly_rows
            .iter()
            .position(|row| row.node_index == Some(node_index))?;
        self.select_assembly_row(row_index)
    }

    /// Select a raw word by global index.
    pub fn select_word(&mut self, word_index: usize) -> Option<ExplorerSelection> {
        let row = self.words.get(word_index)?;
        let mut selection = ExplorerSelection {
            assembly_node: None,
            assembly_row: None,
            source_span: None,
            source_line: None,
            gene_index: Some(row.gene_index),
            gene_name: Some(row.gene_name.clone()),
            pc: Some(row.pc),
            word_index: Some(word_index),
            bit_field: None,
        };
        if let Some(source) = &row.source {
            selection.assembly_node = Some(source.node_index);
            selection.assembly_row = Some(source.assembly_row);
            selection.source_span = Some(source.source_span);
            selection.source_line = Some(source.line);
        }
        self.selection = selection.clone();
        Some(selection)
    }

    /// Select the compiled instruction `(gene_index, pc)` and its word/mapping.
    pub fn select_instruction(
        &mut self,
        gene_index: usize,
        pc: usize,
    ) -> Option<ExplorerSelection> {
        let word_index = self.word_for_instruction(gene_index, pc)?;
        self.select_word(word_index)
    }

    /// Select the assembly row at a source byte offset.
    pub fn select_source(&mut self, offset: usize) -> Option<ExplorerSelection> {
        let row_index = self.assembly_row_index_at_offset(offset)?;
        self.select_assembly_row(row_index)
    }

    /// Select a bit field of a raw word.
    pub fn select_bitfield(
        &mut self,
        word_index: usize,
        field: BitFieldKind,
    ) -> Option<ExplorerSelection> {
        let mut selection = self.select_word(word_index)?;
        selection.bit_field = Some(field);
        self.selection = selection.clone();
        Some(selection)
    }

    /// Selected Assembly row index.
    pub fn selected_assembly_row(&self) -> Option<usize> {
        self.selection.assembly_row.or_else(|| {
            self.selection.assembly_node.and_then(|node| {
                self.assembly_rows
                    .iter()
                    .position(|row| row.node_index == Some(node))
            })
        })
    }

    /// Selected Assembly row.
    pub fn selected_assembly(&self) -> Option<&AssemblyRow> {
        self.selected_assembly_row()
            .and_then(|row| self.assembly_rows.get(row))
    }

    /// Selected CST node index.
    pub fn selected_assembly_node(&self) -> Option<usize> {
        self.selected_assembly().and_then(|row| row.node_index)
    }

    /// Selected source span.
    pub fn selected_source_span(&self) -> Option<SourceSpan> {
        self.selected_assembly()
            .map(|row| row.source_span)
            .or(self.selection.source_span)
    }

    /// Selected compiled instruction identity.
    pub fn selected_instruction(&self) -> Option<InstructionId> {
        self.selection.instruction()
    }

    /// Selected global word index.
    pub fn selected_word_index(&self) -> Option<usize> {
        self.selection.word_index
    }

    /// Selected raw-word row.
    pub fn selected_word(&self) -> Option<&RawWordRow> {
        self.selection
            .word_index
            .and_then(|index| self.words.get(index))
    }

    /// Selected bit-field kind.
    pub fn selected_bitfield(&self) -> Option<BitFieldKind> {
        self.selection.bit_field
    }

    /// Selected decoded bit-field data.
    pub fn selected_bitfield_data(&self) -> Option<&BitField> {
        let word_index = self.selection.word_index?;
        let field = self.selection.bit_field?;
        self.decoded_word(word_index)?.field(field)
    }

    /// All word indexes highlighted by the current selection.
    pub fn selected_words(&self) -> Vec<usize> {
        if let Some(word_index) = self.selection.word_index {
            return self.related_words(word_index);
        }
        if let Some(row_index) = self.selected_assembly_row()
            && let Some(row) = self.assembly_rows.get(row_index)
        {
            return row.words.clone();
        }
        Vec::new()
    }

    /// Selection flags (pseudo, `.word`, unknown opcode, word count, map).
    pub fn selection_flags(&self) -> SelectionFlags {
        let words = self.selected_words();
        let primary = self.selected_word();
        let any_unknown = words
            .iter()
            .filter_map(|index| self.words.get(*index))
            .any(|row| row.decoded.opcode.is_none());
        let primary_source = primary.and_then(|row| row.source.as_ref());
        SelectionFlags {
            is_pseudo_expansion: primary_source.is_some_and(|source| source.is_pseudo_expansion)
                || words.len() > 1,
            is_word_directive: primary_source.is_some_and(|source| source.is_word_directive),
            has_unknown_opcode: any_unknown,
            word_count: words.len(),
            source_map_verified: self.source_map.is_verified(),
        }
    }

    // -- guarded raw-word patching ----------------------------------------

    /// Patch a raw word by global index, returning edits and warnings without
    /// mutating any document.
    ///
    /// - single-word sources are rewritten to canonical mnemonic assembly when
    ///   the new word is canonically representable and the re-assembly guard
    ///   succeeds; otherwise a `.word 0xXXXXXXXX` directive is emitted;
    /// - patching any word of a multi-word pseudo-instruction rewrites the
    ///   whole source instruction span into one `.word` directive per word so
    ///   every sibling word is preserved exactly (reported with
    ///   [`PatchWarning::PseudoExpansionRewritten`]);
    /// - unknown opcodes are always preserved as `.word` with
    ///   [`PatchWarning::UnknownOpcode`];
    /// - the guard re-assembles the candidate source, verifies the source map
    ///   and checks that the target word equals `new_word` and all unrelated
    ///   words are unchanged.
    pub fn patch_word(
        &self,
        word_index: usize,
        new_word: u32,
    ) -> Result<PatchResult, ExplorerError> {
        self.patch_word_internal(word_index, None, new_word)
    }

    /// Same as [`Self::patch_word`] with an optimistic `expected_word` guard.
    pub fn patch_word_checked(
        &self,
        word_index: usize,
        expected_word: u32,
        new_word: u32,
    ) -> Result<PatchResult, ExplorerError> {
        self.patch_word_internal(word_index, Some(expected_word), new_word)
    }

    /// Patch one bit field of a raw word (`opcode/rd/ra/rb/imm14`).
    pub fn patch_word_field(
        &self,
        word_index: usize,
        field: BitFieldKind,
        raw_value: u32,
    ) -> Result<PatchResult, ExplorerError> {
        let row = self
            .words
            .get(word_index)
            .ok_or(ExplorerError::WordOutOfRange {
                word_index,
                word_count: self.words.len(),
            })?;
        if raw_value > field.max_raw() {
            return Err(ExplorerError::FieldValueOutOfRange {
                field,
                value: raw_value,
                max: field.max_raw(),
            });
        }
        let new_word = field.replace(row.raw_word, raw_value);
        self.patch_word(word_index, new_word)
    }

    /// Patch the signed `imm14` field (`-8192..=8191`) of a raw word.
    pub fn patch_imm14_signed(
        &self,
        word_index: usize,
        value: i32,
    ) -> Result<PatchResult, ExplorerError> {
        if !(IMM14_MIN..=IMM14_MAX).contains(&value) {
            return Err(ExplorerError::Imm14OutOfRange { value });
        }
        let raw = (value as i16 as u16 as u32) & IMM14_MASK;
        self.patch_word_field(word_index, BitFieldKind::Imm14, raw)
    }

    fn patch_word_internal(
        &self,
        word_index: usize,
        expected_word: Option<u32>,
        new_word: u32,
    ) -> Result<PatchResult, ExplorerError> {
        let row = self
            .words
            .get(word_index)
            .ok_or(ExplorerError::WordOutOfRange {
                word_index,
                word_count: self.words.len(),
            })?;
        if let Some(expected) = expected_word
            && row.raw_word != expected
        {
            return Err(ExplorerError::StaleWord {
                word_index,
                expected_word: expected,
                actual_word: row.raw_word,
            });
        }
        let source = row
            .source
            .clone()
            .ok_or(ExplorerError::WordNotMapped { word_index })?;
        let instruction = InstructionId {
            gene_index: row.gene_index,
            pc: row.pc,
        };
        let old_word = row.raw_word;
        let line_span = self
            .cst
            .line_index()
            .line_content_span(source.line)
            .unwrap_or(source.source_span);
        if old_word == new_word {
            return Ok(PatchResult {
                word_index,
                instruction,
                old_word,
                new_word,
                result_word: new_word,
                edits: Vec::new(),
                source_span: source.source_span,
                line: source.line,
                line_span,
                replacement: String::new(),
                used_word_directive: false,
                changed: false,
                validated: true,
                warnings: Vec::new(),
            });
        }
        let assembly_row = self
            .assembly_rows
            .get(source.assembly_row)
            .ok_or(ExplorerError::WordNotMapped { word_index })?;
        let gene_len = self
            .genome
            .as_ref()
            .and_then(|genome| genome.genes.get(row.gene_index))
            .map_or(0, |gene| gene.instructions.len());
        let new_instruction = Instruction::from_word(new_word);
        let mut warnings = Vec::new();
        if new_instruction.opcode().is_none() {
            warnings.push(PatchWarning::UnknownOpcode {
                opcode: new_instruction.raw_opcode(),
                raw_word: new_word,
            });
        }

        let (replacement, used_word_directive) = if source.source_word_count > 1 {
            let expansion = &assembly_row.words;
            if expansion.is_empty() || !expansion.contains(&word_index) {
                return Err(ExplorerError::WordNotMapped { word_index });
            }
            let indent = continuation_indent(&self.source, source.source_span.start);
            let mut lines = Vec::with_capacity(expansion.len());
            for &global_index in expansion {
                let word = if global_index == word_index {
                    new_word
                } else {
                    self.words
                        .get(global_index)
                        .map(|word| word.raw_word)
                        .ok_or(ExplorerError::WordNotMapped { word_index })?
                };
                lines.push(format!(".word {}", format_word_hex(word)));
            }
            warnings.push(PatchWarning::PseudoExpansionRewritten {
                word_count: expansion.len(),
                source_word_index: source.source_word_index,
            });
            (lines.join(&format!("\n{indent}")), true)
        } else {
            let decoded = decode_word_at(new_word, row.pc, gene_len);
            if let Some(text) = decoded.canonical_assembly(row.pc, gene_len) {
                if self
                    .validate_candidate(source.source_span, &text, word_index, new_word)
                    .is_ok()
                {
                    (text, false)
                } else {
                    warnings.push(PatchWarning::WordDirectiveRequired { raw_word: new_word });
                    (format!(".word {}", format_word_hex(new_word)), true)
                }
            } else {
                if decoded.opcode.is_some() {
                    warnings.push(PatchWarning::WordDirectiveRequired { raw_word: new_word });
                }
                (format!(".word {}", format_word_hex(new_word)), true)
            }
        };

        self.validate_candidate(source.source_span, &replacement, word_index, new_word)
            .map_err(|reason| ExplorerError::ValidationFailed {
                word_index,
                expected_word: new_word,
                reason,
            })?;

        let edits = vec![TextEdit::new(source.source_span, replacement.clone())];
        Ok(PatchResult {
            word_index,
            instruction,
            old_word,
            new_word,
            result_word: new_word,
            edits,
            source_span: source.source_span,
            line: source.line,
            line_span,
            replacement,
            used_word_directive,
            changed: true,
            validated: true,
            warnings,
        })
    }

    fn validate_candidate(
        &self,
        span: SourceSpan,
        replacement: &str,
        target_index: usize,
        expected_word: u32,
    ) -> Result<String, String> {
        if span.start > span.end
            || span.end > self.source.len()
            || !self.source.is_char_boundary(span.start)
            || !self.source.is_char_boundary(span.end)
        {
            return Err("patch span is out of bounds".to_string());
        }
        let mut candidate = String::with_capacity(self.source.len() + replacement.len());
        candidate.push_str(&self.source[..span.start]);
        candidate.push_str(replacement);
        candidate.push_str(&self.source[span.end..]);
        let genome = genome_assemble(&candidate)
            .map_err(|error| format!("patched source failed to assemble: {error}"))?;
        let cst = Parser::new().parse(&candidate);
        let map = SourceMap::build(&cst, Some(&genome));
        if !map.is_verified() {
            return Err("source map is unverified after patch".to_string());
        }
        let mut flat = Vec::new();
        for gene in &genome.genes {
            for instruction in &gene.instructions {
                flat.push(instruction.word());
            }
        }
        if flat.len() != self.words.len() {
            return Err(format!(
                "word count changed from {} to {}",
                self.words.len(),
                flat.len()
            ));
        }
        let actual = flat.get(target_index).copied();
        if actual != Some(expected_word) {
            return Err(format!(
                "word at index {target_index} is {}, expected {}",
                actual.map_or_else(|| "missing".to_string(), format_word_hex),
                format_word_hex(expected_word)
            ));
        }
        for (index, (word, row)) in flat.iter().zip(self.words.iter()).enumerate() {
            if index != target_index && *word != row.raw_word {
                return Err(format!(
                    "unrelated word {index} changed from {} to {}",
                    format_word_hex(row.raw_word),
                    format_word_hex(*word)
                ));
            }
        }
        Ok(candidate)
    }
}

fn assembly_error_text(error: &AsmError) -> String {
    error.to_string()
}

fn parsed_gene_name(cst: &Cst, gene_node_index: usize) -> String {
    for &child in cst.children(gene_node_index) {
        if cst
            .node(child)
            .is_some_and(|node| node.kind == CstNodeKind::GeneHeader)
            && let Some(text) = cst.node_text(child)
        {
            return text.split_whitespace().nth(1).unwrap_or("").to_string();
        }
    }
    String::new()
}

fn word_source_for_entry(
    entry: &InstructionMapEntry,
    cst: &Cst,
    node_to_row: &BTreeMap<usize, usize>,
    pc: usize,
) -> Option<WordSource> {
    let entry_pc = entry.pc?;
    let assembly_row = node_to_row.get(&entry.node_index).copied()?;
    let total = entry.expected_word_count.max(1);
    Some(WordSource {
        node_index: entry.node_index,
        assembly_row,
        source_span: entry.source_span,
        line: cst.line_index().line_of_offset(entry.source_span.start),
        source_word_index: pc.saturating_sub(entry_pc),
        source_word_count: total,
        is_word_directive: entry.is_word,
        is_pseudo_expansion: !entry.is_word && total > 1,
    })
}

fn continuation_indent(source: &str, span_start: usize) -> String {
    let line_start = source[..span_start.min(source.len())]
        .rfind('\n')
        .map_or(0, |index| index + 1);
    let leading: String = source[line_start..span_start.min(source.len())]
        .chars()
        .take_while(|ch| *ch == ' ' || *ch == '\t')
        .collect();
    if leading.is_empty() {
        "    ".to_string()
    } else {
        leading
    }
}

/// Parse a 32-bit raw word literal (`0x...` hex, `0b...` binary or decimal).
pub fn parse_word_literal(text: &str) -> Result<u32, ExplorerError> {
    let cleaned: String = text.trim().replace('_', "");
    if cleaned.is_empty() {
        return Err(ExplorerError::InvalidWordLiteral {
            text: text.to_string(),
        });
    }
    parse_unsigned_literal(&cleaned).ok_or_else(|| ExplorerError::InvalidWordLiteral {
        text: text.to_string(),
    })
}

/// Parse a bit-field value literal.
///
/// Unsigned fields accept `0x...` hex, `0b...` binary or decimal up to the
/// field maximum. `imm14` additionally accepts signed decimal `-8192..=8191`
/// (encoded as two's-complement 14-bit bits).
pub fn parse_field_literal(field: BitFieldKind, text: &str) -> Result<u32, ExplorerError> {
    let cleaned: String = text.trim().replace('_', "");
    if cleaned.is_empty() {
        return Err(ExplorerError::InvalidFieldLiteral {
            field,
            text: text.to_string(),
        });
    }
    if field == BitFieldKind::Imm14
        && let Some(rest) = cleaned.strip_prefix('-')
    {
        let magnitude = rest
            .parse::<i64>()
            .map_err(|_| ExplorerError::InvalidFieldLiteral {
                field,
                text: text.to_string(),
            })?;
        let value = -magnitude;
        if !(i64::from(IMM14_MIN)..=i64::from(IMM14_MAX)).contains(&value) {
            let clamped = value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
            return Err(ExplorerError::Imm14OutOfRange { value: clamped });
        }
        return Ok((value as i16 as u16 as u32) & IMM14_MASK);
    }
    let raw =
        parse_unsigned_literal(&cleaned).ok_or_else(|| ExplorerError::InvalidFieldLiteral {
            field,
            text: text.to_string(),
        })?;
    if raw > field.max_raw() {
        return Err(ExplorerError::FieldValueOutOfRange {
            field,
            value: raw,
            max: field.max_raw(),
        });
    }
    Ok(raw)
}

fn parse_unsigned_literal(text: &str) -> Option<u32> {
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        if hex.is_empty() {
            return None;
        }
        u32::from_str_radix(hex, 16).ok()
    } else if let Some(bin) = text.strip_prefix("0b").or_else(|| text.strip_prefix("0B")) {
        if bin.is_empty() {
            return None;
        }
        u32::from_str_radix(bin, 2).ok()
    } else {
        text.parse::<u32>().ok()
    }
}

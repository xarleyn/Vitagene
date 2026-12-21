//! Hover, signature help, go-to-definition and references for assembly
//! source (VIT-128).
//!
//! All features are headless and deterministic. They parse the current
//! document text through the lossless CST parser and only use public
//! `vitagene-genome` metadata (`InstructionDescriptor`, `Channel`,
//! `ScanChannel`, Q16.16 helpers). No UI state, filesystem, network or
//! floating point is involved.
//!
//! Unresolved, unknown and invalid tokens return `None` instead of guessed
//! information. Compiled `pc` addresses are only populated when the source
//! map is verified against a successful assembly.

use crate::document::EditorDocument;
use crate::syntax::SourceSpan;
use vitagene_genome::Opcode;

#[path = "hover/analysis.rs"]
mod analysis;
#[path = "hover/details.rs"]
mod details;
#[path = "hover/navigation.rs"]
mod navigation;
#[path = "hover/signature.rs"]
mod signature;

/// Hover information for a source range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hover {
    /// Source range covered by the hover.
    pub span: SourceSpan,
    /// Markdown/plain-text explanation.
    pub markdown: String,
}

impl Hover {
    /// Construct hover information.
    pub fn new(span: SourceSpan, markdown: impl Into<String>) -> Self {
        Self {
            span,
            markdown: markdown.into(),
        }
    }
}

/// Semantic kind of a hovered or resolved source element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SymbolKind {
    Opcode,
    Register,
    Channel,
    ScanChannel,
    Gene,
    Label,
    GeneActive,
    Number,
    Directive,
    Keyword,
    Constant,
    Unknown,
}

/// Hover result with its semantic kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoverInfo {
    /// Range and explanation shown by the UI.
    pub hover: Hover,
    /// Kind of element under the cursor.
    pub kind: SymbolKind,
}

impl HoverInfo {
    /// Source range covered by this hover.
    pub fn span(&self) -> SourceSpan {
        self.hover.span
    }

    /// Markdown explanation; alias for `self.hover.markdown`.
    pub fn markdown(&self) -> &str {
        &self.hover.markdown
    }
}

/// One operand or clause token in a signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureParameter {
    /// 0-based parameter index.
    pub index: usize,
    /// Short operand/clause name as shown in the signature.
    pub name: String,
    /// Expected value kind (register, channel, literal, ...).
    pub ty: String,
    /// Deterministic description of the operand.
    pub description: String,
    /// False for optional operands (for example the second `INC`/`DEC`
    /// operand or the optional `NONCODING` hex string).
    pub required: bool,
}

/// Signature help for the instruction or directive on the active line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureHelp {
    /// Canonical mnemonic or directive keyword.
    pub mnemonic: String,
    /// Full signature label (descriptor mnemonic plus operand shape).
    pub label: String,
    /// Short description of the instruction/directive.
    pub description: String,
    /// Parameters parsed from the shared descriptor or directive grammar.
    pub parameters: Vec<SignatureParameter>,
    /// Index of the parameter at the cursor, when valid.
    pub active_parameter: Option<usize>,
    /// Hint for the active parameter (name, type and requiredness).
    pub active_hint: Option<String>,
    /// Span of the operand token under the cursor, when available.
    pub active_span: Option<SourceSpan>,
    /// Span of the mnemonic/directive token.
    pub mnemonic_span: SourceSpan,
    /// Span of the signature prefix (mnemonic/directive through the cursor,
    /// excluding a trailing comment).
    pub signature_span: SourceSpan,
}

impl SignatureHelp {
    /// Active parameter metadata, when the cursor is on a valid parameter.
    pub fn active_parameter_info(&self) -> Option<&SignatureParameter> {
        self.active_parameter
            .and_then(|index| self.parameters.get(index))
    }

    /// Active parameter name, when available.
    pub fn active_parameter_name(&self) -> Option<&str> {
        self.active_parameter_info()
            .map(|parameter| parameter.name.as_str())
    }

    /// Requiredness of the active parameter, when available.
    pub fn active_parameter_required(&self) -> Option<bool> {
        self.active_parameter_info()
            .map(|parameter| parameter.required)
    }
}

/// Definition location for a label, gene or other navigable symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefinitionLocation {
    /// Source range of the definition token.
    pub span: SourceSpan,
    /// Name of the defined symbol.
    pub name: String,
    /// Semantic kind of the symbol.
    pub kind: SymbolKind,
    /// 1-based line number.
    pub line: usize,
    /// 1-based Unicode scalar column.
    pub column: usize,
    /// 1-based UTF-16 column.
    pub utf16_column: usize,
    /// 0-based UTF-16 offset in the document.
    pub utf16_offset: usize,
    /// 0-based gene index containing the definition.
    pub gene_index: Option<usize>,
    /// 0-based instruction ordinal in the enclosing gene when applicable.
    pub instruction_index: Option<usize>,
    /// Compiled word index in the gene, present only for a verified source
    /// map.
    pub pc: Option<usize>,
    /// True when the name has multiple valid definitions (for example
    /// duplicate gene names in VGEN v1).
    pub ambiguous: bool,
}

/// Kind of a symbol reference occurrence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReferenceKind {
    /// Jump target label use (`JMP label`, `JEQ label`, ...).
    Label,
    /// `EXPRESS`/`SILENCE` operand naming a gene.
    GeneName,
    /// `EXPRESS`/`SILENCE` operand addressing a gene by index.
    GeneIndex,
    /// Promoter `ACTIVE:<index>` condition source.
    GeneActive,
    /// Reference to a `CONST` pool entry.
    Constant,
}

/// One reference occurrence returned by go-to-references.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceLocation {
    /// Source range of the reference token.
    pub span: SourceSpan,
    /// Reference text as written (label or gene name, or numeric spelling).
    pub name: String,
    /// Reference occurrence kind.
    pub kind: ReferenceKind,
    /// 1-based line number.
    pub line: usize,
    /// 1-based Unicode scalar column.
    pub column: usize,
    /// 1-based UTF-16 column.
    pub utf16_column: usize,
    /// 0-based UTF-16 offset in the document.
    pub utf16_offset: usize,
    /// 0-based gene index containing the reference.
    pub gene_index: Option<usize>,
    /// 0-based instruction ordinal in the enclosing gene when applicable.
    pub instruction_index: Option<usize>,
    /// Compiled word index in the gene, present only for a verified source
    /// map.
    pub pc: Option<usize>,
    /// True when the reference name resolves to more than one definition.
    pub ambiguous: bool,
}

/// Hover, signature-help and navigation provider for assembly documents.
#[derive(Debug, Clone, Copy, Default)]
pub struct HoverProvider;

impl HoverProvider {
    /// Create a provider.
    pub const fn new() -> Self {
        Self
    }

    /// Resolve hover information at a byte offset in `document`.
    pub fn hover(&self, document: &EditorDocument, offset: usize) -> Option<Hover> {
        self.hover_info(document, offset).map(|info| info.hover)
    }

    /// Resolve hover information together with its semantic kind.
    pub fn hover_info(&self, document: &EditorDocument, offset: usize) -> Option<HoverInfo> {
        details::hover_info(document.source(), offset)
    }

    /// Compute signature help for the instruction or directive under
    /// `offset`.
    pub fn signature_help(
        &self,
        document: &EditorDocument,
        offset: usize,
    ) -> Option<SignatureHelp> {
        signature::signature_help(document.source(), offset)
    }

    /// First deterministic definition for the symbol at `offset`.
    pub fn definition(
        &self,
        document: &EditorDocument,
        offset: usize,
    ) -> Option<DefinitionLocation> {
        self.definitions(document, offset).into_iter().next()
    }

    /// All valid definitions for the symbol at `offset` in source order.
    ///
    /// Gene names are not unique in VGEN v1; duplicate definitions are all
    /// returned and marked `ambiguous`.
    pub fn definitions(&self, document: &EditorDocument, offset: usize) -> Vec<DefinitionLocation> {
        navigation::definitions(document.source(), offset)
    }

    /// All references for the symbol at `offset` in deterministic source
    /// order.
    pub fn references(&self, document: &EditorDocument, offset: usize) -> Vec<ReferenceLocation> {
        navigation::references(document.source(), offset, None)
    }

    /// References filtered to one occurrence kind.
    pub fn references_filtered(
        &self,
        document: &EditorDocument,
        offset: usize,
        kind: ReferenceKind,
    ) -> Vec<ReferenceLocation> {
        navigation::references(document.source(), offset, Some(kind))
    }
}

/// Default opcode execution cost in `u` (`1u = 256 raw fuel = 1/256 E`).
///
/// Mirrors `vitagene_genevm::config::default_opcode_cost_u` and the table in
/// `docs/isa-v1.md` §2. It is mirrored here because
/// `vitagene-genome-editor` intentionally depends only on the public APIs of
/// `vitagene-genome` and `vitagene-genome-lab`.
pub const fn default_opcode_cost_u(opcode: Opcode) -> u16 {
    const COST_1_U: u16 = 1;
    const COST_2_U: u16 = 2;
    const COST_3_U: u16 = 3;
    const COST_4_U: u16 = 4;

    match opcode {
        Opcode::Add
        | Opcode::Sub
        | Opcode::Min
        | Opcode::Max
        | Opcode::Cmp
        | Opcode::And
        | Opcode::Or
        | Opcode::Not
        | Opcode::Jmp
        | Opcode::Jeq
        | Opcode::Jne
        | Opcode::Jlt
        | Opcode::Jge
        | Opcode::Skip
        | Opcode::Halt
        | Opcode::Inc
        | Opcode::Dec => COST_1_U,
        Opcode::Mul
        | Opcode::Load
        | Opcode::Store
        | Opcode::Sense
        | Opcode::Move
        | Opcode::Rotate
        | Opcode::Thrust
        | Opcode::Absorb
        | Opcode::Synthesize
        | Opcode::Convert
        | Opcode::Emit
        | Opcode::Receive
        | Opcode::Attach
        | Opcode::Detach
        | Opcode::Transfer
        | Opcode::Replicate
        | Opcode::Divide
        | Opcode::Express
        | Opcode::Silence
        | Opcode::Repair
        | Opcode::Reinforce => COST_2_U,
        Opcode::Div
        | Opcode::Gradient
        | Opcode::Digest
        | Opcode::Puncture
        | Opcode::Exchange
        | Opcode::Integrate => COST_3_U,
        Opcode::Scan => COST_4_U,
    }
}

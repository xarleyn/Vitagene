//! Context-sensitive completion, snippets and headless popup controller
//! (VIT-127).
//!
//! The provider derives completion candidates from the shared ISA v1
//! [`InstructionDescriptor`] table (never from a duplicated opcode table) and
//! from the lossless CST (genes, labels and constant pool entries). It is
//! deterministic, headless and does not mutate the document: accepting an
//! item returns a [`CompletionAcceptance`] edit descriptor that the caller can
//! apply through [`EditorDocument::replace`].

use std::collections::BTreeSet;

use vitagene_genome::{
    Channel, CompareOp, InstructionDescriptor, MAX_PROMOTER_CONDITIONS, MUTATION_KIND_COUNT,
    Opcode, REGISTER_COUNT, ScanChannel, opcode_descriptors, parse_q16, validate_gene_name,
};

use crate::buffer::EditError;
use crate::document::EditorDocument;
use crate::syntax::{Cst, CstNodeKind, Parser, SourceSpan, Token, TokenKind};

#[path = "completion/snippet.rs"]
mod snippet;

pub use snippet::{
    ExpandedSnippet, SnippetScope, SnippetTemplate, TabStop, builtin_snippets, expand_snippet,
};

/// Maximum label length accepted by the assembly syntax (local to a gene).
const MAX_LABEL_LENGTH: usize = 64;
/// Number of 4-bit signal slots accepted by `RECEIVE` (`0..=15`).
const SIGNAL_SLOT_COUNT: usize = 16;
/// Tokens after `MUTATOR` before the nine weights: `FIDELITY <v> CROSSOVER
/// <v> WEIGHTS`.
const MUTATOR_WEIGHTS_PREFIX_TOKENS: usize = 5;
/// First header token after `GENE` and the gene name in the CST token stream.
const GENE_HEADER_ATTRIBUTE_START: usize = 2;
const HEADER_PRIORITY_KEYWORD: &str = "PRIORITY";
const HEADER_COST_KEYWORD: &str = "COST";
const HEADER_WHEN_KEYWORD: &str = "WHEN";

// Context priority: local symbols rank above opcodes, directives/keywords,
// snippets, registers and channels.
const PRIORITY_LOCAL_SYMBOL: i32 = 10;
const PRIORITY_OPCODE: i32 = 20;
const PRIORITY_CONSTANT: i32 = 22;
const PRIORITY_COMPARATOR: i32 = 25;
const PRIORITY_DIRECTIVE: i32 = 30;
const PRIORITY_KEYWORD: i32 = 32;
const PRIORITY_SNIPPET: i32 = 35;
const PRIORITY_REGISTER: i32 = 40;
const PRIORITY_CHANNEL: i32 = 45;
const PRIORITY_VALUE: i32 = 60;

const DEFAULT_PAGE_SIZE: usize = 10;

// Deterministic match scoring: exact match, prefix match, then fuzzy
// subsequence with penalties for the first match position and gaps.
const SCORE_EXACT: i32 = 0;
const SCORE_PREFIX: i32 = 1;
const SCORE_FUZZY_BASE: i32 = 10;
const SCORE_FUZZY_FIRST_WEIGHT: i32 = 2;
const SCORE_FUZZY_GAP_WEIGHT: i32 = 3;

/// Kind of one completion candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum CompletionItemKind {
    /// Top-level or body directive (`GENE`, `CONST`, `.word`, `END`).
    Directive,
    /// Language keyword (`WHEN`, `ALL`, `ANY`, `AND`, `OR`, ...).
    Keyword,
    /// Gene name or `ACTIVE:<index>` gene reference.
    Gene,
    /// Local label inside the current gene.
    Label,
    /// ISA v1 mnemonic from `InstructionDescriptor`.
    Opcode,
    /// General-purpose register `R0..R15`.
    Register,
    /// Named environmental/metabolic channel.
    Channel,
    /// Named `SCAN` kind.
    ScanChannel,
    /// Numeric or literal value candidate.
    #[default]
    Value,
    /// Constant-pool entry derived from CST `CONST` directives.
    Constant,
    /// Promoter comparator (`<`, `<=`, ...).
    Comparator,
    /// Snippet template with tab stops.
    Snippet,
}

/// Trigger mode for completion requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CompletionTrigger {
    /// Implicit popup while typing. An empty line without a prefix returns no
    /// candidates (preserves the scaffold contract and avoids popup noise).
    Automatic,
    /// Explicit invocation (for example Ctrl+Space), including empty lines.
    Explicit,
}

/// Coarse completion context at a byte offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CompletionContext {
    /// No completions (for example on an `END` line or after a finished line).
    None,
    /// Offset is inside a `;`/`//` comment.
    Comment,
    /// Offset is inside an unterminated string literal.
    StringLiteral,
    /// Top-level statement start outside a `GENE` block.
    TopLevel,
    /// `GENE <name>` name slot.
    GeneName,
    /// `GENE` header attribute slot (`PRIORITY`, `COST`, `WHEN`).
    GeneHeader,
    /// `GENE` header attribute value slot (numeric).
    GeneHeaderValue,
    /// First promoter slot after `WHEN` (`ALL`/`ANY`/source).
    PromoterStart,
    /// Promoter condition source slot (channel or `ACTIVE:<index>`).
    PromoterSource,
    /// Promoter comparison operator slot.
    PromoterComparator,
    /// Promoter threshold numeric slot.
    PromoterThreshold,
    /// Promoter `AND`/`OR` joiner slot.
    PromoterJoiner,
    /// Operand of a top-level directive (`CONST`, `NONCODING`, `MUTATOR`).
    DirectiveOperand,
    /// Gene body statement start (mnemonics, labels, `.word`, `END`).
    Statement,
    /// Instruction operand slot.
    Operand,
    /// Memory operand (`STORE Rsrc, [Rbase + imm]`).
    MemoryOperand,
    /// `LOAD` operand (`[Rbase + imm]`, `POOL[idx]`, `#imm`, literal).
    LoadOperand,
    /// Numeric-only value slot (threshold, priority, cost, index, immediate).
    Number,
}

/// One completion candidate.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompletionItem {
    /// Display label.
    pub label: String,
    /// Candidate kind.
    pub kind: CompletionItemKind,
    /// Optional detail text (for example an operand shape or category).
    pub detail: Option<String>,
    /// Optional longer documentation text.
    pub documentation: Option<String>,
    /// Text inserted when the item is accepted. For snippets this is the raw
    /// template with tab stops (`$1`, `${1:placeholder}`, `$0`).
    pub insert_text: String,
    /// Source byte range replaced by accepting the item (the typed prefix).
    pub replace_range: SourceSpan,
    /// Context priority (lower values rank earlier).
    pub priority: i32,
    /// Optional sort key overriding `label` for deterministic ordering.
    pub sort_text: Option<String>,
    /// Characters that commit/accept this item when typed.
    pub commit_chars: Vec<char>,
    /// True when `insert_text` is a snippet template.
    pub is_snippet: bool,
}

impl CompletionItem {
    /// Construct a completion item without detail text.
    pub fn new(label: impl Into<String>, insert_text: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            kind: CompletionItemKind::Value,
            detail: None,
            documentation: None,
            insert_text: insert_text.into(),
            replace_range: SourceSpan::empty(0),
            priority: PRIORITY_VALUE,
            sort_text: None,
            commit_chars: Vec::new(),
            is_snippet: false,
        }
    }

    /// Attach detail text.
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Attach documentation text.
    pub fn with_documentation(mut self, documentation: impl Into<String>) -> Self {
        self.documentation = Some(documentation.into());
        self
    }

    /// Set the candidate kind.
    pub const fn with_kind(mut self, kind: CompletionItemKind) -> Self {
        self.kind = kind;
        self
    }

    /// Set the replaced source range.
    pub const fn with_replace_range(mut self, replace_range: SourceSpan) -> Self {
        self.replace_range = replace_range;
        self
    }

    /// Set the context priority.
    pub const fn with_priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    /// Set an explicit sort key.
    pub fn with_sort_text(mut self, sort_text: impl Into<String>) -> Self {
        self.sort_text = Some(sort_text.into());
        self
    }

    /// Set commit characters.
    pub fn with_commit_chars(mut self, commit_chars: impl IntoIterator<Item = char>) -> Self {
        self.commit_chars = commit_chars.into_iter().collect();
        self
    }

    /// Mark the item as a snippet template.
    pub const fn with_snippet(mut self) -> Self {
        self.is_snippet = true;
        self
    }
}

/// Editor edit produced by accepting a completion item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionAcceptance {
    /// Source range replaced by the edit (the typed prefix).
    pub replace_range: SourceSpan,
    /// Ready-to-insert text (snippet templates are already expanded).
    pub text: String,
    /// Tab stops in post-edit document byte coordinates.
    pub tab_stops: Vec<TabStop>,
    /// Accepted item label.
    pub label: String,
    /// Accepted item kind.
    pub kind: CompletionItemKind,
}

impl CompletionAcceptance {
    /// Return the low-level `(range, text)` edit for editor-core callers.
    pub fn edit(&self) -> (SourceSpan, &str) {
        (self.replace_range, self.text.as_str())
    }

    /// First tab stop in acceptance order: positive indexes ascending, then
    /// `$0` (final cursor), then document order.
    pub fn first_tab_stop(&self) -> Option<&TabStop> {
        self.tab_stops
            .iter()
            .min_by_key(|stop| (stop.index == 0, stop.index, stop.span.start, stop.span.end))
    }

    /// Apply the edit through the editor-core document API.
    ///
    /// The provider and session themselves never mutate a document; this
    /// helper is an explicit caller action. On success the selection is moved
    /// to the first tab stop's placeholder (or a caret after the inserted
    /// text when the snippet has no tab stops) and the acceptance is returned
    /// with shifted ranges.
    pub fn apply(&self, document: &mut EditorDocument) -> Result<bool, EditError> {
        let changed = document.replace(self.replace_range, &self.text)?;
        let selection = self
            .first_tab_stop()
            .map(|stop| stop.span)
            .unwrap_or_else(|| {
                let caret = self.replace_range.start + self.text.len();
                SourceSpan::empty(caret)
            });
        document
            .buffer_mut()
            .set_selection(crate::buffer::Selection::new(
                selection.start,
                selection.end,
            ));
        Ok(changed)
    }
}

/// Motion for [`CompletionSession::move_selection`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SelectionMove {
    /// Select the previous item (wraps).
    Up,
    /// Select the next item (wraps).
    Down,
    /// Move one page up (wraps).
    PageUp,
    /// Move one page down (wraps).
    PageDown,
    /// Select the first item.
    Home,
    /// Select the last item.
    End,
}

/// Headless completion popup controller.
///
/// Holds all candidates for one completion context, the current filter text,
/// the visible ranked items and the selected index. It performs no I/O and
/// never mutates a document; `accept` returns an edit descriptor that the UI
/// applies through editor core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionSession {
    all_items: Vec<CompletionItem>,
    items: Vec<CompletionItem>,
    selected: usize,
    filter_text: String,
    page_size: usize,
    active: bool,
}

impl CompletionSession {
    /// Create a session from candidates with an empty filter.
    pub fn new(items: Vec<CompletionItem>) -> Self {
        Self::with_filter(items, "")
    }

    /// Create a session from candidates with an initial filter text.
    pub fn with_filter(items: Vec<CompletionItem>, filter: impl Into<String>) -> Self {
        let filter_text = filter.into();
        let visible = filter_completion_items(&items, &filter_text);
        let active = !visible.is_empty();
        Self {
            all_items: items,
            items: visible,
            selected: 0,
            filter_text,
            page_size: DEFAULT_PAGE_SIZE,
            active,
        }
    }

    /// True while the session has visible candidates and has not been
    /// cancelled.
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// All candidates in the current context before filtering.
    pub fn all_items(&self) -> &[CompletionItem] {
        &self.all_items
    }

    /// Visible items after filtering and deterministic ranking.
    pub fn items(&self) -> &[CompletionItem] {
        &self.items
    }

    /// Selected index into [`Self::items`] (0 when empty).
    pub const fn selected_index(&self) -> usize {
        self.selected
    }

    /// Current filter text.
    pub fn filter_text(&self) -> &str {
        &self.filter_text
    }

    /// Current page size used by page up/down motions.
    pub const fn page_size(&self) -> usize {
        self.page_size
    }

    /// Set the page size (clamped to at least 1).
    pub fn set_page_size(&mut self, page_size: usize) {
        self.page_size = page_size.max(1);
    }

    /// Selected item, if any.
    pub fn selected_item(&self) -> Option<&CompletionItem> {
        self.items.get(self.selected)
    }

    /// Detail of the selected item.
    pub fn current_detail(&self) -> Option<&str> {
        self.selected_item().and_then(|item| item.detail.as_deref())
    }

    /// Documentation of the selected item.
    pub fn current_documentation(&self) -> Option<&str> {
        self.selected_item()
            .and_then(|item| item.documentation.as_deref())
    }

    /// Update the filter text and recompute visible items deterministically.
    pub fn update_filter(&mut self, filter: impl Into<String>) {
        self.filter_text = filter.into();
        self.items = filter_completion_items(&self.all_items, &self.filter_text);
        self.selected = 0;
        self.active = !self.items.is_empty();
    }

    /// Select an explicit visible item index (clamped; no-op when empty).
    pub fn select(&mut self, index: usize) {
        if !self.items.is_empty() {
            self.selected = index.min(self.items.len() - 1);
        }
    }

    /// Move the selection deterministically with wrapping for directional
    /// motions; `Home`/`End` jump to the first/last item.
    pub fn move_selection(&mut self, motion: SelectionMove) {
        let len = self.items.len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        let current = self.selected.min(len - 1);
        let next = match motion {
            SelectionMove::Up => (current + len - 1) % len,
            SelectionMove::Down => (current + 1) % len,
            SelectionMove::PageUp => {
                let offset = self.page_size.min(len);
                (current + len - (offset % len)) % len
            }
            SelectionMove::PageDown => {
                let offset = self.page_size.min(len);
                (current + offset) % len
            }
            SelectionMove::Home => 0,
            SelectionMove::End => len - 1,
        };
        self.selected = next;
    }

    /// Accept the selected item and return an edit descriptor.
    ///
    /// Snippet templates are expanded into plain text with tab stops shifted
    /// to post-edit document coordinates. The document is not mutated.
    pub fn accept(&self) -> Option<CompletionAcceptance> {
        if !self.active {
            return None;
        }
        let item = self.selected_item()?;
        let base = item.replace_range.start;
        let (text, tab_stops) = if item.is_snippet {
            let expanded = expand_snippet(&item.insert_text);
            let stops = expanded
                .tab_stops
                .into_iter()
                .map(|mut stop| {
                    stop.span = SourceSpan::new(base + stop.span.start, base + stop.span.end);
                    stop
                })
                .collect();
            (expanded.text, stops)
        } else {
            (item.insert_text.clone(), Vec::new())
        };
        Some(CompletionAcceptance {
            replace_range: item.replace_range,
            text,
            tab_stops,
            label: item.label.clone(),
            kind: item.kind,
        })
    }

    /// Cancel/close the session, dropping all candidates.
    pub fn cancel(&mut self) {
        self.all_items.clear();
        self.items.clear();
        self.selected = 0;
        self.filter_text.clear();
        self.active = false;
    }
}

/// Case-insensitive deterministic match score; prefix matches rank above
/// fuzzy subsequence matches.
fn match_score(label: &str, query: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(SCORE_EXACT);
    }
    let label_lower = label.to_ascii_lowercase();
    let query_lower = query.to_ascii_lowercase();
    if label_lower == query_lower {
        return Some(SCORE_EXACT);
    }
    if label_lower.starts_with(&query_lower) {
        return Some(SCORE_PREFIX);
    }
    let mut search_from = 0usize;
    let mut first_match = None;
    let mut gaps = 0usize;
    let mut previous_end = 0usize;
    for ch in query_lower.chars() {
        let mut found = None;
        for (byte_index, candidate) in label_lower[search_from..].char_indices() {
            if candidate == ch {
                let absolute = search_from + byte_index;
                found = Some(absolute);
                break;
            }
        }
        let match_index = found?;
        if first_match.is_none() {
            first_match = Some(match_index);
        } else {
            gaps += match_index.saturating_sub(previous_end);
        }
        previous_end = match_index + ch.len_utf8();
        search_from = previous_end;
    }
    let first = first_match.unwrap_or(0) as i32;
    let penalty = i32::try_from(gaps).unwrap_or(i32::MAX / 2);
    Some(SCORE_FUZZY_BASE + first * SCORE_FUZZY_FIRST_WEIGHT + penalty * SCORE_FUZZY_GAP_WEIGHT)
}

/// Filter and deterministically rank completion items for `query`.
///
/// Matching is case-insensitive prefix first, then fuzzy subsequence. Order
/// is `(priority, match_score, sort_key, label)`; duplicate labels are removed
/// keeping the highest-ranked item.
pub fn filter_completion_items(items: &[CompletionItem], query: &str) -> Vec<CompletionItem> {
    let mut scored: Vec<(i32, &CompletionItem)> = Vec::new();
    for item in items {
        if let Some(score) = match_score(&item.label, query) {
            scored.push((score, item));
        }
    }
    scored.sort_by(|(score_a, item_a), (score_b, item_b)| {
        item_a
            .priority
            .cmp(&item_b.priority)
            .then_with(|| score_a.cmp(score_b))
            .then_with(|| {
                let key_a = item_a.sort_text.as_deref().unwrap_or(item_a.label.as_str());
                let key_b = item_b.sort_text.as_deref().unwrap_or(item_b.label.as_str());
                key_a.to_ascii_lowercase().cmp(&key_b.to_ascii_lowercase())
            })
            .then_with(|| {
                let key_a = item_a.sort_text.as_deref().unwrap_or(item_a.label.as_str());
                let key_b = item_b.sort_text.as_deref().unwrap_or(item_b.label.as_str());
                key_a.cmp(key_b)
            })
            .then_with(|| item_a.label.cmp(&item_b.label))
    });
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(scored.len());
    for (_, item) in scored {
        if seen.insert(item.label.clone()) {
            out.push(item.clone());
        }
    }
    out
}

impl CompletionProvider {
    /// Compute completions at a byte offset in `document` (implicit trigger).
    ///
    /// Returns no candidates on an empty line without a typed prefix or
    /// inside comments/strings; explicit popup invocation uses
    /// [`Self::complete_explicit`].
    pub fn complete(&self, document: &EditorDocument, offset: usize) -> Vec<CompletionItem> {
        self.complete_with_trigger(document, offset, CompletionTrigger::Automatic)
    }

    /// Compute completions for an explicit invocation (for example
    /// Ctrl+Space), including empty lines.
    pub fn complete_explicit(
        &self,
        document: &EditorDocument,
        offset: usize,
    ) -> Vec<CompletionItem> {
        self.complete_with_trigger(document, offset, CompletionTrigger::Explicit)
    }

    /// Compute completions with an explicit trigger mode.
    pub fn complete_with_trigger(
        &self,
        document: &EditorDocument,
        offset: usize,
        trigger: CompletionTrigger,
    ) -> Vec<CompletionItem> {
        let Some(analysis) = analyze_document(document, offset) else {
            return Vec::new();
        };
        apply_trigger_and_filter(analysis, trigger).1
    }

    /// Resolve the completion context at a byte offset without building
    /// candidate items.
    pub fn context_at(&self, document: &EditorDocument, offset: usize) -> CompletionContext {
        analyze_document(document, offset)
            .map(|analysis| analysis.context)
            .unwrap_or(CompletionContext::None)
    }

    /// Start a headless completion session at `offset` (implicit trigger).
    pub fn complete_session(&self, document: &EditorDocument, offset: usize) -> CompletionSession {
        self.start_session_with_trigger(document, offset, CompletionTrigger::Automatic)
    }

    /// Start a headless completion session at `offset` with an explicit
    /// trigger mode. The session keeps all context candidates so
    /// `update_filter` can narrow them without re-parsing.
    pub fn start_session_with_trigger(
        &self,
        document: &EditorDocument,
        offset: usize,
        trigger: CompletionTrigger,
    ) -> CompletionSession {
        let Some(analysis) = analyze_document(document, offset) else {
            return CompletionSession::new(Vec::new());
        };
        let context = analysis.context;
        let filter = analysis.prefix.clone();
        let replace_range = analysis.replace_range;
        let mut all = Vec::new();
        if !matches!(
            context,
            CompletionContext::None | CompletionContext::Comment | CompletionContext::StringLiteral
        ) && !(trigger == CompletionTrigger::Automatic
            && context == CompletionContext::TopLevel
            && filter.is_empty()
            && !analysis.has_line_tokens)
        {
            all = analysis.candidates;
            for item in &mut all {
                item.replace_range = replace_range;
            }
        }
        CompletionSession::with_filter(all, filter)
    }
}

/// Completion provider.
#[derive(Debug, Clone, Copy, Default)]
pub struct CompletionProvider;

impl CompletionProvider {
    /// Create a provider.
    pub const fn new() -> Self {
        Self
    }
}

struct Analysis {
    context: CompletionContext,
    prefix: String,
    replace_range: SourceSpan,
    candidates: Vec<CompletionItem>,
    has_line_tokens: bool,
}

fn analyze_document(document: &EditorDocument, offset: usize) -> Option<Analysis> {
    let source = document.source();
    if offset > source.len() {
        return None;
    }
    let cst = Parser::new().parse(source);
    Some(analyze(&cst, source, offset))
}

fn apply_trigger_and_filter(
    analysis: Analysis,
    trigger: CompletionTrigger,
) -> (CompletionContext, Vec<CompletionItem>) {
    let context = analysis.context;
    if matches!(
        context,
        CompletionContext::None | CompletionContext::Comment | CompletionContext::StringLiteral
    ) {
        return (context, Vec::new());
    }
    if trigger == CompletionTrigger::Automatic
        && context == CompletionContext::TopLevel
        && analysis.prefix.is_empty()
        && !analysis.has_line_tokens
    {
        return (context, Vec::new());
    }
    let replace_range = analysis.replace_range;
    let prefix = analysis.prefix;
    let mut candidates = analysis.candidates;
    for item in &mut candidates {
        item.replace_range = replace_range;
    }
    (context, filter_completion_items(&candidates, &prefix))
}

struct GeneSymbol {
    name: String,
    index: usize,
}

struct ConstantSymbol {
    index: usize,
    literal: String,
}

#[derive(Default)]
struct SymbolTable {
    genes: Vec<GeneSymbol>,
    labels: Vec<String>,
    constants: Vec<ConstantSymbol>,
}

fn analyze(cst: &Cst, source: &str, offset: usize) -> Analysis {
    let line_index = cst.line_index();
    let line_number = line_index.line_of_offset(offset);
    let Some(line_span) = line_index.line_content_span(line_number) else {
        return empty_analysis(CompletionContext::None, offset);
    };
    let caret = offset.clamp(line_span.start, line_span.end);
    let comment_hit = cst.tokens().iter().any(|token| {
        token.kind == TokenKind::Comment
            && token.span.start >= line_span.start
            && token.span.start < line_span.end
            && token.span.start < caret
            && caret <= token.span.end
    });
    if comment_hit {
        return empty_analysis(CompletionContext::Comment, caret);
    }
    let line_tokens: Vec<&Token> = cst
        .tokens()
        .iter()
        .filter(|token| {
            token.kind.is_significant()
                && token.span.start >= line_span.start
                && token.span.start < line_span.end
        })
        .collect();
    if inside_unterminated_string(&source[line_span.start..caret]) {
        return empty_analysis(CompletionContext::StringLiteral, caret);
    }

    let mut prefix_index: Option<usize> = None;
    for (index, token) in line_tokens.iter().enumerate() {
        if token.span.start < caret && caret <= token.span.end && is_prefix_capable(token.kind) {
            prefix_index = Some(index);
        }
    }
    let complete_tokens: Vec<&Token> = line_tokens
        .iter()
        .enumerate()
        .filter(|(index, token)| token.span.end <= caret && Some(*index) != prefix_index)
        .map(|(_, token)| *token)
        .collect();

    let mut prefix_start = caret;
    for (byte_index, ch) in source[line_span.start..caret].char_indices().rev() {
        if is_prefix_char(ch) {
            prefix_start = line_span.start + byte_index;
        } else {
            break;
        }
    }
    let prefix = source[prefix_start..caret].to_string();
    let replace_range = SourceSpan::new(prefix_start, caret);
    let has_line_tokens = !complete_tokens.is_empty()
        || !prefix.is_empty()
        || line_tokens.iter().any(|token| token.span.start < caret);

    let symbols = collect_symbols(cst, source, caret);
    let in_gene_body = collect_current_gene(cst, caret).is_some_and(|gene_index| {
        cst.node(gene_index)
            .is_some_and(|node| node.span.start < line_span.start)
    });
    let first_complete = complete_tokens.first().map(|token| token.text(source));
    let (context, candidates) =
        if first_complete.is_some_and(|text| text.eq_ignore_ascii_case("GENE")) {
            analyze_gene_header(&complete_tokens, source, &symbols)
        } else if in_gene_body {
            analyze_gene_body(&complete_tokens, source, &symbols)
        } else {
            analyze_top_level(&complete_tokens, source)
        };

    Analysis {
        context,
        prefix,
        replace_range,
        candidates,
        has_line_tokens,
    }
}

fn empty_analysis(context: CompletionContext, offset: usize) -> Analysis {
    Analysis {
        context,
        prefix: String::new(),
        replace_range: SourceSpan::empty(offset),
        candidates: Vec::new(),
        has_line_tokens: false,
    }
}

fn inside_unterminated_string(text: &str) -> bool {
    let mut quoted = false;
    let mut escaped = false;
    for ch in text.chars() {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            quoted = !quoted;
        }
    }
    quoted
}

fn is_prefix_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | ':' | '.' | '#')
}

fn is_prefix_capable(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Keyword
            | TokenKind::Identifier
            | TokenKind::Register
            | TokenKind::Number
            | TokenKind::Directive
            | TokenKind::Mnemonic
            | TokenKind::Channel
            | TokenKind::ScanChannel
            | TokenKind::Label
            | TokenKind::Comparator
            | TokenKind::GeneActive
            | TokenKind::Unknown
    )
}

fn collect_symbols(cst: &Cst, source: &str, offset: usize) -> SymbolTable {
    let mut table = SymbolTable::default();
    for (gene_index, (_, node)) in cst.nodes_of_kind(CstNodeKind::GeneHeader).enumerate() {
        let mut tokens = cst
            .tokens_in(node.span)
            .filter(|token| token.kind.is_significant());
        let _keyword = tokens.next();
        if let Some(name_token) = tokens.next() {
            let name = name_token.text(source);
            if validate_gene_name(name).is_ok() {
                table.genes.push(GeneSymbol {
                    name: name.to_string(),
                    index: gene_index,
                });
            }
        }
    }
    for (_, node) in cst.nodes_of_kind(CstNodeKind::Directive) {
        let mut tokens = cst
            .tokens_in(node.span)
            .filter(|token| token.kind.is_significant());
        let Some(head) = tokens.next() else {
            continue;
        };
        if !head.text(source).eq_ignore_ascii_case("CONST") {
            continue;
        }
        let Some(value) = tokens.next() else {
            continue;
        };
        let literal = value.text(source);
        if parse_q16(literal).is_ok() {
            table.constants.push(ConstantSymbol {
                index: table.constants.len(),
                literal: literal.to_string(),
            });
        }
    }
    if let Some(gene_node_index) = collect_current_gene(cst, offset)
        && let Some(gene_node) = cst.node(gene_node_index)
    {
        for (label_index, label_node) in cst.nodes_of_kind(CstNodeKind::Label) {
            if !gene_node.span.contains_span(label_node.span) {
                continue;
            }
            let Some(text) = cst.node_text(label_index) else {
                continue;
            };
            let Some(name) = text.trim().strip_suffix(':') else {
                continue;
            };
            if is_valid_label_name(name) && !table.labels.iter().any(|label| label == name) {
                table.labels.push(name.to_string());
            }
        }
    }
    table
}

fn collect_current_gene(cst: &Cst, offset: usize) -> Option<usize> {
    let mut best: Option<(usize, usize)> = None;
    for (index, node) in cst.nodes_of_kind(CstNodeKind::Gene) {
        if node.span.start > offset || node.span.end < offset {
            continue;
        }
        let len = node.span.len();
        let replace = match best {
            None => true,
            Some((best_len, best_index)) => {
                len < best_len || (len == best_len && index > best_index)
            }
        };
        if replace {
            best = Some((len, index));
        }
    }
    best.map(|(_, index)| index)
}

fn is_valid_label_name(name: &str) -> bool {
    if name.is_empty() || name.len() > MAX_LABEL_LENGTH {
        return false;
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn analyze_top_level(
    complete: &[&Token],
    source: &str,
) -> (CompletionContext, Vec<CompletionItem>) {
    let Some(first) = complete.first() else {
        return (CompletionContext::TopLevel, top_level_items());
    };
    let head = first.text(source);
    if head.eq_ignore_ascii_case("GENE") {
        return analyze_gene_header(complete, source, &SymbolTable::default());
    }
    if head.eq_ignore_ascii_case("CONST") || head.eq_ignore_ascii_case("NONCODING") {
        let context = if complete.len() == 1 {
            CompletionContext::DirectiveOperand
        } else {
            CompletionContext::None
        };
        return (context, Vec::new());
    }
    if head.eq_ignore_ascii_case("MUTATOR") {
        return analyze_mutator(complete);
    }
    if head.eq_ignore_ascii_case("END") {
        return (CompletionContext::None, Vec::new());
    }
    if first.kind == TokenKind::Directive {
        return (CompletionContext::None, Vec::new());
    }
    (CompletionContext::TopLevel, Vec::new())
}

fn analyze_mutator(complete: &[&Token]) -> (CompletionContext, Vec<CompletionItem>) {
    let after = complete.len().saturating_sub(1);
    match after {
        0 => (
            CompletionContext::DirectiveOperand,
            vec![keyword_item(
                "FIDELITY",
                "MUTATOR FIDELITY <q16.16>",
                "Mutation fidelity in Q16.16 range [0, 1].",
            )],
        ),
        1 => (CompletionContext::DirectiveOperand, Vec::new()),
        2 => (
            CompletionContext::DirectiveOperand,
            vec![keyword_item(
                "CROSSOVER",
                "MUTATOR CROSSOVER <u16>",
                "Crossover-hook weight of the mutator locus.",
            )],
        ),
        3 => (CompletionContext::DirectiveOperand, Vec::new()),
        4 => (
            CompletionContext::DirectiveOperand,
            vec![keyword_item(
                "WEIGHTS",
                "MUTATOR WEIGHTS <9 x u16>",
                "Nine unary mutation weights in canonical order.",
            )],
        ),
        value
            if (MUTATOR_WEIGHTS_PREFIX_TOKENS
                ..MUTATOR_WEIGHTS_PREFIX_TOKENS + MUTATION_KIND_COUNT)
                .contains(&value) =>
        {
            (CompletionContext::DirectiveOperand, Vec::new())
        }
        _ => (CompletionContext::None, Vec::new()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeaderState {
    Attribute,
    PriorityValue,
    CostValue,
    WhenStart,
    WhenSource,
    WhenComparator,
    WhenThreshold,
    WhenJoiner,
    WhenDone,
}

fn analyze_gene_header(
    complete: &[&Token],
    source: &str,
    symbols: &SymbolTable,
) -> (CompletionContext, Vec<CompletionItem>) {
    if complete.len() <= 1 {
        return (CompletionContext::GeneName, Vec::new());
    }
    let mut state = HeaderState::Attribute;
    let mut conditions = 0usize;
    for token in &complete[GENE_HEADER_ATTRIBUTE_START..] {
        let text = token.text(source);
        state = match state {
            HeaderState::Attribute => {
                if text.eq_ignore_ascii_case(HEADER_PRIORITY_KEYWORD) {
                    HeaderState::PriorityValue
                } else if text.eq_ignore_ascii_case(HEADER_COST_KEYWORD) {
                    HeaderState::CostValue
                } else if text.eq_ignore_ascii_case(HEADER_WHEN_KEYWORD) {
                    HeaderState::WhenStart
                } else {
                    HeaderState::Attribute
                }
            }
            HeaderState::PriorityValue | HeaderState::CostValue => HeaderState::Attribute,
            HeaderState::WhenStart => {
                if text.eq_ignore_ascii_case("ALL") || text.eq_ignore_ascii_case("ANY") {
                    HeaderState::WhenSource
                } else {
                    HeaderState::WhenComparator
                }
            }
            HeaderState::WhenSource => HeaderState::WhenComparator,
            HeaderState::WhenComparator => HeaderState::WhenThreshold,
            HeaderState::WhenThreshold => {
                conditions += 1;
                if conditions < MAX_PROMOTER_CONDITIONS {
                    HeaderState::WhenJoiner
                } else {
                    HeaderState::WhenDone
                }
            }
            HeaderState::WhenJoiner => HeaderState::WhenSource,
            HeaderState::WhenDone => HeaderState::WhenDone,
        };
    }
    match state {
        HeaderState::Attribute => (CompletionContext::GeneHeader, header_attribute_items()),
        HeaderState::PriorityValue | HeaderState::CostValue => {
            (CompletionContext::GeneHeaderValue, Vec::new())
        }
        HeaderState::WhenStart => (
            CompletionContext::PromoterStart,
            promoter_start_items(symbols),
        ),
        HeaderState::WhenSource => (
            CompletionContext::PromoterSource,
            promoter_source_items(symbols),
        ),
        HeaderState::WhenComparator => (CompletionContext::PromoterComparator, comparator_items()),
        HeaderState::WhenThreshold => (CompletionContext::PromoterThreshold, Vec::new()),
        HeaderState::WhenJoiner => (CompletionContext::PromoterJoiner, promoter_joiner_items()),
        HeaderState::WhenDone => (CompletionContext::None, Vec::new()),
    }
}

fn analyze_gene_body(
    complete: &[&Token],
    source: &str,
    symbols: &SymbolTable,
) -> (CompletionContext, Vec<CompletionItem>) {
    if complete.is_empty() {
        return (CompletionContext::Statement, statement_items());
    }
    let mut index = 0usize;
    if complete[0].kind == TokenKind::Label {
        index = 1;
        if index >= complete.len() {
            return (CompletionContext::Statement, statement_items());
        }
    }
    let head = complete[index];
    let text = head.text(source);
    if text.eq_ignore_ascii_case("END") {
        return (CompletionContext::None, Vec::new());
    }
    if text.eq_ignore_ascii_case(".word") || text.eq_ignore_ascii_case("WORD") {
        let context = if index + 1 >= complete.len() {
            CompletionContext::Number
        } else {
            CompletionContext::None
        };
        return (context, Vec::new());
    }
    if let Some(opcode) = Opcode::from_mnemonic(text) {
        let args: Vec<&Token> = complete[index + 1..]
            .iter()
            .copied()
            .filter(|token| !(token.kind == TokenKind::Punctuation && token.text(source) == ","))
            .collect();
        return analyze_operands(opcode, &args, source, symbols);
    }
    (CompletionContext::None, Vec::new())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OperandRole {
    Register,
    OptionalRegister,
    Value,
    Channel,
    ScanChannel,
    Label,
    GeneRef,
    Slot,
    Number,
    Arrow,
    Memory,
    Load,
}

fn opcode_roles(opcode: Opcode) -> &'static [OperandRole] {
    use OperandRole::{
        Arrow, Channel, GeneRef, Label, Load, Memory, Number, OptionalRegister, Register,
        ScanChannel, Slot, Value,
    };
    match opcode {
        Opcode::Add
        | Opcode::Sub
        | Opcode::Mul
        | Opcode::Div
        | Opcode::Min
        | Opcode::Max
        | Opcode::And
        | Opcode::Or => &[Register, Value, Value],
        Opcode::Cmp => &[Value, Value],
        Opcode::Not => &[Register, Value],
        Opcode::Jmp | Opcode::Jeq | Opcode::Jne | Opcode::Jlt | Opcode::Jge => &[Label],
        Opcode::Skip | Opcode::Halt | Opcode::Replicate | Opcode::Divide => &[],
        Opcode::Load => &[Register, Load],
        Opcode::Store => &[Register, Memory],
        Opcode::Inc | Opcode::Dec => &[Register, OptionalRegister],
        Opcode::Sense | Opcode::Gradient => &[Channel, Arrow, Register],
        Opcode::Scan => &[ScanChannel, Arrow, Register],
        Opcode::Move => &[Value, Value],
        Opcode::Rotate
        | Opcode::Thrust
        | Opcode::Attach
        | Opcode::Detach
        | Opcode::Repair
        | Opcode::Reinforce
        | Opcode::Puncture
        | Opcode::Exchange => &[Value],
        Opcode::Absorb | Opcode::Synthesize | Opcode::Emit => &[Channel, Value],
        Opcode::Convert => &[Value, Channel, Channel],
        Opcode::Receive => &[Slot, Arrow, Register],
        Opcode::Transfer => &[Value, Value, Channel],
        Opcode::Digest => &[Value, Value],
        Opcode::Express | Opcode::Silence => &[GeneRef],
        Opcode::Integrate => &[Number],
    }
}

fn analyze_operands(
    opcode: Opcode,
    args: &[&Token],
    source: &str,
    symbols: &SymbolTable,
) -> (CompletionContext, Vec<CompletionItem>) {
    let roles = opcode_roles(opcode);
    let mut token_index = 0usize;
    let mut role_index = 0usize;
    while role_index < roles.len() {
        let role = roles[role_index];
        match role {
            OperandRole::Arrow => {
                if token_index < args.len() {
                    token_index += 1;
                    role_index += 1;
                } else {
                    return (CompletionContext::Operand, arrow_items());
                }
            }
            OperandRole::Memory => match consume_memory_operand(args, &mut token_index, source) {
                MemoryProgress::Complete => role_index += 1,
                MemoryProgress::Expect(expectation) => return expectation.into_items(),
            },
            OperandRole::Load => {
                match consume_load_operand(args, &mut token_index, source, symbols) {
                    MemoryProgress::Complete => role_index += 1,
                    MemoryProgress::Expect(expectation) => return expectation.into_items(),
                }
            }
            simple => {
                if token_index < args.len() {
                    token_index += 1;
                    role_index += 1;
                } else {
                    return role_candidates(simple, symbols);
                }
            }
        }
    }
    (CompletionContext::Operand, Vec::new())
}

struct OperandExpectation {
    context: CompletionContext,
    items: Vec<CompletionItem>,
}

impl OperandExpectation {
    fn into_items(self) -> (CompletionContext, Vec<CompletionItem>) {
        (self.context, self.items)
    }
}

enum MemoryProgress {
    Complete,
    Expect(OperandExpectation),
}

fn consume_memory_operand(
    args: &[&Token],
    token_index: &mut usize,
    source: &str,
) -> MemoryProgress {
    if *token_index >= args.len() {
        return MemoryProgress::Expect(OperandExpectation {
            context: CompletionContext::MemoryOperand,
            items: memory_start_items(),
        });
    }
    if args[*token_index].text(source) != "[" {
        *token_index += 1;
        return MemoryProgress::Complete;
    }
    *token_index += 1;
    if *token_index >= args.len() {
        return MemoryProgress::Expect(OperandExpectation {
            context: CompletionContext::MemoryOperand,
            items: register_items(),
        });
    }
    *token_index += 1; // base register
    if *token_index < args.len() && matches!(args[*token_index].text(source), "+" | "-") {
        *token_index += 1;
        if *token_index >= args.len() {
            return MemoryProgress::Expect(OperandExpectation {
                context: CompletionContext::Number,
                items: Vec::new(),
            });
        }
        *token_index += 1; // offset
    }
    if *token_index < args.len() && args[*token_index].text(source) == "]" {
        *token_index += 1;
        return MemoryProgress::Complete;
    }
    if *token_index >= args.len() {
        return MemoryProgress::Expect(OperandExpectation {
            context: CompletionContext::MemoryOperand,
            items: memory_after_base_items(),
        });
    }
    *token_index += 1;
    MemoryProgress::Complete
}

fn consume_load_operand(
    args: &[&Token],
    token_index: &mut usize,
    source: &str,
    symbols: &SymbolTable,
) -> MemoryProgress {
    if *token_index >= args.len() {
        return MemoryProgress::Expect(OperandExpectation {
            context: CompletionContext::LoadOperand,
            items: load_start_items(symbols),
        });
    }
    let text = args[*token_index].text(source);
    if text == "[" {
        *token_index += 1;
        if *token_index >= args.len() {
            return MemoryProgress::Expect(OperandExpectation {
                context: CompletionContext::LoadOperand,
                items: register_items(),
            });
        }
        *token_index += 1; // base
        if *token_index < args.len() && matches!(args[*token_index].text(source), "+" | "-") {
            *token_index += 1;
            if *token_index >= args.len() {
                return MemoryProgress::Expect(OperandExpectation {
                    context: CompletionContext::Number,
                    items: Vec::new(),
                });
            }
            *token_index += 1; // offset
        }
        if *token_index < args.len() && args[*token_index].text(source) == "]" {
            *token_index += 1;
            return MemoryProgress::Complete;
        }
        if *token_index >= args.len() {
            return MemoryProgress::Expect(OperandExpectation {
                context: CompletionContext::LoadOperand,
                items: memory_after_base_items(),
            });
        }
        *token_index += 1;
        return MemoryProgress::Complete;
    }
    if text.eq_ignore_ascii_case("POOL") {
        *token_index += 1;
        if *token_index >= args.len() {
            return MemoryProgress::Expect(OperandExpectation {
                context: CompletionContext::LoadOperand,
                items: vec![keyword_item(
                    "[",
                    "POOL[<index>]",
                    "Open the constant-pool index bracket.",
                )],
            });
        }
        if args[*token_index].text(source) == "[" {
            *token_index += 1;
            if *token_index >= args.len() {
                return MemoryProgress::Expect(OperandExpectation {
                    context: CompletionContext::LoadOperand,
                    items: pool_index_items(symbols),
                });
            }
            *token_index += 1; // index
            if *token_index < args.len() && args[*token_index].text(source) == "]" {
                *token_index += 1;
                return MemoryProgress::Complete;
            }
            if *token_index >= args.len() {
                return MemoryProgress::Expect(OperandExpectation {
                    context: CompletionContext::LoadOperand,
                    items: vec![keyword_item(
                        "]",
                        "POOL[<index>]",
                        "Close the constant-pool index bracket.",
                    )],
                });
            }
            *token_index += 1;
            return MemoryProgress::Complete;
        }
        *token_index += 1;
        return MemoryProgress::Complete;
    }
    if text == "#" {
        *token_index += 1;
        if *token_index >= args.len() {
            return MemoryProgress::Expect(OperandExpectation {
                context: CompletionContext::Number,
                items: Vec::new(),
            });
        }
        *token_index += 1;
        return MemoryProgress::Complete;
    }
    *token_index += 1;
    MemoryProgress::Complete
}

fn role_candidates(
    role: OperandRole,
    symbols: &SymbolTable,
) -> (CompletionContext, Vec<CompletionItem>) {
    match role {
        OperandRole::Register | OperandRole::OptionalRegister | OperandRole::Value => {
            (CompletionContext::Operand, register_items())
        }
        OperandRole::Channel => (CompletionContext::Operand, channel_items()),
        OperandRole::ScanChannel => (CompletionContext::Operand, scan_channel_items()),
        OperandRole::Label => (CompletionContext::Operand, label_items(symbols)),
        OperandRole::GeneRef => (CompletionContext::Operand, gene_ref_items(symbols)),
        OperandRole::Slot => (CompletionContext::Operand, slot_items()),
        OperandRole::Number => (CompletionContext::Number, Vec::new()),
        OperandRole::Arrow => (CompletionContext::Operand, arrow_items()),
        OperandRole::Memory => (CompletionContext::MemoryOperand, memory_start_items()),
        OperandRole::Load => (CompletionContext::LoadOperand, load_start_items(symbols)),
    }
}

fn keyword_item(label: &str, detail: &str, documentation: &str) -> CompletionItem {
    CompletionItem::new(label, label)
        .with_kind(CompletionItemKind::Keyword)
        .with_detail(detail)
        .with_documentation(documentation)
        .with_priority(PRIORITY_KEYWORD)
        .with_commit_chars([' ', ','])
}

fn directive_item(label: &str, detail: &str, documentation: &str) -> CompletionItem {
    CompletionItem::new(label, label)
        .with_kind(CompletionItemKind::Directive)
        .with_detail(detail)
        .with_documentation(documentation)
        .with_priority(PRIORITY_DIRECTIVE)
        .with_commit_chars([' '])
}

fn snippet_item(template: SnippetTemplate) -> CompletionItem {
    CompletionItem::new(template.label, template.template)
        .with_kind(CompletionItemKind::Snippet)
        .with_detail(template.detail)
        .with_documentation(template.documentation)
        .with_priority(PRIORITY_SNIPPET)
        .with_snippet()
}

fn snippet_items(scope: SnippetScope) -> Vec<CompletionItem> {
    builtin_snippets()
        .iter()
        .copied()
        .filter(|template| template.scope == scope)
        .map(snippet_item)
        .collect()
}

fn top_level_items() -> Vec<CompletionItem> {
    let mut items = vec![
        directive_item(
            "GENE",
            "GENE <Name> [PRIORITY <i16>] [COST <q16.16>] [WHEN ...]",
            "Start a gene block; close it with END.",
        ),
        directive_item(
            "CONST",
            "CONST <q16.16>",
            "Append a Q16.16 literal to the genome constant pool.",
        ),
        directive_item(
            "NONCODING",
            "NONCODING <hex>",
            "Append a non-coding hex byte region to the genome.",
        ),
        directive_item(
            "MUTATOR",
            "MUTATOR FIDELITY <q16.16> CROSSOVER <u16> WEIGHTS <9 x u16>",
            "Declare the optional VGEN v2 mutator locus.",
        ),
    ];
    items.extend(snippet_items(SnippetScope::TopLevel));
    items
}

fn header_attribute_items() -> Vec<CompletionItem> {
    let mut items = vec![
        keyword_item(
            "PRIORITY",
            "PRIORITY <i16>",
            "Gene activation priority (default 0).",
        ),
        keyword_item(
            "COST",
            "COST <q16.16>",
            "Gene expression cost as non-negative Q16.16.",
        ),
        keyword_item(
            "WHEN",
            "WHEN [ALL|ANY] <source> <op> <threshold>",
            "Promoter condition; at most four conditions combined by AND or OR.",
        ),
    ];
    items.extend(snippet_items(SnippetScope::GeneHeader));
    items
}

fn channel_items() -> Vec<CompletionItem> {
    Channel::ALL
        .iter()
        .copied()
        .map(|channel| {
            CompletionItem::new(channel.name(), channel.name())
                .with_kind(CompletionItemKind::Channel)
                .with_detail(format!("channel {}", channel.as_u8()))
                .with_documentation(format!(
                    "Environmental/metabolic channel {} (index {}).",
                    channel.name(),
                    channel.as_u8()
                ))
                .with_priority(PRIORITY_CHANNEL)
                .with_sort_text(format!("{:02}", channel.as_u8()))
                .with_commit_chars([' ', ','])
        })
        .collect()
}

fn scan_channel_items() -> Vec<CompletionItem> {
    ScanChannel::ALL
        .iter()
        .copied()
        .map(|channel| {
            CompletionItem::new(channel.name(), channel.name())
                .with_kind(CompletionItemKind::ScanChannel)
                .with_detail(format!("scan kind {}", channel.as_u8()))
                .with_documentation(format!(
                    "SCAN kind {} (index {}; kinds 8..15 are reserved).",
                    channel.name(),
                    channel.as_u8()
                ))
                .with_priority(PRIORITY_CHANNEL)
                .with_sort_text(format!("{:02}", channel.as_u8()))
                .with_commit_chars([' ', ','])
        })
        .collect()
}

fn comparator_items() -> Vec<CompletionItem> {
    CompareOp::ALL
        .iter()
        .copied()
        .map(|op| {
            CompletionItem::new(op.symbol(), op.symbol())
                .with_kind(CompletionItemKind::Comparator)
                .with_detail(format!("comparator {}", op.symbol()))
                .with_documentation("Promoter comparison operator on Q16.16 values.")
                .with_priority(PRIORITY_COMPARATOR)
                .with_commit_chars([' '])
        })
        .collect()
}

fn promoter_start_items(symbols: &SymbolTable) -> Vec<CompletionItem> {
    let mut items = vec![
        keyword_item(
            "ALL",
            "WHEN ALL ...",
            "All promoter conditions must hold (conjunction).",
        ),
        keyword_item(
            "ANY",
            "WHEN ANY ...",
            "At least one promoter condition must hold (disjunction).",
        ),
    ];
    items.extend(promoter_source_items(symbols));
    items
}

fn promoter_source_items(symbols: &SymbolTable) -> Vec<CompletionItem> {
    let mut items = channel_items();
    for gene in &symbols.genes {
        items.push(
            CompletionItem::new(
                format!("ACTIVE:{}", gene.index),
                format!("ACTIVE:{}", gene.index),
            )
            .with_kind(CompletionItemKind::Gene)
            .with_detail(format!("gene {} (index {})", gene.name, gene.index))
            .with_documentation(format!(
                "Promoter source: active state of gene {} (index {}).",
                gene.name, gene.index
            ))
            .with_priority(PRIORITY_LOCAL_SYMBOL)
            .with_sort_text(format!("{:06}", gene.index))
            .with_commit_chars([' ', ',']),
        );
    }
    if let Some(template) = builtin_snippets()
        .iter()
        .copied()
        .find(|template| template.label == "ACTIVE:<gene>")
    {
        items.push(snippet_item(template));
    }
    items
}

fn promoter_joiner_items() -> Vec<CompletionItem> {
    let mut items = vec![
        keyword_item(
            "AND",
            "AND <source> <op> <threshold>",
            "Join promoter conditions with logical AND.",
        ),
        keyword_item(
            "OR",
            "OR <source> <op> <threshold>",
            "Join promoter conditions with logical OR.",
        ),
    ];
    for template in builtin_snippets().iter().copied() {
        if template.scope == SnippetScope::Promoter
            && (template.label.starts_with("AND") || template.label.starts_with("OR"))
        {
            items.push(snippet_item(template));
        }
    }
    items
}

fn opcode_item(descriptor: &InstructionDescriptor) -> CompletionItem {
    let documentation = format!(
        "{}\nSignature: {}\nEncoding: {}\nFlags: {}\nMemory: {}\nControl flow: {}",
        descriptor.description,
        descriptor.operands,
        descriptor.encoding,
        descriptor.flags.name(),
        descriptor.memory.name(),
        descriptor.control_flow.name()
    );
    CompletionItem::new(descriptor.mnemonic, descriptor.mnemonic)
        .with_kind(CompletionItemKind::Opcode)
        .with_detail(format!(
            "{} · {:?}",
            descriptor.operands, descriptor.category
        ))
        .with_documentation(documentation)
        .with_priority(PRIORITY_OPCODE)
        .with_commit_chars([' ', ','])
}

fn opcode_snippet_template(descriptor: &InstructionDescriptor) -> Option<String> {
    let roles = opcode_roles(descriptor.opcode);
    if roles.is_empty() {
        return None;
    }
    let mut out = String::from(descriptor.mnemonic);
    let mut next_index = 1u32;
    let mut previous: Option<OperandRole> = None;
    for &role in roles {
        if matches!(role, OperandRole::Arrow) {
            out.push_str(" -> ");
        } else {
            match previous {
                None => out.push(' '),
                Some(prev) if prev != OperandRole::Arrow => out.push_str(", "),
                Some(_) => {}
            }
        }
        match role {
            OperandRole::Arrow => {}
            OperandRole::Memory | OperandRole::Load => {
                let base = next_index;
                let offset = next_index + 1;
                next_index += 2;
                out.push_str(&format!("[${{{base}:R0}} + ${{{offset}:0}}]"));
            }
            OperandRole::Register | OperandRole::OptionalRegister | OperandRole::Value => {
                out.push_str(&format!("${{{next_index}:R0}}"));
                next_index += 1;
            }
            OperandRole::Channel => {
                out.push_str(&format!("${{{next_index}:{}}}", Channel::ALL[0].name()));
                next_index += 1;
            }
            OperandRole::ScanChannel => {
                out.push_str(&format!("${{{next_index}:{}}}", ScanChannel::ALL[0].name()));
                next_index += 1;
            }
            OperandRole::Label => {
                out.push_str(&format!("${{{next_index}:label}}"));
                next_index += 1;
            }
            OperandRole::GeneRef => {
                out.push_str(&format!("${{{next_index}:Name}}"));
                next_index += 1;
            }
            OperandRole::Slot | OperandRole::Number => {
                out.push_str(&format!("${{{next_index}:0}}"));
                next_index += 1;
            }
        }
        previous = Some(role);
    }
    Some(out)
}

fn opcode_snippet_item(descriptor: &InstructionDescriptor) -> Option<CompletionItem> {
    let template = opcode_snippet_template(descriptor)?;
    Some(
        CompletionItem::new(descriptor.operands, template)
            .with_kind(CompletionItemKind::Snippet)
            .with_detail(format!("snippet · {:?}", descriptor.category))
            .with_documentation(format!(
                "Insert {} with tab stops for its operands.",
                descriptor.mnemonic
            ))
            .with_priority(PRIORITY_SNIPPET)
            .with_snippet(),
    )
}

/// Expand the descriptor-driven operand template into ready-to-insert plain
/// assembly text (for example `ADD R0, R0, R0`, `SENSE NUTRIENTS -> R0` or
/// `HALT`). No local opcode table is involved: operands come from the shared
/// ISA descriptor and its operand-role schema.
pub fn opcode_instruction_template(descriptor: &InstructionDescriptor) -> String {
    opcode_snippet_template(descriptor)
        .map(|template| expand_snippet(&template).text)
        .unwrap_or_else(|| descriptor.mnemonic.to_string())
}

fn statement_items() -> Vec<CompletionItem> {
    let mut items = Vec::new();
    for descriptor in opcode_descriptors() {
        items.push(opcode_item(descriptor));
        if let Some(snippet) = opcode_snippet_item(descriptor) {
            items.push(snippet);
        }
    }
    items.push(directive_item(
        ".word",
        ".word <u32>",
        "Emit one raw 32-bit instruction word.",
    ));
    items.push(keyword_item("END", "END", "Close the current GENE block."));
    items.extend(snippet_items(SnippetScope::GeneBody));
    items
}

fn register_items() -> Vec<CompletionItem> {
    (0..REGISTER_COUNT)
        .map(|index| {
            let label = format!("R{index}");
            CompletionItem::new(label.clone(), label)
                .with_kind(CompletionItemKind::Register)
                .with_detail(format!("register R{index}"))
                .with_documentation(format!("General-purpose 32-bit Q16.16 register R{index}."))
                .with_priority(PRIORITY_REGISTER)
                .with_sort_text(format!("R{index:02}"))
                .with_commit_chars([' ', ',', ']'])
        })
        .collect()
}

fn label_items(symbols: &SymbolTable) -> Vec<CompletionItem> {
    symbols
        .labels
        .iter()
        .map(|label| {
            CompletionItem::new(label.clone(), label.clone())
                .with_kind(CompletionItemKind::Label)
                .with_detail("local label")
                .with_documentation(format!("Jump target label {label} in the current gene."))
                .with_priority(PRIORITY_LOCAL_SYMBOL)
                .with_commit_chars([' ', ','])
        })
        .collect()
}

fn gene_ref_items(symbols: &SymbolTable) -> Vec<CompletionItem> {
    symbols
        .genes
        .iter()
        .map(|gene| {
            CompletionItem::new(gene.name.clone(), gene.name.clone())
                .with_kind(CompletionItemKind::Gene)
                .with_detail(format!("gene index {}", gene.index))
                .with_documentation(format!(
                    "Gene {} (index {}); EXPRESS/SILENCE names must be unique.",
                    gene.name, gene.index
                ))
                .with_priority(PRIORITY_LOCAL_SYMBOL)
                .with_commit_chars([' ', ','])
        })
        .collect()
}

fn slot_items() -> Vec<CompletionItem> {
    (0..SIGNAL_SLOT_COUNT)
        .map(|slot| {
            let label = slot.to_string();
            CompletionItem::new(label.clone(), label)
                .with_kind(CompletionItemKind::Value)
                .with_detail(format!("signal slot {slot}"))
                .with_documentation(format!("Signal slot index {slot} (0..15) for RECEIVE."))
                .with_priority(PRIORITY_VALUE)
                .with_sort_text(format!("{slot:02}"))
                .with_commit_chars([' ', ','])
        })
        .collect()
}

fn arrow_items() -> Vec<CompletionItem> {
    vec![keyword_item(
        "->",
        "arrow separator",
        "Separates the source or slot from the destination register.",
    )]
}

fn memory_start_items() -> Vec<CompletionItem> {
    let mut items = vec![
        CompletionItem::new("[Rbase + imm]", "[${1:R0} + ${2:0}]")
            .with_kind(CompletionItemKind::Snippet)
            .with_detail("[Rbase + imm]")
            .with_documentation("Internal RAM access with base register and signed offset.")
            .with_priority(PRIORITY_SNIPPET)
            .with_snippet(),
    ];
    items.extend(register_items());
    items
}

fn memory_after_base_items() -> Vec<CompletionItem> {
    vec![
        CompletionItem::new("+ offset]", " + ${1:0}]")
            .with_kind(CompletionItemKind::Snippet)
            .with_detail("[Rbase + imm] offset")
            .with_documentation("Finish the memory operand with a signed offset and `]`.")
            .with_priority(PRIORITY_SNIPPET)
            .with_snippet(),
        keyword_item(
            "]",
            "close memory operand",
            "Close the `[Rbase + imm]` memory operand.",
        ),
    ]
}

fn load_start_items(symbols: &SymbolTable) -> Vec<CompletionItem> {
    let mut items = vec![
        CompletionItem::new("[Rbase + imm]", "[${1:R0} + ${2:0}]")
            .with_kind(CompletionItemKind::Snippet)
            .with_detail("[Rbase + imm]")
            .with_documentation("Load from internal RAM.")
            .with_priority(PRIORITY_SNIPPET)
            .with_snippet(),
        CompletionItem::new("POOL[idx]", "POOL[${1:0}]")
            .with_kind(CompletionItemKind::Snippet)
            .with_detail("POOL[idx]")
            .with_documentation("Load from the genome constant pool.")
            .with_priority(PRIORITY_SNIPPET)
            .with_snippet(),
        CompletionItem::new("#imm", "#${1:0}")
            .with_kind(CompletionItemKind::Snippet)
            .with_detail("#imm")
            .with_documentation("Load a signed 14-bit immediate shifted into Q16.16.")
            .with_priority(PRIORITY_SNIPPET)
            .with_snippet(),
        CompletionItem::new("literal", "${1:0.0}")
            .with_kind(CompletionItemKind::Snippet)
            .with_detail("Q16.16 literal")
            .with_documentation("Load a Q16.16 literal through the assembler pseudo-instruction.")
            .with_priority(PRIORITY_SNIPPET)
            .with_snippet(),
    ];
    for constant in &symbols.constants {
        let label = format!("POOL[{}]", constant.index);
        items.push(
            CompletionItem::new(label.clone(), label)
                .with_kind(CompletionItemKind::Constant)
                .with_detail(format!("constant {}", constant.literal))
                .with_documentation(format!(
                    "Constant-pool entry {} = {}.",
                    constant.index, constant.literal
                ))
                .with_priority(PRIORITY_CONSTANT)
                .with_sort_text(format!("{:06}", constant.index)),
        );
    }
    items
}

fn pool_index_items(symbols: &SymbolTable) -> Vec<CompletionItem> {
    symbols
        .constants
        .iter()
        .map(|constant| {
            let index = constant.index.to_string();
            CompletionItem::new(index.clone(), index)
                .with_kind(CompletionItemKind::Value)
                .with_detail(format!("constant {}", constant.literal))
                .with_documentation(format!(
                    "Constant-pool index {} (value {}).",
                    constant.index, constant.literal
                ))
                .with_priority(PRIORITY_CONSTANT)
                .with_sort_text(format!("{:06}", constant.index))
                .with_commit_chars([']'])
        })
        .collect()
}

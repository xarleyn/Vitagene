//! Concrete syntax tree placeholder for assembly source.

use super::token::SourceSpan;

/// Kind of a concrete syntax tree node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CstNodeKind {
    /// Document root.
    Root,
    /// `GENE ... END` block.
    Gene,
    /// `WHEN ...` promoter clause.
    Promoter,
    /// One instruction or `.word` pseudo-instruction.
    Instruction,
    /// Label definition.
    Label,
    /// Top-level directive (`CONST`, `NONCODING`).
    Directive,
    /// Comment line.
    Comment,
    /// Syntax error node preserving invalid source text.
    Error,
}

/// One concrete syntax tree node with its source extent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CstNode {
    /// Node kind.
    pub kind: CstNodeKind,
    /// Source byte range covered by the node.
    pub span: SourceSpan,
}

impl CstNode {
    /// Construct a CST node.
    pub const fn new(kind: CstNodeKind, span: SourceSpan) -> Self {
        Self { kind, span }
    }
}

/// Flat scaffold representation of a concrete syntax tree.
///
/// VIT-124 may introduce hierarchy/child links; callers use [`Cst::nodes`] and
/// [`Cst::is_empty`] today.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Cst {
    nodes: Vec<CstNode>,
}

impl Cst {
    /// Construct a tree from nodes.
    pub fn new(nodes: Vec<CstNode>) -> Self {
        Self { nodes }
    }

    /// Empty tree.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Nodes in source order.
    pub fn nodes(&self) -> &[CstNode] {
        &self.nodes
    }

    /// Number of nodes.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// True when the tree has no nodes.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}

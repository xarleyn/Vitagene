//! Mutation records, kinds, typed provenance edges and lineage-level identifiers.

use std::fmt;

use vitagene_core::{CellId, GenomeId, Tick};

/// Canonical BLAKE3-sized digest of an interned genome (optional metadata).
pub type GenomeDigest = [u8; 32];

/// Stable identifier of a lineage.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LineageId(pub u64);

impl LineageId {
    /// Creates a lineage identifier from its raw value.
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// Returns the raw numeric value.
    pub const fn raw(self) -> u64 {
        self.0
    }
}

impl fmt::Display for LineageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Stable identifier of one lineage event/occurrence.
///
/// The identifier distinguishes repeated independent occurrences that produce
/// the same interned [`GenomeId`] (convergent mutations, repeated HGT
/// acquisitions, repeated injections, ...).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LineageEventId(pub u64);

impl LineageEventId {
    /// Creates a lineage event identifier from its raw value.
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// Returns the raw numeric value.
    pub const fn raw(self) -> u64 {
        self.0
    }
}

impl fmt::Display for LineageEventId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Kind of one typed provenance edge between genomes.
///
/// Vertical edges (`VerticalMutation`, `Replication`, `Crossover`) contribute
/// to `birth_depth`; `HorizontalTransfer` fragment edges and `UserInjection`
/// edges are non-vertical and never increase `birth_depth`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EdgeKind {
    /// Vertical mutation/replication inheritance from one parent genome.
    VerticalMutation,
    /// Vertical cell replication/division without a genomic change.
    Replication,
    /// Vertical crossover/recombination from two vertical parents.
    Crossover,
    /// Horizontal gene transfer fragment edge (non-vertical provenance).
    HorizontalTransfer,
    /// Explicit user/lab injection provenance edge (non-vertical).
    UserInjection,
}

impl EdgeKind {
    /// Every edge kind in canonical declaration order.
    pub const ALL: [EdgeKind; 5] = [
        EdgeKind::VerticalMutation,
        EdgeKind::Replication,
        EdgeKind::Crossover,
        EdgeKind::HorizontalTransfer,
        EdgeKind::UserInjection,
    ];

    /// Stable snake_case name for persistence and display.
    pub const fn as_str(self) -> &'static str {
        match self {
            EdgeKind::VerticalMutation => "vertical_mutation",
            EdgeKind::Replication => "replication",
            EdgeKind::Crossover => "crossover",
            EdgeKind::HorizontalTransfer => "horizontal_transfer",
            EdgeKind::UserInjection => "user_injection",
        }
    }

    /// Alias for [`EdgeKind::as_str`].
    pub const fn name(self) -> &'static str {
        self.as_str()
    }

    /// Parses a stable name produced by [`EdgeKind::as_str`].
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == name)
    }

    /// Returns `true` for vertical inheritance edges that advance birth depth.
    pub const fn is_vertical(self) -> bool {
        matches!(
            self,
            EdgeKind::VerticalMutation | EdgeKind::Replication | EdgeKind::Crossover
        )
    }

    /// Returns `true` for horizontal transfer fragment edges.
    pub const fn is_hgt(self) -> bool {
        matches!(self, EdgeKind::HorizontalTransfer)
    }

    /// Returns `true` for explicit user-injection edges.
    pub const fn is_injection(self) -> bool {
        matches!(self, EdgeKind::UserInjection)
    }
}

impl fmt::Display for EdgeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Typed provenance edge stored on a child record.
///
/// Both parent and child identifiers are carried so exported records are fully
/// self-describing and canonicalized independently of input order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LineageEdge {
    /// Parent genome identifier.
    pub parent_genome_id: GenomeId,
    /// Child genome identifier (equals the owning record's `genome_id`).
    pub child_genome_id: GenomeId,
    /// Typed relationship kind.
    pub kind: EdgeKind,
}

impl LineageEdge {
    /// Creates a typed provenance edge.
    pub const fn new(
        parent_genome_id: GenomeId,
        child_genome_id: GenomeId,
        kind: EdgeKind,
    ) -> Self {
        Self {
            parent_genome_id,
            child_genome_id,
            kind,
        }
    }

    /// Returns `true` when this is a vertical inheritance edge.
    pub const fn is_vertical(self) -> bool {
        self.kind.is_vertical()
    }
}

/// All mutation kinds from `docs/04-cell-and-genevm.md`, plus origin kinds.
///
/// The string names returned by [`MutationKind::as_str`] are stable and are
/// part of the record contract used by snapshots and UI/debug output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MutationKind {
    /// A founding genome introduced into the world (no parents, depth 0).
    Founder,
    /// A root origin genome not produced by a mutation (no parents, depth 0).
    Root,
    /// Point mutation: changes a single bit/argument.
    Point,
    /// Substitution: replaces an instruction.
    Substitution,
    /// Insertion: inserts a new instruction.
    Insertion,
    /// Deletion: removes an instruction.
    Deletion,
    /// Duplication of a whole gene.
    DuplicationGene,
    /// Duplication of a genome segment.
    DuplicationSegment,
    /// Inversion of a genome segment.
    Inversion,
    /// Translocation: moves a genome segment.
    Translocation,
    /// Crossover: mixes two compatible genomes.
    Crossover,
    /// Regulatory mutation: changes a gene's activation/promoter conditions.
    Regulatory,
    /// Horizontal gene transfer (`EXCHANGE`/`INTEGRATE`).
    HorizontalTransfer,
    /// Whole-genome duplication.
    GenomeDuplication,
    /// Explicit user/lab genome injection (origin, depth 0).
    UserInjection,
}

impl MutationKind {
    /// Every mutation kind in canonical declaration order.
    pub const ALL: [MutationKind; 15] = [
        MutationKind::Founder,
        MutationKind::Root,
        MutationKind::Point,
        MutationKind::Substitution,
        MutationKind::Insertion,
        MutationKind::Deletion,
        MutationKind::DuplicationGene,
        MutationKind::DuplicationSegment,
        MutationKind::Inversion,
        MutationKind::Translocation,
        MutationKind::Crossover,
        MutationKind::Regulatory,
        MutationKind::HorizontalTransfer,
        MutationKind::GenomeDuplication,
        MutationKind::UserInjection,
    ];

    /// Stable snake_case name for persistence and display.
    pub const fn as_str(self) -> &'static str {
        match self {
            MutationKind::Founder => "founder",
            MutationKind::Root => "root",
            MutationKind::Point => "point",
            MutationKind::Substitution => "substitution",
            MutationKind::Insertion => "insertion",
            MutationKind::Deletion => "deletion",
            MutationKind::DuplicationGene => "duplication_gene",
            MutationKind::DuplicationSegment => "duplication_segment",
            MutationKind::Inversion => "inversion",
            MutationKind::Translocation => "translocation",
            MutationKind::Crossover => "crossover",
            MutationKind::Regulatory => "regulatory",
            MutationKind::HorizontalTransfer => "horizontal_transfer",
            MutationKind::GenomeDuplication => "genome_duplication",
            MutationKind::UserInjection => "user_injection",
        }
    }

    /// Alias for [`MutationKind::as_str`].
    pub const fn name(self) -> &'static str {
        self.as_str()
    }

    /// Parses a stable name produced by [`MutationKind::as_str`].
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == name)
    }

    /// Returns `true` for origin kinds that must not have parents.
    pub const fn is_origin(self) -> bool {
        matches!(
            self,
            MutationKind::Founder | MutationKind::Root | MutationKind::UserInjection
        )
    }

    /// Default edge kind implied by a mutation kind for simple one-parent edges.
    pub const fn edge_kind(self) -> EdgeKind {
        match self {
            MutationKind::Crossover => EdgeKind::Crossover,
            MutationKind::HorizontalTransfer => EdgeKind::HorizontalTransfer,
            MutationKind::UserInjection => EdgeKind::UserInjection,
            _ => EdgeKind::VerticalMutation,
        }
    }
}

impl fmt::Display for MutationKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Observed fate of a genome/lineage record.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LineageFate {
    /// The genome still exists in the living population.
    #[default]
    Extant,
    /// No living cell carries the genome.
    Extinct,
    /// The genome became fixed in its lineage/population.
    Fixed,
}

impl LineageFate {
    /// Stable snake_case name.
    pub const fn as_str(self) -> &'static str {
        match self {
            LineageFate::Extant => "extant",
            LineageFate::Extinct => "extinct",
            LineageFate::Fixed => "fixed",
        }
    }

    /// Alias for [`LineageFate::as_str`].
    pub const fn name(self) -> &'static str {
        self.as_str()
    }

    /// Parses a stable fate name.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "extant" => Some(LineageFate::Extant),
            "extinct" => Some(LineageFate::Extinct),
            "fixed" => Some(LineageFate::Fixed),
            _ => None,
        }
    }
}

impl fmt::Display for LineageFate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One occurrence/node in the lineage DAG.
///
/// `parent_genome_ids` contains **vertical** parents only and is kept in
/// ascending canonical order. `edges` contains all incoming typed provenance
/// edges (both vertical and HGT/injection) sorted by
/// `(parent_genome_id, kind, child_genome_id)`. Origin records
/// (`Founder`/`Root`/`UserInjection`) have no parents/edges and depth 0.
///
/// `birth_depth` is `max(depth of vertical parents) + 1`; HGT and injection
/// edges never contribute. An endpoint with only non-vertical edges has depth
/// 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutationRecord {
    /// Unique identifier of this event occurrence.
    pub event_id: LineageEventId,
    /// Identifier of the new genome produced or introduced by this record.
    pub genome_id: GenomeId,
    /// Vertical parents only (one or two), sorted ascending.
    pub parent_genome_ids: Vec<GenomeId>,
    /// All incoming typed provenance edges, sorted canonically.
    pub edges: Vec<LineageEdge>,
    /// Kind of event that produced the genome.
    pub mutation_kind: MutationKind,
    /// Tick at which the genome appeared.
    pub tick: Tick,
    /// Cell in which the change occurred (or that received the founder).
    pub cell_id: CellId,
    /// Lineage tag supplied by the caller.
    pub lineage_id: LineageId,
    /// Founder/root/injection = 0; vertical child = max(vertical parent depth) + 1.
    pub birth_depth: u32,
    /// Observable fate of the genome.
    pub fate: LineageFate,
    /// Optional canonical genome digest.
    pub genome_digest: Option<GenomeDigest>,
}

impl MutationRecord {
    /// Returns `true` if this record is an origin (founder/root/injection) node.
    pub fn is_origin(&self) -> bool {
        self.mutation_kind.is_origin()
    }

    /// Vertical parent identifiers (same as `parent_genome_ids`).
    pub fn vertical_parent_ids(&self) -> &[GenomeId] {
        &self.parent_genome_ids
    }

    /// Incoming typed provenance edges.
    pub fn incoming_edges(&self) -> &[LineageEdge] {
        &self.edges
    }

    /// Returns vertical incoming edges.
    pub fn vertical_edges(&self) -> Vec<LineageEdge> {
        self.edges
            .iter()
            .copied()
            .filter(|edge| edge.kind.is_vertical())
            .collect()
    }

    /// Returns horizontal-transfer incoming edges.
    pub fn hgt_edges(&self) -> Vec<LineageEdge> {
        self.edges
            .iter()
            .copied()
            .filter(|edge| edge.kind.is_hgt())
            .collect()
    }

    /// Returns all parent identifiers (vertical + non-vertical), sorted unique.
    pub fn all_parent_ids(&self) -> Vec<GenomeId> {
        let mut ids: Vec<GenomeId> = self
            .edges
            .iter()
            .map(|edge| edge.parent_genome_id)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }
}

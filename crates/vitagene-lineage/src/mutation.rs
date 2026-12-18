//! Mutation records, kinds, and lineage-level identifiers.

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
}

impl MutationKind {
    /// Every mutation kind in canonical declaration order.
    pub const ALL: [MutationKind; 14] = [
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
        matches!(self, MutationKind::Founder | MutationKind::Root)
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

/// One node in the lineage DAG.
///
/// `parent_genome_ids` is kept in ascending canonical order; origin records
/// (`Founder`/`Root`) have no parents, all other kinds have one or two parents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutationRecord {
    /// Identifier of the new genome produced or introduced by this record.
    pub genome_id: GenomeId,
    /// One parent (asexual) or two parents (crossover/HGT), sorted ascending.
    pub parent_genome_ids: Vec<GenomeId>,
    /// Kind of event that produced the genome.
    pub mutation_kind: MutationKind,
    /// Tick at which the genome appeared.
    pub tick: Tick,
    /// Cell in which the change occurred (or that received the founder).
    pub cell_id: CellId,
    /// Lineage tag supplied by the caller.
    pub lineage_id: LineageId,
    /// Founder/root = 0, child = parent + 1, multiple parents = max + 1.
    pub birth_depth: u32,
    /// Observable fate of the genome.
    pub fate: LineageFate,
    /// Optional canonical genome digest.
    pub genome_digest: Option<GenomeDigest>,
}

impl MutationRecord {
    /// Returns `true` if this record is an origin (founder/root) node.
    pub fn is_origin(&self) -> bool {
        self.mutation_kind.is_origin()
    }
}

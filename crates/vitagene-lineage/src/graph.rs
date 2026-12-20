//! Deterministic lineage DAG (BTreeMap-based) with typed provenance edges.

mod error;
mod query;
mod validation;

pub use error::{LineageError, MAX_NON_VERTICAL_PARENTS, MAX_PARENTS};

use std::collections::{BTreeMap, BTreeSet};

use vitagene_core::{CellId, GenomeId, Tick};

use crate::mutation::{
    EdgeKind, GenomeDigest, LineageEdge, LineageEventId, LineageFate, LineageId, MutationKind,
    MutationRecord,
};
use validation::{canonicalize_edges, vertical_parent_ids};

/// Derived from occurrences. Never serialized or used as an event identity.
#[derive(Debug, Clone, PartialEq, Eq)]
struct GenomeSummary {
    first: LineageEventId,
    max_depth: u32,
    non_extant: usize,
}

impl GenomeSummary {
    fn set_fate(&mut self, record: &mut MutationRecord, fate: LineageFate) {
        match (
            record.fate == LineageFate::Extant,
            fate == LineageFate::Extant,
        ) {
            (true, false) => self.non_extant += 1,
            (false, true) => self.non_extant -= 1,
            _ => {}
        }
        record.fate = fate;
    }
}

/// Deterministic DAG of genome origins, mutations and HGT provenance edges.
///
/// Records are keyed by [`LineageEventId`], so repeated independent
/// occurrences of the same interned [`GenomeId`] can coexist and are
/// distinguishable. Genome-level queries use the earliest event occurrence as
/// canonical representative unless documented otherwise.
///
/// `birth_depth` ignores non-vertical edges:
/// * origin (`Founder`/`Root`/`UserInjection`) = 0;
/// * vertical child = `max(depth of vertical parents) + 1`;
/// * HGT-only / user-injection-edge endpoint (no vertical parents) = 0;
/// * HGT fragment edges never increase depth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageGraph {
    events: BTreeMap<LineageEventId, MutationRecord>,
    summaries: BTreeMap<GenomeId, GenomeSummary>,
    by_genome: BTreeMap<GenomeId, BTreeSet<LineageEventId>>,
    children: BTreeMap<GenomeId, BTreeSet<GenomeId>>,
    vertical_children: BTreeMap<GenomeId, BTreeSet<GenomeId>>,
    next_event_id: u64,
}

impl Default for LineageGraph {
    fn default() -> Self {
        Self {
            events: BTreeMap::new(),
            summaries: BTreeMap::new(),
            by_genome: BTreeMap::new(),
            children: BTreeMap::new(),
            vertical_children: BTreeMap::new(),
            next_event_id: 1,
        }
    }
}

impl LineageGraph {
    /// Creates an empty lineage graph.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of recorded lineage event occurrences.
    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// Number of distinct genome identifiers registered (occurrences collapsed).
    pub fn genome_count(&self) -> usize {
        self.by_genome.len()
    }

    /// Returns `true` when the graph has no records.
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// Returns `true` if `genome_id` is registered by any occurrence.
    pub fn contains(&self, genome_id: GenomeId) -> bool {
        self.by_genome.contains_key(&genome_id)
    }

    /// Next event identifier that will be auto-assigned.
    pub fn next_event_id(&self) -> LineageEventId {
        LineageEventId(self.next_event_id)
    }

    /// Adds a founding genome with depth 0 (duplicate genome IDs rejected).
    pub fn add_founder(
        &mut self,
        genome_id: GenomeId,
        tick: Tick,
        cell_id: CellId,
        lineage_id: LineageId,
        genome_digest: Option<GenomeDigest>,
    ) -> Result<&MutationRecord, LineageError> {
        self.insert_origin(
            genome_id,
            MutationKind::Founder,
            tick,
            cell_id,
            lineage_id,
            genome_digest,
            true,
        )
    }

    /// Adds a root origin with depth 0 (duplicate genome IDs rejected).
    pub fn add_root(
        &mut self,
        genome_id: GenomeId,
        tick: Tick,
        cell_id: CellId,
        lineage_id: LineageId,
        genome_digest: Option<GenomeDigest>,
    ) -> Result<&MutationRecord, LineageError> {
        self.insert_origin(
            genome_id,
            MutationKind::Root,
            tick,
            cell_id,
            lineage_id,
            genome_digest,
            true,
        )
    }

    /// Adds an explicit user/lab injection origin with depth 0.
    ///
    /// Repeated independent injections of the same interned genome are kept as
    /// distinct event occurrences.
    pub fn add_user_injection(
        &mut self,
        genome_id: GenomeId,
        tick: Tick,
        cell_id: CellId,
        lineage_id: LineageId,
        genome_digest: Option<GenomeDigest>,
    ) -> Result<&MutationRecord, LineageError> {
        self.insert_origin(
            genome_id,
            MutationKind::UserInjection,
            tick,
            cell_id,
            lineage_id,
            genome_digest,
            false,
        )
    }

    /// Adds a mutation record using typed edges implied by `mutation_kind`.
    ///
    /// * `Crossover` parents become vertical `Crossover` edges.
    /// * `HorizontalTransfer` parents become non-vertical `HorizontalTransfer`
    ///   edges only, so an HGT-only record has birth depth 0. Use
    ///   [`LineageGraph::add_hgt_transfer`] to combine a vertical recipient
    ///   parent with HGT donor edges.
    /// * All other non-origin kinds become vertical `VerticalMutation` edges.
    ///
    /// Repeated independent occurrences that converge on the same interned
    /// `genome_id` (convergent vertical mutations or HGT) are kept as separate
    /// records with distinct auto-assigned [`LineageEventId`]s. `birth_depth`
    /// is `max(vertical parent occurrence depth) + 1`; non-vertical HGT edges
    /// never contribute.
    #[allow(clippy::too_many_arguments)]
    pub fn add_mutation(
        &mut self,
        genome_id: GenomeId,
        parent_genome_ids: &[GenomeId],
        mutation_kind: MutationKind,
        tick: Tick,
        cell_id: CellId,
        lineage_id: LineageId,
        genome_digest: Option<GenomeDigest>,
    ) -> Result<&MutationRecord, LineageError> {
        if mutation_kind.is_origin() {
            return Err(LineageError::OriginKindInMutation {
                genome: genome_id,
                kind: mutation_kind,
            });
        }
        let edge_kind = mutation_kind.edge_kind();
        let edges: Vec<LineageEdge> = parent_genome_ids
            .iter()
            .map(|parent| LineageEdge::new(*parent, genome_id, edge_kind))
            .collect();
        self.insert_record_auto(
            genome_id,
            mutation_kind,
            &edges,
            &[],
            tick,
            cell_id,
            lineage_id,
            genome_digest,
        )
    }

    /// Adds a record with explicitly typed provenance edges.
    ///
    /// Repeated occurrences of the same genome identifier are allowed; each
    /// call receives a fresh auto-assigned [`LineageEventId`]. The child field
    /// of every edge must equal `genome_id`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_edge(
        &mut self,
        genome_id: GenomeId,
        edges: &[LineageEdge],
        mutation_kind: MutationKind,
        tick: Tick,
        cell_id: CellId,
        lineage_id: LineageId,
        genome_digest: Option<GenomeDigest>,
    ) -> Result<&MutationRecord, LineageError> {
        if mutation_kind.is_origin() {
            return Err(LineageError::OriginKindInMutation {
                genome: genome_id,
                kind: mutation_kind,
            });
        }
        self.insert_record_auto(
            genome_id,
            mutation_kind,
            edges,
            &[],
            tick,
            cell_id,
            lineage_id,
            genome_digest,
        )
    }

    /// Adds a record with an explicit event identifier.
    ///
    /// Allows repeated occurrences of the same genome identifier as long as
    /// `event_id` is unique. Duplicate event identifiers return
    /// [`LineageError::DuplicateEvent`].
    #[allow(clippy::too_many_arguments)]
    pub fn add_event(
        &mut self,
        event_id: LineageEventId,
        genome_id: GenomeId,
        edges: &[LineageEdge],
        mutation_kind: MutationKind,
        tick: Tick,
        cell_id: CellId,
        lineage_id: LineageId,
        genome_digest: Option<GenomeDigest>,
    ) -> Result<&MutationRecord, LineageError> {
        if self.events.contains_key(&event_id) {
            return Err(LineageError::DuplicateEvent(event_id));
        }
        let (canonical_edges, vertical_parents, birth_depth) =
            self.validate_record(genome_id, mutation_kind, edges, &[])?;
        let record = MutationRecord {
            event_id,
            genome_id,
            parent_genome_ids: vertical_parents,
            edges: canonical_edges,
            mutation_kind,
            tick,
            cell_id,
            lineage_id,
            birth_depth,
            fate: LineageFate::Extant,
            genome_digest,
        };
        if event_id.0 >= self.next_event_id {
            self.next_event_id = event_id
                .0
                .checked_add(1)
                .ok_or(LineageError::EventIdOverflow)?;
        }
        self.insert_record_internal(record);
        Ok(self
            .events
            .get(&event_id)
            .expect("record was just inserted"))
    }

    /// Adds a genome produced by HGT with a vertical recipient parent plus one
    /// or two horizontal donor parents.
    ///
    /// The vertical recipient edge (`VerticalMutation`) determines
    /// `birth_depth = recipient_depth + 1`. Donor edges are typed
    /// `HorizontalTransfer` and never increase depth. Duplicate occurrences of
    /// the same interned genome are allowed.
    #[allow(clippy::too_many_arguments)]
    pub fn add_hgt_transfer(
        &mut self,
        genome_id: GenomeId,
        vertical_parent: GenomeId,
        hgt_parent_genome_ids: &[GenomeId],
        tick: Tick,
        cell_id: CellId,
        lineage_id: LineageId,
        genome_digest: Option<GenomeDigest>,
    ) -> Result<&MutationRecord, LineageError> {
        let mut edges = Vec::with_capacity(1 + hgt_parent_genome_ids.len());
        edges.push(LineageEdge::new(
            vertical_parent,
            genome_id,
            EdgeKind::VerticalMutation,
        ));
        for donor in hgt_parent_genome_ids {
            edges.push(LineageEdge::new(
                *donor,
                genome_id,
                EdgeKind::HorizontalTransfer,
            ));
        }
        self.insert_record_auto(
            genome_id,
            MutationKind::HorizontalTransfer,
            &edges,
            &[],
            tick,
            cell_id,
            lineage_id,
            genome_digest,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_origin(
        &mut self,
        genome_id: GenomeId,
        mutation_kind: MutationKind,
        tick: Tick,
        cell_id: CellId,
        lineage_id: LineageId,
        genome_digest: Option<GenomeDigest>,
        reject_duplicate_genome: bool,
    ) -> Result<&MutationRecord, LineageError> {
        if reject_duplicate_genome && self.by_genome.contains_key(&genome_id) {
            return Err(LineageError::DuplicateGenome(genome_id));
        }
        let event_id = self.allocate_event_id()?;
        let record = MutationRecord {
            event_id,
            genome_id,
            parent_genome_ids: Vec::new(),
            edges: Vec::new(),
            mutation_kind,
            tick,
            cell_id,
            lineage_id,
            birth_depth: 0,
            fate: LineageFate::Extant,
            genome_digest,
        };
        self.insert_record_internal(record);
        Ok(self
            .events
            .get(&event_id)
            .expect("record was just inserted"))
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_record_auto(
        &mut self,
        genome_id: GenomeId,
        mutation_kind: MutationKind,
        edges: &[LineageEdge],
        legacy_parent_ids: &[GenomeId],
        tick: Tick,
        cell_id: CellId,
        lineage_id: LineageId,
        genome_digest: Option<GenomeDigest>,
    ) -> Result<&MutationRecord, LineageError> {
        let (canonical_edges, vertical_parents, birth_depth) =
            self.validate_record(genome_id, mutation_kind, edges, legacy_parent_ids)?;
        let event_id = self.allocate_event_id()?;
        let record = MutationRecord {
            event_id,
            genome_id,
            parent_genome_ids: vertical_parents,
            edges: canonical_edges,
            mutation_kind,
            tick,
            cell_id,
            lineage_id,
            birth_depth,
            fate: LineageFate::Extant,
            genome_digest,
        };
        self.insert_record_internal(record);
        Ok(self
            .events
            .get(&event_id)
            .expect("record was just inserted"))
    }

    fn allocate_event_id(&mut self) -> Result<LineageEventId, LineageError> {
        let mut candidate = if self.next_event_id == 0 {
            1
        } else {
            self.next_event_id
        };
        while self.events.contains_key(&LineageEventId(candidate)) {
            candidate = candidate
                .checked_add(1)
                .ok_or(LineageError::EventIdOverflow)?;
        }
        self.next_event_id = candidate
            .checked_add(1)
            .ok_or(LineageError::EventIdOverflow)?;
        Ok(LineageEventId(candidate))
    }

    fn validate_record(
        &self,
        genome_id: GenomeId,
        mutation_kind: MutationKind,
        edges: &[LineageEdge],
        legacy_parent_ids: &[GenomeId],
    ) -> Result<(Vec<LineageEdge>, Vec<GenomeId>, u32), LineageError> {
        let canonical_edges =
            canonicalize_edges(genome_id, mutation_kind, edges, legacy_parent_ids)?;
        let birth_depth = self.birth_depth_for(genome_id, &canonical_edges)?;
        let vertical_parents = vertical_parent_ids(&canonical_edges);
        Ok((canonical_edges, vertical_parents, birth_depth))
    }

    // Edge shape has already been checked. All parents must exist, including
    // donors which do not contribute to the vertical depth.
    fn birth_depth_for(
        &self,
        genome_id: GenomeId,
        edges: &[LineageEdge],
    ) -> Result<u32, LineageError> {
        let mut depth = 0;
        for edge in edges {
            let parent = self
                .summaries
                .get(&edge.parent_genome_id)
                .ok_or(LineageError::UnknownParent(edge.parent_genome_id))?;
            if edge.is_vertical() {
                let next = parent
                    .max_depth
                    .checked_add(1)
                    .ok_or(LineageError::DepthOverflow(genome_id))?;
                depth = depth.max(next);
            }
        }
        Ok(depth)
    }

    fn insert_record_internal(&mut self, record: MutationRecord) {
        let event_id = record.event_id;
        let genome_id = record.genome_id;
        for edge in &record.edges {
            self.children
                .entry(edge.parent_genome_id)
                .or_default()
                .insert(genome_id);
            if edge.kind.is_vertical() {
                self.vertical_children
                    .entry(edge.parent_genome_id)
                    .or_default()
                    .insert(genome_id);
            }
        }
        self.children.entry(genome_id).or_default();
        self.vertical_children.entry(genome_id).or_default();
        self.by_genome
            .entry(genome_id)
            .or_default()
            .insert(event_id);
        let summary = self.summaries.entry(genome_id).or_insert(GenomeSummary {
            first: event_id,
            max_depth: 0,
            non_extant: 0,
        });
        summary.first = summary.first.min(event_id);
        summary.max_depth = summary.max_depth.max(record.birth_depth);
        summary.non_extant += usize::from(record.fate != LineageFate::Extant);
        self.events.insert(event_id, record);
    }
}

#[cfg(test)]
#[path = "../tests/unit/graph.rs"]
mod tests;

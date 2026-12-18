//! Deterministic lineage DAG (BTreeMap-based) with typed provenance edges.

use std::collections::{BTreeMap, BTreeSet};

use vitagene_core::{CellId, GenomeId, Tick};

use crate::mutation::{
    EdgeKind, GenomeDigest, LineageEdge, LineageEventId, LineageFate, LineageId, MutationKind,
    MutationRecord,
};
use crate::stats::GenerationStats;

/// Maximum number of vertical inheritance parents supported by one record.
pub const MAX_PARENTS: usize = 2;
/// Maximum number of non-vertical (HGT/injection) provenance edges per record.
pub const MAX_NON_VERTICAL_PARENTS: usize = 2;

/// Errors returned when building or validating a lineage graph.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LineageError {
    /// A genome with the same identifier is already registered.
    #[error("genome {0} is already registered in the lineage graph")]
    DuplicateGenome(GenomeId),
    /// An event with the same identifier is already registered.
    #[error("lineage event {0} is already registered")]
    DuplicateEvent(LineageEventId),
    /// A parent genome is not registered.
    #[error("parent genome {0} is unknown")]
    UnknownParent(GenomeId),
    /// A genome cannot list itself as a parent.
    #[error("genome {genome} cannot be its own parent")]
    SelfParent {
        /// Genome that attempted to parent itself.
        genome: GenomeId,
    },
    /// A parent is listed more than once.
    #[error("genome {genome} lists parent {parent} more than once")]
    DuplicateParent {
        /// Child genome.
        genome: GenomeId,
        /// Repeated parent.
        parent: GenomeId,
    },
    /// A record has an unsupported number of vertical parents.
    #[error("genome {genome} has {count} vertical parents; expected at most {max}")]
    InvalidParentCount {
        /// Genome with the invalid parent count.
        genome: GenomeId,
        /// Supplied parent count.
        count: usize,
        /// Maximum supported parent count.
        max: usize,
    },
    /// A record has an unsupported number of non-vertical provenance edges.
    #[error("genome {genome} has {count} non-vertical edges; expected at most {max}")]
    TooManyNonVerticalEdges {
        /// Genome with the invalid edge count.
        genome: GenomeId,
        /// Supplied non-vertical edge count.
        count: usize,
        /// Maximum supported non-vertical edge count.
        max: usize,
    },
    /// An edge's child does not match the owning record's genome.
    #[error("edge for genome {genome} has mismatched child {child}")]
    InvalidEdgeChild {
        /// Owning record genome.
        genome: GenomeId,
        /// Child identifier stored on the edge.
        child: GenomeId,
    },
    /// A mutation kind that requires parents was given none.
    #[error("genome {genome} ({kind}) requires at least one parent or provenance edge")]
    MissingParents {
        /// Genome with missing parents.
        genome: GenomeId,
        /// Mutation kind.
        kind: MutationKind,
    },
    /// An origin kind was given parents.
    #[error("origin genome {genome} ({kind}) must not have parents")]
    OriginWithParents {
        /// Origin genome.
        genome: GenomeId,
        /// Origin kind.
        kind: MutationKind,
    },
    /// An origin kind was passed to a non-origin insertion method.
    #[error("origin kind {kind} cannot be added as a mutation for genome {genome}")]
    OriginKindInMutation {
        /// Genome identifier.
        genome: GenomeId,
        /// Origin kind passed to an insertion method.
        kind: MutationKind,
    },
    /// Stored birth depth does not match the depth implied by the vertical edges.
    #[error("genome {genome} has birth depth {actual}, expected {expected}")]
    InvalidBirthDepth {
        /// Genome with the invalid depth.
        genome: GenomeId,
        /// Depth stored in the record.
        actual: u32,
        /// Depth computed from the vertical parents.
        expected: u32,
    },
    /// Birth depth would overflow `u32`.
    #[error("birth depth overflow for genome {0}")]
    DepthOverflow(GenomeId),
    /// Event identifier sequence would overflow `u64`.
    #[error("lineage event identifier overflow")]
    EventIdOverflow,
    /// A genome identifier is not registered.
    #[error("genome {0} is not registered in the lineage graph")]
    UnknownGenome(GenomeId),
    /// A cycle was detected while importing records.
    #[error("lineage cycle detected involving genome {genome}")]
    CycleDetected {
        /// Smallest genome identifier still unresolved in the cycle.
        genome: GenomeId,
    },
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
    primary: BTreeMap<GenomeId, LineageEventId>,
    by_genome: BTreeMap<GenomeId, BTreeSet<LineageEventId>>,
    children: BTreeMap<GenomeId, BTreeSet<GenomeId>>,
    vertical_children: BTreeMap<GenomeId, BTreeSet<GenomeId>>,
    next_event_id: u64,
}

impl Default for LineageGraph {
    fn default() -> Self {
        Self {
            events: BTreeMap::new(),
            primary: BTreeMap::new(),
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
    /// Duplicate genome identifiers are rejected for compatibility with the
    /// original API; use [`LineageGraph::add_edge`] or
    /// [`LineageGraph::add_event`] to record repeated occurrences.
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
        if self.by_genome.contains_key(&genome_id) {
            return Err(LineageError::DuplicateGenome(genome_id));
        }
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
        self.insert_record_internal(record);
        if event_id.0 >= self.next_event_id {
            self.next_event_id = event_id
                .0
                .checked_add(1)
                .ok_or(LineageError::EventIdOverflow)?;
        }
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
        for edge in &canonical_edges {
            if !self.by_genome.contains_key(&edge.parent_genome_id) {
                return Err(LineageError::UnknownParent(edge.parent_genome_id));
            }
        }
        let vertical_parents = vertical_parent_ids(&canonical_edges);
        let birth_depth = if mutation_kind.is_origin() {
            0
        } else {
            let mut best: Option<u32> = None;
            for edge in canonical_edges.iter().filter(|edge| edge.is_vertical()) {
                let parent_depth = self
                    .max_depth_of_genome(edge.parent_genome_id)
                    .ok_or(LineageError::UnknownParent(edge.parent_genome_id))?;
                let depth = parent_depth
                    .checked_add(1)
                    .ok_or(LineageError::DepthOverflow(genome_id))?;
                best = Some(best.map_or(depth, |current| current.max(depth)));
            }
            best.unwrap_or(0)
        };
        Ok((canonical_edges, vertical_parents, birth_depth))
    }

    fn max_depth_of_genome(&self, genome_id: GenomeId) -> Option<u32> {
        let event_ids = self.by_genome.get(&genome_id)?;
        let mut max_depth: Option<u32> = None;
        for event_id in event_ids {
            if let Some(record) = self.events.get(event_id) {
                max_depth = Some(
                    max_depth.map_or(record.birth_depth, |depth| depth.max(record.birth_depth)),
                );
            }
        }
        max_depth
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
        let replace_primary = self
            .primary
            .get(&genome_id)
            .is_none_or(|existing| event_id < *existing);
        if replace_primary {
            self.primary.insert(genome_id, event_id);
        }
        self.events.insert(event_id, record);
    }

    /// Returns the canonical (earliest event) record for `genome_id`.
    pub fn record(&self, genome_id: GenomeId) -> Option<&MutationRecord> {
        let event_id = self.primary.get(&genome_id)?;
        self.events.get(event_id)
    }

    /// Returns the record for one explicit event occurrence.
    pub fn record_by_event(&self, event_id: LineageEventId) -> Option<&MutationRecord> {
        self.events.get(&event_id)
    }

    /// Returns all occurrences of `genome_id` in ascending event ID order.
    pub fn records_for_genome(&self, genome_id: GenomeId) -> Vec<&MutationRecord> {
        let Some(event_ids) = self.by_genome.get(&genome_id) else {
            return Vec::new();
        };
        event_ids
            .iter()
            .filter_map(|event_id| self.events.get(event_id))
            .collect()
    }

    /// Iterates records in ascending `(genome_id, event_id)` order.
    pub fn iter(&self) -> impl Iterator<Item = &MutationRecord> {
        let mut records: Vec<&MutationRecord> = self.events.values().collect();
        records.sort_by_key(|record| (record.genome_id, record.event_id));
        records.into_iter()
    }

    /// Returns vertical parents of the canonical occurrence, or `None` if unknown.
    pub fn parents(&self, genome_id: GenomeId) -> Option<&[GenomeId]> {
        self.record(genome_id)
            .map(|record| record.parent_genome_ids.as_slice())
    }

    /// Explicit alias for vertical parents of the canonical occurrence.
    pub fn vertical_parents(&self, genome_id: GenomeId) -> Option<&[GenomeId]> {
        self.parents(genome_id)
    }

    /// Returns all parent genome IDs (vertical + HGT/injection) across all
    /// occurrences of `genome_id`, sorted ascending.
    pub fn all_parents(&self, genome_id: GenomeId) -> Vec<GenomeId> {
        let mut parents: BTreeSet<GenomeId> = BTreeSet::new();
        for record in self.records_for_genome(genome_id) {
            for edge in &record.edges {
                parents.insert(edge.parent_genome_id);
            }
        }
        parents.into_iter().collect()
    }

    /// Returns direct children of `genome_id` through any edge kind, sorted.
    pub fn children(&self, genome_id: GenomeId) -> Vec<GenomeId> {
        self.children
            .get(&genome_id)
            .map(|set| set.iter().copied().collect())
            .unwrap_or_default()
    }

    /// Returns direct vertical children of `genome_id`, sorted.
    pub fn vertical_children(&self, genome_id: GenomeId) -> Vec<GenomeId> {
        self.vertical_children
            .get(&genome_id)
            .map(|set| set.iter().copied().collect())
            .unwrap_or_default()
    }

    /// Returns all descendants of `genome_id` through any edge kind, sorted.
    pub fn descendants(&self, genome_id: GenomeId) -> Vec<GenomeId> {
        reachable_descendants(&self.children, &self.by_genome, genome_id)
    }

    /// Returns vertical-only descendants of `genome_id`, sorted.
    pub fn vertical_descendants(&self, genome_id: GenomeId) -> Vec<GenomeId> {
        reachable_descendants(&self.vertical_children, &self.by_genome, genome_id)
    }

    /// Returns all incoming edges for every occurrence of `genome_id`, sorted.
    pub fn incoming_edges(&self, genome_id: GenomeId) -> Vec<LineageEdge> {
        let mut edges: Vec<LineageEdge> = Vec::new();
        for record in self.records_for_genome(genome_id) {
            edges.extend(record.edges.iter().copied());
        }
        edges.sort_unstable();
        edges.dedup();
        edges
    }

    /// Returns every typed provenance edge in the graph, sorted and deduplicated.
    pub fn edges(&self) -> Vec<LineageEdge> {
        let mut edges: Vec<LineageEdge> = Vec::new();
        for record in self.events.values() {
            edges.extend(record.edges.iter().copied());
        }
        edges.sort_unstable();
        edges.dedup();
        edges
    }

    /// Returns all records with the given lineage tag, in ascending
    /// `(genome_id, event_id)` order.
    pub fn records_by_lineage(&self, lineage_id: LineageId) -> Vec<&MutationRecord> {
        let mut records: Vec<&MutationRecord> = self
            .events
            .values()
            .filter(|record| record.lineage_id == lineage_id)
            .collect();
        records.sort_by_key(|record| (record.genome_id, record.event_id));
        records
    }

    /// Returns all known lineage tags in ascending order.
    pub fn lineages(&self) -> Vec<LineageId> {
        let mut ids: BTreeSet<LineageId> = BTreeSet::new();
        for record in self.events.values() {
            ids.insert(record.lineage_id);
        }
        ids.into_iter().collect()
    }

    /// Birth depth of the canonical occurrence of `genome_id`, if registered.
    pub fn depth_of(&self, genome_id: GenomeId) -> Option<u32> {
        self.record(genome_id).map(|record| record.birth_depth)
    }

    /// Birth depth of one explicit event occurrence.
    pub fn depth_of_event(&self, event_id: LineageEventId) -> Option<u32> {
        self.events.get(&event_id).map(|record| record.birth_depth)
    }

    /// Updates the observed fate of every occurrence of `genome_id`.
    pub fn set_fate(&mut self, genome_id: GenomeId, fate: LineageFate) -> Result<(), LineageError> {
        let Some(event_ids) = self.by_genome.get(&genome_id) else {
            return Err(LineageError::UnknownGenome(genome_id));
        };
        let event_ids: Vec<LineageEventId> = event_ids.iter().copied().collect();
        for event_id in event_ids {
            if let Some(record) = self.events.get_mut(&event_id) {
                record.fate = fate;
            }
        }
        Ok(())
    }

    /// Updates the observed fate of one explicit event occurrence.
    pub fn set_event_fate(
        &mut self,
        event_id: LineageEventId,
        fate: LineageFate,
    ) -> Result<(), LineageError> {
        let record = self
            .events
            .get_mut(&event_id)
            .ok_or(LineageError::UnknownGenome(GenomeId(0)))?;
        record.fate = fate;
        Ok(())
    }

    /// Marks a genome as extant.
    pub fn mark_extant(&mut self, genome_id: GenomeId) -> Result<(), LineageError> {
        self.set_fate(genome_id, LineageFate::Extant)
    }

    /// Marks a genome as extinct.
    pub fn mark_extinct(&mut self, genome_id: GenomeId) -> Result<(), LineageError> {
        self.set_fate(genome_id, LineageFate::Extinct)
    }

    /// Marks a genome as fixed.
    pub fn mark_fixed(&mut self, genome_id: GenomeId) -> Result<(), LineageError> {
        self.set_fate(genome_id, LineageFate::Fixed)
    }

    /// Updates the fate of every record with `lineage_id`; returns the count.
    pub fn set_lineage_fate(&mut self, lineage_id: LineageId, fate: LineageFate) -> usize {
        let mut updated = 0;
        for record in self.events.values_mut() {
            if record.lineage_id == lineage_id {
                record.fate = fate;
                updated += 1;
            }
        }
        updated
    }

    /// Returns the fate of the canonical occurrence of `genome_id`, if registered.
    pub fn fate_of(&self, genome_id: GenomeId) -> Option<LineageFate> {
        self.record(genome_id).map(|record| record.fate)
    }

    /// Records sorted in canonical export order:
    /// `(birth_depth, genome_id, event_id)`.
    pub fn records_sorted(&self) -> Vec<&MutationRecord> {
        let mut records: Vec<&MutationRecord> = self.events.values().collect();
        records.sort_by_key(|record| (record.birth_depth, record.genome_id, record.event_id));
        records
    }

    /// Exports cloned records (including typed edges and event IDs) in canonical order.
    pub fn export_records(&self) -> Vec<MutationRecord> {
        self.records_sorted().into_iter().cloned().collect()
    }

    /// Imports records, validating edge shapes, parents, depths, cycles and
    /// event identifier uniqueness.
    ///
    /// Input order is not significant; vertical parent IDs and edges are
    /// canonicalized. Repeated genome IDs are allowed when event IDs differ.
    /// Records whose `edges` are empty but supply `parent_genome_ids` are
    /// accepted for compatibility and derive edges from `mutation_kind`.
    pub fn import_records<I>(records: I) -> Result<Self, LineageError>
    where
        I: IntoIterator<Item = MutationRecord>,
    {
        let mut pending: BTreeMap<LineageEventId, MutationRecord> = BTreeMap::new();
        let mut max_event_raw: Option<u64> = None;
        for mut record in records {
            if pending.contains_key(&record.event_id) {
                return Err(LineageError::DuplicateEvent(record.event_id));
            }
            let edges = canonicalize_edges(
                record.genome_id,
                record.mutation_kind,
                &record.edges,
                &record.parent_genome_ids,
            )?;
            let vertical = vertical_parent_ids(&edges);
            record.edges = edges;
            record.parent_genome_ids = vertical;
            max_event_raw = Some(
                max_event_raw.map_or(record.event_id.0, |current| current.max(record.event_id.0)),
            );
            pending.insert(record.event_id, record);
        }

        let mut by_genome: BTreeMap<GenomeId, Vec<MutationRecord>> = BTreeMap::new();
        for record in pending.into_values() {
            by_genome.entry(record.genome_id).or_default().push(record);
        }
        for records in by_genome.values() {
            for record in records {
                for edge in &record.edges {
                    if !by_genome.contains_key(&edge.parent_genome_id) {
                        return Err(LineageError::UnknownParent(edge.parent_genome_id));
                    }
                }
            }
        }

        let mut graph = Self::default();
        let mut resolved_depths: BTreeMap<GenomeId, u32> = BTreeMap::new();
        let mut remaining: BTreeSet<GenomeId> = by_genome.keys().copied().collect();
        while !remaining.is_empty() {
            let ready: Vec<GenomeId> = remaining
                .iter()
                .copied()
                .filter(|genome_id| {
                    by_genome[genome_id].iter().all(|record| {
                        record
                            .edges
                            .iter()
                            .all(|edge| resolved_depths.contains_key(&edge.parent_genome_id))
                    })
                })
                .collect();
            if ready.is_empty() {
                let genome = *remaining.iter().next().expect("remaining is non-empty");
                return Err(LineageError::CycleDetected { genome });
            }
            for genome_id in ready {
                remaining.remove(&genome_id);
                let mut records = by_genome.remove(&genome_id).expect("ready genome exists");
                records.sort_by_key(|record| record.event_id);
                let mut genome_max_depth = 0u32;
                for record in records {
                    let expected = if record.mutation_kind.is_origin() {
                        0
                    } else {
                        let mut best: Option<u32> = None;
                        for edge in record.edges.iter().filter(|edge| edge.is_vertical()) {
                            let parent_depth = *resolved_depths
                                .get(&edge.parent_genome_id)
                                .expect("parent genome is resolved");
                            let depth = parent_depth
                                .checked_add(1)
                                .ok_or(LineageError::DepthOverflow(genome_id))?;
                            best = Some(best.map_or(depth, |current| current.max(depth)));
                        }
                        best.unwrap_or(0)
                    };
                    if record.birth_depth != expected {
                        return Err(LineageError::InvalidBirthDepth {
                            genome: genome_id,
                            actual: record.birth_depth,
                            expected,
                        });
                    }
                    genome_max_depth = genome_max_depth.max(record.birth_depth);
                    graph.insert_record_internal(record);
                }
                resolved_depths.insert(genome_id, genome_max_depth);
            }
        }
        graph.next_event_id = match max_event_raw {
            Some(max) => max.checked_add(1).ok_or(LineageError::EventIdOverflow)?,
            None => 1,
        };
        Ok(graph)
    }

    /// Computes statistics for living cells identified by their genomes.
    ///
    /// Duplicate genome identifiers are counted once per input item because
    /// multiple cells may share one interned genome. The canonical (earliest
    /// event) occurrence supplies the depth. Unknown genomes are an error.
    pub fn generation_stats_for_genomes<I>(
        &self,
        genome_ids: I,
    ) -> Result<GenerationStats, LineageError>
    where
        I: IntoIterator<Item = GenomeId>,
    {
        let mut depths = Vec::new();
        for genome_id in genome_ids {
            let record = self
                .record(genome_id)
                .ok_or(LineageError::UnknownGenome(genome_id))?;
            depths.push(record.birth_depth);
        }
        Ok(GenerationStats::from_depths(depths))
    }

    /// Computes statistics directly from a set of birth depths.
    pub fn generation_stats_for_depths<I>(depths: I) -> GenerationStats
    where
        I: IntoIterator<Item = u32>,
    {
        GenerationStats::from_depths(depths)
    }
}

fn reachable_descendants(
    child_map: &BTreeMap<GenomeId, BTreeSet<GenomeId>>,
    by_genome: &BTreeMap<GenomeId, BTreeSet<LineageEventId>>,
    genome_id: GenomeId,
) -> Vec<GenomeId> {
    if !by_genome.contains_key(&genome_id) {
        return Vec::new();
    }
    let mut visited: BTreeSet<GenomeId> = BTreeSet::new();
    let mut stack: Vec<GenomeId> = vec![genome_id];
    while let Some(current) = stack.pop() {
        if let Some(children) = child_map.get(&current) {
            for child in children {
                if visited.insert(*child) {
                    stack.push(*child);
                }
            }
        }
    }
    visited.remove(&genome_id);
    visited.into_iter().collect()
}

fn vertical_parent_ids(edges: &[LineageEdge]) -> Vec<GenomeId> {
    let mut parents: Vec<GenomeId> = edges
        .iter()
        .filter(|edge| edge.kind.is_vertical())
        .map(|edge| edge.parent_genome_id)
        .collect();
    parents.sort_unstable();
    parents.dedup();
    parents
}

fn canonicalize_edges(
    genome_id: GenomeId,
    mutation_kind: MutationKind,
    edges: &[LineageEdge],
    legacy_parent_ids: &[GenomeId],
) -> Result<Vec<LineageEdge>, LineageError> {
    let mut raw: Vec<LineageEdge> = edges.to_vec();
    if raw.is_empty() && !legacy_parent_ids.is_empty() {
        if mutation_kind.is_origin() {
            return Err(LineageError::OriginWithParents {
                genome: genome_id,
                kind: mutation_kind,
            });
        }
        let kind = mutation_kind.edge_kind();
        raw = legacy_parent_ids
            .iter()
            .map(|parent| LineageEdge::new(*parent, genome_id, kind))
            .collect();
    }
    if mutation_kind.is_origin() {
        if raw.is_empty() {
            return Ok(Vec::new());
        }
        return Err(LineageError::OriginWithParents {
            genome: genome_id,
            kind: mutation_kind,
        });
    }
    if raw.is_empty() {
        return Err(LineageError::MissingParents {
            genome: genome_id,
            kind: mutation_kind,
        });
    }
    for edge in &raw {
        if edge.child_genome_id != genome_id {
            return Err(LineageError::InvalidEdgeChild {
                genome: genome_id,
                child: edge.child_genome_id,
            });
        }
    }
    let vertical_count = raw.iter().filter(|edge| edge.is_vertical()).count();
    let non_vertical_count = raw.len() - vertical_count;
    if vertical_count > MAX_PARENTS {
        return Err(LineageError::InvalidParentCount {
            genome: genome_id,
            count: vertical_count,
            max: MAX_PARENTS,
        });
    }
    if non_vertical_count > MAX_NON_VERTICAL_PARENTS {
        return Err(LineageError::TooManyNonVerticalEdges {
            genome: genome_id,
            count: non_vertical_count,
            max: MAX_NON_VERTICAL_PARENTS,
        });
    }
    for edge in &raw {
        if edge.parent_genome_id == genome_id {
            return Err(LineageError::SelfParent { genome: genome_id });
        }
    }
    raw.sort_unstable_by_key(|edge| (edge.parent_genome_id, edge.kind, edge.child_genome_id));
    for pair in raw.windows(2) {
        if pair[0].parent_genome_id == pair[1].parent_genome_id {
            return Err(LineageError::DuplicateParent {
                genome: genome_id,
                parent: pair[0].parent_genome_id,
            });
        }
    }
    Ok(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mutation::EdgeKind;
    use crate::stats::GenerationStats;
    use vitagene_core::Fx;

    fn founder(graph: &mut LineageGraph, id: u64, lineage: u64) {
        graph
            .add_founder(
                GenomeId(id),
                Tick(id),
                CellId(100 + id),
                LineageId(lineage),
                Some([id as u8; 32]),
            )
            .expect("founder accepted");
    }

    fn mutate(
        graph: &mut LineageGraph,
        id: u64,
        parents: &[u64],
        kind: MutationKind,
        lineage: u64,
    ) {
        let parents: Vec<GenomeId> = parents.iter().copied().map(GenomeId).collect();
        graph
            .add_mutation(
                GenomeId(id),
                &parents,
                kind,
                Tick(id * 10),
                CellId(200 + id),
                LineageId(lineage),
                None,
            )
            .expect("mutation accepted");
    }

    #[test]
    fn hgt_only_edges_do_not_increase_birth_depth() {
        let mut graph = LineageGraph::new();
        founder(&mut graph, 1, 10);
        founder(&mut graph, 2, 20);
        mutate(&mut graph, 3, &[1], MutationKind::Point, 10); // depth 1
        mutate(&mut graph, 4, &[2], MutationKind::Insertion, 20); // depth 1
        // Legacy/HGT-only path: both parents become horizontal edges, depth 0.
        mutate(&mut graph, 5, &[4, 3], MutationKind::HorizontalTransfer, 10);
        let record = graph.record(GenomeId(5)).expect("record 5 exists");
        assert!(record.parent_genome_ids.is_empty());
        assert_eq!(
            record.edges,
            vec![
                LineageEdge::new(GenomeId(3), GenomeId(5), EdgeKind::HorizontalTransfer),
                LineageEdge::new(GenomeId(4), GenomeId(5), EdgeKind::HorizontalTransfer),
            ]
        );
        assert_eq!(record.birth_depth, 0);
        assert_eq!(record.all_parent_ids(), vec![GenomeId(3), GenomeId(4)]);
        assert_eq!(graph.parents(GenomeId(5)), Some(&[][..]));
        assert_eq!(
            graph.all_parents(GenomeId(5)),
            vec![GenomeId(3), GenomeId(4)]
        );
        assert_eq!(graph.children(GenomeId(3)), vec![GenomeId(5)]);
        assert!(graph.vertical_children(GenomeId(3)).is_empty());
    }

    #[test]
    fn hgt_transfer_augments_vertical_lineage_without_donor_depth() {
        let mut graph = LineageGraph::new();
        founder(&mut graph, 1, 1);
        mutate(&mut graph, 2, &[1], MutationKind::Point, 1); // depth 1
        mutate(&mut graph, 3, &[2], MutationKind::Point, 1); // depth 2
        mutate(&mut graph, 4, &[3], MutationKind::Point, 1); // depth 3
        founder(&mut graph, 10, 2);
        mutate(&mut graph, 11, &[10], MutationKind::Point, 2); // depth 1
        mutate(&mut graph, 12, &[11], MutationKind::Point, 2); // depth 2
        // Donor depth is 2, recipient is 1 -> child depth must be 1 + 1 = 2.
        graph
            .add_hgt_transfer(
                GenomeId(5),
                GenomeId(2),
                &[GenomeId(12)],
                Tick(50),
                CellId(5),
                LineageId(1),
                None,
            )
            .expect("hgt transfer accepted");
        let record = graph.record(GenomeId(5)).expect("record 5");
        assert_eq!(record.mutation_kind, MutationKind::HorizontalTransfer);
        assert_eq!(record.parent_genome_ids, vec![GenomeId(2)]);
        assert_eq!(record.birth_depth, 2);
        assert_eq!(record.vertical_edges().len(), 1);
        assert_eq!(record.hgt_edges().len(), 1);
        assert_eq!(
            record.hgt_edges()[0],
            LineageEdge::new(GenomeId(12), GenomeId(5), EdgeKind::HorizontalTransfer)
        );
        // Donor is an all-descendant ancestor but not a vertical ancestor.
        assert_eq!(
            graph.vertical_descendants(GenomeId(10)),
            vec![GenomeId(11), GenomeId(12)]
        );
        assert_eq!(
            graph.descendants(GenomeId(10)),
            vec![GenomeId(5), GenomeId(11), GenomeId(12)]
        );
        assert_eq!(
            graph.vertical_descendants(GenomeId(1)),
            vec![GenomeId(2), GenomeId(3), GenomeId(4), GenomeId(5)]
        );
        // HGT-only retrieval includes donor; vertical parents only recipient.
        assert_eq!(
            graph.all_parents(GenomeId(5)),
            vec![GenomeId(2), GenomeId(12)]
        );
        assert_eq!(
            graph.vertical_parents(GenomeId(5)),
            Some(&[GenomeId(2)][..])
        );
    }

    #[test]
    fn crossover_uses_max_vertical_parent_plus_one() {
        let mut graph = LineageGraph::new();
        founder(&mut graph, 1, 1);
        mutate(&mut graph, 2, &[1], MutationKind::Point, 1); // depth 1
        mutate(&mut graph, 3, &[1], MutationKind::Point, 1); // depth 1
        mutate(&mut graph, 4, &[2], MutationKind::Point, 1); // depth 2
        mutate(&mut graph, 5, &[3, 4], MutationKind::Crossover, 1); // max(1,2)+1 = 3
        let record = graph.record(GenomeId(5)).expect("crossover record");
        assert_eq!(record.birth_depth, 3);
        assert_eq!(record.parent_genome_ids, vec![GenomeId(3), GenomeId(4)]);
        assert_eq!(
            record.edges,
            vec![
                LineageEdge::new(GenomeId(3), GenomeId(5), EdgeKind::Crossover),
                LineageEdge::new(GenomeId(4), GenomeId(5), EdgeKind::Crossover),
            ]
        );
        mutate(&mut graph, 6, &[2, 5], MutationKind::Regulatory, 1); // max(1,3)+1 = 4
        assert_eq!(graph.depth_of(GenomeId(6)), Some(4));
    }

    #[test]
    fn explicit_edges_support_replication_crossover_and_user_injection() {
        let mut graph = LineageGraph::new();
        founder(&mut graph, 1, 1);
        mutate(&mut graph, 2, &[1], MutationKind::Point, 1); // depth 1
        // Replication edge is vertical and advances depth.
        graph
            .add_edge(
                GenomeId(3),
                &[LineageEdge::new(
                    GenomeId(2),
                    GenomeId(3),
                    EdgeKind::Replication,
                )],
                MutationKind::GenomeDuplication,
                Tick(3),
                CellId(3),
                LineageId(1),
                None,
            )
            .expect("replication edge accepted");
        assert_eq!(graph.depth_of(GenomeId(3)), Some(2));
        // User injection edge is non-vertical; no vertical parent -> depth 0.
        graph
            .add_edge(
                GenomeId(4),
                &[LineageEdge::new(
                    GenomeId(1),
                    GenomeId(4),
                    EdgeKind::UserInjection,
                )],
                MutationKind::Point,
                Tick(4),
                CellId(4),
                LineageId(1),
                None,
            )
            .expect("injection edge accepted");
        let record = graph.record(GenomeId(4)).expect("record 4");
        assert_eq!(record.birth_depth, 0);
        assert_eq!(record.parent_genome_ids, Vec::<GenomeId>::new());
        assert!(record.edges[0].kind.is_injection());
        // Injection origin record has depth 0 and mutation kind UserInjection.
        let injected = graph
            .add_user_injection(
                GenomeId(9),
                Tick(9),
                CellId(9),
                LineageId(1),
                Some([9u8; 32]),
            )
            .expect("injection accepted");
        assert_eq!(injected.mutation_kind, MutationKind::UserInjection);
        assert_eq!(injected.birth_depth, 0);
        assert!(injected.edges.is_empty());
    }

    #[test]
    fn independent_occurrences_of_same_genome_are_distinguishable() {
        let mut graph = LineageGraph::new();
        founder(&mut graph, 1, 1);
        let first = graph
            .add_user_injection(GenomeId(7), Tick(1), CellId(1), LineageId(1), None)
            .expect("first occurrence")
            .event_id;
        let second = graph
            .add_user_injection(GenomeId(7), Tick(2), CellId(2), LineageId(2), None)
            .expect("second occurrence")
            .event_id;
        assert_ne!(first, second);
        assert_eq!(graph.len(), 3);
        assert_eq!(graph.genome_count(), 2);
        let occurrences = graph.records_for_genome(GenomeId(7));
        assert_eq!(occurrences.len(), 2);
        assert_eq!(occurrences[0].event_id, first);
        assert_eq!(occurrences[1].event_id, second);
        assert_eq!(graph.record_by_event(second).unwrap().cell_id, CellId(2));
        assert_eq!(graph.record(GenomeId(7)).unwrap().event_id, first);

        let exported = graph.export_records();
        let imported = LineageGraph::import_records(exported.clone()).expect("import");
        assert_eq!(imported, graph);
        assert_eq!(imported.export_records(), exported);
        assert_eq!(imported.record_by_event(second).unwrap().tick, Tick(2));
    }

    #[test]
    fn mutation_kinds_edges_and_fates_roundtrip_names() {
        assert_eq!(MutationKind::ALL.len(), 15);
        for kind in MutationKind::ALL {
            assert_eq!(MutationKind::from_name(kind.as_str()), Some(kind));
            assert_eq!(format!("{kind}"), kind.as_str());
            assert_eq!(kind.name(), kind.as_str());
        }
        assert_eq!(MutationKind::DuplicationGene.as_str(), "duplication_gene");
        assert_eq!(
            MutationKind::HorizontalTransfer.as_str(),
            "horizontal_transfer"
        );
        assert_eq!(MutationKind::UserInjection.as_str(), "user_injection");
        assert!(MutationKind::Founder.is_origin());
        assert!(MutationKind::Root.is_origin());
        assert!(MutationKind::UserInjection.is_origin());
        assert!(!MutationKind::Crossover.is_origin());
        assert!(MutationKind::from_name("nope").is_none());
        assert_eq!(EdgeKind::ALL.len(), 5);
        for kind in EdgeKind::ALL {
            assert_eq!(EdgeKind::from_name(kind.as_str()), Some(kind));
            assert_eq!(kind.name(), kind.as_str());
            assert_eq!(format!("{kind}"), kind.as_str());
        }
        assert!(EdgeKind::VerticalMutation.is_vertical());
        assert!(EdgeKind::Replication.is_vertical());
        assert!(EdgeKind::Crossover.is_vertical());
        assert!(!EdgeKind::HorizontalTransfer.is_vertical());
        assert!(!EdgeKind::UserInjection.is_vertical());
        assert!(EdgeKind::HorizontalTransfer.is_hgt());
        assert!(EdgeKind::UserInjection.is_injection());
        assert_eq!(LineageId(7).to_string(), "7");
        assert_eq!(LineageId::new(9).raw(), 9);
        assert_eq!(LineageEventId::new(4).raw(), 4);
        assert_eq!(LineageEventId(4).to_string(), "4");
        assert_eq!(LineageFate::Extinct.as_str(), "extinct");
        assert_eq!(LineageFate::from_name("fixed"), Some(LineageFate::Fixed));
    }

    #[test]
    fn rejects_unknown_duplicate_and_invalid_edges() {
        let mut graph = LineageGraph::new();
        founder(&mut graph, 1, 1);
        assert_eq!(
            graph.add_founder(GenomeId(1), Tick(0), CellId(0), LineageId(1), None),
            Err(LineageError::DuplicateGenome(GenomeId(1)))
        );
        assert_eq!(
            graph.add_mutation(
                GenomeId(2),
                &[GenomeId(99)],
                MutationKind::Point,
                Tick(1),
                CellId(2),
                LineageId(1),
                None
            ),
            Err(LineageError::UnknownParent(GenomeId(99)))
        );
        assert_eq!(
            graph.add_mutation(
                GenomeId(2),
                &[GenomeId(2)],
                MutationKind::Point,
                Tick(1),
                CellId(2),
                LineageId(1),
                None
            ),
            Err(LineageError::SelfParent {
                genome: GenomeId(2)
            })
        );
        assert_eq!(
            graph.add_mutation(
                GenomeId(2),
                &[],
                MutationKind::Point,
                Tick(1),
                CellId(2),
                LineageId(1),
                None
            ),
            Err(LineageError::MissingParents {
                genome: GenomeId(2),
                kind: MutationKind::Point
            })
        );
        assert_eq!(
            graph.add_mutation(
                GenomeId(2),
                &[GenomeId(1), GenomeId(1)],
                MutationKind::Crossover,
                Tick(1),
                CellId(2),
                LineageId(1),
                None
            ),
            Err(LineageError::DuplicateParent {
                genome: GenomeId(2),
                parent: GenomeId(1)
            })
        );
        assert!(matches!(
            graph.add_mutation(
                GenomeId(2),
                &[GenomeId(1), GenomeId(1), GenomeId(1)],
                MutationKind::Crossover,
                Tick(1),
                CellId(2),
                LineageId(1),
                None
            ),
            Err(LineageError::InvalidParentCount { count: 3, .. })
        ));
        assert!(matches!(
            graph.add_mutation(
                GenomeId(2),
                &[GenomeId(1)],
                MutationKind::Founder,
                Tick(1),
                CellId(2),
                LineageId(1),
                None
            ),
            Err(LineageError::OriginKindInMutation { .. })
        ));
        // Edge child mismatch rejected.
        assert!(matches!(
            graph.add_edge(
                GenomeId(2),
                &[LineageEdge::new(
                    GenomeId(1),
                    GenomeId(3),
                    EdgeKind::VerticalMutation
                )],
                MutationKind::Point,
                Tick(1),
                CellId(2),
                LineageId(1),
                None
            ),
            Err(LineageError::InvalidEdgeChild {
                genome: GenomeId(2),
                child: GenomeId(3)
            })
        ));
        // Too many HGT edges rejected.
        assert!(matches!(
            graph.add_edge(
                GenomeId(99),
                &[
                    LineageEdge::new(GenomeId(1), GenomeId(99), EdgeKind::HorizontalTransfer),
                    LineageEdge::new(GenomeId(2), GenomeId(99), EdgeKind::HorizontalTransfer),
                    LineageEdge::new(GenomeId(3), GenomeId(99), EdgeKind::HorizontalTransfer),
                ],
                MutationKind::HorizontalTransfer,
                Tick(1),
                CellId(99),
                LineageId(1),
                None
            ),
            Err(LineageError::TooManyNonVerticalEdges { count: 3, .. })
        ));
        // Explicit duplicate event id rejected.
        graph
            .add_event(
                LineageEventId(50),
                GenomeId(3),
                &[LineageEdge::new(
                    GenomeId(1),
                    GenomeId(3),
                    EdgeKind::VerticalMutation,
                )],
                MutationKind::Point,
                Tick(1),
                CellId(3),
                LineageId(1),
                None,
            )
            .expect("event accepted");
        assert_eq!(
            graph.add_event(
                LineageEventId(50),
                GenomeId(4),
                &[LineageEdge::new(
                    GenomeId(1),
                    GenomeId(4),
                    EdgeKind::VerticalMutation,
                )],
                MutationKind::Point,
                Tick(2),
                CellId(4),
                LineageId(1),
                None,
            ),
            Err(LineageError::DuplicateEvent(LineageEventId(50)))
        );
        assert!(graph.record(GenomeId(2)).is_none());
    }

    #[test]
    fn descendants_children_lineage_queries_and_fates() {
        let mut graph = LineageGraph::new();
        founder(&mut graph, 10, 1);
        founder(&mut graph, 20, 2);
        mutate(&mut graph, 5, &[10], MutationKind::Point, 1);
        mutate(
            &mut graph,
            7,
            &[10, 20],
            MutationKind::HorizontalTransfer,
            1,
        );
        mutate(&mut graph, 30, &[5], MutationKind::Deletion, 1);
        mutate(&mut graph, 40, &[7], MutationKind::Inversion, 1);

        assert_eq!(graph.children(GenomeId(10)), vec![GenomeId(5), GenomeId(7)]);
        assert_eq!(graph.vertical_children(GenomeId(10)), vec![GenomeId(5)]);
        assert_eq!(
            graph.descendants(GenomeId(10)),
            vec![GenomeId(5), GenomeId(7), GenomeId(30), GenomeId(40)]
        );
        assert_eq!(
            graph.vertical_descendants(GenomeId(10)),
            vec![GenomeId(5), GenomeId(30)]
        );
        assert_eq!(
            graph.vertical_descendants(GenomeId(20)),
            Vec::<GenomeId>::new()
        );
        assert_eq!(graph.descendants(GenomeId(40)), Vec::<GenomeId>::new());
        assert_eq!(graph.descendants(GenomeId(999)), Vec::<GenomeId>::new());
        assert!(graph.children(GenomeId(999)).is_empty());

        let lineage_1: Vec<GenomeId> = graph
            .records_by_lineage(LineageId(1))
            .into_iter()
            .map(|record| record.genome_id)
            .collect();
        assert_eq!(
            lineage_1,
            vec![
                GenomeId(5),
                GenomeId(7),
                GenomeId(10),
                GenomeId(30),
                GenomeId(40)
            ]
        );
        assert_eq!(graph.lineages(), vec![LineageId(1), LineageId(2)]);
        assert_eq!(graph.len(), 6);
        assert!(!graph.is_empty());
        assert!(graph.contains(GenomeId(7)));

        graph.mark_extinct(GenomeId(20)).unwrap();
        assert_eq!(graph.fate_of(GenomeId(20)), Some(LineageFate::Extinct));
        assert_eq!(graph.fate_of(GenomeId(10)), Some(LineageFate::Extant));
        graph.mark_fixed(GenomeId(10)).unwrap();
        assert_eq!(graph.fate_of(GenomeId(10)), Some(LineageFate::Fixed));
        graph.mark_extant(GenomeId(10)).unwrap();
        assert_eq!(graph.fate_of(GenomeId(10)), Some(LineageFate::Extant));
        assert_eq!(
            graph.set_lineage_fate(LineageId(2), LineageFate::Extinct),
            1
        );
        assert_eq!(
            graph.set_lineage_fate(LineageId(1), LineageFate::Extinct),
            5
        );
        assert_eq!(
            graph.set_fate(GenomeId(999), LineageFate::Extinct),
            Err(LineageError::UnknownGenome(GenomeId(999)))
        );
    }

    #[test]
    fn export_is_deterministic_and_roundtrips_with_typed_edges() {
        let mut graph = LineageGraph::new();
        founder(&mut graph, 50, 1);
        founder(&mut graph, 10, 2);
        mutate(&mut graph, 99, &[50], MutationKind::Point, 1); // depth 1
        graph
            .add_hgt_transfer(
                GenomeId(100),
                GenomeId(99),
                &[GenomeId(50)],
                Tick(5),
                CellId(100),
                LineageId(1),
                None,
            )
            .expect("hgt transfer");
        mutate(&mut graph, 20, &[50], MutationKind::Point, 1); // depth 1
        graph
            .add_edge(
                GenomeId(5),
                &[
                    LineageEdge::new(GenomeId(99), GenomeId(5), EdgeKind::Crossover),
                    LineageEdge::new(GenomeId(100), GenomeId(5), EdgeKind::Crossover),
                ],
                MutationKind::Crossover,
                Tick(7),
                CellId(5),
                LineageId(1),
                None,
            )
            .expect("crossover");
        graph.mark_extinct(GenomeId(99)).unwrap();

        let exported = graph.export_records();
        let order: Vec<(u32, u64)> = exported
            .iter()
            .map(|record| (record.birth_depth, record.genome_id.0))
            .collect();
        assert_eq!(
            order,
            vec![(0, 10), (0, 50), (1, 20), (1, 99), (2, 100), (3, 5)]
        );
        assert_eq!(
            graph.record(GenomeId(10)).unwrap().genome_digest,
            Some([10u8; 32])
        );
        let record_99 = exported
            .iter()
            .find(|record| record.genome_id == GenomeId(99))
            .unwrap();
        assert_eq!(record_99.fate, LineageFate::Extinct);
        let record_100 = exported
            .iter()
            .find(|record| record.genome_id == GenomeId(100))
            .unwrap();
        assert_eq!(record_100.birth_depth, 2);
        assert_eq!(record_100.edges.len(), 2);
        assert_eq!(record_100.hgt_edges().len(), 1);

        let mut shuffled = exported.clone();
        shuffled.reverse();
        let imported = LineageGraph::import_records(shuffled).expect("import succeeds");
        assert_eq!(imported, graph);
        assert_eq!(imported.export_records(), exported);
    }

    #[test]
    fn import_rejects_cycles_unknown_parents_bad_depths_and_duplicate_events() {
        let origin = |event: u64, id: u64, kind: MutationKind, depth: u32| MutationRecord {
            event_id: LineageEventId(event),
            genome_id: GenomeId(id),
            parent_genome_ids: Vec::new(),
            edges: Vec::new(),
            mutation_kind: kind,
            tick: Tick(id),
            cell_id: CellId(id),
            lineage_id: LineageId(1),
            birth_depth: depth,
            fate: LineageFate::Extant,
            genome_digest: None,
        };
        let child = |event: u64, id: u64, parents: Vec<u64>, depth: u32| MutationRecord {
            event_id: LineageEventId(event),
            genome_id: GenomeId(id),
            parent_genome_ids: parents.into_iter().map(GenomeId).collect(),
            edges: Vec::new(),
            mutation_kind: MutationKind::Point,
            tick: Tick(id),
            cell_id: CellId(id),
            lineage_id: LineageId(1),
            birth_depth: depth,
            fate: LineageFate::Extant,
            genome_digest: None,
        };

        // Unknown parent.
        let err = LineageGraph::import_records([child(1, 2, vec![99], 1)]).unwrap_err();
        assert_eq!(err, LineageError::UnknownParent(GenomeId(99)));

        // Two-node cycle (depths look plausible).
        let err = LineageGraph::import_records([child(1, 1, vec![2], 1), child(2, 2, vec![1], 1)])
            .unwrap_err();
        assert!(matches!(err, LineageError::CycleDetected { .. }));

        // Duplicate event ID.
        let err = LineageGraph::import_records([
            origin(1, 1, MutationKind::Founder, 0),
            origin(1, 2, MutationKind::Root, 0),
        ])
        .unwrap_err();
        assert_eq!(err, LineageError::DuplicateEvent(LineageEventId(1)));

        // Wrong depth.
        let err = LineageGraph::import_records([
            origin(1, 1, MutationKind::Founder, 0),
            child(2, 2, vec![1], 2),
        ])
        .unwrap_err();
        assert_eq!(
            err,
            LineageError::InvalidBirthDepth {
                genome: GenomeId(2),
                actual: 2,
                expected: 1
            }
        );

        // Origin with parents and origin with non-zero depth.
        let mut bad_origin = origin(1, 1, MutationKind::Founder, 0);
        bad_origin.parent_genome_ids = vec![GenomeId(2)];
        let err = LineageGraph::import_records([bad_origin]).unwrap_err();
        assert!(matches!(err, LineageError::OriginWithParents { .. }));

        let err = LineageGraph::import_records([origin(1, 1, MutationKind::Root, 3)]).unwrap_err();
        assert_eq!(
            err,
            LineageError::InvalidBirthDepth {
                genome: GenomeId(1),
                actual: 3,
                expected: 0
            }
        );

        // Duplicate parent and too many parents.
        let err = LineageGraph::import_records([
            origin(1, 1, MutationKind::Founder, 0),
            child(2, 2, vec![1, 1], 1),
        ])
        .unwrap_err();
        assert_eq!(
            err,
            LineageError::DuplicateParent {
                genome: GenomeId(2),
                parent: GenomeId(1)
            }
        );
        let err = LineageGraph::import_records([
            origin(1, 1, MutationKind::Founder, 0),
            child(2, 2, vec![1, 1, 1], 1),
        ])
        .unwrap_err();
        assert!(matches!(err, LineageError::InvalidParentCount { .. }));

        // HGT-only legacy parent list derives horizontal edges -> depth 0.
        let mut hgt_only = child(3, 3, vec![1], 1);
        hgt_only.mutation_kind = MutationKind::HorizontalTransfer;
        let err = LineageGraph::import_records([
            origin(1, 1, MutationKind::Founder, 0),
            hgt_only.clone(),
        ])
        .unwrap_err();
        assert_eq!(
            err,
            LineageError::InvalidBirthDepth {
                genome: GenomeId(3),
                actual: 1,
                expected: 0
            }
        );
        hgt_only.birth_depth = 0;
        let graph =
            LineageGraph::import_records([origin(1, 1, MutationKind::Founder, 0), hgt_only])
                .expect("hgt-only depth 0 imports");
        assert_eq!(graph.depth_of(GenomeId(3)), Some(0));
        assert!(
            graph
                .record(GenomeId(3))
                .unwrap()
                .parent_genome_ids
                .is_empty()
        );
        assert_eq!(
            graph.record(GenomeId(3)).unwrap().edges,
            vec![LineageEdge::new(
                GenomeId(1),
                GenomeId(3),
                EdgeKind::HorizontalTransfer
            )]
        );
    }

    #[test]
    fn import_canonicalizes_unsorted_parents_and_root_origin() {
        let root = MutationRecord {
            event_id: LineageEventId(1),
            genome_id: GenomeId(1),
            parent_genome_ids: Vec::new(),
            edges: Vec::new(),
            mutation_kind: MutationKind::Root,
            tick: Tick(0),
            cell_id: CellId(0),
            lineage_id: LineageId(1),
            birth_depth: 0,
            fate: LineageFate::Extant,
            genome_digest: None,
        };
        let root2 = MutationRecord {
            event_id: LineageEventId(2),
            genome_id: GenomeId(2),
            parent_genome_ids: Vec::new(),
            edges: Vec::new(),
            mutation_kind: MutationKind::Root,
            tick: Tick(0),
            cell_id: CellId(0),
            lineage_id: LineageId(1),
            birth_depth: 0,
            fate: LineageFate::Extant,
            genome_digest: None,
        };
        let child = MutationRecord {
            event_id: LineageEventId(3),
            genome_id: GenomeId(3),
            parent_genome_ids: vec![GenomeId(2), GenomeId(1)],
            edges: vec![
                LineageEdge::new(GenomeId(2), GenomeId(3), EdgeKind::Crossover),
                LineageEdge::new(GenomeId(1), GenomeId(3), EdgeKind::Crossover),
            ],
            mutation_kind: MutationKind::Crossover,
            tick: Tick(1),
            cell_id: CellId(3),
            lineage_id: LineageId(1),
            birth_depth: 1,
            fate: LineageFate::Extant,
            genome_digest: None,
        };
        let graph = LineageGraph::import_records([child, root2, root]).expect("valid import");
        assert_eq!(
            graph.parents(GenomeId(3)),
            Some(&[GenomeId(1), GenomeId(2)][..])
        );
        assert_eq!(graph.depth_of(GenomeId(3)), Some(1));
        assert_eq!(
            graph.record(GenomeId(3)).unwrap().edges,
            vec![
                LineageEdge::new(GenomeId(1), GenomeId(3), EdgeKind::Crossover),
                LineageEdge::new(GenomeId(2), GenomeId(3), EdgeKind::Crossover),
            ]
        );
    }

    #[test]
    fn generation_stats_for_living_genomes_and_depths() {
        let mut graph = LineageGraph::new();
        founder(&mut graph, 1, 1);
        mutate(&mut graph, 2, &[1], MutationKind::Point, 1);
        mutate(&mut graph, 3, &[2], MutationKind::Point, 1);
        mutate(&mut graph, 4, &[3], MutationKind::Point, 1);

        let stats = graph
            .generation_stats_for_genomes([GenomeId(1), GenomeId(2), GenomeId(3), GenomeId(4)])
            .unwrap();
        assert_eq!(stats.count, 4);
        assert_eq!(stats.median, Some(Fx::from_ratio(3, 2)));
        assert_eq!(stats.median_x2, Some(3));
        assert_eq!(stats.p95, Some(Fx::from_int(3)));
        assert_eq!(stats.max, Some(3));

        // Same genome carried by two living cells is counted twice.
        let stats = graph
            .generation_stats_for_genomes([GenomeId(2), GenomeId(2), GenomeId(4)])
            .unwrap();
        assert_eq!(stats.count, 3);
        // Depths are [1, 1, 3]: odd median is 1, p95/max are 3.
        assert_eq!(stats.median, Some(Fx::from_int(1)));
        assert_eq!(stats.median_x2, Some(2));
        assert_eq!(stats.max, Some(3));

        assert_eq!(
            graph.generation_stats_for_genomes([GenomeId(99)]),
            Err(LineageError::UnknownGenome(GenomeId(99)))
        );
        let stats = LineageGraph::generation_stats_for_depths([0, 5, 10]);
        assert_eq!(stats, GenerationStats::from_depths([0, 5, 10]));
    }
}

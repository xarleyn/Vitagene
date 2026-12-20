use std::collections::{BTreeMap, BTreeSet};

use vitagene_core::GenomeId;

use crate::mutation::{LineageEdge, LineageEventId, LineageFate, LineageId, MutationRecord};
use crate::stats::GenerationStats;

use super::validation::{canonicalize_edges, reachable_descendants, vertical_parent_ids};
use super::{LineageError, LineageGraph};

impl LineageGraph {
    /// Returns the canonical (earliest event) record for `genome_id`.
    pub fn record(&self, genome_id: GenomeId) -> Option<&MutationRecord> {
        self.events.get(&self.summaries.get(&genome_id)?.first)
    }

    /// Returns the record for one explicit event occurrence.
    pub fn record_by_event(&self, event_id: LineageEventId) -> Option<&MutationRecord> {
        self.events.get(&event_id)
    }

    /// Iterate all occurrences in increasing event ID order, without sorting.
    pub fn iter_by_event(&self) -> impl ExactSizeIterator<Item = &MutationRecord> {
        self.events.values()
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
        let Some(summary) = self.summaries.get_mut(&genome_id) else {
            return Err(LineageError::UnknownGenome(genome_id));
        };
        // Most births reuse an already living program. Mixed fates remain
        // possible after explicit per-event or per-lineage updates.
        if fate == LineageFate::Extant && summary.non_extant == 0 {
            return Ok(());
        }
        for event_id in &self.by_genome[&genome_id] {
            let record = self.events.get_mut(event_id).expect("indexed occurrence");
            summary.set_fate(record, fate);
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
        self.summaries
            .get_mut(&record.genome_id)
            .expect("indexed genome")
            .set_fate(record, fate);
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
                self.summaries
                    .get_mut(&record.genome_id)
                    .expect("indexed genome")
                    .set_fate(record, fate);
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

    /// Return only events newer than the cursor, in the same canonical
    /// order as `records_sorted`. Event IDs may be sparse.
    pub fn records_sorted_after(&self, cursor: LineageEventId) -> Vec<&MutationRecord> {
        use std::ops::Bound::{Excluded, Unbounded};
        let mut records: Vec<_> = self
            .events
            .range((Excluded(cursor), Unbounded))
            .map(|(_, record)| record)
            .collect();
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

        let mut graph = Self::default();
        let mut last_unordered = None;
        for record in pending.into_values() {
            // The simulator allocates increasing event IDs. A program may
            // reappear later at a greater depth, even in its own descendants.
            // Check each event against the prefix that existed at its birth.
            if graph.check_birth_depth(&record).is_err() {
                last_unordered = Some(record.event_id);
            }
            graph.insert_record_internal(record);
        }
        if let Some(end) = last_unordered {
            graph.validate_legacy_prefix(end)?;
        }
        graph.next_event_id = match max_event_raw {
            Some(max) => max.checked_add(1).ok_or(LineageError::EventIdOverflow)?,
            None => 1,
        };
        Ok(graph)
    }

    fn check_birth_depth(&self, record: &MutationRecord) -> Result<(), LineageError> {
        let expected = self.birth_depth_for(record.genome_id, &record.edges)?;
        if record.birth_depth != expected {
            return Err(LineageError::InvalidBirthDepth {
                genome: record.genome_id,
                actual: record.birth_depth,
                expected,
            });
        }
        Ok(())
    }

    // After a valid legacy import the simulator appends increasing IDs.
    // Checking the entire history as one legacy DAG would let a later
    // convergence change the required depth of a pre-existing child.
    fn validate_legacy_prefix(&mut self, mut end: LineageEventId) -> Result<(), LineageError> {
        let last = *self.events.last_key_value().expect("nonempty history").0;
        if end == last {
            return self.validate_unordered_ids();
        }
        // Find the smallest closed prefix containing all out-of-order
        // events. It must contain every parent and at least one vertical
        // occurrence at the depth needed to explain each nonzero depth.
        let mut first_at_depth = BTreeMap::new();
        for record in self.events.values() {
            first_at_depth
                .entry((record.genome_id, record.birth_depth))
                .or_insert(record.event_id);
        }
        for record in self.events.values() {
            if record.event_id > end {
                break;
            }
            for edge in &record.edges {
                let parent = self
                    .summaries
                    .get(&edge.parent_genome_id)
                    .ok_or(LineageError::UnknownParent(edge.parent_genome_id))?;
                end = end.max(parent.first);
            }
            if let Some(depth) = record.birth_depth.checked_sub(1)
                && let Some(&witness) = record
                    .parent_genome_ids
                    .iter()
                    .filter_map(|id| first_at_depth.get(&(*id, depth)))
                    .min()
            {
                end = end.max(witness);
            }
        }
        if end == last {
            return self.validate_unordered_ids();
        }
        drop(first_at_depth);
        // Only the compatibility path rebuilds the indexes. Move records
        // instead of cloning a potentially large graph.
        let mut prefix = std::mem::take(self).events;
        let suffix = prefix.split_off(&LineageEventId(end.0 + 1));
        for record in prefix.into_values() {
            self.insert_record_internal(record);
        }
        self.validate_unordered_ids()?;
        for record in suffix.into_values() {
            self.check_birth_depth(&record)?;
            self.insert_record_internal(record);
        }
        Ok(())
    }

    // The public add_event API also accepts arbitrary, non-chronological
    // identifiers. Preserve the original genome-DAG validation for these
    // imports. Count each dependency once, even across repeated events.
    fn validate_unordered_ids(&self) -> Result<(), LineageError> {
        let mut pending = BTreeMap::new();
        let mut ready = BTreeSet::new();
        for &genome in self.by_genome.keys() {
            let parents = self.all_parents(genome);
            for &parent in &parents {
                if !self.contains(parent) {
                    return Err(LineageError::UnknownParent(parent));
                }
            }
            if parents.is_empty() {
                ready.insert(genome);
            } else {
                pending.insert(genome, parents.len());
            }
        }
        while let Some(genome) = ready.pop_first() {
            for event in &self.by_genome[&genome] {
                self.check_birth_depth(&self.events[event])?;
            }
            for child in &self.children[&genome] {
                let count = pending.get_mut(child).expect("unresolved dependency");
                *count -= 1;
                if *count == 0 {
                    pending.remove(child);
                    ready.insert(*child);
                }
            }
        }
        if let Some((&genome, _)) = pending.first_key_value() {
            return Err(LineageError::CycleDetected { genome });
        }
        Ok(())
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

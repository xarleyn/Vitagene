use std::collections::{BTreeMap, BTreeSet};

use vitagene_core::GenomeId;

use crate::mutation::{LineageEdge, LineageEventId, LineageFate, LineageId, MutationRecord};
use crate::stats::GenerationStats;

use super::validation::{canonicalize_edges, reachable_descendants, vertical_parent_ids};
use super::{LineageError, LineageGraph};

impl LineageGraph {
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

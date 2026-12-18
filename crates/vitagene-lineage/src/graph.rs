//! Deterministic lineage DAG (BTreeMap-based) with mutation records.

use std::collections::{BTreeMap, BTreeSet};

use vitagene_core::{CellId, GenomeId, Tick};

use crate::mutation::{GenomeDigest, LineageFate, LineageId, MutationKind, MutationRecord};
use crate::stats::GenerationStats;

/// Maximum number of parents supported by one mutation record.
pub const MAX_PARENTS: usize = 2;

/// Errors returned when building or validating a lineage graph.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LineageError {
    /// A genome with the same identifier is already registered.
    #[error("genome {0} is already registered in the lineage graph")]
    DuplicateGenome(GenomeId),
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
    /// A record has an unsupported number of parents.
    #[error("genome {genome} has {count} parents; expected at most {max}")]
    InvalidParentCount {
        /// Genome with the invalid parent count.
        genome: GenomeId,
        /// Supplied parent count.
        count: usize,
        /// Maximum supported parent count.
        max: usize,
    },
    /// A mutation kind that requires parents was given none.
    #[error("genome {genome} ({kind}) requires one or two parents")]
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
    /// `add_mutation` was called with an origin kind.
    #[error("origin kind {kind} cannot be added as a mutation for genome {genome}")]
    OriginKindInMutation {
        /// Genome identifier.
        genome: GenomeId,
        /// Origin kind passed to `add_mutation`.
        kind: MutationKind,
    },
    /// Stored birth depth does not match the depth implied by the parents.
    #[error("genome {genome} has birth depth {actual}, expected {expected}")]
    InvalidBirthDepth {
        /// Genome with the invalid depth.
        genome: GenomeId,
        /// Depth stored in the record.
        actual: u32,
        /// Depth computed from the parents.
        expected: u32,
    },
    /// Birth depth would overflow `u32`.
    #[error("birth depth overflow for genome {0}")]
    DepthOverflow(GenomeId),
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

/// Deterministic DAG of genome origins and mutations.
///
/// Nodes are added in topological order by construction: a mutation can only
/// reference already-registered parents, so no cycle can be created through
/// [`LineageGraph::add_founder`] or [`LineageGraph::add_mutation`]. Imports
/// validate cycles, unknown parents, duplicate IDs and stored depths.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LineageGraph {
    records: BTreeMap<GenomeId, MutationRecord>,
    children: BTreeMap<GenomeId, BTreeSet<GenomeId>>,
}

impl LineageGraph {
    /// Creates an empty lineage graph.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of registered genome nodes.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Returns `true` when the graph has no records.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Returns `true` if `genome_id` is registered.
    pub fn contains(&self, genome_id: GenomeId) -> bool {
        self.records.contains_key(&genome_id)
    }

    /// Adds a founding genome with depth 0.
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
        )
    }

    /// Adds a root origin with depth 0 (for origins that are not founders).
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
        )
    }

    /// Adds a mutation record and computes its birth depth.
    ///
    /// `parent_genome_ids` must contain one or two already-registered distinct
    /// parents; they are stored in ascending canonical order.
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
        if self.records.contains_key(&genome_id) {
            return Err(LineageError::DuplicateGenome(genome_id));
        }
        if mutation_kind.is_origin() {
            return Err(LineageError::OriginKindInMutation {
                genome: genome_id,
                kind: mutation_kind,
            });
        }
        validate_parent_shape(genome_id, mutation_kind, parent_genome_ids)?;

        let mut parents = parent_genome_ids.to_vec();
        parents.sort_unstable();

        let mut birth_depth: Option<u32> = None;
        for parent_id in &parents {
            let parent = self
                .records
                .get(parent_id)
                .ok_or(LineageError::UnknownParent(*parent_id))?;
            let depth = parent
                .birth_depth
                .checked_add(1)
                .ok_or(LineageError::DepthOverflow(genome_id))?;
            birth_depth = Some(birth_depth.map_or(depth, |current| current.max(depth)));
        }
        let birth_depth = birth_depth.ok_or(LineageError::MissingParents {
            genome: genome_id,
            kind: mutation_kind,
        })?;

        let record = MutationRecord {
            genome_id,
            parent_genome_ids: parents,
            mutation_kind,
            tick,
            cell_id,
            lineage_id,
            birth_depth,
            fate: LineageFate::Extant,
            genome_digest,
        };
        self.insert_record(record);
        Ok(self
            .records
            .get(&genome_id)
            .expect("record was just inserted"))
    }

    fn insert_origin(
        &mut self,
        genome_id: GenomeId,
        mutation_kind: MutationKind,
        tick: Tick,
        cell_id: CellId,
        lineage_id: LineageId,
        genome_digest: Option<GenomeDigest>,
    ) -> Result<&MutationRecord, LineageError> {
        if self.records.contains_key(&genome_id) {
            return Err(LineageError::DuplicateGenome(genome_id));
        }
        let record = MutationRecord {
            genome_id,
            parent_genome_ids: Vec::new(),
            mutation_kind,
            tick,
            cell_id,
            lineage_id,
            birth_depth: 0,
            fate: LineageFate::Extant,
            genome_digest,
        };
        self.insert_record(record);
        Ok(self
            .records
            .get(&genome_id)
            .expect("record was just inserted"))
    }

    fn insert_record(&mut self, record: MutationRecord) {
        let genome_id = record.genome_id;
        for parent_id in &record.parent_genome_ids {
            self.children
                .entry(*parent_id)
                .or_default()
                .insert(genome_id);
        }
        self.children.entry(genome_id).or_default();
        self.records.insert(genome_id, record);
    }

    /// Returns the record for `genome_id`.
    pub fn record(&self, genome_id: GenomeId) -> Option<&MutationRecord> {
        self.records.get(&genome_id)
    }

    /// Iterates records in ascending genome ID order (deterministic).
    pub fn iter(&self) -> impl Iterator<Item = &MutationRecord> {
        self.records.values()
    }

    /// Returns direct parents of `genome_id`, or `None` if unknown.
    pub fn parents(&self, genome_id: GenomeId) -> Option<&[GenomeId]> {
        self.records
            .get(&genome_id)
            .map(|record| record.parent_genome_ids.as_slice())
    }

    /// Returns direct children of `genome_id` in ascending order.
    ///
    /// Unknown genomes and leaves return an empty vector.
    pub fn children(&self, genome_id: GenomeId) -> Vec<GenomeId> {
        self.children
            .get(&genome_id)
            .map(|set| set.iter().copied().collect())
            .unwrap_or_default()
    }

    /// Returns all descendants of `genome_id` (excluding itself), sorted.
    pub fn descendants(&self, genome_id: GenomeId) -> Vec<GenomeId> {
        if !self.records.contains_key(&genome_id) {
            return Vec::new();
        }
        let mut visited: BTreeSet<GenomeId> = BTreeSet::new();
        let mut stack: Vec<GenomeId> = vec![genome_id];
        while let Some(current) = stack.pop() {
            if let Some(children) = self.children.get(&current) {
                for child in children {
                    if visited.insert(*child) {
                        stack.push(*child);
                    }
                }
            }
        }
        visited.into_iter().collect()
    }

    /// Returns all records with the given lineage tag, in ascending genome ID order.
    pub fn records_by_lineage(&self, lineage_id: LineageId) -> Vec<&MutationRecord> {
        self.records
            .values()
            .filter(|record| record.lineage_id == lineage_id)
            .collect()
    }

    /// Returns all known lineage tags in ascending order.
    pub fn lineages(&self) -> Vec<LineageId> {
        let mut ids: BTreeSet<LineageId> = BTreeSet::new();
        for record in self.records.values() {
            ids.insert(record.lineage_id);
        }
        ids.into_iter().collect()
    }

    /// Birth depth of a genome, if registered.
    pub fn depth_of(&self, genome_id: GenomeId) -> Option<u32> {
        self.records
            .get(&genome_id)
            .map(|record| record.birth_depth)
    }

    /// Updates the observed fate of a genome record.
    pub fn set_fate(&mut self, genome_id: GenomeId, fate: LineageFate) -> Result<(), LineageError> {
        let record = self
            .records
            .get_mut(&genome_id)
            .ok_or(LineageError::UnknownGenome(genome_id))?;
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
        for record in self.records.values_mut() {
            if record.lineage_id == lineage_id {
                record.fate = fate;
                updated += 1;
            }
        }
        updated
    }

    /// Returns the fate of a genome, if registered.
    pub fn fate_of(&self, genome_id: GenomeId) -> Option<LineageFate> {
        self.records.get(&genome_id).map(|record| record.fate)
    }

    /// Records sorted in canonical topological/export order:
    /// `(birth_depth, genome_id)`.
    pub fn records_sorted(&self) -> Vec<&MutationRecord> {
        let mut records: Vec<&MutationRecord> = self.records.values().collect();
        records.sort_by_key(|record| (record.birth_depth, record.genome_id));
        records
    }

    /// Exports cloned records in canonical sorted order for persistence.
    pub fn export_records(&self) -> Vec<MutationRecord> {
        self.records_sorted().into_iter().cloned().collect()
    }

    /// Imports records, validating structure, parents, depths and cycles.
    ///
    /// Input order is not significant; parent lists are canonicalized to
    /// ascending order. Origins with zero parents must have depth 0; mutation
    /// depths must equal `max(parent depths) + 1`.
    pub fn import_records<I>(records: I) -> Result<Self, LineageError>
    where
        I: IntoIterator<Item = MutationRecord>,
    {
        let mut pending: BTreeMap<GenomeId, MutationRecord> = BTreeMap::new();
        for mut record in records {
            if pending.contains_key(&record.genome_id) {
                return Err(LineageError::DuplicateGenome(record.genome_id));
            }
            validate_parent_shape(
                record.genome_id,
                record.mutation_kind,
                &record.parent_genome_ids,
            )?;
            let mut parents = record.parent_genome_ids;
            parents.sort_unstable();
            record.parent_genome_ids = parents;
            pending.insert(record.genome_id, record);
        }

        for record in pending.values() {
            for parent_id in &record.parent_genome_ids {
                if !pending.contains_key(parent_id) {
                    return Err(LineageError::UnknownParent(*parent_id));
                }
            }
        }

        let mut graph = Self::new();
        while !pending.is_empty() {
            let ready: Vec<GenomeId> = pending
                .iter()
                .filter(|(_, record)| {
                    record
                        .parent_genome_ids
                        .iter()
                        .all(|parent_id| graph.records.contains_key(parent_id))
                })
                .map(|(genome_id, _)| *genome_id)
                .collect();
            if ready.is_empty() {
                let genome = *pending.keys().next().expect("pending is non-empty");
                return Err(LineageError::CycleDetected { genome });
            }
            for genome_id in ready {
                let record = pending.remove(&genome_id).expect("ready record exists");
                let expected = if record.mutation_kind.is_origin() {
                    0
                } else {
                    let mut expected: Option<u32> = None;
                    for parent_id in &record.parent_genome_ids {
                        let parent = graph
                            .records
                            .get(parent_id)
                            .ok_or(LineageError::UnknownParent(*parent_id))?;
                        let depth = parent
                            .birth_depth
                            .checked_add(1)
                            .ok_or(LineageError::DepthOverflow(genome_id))?;
                        expected = Some(expected.map_or(depth, |current| current.max(depth)));
                    }
                    expected.ok_or(LineageError::MissingParents {
                        genome: genome_id,
                        kind: record.mutation_kind,
                    })?
                };
                if record.birth_depth != expected {
                    return Err(LineageError::InvalidBirthDepth {
                        genome: genome_id,
                        actual: record.birth_depth,
                        expected,
                    });
                }
                graph.insert_record(record);
            }
        }
        Ok(graph)
    }

    /// Computes statistics for a set of living cells identified by their genomes.
    ///
    /// Duplicate genome identifiers are counted once per input item because
    /// multiple cells may share one interned genome. Unknown genomes are an
    /// error.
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
                .records
                .get(&genome_id)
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

fn validate_parent_shape(
    genome_id: GenomeId,
    mutation_kind: MutationKind,
    parent_genome_ids: &[GenomeId],
) -> Result<(), LineageError> {
    if mutation_kind.is_origin() {
        if parent_genome_ids.is_empty() {
            return Ok(());
        }
        return Err(LineageError::OriginWithParents {
            genome: genome_id,
            kind: mutation_kind,
        });
    }
    if parent_genome_ids.is_empty() {
        return Err(LineageError::MissingParents {
            genome: genome_id,
            kind: mutation_kind,
        });
    }
    if parent_genome_ids.len() > MAX_PARENTS {
        return Err(LineageError::InvalidParentCount {
            genome: genome_id,
            count: parent_genome_ids.len(),
            max: MAX_PARENTS,
        });
    }
    if parent_genome_ids.contains(&genome_id) {
        return Err(LineageError::SelfParent { genome: genome_id });
    }
    let mut sorted = parent_genome_ids.to_vec();
    sorted.sort_unstable();
    for pair in sorted.windows(2) {
        if pair[0] == pair[1] {
            return Err(LineageError::DuplicateParent {
                genome: genome_id,
                parent: pair[0],
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn hgt_two_parents_and_canonical_parent_order() {
        let mut graph = LineageGraph::new();
        founder(&mut graph, 1, 10);
        founder(&mut graph, 2, 20);
        // Depth 1 for both parents.
        mutate(&mut graph, 3, &[1], MutationKind::Point, 10);
        mutate(&mut graph, 4, &[2], MutationKind::Insertion, 20);
        // Supply parents unsorted: canonical storage must sort ascending.
        mutate(&mut graph, 5, &[4, 3], MutationKind::HorizontalTransfer, 10);
        let record = graph.record(GenomeId(5)).expect("record 5 exists");
        assert_eq!(record.parent_genome_ids, vec![GenomeId(3), GenomeId(4)]);
        assert_eq!(record.birth_depth, 2);
        assert_eq!(
            graph.parents(GenomeId(5)),
            Some(&[GenomeId(3), GenomeId(4)][..])
        );
        assert_eq!(graph.children(GenomeId(3)), vec![GenomeId(5)]);
        assert_eq!(graph.children(GenomeId(4)), vec![GenomeId(5)]);
    }

    #[test]
    fn birth_depth_uses_max_parent_plus_one() {
        let mut graph = LineageGraph::new();
        founder(&mut graph, 1, 1);
        mutate(&mut graph, 2, &[1], MutationKind::Point, 1); // depth 1
        mutate(&mut graph, 3, &[1], MutationKind::Point, 1); // depth 1
        mutate(&mut graph, 4, &[2], MutationKind::Point, 1); // depth 2
        mutate(&mut graph, 5, &[3, 4], MutationKind::Crossover, 1); // max(1,2)+1 = 3
        mutate(&mut graph, 6, &[2, 5], MutationKind::Regulatory, 1); // max(1,3)+1 = 4
        assert_eq!(graph.depth_of(GenomeId(1)), Some(0));
        assert_eq!(graph.depth_of(GenomeId(2)), Some(1));
        assert_eq!(graph.depth_of(GenomeId(4)), Some(2));
        assert_eq!(graph.depth_of(GenomeId(5)), Some(3));
        assert_eq!(graph.depth_of(GenomeId(6)), Some(4));
    }

    #[test]
    fn mutation_kinds_display_and_roundtrip() {
        assert_eq!(MutationKind::ALL.len(), 14);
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
        assert!(MutationKind::Founder.is_origin());
        assert!(MutationKind::Root.is_origin());
        assert!(!MutationKind::Crossover.is_origin());
        assert!(MutationKind::from_name("nope").is_none());
        assert_eq!(LineageId(7).to_string(), "7");
        assert_eq!(LineageId::new(9).raw(), 9);
        assert_eq!(LineageFate::Extinct.as_str(), "extinct");
        assert_eq!(LineageFate::from_name("fixed"), Some(LineageFate::Fixed));
    }

    #[test]
    fn rejects_unknown_duplicate_and_invalid_parents() {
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
        assert!(graph.record(GenomeId(2)).is_none());
    }

    #[test]
    fn descendants_children_and_lineage_queries() {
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
        assert_eq!(
            graph.descendants(GenomeId(10)),
            vec![GenomeId(5), GenomeId(7), GenomeId(30), GenomeId(40)]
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
    }

    #[test]
    fn fate_updates_per_genome_and_lineage() {
        let mut graph = LineageGraph::new();
        founder(&mut graph, 1, 7);
        mutate(&mut graph, 2, &[1], MutationKind::Point, 7);
        mutate(&mut graph, 3, &[1], MutationKind::Point, 8);

        graph.mark_extinct(GenomeId(2)).unwrap();
        assert_eq!(graph.fate_of(GenomeId(2)), Some(LineageFate::Extinct));
        assert_eq!(graph.fate_of(GenomeId(1)), Some(LineageFate::Extant));
        graph.mark_fixed(GenomeId(1)).unwrap();
        assert_eq!(graph.fate_of(GenomeId(1)), Some(LineageFate::Fixed));
        graph.mark_extant(GenomeId(1)).unwrap();
        assert_eq!(graph.fate_of(GenomeId(1)), Some(LineageFate::Extant));

        assert_eq!(
            graph.set_lineage_fate(LineageId(7), LineageFate::Extinct),
            2
        );
        assert_eq!(graph.fate_of(GenomeId(1)), Some(LineageFate::Extinct));
        assert_eq!(graph.fate_of(GenomeId(2)), Some(LineageFate::Extinct));
        assert_eq!(graph.fate_of(GenomeId(3)), Some(LineageFate::Extant));

        assert_eq!(
            graph.set_fate(GenomeId(999), LineageFate::Extinct),
            Err(LineageError::UnknownGenome(GenomeId(999)))
        );
    }

    #[test]
    fn export_is_deterministic_topological_and_roundtrips() {
        let mut graph = LineageGraph::new();
        founder(&mut graph, 50, 1);
        founder(&mut graph, 10, 2);
        mutate(
            &mut graph,
            99,
            &[50, 10],
            MutationKind::HorizontalTransfer,
            1,
        );
        mutate(&mut graph, 20, &[50], MutationKind::Point, 1);
        mutate(&mut graph, 5, &[99], MutationKind::Crossover, 1);
        graph.mark_extinct(GenomeId(99)).unwrap();

        let exported = graph.export_records();
        let order: Vec<(u32, u64)> = exported
            .iter()
            .map(|record| (record.birth_depth, record.genome_id.0))
            .collect();
        assert_eq!(order, vec![(0, 10), (0, 50), (1, 20), (1, 99), (2, 5)]);
        assert_eq!(exported.last().unwrap().genome_digest, None);
        assert_eq!(
            graph.record(GenomeId(10)).unwrap().genome_digest,
            Some([10u8; 32])
        );
        assert_eq!(exported[3].fate, LineageFate::Extinct);

        // Import shuffled records: canonical graph must be identical.
        let mut shuffled = exported.clone();
        shuffled.reverse();
        let imported = LineageGraph::import_records(shuffled).expect("import succeeds");
        assert_eq!(imported, graph);
        assert_eq!(imported.export_records(), exported);
    }

    #[test]
    fn import_rejects_cycles_unknown_parents_and_bad_depths() {
        let origin = |id: u64, kind: MutationKind, depth: u32| MutationRecord {
            genome_id: GenomeId(id),
            parent_genome_ids: Vec::new(),
            mutation_kind: kind,
            tick: Tick(id),
            cell_id: CellId(id),
            lineage_id: LineageId(1),
            birth_depth: depth,
            fate: LineageFate::Extant,
            genome_digest: None,
        };
        let child = |id: u64, parents: Vec<u64>, depth: u32| MutationRecord {
            genome_id: GenomeId(id),
            parent_genome_ids: parents.into_iter().map(GenomeId).collect(),
            mutation_kind: MutationKind::Point,
            tick: Tick(id),
            cell_id: CellId(id),
            lineage_id: LineageId(1),
            birth_depth: depth,
            fate: LineageFate::Extant,
            genome_digest: None,
        };

        // Unknown parent.
        let err = LineageGraph::import_records([child(2, vec![99], 1)]).unwrap_err();
        assert_eq!(err, LineageError::UnknownParent(GenomeId(99)));

        // Two-node cycle (depths look plausible).
        let err =
            LineageGraph::import_records([child(1, vec![2], 1), child(2, vec![1], 1)]).unwrap_err();
        assert!(matches!(err, LineageError::CycleDetected { .. }));

        // Duplicate genome ID.
        let err = LineageGraph::import_records([
            origin(1, MutationKind::Founder, 0),
            origin(1, MutationKind::Root, 0),
        ])
        .unwrap_err();
        assert_eq!(err, LineageError::DuplicateGenome(GenomeId(1)));

        // Wrong depth.
        let err = LineageGraph::import_records([
            origin(1, MutationKind::Founder, 0),
            child(2, vec![1], 2),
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
        let mut bad_origin = origin(1, MutationKind::Founder, 0);
        bad_origin.parent_genome_ids = vec![GenomeId(2)];
        let err = LineageGraph::import_records([bad_origin]).unwrap_err();
        assert!(matches!(err, LineageError::OriginWithParents { .. }));

        let err = LineageGraph::import_records([origin(1, MutationKind::Root, 3)]).unwrap_err();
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
            origin(1, MutationKind::Founder, 0),
            child(2, vec![1, 1], 1),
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
            origin(1, MutationKind::Founder, 0),
            child(2, vec![1, 1, 1], 1),
        ])
        .unwrap_err();
        assert!(matches!(err, LineageError::InvalidParentCount { .. }));
    }

    #[test]
    fn import_canonicalizes_unsorted_parents_and_root_origin() {
        let root = MutationRecord {
            genome_id: GenomeId(1),
            parent_genome_ids: Vec::new(),
            mutation_kind: MutationKind::Root,
            tick: Tick(0),
            cell_id: CellId(0),
            lineage_id: LineageId(1),
            birth_depth: 0,
            fate: LineageFate::Extant,
            genome_digest: None,
        };
        let root2 = MutationRecord {
            genome_id: GenomeId(2),
            parent_genome_ids: Vec::new(),
            mutation_kind: MutationKind::Root,
            tick: Tick(0),
            cell_id: CellId(0),
            lineage_id: LineageId(1),
            birth_depth: 0,
            fate: LineageFate::Extant,
            genome_digest: None,
        };
        let child = MutationRecord {
            genome_id: GenomeId(3),
            parent_genome_ids: vec![GenomeId(2), GenomeId(1)],
            mutation_kind: MutationKind::HorizontalTransfer,
            tick: Tick(1),
            cell_id: CellId(3),
            lineage_id: LineageId(1),
            birth_depth: 1,
            fate: LineageFate::Extant,
            genome_digest: None,
        };
        let graph = LineageGraph::import_records([root, root2, child]).expect("valid import");
        assert_eq!(
            graph.parents(GenomeId(3)),
            Some(&[GenomeId(1), GenomeId(2)][..])
        );
        assert_eq!(graph.depth_of(GenomeId(3)), Some(1));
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
        assert_eq!(stats.p95, Some(Fx::from_int(3)));
        assert_eq!(stats.max, Some(3));

        // Same genome carried by two living cells is counted twice.
        let stats = graph
            .generation_stats_for_genomes([GenomeId(2), GenomeId(2), GenomeId(4)])
            .unwrap();
        assert_eq!(stats.count, 3);
        // Depths are [1, 1, 3]: odd median is 1, p95/max are 3.
        assert_eq!(stats.median, Some(Fx::from_int(1)));
        assert_eq!(stats.max, Some(3));

        assert_eq!(
            graph.generation_stats_for_genomes([GenomeId(99)]),
            Err(LineageError::UnknownGenome(GenomeId(99)))
        );
        let stats = LineageGraph::generation_stats_for_depths([0, 5, 10]);
        assert_eq!(stats, GenerationStats::from_depths([0, 5, 10]));
    }
}

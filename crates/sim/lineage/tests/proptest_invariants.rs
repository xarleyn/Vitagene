//! Property invariants for the lineage DAG and generation statistics (VIT-100).

use proptest::prelude::*;
use vitagene_core::{CellId, GenomeId, Tick};
use vitagene_lineage::{GenerationStats, LineageGraph, LineageId, MutationKind};

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn lineage_graph_chain_is_acyclic_monotonic_and_stats_are_sound(
        kinds in prop::collection::vec(0u8..=4, 1..=8),
        depths in prop::collection::vec(0u32..=50, 0..=16),
    ) {
        let mut graph = LineageGraph::new();
        let founder = GenomeId(1);
        graph
            .add_founder(founder, Tick::ZERO, CellId(1), LineageId(1), None)
            .unwrap();
        prop_assert_eq!(graph.len(), 1);
        prop_assert_eq!(graph.genome_count(), 1);
        prop_assert!(graph.contains(founder));

        let mutation_kinds = [
            MutationKind::Point,
            MutationKind::Substitution,
            MutationKind::Insertion,
            MutationKind::Deletion,
            MutationKind::Regulatory,
        ];
        let mut previous_parent = founder;
        let mut previous_event = graph.next_event_id().0;
        for (index, code) in kinds.iter().enumerate() {
            let kind = mutation_kinds[(*code as usize) % mutation_kinds.len()];
            let child = GenomeId(index as u64 + 2);
            let record = graph
                .add_mutation(
                    child,
                    &[previous_parent],
                    kind,
                    Tick(index as u64 + 1),
                    CellId(index as u64 + 2),
                    LineageId(1),
                    None,
                )
                .unwrap();
            let record_event_id = record.event_id;
            let record_depth = record.birth_depth;
            prop_assert_eq!(record.genome_id, child);
            prop_assert_eq!(record.mutation_kind, kind);
            prop_assert_eq!(record.parent_genome_ids.as_slice(), &[previous_parent]);
            prop_assert!(record.birth_depth >= 1);
            let next_event = graph.next_event_id().0;
            prop_assert!(next_event > previous_event);
            previous_event = next_event;
            // Convergent repeated occurrence of the same GenomeId is kept as a
            // separate event with a fresh unique LineageEventId.
            let repeated = graph
                .add_mutation(
                    child,
                    &[previous_parent],
                    MutationKind::Point,
                    Tick(0),
                    CellId(1),
                    LineageId(1),
                    None,
                )
                .unwrap();
            prop_assert_ne!(repeated.event_id, record_event_id);
            prop_assert_eq!(repeated.genome_id, child);
            prop_assert_eq!(repeated.birth_depth, record_depth);
            prop_assert_eq!(graph.records_for_genome(child).len(), 2);
            prop_assert!(graph.contains(child));
            previous_parent = child;
        }
        prop_assert_eq!(graph.len(), kinds.len() * 2 + 1);
        prop_assert_eq!(graph.genome_count(), kinds.len() + 1);

        let stats = GenerationStats::from_depths(depths.iter().copied());
        if depths.is_empty() {
            prop_assert_eq!(stats.count, 0);
            prop_assert!(stats.is_empty());
            prop_assert!(stats.median.is_none());
            prop_assert!(stats.median_x2.is_none());
            prop_assert!(stats.p95.is_none());
            prop_assert!(stats.max.is_none());
        } else {
            prop_assert_eq!(stats.count, depths.len() as u64);
            let expected_max = depths.iter().copied().max();
            prop_assert_eq!(stats.max, expected_max);
            prop_assert!(stats.median.is_some());
            prop_assert!(stats.median_x2.is_some());
            prop_assert!(stats.p95.is_some());
            prop_assert!(stats.median_floor().unwrap() <= expected_max.unwrap());
            // Sorted input gives identical statistics.
            let mut sorted = depths.clone();
            sorted.sort_unstable();
            prop_assert_eq!(GenerationStats::from_depths(sorted), stats);
        }
    }
}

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

fn mutate(graph: &mut LineageGraph, id: u64, parents: &[u64], kind: MutationKind, lineage: u64) {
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
fn sorted_delta_matches_full_export_for_sparse_and_repeated_events() {
    let mut graph = LineageGraph::new();
    founder(&mut graph, 4, 10);
    for (event, child, parent) in [(90, 9, 4), (95, 7, 9), (99, 9, 4), (100, 5, 4)] {
        graph
            .add_event(
                LineageEventId(event),
                GenomeId(child),
                &[LineageEdge::new(
                    GenomeId(parent),
                    GenomeId(child),
                    EdgeKind::VerticalMutation,
                )],
                MutationKind::Point,
                Tick(event),
                CellId(event),
                LineageId(10),
                None,
            )
            .unwrap();
    }
    for cursor in [0, 1, 4, 89, 90, 95, 99, 100, u64::MAX] {
        let expected: Vec<_> = graph
            .records_sorted()
            .into_iter()
            .filter(|record| record.event_id.raw() > cursor)
            .collect();
        assert_eq!(graph.records_sorted_after(LineageEventId(cursor)), expected);
    }
}

#[test]
fn event_order_survives_later_convergence_and_return_to_an_earlier_program() {
    let mut graph = LineageGraph::new();
    founder(&mut graph, 1, 1);
    founder(&mut graph, 2, 2);
    let mutation = |graph: &mut LineageGraph, child, parent, kind, lineage| {
        let tick = graph.next_event_id().raw();
        graph
            .add_mutation(
                GenomeId(child),
                &[GenomeId(parent)],
                kind,
                Tick(tick),
                CellId(100 + tick),
                LineageId(lineage),
                None,
            )
            .unwrap();
    };
    mutation(&mut graph, 3, 2, MutationKind::Point, 2);
    mutation(&mut graph, 2, 1, MutationKind::Point, 1);
    let restore = |original: &LineageGraph| {
        let mut records = original.export_records();
        records.reverse();
        let restored = LineageGraph::import_records(records).unwrap();
        assert_eq!(&restored, original);
    };
    // Event 3 has depth 1 even after the second occurrence of parent 2.
    restore(&graph);
    mutation(&mut graph, 1, 3, MutationKind::Deletion, 2);
    mutation(&mut graph, 4, 1, MutationKind::Point, 1);
    assert_eq!(graph.depth_of(GenomeId(1)), Some(0));
    assert_eq!(graph.depth_of(GenomeId(4)), Some(3));
    restore(&graph);
    // The parent program exists, but never at the claimed depth.
    let mut bad = graph.export_records();
    bad.iter_mut()
        .find(|r| r.genome_id == GenomeId(4))
        .unwrap()
        .birth_depth = 8;
    assert!(LineageGraph::import_records(bad).is_err());
}

#[test]
fn unordered_explicit_ids_keep_legacy_validation_with_repeated_parents_and_hgt() {
    let mut graph = LineageGraph::new();
    for (event, child, parent) in [
        (900, 1, None),
        (800, 2, None),
        (640, 3, Some(1)),
        (600, 3, Some(1)),
        (300, 4, Some(3)),
        (2, 5, Some(4)),
    ] {
        let mut edges = Vec::new();
        let kind = if let Some(parent) = parent {
            edges.push(LineageEdge::new(
                GenomeId(parent),
                GenomeId(child),
                EdgeKind::VerticalMutation,
            ));
            if child == 4 {
                edges.push(LineageEdge::new(
                    GenomeId(2),
                    GenomeId(child),
                    EdgeKind::HorizontalTransfer,
                ));
                MutationKind::HorizontalTransfer
            } else {
                MutationKind::Point
            }
        } else {
            MutationKind::Founder
        };
        graph
            .add_event(
                LineageEventId(event),
                GenomeId(child),
                &edges,
                kind,
                Tick(1000 - event),
                CellId(1000 - event),
                LineageId(1),
                None,
            )
            .unwrap();
    }
    let restored = LineageGraph::import_records(graph.export_records().into_iter().rev()).unwrap();
    assert_eq!(restored, graph);
    assert_eq!(
        restored.record(GenomeId(3)).unwrap().event_id,
        LineageEventId(600)
    );
    assert_eq!(restored.depth_of(GenomeId(5)), Some(3));
    assert_eq!(restored.next_event_id(), LineageEventId(901));
    let mut bad = graph.export_records();
    bad.retain(|r| r.genome_id != GenomeId(2));
    assert_eq!(
        LineageGraph::import_records(bad),
        Err(LineageError::UnknownParent(GenomeId(2)))
    );
    let mut bad = graph.export_records();
    bad.iter_mut()
        .find(|r| r.genome_id == GenomeId(4))
        .unwrap()
        .birth_depth = 3;
    assert_eq!(
        LineageGraph::import_records(bad),
        Err(LineageError::InvalidBirthDepth {
            genome: GenomeId(4),
            actual: 3,
            expected: 2
        })
    );
}

#[test]
fn legacy_graph_can_be_extended_even_if_its_first_child_has_the_lowest_id() {
    let mut graph = LineageGraph::new();
    for (event, genome) in [(10, 1), (20, 2)] {
        graph
            .add_event(
                LineageEventId(event),
                GenomeId(genome),
                &[],
                MutationKind::Root,
                Tick::ZERO,
                CellId(genome),
                LineageId(genome),
                None,
            )
            .unwrap();
    }
    graph
        .add_event(
            LineageEventId(1),
            GenomeId(3),
            &[LineageEdge::new(
                GenomeId(2),
                GenomeId(3),
                EdgeKind::VerticalMutation,
            )],
            MutationKind::Point,
            Tick(1),
            CellId(3),
            LineageId(2),
            None,
        )
        .unwrap();
    let mut imported = LineageGraph::import_records(graph.export_records()).unwrap();
    assert_eq!(graph, imported);
    for (tick, child, parent) in [(2, 2, 1), (3, 1, 2), (4, 4, 1)] {
        imported
            .add_mutation(
                GenomeId(child),
                &[GenomeId(parent)],
                MutationKind::Point,
                Tick(tick),
                CellId(tick + 2),
                LineageId(1),
                None,
            )
            .unwrap();
        let restored = LineageGraph::import_records(imported.export_records()).unwrap();
        assert_eq!(restored, imported);
        imported = restored;
    }
    assert_eq!(imported.depth_of(GenomeId(3)), Some(1));
    assert_eq!(imported.depth_of(GenomeId(4)), Some(3));
}

#[test]
fn unordered_prefix_includes_the_required_parent_depth_and_rejects_impossible_depths() {
    let mut graph = LineageGraph::new();
    founder(&mut graph, 1, 1);
    founder(&mut graph, 2, 2);
    for (event, child, parent) in [(90, 2, 1), (5, 3, 2)] {
        graph
            .add_event(
                LineageEventId(event),
                GenomeId(child),
                &[LineageEdge::new(
                    GenomeId(parent),
                    GenomeId(child),
                    EdgeKind::VerticalMutation,
                )],
                MutationKind::Point,
                Tick(3),
                CellId(event),
                LineageId(1),
                None,
            )
            .unwrap();
    }
    mutate(&mut graph, 4, &[3], MutationKind::Point, 1);
    mutate(&mut graph, 1, &[4], MutationKind::Point, 1);
    let records = graph.export_records();
    assert_eq!(
        graph,
        LineageGraph::import_records(records.clone()).unwrap()
    );
    let mut bad = records;
    bad.iter_mut()
        .find(|r| r.event_id == LineageEventId(5))
        .unwrap()
        .birth_depth = 3;
    assert!(LineageGraph::import_records(bad).is_err());
}

#[test]
fn event_id_overflow_keeps_every_index_and_the_allocator_unchanged() {
    let mut graph = LineageGraph::new();
    founder(&mut graph, 1, 1);
    let before = graph.clone();
    let result = graph.add_event(
        LineageEventId(u64::MAX),
        GenomeId(2),
        &[LineageEdge::new(
            GenomeId(1),
            GenomeId(2),
            EdgeKind::VerticalMutation,
        )],
        MutationKind::Point,
        Tick(1),
        CellId(2),
        LineageId(1),
        None,
    );
    assert_eq!(result, Err(LineageError::EventIdOverflow));
    assert_eq!(graph, before);
    let mut bad = graph.export_records();
    bad[0].event_id = LineageEventId(u64::MAX);
    assert_eq!(
        LineageGraph::import_records(bad),
        Err(LineageError::EventIdOverflow)
    );
}

#[test]
fn mixed_occurrences_keep_fate_and_depth_consistent_across_import() {
    let mut graph = LineageGraph::new();
    founder(&mut graph, 1, 1);
    founder(&mut graph, 2, 2);
    mutate(&mut graph, 3, &[1], MutationKind::Point, 1);
    mutate(&mut graph, 3, &[2], MutationKind::Deletion, 2);
    mutate(&mut graph, 3, &[1], MutationKind::Point, 1);
    let id = GenomeId(3);
    let second = graph.records_for_genome(id)[1].event_id;
    for fate in [
        LineageFate::Fixed,
        LineageFate::Extant,
        LineageFate::Extinct,
    ] {
        graph.set_event_fate(second, fate).unwrap();
        assert_eq!(graph.fate_of(id), Some(LineageFate::Extant));
        assert_eq!(graph.record_by_event(second).unwrap().fate, fate);
        let mut restored = LineageGraph::import_records(graph.export_records()).unwrap();
        assert_eq!(restored, graph);
        restored.mark_extant(id).unwrap();
        assert!(
            restored
                .records_for_genome(id)
                .iter()
                .all(|r| r.fate == LineageFate::Extant)
        );
        assert_eq!(restored.set_lineage_fate(LineageId(2), fate), 2);
        assert_eq!(restored, graph_with_founder_fate(&graph, fate));
        restored.mark_fixed(id).unwrap();
        restored.mark_extinct(id).unwrap();
        restored.mark_extant(id).unwrap();
        assert_eq!(
            restored,
            LineageGraph::import_records(restored.export_records()).unwrap()
        );
    }
    fn graph_with_founder_fate(source: &LineageGraph, fate: LineageFate) -> LineageGraph {
        let mut records = source.export_records();
        for record in &mut records {
            if record.lineage_id == LineageId(2) {
                record.fate = fate;
            }
        }
        LineageGraph::import_records(records).unwrap()
    }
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
fn repeated_mutations_and_hgt_occurrences_keep_unique_event_ids_and_depths() {
    let mut graph = LineageGraph::new();
    founder(&mut graph, 1, 1);
    mutate(&mut graph, 2, &[1], MutationKind::Point, 1); // depth 1
    mutate(&mut graph, 3, &[1], MutationKind::Insertion, 1); // depth 1
    mutate(&mut graph, 4, &[2], MutationKind::Point, 1); // depth 2

    // Convergent repeated occurrence of GenomeId(20) from different vertical
    // parents: both events coexist, and each computes max(parent depth) + 1.
    let first = graph
        .add_mutation(
            GenomeId(20),
            &[GenomeId(2)],
            MutationKind::Point,
            Tick(10),
            CellId(20),
            LineageId(1),
            None,
        )
        .expect("first occurrence");
    let first_event = first.event_id;
    let first_depth = first.birth_depth;
    let second = graph
        .add_mutation(
            GenomeId(20),
            &[GenomeId(4), GenomeId(3)],
            MutationKind::Crossover,
            Tick(11),
            CellId(21),
            LineageId(1),
            None,
        )
        .expect("repeated occurrence");
    let second_event = second.event_id;
    let second_depth = second.birth_depth;
    assert_ne!(first_event, second_event);
    assert_eq!(first_depth, 2); // depth(2)=1 -> 2
    assert_eq!(second_depth, 3); // max(depth(4)=2, depth(3)=1) + 1 = 3
    let occurrences = graph.records_for_genome(GenomeId(20));
    assert_eq!(occurrences.len(), 2);
    assert_eq!(occurrences[0].event_id, first_event);
    assert_eq!(occurrences[1].event_id, second_event);
    assert_eq!(graph.record(GenomeId(20)).unwrap().event_id, first_event);
    assert_eq!(graph.depth_of(GenomeId(20)), Some(2));

    // A child of a repeated genome uses the maximum occurrence depth.
    mutate(&mut graph, 21, &[20], MutationKind::Point, 1);
    assert_eq!(graph.depth_of(GenomeId(21)), Some(4)); // max(2,3)+1

    // HGT transfer adds a vertical recipient edge (depth +1) but donor depth
    // never contributes; repeated integration of the same GenomeId is kept.
    let hgt_first = graph
        .add_hgt_transfer(
            GenomeId(30),
            GenomeId(21),
            &[GenomeId(4)],
            Tick(20),
            CellId(30),
            LineageId(1),
            None,
        )
        .expect("first HGT occurrence");
    let hgt_first_event = hgt_first.event_id;
    let hgt_first_depth = hgt_first.birth_depth;
    let hgt_second = graph
        .add_hgt_transfer(
            GenomeId(30),
            GenomeId(2),
            &[GenomeId(4)],
            Tick(21),
            CellId(31),
            LineageId(1),
            None,
        )
        .expect("repeated HGT occurrence");
    assert_ne!(hgt_first_event, hgt_second.event_id);
    assert_eq!(hgt_first_depth, 5); // depth(21)=4 + 1, donor depth 2 ignored
    assert_eq!(hgt_second.birth_depth, 2); // depth(2)=1 + 1, donor depth 2 ignored
    assert_eq!(graph.records_for_genome(GenomeId(30)).len(), 2);

    // Export/import roundtrip preserves both repeated events and all typed
    // edges (Crossover edges on GenomeId(20) and HGT edges on GenomeId(30)).
    let exported = graph.export_records();
    let imported = LineageGraph::import_records(exported.clone()).expect("import succeeds");
    assert_eq!(imported, graph);
    assert_eq!(imported.export_records(), exported);
    assert_eq!(imported.records_for_genome(GenomeId(20)).len(), 2);
    assert_eq!(imported.records_for_genome(GenomeId(30)).len(), 2);
    let crossover_edges = imported
        .records_for_genome(GenomeId(20))
        .into_iter()
        .find(|record| record.event_id == second_event)
        .expect("second occurrence")
        .edges
        .clone();
    assert_eq!(crossover_edges.len(), 2);
    assert!(
        crossover_edges
            .iter()
            .all(|edge| edge.kind == EdgeKind::Crossover)
    );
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
    let err =
        LineageGraph::import_records([origin(1, 1, MutationKind::Founder, 0), hgt_only.clone()])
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
    let graph = LineageGraph::import_records([origin(1, 1, MutationKind::Founder, 0), hgt_only])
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

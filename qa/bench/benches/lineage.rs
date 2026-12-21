//! Convergent programs, deep history, and an observer caught up with a long run.
use std::hint::black_box;
use std::time::Duration;

use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use vitagene_core::{CellId, GenomeId, Tick};
use vitagene_lineage::{LineageEventId, LineageGraph, LineageId, MutationKind};

fn root() -> LineageGraph {
    let mut graph = LineageGraph::new();
    graph
        .add_founder(GenomeId(1), Tick::ZERO, CellId(1), LineageId(1), None)
        .unwrap();
    graph
}

fn insert(graph: &mut LineageGraph, genome: u64, parent: u64, id: u64) {
    graph
        .add_mutation(
            GenomeId(genome),
            &[GenomeId(parent)],
            MutationKind::GenomeDuplication,
            Tick(id),
            CellId(id),
            LineageId(1),
            None,
        )
        .unwrap();
    graph.mark_extant(GenomeId(genome)).unwrap();
}

fn family(n: u64) -> LineageGraph {
    // All children share one program. Each has an independent history.
    let mut graph = root();
    for i in 0..n {
        insert(&mut graph, 2, 1, i + 2);
    }
    for i in 0..n {
        insert(&mut graph, i + 3, 2, n + i + 2);
    }
    graph
}

fn chain(n: u64) -> LineageGraph {
    let mut graph = root();
    for i in 0..n {
        insert(&mut graph, i + 2, i + 1, i + 2);
    }
    graph
}

fn bench_lineage(c: &mut Criterion) {
    let mut group = c.benchmark_group("lineage");
    group.sample_size(15);
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(3));
    for n in [256, 512, 1024] {
        let reference = family(n);
        assert_eq!(reference.records_for_genome(GenomeId(2)).len(), n as usize);
        assert_eq!(reference.depth_of(GenomeId(n + 2)), Some(2));
        assert_eq!(
            LineageGraph::import_records(reference.export_records()).unwrap(),
            reference
        );
        group.throughput(Throughput::Elements(2 * n));
        group.bench_function(BenchmarkId::new("convergence", n), |b| {
            b.iter_with_large_drop(|| family(black_box(n)));
        });
        let chain = chain(n);
        let mut records = chain.export_records();
        records.reverse();
        assert_eq!(
            LineageGraph::import_records(records.clone()).unwrap(),
            chain
        );
        group.throughput(Throughput::Elements(n + 1));
        group.bench_function(BenchmarkId::new("restore_chain", n), |b| {
            b.iter_batched(
                || records.clone(),
                |records| black_box(LineageGraph::import_records(records).unwrap()),
                BatchSize::PerIteration,
            );
        });
    }
    group.finish();
    let mut group = c.benchmark_group("lineage_observer");
    let graph = family(5_000);
    let cursor = LineageEventId(10_000);
    let full = || {
        graph
            .records_sorted()
            .into_iter()
            .filter(|record| record.event_id > cursor)
            .collect::<Vec<_>>()
    };
    assert_eq!(full().len(), 1);
    assert_eq!(graph.records_sorted_after(cursor), full());
    group.bench_function("scan_10001", |b| b.iter(|| black_box(full())));
    group.bench_function("delta_1", |b| {
        b.iter(|| black_box(graph.records_sorted_after(cursor)))
    });
    group.finish();
}

criterion_group!(benches, bench_lineage);
criterion_main!(benches);

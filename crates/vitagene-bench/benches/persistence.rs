//! Criterion micro-benchmarks for the persistence CAS store.
//!
//! Run with:
//! `cargo bench -p vitagene-bench --bench persistence`
//!
//! The checkpoint commit/load/verify path is measured by the existing
//! `crates/vitagene-persistence/examples/persistence_perf.rs` smoke example;
//! this bench isolates the CAS encode/compress/fsync/read hot path with a
//! 64 KiB payload in a tempdir.

use std::hint::black_box;
use std::time::Duration;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use tempfile::tempdir;
use vitagene_persistence::{
    CasStore, CommitRequest, DEFAULT_AUTOSAVE_COMPRESSION_LEVEL, WorldRepository,
};
use vitagene_protocol::{BranchId, CheckpointReason, ObjectKind, V1_SCHEMA_VERSION, WorldSnapshot};

const PAYLOAD_BYTES: usize = 64 * 1024;
const PAYLOAD_COUNTER_BYTES: usize = 8;

fn deterministic_payload() -> Vec<u8> {
    let mut payload = vec![0u8; PAYLOAD_BYTES];
    let mut state = 0x1234_5678_9abc_def0u64;
    for chunk in payload.chunks_mut(8) {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let bytes = state.to_le_bytes();
        for (out, byte) in chunk.iter_mut().zip(bytes) {
            *out = byte;
        }
    }
    payload
}

fn bench_cas(c: &mut Criterion) {
    let dir = tempdir().expect("tempdir");
    let store = CasStore::new(dir.path()).expect("CAS store");
    let base = deterministic_payload();

    let mut group = c.benchmark_group("persistence_cas");
    group.sample_size(20);
    group.measurement_time(Duration::from_secs(3));

    let mut counter = 0u64;
    group.bench_function("put_raw_new_64kib", |b| {
        b.iter_batched(
            || {
                counter = counter.wrapping_add(1);
                let mut payload = base.clone();
                payload[..PAYLOAD_COUNTER_BYTES].copy_from_slice(&counter.to_le_bytes());
                payload
            },
            |payload| {
                let outcome = store
                    .put_raw(
                        ObjectKind::AnalyticsSegment,
                        V1_SCHEMA_VERSION,
                        &payload,
                        DEFAULT_AUTOSAVE_COMPRESSION_LEVEL,
                    )
                    .expect("put_raw succeeds");
                black_box(outcome.digest)
            },
            BatchSize::LargeInput,
        );
    });

    let stored = store
        .put_raw(
            ObjectKind::AnalyticsSegment,
            V1_SCHEMA_VERSION,
            &base,
            DEFAULT_AUTOSAVE_COMPRESSION_LEVEL,
        )
        .expect("seed object");
    let digest = stored.digest;

    group.bench_function("get_payload_64kib", |b| {
        b.iter(|| {
            let payload = store.get_payload(&digest).expect("get_payload succeeds");
            black_box(payload.len())
        });
    });

    group.bench_function("put_raw_existing_dedup_64kib", |b| {
        b.iter(|| {
            let outcome = store
                .put_raw(
                    ObjectKind::AnalyticsSegment,
                    V1_SCHEMA_VERSION,
                    &base,
                    DEFAULT_AUTOSAVE_COMPRESSION_LEVEL,
                )
                .expect("dedup put_raw succeeds");
            black_box(outcome.created)
        });
    });
    group.finish();

    // Reference repository checkpoint path on the small protocol fixture
    // (synchronous fsync per object; kept small so CI runs stay bounded).
    let mut group = c.benchmark_group("persistence_repository");
    group.sample_size(10);
    group.measurement_time(Duration::from_secs(3));

    group.bench_function("checkpoint_commit_fixture", |b| {
        let snapshot = WorldSnapshot::fixture_v1();
        b.iter_batched(
            || {
                let dir = tempdir().expect("tempdir");
                let repo = WorldRepository::open(dir.path()).expect("repo opens");
                (dir, repo)
            },
            |(_dir, repo)| {
                let branch = BranchId::from_u128(1);
                let request = CommitRequest::manual(branch, None, "bench-fixture")
                    .with_branch_name("main")
                    .with_reasons(vec![CheckpointReason::Manual]);
                let checkpoint = repo
                    .commit_snapshot(&snapshot, request)
                    .expect("fixture checkpoint commits");
                black_box(checkpoint)
            },
            BatchSize::PerIteration,
        );
    });

    group.bench_function("checkpoint_load_fixture", |b| {
        b.iter_batched(
            || {
                let dir = tempdir().expect("tempdir");
                let repo = WorldRepository::open(dir.path()).expect("repo opens");
                let branch = BranchId::from_u128(1);
                let request = CommitRequest::manual(branch, None, "bench-fixture")
                    .with_branch_name("main")
                    .with_reasons(vec![CheckpointReason::Manual]);
                let checkpoint = repo
                    .commit_snapshot(&WorldSnapshot::fixture_v1(), request)
                    .expect("fixture checkpoint commits");
                (dir, repo, checkpoint)
            },
            |(_dir, repo, checkpoint)| {
                let loaded = repo
                    .load_checkpoint(checkpoint)
                    .expect("fixture checkpoint loads");
                black_box(loaded.cell_pages.len())
            },
            BatchSize::PerIteration,
        );
    });
    group.finish();
}

criterion_group!(benches, bench_cas);
criterion_main!(benches);

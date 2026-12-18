//! Persistence performance smoke example (P4).
//!
//! Run with:
//! `cargo run -p vitagene-persistence --release --example persistence_perf -- --pages 10000`
//!
//! Builds a synthetic snapshot with one cell + one VM page per 4096-ID page,
//! commits it, restores it, verifies per-checkpoint health, reports storage
//! usage and times an immediate GC pass on an orphan object. No performance
//! numbers are asserted; this tool exists to measure the reference backend on
//! the current machine.

use std::time::Instant;

use tempfile::tempdir;
use vitagene_persistence::{CommitRequest, GcOptions, WorldRepository};
use vitagene_protocol::dto::{CellPageV1, VmPageV1};
use vitagene_protocol::{
    BranchId, CheckpointReason, Digest, ObjectKind, V1_SCHEMA_VERSION, WorldSnapshot,
    compute_content_digest,
};

const PAGE_SPAN: u64 = 4096;
const SUPPORTED_PAGES: &str = "10000, 100000";

fn synthetic_snapshot(pages: usize) -> WorldSnapshot {
    let mut snapshot = WorldSnapshot::fixture_v1();
    let genome_payload = snapshot.genomes[0].encode_payload().unwrap();
    let genome_digest =
        compute_content_digest(ObjectKind::Genome, V1_SCHEMA_VERSION, &genome_payload);
    let mut cell_pages = Vec::with_capacity(pages);
    let mut vm_pages = Vec::with_capacity(pages);
    for page in 0..pages as u64 {
        let start_id = page * PAGE_SPAN;
        let id = start_id + 1;
        cell_pages.push(CellPageV1 {
            schema_version: V1_SCHEMA_VERSION,
            start_id,
            ids: vec![id],
            pos_x_q16_16: vec![65_536],
            pos_y_q16_16: vec![65_536],
            vel_x_q16_16: vec![0],
            vel_y_q16_16: vec![0],
            orientation_q16_16: vec![0],
            age_ticks: vec![1],
            integrity_q16_16: vec![65_536],
            energy_q16_16: vec![50_000],
            resources_q16_16: vec![1_000],
            phenotype_q16_16: vec![1],
            genome_digests: vec![genome_digest],
        });
        vm_pages.push(VmPageV1 {
            schema_version: V1_SCHEMA_VERSION,
            start_id,
            ids: vec![id],
            ip: vec![1],
            active_gene: vec![1],
            exec_state: vec![0],
            fuel_q16_16: vec![1_000],
            timers: vec![0],
            memory: vec![vec![0x60, 0x01]],
            epigenome: vec![vec![0]],
        });
    }
    snapshot.cell_pages = cell_pages;
    snapshot.vm_pages = vm_pages;
    snapshot.scheduler.next_cell_id = (pages as u64) * PAGE_SPAN + 2;
    snapshot
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut pages = 10_000usize;
    let args: Vec<String> = std::env::args().collect();
    let mut idx = 1;
    while idx < args.len() {
        match args[idx].as_str() {
            "--pages" => {
                idx += 1;
                pages = args.get(idx).ok_or("--pages requires a value")?.parse()?;
            }
            "--help" | "-h" => {
                println!("usage: persistence_perf [--pages N] (suggested: {SUPPORTED_PAGES})");
                return Ok(());
            }
            other => return Err(format!("unknown argument {other:?}").into()),
        }
        idx += 1;
    }

    let build_start = Instant::now();
    let snapshot = synthetic_snapshot(pages);
    let snapshot_build_ms = build_start.elapsed().as_secs_f64() * 1000.0;
    let sections = snapshot.encode_sections()?;
    let raw_section_bytes: u64 = sections
        .iter()
        .map(|s| s.canonical_payload.len() as u64)
        .sum();

    let dir = tempdir()?;
    let repo = WorldRepository::open(dir.path())?;
    let branch_id = BranchId::from_u128(1);

    let commit_start = Instant::now();
    let checkpoint = repo.commit_snapshot(
        &snapshot,
        CommitRequest::manual(branch_id, None, "persistence-perf")
            .with_branch_name("main")
            .with_reasons(vec![CheckpointReason::Manual])
            .with_compression_level(3),
    )?;
    let commit_ms = commit_start.elapsed().as_secs_f64() * 1000.0;

    let load_start = Instant::now();
    let loaded = repo.load_checkpoint(checkpoint)?;
    let load_ms = load_start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(loaded.state_hash()?, snapshot.state_hash()?);
    assert_eq!(loaded.cell_pages.len(), snapshot.cell_pages.len());
    assert_eq!(loaded.vm_pages.len(), snapshot.vm_pages.len());

    let health_start = Instant::now();
    let health = repo.verify_checkpoint(checkpoint)?;
    let health_ms = health_start.elapsed().as_secs_f64() * 1000.0;
    assert!(health.healthy, "health verification failed: {health:?}");

    let usage_start = Instant::now();
    let usage = repo.storage_usage()?;
    let usage_ms = usage_start.elapsed().as_secs_f64() * 1000.0;

    // Measure GC planning/apply on an unreferenced orphan object.
    let orphan: Digest = repo
        .cas()
        .put_raw(ObjectKind::AnalyticsSegment, 1, b"gc-orphan", 3)?
        .digest;
    let gc_start = Instant::now();
    let gc_report = repo.gc_apply(&GcOptions::immediate(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs() as i64,
    ))?;
    let gc_ms = gc_start.elapsed().as_secs_f64() * 1000.0;
    assert!(gc_report.swept_objects.contains(&orphan));

    println!(
        "pages={pages} cell_pages={} vm_pages={}",
        snapshot.cell_pages.len(),
        snapshot.vm_pages.len()
    );
    println!("snapshot_build_ms={snapshot_build_ms:.2}");
    println!("raw_section_bytes={raw_section_bytes}");
    println!("commit_ms={commit_ms:.2}");
    println!("load_ms={load_ms:.2}");
    println!("verify_checkpoint_ms={health_ms:.2}");
    println!("storage_usage_ms={usage_ms:.2}");
    println!("gc_immediate_ms={gc_ms:.2}");
    println!(
        "logical_bytes={} unique_raw_bytes={} physical_object_bytes={} physical_bytes={} objects={} dedup_ratio={:.4}",
        usage.logical_bytes,
        usage.unique_raw_bytes,
        usage.physical_object_bytes,
        usage.physical_bytes,
        usage.object_count,
        usage.dedup_ratio
    );
    Ok(())
}

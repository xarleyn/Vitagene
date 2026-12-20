//! VIT-30. Independent call samples, separate from full-tick measurements.
//! Each child writes a real, retained v2 repository into a fresh directory.
//! Run: cargo run --locked --release -p vitagene-bench --example baseline_10k
//!      -- --out-dir <new-directory> --samples 20

#[path = "baseline_10k/workloads.rs"]
mod workloads;

use std::collections::BTreeMap;
use std::env;
use std::fs::{self, File};
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::json;
use vitagene_bench::config::{BenchmarkKind, DEFAULT_SEED, E10K_WORLD_CELLS};
use vitagene_bench::env::{probe_engine, probe_environment, probe_git_commit};
use vitagene_bench::{memory, stats};
use vitagene_persistence::{CommitRequest, DEFAULT_MANUAL_COMPRESSION_LEVEL, WorldRepository};
use vitagene_scheduler::{HOST_BRANCH_ID, HOST_WORLD_ID, Simulation};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const USAGE: &str = "baseline_10k --out-dir <new-directory> --samples <1..=100>";
const CONTINUATION_TICKS: u64 = 6;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Checks {
    moves: u64,
    cells: usize,
    tick: u64,
    vm_instructions: u64,
    scoped_counters: usize,
    live_careers: usize,
    checkpoint_id: String,
    state_hash: String,
    continued_hash: String,
    raw_sections_bytes: BTreeMap<String, u64>,
    raw_snapshot_bytes: u64,
    raw_with_manifest_bytes: u64,
    cas_object_count: u64,
    cas_bytes: u64,
}

#[derive(Serialize, Deserialize)]
struct Sample {
    checks: Checks,
    calls_ms: BTreeMap<String, f64>,
    catalog_bytes: u64,
    staging_bytes: u64,
    open_repository_bytes: u64,
    closed_repository_bytes: u64,
    rss_after_restore_bytes: Option<u64>,
    rss_peak_through_restore_bytes: Option<u64>,
}

fn elapsed_ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

// Closing the last SQLite connection can remove WAL/SHM. Count retained file
// lengths separately, without following links or reopening the repository.
fn retained_bytes(dir: &Path) -> std::io::Result<u64> {
    let mut total = 0;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_file() {
            total += entry.metadata()?.len();
        } else if kind.is_dir() {
            total += retained_bytes(&entry.path())?;
        }
    }
    Ok(total)
}

fn measure(dir: &Path) -> Result<Sample> {
    let (mut passive, moves) = workloads::movement_batch();
    let start = Instant::now();
    passive.resolve_action_envelopes(&moves)?;
    let actions_ms = elapsed_ms(start);
    workloads::check_movement(&passive);
    drop(passive);

    let mut sim = workloads::evolving();
    let mut chemistry = sim.chemistry().clone();
    let mut fields = sim.world().clone();
    let start = Instant::now();
    let audit = chemistry.step(&mut fields)?;
    let fields_ms = elapsed_ms(start);
    assert!(audit.is_conserved());
    drop(fields);

    // Measure the production full v2 path, including v12 instruction counters.
    // Opening the empty repository happens before the first timed capture.
    let repo = WorldRepository::open(dir)?;
    let request = CommitRequest::manual(HOST_BRANCH_ID, None, "vitagene-bench-10k");
    let begin_save = Instant::now();
    let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID)?;
    let begin_commit = Instant::now();
    let checkpoint = repo.commit_snapshot_v2(&snapshot, request)?;
    let end_save = Instant::now();
    drop(repo);

    // Reopen the catalog and read actual CAS files. OS caches are not flushed.
    let begin_restore = Instant::now();
    let repo = WorldRepository::open(dir)?;
    let loaded = repo.load_checkpoint_v2(checkpoint)?;
    let mut restored = Simulation::from_snapshot_v2(&loaded)?;
    let restore_ms = elapsed_ms(begin_restore);
    let rss = memory::sample();

    // The state hash alone cannot detect missing career or scoped counters.
    let long = snapshot
        .scheduler
        .long_state
        .as_ref()
        .ok_or("missing v12 counters")?;
    assert_eq!(long.cell_instructions.len(), sim.cells().len());
    assert!(long.cell_instructions.iter().all(|c| c.instructions > 0));
    assert_eq!(
        long.vm_instructions_u128,
        u128::from(sim.counters().vm_instructions)
    );
    assert_eq!(
        long.cell_instructions
            .iter()
            .map(|c| c.instructions)
            .sum::<u128>(),
        long.vm_instructions_u128
    );
    let careers = snapshot
        .scheduler
        .careers
        .as_ref()
        .ok_or("missing careers")?;
    assert_eq!(careers.live.len(), sim.cells().len());
    assert!(snapshot == loaded, "loaded snapshot differs from capture");
    assert!(
        restored.to_snapshot_v2_complete(HOST_WORLD_ID)? == snapshot,
        "restored snapshot differs from capture"
    );
    assert_eq!(sim.counters(), restored.counters());
    assert_eq!(sim.state_hash(), restored.state_hash());
    assert!(restored.audit().balanced);
    let state_hash = sim.state_hash_hex();

    // The section total excludes the manifest. The CAS total includes the
    // manifest and every .vgo header. The catalog is reported separately.
    let usage = repo.storage_usage()?;
    assert_eq!(usage.checkpoint_count, 1);
    let mut sections = BTreeMap::new();
    for section in snapshot.encode_sections()? {
        *sections
            .entry(format!("{:?}", section.kind))
            .or_insert(0_u64) += section.canonical_payload.len() as u64;
    }
    let raw_snapshot_bytes = sections.values().sum();
    assert!(usage.unique_raw_bytes > raw_snapshot_bytes);
    assert_eq!(usage.unique_raw_bytes, usage.logical_bytes);
    assert_eq!(
        usage.physical_object_bytes,
        repo.catalog()
            .object_rows()?
            .iter()
            .map(|row| row.stored_bytes)
            .sum::<u64>()
    );
    drop(repo);

    sim.run_ticks(CONTINUATION_TICKS)?;
    restored.run_ticks(CONTINUATION_TICKS)?;
    assert!(sim.audit().balanced && restored.audit().balanced);
    assert_eq!(sim.state_hash(), restored.state_hash());
    assert_eq!(sim.counters(), restored.counters());
    assert!(
        sim.to_snapshot_v2_complete(HOST_WORLD_ID)?
            == restored.to_snapshot_v2_complete(HOST_WORLD_ID)?,
        "continuation lost snapshot data"
    );

    Ok(Sample {
        checks: Checks {
            moves: moves.len() as u64,
            cells: snapshot.cells.cells.len(),
            tick: snapshot.scheduler.tick,
            vm_instructions: snapshot.scheduler.counters.vm_instructions,
            scoped_counters: long.cell_instructions.len(),
            live_careers: careers.live.len(),
            checkpoint_id: checkpoint.to_hex(),
            state_hash,
            continued_hash: sim.state_hash_hex(),
            raw_sections_bytes: sections,
            raw_snapshot_bytes,
            raw_with_manifest_bytes: usage.unique_raw_bytes,
            cas_object_count: usage.object_count,
            cas_bytes: usage.physical_object_bytes,
        },
        calls_ms: BTreeMap::from([
            ("resolve_moves".into(), actions_ms),
            ("chemistry_step".into(), fields_ms),
            (
                "capture".into(),
                (begin_commit - begin_save).as_secs_f64() * 1000.0,
            ),
            (
                "commit".into(),
                (end_save - begin_commit).as_secs_f64() * 1000.0,
            ),
            (
                "capture_and_commit".into(),
                (end_save - begin_save).as_secs_f64() * 1000.0,
            ),
            ("reopen_load_restore".into(), restore_ms),
        ]),
        catalog_bytes: usage.catalog_bytes,
        staging_bytes: usage.staging_bytes,
        open_repository_bytes: usage.physical_bytes,
        closed_repository_bytes: retained_bytes(dir)?,
        rss_after_restore_bytes: rss.map(|m| m.steady_bytes),
        rss_peak_through_restore_bytes: rss.map(|m| m.peak_bytes),
    })
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let file = File::create_new(path)?;
    serde_json::to_writer_pretty(file, value)?;
    Ok(())
}

fn suite(dir: &Path, count: usize) -> Result<()> {
    let exe = env::current_exe()?;
    let environment =
        probe_environment("Sequential independent 10k calls. Other system load unmeasured.");
    let mut samples: Vec<Sample> = Vec::with_capacity(count);
    for index in 1..=count {
        let run = dir.join(format!("sample-{index:03}"));
        let status = Command::new(&exe)
            .arg("--single")
            .arg(&run)
            .env("TEMP", dir)
            .env("TMP", dir)
            .status()?;
        if !status.success() {
            return Err(format!(
                "sample {index} failed ({status}), retained {}",
                run.display()
            )
            .into());
        }
        let sample: Sample = serde_json::from_reader(File::open(run.join("sample.json"))?)?;
        if let Some(first) = samples.first() {
            assert_eq!(first.checks, sample.checks, "sample {index} differs");
        }
        eprintln!("sample {index}/{count} passed");
        samples.push(sample);
    }
    let mut calls_ms = BTreeMap::new();
    for name in samples[0].calls_ms.keys() {
        let values: Vec<_> = samples.iter().map(|s| s.calls_ms[name]).collect();
        calls_ms.insert(
            name,
            json!({
                "p50": stats::percentile(&values, 0.50),
                "p95": stats::percentile(&values, 0.95),
                "max": stats::percentile(&values, 1.0)
            }),
        );
    }
    let report = json!({
        "schema": "vitagene.isolated-10k",
        "schema_version": 1,
        "git_commit": probe_git_commit(),
        "engine": probe_engine(),
        "environment": environment,
        "method": "One fresh process and empty repository per sample. Nearest-rank p50/p95. OS caches retained. RSS includes source and restored worlds.",
        "config": {
            "seed": DEFAULT_SEED, "workers": 1, "samples": count,
            "moves": "P10K tick 0, one MOVE per cell in ID order, heading 0, distance 0.5",
            "fields_and_save": "E10K after warmup, isolated Chemistry::step on cloned fields, original state saved",
            "field_side": E10K_WORLD_CELLS, "warmup_ticks": BenchmarkKind::E10k.default_warmup_ticks(),
            "continuation_ticks": CONTINUATION_TICKS,
            "format": "WorldSnapshotV2 complete, manual commit, CAS .vgo and SQLite",
            "zstd_level": DEFAULT_MANUAL_COMPRESSION_LEVEL,
        },
        "calls_ms": calls_ms, "checks": samples[0].checks,
        "retained_repository_bytes": samples.iter().map(|s| s.closed_repository_bytes).sum::<u64>(),
        "raw": samples,
    });
    write_json(&dir.join("report.json"), &report)?;
    println!("{}", serde_json::to_string_pretty(&calls_ms)?);
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [single, path] if single == "--single" => {
            let dir = Path::new(path);
            fs::create_dir(dir)?;
            let sample = measure(&dir.join("repository"))?;
            write_json(&dir.join("sample.json"), &sample)
        }
        [out, path, samples, number] if out == "--out-dir" && samples == "--samples" => {
            let count = number.to_str().ok_or(USAGE)?.parse::<usize>()?;
            if !(1..=100).contains(&count) {
                return Err(USAGE.into());
            }
            let dir = Path::new(path);
            fs::create_dir(dir)?;
            suite(&dir.canonicalize()?, count)
        }
        _ => Err(USAGE.into()),
    }
}

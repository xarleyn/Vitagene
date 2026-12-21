//! Vitagene headless CLI: deterministic fixed-step simulation runner.
//!
//! Runs the real scheduler vertical slice (`vitagene-scheduler`) from the
//! command line with no UI/GPU dependencies. Prints periodic summaries, a
//! final conservation audit/summary, counters and the canonical state hash.
//! Also provides a `--bench` throughput mode for 1k/10k+ cell baselines.
//!
//! # Usage
//! ```text
//! vitagene-headless [--seed <u64>] [--ticks <u64>] [--cells <u32>]
//!                   [--width <u32>] [--height <u32>] [--max-cells <u32>]
//!                   [--genome <path>] [--scenario <json>]
//!                   [--summary-every <ticks>] [--report-json <path|->]
//!                   [--metrics-out <path>] [--checkpoint-out <dir>]
//!                   [--replay-out <path>] [--artifacts-out <path>]
//!                   [--bundle-out <path>] [--verify-artifacts <path>]
//!                   [--verify-bundle <path>] [--verify-report <path>]
//!                   [--leaderboard-out <path>] [--leaderboard-group <name>]
//!                   [--leaderboard-sort <metric>] [--leaderboard-top <n>]
//!                   [--no-timing] [--bench]
//! ```
//!
//! Defaults: scenario-less Genesis-like world (`SimConfig::default`), 8
//! founder cells, 120 ticks (2 seconds at 60 Hz), 60-tick summary cadence,
//! embedded reference genome G0 (`genomes/reference/g0_phototroph.asm`).

mod artifacts;
mod assets;
mod bundle;
mod cli;
#[cfg(feature = "virtual-cluster")]
mod cluster;
mod data_dir;
mod evolution_tree;
mod export;
mod grid;
mod leaderboard;
mod maintenance;
mod manifest;
mod metrics;
mod replay;
mod run;
mod scenario;
mod scenario_json;
mod scenario_shared;
mod verify;
mod version;

use std::process::ExitCode;

use cli::parse_args;
use run::run;

use vitagene_cell::units::u_raw;
use vitagene_protocol::{BranchId, WorldId};

/// Built-in passive genome used by `--bench` (1 instruction: HALT).
const BENCH_GENOME_ASM: &str = "GENE Idle\n    HALT\nEND\n";
/// Default tick count for normal runs.
const DEFAULT_TICKS: u64 = scenario_shared::DEFAULT_SCENARIO_TICKS;
/// Default summary interval in ticks.
const DEFAULT_SUMMARY_EVERY: u64 = scenario_shared::DEFAULT_SCENARIO_SUMMARY_EVERY;
/// Default founder cell count for `--bench`.
const DEFAULT_BENCH_CELLS: u32 = 1_000;
/// Default tick count for `--bench`.
const DEFAULT_BENCH_TICKS: u64 = 30;
/// Initial cell energy for benchmark runs (`4096u`, max cell capacity) so
/// 1k/10k cells stay alive for the measured window without evolving.
const BENCH_INITIAL_ENERGY_RAW: i32 = u_raw(4_096);
/// Benchmark founder spacing (~2.2 world units) to fit 1k/10k cells without
/// overlapping soft-disc contacts in the auto-sized benchmark world.
const BENCH_SPACING_RAW: i32 = 144_179;
/// Deterministic world identity used for headless v2 checkpoint exports.
const HEADLESS_WORLD_ID: WorldId = WorldId::from_bytes(*b"vitagene-head001");
/// Deterministic branch identity used for headless v2 checkpoint exports.
const HEADLESS_BRANCH_ID: BranchId = BranchId::from_bytes(*b"vitagene-br-0001");

fn main() -> ExitCode {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    match raw_args.split_first() {
        Some((command, args)) if command == "grid" => return grid_command(args),
        #[cfg(feature = "virtual-cluster")]
        Some((command, args)) if command == "cluster" => return cluster::run(args),
        _ => {}
    }
    if raw_args.first().map(String::as_str) == Some("replay") {
        let replay_args = raw_args[1..].to_vec();
        let args = match parse_args(replay_args) {
            Ok(args) => args,
            Err(message) => {
                eprintln!("error: {message}");
                return ExitCode::from(2);
            }
        };
        if args.help {
            cli::print_replay_help();
            return ExitCode::SUCCESS;
        }
        if args.version {
            println!("{}", version::version_line("vitagene-headless replay"));
            return ExitCode::SUCCESS;
        }
        return match replay::run_replay_command(&args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("error: {message}");
                ExitCode::from(1)
            }
        };
    }
    if maintenance::is_command(raw_args.first().map(String::as_str)) {
        return match maintenance::run(raw_args) {
            Ok(code) => ExitCode::from(code),
            Err(maintenance::MaintenanceError::Usage(message)) => {
                eprintln!("error: {message}");
                ExitCode::from(2)
            }
            Err(maintenance::MaintenanceError::Failed(message)) => {
                eprintln!("error: {message}");
                ExitCode::from(1)
            }
        };
    }
    let args = match parse_args(raw_args) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::from(2);
        }
    };
    exit_result(run(args))
}

fn grid_command(args: &[String]) -> ExitCode {
    if args.is_empty()
        || args
            .iter()
            .any(|arg| matches!(arg.as_str(), "-h" | "--help"))
    {
        cli::print_grid_help();
        return ExitCode::SUCCESS;
    }
    match args[0].as_str() {
        "run" | "merge" => exit_result(grid::run(args)),
        "fork" | "compare" => exit_result(evolution_tree::run(args)),
        _ => {
            eprintln!("Неизвестная команда grid `{}`. См. grid --help", args[0]);
            ExitCode::from(2)
        }
    }
}

fn exit_result(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/headless.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/release_assets_tests.rs"]
mod release_assets_tests;

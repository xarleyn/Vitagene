//! `vitagene-bench` CLI: single reproducible end-to-end run and suite driver.

use std::path::PathBuf;
use std::process::ExitCode;

use vitagene_bench::config::{BenchmarkKind, DEFAULT_REPEATS, DEFAULT_SEED};
use vitagene_bench::env::{load_environment_from_env, load_environment_json};
use vitagene_bench::runner::{RunOptions, run_single, write_report_file};
use vitagene_bench::suite::{SuiteOptions, run_suite};

const HELP: &str = "\
vitagene-bench — Criterion + end-to-end benchmark harness (vitagene.bench-report v1)

USAGE:
  vitagene-bench list
  vitagene-bench run --benchmark-id <P1K|P10K|E10K> [OPTIONS]
  vitagene-bench suite --out-dir <DIR> [OPTIONS]

RUN OPTIONS:
  --benchmark-id <ID>        built-in profile: P1K, P10K, E10K
  --seed <u64>               master seed (default 42)
  --ticks <u64>              measured ticks (default: profile default)
  --warmup-ticks <u64>       warmup ticks excluded from timing (default: profile default)
  --repeat-index <u32>       repeat index recorded in the report (default 1)
  --workers <u32>            execution workers: 1, 2, 4 or 8 (default 1)
  --notes <text>             background load notes stored in environment
  --environment-json <path>  reuse pre-probed environment JSON
  --run-id <id>              override generated run_id (deterministic tests)
  --out <path>               write report JSON to path instead of stdout
  --deterministic-out <path> also write the deterministic report projection

SUITE OPTIONS:
  --out-dir <DIR>            output directory for raw/aggregate JSON reports
  --benchmarks <list>        comma-separated IDs (default P1K,P10K,E10K)
  --seeds <list>             comma-separated seeds (default 42)
  --repeats <u32>            independent child-process repeats (default 5)
  --ticks <u64>              override measured ticks for all profiles
  --warmup-ticks <u64>       override warmup ticks for all profiles
  --workers <u32>            execution workers: 1, 2, 4 or 8 (default 1)
  --notes <text>             background load notes stored in environment

EXIT CODES: 0 success, 2 argument/IO/run error.
";

#[derive(Debug, Clone, PartialEq, Eq)]
enum Command {
    Help,
    List,
    Run(RunArgs),
    Suite(SuiteArgs),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RunArgs {
    benchmark_id: String,
    seed: Option<u64>,
    ticks: Option<u64>,
    warmup_ticks: Option<u64>,
    repeat_index: u32,
    workers: u32,
    notes: String,
    out: Option<PathBuf>,
    deterministic_out: Option<PathBuf>,
    environment_json: Option<PathBuf>,
    run_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SuiteArgs {
    out_dir: PathBuf,
    benchmarks: Vec<String>,
    seeds: Vec<u64>,
    repeats: u32,
    ticks: Option<u64>,
    warmup_ticks: Option<u64>,
    workers: u32,
    notes: String,
}

fn parse_u64(value: &str, flag: &str) -> Result<u64, String> {
    value
        .parse::<u64>()
        .map_err(|_| format!("invalid value `{value}` for {flag}: expected unsigned integer"))
}

fn parse_u32(value: &str, flag: &str) -> Result<u32, String> {
    value.parse::<u32>().map_err(|_| {
        format!("invalid value `{value}` for {flag}: expected unsigned 32-bit integer")
    })
}

fn require_value<I: Iterator<Item = String>>(iter: &mut I, flag: &str) -> Result<String, String> {
    iter.next()
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn parse_run_args<I: Iterator<Item = String>>(mut iter: I) -> Result<RunArgs, String> {
    let mut benchmark_id: Option<String> = None;
    let mut args = RunArgs {
        benchmark_id: String::new(),
        seed: None,
        ticks: None,
        warmup_ticks: None,
        repeat_index: 1,
        workers: 1,
        notes: String::new(),
        out: None,
        deterministic_out: None,
        environment_json: None,
        run_id: None,
    };
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--benchmark-id" => benchmark_id = Some(require_value(&mut iter, "--benchmark-id")?),
            "--seed" => {
                args.seed = Some(parse_u64(&require_value(&mut iter, "--seed")?, "--seed")?)
            }
            "--ticks" => {
                args.ticks = Some(parse_u64(&require_value(&mut iter, "--ticks")?, "--ticks")?)
            }
            "--warmup-ticks" => {
                args.warmup_ticks = Some(parse_u64(
                    &require_value(&mut iter, "--warmup-ticks")?,
                    "--warmup-ticks",
                )?)
            }
            "--repeat-index" => {
                args.repeat_index = parse_u32(
                    &require_value(&mut iter, "--repeat-index")?,
                    "--repeat-index",
                )?
            }
            "--workers" => {
                args.workers = parse_u32(&require_value(&mut iter, "--workers")?, "--workers")?
            }
            "--notes" => args.notes = require_value(&mut iter, "--notes")?,
            "--out" => args.out = Some(PathBuf::from(require_value(&mut iter, "--out")?)),
            "--deterministic-out" => {
                args.deterministic_out = Some(PathBuf::from(require_value(
                    &mut iter,
                    "--deterministic-out",
                )?))
            }
            "--environment-json" => {
                args.environment_json = Some(PathBuf::from(require_value(
                    &mut iter,
                    "--environment-json",
                )?))
            }
            "--run-id" => args.run_id = Some(require_value(&mut iter, "--run-id")?),
            "--help" | "-h" => return Err("help requested".to_owned()),
            other => return Err(format!("unknown run argument `{other}`")),
        }
    }
    let benchmark_id = benchmark_id.ok_or_else(|| "run requires --benchmark-id".to_owned())?;
    if BenchmarkKind::parse(&benchmark_id).is_none() {
        return Err(format!(
            "unknown benchmark id `{benchmark_id}` (expected P1K, P10K, E10K)"
        ));
    }
    if !matches!(args.workers, 1 | 2 | 4 | 8) {
        return Err(format!(
            "--workers {} is not supported (expected 1, 2, 4 or 8)",
            args.workers
        ));
    }
    if args.repeat_index == 0 {
        return Err("--repeat-index starts at 1".to_owned());
    }
    args.benchmark_id = benchmark_id;
    Ok(args)
}

fn parse_suite_args<I: Iterator<Item = String>>(mut iter: I) -> Result<SuiteArgs, String> {
    let mut out_dir: Option<PathBuf> = None;
    let mut benchmarks = BenchmarkKind::ALL
        .iter()
        .map(|kind| kind.id().to_owned())
        .collect::<Vec<_>>();
    let mut seeds = vec![DEFAULT_SEED];
    let mut repeats = DEFAULT_REPEATS;
    let mut ticks = None;
    let mut warmup_ticks = None;
    let mut workers = 1u32;
    let mut notes = String::new();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--out-dir" => out_dir = Some(PathBuf::from(require_value(&mut iter, "--out-dir")?)),
            "--benchmarks" => {
                let value = require_value(&mut iter, "--benchmarks")?;
                let parsed: Vec<String> = value
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .map(str::to_owned)
                    .collect();
                if parsed.is_empty() || parsed.iter().any(|id| BenchmarkKind::parse(id).is_none()) {
                    return Err(format!(
                        "invalid --benchmarks `{value}` (expected comma-separated P1K,P10K,E10K)"
                    ));
                }
                benchmarks = parsed;
            }
            "--seeds" => {
                let value = require_value(&mut iter, "--seeds")?;
                let mut parsed = Vec::new();
                for item in value
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                {
                    parsed.push(parse_u64(item, "--seeds")?);
                }
                if parsed.is_empty() {
                    return Err("--seeds requires at least one seed".to_owned());
                }
                seeds = parsed;
            }
            "--repeats" => {
                repeats = parse_u32(&require_value(&mut iter, "--repeats")?, "--repeats")?
            }
            "--ticks" => ticks = Some(parse_u64(&require_value(&mut iter, "--ticks")?, "--ticks")?),
            "--warmup-ticks" => {
                warmup_ticks = Some(parse_u64(
                    &require_value(&mut iter, "--warmup-ticks")?,
                    "--warmup-ticks",
                )?)
            }
            "--workers" => {
                workers = parse_u32(&require_value(&mut iter, "--workers")?, "--workers")?
            }
            "--notes" => notes = require_value(&mut iter, "--notes")?,
            "--help" | "-h" => return Err("help requested".to_owned()),
            other => return Err(format!("unknown suite argument `{other}`")),
        }
    }
    let out_dir = out_dir.ok_or_else(|| "suite requires --out-dir".to_owned())?;
    if repeats == 0 {
        return Err("--repeats must be positive".to_owned());
    }
    if !matches!(workers, 1 | 2 | 4 | 8) {
        return Err(format!(
            "--workers {workers} is not supported (expected 1, 2, 4 or 8)"
        ));
    }
    Ok(SuiteArgs {
        out_dir,
        benchmarks,
        seeds,
        repeats,
        ticks,
        warmup_ticks,
        workers,
        notes,
    })
}

fn parse_args<I>(iter: I) -> Result<Command, String>
where
    I: IntoIterator<Item = String>,
{
    let mut iter = iter.into_iter();
    let Some(first) = iter.next() else {
        return Ok(Command::Help);
    };
    match first.as_str() {
        "help" | "--help" | "-h" => Ok(Command::Help),
        "list" => Ok(Command::List),
        "run" => Ok(Command::Run(parse_run_args(&mut iter)?)),
        "suite" => Ok(Command::Suite(parse_suite_args(&mut iter)?)),
        other => Err(format!("unknown command `{other}` (try --help)")),
    }
}

fn execute_run(args: RunArgs) -> Result<(), String> {
    let kind = BenchmarkKind::parse(&args.benchmark_id)
        .ok_or_else(|| format!("unknown benchmark id `{}`", args.benchmark_id))?;
    let mut options = RunOptions::for_kind(kind);
    if let Some(seed) = args.seed {
        options.seed = seed;
    }
    if let Some(ticks) = args.ticks {
        options.ticks = ticks;
    }
    if let Some(warmup) = args.warmup_ticks {
        options.warmup_ticks = warmup;
    }
    options.repeat_index = args.repeat_index;
    options.workers = args.workers;
    options.notes = args.notes;
    options.run_id = args.run_id;
    options.environment_override = if let Some(path) = args.environment_json.as_deref() {
        Some(load_environment_json(path)?)
    } else {
        load_environment_from_env()
    };
    let report = run_single(&options)?;
    if let Some(path) = args.deterministic_out.as_deref() {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("failed to create `{}`: {error}", parent.display()))?;
        }
        let deterministic = report
            .deterministic_json()
            .map_err(|error| format!("failed to serialize deterministic report: {error}"))?;
        std::fs::write(path, deterministic.as_bytes())
            .map_err(|error| format!("failed to write `{}`: {error}", path.display()))?;
    }
    match args.out.as_deref() {
        Some(path) => {
            write_report_file(&report, path)?;
        }
        None => {
            let json = report
                .to_json_pretty()
                .map_err(|error| format!("failed to serialize report: {error}"))?;
            print!("{json}");
        }
    }
    Ok(())
}

fn execute_suite(args: SuiteArgs) -> Result<(), String> {
    let mut kinds = Vec::with_capacity(args.benchmarks.len());
    for id in &args.benchmarks {
        kinds.push(BenchmarkKind::parse(id).ok_or_else(|| format!("unknown benchmark id `{id}`"))?);
    }
    let options = SuiteOptions {
        kinds,
        seeds: args.seeds,
        repeats: args.repeats,
        out_dir: args.out_dir,
        notes: args.notes,
        ticks_override: args.ticks,
        warmup_ticks_override: args.warmup_ticks,
        workers: args.workers,
    };
    let summaries = run_suite(&options)?;
    for summary in &summaries {
        let median = summary
            .aggregate_ticks_per_sec_median
            .map(|v| format!("{v:.2}"))
            .unwrap_or_else(|| "n/a".to_owned());
        println!(
            "{} seed={} repeats={} workers={} median_ticks_per_sec={} status={} state_hash={} aggregate={}",
            summary.benchmark_id,
            summary.seed,
            summary.repeats,
            summary.workers,
            median,
            summary.status,
            summary.state_hash,
            summary.aggregate_path.display()
        );
    }
    Ok(())
}

fn print_list() {
    println!(
        "P1K   passive   1000 cells  auto world 80x80   default ticks={} warmup={}",
        BenchmarkKind::P1k.default_ticks(),
        BenchmarkKind::P1k.default_warmup_ticks()
    );
    println!(
        "P10K  passive   10000 cells auto world 224x224 default ticks={} warmup={}",
        BenchmarkKind::P10k.default_ticks(),
        BenchmarkKind::P10k.default_warmup_ticks()
    );
    println!(
        "E10K  evolving  10000 cells explicit 224x224  default ticks={} warmup={}",
        BenchmarkKind::E10k.default_ticks(),
        BenchmarkKind::E10k.default_warmup_ticks()
    );
}

fn main() -> ExitCode {
    let command = match parse_args(std::env::args().skip(1)) {
        Ok(command) => command,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::from(2);
        }
    };
    let result = match command {
        Command::Help => {
            print!("{HELP}");
            Ok(())
        }
        Command::List => {
            print_list();
            Ok(())
        }
        Command::Run(args) => execute_run(args),
        Command::Suite(args) => execute_suite(args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn parses_run_flags() {
        let command = parse_args(args(&[
            "run",
            "--benchmark-id",
            "P10K",
            "--seed",
            "7",
            "--ticks",
            "12",
            "--warmup-ticks",
            "3",
            "--repeat-index",
            "2",
            "--notes",
            "quiet",
            "--out",
            "r.json",
            "--deterministic-out",
            "d.json",
            "--run-id",
            "fixed",
        ]))
        .unwrap();
        let Command::Run(run) = command else {
            panic!("expected run command");
        };
        assert_eq!(run.benchmark_id, "P10K");
        assert_eq!(run.seed, Some(7));
        assert_eq!(run.ticks, Some(12));
        assert_eq!(run.warmup_ticks, Some(3));
        assert_eq!(run.repeat_index, 2);
        assert_eq!(run.workers, 1);
        assert_eq!(run.notes, "quiet");
        assert_eq!(run.out, Some(PathBuf::from("r.json")));
        assert_eq!(run.deterministic_out, Some(PathBuf::from("d.json")));
        assert_eq!(run.run_id.as_deref(), Some("fixed"));
    }

    #[test]
    fn parses_suite_flags_and_rejects_bad_input() {
        let command = parse_args(args(&[
            "suite",
            "--out-dir",
            "out",
            "--benchmarks",
            "P1K,E10K",
            "--seeds",
            "42,7",
            "--repeats",
            "3",
            "--ticks",
            "10",
        ]))
        .unwrap();
        let Command::Suite(suite) = command else {
            panic!("expected suite command");
        };
        assert_eq!(suite.out_dir, PathBuf::from("out"));
        assert_eq!(suite.benchmarks, vec!["P1K", "E10K"]);
        assert_eq!(suite.seeds, vec![42, 7]);
        assert_eq!(suite.repeats, 3);
        assert_eq!(suite.ticks, Some(10));

        assert!(parse_args(args(&["run"])).is_err());
        assert!(parse_args(args(&["run", "--benchmark-id", "NOPE"])).is_err());
        assert!(parse_args(args(&["run", "--benchmark-id", "P1K", "--workers", "4"])).is_ok());
        assert!(parse_args(args(&["run", "--benchmark-id", "P1K", "--workers", "3"])).is_err());
        assert!(parse_args(args(&["suite"])).is_err());
        assert!(
            parse_args(args(&[
                "suite",
                "--out-dir",
                "x",
                "--benchmarks",
                "P1K,NOPE"
            ]))
            .is_err()
        );
        assert!(parse_args(args(&["suite", "--out-dir", "x", "--repeats", "0"])).is_err());
        assert!(parse_args(args(&["bogus"])).is_err());
        assert_eq!(parse_args(args(&["list"])).unwrap(), Command::List);
        assert_eq!(parse_args(Vec::new()).unwrap(), Command::Help);
    }
}

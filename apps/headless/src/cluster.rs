//! Explicit opt-in checks and single-world GeneVM distribution.
#[cfg(feature = "network-cluster")]
mod checkpoint;
#[cfg(feature = "network-cluster")]
mod network;
#[cfg(feature = "network-cluster")]
mod pool;
#[cfg(feature = "network-cluster")]
mod wire;

use std::collections::BTreeSet;
use std::process::ExitCode;
use std::str::FromStr;

use vitagene_scheduler::virtual_cluster::{ClusterPlanV1, FaultV1, compare_v1};

use crate::cli::CliArgs;
use crate::run::prepare_world;

fn help() {
    println!(
        "Vitagene — проверка одного мира на виртуальных узлах
  vitagene-headless cluster check [--scenario <путь>] [--seed N] [--ticks N]
      [--partitions 1|2] [--transport-seed N] [--max-delay N]
      [--duplicate] [--reorder] [--swap-every N] [--drop ТИК:УЗЕЛ | --fail ТИК:УЗЕЛ]
  Нумерация узлов начинается с 0. Номер тика абсолютный."
    );
    #[cfg(feature = "network-cluster")]
    network::help();
}

pub(crate) fn run(args: &[String]) -> ExitCode {
    if args.is_empty()
        || args
            .iter()
            .any(|arg| matches!(arg.as_str(), "-h" | "--help"))
    {
        help();
        return ExitCode::SUCCESS;
    }
    let rest = &args[1..];
    match args[0].as_str() {
        "check" => match check_options(rest) {
            Ok((args, plan)) => check(&args, plan),
            Err(error) => usage(error),
        },
        #[cfg(feature = "network-cluster")]
        "run" => network::run(rest),
        #[cfg(feature = "network-cluster")]
        "worker" => crate::exit_result(pool::serve(rest)),
        _ => usage("Неизвестная команда. См. cluster --help".to_owned()),
    }
}

fn usage(error: String) -> ExitCode {
    eprintln!("{error}");
    ExitCode::from(2)
}

fn number<T: FromStr>(name: &str, value: &str) -> Result<T, String> {
    value
        .parse()
        .map_err(|_| format!("Неверное число для {name} — {value}"))
}

fn options(
    args: &[String],
    switches: &[&str],
    mut set: impl FnMut(&str, &str) -> Result<(), String>,
) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    let mut args = args.iter().map(String::as_str);
    while let Some(key) = args.next() {
        if key != "--worker" && !seen.insert(key) {
            return Err(format!("Повторный аргумент {key}"));
        }
        let value = if switches.contains(&key) {
            ""
        } else {
            args.next()
                .filter(|s| !s.is_empty() && !s.starts_with("--"))
                .ok_or_else(|| format!("Ожидается значение для {key}"))?
        };
        set(key, value)?;
    }
    Ok(())
}

fn world_option(world: &mut CliArgs, key: &str, value: &str) -> Result<(), String> {
    match key {
        "--scenario" => world.scenario = Some(value.to_owned()),
        "--ticks" => world.ticks = Some(number(key, value)?),
        "--seed" => world.seed = Some(number(key, value)?),
        _ => return Err(format!("Неизвестный аргумент {key}")),
    }
    Ok(())
}

fn check_options(args: &[String]) -> Result<(CliArgs, ClusterPlanV1), String> {
    let mut plan = ClusterPlanV1::default();
    let mut world = CliArgs::default();
    options(args, &["--duplicate", "--reorder"], |key, value| {
        match key {
            "--partitions" => plan.partitions = number(key, value)?,
            "--transport-seed" => plan.transport_seed = number(key, value)?,
            "--max-delay" => plan.max_delay = number(key, value)?,
            "--swap-every" => plan.swap_every = number(key, value)?,
            "--duplicate" => plan.duplicate = true,
            "--reorder" => plan.reorder = true,
            "--drop" | "--fail" => {
                if plan.fault.is_some() {
                    return Err("Для проверки выберите один сбой".into());
                }
                let (tick, worker) = value
                    .split_once(':')
                    .ok_or_else(|| format!("Ожидается {key} ТИК:УЗЕЛ"))?;
                let (tick, worker) = (number(key, tick)?, number(key, worker)?);
                plan.fault = Some(if key == "--fail" {
                    FaultV1::Fail { tick, worker }
                } else {
                    FaultV1::Drop { tick, worker }
                });
            }
            _ => world_option(&mut world, key, value)?,
        }
        Ok(())
    })?;
    Ok((world, plan))
}

fn check(args: &CliArgs, plan: ClusterPlanV1) -> ExitCode {
    let world = match prepare_world(args) {
        Ok(world) => world,
        Err(error) => return usage(error),
    };
    if world.ticks == 0 {
        return usage("Для сравнения нужен хотя бы один тик".into());
    }
    match compare_v1(world.sim, world.ticks, plan) {
        Ok(report) => {
            println!("{}", serde_json::json!(report));
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{}", serde_json::json!(error));
            ExitCode::FAILURE
        }
    }
}

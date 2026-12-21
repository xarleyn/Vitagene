//! A single authoritative simulation with network execution of its GeneVM phase.

use std::{path::Path, process::ExitCode, time::Duration};

use vitagene_scheduler::{Simulation, virtual_cluster::step_distributed_v1};

use super::{CliArgs, checkpoint, number, options, pool::Pool, prepare_world, usage, world_option};

const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const MAX_TIMEOUT_MS: u64 = 3_600_000;
const MAX_WORKERS: usize = 16;

pub(super) fn help() {
    println!(
        "
Распределённое исполнение GeneVM одного мира
  vitagene-headless cluster run --worker <local|user@host> [--worker ...]
      [--scenario <путь> [--seed N] | --checkpoint <файл.vgs|каталог[#id]>]
      [--ticks N] [--save <новый.vgs>] [--save-every N] [--progress-every N]
      [--timeout-ms N] [--verify [--disconnect ТИК:УЗЕЛ]]
  До {MAX_WORKERS} процессов. Для удалённых узлов нужен SSH с проверенным ключом хоста.
  Каждый local запускает отдельный процесс с соединением TCP на 127.0.0.1.
  --verify сверяет каждый тик с обычным расчётом. --disconnect прерывает
  соединение на указанной фазе GeneVM для проверки аварийной остановки.
  --ticks задаёт число дополнительных тиков. Срок ответа по умолчанию {DEFAULT_TIMEOUT_MS} мс."
    );
}

#[derive(Default)]
struct Config {
    world: CliArgs,
    hosts: Vec<String>,
    checkpoint: Option<String>,
    save: Option<String>,
    save_every: Option<u64>,
    progress_every: Option<u64>,
    timeout_ms: Option<u64>,
    verify: bool,
    disconnect: Option<(u64, usize)>,
}

impl Config {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut cfg = Config::default();
        options(args, &["--verify"], |key, value| {
            match key {
                "--worker" => cfg.hosts.push(value.to_owned()),
                "--checkpoint" => cfg.checkpoint = Some(value.to_owned()),
                "--save" => cfg.save = Some(value.to_owned()),
                "--save-every" => cfg.save_every = Some(number(key, value)?),
                "--progress-every" => cfg.progress_every = Some(number(key, value)?),
                "--timeout-ms" => cfg.timeout_ms = Some(number(key, value)?),
                "--verify" => cfg.verify = true,
                "--disconnect" => {
                    let (tick, id) = value
                        .split_once(':')
                        .ok_or("Ожидается --disconnect ТИК:УЗЕЛ")?;
                    cfg.disconnect = Some((number(key, tick)?, number(key, id)?));
                }
                _ => world_option(&mut cfg.world, key, value)?,
            }
            Ok(())
        })?;
        if !(1..=MAX_WORKERS).contains(&cfg.hosts.len()) {
            return Err(format!(
                "Укажите от 1 до {MAX_WORKERS} исполнителей через --worker"
            ));
        }
        if cfg.checkpoint.is_some() && (cfg.world.seed.is_some() || cfg.world.scenario.is_some()) {
            return Err("Для --checkpoint нельзя задать другой сценарий или зерно".into());
        }
        if cfg.save_every.is_some() && cfg.save.is_none() {
            return Err("Для --save-every нужен --save".into());
        }
        if let Some(target) = cfg.save.as_deref() {
            let path = Path::new(target);
            if !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("vgs"))
                || path.symlink_metadata().is_ok()
            {
                return Err(format!("Для --save нужен новый файл .vgs — {target}"));
            }
        }
        if cfg.save_every == Some(0) || cfg.progress_every == Some(0) || cfg.world.ticks == Some(0)
        {
            return Err("Интервалы и число тиков должны быть положительными".into());
        }
        if cfg
            .timeout_ms
            .is_some_and(|ms| !(1..=MAX_TIMEOUT_MS).contains(&ms))
        {
            return Err(format!(
                "Допустимый диапазон --timeout-ms от 1 до {MAX_TIMEOUT_MS}"
            ));
        }
        if let Some((_, id)) = cfg.disconnect
            && (!cfg.verify || id >= cfg.hosts.len())
        {
            return Err(
                "Для --disconnect укажите --verify и номер существующего исполнителя от 0".into(),
            );
        }
        Ok(cfg)
    }

    fn initial(&self) -> Result<(Simulation, u64), String> {
        if let Some(source) = &self.checkpoint {
            Ok((
                checkpoint::load(source)?,
                self.world.ticks.unwrap_or(crate::DEFAULT_TICKS),
            ))
        } else {
            let world = prepare_world(&self.world)?;
            Ok((world.sim, world.ticks))
        }
    }
}

pub(super) fn run(args: &[String]) -> ExitCode {
    let cfg = match Config::parse(args) {
        Ok(cfg) => cfg,
        Err(message) => return usage(message),
    };
    crate::exit_result(simulate(cfg))
}

fn reference(sim: &Simulation) -> Result<Simulation, String> {
    let snapshot = sim
        .to_snapshot_v2_complete(crate::HEADLESS_WORLD_ID)
        .map_err(|e| e.to_string())?;
    let reference = Simulation::from_snapshot_v2(&snapshot).map_err(|e| e.to_string())?;
    if sim.state_hash() != reference.state_hash() {
        return Err("Расхождение при восстановлении эталона".into());
    }
    Ok(reference)
}

fn simulate(cfg: Config) -> Result<(), String> {
    let (mut sim, ticks) = cfg.initial()?;
    let start = sim.tick().get();
    let end = start
        .checked_add(ticks)
        .filter(|&t| t > start)
        .ok_or("Недопустимый диапазон тиков")?;
    if let Some((tick, _)) = cfg.disconnect {
        let cadence = sim.config().cadence;
        if tick <= start
            || tick > end
            || !cadence.is_due(vitagene_core::Tick::new(tick), cadence.genevm_hz)
        {
            return Err(
                "Для --disconnect нужен тик исполнения GeneVM в выбранном диапазоне".into(),
            );
        }
    }
    let gases = sim.gas_inventory().map(|g| g.closed_sums());
    let mut baseline = cfg.verify.then(|| reference(&sim)).transpose()?;
    let timeout = Duration::from_millis(cfg.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS));
    let mut pool = Pool::start(&cfg.hosts, timeout)?;
    for tick in start + 1..=end {
        sim = step_distributed_v1(sim, cfg.hosts.len() as u8, |tasks| {
            if let Some((at, id)) = cfg.disconnect
                && at == tick
            {
                pool.disconnect(id)?;
            }
            pool.submit(tasks)
        })
        .map_err(|e| {
            format!(
                "Тик {tick} не завершён, последний согласованный тик {} — {e}",
                tick - 1
            )
        })?;
        if let Some(reference) = baseline.as_mut() {
            reference.step().map_err(|e| e.to_string())?;
            if reference.state_hash() != sim.state_hash() {
                return Err(format!(
                    "На тике {tick} ожидался хеш {}, получен {}",
                    reference.state_hash_hex(),
                    sim.state_hash_hex()
                ));
            }
        }
        if cfg.disconnect.is_some_and(|(at, _)| at == tick) {
            return Err(format!(
                "На тике {tick} не было заданий для отключения узла"
            ));
        }
        let elapsed = tick - start;
        if cfg
            .progress_every
            .is_some_and(|n| elapsed.is_multiple_of(n))
        {
            eprintln!(
                "Тик {tick}, живых клеток {}, вызовов GeneVM по узлам {:?}",
                sim.summary().live_cells,
                pool.lanes
            );
        }
        if tick == end || cfg.save_every.is_some_and(|n| elapsed.is_multiple_of(n)) {
            if !sim.summary().balanced || sim.gas_inventory().map(|g| g.closed_sums()) != gases {
                return Err(format!("Нарушен баланс мира на тике {tick}"));
            }
            if let Some(target) = &cfg.save {
                if tick == end {
                    checkpoint::save(&sim, target)?;
                } else {
                    let intermediate = Path::new(target).with_extension(format!("tick-{tick}.vgs"));
                    checkpoint::save(&sim, intermediate.to_str().ok_or("Недопустимый путь")?)?;
                }
            }
        }
    }
    let summary = sim.summary();
    let report = serde_json::json!({
        "schema": "vitagene.network-genevm.v1",
        "initial_tick": start, "final_tick": end, "state_hash": sim.state_hash_hex(),
        "live_cells": summary.live_cells, "births": summary.births, "deaths": summary.deaths,
        "balanced": summary.balanced, "verified_ticks": if cfg.verify {ticks} else {0},
        "workers": cfg.hosts.len(), "vm_lanes": pool.lanes, "vm_rounds": pool.rounds,
        "request_payload_bytes": pool.request_bytes, "reply_payload_bytes": pool.reply_bytes,
    });
    pool.close();
    println!("{report}");
    Ok(())
}

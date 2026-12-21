use std::{collections::BTreeSet, path::PathBuf};

use super::{
    Shard,
    plan::{MAX_RUNS, Plan},
};

const MAX_JOBS: usize = 64;

#[derive(Default)]
pub(super) struct Args {
    pub out: PathBuf,
    pub jobs: usize,
    pub resume: bool,
    pub dry_run: bool,
    pub shard: Shard,
    pub parts: Vec<PathBuf>,
    plan: Option<PathBuf>,
    ticks: Option<u64>,
    seeds: Option<Vec<u64>>,
    scenarios: Vec<String>,
}

fn seeds(text: &str) -> Result<Vec<u64>, String> {
    let parse = |s: &str| {
        s.parse::<u64>()
            .map_err(|_| format!("недопустимое зерно {s:?}"))
    };
    let mut seeds = BTreeSet::new();
    for token in text.split(',') {
        let (first, last) = match token.split_once("..=") {
            Some((a, b)) => (parse(a)?, parse(b)?),
            None => (parse(token)?, parse(token)?),
        };
        if first > last || last - first >= MAX_RUNS as u64 {
            return Err(format!("недопустимый или слишком большой диапазон {token}"));
        }
        for seed in first..=last {
            if !seeds.insert(seed) {
                return Err(format!("зерно {seed} указано повторно"));
            }
            if seeds.len() > MAX_RUNS {
                return Err(format!("превышен предел в {MAX_RUNS} зёрен"));
            }
        }
    }
    Ok(seeds.into_iter().collect())
}

impl Args {
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut args = args.iter().map(String::as_str);
        let merge = match args.next() {
            Some("merge") => true,
            Some("run") => false,
            _ => return Err("ожидалась команда grid run или grid merge".into()),
        };
        let mut parsed = Self {
            jobs: 1,
            ..Self::default()
        };
        let mut seen = BTreeSet::new();
        while let Some(key) = args.next() {
            if !matches!(key, "--scenario" | "--part") && !seen.insert(key) {
                return Err(format!("параметр {key} указан повторно"));
            }
            let mut value = || {
                args.next()
                    .filter(|v| !v.is_empty() && !v.starts_with("--"))
                    .ok_or_else(|| format!("для {key} нужно значение"))
            };
            match key {
                "--out" => parsed.out = value()?.into(),
                "--part" if merge => parsed.parts.push(value()?.into()),
                "--resume" if !merge => parsed.resume = true,
                "--dry-run" if !merge => parsed.dry_run = true,
                "--plan" if !merge => parsed.plan = Some(value()?.into()),
                "--scenario" if !merge => parsed.scenarios.push(value()?.into()),
                "--seeds" if !merge => parsed.seeds = Some(seeds(value()?)?),
                "--ticks" if !merge => {
                    parsed.ticks = Some(value()?.parse().map_err(|_| "неверное значение --ticks")?)
                }
                "--jobs" if !merge => {
                    parsed.jobs = value()?.parse().map_err(|_| "неверное значение --jobs")?;
                    if !(1..=MAX_JOBS).contains(&parsed.jobs) {
                        return Err(format!("для --jobs укажите число от 1 до {MAX_JOBS}"));
                    }
                }
                "--shard" if !merge => {
                    let (i, n) = value()?.split_once('/').ok_or("ожидалось --shard I/N")?;
                    parsed.shard = Shard {
                        index: i.parse().map_err(|_| "неверный номер части")?,
                        count: n.parse().map_err(|_| "неверное число частей")?,
                    };
                }
                _ => return Err(format!("неизвестный параметр grid {key}")),
            }
        }
        if parsed.out.as_os_str().is_empty() {
            return Err("укажите --out".into());
        }
        if merge && parsed.parts.is_empty() {
            return Err("для grid merge укажите хотя бы один --part".into());
        }
        if parsed.dry_run && parsed.resume {
            return Err("--dry-run несовместим с --resume".into());
        }
        Ok(parsed)
    }

    pub fn plan(&self) -> Result<Plan, String> {
        if let Some(path) = self.plan.as_deref() {
            if self.ticks.is_some() || self.seeds.is_some() || !self.scenarios.is_empty() {
                return Err(
                    "при --plan нельзя переопределять сценарии, зёрна и число тиков".into(),
                );
            }
            Plan::load(path)
        } else {
            if self.scenarios.is_empty() {
                return Err("укажите --scenario".into());
            }
            Plan::new(
                &self.scenarios,
                self.seeds.clone().ok_or("укажите --seeds")?,
                self.ticks.ok_or("укажите --ticks")?,
            )
        }
    }
}

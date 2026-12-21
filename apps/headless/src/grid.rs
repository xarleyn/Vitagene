//! Independent, reproducible headless simulation batches.

mod args;
mod plan;
mod store;
mod trial;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

use args::Args;
use plan::Plan;
use store::{check_file, directory, prepare, publish, read_file};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Shard {
    index: usize,
    count: usize,
}

impl Default for Shard {
    fn default() -> Self {
        Self { index: 1, count: 1 }
    }
}

impl Shard {
    fn check(self, n: usize) -> Result<(), String> {
        if self.index == 0 || self.index > self.count || self.count > n {
            return Err(format!("для --shard I/N требуется 1 <= I <= N <= {n}"));
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Assignment {
    plan_blake3: String,
    shard: Shard,
}

fn encode(data: &impl Serialize) -> Result<Vec<u8>, String> {
    let mut bytes = serde_json::to_vec_pretty(data).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

fn bundle(assignment: &Assignment, runs: &[Value]) -> Result<Vec<u8>, String> {
    #[derive(Serialize)]
    struct Bundle<'a> {
        schema: &'static str,
        #[serde(flatten)]
        assignment: &'a Assignment,
        runs: &'a [Value],
    }
    encode(&Bundle {
        schema: "vitagene.grid-bundle.v1",
        assignment,
        runs,
    })
}

fn finish(root: &Path, assignment: &Assignment, runs: &[Value]) -> Result<(), String> {
    let bytes = bundle(assignment, runs)?;
    publish(root, "bundle.json", &bytes)?;
    println!(
        "runs={} plan_blake3={} bundle_blake3={}",
        runs.len(),
        assignment.plan_blake3,
        hash(&bytes)
    );
    Ok(())
}

pub(crate) fn run(args: &[String]) -> Result<(), String> {
    let args = Args::parse(args)?;
    if !args.parts.is_empty() {
        return merge(&args);
    }
    let plan = args.plan()?;
    args.shard.check(plan.len())?;
    let bytes = plan.bytes()?;
    let assignment = Assignment {
        plan_blake3: hash(&bytes),
        shard: args.shard,
    };
    let _lock = prepare(
        &args.out,
        &bytes,
        (!args.dry_run).then_some(&assignment),
        args.resume,
    )?;
    if args.dry_run {
        println!("runs={} plan_blake3={}", plan.len(), assignment.plan_blake3);
        return Ok(());
    }
    let trials: Vec<_> = plan.trials(args.shard).collect();
    let next = AtomicUsize::new(0);
    let sealed = args
        .out
        .join("bundle.json")
        .try_exists()
        .map_err(|e| e.to_string())?;
    let mut rows = thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..args.jobs.min(trials.len()) {
            handles.push(scope.spawn(|| {
                let mut completed = Vec::new();
                while let Some(&trial) = trials.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let execute = if sealed { trial::verified } else { trial::run };
                    let data = execute(&args.out, trial, plan.ticks, &assignment.plan_blake3)
                        .map_err(|e| format!("{}: {e}", trial.path()))?;
                    completed.push((trial.seed, trial.name, data));
                }
                Ok::<_, String>(completed)
            }));
        }
        let mut rows = Vec::with_capacity(trials.len());
        for handle in handles {
            rows.extend(
                handle
                    .join()
                    .map_err(|_| "исполнитель серии аварийно завершился")??,
            );
        }
        Ok::<_, String>(rows)
    })?;
    rows.sort_unstable_by_key(|row| (row.0, row.1));
    let runs: Vec<_> = rows.into_iter().map(|(_, _, record)| record).collect();
    finish(&args.out, &assignment, &runs)
}

fn merge(args: &Args) -> Result<(), String> {
    let plan = Plan::load(&args.parts[0].join("plan.json"))?;
    let bytes = plan.bytes()?;
    let complete = Assignment {
        plan_blake3: hash(&bytes),
        shard: Shard::default(),
    };
    let mut parts = vec![None; args.parts.len()];
    let mut ordered = vec![Value::Null; plan.len()];
    let trials: Vec<_> = plan.trials(complete.shard).collect();
    for dir in &args.parts {
        directory(dir, false)?;
        check_file(&dir.join("plan.json"), &bytes)?;
        let assignment_path = dir.join("assignment.json");
        let assignment: Assignment = serde_json::from_slice(&read_file(&assignment_path, 1024)?)
            .map_err(|e| format!("ошибка назначения части плана: {e}"))?;
        check_file(&assignment_path, &encode(&assignment)?)?;
        let shard = assignment.shard;
        shard.check(plan.len())?;
        if assignment.plan_blake3 != complete.plan_blake3 || shard.count != parts.len() {
            return Err("другой план или неполный набор частей".into());
        }
        if parts[shard.index - 1].replace(dir).is_some() {
            return Err(format!("часть {} указана повторно", shard.index));
        }
        let runs: Vec<_> = trials
            .iter()
            .skip(shard.index - 1)
            .step_by(shard.count)
            .map(|&trial| trial::verified(dir, trial, plan.ticks, &complete.plan_blake3))
            .collect::<Result<_, _>>()?;
        check_file(&dir.join("bundle.json"), &bundle(&assignment, &runs)?)?;
        for (index, record) in (shard.index - 1..plan.len()).step_by(shard.count).zip(runs) {
            ordered[index] = record;
        }
    }

    // Validate every input before creating the destination. Rehash while copying.
    let _lock = prepare(&args.out, &bytes, Some(&complete), false)?;
    for (index, trial) in trials.into_iter().enumerate() {
        let source = parts[index % parts.len()].ok_or("отсутствует часть плана")?;
        trial::copy(source, &args.out, trial, &ordered[index])?;
    }
    finish(&args.out, &complete, &ordered)
}

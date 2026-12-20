//! Timings belong to the benchmark, never the simulation or its snapshots.
use std::time::{Duration, Instant};

use vitagene_scheduler::{SimError, Simulation, StepStage};

use crate::report::{PhaseLatency, PhasesMs};
use crate::stats::percentile_sorted;

#[derive(Default)]
struct Samples(Vec<Duration>);

impl Samples {
    fn report(&mut self, name: &str, notes: &mut Vec<String>) -> PhaseLatency {
        let mut times: Vec<_> = self.0.iter().map(|x| x.as_secs_f64() * 1000.).collect();
        times.sort_by(f64::total_cmp);
        let result = PhaseLatency {
            p50: percentile_sorted(&times, 0.50),
            p95: percentile_sorted(&times, 0.95),
        };
        if let (Some(p50), Some(p95)) = (result.p50, result.p95) {
            notes.push(format!(
                "phase={name} calls={} total_ms={:.6} p50_ms={p50:.6} p95_ms={p95:.6}",
                times.len(),
                times.iter().sum::<f64>()
            ));
        }
        result
    }
}

#[derive(Default)]
pub(super) struct Timings {
    setup: Samples,
    environment: Samples,
    genevm: Samples,
    actions: Samples,
    transmission: Samples,
    metabolism: Samples,
    upkeep: Samples,
    physics: Samples,
    evolution: Samples,
    analytics: Samples,
}

impl Timings {
    pub(super) fn step(&mut self, sim: &mut Simulation) -> Result<(), SimError> {
        let mut last = Instant::now();
        sim.step_observed(|stage| {
            let now = Instant::now();
            let elapsed = now.duration_since(last);
            let samples = match stage {
                StepStage::Setup => &mut self.setup,
                StepStage::Environment => &mut self.environment,
                StepStage::GeneVm => &mut self.genevm,
                StepStage::Actions => &mut self.actions,
                StepStage::Transmission => &mut self.transmission,
                StepStage::Metabolism => &mut self.metabolism,
                StepStage::BondUpkeep => &mut self.upkeep,
                StepStage::Physics => &mut self.physics,
                StepStage::Evolution => &mut self.evolution,
                StepStage::Analytics => &mut self.analytics,
                _ => {
                    last = now;
                    return;
                }
            };
            samples.0.push(elapsed);
            last = Instant::now();
        })
    }

    pub(super) fn report(mut self, hash_ms: &[f64], notes: &mut Vec<String>) -> PhasesMs {
        self.setup.report("setup", notes);
        self.transmission.report("transmission", notes);
        self.upkeep.report("bond_upkeep", notes);
        PhasesMs {
            environment: self.environment.report("environment", notes),
            genevm: self.genevm.report("genevm", notes),
            actions: self.actions.report("actions", notes),
            metabolism: self.metabolism.report("metabolism", notes),
            physics: self.physics.report("physics", notes),
            evolution: self.evolution.report("evolution", notes),
            analytics: self.analytics.report("analytics", notes),
            hash: PhaseLatency {
                p50: percentile_sorted(hash_ms, 0.50),
                p95: percentile_sorted(hash_ms, 0.95),
            },
            ..PhasesMs::unavailable()
        }
    }
}

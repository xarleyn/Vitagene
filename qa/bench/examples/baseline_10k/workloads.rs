//! Exact inputs shared by the VIT-30 Criterion groups and independent samples.

use vitagene_bench::config::{BenchmarkKind, DEFAULT_CHUNK_SIZE, DEFAULT_SEED, build_sim_config};
use vitagene_core::Fx;
use vitagene_genevm::ActionIntent;
use vitagene_scheduler::{ActionEnvelope, Simulation};

fn launch(kind: BenchmarkKind) -> Simulation {
    let config = build_sim_config(kind, DEFAULT_SEED, 1, DEFAULT_CHUNK_SIZE).expect("10k config");
    Simulation::from_asm(config, kind.genome_asm()).expect("10k simulation")
}

/// One non-metabolic movement per cell, in canonical ID order. Only resolution
/// is timed. No VM execution, field update or physics integration is implied.
pub fn movement_batch() -> (Simulation, Vec<ActionEnvelope>) {
    let sim = launch(BenchmarkKind::P10k);
    let moves = sim
        .cells()
        .ids()
        .map(|id| {
            ActionEnvelope::new(
                sim.tick(),
                id,
                0,
                ActionIntent::Move {
                    heading: 0,
                    distance: Fx::ONE.raw() / 2,
                },
            )
        })
        .collect();
    (sim, moves)
}

pub fn check_movement(sim: &Simulation) {
    assert_eq!(sim.counters().moves, u64::from(BenchmarkKind::P10k.cells()));
    assert_eq!(sim.counters().action_rejected, 0);
    assert!(sim.counters().move_energy_spent_raw > 0);
    assert!(sim.audit().balanced);
}

/// Use the active profile just before the measured window. GeneVM, metabolism
/// and chemistry have run, but the first division wave has not yet started.
pub fn evolving() -> Simulation {
    let kind = BenchmarkKind::E10k;
    let mut sim = launch(kind);
    sim.run_ticks(kind.default_warmup_ticks())
        .expect("E10K warmup");
    assert_eq!(sim.cells().len(), kind.cells() as usize);
    assert!(sim.counters().vm_instructions > 0);
    assert!(sim.counters().metabolic_applied > 0);
    assert!(sim.counters().chemistry_steps > 0);
    assert!(sim.audit().balanced);
    sim
}

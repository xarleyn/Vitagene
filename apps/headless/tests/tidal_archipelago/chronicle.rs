//! Exercise the same observation path as the desktop on the real island recipe.
use super::launch;
use vitagene_scheduler::{EvolutionMonitor, HOST_WORLD_ID, Simulation};

#[test]
#[ignore = "Full 64-day evolution run"]
fn mutation_family_acquires_digest_and_transfers_matter() {
    let (mut sim, _) = launch(43, |_| {});
    let mut monitor = EvolutionMonitor::new(&sim);
    let mut resumed = None;
    let mut transfers = 0_u64;
    let mut births = 0_u64;
    for _ in 0..19_200 {
        sim.step().unwrap();
        monitor.observe(&sim);
        if let Some(book) = &mut resumed {
            EvolutionMonitor::observe(book, &sim);
        }
        if sim.tick().get() == 6400 {
            let restored =
                Simulation::from_snapshot_v2(&sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap())
                    .unwrap();
            assert_eq!(sim.state_hash(), restored.state_hash());
            resumed = Some(EvolutionMonitor::new(&restored));
        }
        births += sim.tick_capture().divisions.len() as u64;
        transfers += sim
            .gas_activity()
            .bites
            .iter()
            .filter(|b| b.fuel_raw + b.biomass_raw + b.membrane_raw > 0)
            .count() as u64;
    }
    let report = monitor.report();
    eprintln!(
        "tick={} hash={} births={births} transfers={transfers} {report:#?}",
        sim.tick().get(),
        sim.state_hash_hex()
    );
    assert_eq!(report.population, sim.cells().len() as u64);
    assert_eq!(report.skipped_births, 0);
    let family = report
        .stories
        .iter()
        .find(|f| f.gained_digest && f.successful_bites > 0)
        .expect("an observed family acquired DIGEST before feeding");
    assert!(
        family
            .first_bite_tick
            .is_some_and(|t| t >= family.birth_tick)
    );
    assert!(family.successful_bites <= transfers);
    assert!(family.transferred_raw > 0);
    assert!(family.descendants > 0);
    let resumed = resumed.unwrap().report();
    assert_eq!(resumed.bite_baseline, Some(6400));
    for book in [&report, &resumed] {
        let family = book
            .stories
            .iter()
            .find(|f| f.founder == 7449)
            .expect("the island family's origin remains visible");
        assert_eq!((family.birth_tick, family.parent), (6414, 4792));
        assert!(family.gained_digest);
        assert_eq!(
            (
                family.first_bite_tick,
                family.first_eater,
                family.first_donor
            ),
            (Some(6426), Some(7449), Some(4792))
        );
    }
}

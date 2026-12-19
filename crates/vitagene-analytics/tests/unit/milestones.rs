
use super::*;

use vitagene_core::{Fx, OrganismId, Tick};

fn crash_config() -> DetectorConfig {
    DetectorConfig {
        sample_interval_ticks: 1,
        crash_window_samples: 5,
        crash_min_baseline: 20,
        crash_cooldown_ticks: 10,
        crash_rearm_samples: 3,
        ..DetectorConfig::default()
    }
}

#[test]
fn default_config_matches_target_policy() {
    let config = DetectorConfig::default();
    assert_eq!(config.generation_step, 100);
    assert_eq!(config.sample_interval_ticks, 60);
    assert_eq!(config.crash_window_samples, 60);
    assert_eq!(config.crash_min_baseline, 20);
    assert_eq!(config.crash_drop_percent, 80);
    assert_eq!(config.crash_cooldown_ticks, 3600);
    assert_eq!(config.crash_rearm_percent, 50);
    assert_eq!(config.crash_rearm_samples, 10);
    assert_eq!(config.new_lineage_novelty_threshold, Fx::from_raw(22_937));
    assert_eq!(config.new_lineage_persistence_ticks, 600);
    assert_eq!(config.new_lineage_min_descendants, 8);
    assert_eq!(config.new_lineage_min_vertical_transmissions, 2);
    assert_eq!(config.category_caps.extinction, None);
    assert_eq!(config.category_caps.multicellular, Some(1));
}

fn generation_config_with(cooldown_ticks: u64) -> DetectorConfig {
    DetectorConfig {
        cooldown_ticks,
        ..DetectorConfig::default()
    }
}

#[test]
fn generation_thresholds_state_high_water_and_per_lineage_coalescing() {
    let mut detector = MilestoneDetector::new(generation_config_with(0));
    assert!(detector.observe_generation(Tick(1), &[], &[]).is_empty());
    assert_eq!(detector.state().generation.overall_high_water, None);
    assert_eq!(detector.state().generation.next_generation_threshold, 0);

    // Below the first threshold: high-water tracks 99, next threshold 100.
    assert!(
        detector
            .observe_generation(Tick(2), &[99, 99, 99], &[])
            .is_empty()
    );
    assert_eq!(
        detector.state().generation.overall_high_water,
        Some(Fx::from_int(99))
    );
    assert_eq!(detector.state().generation.next_generation_threshold, 100);
    assert_eq!(detector.state().generation.highest_threshold_emitted, 0);

    let events = detector.observe_generation(Tick(3), &[100, 100, 100], &[]);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].tick, Tick(3));
    assert_eq!(
        events[0].reasons,
        vec![MilestoneReason::GenerationThreshold {
            threshold: 100,
            median_birth_depth: Fx::from_int(100),
            lineage_id: None,
        }]
    );
    assert_eq!(events[0].metrics.population, 3);
    assert_eq!(
        events[0].metrics.median_birth_depth,
        Some(Fx::from_int(100))
    );
    assert_eq!(events[0].metrics.median_birth_depth_x2, Some(200));
    assert_eq!(events[0].metrics.max_birth_depth, Some(100));
    assert_eq!(events[0].metrics.generation_threshold, Some(100));
    assert_eq!(detector.state().generation.next_generation_threshold, 200);
    assert_eq!(detector.state().generation.highest_threshold_emitted, 100);

    // Jump from level 1 to level 3: coalesces to highest 300 and advances next to 400.
    let events = detector.observe_generation(Tick(4), &[350, 350, 350], &[]);
    assert_eq!(
        events[0].reasons,
        vec![MilestoneReason::GenerationThreshold {
            threshold: 300,
            median_birth_depth: Fx::from_int(350),
            lineage_id: None,
        }]
    );
    assert_eq!(detector.state().generation.next_generation_threshold, 400);
    assert_eq!(detector.state().generation.highest_threshold_emitted, 300);
    // High-water is preserved: 250 does not regress or re-open thresholds.
    assert!(
        detector
            .observe_generation(Tick(5), &[250, 250, 250], &[])
            .is_empty()
    );

    // Exact doubled median comparison: [99, 100] -> median 99.5 does not cross 100.
    let mut exact = MilestoneDetector::new(generation_config_with(0));
    assert!(
        exact
            .observe_generation(Tick(1), &[99, 100], &[])
            .is_empty()
    );
    assert_eq!(exact.state().generation.next_generation_threshold, 100);
    let events = exact.observe_generation(Tick(2), &[100], &[]);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].metrics.median_birth_depth_x2, Some(200));

    // Overall and per-lineage crossings at the same tick coalesce.
    let mut detector = MilestoneDetector::new(generation_config_with(0));
    let events = detector.observe_generation(
        Tick(10),
        &[100, 100, 100],
        &[(7, &[200, 200]), (8, &[50, 50])],
    );
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].reasons.len(), 2);
    assert!(
        events[0]
            .reasons
            .contains(&MilestoneReason::GenerationThreshold {
                threshold: 100,
                median_birth_depth: Fx::from_int(100),
                lineage_id: None,
            })
    );
    assert!(
        events[0]
            .reasons
            .contains(&MilestoneReason::GenerationThreshold {
                threshold: 200,
                median_birth_depth: Fx::from_int(200),
                lineage_id: Some(7),
            })
    );
    assert_eq!(events[0].metrics.generation_threshold, Some(200));
    // Empty per-lineage slice ignores missing medians.
    assert!(
        detector
            .observe_generation(Tick(20), &[], &[(7, &[])])
            .is_empty()
    );
    assert!(
        detector
            .observe_generation(Tick(21), &[], &[(7, &[200, 200])])
            .is_empty()
    );
}

#[test]
fn generation_large_depths_use_exact_x2_and_reload_continues_thresholds() {
    let mut detector = MilestoneDetector::new(generation_config_with(0));
    // Large depth beyond Fx saturation still crosses exact thresholds.
    let events = detector.observe_generation(Tick(1), &[40_000], &[]);
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].reasons,
        vec![MilestoneReason::GenerationThreshold {
            threshold: 40_000,
            median_birth_depth: Fx::MAX,
            lineage_id: None,
        }]
    );
    assert_eq!(events[0].metrics.median_birth_depth_x2, Some(80_000));
    assert_eq!(
        detector.state().generation.next_generation_threshold,
        40_100
    );
    assert_eq!(
        detector.state().generation.highest_threshold_emitted,
        40_000
    );

    let state = detector.state().clone();
    let mut detector = MilestoneDetector::from_state(generation_config_with(0), state);
    // Reload must not re-open 40_000.
    assert!(
        detector
            .observe_generation(Tick(2), &[40_000], &[])
            .is_empty()
    );
    let events = detector.observe_generation(Tick(3), &[40_100], &[]);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].metrics.generation_threshold, Some(40_100));
}

#[test]
fn high_water_cooldown_and_reload_survive_without_reopening_thresholds() {
    let config = DetectorConfig::default(); // cooldown 1000, step 100
    let mut detector = MilestoneDetector::new(config.clone());
    let events = detector.observe_generation(Tick(0), &[100, 100, 100], &[]);
    assert_eq!(events.len(), 1);
    assert_eq!(detector.state().generation.highest_threshold_emitted, 100);
    assert_eq!(detector.state().generation.next_generation_threshold, 200);

    let state = detector.state().clone();
    let mut detector = MilestoneDetector::from_state(config.clone(), state);
    assert!(
        detector
            .observe_generation(Tick(1000), &[100, 100, 100], &[])
            .is_empty()
    );
    let events = detector.observe_generation(Tick(1100), &[200, 200, 200], &[]);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].metrics.generation_threshold, Some(200));

    // Threshold 300 within cooldown is suppressed and not re-opened later.
    assert!(
        detector
            .observe_generation(Tick(1200), &[300, 300, 300], &[])
            .is_empty()
    );
    assert_eq!(
        detector.state().generation.overall_high_water,
        Some(Fx::from_int(300))
    );
    assert_eq!(detector.state().generation.next_generation_threshold, 400);
    assert_eq!(detector.state().generation.highest_threshold_emitted, 200);

    let state = detector.state().clone();
    let mut detector = MilestoneDetector::from_state(config.clone(), state);
    // Suppressed 300 stays closed after reload even when cooldown elapsed.
    assert!(
        detector
            .observe_generation(Tick(2100), &[300, 300, 300], &[])
            .is_empty()
    );
    let events = detector.observe_generation(Tick(2100), &[400, 400, 400], &[]);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].metrics.generation_threshold, Some(400));
    assert_eq!(detector.state().generation.highest_threshold_emitted, 400);

    // Per-lineage threshold state survives reload too.
    let lineage_config = generation_config_with(0);
    let mut lineage_detector = MilestoneDetector::new(lineage_config.clone());
    let events = lineage_detector.observe_generation(Tick(1), &[], &[(42, &[100, 100, 100])]);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].metrics.lineage_id, Some(42));
    let state = lineage_detector.state().clone();
    let mut lineage_detector = MilestoneDetector::from_state(lineage_config, state);
    assert!(
        lineage_detector
            .observe_generation(Tick(2), &[], &[(42, &[100, 100, 100])])
            .is_empty()
    );
    let events = lineage_detector.observe_generation(Tick(3), &[], &[(42, &[250, 250, 250])]);
    assert_eq!(events.len(), 1);
    assert!(
        events[0]
            .reasons
            .contains(&MilestoneReason::GenerationThreshold {
                threshold: 200,
                median_birth_depth: Fx::from_int(250),
                lineage_id: Some(42),
            })
    );
}

#[test]
fn crash_requires_full_window_and_min_baseline_with_equality_trigger() {
    // Window of 5 samples; below baseline minimum 20.
    let config = DetectorConfig {
        sample_interval_ticks: 1,
        crash_window_samples: 5,
        crash_min_baseline: 20,
        ..DetectorConfig::default()
    };
    let mut low = MilestoneDetector::new(config.clone());
    for tick in 0..5 {
        assert!(low.observe_population(Tick(tick), 19).is_empty());
    }
    assert_eq!(low.state().crash.samples.len(), 5);
    // Full window now, but baseline 19 < 20 -> no crash (positive pop avoids extinction).
    assert!(low.observe_population(Tick(5), 1).is_empty());
    assert!(low.state().crash.armed);

    // Full window requirement: window not yet full at tick 4 with only 4 samples.
    let mut fill = MilestoneDetector::new(config.clone());
    for tick in 0..4 {
        assert!(fill.observe_population(Tick(tick), 100).is_empty());
    }
    assert!(fill.observe_population(Tick(4), 5).is_empty());
    assert!(fill.state().crash.armed);
    // Tick 5 sees the previous 5 samples (100 each) -> triggers.
    let events = fill.observe_population(Tick(5), 20);
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].reasons,
        vec![MilestoneReason::PopulationCrash {
            baseline: 100,
            population: 20,
            drop_percent: 80,
        }]
    );
    assert_eq!(events[0].metrics.baseline_population, Some(100));
    assert!(!fill.state().crash.armed);
    assert_eq!(fill.state().crash.saved_baseline, Some(100));
    assert_eq!(fill.state().crash.last_trigger_tick, Some(Tick(5)));
    assert_eq!(fill.state().crash.cooldown_until_tick, Some(Tick(3605)));

    // Equality boundary with a smaller config: baseline 20, threshold 4 fires.
    let small = DetectorConfig {
        crash_cooldown_ticks: 3,
        crash_rearm_samples: 2,
        ..config
    };
    let mut edge = MilestoneDetector::new(small.clone());
    for tick in 0..5 {
        assert!(edge.observe_population(Tick(tick), 20).is_empty());
    }
    // Baseline 20, population 5 > floor(20/5)=4 -> no trigger.
    assert!(edge.observe_population(Tick(5), 5).is_empty());
    assert!(edge.state().crash.armed);
    // Previous 5 samples are [20,20,20,20,5] -> median 20; population 4 fires.
    let events = edge.observe_population(Tick(6), 4);
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].reasons,
        vec![MilestoneReason::PopulationCrash {
            baseline: 20,
            population: 4,
            drop_percent: 80,
        }]
    );
}

#[test]
fn crash_sampling_interval_window_and_custom_median() {
    let config = DetectorConfig {
        sample_interval_ticks: 60,
        crash_window_samples: 60,
        ..DetectorConfig::default()
    };
    let mut detector = MilestoneDetector::new(config);
    // Non-due ticks do not sample (extinction still follows every tick).
    for tick in 0..60 {
        assert!(detector.observe_population(Tick(tick), 100).is_empty());
    }
    assert_eq!(detector.state().crash.samples.len(), 1);
    assert_eq!(
        detector.state().crash.samples.front().copied(),
        Some((Tick(0), 100))
    );
    for step in 1..=59 {
        assert!(detector.observe_population(Tick(step * 60), 100).is_empty());
    }
    // 60 samples stored (ticks 0..3540), queue capacity is 60.
    assert_eq!(detector.state().crash.samples.len(), 60);
    // Tick 3600 sees 60 previous samples -> full window -> trigger on 10.
    let events = detector.observe_population(Tick(3600), 10);
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].reasons,
        vec![MilestoneReason::PopulationCrash {
            baseline: 100,
            population: 10,
            drop_percent: 90,
        }]
    );
    // Duplicate tick sample is ignored (no double trigger/rearm count).
    assert!(detector.observe_population(Tick(3600), 100).is_empty());
    // Second sample at 3660 with 100 (armed false, cooldown) does not crash.
    assert!(detector.observe_population(Tick(3660), 100).is_empty());
}

#[test]
fn crash_cooldown_rearm_rules_and_reload() {
    let config = crash_config();
    let mut detector = MilestoneDetector::new(config.clone());
    for tick in 0..5 {
        assert!(detector.observe_population(Tick(tick), 100).is_empty());
    }
    // Trigger at tick 5: baseline 100, cooldown until tick 15.
    let events = detector.observe_population(Tick(5), 10);
    assert_eq!(events.len(), 1);
    assert!(!detector.state().crash.armed);
    assert_eq!(detector.state().crash.saved_baseline, Some(100));
    assert_eq!(detector.state().crash.cooldown_until_tick, Some(Tick(15)));

    // During cooldown even 100% population does not count toward rearm.
    for tick in 6..15 {
        assert!(detector.observe_population(Tick(tick), 100).is_empty());
    }
    assert_eq!(detector.state().crash.rearm_streak, 0);
    // At tick 15 cooldown expired: sample 1 of 3.
    assert!(detector.observe_population(Tick(15), 100).is_empty());
    assert_eq!(detector.state().crash.rearm_streak, 1);
    // 49% of saved baseline resets the streak.
    assert!(detector.observe_population(Tick(16), 49).is_empty());
    assert_eq!(detector.state().crash.rearm_streak, 0);
    // Exactly 50% counts again: 3 consecutive samples rearm.
    assert!(detector.observe_population(Tick(17), 50).is_empty());
    assert_eq!(detector.state().crash.rearm_streak, 1);
    // Reload mid-rearm preserves streak, saved baseline and cooldown.
    let state = detector.state().clone();
    let mut detector = MilestoneDetector::from_state(config.clone(), state);
    assert_eq!(detector.state().crash.rearm_streak, 1);
    assert!(detector.observe_population(Tick(18), 50).is_empty());
    assert_eq!(detector.state().crash.rearm_streak, 2);
    assert!(!detector.state().crash.armed);
    assert!(detector.observe_population(Tick(19), 50).is_empty());
    assert!(detector.state().crash.armed);
    assert_eq!(detector.state().crash.rearm_streak, 0);
    assert_eq!(detector.state().crash.saved_baseline, None);

    // Reload after rearm cannot duplicate the old crash; build a new steady
    // baseline and verify a later crash fires once more.
    let state = detector.state().clone();
    let mut detector = MilestoneDetector::from_state(config.clone(), state);
    for tick in 20..25 {
        assert!(detector.observe_population(Tick(tick), 100).is_empty());
    }
    let events = detector.observe_population(Tick(25), 20);
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].reasons,
        vec![MilestoneReason::PopulationCrash {
            baseline: 100,
            population: 20,
            drop_percent: 80,
        }]
    );
    // Disarmed: repeating the low value does not duplicate after reload.
    assert!(detector.observe_population(Tick(26), 20).is_empty());
    let state = detector.state().clone();
    let mut detector = MilestoneDetector::from_state(config, state);
    assert!(detector.observe_population(Tick(27), 20).is_empty());
}

#[test]
fn crash_disabled_safely_with_zero_interval_or_window() {
    for config in [
        DetectorConfig {
            sample_interval_ticks: 0,
            ..DetectorConfig::default()
        },
        DetectorConfig {
            crash_window_samples: 0,
            ..DetectorConfig::default()
        },
    ] {
        let mut detector = MilestoneDetector::new(config);
        for tick in 0..200 {
            assert!(detector.observe_population(Tick(tick), 100).is_empty());
        }
        assert!(detector.state().crash.samples.is_empty());
        assert!(detector.state().crash.armed);
    }
}

#[test]
fn extinction_once_per_episode_coalesces_with_crash_and_reloads() {
    let config = crash_config();
    // Empty world at tick 0: no extinction event.
    let mut empty = MilestoneDetector::new(config.clone());
    assert!(empty.observe_population(Tick(0), 0).is_empty());
    assert!(!empty.state().extinction.emitted);
    assert!(!empty.state().extinction.previous_positive);

    let mut detector = MilestoneDetector::new(config.clone());
    // Life appears and crash window fills to baseline 100.
    for tick in 0..5 {
        assert!(detector.observe_population(Tick(tick), 100).is_empty());
    }
    // At tick 5 population 0: crash + extinction coalesce into one event.
    let events = detector.observe_population(Tick(5), 0);
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].reasons,
        vec![
            MilestoneReason::PopulationCrash {
                baseline: 100,
                population: 0,
                drop_percent: 100,
            },
            MilestoneReason::Extinction {
                last_population: 100,
            },
        ]
    );
    assert_eq!(events[0].metrics.population, 0);
    assert_eq!(events[0].metrics.baseline_population, Some(100));

    // Staying empty never re-emits extinction (same episode), even reloaded.
    assert!(detector.observe_population(Tick(6), 0).is_empty());
    let state = detector.state().clone();
    let mut detector = MilestoneDetector::from_state(config.clone(), state);
    assert!(detector.observe_population(Tick(7), 0).is_empty());
    assert!(!detector.state().extinction.previous_positive);

    // Life returns: new episode armed (previous_positive true, emitted reset).
    assert!(detector.observe_population(Tick(8), 30).is_empty());
    assert!(detector.state().extinction.previous_positive);
    assert!(!detector.state().extinction.emitted);
    let events = detector.observe_population(Tick(9), 0);
    assert_eq!(events.len(), 1);
    assert!(
        events[0]
            .reasons
            .iter()
            .any(|reason| matches!(reason, MilestoneReason::Extinction { .. }))
    );
    assert!(
        events[0]
            .reasons
            .iter()
            .all(|reason| !matches!(reason, MilestoneReason::PopulationCrash { .. }))
    );

    // One more episode fires once more; caps allow one per episode.
    assert!(detector.observe_population(Tick(10), 30).is_empty());
    let events = detector.observe_population(Tick(11), 0);
    assert_eq!(
        events[0]
            .reasons
            .iter()
            .filter(|reason| matches!(reason, MilestoneReason::Extinction { .. }))
            .count(),
        1
    );

    // Explicit cap of 1 still limits extinction globally.
    let capped = MilestoneDetector::new(DetectorConfig {
        category_caps: CategoryCaps {
            extinction: Some(1),
            ..CategoryCaps::default()
        },
        ..config
    });
    let mut capped = capped;
    assert!(capped.observe_population(Tick(0), 10).is_empty());
    assert_eq!(capped.observe_population(Tick(1), 0).len(), 1);
    assert!(capped.observe_population(Tick(2), 10).is_empty());
    assert!(capped.observe_population(Tick(3), 0).is_empty());
}

#[test]
fn multicellular_requires_sustain_connectivity_size_and_reproduction() {
    let config = DetectorConfig::default();
    let mut detector = MilestoneDetector::new(config.clone());
    let make =
        |tick: u64, cell_count: u32, connected: bool, reproduced: bool| MulticellularObservation {
            tick: Tick(tick),
            organism_id: OrganismId(1),
            cell_count,
            connected,
            reproduced_multicellular: reproduced,
        };

    for tick in [0, 1000, 2000] {
        assert!(
            detector
                .observe_multicellular(&make(tick, 3, true, true))
                .is_empty()
        );
    }
    assert!(
        detector
            .observe_multicellular(&make(0, 4, true, false))
            .is_empty()
    );
    assert!(
        detector
            .observe_multicellular(&make(500, 4, true, true))
            .is_empty()
    );
    assert!(
        detector
            .observe_multicellular(&make(999, 4, true, false))
            .is_empty()
    );
    let events = detector.observe_multicellular(&make(1000, 5, true, false));
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].reasons,
        vec![MilestoneReason::FirstStableMulticellularLineage {
            organism_id: OrganismId(1),
            cell_count: 5,
            sustained_ticks: 1000,
            reproduced: true,
        }]
    );
    assert_eq!(events[0].metrics.organism_id, Some(OrganismId(1)));
    assert_eq!(events[0].metrics.organism_cell_count, Some(5));

    assert!(
        detector
            .observe_multicellular(&make(1500, 5, true, true))
            .is_empty()
    );
    let state = detector.state().clone();
    let mut detector = MilestoneDetector::from_state(config.clone(), state);
    assert!(
        detector
            .observe_multicellular(&make(2000, 5, true, true))
            .is_empty()
    );

    let mut reset = MilestoneDetector::new(config);
    let make_org =
        |tick: u64, cell_count: u32, connected: bool, reproduced: bool| MulticellularObservation {
            tick: Tick(tick),
            organism_id: OrganismId(2),
            cell_count,
            connected,
            reproduced_multicellular: reproduced,
        };
    assert!(
        reset
            .observe_multicellular(&make_org(0, 4, true, true))
            .is_empty()
    );
    assert!(
        reset
            .observe_multicellular(&make_org(500, 4, false, false))
            .is_empty()
    );
    assert!(
        reset
            .observe_multicellular(&make_org(1000, 4, true, false))
            .is_empty()
    );
    assert!(
        reset
            .observe_multicellular(&make_org(1999, 4, true, false))
            .is_empty()
    );
    let events = reset.observe_multicellular(&make_org(2000, 4, true, true));
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].reasons,
        vec![MilestoneReason::FirstStableMulticellularLineage {
            organism_id: OrganismId(2),
            cell_count: 4,
            sustained_ticks: 1000,
            reproduced: true,
        }]
    );
}

#[test]
fn new_lineage_requires_distance_descendants_transmissions_and_persistence() {
    let config = DetectorConfig {
        cooldown_ticks: 0,
        ..DetectorConfig::default()
    };
    let mut detector = MilestoneDetector::new(config.clone());
    let maybe = |tick: u64, lineage: u64, distance: Fx, descendants: u32, transmissions: u32| {
        NewLineageObservation::new(Tick(tick), lineage, distance, descendants, transmissions)
    };
    let distance_ok = Fx::from_ratio(7, 20);

    // Distance below 0.35 resets/no event.
    assert!(
        detector
            .observe_new_lineage(&maybe(0, 5, Fx::from_ratio(34, 100), 8, 2))
            .is_empty()
    );
    assert!(detector.state().new_lineage.streaks.is_empty());

    // Exact threshold 0.35 qualifies; started at tick 0.
    assert!(
        detector
            .observe_new_lineage(&maybe(0, 5, distance_ok, 8, 2))
            .is_empty()
    );
    // Descendants below 8 resets.
    assert!(
        detector
            .observe_new_lineage(&maybe(100, 5, distance_ok, 7, 2))
            .is_empty()
    );
    assert!(!detector.state().new_lineage.streaks.contains_key(&5));

    // Restart at tick 200, transmissions below 2 resets.
    assert!(
        detector
            .observe_new_lineage(&maybe(200, 5, distance_ok, 8, 2))
            .is_empty()
    );
    assert!(
        detector
            .observe_new_lineage(&maybe(300, 5, distance_ok, 8, 1))
            .is_empty()
    );
    assert!(!detector.state().new_lineage.streaks.contains_key(&5));

    // Restart at tick 400 and persist until 999 (<600 ticks): no event.
    assert!(
        detector
            .observe_new_lineage(&maybe(400, 5, distance_ok, 8, 2))
            .is_empty()
    );
    assert!(
        detector
            .observe_new_lineage(&maybe(999, 5, distance_ok, 10, 3))
            .is_empty()
    );
    // Reload mid-streak; stale tick is ignored; at 1000 sustained 600 emits.
    let state = detector.state().clone();
    let mut detector = MilestoneDetector::from_state(config.clone(), state);
    assert!(
        detector
            .observe_new_lineage(&maybe(900, 5, distance_ok, 10, 3))
            .is_empty()
    );
    let events = detector.observe_new_lineage(&maybe(1000, 5, distance_ok, 10, 3));
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].reasons,
        vec![MilestoneReason::NewLineage {
            lineage_id: 5,
            novelty: distance_ok,
            sustained_ticks: 600,
        }]
    );
    assert_eq!(events[0].metrics.lineage_id, Some(5));
    assert_eq!(events[0].metrics.lineage_distance, Some(distance_ok));
    assert_eq!(events[0].metrics.living_descendants, Some(10));
    assert_eq!(events[0].metrics.vertical_transmissions, Some(3));

    // Once per lineage, preserved across reload.
    assert!(
        detector
            .observe_new_lineage(&maybe(1100, 5, distance_ok, 10, 3))
            .is_empty()
    );
    let state = detector.state().clone();
    let mut detector = MilestoneDetector::from_state(config.clone(), state);
    assert!(
        detector
            .observe_new_lineage(&maybe(5000, 5, distance_ok, 10, 3))
            .is_empty()
    );

    // Legacy novelty field fallback works when distance is zero.
    let mut legacy = MilestoneDetector::new(DetectorConfig {
        new_lineage_persistence_ticks: 10,
        cooldown_ticks: 0,
        ..DetectorConfig::default()
    });
    let obs = NewLineageObservation {
        tick: Tick(0),
        lineage_id: 9,
        novelty: Fx::from_ratio(4, 10),
        distance: Fx::ZERO,
        living_descendants: 8,
        vertical_transmissions: 2,
    };
    assert!(legacy.observe_new_lineage(&obs).is_empty());
    let obs2 = NewLineageObservation {
        tick: Tick(10),
        ..obs
    };
    let events = legacy.observe_new_lineage(&obs2);
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].metrics.lineage_distance,
        Some(Fx::from_ratio(4, 10))
    );
}

#[test]
fn category_caps_cooldowns_and_cloned_state_reproduce_identically() {
    let config = DetectorConfig {
        category_caps: CategoryCaps {
            generation: Some(2),
            ..CategoryCaps::default()
        },
        ..generation_config_with(0)
    };
    let mut detector = MilestoneDetector::new(config.clone());
    assert_eq!(
        detector.observe_generation(Tick(1), &[100, 100], &[]).len(),
        1
    );
    assert_eq!(
        detector.observe_generation(Tick(2), &[200, 200], &[]).len(),
        1
    );
    let events = detector.observe_generation(Tick(3), &[300, 300], &[]);
    assert!(events.is_empty());
    let state = detector.state().clone();
    let mut detector = MilestoneDetector::from_state(config.clone(), state.clone());
    assert!(
        detector
            .observe_generation(Tick(4), &[400, 400], &[])
            .is_empty()
    );
    assert_eq!(
        detector
            .state()
            .emitted_counts
            .get(&MilestoneCategory::Generation),
        Some(&2)
    );
    assert_eq!(
        detector.state().generation.overall_high_water,
        Some(Fx::from_int(400))
    );

    // Cooldown suppresses a second generation event within the window.
    let mut cooldown = MilestoneDetector::new(generation_config_with(1000));
    assert_eq!(
        cooldown.observe_generation(Tick(0), &[100, 100], &[]).len(),
        1
    );
    assert!(
        cooldown
            .observe_generation(Tick(500), &[200, 200], &[])
            .is_empty()
    );
    let events = cooldown.observe_generation(Tick(1000), &[400, 400], &[]);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].metrics.generation_threshold, Some(400));

    // Cloned/restored state evolves identically with no duplicate events.
    let mut a = MilestoneDetector::from_state(config.clone(), state.clone());
    let mut b = MilestoneDetector::from_state(config, state);
    let a_events = a.observe_generation(Tick(5), &[500, 500], &[]);
    let b_events = b.observe_generation(Tick(5), &[500, 500], &[]);
    assert_eq!(a_events, b_events);
    assert_eq!(a.state(), b.state());
    assert!(a_events.is_empty());

    // Critical extinction is not gated by the generic cooldown.
    let mut critical = MilestoneDetector::new(DetectorConfig {
        cooldown_ticks: 10_000,
        ..DetectorConfig::default()
    });
    assert!(critical.observe_population(Tick(0), 10).is_empty());
    let events = critical.observe_population(Tick(1), 0);
    assert!(
        events[0]
            .reasons
            .iter()
            .any(|reason| matches!(reason, MilestoneReason::Extinction { .. }))
    );
    assert!(MilestoneCategory::Extinction.is_critical());
    assert!(!MilestoneCategory::Generation.is_critical());
    assert_eq!(MilestoneCategory::Generation.as_str(), "generation");
    assert_eq!(MilestoneCategory::NewLineage.to_string(), "new_lineage");
}

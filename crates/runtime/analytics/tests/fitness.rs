use vitagene_analytics::fitness::{
    DEFAULT_PARETO_AXES, ParetoAxes, career_age_ticks, career_observed_ticks, metric_key,
    metrics_for_career, metrics_for_group, pareto_flags, pareto_flags_from_keys,
    pareto_flags_metrics, pareto_keys, scorecard_pareto_keys,
};
use vitagene_protocol::Digest;
use vitagene_protocol::career::{CareerCounters, CellCareerSummary};
use vitagene_protocol::sim::GenomeRefV1;
use vitagene_protocol::sim_v2_queries::{FitnessMetricsV1, RankingMetric, ScorecardV1};

const MAX_Q16_RAW: u64 = i32::MAX as u64;

fn genome_ref() -> GenomeRefV1 {
    GenomeRefV1::new(1, Digest([0u8; 32]))
}

fn career(birth_tick: u64, observed_from: u64, death: Option<(u64, u8)>) -> CellCareerSummary {
    let end = death.map_or(birth_tick, |(tick, _)| tick);
    CellCareerSummary {
        cell_id: 1,
        genome: genome_ref(),
        lineage_id: 1,
        parent: None,
        birth_depth: 0,
        birth_tick,
        observed_from,
        age_ticks: end.saturating_sub(birth_tick),
        death,
        counts: CareerCounters::default(),
    }
}

fn golden_dead_career() -> CellCareerSummary {
    let mut row = career(100, 100, Some((700, 1)));
    row.counts = CareerCounters {
        offspring: 2,
        mutations: 1,
        hgt_integrations: 2,
        external_raw: 20,
        chemical_raw: 10,
        useful_raw: 60,
        prey_energy_raw: 40,
        absorbed_raw: 5,
        converted_raw: 60,
        built_raw: 30,
        vm_raw: 100,
        maintenance_raw: 200,
        movement_raw: 50,
        actions_raw: 50,
        bonds_raw: 50,
        repair_raw: 50,
        reinforce_raw: 50,
        division_raw: 200,
        envelope_raw: 100,
        metabolism_raw: 150,
        absorb_attempts: 4,
        absorptions: 3,
        attack_attempts: 5,
        attacks: 2,
        repair_attempts: 3,
        repairs: 1,
        transfer_attempts: 4,
        transfers: 2,
        damage_taken_raw: 10,
        mitigated_raw: 30,
        ..CareerCounters::default()
    };
    row
}

fn metrics_with(eff: Option<u64>, repro: Option<u64>) -> FitnessMetricsV1 {
    FitnessMetricsV1 {
        efficiency_q16: eff,
        reproduction_q16: repro,
        ..FitnessMetricsV1::default()
    }
}

fn scorecard(
    metrics: FitnessMetricsV1,
    max_age: u64,
    partial: u32,
    totals: CareerCounters,
) -> ScorecardV1 {
    ScorecardV1 {
        sample: career(0, 0, Some((60, 1))),
        living: 1,
        dead: 1,
        partial,
        total_ticks: max_age,
        max_age,
        median_age: max_age,
        max_depth: 0,
        totals,
        metrics,
        rank: 1,
        pareto: None,
        preview: None,
    }
}

#[test]
fn lagoon_flow_rates_keep_precision_and_order_beyond_the_old_ceiling() {
    use vitagene_analytics::fitness::{metrics_and_flows_for_group, pareto_flags_ordered};

    let measure = |quantity, ticks| {
        let mut row = career(0, 0, None);
        row.counts.useful_raw = quantity;
        row.counts.built_raw = quantity;
        let (metrics, flows) = metrics_and_flows_for_group(&[row], ticks, 60);
        let score = scorecard(metrics, ticks, 0, CareerCounters::default());
        let keys = (
            flows.key(&score, RankingMetric::EnergyRate),
            flows.key(&score, RankingMetric::MatterRate),
        );
        (score.metrics, keys)
    };
    let (a, first) = measure(2_349_056, 917);
    let (b, faster) = measure(368_640, 18);
    assert_eq!(a.energy_rate_q16, Some(2_349_056 * 60 * 65_536 / 917));
    assert_eq!(b.matter_rate_q16, Some(1_228_800 * 65_536));
    assert!(first.0 < faster.0 && first.1 < faster.1);
    assert_eq!(pareto_flags_ordered(&[first, faster]), [false, true]);
    let (x, slow) = measure(u64::MAX - 1, 1);
    let (y, fast) = measure(u64::MAX, 1);
    assert_eq!(x.energy_rate_q16, Some(u64::MAX));
    assert_eq!(x, y);
    assert!(slow.0 < fast.0 && slow.1 < fast.1);
    assert_eq!(measure(0, 0).1, (None, None));
}

#[test]
fn golden_dead_career_formulas() {
    let row = golden_dead_career();
    let metrics = metrics_for_career(&row, 1000, 60);

    assert_eq!(metrics.lifespan_ticks, Some(600));
    assert_eq!(metrics.seconds_q16, Some(655_360)); // 10 s
    assert_eq!(metrics.efficiency_q16, Some(131_072)); // 60 / (20 + 10) = 2
    assert_eq!(metrics.matter_efficiency_q16, Some(32_768)); // 30 / 60
    assert_eq!(metrics.energy_per_child_raw, Some(500)); // spent 1000 / 2
    assert_eq!(metrics.matter_per_child_raw, Some(30)); // converted 60 / 2
    assert_eq!(metrics.energy_rate_q16, Some(655_360)); // (60 + 40) / 10 s
    assert_eq!(metrics.matter_rate_q16, Some(196_608)); // 30 / 10 s
    assert_eq!(metrics.reproduction_q16, Some(13_107)); // floor(0.2 * 65536)
    assert_eq!(metrics.foraging_q16, Some(6_362)); // floor(100 / 1030 * 65536)
    assert_eq!(metrics.defense_q16, Some(49_152)); // 30 / 40
    assert_eq!(metrics.innovation_q16, Some(19_660)); // floor(0.3 * 65536)
    assert_eq!(metrics.absorption_success_q16, Some(49_152)); // 3 / 4
    assert_eq!(metrics.attack_success_q16, Some(26_214)); // floor(0.4 * 65536)
    assert_eq!(metrics.repair_success_q16, Some(21_845)); // floor(1/3 * 65536)
    assert_eq!(metrics.transfer_success_q16, Some(32_768)); // 2 / 4

    // Helper views stay separate from the completed lifespan.
    assert_eq!(career_age_ticks(&row, 5000), 600);
    assert_eq!(career_observed_ticks(&row, 5000), 600);
}

#[test]
fn group_aggregates_ratios_of_sums_not_averages_of_ratios() {
    let mut a = career(0, 0, Some((60, 1)));
    a.counts = CareerCounters {
        useful_raw: 10,
        external_raw: 10,
        built_raw: 5,
        converted_raw: 20,
        offspring: 1,
        vm_raw: 100,
        ..CareerCounters::default()
    };
    let mut b = career(0, 0, Some((120, 1)));
    b.counts = CareerCounters {
        useful_raw: 90,
        external_raw: 20,
        chemical_raw: 10,
        built_raw: 55,
        converted_raw: 100,
        offspring: 3,
        maintenance_raw: 500,
        ..CareerCounters::default()
    };

    let single_a = metrics_for_career(&a, 999, 60);
    assert_eq!(single_a.efficiency_q16, Some(65_536));
    assert_eq!(single_a.energy_per_child_raw, Some(100));

    let group = metrics_for_group(&[a, b], 999, 60);
    assert_eq!(group.lifespan_ticks, Some(90)); // (60 + 120) / 2
    assert_eq!(group.seconds_q16, Some(98_304)); // 1.5 s
    assert_eq!(group.efficiency_q16, Some(163_840)); // 100 / 40 = 2.5
    assert_eq!(group.matter_efficiency_q16, Some(32_768)); // 60 / 120
    assert_eq!(group.energy_per_child_raw, Some(150)); // 600 / 4
    assert_eq!(group.matter_per_child_raw, Some(30)); // 120 / 4
    assert_eq!(group.energy_rate_q16, Some(2_184_533)); // 100 / 3 s
    assert_eq!(group.matter_rate_q16, Some(1_310_720)); // 60 / 3 s = 20
    assert_eq!(group.reproduction_q16, Some(87_381)); // floor(4/3 * 65536)
    assert_eq!(group.foraging_q16, Some(10_240)); // 100 / 640
    assert_eq!(group.innovation_q16, Some(0));
}

#[test]
fn living_cells_are_right_censored_and_age_stays_separate() {
    let mut living = career(100, 100, None);
    living.age_ticks = 600;
    living.counts = CareerCounters {
        useful_raw: 30,
        external_raw: 10,
        chemical_raw: 10,
        offspring: 1,
        vm_raw: 100,
        ..CareerCounters::default()
    };
    let live_metrics = metrics_for_career(&living, 700, 60);
    assert_eq!(live_metrics.lifespan_ticks, None);
    assert_eq!(live_metrics.seconds_q16, None);
    assert_eq!(live_metrics.efficiency_q16, Some(98_304)); // 30 / 20 = 1.5
    assert_eq!(live_metrics.reproduction_q16, Some(6_553)); // floor(0.1 * 65536)
    assert_eq!(career_age_ticks(&living, 700), 600);
    assert_eq!(career_observed_ticks(&living, 700), 600);

    let mut dead = career(0, 0, Some((120, 1)));
    dead.counts = CareerCounters::default();
    let group = metrics_for_group(&[living, dead], 700, 60);
    // Only the dead record contributes to completed lifespan; the living age
    // is not mixed in.
    assert_eq!(group.lifespan_ticks, Some(120));
    assert_eq!(group.seconds_q16, Some(131_072)); // 2 s
    assert_eq!(group.reproduction_q16, Some(5_461)); // 1 / 12 s
    assert_eq!(group.energy_rate_q16, Some(163_840)); // 30 / 12 s = 2.5

    let only_living = metrics_for_group(&[career(0, 0, None)], 600, 60);
    assert_eq!(only_living.lifespan_ticks, None);
    assert_eq!(only_living.seconds_q16, None);
}

#[test]
fn partial_records_are_excluded_from_completed_lifetime_metrics() {
    let complete = golden_dead_career();
    let mut partial_dead = career(100, 200, Some((700, 1)));
    partial_dead.counts = CareerCounters {
        useful_raw: 999_999,
        external_raw: 1,
        offspring: 100,
        ..CareerCounters::default()
    };
    let partial_metrics = metrics_for_career(&partial_dead, 1000, 60);
    assert_eq!(partial_metrics, FitnessMetricsV1::default());
    // Age is available separately even though lifetime metrics are withheld.
    assert_eq!(career_age_ticks(&partial_dead, 1000), 600);
    assert_eq!(career_observed_ticks(&partial_dead, 1000), 500);

    let group = metrics_for_group(&[complete.clone(), partial_dead.clone()], 1000, 60);
    assert_eq!(group, metrics_for_career(&complete, 1000, 60));
    assert_eq!(
        metrics_for_group(&[partial_dead], 1000, 60),
        FitnessMetricsV1::default()
    );

    let partial_living = career(100, 200, None);
    assert_eq!(
        metrics_for_career(&partial_living, 700, 60),
        FitnessMetricsV1::default()
    );
}

#[test]
fn zero_denominators_and_insufficient_observations_are_none() {
    let limited = CareerCounters {
        absorb_attempts: 0,
        attack_attempts: 0,
        repair_attempts: 0,
        transfer_attempts: 0,
        ..CareerCounters::default()
    };
    let mut row = career(0, 0, Some((60, 1)));
    row.counts = limited.clone();
    let metrics = metrics_for_career(&row, 60, 60);
    assert_eq!(metrics.lifespan_ticks, Some(60));
    assert_eq!(metrics.seconds_q16, Some(65_536));
    assert_eq!(metrics.efficiency_q16, None);
    assert_eq!(metrics.matter_efficiency_q16, None);
    assert_eq!(metrics.energy_per_child_raw, None);
    assert_eq!(metrics.matter_per_child_raw, None);
    assert_eq!(metrics.energy_rate_q16, Some(0));
    assert_eq!(metrics.matter_rate_q16, Some(0));
    assert_eq!(metrics.reproduction_q16, Some(0));
    assert_eq!(metrics.foraging_q16, None);
    assert_eq!(metrics.defense_q16, None);
    assert_eq!(metrics.innovation_q16, Some(0));
    assert_eq!(metrics.absorption_success_q16, None);
    assert_eq!(metrics.attack_success_q16, None);
    assert_eq!(metrics.repair_success_q16, None);
    assert_eq!(metrics.transfer_success_q16, None);

    // Positive denominator with zero numerator is a measured zero.
    let mut zero_success = career(0, 0, Some((60, 1)));
    zero_success.counts = CareerCounters {
        absorb_attempts: 5,
        attack_attempts: 5,
        repair_attempts: 5,
        transfer_attempts: 5,
        external_raw: 5,
        converted_raw: 5,
        damage_taken_raw: 7,
        ..limited
    };
    let zeros = metrics_for_career(&zero_success, 60, 60);
    assert_eq!(zeros.efficiency_q16, Some(0));
    assert_eq!(zeros.matter_efficiency_q16, Some(0));
    assert_eq!(zeros.foraging_q16, Some(0));
    assert_eq!(zeros.defense_q16, Some(0));
    assert_eq!(zeros.absorption_success_q16, Some(0));
    assert_eq!(zeros.attack_success_q16, Some(0));
    assert_eq!(zeros.repair_success_q16, Some(0));
    assert_eq!(zeros.transfer_success_q16, Some(0));

    // A zero-tick living observation cannot produce time-based rates, but
    // ratios with a valid denominator still exist.
    let mut newborn = career(100, 100, None);
    newborn.counts = CareerCounters {
        useful_raw: 10,
        external_raw: 10,
        prey_energy_raw: 5,
        ..CareerCounters::default()
    };
    let newborn_metrics = metrics_for_career(&newborn, 100, 60);
    assert_eq!(newborn_metrics.efficiency_q16, Some(65_536));
    assert_eq!(newborn_metrics.energy_rate_q16, None);
    assert_eq!(newborn_metrics.matter_rate_q16, None);
    assert_eq!(newborn_metrics.reproduction_q16, None);
    assert_eq!(newborn_metrics.innovation_q16, None);

    // A zero base frequency makes only time-based metrics unavailable.
    let no_hz = metrics_for_career(&row, 60, 0);
    assert_eq!(no_hz.lifespan_ticks, Some(60));
    assert_eq!(no_hz.seconds_q16, None);
    assert_eq!(no_hz.energy_rate_q16, None);
    assert_eq!(no_hz.matter_rate_q16, None);
    assert_eq!(no_hz.reproduction_q16, None);
    assert_eq!(no_hz.innovation_q16, None);
    assert_eq!(no_hz.defense_q16, None);

    let mut no_forage = career(0, 0, Some((60, 1)));
    no_forage.counts = CareerCounters {
        prey_energy_raw: 10,
        external_raw: 5,
        ..CareerCounters::default()
    };
    let ratio = metrics_for_career(&no_forage, 60, 60);
    assert_eq!(ratio.foraging_q16, Some(131_072)); // 10 / (5 + 0)
}

#[test]
fn anti_goodhart_long_lived_inactive_cell_does_not_win_efficiency_or_reproduction() {
    let mut inactive = career(0, 0, Some((100_000, 1)));
    inactive.counts = CareerCounters {
        maintenance_raw: 1_000,
        ..CareerCounters::default()
    };
    let mut active = career(0, 0, Some((1_000, 1)));
    active.counts = CareerCounters {
        useful_raw: 100,
        external_raw: 50,
        chemical_raw: 50,
        offspring: 1,
        vm_raw: 100,
        ..CareerCounters::default()
    };

    let inactive_metrics = metrics_for_career(&inactive, 100_000, 60);
    let active_metrics = metrics_for_career(&active, 1_000, 60);

    // Long life alone does not create efficiency; no measured input -> None.
    assert_eq!(inactive_metrics.efficiency_q16, None);
    assert_eq!(inactive_metrics.lifespan_ticks, Some(100_000));
    assert_eq!(inactive_metrics.reproduction_q16, Some(0));
    assert_eq!(inactive_metrics.foraging_q16, Some(0));
    assert_eq!(inactive_metrics.energy_per_child_raw, None);

    assert_eq!(active_metrics.efficiency_q16, Some(65_536));
    assert!(active_metrics.reproduction_q16.unwrap() > inactive_metrics.reproduction_q16.unwrap());

    // On the default Pareto axes the inactive record is not on the front.
    let flags = pareto_flags_metrics(&[inactive_metrics, active_metrics], ParetoAxes::default());
    assert_eq!(flags, vec![false, true]);
}

#[test]
fn anti_goodhart_action_spam_does_not_win_ratios() {
    let mut spammer = career(0, 0, Some((600, 1)));
    spammer.counts = CareerCounters {
        absorb_attempts: 1_000,
        absorptions: 10,
        attack_attempts: 1_000,
        attacks: 10,
        repair_attempts: 1_000,
        repairs: 10,
        transfer_attempts: 1_000,
        transfers: 10,
        prey_energy_raw: 1,
        actions_raw: 10_000,
        ..CareerCounters::default()
    };
    let mut focused = career(0, 0, Some((600, 1)));
    focused.counts = CareerCounters {
        absorb_attempts: 2,
        absorptions: 2,
        attack_attempts: 2,
        attacks: 2,
        repair_attempts: 2,
        repairs: 2,
        transfer_attempts: 2,
        transfers: 2,
        prey_energy_raw: 10,
        actions_raw: 20,
        ..CareerCounters::default()
    };

    let spam = metrics_for_career(&spammer, 600, 60);
    let best = metrics_for_career(&focused, 600, 60);
    assert_eq!(spam.absorption_success_q16, Some(655)); // floor(0.01 * 65536)
    assert_eq!(spam.attack_success_q16, Some(655));
    assert_eq!(spam.repair_success_q16, Some(655));
    assert_eq!(spam.transfer_success_q16, Some(655));
    assert_eq!(best.absorption_success_q16, Some(65_536));
    assert_eq!(best.attack_success_q16, Some(65_536));
    assert_eq!(best.repair_success_q16, Some(65_536));
    assert_eq!(best.transfer_success_q16, Some(65_536));
    assert!(best.foraging_q16.unwrap() > spam.foraging_q16.unwrap());
    assert_eq!(spam.efficiency_q16, None);
}

#[test]
fn arithmetic_saturates_without_panicking_and_group_sums_stay_exact() {
    let mut huge = career(0, 0, Some((u64::MAX, 1)));
    huge.counts = CareerCounters {
        offspring: 3,
        mutations: u64::MAX,
        hgt_integrations: u64::MAX,
        external_raw: 1,
        useful_raw: u64::MAX,
        prey_energy_raw: u64::MAX,
        built_raw: u64::MAX,
        converted_raw: u64::MAX,
        vm_raw: u64::MAX,
        maintenance_raw: u64::MAX,
        movement_raw: u64::MAX,
        actions_raw: u64::MAX,
        bonds_raw: u64::MAX,
        repair_raw: u64::MAX,
        reinforce_raw: u64::MAX,
        division_raw: u64::MAX,
        envelope_raw: u64::MAX,
        metabolism_raw: u64::MAX,
        absorb_attempts: u64::MAX,
        absorptions: u64::MAX,
        attack_attempts: u64::MAX,
        attacks: u64::MAX,
        repair_attempts: u64::MAX,
        repairs: u64::MAX,
        transfer_attempts: u64::MAX,
        transfers: u64::MAX,
        damage_taken_raw: u64::MAX,
        mitigated_raw: u64::MAX,
        ..CareerCounters::default()
    };
    let metrics = metrics_for_career(&huge, u64::MAX, 60);
    assert_eq!(metrics.lifespan_ticks, Some(u64::MAX));
    assert_eq!(metrics.seconds_q16, Some(MAX_Q16_RAW));
    assert_eq!(metrics.efficiency_q16, Some(MAX_Q16_RAW));
    assert_eq!(metrics.matter_efficiency_q16, Some(65_536));
    assert_eq!(metrics.energy_per_child_raw, Some(u64::MAX / 3));
    assert_eq!(metrics.matter_per_child_raw, Some(u64::MAX / 3));
    assert_eq!(metrics.energy_rate_q16, Some(7_864_320)); // 2 * 60 * 65536
    assert_eq!(metrics.matter_rate_q16, Some(3_932_160)); // 60 * 65536
    assert_eq!(metrics.reproduction_q16, Some(0));
    assert_eq!(metrics.innovation_q16, Some(7_864_320)); // 2 * 60 * 65536
    assert_eq!(metrics.defense_q16, Some(32_768));
    assert_eq!(metrics.absorption_success_q16, Some(65_536));
    assert_eq!(metrics.attack_success_q16, Some(65_536));
    assert_eq!(metrics.repair_success_q16, Some(65_536));
    assert_eq!(metrics.transfer_success_q16, Some(65_536));
    assert!(metrics.foraging_q16.is_some());
    assert!(metrics.foraging_q16.unwrap() <= MAX_Q16_RAW);

    let group = metrics_for_group(&[huge.clone(), huge], u64::MAX, 60);
    assert_eq!(group.lifespan_ticks, Some(u64::MAX));
    assert_eq!(group.efficiency_q16, Some(MAX_Q16_RAW));
    assert_eq!(group.energy_per_child_raw, Some(u64::MAX / 3));
    assert_eq!(group.absorption_success_q16, Some(65_536));
}

#[test]
fn default_pareto_axes_are_efficiency_and_reproduction() {
    let axes = ParetoAxes::default();
    assert_eq!(
        axes,
        ParetoAxes::new(RankingMetric::Efficiency, RankingMetric::Reproduction)
    );
    assert_eq!(axes, DEFAULT_PARETO_AXES);
}

#[test]
fn pareto_default_and_custom_axes_on_metrics_and_scorecards() {
    let rows = [
        metrics_with(Some(10), Some(1)),
        metrics_with(Some(5), Some(10)),
        metrics_with(Some(4), Some(9)),  // dominated by row 1
        metrics_with(Some(10), Some(1)), // tied with row 0
        metrics_with(None, Some(100)),   // missing efficiency is not zero
        metrics_with(Some(1), None),     // missing reproduction is not zero
    ];
    assert_eq!(
        pareto_flags_metrics(&rows, ParetoAxes::default()),
        vec![true, true, false, true, false, false]
    );

    // Missing values are not treated as zero: with a valid (0,0) point, the
    // incomplete (None,100) point is still not on the front and does not
    // dominate the valid point.
    let mixed = [
        metrics_with(None, Some(100)),
        metrics_with(Some(0), Some(0)),
    ];
    assert_eq!(
        pareto_flags_metrics(&mixed, ParetoAxes::default()),
        vec![false, true]
    );

    // Custom axes: Foraging vs Defense.
    let custom_rows = [
        FitnessMetricsV1 {
            foraging_q16: Some(10),
            defense_q16: Some(1),
            efficiency_q16: Some(1),
            reproduction_q16: Some(100),
            ..FitnessMetricsV1::default()
        },
        FitnessMetricsV1 {
            foraging_q16: Some(5),
            defense_q16: Some(10),
            efficiency_q16: Some(100),
            reproduction_q16: Some(1),
            ..FitnessMetricsV1::default()
        },
        FitnessMetricsV1 {
            foraging_q16: Some(4),
            defense_q16: Some(9),
            ..FitnessMetricsV1::default()
        },
    ];
    let axes = ParetoAxes::new(RankingMetric::Foraging, RankingMetric::Defense);
    assert_eq!(
        pareto_flags_metrics(&custom_rows, axes),
        vec![true, true, false]
    );
    assert_eq!(pareto_keys(&custom_rows[1], axes), (Some(5), Some(10)));
    assert_eq!(metric_key(&custom_rows[0], RankingMetric::Age), None);
    assert_eq!(
        pareto_flags_metrics(
            &custom_rows,
            ParetoAxes::new(RankingMetric::Age, RankingMetric::Offspring)
        ),
        vec![false, false, false]
    );

    // Scorecard rows support Age and raw totals via ScorecardV1::key.
    let card_a = scorecard(
        metrics_with(Some(10), Some(1)),
        100,
        0,
        CareerCounters {
            offspring: 2,
            ..CareerCounters::default()
        },
    );
    let card_b = scorecard(
        metrics_with(Some(5), Some(10)),
        50,
        0,
        CareerCounters {
            offspring: 5,
            ..CareerCounters::default()
        },
    );
    let card_partial = scorecard(
        metrics_with(Some(10), Some(10)),
        75,
        1,
        CareerCounters {
            offspring: 99,
            ..CareerCounters::default()
        },
    );
    let score_axes = ParetoAxes::new(RankingMetric::Age, RankingMetric::Offspring);
    assert_eq!(
        scorecard_pareto_keys(&card_a, score_axes),
        (Some(100), Some(2))
    );
    assert_eq!(
        scorecard_pareto_keys(&card_b, score_axes),
        (Some(50), Some(5))
    );
    assert_eq!(
        scorecard_pareto_keys(&card_partial, score_axes),
        (Some(75), None)
    );
    assert_eq!(
        pareto_flags(&[card_a.clone(), card_b.clone(), card_partial], score_axes),
        vec![true, true, false]
    );
    assert_eq!(
        pareto_flags(
            &[card_a.clone(), card_b.clone(), card_a],
            ParetoAxes::default()
        ),
        vec![true, true, true]
    );
}

#[test]
fn pareto_ties_dominance_and_none_handling() {
    assert_eq!(
        pareto_flags_from_keys(&[
            (Some(5), Some(5)),
            (Some(5), Some(5)),
            (Some(5), Some(4)),
            (Some(4), Some(5)),
            (Some(4), Some(4)),
        ]),
        vec![true, true, false, false, false]
    );
    assert_eq!(
        pareto_flags_from_keys(&[(Some(5), Some(4)), (Some(5), Some(5)), (Some(4), Some(5)),]),
        vec![false, true, false]
    );
    assert_eq!(
        pareto_flags_from_keys(&[
            (None, None),
            (Some(1), None),
            (None, Some(1)),
            (Some(1), Some(1)),
            (Some(1), Some(1)),
        ]),
        vec![false, false, false, true, true]
    );
    assert_eq!(
        pareto_flags_from_keys(&[(Some(7), Some(7)), (Some(7), Some(7))]),
        vec![true, true]
    );
    // Equal axes reduce to maximum-value ties.
    assert_eq!(
        pareto_flags_from_keys(&[
            (Some(3), Some(3)),
            (Some(5), Some(5)),
            (Some(5), Some(5)),
            (Some(4), Some(4)),
        ]),
        vec![false, true, true, false]
    );
    assert!(pareto_flags_from_keys(&[]).is_empty());
}

#[test]
fn metrics_and_pareto_are_deterministic_under_permutation() {
    let mut careers = Vec::new();
    for (index, (useful, external, offspring)) in
        [(10u64, 8u64, 1u64), (40, 10, 0), (25, 25, 3), (0, 0, 0)]
            .into_iter()
            .enumerate()
    {
        let mut row = career(0, 0, Some((120 + index as u64 * 30, 1)));
        row.counts = CareerCounters {
            useful_raw: useful,
            external_raw: external,
            offspring,
            vm_raw: 10 + index as u64,
            ..CareerCounters::default()
        };
        careers.push(row);
    }
    let reference = metrics_for_group(&careers, 500, 60);
    let rotated = metrics_for_group(
        &[
            careers[2].clone(),
            careers[0].clone(),
            careers[3].clone(),
            careers[1].clone(),
        ],
        500,
        60,
    );
    let reversed = metrics_for_group(&careers.iter().rev().cloned().collect::<Vec<_>>(), 500, 60);
    assert_eq!(reference, rotated);
    assert_eq!(reference, reversed);

    let rows = vec![
        metrics_with(Some(10), Some(1)),
        metrics_with(Some(5), Some(10)),
        metrics_with(Some(4), Some(9)),
        metrics_with(Some(10), Some(1)),
        metrics_with(None, Some(100)),
        metrics_with(Some(7), Some(3)),
    ];
    let flags = pareto_flags_metrics(&rows, ParetoAxes::default());
    let permutation = [3usize, 0, 5, 2, 4, 1];
    let permuted_rows: Vec<_> = permutation.iter().map(|&i| rows[i].clone()).collect();
    let permuted_flags = pareto_flags_metrics(&permuted_rows, ParetoAxes::default());
    for (new_index, &old_index) in permutation.iter().enumerate() {
        assert_eq!(permuted_flags[new_index], flags[old_index]);
    }
}

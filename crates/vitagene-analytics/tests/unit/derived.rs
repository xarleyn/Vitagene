
use super::*;

fn assert_near_raw(actual: Fx, expected_raw: i32, tolerance_raw: i32) {
    let diff = (i64::from(actual.to_raw()) - i64::from(expected_raw)).abs();
    assert!(
        diff <= i64::from(tolerance_raw),
        "actual raw {} expected raw {} (tolerance {})",
        actual.to_raw(),
        expected_raw,
        tolerance_raw
    );
}

#[test]
fn empty_counts_have_no_entropy_or_effective_count() {
    assert_eq!(shannon_entropy_bits(&[]), None);
    assert_eq!(shannon_entropy_bits(&[0, 0]), None);
}

#[test]
fn single_type_entropy_is_zero_and_effective_count_is_one() {
    let h = shannon_entropy_bits(&[7]).expect("entropy");
    assert_eq!(h, Fx::ZERO);
    assert_eq!(effective_type_count(h), Fx::ONE);
    assert_eq!(shannon_entropy_bits(&[0, 7, 0]), Some(Fx::ZERO));
}

#[test]
fn equal_types_yield_exact_log2_entropy_and_power_of_two_geff() {
    let h2 = shannon_entropy_bits(&[1, 1]).expect("entropy");
    assert_eq!(h2, Fx::ONE);
    assert_eq!(effective_type_count(h2), Fx::from_int(2));

    let h4 = shannon_entropy_bits(&[5, 5, 5, 5]).expect("entropy");
    assert_eq!(h4, Fx::from_int(2));
    assert_eq!(effective_type_count(h4), Fx::from_int(4));

    let h8 = shannon_entropy_bits(&[1; 8]).expect("entropy");
    assert_eq!(h8, Fx::from_int(3));
    assert_eq!(effective_type_count(h8), Fx::from_int(8));
}

#[test]
fn toy_population_shannon_entropy_and_geff() {
    // Counts 10, 6, 2, 2 over N=20 (p = 0.5, 0.3, 0.1, 0.1).
    // H = 0.5*1 + 0.3*log2(10/3) + 2*0.1*log2(10) ~= 1.685475 bits.
    // 2^H ~= 3.21714.
    let counts = [10, 6, 2, 2];
    let h = shannon_entropy_bits(&counts).expect("entropy");
    // 1.685475 * 65536 ~= 110459.3.
    assert_near_raw(h, 110_459, 2);
    let g_eff = effective_type_count(h);
    // 2^1.6854753 = 3.2171366 -> * 65536 ~= 210794.1.
    assert_near_raw(g_eff, 210_794, 8);
    // G_eff is bounded by the number of types and by the population size.
    assert!(g_eff > Fx::from_int(3));
    assert!(g_eff < Fx::from_int(4));
    // Deterministic repeat.
    assert_eq!(shannon_entropy_bits(&counts), Some(h));
    assert_eq!(effective_type_count(h), g_eff);
}

#[test]
fn uneven_two_type_entropy_is_symmetric_and_geff_belongs_to_range() {
    let a = shannon_entropy_bits(&[3, 1]).expect("entropy");
    let b = shannon_entropy_bits(&[1, 3]).expect("entropy");
    assert_eq!(a, b);
    // H(0.75, 0.25) = 0.811278 bits.
    assert_near_raw(a, 53_168, 2);
    let g_eff = effective_type_count(a);
    // 2^0.81127812 ~= 1.754886 -> * 65536 ~= 115000.3.
    assert_near_raw(g_eff, 115_000, 8);
}

#[test]
fn effective_count_handles_negative_entropy_and_saturation() {
    assert_eq!(effective_type_count(Fx::NEG_ONE), Fx::ONE);
    assert_eq!(effective_type_count(Fx::ZERO), Fx::ONE);
    assert_eq!(effective_type_count(Fx::from_int(MAX_FX_EXPONENT)), Fx::MAX);
    assert_eq!(effective_type_count(Fx::from_int(100)), Fx::MAX);
    // Just below saturation stays below Fx::MAX but near 2^14.
    let near_max = effective_type_count(Fx::from_int(14));
    assert_eq!(near_max, Fx::from_int(1 << 14));
}

#[test]
fn organism_complexity_matches_formula_and_handles_cycles() {
    // V=1, E=0, U=1: mu = 0, C = log2(2) + log2(1) + log2(1) = 1.
    let single = organism_complexity(1, 0, 1).expect("complexity");
    assert_eq!(single.cycle_rank, 0);
    assert_eq!(single.complexity, Fx::ONE);

    // V=4, E=3 (tree), U=2: mu = 0, C = log2(5) + 0 + log2(2) ~= 3.321928.
    let tree = organism_complexity(4, 3, 2).expect("complexity");
    assert_eq!(tree.cycle_rank, 0);
    assert_near_raw(tree.complexity, 217_706, 2);

    // V=4, E=5, U=4: mu = 2, C = log2(5)+log2(3)+log2(4) ~= 5.906891.
    let cyclic = organism_complexity(4, 5, 4).expect("complexity");
    assert_eq!(cyclic.cycle_rank, 2);
    assert_near_raw(cyclic.complexity, 387_114, 2);
    assert!(cyclic.complexity > tree.complexity);

    // Inconsistent graph (E + 1 < V) clamps mu to 0.
    let disconnected = organism_complexity(5, 1, 1).expect("complexity");
    assert_eq!(disconnected.cycle_rank, 0);
    // log2(6) ~= 2.5849625 -> 169408.1.
    assert_near_raw(disconnected.complexity, 169_408, 2);
}

#[test]
fn organism_complexity_rejects_missing_cells_or_specializations() {
    assert_eq!(organism_complexity(0, 0, 1), None);
    assert_eq!(organism_complexity(3, 2, 0), None);
}

#[test]
fn energy_efficiency_divides_by_consumed_energy_and_rejects_zero_denominator() {
    let eta =
        energy_efficiency(Fx::from_int(3), Fx::from_int(2), Fx::from_int(4)).expect("efficiency");
    assert_eq!(eta, Fx::HALF);
    assert_eq!(energy_efficiency(Fx::from_int(1), Fx::ZERO, Fx::ZERO), None);
    assert_eq!(
        energy_efficiency(Fx::from_int(1), Fx::from_int(-1), Fx::ZERO),
        None
    );
    assert_eq!(
        energy_efficiency(Fx::ZERO, Fx::ONE, Fx::ONE),
        Some(Fx::ZERO)
    );
}

#[test]
fn reproduction_rate_is_births_per_cell_second() {
    // Population 10 for 60 ticks -> sum = 600 cell-ticks = 10 cell-seconds.
    assert_eq!(reproduction_rate(120, 600), Some(Fx::from_int(12)));
    assert_eq!(reproduction_rate(0, 600), Some(Fx::ZERO));
    assert_eq!(reproduction_rate(10, 0), None);
    // Fractional rate: 1 birth over 120 cell-ticks (60 cells for 2 ticks?)
    // = 1 / (120/60) = 0.5.
    assert_eq!(reproduction_rate(1, 120), Some(Fx::HALF));
}

#[test]
fn lifespan_observations_convert_ticks_and_seconds() {
    let dead = LifespanObservation::dead(Tick(0), Tick(120));
    assert_eq!(dead.duration_ticks(), 120);
    assert_eq!(dead.duration_seconds(), Fx::from_int(2));
    assert!(!dead.censored);

    let alive = LifespanObservation::censored(Tick(60), Tick(150));
    assert_eq!(alive.duration_ticks(), 90);
    assert_eq!(alive.duration_seconds(), Fx::from_ratio(3, 2));
    assert!(alive.censored);

    let malformed = LifespanObservation::dead(Tick(100), Tick(50));
    assert_eq!(malformed.duration_ticks(), 0);
    assert_eq!(malformed.duration_seconds(), Fx::ZERO);
}

#[test]
fn lifespan_stats_track_censoring_separately() {
    let empty = lifespan_stats(&[]);
    assert_eq!(empty, LifespanStats::default());
    assert_eq!(empty.mean_death_seconds, None);
    assert_eq!(empty.mean_observed_seconds, None);
    assert_eq!(empty.censored_fraction, None);

    let observations = [
        LifespanObservation::dead(Tick(0), Tick(60)),      // 1 s
        LifespanObservation::dead(Tick(0), Tick(180)),     // 3 s
        LifespanObservation::censored(Tick(0), Tick(120)), // 2 s, censored
    ];
    let stats = lifespan_stats(&observations);
    assert_eq!(stats.observed, 3);
    assert_eq!(stats.deaths, 2);
    assert_eq!(stats.censored, 1);
    // Uncensored mean = (1 + 3) / 2 = 2 s.
    assert_eq!(stats.mean_death_seconds, Some(Fx::from_int(2)));
    // All-record mean = (1 + 3 + 2) / 3 = 2 s (coincidentally equal).
    assert_eq!(stats.mean_observed_seconds, Some(Fx::from_int(2)));
    assert_eq!(stats.max_observed_ticks, Some(180));
    assert_eq!(stats.censored_fraction, Some(Fx::from_ratio(1, 3)));

    let all_censored = [
        LifespanObservation::censored(Tick(0), Tick(120)),
        LifespanObservation::censored(Tick(0), Tick(240)),
    ];
    let stats = lifespan_stats(&all_censored);
    assert_eq!(stats.deaths, 0);
    assert_eq!(stats.censored, 2);
    assert_eq!(stats.mean_death_seconds, None);
    assert_eq!(stats.mean_observed_seconds, Some(Fx::from_int(3)));
    assert_eq!(stats.censored_fraction, Some(Fx::ONE));
}

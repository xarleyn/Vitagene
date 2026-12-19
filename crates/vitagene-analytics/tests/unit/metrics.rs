
use super::*;
use vitagene_core::{CellId, GenomeId};

fn cell(id: u64, genome: u64, organism: u64, depth: u32, energy: Fx, age: u64) -> CellObservation {
    CellObservation {
        cell_id: CellId(id),
        genome_id: GenomeId(genome),
        organism_id: OrganismId(organism),
        birth_depth: depth,
        energy,
        age,
        kind: 0,
    }
}

#[test]
fn empty_metrics_have_no_median_or_quantiles() {
    let metrics = PopulationMetrics::empty(Tick(5));
    assert_eq!(metrics.tick, Tick(5));
    assert_eq!(metrics.cell_count, 0);
    assert_eq!(metrics.organism_count, 0);
    assert_eq!(metrics.unique_genomes, 0);
    assert_eq!(metrics.median_birth_depth, None);
    assert_eq!(metrics.median_birth_depth_x2, None);
    assert_eq!(metrics.p95_birth_depth, None);
    assert_eq!(metrics.max_birth_depth, None);
    assert_eq!(metrics.mean_energy, None);
    assert_eq!(metrics.median_energy, None);
    assert_eq!(metrics.mean_age, None);
    assert_eq!(metrics.diversity, None);
    assert_eq!(metrics.gini_simpson, None);
    assert_eq!(metrics.shannon_entropy, None);
    assert_eq!(metrics.effective_genomes, None);
    assert_eq!(metrics.organism_sizes, None);
    assert!(metrics.field_totals.is_empty());
}

#[test]
fn metrics_cover_population_energy_age_diversity_and_organisms() {
    let cells = vec![
        cell(1, 10, 100, 1, Fx::from_int(2), 10),
        cell(2, 10, 100, 1, Fx::from_int(4), 20),
        cell(3, 20, 200, 3, Fx::from_int(3), 40),
        cell(4, 30, 200, 5, Fx::from_int(5), 50),
    ];
    let totals = [
        FieldTotal {
            field_id: 2,
            total: Fx::from_int(7),
        },
        FieldTotal {
            field_id: 1,
            total: Fx::from_int(3),
        },
    ];
    let obs = WorldObservation::new(Tick(60), &cells).with_field_totals(&totals);
    let metrics = PopulationMetrics::from_observation(&obs);

    assert_eq!(metrics.cell_count, 4);
    assert_eq!(metrics.organism_count, 2);
    assert_eq!(metrics.unique_genomes, 3);
    // Birth depths [1, 1, 3, 5]: median (1+3)/2 = 2 (exact x2 = 4), p95 rank 4 -> 5.
    assert_eq!(metrics.median_birth_depth, Some(Fx::from_int(2)));
    assert_eq!(metrics.median_birth_depth_x2, Some(4));
    assert_eq!(metrics.p95_birth_depth, Some(Fx::from_int(5)));
    assert_eq!(metrics.max_birth_depth, Some(5));
    // Mean energy (2+4+3+5)/4 = 3.5, median (3+4)/2 = 3.5.
    assert_eq!(metrics.mean_energy, Some(Fx::from_ratio(7, 2)));
    assert_eq!(metrics.median_energy, Some(Fx::from_ratio(7, 2)));
    // Mean age (10+20+40+50)/4 = 30.
    assert_eq!(metrics.mean_age, Some(30));
    // Diversity 3 / 4 = 0.75.
    assert_eq!(metrics.diversity, Some(Fx::from_ratio(3, 4)));
    // Genome counts are [2, 1, 1] over N=4: 1 - (4+1+1)/16 = 10/16 = 0.625.
    assert_eq!(metrics.gini_simpson, Some(Fx::from_ratio(5, 8)));
    // H = 0.5*1 + 2*0.25*2 = 1.5 bits; G_eff = 2^1.5 ~= 2.828427.
    assert_eq!(metrics.shannon_entropy, Some(Fx::from_ratio(3, 2)));
    let g_eff = metrics.effective_genomes.expect("effective genomes");
    assert!((i64::from(g_eff.to_raw()) - 185_364).abs() <= 8);
    let sizes = metrics.organism_sizes.expect("sizes");
    assert_eq!(sizes.count, 2);
    assert_eq!(sizes.mean, Fx::from_int(2));
    assert_eq!(sizes.median, Fx::from_int(2));
    assert_eq!(sizes.max, 2);
    assert_eq!(metrics.field_totals.len(), 2);
    assert_eq!(metrics.field_totals[0].field_id, 1);
    assert_eq!(metrics.field_totals[1].field_id, 2);

    let row = metrics.to_row();
    assert_eq!(row.tick, Tick(60));
    assert_eq!(row.cell_count, 4);
    assert_eq!(row.organism_count, 2);
    assert_eq!(row.unique_genomes, 3);
    assert_eq!(row.median_birth_depth, Some(Fx::from_int(2)));
    assert_eq!(row.median_birth_depth_x2, Some(4));
    assert_eq!(row.p95_birth_depth, Some(Fx::from_int(5)));
    assert_eq!(row.max_birth_depth, Some(5));
    assert_eq!(row.mean_energy, Some(Fx::from_ratio(7, 2)));
    assert_eq!(row.median_energy, Some(Fx::from_ratio(7, 2)));
    assert_eq!(row.mean_age, Some(30));
    assert_eq!(row.diversity, Some(Fx::from_ratio(3, 4)));
    assert_eq!(row.gini_simpson, Some(Fx::from_ratio(5, 8)));
    assert_eq!(row.shannon_entropy, Some(Fx::from_ratio(3, 2)));
    assert_eq!(row.effective_genomes, metrics.effective_genomes);
    assert_eq!(row.largest_organism_size, Some(2));
    assert_eq!(row.mean_organism_size, Some(Fx::from_int(2)));

    let sample = PopulationSample::from_observation(&obs);
    assert_eq!(PopulationMetrics::from_sample(&sample), metrics);
}

#[test]
fn organism_size_mean_is_fixed_point_and_handles_uneven_groups() {
    let cells = vec![
        cell(1, 1, 10, 0, Fx::ONE, 1),
        cell(2, 1, 10, 0, Fx::ONE, 1),
        cell(3, 1, 10, 0, Fx::ONE, 1),
        cell(4, 2, 20, 0, Fx::ONE, 1),
    ];
    let metrics = PopulationMetrics::from_cells(Tick(0), &cells);
    let sizes = metrics.organism_sizes.expect("sizes");
    assert_eq!(sizes.count, 2);
    // sizes [1, 3]: mean 2, median 2, max 3.
    assert_eq!(sizes.mean, Fx::from_int(2));
    assert_eq!(sizes.median, Fx::from_int(2));
    assert_eq!(sizes.max, 3);
}

#[test]
fn time_series_samples_at_1hz_and_respects_bound() {
    let mut series = MetricsTimeSeries::at_1hz();
    assert_eq!(series.sample_interval_ticks(), 60);
    assert!(series.is_empty());
    assert_eq!(
        series.maybe_sample(&WorldObservation::new(Tick(30), &[])),
        None
    );
    let row0 = series
        .maybe_sample(&WorldObservation::new(Tick(0), &[]))
        .expect("tick 0 sampled");
    assert_eq!(row0.tick, Tick(0));
    assert_eq!(row0.median_birth_depth, None);
    // Repeating the same tick does not duplicate the sample.
    assert_eq!(
        series.maybe_sample(&WorldObservation::new(Tick(0), &[])),
        None
    );
    assert!(
        series
            .maybe_sample(&WorldObservation::new(Tick(60), &[]))
            .is_some()
    );
    assert_eq!(series.len(), 2);
    assert_eq!(series.rows()[0].tick, Tick(0));
    assert_eq!(series.rows()[1].tick, Tick(60));

    let mut bounded = MetricsTimeSeries::bounded(10, 2);
    for tick in [0, 10, 20, 30] {
        assert!(
            bounded
                .maybe_sample(&WorldObservation::new(Tick(tick), &[]))
                .is_some()
        );
    }
    assert_eq!(bounded.len(), 2);
    let ticks: Vec<u64> = bounded.iter().map(|row| row.tick.get()).collect();
    assert_eq!(ticks, vec![20, 30]);
    bounded.set_max_rows(Some(1));
    assert_eq!(bounded.len(), 1);
    assert_eq!(bounded.last().unwrap().tick, Tick(30));
    bounded.set_max_rows(None);
    assert_eq!(bounded.max_rows(), None);
    bounded.clear();
    assert!(bounded.is_empty());

    let never = MetricsTimeSeries::new(0);
    assert!(!never.should_sample(Tick(0)));
    assert_eq!(
        never
            .clone()
            .maybe_sample(&WorldObservation::new(Tick(0), &[])),
        None
    );
}

#[test]
fn even_energy_median_truncates_deterministically() {
    let cells = vec![
        cell(1, 1, 1, 0, Fx::from_raw(1), 0),
        cell(2, 2, 2, 0, Fx::from_raw(2), 0),
    ];
    let metrics = PopulationMetrics::from_cells(Tick(0), &cells);
    // (1 + 2) / 2 = 1.5 raw, truncated toward zero to 1 raw.
    assert_eq!(metrics.median_energy, Some(Fx::from_raw(1)));
    assert_eq!(metrics.mean_energy, Some(Fx::from_raw(1)));
    // Depth median (0+0)/2 = 0, Gini 1 - (1+1)/4 = 0.5 for two unique genomes.
    assert_eq!(metrics.median_birth_depth_x2, Some(0));
    assert_eq!(metrics.gini_simpson, Some(Fx::from_ratio(1, 2)));
}

#[test]
fn toy_twenty_cell_population_metrics_formulas() {
    // Counts A=10, B=6, C=2, D=2 with depths 2..6 as in docs toy example.
    let mut cells = Vec::new();
    let mut id = 1u64;
    let mut push = |genome: u64, depth: u32, count: usize| {
        for _ in 0..count {
            cells.push(cell(id, genome, id, depth, Fx::ONE, 0));
            id += 1;
        }
    };
    push(1, 2, 4);
    push(1, 3, 4);
    push(1, 4, 2);
    push(2, 4, 4);
    push(2, 5, 2);
    push(3, 5, 2);
    push(4, 6, 2);
    let metrics = PopulationMetrics::from_cells(Tick(0), &cells);
    assert_eq!(metrics.cell_count, 20);
    assert_eq!(metrics.unique_genomes, 4);
    assert_eq!(metrics.median_birth_depth, Some(Fx::from_int(4)));
    assert_eq!(metrics.median_birth_depth_x2, Some(8));
    // 1 - (100 + 36 + 4 + 4) / 400 = 256/400 = 0.64.
    assert_eq!(metrics.gini_simpson, Some(Fx::from_ratio(16, 25)));
    assert_eq!(metrics.gini_simpson, Some(Fx::from_ratio(64, 100)));
    // Shannon H for counts 10, 6, 2, 2 is ~1.685475 bits; 2^H ~= 3.217137.
    let h = metrics.shannon_entropy.expect("shannon entropy");
    assert!((i64::from(h.to_raw()) - 110_459).abs() <= 2);
    let g_eff = metrics.effective_genomes.expect("effective genomes");
    assert!((i64::from(g_eff.to_raw()) - 210_794).abs() <= 8);
}

#[test]
fn single_genome_population_has_zero_entropy_and_one_effective_genome() {
    let cells = vec![cell(1, 7, 1, 0, Fx::ONE, 0), cell(2, 7, 1, 0, Fx::ONE, 0)];
    let metrics = PopulationMetrics::from_cells(Tick(0), &cells);
    assert_eq!(metrics.shannon_entropy, Some(Fx::ZERO));
    assert_eq!(metrics.effective_genomes, Some(Fx::ONE));
    assert_eq!(metrics.to_row().effective_genomes, Some(Fx::ONE));
    // Deterministic repeat.
    assert_eq!(PopulationMetrics::from_cells(Tick(0), &cells), metrics);
}

#[test]
fn large_birth_depths_keep_exact_doubled_median() {
    let cells = vec![
        cell(1, 1, 1, 40_000, Fx::ONE, 0),
        cell(2, 1, 1, 50_000, Fx::ONE, 0),
    ];
    let metrics = PopulationMetrics::from_cells(Tick(0), &cells);
    assert_eq!(metrics.median_birth_depth_x2, Some(90_000));
    assert_eq!(metrics.median_birth_depth, Some(Fx::MAX));
    assert_eq!(metrics.to_row().median_birth_depth_x2, Some(90_000));
}

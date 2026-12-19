//! Property invariants for analytics metrics, bounded series and species
//! clustering (VIT-100).

use proptest::prelude::*;
use vitagene_analytics::{
    CellObservation, FieldTotal, GenomeSketch, MetricRow, MetricsTimeSeries, PhenotypeSignature,
    PopulationMetrics, PopulationSample, SpeciesObservation, SpeciesThresholds, cluster_species,
};
use vitagene_core::{CellId, Fx, GenomeId, OrganismId, Tick};

fn observations(raw: &[(i32, u32, u16)]) -> Vec<(CellObservation, SpeciesObservation)> {
    raw.iter()
        .enumerate()
        .map(|(index, (energy, depth, kind))| {
            let genome_id = GenomeId((index % 4 + 1) as u64);
            let cell = CellObservation {
                cell_id: CellId((index + 1) as u64),
                genome_id,
                organism_id: OrganismId((index % 2 + 1) as u64),
                birth_depth: *depth % 64,
                energy: Fx::from_raw((*energy).clamp(-1_000_000, 1_000_000)),
                age: u64::from(*kind) % 10_000,
                kind: *kind % 8,
            };
            let species = SpeciesObservation {
                cell_id: cell.cell_id,
                genome_id,
                genome: GenomeSketch {
                    gene_count: 1 + (*depth % 5),
                    genome_length: 8 + (*kind as u32 % 64),
                    instruction_histogram_hash: u64::from(*kind)
                        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                        ^ u64::from(*depth),
                },
                phenotype: PhenotypeSignature {
                    cell_size: 1 + (*kind as u32 % 16),
                    energy: Fx::from_raw((*energy).clamp(-1_000_000, 1_000_000)),
                    behavior_flags: u32::from(*kind),
                },
            };
            (cell, species)
        })
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn metrics_series_and_clustering_invariants(
        raw in prop::collection::vec((any::<i32>(), any::<u32>(), any::<u16>()), 0..=10),
        max_rows in 0usize..=4,
        sample_count in 1usize..=8,
    ) {
        let pairs = observations(&raw);
        let cells: Vec<CellObservation> = pairs.iter().map(|(cell, _)| *cell).collect();
        let species: Vec<SpeciesObservation> = pairs.iter().map(|(_, species)| *species).collect();

        let sample = PopulationSample::from_cells(Tick(60), cells.clone()).with_field_totals(&[
            FieldTotal { field_id: 1, total: Fx::from_raw(10) },
            FieldTotal { field_id: 0, total: Fx::from_raw(20) },
        ]);
        let metrics = PopulationMetrics::from_sample(&sample);
        prop_assert_eq!(metrics.cell_count as usize, cells.len());
        prop_assert_eq!(metrics.field_totals.len(), 2);
        prop_assert_eq!(metrics.field_totals[0].field_id, 0);
        prop_assert_eq!(metrics.field_totals[1].field_id, 1);
        if cells.is_empty() {
            prop_assert_eq!(metrics.organism_count, 0);
            prop_assert_eq!(metrics.unique_genomes, 0);
            prop_assert!(metrics.shannon_entropy.is_none());
            prop_assert!(metrics.diversity.is_none());
            prop_assert!(metrics.organism_sizes.is_none());
        } else {
            prop_assert!(metrics.unique_genomes >= 1);
            prop_assert!(metrics.unique_genomes as usize <= cells.len());
            prop_assert!(metrics.organism_count >= 1);
            prop_assert!(metrics.organism_count as usize <= cells.len());
            if let Some(entropy) = metrics.shannon_entropy {
                prop_assert!(entropy >= Fx::ZERO);
            }
            if let Some(effective) = metrics.effective_genomes {
                prop_assert!(effective >= Fx::ONE);
                prop_assert!(effective <= Fx::from_int(metrics.cell_count as i32));
            }
            prop_assert!(metrics.organism_sizes.is_some());
        }
        // Field totals are canonical sorted and independent of input order.
        let reversed = PopulationSample::from_cells(Tick(60), cells.clone()).with_field_totals(&[
            FieldTotal { field_id: 0, total: Fx::from_raw(20) },
            FieldTotal { field_id: 1, total: Fx::from_raw(10) },
        ]);
        prop_assert_eq!(PopulationMetrics::from_sample(&reversed), metrics);

        // Bounded time-series rows never exceed max_rows and ticks increase.
        let mut series = MetricsTimeSeries::bounded(60, max_rows);
        let mut prev_tick: Option<Tick> = None;
        for index in 0..sample_count {
            let tick = Tick((index as u64 + 1) * 60);
            let tick_metrics = PopulationMetrics::from_cells(tick, &cells);
            let row: MetricRow = series.record_metrics(&tick_metrics);
            prop_assert_eq!(row.tick, tick);
            if let Some(max) = series.max_rows() {
                prop_assert!(series.len() <= max);
                if max == 0 {
                    prop_assert!(series.is_empty());
                }
            }
            if max_rows > 0 {
                let last = series.last().unwrap();
                prop_assert_eq!(last.tick, tick);
                if let Some(prev) = prev_tick {
                    prop_assert!(last.tick > prev);
                }
                prev_tick = Some(last.tick);
            }
        }

        // Species clustering is deterministic and independent of input order.
        let thresholds = SpeciesThresholds::default();
        let clustering = cluster_species(&species, &thresholds);
        let mut reversed_species = species.clone();
        reversed_species.reverse();
        let reversed_clustering = cluster_species(&reversed_species, &thresholds);
        prop_assert_eq!(&clustering, &reversed_clustering);
        let unique_genomes = {
            let mut ids: Vec<GenomeId> = species.iter().map(|obs| obs.genome_id).collect();
            ids.sort();
            ids.dedup();
            ids.len()
        };
        prop_assert_eq!(clustering.genome_to_representative.len(), unique_genomes);
        prop_assert!(clustering.cluster_count() <= unique_genomes);
        for (&genome, &representative) in &clustering.genome_to_representative {
            prop_assert_eq!(clustering.representative_of(genome), Some(representative));
            prop_assert!(clustering.find_cluster(representative).is_some());
        }
    }
}


use super::*;

#[allow(clippy::too_many_arguments)]
fn obs(
    cell_id: u64,
    genome_id: u64,
    gene_count: u32,
    length: u32,
    hash: u64,
    cell_size: u32,
    energy: Fx,
    flags: u32,
) -> SpeciesObservation {
    SpeciesObservation {
        cell_id: CellId(cell_id),
        genome_id: GenomeId(genome_id),
        genome: GenomeSketch {
            gene_count,
            genome_length: length,
            instruction_histogram_hash: hash,
        },
        phenotype: PhenotypeSignature {
            cell_size,
            energy,
            behavior_flags: flags,
        },
    }
}

fn thresholds() -> SpeciesThresholds {
    SpeciesThresholds {
        max_gene_count_delta: 1,
        max_genome_length_delta: 4,
        max_instruction_hash_bit_delta: 0,
        max_cell_size_delta: 1,
        max_energy_delta: Fx::from_int(1),
        max_behavior_flag_bit_delta: 0,
    }
}

#[test]
fn empty_input_has_no_clusters() {
    let result = cluster_species(&[], &SpeciesThresholds::default());
    assert!(result.clusters.is_empty());
    assert_eq!(result.cluster_count(), 0);
    assert_eq!(result.representative_of(GenomeId(1)), None);
    assert_eq!(result.find_cluster(GenomeId(1)), None);
}

#[test]
fn clusters_by_threshold_and_uses_stable_representatives() {
    let observations = vec![
        obs(1, 10, 5, 100, 0xAA, 4, Fx::from_int(2), 0b001),
        obs(2, 30, 6, 105, 0xAA, 5, Fx::from_int(2), 0b001),
        obs(3, 20, 5, 100, 0xAA, 4, Fx::from_int(2), 0b001),
        obs(4, 40, 9, 100, 0xAA, 4, Fx::from_int(2), 0b001),
    ];
    let result = cluster_species(&observations, &thresholds());
    assert_eq!(result.cluster_count(), 3);
    // Representative is the smallest genome id in each cluster.
    assert_eq!(result.representative_of(GenomeId(10)), Some(GenomeId(10)));
    assert_eq!(result.representative_of(GenomeId(20)), Some(GenomeId(10)));
    assert_eq!(result.representative_of(GenomeId(30)), Some(GenomeId(30)));
    assert_eq!(result.representative_of(GenomeId(40)), Some(GenomeId(40)));

    let first = result.find_cluster(GenomeId(10)).expect("first cluster");
    assert_eq!(first.member_genome_ids, vec![GenomeId(10), GenomeId(20)]);
    assert_eq!(first.cell_count, 2);
    assert_eq!(first.representative_sketch.gene_count, 5);
    let second = result.find_cluster(GenomeId(30)).expect("second cluster");
    assert_eq!(second.member_genome_ids, vec![GenomeId(30)]);
    let third = result.find_cluster(GenomeId(40)).expect("third cluster");
    assert_eq!(third.member_genome_ids, vec![GenomeId(40)]);
}

#[test]
fn output_is_independent_of_input_order() {
    let observations = vec![
        obs(1, 10, 5, 100, 0xAA, 4, Fx::from_int(2), 0b001),
        obs(2, 10, 5, 100, 0xAA, 6, Fx::from_int(4), 0b010),
        obs(3, 25, 5, 101, 0xAA, 5, Fx::from_int(3), 0b011),
        obs(4, 7, 6, 105, 0xAA, 4, Fx::from_int(1), 0b001),
        obs(5, 99, 20, 300, 0x0F, 9, Fx::from_int(9), 0b111),
    ];
    let baseline = cluster_species(&observations, &thresholds());
    let mut reversed = observations.clone();
    reversed.reverse();
    assert_eq!(cluster_species(&reversed, &thresholds()), baseline);
    let rotated = vec![
        observations[2],
        observations[4],
        observations[0],
        observations[3],
        observations[1],
    ];
    assert_eq!(cluster_species(&rotated, &thresholds()), baseline);

    // Same genome cells aggregate into one genome profile: median energy 3,
    // max size 6, OR flags 0b011.
    let cluster = baseline.find_cluster(GenomeId(10)).expect("cluster 10");
    assert_eq!(cluster.representative_phenotype.cell_size, 6);
    assert_eq!(cluster.representative_phenotype.energy, Fx::from_int(3));
    assert_eq!(cluster.representative_phenotype.behavior_flags, 0b011);
    assert_eq!(cluster.cell_count, 3);
}

#[test]
fn every_threshold_dimension_is_enforced() {
    let base = obs(1, 1, 5, 100, 0b0, 4, Fx::from_int(2), 0b0);
    let base_profile = SpeciesProfile {
        genome: base.genome,
        phenotype: base.phenotype,
    };
    let limits = thresholds();
    assert!(limits.compatible(&base_profile, &base_profile));

    let too_many_genes = SpeciesProfile {
        genome: GenomeSketch {
            gene_count: 7,
            ..base.genome
        },
        phenotype: base.phenotype,
    };
    assert!(!limits.compatible(&base_profile, &too_many_genes));

    let too_long = SpeciesProfile {
        genome: GenomeSketch {
            genome_length: 105,
            ..base.genome
        },
        phenotype: base.phenotype,
    };
    assert!(!limits.compatible(&base_profile, &too_long));

    let different_hash = SpeciesProfile {
        genome: GenomeSketch {
            instruction_histogram_hash: 0b1,
            ..base.genome
        },
        phenotype: base.phenotype,
    };
    assert!(!limits.compatible(&base_profile, &different_hash));

    let too_big = SpeciesProfile {
        phenotype: PhenotypeSignature {
            cell_size: 6,
            ..base.phenotype
        },
        ..base_profile
    };
    assert!(!limits.compatible(&base_profile, &too_big));

    let too_energetic = SpeciesProfile {
        phenotype: PhenotypeSignature {
            energy: Fx::from_int(4),
            ..base.phenotype
        },
        ..base_profile
    };
    assert!(!limits.compatible(&base_profile, &too_energetic));

    let different_flags = SpeciesProfile {
        phenotype: PhenotypeSignature {
            behavior_flags: 0b1,
            ..base.phenotype
        },
        ..base_profile
    };
    assert!(!limits.compatible(&base_profile, &different_flags));
}

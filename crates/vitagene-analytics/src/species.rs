//! Analytical species clustering.
//!
//! **This is an explicitly analytical heuristic, not a simulation rule.**
//! Clusters are derived only from observation snapshots, never influence
//! selection or world state, and have no hardcoded biological species. With
//! horizontal gene transfer or reticulate evolution a "species" is just a
//! convenient label for UI and analytics.

use std::collections::BTreeMap;

use vitagene_core::{CellId, Fx, GenomeId};

use crate::metrics::median_fx_values;

/// Default maximum difference in gene count for two genomes to cluster.
pub const DEFAULT_MAX_GENE_COUNT_DELTA: u32 = 2;
/// Default maximum difference in genome length (instructions/bases) to cluster.
pub const DEFAULT_MAX_GENOME_LENGTH_DELTA: u32 = 16;
/// Default maximum Hamming distance (bits) between instruction histogram hashes.
pub const DEFAULT_MAX_INSTRUCTION_HASH_BIT_DELTA: u32 = 8;
/// Default maximum difference in cell size.
pub const DEFAULT_MAX_CELL_SIZE_DELTA: u32 = 4;
/// Default maximum difference in cell energy (Q16.16).
pub const DEFAULT_MAX_ENERGY_DELTA: Fx = Fx::ONE;
/// Default maximum Hamming distance (bits) between behavior flag words.
pub const DEFAULT_MAX_BEHAVIOR_FLAG_BIT_DELTA: u32 = 2;

/// Structural genome sketch used for analytical distance.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GenomeSketch {
    /// Number of genes in the genome.
    pub gene_count: u32,
    /// Genome length (instructions or bases, caller-defined unit).
    pub genome_length: u32,
    /// Opaque stable hash of the instruction/opcode histogram.
    pub instruction_histogram_hash: u64,
}

/// Coarse phenotype signature used for analytical distance.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PhenotypeSignature {
    /// Cell size (caller-defined unit).
    pub cell_size: u32,
    /// Cell energy in Q16.16.
    pub energy: Fx,
    /// Bit flags describing observed behavior.
    pub behavior_flags: u32,
}

/// One cell observation fed into analytical clustering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeciesObservation {
    /// Cell identifier (used only as part of deterministic aggregation).
    pub cell_id: CellId,
    /// Genome carried by the cell.
    pub genome_id: GenomeId,
    /// Genome sketch of that genome.
    pub genome: GenomeSketch,
    /// Observed phenotype signature of the cell.
    pub phenotype: PhenotypeSignature,
}

/// Aggregated genome profile produced by deterministic aggregation of cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SpeciesProfile {
    /// Canonical genome sketch.
    pub genome: GenomeSketch,
    /// Aggregated phenotype signature.
    pub phenotype: PhenotypeSignature,
}

/// Thresholds for the analytical clustering heuristic.
///
/// Two profiles are considered compatible only if every criterion passes:
/// gene count delta, genome length delta, histogram hash Hamming distance, cell
/// size delta, energy delta and behavior flag Hamming distance. Defaults are
/// tuning heuristics, not biological truths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeciesThresholds {
    /// Maximum absolute gene count difference.
    pub max_gene_count_delta: u32,
    /// Maximum absolute genome length difference.
    pub max_genome_length_delta: u32,
    /// Maximum bit Hamming distance between instruction histogram hashes.
    pub max_instruction_hash_bit_delta: u32,
    /// Maximum absolute cell size difference.
    pub max_cell_size_delta: u32,
    /// Maximum absolute energy difference (Q16.16 raw magnitude).
    pub max_energy_delta: Fx,
    /// Maximum bit Hamming distance between behavior flag words.
    pub max_behavior_flag_bit_delta: u32,
}

impl Default for SpeciesThresholds {
    fn default() -> Self {
        Self {
            max_gene_count_delta: DEFAULT_MAX_GENE_COUNT_DELTA,
            max_genome_length_delta: DEFAULT_MAX_GENOME_LENGTH_DELTA,
            max_instruction_hash_bit_delta: DEFAULT_MAX_INSTRUCTION_HASH_BIT_DELTA,
            max_cell_size_delta: DEFAULT_MAX_CELL_SIZE_DELTA,
            max_energy_delta: DEFAULT_MAX_ENERGY_DELTA,
            max_behavior_flag_bit_delta: DEFAULT_MAX_BEHAVIOR_FLAG_BIT_DELTA,
        }
    }
}

impl SpeciesThresholds {
    /// Returns `true` when every distance criterion is within its threshold.
    pub fn compatible(&self, a: &SpeciesProfile, b: &SpeciesProfile) -> bool {
        let hash_delta = (a.genome.instruction_histogram_hash
            ^ b.genome.instruction_histogram_hash)
            .count_ones();
        let energy_delta = (i64::from(a.phenotype.energy.to_raw())
            - i64::from(b.phenotype.energy.to_raw()))
        .unsigned_abs();
        let max_energy_delta = u64::try_from(self.max_energy_delta.to_raw().max(0)).unwrap_or(0);
        let flag_delta = (a.phenotype.behavior_flags ^ b.phenotype.behavior_flags).count_ones();

        a.genome.gene_count.abs_diff(b.genome.gene_count) <= self.max_gene_count_delta
            && a.genome.genome_length.abs_diff(b.genome.genome_length)
                <= self.max_genome_length_delta
            && hash_delta <= self.max_instruction_hash_bit_delta
            && a.phenotype.cell_size.abs_diff(b.phenotype.cell_size) <= self.max_cell_size_delta
            && energy_delta <= max_energy_delta
            && flag_delta <= self.max_behavior_flag_bit_delta
    }
}

/// One deterministic analytical cluster.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeciesCluster {
    /// Stable representative: the smallest genome identifier in the cluster.
    pub representative_genome_id: GenomeId,
    /// Representative genome sketch.
    pub representative_sketch: GenomeSketch,
    /// Representative aggregated phenotype.
    pub representative_phenotype: PhenotypeSignature,
    /// Member genome identifiers in ascending order.
    pub member_genome_ids: Vec<GenomeId>,
    /// Total number of cell observations belonging to member genomes.
    pub cell_count: u32,
}

/// Result of analytical clustering with deterministic ordering.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpeciesClustering {
    /// Clusters sorted by ascending representative genome identifier.
    pub clusters: Vec<SpeciesCluster>,
    /// Mapping from every observed genome to its cluster representative.
    pub genome_to_representative: BTreeMap<GenomeId, GenomeId>,
}

impl SpeciesClustering {
    /// Number of clusters.
    pub fn cluster_count(&self) -> usize {
        self.clusters.len()
    }

    /// Returns the stable representative genome ID assigned to `genome_id`.
    pub fn representative_of(&self, genome_id: GenomeId) -> Option<GenomeId> {
        self.genome_to_representative.get(&genome_id).copied()
    }

    /// Looks up a cluster by its representative genome ID.
    pub fn find_cluster(&self, representative_genome_id: GenomeId) -> Option<&SpeciesCluster> {
        self.clusters
            .binary_search_by_key(&representative_genome_id, |cluster| {
                cluster.representative_genome_id
            })
            .ok()
            .map(|index| &self.clusters[index])
    }
}

/// Runs deterministic threshold clustering over cell observations.
///
/// Observations are aggregated per genome independently of input order:
/// * the lexicographically smallest genome sketch is used (consistent genomes
///   should share one sketch);
/// * cell size is the maximum observed size;
/// * energy is the median cell energy;
/// * behavior flags are combined with bitwise OR;
/// * cell count is the number of observations for the genome.
///
/// Genomes are then visited in ascending genome ID order and assigned to the
/// first compatible existing cluster (whose representative is its smallest
/// genome ID); otherwise they start a new cluster. The result is independent of
/// input order and is a heuristic, non-transitive approximation only.
pub fn cluster_species(
    observations: &[SpeciesObservation],
    thresholds: &SpeciesThresholds,
) -> SpeciesClustering {
    let mut by_genome: BTreeMap<GenomeId, Vec<&SpeciesObservation>> = BTreeMap::new();
    for observation in observations {
        by_genome
            .entry(observation.genome_id)
            .or_default()
            .push(observation);
    }

    let mut profiles: Vec<(GenomeId, SpeciesProfile, usize)> = Vec::with_capacity(by_genome.len());
    for (genome_id, group) in by_genome {
        let sketch = group
            .iter()
            .map(|observation| observation.genome)
            .min()
            .expect("group is non-empty");
        let mut cell_size = 0u32;
        let mut behavior_flags = 0u32;
        let mut energies: Vec<Fx> = Vec::with_capacity(group.len());
        for observation in &group {
            cell_size = cell_size.max(observation.phenotype.cell_size);
            behavior_flags |= observation.phenotype.behavior_flags;
            energies.push(observation.phenotype.energy);
        }
        let energy = median_fx_values(&energies).unwrap_or(Fx::ZERO);
        let profile = SpeciesProfile {
            genome: sketch,
            phenotype: PhenotypeSignature {
                cell_size,
                energy,
                behavior_flags,
            },
        };
        profiles.push((genome_id, profile, group.len()));
    }

    struct PendingCluster {
        representative_genome_id: GenomeId,
        profile: SpeciesProfile,
        member_genome_ids: Vec<GenomeId>,
        cell_count: usize,
    }

    let mut pending: Vec<PendingCluster> = Vec::new();
    let mut genome_to_representative: BTreeMap<GenomeId, GenomeId> = BTreeMap::new();

    for (genome_id, profile, cell_count) in profiles {
        let mut assigned = None;
        for cluster in &mut pending {
            if thresholds.compatible(&cluster.profile, &profile) {
                cluster.member_genome_ids.push(genome_id);
                cluster.cell_count = cluster.cell_count.saturating_add(cell_count);
                assigned = Some(cluster.representative_genome_id);
                break;
            }
        }
        match assigned {
            Some(representative) => {
                genome_to_representative.insert(genome_id, representative);
            }
            None => {
                genome_to_representative.insert(genome_id, genome_id);
                pending.push(PendingCluster {
                    representative_genome_id: genome_id,
                    profile,
                    member_genome_ids: vec![genome_id],
                    cell_count,
                });
            }
        }
    }

    let mut clusters: Vec<SpeciesCluster> = pending
        .into_iter()
        .map(|cluster| SpeciesCluster {
            representative_genome_id: cluster.representative_genome_id,
            representative_sketch: cluster.profile.genome,
            representative_phenotype: cluster.profile.phenotype,
            member_genome_ids: cluster.member_genome_ids,
            cell_count: u32::try_from(cluster.cell_count).unwrap_or(u32::MAX),
        })
        .collect();
    clusters.sort_by_key(|cluster| cluster.representative_genome_id);

    SpeciesClustering {
        clusters,
        genome_to_representative,
    }
}

#[cfg(test)]
#[path = "../tests/unit/species.rs"]
mod tests;

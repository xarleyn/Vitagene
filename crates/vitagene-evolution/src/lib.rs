//! Vitagene evolution subsystem.
//!
//! This is the minimal deterministic reproduction/mutation helper for the
//! headless vertical slice. It owns no state: the parent genome lives in the
//! caller's [`GenomeStore`], mutation randomness comes from an explicit
//! [`Pcg32`] stream owned by the simulation, and a mutated child is interned
//! back into the same content-addressed store.
//!
//! Full mutation profiles, copy-fidelity / mutator locus (VGEN v2), HGT,
//! crossover selection and speciation live in later stages.
#![forbid(unsafe_code)]

use vitagene_core::{GenomeId, Pcg32};
use vitagene_genome::store::{GenomeStore, StoreError};
use vitagene_genome::{FnRng, MutationKind};
use vitagene_lineage::MutationKind as LineageMutationKind;

/// Denominator for [`OffspringConfig::mutation_rate_ppm`] (parts per million).
pub const MUTATION_RATE_SCALE: u32 = 1_000_000;

/// Deterministic reproduction configuration.
///
/// Defaults disable mutation so the first-division lifecycle test inherits the
/// parent genome verbatim. When mutation is enabled, one probability draw and
/// (on success) one mutation-kind draw are taken from the supplied mutation
/// stream; with mutation disabled the stream is not advanced at all.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OffspringConfig {
    /// Master switch for mutation during reproduction.
    pub mutation_enabled: bool,
    /// Mutation probability per division in parts per million (`0..=1_000_000`).
    /// A value of `0` never mutates; `1_000_000` always mutates.
    pub mutation_rate_ppm: u32,
}

impl OffspringConfig {
    /// No mutation (child inherits the exact parent genome).
    pub fn no_mutation() -> Self {
        Self::default()
    }

    /// Enables mutation with probability `rate_ppm / 1_000_000` per division.
    pub fn with_mutation(rate_ppm: u32) -> Self {
        Self {
            mutation_enabled: true,
            mutation_rate_ppm: rate_ppm,
        }
    }

    /// Validates the rate range.
    pub fn validate(&self) -> Result<(), EvolutionError> {
        if self.mutation_rate_ppm > MUTATION_RATE_SCALE {
            return Err(EvolutionError::InvalidMutationRate(self.mutation_rate_ppm));
        }
        Ok(())
    }
}

/// Result of reproducing a parent genome for one division.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OffspringGenome {
    /// Interned genome handle the daughter cell must reference.
    pub genome_id: GenomeId,
    /// True when the child genome differs from the parent genome.
    pub mutated: bool,
    /// Mutation kind applied to produce the child, or `None` for exact copies
    /// (or when a mutation attempt produced byte-identical canonical genome).
    pub mutation_kind: Option<MutationKind>,
}

/// Errors from [`reproduce_genome`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EvolutionError {
    /// Mutation rate exceeds the ppm scale.
    #[error("mutation rate {0} ppm exceeds {MUTATION_RATE_SCALE}")]
    InvalidMutationRate(u32),
    /// Parent genome handle is not present in the store.
    #[error("parent genome {0} is not in the store")]
    UnknownParentGenome(GenomeId),
    /// Interning the mutated child failed.
    #[error(transparent)]
    GenomeStore(#[from] StoreError),
}

/// Produces the daughter genome for one division.
///
/// * Mutation disabled or rate `0`: returns the parent handle unchanged and
///   does not advance `rng`.
/// * Otherwise draws `rng.next_bounded_u32(MUTATION_RATE_SCALE)`; if the draw
///   is below `mutation_rate_ppm`, picks a random [`MutationKind`] from
///   `MutationKind::ALL`, applies `Genome::mutate` using further draws from
///   `rng`, and interns the result via [`GenomeStore::intern_genome`].
///
/// The function is deterministic for a given store contents, parent handle,
/// configuration and RNG state. The parent genome is never modified.
pub fn reproduce_genome(
    store: &mut GenomeStore,
    parent_id: GenomeId,
    config: &OffspringConfig,
    rng: &mut Pcg32,
) -> Result<OffspringGenome, EvolutionError> {
    config.validate()?;
    if !store.contains(parent_id) {
        return Err(EvolutionError::UnknownParentGenome(parent_id));
    }
    if !config.mutation_enabled || config.mutation_rate_ppm == 0 {
        return Ok(OffspringGenome {
            genome_id: parent_id,
            mutated: false,
            mutation_kind: None,
        });
    }
    let roll = if config.mutation_rate_ppm >= MUTATION_RATE_SCALE {
        // Always mutate without consuming a probability draw.
        0
    } else {
        rng.next_bounded_u32(MUTATION_RATE_SCALE)
    };
    if roll >= config.mutation_rate_ppm {
        return Ok(OffspringGenome {
            genome_id: parent_id,
            mutated: false,
            mutation_kind: None,
        });
    }

    let parent = store
        .get(parent_id)
        .ok_or(EvolutionError::UnknownParentGenome(parent_id))?
        .clone();
    let kind_index = rng.next_bounded_u32(MutationKind::ALL.len() as u32) as usize;
    let kind = MutationKind::ALL[kind_index];
    let child = {
        let mut adapter = FnRng(|| rng.next_u64());
        parent.mutate(kind, &mut adapter)
    };
    let child_id = store.intern_genome(&child)?;
    let mutated = child_id != parent_id;
    Ok(OffspringGenome {
        genome_id: child_id,
        mutated,
        mutation_kind: mutated.then_some(kind),
    })
}

/// Maps a genome-level mutation kind to the lineage DAG vocabulary.
///
/// `vitagene-genome` has a single `Duplication` kind covering gene or segment
/// duplication; lineage distinguishes them, and the conservative mapping is
/// [`LineageMutationKind::DuplicationSegment`].
pub const fn lineage_mutation_kind(kind: MutationKind) -> LineageMutationKind {
    match kind {
        MutationKind::Point => LineageMutationKind::Point,
        MutationKind::Substitution => LineageMutationKind::Substitution,
        MutationKind::Insertion => LineageMutationKind::Insertion,
        MutationKind::Deletion => LineageMutationKind::Deletion,
        MutationKind::Duplication => LineageMutationKind::DuplicationSegment,
        MutationKind::Inversion => LineageMutationKind::Inversion,
        MutationKind::Translocation => LineageMutationKind::Translocation,
        MutationKind::Regulatory => LineageMutationKind::Regulatory,
        MutationKind::GenomeDuplication => LineageMutationKind::GenomeDuplication,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vitagene_genome::assemble;

    fn store_with_parent() -> (GenomeStore, GenomeId) {
        let genome =
            assemble("GENE Metabolize\n    CONVERT 1, 0, 1\n    SYNTHESIZE 2, 1\n    HALT\nEND\n")
                .unwrap();
        let mut store = GenomeStore::new();
        let id = store.intern_genome(&genome).unwrap();
        (store, id)
    }

    #[test]
    fn default_disables_mutation_and_keeps_parent_bytes() {
        let (mut store, parent) = store_with_parent();
        let before = store.get_bytes(parent).unwrap().to_vec();
        let mut rng = Pcg32::new(7, 3);
        let rng_before = rng;
        let result =
            reproduce_genome(&mut store, parent, &OffspringConfig::default(), &mut rng).unwrap();
        assert_eq!(result.genome_id, parent);
        assert!(!result.mutated);
        assert_eq!(result.mutation_kind, None);
        assert_eq!(rng, rng_before, "disabled mutation must not advance stream");
        assert_eq!(store.len(), 1);
        assert_eq!(store.get_bytes(parent).unwrap(), before.as_slice());
    }

    #[test]
    fn always_mutating_rate_interns_new_valid_genome() {
        let (mut store, parent) = store_with_parent();
        let parent_bytes = store.get_bytes(parent).unwrap().to_vec();
        let mut rng = Pcg32::new(42, 11);
        let config = OffspringConfig::with_mutation(MUTATION_RATE_SCALE);
        let result = reproduce_genome(&mut store, parent, &config, &mut rng).unwrap();
        assert!(result.mutated);
        assert_ne!(result.genome_id, parent);
        assert!(result.mutation_kind.is_some());
        assert_eq!(store.len(), 2);
        assert_eq!(store.get_bytes(parent).unwrap(), parent_bytes.as_slice());
        assert!(store.get(result.genome_id).is_some());
        // Original parent unchanged, child canonical bytes interned.
        assert_eq!(
            store.get_digest(result.genome_id),
            Some(vitagene_genome::store::digest_bytes(
                store.get_bytes(result.genome_id).unwrap()
            ))
        );
    }

    #[test]
    fn reproduction_is_deterministic_for_same_rng_stream() {
        let (mut store_a, parent_a) = store_with_parent();
        let (mut store_b, parent_b) = store_with_parent();
        let config = OffspringConfig::with_mutation(500_000);
        let mut rng_a = Pcg32::new(99, 5);
        let mut rng_b = Pcg32::new(99, 5);
        for _ in 0..32 {
            let a = reproduce_genome(&mut store_a, parent_a, &config, &mut rng_a).unwrap();
            let b = reproduce_genome(&mut store_b, parent_b, &config, &mut rng_b).unwrap();
            assert_eq!(a, b);
        }
        assert_eq!(rng_a, rng_b);
        assert_eq!(store_a.len(), store_b.len());
        let bytes_a: Vec<Vec<u8>> = store_a
            .iter_bytes()
            .map(|(_, bytes)| bytes.to_vec())
            .collect();
        let bytes_b: Vec<Vec<u8>> = store_b
            .iter_bytes()
            .map(|(_, bytes)| bytes.to_vec())
            .collect();
        assert_eq!(bytes_a, bytes_b);
    }

    #[test]
    fn invalid_inputs_are_typed_errors() {
        let (mut store, parent) = store_with_parent();
        let mut rng = Pcg32::new(1, 1);
        let bad = OffspringConfig::with_mutation(MUTATION_RATE_SCALE + 1);
        assert_eq!(
            reproduce_genome(&mut store, parent, &bad, &mut rng),
            Err(EvolutionError::InvalidMutationRate(MUTATION_RATE_SCALE + 1))
        );
        let missing = GenomeId(999);
        assert_eq!(
            reproduce_genome(
                &mut store,
                missing,
                &OffspringConfig::no_mutation(),
                &mut rng
            ),
            Err(EvolutionError::UnknownParentGenome(missing))
        );
    }

    #[test]
    fn lineage_mapping_covers_every_kind() {
        assert_eq!(
            lineage_mutation_kind(MutationKind::Point),
            LineageMutationKind::Point
        );
        assert_eq!(
            lineage_mutation_kind(MutationKind::Duplication),
            LineageMutationKind::DuplicationSegment
        );
        assert_eq!(
            lineage_mutation_kind(MutationKind::GenomeDuplication),
            LineageMutationKind::GenomeDuplication
        );
        for kind in MutationKind::ALL {
            let mapped = lineage_mutation_kind(kind);
            assert!(!mapped.is_origin());
        }
    }
}

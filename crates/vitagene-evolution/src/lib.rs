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
#[path = "../tests/unit/lib.rs"]
mod tests;

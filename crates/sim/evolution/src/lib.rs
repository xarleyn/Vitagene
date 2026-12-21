//! Vitagene evolution subsystem.
//!
//! This crate owns the deterministic reproduction/mutation helper for the
//! headless simulation and the VGEN v2 mutator-locus semantics:
//!
//! * the mutation probability comes from [`OffspringConfig::mutation_rate_ppm`]
//!   scaled by the parent genome's copy fidelity (`MutatorLocus::fidelity_q16`);
//! * the mutation spectrum (nine unary [`MutationKind`] weights plus a
//!   weighted crossover hook) comes from the parent genome's mutator locus;
//! * higher copy fidelity reduces the mutation frequency and reports a
//!   measurable extra division cost (`OffspringGenome::fidelity_cost_raw`);
//! * all draws come from the caller-owned stateful [`Pcg32`] mutation stream
//!   (`STREAM_MUTATION`), which is part of the scheduler state hash, snapshot,
//!   checkpoint and replay contract.
//!
//! The legacy VGEN v1 default locus is uniform weights `[1; 9]`, zero
//! crossover weight and zero fidelity, so legacy reproduction draws and
//! results remain byte-identical.
#![forbid(unsafe_code)]

use vitagene_core::{GenomeId, Pcg32};
use vitagene_genome::store::{GenomeStore, StoreError};
use vitagene_genome::{FnRng, Kin1Cassette, MutationChoice, MutationKind};
use vitagene_lineage::MutationKind as LineageMutationKind;

/// Denominator for [`OffspringConfig::mutation_rate_ppm`] (parts per million).
pub const MUTATION_RATE_SCALE: u32 = 1_000_000;

/// Default probability (in parts per million, `0.5%`) that a successful
/// vertical mutation event retargets a `KIN1`-bearing parent to one kin locus.
pub const DEFAULT_KIN_MUTATION_PROBABILITY_PPM: u32 = 5_000;

/// Default extra division cost per `1.0` copy fidelity, in raw Q16.16 energy
/// (`32u`, half of the default `64u` physical division cost). Tuned so that
/// maximum proofreading has a clear but non-prohibitive cost; configurable via
/// [`OffspringConfig::fidelity_cost_per_full_raw`].
pub const DEFAULT_FIDELITY_COST_PER_FULL_RAW: i32 = 32 * 256;

/// Deterministic reproduction configuration.
///
/// Defaults disable mutation so the first-division lifecycle test inherits the
/// parent genome verbatim. When mutation is enabled, one probability draw and
/// (on success) one mutation-choice draw are taken from the supplied mutation
/// stream; with mutation disabled or an effective (fidelity-scaled) rate of
/// zero the stream is not advanced at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OffspringConfig {
    /// Master switch for mutation during reproduction.
    pub mutation_enabled: bool,
    /// Base mutation probability per division in parts per million
    /// (`0..=1_000_000`). Copy fidelity from the parent genome scales this
    /// probability by `(1 - fidelity)`.
    pub mutation_rate_ppm: u32,
    /// Extra raw energy/heat charged per division per `1.0` genome copy
    /// fidelity (`fidelity_q16 == 65_536`); non-negative.
    pub fidelity_cost_per_full_raw: i32,
    /// Probability in parts per million (`0..=1_000_000`) that a successful
    /// mutation event retargets a parent carrying a valid `KIN1` cassette to
    /// one kin-locus mutation instead of the sampled unary mutation.
    pub kin_mutation_probability_ppm: u32,
}

impl Default for OffspringConfig {
    fn default() -> Self {
        Self {
            mutation_enabled: false,
            mutation_rate_ppm: 0,
            fidelity_cost_per_full_raw: DEFAULT_FIDELITY_COST_PER_FULL_RAW,
            kin_mutation_probability_ppm: DEFAULT_KIN_MUTATION_PROBABILITY_PPM,
        }
    }
}

impl OffspringConfig {
    /// No mutation (child inherits the exact parent genome).
    pub fn no_mutation() -> Self {
        Self::default()
    }

    /// Enables mutation with base probability `rate_ppm / 1_000_000` per
    /// division before genome copy-fidelity scaling.
    pub fn with_mutation(rate_ppm: u32) -> Self {
        Self {
            mutation_enabled: true,
            mutation_rate_ppm: rate_ppm,
            fidelity_cost_per_full_raw: DEFAULT_FIDELITY_COST_PER_FULL_RAW,
            kin_mutation_probability_ppm: DEFAULT_KIN_MUTATION_PROBABILITY_PPM,
        }
    }

    /// Sets the `KIN1` retarget probability in parts per million.
    pub const fn with_kin_mutation_probability_ppm(mut self, ppm: u32) -> Self {
        self.kin_mutation_probability_ppm = ppm;
        self
    }

    /// Validates the rate ranges and non-negative fidelity cost.
    pub fn validate(&self) -> Result<(), EvolutionError> {
        if self.mutation_rate_ppm > MUTATION_RATE_SCALE {
            return Err(EvolutionError::InvalidMutationRate(self.mutation_rate_ppm));
        }
        if self.kin_mutation_probability_ppm > MUTATION_RATE_SCALE {
            return Err(EvolutionError::InvalidKinMutationProbability(
                self.kin_mutation_probability_ppm,
            ));
        }
        if self.fidelity_cost_per_full_raw < 0 {
            return Err(EvolutionError::InvalidFidelityCost(
                self.fidelity_cost_per_full_raw,
            ));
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
    /// Unary mutation kind applied to produce the child, or `None` for exact
    /// copies, byte-identical mutation attempts, or crossover events.
    pub mutation_kind: Option<MutationKind>,
    /// True when the child was produced by the weighted crossover hook.
    pub crossover_used: bool,
    /// Extra division energy/heat owed by the parent for genome copy fidelity
    /// (`0` for every legacy VGEN v1 genome).
    pub fidelity_cost_raw: i64,
}

impl OffspringGenome {
    /// Lineage vocabulary kind for this offspring, when the genome mutated.
    pub fn lineage_kind(&self) -> Option<LineageMutationKind> {
        if self.crossover_used {
            Some(LineageMutationKind::Crossover)
        } else {
            self.mutation_kind.map(lineage_mutation_kind)
        }
    }
}

/// Errors from [`reproduce_genome`] and [`reproduce_genome_with_crossover`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EvolutionError {
    /// Mutation rate exceeds the ppm scale.
    #[error("mutation rate {0} ppm exceeds {MUTATION_RATE_SCALE}")]
    InvalidMutationRate(u32),
    /// Kin mutation probability exceeds the ppm scale.
    #[error("kin mutation probability {0} ppm exceeds {MUTATION_RATE_SCALE}")]
    InvalidKinMutationProbability(u32),
    /// Fidelity cost coefficient is negative.
    #[error("fidelity cost per full copy {0} raw is negative")]
    InvalidFidelityCost(i32),
    /// Parent genome handle is not present in the store.
    #[error("parent genome {0} is not in the store")]
    UnknownParentGenome(GenomeId),
    /// Crossover donor genome handle is not present in the store.
    #[error("crossover donor genome {0} is not in the store")]
    UnknownDonorGenome(GenomeId),
    /// The genome's mutator locus has no selectable mutation weight.
    #[error("mutator locus has an empty mutation spectrum")]
    EmptyMutationSpectrum,
    /// Interning the mutated child failed.
    #[error(transparent)]
    GenomeStore(#[from] StoreError),
}

/// Produces the daughter genome for one division using the parent genome's
/// mutator locus spectrum (nine unary kinds; crossover hook excluded).
///
/// * Mutation disabled, base rate `0`, or fidelity-scaled rate `0`: returns
///   the parent handle unchanged and does not advance `rng`.
/// * Otherwise draws `rng.next_bounded_u32(MUTATION_RATE_SCALE)`; if the draw
///   is below the fidelity-scaled rate, draws one
///   `rng.next_bounded_u32(unary_weight)` and maps it through the parent
///   locus weights, applies `Genome::mutate` using further draws from `rng`,
///   and interns the result via [`GenomeStore::intern_genome`].
///
/// For the legacy VGEN v1 default locus this is exactly the previous uniform
/// behavior (`next_bounded_u32(9)` and `MutationKind::ALL` order).
///
/// The function is deterministic for a given store contents, parent handle,
/// configuration and RNG state. The parent genome is never modified.
pub fn reproduce_genome(
    store: &mut GenomeStore,
    parent_id: GenomeId,
    config: &OffspringConfig,
    rng: &mut Pcg32,
) -> Result<OffspringGenome, EvolutionError> {
    reproduce_inner(store, parent_id, None, config, rng)
}

/// Produces the daughter genome for one division including the genome-encoded
/// crossover hook.
///
/// Identical to [`reproduce_genome`] except that the parent locus's
/// `crossover_weight` joins the selection draw; selecting it calls
/// `Genome::mutate_crossover(parent, donor, rng)`. The child inherits the
/// primary (`parent`) genome's mutator locus. Determinism and RNG stream usage
/// follow the same rules as [`reproduce_genome`].
pub fn reproduce_genome_with_crossover(
    store: &mut GenomeStore,
    parent_id: GenomeId,
    donor_id: GenomeId,
    config: &OffspringConfig,
    rng: &mut Pcg32,
) -> Result<OffspringGenome, EvolutionError> {
    reproduce_inner(store, parent_id, Some(donor_id), config, rng)
}

/// Deterministically recombines two parent genomes with the VIT-111 crossover
/// primitive (the same `Genome::mutate_crossover` operation used by
/// [`reproduce_genome_with_crossover`]) using the caller-owned stateful
/// mutation stream.
///
/// Unlike the weighted division hook this is an obligate crossover: no
/// probability roll or mutation-spectrum draw is consumed. Only the
/// crossover split/noncoding draws come from `rng`. The returned genome is not
/// interned; the caller validates and commits it atomically. Neither parent is
/// modified.
pub fn recombine_genomes_with_crossover(
    parent: &vitagene_genome::Genome,
    donor: &vitagene_genome::Genome,
    rng: &mut Pcg32,
) -> vitagene_genome::Genome {
    let mut adapter = FnRng(|| rng.next_u64());
    parent.mutate_crossover(donor, &mut adapter)
}

fn reproduce_inner(
    store: &mut GenomeStore,
    parent_id: GenomeId,
    donor_id: Option<GenomeId>,
    config: &OffspringConfig,
    rng: &mut Pcg32,
) -> Result<OffspringGenome, EvolutionError> {
    config.validate()?;
    let parent = store
        .get(parent_id)
        .ok_or(EvolutionError::UnknownParentGenome(parent_id))?
        .clone();
    if let Some(donor) = donor_id
        && !store.contains(donor)
    {
        return Err(EvolutionError::UnknownDonorGenome(donor));
    }
    let locus = parent.effective_mutator_locus();
    let fidelity_cost_raw = locus.fidelity_cost_raw(i64::from(config.fidelity_cost_per_full_raw));
    if !config.mutation_enabled || config.mutation_rate_ppm == 0 {
        return Ok(OffspringGenome {
            genome_id: parent_id,
            mutated: false,
            mutation_kind: None,
            crossover_used: false,
            fidelity_cost_raw,
        });
    }
    let effective_rate = locus.effective_mutation_rate_ppm(config.mutation_rate_ppm);
    if effective_rate == 0 {
        return Ok(OffspringGenome {
            genome_id: parent_id,
            mutated: false,
            mutation_kind: None,
            crossover_used: false,
            fidelity_cost_raw,
        });
    }
    let roll = if effective_rate >= MUTATION_RATE_SCALE {
        // Always mutate without consuming a probability draw (legacy behavior
        // for base rate 1_000_000 with zero fidelity).
        0
    } else {
        rng.next_bounded_u32(MUTATION_RATE_SCALE)
    };
    if roll >= effective_rate {
        return Ok(OffspringGenome {
            genome_id: parent_id,
            mutated: false,
            mutation_kind: None,
            crossover_used: false,
            fidelity_cost_raw,
        });
    }

    let include_crossover = donor_id.is_some();
    let total = locus.total_weight(include_crossover);
    let draw = rng.next_bounded_u32(total);
    let choice = locus
        .choice_for_draw(draw, include_crossover)
        .ok_or(EvolutionError::EmptyMutationSpectrum)?;
    let mut applied_kind = None;
    let child = match choice {
        MutationChoice::Kind(kind) => {
            let kin_hit = kin_retarget_hit(&parent, config.kin_mutation_probability_ppm, rng);
            let mut adapter = FnRng(|| rng.next_u64());
            if kin_hit {
                // A retargeted locus event is recorded with the existing Point
                // lineage vocabulary; genes stay untouched.
                applied_kind = Some(MutationKind::Point);
                parent.mutate_kin1_locus(&mut adapter)
            } else {
                applied_kind = Some(kind);
                parent.mutate(kind, &mut adapter)
            }
        }
        MutationChoice::Crossover => {
            let donor = donor_id
                .and_then(|id| store.get(id))
                .ok_or(EvolutionError::UnknownDonorGenome(GenomeId(0)))?
                .clone();
            recombine_genomes_with_crossover(&parent, &donor, rng)
        }
    };
    let child_id = store.intern_genome(&child)?;
    let mutated = child_id != parent_id;
    let mutation_kind = match (mutated, applied_kind) {
        (true, Some(kind)) => Some(kind),
        _ => None,
    };
    let crossover_used = mutated && choice == MutationChoice::Crossover;
    Ok(OffspringGenome {
        genome_id: child_id,
        mutated,
        mutation_kind,
        crossover_used,
        fidelity_cost_raw,
    })
}

/// Returns `true` when a successful unary mutation event should retarget a
/// parent carrying a valid `KIN1` cassette to one kin-locus mutation.
///
/// Genomes without `KIN1` and a probability of zero return `false` without
/// consuming RNG, preserving legacy reproduction streams and results.
fn kin_retarget_hit(parent: &vitagene_genome::Genome, ppm: u32, rng: &mut Pcg32) -> bool {
    if ppm == 0 || Kin1Cassette::decode(parent).is_none() {
        return false;
    }
    if ppm >= MUTATION_RATE_SCALE {
        true
    } else {
        rng.next_bounded_u32(MUTATION_RATE_SCALE) < ppm
    }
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

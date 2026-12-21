//! VGEN v2 genome-encoded mutator locus, mutation spectrum and copy fidelity.
//!
//! A [`MutatorLocus`] encodes four heritable facts in canonical binary genome
//! bytes (VGEN format version 2):
//!
//! * `fidelity_q16`: proofreading/copy fidelity in Q16.16 (`0..=65_536`).
//!   Higher fidelity multiplies the base mutation probability by
//!   `(65_536 - fidelity_q16) / 65_536` and adds an energy/heat cost per
//!   division through [`MutatorLocus::fidelity_cost_raw`].
//! * `weights`: relative weights for the nine unary [`MutationKind`] variants
//!   in [`MutationKind::ALL`] order.
//! * `crossover_weight`: relative weight of the crossover hook when a donor
//!   genome is supplied by the caller.
//!
//! The default locus (fidelity `0`, uniform weights `[1; 9]`, crossover weight
//! `0`) is also the implicit VGEN v1 behavior. VGEN v1 bytes therefore keep
//! their exact legacy canonical encoding and hashes; VGEN v2 bytes are used
//! when a genome carries an explicit locus (including an explicitly migrated
//! default locus).

use std::fmt;

use crate::isa::Q16_ONE;
use crate::mutate::{MutationKind, MutationRng};

/// Number of unary mutation kinds in [`MutationKind::ALL`].
pub const MUTATION_KIND_COUNT: usize = 9;

/// Q16.16 scale for [`MutatorLocus::fidelity_q16`] (`1.0` = `65_536`).
pub const FIDELITY_SCALE: u32 = Q16_ONE as u32;

/// Canonical magic tag for the VGEN v2 mutator locus block (`"MUT1"`).
pub const LOCUS_BLOCK_MAGIC: [u8; 4] = *b"MUT1";

/// Canonical version of the mutator locus block payload.
pub const LOCUS_BLOCK_VERSION: u16 = 1;

/// Default relative weight for every unary mutation kind (uniform spectrum).
pub const DEFAULT_MUTATION_WEIGHT: u16 = 1;

/// Default crossover-hook weight (disabled unless configured by the locus).
pub const DEFAULT_CROSSOVER_WEIGHT: u16 = 0;

/// Default copy fidelity (`0.0` = legacy baseline mutation rate, zero cost).
pub const DEFAULT_FIDELITY_Q16: u32 = 0;

/// Errors produced by [`MutatorLocus::validate`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MutatorLocusError {
    /// Fidelity lies outside Q16.16 `[0, 1]`.
    #[error("mutator fidelity {0} is out of Q16.16 range [0, {FIDELITY_SCALE}]")]
    FidelityOutOfRange(u32),
    /// All nine unary mutation weights are zero.
    #[error("mutator locus must allocate positive weight to at least one unary mutation kind")]
    ZeroUnaryWeight,
    /// Sum of weights overflowed the 32-bit draw space.
    #[error("mutator locus total weight overflows u32")]
    WeightOverflow,
}

/// One outcome of weighted mutator-locus selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MutationChoice {
    /// A unary mutation kind from [`MutationKind::ALL`].
    Kind(MutationKind),
    /// Binary crossover with a supplied donor genome.
    Crossover,
}

/// Heritable mutation apparatus encoded by a VGEN v2 genome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MutatorLocus {
    /// Copy fidelity in Q16.16 (`0` = no proofreading, `FIDELITY_SCALE` = perfect).
    pub fidelity_q16: u32,
    /// Relative weights for the nine unary [`MutationKind`] variants in
    /// [`MutationKind::ALL`] order.
    pub weights: [u16; MUTATION_KIND_COUNT],
    /// Relative weight of the crossover hook when a donor is available.
    pub crossover_weight: u16,
}

impl Default for MutatorLocus {
    fn default() -> Self {
        Self {
            fidelity_q16: DEFAULT_FIDELITY_Q16,
            weights: [DEFAULT_MUTATION_WEIGHT; MUTATION_KIND_COUNT],
            crossover_weight: DEFAULT_CROSSOVER_WEIGHT,
        }
    }
}

impl MutatorLocus {
    /// Create the uniform default locus with the given copy fidelity.
    pub const fn uniform(fidelity_q16: u32) -> Self {
        Self {
            fidelity_q16,
            weights: [DEFAULT_MUTATION_WEIGHT; MUTATION_KIND_COUNT],
            crossover_weight: DEFAULT_CROSSOVER_WEIGHT,
        }
    }

    /// Create a locus from explicit weights and crossover hook weight.
    pub const fn weighted(
        fidelity_q16: u32,
        weights: [u16; MUTATION_KIND_COUNT],
        crossover_weight: u16,
    ) -> Self {
        Self {
            fidelity_q16,
            weights,
            crossover_weight,
        }
    }

    /// True when this is the implicit legacy default locus.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Validate fidelity range and positive unary spectrum.
    pub fn validate(&self) -> Result<(), MutatorLocusError> {
        if self.fidelity_q16 > FIDELITY_SCALE {
            return Err(MutatorLocusError::FidelityOutOfRange(self.fidelity_q16));
        }
        let unary = self.unary_weight();
        if unary == 0 {
            return Err(MutatorLocusError::ZeroUnaryWeight);
        }
        let total = unary
            .checked_add(u32::from(self.crossover_weight))
            .ok_or(MutatorLocusError::WeightOverflow)?;
        if total == 0 || total == u32::MAX {
            return Err(MutatorLocusError::WeightOverflow);
        }
        Ok(())
    }

    /// Sanitize an invalid locus into a valid one (clamp fidelity, replace an
    /// all-zero spectrum with the uniform default).
    pub fn sanitized(&self) -> Self {
        let mut out = *self;
        if out.fidelity_q16 > FIDELITY_SCALE {
            out.fidelity_q16 = FIDELITY_SCALE;
        }
        if out.unary_weight() == 0 {
            out.weights = [DEFAULT_MUTATION_WEIGHT; MUTATION_KIND_COUNT];
        }
        out
    }

    /// Sum of the nine unary weights.
    pub fn unary_weight(&self) -> u32 {
        self.weights.iter().map(|&w| u32::from(w)).sum()
    }

    /// Total selection weight; includes [`Self::crossover_weight`] only when
    /// a donor genome is available (`include_crossover`).
    pub fn total_weight(&self, include_crossover: bool) -> u32 {
        let base = self.unary_weight();
        if include_crossover {
            base.saturating_add(u32::from(self.crossover_weight))
        } else {
            base
        }
    }

    /// Map a zero-based weight-space draw into the corresponding choice.
    ///
    /// Unary kinds occupy `[0, unary_weight)` in [`MutationKind::ALL`] order;
    /// the crossover hook occupies `[unary_weight, total_weight(true))`.
    /// Returns `None` only when `draw` is outside the requested space.
    pub fn choice_for_draw(&self, draw: u32, include_crossover: bool) -> Option<MutationChoice> {
        let total = self.total_weight(include_crossover);
        if draw >= total {
            return None;
        }
        let mut cursor = draw;
        for (index, &weight) in self.weights.iter().enumerate() {
            let weight = u32::from(weight);
            if cursor < weight {
                return MutationKind::from_index(index).map(MutationChoice::Kind);
            }
            cursor -= weight;
        }
        if include_crossover && cursor < u32::from(self.crossover_weight) {
            Some(MutationChoice::Crossover)
        } else {
            None
        }
    }

    /// Sample a choice using `rng.below(total)`.
    ///
    /// Callers that use a particular simulation RNG must preserve their own
    /// stream contract; [`vitagene-evolution`] draws one unbiased
    /// `Pcg32::next_bounded_u32(total)` per event instead of calling this
    /// helper, and maps the draw with [`Self::choice_for_draw`].
    pub fn select(
        &self,
        rng: &mut impl MutationRng,
        include_crossover: bool,
    ) -> Option<MutationChoice> {
        let total = self.total_weight(include_crossover);
        if total == 0 {
            return None;
        }
        let draw = rng.below(total as usize) as u32;
        self.choice_for_draw(draw, include_crossover)
    }

    /// Effective mutation probability in ppm after applying copy fidelity.
    ///
    /// `effective = floor(base_ppm * (FIDELITY_SCALE - fidelity) / FIDELITY_SCALE)`.
    /// Higher fidelity is monotone non-increasing and `fidelity = 1.0` yields
    /// exactly zero mutation probability.
    pub fn effective_mutation_rate_ppm(&self, base_rate_ppm: u32) -> u32 {
        let kept = u64::from(FIDELITY_SCALE - self.fidelity_q16.min(FIDELITY_SCALE));
        let rate = u64::from(base_rate_ppm) * kept / u64::from(FIDELITY_SCALE);
        u32::try_from(rate).unwrap_or(u32::MAX)
    }

    /// Extra division energy/heat cost for this locus at
    /// `cost_per_full_raw` per `1.0` fidelity, rounded up so any positive
    /// fidelity has a measurable positive cost.
    pub fn fidelity_cost_raw(&self, cost_per_full_raw: i64) -> i64 {
        let cost = i128::from(cost_per_full_raw.max(0));
        let fidelity = i128::from(self.fidelity_q16.min(FIDELITY_SCALE));
        let scale = i128::from(FIDELITY_SCALE);
        let numerator = cost * fidelity;
        let rounded_up = if numerator == 0 {
            0
        } else {
            (numerator + scale - 1) / scale
        };
        i64::try_from(rounded_up).unwrap_or(i64::MAX)
    }
}

impl fmt::Display for MutatorLocus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "fidelity={}/{} weights={:?} crossover={}",
            self.fidelity_q16, FIDELITY_SCALE, self.weights, self.crossover_weight
        )
    }
}

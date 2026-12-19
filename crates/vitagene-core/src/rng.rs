//! Deterministic pseudo-random number generators for simulation streams.
//!
//! The generator is PCG32 (`pcg32-xsh-rr-64-32`, version 1) with explicit,
//! snapshot-friendly state (`state: u64`, `inc: u64`). There is no global RNG
//! and no dependency on external crates or OS entropy.
//!
//! Streams are derived deterministically from `(seed, tick, cell_id,
//! stream_id)` via [`Pcg32::from_parts`], using the SplitMix64 finalizer. Both
//! the PCG state and stream derivation are versioned by
//! [`Pcg32::ALGORITHM`] / [`Pcg32::VERSION`]; changing them requires a version
//! bump and snapshot compatibility handling.

const PCG32_MULTIPLIER: u64 = 6364136223846793005;
const SPLITMIX_GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;

const SEED_SALT: u64 = 0xA076_1D64_78BD_642F;
const TICK_SALT: u64 = 0xE703_7ED1_A0B4_28DB;
const CELL_SALT: u64 = 0x8EBC_6AF0_9C88_C6E3;
const STREAM_SALT: u64 = 0x5899_65CC_7537_4CC3;

/// SplitMix64 finalizer (bijective 64-bit avalanche mixer).
///
/// This is the mixing step used for seed derivation and deterministic hashing.
pub const fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Deterministic PCG32 generator (XSH-RR output, 64-bit state, 32-bit output).
///
/// Cloning copies the full generator state, so two clones produce the same
/// sequence. Use [`Pcg32::from_parts`] to derive a stream for one logical
/// source; never share a single stream implicitly across independent systems.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Pcg32 {
    state: u64,
    inc: u64,
}

impl Pcg32 {
    /// Identifier of the PRNG algorithm used by this crate.
    pub const ALGORITHM: &'static str = "pcg32-xsh-rr-64-32";
    /// Version of the algorithm and stream-derivation scheme.
    pub const VERSION: u32 = 1;

    /// Creates a generator from a seed and a stream selector.
    ///
    /// This follows the reference PCG32 seeding procedure. The stream selector
    /// is expanded to an odd increment.
    pub fn new(seed: u64, stream: u64) -> Self {
        let inc = (stream << 1) | 1;
        let mut state = 0u64;
        state = state.wrapping_mul(PCG32_MULTIPLIER).wrapping_add(inc);
        state = state.wrapping_add(seed);
        state = state.wrapping_mul(PCG32_MULTIPLIER).wrapping_add(inc);
        Self { state, inc }
    }

    /// Derives an independent stream from explicit simulation coordinates:
    /// `seed`, base `tick`, cell ID, and a 32-bit subsystem `stream_id`.
    ///
    /// All four inputs are mixed with SplitMix64 and affect both the PCG seed
    /// and the PCG stream increment. The derivation is deterministic and
    /// platform-independent.
    pub fn from_parts(seed: u64, tick: u64, cell_id: u64, stream_id: u32) -> Self {
        let a = mix64(seed ^ SEED_SALT);
        let b = mix64(tick.wrapping_mul(SPLITMIX_GAMMA) ^ TICK_SALT);
        let c = mix64(cell_id ^ CELL_SALT);
        let d = mix64((stream_id as u64) ^ STREAM_SALT);
        let stream = mix64(a ^ b.rotate_left(17) ^ c.rotate_left(31) ^ d.rotate_left(47));
        let derived_seed =
            mix64(stream ^ a.rotate_left(23) ^ b.rotate_left(41) ^ c.rotate_left(11) ^ d);
        Self::new(derived_seed, stream)
    }

    /// Restores a generator from snapshot state.
    ///
    /// Returns `None` if `inc` is even, because PCG requires an odd increment.
    pub const fn from_state(state: u64, inc: u64) -> Option<Self> {
        if inc & 1 == 1 {
            Some(Self { state, inc })
        } else {
            None
        }
    }

    /// Current internal state (for snapshots/debugging).
    pub const fn state(self) -> u64 {
        self.state
    }

    /// Current stream increment (always odd; for snapshots/debugging).
    pub const fn increment(self) -> u64 {
        self.inc
    }

    /// Advances the generator and returns the next 32-bit output.
    pub fn next_u32(&mut self) -> u32 {
        let old_state = self.state;
        self.state = old_state
            .wrapping_mul(PCG32_MULTIPLIER)
            .wrapping_add(self.inc);
        let xorshifted = (((old_state >> 18) ^ old_state) >> 27) as u32;
        let rotation = (old_state >> 59) as u32;
        xorshifted.rotate_right(rotation)
    }

    /// Advances the generator twice and returns a 64-bit output
    /// (`high << 32 | low`, high word drawn first).
    pub fn next_u64(&mut self) -> u64 {
        let high = self.next_u32() as u64;
        let low = self.next_u32() as u64;
        (high << 32) | low
    }

    /// Returns a uniformly distributed `u32` in `[0, bound)`.
    ///
    /// A bound of zero returns zero without advancing the generator. Uses
    /// rejection sampling (unbiased, deterministic).
    pub fn next_bounded_u32(&mut self, bound: u32) -> u32 {
        if bound == 0 {
            return 0;
        }
        let threshold = bound.wrapping_neg() % bound;
        loop {
            let value = self.next_u32();
            if value >= threshold {
                return value % bound;
            }
        }
    }

    /// Returns a uniformly distributed `u64` in `[0, bound)`.
    ///
    /// A bound of zero returns zero without advancing the generator. Uses
    /// rejection sampling over two 32-bit draws (unbiased, deterministic).
    pub fn next_bounded_u64(&mut self, bound: u64) -> u64 {
        if bound == 0 {
            return 0;
        }
        let threshold = bound.wrapping_neg() % bound;
        loop {
            let value = self.next_u64();
            if value >= threshold {
                return value % bound;
            }
        }
    }

    /// Returns a uniformly distributed `u64` in `[start, end_exclusive)`.
    ///
    /// If `end_exclusive <= start`, returns `start` without advancing.
    pub fn next_range_u64(&mut self, start: u64, end_exclusive: u64) -> u64 {
        if end_exclusive <= start {
            return start;
        }
        start + self.next_bounded_u64(end_exclusive - start)
    }

    /// Returns a uniformly distributed index in `[0, bound)`.
    pub fn next_index(&mut self, bound: usize) -> usize {
        if bound == 0 {
            0
        } else {
            self.next_bounded_u64(bound as u64) as usize
        }
    }

    /// Returns a fair boolean (top bit of the next 32-bit output).
    pub fn next_bool(&mut self) -> bool {
        self.next_u32() >> 31 != 0
    }
}

#[cfg(test)]
#[path = "../tests/unit/rng.rs"]
mod tests;

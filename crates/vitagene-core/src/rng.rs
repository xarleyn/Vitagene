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
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn from_parts_is_deterministic() {
        let mut a = Pcg32::from_parts(42, 100, 7, 3);
        let mut b = Pcg32::from_parts(42, 100, 7, 3);
        for _ in 0..64 {
            assert_eq!(a.next_u32(), b.next_u32());
        }
        assert_eq!(a, b);
    }

    #[test]
    fn each_part_changes_the_stream() {
        let base = Pcg32::from_parts(1, 2, 3, 4);
        let variants = [
            Pcg32::from_parts(2, 2, 3, 4),
            Pcg32::from_parts(1, 3, 3, 4),
            Pcg32::from_parts(1, 2, 4, 4),
            Pcg32::from_parts(1, 2, 3, 5),
        ];
        let mut base_rng = base;
        let base_words: Vec<u32> = (0..4).map(|_| base_rng.next_u32()).collect();
        for mut variant in variants {
            let words: Vec<u32> = (0..4).map(|_| variant.next_u32()).collect();
            assert_ne!(words, base_words);
        }
    }

    #[test]
    fn same_seed_different_streams_differ() {
        let mut a = Pcg32::new(1234, 0);
        let mut b = Pcg32::new(1234, 1);
        let a_words: Vec<u32> = (0..8).map(|_| a.next_u32()).collect();
        let b_words: Vec<u32> = (0..8).map(|_| b.next_u32()).collect();
        assert_ne!(a_words, b_words);
    }

    #[test]
    fn state_snapshot_roundtrip() {
        let mut rng = Pcg32::from_parts(9, 8, 7, 6);
        for _ in 0..5 {
            rng.next_u32();
        }
        let restored = Pcg32::from_state(rng.state(), rng.increment()).expect("odd increment");
        assert_eq!(rng, restored);
        assert_eq!(Pcg32::from_state(0, 2), None);

        let mut copy = restored;
        for _ in 0..32 {
            assert_eq!(rng.next_u64(), copy.next_u64());
        }
    }

    #[test]
    fn next_u64_is_two_u32_draws() {
        let mut a = Pcg32::new(7, 9);
        let mut b = Pcg32::new(7, 9);
        for _ in 0..8 {
            let high = b.next_u32() as u64;
            let low = b.next_u32() as u64;
            assert_eq!(a.next_u64(), (high << 32) | low);
        }
    }

    #[test]
    fn bounded_ranges_respect_bounds() {
        let mut rng = Pcg32::new(5, 11);
        assert_eq!(rng.next_bounded_u32(0), 0);
        assert_eq!(rng.next_bounded_u64(0), 0);
        assert_eq!(rng.next_index(0), 0);
        assert_eq!(rng.next_range_u64(10, 10), 10);
        assert_eq!(rng.next_range_u64(10, 5), 10);
        for _ in 0..1000 {
            assert!(rng.next_bounded_u32(7) < 7);
            assert!(rng.next_bounded_u64(1_000_000) < 1_000_000);
            assert!((10..20).contains(&rng.next_range_u64(10, 20)));
            assert!(rng.next_index(13) < 13);
        }
    }

    #[test]
    fn bounded_u32_matches_modulo_for_power_of_two() {
        let mut a = Pcg32::new(99, 3);
        let mut b = Pcg32::new(99, 3);
        for _ in 0..32 {
            assert_eq!(a.next_bounded_u32(16), b.next_u32() % 16);
        }
    }

    #[test]
    fn mix64_is_stable() {
        assert_eq!(mix64(0), 0);
        assert_eq!(mix64(1), 0x5692_161D_100B_05E5);
        assert_eq!(mix64(2), 0xDBD2_3897_3A2B_148A);
    }

    #[test]
    fn golden_pcg32_sequence() {
        // Locks the v1 algorithm and seeding to the reference PCG32 output.
        let mut rng = Pcg32::new(42, 0);
        let expected = [
            0x21B7_56EE,
            0xC15E_F750,
            0x9548_A9BD,
            0x35DB_428D,
            0xF007_1649,
            0xA243_807F,
            0xB4C5_BDD2,
            0x103C_A9D2,
        ];
        for word in expected {
            assert_eq!(rng.next_u32(), word);
        }
    }

    #[test]
    fn golden_from_parts_sequence() {
        // Locks the v1 stream derivation from (seed, tick, cell_id, stream_id).
        let mut rng = Pcg32::from_parts(42, 100, 7, 3);
        let expected = [0x0AC6_0BD7, 0x2FC1_FEA9, 0xFE68_7FCB, 0xE132_C06E];
        for word in expected {
            assert_eq!(rng.next_u32(), word);
        }
    }

    proptest! {
        #[test]
        fn from_parts_reproducible(seed: u64, tick: u64, cell_id: u64, stream_id: u32) {
            let mut a = Pcg32::from_parts(seed, tick, cell_id, stream_id);
            let mut b = Pcg32::from_parts(seed, tick, cell_id, stream_id);
            for _ in 0..8 {
                prop_assert_eq!(a.next_u64(), b.next_u64());
            }
        }

        #[test]
        fn stream_ids_are_independent(seed: u64, tick: u64, cell_id: u64, stream_id: u32) {
            let other = stream_id.wrapping_add(1);
            prop_assume!(other != stream_id);
            let mut a = Pcg32::from_parts(seed, tick, cell_id, stream_id);
            let mut b = Pcg32::from_parts(seed, tick, cell_id, other);
            let a_words: Vec<u64> = (0..4).map(|_| a.next_u64()).collect();
            let b_words: Vec<u64> = (0..4).map(|_| b.next_u64()).collect();
            prop_assert_ne!(a_words, b_words);
        }

        #[test]
        fn bounded_u32_in_range(bound in 1u32..=100_000) {
            let mut rng = Pcg32::from_parts(1, 2, 3, 4);
            for _ in 0..16 {
                prop_assert!(rng.next_bounded_u32(bound) < bound);
            }
        }

        #[test]
        fn bounded_u64_in_range(bound in 1u64..=1_000_000_000_000) {
            let mut rng = Pcg32::from_parts(1, 2, 3, 4);
            for _ in 0..16 {
                prop_assert!(rng.next_bounded_u64(bound) < bound);
            }
        }
    }
}

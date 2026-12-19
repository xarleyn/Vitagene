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

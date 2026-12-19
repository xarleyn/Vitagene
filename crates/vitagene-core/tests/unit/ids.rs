use super::*;

#[test]
fn tick_default_is_zero_and_ordering_is_numeric() {
    assert_eq!(Tick::default(), Tick(0));
    assert_eq!(Tick::ZERO, Tick::new(0));
    assert!(Tick(1) > Tick(0));
    assert!(Tick(10) < Tick::new(11));
}

#[test]
fn tick_helpers() {
    assert_eq!(Tick(u64::MAX).wrapping_next(), Tick(0));
    assert_eq!(Tick(u64::MAX).checked_next(), None);
    assert_eq!(Tick(5).checked_next(), Some(Tick(6)));
    assert_eq!(Tick(u64::MAX).saturating_next(), Tick(u64::MAX));
    assert!(Tick(0).is_multiple_of(3));
    assert!(!Tick(1).is_multiple_of(3));
    assert!(!Tick(1).is_multiple_of(0));
}

#[test]
fn tick_schedule_matches_default_frequencies() {
    // Tick 0 is the fully materialized initial state: nothing is due.
    for (rate, base) in [
        (0, 60),
        (1, 60),
        (10, 60),
        (20, 60),
        (30, 60),
        (60, 60),
        (120, 60),
        (0, 0),
    ] {
        assert!(
            !Tick(0).is_due(rate, base),
            "tick 0 must not be due for {rate}/{base} Hz"
        );
    }

    // 20 Hz environment runs every 3rd 60 Hz tick starting at tick 3.
    for t in 1..120u64 {
        assert_eq!(Tick(t).is_due(20, 60), t % 3 == 0);
        assert_eq!(Tick(t).is_due(30, 60), t % 2 == 0);
        assert!(Tick(t).is_due(60, 60));
        assert_eq!(Tick(t).is_due(10, 60), t % 6 == 0);
        assert_eq!(Tick(t).is_due(1, 60), t % 60 == 0);
        assert!(!Tick(t).is_due(0, 60));
    }
    assert!(Tick(1).is_due(120, 60));
    assert!(Tick(1).is_due(60, 60));
    assert!(!Tick(1).is_due(30, 60));
    assert!(Tick(2).is_due(30, 60));
    assert!(Tick(3).is_due(20, 60));
    assert!(!Tick(2).is_due(20, 60));
}

#[test]
fn tick_schedule_counts_all_rates_without_accumulating_phase_error() {
    for rate in 1..=60 {
        let mut count = 0;
        for tick in 1..=180 {
            count += u64::from(Tick(tick).is_due(rate, 60));
            assert_eq!(count, tick * u64::from(rate) / 60);
        }
    }
    for tick in (u64::MAX - 60)..=u64::MAX {
        assert_eq!(Tick(tick).is_due(29, 60), Tick(tick - 60).is_due(29, 60));
    }
}

#[test]
fn ids_are_ordered_and_distinct_types() {
    assert!(CellId(1) < CellId(2));
    assert_eq!(CellId::new(7).raw(), 7);
    assert_eq!(GenomeId(3).to_string(), "3");
    assert_eq!(OrganismId(4).to_string(), "4");
    assert_eq!(BondId(5).to_string(), "5");
    assert_eq!(ChunkPos::new(-1, 2).to_string(), "(-1, 2)");
    assert_eq!(ChunkPos::default(), ChunkPos { x: 0, y: 0 });
}

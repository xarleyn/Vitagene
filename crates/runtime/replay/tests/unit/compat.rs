use super::*;

fn hash(byte: u8) -> [u8; 32] {
    [byte; 32]
}

#[test]
fn default_cadence_checks_every_1000_ticks() {
    let cadence = HashCheckCadence::default();
    assert_eq!(cadence.interval_ticks(), 1000);
    assert!(!cadence.is_due(Tick(0)));
    assert!(!cadence.is_due(Tick(1)));
    assert!(!cadence.is_due(Tick(999)));
    assert!(cadence.is_due(Tick(1000)));
    assert!(!cadence.is_due(Tick(1001)));
    assert!(cadence.is_due(Tick(2000)));

    let custom = HashCheckCadence::new(60).unwrap();
    assert_eq!(custom.interval_ticks(), 60);
    assert!(custom.is_due(Tick(60)));
    assert!(!custom.is_due(Tick(59)));
    assert_eq!(
        HashCheckCadence::new(0),
        Err(ReplayError::InvalidHashInterval)
    );
}

#[test]
fn compatibility_match_mismatch_and_snapshot_only() {
    let expected = ReplayCompatibility::reference_cpu("build-1", hash(1), 1);
    assert_eq!(
        expected.determinism_profile,
        DeterminismProfile::ReferenceCpu
    );
    assert!(!expected.is_snapshot_only());
    let report = expected.compare(&expected);
    assert_eq!(report.mode, ReplayMode::ExactReplay);
    assert!(report.mismatches.is_empty());
    assert!(report.is_compatible());
    assert!(report.can_exact_replay());
    assert!(!report.is_snapshot_only());
    assert!(expected.is_compatible_with(&expected));

    let actual = ReplayCompatibility {
        engine_build_id: "build-2".into(),
        ruleset_hash: hash(2),
        isa_version: 2,
        determinism_profile: DeterminismProfile::SnapshotOnly,
    };
    let report = expected.compare(&actual);
    assert_eq!(report.mode, ReplayMode::Incompatible);
    assert!(!report.is_compatible());
    assert!(!report.can_exact_replay());
    assert_eq!(report.mismatches.len(), 4);
    assert_eq!(
        report.mismatches[0].field(),
        CompatibilityField::EngineBuildId
    );
    assert_eq!(
        report.mismatches[1].field(),
        CompatibilityField::RulesetHash
    );
    assert_eq!(report.mismatches[2].field(), CompatibilityField::IsaVersion);
    assert_eq!(
        report.mismatches[3].field(),
        CompatibilityField::DeterminismProfile
    );
    assert_eq!(
        report.mismatches[0],
        CompatibilityMismatch::EngineBuildId {
            expected: "build-1".into(),
            actual: "build-2".into()
        }
    );
    assert!(!expected.is_compatible_with(&actual));

    // Matching metadata but snapshot-only profile -> snapshot-only mode.
    let snapshot = ReplayCompatibility {
        determinism_profile: DeterminismProfile::SnapshotOnly,
        ..expected.clone()
    };
    assert!(snapshot.is_snapshot_only());
    let report = snapshot.compare(&snapshot);
    assert_eq!(report.mode, ReplayMode::SnapshotOnly);
    assert!(report.is_compatible());
    assert!(!report.can_exact_replay());
    assert!(report.is_snapshot_only());
    assert!(report.mismatches.is_empty());

    // Different determinism profiles are a metadata mismatch.
    let report = expected.compare(&snapshot);
    assert_eq!(report.mode, ReplayMode::Incompatible);
    assert_eq!(report.mismatches.len(), 1);
    assert_eq!(
        report.mismatches[0].field(),
        CompatibilityField::DeterminismProfile
    );
    assert_eq!(
        DeterminismProfile::ReferenceCpu.to_string(),
        "reference_cpu"
    );
    assert!(!DeterminismProfile::SnapshotOnly.is_bit_exact());
    assert!(DeterminismProfile::VerifiedParallel.is_bit_exact());

    // Persisted legacy profile string and aliases parse; unknown values fail.
    assert_eq!(
        DeterminismProfile::parse("cpu-reference-q16.16").unwrap(),
        DeterminismProfile::ReferenceCpu
    );
    assert_eq!(
        DeterminismProfile::parse("verified-parallel").unwrap(),
        DeterminismProfile::VerifiedParallel
    );
    assert_eq!(
        DeterminismProfile::parse("snapshot_only").unwrap(),
        DeterminismProfile::SnapshotOnly
    );
    assert!(matches!(
        DeterminismProfile::parse("mystery"),
        Err(ReplayError::UnknownDeterminismProfile { .. })
    ));
}

#[test]
fn state_hash_checks_compare_ticks_and_hashes() {
    let expected = StateHashCheck::new(Tick(1000), hash(7));
    assert!(expected.matches_hash(&hash(7)));
    assert!(!expected.matches_hash(&hash(8)));
    assert_eq!(expected.compare(&expected), StateHashComparison::Match);
    assert!(expected.compare(&expected).is_match());

    let hash_mismatch = StateHashCheck::new(Tick(1000), hash(8));
    assert_eq!(
        compare_state_hashes(&expected, &hash_mismatch),
        StateHashComparison::HashMismatch {
            tick: Tick(1000),
            expected: hash(7),
            actual: hash(8)
        }
    );
    let tick_mismatch = StateHashCheck::new(Tick(2000), hash(7));
    assert_eq!(
        expected.compare(&tick_mismatch),
        StateHashComparison::TickMismatch {
            expected_tick: Tick(1000),
            actual_tick: Tick(2000)
        }
    );
    assert!(!expected.compare(&tick_mismatch).is_match());
}

#[test]
fn find_first_divergence_reports_tick_and_hash_mismatch() {
    let expected = [
        StateHashCheck::new(Tick(1000), hash(1)),
        StateHashCheck::new(Tick(2000), hash(2)),
        StateHashCheck::new(Tick(3000), hash(3)),
    ];
    let actual = [
        StateHashCheck::new(Tick(1000), hash(1)),
        StateHashCheck::new(Tick(2000), hash(9)),
        StateHashCheck::new(Tick(3000), hash(3)),
    ];
    let divergence = find_first_divergence(&expected, &actual).expect("divergence");
    assert_eq!(divergence.tick, Tick(2000));
    assert_eq!(divergence.expected_hash, Some(hash(2)));
    assert_eq!(divergence.actual_hash, Some(hash(9)));
    assert!(divergence.is_hash_mismatch());
    assert_eq!(
        divergence.with_detail(2, Some(42), Some(7)),
        FirstDivergence {
            tick: Tick(2000),
            expected_hash: Some(hash(2)),
            actual_hash: Some(hash(9)),
            phase: Some(2),
            cell_id: Some(42),
            field_id: Some(7),
        }
    );

    assert_eq!(find_first_divergence(&expected, &expected), None);
    // Missing actual check is a divergence with expected hash only.
    let shorter = &actual[..1];
    let divergence = find_first_divergence(&expected, shorter).expect("missing check");
    assert_eq!(divergence.tick, Tick(2000));
    assert_eq!(divergence.expected_hash, Some(hash(2)));
    assert_eq!(divergence.actual_hash, None);
    assert!(!divergence.is_hash_mismatch());
    // Tick mismatch at the same index is reported.
    let shifted = [
        StateHashCheck::new(Tick(1000), hash(1)),
        StateHashCheck::new(Tick(2500), hash(2)),
    ];
    let divergence = find_first_divergence(&expected, &shifted).expect("tick mismatch");
    assert_eq!(divergence.tick, Tick(2000));
}

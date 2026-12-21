use super::*;
use crate::input::RECORD_HEADER_BYTES;

fn record(seq: u64, tick: u64, kind: ExternalInputKind, payload_len: usize) -> InputRecord {
    InputRecord::new(
        seq,
        Tick(tick),
        Phase::INTAKE,
        kind,
        vec![seq as u8; payload_len],
    )
}

#[test]
fn append_order_cursor_and_handle_queries() {
    let mut log = ReplayLog::with_default_limits();
    assert_eq!(log.limits(), SegmentLimits::default());
    assert_eq!(log.total_records(), 0);
    assert!(log.is_at_end());
    assert_eq!(log.peek_next(), None);
    assert_eq!(log.consume_next(), None);
    assert!(!log.advance_cursor());

    log.append(record(0, 0, ExternalInputKind::Command, 2))
        .unwrap();
    log.append(record(1, 5, ExternalInputKind::EnvironmentEdit, 0))
        .unwrap();
    // Same tick is allowed; seq remains strictly increasing.
    log.append(record(2, 5, ExternalInputKind::GenomeInject, 4))
        .unwrap();
    assert_eq!(log.total_records(), 3);
    assert_eq!(log.last_seq(), Some(2));
    assert_eq!(log.last_tick(), Some(Tick(5)));
    assert_eq!(log.next_seq(), 3);
    assert_eq!(log.sealed_segment_count(), 0);
    assert_eq!(log.active_records().len(), 3);

    let seqs: Vec<u64> = log.records().map(|r| r.seq).collect();
    assert_eq!(seqs, vec![0, 1, 2]);
    assert_eq!(log.record_at(1).map(|r| r.seq), Some(1));
    assert_eq!(log.record_at(3), None);

    assert_eq!(log.cursor(), 0);
    assert_eq!(log.remaining(), 3);
    assert_eq!(log.peek_next().map(|r| r.seq), Some(0));
    let first = log.consume_next().expect("first record");
    assert_eq!(first.seq, 0);
    assert_eq!(log.cursor(), 1);
    assert!(log.advance_cursor());
    assert_eq!(log.cursor(), 2);
    assert_eq!(log.peek_next().map(|r| r.seq), Some(2));
    assert!(log.advance_cursor());
    assert_eq!(log.cursor(), 3);
    assert!(log.is_at_end());
    assert!(!log.advance_cursor());
    assert_eq!(log.consume_next(), None);

    log.set_cursor(1).unwrap();
    assert_eq!(log.peek_next().map(|r| r.seq), Some(1));
    log.restore_cursor(0).unwrap();
    assert_eq!(log.peek_next().map(|r| r.seq), Some(0));
    assert_eq!(
        log.set_cursor(4),
        Err(ReplayError::InvalidCursor {
            position: 4,
            total: 3
        })
    );
    assert_eq!(log.cursor(), 0);
}

#[test]
fn rejects_sequence_gaps_and_missing_segments() {
    let mut log = ReplayLog::with_default_limits();
    log.append(record(0, 0, ExternalInputKind::Command, 1))
        .unwrap();
    // Sequence 0 -> 2 must fail (previous implementation skipped gaps).
    assert_eq!(
        log.append(record(2, 1, ExternalInputKind::Command, 1)),
        Err(ReplayError::SequenceGap {
            expected: 1,
            actual: 2
        })
    );
    assert_eq!(log.total_records(), 1);
    assert_eq!(log.last_seq(), Some(0));
    log.append(record(1, 1, ExternalInputKind::Command, 1))
        .unwrap();
    assert_eq!(
        log.append(record(3, 2, ExternalInputKind::Command, 1)),
        Err(ReplayError::SequenceGap {
            expected: 2,
            actual: 3
        })
    );
    assert_eq!(
        JournalSegment::from_records(
            0,
            vec![
                record(0, 0, ExternalInputKind::Command, 0),
                record(2, 1, ExternalInputKind::Command, 0),
            ],
        ),
        Err(ReplayError::SequenceGap {
            expected: 1,
            actual: 2
        })
    );

    // Restoring a snapshot with a gap is rejected too.
    let snapshot = ReplayLogSnapshot {
        limits: SegmentLimits::default(),
        sealed_segments: Vec::new(),
        active_records: vec![
            record(0, 0, ExternalInputKind::Command, 0),
            record(2, 1, ExternalInputKind::Command, 0),
        ],
        cursor: 0,
    };
    assert_eq!(
        ReplayLog::restore(&snapshot),
        Err(ReplayError::SequenceGap {
            expected: 1,
            actual: 2
        })
    );

    // Missing sealed segment indices are rejected explicitly.
    let segment0 =
        JournalSegment::from_records(0, vec![record(0, 0, ExternalInputKind::Command, 0)]).unwrap();
    let segment2 =
        JournalSegment::from_records(2, vec![record(1, 1, ExternalInputKind::Command, 0)]).unwrap();
    assert_eq!(
        ReplayLog::from_sealed_segments(SegmentLimits::default(), vec![segment0.clone(), segment2]),
        Err(ReplayError::InvalidSegmentOrder {
            expected: 1,
            actual: 2
        })
    );
    let segment1 =
        JournalSegment::from_records(1, vec![record(1, 1, ExternalInputKind::Command, 0)]).unwrap();
    assert!(
        ReplayLog::from_sealed_segments(SegmentLimits::default(), vec![segment0, segment1]).is_ok()
    );
}

#[test]
fn rejects_non_monotonic_sequences_and_regressed_ticks() {
    let mut log = ReplayLog::with_default_limits();
    log.append(record(5, 10, ExternalInputKind::Command, 1))
        .unwrap();
    assert_eq!(
        log.append(record(5, 11, ExternalInputKind::Command, 1)),
        Err(ReplayError::NonMonotonicSeq {
            previous: 5,
            next: 5
        })
    );
    assert_eq!(
        log.append(record(4, 11, ExternalInputKind::Command, 1)),
        Err(ReplayError::NonMonotonicSeq {
            previous: 5,
            next: 4
        })
    );
    assert_eq!(
        log.append(record(6, 9, ExternalInputKind::Command, 1)),
        Err(ReplayError::TickRegressed {
            previous: Tick(10),
            next: Tick(9)
        })
    );
    // Rejected records leave the log untouched.
    assert_eq!(log.total_records(), 1);
    assert_eq!(log.last_seq(), Some(5));
    assert_eq!(log.last_tick(), Some(Tick(10)));
    log.append(record(6, 10, ExternalInputKind::Command, 1))
        .unwrap();
    assert_eq!(log.total_records(), 2);

    // Segment construction validates monotonicity and non-empty records.
    assert_eq!(
        JournalSegment::from_records(0, Vec::new()),
        Err(ReplayError::EmptySegment)
    );
    assert_eq!(
        JournalSegment::from_records(
            0,
            vec![
                record(1, 1, ExternalInputKind::Command, 0),
                record(1, 2, ExternalInputKind::Command, 0),
            ],
        ),
        Err(ReplayError::NonMonotonicSeq {
            previous: 1,
            next: 1
        })
    );
    assert_eq!(
        JournalSegment::from_records(
            0,
            vec![
                record(1, 5, ExternalInputKind::Command, 0),
                record(2, 4, ExternalInputKind::Command, 0),
            ],
        ),
        Err(ReplayError::TickRegressed {
            previous: Tick(5),
            next: Tick(4)
        })
    );
}

#[test]
fn sealing_threshold_caps_and_export_import() {
    // Header is 32 bytes; payload 10 => 42 bytes per record.
    let record_size = RECORD_HEADER_BYTES + 10;
    let limits = SegmentLimits::new(64, 128).unwrap();
    assert_eq!(limits.target_bytes(), 64);
    assert_eq!(limits.max_bytes(), 128);
    assert!(SegmentLimits::new(0, 10).is_err());
    assert!(SegmentLimits::new(10, 0).is_err());
    assert!(SegmentLimits::new(20, 10).is_err());
    assert_eq!(RECOMMENDED_SEGMENT_TARGET_MIN_BYTES, 1024 * 1024);
    assert_eq!(RECOMMENDED_SEGMENT_TARGET_MAX_BYTES, 4 * 1024 * 1024);

    let mut log = ReplayLog::new(limits);
    log.append(record(0, 0, ExternalInputKind::Command, 10))
        .unwrap();
    assert_eq!(log.sealed_segment_count(), 0);
    assert_eq!(log.active_bytes(), record_size);
    // Second record would make 84 > target 64: seal first, then start new.
    log.append(record(1, 1, ExternalInputKind::Command, 10))
        .unwrap();
    assert_eq!(log.sealed_segment_count(), 1);
    assert_eq!(log.active_records().len(), 1);
    assert_eq!(log.sealed_segments()[0].index(), 0);
    assert_eq!(log.sealed_segments()[0].raw_bytes(), record_size);
    assert_eq!(log.sealed_segments()[0].len(), 1);
    assert_eq!(log.sealed_segments()[0].first_seq(), Some(0));
    assert_eq!(log.sealed_segments()[0].last_seq(), Some(0));
    assert_eq!(log.sealed_segments()[0].first_tick(), Some(Tick(0)));
    assert_eq!(log.sealed_segments()[0].last_tick(), Some(Tick(0)));
    assert!(!log.sealed_segments()[0].is_empty());

    // Third record seals the second active record.
    log.append(record(2, 2, ExternalInputKind::Command, 10))
        .unwrap();
    assert_eq!(log.sealed_segment_count(), 2);

    // Explicit seal assigns index 2; sealing twice is rejected.
    assert_eq!(log.seal_active_segment(), Ok(2));
    assert_eq!(log.sealed_segment_count(), 3);
    assert_eq!(log.active_records().len(), 0);
    assert_eq!(log.seal_active_segment(), Err(ReplayError::NoActiveSegment));

    // A small active record followed by a larger (<= max) record seals
    // before exceeding target and then immediately seals the oversized
    // segment because it is >= target.
    log.append(record(3, 3, ExternalInputKind::Command, 0))
        .unwrap();
    assert_eq!(log.active_bytes(), RECORD_HEADER_BYTES);
    log.append(record(4, 4, ExternalInputKind::Command, 40))
        .unwrap();
    assert_eq!(log.sealed_segment_count(), 5);
    assert_eq!(log.active_records().len(), 0);
    for segment in log.sealed_segments() {
        assert!(segment.raw_bytes() <= 128);
    }
    assert_eq!(log.sealed_segments()[3].raw_bytes(), RECORD_HEADER_BYTES);
    assert_eq!(log.sealed_segments()[4].raw_bytes(), 72);
    assert_eq!(log.total_records(), 5);

    // Record larger than hard cap is rejected.
    assert_eq!(
        log.append(record(5, 5, ExternalInputKind::Command, 100)),
        Err(ReplayError::RecordTooLarge {
            size: 132,
            max: 128
        })
    );
    assert_eq!(log.total_records(), 5);

    // Export/import sealed segments roundtrip.
    let exported = log.export_sealed_segments();
    assert_eq!(exported, log.sealed_segments());
    let exported_records = log.export_sealed_records();
    assert_eq!(exported_records.len(), 5);
    let imported = ReplayLog::from_sealed_segments(limits, exported.clone()).unwrap();
    assert_eq!(imported.sealed_segments(), exported.as_slice());
    assert_eq!(imported.active_records().len(), 0);
    assert_eq!(imported.total_records(), 5);
    assert_eq!(imported.last_seq(), Some(4));
    assert_eq!(imported.next_seq(), 5);
    assert_eq!(imported.export_all_records(), log.export_all_records());

    // Import rejects segments that exceed the configured cap or bad order.
    let small_limits = SegmentLimits::new(16, 16).unwrap();
    assert_eq!(
        ReplayLog::from_sealed_segments(small_limits, exported.clone()),
        Err(ReplayError::SegmentTooLarge {
            index: 0,
            size: 42,
            max: 16
        })
    );
    let mut bad_order = exported.clone();
    bad_order.swap(0, 1);
    assert_eq!(
        ReplayLog::from_sealed_segments(limits, bad_order),
        Err(ReplayError::InvalidSegmentOrder {
            expected: 0,
            actual: 1
        })
    );
    let mut duplicate_index = exported;
    duplicate_index[1] =
        JournalSegment::from_records(0, duplicate_index[1].records().to_vec()).unwrap();
    assert_eq!(
        ReplayLog::from_sealed_segments(limits, duplicate_index),
        Err(ReplayError::InvalidSegmentOrder {
            expected: 1,
            actual: 0
        })
    );
}

#[test]
fn snapshot_restore_preserves_cursor_metadata_and_continuation() {
    let limits = SegmentLimits::new(70, 140).unwrap();
    let mut log = ReplayLog::new(limits);
    log.append(InputRecord::new(
        10,
        Tick(0),
        Phase::INTAKE,
        ExternalInputKind::Command,
        vec![1; 10],
    ))
    .unwrap();
    log.append(InputRecord::new(
        11,
        Tick(2),
        Phase::PRE_TICK,
        ExternalInputKind::EnvironmentEdit,
        vec![2; 10],
    ))
    .unwrap();
    log.append(InputRecord::new(
        12,
        Tick(2),
        Phase::TICK,
        ExternalInputKind::Other(3),
        vec![3; 4],
    ))
    .unwrap();
    log.set_cursor(1).unwrap();
    assert!(log.sealed_segment_count() >= 1);

    let metadata_before = log.metadata();
    let snapshot = log.snapshot();
    assert_eq!(snapshot.cursor, 1);
    assert_eq!(snapshot.limits, limits);

    let mut restored = ReplayLog::restore(&snapshot).expect("snapshot valid");
    assert_eq!(restored, log);
    assert_eq!(restored.metadata(), metadata_before);
    assert_eq!(restored.cursor(), 1);
    assert_eq!(restored.peek_next().map(|r| r.seq), Some(11));
    assert_eq!(restored.total_records(), 3);
    assert_eq!(restored.sealed_segments(), log.sealed_segments());
    assert_eq!(restored.active_records(), log.active_records());

    // Appending after restore continues seq/tick and segment indices.
    restored
        .append(InputRecord::new(
            13,
            Tick(3),
            Phase::COMMIT_BARRIER,
            ExternalInputKind::GenomeInject,
            vec![],
        ))
        .unwrap();
    assert_eq!(restored.last_seq(), Some(13));
    assert_eq!(restored.last_tick(), Some(Tick(3)));
    assert_eq!(restored.cursor(), 1);
    let imported =
        ReplayLog::from_sealed_segments(restored.limits(), restored.export_sealed_segments())
            .unwrap();
    let expected_last_sealed = restored
        .sealed_segments()
        .last()
        .map(|segment| segment.last_seq())
        .unwrap_or(None);
    assert_eq!(imported.last_seq(), expected_last_sealed);

    // Invalid snapshots are rejected.
    let mut bad_cursor = snapshot.clone();
    bad_cursor.cursor = 99;
    assert_eq!(
        ReplayLog::restore(&bad_cursor),
        Err(ReplayError::InvalidCursor {
            position: 99,
            total: 3
        })
    );

    let mut bad_active_seq = snapshot.clone();
    bad_active_seq.sealed_segments = log.export_sealed_segments();
    bad_active_seq.active_records = vec![InputRecord::new(
        10,
        Tick(3),
        Phase::INTAKE,
        ExternalInputKind::Command,
        vec![],
    )];
    assert!(matches!(
        ReplayLog::restore(&bad_active_seq),
        Err(ReplayError::NonMonotonicSeq { .. })
    ));

    // Active records that should already have been sealed are invalid.
    let mut unsealed_at_threshold = snapshot.clone();
    unsealed_at_threshold.sealed_segments = Vec::new();
    unsealed_at_threshold.active_records = vec![InputRecord::new(
        1,
        Tick(0),
        Phase::INTAKE,
        ExternalInputKind::Command,
        vec![0; 40],
    )];
    assert_eq!(
        ReplayLog::restore(&unsealed_at_threshold),
        Err(ReplayError::InvalidSnapshot {
            reason: "active segment reached the seal threshold"
        })
    );

    // Sealed segment larger than snapshot limits is rejected.
    let mut too_large_limits = snapshot.clone();
    too_large_limits.limits = SegmentLimits::new(8, 8).unwrap();
    assert!(matches!(
        ReplayLog::restore(&too_large_limits),
        Err(ReplayError::SegmentTooLarge { .. })
    ));
}

#[test]
fn summary_is_deterministic_and_counts_kinds_and_phases() {
    let limits = SegmentLimits::new(70, 140).unwrap();
    let mut log = ReplayLog::new(limits);
    let records = [
        InputRecord::new(
            0,
            Tick(0),
            Phase::INTAKE,
            ExternalInputKind::Command,
            vec![1; 10],
        ),
        InputRecord::new(
            1,
            Tick(1),
            Phase::PRE_TICK,
            ExternalInputKind::EnvironmentEdit,
            vec![2; 10],
        ),
        InputRecord::new(
            2,
            Tick(1),
            Phase::PRE_TICK,
            ExternalInputKind::Command,
            vec![3; 2],
        ),
        InputRecord::new(
            3,
            Tick(4),
            Phase::COMMIT_BARRIER,
            ExternalInputKind::Other(7),
            vec![],
        ),
    ];
    for record in &records {
        log.append(record.clone()).unwrap();
    }
    log.set_cursor(2).unwrap();

    let summary = log.summary();
    assert_eq!(summary.total_records, 4);
    assert_eq!(summary.first_seq, Some(0));
    assert_eq!(summary.last_seq, Some(3));
    assert_eq!(summary.first_tick, Some(Tick(0)));
    assert_eq!(summary.last_tick, Some(Tick(4)));
    assert_eq!(summary.cursor, 2);
    assert_eq!(
        summary.counts_by_kind.get(&ExternalInputKind::Command),
        Some(&2)
    );
    assert_eq!(
        summary
            .counts_by_kind
            .get(&ExternalInputKind::EnvironmentEdit),
        Some(&1)
    );
    assert_eq!(
        summary.counts_by_kind.get(&ExternalInputKind::Other(7)),
        Some(&1)
    );
    assert_eq!(summary.counts_by_phase.get(&Phase::PRE_TICK), Some(&2));
    assert_eq!(summary.counts_by_phase.get(&Phase::INTAKE), Some(&1));
    assert_eq!(
        summary.counts_by_phase.get(&Phase::COMMIT_BARRIER),
        Some(&1)
    );

    let text = log.debug_summary();
    assert_eq!(text, summary.to_string());
    assert_eq!(text, log.summary().to_string());
    // Deterministic BTreeMap ordering inside the display string.
    assert!(text.contains("kinds=[command=2, environment_edit=1, other(7)=1]"));
    assert!(text.contains("phases=[phase(0)=1, phase(1)=2, phase(3)=1]"));

    // Empty log summary is deterministic too.
    let empty = ReplayLog::with_default_limits();
    let empty_summary = empty.summary();
    assert_eq!(empty_summary.total_records, 0);
    assert_eq!(empty_summary.first_seq, None);
    assert_eq!(empty_summary.counts_by_kind.len(), 0);
    assert_eq!(empty.debug_summary(), empty_summary.to_string());
}

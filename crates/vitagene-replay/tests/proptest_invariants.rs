//! Property invariants for the replay journal and decoders (VIT-100).

use proptest::prelude::*;
use vitagene_core::Tick;
use vitagene_replay::{
    ExternalInputKind, InputRecord, Phase, ReplayLog, SegmentLimits, export_replay_jsonl,
    import_replay_jsonl,
};

fn kind_from_code(code: u8, tag: u16) -> ExternalInputKind {
    match code % 5 {
        0 => ExternalInputKind::Command,
        1 => ExternalInputKind::EnvironmentEdit,
        2 => ExternalInputKind::ScenarioChange,
        3 => ExternalInputKind::GenomeInject,
        _ => ExternalInputKind::Other(tag),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn replay_log_append_restore_cursor_and_jsonl_invariants(
        records in prop::collection::vec(
            (0u64..=3, 0u8..=4, any::<u16>(), prop::collection::vec(any::<u8>(), 0..=24)),
            0..=24,
        ),
        target_bytes in 64usize..=128,
        max_extra in 0usize..=64,
        cursor_pick in any::<u64>(),
    ) {
        let max_bytes = target_bytes + max_extra;
        let limits = SegmentLimits::new(target_bytes, max_bytes).unwrap();
        let mut log = ReplayLog::new(limits);
        let mut tick = 0u64;
        let mut expected_seq = 0u64;
        for (delta, kind_code, tag, payload) in &records {
            tick = tick.saturating_add(*delta);
            let record = InputRecord::new(
                expected_seq,
                Tick(tick),
                Phase((kind_code.wrapping_add(*tag as u8)) % 4),
                kind_from_code(*kind_code, *tag),
                payload.clone(),
            );
            let before = log.total_records();
            log.append(record).unwrap();
            prop_assert_eq!(log.total_records(), before + 1);
            expected_seq += 1;
        }
        prop_assert_eq!(log.total_records(), records.len() as u64);
        prop_assert_eq!(log.next_seq(), expected_seq);
        let summary = log.summary();
        prop_assert_eq!(summary.total_records, records.len() as u64);
        prop_assert_eq!(summary.cursor, log.cursor());
        if records.is_empty() {
            prop_assert_eq!(summary.first_seq, None);
            prop_assert_eq!(summary.last_tick, None);
        } else {
            prop_assert_eq!(summary.first_seq, Some(0));
            prop_assert_eq!(summary.last_seq, Some(expected_seq - 1));
            prop_assert_eq!(summary.last_tick, Some(Tick(tick)));
        }
        // Sealed segments are indexed consecutively and records stay monotonic.
        let mut prev_seq: Option<u64> = None;
        let mut prev_tick: Option<Tick> = None;
        for (index, segment) in log.sealed_segments().iter().enumerate() {
            prop_assert_eq!(segment.index(), index as u64);
            prop_assert!(!segment.is_empty());
            prop_assert!(segment.raw_bytes() <= max_bytes);
            for record in segment.records() {
                if let Some(prev) = prev_seq {
                    prop_assert!(record.seq > prev);
                }
                if let Some(prev) = prev_tick {
                    prop_assert!(record.tick >= prev);
                }
                prev_seq = Some(record.seq);
                prev_tick = Some(record.tick);
            }
        }
        for record in log.active_records() {
            if let Some(prev) = prev_seq {
                prop_assert!(record.seq > prev);
            }
            if let Some(prev) = prev_tick {
                prop_assert!(record.tick >= prev);
            }
            prev_seq = Some(record.seq);
            prev_tick = Some(record.tick);
        }
        prop_assert_eq!(prev_seq, log.summary().last_seq);
        prop_assert_eq!(prev_tick, log.summary().last_tick);

        // Snapshot restore preserves full log, metadata and summary.
        let snapshot = log.snapshot();
        let restored = ReplayLog::restore(&snapshot).unwrap();
        prop_assert_eq!(&restored, &log);
        prop_assert_eq!(restored.summary(), log.summary());
        prop_assert_eq!(restored.metadata(), log.metadata());

        // Cursor movement roundtrip.
        let total = log.total_records();
        let position = cursor_pick % (total + 1);
        let mut moved = restored.clone();
        moved.set_cursor(position).unwrap();
        prop_assert_eq!(moved.cursor(), position);
        prop_assert_eq!(moved.remaining(), total - position);
        prop_assert_eq!(moved.is_at_end(), position == total);
        let moved_snapshot = moved.snapshot();
        let moved_restored = ReplayLog::restore(&moved_snapshot).unwrap();
        prop_assert_eq!(&moved_restored, &moved);
        prop_assert_eq!(moved_restored.cursor(), position);

        // Canonical JSONL roundtrip preserves segments, active records, cursor.
        let text = export_replay_jsonl(&moved).unwrap();
        let imported = import_replay_jsonl(&text).unwrap();
        prop_assert_eq!(&imported, &moved);
        prop_assert_eq!(&imported, &moved_restored);
        prop_assert_eq!(export_replay_jsonl(&imported).unwrap(), text);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn replay_rejects_non_monotonic_sequences_without_mutation(
        first_tick in 1u64..=100,
        same_tick in 0u64..=100,
    ) {
        let limits = SegmentLimits::new(128, 256).unwrap();
        let mut log = ReplayLog::new(limits);
        log.append(InputRecord::new(
            0,
            Tick(first_tick),
            Phase::INTAKE,
            ExternalInputKind::Command,
            vec![1],
        ))
        .unwrap();
        let before = log.clone();
        let duplicate_seq = InputRecord::new(
            0,
            Tick(first_tick),
            Phase::PRE_TICK,
            ExternalInputKind::Command,
            vec![],
        );
        prop_assert!(log.append(duplicate_seq).is_err());
        prop_assert_eq!(&log, &before);
        let earlier_tick = InputRecord::new(
            1,
            Tick(first_tick.saturating_sub(same_tick % (first_tick + 1)).min(first_tick - 1)),
            Phase::TICK,
            ExternalInputKind::EnvironmentEdit,
            vec![],
        );
        prop_assert!(log.append(earlier_tick).is_err());
        prop_assert_eq!(&log, &before);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn arbitrary_jsonl_text_never_panics(text in ".{0,256}") {
        let result = std::panic::catch_unwind(|| import_replay_jsonl(&text));
        prop_assert!(result.is_ok(), "import_replay_jsonl panicked on arbitrary text");
    }
}

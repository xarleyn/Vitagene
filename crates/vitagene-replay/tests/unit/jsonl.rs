use super::*;
use crate::compat::ReplayCompatibility;

fn sample_log() -> ReplayLog {
    let limits = SegmentLimits::new(70, 140).unwrap();
    let mut log = ReplayLog::new(limits);
    log.append(InputRecord::new(
        0,
        Tick(0),
        Phase::INTAKE,
        ExternalInputKind::Command,
        vec![1, 2],
    ))
    .unwrap();
    log.append(InputRecord::new(
        1,
        Tick(2),
        Phase::PRE_TICK,
        ExternalInputKind::EnvironmentEdit,
        vec![9; 20],
    ))
    .unwrap();
    log.append(InputRecord::new(
        2,
        Tick(2),
        Phase::TICK,
        ExternalInputKind::Other(7),
        vec![3; 4],
    ))
    .unwrap();
    log.set_cursor(1).unwrap();
    log
}

#[test]
fn jsonl_roundtrip_preserves_segments_active_cursor_and_records() {
    let log = sample_log();
    assert!(log.sealed_segment_count() >= 1);
    let text = export_replay_jsonl(&log).unwrap();
    assert!(text.ends_with('\n'));
    assert!(text.starts_with("{\"type\":\"header\",\"schema\":\"vitagene.replay-journal\""));
    let restored = import_replay_jsonl(&text).unwrap();
    assert_eq!(restored, log);
    assert_eq!(restored.cursor(), log.cursor());
    assert_eq!(restored.summary(), log.summary());
    // Canonical export is stable.
    assert_eq!(export_replay_jsonl(&restored).unwrap(), text);
}

#[test]
fn jsonl_roundtrips_optional_compatibility_metadata() {
    let compatibility = ReplayCompatibility::reference_cpu("vitagene-test/1", [0xab; 32], 1);
    let mut log = sample_log();
    log.set_compatibility(Some(compatibility.clone()));
    log.set_genesis_binding_v1(Some([0xcd; 32]));
    let text = export_replay_jsonl(&log).unwrap();
    assert!(text.contains("\"compatibility\":"));
    assert!(text.contains("\"engine_build_id\":\"vitagene-test/1\""));
    let restored = import_replay_jsonl(&text).unwrap();
    assert_eq!(restored.compatibility(), Some(&compatibility));
    assert_eq!(restored.genesis_binding_v1(), Some([0xcd; 32]));
    assert!(matches!(
        import_replay_jsonl(&text.replacen(&"cd".repeat(32), "cd", 1)),
        Err(ReplayJsonlError::Invalid(_))
    ));
    assert_eq!(export_replay_jsonl(&restored).unwrap(), text);

    // Legacy JSONL without compatibility metadata still imports.
    let legacy_log = sample_log();
    let legacy_text = export_replay_jsonl(&legacy_log).unwrap();
    assert!(!legacy_text.contains("\"compatibility\""));
    let legacy_restored = import_replay_jsonl(&legacy_text).unwrap();
    assert!(legacy_restored.compatibility().is_none());
    assert!(legacy_restored.genesis_binding_v1().is_none());

    let bad_profile = text.replace("reference_cpu", "mystery_profile");
    assert!(matches!(
        import_replay_jsonl(&bad_profile),
        Err(ReplayJsonlError::Invalid(_))
    ));
    let bad_hash = text.replacen("abababab", "zzzzzzzz", 1);
    assert!(matches!(
        import_replay_jsonl(&bad_hash),
        Err(ReplayJsonlError::Invalid(_))
    ));
}

#[test]
fn jsonl_rejects_sequence_gaps_and_missing_segment_indices() {
    let log = sample_log();
    let text = export_replay_jsonl(&log).unwrap();
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let seq1_index = lines
        .iter()
        .position(|line| line.contains("\"seq\":1"))
        .expect("sample log has seq 1");
    lines[seq1_index] = lines[seq1_index].replace("\"seq\":1", "\"seq\":2");
    let gapped = lines.join("\n") + "\n";
    assert!(matches!(
        import_replay_jsonl(&gapped),
        Err(ReplayJsonlError::Replay(ReplayError::SequenceGap {
            expected: 1,
            actual: 2
        }))
    ));

    let log = sample_log();
    let text = export_replay_jsonl(&log).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    // Re-label the second sealed segment as index 2, skipping index 1.
    let segment1_line = lines
        .iter()
        .position(|line| line.contains("\"segment\":1"))
        .expect("sample log has sealed segment 1");
    let relabeled = lines[segment1_line].replace("\"segment\":1", "\"segment\":2");
    lines[segment1_line] = &relabeled;
    let missing_segment = lines.join("\n") + "\n";
    assert!(matches!(
        import_replay_jsonl(&missing_segment),
        Err(ReplayJsonlError::Invalid(_))
    ));
}

#[test]
fn jsonl_rejects_bad_schema_counts_and_hex() {
    let log = sample_log();
    let text = export_replay_jsonl(&log).unwrap();
    assert!(import_replay_jsonl(&text.replace("vitagene.replay-journal", "other")).is_err());
    let lines: Vec<&str> = text.lines().collect();
    let missing_last = lines[..lines.len() - 1].join("\n") + "\n";
    assert!(import_replay_jsonl(&missing_last).is_err());
    let bad_hex = text.replacen("\"payload_hex\":\"0102\"", "\"payload_hex\":\"zz\"", 1);
    assert!(import_replay_jsonl(&bad_hex).is_err());
    assert!(import_replay_jsonl("").is_err());
}

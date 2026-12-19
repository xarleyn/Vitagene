
use super::*;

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

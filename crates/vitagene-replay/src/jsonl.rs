//! Canonical JSONL export/import of a replay journal.
//!
//! The format is line-oriented and deterministic:
//! - line 1: header with schema identifier, schema version, segment limits,
//!   record counts and cursor;
//! - following lines: one JSON object per journal record in append order,
//!   carrying `segment` (sealed segment index) or `null` for active records.
//!
//! Import validates the schema/version, hex payloads, segment ordering and
//! reconstructs an equivalent [`ReplayLog`] through [`ReplayLog::restore`].

use serde::{Deserialize, Serialize};

use crate::error::ReplayError;
use crate::input::{ExternalInputKind, InputRecord, Phase};
use crate::journal::{JournalSegment, ReplayLog, ReplayLogSnapshot, SegmentLimits};
use vitagene_core::Tick;

/// Schema identifier for canonical replay journal JSONL.
pub const REPLAY_JSONL_SCHEMA: &str = "vitagene.replay-journal";
/// Version of the replay JSONL schema.
pub const REPLAY_JSONL_SCHEMA_VERSION: u32 = 1;

/// Errors produced when parsing canonical replay JSONL.
#[derive(Debug, thiserror::Error)]
pub enum ReplayJsonlError {
    /// JSON serialization/deserialization failure.
    #[error("replay JSONL syntax error: {0}")]
    Json(#[from] serde_json::Error),
    /// Replay journal invariant or segment limit failure.
    #[error(transparent)]
    Replay(#[from] ReplayError),
    /// Structural/schema validation failure.
    #[error("invalid replay JSONL: {0}")]
    Invalid(String),
}

#[derive(Debug, Serialize, Deserialize)]
struct JsonlHeader {
    #[serde(rename = "type")]
    line_type: String,
    schema: String,
    schema_version: u32,
    target_bytes: usize,
    max_bytes: usize,
    cursor: u64,
    sealed_segments: u64,
    active_records: u64,
    total_records: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct JsonlRecord {
    #[serde(rename = "type")]
    line_type: String,
    segment: Option<u64>,
    seq: u64,
    tick: u64,
    phase: u8,
    kind: String,
    other_tag: Option<u16>,
    payload_hex: String,
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn hex_decode(text: &str) -> Result<Vec<u8>, ReplayJsonlError> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err(ReplayJsonlError::Invalid(
            "payload_hex has odd length".to_owned(),
        ));
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut index = 0;
    while index < bytes.len() {
        let hi = hex_nibble(bytes[index])?;
        let lo = hex_nibble(bytes[index + 1])?;
        out.push((hi << 4) | lo);
        index += 2;
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Result<u8, ReplayJsonlError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        other => Err(ReplayJsonlError::Invalid(format!(
            "invalid hex digit {:?}",
            other as char
        ))),
    }
}

fn kind_name(kind: ExternalInputKind) -> (&'static str, Option<u16>) {
    match kind {
        ExternalInputKind::Command => ("command", None),
        ExternalInputKind::EnvironmentEdit => ("environment_edit", None),
        ExternalInputKind::ScenarioChange => ("scenario_change", None),
        ExternalInputKind::GenomeInject => ("genome_inject", None),
        ExternalInputKind::Other(tag) => ("other", Some(tag)),
    }
}

fn parse_kind(name: &str, other_tag: Option<u16>) -> Result<ExternalInputKind, ReplayJsonlError> {
    match name {
        "command" => {
            if other_tag.is_some() {
                return Err(ReplayJsonlError::Invalid(
                    "other_tag is only valid for kind=other".to_owned(),
                ));
            }
            Ok(ExternalInputKind::Command)
        }
        "environment_edit" => {
            if other_tag.is_some() {
                return Err(ReplayJsonlError::Invalid(
                    "other_tag is only valid for kind=other".to_owned(),
                ));
            }
            Ok(ExternalInputKind::EnvironmentEdit)
        }
        "scenario_change" => {
            if other_tag.is_some() {
                return Err(ReplayJsonlError::Invalid(
                    "other_tag is only valid for kind=other".to_owned(),
                ));
            }
            Ok(ExternalInputKind::ScenarioChange)
        }
        "genome_inject" => {
            if other_tag.is_some() {
                return Err(ReplayJsonlError::Invalid(
                    "other_tag is only valid for kind=other".to_owned(),
                ));
            }
            Ok(ExternalInputKind::GenomeInject)
        }
        "other" => {
            let tag = other_tag.ok_or_else(|| {
                ReplayJsonlError::Invalid("kind=other requires other_tag".to_owned())
            })?;
            Ok(ExternalInputKind::Other(tag))
        }
        other => Err(ReplayJsonlError::Invalid(format!(
            "unknown input kind {other:?}"
        ))),
    }
}

/// Exports a replay log to canonical JSONL (LF-terminated lines).
pub fn export_replay_jsonl(log: &ReplayLog) -> Result<String, ReplayJsonlError> {
    let metadata = log.metadata();
    let limits = log.limits();
    let mut out = String::new();
    let header = JsonlHeader {
        line_type: "header".to_owned(),
        schema: REPLAY_JSONL_SCHEMA.to_owned(),
        schema_version: REPLAY_JSONL_SCHEMA_VERSION,
        target_bytes: limits.target_bytes(),
        max_bytes: limits.max_bytes(),
        cursor: metadata.cursor,
        sealed_segments: metadata.sealed_segment_count,
        active_records: metadata.active_record_count,
        total_records: metadata.total_records,
    };
    out.push_str(&serde_json::to_string(&header)?);
    out.push('\n');
    for segment in log.sealed_segments() {
        for record in segment.records() {
            push_record(&mut out, Some(segment.index()), record)?;
        }
    }
    for record in log.active_records() {
        push_record(&mut out, None, record)?;
    }
    Ok(out)
}

fn push_record(
    out: &mut String,
    segment: Option<u64>,
    record: &InputRecord,
) -> Result<(), ReplayJsonlError> {
    let (kind, other_tag) = kind_name(record.kind);
    let line = JsonlRecord {
        line_type: "record".to_owned(),
        segment,
        seq: record.seq,
        tick: record.tick.get(),
        phase: record.phase.code(),
        kind: kind.to_owned(),
        other_tag,
        payload_hex: hex_encode(&record.payload),
    };
    out.push_str(&serde_json::to_string(&line)?);
    out.push('\n');
    Ok(())
}

/// Parses canonical JSONL into a restored [`ReplayLog`].
pub fn import_replay_jsonl(text: &str) -> Result<ReplayLog, ReplayJsonlError> {
    let mut lines = text.lines();
    let header_line = lines
        .next()
        .ok_or_else(|| ReplayJsonlError::Invalid("missing header line".to_owned()))?;
    let header: JsonlHeader = serde_json::from_str(header_line)?;
    if header.line_type != "header" {
        return Err(ReplayJsonlError::Invalid(
            "first line must have type=header".to_owned(),
        ));
    }
    if header.schema != REPLAY_JSONL_SCHEMA {
        return Err(ReplayJsonlError::Invalid(format!(
            "unsupported schema {:?}",
            header.schema
        )));
    }
    if header.schema_version != REPLAY_JSONL_SCHEMA_VERSION {
        return Err(ReplayJsonlError::Invalid(format!(
            "unsupported schema_version {}",
            header.schema_version
        )));
    }
    let limits = SegmentLimits::new(header.target_bytes, header.max_bytes)?;
    let mut sealed: Vec<Vec<InputRecord>> = Vec::new();
    let mut active: Vec<InputRecord> = Vec::new();
    let mut current_sealed_index: Option<u64> = None;
    let mut saw_active = false;
    let mut record_count: u64 = 0;

    for line in lines {
        if line.trim().is_empty() {
            return Err(ReplayJsonlError::Invalid(
                "blank line in replay JSONL".to_owned(),
            ));
        }
        let parsed: JsonlRecord = serde_json::from_str(line)?;
        if parsed.line_type != "record" {
            return Err(ReplayJsonlError::Invalid(format!(
                "unexpected line type {:?}",
                parsed.line_type
            )));
        }
        let kind = parse_kind(&parsed.kind, parsed.other_tag)?;
        let payload = hex_decode(&parsed.payload_hex)?;
        let record = InputRecord::new(
            parsed.seq,
            Tick(parsed.tick),
            Phase::new(parsed.phase),
            kind,
            payload,
        );
        match parsed.segment {
            Some(index) => {
                if saw_active {
                    return Err(ReplayJsonlError::Invalid(
                        "sealed segment record after active record".to_owned(),
                    ));
                }
                match current_sealed_index {
                    Some(current) if current == index => {
                        sealed
                            .last_mut()
                            .expect("sealed segment exists")
                            .push(record);
                    }
                    Some(_) => {
                        let expected = sealed.len() as u64;
                        if index != expected {
                            return Err(ReplayJsonlError::Invalid(format!(
                                "sealed segment index {index} is not consecutive (expected {expected})"
                            )));
                        }
                        current_sealed_index = Some(index);
                        sealed.push(vec![record]);
                    }
                    None => {
                        if index != 0 {
                            return Err(ReplayJsonlError::Invalid(format!(
                                "first sealed segment index must be 0, got {index}"
                            )));
                        }
                        current_sealed_index = Some(index);
                        sealed.push(vec![record]);
                    }
                }
            }
            None => {
                saw_active = true;
                active.push(record);
            }
        }
        record_count += 1;
    }

    if header.sealed_segments != sealed.len() as u64 {
        return Err(ReplayJsonlError::Invalid(format!(
            "header sealed_segments {} does not match {} sealed segments",
            header.sealed_segments,
            sealed.len()
        )));
    }
    if header.active_records != active.len() as u64 {
        return Err(ReplayJsonlError::Invalid(format!(
            "header active_records {} does not match {} active records",
            header.active_records,
            active.len()
        )));
    }
    if header.total_records != record_count {
        return Err(ReplayJsonlError::Invalid(format!(
            "header total_records {} does not match {} record lines",
            header.total_records, record_count
        )));
    }
    let mut segments = Vec::with_capacity(sealed.len());
    for (index, records) in sealed.into_iter().enumerate() {
        segments.push(JournalSegment::from_records(index as u64, records)?);
    }
    let snapshot = ReplayLogSnapshot {
        limits,
        sealed_segments: segments,
        active_records: active,
        cursor: header.cursor,
    };
    Ok(ReplayLog::restore(&snapshot)?)
}

#[cfg(test)]
mod tests {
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
}

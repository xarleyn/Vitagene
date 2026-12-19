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

use crate::compat::{DeterminismProfile, ReplayCompatibility};
use crate::error::ReplayError;
use crate::hash_report::{hash_hex, parse_hash_hex};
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    compatibility: Option<JsonlCompatibility>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    genesis_binding_v1: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct JsonlCompatibility {
    engine_build_id: String,
    ruleset_hash: String,
    isa_version: u32,
    determinism_profile: String,
}

impl JsonlCompatibility {
    fn from_compatibility(value: &ReplayCompatibility) -> Self {
        Self {
            engine_build_id: value.engine_build_id.clone(),
            ruleset_hash: hash_hex(&value.ruleset_hash),
            isa_version: value.isa_version,
            determinism_profile: value.determinism_profile.as_str().to_owned(),
        }
    }

    fn to_compatibility(&self) -> Result<ReplayCompatibility, ReplayJsonlError> {
        let ruleset_hash = parse_hash_hex(&self.ruleset_hash).map_err(|reason| {
            ReplayJsonlError::Invalid(format!(
                "header compatibility ruleset_hash is invalid: {reason}"
            ))
        })?;
        let determinism_profile = DeterminismProfile::parse(&self.determinism_profile)
            .map_err(|error| ReplayJsonlError::Invalid(error.to_string()))?;
        Ok(ReplayCompatibility {
            engine_build_id: self.engine_build_id.clone(),
            ruleset_hash,
            isa_version: self.isa_version,
            determinism_profile,
        })
    }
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
        compatibility: log
            .compatibility()
            .map(JsonlCompatibility::from_compatibility),
        genesis_binding_v1: log.genesis_binding_v1_hex(),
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
    let mut log = ReplayLog::restore(&snapshot)?;
    let compatibility = header
        .compatibility
        .as_ref()
        .map(JsonlCompatibility::to_compatibility)
        .transpose()?;
    log.set_compatibility(compatibility);
    if let Some(binding) = header.genesis_binding_v1 {
        let digest = parse_hash_hex(&binding).map_err(|reason| {
            ReplayJsonlError::Invalid(format!("invalid genesis_binding_v1: {reason}"))
        })?;
        log.set_genesis_binding_v1(Some(digest));
    }
    Ok(log)
}

#[cfg(test)]
#[path = "../tests/unit/jsonl.rs"]
mod tests;

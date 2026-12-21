//! JSON formatting helpers for protocol DTOs and adapter envelopes.

use serde_json::{Map, Value, json};
use vitagene_protocol::sim::{
    CapabilitiesV1, CellDetailsV1, CellPageResultV1, CellSummaryV1, DisassemblyInstructionV1,
    GenomeRefV1, SnapshotRefV1, WorldSummaryV1,
};

/// Lowercase hexadecimal encoding without external dependencies.
pub fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Strict hexadecimal decoding; rejects odd lengths and non-hex characters.
pub fn hex_decode(text: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err("hex string must have an even number of characters".to_owned());
    }
    let decoded_len = bytes.len() / 2;
    if decoded_len > max_bytes {
        return Err(format!(
            "hex string decodes to {decoded_len} bytes, exceeding limit {max_bytes}"
        ));
    }
    let mut out = Vec::with_capacity(decoded_len);
    for pair in bytes.as_chunks::<2>().0 {
        let Some(high) = hex_nibble(pair[0]) else {
            return Err("hex string contains a non-hex character".to_owned());
        };
        let Some(low) = hex_nibble(pair[1]) else {
            return Err("hex string contains a non-hex character".to_owned());
        };
        out.push((high << 4) | low);
    }
    Ok(out)
}

/// JSON rendering of a committed snapshot binding.
pub fn snapshot_json(snapshot: &SnapshotRefV1) -> Value {
    let mut map = Map::new();
    map.insert("world_epoch".to_owned(), json!(snapshot.world_epoch));
    map.insert("branch_id".to_owned(), json!(snapshot.branch_id.to_hex()));
    map.insert("tick".to_owned(), json!(snapshot.tick));
    map.insert("revision".to_owned(), json!(snapshot.revision));
    if let Some(token) = &snapshot.snapshot_token {
        map.insert("snapshot_token_hex".to_owned(), json!(hex_encode(token)));
    }
    Value::Object(map)
}

/// JSON rendering of a content-addressed genome reference.
pub fn genome_ref_json(reference: &GenomeRefV1) -> Value {
    json!({
        "isa_version": reference.isa_version,
        "digest": reference.digest.to_hex(),
    })
}

/// JSON rendering of `CapabilitiesV1`.
pub fn capabilities_json(capabilities: &CapabilitiesV1) -> Value {
    json!({
        "protocol_major": capabilities.protocol_major,
        "protocol_minor": capabilities.protocol_minor,
        "message_schema_version": capabilities.message_schema_version,
        "frame_schema_version": capabilities.frame_schema_version,
        "event_schema_version": capabilities.event_schema_version,
        "max_step_count": capabilities.max_step_count,
        "default_page_limit": capabilities.default_page_limit,
        "max_page_limit": capabilities.max_page_limit,
        "max_trace_cells": capabilities.max_trace_cells,
        "default_trace_ring_capacity": capabilities.default_trace_ring_capacity,
        "max_trace_ring_capacity": capabilities.max_trace_ring_capacity,
        "max_frame_cells": capabilities.max_frame_cells,
        "max_frame_bytes": capabilities.max_frame_bytes,
        "supports_delta_frames": capabilities.supports_delta_frames,
        "supports_intra_instruction_step": capabilities.supports_intra_instruction_step,
        "supports_breakpoints": capabilities.supports_breakpoints,
        "supports_trace": capabilities.supports_trace,
    })
}

/// JSON rendering of `WorldSummaryV1` (the snapshot stays in the envelope).
pub fn world_summary_json(summary: &WorldSummaryV1) -> Value {
    let median_birth_depth = match summary.median_birth_depth_q16_16 {
        Some(value) => json!(value),
        None => Value::Null,
    };
    json!({
        "world_id": summary.world_id.to_hex(),
        "tick": summary.snapshot.tick,
        "state": summary.state.name(),
        "state_id": summary.state.as_u16(),
        "cell_count": summary.cell_count,
        "bond_count": summary.bond_count,
        "genome_count": summary.genome_count,
        "median_birth_depth_q16_16": median_birth_depth,
        "max_birth_depth": summary.max_birth_depth,
    })
}

/// JSON rendering of `CellDetailsV1` (the snapshot stays in the envelope).
pub fn cell_details_json(cell: &CellDetailsV1) -> Value {
    json!({
        "cell_id": cell.cell_id,
        "genome": genome_ref_json(&cell.genome),
        "x_q16_16": cell.x_q16_16,
        "y_q16_16": cell.y_q16_16,
        "vx_q16_16": cell.vx_q16_16,
        "vy_q16_16": cell.vy_q16_16,
        "orientation_q16_16": cell.orientation_q16_16,
        "radius_q16_16": cell.radius_q16_16,
        "energy_q16_16": cell.energy_q16_16,
        "integrity_q16_16": cell.integrity_q16_16,
        "phenotype_q16_16": cell.phenotype_q16_16,
        "age_ticks": cell.age_ticks,
        "birth_depth": cell.birth_depth,
        "bond_ids": cell.bond_ids,
    })
}

/// JSON rendering of one `CellSummaryV1` page entry.
pub fn cell_summary_json(cell: &CellSummaryV1) -> Value {
    json!({
        "cell_id": cell.cell_id,
        "genome": genome_ref_json(&cell.genome),
        "x_q16_16": cell.x_q16_16,
        "y_q16_16": cell.y_q16_16,
        "radius_q16_16": cell.radius_q16_16,
        "energy_q16_16": cell.energy_q16_16,
        "kind": cell.kind,
        "visual_flags": cell.visual_flags,
        "birth_depth": cell.birth_depth,
    })
}

/// JSON rendering of `CellPageResultV1` (the snapshot stays in the envelope).
pub fn cell_page_json(page: &CellPageResultV1) -> Value {
    let cells: Vec<Value> = page.cells.iter().map(cell_summary_json).collect();
    let next_cursor = match &page.next_cursor {
        Some(cursor) => json!(hex_encode(cursor)),
        None => Value::Null,
    };
    json!({
        "cell_count": cells.len(),
        "cells": cells,
        "next_cursor": next_cursor,
    })
}

/// JSON rendering of one disassembly instruction line.
pub fn disassembly_instruction_json(instruction: &DisassemblyInstructionV1) -> Value {
    json!({
        "address": instruction.address,
        "raw_word": instruction.raw_word,
        "mnemonic": instruction.mnemonic,
        "operands": instruction.operands,
    })
}

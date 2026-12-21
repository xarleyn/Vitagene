//! Versioned v2 snapshot schema DTO and canonical section codecs.
//!
//! # Wire/version rules
//! * The v1 snapshot DTO ([`crate::snapshot::WorldSnapshot`]) and all v1
//!   payloads/schema versions are frozen and never reinterpreted.
//! * A v2 snapshot reuses the permanent `ObjectKind` IDs `1..=14` with
//!   `schema_version = 2` for its logical sections. `Manifest` stays
//!   `Manifest` v1; its existing `snapshot_schema_version` field is `2` for a
//!   v2 snapshot. `.vgo` envelopes remain `VGO1` v1 (only the inner section
//!   `schema_version` is 2, or 3 for mandatory pages per ADR-0033).
//! * v1 readers reject a v2 manifest with `UnsupportedSnapshotSchemaVersion(2)`
//!   and/or `UnsupportedSchemaVersion { kind, version: 2 }`; v2 readers accept
//!   both v1 and v2 sections but load each snapshot schema through its own
//!   decoder (no "try both formats" heuristic).
//! * `CheckpointId` is still the content digest of the canonical `ManifestV1`
//!   payload. The manifest `state_hash` is computed over sorted v2 section
//!   descriptors with the same `VGSTATE1` descriptor formula as v1.
//! * Section payloads carry a leading `u16 schema_version = 2` (4 only
//!   for compact organism history inside pages, ADR-0050) and are
//!   positional little-endian with explicit limits, no padding and no `usize`.
//!
//! The v2 snapshot is the full authoritative simulation state required for a
//! self-contained restore (cells, VMs, physics bodies, bonds, fields/flow,
//! chemistry sinks, organic grids, genomes, RNG streams, pending action
//! queues, reservations/headings, mutual-attach and HGT staging, lineage,
//! organism components, counters and conservation ledger). Derived caches
//! (analytics time series, spatial index, cached weighted-matter sum, debugger
//! capture buffers) are rebuilt or intentionally omitted; they are excluded
//! from the authoritative state hash (see `docs/research/state-root-hash-v2.md`).

use crate::canonical::{Decoder, Encoder, sort_by_canonical_key};
use crate::error::ProtocolError;
use crate::ids::{Digest, WorldId};
use crate::manifest::{
    GenerationMetricsV1, JournalCursorV1, ManifestBuildParams, ManifestV1, SectionDescriptorV1,
    compute_state_hash, sort_section_descriptors,
};
use crate::registry::{ObjectKind, V2_SCHEMA_VERSION, VersionRegistry};
use crate::snapshot::EncodedSection;
use crate::vgo::compute_content_digest;

/// Number of bond slots on a cell (frozen v1 cell layout).
pub const V2_CELL_BOND_SLOTS: usize = 6;
/// Number of GeneVM registers (frozen ISA).
pub const V2_VM_REGISTER_COUNT: usize = 16;
/// GeneVM memory size in bytes (frozen ISA).
pub const V2_VM_MEMORY_BYTES: usize = 64;
/// Number of opcode cost slots in `VmConfig`.
pub const V2_VM_COST_COUNT: usize = 64;
/// Number of legacy/base scalar field channels.
pub const V2_FIELD_CHANNEL_COUNT: usize = 7;
/// Maximum number of chemical signal species/layers (legacy `Signal` plus up
/// to 15 extra configured layers), matching the 4-bit EMIT/RECEIVE id space.
pub const V2_MAX_SIGNAL_CHANNELS: usize = 16;
/// Maximum encoded field channel buffers: 7 base + 15 extra signal layers.
pub const V2_MAX_FIELD_CHANNELS: usize = V2_FIELD_CHANNEL_COUNT + (V2_MAX_SIGNAL_CHANNELS - 1);
/// Number of 4-bit EMIT channels / RECEIVE slots in signaling config DTOs.
pub const V2_SIGNAL_ID_COUNT: usize = 16;
/// Marker for an unmapped EMIT channel or RECEIVE slot in v2 signaling DTOs.
pub const V2_UNMAPPED_SIGNAL_ID: u8 = u8::MAX;
/// Largest bond-junction transmission delay accepted in v2 DTOs.
pub const V2_MAX_TRANSMISSION_DELAY_TICKS: u32 = 1_024;
/// Largest per-direction pending impulse queue capacity accepted in v2 DTOs.
pub const V2_MAX_TRANSMISSION_QUEUE_CAPACITY: u32 = 64;
/// Q16.16 value of `1.0` used for phenotype/envelope validation bounds.
pub const V2_Q16_ONE_RAW: i32 = 65_536;

/// Maximum cells in a v2 snapshot page.
pub const V2_MAX_CELLS: usize = 1_048_576;
/// A 7×7 ring layout with 256² sites per original territory.
pub const V2_MAX_FIELD_CELLS: usize = 7 * 7 * 256 * 256;
/// Maximum bonds in a v2 snapshot page.
pub const V2_MAX_BONDS: usize = 1_048_576;
/// Maximum physics bodies in a v2 snapshot.
pub const V2_MAX_PHYSICS_BODIES: usize = 1_048_576;
/// Maximum genomes in a v2 snapshot store.
pub const V2_MAX_GENOMES: usize = 262_144;
/// Maximum bytes in one canonical genome.
pub const V2_MAX_GENOME_BYTES: usize = 4 * 1024 * 1024;
/// Maximum pending metabolic cells.
pub const V2_MAX_PENDING_CELLS: usize = 1_048_576;
/// Maximum pending action envelopes per cell.
pub const V2_MAX_ACTIONS_PER_CELL: usize = 4096;
/// Maximum pending attach/HGT/divide/heading entries.
pub const V2_MAX_PENDING_ENTRIES: usize = 1_048_576;
/// Number of unary VGEN v2 mutation kinds retained in scheduler counters.
pub const V2_MUTATION_KIND_COUNT: usize = 9;
/// Maximum lineage records.
pub const V2_MAX_LINEAGE_RECORDS: usize = 1_048_576;
/// Maximum lineage edges on one record.
pub const V2_MAX_LINEAGE_EDGES: usize = 64;
/// Maximum organism components.
pub const V2_MAX_ORGANISM_COMPONENTS: usize = 1_048_576;
/// Maximum organism edges.
pub const V2_MAX_ORGANISM_EDGES: usize = 1_048_576;
/// Maximum RNG streams.
pub const V2_MAX_RNG_STREAMS: usize = 64;
/// Maximum replay segments/records.
pub const V2_MAX_REPLAY_RECORDS: usize = 1_048_576;
/// Maximum bytes in one replay input payload.
pub const V2_MAX_REPLAY_PAYLOAD_BYTES: usize = 64 * 1024;
/// Maximum string length for metadata fields.
pub const V2_MAX_STRING_BYTES: usize = 256;

fn write_version(enc: &mut Encoder) {
    enc.write_u16(V2_SCHEMA_VERSION);
}

fn read_version(dec: &mut Decoder<'_>) -> Result<(), ProtocolError> {
    let version = dec.read_u16()?;
    if version != V2_SCHEMA_VERSION {
        return Err(ProtocolError::UnsupportedSnapshotSchemaVersion(version));
    }
    Ok(())
}

fn write_opt_u16(enc: &mut Encoder, value: Option<u16>) {
    match value {
        Some(v) => {
            enc.write_option_tag(true);
            enc.write_u16(v);
        }
        None => enc.write_option_tag(false),
    }
}

fn read_opt_u16(dec: &mut Decoder<'_>) -> Result<Option<u16>, ProtocolError> {
    if dec.read_option_tag()? {
        Ok(Some(dec.read_u16()?))
    } else {
        Ok(None)
    }
}

fn write_opt_u64(enc: &mut Encoder, value: Option<u64>) {
    match value {
        Some(v) => {
            enc.write_option_tag(true);
            enc.write_u64(v);
        }
        None => enc.write_option_tag(false),
    }
}

fn read_opt_u64(dec: &mut Decoder<'_>) -> Result<Option<u64>, ProtocolError> {
    if dec.read_option_tag()? {
        Ok(Some(dec.read_u64()?))
    } else {
        Ok(None)
    }
}

fn write_i32_vec(
    enc: &mut Encoder,
    values: &[i32],
    field: &'static str,
) -> Result<(), ProtocolError> {
    enc.write_count_u32(values.len(), V2_MAX_FIELD_CELLS, field)?;
    for value in values {
        enc.write_i32(*value);
    }
    Ok(())
}

fn read_i32_vec(
    dec: &mut Decoder<'_>,
    max: usize,
    field: &'static str,
) -> Result<Vec<i32>, ProtocolError> {
    let count = dec.read_count_u32(max, field)?;
    dec.ensure_remaining(count.saturating_mul(4))?;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        out.push(dec.read_i32()?);
    }
    Ok(out)
}

fn write_i64_vec(
    enc: &mut Encoder,
    values: &[i64],
    field: &'static str,
) -> Result<(), ProtocolError> {
    enc.write_count_u32(values.len(), V2_MAX_FIELD_CELLS, field)?;
    for value in values {
        enc.write_i64(*value);
    }
    Ok(())
}

fn read_i64_vec(
    dec: &mut Decoder<'_>,
    max: usize,
    field: &'static str,
) -> Result<Vec<i64>, ProtocolError> {
    let count = dec.read_count_u32(max, field)?;
    dec.ensure_remaining(count.saturating_mul(8))?;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        out.push(dec.read_i64()?);
    }
    Ok(out)
}

fn write_u64_vec(
    enc: &mut Encoder,
    values: &[u64],
    field: &'static str,
) -> Result<(), ProtocolError> {
    enc.write_count_u32(values.len(), V2_MAX_PENDING_ENTRIES, field)?;
    for value in values {
        enc.write_u64(*value);
    }
    Ok(())
}

fn read_u64_vec(
    dec: &mut Decoder<'_>,
    max: usize,
    field: &'static str,
) -> Result<Vec<u64>, ProtocolError> {
    let count = dec.read_count_u32(max, field)?;
    dec.ensure_remaining(count.saturating_mul(8))?;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        out.push(dec.read_u64()?);
    }
    Ok(out)
}

fn write_bool_vec(
    enc: &mut Encoder,
    values: &[bool],
    field: &'static str,
) -> Result<(), ProtocolError> {
    enc.write_count_u32(values.len(), V2_MAX_GENOME_BYTES, field)?;
    for value in values {
        enc.write_bool(*value);
    }
    Ok(())
}

fn read_bool_vec(
    dec: &mut Decoder<'_>,
    max: usize,
    field: &'static str,
) -> Result<Vec<bool>, ProtocolError> {
    let count = dec.read_count_u32(max, field)?;
    dec.ensure_remaining(count)?;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        out.push(dec.read_bool()?);
    }
    Ok(out)
}

fn ensure_strictly_sorted_by<T, K: Ord>(
    values: &[T],
    key: impl Fn(&T) -> K,
    field: &'static str,
) -> Result<(), ProtocolError> {
    for pair in values.windows(2) {
        match key(&pair[0]).cmp(&key(&pair[1])) {
            std::cmp::Ordering::Less => {}
            std::cmp::Ordering::Equal => return Err(ProtocolError::DuplicateEntry(field)),
            std::cmp::Ordering::Greater => {
                return Err(ProtocolError::NonCanonicalOrdering(field));
            }
        }
    }
    Ok(())
}

fn physics_fixture() -> PhysicsConfigV2 {
    PhysicsConfigV2 {
        version: 1,
        solver_version: 1,
        tick_hz: 60,
        base_radius_raw: 65_536,
        base_structural_mass_raw: 12 * 65_536,
        min_radius_raw: 32_768,
        max_radius_raw: 98_304,
        min_mass_raw: 32_768,
        structural_mass_divisor_raw: 12 * 65_536,
        contact_stiffness_raw: 120 * 65_536,
        contact_damping_raw: 12 * 65_536,
        bond_stiffness_raw: 24 * 65_536,
        bond_damping_raw: 4 * 65_536,
        drag_raw: 2 * 65_536,
        max_speed_raw: 8 * 65_536,
        max_acceleration_raw: 32 * 65_536,
        max_bonds_per_cell: 6,
        neighbor_search_radius_raw: 4 * 65_536,
        bond_overstrain_ratio_raw: 98_304,
        bond_overstrain_ticks: 3,
        bond_rupture_ratio_raw: 131_072,
    }
}

fn check_v2_key(
    desc: &SectionDescriptorV1,
    derived: &[u8],
    kind: ObjectKind,
) -> Result<(), ProtocolError> {
    if desc.logical_key.as_slice() != derived {
        return Err(ProtocolError::SectionKeyMismatch { kind });
    }
    Ok(())
}

/// Convenience builder for v2 fixture manifest metadata.
pub fn fixture_manifest_params_v2(
    branch_id: crate::ids::BranchId,
    parent_checkpoint_id: Option<crate::ids::CheckpointId>,
) -> ManifestBuildParams {
    ManifestBuildParams {
        branch_id,
        reasons: vec![crate::manifest::CheckpointReason::Manual],
        parent_checkpoint_id,
        engine_build_id: "vitagene-fixture-build".to_owned(),
        generation_metrics: GenerationMetricsV1::default(),
        journal_cursor: JournalCursorV1::default(),
    }
}

mod cells;
mod config;
mod fields;
mod organism_history;
mod pages;
mod scheduler;
mod snapshot;
mod state;
mod transmission;

pub use cells::*;
pub use config::*;
pub use fields::*;
pub use organism_history::{EvolutionLayout, MAX_COMPONENT_PREDECESSORS, MAX_TOTAL_PREDECESSORS};
pub use pages::*;
pub use scheduler::*;
pub use snapshot::*;
pub use state::*;
pub use transmission::*;

#[cfg(test)]
#[path = "../tests/unit/snapshot_v2.rs"]
mod tests;

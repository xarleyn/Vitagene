//! Versioned v2 snapshot schema DTO and canonical section codecs.
//!
//! # Wire/version rules
//! * The v1 snapshot DTO ([`crate::snapshot::WorldSnapshot`]) and all v1
//!   payloads/schema versions are frozen and never reinterpreted.
//! * A v2 snapshot reuses the permanent `ObjectKind` IDs `1..=14` with
//!   `schema_version = 2` for its logical sections. `Manifest` stays
//!   `Manifest` v1; its existing `snapshot_schema_version` field is `2` for a
//!   v2 snapshot. `.vgo` envelopes remain `VGO1` v1 (only the inner section
//!   `schema_version` is 2).
//! * v1 readers reject a v2 manifest with `UnsupportedSnapshotSchemaVersion(2)`
//!   and/or `UnsupportedSchemaVersion { kind, version: 2 }`; v2 readers accept
//!   both v1 and v2 sections but load each snapshot schema through its own
//!   decoder (no "try both formats" heuristic).
//! * `CheckpointId` is still the content digest of the canonical `ManifestV1`
//!   payload. The manifest `state_hash` is computed over sorted v2 section
//!   descriptors with the same `VGSTATE1` descriptor formula as v1.
//! * Section payloads carry a leading `u16 schema_version = 2` and are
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

/// Maximum cells in a v2 snapshot page.
pub const V2_MAX_CELLS: usize = 1_048_576;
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
    enc.write_count_u32(values.len(), V2_MAX_CELLS, field)?;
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
    enc.write_count_u32(values.len(), V2_MAX_CELLS, field)?;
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

// ---------------------------------------------------------------------------
// Configuration DTOs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightGradientV2 {
    pub min_raw: i32,
    pub max_raw: i32,
    pub axis: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightCycleV2 {
    pub period_ticks: u64,
    pub on_ticks: u64,
    pub on_level_raw: i32,
    pub off_level_raw: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NutrientPatchPatternV2 {
    pub seed: u64,
    pub count: u32,
    pub radius: u32,
    pub inside_raw: i32,
    pub outside_raw: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorldGeometryV2 {
    pub width_cells: u32,
    pub height_cells: u32,
    pub cell_size_raw: i32,
    pub chunk_size: u32,
    pub boundary_toroidal: bool,
    pub spatial_cell_size_raw: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChemistryConfigV2 {
    pub diffusion_rates_raw: Vec<i32>,
    pub decay_rates_raw: Vec<i32>,
    pub advection_strength_raw: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CadenceConfigV2 {
    pub base_hz: u32,
    pub environment_hz: u32,
    pub perception_hz: u32,
    pub genevm_hz: u32,
    pub metabolism_hz: u32,
    pub physics_hz: u32,
    pub evolution_hz: u32,
    pub statistics_hz: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellConfigV2 {
    pub initial_energy_raw: i32,
    pub initial_biomass_raw: i32,
    pub initial_membrane_raw: i32,
    pub default_radius_raw: i32,
    pub maintenance_cost_raw: i32,
    pub replication_copy_base_cost_raw: i32,
    pub replication_copy_cost_per_instruction_raw: i32,
    pub replication_min_energy_raw: i32,
    pub replication_min_biomass_raw: i32,
    pub replication_min_membrane_raw: i32,
    pub replication_reserve_biomass_raw: i32,
    pub replication_reserve_membrane_raw: i32,
    pub replication_min_instructions: u32,
    pub replication_max_instructions: u32,
    pub replication_duration_instruction_divisor: u32,
    pub replication_duration_factor: u32,
    pub replication_timeout_ticks: u64,
    pub division_cost_raw: i32,
    pub min_daughter_energy_raw: i32,
    pub max_membrane_integrity_raw: i32,
    pub max_damage_raw: i32,
    pub repair_cost_per_unit_raw: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetabolismConfigV2 {
    pub max_energy_raw: i64,
    pub max_nutrients_raw: i64,
    pub max_fuel_raw: i64,
    pub max_biomass_raw: i64,
    pub max_membrane_raw: i64,
    pub max_detritus_raw: i64,
    pub max_toxin_raw: i64,
    pub start_energy_raw: i64,
    pub start_nutrients_raw: i64,
    pub start_fuel_raw: i64,
    pub start_biomass_raw: i64,
    pub start_membrane_raw: i64,
    pub start_detritus_raw: i64,
    pub start_toxin_raw: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmConfigV2 {
    pub instructions_per_tick: u32,
    pub max_actions_per_tick: u32,
    pub gene_activation_base_cost: i32,
    pub fault_cost: i32,
    pub costs: Vec<i32>,
    pub trace_capacity: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhysicsConfigV2 {
    pub version: u16,
    pub solver_version: u16,
    pub tick_hz: u32,
    pub base_radius_raw: i32,
    pub base_structural_mass_raw: i32,
    pub min_radius_raw: i32,
    pub max_radius_raw: i32,
    pub min_mass_raw: i32,
    pub structural_mass_divisor_raw: i32,
    pub contact_stiffness_raw: i32,
    pub contact_damping_raw: i32,
    pub bond_stiffness_raw: i32,
    pub bond_damping_raw: i32,
    pub drag_raw: i32,
    pub max_speed_raw: i32,
    pub max_acceleration_raw: i32,
    pub max_bonds_per_cell: u8,
    pub neighbor_search_radius_raw: i32,
    pub bond_overstrain_ratio_raw: i32,
    pub bond_overstrain_ticks: u32,
    pub bond_rupture_ratio_raw: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MorphogenesisConfigV2 {
    pub version: u16,
    pub physics: PhysicsConfigV2,
    pub attach_max_distance_factor_raw: i32,
    pub attach_intent_window_ticks: u64,
    pub bond_creation_energy_per_side_raw: i32,
    pub bond_creation_matter_per_side_raw: i32,
    pub bond_upkeep_energy_per_side_raw: i32,
    pub bond_upkeep_interval_ticks: u64,
    pub division_spawn_gap_raw: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MechanicsConfigV2 {
    pub move_base_cost_raw: i32,
    pub move_per_unit_cost_raw: i32,
    pub move_max_distance_raw: i32,
    pub rotate_cost_raw: i32,
    pub thrust_base_cost_raw: i32,
    pub thrust_per_force_cost_raw: i32,
    pub thrust_max_force_raw: i32,
    pub emit_base_cost_raw: i32,
    pub emit_per_strength_cost_raw: i32,
    pub emit_max_strength_raw: i32,
    pub transfer_cost_raw: i32,
    pub hgt_exchange_cost_raw: i32,
    pub hgt_integrate_cost_raw: i32,
    pub hgt_contact_factor_raw: i32,
    pub partner_search_radius_raw: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OffspringConfigV2 {
    pub mutation_enabled: bool,
    pub mutation_rate_ppm: u32,
}

/// Explicit diffusion/decay override for one chemical signal species.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignalChannelRateV2 {
    pub diffusion_rate_raw: i32,
    pub decay_rate_raw: i32,
}

/// Additive v2 signaling configuration extension (encoded only when the
/// signaling configuration is non-legacy, so legacy snapshots keep their exact
/// canonical bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignalingConfigV2 {
    /// Number of signal species `1..=16`.
    pub channel_count: u8,
    /// Per-species rate overrides in `0..channel_count` order.
    pub channel_rates: Vec<Option<SignalChannelRateV2>>,
    /// `EMIT` channel `0..16` -> species index or `V2_UNMAPPED_SIGNAL_ID`.
    pub emit_routes: Vec<u8>,
    /// `RECEIVE` slot `0..16` -> species index or `V2_UNMAPPED_SIGNAL_ID`.
    pub receive_slots: Vec<u8>,
}

impl SignalingConfigV2 {
    fn validate(&self) -> Result<(), ProtocolError> {
        if self.channel_count == 0 || usize::from(self.channel_count) > V2_MAX_SIGNAL_CHANNELS {
            return Err(ProtocolError::InvalidPayload(
                "v2 signaling channel count must be in 1..=16".to_owned(),
            ));
        }
        if self.channel_rates.len() != usize::from(self.channel_count) {
            return Err(ProtocolError::InvalidPayload(
                "v2 signaling channel rate count mismatch".to_owned(),
            ));
        }
        for (index, rate) in self.channel_rates.iter().enumerate() {
            if let Some(rate) = rate {
                for (name, raw) in [
                    ("diffusion", rate.diffusion_rate_raw),
                    ("decay", rate.decay_rate_raw),
                ] {
                    if !(0..=65_536).contains(&raw) {
                        return Err(ProtocolError::InvalidPayload(format!(
                            "v2 signaling channel {index} {name} rate {raw} out of Q16.16 [0,1]"
                        )));
                    }
                }
            }
        }
        if self.emit_routes.len() != V2_SIGNAL_ID_COUNT
            || self.receive_slots.len() != V2_SIGNAL_ID_COUNT
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 signaling route table length mismatch".to_owned(),
            ));
        }
        for (channel, &target) in self.emit_routes.iter().enumerate() {
            if target != V2_UNMAPPED_SIGNAL_ID && target >= self.channel_count {
                return Err(ProtocolError::InvalidPayload(format!(
                    "v2 signaling emit route {channel} target {target} out of range"
                )));
            }
        }
        for (slot, &target) in self.receive_slots.iter().enumerate() {
            if target != V2_UNMAPPED_SIGNAL_ID && target >= self.channel_count {
                return Err(ProtocolError::InvalidPayload(format!(
                    "v2 signaling receive slot {slot} target {target} out of range"
                )));
            }
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u8(self.channel_count);
        for rate in &self.channel_rates {
            match rate {
                Some(rate) => {
                    enc.write_option_tag(true);
                    enc.write_i32(rate.diffusion_rate_raw);
                    enc.write_i32(rate.decay_rate_raw);
                }
                None => enc.write_option_tag(false),
            }
        }
        enc.write_count_u32(self.emit_routes.len(), V2_SIGNAL_ID_COUNT, "signaling.emit")?;
        for &route in &self.emit_routes {
            enc.write_u8(route);
        }
        enc.write_count_u32(
            self.receive_slots.len(),
            V2_SIGNAL_ID_COUNT,
            "signaling.receive",
        )?;
        for &slot in &self.receive_slots {
            enc.write_u8(slot);
        }
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let channel_count = dec.read_u8()?;
        if channel_count == 0 || usize::from(channel_count) > V2_MAX_SIGNAL_CHANNELS {
            return Err(ProtocolError::InvalidPayload(
                "v2 signaling channel count must be in 1..=16".to_owned(),
            ));
        }
        let mut channel_rates = Vec::with_capacity(usize::from(channel_count));
        for _ in 0..channel_count {
            if dec.read_option_tag()? {
                channel_rates.push(Some(SignalChannelRateV2 {
                    diffusion_rate_raw: dec.read_i32()?,
                    decay_rate_raw: dec.read_i32()?,
                }));
            } else {
                channel_rates.push(None);
            }
        }
        let emit_count = dec.read_count_u32(V2_SIGNAL_ID_COUNT, "signaling.emit")?;
        let mut emit_routes = Vec::with_capacity(emit_count);
        for _ in 0..emit_count {
            emit_routes.push(dec.read_u8()?);
        }
        let receive_count = dec.read_count_u32(V2_SIGNAL_ID_COUNT, "signaling.receive")?;
        let mut receive_slots = Vec::with_capacity(receive_count);
        for _ in 0..receive_count {
            receive_slots.push(dec.read_u8()?);
        }
        let value = Self {
            channel_count,
            channel_rates,
            emit_routes,
            receive_slots,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Complete v2 world/simulation configuration section (kind `WorldConfig`, v2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldConfigV2 {
    pub world_id: WorldId,
    pub isa_version: u32,
    pub ruleset_version: u32,
    pub ruleset_hash: Digest,
    pub determinism_profile: String,
    pub geometry: WorldGeometryV2,
    pub seed: u64,
    pub initial_cells: u32,
    pub max_cells: u32,
    pub initial_spacing_raw: i32,
    pub light_uniform_raw: i32,
    pub light_gradient_raw_per_cell: i32,
    pub light_gradient: Option<LightGradientV2>,
    pub light_cycle: Option<LightCycleV2>,
    pub nutrients_uniform_raw: i32,
    pub nutrient_patches: Option<NutrientPatchPatternV2>,
    pub toxins_uniform_raw: i32,
    pub temperature_uniform_raw: i32,
    pub initial_fuel_raw_per_cell: i64,
    pub initial_detritus_raw_per_cell: i64,
    pub chemistry: ChemistryConfigV2,
    pub cadence: CadenceConfigV2,
    pub cell: CellConfigV2,
    pub metabolism: MetabolismConfigV2,
    pub vm: VmConfigV2,
    pub physics: PhysicsConfigV2,
    pub morphogenesis: MorphogenesisConfigV2,
    pub mechanics: MechanicsConfigV2,
    pub offspring: OffspringConfigV2,
    pub metrics_max_rows: Option<u64>,
    /// Optional additive signaling extension; `None` is the legacy
    /// single-channel configuration and omits the trailing extension bytes.
    pub signaling: Option<SignalingConfigV2>,
}

impl WorldConfigV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::WorldConfig
    }

    pub fn logical_key(&self) -> Vec<u8> {
        self.world_id.as_bytes().to_vec()
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        if self.determinism_profile.len() > V2_MAX_STRING_BYTES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "determinism_profile",
                actual: self.determinism_profile.len() as u64,
                limit: V2_MAX_STRING_BYTES as u64,
            });
        }
        if self.geometry.width_cells == 0
            || self.geometry.height_cells == 0
            || self.geometry.chunk_size == 0
            || self.cadence.base_hz == 0
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 world config contains zero dimensions/rates".to_owned(),
            ));
        }
        if self.chemistry.diffusion_rates_raw.len() != V2_FIELD_CHANNEL_COUNT
            || self.chemistry.decay_rates_raw.len() != V2_FIELD_CHANNEL_COUNT
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 chemistry config channel count mismatch".to_owned(),
            ));
        }
        if self.vm.costs.len() != V2_VM_COST_COUNT {
            return Err(ProtocolError::InvalidPayload(
                "v2 vm config opcode cost count mismatch".to_owned(),
            ));
        }
        if let Some(gradient) = self.light_gradient
            && gradient.axis > 1
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 light gradient axis must be 0 or 1".to_owned(),
            ));
        }
        if let Some(signaling) = &self.signaling {
            signaling.validate()?;
        }
        Ok(())
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut enc = Encoder::with_capacity(512);
        write_version(&mut enc);
        enc.write_raw(self.world_id.as_bytes());
        enc.write_u32(self.isa_version);
        enc.write_u32(self.ruleset_version);
        enc.write_digest(&self.ruleset_hash);
        enc.write_str_u32(
            &self.determinism_profile,
            V2_MAX_STRING_BYTES,
            "determinism_profile",
        )?;
        enc.write_u32(self.geometry.width_cells);
        enc.write_u32(self.geometry.height_cells);
        enc.write_i32(self.geometry.cell_size_raw);
        enc.write_u32(self.geometry.chunk_size);
        enc.write_bool(self.geometry.boundary_toroidal);
        enc.write_i32(self.geometry.spatial_cell_size_raw);
        enc.write_u64(self.seed);
        enc.write_u32(self.initial_cells);
        enc.write_u32(self.max_cells);
        enc.write_i32(self.initial_spacing_raw);
        enc.write_i32(self.light_uniform_raw);
        enc.write_i32(self.light_gradient_raw_per_cell);
        match self.light_gradient {
            Some(g) => {
                enc.write_option_tag(true);
                enc.write_i32(g.min_raw);
                enc.write_i32(g.max_raw);
                enc.write_u8(g.axis);
            }
            None => enc.write_option_tag(false),
        }
        match self.light_cycle {
            Some(c) => {
                enc.write_option_tag(true);
                enc.write_u64(c.period_ticks);
                enc.write_u64(c.on_ticks);
                enc.write_i32(c.on_level_raw);
                enc.write_i32(c.off_level_raw);
            }
            None => enc.write_option_tag(false),
        }
        enc.write_i32(self.nutrients_uniform_raw);
        match self.nutrient_patches {
            Some(p) => {
                enc.write_option_tag(true);
                enc.write_u64(p.seed);
                enc.write_u32(p.count);
                enc.write_u32(p.radius);
                enc.write_i32(p.inside_raw);
                enc.write_i32(p.outside_raw);
            }
            None => enc.write_option_tag(false),
        }
        enc.write_i32(self.toxins_uniform_raw);
        enc.write_i32(self.temperature_uniform_raw);
        enc.write_i64(self.initial_fuel_raw_per_cell);
        enc.write_i64(self.initial_detritus_raw_per_cell);
        write_i32_vec(
            &mut enc,
            &self.chemistry.diffusion_rates_raw,
            "chemistry.diffusion",
        )?;
        write_i32_vec(&mut enc, &self.chemistry.decay_rates_raw, "chemistry.decay")?;
        enc.write_i32(self.chemistry.advection_strength_raw);
        let cadence = &self.cadence;
        enc.write_u32(cadence.base_hz);
        enc.write_u32(cadence.environment_hz);
        enc.write_u32(cadence.perception_hz);
        enc.write_u32(cadence.genevm_hz);
        enc.write_u32(cadence.metabolism_hz);
        enc.write_u32(cadence.physics_hz);
        enc.write_u32(cadence.evolution_hz);
        enc.write_u32(cadence.statistics_hz);
        let cell = &self.cell;
        enc.write_i32(cell.initial_energy_raw);
        enc.write_i32(cell.initial_biomass_raw);
        enc.write_i32(cell.initial_membrane_raw);
        enc.write_i32(cell.default_radius_raw);
        enc.write_i32(cell.maintenance_cost_raw);
        enc.write_i32(cell.replication_copy_base_cost_raw);
        enc.write_i32(cell.replication_copy_cost_per_instruction_raw);
        enc.write_i32(cell.replication_min_energy_raw);
        enc.write_i32(cell.replication_min_biomass_raw);
        enc.write_i32(cell.replication_min_membrane_raw);
        enc.write_i32(cell.replication_reserve_biomass_raw);
        enc.write_i32(cell.replication_reserve_membrane_raw);
        enc.write_u32(cell.replication_min_instructions);
        enc.write_u32(cell.replication_max_instructions);
        enc.write_u32(cell.replication_duration_instruction_divisor);
        enc.write_u32(cell.replication_duration_factor);
        enc.write_u64(cell.replication_timeout_ticks);
        enc.write_i32(cell.division_cost_raw);
        enc.write_i32(cell.min_daughter_energy_raw);
        enc.write_i32(cell.max_membrane_integrity_raw);
        enc.write_i32(cell.max_damage_raw);
        enc.write_i32(cell.repair_cost_per_unit_raw);
        let m = &self.metabolism;
        enc.write_i64(m.max_energy_raw);
        enc.write_i64(m.max_nutrients_raw);
        enc.write_i64(m.max_fuel_raw);
        enc.write_i64(m.max_biomass_raw);
        enc.write_i64(m.max_membrane_raw);
        enc.write_i64(m.max_detritus_raw);
        enc.write_i64(m.max_toxin_raw);
        enc.write_i64(m.start_energy_raw);
        enc.write_i64(m.start_nutrients_raw);
        enc.write_i64(m.start_fuel_raw);
        enc.write_i64(m.start_biomass_raw);
        enc.write_i64(m.start_membrane_raw);
        enc.write_i64(m.start_detritus_raw);
        enc.write_i64(m.start_toxin_raw);
        let vm = &self.vm;
        enc.write_u32(vm.instructions_per_tick);
        enc.write_u32(vm.max_actions_per_tick);
        enc.write_i32(vm.gene_activation_base_cost);
        enc.write_i32(vm.fault_cost);
        write_i32_vec(&mut enc, &vm.costs, "vm.costs")?;
        enc.write_u32(vm.trace_capacity);
        encode_physics_config(&mut enc, &self.physics);
        let morph = &self.morphogenesis;
        enc.write_u16(morph.version);
        encode_physics_config(&mut enc, &morph.physics);
        enc.write_i32(morph.attach_max_distance_factor_raw);
        enc.write_u64(morph.attach_intent_window_ticks);
        enc.write_i32(morph.bond_creation_energy_per_side_raw);
        enc.write_i32(morph.bond_creation_matter_per_side_raw);
        enc.write_i32(morph.bond_upkeep_energy_per_side_raw);
        enc.write_u64(morph.bond_upkeep_interval_ticks);
        enc.write_i32(morph.division_spawn_gap_raw);
        let mech = &self.mechanics;
        enc.write_i32(mech.move_base_cost_raw);
        enc.write_i32(mech.move_per_unit_cost_raw);
        enc.write_i32(mech.move_max_distance_raw);
        enc.write_i32(mech.rotate_cost_raw);
        enc.write_i32(mech.thrust_base_cost_raw);
        enc.write_i32(mech.thrust_per_force_cost_raw);
        enc.write_i32(mech.thrust_max_force_raw);
        enc.write_i32(mech.emit_base_cost_raw);
        enc.write_i32(mech.emit_per_strength_cost_raw);
        enc.write_i32(mech.emit_max_strength_raw);
        enc.write_i32(mech.transfer_cost_raw);
        enc.write_i32(mech.hgt_exchange_cost_raw);
        enc.write_i32(mech.hgt_integrate_cost_raw);
        enc.write_i32(mech.hgt_contact_factor_raw);
        enc.write_i32(mech.partner_search_radius_raw);
        enc.write_bool(self.offspring.mutation_enabled);
        enc.write_u32(self.offspring.mutation_rate_ppm);
        write_opt_u64(&mut enc, self.metrics_max_rows);
        if let Some(signaling) = &self.signaling {
            // Additive extension: one version byte followed by the signaling
            // config. Legacy (`None`) payloads remain byte-identical to v2.
            enc.write_u8(1);
            signaling.encode_into(&mut enc)?;
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let mut wb = [0u8; 16];
        wb.copy_from_slice(dec.read_bytes(16)?);
        let world_id = WorldId::from_bytes(wb);
        let isa_version = dec.read_u32()?;
        let ruleset_version = dec.read_u32()?;
        let ruleset_hash = dec.read_digest()?;
        let determinism_profile =
            dec.read_string_u32(V2_MAX_STRING_BYTES, "determinism_profile")?;
        let geometry = WorldGeometryV2 {
            width_cells: dec.read_u32()?,
            height_cells: dec.read_u32()?,
            cell_size_raw: dec.read_i32()?,
            chunk_size: dec.read_u32()?,
            boundary_toroidal: dec.read_bool()?,
            spatial_cell_size_raw: dec.read_i32()?,
        };
        let seed = dec.read_u64()?;
        let initial_cells = dec.read_u32()?;
        let max_cells = dec.read_u32()?;
        let initial_spacing_raw = dec.read_i32()?;
        let light_uniform_raw = dec.read_i32()?;
        let light_gradient_raw_per_cell = dec.read_i32()?;
        let light_gradient = if dec.read_option_tag()? {
            Some(LightGradientV2 {
                min_raw: dec.read_i32()?,
                max_raw: dec.read_i32()?,
                axis: dec.read_u8()?,
            })
        } else {
            None
        };
        let light_cycle = if dec.read_option_tag()? {
            Some(LightCycleV2 {
                period_ticks: dec.read_u64()?,
                on_ticks: dec.read_u64()?,
                on_level_raw: dec.read_i32()?,
                off_level_raw: dec.read_i32()?,
            })
        } else {
            None
        };
        let nutrients_uniform_raw = dec.read_i32()?;
        let nutrient_patches = if dec.read_option_tag()? {
            Some(NutrientPatchPatternV2 {
                seed: dec.read_u64()?,
                count: dec.read_u32()?,
                radius: dec.read_u32()?,
                inside_raw: dec.read_i32()?,
                outside_raw: dec.read_i32()?,
            })
        } else {
            None
        };
        let toxins_uniform_raw = dec.read_i32()?;
        let temperature_uniform_raw = dec.read_i32()?;
        let initial_fuel_raw_per_cell = dec.read_i64()?;
        let initial_detritus_raw_per_cell = dec.read_i64()?;
        let chemistry = ChemistryConfigV2 {
            diffusion_rates_raw: read_i32_vec(
                &mut dec,
                V2_FIELD_CHANNEL_COUNT,
                "chemistry.diffusion",
            )?,
            decay_rates_raw: read_i32_vec(&mut dec, V2_FIELD_CHANNEL_COUNT, "chemistry.decay")?,
            advection_strength_raw: dec.read_i32()?,
        };
        let cadence = CadenceConfigV2 {
            base_hz: dec.read_u32()?,
            environment_hz: dec.read_u32()?,
            perception_hz: dec.read_u32()?,
            genevm_hz: dec.read_u32()?,
            metabolism_hz: dec.read_u32()?,
            physics_hz: dec.read_u32()?,
            evolution_hz: dec.read_u32()?,
            statistics_hz: dec.read_u32()?,
        };
        let cell = CellConfigV2 {
            initial_energy_raw: dec.read_i32()?,
            initial_biomass_raw: dec.read_i32()?,
            initial_membrane_raw: dec.read_i32()?,
            default_radius_raw: dec.read_i32()?,
            maintenance_cost_raw: dec.read_i32()?,
            replication_copy_base_cost_raw: dec.read_i32()?,
            replication_copy_cost_per_instruction_raw: dec.read_i32()?,
            replication_min_energy_raw: dec.read_i32()?,
            replication_min_biomass_raw: dec.read_i32()?,
            replication_min_membrane_raw: dec.read_i32()?,
            replication_reserve_biomass_raw: dec.read_i32()?,
            replication_reserve_membrane_raw: dec.read_i32()?,
            replication_min_instructions: dec.read_u32()?,
            replication_max_instructions: dec.read_u32()?,
            replication_duration_instruction_divisor: dec.read_u32()?,
            replication_duration_factor: dec.read_u32()?,
            replication_timeout_ticks: dec.read_u64()?,
            division_cost_raw: dec.read_i32()?,
            min_daughter_energy_raw: dec.read_i32()?,
            max_membrane_integrity_raw: dec.read_i32()?,
            max_damage_raw: dec.read_i32()?,
            repair_cost_per_unit_raw: dec.read_i32()?,
        };
        let metabolism = MetabolismConfigV2 {
            max_energy_raw: dec.read_i64()?,
            max_nutrients_raw: dec.read_i64()?,
            max_fuel_raw: dec.read_i64()?,
            max_biomass_raw: dec.read_i64()?,
            max_membrane_raw: dec.read_i64()?,
            max_detritus_raw: dec.read_i64()?,
            max_toxin_raw: dec.read_i64()?,
            start_energy_raw: dec.read_i64()?,
            start_nutrients_raw: dec.read_i64()?,
            start_fuel_raw: dec.read_i64()?,
            start_biomass_raw: dec.read_i64()?,
            start_membrane_raw: dec.read_i64()?,
            start_detritus_raw: dec.read_i64()?,
            start_toxin_raw: dec.read_i64()?,
        };
        let vm = VmConfigV2 {
            instructions_per_tick: dec.read_u32()?,
            max_actions_per_tick: dec.read_u32()?,
            gene_activation_base_cost: dec.read_i32()?,
            fault_cost: dec.read_i32()?,
            costs: read_i32_vec(&mut dec, V2_VM_COST_COUNT, "vm.costs")?,
            trace_capacity: dec.read_u32()?,
        };
        let physics = decode_physics_config(&mut dec)?;
        let morphogenesis = MorphogenesisConfigV2 {
            version: dec.read_u16()?,
            physics: decode_physics_config(&mut dec)?,
            attach_max_distance_factor_raw: dec.read_i32()?,
            attach_intent_window_ticks: dec.read_u64()?,
            bond_creation_energy_per_side_raw: dec.read_i32()?,
            bond_creation_matter_per_side_raw: dec.read_i32()?,
            bond_upkeep_energy_per_side_raw: dec.read_i32()?,
            bond_upkeep_interval_ticks: dec.read_u64()?,
            division_spawn_gap_raw: dec.read_i32()?,
        };
        let mechanics = MechanicsConfigV2 {
            move_base_cost_raw: dec.read_i32()?,
            move_per_unit_cost_raw: dec.read_i32()?,
            move_max_distance_raw: dec.read_i32()?,
            rotate_cost_raw: dec.read_i32()?,
            thrust_base_cost_raw: dec.read_i32()?,
            thrust_per_force_cost_raw: dec.read_i32()?,
            thrust_max_force_raw: dec.read_i32()?,
            emit_base_cost_raw: dec.read_i32()?,
            emit_per_strength_cost_raw: dec.read_i32()?,
            emit_max_strength_raw: dec.read_i32()?,
            transfer_cost_raw: dec.read_i32()?,
            hgt_exchange_cost_raw: dec.read_i32()?,
            hgt_integrate_cost_raw: dec.read_i32()?,
            hgt_contact_factor_raw: dec.read_i32()?,
            partner_search_radius_raw: dec.read_i32()?,
        };
        let offspring = OffspringConfigV2 {
            mutation_enabled: dec.read_bool()?,
            mutation_rate_ppm: dec.read_u32()?,
        };
        let metrics_max_rows = read_opt_u64(&mut dec)?;
        let signaling = if dec.remaining() > 0 {
            let extension_version = dec.read_u8()?;
            if extension_version == 0 {
                // Preserve strict trailing-byte rejection for legacy/unknown
                // payload padding (zero is never a valid extension marker).
                return Err(ProtocolError::TrailingBytes(dec.remaining() + 1));
            }
            if extension_version != 1 {
                return Err(ProtocolError::InvalidPayload(format!(
                    "unsupported v2 world config extension version {extension_version}"
                )));
            }
            Some(SignalingConfigV2::decode_from(&mut dec)?)
        } else {
            None
        };
        dec.finish()?;
        let value = Self {
            world_id,
            isa_version,
            ruleset_version,
            ruleset_hash,
            determinism_profile,
            geometry,
            seed,
            initial_cells,
            max_cells,
            initial_spacing_raw,
            light_uniform_raw,
            light_gradient_raw_per_cell,
            light_gradient,
            light_cycle,
            nutrients_uniform_raw,
            nutrient_patches,
            toxins_uniform_raw,
            temperature_uniform_raw,
            initial_fuel_raw_per_cell,
            initial_detritus_raw_per_cell,
            chemistry,
            cadence,
            cell,
            metabolism,
            vm,
            physics,
            morphogenesis,
            mechanics,
            offspring,
            metrics_max_rows,
            signaling,
        };
        value.validate()?;
        Ok(value)
    }
}

fn encode_physics_config(enc: &mut Encoder, p: &PhysicsConfigV2) {
    enc.write_u16(p.version);
    enc.write_u16(p.solver_version);
    enc.write_u32(p.tick_hz);
    enc.write_i32(p.base_radius_raw);
    enc.write_i32(p.base_structural_mass_raw);
    enc.write_i32(p.min_radius_raw);
    enc.write_i32(p.max_radius_raw);
    enc.write_i32(p.min_mass_raw);
    enc.write_i32(p.structural_mass_divisor_raw);
    enc.write_i32(p.contact_stiffness_raw);
    enc.write_i32(p.contact_damping_raw);
    enc.write_i32(p.bond_stiffness_raw);
    enc.write_i32(p.bond_damping_raw);
    enc.write_i32(p.drag_raw);
    enc.write_i32(p.max_speed_raw);
    enc.write_i32(p.max_acceleration_raw);
    enc.write_u8(p.max_bonds_per_cell);
    enc.write_i32(p.neighbor_search_radius_raw);
    enc.write_i32(p.bond_overstrain_ratio_raw);
    enc.write_u32(p.bond_overstrain_ticks);
    enc.write_i32(p.bond_rupture_ratio_raw);
}

fn decode_physics_config(dec: &mut Decoder<'_>) -> Result<PhysicsConfigV2, ProtocolError> {
    Ok(PhysicsConfigV2 {
        version: dec.read_u16()?,
        solver_version: dec.read_u16()?,
        tick_hz: dec.read_u32()?,
        base_radius_raw: dec.read_i32()?,
        base_structural_mass_raw: dec.read_i32()?,
        min_radius_raw: dec.read_i32()?,
        max_radius_raw: dec.read_i32()?,
        min_mass_raw: dec.read_i32()?,
        structural_mass_divisor_raw: dec.read_i32()?,
        contact_stiffness_raw: dec.read_i32()?,
        contact_damping_raw: dec.read_i32()?,
        bond_stiffness_raw: dec.read_i32()?,
        bond_damping_raw: dec.read_i32()?,
        drag_raw: dec.read_i32()?,
        max_speed_raw: dec.read_i32()?,
        max_acceleration_raw: dec.read_i32()?,
        max_bonds_per_cell: dec.read_u8()?,
        neighbor_search_radius_raw: dec.read_i32()?,
        bond_overstrain_ratio_raw: dec.read_i32()?,
        bond_overstrain_ticks: dec.read_u32()?,
        bond_rupture_ratio_raw: dec.read_i32()?,
    })
}

// ---------------------------------------------------------------------------
// Scheduler / runtime queue DTOs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SimCountersV2 {
    pub ticks_stepped: u64,
    pub births: u64,
    pub deaths: u64,
    pub replication_starts: u64,
    pub replication_rejections: u64,
    pub division_attempts: u64,
    pub division_rejections: u64,
    pub mutation_events: u64,
    pub last_birth_tick: Option<u64>,
    pub last_death_tick: Option<u64>,
    pub vm_ticks: u64,
    pub vm_instructions: u64,
    pub vm_faults: u64,
    pub vm_energy_spent_raw: i64,
    pub action_envelopes: u64,
    pub action_rejected: u64,
    pub replication_energy_spent_raw: i64,
    pub division_energy_spent_raw: i64,
    pub maintenance_paid_raw: i64,
    pub metabolic_applied: u64,
    pub metabolic_rejected: u64,
    pub metabolic_deduplicated: u64,
    pub unsupported_actions: u64,
    pub moves: u64,
    pub rotates: u64,
    pub thrusts: u64,
    pub attach_requests: u64,
    pub attaches: u64,
    pub attach_rejections: u64,
    pub detaches: u64,
    pub transfers: u64,
    pub emits: u64,
    pub receives: u64,
    pub repairs: u64,
    pub hgt_exchanges: u64,
    pub hgt_integrations: u64,
    pub hgt_rejections: u64,
    pub bond_upkeep_charged: u64,
    pub bond_upkeep_ruptures: u64,
    pub move_energy_spent_raw: i64,
    pub rotate_energy_spent_raw: i64,
    pub thrust_energy_spent_raw: i64,
    pub attach_energy_spent_raw: i64,
    pub transfer_energy_spent_raw: i64,
    pub emit_energy_spent_raw: i64,
    pub repair_energy_spent_raw: i64,
    pub hgt_energy_spent_raw: i64,
    pub bond_upkeep_energy_spent_raw: i64,
    pub chemistry_steps: u64,
    pub metabolism_steps: u64,
    pub evolution_steps: u64,
    pub physics_steps: u64,
    pub stats_samples: u64,
    pub physics_heat_raw: i64,
}

impl SimCountersV2 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u64(self.ticks_stepped);
        enc.write_u64(self.births);
        enc.write_u64(self.deaths);
        enc.write_u64(self.replication_starts);
        enc.write_u64(self.replication_rejections);
        enc.write_u64(self.division_attempts);
        enc.write_u64(self.division_rejections);
        enc.write_u64(self.mutation_events);
        write_opt_u64(enc, self.last_birth_tick);
        write_opt_u64(enc, self.last_death_tick);
        enc.write_u64(self.vm_ticks);
        enc.write_u64(self.vm_instructions);
        enc.write_u64(self.vm_faults);
        enc.write_i64(self.vm_energy_spent_raw);
        enc.write_u64(self.action_envelopes);
        enc.write_u64(self.action_rejected);
        enc.write_i64(self.replication_energy_spent_raw);
        enc.write_i64(self.division_energy_spent_raw);
        enc.write_i64(self.maintenance_paid_raw);
        enc.write_u64(self.metabolic_applied);
        enc.write_u64(self.metabolic_rejected);
        enc.write_u64(self.metabolic_deduplicated);
        enc.write_u64(self.unsupported_actions);
        enc.write_u64(self.moves);
        enc.write_u64(self.rotates);
        enc.write_u64(self.thrusts);
        enc.write_u64(self.attach_requests);
        enc.write_u64(self.attaches);
        enc.write_u64(self.attach_rejections);
        enc.write_u64(self.detaches);
        enc.write_u64(self.transfers);
        enc.write_u64(self.emits);
        enc.write_u64(self.receives);
        enc.write_u64(self.repairs);
        enc.write_u64(self.hgt_exchanges);
        enc.write_u64(self.hgt_integrations);
        enc.write_u64(self.hgt_rejections);
        enc.write_u64(self.bond_upkeep_charged);
        enc.write_u64(self.bond_upkeep_ruptures);
        enc.write_i64(self.move_energy_spent_raw);
        enc.write_i64(self.rotate_energy_spent_raw);
        enc.write_i64(self.thrust_energy_spent_raw);
        enc.write_i64(self.attach_energy_spent_raw);
        enc.write_i64(self.transfer_energy_spent_raw);
        enc.write_i64(self.emit_energy_spent_raw);
        enc.write_i64(self.repair_energy_spent_raw);
        enc.write_i64(self.hgt_energy_spent_raw);
        enc.write_i64(self.bond_upkeep_energy_spent_raw);
        enc.write_u64(self.chemistry_steps);
        enc.write_u64(self.metabolism_steps);
        enc.write_u64(self.evolution_steps);
        enc.write_u64(self.physics_steps);
        enc.write_u64(self.stats_samples);
        enc.write_i64(self.physics_heat_raw);
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            ticks_stepped: dec.read_u64()?,
            births: dec.read_u64()?,
            deaths: dec.read_u64()?,
            replication_starts: dec.read_u64()?,
            replication_rejections: dec.read_u64()?,
            division_attempts: dec.read_u64()?,
            division_rejections: dec.read_u64()?,
            mutation_events: dec.read_u64()?,
            last_birth_tick: read_opt_u64(dec)?,
            last_death_tick: read_opt_u64(dec)?,
            vm_ticks: dec.read_u64()?,
            vm_instructions: dec.read_u64()?,
            vm_faults: dec.read_u64()?,
            vm_energy_spent_raw: dec.read_i64()?,
            action_envelopes: dec.read_u64()?,
            action_rejected: dec.read_u64()?,
            replication_energy_spent_raw: dec.read_i64()?,
            division_energy_spent_raw: dec.read_i64()?,
            maintenance_paid_raw: dec.read_i64()?,
            metabolic_applied: dec.read_u64()?,
            metabolic_rejected: dec.read_u64()?,
            metabolic_deduplicated: dec.read_u64()?,
            unsupported_actions: dec.read_u64()?,
            moves: dec.read_u64()?,
            rotates: dec.read_u64()?,
            thrusts: dec.read_u64()?,
            attach_requests: dec.read_u64()?,
            attaches: dec.read_u64()?,
            attach_rejections: dec.read_u64()?,
            detaches: dec.read_u64()?,
            transfers: dec.read_u64()?,
            emits: dec.read_u64()?,
            receives: dec.read_u64()?,
            repairs: dec.read_u64()?,
            hgt_exchanges: dec.read_u64()?,
            hgt_integrations: dec.read_u64()?,
            hgt_rejections: dec.read_u64()?,
            bond_upkeep_charged: dec.read_u64()?,
            bond_upkeep_ruptures: dec.read_u64()?,
            move_energy_spent_raw: dec.read_i64()?,
            rotate_energy_spent_raw: dec.read_i64()?,
            thrust_energy_spent_raw: dec.read_i64()?,
            attach_energy_spent_raw: dec.read_i64()?,
            transfer_energy_spent_raw: dec.read_i64()?,
            emit_energy_spent_raw: dec.read_i64()?,
            repair_energy_spent_raw: dec.read_i64()?,
            hgt_energy_spent_raw: dec.read_i64()?,
            bond_upkeep_energy_spent_raw: dec.read_i64()?,
            chemistry_steps: dec.read_u64()?,
            metabolism_steps: dec.read_u64()?,
            evolution_steps: dec.read_u64()?,
            physics_steps: dec.read_u64()?,
            stats_samples: dec.read_u64()?,
            physics_heat_raw: dec.read_i64()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionIntentV2 {
    Move {
        heading: i32,
        distance: i32,
    },
    Rotate {
        delta: i32,
    },
    Thrust {
        force: i32,
    },
    Absorb {
        channel: u8,
        amount: i32,
    },
    Synthesize {
        product: u8,
        amount: i32,
    },
    Convert {
        from: u8,
        to: u8,
        amount: i32,
    },
    Emit {
        channel: u8,
        strength: i32,
    },
    Receive {
        slot: u8,
    },
    Attach {
        target: i32,
    },
    Detach {
        target: i32,
    },
    Transfer {
        substance: u8,
        amount: i32,
        target: i32,
    },
    Replicate,
    Divide,
    Express {
        gene: u16,
    },
    Silence {
        gene: u16,
    },
    Repair {
        amount: i32,
    },
    Reinforce {
        amount: i32,
    },
    Digest {
        target: i32,
        amount: i32,
    },
    Puncture {
        target: i32,
    },
    Exchange {
        partner: i32,
    },
    Integrate {
        locus: u16,
    },
}

impl ActionIntentV2 {
    fn encode_into(&self, enc: &mut Encoder) {
        match *self {
            Self::Move { heading, distance } => {
                enc.write_u8(0);
                enc.write_i32(heading);
                enc.write_i32(distance);
            }
            Self::Rotate { delta } => {
                enc.write_u8(1);
                enc.write_i32(delta);
            }
            Self::Thrust { force } => {
                enc.write_u8(2);
                enc.write_i32(force);
            }
            Self::Absorb { channel, amount } => {
                enc.write_u8(3);
                enc.write_u8(channel);
                enc.write_i32(amount);
            }
            Self::Synthesize { product, amount } => {
                enc.write_u8(4);
                enc.write_u8(product);
                enc.write_i32(amount);
            }
            Self::Convert { from, to, amount } => {
                enc.write_u8(5);
                enc.write_u8(from);
                enc.write_u8(to);
                enc.write_i32(amount);
            }
            Self::Emit { channel, strength } => {
                enc.write_u8(6);
                enc.write_u8(channel);
                enc.write_i32(strength);
            }
            Self::Receive { slot } => {
                enc.write_u8(7);
                enc.write_u8(slot);
            }
            Self::Attach { target } => {
                enc.write_u8(8);
                enc.write_i32(target);
            }
            Self::Detach { target } => {
                enc.write_u8(9);
                enc.write_i32(target);
            }
            Self::Transfer {
                substance,
                amount,
                target,
            } => {
                enc.write_u8(10);
                enc.write_u8(substance);
                enc.write_i32(amount);
                enc.write_i32(target);
            }
            Self::Replicate => enc.write_u8(11),
            Self::Divide => enc.write_u8(12),
            Self::Express { gene } => {
                enc.write_u8(13);
                enc.write_u16(gene);
            }
            Self::Silence { gene } => {
                enc.write_u8(14);
                enc.write_u16(gene);
            }
            Self::Repair { amount } => {
                enc.write_u8(15);
                enc.write_i32(amount);
            }
            Self::Reinforce { amount } => {
                enc.write_u8(16);
                enc.write_i32(amount);
            }
            Self::Digest { target, amount } => {
                enc.write_u8(17);
                enc.write_i32(target);
                enc.write_i32(amount);
            }
            Self::Puncture { target } => {
                enc.write_u8(18);
                enc.write_i32(target);
            }
            Self::Exchange { partner } => {
                enc.write_u8(19);
                enc.write_i32(partner);
            }
            Self::Integrate { locus } => {
                enc.write_u8(20);
                enc.write_u16(locus);
            }
        }
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(match dec.read_u8()? {
            0 => Self::Move {
                heading: dec.read_i32()?,
                distance: dec.read_i32()?,
            },
            1 => Self::Rotate {
                delta: dec.read_i32()?,
            },
            2 => Self::Thrust {
                force: dec.read_i32()?,
            },
            3 => Self::Absorb {
                channel: dec.read_u8()?,
                amount: dec.read_i32()?,
            },
            4 => Self::Synthesize {
                product: dec.read_u8()?,
                amount: dec.read_i32()?,
            },
            5 => Self::Convert {
                from: dec.read_u8()?,
                to: dec.read_u8()?,
                amount: dec.read_i32()?,
            },
            6 => Self::Emit {
                channel: dec.read_u8()?,
                strength: dec.read_i32()?,
            },
            7 => Self::Receive {
                slot: dec.read_u8()?,
            },
            8 => Self::Attach {
                target: dec.read_i32()?,
            },
            9 => Self::Detach {
                target: dec.read_i32()?,
            },
            10 => Self::Transfer {
                substance: dec.read_u8()?,
                amount: dec.read_i32()?,
                target: dec.read_i32()?,
            },
            11 => Self::Replicate,
            12 => Self::Divide,
            13 => Self::Express {
                gene: dec.read_u16()?,
            },
            14 => Self::Silence {
                gene: dec.read_u16()?,
            },
            15 => Self::Repair {
                amount: dec.read_i32()?,
            },
            16 => Self::Reinforce {
                amount: dec.read_i32()?,
            },
            17 => Self::Digest {
                target: dec.read_i32()?,
                amount: dec.read_i32()?,
            },
            18 => Self::Puncture {
                target: dec.read_i32()?,
            },
            19 => Self::Exchange {
                partner: dec.read_i32()?,
            },
            20 => Self::Integrate {
                locus: dec.read_u16()?,
            },
            other => {
                return Err(ProtocolError::InvalidEnumValue {
                    name: "ActionIntentV2",
                    value: other as u64,
                });
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionEnvelopeV2 {
    pub tick: u64,
    pub phase: u8,
    pub source_cell: u64,
    pub source_gene_reference: Option<u16>,
    pub source_instruction_address: Option<u16>,
    pub action_ordinal: u16,
    pub intent: ActionIntentV2,
    pub reservation_ref: Option<u64>,
}

impl ActionEnvelopeV2 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u64(self.tick);
        enc.write_u8(self.phase);
        enc.write_u64(self.source_cell);
        write_opt_u16(enc, self.source_gene_reference);
        write_opt_u16(enc, self.source_instruction_address);
        enc.write_u16(self.action_ordinal);
        self.intent.encode_into(enc);
        write_opt_u64(enc, self.reservation_ref);
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            tick: dec.read_u64()?,
            phase: dec.read_u8()?,
            source_cell: dec.read_u64()?,
            source_gene_reference: read_opt_u16(dec)?,
            source_instruction_address: read_opt_u16(dec)?,
            action_ordinal: dec.read_u16()?,
            intent: ActionIntentV2::decode_from(dec)?,
            reservation_ref: read_opt_u64(dec)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingActionsV2 {
    pub cell_id: u64,
    pub envelopes: Vec<ActionEnvelopeV2>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingAttachV2 {
    pub cell_id: u64,
    pub partner_cell_id: u64,
    pub tick: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingHgtV2 {
    pub cell_id: u64,
    pub donor_genome_id: u64,
    pub donor_cell_id: u64,
    pub tick: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeadingV2 {
    pub cell_id: u64,
    pub heading_raw: i32,
}

/// Scheduler/runtime queues, counters, RNG, audit ledger and pending state
/// (kind `SchedulerState`, v2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulerStateV2 {
    pub tick: u64,
    pub sim_time_q32_32: i64,
    pub sim_state_hash: Digest,
    pub counters: SimCountersV2,
    pub initial_matter_raw: i64,
    pub initial_energy_pool_raw: i64,
    pub heat_raw: i64,
    pub external_energy_input_raw: i64,
    pub matter_decay_sink_raw: i64,
    pub pending_metabolic: Vec<PendingActionsV2>,
    pub divide_requests: Vec<u64>,
    pub headings: Vec<HeadingV2>,
    pub pending_attach: Vec<PendingAttachV2>,
    pub pending_hgt: Vec<PendingHgtV2>,
}

impl SchedulerStateV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::SchedulerState
    }

    pub fn logical_key(&self) -> Vec<u8> {
        Vec::new()
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        ensure_strictly_sorted_by(&self.pending_metabolic, |p| p.cell_id, "pending_metabolic")?;
        for pending in &self.pending_metabolic {
            if pending.envelopes.len() > V2_MAX_ACTIONS_PER_CELL {
                return Err(ProtocolError::LengthLimitExceeded {
                    field: "pending_metabolic.envelopes",
                    actual: pending.envelopes.len() as u64,
                    limit: V2_MAX_ACTIONS_PER_CELL as u64,
                });
            }
        }
        ensure_strictly_sorted_by(&self.divide_requests, |id| *id, "divide_requests")?;
        ensure_strictly_sorted_by(&self.headings, |h| h.cell_id, "headings")?;
        ensure_strictly_sorted_by(&self.pending_attach, |p| p.cell_id, "pending_attach")?;
        ensure_strictly_sorted_by(&self.pending_hgt, |p| p.cell_id, "pending_hgt")?;
        Ok(())
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut enc = Encoder::with_capacity(512);
        write_version(&mut enc);
        enc.write_u64(self.tick);
        enc.write_i64(self.sim_time_q32_32);
        enc.write_digest(&self.sim_state_hash);
        self.counters.encode_into(&mut enc);
        enc.write_i64(self.initial_matter_raw);
        enc.write_i64(self.initial_energy_pool_raw);
        enc.write_i64(self.heat_raw);
        enc.write_i64(self.external_energy_input_raw);
        enc.write_i64(self.matter_decay_sink_raw);
        enc.write_count_u32(
            self.pending_metabolic.len(),
            V2_MAX_PENDING_CELLS,
            "pending_metabolic",
        )?;
        for pending in &self.pending_metabolic {
            enc.write_u64(pending.cell_id);
            enc.write_count_u32(
                pending.envelopes.len(),
                V2_MAX_ACTIONS_PER_CELL,
                "pending_metabolic.envelopes",
            )?;
            for envelope in &pending.envelopes {
                envelope.encode_into(&mut enc);
            }
        }
        write_u64_vec(&mut enc, &self.divide_requests, "divide_requests")?;
        enc.write_count_u32(self.headings.len(), V2_MAX_PENDING_ENTRIES, "headings")?;
        for heading in &self.headings {
            enc.write_u64(heading.cell_id);
            enc.write_i32(heading.heading_raw);
        }
        enc.write_count_u32(
            self.pending_attach.len(),
            V2_MAX_PENDING_ENTRIES,
            "pending_attach",
        )?;
        for attach in &self.pending_attach {
            enc.write_u64(attach.cell_id);
            enc.write_u64(attach.partner_cell_id);
            enc.write_u64(attach.tick);
        }
        enc.write_count_u32(
            self.pending_hgt.len(),
            V2_MAX_PENDING_ENTRIES,
            "pending_hgt",
        )?;
        for hgt in &self.pending_hgt {
            enc.write_u64(hgt.cell_id);
            enc.write_u64(hgt.donor_genome_id);
            enc.write_u64(hgt.donor_cell_id);
            enc.write_u64(hgt.tick);
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let tick = dec.read_u64()?;
        let sim_time_q32_32 = dec.read_i64()?;
        let sim_state_hash = dec.read_digest()?;
        let counters = SimCountersV2::decode_from(&mut dec)?;
        let initial_matter_raw = dec.read_i64()?;
        let initial_energy_pool_raw = dec.read_i64()?;
        let heat_raw = dec.read_i64()?;
        let external_energy_input_raw = dec.read_i64()?;
        let matter_decay_sink_raw = dec.read_i64()?;
        let pending_count = dec.read_count_u32(V2_MAX_PENDING_CELLS, "pending_metabolic")?;
        dec.ensure_remaining(pending_count.saturating_mul(8))?;
        let mut pending_metabolic = Vec::with_capacity(pending_count);
        for _ in 0..pending_count {
            let cell_id = dec.read_u64()?;
            let env_count = dec.read_count_u32(V2_MAX_ACTIONS_PER_CELL, "pending_envelopes")?;
            dec.ensure_remaining(env_count.saturating_mul(8))?;
            let mut envelopes = Vec::with_capacity(env_count);
            for _ in 0..env_count {
                envelopes.push(ActionEnvelopeV2::decode_from(&mut dec)?);
            }
            pending_metabolic.push(PendingActionsV2 { cell_id, envelopes });
        }
        let divide_requests = read_u64_vec(&mut dec, V2_MAX_PENDING_ENTRIES, "divide_requests")?;
        let heading_count = dec.read_count_u32(V2_MAX_PENDING_ENTRIES, "headings")?;
        dec.ensure_remaining(heading_count.saturating_mul(12))?;
        let mut headings = Vec::with_capacity(heading_count);
        for _ in 0..heading_count {
            headings.push(HeadingV2 {
                cell_id: dec.read_u64()?,
                heading_raw: dec.read_i32()?,
            });
        }
        let attach_count = dec.read_count_u32(V2_MAX_PENDING_ENTRIES, "pending_attach")?;
        dec.ensure_remaining(attach_count.saturating_mul(24))?;
        let mut pending_attach = Vec::with_capacity(attach_count);
        for _ in 0..attach_count {
            pending_attach.push(PendingAttachV2 {
                cell_id: dec.read_u64()?,
                partner_cell_id: dec.read_u64()?,
                tick: dec.read_u64()?,
            });
        }
        let hgt_count = dec.read_count_u32(V2_MAX_PENDING_ENTRIES, "pending_hgt")?;
        dec.ensure_remaining(hgt_count.saturating_mul(32))?;
        let mut pending_hgt = Vec::with_capacity(hgt_count);
        for _ in 0..hgt_count {
            pending_hgt.push(PendingHgtV2 {
                cell_id: dec.read_u64()?,
                donor_genome_id: dec.read_u64()?,
                donor_cell_id: dec.read_u64()?,
                tick: dec.read_u64()?,
            });
        }
        dec.finish()?;
        let value = Self {
            tick,
            sim_time_q32_32,
            sim_state_hash,
            counters,
            initial_matter_raw,
            initial_energy_pool_raw,
            heat_raw,
            external_energy_input_raw,
            matter_decay_sink_raw,
            pending_metabolic,
            divide_requests,
            headings,
            pending_attach,
            pending_hgt,
        };
        value.validate()?;
        Ok(value)
    }
}

// ---------------------------------------------------------------------------
// Cells / VM / bonds / physics
// ---------------------------------------------------------------------------

/// Cell lifecycle state with stable variant tags and full reservation/timer data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellLifecycleV2 {
    Active,
    Replicating {
        started_tick: u64,
        genome_len_instructions: u32,
        duration_ticks: u32,
        elapsed_ticks: u32,
        reserved_b_raw: i32,
        reserved_m_raw: i32,
    },
    ReadyToDivide {
        started_tick: u64,
        ready_tick: u64,
        expires_tick: u64,
        genome_len_instructions: u32,
        duration_ticks: u32,
        reserved_b_raw: i32,
        reserved_m_raw: i32,
    },
    Dead {
        cause: u8,
    },
}

impl CellLifecycleV2 {
    fn encode_into(&self, enc: &mut Encoder) {
        match *self {
            Self::Active => enc.write_u8(0),
            Self::Replicating {
                started_tick,
                genome_len_instructions,
                duration_ticks,
                elapsed_ticks,
                reserved_b_raw,
                reserved_m_raw,
            } => {
                enc.write_u8(1);
                enc.write_u64(started_tick);
                enc.write_u32(genome_len_instructions);
                enc.write_u32(duration_ticks);
                enc.write_u32(elapsed_ticks);
                enc.write_i32(reserved_b_raw);
                enc.write_i32(reserved_m_raw);
            }
            Self::ReadyToDivide {
                started_tick,
                ready_tick,
                expires_tick,
                genome_len_instructions,
                duration_ticks,
                reserved_b_raw,
                reserved_m_raw,
            } => {
                enc.write_u8(2);
                enc.write_u64(started_tick);
                enc.write_u64(ready_tick);
                enc.write_u64(expires_tick);
                enc.write_u32(genome_len_instructions);
                enc.write_u32(duration_ticks);
                enc.write_i32(reserved_b_raw);
                enc.write_i32(reserved_m_raw);
            }
            Self::Dead { cause } => {
                enc.write_u8(3);
                enc.write_u8(cause);
            }
        }
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(match dec.read_u8()? {
            0 => Self::Active,
            1 => Self::Replicating {
                started_tick: dec.read_u64()?,
                genome_len_instructions: dec.read_u32()?,
                duration_ticks: dec.read_u32()?,
                elapsed_ticks: dec.read_u32()?,
                reserved_b_raw: dec.read_i32()?,
                reserved_m_raw: dec.read_i32()?,
            },
            2 => Self::ReadyToDivide {
                started_tick: dec.read_u64()?,
                ready_tick: dec.read_u64()?,
                expires_tick: dec.read_u64()?,
                genome_len_instructions: dec.read_u32()?,
                duration_ticks: dec.read_u32()?,
                reserved_b_raw: dec.read_i32()?,
                reserved_m_raw: dec.read_i32()?,
            },
            3 => Self::Dead {
                cause: dec.read_u8()?,
            },
            other => {
                return Err(ProtocolError::InvalidEnumValue {
                    name: "CellLifecycleV2",
                    value: other as u64,
                });
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellStateV2 {
    pub id: u64,
    pub genome: u64,
    pub position_x_raw: i32,
    pub position_y_raw: i32,
    pub velocity_x_raw: i32,
    pub velocity_y_raw: i32,
    pub radius_raw: i32,
    pub energy_raw: i32,
    pub n_raw: i32,
    pub f_raw: i32,
    pub b_raw: i32,
    pub m_raw: i32,
    pub d_raw: i32,
    pub x_raw: i32,
    pub age_ticks: u64,
    pub birth_tick: u64,
    pub birth_depth: u32,
    pub membrane_integrity_raw: i32,
    pub damage_raw: i32,
    pub light_accumulator_raw: i32,
    pub alive: bool,
    pub lifecycle: CellLifecycleV2,
    pub bond_slots: Vec<Option<u64>>,
}

impl CellStateV2 {
    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        enc.write_u64(self.id);
        enc.write_u64(self.genome);
        enc.write_i32(self.position_x_raw);
        enc.write_i32(self.position_y_raw);
        enc.write_i32(self.velocity_x_raw);
        enc.write_i32(self.velocity_y_raw);
        enc.write_i32(self.radius_raw);
        enc.write_i32(self.energy_raw);
        enc.write_i32(self.n_raw);
        enc.write_i32(self.f_raw);
        enc.write_i32(self.b_raw);
        enc.write_i32(self.m_raw);
        enc.write_i32(self.d_raw);
        enc.write_i32(self.x_raw);
        enc.write_u64(self.age_ticks);
        enc.write_u64(self.birth_tick);
        enc.write_u32(self.birth_depth);
        enc.write_i32(self.membrane_integrity_raw);
        enc.write_i32(self.damage_raw);
        enc.write_i32(self.light_accumulator_raw);
        enc.write_bool(self.alive);
        self.lifecycle.encode_into(enc);
        enc.write_count_u32(self.bond_slots.len(), V2_CELL_BOND_SLOTS, "bond_slots")?;
        for slot in &self.bond_slots {
            write_opt_u64(enc, *slot);
        }
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let id = dec.read_u64()?;
        let genome = dec.read_u64()?;
        let position_x_raw = dec.read_i32()?;
        let position_y_raw = dec.read_i32()?;
        let velocity_x_raw = dec.read_i32()?;
        let velocity_y_raw = dec.read_i32()?;
        let radius_raw = dec.read_i32()?;
        let energy_raw = dec.read_i32()?;
        let n_raw = dec.read_i32()?;
        let f_raw = dec.read_i32()?;
        let b_raw = dec.read_i32()?;
        let m_raw = dec.read_i32()?;
        let d_raw = dec.read_i32()?;
        let x_raw = dec.read_i32()?;
        let age_ticks = dec.read_u64()?;
        let birth_tick = dec.read_u64()?;
        let birth_depth = dec.read_u32()?;
        let membrane_integrity_raw = dec.read_i32()?;
        let damage_raw = dec.read_i32()?;
        let light_accumulator_raw = dec.read_i32()?;
        let alive = dec.read_bool()?;
        let lifecycle = CellLifecycleV2::decode_from(dec)?;
        let slot_count = dec.read_count_u32(V2_CELL_BOND_SLOTS, "bond_slots")?;
        if slot_count != V2_CELL_BOND_SLOTS {
            return Err(ProtocolError::InvalidPayload(format!(
                "v2 cell bond_slots length {slot_count} != {V2_CELL_BOND_SLOTS}"
            )));
        }
        dec.ensure_remaining(slot_count.saturating_mul(1))?;
        let mut bond_slots = Vec::with_capacity(slot_count);
        for _ in 0..slot_count {
            bond_slots.push(read_opt_u64(dec)?);
        }
        Ok(Self {
            id,
            genome,
            position_x_raw,
            position_y_raw,
            velocity_x_raw,
            velocity_y_raw,
            radius_raw,
            energy_raw,
            n_raw,
            f_raw,
            b_raw,
            m_raw,
            d_raw,
            x_raw,
            age_ticks,
            birth_tick,
            birth_depth,
            membrane_integrity_raw,
            damage_raw,
            light_accumulator_raw,
            alive,
            lifecycle,
            bond_slots,
        })
    }
}

/// Cell page v2: all cells sorted by `CellId` plus the allocator (kind `CellPage`, v2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellPageV2 {
    pub next_cell_id: u64,
    pub cells: Vec<CellStateV2>,
}

impl CellPageV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::CellPage
    }

    pub fn logical_key(&self) -> Vec<u8> {
        0u64.to_le_bytes().to_vec()
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        ensure_strictly_sorted_by(&self.cells, |c| c.id, "cells")?;
        if self.cells.len() > V2_MAX_CELLS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "cells",
                actual: self.cells.len() as u64,
                limit: V2_MAX_CELLS as u64,
            });
        }
        let max_id = self.cells.last().map(|c| c.id).unwrap_or(0);
        if self.next_cell_id == 0 || self.next_cell_id <= max_id {
            return Err(ProtocolError::InvalidPayload(
                "v2 cell page next_cell_id must exceed all cell ids".to_owned(),
            ));
        }
        Ok(())
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut enc = Encoder::with_capacity(256);
        write_version(&mut enc);
        enc.write_u64(self.next_cell_id);
        enc.write_count_u32(self.cells.len(), V2_MAX_CELLS, "cells")?;
        for cell in &self.cells {
            cell.encode_into(&mut enc)?;
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let next_cell_id = dec.read_u64()?;
        let count = dec.read_count_u32(V2_MAX_CELLS, "cells")?;
        dec.ensure_remaining(count.saturating_mul(100))?;
        let mut cells = Vec::with_capacity(count);
        for _ in 0..count {
            cells.push(CellStateV2::decode_from(&mut dec)?);
        }
        dec.finish()?;
        let value = Self {
            next_cell_id,
            cells,
        };
        value.validate()?;
        Ok(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CmpFlagsV2 {
    pub eq: bool,
    pub lt: bool,
    pub gt: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmStateV2 {
    pub cell_id: u64,
    pub registers: Vec<i32>,
    pub memory: Vec<u8>,
    pub ip: u32,
    pub active_gene: u16,
    pub fuel: i32,
    pub flags: CmpFlagsV2,
    pub faults: u32,
    pub last_fault: Option<u8>,
    pub halted: bool,
    pub epigenome: Vec<bool>,
    pub tick: u64,
}

impl VmStateV2 {
    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        enc.write_u64(self.cell_id);
        write_i32_vec(enc, &self.registers, "vm.registers")?;
        enc.write_len_bytes_u32(&self.memory, V2_VM_MEMORY_BYTES, "vm.memory")?;
        enc.write_u32(self.ip);
        enc.write_u16(self.active_gene);
        enc.write_i32(self.fuel);
        enc.write_bool(self.flags.eq);
        enc.write_bool(self.flags.lt);
        enc.write_bool(self.flags.gt);
        enc.write_u32(self.faults);
        match self.last_fault {
            Some(code) => {
                enc.write_option_tag(true);
                enc.write_u8(code);
            }
            None => enc.write_option_tag(false),
        }
        enc.write_bool(self.halted);
        write_bool_vec(enc, &self.epigenome, "vm.epigenome")?;
        enc.write_u64(self.tick);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let cell_id = dec.read_u64()?;
        let registers = read_i32_vec(dec, V2_VM_REGISTER_COUNT, "vm.registers")?;
        if registers.len() != V2_VM_REGISTER_COUNT {
            return Err(ProtocolError::InvalidPayload(
                "v2 vm register count mismatch".to_owned(),
            ));
        }
        let memory = dec
            .read_len_bytes_u32(V2_VM_MEMORY_BYTES, "vm.memory")?
            .to_vec();
        if memory.len() != V2_VM_MEMORY_BYTES {
            return Err(ProtocolError::InvalidPayload(
                "v2 vm memory length mismatch".to_owned(),
            ));
        }
        let ip = dec.read_u32()?;
        let active_gene = dec.read_u16()?;
        let fuel = dec.read_i32()?;
        let flags = CmpFlagsV2 {
            eq: dec.read_bool()?,
            lt: dec.read_bool()?,
            gt: dec.read_bool()?,
        };
        let faults = dec.read_u32()?;
        let last_fault = if dec.read_option_tag()? {
            let code = dec.read_u8()?;
            if code > 4 {
                return Err(ProtocolError::InvalidEnumValue {
                    name: "FaultKind",
                    value: code as u64,
                });
            }
            Some(code)
        } else {
            None
        };
        let halted = dec.read_bool()?;
        let epigenome = read_bool_vec(dec, V2_MAX_GENOME_BYTES, "vm.epigenome")?;
        let tick = dec.read_u64()?;
        Ok(Self {
            cell_id,
            registers,
            memory,
            ip,
            active_gene,
            fuel,
            flags,
            faults,
            last_fault,
            halted,
            epigenome,
            tick,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmPageV2 {
    pub states: Vec<VmStateV2>,
}

impl VmPageV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::VmPage
    }

    pub fn logical_key(&self) -> Vec<u8> {
        0u64.to_le_bytes().to_vec()
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        ensure_strictly_sorted_by(&self.states, |s| s.cell_id, "vm_states")?;
        let mut enc = Encoder::with_capacity(256);
        write_version(&mut enc);
        enc.write_count_u32(self.states.len(), V2_MAX_CELLS, "vm_states")?;
        for state in &self.states {
            state.encode_into(&mut enc)?;
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let count = dec.read_count_u32(V2_MAX_CELLS, "vm_states")?;
        dec.ensure_remaining(count.saturating_mul(64))?;
        let mut states = Vec::with_capacity(count);
        for _ in 0..count {
            states.push(VmStateV2::decode_from(&mut dec)?);
        }
        dec.finish()?;
        ensure_strictly_sorted_by(&states, |s| s.cell_id, "vm_states")?;
        Ok(Self { states })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BondStateV2 {
    pub bond_id: u64,
    pub cell_a: u64,
    pub cell_b: u64,
    pub slot_a: u8,
    pub slot_b: u8,
    pub rest_length_raw: i32,
    pub stiffness_raw: i32,
    pub damping_raw: i32,
    pub strain_ticks: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BondPageV2 {
    pub next_bond_id: u64,
    pub bonds: Vec<BondStateV2>,
}

impl BondPageV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::BondPage
    }

    pub fn logical_key(&self) -> Vec<u8> {
        0u64.to_le_bytes().to_vec()
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        ensure_strictly_sorted_by(&self.bonds, |b| b.bond_id, "bonds")?;
        if self.bonds.len() > V2_MAX_BONDS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "bonds",
                actual: self.bonds.len() as u64,
                limit: V2_MAX_BONDS as u64,
            });
        }
        for bond in &self.bonds {
            if bond.cell_a >= bond.cell_b {
                return Err(ProtocolError::InvalidPayload(
                    "v2 bond endpoints must be canonical cell_a < cell_b".to_owned(),
                ));
            }
        }
        let max_id = self.bonds.last().map(|b| b.bond_id).unwrap_or(0);
        if self.next_bond_id == 0 || self.next_bond_id <= max_id {
            return Err(ProtocolError::InvalidPayload(
                "v2 bond page next_bond_id must exceed all bond ids".to_owned(),
            ));
        }
        Ok(())
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut enc = Encoder::with_capacity(128);
        write_version(&mut enc);
        enc.write_u64(self.next_bond_id);
        enc.write_count_u32(self.bonds.len(), V2_MAX_BONDS, "bonds")?;
        for bond in &self.bonds {
            enc.write_u64(bond.bond_id);
            enc.write_u64(bond.cell_a);
            enc.write_u64(bond.cell_b);
            enc.write_u8(bond.slot_a);
            enc.write_u8(bond.slot_b);
            enc.write_i32(bond.rest_length_raw);
            enc.write_i32(bond.stiffness_raw);
            enc.write_i32(bond.damping_raw);
            enc.write_u32(bond.strain_ticks);
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let next_bond_id = dec.read_u64()?;
        let count = dec.read_count_u32(V2_MAX_BONDS, "bonds")?;
        dec.ensure_remaining(count.saturating_mul(54))?;
        let mut bonds = Vec::with_capacity(count);
        for _ in 0..count {
            bonds.push(BondStateV2 {
                bond_id: dec.read_u64()?,
                cell_a: dec.read_u64()?,
                cell_b: dec.read_u64()?,
                slot_a: dec.read_u8()?,
                slot_b: dec.read_u8()?,
                rest_length_raw: dec.read_i32()?,
                stiffness_raw: dec.read_i32()?,
                damping_raw: dec.read_i32()?,
                strain_ticks: dec.read_u32()?,
            });
        }
        dec.finish()?;
        let value = Self {
            next_bond_id,
            bonds,
        };
        value.validate()?;
        Ok(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicsRemaindersV2 {
    pub pos_x: u32,
    pub pos_y: u32,
    pub vel_x: u32,
    pub vel_y: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicsBodyV2 {
    pub id: u64,
    pub pos_x_raw: i32,
    pub pos_y_raw: i32,
    pub vel_x_raw: i32,
    pub vel_y_raw: i32,
    pub radius_raw: i32,
    pub mass_raw: i32,
    pub alive: bool,
    pub remainders: PhysicsRemaindersV2,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhysicsStateV2 {
    pub solver_version: u16,
    pub bodies: Vec<PhysicsBodyV2>,
}

impl PhysicsStateV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::PhysicsState
    }

    pub fn logical_key(&self) -> Vec<u8> {
        Vec::new()
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        ensure_strictly_sorted_by(&self.bodies, |b| b.id, "physics_bodies")?;
        let mut enc = Encoder::with_capacity(128);
        write_version(&mut enc);
        enc.write_u16(self.solver_version);
        enc.write_count_u32(self.bodies.len(), V2_MAX_PHYSICS_BODIES, "physics_bodies")?;
        for body in &self.bodies {
            enc.write_u64(body.id);
            enc.write_i32(body.pos_x_raw);
            enc.write_i32(body.pos_y_raw);
            enc.write_i32(body.vel_x_raw);
            enc.write_i32(body.vel_y_raw);
            enc.write_i32(body.radius_raw);
            enc.write_i32(body.mass_raw);
            enc.write_bool(body.alive);
            enc.write_u32(body.remainders.pos_x);
            enc.write_u32(body.remainders.pos_y);
            enc.write_u32(body.remainders.vel_x);
            enc.write_u32(body.remainders.vel_y);
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let solver_version = dec.read_u16()?;
        let count = dec.read_count_u32(V2_MAX_PHYSICS_BODIES, "physics_bodies")?;
        dec.ensure_remaining(count.saturating_mul(45))?;
        let mut bodies = Vec::with_capacity(count);
        for _ in 0..count {
            bodies.push(PhysicsBodyV2 {
                id: dec.read_u64()?,
                pos_x_raw: dec.read_i32()?,
                pos_y_raw: dec.read_i32()?,
                vel_x_raw: dec.read_i32()?,
                vel_y_raw: dec.read_i32()?,
                radius_raw: dec.read_i32()?,
                mass_raw: dec.read_i32()?,
                alive: dec.read_bool()?,
                remainders: PhysicsRemaindersV2 {
                    pos_x: dec.read_u32()?,
                    pos_y: dec.read_u32()?,
                    vel_x: dec.read_u32()?,
                    vel_y: dec.read_u32()?,
                },
            });
        }
        dec.finish()?;
        ensure_strictly_sorted_by(&bodies, |b| b.id, "physics_bodies")?;
        Ok(Self {
            solver_version,
            bodies,
        })
    }
}

// ---------------------------------------------------------------------------
// Fields / chemistry / organic grids
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vec2RawV2 {
    pub x_raw: i32,
    pub y_raw: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldChannelBufferV2 {
    pub channel_index: u8,
    pub current_raw: Vec<i32>,
    pub next_raw: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldStateV2 {
    pub width: u32,
    pub height: u32,
    pub channels: Vec<FieldChannelBufferV2>,
    pub flow: Vec<Vec2RawV2>,
    pub organic_fuel: Vec<i64>,
    pub organic_detritus: Vec<i64>,
    pub chemistry_cumulative_sinks_raw: Vec<i64>,
}

impl FieldStateV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::FieldTile
    }

    pub fn logical_key(&self) -> Vec<u8> {
        Vec::new()
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        if self.width == 0 || self.height == 0 {
            return Err(ProtocolError::InvalidPayload(
                "v2 field state dimensions must be non-zero".to_owned(),
            ));
        }
        let cells = (self.width as u64)
            .checked_mul(self.height as u64)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        if cells > V2_MAX_CELLS as u64 {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "field_cells",
                actual: cells,
                limit: V2_MAX_CELLS as u64,
            });
        }
        let cells = cells as usize;
        if self.channels.len() < V2_FIELD_CHANNEL_COUNT
            || self.channels.len() > V2_MAX_FIELD_CHANNELS
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 field channel count mismatch".to_owned(),
            ));
        }
        for (index, channel) in self.channels.iter().enumerate() {
            if channel.channel_index as usize != index {
                return Err(ProtocolError::NonCanonicalOrdering("field_channels"));
            }
            if channel.current_raw.len() != cells || channel.next_raw.len() != cells {
                return Err(ProtocolError::InvalidPayload(
                    "v2 field channel length mismatch".to_owned(),
                ));
            }
        }
        if self.flow.len() != cells
            || self.organic_fuel.len() != cells
            || self.organic_detritus.len() != cells
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 field flow/organic grid length mismatch".to_owned(),
            ));
        }
        if self.chemistry_cumulative_sinks_raw.len() != self.channels.len() {
            return Err(ProtocolError::InvalidPayload(
                "v2 chemistry sink count mismatch".to_owned(),
            ));
        }
        Ok(())
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut enc = Encoder::with_capacity(1024);
        write_version(&mut enc);
        enc.write_u32(self.width);
        enc.write_u32(self.height);
        enc.write_u8(self.channels.len() as u8);
        for channel in &self.channels {
            enc.write_u8(channel.channel_index);
            write_i32_vec(&mut enc, &channel.current_raw, "field.current")?;
            write_i32_vec(&mut enc, &channel.next_raw, "field.next")?;
        }
        enc.write_count_u32(self.flow.len(), V2_MAX_CELLS, "field.flow")?;
        for value in &self.flow {
            enc.write_i32(value.x_raw);
            enc.write_i32(value.y_raw);
        }
        write_i64_vec(&mut enc, &self.organic_fuel, "organic_fuel")?;
        write_i64_vec(&mut enc, &self.organic_detritus, "organic_detritus")?;
        write_i64_vec(
            &mut enc,
            &self.chemistry_cumulative_sinks_raw,
            "chemistry_sinks",
        )?;
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let width = dec.read_u32()?;
        let height = dec.read_u32()?;
        let cell_count = (width as u64)
            .checked_mul(height as u64)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        if cell_count > V2_MAX_CELLS as u64 {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "field_cells",
                actual: cell_count,
                limit: V2_MAX_CELLS as u64,
            });
        }
        let cells = cell_count as usize;
        let channel_count = usize::from(dec.read_u8()?);
        if !(V2_FIELD_CHANNEL_COUNT..=V2_MAX_FIELD_CHANNELS).contains(&channel_count) {
            return Err(ProtocolError::InvalidPayload(
                "v2 field channel count mismatch".to_owned(),
            ));
        }
        let mut channels = Vec::with_capacity(channel_count);
        for _ in 0..channel_count {
            let channel_index = dec.read_u8()?;
            let current_raw = read_i32_vec(&mut dec, V2_MAX_CELLS, "field.current")?;
            let next_raw = read_i32_vec(&mut dec, V2_MAX_CELLS, "field.next")?;
            if current_raw.len() != cells || next_raw.len() != cells {
                return Err(ProtocolError::InvalidPayload(
                    "v2 field channel length mismatch".to_owned(),
                ));
            }
            channels.push(FieldChannelBufferV2 {
                channel_index,
                current_raw,
                next_raw,
            });
        }
        let flow_count = dec.read_count_u32(V2_MAX_CELLS, "field.flow")?;
        if flow_count != cells {
            return Err(ProtocolError::InvalidPayload(
                "v2 field flow length mismatch".to_owned(),
            ));
        }
        dec.ensure_remaining(flow_count.saturating_mul(8))?;
        let mut flow = Vec::with_capacity(flow_count);
        for _ in 0..flow_count {
            flow.push(Vec2RawV2 {
                x_raw: dec.read_i32()?,
                y_raw: dec.read_i32()?,
            });
        }
        let organic_fuel = read_i64_vec(&mut dec, V2_MAX_CELLS, "organic_fuel")?;
        let organic_detritus = read_i64_vec(&mut dec, V2_MAX_CELLS, "organic_detritus")?;
        let chemistry_cumulative_sinks_raw =
            read_i64_vec(&mut dec, V2_MAX_FIELD_CHANNELS, "chemistry_sinks")?;
        dec.finish()?;
        let value = Self {
            width,
            height,
            channels,
            flow,
            organic_fuel,
            organic_detritus,
            chemistry_cumulative_sinks_raw,
        };
        value.validate()?;
        Ok(value)
    }
}

// ---------------------------------------------------------------------------
// Genomes / RNG / lineage / organisms / replay
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenomeEntryV2 {
    pub id: u64,
    pub digest: [u8; 32],
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenomeStoreV2 {
    pub next_id: u64,
    pub entries: Vec<GenomeEntryV2>,
}

impl GenomeStoreV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::Genome
    }

    pub fn logical_key(&self) -> Vec<u8> {
        Vec::new()
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        ensure_strictly_sorted_by(&self.entries, |g| g.id, "genomes")?;
        if self.entries.len() > V2_MAX_GENOMES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "genomes",
                actual: self.entries.len() as u64,
                limit: V2_MAX_GENOMES as u64,
            });
        }
        let max_id = self.entries.last().map(|g| g.id).unwrap_or(0);
        if self.next_id == 0 || self.next_id <= max_id {
            return Err(ProtocolError::InvalidPayload(
                "v2 genome store next_id must exceed all genome ids".to_owned(),
            ));
        }
        for entry in &self.entries {
            if entry.id == 0 {
                return Err(ProtocolError::InvalidPayload(
                    "v2 genome id 0 is reserved".to_owned(),
                ));
            }
            if entry.bytes.len() > V2_MAX_GENOME_BYTES {
                return Err(ProtocolError::LengthLimitExceeded {
                    field: "genome.bytes",
                    actual: entry.bytes.len() as u64,
                    limit: V2_MAX_GENOME_BYTES as u64,
                });
            }
        }
        Ok(())
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut enc = Encoder::with_capacity(256);
        write_version(&mut enc);
        enc.write_u64(self.next_id);
        enc.write_count_u32(self.entries.len(), V2_MAX_GENOMES, "genomes")?;
        for entry in &self.entries {
            enc.write_u64(entry.id);
            enc.write_raw(&entry.digest);
            enc.write_len_bytes_u32(&entry.bytes, V2_MAX_GENOME_BYTES, "genome.bytes")?;
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let next_id = dec.read_u64()?;
        let count = dec.read_count_u32(V2_MAX_GENOMES, "genomes")?;
        dec.ensure_remaining(count.saturating_mul(40))?;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            let id = dec.read_u64()?;
            let mut digest = [0u8; 32];
            digest.copy_from_slice(dec.read_bytes(32)?);
            let bytes = dec
                .read_len_bytes_u32(V2_MAX_GENOME_BYTES, "genome.bytes")?
                .to_vec();
            entries.push(GenomeEntryV2 { id, digest, bytes });
        }
        dec.finish()?;
        let value = Self { next_id, entries };
        value.validate()?;
        Ok(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RngStreamStateV2 {
    pub stream_id: u64,
    pub state: u64,
    pub increment: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RngStateV2 {
    pub streams: Vec<RngStreamStateV2>,
}

impl RngStateV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::RngState
    }

    pub fn logical_key(&self) -> Vec<u8> {
        Vec::new()
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        ensure_strictly_sorted_by(&self.streams, |s| s.stream_id, "rng_streams")?;
        if self.streams.len() > V2_MAX_RNG_STREAMS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "rng_streams",
                actual: self.streams.len() as u64,
                limit: V2_MAX_RNG_STREAMS as u64,
            });
        }
        for stream in &self.streams {
            if stream.increment & 1 == 0 {
                return Err(ProtocolError::InvalidPayload(
                    "PCG32 increment must be odd".to_owned(),
                ));
            }
        }
        let mut enc = Encoder::with_capacity(64);
        write_version(&mut enc);
        enc.write_count_u32(self.streams.len(), V2_MAX_RNG_STREAMS, "rng_streams")?;
        for stream in &self.streams {
            enc.write_u64(stream.stream_id);
            enc.write_u64(stream.state);
            enc.write_u64(stream.increment);
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let count = dec.read_count_u32(V2_MAX_RNG_STREAMS, "rng_streams")?;
        dec.ensure_remaining(count.saturating_mul(24))?;
        let mut streams = Vec::with_capacity(count);
        for _ in 0..count {
            streams.push(RngStreamStateV2 {
                stream_id: dec.read_u64()?,
                state: dec.read_u64()?,
                increment: dec.read_u64()?,
            });
        }
        dec.finish()?;
        ensure_strictly_sorted_by(&streams, |s| s.stream_id, "rng_streams")?;
        for stream in &streams {
            if stream.increment & 1 == 0 {
                return Err(ProtocolError::InvalidPayload(
                    "PCG32 increment must be odd".to_owned(),
                ));
            }
        }
        Ok(Self { streams })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineageEdgeV2 {
    pub parent_genome_id: u64,
    pub child_genome_id: u64,
    pub edge_kind: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageRecordV2 {
    pub event_id: u64,
    pub genome_id: u64,
    pub parent_genome_ids: Vec<u64>,
    pub edges: Vec<LineageEdgeV2>,
    pub mutation_kind: String,
    pub tick: u64,
    pub cell_id: u64,
    pub lineage_id: u64,
    pub birth_depth: u32,
    pub fate: u8,
    pub genome_digest: Option<[u8; 32]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageStateV2 {
    pub next_event_id: u64,
    pub records: Vec<LineageRecordV2>,
}

impl LineageStateV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::LineageSegment
    }

    pub fn logical_key(&self) -> Vec<u8> {
        0u64.to_le_bytes().to_vec()
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        ensure_strictly_sorted_by(&self.records, |r| r.event_id, "lineage_records")?;
        if self.records.len() > V2_MAX_LINEAGE_RECORDS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "lineage_records",
                actual: self.records.len() as u64,
                limit: V2_MAX_LINEAGE_RECORDS as u64,
            });
        }
        let max_id = self.records.last().map(|r| r.event_id).unwrap_or(0);
        if self.next_event_id == 0 || self.next_event_id <= max_id {
            return Err(ProtocolError::InvalidPayload(
                "v2 lineage next_event_id must exceed all event ids".to_owned(),
            ));
        }
        for record in &self.records {
            if record.edges.len() > V2_MAX_LINEAGE_EDGES {
                return Err(ProtocolError::LengthLimitExceeded {
                    field: "lineage.edges",
                    actual: record.edges.len() as u64,
                    limit: V2_MAX_LINEAGE_EDGES as u64,
                });
            }
            if record.mutation_kind.len() > 64 || record.fate > 2 {
                return Err(ProtocolError::InvalidPayload(
                    "v2 lineage record enum value invalid".to_owned(),
                ));
            }
            for edge in &record.edges {
                if edge.edge_kind > 4 {
                    return Err(ProtocolError::InvalidPayload(
                        "v2 lineage edge kind invalid".to_owned(),
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut enc = Encoder::with_capacity(256);
        write_version(&mut enc);
        enc.write_u64(self.next_event_id);
        enc.write_count_u32(
            self.records.len(),
            V2_MAX_LINEAGE_RECORDS,
            "lineage_records",
        )?;
        for record in &self.records {
            enc.write_u64(record.event_id);
            enc.write_u64(record.genome_id);
            write_u64_vec(&mut enc, &record.parent_genome_ids, "lineage.parents")?;
            enc.write_count_u32(record.edges.len(), V2_MAX_LINEAGE_EDGES, "lineage.edges")?;
            for edge in &record.edges {
                enc.write_u64(edge.parent_genome_id);
                enc.write_u64(edge.child_genome_id);
                enc.write_u8(edge.edge_kind);
            }
            enc.write_str_u32(&record.mutation_kind, 64, "mutation_kind")?;
            enc.write_u64(record.tick);
            enc.write_u64(record.cell_id);
            enc.write_u64(record.lineage_id);
            enc.write_u32(record.birth_depth);
            enc.write_u8(record.fate);
            match record.genome_digest {
                Some(digest) => {
                    enc.write_option_tag(true);
                    enc.write_raw(&digest);
                }
                None => enc.write_option_tag(false),
            }
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let next_event_id = dec.read_u64()?;
        let count = dec.read_count_u32(V2_MAX_LINEAGE_RECORDS, "lineage_records")?;
        dec.ensure_remaining(count.saturating_mul(8))?;
        let mut records = Vec::with_capacity(count);
        for _ in 0..count {
            let event_id = dec.read_u64()?;
            let genome_id = dec.read_u64()?;
            let parent_genome_ids =
                read_u64_vec(&mut dec, V2_MAX_LINEAGE_EDGES, "lineage.parents")?;
            let edge_count = dec.read_count_u32(V2_MAX_LINEAGE_EDGES, "lineage.edges")?;
            dec.ensure_remaining(edge_count.saturating_mul(17))?;
            let mut edges = Vec::with_capacity(edge_count);
            for _ in 0..edge_count {
                edges.push(LineageEdgeV2 {
                    parent_genome_id: dec.read_u64()?,
                    child_genome_id: dec.read_u64()?,
                    edge_kind: dec.read_u8()?,
                });
            }
            let mutation_kind = dec.read_string_u32(64, "mutation_kind")?;
            let tick = dec.read_u64()?;
            let cell_id = dec.read_u64()?;
            let lineage_id = dec.read_u64()?;
            let birth_depth = dec.read_u32()?;
            let fate = dec.read_u8()?;
            let genome_digest = if dec.read_option_tag()? {
                let mut digest = [0u8; 32];
                digest.copy_from_slice(dec.read_bytes(32)?);
                Some(digest)
            } else {
                None
            };
            records.push(LineageRecordV2 {
                event_id,
                genome_id,
                parent_genome_ids,
                edges,
                mutation_kind,
                tick,
                cell_id,
                lineage_id,
                birth_depth,
                fate,
                genome_digest,
            });
        }
        dec.finish()?;
        let value = Self {
            next_event_id,
            records,
        };
        value.validate()?;
        Ok(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrganismComponentV2 {
    pub id: u64,
    pub cells: Vec<u64>,
    pub creation_tick: u64,
    pub predecessors: Vec<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrganismEdgeV2 {
    pub cell_a: u64,
    pub cell_b: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrganismStateV2 {
    pub next_organism_id: u64,
    pub components: Vec<OrganismComponentV2>,
    pub edges: Vec<OrganismEdgeV2>,
}

impl OrganismStateV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::EvolutionState
    }

    pub fn logical_key(&self) -> Vec<u8> {
        Vec::new()
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        if self.next_organism_id == 0 {
            return Err(ProtocolError::InvalidPayload(
                "v2 organism allocator must be positive".to_owned(),
            ));
        }
        ensure_strictly_sorted_by(&self.components, |c| c.id, "organism_components")?;
        if self.components.len() > V2_MAX_ORGANISM_COMPONENTS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "organism_components",
                actual: self.components.len() as u64,
                limit: V2_MAX_ORGANISM_COMPONENTS as u64,
            });
        }
        let max_id = self.components.last().map(|c| c.id).unwrap_or(0);
        if self.next_organism_id <= max_id {
            return Err(ProtocolError::InvalidPayload(
                "v2 organism allocator must exceed all live component ids".to_owned(),
            ));
        }
        for component in &self.components {
            if component.cells.is_empty() {
                return Err(ProtocolError::InvalidPayload(
                    "v2 organism component has no cells".to_owned(),
                ));
            }
            ensure_strictly_sorted_by(&component.cells, |c| *c, "organism_cells")?;
            ensure_strictly_sorted_by(&component.predecessors, |p| *p, "organism_predecessors")?;
        }
        if self.edges.len() > V2_MAX_ORGANISM_EDGES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "organism_edges",
                actual: self.edges.len() as u64,
                limit: V2_MAX_ORGANISM_EDGES as u64,
            });
        }
        for edge in &self.edges {
            if edge.cell_a >= edge.cell_b {
                return Err(ProtocolError::InvalidPayload(
                    "v2 organism edge endpoints must be canonical cell_a < cell_b".to_owned(),
                ));
            }
        }
        ensure_strictly_sorted_by(&self.edges, |e| (e.cell_a, e.cell_b), "organism_edges")?;
        Ok(())
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut enc = Encoder::with_capacity(128);
        write_version(&mut enc);
        enc.write_u64(self.next_organism_id);
        enc.write_count_u32(
            self.components.len(),
            V2_MAX_ORGANISM_COMPONENTS,
            "organism_components",
        )?;
        for component in &self.components {
            enc.write_u64(component.id);
            write_u64_vec(&mut enc, &component.cells, "organism_cells")?;
            enc.write_u64(component.creation_tick);
            write_u64_vec(&mut enc, &component.predecessors, "organism_predecessors")?;
        }
        enc.write_count_u32(self.edges.len(), V2_MAX_ORGANISM_EDGES, "organism_edges")?;
        for edge in &self.edges {
            enc.write_u64(edge.cell_a);
            enc.write_u64(edge.cell_b);
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let next_organism_id = dec.read_u64()?;
        let component_count =
            dec.read_count_u32(V2_MAX_ORGANISM_COMPONENTS, "organism_components")?;
        dec.ensure_remaining(component_count.saturating_mul(16))?;
        let mut components = Vec::with_capacity(component_count);
        for _ in 0..component_count {
            components.push(OrganismComponentV2 {
                id: dec.read_u64()?,
                cells: read_u64_vec(&mut dec, V2_MAX_CELLS, "organism_cells")?,
                creation_tick: dec.read_u64()?,
                predecessors: read_u64_vec(
                    &mut dec,
                    V2_MAX_ORGANISM_COMPONENTS,
                    "organism_predecessors",
                )?,
            });
        }
        let edge_count = dec.read_count_u32(V2_MAX_ORGANISM_EDGES, "organism_edges")?;
        dec.ensure_remaining(edge_count.saturating_mul(16))?;
        let mut edges = Vec::with_capacity(edge_count);
        for _ in 0..edge_count {
            edges.push(OrganismEdgeV2 {
                cell_a: dec.read_u64()?,
                cell_b: dec.read_u64()?,
            });
        }
        dec.finish()?;
        let value = Self {
            next_organism_id,
            components,
            edges,
        };
        value.validate()?;
        Ok(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayInputRecordV2 {
    pub seq: u64,
    pub tick: u64,
    pub phase: u8,
    pub kind_code: u8,
    pub kind_other_tag: Option<u16>,
    pub payload: Vec<u8>,
}

impl ReplayInputRecordV2 {
    fn validate(&self) -> Result<(), ProtocolError> {
        if self.kind_code > 4 {
            return Err(ProtocolError::InvalidPayload(
                "v2 replay input kind code invalid".to_owned(),
            ));
        }
        if self.kind_code == 4 {
            if self.kind_other_tag.is_none() {
                return Err(ProtocolError::InvalidPayload(
                    "v2 replay Other kind requires tag".to_owned(),
                ));
            }
        } else if self.kind_other_tag.is_some() {
            return Err(ProtocolError::InvalidPayload(
                "v2 replay non-Other kind must not carry tag".to_owned(),
            ));
        }
        if self.payload.len() > V2_MAX_REPLAY_PAYLOAD_BYTES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "replay.payload",
                actual: self.payload.len() as u64,
                limit: V2_MAX_REPLAY_PAYLOAD_BYTES as u64,
            });
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.seq);
        enc.write_u64(self.tick);
        enc.write_u8(self.phase);
        enc.write_u8(self.kind_code);
        write_opt_u16(enc, self.kind_other_tag);
        enc.write_len_bytes_u32(&self.payload, V2_MAX_REPLAY_PAYLOAD_BYTES, "replay.payload")?;
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            seq: dec.read_u64()?,
            tick: dec.read_u64()?,
            phase: dec.read_u8()?,
            kind_code: dec.read_u8()?,
            kind_other_tag: read_opt_u16(dec)?,
            payload: dec
                .read_len_bytes_u32(V2_MAX_REPLAY_PAYLOAD_BYTES, "replay.payload")?
                .to_vec(),
        };
        value.validate()?;
        Ok(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplaySegmentV2 {
    pub index: u64,
    pub records: Vec<ReplayInputRecordV2>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayStateV2 {
    pub segment_target_bytes: u64,
    pub segment_max_bytes: u64,
    pub sealed_segments: Vec<ReplaySegmentV2>,
    pub active_records: Vec<ReplayInputRecordV2>,
    pub cursor: u64,
}

impl ReplayStateV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::JournalSegment
    }

    pub fn logical_key(&self) -> Vec<u8> {
        0u64.to_le_bytes().to_vec()
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        if self.segment_target_bytes == 0
            || self.segment_max_bytes == 0
            || self.segment_target_bytes > self.segment_max_bytes
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 replay segment limits invalid".to_owned(),
            ));
        }
        let mut total_records = 0usize;
        let mut expected_index = 0u64;
        for segment in &self.sealed_segments {
            if segment.index != expected_index {
                return Err(ProtocolError::NonCanonicalOrdering("replay_segments"));
            }
            expected_index = expected_index.saturating_add(1);
            total_records = total_records.saturating_add(segment.records.len());
            for record in &segment.records {
                record.validate()?;
            }
        }
        total_records = total_records.saturating_add(self.active_records.len());
        if total_records > V2_MAX_REPLAY_RECORDS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "replay_records",
                actual: total_records as u64,
                limit: V2_MAX_REPLAY_RECORDS as u64,
            });
        }
        for record in &self.active_records {
            record.validate()?;
        }
        if self.cursor > total_records as u64 {
            return Err(ProtocolError::InvalidPayload(
                "v2 replay cursor exceeds record count".to_owned(),
            ));
        }
        Ok(())
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut enc = Encoder::with_capacity(256);
        write_version(&mut enc);
        enc.write_u64(self.segment_target_bytes);
        enc.write_u64(self.segment_max_bytes);
        enc.write_count_u32(
            self.sealed_segments.len(),
            V2_MAX_REPLAY_RECORDS,
            "replay_segments",
        )?;
        for segment in &self.sealed_segments {
            enc.write_u64(segment.index);
            enc.write_count_u32(
                segment.records.len(),
                V2_MAX_REPLAY_RECORDS,
                "replay_records",
            )?;
            for record in &segment.records {
                record.encode_into(&mut enc)?;
            }
        }
        enc.write_count_u32(
            self.active_records.len(),
            V2_MAX_REPLAY_RECORDS,
            "replay_active_records",
        )?;
        for record in &self.active_records {
            record.encode_into(&mut enc)?;
        }
        enc.write_u64(self.cursor);
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let segment_target_bytes = dec.read_u64()?;
        let segment_max_bytes = dec.read_u64()?;
        let segment_count = dec.read_count_u32(V2_MAX_REPLAY_RECORDS, "replay_segments")?;
        dec.ensure_remaining(segment_count.saturating_mul(16))?;
        let mut sealed_segments = Vec::with_capacity(segment_count);
        for _ in 0..segment_count {
            let index = dec.read_u64()?;
            let record_count = dec.read_count_u32(V2_MAX_REPLAY_RECORDS, "replay_records")?;
            dec.ensure_remaining(record_count.saturating_mul(8))?;
            let mut records = Vec::with_capacity(record_count);
            for _ in 0..record_count {
                records.push(ReplayInputRecordV2::decode_from(&mut dec)?);
            }
            sealed_segments.push(ReplaySegmentV2 { index, records });
        }
        let active_count = dec.read_count_u32(V2_MAX_REPLAY_RECORDS, "replay_active_records")?;
        dec.ensure_remaining(active_count.saturating_mul(8))?;
        let mut active_records = Vec::with_capacity(active_count);
        for _ in 0..active_count {
            active_records.push(ReplayInputRecordV2::decode_from(&mut dec)?);
        }
        let cursor = dec.read_u64()?;
        dec.finish()?;
        let value = Self {
            segment_target_bytes,
            segment_max_bytes,
            sealed_segments,
            active_records,
            cursor,
        };
        value.validate()?;
        Ok(value)
    }
}

// ---------------------------------------------------------------------------
// Aggregate v2 snapshot
// ---------------------------------------------------------------------------

/// Complete v2 authoritative snapshot DTO.
///
/// Section kinds/logical keys:
/// * `WorldConfig` -> `world_id` bytes
/// * `SchedulerState` -> empty
/// * `CellPage` -> `0u64` LE
/// * `VmPage` -> `0u64` LE
/// * `BondPage` -> `0u64` LE
/// * `FieldTile` -> empty
/// * `Genome` -> empty
/// * `RngState` -> empty
/// * `LineageSegment` -> `0u64` LE
/// * `PhysicsState` -> empty
/// * `EvolutionState` -> empty
/// * `JournalSegment` -> `0u64` LE
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldSnapshotV2 {
    pub world_config: WorldConfigV2,
    pub scheduler: SchedulerStateV2,
    pub cells: CellPageV2,
    pub vm: VmPageV2,
    pub bonds: BondPageV2,
    pub fields: FieldStateV2,
    pub genomes: GenomeStoreV2,
    pub rng: RngStateV2,
    pub lineage: LineageStateV2,
    pub physics: PhysicsStateV2,
    pub organisms: OrganismStateV2,
    pub replay: ReplayStateV2,
}

impl WorldSnapshotV2 {
    fn push_section(
        out: &mut Vec<EncodedSection>,
        kind: ObjectKind,
        logical_key: Vec<u8>,
        payload: Vec<u8>,
    ) {
        let object_digest = compute_content_digest(kind, V2_SCHEMA_VERSION, &payload);
        out.push(EncodedSection {
            kind,
            schema_version: V2_SCHEMA_VERSION,
            logical_key,
            object_digest,
            canonical_payload: payload,
            required: true,
        });
    }

    /// Encode all v2 sections canonically, sorted by `(kind, logical_key)`.
    pub fn encode_sections(&self) -> Result<Vec<EncodedSection>, ProtocolError> {
        let mut out = Vec::with_capacity(12);
        Self::push_section(
            &mut out,
            ObjectKind::WorldConfig,
            self.world_config.logical_key(),
            self.world_config.encode_payload()?,
        );
        Self::push_section(
            &mut out,
            ObjectKind::SchedulerState,
            self.scheduler.logical_key(),
            self.scheduler.encode_payload()?,
        );
        Self::push_section(
            &mut out,
            ObjectKind::CellPage,
            self.cells.logical_key(),
            self.cells.encode_payload()?,
        );
        Self::push_section(
            &mut out,
            ObjectKind::VmPage,
            self.vm.logical_key(),
            self.vm.encode_payload()?,
        );
        Self::push_section(
            &mut out,
            ObjectKind::BondPage,
            self.bonds.logical_key(),
            self.bonds.encode_payload()?,
        );
        Self::push_section(
            &mut out,
            ObjectKind::FieldTile,
            self.fields.logical_key(),
            self.fields.encode_payload()?,
        );
        Self::push_section(
            &mut out,
            ObjectKind::Genome,
            self.genomes.logical_key(),
            self.genomes.encode_payload()?,
        );
        Self::push_section(
            &mut out,
            ObjectKind::RngState,
            self.rng.logical_key(),
            self.rng.encode_payload()?,
        );
        Self::push_section(
            &mut out,
            ObjectKind::LineageSegment,
            self.lineage.logical_key(),
            self.lineage.encode_payload()?,
        );
        Self::push_section(
            &mut out,
            ObjectKind::PhysicsState,
            self.physics.logical_key(),
            self.physics.encode_payload()?,
        );
        Self::push_section(
            &mut out,
            ObjectKind::EvolutionState,
            self.organisms.logical_key(),
            self.organisms.encode_payload()?,
        );
        Self::push_section(
            &mut out,
            ObjectKind::JournalSegment,
            self.replay.logical_key(),
            self.replay.encode_payload()?,
        );
        sort_by_canonical_key(&mut out, |s| (s.kind.as_u16(), s.logical_key.clone()));
        for pair in out.windows(2) {
            if pair[0].kind == pair[1].kind && pair[0].logical_key == pair[1].logical_key {
                return Err(ProtocolError::DuplicateEntry("section descriptors"));
            }
        }
        Ok(out)
    }

    /// Canonical descriptor state hash of this snapshot (same `VGSTATE1`
    /// formula as v1, over v2 descriptor schema versions/digests).
    pub fn state_hash(&self) -> Result<Digest, ProtocolError> {
        let sections = self.encode_sections()?;
        let descriptors: Vec<SectionDescriptorV1> =
            sections.iter().map(EncodedSection::descriptor).collect();
        compute_state_hash(&descriptors)
    }

    /// Build a `ManifestV1` carrying `snapshot_schema_version = 2`.
    pub fn build_manifest(
        &self,
        sections: &[EncodedSection],
        params: ManifestBuildParams,
    ) -> Result<ManifestV1, ProtocolError> {
        for section in sections {
            let actual = compute_content_digest(
                section.kind,
                section.schema_version,
                &section.canonical_payload,
            );
            if actual != section.object_digest {
                return Err(ProtocolError::DigestMismatch {
                    expected: section.object_digest,
                    actual,
                });
            }
        }
        let mut descriptors: Vec<SectionDescriptorV1> =
            sections.iter().map(EncodedSection::descriptor).collect();
        sort_section_descriptors(&mut descriptors)?;
        let state_hash = compute_state_hash(&descriptors)?;
        let mut manifest = ManifestV1::new_v1(
            self.world_config.world_id,
            params.branch_id,
            self.scheduler.tick,
            self.scheduler.sim_time_q32_32,
            params.reasons,
            params.parent_checkpoint_id,
            params.engine_build_id,
            self.world_config.ruleset_hash,
            self.world_config.isa_version,
            self.world_config.determinism_profile.clone(),
            params.generation_metrics,
            params.journal_cursor,
            state_hash,
            descriptors,
        );
        manifest.snapshot_schema_version = V2_SCHEMA_VERSION;
        Ok(manifest)
    }

    /// Decode a v2 snapshot from its manifest descriptors and verified payloads.
    pub fn from_manifest_sections(
        manifest: &ManifestV1,
        payloads: &std::collections::BTreeMap<(u16, Vec<u8>), Vec<u8>>,
    ) -> Result<Self, ProtocolError> {
        if manifest.snapshot_schema_version != V2_SCHEMA_VERSION {
            return Err(ProtocolError::UnsupportedSnapshotSchemaVersion(
                manifest.snapshot_schema_version,
            ));
        }
        let mut world_config: Option<WorldConfigV2> = None;
        let mut scheduler: Option<SchedulerStateV2> = None;
        let mut cells: Option<CellPageV2> = None;
        let mut vm: Option<VmPageV2> = None;
        let mut bonds: Option<BondPageV2> = None;
        let mut fields: Option<FieldStateV2> = None;
        let mut genomes: Option<GenomeStoreV2> = None;
        let mut rng: Option<RngStateV2> = None;
        let mut lineage: Option<LineageStateV2> = None;
        let mut physics: Option<PhysicsStateV2> = None;
        let mut organisms: Option<OrganismStateV2> = None;
        let mut replay: Option<ReplayStateV2> = None;

        for desc in &manifest.sections {
            let kind = match desc.object_kind() {
                Ok(kind) => kind,
                Err(_) => {
                    if desc.required {
                        return Err(ProtocolError::UnknownRequiredSectionKind(desc.kind));
                    }
                    continue;
                }
            };
            if kind == ObjectKind::Manifest {
                return Err(ProtocolError::InvalidPayload(
                    "manifest kind is not allowed as a snapshot section".to_owned(),
                ));
            }
            if let Err(err) = VersionRegistry::V2.check(kind, desc.schema_version) {
                if desc.required {
                    return Err(err);
                }
                continue;
            }
            if desc.schema_version != V2_SCHEMA_VERSION {
                if desc.required {
                    return Err(ProtocolError::UnsupportedSchemaVersion {
                        kind,
                        version: desc.schema_version,
                    });
                }
                continue;
            }
            let payload = payloads.get(&(desc.kind, desc.logical_key.clone())).ok_or(
                ProtocolError::MissingSectionPayload {
                    kind: desc.kind,
                    key_len: desc.logical_key.len(),
                },
            )?;
            macro_rules! decode_singleton {
                ($slot:expr, $ty:ident, $kind:expr, $label:expr) => {{
                    let decoded = $ty::decode_payload(payload)?;
                    check_v2_key(desc, &decoded.logical_key(), $kind)?;
                    if $slot.replace(decoded).is_some() {
                        return Err(ProtocolError::DuplicateEntry($label));
                    }
                }};
            }
            match kind {
                ObjectKind::WorldConfig => {
                    decode_singleton!(world_config, WorldConfigV2, kind, "world config")
                }
                ObjectKind::SchedulerState => {
                    decode_singleton!(scheduler, SchedulerStateV2, kind, "scheduler state")
                }
                ObjectKind::CellPage => decode_singleton!(cells, CellPageV2, kind, "cell page"),
                ObjectKind::VmPage => decode_singleton!(vm, VmPageV2, kind, "vm page"),
                ObjectKind::BondPage => decode_singleton!(bonds, BondPageV2, kind, "bond page"),
                ObjectKind::FieldTile => {
                    decode_singleton!(fields, FieldStateV2, kind, "field state")
                }
                ObjectKind::Genome => {
                    decode_singleton!(genomes, GenomeStoreV2, kind, "genome store")
                }
                ObjectKind::RngState => decode_singleton!(rng, RngStateV2, kind, "rng state"),
                ObjectKind::LineageSegment => {
                    decode_singleton!(lineage, LineageStateV2, kind, "lineage state")
                }
                ObjectKind::PhysicsState => {
                    decode_singleton!(physics, PhysicsStateV2, kind, "physics state")
                }
                ObjectKind::EvolutionState => {
                    decode_singleton!(organisms, OrganismStateV2, kind, "organism state")
                }
                ObjectKind::JournalSegment => {
                    decode_singleton!(replay, ReplayStateV2, kind, "replay state")
                }
                ObjectKind::AnalyticsSegment | ObjectKind::Manifest => {
                    if desc.required {
                        return Err(ProtocolError::UnsupportedSchemaVersion {
                            kind,
                            version: desc.schema_version,
                        });
                    }
                    continue;
                }
            }
        }

        Ok(Self {
            world_config: world_config.ok_or(ProtocolError::MissingSection("WorldConfig"))?,
            scheduler: scheduler.ok_or(ProtocolError::MissingSection("SchedulerState"))?,
            cells: cells.ok_or(ProtocolError::MissingSection("CellPage"))?,
            vm: vm.ok_or(ProtocolError::MissingSection("VmPage"))?,
            bonds: bonds.ok_or(ProtocolError::MissingSection("BondPage"))?,
            fields: fields.ok_or(ProtocolError::MissingSection("FieldTile"))?,
            genomes: genomes.ok_or(ProtocolError::MissingSection("Genome"))?,
            rng: rng.ok_or(ProtocolError::MissingSection("RngState"))?,
            lineage: lineage.ok_or(ProtocolError::MissingSection("LineageSegment"))?,
            physics: physics.ok_or(ProtocolError::MissingSection("PhysicsState"))?,
            organisms: organisms.ok_or(ProtocolError::MissingSection("EvolutionState"))?,
            replay: replay.ok_or(ProtocolError::MissingSection("JournalSegment"))?,
        })
    }

    /// Minimal valid v2 fixture used by protocol/persistence tests.
    pub fn fixture_v2() -> Self {
        let world_id = WorldId::from_u128(0x5649_5441_4745_4e45_0000_0000_0000_0002);
        let world_config = WorldConfigV2 {
            world_id,
            isa_version: 1,
            ruleset_version: 1,
            ruleset_hash: Digest::from_bytes([0x22; 32]),
            determinism_profile: "cpu-reference-q16.16".to_owned(),
            geometry: WorldGeometryV2 {
                width_cells: 2,
                height_cells: 2,
                cell_size_raw: 65_536,
                chunk_size: 16,
                boundary_toroidal: true,
                spatial_cell_size_raw: 65_536,
            },
            seed: 42,
            initial_cells: 0,
            max_cells: 16,
            initial_spacing_raw: 4 * 65_536,
            light_uniform_raw: 65_536,
            light_gradient_raw_per_cell: 0,
            light_gradient: None,
            light_cycle: None,
            nutrients_uniform_raw: 24 * 65_536,
            nutrient_patches: None,
            toxins_uniform_raw: 0,
            temperature_uniform_raw: 0,
            initial_fuel_raw_per_cell: 0,
            initial_detritus_raw_per_cell: 0,
            chemistry: ChemistryConfigV2 {
                diffusion_rates_raw: vec![0; V2_FIELD_CHANNEL_COUNT],
                decay_rates_raw: vec![0; V2_FIELD_CHANNEL_COUNT],
                advection_strength_raw: 0,
            },
            cadence: CadenceConfigV2 {
                base_hz: 60,
                environment_hz: 20,
                perception_hz: 30,
                genevm_hz: 30,
                metabolism_hz: 10,
                physics_hz: 60,
                evolution_hz: 30,
                statistics_hz: 1,
            },
            cell: CellConfigV2 {
                initial_energy_raw: 512 * 256,
                initial_biomass_raw: 8 * 65_536,
                initial_membrane_raw: 4 * 65_536,
                default_radius_raw: 65_536,
                maintenance_cost_raw: 256,
                replication_copy_base_cost_raw: 64 * 256,
                replication_copy_cost_per_instruction_raw: 256,
                replication_min_energy_raw: 1536 * 256,
                replication_min_biomass_raw: 16 * 65_536,
                replication_min_membrane_raw: 8 * 65_536,
                replication_reserve_biomass_raw: 8 * 65_536,
                replication_reserve_membrane_raw: 4 * 65_536,
                replication_min_instructions: 1,
                replication_max_instructions: 4096,
                replication_duration_instruction_divisor: 12,
                replication_duration_factor: 2,
                replication_timeout_ticks: 600,
                division_cost_raw: 64 * 256,
                min_daughter_energy_raw: 256 * 256,
                max_membrane_integrity_raw: 65_536,
                max_damage_raw: 65_536,
                repair_cost_per_unit_raw: 12 * 256,
            },
            metabolism: MetabolismConfigV2 {
                max_energy_raw: 4096 * 256,
                max_nutrients_raw: 16 * 65_536,
                max_fuel_raw: 16 * 65_536,
                max_biomass_raw: 16 * 65_536,
                max_membrane_raw: 8 * 65_536,
                max_detritus_raw: 16 * 65_536,
                max_toxin_raw: 8 * 65_536,
                start_energy_raw: 512 * 256,
                start_nutrients_raw: 0,
                start_fuel_raw: 0,
                start_biomass_raw: 8 * 65_536,
                start_membrane_raw: 4 * 65_536,
                start_detritus_raw: 0,
                start_toxin_raw: 0,
            },
            vm: VmConfigV2 {
                instructions_per_tick: 16,
                max_actions_per_tick: 64,
                gene_activation_base_cost: 256,
                fault_cost: 256,
                costs: vec![0; V2_VM_COST_COUNT],
                trace_capacity: 0,
            },
            physics: physics_fixture(),
            morphogenesis: MorphogenesisConfigV2 {
                version: 1,
                physics: physics_fixture(),
                attach_max_distance_factor_raw: 78_643,
                attach_intent_window_ticks: 2,
                bond_creation_energy_per_side_raw: 8 * 256,
                bond_creation_matter_per_side_raw: 0,
                bond_upkeep_energy_per_side_raw: 256,
                bond_upkeep_interval_ticks: 6,
                division_spawn_gap_raw: 3_277,
            },
            mechanics: MechanicsConfigV2 {
                move_base_cost_raw: 256,
                move_per_unit_cost_raw: 256,
                move_max_distance_raw: 2 * 65_536,
                rotate_cost_raw: 128,
                thrust_base_cost_raw: 256,
                thrust_per_force_cost_raw: 256,
                thrust_max_force_raw: 65_536,
                emit_base_cost_raw: 256,
                emit_per_strength_cost_raw: 256,
                emit_max_strength_raw: 65_536,
                transfer_cost_raw: 256,
                hgt_exchange_cost_raw: 512,
                hgt_integrate_cost_raw: 512,
                hgt_contact_factor_raw: 131_072,
                partner_search_radius_raw: 2 * 65_536,
            },
            offspring: OffspringConfigV2 {
                mutation_enabled: false,
                mutation_rate_ppm: 0,
            },
            metrics_max_rows: Some(4096),
            signaling: None,
        };
        let cells = 4usize;
        let field_channels = (0..V2_FIELD_CHANNEL_COUNT as u8)
            .map(|channel_index| FieldChannelBufferV2 {
                channel_index,
                current_raw: vec![0; cells],
                next_raw: vec![0; cells],
            })
            .collect();
        Self {
            world_config,
            scheduler: SchedulerStateV2 {
                tick: 0,
                sim_time_q32_32: 0,
                sim_state_hash: Digest::from_bytes([0x11; 32]),
                counters: SimCountersV2::default(),
                initial_matter_raw: 0,
                initial_energy_pool_raw: 0,
                heat_raw: 0,
                external_energy_input_raw: 0,
                matter_decay_sink_raw: 0,
                pending_metabolic: Vec::new(),
                divide_requests: Vec::new(),
                headings: Vec::new(),
                pending_attach: Vec::new(),
                pending_hgt: Vec::new(),
            },
            cells: CellPageV2 {
                next_cell_id: 1,
                cells: Vec::new(),
            },
            vm: VmPageV2 { states: Vec::new() },
            bonds: BondPageV2 {
                next_bond_id: 1,
                bonds: Vec::new(),
            },
            fields: FieldStateV2 {
                width: 2,
                height: 2,
                channels: field_channels,
                flow: vec![Vec2RawV2 { x_raw: 0, y_raw: 0 }; cells],
                organic_fuel: vec![0; cells],
                organic_detritus: vec![0; cells],
                chemistry_cumulative_sinks_raw: vec![0; V2_FIELD_CHANNEL_COUNT],
            },
            genomes: GenomeStoreV2 {
                next_id: 1,
                entries: Vec::new(),
            },
            rng: RngStateV2 {
                streams: vec![
                    RngStreamStateV2 {
                        stream_id: 0,
                        state: 1,
                        increment: 3,
                    },
                    RngStreamStateV2 {
                        stream_id: 3,
                        state: 5,
                        increment: 7,
                    },
                ],
            },
            lineage: LineageStateV2 {
                next_event_id: 1,
                records: Vec::new(),
            },
            physics: PhysicsStateV2 {
                solver_version: 1,
                bodies: Vec::new(),
            },
            organisms: OrganismStateV2 {
                next_organism_id: 1,
                components: Vec::new(),
                edges: Vec::new(),
            },
            replay: ReplayStateV2 {
                segment_target_bytes: 2 * 1024 * 1024,
                segment_max_bytes: 4 * 1024 * 1024,
                sealed_segments: Vec::new(),
                active_records: Vec::new(),
                cursor: 0,
            },
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_v2_roundtrips_through_manifest_and_payloads() {
        let snapshot = WorldSnapshotV2::fixture_v2();
        let sections = snapshot.encode_sections().unwrap();
        assert_eq!(sections.len(), 12);
        assert!(sections.iter().all(|s| s.schema_version == 2));
        let manifest = snapshot
            .build_manifest(
                &sections,
                fixture_manifest_params_v2(crate::ids::BranchId::from_u128(1), None),
            )
            .unwrap();
        assert_eq!(manifest.snapshot_schema_version, 2);
        assert_eq!(manifest.state_hash, snapshot.state_hash().unwrap());
        manifest.verify_state_hash().unwrap();
        let bytes = manifest.encode_payload().unwrap();
        let decoded = ManifestV1::decode_payload(&bytes).unwrap();
        assert_eq!(decoded, manifest);

        let payloads: std::collections::BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
            .iter()
            .map(|s| {
                (
                    (s.kind.as_u16(), s.logical_key.clone()),
                    s.canonical_payload.clone(),
                )
            })
            .collect();
        let restored = WorldSnapshotV2::from_manifest_sections(&decoded, &payloads).unwrap();
        assert_eq!(restored, snapshot);
        assert_eq!(
            restored.state_hash().unwrap(),
            snapshot.state_hash().unwrap()
        );
    }

    #[test]
    fn v2_payloads_reject_truncation_trailing_bytes_and_wrong_version() {
        let snapshot = WorldSnapshotV2::fixture_v2();
        let sections = snapshot.encode_sections().unwrap();
        for section in &sections {
            let payload = &section.canonical_payload;
            for cut in [0, 1, payload.len() / 2, payload.len() - 1] {
                if cut >= payload.len() {
                    continue;
                }
                let result = match section.kind {
                    ObjectKind::WorldConfig => {
                        WorldConfigV2::decode_payload(&payload[..cut]).map(|_| ())
                    }
                    ObjectKind::SchedulerState => {
                        SchedulerStateV2::decode_payload(&payload[..cut]).map(|_| ())
                    }
                    ObjectKind::CellPage => CellPageV2::decode_payload(&payload[..cut]).map(|_| ()),
                    ObjectKind::VmPage => VmPageV2::decode_payload(&payload[..cut]).map(|_| ()),
                    ObjectKind::BondPage => BondPageV2::decode_payload(&payload[..cut]).map(|_| ()),
                    ObjectKind::FieldTile => {
                        FieldStateV2::decode_payload(&payload[..cut]).map(|_| ())
                    }
                    ObjectKind::Genome => {
                        GenomeStoreV2::decode_payload(&payload[..cut]).map(|_| ())
                    }
                    ObjectKind::RngState => RngStateV2::decode_payload(&payload[..cut]).map(|_| ()),
                    ObjectKind::LineageSegment => {
                        LineageStateV2::decode_payload(&payload[..cut]).map(|_| ())
                    }
                    ObjectKind::PhysicsState => {
                        PhysicsStateV2::decode_payload(&payload[..cut]).map(|_| ())
                    }
                    ObjectKind::EvolutionState => {
                        OrganismStateV2::decode_payload(&payload[..cut]).map(|_| ())
                    }
                    ObjectKind::JournalSegment => {
                        ReplayStateV2::decode_payload(&payload[..cut]).map(|_| ())
                    }
                    other => panic!("unexpected fixture section kind {other}"),
                };
                assert!(result.is_err(), "truncated v2 payload should fail");
            }
            let mut extended = payload.clone();
            extended.push(0);
            let result = match section.kind {
                ObjectKind::WorldConfig => WorldConfigV2::decode_payload(&extended).map(|_| ()),
                ObjectKind::SchedulerState => {
                    SchedulerStateV2::decode_payload(&extended).map(|_| ())
                }
                ObjectKind::CellPage => CellPageV2::decode_payload(&extended).map(|_| ()),
                ObjectKind::VmPage => VmPageV2::decode_payload(&extended).map(|_| ()),
                ObjectKind::BondPage => BondPageV2::decode_payload(&extended).map(|_| ()),
                ObjectKind::FieldTile => FieldStateV2::decode_payload(&extended).map(|_| ()),
                ObjectKind::Genome => GenomeStoreV2::decode_payload(&extended).map(|_| ()),
                ObjectKind::RngState => RngStateV2::decode_payload(&extended).map(|_| ()),
                ObjectKind::LineageSegment => LineageStateV2::decode_payload(&extended).map(|_| ()),
                ObjectKind::PhysicsState => PhysicsStateV2::decode_payload(&extended).map(|_| ()),
                ObjectKind::EvolutionState => {
                    OrganismStateV2::decode_payload(&extended).map(|_| ())
                }
                ObjectKind::JournalSegment => ReplayStateV2::decode_payload(&extended).map(|_| ()),
                other => panic!("unexpected fixture section kind {other}"),
            };
            assert_eq!(result.unwrap_err(), ProtocolError::TrailingBytes(1));

            let mut bad_version = payload.clone();
            bad_version[0..2].copy_from_slice(&1u16.to_le_bytes());
            assert!(matches!(
                WorldConfigV2::decode_payload(&bad_version),
                Err(ProtocolError::UnsupportedSnapshotSchemaVersion(1))
            ));
        }
    }

    #[test]
    fn v2_state_hash_changes_with_state_and_is_order_independent() {
        let base = WorldSnapshotV2::fixture_v2();
        let hash = base.state_hash().unwrap();
        let mut changed = base.clone();
        changed.scheduler.tick = 7;
        changed.scheduler.sim_state_hash = Digest::from_bytes([0x99; 32]);
        assert_ne!(hash, changed.state_hash().unwrap());

        let mut sections = base.encode_sections().unwrap();
        sections.reverse();
        let params = fixture_manifest_params_v2(crate::ids::BranchId::from_u128(1), None);
        let m1 = base
            .build_manifest(&base.encode_sections().unwrap(), params.clone())
            .unwrap();
        let m2 = base.build_manifest(&sections, params).unwrap();
        assert_eq!(m1, m2);
    }

    #[test]
    fn signaling_extension_and_extra_field_layers_roundtrip_canonically() {
        let mut snapshot = WorldSnapshotV2::fixture_v2();
        // Default fixture omits the additive signaling extension.
        assert!(snapshot.world_config.signaling.is_none());
        let mut emit_routes = vec![V2_UNMAPPED_SIGNAL_ID; V2_SIGNAL_ID_COUNT];
        emit_routes[0] = 0;
        emit_routes[1] = 1;
        let mut receive_slots = vec![V2_UNMAPPED_SIGNAL_ID; V2_SIGNAL_ID_COUNT];
        receive_slots[0] = 1;
        receive_slots[1] = 0;
        snapshot.world_config.signaling = Some(SignalingConfigV2 {
            channel_count: 2,
            channel_rates: vec![
                None,
                Some(SignalChannelRateV2 {
                    diffusion_rate_raw: 16_384,
                    decay_rate_raw: 32_768,
                }),
            ],
            emit_routes,
            receive_slots,
        });
        snapshot.fields.channels.push(FieldChannelBufferV2 {
            channel_index: V2_FIELD_CHANNEL_COUNT as u8,
            current_raw: vec![1, 2, 3, 4],
            next_raw: vec![5, 6, 7, 8],
        });
        snapshot.fields.chemistry_cumulative_sinks_raw.push(99);

        let sections = snapshot.encode_sections().unwrap();
        assert_eq!(sections.len(), 12);
        let manifest = snapshot
            .build_manifest(
                &sections,
                fixture_manifest_params_v2(crate::ids::BranchId::from_u128(1), None),
            )
            .unwrap();
        let payloads: std::collections::BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
            .iter()
            .map(|s| {
                (
                    (s.kind.as_u16(), s.logical_key.clone()),
                    s.canonical_payload.clone(),
                )
            })
            .collect();
        let restored = WorldSnapshotV2::from_manifest_sections(&manifest, &payloads).unwrap();
        assert_eq!(restored, snapshot);
        assert_eq!(restored.state_hash().unwrap(), manifest.state_hash);
        // Unknown extension version is rejected explicitly; legacy encoding is
        // exactly the prefix of the extended encoding plus the marker byte.
        let mut payload = snapshot.world_config.encode_payload().unwrap();
        let mut legacy = snapshot.world_config.clone();
        legacy.signaling = None;
        let legacy_payload = legacy.encode_payload().unwrap();
        let marker_offset = legacy_payload.len();
        assert_eq!(payload[marker_offset], 1);
        payload[marker_offset] = 9;
        assert!(WorldConfigV2::decode_payload(&payload).is_err());
        assert!(
            WorldConfigV2::decode_payload(&legacy.encode_payload().unwrap())
                .unwrap()
                .signaling
                .is_none()
        );
    }

    #[test]
    fn v2_rejects_v1_manifest_snapshot_version() {
        let snapshot = crate::snapshot::WorldSnapshot::fixture_v1();
        let sections = snapshot.encode_sections().unwrap();
        let params =
            crate::snapshot::fixture_manifest_params(crate::ids::BranchId::from_u128(1), None);
        let manifest = snapshot.build_manifest(&sections, params).unwrap();
        let payloads = std::collections::BTreeMap::new();
        assert_eq!(
            WorldSnapshotV2::from_manifest_sections(&manifest, &payloads).unwrap_err(),
            ProtocolError::UnsupportedSnapshotSchemaVersion(1)
        );
    }
}

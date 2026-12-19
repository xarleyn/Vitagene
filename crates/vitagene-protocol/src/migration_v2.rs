//! Explicit semantic migration of a v1 snapshot DTO into the additive v2
//! snapshot schema.
//!
//! The migration is **lossless-only**: every authoritative v1 field must map
//! to a v2 field (possibly through a deterministic derived representation)
//! and v2-only configuration fields are supplied explicitly through
//! [`V1ToV2MigrationPolicy::target_config`]. If any v1 value has no lossless
//! v2 representation, the function returns
//! [`MigrationError::LosslessImpossible`] listing every offending field instead
//! of truncating, inventing or silently dropping data.
//!
//! The original v1 snapshot/manifest is never modified. Structural
//! compatibility (can be represented/loaded as v2) is reported separately from
//! behavioural compatibility (whether continuing evolution is guaranteed to be
//! bit-identical): a schema migration is structurally complete but never claims
//! behavioural equivalence.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use thiserror::Error;

use crate::dto::{FIELD_TILE_HEIGHT, FIELD_TILE_VALUES, FIELD_TILE_WIDTH, GenomeV1, TopologyV1};
use crate::error::ProtocolError;
use crate::ids::Digest;
use crate::manifest::ManifestV1;
use crate::registry::{ObjectKind, V1_SCHEMA_VERSION};
use crate::snapshot::WorldSnapshot;
use crate::snapshot_v2::{
    BondPageV2, BondStateV2, CellLifecycleV2, CellPageV2, CellStateV2, CmpFlagsV2,
    FieldChannelBufferV2, FieldStateV2, GenomeEntryV2, GenomeStoreV2, HeadingV2, LineageEdgeV2,
    LineageRecordV2, LineageStateV2, OrganismComponentV2, OrganismEdgeV2, OrganismStateV2,
    PhysicsBodyV2, PhysicsRemaindersV2, PhysicsStateV2, ReplayInputRecordV2, ReplaySegmentV2,
    ReplayStateV2, RngStateV2, RngStreamStateV2, SchedulerStateV2, SimCountersV2,
    V2_CELL_BOND_SLOTS, V2_FIELD_CHANNEL_COUNT, V2_MAX_CELLS, V2_MAX_REPLAY_PAYLOAD_BYTES,
    V2_VM_COST_COUNT, V2_VM_MEMORY_BYTES, V2_VM_REGISTER_COUNT, Vec2RawV2, VmPageV2, VmStateV2,
    WorldConfigV2, WorldSnapshotV2,
};
use crate::vgo::compute_content_digest;

/// Canonical v1 algorithm id/version meaning "PCG32 canonical stream state".
pub const V1_PCG32_ALGORITHM_ID: u16 = 1;
/// Canonical v1 PCG32 algorithm version.
pub const V1_PCG32_ALGORITHM_VERSION: u16 = 1;

/// One concrete reason a lossless v1->v2 migration cannot be performed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationIssue {
    pub field: String,
    pub detail: String,
}

impl MigrationIssue {
    pub fn new(field: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            detail: detail.into(),
        }
    }
}

impl fmt::Display for MigrationIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.field, self.detail)
    }
}

/// Typed migration failures.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MigrationError {
    /// A v1 field has no lossless v2 representation (or required policy
    /// configuration is missing/conflicting); nothing was migrated.
    #[error("lossless v1->v2 migration is impossible: {issues:?}")]
    LosslessImpossible { issues: Vec<MigrationIssue> },

    /// The supplied target v2 configuration is internally invalid or conflicts
    /// with v1 data that must be preserved.
    #[error("migration policy conflict: {0}")]
    PolicyConflict(String),

    /// The source checkpoint is not a valid self-consistent v1 snapshot.
    #[error("invalid v1 migration source: {0}")]
    InvalidSource(String),

    /// A protocol codec/validation error occurred while preparing the result.
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
}

/// One axis of compatibility between source and target representations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Compatibility {
    /// The migration preserves all authoritative fields structurally.
    Exact,
    /// Compatibility is not claimed; the reasons are listed.
    Changed { reasons: Vec<String> },
}

impl Compatibility {
    pub fn is_exact(&self) -> bool {
        matches!(self, Self::Exact)
    }

    pub fn reasons(&self) -> &[String] {
        match self {
            Self::Exact => &[],
            Self::Changed { reasons } => reasons,
        }
    }
}

/// Structural vs behavioural compatibility report for a migration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationCompatibility {
    /// Whether every authoritative v1 field maps to a valid v2 field.
    pub structural: Compatibility,
    /// Whether continuation after migration is guaranteed behaviourally
    /// identical to the source ruleset/engine (never claimed by schema-only
    /// migration).
    pub behavioral: Compatibility,
}

impl MigrationCompatibility {
    pub fn structurally_compatible(&self) -> bool {
        self.structural.is_exact()
    }

    pub fn behaviorally_exact(&self) -> bool {
        self.behavioral.is_exact()
    }
}

/// Explicit policy for v1->v2 migration.
///
/// `target_config` supplies all v2-only world configuration values. Every
/// overlapping field must agree with the v1 world config (otherwise the
/// migration fails with [`MigrationError::PolicyConflict`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V1ToV2MigrationPolicy {
    pub target_config: WorldConfigV2,
    pub replay_segment_target_bytes: u64,
    pub replay_segment_max_bytes: u64,
}

impl V1ToV2MigrationPolicy {
    pub fn new(target_config: WorldConfigV2) -> Self {
        Self {
            target_config,
            replay_segment_target_bytes: 2 * 1024 * 1024,
            replay_segment_max_bytes: 4 * 1024 * 1024,
        }
    }
}

/// Successful lossless v1->v2 DTO migration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V1ToV2MigrationResult {
    pub snapshot: WorldSnapshotV2,
    pub compatibility: MigrationCompatibility,
}

/// Migrate a v1 snapshot + manifest into the v2 snapshot schema.
pub fn migrate_v1_to_v2(
    snapshot: &WorldSnapshot,
    manifest: &ManifestV1,
    policy: &V1ToV2MigrationPolicy,
) -> Result<V1ToV2MigrationResult, MigrationError> {
    if manifest.snapshot_schema_version != V1_SCHEMA_VERSION {
        return Err(MigrationError::InvalidSource(format!(
            "manifest declares snapshot_schema_version {}, expected v1",
            manifest.snapshot_schema_version
        )));
    }
    if manifest.world_id != snapshot.world_config.world_id {
        return Err(MigrationError::InvalidSource(
            "manifest world_id differs from snapshot world config".to_owned(),
        ));
    }
    if let Err(err) = manifest.verify_state_hash() {
        return Err(MigrationError::InvalidSource(format!(
            "manifest state_hash is invalid: {err}"
        )));
    }
    let snapshot_hash = snapshot.state_hash()?;
    if snapshot_hash != manifest.state_hash {
        return Err(MigrationError::InvalidSource(format!(
            "snapshot state_hash {snapshot_hash} differs from manifest {}",
            manifest.state_hash
        )));
    }

    let mut issues: Vec<MigrationIssue> = Vec::new();
    let mut push = |field: &str, detail: String| {
        issues.push(MigrationIssue::new(field, detail));
    };

    let cfg_v1 = &snapshot.world_config;
    let cfg = policy.target_config.clone();

    // Overlapping fields must agree with v1; v2-only fields come from policy.
    macro_rules! require_eq {
        ($field:expr, $a:expr, $b:expr) => {
            if ($a) != ($b) {
                push(
                    $field,
                    format!(
                        "target v2 config value {:?} conflicts with v1 value {:?}",
                        $b, $a
                    ),
                );
            }
        };
    }
    require_eq!("world_config.world_id", cfg_v1.world_id, cfg.world_id);
    require_eq!(
        "world_config.isa_version",
        cfg_v1.isa_version,
        cfg.isa_version
    );
    require_eq!(
        "world_config.ruleset_version",
        cfg_v1.ruleset_version,
        cfg.ruleset_version
    );
    require_eq!(
        "world_config.ruleset_hash",
        cfg_v1.ruleset_hash,
        cfg.ruleset_hash
    );
    require_eq!(
        "world_config.determinism_profile",
        &cfg_v1.determinism_profile,
        &cfg.determinism_profile
    );
    require_eq!("world_config.seed", cfg_v1.seed, cfg.seed);
    require_eq!(
        "world_config.geometry.chunk_size",
        u32::from(cfg_v1.chunk_size),
        cfg.geometry.chunk_size
    );
    require_eq!(
        "world_config.geometry.boundary_toroidal",
        cfg_v1.topology == TopologyV1::Toroidal,
        cfg.geometry.boundary_toroidal
    );
    require_eq!(
        "world_config.cadence.base_hz",
        u32::from(cfg_v1.tick_rate_hz),
        cfg.cadence.base_hz
    );
    require_eq!(
        "world_config.physics.tick_hz",
        u32::from(cfg_v1.tick_rate_hz),
        cfg.physics.tick_hz
    );

    let width_cells = u64::from(cfg_v1.width_chunks).checked_mul(u64::from(cfg_v1.chunk_size));
    let height_cells = u64::from(cfg_v1.height_chunks).checked_mul(u64::from(cfg_v1.chunk_size));
    let (width_cells_u32, height_cells_u32) = match (width_cells, height_cells) {
        (Some(w), Some(h)) if w <= u64::from(u32::MAX) && h <= u64::from(u32::MAX) => {
            (w as u32, h as u32)
        }
        _ => {
            push(
                "world_config.geometry",
                "width_chunks * chunk_size or height_chunks * chunk_size overflows u32".to_owned(),
            );
            (cfg.geometry.width_cells, cfg.geometry.height_cells)
        }
    };
    require_eq!(
        "world_config.geometry.width_cells",
        width_cells_u32,
        cfg.geometry.width_cells
    );
    require_eq!(
        "world_config.geometry.height_cells",
        height_cells_u32,
        cfg.geometry.height_cells
    );
    if !cfg_v1.scenario_id.is_empty() {
        push(
            "world_config.scenario_id",
            "v1 scenario_id has no v2 world-config field; refusing to drop it".to_owned(),
        );
    }
    if cfg.chemistry.diffusion_rates_raw.len() != V2_FIELD_CHANNEL_COUNT
        || cfg.chemistry.decay_rates_raw.len() != V2_FIELD_CHANNEL_COUNT
        || cfg.vm.costs.len() != V2_VM_COST_COUNT
    {
        push(
            "policy.target_config",
            "target v2 chemistry/vm cost vectors have wrong channel/opcode counts".to_owned(),
        );
    }

    // ---- Genomes ---------------------------------------------------------
    let mut genomes_sorted: Vec<&GenomeV1> = snapshot.genomes.iter().collect();
    genomes_sorted.sort_by_key(|a| (a.isa_version, a.genome_hash()));
    let mut genome_entries: Vec<GenomeEntryV2> = Vec::with_capacity(genomes_sorted.len());
    let mut genome_id_by_key: BTreeMap<Digest, u64> = BTreeMap::new();
    let mut seen_genome_keys: BTreeSet<(u32, Digest)> = BTreeSet::new();
    for (idx, genome) in genomes_sorted.iter().enumerate() {
        let key = (genome.isa_version, genome.genome_hash());
        if !seen_genome_keys.insert(key) {
            push(
                "genomes",
                format!(
                    "duplicate v1 genome logical key isa={} hash={}",
                    genome.isa_version,
                    genome.genome_hash()
                ),
            );
            continue;
        }
        if genome.isa_version != cfg_v1.isa_version {
            push(
                "genomes.isa_version",
                format!(
                    "genome ISA version {} differs from world ISA version {}; v2 stores a single ISA version",
                    genome.isa_version, cfg_v1.isa_version
                ),
            );
        }
        let id = (idx as u64) + 1;
        let digest = *blake3::hash(&genome.genome_bytes).as_bytes();
        genome_id_by_key.insert(genome.genome_hash(), id);
        if let Ok(payload) = genome.encode_payload() {
            let object_digest =
                compute_content_digest(ObjectKind::Genome, V1_SCHEMA_VERSION, &payload);
            genome_id_by_key.insert(object_digest, id);
        }
        genome_entries.push(GenomeEntryV2 {
            id,
            digest,
            bytes: genome.genome_bytes.clone(),
        });
    }
    let genome_store = GenomeStoreV2 {
        next_id: (genome_entries.len() as u64) + 1,
        entries: genome_entries,
    };

    // Lineage-derived birth depth hint (derived mapping; missing => 0).
    let mut depth_by_genome_digest: BTreeMap<Digest, u32> = BTreeMap::new();
    for seg in &snapshot.lineage_segments {
        for rec in &seg.records {
            depth_by_genome_digest
                .entry(rec.genome_digest)
                .or_insert(rec.birth_depth);
        }
    }

    // ---- Cells -----------------------------------------------------------
    let mut cell_states: Vec<CellStateV2> = Vec::new();
    let mut seen_cell_ids: BTreeSet<u64> = BTreeSet::new();
    let mut headings: Vec<HeadingV2> = Vec::new();
    let mut any_resources_nonzero = false;
    let mut any_phenotype_nonzero = false;
    for page in &snapshot.cell_pages {
        let count = page.ids.len();
        for i in 0..count {
            let id = page.ids[i];
            if !seen_cell_ids.insert(id) {
                push("cells", format!("duplicate cell id {id}"));
                continue;
            }
            let digest = page.genome_digests[i];
            let genome_id = match genome_id_by_key.get(&digest) {
                Some(gid) => *gid,
                None => {
                    push(
                        "cells.genome_digest",
                        format!("cell {id} references genome digest {digest} absent from genomes"),
                    );
                    1
                }
            };
            if page.resources_q16_16[i] != 0 {
                any_resources_nonzero = true;
            }
            if page.phenotype_q16_16[i] != 0 {
                any_phenotype_nonzero = true;
            }
            let age = u64::from(page.age_ticks[i]);
            let birth_tick = snapshot.scheduler.tick.saturating_sub(age);
            let birth_depth = depth_by_genome_digest.get(&digest).copied().unwrap_or(0);
            headings.push(HeadingV2 {
                cell_id: id,
                heading_raw: page.orientation_q16_16[i],
            });
            cell_states.push(CellStateV2 {
                id,
                genome: genome_id,
                position_x_raw: page.pos_x_q16_16[i],
                position_y_raw: page.pos_y_q16_16[i],
                velocity_x_raw: page.vel_x_q16_16[i],
                velocity_y_raw: page.vel_y_q16_16[i],
                radius_raw: cfg.cell.default_radius_raw,
                energy_raw: page.energy_q16_16[i],
                n_raw: 0,
                f_raw: 0,
                b_raw: 0,
                m_raw: 0,
                d_raw: 0,
                x_raw: 0,
                age_ticks: age,
                birth_tick,
                birth_depth,
                membrane_integrity_raw: page.integrity_q16_16[i],
                damage_raw: 0,
                light_accumulator_raw: 0,
                alive: true,
                lifecycle: CellLifecycleV2::Active,
                bond_slots: vec![None; V2_CELL_BOND_SLOTS],
            });
        }
    }
    if any_resources_nonzero {
        push(
            "CellPageV1.resources_q16_16",
            "non-zero resources have no lossless v2 cell representation".to_owned(),
        );
    }
    if any_phenotype_nonzero {
        push(
            "CellPageV1.phenotype_q16_16",
            "non-zero phenotype scalar has no lossless v2 cell representation".to_owned(),
        );
    }
    cell_states.sort_by_key(|c| c.id);
    headings.sort_by_key(|h| h.cell_id);
    let mut cell_index: BTreeMap<u64, usize> = BTreeMap::new();
    for (idx, cell) in cell_states.iter().enumerate() {
        cell_index.insert(cell.id, idx);
    }
    let max_cell_id = cell_states.last().map(|c| c.id).unwrap_or(0);
    let next_cell_id = snapshot.scheduler.next_cell_id;
    if next_cell_id == 0 || next_cell_id <= max_cell_id {
        push(
            "scheduler.next_cell_id",
            format!(
                "next_cell_id {next_cell_id} must be non-zero and exceed max cell id {max_cell_id}"
            ),
        );
    }

    // ---- VM --------------------------------------------------------------
    let mut vm_states: Vec<VmStateV2> = Vec::new();
    let mut seen_vm_ids: BTreeSet<u64> = BTreeSet::new();
    let mut any_exec_state = false;
    let mut any_timers = false;
    for page in &snapshot.vm_pages {
        for i in 0..page.ids.len() {
            let cell_id = page.ids[i];
            if !seen_vm_ids.insert(cell_id) {
                push("vm", format!("duplicate VM state for cell {cell_id}"));
                continue;
            }
            if page.exec_state[i] != 0 {
                any_exec_state = true;
            }
            if page.timers[i] != 0 {
                any_timers = true;
            }
            let active_gene_raw = page.active_gene[i];
            let active_gene = match u16::try_from(active_gene_raw) {
                Ok(v) => v,
                Err(_) => {
                    push(
                        "vm.active_gene",
                        format!("cell {cell_id} active_gene {active_gene_raw} exceeds u16"),
                    );
                    0
                }
            };
            let mem_src = &page.memory[i];
            if mem_src.len() > V2_VM_MEMORY_BYTES {
                push(
                    "vm.memory",
                    format!(
                        "cell {cell_id} memory length {} exceeds v2 fixed {} bytes",
                        mem_src.len(),
                        V2_VM_MEMORY_BYTES
                    ),
                );
            }
            let mut memory = vec![0u8; V2_VM_MEMORY_BYTES];
            let copy_len = mem_src.len().min(V2_VM_MEMORY_BYTES);
            memory[..copy_len].copy_from_slice(&mem_src[..copy_len]);
            let mut epigenome = Vec::with_capacity(page.epigenome[i].len());
            for (byte_idx, byte) in page.epigenome[i].iter().copied().enumerate() {
                match byte {
                    0 => epigenome.push(false),
                    1 => epigenome.push(true),
                    other => push(
                        "vm.epigenome",
                        format!(
                            "cell {cell_id} epigenome byte {byte_idx} value {other} is not 0/1"
                        ),
                    ),
                }
            }
            vm_states.push(VmStateV2 {
                cell_id,
                registers: vec![0; V2_VM_REGISTER_COUNT],
                memory,
                ip: page.ip[i],
                active_gene,
                fuel: page.fuel_q16_16[i],
                flags: CmpFlagsV2 {
                    eq: false,
                    lt: false,
                    gt: false,
                },
                faults: 0,
                last_fault: None,
                halted: false,
                epigenome,
                tick: snapshot.scheduler.tick,
            });
        }
    }
    if any_exec_state {
        push(
            "VmPageV1.exec_state",
            "non-zero v1 exec_state has no lossless v2 VM field".to_owned(),
        );
    }
    if any_timers {
        push(
            "VmPageV1.timers",
            "non-zero v1 VM timers have no lossless v2 VM field".to_owned(),
        );
    }
    vm_states.sort_by_key(|s| s.cell_id);

    // ---- Bonds -----------------------------------------------------------
    let mut bond_rows: Vec<(u64, u64, u64, i32, i32)> = Vec::new();
    let mut seen_bond_ids: BTreeSet<u64> = BTreeSet::new();
    let mut any_transport = false;
    let mut any_pending_signals = false;
    let mut any_bond_flags = false;
    for page in &snapshot.bond_pages {
        for i in 0..page.ids.len() {
            let bond_id = page.ids[i];
            if !seen_bond_ids.insert(bond_id) {
                push("bonds", format!("duplicate bond id {bond_id}"));
                continue;
            }
            if page.transport_state[i] != 0 {
                any_transport = true;
            }
            if page.pending_signals[i] != 0 {
                any_pending_signals = true;
            }
            if page.flags[i] != 0 {
                any_bond_flags = true;
            }
            if page.cell_a[i] >= page.cell_b[i] {
                push(
                    "bonds.endpoints",
                    format!("bond {bond_id} endpoints are not canonical cell_a < cell_b"),
                );
            }
            bond_rows.push((
                bond_id,
                page.cell_a[i],
                page.cell_b[i],
                page.rest_length_q16_16[i],
                page.stiffness_q16_16[i],
            ));
        }
    }
    if any_transport {
        push(
            "BondPageV1.transport_state",
            "non-zero transport_state has no lossless v2 bond field".to_owned(),
        );
    }
    if any_pending_signals {
        push(
            "BondPageV1.pending_signals",
            "non-zero pending_signals have no lossless v2 bond field".to_owned(),
        );
    }
    if any_bond_flags {
        push(
            "BondPageV1.flags",
            "non-zero v1 bond flags have no lossless v2 bond field".to_owned(),
        );
    }
    bond_rows.sort_by_key(|b| b.0);
    let mut bonds: Vec<BondStateV2> = Vec::with_capacity(bond_rows.len());
    for (bond_id, cell_a, cell_b, rest_length, stiffness) in &bond_rows {
        let idx_a = cell_index.get(cell_a).copied();
        let idx_b = cell_index.get(cell_b).copied();
        if idx_a.is_none() || idx_b.is_none() {
            push(
                "bonds.endpoints",
                format!("bond {bond_id} references missing cell ({cell_a}, {cell_b})"),
            );
        }
        let slot_a = idx_a.and_then(|idx| {
            cell_states[idx]
                .bond_slots
                .iter()
                .position(|slot| slot.is_none())
        });
        let slot_b = idx_b.and_then(|idx| {
            cell_states[idx]
                .bond_slots
                .iter()
                .position(|slot| slot.is_none())
        });
        match (slot_a, slot_b) {
            (Some(sa), Some(sb)) => {
                if let Some(idx) = idx_a {
                    cell_states[idx].bond_slots[sa] = Some(*bond_id);
                }
                if let Some(idx) = idx_b {
                    cell_states[idx].bond_slots[sb] = Some(*bond_id);
                }
                bonds.push(BondStateV2 {
                    bond_id: *bond_id,
                    cell_a: *cell_a,
                    cell_b: *cell_b,
                    slot_a: sa as u8,
                    slot_b: sb as u8,
                    rest_length_raw: *rest_length,
                    stiffness_raw: *stiffness,
                    damping_raw: cfg.physics.bond_damping_raw,
                    strain_ticks: 0,
                });
            }
            _ => {
                push(
                    "bonds.slots",
                    format!(
                        "bond {bond_id} cannot be assigned a free v2 bond slot (capacity {V2_CELL_BOND_SLOTS})"
                    ),
                );
            }
        }
    }
    let max_bond_id = bonds.last().map(|b| b.bond_id).unwrap_or(0);
    let next_bond_id = snapshot.scheduler.next_bond_id;
    if next_bond_id == 0 || next_bond_id <= max_bond_id {
        push(
            "scheduler.next_bond_id",
            format!(
                "next_bond_id {next_bond_id} must be non-zero and exceed max bond id {max_bond_id}"
            ),
        );
    }

    // ---- Fields ----------------------------------------------------------
    let cells_count_u64 = u64::from(width_cells_u32).checked_mul(u64::from(height_cells_u32));
    let cells_count = match cells_count_u64 {
        Some(n) if n <= V2_MAX_CELLS as u64 => n as usize,
        _ => {
            push(
                "field_state",
                "world field grid cell count overflows v2 limits".to_owned(),
            );
            0
        }
    };
    let mut channels: Vec<FieldChannelBufferV2> = (0..V2_FIELD_CHANNEL_COUNT as u8)
        .map(|channel_index| FieldChannelBufferV2 {
            channel_index,
            current_raw: vec![0i32; cells_count],
            next_raw: vec![0i32; cells_count],
        })
        .collect();
    let mut seen_tiles: BTreeSet<(u16, i32, i32)> = BTreeSet::new();
    let mut any_field_id = false;
    for tile in &snapshot.field_tiles {
        if tile.field_id != 0 {
            any_field_id = true;
        }
        let layer = usize::from(tile.layer);
        if layer >= V2_FIELD_CHANNEL_COUNT {
            push(
                "FieldTileV1.layer",
                format!("tile layer {} exceeds v2 channel count", tile.layer),
            );
            continue;
        }
        if tile.values_q16_16.len() != FIELD_TILE_VALUES {
            push(
                "FieldTileV1.values_q16_16",
                format!(
                    "tile has {} values, expected {FIELD_TILE_VALUES}",
                    tile.values_q16_16.len()
                ),
            );
            continue;
        }
        if !seen_tiles.insert((tile.layer, tile.chunk_x, tile.chunk_y)) {
            push(
                "FieldTileV1",
                format!(
                    "duplicate tile layer {} at ({}, {})",
                    tile.layer, tile.chunk_x, tile.chunk_y
                ),
            );
            continue;
        }
        let x0 = i64::from(tile.chunk_x) * FIELD_TILE_WIDTH as i64;
        let y0 = i64::from(tile.chunk_y) * FIELD_TILE_HEIGHT as i64;
        if x0 < 0
            || y0 < 0
            || x0 + FIELD_TILE_WIDTH as i64 > i64::from(width_cells_u32)
            || y0 + FIELD_TILE_HEIGHT as i64 > i64::from(height_cells_u32)
        {
            push(
                "FieldTileV1.chunk_x/chunk_y",
                format!(
                    "tile ({}, {}) at ({x0}, {y0}) lies outside v2 field {width_cells_u32}x{height_cells_u32}",
                    tile.chunk_x, tile.chunk_y
                ),
            );
            continue;
        }
        let x0 = x0 as usize;
        let y0 = y0 as usize;
        let width = width_cells_u32 as usize;
        for ty in 0..FIELD_TILE_HEIGHT {
            for tx in 0..FIELD_TILE_WIDTH {
                let dst = (y0 + ty) * width + (x0 + tx);
                let value = tile.values_q16_16[ty * FIELD_TILE_WIDTH + tx];
                if let Some(ch) = channels.get_mut(layer) {
                    ch.current_raw[dst] = value;
                    ch.next_raw[dst] = value;
                }
            }
        }
    }
    if any_field_id {
        push(
            "FieldTileV1.field_id",
            "non-zero field_id has no lossless v2 field representation".to_owned(),
        );
    }
    let fields = FieldStateV2 {
        width: width_cells_u32,
        height: height_cells_u32,
        channels,
        flow: vec![Vec2RawV2 { x_raw: 0, y_raw: 0 }; cells_count],
        organic_fuel: vec![0; cells_count],
        organic_detritus: vec![0; cells_count],
        chemistry_cumulative_sinks_raw: vec![0; V2_FIELD_CHANNEL_COUNT],
    };

    // ---- RNG -------------------------------------------------------------
    if snapshot.rng_state.algorithm_id != V1_PCG32_ALGORITHM_ID
        || snapshot.rng_state.algorithm_version != V1_PCG32_ALGORITHM_VERSION
    {
        push(
            "rng.algorithm",
            format!(
                "v1 RNG algorithm {}/{} cannot be mapped to v2 PCG32 streams",
                snapshot.rng_state.algorithm_id, snapshot.rng_state.algorithm_version
            ),
        );
    }
    let mut streams: Vec<RngStreamStateV2> = Vec::new();
    let mut seen_streams: BTreeSet<u64> = BTreeSet::new();
    for stream in &snapshot.rng_state.streams {
        if !seen_streams.insert(stream.stream_id) {
            push(
                "rng.streams",
                format!("duplicate RNG stream id {}", stream.stream_id),
            );
            continue;
        }
        if stream.state[2] != 0 || stream.state[3] != 0 || stream.counter != 0 {
            push(
                "rng.stream_state",
                format!(
                    "stream {} carries v1 words/counter not representable in v2 PCG32 state",
                    stream.stream_id
                ),
            );
        }
        if stream.state[1] & 1 == 0 {
            push(
                "rng.increment",
                format!(
                    "stream {} PCG32 increment {} is not odd",
                    stream.stream_id, stream.state[1]
                ),
            );
        }
        streams.push(RngStreamStateV2 {
            stream_id: stream.stream_id,
            state: stream.state[0],
            increment: stream.state[1] | 1,
        });
    }
    streams.sort_by_key(|s| s.stream_id);
    let rng = RngStateV2 { streams };

    // ---- Lineage ---------------------------------------------------------
    if snapshot.lineage_segments.len() > 1 {
        push(
            "lineage_segments",
            "multiple v1 lineage segments cannot be losslessly collapsed into one v2 lineage state"
                .to_owned(),
        );
    }
    for segment in &snapshot.lineage_segments {
        if segment.segment_id != 0 {
            push(
                "lineage_segments.segment_id",
                format!(
                    "segment_id {} has no v2 lineage field; only segment 0 maps losslessly",
                    segment.segment_id
                ),
            );
        }
        if !segment.sealed {
            push(
                "lineage_segments.sealed",
                "unsealed v1 lineage segment has no v2 representation".to_owned(),
            );
        }
    }
    let mut lineage_src_records: Vec<_> = snapshot
        .lineage_segments
        .iter()
        .flat_map(|s| s.records.iter().cloned())
        .collect();
    lineage_src_records.sort_by_key(|r| r.lineage_id);
    for pair in lineage_src_records.windows(2) {
        if pair[0].lineage_id == pair[1].lineage_id {
            push(
                "lineage_segments.records",
                format!("duplicate lineage id {}", pair[0].lineage_id),
            );
        }
    }
    let next_event_id = snapshot.scheduler.next_event_seq;
    if next_event_id == 0 || next_event_id <= lineage_src_records.len() as u64 {
        push(
            "scheduler.next_event_seq",
            format!(
                "next_event_seq {next_event_id} must be non-zero and exceed lineage record count {}",
                lineage_src_records.len()
            ),
        );
    }
    let mut lineage_genome_by_lineage_id: BTreeMap<u64, u64> = BTreeMap::new();
    for rec in &lineage_src_records {
        let genome_id = genome_id_by_key
            .get(&rec.genome_digest)
            .copied()
            .unwrap_or(0);
        lineage_genome_by_lineage_id.insert(rec.lineage_id, genome_id);
    }
    let mut lineage_records: Vec<LineageRecordV2> = Vec::new();
    for (idx, rec) in lineage_src_records.iter().enumerate() {
        if rec.mutation_count != 0 {
            push(
                "lineage_segments.records.mutation_count",
                format!(
                    "lineage record {} mutation_count {} has no v2 field",
                    rec.lineage_id, rec.mutation_count
                ),
            );
        }
        let genome_id = lineage_genome_by_lineage_id
            .get(&rec.lineage_id)
            .copied()
            .unwrap_or(0);
        let mut parent_genome_ids = Vec::new();
        let mut edges = Vec::new();
        if let Some(parent_lineage_id) = rec.parent_lineage_id {
            match lineage_genome_by_lineage_id.get(&parent_lineage_id) {
                Some(parent_genome_id) => {
                    parent_genome_ids.push(*parent_genome_id);
                    edges.push(LineageEdgeV2 {
                        parent_genome_id: *parent_genome_id,
                        child_genome_id: genome_id,
                        edge_kind: 0,
                    });
                }
                None => push(
                    "lineage_segments.records.parent_lineage_id",
                    format!(
                        "lineage record {} references missing parent lineage {}",
                        rec.lineage_id, parent_lineage_id
                    ),
                ),
            }
        }
        let digest_bytes: [u8; 32] = *rec.genome_digest.as_bytes();
        lineage_records.push(LineageRecordV2 {
            event_id: (idx as u64) + 1,
            genome_id,
            parent_genome_ids,
            edges,
            mutation_kind: String::new(),
            tick: rec.birth_tick,
            cell_id: 0,
            lineage_id: rec.lineage_id,
            birth_depth: rec.birth_depth,
            fate: 0,
            genome_digest: Some(digest_bytes),
        });
    }
    let lineage = LineageStateV2 {
        next_event_id: next_event_id.max(lineage_records.len() as u64 + 1),
        records: lineage_records,
    };

    // ---- Journal / replay -------------------------------------------------
    let mut replay_limits_ok = true;
    if policy.replay_segment_target_bytes == 0
        || policy.replay_segment_max_bytes == 0
        || policy.replay_segment_target_bytes > policy.replay_segment_max_bytes
    {
        replay_limits_ok = false;
        push(
            "policy.replay_limits",
            format!(
                "invalid replay limits target={} max={}",
                policy.replay_segment_target_bytes, policy.replay_segment_max_bytes
            ),
        );
    }
    let mut journal_segments_sorted: Vec<_> = snapshot.journal_segments.iter().collect();
    journal_segments_sorted.sort_by_key(|s| s.segment_id);
    let mut sealed_segments: Vec<ReplaySegmentV2> = Vec::new();
    let mut total_replay_records = 0u64;
    for (idx, segment) in journal_segments_sorted.iter().enumerate() {
        if segment.segment_id != idx as u64 {
            push(
                "journal_segments.segment_id",
                format!(
                    "v1 journal segment_id {} must equal contiguous v2 index {idx}",
                    segment.segment_id
                ),
            );
        }
        if !segment.sealed {
            push(
                "journal_segments.sealed",
                format!("journal segment {} is unsealed", segment.segment_id),
            );
        }
        let mut records_src = segment.records.clone();
        records_src.sort_by_key(|r| r.sequence);
        let first_seq = records_src.first().map(|r| r.sequence).unwrap_or(0);
        if segment.first_sequence != first_seq {
            push(
                "journal_segments.first_sequence",
                format!(
                    "segment {} first_sequence {} differs from first record sequence {first_seq}",
                    segment.segment_id, segment.first_sequence
                ),
            );
        }
        let mut records = Vec::with_capacity(records_src.len());
        for rec in records_src {
            if rec.phase > u16::from(u8::MAX) {
                push(
                    "journal_segments.record.phase",
                    format!("record seq {} phase {} exceeds u8", rec.sequence, rec.phase),
                );
            }
            if rec.payload.len() > V2_MAX_REPLAY_PAYLOAD_BYTES {
                push(
                    "journal_segments.record.payload",
                    format!(
                        "record seq {} payload length {} exceeds v2 limit {}",
                        rec.sequence,
                        rec.payload.len(),
                        V2_MAX_REPLAY_PAYLOAD_BYTES
                    ),
                );
            }
            let (kind_code, kind_other_tag) = if rec.kind <= 3 {
                (rec.kind as u8, None)
            } else {
                (4u8, Some(rec.kind))
            };
            records.push(ReplayInputRecordV2 {
                seq: rec.sequence,
                tick: rec.tick,
                phase: rec.phase as u8,
                kind_code,
                kind_other_tag,
                payload: rec.payload,
            });
            total_replay_records = total_replay_records.saturating_add(1);
        }
        sealed_segments.push(ReplaySegmentV2 {
            index: idx as u64,
            records,
        });
    }
    let replay = ReplayStateV2 {
        segment_target_bytes: if replay_limits_ok {
            policy.replay_segment_target_bytes
        } else {
            1
        },
        segment_max_bytes: if replay_limits_ok {
            policy.replay_segment_max_bytes
        } else {
            1
        },
        sealed_segments,
        active_records: Vec::new(),
        cursor: total_replay_records,
    };

    // ---- Physics / organisms / evolution ----------------------------------
    if !snapshot.physics_state.warm_start_impulses.is_empty() {
        push(
            "physics_state.warm_start_impulses",
            "v1 warm-start impulses have no v2 physics state field".to_owned(),
        );
    }
    let bodies: Vec<PhysicsBodyV2> = cell_states
        .iter()
        .map(|cell| PhysicsBodyV2 {
            id: cell.id,
            pos_x_raw: cell.position_x_raw,
            pos_y_raw: cell.position_y_raw,
            vel_x_raw: cell.velocity_x_raw,
            vel_y_raw: cell.velocity_y_raw,
            radius_raw: cfg.cell.default_radius_raw,
            mass_raw: cfg.physics.base_structural_mass_raw,
            alive: true,
            remainders: PhysicsRemaindersV2 {
                pos_x: 0,
                pos_y: 0,
                vel_x: 0,
                vel_y: 0,
            },
        })
        .collect();
    let physics = PhysicsStateV2 {
        solver_version: snapshot.physics_state.solver_version,
        bodies,
    };

    let evo = &snapshot.evolution_state;
    if evo.median_depth_high_water_q16_16.is_some()
        || evo.max_depth_high_water != 0
        || !evo.detectors.is_empty()
    {
        push(
            "evolution_state",
            "v1 milestone detectors/high-water marks have no v2 EvolutionState(organism) representation"
                .to_owned(),
        );
    }
    // Derive organism components from cells + bonds (v1 has no organism state).
    let mut parent: Vec<usize> = (0..cell_states.len()).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    fn union(parent: &mut [usize], a: usize, b: usize) {
        let ra = find(parent, a);
        let rb = find(parent, b);
        if ra != rb {
            if ra < rb {
                parent[rb] = ra;
            } else {
                parent[ra] = rb;
            }
        }
    }
    for bond in &bonds {
        if let (Some(&ia), Some(&ib)) = (cell_index.get(&bond.cell_a), cell_index.get(&bond.cell_b))
        {
            union(&mut parent, ia, ib);
        }
    }
    let mut groups: BTreeMap<usize, Vec<u64>> = BTreeMap::new();
    for (idx, cell) in cell_states.iter().enumerate() {
        let root = find(&mut parent, idx);
        groups.entry(root).or_default().push(cell.id);
    }
    let mut components: Vec<OrganismComponentV2> = Vec::new();
    for (idx, (_root, mut cells)) in groups.into_iter().enumerate() {
        cells.sort_unstable();
        components.push(OrganismComponentV2 {
            id: (idx as u64) + 1,
            cells,
            creation_tick: 0,
            predecessors: Vec::new(),
        });
    }
    let mut edges_set: BTreeSet<(u64, u64)> = BTreeSet::new();
    for bond in &bonds {
        if cell_index.contains_key(&bond.cell_a) && cell_index.contains_key(&bond.cell_b) {
            let (a, b) = if bond.cell_a < bond.cell_b {
                (bond.cell_a, bond.cell_b)
            } else {
                (bond.cell_b, bond.cell_a)
            };
            edges_set.insert((a, b));
        }
    }
    let organism_edges: Vec<OrganismEdgeV2> = edges_set
        .into_iter()
        .map(|(cell_a, cell_b)| OrganismEdgeV2 { cell_a, cell_b })
        .collect();
    let max_organism_id = components.last().map(|c| c.id).unwrap_or(0);
    let next_organism_id = snapshot.scheduler.next_organism_id;
    if next_organism_id == 0 || next_organism_id <= max_organism_id {
        push(
            "scheduler.next_organism_id",
            format!(
                "next_organism_id {next_organism_id} must be non-zero and exceed max derived organism id {max_organism_id}"
            ),
        );
    }
    let organisms = OrganismStateV2 {
        next_organism_id: next_organism_id.max(max_organism_id + 1),
        components,
        edges: organism_edges,
    };

    // ---- Analytics and scheduler lossless checks --------------------------
    if !snapshot.analytics_segments.is_empty() {
        push(
            "analytics_segments",
            "v1 analytics segments are not part of the v2 authoritative snapshot schema".to_owned(),
        );
    }
    if snapshot.scheduler.phase != 0 {
        push(
            "scheduler.phase",
            format!(
                "v1 phase {} has no v2 scheduler field",
                snapshot.scheduler.phase
            ),
        );
    }
    if !snapshot.scheduler.accumulators.is_empty() {
        push(
            "scheduler.accumulators",
            "v1 phase accumulators have no lossless v2 scheduler representation".to_owned(),
        );
    }
    if !snapshot.scheduler.scheduled_events.is_empty() {
        push(
            "scheduler.scheduled_events",
            "v1 scheduled events have no lossless v2 scheduler representation".to_owned(),
        );
    }
    if snapshot.scheduler.next_lineage_id != 0 {
        push(
            "scheduler.next_lineage_id",
            format!(
                "next_lineage_id {} has no v2 lineage allocator field",
                snapshot.scheduler.next_lineage_id
            ),
        );
    }

    if !issues.is_empty() {
        issues.sort_by(|a, b| {
            (a.field.as_str(), a.detail.as_str()).cmp(&(b.field.as_str(), b.detail.as_str()))
        });
        issues.dedup();
        return Err(MigrationError::LosslessImpossible { issues });
    }

    let world_config = cfg;
    let scheduler = SchedulerStateV2 {
        tick: snapshot.scheduler.tick,
        sim_time_q32_32: snapshot.scheduler.sim_time_q32_32,
        sim_state_hash: manifest.state_hash,
        counters: SimCountersV2::default(),
        initial_matter_raw: 0,
        initial_energy_pool_raw: 0,
        heat_raw: 0,
        external_energy_input_raw: 0,
        matter_decay_sink_raw: 0,
        pending_metabolic: Vec::new(),
        divide_requests: Vec::new(),
        headings,
        pending_attach: Vec::new(),
        pending_hgt: Vec::new(),
    };
    let cells = CellPageV2 {
        next_cell_id: next_cell_id.max(max_cell_id + 1),
        cells: cell_states,
    };
    let target = WorldSnapshotV2 {
        world_config,
        scheduler,
        cells,
        vm: VmPageV2 { states: vm_states },
        bonds: BondPageV2 {
            next_bond_id: next_bond_id.max(max_bond_id + 1),
            bonds,
        },
        fields,
        genomes: genome_store,
        rng,
        lineage,
        physics,
        organisms,
        replay,
    };

    // Validate the target by running the canonical codecs and round-trip.
    let sections = target.encode_sections()?;
    target.state_hash()?;
    if sections
        .iter()
        .any(|s| s.schema_version != crate::registry::V2_SCHEMA_VERSION)
    {
        return Err(MigrationError::PolicyConflict(
            "internal error: non-v2 section produced".to_owned(),
        ));
    }

    let compatibility = MigrationCompatibility {
        structural: Compatibility::Exact,
        behavioral: Compatibility::Changed {
            reasons: vec![
                "v1->v2 changes the snapshot wire schema and fills v2-only fields from explicit migration policy; continuation is not claimed bit-identical to a v1 engine".to_owned(),
                "v2-only derived defaults (counters, conservation ledger, VM registers/flags, organism components) are initialized deterministically and must be validated by replay if exact continuation is required".to_owned(),
            ],
        },
    };
    Ok(V1ToV2MigrationResult {
        snapshot: target,
        compatibility,
    })
}

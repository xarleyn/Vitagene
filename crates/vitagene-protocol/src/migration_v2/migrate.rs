use super::*;

use super::config::validate_config;
use super::fields::build_fields;
use super::genomes::build_genomes;
use super::lineage::build_lineage;
use super::replay::build_replay;
use super::rng::build_rng;
use super::state::build_physics_organisms;
use super::structural::{build_bonds, build_cells, build_vm};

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
    let (width_cells_u32, height_cells_u32) = validate_config(cfg_v1, &cfg, &mut push);

    let (genome_store, genome_id_by_key, depth_by_genome_digest) =
        build_genomes(snapshot, cfg_v1, &mut push);

    let (mut cell_states, headings, cell_index) = build_cells(
        snapshot,
        &cfg,
        &genome_id_by_key,
        &depth_by_genome_digest,
        &mut push,
    );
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

    let vm_states = build_vm(snapshot, &mut push);

    let (bonds, max_bond_id, next_bond_id) =
        build_bonds(snapshot, &cfg, &cell_index, &mut cell_states, &mut push);

    let fields = build_fields(snapshot, width_cells_u32, height_cells_u32, &mut push);
    let rng = build_rng(snapshot, &mut push);
    let lineage = build_lineage(snapshot, &genome_id_by_key, &mut push);
    let replay = build_replay(snapshot, policy, &mut push);
    let (physics, organisms) =
        build_physics_organisms(snapshot, &cfg, &cell_states, &cell_index, &bonds, &mut push);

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
        obstructions: Vec::new(),
        headings,
        pending_attach: Vec::new(),
        pending_hgt: Vec::new(),
        combat: None,
        surface: None,
        transmission: None,
        abiotic: None,
        mutation: None,
        conjugation: None,
        differentiation: None,
        action_state: None,
        phenotype: None,
        careers: None,
        long_state: None,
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

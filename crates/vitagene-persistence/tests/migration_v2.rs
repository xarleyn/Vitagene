//! Explicit v1->v2 migration, dry-run/idempotency/conflict, downgrade refusal
//! and unified-reader tests.

use std::fs;
use std::path::Path;

use tempfile::TempDir;
use vitagene_persistence::{
    CheckpointFilter, CommitRequest, LoadedSnapshot, MigrationV1ToV2Request, PersistenceError,
    ProvenanceFilter, WorldRepository,
};
use vitagene_protocol::dto::{
    CellPageV1, EvolutionStateV1, GenomeV1, PhysicsStateV1, RngStateV1, RngStreamV1,
    SchedulerStateV1, TopologyV1, VmPageV1,
};
use vitagene_protocol::{
    BranchId, CheckpointId, MigrationError, ObjectKind, ProtocolError, V1_SCHEMA_VERSION,
    V1ToV2MigrationPolicy, WorldSnapshot, WorldSnapshotV2, compute_content_digest,
};

fn branch(id: u128) -> BranchId {
    BranchId::from_u128(id)
}

fn engine() -> &'static str {
    "vitagene-migration-test"
}

fn migratable_v1() -> WorldSnapshot {
    let mut base = WorldSnapshot::fixture_v1();
    base.world_config.scenario_id = String::new();
    base.world_config.chunk_size = 16;
    base.world_config.width_chunks = 1;
    base.world_config.height_chunks = 1;
    let genome = GenomeV1::new(1, vec![0x10, 0x20, 0x30]);
    let payload = genome.encode_payload().unwrap();
    let genome_digest = compute_content_digest(ObjectKind::Genome, V1_SCHEMA_VERSION, &payload);
    base.genomes = vec![genome];
    base.scheduler = SchedulerStateV1 {
        schema_version: V1_SCHEMA_VERSION,
        tick: 5,
        sim_time_q32_32: 5i64 << 32,
        phase: 0,
        accumulators: Vec::new(),
        scheduled_events: Vec::new(),
        next_cell_id: 2,
        next_bond_id: 1,
        next_organism_id: 2,
        next_lineage_id: 0,
        next_event_seq: 1,
    };
    base.cell_pages = vec![CellPageV1 {
        schema_version: V1_SCHEMA_VERSION,
        start_id: 0,
        ids: vec![1],
        pos_x_q16_16: vec![100],
        pos_y_q16_16: vec![-200],
        vel_x_q16_16: vec![10],
        vel_y_q16_16: vec![-20],
        orientation_q16_16: vec![1234],
        age_ticks: vec![3],
        integrity_q16_16: vec![65_000],
        energy_q16_16: vec![5_000],
        resources_q16_16: vec![0],
        phenotype_q16_16: vec![0],
        genome_digests: vec![genome_digest],
    }];
    base.vm_pages = vec![VmPageV1 {
        schema_version: V1_SCHEMA_VERSION,
        start_id: 0,
        ids: vec![1],
        ip: vec![7],
        active_gene: vec![2],
        exec_state: vec![0],
        fuel_q16_16: vec![100],
        timers: vec![0],
        memory: vec![vec![1, 2, 3]],
        epigenome: vec![vec![0, 1]],
    }];
    base.bond_pages = Vec::new();
    base.field_tiles = Vec::new();
    base.rng_state = RngStateV1 {
        schema_version: V1_SCHEMA_VERSION,
        algorithm_id: 1,
        algorithm_version: 1,
        streams: vec![RngStreamV1 {
            stream_id: 0,
            state: [42, 7, 0, 0],
            counter: 0,
        }],
    };
    base.lineage_segments = Vec::new();
    base.journal_segments = Vec::new();
    base.analytics_segments = Vec::new();
    base.physics_state = PhysicsStateV1 {
        schema_version: V1_SCHEMA_VERSION,
        solver_version: 1,
        warm_start_impulses: Vec::new(),
    };
    base.evolution_state = EvolutionStateV1 {
        schema_version: V1_SCHEMA_VERSION,
        median_depth_high_water_q16_16: None,
        max_depth_high_water: 0,
        detectors: Vec::new(),
    };
    base
}

fn policy_for(v1: &WorldSnapshot) -> V1ToV2MigrationPolicy {
    let mut cfg = WorldSnapshotV2::fixture_v2().world_config;
    cfg.world_id = v1.world_config.world_id;
    cfg.isa_version = v1.world_config.isa_version;
    cfg.ruleset_version = v1.world_config.ruleset_version;
    cfg.ruleset_hash = v1.world_config.ruleset_hash;
    cfg.determinism_profile = v1.world_config.determinism_profile.clone();
    cfg.seed = v1.world_config.seed;
    cfg.geometry.width_cells = v1.world_config.width_chunks * u32::from(v1.world_config.chunk_size);
    cfg.geometry.height_cells =
        v1.world_config.height_chunks * u32::from(v1.world_config.chunk_size);
    cfg.geometry.chunk_size = u32::from(v1.world_config.chunk_size);
    cfg.geometry.boundary_toroidal = v1.world_config.topology == TopologyV1::Toroidal;
    cfg.cadence.base_hz = u32::from(v1.world_config.tick_rate_hz);
    cfg.physics.tick_hz = u32::from(v1.world_config.tick_rate_hz);
    V1ToV2MigrationPolicy::new(cfg)
}

fn count_vgo_files(dir: &Path) -> usize {
    fn walk(dir: &Path, out: &mut usize) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("vgo") {
                *out += 1;
            }
        }
    }
    let mut out = 0;
    walk(dir, &mut out);
    out
}

fn provenance_count(
    repo: &WorldRepository,
    world_id: vitagene_protocol::WorldId,
    branch_id: BranchId,
) -> usize {
    repo.catalog()
        .query_provenance(&ProvenanceFilter {
            world_id: Some(world_id),
            branch_id: Some(branch_id),
            ..Default::default()
        })
        .unwrap()
        .len()
}

#[test]
fn migration_success_dry_run_idempotency_conflict_and_originals_untouched() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let v1 = migratable_v1();
    let world_id = v1.world_config.world_id;
    let source = repo
        .commit_snapshot(
            &v1,
            CommitRequest::manual(branch(1), None, engine())
                .with_branch_name("main")
                .with_pinned(true)
                .with_tags(vec!["orig".to_owned()]),
        )
        .unwrap();
    let source_manifest = repo.load_manifest(source).unwrap();
    let source_state_hash = source_manifest.state_hash;
    let source_tags = repo.list_tags(source).unwrap();
    let cas_before = count_vgo_files(&repo.cas().objects_dir());

    let request =
        MigrationV1ToV2Request::new(source, branch(2), "migrated", engine(), policy_for(&v1))
            .with_pinned(false)
            .with_tags(vec!["migrated".to_owned()])
            .with_created_at_unix(1_700_000_000)
            .with_dry_run(true);

    // Dry-run: complete plan with no CAS/catalog/provenance side effects.
    let dry = repo.migrate_v1_to_v2(&request).unwrap();
    assert!(dry.dry_run);
    assert!(!dry.already_present);
    assert!(dry.provenance_id.is_none());
    assert_eq!(dry.plan.source_checkpoint, source);
    assert_eq!(dry.plan.source_state_hash, source_state_hash);
    assert_eq!(dry.plan.target_snapshot_schema_version, 2);
    assert_ne!(dry.plan.target_checkpoint_id, source);
    assert_ne!(dry.plan.target_state_hash, source_state_hash);
    assert!(dry.plan.compatibility.structurally_compatible());
    assert!(!dry.plan.compatibility.behaviorally_exact());
    assert!(!dry.plan.compatibility.behavioral.reasons().is_empty());
    assert!(dry.plan.provenance.is_some());
    assert_eq!(count_vgo_files(&repo.cas().objects_dir()), cas_before);
    assert_eq!(
        repo.list_checkpoints(&CheckpointFilter::default())
            .unwrap()
            .len(),
        1
    );
    assert_eq!(repo.list_branches().unwrap().len(), 1);
    assert_eq!(provenance_count(&repo, world_id, branch(2)), 0);

    // Execute: commits one new v2 checkpoint on a new branch.
    let execute = request.clone().with_dry_run(false);
    let result = repo.migrate_v1_to_v2(&execute).unwrap();
    assert!(!result.dry_run);
    assert!(!result.already_present);
    assert_eq!(
        result.plan.target_checkpoint_id,
        dry.plan.target_checkpoint_id
    );
    assert_eq!(result.plan.target_state_hash, dry.plan.target_state_hash);
    assert!(result.provenance_id.is_some());
    let target = result.plan.target_checkpoint_id;
    assert_eq!(repo.branch_head(branch(2)).unwrap(), Some(target));
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(source));

    // Source originals/pins/tags/branch are untouched.
    assert_eq!(repo.load_checkpoint(source).unwrap(), v1);
    assert_eq!(repo.load_manifest(source).unwrap(), source_manifest);
    assert!(repo.is_pinned(source).unwrap());
    assert_eq!(repo.list_tags(source).unwrap(), source_tags);
    assert_eq!(source_tags, vec!["orig".to_owned()]);

    // Target checkpoint is v2, canonical, loadable via both v2 and unified
    // readers, and differs from v1 in state_hash/manifest schema.
    let target_manifest = repo.load_manifest(target).unwrap();
    assert_eq!(target_manifest.snapshot_schema_version, 2);
    assert_eq!(target_manifest.parent_checkpoint_id, Some(source));
    assert_eq!(
        target_manifest.state_hash,
        result.plan.target_snapshot.state_hash().unwrap()
    );
    let target_manifest_bytes = target_manifest.encode_payload().unwrap();
    assert_eq!(
        vitagene_protocol::ManifestV1::decode_payload(&target_manifest_bytes).unwrap(),
        target_manifest
    );
    target_manifest.verify_state_hash().unwrap();
    let loaded_v2 = repo.load_checkpoint_v2(target).unwrap();
    assert_eq!(loaded_v2, result.plan.target_snapshot);
    assert_eq!(loaded_v2.cells.cells.len(), 1);
    assert_eq!(loaded_v2.cells.cells[0].id, 1);
    assert_eq!(loaded_v2.cells.cells[0].age_ticks, 3);
    assert_eq!(loaded_v2.cells.cells[0].birth_tick, 2);
    assert_eq!(loaded_v2.scheduler.headings[0].heading_raw, 1234);
    assert_eq!(loaded_v2.vm.states[0].memory[..3], [1, 2, 3]);
    assert_eq!(loaded_v2.vm.states[0].memory.len(), 64);
    assert_eq!(loaded_v2.vm.states[0].epigenome, vec![false, true]);
    assert_eq!(loaded_v2.genomes.entries.len(), 1);
    assert_eq!(loaded_v2.organisms.components.len(), 1);
    assert_eq!(loaded_v2.organisms.components[0].cells, vec![1]);
    assert_eq!(loaded_v2.physics.bodies.len(), 1);

    let unified_source = repo.load_checkpoint_unified(source).unwrap();
    assert_eq!(unified_source.schema_version(), 1);
    assert_eq!(unified_source.as_v1(), Some(&v1));
    let unified_target = repo.load_checkpoint_unified(target).unwrap();
    assert_eq!(unified_target.schema_version(), 2);
    assert_eq!(unified_target.as_v2(), Some(&loaded_v2));
    assert!(matches!(unified_target.snapshot, LoadedSnapshot::V2(_)));

    assert!(!repo.is_pinned(target).unwrap());
    assert_eq!(repo.list_tags(target).unwrap(), vec!["migrated".to_owned()]);
    assert!(repo.verify(true).unwrap().is_ok());

    // Provenance sidecar record was committed atomically.
    let rows = repo
        .catalog()
        .query_provenance(&ProvenanceFilter {
            world_id: Some(world_id),
            branch_id: Some(branch(2)),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, result.provenance_id.unwrap());
    assert_eq!(rows[0].context.tick, 5);
    assert_eq!(rows[0].context.phase, "migration");
    assert_eq!(
        rows[0].record.content_hash,
        rows[0].record.approval.content_hash
    );
    assert!(
        rows[0]
            .record
            .idempotency_key
            .as_str()
            .starts_with("migrate-v1-v2-")
    );

    // Idempotent repeat returns the same target without new rows/object writes.
    let files_after_first = count_vgo_files(&repo.cas().objects_dir());
    let repeat = repo.migrate_v1_to_v2(&execute).unwrap();
    assert!(repeat.already_present);
    assert_eq!(repeat.plan.target_checkpoint_id, target);
    assert_eq!(repeat.provenance_id, result.provenance_id);
    assert_eq!(
        count_vgo_files(&repo.cas().objects_dir()),
        files_after_first
    );
    assert_eq!(
        repo.list_checkpoints(&CheckpointFilter::default())
            .unwrap()
            .len(),
        2
    );
    assert_eq!(provenance_count(&repo, world_id, branch(2)), 1);

    // Typed conflict: target branch already exists with a different head than
    // the expected precondition.
    let wrong_head = execute
        .clone()
        .with_expected_target_head(Some(CheckpointId::from_bytes([0x77; 32])));
    let err = repo.migrate_v1_to_v2(&wrong_head).unwrap_err();
    assert!(
        matches!(err, PersistenceError::MigrationConflict(_)),
        "unexpected error: {err:?}"
    );

    // Migrating onto the source branch itself is refused to keep originals
    // and branch heads untouched.
    let same_branch =
        MigrationV1ToV2Request::new(source, branch(1), "main-renamed", engine(), policy_for(&v1));
    let err = repo.migrate_v1_to_v2(&same_branch).unwrap_err();
    assert!(matches!(err, PersistenceError::MigrationConflict(_)));

    // A different source producing a different target checkpoint conflicts
    // with the existing target branch head.
    let mut v1_b = v1.clone();
    v1_b.scheduler.tick = 6;
    let source_b = repo
        .commit_snapshot(
            &v1_b,
            CommitRequest::autosave(branch(1), Some(source), engine()),
        )
        .unwrap();
    let other_source =
        MigrationV1ToV2Request::new(source_b, branch(2), "migrated", engine(), policy_for(&v1_b));
    let err = repo.migrate_v1_to_v2(&other_source).unwrap_err();
    assert!(
        matches!(err, PersistenceError::MigrationConflict(_)),
        "unexpected error: {err:?}"
    );
    assert_eq!(repo.branch_head(branch(2)).unwrap(), Some(target));

    // Without provenance opt-in no sidecar record is added.
    let mut v1_c = v1.clone();
    v1_c.scheduler.tick = 7;
    let source_c = repo
        .commit_snapshot(
            &v1_c,
            CommitRequest::autosave(branch(1), Some(source_b), engine()),
        )
        .unwrap();
    let no_prov = MigrationV1ToV2Request::new(
        source_c,
        branch(3),
        "no-provenance",
        engine(),
        policy_for(&v1_c),
    )
    .with_record_provenance(false);
    let res = repo.migrate_v1_to_v2(&no_prov).unwrap();
    assert!(res.provenance_id.is_none());
    assert!(res.plan.provenance.is_none());
    assert_eq!(provenance_count(&repo, world_id, branch(3)), 0);

    // Hard v2->v1 downgrade refusal does not mutate anything.
    let files_before_downgrade = count_vgo_files(&repo.cas().objects_dir());
    let checkpoints_before = repo
        .list_checkpoints(&CheckpointFilter::default())
        .unwrap()
        .len();
    let err = repo.downgrade_v2_to_v1(target).unwrap_err();
    assert!(
        matches!(
            err,
            PersistenceError::DowngradeNotSupported {
                checkpoint_id,
                from_schema: 2,
                to_schema: 1,
                ..
            } if checkpoint_id == target
        ),
        "unexpected error: {err:?}"
    );
    assert_eq!(
        count_vgo_files(&repo.cas().objects_dir()),
        files_before_downgrade
    );
    assert_eq!(
        repo.list_checkpoints(&CheckpointFilter::default())
            .unwrap()
            .len(),
        checkpoints_before
    );
    assert_eq!(repo.branch_head(branch(2)).unwrap(), Some(target));
    assert_eq!(repo.load_checkpoint_v2(target).unwrap(), loaded_v2);

    // v1 reader rejects v2 checkpoints explicitly (no partial load).
    assert!(matches!(
        repo.load_checkpoint(target),
        Err(PersistenceError::Protocol(
            ProtocolError::UnsupportedSnapshotSchemaVersion(2)
        ))
    ));
    // v1 .vgs export of a v2 checkpoint is a hard downgrade refusal.
    let out = dir.path().join("downgrade.vgs");
    let err = repo.export_vgs(&[target], &out).unwrap_err();
    assert!(
        matches!(
            err,
            PersistenceError::DowngradeNotSupported {
                checkpoint_id,
                from_schema: 2,
                to_schema: 1,
                ..
            } if checkpoint_id == target
        ),
        "unexpected error: {err:?}"
    );
    assert!(!out.exists());
}

#[test]
fn migration_lossless_impossible_typed_error_and_no_mutation() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let fixture = WorldSnapshot::fixture_v1();
    let source = repo
        .commit_snapshot(
            &fixture,
            CommitRequest::manual(branch(1), None, engine())
                .with_branch_name("main")
                .with_pinned(true)
                .with_tags(vec!["keep".to_owned()]),
        )
        .unwrap();
    let manifest = repo.load_manifest(source).unwrap();
    let cas_before = count_vgo_files(&repo.cas().objects_dir());
    let request = MigrationV1ToV2Request::new(
        source,
        branch(2),
        "migrated",
        engine(),
        policy_for(&fixture),
    );

    let err = repo.migrate_v1_to_v2(&request).unwrap_err();
    match err {
        PersistenceError::Migration(MigrationError::LosslessImpossible { issues }) => {
            assert!(!issues.is_empty());
            let fields: Vec<&str> = issues.iter().map(|i| i.field.as_str()).collect();
            assert!(fields.contains(&"world_config.scenario_id"), "{fields:?}");
            assert!(fields.contains(&"scheduler.accumulators"), "{fields:?}");
            assert!(fields.contains(&"scheduler.next_lineage_id"), "{fields:?}");
            assert!(
                fields.contains(&"CellPageV1.resources_q16_16"),
                "{fields:?}"
            );
            assert!(fields.contains(&"BondPageV1.transport_state"), "{fields:?}");
            assert!(fields.contains(&"evolution_state"), "{fields:?}");
        }
        other => panic!("expected LosslessImpossible, got {other:?}"),
    }
    assert_eq!(count_vgo_files(&repo.cas().objects_dir()), cas_before);
    assert_eq!(
        repo.list_checkpoints(&CheckpointFilter::default())
            .unwrap()
            .len(),
        1
    );
    assert_eq!(repo.list_branches().unwrap().len(), 1);
    assert_eq!(
        provenance_count(&repo, fixture.world_config.world_id, branch(2)),
        0
    );
    assert!(repo.is_pinned(source).unwrap());
    assert_eq!(repo.list_tags(source).unwrap(), vec!["keep".to_owned()]);
    assert_eq!(repo.load_checkpoint(source).unwrap(), fixture);
    assert_eq!(repo.load_manifest(source).unwrap(), manifest);
}

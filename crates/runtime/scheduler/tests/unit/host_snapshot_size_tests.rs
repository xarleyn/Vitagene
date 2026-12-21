use super::*;
use crate::ActionEnvelope;
use tempfile::TempDir;
use vitagene_core::{Fx, Vec2};
use vitagene_genevm::ActionIntent;
use vitagene_morphogenesis::ComponentTracker;
use vitagene_persistence::{CasLimits, VgsImportOptions};
use vitagene_protocol::snapshot_v2::{
    CellInstructionCounterV2, MAX_INSTRUCTION_HISTORY, SchedulerLongStateV2,
};
use vitagene_protocol::{DEFAULT_MAX_RAW_OBJECT_BYTES, ObjectKind, PAGED_SECTION_SCHEMA};
use vitagene_signaling::SignalingConfig;
use vitagene_world::WorldConfig;

/// Form a chain with genuine mutual attachments. Merge adjacent pairs of
/// equal-sized runs so constructing the fixture does not require N² copies.
fn chain(count: u32) -> Simulation {
    assert!(count.is_power_of_two());
    let config = SimConfig {
        initial_cells: count,
        world: WorldConfig::new(count + 2, 2, Fx::from_int(2)),
        ..SimConfig::default()
    };
    let positions: Vec<_> = (0..count)
        .map(|i| Vec2::from_ints(2 * i as i32 + 1, 1))
        .collect();
    let genome = vitagene_genome::assemble("GENE Idle\n    HALT\nEND\n").unwrap();
    let mut sim = Simulation::new_with_founders_at(config, &[genome], Some(&positions)).unwrap();
    let mut span = 1;
    while span < count {
        let mut requests = Vec::new();
        for left in (span..count).step_by(2 * span as usize) {
            // Bonded neighbors are excluded. On the first pass the left
            // endpoint must skip its lower-ID neighbor if it has one.
            let rank = i32::from(span == 1 && left > 1);
            for (source, rank) in [(left, rank), (left + 1, 0)] {
                requests.push(ActionEnvelope::new(
                    sim.tick(),
                    CellId(u64::from(source)),
                    0,
                    ActionIntent::Attach {
                        target: Fx::from_int(rank).raw(),
                    },
                ));
            }
        }
        sim.resolve_action_envelopes(&requests).unwrap();
        span *= 2;
    }
    assert_eq!(sim.bonds().len(), count as usize - 1);
    assert_eq!(sim.components().component_count(), 1);
    assert!(sim.audit().balanced);
    sim
}

fn split_chain(sim: &mut Simulation) {
    let count = sim.cells.len();
    for cell in sim.cells.iter_mut().skip(1).step_by(2) {
        sim.heat_raw += i64::from(cell.energy_raw);
        cell.energy_raw = 0;
    }
    sim.step().unwrap();
    assert!(sim.audit().balanced);
    assert_eq!(sim.cells.len(), count / 2);
    assert!(sim.bonds.is_empty());
    assert_eq!(sim.components.component_count(), count / 2);
}

fn host(sim: Simulation, repo: WorldRepository) -> HostCore {
    HostCore::new(
        sim,
        Arc::new(HostShared::new()),
        Arc::new(Mutex::new(HostIdentity {
            world_id: HOST_WORLD_ID,
            branch_id: HOST_BRANCH_ID,
            world_epoch: HOST_WORLD_EPOCH,
            config: None,
        })),
        HOST_WORLD_ID,
        HOST_BRANCH_ID,
        HOST_WORLD_EPOCH,
        Some(HostPersistence::new(repo)),
        1,
        HostLimits::default(),
    )
}

fn save(core: &mut HostCore) -> SimReplyV1 {
    let command = SaveCommandV1 {
        reason: CheckpointReason::UserIntervention,
        label: None,
        pin: false,
    };
    let request = SimRequestV1::command(
        1,
        1,
        HOST_WORLD_ID,
        HOST_BRANCH_ID,
        HOST_WORLD_EPOCH,
        0,
        SimCommandV1::Save(command.clone()),
    );
    let (tx, rx) = mpsc::sync_channel(1);
    core.handle_save_command(request, tx, command);
    rx.recv().unwrap()
}

fn restore_or_fork(core: &mut HostCore, checkpoint_id: CheckpointId, fork: bool) -> SimReplyV1 {
    let command = if fork {
        SimCommandV1::Fork(ForkCommandV1 {
            checkpoint_id,
            branch_name: "field-copy".to_owned(),
        })
    } else {
        SimCommandV1::Restore(RestoreCommandV1 { checkpoint_id })
    };
    let request = SimRequestV1::command(
        if fork { 3 } else { 2 },
        1,
        core.world_id,
        core.branch_id,
        core.world_epoch,
        core.revision,
        command.clone(),
    );
    let (tx, rx) = mpsc::sync_channel(1);
    match command {
        SimCommandV1::Restore(cmd) => core.handle_restore_command(request, tx, cmd),
        SimCommandV1::Fork(cmd) => core.handle_fork_command(request, tx, cmd),
        _ => unreachable!(),
    }
    rx.recv().unwrap()
}

#[test]
fn default_host_saves_restores_and_forks_above_the_old_work_limit() {
    let config = SimConfig {
        initial_cells: 1,
        world: WorldConfig::new(640, 640, Fx::ONE),
        ..SimConfig::default()
    };
    let sim = Simulation::from_asm(config, G0_PHOTOTROPH_ASM).unwrap();
    let dir = TempDir::new().unwrap();
    let mut core = host(sim, WorldRepository::open(dir.path()).unwrap());
    let hash = core.sim.state_hash();
    let work = 11_468_805;
    let default_budget = core.limits.save_restore_work_budget;
    assert_eq!(default_budget, u64::MAX);
    assert_eq!(
        core.sim.current_snapshot_work_estimate(u64::MAX).unwrap(),
        work
    );
    core.limits.save_restore_work_budget = 10_000_000;
    let reply = save(&mut core);
    assert_eq!(reply.status, SimStatus::Rejected);
    let SimReplyBodyV1::Error(error) = reply.body else {
        panic!("expected work budget error");
    };
    assert_eq!(error.code, SimErrorCode::QuotaExceeded);
    assert!(error.detail.contains("11468805 > 10000000"));
    assert_no_save_started(&core);
    assert_eq!(core.sim.state_hash(), hash);

    core.limits.save_restore_work_budget = default_budget;
    let reply = save(&mut core);
    assert_eq!(reply.status, SimStatus::Accepted, "{reply:?}");
    core.pump_pending_saves();
    let job = &core.persistence.as_ref().unwrap().jobs[&1];
    assert_eq!(job.state, JobStateV1::Committed, "{job:?}");
    let checkpoint_id = job.checkpoint_id.unwrap();
    let restore = restore_or_fork(&mut core, checkpoint_id, false);
    assert_eq!(core.sim.state_hash(), hash);
    let fork = restore_or_fork(&mut core, checkpoint_id, true);
    assert_eq!(
        (restore.status, fork.status),
        (SimStatus::Completed, SimStatus::Completed),
        "committed {checkpoint_id:?}, restore {restore:?}, fork {fork:?}"
    );
    assert_ne!(core.branch_id, HOST_BRANCH_ID);
    assert_eq!(core.sim.state_hash(), hash);
}

fn assert_no_save_started(core: &HostCore) {
    let persistence = core.persistence.as_ref().unwrap();
    assert_eq!(persistence.next_job_id, 1);
    assert!(persistence.jobs.is_empty());
    assert!(persistence.pending_saves.is_empty());
    assert!(core.shared.drain_events().is_empty());
    assert!(persistence.repo.list_branches().unwrap().is_empty());
    assert!(
        std::fs::read_dir(persistence.repo.cas().objects_dir())
            .unwrap()
            .next()
            .is_none()
    );
}

fn field_world(signals: u8) -> Simulation {
    let config = SimConfig {
        initial_cells: 2,
        world: WorldConfig::new(19, 17, Fx::ONE),
        signaling: SignalingConfig::new(signals),
        ..SimConfig::default()
    };
    Simulation::from_asm(config, G0_PHOTOTROPH_ASM).unwrap()
}

#[test]
fn field_tile_preflight_matches_the_codec_at_and_above_the_cas_boundary() {
    for signals in [1, 2, 16] {
        for fits in [false, true] {
            let sim = field_world(signals);
            let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
            let bytes = snapshot.fields.encode_payload().unwrap().len() as u64;
            assert_eq!(field_tile_v2_bytes(19 * 17, 6 + u64::from(signals)), bytes);
            let limit = if fits { bytes } else { bytes - 1 };
            let dir = TempDir::new().unwrap();
            let limits = CasLimits {
                max_raw_bytes: limit,
                ..CasLimits::default()
            };
            let repo = WorldRepository::open_with_limits(dir.path(), limits).unwrap();
            let mut core = host(sim, repo);
            let before = core.sim.state_hash();
            let reply = save(&mut core);
            if fits {
                assert_eq!(reply.status, SimStatus::Accepted, "{reply:?}");
                core.pump_pending_saves();
                let persistence = core.persistence.as_ref().unwrap();
                let job = &persistence.jobs[&1];
                assert_eq!(job.state, JobStateV1::Committed, "{job:?}");
                let id = job.checkpoint_id.unwrap();
                let saved = persistence.repo.load_checkpoint_v2(id).unwrap();
                assert_eq!(saved.fields, snapshot.fields);
                let restore = restore_or_fork(&mut core, id, false);
                assert_eq!(restore.status, SimStatus::Completed, "{restore:?}");
            } else {
                assert_eq!(reply.status, SimStatus::Rejected);
                let SimReplyBodyV1::Error(error) = reply.body else {
                    panic!("expected FieldTile size error");
                };
                assert_eq!(error.code, SimErrorCode::NoSpace);
                assert!(!error.retryable);
                assert!(error.detail.contains("FieldTile"));
                assert!(error.detail.contains(&bytes.to_string()));
                assert!(error.detail.contains(&limit.to_string()));
                assert_no_save_started(&core);
            }
            assert_eq!(core.sim.state_hash(), before);
        }
    }
}

#[test]
fn field_count_checks_the_wire_limit_even_with_unlimited_cas_capacity() {
    let area = V2_MAX_FIELD_CELLS as u64;
    check_cell_limit("field_cells", area).unwrap();
    let error = check_cell_limit("field_cells", area + 1).unwrap_err();
    assert_eq!(error.code, SimErrorCode::PersistenceFailure);
    assert!(!error.retryable);
    assert!(error.detail.contains("field_cells"));
    assert_eq!(field_tile_v2_bytes(1024 * 1024, 7), 83_886_226);
    assert_eq!(field_tile_v2_bytes(u64::MAX, 22), u64::MAX);
}

#[test]
fn common_work_counts_vm_channels_and_each_genome_rounded_individually() {
    assert_eq!(genome_work([1, 63, 64, 65, 128].into_iter()), 7);
    for signals in [1, 16] {
        let dir = TempDir::new().unwrap();
        let mut core = host(
            field_world(signals),
            WorldRepository::open(dir.path()).unwrap(),
        );
        let work = |core: &HostCore| {
            let snapshot = core.sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
            let expected = 4 * 19 * 17 * (6 + u64::from(signals))
                + 2
                + snapshot.vm.states.len() as u64
                + (snapshot.genomes.entries[0].bytes.len() as u64).div_ceil(64);
            assert_eq!(
                core.sim.current_snapshot_work_estimate(u64::MAX).unwrap(),
                expected
            );
            assert_eq!(snapshot_work_estimate(&snapshot), expected);
            expected
        };
        let before = work(&core);
        core.limits.save_restore_work_budget = before - 1;
        let reply = save(&mut core);
        assert_eq!(reply.status, SimStatus::Rejected, "{reply:?}");
        assert_no_save_started(&core);
        // VM pages are independently populated. Do not proxy their count by
        // the number of live cells. This projection is never committed.
        assert!(core.sim.vm_states.remove(&CellId(1)).is_some());
        assert_eq!(work(&core), before - 1);
    }
}

#[test]
fn legacy_v2_restores_at_its_original_cost_and_v1_stays_repository_only() {
    let mut sim = field_world(1);
    sim.run_ticks(2).unwrap();
    let legacy = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    assert!(legacy.scheduler.long_state.is_none());
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let request = CommitRequest::manual(HOST_BRANCH_ID, None, HOST_ENGINE_BUILD_ID);
    let id = repo.commit_snapshot_v2(&legacy, request.clone()).unwrap();
    let mut core = host(sim, repo);
    core.limits.save_restore_work_budget = snapshot_work_estimate(&legacy);
    assert!(
        core.sim.current_snapshot_work_estimate(u64::MAX).unwrap()
            > core.limits.save_restore_work_budget
    );
    let hash = core.sim.state_hash();
    let restored = restore_or_fork(&mut core, id, false);
    assert_eq!(restored.status, SimStatus::Completed, "{restored:?}");
    assert_eq!(core.sim.state_hash(), hash);
    assert!(core.sim.instruction_counts.is_empty());

    let mut v1 = vitagene_protocol::WorldSnapshot::fixture_v1();
    v1.world_config.world_id = HOST_WORLD_ID;
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let id = repo.commit_snapshot(&v1, request).unwrap();
    assert_eq!(
        repo.load_checkpoint(id).unwrap().state_hash(),
        v1.state_hash()
    );
    let mut core = host(field_world(1), repo);
    let hash = core.sim.state_hash();
    for fork in [false, true] {
        let reply = restore_or_fork(&mut core, id, fork);
        assert_eq!(reply.status, SimStatus::Failed);
        let SimReplyBodyV1::Error(error) = reply.body else {
            panic!("expected v1 compatibility error");
        };
        assert_eq!(error.code, SimErrorCode::PersistenceFailure);
        assert!(error.detail.contains("schema v1"));
        assert_eq!(core.sim.state_hash(), hash);
        assert_eq!(core.world_epoch, HOST_WORLD_EPOCH);
    }
}

fn encoded_bytes(sim: &Simulation) -> u64 {
    let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let actual = snapshot.organisms.encode_payload().unwrap().len() as u64;
    let predecessors = predecessor_count(sim.components.components().map(|c| c.predecessors.len()));
    let layout = evolution_layout(sim).unwrap();
    assert_eq!(layout.predecessors, predecessors);
    assert_eq!(layout.payload_bytes, actual);
    actual
}

#[test]
fn save_accepts_exact_evolution_state_size_and_rejects_one_byte_less_before_capture() {
    for fits in [true, false] {
        let mut sim = chain(256);
        let connected = encoded_bytes(&sim);
        split_chain(&mut sim);
        let bytes = encoded_bytes(&sim);
        assert!(bytes > connected);
        let dir = TempDir::new().unwrap();
        let limits = CasLimits {
            max_raw_bytes: if fits { bytes } else { bytes - 1 },
            ..CasLimits::default()
        };
        let mut core = host(
            sim,
            WorldRepository::open_with_limits(dir.path(), limits).unwrap(),
        );
        let before = core.sim.state_hash();
        let reply = save(&mut core);
        if fits {
            assert_eq!(reply.status, SimStatus::Accepted, "{reply:?}");
            core.pump_pending_saves();
            let persistence = core.persistence.as_ref().unwrap();
            let job = &persistence.jobs[&1];
            assert_eq!(job.state, JobStateV1::Committed, "{job:?}");
            let saved = persistence
                .repo
                .load_checkpoint_v2(job.checkpoint_id.unwrap())
                .unwrap();
            let restored = Simulation::from_snapshot_v2(&saved).unwrap();
            assert_eq!(restored.components(), core.sim.components());
        } else {
            assert_eq!(reply.status, SimStatus::Rejected);
            let SimReplyBodyV1::Error(error) = reply.body else {
                panic!("expected save error")
            };
            assert_eq!(error.code, SimErrorCode::NoSpace);
            assert!(!error.retryable);
            assert!(error.detail.contains(&bytes.to_string()));
            assert_no_save_started(&core);
        }
        assert_eq!(core.sim.state_hash(), before);
    }
}

#[test]
fn both_budgets_charge_each_predecessor_and_each_retained_counter_once() {
    let dir = TempDir::new().unwrap();
    let mut sim = chain(8);
    split_chain(&mut sim);
    let mut core = host(sim, WorldRepository::open(dir.path()).unwrap());
    let work = |core: &HostCore| {
        let snapshot = core.sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
        [
            core.sim.current_snapshot_work_estimate(u64::MAX).unwrap(),
            snapshot_work_estimate(&snapshot),
        ]
    };
    let initial = work(&core);
    // Both a live cell and an archived one have a separate counter.
    assert!(core.sim.instruction_counts.is_empty());
    core.sim.instruction_counts.insert(CellId(1), 1);
    core.sim.instruction_counts.insert(CellId(2), 1);
    let with_counters = work(&core);
    assert_eq!(with_counters, initial.map(|cost| cost + 2));
    let mut graph = core.sim.components.snapshot();
    let mut removed = 0;
    for component in &mut graph.components {
        removed += component.predecessors.len() as u64;
        component.predecessors.clear();
    }
    assert!(removed > 0);
    core.sim.components = ComponentTracker::from_snapshot(graph).unwrap();
    assert_eq!(work(&core), with_counters.map(|cost| cost - removed));
}

#[test]
fn short_compact_history_page_survives_host_save_restore_and_fork() {
    use vitagene_core::OrganismId;
    use vitagene_protocol::snapshot_v2::V2_MAX_ORGANISM_COMPONENTS;
    let mut sim = chain(2);
    let mut graph = sim.components.snapshot();
    graph.next_organism_id = V2_MAX_ORGANISM_COMPONENTS as u64 + 3;
    graph.components[0].predecessors = (2..graph.next_organism_id).map(OrganismId).collect();
    sim.components = ComponentTracker::from_snapshot(graph).unwrap();
    let layout = evolution_layout(&sim).unwrap();
    assert!(layout.largest_object_bytes < MAX_PAGE_RAW_BYTES);
    let limit = layout.largest_object_bytes;
    let work = sim.current_snapshot_work_estimate(limit).unwrap();
    assert_eq!(
        sim.current_snapshot_work_estimate(limit - 1)
            .unwrap_err()
            .code,
        SimErrorCode::NoSpace
    );
    let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    assert_eq!(snapshot_work_estimate(&snapshot), work);
    let dir = TempDir::new().unwrap();
    let mut core = host(sim, WorldRepository::open(dir.path()).unwrap());
    core.limits.save_restore_work_budget = work - 1;
    assert_eq!(save(&mut core).status, SimStatus::Rejected);
    assert_no_save_started(&core);
    core.limits.save_restore_work_budget = work;
    assert_eq!(save(&mut core).status, SimStatus::Accepted);
    core.pump_pending_saves();
    let store = core.persistence.as_ref().unwrap();
    let id = store.jobs[&1].checkpoint_id.unwrap();
    let manifest = store.repo.load_manifest(id).unwrap();
    let page = manifest
        .sections
        .iter()
        .find(|desc| desc.kind == ObjectKind::EvolutionState.as_u16())
        .unwrap();
    assert_eq!(page.schema_version, PAGED_SECTION_SCHEMA);
    assert_eq!(
        store
            .repo
            .cas()
            .inspect_header(&page.object_digest)
            .unwrap()
            .uncompressed_length,
        limit
    );
    for fork in [false, true] {
        let result = restore_or_fork(&mut core, id, fork);
        assert_eq!(result.status, SimStatus::Completed, "{result:?}");
        assert!(core.sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap() == snapshot);
    }
}

#[test]
fn history_and_page_limits_are_independent_of_live_cells_and_host_work() {
    for count in [V2_MAX_CELLS, V2_MAX_CELLS + 1, MAX_INSTRUCTION_HISTORY] {
        check_instruction_history_count(count).unwrap();
    }
    assert!(check_instruction_history_count(MAX_INSTRUCTION_HISTORY + 1).is_err());
    for kind in ["FieldTile", "EvolutionState"] {
        check_raw_size(
            kind,
            DEFAULT_MAX_RAW_OBJECT_BYTES,
            DEFAULT_MAX_RAW_OBJECT_BYTES,
        )
        .unwrap();
        check_raw_size(kind, DEFAULT_MAX_RAW_OBJECT_BYTES + 1, MAX_PAGE_RAW_BYTES).unwrap();
        assert_eq!(
            check_raw_size(
                kind,
                DEFAULT_MAX_RAW_OBJECT_BYTES + 1,
                MAX_PAGE_RAW_BYTES - 1
            )
            .unwrap_err()
            .code,
            SimErrorCode::NoSpace
        );
    }
}

fn exercise_paged_world(sim: Simulation, kind: ObjectKind, page_count: usize) {
    use std::time::Instant;
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    assert_eq!(
        repo.cas().limits().max_raw_bytes,
        DEFAULT_MAX_RAW_OBJECT_BYTES
    );
    let mut core = host(sim, repo);
    let work = core
        .sim
        .current_snapshot_work_estimate(MAX_PAGE_RAW_BYTES)
        .unwrap();
    assert_eq!(
        core.sim
            .current_snapshot_work_estimate(MAX_PAGE_RAW_BYTES - 1)
            .unwrap_err()
            .code,
        SimErrorCode::NoSpace
    );
    let snapshot = core.sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    assert_eq!(work, snapshot_work_estimate(&snapshot));
    let default_budget = core.limits.save_restore_work_budget;
    core.limits.save_restore_work_budget = work - 1;
    let denied = save(&mut core);
    assert_eq!(denied.status, SimStatus::Rejected);
    assert!(
        matches!(denied.body, SimReplyBodyV1::Error(e) if e.code == SimErrorCode::QuotaExceeded)
    );
    assert_no_save_started(&core);
    core.limits.save_restore_work_budget = default_budget;
    let start = Instant::now();
    let reply = save(&mut core);
    assert_eq!(reply.status, SimStatus::Accepted, "{reply:?}");
    core.pump_pending_saves();
    let save_time = start.elapsed();
    let persistence = core.persistence.as_ref().unwrap();
    let job = &persistence.jobs[&1];
    assert_eq!(job.state, JobStateV1::Committed, "{job:?}");
    let id = job.checkpoint_id.unwrap();
    let repo = &persistence.repo;
    let manifest = repo.load_manifest(id).unwrap();
    assert_eq!(
        manifest
            .sections
            .iter()
            .filter(|s| s.kind == kind.as_u16()
                && s.required
                && s.schema_version == PAGED_SECTION_SCHEMA)
            .count(),
        page_count
    );
    let start = Instant::now();
    let saved = repo.load_checkpoint_v2(id).unwrap();
    let load_time = start.elapsed();
    assert!(saved == snapshot);
    drop(saved);
    let transfer = TempDir::new().unwrap();
    let file = transfer.path().join("transfer.vgs");
    let dest = WorldRepository::open(transfer.path().join("import")).unwrap();
    let start = Instant::now();
    repo.export_vgs_v2(&[id], &file).unwrap();
    let export_time = start.elapsed();
    let start = Instant::now();
    dest.import_vgs(&file, &VgsImportOptions::default())
        .unwrap();
    let import_time = start.elapsed();
    assert!(dest.load_checkpoint_v2(id).unwrap() == snapshot);
    println!(
        "{kind}: work={work}, pages={page_count}, save={save_time:?}, load={load_time:?}, export={export_time:?}, import={import_time:?}, vgs={} B",
        file.metadata().unwrap().len()
    );
    core.sim.run_ticks(6).unwrap();
    let continued = core.sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    assert!(core.sim.audit().balanced);
    for fork in [false, true] {
        let start = Instant::now();
        let result = restore_or_fork(&mut core, id, fork);
        println!("fork={fork} elapsed={:?}", start.elapsed());
        assert_eq!(result.status, SimStatus::Completed, "{result:?}");
        assert!(core.sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap() == snapshot);
        core.sim.run_ticks(6).unwrap();
        assert!(core.sim.audit().balanced);
        let actual = core.sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
        assert_eq!(actual.replay, continued.replay);
        assert!(actual == continued);
    }
    assert_ne!(core.branch_id, HOST_BRANCH_ID);
}

#[test]
#[ignore = "large: 256 MiB of IDs plus group data, compacted into two pages"]
fn compact_multi_page_history_survives_transfer_and_continuation() {
    use vitagene_core::OrganismId;
    use vitagene_protocol::snapshot_v2::{MAX_PAGED_SECTION_BYTES, V2_MAX_ORGANISM_COMPONENTS};
    let config = SimConfig {
        initial_cells: 32,
        ..SimConfig::default()
    };
    let mut sim = Simulation::from_asm(config, G0_PHOTOTROPH_ASM).unwrap();
    let mut graph = sim.components.snapshot();
    let start = graph.next_organism_id;
    graph.next_organism_id += V2_MAX_ORGANISM_COMPONENTS as u64;
    for component in &mut graph.components {
        component.predecessors = (start..graph.next_organism_id).map(OrganismId).collect();
    }
    sim.components = ComponentTracker::from_snapshot(graph).unwrap();
    let layout = evolution_layout(&sim).unwrap();
    assert_eq!(layout.predecessors * 8, MAX_PAGED_SECTION_BYTES);
    assert_eq!(layout.payload_bytes, 4_194_304 + 32 * (24 + 8 + 12) + 18);
    exercise_paged_world(sim, ObjectKind::EvolutionState, 2);
}

#[test]
#[ignore = "large: exact continuation with 8 million predecessor IDs"]
fn paged_split_chain() {
    let mut sim = chain(4096);
    split_chain(&mut sim);
    assert_eq!(encoded_bytes(&sim), 67_174_410);
    exercise_paged_world(sim, ObjectKind::EvolutionState, 17);
}

#[test]
#[ignore = "large: both buffers of seven 1024 x 1024 fields"]
fn paged_maximum_field() {
    let config = SimConfig {
        initial_cells: 1,
        world: WorldConfig::new(1024, 1024, Fx::ONE),
        ..SimConfig::default()
    };
    let sim = Simulation::from_asm(config, G0_PHOTOTROPH_ASM).unwrap();
    assert_eq!(
        sim.to_snapshot_v2_complete(HOST_WORLD_ID)
            .unwrap()
            .fields
            .encode_payload()
            .unwrap()
            .len(),
        83_886_226
    );
    exercise_paged_world(sim, ObjectKind::FieldTile, 21);
}

#[test]
#[ignore = "large: one live cell, more than a million historical counters"]
fn paged_instruction_history() {
    let config = SimConfig {
        initial_cells: 1,
        ..SimConfig::default()
    };
    let sim = Simulation::from_asm(config, G0_PHOTOTROPH_ASM).unwrap();
    let mut snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    snapshot.cells.next_cell_id = V2_MAX_CELLS as u64 + 2;
    snapshot.scheduler.long_state = Some(SchedulerLongStateV2 {
        external_matter_input_raw: 0,
        vm_instructions_u128: 0,
        cell_instructions: (2..snapshot.cells.next_cell_id)
            .map(|cell_id| CellInstructionCounterV2 {
                cell_id,
                instructions: 0,
            })
            .collect(),
    });
    let mut sim = Simulation::from_snapshot_v2(&snapshot).unwrap();
    drop(snapshot);
    sim.run_ticks(2).unwrap();
    assert_eq!(sim.instruction_counts.len(), V2_MAX_CELLS + 1);
    exercise_paged_world(sim, ObjectKind::SchedulerState, 7);
}

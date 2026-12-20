use super::*;
use crate::ActionEnvelope;
use tempfile::TempDir;
use vitagene_core::{Fx, Vec2};
use vitagene_genevm::ActionIntent;
use vitagene_morphogenesis::ComponentTracker;
use vitagene_persistence::{CasLimits, DEFAULT_MANUAL_COMPRESSION_LEVEL};
use vitagene_protocol::{ObjectKind, V2_SCHEMA_VERSION};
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
#[ignore = "large: exercises the default work budget with a 640 by 640 field"]
fn default_budget_never_publishes_an_unrestorable_field_snapshot() {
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
    assert_eq!(core.limits.save_restore_work_budget, 10_000_000);
    assert_eq!(
        core.sim.current_snapshot_work_estimate(u64::MAX).unwrap(),
        work
    );
    let reply = save(&mut core);
    assert_eq!(reply.status, SimStatus::Rejected);
    let SimReplyBodyV1::Error(error) = reply.body else {
        panic!("expected work budget error");
    };
    assert_eq!(error.code, SimErrorCode::QuotaExceeded);
    assert!(error.detail.contains("11468805 > 10000000"));
    assert_no_save_started(&core);
    assert_eq!(core.sim.state_hash(), hash);

    // The exact cost is sufficient for all three operations on this host.
    core.limits.save_restore_work_budget = work;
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
    let area = V2_MAX_CELLS as u64;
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
    assert_eq!(evolution_state_v2_bytes(sim, predecessors), actual);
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
fn preflight_accepts_the_v12_counter_limit_and_rejects_the_next_record() {
    let field = "long_state.cell_instructions";
    check_cell_limit(field, V2_MAX_CELLS as u64).unwrap();
    let error = check_cell_limit(field, V2_MAX_CELLS as u64 + 1).unwrap_err();
    assert_eq!(error.code, SimErrorCode::PersistenceFailure);
    assert!(!error.retryable);
    assert!(error.detail.contains("long_state.cell_instructions"));
}

#[test]
#[ignore = "large: materializes the default 64 MiB CAS boundary in memory"]
fn split_chain_exceeds_default_cas_limit_before_compression() {
    let mut sim = chain(4096);
    split_chain(&mut sim);
    let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let sections = snapshot.encode_sections().unwrap();
    let section = sections
        .iter()
        .find(|s| s.kind == ObjectKind::EvolutionState)
        .unwrap();
    assert_eq!(section.schema_version, V2_SCHEMA_VERSION);
    assert_eq!(section.canonical_payload.len(), 67_174_410);
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let limit = repo.cas().limits().max_raw_bytes;
    assert_eq!(limit, 67_108_864);
    let expected = section.canonical_payload.len() as u64;
    assert!(matches!(
        repo.cas().put_raw_v2(
            section.kind,
            section.schema_version,
            &section.canonical_payload,
            DEFAULT_MANUAL_COMPRESSION_LEVEL,
        ),
        Err(PersistenceError::SizeLimitExceeded {
            context: "uncompressed object payload",
            actual,
            limit: max,
        }) if actual == expected && max == limit
    ));
    drop(sections);
    drop(snapshot);
    let mut core = host(sim, repo);
    let reply = save(&mut core);
    assert_eq!(reply.status, SimStatus::Rejected);
    let SimReplyBodyV1::Error(error) = reply.body else {
        panic!("expected save error")
    };
    assert_eq!(error.code, SimErrorCode::NoSpace);
    assert!(error.detail.contains(&expected.to_string()));
    assert!(error.detail.contains(&limit.to_string()));
    assert!(core.persistence.unwrap().jobs.is_empty());
}

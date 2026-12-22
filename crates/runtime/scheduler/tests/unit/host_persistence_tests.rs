use std::fs;
use std::thread;
use std::time::Duration;

use tempfile::TempDir;
use vitagene_persistence::{CasLimits, RepoLimits, WorldRepository};
use vitagene_protocol::sim::{
    ForkCommandV1, GetCheckpointQueryV1, GetCheckpointsQueryV1, GetJobQueryV1,
    GetWorldSummaryQueryV1, PageRequestV1, RestoreCommandV1, SaveCommandV1, SimCommandV1,
    SimQueryV1,
};
use vitagene_protocol::{BranchId, CheckpointId, CheckpointReason, ObjectKind, WorldId};

use crate::sim::Simulation;

use super::{G0_PHOTOTROPH_ASM, HOST_BRANCH_ID, HOST_WORLD_ID, SimHost};

const SESSION: u128 = 0x5151_5151;

// Each cohort has enough energy to survive a different number of ticks.
fn declining_population() -> Simulation {
    let mut config = small_config();
    config.initial_cells = 101;
    config.max_cells = 128;
    config.cell.maintenance_cost_raw = config.cell.initial_energy_raw / 5;
    let cost = config.cell.maintenance_cost_raw;
    let mut sim = Simulation::from_asm(config, G0_PHOTOTROPH_ASM).unwrap();
    for (index, cell) in sim.cells.iter_mut().enumerate() {
        let ticks = match index {
            0 => 3,
            1..=9 => 2,
            10..=99 => 1,
            _ => 0,
        };
        let energy = cost * ticks + cost / 2;
        sim.initial_energy_pool_raw -= i64::from(cell.energy_raw - energy);
        cell.energy_raw = energy;
    }
    assert!(sim.audit().balanced);
    sim
}

#[test]
fn extinction_captures_pinned_live_boundaries_stops_and_recovers_the_report() {
    use vitagene_protocol::sim::{SimState, SimStatus};
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let host = SimHost::spawn_with_repository(
        declining_population(),
        HOST_WORLD_ID,
        HOST_BRANCH_ID,
        0,
        repo,
    )
    .unwrap();
    host.enable_extinction_watch();
    let (tick, _) = step(&host, HOST_BRANCH_ID, 0, 0, 1, 100);
    assert_eq!(tick, 4);
    let (frame, _, observations) = host.take_latest_frame_with_observations();
    assert_eq!(frame.unwrap().summary.state, SimState::Paused);
    let report = observations.unwrap().extinction.clone().unwrap();
    assert_eq!(report.tick, 4);
    assert_eq!(report.deaths["maintenance_unpaid"], 101);
    assert_eq!(report.leaders[0].carriers, 101);
    assert_eq!(report.lost_lines, 1);
    assert_eq!(report.last_lines[0].1, 4);
    assert_eq!(report.last_cell.as_ref().unwrap().2, "maintenance_unpaid");
    assert!(!report.archive_failed);
    let list = list_checkpoints(&host, HOST_BRANCH_ID, 0, tick, 2, HOST_BRANCH_ID);
    assert_eq!(list.checkpoints.len(), 4);
    let repo = WorldRepository::open(dir.path()).unwrap();
    let mut reference = declining_population();
    for (record, expected) in list.checkpoints.iter().zip([100, 10, 1, 0]) {
        reference.step().unwrap();
        let saved =
            Simulation::from_snapshot_v2(&repo.load_checkpoint_v2(record.checkpoint_id).unwrap())
                .unwrap();
        assert_eq!(saved.cells().len(), expected);
        assert_eq!(saved.state_hash(), reference.state_hash());
        assert!(record.pinned);
        assert_eq!(
            record.reasons,
            [if expected == 0 {
                CheckpointReason::Extinction
            } else {
                CheckpointReason::PopulationCrash
            }]
        );
    }
    let (tick, _) = step(&host, HOST_BRANCH_ID, 0, tick, 3, 5);
    assert_eq!(tick, 9);
    assert_eq!(
        list_checkpoints(&host, HOST_BRANCH_ID, 0, tick, 4, HOST_BRANCH_ID)
            .checkpoints
            .len(),
        4
    );
    let restore = host
        .request(request_command(
            5,
            HOST_WORLD_ID,
            HOST_BRANCH_ID,
            0,
            tick,
            SimCommandV1::Restore(RestoreCommandV1 {
                checkpoint_id: list.checkpoints[3].checkpoint_id,
            }),
        ))
        .unwrap();
    assert_eq!(restore.status, SimStatus::Completed);
    step(&host, HOST_BRANCH_ID, 1, tick + 1, 6, 1);
    assert_eq!(
        host.take_latest_frame_with_observations()
            .2
            .unwrap()
            .extinction
            .as_ref(),
        Some(&report)
    );
}

#[test]
fn extinction_quota_failure_preserves_pause_and_reports_missing_saves() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let limits = super::HostLimits {
        save_restore_work_budget: 1,
        ..Default::default()
    };
    let host = SimHost::spawn_with_repository_and_limits(
        declining_population(),
        HOST_WORLD_ID,
        HOST_BRANCH_ID,
        0,
        repo,
        limits,
    )
    .unwrap();
    host.enable_extinction_watch();
    assert_eq!(step(&host, HOST_BRANCH_ID, 0, 0, 1, 10).0, 4);
    let (frame, _, observations) = host.take_latest_frame_with_observations();
    assert_eq!(
        frame.unwrap().summary.state,
        vitagene_protocol::sim::SimState::Paused
    );
    let report = observations.unwrap().extinction.clone().unwrap();
    assert!(
        report
            .records
            .iter()
            .all(|record| record.checkpoint.is_none())
    );
    assert!(
        list_checkpoints(&host, HOST_BRANCH_ID, 0, 4, 2, HOST_BRANCH_ID)
            .checkpoints
            .is_empty()
    );
}

#[test]
fn extinction_stops_without_storage_but_batch_hosts_keep_stepping() {
    let batch = SimHost::spawn(declining_population()).unwrap();
    assert_eq!(step(&batch, HOST_BRANCH_ID, 0, 0, 1, 10).0, 10);
    assert!(
        batch
            .take_latest_frame_with_observations()
            .2
            .unwrap()
            .extinction
            .is_none()
    );
    let desktop = SimHost::spawn(declining_population()).unwrap();
    desktop.enable_extinction_watch();
    assert_eq!(step(&desktop, HOST_BRANCH_ID, 0, 0, 1, 10).0, 4);
    let observations = desktop.take_latest_frame_with_observations().2.unwrap();
    let report = observations.extinction.as_ref().unwrap();
    assert_eq!(report.records.len(), 4);
    assert!(
        report
            .records
            .iter()
            .all(|record| record.checkpoint.is_none())
    );
}

fn small_config() -> crate::config::SimConfig {
    crate::config::SimConfig {
        initial_cells: 4,
        max_cells: 32,
        seed: 42,
        ..crate::config::SimConfig::default()
    }
}

fn request_command(
    request_id: u128,
    world_id: WorldId,
    branch_id: BranchId,
    world_epoch: u64,
    revision: u64,
    command: SimCommandV1,
) -> vitagene_protocol::sim::SimRequestV1 {
    vitagene_protocol::sim::SimRequestV1::command(
        request_id,
        SESSION,
        world_id,
        branch_id,
        world_epoch,
        revision,
        command,
    )
}

fn request_query(
    request_id: u128,
    world_id: WorldId,
    branch_id: BranchId,
    world_epoch: u64,
    revision: u64,
    query: SimQueryV1,
) -> vitagene_protocol::sim::SimRequestV1 {
    vitagene_protocol::sim::SimRequestV1::query(
        request_id,
        SESSION,
        world_id,
        branch_id,
        world_epoch,
        revision,
        query,
    )
}

fn result_of(
    reply: vitagene_protocol::sim::SimReplyV1,
) -> vitagene_protocol::sim::SimReplyResultV1 {
    match reply.body {
        vitagene_protocol::sim::SimReplyBodyV1::Result(result) => result,
        other => panic!(
            "expected Result body, got {other:?} (status {:?})",
            reply.status
        ),
    }
}

fn error_of(reply: vitagene_protocol::sim::SimReplyV1) -> vitagene_protocol::sim::SimErrorV1 {
    match reply.body {
        vitagene_protocol::sim::SimReplyBodyV1::Error(error) => error,
        other => panic!(
            "expected Error body, got {other:?} (status {:?})",
            reply.status
        ),
    }
}

fn step(
    host: &SimHost,
    branch: BranchId,
    epoch: u64,
    revision: u64,
    request_id: u128,
    count: u32,
) -> (u64, u64) {
    let reply = host
        .request(request_command(
            request_id,
            HOST_WORLD_ID,
            branch,
            epoch,
            revision,
            SimCommandV1::Step(vitagene_protocol::sim::StepCommandV1 { count }),
        ))
        .unwrap();
    assert_eq!(reply.status, vitagene_protocol::sim::SimStatus::Completed);
    let result = match result_of(reply) {
        vitagene_protocol::sim::SimReplyResultV1::Step(result) => result,
        other => panic!("expected Step result, got {other:?}"),
    };
    (result.tick, result.tick)
}

#[allow(clippy::too_many_arguments)]
fn save(
    host: &SimHost,
    branch: BranchId,
    epoch: u64,
    revision: u64,
    request_id: u128,
    reason: CheckpointReason,
    label: Option<&str>,
    pin: bool,
) -> vitagene_protocol::sim::JobStatusV1 {
    let reply = host
        .request(request_command(
            request_id,
            HOST_WORLD_ID,
            branch,
            epoch,
            revision,
            SimCommandV1::Save(SaveCommandV1 {
                reason,
                label: label.map(str::to_owned),
                pin,
            }),
        ))
        .unwrap();
    assert_eq!(
        reply.status,
        vitagene_protocol::sim::SimStatus::Accepted,
        "save reply: {reply:?}"
    );
    let result = result_of(reply);
    let vitagene_protocol::sim::SimReplyResultV1::Job(job) = result else {
        panic!("expected Job result");
    };
    assert_eq!(job.state, vitagene_protocol::sim::JobStateV1::Queued);
    job
}

fn wait_job(
    host: &SimHost,
    branch: BranchId,
    epoch: u64,
    revision: u64,
    mut request_id: u128,
    job_id: u64,
) -> vitagene_protocol::sim::JobStatusV1 {
    for _ in 0..400 {
        let reply = host
            .request(request_query(
                request_id,
                HOST_WORLD_ID,
                branch,
                epoch,
                revision,
                SimQueryV1::GetJob(GetJobQueryV1 {
                    job_id: vitagene_protocol::sim::JobId(job_id),
                }),
            ))
            .unwrap();
        request_id = request_id.saturating_add(1);
        let status = match result_of(reply) {
            vitagene_protocol::sim::SimReplyResultV1::Job(status) => status,
            other => panic!("expected Job result, got {other:?}"),
        };
        if matches!(
            status.state,
            vitagene_protocol::sim::JobStateV1::Committed
                | vitagene_protocol::sim::JobStateV1::Failed
        ) {
            return status;
        }
        thread::sleep(Duration::from_millis(2));
    }
    panic!("job {job_id} did not finish");
}

fn list_checkpoints(
    host: &SimHost,
    envelope_branch: BranchId,
    epoch: u64,
    revision: u64,
    request_id: u128,
    query_branch: BranchId,
) -> vitagene_protocol::sim::CheckpointListV1 {
    let reply = host
        .request(request_query(
            request_id,
            HOST_WORLD_ID,
            envelope_branch,
            epoch,
            revision,
            SimQueryV1::GetCheckpoints(GetCheckpointsQueryV1 {
                branch_id: query_branch,
                page: PageRequestV1 {
                    limit: 16,
                    cursor: None,
                },
            }),
        ))
        .unwrap();
    match result_of(reply) {
        vitagene_protocol::sim::SimReplyResultV1::Checkpoints(list) => list,
        other => panic!("expected Checkpoints result, got {other:?}"),
    }
}

#[test]
#[cfg(feature = "virtual-cluster")]
fn expanding_a_live_world_preserves_old_branch_and_reloads_both_rings() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let mut reference = Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap();
    let sim = Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap();
    let host = SimHost::spawn_with_repository(sim, HOST_WORLD_ID, HOST_BRANCH_ID, 0, repo).unwrap();
    let context = host.trusted_ui_context();
    step(&host, HOST_BRANCH_ID, 0, 0, 1, 6);
    reference.run_ticks(6).unwrap();
    let original = reference.state_hash();
    assert!(host.expand_territory(&context, 1, 1).is_err());
    let first = host.expand_territory(&context, 1, 0).unwrap();
    assert_eq!(first.tick, 6);
    assert_ne!(first.branch_id, HOST_BRANCH_ID);
    assert_eq!(host.world_configuration().unwrap().2.territory_side, 3);
    assert!(host.expand_territory(&context, 1, 0).is_err());
    let repo = WorldRepository::open(dir.path()).unwrap();
    let initial = repo.branch_head(HOST_BRANCH_ID).unwrap().unwrap();
    let restored =
        |id| Simulation::from_snapshot_v2(&repo.load_checkpoint_v2(id).unwrap()).unwrap();
    assert_eq!(restored(initial).state_hash(), original);
    reference.expand_ring(1).unwrap();
    assert_eq!(
        restored(first.checkpoint_id).state_hash(),
        reference.state_hash()
    );
    step(
        &host,
        first.branch_id,
        first.world_epoch,
        first.revision,
        2,
        3,
    );
    reference.run_ticks(3).unwrap();
    let second = host
        .expand_territory(&context, 3, first.world_epoch)
        .unwrap();
    reference.expand_ring(3).unwrap();
    assert_eq!(host.world_configuration().unwrap().2.territory_side, 5);
    let mut resumed = restored(second.checkpoint_id);
    assert_eq!(resumed.config().territory_side, 5);
    assert_eq!(resumed.state_hash(), reference.state_hash());
    resumed.step().unwrap();
    reference.step().unwrap();
    assert_eq!(resumed.state_hash(), reference.state_hash());
    repo.export_vgs_v2(
        &[initial, first.checkpoint_id, second.checkpoint_id],
        dir.path().join("rings.vgs"),
    )
    .unwrap();
    let reply = host
        .request(request_command(
            3,
            HOST_WORLD_ID,
            second.branch_id,
            second.world_epoch,
            second.revision,
            SimCommandV1::Restore(RestoreCommandV1 {
                checkpoint_id: second.checkpoint_id,
            }),
        ))
        .unwrap();
    assert_eq!(reply.status, vitagene_protocol::sim::SimStatus::Completed);
    assert_eq!(host.world_configuration().unwrap().2.territory_side, 5);
}

#[test]
#[cfg(feature = "virtual-cluster")]
#[ignore = "allocates the full 1792×1792 desktop world and writes all three rings"]
fn desktop_living_large_grid_roundtrips() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let sim = crate::desktop_living_simulation().unwrap();
    let base = sim.config().world.width_cells;
    let host = SimHost::spawn_with_repository(sim, HOST_WORLD_ID, HOST_BRANCH_ID, 0, repo).unwrap();
    let context = host.trusted_ui_context();
    step(&host, HOST_BRANCH_ID, 0, 0, 1, 3);
    for side in [1u8, 3, 5] {
        let next = host
            .expand_territory(&context, side, host.world_epoch())
            .unwrap();
        let repo = WorldRepository::open(dir.path()).unwrap();
        assert_eq!(
            repo.branch_head(next.branch_id).unwrap(),
            Some(next.checkpoint_id)
        );
        let snapshot = repo.load_checkpoint_v2(next.checkpoint_id).unwrap();
        let mut resumed = Simulation::from_snapshot_v2(&snapshot).unwrap();
        drop(snapshot);
        let width = base * u32::from(side + 2);
        let config = resumed.config();
        assert_eq!(config.territory_side, side + 2);
        assert_eq!(
            (config.world.width_cells, config.world.height_cells),
            (width, width)
        );
        assert_eq!(resumed.tick().get(), next.tick);
        resumed.step().unwrap();
        step(
            &host,
            next.branch_id,
            next.world_epoch,
            next.revision,
            u128::from(side) + 1,
            1,
        );
        eprintln!(
            "Restored and advanced {width}×{width} at tick {}",
            next.tick
        );
    }
}

#[test]
fn host_save_query_restore_roundtrip_is_paused_and_preserves_state_hash() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let sim = Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap();
    let host = SimHost::spawn_with_repository(sim, HOST_WORLD_ID, HOST_BRANCH_ID, 0, repo).unwrap();
    let branch = HOST_BRANCH_ID;

    let (tick, _) = step(&host, branch, 0, 0, 1, 12);
    assert_eq!(tick, 12);
    let queued = save(
        &host,
        branch,
        0,
        12,
        2,
        CheckpointReason::UserIntervention,
        Some("cp-12"),
        true,
    );
    assert_eq!(queued.capture_tick, Some(12));
    let job_id = queued.job_id.as_u64();
    let status = wait_job(&host, branch, 0, 12, 10, job_id);
    assert_eq!(status.state, vitagene_protocol::sim::JobStateV1::Committed);
    assert_eq!(status.capture_tick, Some(12));
    let c1 = status.checkpoint_id.expect("committed job has checkpoint");

    let events = host.drain_events();
    assert!(events.iter().any(|event| matches!(
        event.payload,
        vitagene_protocol::sim::SimEventPayloadV1::CheckpointStarted(_)
    )));
    assert!(events.iter().any(|event| matches!(
        event.payload,
        vitagene_protocol::sim::SimEventPayloadV1::CheckpointCompleted(_)
    )));

    let list = list_checkpoints(&host, branch, 0, 12, 20, branch);
    assert_eq!(list.checkpoints.len(), 1);
    let summary = &list.checkpoints[0];
    assert_eq!(summary.checkpoint_id, c1);
    assert_eq!(summary.tick, 12);
    assert_eq!(summary.reasons, vec![CheckpointReason::UserIntervention]);
    assert!(summary.pinned);
    assert_eq!(summary.label.as_deref(), Some("cp-12"));
    assert_eq!(
        summary.snapshot_schema_version,
        vitagene_protocol::V2_SCHEMA_VERSION
    );
    let cp_reply = host
        .request(request_query(
            21,
            HOST_WORLD_ID,
            branch,
            0,
            12,
            SimQueryV1::GetCheckpoint(GetCheckpointQueryV1 { checkpoint_id: c1 }),
        ))
        .unwrap();
    let vitagene_protocol::sim::SimReplyResultV1::Checkpoint(single) = result_of(cp_reply) else {
        panic!("expected Checkpoint result");
    };
    assert_eq!(*single, *summary);

    let missing_job = host
        .request(request_query(
            200,
            HOST_WORLD_ID,
            branch,
            0,
            12,
            SimQueryV1::GetJob(GetJobQueryV1 {
                job_id: vitagene_protocol::sim::JobId(9_999),
            }),
        ))
        .unwrap();
    assert_eq!(
        missing_job.status,
        vitagene_protocol::sim::SimStatus::Rejected
    );
    assert_eq!(
        error_of(missing_job).code,
        vitagene_protocol::sim::SimErrorCode::NotFound
    );

    // Continue, then restore the earlier checkpoint.
    step(&host, branch, 0, 12, 22, 8);
    let restore_reply = host
        .request(request_command(
            23,
            HOST_WORLD_ID,
            branch,
            0,
            20,
            SimCommandV1::Restore(RestoreCommandV1 { checkpoint_id: c1 }),
        ))
        .unwrap();
    assert_eq!(
        restore_reply.status,
        vitagene_protocol::sim::SimStatus::Completed,
        "restore reply: {restore_reply:?}"
    );
    let vitagene_protocol::sim::SimReplyResultV1::Restore(restored) = result_of(restore_reply)
    else {
        panic!("expected Restore result");
    };
    assert_eq!(restored.checkpoint_id, c1);
    assert_eq!(restored.branch_id, branch);
    assert_eq!(restored.world_epoch, 1);
    assert_eq!(restored.tick, 12);
    assert_eq!(restored.revision, 21);
    assert_eq!(host.world_epoch(), 1);
    assert_eq!(host.branch_id(), branch);

    // Old epoch requests are stale.
    let stale = host
        .request(request_command(
            24,
            HOST_WORLD_ID,
            branch,
            0,
            21,
            SimCommandV1::Pause,
        ))
        .unwrap();
    assert_eq!(stale.status, vitagene_protocol::sim::SimStatus::Rejected);
    assert_eq!(
        error_of(stale).code,
        vitagene_protocol::sim::SimErrorCode::StaleEpoch
    );

    // Restored world is paused at the saved tick and answer queries.
    let summary_reply = host
        .request(request_query(
            25,
            HOST_WORLD_ID,
            branch,
            1,
            21,
            SimQueryV1::GetWorldSummary(GetWorldSummaryQueryV1 {
                snapshot: vitagene_protocol::sim::SnapshotRefV1 {
                    world_epoch: 1,
                    branch_id: branch,
                    tick: 12,
                    revision: 21,
                    snapshot_token: None,
                },
            }),
        ))
        .unwrap();
    let vitagene_protocol::sim::SimReplyResultV1::WorldSummary(world) = result_of(summary_reply)
    else {
        panic!("expected WorldSummary");
    };
    assert_eq!(world.state, vitagene_protocol::sim::SimState::Paused);
    assert_eq!(world.snapshot.tick, 12);
    assert_eq!(world.snapshot.revision, 21);

    // Saving the restored state at the same tick yields the same v2 descriptor
    // state_hash as the original checkpoint (world_epoch/revision metadata is
    // not in the snapshot state hash).
    let queued2 = save(
        &host,
        branch,
        1,
        21,
        26,
        CheckpointReason::Manual,
        None,
        false,
    );
    let status2 = wait_job(&host, branch, 1, 21, 30, queued2.job_id.as_u64());
    assert_eq!(status2.state, vitagene_protocol::sim::JobStateV1::Committed);
    let c2 = status2.checkpoint_id.unwrap();
    let inspector = WorldRepository::open(dir.path()).unwrap();
    let hash1 = inspector.load_manifest(c1).unwrap().state_hash;
    let hash2 = inspector.load_manifest(c2).unwrap().state_hash;
    assert_eq!(hash1, hash2);
    let first = inspector.load_checkpoint_v2(c1).unwrap();
    let counters = &first
        .scheduler
        .long_state
        .as_ref()
        .unwrap()
        .cell_instructions;
    assert!(counters.iter().any(|counter| counter.instructions > 0));
    assert_eq!(first, inspector.load_checkpoint_v2(c2).unwrap());

    // Continue from the restored state.
    let (continued_tick, _) = step(&host, branch, 1, 21, 40, 3);
    assert_eq!(continued_tick, 15);
}

#[test]
fn host_fork_creates_distinct_branch_and_leaves_source_untouched() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let sim = Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap();
    let host = SimHost::spawn_with_repository(sim, HOST_WORLD_ID, HOST_BRANCH_ID, 0, repo).unwrap();
    let source = HOST_BRANCH_ID;

    step(&host, source, 0, 0, 1, 10);
    let queued = save(
        &host,
        source,
        0,
        10,
        2,
        CheckpointReason::Manual,
        None,
        true,
    );
    let status = wait_job(&host, source, 0, 10, 10, queued.job_id.as_u64());
    let c1 = status.checkpoint_id.unwrap();

    let fork_reply = host
        .request(request_command(
            20,
            HOST_WORLD_ID,
            source,
            0,
            10,
            SimCommandV1::Fork(ForkCommandV1 {
                checkpoint_id: c1,
                branch_name: "experiment".to_owned(),
            }),
        ))
        .unwrap();
    assert_eq!(
        fork_reply.status,
        vitagene_protocol::sim::SimStatus::Completed,
        "fork reply: {fork_reply:?}"
    );
    let vitagene_protocol::sim::SimReplyResultV1::Fork(forked) = result_of(fork_reply) else {
        panic!("expected Fork result");
    };
    assert_eq!(forked.checkpoint_id, c1);
    assert_ne!(forked.branch_id, source);
    assert_eq!(forked.world_epoch, 1);
    assert_eq!(forked.tick, 10);
    assert_eq!(forked.revision, 11);
    assert_eq!(host.branch_id(), forked.branch_id);
    assert_eq!(host.world_epoch(), 1);

    // Source branch head is unchanged and the fork branch points at c1.
    let inspector = WorldRepository::open(dir.path()).unwrap();
    assert_eq!(inspector.branch_head(source).unwrap(), Some(c1));
    assert_eq!(inspector.branch_head(forked.branch_id).unwrap(), Some(c1));
    let branches = inspector.list_branches().unwrap();
    assert_eq!(branches.len(), 2);
    assert_eq!(inspector.load_checkpoint_v2(c1).unwrap().scheduler.tick, 10);

    // Old branch/epoch requests are stale.
    let stale = host
        .request(request_command(
            21,
            HOST_WORLD_ID,
            source,
            0,
            10,
            SimCommandV1::Pause,
        ))
        .unwrap();
    assert_eq!(
        error_of(stale).code,
        vitagene_protocol::sim::SimErrorCode::StaleEpoch
    );

    // Continue and save on the fork branch; source history is unchanged.
    let fork_branch = forked.branch_id;
    step(&host, fork_branch, 1, 11, 30, 4);
    let queued2 = save(
        &host,
        fork_branch,
        1,
        15,
        31,
        CheckpointReason::Fork,
        None,
        false,
    );
    let status2 = wait_job(&host, fork_branch, 1, 15, 40, queued2.job_id.as_u64());
    let fork_cp = status2.checkpoint_id.unwrap();
    assert_eq!(
        inspector.branch_head(source).unwrap(),
        Some(c1),
        "source branch head changed after fork save"
    );
    assert_eq!(inspector.branch_head(fork_branch).unwrap(), Some(fork_cp));
    let source_list = list_checkpoints(&host, fork_branch, 1, 15, 50, source);
    assert_eq!(source_list.checkpoints.len(), 1);
    assert_eq!(source_list.checkpoints[0].checkpoint_id, c1);
    let fork_list = list_checkpoints(&host, fork_branch, 1, 15, 51, fork_branch);
    assert_eq!(fork_list.checkpoints.len(), 1);
    assert_eq!(fork_list.checkpoints[0].checkpoint_id, fork_cp);
    assert_eq!(
        fork_list.checkpoints[0].reasons,
        vec![CheckpointReason::Fork]
    );
    assert!(inspector.verify(true).unwrap().is_ok());

    // Duplicate branch name fails cleanly without changing active branch/epoch.
    let dup_reply = host
        .request(request_command(
            52,
            HOST_WORLD_ID,
            fork_branch,
            1,
            15,
            SimCommandV1::Fork(ForkCommandV1 {
                checkpoint_id: c1,
                branch_name: "experiment".to_owned(),
            }),
        ))
        .unwrap();
    assert_eq!(dup_reply.status, vitagene_protocol::sim::SimStatus::Failed);
    assert_eq!(
        error_of(dup_reply).code,
        vitagene_protocol::sim::SimErrorCode::InvalidArgument
    );
    assert_eq!(host.branch_id(), fork_branch);
    assert_eq!(host.world_epoch(), 1);

    // The fork branch can restore its own root checkpoint even though the
    // source manifest row belongs to the source branch.
    let root_restore = host
        .request(request_command(
            53,
            HOST_WORLD_ID,
            fork_branch,
            1,
            15,
            SimCommandV1::Restore(RestoreCommandV1 { checkpoint_id: c1 }),
        ))
        .unwrap();
    assert_eq!(
        root_restore.status,
        vitagene_protocol::sim::SimStatus::Completed,
        "fork-root restore reply: {root_restore:?}"
    );
    let vitagene_protocol::sim::SimReplyResultV1::Restore(root_restored) = result_of(root_restore)
    else {
        panic!("expected Restore result");
    };
    assert_eq!(root_restored.branch_id, fork_branch);
    assert_eq!(root_restored.world_epoch, 2);
    assert_eq!(root_restored.tick, 10);
    assert_eq!(root_restored.revision, 16);
    assert_eq!(host.world_epoch(), 2);
    assert_eq!(host.branch_id(), fork_branch);
}

#[test]
fn host_commit_barrier_failure_and_corrupt_or_missing_checkpoint_errors() {
    // Quota failure: accepted save job becomes Failed, no partial catalog
    // publish, previous world stays valid and continues stepping.
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open_with_config(
        dir.path(),
        CasLimits::default(),
        RepoLimits {
            soft_quota_bytes: 1,
            hard_quota_bytes: 1,
        },
    )
    .unwrap();
    let sim = Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap();
    let host = SimHost::spawn_with_repository(sim, HOST_WORLD_ID, HOST_BRANCH_ID, 0, repo).unwrap();
    let branch = HOST_BRANCH_ID;
    step(&host, branch, 0, 0, 1, 5);
    let queued = save(
        &host,
        branch,
        0,
        5,
        2,
        CheckpointReason::Manual,
        None,
        false,
    );
    let status = wait_job(&host, branch, 0, 5, 10, queued.job_id.as_u64());
    assert_eq!(status.state, vitagene_protocol::sim::JobStateV1::Failed);
    let error = status.error.expect("failed job has error");
    assert_eq!(
        error.code,
        vitagene_protocol::sim::SimErrorCode::QuotaExceeded
    );
    let list = list_checkpoints(&host, branch, 0, 5, 20, branch);
    assert!(list.checkpoints.is_empty());
    let events = host.drain_events();
    assert!(events.iter().any(|event| matches!(
        event.payload,
        vitagene_protocol::sim::SimEventPayloadV1::CheckpointFailed(_)
    )));
    let inspector = WorldRepository::open(dir.path()).unwrap();
    assert!(inspector.branch_head(branch).is_err());
    assert!(inspector.verify(true).unwrap().is_ok());
    let (tick, _) = step(&host, branch, 0, 5, 30, 1);
    assert_eq!(tick, 6);

    // Missing/corrupt checkpoint: restore fails with a typed error and leaves
    // the previous world, branch, epoch, revision and tick untouched.
    let dir2 = TempDir::new().unwrap();
    let repo2 = WorldRepository::open(dir2.path()).unwrap();
    let sim2 = Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap();
    let host2 =
        SimHost::spawn_with_repository(sim2, HOST_WORLD_ID, HOST_BRANCH_ID, 0, repo2).unwrap();
    step(&host2, branch, 0, 0, 1, 5);
    let queued = save(
        &host2,
        branch,
        0,
        5,
        2,
        CheckpointReason::Manual,
        None,
        true,
    );
    let status = wait_job(&host2, branch, 0, 5, 10, queued.job_id.as_u64());
    let c1 = status.checkpoint_id.unwrap();
    let inspector2 = WorldRepository::open(dir2.path()).unwrap();
    let manifest = inspector2.load_manifest(c1).unwrap();
    let target = manifest
        .sections
        .iter()
        .find(|desc| desc.kind == ObjectKind::CellPage.as_u16())
        .unwrap()
        .object_digest;
    let target_path = inspector2.cas().object_path(&target);
    fs::write(&target_path, b"corrupt object bytes").unwrap();

    let restore_corrupt = host2
        .request(request_command(
            20,
            HOST_WORLD_ID,
            branch,
            0,
            5,
            SimCommandV1::Restore(RestoreCommandV1 { checkpoint_id: c1 }),
        ))
        .unwrap();
    assert_eq!(
        restore_corrupt.status,
        vitagene_protocol::sim::SimStatus::Failed
    );
    assert_eq!(
        error_of(restore_corrupt).code,
        vitagene_protocol::sim::SimErrorCode::PersistenceFailure
    );
    assert_eq!(host2.world_epoch(), 0);
    assert_eq!(host2.branch_id(), branch);

    // Previous world remains valid and paused at tick 5 revision 5.
    let (still_tick, _) = step(&host2, branch, 0, 5, 21, 1);
    assert_eq!(still_tick, 6);

    let missing = CheckpointId::from_bytes([0xbb; 32]);
    let restore_missing = host2
        .request(request_command(
            30,
            HOST_WORLD_ID,
            branch,
            0,
            6,
            SimCommandV1::Restore(RestoreCommandV1 {
                checkpoint_id: missing,
            }),
        ))
        .unwrap();
    assert_eq!(
        restore_missing.status,
        vitagene_protocol::sim::SimStatus::Failed
    );
    assert_eq!(
        error_of(restore_missing).code,
        vitagene_protocol::sim::SimErrorCode::CheckpointUnavailable
    );

    let fork_missing = host2
        .request(request_command(
            31,
            HOST_WORLD_ID,
            branch,
            0,
            6,
            SimCommandV1::Fork(ForkCommandV1 {
                checkpoint_id: missing,
                branch_name: "missing-fork".to_owned(),
            }),
        ))
        .unwrap();
    assert_eq!(
        fork_missing.status,
        vitagene_protocol::sim::SimStatus::Failed
    );
    assert_eq!(
        error_of(fork_missing).code,
        vitagene_protocol::sim::SimErrorCode::CheckpointUnavailable
    );
    assert_eq!(host2.world_epoch(), 0);
    assert_eq!(host2.branch_id(), branch);
    step(&host2, branch, 0, 6, 32, 1);
}

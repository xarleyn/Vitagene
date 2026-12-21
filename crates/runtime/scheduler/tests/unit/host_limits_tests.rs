use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use tempfile::TempDir;
use vitagene_persistence::{CommitRequest, WorldRepository};
use vitagene_protocol::sim::{
    BreakpointSpecV1, GetCellsQueryV1, PageRequestV1, RestoreCommandV1, SaveCommandV1,
    SetBreakpointCommandV1, SimCommandV1, SimErrorCode, SimQueryV1, SimReplyBodyV1,
    SimReplyResultV1, SimStatus, SnapshotRefV1, StepCommandV1, StepStopReasonV1,
    SubscribeTraceCommandV1, TraceFilterV1,
};
use vitagene_protocol::sim_v2::SimV2ErrorCode;
use vitagene_protocol::sim_v2_queries::{
    FieldTileRangeV1, GetFieldQueryV1, SIM_V2_QUERY_PROTOCOL_MAJOR, SIM_V2_QUERY_PROTOCOL_MINOR,
    SimV2QueryPayloadV1, SimV2QueryReplyBodyV1, SimV2QueryRequest,
};
use vitagene_protocol::{BranchId, CheckpointReason, Digest, WorldId};

use super::*;
use crate::config::SimConfig;
use crate::sim::Simulation;

const SESSION: u128 = 0x4949_4949;

fn small_config() -> SimConfig {
    SimConfig {
        initial_cells: 4,
        max_cells: 32,
        seed: 42,
        ..SimConfig::default()
    }
}

fn new_host_with_limits(limits: HostLimits) -> SimHost {
    let sim = Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).expect("simulation builds");
    SimHost::spawn_with_limits(sim, HOST_WORLD_ID, HOST_BRANCH_ID, HOST_WORLD_EPOCH, limits)
        .expect("host spawns")
}

fn command_request(
    request_id: u128,
    world_id: WorldId,
    branch_id: BranchId,
    epoch: u64,
    revision: u64,
    command: SimCommandV1,
) -> SimRequestV1 {
    SimRequestV1::command(
        request_id, SESSION, world_id, branch_id, epoch, revision, command,
    )
}

fn query_request(
    request_id: u128,
    world_id: WorldId,
    branch_id: BranchId,
    epoch: u64,
    revision: u64,
    query: SimQueryV1,
) -> SimRequestV1 {
    SimRequestV1::query(
        request_id, SESSION, world_id, branch_id, epoch, revision, query,
    )
}

fn trace_filter() -> TraceFilterV1 {
    TraceFilterV1 {
        cell_ids: vec![1],
        gene_ids: Vec::new(),
        opcode_mask: None,
        only_faults: false,
        include_registers: true,
        include_memory_writes: true,
        include_intents: true,
    }
}

fn error_of(reply: SimReplyV1) -> SimErrorV1 {
    match reply.body {
        SimReplyBodyV1::Error(error) => error,
        other => panic!("expected Error body, got {other:?}"),
    }
}

#[test]
fn host_limits_validate_rejects_invalid_configuration() {
    let defaults = HostLimits::default();
    assert!(defaults.validate().is_ok());
    assert_eq!(defaults.step_tick_budget, DEFAULT_STEP_TICK_BUDGET);
    assert_eq!(HostLimits::trace_ring_accounted_bytes(16), (160 + 224) * 16);

    let invalid = HostLimits {
        max_trace_subscriptions: 0,
        ..HostLimits::default()
    };
    assert_eq!(
        invalid.validate().unwrap_err().code,
        SimErrorCode::InvalidArgument
    );
    let invalid = HostLimits {
        max_breakpoints: 0,
        ..HostLimits::default()
    };
    assert_eq!(
        invalid.validate().unwrap_err().code,
        SimErrorCode::InvalidArgument
    );
    let invalid = HostLimits {
        max_pending_requests: 0,
        ..HostLimits::default()
    };
    assert_eq!(
        invalid.validate().unwrap_err().code,
        SimErrorCode::InvalidArgument
    );
    let invalid = HostLimits {
        step_tick_budget: 0,
        ..HostLimits::default()
    };
    assert_eq!(
        invalid.validate().unwrap_err().code,
        SimErrorCode::InvalidArgument
    );
    let invalid = HostLimits {
        rate_limit_window: Duration::ZERO,
        ..HostLimits::default()
    };
    assert_eq!(
        invalid.validate().unwrap_err().code,
        SimErrorCode::InvalidArgument
    );

    let sim = Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap();
    let rejected = SimHost::spawn_with_limits(
        sim,
        HOST_WORLD_ID,
        HOST_BRANCH_ID,
        HOST_WORLD_EPOCH,
        invalid,
    );
    assert_eq!(
        rejected.err().expect("invalid limits reject spawn").code,
        SimErrorCode::InvalidArgument
    );
}

#[test]
fn trace_subscription_and_breakpoint_caps_reject_without_state_change() {
    let limits = HostLimits {
        max_trace_subscriptions: 1,
        max_breakpoints: 1,
        max_trace_ring_bytes: HostLimits::trace_ring_accounted_bytes(32),
        ..HostLimits::default()
    };
    let host = new_host_with_limits(limits);
    let (world, branch, epoch) = (HOST_WORLD_ID, HOST_BRANCH_ID, HOST_WORLD_EPOCH);
    let before_hash = host.state_hash().unwrap();

    let first_trace = host
        .request(command_request(
            1,
            world,
            branch,
            epoch,
            0,
            SimCommandV1::SubscribeTrace(SubscribeTraceCommandV1 {
                filter: trace_filter(),
                capacity: 32,
            }),
        ))
        .unwrap();
    assert_eq!(first_trace.status, SimStatus::Applied, "{first_trace:?}");
    let second_trace = host
        .request(command_request(
            2,
            world,
            branch,
            epoch,
            0,
            SimCommandV1::SubscribeTrace(SubscribeTraceCommandV1 {
                filter: trace_filter(),
                capacity: 1,
            }),
        ))
        .unwrap();
    assert_eq!(second_trace.status, SimStatus::Rejected);
    let error = error_of(second_trace);
    assert_eq!(error.code, SimErrorCode::QuotaExceeded);
    assert_eq!(host.state_hash().unwrap(), before_hash);

    // Ring-byte accounting rejects a subscription whose capacity reservation
    // would exceed the global budget even below the subscription count cap.
    let ring_limited = new_host_with_limits(HostLimits {
        max_trace_subscriptions: 4,
        max_trace_ring_bytes: HostLimits::trace_ring_accounted_bytes(8),
        ..HostLimits::default()
    });
    let accepted = ring_limited
        .request(command_request(
            3,
            world,
            branch,
            epoch,
            0,
            SimCommandV1::SubscribeTrace(SubscribeTraceCommandV1 {
                filter: trace_filter(),
                capacity: 8,
            }),
        ))
        .unwrap();
    assert_eq!(accepted.status, SimStatus::Applied, "{accepted:?}");
    let rejected = ring_limited
        .request(command_request(
            4,
            world,
            branch,
            epoch,
            0,
            SimCommandV1::SubscribeTrace(SubscribeTraceCommandV1 {
                filter: trace_filter(),
                capacity: 1,
            }),
        ))
        .unwrap();
    assert_eq!(rejected.status, SimStatus::Rejected);
    assert_eq!(error_of(rejected).code, SimErrorCode::QuotaExceeded);
    assert_eq!(ring_limited.state_hash().unwrap(), before_hash);

    let first_bp = host
        .request(command_request(
            5,
            world,
            branch,
            epoch,
            0,
            SimCommandV1::SetBreakpoint(SetBreakpointCommandV1 {
                spec: BreakpointSpecV1::Ip { cell_id: 1, ip: 0 },
                enabled: true,
            }),
        ))
        .unwrap();
    assert_eq!(first_bp.status, SimStatus::Applied, "{first_bp:?}");
    let second_bp = host
        .request(command_request(
            6,
            world,
            branch,
            epoch,
            0,
            SimCommandV1::SetBreakpoint(SetBreakpointCommandV1 {
                spec: BreakpointSpecV1::Ip { cell_id: 2, ip: 0 },
                enabled: true,
            }),
        ))
        .unwrap();
    assert_eq!(second_bp.status, SimStatus::Rejected);
    assert_eq!(error_of(second_bp).code, SimErrorCode::QuotaExceeded);
    assert_eq!(host.state_hash().unwrap(), before_hash);
}

#[test]
fn host_rate_limit_and_query_budget_reject_non_mutating() {
    let host = new_host_with_limits(HostLimits {
        max_requests_per_window: 3,
        rate_limit_window: Duration::from_secs(60),
        ..HostLimits::default()
    });
    let (world, branch, epoch) = (HOST_WORLD_ID, HOST_BRANCH_ID, HOST_WORLD_EPOCH);
    let before_hash = host.state_hash().unwrap();
    for id in 1..=3 {
        let reply = host
            .request(query_request(
                id,
                world,
                branch,
                epoch,
                0,
                SimQueryV1::GetCapabilities,
            ))
            .unwrap();
        assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
    }
    let limited = host
        .request(query_request(
            4,
            world,
            branch,
            epoch,
            0,
            SimQueryV1::GetCapabilities,
        ))
        .unwrap();
    assert_eq!(limited.status, SimStatus::Rejected);
    let error = error_of(limited);
    assert_eq!(error.code, SimErrorCode::QuotaExceeded);
    assert!(error.retryable);
    assert_eq!(host.state_hash().unwrap(), before_hash);

    let budgeted = new_host_with_limits(HostLimits {
        query_work_budget: 2,
        ..HostLimits::default()
    });
    let before_budget_hash = budgeted.state_hash().unwrap();
    let reply = budgeted
        .request(query_request(
            1,
            world,
            branch,
            epoch,
            0,
            SimQueryV1::GetCells(GetCellsQueryV1 {
                snapshot: SnapshotRefV1 {
                    world_epoch: epoch,
                    branch_id: branch,
                    tick: 0,
                    revision: 0,
                    snapshot_token: None,
                },
                bounds: None,
                page: PageRequestV1 {
                    limit: 8,
                    cursor: None,
                },
            }),
        ))
        .unwrap();
    assert_eq!(reply.status, SimStatus::Rejected);
    assert_eq!(error_of(reply).code, SimErrorCode::QuotaExceeded);
    assert_eq!(budgeted.state_hash().unwrap(), before_budget_hash);

    let trace_budgeted = new_host_with_limits(HostLimits {
        query_work_budget: 1,
        ..HostLimits::default()
    });
    let subscribed = trace_budgeted
        .request(command_request(
            2,
            world,
            branch,
            epoch,
            0,
            SimCommandV1::SubscribeTrace(SubscribeTraceCommandV1 {
                filter: trace_filter(),
                capacity: 16,
            }),
        ))
        .unwrap();
    assert_eq!(subscribed.status, SimStatus::Applied, "{subscribed:?}");
    let stepped = trace_budgeted
        .request(command_request(
            3,
            world,
            branch,
            epoch,
            0,
            SimCommandV1::Step(StepCommandV1 { count: 2 }),
        ))
        .unwrap();
    assert_eq!(stepped.status, SimStatus::Completed, "{stepped:?}");
    let before_trace_hash = trace_budgeted.state_hash().unwrap();
    let trace = trace_budgeted
        .request(query_request(
            4,
            world,
            branch,
            epoch,
            2,
            SimQueryV1::GetTrace(vitagene_protocol::sim::GetTraceQueryV1 {
                subscription_id: vitagene_protocol::sim::SubscriptionId(1),
                page: PageRequestV1 {
                    limit: 16,
                    cursor: None,
                },
            }),
        ))
        .unwrap();
    assert_eq!(trace.status, SimStatus::Rejected, "{trace:?}");
    assert_eq!(error_of(trace).code, SimErrorCode::QuotaExceeded);
    assert_eq!(trace_budgeted.state_hash().unwrap(), before_trace_hash);

    let v2_budgeted = new_host_with_limits(HostLimits {
        query_work_budget: 2,
        ..HostLimits::default()
    });
    let before_v2_hash = v2_budgeted.state_hash().unwrap();
    let request = SimV2QueryRequest {
        protocol_major: SIM_V2_QUERY_PROTOCOL_MAJOR,
        protocol_minor: SIM_V2_QUERY_PROTOCOL_MINOR,
        request_id: 5,
        session_id: SESSION,
        world_id: world,
        branch_id: branch,
        world_epoch: epoch,
        revision: 0,
        payload: SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
            snapshot: SnapshotRefV1 {
                world_epoch: epoch,
                branch_id: branch,
                tick: 0,
                revision: 0,
                snapshot_token: None,
            },
            range: FieldTileRangeV1 {
                field_id: 0,
                layer: 0,
                min_chunk_x: 0,
                min_chunk_y: 0,
                max_chunk_x: 0,
                max_chunk_y: 0,
            },
            page: PageRequestV1 {
                limit: 1,
                cursor: None,
            },
        })),
    };
    let v2_reply = v2_budgeted.request_v2_query(request).unwrap();
    let SimV2QueryReplyBodyV1::Error(error) = v2_reply.body else {
        panic!("expected v2 query error, got {:?}", v2_reply.body);
    };
    assert_eq!(
        error.code,
        SimV2ErrorCode::Core(SimErrorCode::QuotaExceeded)
    );
    assert_eq!(v2_budgeted.state_hash().unwrap(), before_v2_hash);
}

#[test]
fn step_tick_budget_cancels_at_deterministic_completed_count() {
    let limits = HostLimits {
        step_tick_budget: 3,
        ..HostLimits::default()
    };
    let host_a = new_host_with_limits(limits.clone());
    let host_b = new_host_with_limits(limits);
    let control = new_host_with_limits(HostLimits::default());
    let (world, branch, epoch) = (HOST_WORLD_ID, HOST_BRANCH_ID, HOST_WORLD_EPOCH);

    let mut results = Vec::new();
    for (host, id) in [(&host_a, 1), (&host_b, 2)] {
        let reply = host
            .request(command_request(
                id,
                world,
                branch,
                epoch,
                0,
                SimCommandV1::Step(StepCommandV1 { count: 10 }),
            ))
            .unwrap();
        assert_eq!(reply.status, SimStatus::Cancelled, "{reply:?}");
        let SimReplyBodyV1::Result(SimReplyResultV1::Step(result)) = reply.body else {
            panic!("expected Step result");
        };
        assert_eq!(result.requested_count, 10);
        assert_eq!(result.completed_count, 3);
        assert_eq!(result.stop_reason, StepStopReasonV1::Cancelled);
        assert_eq!(result.tick, 3);
        assert_eq!(result.state, SimState::Paused);
        results.push(result);
    }
    assert_eq!(results[0], results[1]);
    assert_eq!(host_a.state_hash().unwrap(), host_b.state_hash().unwrap());

    let control_reply = control
        .request(command_request(
            3,
            world,
            branch,
            epoch,
            0,
            SimCommandV1::Step(StepCommandV1 { count: 3 }),
        ))
        .unwrap();
    assert_eq!(control_reply.status, SimStatus::Completed);
    assert_eq!(control.state_hash().unwrap(), host_a.state_hash().unwrap());

    // Host remains usable after the deterministic deadline.
    let after = host_a
        .request(command_request(
            4,
            world,
            branch,
            epoch,
            0,
            SimCommandV1::Step(StepCommandV1 { count: 2 }),
        ))
        .unwrap();
    assert_eq!(after.status, SimStatus::Completed);
    if let SimReplyBodyV1::Result(SimReplyResultV1::Step(result)) = after.body {
        assert_eq!(result.tick, 5);
        assert_eq!(result.completed_count, 2);
    } else {
        panic!("expected Step result");
    }
}

#[test]
fn cancellation_token_stops_step_at_completed_tick_boundary() {
    let host = new_host_with_limits(HostLimits::default());
    let (world, branch, epoch) = (HOST_WORLD_ID, HOST_BRANCH_ID, HOST_WORLD_EPOCH);
    let cancel = CancelToken::new();
    let worker_cancel = cancel.clone();
    let request = command_request(
        1,
        world,
        branch,
        epoch,
        0,
        SimCommandV1::Step(StepCommandV1 { count: 1_000_000 }),
    );
    let reply = std::thread::scope(|scope| {
        let handle = scope.spawn(|| host.request_cancellable(request, worker_cancel));
        super::tests::wait_for_first_step_tick(&host);
        cancel.cancel();
        handle.join().expect("step thread").expect("step reply")
    });
    assert_eq!(reply.status, SimStatus::Cancelled, "{reply:?}");
    let SimReplyBodyV1::Result(SimReplyResultV1::Step(result)) = reply.body else {
        panic!("expected Step result");
    };
    assert_eq!(result.stop_reason, StepStopReasonV1::Cancelled);
    assert!(result.completed_count > 0);
    assert!(result.completed_count < result.requested_count);
    assert_eq!(result.tick, u64::from(result.completed_count));
    assert_eq!(result.state, SimState::Paused);
    let next = host
        .request(command_request(
            2,
            world,
            branch,
            epoch,
            0,
            SimCommandV1::Step(StepCommandV1 { count: 1 }),
        ))
        .unwrap();
    assert_eq!(next.status, SimStatus::Completed);
}

#[test]
fn bounded_request_queue_returns_typed_busy() {
    let (tx, _rx) = mpsc::sync_channel(1);
    // Fill the single queue slot with a shutdown marker; no worker consumes it.
    tx.try_send(HostMessage::Shutdown).unwrap();
    let host = SimHost {
        tx: Some(tx),
        worker: None,
        shared: Arc::new(HostShared::new()),
        identity: Arc::new(Mutex::new(HostIdentity {
            world_id: HOST_WORLD_ID,
            branch_id: HOST_BRANCH_ID,
            world_epoch: HOST_WORLD_EPOCH,
            config: None,
        })),
        trusted_ui_token: 1,
        limits: HostLimits {
            max_pending_requests: 1,
            ..HostLimits::default()
        },
    };
    let err = host
        .request(query_request(
            1,
            HOST_WORLD_ID,
            HOST_BRANCH_ID,
            HOST_WORLD_EPOCH,
            0,
            SimQueryV1::GetCapabilities,
        ))
        .expect_err("full queue must reject");
    assert_eq!(err.code, SimErrorCode::Busy);
    assert!(err.retryable);
}

#[test]
fn save_and_restore_work_budget_reject_leaving_world_and_repository_unchanged() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let sim = Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap();
    let snapshot = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    let checkpoint = repo
        .commit_snapshot_v2(
            &snapshot,
            CommitRequest::manual(HOST_BRANCH_ID, None, "vitagene-host-limits-test"),
        )
        .unwrap();
    let host = SimHost::spawn_with_repository_and_limits(
        sim,
        HOST_WORLD_ID,
        HOST_BRANCH_ID,
        HOST_WORLD_EPOCH,
        repo,
        HostLimits {
            save_restore_work_budget: 1,
            ..HostLimits::default()
        },
    )
    .unwrap();
    let before_hash = host.state_hash().unwrap();
    let save = host
        .request(command_request(
            1,
            HOST_WORLD_ID,
            HOST_BRANCH_ID,
            HOST_WORLD_EPOCH,
            0,
            SimCommandV1::Save(SaveCommandV1 {
                reason: CheckpointReason::UserIntervention,
                label: None,
                pin: false,
            }),
        ))
        .unwrap();
    assert_eq!(save.status, SimStatus::Rejected, "{save:?}");
    assert_eq!(error_of(save).code, SimErrorCode::QuotaExceeded);
    assert_eq!(host.state_hash().unwrap(), before_hash);

    let restore = host
        .request(command_request(
            2,
            HOST_WORLD_ID,
            HOST_BRANCH_ID,
            HOST_WORLD_EPOCH,
            0,
            SimCommandV1::Restore(RestoreCommandV1 {
                checkpoint_id: checkpoint,
            }),
        ))
        .unwrap();
    assert_eq!(restore.status, SimStatus::Failed, "{restore:?}");
    assert_eq!(error_of(restore).code, SimErrorCode::QuotaExceeded);
    assert_eq!(host.state_hash().unwrap(), before_hash);
    assert_eq!(host.world_epoch(), HOST_WORLD_EPOCH);
    drop(host);

    let reopened = WorldRepository::open(dir.path()).unwrap();
    let checkpoints = reopened
        .list_checkpoints(&vitagene_persistence::CheckpointFilter::default())
        .unwrap();
    assert_eq!(checkpoints.len(), 1);
    let branches = reopened.list_branches().unwrap();
    assert_eq!(branches.len(), 1);
    assert_eq!(branches[0].head_checkpoint, Some(checkpoint));
}

#[test]
fn pending_jobs_cap_rejects_save_without_repository_mutation() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let sim = Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap();
    let shared = Arc::new(HostShared::new());
    let identity = Arc::new(Mutex::new(HostIdentity {
        world_id: HOST_WORLD_ID,
        branch_id: HOST_BRANCH_ID,
        world_epoch: HOST_WORLD_EPOCH,
        config: None,
    }));
    let limits = HostLimits {
        max_pending_jobs: 1,
        ..HostLimits::default()
    };
    let mut core = HostCore::new(
        sim,
        shared,
        identity,
        HOST_WORLD_ID,
        HOST_BRANCH_ID,
        HOST_WORLD_EPOCH,
        Some(HostPersistence::new(repo)),
        1,
        limits,
    );
    let before_hash = Digest::from_bytes(core.sim.state_hash());
    let branch = HOST_BRANCH_ID;
    let make_save = |id: u128| {
        SimRequestV1::command(
            id,
            SESSION,
            HOST_WORLD_ID,
            branch,
            HOST_WORLD_EPOCH,
            0,
            SimCommandV1::Save(SaveCommandV1 {
                reason: CheckpointReason::UserIntervention,
                label: None,
                pin: false,
            }),
        )
    };
    let (reply_tx1, reply_rx1) = mpsc::sync_channel(1);
    core.handle_save_command(
        make_save(1),
        reply_tx1,
        SaveCommandV1 {
            reason: CheckpointReason::UserIntervention,
            label: None,
            pin: false,
        },
    );
    assert_eq!(reply_rx1.recv().unwrap().status, SimStatus::Accepted);
    assert_eq!(core.persistence.as_ref().unwrap().pending_saves.len(), 1);
    let (reply_tx2, reply_rx2) = mpsc::sync_channel(1);
    core.handle_save_command(
        make_save(2),
        reply_tx2,
        SaveCommandV1 {
            reason: CheckpointReason::UserIntervention,
            label: None,
            pin: false,
        },
    );
    let rejected = reply_rx2.recv().unwrap();
    assert_eq!(rejected.status, SimStatus::Rejected);
    assert_eq!(error_of(rejected).code, SimErrorCode::QuotaExceeded);
    assert_eq!(
        core.persistence.as_ref().unwrap().pending_saves.len(),
        1,
        "rejected Save must not enqueue"
    );
    assert_eq!(Digest::from_bytes(core.sim.state_hash()), before_hash);
    let repo = &core.persistence.as_ref().unwrap().repo;
    assert!(repo.list_branches().unwrap().is_empty());
    assert!(
        repo.list_checkpoints(&vitagene_persistence::CheckpointFilter::default())
            .unwrap()
            .is_empty()
    );
}

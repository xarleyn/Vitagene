//! VIT-80 tests: deterministic checkpoint/branch state machine, real-host
//! SimBridge persistence integration (tempdir repository), error paths,
//! i18n parity and desktop overlay smoke.
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::{Overlay, VitageneDesktop};
use gpui::{KeyDownEvent, Modifiers, TestApp, TestAppWindow};
use vitagene_persistence::{CasLimits, RepoLimits, WorldRepository};
use vitagene_protocol::sim::{
    CheckpointListV1, CheckpointSummaryV1, ForkCommandV1, ForkResultV1, JobId, JobStateV1,
    JobStatusV1, RestoreCommandV1, SaveCommandV1, SimErrorCode, SimErrorV1, SimReplyResultV1,
    SimState,
};
use vitagene_protocol::{BranchId, CheckpointId, CheckpointReason, Digest};
use vitagene_scheduler::{HOST_BRANCH_ID, HOST_WORLD_ID, SimHost};

use crate::checkpoints::{
    CheckpointError, CheckpointFocus, CheckpointOperation, CheckpointsState, LastCheckpointAction,
    MAX_JOB_POLL_ATTEMPTS, SaveMetadata, checkpoint_reason_label, job_state_label,
};
use crate::i18n::{Language, catalog_parity_report, tr};
use crate::sim_bridge::{BridgeConfig, CheckpointSupport, SchedulerBackend, SimBridge};

struct TestDir {
    path: PathBuf,
}

impl TestDir {
    fn new(tag: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "vitagene-checkpoint-test-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temp dir");
        Self { path }
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn wait_until(mut predicate: impl FnMut() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if predicate() {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(3));
    }
}

fn wait_checkpoint_reply(
    bridge: &SimBridge,
    request_id: u128,
) -> Result<Option<SimReplyResultV1>, SimErrorV1> {
    let mut result = None;
    wait_until(
        || {
            for reply in bridge.take_checkpoint_results() {
                if reply.request_id == request_id {
                    result = Some(reply.result);
                    return true;
                }
            }
            false
        },
        "checkpoint reply",
    );
    result.expect("checkpoint reply captured")
}

fn wait_query_reply(bridge: &SimBridge, request_id: u128) -> Result<SimReplyResultV1, SimErrorV1> {
    let mut result = None;
    wait_until(
        || {
            for reply in bridge.take_query_results() {
                if reply.request_id == request_id {
                    result = Some(reply.result);
                    return true;
                }
            }
            false
        },
        "query reply",
    );
    result.expect("query reply captured")
}

fn save_job_start(bridge: &SimBridge, label: &str, pin: bool) -> JobStatusV1 {
    let request_id = bridge
        .save_checkpoint(SaveCommandV1 {
            reason: CheckpointReason::Manual,
            label: Some(label.to_owned()),
            pin,
        })
        .expect("save command queued");
    match wait_checkpoint_reply(bridge, request_id).expect("save reply") {
        Some(SimReplyResultV1::Job(job)) => job,
        other => panic!("expected Job result, got {other:?}"),
    }
}

fn wait_job_terminal(bridge: &SimBridge, job_id: JobId) -> JobStatusV1 {
    let mut last = None;
    wait_until(
        || {
            let request_id = bridge.get_job(job_id).expect("get job queued");
            let reply = wait_query_reply(bridge, request_id).expect("get job reply");
            let SimReplyResultV1::Job(status) = reply else {
                panic!("expected Job result");
            };
            let terminal = matches!(status.state, JobStateV1::Committed | JobStateV1::Failed);
            last = Some(status);
            terminal
        },
        "job terminal state",
    );
    last.expect("job status")
}

fn save_and_commit(bridge: &SimBridge, label: &str, pin: bool) -> CheckpointId {
    let queued = save_job_start(bridge, label, pin);
    assert_eq!(queued.state, JobStateV1::Queued);
    let done = wait_job_terminal(bridge, queued.job_id);
    assert_eq!(done.state, JobStateV1::Committed, "{done:?}");
    done.checkpoint_id.expect("committed checkpoint id")
}

fn list_checkpoints(
    bridge: &SimBridge,
    branch: BranchId,
    limit: u32,
    cursor: Option<Vec<u8>>,
) -> CheckpointListV1 {
    let request_id = bridge
        .get_checkpoints(branch, limit, cursor)
        .expect("get checkpoints queued");
    match wait_query_reply(bridge, request_id).expect("list reply") {
        SimReplyResultV1::Checkpoints(list) => list,
        other => panic!("expected Checkpoints result, got {other:?}"),
    }
}

fn sample_summary(id: u8, tick: u64, branch: BranchId, label: &str) -> CheckpointSummaryV1 {
    CheckpointSummaryV1 {
        checkpoint_id: CheckpointId::from_bytes([id; 32]),
        world_id: HOST_WORLD_ID,
        branch_id: branch,
        tick,
        sim_time_q32_32: 0,
        reasons: vec![CheckpointReason::Manual],
        parent_checkpoint_id: None,
        engine_build_id: "test-engine".to_owned(),
        ruleset_hash: Digest::from_bytes([0x11; 32]),
        isa_version: 1,
        snapshot_schema_version: 2,
        determinism_profile: "test-profile".to_owned(),
        state_hash: Digest::from_bytes([id; 32]),
        section_count: 1,
        label: Some(label.to_owned()),
        pinned: true,
    }
}

fn available_state(branch: BranchId) -> CheckpointsState {
    let mut state = CheckpointsState::new(CheckpointSupport::Available {
        directory: "test-repo".to_owned(),
    });
    state.observe_context(HOST_WORLD_ID, branch, 0, 0, 0);
    let _ = state.take_refresh_needed();
    state
}

fn job_status(job_id: u64, state: JobStateV1, checkpoint_id: Option<CheckpointId>) -> JobStatusV1 {
    let error = if state == JobStateV1::Failed {
        Some(SimErrorV1 {
            code: SimErrorCode::QuotaExceeded,
            retryable: false,
            detail: "quota exceeded".to_owned(),
        })
    } else {
        None
    };
    JobStatusV1 {
        job_id: JobId(job_id),
        state,
        capture_tick: Some(3),
        checkpoint_id,
        error,
    }
}

#[test]
fn real_repository_save_restore_fork_roundtrip_preserves_source_branch() {
    let dir = TestDir::new("roundtrip");
    let bridge = SimBridge::spawn_scheduler_with_config(BridgeConfig {
        repository_path: Some(dir.path.clone()),
        ..BridgeConfig::default()
    })
    .expect("scheduler bridge spawns");
    assert!(bridge.status().checkpoint_support.is_available());
    wait_until(
        || bridge.status().subscription.is_some() && bridge.status().branch_id.is_some(),
        "initial subscription/frame",
    );
    assert_eq!(bridge.status().state, SimState::Paused);
    assert_eq!(bridge.status().branch_id, Some(HOST_BRANCH_ID));

    bridge.step(3).unwrap();
    wait_until(
        || {
            let status = bridge.status();
            status.state == SimState::Paused && status.tick == 3 && !status.pending_any()
        },
        "step to tick 3",
    );
    let checkpoint_id = save_and_commit(&bridge, "alpha", true);
    let list = list_checkpoints(&bridge, HOST_BRANCH_ID, 64, None);
    assert_eq!(list.checkpoints.len(), 1);
    let summary = &list.checkpoints[0];
    assert_eq!(summary.checkpoint_id, checkpoint_id);
    assert_eq!(summary.tick, 3);
    assert_eq!(summary.branch_id, HOST_BRANCH_ID);
    assert_eq!(summary.label.as_deref(), Some("alpha"));
    assert!(summary.pinned);
    assert!(summary.reasons.contains(&CheckpointReason::Manual));
    // GetCheckpoint returns the same canonical summary.
    let detail_req = bridge.get_checkpoint(checkpoint_id).unwrap();
    match wait_query_reply(&bridge, detail_req).expect("GetCheckpoint") {
        SimReplyResultV1::Checkpoint(detail) => assert_eq!(detail.checkpoint_id, checkpoint_id),
        other => panic!("unexpected detail reply: {other:?}"),
    }

    bridge.step(3).unwrap();
    wait_until(
        || {
            let status = bridge.status();
            status.state == SimState::Paused && status.tick == 6 && !status.pending_any()
        },
        "step to tick 6",
    );
    let before_restore_revision = bridge.status().revision;

    let restore_req = bridge
        .restore_checkpoint(RestoreCommandV1 { checkpoint_id })
        .unwrap();
    let restore = match wait_checkpoint_reply(&bridge, restore_req).expect("restore reply") {
        Some(SimReplyResultV1::Restore(result)) => result,
        other => panic!("expected Restore result, got {other:?}"),
    };
    assert_eq!(restore.checkpoint_id, checkpoint_id);
    assert_eq!(restore.branch_id, HOST_BRANCH_ID);
    assert_eq!(restore.world_epoch, 1);
    assert_eq!(restore.tick, 3);
    assert_eq!(restore.revision, before_restore_revision + 1);
    wait_until(
        || {
            let status = bridge.status();
            status.world_id == Some(HOST_WORLD_ID)
                && status.branch_id == Some(HOST_BRANCH_ID)
                && status.world_epoch == Some(1)
                && status.tick == 3
                && status.state == SimState::Paused
                && status.subscription.is_some()
        },
        "restored world identity in status",
    );
    let mut restored_frame = None;
    wait_until(
        || {
            while let Some(delivery) = bridge.poll_frame() {
                if delivery.frame.world_epoch == 1 {
                    restored_frame = Some(delivery.frame);
                    return true;
                }
            }
            false
        },
        "restored world frame",
    );
    let restored_frame = restored_frame.expect("restored frame");
    assert_eq!(restored_frame.branch_id, HOST_BRANCH_ID);
    assert_eq!(restored_frame.tick, 3);
    assert_eq!(restored_frame.summary.state, SimState::Paused);
    assert_eq!(restored_frame.world_id, HOST_WORLD_ID);

    // Fork from the restored checkpoint: new branch/epoch, source branch head
    // and checkpoint list remain unchanged.
    let fork_req = bridge
        .fork_checkpoint(ForkCommandV1 {
            checkpoint_id,
            branch_name: "fork-ui".to_owned(),
        })
        .unwrap();
    let fork = match wait_checkpoint_reply(&bridge, fork_req).expect("fork reply") {
        Some(SimReplyResultV1::Fork(result)) => result,
        other => panic!("expected Fork result, got {other:?}"),
    };
    assert_eq!(fork.checkpoint_id, checkpoint_id);
    assert_ne!(fork.branch_id, HOST_BRANCH_ID);
    assert_eq!(fork.world_epoch, 2);
    assert_eq!(fork.tick, 3);
    wait_until(
        || {
            let status = bridge.status();
            status.branch_id == Some(fork.branch_id)
                && status.world_epoch == Some(2)
                && status.tick == 3
                && status.state == SimState::Paused
                && status.subscription.is_some()
        },
        "forked world identity in status",
    );
    let mut fork_frame = None;
    wait_until(
        || {
            while let Some(delivery) = bridge.poll_frame() {
                if delivery.frame.branch_id == fork.branch_id {
                    fork_frame = Some(delivery.frame);
                    return true;
                }
            }
            false
        },
        "forked world frame",
    );
    let fork_frame = fork_frame.expect("fork frame");
    assert_eq!(fork_frame.world_epoch, 2);
    assert_eq!(fork_frame.tick, 3);
    assert_eq!(fork_frame.summary.state, SimState::Paused);
    assert_eq!(fork_frame.world_id, HOST_WORLD_ID);

    let source_after = list_checkpoints(&bridge, HOST_BRANCH_ID, 64, None);
    assert_eq!(source_after.checkpoints.len(), 1);
    assert_eq!(source_after.checkpoints[0].checkpoint_id, checkpoint_id);
    let fork_list = list_checkpoints(&bridge, fork.branch_id, 64, None);
    assert!(fork_list.checkpoints.is_empty());

    // Saving on the forked branch does not alter the source branch head.
    bridge.step(1).unwrap();
    wait_until(
        || {
            let status = bridge.status();
            status.state == SimState::Paused && status.tick == 4 && !status.pending_any()
        },
        "step forked branch",
    );
    let fork_checkpoint = save_and_commit(&bridge, "fork-save", false);
    let fork_list = list_checkpoints(&bridge, fork.branch_id, 64, None);
    assert_eq!(fork_list.checkpoints.len(), 1);
    assert_eq!(fork_list.checkpoints[0].checkpoint_id, fork_checkpoint);
    assert_eq!(fork_list.checkpoints[0].branch_id, fork.branch_id);
    let source_after_second = list_checkpoints(&bridge, HOST_BRANCH_ID, 64, None);
    assert_eq!(source_after_second.checkpoints.len(), 1);
    assert_eq!(
        source_after_second.checkpoints[0].checkpoint_id,
        checkpoint_id
    );
    // Observing the source branch after fork requires a fresh epoch cursor;
    // the old branch list remains queryable by explicit branch_id.
    assert_eq!(bridge.status().branch_id, Some(fork.branch_id));
    assert_eq!(bridge.status().world_epoch, Some(2));
}

#[test]
fn no_repository_and_catalog_failure_report_unavailable_and_typed_errors() {
    // No repository host via the existing `connect()` path.
    let backend = SchedulerBackend::connect().expect("host starts");
    let bridge = SimBridge::spawn(Box::new(backend), BridgeConfig::default());
    wait_until(
        || bridge.status().subscription.is_some(),
        "no-repo subscription",
    );
    assert!(matches!(
        bridge.status().checkpoint_support,
        CheckpointSupport::Unavailable(_)
    ));
    let req = bridge
        .save_checkpoint(SaveCommandV1 {
            reason: CheckpointReason::Manual,
            label: None,
            pin: true,
        })
        .unwrap();
    let error = wait_checkpoint_reply(&bridge, req).expect_err("save must fail without repo");
    assert_eq!(error.code, SimErrorCode::CheckpointUnavailable);
    assert!(error.detail.contains("without a checkpoint repository"));
    let query = bridge.get_checkpoints(HOST_BRANCH_ID, 16, None).unwrap();
    let error = wait_query_reply(&bridge, query).expect_err("list must fail without repo");
    assert_eq!(error.code, SimErrorCode::CheckpointUnavailable);

    // Catalog open failure: point repository_path at an existing regular file.
    let dir = TestDir::new("catalog-fail");
    let blocker = dir.path.join("not-a-directory");
    std::fs::write(&blocker, b"blocker").unwrap();
    let bridge = SimBridge::spawn_scheduler_with_config(BridgeConfig {
        repository_path: Some(blocker),
        ..BridgeConfig::default()
    })
    .expect("bridge falls back to real host without panicking");
    wait_until(
        || bridge.status().subscription.is_some(),
        "catalog-failure fallback subscription",
    );
    match &bridge.status().checkpoint_support {
        CheckpointSupport::Unavailable(reason) => {
            assert!(reason.contains("checkpoint repository open failed"));
        }
        other => panic!("expected Unavailable after catalog open failure, got {other:?}"),
    }
    let req = bridge
        .save_checkpoint(SaveCommandV1 {
            reason: CheckpointReason::Manual,
            label: Some("blocked".to_owned()),
            pin: true,
        })
        .unwrap();
    let error =
        wait_checkpoint_reply(&bridge, req).expect_err("save must fail after catalog failure");
    assert_eq!(error.code, SimErrorCode::CheckpointUnavailable);
    // The simulation itself still runs (honest fallback, not a panic).
    bridge.step(1).unwrap();
    wait_until(
        || {
            let status = bridge.status();
            status.state == SimState::Paused && status.tick == 1 && !status.pending_any()
        },
        "fallback host step",
    );
}

#[test]
fn quota_failed_save_job_is_surfaced_without_fake_checkpoint() {
    let dir = TestDir::new("quota-fail");
    let repo = WorldRepository::open_with_config(
        &dir.path,
        CasLimits::default(),
        RepoLimits {
            soft_quota_bytes: 1,
            hard_quota_bytes: 1,
        },
    )
    .expect("repo opens");
    let host = SimHost::spawn_default_with_repository(repo).expect("host spawns");
    let backend =
        SchedulerBackend::from_host(host).with_checkpoint_support(CheckpointSupport::Available {
            directory: dir.path.display().to_string(),
        });
    let bridge = SimBridge::spawn(Box::new(backend), BridgeConfig::default());
    wait_until(
        || bridge.status().subscription.is_some(),
        "quota host subscription",
    );
    let queued = save_job_start(&bridge, "too-big", true);
    assert_eq!(queued.state, JobStateV1::Queued);
    let done = wait_job_terminal(&bridge, queued.job_id);
    assert_eq!(done.state, JobStateV1::Failed);
    assert_eq!(done.checkpoint_id, None);
    assert_eq!(
        done.error.as_ref().map(|error| error.code),
        Some(SimErrorCode::QuotaExceeded)
    );
    let list = list_checkpoints(&bridge, HOST_BRANCH_ID, 16, None);
    assert!(
        list.checkpoints.is_empty(),
        "failed save must not create a checkpoint"
    );

    // Feeding the same statuses to the UI state never shows "Saved".
    let mut state = available_state(HOST_BRANCH_ID);
    state.mark_save_sent(
        1,
        SaveMetadata {
            reason: CheckpointReason::Manual,
            label: Some("too-big".to_owned()),
            pin: true,
        },
    );
    let now = Instant::now();
    assert!(state.on_save_reply(1, Ok(queued.clone()), now));
    assert_eq!(state.last_action, LastCheckpointAction::None);
    let job_id = queued.job_id;
    let req = state.due_job_poll(now + Duration::from_secs(1));
    assert_eq!(req, Some(job_id));
    state.mark_job_request(2, job_id);
    assert!(state.on_job_reply(2, Ok(done.clone()), now));
    assert_eq!(state.last_action, LastCheckpointAction::None);
    // The failed save leaves the original host usable and the error visible
    // across the next authoritative frame.
    bridge.step(1).unwrap();
    wait_until(
        || bridge.status().tick == 1 && !bridge.status().pending_any(),
        "continue after a failed commit",
    );
    let status = bridge.status();
    assert_eq!(status.branch_id, Some(HOST_BRANCH_ID));
    assert_eq!(status.world_epoch, Some(0));
    state.observe_context(
        HOST_WORLD_ID,
        HOST_BRANCH_ID,
        0,
        status.tick,
        status.revision,
    );
    let error = state.last_error.as_ref().expect("failed job error");
    assert_eq!(error.operation, CheckpointOperation::Save);
    assert_eq!(error.code, Some(SimErrorCode::QuotaExceeded));
    assert!(
        error
            .display(Language::Ru)
            .contains("Хранилищу выделено 1 байт")
    );
    assert!(error.display(Language::En).contains("storage quota"));
    assert!(!error.display(Language::En).contains("⟦missing:"));
}

#[test]
fn unknown_checkpoint_and_stale_cursor_errors_are_typed() {
    let dir = TestDir::new("errors");
    let bridge = SimBridge::spawn_scheduler_with_config(BridgeConfig {
        repository_path: Some(dir.path.clone()),
        ..BridgeConfig::default()
    })
    .expect("bridge spawns");
    wait_until(
        || bridge.status().subscription.is_some(),
        "initial subscription",
    );
    let unknown = CheckpointId::from_bytes([0xAB; 32]);
    let req = bridge.get_checkpoint(unknown).unwrap();
    let error = wait_query_reply(&bridge, req).expect_err("unknown checkpoint must fail");
    assert_eq!(error.code, SimErrorCode::NotFound);

    let req = bridge
        .restore_checkpoint(RestoreCommandV1 {
            checkpoint_id: unknown,
        })
        .unwrap();
    let error = wait_checkpoint_reply(&bridge, req).expect_err("unknown restore must fail");
    assert!(matches!(
        error.code,
        SimErrorCode::CheckpointUnavailable
            | SimErrorCode::NotFound
            | SimErrorCode::PersistenceFailure
    ));

    // Create two checkpoints, take a first page with a cursor, then change the
    // world epoch via Restore: the old cursor must be rejected as stale.
    let first = save_and_commit(&bridge, "first", true);
    let _second = save_and_commit(&bridge, "second", true);
    let page = list_checkpoints(&bridge, HOST_BRANCH_ID, 1, None);
    assert_eq!(page.checkpoints.len(), 1);
    let stale_cursor = page.next_cursor.clone().expect("more than one checkpoint");
    let restore_req = bridge
        .restore_checkpoint(RestoreCommandV1 {
            checkpoint_id: first,
        })
        .unwrap();
    match wait_checkpoint_reply(&bridge, restore_req).expect("restore") {
        Some(SimReplyResultV1::Restore(result)) => assert_eq!(result.world_epoch, 1),
        other => panic!("unexpected restore reply: {other:?}"),
    }
    wait_until(
        || {
            let status = bridge.status();
            status.world_epoch == Some(1) && status.state == SimState::Paused
        },
        "restore epoch bump",
    );
    let stale_req = bridge
        .get_checkpoints(HOST_BRANCH_ID, 1, Some(stale_cursor))
        .unwrap();
    let error = wait_query_reply(&bridge, stale_req).expect_err("stale cursor must fail");
    assert_eq!(error.code, SimErrorCode::StaleSnapshot);
    assert!(error.retryable);

    // Headless state: feeding the stale cursor error clears the cursor and
    // leaves a fresh refresh path.
    let mut state = available_state(HOST_BRANCH_ID);
    state.mark_list_request(10, HOST_BRANCH_ID, false);
    assert!(state.on_list_reply(
        10,
        Ok(CheckpointListV1 {
            branch_id: HOST_BRANCH_ID,
            checkpoints: vec![sample_summary(1, 0, HOST_BRANCH_ID, "first")],
            next_cursor: Some(vec![1, 2, 3]),
        })
    ));
    assert!(state.next_cursor.is_some());
    state.mark_list_request(11, HOST_BRANCH_ID, true);
    assert!(state.on_list_reply(11, Err(error)));
    let typed = state.last_error.clone().expect("stale error");
    assert!(typed.is_stale_cursor());
    assert!(typed.retryable);
    assert!(state.next_cursor.is_none());
    assert_eq!(
        state
            .begin_refresh(HOST_BRANCH_ID, true)
            .expect("begin append"),
        None
    );
    let refresh = state
        .begin_refresh(HOST_BRANCH_ID, false)
        .expect("begin refresh")
        .expect("refresh intent");
    assert_eq!(refresh.branch_id, HOST_BRANCH_ID);
    assert_eq!(refresh.cursor, None);
    assert!(!refresh.append);
    let display = typed.display(Language::Ru);
    assert!(display.contains("StaleSnapshot"));
    assert!(!display.contains("⟦missing:"));
    state.mark_list_request(13, refresh.branch_id, refresh.append);
    assert_eq!(state.last_error.as_ref(), Some(&typed));
    assert!(state.on_list_reply(13, Ok(list_checkpoints(&bridge, HOST_BRANCH_ID, 16, None))));
    assert!(state.last_error.is_none());
    assert_eq!(state.checkpoints.len(), 2);

    // Unknown checkpoint through the state GetCheckpoint handler.
    state.mark_detail_request(12, unknown);
    assert!(state.on_checkpoint_reply(
        12,
        Err(error_from_code(
            SimErrorCode::NotFound,
            "checkpoint not found"
        ))
    ));
    let typed = state.last_error.as_ref().expect("unknown checkpoint error");
    assert_eq!(typed.operation, CheckpointOperation::GetCheckpoint);
    assert_eq!(typed.code, Some(SimErrorCode::NotFound));
}

fn error_from_code(code: SimErrorCode, detail: &str) -> SimErrorV1 {
    SimErrorV1 {
        code,
        retryable: false,
        detail: detail.to_owned(),
    }
}

fn snapshot_budget_error(operation: CheckpointOperation) -> SimErrorV1 {
    error_from_code(
        SimErrorCode::QuotaExceeded,
        &format!("snapshot work budget exceeded for {operation:?}: estimated 11468805 > 10000000"),
    )
}

#[test]
fn checkpoint_pages_and_details_stay_in_their_own_world_and_branch() {
    let branch = HOST_BRANCH_ID;
    let other_world = vitagene_protocol::WorldId::from_bytes(*b"other-test-world");
    let mut state = available_state(branch);
    let original = sample_summary(1, 1, branch, "A");
    let id = original.checkpoint_id;
    let page = |checkpoints| CheckpointListV1 {
        branch_id: branch,
        checkpoints,
        next_cursor: Some(vec![1]),
    };
    state.mark_list_request(1, branch, false);
    assert!(state.on_list_reply(1, Ok(page(vec![original.clone()]))));
    assert!(state.select_checkpoint(id));
    let mut foreign = original.clone();
    foreign.world_id = other_world;
    for append in [false, true] {
        for wrong in [
            foreign.clone(),
            sample_summary(3, 0, BranchId::from_bytes(*b"other-branch-001"), "B"),
        ] {
            state.mark_list_request(2, branch, append);
            assert!(state.on_list_reply(
                2,
                Ok(page(vec![sample_summary(2, 2, branch, "new"), wrong]))
            ));
            assert!(state.last_error.is_some());
            assert_eq!(
                state.checkpoints.as_slice(),
                std::slice::from_ref(&original)
            );
            assert_eq!(state.selected_checkpoint, Some(id));
        }
    }
    state.mark_detail_request(3, id);
    assert!(state.on_checkpoint_reply(3, Ok(foreign)));
    assert!(state.inspected_checkpoint.is_none());
    state.mark_detail_request(4, id);
    state.mark_list_request(5, branch, false);
    state.branch_name_input = "unsubmitted".to_owned();
    assert!(state.observe_context(other_world, branch, 0, 0, 0));
    assert!(!state.on_checkpoint_reply(4, Ok(original.clone())));
    assert!(!state.on_list_reply(5, Ok(page(vec![original]))));
    assert!(state.checkpoints.is_empty());
    assert!(state.selected_checkpoint.is_none());
    assert!(state.next_cursor.is_none());
    assert_eq!(state.branch_name_input, "unsubmitted");
    assert!(state.take_refresh_needed());
}

#[test]
fn checkpoint_limits_use_the_code_and_detail_and_keep_the_original_diagnostic() {
    for operation in [
        CheckpointOperation::Save,
        CheckpointOperation::Restore,
        CheckpointOperation::Fork,
    ] {
        let source = snapshot_budget_error(operation);
        let error = CheckpointError::from_sim(operation, &source);
        let ru = error.display(Language::Ru);
        let en = error.display(Language::En);
        assert!(ru.contains("11\u{202f}468\u{202f}805 единиц работы"));
        assert!(ru.contains("10\u{202f}000\u{202f}000"));
        assert!(en.contains("11,468,805 processing units"));
        assert!(en.contains("10,000,000"));
        for lang in Language::ALL {
            let message = error.display(lang);
            assert!(message.contains(&tr(lang, operation.label_key())));
            assert!(!message.contains(&source.detail));
        }
        assert_eq!(
            error.diagnostic(),
            format!("QuotaExceeded · {}", source.detail)
        );
    }
    for (code, detail, ru, en) in [
        (
            SimErrorCode::QuotaExceeded,
            "host request rate limit exceeded: max 2048 requests per 60000 ms",
            "2\u{202f}048 за 60\u{202f}000 мс",
            "2,048 requests per 60,000 ms",
        ),
        (
            SimErrorCode::QuotaExceeded,
            "pending checkpoint job limit exceeded: max 32",
            "Очередь сохранений заполнена",
            "limit is 32 jobs",
        ),
        (
            SimErrorCode::NoSpace,
            "uncompressed FieldTile v2 requires 83886226 bytes, CAS limit is 67108864",
            "Поля мира до сжатия",
            "World fields take 83,886,226 bytes before compression",
        ),
        (
            SimErrorCode::NoSpace,
            "uncompressed EvolutionState v2 requires 67174410 bytes, CAS limit is 67108864",
            "История родства организмов до сжатия",
            "Organism ancestry takes 67,174,410 bytes before compression",
        ),
        (
            SimErrorCode::PersistenceFailure,
            "length limit exceeded for long_state.cell_instructions: 1048577 > 1048576",
            "1\u{202f}048\u{202f}577 записей",
            "Cell instruction history contains 1,048,577 records",
        ),
        (
            SimErrorCode::PersistenceFailure,
            "length limit exceeded for field_cells: 1048577 > 1048576",
            "Сетка мира содержит 1\u{202f}048\u{202f}577 ячеек",
            "The world grid has 1,048,577 cells",
        ),
    ] {
        let error =
            CheckpointError::from_sim(CheckpointOperation::Save, &error_from_code(code, detail));
        assert!(error.diagnostic().contains(detail));
        for (lang, expected) in [(Language::Ru, ru), (Language::En, en)] {
            let message = error.display(lang);
            assert!(message.contains(expected), "{message}");
            assert!(!message.contains("{}") && !message.contains("⟦missing:"));
            assert!(!message.contains(detail));
        }
    }
    for (code, detail) in [
        (SimErrorCode::NoSpace, "disk full"),
        (
            SimErrorCode::NoSpace,
            "snapshot work budget exceeded for Save: estimated 20 > 10",
        ),
        (
            SimErrorCode::QuotaExceeded,
            "snapshot work budget exceeded for Save: estimated x > 10",
        ),
    ] {
        let error =
            CheckpointError::from_sim(CheckpointOperation::Save, &error_from_code(code, detail));
        assert!(error.display(Language::Ru).contains(detail));
    }
    let unsafe_detail = error_from_code(SimErrorCode::NoSpace, "disk\nfull\u{202e}");
    let error = CheckpointError::from_sim(CheckpointOperation::Save, &unsafe_detail);
    assert_eq!(error.diagnostic(), "NoSpace · disk·full·");
    assert!(error.display(Language::Ru).contains(&error.diagnostic()));
}

#[test]
fn checkpoint_rejection_survives_a_frame_and_late_background_replies() {
    let now = Instant::now();
    let summary = sample_summary(1, 3, HOST_BRANCH_ID, "old");
    let id = summary.checkpoint_id;
    let metadata = SaveMetadata {
        reason: CheckpointReason::Manual,
        label: summary.label.clone(),
        pin: true,
    };
    for operation in [
        CheckpointOperation::Save,
        CheckpointOperation::Restore,
        CheckpointOperation::Fork,
    ] {
        let mut state = available_state(HOST_BRANCH_ID);
        state.mark_save_sent(1, metadata.clone());
        assert!(state.on_save_reply(1, Ok(job_status(1, JobStateV1::Committed, Some(id))), now));
        assert!(matches!(
            state.last_action,
            LastCheckpointAction::Saved { .. }
        ));
        state.mark_list_request(2, HOST_BRANCH_ID, false);
        state.mark_detail_request(3, id);
        let error = snapshot_budget_error(operation);
        let expected = CheckpointError::from_sim(operation, &error);
        match operation {
            CheckpointOperation::Save => {
                state.mark_save_sent(4, metadata.clone());
                assert!(state.on_save_reply(4, Err(error), now));
                assert!(state.job.is_none());
            }
            CheckpointOperation::Restore => {
                state.mark_restore_sent(4, id);
                assert!(state.on_restore_reply(4, Err(error)));
            }
            CheckpointOperation::Fork => {
                state.mark_fork_sent(4, id, "branch".to_owned());
                assert!(state.on_fork_reply(4, Err(error)));
            }
            _ => unreachable!(),
        }
        assert_eq!(state.last_action, LastCheckpointAction::None);
        state.observe_context(HOST_WORLD_ID, HOST_BRANCH_ID, 0, 4, 1);
        assert!(state.on_list_reply(
            2,
            Ok(CheckpointListV1 {
                branch_id: HOST_BRANCH_ID,
                checkpoints: vec![summary.clone()],
                next_cursor: None,
            })
        ));
        assert!(state.on_checkpoint_reply(3, Ok(summary.clone())));
        assert_eq!(state.last_error.as_ref(), Some(&expected));
        state.mark_save_sent(5, metadata.clone());
        assert!(state.on_save_reply(5, Ok(job_status(2, JobStateV1::Committed, Some(id))), now));
        assert!(state.last_error.is_none());
        assert!(matches!(
            state.last_action,
            LastCheckpointAction::Saved { .. }
        ));
    }
}

#[test]
fn checkpoint_state_job_polling_is_bounded_and_truthful() {
    let mut state = available_state(HOST_BRANCH_ID);
    state.save_draft.label = "  named  ".to_owned();
    let command = state.build_save_command().expect("valid save");
    assert_eq!(command.label.as_deref(), Some("named"));
    assert!(command.pin);
    let metadata = SaveMetadata {
        reason: command.reason,
        label: command.label.clone(),
        pin: command.pin,
    };
    let now = Instant::now();
    state.mark_save_sent(1, metadata);
    assert!(state.on_save_reply(1, Ok(job_status(7, JobStateV1::Queued, None)), now));
    assert_eq!(state.last_action, LastCheckpointAction::None);
    assert!(!state.refresh_needed);
    assert_eq!(state.due_job_poll(now), None);
    let due = now + Duration::from_secs(1);
    assert_eq!(state.due_job_poll(due), Some(JobId(7)));
    state.mark_job_request(2, JobId(7));
    assert!(state.on_job_reply(2, Ok(job_status(7, JobStateV1::Writing, None)), due));
    let job = state.job.as_ref().unwrap();
    assert_eq!(job.polls, 1);
    assert!(!job.exhausted);
    let checkpoint = CheckpointId::from_bytes([0x42; 32]);
    state.mark_job_request(3, JobId(7));
    assert!(state.on_job_reply(
        3,
        Ok(job_status(7, JobStateV1::Committed, Some(checkpoint))),
        due + Duration::from_secs(1)
    ));
    match &state.last_action {
        LastCheckpointAction::Saved {
            job_id,
            checkpoint_id,
            label,
            ..
        } => {
            assert_eq!(*job_id, JobId(7));
            assert_eq!(*checkpoint_id, checkpoint);
            assert_eq!(label.as_deref(), Some("named"));
        }
        other => panic!("expected Saved confirmation, got {other:?}"),
    }
    assert!(state.refresh_needed);
    assert!(state.last_error.is_none());
    assert!(state.take_refresh_needed());
    assert_eq!(state.due_job_poll(due + Duration::from_secs(2)), None);

    // Bounded polling: repeated Queued statuses hit MAX_JOB_POLL_ATTEMPTS,
    // surface a retryable timeout state and stop scheduling until retried.
    let mut state = available_state(HOST_BRANCH_ID);
    state.mark_save_sent(
        1,
        SaveMetadata {
            reason: CheckpointReason::Manual,
            label: None,
            pin: true,
        },
    );
    let now = Instant::now();
    assert!(state.on_save_reply(1, Ok(job_status(9, JobStateV1::Queued, None)), now));
    for attempt in 0..MAX_JOB_POLL_ATTEMPTS {
        let request_id = u128::from(attempt) + 10;
        state.mark_job_request(request_id, JobId(9));
        assert!(state.on_job_reply(
            request_id,
            Ok(job_status(9, JobStateV1::Queued, None)),
            now + Duration::from_secs(1)
        ));
    }
    let job = state.job.as_ref().unwrap();
    assert!(job.exhausted);
    assert_eq!(job.polls, MAX_JOB_POLL_ATTEMPTS);
    assert_eq!(state.due_job_poll(now + Duration::from_secs(10)), None);
    let error = state.last_error.as_ref().expect("timeout error");
    assert_eq!(error.operation, CheckpointOperation::GetJob);
    assert_eq!(error.message_key, Some("checkpoint.err.job_timeout"));
    assert_eq!(state.last_action, LastCheckpointAction::None);
    let retry_now = now + Duration::from_secs(20);
    assert!(state.retry_job_poll(retry_now));
    assert_eq!(state.job.as_ref().unwrap().polls, 0);
    assert_eq!(state.due_job_poll(retry_now), Some(JobId(9)));

    // Invalid Committed status (missing checkpoint_id) is rejected, not faked.
    let mut state = available_state(HOST_BRANCH_ID);
    state.mark_save_sent(
        1,
        SaveMetadata {
            reason: CheckpointReason::Manual,
            label: None,
            pin: true,
        },
    );
    let invalid = JobStatusV1 {
        job_id: JobId(1),
        state: JobStateV1::Committed,
        capture_tick: Some(0),
        checkpoint_id: None,
        error: None,
    };
    assert!(state.on_save_reply(1, Ok(invalid), now));
    assert_eq!(state.last_action, LastCheckpointAction::None);
    assert_eq!(
        state.last_error.as_ref().and_then(|error| error.code),
        Some(SimErrorCode::Internal)
    );
}

#[test]
fn checkpoint_commands_wait_for_save_outcome_without_losing_errors_or_input() {
    let mut state = available_state(HOST_BRANCH_ID);
    let summary = sample_summary(1, 2, HOST_BRANCH_ID, "old");
    state.checkpoints.push(summary.clone());
    assert!(state.select_checkpoint(summary.checkpoint_id));
    state.branch_name_input = "next".to_owned();
    state.save_draft.label = "now".to_owned();
    let metadata = SaveMetadata {
        reason: CheckpointReason::Manual,
        label: Some("now".to_owned()),
        pin: true,
    };
    let now = Instant::now();
    let assert_locked = |state: &mut CheckpointsState| {
        for error in [
            state.build_restore_command(SimState::Paused).unwrap_err(),
            state.build_fork_command(SimState::Paused).unwrap_err(),
            state.build_save_command().unwrap_err(),
        ] {
            assert_eq!(error.code, Some(SimErrorCode::Busy));
            assert_eq!(error.message_key, Some("checkpoint.err.save_pending"));
            state.set_error(error);
        }
        assert_eq!(state.selected_checkpoint, Some(summary.checkpoint_id));
        assert_eq!(state.active_branch, Some(HOST_BRANCH_ID));
        assert_eq!(state.active_epoch, Some(0));
        assert_eq!(state.save_draft.label, "now");
        assert_eq!(state.branch_name_input, "next");
    };
    state.mark_save_sent(1, metadata.clone());
    assert_locked(&mut state);
    assert!(state.on_save_reply(1, Ok(job_status(7, JobStateV1::Queued, None)), now));
    assert_locked(&mut state);
    state.mark_job_request(2, JobId(7));
    assert!(state.on_job_reply(2, Ok(job_status(7, JobStateV1::Writing, None)), now));
    assert_locked(&mut state);
    state.mark_job_request(3, JobId(7));
    assert!(state.on_job_reply(3, Err(error_from_code(SimErrorCode::NotFound, "lost")), now));
    assert_locked(&mut state);
    assert_eq!(
        state.last_error.as_ref().unwrap().operation,
        CheckpointOperation::GetJob
    );
    assert!(state.retry_job_poll(now));
    state.mark_job_request(4, JobId(7));
    assert!(state.on_job_reply(4, Ok(job_status(7, JobStateV1::Failed, None)), now));
    state.mark_list_request(5, HOST_BRANCH_ID, false);
    assert!(state.on_list_reply(
        5,
        Ok(CheckpointListV1 {
            branch_id: HOST_BRANCH_ID,
            checkpoints: vec![summary.clone()],
            next_cursor: None,
        })
    ));
    let error = state.last_error.as_ref().unwrap();
    assert_eq!(error.operation, CheckpointOperation::Save);
    assert_eq!(error.code, Some(SimErrorCode::QuotaExceeded));
    assert_eq!(state.last_action, LastCheckpointAction::None);
    assert_eq!(state.active_epoch, Some(0));
    assert_eq!(state.selected_checkpoint, Some(summary.checkpoint_id));
    assert_eq!(state.build_save_command().unwrap().label, metadata.label);
    state.mark_save_sent(6, metadata);
    assert!(state.on_save_reply(
        6,
        Ok(job_status(
            8,
            JobStateV1::Committed,
            Some(summary.checkpoint_id)
        )),
        now
    ));
    assert!(state.last_error.is_none());
    assert!(state.build_restore_command(SimState::Paused).is_ok());
    assert!(state.build_fork_command(SimState::Paused).is_ok());
}

#[test]
fn checkpoint_state_validates_branch_and_restore_preconditions() {
    let branch = HOST_BRANCH_ID;
    let mut state = available_state(branch);
    let checkpoint = sample_summary(1, 2, branch, "cp").checkpoint_id;
    state.mark_list_request(1, branch, false);
    assert!(state.on_list_reply(
        1,
        Ok(CheckpointListV1 {
            branch_id: branch,
            checkpoints: vec![sample_summary(1, 2, branch, "cp")],
            next_cursor: None,
        })
    ));
    // Running/Stepping require Paused or Error.
    let error = state.build_restore_command(SimState::Running).unwrap_err();
    assert_eq!(error.code, Some(SimErrorCode::InvalidState));
    assert_eq!(error.message_key, Some("checkpoint.err.pause_required"));
    let error = state.build_fork_command(SimState::Stepping).unwrap_err();
    assert_eq!(error.code, Some(SimErrorCode::InvalidState));
    // No selection selected yet.
    let error = state.build_restore_command(SimState::Paused).unwrap_err();
    assert_eq!(error.code, Some(SimErrorCode::InvalidArgument));
    assert_eq!(error.message_key, Some("checkpoint.err.select_checkpoint"));
    assert!(state.select_checkpoint(checkpoint));
    assert_eq!(
        state
            .build_restore_command(SimState::Paused)
            .expect("restore command")
            .checkpoint_id,
        checkpoint
    );
    // Branch name validation.
    state.branch_name_input = "   ".to_owned();
    let error = state.build_fork_command(SimState::Paused).unwrap_err();
    assert_eq!(error.message_key, Some("checkpoint.err.branch_empty"));
    state.branch_name_input = "x".repeat(129);
    let error = state.build_fork_command(SimState::Paused).unwrap_err();
    assert_eq!(error.message_key, Some("checkpoint.err.branch_too_long"));
    state.branch_name_input = "bad\nname".to_owned();
    let error = state.build_fork_command(SimState::Paused).unwrap_err();
    assert_eq!(error.message_key, Some("checkpoint.err.branch_control"));
    state.branch_name_input = "  fork-ok  ".to_owned();
    let fork = state
        .build_fork_command(SimState::Paused)
        .expect("valid fork");
    assert_eq!(fork.branch_name, "fork-ok");
    assert_eq!(fork.checkpoint_id, checkpoint);
    // Label validation.
    state.save_draft.label = "x".repeat(257);
    let error = state.build_save_command().unwrap_err();
    assert_eq!(error.message_key, Some("checkpoint.err.label_too_long"));
    state.save_draft.label = "   ".to_owned();
    assert_eq!(state.build_save_command().unwrap().label, None);
    // Error state allows restore/fork per protocol.
    assert!(state.build_restore_command(SimState::Error).is_ok());
    assert!(state.build_fork_command(SimState::Error).is_ok());

    // Unavailable repository blocks all mutations with an explicit reason.
    let unavailable = CheckpointsState::new(CheckpointSupport::Unavailable(
        "catalog open failed".to_owned(),
    ));
    for result in [
        unavailable.build_save_command().map(|_| ()),
        unavailable
            .build_restore_command(SimState::Paused)
            .map(|_| ()),
        unavailable.build_fork_command(SimState::Paused).map(|_| ()),
    ] {
        let error = result.expect_err("unavailable");
        assert_eq!(error.code, Some(SimErrorCode::CheckpointUnavailable));
        assert!(error.display(Language::En).contains("catalog open failed"));
    }
}

#[test]
fn checkpoint_state_fork_preserves_source_branch_and_handles_errors() {
    let source = HOST_BRANCH_ID;
    let fork_branch = BranchId::from_bytes(*b"fork-branch-0001");
    let checkpoint = sample_summary(1, 4, source, "base").checkpoint_id;
    let mut state = available_state(source);
    state.mark_list_request(1, source, false);
    assert!(state.on_list_reply(
        1,
        Ok(CheckpointListV1 {
            branch_id: source,
            checkpoints: vec![sample_summary(1, 4, source, "base")],
            next_cursor: None,
        })
    ));
    assert!(state.select_checkpoint(checkpoint));
    state.mark_fork_sent(2, checkpoint, "fork-branch".to_owned());
    assert!(state.on_fork_reply(
        2,
        Ok(ForkResultV1 {
            checkpoint_id: checkpoint,
            branch_id: fork_branch,
            world_epoch: 1,
            tick: 4,
            revision: 9,
        })
    ));
    assert_eq!(state.active_branch, Some(fork_branch));
    assert_eq!(state.active_epoch, Some(1));
    assert_eq!(state.browse_branch, Some(fork_branch));
    assert!(state.checkpoints.is_empty());
    assert!(state.refresh_needed);
    assert_eq!(state.branches.len(), 2);
    let source_entry = state
        .branches
        .iter()
        .find(|entry| entry.id == source)
        .expect("source branch kept in browser");
    assert!(source_entry.name.is_none());
    let fork_entry = state
        .branches
        .iter()
        .find(|entry| entry.id == fork_branch)
        .expect("fork branch added");
    assert_eq!(fork_entry.name.as_deref(), Some("fork-branch"));
    assert_eq!(fork_entry.forked_from, Some(source));
    match &state.last_action {
        LastCheckpointAction::Forked {
            checkpoint_id,
            branch_id,
            world_epoch,
            tick,
            revision,
            branch_name,
        } => {
            assert_eq!(*checkpoint_id, checkpoint);
            assert_eq!(*branch_id, fork_branch);
            assert_eq!(*world_epoch, 1);
            assert_eq!(*tick, 4);
            assert_eq!(*revision, 9);
            assert_eq!(branch_name, "fork-branch");
        }
        other => panic!("expected Forked confirmation, got {other:?}"),
    }
    // Source branch remains selectable and its list is fresh on switch.
    assert!(state.select_browse_branch(source));
    assert_eq!(state.browse_branch, Some(source));
    assert!(state.refresh_needed);
    assert!(state.take_refresh_needed());
    // Error paths never produce success confirmations.
    let mut state = available_state(source);
    state.mark_restore_sent(3, checkpoint);
    assert!(state.on_restore_reply(3, Err(error_from_code(SimErrorCode::NotFound, "gone"))));
    assert_eq!(state.last_action, LastCheckpointAction::None);
    assert_eq!(
        state.last_error.as_ref().map(|error| error.operation),
        Some(CheckpointOperation::Restore)
    );
    state.mark_fork_sent(4, checkpoint, "x".to_owned());
    assert!(state.on_fork_reply(
        4,
        Err(error_from_code(SimErrorCode::CheckpointUnavailable, "no"))
    ));
    assert_eq!(state.last_action, LastCheckpointAction::None);
    assert_eq!(
        state.last_error.as_ref().map(|error| error.operation),
        Some(CheckpointOperation::Fork)
    );
}

#[test]
fn ui_session_persists_checkpoint_form_preferences_only() {
    use crate::ui_session::UiSession;
    let mut session = UiSession::new(Language::En);
    session.checkpoint_reason = CheckpointReason::Milestone;
    session.checkpoint_pin = false;
    let snapshot = session.persist_local();
    assert!(snapshot.contains("checkpoint_reason=milestone"));
    assert!(snapshot.contains("checkpoint_pin=false"));
    let mut restored = UiSession::new(Language::Ru);
    restored.restore_local(&snapshot).expect("restore session");
    assert_eq!(restored.checkpoint_reason, CheckpointReason::Milestone);
    assert!(!restored.checkpoint_pin);
    // Legacy snapshots without checkpoint keys keep defaults.
    let mut legacy = UiSession::new(Language::En);
    legacy
        .restore_local("version=1\nlanguage=en\ncollapsed=000000\n")
        .expect("legacy restore");
    assert_eq!(legacy.checkpoint_reason, CheckpointReason::Manual);
    assert!(legacy.checkpoint_pin);
    // Malformed preference is rejected without mutating state.
    let before = restored.clone();
    assert!(restored.restore_local("checkpoint_reason=nope\n").is_err());
    assert_eq!(restored.checkpoint_reason, before.checkpoint_reason);
}

#[test]
fn checkpoint_i18n_catalog_parity_and_reason_labels() {
    catalog_parity_report().expect("EN/RU catalog parity");
    let mut keys: Vec<&'static str> = vec![
        "palette.action.open_checkpoints",
        "checkpoint.rail",
        "checkpoint.title",
        "checkpoint.subtitle",
        "checkpoint.active_world",
        "checkpoint.active_branch",
        "checkpoint.active_epoch",
        "checkpoint.browse_branch",
        "checkpoint.branch_initial",
        "checkpoint.branch_forked",
        "checkpoint.branch_active_tag",
        "checkpoint.available",
        "checkpoint.unavailable",
        "checkpoint.unavailable_detail",
        "checkpoint.repo",
        "checkpoint.save_title",
        "checkpoint.label",
        "checkpoint.label_placeholder",
        "checkpoint.reason",
        "checkpoint.pin",
        "checkpoint.pin_on",
        "checkpoint.pin_off",
        "checkpoint.save_button",
        "checkpoint.save_status",
        "checkpoint.job_id",
        "checkpoint.job_capture_tick",
        "checkpoint.job_checkpoint",
        "checkpoint.job_polls",
        "checkpoint.job_retry",
        "checkpoint.job_none",
        "checkpoint.list_title",
        "checkpoint.list_empty",
        "checkpoint.list_loading",
        "checkpoint.refresh",
        "checkpoint.load_more",
        "checkpoint.inspect",
        "checkpoint.restore",
        "checkpoint.fork",
        "checkpoint.tick",
        "checkpoint.created_unavailable",
        "checkpoint.epoch_unavailable",
        "checkpoint.pinned_yes",
        "checkpoint.pinned_no",
        "checkpoint.reasons",
        "checkpoint.state_hash",
        "checkpoint.branch_id",
        "checkpoint.parent",
        "checkpoint.fork_title",
        "checkpoint.branch_name",
        "checkpoint.branch_placeholder",
        "checkpoint.last_action",
        "checkpoint.action.none",
        "checkpoint.action.saved",
        "checkpoint.action.restored",
        "checkpoint.action.forked",
        "checkpoint.hint",
        "checkpoint.error_title",
        "checkpoint.inspected_title",
        "checkpoint.err.refresh_needed",
        "checkpoint.err.label_too_long",
        "checkpoint.err.invalid_label",
        "checkpoint.err.pause_required",
        "checkpoint.err.select_checkpoint",
        "checkpoint.err.unknown_checkpoint",
        "checkpoint.err.branch_empty",
        "checkpoint.err.branch_too_long",
        "checkpoint.err.branch_control",
        "checkpoint.err.job_timeout",
        "checkpoint.err.in_flight",
        "checkpoint.err.unavailable",
        "checkpoint.err.invalid_job_status",
    ];
    for focus in CheckpointFocus::ALL {
        keys.push(focus.label_key());
    }
    for operation in [
        CheckpointOperation::Save,
        CheckpointOperation::Restore,
        CheckpointOperation::Fork,
        CheckpointOperation::Refresh,
        CheckpointOperation::LoadMore,
        CheckpointOperation::GetJob,
        CheckpointOperation::GetCheckpoint,
    ] {
        keys.push(operation.label_key());
    }
    for lang in Language::ALL {
        for key in &keys {
            let text = tr(lang, key);
            assert!(!text.contains("⟦missing:"), "{lang:?} missing {key}");
            assert!(!text.contains("⟦EN fallback:"), "{lang:?} fallback {key}");
        }
        for reason in CheckpointReason::ALL {
            let label = checkpoint_reason_label(lang, reason);
            assert!(!label.is_empty());
            assert!(!label.contains("⟦missing:"));
        }
        for state in [
            JobStateV1::Queued,
            JobStateV1::Writing,
            JobStateV1::Committed,
            JobStateV1::Failed,
        ] {
            assert!(!job_state_label(lang, state).contains("⟦missing:"));
        }
    }
    // Localized error lines never surface catalog fallback markers.
    let error = crate::checkpoints::CheckpointError::local(
        CheckpointOperation::Save,
        SimErrorCode::InvalidPayload,
        false,
        "checkpoint.err.branch_empty",
    );
    for lang in Language::ALL {
        let line = error.display(lang);
        assert!(line.contains("InvalidPayload"));
        assert!(!line.contains("⟦missing:"));
    }
}

fn open_checkpoint_desktop(bridge: SimBridge) -> (TestApp, TestAppWindow<VitageneDesktop>) {
    let mut app = TestApp::new();
    let mut window =
        app.open_window(|window, cx| VitageneDesktop::new_for_test(window, cx, bridge));
    window.update(|view, _, _| {
        view.poll_requested = false;
    });
    window.draw();
    (app, window)
}

#[test]
fn checkpoint_alert_stays_above_the_scroll_area_and_keeps_focus_and_diagnostics() {
    use gpui::private::serde_json::{self, Value};
    use gpui::{TestAppContext, px, size};
    let mut app = TestAppContext::single();
    {
        let (view, cx) = app.add_window_view(|window, cx| {
            let mut view = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
            view.poll_requested = false;
            view
        });
        cx.simulate_accessibility_activation();
        cx.simulate_resize(size(px(1024.), px(576.)));
        cx.update(|_, app| {
            view.update(app, |runtime, cx| {
                runtime.open_checkpoints(cx);
                runtime.ui.visual.set_scale_percent(150);
                runtime.checkpoints.focus = CheckpointFocus::Branch;
                cx.notify();
            });
        });
        let quota = CheckpointError::from_sim(
            CheckpointOperation::Save,
            &snapshot_budget_error(CheckpointOperation::Save),
        );
        let stale = CheckpointError::from_sim(
            CheckpointOperation::LoadMore,
            &error_from_code(SimErrorCode::StaleSnapshot, "stale cursor"),
        );
        for (error, language, dev_mode) in [
            (&quota, Language::Ru, false),
            (&quota, Language::En, true),
            (&stale, Language::Ru, false),
        ] {
            cx.update(|_, app| {
                view.update(app, |runtime, cx| {
                    runtime.ui.set_language(language);
                    runtime.ui.visual.dev_mode = dev_mode;
                    runtime.checkpoints.last_error = Some(error.clone());
                    cx.notify();
                });
            });
            for _ in 0..2 {
                cx.update(|window, app| {
                    window.draw(app).clear(app);
                });
                cx.run_until_parked();
            }
            let json = cx.update(|window, _| window.debug_a11y_tree_json().unwrap());
            let tree: Value = serde_json::from_str(&json).unwrap();
            let message = error.display(language);
            let node = tree["nodes"]
                .as_object()
                .unwrap()
                .values()
                .find(|node| node["aria"]["role"] == "Alert" && node["aria"]["label"] == message)
                .expect("checkpoint error exposed as an alert");
            assert_eq!(node["aria"]["description"], error.diagnostic());
            assert_eq!(
                json.contains("checkpoint-error-refresh"),
                error.is_stale_cursor()
            );
            assert_eq!(cx.debug_bounds("checkpoint-diagnostic").is_some(), dev_mode);
            let card = cx.debug_bounds("checkpoints-overlay").unwrap();
            let content = cx.debug_bounds("checkpoints-content").unwrap();
            let alert = cx.debug_bounds("checkpoint-error").unwrap();
            assert!(card.top() >= px(0.) && card.bottom() <= px(576.));
            assert!(alert.top() > card.top() && alert.bottom() <= content.top());
            assert!(content.size.height > px(90.) && content.bottom() <= card.bottom());
            assert_eq!(
                cx.update(|_, app| view.read(app).checkpoints.focus),
                CheckpointFocus::Branch
            );
        }
    }
    app.update(|cx| cx.shutdown());
}

#[test]
fn checkpoint_overlay_renders_unavailable_demo_with_keyboard_and_focus() {
    let (mut app, mut window) = open_checkpoint_desktop(SimBridge::spawn_demo(4));
    window.update(|view, _window, cx| {
        assert!(!view.checkpoints.is_available());
        view.open_checkpoints(cx);
        assert_eq!(view.ui.overlay, Overlay::Checkpoints);
        // Label field has initial focus; typing edits the UI draft only.
        assert_eq!(view.checkpoints.focus, CheckpointFocus::Label);
        for ch in ["u", "n", "s"] {
            view.checkpoints_handle_key(
                &KeyDownEvent {
                    keystroke: gpui::Keystroke {
                        modifiers: Modifiers::none(),
                        key: ch.to_owned(),
                        key_char: Some(ch.to_owned()),
                    },
                    is_held: false,
                    prefer_character_input: false,
                },
                cx,
            );
        }
        assert_eq!(view.checkpoints.save_draft.label, "uns");
        view.checkpoints_handle_key(
            &KeyDownEvent {
                keystroke: gpui::Keystroke {
                    modifiers: Modifiers::none(),
                    key: "tab".to_owned(),
                    key_char: None,
                },
                is_held: false,
                prefer_character_input: false,
            },
            cx,
        );
        assert_eq!(view.checkpoints.focus, CheckpointFocus::Branch);
        view.checkpoints_toggle_pin(cx);
        assert!(!view.checkpoints.save_draft.pin);
        assert!(!view.ui.checkpoint_pin);
        // Unavailable repository: save is blocked with a typed error, never
        // a fake Saved confirmation.
        view.checkpoints_save_action(cx);
        let error = view
            .checkpoints
            .last_error
            .as_ref()
            .expect("unavailable error");
        assert_eq!(error.code, Some(SimErrorCode::CheckpointUnavailable));
        assert_eq!(view.checkpoints.last_action, LastCheckpointAction::None);
        assert!(!view.bridge.status().pending_any());
    });
    window.draw();
    window.update(|view, _window, cx| {
        view.checkpoints_handle_key(
            &KeyDownEvent {
                keystroke: gpui::Keystroke {
                    modifiers: Modifiers::none(),
                    key: "escape".to_owned(),
                    key_char: None,
                },
                is_held: false,
                prefer_character_input: false,
            },
            cx,
        );
        assert_eq!(view.ui.overlay, Overlay::None);
    });
    window.draw();
    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn checkpoint_overlay_reopens_saved_branch_and_continues_by_fork() {
    let dir = TestDir::new("reopen-fork");
    let open = || {
        SimBridge::spawn_scheduler_with_config(BridgeConfig {
            repository_path: Some(dir.path.clone()),
            ..BridgeConfig::default()
        })
        .unwrap()
    };
    let initial = open();
    wait_until(
        || initial.status().branch_id == Some(HOST_BRANCH_ID),
        "main branch",
    );
    let base = save_and_commit(&initial, "A", true);
    let request = initial
        .fork_checkpoint(ForkCommandV1 {
            checkpoint_id: base,
            branch_name: "B".to_owned(),
        })
        .unwrap();
    let Some(SimReplyResultV1::Fork(fork)) = wait_checkpoint_reply(&initial, request).unwrap()
    else {
        panic!("expected fork result");
    };
    let source = fork.branch_id;
    initial.step(3).unwrap();
    wait_until(
        || initial.status().tick == 3 && !initial.status().pending_any(),
        "fork step",
    );
    let saved = save_and_commit(&initial, "B1", true);
    drop(initial);

    // A fresh desktop starts with just the active branch in its UI state.
    let (mut app, mut window) = open_checkpoint_desktop(open());
    wait_until(
        || {
            window.update(|view, _, _| {
                view.poll_bridge(Instant::now());
                view.checkpoints.active_branch == Some(HOST_BRANCH_ID)
            })
        },
        "fresh host",
    );
    window.update(|view, _, cx| view.open_checkpoints(cx));
    wait_until(
        || {
            window.update(|view, _, _| {
                view.poll_bridge(Instant::now());
                view.checkpoints.list_loaded
                    && view
                        .checkpoints
                        .branches
                        .iter()
                        .any(|row| row.id == source && row.name.as_deref() == Some("B"))
            })
        },
        "saved branch from GetBranches without opening Timeline",
    );
    window.update(|view, _, cx| {
        assert!(view.checkpoints.select_checkpoint(base));
        view.checkpoints.mark_detail_request(u128::MAX, base);
        view.checkpoints_select_branch_action(source, cx);
        assert_eq!(view.checkpoints.selected_checkpoint, None);
        assert!(!view.checkpoints.detail_request_matches(u128::MAX));
    });
    wait_until(
        || {
            window.update(|view, _, _| {
                view.poll_bridge(Instant::now());
                view.checkpoints.list_loaded && view.checkpoints.select_checkpoint(saved)
            })
        },
        "checkpoint B1",
    );
    window.update(|view, _, cx| {
        assert_eq!(view.checkpoints.selected_summary().unwrap().tick, 3);
        view.checkpoints_restore_action(cx);
        let error = view.checkpoints.last_error.as_ref().unwrap();
        assert_eq!(error.message_key, Some("checkpoint.err.fork_required"));
        assert!(error.display(Language::Ru).contains("Форк"));
        assert!(error.display(Language::En).contains("Fork"));
        assert_eq!(view.bridge.status().world_epoch, Some(0));
        assert_eq!(view.bridge.status().tick, 0);
        view.open_timeline(cx);
        view.timeline_select_branch_action(HOST_BRANCH_ID, cx);
        view.timeline_select_branch_action(source, cx);
        assert_eq!(view.checkpoints.browse_branch, Some(source));
    });
    wait_until(
        || {
            window.update(|view, _, _| {
                view.poll_bridge(Instant::now());
                view.checkpoints.list_loaded && view.checkpoints.select_checkpoint(saved)
            })
        },
        "timeline selection B1",
    );
    window.update(|view, _, cx| {
        view.checkpoints.branch_name_input = "C".to_owned();
        view.timeline_fork_action(cx);
        view.checkpoints.branch_name_input = "next draft".to_owned();
    });
    wait_until(
        || {
            window.update(|view, _, _| {
                view.poll_bridge(Instant::now());
                matches!(
                    view.checkpoints.last_action,
                    LastCheckpointAction::Forked { checkpoint_id, .. } if checkpoint_id == saved
                )
            })
        },
        "fork from reopened B1",
    );
    window.update(|view, _, _| {
        let status = view.bridge.status();
        assert_eq!(status.tick, 3);
        assert_eq!(status.world_epoch, Some(1));
        assert_eq!(status.state, SimState::Paused);
        let branch = status.branch_id.unwrap();
        assert_ne!(branch, HOST_BRANCH_ID);
        assert_ne!(branch, source);
        assert_eq!(view.checkpoints.browse_branch, Some(branch));
        let created = view
            .checkpoints
            .branches
            .iter()
            .find(|b| b.id == branch)
            .unwrap();
        assert_eq!(created.forked_from, Some(source));
        assert_eq!(created.name.as_deref(), Some("C"));
        assert_eq!(view.checkpoints.branch_name_input, "next draft");
    });
    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn exit_keyboard_declines_save_and_cancel_preserves_dirty_draft() {
    let dir = TestDir::new("skip-exit");
    let bridge = SimBridge::spawn_scheduler_with_config(BridgeConfig {
        repository_path: Some(dir.path.clone()),
        ..BridgeConfig::default()
    })
    .unwrap();
    wait_until(|| bridge.status().branch_id.is_some(), "initial world");
    let (mut app, mut window) = open_checkpoint_desktop(bridge);
    window.simulate_resize(gpui::size(gpui::px(800.), gpui::px(480.)));
    window.update(|view, window, cx| {
        view.ui.set_language(Language::Ru);
        view.ui.visual.set_scale_percent(150);
        view.genome_lab.set_edit_buffer("keep this");
        assert!(!view.main_window_should_close(window.window_handle().window_id(), cx));
        assert_eq!(
            view.pending_close_prompt,
            Some(crate::ClosePromptKind::UnsavedDraft)
        );
    });
    window.draw();
    window.simulate_keystroke("tab");
    window.simulate_keystroke("enter");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.pending_close_prompt),
        Some(crate::ClosePromptKind::World)
    );
    window.simulate_keystroke("escape");
    window.update(|view, window, cx| {
        assert!(view.genome_lab_has_unsaved_changes());
        assert!(!view.close_allow);
        view.genome_lab
            .set_edit_buffer(view.genome_lab.committed_source().to_owned());
        assert!(!view.main_window_should_close(window.window_handle().window_id(), cx));
        assert_eq!(
            view.pending_close_prompt,
            Some(crate::ClosePromptKind::World)
        );
    });
    window.draw();
    window.simulate_keystroke("right");
    window.simulate_keystroke("enter");
    assert!(app.windows().is_empty());
    drop(window);
    app.update(|cx| cx.shutdown());
    let repo = WorldRepository::open(&dir.path).unwrap();
    assert!(
        repo.list_checkpoints(&Default::default())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn autosave_then_save_on_exit_commits_distinct_recoverable_worlds() {
    let dir = TestDir::new("autosave-exit");
    let bridge = SimBridge::spawn_living_scenario_with_config(BridgeConfig {
        repository_path: Some(dir.path.clone()),
        ..BridgeConfig::default()
    })
    .unwrap();
    wait_until(|| bridge.status().branch_id.is_some(), "initial world");
    let (mut app, mut window) = open_checkpoint_desktop(bridge);
    let now = Instant::now();
    let first_tick = window.update(|view, _, _| {
        view.checkpoints.save_draft.label = "keep my label".into();
        view.ui.autosave_minutes = 1;
        view.bridge.play().unwrap();
        wait_until(
            || view.bridge.status().state == SimState::Running,
            "running world",
        );
        view.drive_autosave(&view.bridge.status(), now);
        view.bridge.status().tick
    });
    wait_until(
        || window.read(|view, _| view.bridge.status().tick > first_tick),
        "tick advance",
    );
    window.update(|view, _, _| {
        let latest = view.bridge.status();
        view.drive_autosave(&latest, now + Duration::from_secs(60));
        assert!(view.checkpoints.command_pending_hint().is_some());
        view.drive_autosave(&latest, now + Duration::from_secs(180));
        assert_eq!(view.checkpoints.save_draft.label, "keep my label");
        assert!(view.checkpoints.save_draft.pin);
    });
    wait_until(
        || {
            window.update(|view, _, _| {
                view.poll_bridge(Instant::now());
                matches!(
                    view.checkpoints.last_action,
                    LastCheckpointAction::Saved {
                        reason: CheckpointReason::Autosave,
                        pin: false,
                        label: None,
                        ..
                    }
                )
            })
        },
        "autosave committed",
    );
    window.update(|view, window, cx| {
        let id = window.window_handle().window_id();
        assert!(!view.main_window_should_close(id, cx));
        assert_eq!(
            view.pending_close_prompt,
            Some(crate::ClosePromptKind::World)
        );
    });
    window.draw();
    window.simulate_keystroke("escape");
    window.update(|view, window, cx| {
        assert!(view.pending_close_prompt.is_none());
        assert_eq!(view.bridge.status().state, SimState::Running);
        assert!(!view.main_window_should_close(window.window_handle().window_id(), cx));
    });
    window.draw();
    window.simulate_keystroke("enter");
    assert_eq!(app.windows().len(), 1);
    wait_until(
        || {
            if app.windows().is_empty() {
                return true;
            }
            window.update(|view, window, cx| {
                view.poll_bridge(Instant::now());
                view.drive_exit_save(window, cx);
                assert!(
                    view.world_saving.exit_error.is_none(),
                    "{:?}",
                    view.world_saving.exit_error
                );
            });
            app.windows().is_empty()
        },
        "last window closing after a manual commit",
    );
    drop(window);
    app.update(|cx| cx.shutdown());
    let repo = WorldRepository::open(&dir.path).unwrap();
    let saves = repo.list_checkpoints(&Default::default()).unwrap();
    assert_eq!(saves.len(), 2);
    for (reason, pin) in [
        (CheckpointReason::Autosave, false),
        (CheckpointReason::Manual, true),
    ] {
        let save = saves.iter().find(|s| s.reasons.contains(&reason)).unwrap();
        assert_eq!(save.pinned, pin);
        repo.load_checkpoint_v2(save.id)
            .expect("complete saved world");
    }
}

#[test]
fn saving_on_exit_keeps_the_window_open_on_quota_failure() {
    let dir = TestDir::new("exit-quota");
    let repo = WorldRepository::open_with_config(
        &dir.path,
        CasLimits::default(),
        RepoLimits {
            soft_quota_bytes: 1,
            hard_quota_bytes: 1,
        },
    )
    .unwrap();
    let host = SimHost::spawn_default_with_repository(repo).unwrap();
    let backend =
        SchedulerBackend::from_host(host).with_checkpoint_support(CheckpointSupport::Available {
            directory: dir.path.display().to_string(),
        });
    let bridge = SimBridge::spawn(Box::new(backend), BridgeConfig::default());
    wait_until(|| bridge.status().branch_id.is_some(), "quota world");
    let (mut app, mut window) = open_checkpoint_desktop(bridge);
    window.update(|view, window, cx| {
        assert!(!view.main_window_should_close(window.window_handle().window_id(), cx));
        view.begin_exit_save(cx);
    });
    wait_until(
        || {
            window.update(|view, window, cx| {
                view.poll_bridge(Instant::now());
                view.drive_exit_save(window, cx);
                view.world_saving.exit_error.is_some()
            })
        },
        "exit save failure",
    );
    window.draw();
    assert_eq!(app.windows().len(), 1);
    window.update(|view, _, cx| {
        assert_eq!(
            view.pending_close_prompt,
            Some(crate::ClosePromptKind::World)
        );
        assert_eq!(
            view.checkpoints.last_error.as_ref().and_then(|e| e.code),
            Some(SimErrorCode::QuotaExceeded)
        );
        view.cancel_close(cx);
        assert!(view.pending_close_prompt.is_none());
    });
    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn checkpoint_overlay_save_restore_fork_through_real_bridge() {
    let dir = TestDir::new("ui-flow");
    let bridge = SimBridge::spawn_scheduler_with_config(BridgeConfig {
        repository_path: Some(dir.path.clone()),
        ..BridgeConfig::default()
    })
    .expect("bridge spawns");
    let (mut app, mut window) = open_checkpoint_desktop(bridge);
    let pump = |window: &mut TestAppWindow<VitageneDesktop>,
                what: &str,
                mut done: Box<dyn FnMut(&VitageneDesktop) -> bool>| {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            let mut finished = false;
            window.update(|view, _, _| {
                view.poll_requested = false;
                view.poll_bridge(Instant::now());
                finished = done(view);
            });
            if finished {
                return;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            thread::sleep(Duration::from_millis(4));
        }
    };
    pump(
        &mut window,
        "initial frame",
        Box::new(|view| {
            let status = view.bridge.status();
            status.subscription.is_some() && status.branch_id == Some(HOST_BRANCH_ID)
        }),
    );
    window.update(|view, _, cx| {
        view.open_checkpoints(cx);
        assert_eq!(view.ui.overlay, Overlay::Checkpoints);
        assert!(view.checkpoints.is_available());
        view.bridge.step(2).unwrap();
    });
    pump(
        &mut window,
        "step to tick 2",
        Box::new(|view| {
            let status = view.bridge.status();
            status.state == SimState::Paused && status.tick == 2 && !status.pending_any()
        }),
    );
    pump(
        &mut window,
        "initial empty checkpoint list",
        Box::new(|view| view.checkpoints.list_loaded),
    );
    window.update(|view, _, _| {
        assert!(view.checkpoints.checkpoints.is_empty());
    });
    window.update(|view, _, cx| {
        view.checkpoints.save_draft.label = "ui-save".to_owned();
        view.checkpoints_save_action(cx);
    });
    pump(
        &mut window,
        "save job committed and listed",
        Box::new(|view| {
            matches!(
                view.checkpoints.last_action,
                LastCheckpointAction::Saved { .. }
            ) && view.checkpoints.checkpoints.len() == 1
                && view
                    .checkpoints
                    .job
                    .as_ref()
                    .is_some_and(|job| job.status.state == JobStateV1::Committed)
        }),
    );
    let checkpoint_id = window.update(|view, _, cx| {
        let checkpoint_id = view.checkpoints.checkpoints[0].checkpoint_id;
        assert_eq!(view.checkpoints.checkpoints[0].tick, 2);
        assert_eq!(
            view.checkpoints.checkpoints[0].label.as_deref(),
            Some("ui-save")
        );
        assert!(view.checkpoints.select_checkpoint(checkpoint_id));
        view.checkpoints_restore_action(cx);
        checkpoint_id
    });
    pump(
        &mut window,
        "restore completed and status paused/epoch 1",
        Box::new(move |view| {
            matches!(
                view.checkpoints.last_action,
                LastCheckpointAction::Restored { checkpoint_id: id, .. } if id == checkpoint_id
            ) && {
                let status = view.bridge.status();
                status.state == SimState::Paused
                    && status.world_epoch == Some(1)
                    && status.tick == 2
                    && status.branch_id == Some(HOST_BRANCH_ID)
            }
        }),
    );
    window.update(|view, _, cx| {
        view.checkpoints.branch_name_input = "ui-fork".to_owned();
        assert!(view.checkpoints.select_checkpoint(checkpoint_id));
        view.checkpoints_fork_action(cx);
    });
    let fork_branch = window.update(|view, _, _| {
        // Return captured after pump; placeholder value updated below.
        view.checkpoints.active_branch
    });
    assert_eq!(fork_branch, Some(HOST_BRANCH_ID));
    pump(
        &mut window,
        "fork completed with new branch/epoch and empty list",
        Box::new(move |view| {
            matches!(
                view.checkpoints.last_action,
                LastCheckpointAction::Forked { .. }
            ) && {
                let status = view.bridge.status();
                status.state == SimState::Paused
                    && status.world_epoch == Some(2)
                    && status.tick == 2
                    && status
                        .branch_id
                        .is_some_and(|branch| branch != HOST_BRANCH_ID)
            } && view.checkpoints.list_loaded
                && view.checkpoints.checkpoints.is_empty()
        }),
    );
    window.update(|view, _, cx| {
        let status = view.bridge.status();
        assert_eq!(view.checkpoints.active_branch, status.branch_id);
        assert_eq!(view.checkpoints.branches.len(), 2);
        assert!(
            view.checkpoints
                .branches
                .iter()
                .any(|branch| branch.id == HOST_BRANCH_ID)
        );
        // Render the populated overlay once before closing.
        cx.notify();
    });
    window.draw();
    window.update(|view, _, cx| {
        view.close_overlay(cx);
    });
    drop(window);
    app.update(|cx| cx.shutdown());
}

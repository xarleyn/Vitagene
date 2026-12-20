use super::*;
use vitagene_protocol::sim::{FrameKindV1, GetCellsQueryV1, SIM_FRAME_SCHEMA_VERSION_V1};

const WAIT_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) struct TestDir {
    pub(super) path: PathBuf,
}

impl TestDir {
    pub(super) fn new(tag: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "vitagene-bridge-test-{tag}-{}-{id}",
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

fn wait_until(mut predicate: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        if predicate() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(2));
    }
}

fn apply(
    backend: &mut DemoFrameBackend,
    command: SimCommandV1,
) -> (Result<SimReplyResultV1, SimErrorV1>, Vec<SourceOutput>) {
    let mut outputs = Vec::new();
    let result = {
        let mut emit = |output: SourceOutput| outputs.push(output);
        backend.apply_command(command, &mut emit)
    };
    (result, outputs)
}

fn emitted_frames(outputs: Vec<SourceOutput>) -> Vec<SimFrameV1> {
    outputs
        .into_iter()
        .filter_map(|output| match output {
            SourceOutput::Frame(frame) => Some(frame),
            _ => None,
        })
        .collect()
}

#[test]
fn demo_backend_handles_commands_and_is_deterministic() {
    let mut first = DemoFrameBackend::new(200);
    let mut second = DemoFrameBackend::new(200);
    let subscribe = SimCommandV1::SubscribeFrames(SubscribeFramesCommandV1 {
        max_rate_hz: 30,
        frame_kind: FrameKindV1::Full,
    });

    let (reply_a, outputs_a) = apply(&mut first, subscribe.clone());
    let (reply_b, outputs_b) = apply(&mut second, subscribe);
    assert_eq!(reply_a, reply_b);
    let subscription = match reply_a.unwrap() {
        SimReplyResultV1::FrameSubscription(subscription) => subscription,
        other => panic!("unexpected subscribe reply: {other:?}"),
    };
    assert_eq!(subscription.frame_kind, FrameKindV1::Full);
    assert_eq!(subscription.max_rate_hz, 30);
    first.attach_subscription(subscription);
    second.attach_subscription(subscription);
    let initial_a = emitted_frames(outputs_a);
    let initial_b = emitted_frames(outputs_b);
    assert_eq!(initial_a, initial_b);
    assert_eq!(initial_a.len(), 1);
    let initial = &initial_a[0];
    initial.validate().unwrap();
    assert_eq!(initial.frame_id, 1);
    assert_eq!(initial.tick, 0);
    assert_eq!(initial.revision, 0);
    assert_eq!(initial.summary.state, SimState::Paused);
    assert_eq!(initial.summary.cell_count, 200);

    // Play -> Running without emitting a frame until time advances.
    let (play_reply, play_outputs) = apply(&mut first, SimCommandV1::Play);
    let (play_reply_b, _) = apply(&mut second, SimCommandV1::Play);
    assert_eq!(play_reply, play_reply_b);
    match play_reply.unwrap() {
        SimReplyResultV1::Control(control) => {
            assert_eq!(control.state, SimState::Running);
            assert_eq!(control.tick, 0);
        }
        other => panic!("unexpected play reply: {other:?}"),
    }
    assert!(emitted_frames(play_outputs).is_empty());

    // 40 ms at 30 Hz = 1.2 ticks -> one tick per poll.
    let mut outputs_a = Vec::new();
    let mut outputs_b = Vec::new();
    {
        let mut emit_a = |output: SourceOutput| outputs_a.push(output);
        let mut emit_b = |output: SourceOutput| outputs_b.push(output);
        first.poll(Duration::from_millis(40), &mut emit_a);
        second.poll(Duration::from_millis(40), &mut emit_b);
    }
    let frames_a = emitted_frames(outputs_a);
    let frames_b = emitted_frames(outputs_b);
    assert_eq!(frames_a, frames_b);
    assert_eq!(frames_a.len(), 1);
    assert_eq!(frames_a[0].tick, 1);
    assert_eq!(frames_a[0].revision, 1);
    assert_eq!(frames_a[0].summary.state, SimState::Running);
    frames_a[0].validate().unwrap();

    // Pause stops frame production even when time passes.
    let (pause_reply, _) = apply(&mut first, SimCommandV1::Pause);
    let (pause_reply_b, _) = apply(&mut second, SimCommandV1::Pause);
    assert_eq!(pause_reply, pause_reply_b);
    match pause_reply.unwrap() {
        SimReplyResultV1::Control(control) => assert_eq!(control.state, SimState::Paused),
        other => panic!("unexpected pause reply: {other:?}"),
    }
    let mut paused_outputs = Vec::new();
    {
        let mut emit = |output: SourceOutput| paused_outputs.push(output);
        first.poll(Duration::from_millis(120), &mut emit);
    }
    assert!(emitted_frames(paused_outputs).is_empty());

    // Step(3) advances exactly three ticks and emits one Full frame.
    let (step_reply, step_outputs) =
        apply(&mut first, SimCommandV1::Step(StepCommandV1 { count: 3 }));
    let (step_reply_b, _) = apply(&mut second, SimCommandV1::Step(StepCommandV1 { count: 3 }));
    assert_eq!(step_reply, step_reply_b);
    let step_frames = emitted_frames(step_outputs);
    assert_eq!(step_frames.len(), 1);
    assert_eq!(step_frames[0].tick, 4);
    assert_eq!(step_frames[0].revision, 4);
    assert_eq!(step_frames[0].summary.state, SimState::Paused);
    step_frames[0].validate().unwrap();
    match step_reply.unwrap() {
        SimReplyResultV1::Step(step) => {
            assert_eq!(step.requested_count, 3);
            assert_eq!(step.completed_count, 3);
            assert_eq!(step.stop_reason, StepStopReasonV1::Completed);
            assert_eq!(step.tick, 4);
            assert_eq!(step.state, SimState::Paused);
        }
        other => panic!("unexpected step reply: {other:?}"),
    }

    // Invalid commands fail with protocol errors and do not advance state.
    let (running_step, _) = apply(&mut first, SimCommandV1::Play);
    assert!(matches!(running_step, Ok(SimReplyResultV1::Control(_))));
    let (err_reply, err_outputs) =
        apply(&mut first, SimCommandV1::Step(StepCommandV1 { count: 1 }));
    assert!(emitted_frames(err_outputs).is_empty());
    let err = err_reply.unwrap_err();
    assert_eq!(err.code, SimErrorCode::InvalidState);
    let (err_reply, _) = apply(&mut first, SimCommandV1::Pause);
    assert!(err_reply.is_ok());
    let (err_reply, _) = apply(
        &mut first,
        SimCommandV1::SetSpeed(SetSpeedCommandV1 {
            numerator: 0,
            denominator: 1,
        }),
    );
    assert_eq!(err_reply.unwrap_err().code, SimErrorCode::InvalidPayload);

    // SetSpeed changes scheduling only: at 4x, 40 ms = 4.8 ticks.
    let (speed_reply, _) = apply(
        &mut first,
        SimCommandV1::SetSpeed(SetSpeedCommandV1 {
            numerator: 4,
            denominator: 1,
        }),
    );
    let (speed_reply_b, _) = apply(
        &mut second,
        SimCommandV1::SetSpeed(SetSpeedCommandV1 {
            numerator: 4,
            denominator: 1,
        }),
    );
    assert_eq!(speed_reply, speed_reply_b);
    assert_eq!(
        speed_reply.unwrap(),
        SimReplyResultV1::Speed(SpeedResultV1 {
            numerator: 4,
            denominator: 1
        })
    );
    let _ = apply(&mut first, SimCommandV1::Play);
    let _ = apply(&mut second, SimCommandV1::Play);
    let mut outputs_a = Vec::new();
    let mut outputs_b = Vec::new();
    {
        let mut emit_a = |output: SourceOutput| outputs_a.push(output);
        let mut emit_b = |output: SourceOutput| outputs_b.push(output);
        first.poll(Duration::from_millis(40), &mut emit_a);
        second.poll(Duration::from_millis(40), &mut emit_b);
    }
    let frames_a = emitted_frames(outputs_a);
    let frames_b = emitted_frames(outputs_b);
    assert_eq!(frames_a, frames_b);
    assert_eq!(frames_a.len(), 1);
    assert_eq!(frames_a[0].tick, 8);
    assert_eq!(frames_a[0].summary.speed_numerator, 4);
    assert_eq!(frames_a[0].summary.speed_denominator, 1);
    frames_a[0].validate().unwrap();

    // RequestKeyframe emits a fresh Full frame without advancing the tick.
    let (key_reply, key_outputs) = apply(
        &mut first,
        SimCommandV1::RequestKeyframe(RequestKeyframeCommandV1 {
            subscription_id: subscription.subscription_id,
        }),
    );
    assert!(matches!(key_reply, Ok(SimReplyResultV1::Keyframe(_))));
    let key_frames = emitted_frames(key_outputs);
    assert_eq!(key_frames.len(), 1);
    assert_eq!(key_frames[0].frame_kind, FrameKindV1::Full);
    assert_eq!(key_frames[0].tick, 8);
    assert_ne!(key_frames[0].frame_id, frames_a[0].frame_id);
    key_frames[0].validate().unwrap();
}

#[test]
fn host_publication_losses_are_distinct_from_gaps_and_ui_coalescing() {
    let world = DemoWorld::new(3);
    let shared = Arc::new(Mutex::new(BridgeShared::new(
        "test",
        CheckpointSupport::Unavailable("test".to_owned()),
    )));
    let stats = FramePublicationStats {
        overwritten: 2,
        failed: 1,
    };
    let outputs = vec![
        SourceOutput::HostPublicationStats(stats),
        SourceOutput::Frame(world.build_frame(4, 4, 4, SimState::Running, 1, 1)),
        SourceOutput::Frame(world.build_frame(5, 5, 5, SimState::Running, 1, 1)),
        SourceOutput::HostPublicationStats(stats),
    ];
    assert!(worker::process_outputs(&shared, outputs).is_none());
    let state = lock(&shared).status();
    assert_eq!(state.host_publication, stats);
    assert_eq!(state.frame_gap_count, 1);
    assert_eq!(state.coalesced_frames, 1);
}

#[test]
fn frame_validation_rejects_stale_and_invalid_frames() {
    let world = DemoWorld::new(16);
    let mut shared = BridgeShared::new("test", CheckpointSupport::Unavailable("test".to_owned()));
    let frame0 = world.build_frame(1, 0, 0, SimState::Paused, 1, 1);
    assert!(shared.accept_frame(frame0.clone()).is_ok());
    assert_eq!(shared.context, Some(FrameContext::from_frame(&frame0)));

    let frame1 = world.build_frame(2, 1, 1, SimState::Paused, 1, 1);
    assert!(shared.accept_frame(frame1.clone()).is_ok());

    // Wrong envelope identity.
    let mut wrong_world = frame1.clone();
    wrong_world.frame_id = 3;
    wrong_world.world_id = WorldId::from_bytes(*b"another-world-01");
    assert_eq!(
        shared.accept_frame(wrong_world).unwrap_err(),
        FrameRejection::Stale {
            reason: StaleReason::WorldIdMismatch,
            frame_id: 3,
            tick: 1,
            revision: 1,
        }
    );
    let mut wrong_branch = frame1.clone();
    wrong_branch.frame_id = 3;
    wrong_branch.branch_id = BranchId::from_bytes(*b"another-branch-1");
    assert!(matches!(
        shared.accept_frame(wrong_branch).unwrap_err(),
        FrameRejection::Stale {
            reason: StaleReason::BranchIdMismatch,
            ..
        }
    ));
    let mut wrong_epoch = frame1.clone();
    wrong_epoch.frame_id = 3;
    wrong_epoch.world_epoch += 1;
    assert!(matches!(
        shared.accept_frame(wrong_epoch).unwrap_err(),
        FrameRejection::Stale {
            reason: StaleReason::EpochMismatch,
            ..
        }
    ));

    // Non-monotonic sequence: duplicate frame_id, regressed revision/tick.
    let mut duplicate_id = frame1.clone();
    duplicate_id.tick = 2;
    duplicate_id.revision = 2;
    assert!(matches!(
        shared.accept_frame(duplicate_id).unwrap_err(),
        FrameRejection::Stale {
            reason: StaleReason::FrameIdNotAdvancing,
            ..
        }
    ));

    let mut regressed_revision = world.build_frame(4, 1, 0, SimState::Paused, 1, 1);
    regressed_revision.frame_id = 4;
    assert!(matches!(
        shared.accept_frame(regressed_revision).unwrap_err(),
        FrameRejection::Stale {
            reason: StaleReason::RevisionRegressed,
            ..
        }
    ));

    let mut regressed_tick = world.build_frame(5, 0, 2, SimState::Paused, 1, 1);
    regressed_tick.frame_id = 5;
    assert!(matches!(
        shared.accept_frame(regressed_tick).unwrap_err(),
        FrameRejection::Stale {
            reason: StaleReason::TickRegressed,
            ..
        }
    ));

    let mut mismatch = world.build_frame(6, 3, 1, SimState::Paused, 1, 1);
    mismatch.frame_id = 6;
    assert!(matches!(
        shared.accept_frame(mismatch).unwrap_err(),
        FrameRejection::Stale {
            reason: StaleReason::TickRevisionMismatch,
            ..
        }
    ));

    // Invalid protocol payloads: zero frame_id, unsorted cells, bad schema.
    let mut zero_id = world.build_frame(0, 2, 2, SimState::Paused, 1, 1);
    zero_id.frame_id = 0;
    assert!(matches!(
        shared.accept_frame(zero_id).unwrap_err(),
        FrameRejection::Invalid(_)
    ));

    let mut unsorted = world.build_frame(7, 2, 2, SimState::Paused, 1, 1);
    unsorted.frame_id = 7;
    unsorted.cells.swap(0, 1);
    assert!(matches!(
        shared.accept_frame(unsorted).unwrap_err(),
        FrameRejection::Invalid(_)
    ));

    let mut bad_schema = world.build_frame(8, 2, 2, SimState::Paused, 1, 1);
    bad_schema.frame_id = 8;
    bad_schema.schema_version = SIM_FRAME_SCHEMA_VERSION_V1 + 1;
    assert!(matches!(
        shared.accept_frame(bad_schema).unwrap_err(),
        FrameRejection::Invalid(_)
    ));

    assert_eq!(shared.stale_frames, 7);
    assert_eq!(shared.invalid_frames, 3);
    // The faulty frames never displaced the last valid context/frame.
    assert_eq!(shared.context, Some(FrameContext::from_frame(&frame1)));
    assert_eq!(shared.last_frame_id, Some(2));
    assert_eq!(shared.slot.as_ref().map(|frame| frame.frame_id), Some(2));
}

#[test]
fn latest_slot_coalesces_without_frame_gap_noise() {
    let world = DemoWorld::new(20);
    let mut shared = BridgeShared::new("test", CheckpointSupport::Unavailable("test".to_owned()));
    shared.subscription = Some(FrameSubscriptionV1 {
        subscription_id: SubscriptionId(7),
        frame_kind: FrameKindV1::Full,
        max_rate_hz: 30,
    });

    for frame_id in 1..=3u64 {
        let frame = world.build_frame(frame_id, frame_id - 1, frame_id - 1, SimState::Paused, 1, 1);
        assert!(shared.accept_frame(frame).is_ok());
    }
    assert_eq!(shared.frames_published, 3);
    assert_eq!(shared.coalesced_frames, 2);
    assert_eq!(shared.slot.as_ref().map(|f| f.frame_id), Some(3));

    // Only the latest frame is delivered; UI coalescing is counted in
    // coalesced_frames but is not surfaced as a FrameGap banner/event.
    let delivery = shared.take_latest().expect("latest frame");
    assert_eq!(delivery.frame.frame_id, 3);
    assert!(delivery.gap.is_none());
    assert!(shared.take_latest().is_none());
    assert_eq!(shared.frame_gap_count, 0);
    assert_eq!(shared.frames_delivered, 1);

    // Frame 4 is latched, then overwritten by 5 before delivery.
    for frame_id in 4..=5u64 {
        let frame = world.build_frame(frame_id, frame_id - 1, frame_id - 1, SimState::Paused, 1, 1);
        assert!(shared.accept_frame(frame).is_ok());
    }
    assert_eq!(shared.coalesced_frames, 3);
    let delivery = shared.take_latest().expect("latest frame");
    assert_eq!(delivery.frame.frame_id, 5);
    assert!(delivery.gap.is_none());
    assert_eq!(shared.frame_gap_count, 0);

    // Sequential delivery has no gap.
    let frame6 = world.build_frame(6, 5, 5, SimState::Paused, 1, 1);
    assert!(shared.accept_frame(frame6).is_ok());
    let delivery = shared.take_latest().expect("frame 6");
    assert_eq!(delivery.frame.frame_id, 6);
    assert!(delivery.gap.is_none());
    assert_eq!(shared.frame_gap_count, 0);
    assert!(shared.take_latest().is_none());

    // A real source-level jump (frame 7 never latched) is still reported.
    let frame8 = world.build_frame(8, 7, 7, SimState::Paused, 1, 1);
    assert!(shared.accept_frame(frame8).is_ok());
    let delivery = shared.take_latest().expect("frame 8");
    assert_eq!(delivery.frame.frame_id, 8);
    assert_eq!(
        delivery.gap.expect("true source skip must report FrameGap"),
        FrameGapEventV1 {
            subscription_id: SubscriptionId(7),
            last_frame_id: 6,
            next_available_frame_id: 8,
        }
    );
    assert_eq!(shared.frame_gap_count, 1);

    // A rejected duplicate frame does not replace the slot or counters.
    let published = shared.frames_published;
    let duplicate = world.build_frame(6, 5, 5, SimState::Paused, 1, 1);
    assert!(shared.accept_frame(duplicate).is_err());
    assert!(shared.slot.is_none());
    assert_eq!(shared.frames_published, published);
}

fn gap_test_bridge() -> BridgeShared {
    let mut shared = BridgeShared::new("test", CheckpointSupport::Unavailable("test".to_owned()));
    shared.subscription = Some(FrameSubscriptionV1 {
        subscription_id: SubscriptionId(7),
        frame_kind: FrameKindV1::Full,
        max_rate_hz: 30,
    });
    shared
}

fn source_gap(last_frame_id: u64, next_available_frame_id: u64) -> FrameGapEventV1 {
    FrameGapEventV1 {
        subscription_id: SubscriptionId(7),
        last_frame_id,
        next_available_frame_id,
    }
}

#[test]
fn frame_gap_survives_slot_overwrites_and_rejected_duplicates() {
    let world = DemoWorld::new(4);
    let frame = |id| world.build_frame(id, id, id, SimState::Running, 1, 1);
    let mut shared = gap_test_bridge();
    for id in 1..=6 {
        shared.accept_frame(frame(id)).unwrap();
    }
    let first = shared.take_latest().unwrap();
    assert_eq!(first.frame.frame_id, 6);
    assert_eq!(first.gap, None);

    shared.accept_frame(frame(8)).unwrap();
    assert!(shared.accept_frame(frame(8)).is_err());
    let mut stale = frame(20);
    stale.world_epoch += 1;
    assert!(shared.accept_frame(stale).is_err());
    shared.accept_frame(frame(9)).unwrap();
    let latest = shared.take_latest().unwrap();
    assert_eq!(latest.frame.frame_id, 9);
    assert_eq!(latest.gap, Some(source_gap(6, 8)));
    assert_eq!(shared.frames_published, 8);
    assert_eq!(shared.frames_delivered, 2);
    assert_eq!(shared.coalesced_frames, 6);
    assert_eq!(shared.stale_frames, 2);
    assert_eq!(shared.frame_gap_count, 1);
    assert_eq!(shared.vfx_reset_generation, 1);

    assert!(shared.accept_frame(frame(9)).is_err());
    assert!(shared.take_latest().is_none());
    shared.accept_frame(frame(10)).unwrap();
    assert_eq!(shared.take_latest().unwrap().gap, None);
    assert_eq!(shared.frame_gap_count, 1);
    assert_eq!(shared.stale_frames, 3);
    assert_eq!(shared.vfx_reset_generation, 1);
}

#[test]
fn frame_gap_counts_each_source_jump_and_delivers_the_latest_one() {
    let world = DemoWorld::new(4);
    let frame = |id| world.build_frame(id, id, id, SimState::Running, 1, 1);
    let mut shared = gap_test_bridge();
    for id in [3, 4] {
        shared.accept_frame(frame(id)).unwrap();
    }
    assert_eq!(shared.take_latest().unwrap().gap, Some(source_gap(0, 3)));
    for id in [5, 7, 9, 10] {
        shared.accept_frame(frame(id)).unwrap();
    }
    let latest = shared.take_latest().unwrap();
    assert_eq!(latest.frame.frame_id, 10);
    assert_eq!(latest.gap, Some(source_gap(7, 9)));
    assert_eq!(shared.frames_published, 6);
    assert_eq!(shared.frames_delivered, 2);
    assert_eq!(shared.coalesced_frames, 4);
    assert_eq!(shared.frame_gap_count, 3);
    assert_eq!(shared.vfx_reset_generation, 3);
}

#[test]
fn frame_gap_explicit_report_waits_for_its_frame_and_counts_once() {
    let world = DemoWorld::new(4);
    let frame = |id| world.build_frame(id, id, id, SimState::Running, 1, 1);
    let mut shared = gap_test_bridge();
    shared.accept_frame(frame(1)).unwrap();
    let gap = source_gap(1, 3);
    shared.record_source_gap(gap);
    shared.record_source_gap(gap);
    assert_eq!(
        shared.notices.pop_front(),
        Some(BridgeNotice::FrameGap(gap))
    );
    assert!(shared.notices.is_empty());
    assert_eq!(shared.vfx_reset_generation, 1);
    assert_eq!(shared.take_latest().unwrap().gap, None);
    assert!(shared.take_latest().is_none());

    shared.accept_frame(frame(3)).unwrap();
    shared.accept_frame(frame(4)).unwrap();
    shared.record_source_gap(gap);
    assert_eq!(shared.take_latest().unwrap().gap, Some(gap));
    shared.record_source_gap(gap);
    assert!(shared.notices.is_empty());
    assert_eq!(shared.frame_gap_count, 1);
    assert_eq!(shared.vfx_reset_generation, 1);
    assert_eq!(shared.coalesced_frames, 1);

    // The full frame can also arrive before its explicit gap report.
    shared.accept_frame(frame(6)).unwrap();
    shared.record_source_gap(source_gap(4, 6));
    assert_eq!(shared.take_latest().unwrap().gap, Some(source_gap(4, 6)));
    assert_eq!(shared.frame_gap_count, 2);
    assert_eq!(shared.vfx_reset_generation, 2);
}

#[test]
fn frame_gap_event_can_force_a_snap_even_for_adjacent_ids() {
    let world = DemoWorld::new(4);
    let frame = |id| world.build_frame(id, id, id, SimState::Running, 1, 1);
    let mut shared = gap_test_bridge();
    let first = shared.accept_frame(frame(1)).unwrap();
    assert_eq!(shared.take_latest().unwrap().gap, None);
    shared.accept_frame(frame(2)).unwrap();
    let gap = source_gap(1, 2);
    shared.record_event(SimEventV1 {
        world_id: first.world_id,
        branch_id: first.branch_id,
        world_epoch: first.world_epoch,
        tick: first.tick,
        sequence: 1,
        payload: SimEventPayloadV1::FrameGap(gap),
    });
    shared.accept_frame(frame(3)).unwrap();
    assert_eq!(shared.take_latest().unwrap().gap, Some(gap));
    assert_eq!(shared.debug_events.len(), 1);
    assert_eq!(shared.frame_gap_count, 1);
    assert_eq!(shared.vfx_reset_generation, 1);
}

#[test]
fn frame_gap_does_not_cross_world_activation_or_subscriptions() {
    let world = DemoWorld::new(4);
    let frame = |id| world.build_frame(id, id, id, SimState::Running, 1, 1);
    let mut shared = gap_test_bridge();
    shared.accept_frame(frame(1)).unwrap();
    shared.accept_frame(frame(3)).unwrap();
    shared.record_source_gap(source_gap(3, 5));
    shared.reset_for_world_activation(0, 0, SimState::Paused);
    assert!(shared.take_latest().is_none());
    assert!(shared.notices.is_empty());
    shared.subscription = Some(FrameSubscriptionV1 {
        subscription_id: SubscriptionId(8),
        frame_kind: FrameKindV1::Full,
        max_rate_hz: 30,
    });
    shared.record_source_gap(source_gap(5, 7));
    // The host keeps numbering frames across restore/fork.
    let mut restored = frame(12);
    restored.world_epoch += 1;
    shared.accept_frame(restored).unwrap();
    assert_eq!(shared.take_latest().unwrap().gap, None);
    assert!(shared.notices.is_empty());
    assert_eq!(shared.frame_gap_count, 2);
    assert_eq!(shared.vfx_reset_generation, 3);
    assert_eq!(shared.coalesced_frames, 1);
}

#[test]
fn command_transitions_follow_protocol_matrix() {
    let mut shared = BridgeShared::new("test", CheckpointSupport::Unavailable("test".to_owned()));
    assert_eq!(shared.state, SimState::Paused);
    assert_eq!((shared.speed_numerator, shared.speed_denominator), (1, 1));

    // Paused: Pause is a no-op, Play queues and sets pending.starting.
    assert_eq!(
        shared.validate_ui(&BridgeCommand::Pause),
        Ok(CommandOutcome::IgnoredNoOp)
    );
    assert_eq!(
        shared.validate_ui(&BridgeCommand::Play),
        Ok(CommandOutcome::Queued)
    );
    shared.mark_pending(&BridgeCommand::Play);
    assert!(shared.pending.starting);
    assert_eq!(
        shared.validate_ui(&BridgeCommand::Play),
        Ok(CommandOutcome::IgnoredPending)
    );
    assert_eq!(
        shared.validate_ui(&BridgeCommand::Pause),
        Ok(CommandOutcome::IgnoredPending)
    );
    assert_eq!(
        shared
            .validate_ui(&BridgeCommand::SetSpeed(SetSpeedCommandV1 {
                numerator: 0,
                denominator: 1
            }))
            .unwrap_err()
            .code,
        SimErrorCode::InvalidPayload
    );
    // SetSpeed is still allowed while another transition is pending.
    assert_eq!(
        shared.validate_ui(&BridgeCommand::SetSpeed(SetSpeedCommandV1 {
            numerator: 2,
            denominator: 1
        })),
        Ok(CommandOutcome::Queued)
    );

    // Confirmed Play -> Running.
    shared.complete_command(
        &BridgeCommand::Play,
        Ok(SimReplyResultV1::Control(ControlStateV1 {
            state: SimState::Running,
            tick: 0,
            speed_numerator: 1,
            speed_denominator: 1,
        })),
    );
    assert_eq!(shared.state, SimState::Running);
    assert!(!shared.pending.any());
    assert_eq!(
        shared.validate_ui(&BridgeCommand::Play),
        Ok(CommandOutcome::IgnoredNoOp)
    );
    assert_eq!(
        shared
            .validate_ui(&BridgeCommand::Step(StepCommandV1 { count: 1 }))
            .unwrap_err()
            .code,
        SimErrorCode::InvalidState
    );
    assert_eq!(
        shared.validate_ui(&BridgeCommand::Pause),
        Ok(CommandOutcome::Queued)
    );
    shared.mark_pending(&BridgeCommand::Pause);
    assert_eq!(
        shared.validate_ui(&BridgeCommand::Pause),
        Ok(CommandOutcome::IgnoredPending)
    );
    shared.complete_command(
        &BridgeCommand::Pause,
        Ok(SimReplyResultV1::Control(ControlStateV1 {
            state: SimState::Paused,
            tick: 4,
            speed_numerator: 1,
            speed_denominator: 1,
        })),
    );
    assert_eq!(shared.state, SimState::Paused);
    assert_eq!(shared.tick, 4);

    // Step payload validation and pending duplicate handling.
    assert_eq!(
        shared
            .validate_ui(&BridgeCommand::Step(StepCommandV1 { count: 0 }))
            .unwrap_err()
            .code,
        SimErrorCode::InvalidPayload
    );
    assert_eq!(
        shared
            .validate_ui(&BridgeCommand::Step(StepCommandV1 { count: 1_000_001 }))
            .unwrap_err()
            .code,
        SimErrorCode::InvalidPayload
    );
    assert_eq!(
        shared.validate_ui(&BridgeCommand::Step(StepCommandV1 { count: 5 })),
        Ok(CommandOutcome::Queued)
    );
    shared.mark_pending(&BridgeCommand::Step(StepCommandV1 { count: 5 }));
    assert_eq!(
        shared.validate_ui(&BridgeCommand::Step(StepCommandV1 { count: 1 })),
        Ok(CommandOutcome::IgnoredPending)
    );
    assert_eq!(
        shared.validate_ui(&BridgeCommand::Play),
        Ok(CommandOutcome::IgnoredPending)
    );
    shared.complete_command(
        &BridgeCommand::Step(StepCommandV1 { count: 5 }),
        Ok(SimReplyResultV1::Step(StepResultV1 {
            requested_count: 5,
            completed_count: 5,
            stop_reason: StepStopReasonV1::Completed,
            tick: 9,
            state: SimState::Paused,
        })),
    );
    assert_eq!(shared.state, SimState::Paused);
    assert_eq!(shared.tick, 9);
    assert!(!shared.pending.any());

    // SetSpeed reply updates rational speed; RequestKeyframe needs a subscription.
    shared.subscription = Some(FrameSubscriptionV1 {
        subscription_id: SubscriptionId(1),
        frame_kind: FrameKindV1::Full,
        max_rate_hz: 30,
    });
    shared.complete_command(
        &BridgeCommand::SetSpeed(SetSpeedCommandV1 {
            numerator: 3,
            denominator: 2,
        }),
        Ok(SimReplyResultV1::Speed(SpeedResultV1 {
            numerator: 3,
            denominator: 2,
        })),
    );
    assert_eq!((shared.speed_numerator, shared.speed_denominator), (3, 2));
    assert_eq!(
        shared.validate_ui(&BridgeCommand::RequestKeyframe),
        Ok(CommandOutcome::Queued)
    );
    shared.mark_pending(&BridgeCommand::RequestKeyframe);
    shared.complete_command(
        &BridgeCommand::RequestKeyframe,
        Ok(SimReplyResultV1::Keyframe(KeyframeResultV1 {
            subscription_id: SubscriptionId(1),
        })),
    );
    assert_eq!(shared.resync_requests, 1);
    assert!(!shared.pending.any());

    // Command error clears pending, keeps state, records last_error/notice.
    assert_eq!(
        shared.validate_ui(&BridgeCommand::Play),
        Ok(CommandOutcome::Queued)
    );
    shared.mark_pending(&BridgeCommand::Play);
    shared.complete_command(
        &BridgeCommand::Play,
        Err(sim_error(SimErrorCode::Busy, true, "busy")),
    );
    assert!(!shared.pending.any());
    assert_eq!(shared.state, SimState::Paused);
    assert_eq!(shared.command_errors, 1);
    assert_eq!(
        shared.last_error.as_ref().map(|error| error.code),
        Some(SimErrorCode::Busy)
    );

    // Stepping: Play/Pause/Step unavailable, SetSpeed/Keyframe allowed.
    shared.state = SimState::Stepping;
    for command in [
        BridgeCommand::Play,
        BridgeCommand::Pause,
        BridgeCommand::Step(StepCommandV1 { count: 1 }),
    ] {
        assert_eq!(
            shared.validate_ui(&command).unwrap_err().code,
            SimErrorCode::Busy
        );
    }
    assert_eq!(
        shared.validate_ui(&BridgeCommand::SetSpeed(SetSpeedCommandV1 {
            numerator: 1,
            denominator: 2
        })),
        Ok(CommandOutcome::Queued)
    );
    assert_eq!(
        shared.validate_ui(&BridgeCommand::RequestKeyframe),
        Ok(CommandOutcome::Queued)
    );

    // Restoring: commands -> Busy.
    shared.state = SimState::Restoring;
    assert_eq!(
        shared
            .validate_ui(&BridgeCommand::SetSpeed(SetSpeedCommandV1 {
                numerator: 1,
                denominator: 1
            }))
            .unwrap_err()
            .code,
        SimErrorCode::Busy
    );
    assert_eq!(
        shared
            .validate_ui(&BridgeCommand::RequestKeyframe)
            .unwrap_err()
            .code,
        SimErrorCode::Busy
    );

    // Error: Play -> RecoveryRequired, others InvalidState.
    shared.state = SimState::Error;
    assert_eq!(
        shared.validate_ui(&BridgeCommand::Play).unwrap_err().code,
        SimErrorCode::RecoveryRequired
    );
    assert_eq!(
        shared.validate_ui(&BridgeCommand::Pause).unwrap_err().code,
        SimErrorCode::InvalidState
    );
    assert_eq!(
        shared
            .validate_ui(&BridgeCommand::Step(StepCommandV1 { count: 1 }))
            .unwrap_err()
            .code,
        SimErrorCode::InvalidState
    );
    assert_eq!(
        shared
            .validate_ui(&BridgeCommand::SetSpeed(SetSpeedCommandV1 {
                numerator: 1,
                denominator: 1
            }))
            .unwrap_err()
            .code,
        SimErrorCode::InvalidState
    );
}

#[test]
fn bridge_worker_drives_demo_backend_and_stops_repaint_when_paused() {
    let bridge = SimBridge::spawn_demo_with_config(
        128,
        BridgeConfig {
            frame_rate_hz: 30,
            command_queue_capacity: 8,
            repository_path: None,
        },
    );
    assert_eq!(bridge.source_label(), "SYNTHETIC DEMO");

    // Initial Full frame emitted on subscription.
    let mut initial = None;
    assert!(wait_until(|| {
        if let Some(delivery) = bridge.poll_frame() {
            initial = Some(delivery);
            true
        } else {
            false
        }
    }));
    let delivery = initial.expect("initial frame");
    let frame = delivery.frame;
    frame.validate().unwrap();
    assert_eq!(frame.frame_id, 1);
    assert_eq!(frame.tick, 0);
    assert_eq!(frame.summary.state, SimState::Paused);
    assert_eq!(frame.summary.cell_count, 128);
    assert!(delivery.gap.is_none());
    assert_eq!(frame.world_id, crate::demo_world::DEMO_WORLD_ID);
    assert_eq!(frame.branch_id, crate::demo_world::DEMO_BRANCH_ID);
    assert_eq!(frame.world_epoch, crate::demo_world::DEMO_WORLD_EPOCH);

    assert!(wait_until(|| bridge.status().subscription.is_some()));
    let status = bridge.status();
    assert_eq!(status.state, SimState::Paused);
    assert_eq!((status.speed_numerator, status.speed_denominator), (1, 1));
    assert!(!status.worker_stopped);

    // Step(3) while paused delivers a tick-3 frame and returns to Paused.
    assert_eq!(bridge.step(3).unwrap(), CommandOutcome::Queued);
    let mut stepped = None;
    assert!(wait_until(|| {
        if let Some(delivery) = bridge.poll_frame()
            && delivery.frame.tick == 3
        {
            stepped = Some(delivery);
            return true;
        }
        // The worker can publish between poll_frame and a status read.
        // Wait for the delivery this test consumes, even if already paused.
        false
    }));
    let delivery = stepped.expect("step frame");
    assert!(wait_until(|| {
        let status = bridge.status();
        status.state == SimState::Paused
            && status.tick == 3
            && status.pending == PendingFlags::default()
    }));
    assert_eq!(delivery.frame.tick, 3);
    assert_eq!(delivery.frame.revision, 3);
    assert_eq!(delivery.frame.summary.state, SimState::Paused);
    assert_eq!(delivery.frame.frame_id, 2);
    assert!(delivery.gap.is_none());
    assert_eq!(bridge.status().state, SimState::Paused);
    assert_eq!(bridge.status().last_frame_id, Some(2));

    // SetSpeed is acknowledged through protocol reply.
    assert_eq!(bridge.set_speed(2, 1).unwrap(), CommandOutcome::Queued);
    assert!(wait_until(|| {
        let status = bridge.status();
        status.speed_numerator == 2 && status.speed_denominator == 1
    }));

    // Play runs frames; wait for a Running frame beyond tick 3.
    assert_eq!(bridge.play().unwrap(), CommandOutcome::Queued);
    assert!(wait_until(|| bridge.status().state == SimState::Running));
    let mut running_frame = None;
    assert!(wait_until(|| {
        while let Some(delivery) = bridge.poll_frame() {
            if delivery.frame.tick > 3 && delivery.frame.summary.state == SimState::Running {
                running_frame = Some(delivery.frame);
                return true;
            }
        }
        false
    }));
    let frame = running_frame.expect("running frame");
    frame.validate().unwrap();
    assert_eq!(frame.summary.speed_numerator, 2);
    assert_eq!(frame.summary.speed_denominator, 1);
    assert!(frame.tick > 3);

    // Pause stops frame production: no new frame/tick while paused.
    assert_eq!(bridge.pause().unwrap(), CommandOutcome::Queued);
    assert!(wait_until(|| bridge.status().state == SimState::Paused));
    // Drain anything that landed during the pause transition.
    while bridge.poll_frame().is_some() {}
    let paused_tick = bridge.status().tick;
    let paused_published = bridge.status().frames_published;
    thread::sleep(Duration::from_millis(120));
    assert!(bridge.poll_frame().is_none());
    assert_eq!(bridge.status().tick, paused_tick);
    assert_eq!(bridge.status().frames_published, paused_published);

    // Keyframe while paused produces a fresh Full frame at the same tick.
    assert_eq!(bridge.request_keyframe().unwrap(), CommandOutcome::Queued);
    let mut keyframe = None;
    assert!(wait_until(|| {
        if let Some(delivery) = bridge.poll_frame() {
            keyframe = Some(delivery);
            true
        } else {
            false
        }
    }));
    let keyframe = keyframe.expect("keyframe delivery");
    assert_eq!(keyframe.frame.tick, paused_tick);
    assert_eq!(keyframe.frame.frame_kind, FrameKindV1::Full);
    assert_eq!(keyframe.frame.summary.state, SimState::Paused);
    assert!(keyframe.frame.frame_id > 2);
    assert!(wait_until(|| !bridge.status().pending.any()));

    // Invalid command reports a typed error without changing state.
    let error = bridge.step(0).unwrap_err();
    assert_eq!(error.code, SimErrorCode::InvalidPayload);
    assert_eq!(bridge.status().state, SimState::Paused);
    assert_eq!(
        bridge.status().last_error.as_ref().map(|e| e.code),
        Some(SimErrorCode::InvalidPayload)
    );
    let notices = bridge.drain_notices();
    assert!(
            notices
                .iter()
                .any(|notice| matches!(notice, BridgeNotice::CommandError(e) if e.code == SimErrorCode::InvalidPayload))
        );
}

fn wait_query(bridge: &SimBridge, request_id: u128) -> Result<SimReplyResultV1, SimErrorV1> {
    let mut result = None;
    assert!(
        wait_until(|| {
            for reply in bridge.take_query_results() {
                if reply.request_id == request_id {
                    result = Some(reply.result);
                    return true;
                }
            }
            false
        }),
        "query reply {request_id} timed out"
    );
    result.expect("query reply captured")
}

#[test]
fn default_repository_dir_prefers_local_app_data_then_xdg_then_home() {
    use crate::data_dir::DataPlatform;
    let world = vitagene_scheduler::HOST_WORLD_ID.to_hex();
    let local = default_repository_dir_from(
        DataPlatform::Windows,
        Some(std::ffi::OsString::from("C:/Users/test/AppData/Local")),
        Some(std::ffi::OsString::from("C:/xdg")),
        Some(std::ffi::OsString::from("C:/Users/test")),
        PathBuf::from("C:/temp"),
        false,
    )
    .unwrap();
    assert_eq!(
        local,
        PathBuf::from("C:/Users/test/AppData/Local")
            .join("Vitagene")
            .join("worlds")
            .join(&world)
    );
    let xdg = default_repository_dir_from(
        DataPlatform::Linux,
        None,
        Some(std::ffi::OsString::from("C:/xdg")),
        Some(std::ffi::OsString::from("C:/home/test")),
        PathBuf::from("C:/temp"),
        false,
    )
    .unwrap();
    assert_eq!(
        xdg,
        PathBuf::from("C:/xdg")
            .join("vitagene")
            .join("worlds")
            .join(&world)
    );
    let home = default_repository_dir_from(
        DataPlatform::Linux,
        None,
        None,
        Some(std::ffi::OsString::from("C:/home/test")),
        PathBuf::from("C:/temp"),
        false,
    )
    .unwrap();
    assert_eq!(
        home,
        PathBuf::from("C:/home/test")
            .join(".local")
            .join("share")
            .join("vitagene")
            .join("worlds")
            .join(&world)
    );
    let missing = default_repository_dir_from(
        DataPlatform::Linux,
        None,
        None,
        None,
        PathBuf::from("C:/temp"),
        false,
    );
    assert!(missing.is_err(), "no silent temp fallback in release");
    let temp = default_repository_dir_from(
        DataPlatform::Linux,
        None,
        None,
        None,
        PathBuf::from("C:/temp"),
        true,
    )
    .unwrap();
    assert_eq!(
        temp,
        PathBuf::from("C:/temp")
            .join("vitagene")
            .join("worlds")
            .join(&world)
    );
}

#[test]
fn scheduler_backend_connects_and_exposes_real_host_metadata() {
    let backend = SchedulerBackend::connect().expect("real scheduler host starts");
    assert_eq!(backend.label(), SCHEDULER_SOURCE_LABEL);
    assert_ne!(backend.label(), "SYNTHETIC DEMO");
    assert_eq!(backend.world_id, vitagene_scheduler::HOST_WORLD_ID);
    assert_eq!(backend.branch_id, vitagene_scheduler::HOST_BRANCH_ID);
    assert_eq!(backend.world_epoch, vitagene_scheduler::HOST_WORLD_EPOCH);
    assert_eq!(backend.poll_rate_hz(30), 120);
    assert_eq!(backend.poll_rate_hz(1), 4);
    assert_eq!(DemoFrameBackend::new(1).poll_rate_hz(30), 30);
}

#[test]
fn field_overlay_follows_ticks_while_generic_and_range_queries_stay_exact() {
    let bridge = SimBridge::spawn(
        Box::new(SchedulerBackend::connect().unwrap()),
        BridgeConfig::default(),
    );
    assert!(wait_until(|| bridge.poll_frame().is_some()));
    let initial = bridge.status();
    let old = SnapshotRefV1 {
        world_epoch: initial.world_epoch.unwrap(),
        branch_id: initial.branch_id.unwrap(),
        tick: initial.tick,
        revision: initial.revision,
        snapshot_token: None,
    };
    bridge.step(2).unwrap();
    assert!(wait_until(|| bridge.status().tick == old.tick + 2));
    let current = bridge.status();
    let range = FieldTileRangeV1 {
        field_id: 0,
        layer: 0,
        min_chunk_x: 0,
        min_chunk_y: 0,
        max_chunk_x: 0,
        max_chunk_y: 0,
    };
    let exact = [
        bridge
            .v2_query_field_range(old.clone(), range, 1, None)
            .unwrap(),
        bridge
            .v2_query_field(old.clone(), 0, 0, 0, 0, 0, 0, 1, None)
            .unwrap(),
        bridge
            .v2_query(SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
                snapshot: old.clone(),
                range,
                page: PageRequestV1 {
                    limit: 1,
                    cursor: None,
                },
            })))
            .unwrap(),
        bridge
            .v2_query(SimV2QueryPayloadV1::GetPhenotypeTable(Box::new(
                GetPhenotypeTableQueryV1 {
                    snapshot: old.clone(),
                },
            )))
            .unwrap(),
    ];
    let overlay = bridge
        .v2_query_field_overlay(old.clone(), range, 1, None)
        .unwrap();
    let phenotype = bridge.v2_query_phenotype_table(old).unwrap();
    let mut replies = BTreeMap::new();
    assert!(wait_until(|| {
        for reply in bridge.take_v2_results() {
            replies.insert(reply.request_id, reply.result);
        }
        replies.len() == exact.len() + 2
    }));
    for id in exact {
        assert!(
            replies[&id]
                .as_ref()
                .unwrap_err()
                .is_core(SimErrorCode::StaleSnapshot)
        );
    }
    let V2BridgeResult::FieldTiles(tiles) = replies[&overlay].as_ref().unwrap() else {
        panic!("expected field tiles")
    };
    assert_eq!(tiles.snapshot.tick, current.tick);
    assert_eq!(tiles.snapshot.revision, current.revision);
    assert_eq!(tiles.tiles.len(), 1);
    let V2BridgeResult::PhenotypeTable(table) = replies[&phenotype].as_ref().unwrap() else {
        panic!("expected phenotype table")
    };
    assert_eq!(table.snapshot, tiles.snapshot);
}

#[test]
fn bridge_drives_real_scheduler_pause_step_and_get_cell_queries() {
    let dir = TestDir::new("pause-step");
    let bridge = SimBridge::spawn_scheduler_with_config(BridgeConfig {
        frame_rate_hz: 30,
        command_queue_capacity: 16,
        repository_path: Some(dir.path.clone()),
    })
    .expect("scheduler bridge spawns");
    assert!(bridge.status().checkpoint_support.is_available());
    assert_eq!(bridge.source_label(), SCHEDULER_SOURCE_LABEL);

    // Initial Full frame emitted on subscription.
    let mut initial = None;
    assert!(wait_until(|| {
        if let Some(delivery) = bridge.poll_frame() {
            initial = Some(delivery);
            true
        } else {
            false
        }
    }));
    let initial = initial.expect("initial real frame");
    assert!(initial.gap.is_none());
    let frame = initial.frame;
    frame.validate().unwrap();
    assert_eq!(frame.frame_id, 1);
    assert_eq!(frame.tick, 0);
    assert_eq!(frame.revision, 0);
    assert_eq!(frame.summary.state, SimState::Paused);
    assert_eq!(
        frame.summary.cell_count,
        vitagene_scheduler::SimConfig::default().initial_cells
    );
    assert_eq!(frame.world_id, vitagene_scheduler::HOST_WORLD_ID);
    assert_eq!(frame.branch_id, vitagene_scheduler::HOST_BRANCH_ID);
    assert_eq!(frame.world_epoch, vitagene_scheduler::HOST_WORLD_EPOCH);
    assert!(wait_until(|| bridge.status().subscription.is_some()));
    assert_eq!(bridge.status().state, SimState::Paused);
    assert_eq!(
        (
            bridge.status().speed_numerator,
            bridge.status().speed_denominator
        ),
        (1, 1)
    );

    // Step(3) runs exactly three real ticks and delivers a Paused frame.
    assert_eq!(bridge.step(3).unwrap(), CommandOutcome::Queued);
    let mut stepped = None;
    assert!(wait_until(|| {
        while let Some(delivery) = bridge.poll_frame() {
            if delivery.frame.tick == 3 {
                stepped = Some(delivery);
                return true;
            }
        }
        let status = bridge.status();
        status.state == SimState::Paused
            && status.tick == 3
            && status.pending == PendingFlags::default()
    }));
    let stepped = stepped.expect("step-3 frame");
    assert!(stepped.gap.is_none());
    stepped.frame.validate().unwrap();
    assert_eq!(stepped.frame.tick, 3);
    assert_eq!(stepped.frame.revision, 3);
    assert_eq!(stepped.frame.summary.state, SimState::Paused);
    assert_eq!(bridge.status().state, SimState::Paused);

    // GetCell / GetCells / GetCapabilities queries over the bridge.
    let snapshot = SnapshotRefV1 {
        world_epoch: stepped.frame.world_epoch,
        branch_id: stepped.frame.branch_id,
        tick: stepped.frame.tick,
        revision: stepped.frame.revision,
        snapshot_token: None,
    };
    let request_id = bridge.get_cell(snapshot.clone(), 1).unwrap();
    let reply = wait_query(&bridge, request_id);
    let SimReplyResultV1::Cell(details) = reply.expect("GetCell succeeds") else {
        panic!("expected CellDetails");
    };
    details.validate().unwrap();
    assert_eq!(details.snapshot, snapshot);
    assert_eq!(details.cell_id, 1);
    assert_eq!(details.genome.isa_version, 1);
    assert_eq!(details.age_ticks, 3);
    assert_eq!(details.birth_depth, 0);
    assert_eq!(details.integrity_q16_16, 65_536);
    assert!(details.energy_q16_16 > 0);

    let request_id = bridge
        .query(SimQueryV1::GetCells(GetCellsQueryV1 {
            snapshot: snapshot.clone(),
            bounds: None,
            page: vitagene_protocol::sim::PageRequestV1 {
                limit: 3,
                cursor: None,
            },
        }))
        .unwrap();
    let reply = wait_query(&bridge, request_id).expect("GetCells succeeds");
    let SimReplyResultV1::Cells(page) = reply else {
        panic!("expected CellPageResult");
    };
    page.validate().unwrap();
    assert_eq!(page.cells.len(), 3);
    assert_eq!(
        page.cells
            .iter()
            .map(|cell| cell.cell_id)
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert!(page.next_cursor.is_some());

    let request_id = bridge.query(SimQueryV1::GetCapabilities).unwrap();
    let reply = wait_query(&bridge, request_id).expect("GetCapabilities succeeds");
    let SimReplyResultV1::Capabilities(capabilities) = reply else {
        panic!("expected Capabilities");
    };
    capabilities.validate().unwrap();
    assert!(!capabilities.supports_delta_frames);
    assert!(!capabilities.supports_intra_instruction_step);

    // Stale snapshot and missing cell return typed protocol errors.
    let mut stale = snapshot.clone();
    stale.tick -= 1;
    let request_id = bridge.get_cell(stale, 1).unwrap();
    let error = wait_query(&bridge, request_id).expect_err("stale snapshot rejected");
    assert_eq!(error.code, SimErrorCode::StaleSnapshot);
    let request_id = bridge.get_cell(snapshot.clone(), 999_999).unwrap();
    let error = wait_query(&bridge, request_id).expect_err("missing cell rejected");
    assert_eq!(error.code, SimErrorCode::NotFound);

    // Play streams real Running frames; SetSpeed is acknowledged; Pause stops.
    assert_eq!(bridge.set_speed(2, 1).unwrap(), CommandOutcome::Queued);
    assert!(wait_until(|| {
        let status = bridge.status();
        status.speed_numerator == 2 && status.speed_denominator == 1
    }));
    assert_eq!(bridge.play().unwrap(), CommandOutcome::Queued);
    assert!(wait_until(|| bridge.status().state == SimState::Running));
    let mut running_frame = None;
    assert!(wait_until(|| {
        while let Some(delivery) = bridge.poll_frame() {
            if delivery.frame.tick > 3 && delivery.frame.summary.state == SimState::Running {
                running_frame = Some(delivery.frame);
                return true;
            }
        }
        false
    }));
    let frame = running_frame.expect("running real frame");
    frame.validate().unwrap();
    assert!(frame.tick > 3);
    assert_eq!(frame.summary.speed_numerator, 2);
    assert_eq!(frame.summary.speed_denominator, 1);
    assert!(frame.summary.cell_count >= 8);

    assert_eq!(bridge.pause().unwrap(), CommandOutcome::Queued);
    assert!(wait_until(|| {
        let status = bridge.status();
        status.state == SimState::Paused && status.pending == PendingFlags::default()
    }));
    while bridge.poll_frame().is_some() {}
    let paused_tick = bridge.status().tick;
    let paused_published = bridge.status().frames_published;
    thread::sleep(Duration::from_millis(120));
    assert!(bridge.poll_frame().is_none());
    assert_eq!(bridge.status().tick, paused_tick);
    assert_eq!(bridge.status().frames_published, paused_published);

    // Keyframe while paused works against the real host.
    assert_eq!(bridge.request_keyframe().unwrap(), CommandOutcome::Queued);
    let mut keyframe = None;
    assert!(wait_until(|| {
        if let Some(delivery) = bridge.poll_frame() {
            keyframe = Some(delivery);
            return true;
        }
        false
    }));
    let keyframe = keyframe.expect("paused keyframe");
    keyframe.frame.validate().unwrap();
    assert_eq!(keyframe.frame.tick, paused_tick);
    assert_eq!(keyframe.frame.frame_kind, FrameKindV1::Full);
    assert_eq!(keyframe.frame.summary.state, SimState::Paused);

    let started = Instant::now();
    drop(bridge);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "bridge drop must not hang"
    );
}

use super::*;
use vitagene_protocol::sim::{
    BreakpointSpecV1, DisassembleGenomeQueryV1, GetCellQueryV1, GetCellsQueryV1, GetGenomeQueryV1,
    GetTraceQueryV1, GetWorldSummaryQueryV1, PageRequestV1, RemoveBreakpointCommandV1,
    SetBreakpointCommandV1, StepCommandV1, SubscribeFramesCommandV1, SubscribeTraceCommandV1,
    TraceFilterV1, UnsubscribeTraceCommandV1,
};

const SESSION: u128 = 0x1234_5678;

// Wait for an actual completed tick so a slow test runner cannot cancel
// the request before the scheduler has even accepted it.
pub(super) fn wait_for_first_step_tick(host: &SimHost) {
    let deadline = Instant::now() + Duration::from_secs(5);
    for id in 1u128.. {
        let probe = SimRequestV1::query(
            id,
            0x5052_4f42,
            HOST_WORLD_ID,
            HOST_BRANCH_ID,
            HOST_WORLD_EPOCH,
            0,
            SimQueryV1::GetCapabilities,
        );
        if host.request(probe).expect("progress probe").revision > 0 {
            return;
        }
        assert!(Instant::now() < deadline, "step never advanced");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn small_config() -> SimConfig {
    SimConfig {
        initial_cells: 4,
        max_cells: 32,
        seed: 42,
        ..SimConfig::default()
    }
}

fn new_host(config: SimConfig, asm: &str) -> SimHost {
    let sim = Simulation::from_asm(config, asm).expect("simulation builds");
    SimHost::spawn(sim).expect("host spawns")
}

fn command(
    request_id: u128,
    world_id: WorldId,
    branch_id: BranchId,
    world_epoch: u64,
    revision: u64,
    command: SimCommandV1,
) -> SimRequestV1 {
    SimRequestV1::command(
        request_id,
        SESSION,
        world_id,
        branch_id,
        world_epoch,
        revision,
        command,
    )
}

fn query(
    request_id: u128,
    world_id: WorldId,
    branch_id: BranchId,
    world_epoch: u64,
    revision: u64,
    query: SimQueryV1,
) -> SimRequestV1 {
    SimRequestV1::query(
        request_id,
        SESSION,
        world_id,
        branch_id,
        world_epoch,
        revision,
        query,
    )
}

#[allow(clippy::too_many_arguments)]
fn subscribe(
    host: &SimHost,
    world_id: WorldId,
    branch_id: BranchId,
    epoch: u64,
    revision: u64,
    request_id: u128,
    max_rate_hz: u16,
) -> FrameSubscriptionV1 {
    let reply = host
        .request(command(
            request_id,
            world_id,
            branch_id,
            epoch,
            revision,
            SimCommandV1::SubscribeFrames(SubscribeFramesCommandV1 {
                max_rate_hz,
                frame_kind: FrameKindV1::Full,
            }),
        ))
        .expect("subscribe reply");
    assert_eq!(reply.status, SimStatus::Applied, "{reply:?}");
    match reply.body {
        SimReplyBodyV1::Result(SimReplyResultV1::FrameSubscription(subscription)) => subscription,
        other => panic!("unexpected subscribe reply body: {other:?}"),
    }
}

fn result_of(reply: SimReplyV1) -> SimReplyResultV1 {
    match reply.body {
        SimReplyBodyV1::Result(result) => result,
        other => panic!(
            "expected Result body, got {other:?} (status {:?})",
            reply.status
        ),
    }
}

fn error_of(reply: SimReplyV1) -> SimErrorV1 {
    match reply.body {
        SimReplyBodyV1::Error(error) => error,
        other => panic!("expected Error body, got {other:?}"),
    }
}

fn snapshot_of(frame: &SimFrameV1) -> SnapshotRefV1 {
    SnapshotRefV1 {
        world_epoch: frame.world_epoch,
        branch_id: frame.branch_id,
        tick: frame.tick,
        revision: frame.revision,
        snapshot_token: None,
    }
}

fn step(
    host: &SimHost,
    world_id: WorldId,
    branch_id: BranchId,
    epoch: u64,
    revision: u64,
    request_id: u128,
    count: u32,
) -> (SimReplyV1, StepResultV1) {
    let reply = host
        .request(command(
            request_id,
            world_id,
            branch_id,
            epoch,
            revision,
            SimCommandV1::Step(StepCommandV1 { count }),
        ))
        .expect("step reply");
    let Some(SimReplyResultV1::Step(result)) = (match &reply.body {
        SimReplyBodyV1::Result(result) => Some(result),
        _ => None,
    }) else {
        panic!("unexpected step reply: {reply:?}");
    };
    let result = *result;
    (reply, result)
}

#[test]
fn host_command_state_transitions_and_typed_errors() {
    let host = new_host(small_config(), G0_PHOTOTROPH_ASM);
    let world = host.world_id();
    let branch = host.branch_id();
    let epoch = host.world_epoch();

    let subscription = subscribe(&host, world, branch, epoch, 0, 1, 30);
    assert_eq!(subscription.frame_kind, FrameKindV1::Full);
    let frame = host.take_latest_frame().expect("initial frame");
    frame.validate().unwrap();
    assert_eq!(frame.frame_id, 1);
    assert_eq!(frame.tick, 0);
    assert_eq!(frame.revision, 0);
    assert_eq!(frame.summary.state, SimState::Paused);
    assert_eq!(frame.summary.cell_count, 4);
    assert_eq!(frame.world_id, world);
    assert_eq!(frame.branch_id, branch);
    assert_eq!(frame.world_epoch, epoch);
    assert_eq!(frame.summary.speed_numerator, 1);
    assert_eq!(frame.summary.speed_denominator, 1);

    // Step(3) runs exactly three base ticks and publishes one Paused frame.
    let (step_reply, step_result) = step(&host, world, branch, epoch, 0, 2, 3);
    assert_eq!(step_reply.status, SimStatus::Completed);
    assert_eq!(step_result.requested_count, 3);
    assert_eq!(step_result.completed_count, 3);
    assert_eq!(step_result.stop_reason, StepStopReasonV1::Completed);
    assert_eq!(step_result.tick, 3);
    assert_eq!(step_result.state, SimState::Paused);
    let stepped_frame = host.take_latest_frame().expect("step frame");
    stepped_frame.validate().unwrap();
    assert_eq!(stepped_frame.tick, 3);
    assert_eq!(stepped_frame.revision, 3);
    assert_eq!(stepped_frame.summary.state, SimState::Paused);
    assert!(stepped_frame.frame_id > frame.frame_id);

    // Play -> Running, second Play is a Completed no-op.
    let play = host
        .request(command(3, world, branch, epoch, 3, SimCommandV1::Play))
        .unwrap();
    assert_eq!(play.status, SimStatus::Applied);
    match play.body {
        SimReplyBodyV1::Result(SimReplyResultV1::Control(control)) => {
            assert_eq!(control.state, SimState::Running);
            assert!(control.tick >= 3);
        }
        other => panic!("unexpected Play reply: {other:?}"),
    }
    let play_again = host
        .request(command(4, world, branch, epoch, 3, SimCommandV1::Play))
        .unwrap();
    assert_eq!(play_again.status, SimStatus::Completed);
    match play_again.body {
        SimReplyBodyV1::Result(SimReplyResultV1::Control(control)) => {
            assert_eq!(control.state, SimState::Running);
        }
        other => panic!("unexpected Play no-op reply: {other:?}"),
    }

    // Step while Running is rejected with InvalidState.
    let step_while_running = host
        .request(command(
            5,
            world,
            branch,
            epoch,
            3,
            SimCommandV1::Step(StepCommandV1 { count: 1 }),
        ))
        .unwrap();
    assert_eq!(step_while_running.status, SimStatus::Rejected);
    assert_eq!(
        error_of(step_while_running).code,
        SimErrorCode::InvalidState
    );

    // SetSpeed while Running changes only the real-time pacing fraction.
    let speed = host
        .request(command(
            6,
            world,
            branch,
            epoch,
            3,
            SimCommandV1::SetSpeed(SetSpeedCommandV1 {
                numerator: 2,
                denominator: 1,
            }),
        ))
        .unwrap();
    assert_eq!(speed.status, SimStatus::Applied);
    match speed.body {
        SimReplyBodyV1::Result(SimReplyResultV1::Speed(result)) => {
            assert_eq!((result.numerator, result.denominator), (2, 1));
        }
        other => panic!("unexpected SetSpeed reply: {other:?}"),
    }

    // Pause returns to Paused and reports the committed tick.
    let pause = host
        .request(command(7, world, branch, epoch, 3, SimCommandV1::Pause))
        .unwrap();
    assert_eq!(pause.status, SimStatus::Applied);
    let (paused_tick, paused_state) = match pause.body {
        SimReplyBodyV1::Result(SimReplyResultV1::Control(control)) => (control.tick, control.state),
        other => panic!("unexpected Pause reply: {other:?}"),
    };
    assert_eq!(paused_state, SimState::Paused);
    let mut paused_frame = None;
    while let Some(candidate) = host.take_latest_frame() {
        candidate.validate().unwrap();
        paused_frame = Some(candidate);
    }
    let paused_frame = paused_frame.expect("pause frame");
    assert_eq!(paused_frame.summary.state, SimState::Paused);
    assert_eq!(paused_frame.tick, paused_tick);
    assert_eq!(paused_frame.revision, paused_tick);

    // Pause while Paused is a Completed no-op.
    let pause_noop = host
        .request(command(
            8,
            world,
            branch,
            epoch,
            paused_tick,
            SimCommandV1::Pause,
        ))
        .unwrap();
    assert_eq!(pause_noop.status, SimStatus::Completed);

    // CancelStep is only valid while Stepping.
    let cancel = host
        .request(command(
            9,
            world,
            branch,
            epoch,
            paused_tick,
            SimCommandV1::CancelStep,
        ))
        .unwrap();
    assert_eq!(cancel.status, SimStatus::Rejected);
    assert_eq!(error_of(cancel).code, SimErrorCode::InvalidState);

    // Unsupported v1 commands return typed Rejected errors.
    let save = host
        .request(command(
            10,
            world,
            branch,
            epoch,
            paused_tick,
            SimCommandV1::Save(vitagene_protocol::sim::SaveCommandV1 {
                reason: vitagene_protocol::CheckpointReason::Manual,
                label: None,
                pin: false,
            }),
        ))
        .unwrap();
    assert_eq!(save.status, SimStatus::Rejected);
    assert_eq!(error_of(save).code, SimErrorCode::InvalidState);

    let restore = host
        .request(command(
            11,
            world,
            branch,
            epoch,
            paused_tick,
            SimCommandV1::Restore(vitagene_protocol::sim::RestoreCommandV1 {
                checkpoint_id: vitagene_protocol::CheckpointId::from_bytes([0u8; 32]),
            }),
        ))
        .unwrap();
    assert_eq!(restore.status, SimStatus::Rejected);
    assert_eq!(error_of(restore).code, SimErrorCode::CheckpointUnavailable);

    // Invalid payload: Step(0).
    let bad_step = host
        .request(command(
            12,
            world,
            branch,
            epoch,
            paused_tick,
            SimCommandV1::Step(StepCommandV1 { count: 0 }),
        ))
        .unwrap();
    assert_eq!(bad_step.status, SimStatus::Rejected);
    assert_eq!(error_of(bad_step).code, SimErrorCode::InvalidPayload);

    // Envelope binding precedence: unknown world, stale epoch, expected mismatches.
    let wrong_world = host
        .request(command(
            13,
            WorldId::from_u128(99),
            branch,
            epoch,
            paused_tick,
            SimCommandV1::Pause,
        ))
        .unwrap();
    assert_eq!(wrong_world.status, SimStatus::Rejected);
    assert_eq!(error_of(wrong_world).code, SimErrorCode::NotFound);

    let stale_epoch = host
        .request(command(
            14,
            world,
            branch,
            epoch + 1,
            paused_tick,
            SimCommandV1::Pause,
        ))
        .unwrap();
    assert_eq!(stale_epoch.status, SimStatus::Rejected);
    assert_eq!(error_of(stale_epoch).code, SimErrorCode::StaleEpoch);

    let mut revision_conflict = command(15, world, branch, epoch, paused_tick, SimCommandV1::Pause);
    revision_conflict.expected_revision = Some(paused_tick + 100);
    let reply = host.request(revision_conflict).unwrap();
    assert_eq!(reply.status, SimStatus::Rejected);
    assert_eq!(error_of(reply).code, SimErrorCode::RevisionConflict);

    let mut tick_conflict = command(16, world, branch, epoch, paused_tick, SimCommandV1::Pause);
    tick_conflict.expected_tick = Some(paused_tick + 100);
    let reply = host.request(tick_conflict).unwrap();
    assert_eq!(reply.status, SimStatus::Rejected);
    assert_eq!(error_of(reply).code, SimErrorCode::StaleSnapshot);

    // Unsupported protocol version is rejected before idempotency.
    let mut bad_version = command(17, world, branch, epoch, paused_tick, SimCommandV1::Pause);
    bad_version.protocol_major = 9;
    let reply = host.request(bad_version).unwrap();
    assert_eq!(reply.status, SimStatus::Rejected);
    assert_eq!(error_of(reply).code, SimErrorCode::UnsupportedVersion);

    // Request idempotency: same request_id + identical request replays the
    // cached reply without re-executing; a different request conflicts.
    let step_one = command(
        100,
        world,
        branch,
        epoch,
        paused_tick,
        SimCommandV1::Step(StepCommandV1 { count: 1 }),
    );
    let first = host.request(step_one.clone()).unwrap();
    let first_result = result_of(first.clone());
    let second = host.request(step_one).unwrap();
    assert_eq!(first, second);
    let SimReplyResultV1::Step(result) = first_result else {
        panic!("expected Step result");
    };
    assert_eq!(result.tick, paused_tick + 1);

    let conflict = host
        .request(command(
            100,
            world,
            branch,
            epoch,
            paused_tick,
            SimCommandV1::Step(StepCommandV1 { count: 2 }),
        ))
        .unwrap();
    assert_eq!(conflict.status, SimStatus::Rejected);
    assert_eq!(error_of(conflict).code, SimErrorCode::RequestIdConflict);

    // Event stream carries StateChanged observations with monotonic sequence.
    let events = host.drain_events();
    assert!(!events.is_empty());
    assert!(
        events
            .windows(2)
            .all(|pair| pair[0].sequence < pair[1].sequence)
    );
    assert!(events.iter().any(|event| matches!(
        event.payload,
        SimEventPayloadV1::StateChanged(StateChangedEventV1 {
            state: SimState::Running,
            ..
        })
    )));

    let started = Instant::now();
    drop(host);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "host shutdown should not hang"
    );
}

#[test]
fn host_queries_match_simulation_state_and_validate_snapshots() {
    let host = new_host(small_config(), G0_PHOTOTROPH_ASM);
    let world = host.world_id();
    let branch = host.branch_id();
    let epoch = host.world_epoch();
    subscribe(&host, world, branch, epoch, 0, 1, 30);
    let initial = host.take_latest_frame().expect("initial frame");
    assert_eq!(initial.tick, 0);

    // Advance to tick 12 with G0 cells alive.
    let (_, step_result) = step(&host, world, branch, epoch, 0, 2, 12);
    assert_eq!(step_result.tick, 12);
    let frame = host.take_latest_frame().expect("step frame");
    frame.validate().unwrap();
    assert_eq!(frame.tick, 12);
    assert_eq!(frame.revision, 12);
    let snapshot = snapshot_of(&frame);
    let revision = frame.revision;

    // GetCapabilities is accurate for this host.
    let capabilities = result_of(
        host.request(query(
            10,
            world,
            branch,
            epoch,
            revision,
            SimQueryV1::GetCapabilities,
        ))
        .unwrap(),
    );
    let SimReplyResultV1::Capabilities(capabilities) = capabilities else {
        panic!("expected Capabilities");
    };
    capabilities.validate().unwrap();
    assert_eq!(capabilities.protocol_major, 1);
    assert_eq!(capabilities.protocol_minor, 0);
    assert_eq!(capabilities.max_step_count, 1_000_000);
    assert_eq!(capabilities.max_frame_cells, 131_072);
    assert!(!capabilities.supports_delta_frames);
    assert!(!capabilities.supports_intra_instruction_step);
    assert!(capabilities.supports_breakpoints);
    assert!(capabilities.supports_trace);

    // GetWorldSummary matches the committed frame/simulation.
    let summary = result_of(
        host.request(query(
            11,
            world,
            branch,
            epoch,
            revision,
            SimQueryV1::GetWorldSummary(GetWorldSummaryQueryV1 {
                snapshot: snapshot.clone(),
            }),
        ))
        .unwrap(),
    );
    let SimReplyResultV1::WorldSummary(summary) = summary else {
        panic!("expected WorldSummary");
    };
    assert_eq!(summary.snapshot, snapshot);
    assert_eq!(summary.world_id, world);
    assert_eq!(summary.state, SimState::Paused);
    assert_eq!(summary.cell_count, 4);
    assert_eq!(summary.bond_count, 0);
    assert_eq!(summary.genome_count, 1);
    assert_eq!(summary.max_birth_depth, 0);
    assert_eq!(summary.median_birth_depth_q16_16, Some(0));

    // GetCell(1) matches both the frame cell and CellDetailsV1 semantics.
    let cell_reply = result_of(
        host.request(query(
            12,
            world,
            branch,
            epoch,
            revision,
            SimQueryV1::GetCell(GetCellQueryV1 {
                snapshot: snapshot.clone(),
                cell_id: 1,
            }),
        ))
        .unwrap(),
    );
    let SimReplyResultV1::Cell(details) = cell_reply else {
        panic!("expected Cell details");
    };
    details.validate().unwrap();
    assert_eq!(details.snapshot, snapshot);
    assert_eq!(details.cell_id, 1);
    assert_eq!(details.genome.isa_version, 1);
    assert_eq!(details.orientation_q16_16, 0);
    let g0_phenotype = vitagene_genome::assemble(G0_PHOTOTROPH_ASM)
        .expect("reference G0 assembles")
        .phenotype();
    assert_eq!(
        details.phenotype_q16_16,
        vitagene_genome::q0_16_to_q16(g0_phenotype.wall_thickness)
    );
    assert_eq!(details.age_ticks, 12);
    assert_eq!(details.birth_depth, 0);
    assert!(details.bond_ids.is_empty());
    assert!(details.energy_q16_16 > 0);
    assert_eq!(details.integrity_q16_16, 65_536);
    let frame_cell = frame
        .cells
        .iter()
        .find(|cell| cell.cell_id == 1)
        .expect("frame cell 1");
    assert_eq!(details.x_q16_16, frame_cell.x_q16_16);
    assert_eq!(details.y_q16_16, frame_cell.y_q16_16);
    assert_eq!(details.radius_q16_16, frame_cell.radius_q16_16);
    assert_eq!(details.energy_q16_16, frame_cell.energy_q16_16);

    // GetGenome returns canonical bytes matching the cell genome digest.
    let genome = result_of(
        host.request(query(
            13,
            world,
            branch,
            epoch,
            revision,
            SimQueryV1::GetGenome(GetGenomeQueryV1 {
                genome: details.genome.clone(),
            }),
        ))
        .unwrap(),
    );
    let SimReplyResultV1::Genome(genome) = genome else {
        panic!("expected Genome result");
    };
    genome.validate().unwrap();
    assert_eq!(genome.genome, details.genome);
    let expected_digest =
        ProtocolGenomeV1::compute_genome_hash(genome.genome.isa_version, &genome.genome_bytes);
    assert_eq!(genome.genome.digest, expected_digest);
    assert!(Genome::decode(&genome.genome_bytes).is_ok());

    // DisassembleGenome yields strictly sorted instruction lines matching words.
    let disassembly = result_of(
        host.request(query(
            14,
            world,
            branch,
            epoch,
            revision,
            SimQueryV1::DisassembleGenome(DisassembleGenomeQueryV1 {
                genome: details.genome.clone(),
            }),
        ))
        .unwrap(),
    );
    let SimReplyResultV1::Disassembly(disassembly) = disassembly else {
        panic!("expected Disassembly result");
    };
    disassembly.validate().unwrap();
    assert_eq!(disassembly.genome, details.genome);
    assert!(!disassembly.instructions.is_empty());
    assert!(
        disassembly
            .instructions
            .windows(2)
            .all(|pair| pair[0].address < pair[1].address)
    );
    assert!(
        disassembly
            .instructions
            .iter()
            .all(|instruction| !instruction.mnemonic.is_empty())
    );

    // GetCells pagination + bounds filter + cursor snapshot binding.
    let page_one = result_of(
        host.request(query(
            15,
            world,
            branch,
            epoch,
            revision,
            SimQueryV1::GetCells(GetCellsQueryV1 {
                snapshot: snapshot.clone(),
                bounds: None,
                page: PageRequestV1 {
                    limit: 3,
                    cursor: None,
                },
            }),
        ))
        .unwrap(),
    );
    let SimReplyResultV1::Cells(page_one) = page_one else {
        panic!("expected Cells page");
    };
    page_one.validate().unwrap();
    assert_eq!(page_one.cells.len(), 3);
    assert_eq!(
        page_one
            .cells
            .iter()
            .map(|cell| cell.cell_id)
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert_eq!(page_one.cells[0].genome, details.genome);
    let cursor = page_one.next_cursor.expect("second page cursor");
    let page_two = result_of(
        host.request(query(
            16,
            world,
            branch,
            epoch,
            revision,
            SimQueryV1::GetCells(GetCellsQueryV1 {
                snapshot: snapshot.clone(),
                bounds: None,
                page: PageRequestV1 {
                    limit: 3,
                    cursor: Some(cursor.clone()),
                },
            }),
        ))
        .unwrap(),
    );
    let SimReplyResultV1::Cells(page_two) = page_two else {
        panic!("expected second Cells page");
    };
    assert_eq!(
        page_two
            .cells
            .iter()
            .map(|cell| cell.cell_id)
            .collect::<Vec<_>>(),
        vec![4]
    );
    assert!(page_two.next_cursor.is_none());

    let bounds = CellBoundsV1 {
        min_x_q16_16: details.x_q16_16,
        min_y_q16_16: details.y_q16_16,
        max_x_q16_16: details.x_q16_16,
        max_y_q16_16: details.y_q16_16,
    };
    let bounded = result_of(
        host.request(query(
            17,
            world,
            branch,
            epoch,
            revision,
            SimQueryV1::GetCells(GetCellsQueryV1 {
                snapshot: snapshot.clone(),
                bounds: Some(bounds),
                page: PageRequestV1::default(),
            }),
        ))
        .unwrap(),
    );
    let SimReplyResultV1::Cells(bounded) = bounded else {
        panic!("expected bounded Cells page");
    };
    assert_eq!(bounded.cells.len(), 1);
    assert_eq!(bounded.cells[0].cell_id, 1);

    // Missing entity and stale snapshot/cursor are typed errors.
    let missing_cell = host
        .request(query(
            18,
            world,
            branch,
            epoch,
            revision,
            SimQueryV1::GetCell(GetCellQueryV1 {
                snapshot: snapshot.clone(),
                cell_id: 999_999,
            }),
        ))
        .unwrap();
    assert_eq!(missing_cell.status, SimStatus::Rejected);
    assert_eq!(error_of(missing_cell).code, SimErrorCode::NotFound);

    let mut stale_snapshot = snapshot.clone();
    stale_snapshot.tick -= 1;
    let stale = host
        .request(query(
            19,
            world,
            branch,
            epoch,
            revision,
            SimQueryV1::GetWorldSummary(GetWorldSummaryQueryV1 {
                snapshot: stale_snapshot,
            }),
        ))
        .unwrap();
    assert_eq!(stale.status, SimStatus::Rejected);
    assert_eq!(error_of(stale).code, SimErrorCode::StaleSnapshot);

    let mut token_snapshot = snapshot.clone();
    token_snapshot.snapshot_token = Some(vec![1, 2, 3]);
    let stale = host
        .request(query(
            20,
            world,
            branch,
            epoch,
            revision,
            SimQueryV1::GetWorldSummary(GetWorldSummaryQueryV1 {
                snapshot: token_snapshot,
            }),
        ))
        .unwrap();
    assert_eq!(stale.status, SimStatus::Rejected);
    assert_eq!(error_of(stale).code, SimErrorCode::StaleSnapshot);

    // Step one tick: old cursor/snapshot are stale against the new state.
    let (_, next) = step(&host, world, branch, epoch, revision, 21, 1);
    assert_eq!(next.tick, 13);
    let frame = host.take_latest_frame().expect("tick 13 frame");
    let new_snapshot = snapshot_of(&frame);
    let stale_page = host
        .request(query(
            22,
            world,
            branch,
            epoch,
            frame.revision,
            SimQueryV1::GetCells(GetCellsQueryV1 {
                snapshot: new_snapshot,
                bounds: None,
                page: PageRequestV1 {
                    limit: 3,
                    cursor: Some(cursor),
                },
            }),
        ))
        .unwrap();
    assert_eq!(stale_page.status, SimStatus::Rejected);
    assert_eq!(error_of(stale_page).code, SimErrorCode::StaleSnapshot);

    // Unsupported v1 queries fail with typed errors.
    let trace = host
        .request(query(
            23,
            world,
            branch,
            epoch,
            frame.revision,
            SimQueryV1::GetTrace(vitagene_protocol::sim::GetTraceQueryV1 {
                subscription_id: SubscriptionId(1),
                page: PageRequestV1::default(),
            }),
        ))
        .unwrap();
    assert_eq!(trace.status, SimStatus::Rejected);
    assert_eq!(error_of(trace).code, SimErrorCode::NotFound);

    // Inspect the host frame after the first G0 division.
    let host2 = new_host(small_config(), G0_PHOTOTROPH_ASM);
    subscribe(&host2, world, branch, epoch, 0, 1, 30);
    let _ = host2.take_latest_frame();
    let (_, grown) = step(&host2, world, branch, epoch, 0, 2, 140);
    assert_eq!(grown.tick, 140);
    let grown_frame = host2.take_latest_frame().expect("tick 140 frame");
    grown_frame.validate().unwrap();
    assert_eq!(grown_frame.tick, 140);
    assert!(grown_frame.summary.cell_count > 4);
    assert_eq!(
        grown_frame.summary.cell_count as usize,
        grown_frame.cells.len()
    );
    assert!(
        grown_frame
            .cells
            .windows(2)
            .all(|pair| pair[0].cell_id < pair[1].cell_id)
    );
    assert_eq!(grown_frame.summary.max_birth_depth, 1);
    let grown_snapshot = snapshot_of(&grown_frame);
    let summary = result_of(
        host2
            .request(query(
                30,
                world,
                branch,
                epoch,
                grown_frame.revision,
                SimQueryV1::GetWorldSummary(GetWorldSummaryQueryV1 {
                    snapshot: grown_snapshot,
                }),
            ))
            .unwrap(),
    );
    let SimReplyResultV1::WorldSummary(summary) = summary else {
        panic!("expected WorldSummary");
    };
    assert_eq!(
        summary.cell_count as usize,
        grown_frame.summary.cell_count as usize
    );
    assert!(summary.median_birth_depth_q16_16.is_some());
    drop(host);
    drop(host2);
}

#[test]
fn host_step_is_exact_deterministic_and_cancellable() {
    let world = HOST_WORLD_ID;
    let branch = HOST_BRANCH_ID;
    let epoch = HOST_WORLD_EPOCH;

    let host_a = new_host(small_config(), G0_PHOTOTROPH_ASM);
    let host_b = new_host(small_config(), G0_PHOTOTROPH_ASM);
    subscribe(&host_a, world, branch, epoch, 0, 1, 30);
    subscribe(&host_b, world, branch, epoch, 0, 1, 30);
    let _ = host_a.take_latest_frame();
    let _ = host_b.take_latest_frame();

    let (reply_a, result_a) = step(&host_a, world, branch, epoch, 0, 2, 37);
    let (reply_b, result_b) = step(&host_b, world, branch, epoch, 0, 2, 37);
    assert_eq!(reply_a.status, SimStatus::Completed);
    assert_eq!(reply_b.status, SimStatus::Completed);
    assert_eq!(result_a, result_b);
    assert_eq!(result_a.tick, 37);
    assert_eq!(result_a.completed_count, 37);
    let frame_a = host_a.take_latest_frame().expect("frame a");
    let frame_b = host_b.take_latest_frame().expect("frame b");
    frame_a.validate().unwrap();
    assert_eq!(frame_a, frame_b);
    assert_eq!(frame_a.tick, 37);
    assert_eq!(frame_a.revision, 37);

    let (_, result_a2) = step(&host_a, world, branch, epoch, 37, 3, 13);
    let (_, result_b2) = step(&host_b, world, branch, epoch, 37, 3, 13);
    assert_eq!(result_a2, result_b2);
    assert_eq!(result_a2.tick, 50);

    // CancelStep stops a long Step at a completed tick boundary.
    let idle_asm = "GENE Idle\n    HALT\nEND\n";
    let host = new_host(
        SimConfig {
            initial_cells: 1,
            max_cells: 4,
            seed: 7,
            ..SimConfig::default()
        },
        idle_asm,
    );
    subscribe(&host, world, branch, epoch, 0, 1, 30);
    let _ = host.take_latest_frame();
    let step_request = command(
        10,
        world,
        branch,
        epoch,
        0,
        SimCommandV1::Step(StepCommandV1 { count: 1_000_000 }),
    );
    let cancel_request = command(11, world, branch, epoch, 0, SimCommandV1::CancelStep);
    let (step_reply, cancel_reply) = std::thread::scope(|scope| {
        let step_handle = scope.spawn(|| host.request(step_request).expect("step reply"));
        wait_for_first_step_tick(&host);
        let cancel_reply = host.request(cancel_request).expect("cancel reply");
        (step_handle.join().expect("step thread"), cancel_reply)
    });
    assert_eq!(cancel_reply.status, SimStatus::Applied);
    let cancel_control = match cancel_reply.body {
        SimReplyBodyV1::Result(SimReplyResultV1::Control(control)) => control,
        other => panic!("unexpected CancelStep reply: {other:?}"),
    };
    assert_eq!(cancel_control.state, SimState::Paused);
    assert_eq!(step_reply.status, SimStatus::Cancelled);
    let SimReplyResultV1::Step(cancelled) = result_of(step_reply) else {
        panic!("expected Step result");
    };
    assert_eq!(cancelled.stop_reason, StepStopReasonV1::Cancelled);
    assert_eq!(cancelled.requested_count, 1_000_000);
    assert!(cancelled.completed_count < cancelled.requested_count);
    assert_eq!(cancelled.state, SimState::Paused);
    assert_eq!(cancelled.tick, u64::from(cancelled.completed_count));
    assert_eq!(cancel_control.tick, cancelled.tick);
    let frame = host.take_latest_frame().expect("cancel frame");
    frame.validate().unwrap();
    assert_eq!(frame.summary.state, SimState::Paused);
    assert_eq!(frame.tick, cancelled.tick);
    assert_eq!(frame.revision, cancelled.tick);

    // The host remains usable after cancellation.
    let (_, after) = step(&host, world, branch, epoch, cancelled.tick, 12, 2);
    assert_eq!(after.tick, cancelled.tick + 2);
    drop(host_a);
    drop(host_b);
    drop(host);
}

fn frame_test_core() -> HostCore {
    HostCore::new(
        Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap(),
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
        None,
        1,
        HostLimits::default(),
    )
}

#[test]
fn host_periodic_frames_never_catch_up_elapsed_deadlines() {
    let mut core = frame_test_core();
    core.state = SimState::Running;
    let before = core.sim.state_hash();
    let ns = Duration::from_nanos(1);
    for rate in [1, 30, vitagene_protocol::sim::SIM_MAX_FRAME_RATE_HZ] {
        core.subscription = Some(FrameSubscriptionV1 {
            subscription_id: SubscriptionId(1),
            frame_kind: FrameKindV1::Full,
            max_rate_hz: rate,
        });
        let period = core.frame_period().unwrap();
        assert!(period * u32::from(rate) >= Duration::from_secs(1));
        assert!((period - ns) * u32::from(rate) < Duration::from_secs(1));
        let mut deadline = Some(Instant::now());
        for delay in [Duration::ZERO, period / 2, period, period * 2, period * 10] {
            let now = deadline.unwrap() + delay;
            let expected_id = core.next_frame_id;
            core.publish_due_frame(&mut deadline, now);
            assert_eq!(deadline, Some(now + period));
            // A busy worker may re-enter immediately. It may not overwrite
            // this frame or consume another ID before the next full period.
            core.publish_due_frame(&mut deadline, now);
            core.publish_due_frame(&mut deadline, now + period - ns);
            let (frame, stats) = core.shared.take_frame();
            assert_eq!(frame.unwrap().frame_id, expected_id);
            assert_eq!(stats, FramePublicationStats::default());
            assert_eq!(core.next_frame_id, expected_id + 1);
        }
    }
    let now = Instant::now();
    let mut deadline = Some(now);
    core.subscription = None;
    core.publish_due_frame(&mut deadline, now);
    assert_eq!(deadline, None);
    assert!(core.shared.take_frame().0.is_none());
    assert_eq!(core.sim.state_hash(), before);
}

#[test]
fn host_frame_stats_count_overwrites_before_the_bridge_takes_a_frame() {
    let host = new_host(small_config(), G0_PHOTOTROPH_ASM);
    let world = host.world_id();
    let branch = host.branch_id();
    let epoch = host.world_epoch();
    subscribe(&host, world, branch, epoch, 0, 1, 30);
    // Leave the initial frame unread while two explicit steps complete.
    step(&host, world, branch, epoch, 0, 2, 1);
    step(&host, world, branch, epoch, 1, 3, 1);
    let (frame, stats) = host.take_latest_frame_with_stats();
    let frame = frame.unwrap();
    assert_eq!((frame.frame_id, frame.tick), (3, 2));
    assert_eq!((stats.overwritten, stats.failed), (2, 0));
    assert_eq!(host.take_latest_frame_with_stats(), (None, stats));
    step(&host, world, branch, epoch, 2, 4, 1);
    assert_eq!(host.take_latest_frame().unwrap().frame_id, 4);
    assert_eq!(host.take_latest_frame_with_stats(), (None, stats));
}

#[test]
fn host_frame_stats_count_build_and_header_failures_without_replacing_the_slot() {
    let mut core = frame_test_core();
    let before = core.sim.state_hash();
    // Inject an invalid ID at the builder and a zero speed at final validation.
    core.next_frame_id = 0;
    core.publish_frame(SimState::Paused);
    let (frame, stats) = core.shared.take_frame();
    assert!(frame.is_none());
    assert_eq!((stats.overwritten, stats.failed), (0, 1));
    core.publish_frame(SimState::Paused);
    core.speed_numerator = 0;
    core.publish_frame(SimState::Paused);
    let (frame, stats) = core.shared.take_frame();
    assert_eq!(frame.unwrap().frame_id, 1);
    assert_eq!((stats.overwritten, stats.failed), (0, 2));
    core.speed_numerator = 1;
    core.publish_frame(SimState::Paused);
    let (frame, after) = core.shared.take_frame();
    assert_eq!(frame.unwrap().frame_id, 3);
    assert_eq!(after, stats);
    assert_eq!(core.sim.state_hash(), before);
}

#[test]
fn host_play_publishes_frames_pauses_cleanly_and_stops_fast() {
    let host = new_host(small_config(), G0_PHOTOTROPH_ASM);
    let world = host.world_id();
    let branch = host.branch_id();
    let epoch = host.world_epoch();
    subscribe(&host, world, branch, epoch, 0, 1, 30);
    let _ = host.take_latest_frame();

    // SetSpeed while paused is acknowledged and does not advance ticks.
    let speed = host
        .request(command(
            2,
            world,
            branch,
            epoch,
            0,
            SimCommandV1::SetSpeed(SetSpeedCommandV1 {
                numerator: 2,
                denominator: 1,
            }),
        ))
        .unwrap();
    assert_eq!(speed.status, SimStatus::Applied);

    let play = host
        .request(command(3, world, branch, epoch, 0, SimCommandV1::Play))
        .unwrap();
    assert_eq!(play.status, SimStatus::Applied);

    // Collect ~200 ms of wall-clock frames at the 30 Hz subscription cap.
    let started = Instant::now();
    let mut frames: Vec<SimFrameV1> = Vec::new();
    let mut last_frame_id = 0u64;
    while started.elapsed() < Duration::from_millis(220) {
        if let Some(frame) = host.take_latest_frame() {
            frame.validate().unwrap();
            assert!(frame.frame_id > last_frame_id);
            last_frame_id = frame.frame_id;
            assert_eq!(frame.summary.state, SimState::Running);
            frames.push(frame);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(
        frames.len() >= 3,
        "expected >=3 frames at 30 Hz in 220 ms, got {}",
        frames.len()
    );
    assert!(
        frames
            .windows(2)
            .all(|pair| pair[1].tick >= pair[0].tick && pair[1].frame_id > pair[0].frame_id)
    );
    // 2x speed runs ~120 base ticks per second; frame summaries reflect 2/1.
    let last = frames.last().expect("last running frame");
    assert_eq!(last.summary.speed_numerator, 2);
    assert_eq!(last.summary.speed_denominator, 1);
    assert!(
        last.tick >= 4,
        "expected progress at 2x speed, tick={}",
        last.tick
    );

    let pause = host
        .request(command(
            4,
            world,
            branch,
            epoch,
            last.revision,
            SimCommandV1::Pause,
        ))
        .unwrap();
    assert_eq!(pause.status, SimStatus::Applied);
    let paused_tick = match pause.body {
        SimReplyBodyV1::Result(SimReplyResultV1::Control(control)) => {
            assert_eq!(control.state, SimState::Paused);
            control.tick
        }
        other => panic!("unexpected Pause reply: {other:?}"),
    };
    let paused_frame = {
        let mut latest = None;
        while let Some(frame) = host.take_latest_frame() {
            frame.validate().unwrap();
            latest = Some(frame);
        }
        latest.expect("paused frame")
    };
    assert_eq!(paused_frame.summary.state, SimState::Paused);
    assert_eq!(paused_frame.tick, paused_tick);

    // While paused the host blocks: no frames and no tick progress.
    std::thread::sleep(Duration::from_millis(80));
    assert!(host.take_latest_frame().is_none());
    let snapshot = snapshot_of(&paused_frame);
    let summary = result_of(
        host.request(query(
            5,
            world,
            branch,
            epoch,
            paused_frame.revision,
            SimQueryV1::GetWorldSummary(GetWorldSummaryQueryV1 { snapshot }),
        ))
        .unwrap(),
    );
    let SimReplyResultV1::WorldSummary(summary) = summary else {
        panic!("expected WorldSummary");
    };
    assert_eq!(summary.snapshot.tick, paused_tick);
    assert_eq!(summary.snapshot.revision, paused_frame.revision);
    assert_eq!(summary.state, SimState::Paused);

    // RequestKeyframe while paused publishes a fresh Full frame at the same tick.
    let keyframe = host
        .request(command(
            6,
            world,
            branch,
            epoch,
            paused_frame.revision,
            SimCommandV1::RequestKeyframe(vitagene_protocol::sim::RequestKeyframeCommandV1 {
                subscription_id: SubscriptionId(1),
            }),
        ))
        .unwrap();
    assert_eq!(keyframe.status, SimStatus::Applied);
    let keyframe_frame = host.take_latest_frame().expect("keyframe frame");
    keyframe_frame.validate().unwrap();
    assert_eq!(keyframe_frame.frame_kind, FrameKindV1::Full);
    assert_eq!(keyframe_frame.tick, paused_tick);
    assert_eq!(keyframe_frame.revision, paused_frame.revision);
    assert_eq!(keyframe_frame.summary.state, SimState::Paused);
    assert!(keyframe_frame.frame_id > paused_frame.frame_id);

    let shutdown_started = Instant::now();
    drop(host);
    assert!(
        shutdown_started.elapsed() < Duration::from_secs(1),
        "worker shutdown should not hang"
    );
}

#[allow(clippy::too_many_arguments)]
fn set_breakpoint(
    host: &SimHost,
    world_id: WorldId,
    branch_id: BranchId,
    epoch: u64,
    revision: u64,
    request_id: u128,
    spec: BreakpointSpecV1,
    enabled: bool,
) -> BreakpointId {
    let reply = host
        .request(command(
            request_id,
            world_id,
            branch_id,
            epoch,
            revision,
            SimCommandV1::SetBreakpoint(SetBreakpointCommandV1 { spec, enabled }),
        ))
        .expect("SetBreakpoint reply");
    assert_eq!(reply.status, SimStatus::Applied, "{reply:?}");
    match reply.body {
        SimReplyBodyV1::Result(SimReplyResultV1::Breakpoint(result)) => result.breakpoint_id,
        other => panic!("unexpected SetBreakpoint reply body: {other:?}"),
    }
}

fn remove_breakpoint(
    host: &SimHost,
    world_id: WorldId,
    branch_id: BranchId,
    epoch: u64,
    revision: u64,
    request_id: u128,
    breakpoint_id: BreakpointId,
) -> SimReplyV1 {
    host.request(command(
        request_id,
        world_id,
        branch_id,
        epoch,
        revision,
        SimCommandV1::RemoveBreakpoint(RemoveBreakpointCommandV1 { breakpoint_id }),
    ))
    .expect("RemoveBreakpoint reply")
}

fn all_details_filter(cell_ids: Vec<u64>) -> TraceFilterV1 {
    TraceFilterV1 {
        cell_ids,
        gene_ids: Vec::new(),
        opcode_mask: None,
        only_faults: false,
        include_registers: true,
        include_memory_writes: true,
        include_intents: true,
    }
}
#[allow(clippy::too_many_arguments)]
fn subscribe_trace(
    host: &SimHost,
    world_id: WorldId,
    branch_id: BranchId,
    epoch: u64,
    revision: u64,
    request_id: u128,
    filter: TraceFilterV1,
    capacity: u32,
) -> TraceSubscriptionV1 {
    let reply = host
        .request(command(
            request_id,
            world_id,
            branch_id,
            epoch,
            revision,
            SimCommandV1::SubscribeTrace(SubscribeTraceCommandV1 { filter, capacity }),
        ))
        .expect("subscribe trace reply");
    assert_eq!(reply.status, SimStatus::Applied, "{reply:?}");
    match reply.body {
        SimReplyBodyV1::Result(SimReplyResultV1::TraceSubscription(subscription)) => subscription,
        other => panic!("unexpected SubscribeTrace reply body: {other:?}"),
    }
}

#[allow(clippy::too_many_arguments)]
fn get_trace_page(
    host: &SimHost,
    world_id: WorldId,
    branch_id: BranchId,
    epoch: u64,
    revision: u64,
    request_id: u128,
    subscription_id: SubscriptionId,
    limit: u32,
    cursor: Option<Vec<u8>>,
) -> TracePageV1 {
    let reply = host
        .request(query(
            request_id,
            world_id,
            branch_id,
            epoch,
            revision,
            SimQueryV1::GetTrace(GetTraceQueryV1 {
                subscription_id,
                page: PageRequestV1 { limit, cursor },
            }),
        ))
        .expect("GetTrace reply");
    assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
    match result_of(reply) {
        SimReplyResultV1::TracePage(page) => {
            page.validate().expect("valid trace page");
            page
        }
        other => panic!("unexpected GetTrace result: {other:?}"),
    }
}

#[test]
fn simulation_capture_is_opt_in_and_vm_trace_capacity_stays_zero() {
    let config = SimConfig {
        initial_cells: 1,
        max_cells: 4,
        seed: 42,
        ..SimConfig::default()
    };
    let mut sim = Simulation::from_asm(config, G0_PHOTOTROPH_ASM).expect("sim builds");
    assert_eq!(sim.config().vm.trace_capacity, 0);
    sim.step().unwrap();
    sim.step().unwrap();
    assert!(sim.tick_capture().entries.is_empty());

    let plan = TickCapturePlan {
        instruction_cells: std::iter::once(CellId::new(1)).collect(),
    };
    sim.set_capture_plan(plan);
    sim.step().unwrap(); // tick 3 is not a GeneVM cadence tick
    assert!(sim.tick_capture().entries.is_empty());
    sim.step().unwrap(); // tick 4 runs GeneVM with capture
    assert!(!sim.tick_capture().entries.is_empty());
    assert!(sim.tick_capture().entries.iter().all(|e| e.tick == 4));

    sim.set_capture_plan(TickCapturePlan::default());
    sim.step().unwrap();
    sim.step().unwrap();
    assert!(sim.tick_capture().entries.is_empty());
}

#[test]
fn host_trace_capture_filters_paging_and_unsubscribe() {
    let world = HOST_WORLD_ID;
    let branch = HOST_BRANCH_ID;
    let epoch = HOST_WORLD_EPOCH;
    let host = new_host(small_config(), G0_PHOTOTROPH_ASM);

    let subscription = subscribe_trace(
        &host,
        world,
        branch,
        epoch,
        0,
        1,
        all_details_filter(vec![1]),
        4096,
    );
    assert_eq!(subscription.capacity, 4096);

    // Tick 1 is not a GeneVM cadence tick: completed, but no trace entries.
    let (_, one) = step(&host, world, branch, epoch, 0, 2, 1);
    assert_eq!(one.tick, 1);
    let page = get_trace_page(
        &host,
        world,
        branch,
        epoch,
        1,
        3,
        subscription.subscription_id,
        4096,
        None,
    );
    assert!(page.entries.is_empty());
    assert_eq!(page.capacity, 4096);
    assert_eq!(page.dropped_count, 0);
    assert_eq!(page.world_epoch, epoch);
    assert_eq!(page.branch_id, branch);

    let (_, two) = step(&host, world, branch, epoch, 1, 4, 1);
    assert_eq!(two.tick, 2);
    let page = get_trace_page(
        &host,
        world,
        branch,
        epoch,
        2,
        5,
        subscription.subscription_id,
        4096,
        None,
    );
    assert!(!page.entries.is_empty());
    assert!(
        page.entries
            .windows(2)
            .all(|w| w[0].sequence < w[1].sequence)
    );
    for entry in &page.entries {
        entry.validate().unwrap();
        assert_eq!(entry.tick, 2);
        assert_eq!(entry.cell_id, 1);
        assert!(entry.flags_before <= 7);
        assert!(entry.flags_after <= 7);
        assert!(entry.fuel_before >= entry.fuel_after);
        assert!(
            entry
                .register_deltas
                .windows(2)
                .all(|w| w[0].register_index < w[1].register_index)
        );
        assert!(
            entry
                .memory_deltas
                .windows(2)
                .all(|w| w[0].address < w[1].address)
        );
    }
    assert!(page.next_cursor.is_none());

    // Paging with a bounded cursor returns strictly newer sequences.
    let first_page = get_trace_page(
        &host,
        world,
        branch,
        epoch,
        2,
        6,
        subscription.subscription_id,
        2,
        None,
    );
    assert_eq!(first_page.entries.len(), 2);
    let cursor = first_page.next_cursor.clone().expect("more pages");
    let second_page = get_trace_page(
        &host,
        world,
        branch,
        epoch,
        2,
        7,
        subscription.subscription_id,
        2,
        Some(cursor.clone()),
    );
    assert_eq!(second_page.entries.len(), 2);
    assert!(second_page.entries[0].sequence > first_page.entries[1].sequence);

    let mut bad_cursor = cursor.clone();
    bad_cursor[4] ^= 0xff;
    let stale = host
        .request(query(
            8,
            world,
            branch,
            epoch,
            2,
            SimQueryV1::GetTrace(GetTraceQueryV1 {
                subscription_id: subscription.subscription_id,
                page: PageRequestV1 {
                    limit: 2,
                    cursor: Some(bad_cursor),
                },
            }),
        ))
        .unwrap();
    assert_eq!(stale.status, SimStatus::Rejected);
    assert_eq!(error_of(stale).code, SimErrorCode::StaleSnapshot);
    let invalid = host
        .request(query(
            9,
            world,
            branch,
            epoch,
            2,
            SimQueryV1::GetTrace(GetTraceQueryV1 {
                subscription_id: subscription.subscription_id,
                page: PageRequestV1 {
                    limit: 2,
                    cursor: Some(b"bad".to_vec()),
                },
            }),
        ))
        .unwrap();
    assert_eq!(invalid.status, SimStatus::Rejected);
    assert_eq!(error_of(invalid).code, SimErrorCode::InvalidPayload);
}

#[test]
fn host_trace_ring_overflow_emits_trace_dropped() {
    let world = HOST_WORLD_ID;
    let branch = HOST_BRANCH_ID;
    let epoch = HOST_WORLD_EPOCH;
    let host = new_host(small_config(), G0_PHOTOTROPH_ASM);
    let _ = host.drain_events();
    let subscription = subscribe_trace(
        &host,
        world,
        branch,
        epoch,
        0,
        1,
        all_details_filter(vec![1]),
        2,
    );
    step(&host, world, branch, epoch, 0, 2, 2); // tick 2 executes several instructions
    let page = get_trace_page(
        &host,
        world,
        branch,
        epoch,
        2,
        3,
        subscription.subscription_id,
        256,
        None,
    );
    assert_eq!(page.capacity, 2);
    assert_eq!(page.entries.len(), 2);
    assert!(page.dropped_count > 0);
    assert_eq!(page.entries[0].sequence, page.dropped_count + 1);
    let events = host.drain_events();
    let dropped = events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::TraceDropped(dropped) => Some(*dropped),
            _ => None,
        })
        .expect("TraceDropped event");
    assert_eq!(dropped.subscription_id, subscription.subscription_id);
    assert_eq!(dropped.dropped_count, page.dropped_count);
    assert_eq!(dropped.oldest_available_sequence, page.entries[0].sequence);
}

#[test]
fn host_trace_filters_unsubscribe_and_validation() {
    let world = HOST_WORLD_ID;
    let branch = HOST_BRANCH_ID;
    let epoch = HOST_WORLD_EPOCH;
    let host = new_host(small_config(), G0_PHOTOTROPH_ASM);
    let subscription = subscribe_trace(
        &host,
        world,
        branch,
        epoch,
        0,
        1,
        all_details_filter(vec![1]),
        64,
    );
    let summary_filter = TraceFilterV1 {
        include_registers: false,
        include_memory_writes: false,
        include_intents: false,
        ..all_details_filter(vec![1])
    };
    let summary = subscribe_trace(&host, world, branch, epoch, 0, 2, summary_filter, 64);
    let gene_filter = TraceFilterV1 {
        gene_ids: vec![0],
        ..all_details_filter(vec![1])
    };
    let gene_only = subscribe_trace(&host, world, branch, epoch, 0, 3, gene_filter, 64);
    let fault_filter = TraceFilterV1 {
        only_faults: true,
        ..all_details_filter(vec![1])
    };
    let faults = subscribe_trace(&host, world, branch, epoch, 0, 4, fault_filter, 64);
    let empty = subscribe_trace(
        &host,
        world,
        branch,
        epoch,
        0,
        5,
        all_details_filter(Vec::new()),
        32,
    );

    step(&host, world, branch, epoch, 0, 6, 2); // ticks 1 and 2
    let summary_page = get_trace_page(
        &host,
        world,
        branch,
        epoch,
        2,
        7,
        summary.subscription_id,
        256,
        None,
    );
    assert!(!summary_page.entries.is_empty());
    for entry in &summary_page.entries {
        assert!(entry.register_deltas.is_empty());
        assert!(entry.memory_deltas.is_empty());
        assert!(entry.intent.is_none());
    }
    let gene_page = get_trace_page(
        &host,
        world,
        branch,
        epoch,
        2,
        8,
        gene_only.subscription_id,
        256,
        None,
    );
    assert!(!gene_page.entries.is_empty());
    assert!(gene_page.entries.iter().all(|entry| entry.gene_index == 0));
    let fault_page = get_trace_page(
        &host,
        world,
        branch,
        epoch,
        2,
        9,
        faults.subscription_id,
        256,
        None,
    );
    assert!(fault_page.entries.is_empty());
    let empty_page = get_trace_page(
        &host,
        world,
        branch,
        epoch,
        2,
        10,
        empty.subscription_id,
        256,
        None,
    );
    assert!(empty_page.entries.is_empty());

    let unsub = host
        .request(command(
            11,
            world,
            branch,
            epoch,
            2,
            SimCommandV1::UnsubscribeTrace(UnsubscribeTraceCommandV1 {
                subscription_id: subscription.subscription_id,
            }),
        ))
        .unwrap();
    assert_eq!(unsub.status, SimStatus::Completed);
    assert_eq!(unsub.body, SimReplyBodyV1::Empty);
    unsub.validate().unwrap();
    let after = host
        .request(query(
            12,
            world,
            branch,
            epoch,
            2,
            SimQueryV1::GetTrace(GetTraceQueryV1 {
                subscription_id: subscription.subscription_id,
                page: PageRequestV1::default(),
            }),
        ))
        .unwrap();
    assert_eq!(after.status, SimStatus::Rejected);
    assert_eq!(error_of(after).code, SimErrorCode::NotFound);
    let unknown_unsub = host
        .request(command(
            13,
            world,
            branch,
            epoch,
            2,
            SimCommandV1::UnsubscribeTrace(UnsubscribeTraceCommandV1 {
                subscription_id: SubscriptionId(99_999),
            }),
        ))
        .unwrap();
    assert_eq!(unknown_unsub.status, SimStatus::Rejected);
    assert_eq!(error_of(unknown_unsub).code, SimErrorCode::NotFound);

    for (request_id, capacity, filter) in [
        (30, 0, all_details_filter(vec![1])),
        (31, 262_145, all_details_filter(vec![1])),
        (32, 16, all_details_filter((1..=17).collect())),
        (33, 16, all_details_filter(vec![1, 1])),
    ] {
        let reply = host
            .request(command(
                request_id,
                world,
                branch,
                epoch,
                2,
                SimCommandV1::SubscribeTrace(SubscribeTraceCommandV1 { filter, capacity }),
            ))
            .unwrap();
        assert_eq!(reply.status, SimStatus::Rejected);
        assert_eq!(error_of(reply).code, SimErrorCode::InvalidPayload);
    }
}

#[test]
fn host_breakpoints_stop_only_on_completed_tick_boundaries() {
    let world = HOST_WORLD_ID;
    let branch = HOST_BRANCH_ID;
    let epoch = HOST_WORLD_EPOCH;
    let host = new_host(
        SimConfig {
            initial_cells: 1,
            max_cells: 4,
            seed: 42,
            ..SimConfig::default()
        },
        G0_PHOTOTROPH_ASM,
    );
    subscribe(&host, world, branch, epoch, 0, 1, 30);
    let _ = host.take_latest_frame();
    let _ = host.drain_events();

    let fp = set_breakpoint(
        &host,
        world,
        branch,
        epoch,
        0,
        2,
        BreakpointSpecV1::Ip { cell_id: 1, ip: 0 },
        true,
    );
    let (reply, result) = step(&host, world, branch, epoch, 0, 3, 5);
    reply.validate().unwrap();
    assert_eq!(reply.status, SimStatus::Completed);
    assert_eq!(result.requested_count, 5);
    assert_eq!(result.completed_count, 2);
    assert_eq!(result.stop_reason, StepStopReasonV1::Breakpoint);
    assert_eq!(result.tick, 2);
    assert_eq!(result.state, SimState::Paused);
    let frame = host.take_latest_frame().expect("paused frame at boundary");
    frame.validate().unwrap();
    assert_eq!(frame.tick, 2);
    assert_eq!(frame.revision, 2);
    assert_eq!(frame.summary.state, SimState::Paused);
    assert_eq!(frame.summary.cell_count, 1);
    let events = host.drain_events();
    let hit = events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::BreakpointHit(hit) => Some(*hit),
            _ => None,
        })
        .expect("BreakpointHit event");
    assert_eq!(hit.breakpoint_id, fp);
    assert_eq!(hit.cell_id, 1);
    assert_eq!(hit.gene_index, 0);
    assert_eq!(hit.ip, 0);
    assert_eq!(hit.hit_tick, 2);

    // A disabled breakpoint never stops, and remove returns an empty Completed.
    let disabled = set_breakpoint(
        &host,
        world,
        branch,
        epoch,
        2,
        4,
        BreakpointSpecV1::RegisterChange {
            cell_id: 1,
            register_index: 0,
        },
        false,
    );
    let removed_fp = remove_breakpoint(&host, world, branch, epoch, 2, 5, fp);
    assert_eq!(removed_fp.status, SimStatus::Completed);
    assert_eq!(removed_fp.body, SimReplyBodyV1::Empty);
    removed_fp.validate().unwrap();
    let (_, result) = step(&host, world, branch, epoch, 2, 6, 2);
    assert_eq!(result.stop_reason, StepStopReasonV1::Completed);
    assert_eq!(result.completed_count, 2);
    assert_eq!(result.tick, 4);
    assert_eq!(result.state, SimState::Paused);
    let removed = remove_breakpoint(&host, world, branch, epoch, 4, 7, disabled);
    assert_eq!(removed.status, SimStatus::Completed);
    let unknown = remove_breakpoint(&host, world, branch, epoch, 4, 8, BreakpointId(999));
    assert_eq!(unknown.status, SimStatus::Rejected);
    assert_eq!(error_of(unknown).code, SimErrorCode::NotFound);
}

#[test]
fn host_breakpoint_register_intent_gene_opcode_and_fault() {
    let world = HOST_WORLD_ID;
    let branch = HOST_BRANCH_ID;
    let epoch = HOST_WORLD_EPOCH;

    let g0 = new_host(
        SimConfig {
            initial_cells: 1,
            max_cells: 4,
            seed: 42,
            ..SimConfig::default()
        },
        G0_PHOTOTROPH_ASM,
    );
    let reg_bp = set_breakpoint(
        &g0,
        world,
        branch,
        epoch,
        0,
        1,
        BreakpointSpecV1::RegisterChange {
            cell_id: 1,
            register_index: 0,
        },
        true,
    );
    let (_, result) = step(&g0, world, branch, epoch, 0, 2, 5);
    assert_eq!(result.stop_reason, StepStopReasonV1::Breakpoint);
    assert_eq!(result.tick, 2);
    assert_eq!(result.completed_count, 2);
    let _ = remove_breakpoint(&g0, world, branch, epoch, 2, 3, reg_bp);
    let _ = g0.drain_events();
    let intent_bp = set_breakpoint(
        &g0,
        world,
        branch,
        epoch,
        2,
        4,
        BreakpointSpecV1::IntentFormed { cell_id: 1 },
        true,
    );
    let (_, result) = step(&g0, world, branch, epoch, 2, 5, 5);
    assert_eq!(result.stop_reason, StepStopReasonV1::Breakpoint);
    assert_eq!(result.tick, 4);
    let events = g0.drain_events();
    let hit = events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::BreakpointHit(hit) if hit.breakpoint_id == intent_bp => Some(*hit),
            _ => None,
        })
        .expect("IntentFormed hit");
    assert_eq!(hit.hit_tick, 4);
    assert_eq!(hit.cell_id, 1);

    let idle_asm = "GENE Idle\n    HALT\nEND\n";
    let host = new_host(
        SimConfig {
            initial_cells: 1,
            max_cells: 4,
            seed: 7,
            ..SimConfig::default()
        },
        idle_asm,
    );
    let gene_bp = set_breakpoint(
        &host,
        world,
        branch,
        epoch,
        0,
        1,
        BreakpointSpecV1::GeneEntry {
            cell_id: 1,
            gene_index: 0,
        },
        true,
    );
    let (_, result) = step(&host, world, branch, epoch, 0, 2, 5);
    assert_eq!(result.stop_reason, StepStopReasonV1::Breakpoint);
    assert_eq!(result.tick, 2);
    assert_eq!(result.completed_count, 2);
    let events = host.drain_events();
    let hit = events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::BreakpointHit(hit) if hit.breakpoint_id == gene_bp => Some(*hit),
            _ => None,
        })
        .expect("GeneEntry hit");
    assert_eq!(hit.gene_index, 0);
    assert_eq!(hit.ip, 0);
    let _ = remove_breakpoint(&host, world, branch, epoch, 2, 3, gene_bp);

    let opcode_bp = set_breakpoint(
        &host,
        world,
        branch,
        epoch,
        2,
        4,
        BreakpointSpecV1::Opcode {
            cell_id: 1,
            opcode: vitagene_genome::Opcode::Halt.as_u8(),
        },
        true,
    );
    let (_, result) = step(&host, world, branch, epoch, 2, 5, 5);
    assert_eq!(result.stop_reason, StepStopReasonV1::Breakpoint);
    assert_eq!(result.tick, 4);
    let events = host.drain_events();
    let hit = events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::BreakpointHit(hit) if hit.breakpoint_id == opcode_bp => Some(*hit),
            _ => None,
        })
        .expect("Opcode hit");
    assert_eq!(hit.hit_tick, 4);
    assert_eq!(hit.ip, 0);

    let fault_asm = "GENE Faulty\n    DIV R1, R0, R0\n    HALT\nEND\n";
    let fault_host = new_host(
        SimConfig {
            initial_cells: 1,
            max_cells: 4,
            seed: 9,
            ..SimConfig::default()
        },
        fault_asm,
    );
    let fault_bp = set_breakpoint(
        &fault_host,
        world,
        branch,
        epoch,
        0,
        1,
        BreakpointSpecV1::Fault { cell_id: 1 },
        true,
    );
    let (_, result) = step(&fault_host, world, branch, epoch, 0, 2, 5);
    assert_eq!(result.stop_reason, StepStopReasonV1::Breakpoint);
    assert_eq!(result.tick, 2);
    let events = fault_host.drain_events();
    let hit = events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::BreakpointHit(hit) if hit.breakpoint_id == fault_bp => Some(*hit),
            _ => None,
        })
        .expect("Fault hit");
    assert_eq!(hit.hit_tick, 2);
    assert_eq!(hit.ip, 0);
}

#[test]
fn host_breakpoint_division_or_death_hits_at_boundary() {
    let world = HOST_WORLD_ID;
    let branch = HOST_BRANCH_ID;
    let epoch = HOST_WORLD_EPOCH;
    let divider = new_host(
        SimConfig {
            initial_cells: 1,
            max_cells: 4,
            seed: 42,
            ..SimConfig::default()
        },
        G0_PHOTOTROPH_ASM,
    );
    subscribe(&divider, world, branch, epoch, 0, 1, 30);
    let _ = divider.take_latest_frame();
    let _ = divider.drain_events();
    let div_bp = set_breakpoint(
        &divider,
        world,
        branch,
        epoch,
        0,
        2,
        BreakpointSpecV1::DivisionOrDeath { cell_id: 1 },
        true,
    );
    let (_, result) = step(&divider, world, branch, epoch, 0, 3, 300);
    assert_eq!(result.stop_reason, StepStopReasonV1::Breakpoint);
    assert!(result.tick < 300);
    assert_eq!(result.state, SimState::Paused);
    let frame = divider
        .take_latest_frame()
        .expect("division boundary frame");
    frame.validate().unwrap();
    assert_eq!(frame.tick, result.tick);
    assert_eq!(frame.summary.cell_count, 2);
    let events = divider.drain_events();
    let hit = events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::BreakpointHit(hit) if hit.breakpoint_id == div_bp => Some(*hit),
            _ => None,
        })
        .expect("DivisionOrDeath hit");
    assert_eq!(hit.cell_id, 1);
    assert_eq!(hit.hit_tick, result.tick);
}

#[test]
fn host_running_breakpoint_pauses_at_boundary_and_trace_preserves_determinism() {
    let world = HOST_WORLD_ID;
    let branch = HOST_BRANCH_ID;
    let epoch = HOST_WORLD_EPOCH;

    let runner = new_host(
        SimConfig {
            initial_cells: 1,
            max_cells: 4,
            seed: 42,
            ..SimConfig::default()
        },
        G0_PHOTOTROPH_ASM,
    );
    subscribe(&runner, world, branch, epoch, 0, 1, 30);
    let _ = runner.take_latest_frame();
    let _ = runner.drain_events();
    let _ = set_breakpoint(
        &runner,
        world,
        branch,
        epoch,
        0,
        2,
        BreakpointSpecV1::Ip { cell_id: 1, ip: 0 },
        true,
    );
    let play = runner
        .request(command(3, world, branch, epoch, 0, SimCommandV1::Play))
        .unwrap();
    assert_eq!(play.status, SimStatus::Applied);
    let deadline = Instant::now() + Duration::from_secs(3);
    let paused_frame = loop {
        if let Some(frame) = runner.take_latest_frame()
            && frame.tick >= 2
            && frame.summary.state == SimState::Paused
        {
            break frame;
        }
        assert!(
            Instant::now() < deadline,
            "running breakpoint did not pause"
        );
        std::thread::sleep(Duration::from_millis(2));
    };
    paused_frame.validate().unwrap();
    assert_eq!(paused_frame.tick, 2);
    assert_eq!(paused_frame.summary.state, SimState::Paused);
    let events = runner.drain_events();
    let hit = events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::BreakpointHit(hit) => Some(*hit),
            _ => None,
        })
        .expect("running BreakpointHit");
    assert_eq!(hit.hit_tick, 2);
    assert_eq!(hit.cell_id, 1);
    drop(runner);

    // Capturing trace for every cell uses step_instruction only for those
    // cells and produces the exact same committed frames/state as untraced.
    let host_a = new_host(small_config(), G0_PHOTOTROPH_ASM);
    let host_b = new_host(small_config(), G0_PHOTOTROPH_ASM);
    subscribe(&host_a, world, branch, epoch, 0, 1, 30);
    subscribe(&host_b, world, branch, epoch, 0, 1, 30);
    let _ = host_a.take_latest_frame();
    let _ = host_b.take_latest_frame();
    let sub_b = subscribe_trace(
        &host_b,
        world,
        branch,
        epoch,
        0,
        2,
        all_details_filter(vec![1, 2, 3, 4]),
        8192,
    );
    let (reply_a, result_a) = step(&host_a, world, branch, epoch, 0, 3, 24);
    let (reply_b, result_b) = step(&host_b, world, branch, epoch, 0, 3, 24);
    assert_eq!(reply_a.status, reply_b.status);
    assert_eq!(result_a, result_b);
    let frame_a = host_a.take_latest_frame().expect("frame a");
    let frame_b = host_b.take_latest_frame().expect("frame b");
    frame_a.validate().unwrap();
    assert_eq!(frame_a, frame_b);
    let page = get_trace_page(
        &host_b,
        world,
        branch,
        epoch,
        24,
        4,
        sub_b.subscription_id,
        4096,
        None,
    );
    assert!(!page.entries.is_empty());
    assert!(
        page.entries
            .iter()
            .all(|entry| entry.tick <= 24 && entry.tick % 2 == 0)
    );
    assert!(
        page.entries
            .windows(2)
            .all(|w| w[0].sequence < w[1].sequence)
    );
}

#[test]
fn desktop_living_scenario_is_valid_and_alive_past_ten_seconds() {
    let config = crate::config::desktop_living_config();
    config.validate().expect("desktop living config validates");
    assert_eq!(config.world.width_cells, 256);
    assert_eq!(config.world.height_cells, 256);
    assert_eq!(config.initial_cells, 64);
    assert_eq!(config.max_cells, 1024);
    assert_eq!(
        config.light_cycle,
        Some(crate::LightCycle {
            period_ticks: 600,
            on_ticks: 480,
            on_level_raw: crate::LIGHT_FULL_RAW,
            off_level_raw: 0,
        })
    );
    assert!(config.offspring.mutation_enabled);
    assert_eq!(config.offspring.mutation_rate_ppm, 20_000);

    let mut sim = crate::desktop_living_simulation().expect("living simulation builds");
    assert_eq!(sim.config(), &config);
    // 700 base ticks at 60 Hz == 11.67 s: the startup must still have a live,
    // actively developing population past the user's 10-second observation bar.
    sim.run_ticks(700).expect("700 ticks run");
    let summary = sim.summary();
    assert!(
        summary.live_cells > 0,
        "living world died within 10s: {summary:?}"
    );
    assert!(
        summary.births > 0,
        "living world never divided: {summary:?}"
    );
    assert!(
        sim.counters().mutation_events > 0,
        "living world produced no mutation events: {summary:?}"
    );
}

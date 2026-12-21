//! Roundtrip, golden, registry, validation, strict-versioning and fuzz tests
//! for the Simulation Gateway wire protocol v1.

mod common;

use common::*;
use proptest::prelude::*;
use vitagene_protocol::canonical::{Decoder, Encoder};
use vitagene_protocol::dto::{FieldTileV1, GenomeV1};
use vitagene_protocol::manifest::CheckpointReason;
use vitagene_protocol::sim::*;
use vitagene_protocol::{BranchId, Digest, ProtocolError, WorldId};

const REQUEST_FIXTURE: &[u8] = include_bytes!("fixtures/sim_request_step_v1.bin");
const REPLY_FIXTURE: &[u8] = include_bytes!("fixtures/sim_reply_restore_v1.bin");
const FRAME_FIXTURE: &[u8] = include_bytes!("fixtures/sim_frame_v1.bin");

fn base_command(command: SimCommandV1) -> SimRequestV1 {
    let mut request = SimRequestV1::command(
        FIXTURE_REQUEST_ID,
        FIXTURE_SESSION_ID,
        world_id(),
        branch_id(),
        2,
        7,
        command,
    );
    request.expected_tick = Some(100);
    request.expected_revision = Some(7);
    request
}

fn base_query(query: SimQueryV1) -> SimRequestV1 {
    SimRequestV1::query(
        FIXTURE_REQUEST_ID,
        FIXTURE_SESSION_ID,
        world_id(),
        branch_id(),
        2,
        7,
        query,
    )
}

fn assert_roundtrip_request(request: SimRequestV1) {
    let message = SimMessageV1::from(request.clone());
    let bytes = message.encode().unwrap();
    assert_eq!(SimMessageV1::decode(&bytes).unwrap(), message);
    assert_eq!(message.encode().unwrap(), bytes);
    let body = request.encode().unwrap();
    assert_eq!(&bytes[4..], body.as_slice());
    assert_eq!(SimRequestV1::decode(&body).unwrap(), request);
    assert_eq!(request.encode().unwrap(), body);
}

fn assert_roundtrip_reply(reply: SimReplyV1) {
    let message = SimMessageV1::from(reply.clone());
    let bytes = message.encode().unwrap();
    assert_eq!(SimMessageV1::decode(&bytes).unwrap(), message);
    assert_eq!(message.encode().unwrap(), bytes);
    let body = reply.encode().unwrap();
    assert_eq!(&bytes[4..], body.as_slice());
    assert_eq!(SimReplyV1::decode(&body).unwrap(), reply);
    assert_eq!(reply.encode().unwrap(), body);
}

fn assert_roundtrip_batch(batch: SimEventBatchV1) {
    let message = SimMessageV1::from(batch.clone());
    let bytes = message.encode().unwrap();
    assert_eq!(SimMessageV1::decode(&bytes).unwrap(), message);
    assert_eq!(message.encode().unwrap(), bytes);
    let body = batch.encode().unwrap();
    assert_eq!(&bytes[4..], body.as_slice());
    assert_eq!(SimEventBatchV1::decode(&body).unwrap(), batch);
    assert_eq!(batch.encode().unwrap(), body);
}

fn assert_roundtrip_frame(frame: SimFrameV1) {
    let message = SimMessageV1::from(frame.clone());
    let bytes = message.encode().unwrap();
    assert_eq!(SimMessageV1::decode(&bytes).unwrap(), message);
    assert_eq!(message.encode().unwrap(), bytes);
    let body = frame.encode().unwrap();
    assert_eq!(&bytes[4..], body.as_slice());
    assert_eq!(SimFrameV1::decode(&body).unwrap(), frame);
    assert_eq!(frame.encode().unwrap(), body);
}

fn trace_filter() -> TraceFilterV1 {
    TraceFilterV1 {
        cell_ids: vec![1, 5, 9],
        gene_ids: vec![2, 4],
        opcode_mask: Some(0x0000_00ff_00ff_00ff),
        only_faults: false,
        include_registers: true,
        include_memory_writes: true,
        include_intents: false,
    }
}

fn trace_entry(sequence: u64, tick: u64) -> TraceEntryV1 {
    TraceEntryV1 {
        sequence,
        tick,
        cell_id: 5,
        genome: genome_ref(),
        gene_index: 2,
        ip_before: 0x1000,
        instruction_word: 0x1234_5678,
        flags_before: 0b0000_0001,
        flags_after: 0b0000_0011,
        fuel_before: 120,
        fuel_after: 117,
        energy_before_q16_16: 51_200,
        energy_after_q16_16: 51_199,
        register_deltas: vec![
            TraceRegisterDeltaV1 {
                register_index: 0,
                before_q16_16: 1,
                after_q16_16: 2,
            },
            TraceRegisterDeltaV1 {
                register_index: 3,
                before_q16_16: -5,
                after_q16_16: -4,
            },
        ],
        memory_deltas: vec![
            TraceMemoryDeltaV1 {
                address: 0x100,
                before_raw: 0,
                after_raw: 1,
            },
            TraceMemoryDeltaV1 {
                address: 0x140,
                before_raw: 0xffff_ffff,
                after_raw: 7,
            },
        ],
        intent: Some(4),
        fault: None,
    }
}

fn sample_event(tick: u64, sequence: u64, payload: SimEventPayloadV1) -> SimEventV1 {
    SimEventV1 {
        world_id: world_id(),
        branch_id: branch_id(),
        world_epoch: 2,
        tick,
        sequence,
        payload,
    }
}

fn all_events() -> Vec<SimEventV1> {
    vec![
        sample_event(
            100,
            1,
            SimEventPayloadV1::CellBorn(CellBornEventV1 {
                cell_id: 5,
                parent_cell_id: Some(4),
                genome: genome_ref(),
                birth_depth: 2,
                x_q16_16: 65_536,
                y_q16_16: -65_536,
            }),
        ),
        sample_event(
            101,
            2,
            SimEventPayloadV1::CellDied(CellDiedEventV1 {
                cell_id: 5,
                cause_code: 2,
                age_ticks: 500,
                returned_matter_raw: 1_048_576,
            }),
        ),
        sample_event(
            102,
            3,
            SimEventPayloadV1::BreakpointHit(BreakpointHitEventV1 {
                breakpoint_id: BreakpointId::new(9),
                cell_id: 5,
                gene_index: 2,
                ip: 0x1004,
                hit_tick: 102,
            }),
        ),
        sample_event(
            103,
            4,
            SimEventPayloadV1::CheckpointStarted(CheckpointStartedEventV1 {
                job_id: JobId::new(3),
                capture_tick: 102,
            }),
        ),
        sample_event(
            104,
            5,
            SimEventPayloadV1::CheckpointCompleted(CheckpointCompletedEventV1 {
                job_id: JobId::new(3),
                checkpoint_id: checkpoint_id(0xab),
                captured_tick: 102,
            }),
        ),
        sample_event(
            105,
            6,
            SimEventPayloadV1::CheckpointFailed(CheckpointFailedEventV1 {
                job_id: JobId::new(4),
                error: SimErrorV1 {
                    code: SimErrorCode::PersistenceFailure,
                    retryable: true,
                    detail: "disk full".to_owned(),
                },
            }),
        ),
        sample_event(
            106,
            7,
            SimEventPayloadV1::TraceDropped(TraceDroppedEventV1 {
                subscription_id: SubscriptionId::new(8),
                dropped_count: 12,
                oldest_available_sequence: 88,
            }),
        ),
        sample_event(
            107,
            8,
            SimEventPayloadV1::SimulationError(SimulationErrorEventV1 {
                code: SimErrorCode::Internal,
                recoverable: false,
                detail: "invariant violated".to_owned(),
            }),
        ),
        sample_event(
            108,
            9,
            SimEventPayloadV1::FrameGap(FrameGapEventV1 {
                subscription_id: SubscriptionId::new(7),
                last_frame_id: 10,
                next_available_frame_id: 13,
            }),
        ),
        sample_event(
            109,
            10,
            SimEventPayloadV1::StateChanged(StateChangedEventV1 {
                state: SimState::Paused,
                revision: 7,
            }),
        ),
    ]
}

#[test]
fn golden_sim_fixtures_are_stable_and_roundtrip() {
    assert_eq!(REQUEST_FIXTURE.len(), 112);
    assert_eq!(REPLY_FIXTURE.len(), 156);
    assert_eq!(FRAME_FIXTURE.len(), 256);

    let request = golden_request();
    let request_message = SimMessageV1::from(request.clone());
    assert_eq!(request_message.encode().unwrap(), REQUEST_FIXTURE);
    assert_eq!(
        SimMessageV1::decode(REQUEST_FIXTURE).unwrap(),
        request_message
    );
    assert_eq!(
        SimRequestV1::decode(&REQUEST_FIXTURE[4..]).unwrap(),
        request
    );
    assert_eq!(request.encode().unwrap(), &REQUEST_FIXTURE[4..]);

    let reply = golden_reply();
    let reply_message = SimMessageV1::from(reply.clone());
    assert_eq!(reply_message.encode().unwrap(), REPLY_FIXTURE);
    assert_eq!(SimMessageV1::decode(REPLY_FIXTURE).unwrap(), reply_message);
    assert_eq!(SimReplyV1::decode(&REPLY_FIXTURE[4..]).unwrap(), reply);
    assert_eq!(reply.encode().unwrap(), &REPLY_FIXTURE[4..]);

    let frame = golden_frame();
    let frame_message = SimMessageV1::from(frame.clone());
    assert_eq!(frame_message.encode().unwrap(), FRAME_FIXTURE);
    assert_eq!(SimMessageV1::decode(FRAME_FIXTURE).unwrap(), frame_message);
    assert_eq!(SimFrameV1::decode(&FRAME_FIXTURE[4..]).unwrap(), frame);
    assert_eq!(frame.encode().unwrap(), &FRAME_FIXTURE[4..]);
}

#[test]
fn all_commands_roundtrip_with_envelope_option_variants() {
    let commands = vec![
        SimCommandV1::Play,
        SimCommandV1::Pause,
        SimCommandV1::Step(StepCommandV1 { count: 1 }),
        SimCommandV1::Step(StepCommandV1 { count: 1_000_000 }),
        SimCommandV1::SetSpeed(SetSpeedCommandV1 {
            numerator: 3,
            denominator: 2,
        }),
        SimCommandV1::CancelStep,
        SimCommandV1::Save(SaveCommandV1 {
            reason: CheckpointReason::Manual,
            label: Some("before-experiment".to_owned()),
            pin: true,
        }),
        SimCommandV1::Save(SaveCommandV1 {
            reason: CheckpointReason::Autosave,
            label: None,
            pin: false,
        }),
        SimCommandV1::Restore(RestoreCommandV1 {
            checkpoint_id: checkpoint_id(0x33),
        }),
        SimCommandV1::Fork(ForkCommandV1 {
            checkpoint_id: checkpoint_id(0x44),
            branch_name: "fork-1".to_owned(),
        }),
        SimCommandV1::SubscribeFrames(SubscribeFramesCommandV1 {
            max_rate_hz: 30,
            frame_kind: FrameKindV1::Full,
        }),
        SimCommandV1::RequestKeyframe(RequestKeyframeCommandV1 {
            subscription_id: SubscriptionId::new(7),
        }),
        SimCommandV1::SubscribeTrace(SubscribeTraceCommandV1 {
            filter: trace_filter(),
            capacity: 16_384,
        }),
        SimCommandV1::UnsubscribeTrace(UnsubscribeTraceCommandV1 {
            subscription_id: SubscriptionId::new(7),
        }),
        SimCommandV1::SetBreakpoint(SetBreakpointCommandV1 {
            spec: BreakpointSpecV1::GeneEntry {
                cell_id: 3,
                gene_index: 2,
            },
            enabled: true,
        }),
        SimCommandV1::RemoveBreakpoint(RemoveBreakpointCommandV1 {
            breakpoint_id: BreakpointId::new(9),
        }),
    ];
    for (index, command) in commands.into_iter().enumerate() {
        let mut request = base_command(command);
        match index % 4 {
            0 => {
                request.expected_tick = None;
                request.expected_revision = None;
            }
            1 => {
                request.expected_tick = Some(42);
                request.expected_revision = None;
            }
            2 => {
                request.expected_tick = None;
                request.expected_revision = Some(9);
            }
            _ => {
                request.expected_tick = Some(100);
                request.expected_revision = Some(7);
            }
        }
        assert_roundtrip_request(request);
    }

    let mut extreme = base_command(SimCommandV1::Play);
    extreme.request_id = u128::MAX;
    extreme.session_id = 0;
    extreme.expected_tick = None;
    extreme.expected_revision = None;
    assert_roundtrip_request(extreme);
}

#[test]
fn all_breakpoint_specs_roundtrip() {
    let specs = [
        BreakpointSpecV1::GeneEntry {
            cell_id: 10,
            gene_index: 3,
        },
        BreakpointSpecV1::Ip {
            cell_id: 11,
            ip: 0x2000,
        },
        BreakpointSpecV1::Opcode {
            cell_id: 12,
            opcode: 17,
        },
        BreakpointSpecV1::RegisterChange {
            cell_id: 13,
            register_index: 7,
        },
        BreakpointSpecV1::Fault { cell_id: 14 },
        BreakpointSpecV1::IntentFormed { cell_id: 15 },
        BreakpointSpecV1::DivisionOrDeath { cell_id: 16 },
        BreakpointSpecV1::MemoryWrite {
            cell_id: 17,
            address: 15,
        },
    ];
    for spec in specs {
        assert_roundtrip_request(base_command(SimCommandV1::SetBreakpoint(
            SetBreakpointCommandV1 {
                spec,
                enabled: false,
            },
        )));
    }
}

#[test]
fn all_queries_roundtrip() {
    let mut snapshot_without_token = snapshot_ref();
    snapshot_without_token.snapshot_token = None;
    let queries = vec![
        SimQueryV1::GetWorldSummary(GetWorldSummaryQueryV1 {
            snapshot: snapshot_ref(),
        }),
        SimQueryV1::GetCell(GetCellQueryV1 {
            snapshot: snapshot_ref(),
            cell_id: 12,
        }),
        SimQueryV1::GetCells(GetCellsQueryV1 {
            snapshot: snapshot_ref(),
            bounds: Some(CellBoundsV1 {
                min_x_q16_16: -65_536,
                min_y_q16_16: -131_072,
                max_x_q16_16: 65_536,
                max_y_q16_16: 131_072,
            }),
            page: PageRequestV1 {
                limit: 256,
                cursor: Some(vec![1, 2, 3]),
            },
        }),
        SimQueryV1::GetCells(GetCellsQueryV1 {
            snapshot: snapshot_without_token,
            bounds: None,
            page: PageRequestV1::default(),
        }),
        SimQueryV1::GetGenome(GetGenomeQueryV1 {
            genome: genome_ref(),
        }),
        SimQueryV1::DisassembleGenome(DisassembleGenomeQueryV1 {
            genome: genome_ref(),
        }),
        SimQueryV1::GetCheckpoints(GetCheckpointsQueryV1 {
            branch_id: branch_id(),
            page: PageRequestV1 {
                limit: 10,
                cursor: None,
            },
        }),
        SimQueryV1::GetCheckpoint(GetCheckpointQueryV1 {
            checkpoint_id: checkpoint_id(0x77),
        }),
        SimQueryV1::GetJob(GetJobQueryV1 {
            job_id: JobId::new(5),
        }),
        SimQueryV1::GetCapabilities,
        SimQueryV1::GetTrace(GetTraceQueryV1 {
            subscription_id: SubscriptionId::new(8),
            page: PageRequestV1::default(),
        }),
    ];
    for query in queries {
        assert_roundtrip_request(base_query(query));
    }
}

#[test]
fn all_reply_results_statuses_and_errors_roundtrip() {
    let digest_check = Digest::from_bytes([0x44; 32]);
    assert_eq!(digest(0x44), digest_check);

    let snapshot = snapshot_ref();
    let genome = genome();
    let genome_bytes = genome.genome_bytes.clone();
    let genome_ref = GenomeRefV1::from_genome(&genome);

    let trace_page = TracePageV1 {
        subscription_id: SubscriptionId::new(8),
        world_epoch: 2,
        branch_id: branch_id(),
        capacity: 16_384,
        dropped_count: 5,
        entries: vec![trace_entry(10, 90), trace_entry(11, 91)],
        next_cursor: Some(vec![0xaa, 0xbb]),
    };

    let replies = vec![
        SimReplyV1 {
            request_id: 1,
            message_type: CommandId::Play.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Applied,
            accepted_at_tick: Some(100),
            applied_at_tick: Some(100),
            effective_from_tick: Some(101),
            body: SimReplyBodyV1::Result(SimReplyResultV1::Control(ControlStateV1 {
                state: SimState::Running,
                tick: 100,
                speed_numerator: 1,
                speed_denominator: 1,
            })),
        },
        SimReplyV1 {
            request_id: 2,
            message_type: CommandId::Pause.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Completed,
            accepted_at_tick: None,
            applied_at_tick: None,
            effective_from_tick: None,
            body: SimReplyBodyV1::Result(SimReplyResultV1::Control(ControlStateV1 {
                state: SimState::Paused,
                tick: 100,
                speed_numerator: 3,
                speed_denominator: 2,
            })),
        },
        SimReplyV1 {
            request_id: 3,
            message_type: CommandId::CancelStep.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 8,
            status: SimStatus::Cancelled,
            accepted_at_tick: Some(101),
            applied_at_tick: Some(102),
            effective_from_tick: Some(103),
            body: SimReplyBodyV1::Result(SimReplyResultV1::Control(ControlStateV1 {
                state: SimState::Paused,
                tick: 102,
                speed_numerator: 1,
                speed_denominator: 1,
            })),
        },
        SimReplyV1 {
            request_id: 4,
            message_type: CommandId::Step.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Completed,
            accepted_at_tick: Some(100),
            applied_at_tick: Some(110),
            effective_from_tick: Some(110),
            body: SimReplyBodyV1::Result(SimReplyResultV1::Step(StepResultV1 {
                requested_count: 10,
                completed_count: 10,
                stop_reason: StepStopReasonV1::Completed,
                tick: 110,
                state: SimState::Paused,
            })),
        },
        SimReplyV1 {
            request_id: 5,
            message_type: CommandId::Step.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Completed,
            accepted_at_tick: Some(100),
            applied_at_tick: Some(104),
            effective_from_tick: Some(104),
            body: SimReplyBodyV1::Result(SimReplyResultV1::Step(StepResultV1 {
                requested_count: 10,
                completed_count: 4,
                stop_reason: StepStopReasonV1::Breakpoint,
                tick: 104,
                state: SimState::Paused,
            })),
        },
        SimReplyV1 {
            request_id: 6,
            message_type: CommandId::SetSpeed.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Applied,
            accepted_at_tick: Some(100),
            applied_at_tick: Some(100),
            effective_from_tick: Some(100),
            body: SimReplyBodyV1::Result(SimReplyResultV1::Speed(SpeedResultV1 {
                numerator: 2,
                denominator: 1,
            })),
        },
        SimReplyV1 {
            request_id: 7,
            message_type: CommandId::Save.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Accepted,
            accepted_at_tick: Some(100),
            applied_at_tick: None,
            effective_from_tick: None,
            body: SimReplyBodyV1::Result(SimReplyResultV1::Job(JobStatusV1 {
                job_id: JobId::new(9),
                state: JobStateV1::Queued,
                capture_tick: Some(100),
                checkpoint_id: None,
                error: None,
            })),
        },
        SimReplyV1 {
            request_id: 8,
            message_type: QueryId::GetJob.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Completed,
            accepted_at_tick: None,
            applied_at_tick: None,
            effective_from_tick: None,
            body: SimReplyBodyV1::Result(SimReplyResultV1::Job(JobStatusV1 {
                job_id: JobId::new(9),
                state: JobStateV1::Committed,
                capture_tick: Some(100),
                checkpoint_id: Some(checkpoint_id(0xab)),
                error: None,
            })),
        },
        SimReplyV1 {
            request_id: 9,
            message_type: QueryId::GetJob.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Completed,
            accepted_at_tick: None,
            applied_at_tick: None,
            effective_from_tick: None,
            body: SimReplyBodyV1::Result(SimReplyResultV1::Job(JobStatusV1 {
                job_id: JobId::new(10),
                state: JobStateV1::Failed,
                capture_tick: Some(100),
                checkpoint_id: None,
                error: Some(SimErrorV1 {
                    code: SimErrorCode::PersistenceFailure,
                    retryable: true,
                    detail: "disk full".to_owned(),
                }),
            })),
        },
        SimReplyV1 {
            request_id: 10,
            message_type: QueryId::GetJob.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Completed,
            accepted_at_tick: None,
            applied_at_tick: None,
            effective_from_tick: None,
            body: SimReplyBodyV1::Result(SimReplyResultV1::Job(JobStatusV1 {
                job_id: JobId::new(11),
                state: JobStateV1::Writing,
                capture_tick: Some(100),
                checkpoint_id: None,
                error: None,
            })),
        },
        SimReplyV1 {
            request_id: 11,
            message_type: CommandId::Restore.as_u16(),
            world_epoch: 3,
            branch_id: branch_id(),
            revision: 8,
            status: SimStatus::Completed,
            accepted_at_tick: Some(98),
            applied_at_tick: Some(99),
            effective_from_tick: Some(100),
            body: SimReplyBodyV1::Result(SimReplyResultV1::Restore(RestoreResultV1 {
                checkpoint_id: checkpoint_id(0xa5),
                branch_id: branch_id(),
                world_epoch: 3,
                tick: 100,
                revision: 8,
            })),
        },
        SimReplyV1 {
            request_id: 12,
            message_type: CommandId::Fork.as_u16(),
            world_epoch: 3,
            branch_id: branch_id(),
            revision: 8,
            status: SimStatus::Completed,
            accepted_at_tick: Some(100),
            applied_at_tick: Some(101),
            effective_from_tick: Some(101),
            body: SimReplyBodyV1::Result(SimReplyResultV1::Fork(ForkResultV1 {
                checkpoint_id: checkpoint_id(0x44),
                branch_id: branch_id(),
                world_epoch: 3,
                tick: 100,
                revision: 8,
            })),
        },
        SimReplyV1 {
            request_id: 13,
            message_type: CommandId::SubscribeFrames.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Applied,
            accepted_at_tick: Some(100),
            applied_at_tick: Some(100),
            effective_from_tick: None,
            body: SimReplyBodyV1::Result(SimReplyResultV1::FrameSubscription(
                FrameSubscriptionV1 {
                    subscription_id: SubscriptionId::new(1),
                    frame_kind: FrameKindV1::Full,
                    max_rate_hz: 30,
                },
            )),
        },
        SimReplyV1 {
            request_id: 14,
            message_type: CommandId::RequestKeyframe.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Accepted,
            accepted_at_tick: Some(100),
            applied_at_tick: None,
            effective_from_tick: None,
            body: SimReplyBodyV1::Result(SimReplyResultV1::Keyframe(KeyframeResultV1 {
                subscription_id: SubscriptionId::new(1),
            })),
        },
        SimReplyV1 {
            request_id: 15,
            message_type: CommandId::SubscribeTrace.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Applied,
            accepted_at_tick: Some(100),
            applied_at_tick: Some(100),
            effective_from_tick: Some(100),
            body: SimReplyBodyV1::Result(SimReplyResultV1::TraceSubscription(
                TraceSubscriptionV1 {
                    subscription_id: SubscriptionId::new(8),
                    capacity: 16_384,
                },
            )),
        },
        SimReplyV1 {
            request_id: 16,
            message_type: CommandId::UnsubscribeTrace.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Completed,
            accepted_at_tick: None,
            applied_at_tick: Some(100),
            effective_from_tick: Some(100),
            body: SimReplyBodyV1::Empty,
        },
        SimReplyV1 {
            request_id: 17,
            message_type: CommandId::SetBreakpoint.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Applied,
            accepted_at_tick: Some(100),
            applied_at_tick: Some(100),
            effective_from_tick: Some(100),
            body: SimReplyBodyV1::Result(SimReplyResultV1::Breakpoint(BreakpointResultV1 {
                breakpoint_id: BreakpointId::new(9),
            })),
        },
        SimReplyV1 {
            request_id: 18,
            message_type: CommandId::RemoveBreakpoint.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Completed,
            accepted_at_tick: None,
            applied_at_tick: Some(100),
            effective_from_tick: Some(100),
            body: SimReplyBodyV1::Empty,
        },
        SimReplyV1 {
            request_id: 19,
            message_type: QueryId::GetWorldSummary.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Completed,
            accepted_at_tick: Some(100),
            applied_at_tick: Some(100),
            effective_from_tick: None,
            body: SimReplyBodyV1::Result(SimReplyResultV1::WorldSummary(WorldSummaryV1 {
                snapshot: snapshot.clone(),
                world_id: world_id(),
                state: SimState::Paused,
                cell_count: 2,
                bond_count: 1,
                genome_count: 1,
                median_birth_depth_q16_16: Some(3 * 65_536),
                max_birth_depth: 5,
            })),
        },
        SimReplyV1 {
            request_id: 20,
            message_type: QueryId::GetCell.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Completed,
            accepted_at_tick: Some(100),
            applied_at_tick: Some(100),
            effective_from_tick: None,
            body: SimReplyBodyV1::Result(SimReplyResultV1::Cell(CellDetailsV1 {
                snapshot: snapshot.clone(),
                cell_id: 1,
                genome: genome_ref.clone(),
                x_q16_16: 65_536,
                y_q16_16: -65_536,
                vx_q16_16: 256,
                vy_q16_16: -256,
                orientation_q16_16: 16_384,
                radius_q16_16: 32_768,
                energy_q16_16: 51_200,
                integrity_q16_16: 65_536,
                phenotype_q16_16: 12_345,
                age_ticks: 500,
                birth_depth: 2,
                bond_ids: vec![5, 6],
            })),
        },
        SimReplyV1 {
            request_id: 21,
            message_type: QueryId::GetCells.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Completed,
            accepted_at_tick: Some(100),
            applied_at_tick: Some(100),
            effective_from_tick: None,
            body: SimReplyBodyV1::Result(SimReplyResultV1::Cells(CellPageResultV1 {
                snapshot: snapshot.clone(),
                cells: vec![
                    CellSummaryV1 {
                        cell_id: 1,
                        genome: genome_ref.clone(),
                        x_q16_16: 65_536,
                        y_q16_16: -65_536,
                        radius_q16_16: 32_768,
                        energy_q16_16: 51_200,
                        kind: 1,
                        visual_flags: 3,
                        birth_depth: 2,
                    },
                    CellSummaryV1 {
                        cell_id: 2,
                        genome: genome_ref.clone(),
                        x_q16_16: 131_072,
                        y_q16_16: 65_536,
                        radius_q16_16: 24_576,
                        energy_q16_16: 40_960,
                        kind: 1,
                        visual_flags: 1,
                        birth_depth: 3,
                    },
                ],
                next_cursor: Some(vec![0x09, 0x09]),
            })),
        },
        SimReplyV1 {
            request_id: 22,
            message_type: QueryId::GetGenome.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Completed,
            accepted_at_tick: None,
            applied_at_tick: None,
            effective_from_tick: None,
            body: SimReplyBodyV1::Result(SimReplyResultV1::Genome(GenomeResultV1 {
                genome: genome_ref.clone(),
                genome_bytes,
            })),
        },
        SimReplyV1 {
            request_id: 23,
            message_type: QueryId::DisassembleGenome.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Completed,
            accepted_at_tick: None,
            applied_at_tick: None,
            effective_from_tick: None,
            body: SimReplyBodyV1::Result(SimReplyResultV1::Disassembly(DisassemblyResultV1 {
                genome: genome_ref.clone(),
                instructions: vec![
                    DisassemblyInstructionV1 {
                        address: 0,
                        raw_word: 0x0102_0304,
                        mnemonic: "MOV".to_owned(),
                        operands: "r0, 1".to_owned(),
                    },
                    DisassemblyInstructionV1 {
                        address: 4,
                        raw_word: 0x0506_0708,
                        mnemonic: "HALT".to_owned(),
                        operands: String::new(),
                    },
                ],
            })),
        },
        SimReplyV1 {
            request_id: 24,
            message_type: QueryId::GetCheckpoints.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Completed,
            accepted_at_tick: None,
            applied_at_tick: None,
            effective_from_tick: None,
            body: SimReplyBodyV1::Result(SimReplyResultV1::Checkpoints(CheckpointListV1 {
                branch_id: branch_id(),
                checkpoints: vec![checkpoint_summary(0x66, 50), checkpoint_summary(0x55, 100)],
                next_cursor: Some(vec![1, 2, 3, 4]),
            })),
        },
        SimReplyV1 {
            request_id: 25,
            message_type: QueryId::GetCheckpoint.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Completed,
            accepted_at_tick: None,
            applied_at_tick: None,
            effective_from_tick: None,
            body: SimReplyBodyV1::Result(SimReplyResultV1::Checkpoint(Box::new(
                checkpoint_summary(0x55, 100),
            ))),
        },
        SimReplyV1 {
            request_id: 26,
            message_type: QueryId::GetCapabilities.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Completed,
            accepted_at_tick: None,
            applied_at_tick: None,
            effective_from_tick: None,
            body: SimReplyBodyV1::Result(SimReplyResultV1::Capabilities(CapabilitiesV1::v1())),
        },
        SimReplyV1 {
            request_id: 27,
            message_type: QueryId::GetTrace.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Completed,
            accepted_at_tick: None,
            applied_at_tick: None,
            effective_from_tick: None,
            body: SimReplyBodyV1::Result(SimReplyResultV1::TracePage(trace_page)),
        },
        SimReplyV1 {
            request_id: 30,
            message_type: QueryId::GetJob.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::InProgress,
            accepted_at_tick: None,
            applied_at_tick: None,
            effective_from_tick: None,
            body: SimReplyBodyV1::Result(SimReplyResultV1::Job(JobStatusV1 {
                job_id: JobId::new(11),
                state: JobStateV1::Writing,
                capture_tick: Some(100),
                checkpoint_id: None,
                error: None,
            })),
        },
        SimReplyV1 {
            request_id: 28,
            message_type: CommandId::Play.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Rejected,
            accepted_at_tick: Some(100),
            applied_at_tick: None,
            effective_from_tick: None,
            body: SimReplyBodyV1::Error(SimErrorV1 {
                code: SimErrorCode::InvalidState,
                retryable: false,
                detail: "cannot play in error state".to_owned(),
            }),
        },
        SimReplyV1 {
            request_id: 29,
            message_type: CommandId::Save.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status: SimStatus::Failed,
            accepted_at_tick: Some(100),
            applied_at_tick: None,
            effective_from_tick: None,
            body: SimReplyBodyV1::Error(SimErrorV1 {
                code: SimErrorCode::PersistenceFailure,
                retryable: true,
                detail: "disk full".to_owned(),
            }),
        },
    ];
    for reply in replies {
        assert_roundtrip_reply(reply);
    }
}

#[test]
fn all_events_and_batches_roundtrip() {
    let events = all_events();
    for event in &events {
        assert_eq!(
            event.event_type().as_u16(),
            match event.payload {
                SimEventPayloadV1::CellBorn(_) => 0x2001,
                SimEventPayloadV1::CellDied(_) => 0x2002,
                SimEventPayloadV1::Mutation(_) => 0x2003,
                SimEventPayloadV1::BreakpointHit(_) => 0x2004,
                SimEventPayloadV1::CheckpointStarted(_) => 0x2005,
                SimEventPayloadV1::CheckpointCompleted(_) => 0x2006,
                SimEventPayloadV1::CheckpointFailed(_) => 0x2007,
                SimEventPayloadV1::TraceDropped(_) => 0x2008,
                SimEventPayloadV1::SimulationError(_) => 0x2009,
                SimEventPayloadV1::FrameGap(_) => 0x200A,
                SimEventPayloadV1::StateChanged(_) => 0x200B,
                SimEventPayloadV1::CellAttack(_) => 0x200C,
                SimEventPayloadV1::CellDamage(_) => 0x200D,
                SimEventPayloadV1::CellTransfer(_) => 0x200E,
                SimEventPayloadV1::TransmissionImpulse(_) => 0x200F,
                SimEventPayloadV1::TransmissionFire(_) => 0x2010,
                SimEventPayloadV1::TransmissionPlasticity(_) => 0x2011,
                SimEventPayloadV1::SignalEmit(_) => 0x2012,
            }
        );
        assert_eq!(
            event.identity(),
            SimEventIdentityV1 {
                world_epoch: event.world_epoch,
                branch_id: event.branch_id,
                tick: event.tick,
                sequence: event.sequence,
            }
        );
    }
    assert_roundtrip_batch(SimEventBatchV1 { events });
    assert_roundtrip_batch(SimEventBatchV1 { events: Vec::new() });
}

#[test]
fn frame_with_field_tiles_roundtrips() {
    let mut frame = golden_frame();
    let tile_a = FieldTileV1::zeros(1, 0, -1, 2);
    let tile_b = FieldTileV1::zeros(2, 1, 0, 0);
    frame.field_tiles = vec![tile_a, tile_b];
    frame.summary.field_tile_count = 2;
    assert_roundtrip_frame(frame);

    let mut empty = golden_frame();
    empty.summary.cell_count = 0;
    empty.summary.bond_count = 0;
    empty.cells.clear();
    empty.bonds.clear();
    empty.frame_id = 2;
    assert_roundtrip_frame(empty);
}

#[test]
fn command_validation_rejects_bad_payloads() {
    let step_zero = base_command(SimCommandV1::Step(StepCommandV1 { count: 0 }));
    assert!(matches!(
        step_zero.encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    let step_too_large = base_command(SimCommandV1::Step(StepCommandV1 {
        count: SIM_MAX_STEP_COUNT + 1,
    }));
    assert!(matches!(
        step_too_large.encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    let speed = base_command(SimCommandV1::SetSpeed(SetSpeedCommandV1 {
        numerator: 0,
        denominator: 1,
    }));
    assert!(matches!(
        speed.encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    let empty_label = base_command(SimCommandV1::Save(SaveCommandV1 {
        reason: CheckpointReason::Manual,
        label: Some(String::new()),
        pin: false,
    }));
    assert!(matches!(
        empty_label.encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    let empty_branch = base_command(SimCommandV1::Fork(ForkCommandV1 {
        checkpoint_id: checkpoint_id(1),
        branch_name: String::new(),
    }));
    assert!(matches!(
        empty_branch.encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    let bad_rate = base_command(SimCommandV1::SubscribeFrames(SubscribeFramesCommandV1 {
        max_rate_hz: 0,
        frame_kind: FrameKindV1::Full,
    }));
    assert!(matches!(
        bad_rate.encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    let bad_rate = base_command(SimCommandV1::SubscribeFrames(SubscribeFramesCommandV1 {
        max_rate_hz: SIM_MAX_FRAME_RATE_HZ + 1,
        frame_kind: FrameKindV1::Full,
    }));
    assert!(matches!(
        bad_rate.encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));
}

#[test]
fn trace_filter_and_subscription_validation() {
    let mut ok = trace_filter();
    ok.cell_ids = (0..16u64).collect();
    assert_roundtrip_request(base_command(SimCommandV1::SubscribeTrace(
        SubscribeTraceCommandV1 {
            filter: ok,
            capacity: SIM_MAX_TRACE_RING_CAPACITY,
        },
    )));

    let unsorted_cells = TraceFilterV1 {
        cell_ids: vec![2, 1],
        ..trace_filter()
    };
    assert_eq!(
        unsorted_cells.validate().unwrap_err(),
        ProtocolError::NonCanonicalOrdering("trace_filter.cell_ids")
    );
    let too_many_cells = TraceFilterV1 {
        cell_ids: (0..17u64).collect(),
        ..trace_filter()
    };
    assert!(matches!(
        too_many_cells.validate(),
        Err(ProtocolError::LengthLimitExceeded {
            field: "trace_filter.cell_ids",
            actual: 17,
            limit: 16
        })
    ));
    let duplicate_genes = TraceFilterV1 {
        gene_ids: vec![3, 3],
        ..trace_filter()
    };
    assert_eq!(
        duplicate_genes.validate().unwrap_err(),
        ProtocolError::DuplicateEntry("trace_filter.gene_ids")
    );

    let zero_capacity = base_command(SimCommandV1::SubscribeTrace(SubscribeTraceCommandV1 {
        filter: trace_filter(),
        capacity: 0,
    }));
    assert!(matches!(
        zero_capacity.encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    let huge_capacity = base_command(SimCommandV1::SubscribeTrace(SubscribeTraceCommandV1 {
        filter: trace_filter(),
        capacity: SIM_MAX_TRACE_RING_CAPACITY + 1,
    }));
    assert!(matches!(
        huge_capacity.encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));
}

#[test]
fn query_validation_rejects_bad_pages_bounds_and_tokens() {
    let mut page = PageRequestV1::default();
    assert_eq!(page.limit, 256);
    assert_eq!(page.cursor, None);
    page.limit = 0;
    assert!(matches!(
        page.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    page.limit = SIM_MAX_PAGE_LIMIT + 1;
    assert!(matches!(
        page.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    page.limit = SIM_MAX_PAGE_LIMIT;
    assert!(page.validate().is_ok());

    let bad_bounds = CellBoundsV1 {
        min_x_q16_16: 10,
        min_y_q16_16: 0,
        max_x_q16_16: 9,
        max_y_q16_16: 1,
    };
    assert!(matches!(
        bad_bounds.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    let query = base_query(SimQueryV1::GetCells(GetCellsQueryV1 {
        snapshot: snapshot_ref(),
        bounds: Some(bad_bounds),
        page: PageRequestV1::default(),
    }));
    assert!(matches!(
        query.encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    let mut bad_snapshot = snapshot_ref();
    bad_snapshot.snapshot_token = Some(Vec::new());
    let query = base_query(SimQueryV1::GetWorldSummary(GetWorldSummaryQueryV1 {
        snapshot: bad_snapshot,
    }));
    assert!(matches!(
        query.encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    let mut long_token = snapshot_ref();
    long_token.snapshot_token = Some(vec![1; SIM_MAX_SNAPSHOT_TOKEN_BYTES + 1]);
    let query = base_query(SimQueryV1::GetWorldSummary(GetWorldSummaryQueryV1 {
        snapshot: long_token,
    }));
    assert!(matches!(
        query.encode(),
        Err(ProtocolError::LengthLimitExceeded { .. })
    ));

    let bad_engine = SimErrorV1 {
        code: SimErrorCode::Internal,
        retryable: false,
        detail: "x".repeat(SIM_MAX_DETAIL_BYTES + 1),
    };
    assert!(matches!(
        bad_engine.validate(),
        Err(ProtocolError::LengthLimitExceeded {
            field: "error.detail",
            ..
        })
    ));
}

#[test]
fn request_envelope_strict_versioning_and_unknown_types() {
    let mut request = base_command(SimCommandV1::Play);
    request.expected_tick = None;
    request.expected_revision = None;
    let bytes = request.encode().unwrap();
    assert_eq!(bytes.len(), 88);
    assert_eq!(&bytes[86..88], &CommandId::Play.as_u16().to_le_bytes());

    let mut bad_major = bytes.clone();
    bad_major[0..2].copy_from_slice(&2u16.to_le_bytes());
    assert_eq!(
        SimRequestV1::decode(&bad_major).unwrap_err(),
        ProtocolError::UnsupportedProtocolVersion { major: 2, minor: 0 }
    );

    let mut bad_minor = bytes.clone();
    bad_minor[2..4].copy_from_slice(&1u16.to_le_bytes());
    assert_eq!(
        SimRequestV1::decode(&bad_minor).unwrap_err(),
        ProtocolError::UnsupportedProtocolVersion { major: 1, minor: 1 }
    );

    for unknown in [0x000Fu16, 0x0014, 0x0FFF, 0x100B, 0x1FFF, 0x9999] {
        let mut bad_type = bytes.clone();
        bad_type[86..88].copy_from_slice(&unknown.to_le_bytes());
        assert_eq!(
            SimRequestV1::decode(&bad_type).unwrap_err(),
            ProtocolError::UnknownMessageType(unknown)
        );
    }

    let mut trailing = bytes;
    trailing.push(0);
    assert_eq!(
        SimRequestV1::decode(&trailing).unwrap_err(),
        ProtocolError::TrailingBytes(1)
    );

    let mut bad_request = base_command(SimCommandV1::Play);
    bad_request.protocol_major = 2;
    assert_eq!(
        bad_request.encode().unwrap_err(),
        ProtocolError::UnsupportedProtocolVersion { major: 2, minor: 0 }
    );

    // Framed message: request body starts at offset 4.
    let framed = SimMessageV1::from(request).encode().unwrap();
    let mut framed_bad_major = framed.clone();
    framed_bad_major[4..6].copy_from_slice(&2u16.to_le_bytes());
    assert_eq!(
        SimMessageV1::decode(&framed_bad_major).unwrap_err(),
        ProtocolError::UnsupportedProtocolVersion { major: 2, minor: 0 }
    );
    let mut framed_bad_type = framed;
    framed_bad_type[90..92].copy_from_slice(&0x000Fu16.to_le_bytes());
    assert_eq!(
        SimMessageV1::decode(&framed_bad_type).unwrap_err(),
        ProtocolError::UnknownMessageType(0x000F)
    );
}

#[test]
fn reply_validation_separates_status_and_errors() {
    let ok_control = SimReplyV1 {
        request_id: 1,
        message_type: CommandId::Play.as_u16(),
        world_epoch: 2,
        branch_id: branch_id(),
        revision: 7,
        status: SimStatus::Applied,
        accepted_at_tick: Some(100),
        applied_at_tick: Some(100),
        effective_from_tick: Some(101),
        body: SimReplyBodyV1::Result(SimReplyResultV1::Control(ControlStateV1 {
            state: SimState::Running,
            tick: 100,
            speed_numerator: 1,
            speed_denominator: 1,
        })),
    };

    let mut rejected_empty = ok_control.clone();
    rejected_empty.status = SimStatus::Rejected;
    rejected_empty.body = SimReplyBodyV1::Empty;
    assert!(matches!(
        rejected_empty.encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    let mut failed_result = ok_control.clone();
    failed_result.status = SimStatus::Failed;
    assert!(matches!(
        failed_result.encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    let mut completed_error = ok_control.clone();
    completed_error.status = SimStatus::Completed;
    completed_error.body = SimReplyBodyV1::Error(SimErrorV1 {
        code: SimErrorCode::Internal,
        retryable: false,
        detail: "boom".to_owned(),
    });
    assert!(matches!(
        completed_error.encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    let mut incompatible = ok_control.clone();
    incompatible.message_type = CommandId::Step.as_u16();
    assert!(matches!(
        incompatible.encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    let mut unknown_type = ok_control.clone();
    unknown_type.message_type = 0x000F;
    assert_eq!(
        unknown_type.encode().unwrap_err(),
        ProtocolError::UnknownMessageType(0x000F)
    );

    let mut body_tag_reply = ok_control;
    body_tag_reply.accepted_at_tick = None;
    body_tag_reply.applied_at_tick = None;
    body_tag_reply.effective_from_tick = None;
    body_tag_reply.body = SimReplyBodyV1::Empty;
    let encoded = body_tag_reply.encode().unwrap();
    assert_eq!(encoded.len(), 56);
    assert_eq!(encoded[55], 0);

    let mut bad_tag = encoded.clone();
    bad_tag[55] = 3;
    assert_eq!(
        SimReplyV1::decode(&bad_tag).unwrap_err(),
        ProtocolError::InvalidEnumValue {
            name: "SimReplyBodyTag",
            value: 3
        }
    );

    let mut bad_type = encoded.clone();
    bad_type[16..18].copy_from_slice(&0x000Fu16.to_le_bytes());
    assert_eq!(
        SimReplyV1::decode(&bad_type).unwrap_err(),
        ProtocolError::UnknownMessageType(0x000F)
    );

    let mut trailing = encoded;
    trailing.push(0xff);
    assert_eq!(
        SimReplyV1::decode(&trailing).unwrap_err(),
        ProtocolError::TrailingBytes(1)
    );

    // Invalid error codes / status codes are typed decode errors.
    let error_reply = SimReplyV1 {
        request_id: 2,
        message_type: QueryId::GetJob.as_u16(),
        world_epoch: 2,
        branch_id: branch_id(),
        revision: 7,
        status: SimStatus::Rejected,
        accepted_at_tick: None,
        applied_at_tick: None,
        effective_from_tick: None,
        body: SimReplyBodyV1::Error(SimErrorV1 {
            code: SimErrorCode::Busy,
            retryable: true,
            detail: String::new(),
        }),
    };
    assert_roundtrip_reply(error_reply);
}

#[test]
fn frame_validation_limits_and_full_only() {
    let mut frame = golden_frame();
    assert!(frame.validate().is_ok());

    frame.base_frame_id = Some(9);
    assert!(matches!(
        frame.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    frame.base_frame_id = None;

    frame.frame_id = 0;
    assert!(matches!(
        frame.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    frame.frame_id = 1;

    frame.schema_version = 2;
    assert_eq!(
        frame.validate().unwrap_err(),
        ProtocolError::UnsupportedMessageSchemaVersion {
            message: "sim.frame",
            version: 2
        }
    );
    frame.schema_version = SIM_FRAME_SCHEMA_VERSION_V1;

    frame.summary.cell_count = 3;
    assert!(matches!(
        frame.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    frame.summary.cell_count = 2;

    frame.cells.reverse();
    assert_eq!(
        frame.validate().unwrap_err(),
        ProtocolError::NonCanonicalOrdering("frame.cells")
    );
    frame.cells.reverse();

    let mut duplicate_cells = golden_frame();
    duplicate_cells.cells[1].cell_id = duplicate_cells.cells[0].cell_id;
    assert_eq!(
        duplicate_cells.validate().unwrap_err(),
        ProtocolError::DuplicateEntry("frame.cells")
    );

    let mut bad_bond = golden_frame();
    bad_bond.bonds[0].cell_a_id = 2;
    bad_bond.bonds[0].cell_b_id = 2;
    assert!(matches!(
        bad_bond.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    let mut negative_rest = golden_frame();
    negative_rest.bonds[0].rest_length_q16_16 = -1;
    assert!(matches!(
        negative_rest.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    let mut negative_radius = golden_frame();
    negative_radius.cells[0].radius_q16_16 = -1;
    assert!(matches!(
        negative_radius.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    let mut bad_summary_speed = golden_frame();
    bad_summary_speed.summary.speed_denominator = 0;
    assert!(matches!(
        bad_summary_speed.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    let mut tiles = golden_frame();
    tiles.field_tiles = vec![
        FieldTileV1::zeros(2, 0, 0, 0),
        FieldTileV1::zeros(1, 0, 0, 0),
    ];
    tiles.summary.field_tile_count = 2;
    assert_eq!(
        tiles.validate().unwrap_err(),
        ProtocolError::NonCanonicalOrdering("frame.field_tiles")
    );

    let mut bad_tile = golden_frame();
    bad_tile.field_tiles = vec![FieldTileV1 {
        values_q16_16: vec![0; 10],
        ..FieldTileV1::zeros(1, 0, 0, 0)
    }];
    bad_tile.summary.field_tile_count = 1;
    assert!(matches!(
        bad_tile.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    // Decode-side strictness: frame kind 2 (reserved Delta), trailing bytes,
    // and unknown schema version.
    let body = golden_frame().encode().unwrap();
    let mut delta = body.clone();
    delta[10..12].copy_from_slice(&2u16.to_le_bytes());
    assert_eq!(
        SimFrameV1::decode(&delta).unwrap_err(),
        ProtocolError::InvalidEnumValue {
            name: "FrameKindV1",
            value: 2
        }
    );

    let mut bad_schema = body.clone();
    bad_schema[0..2].copy_from_slice(&2u16.to_le_bytes());
    assert_eq!(
        SimFrameV1::decode(&bad_schema).unwrap_err(),
        ProtocolError::UnsupportedMessageSchemaVersion {
            message: "sim.frame",
            version: 2
        }
    );

    let mut trailing = body;
    trailing.push(0);
    assert_eq!(
        SimFrameV1::decode(&trailing).unwrap_err(),
        ProtocolError::TrailingBytes(1)
    );
}

#[test]
fn event_validation_and_strict_decoding() {
    let mut unsorted = all_events();
    unsorted.swap(0, 1);
    assert_eq!(
        SimEventBatchV1 { events: unsorted }.validate().unwrap_err(),
        ProtocolError::NonCanonicalOrdering("event batch")
    );

    let events = all_events();
    let duplicate = SimEventBatchV1 {
        events: vec![events[0].clone(), events[0].clone()],
    };
    assert_eq!(
        duplicate.validate().unwrap_err(),
        ProtocolError::DuplicateEntry("event batch")
    );

    let mut self_parent = CellBornEventV1 {
        cell_id: 5,
        parent_cell_id: Some(5),
        genome: genome_ref(),
        birth_depth: 1,
        x_q16_16: 0,
        y_q16_16: 0,
    };
    assert!(matches!(
        SimEventBatchV1 {
            events: vec![sample_event(
                1,
                1,
                SimEventPayloadV1::CellBorn(self_parent.clone())
            )],
        }
        .encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    self_parent.parent_cell_id = None;
    assert_roundtrip_batch(SimEventBatchV1 {
        events: vec![sample_event(1, 1, SimEventPayloadV1::CellBorn(self_parent))],
    });

    let zero_drop = SimEventBatchV1 {
        events: vec![sample_event(
            1,
            1,
            SimEventPayloadV1::TraceDropped(TraceDroppedEventV1 {
                subscription_id: SubscriptionId::new(1),
                dropped_count: 0,
                oldest_available_sequence: 0,
            }),
        )],
    };
    assert!(matches!(
        zero_drop.encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    let bad_gap = SimEventBatchV1 {
        events: vec![sample_event(
            1,
            1,
            SimEventPayloadV1::FrameGap(FrameGapEventV1 {
                subscription_id: SubscriptionId::new(1),
                last_frame_id: 5,
                next_available_frame_id: 5,
            }),
        )],
    };
    assert!(matches!(
        bad_gap.encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    let long_detail = SimEventBatchV1 {
        events: vec![sample_event(
            1,
            1,
            SimEventPayloadV1::SimulationError(SimulationErrorEventV1 {
                code: SimErrorCode::Internal,
                recoverable: false,
                detail: "x".repeat(SIM_MAX_DETAIL_BYTES + 1),
            }),
        )],
    };
    assert!(matches!(
        long_detail.encode(),
        Err(ProtocolError::LengthLimitExceeded {
            field: "event.detail",
            ..
        })
    ));

    let batch = SimEventBatchV1 {
        events: all_events(),
    };
    let bytes = batch.encode().unwrap();
    assert_eq!(&bytes[0..4], &10u32.to_le_bytes());
    assert_eq!(&bytes[4..6], &0x2001u16.to_le_bytes());
    assert_eq!(&bytes[6..8], &1u16.to_le_bytes());

    let mut unknown_type = bytes.clone();
    unknown_type[4..6].copy_from_slice(&0x9999u16.to_le_bytes());
    assert_eq!(
        SimEventBatchV1::decode(&unknown_type).unwrap_err(),
        ProtocolError::UnknownMessageType(0x9999)
    );

    let mut reserved_mutation = bytes.clone();
    reserved_mutation[4..6].copy_from_slice(&0x2003u16.to_le_bytes());
    assert_eq!(
        SimEventBatchV1::decode(&reserved_mutation).unwrap_err(),
        ProtocolError::UnsupportedMessageType(0x2003)
    );

    let mut bad_schema = bytes.clone();
    bad_schema[6..8].copy_from_slice(&2u16.to_le_bytes());
    assert_eq!(
        SimEventBatchV1::decode(&bad_schema).unwrap_err(),
        ProtocolError::UnsupportedMessageSchemaVersion {
            message: "sim.event",
            version: 2
        }
    );

    let mut trailing = bytes;
    trailing.push(0);
    assert_eq!(
        SimEventBatchV1::decode(&trailing).unwrap_err(),
        ProtocolError::TrailingBytes(1)
    );
}

#[test]
fn genome_result_validates_digest_and_genome_ref_roundtrips() {
    let genome = GenomeV1::new(1, vec![1, 2, 3, 4]);
    let reference = GenomeRefV1::from_genome(&genome);
    assert_eq!(reference.digest, genome.genome_hash());

    let result = GenomeResultV1 {
        genome: reference,
        genome_bytes: genome.genome_bytes.clone(),
    };
    assert!(result.validate().is_ok());

    let tampered = GenomeResultV1 {
        genome: GenomeRefV1::new(1, Digest::from_bytes([0u8; 32])),
        genome_bytes: genome.genome_bytes,
    };
    assert!(matches!(
        tampered.validate(),
        Err(ProtocolError::DigestMismatch { .. })
    ));
}

#[test]
fn checkpoint_summary_from_manifest_matches_golden_fields() {
    // Ensure roundtrip helper structures and From<manifest> stay consistent.
    let manifest = vitagene_protocol::snapshot::fixture_manifest_v1().unwrap();
    let summary =
        CheckpointSummaryV1::from_manifest(&manifest, Some("label".to_owned()), true).unwrap();
    assert_eq!(summary.checkpoint_id, manifest.checkpoint_id().unwrap());
    assert_eq!(summary.tick, manifest.tick);
    assert_eq!(summary.section_count as usize, manifest.sections.len());
    assert!(summary.pinned);
    assert_eq!(summary.reasons, manifest.reasons);
}

#[test]
fn world_and_branch_ids_are_stable_bytes() {
    assert_eq!(WorldId::from_bytes([0x11; 16]), world_id());
    assert_eq!(BranchId::from_bytes([0x22; 16]), branch_id());
}

fn try_decode_sim(data: &[u8]) {
    let _ = SimMessageV1::decode(data);
    let _ = SimRequestV1::decode(data);
    let _ = SimReplyV1::decode(data);
    let _ = SimEventBatchV1::decode(data);
    let _ = SimFrameV1::decode(data);
    let mut dec = Decoder::new(data);
    let _ = dec.read_u128();
    let _ = dec.read_u128();
    let _ = dec.finish();
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn random_bytes_never_panic_in_sim_codecs(data in proptest::collection::vec(any::<u8>(), 0..=1024)) {
        try_decode_sim(&data);
    }

    #[test]
    fn random_bytes_with_sim_framing_never_panic(
        kind in 1u16..=4,
        tail in proptest::collection::vec(any::<u8>(), 0..=512),
    ) {
        let mut data = Vec::with_capacity(tail.len() + 4);
        data.extend_from_slice(&kind.to_le_bytes());
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&tail);
        let _ = SimMessageV1::decode(&data);
    }

    #[test]
    fn random_bytes_with_request_prefix_exercise_payload_decoders(
        tail in proptest::collection::vec(any::<u8>(), 0..=512),
    ) {
        let mut enc = Encoder::new();
        enc.write_u16(1);
        enc.write_u16(0);
        enc.write_u128(1);
        enc.write_u128(2);
        enc.write_raw(&[0u8; 16]);
        enc.write_raw(&[0u8; 16]);
        enc.write_u64(0);
        enc.write_u64(0);
        enc.write_option_tag(false);
        enc.write_option_tag(false);
        let mut data = enc.into_bytes();
        data.extend_from_slice(&tail);
        let _ = SimRequestV1::decode(&data);
        let _ = SimMessageV1::decode(&data);
    }
}

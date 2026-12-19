use super::*;

#[test]
fn registry_ids_are_exact_and_permanent() {
    let commands: Vec<(CommandId, u16, &str)> = vec![
        (CommandId::Play, 0x0001, "Play"),
        (CommandId::Pause, 0x0002, "Pause"),
        (CommandId::Step, 0x0003, "Step"),
        (CommandId::SetSpeed, 0x0004, "SetSpeed"),
        (CommandId::CancelStep, 0x0005, "CancelStep"),
        (CommandId::Save, 0x0006, "Save"),
        (CommandId::Restore, 0x0007, "Restore"),
        (CommandId::Fork, 0x0008, "Fork"),
        (CommandId::SubscribeFrames, 0x0009, "SubscribeFrames"),
        (CommandId::RequestKeyframe, 0x000A, "RequestKeyframe"),
        (CommandId::SubscribeTrace, 0x000B, "SubscribeTrace"),
        (CommandId::UnsubscribeTrace, 0x000C, "UnsubscribeTrace"),
        (CommandId::SetBreakpoint, 0x000D, "SetBreakpoint"),
        (CommandId::RemoveBreakpoint, 0x000E, "RemoveBreakpoint"),
    ];
    assert_eq!(CommandId::ALL.len(), commands.len());
    for (id, code, name) in commands {
        assert_eq!(id.as_u16(), code);
        assert_eq!(id.name(), name);
        assert_eq!(CommandId::from_u16(code).unwrap(), id);
    }
    assert_eq!(SIM_COMMAND_ID_V1_END, 0x000E);

    let queries: Vec<(QueryId, u16, &str)> = vec![
        (QueryId::GetWorldSummary, 0x1001, "GetWorldSummary"),
        (QueryId::GetCell, 0x1002, "GetCell"),
        (QueryId::GetCells, 0x1003, "GetCells"),
        (QueryId::GetGenome, 0x1004, "GetGenome"),
        (QueryId::DisassembleGenome, 0x1005, "DisassembleGenome"),
        (QueryId::GetCheckpoints, 0x1006, "GetCheckpoints"),
        (QueryId::GetCheckpoint, 0x1007, "GetCheckpoint"),
        (QueryId::GetJob, 0x1008, "GetJob"),
        (QueryId::GetCapabilities, 0x1009, "GetCapabilities"),
        (QueryId::GetTrace, 0x100A, "GetTrace"),
    ];
    assert_eq!(QueryId::ALL.len(), queries.len());
    for (id, code, name) in queries {
        assert_eq!(id.as_u16(), code);
        assert_eq!(id.name(), name);
        assert_eq!(QueryId::from_u16(code).unwrap(), id);
    }
    assert_eq!(SIM_QUERY_ID_V1_END, 0x100A);

    let events: Vec<(EventType, u16, &str)> = vec![
        (EventType::CellBorn, 0x2001, "CellBorn"),
        (EventType::CellDied, 0x2002, "CellDied"),
        (EventType::Mutation, 0x2003, "Mutation"),
        (EventType::BreakpointHit, 0x2004, "BreakpointHit"),
        (EventType::CheckpointStarted, 0x2005, "CheckpointStarted"),
        (
            EventType::CheckpointCompleted,
            0x2006,
            "CheckpointCompleted",
        ),
        (EventType::CheckpointFailed, 0x2007, "CheckpointFailed"),
        (EventType::TraceDropped, 0x2008, "TraceDropped"),
        (EventType::SimulationError, 0x2009, "SimulationError"),
        (EventType::FrameGap, 0x200A, "FrameGap"),
        (EventType::StateChanged, 0x200B, "StateChanged"),
        (EventType::CellAttack, 0x200C, "CellAttack"),
        (EventType::CellDamage, 0x200D, "CellDamage"),
        (EventType::CellTransfer, 0x200E, "CellTransfer"),
        (
            EventType::TransmissionImpulse,
            0x200F,
            "TransmissionImpulse",
        ),
        (EventType::TransmissionFire, 0x2010, "TransmissionFire"),
        (
            EventType::TransmissionPlasticity,
            0x2011,
            "TransmissionPlasticity",
        ),
        (EventType::SignalEmit, 0x2012, "SignalEmit"),
    ];
    assert_eq!(EventType::ALL.len(), events.len());
    for (id, code, name) in events {
        assert_eq!(id.as_u16(), code);
        assert_eq!(id.name(), name);
        assert_eq!(EventType::from_u16(code).unwrap(), id);
    }
    assert_eq!(SIM_EVENT_TYPE_V1_END, 0x200B);
    assert_eq!(SIM_EVENT_TYPE_V3_END, 0x2012);
}

#[test]
fn registries_are_separate_namespaces() {
    // ObjectKind IDs live in the persistence namespace; early CommandId
    // values may share small numerals but are interpreted only from a
    // request `message_type` field, never as ObjectKind.
    assert_eq!(crate::registry::ObjectKind::Manifest.as_u16(), 1);
    assert_eq!(CommandId::Play.as_u16(), 1);
    assert!(QueryId::from_u16(1).is_err());
    assert!(EventType::from_u16(1).is_err());
    for kind in crate::registry::ObjectKind::ALL {
        let raw = kind.as_u16();
        assert!(QueryId::from_u16(raw).is_err());
        assert!(EventType::from_u16(raw).is_err());
    }
}

#[test]
fn status_and_error_ids_are_stable() {
    assert_eq!(SimStatus::Accepted.as_u16(), 1);
    assert_eq!(SimStatus::Applied.as_u16(), 2);
    assert_eq!(SimStatus::InProgress.as_u16(), 3);
    assert_eq!(SimStatus::Completed.as_u16(), 4);
    assert_eq!(SimStatus::Rejected.as_u16(), 5);
    assert_eq!(SimStatus::Cancelled.as_u16(), 6);
    assert_eq!(SimStatus::Failed.as_u16(), 7);
    for status in SimStatus::ALL {
        assert_eq!(SimStatus::from_u16(status.as_u16()).unwrap(), *status);
    }
    assert_eq!(SimErrorCode::InvalidState.as_u16(), 1);
    assert_eq!(SimErrorCode::InvalidPayload.as_u16(), 2);
    assert_eq!(SimErrorCode::StaleEpoch.as_u16(), 3);
    assert_eq!(SimErrorCode::RequestIdConflict.as_u16(), 9);
    assert_eq!(SimErrorCode::RecoveryRequired.as_u16(), 19);
    assert_eq!(SimErrorCode::InvalidArgument.as_u16(), 20);
    for code in SimErrorCode::ALL {
        assert_eq!(SimErrorCode::from_u16(code.as_u16()).unwrap(), *code);
    }
    assert_eq!(
        SimErrorCode::from_u16(0).unwrap_err(),
        ProtocolError::InvalidEnumValue {
            name: "SimErrorCode",
            value: 0
        }
    );
    assert_eq!(SimState::Paused.as_u16(), 1);
    assert_eq!(SimState::Restoring.as_u16(), 4);
    assert_eq!(SimState::Error.as_u16(), 5);
    assert_eq!(JobStateV1::Queued.as_u16(), 1);
    assert_eq!(JobStateV1::Writing.as_u16(), 2);
    assert_eq!(JobStateV1::Committed.as_u16(), 3);
    assert_eq!(JobStateV1::Failed.as_u16(), 4);
    assert_eq!(FrameKindV1::Full.as_u16(), 1);
    assert!(FrameKindV1::from_u16(2).is_err());
}

#[test]
fn reserved_ids_are_rejected() {
    assert!(CommandId::from_u16(0).is_err());
    assert!(CommandId::from_u16(0x000F).is_err());
    assert!(CommandId::from_u16(0x0014).is_err());
    assert!(CommandId::from_u16(0x1000).is_err());
    assert!(QueryId::from_u16(0x100B).is_err());
    assert!(QueryId::from_u16(0x1FFF).is_err());
    assert!(EventType::from_u16(0x2013).is_err());
    assert!(EventType::from_u16(0x2FFF).is_err());
}

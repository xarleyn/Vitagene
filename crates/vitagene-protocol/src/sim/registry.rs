//! Permanent numeric registries and limits for the Simulation Gateway wire
//! protocol v1.
//!
//! These registries are **separate** from [`crate::registry::ObjectKind`]
//! (`1..=14`) and from `.vgo`/`.vgs` versions. IDs are reserved forever and
//! never reused; unknown IDs are rejected by the strict v1 codec.
//!
//! Namespace map (all `u16`, little-endian on the wire):
//! - `0x0001..=0x0FFF`: [`CommandId`] (v1 implements `0x0001..=0x000E`;
//!   `0x000F..=0x0FFF` reserved for future commands);
//! - `0x1000`: reserved gap;
//! - `0x1001..=0x1FFF`: [`QueryId`] (v1 implements `0x1001..=0x100A`;
//!   `0x100B..=0x1FFF` reserved);
//! - `0x2001..=0x2FFF`: [`EventType`] (v1 implements `0x2001..=0x200B`,
//!   except `Mutation = 0x2003` which is registered but whose payload codec is
//!   deferred; `0x200C..=0x2FFF` reserved);
//! - other registries ([`SimMessageKindV1`], [`SimStatus`], [`SimErrorCode`],
//!   [`SimState`], [`JobStateV1`], [`FrameKindV1`], [`BreakpointSpecKindV1`],
//!   [`StepStopReasonV1`]) are independent small namespaces starting at `1`.

use std::fmt;

use crate::error::ProtocolError;

macro_rules! u16_registry {
    (
        $(#[$enum_meta:meta])*
        pub enum $name:ident {
            $(
                $(#[$variant_meta:meta])*
                $variant:ident = $value:literal
            ),+ $(,)?
        }
    ) => {
        $(#[$enum_meta])*
        #[repr(u16)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name {
            $(
                $(#[$variant_meta])*
                $variant = $value,
            )+
        }

        impl $name {
            /// All defined values of this v1 registry.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// Numeric wire/registry ID.
            pub const fn as_u16(self) -> u16 {
                self as u16
            }

            /// Permanent registry name for diagnostics/spec tables.
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => stringify!($variant),)+
                }
            }

            /// Resolve a numeric ID; unknown IDs are a typed decode error.
            pub fn from_u16(value: u16) -> Result<Self, ProtocolError> {
                match value {
                    $($value => Ok(Self::$variant),)+
                    other => Err(ProtocolError::InvalidEnumValue {
                        name: stringify!($name),
                        value: other as u64,
                    }),
                }
            }
        }

        impl TryFrom<u16> for $name {
            type Error = ProtocolError;

            fn try_from(value: u16) -> Result<Self, ProtocolError> {
                Self::from_u16(value)
            }
        }

        impl From<$name> for u16 {
            fn from(value: $name) -> Self {
                value.as_u16()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.name())
            }
        }
    };
}

// ---------------------------------------------------------------------------
// Protocol versions and schema versions (separate from ObjectKind versions)
// ---------------------------------------------------------------------------

/// Supported protocol major version in this build.
pub const SIM_PROTOCOL_MAJOR_V1: u16 = 1;
/// Supported protocol minor version in this build (strict: no other minor).
pub const SIM_PROTOCOL_MINOR_V1: u16 = 0;
/// Top-level [`crate::sim::SimMessageV1`] framing schema version.
pub const SIM_MESSAGE_SCHEMA_VERSION_V1: u16 = 1;
/// Embedded [`crate::sim::SimFrameV1`] schema version.
pub const SIM_FRAME_SCHEMA_VERSION_V1: u16 = 1;
/// Embedded [`crate::sim::SimEventV1`] header/payload schema version.
pub const SIM_EVENT_SCHEMA_VERSION_V1: u16 = 1;

/// Registry namespace boundaries (documented in `docs/protocol/sim-protocol-v1.md`).
pub const SIM_COMMAND_ID_START: u16 = 0x0001;
/// Last command ID implemented by this v1 codec.
pub const SIM_COMMAND_ID_V1_END: u16 = 0x000E;
/// Last command ID in the reserved command namespace.
pub const SIM_COMMAND_ID_END: u16 = 0x0FFF;
/// First query ID implemented by this v1 codec.
pub const SIM_QUERY_ID_START: u16 = 0x1001;
/// Last query ID implemented by this v1 codec.
pub const SIM_QUERY_ID_V1_END: u16 = 0x100A;
/// Last query ID in the reserved query namespace.
pub const SIM_QUERY_ID_END: u16 = 0x1FFF;
/// First event type ID implemented by this v1 codec.
pub const SIM_EVENT_TYPE_START: u16 = 0x2001;
/// Last event type ID implemented by this v1 codec.
pub const SIM_EVENT_TYPE_V1_END: u16 = 0x200B;
/// Last event type ID in the reserved event namespace.
pub const SIM_EVENT_TYPE_END: u16 = 0x2FFF;

// ---------------------------------------------------------------------------
// Limits (explicit, enforced by codecs and documented in the spec)
// ---------------------------------------------------------------------------

/// Maximum `count` accepted by `Step` (`1..=1_000_000`).
pub const SIM_MAX_STEP_COUNT: u32 = 1_000_000;
/// Default page size for paginated queries.
pub const SIM_DEFAULT_PAGE_LIMIT: u32 = 256;
/// Maximum page size for paginated queries (`1..=4096`).
pub const SIM_MAX_PAGE_LIMIT: u32 = 4096;
/// Maximum opaque cursor/snapshot-token byte length.
pub const SIM_MAX_CURSOR_BYTES: usize = 512;
/// Maximum opaque snapshot token byte length.
pub const SIM_MAX_SNAPSHOT_TOKEN_BYTES: usize = 64;
/// Maximum UTF-8 byte length of a branch name.
pub const SIM_MAX_BRANCH_NAME_BYTES: usize = 256;
/// Maximum UTF-8 byte length of a checkpoint label (catalog metadata).
pub const SIM_MAX_LABEL_BYTES: usize = 256;
/// Maximum UTF-8 byte length of error detail / disassembly mnemonic fields.
pub const SIM_MAX_DETAIL_BYTES: usize = 512;
/// Maximum number of cell IDs in a trace filter / simultaneously traced cells.
pub const SIM_MAX_TRACE_CELLS: usize = 16;
/// Maximum number of gene IDs in a trace filter.
pub const SIM_MAX_TRACE_GENES: usize = 128;
/// Default trace ring capacity per subscription.
pub const SIM_DEFAULT_TRACE_RING_CAPACITY: u32 = 16_384;
/// Maximum trace ring capacity per subscription.
pub const SIM_MAX_TRACE_RING_CAPACITY: u32 = 262_144;
/// Maximum register deltas per trace entry.
pub const SIM_MAX_TRACE_REGISTER_DELTAS: usize = 32;
/// Maximum memory deltas per trace entry.
pub const SIM_MAX_TRACE_MEMORY_DELTAS: usize = 64;
/// Maximum events in one `SimEventBatchV1`.
pub const SIM_MAX_EVENT_BATCH: usize = 1024;
/// Maximum cells in one `SimFrameV1`.
pub const SIM_MAX_FRAME_CELLS: usize = 131_072;
/// Maximum bonds in one `SimFrameV1`.
pub const SIM_MAX_FRAME_BONDS: usize = 262_144;
/// Maximum field tiles in one `SimFrameV1`.
pub const SIM_MAX_FRAME_FIELD_TILES: usize = 256;
/// Maximum canonical byte length of one `SimFrameV1` body.
pub const SIM_MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;
/// Maximum `bond_ids` entries in one cell detail result.
pub const SIM_MAX_CELL_BONDS: usize = 256;
/// Maximum instructions in one disassembly result.
pub const SIM_MAX_DISASSEMBLY_INSTRUCTIONS: usize = 65_536;
/// Maximum byte length of a disassembly mnemonic.
pub const SIM_MAX_MNEMONIC_BYTES: usize = 32;
/// Maximum byte length of disassembly operands.
pub const SIM_MAX_OPERANDS_BYTES: usize = 128;
/// Maximum `SubscribeFrames::max_rate_hz` value.
pub const SIM_MAX_FRAME_RATE_HZ: u16 = 240;
/// Default `SubscribeFrames::max_rate_hz` suggestion.
pub const SIM_DEFAULT_FRAME_RATE_HZ: u16 = 30;

// ---------------------------------------------------------------------------
// CommandId (0x0001..=0x000E implemented in v1)
// ---------------------------------------------------------------------------

u16_registry! {
    /// Simulation gateway commands (`message_type` in `0x0001..=0x0FFF`).
    ///
    /// Implemented v1 IDs: `0x0001..=0x000E`. The rest of the command
    /// namespace (`0x000F..=0x0FFF`) is reserved for future commands such as
    /// `InjectGenome`, `EditEnvironment`, `ReplaceGenome`, `CancelJob`,
    /// `Recover` and branch activation; they are rejected by the v1 codec.
    pub enum CommandId {
        Play = 0x0001,
        Pause = 0x0002,
        Step = 0x0003,
        SetSpeed = 0x0004,
        CancelStep = 0x0005,
        Save = 0x0006,
        Restore = 0x0007,
        Fork = 0x0008,
        SubscribeFrames = 0x0009,
        RequestKeyframe = 0x000A,
        SubscribeTrace = 0x000B,
        UnsubscribeTrace = 0x000C,
        SetBreakpoint = 0x000D,
        RemoveBreakpoint = 0x000E,
    }
}

// ---------------------------------------------------------------------------
// QueryId (0x1001..=0x100A implemented in v1)
// ---------------------------------------------------------------------------

u16_registry! {
    /// Read-only queries (`message_type` in `0x1001..=0x1FFF`).
    ///
    /// All queries read committed state. Results are correlated to the request
    /// by `request_id`; pagination is bound by the gateway to the snapshot /
    /// epoch / filters.
    pub enum QueryId {
        GetWorldSummary = 0x1001,
        GetCell = 0x1002,
        GetCells = 0x1003,
        GetGenome = 0x1004,
        DisassembleGenome = 0x1005,
        GetCheckpoints = 0x1006,
        GetCheckpoint = 0x1007,
        GetJob = 0x1008,
        GetCapabilities = 0x1009,
        GetTrace = 0x100A,
    }
}

// ---------------------------------------------------------------------------
// EventType (0x2001..=0x200B registered in v1; Mutation codec deferred)
// ---------------------------------------------------------------------------

u16_registry! {
    /// Observational and service events (`event_type` in `0x2001..=0x2FFF`).
    ///
    /// `Mutation` (`0x2003`) is a permanently reserved registry ID whose
    /// payload codec is not implemented in v1; decoding it returns
    /// `ProtocolError::UnsupportedMessageType`.
    pub enum EventType {
        CellBorn = 0x2001,
        CellDied = 0x2002,
        /// Registered ID; payload codec deferred beyond v1.
        Mutation = 0x2003,
        BreakpointHit = 0x2004,
        CheckpointStarted = 0x2005,
        CheckpointCompleted = 0x2006,
        CheckpointFailed = 0x2007,
        TraceDropped = 0x2008,
        SimulationError = 0x2009,
        FrameGap = 0x200A,
        StateChanged = 0x200B,
    }
}

// ---------------------------------------------------------------------------
// Message kind, reply status, error codes, simulation state, job state
// ---------------------------------------------------------------------------

u16_registry! {
    /// Top-level wire message kind tag (`SimMessageV1` framing, 4 bytes total
    /// including `SIM_MESSAGE_SCHEMA_VERSION_V1`).
    pub enum SimMessageKindV1 {
        Request = 1,
        Reply = 2,
        EventBatch = 3,
        Frame = 4,
    }
}

u16_registry! {
    /// Reply status (`SimReplyV1.status`).
    pub enum SimStatus {
        Accepted = 1,
        Applied = 2,
        InProgress = 3,
        Completed = 4,
        Rejected = 5,
        Cancelled = 6,
        Failed = 7,
    }
}

u16_registry! {
    /// Domain/gateway error codes carried in `SimErrorV1` and
    /// `SimulationError` events. Separate from codec `ProtocolError`.
    pub enum SimErrorCode {
        InvalidState = 1,
        InvalidPayload = 2,
        StaleEpoch = 3,
        RevisionConflict = 4,
        StaleSnapshot = 5,
        Busy = 6,
        UnsupportedVersion = 7,
        NotFound = 8,
        RequestIdConflict = 9,
        TraceOverflow = 10,
        FrameGap = 11,
        Internal = 12,
        QuotaExceeded = 13,
        InsufficientResources = 14,
        NoSpace = 15,
        InvalidGenome = 16,
        CheckpointUnavailable = 17,
        PersistenceFailure = 18,
        RecoveryRequired = 19,
        InvalidArgument = 20,
    }
}

u16_registry! {
    /// Simulation lifecycle state (gateway-owned, not persisted in snapshots).
    ///
    /// Transitions: `Paused <-> Running`, `Paused -> Stepping -> Paused`,
    /// `Paused/Error -> Restoring -> Paused` (or failure leaves the previous
    /// world valid), any active state -> `Error` on fatal error.
    pub enum SimState {
        Paused = 1,
        Running = 2,
        Stepping = 3,
        Restoring = 4,
        Error = 5,
    }
}

u16_registry! {
    /// Unified asynchronous save job states (persistence catalog/queue).
    pub enum JobStateV1 {
        Queued = 1,
        Writing = 2,
        Committed = 3,
        Failed = 4,
    }
}

u16_registry! {
    /// Frame kind. v1 defines only `Full`; `Delta` (numeric ID `2`) is
    /// reserved and rejected by the v1 codec.
    pub enum FrameKindV1 {
        Full = 1,
    }
}

u16_registry! {
    /// Discriminator for [`crate::sim::BreakpointSpecV1`].
    pub enum BreakpointSpecKindV1 {
        GeneEntry = 1,
        Ip = 2,
        Opcode = 3,
        RegisterChange = 4,
        Fault = 5,
        IntentFormed = 6,
        DivisionOrDeath = 7,
    }
}

u16_registry! {
    /// Why a `Step` request stopped before or at its requested tick count.
    pub enum StepStopReasonV1 {
        Completed = 1,
        Breakpoint = 2,
        Cancelled = 3,
    }
}

#[cfg(test)]
mod tests {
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
        ];
        assert_eq!(EventType::ALL.len(), events.len());
        for (id, code, name) in events {
            assert_eq!(id.as_u16(), code);
            assert_eq!(id.name(), name);
            assert_eq!(EventType::from_u16(code).unwrap(), id);
        }
        assert_eq!(SIM_EVENT_TYPE_V1_END, 0x200B);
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
        assert!(EventType::from_u16(0x200C).is_err());
        assert!(EventType::from_u16(0x2FFF).is_err());
    }
}

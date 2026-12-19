//! Request envelope, commands, queries and command/query payload DTOs for the
//! Simulation Gateway protocol v1.
//!
//! Wire layout of a request envelope (strict positional, little-endian):
//! ```text
//! protocol_major: u16
//! protocol_minor: u16
//! request_id: u128
//! session_id: u128
//! world_id: 16 bytes
//! branch_id: 16 bytes
//! world_epoch: u64
//! revision: u64
//! expected_tick: option<u64>
//! expected_revision: option<u64>
//! message_type: u16            // CommandId or QueryId (permanent registry)
//! payload                      // typed by message_type
//! ```
//! `message_type` is derived from the typed command/query enum on encode and
//! dispatched to the matching payload decoder on decode. Unknown command or
//! query IDs are rejected with `ProtocolError::UnknownMessageType`; unknown
//! protocol major/minor versions with `ProtocolError::UnsupportedProtocolVersion`.

use crate::canonical::{Decoder, Encoder, validate_strictly_sorted_by};
use crate::dto::GenomeV1;
use crate::error::ProtocolError;
use crate::ids::{BranchId, CheckpointId, Digest, WorldId};
use crate::manifest::CheckpointReason;
use crate::sim::registry::{
    CommandId, FrameKindV1, QueryId, SIM_COMMAND_ID_END, SIM_COMMAND_ID_START,
    SIM_MAX_BRANCH_NAME_BYTES, SIM_MAX_CURSOR_BYTES, SIM_MAX_FRAME_RATE_HZ, SIM_MAX_LABEL_BYTES,
    SIM_MAX_PAGE_LIMIT, SIM_MAX_SNAPSHOT_TOKEN_BYTES, SIM_MAX_STEP_COUNT, SIM_MAX_TRACE_CELLS,
    SIM_MAX_TRACE_GENES, SIM_MAX_TRACE_RING_CAPACITY, SIM_PROTOCOL_MAJOR_V1, SIM_PROTOCOL_MINOR_V1,
    SIM_QUERY_ID_END, SIM_QUERY_ID_START,
};
use crate::sim::{
    read_branch_id, read_checkpoint_id, read_option_bytes, read_option_string, read_option_u64,
    read_world_id, validate_non_empty_str, validate_optional_non_empty_bytes,
    validate_optional_non_empty_str, write_option_bytes, write_option_string, write_option_u64,
};

macro_rules! u64_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
        pub struct $name(pub u64);

        impl $name {
            pub const fn new(value: u64) -> Self {
                Self(value)
            }

            pub const fn from_u64(value: u64) -> Self {
                Self(value)
            }

            pub const fn as_u64(self) -> u64 {
                self.0
            }
        }
    };
}

u64_id!(
    /// Stable identifier of an asynchronous gateway/persistence job.
    JobId
);
u64_id!(
    /// Identifier of a frame or trace subscription within a session.
    SubscriptionId
);
u64_id!(
    /// Identifier of a debugger breakpoint within a session.
    BreakpointId
);

mod commands;
mod envelope;
mod queries;
mod refs;

pub use commands::*;
pub use envelope::*;
pub use queries::*;
pub use refs::*;

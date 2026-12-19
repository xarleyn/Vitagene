//! GPUI rendering and desktop wiring for the Checkpoints / Timeline panel
//! (VIT-80). Transport requests go through `SimBridge`; state updates are
//! pure and deterministic in [`crate::checkpoints`].
#[allow(unused_imports)]
use super::*;
use crate::checkpoints::{
    CHECKPOINT_PAGE_LIMIT, CheckpointFocus, CheckpointOperation, LastCheckpointAction,
    SaveMetadata, checkpoint_reason_label, job_state_label,
};
use crate::i18n::{Language, sanitize_display, tr};
use crate::sim_bridge::QueryReply;
use std::time::Instant;
use vitagene_protocol::sim::{
    CheckpointSummaryV1, JobStateV1, SimErrorCode, SimErrorV1, SimReplyResultV1,
};
use vitagene_protocol::{BranchId, CheckpointId, CheckpointReason};
mod actions;
mod overlay;
mod render;
#[allow(unused_imports)]
use actions::*;
#[allow(unused_imports)]
use overlay::*;
#[allow(unused_imports)]
use render::*;

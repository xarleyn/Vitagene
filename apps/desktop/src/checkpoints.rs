//! Desktop checkpoint/branch browser state (VIT-80).
//!
//! Pure, deterministic UI state over the protocol `Save`/`Restore`/`Fork` +
//! `GetJob`/`GetCheckpoints`/`GetCheckpoint` surface. Nothing here talks to the
//! simulation directly: correlated requests are issued through `SimBridge` and
//! replies are fed back into these handlers. The state never fabricates a
//! checkpoint, a `Saved` confirmation (only after a `Committed` job) or a
//! `Paused`/`Running` transition (the desktop derives that from host frames and
//! bridge status).
use crate::i18n::{Language, sanitize_display, tr};
use crate::sim_bridge::CheckpointSupport;
use std::time::{Duration, Instant};
use vitagene_protocol::sim::{
    CheckpointListV1, CheckpointSummaryV1, ForkCommandV1, ForkResultV1, JobId, JobStateV1,
    JobStatusV1, RestoreCommandV1, RestoreResultV1, SIM_MAX_LABEL_BYTES, SaveCommandV1,
    SimErrorCode, SimErrorV1, SimState,
};
use vitagene_protocol::{BranchId, CheckpointId, CheckpointReason, WorldId};
mod jobs;
mod list_and_save;
mod model;
mod restore_fork;
#[allow(unused_imports)]
use jobs::*;
#[allow(unused_imports)]
use list_and_save::*;
#[allow(unused_imports)]
pub(crate) use model::CHECKPOINT_PAGE_LIMIT;
#[allow(unused_imports)]
pub(crate) use model::CheckpointError;
#[allow(unused_imports)]
pub(crate) use model::CheckpointFocus;
#[allow(unused_imports)]
pub(crate) use model::CheckpointOperation;
#[allow(unused_imports)]
pub(crate) use model::CheckpointsState;
#[allow(unused_imports)]
pub(crate) use model::JOB_POLL_INTERVAL;
#[allow(unused_imports)]
pub(crate) use model::KnownBranch;
#[allow(unused_imports)]
pub(crate) use model::LastCheckpointAction;
#[allow(unused_imports)]
pub(crate) use model::MAX_BRANCH_NAME_BYTES;
#[allow(unused_imports)]
pub(crate) use model::MAX_JOB_POLL_ATTEMPTS;
#[allow(unused_imports)]
pub(crate) use model::RefreshIntent;
#[allow(unused_imports)]
pub(crate) use model::SaveDraft;
#[allow(unused_imports)]
pub(crate) use model::SaveJobView;
#[allow(unused_imports)]
pub(crate) use model::SaveMetadata;
#[allow(unused_imports)]
use model::*;
#[allow(unused_imports)]
pub(crate) use restore_fork::checkpoint_reason_label;
#[allow(unused_imports)]
pub(crate) use restore_fork::job_state_label;
#[allow(unused_imports)]
use restore_fork::*;

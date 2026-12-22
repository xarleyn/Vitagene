//! Protocol-typed simulation bridge between the GPUI desktop and a frame
//! source ([`SchedulerBackend`] over the real `vitagene-scheduler` host, with
//! [`DemoFrameBackend`] kept as an explicit synthetic fallback/tests).
//!
//! # Boundary
//! - The bridge speaks protocol DTOs from `vitagene_protocol::sim`
//!   ([`SimFrameV1`], [`SimCommandV1`], [`SimQueryV1`], [`SimErrorV1`], ...),
//!   never simulation internals.
//! - A worker thread owns the [`FrameSource`]. The UI sends protocol-typed
//!   commands/queries through a bounded `std::sync::mpsc::sync_channel`, and
//!   drains a single latest-frame slot (`Arc<SimFrameV1>`) on animation frames.
//! - Frames are validated for protocol shape, world/branch/epoch identity,
//!   monotonic `frame_id`/`revision`/`tick`, and latched as the latest full
//!   frame. Unread frames are coalesced; gaps are reported explicitly as
//!   [`FrameGapEventV1`] on delivery and counted in [`BridgeStatus`].
//! - `Delta` frames are rejected by protocol validation (v1 is Full-only).
//!
//! # Honest current state
//! [`SchedulerBackend`] wraps [`SimHost`] over the deterministic headless core
//! (`Simulation` with the embedded G0 phototroph) and forwards protocol
//! commands/queries to it. [`DemoFrameBackend`] remains available only behind
//! the explicit `spawn_demo*` entry points for tests/fallback and is labelled
//! `"SYNTHETIC DEMO"`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use vitagene_persistence::{
    CheckpointStatus, IdempotencyRecord, ImportCollisionPolicy, ImportHeadPolicy, PolicyGrantQuery,
    ProvenanceFilter, ProvenanceRecordRow, QuotaAccount, QuotaLedgerEntry, ResearchArtifact,
    ResearchJob, StoredApproval, StoredPolicyGrant, StoredProposal, WorldRepository, read_vgs_file,
};
use vitagene_protocol::sim::{
    BreakpointId, BreakpointSpecV1, ControlStateV1, DisassembleGenomeQueryV1, ForkCommandV1,
    FrameGapEventV1, FrameKindV1, FrameSubscriptionV1, GenomeRefV1, GetCellQueryV1,
    GetCheckpointQueryV1, GetCheckpointsQueryV1, GetGenomeQueryV1, GetJobQueryV1, GetTraceQueryV1,
    JobId, KeyframeResultV1, PageRequestV1, RemoveBreakpointCommandV1, RequestKeyframeCommandV1,
    RestoreCommandV1, SIM_DEFAULT_FRAME_RATE_HZ, SIM_MAX_FRAME_RATE_HZ, SaveCommandV1,
    SetBreakpointCommandV1, SetSpeedCommandV1, SimCommandV1, SimErrorCode, SimErrorV1,
    SimEventPayloadV1, SimEventV1, SimFrameV1, SimQueryV1, SimReplyBodyV1, SimReplyResultV1,
    SimReplyV1, SimRequestV1, SimState, SimStatus, SnapshotRefV1, SpeedResultV1, StepCommandV1,
    StepResultV1, StepStopReasonV1, SubscribeFramesCommandV1, SubscribeTraceCommandV1,
    SubscriptionId, TraceFilterV1, UnsubscribeTraceCommandV1,
};
use vitagene_protocol::sim_v2::{
    ActorId, ApprovalId, ApproveProposalV1, IdempotencyKey, InterventionProposalV1, ProposalId,
    ProvenanceKindV1, SimV2ErrorCode, SimV2ErrorV1, SimV2ExtensionCode, SimV2Reply,
    SimV2ReplyBodyV1, SimV2Request, SimV2RequestPayloadV1, SkillRefV1,
};
use vitagene_protocol::sim_v2_queries::{
    AnalyticsViewV1, BranchesViewV1, CellVmViewV1, CompareLineageGenomesQueryV1,
    EvaluateLineagePromotersQueryV1, FieldTileRangeV1, FieldTilesResultV1, GetAnalyticsQueryV1,
    GetBranchesQueryV1, GetCellVmQueryV1, GetFieldQueryV1, GetLineageHeadQueryV1,
    GetLineageJournalQueryV1, GetLineageMapQueryV1, GetLineageQueryV1,
    GetLineageRelationshipQueryV1, GetMilestonesQueryV1, GetOrganismQueryV1, GetPhenotypeQueryV1,
    GetPhenotypeTableQueryV1, GetTraceV2QueryV1, LeaderboardPageV1, LineageGenomeComparisonViewV1,
    LineageHeadViewV1, LineageJournalViewV1, LineageMapViewV1, LineagePromoterEvaluationViewV1,
    LineageRelationshipViewV1, LineageViewV1, MilestonesResultV1, OrganismViewV1,
    PhenotypeResultV1, PhenotypeTableV1, PhenotypeTargetV1, SIM_V2_QUERY_PROTOCOL_MAJOR,
    SimV2QueryMessage, SimV2QueryPayloadV1, SimV2QueryReply, SimV2QueryReplyBodyV1,
    SimV2QueryRequest, SimV2QueryResultV1, TracePageV2,
};
use vitagene_protocol::vgs::VgsLimits;
use vitagene_protocol::{
    BranchId, CheckpointId, CheckpointReason, Digest, V1_SCHEMA_VERSION, WorldId,
};
use vitagene_scheduler::SimHost;
use vitagene_scheduler::host::FramePublicationStats;
pub(crate) use vitagene_scheduler::{GasFailure, GasRegion, GasReport, host::LocalObservations};

use crate::demo_world::{DEMO_TICK_HZ, DemoWorld};

mod bridge;
mod bridge_v2;
mod config;
mod demo_backend;
mod repository_queries;
mod scheduler_backend;
mod shared;
mod types;
mod v2_model;
mod worker;
#[allow(unused_imports)]
use bridge::*;
#[allow(unused_imports)]
use bridge_v2::*;
#[allow(unused_imports)]
pub(crate) use config::BridgeCommand;
#[allow(unused_imports)]
pub(crate) use config::CheckpointSupport;
#[allow(unused_imports)]
pub(crate) use config::CommandOutcome;
#[allow(unused_imports)]
pub(crate) use config::DEFAULT_COMMAND_QUEUE_CAPACITY;
#[allow(unused_imports)]
pub(crate) use config::DEFAULT_FRAME_RATE_HZ;
#[allow(unused_imports)]
pub(crate) use config::MAX_DEMO_TICKS_PER_POLL;
#[allow(unused_imports)]
pub(crate) use config::PendingFlags;
#[allow(unused_imports)]
pub(crate) use config::SPEED_PRESETS;
#[allow(unused_imports)]
pub(crate) use config::V2QueryMode;
#[allow(unused_imports)]
pub(crate) use config::format_speed;
#[allow(unused_imports)]
use config::*;
#[allow(unused_imports)]
pub(crate) use demo_backend::DemoFrameBackend;
#[allow(unused_imports)]
use demo_backend::*;
#[allow(unused_imports)]
use repository_queries::*;
#[allow(unused_imports)]
pub(crate) use scheduler_backend::SCHEDULER_SOURCE_LABEL;
#[allow(unused_imports)]
pub(crate) use scheduler_backend::SchedulerBackend;
#[allow(unused_imports)]
pub(crate) use scheduler_backend::default_repository_dir;
#[allow(unused_imports)]
use scheduler_backend::*;
#[allow(unused_imports)]
pub(crate) use shared::MAX_VFX_EVENTS;
#[allow(unused_imports)]
use shared::*;
#[allow(unused_imports)]
pub(crate) use types::BridgeConfig;
#[allow(unused_imports)]
pub(crate) use types::BridgeNotice;
#[allow(unused_imports)]
pub(crate) use types::BridgeStatus;
#[allow(unused_imports)]
pub(crate) use types::CheckpointReply;
#[allow(unused_imports)]
pub(crate) use types::DebugReply;
#[allow(unused_imports)]
pub(crate) use types::FrameContext;
#[allow(unused_imports)]
pub(crate) use types::FrameDelivery;
#[allow(unused_imports)]
pub(crate) use types::FrameRejection;
#[allow(unused_imports)]
pub(crate) use types::FrameSource;
#[allow(unused_imports)]
pub(crate) use types::QueryReply;
#[allow(unused_imports)]
pub(crate) use types::SourceOutput;
#[allow(unused_imports)]
pub(crate) use types::StaleReason;
#[allow(unused_imports)]
pub(crate) use types::VfxEventBatch;
#[allow(unused_imports)]
use types::*;
#[allow(unused_imports)]
pub(crate) use v2_model::AI_ACTIVITY_APPROVAL_MAX_IDS;
#[allow(unused_imports)]
pub(crate) use v2_model::AI_ACTIVITY_PROVENANCE_MAX_LIMIT;
#[allow(unused_imports)]
pub(crate) use v2_model::AI_ACTIVITY_QUOTA_MAX_ACCOUNTS;
#[allow(unused_imports)]
pub(crate) use v2_model::AI_ACTIVITY_RESEARCH_MAX_IDS;
#[allow(unused_imports)]
pub(crate) use v2_model::AiActivityApprovals;
#[allow(unused_imports)]
pub(crate) use v2_model::AiActivityOp;
#[allow(unused_imports)]
pub(crate) use v2_model::AiActivityProvenancePage;
#[allow(unused_imports)]
pub(crate) use v2_model::AiActivityProvenanceQuery;
#[allow(unused_imports)]
pub(crate) use v2_model::AiActivityQuotaAccount;
#[allow(unused_imports)]
pub(crate) use v2_model::AiActivityQuotaSnapshot;
#[allow(unused_imports)]
pub(crate) use v2_model::AiActivityResearchJob;
#[allow(unused_imports)]
pub(crate) use v2_model::AiActivityResearchMetadata;
#[allow(unused_imports)]
pub(crate) use v2_model::AiActivityResult;
#[allow(unused_imports)]
pub(crate) use v2_model::CatalogQuotaPressure;
#[allow(unused_imports)]
pub(crate) use v2_model::V2AdminOp;
#[allow(unused_imports)]
pub(crate) use v2_model::V2BridgeError;
#[allow(unused_imports)]
pub(crate) use v2_model::V2BridgeResult;
#[allow(unused_imports)]
pub(crate) use v2_model::V2Reply;
#[allow(unused_imports)]
pub(crate) use v2_model::VgsExportPreview;
#[allow(unused_imports)]
pub(crate) use v2_model::VgsImportPreview;
#[allow(unused_imports)]
pub(crate) use v2_model::VgsPreviewBranch;
#[allow(unused_imports)]
pub(crate) use v2_model::VgsPreviewBranchAction;
#[allow(unused_imports)]
pub(crate) use v2_model::VgsPreviewCheckpoint;
#[allow(unused_imports)]
pub(crate) use v2_model::VgsPreviewCheckpointAction;
#[allow(unused_imports)]
pub(crate) use v2_model::VgsPreviewExportRoot;
#[allow(unused_imports)]
pub(crate) use v2_model::WorldCatalogBranch;
#[allow(unused_imports)]
pub(crate) use v2_model::WorldCatalogCheckpoint;
#[allow(unused_imports)]
pub(crate) use v2_model::WorldCatalogSnapshot;
#[allow(unused_imports)]
pub(crate) use v2_model::WorldCatalogUsage;
#[allow(unused_imports)]
pub(crate) use v2_model::WorldCorruptObject;
#[allow(unused_imports)]
pub(crate) use v2_model::WorldDiagnosticsOp;
#[allow(unused_imports)]
pub(crate) use v2_model::WorldVerifyReport;
#[allow(unused_imports)]
use v2_model::*;
#[allow(unused_imports)]
pub(crate) use worker::SimBridge;
#[allow(unused_imports)]
use worker::*;

#[cfg(test)]
#[path = "../tests/unit/sim_bridge_debugger_bridge_tests.rs"]
mod debugger_bridge_tests;
#[cfg(test)]
#[path = "../tests/unit/gas_bridge_tests.rs"]
mod gas_bridge_tests;
#[cfg(test)]
#[path = "../tests/unit/nexus_bridge_tests.rs"]
mod nexus_bridge_tests;
#[cfg(test)]
#[path = "../tests/unit/sim_bridge_inline_tests.rs"]
mod tests;

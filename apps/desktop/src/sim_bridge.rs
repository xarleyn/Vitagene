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
    SetBreakpointCommandV1, SetSpeedCommandV1, SimCommandV1, SimErrorCode, SimErrorV1, SimEventV1,
    SimFrameV1, SimQueryV1, SimReplyBodyV1, SimReplyResultV1, SimReplyV1, SimRequestV1, SimState,
    SimStatus, SnapshotRefV1, SpeedResultV1, StepCommandV1, StepResultV1, StepStopReasonV1,
    SubscribeFramesCommandV1, SubscribeTraceCommandV1, SubscriptionId, TraceFilterV1,
    UnsubscribeTraceCommandV1,
};
use vitagene_protocol::sim_v2::{
    ActorId, ApprovalId, ApproveProposalV1, IdempotencyKey, InterventionProposalV1, ProposalId,
    ProvenanceKindV1, SimV2ErrorCode, SimV2ErrorV1, SimV2ExtensionCode, SimV2Reply,
    SimV2ReplyBodyV1, SimV2Request, SimV2RequestPayloadV1, SkillRefV1,
};
use vitagene_protocol::sim_v2_queries::{
    AnalyticsViewV1, BranchesViewV1, CellVmViewV1, FieldTileRangeV1, FieldTilesResultV1,
    GetAnalyticsQueryV1, GetBranchesQueryV1, GetCellVmQueryV1, GetFieldQueryV1, GetLineageQueryV1,
    GetMilestonesQueryV1, GetOrganismQueryV1, GetTraceV2QueryV1, LineageViewV1, MilestonesResultV1,
    OrganismViewV1, SIM_V2_QUERY_PROTOCOL_MAJOR, SIM_V2_QUERY_PROTOCOL_MINOR, SimV2QueryMessage,
    SimV2QueryPayloadV1, SimV2QueryReply, SimV2QueryReplyBodyV1, SimV2QueryRequest,
    SimV2QueryResultV1, TracePageV2,
};
use vitagene_protocol::vgs::VgsLimits;
use vitagene_protocol::{
    BranchId, CheckpointId, CheckpointReason, Digest, V1_SCHEMA_VERSION, WorldId,
};
use vitagene_scheduler::SimHost;

use crate::demo_world::{DEMO_TICK_HZ, DemoWorld};

/// Default target frame rate for the frame subscription (protocol default 30 Hz).
pub const DEFAULT_FRAME_RATE_HZ: u16 = SIM_DEFAULT_FRAME_RATE_HZ;
/// Default capacity of the UI -> worker command queue.
pub const DEFAULT_COMMAND_QUEUE_CAPACITY: usize = 64;
/// Maximum commands the demo backend advances in one poll (catch-up bound).
pub const MAX_DEMO_TICKS_PER_POLL: u64 = 64;
/// Rational speed presets documented for v1 (`1/8` .. `32/1`; no `Max`).
pub const SPEED_PRESETS: &[(u32, u32, &str)] = &[
    (1, 8, "1/8×"),
    (1, 4, "1/4×"),
    (1, 2, "1/2×"),
    (1, 1, "1×"),
    (2, 1, "2×"),
    (4, 1, "4×"),
    (8, 1, "8×"),
    (16, 1, "16×"),
    (32, 1, "32×"),
];

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn sim_error(code: SimErrorCode, retryable: bool, detail: impl Into<String>) -> SimErrorV1 {
    SimErrorV1 {
        code,
        retryable,
        detail: detail.into(),
    }
}

/// Formats a rational speed for compact UI labels.
pub fn format_speed(numerator: u32, denominator: u32) -> String {
    if denominator == 1 {
        format!("{numerator}×")
    } else if numerator == 1 {
        format!("1/{denominator}×")
    } else {
        format!("{numerator}/{denominator}×")
    }
}

/// Pending confirmation flags shown by the UI while a command is in flight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PendingFlags {
    pub starting: bool,
    pub pausing: bool,
    pub stepping: bool,
    pub resyncing: bool,
}

impl PendingFlags {
    pub fn any(self) -> bool {
        self.starting || self.pausing || self.stepping || self.resyncing
    }

    /// Short label for the active pending confirmation, if any.
    pub fn label(self) -> Option<&'static str> {
        if self.pausing {
            Some("PAUSING…")
        } else if self.starting {
            Some("STARTING…")
        } else if self.stepping {
            Some("STEPPING…")
        } else if self.resyncing {
            Some("RESYNCING…")
        } else {
            None
        }
    }
}

/// Result of submitting a command to the bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandOutcome {
    /// Command entered the bounded worker queue.
    Queued,
    /// Ignored because a transition is already awaiting confirmation.
    IgnoredPending,
    /// Protocol no-op in the current state (e.g. `Play` while `Running`).
    IgnoredNoOp,
}

/// Whether the attached frame source has a checkpoint repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckpointSupport {
    /// Real `WorldRepository` opened for Save/Restore/Fork/checkpoint queries.
    Available { directory: String },
    /// No repository attached (synthetic demo, host-without-repo, or catalog
    /// open failure). The detail is an honest reason shown in the UI.
    Unavailable(String),
}
impl CheckpointSupport {
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available { .. })
    }
    pub fn unavailable_reason(&self) -> Option<&str> {
        match self {
            Self::Available { .. } => None,
            Self::Unavailable(reason) => Some(reason),
        }
    }
}
/// Protocol-typed control commands/queries accepted by [`SimBridge`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeCommand {
    Play,
    Pause,
    Step(StepCommandV1),
    SetSpeed(SetSpeedCommandV1),
    RequestKeyframe,
    /// Read-only protocol query correlated by the UI-side `request_id`.
    Query {
        request_id: u128,
        query: SimQueryV1,
    },
    /// Debugger session command (trace subscribe/unsubscribe, breakpoints)
    /// correlated by the UI-side `request_id`.
    DebugCommand {
        request_id: u128,
        command: SimCommandV1,
    },
    /// Checkpoint command (`Save`/`Restore`/`Fork`) correlated by `request_id`.
    CheckpointCommand {
        request_id: u128,
        command: SimCommandV1,
    },
    /// Untrusted protocol-v2 request (`ProposeIntervention`/`ExecuteIntervention`
    /// or an untrusted `ApproveProposal` which the host rejects). Correlated by
    /// `request_id`.
    V2Request {
        request_id: u128,
        claimed_actor: ActorId,
        skill: Option<SkillRefV1>,
        payload: SimV2RequestPayloadV1,
    },
    /// Read-only protocol v2.1 query (`SimV2QueryPayloadV1`) correlated by the
    /// client-generated `request_id`. The source builds the canonical
    /// `SimV2QueryRequest` envelope around the payload snapshot.
    V2Query {
        request_id: u128,
        payload: SimV2QueryPayloadV1,
    },
    /// Dedicated local trusted-UI approval path. Only
    /// [`SimBridge::v2_trusted_approve`] may enqueue this variant; the generic
    /// [`SimBridge::command`] path rejects it.
    V2TrustedApprove {
        request_id: u128,
        request: Box<ApproveProposalV1>,
    },
    /// Local review/admin sidecar operation (policy, proposals, approvals,
    /// provenance, quotas, idempotency). Correlated by `request_id`.
    V2Admin {
        request_id: u128,
        op: V2AdminOp,
    },
    Shutdown,
}

/// Local-only review/admin protocol-v2 sidecar operations exposed to the
/// desktop UI. These never mutate the simulation world.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V2AdminOp {
    GetProposal(ProposalId),
    GetProposalPayload(ProposalId),
    ListProposals,
    RevokeProposal(ProposalId),
    GetApproval(ApprovalId),
    RevokeApproval(ApprovalId),
    QueryProvenance(ProvenanceFilter),
    GetProvenance(i64),
    ListCapabilities(PolicyGrantQuery),
    GrantCapabilityForActor {
        actor: ActorId,
        capability: String,
        expires_at_tick: u64,
        max_uses: Option<u64>,
    },
    RevokeCapability(String),
    #[allow(dead_code)]
    SetQuotaLimits {
        scope: String,
        unit: String,
        soft_limit: Option<u64>,
        hard_limit: Option<u64>,
    },
    GetQuotaAccount {
        scope: String,
        unit: String,
    },
    GetIdempotency(IdempotencyKey),
    /// Read-only World Browser repository diagnostics (VIT-71).
    WorldDiagnostics(WorldDiagnosticsOp),
    /// Read-only AI Activity/provenance sidecar queries (VIT-73).
    AiActivity(AiActivityOp),
}

/// Read-only AI Activity / provenance sidecar operation (VIT-73).
///
/// Executed on the bridge worker against the repository handle already opened
/// for diagnostics; every variant uses read-only catalog APIs and never
/// mutates the world, manifests, `state_hash` or checkpoint catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiActivityOp {
    /// Filtered, paginated immutable provenance rows (newest/oldest from
    /// persistence order, `approval_id` and `kind` filtered before paging).
    QueryProvenance(AiActivityProvenanceQuery),
    /// Proposal metadata for the given world/branch.
    ListProposals {
        world_id: WorldId,
        branch_id: BranchId,
    },
    /// Canonical stored proposal payload for trusted-UI diff review.
    GetProposalPayload(ProposalId),
    /// Stored approval metadata for known approval ids. Persistence has no
    /// enumeration API, so callers supply ids from provenance/session; missing
    /// ids are reported explicitly rather than invented.
    GetApprovals { ids: Vec<ApprovalId> },
    /// Policy/capability grants for a world/branch (all actors).
    ListPolicyGrants {
        world_id: WorldId,
        branch_id: BranchId,
        include_inactive: bool,
    },
    /// Research job/artifact metadata for known job ids (metadata only, never
    /// artifact bytes). Persistence has no job enumeration API.
    ResearchMetadata { job_ids: Vec<String> },
    /// Quota account + append-only ledger entries for explicit (scope, unit)
    /// pairs.
    QuotaSnapshot { accounts: Vec<(String, String)> },
}

/// Maximum rows returned by one provenance page request.
pub const AI_ACTIVITY_PROVENANCE_MAX_LIMIT: u32 = 200;
/// Maximum approval ids resolved in one read-only call.
pub const AI_ACTIVITY_APPROVAL_MAX_IDS: usize = 128;
/// Maximum research job ids resolved in one read-only call.
pub const AI_ACTIVITY_RESEARCH_MAX_IDS: usize = 64;
/// Maximum quota accounts resolved in one read-only call.
pub const AI_ACTIVITY_QUOTA_MAX_ACCOUNTS: usize = 32;

/// Filter + paging request for read-only provenance rows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AiActivityProvenanceQuery {
    pub world_id: Option<WorldId>,
    pub branch_id: Option<BranchId>,
    pub tick_min: Option<u64>,
    pub tick_max: Option<u64>,
    pub proposal_id: Option<ProposalId>,
    pub approval_id: Option<ApprovalId>,
    pub actor_id: Option<String>,
    pub kind: Option<ProvenanceKindV1>,
    pub offset: u32,
    pub limit: u32,
}

/// Paginated provenance page returned by [`AiActivityOp::QueryProvenance`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiActivityProvenancePage {
    pub rows: Vec<ProvenanceRecordRow>,
    pub total_matched: usize,
    pub offset: usize,
    pub limit: usize,
    pub has_more: bool,
}

/// Approval metadata lookup result (found rows plus ids not found).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiActivityApprovals {
    pub approvals: Vec<StoredApproval>,
    pub missing: Vec<ApprovalId>,
}

/// Research job metadata plus its artifact metadata (hashes/sizes, no bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiActivityResearchJob {
    pub job: ResearchJob,
    pub artifacts: Vec<ResearchArtifact>,
}

/// Research metadata lookup result (found jobs plus unknown ids).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiActivityResearchMetadata {
    pub jobs: Vec<AiActivityResearchJob>,
    pub missing: Vec<String>,
}

/// Quota account current totals plus read-only ledger rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiActivityQuotaAccount {
    pub account: QuotaAccount,
    pub ledger: Vec<QuotaLedgerEntry>,
}

/// Quota snapshot result for explicit account pairs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiActivityQuotaSnapshot {
    pub accounts: Vec<AiActivityQuotaAccount>,
}

/// Typed result of a read-only AI Activity sidecar operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiActivityResult {
    Provenance(AiActivityProvenancePage),
    Proposals(Vec<StoredProposal>),
    ProposalPayload(Box<InterventionProposalV1>),
    Approvals(AiActivityApprovals),
    PolicyGrants(Vec<StoredPolicyGrant>),
    Research(AiActivityResearchMetadata),
    Quota(AiActivityQuotaSnapshot),
}

/// Read-only repository diagnostics for the World Browser / Lineage Explorer
/// (VIT-71). Executed on the bridge worker against the repository directory
/// already opened for checkpoints (a second read-only catalog/CAS handle); the
/// preview operations validate and compute collision outcomes without calling
/// any mutating persistence API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorldDiagnosticsOp {
    /// Catalog branches + checkpoints (with tags/pins) + storage usage/dedup.
    CatalogSnapshot,
    /// Quick (`full = false`) or full (`full = true`) `WorldRepository::verify`.
    Verify { full: bool },
    /// Stage 1 of `.vgs` import: read + validate a container and predict the
    /// catalog outcome for the chosen collision/head policy. Never mutates.
    PreviewVgsImport {
        path: String,
        collision_policy: ImportCollisionPolicy,
        head_policy: ImportHeadPolicy,
    },
    /// Stage 1 of `.vgs` export: validate selected roots, closure size and
    /// output-path collision without writing a file. Apply stays unavailable.
    PreviewVgsExport {
        checkpoint_ids: Vec<CheckpointId>,
        output_path: String,
    },
}

/// Branch row projected from the persistence catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldCatalogBranch {
    pub branch_id: BranchId,
    pub name: String,
    pub head_checkpoint_id: Option<CheckpointId>,
    pub fork_checkpoint_id: Option<CheckpointId>,
    pub created_at: i64,
}

/// Checkpoint row projected from the persistence catalog (with tags/pins).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldCatalogCheckpoint {
    pub checkpoint_id: CheckpointId,
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub parent_checkpoint_id: Option<CheckpointId>,
    pub tick: u64,
    pub created_at: i64,
    pub state_hash: Digest,
    pub committed: bool,
    pub pinned: bool,
    pub tags: Vec<String>,
    pub reasons: Vec<CheckpointReason>,
    pub manifest_ok: bool,
    pub manifest_error: Option<String>,
}

/// Storage accounting and dedup ratios projected from `StorageUsage`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldCatalogUsage {
    pub logical_bytes: u64,
    pub unique_raw_bytes: u64,
    pub shared_bytes: u64,
    pub physical_object_bytes: u64,
    pub catalog_bytes: u64,
    pub staging_bytes: u64,
    pub overhead_bytes: u64,
    pub physical_bytes: u64,
    pub object_count: u64,
    pub checkpoint_count: u64,
    pub pruned_checkpoint_count: u64,
    /// `logical_bytes / unique_raw_bytes` stored as fixed Q16.16 integer
    /// (65536 = 1.0; mirrors persistence's 1.0 when both are zero).
    pub dedup_ratio_q16_16: u64,
    /// `logical_bytes / physical_bytes` Q16.16 (0 when physical is zero).
    pub storage_ratio_q16_16: u64,
    pub soft_quota_bytes: u64,
    pub hard_quota_bytes: u64,
    pub pressure: CatalogQuotaPressure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogQuotaPressure {
    Ok,
    SoftExceeded,
    HardExceeded,
}

/// Catalog-level diagnostics snapshot (read-only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldCatalogSnapshot {
    pub directory: String,
    pub world_id: Option<WorldId>,
    pub branches: Vec<WorldCatalogBranch>,
    pub checkpoints: Vec<WorldCatalogCheckpoint>,
    pub usage: WorldCatalogUsage,
    pub catalog_issues: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldCorruptObject {
    pub digest: Digest,
    pub reason: String,
}

/// Read-only quick/full verify result projected from `VerifyReport`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldVerifyReport {
    pub full: bool,
    pub ok: bool,
    pub objects_checked: u64,
    pub checkpoints_checked: u64,
    pub missing_objects: Vec<Digest>,
    pub corrupt_objects: Vec<WorldCorruptObject>,
    pub catalog_issues: Vec<String>,
    pub closure_issues: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VgsPreviewCheckpointAction {
    Insert,
    SkipIdentical,
    Conflict,
    PrunedConflict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VgsPreviewCheckpoint {
    pub checkpoint_id: Option<CheckpointId>,
    pub tick: u64,
    pub branch_id: Option<BranchId>,
    pub snapshot_schema_version: u16,
    pub existing: bool,
    pub action: VgsPreviewCheckpointAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VgsPreviewBranchAction {
    Create,
    SkipExisting,
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VgsPreviewBranch {
    pub branch_id: BranchId,
    pub name: String,
    pub root_checkpoint_id: Option<CheckpointId>,
    pub action: VgsPreviewBranchAction,
    pub head_would_update: bool,
}

/// Staged `.vgs` import preview (validation + collision policy, no mutation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VgsImportPreview {
    pub path: String,
    pub validation_ok: bool,
    pub validation_error: Option<String>,
    pub container_bytes: u64,
    pub root_count: usize,
    pub object_count: usize,
    pub decompressed_bytes: u64,
    pub world_id: Option<WorldId>,
    pub schema_versions: Vec<u16>,
    pub checkpoints: Vec<VgsPreviewCheckpoint>,
    pub branches: Vec<VgsPreviewBranch>,
    pub collision_policy: ImportCollisionPolicy,
    pub head_policy: ImportHeadPolicy,
    pub conflicts: Vec<String>,
    pub would_reject: bool,
    pub would_insert_checkpoints: usize,
    pub would_skip_checkpoints: usize,
    pub would_create_branches: usize,
    pub would_update_heads: usize,
    /// Honest apply capability: staged apply is not wired in this build.
    pub apply_available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VgsPreviewExportRoot {
    pub checkpoint_id: CheckpointId,
    pub branch_id: BranchId,
    pub tick: u64,
    pub snapshot_schema_version: u16,
    pub v1_supported: bool,
}

/// Staged `.vgs` export preview (closure/path collision, no file write).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VgsExportPreview {
    pub output_path: String,
    pub validation_ok: bool,
    pub errors: Vec<String>,
    pub root_count: usize,
    pub object_count: usize,
    pub roots: Vec<VgsPreviewExportRoot>,
    pub output_exists: bool,
    /// Honest apply capability: export file writing is not wired in this build.
    pub apply_available: bool,
}

/// Typed protocol-v2 error surfaced to the desktop UI. Host-level failures
/// carry the v1 [`SimErrorV1`] while domain rejections/query failures carry
/// the protocol [`SimV2ErrorV1`] so the UI can distinguish policy/busy/
/// approval/idempotency/checkpoint outcomes without string matching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V2BridgeError {
    Sim(SimErrorV1),
    V2(SimV2ErrorV1),
}

impl V2BridgeError {
    pub fn code_name(&self) -> String {
        match self {
            V2BridgeError::Sim(error) => error.code.name().to_string(),
            V2BridgeError::V2(error) => error.code.to_string(),
        }
    }

    pub fn detail(&self) -> &str {
        match self {
            V2BridgeError::Sim(error) => &error.detail,
            V2BridgeError::V2(error) => &error.detail,
        }
    }

    pub fn retryable(&self) -> bool {
        match self {
            V2BridgeError::Sim(error) => error.retryable,
            V2BridgeError::V2(error) => error.retryable,
        }
    }

    pub fn is_core(&self, code: SimErrorCode) -> bool {
        match self {
            V2BridgeError::Sim(error) => error.code == code,
            V2BridgeError::V2(error) => error.code == SimV2ErrorCode::Core(code),
        }
    }

    pub fn is_extension(&self, code: SimV2ExtensionCode) -> bool {
        matches!(
            self,
            V2BridgeError::V2(error) if error.code == SimV2ErrorCode::Extension(code)
        )
    }

    pub fn is_policy_denied(&self) -> bool {
        self.is_core(SimErrorCode::InvalidState) && self.detail().contains("policy denied")
    }
}

impl From<SimErrorV1> for V2BridgeError {
    fn from(error: SimErrorV1) -> Self {
        Self::Sim(error)
    }
}

impl From<SimV2ErrorV1> for V2BridgeError {
    fn from(error: SimV2ErrorV1) -> Self {
        Self::V2(error)
    }
}

/// Result payloads correlated to a queued protocol-v2 operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V2BridgeResult {
    /// Full host v2 reply for `V2Request`/`V2TrustedApprove` (success bodies).
    Host(Box<SimV2Reply>),
    Proposal(Box<StoredProposal>),
    ProposalPayload(Box<InterventionProposalV1>),
    Proposals(Vec<StoredProposal>),
    Approval(Box<StoredApproval>),
    Provenance(Vec<ProvenanceRecordRow>),
    ProvenanceRow(Box<ProvenanceRecordRow>),
    Capabilities(Vec<StoredPolicyGrant>),
    Grant(Box<StoredPolicyGrant>),
    Ack,
    Quota(Box<QuotaAccount>),
    Idempotency(Option<Box<IdempotencyRecord>>),
    /// Decoded v2.1 query views (VIT-54/81) used by Timeline/Analytics/
    /// Milestones/Event Log panels.
    Analytics(Box<AnalyticsViewV1>),
    Milestones(Box<MilestonesResultV1>),
    Lineage(Box<LineageViewV1>),
    Branches(Box<BranchesViewV1>),
    Organism(Box<OrganismViewV1>),
    FieldTiles(Box<FieldTilesResultV1>),
    /// `GetCellVm` (0x4001) GeneVM state snapshot (desktop debugger v2.1).
    CellVm(Box<CellVmViewV1>),
    /// `GetTraceV2` (0x4008) bound trace page (desktop debugger v2.1).
    TraceV2(Box<TracePageV2>),
    /// Raw validated v2.1 query reply for result variants without a dedicated
    /// bridge projection (or an empty successful body).
    V2Query(Box<SimV2QueryReply>),
    /// World Browser read-only repository diagnostics (VIT-71).
    WorldCatalog(Box<WorldCatalogSnapshot>),
    WorldVerify(Box<WorldVerifyReport>),
    VgsImportPreview(Box<VgsImportPreview>),
    VgsExportPreview(Box<VgsExportPreview>),
    /// AI Activity / provenance read-only sidecar query result (VIT-73).
    AiActivity(Box<AiActivityResult>),
}

/// Correlated reply to a queued protocol-v2 request or admin operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V2Reply {
    pub request_id: u128,
    pub result: Result<V2BridgeResult, V2BridgeError>,
}

/// Bridge worker configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeConfig {
    /// Subscription frame rate cap (`1..=240`, default 30).
    pub frame_rate_hz: u16,
    /// Bounded UI -> worker command queue capacity (minimum 1).
    pub command_queue_capacity: usize,
    /// Checkpoint repository directory. `None` uses the per-user default
    /// ([`default_repository_dir`]); `Some(path)` is used by tests/custom
    /// launches. The directory is opened as a `WorldRepository`.
    pub repository_path: Option<PathBuf>,
}

impl Default for BridgeConfig {
    fn default() -> Self {
        Self {
            frame_rate_hz: DEFAULT_FRAME_RATE_HZ,
            command_queue_capacity: DEFAULT_COMMAND_QUEUE_CAPACITY,
            repository_path: None,
        }
    }
}

/// Envelope context carried by every frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameContext {
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub world_epoch: u64,
    pub tick: u64,
    pub revision: u64,
}

impl FrameContext {
    pub fn from_frame(frame: &SimFrameV1) -> Self {
        Self {
            world_id: frame.world_id,
            branch_id: frame.branch_id,
            world_epoch: frame.world_epoch,
            tick: frame.tick,
            revision: frame.revision,
        }
    }
}

/// Why a syntactically valid frame was rejected as stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaleReason {
    WorldIdMismatch,
    BranchIdMismatch,
    EpochMismatch,
    FrameIdNotAdvancing,
    RevisionRegressed,
    TickRegressed,
    TickRevisionMismatch,
}

impl StaleReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::WorldIdMismatch => "world_id mismatch",
            Self::BranchIdMismatch => "branch_id mismatch",
            Self::EpochMismatch => "world_epoch mismatch",
            Self::FrameIdNotAdvancing => "frame_id did not advance",
            Self::RevisionRegressed => "revision regressed",
            Self::TickRegressed => "tick regressed",
            Self::TickRevisionMismatch => "tick/revision mismatch",
        }
    }
}

/// Reason a frame was not latched into the latest-frame slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameRejection {
    Invalid(String),
    Stale {
        reason: StaleReason,
        frame_id: u64,
        tick: u64,
        revision: u64,
    },
}

/// Explicit bridge notices for banners/debugging.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeNotice {
    /// A frame gap reported by the source or detected by the bridge.
    FrameGap(FrameGapEventV1),
    /// A frame with wrong world/branch/epoch or non-monotonic sequence.
    StaleFrame {
        reason: StaleReason,
        frame_id: u64,
        tick: u64,
        revision: u64,
    },
    /// A frame that failed protocol validation.
    InvalidFrame { frame_id: u64, detail: String },
    /// The bridge requested a fresh full keyframe to resynchronize.
    Resync { reason: String, count: u64 },
    /// A command was rejected by the state machine or the source.
    CommandError(SimErrorV1),
    /// An asynchronous source failure (fatal; last valid frame stays visible).
    SourceError(SimErrorV1),
}

/// Point-in-time projection of bridge/worker state for the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeStatus {
    pub source_label: &'static str,
    pub checkpoint_support: CheckpointSupport,
    pub state: SimState,
    pub pending: PendingFlags,
    pub speed_numerator: u32,
    pub speed_denominator: u32,
    pub tick: u64,
    pub revision: u64,
    pub world_id: Option<WorldId>,
    pub branch_id: Option<BranchId>,
    pub world_epoch: Option<u64>,
    pub subscription: Option<FrameSubscriptionV1>,
    pub last_frame_id: Option<u64>,
    pub frames_published: u64,
    pub frames_delivered: u64,
    pub coalesced_frames: u64,
    pub frame_gap_count: u64,
    pub stale_frames: u64,
    pub invalid_frames: u64,
    pub resync_requests: u64,
    pub command_errors: u64,
    pub last_error: Option<SimErrorV1>,
    pub worker_stopped: bool,
}

impl BridgeStatus {
    pub fn pending_any(&self) -> bool {
        self.pending.any()
    }

    /// `Play` is available from `Paused` (or is a no-op in `Running`).
    pub fn can_play(&self) -> bool {
        self.state == SimState::Paused && !self.pending_any()
    }

    /// `Pause` is available from `Running`.
    pub fn can_pause(&self) -> bool {
        self.state == SimState::Running && !self.pending_any()
    }

    /// `Step` is available only from `Paused` with no pending transition.
    pub fn can_step(&self) -> bool {
        self.state == SimState::Paused && !self.pending_any()
    }

    /// `SetSpeed` is allowed in `Paused`/`Running`/`Stepping` (not `Restoring`/`Error`).
    pub fn can_set_speed(&self) -> bool {
        matches!(
            self.state,
            SimState::Paused | SimState::Running | SimState::Stepping
        )
    }

    /// Short state label including pending confirmations.
    pub fn state_label(&self) -> &'static str {
        if let Some(pending) = self.pending.label() {
            return pending;
        }
        match self.state {
            SimState::Paused => "PAUSED",
            SimState::Running => "RUNNING",
            SimState::Stepping => "STEPPING",
            SimState::Restoring => "RESTORING",
            SimState::Error => "ERROR",
        }
    }
}

/// One delivered latest full frame plus any gap relative to the previously
/// delivered frame of the same world/branch/epoch.
#[derive(Debug, Clone)]
pub struct FrameDelivery {
    pub frame: Arc<SimFrameV1>,
    pub gap: Option<FrameGapEventV1>,
}

/// Correlated reply to a queued read-only protocol query.
#[derive(Debug, Clone)]
pub struct QueryReply {
    pub request_id: u128,
    pub result: Result<SimReplyResultV1, SimErrorV1>,
}

/// Correlated reply to a queued debugger command (`None` = empty success
/// body, used by `UnsubscribeTrace` / `RemoveBreakpoint`).
#[derive(Debug, Clone)]
pub struct DebugReply {
    pub request_id: u128,
    pub result: Result<Option<SimReplyResultV1>, SimErrorV1>,
}
/// Correlated reply to a queued checkpoint command (`Save`/`Restore`/`Fork`).
/// `None` represents a protocol `Empty` success body and is surfaced to the
/// caller instead of being guessed into a success payload.
#[derive(Debug, Clone)]
pub struct CheckpointReply {
    pub request_id: u128,
    pub result: Result<Option<SimReplyResultV1>, SimErrorV1>,
}

/// Outputs emitted by a frame source into the bridge worker.
#[allow(dead_code)] // Full protocol-complete seam; non-demo variants are for the future scheduler adapter.
#[derive(Debug, Clone)]
pub enum SourceOutput {
    /// A derived full frame. Validation/sequencing happen in the bridge.
    Frame(SimFrameV1),
    /// Asynchronous control state change (e.g. breakpoint pause).
    Control(ControlStateV1),
    /// Explicit frame-gap report from the source.
    FrameGap(FrameGapEventV1),
    /// Observational scheduler event (`BreakpointHit`, `TraceDropped`, ...).
    Event(SimEventV1),
    /// Asynchronous source error (fatal: bridge enters `Error`, last frame stays).
    Error(SimErrorV1),
}

/// Backend seam: owns frame production and protocol command handling behind
/// [`SimBridge`].
///
/// The bridge worker already performs frame validation, latest-slot
/// coalescing, FrameGap accounting and state projection. A future scheduler
/// adapter should implement this trait by forwarding [`FrameSource::apply_command`]
/// to the real scheduler worker (as protocol requests) and emitting the
/// `SimFrameV1` frames it receives from that worker through `emit`; it must
/// not fabricate frames or duplicate bridge sequencing logic.
pub trait FrameSource: Send {
    /// Short honest label shown in the UI (e.g. `"SYNTHETIC DEMO"`).
    fn label(&self) -> &'static str;

    /// Applies one control command. Immediate resulting frames (keyframe,
    /// step result) may be emitted through `emit`.
    fn apply_command(
        &mut self,
        command: SimCommandV1,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<SimReplyResultV1, SimErrorV1>;

    /// Advances the source by `elapsed` wall time since the last poll and
    /// emits at most one coalesced full frame per poll while running.
    fn poll(&mut self, elapsed: Duration, emit: &mut dyn FnMut(SourceOutput));

    /// Cadence at which the bridge worker drains this source while running.
    ///
    /// Sources that publish frames on their own wall-clock timer (for example
    /// the scheduler host) can ask to be polled faster than the requested
    /// subscription rate so the bridge drains every published frame instead
    /// of racing the producer's timer and reporting spurious `FrameGap`s.
    fn poll_rate_hz(&self, requested_hz: u16) -> u16 {
        requested_hz
    }

    /// Executes one read-only protocol query against committed state.
    fn apply_query(&mut self, query: SimQueryV1) -> Result<SimReplyResultV1, SimErrorV1> {
        let _ = query;
        Err(sim_error(
            SimErrorCode::InvalidState,
            false,
            "this frame source does not support protocol queries",
        ))
    }

    /// Called once with the subscription returned by `SubscribeFrames`.
    fn attach_subscription(&mut self, subscription: FrameSubscriptionV1) {
        let _ = subscription;
    }

    /// Executes a debugger command; `Ok(None)` represents a protocol `Empty`
    /// success body (`UnsubscribeTrace` / `RemoveBreakpoint`).
    fn apply_debug_command(
        &mut self,
        command: SimCommandV1,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<Option<SimReplyResultV1>, SimErrorV1> {
        self.apply_command(command, emit).map(Some)
    }
    /// Honest checkpoint repository availability for this source.
    fn checkpoint_support(&self) -> CheckpointSupport {
        CheckpointSupport::Unavailable(
            "checkpoint persistence is not attached to this frame source".to_owned(),
        )
    }

    /// Untrusted protocol-v2 request path (`SimHost::request_v2`). Sources
    /// without a repository-backed v2 host report `CheckpointUnavailable`.
    fn apply_v2_request(
        &mut self,
        request_id: u128,
        claimed_actor: ActorId,
        skill: Option<SkillRefV1>,
        payload: SimV2RequestPayloadV1,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<V2BridgeResult, V2BridgeError> {
        let _ = (request_id, claimed_actor, skill, payload, emit);
        Err(v2_unavailable())
    }

    /// Dedicated trusted local-UI approval path (`SimHost::request_v2_trusted_ui`).
    fn apply_v2_trusted_approve(
        &mut self,
        request_id: u128,
        request: ApproveProposalV1,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<V2BridgeResult, V2BridgeError> {
        let _ = (request_id, request, emit);
        Err(v2_unavailable())
    }

    /// Local read-only/admin sidecar operations.
    fn apply_v2_admin(
        &mut self,
        op: V2AdminOp,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<V2BridgeResult, V2BridgeError> {
        let _ = (op, emit);
        Err(v2_unavailable())
    }

    /// Read-only protocol v2.1 query (`SimHost::request_v2_query_message`).
    /// Sources without host query execution report `CheckpointUnavailable`.
    fn apply_v2_query(
        &mut self,
        request_id: u128,
        payload: SimV2QueryPayloadV1,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<V2BridgeResult, V2BridgeError> {
        let _ = (request_id, payload, emit);
        Err(v2_query_unavailable())
    }
}

fn v2_unavailable() -> V2BridgeError {
    V2BridgeError::Sim(sim_error(
        SimErrorCode::CheckpointUnavailable,
        false,
        "protocol v2 interventions require a repository-backed scheduler host",
    ))
}

fn v2_query_unavailable() -> V2BridgeError {
    V2BridgeError::Sim(sim_error(
        SimErrorCode::CheckpointUnavailable,
        false,
        "protocol v2.1 queries require the scheduler host; this frame source does not support them",
    ))
}

// ---------------------------------------------------------------------------
// Synthetic demo backend
// ---------------------------------------------------------------------------

/// Deterministic synthetic backend implementing the protocol command subset
/// and emitting protocol [`SimFrameV1`] full frames from [`DemoWorld`].
///
/// `Play`/`Pause`/`Step`/`SetSpeed` behave like the protocol scheduling
/// subset: speed only scales how many synthetic ticks elapse per real second
/// (base 30 ticks/s × rational speed); frame content at a given tick is
/// deterministic and independent of speed.
pub struct DemoFrameBackend {
    world: DemoWorld,
    state: SimState,
    tick: u64,
    revision: u64,
    speed_numerator: u32,
    speed_denominator: u32,
    next_frame_id: u64,
    subscription: Option<FrameSubscriptionV1>,
    tick_accumulator: f64,
}

impl DemoFrameBackend {
    /// Builds a paused demo backend with `cell_count` cells and speed `1/1`.
    pub fn new(cell_count: usize) -> Self {
        Self {
            world: DemoWorld::new(cell_count),
            state: SimState::Paused,
            tick: 0,
            revision: 0,
            speed_numerator: 1,
            speed_denominator: 1,
            next_frame_id: 1,
            subscription: None,
            tick_accumulator: 0.0,
        }
    }

    fn build_next_frame(&mut self) -> SimFrameV1 {
        let frame_id = self.next_frame_id;
        self.next_frame_id += 1;
        self.world.build_frame(
            frame_id,
            self.tick,
            self.revision,
            self.state,
            self.speed_numerator,
            self.speed_denominator,
        )
    }

    fn control_state(&self) -> ControlStateV1 {
        ControlStateV1 {
            state: self.state,
            tick: self.tick,
            speed_numerator: self.speed_numerator,
            speed_denominator: self.speed_denominator,
        }
    }
}

impl FrameSource for DemoFrameBackend {
    fn label(&self) -> &'static str {
        "SYNTHETIC DEMO"
    }

    fn apply_command(
        &mut self,
        command: SimCommandV1,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<SimReplyResultV1, SimErrorV1> {
        match command {
            SimCommandV1::SubscribeFrames(cmd) => {
                cmd.validate().map_err(|err| {
                    sim_error(SimErrorCode::InvalidPayload, false, err.to_string())
                })?;
                let subscription_id = self
                    .subscription
                    .map(|subscription| subscription.subscription_id)
                    .unwrap_or(SubscriptionId(1));
                let subscription = FrameSubscriptionV1 {
                    subscription_id,
                    frame_kind: FrameKindV1::Full,
                    max_rate_hz: cmd.max_rate_hz,
                };
                self.subscription = Some(subscription);
                emit(SourceOutput::Frame(self.build_next_frame()));
                Ok(SimReplyResultV1::FrameSubscription(subscription))
            }
            SimCommandV1::RequestKeyframe(cmd) => {
                let Some(subscription) = self.subscription else {
                    return Err(sim_error(
                        SimErrorCode::NotFound,
                        false,
                        "no active frame subscription",
                    ));
                };
                if subscription.subscription_id != cmd.subscription_id {
                    return Err(sim_error(
                        SimErrorCode::NotFound,
                        false,
                        "unknown frame subscription",
                    ));
                }
                emit(SourceOutput::Frame(self.build_next_frame()));
                Ok(SimReplyResultV1::Keyframe(KeyframeResultV1 {
                    subscription_id: cmd.subscription_id,
                }))
            }
            SimCommandV1::Play => match self.state {
                SimState::Paused | SimState::Running => {
                    self.state = SimState::Running;
                    self.tick_accumulator = 0.0;
                    Ok(SimReplyResultV1::Control(self.control_state()))
                }
                SimState::Stepping | SimState::Restoring => Err(sim_error(
                    SimErrorCode::Busy,
                    true,
                    "cannot play while a transition is in progress",
                )),
                SimState::Error => Err(sim_error(
                    SimErrorCode::RecoveryRequired,
                    false,
                    "play requires restoring a valid world first",
                )),
            },
            SimCommandV1::Pause => match self.state {
                SimState::Running | SimState::Paused => {
                    self.state = SimState::Paused;
                    self.tick_accumulator = 0.0;
                    Ok(SimReplyResultV1::Control(self.control_state()))
                }
                SimState::Stepping | SimState::Restoring => Err(sim_error(
                    SimErrorCode::Busy,
                    true,
                    "cannot pause while a transition is in progress",
                )),
                SimState::Error => Err(sim_error(
                    SimErrorCode::InvalidState,
                    false,
                    "cannot pause in error state",
                )),
            },
            SimCommandV1::Step(cmd) => {
                cmd.validate().map_err(|err| {
                    sim_error(SimErrorCode::InvalidPayload, false, err.to_string())
                })?;
                match self.state {
                    SimState::Paused => {
                        let count = u64::from(cmd.count);
                        self.state = SimState::Stepping;
                        self.tick += count;
                        self.revision += count;
                        self.state = SimState::Paused;
                        self.tick_accumulator = 0.0;
                        emit(SourceOutput::Frame(self.build_next_frame()));
                        Ok(SimReplyResultV1::Step(StepResultV1 {
                            requested_count: cmd.count,
                            completed_count: cmd.count,
                            stop_reason: StepStopReasonV1::Completed,
                            tick: self.tick,
                            state: self.state,
                        }))
                    }
                    SimState::Stepping | SimState::Restoring => Err(sim_error(
                        SimErrorCode::Busy,
                        true,
                        "cannot step while a transition is in progress",
                    )),
                    SimState::Running | SimState::Error => Err(sim_error(
                        SimErrorCode::InvalidState,
                        false,
                        "step is only valid while paused",
                    )),
                }
            }
            SimCommandV1::SetSpeed(cmd) => {
                cmd.validate().map_err(|err| {
                    sim_error(SimErrorCode::InvalidPayload, false, err.to_string())
                })?;
                match self.state {
                    SimState::Paused | SimState::Running | SimState::Stepping => {
                        self.speed_numerator = cmd.numerator;
                        self.speed_denominator = cmd.denominator;
                        Ok(SimReplyResultV1::Speed(SpeedResultV1 {
                            numerator: cmd.numerator,
                            denominator: cmd.denominator,
                        }))
                    }
                    SimState::Restoring => Err(sim_error(
                        SimErrorCode::Busy,
                        true,
                        "cannot change speed while restoring",
                    )),
                    SimState::Error => Err(sim_error(
                        SimErrorCode::InvalidState,
                        false,
                        "cannot change speed in error state",
                    )),
                }
            }
            other => Err(sim_error(
                SimErrorCode::InvalidState,
                false,
                format!(
                    "command {} is not supported by the synthetic demo backend",
                    other.id()
                ),
            )),
        }
    }

    fn poll(&mut self, elapsed: Duration, emit: &mut dyn FnMut(SourceOutput)) {
        if self.state != SimState::Running || self.subscription.is_none() {
            return;
        }
        if elapsed.is_zero() {
            return;
        }
        let seconds = elapsed.as_secs_f64().min(0.25);
        let ticks = seconds
            * f64::from(DEMO_TICK_HZ)
            * (f64::from(self.speed_numerator) / f64::from(self.speed_denominator));
        self.tick_accumulator += ticks;
        let whole = self.tick_accumulator.floor();
        if whole < 1.0 {
            return;
        }
        self.tick_accumulator -= whole;
        let advance = (whole as u64).min(MAX_DEMO_TICKS_PER_POLL);
        self.tick += advance;
        self.revision += advance;
        emit(SourceOutput::Frame(self.build_next_frame()));
    }

    fn attach_subscription(&mut self, subscription: FrameSubscriptionV1) {
        self.subscription = Some(subscription);
    }

    fn checkpoint_support(&self) -> CheckpointSupport {
        CheckpointSupport::Unavailable(
            "synthetic demo backend does not expose checkpoint persistence".to_owned(),
        )
    }
}

/// Honest label for the real scheduler-backed source.
pub const SCHEDULER_SOURCE_LABEL: &str = "VITAGENE SCHEDULER · HEADLESS CORE";

/// Default per-user checkpoint repository directory for the desktop app.
///
/// `LOCALAPPDATA/Vitagene/worlds/<world-id-hex>` on Windows, an XDG data-home
/// variant when `XDG_DATA_HOME` is set, otherwise a directory under the OS
/// temp dir. No new crates and no hardcoded user paths.
pub fn default_repository_dir() -> PathBuf {
    default_repository_dir_from(
        std::env::var_os("LOCALAPPDATA"),
        std::env::var_os("XDG_DATA_HOME"),
        std::env::temp_dir(),
    )
}
fn default_repository_dir_from(
    local_app_data: Option<std::ffi::OsString>,
    xdg_data_home: Option<std::ffi::OsString>,
    temp_dir: PathBuf,
) -> PathBuf {
    let world = vitagene_scheduler::HOST_WORLD_ID.to_hex();
    if let Some(base) = local_app_data.filter(|value| !value.is_empty()) {
        return PathBuf::from(base)
            .join("Vitagene")
            .join("worlds")
            .join(world);
    }
    if let Some(base) = xdg_data_home.filter(|value| !value.is_empty()) {
        return PathBuf::from(base)
            .join("Vitagene")
            .join("worlds")
            .join(world);
    }
    temp_dir.join("Vitagene").join("worlds").join(world)
}
/// Real frame-source adapter over a [`SimHost`] worker thread.
///
/// Commands and queries are forwarded as protocol [`SimRequestV1`] envelopes;
/// replies become protocol results/errors and full frames are drained from the
/// host's coalesced latest-frame slot. All blocking waits happen on the bridge
/// worker thread (never on the UI thread); the host worker owns the
/// [`vitagene_scheduler::Simulation`].
pub struct SchedulerBackend {
    host: SimHost,
    world_id: WorldId,
    branch_id: BranchId,
    world_epoch: u64,
    revision: u64,
    session_id: u128,
    next_request_id: u128,
    checkpoint_support: CheckpointSupport,
    /// Read-only diagnostics handle on the repository directory supplied to
    /// the host (VIT-71 World Browser). `None` for hosts without a repository.
    diagnostics_repo: Option<WorldRepository>,
}

impl SchedulerBackend {
    /// Spawns the real scheduler host with the default Genesis G0 world and
    /// **no** checkpoint repository (kept for tests/diagnostics; checkpoint
    /// commands fail honestly with `CheckpointUnavailable`).
    #[allow(dead_code)]
    pub fn connect() -> Result<Self, SimErrorV1> {
        let host = SimHost::spawn_default()?;
        Ok(Self::from_host(host))
    }
    /// Spawns the real scheduler host backed by a `WorldRepository` opened at
    /// `dir`. If the catalog/directory cannot be opened, falls back to the
    /// same real host without a repository and records an honest
    /// `CheckpointSupport::Unavailable` reason (never panics).
    pub fn connect_with_repository_dir(dir: &Path) -> Result<Self, SimErrorV1> {
        match WorldRepository::open(dir) {
            Ok(repository) => {
                // Second read-only handle for World Browser diagnostics. If
                // it cannot be opened the host still runs; diagnostics report
                // an honest CheckpointUnavailable instead of faking data.
                let diagnostics_repo = WorldRepository::open(dir).ok();
                let host = SimHost::spawn_default_with_repository(repository)?;
                Ok(Self::from_host(host)
                    .with_checkpoint_support(CheckpointSupport::Available {
                        directory: dir.display().to_string(),
                    })
                    .with_diagnostics_repo(diagnostics_repo))
            }
            Err(error) => {
                let host = SimHost::spawn_default()?;
                Ok(
                    Self::from_host(host).with_checkpoint_support(CheckpointSupport::Unavailable(
                        format!(
                            "checkpoint repository open failed at {}: {error}",
                            dir.display()
                        ),
                    )),
                )
            }
        }
    }

    /// Connects the real host to the desktop "living world" startup preset
    /// (`vitagene_scheduler::desktop_living_config`): 128x128 G0 world with
    /// periodic light and a 512-cell cap, so the desktop opens on a developing
    /// population (minutes of blooms/divisions) rather than the short-lived
    /// default Genesis bloom. Checkpoint repository handling mirrors
    /// [`Self::connect_with_repository_dir`], including honest `Unavailable`
    /// fallback when the catalog cannot be opened.
    pub fn connect_living_with_repository_dir(dir: &Path) -> Result<Self, SimErrorV1> {
        match WorldRepository::open(dir) {
            Ok(repository) => {
                let diagnostics_repo = WorldRepository::open(dir).ok();
                let host = vitagene_scheduler::spawn_desktop_living_with_repository(repository)?;
                Ok(Self::from_host(host)
                    .with_checkpoint_support(CheckpointSupport::Available {
                        directory: dir.display().to_string(),
                    })
                    .with_diagnostics_repo(diagnostics_repo))
            }
            Err(error) => {
                let host = vitagene_scheduler::spawn_desktop_living()?;
                Ok(
                    Self::from_host(host).with_checkpoint_support(CheckpointSupport::Unavailable(
                        format!(
                            "checkpoint repository open failed at {}: {error}",
                            dir.display()
                        ),
                    )),
                )
            }
        }
    }

    /// Wraps an already-spawned host (tests/custom worlds). Reports
    /// checkpoint persistence as Unavailable unless overridden with
    /// [`SchedulerBackend::with_checkpoint_support`].
    pub fn from_host(host: SimHost) -> Self {
        let world_id = host.world_id();
        let branch_id = host.branch_id();
        let world_epoch = host.world_epoch();
        Self {
            host,
            world_id,
            branch_id,
            world_epoch,
            revision: 0,
            session_id: 0x5649_5441_4745_4E45,
            next_request_id: 1,
            checkpoint_support: CheckpointSupport::Unavailable(
                "scheduler host was started without a checkpoint repository".to_owned(),
            ),
            diagnostics_repo: None,
        }
    }

    /// Explicit checkpoint support metadata (for tests that build a host with
    /// a custom repository configuration).
    pub fn with_checkpoint_support(mut self, support: CheckpointSupport) -> Self {
        self.checkpoint_support = support;
        self
    }

    fn with_diagnostics_repo(mut self, repo: Option<WorldRepository>) -> Self {
        self.diagnostics_repo = repo;
        self
    }

    fn world_diagnostics(
        &mut self,
        op: WorldDiagnosticsOp,
    ) -> Result<V2BridgeResult, V2BridgeError> {
        let Some(repo) = self.diagnostics_repo.as_ref() else {
            let detail = self
                .checkpoint_support
                .unavailable_reason()
                .unwrap_or("repository diagnostics handle is unavailable")
                .to_owned();
            return Err(V2BridgeError::Sim(sim_error(
                SimErrorCode::CheckpointUnavailable,
                false,
                detail,
            )));
        };
        run_world_diagnostics(repo, &op)
    }

    fn ai_activity(&mut self, op: AiActivityOp) -> Result<V2BridgeResult, V2BridgeError> {
        let Some(repo) = self.diagnostics_repo.as_ref() else {
            let detail = self
                .checkpoint_support
                .unavailable_reason()
                .unwrap_or("repository diagnostics handle is unavailable")
                .to_owned();
            return Err(V2BridgeError::Sim(sim_error(
                SimErrorCode::CheckpointUnavailable,
                false,
                detail,
            )));
        };
        run_ai_activity(repo, op).map(|result| V2BridgeResult::AiActivity(Box::new(result)))
    }

    fn checkpoint_unavailable_error(&self) -> Option<SimErrorV1> {
        match &self.checkpoint_support {
            CheckpointSupport::Available { .. } => None,
            CheckpointSupport::Unavailable(reason) => Some(sim_error(
                SimErrorCode::CheckpointUnavailable,
                false,
                reason.clone(),
            )),
        }
    }

    fn next_request_id(&mut self) -> u128 {
        let request_id = self.next_request_id;
        self.next_request_id = self.next_request_id.saturating_add(1);
        request_id
    }

    fn observe_frame(&mut self, frame: &SimFrameV1) {
        self.world_id = frame.world_id;
        self.branch_id = frame.branch_id;
        self.world_epoch = frame.world_epoch;
        if frame.revision >= self.revision {
            self.revision = frame.revision;
        }
    }

    fn update_reply_context(&mut self, reply: &SimReplyV1) {
        if reply.branch_id == self.branch_id && reply.world_epoch == self.world_epoch {
            if reply.revision >= self.revision {
                self.revision = reply.revision;
            }
        } else {
            self.branch_id = reply.branch_id;
            self.world_epoch = reply.world_epoch;
            self.revision = reply.revision;
        }
    }

    fn interpret_reply(&mut self, reply: SimReplyV1) -> Result<SimReplyResultV1, SimErrorV1> {
        self.update_reply_context(&reply);
        match reply.status {
            SimStatus::Rejected | SimStatus::Failed => match reply.body {
                SimReplyBodyV1::Error(error) => Err(error),
                other => Err(sim_error(
                    SimErrorCode::Internal,
                    false,
                    format!("rejected/failed reply without error body: {other:?}"),
                )),
            },
            _ => match reply.body {
                SimReplyBodyV1::Result(result) => Ok(result),
                SimReplyBodyV1::Empty => Err(sim_error(
                    SimErrorCode::Internal,
                    false,
                    format!(
                        "reply status {:?} carried an empty body for message_type 0x{:04x}",
                        reply.status, reply.message_type
                    ),
                )),
                SimReplyBodyV1::Error(error) => Err(error),
            },
        }
    }

    fn interpret_reply_optional(
        &mut self,
        reply: SimReplyV1,
    ) -> Result<Option<SimReplyResultV1>, SimErrorV1> {
        self.update_reply_context(&reply);
        match reply.status {
            SimStatus::Rejected | SimStatus::Failed => match reply.body {
                SimReplyBodyV1::Error(error) => Err(error),
                other => Err(sim_error(
                    SimErrorCode::Internal,
                    false,
                    format!("rejected/failed reply without error body: {other:?}"),
                )),
            },
            _ => match reply.body {
                SimReplyBodyV1::Result(result) => Ok(Some(result)),
                SimReplyBodyV1::Empty => Ok(None),
                SimReplyBodyV1::Error(error) => Err(error),
            },
        }
    }

    fn drain_frame(&mut self, emit: &mut dyn FnMut(SourceOutput)) {
        if let Some(frame) = self.host.take_latest_frame() {
            self.observe_frame(&frame);
            emit(SourceOutput::Frame(frame));
        }
    }

    fn drain_events(&mut self, emit: &mut dyn FnMut(SourceOutput)) {
        for event in self.host.drain_events() {
            emit(SourceOutput::Event(event));
        }
    }

    fn v2_envelope(
        &self,
        request_id: u128,
        claimed_actor: ActorId,
        skill: Option<SkillRefV1>,
        payload: SimV2RequestPayloadV1,
    ) -> SimV2Request {
        SimV2Request {
            protocol_major: 2,
            protocol_minor: 0,
            request_id,
            session_id: self.session_id,
            claimed_actor,
            skill,
            world_id: self.world_id,
            branch_id: self.branch_id,
            world_epoch: self.world_epoch,
            revision: self.revision,
            payload,
        }
    }

    fn interpret_v2_reply(&mut self, reply: SimV2Reply) -> Result<V2BridgeResult, V2BridgeError> {
        if let Err(error) = reply.validate() {
            return Err(V2BridgeError::Sim(sim_error(
                SimErrorCode::Internal,
                false,
                format!("host produced an invalid SimV2Reply: {error}"),
            )));
        }
        if reply.branch_id == self.branch_id && reply.world_epoch == self.world_epoch {
            if reply.revision >= self.revision {
                self.revision = reply.revision;
            }
        } else {
            self.branch_id = reply.branch_id;
            self.world_epoch = reply.world_epoch;
            self.revision = reply.revision;
        }
        match reply.status {
            SimStatus::Rejected | SimStatus::Failed => match &reply.body {
                SimV2ReplyBodyV1::Error(error) => Err(V2BridgeError::V2(error.clone())),
                other => Err(V2BridgeError::Sim(sim_error(
                    SimErrorCode::Internal,
                    false,
                    format!("rejected/failed v2 reply without error body: {other:?}"),
                ))),
            },
            _ => match &reply.body {
                SimV2ReplyBodyV1::Error(error) => Err(V2BridgeError::V2(error.clone())),
                _ => Ok(V2BridgeResult::Host(Box::new(reply))),
            },
        }
    }

    fn interpret_v2_query_reply(
        &mut self,
        reply: SimV2QueryReply,
    ) -> Result<V2BridgeResult, V2BridgeError> {
        if let Err(error) = reply.validate() {
            return Err(V2BridgeError::Sim(sim_error(
                SimErrorCode::Internal,
                false,
                format!("host produced an invalid SimV2QueryReply: {error}"),
            )));
        }
        if reply.branch_id == self.branch_id && reply.world_epoch == self.world_epoch {
            if reply.revision >= self.revision {
                self.revision = reply.revision;
            }
        } else {
            self.branch_id = reply.branch_id;
            self.world_epoch = reply.world_epoch;
            self.revision = reply.revision;
        }
        match reply.status {
            SimStatus::Rejected | SimStatus::Failed => match &reply.body {
                SimV2QueryReplyBodyV1::Error(error) => Err(V2BridgeError::V2(error.clone())),
                other => Err(V2BridgeError::Sim(sim_error(
                    SimErrorCode::Internal,
                    false,
                    format!("rejected/failed v2 query reply without error body: {other:?}"),
                ))),
            },
            _ => match &reply.body {
                SimV2QueryReplyBodyV1::Error(error) => Err(V2BridgeError::V2(error.clone())),
                SimV2QueryReplyBodyV1::Empty => Ok(V2BridgeResult::V2Query(Box::new(reply))),
                SimV2QueryReplyBodyV1::Result(result) => match result {
                    SimV2QueryResultV1::Analytics(view) => {
                        Ok(V2BridgeResult::Analytics(Box::new((**view).clone())))
                    }
                    SimV2QueryResultV1::Milestones(view) => {
                        Ok(V2BridgeResult::Milestones(Box::new((**view).clone())))
                    }
                    SimV2QueryResultV1::Lineage(view) => {
                        Ok(V2BridgeResult::Lineage(Box::new((**view).clone())))
                    }
                    SimV2QueryResultV1::Branches(view) => {
                        Ok(V2BridgeResult::Branches(Box::new((**view).clone())))
                    }
                    SimV2QueryResultV1::Organism(view) => {
                        Ok(V2BridgeResult::Organism(Box::new((**view).clone())))
                    }
                    SimV2QueryResultV1::FieldTiles(view) => {
                        Ok(V2BridgeResult::FieldTiles(Box::new((**view).clone())))
                    }
                    SimV2QueryResultV1::CellVm(view) => {
                        Ok(V2BridgeResult::CellVm(Box::new((**view).clone())))
                    }
                    SimV2QueryResultV1::TraceV2(view) => {
                        Ok(V2BridgeResult::TraceV2(Box::new((**view).clone())))
                    }
                },
            },
        }
    }
}

impl FrameSource for SchedulerBackend {
    fn label(&self) -> &'static str {
        SCHEDULER_SOURCE_LABEL
    }

    fn apply_command(
        &mut self,
        command: SimCommandV1,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<SimReplyResultV1, SimErrorV1> {
        let is_checkpoint = matches!(
            command,
            SimCommandV1::Save(_) | SimCommandV1::Restore(_) | SimCommandV1::Fork(_)
        );
        if is_checkpoint && let Some(error) = self.checkpoint_unavailable_error() {
            self.drain_frame(emit);
            self.drain_events(emit);
            return Err(error);
        }
        let request_id = self.next_request_id();
        let request = SimRequestV1::command(
            request_id,
            self.session_id,
            self.world_id,
            self.branch_id,
            self.world_epoch,
            self.revision,
            command,
        );
        let reply = self.host.request(request)?;
        let result = self.interpret_reply(reply)?;
        // State-changing commands (SubscribeFrames, RequestKeyframe, Play,
        // Pause, Step, Restore/Fork) publish an immediate Full frame on the
        // host; forward it into the bridge's validation/coalescing pipeline.
        self.drain_frame(emit);
        self.drain_events(emit);
        Ok(result)
    }

    fn apply_query(&mut self, query: SimQueryV1) -> Result<SimReplyResultV1, SimErrorV1> {
        if matches!(
            query,
            SimQueryV1::GetCheckpoints(_) | SimQueryV1::GetCheckpoint(_) | SimQueryV1::GetJob(_)
        ) && let Some(error) = self.checkpoint_unavailable_error()
        {
            return Err(error);
        }
        let request_id = self.next_request_id();
        let request = SimRequestV1::query(
            request_id,
            self.session_id,
            self.world_id,
            self.branch_id,
            self.world_epoch,
            self.revision,
            query,
        );
        let reply = self.host.request(request)?;
        self.interpret_reply(reply)
    }

    fn poll(&mut self, _elapsed: Duration, emit: &mut dyn FnMut(SourceOutput)) {
        // The scheduler host owns wall-clock tick/frame pacing; polling just
        // drains its coalesced latest Full frame and observational events.
        self.drain_frame(emit);
        self.drain_events(emit);
    }

    fn poll_rate_hz(&self, requested_hz: u16) -> u16 {
        // The host publishes frames on its own timer at the subscription rate.
        // Polling at the same rate makes the bridge race that timer and miss
        // single frames (spurious FrameGap + alpha snap); polling 4x faster
        // drains every published frame while the UI keeps latest-wins
        // coalescing. Kept bounded so tests can exercise small rates.
        requested_hz.max(1).saturating_mul(4).min(240)
    }

    fn apply_debug_command(
        &mut self,
        command: SimCommandV1,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<Option<SimReplyResultV1>, SimErrorV1> {
        let request_id = self.next_request_id();
        let request = SimRequestV1::command(
            request_id,
            self.session_id,
            self.world_id,
            self.branch_id,
            self.world_epoch,
            self.revision,
            command,
        );
        let reply = self.host.request(request)?;
        let result = self.interpret_reply_optional(reply)?;
        self.drain_frame(emit);
        self.drain_events(emit);
        Ok(result)
    }

    fn checkpoint_support(&self) -> CheckpointSupport {
        self.checkpoint_support.clone()
    }

    fn apply_v2_request(
        &mut self,
        request_id: u128,
        claimed_actor: ActorId,
        skill: Option<SkillRefV1>,
        payload: SimV2RequestPayloadV1,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<V2BridgeResult, V2BridgeError> {
        let request = self.v2_envelope(request_id, claimed_actor, skill, payload);
        let reply = self.host.request_v2(request);
        let result = match reply {
            Ok(reply) => self.interpret_v2_reply(reply),
            Err(error) => Err(V2BridgeError::Sim(error)),
        };
        self.drain_frame(emit);
        self.drain_events(emit);
        result
    }

    fn apply_v2_query(
        &mut self,
        request_id: u128,
        payload: SimV2QueryPayloadV1,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<V2BridgeResult, V2BridgeError> {
        let snapshot = payload.snapshot().clone();
        let request = SimV2QueryRequest {
            protocol_major: SIM_V2_QUERY_PROTOCOL_MAJOR,
            protocol_minor: SIM_V2_QUERY_PROTOCOL_MINOR,
            request_id,
            session_id: self.session_id,
            world_id: self.world_id,
            branch_id: snapshot.branch_id,
            world_epoch: snapshot.world_epoch,
            revision: snapshot.revision,
            payload,
        };
        let reply = self
            .host
            .request_v2_query_message(SimV2QueryMessage::Request(Box::new(request)));
        let result = match reply {
            Ok(SimV2QueryMessage::Reply(reply)) => self.interpret_v2_query_reply(*reply),
            Ok(SimV2QueryMessage::Request(_)) => Err(V2BridgeError::Sim(sim_error(
                SimErrorCode::Internal,
                false,
                "host returned a query Request where a Reply was expected",
            ))),
            Err(error) => Err(V2BridgeError::Sim(error)),
        };
        self.drain_frame(emit);
        self.drain_events(emit);
        result
    }

    fn apply_v2_trusted_approve(
        &mut self,
        request_id: u128,
        request: ApproveProposalV1,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<V2BridgeResult, V2BridgeError> {
        let actor = request.approver.clone();
        let envelope = self.v2_envelope(
            request_id,
            actor,
            None,
            SimV2RequestPayloadV1::Approve(Box::new(request)),
        );
        let context = self.host.trusted_ui_context();
        let reply = self.host.request_v2_trusted_ui(&context, envelope);
        let result = match reply {
            Ok(reply) => self.interpret_v2_reply(reply),
            Err(error) => Err(V2BridgeError::Sim(error)),
        };
        self.drain_frame(emit);
        self.drain_events(emit);
        result
    }

    fn apply_v2_admin(
        &mut self,
        op: V2AdminOp,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<V2BridgeResult, V2BridgeError> {
        let world_id = self.world_id;
        let branch_id = self.branch_id;
        let result = match op {
            V2AdminOp::GetProposal(id) => self
                .host
                .get_proposal(id)
                .map(|proposal| V2BridgeResult::Proposal(Box::new(proposal)))
                .map_err(V2BridgeError::Sim),
            V2AdminOp::GetProposalPayload(id) => self
                .host
                .get_proposal_payload(id)
                .map(|payload| V2BridgeResult::ProposalPayload(Box::new(payload)))
                .map_err(V2BridgeError::Sim),
            V2AdminOp::ListProposals => self
                .host
                .list_proposals(world_id, branch_id)
                .map(V2BridgeResult::Proposals)
                .map_err(V2BridgeError::Sim),
            V2AdminOp::RevokeProposal(id) => self
                .host
                .revoke_proposal(id)
                .map(|()| V2BridgeResult::Ack)
                .map_err(V2BridgeError::Sim),
            V2AdminOp::GetApproval(id) => self
                .host
                .get_approval(id)
                .map(|approval| V2BridgeResult::Approval(Box::new(approval)))
                .map_err(V2BridgeError::Sim),
            V2AdminOp::RevokeApproval(id) => self
                .host
                .revoke_approval(id)
                .map(|()| V2BridgeResult::Ack)
                .map_err(V2BridgeError::Sim),
            V2AdminOp::QueryProvenance(filter) => self
                .host
                .query_provenance(filter)
                .map(V2BridgeResult::Provenance)
                .map_err(V2BridgeError::Sim),
            V2AdminOp::GetProvenance(id) => self
                .host
                .get_provenance(id)
                .map(|row| V2BridgeResult::ProvenanceRow(Box::new(row)))
                .map_err(V2BridgeError::Sim),
            V2AdminOp::ListCapabilities(query) => self
                .host
                .list_capabilities(query)
                .map(V2BridgeResult::Capabilities)
                .map_err(V2BridgeError::Sim),
            V2AdminOp::GrantCapabilityForActor {
                actor,
                capability,
                expires_at_tick,
                max_uses,
            } => self
                .host
                .grant_capability_for_actor(actor, capability, expires_at_tick, max_uses)
                .map(|grant| V2BridgeResult::Grant(Box::new(grant)))
                .map_err(V2BridgeError::Sim),
            V2AdminOp::RevokeCapability(grant_id) => self
                .host
                .revoke_capability(&grant_id)
                .map(|()| V2BridgeResult::Ack)
                .map_err(V2BridgeError::Sim),
            V2AdminOp::SetQuotaLimits {
                scope,
                unit,
                soft_limit,
                hard_limit,
            } => self
                .host
                .set_quota_limits(&scope, &unit, soft_limit, hard_limit)
                .map(|account| V2BridgeResult::Quota(Box::new(account)))
                .map_err(V2BridgeError::Sim),
            V2AdminOp::GetQuotaAccount { scope, unit } => self
                .host
                .get_quota_account(&scope, &unit)
                .map(|account| V2BridgeResult::Quota(Box::new(account)))
                .map_err(V2BridgeError::Sim),
            V2AdminOp::GetIdempotency(key) => self
                .host
                .get_idempotency(&key)
                .map(|record| V2BridgeResult::Idempotency(record.map(Box::new)))
                .map_err(V2BridgeError::Sim),
            V2AdminOp::WorldDiagnostics(op) => self.world_diagnostics(op),
            V2AdminOp::AiActivity(op) => self.ai_activity(op),
        };
        self.drain_frame(emit);
        self.drain_events(emit);
        result
    }
}

// ---------------------------------------------------------------------------
// World Browser read-only repository diagnostics (VIT-71)
// ---------------------------------------------------------------------------

fn persistence_bridge_error(context: &str, error: impl std::fmt::Display) -> V2BridgeError {
    V2BridgeError::Sim(sim_error(
        SimErrorCode::PersistenceFailure,
        false,
        format!("{context}: {error}"),
    ))
}

fn q16_ratio(numerator: u64, denominator: u64, both_zero_is_one: bool) -> u64 {
    if denominator == 0 {
        return if numerator == 0 && both_zero_is_one {
            65_536
        } else {
            0
        };
    }
    ((u128::from(numerator) * 65_536) / u128::from(denominator)).min(u128::from(u64::MAX)) as u64
}

fn map_quota_pressure(pressure: vitagene_persistence::QuotaPressure) -> CatalogQuotaPressure {
    match pressure {
        vitagene_persistence::QuotaPressure::Ok => CatalogQuotaPressure::Ok,
        vitagene_persistence::QuotaPressure::SoftExceeded => CatalogQuotaPressure::SoftExceeded,
        vitagene_persistence::QuotaPressure::HardExceeded => CatalogQuotaPressure::HardExceeded,
    }
}

fn catalog_snapshot(repo: &WorldRepository) -> Result<WorldCatalogSnapshot, V2BridgeError> {
    let world_id = repo
        .catalog()
        .world_id()
        .map_err(|e| persistence_bridge_error("catalog world_id", e))?;
    let mut branches: Vec<WorldCatalogBranch> = repo
        .list_branches()
        .map_err(|e| persistence_bridge_error("list_branches", e))?
        .into_iter()
        .map(|row| WorldCatalogBranch {
            branch_id: row.id,
            name: row.name,
            head_checkpoint_id: row.head_checkpoint,
            fork_checkpoint_id: row.fork_checkpoint,
            created_at: row.created_at,
        })
        .collect();
    branches.sort_by_key(|branch| *branch.branch_id.as_bytes());
    let tags_by_checkpoint = repo
        .catalog()
        .all_tags()
        .map_err(|e| persistence_bridge_error("catalog tags", e))?;
    let rows = repo
        .catalog()
        .checkpoint_rows()
        .map_err(|e| persistence_bridge_error("catalog checkpoint_rows", e))?;
    let mut checkpoints = Vec::with_capacity(rows.len());
    for row in rows {
        let (reasons, manifest_ok, manifest_error) = match repo.load_manifest(row.id) {
            Ok(manifest) => (manifest.reasons, true, None),
            Err(error) => (Vec::new(), false, Some(error.to_string())),
        };
        let tags = tags_by_checkpoint.get(&row.id).cloned().unwrap_or_default();
        checkpoints.push(WorldCatalogCheckpoint {
            checkpoint_id: row.id,
            world_id: row.world_id,
            branch_id: row.branch_id,
            parent_checkpoint_id: row.parent_id,
            tick: row.tick,
            created_at: row.created_at,
            state_hash: row.state_hash,
            committed: row.status == CheckpointStatus::Committed,
            pinned: row.pinned,
            tags,
            reasons,
            manifest_ok,
            manifest_error,
        });
    }
    checkpoints.sort_by_key(|cp| (cp.tick, *cp.checkpoint_id.as_bytes()));
    let usage = repo
        .storage_usage()
        .map_err(|e| persistence_bridge_error("storage_usage", e))?;
    let catalog_issues = repo
        .catalog()
        .integrity_issues()
        .map_err(|e| persistence_bridge_error("catalog integrity_issues", e))?;
    Ok(WorldCatalogSnapshot {
        directory: repo.world_dir().display().to_string(),
        world_id,
        branches,
        checkpoints,
        usage: WorldCatalogUsage {
            logical_bytes: usage.logical_bytes,
            unique_raw_bytes: usage.unique_raw_bytes,
            shared_bytes: usage.shared_bytes,
            physical_object_bytes: usage.physical_object_bytes,
            catalog_bytes: usage.catalog_bytes,
            staging_bytes: usage.staging_bytes,
            overhead_bytes: usage.overhead_bytes,
            physical_bytes: usage.physical_bytes,
            object_count: usage.object_count,
            checkpoint_count: usage.checkpoint_count,
            pruned_checkpoint_count: usage.pruned_checkpoint_count,
            dedup_ratio_q16_16: q16_ratio(usage.logical_bytes, usage.unique_raw_bytes, true),
            storage_ratio_q16_16: q16_ratio(usage.logical_bytes, usage.physical_bytes, false),
            soft_quota_bytes: usage.soft_quota_bytes,
            hard_quota_bytes: usage.hard_quota_bytes,
            pressure: map_quota_pressure(usage.pressure),
        },
        catalog_issues,
    })
}

fn vgs_import_preview_failure(
    path: String,
    collision_policy: ImportCollisionPolicy,
    head_policy: ImportHeadPolicy,
    error: String,
) -> VgsImportPreview {
    VgsImportPreview {
        path,
        validation_ok: false,
        validation_error: Some(error),
        container_bytes: 0,
        root_count: 0,
        object_count: 0,
        decompressed_bytes: 0,
        world_id: None,
        schema_versions: Vec::new(),
        checkpoints: Vec::new(),
        branches: Vec::new(),
        collision_policy,
        head_policy,
        conflicts: Vec::new(),
        would_reject: true,
        would_insert_checkpoints: 0,
        would_skip_checkpoints: 0,
        would_create_branches: 0,
        would_update_heads: 0,
        apply_available: false,
    }
}

fn preview_vgs_import(
    repo: &WorldRepository,
    path: &str,
    collision_policy: ImportCollisionPolicy,
    head_policy: ImportHeadPolicy,
) -> Result<VgsImportPreview, V2BridgeError> {
    let path = path.trim().to_owned();
    if path.is_empty() {
        return Ok(vgs_import_preview_failure(
            path,
            collision_policy,
            head_policy,
            "path is empty".to_owned(),
        ));
    }
    let validated = match read_vgs_file(&path, &VgsLimits::default()) {
        Ok(validated) => validated,
        Err(error) => {
            return Ok(vgs_import_preview_failure(
                path,
                collision_policy,
                head_policy,
                error.to_string(),
            ));
        }
    };
    let manifests = match validated.root_manifests() {
        Ok(manifests) => manifests,
        Err(error) => {
            return Ok(vgs_import_preview_failure(
                path,
                collision_policy,
                head_policy,
                error.to_string(),
            ));
        }
    };
    if manifests.is_empty() {
        return Ok(vgs_import_preview_failure(
            path,
            collision_policy,
            head_policy,
            ".vgs container has no root manifest".to_owned(),
        ));
    }
    let mut manifest_by_id: BTreeMap<CheckpointId, _> = BTreeMap::new();
    for manifest in manifests {
        let id = manifest
            .checkpoint_id()
            .map_err(|e| persistence_bridge_error("manifest checkpoint_id", e))?;
        manifest_by_id.insert(id, manifest);
    }
    let world_id = manifest_by_id
        .values()
        .next()
        .map(|manifest| manifest.world_id)
        .ok_or_else(|| persistence_bridge_error("import preview", "empty manifest set"))?;
    let mut schema_versions: Vec<u16> = manifest_by_id
        .values()
        .map(|manifest| manifest.snapshot_schema_version)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    schema_versions.sort_unstable();

    let existing_world = repo
        .catalog()
        .world_id()
        .map_err(|e| persistence_bridge_error("catalog world_id", e))?;
    let existing_branches = repo
        .catalog()
        .branch_rows()
        .map_err(|e| persistence_bridge_error("catalog branch_rows", e))?;
    let existing_names: BTreeSet<String> = existing_branches
        .iter()
        .map(|branch| branch.name.clone())
        .collect();

    let mut conflicts: Vec<String> = Vec::new();
    match existing_world {
        Some(existing) if existing != world_id => conflicts.push(format!(
            "world mismatch: repository world {existing} != container world {world_id}"
        )),
        Some(existing) if collision_policy == ImportCollisionPolicy::FailOnConflict => {
            conflicts.push(format!(
                "world {existing} is already registered in this repository"
            ));
        }
        _ => {}
    }

    let mut checkpoints = Vec::with_capacity(manifest_by_id.len());
    let mut would_insert_checkpoints = 0usize;
    let mut would_skip_checkpoints = 0usize;
    for (id, manifest) in &manifest_by_id {
        let existing = repo
            .catalog()
            .checkpoint_row(*id)
            .map_err(|e| persistence_bridge_error("catalog checkpoint_row", e))?;
        let mut action = VgsPreviewCheckpointAction::Insert;
        if let Some(row) = existing.as_ref() {
            if collision_policy == ImportCollisionPolicy::FailOnConflict {
                action = VgsPreviewCheckpointAction::Conflict;
                conflicts.push(format!("checkpoint {id} already exists in this repository"));
            } else if row.status != CheckpointStatus::Committed {
                action = VgsPreviewCheckpointAction::PrunedConflict;
                conflicts.push(format!("checkpoint {id} exists but is pruned"));
            } else {
                let parent_conflict = matches!(
                    (row.parent_id, manifest.parent_checkpoint_id),
                    (Some(existing_parent), Some(import_parent)) if existing_parent != import_parent
                );
                if row.world_id != manifest.world_id
                    || row.branch_id != manifest.branch_id
                    || row.tick != manifest.tick
                    || row.state_hash != manifest.state_hash
                    || parent_conflict
                {
                    action = VgsPreviewCheckpointAction::Conflict;
                    conflicts.push(format!(
                        "checkpoint {id} conflicts with existing catalog metadata"
                    ));
                } else {
                    action = VgsPreviewCheckpointAction::SkipIdentical;
                    would_skip_checkpoints += 1;
                }
            }
        } else {
            would_insert_checkpoints += 1;
        }
        checkpoints.push(VgsPreviewCheckpoint {
            checkpoint_id: Some(*id),
            tick: manifest.tick,
            branch_id: Some(manifest.branch_id),
            snapshot_schema_version: manifest.snapshot_schema_version,
            existing: existing.is_some(),
            action,
        });
    }

    let mut by_branch: BTreeMap<BranchId, Vec<(CheckpointId, u64)>> = BTreeMap::new();
    for (id, manifest) in &manifest_by_id {
        by_branch
            .entry(manifest.branch_id)
            .or_default()
            .push((*id, manifest.tick));
    }
    let mut names_used = existing_names;
    let mut branches = Vec::new();
    let mut would_create_branches = 0usize;
    let mut would_update_heads = 0usize;
    for (branch_id, mut roots) in by_branch {
        roots.sort_by_key(|(id, tick)| (*tick, *id));
        let root_id = roots.last().map(|(id, _)| *id);
        if let Some(existing) = existing_branches.iter().find(|b| b.id == branch_id) {
            let mut action = VgsPreviewBranchAction::SkipExisting;
            if collision_policy == ImportCollisionPolicy::FailOnConflict {
                action = VgsPreviewBranchAction::Conflict;
                conflicts.push(format!(
                    "branch {branch_id} ({:?}) already exists in this repository",
                    existing.name
                ));
            }
            let head_would_update = match head_policy {
                ImportHeadPolicy::NeverOverwrite => false,
                ImportHeadPolicy::FillEmpty => existing.head_checkpoint.is_none(),
                ImportHeadPolicy::ReplaceHead => {
                    root_id.is_some() && existing.head_checkpoint != root_id
                }
            };
            if head_would_update && action != VgsPreviewBranchAction::Conflict {
                would_update_heads += 1;
            }
            branches.push(VgsPreviewBranch {
                branch_id,
                name: existing.name.clone(),
                root_checkpoint_id: root_id,
                action,
                head_would_update,
            });
            continue;
        }
        let base = format!("imported-{}", branch_id.to_hex());
        let mut name = base.clone();
        let mut suffix = 2u32;
        while names_used.contains(&name) {
            name = format!("{base}-{suffix}");
            suffix += 1;
        }
        // The persistence catalog also rejects a branch name already used by
        // another branch when generating an import name collision.
        let mut action = VgsPreviewBranchAction::Create;
        if names_used.contains(&name) {
            action = VgsPreviewBranchAction::Conflict;
            conflicts.push(format!("branch name {name:?} is already used"));
        } else {
            names_used.insert(name.clone());
            would_create_branches += 1;
        }
        branches.push(VgsPreviewBranch {
            branch_id,
            name,
            root_checkpoint_id: root_id,
            action,
            head_would_update: false,
        });
    }

    let decompressed_bytes = validated
        .objects
        .values()
        .map(|object| object.raw_bytes)
        .sum::<u64>();
    let would_reject = !conflicts.is_empty();
    Ok(VgsImportPreview {
        path,
        validation_ok: true,
        validation_error: None,
        container_bytes: validated.container_bytes,
        root_count: validated.roots.len(),
        object_count: validated.objects.len(),
        decompressed_bytes,
        world_id: Some(world_id),
        schema_versions,
        checkpoints,
        branches,
        collision_policy,
        head_policy,
        conflicts,
        would_reject,
        would_insert_checkpoints,
        would_skip_checkpoints,
        would_create_branches,
        would_update_heads,
        apply_available: false,
    })
}

fn preview_vgs_export(
    repo: &WorldRepository,
    checkpoint_ids: &[CheckpointId],
    output_path: &str,
) -> Result<VgsExportPreview, V2BridgeError> {
    let output_path = output_path.trim().to_owned();
    let mut errors: Vec<String> = Vec::new();
    let roots_unique: BTreeSet<CheckpointId> = checkpoint_ids.iter().copied().collect();
    if roots_unique.is_empty() {
        errors.push("export requires at least one root checkpoint".to_owned());
    }
    if output_path.is_empty() {
        errors.push("output path is empty".to_owned());
    }
    let mut closure: BTreeSet<Digest> = BTreeSet::new();
    let mut roots = Vec::new();
    for checkpoint_id in &roots_unique {
        let manifest = match repo.load_manifest(*checkpoint_id) {
            Ok(manifest) => manifest,
            Err(error) => {
                errors.push(format!("checkpoint {checkpoint_id}: {error}"));
                continue;
            }
        };
        let v1_supported = manifest.snapshot_schema_version == V1_SCHEMA_VERSION;
        if !v1_supported {
            errors.push(format!(
                "checkpoint {checkpoint_id}: .vgs container v1 export supports v1 snapshots only (schema v{})",
                manifest.snapshot_schema_version
            ));
        }
        closure.insert(checkpoint_id.to_digest());
        for section in &manifest.sections {
            closure.insert(section.object_digest);
        }
        roots.push(VgsPreviewExportRoot {
            checkpoint_id: *checkpoint_id,
            branch_id: manifest.branch_id,
            tick: manifest.tick,
            snapshot_schema_version: manifest.snapshot_schema_version,
            v1_supported,
        });
    }
    roots.sort_by_key(|root| *root.checkpoint_id.as_bytes());
    let output_exists = !output_path.is_empty() && Path::new(&output_path).exists();
    Ok(VgsExportPreview {
        output_path,
        validation_ok: errors.is_empty(),
        errors,
        root_count: roots.len(),
        object_count: closure.len(),
        roots,
        output_exists,
        apply_available: false,
    })
}

fn run_world_diagnostics(
    repo: &WorldRepository,
    op: &WorldDiagnosticsOp,
) -> Result<V2BridgeResult, V2BridgeError> {
    match op {
        WorldDiagnosticsOp::CatalogSnapshot => {
            catalog_snapshot(repo).map(|snapshot| V2BridgeResult::WorldCatalog(Box::new(snapshot)))
        }
        WorldDiagnosticsOp::Verify { full } => {
            let report = repo
                .verify(*full)
                .map_err(|e| persistence_bridge_error("verify", e))?;
            let ok = report.is_ok();
            let missing_objects = report.missing_objects;
            let corrupt_objects = report
                .corrupt_objects
                .into_iter()
                .map(|corrupt| WorldCorruptObject {
                    digest: corrupt.digest,
                    reason: corrupt.reason,
                })
                .collect();
            Ok(V2BridgeResult::WorldVerify(Box::new(WorldVerifyReport {
                full: report.full,
                ok,
                objects_checked: report.objects_checked,
                checkpoints_checked: report.checkpoints_checked,
                missing_objects,
                corrupt_objects,
                catalog_issues: report.catalog_issues,
                closure_issues: report.closure_issues,
            })))
        }
        WorldDiagnosticsOp::PreviewVgsImport {
            path,
            collision_policy,
            head_policy,
        } => preview_vgs_import(repo, path, *collision_policy, *head_policy)
            .map(|preview| V2BridgeResult::VgsImportPreview(Box::new(preview))),
        WorldDiagnosticsOp::PreviewVgsExport {
            checkpoint_ids,
            output_path,
        } => preview_vgs_export(repo, checkpoint_ids, output_path)
            .map(|preview| V2BridgeResult::VgsExportPreview(Box::new(preview))),
    }
}

// ---------------------------------------------------------------------------
// AI Activity read-only sidecar queries (VIT-73)
// ---------------------------------------------------------------------------

fn run_ai_activity(
    repo: &WorldRepository,
    op: AiActivityOp,
) -> Result<AiActivityResult, V2BridgeError> {
    let catalog = repo.catalog();
    match op {
        AiActivityOp::QueryProvenance(query) => {
            if let (Some(min), Some(max)) = (query.tick_min, query.tick_max)
                && min > max
            {
                return Err(V2BridgeError::Sim(sim_error(
                    SimErrorCode::InvalidArgument,
                    false,
                    "provenance tick_min must not exceed tick_max",
                )));
            }
            let filter = ProvenanceFilter {
                world_id: query.world_id,
                branch_id: query.branch_id,
                tick_min: query.tick_min,
                tick_max: query.tick_max,
                proposal_id: query.proposal_id,
                actor_id: query.actor_id.clone(),
            };
            let mut rows = catalog
                .query_provenance(&filter)
                .map_err(|error| persistence_bridge_error("query_provenance", error))?;
            if let Some(approval_id) = query.approval_id {
                rows.retain(|row| row.record.approval.approval_id == approval_id);
            }
            if let Some(kind) = query.kind {
                rows.retain(|row| row.record.provenance_kind == kind);
            }
            let total_matched = rows.len();
            let limit = query.limit.clamp(1, AI_ACTIVITY_PROVENANCE_MAX_LIMIT) as usize;
            let offset = query.offset as usize;
            let page: Vec<ProvenanceRecordRow> =
                rows.into_iter().skip(offset).take(limit).collect();
            let has_more = offset.saturating_add(page.len()) < total_matched;
            Ok(AiActivityResult::Provenance(AiActivityProvenancePage {
                rows: page,
                total_matched,
                offset,
                limit,
                has_more,
            }))
        }
        AiActivityOp::ListProposals {
            world_id,
            branch_id,
        } => catalog
            .list_proposals(world_id, branch_id)
            .map(AiActivityResult::Proposals)
            .map_err(|error| persistence_bridge_error("list_proposals", error)),
        AiActivityOp::GetProposalPayload(proposal_id) => catalog
            .get_proposal_payload(proposal_id)
            .map(|payload| AiActivityResult::ProposalPayload(Box::new(payload)))
            .map_err(|error| persistence_bridge_error("get_proposal_payload", error)),
        AiActivityOp::GetApprovals { ids } => {
            let mut seen: Vec<ApprovalId> = Vec::new();
            let mut approvals = Vec::new();
            let mut missing = Vec::new();
            for id in ids.into_iter().take(AI_ACTIVITY_APPROVAL_MAX_IDS) {
                if seen.contains(&id) {
                    continue;
                }
                seen.push(id);
                match catalog.get_approval(id) {
                    Ok(approval) => approvals.push(approval),
                    Err(vitagene_persistence::PersistenceError::SidecarNotFound { .. }) => {
                        missing.push(id);
                    }
                    Err(error) => return Err(persistence_bridge_error("get_approval", error)),
                }
            }
            Ok(AiActivityResult::Approvals(AiActivityApprovals {
                approvals,
                missing,
            }))
        }
        AiActivityOp::ListPolicyGrants {
            world_id,
            branch_id,
            include_inactive,
        } => {
            let query = PolicyGrantQuery {
                world_id: Some(world_id),
                branch_id: Some(branch_id),
                actor_id: None,
                capability: None,
                include_inactive,
            };
            catalog
                .query_policy_grants(&query)
                .map(AiActivityResult::PolicyGrants)
                .map_err(|error| persistence_bridge_error("query_policy_grants", error))
        }
        AiActivityOp::ResearchMetadata { job_ids } => {
            let mut seen: Vec<String> = Vec::new();
            let mut jobs = Vec::new();
            let mut missing = Vec::new();
            for job_id in job_ids.into_iter().take(AI_ACTIVITY_RESEARCH_MAX_IDS) {
                if seen.contains(&job_id) {
                    continue;
                }
                seen.push(job_id.clone());
                match catalog.get_research_job(&job_id) {
                    Ok(job) => {
                        let artifacts =
                            catalog.list_research_artifacts(&job_id).map_err(|error| {
                                persistence_bridge_error("list_research_artifacts", error)
                            })?;
                        jobs.push(AiActivityResearchJob { job, artifacts });
                    }
                    Err(vitagene_persistence::PersistenceError::SidecarNotFound { .. }) => {
                        missing.push(job_id);
                    }
                    Err(error) => {
                        return Err(persistence_bridge_error("get_research_job", error));
                    }
                }
            }
            Ok(AiActivityResult::Research(AiActivityResearchMetadata {
                jobs,
                missing,
            }))
        }
        AiActivityOp::QuotaSnapshot { accounts } => {
            let mut out = Vec::new();
            for (scope, unit) in accounts.into_iter().take(AI_ACTIVITY_QUOTA_MAX_ACCOUNTS) {
                let account = catalog
                    .get_quota_account(&scope, &unit)
                    .map_err(|error| persistence_bridge_error("get_quota_account", error))?;
                let ledger = catalog
                    .list_quota_ledger(&scope, &unit)
                    .map_err(|error| persistence_bridge_error("list_quota_ledger", error))?;
                out.push(AiActivityQuotaAccount { account, ledger });
            }
            Ok(AiActivityResult::Quota(AiActivityQuotaSnapshot {
                accounts: out,
            }))
        }
    }
}

// ---------------------------------------------------------------------------
// Bridge shared state / core state machine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct DeliveredMark {
    world_id: WorldId,
    branch_id: BranchId,
    world_epoch: u64,
    frame_id: u64,
}

struct BridgeShared {
    source_label: &'static str,
    checkpoint_support: CheckpointSupport,
    state: SimState,
    pending: PendingFlags,
    speed_numerator: u32,
    speed_denominator: u32,
    tick: u64,
    revision: u64,
    context: Option<FrameContext>,
    last_frame_id: Option<u64>,
    subscription: Option<FrameSubscriptionV1>,
    slot: Option<Arc<SimFrameV1>>,
    /// True when `accept_frame` overwrote an undelivered frame in the UI
    /// latest-wins slot (UI coalescing, not a source-level gap).
    slot_coalesced: bool,
    last_delivered: Option<DeliveredMark>,
    frames_published: u64,
    frames_delivered: u64,
    coalesced_frames: u64,
    frame_gap_count: u64,
    stale_frames: u64,
    invalid_frames: u64,
    resync_requests: u64,
    command_errors: u64,
    last_error: Option<SimErrorV1>,
    notices: VecDeque<BridgeNotice>,
    query_results: VecDeque<QueryReply>,
    debug_results: VecDeque<DebugReply>,
    checkpoint_results: VecDeque<CheckpointReply>,
    v2_results: VecDeque<V2Reply>,
    debug_events: VecDeque<SimEventV1>,
    worker_stopped: bool,
}

impl BridgeShared {
    fn new(source_label: &'static str, checkpoint_support: CheckpointSupport) -> Self {
        Self {
            source_label,
            checkpoint_support,
            state: SimState::Paused,
            pending: PendingFlags::default(),
            speed_numerator: 1,
            speed_denominator: 1,
            tick: 0,
            revision: 0,
            context: None,
            last_frame_id: None,
            subscription: None,
            slot: None,
            slot_coalesced: false,
            last_delivered: None,
            frames_published: 0,
            frames_delivered: 0,
            coalesced_frames: 0,
            frame_gap_count: 0,
            stale_frames: 0,
            invalid_frames: 0,
            resync_requests: 0,
            command_errors: 0,
            last_error: None,
            notices: VecDeque::new(),
            query_results: VecDeque::new(),
            debug_results: VecDeque::new(),
            checkpoint_results: VecDeque::new(),
            v2_results: VecDeque::new(),
            debug_events: VecDeque::new(),
            worker_stopped: false,
        }
    }

    fn record_query_result(
        &mut self,
        request_id: u128,
        result: Result<SimReplyResultV1, SimErrorV1>,
    ) {
        const MAX_QUERY_RESULTS: usize = 32;
        if self.query_results.len() >= MAX_QUERY_RESULTS {
            self.query_results.pop_front();
        }
        self.query_results
            .push_back(QueryReply { request_id, result });
    }

    fn record_debug_result(
        &mut self,
        request_id: u128,
        result: Result<Option<SimReplyResultV1>, SimErrorV1>,
    ) {
        const MAX_DEBUG_RESULTS: usize = 64;
        if self.debug_results.len() >= MAX_DEBUG_RESULTS {
            self.debug_results.pop_front();
        }
        self.debug_results
            .push_back(DebugReply { request_id, result });
    }
    fn record_checkpoint_result(
        &mut self,
        request_id: u128,
        result: Result<Option<SimReplyResultV1>, SimErrorV1>,
    ) {
        const MAX_CHECKPOINT_RESULTS: usize = 64;
        if self.checkpoint_results.len() >= MAX_CHECKPOINT_RESULTS {
            self.checkpoint_results.pop_front();
        }
        self.checkpoint_results
            .push_back(CheckpointReply { request_id, result });
    }

    fn record_v2_result(
        &mut self,
        request_id: u128,
        result: Result<V2BridgeResult, V2BridgeError>,
    ) {
        const MAX_V2_RESULTS: usize = 128;
        if self.v2_results.len() >= MAX_V2_RESULTS {
            self.v2_results.pop_front();
        }
        self.v2_results.push_back(V2Reply { request_id, result });
    }
    fn reset_for_world_activation(&mut self, tick: u64, revision: u64, state: SimState) {
        // Restore/Fork switch world_epoch (and possibly branch_id): old frames
        // and the old protocol FrameContext are invalid. The host clears its
        // subscription; the worker re-subscribes and the next Full frame
        // establishes the new context. Never keep a pre-restore frame in the
        // latest slot.
        self.context = None;
        self.slot = None;
        self.slot_coalesced = false;
        self.last_delivered = None;
        self.last_frame_id = None;
        self.tick = tick;
        self.revision = revision;
        self.state = state;
        self.pending = PendingFlags::default();
        self.subscription = None;
        self.clear_last_error_nonfatal();
    }

    fn record_event(&mut self, event: SimEventV1) {
        const MAX_DEBUG_EVENTS: usize = 256;
        if self.debug_events.len() >= MAX_DEBUG_EVENTS {
            self.debug_events.pop_front();
        }
        self.debug_events.push_back(event);
    }

    fn status(&self) -> BridgeStatus {
        BridgeStatus {
            source_label: self.source_label,
            checkpoint_support: self.checkpoint_support.clone(),
            state: self.state,
            pending: self.pending,
            speed_numerator: self.speed_numerator,
            speed_denominator: self.speed_denominator,
            tick: self.tick,
            revision: self.revision,
            world_id: self.context.map(|ctx| ctx.world_id),
            branch_id: self.context.map(|ctx| ctx.branch_id),
            world_epoch: self.context.map(|ctx| ctx.world_epoch),
            subscription: self.subscription,
            last_frame_id: self.last_frame_id,
            frames_published: self.frames_published,
            frames_delivered: self.frames_delivered,
            coalesced_frames: self.coalesced_frames,
            frame_gap_count: self.frame_gap_count,
            stale_frames: self.stale_frames,
            invalid_frames: self.invalid_frames,
            resync_requests: self.resync_requests,
            command_errors: self.command_errors,
            last_error: self.last_error.clone(),
            worker_stopped: self.worker_stopped,
        }
    }

    fn push_notice(&mut self, notice: BridgeNotice) {
        const MAX_NOTICES: usize = 64;
        if self.notices.len() >= MAX_NOTICES {
            self.notices.pop_front();
        }
        self.notices.push_back(notice);
    }

    fn validate_payload(command: &BridgeCommand) -> Result<(), SimErrorV1> {
        match command {
            BridgeCommand::Step(step) => step
                .validate()
                .map_err(|err| sim_error(SimErrorCode::InvalidPayload, false, err.to_string())),
            BridgeCommand::SetSpeed(speed) => speed
                .validate()
                .map_err(|err| sim_error(SimErrorCode::InvalidPayload, false, err.to_string())),
            BridgeCommand::CheckpointCommand { command, .. } => match command {
                SimCommandV1::Save(save) => save
                    .validate()
                    .map_err(|err| sim_error(SimErrorCode::InvalidPayload, false, err.to_string())),
                SimCommandV1::Fork(fork) => fork
                    .validate()
                    .map_err(|err| sim_error(SimErrorCode::InvalidPayload, false, err.to_string())),
                SimCommandV1::Restore(_) => Ok(()),
                other => Err(sim_error(
                    SimErrorCode::InvalidPayload,
                    false,
                    format!("unsupported checkpoint command: {other:?}"),
                )),
            },
            BridgeCommand::V2Request { payload, .. } => {
                let validated = match payload {
                    SimV2RequestPayloadV1::Propose(propose) => propose.validate(),
                    SimV2RequestPayloadV1::Approve(approve) => approve.validate(),
                    SimV2RequestPayloadV1::Execute(execute) => execute.validate(),
                };
                validated
                    .map_err(|err| sim_error(SimErrorCode::InvalidPayload, false, err.to_string()))
            }
            BridgeCommand::V2Query { payload, .. } => payload
                .validate()
                .map_err(|err| sim_error(SimErrorCode::InvalidPayload, false, err.to_string())),
            BridgeCommand::V2TrustedApprove { request, .. } => request
                .validate()
                .map_err(|err| sim_error(SimErrorCode::InvalidPayload, false, err.to_string())),
            _ => Ok(()),
        }
    }

    /// Protocol state-availability rules, independent of pending flags.
    fn validate_state_only(&self, command: &BridgeCommand) -> Result<(), SimErrorV1> {
        Self::validate_payload(command)?;
        match command {
            BridgeCommand::Play => match self.state {
                SimState::Paused | SimState::Running => Ok(()),
                SimState::Stepping | SimState::Restoring => Err(sim_error(
                    SimErrorCode::Busy,
                    true,
                    "play is unavailable during an active transition",
                )),
                SimState::Error => Err(sim_error(
                    SimErrorCode::RecoveryRequired,
                    false,
                    "play requires restoring a valid world first",
                )),
            },
            BridgeCommand::Pause => match self.state {
                SimState::Running | SimState::Paused => Ok(()),
                SimState::Stepping | SimState::Restoring => Err(sim_error(
                    SimErrorCode::Busy,
                    true,
                    "pause is unavailable during an active transition",
                )),
                SimState::Error => Err(sim_error(
                    SimErrorCode::InvalidState,
                    false,
                    "pause is unavailable in error state",
                )),
            },
            BridgeCommand::Step(_) => match self.state {
                SimState::Paused => Ok(()),
                SimState::Stepping | SimState::Restoring => Err(sim_error(
                    SimErrorCode::Busy,
                    true,
                    "step is unavailable during an active transition",
                )),
                SimState::Running | SimState::Error => Err(sim_error(
                    SimErrorCode::InvalidState,
                    false,
                    "step requires the paused state",
                )),
            },
            BridgeCommand::SetSpeed(_) => match self.state {
                SimState::Paused | SimState::Running | SimState::Stepping => Ok(()),
                SimState::Restoring => Err(sim_error(
                    SimErrorCode::Busy,
                    true,
                    "set speed is unavailable while restoring",
                )),
                SimState::Error => Err(sim_error(
                    SimErrorCode::InvalidState,
                    false,
                    "set speed is unavailable in error state",
                )),
            },
            BridgeCommand::CheckpointCommand { command, .. } => match command {
                SimCommandV1::Save(_) => match self.state {
                    SimState::Paused | SimState::Running | SimState::Stepping => Ok(()),
                    SimState::Restoring => Err(sim_error(
                        SimErrorCode::Busy,
                        true,
                        "save is unavailable while restoring",
                    )),
                    SimState::Error => Err(sim_error(
                        SimErrorCode::InvalidState,
                        false,
                        "save is unavailable in error state",
                    )),
                },
                SimCommandV1::Restore(_) | SimCommandV1::Fork(_) => match self.state {
                    SimState::Paused | SimState::Error => Ok(()),
                    SimState::Running | SimState::Stepping => Err(sim_error(
                        SimErrorCode::InvalidState,
                        false,
                        "restore/fork requires the paused state",
                    )),
                    SimState::Restoring => Err(sim_error(
                        SimErrorCode::Busy,
                        true,
                        "cannot restore/fork while restoring",
                    )),
                },
                _ => Ok(()),
            },
            BridgeCommand::Query { .. }
            | BridgeCommand::DebugCommand { .. }
            | BridgeCommand::V2Request { .. }
            | BridgeCommand::V2Query { .. }
            | BridgeCommand::V2TrustedApprove { .. }
            | BridgeCommand::V2Admin { .. } => Ok(()),
            BridgeCommand::RequestKeyframe => match self.state {
                SimState::Paused | SimState::Running | SimState::Stepping => Ok(()),
                SimState::Restoring => Err(sim_error(
                    SimErrorCode::Busy,
                    true,
                    "keyframe request is unavailable while restoring",
                )),
                SimState::Error => Err(sim_error(
                    SimErrorCode::InvalidState,
                    false,
                    "keyframe request is unavailable in error state",
                )),
            },
            BridgeCommand::Shutdown => Ok(()),
        }
    }

    /// UI-side validation including pending flags and no-op detection.
    fn validate_ui(&self, command: &BridgeCommand) -> Result<CommandOutcome, SimErrorV1> {
        Self::validate_payload(command)?;
        if self.pending.any() {
            match command {
                BridgeCommand::SetSpeed(_)
                | BridgeCommand::Query { .. }
                | BridgeCommand::DebugCommand { .. }
                | BridgeCommand::CheckpointCommand { .. }
                | BridgeCommand::V2Request { .. }
                | BridgeCommand::V2Query { .. }
                | BridgeCommand::V2TrustedApprove { .. }
                | BridgeCommand::V2Admin { .. }
                | BridgeCommand::Shutdown => {}
                _ => return Ok(CommandOutcome::IgnoredPending),
            }
        }
        match command {
            BridgeCommand::Play if self.state == SimState::Running => {
                return Ok(CommandOutcome::IgnoredNoOp);
            }
            BridgeCommand::Pause if self.state == SimState::Paused => {
                return Ok(CommandOutcome::IgnoredNoOp);
            }
            _ => {}
        }
        self.validate_state_only(command)?;
        Ok(CommandOutcome::Queued)
    }

    fn mark_pending(&mut self, command: &BridgeCommand) {
        match command {
            BridgeCommand::Play => self.pending.starting = true,
            BridgeCommand::Pause => self.pending.pausing = true,
            BridgeCommand::Step(_) => self.pending.stepping = true,
            BridgeCommand::RequestKeyframe => self.pending.resyncing = true,
            BridgeCommand::SetSpeed(_)
            | BridgeCommand::Query { .. }
            | BridgeCommand::DebugCommand { .. }
            | BridgeCommand::CheckpointCommand { .. }
            | BridgeCommand::V2Request { .. }
            | BridgeCommand::V2Query { .. }
            | BridgeCommand::V2TrustedApprove { .. }
            | BridgeCommand::V2Admin { .. }
            | BridgeCommand::Shutdown => {}
        }
    }

    fn clear_pending_for(&mut self, command: &BridgeCommand) {
        match command {
            BridgeCommand::Play => self.pending.starting = false,
            BridgeCommand::Pause => {
                self.pending.pausing = false;
                self.pending.starting = false;
            }
            BridgeCommand::Step(_) => {
                self.pending.stepping = false;
                self.pending.starting = false;
            }
            BridgeCommand::RequestKeyframe => self.pending.resyncing = false,
            BridgeCommand::SetSpeed(_)
            | BridgeCommand::Query { .. }
            | BridgeCommand::DebugCommand { .. }
            | BridgeCommand::CheckpointCommand { .. }
            | BridgeCommand::V2Request { .. }
            | BridgeCommand::V2Query { .. }
            | BridgeCommand::V2TrustedApprove { .. }
            | BridgeCommand::V2Admin { .. } => {}
            BridgeCommand::Shutdown => self.pending = PendingFlags::default(),
        }
    }

    fn record_command_error(&mut self, error: SimErrorV1) {
        self.command_errors += 1;
        if error.code == SimErrorCode::Internal {
            self.state = SimState::Error;
            self.pending = PendingFlags::default();
        }
        self.last_error = Some(error.clone());
        self.push_notice(BridgeNotice::CommandError(error));
    }

    fn record_ui_error(&mut self, error: SimErrorV1) {
        self.command_errors += 1;
        self.last_error = Some(error.clone());
        self.push_notice(BridgeNotice::CommandError(error));
    }

    fn clear_last_error_nonfatal(&mut self) {
        if self
            .last_error
            .as_ref()
            .is_some_and(|e| e.code != SimErrorCode::Internal)
        {
            self.last_error = None;
        }
    }

    fn apply_speed(&mut self, numerator: u32, denominator: u32) -> bool {
        if numerator == 0 || denominator == 0 {
            let err = sim_error(
                SimErrorCode::InvalidPayload,
                false,
                "speed numerator/denominator must be non-zero",
            );
            self.record_command_error(err);
            return false;
        }
        self.speed_numerator = numerator;
        self.speed_denominator = denominator;
        true
    }

    fn apply_control_fields(&mut self, control: ControlStateV1) -> bool {
        if control.speed_numerator == 0 || control.speed_denominator == 0 {
            let err = sim_error(
                SimErrorCode::InvalidPayload,
                false,
                "control state reported zero speed",
            );
            self.record_command_error(err);
            return false;
        }
        self.state = control.state;
        self.tick = control.tick;
        self.speed_numerator = control.speed_numerator;
        self.speed_denominator = control.speed_denominator;
        true
    }

    fn complete_command(
        &mut self,
        command: &BridgeCommand,
        result: Result<SimReplyResultV1, SimErrorV1>,
    ) {
        let reply = match result {
            Ok(reply) => reply,
            Err(error) => {
                self.clear_pending_for(command);
                self.record_command_error(error);
                return;
            }
        };
        match (command, reply) {
            (BridgeCommand::Play, SimReplyResultV1::Control(control)) => {
                self.pending.starting = false;
                if self.apply_control_fields(control) {
                    self.clear_last_error_nonfatal();
                }
            }
            (BridgeCommand::Pause, SimReplyResultV1::Control(control)) => {
                self.pending.pausing = false;
                self.pending.starting = false;
                if self.apply_control_fields(control) {
                    self.clear_last_error_nonfatal();
                }
            }
            (BridgeCommand::Step(_), SimReplyResultV1::Step(step)) => {
                self.state = step.state;
                self.tick = step.tick;
                self.pending.stepping = false;
                self.pending.starting = false;
                self.clear_last_error_nonfatal();
            }
            (BridgeCommand::SetSpeed(_), SimReplyResultV1::Speed(speed)) => {
                if self.apply_speed(speed.numerator, speed.denominator) {
                    self.clear_last_error_nonfatal();
                }
            }
            (BridgeCommand::RequestKeyframe, SimReplyResultV1::Keyframe(key)) => {
                match self.subscription {
                    Some(subscription) if subscription.subscription_id == key.subscription_id => {
                        self.resync_requests += 1;
                        self.pending.resyncing = false;
                        self.clear_last_error_nonfatal();
                    }
                    _ => {
                        self.pending.resyncing = false;
                        let err = sim_error(
                            SimErrorCode::NotFound,
                            false,
                            "keyframe reply referenced an unknown subscription",
                        );
                        self.record_command_error(err);
                    }
                }
            }
            (
                BridgeCommand::Query { .. }
                | BridgeCommand::DebugCommand { .. }
                | BridgeCommand::CheckpointCommand { .. }
                | BridgeCommand::V2Request { .. }
                | BridgeCommand::V2Query { .. }
                | BridgeCommand::V2TrustedApprove { .. }
                | BridgeCommand::V2Admin { .. },
                _,
            ) => {}
            _ => {
                self.clear_pending_for(command);
                let err = sim_error(
                    SimErrorCode::Internal,
                    false,
                    format!("unexpected reply variant for {command:?}"),
                );
                self.record_command_error(err);
            }
        }
    }

    fn apply_control(&mut self, control: ControlStateV1) {
        let valid = self.apply_control_fields(control);
        self.pending = PendingFlags::default();
        if valid {
            self.clear_last_error_nonfatal();
        }
    }

    fn record_source_gap(&mut self, gap: FrameGapEventV1) {
        if gap.next_available_frame_id <= gap.last_frame_id {
            let err = sim_error(
                SimErrorCode::InvalidPayload,
                false,
                "source reported an invalid frame gap",
            );
            self.record_command_error(err);
            return;
        }
        self.frame_gap_count += 1;
        self.push_notice(BridgeNotice::FrameGap(gap));
    }

    fn record_source_error(&mut self, error: SimErrorV1) {
        self.state = SimState::Error;
        self.pending = PendingFlags::default();
        self.last_error = Some(error.clone());
        self.push_notice(BridgeNotice::SourceError(error));
    }

    /// Validates and latches a full frame into the latest-frame slot.
    fn accept_frame(&mut self, frame: SimFrameV1) -> Result<Arc<SimFrameV1>, FrameRejection> {
        let frame_id = frame.frame_id;
        let tick = frame.tick;
        let revision = frame.revision;
        if let Err(error) = frame.validate() {
            let detail = error.to_string();
            self.invalid_frames += 1;
            self.push_notice(BridgeNotice::InvalidFrame {
                frame_id,
                detail: detail.clone(),
            });
            return Err(FrameRejection::Invalid(detail));
        }

        if let Some(active) = self.context {
            let stale = |reason: StaleReason| FrameRejection::Stale {
                reason,
                frame_id,
                tick,
                revision,
            };
            if frame.world_id != active.world_id {
                self.stale_frames += 1;
                let rejection = stale(StaleReason::WorldIdMismatch);
                if let FrameRejection::Stale { reason, .. } = rejection {
                    self.push_notice(BridgeNotice::StaleFrame {
                        reason,
                        frame_id,
                        tick,
                        revision,
                    });
                }
                return Err(rejection);
            }
            if frame.branch_id != active.branch_id {
                self.stale_frames += 1;
                let rejection = stale(StaleReason::BranchIdMismatch);
                if let FrameRejection::Stale { reason, .. } = rejection {
                    self.push_notice(BridgeNotice::StaleFrame {
                        reason,
                        frame_id,
                        tick,
                        revision,
                    });
                }
                return Err(rejection);
            }
            if frame.world_epoch != active.world_epoch {
                self.stale_frames += 1;
                let rejection = stale(StaleReason::EpochMismatch);
                if let FrameRejection::Stale { reason, .. } = rejection {
                    self.push_notice(BridgeNotice::StaleFrame {
                        reason,
                        frame_id,
                        tick,
                        revision,
                    });
                }
                return Err(rejection);
            }
            let reason = if self
                .last_frame_id
                .is_some_and(|last_frame_id| frame_id <= last_frame_id)
            {
                Some(StaleReason::FrameIdNotAdvancing)
            } else if revision < active.revision {
                Some(StaleReason::RevisionRegressed)
            } else if tick < active.tick {
                Some(StaleReason::TickRegressed)
            } else if revision == active.revision && tick != active.tick {
                Some(StaleReason::TickRevisionMismatch)
            } else {
                None
            };
            if let Some(reason) = reason {
                self.stale_frames += 1;
                self.push_notice(BridgeNotice::StaleFrame {
                    reason,
                    frame_id,
                    tick,
                    revision,
                });
                return Err(stale(reason));
            }
        }

        self.context = Some(FrameContext::from_frame(&frame));
        self.last_frame_id = Some(frame_id);
        self.tick = tick;
        self.revision = revision;
        if frame.summary.speed_numerator != 0 && frame.summary.speed_denominator != 0 {
            self.speed_numerator = frame.summary.speed_numerator;
            self.speed_denominator = frame.summary.speed_denominator;
        }
        if !self.pending.any() {
            self.state = frame.summary.state;
        }

        let frame = Arc::new(frame);
        if self.slot.is_some() {
            self.coalesced_frames += 1;
            self.slot_coalesced = true;
        }
        self.slot = Some(Arc::clone(&frame));
        self.frames_published += 1;
        Ok(frame)
    }

    fn take_latest(&mut self) -> Option<FrameDelivery> {
        // UI latest-wins coalescing (slot overwrite) must not be reported as a
        // FrameGap: it is normal when the UI render loop dips to/past the host
        // publication rate. True source skips are still detected below when
        // frame ids jump without a slot overwrite (or arrive via FrameGap).
        let coalesced = self.slot_coalesced;
        self.slot_coalesced = false;
        let frame = self.slot.take()?;
        let subscription_id = self
            .subscription
            .map(|subscription| subscription.subscription_id)
            .unwrap_or(SubscriptionId(0));
        let mark = DeliveredMark {
            world_id: frame.world_id,
            branch_id: frame.branch_id,
            world_epoch: frame.world_epoch,
            frame_id: frame.frame_id,
        };
        let gap = match self.last_delivered {
            Some(last)
                if last.world_id == mark.world_id
                    && last.branch_id == mark.branch_id
                    && last.world_epoch == mark.world_epoch =>
            {
                if mark.frame_id > last.frame_id.saturating_add(1) {
                    Some(FrameGapEventV1 {
                        subscription_id,
                        last_frame_id: last.frame_id,
                        next_available_frame_id: mark.frame_id,
                    })
                } else {
                    None
                }
            }
            Some(_) => None,
            None => {
                if mark.frame_id > 1 {
                    Some(FrameGapEventV1 {
                        subscription_id,
                        last_frame_id: 0,
                        next_available_frame_id: mark.frame_id,
                    })
                } else {
                    None
                }
            }
        };
        let gap = if coalesced { None } else { gap };
        self.last_delivered = Some(mark);
        self.frames_delivered += 1;
        if gap.is_some() {
            self.frame_gap_count += 1;
        }
        Some(FrameDelivery { frame, gap })
    }
}

// ---------------------------------------------------------------------------
// Worker loop
// ---------------------------------------------------------------------------

fn process_outputs(
    shared: &Arc<Mutex<BridgeShared>>,
    outputs: Vec<SourceOutput>,
) -> Option<String> {
    let mut resync_reason = None;
    for output in outputs {
        match output {
            SourceOutput::Frame(frame) => {
                let rejection = lock(shared).accept_frame(frame);
                if let Err(rejection) = rejection
                    && resync_reason.is_none()
                {
                    resync_reason = Some(match rejection {
                        FrameRejection::Invalid(detail) => {
                            format!("invalid frame rejected: {detail}")
                        }
                        FrameRejection::Stale { reason, .. } => {
                            format!("stale frame rejected: {}", reason.label())
                        }
                    });
                }
            }
            SourceOutput::Control(control) => lock(shared).apply_control(control),
            SourceOutput::FrameGap(gap) => lock(shared).record_source_gap(gap),
            SourceOutput::Event(event) => lock(shared).record_event(event),
            SourceOutput::Error(error) => lock(shared).record_source_error(error),
        }
    }
    resync_reason
}

fn finish_outputs(
    source: &mut dyn FrameSource,
    shared: &Arc<Mutex<BridgeShared>>,
    outputs: Vec<SourceOutput>,
    allow_resync: bool,
) {
    let Some(reason) = process_outputs(shared, outputs) else {
        return;
    };
    if !allow_resync {
        return;
    }
    let Some(subscription) = lock(shared).subscription else {
        return;
    };
    let request = RequestKeyframeCommandV1 {
        subscription_id: subscription.subscription_id,
    };
    let mut outputs = Vec::new();
    let reply = {
        let mut emit = |output: SourceOutput| outputs.push(output);
        source.apply_command(SimCommandV1::RequestKeyframe(request), &mut emit)
    };
    {
        let mut state = lock(shared);
        match reply {
            Ok(SimReplyResultV1::Keyframe(_)) => {
                state.resync_requests += 1;
                let count = state.resync_requests;
                state.push_notice(BridgeNotice::Resync { reason, count });
            }
            Ok(_) => {
                let err = sim_error(
                    SimErrorCode::Internal,
                    false,
                    "keyframe request returned an unexpected reply",
                );
                state.record_command_error(err);
            }
            Err(error) => state.record_command_error(error),
        }
    }
    let _ = process_outputs(shared, outputs);
}

fn apply_checkpoint_command(
    source: &mut dyn FrameSource,
    shared: &Arc<Mutex<BridgeShared>>,
    command: SimCommandV1,
    frame_rate_hz: u16,
) -> Result<Option<SimReplyResultV1>, SimErrorV1> {
    {
        let state = lock(shared);
        let wrapper = BridgeCommand::CheckpointCommand {
            request_id: 0,
            command: command.clone(),
        };
        state.validate_state_only(&wrapper)?;
    }
    let activates_world = matches!(command, SimCommandV1::Restore(_) | SimCommandV1::Fork(_));
    let mut outputs = Vec::new();
    let result = {
        let mut emit = |output: SourceOutput| outputs.push(output);
        source.apply_command(command, &mut emit)
    };
    let result = match result {
        Ok(result) => result,
        Err(error) => {
            finish_outputs(source, shared, outputs, false);
            return Err(error);
        }
    };
    let activation = match &result {
        SimReplyResultV1::Restore(restore) => Some((restore.tick, restore.revision)),
        SimReplyResultV1::Fork(fork) => Some((fork.tick, fork.revision)),
        _ => None,
    };
    if let Some((tick, revision)) = activation {
        debug_assert!(activates_world);
        lock(shared).reset_for_world_activation(tick, revision, SimState::Paused);
        finish_outputs(source, shared, outputs, false);
        // The host clears its frame subscription on Restore/Fork (epoch
        // change); re-subscribe so the new world publishes an authoritative
        // Full frame establishing branch/epoch/tick/revision/state.
        let subscribe = SubscribeFramesCommandV1 {
            max_rate_hz: frame_rate_hz.clamp(1, SIM_MAX_FRAME_RATE_HZ),
            frame_kind: FrameKindV1::Full,
        };
        let mut sub_outputs = Vec::new();
        let sub_reply = {
            let mut emit = |output: SourceOutput| sub_outputs.push(output);
            source.apply_command(SimCommandV1::SubscribeFrames(subscribe), &mut emit)
        };
        match sub_reply {
            Ok(SimReplyResultV1::FrameSubscription(subscription)) => {
                lock(shared).subscription = Some(subscription);
                source.attach_subscription(subscription);
                finish_outputs(source, shared, sub_outputs, true);
            }
            Ok(_) => {
                let error = sim_error(
                    SimErrorCode::Internal,
                    false,
                    "re-subscribe after restore/fork returned an unexpected reply",
                );
                lock(shared).record_source_error(error);
                finish_outputs(source, shared, sub_outputs, false);
            }
            Err(error) => {
                lock(shared).record_source_error(error);
                finish_outputs(source, shared, sub_outputs, false);
            }
        }
    } else {
        finish_outputs(source, shared, outputs, true);
    }
    Ok(Some(result))
}

fn handle_worker_command(
    source: &mut dyn FrameSource,
    shared: &Arc<Mutex<BridgeShared>>,
    command: BridgeCommand,
    frame_rate_hz: u16,
) -> bool {
    if matches!(command, BridgeCommand::Shutdown) {
        let mut state = lock(shared);
        state.pending = PendingFlags::default();
        state.worker_stopped = true;
        return false;
    }

    // Read-only queries bypass the control-command pending/state matrix: they
    // are correlated by request_id and executed synchronously on the worker.
    let command = match command {
        BridgeCommand::Query { request_id, query } => {
            let result = source.apply_query(query);
            lock(shared).record_query_result(request_id, result);
            return true;
        }
        BridgeCommand::DebugCommand {
            request_id,
            command,
        } => {
            let mut outputs = Vec::new();
            let result = {
                let mut emit = |output: SourceOutput| outputs.push(output);
                source.apply_debug_command(command, &mut emit)
            };
            lock(shared).record_debug_result(request_id, result);
            finish_outputs(source, shared, outputs, false);
            return true;
        }
        BridgeCommand::CheckpointCommand {
            request_id,
            command,
        } => {
            let result = apply_checkpoint_command(source, shared, command, frame_rate_hz);
            lock(shared).record_checkpoint_result(request_id, result);
            return true;
        }
        BridgeCommand::V2Request {
            request_id,
            claimed_actor,
            skill,
            payload,
        } => {
            let mut outputs = Vec::new();
            let result = {
                let mut emit = |output: SourceOutput| outputs.push(output);
                source.apply_v2_request(request_id, claimed_actor, skill, payload, &mut emit)
            };
            lock(shared).record_v2_result(request_id, result);
            finish_outputs(source, shared, outputs, false);
            return true;
        }
        BridgeCommand::V2Query {
            request_id,
            payload,
        } => {
            let mut outputs = Vec::new();
            let result = {
                let mut emit = |output: SourceOutput| outputs.push(output);
                source.apply_v2_query(request_id, payload, &mut emit)
            };
            lock(shared).record_v2_result(request_id, result);
            finish_outputs(source, shared, outputs, false);
            return true;
        }
        BridgeCommand::V2TrustedApprove {
            request_id,
            request,
        } => {
            let mut outputs = Vec::new();
            let result = {
                let mut emit = |output: SourceOutput| outputs.push(output);
                source.apply_v2_trusted_approve(request_id, *request, &mut emit)
            };
            lock(shared).record_v2_result(request_id, result);
            finish_outputs(source, shared, outputs, false);
            return true;
        }
        BridgeCommand::V2Admin { request_id, op } => {
            let mut outputs = Vec::new();
            let result = {
                let mut emit = |output: SourceOutput| outputs.push(output);
                source.apply_v2_admin(op, &mut emit)
            };
            lock(shared).record_v2_result(request_id, result);
            finish_outputs(source, shared, outputs, false);
            return true;
        }
        other => other,
    };

    let sim_command = {
        let mut state = lock(shared);
        if let Err(error) = state.validate_state_only(&command) {
            state.clear_pending_for(&command);
            state.record_command_error(error);
            return true;
        }
        match &command {
            BridgeCommand::Play => SimCommandV1::Play,
            BridgeCommand::Pause => SimCommandV1::Pause,
            BridgeCommand::Step(step) => SimCommandV1::Step(*step),
            BridgeCommand::SetSpeed(speed) => SimCommandV1::SetSpeed(*speed),
            BridgeCommand::RequestKeyframe => {
                let Some(subscription) = state.subscription else {
                    state.clear_pending_for(&command);
                    let err = sim_error(SimErrorCode::NotFound, false, "no frame subscription yet");
                    state.record_command_error(err);
                    return true;
                };
                SimCommandV1::RequestKeyframe(RequestKeyframeCommandV1 {
                    subscription_id: subscription.subscription_id,
                })
            }
            BridgeCommand::Query { .. }
            | BridgeCommand::DebugCommand { .. }
            | BridgeCommand::CheckpointCommand { .. }
            | BridgeCommand::V2Request { .. }
            | BridgeCommand::V2Query { .. }
            | BridgeCommand::V2TrustedApprove { .. }
            | BridgeCommand::V2Admin { .. }
            | BridgeCommand::Shutdown => return false,
        }
    };

    let mut outputs = Vec::new();
    let reply = {
        let mut emit = |output: SourceOutput| outputs.push(output);
        source.apply_command(sim_command, &mut emit)
    };
    lock(shared).complete_command(&command, reply);
    finish_outputs(source, shared, outputs, true);
    true
}

fn worker_loop(
    mut source: Box<dyn FrameSource>,
    rx: Receiver<BridgeCommand>,
    shared: Arc<Mutex<BridgeShared>>,
    config: BridgeConfig,
) {
    // Establish the frame subscription first (protocol session setup).
    let subscribe = SubscribeFramesCommandV1 {
        max_rate_hz: config.frame_rate_hz,
        frame_kind: FrameKindV1::Full,
    };
    let mut outputs = Vec::new();
    let reply = {
        let mut emit = |output: SourceOutput| outputs.push(output);
        source.apply_command(SimCommandV1::SubscribeFrames(subscribe), &mut emit)
    };
    match reply {
        Ok(SimReplyResultV1::FrameSubscription(subscription)) => {
            lock(&shared).subscription = Some(subscription);
            source.attach_subscription(subscription);
        }
        Ok(_) => {
            let err = sim_error(
                SimErrorCode::Internal,
                false,
                "subscribe frames returned an unexpected reply",
            );
            let mut state = lock(&shared);
            state.record_source_error(err);
            state.worker_stopped = true;
            return;
        }
        Err(error) => {
            let mut state = lock(&shared);
            state.record_source_error(error);
            state.worker_stopped = true;
            return;
        }
    }
    finish_outputs(&mut *source, &shared, outputs, true);

    let poll_rate_hz = source.poll_rate_hz(config.frame_rate_hz).max(1);
    let frame_interval = Duration::from_secs_f64(1.0 / f64::from(poll_rate_hz));
    let mut last_poll = Instant::now();
    let mut next_poll = last_poll;

    'worker: loop {
        let running = lock(&shared).state == SimState::Running;
        let command = if running {
            let now = Instant::now();
            if now >= next_poll {
                match rx.try_recv() {
                    Ok(command) => Some(command),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => break 'worker,
                }
            } else {
                match rx.recv_timeout(next_poll.saturating_duration_since(now)) {
                    Ok(command) => Some(command),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break 'worker,
                }
            }
        } else {
            match rx.recv() {
                Ok(command) => {
                    // Do not let a long pause count as elapsed simulation time.
                    last_poll = Instant::now();
                    next_poll = last_poll;
                    Some(command)
                }
                Err(_) => break 'worker,
            }
        };

        if let Some(command) = command {
            if !handle_worker_command(&mut *source, &shared, command, config.frame_rate_hz) {
                break 'worker;
            }
            loop {
                match rx.try_recv() {
                    Ok(command) => {
                        if !handle_worker_command(
                            &mut *source,
                            &shared,
                            command,
                            config.frame_rate_hz,
                        ) {
                            break 'worker;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => break 'worker,
                }
            }
        }

        let running = lock(&shared).state == SimState::Running;
        if running {
            let now = Instant::now();
            if now >= next_poll {
                let elapsed = now.saturating_duration_since(last_poll);
                last_poll = now;
                // Keep the poll phase aligned to the prior deadline instead of
                // `now + interval`: OS sleep overshoot would otherwise drift
                // below the host's 30 Hz publication rate and coalesce frames.
                next_poll += frame_interval;
                while next_poll <= now {
                    next_poll += frame_interval;
                }
                let mut outputs = Vec::new();
                {
                    let mut emit = |output: SourceOutput| outputs.push(output);
                    source.poll(elapsed, &mut emit);
                }
                finish_outputs(&mut *source, &shared, outputs, true);
            }
        } else {
            last_poll = Instant::now();
            next_poll = last_poll;
        }
    }

    let mut state = lock(&shared);
    state.worker_stopped = true;
    state.pending = PendingFlags::default();
}

// ---------------------------------------------------------------------------
// Public bridge handle
// ---------------------------------------------------------------------------

/// UI-facing handle to a bridge worker thread and its latest-frame slot.
pub struct SimBridge {
    command_tx: Option<SyncSender<BridgeCommand>>,
    shared: Arc<Mutex<BridgeShared>>,
    worker: Option<JoinHandle<()>>,
    source_label: &'static str,
    next_query_id: AtomicU64,
    next_v2_id: AtomicU64,
}

impl SimBridge {
    /// Spawns the bridge over the real `vitagene-scheduler` host (default
    /// Genesis G0 phototroph world, seed 42, 8 founders). Desktop startup uses
    /// [`Self::spawn_living_scenario`]; this remains for explicit tools/tests.
    #[allow(dead_code)]
    pub fn spawn_scheduler() -> Result<Self, SimErrorV1> {
        Self::spawn_scheduler_with_config(BridgeConfig::default())
    }

    /// Spawns the real scheduler bridge with an explicit bridge configuration.
    /// The host is backed by a `WorldRepository` at `config.repository_path`
    /// (or [`default_repository_dir`] when `None`); a catalog open failure
    /// falls back to the real host with an honest `CheckpointUnavailable`
    /// status instead of panicking.
    pub fn spawn_scheduler_with_config(config: BridgeConfig) -> Result<Self, SimErrorV1> {
        let repository_dir = config
            .repository_path
            .clone()
            .unwrap_or_else(default_repository_dir);
        let backend = SchedulerBackend::connect_with_repository_dir(&repository_dir)?;
        Ok(Self::spawn(Box::new(backend), config))
    }

    /// Spawns the desktop startup bridge on the real scheduler host with the
    /// "living world" preset (periodic light, 128x128 world, max 512 cells) and
    /// the default on-disk checkpoint repository.
    pub fn spawn_living_scenario() -> Result<Self, SimErrorV1> {
        Self::spawn_living_scenario_with_config(BridgeConfig::default())
    }

    /// Configuration-parameterized variant of [`Self::spawn_living_scenario`]
    /// (tests/custom repository paths).
    pub fn spawn_living_scenario_with_config(config: BridgeConfig) -> Result<Self, SimErrorV1> {
        let repository_dir = config
            .repository_path
            .clone()
            .unwrap_or_else(default_repository_dir);
        let backend = SchedulerBackend::connect_living_with_repository_dir(&repository_dir)?;
        Ok(Self::spawn(Box::new(backend), config))
    }

    /// Spawns the protocol bridge with the deterministic synthetic demo backend
    /// (explicit fallback/tests only; labelled `"SYNTHETIC DEMO"`).
    pub fn spawn_demo(cell_count: usize) -> Self {
        Self::spawn_demo_with_config(cell_count, BridgeConfig::default())
    }

    /// Spawns the demo bridge with an explicit configuration (tests/tuning).
    pub fn spawn_demo_with_config(cell_count: usize, config: BridgeConfig) -> Self {
        Self::spawn(Box::new(DemoFrameBackend::new(cell_count)), config)
    }

    /// Spawns a bridge worker thread owning `source`.
    ///
    /// This is the seam for a future `SchedulerBackend`: pass a `FrameSource`
    /// adapter that forwards protocol commands to the scheduler and emits the
    /// scheduler's `SimFrameV1` frames.
    pub fn spawn(source: Box<dyn FrameSource>, config: BridgeConfig) -> Self {
        let source_label = source.label();
        let checkpoint_support = source.checkpoint_support();
        let frame_rate_hz = if config.frame_rate_hz == 0 {
            DEFAULT_FRAME_RATE_HZ
        } else {
            config.frame_rate_hz.clamp(1, SIM_MAX_FRAME_RATE_HZ)
        };
        let command_queue_capacity = config.command_queue_capacity.max(1);
        let config = BridgeConfig {
            frame_rate_hz,
            command_queue_capacity,
            repository_path: config.repository_path,
        };
        let shared = Arc::new(Mutex::new(BridgeShared::new(
            source_label,
            checkpoint_support,
        )));
        let (command_tx, command_rx) = mpsc::sync_channel(command_queue_capacity);
        let worker_shared = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name("vitagene-simbridge".to_owned())
            .spawn(move || worker_loop(source, command_rx, worker_shared, config))
            .expect("failed to spawn sim bridge worker");
        Self {
            command_tx: Some(command_tx),
            shared,
            worker: Some(worker),
            source_label,
            next_query_id: AtomicU64::new(1),
            next_v2_id: AtomicU64::new(1),
        }
    }

    /// Honest backend label (`"VITAGENE SCHEDULER · HEADLESS CORE"` for the
    /// real source, `"SYNTHETIC DEMO"` for the explicit demo fallback).
    pub fn source_label(&self) -> &'static str {
        self.source_label
    }

    /// Submits a read-only protocol query to the bridge worker. Returns the
    /// UI-side correlation `request_id`; poll [`SimBridge::take_query_results`]
    /// for the correlated reply. Never blocks on the scheduler.
    pub fn query(&self, query: SimQueryV1) -> Result<u128, SimErrorV1> {
        let request_id = u128::from(self.next_query_id.fetch_add(1, Ordering::Relaxed));
        self.command(BridgeCommand::Query { request_id, query })?;
        Ok(request_id)
    }

    /// Convenience wrapper for a `GetCell` query bound to `snapshot`.
    pub fn get_cell(&self, snapshot: SnapshotRefV1, cell_id: u64) -> Result<u128, SimErrorV1> {
        self.query(SimQueryV1::GetCell(GetCellQueryV1 { snapshot, cell_id }))
    }

    /// Convenience wrapper for a `GetGenome` query (read-only Genome Viewer).
    pub fn get_genome(&self, genome: GenomeRefV1) -> Result<u128, SimErrorV1> {
        self.query(SimQueryV1::GetGenome(GetGenomeQueryV1 { genome }))
    }

    /// Convenience wrapper for a `DisassembleGenome` query.
    pub fn disassemble_genome(&self, genome: GenomeRefV1) -> Result<u128, SimErrorV1> {
        self.query(SimQueryV1::DisassembleGenome(DisassembleGenomeQueryV1 {
            genome,
        }))
    }

    /// Convenience wrapper for a `GetTrace` page query.
    pub fn get_trace(
        &self,
        subscription_id: SubscriptionId,
        limit: u32,
        cursor: Option<Vec<u8>>,
    ) -> Result<u128, SimErrorV1> {
        self.query(SimQueryV1::GetTrace(GetTraceQueryV1 {
            subscription_id,
            page: PageRequestV1 { limit, cursor },
        }))
    }

    /// Submits a correlated checkpoint command (`Save`/`Restore`/`Fork`).
    /// Poll [`SimBridge::take_checkpoint_results`] for the correlated reply.
    fn checkpoint_command(&self, command: SimCommandV1) -> Result<u128, SimErrorV1> {
        let request_id = u128::from(self.next_query_id.fetch_add(1, Ordering::Relaxed));
        self.command(BridgeCommand::CheckpointCommand {
            request_id,
            command,
        })?;
        Ok(request_id)
    }
    /// `Save { reason, label, pin }`: returns the request id; the correlated
    /// `CheckpointReply` carries `JobStatusV1` (`Queued`/`Writing`/
    /// `Committed`/`Failed`) once the host accepts the job.
    pub fn save_checkpoint(&self, command: SaveCommandV1) -> Result<u128, SimErrorV1> {
        self.checkpoint_command(SimCommandV1::Save(command))
    }
    /// `Restore { checkpoint_id }`: returns the request id; the correlated
    /// reply carries the host `RestoreResultV1` or a typed error.
    pub fn restore_checkpoint(&self, command: RestoreCommandV1) -> Result<u128, SimErrorV1> {
        self.checkpoint_command(SimCommandV1::Restore(command))
    }
    /// `Fork { checkpoint_id, branch_name }`: returns the request id; the
    /// correlated reply carries `ForkResultV1` or a typed error.
    pub fn fork_checkpoint(&self, command: ForkCommandV1) -> Result<u128, SimErrorV1> {
        self.checkpoint_command(SimCommandV1::Fork(command))
    }
    /// `GetJob`: correlated job status query.
    pub fn get_job(&self, job_id: JobId) -> Result<u128, SimErrorV1> {
        self.query(SimQueryV1::GetJob(GetJobQueryV1 { job_id }))
    }
    /// `GetCheckpoints`: correlated checkpoint list page for `branch_id`.
    pub fn get_checkpoints(
        &self,
        branch_id: BranchId,
        limit: u32,
        cursor: Option<Vec<u8>>,
    ) -> Result<u128, SimErrorV1> {
        self.query(SimQueryV1::GetCheckpoints(GetCheckpointsQueryV1 {
            branch_id,
            page: PageRequestV1 { limit, cursor },
        }))
    }
    /// `GetCheckpoint`: correlated checkpoint summary query.
    pub fn get_checkpoint(&self, checkpoint_id: CheckpointId) -> Result<u128, SimErrorV1> {
        self.query(SimQueryV1::GetCheckpoint(GetCheckpointQueryV1 {
            checkpoint_id,
        }))
    }
    /// Drains correlated query replies since the previous call.
    pub fn take_query_results(&self) -> Vec<QueryReply> {
        lock(&self.shared).query_results.drain(..).collect()
    }

    /// Submits a correlated debugger protocol command. Poll
    /// [`SimBridge::take_debug_results`] / [`SimBridge::take_debug_events`].
    pub fn debug_command(&self, command: SimCommandV1) -> Result<u128, SimErrorV1> {
        let request_id = u128::from(self.next_query_id.fetch_add(1, Ordering::Relaxed));
        self.command(BridgeCommand::DebugCommand {
            request_id,
            command,
        })?;
        Ok(request_id)
    }

    /// `SubscribeTrace`: install a per-subscription trace ring for `filter`.
    pub fn subscribe_trace(
        &self,
        filter: TraceFilterV1,
        capacity: u32,
    ) -> Result<u128, SimErrorV1> {
        self.debug_command(SimCommandV1::SubscribeTrace(SubscribeTraceCommandV1 {
            filter,
            capacity,
        }))
    }

    /// `UnsubscribeTrace`: drop a trace subscription (and stop capturing its cells).
    pub fn unsubscribe_trace(&self, subscription_id: SubscriptionId) -> Result<u128, SimErrorV1> {
        self.debug_command(SimCommandV1::UnsubscribeTrace(UnsubscribeTraceCommandV1 {
            subscription_id,
        }))
    }

    /// `SetBreakpoint`: arm a boundary-evaluated v1 breakpoint.
    pub fn set_breakpoint(
        &self,
        spec: BreakpointSpecV1,
        enabled: bool,
    ) -> Result<u128, SimErrorV1> {
        self.debug_command(SimCommandV1::SetBreakpoint(SetBreakpointCommandV1 {
            spec,
            enabled,
        }))
    }

    /// `RemoveBreakpoint`: remove a breakpoint by ID.
    pub fn remove_breakpoint(&self, breakpoint_id: BreakpointId) -> Result<u128, SimErrorV1> {
        self.debug_command(SimCommandV1::RemoveBreakpoint(RemoveBreakpointCommandV1 {
            breakpoint_id,
        }))
    }

    /// Drains correlated debugger command replies since the previous call.
    pub fn take_debug_results(&self) -> Vec<DebugReply> {
        lock(&self.shared).debug_results.drain(..).collect()
    }
    /// Drains correlated checkpoint command replies since the previous call.
    pub fn take_checkpoint_results(&self) -> Vec<CheckpointReply> {
        lock(&self.shared).checkpoint_results.drain(..).collect()
    }

    /// Drains observational scheduler events since the previous call.
    pub fn take_debug_events(&self) -> Vec<SimEventV1> {
        lock(&self.shared).debug_events.drain(..).collect()
    }

    /// Current worker/core state projection.
    pub fn status(&self) -> BridgeStatus {
        lock(&self.shared).status()
    }

    /// Drains the latest full frame slot. Never blocks on the worker.
    pub fn poll_frame(&self) -> Option<FrameDelivery> {
        lock(&self.shared).take_latest()
    }

    /// Drains explicit bridge notices (gaps, stale/invalid frames, errors, resync).
    pub fn drain_notices(&self) -> Vec<BridgeNotice> {
        lock(&self.shared).notices.drain(..).collect()
    }

    fn send_command(
        &self,
        command: BridgeCommand,
        allow_trusted_approve: bool,
    ) -> Result<CommandOutcome, SimErrorV1> {
        if !allow_trusted_approve && matches!(command, BridgeCommand::V2TrustedApprove { .. }) {
            let err = sim_error(
                SimErrorCode::InvalidArgument,
                false,
                "trusted approval is only available through SimBridge::v2_trusted_approve",
            );
            lock(&self.shared).record_ui_error(err.clone());
            return Err(err);
        }
        let Some(command_tx) = self.command_tx.as_ref() else {
            return Err(sim_error(
                SimErrorCode::Internal,
                false,
                "bridge command channel is closed",
            ));
        };
        let mut shared = lock(&self.shared);
        if shared.worker_stopped {
            let err = sim_error(SimErrorCode::Internal, false, "bridge worker is stopped");
            shared.record_ui_error(err.clone());
            return Err(err);
        }
        let outcome = match shared.validate_ui(&command) {
            Ok(outcome) => outcome,
            Err(error) => {
                shared.record_ui_error(error.clone());
                return Err(error);
            }
        };
        if outcome != CommandOutcome::Queued {
            return Ok(outcome);
        }
        match command_tx.try_send(command.clone()) {
            Ok(()) => {
                shared.mark_pending(&command);
                Ok(CommandOutcome::Queued)
            }
            Err(TrySendError::Full(_)) => {
                let err = sim_error(SimErrorCode::Busy, true, "bridge command queue is full");
                shared.record_ui_error(err.clone());
                Err(err)
            }
            Err(TrySendError::Disconnected(_)) => {
                shared.worker_stopped = true;
                let err = sim_error(
                    SimErrorCode::Internal,
                    false,
                    "bridge worker is not running",
                );
                shared.record_ui_error(err.clone());
                Err(err)
            }
        }
    }

    /// Submits a protocol-typed command to the bounded worker queue.
    pub fn command(&self, command: BridgeCommand) -> Result<CommandOutcome, SimErrorV1> {
        self.send_command(command, false)
    }

    fn next_v2_request_id(&self) -> u128 {
        u128::from(self.next_v2_id.fetch_add(1, Ordering::Relaxed))
    }

    fn send_v2_command(&self, command: BridgeCommand) -> Result<(), V2BridgeError> {
        self.send_command(command, false)
            .map_err(V2BridgeError::Sim)?;
        Ok(())
    }

    /// Untrusted protocol-v2 request path (`SimHost::request_v2`). Approve
    /// requests sent here are rejected by the host as `ApprovalInvalid`; only
    /// [`SimBridge::v2_trusted_approve`] uses the trusted local-UI context.
    pub fn v2_request(
        &self,
        claimed_actor: ActorId,
        payload: SimV2RequestPayloadV1,
    ) -> Result<u128, V2BridgeError> {
        let request_id = self.next_v2_request_id();
        self.send_v2_command(BridgeCommand::V2Request {
            request_id,
            claimed_actor,
            skill: None,
            payload,
        })?;
        Ok(request_id)
    }

    /// Dedicated local trusted-UI approval API. This is the only path that
    /// calls `SimHost::request_v2_trusted_ui` with `trusted_ui_context()`.
    pub fn v2_trusted_approve(&self, request: ApproveProposalV1) -> Result<u128, V2BridgeError> {
        let request_id = self.next_v2_request_id();
        self.send_command(
            BridgeCommand::V2TrustedApprove {
                request_id,
                request: Box::new(request),
            },
            true,
        )
        .map_err(V2BridgeError::Sim)?;
        Ok(request_id)
    }

    fn send_v2_admin(&self, op: V2AdminOp) -> Result<u128, V2BridgeError> {
        let request_id = self.next_v2_request_id();
        self.send_v2_command(BridgeCommand::V2Admin { request_id, op })?;
        Ok(request_id)
    }

    pub fn v2_get_proposal(&self, id: ProposalId) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::GetProposal(id))
    }

    pub fn v2_get_proposal_payload(&self, id: ProposalId) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::GetProposalPayload(id))
    }

    pub fn v2_list_proposals(&self) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::ListProposals)
    }

    pub fn v2_revoke_proposal(&self, id: ProposalId) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::RevokeProposal(id))
    }

    pub fn v2_get_approval(&self, id: ApprovalId) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::GetApproval(id))
    }

    pub fn v2_revoke_approval(&self, id: ApprovalId) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::RevokeApproval(id))
    }

    pub fn v2_query_provenance(&self, filter: ProvenanceFilter) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::QueryProvenance(filter))
    }

    pub fn v2_get_provenance(&self, id: i64) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::GetProvenance(id))
    }

    pub fn v2_list_capabilities(&self, query: PolicyGrantQuery) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::ListCapabilities(query))
    }

    pub fn v2_grant_capability_for_actor(
        &self,
        actor: ActorId,
        capability: impl Into<String>,
        expires_at_tick: u64,
        max_uses: Option<u64>,
    ) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::GrantCapabilityForActor {
            actor,
            capability: capability.into(),
            expires_at_tick,
            max_uses,
        })
    }

    pub fn v2_revoke_capability(&self, grant_id: &str) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::RevokeCapability(grant_id.to_owned()))
    }

    #[allow(dead_code)]
    pub fn v2_set_quota_limits(
        &self,
        scope: &str,
        unit: &str,
        soft_limit: Option<u64>,
        hard_limit: Option<u64>,
    ) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::SetQuotaLimits {
            scope: scope.to_owned(),
            unit: unit.to_owned(),
            soft_limit,
            hard_limit,
        })
    }

    pub fn v2_get_quota_account(&self, scope: &str, unit: &str) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::GetQuotaAccount {
            scope: scope.to_owned(),
            unit: unit.to_owned(),
        })
    }

    pub fn v2_get_idempotency(&self, key: &IdempotencyKey) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::GetIdempotency(key.clone()))
    }

    /// Drains correlated protocol-v2 replies (`V2Reply`) produced by the
    /// worker. Callers poll this on the UI thread.
    pub fn take_v2_results(&self) -> Vec<V2Reply> {
        lock(&self.shared).v2_results.drain(..).collect()
    }

    /// Submits one read-only protocol v2.1 query payload; returns the
    /// client-generated correlation `request_id`. Results arrive through
    /// `take_v2_results` as typed `V2BridgeResult` variants or typed
    /// `V2BridgeError` (`Sim` for transport/codec rejections, `V2` for
    /// domain errors such as `Busy`/`StaleSnapshot`/`StaleEpoch`/
    /// `RevisionConflict`/`InvalidPayload`).
    pub fn v2_query(&self, payload: SimV2QueryPayloadV1) -> Result<u128, V2BridgeError> {
        let request_id = self.next_v2_request_id();
        self.send_v2_command(BridgeCommand::V2Query {
            request_id,
            payload,
        })?;
        Ok(request_id)
    }

    /// `GetAnalytics` (0x4005): metrics time series for `from_tick..=to_tick`
    /// capped at `max_samples` (1..=1024).
    pub fn v2_query_analytics(
        &self,
        snapshot: SnapshotRefV1,
        from_tick: u64,
        to_tick: u64,
        max_samples: u32,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::GetAnalytics(Box::new(
            GetAnalyticsQueryV1 {
                snapshot,
                from_tick,
                to_tick,
                max_samples,
            },
        )))
    }

    /// `GetMilestones` (0x4006): paged milestone events plus optional
    /// canonical `DetectorStateV1`.
    pub fn v2_query_milestones(
        &self,
        snapshot: SnapshotRefV1,
        include_detector_state: bool,
        limit: u32,
        cursor: Option<Vec<u8>>,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::GetMilestones(Box::new(
            GetMilestonesQueryV1 {
                snapshot,
                include_detector_state,
                page: PageRequestV1 { limit, cursor },
            },
        )))
    }

    /// `GetLineage` (0x4004): paged lineage DAG nodes plus optional typed
    /// lineage events (Event Log source).
    pub fn v2_query_lineage(
        &self,
        snapshot: SnapshotRefV1,
        start_lineage_id: Option<u64>,
        include_events: bool,
        limit: u32,
        cursor: Option<Vec<u8>>,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::GetLineage(Box::new(
            GetLineageQueryV1 {
                snapshot,
                start_lineage_id,
                include_events,
                page: PageRequestV1 { limit, cursor },
            },
        )))
    }

    /// `GetBranches` (0x4007): world metadata plus paged branch catalog view.
    pub fn v2_query_branches(
        &self,
        snapshot: SnapshotRefV1,
        limit: u32,
        cursor: Option<Vec<u8>>,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::GetBranches(Box::new(
            GetBranchesQueryV1 {
                snapshot,
                page: PageRequestV1 { limit, cursor },
            },
        )))
    }

    /// `GetOrganism` (0x4003): component-derived organism view for an anchor
    /// cell (VIT-71 Lineage Explorer node/cell provenance).
    pub fn v2_query_organism(
        &self,
        snapshot: SnapshotRefV1,
        anchor_cell_id: u64,
        limit: u32,
        cursor: Option<Vec<u8>>,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::GetOrganism(Box::new(
            GetOrganismQueryV1 {
                snapshot,
                anchor_cell_id,
                page: PageRequestV1 { limit, cursor },
            },
        )))
    }

    /// `GetCellVm` (0x4001): derived GeneVM state (registers, memory, flags,
    /// IP, active gene, fuel, faults, gene states, promoter reasons, epigenome)
    /// bound to a committed snapshot.
    pub fn v2_query_cell_vm(
        &self,
        snapshot: SnapshotRefV1,
        cell_id: u64,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
            snapshot,
            cell_id,
        })))
    }

    /// `GetTraceV2` (0x4008): paged typed trace ring (ip_after,
    /// budget_before/after, full intent payload, promoter reason, hit_count)
    /// for an existing trace subscription.
    pub fn v2_query_trace_v2(
        &self,
        snapshot: SnapshotRefV1,
        subscription_id: SubscriptionId,
        limit: u32,
        cursor: Option<Vec<u8>>,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::GetTraceV2(Box::new(
            GetTraceV2QueryV1 {
                snapshot,
                subscription_id,
                page: PageRequestV1 { limit, cursor },
            },
        )))
    }

    /// `GetField` (0x4002) over an explicit validated `FieldTileRangeV1`.
    pub fn v2_query_field_range(
        &self,
        snapshot: SnapshotRefV1,
        range: FieldTileRangeV1,
        limit: u32,
        cursor: Option<Vec<u8>>,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
            snapshot,
            range,
            page: PageRequestV1 { limit, cursor },
        })))
    }

    /// `GetField` (0x4002): paginated 64x64 field tiles + catalog metadata
    /// for one field/layer range (desktop overlay layers: Light, Nutrients...).
    #[cfg_attr(not(test), allow(dead_code))]
    #[allow(clippy::too_many_arguments)]
    pub fn v2_query_field(
        &self,
        snapshot: SnapshotRefV1,
        field_id: u16,
        layer: u16,
        min_chunk_x: i32,
        min_chunk_y: i32,
        max_chunk_x: i32,
        max_chunk_y: i32,
        limit: u32,
        cursor: Option<Vec<u8>>,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query_field_range(
            snapshot,
            FieldTileRangeV1 {
                field_id,
                layer,
                min_chunk_x,
                min_chunk_y,
                max_chunk_x,
                max_chunk_y,
            },
            limit,
            cursor,
        )
    }

    fn send_world_diagnostics(&self, op: WorldDiagnosticsOp) -> Result<u128, V2BridgeError> {
        let request_id = self.next_v2_request_id();
        self.send_v2_command(BridgeCommand::V2Admin {
            request_id,
            op: V2AdminOp::WorldDiagnostics(op),
        })?;
        Ok(request_id)
    }

    /// Read-only repository catalog snapshot for the World Browser (VIT-71).
    pub fn world_catalog_snapshot(&self) -> Result<u128, V2BridgeError> {
        self.send_world_diagnostics(WorldDiagnosticsOp::CatalogSnapshot)
    }

    /// Read-only repository verify diagnostic (`full = false` quick,
    /// `full = true` full payload/decompress verification).
    pub fn world_verify(&self, full: bool) -> Result<u128, V2BridgeError> {
        self.send_world_diagnostics(WorldDiagnosticsOp::Verify { full })
    }

    /// Staged `.vgs` import validation + collision-policy preview (never
    /// mutates the catalog).
    pub fn world_preview_vgs_import(
        &self,
        path: impl Into<String>,
        collision_policy: ImportCollisionPolicy,
        head_policy: ImportHeadPolicy,
    ) -> Result<u128, V2BridgeError> {
        self.send_world_diagnostics(WorldDiagnosticsOp::PreviewVgsImport {
            path: path.into(),
            collision_policy,
            head_policy,
        })
    }

    /// Staged `.vgs` export closure/path preview (never writes a file).
    pub fn world_preview_vgs_export(
        &self,
        checkpoint_ids: Vec<CheckpointId>,
        output_path: impl Into<String>,
    ) -> Result<u128, V2BridgeError> {
        self.send_world_diagnostics(WorldDiagnosticsOp::PreviewVgsExport {
            checkpoint_ids,
            output_path: output_path.into(),
        })
    }

    fn send_ai_activity(&self, op: AiActivityOp) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::AiActivity(op))
    }

    /// Read-only filtered/paginated provenance query (VIT-73).
    pub fn ai_activity_query_provenance(
        &self,
        query: AiActivityProvenanceQuery,
    ) -> Result<u128, V2BridgeError> {
        self.send_ai_activity(AiActivityOp::QueryProvenance(query))
    }

    /// Read-only proposal metadata list for a world/branch.
    pub fn ai_activity_list_proposals(
        &self,
        world_id: WorldId,
        branch_id: BranchId,
    ) -> Result<u128, V2BridgeError> {
        self.send_ai_activity(AiActivityOp::ListProposals {
            world_id,
            branch_id,
        })
    }

    /// Read-only canonical proposal payload for trusted-UI diff review.
    pub fn ai_activity_get_proposal_payload(
        &self,
        proposal_id: ProposalId,
    ) -> Result<u128, V2BridgeError> {
        self.send_ai_activity(AiActivityOp::GetProposalPayload(proposal_id))
    }

    /// Read-only approval metadata lookup for known approval ids.
    pub fn ai_activity_get_approvals(&self, ids: Vec<ApprovalId>) -> Result<u128, V2BridgeError> {
        self.send_ai_activity(AiActivityOp::GetApprovals { ids })
    }

    /// Read-only policy/capability grant list for a world/branch.
    pub fn ai_activity_list_policy_grants(
        &self,
        world_id: WorldId,
        branch_id: BranchId,
        include_inactive: bool,
    ) -> Result<u128, V2BridgeError> {
        self.send_ai_activity(AiActivityOp::ListPolicyGrants {
            world_id,
            branch_id,
            include_inactive,
        })
    }

    /// Read-only research job/artifact metadata for known job ids.
    pub fn ai_activity_research_metadata(
        &self,
        job_ids: Vec<String>,
    ) -> Result<u128, V2BridgeError> {
        self.send_ai_activity(AiActivityOp::ResearchMetadata { job_ids })
    }

    /// Read-only quota accounts + ledger for explicit (scope, unit) pairs.
    pub fn ai_activity_quota_snapshot(
        &self,
        accounts: Vec<(String, String)>,
    ) -> Result<u128, V2BridgeError> {
        self.send_ai_activity(AiActivityOp::QuotaSnapshot { accounts })
    }

    pub fn play(&self) -> Result<CommandOutcome, SimErrorV1> {
        self.command(BridgeCommand::Play)
    }

    pub fn pause(&self) -> Result<CommandOutcome, SimErrorV1> {
        self.command(BridgeCommand::Pause)
    }

    pub fn step(&self, count: u32) -> Result<CommandOutcome, SimErrorV1> {
        self.command(BridgeCommand::Step(StepCommandV1 { count }))
    }

    pub fn set_speed(
        &self,
        numerator: u32,
        denominator: u32,
    ) -> Result<CommandOutcome, SimErrorV1> {
        self.command(BridgeCommand::SetSpeed(SetSpeedCommandV1 {
            numerator,
            denominator,
        }))
    }

    pub fn request_keyframe(&self) -> Result<CommandOutcome, SimErrorV1> {
        self.command(BridgeCommand::RequestKeyframe)
    }
}

impl Drop for SimBridge {
    fn drop(&mut self) {
        if let Some(command_tx) = self.command_tx.take() {
            let _ = command_tx.try_send(BridgeCommand::Shutdown);
            drop(command_tx);
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        lock(&self.shared).worker_stopped = true;
    }
}

#[cfg(test)]
mod tests {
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
    fn frame_validation_rejects_stale_and_invalid_frames() {
        let world = DemoWorld::new(16);
        let mut shared =
            BridgeShared::new("test", CheckpointSupport::Unavailable("test".to_owned()));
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
        let mut shared =
            BridgeShared::new("test", CheckpointSupport::Unavailable("test".to_owned()));
        shared.subscription = Some(FrameSubscriptionV1 {
            subscription_id: SubscriptionId(7),
            frame_kind: FrameKindV1::Full,
            max_rate_hz: 30,
        });

        for frame_id in 1..=3u64 {
            let frame =
                world.build_frame(frame_id, frame_id - 1, frame_id - 1, SimState::Paused, 1, 1);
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
            let frame =
                world.build_frame(frame_id, frame_id - 1, frame_id - 1, SimState::Paused, 1, 1);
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

    #[test]
    fn command_transitions_follow_protocol_matrix() {
        let mut shared =
            BridgeShared::new("test", CheckpointSupport::Unavailable("test".to_owned()));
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
            let status = bridge.status();
            status.state == SimState::Paused
                && status.tick == 3
                && status.pending == PendingFlags::default()
        }));
        let delivery = stepped.expect("step frame");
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
    fn default_repository_dir_prefers_local_app_data_then_xdg_then_temp() {
        let world = vitagene_scheduler::HOST_WORLD_ID.to_hex();
        let local = default_repository_dir_from(
            Some(std::ffi::OsString::from("C:/Users/test/AppData/Local")),
            Some(std::ffi::OsString::from("C:/xdg")),
            PathBuf::from("C:/temp"),
        );
        assert_eq!(
            local,
            PathBuf::from("C:/Users/test/AppData/Local")
                .join("Vitagene")
                .join("worlds")
                .join(&world)
        );
        let xdg = default_repository_dir_from(
            None,
            Some(std::ffi::OsString::from("C:/xdg")),
            PathBuf::from("C:/temp"),
        );
        assert_eq!(
            xdg,
            PathBuf::from("C:/xdg")
                .join("Vitagene")
                .join("worlds")
                .join(&world)
        );
        let temp = default_repository_dir_from(None, None, PathBuf::from("C:/temp"));
        assert_eq!(
            temp,
            PathBuf::from("C:/temp")
                .join("Vitagene")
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
}

#[cfg(test)]
mod debugger_bridge_tests {
    use super::tests::TestDir;
    use super::*;
    use vitagene_protocol::sim::{BreakpointSpecV1, SimEventPayloadV1, TraceFilterV1};

    const WAIT_TIMEOUT: Duration = Duration::from_secs(5);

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

    fn wait_query(bridge: &SimBridge, request_id: u128) -> Result<SimReplyResultV1, SimErrorV1> {
        let deadline = Instant::now() + WAIT_TIMEOUT;
        loop {
            for reply in bridge.take_query_results() {
                if reply.request_id == request_id {
                    return reply.result;
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for query {request_id}"
            );
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn wait_debug(
        bridge: &SimBridge,
        request_id: u128,
    ) -> Result<Option<SimReplyResultV1>, SimErrorV1> {
        let deadline = Instant::now() + WAIT_TIMEOUT;
        loop {
            for reply in bridge.take_debug_results() {
                if reply.request_id == request_id {
                    return reply.result;
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for debug reply"
            );
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn scheduler_bridge_roundtrips_trace_breakpoints_and_events() {
        let dir = TestDir::new("trace-breakpoints");
        let bridge = SimBridge::spawn_scheduler_with_config(BridgeConfig {
            repository_path: Some(dir.path.clone()),
            ..BridgeConfig::default()
        })
        .expect("scheduler bridge spawns");
        assert!(wait_until(|| bridge.status().subscription.is_some()));

        let caps_id = bridge.query(SimQueryV1::GetCapabilities).unwrap();
        let caps = wait_query(&bridge, caps_id).expect("capabilities");
        match caps {
            SimReplyResultV1::Capabilities(caps) => {
                caps.validate().unwrap();
                assert!(caps.supports_trace);
                assert!(caps.supports_breakpoints);
            }
            other => panic!("unexpected capabilities: {other:?}"),
        }

        let trace_filter = TraceFilterV1 {
            cell_ids: vec![1],
            gene_ids: Vec::new(),
            opcode_mask: None,
            only_faults: false,
            include_registers: true,
            include_memory_writes: true,
            include_intents: true,
        };
        let sub_id = bridge.subscribe_trace(trace_filter, 128).unwrap();
        let subscription = match wait_debug(&bridge, sub_id).expect("subscribe trace") {
            Some(SimReplyResultV1::TraceSubscription(subscription)) => subscription,
            other => panic!("unexpected subscribe trace reply: {other:?}"),
        };
        assert_eq!(subscription.capacity, 128);

        bridge.step(2).unwrap();
        assert!(wait_until(|| {
            let status = bridge.status();
            status.tick == 2 && !status.pending_any()
        }));

        let trace_req = bridge
            .get_trace(subscription.subscription_id, 256, None)
            .unwrap();
        let page = match wait_query(&bridge, trace_req).expect("GetTrace") {
            SimReplyResultV1::TracePage(page) => page,
            other => panic!("unexpected GetTrace reply: {other:?}"),
        };
        assert!(!page.entries.is_empty());
        assert!(
            page.entries
                .iter()
                .all(|entry| entry.tick == 2 && entry.cell_id == 1)
        );

        let bp_req = bridge
            .set_breakpoint(BreakpointSpecV1::Ip { cell_id: 1, ip: 0 }, true)
            .unwrap();
        let bp_id = match wait_debug(&bridge, bp_req).expect("set breakpoint") {
            Some(SimReplyResultV1::Breakpoint(result)) => result.breakpoint_id,
            other => panic!("unexpected SetBreakpoint reply: {other:?}"),
        };

        // The step stops at the completed tick-4 boundary (2 of 5 ticks).
        bridge.step(5).unwrap();
        assert!(wait_until(|| {
            let status = bridge.status();
            status.tick == 4 && !status.pending_any()
        }));
        let events_deadline = Instant::now() + WAIT_TIMEOUT;
        let events = loop {
            let events = bridge.take_debug_events();
            if events
                .iter()
                .any(|event| matches!(event.payload, SimEventPayloadV1::BreakpointHit(_)))
            {
                break events;
            }
            assert!(
                Instant::now() < events_deadline,
                "timed out waiting for BreakpointHit"
            );
            thread::sleep(Duration::from_millis(2));
        };
        let hit = events
            .iter()
            .find_map(|event| match &event.payload {
                SimEventPayloadV1::BreakpointHit(hit) => Some(*hit),
                _ => None,
            })
            .expect("BreakpointHit event through bridge");
        assert_eq!(hit.breakpoint_id, bp_id);
        assert_eq!(hit.hit_tick, 4);
        assert_eq!(hit.cell_id, 1);

        let remove_req = bridge.remove_breakpoint(bp_id).unwrap();
        assert!(
            wait_debug(&bridge, remove_req)
                .expect("remove breakpoint")
                .is_none()
        );
        let unsub_req = bridge
            .unsubscribe_trace(subscription.subscription_id)
            .unwrap();
        assert!(
            wait_debug(&bridge, unsub_req)
                .expect("unsubscribe trace")
                .is_none()
        );
    }
}

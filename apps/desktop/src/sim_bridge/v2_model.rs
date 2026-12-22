#[allow(unused_imports)]
use super::*;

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
    /// Read-only canonical simulator `state_hash` (diagnostics/parity tests).
    StateHash,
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
    /// `GetPhenotype` (0x4009) derived visual phenotype for a genome/cell.
    Phenotype(Box<PhenotypeResultV1>),
    /// `GetPhenotypeTable` (0x400A) compact per-cell visual phenotype table.
    PhenotypeTable(Box<PhenotypeTableV1>),
    /// `GetLineageHead` (0x4014) current committed snapshot head for a
    /// lineage screen generation (v2.4).
    LineageHead(Box<LineageHeadViewV1>),
    /// `GetLineageMap` (0x400F) bounded family map + passport/energy (v2.4).
    LineageMap(Box<LineageMapViewV1>),
    /// `GetLineageJournal` (0x4010) paged family journal events (v2.4).
    LineageJournal(Box<LineageJournalViewV1>),
    /// `CompareGenomes` (0x4011) full genome comparison page (v2.4).
    GenomeComparison(Box<LineageGenomeComparisonViewV1>),
    /// `EvaluatePromoters` (0x4012) promoter truth evaluation (v2.4).
    PromoterEvaluation(Box<LineagePromoterEvaluationViewV1>),
    /// `GetLineageRelationship` (0x4013) confirmed common ancestors (v2.4).
    LineageRelationship(Box<LineageRelationshipViewV1>),
    /// Read-only leaderboard page (`GetGenomeLeaderboard` 0x400C and the
    /// single-row `GetCellScorecard`/`GetGenomeScorecard` views, VIT-140).
    Leaderboard(Box<LeaderboardPageV1>),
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
    /// Canonical `state_hash` read-only diagnostics result.
    StateHash(Digest),
}

/// Correlated reply to a queued protocol-v2 request or admin operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V2Reply {
    pub request_id: u128,
    pub result: Result<V2BridgeResult, V2BridgeError>,
}

#[allow(unused_imports)]
use super::*;

/// Default provenance page size shown in the Activity track.
pub const AI_ACTIVITY_PAGE_LIMIT: usize = 25;

/// Top-level tabs in the AI Activity overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AiActivityTab {
    Activity,
    Approvals,
    Agents,
    Research,
    Quota,
}

impl AiActivityTab {
    pub const ALL: [AiActivityTab; 5] = [
        AiActivityTab::Activity,
        AiActivityTab::Approvals,
        AiActivityTab::Agents,
        AiActivityTab::Research,
        AiActivityTab::Quota,
    ];

    pub const fn index(self) -> usize {
        match self {
            AiActivityTab::Activity => 0,
            AiActivityTab::Approvals => 1,
            AiActivityTab::Agents => 2,
            AiActivityTab::Research => 3,
            AiActivityTab::Quota => 4,
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            AiActivityTab::Activity => "activity",
            AiActivityTab::Approvals => "approvals",
            AiActivityTab::Agents => "agents",
            AiActivityTab::Research => "research",
            AiActivityTab::Quota => "quota",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            AiActivityTab::Activity => "ai.tab.activity",
            AiActivityTab::Approvals => "ai.tab.approvals",
            AiActivityTab::Agents => "ai.tab.agents",
            AiActivityTab::Research => "ai.tab.research",
            AiActivityTab::Quota => "ai.tab.quota",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tab| tab.id() == id)
    }

    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }
}

/// Keyboard focus sections inside the overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AiActivityFocus {
    Tabs,
    List,
    Actions,
}

impl AiActivityFocus {
    pub const ALL: [AiActivityFocus; 3] = [
        AiActivityFocus::Tabs,
        AiActivityFocus::List,
        AiActivityFocus::Actions,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            AiActivityFocus::Tabs => "tabs",
            AiActivityFocus::List => "list",
            AiActivityFocus::Actions => "actions",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            AiActivityFocus::Tabs => "ai.focus.tabs",
            AiActivityFocus::List => "ai.focus.list",
            AiActivityFocus::Actions => "ai.focus.actions",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|focus| focus.id() == id)
    }

    pub fn cycle(self, forward: bool) -> Self {
        let index = Self::ALL.iter().position(|item| *item == self).unwrap_or(0);
        let next = if forward {
            (index + 1) % Self::ALL.len()
        } else {
            (index + Self::ALL.len() - 1) % Self::ALL.len()
        };
        Self::ALL[next]
    }
}

/// Activity kind filter (provenance kinds plus research metadata entries).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActivityKindFilter {
    All,
    InjectGenome,
    ReplaceGenome,
    EnvironmentEdit,
    Research,
}

impl ActivityKindFilter {
    pub const ALL: [ActivityKindFilter; 5] = [
        ActivityKindFilter::All,
        ActivityKindFilter::InjectGenome,
        ActivityKindFilter::ReplaceGenome,
        ActivityKindFilter::EnvironmentEdit,
        ActivityKindFilter::Research,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            ActivityKindFilter::All => "all",
            ActivityKindFilter::InjectGenome => "inject_genome",
            ActivityKindFilter::ReplaceGenome => "replace_genome",
            ActivityKindFilter::EnvironmentEdit => "environment_edit",
            ActivityKindFilter::Research => "research",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            ActivityKindFilter::All => "ai.kind.all",
            ActivityKindFilter::InjectGenome => "ai.kind.inject_genome",
            ActivityKindFilter::ReplaceGenome => "ai.kind.replace_genome",
            ActivityKindFilter::EnvironmentEdit => "ai.kind.environment_edit",
            ActivityKindFilter::Research => "ai.kind.research",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.id() == id)
    }

    pub const fn provenance_kind(self) -> Option<ProvenanceKindV1> {
        match self {
            ActivityKindFilter::InjectGenome => Some(ProvenanceKindV1::ArtificialGenomeInjection),
            ActivityKindFilter::ReplaceGenome => {
                Some(ProvenanceKindV1::ArtificialGenomeReplacement)
            }
            ActivityKindFilter::EnvironmentEdit => Some(ProvenanceKindV1::EnvironmentEdit),
            ActivityKindFilter::All | ActivityKindFilter::Research => None,
        }
    }

    pub const fn includes_research(self) -> bool {
        matches!(self, ActivityKindFilter::All | ActivityKindFilter::Research)
    }

    pub const fn includes_provenance(self) -> bool {
        !matches!(self, ActivityKindFilter::Research)
    }

    pub fn cycle(self, forward: bool) -> Self {
        let index = Self::ALL.iter().position(|item| *item == self).unwrap_or(0);
        let next = if forward {
            (index + 1) % Self::ALL.len()
        } else {
            (index + Self::ALL.len() - 1) % Self::ALL.len()
        };
        Self::ALL[next]
    }
}

/// Tick-window filter for the Activity track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TickWindow {
    All,
    Last100,
    Last1000,
    Last10000,
}

impl TickWindow {
    pub const ALL: [TickWindow; 4] = [
        TickWindow::All,
        TickWindow::Last100,
        TickWindow::Last1000,
        TickWindow::Last10000,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            TickWindow::All => "all",
            TickWindow::Last100 => "100",
            TickWindow::Last1000 => "1000",
            TickWindow::Last10000 => "10000",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            TickWindow::All => "ai.window.all",
            TickWindow::Last100 => "ai.window.100",
            TickWindow::Last1000 => "ai.window.1000",
            TickWindow::Last10000 => "ai.window.10000",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|window| window.id() == id)
    }

    pub const fn span(self) -> Option<u64> {
        match self {
            TickWindow::All => None,
            TickWindow::Last100 => Some(100),
            TickWindow::Last1000 => Some(1000),
            TickWindow::Last10000 => Some(10_000),
        }
    }

    pub fn tick_min(self, current_tick: u64) -> Option<u64> {
        self.span().map(|span| current_tick.saturating_sub(span))
    }

    pub fn cycle(self, forward: bool) -> Self {
        let index = Self::ALL.iter().position(|item| *item == self).unwrap_or(0);
        let next = if forward {
            (index + 1) % Self::ALL.len()
        } else {
            (index + Self::ALL.len() - 1) % Self::ALL.len()
        };
        Self::ALL[next]
    }
}

/// Honest load state for each read-only resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiLoadState {
    Idle,
    Loading,
    Loaded,
    Empty,
    Error,
    Unavailable,
}

impl AiLoadState {
    pub const fn label_key(self) -> &'static str {
        match self {
            AiLoadState::Idle => "ai.state.idle",
            AiLoadState::Loading => "ai.state.loading",
            AiLoadState::Loaded => "ai.state.loaded",
            AiLoadState::Empty => "ai.state.empty",
            AiLoadState::Error => "ai.state.error",
            AiLoadState::Unavailable => "ai.state.unavailable",
        }
    }

    pub const fn glyph(self) -> &'static str {
        match self {
            AiLoadState::Idle => "○",
            AiLoadState::Loading => "…",
            AiLoadState::Loaded => "✓",
            AiLoadState::Empty => "○",
            AiLoadState::Error => "⚠",
            AiLoadState::Unavailable => "✕",
        }
    }
}

/// Local typed block for approval/policy actions (never fakes host success).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiActivityBlock {
    Unavailable,
    NoSelection,
    ProposalNotOpen,
    ProposalExpired,
    PayloadNotReviewed,
    PayloadMismatch,
    HashMismatch,
    NoActiveGrants,
}

impl AiActivityBlock {
    pub const fn label_key(&self) -> &'static str {
        match self {
            AiActivityBlock::Unavailable => "ai.block.unavailable",
            AiActivityBlock::NoSelection => "ai.block.no_selection",
            AiActivityBlock::ProposalNotOpen => "ai.block.proposal_not_open",
            AiActivityBlock::ProposalExpired => "ai.block.proposal_expired",
            AiActivityBlock::PayloadNotReviewed => "ai.block.payload_not_reviewed",
            AiActivityBlock::PayloadMismatch => "ai.block.payload_mismatch",
            AiActivityBlock::HashMismatch => "ai.block.hash_mismatch",
            AiActivityBlock::NoActiveGrants => "ai.block.no_active_grants",
        }
    }
}

/// Correlated in-flight UI operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiActivityPending {
    LoadProvenance,
    LoadProposals,
    LoadPayload(ProposalId),
    LoadApprovals,
    LoadGrants,
    LoadResearch,
    LoadQuota,
    ApproveProposal(ProposalId),
    RevokeProposal(ProposalId),
    RevokeApproval(ApprovalId),
    RevokeGrant {
        grant_id: String,
        pause_actor: Option<String>,
    },
    GrantCapability {
        actor: String,
        capability: String,
    },
}

/// Progress of one confirmed pause batch (revoke all active intervention
/// grants for an actor).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PauseBatch {
    pub actor: String,
    pub total: usize,
    pub completed: usize,
    pub failed: usize,
}

/// Structured, safe review of a canonical proposal payload. Raw genome bytes
/// and opaque payload bytes are never included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposalReview {
    pub proposal_id: ProposalId,
    pub content_hash: Digest,
    pub computed_hash: Option<Digest>,
    pub hash_matches: bool,
    pub kind_name: &'static str,
    pub target: String,
    pub selection_origin: SelectionOriginV1,
    pub preconditions: PreconditionsV1,
    pub idempotency_key: IdempotencyKey,
    pub genome_before: Option<Digest>,
    pub genome_after: Option<Digest>,
    pub external_delta: ExternalConservationDeltaV1,
    pub operation: Option<String>,
    pub audit_label: Option<String>,
}

impl ProposalReview {
    /// Safe canonical diff summary (never includes genome bytes).
    pub fn summary(&self) -> String {
        let delta = format!(
            "m{} e{}",
            self.external_delta.matter_raw, self.external_delta.energy_raw
        );
        let genome = match (self.genome_before, self.genome_after) {
            (Some(before), Some(after)) => format!(
                " · genome {}… → {}…",
                short_hex(&before.to_hex(), 16),
                short_hex(&after.to_hex(), 16)
            ),
            (None, Some(after)) => format!(" · new genome {}…", short_hex(&after.to_hex(), 16)),
            _ => String::new(),
        };
        let op = self
            .operation
            .as_ref()
            .map(|value| format!(" · {}", sanitize_display(value)))
            .unwrap_or_default();
        let label = self
            .audit_label
            .as_ref()
            .map(|value| format!(" · label {}", sanitize_display(value)))
            .unwrap_or_default();
        format!(
            "{} · {} · origin {}{} · delta {}{}{}",
            self.kind_name,
            sanitize_display(&self.target),
            self.selection_origin.name(),
            genome,
            delta,
            op,
            label
        )
    }
}

/// Build a structured proposal review from canonical payload fields.
pub fn review_proposal_payload(payload: &InterventionProposalV1) -> ProposalReview {
    let computed_hash = compute_proposal_content_hash(
        &payload.preconditions,
        &payload.idempotency_key,
        &payload.intervention,
    )
    .ok();
    let hash_matches = computed_hash.is_some_and(|hash| hash == payload.content_hash);
    let (kind_name, target, genome_before, genome_after, external_delta, operation, audit_label) =
        match &payload.intervention {
            InterventionKindV1::InjectGenome(params) => (
                "InjectGenome",
                format!(
                    "new founder cell @ ({}, {}, {})",
                    params.placement.x_q16_16,
                    params.placement.y_q16_16,
                    params.placement.orientation_q16_16
                ),
                None,
                Some(params.genome.genome_hash()),
                ExternalConservationDeltaV1::new(
                    i64::try_from(params.initial_matter_raw).unwrap_or(i64::MAX),
                    i64::try_from(params.initial_energy_raw).unwrap_or(i64::MAX),
                ),
                None,
                None,
            ),
            InterventionKindV1::ReplaceGenomeResetVm(params) => (
                "ReplaceGenomeResetVm",
                format!("cell #{}", params.cell_id),
                Some(params.expected_current_genome.digest),
                Some(params.replacement_genome.genome_hash()),
                ExternalConservationDeltaV1::default(),
                None,
                None,
            ),
            InterventionKindV1::EditEnvironment(params) => {
                let op = params.operations.first().map(|operation| match operation {
                    vitagene_protocol::sim_v2::EnvironmentOperationV1::SetLightChunk {
                        field_id,
                        layer,
                        chunk_x,
                        chunk_y,
                        target_q16_16,
                    } => format!(
                        "SetLightChunk(field={field_id}, layer={layer}, chunk=({chunk_x},{chunk_y}), target={target_q16_16})"
                    ),
                    vitagene_protocol::sim_v2::EnvironmentOperationV1::ApplyMatterPulse {
                        field_id,
                        layer,
                        chunk_x,
                        chunk_y,
                        delta_q16_16,
                    } => format!(
                        "ApplyMatterPulse(field={field_id}, layer={layer}, chunk=({chunk_x},{chunk_y}), delta={delta_q16_16})"
                    ),
                });
                let (chunk_x, chunk_y) = match params.operations.first() {
                    Some(vitagene_protocol::sim_v2::EnvironmentOperationV1::SetLightChunk {
                        chunk_x,
                        chunk_y,
                        ..
                    })
                    | Some(vitagene_protocol::sim_v2::EnvironmentOperationV1::ApplyMatterPulse {
                        chunk_x,
                        chunk_y,
                        ..
                    }) => (*chunk_x, *chunk_y),
                    None => (0, 0),
                };
                (
                    "EditEnvironment",
                    format!("field chunk ({chunk_x}, {chunk_y})"),
                    None,
                    None,
                    params.declared_external_delta,
                    op,
                    Some(params.audit_label.clone()),
                )
            }
        };
    ProposalReview {
        proposal_id: payload.proposal_id,
        content_hash: payload.content_hash,
        computed_hash,
        hash_matches,
        kind_name,
        target,
        selection_origin: payload.intervention.selection_origin(),
        preconditions: payload.preconditions.clone(),
        idempotency_key: payload.idempotency_key.clone(),
        genome_before,
        genome_after,
        external_delta,
        operation,
        audit_label,
    }
}

/// Derived approval presentation status (stored lifecycle plus tick expiry).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDisplayStatus {
    Active,
    Expired,
    Consumed,
    Revoked,
}

impl ApprovalDisplayStatus {
    pub fn for_stored(approval: &StoredApproval, at_tick: u64) -> Self {
        match approval.state {
            ApprovalState::Consumed => ApprovalDisplayStatus::Consumed,
            ApprovalState::Revoked => ApprovalDisplayStatus::Revoked,
            ApprovalState::Expired => ApprovalDisplayStatus::Expired,
            ApprovalState::Active => {
                if approval.approval.is_expired_at(at_tick) {
                    ApprovalDisplayStatus::Expired
                } else {
                    ApprovalDisplayStatus::Active
                }
            }
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            ApprovalDisplayStatus::Active => "ai.approval.active",
            ApprovalDisplayStatus::Expired => "ai.approval.expired",
            ApprovalDisplayStatus::Consumed => "ai.approval.consumed",
            ApprovalDisplayStatus::Revoked => "ai.approval.revoked",
        }
    }

    pub const fn glyph(self) -> &'static str {
        match self {
            ApprovalDisplayStatus::Active => "✓",
            ApprovalDisplayStatus::Expired => "⚠",
            ApprovalDisplayStatus::Consumed => "■",
            ApprovalDisplayStatus::Revoked => "✕",
        }
    }
}

/// Kind of row in the chronological activity stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiActivityEntryKind {
    Provenance,
    ResearchJob,
    ResearchArtifact,
}

/// One chronological activity/timeline row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiActivityEntry {
    pub tick: u64,
    pub kind: AiActivityEntryKind,
    pub provenance: Option<ProvenanceRecordRow>,
    pub research_job: Option<ResearchJob>,
    pub research_artifact: Option<ResearchArtifact>,
}

/// Complete pure UI state for the AI Activity & provenance overlay.
#[derive(Debug, Clone)]
pub struct AiActivityState {
    pub tab: AiActivityTab,
    pub focus: AiActivityFocus,
    pub actor_filter: Option<String>,
    pub kind_filter: ActivityKindFilter,
    pub branch_scoped: bool,
    pub tick_window: TickWindow,
    pub world_id: Option<WorldId>,
    pub branch_id: Option<BranchId>,
    pub world_epoch: Option<u64>,
    pub current_tick: u64,
    pub host_state: SimState,
    pub repo_available: bool,
    pub unavailable_reason: Option<String>,
    pub activity_index: usize,
    pub selected_proposal: Option<ProposalId>,
    pub selected_approval: Option<ApprovalId>,
    pub selected_actor: Option<String>,
    pub selected_grant_index: usize,
    pub selected_research_index: usize,
    pub selected_quota_index: usize,
    pub provenance_state: AiLoadState,
    pub provenance: Vec<ProvenanceRecordRow>,
    pub provenance_total: usize,
    pub provenance_offset: usize,
    pub provenance_limit: usize,
    pub provenance_has_more: bool,
    pub proposals_state: AiLoadState,
    pub proposals: Vec<StoredProposal>,
    pub payloads: HashMap<ProposalId, InterventionProposalV1>,
    pub payload_loading: Option<ProposalId>,
    pub payload_error: Option<V2BridgeError>,
    pub approvals_state: AiLoadState,
    pub approvals: Vec<StoredApproval>,
    pub approval_missing: Vec<ApprovalId>,
    pub known_approval_ids: Vec<ApprovalId>,
    pub requested_approval_ids: Vec<ApprovalId>,
    pub grants_state: AiLoadState,
    pub grants: Vec<StoredPolicyGrant>,
    pub research_state: AiLoadState,
    pub research_jobs: Vec<AiActivityResearchJob>,
    pub research_missing: Vec<String>,
    pub known_research_job_ids: Vec<String>,
    pub requested_research_ids: Vec<String>,
    pub quota_state: AiLoadState,
    pub quota_accounts: Vec<AiActivityQuotaAccount>,
    pub requested_quota_scopes: Vec<(String, String)>,
    pub session_checkpoints: Vec<(ProposalId, CheckpointId, CheckpointId)>,
    pub pending: Vec<(u128, AiActivityPending)>,
    pub error: Option<V2BridgeError>,
    pub block: Option<AiActivityBlock>,
    pub status_note_key: Option<&'static str>,
    pub pause_confirm: Option<String>,
    pub pause_batch: Option<PauseBatch>,
    pub refresh_needed: bool,
}

//! AI Activity & provenance read-only panel state (VIT-73).
//!
//! Pure, headless-testable UI state for the trusted local AI Activity overlay:
//! - chronological read-only activity track built from immutable sidecar
//!   provenance rows plus known research job/artifact metadata;
//! - approval inbox with payload diff review, content-hash binding, expiry
//!   countdown/tick, single-use markers and trusted-local-UI approve/revoke;
//! - local policy controls backed by the sidecar policy store (list grants,
//!   per-grant revoke, confirmed "pause agent actions" = revoke all active
//!   intervention grants for an actor, resume via explicit re-grant);
//! - research metadata and quota ledger views.
//!
//! Nothing here mutates the simulation world directly and nothing fakes an
//! "online" state: UI status is honest local repository/policy availability.
//! Sidecar schema stores only bounded identifiers/hashes/context and has no
//! prompt/secret/transcript fields; UI/display helpers sanitize text and never
//! render raw opaque payloads or genome bytes.

use std::collections::{BTreeSet, HashMap};

use vitagene_persistence::{
    ApprovalState, PolicyGrantState, ProvenanceRecordRow, ResearchArtifact, ResearchJob,
    StoredApproval, StoredPolicyGrant, StoredProposal,
};
use vitagene_protocol::sim::SimState;
use vitagene_protocol::sim_v2::{
    ActorId, ActorKindV1, ApprovalId, ApprovalV1, ApproveProposalV1, ClientIdentityV1,
    ExternalConservationDeltaV1, IdempotencyKey, InterventionKindV1, InterventionProposalV1,
    PreconditionsV1, ProposalId, ProvenanceKindV1, SelectionOriginV1,
    compute_proposal_content_hash,
};
use vitagene_protocol::{BranchId, CheckpointId, Digest, WorldId};
use vitagene_scheduler::{
    CAP_ALL, CAP_INTERVENTION, CAP_INTERVENTION_EXECUTE, CAP_INTERVENTION_EXECUTE_EDIT_ENVIRONMENT,
    CAP_INTERVENTION_EXECUTE_INJECT_GENOME, CAP_INTERVENTION_EXECUTE_REPLACE_GENOME,
    CAP_INTERVENTION_PROPOSE, CAP_INTERVENTION_WILDCARD, QUOTA_SCOPE_ACTOR_PREFIX,
};

use crate::genome_lab::TRUSTED_UI_ACTOR;
use crate::i18n::sanitize_display;
use crate::interventions::{GRANT_TTL_TICKS, LOCAL_ACTOR_ID, QUOTA_UNIT};
use crate::sim_bridge::{
    AI_ACTIVITY_PROVENANCE_MAX_LIMIT, AiActivityApprovals, AiActivityProvenancePage,
    AiActivityProvenanceQuery, AiActivityQuotaAccount, AiActivityQuotaSnapshot,
    AiActivityResearchJob, AiActivityResearchMetadata, V2BridgeError,
};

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

impl Default for AiActivityState {
    fn default() -> Self {
        Self::new()
    }
}

impl AiActivityState {
    pub fn new() -> Self {
        Self {
            tab: AiActivityTab::Activity,
            focus: AiActivityFocus::Tabs,
            actor_filter: None,
            kind_filter: ActivityKindFilter::All,
            branch_scoped: true,
            tick_window: TickWindow::All,
            world_id: None,
            branch_id: None,
            world_epoch: None,
            current_tick: 0,
            host_state: SimState::Paused,
            repo_available: false,
            unavailable_reason: None,
            activity_index: 0,
            selected_proposal: None,
            selected_approval: None,
            selected_actor: Some(LOCAL_ACTOR_ID.to_owned()),
            selected_grant_index: 0,
            selected_research_index: 0,
            selected_quota_index: 0,
            provenance_state: AiLoadState::Idle,
            provenance: Vec::new(),
            provenance_total: 0,
            provenance_offset: 0,
            provenance_limit: AI_ACTIVITY_PAGE_LIMIT,
            provenance_has_more: false,
            proposals_state: AiLoadState::Idle,
            proposals: Vec::new(),
            payloads: HashMap::new(),
            payload_loading: None,
            payload_error: None,
            approvals_state: AiLoadState::Idle,
            approvals: Vec::new(),
            approval_missing: Vec::new(),
            known_approval_ids: Vec::new(),
            requested_approval_ids: Vec::new(),
            grants_state: AiLoadState::Idle,
            grants: Vec::new(),
            research_state: AiLoadState::Idle,
            research_jobs: Vec::new(),
            research_missing: Vec::new(),
            known_research_job_ids: Vec::new(),
            requested_research_ids: Vec::new(),
            quota_state: AiLoadState::Idle,
            quota_accounts: Vec::new(),
            requested_quota_scopes: Vec::new(),
            session_checkpoints: Vec::new(),
            pending: Vec::new(),
            error: None,
            block: None,
            status_note_key: None,
            pause_confirm: None,
            pause_batch: None,
            refresh_needed: false,
        }
    }

    // -- context / pending ------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub fn observe_context(
        &mut self,
        world_id: Option<WorldId>,
        branch_id: Option<BranchId>,
        world_epoch: Option<u64>,
        current_tick: u64,
        host_state: SimState,
        repo_available: bool,
        unavailable_reason: Option<String>,
    ) {
        let branch_changed = self.branch_id.is_some() && self.branch_id != branch_id;
        let world_changed = self.world_id.is_some() && self.world_id != world_id;
        self.world_id = world_id;
        self.branch_id = branch_id;
        self.world_epoch = world_epoch;
        self.current_tick = current_tick;
        self.host_state = host_state;
        self.repo_available = repo_available;
        self.unavailable_reason = unavailable_reason;
        if branch_changed || world_changed {
            self.refresh_needed = true;
        }
    }

    pub fn begin_pending(&mut self, request_id: u128, op: AiActivityPending) {
        match &op {
            AiActivityPending::LoadProvenance => self.provenance_state = AiLoadState::Loading,
            AiActivityPending::LoadProposals => self.proposals_state = AiLoadState::Loading,
            AiActivityPending::LoadPayload(proposal_id) => {
                self.payload_loading = Some(*proposal_id);
                self.payload_error = None;
            }
            AiActivityPending::LoadApprovals => self.approvals_state = AiLoadState::Loading,
            AiActivityPending::LoadGrants => self.grants_state = AiLoadState::Loading,
            AiActivityPending::LoadResearch => self.research_state = AiLoadState::Loading,
            AiActivityPending::LoadQuota => self.quota_state = AiLoadState::Loading,
            _ => {}
        }
        self.pending.push((request_id, op));
    }

    pub fn take_pending(&mut self, request_id: u128) -> Option<AiActivityPending> {
        let index = self.pending.iter().position(|(id, _)| *id == request_id)?;
        Some(self.pending.remove(index).1)
    }

    pub fn is_pending(&self, request_id: u128) -> bool {
        self.pending.iter().any(|(id, _)| *id == request_id)
    }

    pub fn has_pending_kind(&self, predicate: impl Fn(&AiActivityPending) -> bool) -> bool {
        self.pending.iter().any(|(_, op)| predicate(op))
    }

    pub fn has_pending_work(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn take_refresh_needed(&mut self) -> bool {
        std::mem::take(&mut self.refresh_needed)
    }

    pub fn mark_refresh_needed(&mut self) {
        self.refresh_needed = true;
    }

    pub fn clear_requested_tracking(&mut self) {
        self.requested_approval_ids.clear();
        self.requested_research_ids.clear();
        self.requested_quota_scopes.clear();
    }

    // -- filters / queries ------------------------------------------------

    pub fn active_branch_filter(&self) -> Option<BranchId> {
        if self.branch_scoped {
            self.branch_id
        } else {
            None
        }
    }

    pub fn provenance_query(&self) -> AiActivityProvenanceQuery {
        AiActivityProvenanceQuery {
            world_id: self.world_id,
            branch_id: self.active_branch_filter(),
            tick_min: self.tick_window.tick_min(self.current_tick),
            tick_max: None,
            proposal_id: None,
            approval_id: None,
            actor_id: self.actor_filter.clone(),
            kind: self.kind_filter.provenance_kind(),
            offset: self.provenance_offset.min(u32::MAX as usize) as u32,
            limit: self
                .provenance_limit
                .clamp(1, AI_ACTIVITY_PROVENANCE_MAX_LIMIT as usize) as u32,
        }
    }

    pub fn cycle_actor_filter(&mut self) {
        let actors = self.known_actors();
        let mut options: Vec<Option<String>> = vec![None];
        options.extend(actors.into_iter().map(Some));
        let current = self.actor_filter.as_ref().and_then(|actor| {
            options
                .iter()
                .position(|item| item.as_deref() == Some(actor))
        });
        let next = match current {
            Some(index) if index + 1 < options.len() => index + 1,
            _ => 0,
        };
        self.actor_filter = options[next].clone();
        self.provenance_offset = 0;
    }

    pub fn cycle_kind_filter(&mut self, forward: bool) {
        self.kind_filter = self.kind_filter.cycle(forward);
        self.provenance_offset = 0;
    }

    pub fn toggle_branch_scope(&mut self) {
        self.branch_scoped = !self.branch_scoped;
        self.provenance_offset = 0;
    }

    pub fn cycle_tick_window(&mut self, forward: bool) {
        self.tick_window = self.tick_window.cycle(forward);
        self.provenance_offset = 0;
    }

    pub fn next_page(&mut self) -> bool {
        if !self.provenance_has_more {
            return false;
        }
        self.provenance_offset = self.provenance_offset.saturating_add(self.provenance_limit);
        true
    }

    pub fn prev_page(&mut self) -> bool {
        if self.provenance_offset == 0 {
            return false;
        }
        self.provenance_offset = self.provenance_offset.saturating_sub(self.provenance_limit);
        true
    }

    pub fn known_actors(&self) -> Vec<String> {
        let mut actors = BTreeSet::new();
        actors.insert(LOCAL_ACTOR_ID.to_owned());
        for grant in &self.grants {
            actors.insert(grant.grant.actor_id.as_str().to_owned());
        }
        for row in &self.provenance {
            actors.insert(row.record.actor_id.as_str().to_owned());
        }
        if let Some(selected) = &self.selected_actor {
            actors.insert(selected.clone());
        }
        actors.into_iter().collect()
    }

    pub fn desired_approval_ids(&self) -> Vec<ApprovalId> {
        let mut ids = BTreeSet::new();
        for id in &self.known_approval_ids {
            ids.insert(*id);
        }
        for row in &self.provenance {
            ids.insert(row.record.approval.approval_id);
        }
        ids.into_iter().collect()
    }

    pub fn desired_research_ids(&self) -> Vec<String> {
        let mut ids = BTreeSet::new();
        for id in &self.known_research_job_ids {
            ids.insert(id.clone());
        }
        ids.into_iter().collect()
    }

    pub fn quota_scope_for_actor(actor: &str) -> (String, String) {
        (
            format!("{QUOTA_SCOPE_ACTOR_PREFIX}{actor}"),
            QUOTA_UNIT.to_owned(),
        )
    }

    pub fn desired_quota_scopes(&self) -> Vec<(String, String)> {
        let mut scopes = BTreeSet::new();
        for actor in self.known_actors() {
            scopes.insert(Self::quota_scope_for_actor(&actor));
        }
        scopes.into_iter().collect()
    }

    // -- activity track ---------------------------------------------------

    pub fn activity_entries(&self) -> Vec<AiActivityEntry> {
        let mut entries = Vec::new();
        let tick_min = self.tick_window.tick_min(self.current_tick);
        if self.kind_filter.includes_provenance() {
            for row in &self.provenance {
                if let Some(kind) = self.kind_filter.provenance_kind()
                    && row.record.provenance_kind != kind
                {
                    continue;
                }
                if let Some(actor) = &self.actor_filter
                    && row.record.actor_id.as_str() != actor.as_str()
                {
                    continue;
                }
                if self.branch_scoped
                    && let Some(branch) = self.branch_id
                    && row.context.branch_id != branch
                {
                    continue;
                }
                if let Some(min) = tick_min
                    && row.context.tick < min
                {
                    continue;
                }
                entries.push(AiActivityEntry {
                    tick: row.context.tick,
                    kind: AiActivityEntryKind::Provenance,
                    provenance: Some(row.clone()),
                    research_job: None,
                    research_artifact: None,
                });
            }
        }
        if self.kind_filter.includes_research() && self.actor_filter.is_none() {
            for job in &self.research_jobs {
                if self.branch_scoped
                    && let Some(branch) = self.branch_id
                    && job.job.context.branch_id != branch
                {
                    continue;
                }
                if let Some(min) = tick_min
                    && job.job.context.tick < min
                {
                    continue;
                }
                entries.push(AiActivityEntry {
                    tick: job.job.context.tick,
                    kind: AiActivityEntryKind::ResearchJob,
                    provenance: None,
                    research_job: Some(job.job.clone()),
                    research_artifact: None,
                });
                for artifact in &job.artifacts {
                    if let Some(min) = tick_min
                        && artifact.context.tick < min
                    {
                        continue;
                    }
                    entries.push(AiActivityEntry {
                        tick: artifact.context.tick,
                        kind: AiActivityEntryKind::ResearchArtifact,
                        provenance: None,
                        research_job: None,
                        research_artifact: Some(artifact.clone()),
                    });
                }
            }
        }
        entries.sort_by(|a, b| {
            b.tick.cmp(&a.tick).then_with(|| {
                let rank = |kind| match kind {
                    AiActivityEntryKind::Provenance => 0,
                    AiActivityEntryKind::ResearchJob => 1,
                    AiActivityEntryKind::ResearchArtifact => 2,
                };
                rank(a.kind).cmp(&rank(b.kind)).then_with(|| {
                    let a_id = a
                        .provenance
                        .as_ref()
                        .map(|row| row.id.to_string())
                        .or_else(|| a.research_job.as_ref().map(|job| job.job_id.clone()))
                        .or_else(|| {
                            a.research_artifact
                                .as_ref()
                                .map(|artifact| artifact.artifact_id.clone())
                        })
                        .unwrap_or_default();
                    let b_id = b
                        .provenance
                        .as_ref()
                        .map(|row| row.id.to_string())
                        .or_else(|| b.research_job.as_ref().map(|job| job.job_id.clone()))
                        .or_else(|| {
                            b.research_artifact
                                .as_ref()
                                .map(|artifact| artifact.artifact_id.clone())
                        })
                        .unwrap_or_default();
                    b_id.cmp(&a_id)
                })
            })
        });
        entries
    }

    pub fn session_checkpoints_for(
        &self,
        proposal_id: ProposalId,
    ) -> Option<(CheckpointId, CheckpointId)> {
        self.session_checkpoints
            .iter()
            .rev()
            .find(|(id, _, _)| *id == proposal_id)
            .map(|(_, before, after)| (*before, *after))
    }

    pub fn note_session_checkpoint(
        &mut self,
        proposal_id: ProposalId,
        before: CheckpointId,
        after: CheckpointId,
    ) {
        self.session_checkpoints
            .retain(|(id, _, _)| *id != proposal_id);
        self.session_checkpoints.push((proposal_id, before, after));
    }

    // -- proposals / approvals --------------------------------------------

    pub fn proposal_meta(&self, proposal_id: ProposalId) -> Option<&StoredProposal> {
        self.proposals
            .iter()
            .find(|row| row.proposal_id == proposal_id)
    }

    /// Review of a loaded payload bound to the indexed proposal metadata hash.
    pub fn review_for(&self, proposal_id: ProposalId) -> Option<ProposalReview> {
        let payload = self.payloads.get(&proposal_id)?;
        if payload.proposal_id != proposal_id {
            return None;
        }
        let mut review = review_proposal_payload(payload);
        let meta_matches = self
            .proposal_meta(proposal_id)
            .is_some_and(|meta| meta.content_hash == review.content_hash);
        review.hash_matches = review.hash_matches && meta_matches;
        Some(review)
    }

    pub fn proposal_display_state(&self, proposal: &StoredProposal, at_tick: u64) -> &'static str {
        match proposal.state {
            vitagene_persistence::ProposalState::Open => {
                if at_tick >= proposal.expires_at_tick {
                    "expired"
                } else {
                    "open"
                }
            }
            vitagene_persistence::ProposalState::Consumed => "consumed",
            vitagene_persistence::ProposalState::Revoked => "revoked",
            vitagene_persistence::ProposalState::Expired => "expired",
        }
    }

    pub fn approval_status(&self, approval: &StoredApproval) -> ApprovalDisplayStatus {
        ApprovalDisplayStatus::for_stored(approval, self.current_tick)
    }

    /// Build an explicit trusted-local-UI approval request. Requires the
    /// reviewed payload to exist and its recomputed canonical content hash to
    /// match both the proposal payload and indexed metadata.
    pub fn prepare_approve(
        &mut self,
        proposal_id: ProposalId,
        now_tick: u64,
    ) -> Result<ApproveProposalV1, AiActivityBlock> {
        if !self.repo_available {
            return Err(self.set_block(AiActivityBlock::Unavailable));
        }
        let Some(proposal) = self.proposal_meta(proposal_id).cloned() else {
            return Err(self.set_block(AiActivityBlock::ProposalNotOpen));
        };
        if proposal.state != vitagene_persistence::ProposalState::Open {
            return Err(self.set_block(AiActivityBlock::ProposalNotOpen));
        }
        if now_tick >= proposal.expires_at_tick {
            return Err(self.set_block(AiActivityBlock::ProposalExpired));
        }
        let Some(payload) = self.payloads.get(&proposal_id).cloned() else {
            return Err(self.set_block(AiActivityBlock::PayloadNotReviewed));
        };
        if payload.proposal_id != proposal_id {
            return Err(self.set_block(AiActivityBlock::PayloadMismatch));
        }
        let Some(review) = self.review_for(proposal_id) else {
            return Err(self.set_block(AiActivityBlock::PayloadMismatch));
        };
        if !review.hash_matches
            || payload.content_hash != proposal.content_hash
            || payload.preconditions.branch_id != proposal.context.branch_id
        {
            return Err(self.set_block(AiActivityBlock::HashMismatch));
        }
        let approver = ActorId::new(TRUSTED_UI_ACTOR).expect("static trusted UI actor is valid");
        let request = ApproveProposalV1 {
            proposal_id,
            content_hash: proposal.content_hash,
            approver,
            requested_expires_at_tick: None,
        };
        if request.validate().is_err() {
            return Err(self.set_block(AiActivityBlock::HashMismatch));
        }
        self.block = None;
        self.error = None;
        self.status_note_key = Some("ai.note.approve_prepared");
        Ok(request)
    }

    // -- local actor policy controls -------------------------------------

    pub fn is_intervention_capability(capability: &str) -> bool {
        matches!(
            capability,
            CAP_ALL
                | CAP_INTERVENTION
                | CAP_INTERVENTION_WILDCARD
                | CAP_INTERVENTION_PROPOSE
                | CAP_INTERVENTION_EXECUTE
                | CAP_INTERVENTION_EXECUTE_INJECT_GENOME
                | CAP_INTERVENTION_EXECUTE_REPLACE_GENOME
                | CAP_INTERVENTION_EXECUTE_EDIT_ENVIRONMENT
        ) || capability.starts_with("intervention.")
    }

    pub fn grant_usable_at(grant: &StoredPolicyGrant, at_tick: u64) -> bool {
        grant.state == PolicyGrantState::Active
            && grant.grant.expires_at_tick > at_tick
            && grant.grant.max_uses.is_none_or(|max| grant.uses < max)
    }

    pub fn active_intervention_grants_for(&self, actor: &str) -> Vec<StoredPolicyGrant> {
        self.grants
            .iter()
            .filter(|grant| grant.grant.actor_id.as_str() == actor)
            .filter(|grant| Self::is_intervention_capability(&grant.grant.capability))
            .filter(|grant| Self::grant_usable_at(grant, self.current_tick))
            .cloned()
            .collect()
    }

    pub fn grants_for_selected_actor(&self) -> Vec<StoredPolicyGrant> {
        let actor = self
            .selected_actor
            .clone()
            .unwrap_or_else(|| LOCAL_ACTOR_ID.to_owned());
        let mut list: Vec<StoredPolicyGrant> = self
            .grants
            .iter()
            .filter(|grant| grant.grant.actor_id.as_str() == actor)
            .cloned()
            .collect();
        list.sort_by(|a, b| {
            a.grant
                .capability
                .cmp(&b.grant.capability)
                .then_with(|| a.grant.grant_id.cmp(&b.grant.grant_id))
        });
        list
    }

    pub fn selected_grant(&self) -> Option<StoredPolicyGrant> {
        let list = self.grants_for_selected_actor();
        if list.is_empty() {
            None
        } else {
            Some(list[self.selected_grant_index.min(list.len() - 1)].clone())
        }
    }

    /// First step of the confirmed pause flow. Returns the number of active
    /// intervention grants that would be revoked.
    pub fn request_pause(&mut self, actor: &str) -> Result<usize, AiActivityBlock> {
        if !self.repo_available {
            return Err(self.set_block(AiActivityBlock::Unavailable));
        }
        let active = self.active_intervention_grants_for(actor);
        if active.is_empty() {
            return Err(self.set_block(AiActivityBlock::NoActiveGrants));
        }
        self.pause_confirm = Some(actor.to_owned());
        self.block = None;
        self.error = None;
        self.status_note_key = Some("ai.note.pause_confirm");
        Ok(active.len())
    }

    pub fn cancel_pause(&mut self) {
        self.pause_confirm = None;
    }

    /// Second step of the confirmed pause flow: returns `(actor, grant_ids)`
    /// that the UI must revoke through the policy store.
    pub fn confirm_pause(&mut self) -> Option<(String, Vec<String>)> {
        let actor = self.pause_confirm.take()?;
        let active = self.active_intervention_grants_for(&actor);
        if active.is_empty() {
            self.block = Some(AiActivityBlock::NoActiveGrants);
            return None;
        }
        let ids: Vec<String> = active
            .into_iter()
            .map(|grant| grant.grant.grant_id)
            .collect();
        self.pause_batch = Some(PauseBatch {
            actor: actor.clone(),
            total: ids.len(),
            completed: 0,
            failed: 0,
        });
        self.block = None;
        self.error = None;
        self.status_note_key = Some("ai.note.pause_in_progress");
        Some((actor, ids))
    }

    pub fn pause_confirm_count(&self) -> usize {
        self.pause_confirm
            .as_ref()
            .map(|actor| self.active_intervention_grants_for(actor).len())
            .unwrap_or(0)
    }

    pub fn regrant_ttl_expiry(&self) -> u64 {
        self.current_tick.saturating_add(GRANT_TTL_TICKS)
    }

    // -- results ----------------------------------------------------------

    pub fn record_error(&mut self, error: V2BridgeError) {
        if error.is_core(vitagene_protocol::sim::SimErrorCode::CheckpointUnavailable) {
            self.unavailable_reason = Some(error.detail().to_owned());
        }
        self.error = Some(error);
        self.block = None;
    }

    fn set_block(&mut self, block: AiActivityBlock) -> AiActivityBlock {
        self.block = Some(block.clone());
        self.error = None;
        block
    }

    fn fail_result_state(&mut self, error: V2BridgeError) -> (AiLoadState, Option<V2BridgeError>) {
        if error.is_core(vitagene_protocol::sim::SimErrorCode::CheckpointUnavailable) {
            self.unavailable_reason = Some(error.detail().to_owned());
            (AiLoadState::Unavailable, Some(error))
        } else {
            (AiLoadState::Error, Some(error))
        }
    }

    pub fn apply_provenance_result(
        &mut self,
        result: Result<AiActivityProvenancePage, V2BridgeError>,
    ) {
        match result {
            Ok(page) => {
                self.provenance_state = if page.rows.is_empty() {
                    AiLoadState::Empty
                } else {
                    AiLoadState::Loaded
                };
                self.provenance = page.rows;
                self.provenance_total = page.total_matched;
                self.provenance_offset = page.offset;
                self.provenance_limit = page.limit.max(1);
                self.provenance_has_more = page.has_more;
                self.activity_index = 0;
                self.error = None;
                self.block = None;
            }
            Err(error) => {
                let (state, error) = self.fail_result_state(error);
                self.provenance_state = state;
                self.error = error;
            }
        }
    }

    pub fn apply_proposals_result(&mut self, result: Result<Vec<StoredProposal>, V2BridgeError>) {
        match result {
            Ok(mut list) => {
                list.sort_by(|a, b| {
                    let rank = |state| match state {
                        vitagene_persistence::ProposalState::Open => 0,
                        vitagene_persistence::ProposalState::Consumed => 1,
                        vitagene_persistence::ProposalState::Expired => 2,
                        vitagene_persistence::ProposalState::Revoked => 3,
                    };
                    rank(a.state)
                        .cmp(&rank(b.state))
                        .then_with(|| b.created_at.cmp(&a.created_at))
                        .then_with(|| a.proposal_id.to_hex().cmp(&b.proposal_id.to_hex()))
                });
                self.proposals = list;
                if self
                    .selected_proposal
                    .is_none_or(|id| !self.proposals.iter().any(|row| row.proposal_id == id))
                {
                    self.selected_proposal = self.proposals.first().map(|row| row.proposal_id);
                }
                self.proposals_state = if self.proposals.is_empty() {
                    AiLoadState::Empty
                } else {
                    AiLoadState::Loaded
                };
                self.error = None;
                self.block = None;
            }
            Err(error) => {
                let (state, error) = self.fail_result_state(error);
                self.proposals_state = state;
                self.error = error;
            }
        }
    }

    pub fn apply_payload_result(
        &mut self,
        proposal_id: ProposalId,
        result: Result<InterventionProposalV1, V2BridgeError>,
    ) {
        self.payload_loading = None;
        match result {
            Ok(payload) => {
                if payload.proposal_id != proposal_id {
                    self.block = Some(AiActivityBlock::PayloadMismatch);
                    return;
                }
                self.payloads.insert(proposal_id, payload);
                self.payload_error = None;
                self.error = None;
                self.block = None;
                self.status_note_key = Some("ai.note.payload_loaded");
            }
            Err(error) => {
                self.payload_error = Some(error.clone());
                self.record_error(error);
            }
        }
    }

    pub fn apply_approvals_result(&mut self, result: Result<AiActivityApprovals, V2BridgeError>) {
        match result {
            Ok(mut page) => {
                page.approvals.sort_by(|a, b| {
                    b.approval
                        .issued_at_tick
                        .cmp(&a.approval.issued_at_tick)
                        .then_with(|| {
                            a.approval
                                .approval_id
                                .to_hex()
                                .cmp(&b.approval.approval_id.to_hex())
                        })
                });
                self.approvals = page.approvals;
                self.approval_missing = page.missing;
                self.approvals_state = if self.approvals.is_empty() {
                    AiLoadState::Empty
                } else {
                    AiLoadState::Loaded
                };
                if self.selected_approval.is_none_or(|id| {
                    !self
                        .approvals
                        .iter()
                        .any(|row| row.approval.approval_id == id)
                }) {
                    self.selected_approval =
                        self.approvals.first().map(|row| row.approval.approval_id);
                }
                self.error = None;
            }
            Err(error) => {
                let (state, error) = self.fail_result_state(error);
                self.approvals_state = state;
                self.error = error;
            }
        }
    }

    pub fn apply_grants_result(&mut self, result: Result<Vec<StoredPolicyGrant>, V2BridgeError>) {
        match result {
            Ok(mut grants) => {
                grants.sort_by(|a, b| {
                    a.grant
                        .actor_id
                        .as_str()
                        .cmp(b.grant.actor_id.as_str())
                        .then_with(|| a.grant.capability.cmp(&b.grant.capability))
                        .then_with(|| a.grant.grant_id.cmp(&b.grant.grant_id))
                });
                self.grants = grants;
                self.grants_state = if self.grants.is_empty() {
                    AiLoadState::Empty
                } else {
                    AiLoadState::Loaded
                };
                let actors = self.known_actors();
                if self
                    .selected_actor
                    .as_ref()
                    .is_none_or(|actor| !actors.contains(actor))
                {
                    self.selected_actor = Some(LOCAL_ACTOR_ID.to_owned());
                }
                self.selected_grant_index = 0;
                self.error = None;
            }
            Err(error) => {
                let (state, error) = self.fail_result_state(error);
                self.grants_state = state;
                self.error = error;
            }
        }
    }

    pub fn apply_research_result(
        &mut self,
        result: Result<AiActivityResearchMetadata, V2BridgeError>,
    ) {
        match result {
            Ok(page) => {
                self.research_jobs = page.jobs;
                self.research_missing = page.missing;
                self.research_state = if self.research_jobs.is_empty() {
                    AiLoadState::Empty
                } else {
                    AiLoadState::Loaded
                };
                if self.selected_research_index >= self.research_jobs.len() {
                    self.selected_research_index = self.research_jobs.len().saturating_sub(1);
                }
                self.error = None;
            }
            Err(error) => {
                let (state, error) = self.fail_result_state(error);
                self.research_state = state;
                self.error = error;
            }
        }
    }

    pub fn apply_quota_result(&mut self, result: Result<AiActivityQuotaSnapshot, V2BridgeError>) {
        match result {
            Ok(snapshot) => {
                self.quota_accounts = snapshot.accounts;
                self.quota_state = if self.quota_accounts.is_empty() {
                    AiLoadState::Empty
                } else {
                    AiLoadState::Loaded
                };
                if self.selected_quota_index >= self.quota_accounts.len() {
                    self.selected_quota_index = self.quota_accounts.len().saturating_sub(1);
                }
                self.error = None;
            }
            Err(error) => {
                let (state, error) = self.fail_result_state(error);
                self.quota_state = state;
                self.error = error;
            }
        }
    }

    pub fn apply_approve_result(
        &mut self,
        proposal_id: ProposalId,
        result: Result<ApprovalV1, V2BridgeError>,
    ) {
        match result {
            Ok(approval) => {
                if approval.proposal_id != proposal_id || !approval.single_use {
                    self.block = Some(AiActivityBlock::HashMismatch);
                    return;
                }
                self.track_approval_id(approval.approval_id);
                self.error = None;
                self.block = None;
                self.status_note_key = Some("ai.note.approved");
            }
            Err(error) => {
                if error
                    .is_extension(vitagene_protocol::sim_v2::SimV2ExtensionCode::ProposalExpired)
                {
                    self.block = Some(AiActivityBlock::ProposalExpired);
                }
                self.record_error(error);
            }
        }
    }

    pub fn apply_revoke_approval_result(
        &mut self,
        approval_id: ApprovalId,
        result: Result<(), V2BridgeError>,
    ) {
        match result {
            Ok(()) => {
                if let Some(meta) = self
                    .approvals
                    .iter_mut()
                    .find(|row| row.approval.approval_id == approval_id)
                {
                    meta.state = ApprovalState::Revoked;
                }
                self.error = None;
                self.block = None;
                self.status_note_key = Some("ai.note.approval_revoked");
            }
            Err(error) => self.record_error(error),
        }
    }

    pub fn apply_revoke_proposal_result(
        &mut self,
        proposal_id: ProposalId,
        result: Result<(), V2BridgeError>,
    ) {
        match result {
            Ok(()) => {
                if let Some(meta) = self
                    .proposals
                    .iter_mut()
                    .find(|row| row.proposal_id == proposal_id)
                {
                    meta.state = vitagene_persistence::ProposalState::Revoked;
                }
                self.error = None;
                self.block = None;
                self.status_note_key = Some("ai.note.proposal_revoked");
            }
            Err(error) => self.record_error(error),
        }
    }

    pub fn apply_revoke_grant_result(
        &mut self,
        grant_id: &str,
        pause_actor: Option<String>,
        result: Result<(), V2BridgeError>,
    ) {
        let mut failed = result.is_err();
        match result {
            Ok(()) => {
                if let Some(grant) = self
                    .grants
                    .iter_mut()
                    .find(|row| row.grant.grant_id == grant_id)
                {
                    grant.state = PolicyGrantState::Revoked;
                }
                if pause_actor.is_none() {
                    self.error = None;
                    self.block = None;
                    self.status_note_key = Some("ai.note.grant_revoked");
                }
            }
            Err(error) => {
                self.record_error(error);
            }
        }
        if let Some(actor) = pause_actor {
            let mut finished = false;
            if let Some(batch) = self.pause_batch.as_mut()
                && batch.actor == actor
            {
                batch.completed += 1;
                if failed {
                    batch.failed += 1;
                }
                if batch.completed >= batch.total {
                    finished = true;
                    failed = batch.failed > 0;
                }
            }
            if finished {
                self.pause_batch = None;
                if failed {
                    self.status_note_key = Some("ai.note.pause_partial");
                } else {
                    self.error = None;
                    self.block = None;
                    self.status_note_key = Some("ai.note.paused");
                }
            }
        }
    }

    pub fn apply_grant_capability_result(
        &mut self,
        actor: &str,
        capability: &str,
        result: Result<StoredPolicyGrant, V2BridgeError>,
    ) {
        match result {
            Ok(grant) => {
                if let Some(existing) = self
                    .grants
                    .iter_mut()
                    .find(|row| row.grant.grant_id == grant.grant.grant_id)
                {
                    *existing = grant;
                } else {
                    self.grants.push(grant);
                }
                self.grants.sort_by(|a, b| {
                    a.grant
                        .actor_id
                        .as_str()
                        .cmp(b.grant.actor_id.as_str())
                        .then_with(|| a.grant.capability.cmp(&b.grant.capability))
                        .then_with(|| a.grant.grant_id.cmp(&b.grant.grant_id))
                });
                self.grants_state = AiLoadState::Loaded;
                self.selected_actor = Some(actor.to_owned());
                self.error = None;
                self.block = None;
                self.status_note_key = Some(if capability.ends_with(".propose") {
                    "ai.note.regranted_propose"
                } else {
                    "ai.note.regranted_execute"
                });
            }
            Err(error) => self.record_error(error),
        }
    }

    // -- selection --------------------------------------------------------

    pub fn select_tab(&mut self, tab: AiActivityTab) {
        self.tab = tab;
        self.focus = AiActivityFocus::Tabs;
        self.block = None;
    }

    pub fn cycle_focus(&mut self, forward: bool) {
        self.focus = self.focus.cycle(forward);
    }

    pub fn cycle_proposal(&mut self, delta: i32) {
        if self.proposals.is_empty() {
            self.selected_proposal = None;
            return;
        }
        let current = self
            .selected_proposal
            .and_then(|id| self.proposals.iter().position(|row| row.proposal_id == id))
            .unwrap_or(0) as i32;
        let len = self.proposals.len() as i32;
        let next = (current + delta).rem_euclid(len) as usize;
        self.selected_proposal = Some(self.proposals[next].proposal_id);
    }

    pub fn cycle_approval(&mut self, delta: i32) {
        if self.approvals.is_empty() {
            self.selected_approval = None;
            return;
        }
        let current = self
            .selected_approval
            .and_then(|id| {
                self.approvals
                    .iter()
                    .position(|row| row.approval.approval_id == id)
            })
            .unwrap_or(0) as i32;
        let len = self.approvals.len() as i32;
        let next = (current + delta).rem_euclid(len) as usize;
        self.selected_approval = Some(self.approvals[next].approval.approval_id);
    }

    pub fn cycle_activity(&mut self, delta: i32) {
        let len = self.activity_entries().len() as i32;
        if len == 0 {
            self.activity_index = 0;
        } else {
            let next = (self.activity_index as i32 + delta).rem_euclid(len) as usize;
            self.activity_index = next;
        }
    }

    pub fn cycle_actor_selection(&mut self, delta: i32) {
        let actors = self.known_actors();
        if actors.is_empty() {
            self.selected_actor = None;
            return;
        }
        let current = self
            .selected_actor
            .as_ref()
            .and_then(|actor| actors.iter().position(|item| item == actor))
            .unwrap_or(0) as i32;
        let len = actors.len() as i32;
        let next = (current + delta).rem_euclid(len) as usize;
        self.selected_actor = Some(actors[next].clone());
        self.selected_grant_index = 0;
        self.pause_confirm = None;
    }

    pub fn cycle_grant(&mut self, delta: i32) {
        let len = self.grants_for_selected_actor().len() as i32;
        if len == 0 {
            self.selected_grant_index = 0;
        } else {
            let next = (self.selected_grant_index as i32 + delta).rem_euclid(len) as usize;
            self.selected_grant_index = next;
        }
    }

    pub fn cycle_research(&mut self, delta: i32) {
        let len = self.research_jobs.len() as i32;
        if len == 0 {
            self.selected_research_index = 0;
        } else {
            let next = (self.selected_research_index as i32 + delta).rem_euclid(len) as usize;
            self.selected_research_index = next;
        }
    }

    pub fn cycle_quota(&mut self, delta: i32) {
        let len = self.quota_accounts.len() as i32;
        if len == 0 {
            self.selected_quota_index = 0;
        } else {
            let next = (self.selected_quota_index as i32 + delta).rem_euclid(len) as usize;
            self.selected_quota_index = next;
        }
    }

    pub fn track_approval_id(&mut self, approval_id: ApprovalId) {
        if !self.known_approval_ids.contains(&approval_id) {
            self.known_approval_ids.push(approval_id);
        }
    }

    pub fn track_research_job_id(&mut self, job_id: impl Into<String>) {
        let job_id = job_id.into();
        if !self.known_research_job_ids.contains(&job_id) {
            self.known_research_job_ids.push(job_id);
        }
    }

    // -- display helpers --------------------------------------------------

    /// Honest local connection/policy-store label (never an "online" state).
    pub const fn policy_store_label_key(repo_available: bool) -> &'static str {
        if repo_available {
            "ai.policy_store.available"
        } else {
            "ai.policy_store.unavailable"
        }
    }
}

/// Short hex prefix for compact UI display.
pub fn short_hex(hex: &str, chars: usize) -> String {
    hex.chars().take(chars).collect()
}

/// Canonical actor-kind label key.
pub const fn actor_kind_label_key(kind: ActorKindV1) -> &'static str {
    match kind {
        ActorKindV1::Human => "ai.actor_kind.human",
        ActorKindV1::AiAgent => "ai.actor_kind.ai_agent",
        ActorKindV1::Cli => "ai.actor_kind.cli",
        ActorKindV1::Scenario => "ai.actor_kind.scenario",
        ActorKindV1::System => "ai.actor_kind.system",
    }
}

/// Canonical provenance-kind label key.
pub const fn provenance_kind_label_key(kind: ProvenanceKindV1) -> &'static str {
    match kind {
        ProvenanceKindV1::ArtificialGenomeInjection => "ai.kind.inject_genome",
        ProvenanceKindV1::ArtificialGenomeReplacement => "ai.kind.replace_genome",
        ProvenanceKindV1::EnvironmentEdit => "ai.kind.environment_edit",
    }
}

/// Canonical client-identity label (safe: bounded actor/verifier ids only).
pub fn client_identity_label(identity: &ClientIdentityV1) -> String {
    match identity {
        ClientIdentityV1::Claimed(actor) => {
            format!("claimed {}", sanitize_display(actor.as_str()))
        }
        ClientIdentityV1::Verified { actor, verifier } => format!(
            "verified {} by {}",
            sanitize_display(actor.as_str()),
            sanitize_display(verifier.as_str())
        ),
    }
}

/// Safe single-line provenance summary. Never includes opaque bytes or payloads
/// and sanitizes every free-text metadata field before display.
pub fn provenance_summary(row: &ProvenanceRecordRow) -> String {
    let record = &row.record;
    let skill = record
        .skill
        .as_ref()
        .map(|skill| {
            format!(
                " · skill {}{}",
                sanitize_display(skill.skill_id.as_str()),
                skill
                    .version
                    .as_deref()
                    .map(|version| format!("@{}", sanitize_display(version)))
                    .unwrap_or_default()
            )
        })
        .unwrap_or_default();
    format!(
        "#{} t{} r{} · {} · actor {} ({}) · {}{} · session {:032x} · proposal {}… · approval {}… · hash {}… · origin {} · delta m{} e{} · natural=false · phase {} · world {}… branch {}… epoch {}",
        row.id,
        row.context.tick,
        record.revision,
        provenance_kind_label_key(record.provenance_kind),
        sanitize_display(record.actor_id.as_str()),
        actor_kind_label_key(record.actor_kind),
        skill,
        client_identity_label(&record.client_identity),
        record.session_id,
        short_hex(&record.proposal_id.to_hex(), 12),
        short_hex(&record.approval.approval_id.to_hex(), 12),
        short_hex(&record.content_hash.to_hex(), 16),
        record.selection_origin.name(),
        record.external_delta.matter_raw,
        record.external_delta.energy_raw,
        sanitize_display(&row.context.phase),
        short_hex(&row.context.world_id.to_hex(), 8),
        short_hex(&row.context.branch_id.to_hex(), 8),
        record.world_epoch,
    )
}

/// Build a deterministic headless test record helper? Kept out: tests construct
/// protocol/persistence rows directly through public APIs.
pub fn approval_expiry_countdown(approval: &ApprovalV1, at_tick: u64) -> u64 {
    approval.expires_at_tick.saturating_sub(at_tick)
}

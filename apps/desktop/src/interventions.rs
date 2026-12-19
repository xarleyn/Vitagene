//! AI Activity / Interventions panel state (VIT-65 desktop UI).
//!
//! Pure, headless-testable UI state for the protocol-v2 intervention workflow:
//! local actor policy/capability grants, draft preparation/review for
//! `InjectGenome`/`ReplaceGenomeResetVm`/`EditEnvironment`, propose → trusted
//! local UI approve → execute, revocation controls, proposal/approval lists
//! and read-only provenance/audit inspection.
//!
//! Nothing here mutates the simulation world directly: every host interaction
//! goes through `SimBridge` v2 transport seams and the host enforces default-deny
//! policy, trusted approval, single-use/expiry, idempotency and checkpoints.

use std::fmt;

use vitagene_persistence::{
    ApprovalState, IdempotencyRecord, PolicyGrantState, ProvenanceRecordRow, QuotaAccount,
    StoredApproval, StoredPolicyGrant, StoredProposal,
};
use vitagene_protocol::sim::SimState;
use vitagene_protocol::sim_v2::{
    ActorId, ApprovalId, ApprovalReferenceV1, ApprovalV1, ApproveProposalV1,
    EditEnvironmentProposalV1, EnvironmentOperationV1, ExternalConservationDeltaV1, IdempotencyKey,
    InjectGenomeProposalV1, InterventionAppliedV1, InterventionExecuteV1, InterventionKindV1,
    InterventionOutcomeV1, InterventionProposalV1, PreconditionsV1, ProposalId, ProposalReceiptV1,
    ProposeInterventionV1, ReplaceGenomeResetVmProposalV1, SelectionOriginV1, SpawnPlacementV1,
    compute_proposal_content_hash,
};
use vitagene_protocol::{CheckpointId, Digest, GenomeV1};
use vitagene_scheduler::{
    CAP_INTERVENTION_EXECUTE, CAP_INTERVENTION_EXECUTE_EDIT_ENVIRONMENT,
    CAP_INTERVENTION_EXECUTE_INJECT_GENOME, CAP_INTERVENTION_EXECUTE_REPLACE_GENOME,
    CAP_INTERVENTION_PROPOSE,
};

use crate::genome_lab::{
    ApplyWorldContext, LAB_INJECT_DEFAULT_ENERGY_RAW, LAB_INJECT_DEFAULT_MATTER_RAW,
    TRUSTED_UI_ACTOR,
};
use crate::sim_bridge::V2BridgeError;

/// Fixed local desktop actor identifier used as `claimed_actor` for v2
/// requests. Policy remains default-deny until the local UI grants explicit
/// capabilities.
pub const LOCAL_ACTOR_ID: &str = "vitagene-desktop-local";
/// Default tick TTL for a capability grant issued from the panel.
pub const GRANT_TTL_TICKS: u64 = 100_000;
/// Local UI display/request scope for actor-sidecar quota inspection.
pub const QUOTA_UNIT: &str = vitagene_scheduler::QUOTA_UNIT_REQUEST_COUNT;

/// One capability row shown in the local actor policy section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapabilityChoice {
    pub capability: &'static str,
    pub label_key: &'static str,
}

pub const CAPABILITY_CHOICES: [CapabilityChoice; 5] = [
    CapabilityChoice {
        capability: CAP_INTERVENTION_PROPOSE,
        label_key: "interventions.cap.propose",
    },
    CapabilityChoice {
        capability: CAP_INTERVENTION_EXECUTE,
        label_key: "interventions.cap.execute",
    },
    CapabilityChoice {
        capability: CAP_INTERVENTION_EXECUTE_INJECT_GENOME,
        label_key: "interventions.cap.inject_genome",
    },
    CapabilityChoice {
        capability: CAP_INTERVENTION_EXECUTE_REPLACE_GENOME,
        label_key: "interventions.cap.replace_genome",
    },
    CapabilityChoice {
        capability: CAP_INTERVENTION_EXECUTE_EDIT_ENVIRONMENT,
        label_key: "interventions.cap.edit_environment",
    },
];

/// Status of one requested capability for the local actor at a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapabilityUiStatus {
    Active,
    Expired,
    Exhausted,
    Revoked,
    Missing,
}

impl CapabilityUiStatus {
    pub const fn label_key(self) -> &'static str {
        match self {
            CapabilityUiStatus::Active => "interventions.cap_status.active",
            CapabilityUiStatus::Expired => "interventions.cap_status.expired",
            CapabilityUiStatus::Exhausted => "interventions.cap_status.exhausted",
            CapabilityUiStatus::Revoked => "interventions.cap_status.revoked",
            CapabilityUiStatus::Missing => "interventions.cap_status.missing",
        }
    }

    pub const fn glyph(self) -> &'static str {
        match self {
            CapabilityUiStatus::Active => "✓",
            CapabilityUiStatus::Expired => "⚠",
            CapabilityUiStatus::Exhausted => "■",
            CapabilityUiStatus::Revoked => "✕",
            CapabilityUiStatus::Missing => "○",
        }
    }
}

/// Kind selector for the reviewed intervention draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InterventionKindChoice {
    InjectGenome,
    #[default]
    ReplaceGenomeResetVm,
    EditEnvironment,
}

impl InterventionKindChoice {
    pub const ALL: [InterventionKindChoice; 3] = [
        InterventionKindChoice::InjectGenome,
        InterventionKindChoice::ReplaceGenomeResetVm,
        InterventionKindChoice::EditEnvironment,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            InterventionKindChoice::InjectGenome => "inject_genome",
            InterventionKindChoice::ReplaceGenomeResetVm => "replace_genome",
            InterventionKindChoice::EditEnvironment => "edit_environment",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            InterventionKindChoice::InjectGenome => "interventions.kind.inject_genome",
            InterventionKindChoice::ReplaceGenomeResetVm => "interventions.kind.replace_genome",
            InterventionKindChoice::EditEnvironment => "interventions.kind.edit_environment",
        }
    }

    pub const fn allowed_origins(self) -> &'static [SelectionOriginV1] {
        match self {
            InterventionKindChoice::InjectGenome | InterventionKindChoice::ReplaceGenomeResetVm => {
                &[SelectionOriginV1::UserDirected, SelectionOriginV1::Mixed]
            }
            InterventionKindChoice::EditEnvironment => &[
                SelectionOriginV1::UserDirected,
                SelectionOriginV1::Mixed,
                SelectionOriginV1::ScenarioDirected,
            ],
        }
    }

    pub const fn origin_allowed(self, origin: SelectionOriginV1) -> bool {
        match origin {
            SelectionOriginV1::UserDirected | SelectionOriginV1::Mixed => true,
            SelectionOriginV1::ScenarioDirected => {
                matches!(self, InterventionKindChoice::EditEnvironment)
            }
            _ => false,
        }
    }
}

/// Environment operation selector for the draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EnvironmentOpDraftKind {
    #[default]
    SetLightChunk,
    ApplyMatterPulse,
}

impl EnvironmentOpDraftKind {
    pub const ALL: [EnvironmentOpDraftKind; 2] = [
        EnvironmentOpDraftKind::SetLightChunk,
        EnvironmentOpDraftKind::ApplyMatterPulse,
    ];

    pub const fn label_key(self) -> &'static str {
        match self {
            EnvironmentOpDraftKind::SetLightChunk => "interventions.env_op.light",
            EnvironmentOpDraftKind::ApplyMatterPulse => "interventions.env_op.matter_pulse",
        }
    }
}

/// Editable text fields in the intervention draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InterventionField {
    IdempotencyKey,
    InjectX,
    InjectY,
    InjectOrientation,
    InjectMatter,
    InjectEnergy,
    EnvFieldId,
    EnvLayer,
    EnvChunkX,
    EnvChunkY,
    EnvValue,
    EnvMatterDelta,
    EnvEnergyDelta,
    EnvAuditLabel,
}

impl InterventionField {
    pub const INJECT_FIELDS: [InterventionField; 6] = [
        InterventionField::IdempotencyKey,
        InterventionField::InjectX,
        InterventionField::InjectY,
        InterventionField::InjectOrientation,
        InterventionField::InjectMatter,
        InterventionField::InjectEnergy,
    ];
    pub const REPLACE_FIELDS: [InterventionField; 1] = [InterventionField::IdempotencyKey];
    pub const EDIT_FIELDS: [InterventionField; 9] = [
        InterventionField::IdempotencyKey,
        InterventionField::EnvFieldId,
        InterventionField::EnvLayer,
        InterventionField::EnvChunkX,
        InterventionField::EnvChunkY,
        InterventionField::EnvValue,
        InterventionField::EnvMatterDelta,
        InterventionField::EnvEnergyDelta,
        InterventionField::EnvAuditLabel,
    ];

    pub fn for_kind(kind: InterventionKindChoice) -> &'static [InterventionField] {
        match kind {
            InterventionKindChoice::InjectGenome => &Self::INJECT_FIELDS,
            InterventionKindChoice::ReplaceGenomeResetVm => &Self::REPLACE_FIELDS,
            InterventionKindChoice::EditEnvironment => &Self::EDIT_FIELDS,
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            InterventionField::IdempotencyKey => "interventions.field.idempotency",
            InterventionField::InjectX => "interventions.field.inject_x",
            InterventionField::InjectY => "interventions.field.inject_y",
            InterventionField::InjectOrientation => "interventions.field.inject_orientation",
            InterventionField::InjectMatter => "interventions.field.inject_matter",
            InterventionField::InjectEnergy => "interventions.field.inject_energy",
            InterventionField::EnvFieldId => "interventions.field.env_field_id",
            InterventionField::EnvLayer => "interventions.field.env_layer",
            InterventionField::EnvChunkX => "interventions.field.env_chunk_x",
            InterventionField::EnvChunkY => "interventions.field.env_chunk_y",
            InterventionField::EnvValue => "interventions.field.env_value",
            InterventionField::EnvMatterDelta => "interventions.field.env_matter_delta",
            InterventionField::EnvEnergyDelta => "interventions.field.env_energy_delta",
            InterventionField::EnvAuditLabel => "interventions.field.env_audit_label",
        }
    }
}

/// Draft payload fields for the intervention review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterventionDraft {
    pub kind: InterventionKindChoice,
    pub selection_origin: SelectionOriginV1,
    pub idempotency_key: String,
    pub inject_x_q16_16: String,
    pub inject_y_q16_16: String,
    pub inject_orientation_q16_16: String,
    pub inject_matter_raw: String,
    pub inject_energy_raw: String,
    pub env_op: EnvironmentOpDraftKind,
    pub env_field_id: String,
    pub env_layer: String,
    pub env_chunk_x: String,
    pub env_chunk_y: String,
    pub env_value: String,
    pub env_matter_delta_raw: String,
    pub env_energy_delta_raw: String,
    pub env_audit_label: String,
}

impl Default for InterventionDraft {
    fn default() -> Self {
        Self {
            kind: InterventionKindChoice::ReplaceGenomeResetVm,
            selection_origin: SelectionOriginV1::UserDirected,
            idempotency_key: String::new(),
            inject_x_q16_16: "0".to_owned(),
            inject_y_q16_16: "0".to_owned(),
            inject_orientation_q16_16: "0".to_owned(),
            inject_matter_raw: LAB_INJECT_DEFAULT_MATTER_RAW.to_string(),
            inject_energy_raw: LAB_INJECT_DEFAULT_ENERGY_RAW.to_string(),
            env_op: EnvironmentOpDraftKind::SetLightChunk,
            env_field_id: "1".to_owned(),
            env_layer: "0".to_owned(),
            env_chunk_x: "0".to_owned(),
            env_chunk_y: "0".to_owned(),
            env_value: "65536".to_owned(),
            env_matter_delta_raw: "0".to_owned(),
            env_energy_delta_raw: "0".to_owned(),
            env_audit_label: "desktop-edit".to_owned(),
        }
    }
}

impl InterventionDraft {
    pub fn field_mut(&mut self, field: InterventionField) -> &mut String {
        match field {
            InterventionField::IdempotencyKey => &mut self.idempotency_key,
            InterventionField::InjectX => &mut self.inject_x_q16_16,
            InterventionField::InjectY => &mut self.inject_y_q16_16,
            InterventionField::InjectOrientation => &mut self.inject_orientation_q16_16,
            InterventionField::InjectMatter => &mut self.inject_matter_raw,
            InterventionField::InjectEnergy => &mut self.inject_energy_raw,
            InterventionField::EnvFieldId => &mut self.env_field_id,
            InterventionField::EnvLayer => &mut self.env_layer,
            InterventionField::EnvChunkX => &mut self.env_chunk_x,
            InterventionField::EnvChunkY => &mut self.env_chunk_y,
            InterventionField::EnvValue => &mut self.env_value,
            InterventionField::EnvMatterDelta => &mut self.env_matter_delta_raw,
            InterventionField::EnvEnergyDelta => &mut self.env_energy_delta_raw,
            InterventionField::EnvAuditLabel => &mut self.env_audit_label,
        }
    }

    pub fn field(&self, field: InterventionField) -> &str {
        match field {
            InterventionField::IdempotencyKey => &self.idempotency_key,
            InterventionField::InjectX => &self.inject_x_q16_16,
            InterventionField::InjectY => &self.inject_y_q16_16,
            InterventionField::InjectOrientation => &self.inject_orientation_q16_16,
            InterventionField::InjectMatter => &self.inject_matter_raw,
            InterventionField::InjectEnergy => &self.inject_energy_raw,
            InterventionField::EnvFieldId => &self.env_field_id,
            InterventionField::EnvLayer => &self.env_layer,
            InterventionField::EnvChunkX => &self.env_chunk_x,
            InterventionField::EnvChunkY => &self.env_chunk_y,
            InterventionField::EnvValue => &self.env_value,
            InterventionField::EnvMatterDelta => &self.env_matter_delta_raw,
            InterventionField::EnvEnergyDelta => &self.env_energy_delta_raw,
            InterventionField::EnvAuditLabel => &self.env_audit_label,
        }
    }
}

/// Structured payload diff shown before approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterventionDiff {
    pub kind: InterventionKindChoice,
    pub target: String,
    pub selection_origin: SelectionOriginV1,
    pub genome_before: Option<Digest>,
    pub genome_after: Option<Digest>,
    pub placement: Option<SpawnPlacementV1>,
    pub external_delta: ExternalConservationDeltaV1,
    pub operation: Option<String>,
    pub audit_label: Option<String>,
    pub notes: Vec<&'static str>,
}

/// Prepared canonical proposal bound to the reviewed content hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterventionPreview {
    pub kind: InterventionKindChoice,
    pub selection_origin: SelectionOriginV1,
    pub preconditions: PreconditionsV1,
    pub idempotency_key: IdempotencyKey,
    pub intervention: InterventionKindV1,
    pub propose: ProposeInterventionV1,
    pub content_hash: Digest,
    pub diff: InterventionDiff,
}

impl InterventionPreview {
    pub fn has_plan(&self) -> bool {
        self.propose.preconditions == self.preconditions
            && self.propose.idempotency_key == self.idempotency_key
            && self.propose.intervention == self.intervention
            && self
                .propose
                .compute_content_hash()
                .is_ok_and(|hash| hash == self.content_hash)
    }
}

/// Local review/flow block (never fakes host success).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterventionBlock {
    NoContext,
    NoSelectedCell,
    NoValidatedGenome,
    InvalidDraft(String),
    Protocol(String),
    NotReviewed,
    NotProposed,
    NotApproved,
    ProposalNotOpen,
    ApprovalInvalid,
    ApprovalExpired,
    ApprovalAlreadyUsed,
    ContentMismatch,
    NotDispatched,
}

impl InterventionBlock {
    pub const fn label_key(&self) -> &'static str {
        match self {
            InterventionBlock::NoContext => "interventions.block.no_context",
            InterventionBlock::NoSelectedCell => "interventions.block.no_cell",
            InterventionBlock::NoValidatedGenome => "interventions.block.no_genome",
            InterventionBlock::InvalidDraft(_) => "interventions.block.invalid_draft",
            InterventionBlock::Protocol(_) => "interventions.block.protocol",
            InterventionBlock::NotReviewed => "interventions.block.not_reviewed",
            InterventionBlock::NotProposed => "interventions.block.not_proposed",
            InterventionBlock::NotApproved => "interventions.block.not_approved",
            InterventionBlock::ProposalNotOpen => "interventions.block.proposal_not_open",
            InterventionBlock::ApprovalInvalid => "interventions.block.approval_invalid",
            InterventionBlock::ApprovalExpired => "interventions.block.approval_expired",
            InterventionBlock::ApprovalAlreadyUsed => "interventions.block.approval_used",
            InterventionBlock::ContentMismatch => "interventions.block.content_mismatch",
            InterventionBlock::NotDispatched => "interventions.block.not_dispatched",
        }
    }

    pub fn detail(&self) -> String {
        match self {
            InterventionBlock::InvalidDraft(detail) | InterventionBlock::Protocol(detail) => {
                detail.clone()
            }
            _ => String::new(),
        }
    }
}

impl fmt::Display for InterventionBlock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InterventionBlock::InvalidDraft(detail) => write!(f, "invalid draft: {detail}"),
            InterventionBlock::Protocol(detail) => write!(f, "protocol error: {detail}"),
            other => f.write_str(other.label_key()),
        }
    }
}

/// Keyboard focus section inside the Interventions overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum InterventionFocus {
    Policy,
    #[default]
    Draft,
    Flow,
    Proposals,
    Provenance,
}

impl InterventionFocus {
    pub const ALL: [InterventionFocus; 5] = [
        InterventionFocus::Policy,
        InterventionFocus::Draft,
        InterventionFocus::Flow,
        InterventionFocus::Proposals,
        InterventionFocus::Provenance,
    ];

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

/// Correlated protocol-v2 operation tracked while in flight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterventionOp {
    LoadCapabilities,
    LoadQuota,
    LoadProposals,
    LoadProvenance,
    GrantCapability { capability: String },
    RevokeCapability { grant_id: String },
    Propose,
    Approve,
    Execute,
    ReplayExecute,
    RevokeProposal(ProposalId),
    RevokeApproval(ApprovalId),
    GetProposal(ProposalId),
    GetProposalPayload(ProposalId),
    GetApproval(ApprovalId),
    GetProvenance(i64),
    GetIdempotency,
}

/// Complete pure UI state for the AI Activity / Interventions panel.
#[derive(Debug, Clone)]
pub struct InterventionsState {
    pub actor_id: ActorId,
    pub focus: InterventionFocus,
    pub active_field: Option<InterventionField>,
    pub context: Option<ApplyWorldContext>,
    pub host_state: SimState,
    pub draft: InterventionDraft,
    pub preview: Option<InterventionPreview>,
    pub proposal: Option<InterventionProposalV1>,
    pub proposal_meta: Option<StoredProposal>,
    pub approve_request: Option<ApproveProposalV1>,
    pub approval: Option<ApprovalV1>,
    pub approval_meta: Option<StoredApproval>,
    pub approval_consumed: bool,
    pub execute_request: Option<InterventionExecuteV1>,
    pub applied: Option<InterventionAppliedV1>,
    pub applied_replayed: bool,
    pub applied_history: Vec<InterventionAppliedV1>,
    pub error: Option<V2BridgeError>,
    pub block: Option<InterventionBlock>,
    pub status_note_key: Option<&'static str>,
    pub capabilities: Vec<StoredPolicyGrant>,
    pub capabilities_loaded: bool,
    pub capabilities_loading: bool,
    pub quota: Option<QuotaAccount>,
    pub proposals: Vec<StoredProposal>,
    pub proposals_loaded: bool,
    pub proposals_loading: bool,
    pub selected_proposal: Option<ProposalId>,
    pub selected_payload: Option<InterventionProposalV1>,
    pub provenance: Vec<ProvenanceRecordRow>,
    pub provenance_loaded: bool,
    pub provenance_loading: bool,
    pub selected_provenance: Option<i64>,
    pub known_approvals: Vec<StoredApproval>,
    pub idempotency_record: Option<IdempotencyRecord>,
    pending: Vec<(u128, InterventionOp)>,
}

impl Default for InterventionsState {
    fn default() -> Self {
        Self::new()
    }
}

impl InterventionsState {
    pub fn new() -> Self {
        let actor_id = ActorId::new(LOCAL_ACTOR_ID).expect("static local actor id is valid");
        Self {
            actor_id,
            focus: InterventionFocus::Draft,
            active_field: Some(InterventionField::IdempotencyKey),
            context: None,
            host_state: SimState::Paused,
            draft: InterventionDraft::default(),
            preview: None,
            proposal: None,
            proposal_meta: None,
            approve_request: None,
            approval: None,
            approval_meta: None,
            approval_consumed: false,
            execute_request: None,
            applied: None,
            applied_replayed: false,
            applied_history: Vec::new(),
            error: None,
            block: None,
            status_note_key: None,
            capabilities: Vec::new(),
            capabilities_loaded: false,
            capabilities_loading: false,
            quota: None,
            proposals: Vec::new(),
            proposals_loaded: false,
            proposals_loading: false,
            selected_proposal: None,
            selected_payload: None,
            provenance: Vec::new(),
            provenance_loaded: false,
            provenance_loading: false,
            selected_provenance: None,
            known_approvals: Vec::new(),
            idempotency_record: None,
            pending: Vec::new(),
        }
    }

    // -- keyboard focus ---------------------------------------------------

    pub fn cycle_focus(&mut self, forward: bool) {
        self.focus = self.focus.cycle(forward);
        if self.focus == InterventionFocus::Draft && self.active_field.is_none() {
            self.active_field = InterventionField::for_kind(self.draft.kind)
                .first()
                .copied();
        }
    }

    pub fn set_focus(&mut self, focus: InterventionFocus) {
        self.focus = focus;
        if focus == InterventionFocus::Draft && self.active_field.is_none() {
            self.active_field = InterventionField::for_kind(self.draft.kind)
                .first()
                .copied();
        }
    }

    pub fn visible_fields(&self) -> &'static [InterventionField] {
        InterventionField::for_kind(self.draft.kind)
    }

    pub fn active_field_or_first(&self) -> Option<InterventionField> {
        let fields = self.visible_fields();
        self.active_field
            .filter(|field| fields.contains(field))
            .or_else(|| fields.first().copied())
    }

    pub fn cycle_field(&mut self, delta: i32) {
        let fields = self.visible_fields();
        if fields.is_empty() {
            self.active_field = None;
            return;
        }
        let current = self
            .active_field
            .and_then(|field| fields.iter().position(|item| *item == field))
            .unwrap_or(0) as i32;
        let len = fields.len() as i32;
        let next = (current + delta).rem_euclid(len) as usize;
        self.active_field = Some(fields[next]);
    }

    // -- context / pending ------------------------------------------------

    pub fn observe_context(&mut self, context: Option<ApplyWorldContext>, host_state: SimState) {
        self.context = context;
        self.host_state = host_state;
    }

    pub fn current_tick(&self) -> u64 {
        self.context
            .as_ref()
            .map(|ctx| ctx.current_tick)
            .unwrap_or(0)
    }

    pub fn begin_pending(&mut self, request_id: u128, op: InterventionOp) {
        match &op {
            InterventionOp::LoadCapabilities => self.capabilities_loading = true,
            InterventionOp::LoadProposals => self.proposals_loading = true,
            InterventionOp::LoadProvenance => self.provenance_loading = true,
            _ => {}
        }
        self.pending.push((request_id, op));
    }

    pub fn take_pending(&mut self, request_id: u128) -> Option<InterventionOp> {
        let index = self.pending.iter().position(|(id, _)| *id == request_id)?;
        let (_, op) = self.pending.remove(index);
        Some(op)
    }

    pub fn is_pending(&self, predicate: impl Fn(&InterventionOp) -> bool) -> bool {
        self.pending.iter().any(|(_, op)| predicate(op))
    }

    pub fn has_pending_work(&self) -> bool {
        !self.pending.is_empty()
    }

    // -- draft editing ----------------------------------------------------

    pub fn select_kind(&mut self, kind: InterventionKindChoice) {
        self.draft.kind = kind;
        if !kind.origin_allowed(self.draft.selection_origin) {
            self.draft.selection_origin = SelectionOriginV1::UserDirected;
        }
        if self
            .active_field
            .is_none_or(|field| !InterventionField::for_kind(kind).contains(&field))
        {
            self.active_field = InterventionField::for_kind(kind).first().copied();
        }
    }

    pub fn select_origin(&mut self, origin: SelectionOriginV1) -> Result<(), InterventionBlock> {
        if !self.draft.kind.origin_allowed(origin) {
            let block = InterventionBlock::Protocol(format!(
                "selection_origin {origin} is not allowed for this intervention kind"
            ));
            self.block = Some(block.clone());
            return Err(block);
        }
        self.draft.selection_origin = origin;
        self.block = None;
        Ok(())
    }

    pub fn select_env_op(&mut self, op: EnvironmentOpDraftKind) {
        self.draft.env_op = op;
        if op == EnvironmentOpDraftKind::ApplyMatterPulse {
            self.draft.env_field_id = "2".to_owned();
            self.draft.env_value = "65536".to_owned();
        } else {
            self.draft.env_field_id = "1".to_owned();
            self.draft.env_value = "65536".to_owned();
        }
    }

    pub fn set_field(&mut self, field: InterventionField, value: impl Into<String>) {
        *self.draft.field_mut(field) = value.into();
    }

    pub fn push_field_char(&mut self, field: InterventionField, ch: char) {
        if field == InterventionField::EnvAuditLabel {
            if !ch.is_control() && self.draft.env_audit_label.len() < 128 {
                self.draft.env_audit_label.push(ch);
            }
            return;
        }
        let target = self.draft.field_mut(field);
        if !ch.is_control() && target.len() < 64 {
            target.push(ch);
        }
    }

    pub fn backspace_field(&mut self, field: InterventionField) {
        self.draft.field_mut(field).pop();
    }

    // -- local actor capability policy -----------------------------------

    pub fn grant_usable_at(grant: &StoredPolicyGrant, at_tick: u64) -> bool {
        grant.state == PolicyGrantState::Active
            && grant.grant.expires_at_tick > at_tick
            && grant.grant.max_uses.is_none_or(|max| grant.uses < max)
    }

    pub fn capability_covers(granted: &str, requested: &str) -> bool {
        if granted == requested
            || matches!(
                granted,
                vitagene_scheduler::CAP_ALL
                    | vitagene_scheduler::CAP_INTERVENTION
                    | vitagene_scheduler::CAP_INTERVENTION_WILDCARD
            )
        {
            return true;
        }
        requested.starts_with("intervention.execute.") && granted == CAP_INTERVENTION_EXECUTE
    }

    pub fn matching_grants(&self, requested: &str) -> Vec<&StoredPolicyGrant> {
        self.capabilities
            .iter()
            .filter(|grant| grant.grant.actor_id == self.actor_id)
            .filter(|grant| Self::capability_covers(&grant.grant.capability, requested))
            .collect()
    }

    pub fn capability_status(&self, requested: &str, at_tick: u64) -> CapabilityUiStatus {
        let grants = self.matching_grants(requested);
        if grants
            .iter()
            .any(|grant| Self::grant_usable_at(grant, at_tick))
        {
            return CapabilityUiStatus::Active;
        }
        if grants.iter().any(|grant| {
            grant.state == PolicyGrantState::Active
                && grant.grant.max_uses.is_some_and(|max| grant.uses >= max)
        }) {
            return CapabilityUiStatus::Exhausted;
        }
        if grants.iter().any(|grant| {
            grant.state == PolicyGrantState::Active && grant.grant.expires_at_tick <= at_tick
        }) || grants
            .iter()
            .any(|grant| grant.state == PolicyGrantState::Expired)
        {
            return CapabilityUiStatus::Expired;
        }
        if grants
            .iter()
            .any(|grant| grant.state == PolicyGrantState::Revoked)
        {
            return CapabilityUiStatus::Revoked;
        }
        CapabilityUiStatus::Missing
    }

    pub fn has_capability(&self, requested: &str, at_tick: u64) -> bool {
        self.capability_status(requested, at_tick) == CapabilityUiStatus::Active
    }

    pub fn is_default_deny(&self, at_tick: u64) -> bool {
        CAPABILITY_CHOICES
            .iter()
            .all(|choice| !self.has_capability(choice.capability, at_tick))
    }

    pub fn actor_grants(&self) -> Vec<&StoredPolicyGrant> {
        self.capabilities
            .iter()
            .filter(|grant| grant.grant.actor_id == self.actor_id)
            .collect()
    }

    // -- preparation / review --------------------------------------------

    pub fn prepare_preview(
        &mut self,
        context: &ApplyWorldContext,
        genome: Option<GenomeV1>,
    ) -> Result<&InterventionPreview, InterventionBlock> {
        self.context = Some(context.clone());
        self.block = None;
        self.error = None;
        self.status_note_key = None;

        let kind = self.draft.kind;
        let origin = self.draft.selection_origin;
        if !kind.origin_allowed(origin) {
            return Err(self.set_block(InterventionBlock::Protocol(format!(
                "selection_origin {origin} is not allowed for {}",
                kind.id()
            ))));
        }
        let key_text = if self.draft.idempotency_key.trim().is_empty() {
            format!(
                "desktop-intervention/{}/t{}/r{}",
                kind.id(),
                context.expected_tick,
                context.expected_revision
            )
        } else {
            self.draft.idempotency_key.trim().to_owned()
        };
        let idempotency_key = match IdempotencyKey::new(key_text.clone()) {
            Ok(key) => key,
            Err(error) => {
                return Err(self.set_block(InterventionBlock::InvalidDraft(format!(
                    "idempotency_key: {error}"
                ))));
            }
        };
        self.draft.idempotency_key = key_text;

        let preconditions = PreconditionsV1 {
            world_id: context.world_id,
            branch_id: context.branch_id,
            world_epoch: context.world_epoch,
            expected_tick: context.expected_tick,
            expected_revision: context.expected_revision,
            expected_state_hash: context.expected_state_hash,
        };
        let (intervention, diff) = match kind {
            InterventionKindChoice::InjectGenome => {
                let Some(genome) = genome else {
                    return Err(self.set_block(InterventionBlock::NoValidatedGenome));
                };
                let x = match parse_i32(InterventionField::InjectX, &self.draft.inject_x_q16_16) {
                    Ok(value) => value,
                    Err(block) => return Err(self.set_block(block)),
                };
                let y = match parse_i32(InterventionField::InjectY, &self.draft.inject_y_q16_16) {
                    Ok(value) => value,
                    Err(block) => return Err(self.set_block(block)),
                };
                let orientation = match parse_i32(
                    InterventionField::InjectOrientation,
                    &self.draft.inject_orientation_q16_16,
                ) {
                    Ok(value) => value,
                    Err(block) => return Err(self.set_block(block)),
                };
                let matter = match parse_u64(
                    InterventionField::InjectMatter,
                    &self.draft.inject_matter_raw,
                ) {
                    Ok(value) => value,
                    Err(block) => return Err(self.set_block(block)),
                };
                let energy = match parse_u64(
                    InterventionField::InjectEnergy,
                    &self.draft.inject_energy_raw,
                ) {
                    Ok(value) => value,
                    Err(block) => return Err(self.set_block(block)),
                };
                let placement = SpawnPlacementV1 {
                    x_q16_16: x,
                    y_q16_16: y,
                    orientation_q16_16: orientation,
                };
                let digest = genome.genome_hash();
                let params = InjectGenomeProposalV1 {
                    genome,
                    placement,
                    initial_matter_raw: matter,
                    initial_energy_raw: energy,
                    selection_origin: origin,
                };
                let delta = ExternalConservationDeltaV1::new(
                    i64::try_from(matter).unwrap_or(i64::MAX),
                    i64::try_from(energy).unwrap_or(i64::MAX),
                );
                let diff = InterventionDiff {
                    kind,
                    target: format!("new founder cell @ ({x}, {y}, {orientation})"),
                    selection_origin: origin,
                    genome_before: None,
                    genome_after: Some(digest),
                    placement: Some(placement),
                    external_delta: delta,
                    operation: None,
                    audit_label: None,
                    notes: vec![
                        "interventions.note.new_founder",
                        "interventions.note.external_input",
                    ],
                };
                (InterventionKindV1::InjectGenome(params), diff)
            }
            InterventionKindChoice::ReplaceGenomeResetVm => {
                let Some(selected) = context.selected_cell.clone() else {
                    return Err(self.set_block(InterventionBlock::NoSelectedCell));
                };
                let Some(genome) = genome else {
                    return Err(self.set_block(InterventionBlock::NoValidatedGenome));
                };
                let new_digest = genome.genome_hash();
                let params = ReplaceGenomeResetVmProposalV1 {
                    cell_id: selected.cell_id,
                    expected_current_genome: selected.genome.clone(),
                    replacement_genome: genome,
                    selection_origin: origin,
                };
                let diff = InterventionDiff {
                    kind,
                    target: format!("cell #{}", selected.cell_id),
                    selection_origin: origin,
                    genome_before: Some(selected.genome.digest),
                    genome_after: Some(new_digest),
                    placement: None,
                    external_delta: ExternalConservationDeltaV1::default(),
                    operation: None,
                    audit_label: None,
                    notes: vec![
                        "interventions.note.vm_reset",
                        "interventions.note.zero_delta",
                    ],
                };
                (InterventionKindV1::ReplaceGenomeResetVm(params), diff)
            }
            InterventionKindChoice::EditEnvironment => {
                let field_id =
                    match parse_u16(InterventionField::EnvFieldId, &self.draft.env_field_id) {
                        Ok(value) => value,
                        Err(block) => return Err(self.set_block(block)),
                    };
                let layer = match parse_u16(InterventionField::EnvLayer, &self.draft.env_layer) {
                    Ok(value) => value,
                    Err(block) => return Err(self.set_block(block)),
                };
                let chunk_x = match parse_i32(InterventionField::EnvChunkX, &self.draft.env_chunk_x)
                {
                    Ok(value) => value,
                    Err(block) => return Err(self.set_block(block)),
                };
                let chunk_y = match parse_i32(InterventionField::EnvChunkY, &self.draft.env_chunk_y)
                {
                    Ok(value) => value,
                    Err(block) => return Err(self.set_block(block)),
                };
                let matter_delta = match parse_i64(
                    InterventionField::EnvMatterDelta,
                    &self.draft.env_matter_delta_raw,
                ) {
                    Ok(value) => value,
                    Err(block) => return Err(self.set_block(block)),
                };
                let energy_delta = match parse_i64(
                    InterventionField::EnvEnergyDelta,
                    &self.draft.env_energy_delta_raw,
                ) {
                    Ok(value) => value,
                    Err(block) => return Err(self.set_block(block)),
                };
                let audit_label = self.draft.env_audit_label.trim().to_owned();
                if audit_label.is_empty() {
                    return Err(self.set_block(InterventionBlock::InvalidDraft(
                        "audit_label must not be empty".to_owned(),
                    )));
                }
                let (operation, description) = match self.draft.env_op {
                    EnvironmentOpDraftKind::SetLightChunk => {
                        let target =
                            match parse_i32(InterventionField::EnvValue, &self.draft.env_value) {
                                Ok(value) => value,
                                Err(block) => return Err(self.set_block(block)),
                            };
                        (
                            EnvironmentOperationV1::SetLightChunk {
                                field_id,
                                layer,
                                chunk_x,
                                chunk_y,
                                target_q16_16: target,
                            },
                            format!(
                                "SetLightChunk(field={field_id}, layer={layer}, chunk=({chunk_x},{chunk_y}), target={target})"
                            ),
                        )
                    }
                    EnvironmentOpDraftKind::ApplyMatterPulse => {
                        let delta =
                            match parse_i64(InterventionField::EnvValue, &self.draft.env_value) {
                                Ok(value) => value,
                                Err(block) => return Err(self.set_block(block)),
                            };
                        (
                            EnvironmentOperationV1::ApplyMatterPulse {
                                field_id,
                                layer,
                                chunk_x,
                                chunk_y,
                                delta_q16_16: delta,
                            },
                            format!(
                                "ApplyMatterPulse(field={field_id}, layer={layer}, chunk=({chunk_x},{chunk_y}), delta={delta})"
                            ),
                        )
                    }
                };
                let delta = ExternalConservationDeltaV1::new(matter_delta, energy_delta);
                let params = EditEnvironmentProposalV1 {
                    operations: vec![operation],
                    declared_external_delta: delta,
                    audit_label: audit_label.clone(),
                    selection_origin: origin,
                };
                let diff = InterventionDiff {
                    kind,
                    target: format!("field chunk ({chunk_x}, {chunk_y})"),
                    selection_origin: origin,
                    genome_before: None,
                    genome_after: None,
                    placement: None,
                    external_delta: delta,
                    operation: Some(description),
                    audit_label: Some(audit_label),
                    notes: vec!["interventions.note.environment_audited"],
                };
                (InterventionKindV1::EditEnvironment(params), diff)
            }
        };
        if let Err(error) = intervention.validate() {
            return Err(self.set_block(InterventionBlock::Protocol(error.to_string())));
        }
        let propose = ProposeInterventionV1 {
            preconditions: preconditions.clone(),
            idempotency_key: idempotency_key.clone(),
            intervention: intervention.clone(),
        };
        if let Err(error) = propose.validate() {
            return Err(self.set_block(InterventionBlock::Protocol(error.to_string())));
        }
        let content_hash =
            match compute_proposal_content_hash(&preconditions, &idempotency_key, &intervention) {
                Ok(hash) => hash,
                Err(error) => {
                    return Err(self.set_block(InterventionBlock::Protocol(error.to_string())));
                }
            };
        self.preview = Some(InterventionPreview {
            kind,
            selection_origin: origin,
            preconditions,
            idempotency_key,
            intervention,
            propose,
            content_hash,
            diff,
        });
        self.proposal = None;
        self.proposal_meta = None;
        self.approve_request = None;
        self.approval = None;
        self.approval_meta = None;
        self.approval_consumed = false;
        self.execute_request = None;
        self.applied = None;
        self.applied_replayed = false;
        self.status_note_key = Some("interventions.review_ready");
        Ok(self.preview.as_ref().expect("preview stored"))
    }

    pub fn prepare_propose(&mut self) -> Result<ProposeInterventionV1, InterventionBlock> {
        let Some(preview) = self.preview.as_ref() else {
            return Err(self.set_block(InterventionBlock::NotReviewed));
        };
        if !preview.has_plan() {
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        Ok(preview.propose.clone())
    }

    // -- protocol transitions --------------------------------------------

    pub fn accept_proposal_receipt(
        &mut self,
        receipt: ProposalReceiptV1,
    ) -> Result<(), InterventionBlock> {
        let Some(preview) = self.preview.clone() else {
            return Err(self.set_block(InterventionBlock::NotReviewed));
        };
        if !preview.has_plan() {
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        let proposal = receipt.proposal;
        if let Err(error) = proposal.validate() {
            return Err(self.set_block(InterventionBlock::Protocol(error.to_string())));
        }
        if proposal.preconditions != preview.preconditions
            || proposal.idempotency_key != preview.idempotency_key
            || proposal.intervention != preview.intervention
            || proposal.content_hash != preview.content_hash
        {
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        self.proposal = Some(proposal);
        self.proposal_meta = None;
        self.approve_request = None;
        self.approval = None;
        self.approval_meta = None;
        self.approval_consumed = false;
        self.execute_request = None;
        self.applied = None;
        self.applied_replayed = false;
        self.error = None;
        self.block = None;
        self.status_note_key = Some("interventions.proposal_received");
        Ok(())
    }

    pub fn prepare_approval(
        &mut self,
        now_tick: u64,
    ) -> Result<ApproveProposalV1, InterventionBlock> {
        let Some(preview) = self.preview.clone() else {
            return Err(self.set_block(InterventionBlock::NotReviewed));
        };
        let Some(proposal) = self.proposal.clone() else {
            return Err(self.set_block(InterventionBlock::NotProposed));
        };
        if proposal.content_hash != preview.content_hash {
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        if self.approval_consumed || self.applied.is_some() {
            return Err(self.set_block(InterventionBlock::ProposalNotOpen));
        }
        if let Some(meta) = &self.proposal_meta {
            if meta.proposal_id == proposal.proposal_id
                && meta.state != vitagene_persistence::ProposalState::Open
            {
                return Err(self.set_block(InterventionBlock::ProposalNotOpen));
            }
            if now_tick >= meta.expires_at_tick && meta.proposal_id == proposal.proposal_id {
                return Err(self.set_block(InterventionBlock::ProposalNotOpen));
            }
        }
        let approver = ActorId::new(TRUSTED_UI_ACTOR).expect("static trusted UI actor is valid");
        let request = ApproveProposalV1 {
            proposal_id: proposal.proposal_id,
            content_hash: proposal.content_hash,
            approver,
            requested_expires_at_tick: None,
        };
        if let Err(error) = request.validate() {
            return Err(self.set_block(InterventionBlock::Protocol(error.to_string())));
        }
        self.approve_request = Some(request.clone());
        self.error = None;
        self.block = None;
        self.status_note_key = Some("interventions.approval_prepared");
        Ok(request)
    }

    pub fn accept_approval(&mut self, approval: ApprovalV1) -> Result<(), InterventionBlock> {
        let Some(preview) = self.preview.clone() else {
            return Err(self.set_block(InterventionBlock::NotReviewed));
        };
        let Some(proposal) = self.proposal.as_ref() else {
            return Err(self.set_block(InterventionBlock::NotProposed));
        };
        if let Err(error) = approval.validate() {
            return Err(self.set_block(InterventionBlock::Protocol(error.to_string())));
        }
        if approval.proposal_id != proposal.proposal_id
            || approval.content_hash != preview.content_hash
        {
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        if approval.approver.as_str() != TRUSTED_UI_ACTOR {
            return Err(self.set_block(InterventionBlock::ApprovalInvalid));
        }
        if let Some(request) = &self.approve_request
            && approval.proposal_id != request.proposal_id
        {
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        self.approval = Some(approval);
        self.approval_meta = None;
        self.approval_consumed = false;
        self.error = None;
        self.block = None;
        self.status_note_key = Some("interventions.approval_received");
        Ok(())
    }

    pub fn prepare_execute(
        &mut self,
        now_tick: u64,
    ) -> Result<InterventionExecuteV1, InterventionBlock> {
        let Some(preview) = self.preview.clone() else {
            return Err(self.set_block(InterventionBlock::NotReviewed));
        };
        if !preview.has_plan() {
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        let Some(proposal) = self.proposal.clone() else {
            return Err(self.set_block(InterventionBlock::NotProposed));
        };
        if self.approval_consumed {
            return Err(self.set_block(InterventionBlock::ApprovalAlreadyUsed));
        }
        if let Some(meta) = &self.proposal_meta
            && meta.state != vitagene_persistence::ProposalState::Open
        {
            return Err(self.set_block(InterventionBlock::ProposalNotOpen));
        }
        let Some(approval) = self.approval.clone() else {
            return Err(self.set_block(InterventionBlock::NotApproved));
        };
        if let Some(meta) = &self.approval_meta {
            match meta.state {
                ApprovalState::Consumed => {
                    self.approval_consumed = true;
                    return Err(self.set_block(InterventionBlock::ApprovalAlreadyUsed));
                }
                ApprovalState::Revoked => {
                    return Err(self.set_block(InterventionBlock::ApprovalInvalid));
                }
                ApprovalState::Expired => {
                    return Err(self.set_block(InterventionBlock::ApprovalExpired));
                }
                ApprovalState::Active => {}
            }
        }
        if approval.is_expired_at(now_tick) {
            return Err(self.set_block(InterventionBlock::ApprovalExpired));
        }
        if approval.proposal_id != proposal.proposal_id
            || approval.content_hash != preview.content_hash
        {
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        let request = InterventionExecuteV1 {
            proposal_id: proposal.proposal_id,
            content_hash: preview.content_hash,
            approval: ApprovalReferenceV1 {
                approval_id: approval.approval_id,
                proposal_id: approval.proposal_id,
                content_hash: approval.content_hash,
            },
            idempotency_key: proposal.idempotency_key.clone(),
            expected: preview.preconditions.clone(),
        };
        if let Err(error) = request.validate() {
            return Err(self.set_block(InterventionBlock::Protocol(error.to_string())));
        }
        self.execute_request = Some(request.clone());
        self.error = None;
        self.block = None;
        self.status_note_key = Some("interventions.execute_prepared");
        Ok(request)
    }

    pub fn accept_applied(
        &mut self,
        applied: InterventionAppliedV1,
    ) -> Result<(), InterventionBlock> {
        let Some(proposal) = self.proposal.as_ref() else {
            return Err(self.set_block(InterventionBlock::NotProposed));
        };
        let Some(approval) = self.approval.as_ref() else {
            return Err(self.set_block(InterventionBlock::NotApproved));
        };
        if self.execute_request.is_none() {
            return Err(self.set_block(InterventionBlock::NotDispatched));
        }
        if let Err(error) = applied.validate() {
            return Err(self.set_block(InterventionBlock::Protocol(error.to_string())));
        }
        if applied.proposal_id != proposal.proposal_id
            || applied.approval_id != approval.approval_id
            || applied.idempotency_key != proposal.idempotency_key
            || applied.selection_origin != proposal.intervention.selection_origin()
            || applied.provenance_kind != proposal.intervention.provenance_kind()
        {
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        let outcome_matches = matches!(
            (&proposal.intervention, &applied.outcome),
            (
                InterventionKindV1::InjectGenome(_),
                InterventionOutcomeV1::InjectedGenome { .. }
            ) | (
                InterventionKindV1::ReplaceGenomeResetVm(_),
                InterventionOutcomeV1::ReplacedGenomeResetVm { .. }
            ) | (
                InterventionKindV1::EditEnvironment(_),
                InterventionOutcomeV1::EditedEnvironment { .. }
            )
        );
        if !outcome_matches {
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        if let Some(existing) = &self.applied {
            if existing == &applied {
                self.applied_replayed = true;
                self.error = None;
                self.block = None;
                self.status_note_key = Some("interventions.applied_replayed");
                return Ok(());
            }
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        self.applied = Some(applied.clone());
        self.applied_replayed = false;
        self.approval_consumed = true;
        self.applied_history.push(applied.clone());
        if let Some(meta) = self.proposal_meta.as_mut()
            && meta.proposal_id == applied.proposal_id
        {
            meta.state = vitagene_persistence::ProposalState::Consumed;
        }
        if let Some(stored) = self
            .proposals
            .iter_mut()
            .find(|row| row.proposal_id == applied.proposal_id)
        {
            stored.state = vitagene_persistence::ProposalState::Consumed;
        }
        if let Some(meta) = self.approval_meta.as_mut()
            && meta.approval.approval_id == applied.approval_id
        {
            meta.state = ApprovalState::Consumed;
        }
        if let Some(meta) = self
            .known_approvals
            .iter_mut()
            .find(|row| row.approval.approval_id == applied.approval_id)
        {
            meta.state = ApprovalState::Consumed;
        }
        self.error = None;
        self.block = None;
        self.status_note_key = Some("interventions.applied");
        Ok(())
    }

    pub fn record_transport_error(&mut self, error: V2BridgeError) {
        if error.is_extension(vitagene_protocol::sim_v2::SimV2ExtensionCode::ApprovalAlreadyUsed) {
            self.approval_consumed = true;
        }
        if error.is_extension(vitagene_protocol::sim_v2::SimV2ExtensionCode::ApprovalExpired) {
            // Leave the approval visible; expiry is derived from its tick.
        }
        self.error = Some(error);
        self.block = None;
        self.status_note_key = Some("interventions.host_error");
    }

    pub fn record_block(&mut self, block: InterventionBlock) {
        self.error = None;
        self.block = Some(block);
        self.status_note_key = Some("interventions.blocked");
    }

    pub fn clear_error(&mut self) {
        self.error = None;
        self.block = None;
    }

    // -- admin/list updates ----------------------------------------------

    pub fn set_capabilities_loading(&mut self, loading: bool) {
        self.capabilities_loading = loading;
    }

    pub fn apply_capabilities_result(
        &mut self,
        result: Result<Vec<StoredPolicyGrant>, V2BridgeError>,
    ) {
        self.capabilities_loading = false;
        match result {
            Ok(mut grants) => {
                grants.sort_by(|a, b| {
                    a.grant
                        .capability
                        .cmp(&b.grant.capability)
                        .then_with(|| a.grant.grant_id.cmp(&b.grant.grant_id))
                });
                self.capabilities = grants;
                self.capabilities_loaded = true;
            }
            Err(error) => {
                self.record_transport_error(error);
            }
        }
    }

    pub fn apply_grant_result(&mut self, result: Result<StoredPolicyGrant, V2BridgeError>) {
        match result {
            Ok(grant) => {
                if let Some(existing) = self
                    .capabilities
                    .iter_mut()
                    .find(|row| row.grant.grant_id == grant.grant.grant_id)
                {
                    *existing = grant;
                } else {
                    self.capabilities.push(grant);
                }
                self.error = None;
                self.status_note_key = Some("interventions.granted");
            }
            Err(error) => self.record_transport_error(error),
        }
    }

    pub fn apply_quota_result(&mut self, result: Result<QuotaAccount, V2BridgeError>) {
        match result {
            Ok(account) => {
                self.quota = Some(account);
            }
            Err(error) => self.record_transport_error(error),
        }
    }

    pub fn apply_proposals_result(&mut self, result: Result<Vec<StoredProposal>, V2BridgeError>) {
        self.proposals_loading = false;
        match result {
            Ok(mut list) => {
                list.sort_by(|a, b| {
                    b.created_at
                        .cmp(&a.created_at)
                        .then_with(|| a.proposal_id.to_hex().cmp(&b.proposal_id.to_hex()))
                });
                self.proposals = list;
                self.proposals_loaded = true;
            }
            Err(error) => self.record_transport_error(error),
        }
    }

    pub fn apply_proposal_meta_result(&mut self, result: Result<StoredProposal, V2BridgeError>) {
        match result {
            Ok(meta) => self.merge_proposal_meta(meta),
            Err(error) => self.record_transport_error(error),
        }
    }

    pub fn merge_proposal_meta(&mut self, meta: StoredProposal) {
        if self
            .proposal
            .as_ref()
            .is_some_and(|proposal| proposal.proposal_id == meta.proposal_id)
        {
            self.proposal_meta = Some(meta.clone());
        }
        if let Some(existing) = self
            .proposals
            .iter_mut()
            .find(|row| row.proposal_id == meta.proposal_id)
        {
            *existing = meta;
        }
    }

    pub fn apply_proposal_payload_result(
        &mut self,
        result: Result<InterventionProposalV1, V2BridgeError>,
    ) {
        match result {
            Ok(payload) => {
                if self
                    .selected_proposal
                    .is_none_or(|id| id == payload.proposal_id)
                {
                    self.selected_proposal = Some(payload.proposal_id);
                    self.selected_payload = Some(payload);
                }
            }
            Err(error) => self.record_transport_error(error),
        }
    }

    pub fn apply_approval_meta_result(&mut self, result: Result<StoredApproval, V2BridgeError>) {
        match result {
            Ok(meta) => self.merge_approval_meta(meta),
            Err(error) => self.record_transport_error(error),
        }
    }

    pub fn merge_approval_meta(&mut self, meta: StoredApproval) {
        let approval_id = meta.approval.approval_id;
        if let Some(existing) = self
            .known_approvals
            .iter_mut()
            .find(|row| row.approval.approval_id == approval_id)
        {
            *existing = meta.clone();
        } else {
            self.known_approvals.push(meta.clone());
        }
        if self
            .approval
            .as_ref()
            .is_some_and(|approval| approval.approval_id == approval_id)
        {
            if meta.state == ApprovalState::Consumed {
                self.approval_consumed = true;
            }
            self.approval_meta = Some(meta);
        }
    }

    pub fn apply_provenance_result(
        &mut self,
        result: Result<Vec<ProvenanceRecordRow>, V2BridgeError>,
    ) {
        self.provenance_loading = false;
        match result {
            Ok(mut rows) => {
                rows.sort_by(|a, b| {
                    b.context
                        .tick
                        .cmp(&a.context.tick)
                        .then_with(|| b.id.cmp(&a.id))
                });
                self.provenance = rows;
                self.provenance_loaded = true;
            }
            Err(error) => self.record_transport_error(error),
        }
    }

    pub fn apply_provenance_row_result(
        &mut self,
        result: Result<ProvenanceRecordRow, V2BridgeError>,
    ) {
        match result {
            Ok(row) => {
                if let Some(existing) = self.provenance.iter_mut().find(|item| item.id == row.id) {
                    *existing = row;
                } else {
                    self.provenance.push(row);
                }
            }
            Err(error) => self.record_transport_error(error),
        }
    }

    pub fn apply_revoke_result(&mut self, op: &InterventionOp, result: Result<(), V2BridgeError>) {
        match result {
            Ok(()) => {
                self.error = None;
                match op {
                    InterventionOp::RevokeProposal(_) | InterventionOp::RevokeApproval(_) => {
                        self.status_note_key = Some("interventions.revoked");
                    }
                    InterventionOp::RevokeCapability { .. } => {
                        if let InterventionOp::RevokeCapability { grant_id } = op
                            && let Some(grant) = self
                                .capabilities
                                .iter_mut()
                                .find(|row| row.grant.grant_id == *grant_id)
                        {
                            grant.state = PolicyGrantState::Revoked;
                        }
                        self.status_note_key = Some("interventions.cap_revoked");
                    }
                    _ => {}
                }
            }
            Err(error) => self.record_transport_error(error),
        }
    }

    pub fn apply_idempotency_result(
        &mut self,
        result: Result<Option<IdempotencyRecord>, V2BridgeError>,
    ) {
        match result {
            Ok(record) => self.idempotency_record = record,
            Err(error) => self.record_transport_error(error),
        }
    }

    pub fn select_proposal(&mut self, proposal_id: Option<ProposalId>) {
        self.selected_proposal = proposal_id;
        self.selected_payload = None;
    }

    pub fn select_provenance(&mut self, row_id: Option<i64>) {
        self.selected_provenance = row_id;
    }

    pub fn provenance_by_id(&self, row_id: i64) -> Option<&ProvenanceRecordRow> {
        self.provenance.iter().find(|row| row.id == row_id)
    }

    /// Checkpoint-before/after recorded by an applied result in this UI
    /// session for `proposal_id` (sidecar provenance itself does not store
    /// checkpoint IDs).
    pub fn checkpoints_for_proposal(
        &self,
        proposal_id: ProposalId,
    ) -> Option<(CheckpointId, CheckpointId)> {
        self.applied_history
            .iter()
            .rev()
            .find(|applied| applied.proposal_id == proposal_id)
            .map(|applied| (applied.checkpoint_before, applied.checkpoint_after))
    }

    fn set_block(&mut self, block: InterventionBlock) -> InterventionBlock {
        self.block = Some(block.clone());
        self.error = None;
        block
    }
}

fn parse_i32(field: InterventionField, raw: &str) -> Result<i32, InterventionBlock> {
    raw.trim()
        .parse::<i32>()
        .map_err(|error| InterventionBlock::InvalidDraft(format!("{}: {error}", field.label_key())))
}

fn parse_i64(field: InterventionField, raw: &str) -> Result<i64, InterventionBlock> {
    raw.trim()
        .parse::<i64>()
        .map_err(|error| InterventionBlock::InvalidDraft(format!("{}: {error}", field.label_key())))
}

fn parse_u16(field: InterventionField, raw: &str) -> Result<u16, InterventionBlock> {
    raw.trim()
        .parse::<u16>()
        .map_err(|error| InterventionBlock::InvalidDraft(format!("{}: {error}", field.label_key())))
}

fn parse_u64(field: InterventionField, raw: &str) -> Result<u64, InterventionBlock> {
    raw.trim()
        .parse::<u64>()
        .map_err(|error| InterventionBlock::InvalidDraft(format!("{}: {error}", field.label_key())))
}

// Local helper used by tests/UI for quota scope formatting.
pub fn actor_quota_scope(actor: &ActorId) -> String {
    format!(
        "{}{}",
        vitagene_scheduler::QUOTA_SCOPE_ACTOR_PREFIX,
        actor.as_str()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use vitagene_protocol::sim_v2::{ApprovalId, ProposalId as ProtocolProposalId};
    use vitagene_protocol::{BranchId, WorldId};

    fn context(tick: u64, revision: u64) -> ApplyWorldContext {
        ApplyWorldContext {
            world_id: WorldId::from_bytes([0x11; 16]),
            branch_id: BranchId::from_bytes([0x22; 16]),
            world_epoch: 1,
            expected_tick: tick,
            expected_revision: revision,
            expected_state_hash: None,
            current_tick: tick,
            selected_cell: None,
        }
    }

    fn genome() -> GenomeV1 {
        GenomeV1::new(1, vec![1, 2, 3, 4])
    }

    #[test]
    fn default_deny_and_capability_status_tracking() {
        let mut state = InterventionsState::new();
        assert_eq!(state.actor_id.as_str(), LOCAL_ACTOR_ID);
        assert!(state.is_default_deny(10));
        for choice in CAPABILITY_CHOICES {
            assert_eq!(
                state.capability_status(choice.capability, 10),
                CapabilityUiStatus::Missing
            );
        }
        for choice in CAPABILITY_CHOICES {
            assert!(!tr_nonempty(choice.label_key));
        }
        let make = |capability: &str,
                    state_kind: PolicyGrantState,
                    expires: u64,
                    uses: u64,
                    max: Option<u64>| {
            StoredPolicyGrant {
                grant: vitagene_persistence::PolicyGrant {
                    grant_id: format!("grant-{capability}-{expires}"),
                    actor_id: state.actor_id.clone(),
                    capability: capability.to_owned(),
                    context: vitagene_persistence::SidecarContext {
                        world_id: WorldId::from_bytes([0x11; 16]),
                        branch_id: BranchId::from_bytes([0x22; 16]),
                        tick: 0,
                        phase: "policy".to_owned(),
                        command_seq: 0,
                    },
                    expires_at_tick: expires,
                    max_uses: max,
                },
                uses,
                state: state_kind,
                created_at: 0,
            }
        };
        state.capabilities = vec![
            make(
                CAP_INTERVENTION_PROPOSE,
                PolicyGrantState::Active,
                100,
                0,
                None,
            ),
            make(
                CAP_INTERVENTION_EXECUTE,
                PolicyGrantState::Active,
                5,
                0,
                None,
            ),
        ];
        assert!(state.has_capability(CAP_INTERVENTION_PROPOSE, 10));
        assert_eq!(
            state.capability_status(CAP_INTERVENTION_EXECUTE, 10),
            CapabilityUiStatus::Expired
        );
        assert_eq!(
            state.capability_status(CAP_INTERVENTION_EXECUTE, 4),
            CapabilityUiStatus::Active
        );
        // The umbrella execute grant covers kind-specific capabilities.
        assert_eq!(
            state.capability_status(CAP_INTERVENTION_EXECUTE_INJECT_GENOME, 4),
            CapabilityUiStatus::Active
        );
        assert_eq!(
            state.capability_status(CAP_INTERVENTION_EXECUTE_INJECT_GENOME, 10),
            CapabilityUiStatus::Expired
        );
        state.capabilities = vec![
            make(
                CAP_INTERVENTION_EXECUTE_INJECT_GENOME,
                PolicyGrantState::Active,
                100,
                1,
                Some(1),
            ),
            make(
                CAP_INTERVENTION_EXECUTE_REPLACE_GENOME,
                PolicyGrantState::Revoked,
                100,
                0,
                None,
            ),
            make(
                CAP_INTERVENTION_EXECUTE_EDIT_ENVIRONMENT,
                PolicyGrantState::Expired,
                100,
                0,
                None,
            ),
        ];
        assert_eq!(
            state.capability_status(CAP_INTERVENTION_EXECUTE_INJECT_GENOME, 10),
            CapabilityUiStatus::Exhausted
        );
        assert_eq!(
            state.capability_status(CAP_INTERVENTION_EXECUTE_REPLACE_GENOME, 10),
            CapabilityUiStatus::Revoked
        );
        assert_eq!(
            state.capability_status(CAP_INTERVENTION_EXECUTE_EDIT_ENVIRONMENT, 10),
            CapabilityUiStatus::Expired
        );
        assert_eq!(
            state.capability_status(CAP_INTERVENTION_PROPOSE, 10),
            CapabilityUiStatus::Missing
        );
        assert!(state.is_default_deny(10));
        state.capabilities.clear();
        assert!(state.is_default_deny(10));
    }

    fn tr_nonempty(key: &str) -> bool {
        let value = crate::i18n::tr(crate::i18n::Language::En, key);
        value.is_empty() || value.contains("missing:") || value.contains("EN fallback")
    }

    #[test]
    fn prepare_preview_blocks_and_builds_all_three_kinds() {
        let mut state = InterventionsState::new();
        let ctx = context(20, 24);
        assert_eq!(
            state.prepare_preview(&ctx, Some(genome())),
            Err(InterventionBlock::NoSelectedCell)
        );
        assert_eq!(state.block, Some(InterventionBlock::NoSelectedCell));

        // Inject requires a validated genome and builds external delta diff.
        state.select_kind(InterventionKindChoice::InjectGenome);
        assert_eq!(
            state.prepare_preview(&ctx, None),
            Err(InterventionBlock::NoValidatedGenome)
        );
        let preview = state.prepare_preview(&ctx, Some(genome())).unwrap().clone();
        assert!(preview.has_plan());
        assert_eq!(preview.kind, InterventionKindChoice::InjectGenome);
        assert_eq!(preview.diff.external_delta.matter_raw, 65536);
        assert_eq!(preview.diff.external_delta.energy_raw, 65536);
        assert_eq!(preview.content_hash.to_hex().len(), 64);
        assert_eq!(preview.preconditions.expected_tick, 20);
        assert!(
            preview
                .diff
                .notes
                .contains(&"interventions.note.external_input")
        );
        assert!(state.prepare_propose().is_ok());

        // Invalid numeric field is a typed local block, never a panic.
        state.set_field(InterventionField::InjectMatter, "not-a-number");
        assert!(matches!(
            state.prepare_preview(&ctx, Some(genome())),
            Err(InterventionBlock::InvalidDraft(_))
        ));
        state.set_field(InterventionField::InjectMatter, "65536");

        // Replace requires selected cell context and reports before/after.
        state.select_kind(InterventionKindChoice::ReplaceGenomeResetVm);
        let mut ctx_cell = ctx.clone();
        ctx_cell.selected_cell = Some(crate::genome_lab::SelectedCellContext {
            cell_id: 7,
            genome: vitagene_protocol::sim::GenomeRefV1::new(1, Digest::from_bytes([0xAA; 32])),
        });
        let preview = state
            .prepare_preview(&ctx_cell, Some(genome()))
            .unwrap()
            .clone();
        assert_eq!(preview.diff.target, "cell #7");
        assert_eq!(
            preview.diff.genome_before,
            Some(Digest::from_bytes([0xAA; 32]))
        );
        assert!(preview.diff.genome_after.is_some());
        assert_eq!(
            preview.diff.external_delta,
            ExternalConservationDeltaV1::default()
        );

        // Edit environment builds allowlisted op; ScenarioDirected allowed only here.
        state.select_kind(InterventionKindChoice::EditEnvironment);
        assert_eq!(
            state.select_origin(SelectionOriginV1::ScenarioDirected),
            Ok(())
        );
        let preview = state.prepare_preview(&ctx_cell, None).unwrap().clone();
        assert_eq!(
            preview.selection_origin,
            SelectionOriginV1::ScenarioDirected
        );
        assert!(
            preview
                .diff
                .operation
                .as_deref()
                .unwrap()
                .contains("SetLightChunk")
        );
        assert_eq!(preview.diff.audit_label.as_deref(), Some("desktop-edit"));
        state.select_kind(InterventionKindChoice::ReplaceGenomeResetVm);
        // Switching kind resets disallowed origin.
        assert_eq!(
            state.draft.selection_origin,
            SelectionOriginV1::UserDirected
        );
        assert!(
            state
                .select_origin(SelectionOriginV1::ScenarioDirected)
                .is_err()
        );

        // Blank idempotency auto-generates deterministic key.
        state.set_field(InterventionField::IdempotencyKey, "");
        let preview = state
            .prepare_preview(&ctx_cell, Some(genome()))
            .unwrap()
            .clone();
        assert!(preview.idempotency_key.as_str().contains("replace_genome"));
    }

    #[test]
    fn flow_accepts_proposal_approval_applied_and_checks_bindings() {
        let mut state = InterventionsState::new();
        let ctx = context(5, 6);
        state.select_kind(InterventionKindChoice::InjectGenome);
        let preview = state.prepare_preview(&ctx, Some(genome())).unwrap().clone();
        let propose = state.prepare_propose().unwrap();
        assert_eq!(propose, preview.propose);

        let receipt = ProposalReceiptV1 {
            proposal: propose
                .clone()
                .into_proposal(ProtocolProposalId::from_bytes([0x44; 16]))
                .unwrap(),
        };
        // Mismatched receipt content is rejected.
        let mut wrong = receipt.clone();
        wrong.proposal.content_hash = Digest::from_bytes([0x99; 32]);
        assert!(matches!(
            state.accept_proposal_receipt(wrong),
            Err(InterventionBlock::Protocol(_))
        ));
        state.accept_proposal_receipt(receipt).unwrap();
        assert_eq!(
            state.status_note_key,
            Some("interventions.proposal_received")
        );

        let approve = state.prepare_approval(5).unwrap();
        assert_eq!(approve.approver.as_str(), TRUSTED_UI_ACTOR);
        let approval = ApprovalV1 {
            approval_id: ApprovalId::from_bytes([0x55; 16]),
            proposal_id: preview
                .propose
                .clone()
                .into_proposal(ProtocolProposalId::from_bytes([0x44; 16]))
                .unwrap()
                .proposal_id,
            content_hash: preview.content_hash,
            approver: ActorId::new(TRUSTED_UI_ACTOR).unwrap(),
            issued_at_tick: 5,
            expires_at_tick: 9,
            single_use: true,
        };
        let mut bad_approver = approval.clone();
        bad_approver.approver = ActorId::new("not-trusted").unwrap();
        assert_eq!(
            state.accept_approval(bad_approver),
            Err(InterventionBlock::ApprovalInvalid)
        );
        state.accept_approval(approval.clone()).unwrap();
        assert_eq!(
            state.status_note_key,
            Some("interventions.approval_received")
        );

        // Expired approval is blocked before transport dispatch.
        assert_eq!(
            state.prepare_execute(9),
            Err(InterventionBlock::ApprovalExpired)
        );
        let execute = state.prepare_execute(6).unwrap();
        assert_eq!(execute.proposal_id, approval.proposal_id);
        assert_eq!(execute.idempotency_key, preview.idempotency_key);
        assert!(!state.approval_consumed);

        // Wrong applied binding rejected; valid applied marks consumed.
        let applied = InterventionAppliedV1 {
            proposal_id: approval.proposal_id,
            approval_id: approval.approval_id,
            idempotency_key: preview.idempotency_key.clone(),
            provenance_kind: vitagene_protocol::sim_v2::ProvenanceKindV1::ArtificialGenomeInjection,
            selection_origin: SelectionOriginV1::UserDirected,
            external_delta: ExternalConservationDeltaV1::new(65536, 65536),
            outcome: InterventionOutcomeV1::InjectedGenome {
                cell_id: 9,
                genome: vitagene_protocol::sim::GenomeRefV1::from_genome(&genome()),
            },
            checkpoint_before: CheckpointId::from_bytes([0x66; 32]),
            checkpoint_after: CheckpointId::from_bytes([0x77; 32]),
            counts_as_natural_mutation: false,
        };
        let mut wrong_applied = applied.clone();
        wrong_applied.approval_id = ApprovalId::from_bytes([0xEE; 16]);
        assert_eq!(
            state.accept_applied(wrong_applied),
            Err(InterventionBlock::ContentMismatch)
        );
        state.accept_applied(applied.clone()).unwrap();
        assert!(state.approval_consumed);
        assert_eq!(state.status_note_key, Some("interventions.applied"));
        assert_eq!(
            state.checkpoints_for_proposal(approval.proposal_id),
            Some((
                CheckpointId::from_bytes([0x66; 32]),
                CheckpointId::from_bytes([0x77; 32])
            ))
        );
        // Idempotent replay returns same applied and flags replay honestly.
        state.accept_applied(applied).unwrap();
        assert!(state.applied_replayed);
        assert_eq!(
            state.status_note_key,
            Some("interventions.applied_replayed")
        );
        // Single-use blocks a fresh execute after apply.
        assert_eq!(
            state.prepare_execute(6),
            Err(InterventionBlock::ApprovalAlreadyUsed)
        );
        // Second approval after expired/used state denied.
        assert_eq!(
            state.prepare_approval(9),
            Err(InterventionBlock::ProposalNotOpen)
        );
    }

    #[test]
    fn revocation_metadata_and_idempotency_state_updates() {
        let mut state = InterventionsState::new();
        let grant = StoredPolicyGrant {
            grant: vitagene_persistence::PolicyGrant {
                grant_id: "grant-1".to_owned(),
                actor_id: state.actor_id.clone(),
                capability: CAP_INTERVENTION_PROPOSE.to_owned(),
                context: vitagene_persistence::SidecarContext {
                    world_id: WorldId::from_bytes([0x11; 16]),
                    branch_id: BranchId::from_bytes([0x22; 16]),
                    tick: 0,
                    phase: "policy".to_owned(),
                    command_seq: 0,
                },
                expires_at_tick: 100,
                max_uses: None,
            },
            uses: 0,
            state: PolicyGrantState::Active,
            created_at: 0,
        };
        state.apply_grant_result(Ok(grant));
        assert!(state.has_capability(CAP_INTERVENTION_PROPOSE, 10));
        state.apply_revoke_result(
            &InterventionOp::RevokeCapability {
                grant_id: "grant-1".to_owned(),
            },
            Ok(()),
        );
        assert_eq!(
            state.capability_status(CAP_INTERVENTION_PROPOSE, 10),
            CapabilityUiStatus::Revoked
        );
        assert_eq!(state.status_note_key, Some("interventions.cap_revoked"));

        // Proposal metadata merge updates list and current meta.
        state.proposals.push(StoredProposal {
            proposal_id: ProtocolProposalId::from_bytes([0x44; 16]),
            content_hash: Digest::from_bytes([0x55; 32]),
            context: vitagene_persistence::SidecarContext {
                world_id: WorldId::from_bytes([0x11; 16]),
                branch_id: BranchId::from_bytes([0x22; 16]),
                tick: 0,
                phase: "propose".to_owned(),
                command_seq: 0,
            },
            preconditions: PreconditionsV1 {
                world_id: WorldId::from_bytes([0x11; 16]),
                branch_id: BranchId::from_bytes([0x22; 16]),
                world_epoch: 1,
                expected_tick: 0,
                expected_revision: 0,
                expected_state_hash: None,
            },
            idempotency_key: IdempotencyKey::new("key").unwrap(),
            intervention_kind: 1,
            selection_origin: 2,
            state: vitagene_persistence::ProposalState::Open,
            expires_at_tick: 50,
            created_at: 1,
        });
        let mut meta = state.proposals[0].clone();
        meta.state = vitagene_persistence::ProposalState::Revoked;
        state.apply_proposal_meta_result(Ok(meta));
        assert_eq!(
            state.proposals[0].state,
            vitagene_persistence::ProposalState::Revoked
        );
        state.apply_approval_meta_result(Ok(StoredApproval {
            approval: ApprovalV1 {
                approval_id: ApprovalId::from_bytes([0x66; 16]),
                proposal_id: ProtocolProposalId::from_bytes([0x44; 16]),
                content_hash: Digest::from_bytes([0x55; 32]),
                approver: ActorId::new(TRUSTED_UI_ACTOR).unwrap(),
                issued_at_tick: 0,
                expires_at_tick: 10,
                single_use: true,
            },
            context: vitagene_persistence::SidecarContext {
                world_id: WorldId::from_bytes([0x11; 16]),
                branch_id: BranchId::from_bytes([0x22; 16]),
                tick: 0,
                phase: "approve".to_owned(),
                command_seq: 0,
            },
            state: ApprovalState::Revoked,
            created_at: 1,
        }));
        assert_eq!(state.known_approvals.len(), 1);
        assert_eq!(state.known_approvals[0].state, ApprovalState::Revoked);
        state.apply_idempotency_result(Ok(None));
        assert!(state.idempotency_record.is_none());
    }

    #[test]
    fn transport_error_and_pending_tracking() {
        let mut state = InterventionsState::new();
        state.begin_pending(1, InterventionOp::LoadCapabilities);
        state.begin_pending(2, InterventionOp::Propose);
        assert!(state.has_pending_work());
        assert_eq!(
            state.take_pending(1),
            Some(InterventionOp::LoadCapabilities)
        );
        assert_eq!(state.take_pending(2), Some(InterventionOp::Propose));
        assert!(!state.has_pending_work());
        let error = V2BridgeError::V2(vitagene_protocol::sim_v2::SimV2ErrorV1::extension(
            vitagene_protocol::sim_v2::SimV2ExtensionCode::ApprovalAlreadyUsed,
            false,
            "already consumed",
        ));
        state.record_transport_error(error);
        assert_eq!(state.status_note_key, Some("interventions.host_error"));
        assert!(state.approval_consumed);
        assert!(
            state
                .error
                .as_ref()
                .unwrap()
                .is_extension(vitagene_protocol::sim_v2::SimV2ExtensionCode::ApprovalAlreadyUsed)
        );
    }
}

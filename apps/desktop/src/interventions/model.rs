#[allow(unused_imports)]
use super::*;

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
    ExecutionPending,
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
            InterventionBlock::ExecutionPending => "interventions.execute_pending",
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

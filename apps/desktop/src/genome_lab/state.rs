#[allow(unused_imports)]
use super::*;

impl SandboxState {
    pub(super) fn invalidate(&mut self) {
        self.sandbox = None;
        self.source_revision = None;
        self.source_digest = None;
        self.last_step = None;
        self.last_snapshot = None;
        self.error = None;
    }
}

/// Source side of a compare request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareSource {
    Base,
    Parent,
    Current,
    Revision(DraftRevision),
}

/// Compare panel state.
#[derive(Debug, Clone)]
pub struct CompareState {
    pub left: CompareSource,
    pub right: CompareSource,
    pub report: Option<CompareReport>,
    pub error: Option<String>,
    pub left_label: String,
    pub right_label: String,
}

impl Default for CompareState {
    fn default() -> Self {
        Self {
            left: CompareSource::Base,
            right: CompareSource::Current,
            report: None,
            error: None,
            left_label: "BASE".to_string(),
            right_label: "CURRENT".to_string(),
        }
    }
}

/// Target choice for the safe apply workflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ApplyTargetChoice {
    #[default]
    ReplaceSelectedCell,
    InjectFounder,
}

impl ApplyTargetChoice {
    pub const ALL: [ApplyTargetChoice; 2] = [
        ApplyTargetChoice::ReplaceSelectedCell,
        ApplyTargetChoice::InjectFounder,
    ];
}

/// World snapshot preconditions captured when the apply dialog opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyWorldContext {
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub world_epoch: u64,
    pub expected_tick: u64,
    pub expected_revision: u64,
    pub expected_state_hash: Option<Digest>,
    pub current_tick: u64,
    pub selected_cell: Option<SelectedCellContext>,
}

/// Selected cell identity + current immutable genome reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedCellContext {
    pub cell_id: u64,
    pub genome: GenomeRefV1,
}

/// Defaults for `InjectGenome` preview fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InjectDraftParams {
    pub x_q16_16: i32,
    pub y_q16_16: i32,
    pub orientation_q16_16: i32,
    pub initial_matter_raw: u64,
    pub initial_energy_raw: u64,
}

impl Default for InjectDraftParams {
    fn default() -> Self {
        Self {
            x_q16_16: 0,
            y_q16_16: 0,
            orientation_q16_16: 0,
            initial_matter_raw: LAB_INJECT_DEFAULT_MATTER_RAW,
            initial_energy_raw: LAB_INJECT_DEFAULT_ENERGY_RAW,
        }
    }
}

/// Reasons the safe apply workflow is blocked or a transition is invalid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyBlock {
    NoDraft,
    DraftNotValidated,
    DraftInvalid,
    NoWorldContext,
    NoSelectedCell,
    InvalidOrigin,
    Protocol(String),
    TransportUnavailable,
    ContentMismatch,
    NotProposed,
    NotApproved,
    ApprovalMismatch,
    ApprovalExpired,
    ApprovalAlreadyUsed,
    InvalidExpiry,
    NotDispatched,
    PolicyDenied(String),
    Busy(String),
    TargetBusy(String),
    IdempotencyConflict(String),
    HostError { code: String, detail: String },
}

impl ApplyBlock {
    pub const fn label_key(&self) -> &'static str {
        match self {
            ApplyBlock::NoDraft => "lab.apply_block.no_draft",
            ApplyBlock::DraftNotValidated => "lab.apply_block.not_validated",
            ApplyBlock::DraftInvalid => "lab.apply_block.invalid",
            ApplyBlock::NoWorldContext => "lab.apply_block.no_context",
            ApplyBlock::NoSelectedCell => "lab.apply_block.no_cell",
            ApplyBlock::InvalidOrigin => "lab.apply_block.invalid_origin",
            ApplyBlock::Protocol(_) => "lab.apply_block.protocol",
            ApplyBlock::TransportUnavailable => "lab.apply_transport_unavailable",
            ApplyBlock::ContentMismatch => "lab.apply_block.content_mismatch",
            ApplyBlock::NotProposed => "lab.apply_block.not_proposed",
            ApplyBlock::NotApproved => "lab.apply_block.not_approved",
            ApplyBlock::ApprovalMismatch => "lab.apply_block.approval_mismatch",
            ApplyBlock::ApprovalExpired => "lab.apply_block.approval_expired",
            ApplyBlock::ApprovalAlreadyUsed => "lab.apply_block.approval_used",
            ApplyBlock::InvalidExpiry => "lab.apply_block.invalid_expiry",
            ApplyBlock::NotDispatched => "lab.apply_block.not_dispatched",
            ApplyBlock::PolicyDenied(_) => "lab.apply_block.policy_denied",
            ApplyBlock::Busy(_) => "lab.apply_block.host_busy",
            ApplyBlock::TargetBusy(_) => "lab.apply_block.target_busy",
            ApplyBlock::IdempotencyConflict(_) => "lab.apply_block.idempotency_conflict",
            ApplyBlock::HostError { .. } => "lab.apply_block.host_error",
        }
    }

    pub fn detail(&self) -> String {
        match self {
            ApplyBlock::Protocol(detail)
            | ApplyBlock::PolicyDenied(detail)
            | ApplyBlock::Busy(detail)
            | ApplyBlock::TargetBusy(detail)
            | ApplyBlock::IdempotencyConflict(detail) => detail.clone(),
            ApplyBlock::HostError { code, detail } => format!("{code}: {detail}"),
            _ => String::new(),
        }
    }
}

impl fmt::Display for ApplyBlock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApplyBlock::Protocol(detail) => write!(f, "protocol error: {detail}"),
            ApplyBlock::PolicyDenied(detail) => write!(f, "policy denied: {detail}"),
            ApplyBlock::Busy(detail) => write!(f, "host busy: {detail}"),
            ApplyBlock::TargetBusy(detail) => write!(f, "target busy: {detail}"),
            ApplyBlock::IdempotencyConflict(detail) => write!(f, "idempotency conflict: {detail}"),
            ApplyBlock::HostError { code, detail } => write!(f, "host error {code}: {detail}"),
            other => f.write_str(other.label_key()),
        }
    }
}

/// Snapshot of the validated draft used to build a protocol v2 proposal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyPreview {
    pub draft_id: DraftId,
    pub revision: DraftRevision,
    pub digest: [u8; 32],
    pub target: ApplyTargetChoice,
    pub selection_origin: SelectionOriginV1,
    pub preconditions: PreconditionsV1,
    pub idempotency_key: IdempotencyKey,
    pub intervention: InterventionKindV1,
    pub propose: ProposeInterventionV1,
    pub content_hash: Digest,
}

impl ApplyPreview {
    pub fn has_plan(&self) -> bool {
        self.propose.intervention == self.intervention
            && self.propose.preconditions == self.preconditions
            && self.propose.idempotency_key == self.idempotency_key
    }
}

/// UI-local approval state derived from a host-issued `ApprovalV1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalUiStatus {
    NotIssued,
    Valid { expires_at_tick: u64 },
    Expired { expires_at_tick: u64 },
    Used,
}

/// Safe apply dialog state machine.
#[derive(Debug, Clone)]
pub struct ApplyState {
    pub open: bool,
    pub target: ApplyTargetChoice,
    pub selection_origin: SelectionOriginV1,
    pub inject_params: InjectDraftParams,
    pub context: Option<ApplyWorldContext>,
    pub preview: Option<ApplyPreview>,
    pub review_diff: Option<CompareReport>,
    pub review_block: Option<ApplyBlock>,
    pub propose_attempted: bool,
    pub proposal: Option<InterventionProposalV1>,
    pub proposal_expires_at_tick: Option<u64>,
    pub approve_request: Option<ApproveProposalV1>,
    pub approval: Option<ApprovalV1>,
    pub approval_consumed: bool,
    pub execute_request: Option<InterventionExecuteV1>,
    pub applied: Option<InterventionAppliedV1>,
    pub applied_replayed: bool,
    pub error: Option<ApplyBlock>,
    pub status_note_key: Option<&'static str>,
}

impl Default for ApplyState {
    fn default() -> Self {
        Self {
            open: false,
            target: ApplyTargetChoice::ReplaceSelectedCell,
            selection_origin: SelectionOriginV1::UserDirected,
            inject_params: InjectDraftParams::default(),
            context: None,
            preview: None,
            review_diff: None,
            review_block: None,
            propose_attempted: false,
            proposal: None,
            proposal_expires_at_tick: None,
            approve_request: None,
            approval: None,
            approval_consumed: false,
            execute_request: None,
            applied: None,
            applied_replayed: false,
            error: None,
            status_note_key: None,
        }
    }
}

impl ApplyState {
    pub(super) fn reset_flow(&mut self) {
        self.preview = None;
        self.review_diff = None;
        self.review_block = None;
        self.propose_attempted = false;
        self.proposal = None;
        self.proposal_expires_at_tick = None;
        self.approve_request = None;
        self.approval = None;
        self.approval_consumed = false;
        self.execute_request = None;
        self.applied = None;
        self.applied_replayed = false;
        self.error = None;
        self.status_note_key = None;
    }

    pub fn reset_all(&mut self) {
        self.open = false;
        self.context = None;
        self.reset_flow();
    }

    /// UI status of the approval; expired/used are explicit non-color states.
    pub fn approval_status(&self, current_tick: u64) -> ApprovalUiStatus {
        if self.approval_consumed {
            return ApprovalUiStatus::Used;
        }
        match &self.approval {
            None => ApprovalUiStatus::NotIssued,
            Some(approval) => {
                if approval.is_expired_at(current_tick) {
                    ApprovalUiStatus::Expired {
                        expires_at_tick: approval.expires_at_tick,
                    }
                } else {
                    ApprovalUiStatus::Valid {
                        expires_at_tick: approval.expires_at_tick,
                    }
                }
            }
        }
    }
}

/// Complete Genome Lab state owned by the desktop UI.
#[derive(Debug, Clone)]
pub struct GenomeLabState {
    pub(super) lab: GenomeLab,
    pub(super) base: Option<BaseGenome>,
    pub(super) draft_id: Option<DraftId>,
    pub(super) committed_source: String,
    pub(super) edit_buffer: String,
    /// Editor-core document mirror (buffer, selection, undo history, draft
    /// binding). Authoritative draft revisions still live in `lab`.
    pub(super) editor_document: EditorDocument,
    pub(super) cursor: usize,
    pub(super) compiled: Option<AssembledGenome>,
    pub(super) validation: Option<DraftValidation>,
    pub(super) validation_error: Option<String>,
    pub(super) line_map: Vec<EditorLine>,
    pub(super) tab: GenomeLabTab,
    pub(super) compare: CompareState,
    pub(super) sandbox: SandboxState,
    pub(super) apply: ApplyState,
    pub(super) last_error: Option<String>,
    pub(super) last_message_key: Option<&'static str>,
    pub(super) last_dirty_edit: bool,
}

impl Default for GenomeLabState {
    fn default() -> Self {
        Self::new()
    }
}

/// Local, bounded sessions. None is the original live-cell draft.
#[derive(Default)]
pub struct ReferenceLibrary {
    pub(super) active: Option<usize>,
    pub(super) parked: std::collections::BTreeMap<Option<usize>, GenomeLabState>,
}

impl ReferenceLibrary {
    pub fn active(&self) -> Option<usize> {
        self.active
    }

    pub fn switch(&mut self, current: &mut GenomeLabState, index: Option<usize>) {
        if self.active == index || current.apply_state().open {
            return;
        }
        let next = if let Some(state) = self.parked.remove(&index) {
            state
        } else if let Some((_, source)) =
            index.and_then(|i| vitagene_scheduler::host::REFERENCE_GENOMES.get(i))
        {
            let mut state = GenomeLabState::new();
            let result = vitagene_genome::assemble(source)
                .map_err(|error| error.to_string())
                .and_then(|genome| genome.encode().map_err(|error| error.to_string()))
                .and_then(|bytes| state.load_genome(None, &bytes));
            if let Err(message) = result {
                current.last_error = Some(message);
                return;
            }
            state
        } else {
            return;
        };
        self.parked
            .insert(self.active, std::mem::replace(current, next));
        self.active = index;
    }
}

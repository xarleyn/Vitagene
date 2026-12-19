//! Genome Lab desktop UI state (VIT-70).
//!
//! This module is pure UI state on top of the read-only `vitagene-genome-lab`
//! core and the protocol v2 intervention DTOs. Nothing here mutates the
//! simulation world, imports scheduler/simulation internals or touches live VM
//! registers:
//!
//! * the **Editor** keeps an immutable-revision draft (`DraftId`,
//!   `DraftRevision`) with an optimistic edit buffer, line ↔ instruction
//!   mapping and raw-word patching (`expected_revision`/`expected_word`);
//! * **Validation** splits structural/assembly diagnostics from sandbox
//!   runtime `FaultKind`s;
//! * **Compare** uses the official positional compare and always labels the
//!   alignment as assumed (`no stable gene id`);
//! * **Sandbox** is VM-only (`Sandbox` with deterministic fuel/budget/fixtures
//!   and bounded trace ring);
//! * **Safe apply** is a two-phase protocol v2 state machine (propose →
//!   trusted-UI approval → execute) shown in a dialog. The current `SimBridge`
//!   has no v2 transport, so UI attempts report an explicit `Unavailable`
//!   state while the seams (`apply_receive_proposal`,
//!   `apply_receive_approval`, `apply_execute_via_transport`,
//!   `apply_receive_applied`) let VIT-65 wire the transport without changing
//!   the state model.

use std::fmt;

use vitagene_genevm::{FaultKind, SenseInputs, TraceEvent, VmConfig};
use vitagene_genome::{Channel, Instruction, Opcode, Q16_ONE};
use vitagene_genome_lab::{
    ApplyGate, AssembledGenome, CompareReport, Draft, DraftId, DraftRevision, DraftSource,
    DraftState, DraftValidation, GenomeLab, LabError, Sandbox, SandboxConfig, SandboxError,
    SandboxSnapshot, SandboxStep, SandboxStopReason, Unavailable, ValidationIssue,
    ValidationIssueKind, ValidationReport, compare_bytes, compile_draft_source, decode_genome,
    disassemble, genome_digest_v1,
};
use vitagene_protocol::sim::GenomeRefV1;
use vitagene_protocol::sim_v2::{
    ActorId, ApprovalReferenceV1, ApprovalV1, ApproveProposalV1, IdempotencyKey,
    InjectGenomeProposalV1, InterventionAppliedV1, InterventionExecuteV1, InterventionKindV1,
    InterventionOutcomeV1, InterventionProposalV1, PreconditionsV1, ProposalReceiptV1,
    ProposeInterventionV1, ReplaceGenomeResetVmProposalV1, SelectionOriginV1, SpawnPlacementV1,
    compute_proposal_content_hash,
};
use vitagene_protocol::{BranchId, Digest, GenomeV1, WorldId};

/// Trusted local UI actor name used in `ApproveProposalV1` requests.
pub const TRUSTED_UI_ACTOR: &str = "vitagene-desktop-trusted-ui";
/// Default trace ring capacity exposed in the sandbox panel.
pub const LAB_SANDBOX_TRACE_CAPACITY: usize = 256;
/// Default injection matter/energy defaults shown in the InjectGenome preview.
pub const LAB_INJECT_DEFAULT_MATTER_RAW: u64 = 1 << 16;
pub const LAB_INJECT_DEFAULT_ENERGY_RAW: u64 = 1 << 16;

/// Active tab of the Genome Lab overlay (UI-local state).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GenomeLabTab {
    #[default]
    Editor,
    Compare,
    Sandbox,
    Apply,
}

impl GenomeLabTab {
    pub const ALL: [GenomeLabTab; 4] = [
        GenomeLabTab::Editor,
        GenomeLabTab::Compare,
        GenomeLabTab::Sandbox,
        GenomeLabTab::Apply,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            GenomeLabTab::Editor => "editor",
            GenomeLabTab::Compare => "compare",
            GenomeLabTab::Sandbox => "sandbox",
            GenomeLabTab::Apply => "apply",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            GenomeLabTab::Editor => "lab.tab.editor",
            GenomeLabTab::Compare => "lab.tab.compare",
            GenomeLabTab::Sandbox => "lab.tab.sandbox",
            GenomeLabTab::Apply => "lab.tab.apply",
        }
    }
}

/// Errors of local draft editing operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftEditError {
    NoDraft,
    StaleRevision {
        expected: DraftRevision,
        current: DraftRevision,
    },
    UnknownDraft,
    InvalidLine {
        line: usize,
        line_count: usize,
    },
    UncompiledDraft,
    UnknownInstruction {
        gene: u16,
        pc: u32,
    },
    StaleWord {
        gene: u16,
        pc: u32,
        expected_word: u32,
        actual_word: u32,
    },
    Lab(LabError),
}

impl DraftEditError {
    pub const fn label_key(&self) -> &'static str {
        match self {
            DraftEditError::NoDraft => "lab.err.no_draft",
            DraftEditError::StaleRevision { .. } => "lab.err.stale_revision",
            DraftEditError::UnknownDraft => "lab.err.unknown_draft",
            DraftEditError::InvalidLine { .. } => "lab.err.invalid_line",
            DraftEditError::UncompiledDraft => "lab.err.uncompiled",
            DraftEditError::UnknownInstruction { .. } => "lab.err.unknown_instruction",
            DraftEditError::StaleWord { .. } => "lab.err.stale_word",
            DraftEditError::Lab(_) => "lab.err.lab",
        }
    }

    pub fn detail(&self) -> String {
        match self {
            DraftEditError::StaleRevision { expected, current } => {
                format!("expected {} current {}", expected.raw(), current.raw())
            }
            DraftEditError::InvalidLine { line, line_count } => {
                format!("line {line} of {line_count}")
            }
            DraftEditError::UnknownInstruction { gene, pc } => format!("gene {gene} pc {pc}"),
            DraftEditError::StaleWord {
                gene,
                pc,
                expected_word,
                actual_word,
            } => format!(
                "gene {gene} pc {pc} expected 0x{expected_word:08X} actual 0x{actual_word:08X}"
            ),
            DraftEditError::Lab(error) => error.to_string(),
            DraftEditError::NoDraft
            | DraftEditError::UnknownDraft
            | DraftEditError::UncompiledDraft => String::new(),
        }
    }
}

impl fmt::Display for DraftEditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DraftEditError::NoDraft => f.write_str("no draft loaded"),
            DraftEditError::StaleRevision { expected, current } => write!(
                f,
                "stale draft revision: expected r{}, current r{}",
                expected.raw(),
                current.raw()
            ),
            DraftEditError::UnknownDraft => f.write_str("unknown draft"),
            DraftEditError::InvalidLine { line, line_count } => {
                write!(f, "line {line} outside 1..={line_count}")
            }
            DraftEditError::UncompiledDraft => f.write_str("current draft does not compile"),
            DraftEditError::UnknownInstruction { gene, pc } => {
                write!(f, "no instruction at gene {gene} pc {pc}")
            }
            DraftEditError::StaleWord {
                gene,
                pc,
                expected_word,
                actual_word,
            } => write!(
                f,
                "stale instruction word at gene {gene} pc {pc}: expected 0x{expected_word:08X}, actual 0x{actual_word:08X}"
            ),
            DraftEditError::Lab(error) => error.fmt(f),
        }
    }
}

impl From<LabError> for DraftEditError {
    fn from(error: LabError) -> Self {
        match error {
            LabError::StaleRevision { current, stale, .. } => DraftEditError::StaleRevision {
                expected: stale,
                current,
            },
            LabError::UnknownDraft(_) => DraftEditError::UnknownDraft,
            other => DraftEditError::Lab(other),
        }
    }
}

/// Mapping of one assembly source line to an instruction in the compiled draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineInstructionRef {
    pub gene: u16,
    pub gene_name_index: u16,
    pub pc: u32,
    pub word: u32,
    pub opcode: Option<Opcode>,
}

/// Classification of one editor source line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorLineKind {
    Blank,
    Comment,
    Directive,
    GeneHeader,
    Label,
    Instruction,
    End,
    Other,
}

/// One rendered editor line with its optional instruction mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorLine {
    pub number: usize,
    pub text: String,
    pub kind: EditorLineKind,
    pub instruction: Option<LineInstructionRef>,
}

/// Immutable base genome loaded from `GetGenome` VGEN bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseGenome {
    pub genome_ref: Option<GenomeRefV1>,
    pub digest: [u8; 32],
    pub bytes: Vec<u8>,
    pub text: String,
}

/// Structural/assembly diagnostic location derived from typed issue kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticPosition {
    SourceLine(usize),
    Instruction { gene: u16, pc: u32 },
    Gene(u16),
    Genome,
    Unknown,
}

/// One diagnostic row in the validation report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationDiagnostic {
    pub message: String,
    pub category: &'static str,
    pub position: DiagnosticPosition,
}

impl ValidationDiagnostic {
    pub fn position_label(&self) -> String {
        match self.position {
            DiagnosticPosition::SourceLine(line) => format!("line {line}"),
            DiagnosticPosition::Instruction { gene, pc } => format!("G{gene}:PC{pc}"),
            DiagnosticPosition::Gene(gene) => format!("G{gene}"),
            DiagnosticPosition::Genome => "genome".to_string(),
            DiagnosticPosition::Unknown => "—".to_string(),
        }
    }
}

/// Split validation report for UI rendering: structural errors and runtime
/// risk warnings stay distinct from sandbox `FaultKind`s.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ValidationView {
    pub valid: bool,
    pub digest: Option<[u8; 32]>,
    pub stats: Option<String>,
    pub errors: Vec<ValidationDiagnostic>,
    pub warnings: Vec<ValidationDiagnostic>,
}

/// One runtime fault observed in isolated sandbox trace events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxFaultView {
    pub tick: u64,
    pub gene: u16,
    pub ip: u32,
    pub word: u32,
    pub kind: Option<FaultKind>,
}

/// Deterministic sandbox sense input fixtures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SandboxFixture {
    #[default]
    Zeroed,
    NutrientRich,
    Stress,
}

impl SandboxFixture {
    pub const ALL: [SandboxFixture; 3] = [
        SandboxFixture::Zeroed,
        SandboxFixture::NutrientRich,
        SandboxFixture::Stress,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            SandboxFixture::Zeroed => "zeroed",
            SandboxFixture::NutrientRich => "nutrient",
            SandboxFixture::Stress => "stress",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            SandboxFixture::Zeroed => "lab.fixture_zeroed",
            SandboxFixture::NutrientRich => "lab.fixture_nutrient",
            SandboxFixture::Stress => "lab.fixture_stress",
        }
    }

    /// Deterministic caller-supplied `SenseInputs` (never live perception).
    pub fn inputs(self) -> SenseInputs {
        let mut inputs = SenseInputs::new();
        match self {
            SandboxFixture::Zeroed => {}
            SandboxFixture::NutrientRich => {
                inputs.set_channel(Channel::Nutrients, 12 * Q16_ONE);
                inputs.set_channel(Channel::Energy, 4 * Q16_ONE);
                inputs.set_channel(Channel::Light, 8 * Q16_ONE);
                inputs.set_gradient(Channel::Nutrients, Q16_ONE);
            }
            SandboxFixture::Stress => {
                inputs.set_channel(Channel::Toxins, 8 * Q16_ONE);
                inputs.set_channel(Channel::Damage, 4 * Q16_ONE);
                inputs.set_channel(Channel::Temperature, -2 * Q16_ONE);
            }
        }
        inputs
    }
}

/// Deterministic sandbox configuration exposed by the panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxOptions {
    pub fixture: SandboxFixture,
    pub initial_fuel_raw: i32,
    pub max_steps: u32,
    pub fault_limit: Option<u32>,
    pub trace_capacity: usize,
}

impl Default for SandboxOptions {
    fn default() -> Self {
        Self {
            fixture: SandboxFixture::Zeroed,
            initial_fuel_raw: vitagene_genome_lab::DEFAULT_SANDBOX_FUEL_RAW,
            max_steps: vitagene_genome_lab::DEFAULT_SANDBOX_MAX_STEPS,
            fault_limit: None,
            trace_capacity: LAB_SANDBOX_TRACE_CAPACITY,
        }
    }
}

impl SandboxOptions {
    pub fn config(&self) -> SandboxConfig {
        let vm_config = VmConfig {
            trace_capacity: self.trace_capacity,
            ..VmConfig::default()
        };
        SandboxConfig {
            vm_config,
            initial_fuel_raw: self.initial_fuel_raw,
            max_steps: self.max_steps,
            fault_limit: self.fault_limit,
        }
    }
}

/// UI error of sandbox operations: no draft loaded or typed sandbox error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxUiError {
    NoDraft,
    Sandbox(SandboxError),
}

impl From<SandboxError> for SandboxUiError {
    fn from(error: SandboxError) -> Self {
        SandboxUiError::Sandbox(error)
    }
}

impl fmt::Display for SandboxUiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SandboxUiError::NoDraft => f.write_str("no draft loaded"),
            SandboxUiError::Sandbox(error) => error.fmt(f),
        }
    }
}

/// Summary of one bounded sandbox run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxRunReport {
    pub steps_executed: u32,
    pub stop_reason: Option<SandboxStopReason>,
    pub faults: u32,
    pub fuel_raw: i32,
    pub trace_len: usize,
    pub trace_dropped: u64,
}

/// VM-only sandbox panel state.
#[derive(Debug, Clone, Default)]
pub struct SandboxState {
    pub options: SandboxOptions,
    pub sandbox: Option<Sandbox>,
    pub source_revision: Option<DraftRevision>,
    pub source_digest: Option<[u8; 32]>,
    pub last_step: Option<SandboxStep>,
    pub last_snapshot: Option<SandboxSnapshot>,
    pub error: Option<String>,
}

impl SandboxState {
    fn invalidate(&mut self) {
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
    fn reset_flow(&mut self) {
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
    lab: GenomeLab,
    base: Option<BaseGenome>,
    draft_id: Option<DraftId>,
    committed_source: String,
    edit_buffer: String,
    cursor: usize,
    compiled: Option<AssembledGenome>,
    validation: Option<DraftValidation>,
    validation_error: Option<String>,
    line_map: Vec<EditorLine>,
    tab: GenomeLabTab,
    compare: CompareState,
    sandbox: SandboxState,
    apply: ApplyState,
    last_error: Option<String>,
    last_message_key: Option<&'static str>,
    last_dirty_edit: bool,
}

impl Default for GenomeLabState {
    fn default() -> Self {
        Self::new()
    }
}

/// Local, bounded sessions. None is the original live-cell draft.
#[derive(Default)]
pub struct ReferenceLibrary {
    active: Option<usize>,
    parked: std::collections::BTreeMap<Option<usize>, GenomeLabState>,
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

impl GenomeLabState {
    pub fn new() -> Self {
        Self {
            lab: GenomeLab::new(),
            base: None,
            draft_id: None,
            committed_source: String::new(),
            edit_buffer: String::new(),
            cursor: 0,
            compiled: None,
            validation: None,
            validation_error: None,
            line_map: Vec::new(),
            tab: GenomeLabTab::Editor,
            compare: CompareState::default(),
            sandbox: SandboxState::default(),
            apply: ApplyState::default(),
            last_error: None,
            last_message_key: None,
            last_dirty_edit: false,
        }
    }

    // -- accessors ---------------------------------------------------------

    pub fn tab(&self) -> GenomeLabTab {
        self.tab
    }

    pub fn set_tab(&mut self, tab: GenomeLabTab) {
        self.tab = tab;
    }

    pub fn base(&self) -> Option<&BaseGenome> {
        self.base.as_ref()
    }

    pub fn draft_id(&self) -> Option<DraftId> {
        self.draft_id
    }

    pub fn draft(&self) -> Option<&Draft> {
        self.draft_id.and_then(|id| self.lab.draft(id))
    }

    pub fn revision(&self) -> Option<DraftRevision> {
        self.draft().map(Draft::revision)
    }

    pub fn draft_state(&self) -> Option<DraftState> {
        self.draft().map(Draft::state)
    }

    pub fn committed_source(&self) -> &str {
        &self.committed_source
    }

    pub fn edit_buffer(&self) -> &str {
        &self.edit_buffer
    }

    /// Replace the unsaved edit buffer (UI-local text editing only).
    pub fn set_edit_buffer(&mut self, text: impl Into<String>) {
        self.edit_buffer = text.into();
        self.cursor = self.edit_buffer.chars().count();
        self.last_dirty_edit = false;
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn is_dirty(&self) -> bool {
        self.edit_buffer != self.committed_source
    }

    pub fn validation(&self) -> Option<&DraftValidation> {
        self.validation.as_ref()
    }

    pub fn validation_error(&self) -> Option<&str> {
        self.validation_error.as_deref()
    }

    pub fn compiled(&self) -> Option<&AssembledGenome> {
        self.compiled.as_ref()
    }

    pub fn line_map(&self) -> &[EditorLine] {
        &self.line_map
    }

    pub fn compare_state(&self) -> &CompareState {
        &self.compare
    }

    pub fn sandbox_state(&self) -> &SandboxState {
        &self.sandbox
    }

    pub fn apply_state(&self) -> &ApplyState {
        &self.apply
    }

    pub fn apply_state_mut(&mut self) -> &mut ApplyState {
        &mut self.apply
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn last_message_key(&self) -> Option<&'static str> {
        self.last_message_key
    }

    /// True when the editor rejected an edit but rolled back the buffer.
    pub fn last_dirty_edit(&self) -> bool {
        self.last_dirty_edit
    }

    pub fn apply_gate(&self) -> Option<Result<ApplyGate, LabError>> {
        self.draft_id.map(|id| self.lab.apply_gate_current(id))
    }

    // -- draft loading and editing ----------------------------------------

    /// Load canonical VGEN v1 bytes from `GetGenome` into a new local draft.
    ///
    /// Returns `Ok(None)` when the same genome digest is already loaded (the
    /// local draft and unsaved buffer are preserved).
    pub fn load_genome(
        &mut self,
        genome_ref: Option<GenomeRefV1>,
        bytes: &[u8],
    ) -> Result<Option<DraftId>, String> {
        let digest = genome_digest_v1(bytes);
        if let Some(base) = &self.base
            && base.digest == digest
            && self.draft_id.is_some()
        {
            return Ok(None);
        }
        let genome = decode_genome(bytes).map_err(|error| error.to_string())?;
        let text = disassemble(&genome);
        let assembled = compile_draft_source(&DraftSource::Assembly(text.clone()))
            .map_err(|error| error.to_string())?;
        if assembled.bytes != bytes {
            return Err("canonical assembly round-trip mismatch".to_string());
        }
        let canonical_digest = genome_digest_v1(&assembled.bytes);
        if canonical_digest != digest {
            return Err("canonical genome digest mismatch".to_string());
        }

        // A new genome starts a fresh local session; old drafts were never
        // applied to the world and keep no live handle.
        self.lab = GenomeLab::new();
        let draft = self
            .lab
            .create_draft(DraftSource::Assembly(text.clone()))
            .map_err(|error| error.to_string())?;
        self.base = Some(BaseGenome {
            genome_ref,
            digest,
            bytes: assembled.bytes.clone(),
            text: text.clone(),
        });
        self.draft_id = Some(draft.id());
        self.committed_source = text.clone();
        self.edit_buffer = text;
        self.cursor = self.edit_buffer.chars().count();
        self.compiled = Some(assembled);
        self.validation = None;
        self.validation_error = None;
        self.line_map = analyze_source(&self.committed_source, self.compiled.as_ref());
        self.tab = GenomeLabTab::Editor;
        self.compare = CompareState::default();
        self.sandbox.invalidate();
        self.apply.reset_all();
        self.last_error = None;
        self.last_message_key = Some("lab.loaded");
        self.last_dirty_edit = false;
        Ok(Some(draft.id()))
    }

    /// Local text editing of the draft buffer (not yet a draft revision).
    pub fn text_insert(&mut self, ch: char) {
        let mut chars: Vec<char> = self.edit_buffer.chars().collect();
        let index = self.cursor.min(chars.len());
        chars.insert(index, ch);
        self.edit_buffer = chars.into_iter().collect();
        self.cursor = index + 1;
        self.last_dirty_edit = false;
    }

    pub fn text_backspace(&mut self) {
        let mut chars: Vec<char> = self.edit_buffer.chars().collect();
        if self.cursor == 0 || chars.is_empty() {
            return;
        }
        let index = self.cursor.min(chars.len());
        chars.remove(index - 1);
        self.edit_buffer = chars.into_iter().collect();
        self.cursor = index - 1;
        self.last_dirty_edit = false;
    }

    pub fn text_delete(&mut self) {
        let mut chars: Vec<char> = self.edit_buffer.chars().collect();
        let index = self.cursor.min(chars.len());
        if index >= chars.len() {
            return;
        }
        chars.remove(index);
        self.edit_buffer = chars.into_iter().collect();
        self.last_dirty_edit = false;
    }

    pub fn cursor_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn cursor_right(&mut self) {
        let len = self.edit_buffer.chars().count();
        self.cursor = (self.cursor + 1).min(len);
    }

    pub fn cursor_home(&mut self) {
        let chars: Vec<char> = self.edit_buffer.chars().collect();
        let index = self.cursor.min(chars.len());
        let mut start = index;
        while start > 0 && chars[start - 1] != '\n' {
            start -= 1;
        }
        self.cursor = start;
    }

    pub fn cursor_end(&mut self) {
        let chars: Vec<char> = self.edit_buffer.chars().collect();
        let index = self.cursor.min(chars.len());
        let mut end = index;
        while end < chars.len() && chars[end] != '\n' {
            end += 1;
        }
        self.cursor = end;
    }

    pub fn cursor_vertical(&mut self, delta: i32) {
        let chars: Vec<char> = self.edit_buffer.chars().collect();
        let index = self.cursor.min(chars.len());
        let mut line_start = index;
        while line_start > 0 && chars[line_start - 1] != '\n' {
            line_start -= 1;
        }
        let column = index - line_start;
        let mut lines: Vec<(usize, usize)> = Vec::new();
        let mut start = 0usize;
        for (i, ch) in chars.iter().enumerate() {
            if *ch == '\n' {
                lines.push((start, i));
                start = i + 1;
            }
        }
        lines.push((start, chars.len()));
        let current_line = lines
            .iter()
            .position(|(s, e)| index >= *s && index <= *e)
            .unwrap_or(0);
        let target_line = if delta < 0 {
            current_line.saturating_sub(delta.unsigned_abs() as usize)
        } else {
            (current_line + delta as usize).min(lines.len().saturating_sub(1))
        };
        let (target_start, target_end) = lines[target_line];
        self.cursor = (target_start + column).min(target_end);
    }

    /// Cursor line (1-based) in the edit buffer.
    pub fn cursor_line(&self) -> usize {
        self.edit_buffer
            .chars()
            .take(self.cursor)
            .filter(|ch| *ch == '\n')
            .count()
            + 1
    }

    pub fn revert_edit_buffer(&mut self) {
        self.edit_buffer = self.committed_source.clone();
        self.cursor = self.edit_buffer.chars().count();
        self.last_error = None;
        self.last_message_key = Some("lab.reverted");
        self.last_dirty_edit = false;
    }

    fn apply_committed_source(&mut self, source: String, revision: DraftRevision) {
        self.committed_source = source;
        self.edit_buffer = self.committed_source.clone();
        self.cursor = self.edit_buffer.chars().count();
        self.validation = None;
        self.validation_error = None;
        self.compiled =
            compile_draft_source(&DraftSource::Assembly(self.committed_source.clone())).ok();
        self.line_map = analyze_source(&self.committed_source, self.compiled.as_ref());
        self.sandbox.invalidate();
        self.apply.reset_all();
        self.last_error = None;
        self.last_dirty_edit = false;
        self.last_message_key = Some("lab.saved_revision");
        let _ = revision;
    }

    /// Commit the edit buffer as a new immutable draft revision.
    ///
    /// On stale `expected_revision` the edit is rejected and the uncommitted
    /// buffer is rolled back to the committed revision.
    pub fn commit_buffer(
        &mut self,
        expected_revision: DraftRevision,
    ) -> Result<DraftRevision, DraftEditError> {
        let id = self.draft_id.ok_or(DraftEditError::NoDraft)?;
        let current = self
            .draft()
            .map(Draft::revision)
            .ok_or(DraftEditError::NoDraft)?;
        if current != expected_revision {
            let error = DraftEditError::StaleRevision {
                expected: expected_revision,
                current,
            };
            self.rollback_stale(error.clone());
            return Err(error);
        }
        let source = self.edit_buffer.clone();
        match self
            .lab
            .edit_draft(id, expected_revision, DraftSource::Assembly(source.clone()))
        {
            Ok(draft) => {
                let revision = draft.revision();
                self.apply_committed_source(source, revision);
                Ok(revision)
            }
            Err(LabError::StaleRevision { current, stale, .. }) => {
                let error = DraftEditError::StaleRevision {
                    expected: stale,
                    current,
                };
                self.rollback_stale(error.clone());
                Err(error)
            }
            Err(other) => Err(DraftEditError::from(other)),
        }
    }

    fn rollback_stale(&mut self, error: DraftEditError) {
        self.edit_buffer = self.committed_source.clone();
        self.cursor = self.edit_buffer.chars().count();
        self.last_error = Some(error.to_string());
        self.last_message_key = Some("lab.edit_rollback");
        self.last_dirty_edit = true;
    }

    /// Commit the buffer (if dirty) and validate the current revision.
    pub fn save_and_validate(
        &mut self,
        expected_revision: DraftRevision,
    ) -> Result<DraftValidation, DraftEditError> {
        if self.is_dirty() {
            self.commit_buffer(expected_revision)?;
        }
        self.validate()
    }

    /// Replace one source line and commit it as a new revision.
    pub fn patch_line(
        &mut self,
        expected_revision: DraftRevision,
        line: usize,
        new_text: &str,
    ) -> Result<DraftRevision, DraftEditError> {
        let current = self.revision().ok_or(DraftEditError::NoDraft)?;
        if current != expected_revision {
            let error = DraftEditError::StaleRevision {
                expected: expected_revision,
                current,
            };
            self.rollback_stale(error.clone());
            return Err(error);
        }
        let lines: Vec<&str> = self.committed_source.split('\n').collect();
        if line == 0 || line > lines.len() {
            return Err(DraftEditError::InvalidLine {
                line,
                line_count: lines.len(),
            });
        }
        let mut next: Vec<String> = lines.iter().map(|s| (*s).to_string()).collect();
        next[line - 1] = new_text.to_string();
        let source = next.join("\n");
        let id = self.draft_id.ok_or(DraftEditError::NoDraft)?;
        match self
            .lab
            .edit_draft(id, expected_revision, DraftSource::Assembly(source.clone()))
        {
            Ok(draft) => {
                let revision = draft.revision();
                self.apply_committed_source(source, revision);
                Ok(revision)
            }
            Err(error) => Err(DraftEditError::from(error)),
        }
    }

    /// Raw-word patch with optimistic `expected_revision` and
    /// `expected_word` guards. Unknown opcodes are preserved as raw words.
    pub fn patch_word(
        &mut self,
        expected_revision: DraftRevision,
        gene: u16,
        pc: u32,
        expected_word: u32,
        new_word: u32,
    ) -> Result<DraftRevision, DraftEditError> {
        let id = self.draft_id.ok_or(DraftEditError::NoDraft)?;
        let current = self.revision().ok_or(DraftEditError::NoDraft)?;
        if current != expected_revision {
            let error = DraftEditError::StaleRevision {
                expected: expected_revision,
                current,
            };
            self.rollback_stale(error.clone());
            return Err(error);
        }
        let source = self.committed_source.clone();
        let assembled = compile_draft_source(&DraftSource::Assembly(source))
            .map_err(|_| DraftEditError::UncompiledDraft)?;
        let mut genome = assembled.genome;
        let gene_slot = genome
            .genes
            .get_mut(gene as usize)
            .ok_or(DraftEditError::UnknownInstruction { gene, pc })?;
        let pc_slot = gene_slot
            .instructions
            .get_mut(pc as usize)
            .ok_or(DraftEditError::UnknownInstruction { gene, pc })?;
        let actual_word = pc_slot.word();
        if actual_word != expected_word {
            return Err(DraftEditError::StaleWord {
                gene,
                pc,
                expected_word,
                actual_word,
            });
        }
        *pc_slot = Instruction::from_word(new_word);
        let new_source = disassemble(&genome);
        match self.lab.edit_draft(
            id,
            expected_revision,
            DraftSource::Assembly(new_source.clone()),
        ) {
            Ok(draft) => {
                let revision = draft.revision();
                self.apply_committed_source(new_source, revision);
                Ok(revision)
            }
            Err(error) => Err(DraftEditError::from(error)),
        }
    }

    /// Reverse line mapping: find the source line of `(gene, pc)`.
    pub fn line_for_instruction(&self, gene: u16, pc: u32) -> Option<usize> {
        self.line_map.iter().find_map(|line| {
            line.instruction
                .and_then(|mapped| (mapped.gene == gene && mapped.pc == pc).then_some(line.number))
        })
    }

    // -- validation --------------------------------------------------------

    /// Run the official validation helper for the current draft revision.
    pub fn validate(&mut self) -> Result<DraftValidation, DraftEditError> {
        let id = self.draft_id.ok_or(DraftEditError::NoDraft)?;
        let validation = self.lab.validate_draft(id)?;
        self.validation_error = None;
        self.compiled =
            compile_draft_source(&DraftSource::Assembly(self.committed_source.clone())).ok();
        self.line_map = analyze_source(&self.committed_source, self.compiled.as_ref());
        self.validation = Some(validation.clone());
        self.last_error = None;
        self.last_message_key = Some("lab.validated");
        Ok(validation)
    }

    /// Split validation report into structural errors and semantic warnings.
    pub fn validation_view(&self) -> Option<ValidationView> {
        let validation = self.validation.as_ref()?;
        Some(build_validation_view(&validation.report))
    }

    // -- compare -----------------------------------------------------------

    pub fn set_compare_sides(&mut self, left: CompareSource, right: CompareSource) {
        self.compare.left = left;
        self.compare.right = right;
    }

    fn compile_source_for(&self, source: CompareSource) -> Result<(Vec<u8>, String), String> {
        let id = self.draft_id.ok_or_else(|| "no draft loaded".to_string())?;
        match source {
            CompareSource::Base => self
                .base
                .as_ref()
                .map(|base| (base.bytes.clone(), "BASE".to_string()))
                .ok_or_else(|| "no base genome loaded".to_string()),
            CompareSource::Current => {
                let draft = self
                    .lab
                    .draft(id)
                    .ok_or_else(|| "no draft loaded".to_string())?;
                let compiled = compile_draft_source(draft.source()).map_err(|e| e.to_string())?;
                Ok((compiled.bytes, "CURRENT".to_string()))
            }
            CompareSource::Parent => {
                let draft = self
                    .lab
                    .draft(id)
                    .ok_or_else(|| "no draft loaded".to_string())?;
                let parent = draft
                    .parent()
                    .ok_or_else(|| "draft has no parent revision".to_string())?;
                let snapshot = self
                    .lab
                    .snapshot_revision(id, parent)
                    .ok_or_else(|| "parent revision missing".to_string())?;
                let compiled = compile_draft_source(&snapshot.source).map_err(|e| e.to_string())?;
                Ok((compiled.bytes, format!("R{}", parent.raw())))
            }
            CompareSource::Revision(revision) => {
                let snapshot = self
                    .lab
                    .snapshot_revision(id, revision)
                    .ok_or_else(|| format!("revision r{} not found", revision.raw()))?;
                let compiled = compile_draft_source(&snapshot.source).map_err(|e| e.to_string())?;
                Ok((compiled.bytes, format!("R{}", revision.raw())))
            }
        }
    }

    /// Compare the selected compare sides using the official compare helper.
    pub fn run_compare(&mut self) -> Result<CompareReport, String> {
        let left = self.compare.left;
        let right = self.compare.right;
        let (left_bytes, left_label) = match self.compile_source_for(left) {
            Ok(value) => value,
            Err(error) => {
                self.compare.report = None;
                self.compare.error = Some(error.clone());
                return Err(error);
            }
        };
        let (right_bytes, right_label) = match self.compile_source_for(right) {
            Ok(value) => value,
            Err(error) => {
                self.compare.report = None;
                self.compare.error = Some(error.clone());
                return Err(error);
            }
        };
        match compare_bytes(&left_bytes, &right_bytes) {
            Ok(report) => {
                self.compare.left_label = left_label;
                self.compare.right_label = right_label;
                self.compare.error = None;
                self.compare.report = Some(report.clone());
                Ok(report)
            }
            Err(error) => {
                let message = error.to_string();
                self.compare.report = None;
                self.compare.error = Some(message.clone());
                Err(message)
            }
        }
    }

    pub fn compare_current_to_base(&mut self) -> Result<CompareReport, String> {
        self.set_compare_sides(CompareSource::Base, CompareSource::Current);
        self.run_compare()
    }

    pub fn compare_current_to_parent(&mut self) -> Result<CompareReport, String> {
        self.set_compare_sides(CompareSource::Parent, CompareSource::Current);
        self.run_compare()
    }

    /// Compare two arbitrary canonical VGEN v1 byte strings (UI-only report).
    pub fn compare_two_genomes(
        &mut self,
        left_label: &str,
        left_bytes: &[u8],
        right_label: &str,
        right_bytes: &[u8],
    ) -> Result<CompareReport, String> {
        match compare_bytes(left_bytes, right_bytes) {
            Ok(report) => {
                self.compare.left_label = left_label.to_string();
                self.compare.right_label = right_label.to_string();
                self.compare.report = Some(report.clone());
                self.compare.error = None;
                Ok(report)
            }
            Err(error) => {
                let message = error.to_string();
                self.compare.report = None;
                self.compare.error = Some(message.clone());
                Err(message)
            }
        }
    }

    // -- VM-only sandbox ---------------------------------------------------

    pub fn set_sandbox_fixture(&mut self, fixture: SandboxFixture) {
        self.sandbox.options.fixture = fixture;
        let revision = self.revision();
        if let Some(sandbox) = self.sandbox.sandbox.as_mut() {
            sandbox.set_inputs(fixture.inputs());
            sandbox.reset();
            let digest = sandbox.digest();
            let snapshot = sandbox.snapshot();
            self.sandbox.source_revision = revision;
            self.sandbox.source_digest = Some(digest);
            self.sandbox.last_step = None;
            self.sandbox.last_snapshot = Some(snapshot);
            self.sandbox.error = None;
        }
    }

    /// Replace sandbox options (validated by genome-lab before applying).
    pub fn configure_sandbox(&mut self, options: SandboxOptions) -> Result<(), String> {
        options
            .config()
            .validate()
            .map_err(|error| error.to_string())?;
        self.sandbox.options = options;
        self.sandbox.invalidate();
        Ok(())
    }

    /// Build/reset an isolated VM-only sandbox for the current draft source.
    pub fn sandbox_start(&mut self) -> Result<(), SandboxUiError> {
        let Some(id) = self.draft_id else {
            self.sandbox.error = Some("no draft loaded".to_string());
            return Err(SandboxUiError::NoDraft);
        };
        let Some(draft) = self.lab.draft(id).cloned() else {
            self.sandbox.error = Some("no draft loaded".to_string());
            return Err(SandboxUiError::NoDraft);
        };
        let config = self.sandbox.options.config();
        match Sandbox::from_source(draft.source(), config) {
            Ok(mut sandbox) => {
                sandbox.set_inputs(self.sandbox.options.fixture.inputs());
                self.sandbox.source_revision = Some(draft.revision());
                self.sandbox.source_digest = Some(sandbox.digest());
                self.sandbox.last_step = None;
                self.sandbox.last_snapshot = Some(sandbox.snapshot());
                self.sandbox.error = None;
                self.sandbox.sandbox = Some(sandbox);
                Ok(())
            }
            Err(error) => {
                self.sandbox.sandbox = None;
                self.sandbox.source_revision = None;
                self.sandbox.source_digest = None;
                self.sandbox.last_step = None;
                self.sandbox.last_snapshot = None;
                self.sandbox.error = Some(error.to_string());
                Err(SandboxUiError::Sandbox(error))
            }
        }
    }

    fn ensure_current_sandbox(&mut self) -> Result<(), SandboxUiError> {
        let current_revision = self.revision();
        let stale =
            self.sandbox.sandbox.is_none() || self.sandbox.source_revision != current_revision;
        if stale { self.sandbox_start() } else { Ok(()) }
    }

    pub fn sandbox_reset(&mut self) -> Result<(), String> {
        let Some(sandbox) = self.sandbox.sandbox.as_mut() else {
            return Err("sandbox not started".to_string());
        };
        sandbox.reset();
        self.sandbox.last_step = None;
        self.sandbox.last_snapshot = Some(sandbox.snapshot());
        self.sandbox.error = None;
        Ok(())
    }

    pub fn sandbox_step(&mut self) -> Result<SandboxStep, SandboxUiError> {
        self.ensure_current_sandbox()?;
        let Some(sandbox) = self.sandbox.sandbox.as_mut() else {
            return Err(SandboxUiError::NoDraft);
        };
        match sandbox.step_instruction() {
            Ok(step) => {
                self.sandbox.last_step = Some(step.clone());
                self.sandbox.last_snapshot = Some(sandbox.snapshot());
                self.sandbox.error = None;
                Ok(step)
            }
            Err(error) => {
                self.sandbox.last_snapshot = Some(sandbox.snapshot());
                self.sandbox.error = Some(error.to_string());
                Err(SandboxUiError::Sandbox(error))
            }
        }
    }

    /// Run steps until the sandbox stops or `step_budget` steps were taken.
    pub fn sandbox_run(
        &mut self,
        step_budget: Option<u32>,
    ) -> Result<SandboxRunReport, SandboxUiError> {
        self.ensure_current_sandbox()?;
        let limit = step_budget;
        let mut executed = 0u32;
        loop {
            if self
                .sandbox
                .sandbox
                .as_ref()
                .is_some_and(Sandbox::is_stopped)
            {
                break;
            }
            if let Some(limit) = limit
                && executed >= limit
            {
                break;
            }
            self.sandbox_step()?;
            executed = executed.saturating_add(1);
        }
        let Some(sandbox) = self.sandbox.sandbox.as_ref() else {
            return Err(SandboxUiError::NoDraft);
        };
        let snapshot = sandbox.snapshot();
        let report = SandboxRunReport {
            steps_executed: executed,
            stop_reason: snapshot.stop_reason,
            faults: snapshot.state.faults,
            fuel_raw: snapshot.fuel_raw,
            trace_len: snapshot.trace.len(),
            trace_dropped: snapshot.trace_dropped,
        };
        self.sandbox.last_snapshot = Some(snapshot);
        Ok(report)
    }

    /// True when the stored sandbox result belongs to the current draft revision.
    pub fn sandbox_is_current(&self) -> bool {
        self.sandbox.sandbox.is_some()
            && self.sandbox.source_revision == self.revision()
            && !self.is_dirty()
    }

    /// Runtime faults observed in sandbox trace events (never fabricated).
    pub fn sandbox_faults(&self) -> Vec<SandboxFaultView> {
        let Some(snapshot) = self.sandbox.last_snapshot.as_ref() else {
            return Vec::new();
        };
        snapshot
            .trace
            .iter()
            .filter(|event| event.fault)
            .map(trace_event_to_fault)
            .collect()
    }

    /// Breakpoints are reserved in genome-lab's sandbox runner; expose an
    /// explicit `Unavailable` marker instead of guessing behavior.
    pub fn sandbox_breakpoints_unavailable() -> Unavailable {
        Unavailable::new(
            "genome-lab sandbox steps instructions and ignores breakpoints; Breakpoint stop reason is reserved",
        )
    }

    // -- safe apply workflow ----------------------------------------------

    pub fn apply_open(&mut self, context: ApplyWorldContext) -> Result<(), ApplyBlock> {
        self.apply.open = true;
        self.apply.context = Some(context.clone());
        self.apply.reset_flow();
        self.refresh_apply_preview(&context)
    }

    pub fn apply_close(&mut self) {
        self.apply.reset_all();
    }

    pub fn apply_set_target(&mut self, target: ApplyTargetChoice) -> Result<(), ApplyBlock> {
        if self.apply.target == target {
            return Ok(());
        }
        self.apply.target = target;
        if self.apply.open
            && let Some(context) = self.apply.context.clone()
        {
            self.apply.reset_flow();
            return self.refresh_apply_preview(&context);
        }
        Ok(())
    }

    pub fn apply_set_selection_origin(
        &mut self,
        origin: SelectionOriginV1,
    ) -> Result<(), ApplyBlock> {
        if !matches!(
            origin,
            SelectionOriginV1::UserDirected | SelectionOriginV1::Mixed
        ) {
            self.apply.error = Some(ApplyBlock::InvalidOrigin);
            return Err(ApplyBlock::InvalidOrigin);
        }
        if self.apply.selection_origin == origin {
            return Ok(());
        }
        self.apply.selection_origin = origin;
        if self.apply.open
            && let Some(context) = self.apply.context.clone()
        {
            self.apply.reset_flow();
            return self.refresh_apply_preview(&context);
        }
        Ok(())
    }

    /// Recompute review snapshot/preview from the stored world context.
    pub fn apply_refresh(&mut self) -> Result<(), ApplyBlock> {
        let Some(context) = self.apply.context.clone() else {
            self.apply.review_block = Some(ApplyBlock::NoWorldContext);
            return Err(ApplyBlock::NoWorldContext);
        };
        self.apply.reset_flow();
        self.refresh_apply_preview(&context)
    }

    fn refresh_apply_preview(&mut self, context: &ApplyWorldContext) -> Result<(), ApplyBlock> {
        self.apply.preview = None;
        self.apply.review_diff = None;
        self.apply.review_block = None;
        self.apply.error = None;
        self.apply.status_note_key = None;

        let Some(id) = self.draft_id else {
            self.apply.review_block = Some(ApplyBlock::NoDraft);
            return Err(ApplyBlock::NoDraft);
        };
        let Some(draft) = self.lab.draft(id).cloned() else {
            self.apply.review_block = Some(ApplyBlock::NoDraft);
            return Err(ApplyBlock::NoDraft);
        };
        let gate = match self.lab.apply_gate_current(id) {
            Ok(gate) => gate,
            Err(error) => {
                let detail = error.to_string();
                self.apply.review_block = Some(ApplyBlock::Protocol(detail.clone()));
                return Err(ApplyBlock::Protocol(detail));
            }
        };
        let digest = match gate {
            ApplyGate::Available { digest, .. } => digest,
            ApplyGate::Unavailable { state, .. } => {
                let block = match state {
                    DraftState::Editing => ApplyBlock::DraftNotValidated,
                    DraftState::Invalid => ApplyBlock::DraftInvalid,
                    DraftState::Valid => ApplyBlock::DraftNotValidated,
                };
                self.apply.review_block = Some(block.clone());
                return Err(block);
            }
        };
        let compiled = match compile_draft_source(draft.source()) {
            Ok(compiled) => compiled,
            Err(error) => {
                let detail = error.to_string();
                self.apply.review_block = Some(ApplyBlock::Protocol(detail.clone()));
                return Err(ApplyBlock::Protocol(detail));
            }
        };
        if compiled.digest != digest {
            let block = ApplyBlock::Protocol("validation digest mismatch".to_string());
            self.apply.review_block = Some(block.clone());
            return Err(block);
        }
        if let Some(base) = &self.base {
            self.apply.review_diff = compare_bytes(&base.bytes, &compiled.bytes).ok();
        }

        let preconditions = PreconditionsV1 {
            world_id: context.world_id,
            branch_id: context.branch_id,
            world_epoch: context.world_epoch,
            expected_tick: context.expected_tick,
            expected_revision: context.expected_revision,
            expected_state_hash: context.expected_state_hash,
        };
        if !matches!(
            self.apply.selection_origin,
            SelectionOriginV1::UserDirected | SelectionOriginV1::Mixed
        ) {
            self.apply.error = Some(ApplyBlock::InvalidOrigin);
            return Err(ApplyBlock::InvalidOrigin);
        }
        let genome_v1 = GenomeV1::new(compiled.isa_version, compiled.bytes.clone());
        let intervention = match self.apply.target {
            ApplyTargetChoice::ReplaceSelectedCell => {
                let Some(selected) = context.selected_cell.as_ref() else {
                    self.apply.review_block = Some(ApplyBlock::NoSelectedCell);
                    return Err(ApplyBlock::NoSelectedCell);
                };
                InterventionKindV1::ReplaceGenomeResetVm(ReplaceGenomeResetVmProposalV1 {
                    cell_id: selected.cell_id,
                    expected_current_genome: selected.genome.clone(),
                    replacement_genome: genome_v1,
                    selection_origin: self.apply.selection_origin,
                })
            }
            ApplyTargetChoice::InjectFounder => {
                let params = self.apply.inject_params;
                InterventionKindV1::InjectGenome(InjectGenomeProposalV1 {
                    genome: genome_v1,
                    placement: SpawnPlacementV1 {
                        x_q16_16: params.x_q16_16,
                        y_q16_16: params.y_q16_16,
                        orientation_q16_16: params.orientation_q16_16,
                    },
                    initial_matter_raw: params.initial_matter_raw,
                    initial_energy_raw: params.initial_energy_raw,
                    selection_origin: self.apply.selection_origin,
                })
            }
        };
        if let Err(error) = intervention.validate() {
            let detail = error.to_string();
            self.apply.error = Some(ApplyBlock::Protocol(detail.clone()));
            return Err(ApplyBlock::Protocol(detail));
        }
        let idempotency_text = format!(
            "vitagene-desktop/genome-lab/{}/r{}/{}",
            draft.id(),
            draft.revision().raw(),
            short_hex_bytes(&digest, 8)
        );
        let idempotency_key = match IdempotencyKey::new(idempotency_text) {
            Ok(key) => key,
            Err(error) => {
                let detail = error.to_string();
                self.apply.error = Some(ApplyBlock::Protocol(detail.clone()));
                return Err(ApplyBlock::Protocol(detail));
            }
        };
        let propose = ProposeInterventionV1 {
            preconditions: preconditions.clone(),
            idempotency_key: idempotency_key.clone(),
            intervention: intervention.clone(),
        };
        if let Err(error) = propose.validate() {
            let detail = error.to_string();
            self.apply.error = Some(ApplyBlock::Protocol(detail.clone()));
            return Err(ApplyBlock::Protocol(detail));
        }
        let content_hash =
            match compute_proposal_content_hash(&preconditions, &idempotency_key, &intervention) {
                Ok(hash) => hash,
                Err(error) => {
                    let detail = error.to_string();
                    self.apply.error = Some(ApplyBlock::Protocol(detail.clone()));
                    return Err(ApplyBlock::Protocol(detail));
                }
            };
        let preview = ApplyPreview {
            draft_id: draft.id(),
            revision: draft.revision(),
            digest,
            target: self.apply.target,
            selection_origin: self.apply.selection_origin,
            preconditions,
            idempotency_key,
            intervention,
            propose,
            content_hash,
        };
        self.apply.preview = Some(preview);
        self.apply.status_note_key = Some("lab.apply.review_ready");
        Ok(())
    }

    /// Prepare the protocol v2 `ProposeIntervention` request. No host receipt
    /// is fabricated; the current SimBridge has no v2 transport.
    pub fn apply_prepare_propose(&mut self) -> Result<ProposeInterventionV1, ApplyBlock> {
        let preview = self
            .apply
            .preview
            .as_ref()
            .ok_or_else(|| {
                self.apply
                    .review_block
                    .clone()
                    .unwrap_or(ApplyBlock::DraftNotValidated)
            })?
            .clone();
        self.verify_preview_is_current(&preview)?;
        self.apply.propose_attempted = true;
        Ok(preview.propose)
    }

    /// UI attempt to send `ProposeIntervention`: records the honest
    /// `TransportUnavailable` state instead of faking a proposal receipt.
    pub fn apply_propose_unavailable(&mut self) -> ApplyBlock {
        self.apply.propose_attempted = true;
        self.apply.error = Some(ApplyBlock::TransportUnavailable);
        self.apply.status_note_key = Some("lab.apply.propose_unavailable");
        ApplyBlock::TransportUnavailable
    }

    fn verify_preview_is_current(&self, preview: &ApplyPreview) -> Result<(), ApplyBlock> {
        let Some(draft) = self.draft() else {
            return Err(ApplyBlock::NoDraft);
        };
        if draft.id() != preview.draft_id || draft.revision() != preview.revision {
            return Err(ApplyBlock::ContentMismatch);
        }
        let gate = self
            .lab
            .apply_gate_current(draft.id())
            .map_err(|error| ApplyBlock::Protocol(error.to_string()))?;
        match gate {
            ApplyGate::Available { digest, .. } if digest == preview.digest => Ok(()),
            _ => Err(ApplyBlock::ContentMismatch),
        }
    }

    /// Accept a host `ProposalReceipt` (VIT-65 transport seam). Verifies the
    /// binding to the locally reviewed preconditions/idempotency/intervention
    /// and content hash.
    pub fn apply_receive_proposal(&mut self, receipt: ProposalReceiptV1) -> Result<(), ApplyBlock> {
        let preview = self
            .apply
            .preview
            .as_ref()
            .ok_or(ApplyBlock::NotProposed)?
            .clone();
        self.verify_preview_is_current(&preview)?;
        let proposal = receipt.proposal;
        if let Err(error) = proposal.validate() {
            return self.block_apply(ApplyBlock::Protocol(error.to_string()));
        }
        if proposal.preconditions != preview.preconditions
            || proposal.idempotency_key != preview.idempotency_key
            || proposal.intervention != preview.intervention
            || proposal.content_hash != preview.content_hash
        {
            return self.block_apply(ApplyBlock::ContentMismatch);
        }
        self.apply.proposal = Some(proposal);
        self.apply.proposal_expires_at_tick = None;
        self.apply.error = None;
        self.apply.status_note_key = Some("lab.apply.proposal_verified");
        Ok(())
    }

    /// Attach host-side proposal expiry metadata after `get_proposal`.
    pub fn apply_set_proposal_expiry(
        &mut self,
        proposal_id: vitagene_protocol::sim_v2::ProposalId,
        expires_at_tick: u64,
    ) {
        if self
            .apply
            .proposal
            .as_ref()
            .is_some_and(|proposal| proposal.proposal_id == proposal_id)
        {
            self.apply.proposal_expires_at_tick = Some(expires_at_tick);
        }
    }

    pub fn apply_propose_failed(&mut self, block: ApplyBlock) {
        self.apply.propose_attempted = true;
        self.apply.error = Some(block);
        self.apply.status_note_key = Some("lab.apply.propose_failed");
    }

    pub fn apply_approve_failed(&mut self, block: ApplyBlock) {
        self.apply.approve_request = None;
        self.apply.error = Some(block);
        self.apply.status_note_key = Some("lab.apply.approve_failed");
    }

    /// Prepare the trusted-UI `ApproveProposal` request bound to the host
    /// proposal id/content hash. No host approval is fabricated.
    pub fn apply_prepare_approval(
        &mut self,
        requested_expires_at_tick: Option<u64>,
        now_tick: u64,
    ) -> Result<ApproveProposalV1, ApplyBlock> {
        let Some(preview) = self.apply.preview.clone() else {
            return self.block_apply(ApplyBlock::NotProposed);
        };
        self.verify_preview_is_current(&preview)?;
        let Some(proposal) = self.apply.proposal.as_ref() else {
            return self.block_apply(ApplyBlock::NotProposed);
        };
        if proposal.content_hash != preview.content_hash {
            return self.block_apply(ApplyBlock::ContentMismatch);
        }
        if let Some(expires) = requested_expires_at_tick
            && expires <= now_tick
        {
            return self.block_apply(ApplyBlock::InvalidExpiry);
        }
        let approver = match ActorId::new(TRUSTED_UI_ACTOR) {
            Ok(actor) => actor,
            Err(error) => return self.block_apply(ApplyBlock::Protocol(error.to_string())),
        };
        let request = ApproveProposalV1 {
            proposal_id: proposal.proposal_id,
            content_hash: proposal.content_hash,
            approver,
            requested_expires_at_tick,
        };
        if let Err(error) = request.validate() {
            return self.block_apply(ApplyBlock::Protocol(error.to_string()));
        }
        self.apply.approve_request = Some(request.clone());
        self.apply.error = None;
        self.apply.status_note_key = Some("lab.apply.approval_unavailable");
        Ok(request)
    }

    /// Accept a host-issued `ApprovalV1` (VIT-65 transport seam).
    pub fn apply_receive_approval(&mut self, approval: ApprovalV1) -> Result<(), ApplyBlock> {
        let Some(preview) = self.apply.preview.clone() else {
            return self.block_apply(ApplyBlock::NotProposed);
        };
        self.verify_preview_is_current(&preview)?;
        let Some(proposal) = self.apply.proposal.as_ref() else {
            return self.block_apply(ApplyBlock::NotProposed);
        };
        if let Err(error) = approval.validate() {
            return self.block_apply(ApplyBlock::Protocol(error.to_string()));
        }
        if approval.proposal_id != proposal.proposal_id
            || approval.content_hash != proposal.content_hash
        {
            return self.block_apply(ApplyBlock::ContentMismatch);
        }
        if let Some(request) = self.apply.approve_request.as_ref()
            && approval.approver != request.approver
        {
            return self.block_apply(ApplyBlock::ApprovalMismatch);
        }
        self.apply.approval = Some(approval);
        self.apply.approval_consumed = false;
        self.apply.error = None;
        self.apply.status_note_key = Some("lab.apply.approval_received");
        Ok(())
    }

    /// Build the `ExecuteIntervention` request when approval is valid, unexpired
    /// and unused. Does not mark the approval consumed by itself.
    pub fn apply_prepare_execute(
        &mut self,
        current_tick: u64,
    ) -> Result<InterventionExecuteV1, ApplyBlock> {
        let Some(preview) = self.apply.preview.clone() else {
            return self.block_apply(ApplyBlock::NotProposed);
        };
        self.verify_preview_is_current(&preview)?;
        if self.apply.proposal.is_none() {
            return self.block_apply(ApplyBlock::NotProposed);
        }
        if self.apply.approval_consumed {
            return self.block_apply(ApplyBlock::ApprovalAlreadyUsed);
        }
        if let Some(expires) = self.apply.proposal_expires_at_tick
            && current_tick >= expires
        {
            return self.block_apply(ApplyBlock::InvalidExpiry);
        }
        let Some(proposal) = self.apply.proposal.as_ref() else {
            return self.block_apply(ApplyBlock::NotProposed);
        };
        let proposal_id = proposal.proposal_id;
        let Some(approval) = self.apply.approval.as_ref() else {
            return self.block_apply(ApplyBlock::NotApproved);
        };
        if approval.is_expired_at(current_tick) {
            return self.block_apply(ApplyBlock::ApprovalExpired);
        }
        if approval.proposal_id != proposal_id || approval.content_hash != preview.content_hash {
            return self.block_apply(ApplyBlock::ContentMismatch);
        }
        let request = InterventionExecuteV1 {
            proposal_id,
            content_hash: preview.content_hash,
            approval: ApprovalReferenceV1 {
                approval_id: approval.approval_id,
                proposal_id: approval.proposal_id,
                content_hash: approval.content_hash,
            },
            idempotency_key: preview.idempotency_key.clone(),
            expected: preview.preconditions.clone(),
        };
        if let Err(error) = request.validate() {
            return self.block_apply(ApplyBlock::Protocol(error.to_string()));
        }
        Ok(request)
    }

    /// Dispatch `ExecuteIntervention` through the transport seam. With
    /// `transport_available = false` this records an explicit
    /// `TransportUnavailable` error and never consumes approval or fakes apply.
    pub fn apply_execute_via_transport(
        &mut self,
        current_tick: u64,
        transport_available: bool,
    ) -> Result<(), ApplyBlock> {
        let request = self.apply_prepare_execute(current_tick)?;
        if !transport_available {
            self.apply.error = Some(ApplyBlock::TransportUnavailable);
            self.apply.status_note_key = Some("lab.apply.execute_unavailable");
            return Err(ApplyBlock::TransportUnavailable);
        }
        self.apply.execute_request = Some(request);
        self.apply.approval_consumed = true;
        self.apply.error = None;
        self.apply.status_note_key = Some("lab.apply.execute_dispatched");
        Ok(())
    }

    /// Begin a real transport execute: builds the request and records it for
    /// correlation, but does not mark the approval consumed until the host
    /// replies `InterventionApplied` (a rejected/busy execute leaves the
    /// approval usable for retry).
    pub fn apply_begin_execute(
        &mut self,
        current_tick: u64,
    ) -> Result<InterventionExecuteV1, ApplyBlock> {
        let request = self.apply_prepare_execute(current_tick)?;
        self.apply.execute_request = Some(request.clone());
        self.apply.error = None;
        self.apply.status_note_key = Some("lab.apply.execute_dispatched");
        Ok(request)
    }

    /// Record a typed host/transport failure for execute without faking apply
    /// or consuming the approval (except single-use already-used).
    pub fn apply_execute_failed(&mut self, block: ApplyBlock) {
        if matches!(block, ApplyBlock::ApprovalAlreadyUsed) {
            self.apply.approval_consumed = true;
        }
        self.apply.error = Some(block);
        self.apply.status_note_key = Some("lab.apply.execute_failed");
    }

    /// Accept the host `InterventionApplied` ack (VIT-65 transport seam).
    pub fn apply_receive_applied(
        &mut self,
        applied: InterventionAppliedV1,
    ) -> Result<(), ApplyBlock> {
        let Some(proposal) = self.apply.proposal.as_ref() else {
            return self.block_apply(ApplyBlock::NotProposed);
        };
        let Some(approval) = self.apply.approval.as_ref() else {
            return self.block_apply(ApplyBlock::NotApproved);
        };
        if self.apply.execute_request.is_none() {
            return self.block_apply(ApplyBlock::NotDispatched);
        }
        if let Err(error) = applied.validate() {
            return self.block_apply(ApplyBlock::Protocol(error.to_string()));
        }
        if applied.proposal_id != proposal.proposal_id
            || applied.approval_id != approval.approval_id
            || applied.idempotency_key != proposal.idempotency_key
            || applied.selection_origin != proposal.intervention.selection_origin()
        {
            return self.block_apply(ApplyBlock::ContentMismatch);
        }
        let outcome_matches = matches!(
            (&proposal.intervention, &applied.outcome),
            (
                InterventionKindV1::InjectGenome(_),
                InterventionOutcomeV1::InjectedGenome { .. }
            ) | (
                InterventionKindV1::ReplaceGenomeResetVm(_),
                InterventionOutcomeV1::ReplacedGenomeResetVm { .. }
            )
        );
        if !outcome_matches {
            return self.block_apply(ApplyBlock::ContentMismatch);
        }
        if let Some(existing) = &self.apply.applied {
            if existing == &applied {
                self.apply.applied_replayed = true;
                self.apply.approval_consumed = true;
                self.apply.error = None;
                self.apply.status_note_key = Some("lab.apply.applied_replayed");
                return Ok(());
            }
            return self.block_apply(ApplyBlock::ContentMismatch);
        }
        self.apply.applied = Some(applied);
        self.apply.applied_replayed = false;
        self.apply.approval_consumed = true;
        self.apply.error = None;
        self.apply.status_note_key = Some("lab.apply.applied");
        Ok(())
    }

    fn block_apply<T>(&mut self, block: ApplyBlock) -> Result<T, ApplyBlock> {
        self.apply.error = Some(block.clone());
        Err(block)
    }
}

/// Split a validation report into deterministic UI rows.
pub fn build_validation_view(report: &ValidationReport) -> ValidationView {
    let errors = report
        .errors
        .iter()
        .map(diagnostic_from_issue)
        .collect::<Vec<_>>();
    let warnings = report
        .warnings
        .iter()
        .map(diagnostic_from_issue)
        .collect::<Vec<_>>();
    let stats = report.stats.map(|stats| {
        format!(
            "{} genes · {} instructions · {} constants · {} noncoding bytes",
            stats.gene_count, stats.instruction_count, stats.constant_count, stats.noncoding_bytes
        )
    });
    ValidationView {
        valid: report.is_valid(),
        digest: report.digest,
        stats,
        errors,
        warnings,
    }
}

fn diagnostic_from_issue(issue: &ValidationIssue) -> ValidationDiagnostic {
    let category = match issue.category {
        vitagene_genome_lab::ValidationCategory::Format => "Format",
        vitagene_genome_lab::ValidationCategory::Decode => "Decode",
        vitagene_genome_lab::ValidationCategory::Limits => "Limits",
        vitagene_genome_lab::ValidationCategory::Operands => "Operands",
        vitagene_genome_lab::ValidationCategory::Jumps => "Jumps",
        vitagene_genome_lab::ValidationCategory::Promoter => "Promoter",
        vitagene_genome_lab::ValidationCategory::Opcodes => "Opcodes",
        vitagene_genome_lab::ValidationCategory::Canonical => "Canonical",
    };
    let position = match &issue.kind {
        ValidationIssueKind::Assembly(error) => asm_error_line(error)
            .map(DiagnosticPosition::SourceLine)
            .unwrap_or(DiagnosticPosition::Unknown),
        ValidationIssueKind::Genome(_) => DiagnosticPosition::Genome,
        ValidationIssueKind::NonCanonicalEncoding { .. } => DiagnosticPosition::Genome,
        ValidationIssueKind::UnknownOpcode { gene, pc, .. }
        | ValidationIssueKind::InvalidJumpTarget { gene, pc, .. }
        | ValidationIssueKind::InvalidLoadMode { gene, pc, .. }
        | ValidationIssueKind::StoreNonZeroRb { gene, pc, .. }
        | ValidationIssueKind::ConstantIndexOutOfRange { gene, pc, .. }
        | ValidationIssueKind::GeneTargetOutOfRange { gene, pc, .. } => {
            DiagnosticPosition::Instruction {
                gene: *gene,
                pc: *pc,
            }
        }
        ValidationIssueKind::PromoterGeneTargetOutOfRange { gene, .. } => {
            DiagnosticPosition::Gene(*gene)
        }
    };
    ValidationDiagnostic {
        message: issue.message.clone(),
        category,
        position,
    }
}

fn asm_error_line(error: &vitagene_genome::AsmError) -> Option<usize> {
    use vitagene_genome::AsmError;
    match error {
        AsmError::Syntax { line, .. }
        | AsmError::UnknownMnemonic { line, .. }
        | AsmError::InvalidRegister { line, .. }
        | AsmError::InvalidLiteral { line, .. }
        | AsmError::UnknownChannel { line, .. }
        | AsmError::UndefinedLabel { line, .. }
        | AsmError::DuplicateLabel { line, .. }
        | AsmError::UnknownGene { line, .. }
        | AsmError::Limit { line, .. } => Some(*line),
        AsmError::Genome(_) => None,
    }
}

fn trace_event_to_fault(event: &TraceEvent) -> SandboxFaultView {
    SandboxFaultView {
        tick: event.tick,
        gene: event.gene,
        ip: event.ip,
        word: event.word,
        kind: event.fault_kind,
    }
}

fn short_hex_bytes(bytes: &[u8], count: usize) -> String {
    let mut out = String::with_capacity(count * 2);
    for byte in bytes.iter().take(count) {
        out.push_str(&format!("{byte:02X}"));
    }
    out
}

/// Deterministically map source lines to compiled instructions.
///
/// The canonical disassembler emits one instruction per source line, so the
/// mapping is 1:1 for loaded drafts. User edits that expand pseudo-instructions
/// or fail assembly leave extra lines unmapped instead of guessing.
pub fn analyze_source(source: &str, compiled: Option<&AssembledGenome>) -> Vec<EditorLine> {
    let mut lines = Vec::new();
    let lines_iter: Vec<&str> = source.split('\n').collect();
    let mut in_gene: Option<usize> = None;
    let mut gene_counter: usize = 0;
    let mut gene_pc: usize = 0;
    for (index, raw) in lines_iter.iter().enumerate() {
        let number = index + 1;
        let raw_trim = raw.trim();
        let kind = if raw_trim.starts_with(';') || raw_trim.starts_with("//") {
            EditorLineKind::Comment
        } else {
            classify_line(strip_comment(raw).trim(), in_gene.is_some())
        };
        let mut instruction = None;
        match kind {
            EditorLineKind::GeneHeader => {
                in_gene = Some(gene_counter);
                gene_counter += 1;
                gene_pc = 0;
            }
            EditorLineKind::End => {
                in_gene = None;
            }
            EditorLineKind::Instruction => {
                if let Some(gene) = in_gene
                    && let Some(compiled) = compiled
                    && let Some(gene_data) = compiled.genome.genes.get(gene)
                    && let Some(insn) = gene_data.instructions.get(gene_pc)
                {
                    instruction = Some(LineInstructionRef {
                        gene: gene as u16,
                        gene_name_index: gene as u16,
                        pc: gene_pc as u32,
                        word: insn.word(),
                        opcode: insn.opcode(),
                    });
                }
                if in_gene.is_some() {
                    gene_pc += 1;
                }
            }
            _ => {}
        }
        lines.push(EditorLine {
            number,
            text: (*raw).to_string(),
            kind,
            instruction,
        });
    }
    lines
}

fn strip_comment(line: &str) -> &str {
    let semi = line.find(';');
    let slash = line.find("//");
    match (semi, slash) {
        (Some(a), Some(b)) => &line[..a.min(b)],
        (Some(a), None) => &line[..a],
        (None, Some(b)) => &line[..b],
        (None, None) => line,
    }
}

fn classify_line(trimmed: &str, in_gene: bool) -> EditorLineKind {
    if trimmed.is_empty() {
        return EditorLineKind::Blank;
    }
    if trimmed.starts_with(';') || trimmed.starts_with("//") {
        return EditorLineKind::Comment;
    }
    let upper = trimmed.to_ascii_uppercase();
    if trimmed.ends_with(':') && !trimmed.contains(char::is_whitespace) {
        return EditorLineKind::Label;
    }
    if upper == "GENE" || upper.starts_with("GENE ") {
        return EditorLineKind::GeneHeader;
    }
    if upper == "END" {
        return EditorLineKind::End;
    }
    if upper.starts_with("CONST ") || upper.starts_with("NONCODING ") || upper == "CONST" {
        return EditorLineKind::Directive;
    }
    if in_gene {
        return EditorLineKind::Instruction;
    }
    if trimmed.starts_with('.') {
        EditorLineKind::Instruction
    } else {
        EditorLineKind::Other
    }
}

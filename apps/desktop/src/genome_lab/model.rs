#[allow(unused_imports)]
use super::*;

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
    Explorer,
    Compare,
    Sandbox,
    Apply,
}

impl GenomeLabTab {
    pub const ALL: [GenomeLabTab; 5] = [
        GenomeLabTab::Editor,
        GenomeLabTab::Explorer,
        GenomeLabTab::Compare,
        GenomeLabTab::Sandbox,
        GenomeLabTab::Apply,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            GenomeLabTab::Editor => "editor",
            GenomeLabTab::Explorer => "explorer",
            GenomeLabTab::Compare => "compare",
            GenomeLabTab::Sandbox => "sandbox",
            GenomeLabTab::Apply => "apply",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            GenomeLabTab::Editor => "lab.tab.editor",
            GenomeLabTab::Explorer => "lab.tab.explorer",
            GenomeLabTab::Compare => "lab.tab.compare",
            GenomeLabTab::Sandbox => "lab.tab.sandbox",
            GenomeLabTab::Apply => "lab.tab.apply",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tab| tab.id() == id)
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

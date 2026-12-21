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
use vitagene_genome_editor::EditorDocument;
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

mod apply;
mod editing;
mod files;
mod model;
mod sandbox;
mod state;
mod tabs;
mod templates;
mod validation_helpers;

/// Keep G-numbered templates in their original slots. Scenario variants have
/// names of their own and never serve as numeric founder indices in the host.
pub(crate) fn library_genomes() -> &'static [(&'static str, &'static str)] {
    static LIBRARY: std::sync::OnceLock<Vec<(&str, &str)>> = std::sync::OnceLock::new();
    LIBRARY.get_or_init(|| {
        let mut sources = vitagene_scheduler::host::REFERENCE_GENOMES.to_vec();
        for folder in ["genomes/defense/", "genomes/traits/", "genomes/navigation/"] {
            sources.extend(crate::assets::EMBEDDED_GENOMES.iter().filter_map(|asset| {
                let name = asset
                    .relative_path
                    .strip_prefix(folder)?
                    .strip_suffix(".asm")?;
                Some((name, asset.source))
            }));
        }
        sources
    })
}

pub(crate) fn library_label(index: usize, title: String) -> String {
    if index < vitagene_scheduler::host::REFERENCE_GENOMES.len() {
        format!("G{index} {title}")
    } else {
        title
    }
}

#[allow(unused_imports)]
use apply::*;
#[allow(unused_imports)]
use editing::*;
#[allow(unused_imports)]
pub(crate) use files::{
    ASM_EXTENSION, ExportedVgen, GenomeFileError, GenomeFileIo, ImportedVgen, MAX_ASM_FILE_BYTES,
    MAX_RECENT_FILES, MAX_VGEN_FILE_BYTES, StdFileIo, VGEN_EXTENSION, assemble_vgen_bytes,
    ensure_extension, file_name_lossy, import_vgen_file, push_recent_file, read_asm_file,
    require_extension, write_asm_file, write_vgen_file,
};
#[allow(unused_imports)]
pub(crate) use model::BaseGenome;
#[allow(unused_imports)]
pub(crate) use model::DiagnosticPosition;
#[allow(unused_imports)]
pub(crate) use model::DraftEditError;
#[allow(unused_imports)]
pub(crate) use model::EditorLine;
#[allow(unused_imports)]
pub(crate) use model::EditorLineKind;
#[allow(unused_imports)]
pub(crate) use model::GenomeLabTab;
#[allow(unused_imports)]
pub(crate) use model::LAB_INJECT_DEFAULT_ENERGY_RAW;
#[allow(unused_imports)]
pub(crate) use model::LAB_INJECT_DEFAULT_MATTER_RAW;
#[allow(unused_imports)]
pub(crate) use model::LAB_SANDBOX_TRACE_CAPACITY;
#[allow(unused_imports)]
pub(crate) use model::LineInstructionRef;
#[allow(unused_imports)]
pub(crate) use model::SandboxFaultView;
#[allow(unused_imports)]
pub(crate) use model::SandboxFixture;
#[allow(unused_imports)]
pub(crate) use model::SandboxOptions;
#[allow(unused_imports)]
pub(crate) use model::SandboxRunReport;
#[allow(unused_imports)]
pub(crate) use model::SandboxState;
#[allow(unused_imports)]
pub(crate) use model::SandboxUiError;
#[allow(unused_imports)]
pub(crate) use model::TRUSTED_UI_ACTOR;
#[allow(unused_imports)]
pub(crate) use model::ValidationDiagnostic;
#[allow(unused_imports)]
pub(crate) use model::ValidationView;
#[allow(unused_imports)]
use model::*;
#[allow(unused_imports)]
use sandbox::*;
#[allow(unused_imports)]
pub(crate) use state::ApplyBlock;
#[allow(unused_imports)]
pub(crate) use state::ApplyPreview;
#[allow(unused_imports)]
pub(crate) use state::ApplyState;
#[allow(unused_imports)]
pub(crate) use state::ApplyTargetChoice;
#[allow(unused_imports)]
pub(crate) use state::ApplyWorldContext;
#[allow(unused_imports)]
pub(crate) use state::ApprovalUiStatus;
#[allow(unused_imports)]
pub(crate) use state::CompareSource;
#[allow(unused_imports)]
pub(crate) use state::CompareState;
#[allow(unused_imports)]
pub(crate) use state::GenomeLabState;
#[allow(unused_imports)]
pub(crate) use state::InjectDraftParams;
#[allow(unused_imports)]
pub(crate) use state::ReferenceLibrary;
#[allow(unused_imports)]
pub(crate) use state::SelectedCellContext;
#[allow(unused_imports)]
use state::*;
#[allow(unused_imports)]
pub(crate) use tabs::{
    DocumentBaseline, DocumentOrigin, DocumentTabId, GenomeLabWorkspace, GenomeTab, LabGuardKind,
    LabGuardRequest, LabNotice, MAX_GENOME_TABS, WorkspaceError,
};
#[allow(unused_imports)]
pub(crate) use templates::{GenomeTemplateId, MINIMAL_TEMPLATE_ASM, PHOTOTROPH_TEMPLATE_ASM};
#[allow(unused_imports)]
pub(crate) use validation_helpers::analyze_source;
#[allow(unused_imports)]
pub(crate) use validation_helpers::build_validation_view;
#[allow(unused_imports)]
use validation_helpers::*;

//! Genome Lab UI tests (VIT-70): local draft editor FSM, validation
//! separation, inferred compare, VM-only sandbox determinism/limits and the
//! safe apply protocol-v2 state machine (including honest transport gaps).

use super::*;

use gpui::{Keystroke, Modifiers, TestApp};
use vitagene_genevm::FaultKind;
use vitagene_genome::{Instruction, Opcode, Q16_ONE};
use vitagene_genome_lab::{DraftRevision, DraftState, SandboxError, SandboxStopReason};
use vitagene_protocol::sim_v2::{
    ApprovalId, ApprovalV1, ExternalConservationDeltaV1, InterventionAppliedV1,
    InterventionOutcomeV1, ProposalId, ProposalReceiptV1, ProposeInterventionV1, ProvenanceKindV1,
    SelectionOriginV1, SpawnPlacementV1,
};
use vitagene_protocol::{BranchId, CheckpointId, Digest, GenomeV1, WorldId};

use crate::genome_lab::{
    ApplyBlock, ApplyPreview, ApplyTargetChoice, ApplyWorldContext, ApprovalUiStatus,
    CompareSource, DraftEditError, GenomeLabState, GenomeLabTab, InjectDraftParams, SandboxFixture,
    SandboxOptions, SandboxUiError, SelectedCellContext, TRUSTED_UI_ACTOR,
};
use crate::i18n::{Language, catalog_parity_report, tr};

const VALID_ASM: &str = "GENE Main\n    SENSE NUTRIENTS -> R0\n    THRUST R0\n    HALT\nEND\n";
const MODIFIED_ASM: &str = "GENE Main\n    SENSE NUTRIENTS -> R0\n    ROTATE R0\n    HALT\nEND\n";
const EXTRA_GENE_ASM: &str = "GENE Main\n    SENSE NUTRIENTS -> R0\n    ROTATE R0\n    HALT\nEND\n\nGENE Extra\n    HALT\nEND\n";

fn assembled(asm: &str) -> vitagene_genome_lab::AssembledGenome {
    vitagene_genome_lab::assemble(asm).expect("test assembly must compile")
}

fn genome_ref(asm: &str) -> (vitagene_protocol::sim::GenomeRefV1, Vec<u8>) {
    let assembled = assembled(asm);
    (
        vitagene_protocol::sim::GenomeRefV1::new(
            assembled.isa_version,
            Digest::from_bytes(assembled.digest),
        ),
        assembled.bytes,
    )
}

fn loaded_state(asm: &str) -> GenomeLabState {
    let mut state = GenomeLabState::new();
    let (reference, bytes) = genome_ref(asm);
    state
        .load_genome(Some(reference), &bytes)
        .expect("load succeeds")
        .expect("new draft");
    state
}

fn apply_context(
    cell_id: u64,
    genome: vitagene_protocol::sim::GenomeRefV1,
    tick: u64,
) -> ApplyWorldContext {
    ApplyWorldContext {
        world_id: WorldId::from_bytes([0x11; 16]),
        branch_id: BranchId::from_bytes([0x22; 16]),
        world_epoch: 7,
        expected_tick: tick,
        expected_revision: tick.saturating_add(10),
        expected_state_hash: Some(Digest::from_bytes([0x33; 32])),
        current_tick: tick,
        selected_cell: Some(SelectedCellContext { cell_id, genome }),
    }
}

#[test]
fn reference_library_roundtrips_and_preserves_unsaved_drafts() {
    let mut library = crate::genome_lab::ReferenceLibrary::default();
    let mut state = GenomeLabState::new();
    state.set_edit_buffer("local draft");
    let entries = vitagene_scheduler::host::REFERENCE_GENOMES;
    for (index, (name, source)) in entries.iter().enumerate() {
        library.switch(&mut state, Some(index));
        assert_eq!(
            library.active(),
            Some(index),
            "{name}: {:?}",
            state.last_error()
        );
        assert_eq!(
            state.base().unwrap().bytes,
            vitagene_genome::assemble(source).unwrap().encode().unwrap()
        );
        state.set_edit_buffer(format!("edited {name}"));
    }
    library.switch(&mut state, None);
    assert_eq!(state.edit_buffer(), "local draft");
    library.switch(&mut state, Some(3));
    assert_eq!(state.edit_buffer(), "edited g3_sunseed");
}

#[test]
fn workshop_traits_open_from_the_library_and_match_both_inspector_languages() {
    let entries = crate::genome_lab::library_genomes();
    assert!(entries.starts_with(vitagene_scheduler::host::REFERENCE_GENOMES));
    let mut library = crate::genome_lab::ReferenceLibrary::default();
    let mut state = GenomeLabState::new();
    for (name, ru, en) in [
        ("night_keeper", "Ночник", "Night Keeper"),
        ("night_blind", "Слепец", "Night Blind"),
        ("resting_fin", "Тихий плавник", "Resting Fin"),
        ("restless_fin", "Непоседа", "Restless Fin"),
        ("patcher", "Латальщик", "Patcher"),
        ("brittle", "Хрупкий", "Brittle"),
    ] {
        let index = entries.iter().position(|&(key, _)| key == name).unwrap();
        let (reference, bytes) = genome_ref(entries[index].1);
        library.switch(&mut state, Some(index));
        assert_eq!(library.active(), Some(index));
        assert_eq!(state.base().unwrap().bytes, bytes);
        for (language, expected) in [(Language::Ru, ru), (Language::En, en)] {
            let text = tr(language, &format!("lab.library.{name}"));
            assert_eq!(crate::genome_lab::library_label(index, text), expected);
            assert_eq!(
                crate::DesktopRuntime::inspector_reference_name(language, &reference).as_deref(),
                Some(expected)
            );
        }
    }
}

#[test]
fn draft_load_edit_mapping_conflict_rollback_and_invalidation() {
    let mut state = GenomeLabState::new();
    let (reference, bytes) = genome_ref(VALID_ASM);
    let draft_id = state
        .load_genome(Some(reference.clone()), &bytes)
        .unwrap()
        .expect("new draft");
    assert_eq!(draft_id.raw(), 1);
    assert_eq!(state.revision().unwrap().raw(), 1);
    assert_eq!(state.draft_state(), Some(DraftState::Editing));
    assert!(!state.is_dirty());
    assert_eq!(state.committed_source(), state.edit_buffer());
    assert_eq!(state.validation_view(), None);

    // Line ↔ instruction mapping is deterministic for canonical disassembly.
    let lines = state.line_map().to_vec();
    assert_eq!(lines.len(), state.committed_source().split('\n').count());
    let sense_line = state
        .line_for_instruction(0, 0)
        .expect("instruction pc 0 mapped");
    let mapped = lines[sense_line - 1]
        .instruction
        .expect("mapped instruction");
    assert_eq!(mapped.gene, 0);
    assert_eq!(mapped.pc, 0);
    assert_eq!(
        mapped.word,
        assembled(VALID_ASM).genome.genes[0].instructions[0].word()
    );
    assert_eq!(mapped.opcode, Some(Opcode::Sense));
    let halt_line = state.line_for_instruction(0, 2).expect("pc 2 mapped");
    assert_eq!(
        lines[halt_line - 1].instruction.unwrap().opcode,
        Some(Opcode::Halt)
    );

    // Validation -> Valid + apply gate available.
    let validation = state.validate().unwrap();
    assert!(validation.is_valid());
    assert_eq!(validation.revision, state.revision().unwrap());
    assert_eq!(state.draft_state(), Some(DraftState::Valid));
    let view = state.validation_view().unwrap();
    assert!(view.valid && view.errors.is_empty() && view.warnings.is_empty());
    assert!(state.apply_gate().unwrap().unwrap().is_available());

    // Commit a new revision from the edit buffer; old validation is invalidated.
    state.set_edit_buffer(MODIFIED_ASM);
    let rev1 = DraftRevision::from_raw(1).unwrap();
    let rev2 = state.commit_buffer(rev1).unwrap();
    assert_eq!(rev2.raw(), 2);
    assert_eq!(state.draft_state(), Some(DraftState::Editing));
    assert!(state.validation().is_none());
    assert!(!state.apply_gate().unwrap().unwrap().is_available());
    let rotate_line = state.line_for_instruction(0, 1).unwrap();
    assert_eq!(
        state.line_map()[rotate_line - 1]
            .instruction
            .unwrap()
            .opcode,
        Some(Opcode::Rotate)
    );

    // Stale revision edit is rejected and the uncommitted buffer rolls back.
    state.text_insert(';');
    assert!(state.is_dirty());
    let stale = state.commit_buffer(rev1).unwrap_err();
    assert_eq!(
        stale,
        DraftEditError::StaleRevision {
            expected: rev1,
            current: rev2
        }
    );
    assert!(state.last_dirty_edit());
    assert!(!state.is_dirty());
    assert_eq!(state.edit_buffer(), MODIFIED_ASM);
    assert_eq!(state.revision().unwrap(), rev2);
    assert!(state.last_error().unwrap().contains("stale"));
    assert_eq!(tr(Language::En, stale.label_key()), "Stale draft revision.");
    assert!(stale.detail().contains("expected 1 current 2"));

    // Text buffer editing primitives.
    state.text_insert('X');
    assert!(state.edit_buffer().ends_with('X'));
    state.text_backspace();
    assert_eq!(state.edit_buffer(), MODIFIED_ASM);
    let original = state.edit_buffer().to_string();
    state.cursor_home();
    let last_line_start = original.rfind('\n').map(|index| index + 1).unwrap_or(0);
    assert_eq!(state.cursor(), last_line_start);
    state.cursor_end();
    assert_eq!(state.cursor(), original.chars().count());
    state.cursor_left();
    state.cursor_right();
    state.cursor_vertical(1);
    state.cursor_vertical(-1);
    state.revert_edit_buffer();
    assert_eq!(state.edit_buffer(), MODIFIED_ASM);

    // Line patch with optimistic revision guard.
    let rev2 = state.revision().unwrap();
    state.patch_line(rev1, 1, "GENE Main").unwrap_err();
    let invalid_line = state.patch_line(rev2, 99, "GENE Main").unwrap_err();
    assert!(matches!(
        invalid_line,
        DraftEditError::InvalidLine { line: 99, .. }
    ));
    let thrust_line = state
        .line_map()
        .iter()
        .find(|line| line.text.trim().starts_with("ROTATE"))
        .map(|line| line.number)
        .unwrap();
    let rev3 = state
        .patch_line(rev2, thrust_line, "    THRUST R0")
        .unwrap();
    assert_eq!(rev3.raw(), 3);
    assert_eq!(state.committed_source(), VALID_ASM);
    assert_eq!(state.draft_state(), Some(DraftState::Editing));

    // Raw-word patch checks expected_revision and expected_word.
    let current_rev = state.revision().unwrap();
    let current_word = state.compiled().unwrap().genome.genes[0].instructions[1].word();
    let halted_word = Instruction::encode(Opcode::Halt, 0, 0, 0, 0).word();
    let stale_word = state
        .patch_word(current_rev, 0, 1, current_word ^ 1, halted_word)
        .unwrap_err();
    assert!(matches!(stale_word, DraftEditError::StaleWord { .. }));
    assert_eq!(state.revision().unwrap(), current_rev);
    let unknown = state
        .patch_word(current_rev, 9, 0, 0, halted_word)
        .unwrap_err();
    assert!(matches!(unknown, DraftEditError::UnknownInstruction { .. }));
    let rev4 = state
        .patch_word(current_rev, 0, 1, current_word, halted_word)
        .unwrap();
    assert_eq!(rev4.raw(), 4);
    assert_eq!(
        state.compiled().unwrap().genome.genes[0].instructions[1].opcode(),
        Some(Opcode::Halt)
    );
    let stale_patch = state
        .patch_word(current_rev, 0, 1, halted_word, current_word)
        .unwrap_err();
    assert!(matches!(stale_patch, DraftEditError::StaleRevision { .. }));
    assert_eq!(state.revision().unwrap(), rev4);

    // Invalid assembly validation is structural and blocks apply.
    let rev4 = state.revision().unwrap();
    state.set_edit_buffer("GENE Broken\n    NOT_A_MNEMONIC R0\nEND\n");
    state.commit_buffer(rev4).unwrap();
    let invalid = state.validate().unwrap();
    assert!(!invalid.is_valid());
    assert_eq!(state.draft_state(), Some(DraftState::Invalid));
    let view = state.validation_view().unwrap();
    assert!(!view.valid);
    assert_eq!(view.errors.len(), 1);
    assert!(view.errors[0].position_label().contains("line 2"));
    assert!(!state.apply_gate().unwrap().unwrap().is_available());
    assert!(matches!(
        state.apply_open(apply_context(7, reference.clone(), 3)),
        Err(ApplyBlock::DraftInvalid)
    ));
    assert!(state.apply_state().open);
    assert_eq!(
        state.apply_state().review_block,
        Some(ApplyBlock::DraftInvalid)
    );
    state.apply_close();

    // Re-loading the same genome keeps the draft; a new genome resets it.
    let before_reload = state.revision().unwrap();
    let (ref2, bytes2) = genome_ref(VALID_ASM);
    assert!(state.load_genome(Some(ref2), &bytes2).unwrap().is_none());
    assert_eq!(state.revision().unwrap(), before_reload);
    let (ref3, bytes3) = genome_ref(MODIFIED_ASM);
    let new_id = state
        .load_genome(Some(ref3), &bytes3)
        .unwrap()
        .expect("new draft for different genome");
    assert_eq!(new_id.raw(), 1);
    assert_eq!(state.draft_state(), Some(DraftState::Editing));

    // Malformed VGEN bytes never replace the loaded draft.
    assert!(state.load_genome(None, b"VGEN").is_err());
    assert_eq!(state.revision().unwrap().raw(), 1);
}

#[test]
fn validation_separates_structural_errors_and_sandbox_runtime_faults() {
    let mut state = loaded_state(VALID_ASM);
    state.validate().unwrap();

    // Unknown opcode is a non-fatal validation warning at G0:PC0.
    let raw_src = "GENE Raw\n    .word 0xFFFFFFFF\n    HALT\nEND\n";
    let rev = state.revision().unwrap();
    state.set_edit_buffer(raw_src);
    state.commit_buffer(rev).unwrap();
    let report = state.validate().unwrap();
    assert!(report.is_valid());
    let view = state.validation_view().unwrap();
    assert!(view.valid);
    assert!(view.errors.is_empty());
    assert_eq!(view.warnings.len(), 1);
    assert_eq!(view.warnings[0].category, "Opcodes");
    assert_eq!(view.warnings[0].position_label(), "G0:PC0");
    assert!(view.warnings[0].message.contains("unknown opcode"));
    // Validation never fabricates runtime faults.
    assert!(state.sandbox_faults().is_empty());

    // Sandbox produces the real FaultKind::UnknownOpcode separately.
    let step = state.sandbox_step().unwrap();
    assert!(step.outcome.fault);
    assert_eq!(step.stop_reason, None);
    let faults = state.sandbox_faults();
    assert_eq!(faults.len(), 1);
    assert_eq!(faults[0].kind, Some(FaultKind::UnknownOpcode));
    assert_eq!(faults[0].gene, 0);
    assert_eq!(faults[0].ip, 0);
    assert_eq!(faults[0].word, 0xFFFF_FFFF);
    let view_after = state.validation_view().unwrap();
    assert_eq!(view_after.errors.len(), 0);
    assert_eq!(view_after.warnings.len(), 1);

    // Syntax error is structural with a real source line position.
    let rev = state.revision().unwrap();
    state.set_edit_buffer("GENE Broken\n    NOT_A_MNEMONIC R0\nEND\n");
    state.commit_buffer(rev).unwrap();
    let invalid = state.validate().unwrap();
    assert!(!invalid.is_valid());
    let view = state.validation_view().unwrap();
    assert_eq!(view.errors.len(), 1);
    assert_eq!(view.errors[0].category, "Format");
    assert!(matches!(
        view.errors[0].position,
        crate::genome_lab::DiagnosticPosition::SourceLine(2)
    ));
}

#[test]
fn compare_is_inferred_positional_and_reports_diff_segments() {
    assert!(tr(Language::En, "lab.compare_label").contains("Inferred alignment"));
    assert!(tr(Language::En, "lab.compare_label").contains("no stable gene id"));
    assert!(tr(Language::Ru, "lab.compare_label").contains("no stable gene id"));
    let mut state = loaded_state(VALID_ASM);
    state.validate().unwrap();
    let rev1 = state.revision().unwrap();
    state.set_edit_buffer(EXTRA_GENE_ASM);
    state.commit_buffer(rev1).unwrap();
    state.validate().unwrap();

    let report = state.compare_current_to_base().unwrap();
    assert_eq!(
        report.alignment,
        vitagene_genome_lab::AlignmentBasis::AssumedByPosition
    );
    assert!(report.alignment_is_assumed());
    assert!(!report.is_identical());
    assert_eq!(report.genes.len(), 2);
    assert_eq!(
        report.genes[0].kind,
        vitagene_genome_lab::GeneDiffKind::Modified
    );
    assert!(
        report.genes[0]
            .instruction_diffs
            .iter()
            .any(|diff| diff.kind == vitagene_genome_lab::InstructionChangeKind::Replaced)
    );
    assert_eq!(
        report.genes[1].kind,
        vitagene_genome_lab::GeneDiffKind::Added
    );
    assert_eq!(state.compare_state().left_label, "BASE");
    assert_eq!(state.compare_state().right_label, "CURRENT");
    assert_eq!(state.compare_state().error, None);

    // Deterministic repeated compare and identical compare.
    let again = state.compare_current_to_base().unwrap();
    assert_eq!(report, again);
    state.set_compare_sides(CompareSource::Current, CompareSource::Current);
    let identical = state.run_compare().unwrap();
    assert!(identical.is_identical());
    assert_eq!(identical.genes.len(), 0);
    assert_eq!(state.compare_state().error, None);

    // Compare to parent (r1) and explicit revision selection.
    let parent_report = state.compare_current_to_parent().unwrap();
    assert_eq!(parent_report, report);
    assert_eq!(state.compare_state().left_label, "R1");
    let rev2 = state.revision().unwrap();
    state.set_compare_sides(CompareSource::Revision(rev2), CompareSource::Base);
    let revision_report = state.run_compare().unwrap();
    assert!(!revision_report.is_identical());
    assert_eq!(state.compare_state().left_label, format!("R{}", rev2.raw()));

    // Missing parent/revision yields explicit error, never a fake report.
    state.set_compare_sides(CompareSource::Parent, CompareSource::Current);
    // Current draft has parent r1; load fresh draft has no parent.
    let mut fresh = loaded_state(VALID_ASM);
    let no_parent = fresh.compare_current_to_parent().unwrap_err();
    assert!(no_parent.contains("no parent"));
    assert!(fresh.compare_state().report.is_none());
    assert!(fresh.compare_state().error.is_some());

    // Two independent genomes: gene add/remove, constants, noncoding.
    let left = assembled("CONST 1.0\nNONCODING 0102\nGENE A PRIORITY 1 COST 0\n    HALT\nEND\n");
    let right = assembled(
        "CONST 2.0\nCONST 0.5\nNONCODING 01030405\nGENE A PRIORITY 2 COST 0.5\n    HALT\nEND\nGENE B\n    HALT\nEND\n",
    );
    let pair_report = state
        .compare_two_genomes("LEFT", &left.bytes, "RIGHT", &right.bytes)
        .unwrap();
    assert!(!pair_report.is_identical());
    assert!(pair_report.alignment_is_assumed());
    assert_eq!(
        pair_report.genes[0].kind,
        vitagene_genome_lab::GeneDiffKind::Modified
    );
    assert!(!pair_report.genes[0].name_changed);
    assert!(pair_report.genes[0].priority_changed);
    assert!(pair_report.genes[0].expression_cost_changed);
    assert_eq!(
        pair_report.genes[1].kind,
        vitagene_genome_lab::GeneDiffKind::Added
    );
    assert_eq!(pair_report.constants.len(), 2);
    assert!(pair_report.noncoding.changed);
    assert_eq!(pair_report.summary.gene_diffs, 2);
    assert_eq!(state.compare_state().left_label, "LEFT");
    assert_eq!(state.compare_state().right_label, "RIGHT");

    // Invalid compare bytes return an error and no report.
    assert!(
        state
            .compare_two_genomes("A", &left.bytes, "bad", b"VGEN")
            .is_err()
    );
    assert!(state.compare_state().report.is_none());
    assert!(state.compare_state().error.is_some());
}

#[test]
fn sandbox_vm_only_determinism_steps_limits_trace_and_breakpoints() {
    let mut state = loaded_state(VALID_ASM);
    state.validate().unwrap();
    assert!(state.sandbox_state().last_snapshot.is_none());
    assert_eq!(state.sandbox_state().source_revision, None);

    let options = SandboxOptions {
        fixture: SandboxFixture::NutrientRich,
        initial_fuel_raw: vitagene_genome_lab::DEFAULT_SANDBOX_FUEL_RAW,
        max_steps: vitagene_genome_lab::DEFAULT_SANDBOX_MAX_STEPS,
        fault_limit: None,
        trace_capacity: 2,
    };
    state.configure_sandbox(options.clone()).unwrap();
    state.sandbox_start().unwrap();
    let snapshot0 = state.sandbox_state().last_snapshot.clone().unwrap();
    assert_eq!(snapshot0.steps_taken, 0);
    assert_eq!(snapshot0.trace_capacity, 2);
    assert!(!snapshot0.unavailable.world_state.reason.is_empty());
    assert!(!snapshot0.unavailable.action_resolution.reason.is_empty());
    assert!(!snapshot0.unavailable.live_sensors.reason.is_empty());
    assert!(state.sandbox_is_current());

    // First step executes SENSE with the caller-supplied fixture value.
    let step1 = state.sandbox_step().unwrap();
    assert!(step1.outcome.executed);
    assert_eq!(step1.outcome.opcode, Some(Opcode::Sense));
    assert_eq!(step1.outcome.reg_write, Some((0, 12 * Q16_ONE)));
    assert_eq!(step1.stop_reason, None);
    let snapshot1 = state.sandbox_state().last_snapshot.clone().unwrap();
    assert_eq!(snapshot1.registers[0], 12 * Q16_ONE);
    assert_eq!(snapshot1.trace.len(), 1);

    // Deterministic: an independent instance with identical options/fixture
    // yields byte-identical snapshots and step results.
    let mut other = loaded_state(VALID_ASM);
    other.validate().unwrap();
    other.configure_sandbox(options).unwrap();
    other.sandbox_start().unwrap();
    let other_step1 = other.sandbox_step().unwrap();
    assert_eq!(step1, other_step1);
    assert_eq!(
        state.sandbox_state().last_snapshot,
        other.sandbox_state().last_snapshot
    );

    let report = state.sandbox_run(None).unwrap();
    assert_eq!(report.stop_reason, Some(SandboxStopReason::Halted));
    assert_eq!(report.steps_executed, 2);
    assert_eq!(report.trace_len, 2);
    assert_eq!(report.trace_dropped, 1);
    let snapshot = state.sandbox_state().last_snapshot.clone().unwrap();
    assert_eq!(snapshot.steps_taken, 3);
    assert_eq!(snapshot.trace_capacity, 2);
    assert_eq!(snapshot.trace_dropped, 1);
    assert_eq!(snapshot.trace[0].opcode, Some(Opcode::Thrust));
    assert_eq!(snapshot.trace[1].opcode, Some(Opcode::Halt));
    assert_eq!(snapshot.actions.len(), 1);
    assert!(snapshot.state.halted);
    // Stepping after stop is a typed error.
    assert!(matches!(
        state.sandbox_step(),
        Err(SandboxUiError::Sandbox(SandboxError::Stopped(
            SandboxStopReason::Halted
        )))
    ));
    // Reset clears run state deterministically.
    state.sandbox_reset().unwrap();
    let reset_snapshot = state.sandbox_state().last_snapshot.clone().unwrap();
    assert_eq!(reset_snapshot.steps_taken, 0);
    assert_eq!(reset_snapshot.stop_reason, None);
    assert!(reset_snapshot.trace.is_empty());
    assert_eq!(
        state.sandbox_run(None).unwrap().stop_reason,
        Some(SandboxStopReason::Halted)
    );
    assert_eq!(state.sandbox_state().last_snapshot, Some(snapshot));

    // Fixture changes are deterministic and reset the run.
    state.set_sandbox_fixture(SandboxFixture::Zeroed);
    let zeroed = state.sandbox_step().unwrap();
    assert_eq!(zeroed.outcome.reg_write, Some((0, 0)));
    assert_eq!(SandboxFixture::Zeroed.id(), "zeroed");
    assert_eq!(
        SandboxFixture::NutrientRich.inputs().channels[0],
        12 * Q16_ONE
    );
    assert!(SandboxFixture::Stress.inputs().channels[5] > 0);

    // Step limit.
    let mut limited = loaded_state(VALID_ASM);
    limited
        .configure_sandbox(SandboxOptions {
            max_steps: 1,
            ..SandboxOptions::default()
        })
        .unwrap();
    let limited_report = limited.sandbox_run(None).unwrap();
    assert_eq!(
        limited_report.stop_reason,
        Some(SandboxStopReason::StepLimitReached)
    );
    assert_eq!(limited_report.steps_executed, 1);

    // Fault limit uses real FaultKind from trace.
    let mut faulty = loaded_state(VALID_ASM);
    let rev = faulty.revision().unwrap();
    faulty.set_edit_buffer("GENE Raw\n    .word 0xFFFFFFFF\n    HALT\nEND\n");
    faulty.commit_buffer(rev).unwrap();
    faulty
        .configure_sandbox(SandboxOptions {
            fault_limit: Some(1),
            ..SandboxOptions::default()
        })
        .unwrap();
    let fault_report = faulty.sandbox_run(None).unwrap();
    assert_eq!(
        fault_report.stop_reason,
        Some(SandboxStopReason::FaultLimitReached)
    );
    assert_eq!(fault_report.faults, 1);
    assert_eq!(
        faulty.sandbox_faults()[0].kind,
        Some(FaultKind::UnknownOpcode)
    );

    // Invalid config is rejected and keeps previous options.
    let before = state.sandbox_state().options.clone();
    assert!(
        state
            .configure_sandbox(SandboxOptions {
                initial_fuel_raw: -1,
                ..before.clone()
            })
            .is_err()
    );
    assert_eq!(state.sandbox_state().options, before);
    assert!(
        state
            .configure_sandbox(SandboxOptions {
                max_steps: 0,
                ..before.clone()
            })
            .is_err()
    );

    // Invalid draft source surfaces a typed sandbox error, never a fake run.
    let mut invalid = loaded_state(VALID_ASM);
    let rev = invalid.revision().unwrap();
    invalid.set_edit_buffer("GENE Broken\n    NOT_A_MNEMONIC R0\nEND\n");
    invalid.commit_buffer(rev).unwrap();
    assert!(matches!(
        invalid.sandbox_start(),
        Err(SandboxUiError::Sandbox(SandboxError::Source(_)))
    ));
    assert!(invalid.sandbox_state().error.is_some());
    assert!(invalid.sandbox_state().last_snapshot.is_none());

    // Empty draft sandbox is an explicit NoDraft error.
    let mut empty = GenomeLabState::new();
    assert!(matches!(
        empty.sandbox_start(),
        Err(SandboxUiError::NoDraft)
    ));
    assert!(empty.sandbox_reset().is_err());

    // Breakpoints are honestly unavailable/reserved in the runner.
    let unavailable = GenomeLabState::sandbox_breakpoints_unavailable();
    assert!(unavailable.reason.contains("breakpoints"));
}

#[test]
fn lab_auto_key_identifies_the_recipient_and_world_as_well_as_the_genome() {
    let mut state = loaded_state(MODIFIED_ASM);
    state.validate().unwrap();
    let (base_ref, _) = genome_ref(VALID_ASM);
    let prepare = |state: &mut GenomeLabState, id, tick| {
        state
            .apply_open(apply_context(id, base_ref.clone(), tick))
            .unwrap();
        state
            .apply_state()
            .preview
            .as_ref()
            .unwrap()
            .idempotency_key
            .clone()
    };
    let first = prepare(&mut state, 42, 100);
    assert_eq!(first, prepare(&mut state, 42, 100));
    assert_ne!(first, prepare(&mut state, 43, 100));
    assert_ne!(first, prepare(&mut state, 42, 101));
    state
        .apply_set_target(ApplyTargetChoice::InjectFounder)
        .unwrap();
    let next = state
        .apply_state()
        .preview
        .as_ref()
        .unwrap()
        .idempotency_key
        .clone();
    assert_ne!(next, first);
}

#[test]
fn apply_dialog_states_diff_approval_unavailable_expired_single_use_and_apply_seams() {
    let mut state = loaded_state(VALID_ASM);
    let (base_ref, _) = genome_ref(VALID_ASM);
    let ctx = apply_context(42, base_ref.clone(), 100);

    // Unvalidated draft is blocked in review.
    assert_eq!(
        state.apply_open(ctx.clone()),
        Err(ApplyBlock::DraftNotValidated)
    );
    assert!(state.apply_state().open);
    assert_eq!(
        state.apply_state().review_block,
        Some(ApplyBlock::DraftNotValidated)
    );
    state.apply_close();
    assert!(!state.apply_state().open);

    // Edit to a modified program, validate and run a sandbox step so the
    // review carries diff + validation + sandbox result.
    let rev1 = state.revision().unwrap();
    state.set_edit_buffer(MODIFIED_ASM);
    state.commit_buffer(rev1).unwrap();
    state.validate().unwrap();
    state.sandbox_start().unwrap();
    state.sandbox_run(Some(1)).unwrap();
    assert!(state.sandbox_is_current());

    state.apply_open(ctx.clone()).unwrap();
    let apply = state.apply_state();
    assert!(apply.open);
    assert!(apply.review_block.is_none());
    assert!(apply.error.is_none());
    let preview = apply.preview.clone().expect("review preview");
    assert!(preview.has_plan());
    assert_eq!(preview.target, ApplyTargetChoice::ReplaceSelectedCell);
    assert_eq!(preview.selection_origin, SelectionOriginV1::UserDirected);
    assert_eq!(preview.draft_id, state.draft_id().unwrap());
    assert_eq!(preview.revision, state.revision().unwrap());
    assert!(preview.content_hash.to_hex().len() == 64);
    assert!(preview.idempotency_key.as_str().contains("genome-lab"));
    assert_eq!(preview.preconditions.expected_tick, 100);
    assert_eq!(preview.preconditions.expected_revision, 110);
    assert_eq!(
        preview.preconditions.expected_state_hash,
        Some(Digest::from_bytes([0x33; 32]))
    );
    match &preview.intervention {
        vitagene_protocol::sim_v2::InterventionKindV1::ReplaceGenomeResetVm(params) => {
            assert_eq!(params.cell_id, 42);
            assert_eq!(params.expected_current_genome, base_ref);
            assert_eq!(
                params.replacement_genome.genome_bytes,
                state.compiled().unwrap().bytes
            );
            assert_eq!(params.selection_origin, SelectionOriginV1::UserDirected);
        }
        other => panic!("unexpected intervention {other:?}"),
    }
    let hash = vitagene_protocol::sim_v2::compute_proposal_content_hash(
        &preview.preconditions,
        &preview.idempotency_key,
        &preview.intervention,
    )
    .unwrap();
    assert_eq!(hash, preview.content_hash);
    let diff = apply.review_diff.as_ref().expect("diff vs base");
    assert!(!diff.is_identical());
    assert!(apply.status_note_key.is_some());
    // Review snapshot includes a sandbox result for this revision.
    let snapshot = state.sandbox_state().last_snapshot.as_ref().unwrap();
    assert_eq!(snapshot.steps_taken, 1);

    // Propose seam: request is exact; UI attempt records transport Unavailable
    // and never fabricates a receipt.
    let propose = state.apply_prepare_propose().unwrap();
    assert_eq!(propose, preview.propose);
    assert!(propose.validate().is_ok());
    assert_eq!(
        state.apply_propose_unavailable(),
        ApplyBlock::TransportUnavailable
    );
    assert_eq!(
        state.apply_state().error,
        Some(ApplyBlock::TransportUnavailable)
    );
    assert!(state.apply_state().proposal.is_none());
    assert!(state.apply_state().propose_attempted);

    // Receive proposal: a valid proposal for different content is rejected.
    let other_key =
        vitagene_protocol::sim_v2::IdempotencyKey::new("other-idempotency-key").unwrap();
    let other_propose = ProposeInterventionV1 {
        preconditions: preview.preconditions.clone(),
        idempotency_key: other_key,
        intervention: preview.intervention.clone(),
    };
    let wrong_receipt = ProposalReceiptV1 {
        proposal: other_propose
            .into_proposal(ProposalId::from_bytes([0xAA; 16]))
            .unwrap(),
    };
    assert_eq!(
        state.apply_receive_proposal(wrong_receipt),
        Err(ApplyBlock::ContentMismatch)
    );
    assert!(state.apply_state().proposal.is_none());

    let proposal_id = ProposalId::from_bytes([0x44; 16]);
    let receipt = ProposalReceiptV1 {
        proposal: preview.propose.clone().into_proposal(proposal_id).unwrap(),
    };
    state.apply_receive_proposal(receipt).unwrap();
    assert_eq!(
        state.apply_state().proposal.as_ref().unwrap().proposal_id,
        proposal_id
    );
    assert_eq!(state.apply_state().error, None);

    // Trusted local UI approval request binding + expiry validation.
    assert_eq!(
        state.apply_prepare_approval(Some(100), 100),
        Err(ApplyBlock::InvalidExpiry)
    );
    let approve_request = state.apply_prepare_approval(Some(105), 100).unwrap();
    assert_eq!(approve_request.proposal_id, proposal_id);
    assert_eq!(approve_request.content_hash, preview.content_hash);
    assert_eq!(approve_request.approver.as_str(), TRUSTED_UI_ACTOR);
    assert_eq!(approve_request.requested_expires_at_tick, Some(105));

    // Wrong approval binding is rejected.
    let bad_approver = ApprovalV1 {
        approval_id: ApprovalId::from_bytes([0x55; 16]),
        proposal_id,
        content_hash: preview.content_hash,
        approver: vitagene_protocol::sim_v2::ActorId::new("not-trusted").unwrap(),
        issued_at_tick: 100,
        expires_at_tick: 105,
        single_use: true,
    };
    assert_eq!(
        state.apply_receive_approval(bad_approver),
        Err(ApplyBlock::ApprovalMismatch)
    );
    let wrong_proposal_approval = ApprovalV1 {
        approval_id: ApprovalId::from_bytes([0x55; 16]),
        proposal_id: ProposalId::from_bytes([0x99; 16]),
        content_hash: preview.content_hash,
        approver: vitagene_protocol::sim_v2::ActorId::new(TRUSTED_UI_ACTOR).unwrap(),
        issued_at_tick: 100,
        expires_at_tick: 105,
        single_use: true,
    };
    assert_eq!(
        state.apply_receive_approval(wrong_proposal_approval),
        Err(ApplyBlock::ContentMismatch)
    );
    let mut non_single_use = ApprovalV1 {
        approval_id: ApprovalId::from_bytes([0x55; 16]),
        proposal_id,
        content_hash: preview.content_hash,
        approver: vitagene_protocol::sim_v2::ActorId::new(TRUSTED_UI_ACTOR).unwrap(),
        issued_at_tick: 100,
        expires_at_tick: 105,
        single_use: false,
    };
    assert!(matches!(
        state.apply_receive_approval(non_single_use.clone()),
        Err(ApplyBlock::Protocol(_))
    ));
    non_single_use.single_use = true;

    let approval = ApprovalV1 {
        approval_id: ApprovalId::from_bytes([0x55; 16]),
        proposal_id,
        content_hash: preview.content_hash,
        approver: vitagene_protocol::sim_v2::ActorId::new(TRUSTED_UI_ACTOR).unwrap(),
        issued_at_tick: 100,
        expires_at_tick: 105,
        single_use: true,
    };
    state.apply_receive_approval(approval.clone()).unwrap();
    assert_eq!(
        state.apply_state().approval_status(101),
        ApprovalUiStatus::Valid {
            expires_at_tick: 105
        }
    );

    // Transport unavailable: explicit error, no consumption, no fake apply.
    assert_eq!(
        state.apply_execute_via_transport(101, false),
        Err(ApplyBlock::TransportUnavailable)
    );
    assert!(!state.apply_state().approval_consumed);
    assert!(state.apply_state().applied.is_none());
    assert_eq!(
        state.apply_state().error,
        Some(ApplyBlock::TransportUnavailable)
    );

    // Expired approval is rejected by execute.
    assert_eq!(
        state.apply_execute_via_transport(105, false),
        Err(ApplyBlock::ApprovalExpired)
    );
    assert_eq!(
        state.apply_state().approval_status(105),
        ApprovalUiStatus::Expired {
            expires_at_tick: 105
        }
    );

    // Valid dispatch through the transport seam consumes single-use approval;
    // a second dispatch is refused.
    state.apply_execute_via_transport(101, true).unwrap();
    let execute = state
        .apply_state()
        .execute_request
        .clone()
        .expect("execute request prepared");
    assert_eq!(execute.proposal_id, proposal_id);
    assert_eq!(execute.content_hash, preview.content_hash);
    assert_eq!(execute.approval.approval_id, approval.approval_id);
    assert_eq!(execute.idempotency_key, preview.idempotency_key);
    assert_eq!(
        state.apply_state().approval_status(101),
        ApprovalUiStatus::Used
    );
    assert_eq!(
        state.apply_execute_via_transport(101, true),
        Err(ApplyBlock::ApprovalAlreadyUsed)
    );
    assert!(state.apply_state().applied.is_none());

    // Applied ack seam validates binding/provenance before marking applied.
    let replacement = GenomeV1::new(
        state.compiled().unwrap().isa_version,
        state.compiled().unwrap().bytes.clone(),
    );
    let new_ref = vitagene_protocol::sim::GenomeRefV1::from_genome(&replacement);
    let applied = InterventionAppliedV1 {
        proposal_id,
        approval_id: approval.approval_id,
        idempotency_key: preview.idempotency_key.clone(),
        provenance_kind: ProvenanceKindV1::ArtificialGenomeReplacement,
        selection_origin: SelectionOriginV1::UserDirected,
        external_delta: ExternalConservationDeltaV1::new(0, 0),
        outcome: InterventionOutcomeV1::ReplacedGenomeResetVm {
            cell_id: 42,
            previous_genome: base_ref.clone(),
            new_genome: new_ref.clone(),
        },
        checkpoint_before: CheckpointId::from_bytes([0x66; 32]),
        checkpoint_after: CheckpointId::from_bytes([0x77; 32]),
        counts_as_natural_mutation: false,
    };
    assert!(applied.validate().is_ok());
    let mut wrong_applied = applied.clone();
    wrong_applied.approval_id = ApprovalId::from_bytes([0xEE; 16]);
    assert_eq!(
        state.apply_receive_applied(wrong_applied),
        Err(ApplyBlock::ContentMismatch)
    );
    state.apply_receive_applied(applied).unwrap();
    assert!(state.apply_state().applied.is_some());
    assert_eq!(state.apply_state().error, None);

    // Target/origin changes rebuild preview and change content hash.
    state.apply_close();
    state.apply_open(ctx.clone()).unwrap();
    let original_hash = state.apply_state().preview.as_ref().unwrap().content_hash;
    state
        .apply_set_selection_origin(SelectionOriginV1::Mixed)
        .unwrap();
    let mixed_hash = state.apply_state().preview.as_ref().unwrap().content_hash;
    assert_ne!(original_hash, mixed_hash);
    assert!(
        state
            .apply_set_selection_origin(SelectionOriginV1::Evolved)
            .is_err()
    );
    assert_eq!(state.apply_state().error, Some(ApplyBlock::InvalidOrigin));
    assert_eq!(
        state.apply_set_target(ApplyTargetChoice::InjectFounder),
        Ok(())
    );
    let inject_preview = state.apply_state().preview.as_ref().unwrap();
    match &inject_preview.intervention {
        vitagene_protocol::sim_v2::InterventionKindV1::InjectGenome(params) => {
            assert_eq!(params.selection_origin, SelectionOriginV1::Mixed);
            assert_eq!(params.initial_matter_raw, 1 << 16);
            assert_eq!(params.initial_energy_raw, 1 << 16);
            assert_eq!(
                params.placement,
                SpawnPlacementV1 {
                    x_q16_16: 0,
                    y_q16_16: 0,
                    orientation_q16_16: 0
                }
            );
        }
        other => panic!("unexpected intervention {other:?}"),
    }
    // Inject preview works without a selected cell; replace is blocked.
    let mut no_cell_ctx = ctx.clone();
    no_cell_ctx.selected_cell = None;
    state.apply_close();
    state
        .apply_set_target(ApplyTargetChoice::ReplaceSelectedCell)
        .unwrap();
    assert_eq!(
        state.apply_open(no_cell_ctx.clone()),
        Err(ApplyBlock::NoSelectedCell)
    );
    assert_eq!(
        state.apply_state().review_block,
        Some(ApplyBlock::NoSelectedCell)
    );
    assert_eq!(
        state.apply_set_target(ApplyTargetChoice::InjectFounder),
        Ok(())
    );
    assert!(state.apply_state().preview.is_some());

    // Missing world context is explicit.
    assert_eq!(state.apply_refresh(), Ok(()));
    state.apply_state_mut().context = None;
    assert_eq!(state.apply_refresh(), Err(ApplyBlock::NoWorldContext));

    // Editing the draft invalidates the whole apply flow.
    state.apply_open(ctx.clone()).unwrap();
    state.apply_prepare_propose().unwrap();
    state.apply_propose_unavailable();
    assert!(state.apply_state().propose_attempted);
    let rev = state.revision().unwrap();
    state.set_edit_buffer(VALID_ASM);
    state.commit_buffer(rev).unwrap();
    assert!(!state.apply_state().open);
    assert!(state.apply_state().preview.is_none());
    assert!(state.apply_state().proposal.is_none());

    // Inject defaults helper type is public/deterministic.
    let defaults = InjectDraftParams::default();
    assert_eq!(defaults.initial_matter_raw, 1 << 16);
}

#[test]
fn genome_lab_apply_flow_without_proposal_is_blocked_explicitly() {
    let mut state = loaded_state(VALID_ASM);
    state.validate().unwrap();
    let (reference, _) = genome_ref(VALID_ASM);
    let ctx = apply_context(1, reference, 5);
    state.apply_open(ctx).unwrap();
    assert_eq!(
        state.apply_prepare_approval(None, 5),
        Err(ApplyBlock::NotProposed)
    );
    assert_eq!(
        state.apply_execute_via_transport(5, true),
        Err(ApplyBlock::NotProposed)
    );
    assert!(state.apply_state().approval.is_none());
    assert!(state.apply_state().applied.is_none());
}

#[test]
fn genome_lab_i18n_parity_and_overlay_render_and_editor_keys() {
    catalog_parity_report().expect("EN/RU catalogs stay in parity");
    for key in [
        "lab.title",
        "lab.apply_title",
        "lab.compare_label",
        "lab.sandbox_note",
        "lab.apply_transport_unavailable",
        "palette.action.open_genome_lab",
    ] {
        for language in Language::ALL {
            let text = tr(language, key);
            assert!(!text.contains("missing:"), "{key} missing in {language:?}");
            assert!(!text.contains("EN fallback"), "{key} drifted in RU");
        }
    }
    for key in [
        "lab.tab.editor",
        "lab.tab.explorer",
        "lab.tab.compare",
        "lab.tab.sandbox",
        "lab.tab.apply",
    ] {
        for language in Language::ALL {
            assert!(!tr(language, key).contains("missing:"));
        }
    }
    assert_eq!(GenomeLabTab::Editor.id(), "editor");
    assert_eq!(GenomeLabTab::Explorer.id(), "explorer");
    assert_eq!(GenomeLabTab::ALL.len(), 5);

    let mut app = TestApp::new();
    let mut window = app.open_window(|window, cx| {
        VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4))
    });
    window.update(|view, _, _| {
        view.poll_requested = false;
    });
    window.draw();

    // Load a genome into the local draft via the state seam and render every
    // Genome Lab tab.
    let (reference, bytes) = genome_ref(VALID_ASM);
    window.update(|view, _, _| {
        view.genome_lab
            .load_genome(Some(reference.clone()), &bytes)
            .unwrap();
        view.ui.open_overlay(Overlay::GenomeLab);
    });
    window.draw();
    for tab in GenomeLabTab::ALL {
        window.update(|view, _, cx| {
            view.genome_lab.set_tab(tab);
            if tab == GenomeLabTab::Sandbox {
                let _ = view.genome_lab.sandbox_step();
            }
            if tab == GenomeLabTab::Compare {
                let _ = view.genome_lab.compare_current_to_base();
            }
            cx.notify();
        });
        window.draw();
    }

    // Editor typing: Space inserts a space (does not toggle sim play), Ctrl+S
    // commits a draft revision instead of a checkpoint.
    window.update(|view, _, cx| {
        view.genome_lab.set_tab(GenomeLabTab::Editor);
        view.genome_lab.cursor_end();
        cx.notify();
    });
    let space_event = KeyDownEvent {
        keystroke: Keystroke {
            modifiers: Modifiers::none(),
            key: "space".to_string(),
            key_char: Some(" ".to_string()),
        },
        is_held: false,
        prefer_character_input: false,
    };
    window.update(|view, window, cx| {
        view.on_root_key_down(&space_event, window, cx);
    });
    window.update(|view, _, _| {
        assert!(view.genome_lab.is_dirty());
        assert!(view.genome_lab.edit_buffer().ends_with(' '));
        assert_eq!(view.bridge.status().state, SimState::Paused);
    });
    let save_event = KeyDownEvent {
        keystroke: Keystroke {
            modifiers: Modifiers {
                control: true,
                ..Modifiers::none()
            },
            key: "s".to_string(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    };
    window.update(|view, window, cx| {
        view.on_root_key_down(&save_event, window, cx);
    });
    window.update(|view, _, cx| {
        assert_eq!(view.genome_lab.revision().unwrap().raw(), 2);
        assert!(!view.genome_lab.is_dirty());
        let _ = view.genome_lab.validate();
        let (reference, _) = genome_ref(VALID_ASM);
        view.genome_lab
            .apply_open(apply_context(9, reference, 12))
            .unwrap();
        cx.notify();
    });
    window.draw();
    // Escape closes the apply dialog, then the overlay.
    let escape_event = KeyDownEvent {
        keystroke: Keystroke {
            modifiers: Modifiers::none(),
            key: "escape".to_string(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    };
    window.update(|view, window, cx| {
        view.on_root_key_down(&escape_event, window, cx);
        assert!(!view.genome_lab.apply_state().open);
        assert_eq!(view.ui.overlay, Overlay::GenomeLab);
        view.on_root_key_down(&escape_event, window, cx);
        assert_eq!(view.ui.overlay, Overlay::None);
    });
    window.draw();

    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn opcode_filter_limits_characters_without_splitting_utf8() {
    let mut palette = crate::genome_lab_ui::OpcodePaletteModel::new();
    let mixed = format!("a{}", "я".repeat(256));
    palette.set_query(mixed.clone());
    assert_eq!(palette.query(), mixed);
    palette.set_query("🧬".repeat(513));
    assert_eq!(palette.query(), "🧬".repeat(512));
}

#[test]
fn opcode_palette_filters_by_mnemonic_operands_and_category() {
    use crate::genome_lab_ui::{OpcodePaletteModel, opcode_category_label, opcode_tooltip};
    use vitagene_genome::{OpcodeCategory, opcode_descriptors};

    let mut palette = OpcodePaletteModel::default();
    assert_eq!(palette.filtered_descriptors(Language::En).len(), 45);
    assert_eq!(
        palette
            .selected_descriptor(Language::En)
            .expect("default selection")
            .mnemonic,
        "ADD"
    );

    palette.set_query("arith");
    let arithmetic = palette.filtered_descriptors(Language::En);
    assert_eq!(arithmetic.len(), 6);
    assert!(
        arithmetic
            .iter()
            .all(|descriptor| descriptor.category == OpcodeCategory::Arithmetic)
    );
    palette.move_selection(2, Language::En);
    assert_eq!(
        palette
            .selected_descriptor(Language::En)
            .expect("selected arithmetic opcode")
            .mnemonic,
        "MUL"
    );

    palette.set_query("00");
    assert_eq!(
        palette
            .selected_descriptor(Language::En)
            .expect("numeric opcode filter")
            .mnemonic,
        "ADD"
    );
    palette.set_query("control jmp");
    assert_eq!(
        palette
            .selected_descriptor(Language::En)
            .expect("category + mnemonic filter")
            .mnemonic,
        "JMP"
    );
    palette.set_query("ADD Rd, Ra, Rb");
    assert_eq!(
        palette
            .selected_descriptor(Language::En)
            .expect("operand schema filter")
            .mnemonic,
        "ADD"
    );
    assert_eq!(palette.filtered_descriptors(Language::En).len(), 1);
    palette.set_query("АРИФ");
    assert_eq!(
        palette.filtered_descriptors(Language::Ru).len(),
        6,
        "RU category search must be case-insensitive"
    );
    palette.set_query("no-such-opcode");
    assert!(palette.filtered_descriptors(Language::En).is_empty());
    assert!(palette.selected_descriptor(Language::En).is_none());
    palette.move_selection(1, Language::En);
    assert_eq!(palette.selected_index(), 0);
    palette.set_query("");
    assert_eq!(palette.filtered_descriptors(Language::Ru).len(), 45);
    palette.select_index(999, Language::En);
    assert_eq!(
        palette
            .selected_descriptor(Language::En)
            .expect("clamped selection")
            .mnemonic,
        "INTEGRATE"
    );

    let add = Opcode::Add.descriptor();
    assert_eq!(opcode_category_label(Language::En, add), "arithmetic");
    assert_eq!(opcode_category_label(Language::Ru, add), "арифметика");
    let tooltip = opcode_tooltip(Language::En, add);
    assert!(tooltip.contains("ADD Rd, Ra, Rb"));
    assert!(tooltip.contains("rd, ra, rb"));
    assert!(tooltip.contains("arithmetic"));
    assert!(tooltip.contains("Insert at cursor"));

    // Every palette descriptor maps to a descriptor-driven, expanded template.
    for descriptor in opcode_descriptors() {
        let template = vitagene_genome_editor::opcode_instruction_template(descriptor);
        assert!(template.starts_with(descriptor.mnemonic));
        assert!(!template.contains('$'));
        assert!(!template.contains("Rd"));
    }
}

// Ensure the public preview type is constructible in tests for future
// transport wiring without exposing private fields.
#[test]
fn apply_preview_helper_is_consistent() {
    let _ = std::mem::size_of::<ApplyPreview>();
    let _ = std::mem::size_of::<InjectDraftParams>();
    assert_eq!(
        ApplyBlock::TransportUnavailable.label_key(),
        "lab.apply_transport_unavailable"
    );
    assert_eq!(DraftEditError::NoDraft.label_key(), "lab.err.no_draft");
    assert_eq!(DraftEditError::UnknownDraft.detail(), "");
}

use vitagene_genevm::{FaultKind, SenseInputs, VmConfig};
use vitagene_genome::{
    Channel, CompareOp, Condition, ConditionSource, Gene, Genome, Instruction, Opcode, Promoter,
    PromoterLogic, Q16_ONE, assemble as genome_assemble,
};
use vitagene_genome_lab::*;

const VALID_PROGRAM: &str = r#"
GENE Main
    SENSE NUTRIENTS -> R0
    THRUST R0
    HALT
END
"#;

const INVALID_PROGRAM: &str = r#"
GENE Broken
    NOT_A_MNEMONIC R0
END
"#;

fn modification_program() -> &'static str {
    r#"
GENE Main
    SENSE NUTRIENTS -> R0
    ROTATE R0
    HALT
END

GENE Extra
    HALT
END
"#
}

#[test]
fn assemble_digest_matches_domain_separated_formula() {
    let assembled = assemble(VALID_PROGRAM).unwrap();
    assert_eq!(assembled.isa_version, 1);
    assert_eq!(assembled.gene_count(), 1);
    assert_eq!(assembled.instruction_count(), 3);

    let mut hasher = blake3::Hasher::new();
    hasher.update(b"VGEG1");
    hasher.update(&1u32.to_le_bytes());
    hasher.update(&assembled.bytes);
    assert_eq!(*hasher.finalize().as_bytes(), assembled.digest);
    assert_eq!(genome_digest(1, &assembled.bytes), assembled.digest);
    assert_eq!(genome_digest_v1(&assembled.bytes), assembled.digest);

    let text = assembled.disassembly();
    let reassembled = assemble(&text).unwrap();
    assert_eq!(reassembled.bytes, assembled.bytes);
    assert_eq!(reassembled.digest, assembled.digest);
    assert_eq!(
        disassemble_bytes(&assembled.bytes).unwrap(),
        disassemble(&assembled.genome)
    );
    assert_eq!(canonical_bytes(&assembled.genome).unwrap(), assembled.bytes);
    assert_eq!(decode_genome(&assembled.bytes).unwrap(), assembled.genome);
    assert_eq!(assemble_to_bytes(VALID_PROGRAM).unwrap(), assembled.bytes);
}

#[test]
fn draft_fsm_validation_staleness_and_immutable_history() {
    let mut lab = GenomeLab::new();
    let v1 = lab.create_assembly(INVALID_PROGRAM).unwrap();
    assert_eq!(v1.id().raw(), 1);
    assert_eq!(v1.revision().raw(), 1);
    assert_eq!(v1.state(), DraftState::Editing);
    assert_eq!(v1.parent(), None);
    assert!(!lab.apply_gate_current(v1.id()).unwrap().is_available());

    let invalid = lab.validate_draft(v1.id()).unwrap();
    assert!(!invalid.is_valid());
    assert_eq!(invalid.draft_id, v1.id());
    assert_eq!(invalid.revision, v1.revision());
    assert_eq!(lab.draft(v1.id()).unwrap().state(), DraftState::Invalid);
    let unavailable = lab.apply_gate(v1.id(), &invalid).unwrap();
    assert!(!unavailable.is_available());
    assert_eq!(unavailable.digest(), None);
    assert_eq!(
        unavailable,
        ApplyGate::Unavailable {
            draft_id: v1.id(),
            revision: v1.revision(),
            state: DraftState::Invalid,
        }
    );

    let stale_edit = lab
        .edit_draft(
            v1.id(),
            DraftRevision::from_raw(2).unwrap(),
            DraftSource::from(VALID_PROGRAM),
        )
        .unwrap_err();
    assert_eq!(
        stale_edit,
        LabError::StaleRevision {
            draft_id: v1.id(),
            current: v1.revision(),
            stale: DraftRevision::from_raw(2).unwrap(),
        }
    );

    let v2 = lab
        .edit_draft(v1.id(), v1.revision(), DraftSource::from(VALID_PROGRAM))
        .unwrap();
    assert_eq!(v2.id(), v1.id());
    assert_eq!(v2.revision().raw(), 2);
    assert_eq!(v2.parent(), Some(v1.revision()));
    assert_eq!(v2.state(), DraftState::Editing);
    assert!(!lab.apply_gate_current(v1.id()).unwrap().is_available());

    // A validation response for the old revision is rejected after editing.
    let stale_response = lab.apply_gate(v1.id(), &invalid).unwrap_err();
    assert_eq!(
        stale_response,
        LabError::StaleRevision {
            draft_id: v1.id(),
            current: v2.revision(),
            stale: v1.revision(),
        }
    );

    let valid = lab.validate_draft(v1.id()).unwrap();
    assert!(valid.is_valid());
    assert_eq!(valid.revision, v2.revision());
    let digest = valid.digest().expect("valid draft carries digest");
    let gate = lab.apply_gate(v1.id(), &valid).unwrap();
    assert_eq!(
        gate,
        ApplyGate::Available {
            draft_id: v1.id(),
            revision: v2.revision(),
            digest,
        }
    );
    assert!(gate.is_available());
    assert_eq!(lab.apply_gate_current(v1.id()).unwrap(), gate);

    // Validation state is updated by the returned validation, not by whim.
    let mut forged = valid.clone();
    forged.report.digest = Some([0u8; 32]);
    assert_eq!(
        lab.apply_gate(v1.id(), &forged).unwrap_err(),
        LabError::ValidationMismatch {
            draft_id: v1.id(),
            revision: v2.revision(),
        }
    );

    // History snapshots keep the immutable source of each revision.
    let rev1_snapshot = lab
        .snapshot_revision(v1.id(), v1.revision())
        .expect("rev 1 snapshot exists");
    assert_eq!(
        rev1_snapshot.source,
        DraftSource::Assembly(INVALID_PROGRAM.to_string())
    );
    assert_eq!(rev1_snapshot.parent, None);
    let rev2_snapshot = lab
        .snapshot_revision(v1.id(), v2.revision())
        .expect("rev 2 snapshot exists");
    assert_eq!(
        rev2_snapshot.source,
        DraftSource::Assembly(VALID_PROGRAM.to_string())
    );
    let revisions: Vec<u64> = lab.history(v1.id()).map(|s| s.revision.raw()).collect();
    assert_eq!(revisions, vec![1, 2]);

    // Another edit returns to Editing and makes rev-2 validation stale.
    let v3 = lab
        .edit_draft(v1.id(), v2.revision(), DraftSource::from(VALID_PROGRAM))
        .unwrap();
    assert_eq!(v3.revision().raw(), 3);
    assert_eq!(v3.state(), DraftState::Editing);
    assert!(!lab.apply_gate_current(v1.id()).unwrap().is_available());
    assert_eq!(
        lab.apply_gate(v1.id(), &valid).unwrap_err(),
        LabError::StaleRevision {
            draft_id: v1.id(),
            current: v3.revision(),
            stale: v2.revision(),
        }
    );

    // A response from another draft is rejected explicitly.
    let other = lab.create_assembly(VALID_PROGRAM).unwrap();
    assert_eq!(other.id().raw(), 2);
    let mismatch = lab.apply_gate(other.id(), &valid).unwrap_err();
    assert_eq!(
        mismatch,
        LabError::DraftMismatch {
            response: v1.id(),
            expected: other.id(),
        }
    );
    assert!(matches!(
        lab.validate_draft(DraftId::from_raw(999).unwrap()),
        Err(LabError::UnknownDraft(_))
    ));
}

#[test]
fn draft_sources_are_immutable_and_compile_to_canonical_bytes() {
    let assembled = assemble(VALID_PROGRAM).unwrap();
    let original = assembled.genome.clone();

    let mut lab = GenomeLab::new();
    let draft = lab.create_from_genome(&original).unwrap();
    let validation = lab.validate_draft(draft.id()).unwrap();
    assert!(validation.is_valid());
    assert_eq!(validation.digest(), Some(assembled.digest));

    let (again, compiled) = lab.validate_and_compile(draft.id()).unwrap();
    assert!(again.is_valid());
    let compiled = compiled.expect("valid draft compiles");
    assert_eq!(compiled.bytes, assembled.bytes);
    assert_eq!(compiled.digest, assembled.digest);

    let next = lab
        .edit_draft(
            draft.id(),
            draft.revision(),
            DraftSource::from("GENE Other\n HALT\nEND\n"),
        )
        .unwrap();
    assert_eq!(next.revision().raw(), 2);
    // The original genome value and the first snapshot did not change.
    let snapshot = lab.snapshot_revision(draft.id(), draft.revision()).unwrap();
    assert_eq!(snapshot.source, DraftSource::Genome(original));

    let bytes_source = DraftSource::Bytes(assembled.bytes.clone());
    let from_bytes = compile_draft_source(&bytes_source).unwrap();
    assert_eq!(from_bytes.digest, assembled.digest);
    assert_eq!(from_bytes.genome, assembled.genome);

    let mut malformed = assembled.bytes.clone();
    malformed.push(0xAA);
    assert_eq!(
        compile_draft_source(&DraftSource::Bytes(malformed.clone())).unwrap_err(),
        LabError::Genome(vitagene_genome::GenomeError::TrailingBytes(
            assembled.bytes.len()
        ))
    );

    let bad_draft = lab.create_draft(DraftSource::Bytes(malformed)).unwrap();
    let bad_validation = lab.validate_draft(bad_draft.id()).unwrap();
    assert!(!bad_validation.is_valid());
    assert_eq!(
        bad_validation.report.errors[0].category,
        ValidationCategory::Decode
    );
    assert!(
        !lab.apply_gate_current(bad_draft.id())
            .unwrap()
            .is_available()
    );
}

#[test]
fn validation_separates_structural_errors_and_runtime_risk_warnings() {
    // Syntax/parse error is a Format error.
    let syntax = validate_source("GENE G\n    NOT_A_MNEMONIC R0\nEND\n");
    assert!(!syntax.is_valid());
    assert_eq!(syntax.errors.len(), 1);
    assert_eq!(syntax.errors[0].category, ValidationCategory::Format);
    assert_eq!(syntax.errors[0].severity, ValidationSeverity::Error);
    assert!(syntax.digest.is_none());

    // Empty gene body is a Limits error.
    let empty = validate_genome(&Genome::new(vec![Gene::new("Empty", Vec::new())]));
    assert!(!empty.is_valid());
    assert_eq!(empty.errors[0].category, ValidationCategory::Limits);

    // Unknown opcode is preserved and warned, not replaced or rejected.
    let unknown_src = "GENE Raw\n    .word 0xFFFFFFFF\n    HALT\nEND\n";
    let unknown = validate_source(unknown_src);
    assert!(unknown.is_valid());
    assert!(unknown.digest.is_some());
    assert!(unknown.warnings.iter().any(|issue| {
        issue.severity == ValidationSeverity::Warning
            && issue.category == ValidationCategory::Opcodes
            && matches!(
                issue.kind,
                ValidationIssueKind::UnknownOpcode {
                    raw_opcode: 63,
                    word: 0xFFFF_FFFF,
                    ..
                }
            )
    }));
    let stats = unknown.stats.expect("stats present");
    assert_eq!(stats.gene_count, 1);
    assert_eq!(stats.instruction_count, 2);

    // Static out-of-range jump target is a warning (runtime InvalidJump if
    // taken), not a structural rejection.
    let jump_word = Instruction::encode(Opcode::Jmp, 0, 0, 0, 100).word();
    let jump_src = format!("GENE G\n    .word 0x{jump_word:08X}\n    HALT\nEND\n");
    let jump = validate_source(&jump_src);
    assert!(jump.is_valid());
    assert!(jump.warnings.iter().any(|issue| matches!(
        issue.kind,
        ValidationIssueKind::InvalidJumpTarget {
            target: 101,
            gene_len: 2,
            conditional: false,
            ..
        }
    )));

    // Invalid LOAD mode / STORE rb / pool index / gene target are warnings.
    let load_word = Instruction::encode(Opcode::Load, 0, 0, 3, 0).word();
    let store_word = Instruction::encode(Opcode::Store, 0, 0, 1, 0).word();
    let pool_word = Instruction::encode(Opcode::Load, 0, 0, 1, 0).word();
    let express_word = Instruction::encode(Opcode::Express, 0, 0, 0, 5).word();
    let operand_src = format!(
        "GENE G\n    .word 0x{load_word:08X}\n    .word 0x{store_word:08X}\n    .word 0x{pool_word:08X}\n    .word 0x{express_word:08X}\n    HALT\nEND\n"
    );
    let operands = validate_source(&operand_src);
    assert!(operands.is_valid());
    assert!(operands.warnings.iter().any(|issue| matches!(
        issue.kind,
        ValidationIssueKind::InvalidLoadMode { mode: 3, .. }
    )));
    assert!(operands.warnings.iter().any(|issue| matches!(
        issue.kind,
        ValidationIssueKind::StoreNonZeroRb { rb: 1, .. }
    )));
    assert!(operands.warnings.iter().any(|issue| matches!(
        issue.kind,
        ValidationIssueKind::ConstantIndexOutOfRange { index: 0, .. }
    )));
    assert!(operands.warnings.iter().any(|issue| matches!(
        issue.kind,
        ValidationIssueKind::GeneTargetOutOfRange { target: 5, .. }
    )));

    // Promoter ACTIVE target outside genome is a Promoter warning.
    let mut gene = Gene::new("G", vec![Instruction::encode(Opcode::Halt, 0, 0, 0, 0)]);
    gene.promoter = Promoter {
        logic: PromoterLogic::All,
        conditions: vec![Condition {
            source: ConditionSource::GeneActive(3),
            op: CompareOp::Eq,
            threshold: Q16_ONE,
        }],
    };
    let promoter_report = validate_genome(&Genome::new(vec![gene]));
    assert!(promoter_report.is_valid());
    assert!(promoter_report.warnings.iter().any(|issue| {
        issue.category == ValidationCategory::Promoter
            && matches!(
                issue.kind,
                ValidationIssueKind::PromoterGeneTargetOutOfRange {
                    target: 3,
                    gene_count: 1,
                    ..
                }
            )
    }));

    // Canonical bytes validate cleanly; truncated bytes are a Decode error.
    let assembled = assemble(VALID_PROGRAM).unwrap();
    let valid_bytes = validate_bytes(&assembled.bytes);
    assert!(valid_bytes.is_valid());
    assert_eq!(valid_bytes.digest, Some(assembled.digest));
    let truncated = validate_bytes(&assembled.bytes[..assembled.bytes.len() - 1]);
    assert!(!truncated.is_valid());
    assert_eq!(truncated.errors[0].category, ValidationCategory::Decode);
}

#[test]
fn compare_is_deterministic_positional_and_marks_assumed_alignment() {
    let left = Genome {
        genes: vec![
            Gene::new("A", vec![Instruction::encode(Opcode::Halt, 0, 0, 0, 0)])
                .with_priority(1)
                .with_expression_cost(0),
        ],
        constants: vec![Q16_ONE],
        noncoding: vec![1, 2],
        mutator: None,
    };
    let right = Genome {
        genes: vec![
            Gene::new(
                "A2",
                vec![
                    Instruction::encode(Opcode::Inc, 0, 0, 0, 0),
                    Instruction::encode(Opcode::Halt, 0, 0, 0, 0),
                ],
            )
            .with_priority(2)
            .with_expression_cost(10),
            Gene::new("B", vec![Instruction::encode(Opcode::Halt, 0, 0, 0, 0)]),
        ],
        constants: vec![2 * Q16_ONE, 5],
        noncoding: vec![1, 3, 4, 5],
        mutator: None,
    };

    let report = compare(&left, &right).unwrap();
    assert_eq!(report.alignment, AlignmentBasis::AssumedByPosition);
    assert!(report.alignment_is_assumed());
    assert!(!report.alignment.is_confirmed());
    assert!(!report.is_identical());
    assert_eq!(report.left.gene_count, 1);
    assert_eq!(report.right.gene_count, 2);
    assert_eq!(report.genes.len(), 2);

    let modified = &report.genes[0];
    assert_eq!(modified.index, 0);
    assert_eq!(modified.kind, GeneDiffKind::Modified);
    assert!(modified.name_changed);
    assert!(modified.priority_changed);
    assert!(modified.expression_cost_changed);
    assert!(!modified.promoter_changed);
    assert_eq!(modified.instruction_diffs.len(), 2);
    assert_eq!(modified.instruction_diffs[0].pc, 0);
    assert_eq!(
        modified.instruction_diffs[0].kind,
        InstructionChangeKind::Replaced
    );
    assert_eq!(
        modified.instruction_diffs[0].left_opcode,
        Some(Opcode::Halt)
    );
    assert_eq!(
        modified.instruction_diffs[0].right_opcode,
        Some(Opcode::Inc)
    );
    assert_eq!(modified.instruction_diffs[1].pc, 1);
    assert_eq!(
        modified.instruction_diffs[1].kind,
        InstructionChangeKind::Inserted
    );
    assert_eq!(modified.instruction_diffs[1].left, None);

    let added = &report.genes[1];
    assert_eq!(added.kind, GeneDiffKind::Added);
    assert_eq!(added.name_right.as_deref(), Some("B"));
    assert_eq!(added.instruction_diffs.len(), 1);
    assert_eq!(
        added.instruction_diffs[0].kind,
        InstructionChangeKind::Inserted
    );

    assert_eq!(report.constants.len(), 2);
    assert_eq!(report.constants[0].kind, ConstantDiffKind::Changed);
    assert_eq!(report.constants[0].left, Some(Q16_ONE));
    assert_eq!(report.constants[0].right, Some(2 * Q16_ONE));
    assert_eq!(report.constants[1].kind, ConstantDiffKind::Inserted);

    assert!(report.noncoding.changed);
    assert_eq!(report.noncoding.differing_bytes, 1);
    assert_eq!(report.noncoding.bytes_added, 2);
    assert_eq!(report.noncoding.bytes_removed, 0);

    let distance = report.summary.distance;
    assert_eq!(distance.genes_added, 1);
    assert_eq!(distance.genes_removed, 0);
    assert_eq!(distance.genes_modified, 1);
    assert_eq!(distance.instructions_replaced, 1);
    assert_eq!(distance.instructions_inserted, 2);
    assert_eq!(distance.instructions_removed, 0);
    assert_eq!(distance.name_changes, 1);
    assert_eq!(distance.priority_changes, 1);
    assert_eq!(distance.expression_cost_changes, 1);
    assert_eq!(distance.promoter_changes, 0);
    assert_eq!(distance.constant_pool_changes, 2);
    assert_eq!(distance.noncoding_differing_bytes, 1);
    assert_eq!(distance.noncoding_bytes_added, 2);
    assert_eq!(distance.noncoding_bytes_removed, 0);
    assert!(distance.total_feature_changes() > 0);
    assert!(!distance.is_zero());
    assert_eq!(report.summary.gene_diffs, 2);
    assert_eq!(report.summary.metadata_changes, 3);
    assert_eq!(report.summary.constant_diffs, 2);
    assert!(report.summary.noncoding_changed);

    // Swapping sides flips added/removed counters deterministically.
    let reversed = compare(&right, &left).unwrap();
    assert_eq!(reversed.genes[0].kind, GeneDiffKind::Modified);
    assert_eq!(reversed.genes[1].kind, GeneDiffKind::Removed);
    assert_eq!(reversed.summary.distance.genes_removed, 1);
    assert_eq!(reversed.summary.distance.genes_added, 0);
    assert_eq!(reversed.summary.distance.instructions_removed, 2);
    assert_eq!(reversed.summary.distance.instructions_inserted, 0);
    assert_eq!(reversed.noncoding.bytes_removed, 2);
}

#[test]
fn compare_identical_and_bytes_roundtrip() {
    let assembled = assemble(VALID_PROGRAM).unwrap();
    let identical = compare(&assembled.genome, &assembled.genome).unwrap();
    assert!(identical.is_identical());
    assert!(identical.genes.is_empty());
    assert!(identical.constants.is_empty());
    assert!(!identical.noncoding.changed);
    assert!(identical.summary.distance.is_zero());
    assert!(identical.alignment_is_assumed());

    let from_bytes = compare_bytes(&assembled.bytes, &assembled.bytes).unwrap();
    assert_eq!(from_bytes, identical);
    assert_eq!(
        compare_bytes(&assembled.bytes, b"VGEN").unwrap_err(),
        LabError::Genome(vitagene_genome::GenomeError::UnexpectedEof {
            offset: 4,
            needed: 2
        })
    );
}

#[test]
fn draft_revision_compare_reports_structural_delta() {
    let mut lab = GenomeLab::new();
    let first = lab.create_assembly(VALID_PROGRAM).unwrap();
    lab.validate_draft(first.id()).unwrap();
    let second = lab
        .edit_draft(first.id(), first.revision(), modification_program())
        .unwrap();
    lab.validate_draft(first.id()).unwrap();

    let report = lab
        .compare_revisions(first.id(), first.revision(), second.revision())
        .unwrap();
    assert!(!report.is_identical());
    assert!(report.alignment_is_assumed());
    assert!(report.summary.gene_diffs >= 1);
    assert_eq!(report.genes[0].kind, GeneDiffKind::Modified);
    assert_eq!(report.genes[1].kind, GeneDiffKind::Added);
    assert!(report.summary.distance.instructions_replaced >= 1);
    assert!(report.summary.distance.genes_added >= 1);

    let missing = DraftRevision::from_raw(99).unwrap();
    assert_eq!(
        lab.compare_revisions(first.id(), first.revision(), missing)
            .unwrap_err(),
        LabError::UnknownRevision {
            draft_id: first.id(),
            revision: missing,
        }
    );
}

#[test]
fn sandbox_steps_vm_only_and_stops_on_halt() {
    let assembled = genome_assemble(VALID_PROGRAM).unwrap();
    let config = SandboxConfig {
        initial_fuel_raw: DEFAULT_SANDBOX_FUEL_RAW,
        ..SandboxConfig::default()
    };
    let mut sandbox = Sandbox::from_assembly(VALID_PROGRAM, config).unwrap();
    assert_eq!(sandbox.digest(), assemble(VALID_PROGRAM).unwrap().digest);
    assert_eq!(sandbox.canonical_bytes(), assembled.encode().unwrap());

    let mut inputs = SenseInputs::new();
    inputs.set_channel(Channel::Nutrients, 12 * Q16_ONE);
    sandbox.set_inputs(inputs);
    assert_eq!(
        sandbox.snapshot().unavailable,
        SandboxUnavailable::default()
    );
    assert!(!sandbox.snapshot().unavailable.world_state.reason.is_empty());
    assert!(
        !sandbox
            .snapshot()
            .unavailable
            .action_resolution
            .reason
            .is_empty()
    );
    assert!(
        !sandbox
            .snapshot()
            .unavailable
            .live_sensors
            .reason
            .is_empty()
    );

    let first = sandbox.step_instruction().unwrap();
    assert_eq!(first.steps_taken, 1);
    assert!(first.outcome.executed);
    assert_eq!(first.outcome.opcode, Some(Opcode::Sense));
    assert_eq!(first.outcome.gene_activated, Some(0));
    assert_eq!(first.outcome.reg_write, Some((0, 12 * Q16_ONE)));
    assert!(!first.is_stopped());
    assert_eq!(first.stop_reason, None);

    let second = sandbox.step_instruction().unwrap();
    assert!(second.outcome.executed);
    assert_eq!(second.outcome.opcode, Some(Opcode::Thrust));
    assert_eq!(
        second.action(),
        Some(vitagene_genevm::ActionIntent::Thrust {
            force: 12 * Q16_ONE
        })
    );
    assert_eq!(sandbox.actions().len(), 1);
    assert_eq!(second.total_actions, 1);
    assert_eq!(second.stop_reason, None);

    let third = sandbox.step_instruction().unwrap();
    assert!(third.outcome.executed);
    assert_eq!(third.outcome.opcode, Some(Opcode::Halt));
    assert!(third.outcome.tick_finished);
    assert_eq!(third.stop_reason, Some(SandboxStopReason::Halted));
    assert!(third.is_stopped());

    let snapshot = sandbox.snapshot();
    assert_eq!(snapshot.steps_taken, 3);
    assert_eq!(snapshot.stop_reason, Some(SandboxStopReason::Halted));
    assert_eq!(snapshot.state.tick, 1);
    assert!(snapshot.state.halted);
    assert_eq!(snapshot.registers[0], 12 * Q16_ONE);
    assert_eq!(snapshot.memory, sandbox.state().memory);
    assert_eq!(snapshot.flags, sandbox.state().flags);
    assert_eq!(snapshot.fuel_raw, sandbox.state().fuel);
    assert_eq!(snapshot.trace.len(), 3);
    assert_eq!(snapshot.trace_capacity, sandbox.trace().capacity());
    assert_eq!(snapshot.trace_dropped, 0);
    assert_eq!(snapshot.actions.len(), 1);
    assert_eq!(snapshot.pending_actions.len(), 1);
    assert_eq!(snapshot.unavailable, SandboxUnavailable::default());

    // Stepping a stopped sandbox is an explicit typed error.
    assert_eq!(
        sandbox.step_instruction().unwrap_err(),
        SandboxError::Stopped(SandboxStopReason::Halted)
    );

    // Reset restores a fresh, deterministically identical run.
    sandbox.reset();
    assert_eq!(sandbox.steps_taken(), 0);
    assert_eq!(sandbox.stop_reason(), None);
    assert!(sandbox.actions().is_empty());
    let r1 = sandbox.step_instruction().unwrap();
    let r2 = sandbox.step_instruction().unwrap();
    let r3 = sandbox.step_instruction().unwrap();
    assert_eq!(
        (r1.stop_reason, r2.stop_reason, r3.stop_reason),
        (None, None, Some(SandboxStopReason::Halted))
    );
    assert_eq!(sandbox.snapshot(), snapshot);
}

#[test]
fn sandbox_is_deterministic_across_independent_instances_and_trace_is_bounded() {
    let mut config = SandboxConfig::default();
    config.vm_config.trace_capacity = 1;
    let mut a = Sandbox::from_assembly(VALID_PROGRAM, config.clone()).unwrap();

    let mut b = Sandbox::from_assembly(VALID_PROGRAM, config).unwrap();
    let mut inputs = SenseInputs::new();
    inputs.set_channel(Channel::Nutrients, 7 * Q16_ONE);
    a.set_inputs(inputs.clone());
    b.set_inputs(inputs);

    for _ in 0..3 {
        let sa = a.step_instruction().unwrap();
        let sb = b.step_instruction().unwrap();
        assert_eq!(sa, sb);
    }
    let snap_a = a.snapshot();
    let snap_b = b.snapshot();
    assert_eq!(snap_a, snap_b);
    assert_eq!(snap_a.trace.len(), 1);
    assert_eq!(snap_a.trace_dropped, 2);
    assert_eq!(snap_a.trace[0].opcode, Some(Opcode::Halt));
    assert_eq!(snap_a.stop_reason, Some(SandboxStopReason::Halted));
    // The built-in conformance test does not depend on the sandbox.
    assert_eq!(a.genome(), b.genome());
}

#[test]
fn sandbox_stop_reasons_fuel_budget_fault_and_step_limit() {
    let assembled = genome_assemble(VALID_PROGRAM).unwrap();
    let vm_config = VmConfig::default();
    let activation = vm_config.gene_activation_cost(&assembled.genes[0]);
    let sense_cost = vm_config.opcode_cost_for(Opcode::Sense);

    // Fuel exhaustion before THRUST.
    let fuel_cfg = SandboxConfig {
        initial_fuel_raw: activation + sense_cost,
        ..SandboxConfig::default()
    };
    let mut fuel = Sandbox::from_assembly(VALID_PROGRAM, fuel_cfg).unwrap();
    let step1 = fuel.step_instruction().unwrap();
    assert!(step1.outcome.executed);
    assert_eq!(step1.stop_reason, None);
    assert_eq!(fuel.state().fuel, 0);
    let step2 = fuel.step_instruction().unwrap();
    assert!(!step2.outcome.executed);
    assert!(step2.outcome.tick_finished);
    assert_eq!(step2.stop_reason, Some(SandboxStopReason::OutOfFuel));
    assert_eq!(fuel.state().fuel, 0);

    // Per-tick instruction budget exhaustion.
    let mut budget_cfg = SandboxConfig::default();
    budget_cfg.vm_config.instructions_per_tick = 1;
    let mut budget = Sandbox::from_assembly(VALID_PROGRAM, budget_cfg).unwrap();
    let budget_step = budget.step_instruction().unwrap();
    assert!(budget_step.outcome.executed);
    assert_eq!(budget_step.outcome.opcode, Some(Opcode::Sense));
    assert!(budget_step.outcome.tick_finished);
    assert_eq!(
        budget_step.stop_reason,
        Some(SandboxStopReason::BudgetExhausted)
    );
    assert!(budget.is_stopped());

    // Sandbox step limit.
    let steps_cfg = SandboxConfig {
        max_steps: 1,
        ..SandboxConfig::default()
    };
    let mut steps = Sandbox::from_assembly(VALID_PROGRAM, steps_cfg).unwrap();
    let step = steps.step_instruction().unwrap();
    assert!(step.outcome.executed);
    assert_eq!(step.stop_reason, Some(SandboxStopReason::StepLimitReached));
    assert_eq!(
        steps.step_instruction().unwrap_err(),
        SandboxError::Stopped(SandboxStopReason::StepLimitReached)
    );

    // Runtime fault limit uses the real VM FaultKind, separate from validation.
    let unknown_src = "GENE Raw\n    .word 0xFFFFFFFF\n    HALT\nEND\n";
    let report = validate_source(unknown_src);
    assert!(report.is_valid());
    assert!(
        report
            .warnings
            .iter()
            .any(|i| i.category == ValidationCategory::Opcodes)
    );
    let fault_cfg = SandboxConfig {
        fault_limit: Some(1),
        ..SandboxConfig::default()
    };
    let mut faulted = Sandbox::from_assembly(unknown_src, fault_cfg).unwrap();
    let fault_step = faulted.step_instruction().unwrap();
    assert!(fault_step.outcome.executed);
    assert!(fault_step.outcome.fault);
    assert_eq!(fault_step.outcome.opcode, None);
    assert_eq!(faulted.state().last_fault, Some(FaultKind::UnknownOpcode));
    assert_eq!(faulted.state().faults, 1);
    assert_eq!(
        fault_step.stop_reason,
        Some(SandboxStopReason::FaultLimitReached)
    );
}

#[test]
fn sandbox_validation_and_configuration_errors_are_typed() {
    let zero_steps = SandboxConfig {
        max_steps: 0,
        ..SandboxConfig::default()
    };
    assert_eq!(
        Sandbox::from_assembly(VALID_PROGRAM, zero_steps).unwrap_err(),
        SandboxError::ZeroStepLimit
    );

    let negative_fuel = SandboxConfig {
        initial_fuel_raw: -1,
        ..SandboxConfig::default()
    };
    assert_eq!(
        Sandbox::from_assembly(VALID_PROGRAM, negative_fuel).unwrap_err(),
        SandboxError::NegativeFuel(-1)
    );

    let zero_fault = SandboxConfig {
        fault_limit: Some(0),
        ..SandboxConfig::default()
    };
    assert_eq!(
        Sandbox::from_assembly(VALID_PROGRAM, zero_fault).unwrap_err(),
        SandboxError::ZeroFaultLimit
    );

    assert!(matches!(
        Sandbox::from_assembly(INVALID_PROGRAM, SandboxConfig::default()),
        Err(SandboxError::Source(LabError::Assembly(_)))
    ));

    let assembled = assemble(VALID_PROGRAM).unwrap();
    let mut trailing = assembled.bytes.clone();
    trailing.push(0);
    assert!(matches!(
        Sandbox::from_bytes(&trailing, SandboxConfig::default()),
        Err(SandboxError::Genome(_))
    ));
    assert!(matches!(
        Sandbox::from_bytes(&[0u8; 2], SandboxConfig::default()),
        Err(SandboxError::Genome(_))
    ));

    let from_bytes = Sandbox::from_bytes(&assembled.bytes, SandboxConfig::default()).unwrap();
    assert_eq!(from_bytes.digest(), assembled.digest);
    assert_eq!(from_bytes.state().fuel, DEFAULT_SANDBOX_FUEL_RAW);

    let from_source = Sandbox::from_source(
        &DraftSource::Assembly(VALID_PROGRAM.to_string()),
        SandboxConfig::default(),
    )
    .unwrap();
    assert_eq!(from_source.snapshot().state, from_bytes.snapshot().state);

    let draft_from_genome = DraftSource::Genome(assembled.genome.clone());
    let from_genome = Sandbox::from_source(&draft_from_genome, SandboxConfig::default()).unwrap();
    assert_eq!(from_genome.digest(), assembled.digest);
}

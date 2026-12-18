//! Deterministic ISA v1 conformance harness.
//!
//! Each case is an independent normative fixture that exercises the public
//! `vitagene-genome` decoder/assembler and `vitagene-genevm` VM against
//! hard-coded expected values. Expected values are taken from the ISA/VM
//! contract (ADR-0006, ADR-0007, ADR-0009, docs/04), not from running the
//! implementation. A case whose expected behavior is not pinned down by the
//! normative documents returns [`ConformanceStatus::SpecGap`] with a concrete
//! question instead of asserting a guess.

use std::fmt;

use vitagene_genome::{
    Channel, Gene, Genome, ISA_VERSION, Instruction, MEMORY_BYTES, MEMORY_WORDS, OPCODE_COUNT,
    Opcode, Q16_ONE, REGISTER_COUNT, ScanChannel, assemble, opcode_descriptors,
};

use crate::config::{
    DEFAULT_INSTRUCTIONS_PER_TICK, DEFAULT_MAX_ACTIONS_PER_TICK, DEFAULT_TRACE_CAPACITY, U_RAW,
    VmConfig, default_opcode_cost_u,
};
use crate::inputs::{ActionIntent, CellActions, SenseInputs};
use crate::state::{FaultKind, NO_GENE};
use crate::vm::{Breakpoint, GeneVm, StopReason};

/// Outcome of one conformance case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConformanceStatus {
    /// Implementation matches the hard-coded normative expectation.
    Pass,
    /// Implementation diverges from the normative expectation.
    Fail {
        /// Expected behavior (with a short description).
        expected: String,
        /// Observed behavior (with a short description).
        actual: String,
    },
    /// Specification does not pin down the behavior; a decision is required.
    SpecGap {
        /// Concrete question to resolve before this case can assert a verdict.
        question: String,
    },
}

impl ConformanceStatus {
    /// Convenience constructor for [`ConformanceStatus::Fail`].
    pub fn fail(expected: impl Into<String>, actual: impl Into<String>) -> Self {
        Self::Fail {
            expected: expected.into(),
            actual: actual.into(),
        }
    }

    /// Convenience constructor for [`ConformanceStatus::SpecGap`].
    pub fn spec_gap(question: impl Into<String>) -> Self {
        Self::SpecGap {
            question: question.into(),
        }
    }

    /// True for [`ConformanceStatus::Pass`].
    pub const fn is_pass(&self) -> bool {
        matches!(self, Self::Pass)
    }

    /// Stable short status label (`PASS`, `FAIL`, `SPEC_GAP`).
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Fail { .. } => "FAIL",
            Self::SpecGap { .. } => "SPEC_GAP",
        }
    }
}

/// One executable conformance case definition.
#[derive(Clone, Copy)]
pub struct ConformanceCase {
    /// Stable unique case id.
    pub id: &'static str,
    /// Short description of the checked contract.
    pub description: &'static str,
    /// Deterministic fixture runner.
    pub runner: fn() -> ConformanceStatus,
}

impl ConformanceCase {
    /// Create a case definition.
    pub const fn new(
        id: &'static str,
        description: &'static str,
        runner: fn() -> ConformanceStatus,
    ) -> Self {
        Self {
            id,
            description,
            runner,
        }
    }
}

/// Result of running one case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConformanceRow {
    /// Stable unique case id.
    pub id: &'static str,
    /// Short description of the checked contract.
    pub description: &'static str,
    /// Case outcome.
    pub status: ConformanceStatus,
}

/// Aggregate counts for a conformance run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConformanceSummary {
    /// Total number of cases run.
    pub total: usize,
    /// Cases that passed.
    pub passed: usize,
    /// Cases that failed.
    pub failed: usize,
    /// Cases reported as specification gaps (not failures).
    pub spec_gaps: usize,
}

/// Complete deterministic conformance report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConformanceReport {
    /// One row per case in definition order.
    pub rows: Vec<ConformanceRow>,
    /// Aggregate counts.
    pub summary: ConformanceSummary,
}

impl ConformanceReport {
    /// True when no case failed (specification gaps do not fail the run).
    pub const fn is_ok(&self) -> bool {
        self.summary.failed == 0
    }

    /// Iterate over failed rows.
    pub fn failed_rows(&self) -> impl Iterator<Item = &ConformanceRow> {
        self.rows
            .iter()
            .filter(|row| matches!(row.status, ConformanceStatus::Fail { .. }))
    }

    /// Iterate over specification-gap rows.
    pub fn spec_gap_rows(&self) -> impl Iterator<Item = &ConformanceRow> {
        self.rows
            .iter()
            .filter(|row| matches!(row.status, ConformanceStatus::SpecGap { .. }))
    }

    /// One-line machine-friendly summary.
    pub fn summary_line(&self) -> String {
        format!(
            "conformance: {} total, {} pass, {} fail, {} spec_gap",
            self.summary.total, self.summary.passed, self.summary.failed, self.summary.spec_gaps
        )
    }
}

fn finish(result: Result<(), ConformanceStatus>) -> ConformanceStatus {
    match result {
        Ok(()) => ConformanceStatus::Pass,
        Err(status) => status,
    }
}

macro_rules! case_fn {
    ($name:ident, $body:block) => {
        fn $name() -> ConformanceStatus {
            fn inner() -> Result<(), ConformanceStatus> $body
            finish(inner())
        }
    };
}

fn check<T: PartialEq + fmt::Debug>(
    label: &str,
    expected: T,
    actual: T,
) -> Result<(), ConformanceStatus> {
    if expected == actual {
        Ok(())
    } else {
        Err(ConformanceStatus::fail(
            format!("{label}: {expected:?}"),
            format!("{label}: {actual:?}"),
        ))
    }
}

macro_rules! ensure {
    ($label:expr, $expected:expr, $actual:expr) => {
        check($label, $expected, $actual)?
    };
}

fn assemble_ok(source: &str) -> Result<Genome, ConformanceStatus> {
    assemble(source).map_err(|err| {
        ConformanceStatus::fail(
            format!("valid fixture assembly ({source:?})"),
            format!("AsmError: {err}"),
        )
    })
}

fn raw_gene(name: &str, instructions: Vec<Instruction>) -> Genome {
    Genome::new(vec![Gene::new(name, instructions)])
}

// ---------------------------------------------------------------------------
// Encoding and decoding
// ---------------------------------------------------------------------------

case_fn!(case_encoding_word_layout, {
    // Layout: opcode[31:26] | rd[25:22] | ra[21:18] | rb[17:14] | imm14[13:0].
    // ADD opcode=0, rd=1, ra=2, rb=3 -> 0x0048_C000.
    let add = Instruction::encode(Opcode::Add, 1, 2, 3, 0);
    ensure!("ADD word", 0x0048_C000u32, add.word());
    ensure!("ADD opcode", Some(Opcode::Add), add.opcode());
    ensure!("ADD rd", 1u8, add.rd());
    ensure!("ADD ra", 2u8, add.ra());
    ensure!("ADD rb", 3u8, add.rb());
    ensure!("ADD imm14", 0i16, add.imm14());

    // HALT opcode=16 -> 0x4000_0000.
    let halt = Instruction::encode(Opcode::Halt, 0, 0, 0, 0);
    ensure!("HALT word", 0x4000_0000u32, halt.word());

    // JMP opcode=10, imm=-1 -> 10<<26 | 0x3FFF = 0x2800_3FFF.
    let jmp = Instruction::encode(Opcode::Jmp, 0, 0, 0, -1);
    ensure!("JMP -1 word", 0x2800_3FFFu32, jmp.word());
    ensure!("JMP -1 signed imm", -1i16, jmp.imm14());
    ensure!("JMP -1 raw imm", 0x3FFFu16, jmp.imm14_raw());

    // EXPRESS opcode=37, unsigned imm=0x3FFF -> 0x9400_3FFF (signed reads -1).
    let express = Instruction::encode_unsigned(Opcode::Express, 0, 0, 0, 0x3FFF);
    ensure!("EXPRESS word", 0x9400_3FFFu32, express.word());
    ensure!("EXPRESS opcode", Some(Opcode::Express), express.opcode());
    ensure!("EXPRESS raw imm", 0x3FFFu16, express.imm14_raw());
    ensure!("EXPRESS signed imm", -1i16, express.imm14());

    // Unknown opcode 63 is preserved bit-for-bit.
    let unknown = Instruction::from_word(0xFFFF_FFFF);
    ensure!("unknown raw opcode", 63u8, unknown.raw_opcode());
    ensure!("unknown decoded opcode", None, unknown.opcode());
    ensure!("unknown word preserved", 0xFFFF_FFFFu32, unknown.word());
    ensure!("unknown rd", 15u8, unknown.rd());
    ensure!("unknown ra", 15u8, unknown.ra());
    ensure!("unknown rb", 15u8, unknown.rb());
    ensure!("unknown imm", -1i16, unknown.imm14());

    // Relative jump helpers: target = pc + 1 + imm.
    ensure!("jump offset", Some(-5i16), Instruction::jump_offset(5, 1));
    let jump = Instruction::from_word(jmp.word());
    ensure!("jump target", Some(4usize), jump.jump_target(4, 8));
    ensure!(
        "jump target self loop",
        Some(0usize),
        jump.jump_target(0, 1)
    );
    ensure!("jump target out of range", None, jump.jump_target(0, 0));
    Ok(())
});

case_fn!(case_encoding_load_store_words, {
    // LOAD opcode=17 (0x11): rd=3, ra=2, rb(0), imm=4 -> 0x44C8_0004.
    let load = Instruction::encode(Opcode::Load, 3, 2, 0, 4);
    ensure!("LOAD mode0 word", 0x44C8_0004u32, load.word());
    ensure!("LOAD mode0 opcode", Some(Opcode::Load), load.opcode());
    ensure!("LOAD mode0 rd", 3u8, load.rd());
    ensure!("LOAD mode0 ra", 2u8, load.ra());
    ensure!("LOAD mode0 rb", 0u8, load.rb());
    ensure!("LOAD mode0 imm", 4i16, load.imm14());

    // LOAD mode 1 (pool): rd=1, rb=1, unsigned imm=5 -> 0x4440_4005.
    let pool = Instruction::encode_unsigned(Opcode::Load, 1, 0, 1, 5);
    ensure!("LOAD pool word", 0x4440_4005u32, pool.word());
    ensure!("LOAD pool rb", 1u8, pool.rb());
    ensure!("LOAD pool index", 5u16, pool.imm14_raw());

    // LOAD mode 2 (immediate): rd=1, rb=2, imm=-7 -> 0x4440_BFF9.
    let imm = Instruction::encode(Opcode::Load, 1, 0, 2, -7);
    ensure!("LOAD imm word", 0x4440_BFF9u32, imm.word());
    ensure!("LOAD imm rb", 2u8, imm.rb());
    ensure!("LOAD imm value", -7i16, imm.imm14());

    // STORE opcode=18 (0x12): rd=1, ra=2, rb=0, imm=4 -> 0x4848_0004.
    let store = Instruction::encode(Opcode::Store, 1, 2, 0, 4);
    ensure!("STORE word", 0x4848_0004u32, store.word());
    ensure!("STORE opcode", Some(Opcode::Store), store.opcode());
    ensure!("STORE rd", 1u8, store.rd());
    ensure!("STORE ra", 2u8, store.ra());
    ensure!("STORE rb", 0u8, store.rb());
    ensure!("STORE imm", 4i16, store.imm14());
    Ok(())
});

// ---------------------------------------------------------------------------
// Arithmetic
// ---------------------------------------------------------------------------

case_fn!(case_constants_and_add_q16, {
    let genome = assemble_ok(
        r#"
CONST 1.5
GENE G
    LOAD R1, POOL[0]
    LOAD R2, #3
    ADD R3, R1, R2
    HALT
END
"#,
    )?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 100 * Q16_ONE);
    let mut actions = CellActions::new();
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut actions);
    ensure!("stop reason", StopReason::AllGenesDone, report.stop_reason);
    ensure!("executed", 4u32, report.executed_instructions);
    ensure!("faults", 0u32, report.faults);
    ensure!("R1 1.5", 98_304i32, vm.state.register(1));
    ensure!("R2 3.0", 196_608i32, vm.state.register(2));
    ensure!("R3 4.5", 294_912i32, vm.state.register(3));
    // 1u activation + 2u LOAD + 2u LOAD + 1u ADD + 1u HALT = 7u.
    ensure!("expression fuel", 256i32, report.expression_fuel_spent);
    ensure!("instruction fuel", 1_536i32, report.instruction_fuel_spent);
    ensure!("remaining fuel", 6_551_808i32, report.fuel_remaining);
    ensure!("actions empty", true, actions.is_empty());
    Ok(())
});

case_fn!(case_arithmetic_sub_min_max, {
    let genome = assemble_ok(
        r#"
GENE G
    LOAD R0, #10
    LOAD R1, #3
    SUB R2, R0, R1
    MIN R3, R0, R1
    MAX R4, R0, R1
    SUB R5, R1, R0
    HALT
END
"#,
    )?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    ensure!("faults", 0u32, report.faults);
    ensure!("SUB positive", 458_752i32, vm.state.register(2));
    ensure!("MIN", 196_608i32, vm.state.register(3));
    ensure!("MAX", 655_360i32, vm.state.register(4));
    ensure!("SUB negative", -458_752i32, vm.state.register(5));
    Ok(())
});

case_fn!(case_logic_and_or_not, {
    let genome = assemble_ok(
        r#"
GENE G
    LOAD R0, #10
    LOAD R1, #3
    AND R2, R0, R1
    OR R3, R0, R1
    NOT R4, R0
    HALT
END
"#,
    )?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    ensure!("faults", 0u32, report.faults);
    // 0x000A_0000 & 0x0003_0000 = 0x0002_0000; | = 0x000B_0000.
    ensure!("AND", 131_072i32, vm.state.register(2));
    ensure!("OR", 720_896i32, vm.state.register(3));
    ensure!("NOT", -655_361i32, vm.state.register(4));
    ensure!("flags untouched eq", false, vm.state.flags.eq);
    ensure!("flags untouched lt", false, vm.state.flags.lt);
    ensure!("flags untouched gt", false, vm.state.flags.gt);
    Ok(())
});

case_fn!(case_mul_rounding_ties, {
    let genome = assemble_ok(
        r#"
GENE Mul
    MUL R10, R0, R1
    MUL R11, R2, R1
    MUL R12, R0, R3
    MUL R13, R5, R1
    MUL R14, R6, R1
    HALT
END
"#,
    )?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    // Raw Q16.16: R1 = 0.5, R3 = 0.4999847412109375 (32767 raw).
    vm.state.set_register(0, 1);
    vm.state.set_register(1, 32_768);
    vm.state.set_register(2, -1);
    vm.state.set_register(3, 32_767);
    vm.state.set_register(5, 3);
    vm.state.set_register(6, -3);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    ensure!("faults", 0u32, report.faults);
    ensure!("+0.5 LSB tie away", 1i32, vm.state.register(10));
    ensure!("-0.5 LSB tie away", -1i32, vm.state.register(11));
    ensure!("just below half", 0i32, vm.state.register(12));
    ensure!("+1.5 rounds to +2", 2i32, vm.state.register(13));
    ensure!("-1.5 rounds to -2", -2i32, vm.state.register(14));
    Ok(())
});

case_fn!(case_mul_saturation, {
    let genome = assemble_ok(
        r#"
GENE MulSat
    MUL R2, R0, R1
    MUL R3, R3, R1
    HALT
END
"#,
    )?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    vm.state.set_register(0, i32::MAX);
    vm.state.set_register(1, 131_072); // 2.0
    vm.state.set_register(3, i32::MIN);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    ensure!("faults", 0u32, report.faults);
    ensure!("positive saturation", i32::MAX, vm.state.register(2));
    ensure!("negative saturation", i32::MIN, vm.state.register(3));
    Ok(())
});

case_fn!(case_div_truncation_negative, {
    let genome = assemble_ok(
        r#"
GENE Div
    DIV R2, R0, R1
    DIV R3, R4, R1
    DIV R5, R6, R7
    DIV R8, R6, R9
    HALT
END
"#,
    )?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    vm.state.set_register(0, 655_360); // 10.0
    vm.state.set_register(1, 196_608); // 3.0
    vm.state.set_register(4, -65_536); // -1.0
    vm.state.set_register(6, 458_752); // 7.0
    vm.state.set_register(7, 131_072); // 2.0
    vm.state.set_register(9, -131_072); // -2.0
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    ensure!("faults", 0u32, report.faults);
    ensure!("10/3 truncated", 218_453i32, vm.state.register(2));
    ensure!(
        "-1/3 truncated toward zero",
        -21_845i32,
        vm.state.register(3)
    );
    ensure!("7/2 exact", 229_376i32, vm.state.register(5));
    ensure!("7/-2 exact", -229_376i32, vm.state.register(8));
    Ok(())
});

case_fn!(case_div_saturation, {
    let genome = assemble_ok(
        r#"
GENE DivSat
    DIV R5, R3, R4
    DIV R6, R3, R9
    DIV R7, R10, R9
    DIV R8, R3, R11
    HALT
END
"#,
    )?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    vm.state.set_register(3, i32::MIN);
    vm.state.set_register(4, -1); // raw -1
    vm.state.set_register(9, 1); // raw +1
    vm.state.set_register(10, i32::MAX);
    vm.state.set_register(11, -65_536); // -1.0
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    ensure!("faults", 0u32, report.faults);
    ensure!("MIN / -1 raw", i32::MAX, vm.state.register(5));
    ensure!("MIN / +1 raw", i32::MIN, vm.state.register(6));
    ensure!("MAX / +1 raw", i32::MAX, vm.state.register(7));
    ensure!("MIN / -1.0", i32::MAX, vm.state.register(8));
    Ok(())
});

case_fn!(case_div_by_zero_fault, {
    let genome = assemble_ok(
        r#"
GENE G
    DIV R3, R1, R2
    HALT
END
"#,
    )?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    vm.state.set_register(1, 524_288); // 8.0
    vm.state.set_register(2, 0);
    vm.state.set_register(3, 7);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    ensure!("stop reason", StopReason::AllGenesDone, report.stop_reason);
    ensure!("executed", 2u32, report.executed_instructions);
    ensure!("fault count", 1u32, report.faults);
    ensure!("state fault count", 1u32, vm.state.faults);
    ensure!(
        "last fault",
        Some(FaultKind::DivisionByZero),
        vm.state.last_fault
    );
    ensure!("DIV0 writes zero", 0i32, vm.state.register(3));
    // 1u activation + 3u DIV + 1u HALT = 5u = 1280 raw.
    ensure!("total fuel", 1_280i32, report.total_fuel_spent);
    ensure!("remaining fuel", 654_080i32, report.fuel_remaining);
    ensure!("trace len", 2usize, vm.trace.len());
    let first = vm.trace.get(0).cloned();
    ensure!(
        "DIV trace fault",
        Some((true, Some(FaultKind::DivisionByZero), -768i32)),
        first.map(|ev| (ev.fault, ev.fault_kind, ev.fuel_delta))
    );
    Ok(())
});

// ---------------------------------------------------------------------------
// Flags, branches, loops and control flow
// ---------------------------------------------------------------------------

case_fn!(case_cmp_jumps_eq_ne, {
    let genome = assemble_ok(
        r#"
GENE G
    LOAD R0, #5
    LOAD R1, #5
    CMP R0, R1
    JEQ EqTaken
    LOAD R2, #99
EqTaken:
    JNE Bad
    LOAD R2, #2
    CMP R1, R0
    JLT Bad
    LOAD R3, #3
    JMP End
Bad:
    LOAD R2, #99
End:
    HALT
END
"#,
    )?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    ensure!("faults", 0u32, report.faults);
    ensure!("JEQ/JNE path R2", 131_072i32, vm.state.register(2));
    ensure!("skipped branch R3", 196_608i32, vm.state.register(3));
    ensure!("flags eq", true, vm.state.flags.eq);
    ensure!("flags lt", false, vm.state.flags.lt);
    ensure!("flags gt", false, vm.state.flags.gt);
    Ok(())
});

case_fn!(case_cmp_jumps_lt_ge, {
    let genome = assemble_ok(
        r#"
GENE G
    LOAD R0, #2
    LOAD R1, #5
    CMP R0, R1
    JLT LtOk
    LOAD R2, #99
LtOk:
    JGE Bad
    LOAD R3, #3
    CMP R1, R0
    JGE GeOk
    LOAD R4, #99
GeOk:
    JLT Bad
    LOAD R5, #5
    JMP End
Bad:
    LOAD R6, #99
End:
    HALT
END
"#,
    )?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    ensure!("faults", 0u32, report.faults);
    ensure!("wrong branch R2", 0i32, vm.state.register(2));
    ensure!("JLT taken R3", 196_608i32, vm.state.register(3));
    ensure!("wrong branch R4", 0i32, vm.state.register(4));
    ensure!("JGE taken R5", 327_680i32, vm.state.register(5));
    ensure!("wrong branch R6", 0i32, vm.state.register(6));
    ensure!("flags lt", false, vm.state.flags.lt);
    ensure!("flags eq", false, vm.state.flags.eq);
    ensure!("flags gt", true, vm.state.flags.gt);
    Ok(())
});

case_fn!(case_jmp_back_loop, {
    let genome = assemble_ok(
        r#"
GENE Loop
    LOAD R0, #0
    LOAD R1, #5
Loop:
    INC R0, R0
    CMP R0, R1
    JGE Done
    JMP Loop
Done:
    HALT
END
"#,
    )?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 100 * Q16_ONE);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    ensure!("stop reason", StopReason::AllGenesDone, report.stop_reason);
    ensure!("faults", 0u32, report.faults);
    ensure!("executed", 22u32, report.executed_instructions);
    ensure!("counter", 327_680i32, vm.state.register(0));
    ensure!("limit", 327_680i32, vm.state.register(1));
    ensure!("genes halted", vec![0u16], report.genes_halted);
    // 1u activation + 22 instructions (20 at 1u, two LOAD at 2u) = 25u = 6400 raw.
    ensure!("total fuel", 6_400i32, report.total_fuel_spent);
    ensure!("remaining fuel", 6_547_200i32, report.fuel_remaining);
    Ok(())
});

case_fn!(case_budget_32_loop_stop, {
    let genome = assemble_ok(
        r#"
GENE Loop
Loop:
    JMP Loop
END
"#,
    )?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    let mut actions = CellActions::new();
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut actions);
    ensure!(
        "stop reason",
        StopReason::BudgetExhausted,
        report.stop_reason
    );
    ensure!("tick 1", 1u64, report.tick);
    ensure!("executed", 32u32, report.executed_instructions);
    ensure!("expression fuel", 256i32, report.expression_fuel_spent);
    ensure!("instruction fuel", 8_192i32, report.instruction_fuel_spent);
    ensure!("total fuel", 8_448i32, report.total_fuel_spent);
    ensure!("remaining after tick 1", 646_912i32, report.fuel_remaining);
    ensure!("genes activated", vec![0u16], report.genes_activated);
    ensure!("genes halted", Vec::<u16>::new(), report.genes_halted);
    ensure!("active gene cleared", NO_GENE, vm.state.active_gene);
    ensure!("ip reset", 0u32, vm.state.ip);
    ensure!("halted true at tick end", true, vm.state.halted);

    let report2 = vm.run_tick(&genome, &SenseInputs::new(), &mut actions);
    ensure!("tick 2", 2u64, report2.tick);
    ensure!("executed tick 2", 32u32, report2.executed_instructions);
    ensure!("total fuel tick 2", 8_448i32, report2.total_fuel_spent);
    ensure!("remaining after tick 2", 638_464i32, report2.fuel_remaining);
    Ok(())
});

case_fn!(case_invalid_jump_fault, {
    let genome = raw_gene(
        "Jumps",
        vec![
            // 0: JEQ with eq=false -> not taken, invalid target not validated.
            Instruction::encode(Opcode::Jeq, 0, 0, 0, 50),
            // 1: JMP +50 -> target 52 out of range -> fault, fall through.
            Instruction::encode(Opcode::Jmp, 0, 0, 0, 50),
            // 2: JMP -5 -> target -2 out of range -> fault, fall through.
            Instruction::encode(Opcode::Jmp, 0, 0, 0, -5),
            // 3: CMP R0, R1 (both zero) -> eq=true.
            Instruction::encode(Opcode::Cmp, 0, 0, 1, 0),
            // 4: JEQ +50 taken -> invalid target -> fault, fall through.
            Instruction::encode(Opcode::Jeq, 0, 0, 0, 50),
            // 5: HALT.
            Instruction::encode(Opcode::Halt, 0, 0, 0, 0),
        ],
    );
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    ensure!("stop reason", StopReason::AllGenesDone, report.stop_reason);
    ensure!("executed", 6u32, report.executed_instructions);
    ensure!("faults", 3u32, report.faults);
    ensure!("state faults", 3u32, vm.state.faults);
    ensure!(
        "last fault",
        Some(FaultKind::InvalidJump),
        vm.state.last_fault
    );
    ensure!("total fuel", 1_792i32, report.total_fuel_spent);
    let ips: Vec<u32> = vm.trace.iter().map(|ev| ev.ip).collect();
    ensure!("sequential ips", vec![0, 1, 2, 3, 4, 5], ips);
    let kinds: Vec<Option<FaultKind>> = vm.trace.iter().map(|ev| ev.fault_kind).collect();
    ensure!(
        "fault kinds",
        vec![
            None,
            Some(FaultKind::InvalidJump),
            Some(FaultKind::InvalidJump),
            None,
            Some(FaultKind::InvalidJump),
            None,
        ],
        kinds
    );
    Ok(())
});

case_fn!(case_skip_semantics, {
    let genome = assemble_ok(
        r#"
GENE G
    SKIP
    LOAD R0, #99
    LOAD R1, #1
    HALT
END
"#,
    )?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    ensure!("faults", 0u32, report.faults);
    ensure!("executed", 3u32, report.executed_instructions);
    ensure!("skipped instruction R0", 0i32, vm.state.register(0));
    ensure!("after skipped R1", 65_536i32, vm.state.register(1));
    ensure!("total fuel", 1_280i32, report.total_fuel_spent);

    // SKIP as the last instruction ends the gene normally (clamped to len).
    let tail = assemble_ok("GENE G\n    SKIP\nEND\n")?;
    let mut tail_vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    let tail_report = tail_vm.run_tick(&tail, &SenseInputs::new(), &mut CellActions::new());
    ensure!(
        "tail stop reason",
        StopReason::AllGenesDone,
        tail_report.stop_reason
    );
    ensure!("tail executed", 1u32, tail_report.executed_instructions);
    ensure!("tail faults", 0u32, tail_report.faults);
    ensure!(
        "tail halted list",
        Vec::<u16>::new(),
        tail_report.genes_halted
    );
    ensure!("tail total fuel", 512i32, tail_report.total_fuel_spent);
    Ok(())
});

case_fn!(case_halt_current_gene_only, {
    let genome = assemble_ok(
        r#"
GENE First
    LOAD R0, #1
    HALT
    LOAD R0, #99
END
GENE Second
    LOAD R1, #2
    HALT
END
"#,
    )?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 100 * Q16_ONE);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    ensure!("stop reason", StopReason::AllGenesDone, report.stop_reason);
    ensure!("faults", 0u32, report.faults);
    ensure!("executed", 4u32, report.executed_instructions);
    ensure!("activated", vec![0u16, 1], report.genes_activated);
    ensure!("halted", vec![0u16, 1], report.genes_halted);
    ensure!("first gene R0", 65_536i32, vm.state.register(0));
    ensure!("second gene R1", 131_072i32, vm.state.register(1));
    // 2u activation + (2+1+2+1)u instructions = 8u = 2048 raw.
    ensure!("total fuel", 2_048i32, report.total_fuel_spent);
    ensure!("remaining fuel", 6_551_552i32, report.fuel_remaining);
    Ok(())
});

// ---------------------------------------------------------------------------
// Memory
// ---------------------------------------------------------------------------

case_fn!(case_last_ram_word_store_load, {
    let genome = assemble_ok(
        r#"
GENE Mem
    LOAD R0, #100
    LOAD R1, #15
    STORE R0, [R1 + 0]
    LOAD R2, [R1 + 0]
    HALT
END
"#,
    )?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    ensure!("faults", 0u32, report.faults);
    ensure!("word 15", 6_553_600u32, vm.state.memory_word(15));
    ensure!(
        "word 15 little-endian bytes",
        vec![0x00u8, 0x00, 0x64, 0x00],
        vm.state.memory[60..64].to_vec()
    );
    ensure!("loaded back", 6_553_600i32, vm.state.register(2));
    ensure!("word 0 untouched", 0u32, vm.state.memory_word(0));
    Ok(())
});

case_fn!(case_oob_load_store_no_change, {
    let genome = assemble_ok(
        r#"
GENE Mem
    LOAD R6, #55
    LOAD R3, #16
    STORE R6, [R3 + 0]
    LOAD R4, [R3 + 0]
    LOAD R5, #-1
    STORE R6, [R5 + 0]
    LOAD R7, [R5 + 0]
    HALT
END
"#,
    )?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    vm.state.set_memory_word(0, 0x5566_7788);
    vm.state.set_memory_word(15, 0x1122_3344);
    vm.state.set_register(4, 0x1234_5678);
    vm.state.set_register(7, 0x0BAD_F00D);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    ensure!("faults", 4u32, report.faults);
    ensure!(
        "last fault",
        Some(FaultKind::InvalidAddress),
        vm.state.last_fault
    );
    ensure!("R4 unchanged", 0x1234_5678i32, vm.state.register(4));
    ensure!("R7 unchanged", 0x0BAD_F00Di32, vm.state.register(7));
    ensure!("word 0 unchanged", 0x5566_7788u32, vm.state.memory_word(0));
    ensure!(
        "word 15 unchanged",
        0x1122_3344u32,
        vm.state.memory_word(15)
    );
    let kinds: Vec<Option<FaultKind>> = vm.trace.iter().map(|ev| ev.fault_kind).collect();
    ensure!(
        "fault kinds",
        vec![
            None,
            None,
            Some(FaultKind::InvalidAddress),
            Some(FaultKind::InvalidAddress),
            None,
            Some(FaultKind::InvalidAddress),
            Some(FaultKind::InvalidAddress),
            None,
        ],
        kinds
    );
    ensure!("executed", 8u32, report.executed_instructions);
    ensure!("total fuel", 4_096i32, report.total_fuel_spent);
    Ok(())
});

// ---------------------------------------------------------------------------
// Faults and safe decoding
// ---------------------------------------------------------------------------

case_fn!(case_unknown_opcode_faulting_nop, {
    let genome = assemble_ok(
        r#"
GENE Odd
    .word 0xFC000000
    LOAD R0, #7
    HALT
END
"#,
    )?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    ensure!("stop reason", StopReason::AllGenesDone, report.stop_reason);
    ensure!("executed", 3u32, report.executed_instructions);
    ensure!("faults", 1u32, report.faults);
    ensure!(
        "last fault",
        Some(FaultKind::UnknownOpcode),
        vm.state.last_fault
    );
    ensure!(
        "subsequent instruction ran",
        458_752i32,
        vm.state.register(0)
    );
    // Unknown opcode pays fault_cost 1u + LOAD 2u + HALT 1u + activation 1u.
    ensure!("total fuel", 1_280i32, report.total_fuel_spent);
    let first = vm.trace.get(0).cloned();
    ensure!(
        "unknown trace event",
        Some((
            None,
            0xFC00_0000u32,
            true,
            Some(FaultKind::UnknownOpcode),
            -256i32
        )),
        first.map(|ev| (ev.opcode, ev.word, ev.fault, ev.fault_kind, ev.fuel_delta))
    );
    Ok(())
});

case_fn!(case_invalid_load_store_operands, {
    let genome = raw_gene(
        "Bad",
        vec![
            // 0: LOAD mode 3 is invalid -> InvalidOperand, R0 unchanged.
            Instruction::encode(Opcode::Load, 0, 0, 3, 0),
            // 1: LOAD pool index 0 with empty constant pool -> InvalidAddress, R1 unchanged.
            Instruction::encode(Opcode::Load, 1, 0, 1, 0),
            // 2: STORE with rb != 0 -> InvalidOperand, memory unchanged.
            Instruction::encode(Opcode::Store, 0, 0, 1, 0),
            // 3: HALT.
            Instruction::encode(Opcode::Halt, 0, 0, 0, 0),
        ],
    );
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    vm.state.set_register(0, 777);
    vm.state.set_register(1, 888);
    vm.state.set_memory_word(0, 0xDEAD_BEEF);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    ensure!("executed", 4u32, report.executed_instructions);
    ensure!("faults", 3u32, report.faults);
    ensure!(
        "last fault",
        Some(FaultKind::InvalidOperand),
        vm.state.last_fault
    );
    ensure!("R0 unchanged", 777i32, vm.state.register(0));
    ensure!("R1 unchanged", 888i32, vm.state.register(1));
    ensure!("memory unchanged", 0xDEAD_BEEFu32, vm.state.memory_word(0));
    let kinds: Vec<Option<FaultKind>> = vm.trace.iter().map(|ev| ev.fault_kind).collect();
    ensure!(
        "fault kinds",
        vec![
            Some(FaultKind::InvalidOperand),
            Some(FaultKind::InvalidAddress),
            Some(FaultKind::InvalidOperand),
            None,
        ],
        kinds
    );
    // Costs: LOAD 2u + LOAD 2u + STORE 2u + HALT 1u + activation 1u = 8u.
    ensure!("total fuel", 2_048i32, report.total_fuel_spent);
    Ok(())
});

case_fn!(case_fault_counter_and_last_fault_persist, {
    let genome = raw_gene(
        "Faults",
        vec![
            Instruction::encode(Opcode::Div, 2, 0, 1, 0),
            Instruction::from_word(0xFC00_0000),
            Instruction::encode(Opcode::Halt, 0, 0, 0, 0),
        ],
    );
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    let mut actions = CellActions::new();
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut actions);
    ensure!("tick 1 faults", 2u32, report.faults);
    ensure!("cumulative faults 1", 2u32, vm.state.faults);
    ensure!(
        "last fault 1",
        Some(FaultKind::UnknownOpcode),
        vm.state.last_fault
    );
    let kinds: Vec<Option<FaultKind>> = vm.trace.iter().map(|ev| ev.fault_kind).collect();
    ensure!(
        "tick 1 trace kinds",
        vec![
            Some(FaultKind::DivisionByZero),
            Some(FaultKind::UnknownOpcode),
            None,
        ],
        kinds
    );
    let report2 = vm.run_tick(&genome, &SenseInputs::new(), &mut actions);
    ensure!("tick 2 faults", 2u32, report2.faults);
    ensure!("cumulative faults 2", 4u32, vm.state.faults);
    ensure!(
        "last fault persists across ticks",
        Some(FaultKind::UnknownOpcode),
        vm.state.last_fault
    );
    ensure!("actions empty", true, actions.is_empty());
    Ok(())
});

case_fn!(case_express_silence_invalid_operand, {
    let genome = assemble_ok(
        r#"
GENE G
    EXPRESS 5
    SILENCE 5
    HALT
END
"#,
    )?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    let mut actions = CellActions::new();
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut actions);
    ensure!("executed", 3u32, report.executed_instructions);
    ensure!("faults", 2u32, report.faults);
    ensure!(
        "last fault",
        Some(FaultKind::InvalidOperand),
        vm.state.last_fault
    );
    ensure!("actions empty", true, actions.is_empty());
    ensure!("actions emitted", 0u32, report.actions_emitted);
    let kinds: Vec<Option<FaultKind>> = vm.trace.iter().map(|ev| ev.fault_kind).collect();
    ensure!(
        "fault kinds",
        vec![
            Some(FaultKind::InvalidOperand),
            Some(FaultKind::InvalidOperand),
            None,
        ],
        kinds
    );
    // 1u activation + EXPRESS 2u + SILENCE 2u + HALT 1u = 6u = 1536 raw.
    ensure!("total fuel", 1_536i32, report.total_fuel_spent);
    Ok(())
});

// ---------------------------------------------------------------------------
// Fuel, activation cost and tick lifecycle
// ---------------------------------------------------------------------------

case_fn!(case_low_fuel_stops_no_debt, {
    let genome = assemble_ok(
        r#"
GENE G
    ADD R0, R0, R0
    ADD R0, R0, R0
    ADD R0, R0, R0
    HALT
END
"#,
    )?;
    // 1u activation + 2.5u left: 2 ADDs fit, 3rd is unaffordable.
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 256 + 640);
    let mut actions = CellActions::new();
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut actions);
    ensure!("stop reason", StopReason::OutOfFuel, report.stop_reason);
    ensure!("executed", 2u32, report.executed_instructions);
    ensure!("expression fuel", 256i32, report.expression_fuel_spent);
    ensure!("instruction fuel", 512i32, report.instruction_fuel_spent);
    ensure!("total fuel", 768i32, report.total_fuel_spent);
    ensure!("fuel remaining", 128i32, vm.state.fuel);
    ensure!("report fuel", 128i32, report.fuel_remaining);
    ensure!("no negative fuel", true, vm.state.fuel >= 0);
    ensure!("genes activated", vec![0u16], report.genes_activated);
    ensure!("genes halted", Vec::<u16>::new(), report.genes_halted);
    ensure!(
        "trace executes only paid instructions",
        2usize,
        vm.trace.len()
    );
    ensure!("tick ended atomically", NO_GENE, vm.state.active_gene);
    ensure!("ip cleared", 0u32, vm.state.ip);

    // 1.5u: activation is paid, the first ADD is not affordable.
    let mut thin = GeneVm::with_fuel(VmConfig::default(), 384);
    let thin_report = thin.run_tick(&genome, &SenseInputs::new(), &mut actions);
    ensure!(
        "thin stop reason",
        StopReason::OutOfFuel,
        thin_report.stop_reason
    );
    ensure!("thin executed", 0u32, thin_report.executed_instructions);
    ensure!("thin activated", vec![0u16], thin_report.genes_activated);
    ensure!("thin fuel", 128i32, thin.state.fuel);
    ensure!("thin trace empty", true, thin.trace.is_empty());
    Ok(())
});

case_fn!(case_zero_fuel_no_activation, {
    let genome = assemble_ok("GENE G\n    ADD R0, R0, R0\n    HALT\nEND\n")?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 0);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    ensure!("stop reason", StopReason::OutOfFuel, report.stop_reason);
    ensure!("executed", 0u32, report.executed_instructions);
    ensure!("expression fuel", 0i32, report.expression_fuel_spent);
    ensure!("instruction fuel", 0i32, report.instruction_fuel_spent);
    ensure!("total fuel", 0i32, report.total_fuel_spent);
    ensure!("fuel stays zero", 0i32, vm.state.fuel);
    ensure!(
        "no genes activated",
        Vec::<u16>::new(),
        report.genes_activated
    );
    ensure!("no trace", true, vm.trace.is_empty());

    let negative = GeneVm::with_fuel(VmConfig::default(), -100);
    ensure!("negative initial fuel clamped", 0i32, negative.state.fuel);
    Ok(())
});

case_fn!(case_activation_expression_cost, {
    let genome = assemble_ok(
        r#"
GENE Expensive PRIORITY 5 COST 1.5
    LOAD R0, #1
    HALT
END
GENE Skipped WHEN NUTRIENTS > 100
    HALT
END
"#,
    )?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    ensure!("activated", vec![0u16], report.genes_activated);
    ensure!("halted", vec![0u16], report.genes_halted);
    ensure!("executed", 2u32, report.executed_instructions);
    // 1u base (256) + 1.5E (98304) = 98560 raw expression fuel.
    ensure!("expression fuel", 98_560i32, report.expression_fuel_spent);
    // LOAD 2u (512) + HALT 1u (256) = 768 raw.
    ensure!("instruction fuel", 768i32, report.instruction_fuel_spent);
    ensure!("total fuel", 99_328i32, report.total_fuel_spent);
    ensure!("remaining fuel", 556_032i32, report.fuel_remaining);
    ensure!("R0", 65_536i32, vm.state.register(0));
    Ok(())
});

// ---------------------------------------------------------------------------
// Trace, breakpoints, regulation, descriptors, inputs
// ---------------------------------------------------------------------------

case_fn!(case_trace_ring_buffer, {
    let genome = assemble_ok(
        r#"
GENE G
    LOAD R0, #1
    ADD R1, R0, R0
    HALT
END
"#,
    )?;
    let config = VmConfig {
        trace_capacity: 2,
        ..VmConfig::default()
    };
    let mut vm = GeneVm::with_fuel(config, 10 * Q16_ONE);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    ensure!("executed", 3u32, report.executed_instructions);
    ensure!("trace capacity", 2usize, vm.trace.capacity());
    ensure!("trace len", 2usize, vm.trace.len());
    ensure!("trace dropped", 1u64, vm.trace.dropped());
    let events: Vec<(u32, Option<Opcode>)> = vm.trace.iter().map(|ev| (ev.ip, ev.opcode)).collect();
    ensure!(
        "oldest surviving events",
        vec![(1, Some(Opcode::Add)), (2, Some(Opcode::Halt))],
        events
    );

    let disabled_config = VmConfig {
        trace_capacity: 0,
        ..VmConfig::default()
    };
    let mut disabled = GeneVm::with_fuel(disabled_config, 10 * Q16_ONE);
    disabled.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    ensure!("disabled trace empty", true, disabled.trace.is_empty());
    ensure!("disabled dropped", 3u64, disabled.trace.dropped());
    ensure!(
        "default trace capacity",
        256usize,
        VmConfig::default().trace_capacity
    );
    Ok(())
});

case_fn!(case_breakpoint_pause_resume, {
    let genome = assemble_ok(
        r#"
GENE G
    LOAD R0, #1
    ADD R1, R0, R0
    ADD R2, R1, R1
    HALT
END
"#,
    )?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    let mut actions = CellActions::new();
    vm.add_breakpoint(Breakpoint::at_gene(0).ip(2));
    let first = vm.run_tick(&genome, &SenseInputs::new(), &mut actions);
    ensure!("pause reason", StopReason::Breakpoint, first.stop_reason);
    ensure!("pause tick", 1u64, first.tick);
    ensure!("pause executed", 2u32, first.executed_instructions);
    ensure!("pause R0", 65_536i32, vm.state.register(0));
    ensure!("pause R1", 131_072i32, vm.state.register(1));
    ensure!("pause R2", 0i32, vm.state.register(2));
    ensure!("pause fuel", 654_336i32, vm.state.fuel);
    ensure!("paused mid-tick", true, vm.is_tick_in_progress());
    ensure!("pause trace len", 2usize, vm.trace.len());

    vm.clear_breakpoints();
    let resumed = vm.run_tick(&genome, &SenseInputs::new(), &mut actions);
    ensure!(
        "resume reason",
        StopReason::AllGenesDone,
        resumed.stop_reason
    );
    ensure!("resumed same tick", 1u64, resumed.tick);
    ensure!(
        "resumed cumulative executed",
        4u32,
        resumed.executed_instructions
    );
    ensure!("resumed R2", 262_144i32, vm.state.register(2));
    ensure!("resumed fuel", 653_824i32, vm.state.fuel);
    ensure!("resumed total fuel", 1_536i32, resumed.total_fuel_spent);
    ensure!("tick finished", false, vm.is_tick_in_progress());
    ensure!("resumed trace len", 4usize, vm.trace.len());
    Ok(())
});

case_fn!(case_express_silence_epigenome_timing, {
    // (a) SILENCE before the target gene starts prevents its activation.
    let silence_source = r#"
GENE Controller PRIORITY 10
    SILENCE 1
    HALT
END
GENE Target
    LOAD R0, #42
    HALT
END
"#;
    let genome = assemble_ok(silence_source)?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    let mut actions = CellActions::new();
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut actions);
    ensure!("silence activated", vec![0u16], report.genes_activated);
    ensure!("silence halted", vec![0u16], report.genes_halted);
    ensure!("silence executed", 2u32, report.executed_instructions);
    ensure!("silenced target did not run", 0i32, vm.state.register(0));
    ensure!(
        "silence action",
        vec![ActionIntent::Silence { gene: 1 }],
        actions.as_slice().to_vec()
    );
    ensure!("silence faults", 0u32, report.faults);
    ensure!("silence total fuel", 1_024i32, report.total_fuel_spent);
    ensure!("target silenced", false, vm.state.epigenome.is_active(1));

    // (b) EXPRESS re-enables a pre-silenced later gene in the same tick.
    let express_source = r#"
GENE Controller PRIORITY 10
    EXPRESS 1
    HALT
END
GENE Target
    LOAD R0, #42
    HALT
END
"#;
    let genome = assemble_ok(express_source)?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    vm.state.epigenome.prepare_for(2);
    ensure!(
        "pre-silence setup",
        true,
        vm.state.epigenome.set_active(1, false)
    );
    let mut actions = CellActions::new();
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut actions);
    ensure!("express activated", vec![0u16, 1], report.genes_activated);
    ensure!("express halted", vec![0u16, 1], report.genes_halted);
    ensure!("express executed", 4u32, report.executed_instructions);
    ensure!("re-enabled target ran", 2_752_512i32, vm.state.register(0));
    ensure!(
        "express action",
        vec![ActionIntent::Express { gene: 1 }],
        actions.as_slice().to_vec()
    );
    ensure!("express faults", 0u32, report.faults);
    ensure!("express total fuel", 2_048i32, report.total_fuel_spent);
    ensure!("target active", true, vm.state.epigenome.is_active(1));
    Ok(())
});

case_fn!(case_action_intent_operand_mapping, {
    let genome = assemble_ok(
        r#"
GENE Act
    LOAD R0, #5
    LOAD R1, #3
    ABSORB NUTRIENTS, R1
    CONVERT R0, NUTRIENTS, BIOMASS
    TRANSFER R0, R1, OXYGEN
    RECEIVE 2 -> R2
    INTEGRATE 7
    SILENCE 0
    HALT
END
"#,
    )?;
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    let inputs = SenseInputs::new().with_received_signal(2, 123_456);
    let mut actions = CellActions::new();
    let report = vm.run_tick(&genome, &inputs, &mut actions);
    ensure!("faults", 0u32, report.faults);
    ensure!("R2 received signal", 123_456i32, vm.state.register(2));
    ensure!("actions emitted", 6u32, report.actions_emitted);
    ensure!(
        "action intents",
        vec![
            ActionIntent::Absorb {
                channel: Channel::Nutrients as u8,
                amount: 196_608,
            },
            ActionIntent::Convert {
                from: Channel::Nutrients as u8,
                to: Channel::Biomass as u8,
                amount: 327_680,
            },
            ActionIntent::Transfer {
                substance: Channel::Oxygen as u8,
                amount: 327_680,
                target: 196_608,
            },
            ActionIntent::Receive { slot: 2 },
            ActionIntent::Integrate { locus: 7 },
            ActionIntent::Silence { gene: 0 },
        ],
        actions.as_slice().to_vec()
    );
    // 1u activation + 18u instructions = 19u = 4864 raw.
    ensure!("total fuel", 4_864i32, report.total_fuel_spent);
    Ok(())
});

case_fn!(case_sense_scan_gradient_inputs, {
    let genome = assemble_ok(
        r#"
GENE Senses
    SENSE NUTRIENTS -> R0
    GRADIENT NUTRIENTS -> R1
    SCAN NEAREST_DIST -> R2
    RECEIVE 3 -> R3
    HALT
END
"#,
    )?;
    let inputs = SenseInputs::new()
        .with_channel(Channel::Nutrients, 74_565)
        .with_gradient(Channel::Nutrients, -123_456)
        .with_scan(ScanChannel::NearestDist, 32_768)
        .with_received_signal(3, 77_777);
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 10 * Q16_ONE);
    let mut actions = CellActions::new();
    let report = vm.run_tick(&genome, &inputs, &mut actions);
    ensure!("faults", 0u32, report.faults);
    ensure!("SENSE", 74_565i32, vm.state.register(0));
    ensure!("GRADIENT", -123_456i32, vm.state.register(1));
    ensure!("SCAN", 32_768i32, vm.state.register(2));
    ensure!("RECEIVE", 77_777i32, vm.state.register(3));
    ensure!(
        "actions",
        vec![ActionIntent::Receive { slot: 3 }],
        actions.as_slice().to_vec()
    );
    Ok(())
});

case_fn!(case_isa_descriptors_and_costs, {
    ensure!("ISA_VERSION", 1u16, ISA_VERSION);
    ensure!("OPCODE_COUNT", 45usize, OPCODE_COUNT);
    ensure!("REGISTER_COUNT", 16usize, REGISTER_COUNT);
    ensure!("MEMORY_BYTES", 64usize, MEMORY_BYTES);
    ensure!("MEMORY_WORDS", 16usize, MEMORY_WORDS);
    ensure!("Q16_ONE", 65_536i32, Q16_ONE);
    ensure!("U_RAW", 256i32, U_RAW);
    ensure!("ISA descriptors", 45usize, opcode_descriptors().len());

    let config = VmConfig::default();
    ensure!(
        "instructions_per_tick",
        DEFAULT_INSTRUCTIONS_PER_TICK,
        config.instructions_per_tick
    );
    ensure!(
        "max_actions_per_tick",
        DEFAULT_MAX_ACTIONS_PER_TICK,
        config.max_actions_per_tick
    );
    ensure!(
        "default trace capacity",
        DEFAULT_TRACE_CAPACITY,
        config.trace_capacity
    );
    ensure!(
        "activation base cost",
        256i32,
        config.gene_activation_base_cost
    );
    ensure!("fault cost", 256i32, config.fault_cost);
    ensure!("actions limit", 64usize, config.max_actions_per_tick);

    let mut count_1u = 0usize;
    let mut count_2u = 0usize;
    let mut count_3u = 0usize;
    let mut count_4u = 0usize;
    let mut total_u = 0u32;
    for opcode in Opcode::ALL {
        let descriptor = opcode.descriptor();
        ensure!("descriptor opcode", opcode, descriptor.opcode);
        ensure!(
            "descriptor mnemonic",
            opcode.mnemonic(),
            descriptor.mnemonic
        );
        ensure!(
            "descriptor category",
            opcode.category(),
            descriptor.category
        );
        ensure!(
            "mnemonic roundtrip",
            Some(opcode),
            Opcode::from_mnemonic(descriptor.mnemonic)
        );
        ensure!(
            "descriptor strings non-empty",
            true,
            !descriptor.operands.is_empty()
                && !descriptor.encoding.is_empty()
                && !descriptor.description.is_empty()
        );
        let units = default_opcode_cost_u(opcode);
        ensure!(
            "default raw cost matches config",
            units as i32 * 256,
            config.opcode_cost_for(opcode)
        );
        match units {
            1 => count_1u += 1,
            2 => count_2u += 1,
            3 => count_3u += 1,
            4 => count_4u += 1,
            other => {
                return Err(ConformanceStatus::fail(
                    format!("{} cost in 1..=4u", opcode.mnemonic()),
                    format!("{}u", other),
                ));
            }
        }
        total_u += u32::from(units);
    }
    ensure!("1u opcodes", 17usize, count_1u);
    ensure!("2u opcodes", 21usize, count_2u);
    ensure!("3u opcodes", 6usize, count_3u);
    ensure!("4u opcodes", 1usize, count_4u);
    ensure!("sum of default costs", 81u32, total_u);
    Ok(())
});

// ---------------------------------------------------------------------------
// Documented specification gap
// ---------------------------------------------------------------------------

fn case_express_silence_idempotent_policy() -> ConformanceStatus {
    ConformanceStatus::spec_gap(
        "docs/13-debugger-contract.md §13.6 states that EXPRESS on an already-active gene and \
         SILENCE on an already-silenced gene raise InvalidOperand, while \
         crates/vitagene-genevm/src/vm.rs treats in-range EXPRESS/SILENCE as idempotent \
         operations that emit an action without faulting. Which policy is normative for ISA v1?",
    )
}

// ---------------------------------------------------------------------------
// Case registry and public runner
// ---------------------------------------------------------------------------

static CASES: [ConformanceCase; 33] = [
    ConformanceCase::new(
        "encoding_word_layout",
        "32-bit word fields, signed/unsigned imm14, unknown opcode preservation, jump helpers",
        case_encoding_word_layout,
    ),
    ConformanceCase::new(
        "encoding_load_store_words",
        "Exact words for LOAD modes 0/1/2 and STORE",
        case_encoding_load_store_words,
    ),
    ConformanceCase::new(
        "constants_and_add_q16",
        "Pool constant load, small integer immediate, Q16.16 ADD and fuel accounting",
        case_constants_and_add_q16,
    ),
    ConformanceCase::new(
        "arithmetic_sub_min_max",
        "SUB, MIN, MAX including negative Q16.16 results",
        case_arithmetic_sub_min_max,
    ),
    ConformanceCase::new(
        "logic_and_or_not",
        "Raw 32-bit AND/OR/NOT and no flag side effects",
        case_logic_and_or_not,
    ),
    ConformanceCase::new(
        "mul_rounding_ties",
        "MUL rounds to nearest with ties away from zero for both signs",
        case_mul_rounding_ties,
    ),
    ConformanceCase::new(
        "mul_saturation",
        "MUL saturates at i32::MAX / i32::MIN without faults",
        case_mul_saturation,
    ),
    ConformanceCase::new(
        "div_truncation_negative",
        "DIV truncates toward zero including negative operands",
        case_div_truncation_negative,
    ),
    ConformanceCase::new(
        "div_saturation",
        "DIV saturates extreme operands to i32::MAX / i32::MIN",
        case_div_saturation,
    ),
    ConformanceCase::new(
        "div_by_zero_fault",
        "DIV by zero writes 0, raises DivisionByZero, charges 3u and continues",
        case_div_by_zero_fault,
    ),
    ConformanceCase::new(
        "cmp_jumps_eq_ne",
        "CMP flags with JEQ/JNE taken and not-taken paths",
        case_cmp_jumps_eq_ne,
    ),
    ConformanceCase::new(
        "cmp_jumps_lt_ge",
        "CMP flags with JLT/JGE taken and not-taken paths",
        case_cmp_jumps_lt_ge,
    ),
    ConformanceCase::new(
        "jmp_back_loop",
        "JMP backward loop terminates through CMP/JGE and HALT",
        case_jmp_back_loop,
    ),
    ConformanceCase::new(
        "budget_32_loop_stop",
        "Infinite JMP loop stops after exactly 32 instructions; next tick restarts at IP 0",
        case_budget_32_loop_stop,
    ),
    ConformanceCase::new(
        "invalid_jump_fault",
        "Invalid jump targets fault without jumping; not-taken conditional targets are not validated",
        case_invalid_jump_fault,
    ),
    ConformanceCase::new(
        "skip_semantics",
        "SKIP skips exactly one instruction; SKIP at gene end ends the gene without fault",
        case_skip_semantics,
    ),
    ConformanceCase::new(
        "halt_current_gene_only",
        "HALT stops the current gene only; the next eligible gene runs in the same tick",
        case_halt_current_gene_only,
    ),
    ConformanceCase::new(
        "last_ram_word_store_load",
        "STORE to RAM word 15 is little-endian and LOAD reads it back",
        case_last_ram_word_store_load,
    ),
    ConformanceCase::new(
        "oob_load_store_no_change",
        "Out-of-bounds LOAD/STORE (+16, -1) fault InvalidAddress without changing register or memory",
        case_oob_load_store_no_change,
    ),
    ConformanceCase::new(
        "unknown_opcode_faulting_nop",
        "Unknown opcode executes as faulting NOP costing fault_cost (1u) and execution continues",
        case_unknown_opcode_faulting_nop,
    ),
    ConformanceCase::new(
        "invalid_load_store_operands",
        "Invalid LOAD mode, constant-pool OOB and STORE with rb!=0 fault without partial writes",
        case_invalid_load_store_operands,
    ),
    ConformanceCase::new(
        "fault_counter_and_last_fault_persist",
        "Faults counter accumulates across instructions/ticks and last_fault records the latest fault",
        case_fault_counter_and_last_fault_persist,
    ),
    ConformanceCase::new(
        "express_silence_invalid_operand",
        "EXPRESS/SILENCE with an out-of-range gene index fault InvalidOperand and emit no intent",
        case_express_silence_invalid_operand,
    ),
    ConformanceCase::new(
        "low_fuel_stops_no_debt",
        "Low fuel stops before unaffordable instructions/activation without negative fuel",
        case_low_fuel_stops_no_debt,
    ),
    ConformanceCase::new(
        "zero_fuel_no_activation",
        "Zero fuel prevents gene activation; negative initial fuel is clamped to zero",
        case_zero_fuel_no_activation,
    ),
    ConformanceCase::new(
        "activation_expression_cost",
        "Activation costs 1u base + gene expression_cost; false promoters are skipped",
        case_activation_expression_cost,
    ),
    ConformanceCase::new(
        "trace_ring_buffer",
        "Trace ring keeps the newest events and counts dropped; capacity 0 stores nothing",
        case_trace_ring_buffer,
    ),
    ConformanceCase::new(
        "breakpoint_pause_resume",
        "Breakpoint pauses before IP 2, then resume completes the same tick without changing results",
        case_breakpoint_pause_resume,
    ),
    ConformanceCase::new(
        "express_silence_epigenome_timing",
        "SILENCE skips a later gene in the same tick; EXPRESS re-enables a pre-silenced later gene",
        case_express_silence_epigenome_timing,
    ),
    ConformanceCase::new(
        "action_intent_operand_mapping",
        "ABSORB/CONVERT/TRANSFER/RECEIVE/INTEGRATE/SILENCE map fields to typed intents",
        case_action_intent_operand_mapping,
    ),
    ConformanceCase::new(
        "sense_scan_gradient_inputs",
        "SENSE/GRADIENT/SCAN/RECEIVE copy raw inputs into rd and RECEIVE emits its intent",
        case_sense_scan_gradient_inputs,
    ),
    ConformanceCase::new(
        "isa_descriptors_and_costs",
        "ISA version, descriptor coverage and default u-scale instruction cost table",
        case_isa_descriptors_and_costs,
    ),
    ConformanceCase::new(
        "express_silence_idempotent_policy",
        "Open question: EXPRESS/SILENCE on already-active/silenced genes (docs/13 vs vm.rs)",
        case_express_silence_idempotent_policy,
    ),
];

/// Return all registered conformance cases in report order.
pub fn conformance_cases() -> &'static [ConformanceCase] {
    &CASES
}

/// Run one case and return its report row.
pub fn run_case(case: &ConformanceCase) -> ConformanceRow {
    ConformanceRow {
        id: case.id,
        description: case.description,
        status: (case.runner)(),
    }
}

/// Run every registered conformance case deterministically.
pub fn run_conformance() -> ConformanceReport {
    let rows: Vec<ConformanceRow> = CASES.iter().map(run_case).collect();
    let mut summary = ConformanceSummary {
        total: rows.len(),
        passed: 0,
        failed: 0,
        spec_gaps: 0,
    };
    for row in &rows {
        match row.status {
            ConformanceStatus::Pass => summary.passed += 1,
            ConformanceStatus::Fail { .. } => summary.failed += 1,
            ConformanceStatus::SpecGap { .. } => summary.spec_gaps += 1,
        }
    }
    ConformanceReport { rows, summary }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_pass() -> ConformanceStatus {
        ConformanceStatus::Pass
    }

    fn synthetic_fail() -> ConformanceStatus {
        ConformanceStatus::fail("expected 1", "actual 2")
    }

    fn synthetic_gap() -> ConformanceStatus {
        ConformanceStatus::spec_gap("synthetic specification question")
    }

    #[test]
    fn run_case_preserves_statuses_including_spec_gap() {
        let pass = run_case(&ConformanceCase::new("p", "synthetic pass", synthetic_pass));
        assert_eq!(pass.status, ConformanceStatus::Pass);
        assert!(pass.status.is_pass());
        assert_eq!(pass.status.label(), "PASS");

        let fail = run_case(&ConformanceCase::new("f", "synthetic fail", synthetic_fail));
        assert_eq!(
            fail.status,
            ConformanceStatus::Fail {
                expected: "expected 1".to_string(),
                actual: "actual 2".to_string(),
            }
        );
        assert!(!fail.status.is_pass());
        assert_eq!(fail.status.label(), "FAIL");

        let gap = run_case(&ConformanceCase::new("g", "synthetic gap", synthetic_gap));
        assert_eq!(
            gap.status,
            ConformanceStatus::SpecGap {
                question: "synthetic specification question".to_string(),
            }
        );
        assert!(!gap.status.is_pass());
        assert_eq!(gap.status.label(), "SPEC_GAP");
    }

    #[test]
    fn run_conformance_is_deterministic_and_well_formed() {
        let first = run_conformance();
        let second = run_conformance();
        assert_eq!(first, second);
        assert!(first.is_ok());
        assert_eq!(first.summary.failed, 0);
        assert!(first.summary.total >= 20);
        assert_eq!(first.summary.total, conformance_cases().len());
        assert_eq!(first.summary.total, first.rows.len());
        assert_eq!(
            first.summary.passed + first.summary.failed + first.summary.spec_gaps,
            first.summary.total
        );
        assert_eq!(first.summary.spec_gaps, 1);
        assert_eq!(first.summary.passed, first.summary.total - 1);
        let gaps: Vec<&ConformanceRow> = first.spec_gap_rows().collect();
        assert_eq!(gaps.len(), 1);
        assert_eq!(gaps[0].id, "express_silence_idempotent_policy");
        assert!(first.failed_rows().next().is_none());

        let mut ids: Vec<&str> = first.rows.iter().map(|row| row.id).collect();
        assert!(ids.iter().all(|id| !id.is_empty()));
        assert!(first.rows.iter().all(|row| !row.description.is_empty()));
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), first.rows.len());
        assert!(first.summary_line().contains("conformance:"));
    }
}

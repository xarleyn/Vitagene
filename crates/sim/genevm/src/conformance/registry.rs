use super::cases_arithmetic::*;
use super::cases_control::*;
use super::cases_encoding::*;
use super::cases_faults::*;
use super::cases_lifecycle::*;
use super::cases_memory::*;
use super::cases_runtime::*;
use super::cases_spec::*;
use super::types::{
    ConformanceCase, ConformanceReport, ConformanceRow, ConformanceStatus, ConformanceSummary,
};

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

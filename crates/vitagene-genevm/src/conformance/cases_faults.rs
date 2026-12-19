use super::types::ConformanceStatus;

use vitagene_genome::{Instruction, Opcode, Q16_ONE};

use crate::config::VmConfig;
use crate::inputs::{CellActions, SenseInputs};
use crate::state::FaultKind;
use crate::vm::{GeneVm, StopReason};

use super::harness::{assemble_ok, check, finish, raw_gene};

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

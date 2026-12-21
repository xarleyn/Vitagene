use super::types::ConformanceStatus;

use vitagene_genome::Q16_ONE;

use crate::config::VmConfig;
use crate::inputs::{CellActions, SenseInputs};
use crate::state::FaultKind;
use crate::vm::{GeneVm, StopReason};

use super::harness::{assemble_ok, check, finish};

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

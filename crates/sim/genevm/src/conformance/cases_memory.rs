use super::types::ConformanceStatus;

use vitagene_genome::Q16_ONE;

use crate::config::VmConfig;
use crate::inputs::{CellActions, SenseInputs};
use crate::state::FaultKind;
use crate::vm::GeneVm;

use super::harness::{assemble_ok, check, finish};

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

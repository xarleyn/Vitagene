use super::types::ConformanceStatus;

use vitagene_genome::{Instruction, Opcode, Q16_ONE};

use crate::config::VmConfig;
use crate::inputs::{CellActions, SenseInputs};
use crate::state::{FaultKind, NO_GENE};
use crate::vm::{GeneVm, StopReason};

use super::harness::{assemble_ok, check, finish, raw_gene};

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

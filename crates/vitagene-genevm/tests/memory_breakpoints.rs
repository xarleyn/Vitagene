//! VIT-29 additive GeneVM memory watchpoint break conditions (conditional
//! breakpoints): matching semantics, out-of-range guard, pause/resume parity.

use vitagene_genevm::{
    BreakCondition, Breakpoint, CellActions, GeneVm, SenseInputs, StopReason, VmConfig, VmState,
};
use vitagene_genome::{Instruction, Opcode, assemble};

fn one(value: i32) -> i32 {
    value * 65_536
}

#[test]
fn memory_break_conditions_evaluate_words_with_bounds_guard() {
    let mut state = VmState::new(one(10));
    state.set_memory_word(3, 0x0001_0000);
    state.set_memory_word(15, 0xFFFF_FFFF);
    let word = Instruction::encode(Opcode::Add, 0, 0, 0, 0).word();

    let eq = Breakpoint::any().condition(BreakCondition::MemoryEquals {
        address: 3,
        value: 0x0001_0000,
    });
    assert!(eq.matches(&state, 0, 0, word));
    let wrong = Breakpoint::any().condition(BreakCondition::MemoryEquals {
        address: 3,
        value: 0x0001_0001,
    });
    assert!(!wrong.matches(&state, 0, 0, word));

    let at_least = Breakpoint::any().condition(BreakCondition::MemoryAtLeast {
        address: 15,
        value: 0xFFFF_FFFF,
    });
    assert!(at_least.matches(&state, 0, 0, word));
    let above = Breakpoint::any().condition(BreakCondition::MemoryAtLeast {
        address: 15,
        value: 0xFFFF_FFFE,
    });
    assert!(above.matches(&state, 0, 0, word));

    for address in [16u8, 17, 255] {
        let eq_oob =
            Breakpoint::any().condition(BreakCondition::MemoryEquals { address, value: 0 });
        assert!(!eq_oob.matches(&state, 0, 0, word));
        let ge_oob =
            Breakpoint::any().condition(BreakCondition::MemoryAtLeast { address, value: 0 });
        assert!(!ge_oob.matches(&state, 0, 0, word));
    }
}

#[test]
fn memory_watchpoint_pauses_before_next_instruction_and_resumes_cleanly() {
    let genome = assemble(
        "GENE Write\n    LOAD R0, #1\n    LOAD R1, #0\n    STORE R0, [R1 + 5]\n    HALT\nEND\n",
    )
    .unwrap();
    let inputs = SenseInputs::new();

    let mut reference_vm = GeneVm::with_fuel(VmConfig::default(), one(100));
    let mut reference_actions = CellActions::new();
    let reference_report = reference_vm.run_tick(&genome, &inputs, &mut reference_actions);

    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(100));
    let bp = vm.add_breakpoint(Breakpoint::any().condition(BreakCondition::MemoryAtLeast {
        address: 5,
        value: 1,
    }));
    let mut actions = CellActions::new();
    let paused = vm.run_tick(&genome, &inputs, &mut actions);
    assert_eq!(paused.stop_reason, StopReason::Breakpoint);
    assert_eq!(paused.executed_instructions, 3);
    assert_eq!(vm.state.ip, 3);
    assert_eq!(vm.state.memory_word(5), one(1) as u32);
    assert!(!vm.state.halted);
    assert!(vm.is_tick_in_progress());

    assert!(vm.remove_breakpoint(bp));
    let resumed = vm.run_tick(&genome, &inputs, &mut actions);
    assert_eq!(resumed.stop_reason, StopReason::AllGenesDone);
    assert_eq!(resumed.executed_instructions, 4);
    assert_eq!(resumed.tick, reference_report.tick);
    assert_eq!(resumed.fuel_remaining, reference_report.fuel_remaining);
    assert_eq!(resumed.total_fuel_spent, reference_report.total_fuel_spent);
    assert_eq!(actions, reference_actions);
    assert_eq!(vm.state, reference_vm.state);

    // Exact-word watchpoint also gates a direct step_instruction run (stepping
    // ignores breakpoints by contract).
    let mut step_vm = GeneVm::with_fuel(VmConfig::default(), one(100));
    step_vm.add_breakpoint(Breakpoint::any().condition(BreakCondition::MemoryEquals {
        address: 5,
        value: one(1) as u32,
    }));
    let mut step_actions = CellActions::new();
    let mut executed = 0;
    loop {
        let outcome = step_vm.step_instruction(&genome, &inputs, &mut step_actions);
        if outcome.executed {
            executed += 1;
        }
        if outcome.tick_finished {
            break;
        }
    }
    assert_eq!(executed, 4);
    assert_eq!(step_vm.state.memory_word(5), one(1) as u32);
}

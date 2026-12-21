use proptest::prelude::*;
use vitagene_genevm::*;
use vitagene_genome::{
    Channel, CompareOp, Condition, ConditionSource, Gene, Genome, Instruction, Opcode, Promoter,
    PromoterLogic, Q16_ONE, ScanChannel, assemble,
};

const DOC_PROGRAM: &str = r#"
GENE FindFood
    SENSE NUTRIENTS -> R0
    GRADIENT NUTRIENTS -> R1
    CMP R0, 20
    JGE Consume
    ROTATE R1
    THRUST 0.8
    HALT

Consume:
    ABSORB NUTRIENTS, 5
    HALT
END

GENE Reproduction
    SENSE ENERGY -> R0
    CMP R0, 150
    JLT Exit
    REPLICATE
    DIVIDE
Exit:
    HALT
END
"#;

fn one(value: i32) -> i32 {
    value * Q16_ONE
}

#[test]
fn config_has_positive_costs_for_all_opcodes() {
    let config = VmConfig::default();
    assert_eq!(U_RAW, 256);
    assert_eq!(config.instructions_per_tick, 32);
    assert_eq!(config.max_actions_per_tick, 64);
    assert_eq!(config.gene_activation_base_cost, U_RAW);
    assert_eq!(config.fault_cost, U_RAW);
    assert!(config.gene_activation_base_cost > 0);
    assert!(config.fault_cost > 0);
    for op in Opcode::ALL {
        assert!(
            config.costs[op.as_u8() as usize] > 0,
            "opcode {} has non-positive cost",
            op.mnemonic()
        );
        assert_eq!(
            config.instruction_cost(Some(op)),
            config.costs[op.as_u8() as usize]
        );
    }
    // Default u-scale calibration (ADR-0007).
    let expected_costs = [
        (Opcode::Add, 1),
        (Opcode::Sub, 1),
        (Opcode::Min, 1),
        (Opcode::Max, 1),
        (Opcode::Cmp, 1),
        (Opcode::And, 1),
        (Opcode::Or, 1),
        (Opcode::Not, 1),
        (Opcode::Jmp, 1),
        (Opcode::Jeq, 1),
        (Opcode::Jne, 1),
        (Opcode::Jlt, 1),
        (Opcode::Jge, 1),
        (Opcode::Skip, 1),
        (Opcode::Halt, 1),
        (Opcode::Inc, 1),
        (Opcode::Dec, 1),
        (Opcode::Mul, 2),
        (Opcode::Div, 3),
        (Opcode::Load, 2),
        (Opcode::Store, 2),
        (Opcode::Sense, 2),
        (Opcode::Gradient, 3),
        (Opcode::Scan, 4),
        (Opcode::Move, 2),
        (Opcode::Rotate, 2),
        (Opcode::Thrust, 2),
        (Opcode::Absorb, 2),
        (Opcode::Synthesize, 2),
        (Opcode::Convert, 2),
        (Opcode::Emit, 2),
        (Opcode::Receive, 2),
        (Opcode::Attach, 2),
        (Opcode::Detach, 2),
        (Opcode::Transfer, 2),
        (Opcode::Replicate, 2),
        (Opcode::Divide, 2),
        (Opcode::Express, 2),
        (Opcode::Silence, 2),
        (Opcode::Repair, 2),
        (Opcode::Reinforce, 2),
        (Opcode::Digest, 3),
        (Opcode::Puncture, 3),
        (Opcode::Exchange, 3),
        (Opcode::Integrate, 3),
    ];
    assert_eq!(expected_costs.len(), Opcode::ALL.len());
    for (op, units) in expected_costs {
        assert_eq!(
            config.instruction_cost(Some(op)),
            units * U_RAW,
            "unexpected cost for {}",
            op.mnemonic()
        );
    }
    assert_eq!(config.instruction_cost(None), config.fault_cost);
    let mut weird = VmConfig::default();
    weird.costs[Opcode::Add.as_u8() as usize] = -5;
    weird.gene_activation_base_cost = -10;
    assert_eq!(weird.instruction_cost(Some(Opcode::Add)), 0);
    let mut gene = Gene::new("G", vec![Instruction::encode(Opcode::Halt, 0, 0, 0, 0)]);
    gene.expression_cost = -7;
    assert_eq!(weird.gene_activation_cost(&gene), 0);
    gene.expression_cost = 2 * Q16_ONE;
    // Gene expression_cost is raw Q16.16 and added as-is.
    assert_eq!(weird.gene_activation_cost(&gene), 2 * Q16_ONE);
}

#[test]
fn docs_findfood_reproduction_program_runs_and_emits_expected_intents() {
    let genome = assemble(DOC_PROGRAM).unwrap();
    let config = VmConfig::default();
    let mut vm = GeneVm::with_fuel(config.clone(), one(1000));
    let inputs = SenseInputs::new()
        .with_channel(Channel::Nutrients, one(25))
        .with_channel(Channel::Energy, one(100))
        .with_gradient(Channel::Nutrients, 32_768);
    let mut actions = CellActions::new();

    let report = vm.run_tick(&genome, &inputs, &mut actions);
    assert_eq!(report.tick, 1);
    assert_eq!(report.stop_reason, StopReason::AllGenesDone);
    assert_eq!(report.executed_instructions, 13);
    assert_eq!(report.faults, 0);
    assert_eq!(report.genes_activated, vec![0, 1]);
    assert_eq!(report.genes_halted, vec![0, 1]);
    assert_eq!(report.actions_emitted, 1);

    assert_eq!(
        actions.as_slice(),
        &[ActionIntent::Absorb {
            channel: Channel::Nutrients as u8,
            amount: one(5)
        }]
    );
    assert_eq!(actions.len(), 1);
    assert!(!actions.is_empty());
    assert_eq!(actions.get(0), actions.iter().next());

    // Expression: 2 genes * 1u. Instructions: FindFood = 14u, Repro = 7u.
    assert_eq!(report.expression_fuel_spent, 2 * U_RAW);
    assert_eq!(report.instruction_fuel_spent, 21 * U_RAW);
    assert_eq!(report.total_fuel_spent, 23 * U_RAW);
    assert_eq!(report.fuel_remaining, one(1000) - 23 * U_RAW);
    assert_eq!(vm.state.fuel, one(1000) - 23 * U_RAW);
    assert_eq!(vm.state.tick, 1);
    assert!(vm.state.halted);
    assert_eq!(vm.state.active_gene, NO_GENE);
    assert_eq!(vm.state.ip, 0);
    assert_eq!(vm.state.faults, 0);
    // Reproduction's pseudo-instruction CMP R0, 150 uses R1 as its scratch
    // register (lowest register unused by that gene), so R1 becomes 150.0;
    // R0 holds the sensed energy.
    assert_eq!(vm.state.register(0), one(100));
    assert_eq!(vm.state.register(1), one(150));
    assert!(vm.state.flags.lt);
    assert!(!vm.state.flags.eq);

    // Trace: 13 events, fields populated.
    assert_eq!(vm.trace.len(), 13);
    let first = vm.trace.get(0).unwrap();
    assert_eq!(first.tick, 1);
    assert_eq!(first.gene, 0);
    assert_eq!(first.ip, 0);
    assert_eq!(first.opcode, Some(Opcode::Sense));
    assert_eq!(first.reg_write, Some((0, one(25))));
    assert_eq!(first.fuel_delta, -(2 * U_RAW));
    assert!(!first.fault);
    assert_eq!(first.fault_kind, None);
    assert_eq!(first.action, None);
    let absorb = vm.trace.get(6).unwrap();
    assert_eq!(absorb.opcode, Some(Opcode::Absorb));
    assert_eq!(
        absorb.action,
        Some(ActionIntent::Absorb {
            channel: 0,
            amount: one(5)
        })
    );
    assert!(!absorb.fault);
    let last = vm.trace.latest().unwrap();
    assert_eq!(last.gene, 1);
    assert_eq!(last.opcode, Some(Opcode::Halt));
}

#[test]
fn docs_program_takes_low_food_path_and_reproduces_when_energy_high() {
    let genome = assemble(DOC_PROGRAM).unwrap();
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(1000));
    let inputs = SenseInputs::new()
        .with_channel(Channel::Nutrients, one(5))
        .with_channel(Channel::Energy, one(200))
        .with_gradient(Channel::Nutrients, 32_768);
    let mut actions = CellActions::new();
    let report = vm.run_tick(&genome, &inputs, &mut actions);
    assert_eq!(report.stop_reason, StopReason::AllGenesDone);
    assert_eq!(report.executed_instructions, 9 + 7);
    assert_eq!(
        actions.as_slice(),
        &[
            ActionIntent::Rotate { delta: 32_768 },
            ActionIntent::Thrust { force: 52_429 },
            ActionIntent::Replicate,
            ActionIntent::Divide,
        ]
    );
    assert!(vm.state.flags.gt); // last CMP 200 vs 150 -> 200 > 150
    assert_eq!(report.faults, 0);
    // No action emitted by the path not taken beyond the expected sequence.
    assert_eq!(report.genes_activated, vec![0, 1]);
}

#[test]
fn infinite_loop_is_truncated_by_budget() {
    let genome = assemble("GENE Loop\nLoop:\n    ADD R0, R0, R1\n    JMP Loop\nEND\n").unwrap();
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(100));
    let inputs = SenseInputs::new();
    let mut actions = CellActions::new();
    let report = vm.run_tick(&genome, &inputs, &mut actions);
    assert_eq!(report.stop_reason, StopReason::BudgetExhausted);
    assert_eq!(report.executed_instructions, 32);
    assert_eq!(report.expression_fuel_spent, U_RAW);
    assert_eq!(report.instruction_fuel_spent, 32 * U_RAW);
    assert_eq!(report.total_fuel_spent, 33 * U_RAW);
    assert_eq!(report.fuel_remaining, one(100) - 33 * U_RAW);
    assert_eq!(report.genes_activated, vec![0]);
    assert!(report.genes_halted.is_empty());
    assert!(vm.state.fuel >= 0);
    assert_eq!(vm.trace.len(), 32);
    // Next tick resumes from the gene start and is again bounded.
    let report2 = vm.run_tick(&genome, &inputs, &mut actions);
    assert_eq!(report2.tick, 2);
    assert_eq!(report2.executed_instructions, 32);
    assert_eq!(report2.fuel_remaining, one(100) - 66 * U_RAW);

    // Custom budget 5: activation 1u + 5 instructions * 1u.
    let config = VmConfig {
        instructions_per_tick: 5,
        ..VmConfig::default()
    };
    let mut vm = GeneVm::with_fuel(config, one(100));
    let report = vm.run_tick(&genome, &inputs, &mut actions);
    assert_eq!(report.stop_reason, StopReason::BudgetExhausted);
    assert_eq!(report.executed_instructions, 5);
    assert_eq!(report.total_fuel_spent, 6 * U_RAW);
}

#[test]
fn fuel_starvation_stops_without_going_into_debt() {
    let genome = assemble(
        "GENE Spend COST 2\n    ADD R0, R0, R0\n    ADD R0, R0, R0\n    ADD R0, R0, R0\n    ADD R0, R0, R0\n    HALT\nEND\n",
    )
    .unwrap();
    let inputs = SenseInputs::new();
    let mut actions = CellActions::new();

    // Activation = base 1u + gene COST 2.0E (expression_cost is raw Q16.16)
    // = 1u + 2E. Each ADD costs 1u. Fuel = 2E + 4.5u -> after activation 3.5u
    // -> 3 ADDs -> 0.5u left, 4th ADD unaffordable.
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(2) + 4 * U_RAW + U_RAW / 2);
    let report = vm.run_tick(&genome, &inputs, &mut actions);
    assert_eq!(report.stop_reason, StopReason::OutOfFuel);
    assert_eq!(report.executed_instructions, 3);
    assert_eq!(report.genes_activated, vec![0]);
    assert_eq!(report.expression_fuel_spent, one(2) + U_RAW);
    assert_eq!(report.instruction_fuel_spent, 3 * U_RAW);
    assert_eq!(report.total_fuel_spent, one(2) + 4 * U_RAW);
    assert_eq!(vm.state.fuel, U_RAW / 2);
    assert!(vm.state.fuel >= 0);
    assert!(vm.state.halted);

    // Next tick cannot even pay gene activation.
    let report = vm.run_tick(&genome, &inputs, &mut actions);
    assert_eq!(report.stop_reason, StopReason::OutOfFuel);
    assert_eq!(report.executed_instructions, 0);
    assert_eq!(report.genes_activated, Vec::<u16>::new());
    assert_eq!(vm.state.fuel, U_RAW / 2);

    // Fuel 1.5u: can activate (1u) but cannot pay the first ADD (1u).
    let genome_plain = assemble("GENE G\n    ADD R0, R0, R0\n    HALT\nEND\n").unwrap();
    let mut vm = GeneVm::with_fuel(VmConfig::default(), U_RAW + U_RAW / 2);
    let report = vm.run_tick(&genome_plain, &inputs, &mut actions);
    assert_eq!(report.stop_reason, StopReason::OutOfFuel);
    assert_eq!(report.executed_instructions, 0);
    assert_eq!(report.fuel_remaining, U_RAW / 2);
    assert_eq!(report.genes_activated, vec![0]);

    // Zero fuel: no activation, no debt.
    let mut vm = GeneVm::with_fuel(VmConfig::default(), 0);
    let report = vm.run_tick(&genome_plain, &inputs, &mut actions);
    assert_eq!(report.stop_reason, StopReason::OutOfFuel);
    assert_eq!(report.total_fuel_spent, 0);
    assert_eq!(vm.state.fuel, 0);
    // Negative initial fuel is clamped to zero.
    let vm = GeneVm::with_fuel(VmConfig::default(), -100);
    assert_eq!(vm.state.fuel, 0);
}

#[test]
fn invalid_opcodes_and_operands_are_safe_faults() {
    let insns = vec![
        // 0: unknown opcode 63
        Instruction::from_word(0xFC00_0000),
        // 1: LOAD mode 1 pool index 5, constant pool is empty -> fault, rd unchanged
        Instruction::encode_unsigned(Opcode::Load, 0, 0, 1, 5),
        // 2: JMP +50 out of range -> fault, ignored (falls through)
        Instruction::encode(Opcode::Jmp, 0, 0, 0, 50),
        // 3: LOAD R0, [R1 + 0] with R1 = 100.0 -> address 100 OOB -> fault, rd unchanged
        Instruction::encode(Opcode::Load, 0, 1, 0, 0),
        // 4: DIV R2, R0, R3 with R3 = 0 -> fault, R2 = 0
        Instruction::encode(Opcode::Div, 2, 0, 3, 0),
        // 5: ADD R4, R0, R1 -> normal execution
        Instruction::encode(Opcode::Add, 4, 0, 1, 0),
        // 6: LOAD mode 3 (invalid) -> fault, rd unchanged
        Instruction::encode(Opcode::Load, 5, 0, 3, 0),
        // 7: STORE with rb != 0 -> fault, memory unchanged
        Instruction::encode(Opcode::Store, 0, 1, 1, 0),
        // 8: EXPRESS out of range -> fault, no intent
        Instruction::encode_unsigned(Opcode::Express, 0, 0, 0, 99),
        // 9: SILENCE out of range -> fault, no intent
        Instruction::encode_unsigned(Opcode::Silence, 0, 0, 0, 99),
        // 10: HALT
        Instruction::encode(Opcode::Halt, 0, 0, 0, 0),
    ];
    let genome = Genome::new(vec![Gene::new("Bad", insns)]);
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(100));
    vm.state.set_register(0, 777);
    vm.state.set_register(1, one(100));
    vm.state.set_register(5, 999);
    vm.state.set_memory_word(15, 0x1234_5678);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    assert_eq!(report.stop_reason, StopReason::AllGenesDone);
    assert_eq!(report.executed_instructions, 11);
    assert_eq!(report.genes_halted, vec![0]);
    assert_eq!(report.genes_activated, vec![0]);
    // Faults: unknown opcode, pool OOB, jump OOB, memory OOB, div0, load mode,
    // store rb, express OOB, silence OOB = 9.
    assert_eq!(report.faults, 9);
    assert_eq!(vm.state.faults, 9);
    assert_eq!(vm.state.last_fault, Some(FaultKind::InvalidOperand));
    // Faulting LOADs left their destination registers unchanged.
    assert_eq!(vm.state.register(0), 777);
    assert_eq!(vm.state.register(2), 0);
    assert_eq!(vm.state.register(4), 777 + one(100));
    assert_eq!(vm.state.register(5), 999);
    assert_eq!(vm.state.memory_word(15), 0x1234_5678);
    // Costs (u): unknown/fault 1 + load 2 + jmp 1 + load 2 + div 3 + add 1
    // + load 2 + store 2 + express 2 + silence 2 + halt 1 = 19u.
    assert_eq!(report.instruction_fuel_spent, 19 * U_RAW);
    assert_eq!(report.expression_fuel_spent, U_RAW);
    assert_eq!(report.total_fuel_spent, 20 * U_RAW);
    // The faulting opcodes did not emit intents (Load/Jmp/etc. plus failed Express/Silence).
    assert_eq!(report.actions_emitted, 0);
    let trace = vm.trace.to_vec();
    assert_eq!(trace.len(), 11);
    assert_eq!(trace[0].opcode, None);
    assert!(trace[0].fault);
    assert_eq!(trace[0].word, 0xFC00_0000);
    let expected_faults = [
        Some(FaultKind::UnknownOpcode),
        Some(FaultKind::InvalidAddress), // pool OOB
        Some(FaultKind::InvalidJump),    // jump OOB
        Some(FaultKind::InvalidAddress), // memory address OOB
        Some(FaultKind::DivisionByZero), // div0
        None,
        Some(FaultKind::InvalidOperand), // load mode 3
        Some(FaultKind::InvalidOperand), // store rb != 0
        Some(FaultKind::InvalidOperand), // express OOB
        Some(FaultKind::InvalidOperand), // silence OOB
        None,
    ];
    for (index, expected) in expected_faults.into_iter().enumerate() {
        assert_eq!(trace[index].fault_kind, expected, "trace[{index}]");
        assert_eq!(trace[index].fault, expected.is_some(), "trace[{index}]");
        assert_eq!(trace[index].tick, 1);
        assert_eq!(trace[index].gene, 0);
    }
    assert_eq!(trace[10].opcode, Some(Opcode::Halt));
    // Out-of-range jump fell through to the LOAD at ip 3.
    assert_eq!(trace[3].ip, 3);
}

#[test]
fn arithmetic_memory_and_q16_semantics() {
    let src = r#"
CONST 1.5
GENE Math
    LOAD R0, #10
    LOAD R1, #3
    ADD R2, R0, R1
    SUB R3, R0, R1
    MUL R4, R0, R1
    DIV R5, R0, R1
    MIN R6, R0, R1
    MAX R7, R0, R1
    AND R8, R0, R1
    OR R9, R0, R1
    NOT R10, R0
    INC R11, R0
    DEC R12, R0
    STORE R0, [R1 + 0]
    LOAD R13, [R1 + 0]
    LOAD R14, POOL[0]
    LOAD R15, 2.25
    HALT
END
"#;
    let genome = assemble(src).unwrap();
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(100));
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    assert_eq!(report.stop_reason, StopReason::AllGenesDone);
    assert_eq!(report.faults, 0);
    let a = one(10);
    let b = one(3);
    assert_eq!(vm.state.register(2), a + b);
    assert_eq!(vm.state.register(3), a - b);
    assert_eq!(vm.state.register(4), one(30));
    assert_eq!(vm.state.register(5), 218_453); // 10/3 in Q16.16, truncated
    assert_eq!(vm.state.register(6), b);
    assert_eq!(vm.state.register(7), a);
    assert_eq!(vm.state.register(8), a & b);
    assert_eq!(vm.state.register(9), a | b);
    assert_eq!(vm.state.register(10), !a);
    assert_eq!(vm.state.register(11), one(11));
    assert_eq!(vm.state.register(12), one(9));
    assert_eq!(vm.state.register(13), one(10));
    // Memory word 3 holds R0; word 0 untouched.
    assert_eq!(vm.state.memory_word(3), one(10) as u32);
    assert_eq!(vm.state.memory_word(0), 0);
    assert_eq!(vm.state.register(14), 98_304); // 1.5
    // LOAD R15, 2.25 was encoded as pool constant load into R15.
    assert_eq!(vm.state.register(15), 147_456);

    // Saturation / overflow handling.
    let sat_src = "GENE Sat\n    LOAD R0, #-1\n    SUB R1, R0, R0\n    HALT\nEND\n";
    // immediate -1 => -1.0 in R0; SUB R1 R0 R0 = 0.
    let genome = assemble(sat_src).unwrap();
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(100));
    vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    assert_eq!(vm.state.register(0), -one(1));
    assert_eq!(vm.state.register(1), 0);
}

#[test]
fn mul_matches_fx_rounding_and_saturation() {
    let genome = assemble(
        r#"
GENE MulSem
    MUL R10, R0, R1
    MUL R11, R2, R1
    MUL R12, R0, R3
    MUL R13, R4, R4
    MUL R14, R5, R6
    HALT
END
"#,
    )
    .unwrap();
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(10));
    // Raw Q16.16 values: R1 = 0.5; R0/R2 = +/-1 raw (one LSB).
    vm.state.set_register(0, 1);
    vm.state.set_register(1, 32_768);
    vm.state.set_register(2, -1);
    vm.state.set_register(3, 32_767);
    vm.state.set_register(4, i32::MAX);
    vm.state.set_register(5, i32::MIN);
    vm.state.set_register(6, i32::MAX);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    assert_eq!(report.stop_reason, StopReason::AllGenesDone);
    assert_eq!(report.faults, 0);
    // Exact half LSB rounds away from zero; just below half rounds to zero.
    assert_eq!(vm.state.register(10), 1);
    assert_eq!(vm.state.register(11), -1);
    assert_eq!(vm.state.register(12), 0);
    // Overflow saturates to i32::MAX / i32::MIN, never panics.
    assert_eq!(vm.state.register(13), i32::MAX);
    assert_eq!(vm.state.register(14), i32::MIN);
}

#[test]
fn div_truncates_toward_zero_and_saturates() {
    let genome = assemble(
        r#"
GENE DivSem
    DIV R2, R0, R1
    DIV R5, R3, R4
    DIV R7, R3, R6
    DIV R10, R8, R9
    DIV R12, R3, R11
    HALT
END
"#,
    )
    .unwrap();
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(10));
    vm.state.set_register(0, -65_536); // -1.0
    vm.state.set_register(1, 196_608); // 3.0
    vm.state.set_register(3, i32::MIN);
    vm.state.set_register(4, -1); // raw -1 edge
    vm.state.set_register(6, 1); // raw +1 edge
    vm.state.set_register(8, i32::MAX);
    vm.state.set_register(9, 1);
    vm.state.set_register(11, -65_536); // -1.0
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    assert_eq!(report.stop_reason, StopReason::AllGenesDone);
    assert_eq!(report.faults, 0);
    // -1.0 / 3.0 truncates toward zero -> raw -21845.
    assert_eq!(vm.state.register(2), -21_845);
    // Extreme ratios saturate instead of overflowing or panicking.
    assert_eq!(vm.state.register(5), i32::MAX); // i32::MIN / -1 raw
    assert_eq!(vm.state.register(7), i32::MIN); // i32::MIN / +1 raw
    assert_eq!(vm.state.register(10), i32::MAX); // i32::MAX / +1 raw
    assert_eq!(vm.state.register(12), i32::MAX); // i32::MIN / -1.0
}

#[test]
fn last_word_store_load_and_oob_access_do_not_modify_state() {
    let genome = assemble(
        r#"
GENE Mem
    LOAD R0, #100
    LOAD R1, #15
    STORE R0, [R1 + 0]
    LOAD R2, [R1 + 0]
    LOAD R6, #55
    LOAD R3, #16
    STORE R6, [R3 + 0]
    LOAD R4, [R3 + 0]
    LOAD R5, #-1
    STORE R6, [R5 + 0]
    HALT
END
"#,
    )
    .unwrap();
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(10));
    vm.state.set_register(4, 0x1234_5678);
    vm.state.set_memory_word(0, 0xAAAA_BBBB);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    assert_eq!(report.stop_reason, StopReason::AllGenesDone);
    assert_eq!(report.executed_instructions, 11);
    assert_eq!(report.faults, 3);
    assert_eq!(vm.state.last_fault, Some(FaultKind::InvalidAddress));
    // Valid access to the last word (15) stores and loads correctly.
    assert_eq!(vm.state.memory_word(15), one(100) as u32);
    assert_eq!(vm.state.register(2), one(100));
    // OOB STORE (+16) did not clamp to word 15; OOB LOAD (+16) left R4 intact.
    assert_eq!(vm.state.memory_word(15), one(100) as u32);
    assert_eq!(vm.state.memory_word(0), 0xAAAA_BBBB);
    assert_eq!(vm.state.register(4), 0x1234_5678);
    // OOB STORE (-1) did not wrap or touch word 0.
    assert_eq!(vm.state.memory_word(0), 0xAAAA_BBBB);
    let faults: Vec<Option<FaultKind>> = vm.trace.iter().map(|ev| ev.fault_kind).collect();
    assert_eq!(faults.len(), 11);
    assert_eq!(faults.iter().filter(|f| f.is_some()).count(), 3);
    assert_eq!(faults[6], Some(FaultKind::InvalidAddress));
    assert_eq!(faults[7], Some(FaultKind::InvalidAddress));
    assert_eq!(faults[9], Some(FaultKind::InvalidAddress));
}

#[test]
fn invalid_jumps_fault_without_jumping() {
    let insns = vec![
        // 0: JEQ with eq=false -> not taken, target not validated (no fault).
        Instruction::encode(Opcode::Jeq, 0, 0, 0, 50),
        // 1: JMP +50 -> target 52 out of range -> fault, fall through.
        Instruction::encode(Opcode::Jmp, 0, 0, 0, 50),
        // 2: JMP -5 -> target -3 out of range -> fault, fall through.
        Instruction::encode(Opcode::Jmp, 0, 0, 0, -5),
        // 3: JMP +3 -> target 7 == gene_len -> out of range -> fault.
        Instruction::encode(Opcode::Jmp, 0, 0, 0, 3),
        // 4: CMP R0, R1 (both 0) -> eq=true.
        Instruction::encode(Opcode::Cmp, 0, 0, 1, 0),
        // 5: JEQ +50 taken -> invalid target -> fault, fall through.
        Instruction::encode(Opcode::Jeq, 0, 0, 0, 50),
        // 6: HALT.
        Instruction::encode(Opcode::Halt, 0, 0, 0, 0),
    ];
    let genome = Genome::new(vec![Gene::new("Jumps", insns)]);
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(10));
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut CellActions::new());
    assert_eq!(report.stop_reason, StopReason::AllGenesDone);
    assert_eq!(report.executed_instructions, 7);
    assert_eq!(report.faults, 4);
    assert_eq!(vm.state.faults, 4);
    assert_eq!(vm.state.last_fault, Some(FaultKind::InvalidJump));
    let trace = vm.trace.to_vec();
    assert_eq!(trace.len(), 7);
    for (index, event) in trace.iter().enumerate() {
        assert_eq!(event.ip as usize, index, "sequential fallthrough");
    }
    assert_eq!(trace[0].fault_kind, None);
    assert_eq!(trace[1].fault_kind, Some(FaultKind::InvalidJump));
    assert_eq!(trace[2].fault_kind, Some(FaultKind::InvalidJump));
    assert_eq!(trace[3].fault_kind, Some(FaultKind::InvalidJump));
    assert_eq!(trace[4].fault_kind, None);
    assert_eq!(trace[5].fault_kind, Some(FaultKind::InvalidJump));
    assert_eq!(trace[6].fault_kind, None);
    // Costs: 6 instructions at 1u each + HALT 1u = 7u, +1u activation.
    assert_eq!(report.instruction_fuel_spent, 7 * U_RAW);
    assert_eq!(report.expression_fuel_spent, U_RAW);
    assert_eq!(report.total_fuel_spent, 8 * U_RAW);
}

#[test]
fn tick_boundaries_reset_gene_and_ip_atomically() {
    let genome = assemble(
        "GENE G\n    ADD R0, R0, R0\n    ADD R0, R0, R0\n    ADD R0, R0, R0\n    HALT\nEND\n",
    )
    .unwrap();
    let config = VmConfig {
        instructions_per_tick: 2,
        ..VmConfig::default()
    };
    let mut vm = GeneVm::with_fuel(config, one(10));
    vm.state.set_register(0, 1);
    let mut actions = CellActions::new();
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut actions);
    assert_eq!(report.stop_reason, StopReason::BudgetExhausted);
    assert_eq!(report.executed_instructions, 2);
    assert_eq!(vm.state.register(0), 4);
    // Tick end clears active gene and IP even though the gene was cut mid-way.
    assert_eq!(vm.state.active_gene, NO_GENE);
    assert_eq!(vm.state.ip, 0);
    assert!(vm.state.halted);
    let report2 = vm.run_tick(&genome, &SenseInputs::new(), &mut actions);
    assert_eq!(report2.tick, 2);
    // The gene restarts at instruction 0 (activation is paid again): two more
    // ADD instructions take 4 -> 8 -> 16.
    assert_eq!(report2.genes_activated, vec![0]);
    assert_eq!(report2.executed_instructions, 2);
    assert_eq!(report2.stop_reason, StopReason::BudgetExhausted);
    assert_eq!(report2.expression_fuel_spent, U_RAW);
    assert_eq!(report2.total_fuel_spent, 3 * U_RAW);
    assert_eq!(vm.state.register(0), 16);
    assert_eq!(vm.state.active_gene, NO_GENE);
    assert_eq!(vm.state.ip, 0);
}

#[test]
fn jumps_compares_skip_and_halting_current_gene() {
    let src = r#"
GENE Flow
    JMP Start
    HALT
Start:
    LOAD R0, #5
    LOAD R1, #5
    CMP R0, R1
    JEQ Eq
    HALT
Eq:
    LOAD R0, #7
    CMP R0, R1
    JNE NotEq
    HALT
NotEq:
    CMP R0, R1
    JGE Ge
    HALT
Ge:
    SKIP
    HALT
    LOAD R0, #9
    JMP End
    HALT
End:
    HALT
END
GENE After
    REPLICATE
    HALT
END
"#;
    let genome = assemble(src).unwrap();
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(100));
    let mut actions = CellActions::new();
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut actions);
    assert_eq!(report.stop_reason, StopReason::AllGenesDone);
    assert_eq!(report.faults, 0);
    assert_eq!(vm.state.register(0), one(9));
    // HALT in Flow stops only Flow; After still runs.
    assert_eq!(report.genes_activated, vec![0, 1]);
    assert_eq!(report.genes_halted, vec![0, 1]);
    assert_eq!(actions.as_slice(), &[ActionIntent::Replicate]);
    // JMP target labels resolved inside the gene.
    assert!(vm.trace.iter().all(|ev| ev.gene <= 1));
}

#[test]
fn all_action_intents_are_emitted_with_fields() {
    let src = r#"
GENE Actions
    LOAD R1, #2
    LOAD R2, #3
    MOVE R1, R2
    ROTATE R1
    THRUST R2
    ABSORB NUTRIENTS, R1
    SYNTHESIZE BIOMASS, R2
    CONVERT R1, NUTRIENTS, BIOMASS
    EMIT SIGNAL, R2
    RECEIVE 1 -> R3
    ATTACH R1
    DETACH R2
    TRANSFER R1, R2, NUTRIENTS
    REPLICATE
    DIVIDE
    EXPRESS 0
    SILENCE 1
    REPAIR R1
    REINFORCE R2
    DIGEST R1, R2
    PUNCTURE R2
    EXCHANGE R1
    INTEGRATE 2
    HALT
END
GENE Dormant WHEN NUTRIENTS < 0
    HALT
END
"#;
    let genome = assemble(src).unwrap();
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(1000));
    let inputs = SenseInputs::new()
        .with_channel(Channel::Nutrients, one(2))
        .with_received_signal(1, one(42));
    let mut actions = CellActions::new();
    let report = vm.run_tick(&genome, &inputs, &mut actions);
    assert_eq!(report.stop_reason, StopReason::AllGenesDone);
    assert_eq!(report.faults, 0);
    assert_eq!(report.genes_activated, vec![0]);
    assert_eq!(vm.state.register(3), one(42));
    assert!(!vm.state.epigenome.is_active(1));
    assert!(vm.state.epigenome.is_active(0));
    let expected = vec![
        ActionIntent::Move {
            heading: one(2),
            distance: one(3),
        },
        ActionIntent::Rotate { delta: one(2) },
        ActionIntent::Thrust { force: one(3) },
        ActionIntent::Absorb {
            channel: Channel::Nutrients as u8,
            amount: one(2),
        },
        ActionIntent::Synthesize {
            product: Channel::Biomass as u8,
            amount: one(3),
        },
        ActionIntent::Convert {
            from: Channel::Nutrients as u8,
            to: Channel::Biomass as u8,
            amount: one(2),
        },
        ActionIntent::Emit {
            channel: Channel::Signal as u8,
            strength: one(3),
        },
        ActionIntent::Receive { slot: 1 },
        ActionIntent::Attach { target: one(2) },
        ActionIntent::Detach { target: one(3) },
        ActionIntent::Transfer {
            substance: Channel::Nutrients as u8,
            amount: one(2),
            target: one(3),
        },
        ActionIntent::Replicate,
        ActionIntent::Divide,
        ActionIntent::Express { gene: 0 },
        ActionIntent::Silence { gene: 1 },
        ActionIntent::Repair { amount: one(2) },
        ActionIntent::Reinforce { amount: one(3) },
        ActionIntent::Digest {
            target: one(2),
            amount: one(3),
        },
        ActionIntent::Puncture { target: one(3) },
        ActionIntent::Exchange { partner: one(2) },
        ActionIntent::Integrate { locus: 2 },
    ];
    assert_eq!(actions.as_slice(), expected.as_slice());
    assert_eq!(expected.len(), 21);
    let names: Vec<&str> = expected.iter().map(ActionIntent::name).collect();
    assert_eq!(names.as_slice(), ActionIntent::ALL_NAMES.as_slice());
    assert_eq!(report.actions_emitted, 21);
}

#[test]
fn promoters_priorities_and_epigenome_regulation() {
    // Gene 0 (prio 10) silences gene 1; gene 2 (prio 5) expresses it again;
    // gene 1 (prio 0) then runs in the same tick.
    let src = r#"
GENE A PRIORITY 10
    SILENCE B
    HALT
END
GENE B PRIORITY 0
    REPLICATE
    HALT
END
GENE C PRIORITY 5
    EXPRESS B
    HALT
END
"#;
    let genome = assemble(src).unwrap();
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(100));
    let mut actions = CellActions::new();
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut actions);
    assert_eq!(report.stop_reason, StopReason::AllGenesDone);
    assert_eq!(report.genes_activated, vec![0, 2, 1]);
    assert_eq!(
        actions.as_slice(),
        &[
            ActionIntent::Silence { gene: 1 },
            ActionIntent::Express { gene: 1 },
            ActionIntent::Replicate,
        ]
    );
    assert_eq!(report.faults, 0);

    // Without C, B stays silenced on later ticks and its REPLICATE never fires.
    let silenced = assemble(
        "GENE A PRIORITY 10\n    SILENCE B\n    HALT\nEND\nGENE B PRIORITY 0\n    REPLICATE\n    HALT\nEND\n",
    )
    .unwrap();
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(100));
    let mut actions = CellActions::new();
    let report = vm.run_tick(&silenced, &SenseInputs::new(), &mut actions);
    assert_eq!(report.genes_activated, vec![0]);
    assert_eq!(actions.as_slice(), &[ActionIntent::Silence { gene: 1 }]);
    assert!(!vm.state.epigenome.is_active(1));
    let report = vm.run_tick(&silenced, &SenseInputs::new(), &mut actions);
    assert_eq!(report.genes_activated, vec![0]);
    assert_eq!(report.genes_halted, vec![0]);
    assert!(!vm.state.epigenome.is_active(1));

    // Promoter conditions: channel thresholds, ANY/ALL, gene activity mask.
    let conditional = assemble(
        "GENE EnergyGate PRIORITY 5 WHEN ALL ENERGY >= 50\n    REPLICATE\n    HALT\nEND\nGENE LightGate WHEN ANY NUTRIENTS > 100 OR LIGHT >= 2\n    DIVIDE\n    HALT\nEND\nGENE Follow WHEN ACTIVE:0 == 1\n    EMIT SIGNAL, 1\n    HALT\nEND\n",
    )
    .unwrap();
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(100));
    let mut actions = CellActions::new();
    let inputs = SenseInputs::new()
        .with_channel(Channel::Energy, one(10))
        .with_channel(Channel::Light, one(3));
    let report = vm.run_tick(&conditional, &inputs, &mut actions);
    // LightGate passes; Follow's ACTIVE:0 sees the default epigenome mask bit
    // for gene 0 (true), even though EnergyGate's promoter did not pass.
    assert_eq!(report.genes_activated, vec![1, 2]);
    assert_eq!(
        actions.as_slice(),
        &[
            ActionIntent::Divide,
            ActionIntent::Emit {
                channel: Channel::Signal as u8,
                strength: one(1)
            }
        ]
    );

    // Explicitly silencing gene 0 in the epigenome mask makes Follow inactive.
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(100));
    vm.state.epigenome = Epigenome::new(3);
    vm.state.epigenome.silence(0);
    let mut actions = CellActions::new();
    let report = vm.run_tick(&conditional, &inputs, &mut actions);
    assert_eq!(report.genes_activated, vec![1]);
    assert_eq!(actions.as_slice(), &[ActionIntent::Divide]);

    // Follow becomes active when gene 0 is in the epigenome mask (and EnergyGate passes).
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(100));
    let inputs = SenseInputs::new()
        .with_channel(Channel::Energy, one(60))
        .with_channel(Channel::Light, one(0))
        .with_channel(Channel::Nutrients, one(0));
    let mut actions = CellActions::new();
    let report = vm.run_tick(&conditional, &inputs, &mut actions);
    // EnergyGate runs; Follow's promoter sees ACTIVE:0 == 1 (mask bit true); LightGate fails.
    assert_eq!(report.genes_activated, vec![0, 2]);
    assert_eq!(
        actions.as_slice(),
        &[
            ActionIntent::Replicate,
            ActionIntent::Emit {
                channel: Channel::Signal as u8,
                strength: one(1)
            }
        ]
    );

    // Promoter logic model directly.
    let channels = inputs.channels;
    let p_all = Promoter::new(
        PromoterLogic::All,
        vec![
            Condition::channel(Channel::Energy, CompareOp::Ge, one(50)),
            Condition::channel(Channel::Light, CompareOp::Gt, one(0)),
        ],
    );
    assert!(!p_all.is_satisfied(&channels, &|_| false));
    let p_any = Promoter::new(PromoterLogic::Any, p_all.conditions.clone());
    assert!(p_any.is_satisfied(&channels, &|_| false));
    let p_gene = Promoter::new(
        PromoterLogic::All,
        vec![Condition {
            source: ConditionSource::GeneActive(3),
            op: CompareOp::Eq,
            threshold: Q16_ONE,
        }],
    );
    assert!(!p_gene.is_satisfied(&channels, &|idx| idx != 3));
    assert!(p_gene.is_satisfied(&channels, &|idx| idx == 3));
}

#[test]
fn priority_competition_under_budget() {
    let src = r#"
GENE High PRIORITY 10
Loop:
    ADD R0, R0, R1
    JMP Loop
END
GENE Low PRIORITY 0
    REPLICATE
    HALT
END
"#;
    let genome = assemble(src).unwrap();
    let config = VmConfig {
        instructions_per_tick: 3,
        ..VmConfig::default()
    };
    let mut vm = GeneVm::with_fuel(config, one(100));
    let mut actions = CellActions::new();
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut actions);
    assert_eq!(report.stop_reason, StopReason::BudgetExhausted);
    assert_eq!(report.genes_activated, vec![0]);
    assert!(actions.is_empty());

    // With more budget Low runs after High halts (make High HALT-ing variant).
    let src2 = r#"
GENE High PRIORITY 10
    ADD R0, R0, R1
    HALT
END
GENE Low PRIORITY 0
    REPLICATE
    HALT
END
"#;
    let genome = assemble(src2).unwrap();
    let config = VmConfig {
        instructions_per_tick: 3,
        ..VmConfig::default()
    };
    let mut vm = GeneVm::with_fuel(config, one(100));
    let mut actions = CellActions::new();
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut actions);
    assert_eq!(report.stop_reason, StopReason::BudgetExhausted);
    assert_eq!(report.genes_activated, vec![0, 1]);
    assert_eq!(report.executed_instructions, 3);
    assert_eq!(report.genes_halted, vec![0]);
    assert_eq!(actions.as_slice(), &[ActionIntent::Replicate]);
}

#[test]
fn last_instruction_on_budget_boundary_finishes_in_both_modes() {
    let budget = VmConfig::default().instructions_per_tick;
    for ending in ["HALT", "INC R0", "INC R0\n    HALT"] {
        let prefix = "    LOAD R0, #1\n".repeat((budget - 1) as usize);
        let genome = assemble(&format!("GENE Test\n{prefix}    {ending}\nEND\n")).unwrap();
        let mut vm = GeneVm::with_fuel(VmConfig::default(), one(1));
        let mut stepped = vm.clone();
        let mut actions = CellActions::new();
        let mut step_actions = CellActions::new();
        let inputs = SenseInputs::new();
        let report = vm.run_tick(&genome, &inputs, &mut actions);
        let expected = if ending.contains('\n') {
            StopReason::BudgetExhausted
        } else {
            StopReason::AllGenesDone
        };
        assert_eq!(report.stop_reason, expected);
        let mut spent = 0;
        for index in 1..=budget {
            let step = stepped.step_instruction(&genome, &inputs, &mut step_actions);
            assert_eq!(step.tick_finished, index == budget);
            assert_eq!(step.stop_reason, (index == budget).then_some(expected));
            spent -= step.fuel_delta;
        }
        assert_eq!(spent, report.total_fuel_spent);
        assert_eq!(vm.state, stepped.state);
        assert_eq!(vm.trace, stepped.trace);
        assert_eq!(actions, step_actions);
    }
}

#[test]
fn resume_after_genome_shrink_steps_into_remaining_gene() {
    let original =
        assemble("GENE Keep\n LOAD R2, #7\nEND\nGENE Gone PRIORITY 10\n REPLICATE\n HALT\nEND\n")
            .unwrap();
    let shortened = assemble("GENE Keep\n LOAD R2, #7\nEND\n").unwrap();
    let inputs = SenseInputs::new();
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(10));
    let mut actions = CellActions::new();
    let first = vm.step_instruction(&original, &inputs, &mut actions);
    assert_eq!(first.gene, 1);
    assert!(!first.tick_finished);
    assert_eq!(vm.state.ip, 1);

    let step = vm.step_instruction(&shortened, &inputs, &mut actions);
    assert_eq!((step.tick, step.gene, step.ip), (1, 0, 0));
    assert_eq!(step.opcode, Some(Opcode::Load));
    assert!(step.executed && step.tick_finished);
    assert_eq!(step.stop_reason, Some(StopReason::AllGenesDone));
    let cost = vm.config.gene_activation_cost(&shortened.genes[0])
        + vm.config.instruction_cost(Some(Opcode::Load));
    assert_eq!(step.fuel_delta, -cost);
    assert_eq!(vm.state.fuel, one(10) + first.fuel_delta - cost);
    assert_eq!(vm.state.register(2), one(7));
    assert_eq!(vm.state.faults, 0);
    assert_eq!(vm.trace.len(), 2);
    assert_eq!(actions.as_slice(), &[ActionIntent::Replicate]);
    assert_eq!((vm.state.active_gene, vm.state.ip), (NO_GENE, 0));
    assert!(!vm.is_tick_in_progress());
}

#[test]
fn resume_after_genome_shrink_finishes_tick_at_breakpoint() {
    let original =
        assemble("GENE Keep\n REPLICATE\nEND\nGENE Gone\n LOAD R1, #4\n HALT\nEND\n").unwrap();
    let shortened = assemble("GENE Keep\n REPLICATE\nEND\n").unwrap();
    let inputs = SenseInputs::new();
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(10));
    let mut actions = CellActions::new();
    let bp = vm.add_breakpoint(Breakpoint::any().gene(1).ip(1));
    let mut partial = vm.run_tick(&original, &inputs, &mut actions);
    assert_eq!(partial.stop_reason, StopReason::Breakpoint);
    assert_eq!(partial.executed_instructions, 2);
    assert!(vm.remove_breakpoint(bp));

    let mut fast = vm.clone();
    let mut fast_actions = actions.clone();
    let report = vm.run_tick(&shortened, &inputs, &mut actions);
    partial.stop_reason = StopReason::AllGenesDone;
    assert_eq!(report, partial);
    assert_eq!(vm.trace.len(), 2);
    assert_eq!(actions.as_slice(), &[ActionIntent::Replicate]);
    assert!(!vm.is_tick_in_progress());

    let summary = fast.run_tick_summary(&shortened, &inputs, &mut fast_actions);
    assert_eq!(summary.executed_instructions, report.executed_instructions);
    assert_eq!(summary.faults, report.faults);
    assert_eq!(fast.state, vm.state);
    assert_eq!(fast.trace, vm.trace);
    assert_eq!(fast_actions, actions);

    let next = vm.run_tick(&shortened, &inputs, &mut actions);
    assert_eq!(next.tick, 2);
    assert_eq!(next.executed_instructions, 1);
    assert_eq!(vm.state.epigenome.mask(), &[true]);
}

#[test]
fn breakpoints_pause_resume_and_do_not_change_results() {
    let genome = assemble(DOC_PROGRAM).unwrap();
    let inputs = SenseInputs::new()
        .with_channel(Channel::Nutrients, one(25))
        .with_channel(Channel::Energy, one(100))
        .with_gradient(Channel::Nutrients, 32_768);

    // Reference VM without breakpoints.
    let mut reference_vm = GeneVm::with_fuel(VmConfig::default(), one(1000));
    let mut reference_actions = CellActions::new();
    let reference_report = reference_vm.run_tick(&genome, &inputs, &mut reference_actions);

    // Breakpoint at gene 0, ip 3 (CMP).
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(1000));
    let bp_id = vm.add_breakpoint(Breakpoint::any().gene(0).ip(3));
    assert_eq!(vm.breakpoint_count(), 1);
    let mut actions = CellActions::new();
    let partial = vm.run_tick(&genome, &inputs, &mut actions);
    assert_eq!(partial.stop_reason, StopReason::Breakpoint);
    assert_eq!(partial.tick, 1);
    assert_eq!(partial.executed_instructions, 3);
    assert_eq!(partial.total_fuel_spent, one(1000) - partial.fuel_remaining);
    assert_eq!(
        partial.total_fuel_spent,
        partial.expression_fuel_spent + partial.instruction_fuel_spent
    );
    assert_eq!(partial.genes_activated, vec![0]);
    assert!(vm.is_tick_in_progress());
    assert!(!vm.state.halted);
    assert_eq!(vm.state.active_gene, 0);
    assert_eq!(vm.state.ip, 3);
    assert!(actions.is_empty());

    // Running again hits the same breakpoint deterministically.
    let again = vm.run_tick(&genome, &inputs, &mut actions);
    assert_eq!(again.stop_reason, StopReason::Breakpoint);
    assert_eq!(again.executed_instructions, 3);
    assert_eq!(again, partial);

    // Single-step executes exactly one instruction (the CMP at ip 3).
    let step = vm.step_instruction(&genome, &inputs, &mut actions);
    assert!(step.executed);
    assert_eq!(step.tick, 1);
    assert_eq!(step.gene, 0);
    assert_eq!(step.ip, 3);
    assert_eq!(step.opcode, Some(Opcode::Cmp));
    assert!(!step.fault);
    assert!(!step.tick_finished);
    assert_eq!(vm.state.ip, 4);
    assert!(vm.is_tick_in_progress());
    assert!(vm.trace.latest().unwrap().opcode == Some(Opcode::Cmp));

    // Remove the breakpoint and resume; final results match reference.
    assert!(vm.remove_breakpoint(bp_id));
    assert!(!vm.remove_breakpoint(bp_id));
    let resumed = vm.run_tick(&genome, &inputs, &mut actions);
    assert_eq!(resumed.stop_reason, StopReason::AllGenesDone);
    assert_eq!(resumed.executed_instructions, 13);
    assert_eq!(resumed.total_fuel_spent, reference_report.total_fuel_spent);
    assert_eq!(resumed.fuel_remaining, reference_report.fuel_remaining);
    assert_eq!(resumed.genes_activated, reference_report.genes_activated);
    assert_eq!(resumed.genes_halted, reference_report.genes_halted);
    assert_eq!(actions, reference_actions);
    assert_eq!(vm.state, reference_vm.state);
    assert_eq!(vm.trace, reference_vm.trace);
    assert!(!vm.is_tick_in_progress());

    // Condition breakpoint: register R0 becomes 25.0 after SENSE; stop before next ip.
    let cond_genome = assemble("GENE G\n    SENSE NUTRIENTS -> R0\n    HALT\nEND\n").unwrap();
    let cond_inputs = SenseInputs::new().with_channel(Channel::Nutrients, one(25));
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(100));
    let bp = vm.add_breakpoint(
        Breakpoint::any().condition(BreakCondition::RegisterAtLeast {
            register: 0,
            value: one(20),
        }),
    );
    let mut actions = CellActions::new();
    let report = vm.run_tick(&cond_genome, &cond_inputs, &mut actions);
    assert_eq!(report.stop_reason, StopReason::Breakpoint);
    assert_eq!(report.executed_instructions, 1);
    assert_eq!(vm.state.ip, 1);
    assert_eq!(vm.state.register(0), one(25));
    vm.remove_breakpoint(bp);
    let report = vm.run_tick(&cond_genome, &cond_inputs, &mut actions);
    assert_eq!(report.stop_reason, StopReason::AllGenesDone);
    assert_eq!(report.executed_instructions, 2);
    assert_eq!(report.tick, 1);

    // Breakpoint by gene: stops before first instruction of gene 1.
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(1000));
    let _bp = vm.add_breakpoint(Breakpoint::at_gene(1));
    let mut actions = CellActions::new();
    let report = vm.run_tick(&genome, &inputs, &mut actions);
    assert_eq!(report.stop_reason, StopReason::Breakpoint);
    assert_eq!(report.executed_instructions, 8);
    assert_eq!(report.genes_activated, vec![0, 1]);
    assert_eq!(vm.state.active_gene, 1);
    assert_eq!(vm.state.ip, 0);
    assert_eq!(actions.len(), 1); // Absorb emitted by gene 0 before gene 1 paused

    // Breakpoint conditions evaluate directly.
    let mut state = VmState::new(one(10));
    state.set_register(2, one(5));
    state.faults = 4;
    let word = Instruction::encode(Opcode::Add, 0, 0, 0, 0).word();
    let bp_reg = Breakpoint::any().condition(BreakCondition::RegisterEquals {
        register: 2,
        value: one(5),
    });
    assert!(bp_reg.matches(&state, 0, 0, word));
    let bp_reg_gene = Breakpoint::any()
        .gene(0)
        .condition(BreakCondition::RegisterEquals {
            register: 2,
            value: one(5),
        });
    assert!(bp_reg_gene.matches(&state, 0, 0, word));
    assert!(!bp_reg_gene.matches(&state, 1, 0, word));
    let bp_fuel = Breakpoint::any().condition(BreakCondition::FuelBelow(one(11)));
    assert!(bp_fuel.matches(&state, 0, 0, word));
    let bp_fault = Breakpoint::any().condition(BreakCondition::FaultsAtLeast(4));
    assert!(bp_fault.matches(&state, 0, 0, word));
    let bp_op = Breakpoint::any().condition(BreakCondition::Opcode(Opcode::Add));
    assert!(bp_op.matches(&state, 0, 0, word));
    assert!(!bp_op.matches(
        &state,
        0,
        0,
        Instruction::encode(Opcode::Halt, 0, 0, 0, 0).word()
    ));
    let bp_reg_oob = Breakpoint::any().condition(BreakCondition::RegisterEquals {
        register: 99,
        value: 0,
    });
    assert!(!bp_reg_oob.matches(&state, 0, 0, word));
}

#[test]
fn single_step_walks_program_like_run_tick() {
    let genome = assemble(DOC_PROGRAM).unwrap();
    let inputs = SenseInputs::new()
        .with_channel(Channel::Nutrients, one(25))
        .with_channel(Channel::Energy, one(100))
        .with_gradient(Channel::Nutrients, 32_768);

    let mut reference_vm = GeneVm::with_fuel(VmConfig::default(), one(1000));
    let mut reference_actions = CellActions::new();
    let reference_report = reference_vm.run_tick(&genome, &inputs, &mut reference_actions);

    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(1000));
    let mut actions = CellActions::new();
    let mut steps = Vec::new();
    for _ in 0..30 {
        let outcome = vm.step_instruction(&genome, &inputs, &mut actions);
        assert!(outcome.executed);
        steps.push(outcome.clone());
        if outcome.tick_finished {
            break;
        }
    }
    assert_eq!(steps.len(), 13);
    assert_eq!(steps[0].gene, 0);
    assert_eq!(steps[0].ip, 0);
    assert_eq!(steps[0].opcode, Some(Opcode::Sense));
    assert_eq!(steps[0].gene_activated, Some(0));
    assert_eq!(steps[0].action, None);
    // Step 8 is HALT of gene 0; tick continues with gene 1 on step 9.
    assert_eq!(steps[7].opcode, Some(Opcode::Halt));
    assert!(!steps[7].tick_finished);
    assert_eq!(steps[8].gene, 1);
    assert_eq!(steps[8].ip, 0);
    assert_eq!(steps[8].opcode, Some(Opcode::Sense));
    assert_eq!(steps[8].gene_activated, Some(1));
    // Activation (1u) + SENSE (2u) = 3u paid in this step.
    assert_eq!(steps[8].fuel_delta, -(3 * U_RAW));
    // Absorb emits its intent with fuel -2u (instruction only, activation was
    // already paid when the gene started).
    assert_eq!(
        steps[6].action,
        Some(ActionIntent::Absorb {
            channel: 0,
            amount: one(5)
        })
    );
    assert_eq!(steps[6].fuel_delta, -(2 * U_RAW));
    assert!(steps[12].tick_finished);
    assert_eq!(steps[12].stop_reason, Some(StopReason::AllGenesDone));
    assert!(!vm.is_tick_in_progress());
    assert_eq!(vm.state, reference_vm.state);
    assert_eq!(actions, reference_actions);
    assert_eq!(vm.trace, reference_vm.trace);
    assert_eq!(reference_report.total_fuel_spent, 23 * U_RAW);

    // Next step starts tick 2.
    let outcome = vm.step_instruction(&genome, &inputs, &mut actions);
    assert_eq!(outcome.tick, 2);
    assert!(outcome.executed);
    assert_eq!(outcome.gene, 0);
    assert!(actions.is_empty()); // new tick cleared actions
}

#[test]
fn trace_ring_buffer_is_bounded_and_optional() {
    let genome = assemble(DOC_PROGRAM).unwrap();
    let inputs = SenseInputs::new()
        .with_channel(Channel::Nutrients, one(25))
        .with_channel(Channel::Energy, one(100))
        .with_gradient(Channel::Nutrients, 32_768);

    let config = VmConfig {
        trace_capacity: 5,
        ..VmConfig::default()
    };
    let mut vm = GeneVm::with_fuel(config, one(1000));
    let mut actions = CellActions::new();
    vm.run_tick(&genome, &inputs, &mut actions);
    assert_eq!(vm.trace.capacity(), 5);
    assert_eq!(vm.trace.len(), 5);
    assert_eq!(vm.trace.dropped(), 8);
    let events = vm.trace.to_vec();
    assert_eq!(events.len(), 5);
    assert_eq!(events[0].gene, 1);
    assert_eq!(events[0].ip, 0);
    assert_eq!(events[0].opcode, Some(Opcode::Sense));
    assert_eq!(events[4].gene, 1);
    assert_eq!(events[4].opcode, Some(Opcode::Halt));
    assert_eq!(vm.trace.get(0), Some(&events[0]));
    assert_eq!(vm.trace.get(4), Some(&events[4]));
    assert_eq!(vm.trace.get(5), None);
    let collected: Vec<&TraceEvent> = vm.trace.iter().collect();
    assert_eq!(collected.len(), 5);
    assert_eq!(vm.trace.latest().unwrap().opcode, Some(Opcode::Halt));
    vm.clear_trace();
    assert!(vm.trace.is_empty());
    assert_eq!(vm.trace.dropped(), 8);

    // Capacity 0 stores nothing but counts drops.
    let config = VmConfig {
        trace_capacity: 0,
        ..VmConfig::default()
    };
    let mut vm = GeneVm::with_fuel(config, one(1000));
    let mut actions = CellActions::new();
    vm.run_tick(&genome, &inputs, &mut actions);
    assert!(vm.trace.is_empty());
    assert_eq!(vm.trace.dropped(), 13);

    // set_capacity shrinks and evicts oldest.
    let mut buffer = TraceBuffer::new(4);
    for i in 0..4u32 {
        let mut ev = vm.trace.latest().cloned().unwrap_or(TraceEvent {
            tick: 1,
            gene: 0,
            ip: 0,
            word: 0,
            opcode: None,
            reg_write: None,
            fuel_delta: 0,
            action: None,
            fault: false,
            fault_kind: None,
        });
        ev.ip = i;
        buffer.push(ev);
    }
    assert_eq!(buffer.len(), 4);
    buffer.set_capacity(2);
    assert_eq!(buffer.len(), 2);
    assert_eq!(buffer.get(0).unwrap().ip, 2);
    assert_eq!(buffer.dropped(), 2);
    buffer.set_capacity(0);
    assert!(buffer.is_empty());
}

#[test]
fn action_buffer_is_bounded() {
    let src =
        "GENE Spam\n    ROTATE R0\n    ROTATE R0\n    ROTATE R0\n    ROTATE R0\n    HALT\nEND\n";
    let genome = assemble(src).unwrap();
    let config = VmConfig {
        max_actions_per_tick: 2,
        ..VmConfig::default()
    };
    let mut vm = GeneVm::with_fuel(config, one(100));
    let mut actions = CellActions::new();
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut actions);
    assert_eq!(report.stop_reason, StopReason::AllGenesDone);
    assert_eq!(report.actions_emitted, 2);
    assert_eq!(actions.len(), 2);
    assert_eq!(actions.limit(), 2);
    assert_eq!(
        vm.trace
            .iter()
            .filter_map(|event| event.action)
            .collect::<Vec<_>>(),
        actions.as_slice()
    );
    let mut stepped = GeneVm::with_fuel(vm.config.clone(), one(100));
    let mut queued = CellActions::new();
    for i in 0..4 {
        let step = stepped.step_instruction(&genome, &SenseInputs::new(), &mut queued);
        assert_eq!(step.action, actions.get(i).copied());
    }
    assert_eq!(queued, actions);
    // A third push is rejected until cleared.
    assert!(!actions.push(ActionIntent::Divide));
    assert_eq!(actions.len(), 2);
    actions.clear();
    assert!(actions.is_empty());
    assert!(actions.push(ActionIntent::Divide));
    let _ = actions.as_slice();
    let v = actions.clone().into_vec();
    assert_eq!(v, vec![ActionIntent::Divide]);
}

#[test]
fn inputs_helpers_and_state_helpers() {
    let mut inputs = SenseInputs::new();
    inputs.set_channel(Channel::Light, one(3));
    inputs.set_gradient(Channel::Light, 123);
    inputs.set_scan(ScanChannel::Food, one(7));
    inputs.set_received_signal(3, 999);
    assert_eq!(inputs.channel_value(Channel::Light), one(3));
    assert_eq!(inputs.gradient_value(Channel::Light), 123);
    assert_eq!(inputs.scan_value(ScanChannel::Food), one(7));
    assert_eq!(inputs.received_signal(3), 999);
    assert_eq!(inputs.received_signal(99), 0);
    inputs.set_received_signal(99, 1);

    let mut state = VmState::new(one(5));
    assert_eq!(state.register(0), 0);
    assert_eq!(state.last_fault, None);
    for reg in 0..16u8 {
        state.set_register(reg, reg as i32);
        assert_eq!(state.register(reg), reg as i32);
    }
    state.set_register(99, 5);
    assert_eq!(state.register(99), 0);
    for addr in 0..16usize {
        state.set_memory_word(addr, addr as u32 * 7);
        assert_eq!(state.memory_word(addr), addr as u32 * 7);
    }
    state.set_memory_word(99, 5);
    assert_eq!(state.memory_word(99), 0);

    let mut epi = Epigenome::new(3);
    assert_eq!(epi.active_count(), 3);
    assert!(epi.silence(1));
    assert!(!epi.is_active(1));
    assert!(epi.express(1));
    assert!(epi.is_active(1));
    assert!(!epi.express(9));
    epi.prepare_for(5);
    assert_eq!(epi.mask().len(), 5);
    assert!(epi.is_active(4));
    epi.prepare_for(2);
    assert_eq!(epi.mask().len(), 2);

    let flags = CmpFlags::from_cmp(5, 5);
    assert!(flags.eq && flags.ge() && !flags.ne() && !flags.lt);
    let flags = CmpFlags::from_cmp(2, 5);
    assert!(flags.lt && flags.ne() && !flags.ge());
    let flags = CmpFlags::from_cmp(7, 5);
    assert!(flags.gt && flags.ge() && flags.ne() && !flags.lt);
    assert!(!CmpFlags::default().ge());
    assert!(!CmpFlags::default().ne());
}

#[test]
fn determinism_identical_runs_match() {
    let genome = assemble(DOC_PROGRAM).unwrap();
    let inputs = SenseInputs::new()
        .with_channel(Channel::Nutrients, one(25))
        .with_channel(Channel::Energy, one(100))
        .with_gradient(Channel::Nutrients, 32_768);
    let run = || {
        let mut vm = GeneVm::with_fuel(VmConfig::default(), one(1000));
        let mut actions = CellActions::new();
        let report = vm.run_tick(&genome, &inputs, &mut actions);
        (vm.state, vm.trace, actions, report)
    };
    assert_eq!(run(), run());
}

#[test]
fn exchange_and_hgt_actions_are_emitted() {
    let genome =
        assemble("GENE Hgt\n    LOAD R0, #4\n    EXCHANGE R0\n    INTEGRATE 9\n    HALT\nEND\n")
            .unwrap();
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(100));
    let mut actions = CellActions::new();
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut actions);
    assert_eq!(report.stop_reason, StopReason::AllGenesDone);
    assert_eq!(report.faults, 0);
    assert_eq!(
        actions.as_slice(),
        &[
            ActionIntent::Exchange { partner: one(4) },
            ActionIntent::Integrate { locus: 9 },
        ]
    );
}

#[test]
fn reset_and_clear_breakpoints() {
    let mut vm = GeneVm::with_fuel(VmConfig::default(), one(50));
    let genome = assemble("GENE G\n    LOAD R0, #1\n    HALT\nEND\n").unwrap();
    let mut actions = CellActions::new();
    let id = vm.add_breakpoint(Breakpoint::any());
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut actions);
    assert_eq!(report.stop_reason, StopReason::Breakpoint);
    assert!(vm.trace.is_empty());
    // Explicit step ignores breakpoints.
    let step = vm.step_instruction(&genome, &SenseInputs::new(), &mut actions);
    assert!(step.executed);
    assert_eq!(vm.trace.len(), 1);
    // Removing and clearing breakpoints allows the paused tick to resume.
    assert!(vm.remove_breakpoint(id));
    vm.clear_breakpoints();
    assert_eq!(vm.breakpoint_count(), 0);
    let report = vm.run_tick(&genome, &SenseInputs::new(), &mut actions);
    assert_eq!(report.stop_reason, StopReason::AllGenesDone);
    assert_eq!(report.executed_instructions, 2);
    assert_eq!(vm.trace.len(), 2);
    vm.reset(one(7));
    assert_eq!(vm.state.fuel, one(7));
    assert_eq!(vm.state.tick, 0);
    assert!(vm.trace.is_empty());
    assert!(!vm.is_tick_in_progress());
}

proptest! {
    #[test]
    fn proptest_random_bytecode_never_panics_and_is_bounded(
        genes in prop::collection::vec(
            (
                any::<i16>(),
                prop::collection::vec(any::<u32>(), 1..24),
            ),
            1..5usize,
        ),
        constants in prop::collection::vec(any::<i32>(), 0..8),
        channels in prop::collection::vec(any::<i32>(), 16),
        gradients in prop::collection::vec(any::<i32>(), 16),
        scan in prop::collection::vec(any::<i32>(), 16),
        signals in prop::collection::vec(any::<i32>(), 16),
        fuel in 0i32..(2000 * Q16_ONE),
        budget in 0u32..40,
        max_actions in 0usize..12,
        priority_seed in any::<u8>(),
    ) {
        let genome_genes: Vec<Gene> = genes
            .into_iter()
            .enumerate()
            .map(|(i, (priority, words))| {
                let priority = priority.wrapping_add(priority_seed as i16);
                let instructions = words.into_iter().map(Instruction::from_word).collect();
                Gene::new(format!("G{i}"), instructions).with_priority(priority)
            })
            .collect();
        let genome = Genome {
            genes: genome_genes,
            constants,
            noncoding: vec![],
            mutator: None,
        };
        let mut inputs = SenseInputs::new();
        for (i, v) in channels.into_iter().enumerate() {
            inputs.channels[i] = v;
        }
        for (i, v) in gradients.into_iter().enumerate() {
            inputs.gradients[i] = v;
        }
        for (i, v) in scan.into_iter().enumerate() {
            inputs.scan[i] = v;
        }
        for (i, v) in signals.into_iter().enumerate() {
            inputs.received_signals[i] = v;
        }
        let config = VmConfig {
            instructions_per_tick: budget,
            max_actions_per_tick: max_actions,
            trace_capacity: 16,
            ..VmConfig::default()
        };
        let mut vm = GeneVm::with_fuel(config.clone(), fuel);
        let mut actions = CellActions::new();
        let report = vm.run_tick(&genome, &inputs, &mut actions);
        prop_assert!(report.executed_instructions <= budget);
        prop_assert_eq!(report.fuel_remaining, vm.state.fuel);
        prop_assert!(vm.state.fuel >= 0);
        prop_assert_eq!(vm.state.fuel.saturating_add(report.total_fuel_spent), fuel);
        prop_assert!(actions.len() <= max_actions);
        prop_assert_eq!(report.actions_emitted as usize, actions.len());
        prop_assert!(vm.trace.len() <= 16);
        for ev in vm.trace.iter() {
            prop_assert_eq!(ev.tick, vm.state.tick);
            prop_assert!(ev.fuel_delta <= 0);
        }
        // Determinism: identical fresh run must produce identical output.
        let mut vm2 = GeneVm::with_fuel(config, fuel);
        let mut actions2 = CellActions::new();
        let report2 = vm2.run_tick(&genome, &inputs, &mut actions2);
        prop_assert_eq!(report, report2);
        prop_assert_eq!(vm.state, vm2.state);
        prop_assert_eq!(vm.trace, vm2.trace);
        prop_assert_eq!(actions, actions2);
    }
}

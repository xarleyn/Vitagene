use super::types::ConformanceStatus;

use vitagene_genome::{
    Channel, ISA_VERSION, MEMORY_BYTES, MEMORY_WORDS, OPCODE_COUNT, Opcode, Q16_ONE,
    REGISTER_COUNT, ScanChannel, opcode_descriptors,
};

use crate::config::{
    DEFAULT_INSTRUCTIONS_PER_TICK, DEFAULT_MAX_ACTIONS_PER_TICK, DEFAULT_TRACE_CAPACITY, U_RAW,
    VmConfig, default_opcode_cost_u,
};
use crate::inputs::{ActionIntent, CellActions, SenseInputs};
use crate::vm::{Breakpoint, GeneVm, StopReason};

use super::harness::{assemble_ok, check, finish};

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

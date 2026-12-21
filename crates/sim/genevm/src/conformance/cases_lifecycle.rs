use super::types::ConformanceStatus;

use vitagene_genome::Q16_ONE;

use crate::config::VmConfig;
use crate::inputs::{CellActions, SenseInputs};
use crate::state::NO_GENE;
use crate::vm::{GeneVm, StopReason};

use super::harness::{assemble_ok, check, finish};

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

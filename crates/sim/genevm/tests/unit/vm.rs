use super::*;

use vitagene_genome::{Channel, assemble};

use crate::config::VmConfig;
use crate::inputs::{CellActions, SenseInputs};

#[test]
fn scalar_summary_matches_full_tick_report() {
    let genome = assemble(include_str!(
        "../../../../../assets/genomes/reference/g0_phototroph.asm"
    ))
    .unwrap();
    for trace_capacity in [0usize, 64] {
        let config = VmConfig {
            trace_capacity,
            ..VmConfig::default()
        };
        let mut full_vm = GeneVm::with_fuel(config.clone(), 200_000);
        let mut summary_vm = GeneVm::with_fuel(config, 200_000);
        let mut inputs = SenseInputs::new();
        inputs.set_channel(Channel::Light, 65_536);
        inputs.set_channel(Channel::Nutrients, 24 * 65_536);
        inputs.set_channel(Channel::Energy, 512 * 256);
        for tick in 0..12 {
            let mut full_actions = CellActions::new();
            let mut summary_actions = CellActions::new();
            let full = full_vm.run_tick(&genome, &inputs, &mut full_actions);
            let summary = summary_vm.run_tick_summary(&genome, &inputs, &mut summary_actions);
            assert_eq!(full_vm.state, summary_vm.state, "state tick {tick}");
            assert_eq!(
                full_actions.as_slice(),
                summary_actions.as_slice(),
                "actions tick {tick}"
            );
            assert_eq!(full.executed_instructions, summary.executed_instructions);
            assert_eq!(full.faults, summary.faults);
            assert_eq!(
                full_vm.trace.len(),
                summary_vm.trace.len(),
                "trace length tick {tick}"
            );
            assert_eq!(full_vm.trace.dropped(), summary_vm.trace.dropped());
        }
    }
}

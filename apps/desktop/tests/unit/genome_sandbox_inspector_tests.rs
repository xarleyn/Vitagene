use super::*;
use vitagene_genome_lab::{Sandbox, SandboxConfig};

#[test]
fn sandbox_maps_priority_gene_and_expanded_words_to_utf8_source() {
    let source = "GENE First\n    HALT\nEND\n; Метка\nGENE Calc PRIORITY 3\nagain:\n    ADD R3, 1, 2\n    HALT\nEND\n";
    let mut sandbox = Sandbox::from_assembly(source, SandboxConfig::default()).unwrap();
    let explorer = ExplorerModel::new(source);
    for (ip, line) in [(0, 7), (1, 7), (2, 7), (3, 8)] {
        let step = sandbox.step().unwrap();
        let snapshot = sandbox.snapshot();
        let current = Executed::latest(&snapshot, Some(&step)).unwrap();
        assert_eq!((current.gene, current.ip), (1, ip));
        let span = current.source_span(&explorer, source).unwrap();
        assert_eq!(
            explorer
                .explorer()
                .cst()
                .line_index()
                .line_of_offset(span.start),
            line
        );
        assert!(source[span.start..span.end].contains(if ip == 3 { "HALT" } else { "ADD" }));
        assert_eq!(current.source_span(&explorer, "stale"), None);
        assert_eq!(
            Executed {
                word: !current.word,
                ..current
            }
            .source_span(&explorer, source),
            None
        );
        assert_eq!(
            Executed {
                ip: u32::MAX,
                ..current
            }
            .source_span(&explorer, source),
            None
        );
    }
}

#[test]
fn sandbox_trace_fallback_keeps_instruction_cost_separate_from_step() {
    let mut sandbox = Sandbox::from_assembly(
        "GENE G COST 0.5\n    LOAD R1, 0.5\n    HALT\nEND\n",
        SandboxConfig::default(),
    )
    .unwrap();
    let mut step = sandbox.step().unwrap();
    let snapshot = sandbox.snapshot();
    let current = Executed::latest(&snapshot, Some(&step)).unwrap();
    let fallback = Executed::latest(&snapshot, None).unwrap();
    assert_eq!(current.reg_write, Some((1, snapshot.registers[1])));
    assert_eq!(current.delta, step.outcome.fuel_delta);
    assert_eq!(fallback.delta, snapshot.trace.last().unwrap().fuel_delta);
    assert!(current.delta < fallback.delta);
    assert!(!current.from_trace && fallback.from_trace);
    step.outcome.executed = false;
    assert_eq!(Executed::latest(&snapshot, Some(&step)), None);
    step.outcome.executed = true;
    step.outcome.gene = NO_GENE;
    assert_eq!(Executed::latest(&snapshot, Some(&step)), None);
}

#[test]
fn sandbox_memory_is_little_endian_and_stop_reasons_are_localized() {
    assert_eq!(
        memory_words(&[0x12, 0, 0, 0, 0, 1, 2, 0xff]).collect::<Vec<_>>(),
        ["0x00000012", "0xFF020100"]
    );
    let mut sandbox = Sandbox::from_assembly(
        "GENE G\n    HALT\nEND\n",
        SandboxConfig {
            initial_fuel_raw: 0,
            ..SandboxConfig::default()
        },
    )
    .unwrap();
    let step = sandbox.step().unwrap();
    let snapshot = sandbox.snapshot();
    assert_eq!(Executed::latest(&snapshot, Some(&step)), None);
    assert_eq!(snapshot.stop_reason, Some(SandboxStopReason::OutOfFuel));
    assert!(status_label(Language::Ru, &snapshot).contains("Недостаточно топлива"));
    assert!(status_label(Language::En, &snapshot).contains("Out of fuel"));
    for language in Language::ALL {
        let status = status_label(language, &snapshot);
        assert!(status.ends_with(&format!("1/{}", snapshot.max_steps)));
        assert_eq!(
            memory_words(&snapshot.memory).count(),
            snapshot.memory.len() / size_of::<u32>()
        );
    }
}

#[test]
fn sandbox_previous_fault_does_not_transfer_to_a_successful_step() {
    let mut sandbox = Sandbox::from_assembly(
        "GENE G\n    .word 0xFC000001\n    HALT\nEND\n",
        SandboxConfig::default(),
    )
    .unwrap();
    let step = sandbox.step().unwrap();
    let failed = Executed::latest(&sandbox.snapshot(), Some(&step)).unwrap();
    assert_eq!(failed.fault_kind, Some(FaultKind::UnknownOpcode));
    assert_eq!(failed.mnemonic(), "RAW");
    let step = sandbox.step().unwrap();
    let ok = Executed::latest(&sandbox.snapshot(), Some(&step)).unwrap();
    assert!(!ok.fault);
    assert_eq!(ok.fault_kind, None);
    assert_eq!(ok.mnemonic(), "HALT");
}

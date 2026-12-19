use vitagene_genome::*;

const EXPECTED: [(&str, u8); 16] = [
    ("NEIGHBORS", 0),
    ("KIN", 1),
    ("NEAREST_DIST", 2),
    ("NEAREST_DIR", 3),
    ("SIGNAL", 4),
    ("DANGER", 5),
    ("FOOD", 6),
    ("EMPTY", 7),
    ("KIN_MAX", 8),
    ("KIN_COUNT", 9),
    ("KIN_NEAREST_DIST", 10),
    ("KIN_NEAREST_DIR", 11),
    ("NONKIN_NEAREST_DIST", 12),
    ("NONKIN_NEAREST_DIR", 13),
    ("KIN_AVG", 14),
    ("KIN_STRANGER_MIN", 15),
];

#[test]
fn scan_channel_table_covers_all_sixteen_slots_and_preserves_legacy_order() {
    assert_eq!(ScanChannel::COUNT, 16);
    assert_eq!(ScanChannel::ALL.len(), ScanChannel::COUNT);
    for (index, (name, slot)) in EXPECTED.iter().enumerate() {
        let channel = ScanChannel::from_u8(*slot).expect("named slot");
        assert_eq!(channel.as_u8(), *slot);
        assert_eq!(channel.name(), *name);
        assert_eq!(ScanChannel::ALL[index], channel);
        assert_eq!(ScanChannel::from_name(name), Some(channel));
        assert_eq!(
            ScanChannel::from_name(&name.to_ascii_lowercase()),
            Some(channel)
        );
    }
    assert_eq!(ScanChannel::from_u8(16), None);
    assert_eq!(ScanChannel::from_name("KIN_MAGIC"), None);
}

#[test]
fn scan_channel_names_assemble_to_expected_indices_and_round_trip() {
    for (name, slot) in EXPECTED {
        let source = format!("GENE Probe\n    SCAN {name} -> R0\n    HALT\nEND\n");
        let genome = assemble(&source).expect("assembles named scan");
        let instruction = genome.genes[0].instructions[0];
        assert_eq!(instruction.opcode(), Some(Opcode::Scan));
        assert_eq!(instruction.ra(), slot);
        assert_eq!(instruction.rd(), 0);
        let text = disassemble(&genome);
        assert!(text.contains(&format!("SCAN {name} -> R0")), "{text}");
        let reassembled = assemble(&text).expect("disassembles canonically");
        assert_eq!(reassembled, genome);
        let numeric = format!("GENE Probe\n    SCAN {slot} -> R0\n    HALT\nEND\n");
        assert_eq!(assemble(&numeric).expect("numeric scan kind"), genome);
    }
    let too_high = assemble("GENE Probe\n    SCAN 16 -> R0\n    HALT\nEND\n");
    assert!(too_high.is_err());
}

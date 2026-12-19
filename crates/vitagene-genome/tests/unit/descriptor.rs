
use super::*;
use crate::asm::assemble;
use crate::isa::{Instruction, OPCODE_COUNT};

const ASM_LINES: [&str; 45] = [
    "ADD R0, R1, R2",
    "SUB R0, R1, R2",
    "MUL R0, R1, R2",
    "DIV R0, R1, R2",
    "MIN R0, R1, R2",
    "MAX R0, R1, R2",
    "CMP R1, R2",
    "AND R0, R1, R2",
    "OR R0, R1, R2",
    "NOT R0, R1",
    "JMP 0",
    "JEQ 0",
    "JNE 0",
    "JLT 0",
    "JGE 0",
    "SKIP",
    "HALT",
    "LOAD R0, #1",
    "STORE R0, [R1 + 0]",
    "INC R0, R1",
    "DEC R0, R1",
    "SENSE NUTRIENTS -> R0",
    "SCAN NEAREST_DIST -> R0",
    "GRADIENT NUTRIENTS -> R0",
    "MOVE R1, R2",
    "ROTATE R1",
    "THRUST R1",
    "ABSORB NUTRIENTS, R1",
    "SYNTHESIZE BIOMASS, R1",
    "CONVERT R0, NUTRIENTS, BIOMASS",
    "EMIT SIGNAL, R1",
    "RECEIVE 0 -> R0",
    "ATTACH R1",
    "DETACH R1",
    "TRANSFER R0, R1, NUTRIENTS",
    "REPLICATE",
    "DIVIDE",
    "EXPRESS 0",
    "SILENCE 0",
    "REPAIR R1",
    "REINFORCE R1",
    "DIGEST R1, R2",
    "PUNCTURE R1",
    "EXCHANGE R1",
    "INTEGRATE 0",
];

#[test]
fn descriptors_cover_all_opcodes_exactly_once() {
    let descriptors = opcode_descriptors();
    assert_eq!(descriptors.len(), Opcode::ALL.len());
    assert_eq!(descriptors.len(), OPCODE_COUNT);
    assert_eq!(OPCODE_DESCRIPTORS.len(), 45);
    let mut seen_opcodes = Vec::new();
    let mut seen_mnemonics = Vec::new();
    for (index, (descriptor, opcode)) in descriptors.iter().zip(Opcode::ALL.iter()).enumerate() {
        assert_eq!(descriptor.opcode, *opcode);
        assert_eq!(descriptor.opcode.as_u8() as usize, index);
        assert_eq!(descriptor.mnemonic, opcode.mnemonic());
        assert_eq!(descriptor.category, opcode.category());
        assert_eq!(opcode.descriptor(), descriptor);
        assert_eq!(Opcode::from_mnemonic(descriptor.mnemonic), Some(*opcode));
        assert_eq!(Opcode::from_u8(descriptor.opcode.as_u8()), Some(*opcode));
        seen_opcodes.push(descriptor.opcode);
        seen_mnemonics.push(descriptor.mnemonic);
    }
    seen_opcodes.sort_by_key(|op| op.as_u8());
    seen_opcodes.dedup();
    assert_eq!(seen_opcodes.len(), 45);
    seen_mnemonics.sort_unstable();
    seen_mnemonics.dedup();
    assert_eq!(seen_mnemonics.len(), 45);
}

#[test]
fn descriptor_fields_are_non_empty_and_consistent() {
    for descriptor in opcode_descriptors() {
        assert!(!descriptor.mnemonic.is_empty());
        assert!(!descriptor.operands.is_empty(), "{}", descriptor.mnemonic);
        assert!(!descriptor.encoding.is_empty(), "{}", descriptor.mnemonic);
        assert!(
            !descriptor.description.is_empty(),
            "{}",
            descriptor.mnemonic
        );
        if descriptor.opcode.is_conditional_jump() {
            assert!(descriptor.reads_flags());
            assert!(descriptor.flags == FlagEffect::Reads);
            assert_eq!(descriptor.control_flow, ControlFlowKind::ConditionalJump);
        } else if descriptor.opcode == Opcode::Jmp {
            assert_eq!(descriptor.control_flow, ControlFlowKind::Jump);
            assert_eq!(descriptor.flags, FlagEffect::None);
        }
        if descriptor.opcode == Opcode::Cmp {
            assert_eq!(descriptor.flags, FlagEffect::Writes);
            assert!(descriptor.writes_flags());
        }
        if descriptor.opcode == Opcode::Halt {
            assert_eq!(descriptor.control_flow, ControlFlowKind::HaltGene);
        }
        if descriptor.opcode == Opcode::Skip {
            assert_eq!(descriptor.control_flow, ControlFlowKind::SkipNext);
        }
        assert_eq!(
            descriptor.can_fault(),
            matches!(
                descriptor.opcode,
                Opcode::Div
                    | Opcode::Jmp
                    | Opcode::Jeq
                    | Opcode::Jne
                    | Opcode::Jlt
                    | Opcode::Jge
                    | Opcode::Load
                    | Opcode::Store
                    | Opcode::Express
                    | Opcode::Silence
            )
        );
        // The structural enum helpers must return a stable name.
        assert!(!descriptor.flags.name().is_empty());
        assert!(!descriptor.memory.name().is_empty());
        assert!(!descriptor.control_flow.name().is_empty());
    }
}

#[test]
fn every_descriptor_mnemonic_assembles_and_decodes() {
    let mut source = String::from("GENE AllOps\n");
    for line in ASM_LINES {
        source.push_str("    ");
        source.push_str(line);
        source.push('\n');
    }
    source.push_str("END\n");
    let genome = assemble(&source).expect("assembly of all opcodes");
    let gene = &genome.genes[0];
    assert_eq!(gene.instructions.len(), 45);
    for (instruction, descriptor) in gene.instructions.iter().zip(opcode_descriptors()) {
        assert_eq!(
            instruction.opcode(),
            Some(descriptor.opcode),
            "line for {}",
            descriptor.mnemonic
        );
        assert_eq!(Instruction::from_word(instruction.word()), *instruction);
    }
    // Disassembly emits canonical mnemonics for every instruction.
    let text = crate::disassemble(&genome);
    for descriptor in opcode_descriptors() {
        assert!(
            text.contains(descriptor.mnemonic),
            "disassembly missing {}",
            descriptor.mnemonic
        );
    }
}

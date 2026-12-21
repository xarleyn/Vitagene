use super::types::ConformanceStatus;

use vitagene_genome::{Instruction, Opcode};

use super::harness::{check, finish};

// ---------------------------------------------------------------------------
// Encoding and decoding
// ---------------------------------------------------------------------------

case_fn!(case_encoding_word_layout, {
    // Layout: opcode[31:26] | rd[25:22] | ra[21:18] | rb[17:14] | imm14[13:0].
    // ADD opcode=0, rd=1, ra=2, rb=3 -> 0x0048_C000.
    let add = Instruction::encode(Opcode::Add, 1, 2, 3, 0);
    ensure!("ADD word", 0x0048_C000u32, add.word());
    ensure!("ADD opcode", Some(Opcode::Add), add.opcode());
    ensure!("ADD rd", 1u8, add.rd());
    ensure!("ADD ra", 2u8, add.ra());
    ensure!("ADD rb", 3u8, add.rb());
    ensure!("ADD imm14", 0i16, add.imm14());

    // HALT opcode=16 -> 0x4000_0000.
    let halt = Instruction::encode(Opcode::Halt, 0, 0, 0, 0);
    ensure!("HALT word", 0x4000_0000u32, halt.word());

    // JMP opcode=10, imm=-1 -> 10<<26 | 0x3FFF = 0x2800_3FFF.
    let jmp = Instruction::encode(Opcode::Jmp, 0, 0, 0, -1);
    ensure!("JMP -1 word", 0x2800_3FFFu32, jmp.word());
    ensure!("JMP -1 signed imm", -1i16, jmp.imm14());
    ensure!("JMP -1 raw imm", 0x3FFFu16, jmp.imm14_raw());

    // EXPRESS opcode=37, unsigned imm=0x3FFF -> 0x9400_3FFF (signed reads -1).
    let express = Instruction::encode_unsigned(Opcode::Express, 0, 0, 0, 0x3FFF);
    ensure!("EXPRESS word", 0x9400_3FFFu32, express.word());
    ensure!("EXPRESS opcode", Some(Opcode::Express), express.opcode());
    ensure!("EXPRESS raw imm", 0x3FFFu16, express.imm14_raw());
    ensure!("EXPRESS signed imm", -1i16, express.imm14());

    // Unknown opcode 63 is preserved bit-for-bit.
    let unknown = Instruction::from_word(0xFFFF_FFFF);
    ensure!("unknown raw opcode", 63u8, unknown.raw_opcode());
    ensure!("unknown decoded opcode", None, unknown.opcode());
    ensure!("unknown word preserved", 0xFFFF_FFFFu32, unknown.word());
    ensure!("unknown rd", 15u8, unknown.rd());
    ensure!("unknown ra", 15u8, unknown.ra());
    ensure!("unknown rb", 15u8, unknown.rb());
    ensure!("unknown imm", -1i16, unknown.imm14());

    // Relative jump helpers: target = pc + 1 + imm.
    ensure!("jump offset", Some(-5i16), Instruction::jump_offset(5, 1));
    let jump = Instruction::from_word(jmp.word());
    ensure!("jump target", Some(4usize), jump.jump_target(4, 8));
    ensure!(
        "jump target self loop",
        Some(0usize),
        jump.jump_target(0, 1)
    );
    ensure!("jump target out of range", None, jump.jump_target(0, 0));
    Ok(())
});

case_fn!(case_encoding_load_store_words, {
    // LOAD opcode=17 (0x11): rd=3, ra=2, rb(0), imm=4 -> 0x44C8_0004.
    let load = Instruction::encode(Opcode::Load, 3, 2, 0, 4);
    ensure!("LOAD mode0 word", 0x44C8_0004u32, load.word());
    ensure!("LOAD mode0 opcode", Some(Opcode::Load), load.opcode());
    ensure!("LOAD mode0 rd", 3u8, load.rd());
    ensure!("LOAD mode0 ra", 2u8, load.ra());
    ensure!("LOAD mode0 rb", 0u8, load.rb());
    ensure!("LOAD mode0 imm", 4i16, load.imm14());

    // LOAD mode 1 (pool): rd=1, rb=1, unsigned imm=5 -> 0x4440_4005.
    let pool = Instruction::encode_unsigned(Opcode::Load, 1, 0, 1, 5);
    ensure!("LOAD pool word", 0x4440_4005u32, pool.word());
    ensure!("LOAD pool rb", 1u8, pool.rb());
    ensure!("LOAD pool index", 5u16, pool.imm14_raw());

    // LOAD mode 2 (immediate): rd=1, rb=2, imm=-7 -> 0x4440_BFF9.
    let imm = Instruction::encode(Opcode::Load, 1, 0, 2, -7);
    ensure!("LOAD imm word", 0x4440_BFF9u32, imm.word());
    ensure!("LOAD imm rb", 2u8, imm.rb());
    ensure!("LOAD imm value", -7i16, imm.imm14());

    // STORE opcode=18 (0x12): rd=1, ra=2, rb=0, imm=4 -> 0x4848_0004.
    let store = Instruction::encode(Opcode::Store, 1, 2, 0, 4);
    ensure!("STORE word", 0x4848_0004u32, store.word());
    ensure!("STORE opcode", Some(Opcode::Store), store.opcode());
    ensure!("STORE rd", 1u8, store.rd());
    ensure!("STORE ra", 2u8, store.ra());
    ensure!("STORE rb", 0u8, store.rb());
    ensure!("STORE imm", 4i16, store.imm14());
    Ok(())
});

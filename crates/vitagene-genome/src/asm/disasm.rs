use crate::isa::{Channel, Instruction, Opcode, ScanChannel};

// ---------------------------------------------------------------------------
// Disassembly formatting
// ---------------------------------------------------------------------------

pub(super) fn format_instruction(insn: Instruction, pc: usize, gene_len: usize) -> Option<String> {
    let op = insn.opcode()?;
    let rd = insn.rd();
    let ra = insn.ra();
    let rb = insn.rb();
    let imm = insn.imm14();
    let imm_raw = insn.imm14_raw();
    let channel_name = |idx: u8| -> String {
        Channel::from_u8(idx)
            .map(|c| c.name().to_string())
            .unwrap_or_else(|| idx.to_string())
    };
    match op {
        Opcode::Add
        | Opcode::Sub
        | Opcode::Mul
        | Opcode::Div
        | Opcode::Min
        | Opcode::Max
        | Opcode::And
        | Opcode::Or => (imm_raw == 0).then(|| format!("{} R{rd}, R{ra}, R{rb}", op.mnemonic())),
        Opcode::Cmp => (rd == 0 && imm_raw == 0).then(|| format!("CMP R{ra}, R{rb}")),
        Opcode::Not => (rb == 0 && imm_raw == 0).then(|| format!("NOT R{rd}, R{ra}")),
        Opcode::Jmp | Opcode::Jeq | Opcode::Jne | Opcode::Jlt | Opcode::Jge => {
            if rd != 0 || ra != 0 || rb != 0 {
                return None;
            }
            let target = insn.jump_target(pc, gene_len)?;
            Some(format!("{} L{target}", op.mnemonic()))
        }
        Opcode::Skip | Opcode::Halt | Opcode::Replicate | Opcode::Divide => {
            (rd == 0 && ra == 0 && rb == 0 && imm_raw == 0).then(|| op.mnemonic().to_string())
        }
        Opcode::Load => match rb {
            0 => Some(format!("LOAD R{rd}, [R{ra} + {imm}]")),
            1 if ra == 0 => Some(format!("LOAD R{rd}, POOL[{imm_raw}]")),
            2 if ra == 0 => Some(format!("LOAD R{rd}, #{imm}")),
            _ => None,
        },
        Opcode::Store => (rb == 0).then(|| format!("STORE R{rd}, [R{ra} + {imm}]")),
        Opcode::Inc | Opcode::Dec => {
            (rb == 0 && imm_raw == 0).then(|| format!("{} R{rd}, R{ra}", op.mnemonic()))
        }
        Opcode::Sense | Opcode::Gradient => (rb == 0 && imm_raw == 0)
            .then(|| format!("{} {} -> R{rd}", op.mnemonic(), channel_name(ra))),
        Opcode::Scan => {
            if rb != 0 || imm_raw != 0 {
                None
            } else {
                let kind = ScanChannel::from_u8(ra)
                    .map(|k| k.name().to_string())
                    .unwrap_or_else(|| ra.to_string());
                Some(format!("SCAN {kind} -> R{rd}"))
            }
        }
        Opcode::Move => (rd == 0 && imm_raw == 0).then(|| format!("MOVE R{ra}, R{rb}")),
        Opcode::Rotate | Opcode::Thrust => {
            (rd == 0 && rb == 0 && imm_raw == 0).then(|| format!("{} R{ra}", op.mnemonic()))
        }
        Opcode::Absorb | Opcode::Synthesize | Opcode::Emit => (rd == 0 && imm_raw == 0)
            .then(|| format!("{} {}, R{rb}", op.mnemonic(), channel_name(ra))),
        Opcode::Convert => (imm_raw == 0)
            .then(|| format!("CONVERT R{rd}, {}, {}", channel_name(ra), channel_name(rb))),
        Opcode::Receive => (rb == 0 && imm_raw == 0).then(|| format!("RECEIVE {ra} -> R{rd}")),
        Opcode::Attach
        | Opcode::Detach
        | Opcode::Repair
        | Opcode::Reinforce
        | Opcode::Puncture
        | Opcode::Exchange => {
            (rd == 0 && rb == 0 && imm_raw == 0).then(|| format!("{} R{ra}", op.mnemonic()))
        }
        Opcode::Transfer => {
            (imm_raw == 0).then(|| format!("TRANSFER R{rd}, R{ra}, {}", channel_name(rb)))
        }
        Opcode::Digest => (rd == 0 && imm_raw == 0).then(|| format!("DIGEST R{ra}, R{rb}")),
        Opcode::Express | Opcode::Silence => {
            (rd == 0 && ra == 0 && rb == 0).then(|| format!("{} {imm_raw}", op.mnemonic()))
        }
        Opcode::Integrate => {
            (rd == 0 && ra == 0 && rb == 0).then(|| format!("INTEGRATE {imm_raw}"))
        }
    }
}

//! ISA v1 raw word decoding, bit-field views and number formatting.
//!
//! The word layout and opcode table come from `vitagene_genome::isa`; opcode
//! metadata comes from the shared `InstructionDescriptor` table. Unknown
//! opcodes are preserved exactly as raw bits and reported through
//! [`WordWarning::UnknownOpcode`] instead of being rewritten.

use vitagene_genome::isa::{IMM14_MASK, OPCODE_MASK, REG_MASK};
use vitagene_genome::{
    Channel, ControlFlowKind, FlagEffect, Instruction, InstructionDescriptor, MemoryAccessKind,
    Opcode, OpcodeCategory, ScanChannel,
};

/// Shift of the 6-bit `opcode` field in an ISA v1 word.
pub const OPCODE_SHIFT: u32 = 26;
/// Shift of the 4-bit `rd` field in an ISA v1 word.
pub const RD_SHIFT: u32 = 22;
/// Shift of the 4-bit `ra` field in an ISA v1 word.
pub const RA_SHIFT: u32 = 18;
/// Shift of the 4-bit `rb` field in an ISA v1 word.
pub const RB_SHIFT: u32 = 14;

/// One editable/selectable bit field of a 32-bit ISA v1 word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BitFieldKind {
    /// Bits 31..26: 6-bit opcode.
    Opcode,
    /// Bits 25..22: 4-bit destination/left register or operand field.
    Rd,
    /// Bits 21..18: 4-bit source/operand field.
    Ra,
    /// Bits 17..14: 4-bit source/mode field.
    Rb,
    /// Bits 13..0: 14-bit immediate/offset/index field.
    Imm14,
}

impl BitFieldKind {
    /// All fields in bit-layout order (most significant first).
    pub const ALL: [BitFieldKind; 5] = [
        BitFieldKind::Opcode,
        BitFieldKind::Rd,
        BitFieldKind::Ra,
        BitFieldKind::Rb,
        BitFieldKind::Imm14,
    ];

    /// Stable lowercase field name.
    pub const fn name(self) -> &'static str {
        match self {
            BitFieldKind::Opcode => "opcode",
            BitFieldKind::Rd => "rd",
            BitFieldKind::Ra => "ra",
            BitFieldKind::Rb => "rb",
            BitFieldKind::Imm14 => "imm14",
        }
    }

    /// Least-significant-bit offset inside the 32-bit word.
    pub const fn bit_offset(self) -> u8 {
        match self {
            BitFieldKind::Opcode => OPCODE_SHIFT as u8,
            BitFieldKind::Rd => RD_SHIFT as u8,
            BitFieldKind::Ra => RA_SHIFT as u8,
            BitFieldKind::Rb => RB_SHIFT as u8,
            BitFieldKind::Imm14 => 0,
        }
    }

    /// Field width in bits.
    pub const fn bit_width(self) -> u8 {
        match self {
            BitFieldKind::Opcode => 6,
            BitFieldKind::Rd | BitFieldKind::Ra | BitFieldKind::Rb => 4,
            BitFieldKind::Imm14 => 14,
        }
    }

    /// Inclusive-exclusive bit range `(low, high)` in the 32-bit word.
    pub const fn bit_range(self) -> (u8, u8) {
        let low = self.bit_offset();
        (low, low + self.bit_width())
    }

    /// Largest raw unsigned value representable by this field.
    pub const fn max_raw(self) -> u32 {
        match self {
            BitFieldKind::Opcode => OPCODE_MASK,
            BitFieldKind::Rd | BitFieldKind::Ra | BitFieldKind::Rb => REG_MASK,
            BitFieldKind::Imm14 => IMM14_MASK,
        }
    }

    /// Mask of this field in word coordinates.
    pub const fn field_mask(self) -> u32 {
        self.max_raw() << self.bit_offset()
    }

    /// Extract the raw unsigned field value from `word`.
    pub const fn extract(self, word: u32) -> u32 {
        (word >> self.bit_offset()) & self.max_raw()
    }

    /// Return `word` with this field replaced by `raw_value`.
    ///
    /// Only the low [`Self::max_raw`] bits of `raw_value` are used; callers
    /// that need range validation use the explorer field-patch API.
    pub const fn replace(self, word: u32, raw_value: u32) -> u32 {
        (word & !self.field_mask()) | ((raw_value & self.max_raw()) << self.bit_offset())
    }
}

/// Display base for raw words and field values in the explorer UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum NumberFormat {
    /// Zero-padded `0xXXXXXXXX` hexadecimal.
    #[default]
    Hex,
    /// Unsigned decimal.
    Decimal,
    /// Zero-padded `0b...` binary.
    Binary,
}

impl NumberFormat {
    /// All formats in display order.
    pub const ALL: [NumberFormat; 3] = [
        NumberFormat::Hex,
        NumberFormat::Decimal,
        NumberFormat::Binary,
    ];

    /// Stable lowercase label.
    pub const fn name(self) -> &'static str {
        match self {
            NumberFormat::Hex => "hex",
            NumberFormat::Decimal => "dec",
            NumberFormat::Binary => "bin",
        }
    }

    /// Format a full 32-bit raw word in this base.
    pub fn format_word(self, raw_word: u32) -> String {
        match self {
            NumberFormat::Hex => format_word_hex(raw_word),
            NumberFormat::Decimal => raw_word.to_string(),
            NumberFormat::Binary => format!("0b{raw_word:032b}"),
        }
    }

    /// Format a field value of `bit_width` bits in this base.
    pub fn format_field(self, raw_value: u32, bit_width: u8) -> String {
        match self {
            NumberFormat::Hex => format_field_hex(raw_value, bit_width),
            NumberFormat::Decimal => raw_value.to_string(),
            NumberFormat::Binary => format_field_binary(raw_value, bit_width),
        }
    }
}

/// Canonical `0xXXXXXXXX` formatting for a 32-bit word.
pub fn format_word_hex(raw_word: u32) -> String {
    format!("0x{raw_word:08X}")
}

/// Zero-padded field formatting in hexadecimal with width derived from bits.
pub fn format_field_hex(raw_value: u32, bit_width: u8) -> String {
    let digits = usize::from(bit_width).div_ceil(4);
    format!("0x{raw_value:0digits$X}")
}

/// Zero-padded field formatting in binary with exact bit width.
pub fn format_field_binary(raw_value: u32, bit_width: u8) -> String {
    let width = usize::from(bit_width);
    format!("{raw_value:0width$b}")
}

/// Warning attached to a decoded/raw word.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum WordWarning {
    /// The 6-bit opcode is outside `0..=44`; the VM executes it as a faulting
    /// NOP, but the explorer preserves and shows the raw word.
    UnknownOpcode {
        /// Raw 6-bit opcode value (`45..=63`).
        opcode: u8,
        /// Full raw word that was preserved.
        raw_word: u32,
    },
}

impl WordWarning {
    /// Stable machine-readable warning code.
    pub const fn code(&self) -> &'static str {
        match self {
            WordWarning::UnknownOpcode { .. } => "explorer.unknown-opcode",
        }
    }

    /// Deterministic English diagnostic message.
    pub fn message(&self) -> String {
        match self {
            WordWarning::UnknownOpcode { opcode, raw_word } => {
                format!(
                    "unknown opcode {opcode} in raw word {}",
                    format_word_hex(*raw_word)
                )
            }
        }
    }
}

/// One decoded bit field with raw, formatted and interpreted views.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BitField {
    /// Field kind.
    pub kind: BitFieldKind,
    /// Stable field name (`opcode`, `rd`, `ra`, `rb`, `imm14`).
    pub name: &'static str,
    /// Least-significant-bit offset.
    pub bit_offset: u8,
    /// Field width in bits.
    pub bit_width: u8,
    /// Raw unsigned field value.
    pub raw: u32,
    /// Field value in zero-padded hexadecimal.
    pub hex: String,
    /// Field value in fixed-width binary.
    pub binary: String,
    /// Raw unsigned value in decimal.
    pub decimal: String,
    /// Signed two's-complement value (present for `imm14`).
    pub signed_decimal: Option<String>,
    /// ISA-aware interpretation (register, channel, mode, offset, ...).
    pub meaning: String,
}

impl BitField {
    /// Inclusive-exclusive bit range `(low, high)`.
    pub const fn bit_range(&self) -> (u8, u8) {
        (self.bit_offset, self.bit_offset + self.bit_width)
    }

    /// Format the raw value in the requested display base.
    pub fn value_for_format(&self, format: NumberFormat) -> String {
        format.format_field(self.raw, self.bit_width)
    }
}

/// Complete decoded view of one 32-bit ISA v1 word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedWord {
    /// Raw 32-bit word, preserved bit-for-bit.
    pub raw_word: u32,
    /// Raw 6-bit opcode field.
    pub opcode_raw: u8,
    /// Decoded opcode, or `None` for unknown opcodes (`45..=63`).
    pub opcode: Option<Opcode>,
    /// Raw `rd` field (`0..=15`).
    pub rd: u8,
    /// Raw `ra` field (`0..=15`).
    pub ra: u8,
    /// Raw `rb` field (`0..=15`).
    pub rb: u8,
    /// Raw unsigned `imm14` field (`0..=16383`).
    pub imm14_raw: u16,
    /// Sign-extended `imm14` (`-8192..=8191`).
    pub imm14_signed: i16,
    /// Shared ISA descriptor for known opcodes.
    pub descriptor: Option<InstructionDescriptor>,
    /// Functional category from the descriptor.
    pub category: Option<OpcodeCategory>,
    /// Flag effect from the descriptor.
    pub flags: Option<FlagEffect>,
    /// Memory/input access kind from the descriptor.
    pub memory: Option<MemoryAccessKind>,
    /// Control-flow kind from the descriptor.
    pub control_flow: Option<ControlFlowKind>,
    /// Decoded `opcode`, `rd`, `ra`, `rb`, `imm14` fields in layout order.
    pub fields: Vec<BitField>,
    /// Unknown-opcode warning, if any.
    pub warning: Option<WordWarning>,
    /// Resolved relative jump target when context is known and in range.
    pub jump_target: Option<usize>,
}

impl DecodedWord {
    /// True when the opcode field is not an ISA v1 opcode.
    pub const fn is_unknown_opcode(&self) -> bool {
        self.opcode.is_none()
    }

    /// Canonical mnemonic for known opcodes.
    pub fn mnemonic(&self) -> Option<&'static str> {
        self.opcode.map(Opcode::mnemonic)
    }

    /// Bit field by kind.
    pub fn field(&self, kind: BitFieldKind) -> Option<&BitField> {
        self.fields.iter().find(|field| field.kind == kind)
    }

    /// Format the raw word in the requested base.
    pub fn format_word(&self, format: NumberFormat) -> String {
        format.format_word(self.raw_word)
    }

    /// Canonical single-instruction assembly text that reassembles to the
    /// exact same raw word, or `None` when a `.word` directive is required
    /// (unknown opcode, reserved bits set, invalid jump target, ...).
    ///
    /// Jump targets are emitted as numeric instruction indexes so the text is
    /// self-contained and does not require a label definition.
    pub fn canonical_assembly(&self, pc: usize, gene_len: usize) -> Option<String> {
        let insn = Instruction::from_word(self.raw_word);
        let op = insn.opcode()?;
        let rd = insn.rd();
        let ra = insn.ra();
        let rb = insn.rb();
        let imm = insn.imm14();
        let imm_raw = insn.imm14_raw();
        let channel_name = |idx: u8| -> String {
            Channel::from_u8(idx)
                .map(|channel| channel.name().to_string())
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
            | Opcode::Or => {
                (imm_raw == 0).then(|| format!("{} R{rd}, R{ra}, R{rb}", op.mnemonic()))
            }
            Opcode::Cmp => (rd == 0 && imm_raw == 0).then(|| format!("CMP R{ra}, R{rb}")),
            Opcode::Not => (rb == 0 && imm_raw == 0).then(|| format!("NOT R{rd}, R{ra}")),
            Opcode::Jmp | Opcode::Jeq | Opcode::Jne | Opcode::Jlt | Opcode::Jge => {
                if rd != 0 || ra != 0 || rb != 0 {
                    return None;
                }
                let target = insn.jump_target(pc, gene_len)?;
                Some(format!("{} {target}", op.mnemonic()))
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
                        .map(|kind| kind.name().to_string())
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
}

/// Decode a raw 32-bit word without gene context.
pub fn decode_word(raw_word: u32) -> DecodedWord {
    decode_word_inner(raw_word, None)
}

/// Decode a raw 32-bit word with its gene-local `pc` and `gene_len` context
/// for relative jump target resolution.
pub fn decode_word_at(raw_word: u32, pc: usize, gene_len: usize) -> DecodedWord {
    decode_word_inner(raw_word, Some((pc, gene_len)))
}

fn decode_word_inner(raw_word: u32, jump_context: Option<(usize, usize)>) -> DecodedWord {
    let insn = Instruction::from_word(raw_word);
    let opcode_raw = insn.raw_opcode();
    let opcode = insn.opcode();
    let rd = insn.rd();
    let ra = insn.ra();
    let rb = insn.rb();
    let imm14_raw = insn.imm14_raw();
    let imm14_signed = insn.imm14();
    let descriptor = opcode.map(|op| *op.descriptor());
    let category = descriptor.map(|desc| desc.category);
    let flags = descriptor.map(|desc| desc.flags);
    let memory = descriptor.map(|desc| desc.memory);
    let control_flow = descriptor.map(|desc| desc.control_flow);
    let warning = opcode.is_none().then_some(WordWarning::UnknownOpcode {
        opcode: opcode_raw,
        raw_word,
    });
    let jump_target = jump_context.and_then(|(pc, gene_len)| insn.jump_target(pc, gene_len));

    let fields = BitFieldKind::ALL
        .into_iter()
        .map(|kind| {
            let raw = match kind {
                BitFieldKind::Opcode => u32::from(opcode_raw),
                BitFieldKind::Rd => u32::from(rd),
                BitFieldKind::Ra => u32::from(ra),
                BitFieldKind::Rb => u32::from(rb),
                BitFieldKind::Imm14 => u32::from(imm14_raw),
            };
            let meaning = field_meaning(opcode, kind, raw, rb);
            let width = kind.bit_width();
            let signed_decimal = (kind == BitFieldKind::Imm14).then(|| imm14_signed.to_string());
            BitField {
                kind,
                name: kind.name(),
                bit_offset: kind.bit_offset(),
                bit_width: width,
                raw,
                hex: format_field_hex(raw, width),
                binary: format_field_binary(raw, width),
                decimal: raw.to_string(),
                signed_decimal,
                meaning,
            }
        })
        .collect();

    DecodedWord {
        raw_word,
        opcode_raw,
        opcode,
        rd,
        ra,
        rb,
        imm14_raw,
        imm14_signed,
        descriptor,
        category,
        flags,
        memory,
        control_flow,
        fields,
        warning,
        jump_target,
    }
}

fn field_meaning(opcode: Option<Opcode>, kind: BitFieldKind, raw: u32, rb: u8) -> String {
    let Some(op) = opcode else {
        return match kind {
            BitFieldKind::Opcode => format!("unknown opcode {raw}"),
            _ => format!("raw field (unknown opcode) 0x{raw:X}"),
        };
    };
    match kind {
        BitFieldKind::Opcode => op.mnemonic().to_string(),
        BitFieldKind::Rd => rd_meaning(op, raw),
        BitFieldKind::Ra => ra_meaning(op, raw, rb),
        BitFieldKind::Rb => rb_meaning(op, raw),
        BitFieldKind::Imm14 => imm14_meaning(op, raw, rb),
    }
}

fn register_meaning(raw: u32) -> String {
    format!("R{raw}")
}

fn channel_meaning(raw: u32) -> String {
    Channel::from_u8(raw as u8)
        .map(|channel| channel.name().to_string())
        .unwrap_or_else(|| format!("channel {raw}"))
}

fn unused_meaning(kind: &str, raw: u32) -> String {
    if raw == 0 {
        format!("unused ({kind})")
    } else {
        format!("unused ({kind}; non-zero raw 0x{raw:X})")
    }
}

fn rd_meaning(op: Opcode, raw: u32) -> String {
    match op {
        Opcode::Cmp
        | Opcode::Jmp
        | Opcode::Jeq
        | Opcode::Jne
        | Opcode::Jlt
        | Opcode::Jge
        | Opcode::Skip
        | Opcode::Halt
        | Opcode::Move
        | Opcode::Rotate
        | Opcode::Thrust
        | Opcode::Absorb
        | Opcode::Synthesize
        | Opcode::Emit
        | Opcode::Attach
        | Opcode::Detach
        | Opcode::Replicate
        | Opcode::Divide
        | Opcode::Express
        | Opcode::Silence
        | Opcode::Repair
        | Opcode::Reinforce
        | Opcode::Digest
        | Opcode::Puncture
        | Opcode::Exchange
        | Opcode::Integrate => unused_meaning("rd", raw),
        _ => register_meaning(raw),
    }
}

fn ra_meaning(op: Opcode, raw: u32, rb: u8) -> String {
    match op {
        Opcode::Jmp
        | Opcode::Jeq
        | Opcode::Jne
        | Opcode::Jlt
        | Opcode::Jge
        | Opcode::Skip
        | Opcode::Halt
        | Opcode::Replicate
        | Opcode::Divide
        | Opcode::Express
        | Opcode::Silence
        | Opcode::Integrate => unused_meaning("ra", raw),
        Opcode::Sense
        | Opcode::Gradient
        | Opcode::Absorb
        | Opcode::Synthesize
        | Opcode::Emit
        | Opcode::Convert => channel_meaning(raw),
        Opcode::Scan => ScanChannel::from_u8(raw as u8)
            .map(|kind| kind.name().to_string())
            .unwrap_or_else(|| format!("reserved scan slot {raw}")),
        Opcode::Receive => format!("slot {raw}"),
        Opcode::Load => match rb {
            0 => format!("R{raw} (base)"),
            1 if raw == 0 => "unused (must be 0 for POOL mode)".to_string(),
            1 => format!("R{raw} (must be 0 for POOL mode)"),
            2 if raw == 0 => "unused (must be 0 for immediate mode)".to_string(),
            2 => format!("R{raw} (must be 0 for immediate mode)"),
            _ => format!("R{raw} (invalid LOAD mode)"),
        },
        _ => register_meaning(raw),
    }
}

fn rb_meaning(op: Opcode, raw: u32) -> String {
    match op {
        Opcode::Load => match raw {
            0 => "mode 0: RAM[(Ra >> 16) + signed imm14]".to_string(),
            1 => "mode 1: constants[unsigned imm14]".to_string(),
            2 => "mode 2: signed imm14 << 16".to_string(),
            3 => "invalid LOAD mode".to_string(),
            other => format!("invalid LOAD mode {other}"),
        },
        Opcode::Store => {
            if raw == 0 {
                "unused (must be 0)".to_string()
            } else {
                format!("non-canonical (must be 0; raw R{raw})")
            }
        }
        Opcode::Not
        | Opcode::Jmp
        | Opcode::Jeq
        | Opcode::Jne
        | Opcode::Jlt
        | Opcode::Jge
        | Opcode::Skip
        | Opcode::Halt
        | Opcode::Inc
        | Opcode::Dec
        | Opcode::Sense
        | Opcode::Scan
        | Opcode::Gradient
        | Opcode::Rotate
        | Opcode::Thrust
        | Opcode::Receive
        | Opcode::Attach
        | Opcode::Detach
        | Opcode::Replicate
        | Opcode::Divide
        | Opcode::Express
        | Opcode::Silence
        | Opcode::Repair
        | Opcode::Reinforce
        | Opcode::Puncture
        | Opcode::Exchange
        | Opcode::Integrate => unused_meaning("rb", raw),
        Opcode::Convert | Opcode::Transfer => channel_meaning(raw),
        _ => register_meaning(raw),
    }
}

fn imm14_meaning(op: Opcode, raw: u32, rb: u8) -> String {
    let signed = Instruction::from_word(raw & IMM14_MASK).imm14();
    match op {
        Opcode::Jmp | Opcode::Jeq | Opcode::Jne | Opcode::Jlt | Opcode::Jge => {
            format!("signed relative offset {signed}")
        }
        Opcode::Load => match rb {
            0 => format!("signed RAM offset {signed}"),
            1 => format!("unsigned constant pool index {raw}"),
            2 => format!("signed immediate {signed} (<< 16 in Q16.16)"),
            _ => unused_meaning("imm14 (invalid LOAD mode)", raw),
        },
        Opcode::Store => format!("signed RAM offset {signed}"),
        Opcode::Express | Opcode::Silence => format!("unsigned gene index {raw}"),
        Opcode::Integrate => format!("unsigned locus {raw}"),
        _ => unused_meaning("imm14", raw),
    }
}

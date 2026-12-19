//! ISA v1 instruction set and fixed 32-bit word encoding.
//!
//! # Word layout
//!
//! Every instruction is one little-endian 32-bit word:
//!
//! ```text
//!  31        26 25      22 21      18 17      14 13              0
//! +------------+----------+----------+----------+-----------------+
//! |   opcode   |    rd    |    ra    |    rb    |      imm14      |
//! |   6 bits   |  4 bits  |  4 bits  |  4 bits  |     14 bits     |
//! +------------+----------+----------+----------+-----------------+
//! ```
//!
//! * `opcode`: 6-bit opcode, values `0..=44` are defined in [`Opcode`]. Unknown
//!   opcodes are preserved in genomic bytes and executed as a faulting `NOP`
//!   by the VM.
//! * `rd`, `ra`, `rb`: 4-bit register indexes (`R0..R15`).
//! * `imm14`: 14-bit field. It is either a signed two's-complement value
//!   (`Instruction::imm14`) or an unsigned value (`Instruction::imm14_raw`),
//!   depending on the opcode. Jump offsets and memory offsets are signed;
//!   constant pool indexes, gene indexes and integration loci are unsigned.
//!
//! Registers are 32-bit Q16.16 fixed-point values (`0x0001_0000 == 1.0`).
//! The VM never uses floating point. Reserved fields must be zero in canonical
//! assembly output; the VM ignores unused fields unless documented otherwise.
//!
//! # Operand conventions (ISA v1)
//!
//! | Opcode(s) | Encoding / meaning |
//! | --- | --- |
//! | `ADD SUB MUL DIV MIN MAX` | `rd = op(ra, rb)` |
//! | `CMP` | compare `ra` with `rb`, set flags (`rd` unused) |
//! | `AND OR` | `rd = ra & rb`, `rd = ra | rb` |
//! | `NOT` | `rd = !ra` |
//! | `JMP JEQ JNE JLT JGE` | relative jump: target = `pc + 1 + imm14` |
//! | `SKIP` | skip the next instruction |
//! | `HALT` | stop executing the current gene |
//! | `LOAD` | `rb = 0`: `rd = mem[(ra >> 16) + imm14]`; `rb = 1`: `rd = constants[imm14_raw]`; `rb = 2`: `rd = imm14 << 16` |
//! | `STORE` | `mem[(ra >> 16) + imm14] = rd` (`rb` reserved 0) |
//! | `INC DEC` | `rd = ra +/- 1.0` |
//! | `SENSE` | `rd = inputs.channels[ra]` |
//! | `GRADIENT` | `rd = inputs.gradients[ra]` |
//! | `SCAN` | `rd = inputs.scan[ra]` |
//! | `MOVE` | intent `Move { heading: ra, distance: rb }` |
//! | `ROTATE` | intent `Rotate { delta: ra }` |
//! | `THRUST` | intent `Thrust { force: ra }` |
//! | `ABSORB` | intent `Absorb { channel: ra, amount: rb }` |
//! | `SYNTHESIZE` | intent `Synthesize { product: ra, amount: rb }` |
//! | `CONVERT` | intent `Convert { amount: rd, from: ra, to: rb }` |
//! | `EMIT` | intent `Emit { channel: ra, strength: rb }` |
//! | `RECEIVE` | `rd = inputs.received_signals[ra]`, intent `Receive { slot: ra }` |
//! | `ATTACH DETACH` | intent `Attach/Detach { target: ra }` |
//! | `TRANSFER` | intent `Transfer { amount: rd, target: ra, substance: rb }` |
//! | `REPLICATE DIVIDE` | intent `Replicate` / `Divide` |
//! | `EXPRESS SILENCE` | regulate gene `imm14_raw`, intent `Express/Silence` |
//! | `REPAIR REINFORCE` | intent `Repair/Reinforce { amount: ra }` |
//! | `DIGEST` | intent `Digest { target: ra, amount: rb }` |
//! | `PUNCTURE` | intent `Puncture { target: ra }` |
//! | `EXCHANGE` | intent `Exchange { partner: ra }` |
//! | `INTEGRATE` | intent `Integrate { locus: imm14_raw }` |

/// Version of the instruction set implemented by this crate.
pub const ISA_VERSION: u16 = 1;

/// Number of general-purpose registers.
pub const REGISTER_COUNT: usize = 16;

/// Internal memory size in bytes (16 little-endian 32-bit words).
pub const MEMORY_BYTES: usize = 64;

/// Number of 32-bit words in VM memory.
pub const MEMORY_WORDS: usize = MEMORY_BYTES / 4;

/// Q16.16 fixed-point scale: raw `1.0`.
pub const Q16_ONE: i32 = 1 << 16;

/// Number of fractional bits in Q16.16 values.
pub const Q16_FRACTIONAL_BITS: u32 = 16;

/// Number of defined instructions in ISA v1.
///
/// Note: the prose in `docs/04-cell-and-genevm.md` mentions "41 instructions",
/// but its own instruction table and this implementation contain all 45
/// explicitly listed opcodes.
pub const OPCODE_COUNT: usize = 45;

/// Maximum total instructions in one genome.
pub const MAX_INSTRUCTIONS: usize = 4096;

/// Recommended lower bound for newly created founder genomes.
pub const FOUNDER_MIN_INSTRUCTIONS: usize = 64;

/// Recommended upper bound for newly created founder genomes.
pub const FOUNDER_MAX_INSTRUCTIONS: usize = 256;

/// Maximum number of genes in one genome.
pub const MAX_GENES: usize = 256;

/// Maximum number of constants in the genome constant pool.
pub const MAX_CONSTANTS: usize = 1024;

/// Maximum size of the optional non-coding region in bytes.
pub const MAX_NONCODING_BYTES: usize = 4096;

/// Maximum gene name length in bytes.
pub const MAX_GENE_NAME_LEN: usize = 32;

/// Maximum promoter conditions per gene.
pub const MAX_PROMOTER_CONDITIONS: usize = 4;

/// Hard upper bound on canonical encoded genome size in bytes.
pub const MAX_GENOME_BYTES: usize = 128 * 1024;

/// 6-bit opcode field mask.
pub const OPCODE_MASK: u32 = 0x3F;
/// 4-bit register field mask.
pub const REG_MASK: u32 = 0xF;
/// 14-bit immediate field mask.
pub const IMM14_MASK: u32 = 0x3FFF;
/// Smallest signed 14-bit immediate value.
pub const IMM14_MIN: i32 = -8192;
/// Largest signed 14-bit immediate value.
pub const IMM14_MAX: i32 = 8191;

/// ISA v1 opcodes (45 named instructions, values `0..=44`).
///
/// Opcode values are stable and never reused across ISA versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Opcode {
    Add = 0,
    Sub = 1,
    Mul = 2,
    Div = 3,
    Min = 4,
    Max = 5,
    Cmp = 6,
    And = 7,
    Or = 8,
    Not = 9,
    Jmp = 10,
    Jeq = 11,
    Jne = 12,
    Jlt = 13,
    Jge = 14,
    Skip = 15,
    Halt = 16,
    Load = 17,
    Store = 18,
    Inc = 19,
    Dec = 20,
    Sense = 21,
    Scan = 22,
    Gradient = 23,
    Move = 24,
    Rotate = 25,
    Thrust = 26,
    Absorb = 27,
    Synthesize = 28,
    Convert = 29,
    Emit = 30,
    Receive = 31,
    Attach = 32,
    Detach = 33,
    Transfer = 34,
    Replicate = 35,
    Divide = 36,
    Express = 37,
    Silence = 38,
    Repair = 39,
    Reinforce = 40,
    Digest = 41,
    Puncture = 42,
    Exchange = 43,
    Integrate = 44,
}

/// Broad functional category of an [`Opcode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OpcodeCategory {
    Arithmetic,
    Logic,
    Control,
    Memory,
    Perception,
    Movement,
    Metabolism,
    Signal,
    Cooperation,
    Reproduction,
    Regulation,
    Defense,
    Attack,
    Genetics,
}

impl Opcode {
    /// All defined ISA v1 opcodes in numeric order.
    pub const ALL: [Opcode; OPCODE_COUNT] = [
        Opcode::Add,
        Opcode::Sub,
        Opcode::Mul,
        Opcode::Div,
        Opcode::Min,
        Opcode::Max,
        Opcode::Cmp,
        Opcode::And,
        Opcode::Or,
        Opcode::Not,
        Opcode::Jmp,
        Opcode::Jeq,
        Opcode::Jne,
        Opcode::Jlt,
        Opcode::Jge,
        Opcode::Skip,
        Opcode::Halt,
        Opcode::Load,
        Opcode::Store,
        Opcode::Inc,
        Opcode::Dec,
        Opcode::Sense,
        Opcode::Scan,
        Opcode::Gradient,
        Opcode::Move,
        Opcode::Rotate,
        Opcode::Thrust,
        Opcode::Absorb,
        Opcode::Synthesize,
        Opcode::Convert,
        Opcode::Emit,
        Opcode::Receive,
        Opcode::Attach,
        Opcode::Detach,
        Opcode::Transfer,
        Opcode::Replicate,
        Opcode::Divide,
        Opcode::Express,
        Opcode::Silence,
        Opcode::Repair,
        Opcode::Reinforce,
        Opcode::Digest,
        Opcode::Puncture,
        Opcode::Exchange,
        Opcode::Integrate,
    ];

    /// Numeric opcode value.
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decode a raw opcode value.
    pub const fn from_u8(value: u8) -> Option<Opcode> {
        match value {
            0 => Some(Opcode::Add),
            1 => Some(Opcode::Sub),
            2 => Some(Opcode::Mul),
            3 => Some(Opcode::Div),
            4 => Some(Opcode::Min),
            5 => Some(Opcode::Max),
            6 => Some(Opcode::Cmp),
            7 => Some(Opcode::And),
            8 => Some(Opcode::Or),
            9 => Some(Opcode::Not),
            10 => Some(Opcode::Jmp),
            11 => Some(Opcode::Jeq),
            12 => Some(Opcode::Jne),
            13 => Some(Opcode::Jlt),
            14 => Some(Opcode::Jge),
            15 => Some(Opcode::Skip),
            16 => Some(Opcode::Halt),
            17 => Some(Opcode::Load),
            18 => Some(Opcode::Store),
            19 => Some(Opcode::Inc),
            20 => Some(Opcode::Dec),
            21 => Some(Opcode::Sense),
            22 => Some(Opcode::Scan),
            23 => Some(Opcode::Gradient),
            24 => Some(Opcode::Move),
            25 => Some(Opcode::Rotate),
            26 => Some(Opcode::Thrust),
            27 => Some(Opcode::Absorb),
            28 => Some(Opcode::Synthesize),
            29 => Some(Opcode::Convert),
            30 => Some(Opcode::Emit),
            31 => Some(Opcode::Receive),
            32 => Some(Opcode::Attach),
            33 => Some(Opcode::Detach),
            34 => Some(Opcode::Transfer),
            35 => Some(Opcode::Replicate),
            36 => Some(Opcode::Divide),
            37 => Some(Opcode::Express),
            38 => Some(Opcode::Silence),
            39 => Some(Opcode::Repair),
            40 => Some(Opcode::Reinforce),
            41 => Some(Opcode::Digest),
            42 => Some(Opcode::Puncture),
            43 => Some(Opcode::Exchange),
            44 => Some(Opcode::Integrate),
            _ => None,
        }
    }

    /// Canonical assembly mnemonic.
    pub const fn mnemonic(self) -> &'static str {
        match self {
            Opcode::Add => "ADD",
            Opcode::Sub => "SUB",
            Opcode::Mul => "MUL",
            Opcode::Div => "DIV",
            Opcode::Min => "MIN",
            Opcode::Max => "MAX",
            Opcode::Cmp => "CMP",
            Opcode::And => "AND",
            Opcode::Or => "OR",
            Opcode::Not => "NOT",
            Opcode::Jmp => "JMP",
            Opcode::Jeq => "JEQ",
            Opcode::Jne => "JNE",
            Opcode::Jlt => "JLT",
            Opcode::Jge => "JGE",
            Opcode::Skip => "SKIP",
            Opcode::Halt => "HALT",
            Opcode::Load => "LOAD",
            Opcode::Store => "STORE",
            Opcode::Inc => "INC",
            Opcode::Dec => "DEC",
            Opcode::Sense => "SENSE",
            Opcode::Scan => "SCAN",
            Opcode::Gradient => "GRADIENT",
            Opcode::Move => "MOVE",
            Opcode::Rotate => "ROTATE",
            Opcode::Thrust => "THRUST",
            Opcode::Absorb => "ABSORB",
            Opcode::Synthesize => "SYNTHESIZE",
            Opcode::Convert => "CONVERT",
            Opcode::Emit => "EMIT",
            Opcode::Receive => "RECEIVE",
            Opcode::Attach => "ATTACH",
            Opcode::Detach => "DETACH",
            Opcode::Transfer => "TRANSFER",
            Opcode::Replicate => "REPLICATE",
            Opcode::Divide => "DIVIDE",
            Opcode::Express => "EXPRESS",
            Opcode::Silence => "SILENCE",
            Opcode::Repair => "REPAIR",
            Opcode::Reinforce => "REINFORCE",
            Opcode::Digest => "DIGEST",
            Opcode::Puncture => "PUNCTURE",
            Opcode::Exchange => "EXCHANGE",
            Opcode::Integrate => "INTEGRATE",
        }
    }

    /// Parse a mnemonic (case-insensitive).
    pub fn from_mnemonic(text: &str) -> Option<Opcode> {
        Opcode::ALL
            .iter()
            .copied()
            .find(|op| op.mnemonic().eq_ignore_ascii_case(text.trim()))
    }

    /// Functional category of this opcode.
    pub const fn category(self) -> OpcodeCategory {
        match self {
            Opcode::Add | Opcode::Sub | Opcode::Mul | Opcode::Div | Opcode::Min | Opcode::Max => {
                OpcodeCategory::Arithmetic
            }
            Opcode::Cmp | Opcode::And | Opcode::Or | Opcode::Not => OpcodeCategory::Logic,
            Opcode::Jmp
            | Opcode::Jeq
            | Opcode::Jne
            | Opcode::Jlt
            | Opcode::Jge
            | Opcode::Skip
            | Opcode::Halt => OpcodeCategory::Control,
            Opcode::Load | Opcode::Store | Opcode::Inc | Opcode::Dec => OpcodeCategory::Memory,
            Opcode::Sense | Opcode::Scan | Opcode::Gradient => OpcodeCategory::Perception,
            Opcode::Move | Opcode::Rotate | Opcode::Thrust => OpcodeCategory::Movement,
            Opcode::Absorb | Opcode::Synthesize | Opcode::Convert => OpcodeCategory::Metabolism,
            Opcode::Emit | Opcode::Receive => OpcodeCategory::Signal,
            Opcode::Attach | Opcode::Detach | Opcode::Transfer => OpcodeCategory::Cooperation,
            Opcode::Replicate | Opcode::Divide => OpcodeCategory::Reproduction,
            Opcode::Express | Opcode::Silence => OpcodeCategory::Regulation,
            Opcode::Repair | Opcode::Reinforce => OpcodeCategory::Defense,
            Opcode::Digest | Opcode::Puncture => OpcodeCategory::Attack,
            Opcode::Exchange | Opcode::Integrate => OpcodeCategory::Genetics,
        }
    }

    /// True for relative control-flow instructions that carry a target offset.
    pub const fn is_jump(self) -> bool {
        matches!(
            self,
            Opcode::Jmp | Opcode::Jeq | Opcode::Jne | Opcode::Jlt | Opcode::Jge
        )
    }

    /// True for conditional jumps (`JEQ`, `JNE`, `JLT`, `JGE`).
    pub const fn is_conditional_jump(self) -> bool {
        matches!(self, Opcode::Jeq | Opcode::Jne | Opcode::Jlt | Opcode::Jge)
    }
}

/// A raw 32-bit ISA v1 instruction word.
///
/// The raw word is preserved bit-for-bit; unknown opcodes and non-canonical
/// reserved bits survive genome encoding/decoding. Use [`Instruction::opcode`]
/// to inspect the decoded opcode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Instruction(u32);

impl Instruction {
    /// Wrap a raw 32-bit word.
    pub const fn from_word(word: u32) -> Self {
        Self(word)
    }

    /// Return the raw 32-bit word.
    pub const fn word(self) -> u32 {
        self.0
    }

    /// Assemble a canonical instruction word from its fields.
    ///
    /// Register indexes are masked to 4 bits and `imm14` to 14 bits.
    pub const fn encode(opcode: Opcode, rd: u8, ra: u8, rb: u8, imm14: i16) -> Self {
        let word = ((opcode.as_u8() as u32) << 26)
            | (((rd as u32) & REG_MASK) << 22)
            | (((ra as u32) & REG_MASK) << 18)
            | (((rb as u32) & REG_MASK) << 14)
            | ((imm14 as u16 as u32) & IMM14_MASK);
        Self(word)
    }

    /// Encode an instruction with an unsigned 14-bit field (`0..=16383`).
    ///
    /// Values above `16383` are masked to 14 bits.
    pub const fn encode_unsigned(opcode: Opcode, rd: u8, ra: u8, rb: u8, imm: u16) -> Self {
        let word = ((opcode.as_u8() as u32) << 26)
            | (((rd as u32) & REG_MASK) << 22)
            | (((ra as u32) & REG_MASK) << 18)
            | (((rb as u32) & REG_MASK) << 14)
            | ((imm as u32) & IMM14_MASK);
        Self(word)
    }

    /// Raw 6-bit opcode field.
    pub const fn raw_opcode(self) -> u8 {
        ((self.0 >> 26) & OPCODE_MASK) as u8
    }

    /// Decoded opcode, or `None` when the opcode field is not an ISA v1 opcode.
    pub const fn opcode(self) -> Option<Opcode> {
        Opcode::from_u8(self.raw_opcode())
    }

    /// `rd` field (bits 25..22), always `0..=15`.
    pub const fn rd(self) -> u8 {
        ((self.0 >> 22) & REG_MASK) as u8
    }

    /// `ra` field (bits 21..18), always `0..=15`.
    pub const fn ra(self) -> u8 {
        ((self.0 >> 18) & REG_MASK) as u8
    }

    /// `rb` field (bits 17..14), always `0..=15`.
    pub const fn rb(self) -> u8 {
        ((self.0 >> 14) & REG_MASK) as u8
    }

    /// Raw 14-bit immediate field as an unsigned value `0..=16383`.
    pub const fn imm14_raw(self) -> u16 {
        (self.0 & IMM14_MASK) as u16
    }

    /// Sign-extended 14-bit immediate (`-8192..=8191`).
    pub const fn imm14(self) -> i16 {
        let shifted = ((self.0 & IMM14_MASK) << 18) as i32;
        (shifted >> 18) as i16
    }

    /// Return a copy with a different signed immediate field.
    pub const fn with_imm14(self, imm14: i16) -> Self {
        Self((self.0 & !IMM14_MASK) | ((imm14 as u16 as u32) & IMM14_MASK))
    }

    /// Resolve a relative jump target for an instruction at `pc` in a gene of
    /// `gene_len` instructions. Returns `None` if this is not a jump or the
    /// target lies outside `0..gene_len`.
    pub fn jump_target(self, pc: usize, gene_len: usize) -> Option<usize> {
        let op = self.opcode()?;
        if !op.is_jump() {
            return None;
        }
        let target = (pc as i64) + 1 + (self.imm14() as i64);
        if target >= 0 && (target as usize) < gene_len {
            Some(target as usize)
        } else {
            None
        }
    }

    /// Encode a signed jump offset from instruction `pc` to `target`.
    ///
    /// Returns `None` if the offset does not fit in a signed 14-bit immediate.
    pub fn jump_offset(pc: usize, target: usize) -> Option<i16> {
        let offset = (target as i64) - (pc as i64) - 1;
        if offset < IMM14_MIN as i64 || offset > IMM14_MAX as i64 {
            None
        } else {
            Some(offset as i16)
        }
    }
}

/// Named environment/internal channels addressed by a 4-bit channel id.
///
/// The same identifiers are used by `SENSE`, `GRADIENT`, promoter conditions
/// and as substance ids in metabolic/action instructions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Channel {
    Nutrients = 0,
    Energy = 1,
    Light = 2,
    Temperature = 3,
    Oxygen = 4,
    Toxins = 5,
    Biomass = 6,
    Water = 7,
    Integrity = 8,
    Age = 9,
    Neighbors = 10,
    Signal = 11,
    Pheromone = 12,
    Damage = 13,
    Waste = 14,
    Kin = 15,
}

impl Channel {
    /// All 16 named channels in numeric order.
    pub const ALL: [Channel; 16] = [
        Channel::Nutrients,
        Channel::Energy,
        Channel::Light,
        Channel::Temperature,
        Channel::Oxygen,
        Channel::Toxins,
        Channel::Biomass,
        Channel::Water,
        Channel::Integrity,
        Channel::Age,
        Channel::Neighbors,
        Channel::Signal,
        Channel::Pheromone,
        Channel::Damage,
        Channel::Waste,
        Channel::Kin,
    ];

    /// Channel index `0..16`.
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decode a channel index.
    pub const fn from_u8(value: u8) -> Option<Channel> {
        match value {
            0 => Some(Channel::Nutrients),
            1 => Some(Channel::Energy),
            2 => Some(Channel::Light),
            3 => Some(Channel::Temperature),
            4 => Some(Channel::Oxygen),
            5 => Some(Channel::Toxins),
            6 => Some(Channel::Biomass),
            7 => Some(Channel::Water),
            8 => Some(Channel::Integrity),
            9 => Some(Channel::Age),
            10 => Some(Channel::Neighbors),
            11 => Some(Channel::Signal),
            12 => Some(Channel::Pheromone),
            13 => Some(Channel::Damage),
            14 => Some(Channel::Waste),
            15 => Some(Channel::Kin),
            _ => None,
        }
    }

    /// Uppercase canonical name.
    pub const fn name(self) -> &'static str {
        match self {
            Channel::Nutrients => "NUTRIENTS",
            Channel::Energy => "ENERGY",
            Channel::Light => "LIGHT",
            Channel::Temperature => "TEMPERATURE",
            Channel::Oxygen => "OXYGEN",
            Channel::Toxins => "TOXINS",
            Channel::Biomass => "BIOMASS",
            Channel::Water => "WATER",
            Channel::Integrity => "INTEGRITY",
            Channel::Age => "AGE",
            Channel::Neighbors => "NEIGHBORS",
            Channel::Signal => "SIGNAL",
            Channel::Pheromone => "PHEROMONE",
            Channel::Damage => "DAMAGE",
            Channel::Waste => "WASTE",
            Channel::Kin => "KIN",
        }
    }

    /// Parse a channel name (case-insensitive).
    pub fn from_name(text: &str) -> Option<Channel> {
        Channel::ALL
            .iter()
            .copied()
            .find(|ch| ch.name().eq_ignore_ascii_case(text.trim()))
    }
}

/// Named results of the `SCAN` instruction (`ra` field, values `0..=15`).
///
/// Slots `0..=7` are the original neighborhood/field scan kinds; slots
/// `8..=15` are additive kin-recognition scans over neighbors within the
/// configured `surface_sensor_radius`. All kin values are Q16.16 similarity
/// `r` between the cell and each neighbor's surface markers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ScanChannel {
    Neighbors = 0,
    Kin = 1,
    NearestDist = 2,
    NearestDir = 3,
    Signal = 4,
    Danger = 5,
    Food = 6,
    Empty = 7,
    KinMax = 8,
    KinCount = 9,
    KinNearestDist = 10,
    KinNearestDir = 11,
    NonKinNearestDist = 12,
    NonKinNearestDir = 13,
    KinAvg = 14,
    KinStrangerMin = 15,
}

impl ScanChannel {
    /// Number of named scan channels.
    pub const COUNT: usize = 16;

    /// All named scan channels in numeric order.
    pub const ALL: [ScanChannel; 16] = [
        ScanChannel::Neighbors,
        ScanChannel::Kin,
        ScanChannel::NearestDist,
        ScanChannel::NearestDir,
        ScanChannel::Signal,
        ScanChannel::Danger,
        ScanChannel::Food,
        ScanChannel::Empty,
        ScanChannel::KinMax,
        ScanChannel::KinCount,
        ScanChannel::KinNearestDist,
        ScanChannel::KinNearestDir,
        ScanChannel::NonKinNearestDist,
        ScanChannel::NonKinNearestDir,
        ScanChannel::KinAvg,
        ScanChannel::KinStrangerMin,
    ];

    /// Scan kind index `0..16`.
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decode a named scan kind index.
    pub const fn from_u8(value: u8) -> Option<ScanChannel> {
        match value {
            0 => Some(ScanChannel::Neighbors),
            1 => Some(ScanChannel::Kin),
            2 => Some(ScanChannel::NearestDist),
            3 => Some(ScanChannel::NearestDir),
            4 => Some(ScanChannel::Signal),
            5 => Some(ScanChannel::Danger),
            6 => Some(ScanChannel::Food),
            7 => Some(ScanChannel::Empty),
            8 => Some(ScanChannel::KinMax),
            9 => Some(ScanChannel::KinCount),
            10 => Some(ScanChannel::KinNearestDist),
            11 => Some(ScanChannel::KinNearestDir),
            12 => Some(ScanChannel::NonKinNearestDist),
            13 => Some(ScanChannel::NonKinNearestDir),
            14 => Some(ScanChannel::KinAvg),
            15 => Some(ScanChannel::KinStrangerMin),
            _ => None,
        }
    }

    /// Uppercase canonical name.
    pub const fn name(self) -> &'static str {
        match self {
            ScanChannel::Neighbors => "NEIGHBORS",
            ScanChannel::Kin => "KIN",
            ScanChannel::NearestDist => "NEAREST_DIST",
            ScanChannel::NearestDir => "NEAREST_DIR",
            ScanChannel::Signal => "SIGNAL",
            ScanChannel::Danger => "DANGER",
            ScanChannel::Food => "FOOD",
            ScanChannel::Empty => "EMPTY",
            ScanChannel::KinMax => "KIN_MAX",
            ScanChannel::KinCount => "KIN_COUNT",
            ScanChannel::KinNearestDist => "KIN_NEAREST_DIST",
            ScanChannel::KinNearestDir => "KIN_NEAREST_DIR",
            ScanChannel::NonKinNearestDist => "NONKIN_NEAREST_DIST",
            ScanChannel::NonKinNearestDir => "NONKIN_NEAREST_DIR",
            ScanChannel::KinAvg => "KIN_AVG",
            ScanChannel::KinStrangerMin => "KIN_STRANGER_MIN",
        }
    }

    /// Parse a scan channel name (case-insensitive).
    pub fn from_name(text: &str) -> Option<ScanChannel> {
        ScanChannel::ALL
            .iter()
            .copied()
            .find(|sc| sc.name().eq_ignore_ascii_case(text.trim()))
    }
}

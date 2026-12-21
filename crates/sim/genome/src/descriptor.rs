//! Shared ISA v1 instruction descriptors.
//!
//! The normative opcode table remains [`crate::isa`]; this module provides a
//! single machine-readable descriptor for every defined opcode so UI,
//! assembler, debugger and MCP tools do not maintain their own hand-written
//! tables. Default fuel costs live in `vitagene-genevm` (`VmConfig` and
//! `default_opcode_cost_u`) because they are configuration, not encoding.

use crate::genome::{FORMAT_VERSION_V1, FORMAT_VERSION_V2};
use crate::isa::{ISA_VERSION, Opcode, OpcodeCategory};
use crate::mutate::MutationKind;
use crate::mutator::{
    DEFAULT_CROSSOVER_WEIGHT, DEFAULT_MUTATION_WEIGHT, FIDELITY_SCALE, LOCUS_BLOCK_MAGIC,
    LOCUS_BLOCK_VERSION, MUTATION_KIND_COUNT, MutationChoice,
};

/// How an instruction interacts with the comparison flags written by `CMP`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlagEffect {
    /// Neither reads nor writes flags.
    None,
    /// Reads flags (`eq`/`lt`/`gt`) left by the last `CMP`.
    Reads,
    /// Overwrites all comparison flags.
    Writes,
}

impl FlagEffect {
    /// Stable human-readable name.
    pub const fn name(self) -> &'static str {
        match self {
            FlagEffect::None => "None",
            FlagEffect::Reads => "Reads",
            FlagEffect::Writes => "Writes",
        }
    }
}

/// Memory or input access performed by an instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MemoryAccessKind {
    /// No memory, constant-pool or sensory-input access.
    None,
    /// Reads one 32-bit word from the 16-word internal RAM.
    InternalRead,
    /// Writes one 32-bit word to the 16-word internal RAM.
    InternalWrite,
    /// Reads one value from the genome constant pool.
    ConstantPoolRead,
    /// Uses the signed `imm14` field as a small integer immediate.
    Immediate,
    /// `LOAD` selects RAM, constant pool or immediate by its `rb` mode field.
    LoadModes,
    /// Reads an immutable value from `SenseInputs`.
    SenseInput,
}

impl MemoryAccessKind {
    /// Stable human-readable name.
    pub const fn name(self) -> &'static str {
        match self {
            MemoryAccessKind::None => "None",
            MemoryAccessKind::InternalRead => "InternalRead",
            MemoryAccessKind::InternalWrite => "InternalWrite",
            MemoryAccessKind::ConstantPoolRead => "ConstantPoolRead",
            MemoryAccessKind::Immediate => "Immediate",
            MemoryAccessKind::LoadModes => "LoadModes",
            MemoryAccessKind::SenseInput => "SenseInput",
        }
    }
}

/// Control-flow behavior of an instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ControlFlowKind {
    /// Falls through sequentially to `pc + 1`.
    None,
    /// Unconditional relative jump.
    Jump,
    /// Relative jump taken only when the matching `CMP` flag is set.
    ConditionalJump,
    /// Skips the following instruction (`pc + 2`, clamped to gene end).
    SkipNext,
    /// Stops executing the current gene only.
    HaltGene,
}

impl ControlFlowKind {
    /// Stable human-readable name.
    pub const fn name(self) -> &'static str {
        match self {
            ControlFlowKind::None => "None",
            ControlFlowKind::Jump => "Jump",
            ControlFlowKind::ConditionalJump => "ConditionalJump",
            ControlFlowKind::SkipNext => "SkipNext",
            ControlFlowKind::HaltGene => "HaltGene",
        }
    }
}

/// Complete shared description of one ISA v1 opcode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InstructionDescriptor {
    /// Canonical opcode enum value.
    pub opcode: Opcode,
    /// Canonical assembly mnemonic.
    pub mnemonic: &'static str,
    /// Broad functional category.
    pub category: OpcodeCategory,
    /// Canonical assembly operand shape.
    pub operands: &'static str,
    /// Bit-field usage summary (`rd`, `ra`, `rb`, signed/unsigned `imm14`).
    pub encoding: &'static str,
    /// Short English description of the architectural effect.
    pub description: &'static str,
    /// Flag read/write behavior.
    pub flags: FlagEffect,
    /// Memory, constant-pool or input access kind.
    pub memory: MemoryAccessKind,
    /// Control-flow behavior.
    pub control_flow: ControlFlowKind,
}

impl InstructionDescriptor {
    /// True when the instruction reads comparison flags.
    pub const fn reads_flags(&self) -> bool {
        matches!(self.flags, FlagEffect::Reads)
    }

    /// True when the instruction writes comparison flags.
    pub const fn writes_flags(&self) -> bool {
        matches!(self.flags, FlagEffect::Writes)
    }

    /// True when the instruction can raise at least one architectural fault
    /// (as opposed to faults caused by unknown opcodes outside this table).
    pub const fn can_fault(&self) -> bool {
        matches!(
            self.opcode,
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
    }
}

macro_rules! descriptor {
    ($opcode:expr, $operands:expr, $encoding:expr, $description:expr, $flags:expr, $memory:expr, $flow:expr) => {
        InstructionDescriptor {
            opcode: $opcode,
            mnemonic: $opcode.mnemonic(),
            category: $opcode.category(),
            operands: $operands,
            encoding: $encoding,
            description: $description,
            flags: $flags,
            memory: $memory,
            control_flow: $flow,
        }
    };
}

/// Descriptors for all 45 ISA v1 opcodes in numeric opcode order.
pub static OPCODE_DESCRIPTORS: [InstructionDescriptor; 45] = [
    descriptor!(
        Opcode::Add,
        "ADD Rd, Ra, Rb",
        "rd, ra, rb",
        "Saturating Q16.16 addition: rd = ra + rb.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Sub,
        "SUB Rd, Ra, Rb",
        "rd, ra, rb",
        "Saturating Q16.16 subtraction: rd = ra - rb.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Mul,
        "MUL Rd, Ra, Rb",
        "rd, ra, rb",
        "Q16.16 multiply, rounded to nearest with ties away from zero and saturated.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Div,
        "DIV Rd, Ra, Rb",
        "rd, ra, rb",
        "Q16.16 divide truncated toward zero and saturated; divisor 0 writes 0 and faults.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Min,
        "MIN Rd, Ra, Rb",
        "rd, ra, rb",
        "Signed minimum of raw Q16.16 values: rd = min(ra, rb).",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Max,
        "MAX Rd, Ra, Rb",
        "rd, ra, rb",
        "Signed maximum of raw Q16.16 values: rd = max(ra, rb).",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Cmp,
        "CMP Ra, Rb",
        "ra, rb (rd unused)",
        "Signed comparison of raw Q16.16 values; writes flags eq, lt and gt.",
        FlagEffect::Writes,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::And,
        "AND Rd, Ra, Rb",
        "rd, ra, rb",
        "Bitwise AND of raw 32-bit register values: rd = ra & rb.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Or,
        "OR Rd, Ra, Rb",
        "rd, ra, rb",
        "Bitwise OR of raw 32-bit register values: rd = ra | rb.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Not,
        "NOT Rd, Ra",
        "rd, ra (rb unused)",
        "Bitwise NOT of the raw 32-bit register value: rd = !ra.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Jmp,
        "JMP label|target",
        "rd/ra/rb = 0; imm14 signed relative offset",
        "Unconditional relative jump: target = pc + 1 + signed imm14.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::Jump
    ),
    descriptor!(
        Opcode::Jeq,
        "JEQ label|target",
        "rd/ra/rb = 0; imm14 signed relative offset",
        "Jump when flags.eq is set; target = pc + 1 + signed imm14.",
        FlagEffect::Reads,
        MemoryAccessKind::None,
        ControlFlowKind::ConditionalJump
    ),
    descriptor!(
        Opcode::Jne,
        "JNE label|target",
        "rd/ra/rb = 0; imm14 signed relative offset",
        "Jump when flags.gt or flags.lt is set (not equal); target = pc + 1 + imm14.",
        FlagEffect::Reads,
        MemoryAccessKind::None,
        ControlFlowKind::ConditionalJump
    ),
    descriptor!(
        Opcode::Jlt,
        "JLT label|target",
        "rd/ra/rb = 0; imm14 signed relative offset",
        "Jump when flags.lt is set (less than); target = pc + 1 + signed imm14.",
        FlagEffect::Reads,
        MemoryAccessKind::None,
        ControlFlowKind::ConditionalJump
    ),
    descriptor!(
        Opcode::Jge,
        "JGE label|target",
        "rd/ra/rb = 0; imm14 signed relative offset",
        "Jump when flags.gt or flags.eq is set (greater or equal); target = pc + 1 + imm14.",
        FlagEffect::Reads,
        MemoryAccessKind::None,
        ControlFlowKind::ConditionalJump
    ),
    descriptor!(
        Opcode::Skip,
        "SKIP",
        "no operands",
        "Skip the next instruction (advance pc by 2, clamped to the gene end).",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::SkipNext
    ),
    descriptor!(
        Opcode::Halt,
        "HALT",
        "no operands",
        "Stop executing the current gene; other genes may still run within the tick budget.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::HaltGene
    ),
    descriptor!(
        Opcode::Load,
        "LOAD Rd, [Rbase + imm] | POOL[idx] | #imm | literal",
        "rd; rb = mode (0 RAM, 1 pool, 2 immediate); ra = base reg for mode 0; imm14",
        "Load rd by rb mode: 0 = RAM[(ra >> 16) + signed imm14], 1 = constants[imm14 unsigned], 2 = signed imm14 << 16.",
        FlagEffect::None,
        MemoryAccessKind::LoadModes,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Store,
        "STORE Rsrc, [Rbase + imm]",
        "rd = source register; ra = base reg; rb = 0; imm14 signed offset",
        "Store rd into RAM[(ra >> 16) + signed imm14]; rb must be 0.",
        FlagEffect::None,
        MemoryAccessKind::InternalWrite,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Inc,
        "INC Rd[, Ra]",
        "rd, ra (rb unused)",
        "Saturating add of Q16_ONE (1.0) to ra into rd; one-operand form uses rd as ra.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Dec,
        "DEC Rd[, Ra]",
        "rd, ra (rb unused)",
        "Saturating subtract of Q16_ONE (1.0) from ra into rd; one-operand form uses rd as ra.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Sense,
        "SENSE CHANNEL -> Rd",
        "rd, ra = channel index 0..15; rb unused",
        "Read the sensory channel ra from SenseInputs::channels into rd.",
        FlagEffect::None,
        MemoryAccessKind::SenseInput,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Scan,
        "SCAN KIND -> Rd",
        "rd, ra = scan kind 0..15; rb unused",
        "Read scan result ra from SenseInputs::scan into rd (named kinds 0..15; see ScanChannel).",
        FlagEffect::None,
        MemoryAccessKind::SenseInput,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Gradient,
        "GRADIENT CHANNEL -> Rd",
        "rd, ra = channel index 0..15; rb unused",
        "Read the field gradient for channel ra from SenseInputs::gradients into rd.",
        FlagEffect::None,
        MemoryAccessKind::SenseInput,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Move,
        "MOVE Rheading, Rdistance",
        "ra = heading register, rb = distance register (rd unused)",
        "Emit Move { heading: ra, distance: rb } action intent.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Rotate,
        "ROTATE Rdelta",
        "ra = delta register (rd/rb unused)",
        "Emit Rotate { delta: ra } action intent.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Thrust,
        "THRUST Rforce",
        "ra = force register (rd/rb unused)",
        "Emit Thrust { force: ra } action intent.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Absorb,
        "ABSORB CHANNEL, Ramount",
        "ra = channel 0..15, rb = amount register (rd unused)",
        "Emit Absorb { channel: ra, amount: rb } action intent.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Synthesize,
        "SYNTHESIZE PRODUCT, Ramount",
        "ra = product channel 0..15, rb = amount register (rd unused)",
        "Emit Synthesize { product: ra, amount: rb } action intent.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Convert,
        "CONVERT Ramount, FROM, TO",
        "rd = amount register, ra = from channel, rb = to channel",
        "Emit Convert { amount: rd, from: ra, to: rb } action intent.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Emit,
        "EMIT CHANNEL, Rstrength",
        "ra = channel 0..15, rb = strength register (rd unused)",
        "Emit Emit { channel: ra, strength: rb } action intent.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Receive,
        "RECEIVE slot -> Rd",
        "rd = destination register, ra = signal slot 0..15; rb unused",
        "Write inputs.received_signals[ra] to rd and emit Receive { slot: ra }.",
        FlagEffect::None,
        MemoryAccessKind::SenseInput,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Attach,
        "ATTACH Rtarget",
        "ra = target register (rd/rb unused)",
        "Emit Attach { target: ra } action intent.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Detach,
        "DETACH Rtarget",
        "ra = target register (rd/rb unused)",
        "Emit Detach { target: ra } action intent.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Transfer,
        "TRANSFER Ramount, Rtarget, SUBSTANCE",
        "rd = amount register, ra = target register, rb = substance channel",
        "Emit Transfer { substance: rb, amount: rd, target: ra } action intent.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Replicate,
        "REPLICATE",
        "no operands",
        "Emit the Replicate action intent (genome copy is provisioned separately).",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Divide,
        "DIVIDE",
        "no operands",
        "Emit the Divide action intent (cell division is resolved by the scheduler).",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Express,
        "EXPRESS gene|index",
        "rd/ra/rb = 0; imm14 unsigned gene index",
        "Set the epigenome active bit for gene imm14 and emit Express { gene } when in range.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Silence,
        "SILENCE gene|index",
        "rd/ra/rb = 0; imm14 unsigned gene index",
        "Clear the epigenome active bit for gene imm14 and emit Silence { gene } when in range.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Repair,
        "REPAIR Ramount",
        "ra = amount register (rd/rb unused)",
        "Emit Repair { amount: ra } action intent.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Reinforce,
        "REINFORCE Ramount",
        "ra = amount register (rd/rb unused)",
        "Emit Reinforce { amount: ra } action intent.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Digest,
        "DIGEST Rtarget, Ramount",
        "ra = target register, rb = amount register (rd unused)",
        "Emit Digest { target: ra, amount: rb } action intent.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Puncture,
        "PUNCTURE Rtarget",
        "ra = target register (rd/rb unused)",
        "Emit Puncture { target: ra } action intent.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Exchange,
        "EXCHANGE Rpartner",
        "ra = partner register (rd/rb unused)",
        "Emit Exchange { partner: ra } action intent.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
    descriptor!(
        Opcode::Integrate,
        "INTEGRATE locus",
        "rd/ra/rb = 0; imm14 unsigned locus",
        "Emit Integrate { locus: imm14 unsigned } action intent.",
        FlagEffect::None,
        MemoryAccessKind::None,
        ControlFlowKind::None
    ),
];

/// Return descriptors for all 45 ISA v1 opcodes in numeric opcode order.
pub fn opcode_descriptors() -> &'static [InstructionDescriptor] {
    &OPCODE_DESCRIPTORS
}

/// Machine-readable descriptor of the VGEN genome container and VGEN v2
/// mutator locus block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GenomeFormatDescriptor {
    /// Legacy format version without a mutator locus.
    pub format_version_v1: u16,
    /// Current format version with a mutator locus block.
    pub format_version_v2: u16,
    /// ISA version carried by VGEN v1 and v2 headers (ISA v1 unchanged).
    pub isa_version: u16,
    /// Magic tag of the VGEN v2 mutator locus block.
    pub mutator_block_magic: [u8; 4],
    /// Version of the mutator locus block payload.
    pub mutator_block_version: u16,
    /// Number of unary mutation kinds (weight slots) in the locus block.
    pub mutation_kind_count: usize,
    /// Canonical unary mutation kind names in weight order.
    pub mutation_kind_names: [&'static str; MUTATION_KIND_COUNT],
    /// Default unary weights for the legacy/implicit and default locus.
    pub default_weights: [u16; MUTATION_KIND_COUNT],
    /// Default crossover-hook weight.
    pub default_crossover_weight: u16,
    /// Q16.16 scale of the fidelity field.
    pub fidelity_scale: u32,
    /// Whether the locus carries a weighted crossover hook in addition to the
    /// nine unary mutation kinds.
    pub weighted_crossover_hook: bool,
}

/// Canonical unary mutation kind names in [`MutationKind::ALL`] order.
pub const MUTATION_KIND_NAMES: [&str; MUTATION_KIND_COUNT] = [
    "point",
    "substitution",
    "insertion",
    "deletion",
    "duplication",
    "inversion",
    "translocation",
    "regulatory",
    "genome_duplication",
];

/// Return the canonical descriptor of the VGEN container and mutator locus.
pub const fn genome_format_descriptor() -> GenomeFormatDescriptor {
    GenomeFormatDescriptor {
        format_version_v1: FORMAT_VERSION_V1,
        format_version_v2: FORMAT_VERSION_V2,
        isa_version: ISA_VERSION,
        mutator_block_magic: LOCUS_BLOCK_MAGIC,
        mutator_block_version: LOCUS_BLOCK_VERSION,
        mutation_kind_count: MUTATION_KIND_COUNT,
        mutation_kind_names: MUTATION_KIND_NAMES,
        default_weights: [DEFAULT_MUTATION_WEIGHT; MUTATION_KIND_COUNT],
        default_crossover_weight: DEFAULT_CROSSOVER_WEIGHT,
        fidelity_scale: FIDELITY_SCALE,
        weighted_crossover_hook: true,
    }
}

/// Stable snake_case name of a unary mutation kind (matches
/// [`MutationKind::index`] order and lineage vocabulary).
pub const fn mutation_kind_name(kind: MutationKind) -> &'static str {
    MUTATION_KIND_NAMES[kind.index()]
}

/// Stable name of a mutator-locus selection outcome.
pub const fn mutation_choice_name(choice: MutationChoice) -> &'static str {
    match choice {
        MutationChoice::Kind(kind) => mutation_kind_name(kind),
        MutationChoice::Crossover => "crossover",
    }
}

impl Opcode {
    /// Shared descriptor for this opcode.
    pub fn descriptor(self) -> &'static InstructionDescriptor {
        &OPCODE_DESCRIPTORS[self.as_u8() as usize]
    }
}

#[cfg(test)]
#[path = "../tests/unit/descriptor.rs"]
mod tests;

//! Cell VM state and epigenome (active gene mask).

use std::fmt;

use vitagene_genome::{MEMORY_BYTES, REGISTER_COUNT};

/// Sentinel value for "no active gene".
pub const NO_GENE: u16 = u16::MAX;

/// Typed reason for a non-fatal GeneVM fault (ADR-0007).
///
/// Faults increment [`VmState::faults`], update [`VmState::last_fault`], and
/// are recorded on trace events. They never abort the tick: execution
/// continues at the next instruction until `HALT`, gene end, budget/fuel
/// exhaustion or a breakpoint. Faulting instructions pay their normal opcode
/// cost (unknown opcodes pay `VmConfig::fault_cost`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FaultKind {
    /// `DIV` with a zero divisor (writes `0` to `rd` and faults).
    DivisionByZero,
    /// Instruction word with an unknown/unassigned opcode (safe faulting NOP).
    UnknownOpcode,
    /// Memory word address outside `0..16` or constant-pool index out of
    /// range; destination register and memory are left unchanged.
    InvalidAddress,
    /// Jump target outside `0..gene_len`; the jump is not performed and
    /// execution falls through to `ip + 1`.
    InvalidJump,
    /// Invalid operand encoding/mode (e.g. `LOAD` mode, `STORE` with
    /// `rb != 0`) or out-of-range target (e.g. `EXPRESS`/`SILENCE` gene).
    InvalidOperand,
}

impl FaultKind {
    /// Stable human-readable variant name.
    pub const fn name(self) -> &'static str {
        match self {
            FaultKind::DivisionByZero => "DivisionByZero",
            FaultKind::UnknownOpcode => "UnknownOpcode",
            FaultKind::InvalidAddress => "InvalidAddress",
            FaultKind::InvalidJump => "InvalidJump",
            FaultKind::InvalidOperand => "InvalidOperand",
        }
    }
}

impl fmt::Display for FaultKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Flags produced by `CMP` and consumed by conditional jumps.
///
/// All flags start `false`, so no conditional jump is taken before the first
/// executed `CMP`. `JGE` means `greater || equal`; `JNE` means `greater || less`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct CmpFlags {
    /// `left == right` from the last `CMP`.
    pub eq: bool,
    /// `left < right` from the last `CMP`.
    pub lt: bool,
    /// `left > right` from the last `CMP`.
    pub gt: bool,
}

impl CmpFlags {
    /// Flags resulting from comparing two signed 32-bit values.
    pub const fn from_cmp(left: i32, right: i32) -> Self {
        Self {
            eq: left == right,
            lt: left < right,
            gt: left > right,
        }
    }

    /// True when `left >= right` for the last comparison.
    pub const fn ge(self) -> bool {
        self.gt || self.eq
    }

    /// True when `left != right` for the last comparison.
    pub const fn ne(self) -> bool {
        self.gt || self.lt
    }
}

/// Epigenome: mutable active/silenced gene mask.
///
/// New genes default to active (`true`); promoters are evaluated on top of
/// this mask. `EXPRESS` sets a gene's mask bit to `true`, `SILENCE` sets it to
/// `false`. `ConditionSource::GeneActive` reads this mask as Q16.16 `1.0`/`0.0`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Epigenome {
    /// Active mask indexed by gene index (`true` = not silenced).
    pub active: Vec<bool>,
}

impl Epigenome {
    /// Create an epigenome where all `gene_count` genes are active.
    pub fn new(gene_count: usize) -> Self {
        Self {
            active: vec![true; gene_count],
        }
    }

    /// Resize the mask to `gene_count` genes, preserving existing marks and
    /// defaulting newly added genes to active (`true`).
    pub fn prepare_for(&mut self, gene_count: usize) {
        if self.active.len() < gene_count {
            self.active.resize(gene_count, true);
        } else if self.active.len() > gene_count {
            self.active.truncate(gene_count);
        }
    }

    /// Effective mask bit for a gene (`false` if out of range).
    pub fn is_active(&self, gene: u16) -> bool {
        self.active.get(gene as usize).copied().unwrap_or(false)
    }

    /// Set a gene's mask bit. Returns `false` if `gene` is out of range.
    pub fn set_active(&mut self, gene: usize, active: bool) -> bool {
        if let Some(slot) = self.active.get_mut(gene) {
            *slot = active;
            true
        } else {
            false
        }
    }

    /// Expose a gene (set mask bit true). Returns `false` if out of range.
    pub fn express(&mut self, gene: u16) -> bool {
        self.set_active(gene as usize, true)
    }

    /// Silence a gene (set mask bit false). Returns `false` if out of range.
    pub fn silence(&mut self, gene: u16) -> bool {
        self.set_active(gene as usize, false)
    }

    /// Number of active genes.
    pub fn active_count(&self) -> usize {
        self.active.iter().filter(|active| **active).count()
    }

    /// Borrow the active gene mask.
    pub fn mask(&self) -> &[bool] {
        &self.active
    }
}

/// Architecture-visible GeneVM state (deterministic, no floating point).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmState {
    /// 16 general-purpose registers holding Q16.16 values.
    pub registers: [i32; REGISTER_COUNT],
    /// 64 bytes of internal memory (16 little-endian 32-bit words).
    pub memory: [u8; MEMORY_BYTES],
    /// Instruction pointer relative to the active gene (`0` when idle).
    pub ip: u32,
    /// Currently active gene index, or [`NO_GENE`].
    pub active_gene: u16,
    /// Remaining fuel in Q16.16 energy units (never spent below zero).
    pub fuel: i32,
    /// Comparison flags set by `CMP`.
    pub flags: CmpFlags,
    /// Cumulative fault count (unknown opcodes, invalid addresses/jumps/
    /// operands, division by zero). Faults are counted and non-fatal.
    pub faults: u32,
    /// Most recent fault kind, if any. Persists across ticks until another
    /// fault overwrites it or the VM state is reset.
    pub last_fault: Option<FaultKind>,
    /// True when execution is halted for the current tick (finished/starved).
    pub halted: bool,
    /// Active/silenced gene mask.
    pub epigenome: Epigenome,
    /// Number of VM ticks started (incremented at each new tick).
    pub tick: u64,
}

impl VmState {
    /// Create a fresh state with zeroed registers/memory, no active gene and
    /// all genes active in the epigenome (initialized lazily per genome).
    ///
    /// Negative initial fuel is clamped to zero.
    pub fn new(fuel: i32) -> Self {
        Self {
            registers: [0; REGISTER_COUNT],
            memory: [0; MEMORY_BYTES],
            ip: 0,
            active_gene: NO_GENE,
            fuel: fuel.max(0),
            flags: CmpFlags::default(),
            faults: 0,
            last_fault: None,
            halted: false,
            epigenome: Epigenome::default(),
            tick: 0,
        }
    }

    /// Read a register (`reg >= 16` reads as 0).
    pub fn register(&self, reg: u8) -> i32 {
        self.registers.get(reg as usize).copied().unwrap_or(0)
    }

    /// Write a register (`reg >= 16` is ignored).
    pub fn set_register(&mut self, reg: u8, value: i32) {
        if let Some(slot) = self.registers.get_mut(reg as usize) {
            *slot = value;
        }
    }

    /// Read one 32-bit memory word (`addr >= 16` returns 0).
    pub fn memory_word(&self, addr: usize) -> u32 {
        if addr >= MEMORY_BYTES / 4 {
            return 0;
        }
        let offset = addr * 4;
        let mut bytes = [0u8; 4];
        bytes.copy_from_slice(&self.memory[offset..offset + 4]);
        u32::from_le_bytes(bytes)
    }

    /// Write one 32-bit memory word (`addr >= 16` is ignored).
    pub fn set_memory_word(&mut self, addr: usize, word: u32) {
        if addr >= MEMORY_BYTES / 4 {
            return;
        }
        let offset = addr * 4;
        self.memory[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
    }
}

impl Default for VmState {
    fn default() -> Self {
        Self::new(0)
    }
}

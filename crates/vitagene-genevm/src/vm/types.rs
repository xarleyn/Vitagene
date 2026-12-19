use vitagene_genome::{Instruction, Opcode};

use crate::inputs::ActionIntent;
use crate::state::VmState;

/// Why a tick (or paused segment) stopped executing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StopReason {
    /// Per-tick instruction budget was exhausted.
    BudgetExhausted,
    /// Fuel was insufficient for the next activation or instruction.
    OutOfFuel,
    /// All genes were considered and eligible genes finished or halted.
    AllGenesDone,
    /// No gene passed its promoter/epigenome checks.
    NoActiveGenes,
    /// Execution paused before an instruction because a breakpoint matched.
    Breakpoint,
}

/// Cumulative result of a VM tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TickReport {
    /// Tick number (`VmState::tick`).
    pub tick: u64,
    /// Reason execution stopped.
    pub stop_reason: StopReason,
    /// Number of instructions executed in this tick.
    pub executed_instructions: u32,
    /// Fuel spent on gene activation/expression costs.
    pub expression_fuel_spent: i32,
    /// Fuel spent on instruction costs.
    pub instruction_fuel_spent: i32,
    /// Total fuel spent (expression + instructions).
    pub total_fuel_spent: i32,
    /// Faults raised during this tick.
    pub faults: u32,
    /// Number of action intents currently buffered for this tick.
    pub actions_emitted: u32,
    /// Genes activated in this tick, in activation order.
    pub genes_activated: Vec<u16>,
    /// Genes that executed `HALT` in this tick, in order.
    pub genes_halted: Vec<u16>,
    /// Fuel remaining after the tick (never negative for non-negative inputs).
    pub fuel_remaining: i32,
}

/// Scalar outcome of one VM tick for hot paths that do not consume
/// per-gene activation lists (see [`GeneVm::run_tick_summary`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickSummary {
    /// Number of instructions executed in this tick.
    pub executed_instructions: u32,
    /// Faults raised during this tick.
    pub faults: u32,
}

/// Result of a single [`GeneVm::step_instruction`] call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepOutcome {
    /// Tick number this step belongs to.
    pub tick: u64,
    /// True when an instruction was actually executed.
    pub executed: bool,
    /// Gene whose instruction was executed (or attempted).
    pub gene: u16,
    /// Instruction pointer before execution.
    pub ip: u32,
    /// Raw instruction word, if available.
    pub word: Option<u32>,
    /// Decoded opcode, if available.
    pub opcode: Option<Opcode>,
    /// Register write performed by the instruction, if any.
    pub reg_write: Option<(u8, i32)>,
    /// Intent accepted into the tick's action buffer, if any.
    pub action: Option<ActionIntent>,
    /// Total fuel spent during this step (negative or zero; includes any
    /// gene activation cost paid in this step).
    pub fuel_delta: i32,
    /// True when this step's instruction faulted.
    pub fault: bool,
    /// Gene activated during this step, if any.
    pub gene_activated: Option<u16>,
    /// True when the tick finished on this step.
    pub tick_finished: bool,
    /// Stop reason when the tick finished on this step.
    pub stop_reason: Option<StopReason>,
}

/// Declarative extra condition for a [`Breakpoint`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BreakCondition {
    /// Register equals `value` (`register >= 16` never matches).
    RegisterEquals {
        /// Register index.
        register: u8,
        /// Expected raw value.
        value: i32,
    },
    /// Register is greater than or equal to `value`.
    RegisterAtLeast {
        /// Register index.
        register: u8,
        /// Lower bound (inclusive).
        value: i32,
    },
    /// Remaining fuel is strictly below the threshold.
    FuelBelow(i32),
    /// Cumulative fault counter is at least the threshold.
    FaultsAtLeast(u32),
    /// The instruction about to execute decodes to this opcode.
    Opcode(Opcode),
    /// Internal memory word at `address` (`0..16`) equals `value` (raw u32).
    /// Out-of-range addresses never match.
    MemoryEquals {
        /// Word address (`0..16`).
        address: u8,
        /// Expected raw little-endian word value.
        value: u32,
    },
    /// Internal memory word at `address` (`0..16`) is at least `value` as an
    /// unsigned raw u32. Out-of-range addresses never match.
    MemoryAtLeast {
        /// Word address (`0..16`).
        address: u8,
        /// Inclusive unsigned lower bound.
        value: u32,
    },
}

/// Breakpoint checked before an instruction executes during [`GeneVm::run_tick`](super::GeneVm::run_tick).
///
/// A breakpoint matches when all configured filters match. `None` fields match
/// everything. `ip` is relative to the active gene. Breakpoints do not affect
/// state or determinism unless `run_tick` stops on them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Breakpoint {
    /// Match only this gene index.
    pub gene: Option<u16>,
    /// Match only this instruction pointer (within the gene).
    pub ip: Option<u32>,
    /// Optional extra state/instruction condition.
    pub condition: Option<BreakCondition>,
}

impl Breakpoint {
    /// Match any instruction.
    pub fn any() -> Self {
        Self::default()
    }

    /// Match the first instruction of `gene` (via builder filters).
    pub fn at_gene(gene: u16) -> Self {
        Self {
            gene: Some(gene),
            ..Self::default()
        }
    }

    /// Builder: restrict to a gene.
    pub fn gene(mut self, gene: u16) -> Self {
        self.gene = Some(gene);
        self
    }

    /// Builder: restrict to an instruction pointer.
    pub fn ip(mut self, ip: u32) -> Self {
        self.ip = Some(ip);
        self
    }

    /// Builder: add a state condition.
    pub fn condition(mut self, condition: BreakCondition) -> Self {
        self.condition = Some(condition);
        self
    }

    /// Evaluate this breakpoint against the current state and next instruction.
    pub fn matches(&self, state: &VmState, active_gene: u16, ip: u32, word: u32) -> bool {
        if let Some(gene) = self.gene
            && gene != active_gene
        {
            return false;
        }
        if let Some(expected_ip) = self.ip
            && expected_ip != ip
        {
            return false;
        }
        match &self.condition {
            None => true,
            Some(cond) => cond.eval(state, word),
        }
    }
}

impl BreakCondition {
    fn eval(self, state: &VmState, word: u32) -> bool {
        match self {
            BreakCondition::RegisterEquals { register, value } => {
                (register as usize) < state.registers.len()
                    && state.registers[register as usize] == value
            }
            BreakCondition::RegisterAtLeast { register, value } => {
                (register as usize) < state.registers.len()
                    && state.registers[register as usize] >= value
            }
            BreakCondition::FuelBelow(threshold) => state.fuel < threshold,
            BreakCondition::FaultsAtLeast(count) => state.faults >= count,
            BreakCondition::Opcode(opcode) => Instruction::from_word(word).opcode() == Some(opcode),
            BreakCondition::MemoryEquals { address, value } => {
                (address as usize) < state.memory.len() / 4
                    && state.memory_word(address as usize) == value
            }
            BreakCondition::MemoryAtLeast { address, value } => {
                (address as usize) < state.memory.len() / 4
                    && state.memory_word(address as usize) >= value
            }
        }
    }
}

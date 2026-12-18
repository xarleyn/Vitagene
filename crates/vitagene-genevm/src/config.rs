//! VM configuration, execution budget and fuel cost table.

use vitagene_genome::{Gene, Opcode, Q16_ONE};

/// Default per-cell instruction budget per VM tick (docs/04 §4.3).
pub const DEFAULT_INSTRUCTIONS_PER_TICK: u32 = 32;

/// Default maximum number of intents kept in [`crate::CellActions`] per tick.
pub const DEFAULT_MAX_ACTIONS_PER_TICK: usize = 64;

/// Default bounded trace ring buffer capacity.
pub const DEFAULT_TRACE_CAPACITY: usize = 256;

/// Configuration for [`crate::GeneVm`].
///
/// All fuel costs are Q16.16 fixed-point energy values (`Q16_ONE == 1.0`).
/// Costs are clamped to non-negative values at execution time, so misconfigured
/// negative costs can never create free energy or increase fuel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmConfig {
    /// Maximum instruction executions per cell per tick.
    pub instructions_per_tick: u32,
    /// Maximum number of action intents buffered per tick.
    pub max_actions_per_tick: usize,
    /// Base fuel paid whenever a gene is activated (before its own cost).
    pub gene_activation_base_cost: i32,
    /// Fuel cost charged for an unknown/invalid opcode word (faulting NOP).
    pub fault_cost: i32,
    /// Fuel cost per opcode indexed by [`Opcode::as_u8`] (array length 64).
    pub costs: [i32; 64],
    /// Trace ring buffer capacity (0 disables storing trace events).
    pub trace_capacity: usize,
}

impl Default for VmConfig {
    fn default() -> Self {
        let mut config = Self {
            instructions_per_tick: DEFAULT_INSTRUCTIONS_PER_TICK,
            max_actions_per_tick: DEFAULT_MAX_ACTIONS_PER_TICK,
            gene_activation_base_cost: Q16_ONE,
            fault_cost: 2 * Q16_ONE,
            costs: [0; 64],
            trace_capacity: DEFAULT_TRACE_CAPACITY,
        };
        let one = Q16_ONE;
        for (op, cost) in [
            (Opcode::Add, one),
            (Opcode::Sub, one),
            (Opcode::Mul, one),
            (Opcode::Div, one),
            (Opcode::Min, one),
            (Opcode::Max, one),
            (Opcode::Cmp, one),
            (Opcode::And, one),
            (Opcode::Or, one),
            (Opcode::Not, one),
            (Opcode::Jmp, one),
            (Opcode::Jeq, one),
            (Opcode::Jne, one),
            (Opcode::Jlt, one),
            (Opcode::Jge, one),
            (Opcode::Skip, one),
            (Opcode::Halt, one),
            (Opcode::Load, 2 * one),
            (Opcode::Store, 2 * one),
            (Opcode::Inc, 2 * one),
            (Opcode::Dec, 2 * one),
            (Opcode::Sense, 3 * one),
            (Opcode::Scan, 3 * one),
            (Opcode::Gradient, 3 * one),
            (Opcode::Move, 4 * one),
            (Opcode::Rotate, 4 * one),
            (Opcode::Thrust, 4 * one),
            (Opcode::Absorb, 4 * one),
            (Opcode::Synthesize, 4 * one),
            (Opcode::Convert, 4 * one),
            (Opcode::Emit, 4 * one),
            (Opcode::Receive, 4 * one),
            (Opcode::Attach, 5 * one),
            (Opcode::Detach, 5 * one),
            (Opcode::Transfer, 5 * one),
            (Opcode::Replicate, 8 * one),
            (Opcode::Divide, 8 * one),
            (Opcode::Express, 3 * one),
            (Opcode::Silence, 3 * one),
            (Opcode::Repair, 5 * one),
            (Opcode::Reinforce, 5 * one),
            (Opcode::Digest, 6 * one),
            (Opcode::Puncture, 6 * one),
            (Opcode::Exchange, 8 * one),
            (Opcode::Integrate, 8 * one),
        ] {
            config.costs[op.as_u8() as usize] = cost;
        }
        config
    }
}

impl VmConfig {
    /// Fuel cost of executing a defined opcode (non-negative).
    pub fn instruction_cost(&self, opcode: Option<Opcode>) -> i32 {
        match opcode {
            Some(op) => self.costs[op.as_u8() as usize].max(0),
            None => self.fault_cost.max(0),
        }
    }

    /// Fuel cost of activating a gene: base activation cost + gene expression cost.
    pub fn gene_activation_cost(&self, gene: &Gene) -> i32 {
        self.gene_activation_base_cost
            .max(0)
            .saturating_add(gene.expression_cost.max(0))
    }
}

//! VM configuration, execution budget and fuel cost table.

use vitagene_genome::{Gene, Opcode};

/// Default per-cell instruction budget per VM tick (docs/04 §4.3).
pub const DEFAULT_INSTRUCTIONS_PER_TICK: u32 = 32;

/// Default maximum number of intents kept in [`crate::CellActions`] per tick.
pub const DEFAULT_MAX_ACTIONS_PER_TICK: usize = 64;

/// Default bounded trace ring buffer capacity.
pub const DEFAULT_TRACE_CAPACITY: usize = 256;

/// Raw Q16.16 value of one energy unit `u` (`1u = 1/256 E = 256 raw`).
///
/// Energy is accounted in Q16.16 raw units (`1 E = 65536 raw = 256u`). GeneVM
/// instruction and activation costs are calibrated in `u`; physical action
/// costs (movement, replication, division, bonds, ...) are charged separately
/// by metabolism/scheduler. `Gene::expression_cost` values are raw Q16.16
/// energy and are added as-is.
pub const U_RAW: i32 = 256;

/// Configuration for [`crate::GeneVm`].
///
/// All fuel costs are Q16.16 fixed-point energy values on the `u` scale
/// (`1u = U_RAW = 256 raw`, `1 E = 65536 raw`). `Gene::expression_cost` is
/// stored in raw Q16.16 energy and is added to the activation dispatch cost
/// as-is. Costs are clamped to non-negative values at execution time, so
/// misconfigured negative costs can never create free energy or increase fuel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmConfig {
    /// Maximum instruction executions per cell per tick.
    pub instructions_per_tick: u32,
    /// Maximum number of action intents buffered per tick.
    pub max_actions_per_tick: usize,
    /// Base dispatch fuel paid whenever a gene is activated (1u by default),
    /// before its own `expression_cost`.
    pub gene_activation_base_cost: i32,
    /// Fuel cost charged for an unknown/invalid opcode word (faulting NOP,
    /// 1u by default). Known opcodes that fault still pay their normal opcode
    /// cost; faults are counted and non-fatal.
    pub fault_cost: i32,
    /// Fuel cost per opcode indexed by [`Opcode::as_u8`] (array length 64).
    /// Defaults are calibrated in `u` (ADR-0007).
    pub costs: [i32; 64],
    /// Trace ring buffer capacity (0 disables storing trace events).
    pub trace_capacity: usize,
}

impl Default for VmConfig {
    fn default() -> Self {
        let mut config = Self {
            instructions_per_tick: DEFAULT_INSTRUCTIONS_PER_TICK,
            max_actions_per_tick: DEFAULT_MAX_ACTIONS_PER_TICK,
            gene_activation_base_cost: U_RAW,
            fault_cost: U_RAW,
            costs: [0; 64],
            trace_capacity: DEFAULT_TRACE_CAPACITY,
        };
        let one = U_RAW;
        let two = 2 * U_RAW;
        let three = 3 * U_RAW;
        let four = 4 * U_RAW;
        for (op, cost) in [
            // Simple arithmetic and bitwise logic: 1u.
            (Opcode::Add, one),
            (Opcode::Sub, one),
            (Opcode::Min, one),
            (Opcode::Max, one),
            (Opcode::Cmp, one),
            (Opcode::And, one),
            (Opcode::Or, one),
            (Opcode::Not, one),
            // Control flow: 1u.
            (Opcode::Jmp, one),
            (Opcode::Jeq, one),
            (Opcode::Jne, one),
            (Opcode::Jlt, one),
            (Opcode::Jge, one),
            (Opcode::Skip, one),
            (Opcode::Halt, one),
            // More expensive arithmetic and memory accesses.
            (Opcode::Mul, two),
            (Opcode::Div, three),
            (Opcode::Load, two),
            (Opcode::Store, two),
            (Opcode::Inc, one),
            (Opcode::Dec, one),
            // Perception: SENSE 2u, GRADIENT 3u, SCAN 4u.
            (Opcode::Sense, two),
            (Opcode::Gradient, three),
            (Opcode::Scan, four),
            // Actions (VM instruction cost only; physical costs are separate).
            (Opcode::Move, two),
            (Opcode::Rotate, two),
            (Opcode::Thrust, two),
            (Opcode::Absorb, two),
            (Opcode::Synthesize, two),
            (Opcode::Convert, two),
            (Opcode::Emit, two),
            (Opcode::Receive, two),
            (Opcode::Attach, two),
            (Opcode::Detach, two),
            (Opcode::Transfer, two),
            (Opcode::Replicate, two),
            (Opcode::Divide, two),
            (Opcode::Express, two),
            (Opcode::Silence, two),
            (Opcode::Repair, two),
            (Opcode::Reinforce, two),
            (Opcode::Digest, three),
            (Opcode::Puncture, three),
            (Opcode::Exchange, three),
            (Opcode::Integrate, three),
        ] {
            config.costs[op.as_u8() as usize] = cost;
        }
        config
    }
}

impl VmConfig {
    /// Fuel cost of executing a defined opcode (non-negative).
    ///
    /// Unknown opcode words use [`VmConfig::fault_cost`] (1u by default).
    pub fn instruction_cost(&self, opcode: Option<Opcode>) -> i32 {
        match opcode {
            Some(op) => self.costs[op.as_u8() as usize].max(0),
            None => self.fault_cost.max(0),
        }
    }

    /// Fuel cost of activating a gene: base dispatch cost + gene expression
    /// cost.
    ///
    /// `gene.expression_cost` is raw Q16.16 energy and is added as-is; both
    /// values are clamped to non-negative before the saturating add.
    pub fn gene_activation_cost(&self, gene: &Gene) -> i32 {
        self.gene_activation_base_cost
            .max(0)
            .saturating_add(gene.expression_cost.max(0))
    }
}

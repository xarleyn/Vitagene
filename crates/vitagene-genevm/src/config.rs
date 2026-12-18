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

/// Default VM cost of an opcode in `u` units (`1u = U_RAW = 256 raw`).
///
/// This is the mapping used by [`VmConfig::default`] (ADR-0007, docs/04 §4.5):
/// simple ALU/logic/control/`INC`/`DEC` are 1u; `MUL`, `LOAD`, `STORE`,
/// `SENSE` and most action/metabolic/regulatory instructions are 2u; `DIV`,
/// `GRADIENT`, `DIGEST`, `PUNCTURE`, `EXCHANGE`, `INTEGRATE` are 3u; `SCAN`
/// is 4u. Unknown opcodes use [`VmConfig::fault_cost`] (1u by default).
pub const fn default_opcode_cost_u(opcode: Opcode) -> u16 {
    match opcode {
        Opcode::Add
        | Opcode::Sub
        | Opcode::Min
        | Opcode::Max
        | Opcode::Cmp
        | Opcode::And
        | Opcode::Or
        | Opcode::Not
        | Opcode::Jmp
        | Opcode::Jeq
        | Opcode::Jne
        | Opcode::Jlt
        | Opcode::Jge
        | Opcode::Skip
        | Opcode::Halt
        | Opcode::Inc
        | Opcode::Dec => 1,
        Opcode::Mul
        | Opcode::Load
        | Opcode::Store
        | Opcode::Sense
        | Opcode::Move
        | Opcode::Rotate
        | Opcode::Thrust
        | Opcode::Absorb
        | Opcode::Synthesize
        | Opcode::Convert
        | Opcode::Emit
        | Opcode::Receive
        | Opcode::Attach
        | Opcode::Detach
        | Opcode::Transfer
        | Opcode::Replicate
        | Opcode::Divide
        | Opcode::Express
        | Opcode::Silence
        | Opcode::Repair
        | Opcode::Reinforce => 2,
        Opcode::Div
        | Opcode::Gradient
        | Opcode::Digest
        | Opcode::Puncture
        | Opcode::Exchange
        | Opcode::Integrate => 3,
        Opcode::Scan => 4,
    }
}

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
        for opcode in Opcode::ALL {
            config.costs[opcode.as_u8() as usize] = default_opcode_cost_u(opcode) as i32 * U_RAW;
        }
        config
    }
}

impl VmConfig {
    /// Raw fuel cost of executing a defined opcode (convenience alias for
    /// [`VmConfig::instruction_cost`]).
    pub fn opcode_cost_for(&self, opcode: Opcode) -> i32 {
        self.instruction_cost(Some(opcode))
    }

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

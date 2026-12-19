//! GeneVM execution engine, breakpoints, tick reports and single-step API.

use vitagene_core::Fx;
use vitagene_genome::{Gene, Genome, Instruction, Opcode, Q16_ONE};

use crate::config::VmConfig;
use crate::inputs::{ActionIntent, CellActions, SenseInputs};
use crate::state::{CmpFlags, FaultKind, NO_GENE, VmState};
use crate::trace::{TraceBuffer, TraceEvent};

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
    /// Action intent emitted by the instruction, if any.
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
}

/// Breakpoint checked before an instruction executes during [`GeneVm::run_tick`].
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
        }
    }
}

#[derive(Debug, Clone)]
struct RunContext {
    order: Vec<u16>,
    next_order_pos: usize,
    budget_remaining: u32,
    gene_loaded: bool,
    saw_eligible: bool,
    record_genes: bool,
    report: TickReport,
}

enum Activation {
    Activated { gene: u16 },
    Exhausted { reason: StopReason },
    OutOfFuel,
}

struct Executed {
    event: TraceEvent,
    halted_gene: bool,
    gene_ended: bool,
    action: Option<ActionIntent>,
}

enum ExecOutcome {
    Executed(Executed),
    OutOfFuel,
}

/// Deterministic GeneVM for one cell.
///
/// The VM owns the architecture-visible [`VmState`], a bounded [`TraceBuffer`],
/// breakpoints for debugging, and (only while a tick is paused at a breakpoint)
/// the resumable per-tick execution context.
#[derive(Debug, Clone)]
pub struct GeneVm {
    /// VM configuration.
    pub config: VmConfig,
    /// Architecture-visible deterministic state.
    pub state: VmState,
    /// Bounded execution trace ring buffer.
    pub trace: TraceBuffer,
    breakpoints: Vec<(u64, Breakpoint)>,
    next_breakpoint_id: u64,
    context: Option<RunContext>,
    order_buf: Vec<u16>,
}

impl GeneVm {
    /// Create a VM with zero fuel.
    pub fn new(config: VmConfig) -> Self {
        Self::with_state(config, VmState::new(0))
    }

    /// Create a VM with the given initial fuel.
    pub fn with_fuel(config: VmConfig, fuel: i32) -> Self {
        Self::with_state(config, VmState::new(fuel))
    }

    /// Create a VM from an existing state and configuration.
    pub fn with_state(config: VmConfig, state: VmState) -> Self {
        let trace = TraceBuffer::new(config.trace_capacity);
        Self {
            config,
            state,
            trace,
            breakpoints: Vec::new(),
            next_breakpoint_id: 1,
            context: None,
            order_buf: Vec::new(),
        }
    }

    /// Reset state to a fresh `VmState` with `fuel`, clear trace and discard
    /// any paused tick context. Breakpoints and configuration are preserved.
    pub fn reset(&mut self, fuel: i32) {
        self.state = VmState::new(fuel);
        self.trace.clear();
        self.context = None;
    }

    /// Clear stored trace events (keeps dropped counter and capacity).
    pub fn clear_trace(&mut self) {
        self.trace.clear();
    }

    /// True while a tick is paused mid-execution (e.g. at a breakpoint).
    pub fn is_tick_in_progress(&self) -> bool {
        self.context.is_some()
    }

    // -----------------------------------------------------------------
    // Breakpoints
    // -----------------------------------------------------------------

    /// Add a breakpoint and return its stable id.
    pub fn add_breakpoint(&mut self, breakpoint: Breakpoint) -> u64 {
        let id = self.next_breakpoint_id;
        self.next_breakpoint_id = self.next_breakpoint_id.wrapping_add(1).max(1);
        self.breakpoints.push((id, breakpoint));
        id
    }

    /// Remove a breakpoint by id. Returns `true` if it existed.
    pub fn remove_breakpoint(&mut self, id: u64) -> bool {
        let before = self.breakpoints.len();
        self.breakpoints.retain(|(bp_id, _)| *bp_id != id);
        self.breakpoints.len() != before
    }

    /// Remove all breakpoints.
    pub fn clear_breakpoints(&mut self) {
        self.breakpoints.clear();
    }

    /// Number of registered breakpoints.
    pub fn breakpoint_count(&self) -> usize {
        self.breakpoints.len()
    }

    /// Iterate over `(id, &Breakpoint)` in registration order.
    pub fn breakpoints(&self) -> impl Iterator<Item = (u64, &Breakpoint)> {
        self.breakpoints
            .iter()
            .map(|(id, breakpoint)| (*id, breakpoint))
    }

    // -----------------------------------------------------------------
    // Tick execution
    // -----------------------------------------------------------------

    /// Run one VM tick (or resume a tick paused at a breakpoint) until the
    /// instruction budget, fuel, gene table or a breakpoint stops execution.
    ///
    /// Ticks are atomic with respect to instruction pointers: every tick end
    /// (including budget exhaustion, fuel starvation, `HALT` or breakpoint
    /// finish) clears `active_gene` to [`NO_GENE`] and resets `ip` to `0`, and
    /// each gene activation starts at instruction `0`. Registers, memory,
    /// flags, epigenome, fuel, fault counters and `last_fault` persist.
    ///
    /// At the start of a new tick the supplied [`CellActions`] buffer is
    /// cleared and bounded by `config.max_actions_per_tick`. If execution is
    /// paused by a breakpoint mid-tick, the buffer keeps intents emitted so
    /// far; resume with `run_tick` or `step_instruction` within that same
    /// tick (paused state is not a completed tick boundary).
    pub fn run_tick(
        &mut self,
        genome: &Genome,
        inputs: &SenseInputs,
        actions: &mut CellActions,
    ) -> TickReport {
        self.run_tick_inner(genome, inputs, actions, true)
    }

    /// Runs one VM tick without collecting per-gene activation/halt lists.
    ///
    /// Semantically identical to [`GeneVm::run_tick`] (same state, fuel,
    /// faults, actions and stop reason); only the diagnostic gene lists are
    /// omitted to avoid per-cell heap allocations in hot loops.
    pub fn run_tick_summary(
        &mut self,
        genome: &Genome,
        inputs: &SenseInputs,
        actions: &mut CellActions,
    ) -> TickSummary {
        let report = self.run_tick_inner(genome, inputs, actions, false);
        TickSummary {
            executed_instructions: report.executed_instructions,
            faults: report.faults,
        }
    }

    fn run_tick_inner(
        &mut self,
        genome: &Genome,
        inputs: &SenseInputs,
        actions: &mut CellActions,
        record_genes: bool,
    ) -> TickReport {
        let mut ctx = match self.context.take() {
            Some(ctx) => ctx,
            None => self.begin_context(genome, actions, record_genes),
        };
        loop {
            if !ctx.gene_loaded {
                if ctx.next_order_pos >= ctx.order.len() {
                    let reason = if ctx.saw_eligible {
                        StopReason::AllGenesDone
                    } else {
                        StopReason::NoActiveGenes
                    };
                    return self.finish_tick(ctx, reason, actions);
                }
                if ctx.budget_remaining == 0 {
                    return self.finish_tick(ctx, StopReason::BudgetExhausted, actions);
                }
                match self.try_activate_next(&mut ctx, genome, inputs) {
                    Activation::Activated { .. } => {}
                    Activation::Exhausted { reason } => {
                        return self.finish_tick(ctx, reason, actions);
                    }
                    Activation::OutOfFuel => {
                        return self.finish_tick(ctx, StopReason::OutOfFuel, actions);
                    }
                }
            }

            let gene_idx = self.state.active_gene;
            let gene = &genome.genes[gene_idx as usize];
            let gene_len = gene.instructions.len();
            let ip = self.state.ip as usize;
            if ip >= gene_len {
                ctx.gene_loaded = false;
                self.state.active_gene = NO_GENE;
                self.state.ip = 0;
                continue;
            }
            if ctx.budget_remaining == 0 {
                return self.finish_tick(ctx, StopReason::BudgetExhausted, actions);
            }
            let word = gene.instructions[ip].word();
            if self.breakpoint_hit(gene_idx, self.state.ip, word) {
                let mut report = ctx.report.clone();
                report.stop_reason = StopReason::Breakpoint;
                report.fuel_remaining = self.state.fuel;
                report.actions_emitted = actions.len() as u32;
                self.state.halted = false;
                self.context = Some(ctx);
                return report;
            }
            match self.execute_instruction(&mut ctx, gene_idx, genome, inputs, actions) {
                ExecOutcome::OutOfFuel => {
                    return self.finish_tick(ctx, StopReason::OutOfFuel, actions);
                }
                ExecOutcome::Executed(exec) => {
                    if exec.halted_gene {
                        if ctx.record_genes {
                            ctx.report.genes_halted.push(gene_idx);
                        }
                        ctx.gene_loaded = false;
                        self.state.active_gene = NO_GENE;
                        self.state.ip = 0;
                    } else if exec.gene_ended {
                        ctx.gene_loaded = false;
                        self.state.active_gene = NO_GENE;
                        self.state.ip = 0;
                    }
                }
            }
        }
    }

    /// Execute exactly one instruction (ignoring breakpoints).
    ///
    /// If no gene is currently loaded, the next eligible gene is activated
    /// (paying its expression cost) and its first instruction executed in the
    /// same step. When the tick finishes (budget, fuel, or all genes done),
    /// `tick_finished` is `true`, `stop_reason` is set, and the next call starts
    /// a new tick.
    pub fn step_instruction(
        &mut self,
        genome: &Genome,
        inputs: &SenseInputs,
        actions: &mut CellActions,
    ) -> StepOutcome {
        let mut ctx = match self.context.take() {
            Some(ctx) => ctx,
            None => self.begin_context(genome, actions, true),
        };
        let mut gene_activated: Option<u16> = None;
        let mut activation_cost = 0i32;

        loop {
            if ctx.gene_loaded {
                let gene_idx = self.state.active_gene;
                let gene_len = genome.genes[gene_idx as usize].instructions.len();
                if self.state.ip as usize >= gene_len {
                    ctx.gene_loaded = false;
                    self.state.active_gene = NO_GENE;
                    self.state.ip = 0;
                    continue;
                }
                if ctx.budget_remaining == 0 {
                    let tick = self.state.tick;
                    let report = self.finish_tick(ctx, StopReason::BudgetExhausted, actions);
                    return StepOutcome {
                        tick,
                        executed: false,
                        gene: NO_GENE,
                        ip: 0,
                        word: None,
                        opcode: None,
                        reg_write: None,
                        action: None,
                        fuel_delta: 0,
                        fault: false,
                        gene_activated,
                        tick_finished: true,
                        stop_reason: Some(report.stop_reason),
                    };
                }
                let ip = self.state.ip;
                let word = genome.genes[gene_idx as usize].instructions[ip as usize].word();
                let opcode = Instruction::from_word(word).opcode();
                match self.execute_instruction(&mut ctx, gene_idx, genome, inputs, actions) {
                    ExecOutcome::OutOfFuel => {
                        let tick = self.state.tick;
                        let report = self.finish_tick(ctx, StopReason::OutOfFuel, actions);
                        return StepOutcome {
                            tick,
                            executed: false,
                            gene: gene_idx,
                            ip,
                            word: Some(word),
                            opcode,
                            reg_write: None,
                            action: None,
                            fuel_delta: -activation_cost,
                            fault: false,
                            gene_activated,
                            tick_finished: true,
                            stop_reason: Some(report.stop_reason),
                        };
                    }
                    ExecOutcome::Executed(exec) => {
                        if exec.halted_gene {
                            if ctx.record_genes {
                                ctx.report.genes_halted.push(gene_idx);
                            }
                            ctx.gene_loaded = false;
                            self.state.active_gene = NO_GENE;
                            self.state.ip = 0;
                        } else if exec.gene_ended {
                            ctx.gene_loaded = false;
                            self.state.active_gene = NO_GENE;
                            self.state.ip = 0;
                        }
                        let tick = self.state.tick;
                        let mut tick_finished = false;
                        let mut stop_reason = None;
                        if ctx.budget_remaining == 0 {
                            let report =
                                self.finish_tick(ctx, StopReason::BudgetExhausted, actions);
                            tick_finished = true;
                            stop_reason = Some(report.stop_reason);
                        } else if !ctx.gene_loaded && ctx.next_order_pos >= ctx.order.len() {
                            let reason = if ctx.saw_eligible {
                                StopReason::AllGenesDone
                            } else {
                                StopReason::NoActiveGenes
                            };
                            let report = self.finish_tick(ctx, reason, actions);
                            tick_finished = true;
                            stop_reason = Some(report.stop_reason);
                        } else {
                            self.context = Some(ctx);
                        }
                        return StepOutcome {
                            tick,
                            executed: true,
                            gene: gene_idx,
                            ip,
                            word: Some(word),
                            opcode,
                            reg_write: exec.event.reg_write,
                            action: exec.action,
                            fuel_delta: -(activation_cost.saturating_add(-exec.event.fuel_delta)),
                            fault: exec.event.fault,
                            gene_activated,
                            tick_finished,
                            stop_reason,
                        };
                    }
                }
            }

            if ctx.next_order_pos >= ctx.order.len() {
                let tick = self.state.tick;
                let reason = if ctx.saw_eligible {
                    StopReason::AllGenesDone
                } else {
                    StopReason::NoActiveGenes
                };
                let report = self.finish_tick(ctx, reason, actions);
                return StepOutcome {
                    tick,
                    executed: false,
                    gene: NO_GENE,
                    ip: 0,
                    word: None,
                    opcode: None,
                    reg_write: None,
                    action: None,
                    fuel_delta: -activation_cost,
                    fault: false,
                    gene_activated,
                    tick_finished: true,
                    stop_reason: Some(report.stop_reason),
                };
            }
            if ctx.budget_remaining == 0 {
                let tick = self.state.tick;
                let report = self.finish_tick(ctx, StopReason::BudgetExhausted, actions);
                return StepOutcome {
                    tick,
                    executed: false,
                    gene: NO_GENE,
                    ip: 0,
                    word: None,
                    opcode: None,
                    reg_write: None,
                    action: None,
                    fuel_delta: -activation_cost,
                    fault: false,
                    gene_activated,
                    tick_finished: true,
                    stop_reason: Some(report.stop_reason),
                };
            }
            match self.try_activate_next(&mut ctx, genome, inputs) {
                Activation::Activated { gene } => {
                    gene_activated = Some(gene);
                    let activation = self
                        .config
                        .gene_activation_cost(&genome.genes[gene as usize]);
                    activation_cost = activation_cost.saturating_add(activation);
                    // Loop around and execute the first instruction of the gene.
                }
                Activation::Exhausted { reason } => {
                    let tick = self.state.tick;
                    let report = self.finish_tick(ctx, reason, actions);
                    return StepOutcome {
                        tick,
                        executed: false,
                        gene: NO_GENE,
                        ip: 0,
                        word: None,
                        opcode: None,
                        reg_write: None,
                        action: None,
                        fuel_delta: -activation_cost,
                        fault: false,
                        gene_activated,
                        tick_finished: true,
                        stop_reason: Some(report.stop_reason),
                    };
                }
                Activation::OutOfFuel => {
                    let tick = self.state.tick;
                    let report = self.finish_tick(ctx, StopReason::OutOfFuel, actions);
                    return StepOutcome {
                        tick,
                        executed: false,
                        gene: NO_GENE,
                        ip: 0,
                        word: None,
                        opcode: None,
                        reg_write: None,
                        action: None,
                        fuel_delta: -activation_cost,
                        fault: false,
                        gene_activated,
                        tick_finished: true,
                        stop_reason: Some(report.stop_reason),
                    };
                }
            }
        }
    }

    // -----------------------------------------------------------------
    // Internal helpers
    // -----------------------------------------------------------------

    fn begin_context(
        &mut self,
        genome: &Genome,
        actions: &mut CellActions,
        record_genes: bool,
    ) -> RunContext {
        // A new tick always starts from the gene table's beginning: any gene
        // interrupted at the previous tick boundary restarts at instruction 0.
        self.state.tick = self.state.tick.wrapping_add(1);
        self.state.halted = false;
        self.state.active_gene = NO_GENE;
        self.state.ip = 0;
        self.state.epigenome.prepare_for(genome.genes.len());
        actions.reset(self.config.max_actions_per_tick);
        let mut order = std::mem::take(&mut self.order_buf);
        order.clear();
        order.extend(0..genome.genes.len() as u16);
        // Higher priority first; stable tie-break by gene index ascending.
        order.sort_by(|&a, &b| {
            let priority_a = genome.genes[a as usize].priority;
            let priority_b = genome.genes[b as usize].priority;
            priority_b.cmp(&priority_a).then_with(|| a.cmp(&b))
        });
        let report = TickReport {
            tick: self.state.tick,
            stop_reason: StopReason::BudgetExhausted,
            executed_instructions: 0,
            expression_fuel_spent: 0,
            instruction_fuel_spent: 0,
            total_fuel_spent: 0,
            faults: 0,
            actions_emitted: 0,
            genes_activated: Vec::new(),
            genes_halted: Vec::new(),
            fuel_remaining: self.state.fuel,
        };
        RunContext {
            order,
            next_order_pos: 0,
            budget_remaining: self.config.instructions_per_tick,
            gene_loaded: false,
            saw_eligible: false,
            record_genes,
            report,
        }
    }

    fn gene_eligible(&self, genome: &Genome, inputs: &SenseInputs, gene_idx: u16) -> bool {
        if !self.state.epigenome.is_active(gene_idx) {
            return false;
        }
        let Some(gene) = genome.genes.get(gene_idx as usize) else {
            return false;
        };
        let epigenome = &self.state.epigenome;
        gene.promoter.is_satisfied(&inputs.channels, &|target| {
            epigenome.is_active(target as u16)
        })
    }

    fn try_activate_next(
        &mut self,
        ctx: &mut RunContext,
        genome: &Genome,
        inputs: &SenseInputs,
    ) -> Activation {
        while ctx.next_order_pos < ctx.order.len() {
            let gene_idx = ctx.order[ctx.next_order_pos];
            ctx.next_order_pos += 1;
            if !self.gene_eligible(genome, inputs, gene_idx) {
                continue;
            }
            ctx.saw_eligible = true;
            let gene = &genome.genes[gene_idx as usize];
            let cost = self.config.gene_activation_cost(gene);
            if self.state.fuel < cost {
                return Activation::OutOfFuel;
            }
            self.state.fuel -= cost;
            ctx.report.expression_fuel_spent =
                ctx.report.expression_fuel_spent.saturating_add(cost);
            self.state.active_gene = gene_idx;
            self.state.ip = 0;
            ctx.gene_loaded = true;
            if ctx.record_genes {
                ctx.report.genes_activated.push(gene_idx);
            }
            return Activation::Activated { gene: gene_idx };
        }
        let reason = if ctx.saw_eligible {
            StopReason::AllGenesDone
        } else {
            StopReason::NoActiveGenes
        };
        Activation::Exhausted { reason }
    }

    fn breakpoint_hit(&self, gene_idx: u16, ip: u32, word: u32) -> bool {
        self.breakpoints
            .iter()
            .any(|(_, bp)| bp.matches(&self.state, gene_idx, ip, word))
    }

    fn finish_tick(
        &mut self,
        ctx: RunContext,
        reason: StopReason,
        actions: &CellActions,
    ) -> TickReport {
        // Tick-atomic cleanup: no instruction pointer survives a tick end, so
        // a gene cut off by budget/fuel/HALT restarts from instruction 0 the
        // next time it is activated.
        self.order_buf = ctx.order;
        let mut report = ctx.report;
        report.stop_reason = reason;
        report.total_fuel_spent = report
            .expression_fuel_spent
            .saturating_add(report.instruction_fuel_spent);
        report.fuel_remaining = self.state.fuel;
        report.actions_emitted = actions.len() as u32;
        self.state.active_gene = NO_GENE;
        self.state.ip = 0;
        self.state.halted = true;
        self.context = None;
        report
    }

    fn execute_instruction(
        &mut self,
        ctx: &mut RunContext,
        gene_idx: u16,
        genome: &Genome,
        inputs: &SenseInputs,
        actions: &mut CellActions,
    ) -> ExecOutcome {
        let gene: &Gene = &genome.genes[gene_idx as usize];
        let gene_len = gene.instructions.len();
        let ip = self.state.ip as usize;
        let word = gene.instructions[ip].word();
        let insn = Instruction::from_word(word);
        let opcode = insn.opcode();
        let cost = self.config.instruction_cost(opcode);
        if self.state.fuel < cost {
            return ExecOutcome::OutOfFuel;
        }
        self.state.fuel -= cost;
        ctx.report.instruction_fuel_spent = ctx.report.instruction_fuel_spent.saturating_add(cost);
        ctx.report.executed_instructions = ctx.report.executed_instructions.saturating_add(1);
        ctx.budget_remaining = ctx.budget_remaining.saturating_sub(1);

        let rd = insn.rd();
        let ra = insn.ra();
        let rb = insn.rb();
        let imm14 = insn.imm14();
        let imm_raw = insn.imm14_raw();

        let mut reg_write: Option<(u8, i32)> = None;
        let mut action: Option<ActionIntent> = None;
        let mut fault_kind: Option<FaultKind> = None;
        let mut halted_gene = false;
        let mut next_ip = ip as u32 + 1;

        match opcode {
            None => {
                // Unknown opcode: safe faulting NOP (cost already charged).
                fault_kind = Some(FaultKind::UnknownOpcode);
            }
            Some(op) => match op {
                Opcode::Add => {
                    let value = self.state.registers[ra as usize]
                        .saturating_add(self.state.registers[rb as usize]);
                    write_reg(&mut self.state, rd, value, &mut reg_write);
                }
                Opcode::Sub => {
                    let value = self.state.registers[ra as usize]
                        .saturating_sub(self.state.registers[rb as usize]);
                    write_reg(&mut self.state, rd, value, &mut reg_write);
                }
                Opcode::Mul => {
                    let value = q_mul(
                        self.state.registers[ra as usize],
                        self.state.registers[rb as usize],
                    );
                    write_reg(&mut self.state, rd, value, &mut reg_write);
                }
                Opcode::Div => {
                    let lhs = self.state.registers[ra as usize];
                    let rhs = self.state.registers[rb as usize];
                    if rhs == 0 {
                        fault_kind = Some(FaultKind::DivisionByZero);
                        write_reg(&mut self.state, rd, 0, &mut reg_write);
                    } else {
                        let value = q_div(lhs, rhs);
                        write_reg(&mut self.state, rd, value, &mut reg_write);
                    }
                }
                Opcode::Min => {
                    let value =
                        self.state.registers[ra as usize].min(self.state.registers[rb as usize]);
                    write_reg(&mut self.state, rd, value, &mut reg_write);
                }
                Opcode::Max => {
                    let value =
                        self.state.registers[ra as usize].max(self.state.registers[rb as usize]);
                    write_reg(&mut self.state, rd, value, &mut reg_write);
                }
                Opcode::Cmp => {
                    self.state.flags = CmpFlags::from_cmp(
                        self.state.registers[ra as usize],
                        self.state.registers[rb as usize],
                    );
                }
                Opcode::And => {
                    let value =
                        self.state.registers[ra as usize] & self.state.registers[rb as usize];
                    write_reg(&mut self.state, rd, value, &mut reg_write);
                }
                Opcode::Or => {
                    let value =
                        self.state.registers[ra as usize] | self.state.registers[rb as usize];
                    write_reg(&mut self.state, rd, value, &mut reg_write);
                }
                Opcode::Not => {
                    let value = !self.state.registers[ra as usize];
                    write_reg(&mut self.state, rd, value, &mut reg_write);
                }
                Opcode::Jmp | Opcode::Jeq | Opcode::Jne | Opcode::Jlt | Opcode::Jge => {
                    let take = match op {
                        Opcode::Jmp => true,
                        Opcode::Jeq => self.state.flags.eq,
                        Opcode::Jne => self.state.flags.ne(),
                        Opcode::Jlt => self.state.flags.lt,
                        Opcode::Jge => self.state.flags.ge(),
                        _ => false,
                    };
                    if take {
                        match insn.jump_target(ip, gene_len) {
                            Some(target) => next_ip = target as u32,
                            None => {
                                // Invalid target: fault, do not jump, and fall
                                // through to ip + 1. Not-taken conditional
                                // jumps do not validate their target.
                                fault_kind = Some(FaultKind::InvalidJump);
                            }
                        }
                    }
                }
                Opcode::Skip => {
                    next_ip = (ip as u32).saturating_add(2).min(gene_len as u32);
                }
                Opcode::Halt => {
                    halted_gene = true;
                }
                Opcode::Load => match rb {
                    0 => {
                        let base = self.state.registers[ra as usize] >> 16;
                        let raw_addr = base.saturating_add(imm14 as i32);
                        if let Some(addr) = memory_address(raw_addr) {
                            let value = self.state.memory_word(addr);
                            write_reg(&mut self.state, rd, value as i32, &mut reg_write);
                        } else {
                            // Out-of-bounds memory fault: do not write `rd`.
                            fault_kind = Some(FaultKind::InvalidAddress);
                        }
                    }
                    1 => {
                        let index = imm_raw as usize;
                        if index < genome.constants.len() {
                            let value = genome.constants[index];
                            write_reg(&mut self.state, rd, value, &mut reg_write);
                        } else {
                            // Out-of-bounds pool index fault: do not write `rd`.
                            fault_kind = Some(FaultKind::InvalidAddress);
                        }
                    }
                    2 => {
                        let value = (imm14 as i32) << 16;
                        write_reg(&mut self.state, rd, value, &mut reg_write);
                    }
                    _ => fault_kind = Some(FaultKind::InvalidOperand),
                },
                Opcode::Store => {
                    if rb != 0 {
                        fault_kind = Some(FaultKind::InvalidOperand);
                    } else {
                        let base = self.state.registers[ra as usize] >> 16;
                        let raw_addr = base.saturating_add(imm14 as i32);
                        if let Some(addr) = memory_address(raw_addr) {
                            let value = self.state.registers[rd as usize] as u32;
                            self.state.set_memory_word(addr, value);
                        } else {
                            // Out-of-bounds store fault: memory is unchanged.
                            fault_kind = Some(FaultKind::InvalidAddress);
                        }
                    }
                }
                Opcode::Inc => {
                    let value = self.state.registers[ra as usize].saturating_add(Q16_ONE);
                    write_reg(&mut self.state, rd, value, &mut reg_write);
                }
                Opcode::Dec => {
                    let value = self.state.registers[ra as usize].saturating_sub(Q16_ONE);
                    write_reg(&mut self.state, rd, value, &mut reg_write);
                }
                Opcode::Sense => {
                    let value = inputs.channels[ra as usize];
                    write_reg(&mut self.state, rd, value, &mut reg_write);
                }
                Opcode::Gradient => {
                    let value = inputs.gradients[ra as usize];
                    write_reg(&mut self.state, rd, value, &mut reg_write);
                }
                Opcode::Scan => {
                    let value = inputs.scan[ra as usize];
                    write_reg(&mut self.state, rd, value, &mut reg_write);
                }
                Opcode::Move => {
                    let intent = ActionIntent::Move {
                        heading: self.state.registers[ra as usize],
                        distance: self.state.registers[rb as usize],
                    };
                    push_action(actions, intent, &mut action);
                }
                Opcode::Rotate => {
                    let intent = ActionIntent::Rotate {
                        delta: self.state.registers[ra as usize],
                    };
                    push_action(actions, intent, &mut action);
                }
                Opcode::Thrust => {
                    let intent = ActionIntent::Thrust {
                        force: self.state.registers[ra as usize],
                    };
                    push_action(actions, intent, &mut action);
                }
                Opcode::Absorb => {
                    let intent = ActionIntent::Absorb {
                        channel: ra,
                        amount: self.state.registers[rb as usize],
                    };
                    push_action(actions, intent, &mut action);
                }
                Opcode::Synthesize => {
                    let intent = ActionIntent::Synthesize {
                        product: ra,
                        amount: self.state.registers[rb as usize],
                    };
                    push_action(actions, intent, &mut action);
                }
                Opcode::Convert => {
                    let intent = ActionIntent::Convert {
                        from: ra,
                        to: rb,
                        amount: self.state.registers[rd as usize],
                    };
                    push_action(actions, intent, &mut action);
                }
                Opcode::Emit => {
                    let intent = ActionIntent::Emit {
                        channel: ra,
                        strength: self.state.registers[rb as usize],
                    };
                    push_action(actions, intent, &mut action);
                }
                Opcode::Receive => {
                    let value = inputs.received_signals[ra as usize];
                    write_reg(&mut self.state, rd, value, &mut reg_write);
                    let intent = ActionIntent::Receive { slot: ra };
                    push_action(actions, intent, &mut action);
                }
                Opcode::Attach => {
                    let intent = ActionIntent::Attach {
                        target: self.state.registers[ra as usize],
                    };
                    push_action(actions, intent, &mut action);
                }
                Opcode::Detach => {
                    let intent = ActionIntent::Detach {
                        target: self.state.registers[ra as usize],
                    };
                    push_action(actions, intent, &mut action);
                }
                Opcode::Transfer => {
                    let intent = ActionIntent::Transfer {
                        substance: rb,
                        amount: self.state.registers[rd as usize],
                        target: self.state.registers[ra as usize],
                    };
                    push_action(actions, intent, &mut action);
                }
                Opcode::Replicate => {
                    push_action(actions, ActionIntent::Replicate, &mut action);
                }
                Opcode::Divide => {
                    push_action(actions, ActionIntent::Divide, &mut action);
                }
                Opcode::Express => {
                    let target = imm_raw as usize;
                    if target < genome.genes.len() && self.state.epigenome.set_active(target, true)
                    {
                        let intent = ActionIntent::Express {
                            gene: target as u16,
                        };
                        push_action(actions, intent, &mut action);
                    } else {
                        fault_kind = Some(FaultKind::InvalidOperand);
                    }
                }
                Opcode::Silence => {
                    let target = imm_raw as usize;
                    if target < genome.genes.len() && self.state.epigenome.set_active(target, false)
                    {
                        let intent = ActionIntent::Silence {
                            gene: target as u16,
                        };
                        push_action(actions, intent, &mut action);
                    } else {
                        fault_kind = Some(FaultKind::InvalidOperand);
                    }
                }
                Opcode::Repair => {
                    let intent = ActionIntent::Repair {
                        amount: self.state.registers[ra as usize],
                    };
                    push_action(actions, intent, &mut action);
                }
                Opcode::Reinforce => {
                    let intent = ActionIntent::Reinforce {
                        amount: self.state.registers[ra as usize],
                    };
                    push_action(actions, intent, &mut action);
                }
                Opcode::Digest => {
                    let intent = ActionIntent::Digest {
                        target: self.state.registers[ra as usize],
                        amount: self.state.registers[rb as usize],
                    };
                    push_action(actions, intent, &mut action);
                }
                Opcode::Puncture => {
                    let intent = ActionIntent::Puncture {
                        target: self.state.registers[ra as usize],
                    };
                    push_action(actions, intent, &mut action);
                }
                Opcode::Exchange => {
                    let intent = ActionIntent::Exchange {
                        partner: self.state.registers[ra as usize],
                    };
                    push_action(actions, intent, &mut action);
                }
                Opcode::Integrate => {
                    let intent = ActionIntent::Integrate { locus: imm_raw };
                    push_action(actions, intent, &mut action);
                }
            },
        }

        if let Some(kind) = fault_kind {
            self.state.faults = self.state.faults.saturating_add(1);
            self.state.last_fault = Some(kind);
            ctx.report.faults = ctx.report.faults.saturating_add(1);
        }

        let gene_ended = !halted_gene && (next_ip as usize) >= gene_len;
        self.state.ip = if halted_gene { 0 } else { next_ip };

        let event = TraceEvent {
            tick: self.state.tick,
            gene: gene_idx,
            ip: ip as u32,
            word,
            opcode,
            reg_write,
            fuel_delta: -cost,
            action,
            fault: fault_kind.is_some(),
            fault_kind,
        };
        if self.trace.capacity() == 0 {
            self.trace.record_dropped();
        } else {
            self.trace.push(event.clone());
        }
        ExecOutcome::Executed(Executed {
            event,
            halted_gene,
            gene_ended,
            action,
        })
    }
}

fn write_reg(state: &mut VmState, reg: u8, value: i32, reg_write: &mut Option<(u8, i32)>) {
    let index = (reg as usize) & 0xF;
    state.registers[index] = value;
    *reg_write = Some((index as u8, value));
}

fn push_action(
    actions: &mut CellActions,
    intent: ActionIntent,
    recorded: &mut Option<ActionIntent>,
) {
    let _ = actions.push(intent);
    *recorded = Some(intent);
}

/// Valid memory word address (`0..16`), or `None` when out of bounds.
fn memory_address(address: i32) -> Option<usize> {
    let word_count = vitagene_genome::MEMORY_BYTES / 4;
    if address < 0 || (address as usize) >= word_count {
        None
    } else {
        Some(address as usize)
    }
}

/// Saturating Q16.16 multiply using canonical core [`Fx`] semantics
/// (round to nearest, ties away from zero, then clamp to `i32`).
fn q_mul(a: i32, b: i32) -> i32 {
    Fx::from_raw(a).saturating_mul(Fx::from_raw(b)).raw()
}

/// Saturating Q16.16 divide (`(a << 16) / b`, truncated toward zero, then
/// clamped to `i32`). Caller checks `b != 0`.
fn q_div(a: i32, b: i32) -> i32 {
    Fx::from_raw(a).saturating_div(Fx::from_raw(b)).raw()
}

#[cfg(test)]
mod summary_tests {
    use super::*;
    use vitagene_genome::{Channel, assemble};

    #[test]
    fn scalar_summary_matches_full_tick_report() {
        let genome =
            assemble(include_str!("../../../genomes/reference/g0_phototroph.asm")).unwrap();
        for trace_capacity in [0usize, 64] {
            let config = VmConfig {
                trace_capacity,
                ..VmConfig::default()
            };
            let mut full_vm = GeneVm::with_fuel(config.clone(), 200_000);
            let mut summary_vm = GeneVm::with_fuel(config, 200_000);
            let mut inputs = SenseInputs::new();
            inputs.set_channel(Channel::Light, 65_536);
            inputs.set_channel(Channel::Nutrients, 24 * 65_536);
            inputs.set_channel(Channel::Energy, 512 * 256);
            for tick in 0..12 {
                let mut full_actions = CellActions::new();
                let mut summary_actions = CellActions::new();
                let full = full_vm.run_tick(&genome, &inputs, &mut full_actions);
                let summary = summary_vm.run_tick_summary(&genome, &inputs, &mut summary_actions);
                assert_eq!(full_vm.state, summary_vm.state, "state tick {tick}");
                assert_eq!(
                    full_actions.as_slice(),
                    summary_actions.as_slice(),
                    "actions tick {tick}"
                );
                assert_eq!(full.executed_instructions, summary.executed_instructions);
                assert_eq!(full.faults, summary.faults);
                assert_eq!(
                    full_vm.trace.len(),
                    summary_vm.trace.len(),
                    "trace length tick {tick}"
                );
                assert_eq!(full_vm.trace.dropped(), summary_vm.trace.dropped());
            }
        }
    }
}

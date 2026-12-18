//! Isolated VM-only Genome Lab sandbox.
//!
//! The sandbox owns a private [`GeneVm`], an immutable genome, caller-supplied
//! [`SenseInputs`] and a bounded action buffer. It has no handle to a world,
//! scheduler, RNG, queue, persistence layer or UI: executing a draft here
//! cannot affect live state, `state_hash`, RNG streams or interventions.
//!
//! Stepping is per instruction through [`GeneVm::step_instruction`]. A sandbox
//! session stops deterministically on a VM tick boundary (HALT/all genes done,
//! tick budget, fuel exhaustion, no active genes), on a configured cumulative
//! fault limit, or when the sandbox step budget is reached. Resetting starts a
//! fresh VM with the configured initial fuel.
//!
//! Values that a VM-only sandbox cannot know (live world state, live sensors,
//! action resolution) are exposed as [`Unavailable`] markers instead of being
//! fabricated.

use vitagene_genevm::{
    CellActions, DEFAULT_INSTRUCTIONS_PER_TICK, GeneVm, SenseInputs, StepOutcome, StopReason,
    TraceBuffer, TraceEvent, VmConfig, VmState,
};
use vitagene_genome::{
    Genome, GenomeError, MEMORY_BYTES, Q16_ONE, REGISTER_COUNT, assemble as genome_assemble,
};

use crate::assemble::genome_digest_v1;
use crate::draft::DraftSource;
use crate::error::LabError;
use crate::unavailable::Unavailable;

/// Raw Q16.16 units per energy unit `E` (`1E = 65536 raw`).
pub const RAW_PER_ENERGY: i32 = Q16_ONE;

/// Default sandbox starting fuel in energy units `E`.
pub const DEFAULT_SANDBOX_FUEL_E: i32 = 4;

/// Default sandbox starting fuel in raw Q16.16 units (`4E`).
pub const DEFAULT_SANDBOX_FUEL_RAW: i32 = DEFAULT_SANDBOX_FUEL_E * RAW_PER_ENERGY;

/// Default number of VM ticks a sandbox step budget is sized for.
pub const DEFAULT_SANDBOX_TICKS: u32 = 32;

/// Default maximum number of `step_instruction` calls per sandbox run.
pub const DEFAULT_SANDBOX_MAX_STEPS: u32 = DEFAULT_SANDBOX_TICKS * DEFAULT_INSTRUCTIONS_PER_TICK;

/// Configuration of an isolated VM-only sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxConfig {
    /// VM configuration (instruction budget, costs, action bound, trace
    /// capacity).
    pub vm_config: VmConfig,
    /// Initial fuel in raw Q16.16 units (`>= 0`).
    pub initial_fuel_raw: i32,
    /// Maximum number of `step_instruction` calls in one run (`>= 1`).
    pub max_steps: u32,
    /// Optional cumulative fault limit; when reached, the sandbox stops with
    /// [`SandboxStopReason::FaultLimitReached`].
    pub fault_limit: Option<u32>,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            vm_config: VmConfig::default(),
            initial_fuel_raw: DEFAULT_SANDBOX_FUEL_RAW,
            max_steps: DEFAULT_SANDBOX_MAX_STEPS,
            fault_limit: None,
        }
    }
}

impl SandboxConfig {
    /// Validate configuration bounds.
    pub fn validate(&self) -> Result<(), SandboxError> {
        if self.initial_fuel_raw < 0 {
            return Err(SandboxError::NegativeFuel(self.initial_fuel_raw));
        }
        if self.max_steps == 0 {
            return Err(SandboxError::ZeroStepLimit);
        }
        if matches!(self.fault_limit, Some(0)) {
            return Err(SandboxError::ZeroFaultLimit);
        }
        Ok(())
    }
}

/// Typed sandbox errors.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SandboxError {
    /// Genome value failed structural validation/encoding.
    #[error("invalid genome: {0}")]
    Genome(#[from] GenomeError),
    /// Source failed official assembly/compile.
    #[error("sandbox source failed to compile: {0}")]
    Source(#[from] LabError),
    /// Genome bytes decoded but were not canonical VGEN v1 bytes.
    #[error("sandbox genome bytes are not in canonical form")]
    NonCanonicalGenome,
    /// Initial fuel is negative.
    #[error("sandbox initial fuel must be non-negative: {0}")]
    NegativeFuel(i32),
    /// Step limit is zero.
    #[error("sandbox max_steps must be greater than zero")]
    ZeroStepLimit,
    /// Fault limit was explicitly set to zero.
    #[error("sandbox fault_limit must be greater than zero")]
    ZeroFaultLimit,
    /// The sandbox already stopped and must be reset before stepping again.
    #[error("sandbox already stopped: {0}")]
    Stopped(SandboxStopReason),
}

/// Deterministic reason a sandbox run stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SandboxStopReason {
    /// The VM tick finished and all eligible genes completed (`HALT` or end
    /// of gene body).
    Halted,
    /// The per-tick instruction budget was exhausted.
    BudgetExhausted,
    /// Fuel was insufficient for the next gene activation or instruction.
    OutOfFuel,
    /// No gene passed its promoter/epigenome checks in the tick.
    NoActiveGenes,
    /// Cumulative faults reached the configured `fault_limit`.
    FaultLimitReached,
    /// The sandbox step budget was reached.
    StepLimitReached,
    /// A VM breakpoint stopped execution (not produced by the current
    /// sandbox runner, which uses `step_instruction` and ignores breakpoints).
    Breakpoint,
}

impl SandboxStopReason {
    /// Stable human-readable name.
    pub const fn name(self) -> &'static str {
        match self {
            SandboxStopReason::Halted => "Halted",
            SandboxStopReason::BudgetExhausted => "BudgetExhausted",
            SandboxStopReason::OutOfFuel => "OutOfFuel",
            SandboxStopReason::NoActiveGenes => "NoActiveGenes",
            SandboxStopReason::FaultLimitReached => "FaultLimitReached",
            SandboxStopReason::StepLimitReached => "StepLimitReached",
            SandboxStopReason::Breakpoint => "Breakpoint",
        }
    }
}

impl std::fmt::Display for SandboxStopReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Honest markers for data a VM-only sandbox cannot provide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SandboxUnavailable {
    /// No live world state or `state_hash` exists in the sandbox.
    pub world_state: Unavailable,
    /// Action intents are recorded but never resolved into world effects.
    pub action_resolution: Unavailable,
    /// Inputs are caller-supplied values, not live cell perception.
    pub live_sensors: Unavailable,
}

impl Default for SandboxUnavailable {
    fn default() -> Self {
        Self {
            world_state: Unavailable::new("VM-only sandbox has no live world state or state_hash"),
            action_resolution: Unavailable::new(
                "VM-only sandbox records action intents without resolving them",
            ),
            live_sensors: Unavailable::new(
                "VM-only sandbox uses caller-supplied SenseInputs, not live perception",
            ),
        }
    }
}

/// Result of one sandbox instruction step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxStep {
    /// Underlying `GeneVm::step_instruction` outcome.
    pub outcome: StepOutcome,
    /// Set when this step stopped the sandbox run.
    pub stop_reason: Option<SandboxStopReason>,
    /// Number of `step_instruction` calls made in this run, including this one.
    pub steps_taken: u32,
    /// Total action intents logged in this run.
    pub total_actions: u32,
}

impl SandboxStep {
    /// True when this step stopped the sandbox.
    pub fn is_stopped(&self) -> bool {
        self.stop_reason.is_some()
    }

    /// Action intent emitted by this step, if any.
    pub fn action(&self) -> Option<vitagene_genevm::ActionIntent> {
        self.outcome.action
    }
}

/// Complete deterministic snapshot of sandbox-visible state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxSnapshot {
    /// Domain-separated digest of the immutable sandbox genome.
    pub digest: [u8; 32],
    /// Steps executed in the current run.
    pub steps_taken: u32,
    /// Configured maximum steps per run.
    pub max_steps: u32,
    /// Stop reason once the run has stopped.
    pub stop_reason: Option<SandboxStopReason>,
    /// Full architecture-visible VM state.
    pub state: VmState,
    /// Register file (Q16.16 raw values).
    pub registers: [i32; REGISTER_COUNT],
    /// 64 bytes of internal memory.
    pub memory: [u8; MEMORY_BYTES],
    /// Comparison flags from the last `CMP`.
    pub flags: vitagene_genevm::CmpFlags,
    /// Remaining fuel in raw Q16.16 units.
    pub fuel_raw: i32,
    /// Stored trace events oldest to newest.
    pub trace: Vec<TraceEvent>,
    /// Number of trace events dropped by the bounded ring buffer.
    pub trace_dropped: u64,
    /// Trace ring buffer capacity.
    pub trace_capacity: usize,
    /// All action intents emitted during the run, in emission order.
    pub actions: Vec<vitagene_genevm::ActionIntent>,
    /// Intents currently buffered for the active/current tick.
    pub pending_actions: Vec<vitagene_genevm::ActionIntent>,
    /// Honest markers for world/action-resolution/live-sensor data.
    pub unavailable: SandboxUnavailable,
}

/// Isolated VM-only sandbox runner.
#[derive(Debug, Clone)]
pub struct Sandbox {
    genome: Genome,
    bytes: Vec<u8>,
    digest: [u8; 32],
    config: SandboxConfig,
    vm: GeneVm,
    inputs: SenseInputs,
    pending_actions: CellActions,
    action_log: Vec<vitagene_genevm::ActionIntent>,
    steps_taken: u32,
    stop_reason: Option<SandboxStopReason>,
}

impl Sandbox {
    /// Create a sandbox from a genome value.
    pub fn new(genome: Genome, config: SandboxConfig) -> Result<Self, SandboxError> {
        config.validate()?;
        genome.validate()?;
        let bytes = genome.encode()?;
        let digest = genome_digest_v1(&bytes);
        Ok(Self::with_parts(genome, bytes, digest, config))
    }

    /// Create a sandbox by assembling source text through the official
    /// assembler.
    pub fn from_assembly(source: &str, config: SandboxConfig) -> Result<Self, SandboxError> {
        let genome = genome_assemble(source).map_err(LabError::Assembly)?;
        Self::new(genome, config)
    }

    /// Create a sandbox from canonical VGEN v1 bytes.
    pub fn from_bytes(bytes: &[u8], config: SandboxConfig) -> Result<Self, SandboxError> {
        let genome = Genome::decode(bytes)?;
        let canonical = genome.encode()?;
        if canonical.as_slice() != bytes {
            return Err(SandboxError::NonCanonicalGenome);
        }
        let digest = genome_digest_v1(&canonical);
        config.validate()?;
        Ok(Self::with_parts(genome, canonical, digest, config))
    }

    /// Create a sandbox from any draft source variant.
    pub fn from_source(source: &DraftSource, config: SandboxConfig) -> Result<Self, SandboxError> {
        let assembled = crate::draft::compile_draft_source(source)?;
        config.validate()?;
        Ok(Self::with_parts(
            assembled.genome,
            assembled.bytes,
            assembled.digest,
            config,
        ))
    }

    fn with_parts(genome: Genome, bytes: Vec<u8>, digest: [u8; 32], config: SandboxConfig) -> Self {
        let vm = GeneVm::with_fuel(config.vm_config.clone(), config.initial_fuel_raw);
        Self {
            genome,
            bytes,
            digest,
            config,
            vm,
            inputs: SenseInputs::default(),
            pending_actions: CellActions::new(),
            action_log: Vec::new(),
            steps_taken: 0,
            stop_reason: None,
        }
    }

    /// Sandbox configuration.
    pub const fn config(&self) -> &SandboxConfig {
        &self.config
    }

    /// Immutable genome executed by the sandbox.
    pub const fn genome(&self) -> &Genome {
        &self.genome
    }

    /// Canonical VGEN v1 bytes of the sandbox genome.
    pub fn canonical_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Domain-separated v1 digest of the sandbox genome.
    pub const fn digest(&self) -> [u8; 32] {
        self.digest
    }

    /// Current sensory inputs used by the VM.
    pub const fn inputs(&self) -> &SenseInputs {
        &self.inputs
    }

    /// Replace the caller-supplied sensory inputs for subsequent steps.
    pub fn set_inputs(&mut self, inputs: SenseInputs) {
        self.inputs = inputs;
    }

    /// Borrow the architecture-visible VM state.
    pub const fn state(&self) -> &VmState {
        &self.vm.state
    }

    /// Borrow the bounded trace buffer.
    pub const fn trace(&self) -> &TraceBuffer {
        &self.vm.trace
    }

    /// Action intents emitted during the run so far.
    pub fn actions(&self) -> &[vitagene_genevm::ActionIntent] {
        &self.action_log
    }

    /// Number of steps executed in the current run.
    pub const fn steps_taken(&self) -> u32 {
        self.steps_taken
    }

    /// Stop reason once the run has stopped.
    pub const fn stop_reason(&self) -> Option<SandboxStopReason> {
        self.stop_reason
    }

    /// True when the run has stopped.
    pub const fn is_stopped(&self) -> bool {
        self.stop_reason.is_some()
    }

    /// Reset VM state, trace, actions, step counter and stop reason while
    /// keeping the immutable genome, configuration and current inputs.
    pub fn reset(&mut self) {
        self.vm = GeneVm::with_fuel(self.config.vm_config.clone(), self.config.initial_fuel_raw);
        self.pending_actions = CellActions::new();
        self.action_log.clear();
        self.steps_taken = 0;
        self.stop_reason = None;
    }

    /// Produce a deterministic snapshot of all sandbox-visible state.
    pub fn snapshot(&self) -> SandboxSnapshot {
        SandboxSnapshot {
            digest: self.digest,
            steps_taken: self.steps_taken,
            max_steps: self.config.max_steps,
            stop_reason: self.stop_reason,
            state: self.vm.state.clone(),
            registers: self.vm.state.registers,
            memory: self.vm.state.memory,
            flags: self.vm.state.flags,
            fuel_raw: self.vm.state.fuel,
            trace: self.vm.trace.to_vec(),
            trace_dropped: self.vm.trace.dropped(),
            trace_capacity: self.vm.trace.capacity(),
            actions: self.action_log.clone(),
            pending_actions: self.pending_actions.as_slice().to_vec(),
            unavailable: SandboxUnavailable::default(),
        }
    }

    /// Execute exactly one instruction in the isolated sandbox.
    ///
    /// Returns [`SandboxError::Stopped`] once the run has stopped. Stopping
    /// precedence is: configured fault limit, VM tick-stop reason, then
    /// sandbox step limit.
    pub fn step_instruction(&mut self) -> Result<SandboxStep, SandboxError> {
        if let Some(reason) = self.stop_reason {
            return Err(SandboxError::Stopped(reason));
        }
        let outcome =
            self.vm
                .step_instruction(&self.genome, &self.inputs, &mut self.pending_actions);
        self.steps_taken = self.steps_taken.saturating_add(1);
        if let Some(action) = outcome.action {
            self.action_log.push(action);
        }
        let stop_reason = self.determine_stop(&outcome);
        self.stop_reason = stop_reason;
        Ok(SandboxStep {
            outcome,
            stop_reason,
            steps_taken: self.steps_taken,
            total_actions: self.action_log.len() as u32,
        })
    }

    /// Alias for [`Sandbox::step_instruction`].
    pub fn step(&mut self) -> Result<SandboxStep, SandboxError> {
        self.step_instruction()
    }

    fn determine_stop(&self, outcome: &StepOutcome) -> Option<SandboxStopReason> {
        if let Some(limit) = self.config.fault_limit
            && self.vm.state.faults >= limit
        {
            return Some(SandboxStopReason::FaultLimitReached);
        }
        if outcome.tick_finished
            && let Some(reason) = outcome.stop_reason
        {
            return Some(map_stop_reason(reason));
        }
        if self.steps_taken >= self.config.max_steps {
            return Some(SandboxStopReason::StepLimitReached);
        }
        None
    }
}

fn map_stop_reason(reason: StopReason) -> SandboxStopReason {
    match reason {
        StopReason::BudgetExhausted => SandboxStopReason::BudgetExhausted,
        StopReason::OutOfFuel => SandboxStopReason::OutOfFuel,
        StopReason::AllGenesDone => SandboxStopReason::Halted,
        StopReason::NoActiveGenes => SandboxStopReason::NoActiveGenes,
        StopReason::Breakpoint => SandboxStopReason::Breakpoint,
    }
}

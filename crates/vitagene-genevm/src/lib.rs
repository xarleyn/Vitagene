//! Vitagene genevm subsystem: safe deterministic GeneVM.
//!
//! The VM executes immutable genomes from `vitagene-genome` against sensory
//! inputs and emits typed action intents into [`CellActions`]. It never mutates
//! the world, never uses floating point or `unsafe`, and is bounded by a
//! per-tick instruction budget and Q16.16 fuel metering.
//!
//! * [`VmConfig`]: budget (32 instructions/tick default), fuel cost table in
//!   the `u` scale (`1u = 256 raw`), activation cost and trace capacity.
//! * [`VmState`]: 16 Q16.16 registers, 64 bytes memory, ip, active gene,
//!   flags, fuel, faults, typed `last_fault`, halted status, [`Epigenome`]
//!   mask and tick counter.
//! * [`SenseInputs`]: channel values, gradients, scan results, received signals.
//! * [`ActionIntent`] / [`CellActions`]: bounded buffer of deterministic intents.
//! * [`GeneVm`]: tick execution (`run_tick`), single-stepping
//!   (`step_instruction`), breakpoints (`Breakpoint`, `BreakCondition`),
//!   and bounded tracing (`TraceBuffer`, `TraceEvent`).
//! * [`conformance`]: deterministic ISA v1 conformance harness with
//!   hard-coded normative fixtures and an explicit `SpecGap` status.
//!
//! # Execution model
//!
//! At the start of a tick, all genes are ordered by priority descending, then
//! gene index ascending. Genes whose epigenome mask bit is set and whose
//! promoter conditions hold (evaluated against [`SenseInputs::channels`] and
//! the current epigenome mask) are activated in that order, paying
//! `gene_activation_base_cost + gene.expression_cost`. Each activated gene
//! starts at instruction `0` and runs until `HALT`, gene end, per-tick budget
//! exhaustion, fuel starvation or a breakpoint. Registers, memory, flags,
//! epigenome and fuel persist across ticks; instruction pointers do not.
//! `EXPRESS`/`SILENCE` update the epigenome mask immediately (affecting later
//! genes in the same tick and later ticks).
//!
//! # Safety and determinism
//!
//! * Faults are counted in `faults`, recorded in typed `last_fault` and on
//!   trace events, and are non-fatal; execution continues.
//! * Unknown opcodes become faulting `NOP`s (fuel charged at `fault_cost`).
//! * Out-of-bounds memory addresses fault without modifying registers or
//!   memory; out-of-range constant pool indices fault without writing `rd`.
//! * Out-of-range jump targets fault and fall through to the next instruction
//!   (not-taken conditional jumps do not validate targets).
//! * Division by zero writes `0` and raises a fault.
//! * Fuel is checked before every activation/instruction; execution stops
//!   before fuel could go negative.
//! * Arithmetic is Q16.16 with saturating/clamped operations; `MUL` rounds to
//!   nearest with ties away from zero (same as core `Fx`), `DIV` truncates
//!   toward zero. No `f32`/`f64`.
#![forbid(unsafe_code)]

pub mod config;
pub mod conformance;
pub mod inputs;
pub mod state;
pub mod trace;
pub mod vm;

pub use config::{
    DEFAULT_INSTRUCTIONS_PER_TICK, DEFAULT_MAX_ACTIONS_PER_TICK, DEFAULT_TRACE_CAPACITY, U_RAW,
    VmConfig, default_opcode_cost_u,
};
pub use conformance::{
    ConformanceCase, ConformanceReport, ConformanceRow, ConformanceStatus, ConformanceSummary,
    conformance_cases, run_case, run_conformance,
};
pub use inputs::{ActionIntent, CellActions, SenseInputs};
pub use state::{CmpFlags, Epigenome, EpigenomeInheritanceMode, FaultKind, NO_GENE, VmState};
pub use trace::{TraceBuffer, TraceEvent};
pub use vm::{
    BreakCondition, Breakpoint, GeneVm, StepOutcome, StopReason, TickReport, TickSummary,
};

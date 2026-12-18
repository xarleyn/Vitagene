//! Tick-boundary debugger capture for the v1 trace and breakpoint surface.
//!
//! Capture is opt-in per cell. `Simulation::step` only switches from
//! `GeneVm::run_tick` to single-instruction stepping for cells requested by
//! the host's [`TickCapturePlan`] (trace subscriptions and active breakpoints).
//! The captured records are exposed only after `Simulation::step` returns
//! `Ok(())`; the host commits them to subscription rings / evaluates
//! breakpoints at that completed tick boundary.

use std::collections::BTreeSet;

use vitagene_core::{CellId, GenomeId};
use vitagene_genevm::{ActionIntent, CmpFlags, FaultKind, StepOutcome, VmState};
use vitagene_protocol::sim::BreakpointSpecV1;

/// Cells that need per-instruction capture on the next tick.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TickCapturePlan {
    pub instruction_cells: BTreeSet<CellId>,
}

impl TickCapturePlan {
    pub fn needs_instructions(&self, id: CellId) -> bool {
        self.instruction_cells.contains(&id)
    }
}

/// Register delta captured before/after one instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedRegisterDelta {
    pub register_index: u8,
    pub before_q16_16: i32,
    pub after_q16_16: i32,
}

/// Memory word delta captured before/after one instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedMemoryDelta {
    pub address: u32,
    pub before_raw: u32,
    pub after_raw: u32,
}

/// One executed instruction captured for the completed tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedTraceEntry {
    pub tick: u64,
    pub cell_id: u64,
    pub genome_id: GenomeId,
    pub gene_index: u16,
    pub ip_before: u32,
    pub instruction_word: u32,
    /// Raw 6-bit opcode field (`word >> 26`), preserved for unknown opcodes.
    pub opcode: u8,
    pub flags_before: u8,
    pub flags_after: u8,
    pub fuel_before: u32,
    pub fuel_after: u32,
    pub energy_before_q16_16: i32,
    pub energy_after_q16_16: i32,
    pub register_deltas: Vec<CapturedRegisterDelta>,
    pub memory_deltas: Vec<CapturedMemoryDelta>,
    /// Action intent variant id (0..21, docs order), when an intent formed.
    pub intent: Option<u16>,
    /// Fault kind id (0..5: DivisionByZero, UnknownOpcode, InvalidAddress,
    /// InvalidJump, InvalidOperand), when the instruction faulted.
    pub fault: Option<u16>,
}

/// A gene activation observed during the VM phase of a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedActivation {
    pub cell_id: u64,
    pub gene_index: u16,
}

/// Per-tick capture output. Replaced/cleared at the start of every step.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TickCapture {
    pub entries: Vec<CapturedTraceEntry>,
    pub activations: Vec<CapturedActivation>,
    pub dividing_cells: BTreeSet<u64>,
    pub dead_cells: BTreeSet<u64>,
}

impl TickCapture {
    /// Evaluates a protocol v1 breakpoint spec against this completed tick.
    /// Returns `(gene_index, ip)` for the first matching event.
    pub fn match_breakpoint(&self, spec: &BreakpointSpecV1) -> Option<(u16, u32)> {
        let cell_id = spec.cell_id();
        match spec {
            BreakpointSpecV1::GeneEntry {
                gene_index,
                cell_id: _,
            } => self
                .activations
                .iter()
                .find(|a| a.cell_id == cell_id && a.gene_index == *gene_index)
                .map(|a| (a.gene_index, 0)),
            BreakpointSpecV1::Ip { ip, cell_id: _ } => self
                .entries
                .iter()
                .find(|e| e.cell_id == cell_id && e.ip_before == *ip)
                .map(|e| (e.gene_index, e.ip_before)),
            BreakpointSpecV1::Opcode { opcode, cell_id: _ } => self
                .entries
                .iter()
                .find(|e| e.cell_id == cell_id && e.opcode == *opcode)
                .map(|e| (e.gene_index, e.ip_before)),
            BreakpointSpecV1::RegisterChange {
                register_index,
                cell_id: _,
            } => self
                .entries
                .iter()
                .find(|e| {
                    e.cell_id == cell_id
                        && e.register_deltas
                            .iter()
                            .any(|d| d.register_index == *register_index)
                })
                .map(|e| (e.gene_index, e.ip_before)),
            BreakpointSpecV1::Fault { cell_id: _ } => self
                .entries
                .iter()
                .find(|e| e.cell_id == cell_id && e.fault.is_some())
                .map(|e| (e.gene_index, e.ip_before)),
            BreakpointSpecV1::IntentFormed { cell_id: _ } => self
                .entries
                .iter()
                .find(|e| e.cell_id == cell_id && e.intent.is_some())
                .map(|e| (e.gene_index, e.ip_before)),
            BreakpointSpecV1::DivisionOrDeath { cell_id: _ } => {
                if self.dividing_cells.contains(&cell_id) || self.dead_cells.contains(&cell_id) {
                    Some((0, 0))
                } else {
                    None
                }
            }
        }
    }
}

/// Packs `CMP` flags into a stable bit mask: bit0 `eq`, bit1 `lt`, bit2 `gt`.
pub const fn flags_bits(flags: CmpFlags) -> u8 {
    (if flags.eq { 1 } else { 0 }) | (if flags.lt { 2 } else { 0 }) | (if flags.gt { 4 } else { 0 })
}

/// Stable intent id in the docs order (`ActionIntent::ALL_NAMES`).
pub const fn intent_id(intent: ActionIntent) -> u16 {
    match intent {
        ActionIntent::Move { .. } => 0,
        ActionIntent::Rotate { .. } => 1,
        ActionIntent::Thrust { .. } => 2,
        ActionIntent::Absorb { .. } => 3,
        ActionIntent::Synthesize { .. } => 4,
        ActionIntent::Convert { .. } => 5,
        ActionIntent::Emit { .. } => 6,
        ActionIntent::Receive { .. } => 7,
        ActionIntent::Attach { .. } => 8,
        ActionIntent::Detach { .. } => 9,
        ActionIntent::Transfer { .. } => 10,
        ActionIntent::Replicate => 11,
        ActionIntent::Divide => 12,
        ActionIntent::Express { .. } => 13,
        ActionIntent::Silence { .. } => 14,
        ActionIntent::Repair { .. } => 15,
        ActionIntent::Reinforce { .. } => 16,
        ActionIntent::Digest { .. } => 17,
        ActionIntent::Puncture { .. } => 18,
        ActionIntent::Exchange { .. } => 19,
        ActionIntent::Integrate { .. } => 20,
    }
}

/// Stable fault kind id matching `FaultKind` declaration order.
pub const fn fault_id(kind: FaultKind) -> u16 {
    match kind {
        FaultKind::DivisionByZero => 0,
        FaultKind::UnknownOpcode => 1,
        FaultKind::InvalidAddress => 2,
        FaultKind::InvalidJump => 3,
        FaultKind::InvalidOperand => 4,
    }
}

/// Builds a captured trace entry from the state before/after one executed
/// `step_instruction` call.
pub fn entry_from_step(
    tick: u64,
    cell: CellId,
    genome: GenomeId,
    before: &VmState,
    after: &VmState,
    outcome: &StepOutcome,
) -> CapturedTraceEntry {
    let word = outcome.word.unwrap_or(0);
    let opcode = ((word >> 26) & 0x3f) as u8;
    let mut register_deltas = Vec::new();
    for index in 0..before.registers.len().min(after.registers.len()) {
        let before_value = before.registers[index];
        let after_value = after.registers[index];
        if before_value != after_value {
            register_deltas.push(CapturedRegisterDelta {
                register_index: index as u8,
                before_q16_16: before_value,
                after_q16_16: after_value,
            });
        }
    }
    let mut memory_deltas = Vec::new();
    for address in 0..16usize {
        let before_word = before.memory_word(address);
        let after_word = after.memory_word(address);
        if before_word != after_word {
            memory_deltas.push(CapturedMemoryDelta {
                address: address as u32,
                before_raw: before_word,
                after_raw: after_word,
            });
        }
    }
    let fault = if outcome.fault {
        Some(after.last_fault.map(fault_id).unwrap_or(0))
    } else {
        None
    };
    CapturedTraceEntry {
        tick,
        cell_id: cell.raw(),
        genome_id: genome,
        gene_index: outcome.gene,
        ip_before: outcome.ip,
        instruction_word: word,
        opcode,
        flags_before: flags_bits(before.flags),
        flags_after: flags_bits(after.flags),
        fuel_before: before.fuel.max(0) as u32,
        fuel_after: after.fuel.max(0) as u32,
        energy_before_q16_16: before.fuel.max(0),
        energy_after_q16_16: after.fuel.max(0),
        register_deltas,
        memory_deltas,
        intent: outcome.action.map(intent_id),
        fault,
    }
}

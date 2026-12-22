//! Tick-boundary debugger capture for the v1 trace and breakpoint surface.
//!
//! Capture is opt-in per cell. `Simulation::step` only switches from
//! `GeneVm::run_tick` to single-instruction stepping for cells requested by
//! the host's [`TickCapturePlan`] (trace subscriptions and active breakpoints).
//! The captured records are exposed only after `Simulation::step` returns
//! `Ok(())`; the host commits them to subscription rings / evaluates
//! breakpoints at that completed tick boundary.

use std::collections::BTreeSet;

use crate::surface::CompatibilityAction;
use vitagene_core::{CellId, GenomeId};
use vitagene_genevm::{ActionIntent, CmpFlags, FaultKind, StepOutcome, VmState};
use vitagene_genome::{Genome, PromoterLogic};
use vitagene_protocol::sim::BreakpointSpecV1;
use vitagene_protocol::sim_v2_queries::SimV2PromoterReason;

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
    /// VM instruction pointer after the step (`VmState::ip` of the state the
    /// step produced; a completed tick resets it to 0).
    pub ip_after: u32,
    pub instruction_word: u32,
    /// Raw 6-bit opcode field (`word >> 26`), preserved for unknown opcodes.
    pub opcode: u8,
    pub flags_before: u8,
    pub flags_after: u8,
    pub fuel_before: u32,
    pub fuel_after: u32,
    /// Remaining per-tick instruction budget before/after this step.
    pub budget_before: u32,
    pub budget_after: u32,
    pub energy_before_q16_16: i32,
    pub energy_after_q16_16: i32,
    pub register_deltas: Vec<CapturedRegisterDelta>,
    pub memory_deltas: Vec<CapturedMemoryDelta>,
    /// Action intent variant id (0..21, docs order), when an intent formed.
    pub intent: Option<u16>,
    /// Full typed action intent, when an intent formed.
    pub intent_action: Option<ActionIntent>,
    /// Fault kind id (0..5: DivisionByZero, UnknownOpcode, InvalidAddress,
    /// InvalidJump, InvalidOperand), when the instruction faulted.
    pub fault: Option<u16>,
    /// Promoter pass reason for the executing gene (recorded at activation;
    /// `NotEvaluated` when no activation was observed in the captured step).
    pub promoter_reason: SimV2PromoterReason,
}

/// A gene activation observed during the VM phase of a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedActivation {
    pub cell_id: u64,
    pub gene_index: u16,
}

/// Successful cell division observed during a tick (ephemeral capture; not
/// persisted in snapshots or `state_hash`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedDivision {
    pub tick: u64,
    pub parent_cell_id: u64,
    pub child_cell_id: u64,
    pub parent_genome_id: GenomeId,
    pub child_genome_id: GenomeId,
}

/// Cell death observed during a tick (ephemeral capture; not persisted in
/// snapshots or `state_hash`).
///
/// Pose fields are the cell's last authoritative position/radius before it
/// was removed, so the UI can place a ghost without inventing coordinates.
/// Phenotype/color is intentionally not captured: the host/UI keeps the last
/// painted frame (or resolves the cached visual phenotype from `genome_id`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedDeath {
    pub tick: u64,
    pub cell_id: u64,
    pub genome_id: GenomeId,
    pub cause: vitagene_cell::DeathCause,
    pub x_q16_16: i32,
    pub y_q16_16: i32,
    pub radius_q16_16: i32,
}

/// Successful horizontal gene transfer (integration or crossover conjugation)
/// observed during a tick. Ephemeral observation only; not persisted and never
/// affects simulation rules, RNG or `state_hash`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedGeneTransfer {
    pub tick: u64,
    pub recipient_cell: CellId,
    pub donor_cell: CellId,
    pub recipient_genome: GenomeId,
    pub donor_genome: GenomeId,
    pub child_genome: GenomeId,
    pub crossover: bool,
}

/// Successful accessory conjugation/crossover observed during a tick
/// (ephemeral capture; not persisted in snapshots or `state_hash`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedConjugation {
    pub tick: u64,
    pub recipient_cell: CellId,
    pub donor_cell: CellId,
    pub recipient_genome: GenomeId,
    pub donor_genome: GenomeId,
    pub child_genome: GenomeId,
    /// Extra crossover energy charged into heat (excluding exchange/integrate).
    pub crossover_cost_raw: i64,
}

/// Successful physical contact. All amounts are Q16.16 raw, after capacity limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedContact {
    pub source: CellId,
    pub target: CellId,
    pub digest: bool,
    pub damage_raw: i32,
    pub mitigated_raw: i32,
    pub energy_received_raw: i32,
    pub biomass_raw: i32,
    pub membrane_raw: i32,
    pub ruptured: bool,
}

/// Successful bond-mediated `TRANSFER` of one matter substance during a tick.
///
/// `substance` is matter (`0..=5`, q/65536) or direct energy (`6`, u/256),
/// `amount_raw` is the positive amount actually moved after capacity checks,
/// and `bond_id` is resolved from the active bond between `source` and
/// `target` (`None` only if that lookup fails in degraded state).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedTransfer {
    pub tick: u64,
    pub source: CellId,
    pub target: CellId,
    pub bond_id: Option<u64>,
    pub substance: u8,
    pub amount_raw: u64,
}

/// Damage source kind for [`CapturedDamage`].
///
/// `ContactPuncture`/`ContactDigest` mirror the wire taxonomy; scheduler
/// contact damage is captured once via [`CapturedContact`] and is not
/// duplicated through [`TickCapture::damage`]. Non-contact damage phases emit
/// `Toxin`, `Photo`, `Thermal`, or `Other`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DamageKind {
    ContactPuncture,
    ContactDigest,
    Toxin,
    Photo,
    Thermal,
    Other,
}

/// One damage-chain observation with per-layer mitigation breakdown
/// (ephemeral capture; not persisted in snapshots or `state_hash`).
///
/// `envelope_mitigated_raw` covers saturating wall protection and wall
/// integrity absorption; `pigment_mitigated_raw` covers `dark`/`cool`
/// protection; `reinforcement_mitigated_raw` is active `REINFORCE` absorption;
/// `applied_raw` is bounded by remaining membrane integrity exactly as
/// returned by `Cell::apply_damage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedDamage {
    pub tick: u64,
    pub cell_id: CellId,
    pub kind: DamageKind,
    pub requested_raw: i32,
    pub envelope_mitigated_raw: i32,
    pub pigment_mitigated_raw: i32,
    pub reinforcement_mitigated_raw: i32,
    pub applied_raw: i32,
}

/// Successful material toxin excretion (`EMIT TOXINS`) during a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedExcretion {
    pub cell_id: CellId,
    pub amount_raw: i32,
    pub energy_spent_raw: i64,
}

/// Local toxin dose-response damage applied to a cell during a tick.
///
/// Kept in addition to [`CapturedDamage`] (`DamageKind::Toxin`) for existing
/// consumers; `mitigated_raw` here remains the `REINFORCE` mitigation share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedToxinDamage {
    pub cell_id: CellId,
    pub requested_raw: i32,
    pub applied_raw: i32,
    pub mitigated_raw: i32,
}

/// Contact action rejected by marker compatibility/immune recognition during a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedCompatibilityRejection {
    pub source: CellId,
    pub target: CellId,
    pub action: CompatibilityAction,
    pub similarity_raw: i32,
    pub threshold_raw: i32,
}

/// Successful `REINFORCE` action during a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedReinforcement {
    pub cell_id: CellId,
    pub granted_raw: i32,
    pub total_raw: i32,
    pub expires_tick: u64,
    pub energy_spent_raw: i64,
}

/// Broadcast signal written to the signal field by `EMIT`.
///
/// This is distinct from bond-mediated neural `EMIT` (`CapturedTransmission`):
/// broadcast events never create a bond impulse, and neural impulses never
/// create a `CapturedSignalEmit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedSignalEmit {
    pub tick: u64,
    pub cell_id: CellId,
    pub channel: u8,
    pub strength_raw: i32,
}

/// One bond-mediated neural impulse enqueued by an `EMIT` intent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedTransmission {
    pub tick: u64,
    pub source_cell: CellId,
    pub target_cell: CellId,
    pub bond_id: u64,
    pub due_tick: u64,
    pub amplitude_raw: i32,
}

/// Postsynaptic threshold firing observed during the transmission phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedTransmissionFire {
    pub tick: u64,
    pub cell_id: CellId,
    pub bond_id: u64,
    pub potential_before_raw: i32,
    pub threshold_raw: i32,
    pub potential_after_raw: i32,
}

/// Activity-dependent plasticity update applied to a junction weight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedTransmissionPlasticity {
    pub tick: u64,
    pub cell_id: CellId,
    pub bond_id: u64,
    pub old_weight_raw: i32,
    pub new_weight_raw: i32,
    pub strengthened: bool,
    pub energy_spent_raw: i64,
}

/// Per-tick capture output. Replaced/cleared at the start of every step.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TickCapture {
    pub entries: Vec<CapturedTraceEntry>,
    pub activations: Vec<CapturedActivation>,
    pub dividing_cells: BTreeSet<u64>,
    pub dead_cells: BTreeSet<u64>,
    /// Division/death observations for lineage v2 event mapping.
    pub divisions: Vec<CapturedDivision>,
    pub deaths: Vec<CapturedDeath>,
    pub contacts: Vec<CapturedContact>,
    pub transfers: Vec<CapturedTransfer>,
    pub excretions: Vec<CapturedExcretion>,
    /// Non-contact damage-chain observations (`Contact*` stays in `contacts`).
    pub damage: Vec<CapturedDamage>,
    pub toxin_damage: Vec<CapturedToxinDamage>,
    pub reinforcements: Vec<CapturedReinforcement>,
    pub compatibility_rejections: Vec<CapturedCompatibilityRejection>,
    pub signal_emits: Vec<CapturedSignalEmit>,
    pub transmissions: Vec<CapturedTransmission>,
    pub transmission_fires: Vec<CapturedTransmissionFire>,
    pub transmission_plasticity: Vec<CapturedTransmissionPlasticity>,
    pub conjugations: Vec<CapturedConjugation>,
    pub gene_transfers: Vec<CapturedGeneTransfer>,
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
            BreakpointSpecV1::MemoryWrite {
                cell_id: _,
                address,
            } => self
                .entries
                .iter()
                .find(|e| {
                    e.cell_id == cell_id
                        && e.memory_deltas
                            .iter()
                            .any(|delta| delta.address == u32::from(*address))
                })
                .map(|e| (e.gene_index, e.ip_before)),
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

/// Promoter pass reason for a gene that the VM just activated.
///
/// Activation only succeeds after the epigenome and promoter checks passed,
/// so the reason is derived from the gene's real promoter shape (empty
/// conditions vs. `All`/`Any`) without inventing a failed evaluation.
pub fn promoter_reason_for_activation(genome: &Genome, gene_index: u16) -> SimV2PromoterReason {
    match genome.genes.get(gene_index as usize) {
        Some(gene) if gene.promoter.conditions.is_empty() => SimV2PromoterReason::NoConditions,
        Some(gene) => match gene.promoter.logic {
            PromoterLogic::All => SimV2PromoterReason::AllConditionsSatisfied,
            PromoterLogic::Any => SimV2PromoterReason::AnyConditionSatisfied,
        },
        None => SimV2PromoterReason::NotEvaluated,
    }
}

/// Builds a captured trace entry from the state before/after one executed
/// `step_instruction` call.
#[allow(clippy::too_many_arguments)]
pub fn entry_from_step(
    tick: u64,
    cell: CellId,
    genome: GenomeId,
    before: &VmState,
    after: &VmState,
    outcome: &StepOutcome,
    budget_before: u32,
    budget_after: u32,
    promoter_reason: SimV2PromoterReason,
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
        ip_after: after.ip,
        instruction_word: word,
        opcode,
        flags_before: flags_bits(before.flags),
        flags_after: flags_bits(after.flags),
        fuel_before: before.fuel.max(0) as u32,
        fuel_after: after.fuel.max(0) as u32,
        budget_before,
        budget_after,
        energy_before_q16_16: before.fuel.max(0),
        energy_after_q16_16: after.fuel.max(0),
        register_deltas,
        memory_deltas,
        intent: outcome.action.map(intent_id),
        intent_action: outcome.action,
        fault,
        promoter_reason,
    }
}

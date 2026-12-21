//! Audited protocol-v2 external interventions applied to a committed tick
//! boundary of [`Simulation`].
//!
//! Every applied intervention:
//! * mutates authoritative simulation state deterministically at the current
//!   committed tick (the host enforces `Paused`/committed boundary);
//! * accounts explicit external matter/energy deltas so both conservation
//!   residuals stay exactly zero;
//! * appends only the canonical intervention input (no actor/approval/
//!   proposal metadata) to the replay journal;
//! * never edits a live GeneVM register/memory/IP mid-tick: genome replacement
//!   resets the cell's VM state through normal lifecycle state.
//!
//! `SelectionOrigin`/provenance live in the persistence sidecar and are not
//! part of simulation state, replay journal payloads or `state_hash`.

use std::collections::BTreeMap;

use vitagene_cell::Cell;
use vitagene_core::{CellId, Fx, GenomeId, Vec2};
use vitagene_genevm::VmState;
use vitagene_genome::{Genome, ISA_VERSION};
use vitagene_lineage::LineageId;
use vitagene_metabolism::ResourceKind;
use vitagene_physics::PhysicsBody;
use vitagene_protocol::dto::GenomeV1 as ProtocolGenomeV1;
use vitagene_protocol::sim::GenomeRefV1;
use vitagene_protocol::sim_v2::{
    EditEnvironmentProposalV1, EnvironmentOperationV1, ExternalConservationDeltaV1,
    InjectGenomeProposalV1, InterventionKindV1, ReplaceGenomeResetVmProposalV1,
};
use vitagene_replay::{ExternalInputKind, InputRecord, Phase, ReplayLog};
use vitagene_world::FieldChannel;

use crate::config::LIGHT_FULL_RAW;
use crate::error::SimError;
use crate::sim::{
    FOUNDER_LINEAGE_ID, Simulation, cell_mass, cell_radius, potential_from_weighted_matter,
};

/// Prefix for canonical applied-intervention payloads stored in the replay
/// journal (`"VGV2INT1"` + matter i64 + energy i64 + canonical intervention
/// bytes). Only replay-relevant canonical input lives here; sidecar actor,
/// proposal, approval and idempotency metadata never enter the journal.
pub(crate) const INTERVENTION_JOURNAL_MAGIC: &[u8; 8] = b"VGV2INT1";

/// Typed domain errors of intervention dry-run/application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InterventionError {
    GenomeIsaIncompatible {
        expected: u32,
        actual: u32,
    },
    InvalidGenome(String),
    GenomeStore(String),
    CellNotFound {
        cell_id: u64,
    },
    CellNotAlive {
        cell_id: u64,
    },
    TargetBusyWithPendingLifecycle {
        cell_id: u64,
    },
    CurrentGenomeMismatch {
        cell_id: u64,
    },
    MaxCellsReached,
    InitialEnergyTooLow {
        required_raw: i64,
        available_raw: i64,
    },
    ValueOutOfRange(&'static str),
    EnvironmentUnsupported(String),
    InvalidEnvironment(String),
    AuditNotBalanced {
        matter_residual_raw: i64,
        energy_residual_raw: i64,
    },
    Replay(String),
    ReplayPayload(String),
    Overflow(&'static str),
}

impl From<SimError> for InterventionError {
    fn from(error: SimError) -> Self {
        match error {
            SimError::Replay(error) => Self::Replay(error.to_string()),
            SimError::Overflow(field) => Self::Overflow(field),
            other => Self::InvalidGenome(other.to_string()),
        }
    }
}

/// Applied simulation-side outcome returned to the host so it can build the
/// protocol `InterventionAppliedV1` DTO and provenance sidecar record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AppliedInterventionOutcome {
    InjectedGenome {
        cell_id: u64,
        genome_id: GenomeId,
    },
    ReplacedGenomeResetVm {
        cell_id: u64,
        previous_genome_id: GenomeId,
        new_genome_id: GenomeId,
    },
    EditedEnvironment {
        operation_count: u32,
        audit_label: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AppliedIntervention {
    pub external_delta: ExternalConservationDeltaV1,
    pub outcome: AppliedInterventionOutcome,
}

/// Validate a protocol `GenomeV1` payload against the engine ISA and VGEN
/// decoder/encoder (canonical bytes only).
fn decode_valid_genome(genome: &ProtocolGenomeV1) -> Result<Genome, InterventionError> {
    let expected_isa = u32::from(ISA_VERSION);
    if genome.isa_version != expected_isa {
        return Err(InterventionError::GenomeIsaIncompatible {
            expected: expected_isa,
            actual: genome.isa_version,
        });
    }
    let decoded = Genome::decode(&genome.genome_bytes)
        .map_err(|error| InterventionError::InvalidGenome(error.to_string()))?;
    let canonical = decoded
        .encode()
        .map_err(|error| InterventionError::InvalidGenome(error.to_string()))?;
    if canonical.as_slice() != genome.genome_bytes.as_slice() {
        return Err(InterventionError::InvalidGenome(
            "genome payload bytes are not canonical VGEN".to_owned(),
        ));
    }
    Ok(decoded)
}

fn genome_ref_matches(sim: &Simulation, genome_id: GenomeId, expected: &GenomeRefV1) -> bool {
    let isa_version = u32::from(ISA_VERSION);
    if expected.isa_version != isa_version {
        return false;
    }
    let Some(bytes) = sim.genomes().get_bytes(genome_id) else {
        return false;
    };
    let digest = ProtocolGenomeV1::compute_genome_hash(isa_version, bytes);
    digest == expected.digest
}

fn field_channel_from_id(field_id: u16) -> Option<FieldChannel> {
    match field_id {
        1 => Some(FieldChannel::Light),
        2 => Some(FieldChannel::Nutrients),
        3 => Some(FieldChannel::Temperature),
        4 => Some(FieldChannel::Toxins),
        5 => Some(FieldChannel::Oxygen),
        6 => Some(FieldChannel::CarbonDioxide),
        7 => Some(FieldChannel::Signal),
        _ => None,
    }
}

fn matter_weight_for_channel(channel: FieldChannel) -> Result<i64, InterventionError> {
    match channel {
        FieldChannel::Nutrients => Ok(ResourceKind::Nutrients.potential_u_per_q()),
        FieldChannel::Toxins => Ok(ResourceKind::Toxin.potential_u_per_q()),
        _ => Err(InterventionError::EnvironmentUnsupported(format!(
            "matter pulse is only supported on audited matter fields (nutrients/toxins), got {}",
            channel.name()
        ))),
    }
}

struct InjectPlan {
    genome: Genome,
    free_energy_raw: i64,
    b_raw: i64,
    m_raw: i64,
    matter_raw: i64,
    energy_raw: i64,
    weighted_delta: i128,
}

fn plan_inject(
    sim: &Simulation,
    params: &InjectGenomeProposalV1,
) -> Result<InjectPlan, InterventionError> {
    if sim.cells().len() >= sim.config().max_cells as usize {
        return Err(InterventionError::MaxCellsReached);
    }
    if sim.is_reef(Vec2::new(
        Fx::from_raw(params.placement.x_q16_16),
        Fx::from_raw(params.placement.y_q16_16),
    )) {
        return Err(InterventionError::ValueOutOfRange("inject.placement.reef"));
    }
    sim.components
        .ensure_organism_capacity(1)
        .map_err(|_| InterventionError::Overflow("organism id"))?;
    let genome = decode_valid_genome(&params.genome)?;
    let matter_raw = i64::try_from(params.initial_matter_raw)
        .map_err(|_| InterventionError::ValueOutOfRange("inject.initial_matter_raw"))?;
    let energy_raw = i64::try_from(params.initial_energy_raw)
        .map_err(|_| InterventionError::ValueOutOfRange("inject.initial_energy_raw"))?;
    if matter_raw <= 0 {
        return Err(InterventionError::ValueOutOfRange(
            "inject.initial_matter_raw",
        ));
    }
    if matter_raw > i64::from(i32::MAX) {
        return Err(InterventionError::ValueOutOfRange(
            "inject.initial_matter_raw",
        ));
    }
    // Split injected matter into the 2:1 biomass:membrane proportion used by
    // the default founder cell while preserving the exact total raw amount.
    let m_raw = matter_raw / 3;
    let b_raw = matter_raw - m_raw;
    if b_raw > i64::from(i32::MAX) || m_raw > i64::from(i32::MAX) {
        return Err(InterventionError::ValueOutOfRange(
            "inject.initial_matter_raw",
        ));
    }
    let weighted_delta = i128::from(b_raw)
        .checked_mul(i128::from(ResourceKind::Biomass.potential_u_per_q()))
        .and_then(|value| {
            value.checked_add(
                i128::from(m_raw)
                    .checked_mul(i128::from(ResourceKind::Membrane.potential_u_per_q()))?,
            )
        })
        .ok_or(InterventionError::Overflow("inject.weighted_matter"))?;
    let weighted_before = sim.weighted_matter_sum;
    let weighted_after = weighted_before
        .checked_add(weighted_delta)
        .ok_or(InterventionError::Overflow("inject.weighted_matter"))?;
    let potential_before = potential_from_weighted_matter(weighted_before);
    let potential_after = potential_from_weighted_matter(weighted_after);
    let potential_delta = potential_after
        .checked_sub(potential_before)
        .ok_or(InterventionError::Overflow("inject.potential"))?;
    if energy_raw < potential_delta {
        return Err(InterventionError::InitialEnergyTooLow {
            required_raw: potential_delta,
            available_raw: energy_raw,
        });
    }
    let free_energy_raw = energy_raw
        .checked_sub(potential_delta)
        .ok_or(InterventionError::Overflow("inject.free_energy"))?;
    if free_energy_raw <= 0 || free_energy_raw > i64::from(i32::MAX) {
        return Err(InterventionError::ValueOutOfRange(
            "inject.initial_energy_raw",
        ));
    }
    Ok(InjectPlan {
        genome,
        free_energy_raw,
        b_raw,
        m_raw,
        matter_raw,
        energy_raw,
        weighted_delta,
    })
}

fn plan_replace(
    sim: &Simulation,
    params: &ReplaceGenomeResetVmProposalV1,
) -> Result<(Genome, CellId), InterventionError> {
    let cell_id = CellId::new(params.cell_id);
    let Some(cell) = sim.cells().get(cell_id) else {
        return Err(InterventionError::CellNotFound {
            cell_id: params.cell_id,
        });
    };
    if !cell.is_alive() {
        return Err(InterventionError::CellNotAlive {
            cell_id: params.cell_id,
        });
    }
    let busy = !cell.lifecycle.is_active()
        || sim
            .pending_metabolic
            .get(&cell_id)
            .is_some_and(|pending| !pending.is_empty())
        || sim.divide_requests.contains(&cell_id)
        || sim.pending_attach.contains_key(&cell_id)
        || sim
            .pending_attach
            .values()
            .any(|req| req.partner == cell_id)
        || sim.pending_hgt.contains_key(&cell_id);
    if busy {
        return Err(InterventionError::TargetBusyWithPendingLifecycle {
            cell_id: params.cell_id,
        });
    }
    if !genome_ref_matches(sim, cell.genome, &params.expected_current_genome) {
        return Err(InterventionError::CurrentGenomeMismatch {
            cell_id: params.cell_id,
        });
    }
    let genome = decode_valid_genome(&params.replacement_genome)?;
    Ok((genome, cell_id))
}

struct EnvironmentPlan {
    external_delta: ExternalConservationDeltaV1,
    weighted_after: i128,
    external_matter_after: i64,
    external_energy_after: i64,
    /// Projected per-cell current-buffer writes `(channel, x, y) -> new raw`.
    writes: BTreeMap<(FieldChannel, u32, u32), i32>,
}

fn plan_edit_environment(
    sim: &Simulation,
    params: &EditEnvironmentProposalV1,
) -> Result<EnvironmentPlan, InterventionError> {
    let plan = plan_environment_operations(sim, params)?;
    if params.declared_external_delta.energy_raw != plan.external_delta.energy_raw {
        return Err(InterventionError::InvalidEnvironment(format!(
            "declared external energy delta {} does not match operations delta {}",
            params.declared_external_delta.energy_raw, plan.external_delta.energy_raw
        )));
    }
    Ok(plan)
}

/// Shared physical plan. VGV2INT1 has always checked declared matter, but
/// historical records may declare energy different from the actual change.
fn plan_environment_operations(
    sim: &Simulation,
    params: &EditEnvironmentProposalV1,
) -> Result<EnvironmentPlan, InterventionError> {
    let world = sim.world();
    let mut writes: BTreeMap<(FieldChannel, u32, u32), i32> = BTreeMap::new();
    let mut matter_delta_raw: i64 = 0;
    let mut weighted_delta: i128 = 0;
    for operation in &params.operations {
        match operation {
            EnvironmentOperationV1::SetLightChunk {
                field_id,
                layer,
                chunk_x,
                chunk_y,
                target_q16_16,
            } => {
                if *field_id != FieldChannel::Light.index() as u16 + 1 || *layer != 0 {
                    return Err(InterventionError::EnvironmentUnsupported(format!(
                        "SetLightChunk requires field_id=1 (Light) and layer=0, got field_id={field_id} layer={layer}"
                    )));
                }
                if *target_q16_16 < 0 || *target_q16_16 > LIGHT_FULL_RAW {
                    return Err(InterventionError::InvalidEnvironment(format!(
                        "SetLightChunk target_q16_16 {target_q16_16} is outside 0..={LIGHT_FULL_RAW}"
                    )));
                }
                let rect = chunk_rect(world, *chunk_x, *chunk_y)?;
                for y in rect.y0..rect.y0 + rect.height {
                    for x in rect.x0..rect.x0 + rect.width {
                        writes.insert((FieldChannel::Light, x, y), *target_q16_16);
                    }
                }
            }
            EnvironmentOperationV1::ApplyMatterPulse {
                field_id,
                layer,
                chunk_x,
                chunk_y,
                delta_q16_16,
            } => {
                let Some(channel) = field_channel_from_id(*field_id) else {
                    return Err(InterventionError::EnvironmentUnsupported(format!(
                        "unknown field_id {field_id}"
                    )));
                };
                if *layer != 0 {
                    return Err(InterventionError::EnvironmentUnsupported(format!(
                        "ApplyMatterPulse requires layer=0, got layer={layer}"
                    )));
                }
                let weight = matter_weight_for_channel(channel)?;
                let rect = chunk_rect(world, *chunk_x, *chunk_y)?;
                let cell_count = i64::from(rect.width) * i64::from(rect.height);
                let op_delta = delta_q16_16
                    .checked_mul(cell_count)
                    .ok_or(InterventionError::Overflow("environment.matter_delta"))?;
                matter_delta_raw = matter_delta_raw
                    .checked_add(op_delta)
                    .ok_or(InterventionError::Overflow("environment.matter_delta"))?;
                let op_weighted = i128::from(*delta_q16_16)
                    .checked_mul(cell_count as i128)
                    .and_then(|value| value.checked_mul(i128::from(weight)))
                    .ok_or(InterventionError::Overflow("environment.weighted_matter"))?;
                weighted_delta = weighted_delta
                    .checked_add(op_weighted)
                    .ok_or(InterventionError::Overflow("environment.weighted_matter"))?;
                for y in rect.y0..rect.y0 + rect.height {
                    for x in rect.x0..rect.x0 + rect.width {
                        let key = (channel, x, y);
                        let base = match writes.get(&key) {
                            Some(value) => i64::from(*value),
                            None => i64::from(world.get_field(channel, x, y).raw()),
                        };
                        let updated = base
                            .checked_add(*delta_q16_16)
                            .ok_or(InterventionError::Overflow("environment.field"))?;
                        if updated < 0 || updated > i64::from(i32::MAX) {
                            return Err(InterventionError::InvalidEnvironment(format!(
                                "matter pulse at ({x},{y}) produces out-of-range field value {updated}"
                            )));
                        }
                        writes.insert(key, updated as i32);
                    }
                }
            }
        }
    }
    if params.declared_external_delta.matter_raw != matter_delta_raw {
        return Err(InterventionError::InvalidEnvironment(format!(
            "declared external matter delta {} does not match operations delta {matter_delta_raw}",
            params.declared_external_delta.matter_raw
        )));
    }
    // Keep the fractional contribution of all existing matter when an edit
    // crosses a potential boundary, including for negative toxin pulses.
    let weighted_before = sim.weighted_matter_sum;
    let weighted_after = weighted_before
        .checked_add(weighted_delta)
        .ok_or(InterventionError::Overflow("environment.weighted_matter"))?;
    let energy_delta_raw = potential_from_weighted_matter(weighted_after)
        .checked_sub(potential_from_weighted_matter(weighted_before))
        .ok_or(InterventionError::Overflow("environment.potential"))?;
    let external_matter_after = sim
        .external_matter_input_raw
        .checked_add(matter_delta_raw)
        .ok_or(InterventionError::Overflow("external matter input"))?;
    let external_energy_after = sim
        .external_energy_input_raw
        .checked_add(energy_delta_raw)
        .ok_or(InterventionError::Overflow("external energy input"))?;
    Ok(EnvironmentPlan {
        external_delta: ExternalConservationDeltaV1::new(matter_delta_raw, energy_delta_raw),
        weighted_after,
        external_matter_after,
        external_energy_after,
        writes,
    })
}

struct ChunkRect {
    x0: u32,
    y0: u32,
    width: u32,
    height: u32,
}

fn chunk_rect(
    world: &vitagene_world::World,
    chunk_x: i32,
    chunk_y: i32,
) -> Result<ChunkRect, InterventionError> {
    if chunk_x < 0 || chunk_y < 0 {
        return Err(InterventionError::InvalidEnvironment(format!(
            "negative chunk coordinates ({chunk_x},{chunk_y})"
        )));
    }
    let ux = chunk_x as u32;
    let uy = chunk_y as u32;
    if ux >= world.chunks_x() || uy >= world.chunks_y() {
        return Err(InterventionError::InvalidEnvironment(format!(
            "chunk ({chunk_x},{chunk_y}) outside {}x{} chunk grid",
            world.chunks_x(),
            world.chunks_y()
        )));
    }
    let size = world.chunk_size();
    let x0 = ux
        .checked_mul(size)
        .filter(|x| *x < world.width_cells())
        .ok_or_else(|| InterventionError::InvalidEnvironment("chunk x out of range".to_owned()))?;
    let y0 = uy
        .checked_mul(size)
        .filter(|y| *y < world.height_cells())
        .ok_or_else(|| InterventionError::InvalidEnvironment("chunk y out of range".to_owned()))?;
    let width = size.min(world.width_cells() - x0);
    let height = size.min(world.height_cells() - y0);
    Ok(ChunkRect {
        x0,
        y0,
        width,
        height,
    })
}

pub(crate) fn encode_journal_payload(
    external_delta: ExternalConservationDeltaV1,
    kind: &InterventionKindV1,
) -> Result<Vec<u8>, InterventionError> {
    let intervention_bytes = kind
        .encode()
        .map_err(|error| InterventionError::Replay(error.to_string()))?;
    let mut payload =
        Vec::with_capacity(INTERVENTION_JOURNAL_MAGIC.len() + 16 + intervention_bytes.len());
    payload.extend_from_slice(INTERVENTION_JOURNAL_MAGIC);
    payload.extend_from_slice(&external_delta.matter_raw.to_le_bytes());
    payload.extend_from_slice(&external_delta.energy_raw.to_le_bytes());
    payload.extend_from_slice(&intervention_bytes);
    Ok(payload)
}

fn append_journal(
    sim: &mut Simulation,
    external_delta: ExternalConservationDeltaV1,
    kind: &InterventionKindV1,
) -> Result<(), InterventionError> {
    let payload = encode_journal_payload(external_delta, kind)?;
    let input_kind = match kind {
        InterventionKindV1::InjectGenome(_) | InterventionKindV1::ReplaceGenomeResetVm(_) => {
            ExternalInputKind::GenomeInject
        }
        InterventionKindV1::EditEnvironment(_) => ExternalInputKind::EnvironmentEdit,
    };
    let seq = sim.replay.next_seq();
    let record = InputRecord::new(seq, sim.tick, Phase::COMMIT_BARRIER, input_kind, payload);
    sim.replay
        .append(record)
        .map_err(|error| InterventionError::Replay(error.to_string()))
}

/// Sum the explicit external matter deltas recorded in applied-intervention
/// journal payloads. Used when restoring a v2 snapshot (the external-matter
/// ledger accumulator is derived from the persisted replay journal rather
/// than changing the fixed v2 snapshot section bytes).
pub(crate) fn external_matter_input_from_replay(replay: &ReplayLog) -> Result<i64, SimError> {
    let mut total: i64 = 0;
    for record in replay.records() {
        if record.payload.len() < INTERVENTION_JOURNAL_MAGIC.len() + 16 {
            continue;
        }
        if &record.payload[..INTERVENTION_JOURNAL_MAGIC.len()] != INTERVENTION_JOURNAL_MAGIC {
            continue;
        }
        let offset = INTERVENTION_JOURNAL_MAGIC.len();
        let bytes: [u8; 8] = record.payload[offset..offset + 8]
            .try_into()
            .map_err(|_| SimError::Invariant("intervention journal matter field"))?;
        let matter = i64::from_le_bytes(bytes);
        total = total
            .checked_add(matter)
            .ok_or(SimError::Overflow("external matter input"))?;
    }
    Ok(total)
}

impl Simulation {
    /// Dry-run/validate an intervention payload against the current committed
    /// state without mutating the world, RNG or journal.
    pub(crate) fn validate_intervention(
        &self,
        kind: &InterventionKindV1,
    ) -> Result<(), InterventionError> {
        kind.validate()
            .map_err(|error| InterventionError::InvalidGenome(error.to_string()))?;
        match kind {
            InterventionKindV1::InjectGenome(params) => {
                let _ = plan_inject(self, params)?;
            }
            InterventionKindV1::ReplaceGenomeResetVm(params) => {
                let _ = plan_replace(self, params)?;
            }
            InterventionKindV1::EditEnvironment(params) => {
                let _ = plan_edit_environment(self, params)?;
            }
        }
        Ok(())
    }

    /// Apply a validated protocol-v2 intervention at the current committed
    /// tick boundary. On success the replay journal records only the canonical
    /// intervention input and the conservation audit remains closed.
    pub(crate) fn apply_intervention(
        &mut self,
        kind: &InterventionKindV1,
    ) -> Result<AppliedIntervention, InterventionError> {
        self.apply_intervention_with_mode(kind, None)
    }

    /// Replays an already-journaled intervention without appending a duplicate
    /// journal record. Historical VGV2INT1 environment edits retain the
    /// original declaration while the simulation uses the physical delta.
    pub(crate) fn apply_intervention_for_replay(
        &mut self,
        kind: &InterventionKindV1,
        expected_delta: ExternalConservationDeltaV1,
    ) -> Result<AppliedIntervention, InterventionError> {
        self.apply_intervention_with_mode(kind, Some(expected_delta))
    }

    fn apply_intervention_with_mode(
        &mut self,
        kind: &InterventionKindV1,
        replay_delta: Option<ExternalConservationDeltaV1>,
    ) -> Result<AppliedIntervention, InterventionError> {
        match kind {
            InterventionKindV1::InjectGenome(params) => {
                self.apply_inject_genome(params, kind, replay_delta)
            }
            InterventionKindV1::ReplaceGenomeResetVm(params) => {
                self.apply_replace_genome(params, kind, replay_delta)
            }
            InterventionKindV1::EditEnvironment(params) => {
                self.apply_edit_environment(params, kind, replay_delta)
            }
        }
    }

    fn check_replay_delta(
        replay_delta: Option<ExternalConservationDeltaV1>,
        actual: ExternalConservationDeltaV1,
        label: &'static str,
    ) -> Result<bool, InterventionError> {
        match replay_delta {
            None => Ok(true),
            Some(expected) => {
                if expected != actual {
                    return Err(InterventionError::ReplayPayload(format!(
                        "{label} journal external delta mismatch: stored matter={} energy={}, canonical matter={} energy={}",
                        expected.matter_raw,
                        expected.energy_raw,
                        actual.matter_raw,
                        actual.energy_raw
                    )));
                }
                Ok(false)
            }
        }
    }

    fn apply_inject_genome(
        &mut self,
        params: &InjectGenomeProposalV1,
        kind: &InterventionKindV1,
        replay_delta: Option<ExternalConservationDeltaV1>,
    ) -> Result<AppliedIntervention, InterventionError> {
        let plan = plan_inject(self, params)?;
        let external_delta = ExternalConservationDeltaV1::new(plan.matter_raw, plan.energy_raw);
        if Self::check_replay_delta(replay_delta, external_delta, "inject")? {
            append_journal(self, external_delta, kind)?;
        }

        let genome_id = self
            .genomes
            .intern_genome(&plan.genome)
            .map_err(|error| InterventionError::GenomeStore(error.to_string()))?;
        let cell_id = self
            .cells
            .allocate_id()
            .map_err(|error| InterventionError::InvalidGenome(error.to_string()))?;
        let normalized = self.world.normalize_position(Vec2::new(
            Fx::from_raw(params.placement.x_q16_16),
            Fx::from_raw(params.placement.y_q16_16),
        ));
        let physics = self.config.physics;
        let mut cell = Cell::new(
            cell_id,
            genome_id,
            normalized,
            self.tick,
            0,
            &self.config.cell,
        );
        cell.energy_raw = plan.free_energy_raw as i32;
        cell.n_raw = 0;
        cell.f_raw = 0;
        cell.b_raw = plan.b_raw as i32;
        cell.m_raw = plan.m_raw as i32;
        cell.d_raw = 0;
        cell.x_raw = 0;
        cell.radius = cell_radius(&cell, &physics);
        let radius = cell.radius;
        let mass = cell_mass(&cell, &physics);
        self.cells
            .insert(cell)
            .map_err(|error| InterventionError::InvalidGenome(error.to_string()))?;
        self.world
            .insert_cell(cell_id, normalized)
            .map_err(|error| InterventionError::InvalidGenome(error.to_string()))?;
        self.insert_body_sorted(PhysicsBody::new(cell_id, normalized, radius, mass));
        self.vm_states
            .insert(cell_id, VmState::new(plan.free_energy_raw as i32));
        self.headings
            .insert(cell_id, params.placement.orientation_q16_16);
        self.components
            .try_add_cell(cell_id, self.tick)
            .map_err(|_| InterventionError::Overflow("organism id"))?;
        let lineage_id = self
            .lineage
            .lineages()
            .iter()
            .map(|id| id.0)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let digest = self.genomes.get_digest(genome_id);
        self.lineage
            .add_user_injection(genome_id, self.tick, cell_id, LineageId(lineage_id), digest)
            .map_err(|error| InterventionError::InvalidGenome(error.to_string()))?;
        if self.config.ruleset.uses_v3_mechanics() {
            let _ = self.lineage.mark_extant(genome_id);
        }
        self.observe_birth(cell_id, None);
        self.weighted_matter_sum = self
            .weighted_matter_sum
            .checked_add(plan.weighted_delta)
            .ok_or(InterventionError::Overflow("inject.weighted_matter"))?;
        self.external_matter_input_raw = self
            .external_matter_input_raw
            .checked_add(plan.matter_raw)
            .ok_or(InterventionError::Overflow("external matter input"))?;
        self.external_energy_input_raw = self
            .external_energy_input_raw
            .checked_add(plan.energy_raw)
            .ok_or(InterventionError::Overflow("external energy input"))?;
        self.verify_intervention_audit()?;
        Ok(AppliedIntervention {
            external_delta,
            outcome: AppliedInterventionOutcome::InjectedGenome {
                cell_id: cell_id.raw(),
                genome_id,
            },
        })
    }

    fn apply_replace_genome(
        &mut self,
        params: &ReplaceGenomeResetVmProposalV1,
        kind: &InterventionKindV1,
        replay_delta: Option<ExternalConservationDeltaV1>,
    ) -> Result<AppliedIntervention, InterventionError> {
        let (replacement, cell_id) = plan_replace(self, params)?;
        let external_delta = ExternalConservationDeltaV1::new(0, 0);
        if Self::check_replay_delta(replay_delta, external_delta, "replace_genome")? {
            append_journal(self, external_delta, kind)?;
        }
        let previous_genome_id = self
            .cells
            .get(cell_id)
            .ok_or(InterventionError::CellNotFound {
                cell_id: params.cell_id,
            })?
            .genome;
        let new_genome_id = self
            .genomes
            .intern_genome(&replacement)
            .map_err(|error| InterventionError::GenomeStore(error.to_string()))?;
        let preserved_energy = self
            .cells
            .get(cell_id)
            .map(|cell| cell.energy_raw.max(0))
            .unwrap_or(0);
        let lineage_id = self
            .lineage
            .record(previous_genome_id)
            .map(|record| record.lineage_id)
            .unwrap_or(FOUNDER_LINEAGE_ID);
        {
            let cell = self
                .cells
                .get_mut(cell_id)
                .ok_or(InterventionError::CellNotFound {
                    cell_id: params.cell_id,
                })?;
            cell.genome = new_genome_id;
        }
        // Reset GeneVM state through normal lifecycle semantics; never edit
        // individual registers/memory/IP of a live execution.
        self.vm_states
            .insert(cell_id, VmState::new(preserved_energy));
        if !self
            .cells
            .iter()
            .any(|cell| cell.genome == previous_genome_id)
        {
            let _ = self.lineage.mark_extinct(previous_genome_id);
        }
        let digest = self.genomes.get_digest(new_genome_id);
        self.lineage
            .add_user_injection(new_genome_id, self.tick, cell_id, lineage_id, digest)
            .map_err(|error| InterventionError::InvalidGenome(error.to_string()))?;
        if self.config.ruleset.uses_v3_mechanics() {
            let _ = self.lineage.mark_extant(new_genome_id);
        }
        self.observe_genome(cell_id, new_genome_id);
        self.verify_intervention_audit()?;
        Ok(AppliedIntervention {
            external_delta,
            outcome: AppliedInterventionOutcome::ReplacedGenomeResetVm {
                cell_id: cell_id.raw(),
                previous_genome_id,
                new_genome_id,
            },
        })
    }

    fn apply_edit_environment(
        &mut self,
        params: &EditEnvironmentProposalV1,
        kind: &InterventionKindV1,
        replay_delta: Option<ExternalConservationDeltaV1>,
    ) -> Result<AppliedIntervention, InterventionError> {
        let plan = if replay_delta.is_some() {
            // The replay runner appends the original bytes. Validate the header
            // against the old declaration without trusting it as an energy input.
            Self::check_replay_delta(
                replay_delta,
                params.declared_external_delta,
                "edit_environment",
            )?;
            plan_environment_operations(self, params)?
        } else {
            let plan = plan_edit_environment(self, params)?;
            append_journal(self, plan.external_delta, kind)?;
            plan
        };
        for ((channel, x, y), value) in plan.writes {
            self.world.set_field(channel, x, y, Fx::from_raw(value));
        }
        self.weighted_matter_sum = plan.weighted_after;
        self.external_matter_input_raw = plan.external_matter_after;
        self.external_energy_input_raw = plan.external_energy_after;
        self.verify_intervention_audit()?;
        Ok(AppliedIntervention {
            external_delta: plan.external_delta,
            outcome: AppliedInterventionOutcome::EditedEnvironment {
                operation_count: params.operations.len() as u32,
                audit_label: params.audit_label.clone(),
            },
        })
    }

    fn verify_intervention_audit(&self) -> Result<(), InterventionError> {
        let audit = self.audit();
        if !audit.balanced {
            return Err(InterventionError::AuditNotBalanced {
                matter_residual_raw: audit.matter_residual_raw,
                energy_residual_raw: audit.energy_residual_raw,
            });
        }
        Ok(())
    }
}

/// Helper used by the host to build a `GenomeRefV1` from an interned genome.
pub(crate) fn genome_ref_for_id(sim: &Simulation, genome_id: GenomeId) -> Option<GenomeRefV1> {
    let bytes = sim.genomes().get_bytes(genome_id)?;
    let isa_version = u32::from(ISA_VERSION);
    let digest = ProtocolGenomeV1::compute_genome_hash(isa_version, bytes);
    Some(GenomeRefV1::new(isa_version, digest))
}

#[cfg(test)]
#[path = "../tests/unit/environment_intervention_tests.rs"]
mod environment_intervention_tests;

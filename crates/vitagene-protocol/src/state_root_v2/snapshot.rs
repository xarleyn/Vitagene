//! Canonical logical collection extraction from [`WorldSnapshotV2`].

use std::collections::BTreeMap;

use crate::canonical::Encoder;
use crate::snapshot_v2::{
    BondStateV2, JunctionStateV2, LineageRecordV2, PhysicsBodyV2, SchedulerStateV2, V2_Q16_ONE_RAW,
    VmStateV2, WorldSnapshotV2,
};
use crate::state_root_v2::{LogicalKeyV2, StateRootCollectionKind, StateRootV2Error};

use super::fields::{collect_field_blocks, encode_field_state};

pub(crate) type LogicalLeaves = BTreeMap<StateRootCollectionKind, BTreeMap<LogicalKeyV2, Vec<u8>>>;

const ALLOCATOR_CELL: u64 = 1;
const ALLOCATOR_BOND: u64 = 2;
const ALLOCATOR_GENOME: u64 = 3;
const ALLOCATOR_LINEAGE_EVENT: u64 = 4;
const ALLOCATOR_ORGANISM: u64 = 5;
const ALLOCATOR_RESERVATION: u64 = 6;

const INSTRUCTION_SCOPE_GLOBAL: u64 = 0;
const INSTRUCTION_SCOPE_CELL: u64 = 1;

const RNG_ALGORITHM_PCG32: u16 = 1;
const RNG_ALGORITHM_VERSION_PCG32: u16 = 1;

pub(crate) fn compute_from_snapshot(
    snapshot: &WorldSnapshotV2,
) -> Result<crate::state_root_v2::StateRootV2, StateRootV2Error> {
    let leaves = collect_leaves(snapshot)?;
    crate::state_root_v2::compute_leaf_maps(&leaves)
}

pub(crate) fn collect_leaves(
    snapshot: &WorldSnapshotV2,
) -> Result<LogicalLeaves, StateRootV2Error> {
    let snapshot = canonicalize_snapshot(snapshot.clone())?;
    // Reuse the established v2 section validation before extracting leaves.
    // `encode_sections` validates ordering/limits/schema invariants for every
    // section without changing the frozen section bytes.
    let _ = snapshot.encode_sections()?;

    let mut leaves = empty_leaves();
    let scheduler = &snapshot.scheduler;

    // --- WorldConfig (placement chunk_size omitted by dedicated encoder) ---
    put(
        &mut leaves,
        StateRootCollectionKind::WorldConfig,
        LogicalKeyV2::Singleton,
        snapshot.world_config.encode_state_root_v2_value()?,
    )?;

    // --- SchedulerControl ---
    let mut control = Encoder::with_capacity(48);
    control.write_u64(scheduler.tick);
    control.write_i64(scheduler.sim_time_q32_32);
    let (phase, next_tick, next_reservation_id, settled, released) = match &scheduler.action_state {
        Some(action) => (
            action.phase,
            action.next_tick,
            action.next_reservation_id,
            action.settled_reservations,
            action.released_reservations,
        ),
        None => (
            0,
            scheduler
                .tick
                .checked_add(1)
                .ok_or_else(|| StateRootV2Error::InvalidLogicalState("tick overflow".into()))?,
            1,
            0,
            0,
        ),
    };
    control.write_u16(phase);
    control.write_u64(next_tick);
    control.write_u64(settled);
    control.write_u64(released);
    scheduler.encode_obstructions(&mut control)?;
    put(
        &mut leaves,
        StateRootCollectionKind::SchedulerControl,
        LogicalKeyV2::Singleton,
        control.into_bytes(),
    )?;

    // --- SchedulerCounters (legacy block + all extension counters) ---
    let mut counters = Encoder::with_capacity(512);
    scheduler.counters.encode_into(&mut counters);
    encode_extension_counters(scheduler, &mut counters);
    put(
        &mut leaves,
        StateRootCollectionKind::SchedulerCounters,
        LogicalKeyV2::Singleton,
        counters.into_bytes(),
    )?;

    // --- AuditLedger ---
    let mut ledger = Encoder::with_capacity(48);
    ledger.write_i64(scheduler.initial_matter_raw);
    ledger.write_i64(scheduler.initial_energy_pool_raw);
    ledger.write_i64(scheduler.heat_raw);
    ledger.write_i64(scheduler.external_energy_input_raw);
    ledger.write_i64(
        scheduler
            .long_state
            .as_ref()
            .map(|state| state.external_matter_input_raw)
            .unwrap_or(0),
    );
    ledger.write_i64(scheduler.matter_decay_sink_raw);
    put(
        &mut leaves,
        StateRootCollectionKind::AuditLedger,
        LogicalKeyV2::Singleton,
        ledger.into_bytes(),
    )?;

    // --- Allocators ---
    let allocators = [
        (ALLOCATOR_CELL, snapshot.cells.next_cell_id),
        (ALLOCATOR_BOND, snapshot.bonds.next_bond_id),
        (ALLOCATOR_GENOME, snapshot.genomes.next_id),
        (ALLOCATOR_LINEAGE_EVENT, snapshot.lineage.next_event_id),
        (ALLOCATOR_ORGANISM, snapshot.organisms.next_organism_id),
        (ALLOCATOR_RESERVATION, next_reservation_id),
    ];
    for (kind, next) in allocators {
        put(
            &mut leaves,
            StateRootCollectionKind::Allocator,
            LogicalKeyV2::Id(kind),
            next.to_le_bytes().to_vec(),
        )?;
    }

    // --- Cells (including normalized envelope fields from phenotype ext) ---
    let mut envelope_by_cell = BTreeMap::new();
    if let Some(phenotype) = &scheduler.phenotype {
        for state in &phenotype.cells {
            if envelope_by_cell
                .insert(
                    state.cell_id,
                    (
                        state.envelope_q16,
                        state.envelope_integrity_q16,
                        state.phenotype_maintained,
                    ),
                )
                .is_some()
            {
                return Err(StateRootV2Error::DuplicateKey {
                    collection: StateRootCollectionKind::Cell.name(),
                    key: LogicalKeyV2::Id(state.cell_id).to_hex(),
                });
            }
        }
    }
    let cell_ids: std::collections::BTreeSet<u64> =
        snapshot.cells.cells.iter().map(|cell| cell.id).collect();
    for cell_id in envelope_by_cell.keys() {
        if !cell_ids.contains(cell_id) {
            return Err(StateRootV2Error::InvalidLogicalState(format!(
                "phenotype envelope state references missing cell {cell_id}"
            )));
        }
    }
    for cell in &snapshot.cells.cells {
        let mut enc = Encoder::with_capacity(192);
        cell.encode_into(&mut enc)?;
        let (envelope_q16, envelope_integrity_q16, phenotype_maintained) = envelope_by_cell
            .get(&cell.id)
            .copied()
            .unwrap_or((0, V2_Q16_ONE_RAW, false));
        enc.write_i32(envelope_q16);
        enc.write_i32(envelope_integrity_q16);
        enc.write_bool(phenotype_maintained);
        put(
            &mut leaves,
            StateRootCollectionKind::Cell,
            LogicalKeyV2::Id(cell.id),
            enc.into_bytes(),
        )?;
    }

    // --- VmState ---
    for state in &snapshot.vm.states {
        let value = encode_vm_state(state)?;
        put(
            &mut leaves,
            StateRootCollectionKind::VmState,
            LogicalKeyV2::Id(state.cell_id),
            value,
        )?;
    }

    // --- Bond (physical fields only; transport/signal lives in transmission) ---
    for bond in &snapshot.bonds.bonds {
        put(
            &mut leaves,
            StateRootCollectionKind::Bond,
            LogicalKeyV2::Id(bond.bond_id),
            encode_bond(bond),
        )?;
    }

    // --- TransmissionJunction ---
    if let Some(transmission) = &scheduler.transmission {
        for junction in &transmission.junctions {
            put(
                &mut leaves,
                StateRootCollectionKind::TransmissionJunction,
                LogicalKeyV2::Id(junction.bond_id),
                encode_junction(junction)?,
            )?;
        }
    }

    // --- Genome ---
    for genome in &snapshot.genomes.entries {
        let mut enc = Encoder::with_capacity(64 + genome.bytes.len());
        enc.write_raw(&genome.digest);
        write_bytes_u32(&mut enc, &genome.bytes)?;
        put(
            &mut leaves,
            StateRootCollectionKind::Genome,
            LogicalKeyV2::Id(genome.id),
            enc.into_bytes(),
        )?;
    }

    // --- LineageEvent ---
    for record in &snapshot.lineage.records {
        put(
            &mut leaves,
            StateRootCollectionKind::LineageEvent,
            LogicalKeyV2::Id(record.event_id),
            encode_lineage_record(record)?,
        )?;
    }

    // --- RngStream ---
    for stream in &snapshot.rng.streams {
        let mut enc = Encoder::with_capacity(28);
        enc.write_u16(RNG_ALGORITHM_PCG32);
        enc.write_u16(RNG_ALGORITHM_VERSION_PCG32);
        enc.write_u64(stream.state);
        enc.write_u64(stream.increment);
        put(
            &mut leaves,
            StateRootCollectionKind::RngStream,
            LogicalKeyV2::Id(stream.stream_id),
            enc.into_bytes(),
        )?;
    }

    // --- PhysicsState / PhysicsBody ---
    put(
        &mut leaves,
        StateRootCollectionKind::PhysicsState,
        LogicalKeyV2::Singleton,
        snapshot.physics.solver_version.to_le_bytes().to_vec(),
    )?;
    for body in &snapshot.physics.bodies {
        put(
            &mut leaves,
            StateRootCollectionKind::PhysicsBody,
            LogicalKeyV2::Id(body.id),
            encode_physics_body(body),
        )?;
    }

    // --- FieldState / FieldBlock ---
    put(
        &mut leaves,
        StateRootCollectionKind::FieldState,
        LogicalKeyV2::Singleton,
        encode_field_state(&snapshot.fields)?,
    )?;
    collect_field_blocks(&snapshot.fields, &mut leaves)?;

    // --- PendingAction ---
    for pending in &scheduler.pending_metabolic {
        for (index, envelope) in pending.envelopes.iter().enumerate() {
            let mut enc = Encoder::with_capacity(96);
            envelope.encode_into(&mut enc);
            let queue_index = u64::try_from(index)
                .map_err(|_| StateRootV2Error::LengthOverflow("pending_metabolic.queue_index"))?;
            put(
                &mut leaves,
                StateRootCollectionKind::PendingAction,
                LogicalKeyV2::Pair(pending.cell_id, queue_index),
                enc.into_bytes(),
            )?;
        }
    }

    // --- DivideRequest ---
    for id in &scheduler.divide_requests {
        put(
            &mut leaves,
            StateRootCollectionKind::DivideRequest,
            LogicalKeyV2::Id(*id),
            Vec::new(),
        )?;
    }

    // --- Heading ---
    for heading in &scheduler.headings {
        put(
            &mut leaves,
            StateRootCollectionKind::Heading,
            LogicalKeyV2::Id(heading.cell_id),
            heading.heading_raw.to_le_bytes().to_vec(),
        )?;
    }

    // --- PendingAttach ---
    for attach in &scheduler.pending_attach {
        let mut enc = Encoder::with_capacity(16);
        enc.write_u64(attach.partner_cell_id);
        enc.write_u64(attach.tick);
        put(
            &mut leaves,
            StateRootCollectionKind::PendingAttach,
            LogicalKeyV2::Id(attach.cell_id),
            enc.into_bytes(),
        )?;
    }

    // --- PendingHgt ---
    for hgt in &scheduler.pending_hgt {
        let mut enc = Encoder::with_capacity(24);
        enc.write_u64(hgt.donor_genome_id);
        enc.write_u64(hgt.donor_cell_id);
        enc.write_u64(hgt.tick);
        put(
            &mut leaves,
            StateRootCollectionKind::PendingHgt,
            LogicalKeyV2::Id(hgt.cell_id),
            enc.into_bytes(),
        )?;
    }

    // --- Reinforcement ---
    if let Some(combat) = &scheduler.combat {
        for reinforcement in &combat.reinforcements {
            let mut enc = Encoder::with_capacity(12);
            enc.write_i32(reinforcement.amount_raw);
            enc.write_u64(reinforcement.expires_tick);
            put(
                &mut leaves,
                StateRootCollectionKind::Reinforcement,
                LogicalKeyV2::Id(reinforcement.cell_id),
                enc.into_bytes(),
            )?;
        }
    }

    // --- Reservation ---
    if let Some(action) = &scheduler.action_state {
        for reservation in &action.reservations {
            let mut enc = Encoder::with_capacity(40);
            enc.write_u64(reservation.tick);
            enc.write_u8(reservation.phase);
            enc.write_u64(reservation.source_cell);
            enc.write_u16(reservation.action_ordinal);
            enc.write_u8(reservation.kind);
            write_opt_u64(&mut enc, reservation.target_cell);
            write_opt_u8(&mut enc, reservation.channel);
            enc.write_i64(reservation.amount_raw);
            put(
                &mut leaves,
                StateRootCollectionKind::Reservation,
                LogicalKeyV2::Id(reservation.id),
                enc.into_bytes(),
            )?;
        }
    }

    // --- Organism component / edge ---
    for component in &snapshot.organisms.components {
        let mut enc = Encoder::with_capacity(32);
        enc.write_u64(component.id);
        write_u64_vec(&mut enc, &component.cells)?;
        enc.write_u64(component.creation_tick);
        write_u64_vec(&mut enc, &component.predecessors)?;
        put(
            &mut leaves,
            StateRootCollectionKind::OrganismComponent,
            LogicalKeyV2::Id(component.id),
            enc.into_bytes(),
        )?;
    }
    for edge in &snapshot.organisms.edges {
        put(
            &mut leaves,
            StateRootCollectionKind::OrganismEdge,
            LogicalKeyV2::Pair(edge.cell_a, edge.cell_b),
            Vec::new(),
        )?;
    }

    // --- Careers (observation ledger persisted in the snapshot) ---
    if let Some(careers) = &scheduler.careers {
        let mut state = Encoder::with_capacity(12);
        state.write_u32(careers.capacity);
        state.write_u64(careers.evicted);
        put(
            &mut leaves,
            StateRootCollectionKind::CareerState,
            LogicalKeyV2::Singleton,
            state.into_bytes(),
        )?;
        for record in &careers.live {
            let mut enc = Encoder::with_capacity(128);
            enc.write_u8(0);
            record.encode_into(&mut enc);
            put(
                &mut leaves,
                StateRootCollectionKind::CareerRecord,
                LogicalKeyV2::Id(record.cell_id),
                enc.into_bytes(),
            )?;
        }
        for record in &careers.archived {
            let mut enc = Encoder::with_capacity(128);
            enc.write_u8(1);
            record.encode_into(&mut enc);
            put(
                &mut leaves,
                StateRootCollectionKind::CareerRecord,
                LogicalKeyV2::Id(record.cell_id),
                enc.into_bytes(),
            )?;
        }
    }

    // --- InstructionCounter (global + scoped u128 counters) ---
    let global_instructions = scheduler
        .long_state
        .as_ref()
        .map(|state| state.vm_instructions_u128)
        .unwrap_or(u128::from(scheduler.counters.vm_instructions));
    put(
        &mut leaves,
        StateRootCollectionKind::InstructionCounter,
        LogicalKeyV2::Pair(INSTRUCTION_SCOPE_GLOBAL, 0),
        global_instructions.to_le_bytes().to_vec(),
    )?;
    if let Some(long_state) = &scheduler.long_state {
        for entry in &long_state.cell_instructions {
            put(
                &mut leaves,
                StateRootCollectionKind::InstructionCounter,
                LogicalKeyV2::Pair(INSTRUCTION_SCOPE_CELL, entry.cell_id),
                entry.instructions.to_le_bytes().to_vec(),
            )?;
        }
    }

    Ok(leaves)
}

fn empty_leaves() -> LogicalLeaves {
    let mut leaves = BTreeMap::new();
    for kind in StateRootCollectionKind::ALL {
        leaves.insert(kind, BTreeMap::new());
    }
    leaves
}

pub(crate) fn put(
    leaves: &mut LogicalLeaves,
    kind: StateRootCollectionKind,
    key: LogicalKeyV2,
    value: Vec<u8>,
) -> Result<(), StateRootV2Error> {
    let collection = leaves
        .get_mut(&kind)
        .ok_or(StateRootV2Error::MissingCollection(kind.name()))?;
    if collection.insert(key, value).is_some() {
        return Err(StateRootV2Error::DuplicateKey {
            collection: kind.name(),
            key: key.to_hex(),
        });
    }
    Ok(())
}

fn canonicalize_snapshot(
    mut snapshot: WorldSnapshotV2,
) -> Result<WorldSnapshotV2, StateRootV2Error> {
    snapshot.cells.cells.sort_by_key(|cell| cell.id);
    snapshot.vm.states.sort_by_key(|state| state.cell_id);
    snapshot.bonds.bonds.sort_by_key(|bond| bond.bond_id);
    snapshot
        .fields
        .channels
        .sort_by_key(|channel| channel.channel_index);
    snapshot.genomes.entries.sort_by_key(|entry| entry.id);
    snapshot.rng.streams.sort_by_key(|stream| stream.stream_id);
    snapshot
        .lineage
        .records
        .sort_by_key(|record| record.event_id);
    for record in &mut snapshot.lineage.records {
        record.parent_genome_ids.sort_unstable();
        record
            .edges
            .sort_by_key(|edge| (edge.parent_genome_id, edge.child_genome_id, edge.edge_kind));
    }
    snapshot.physics.bodies.sort_by_key(|body| body.id);
    snapshot
        .organisms
        .components
        .sort_by_key(|component| component.id);
    for component in &mut snapshot.organisms.components {
        component.cells.sort_unstable();
        component.predecessors.sort_unstable();
    }
    snapshot
        .organisms
        .edges
        .sort_by_key(|edge| (edge.cell_a, edge.cell_b));

    let scheduler = &mut snapshot.scheduler;
    scheduler
        .pending_metabolic
        .sort_by_key(|pending| pending.cell_id);
    scheduler.divide_requests.sort_unstable();
    scheduler.obstructions.sort_by_key(|entry| entry.cell_id);
    scheduler.headings.sort_by_key(|heading| heading.cell_id);
    scheduler
        .pending_attach
        .sort_by_key(|attach| attach.cell_id);
    scheduler.pending_hgt.sort_by_key(|hgt| hgt.cell_id);
    if let Some(combat) = &mut scheduler.combat {
        combat
            .reinforcements
            .sort_by_key(|reinforcement| reinforcement.cell_id);
    }
    if let Some(surface) = &mut scheduler.surface {
        surface.markers.sort_by_key(|marker| marker.cell_id);
    }
    if let Some(transmission) = &mut scheduler.transmission {
        transmission
            .junctions
            .sort_by_key(|junction| junction.bond_id);
        for junction in &mut transmission.junctions {
            junction
                .a_to_b
                .pending
                .sort_by_key(|impulse| impulse.due_tick);
            junction
                .b_to_a
                .pending
                .sort_by_key(|impulse| impulse.due_tick);
        }
    }
    if let Some(action) = &mut scheduler.action_state {
        action
            .reservations
            .sort_by_key(|reservation| reservation.id);
    }
    if let Some(phenotype) = &mut scheduler.phenotype {
        phenotype.cells.sort_by_key(|cell| cell.cell_id);
    }
    if let Some(careers) = &mut scheduler.careers {
        careers.live.sort_by_key(|record| record.cell_id);
        careers.archived.sort_by_key(|record| {
            (
                record.death.map(|death| death.0).unwrap_or(u64::MAX),
                record.cell_id,
            )
        });
    }
    if let Some(long_state) = &mut scheduler.long_state {
        long_state
            .cell_instructions
            .sort_by_key(|entry| entry.cell_id);
    }

    snapshot
        .replay
        .sealed_segments
        .sort_by_key(|segment| segment.index);
    Ok(snapshot)
}

fn encode_extension_counters(scheduler: &SchedulerStateV2, enc: &mut Encoder) {
    if let Some(combat) = &scheduler.combat {
        enc.write_u64(combat.punctures);
        enc.write_u64(combat.digests);
        enc.write_u64(combat.reinforces);
        enc.write_u64(combat.toxin_excretions);
        enc.write_i64(combat.toxin_excreted_raw);
        enc.write_i64(combat.toxin_damage_raw);
        enc.write_i64(combat.damage_mitigated_raw);
        enc.write_i64(combat.puncture_energy_spent_raw);
        enc.write_i64(combat.digest_energy_spent_raw);
        enc.write_i64(combat.reinforce_energy_spent_raw);
        enc.write_i64(combat.toxin_excretion_energy_spent_raw);
    } else {
        for _ in 0..4 {
            enc.write_u64(0);
        }
        for _ in 0..7 {
            enc.write_i64(0);
        }
    }
    if let Some(surface) = &scheduler.surface {
        enc.write_u64(surface.surface_compatibility_rejections);
        enc.write_u64(surface.attach_surface_rejections);
        enc.write_u64(surface.exchange_surface_rejections);
        enc.write_u64(surface.immune_rejections);
    } else {
        for _ in 0..4 {
            enc.write_u64(0);
        }
    }
    if let Some(transmission) = &scheduler.transmission {
        enc.write_u64(transmission.transmission_emits);
        enc.write_u64(transmission.transmission_impulses_queued);
        enc.write_u64(transmission.transmission_impulses_delivered);
        enc.write_u64(transmission.transmission_impulses_dropped);
        enc.write_u64(transmission.transmission_fires);
        enc.write_u64(transmission.transmission_plasticity_updates);
        enc.write_u64(transmission.transmission_plasticity_strengthened);
        enc.write_u64(transmission.transmission_plasticity_weakened);
        enc.write_u64(transmission.transmission_rejections);
        enc.write_i64(transmission.transmission_energy_spent_raw);
        enc.write_u64(transmission.transmission_maintenance_charged);
        enc.write_i64(transmission.transmission_maintenance_energy_spent_raw);
        enc.write_i64(transmission.transmission_plasticity_energy_spent_raw);
    } else {
        for _ in 0..9 {
            enc.write_u64(0);
        }
        enc.write_i64(0);
        enc.write_u64(0);
        enc.write_i64(0);
        enc.write_i64(0);
    }
    if let Some(abiotic) = &scheduler.abiotic {
        enc.write_i64(abiotic.decomposition_processed_raw);
        enc.write_i64(abiotic.thermal_damage_raw);
        enc.write_u64(abiotic.metabolic_temperature_deferred);
    } else {
        enc.write_i64(0);
        enc.write_i64(0);
        enc.write_u64(0);
    }
    if let Some(mutation) = &scheduler.mutation {
        for count in mutation.mutation_kind_counts {
            enc.write_u64(count);
        }
        enc.write_u64(mutation.crossover_mutations);
        enc.write_i64(mutation.fidelity_energy_spent_raw);
    } else {
        for _ in 0..9 {
            enc.write_u64(0);
        }
        enc.write_u64(0);
        enc.write_i64(0);
    }
    if let Some(conjugation) = &scheduler.conjugation {
        enc.write_u64(conjugation.conjugation_crossovers);
        enc.write_i64(conjugation.conjugation_energy_spent_raw);
    } else {
        enc.write_u64(0);
        enc.write_i64(0);
    }
    if let Some(differentiation) = &scheduler.differentiation {
        enc.write_u64(differentiation.epigenome_inheritance_events);
        enc.write_u64(differentiation.epigenome_inheritance_marks);
        enc.write_i64(differentiation.epigenome_inheritance_energy_spent_raw);
        enc.write_u64(differentiation.oriented_divisions);
    } else {
        enc.write_u64(0);
        enc.write_u64(0);
        enc.write_i64(0);
        enc.write_u64(0);
    }
    if let Some(phenotype) = &scheduler.phenotype {
        enc.write_i64(phenotype.envelope_build_energy_spent_raw);
        enc.write_i64(phenotype.envelope_maint_paid_raw);
        enc.write_u64(phenotype.envelope_maint_unpaid_ticks);
        enc.write_u64(phenotype.envelope_thickness_degraded_q16);
        enc.write_i64(phenotype.envelope_repair_energy_spent_raw);
        enc.write_i64(phenotype.pigment_maint_paid_raw);
        enc.write_u64(phenotype.pigment_maint_unpaid_ticks);
        enc.write_i64(phenotype.photodamage_applied_raw);
        enc.write_i64(phenotype.toxin_damage_applied_raw);
        enc.write_u64(phenotype.puncture_attempts);
        enc.write_i64(phenotype.puncture_damage_applied_raw);
        enc.write_i64(phenotype.digest_damage_applied_raw);
    } else {
        for _ in 0..3 {
            enc.write_i64(0);
        }
        for _ in 0..2 {
            enc.write_u64(0);
        }
        enc.write_i64(0);
        enc.write_i64(0);
        enc.write_u64(0);
        enc.write_i64(0);
        enc.write_i64(0);
        enc.write_i64(0);
    }
}

fn write_bytes_u32(enc: &mut Encoder, bytes: &[u8]) -> Result<(), StateRootV2Error> {
    let len = u32::try_from(bytes.len()).map_err(|_| StateRootV2Error::LengthOverflow("bytes"))?;
    enc.write_u32(len);
    enc.write_raw(bytes);
    Ok(())
}

fn write_u64_vec(enc: &mut Encoder, values: &[u64]) -> Result<(), StateRootV2Error> {
    let len =
        u32::try_from(values.len()).map_err(|_| StateRootV2Error::LengthOverflow("u64_vec"))?;
    enc.write_u32(len);
    for value in values {
        enc.write_u64(*value);
    }
    Ok(())
}

fn write_opt_u64(enc: &mut Encoder, value: Option<u64>) {
    match value {
        Some(value) => {
            enc.write_option_tag(true);
            enc.write_u64(value);
        }
        None => enc.write_option_tag(false),
    }
}

fn write_opt_u8(enc: &mut Encoder, value: Option<u8>) {
    match value {
        Some(value) => {
            enc.write_option_tag(true);
            enc.write_u8(value);
        }
        None => enc.write_option_tag(false),
    }
}

fn encode_vm_state(state: &VmStateV2) -> Result<Vec<u8>, StateRootV2Error> {
    if state.registers.len() != crate::snapshot_v2::V2_VM_REGISTER_COUNT {
        return Err(StateRootV2Error::InvalidLogicalState(
            "vm register count mismatch".into(),
        ));
    }
    if state.memory.len() != crate::snapshot_v2::V2_VM_MEMORY_BYTES {
        return Err(StateRootV2Error::InvalidLogicalState(
            "vm memory length mismatch".into(),
        ));
    }
    if let Some(code) = state.last_fault
        && code > 4
    {
        return Err(StateRootV2Error::InvalidLogicalState(format!(
            "vm last_fault code {code} invalid"
        )));
    }
    let mut enc = Encoder::with_capacity(160);
    enc.write_u64(state.cell_id);
    enc.write_u32(state.registers.len() as u32);
    for register in &state.registers {
        enc.write_i32(*register);
    }
    write_bytes_u32(&mut enc, &state.memory)?;
    enc.write_u32(state.ip);
    enc.write_u16(state.active_gene);
    enc.write_i32(state.fuel);
    enc.write_bool(state.flags.eq);
    enc.write_bool(state.flags.lt);
    enc.write_bool(state.flags.gt);
    enc.write_u32(state.faults);
    match state.last_fault {
        Some(code) => {
            enc.write_option_tag(true);
            enc.write_u8(code);
        }
        None => enc.write_option_tag(false),
    }
    enc.write_bool(state.halted);
    let epi_len = u32::try_from(state.epigenome.len())
        .map_err(|_| StateRootV2Error::LengthOverflow("vm.epigenome"))?;
    enc.write_u32(epi_len);
    for active in &state.epigenome {
        enc.write_bool(*active);
    }
    enc.write_u64(state.tick);
    Ok(enc.into_bytes())
}

fn encode_bond(bond: &BondStateV2) -> Vec<u8> {
    let mut enc = Encoder::with_capacity(42);
    enc.write_u64(bond.bond_id);
    enc.write_u64(bond.cell_a);
    enc.write_u64(bond.cell_b);
    enc.write_u8(bond.slot_a);
    enc.write_u8(bond.slot_b);
    enc.write_i32(bond.rest_length_raw);
    enc.write_i32(bond.stiffness_raw);
    enc.write_i32(bond.damping_raw);
    enc.write_u32(bond.strain_ticks);
    enc.into_bytes()
}

fn encode_junction(junction: &JunctionStateV2) -> Result<Vec<u8>, StateRootV2Error> {
    let mut enc = Encoder::with_capacity(96);
    enc.write_u64(junction.bond_id);
    enc.write_i32(junction.weight_raw);
    enc.write_i32(junction.threshold_raw);
    enc.write_u32(junction.delay_ticks);
    enc.write_i32(junction.decay_rate_raw);
    encode_direction(
        &mut enc,
        junction.a_to_b.potential_raw,
        &junction.a_to_b.pending,
    )?;
    encode_direction(
        &mut enc,
        junction.b_to_a.potential_raw,
        &junction.b_to_a.pending,
    )?;
    Ok(enc.into_bytes())
}

fn encode_direction(
    enc: &mut Encoder,
    potential_raw: i32,
    pending: &[crate::snapshot_v2::TransmissionImpulseV2],
) -> Result<(), StateRootV2Error> {
    enc.write_i32(potential_raw);
    let count = u32::try_from(pending.len())
        .map_err(|_| StateRootV2Error::LengthOverflow("transmission.pending"))?;
    enc.write_u32(count);
    for impulse in pending {
        enc.write_u64(impulse.due_tick);
        enc.write_i32(impulse.amplitude_raw);
    }
    Ok(())
}

fn encode_lineage_record(record: &LineageRecordV2) -> Result<Vec<u8>, StateRootV2Error> {
    let mut enc = Encoder::with_capacity(128);
    enc.write_u64(record.event_id);
    enc.write_u64(record.genome_id);
    write_u64_vec(&mut enc, &record.parent_genome_ids)?;
    let edge_count = u32::try_from(record.edges.len())
        .map_err(|_| StateRootV2Error::LengthOverflow("lineage.edges"))?;
    enc.write_u32(edge_count);
    for edge in &record.edges {
        enc.write_u64(edge.parent_genome_id);
        enc.write_u64(edge.child_genome_id);
        enc.write_u8(edge.edge_kind);
    }
    write_bytes_u32(&mut enc, record.mutation_kind.as_bytes())?;
    enc.write_u64(record.tick);
    enc.write_u64(record.cell_id);
    enc.write_u64(record.lineage_id);
    enc.write_u32(record.birth_depth);
    enc.write_u8(record.fate);
    match record.genome_digest {
        Some(digest) => {
            enc.write_option_tag(true);
            enc.write_raw(&digest);
        }
        None => enc.write_option_tag(false),
    }
    Ok(enc.into_bytes())
}

fn encode_physics_body(body: &PhysicsBodyV2) -> Vec<u8> {
    let mut enc = Encoder::with_capacity(48);
    enc.write_u64(body.id);
    enc.write_i32(body.pos_x_raw);
    enc.write_i32(body.pos_y_raw);
    enc.write_i32(body.vel_x_raw);
    enc.write_i32(body.vel_y_raw);
    enc.write_i32(body.radius_raw);
    enc.write_i32(body.mass_raw);
    enc.write_bool(body.alive);
    enc.write_u32(body.remainders.pos_x);
    enc.write_u32(body.remainders.pos_y);
    enc.write_u32(body.remainders.vel_x);
    enc.write_u32(body.remainders.vel_y);
    enc.into_bytes()
}

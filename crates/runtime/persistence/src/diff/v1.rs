use std::collections::BTreeMap;

use vitagene_protocol::Digest;
use vitagene_protocol::dto::{
    AnalyticsSegmentV1, BondPageV1, CellPageV1, GenomeV1, JournalSegmentV1, LineageSegmentV1,
    PhysicsImpulseV1, RngStateV1, RngStreamV1, SchedulerStateV1, VmPageV1, WorldConfigV1,
};

use super::common::{
    CollectionAccumulator, diff_keyed_maps, diff_scalar_fields, push_bytes_field,
    push_generic_field, push_slice_field, summarize_value,
};
use super::{CollectionDiff, DiffCollection, DiffKey, DiffOptions, FieldChange};
use vitagene_protocol::WorldSnapshot;

pub(crate) fn diff_v1(
    left: &WorldSnapshot,
    right: &WorldSnapshot,
    options: DiffOptions,
) -> Vec<CollectionDiff> {
    vec![
        diff_world_config(left, right, options),
        diff_scheduler(left, right, options),
        diff_cells(left, right, options),
        diff_vm(left, right, options),
        diff_bonds(left, right, options),
        diff_fields(left, right, options),
        diff_genomes(left, right, options),
        diff_rng(left, right, options),
        diff_lineage(left, right, options),
        diff_physics(left, right, options),
        diff_evolution(left, right, options),
        diff_replay(left, right, options),
        diff_analytics(left, right, options),
    ]
}

fn singleton_result(
    collection: DiffCollection,
    options: DiffOptions,
    equal: bool,
    left_summary: impl FnOnce() -> String,
    right_summary: impl FnOnce() -> String,
    fields: Vec<FieldChange>,
) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(collection, options);
    if !fields.is_empty() {
        acc.push_modified(DiffKey::Section, fields);
    }
    acc.ensure_changed(equal, left_summary, right_summary);
    acc.finish()
}

fn ref_map<T>(map: &BTreeMap<DiffKey, T>) -> BTreeMap<DiffKey, &T> {
    map.iter()
        .map(|(key, value)| (key.clone(), value))
        .collect()
}

fn diff_world_config(
    left: &WorldSnapshot,
    right: &WorldSnapshot,
    options: DiffOptions,
) -> CollectionDiff {
    let fields = world_config_fields(&left.world_config, &right.world_config);
    singleton_result(
        DiffCollection::WorldConfig,
        options,
        left.world_config == right.world_config,
        || summarize_value(&left.world_config),
        || summarize_value(&right.world_config),
        fields,
    )
}

fn world_config_fields(left: &WorldConfigV1, right: &WorldConfigV1) -> Vec<FieldChange> {
    let mut out = Vec::new();
    diff_scalar_fields!(
        left,
        right,
        "",
        &mut out,
        [
            schema_version,
            world_id,
            seed,
            tick_rate_hz,
            chunk_size,
            width_chunks,
            height_chunks,
            topology,
            scenario_id,
            isa_version,
            ruleset_version,
            ruleset_hash,
            determinism_profile,
        ]
    );
    out
}

fn diff_scheduler(
    left: &WorldSnapshot,
    right: &WorldSnapshot,
    options: DiffOptions,
) -> CollectionDiff {
    let fields = scheduler_fields(&left.scheduler, &right.scheduler);
    singleton_result(
        DiffCollection::Scheduler,
        options,
        left.scheduler == right.scheduler,
        || summarize_value(&left.scheduler),
        || summarize_value(&right.scheduler),
        fields,
    )
}

fn scheduler_fields(left: &SchedulerStateV1, right: &SchedulerStateV1) -> Vec<FieldChange> {
    let mut out = Vec::new();
    diff_scalar_fields!(
        left,
        right,
        "",
        &mut out,
        [
            schema_version,
            tick,
            sim_time_q32_32,
            phase,
            next_cell_id,
            next_bond_id,
            next_organism_id,
            next_lineage_id,
            next_event_seq,
        ]
    );
    push_generic_field(
        &mut out,
        "accumulators",
        &left.accumulators,
        &right.accumulators,
    );
    push_generic_field(
        &mut out,
        "scheduled_events",
        &left.scheduled_events,
        &right.scheduled_events,
    );
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CellRow {
    pos_x_q16_16: i32,
    pos_y_q16_16: i32,
    vel_x_q16_16: i32,
    vel_y_q16_16: i32,
    orientation_q16_16: i32,
    age_ticks: u32,
    integrity_q16_16: i32,
    energy_q16_16: i32,
    resources_q16_16: i32,
    phenotype_q16_16: i32,
    genome_digest: Digest,
}

fn cell_rows(pages: &[CellPageV1]) -> BTreeMap<DiffKey, CellRow> {
    let mut out = BTreeMap::new();
    for page in pages {
        for (index, id) in page.ids.iter().enumerate() {
            out.insert(
                DiffKey::Cell(*id),
                CellRow {
                    pos_x_q16_16: page.pos_x_q16_16[index],
                    pos_y_q16_16: page.pos_y_q16_16[index],
                    vel_x_q16_16: page.vel_x_q16_16[index],
                    vel_y_q16_16: page.vel_y_q16_16[index],
                    orientation_q16_16: page.orientation_q16_16[index],
                    age_ticks: page.age_ticks[index],
                    integrity_q16_16: page.integrity_q16_16[index],
                    energy_q16_16: page.energy_q16_16[index],
                    resources_q16_16: page.resources_q16_16[index],
                    phenotype_q16_16: page.phenotype_q16_16[index],
                    genome_digest: page.genome_digests[index],
                },
            );
        }
    }
    out
}

fn diff_cells(left: &WorldSnapshot, right: &WorldSnapshot, options: DiffOptions) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(DiffCollection::Cells, options);
    let left_rows = cell_rows(&left.cell_pages);
    let right_rows = cell_rows(&right.cell_pages);
    let left_refs = ref_map(&left_rows);
    let right_refs = ref_map(&right_rows);
    diff_keyed_maps(&mut acc, &left_refs, &right_refs, |left, right| {
        let mut out = Vec::new();
        diff_scalar_fields!(
            left,
            right,
            "",
            &mut out,
            [
                pos_x_q16_16,
                pos_y_q16_16,
                vel_x_q16_16,
                vel_y_q16_16,
                orientation_q16_16,
                age_ticks,
                integrity_q16_16,
                energy_q16_16,
                resources_q16_16,
                phenotype_q16_16,
                genome_digest,
            ]
        );
        out
    });
    acc.ensure_changed(
        left.cell_pages == right.cell_pages,
        || summarize_value(&left.cell_pages),
        || summarize_value(&right.cell_pages),
    );
    acc.finish()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct VmRow<'a> {
    ip: u32,
    active_gene: u32,
    exec_state: u32,
    fuel_q16_16: i32,
    timers: u32,
    memory: &'a [u8],
    epigenome: &'a [u8],
}

fn vm_rows(pages: &[VmPageV1]) -> BTreeMap<DiffKey, VmRow<'_>> {
    let mut out = BTreeMap::new();
    for page in pages {
        for (index, id) in page.ids.iter().enumerate() {
            out.insert(
                DiffKey::VmState(*id),
                VmRow {
                    ip: page.ip[index],
                    active_gene: page.active_gene[index],
                    exec_state: page.exec_state[index],
                    fuel_q16_16: page.fuel_q16_16[index],
                    timers: page.timers[index],
                    memory: &page.memory[index],
                    epigenome: &page.epigenome[index],
                },
            );
        }
    }
    out
}

fn diff_vm(left: &WorldSnapshot, right: &WorldSnapshot, options: DiffOptions) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(DiffCollection::Vm, options);
    let left_rows = vm_rows(&left.vm_pages);
    let right_rows = vm_rows(&right.vm_pages);
    let left_refs = ref_map(&left_rows);
    let right_refs = ref_map(&right_rows);
    diff_keyed_maps(&mut acc, &left_refs, &right_refs, |left, right| {
        let mut out = Vec::new();
        diff_scalar_fields!(
            left,
            right,
            "",
            &mut out,
            [ip, active_gene, exec_state, fuel_q16_16, timers]
        );
        push_bytes_field(&mut out, "memory", left.memory, right.memory);
        push_bytes_field(&mut out, "epigenome", left.epigenome, right.epigenome);
        out
    });
    acc.ensure_changed(
        left.vm_pages == right.vm_pages,
        || summarize_value(&left.vm_pages),
        || summarize_value(&right.vm_pages),
    );
    acc.finish()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BondRow {
    cell_a: u64,
    cell_b: u64,
    rest_length_q16_16: i32,
    stiffness_q16_16: i32,
    transport_state: u16,
    pending_signals: u32,
    flags: u16,
}

fn bond_rows(pages: &[BondPageV1]) -> BTreeMap<DiffKey, BondRow> {
    let mut out = BTreeMap::new();
    for page in pages {
        for (index, id) in page.ids.iter().enumerate() {
            out.insert(
                DiffKey::Bond(*id),
                BondRow {
                    cell_a: page.cell_a[index],
                    cell_b: page.cell_b[index],
                    rest_length_q16_16: page.rest_length_q16_16[index],
                    stiffness_q16_16: page.stiffness_q16_16[index],
                    transport_state: page.transport_state[index],
                    pending_signals: page.pending_signals[index],
                    flags: page.flags[index],
                },
            );
        }
    }
    out
}

fn diff_bonds(left: &WorldSnapshot, right: &WorldSnapshot, options: DiffOptions) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(DiffCollection::Bonds, options);
    let left_rows = bond_rows(&left.bond_pages);
    let right_rows = bond_rows(&right.bond_pages);
    let left_refs = ref_map(&left_rows);
    let right_refs = ref_map(&right_rows);
    diff_keyed_maps(&mut acc, &left_refs, &right_refs, |left, right| {
        let mut out = Vec::new();
        diff_scalar_fields!(
            left,
            right,
            "",
            &mut out,
            [
                cell_a,
                cell_b,
                rest_length_q16_16,
                stiffness_q16_16,
                transport_state,
                pending_signals,
                flags,
            ]
        );
        out
    });
    acc.ensure_changed(
        left.bond_pages == right.bond_pages,
        || summarize_value(&left.bond_pages),
        || summarize_value(&right.bond_pages),
    );
    acc.finish()
}

fn diff_fields(
    left: &WorldSnapshot,
    right: &WorldSnapshot,
    options: DiffOptions,
) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(DiffCollection::Fields, options);
    let left_map: BTreeMap<DiffKey, &vitagene_protocol::dto::FieldTileV1> = left
        .field_tiles
        .iter()
        .map(|tile| {
            (
                DiffKey::FieldTile {
                    field_id: tile.field_id,
                    layer: tile.layer,
                    chunk_x: tile.chunk_x,
                    chunk_y: tile.chunk_y,
                },
                tile,
            )
        })
        .collect();
    let right_map: BTreeMap<DiffKey, &vitagene_protocol::dto::FieldTileV1> = right
        .field_tiles
        .iter()
        .map(|tile| {
            (
                DiffKey::FieldTile {
                    field_id: tile.field_id,
                    layer: tile.layer,
                    chunk_x: tile.chunk_x,
                    chunk_y: tile.chunk_y,
                },
                tile,
            )
        })
        .collect();
    diff_keyed_maps(&mut acc, &left_map, &right_map, |left, right| {
        let mut out = Vec::new();
        diff_scalar_fields!(left, right, "", &mut out, [schema_version]);
        push_slice_field(
            &mut out,
            "values_q16_16",
            &left.values_q16_16,
            &right.values_q16_16,
        );
        out
    });
    acc.ensure_changed(
        left.field_tiles == right.field_tiles,
        || summarize_value(&left.field_tiles),
        || summarize_value(&right.field_tiles),
    );
    acc.finish()
}

fn genome_digest(genome: &GenomeV1) -> Digest {
    Digest::from_bytes(*blake3::hash(&genome.genome_bytes).as_bytes())
}

fn genome_rows(genomes: &[GenomeV1]) -> BTreeMap<DiffKey, &GenomeV1> {
    genomes
        .iter()
        .map(|genome| (DiffKey::GenomeDigest(genome_digest(genome)), genome))
        .collect()
}

fn diff_genomes(
    left: &WorldSnapshot,
    right: &WorldSnapshot,
    options: DiffOptions,
) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(DiffCollection::Genomes, options);
    let left_map = genome_rows(&left.genomes);
    let right_map = genome_rows(&right.genomes);
    diff_keyed_maps(&mut acc, &left_map, &right_map, |left, right| {
        let mut out = Vec::new();
        diff_scalar_fields!(left, right, "", &mut out, [schema_version, isa_version]);
        push_bytes_field(
            &mut out,
            "genome_bytes",
            &left.genome_bytes,
            &right.genome_bytes,
        );
        out
    });
    acc.ensure_changed(
        left.genomes == right.genomes,
        || summarize_value(&left.genomes),
        || summarize_value(&right.genomes),
    );
    acc.finish()
}

fn diff_rng(left: &WorldSnapshot, right: &WorldSnapshot, options: DiffOptions) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(DiffCollection::Rng, options);
    rng_metadata(&mut acc, &left.rng_state, &right.rng_state);
    let left_map: BTreeMap<DiffKey, &RngStreamV1> = left
        .rng_state
        .streams
        .iter()
        .map(|stream| (DiffKey::RngStream(stream.stream_id), stream))
        .collect();
    let right_map: BTreeMap<DiffKey, &RngStreamV1> = right
        .rng_state
        .streams
        .iter()
        .map(|stream| (DiffKey::RngStream(stream.stream_id), stream))
        .collect();
    diff_keyed_maps(&mut acc, &left_map, &right_map, |left, right| {
        let mut out = Vec::new();
        diff_scalar_fields!(left, right, "", &mut out, [state, counter]);
        out
    });
    acc.ensure_changed(
        left.rng_state == right.rng_state,
        || summarize_value(&left.rng_state),
        || summarize_value(&right.rng_state),
    );
    acc.finish()
}

fn rng_metadata(acc: &mut CollectionAccumulator, left: &RngStateV1, right: &RngStateV1) {
    if left.schema_version != right.schema_version {
        acc.metadata_field(
            "schema_version",
            left.schema_version.to_string(),
            right.schema_version.to_string(),
        );
    }
    if left.algorithm_id != right.algorithm_id {
        acc.metadata_field(
            "algorithm_id",
            left.algorithm_id.to_string(),
            right.algorithm_id.to_string(),
        );
    }
    if left.algorithm_version != right.algorithm_version {
        acc.metadata_field(
            "algorithm_version",
            left.algorithm_version.to_string(),
            right.algorithm_version.to_string(),
        );
    }
}

fn diff_lineage(
    left: &WorldSnapshot,
    right: &WorldSnapshot,
    options: DiffOptions,
) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(DiffCollection::Lineage, options);
    let left_map: BTreeMap<DiffKey, &LineageSegmentV1> = left
        .lineage_segments
        .iter()
        .map(|segment| (DiffKey::LineageSegment(segment.segment_id), segment))
        .collect();
    let right_map: BTreeMap<DiffKey, &LineageSegmentV1> = right
        .lineage_segments
        .iter()
        .map(|segment| (DiffKey::LineageSegment(segment.segment_id), segment))
        .collect();
    diff_keyed_maps(&mut acc, &left_map, &right_map, |left, right| {
        let mut out = Vec::new();
        diff_scalar_fields!(left, right, "", &mut out, [schema_version, sealed]);
        push_generic_field(&mut out, "records", &left.records, &right.records);
        out
    });
    acc.ensure_changed(
        left.lineage_segments == right.lineage_segments,
        || summarize_value(&left.lineage_segments),
        || summarize_value(&right.lineage_segments),
    );
    acc.finish()
}

fn diff_physics(
    left: &WorldSnapshot,
    right: &WorldSnapshot,
    options: DiffOptions,
) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(DiffCollection::Physics, options);
    if left.physics_state.schema_version != right.physics_state.schema_version {
        acc.metadata_field(
            "schema_version",
            left.physics_state.schema_version.to_string(),
            right.physics_state.schema_version.to_string(),
        );
    }
    if left.physics_state.solver_version != right.physics_state.solver_version {
        acc.metadata_field(
            "solver_version",
            left.physics_state.solver_version.to_string(),
            right.physics_state.solver_version.to_string(),
        );
    }
    let left_map: BTreeMap<DiffKey, &PhysicsImpulseV1> = left
        .physics_state
        .warm_start_impulses
        .iter()
        .map(|impulse| (DiffKey::PhysicsImpulse(impulse.bond_id), impulse))
        .collect();
    let right_map: BTreeMap<DiffKey, &PhysicsImpulseV1> = right
        .physics_state
        .warm_start_impulses
        .iter()
        .map(|impulse| (DiffKey::PhysicsImpulse(impulse.bond_id), impulse))
        .collect();
    diff_keyed_maps(&mut acc, &left_map, &right_map, |left, right| {
        let mut out = Vec::new();
        diff_scalar_fields!(
            left,
            right,
            "",
            &mut out,
            [normal_impulse_q16_16, tangent_impulse_q16_16]
        );
        out
    });
    acc.ensure_changed(
        left.physics_state == right.physics_state,
        || summarize_value(&left.physics_state),
        || summarize_value(&right.physics_state),
    );
    acc.finish()
}

fn diff_evolution(
    left: &WorldSnapshot,
    right: &WorldSnapshot,
    options: DiffOptions,
) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(DiffCollection::Evolution, options);
    if left.evolution_state.schema_version != right.evolution_state.schema_version {
        acc.metadata_field(
            "schema_version",
            left.evolution_state.schema_version.to_string(),
            right.evolution_state.schema_version.to_string(),
        );
    }
    if left.evolution_state.median_depth_high_water_q16_16
        != right.evolution_state.median_depth_high_water_q16_16
    {
        acc.metadata_field(
            "median_depth_high_water_q16_16",
            summarize_value(&left.evolution_state.median_depth_high_water_q16_16),
            summarize_value(&right.evolution_state.median_depth_high_water_q16_16),
        );
    }
    if left.evolution_state.max_depth_high_water != right.evolution_state.max_depth_high_water {
        acc.metadata_field(
            "max_depth_high_water",
            left.evolution_state.max_depth_high_water.to_string(),
            right.evolution_state.max_depth_high_water.to_string(),
        );
    }
    let left_map: BTreeMap<DiffKey, &vitagene_protocol::dto::MilestoneDetectorV1> = left
        .evolution_state
        .detectors
        .iter()
        .map(|detector| (DiffKey::Detector(detector.detector_id), detector))
        .collect();
    let right_map: BTreeMap<DiffKey, &vitagene_protocol::dto::MilestoneDetectorV1> = right
        .evolution_state
        .detectors
        .iter()
        .map(|detector| (DiffKey::Detector(detector.detector_id), detector))
        .collect();
    diff_keyed_maps(&mut acc, &left_map, &right_map, |left, right| {
        let mut out = Vec::new();
        diff_scalar_fields!(
            left,
            right,
            "",
            &mut out,
            [
                armed,
                last_fired_tick,
                observed_peak_q16_16,
                cooldown_until_tick,
            ]
        );
        out
    });
    acc.ensure_changed(
        left.evolution_state == right.evolution_state,
        || summarize_value(&left.evolution_state),
        || summarize_value(&right.evolution_state),
    );
    acc.finish()
}

fn diff_replay(
    left: &WorldSnapshot,
    right: &WorldSnapshot,
    options: DiffOptions,
) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(DiffCollection::Replay, options);
    let left_map: BTreeMap<DiffKey, &JournalSegmentV1> = left
        .journal_segments
        .iter()
        .map(|segment| (DiffKey::JournalSegment(segment.segment_id), segment))
        .collect();
    let right_map: BTreeMap<DiffKey, &JournalSegmentV1> = right
        .journal_segments
        .iter()
        .map(|segment| (DiffKey::JournalSegment(segment.segment_id), segment))
        .collect();
    diff_keyed_maps(&mut acc, &left_map, &right_map, |left, right| {
        let mut out = Vec::new();
        diff_scalar_fields!(
            left,
            right,
            "",
            &mut out,
            [schema_version, sealed, first_sequence]
        );
        push_generic_field(&mut out, "records", &left.records, &right.records);
        out
    });
    acc.ensure_changed(
        left.journal_segments == right.journal_segments,
        || summarize_value(&left.journal_segments),
        || summarize_value(&right.journal_segments),
    );
    acc.finish()
}

fn diff_analytics(
    left: &WorldSnapshot,
    right: &WorldSnapshot,
    options: DiffOptions,
) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(DiffCollection::Analytics, options);
    let left_map: BTreeMap<DiffKey, &AnalyticsSegmentV1> = left
        .analytics_segments
        .iter()
        .map(|segment| (DiffKey::AnalyticsSegment(segment.segment_id), segment))
        .collect();
    let right_map: BTreeMap<DiffKey, &AnalyticsSegmentV1> = right
        .analytics_segments
        .iter()
        .map(|segment| (DiffKey::AnalyticsSegment(segment.segment_id), segment))
        .collect();
    diff_keyed_maps(&mut acc, &left_map, &right_map, |left, right| {
        let mut out = Vec::new();
        diff_scalar_fields!(left, right, "", &mut out, [schema_version]);
        push_bytes_field(&mut out, "payload", &left.payload, &right.payload);
        out
    });
    acc.ensure_changed(
        left.analytics_segments == right.analytics_segments,
        || summarize_value(&left.analytics_segments),
        || summarize_value(&right.analytics_segments),
    );
    acc.finish()
}

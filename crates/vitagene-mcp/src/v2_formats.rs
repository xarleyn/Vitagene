//! Stable JSON rendering for v2.1 read-only query result DTOs.
//!
//! Conventions:
//! - identifiers (world/branch/checkpoint/digest) are lowercase hex strings;
//! - byte buffers (`memory`, `epigenome`) and opaque cursors are lowercase hex;
//! - protocol enums are permanent registry names (for example `"Light"`);
//! - integer/Q16.16 values stay raw integers (no float conversion);
//! - optional fields are explicit JSON `null`, never omitted.

use serde_json::{Value, json};
use vitagene_protocol::sim::{TraceMemoryDeltaV1, TraceRegisterDeltaV1};
use vitagene_protocol::sim_v2_queries::{
    ActionIntentPayloadV1, AnalyticsFieldTotalV1, AnalyticsSampleV1, AnalyticsViewV1,
    BranchSummaryV1, BranchesViewV1, CellVmViewV1, CooldownEntryV1, CrashDetectorStateV1,
    CrashSampleV1, DetectorStateV1, EmittedCountEntryV1, ExtinctionDetectorStateV1,
    FieldCatalogEntryV1, FieldTileDataV1, FieldTilesResultV1, GenerationDetectorStateV1,
    LineageEventPayloadV1, LineageEventV1, LineageHighWaterV1, LineageNodeV1,
    LineageNoveltyStreakV1, LineageThresholdV1, LineageViewV1, MilestoneEventV1,
    MilestoneMetricsV1, MilestoneReasonV1, MilestonesResultV1, MulticellularDetectorStateV1,
    MulticellularStreakV1, NewLineageDetectorStateV1, OrganismViewV1, TraceEntryV2, TracePageV2,
    WorldMetadataViewV1,
};

use crate::formats::{genome_ref_json, hex_encode};

fn cursor_json(cursor: &Option<Vec<u8>>) -> Value {
    match cursor {
        Some(bytes) => Value::String(hex_encode(bytes)),
        None => Value::Null,
    }
}

fn field_catalog_json(entry: &FieldCatalogEntryV1) -> Value {
    json!({
        "field_id": entry.field_id,
        "layer": entry.layer,
        "channel": entry.channel.name(),
        "units": entry.units,
        "scale": entry.scale.name(),
        "derived": entry.derived,
        "opacity_q16_16": entry.opacity_q16_16,
        "range_min_q16_16": entry.range_min_q16_16,
        "range_max_q16_16": entry.range_max_q16_16,
    })
}

fn field_tile_json(tile: &FieldTileDataV1) -> Value {
    json!({
        "chunk_x": tile.chunk_x,
        "chunk_y": tile.chunk_y,
        "values_q16_16": tile.values_q16_16,
    })
}

pub fn cell_vm_json(view: &CellVmViewV1) -> Value {
    json!({
        "cell_id": view.cell_id,
        "vm_tick": view.vm_tick,
        "ip": view.ip,
        "active_gene": view.active_gene,
        "halted": view.halted,
        "stop_reason": view.stop_reason.map(|reason| reason.name()),
        "flags": view.flags,
        "registers": view.registers,
        "memory_hex": hex_encode(&view.memory),
        "fuel_q16_16": view.fuel_q16_16,
        "faults": view.faults,
        "last_fault": view.last_fault.map(|fault| fault.name()),
        "gene_count": view.gene_count,
        "gene_states": view.gene_states.iter().map(|state| state.name()).collect::<Vec<_>>(),
        "promoter_reasons": view.promoter_reasons.iter().map(|reason| reason.name()).collect::<Vec<_>>(),
        "epigenome_hex": hex_encode(&view.epigenome),
    })
}

pub fn field_tiles_json(result: &FieldTilesResultV1) -> Value {
    json!({
        "field_id": result.field_id,
        "layer": result.layer,
        "channel": result.channel.name(),
        "units": result.units,
        "scale": result.scale.name(),
        "derived": result.derived,
        "opacity_q16_16": result.opacity_q16_16,
        "range_min_q16_16": result.range_min_q16_16,
        "range_max_q16_16": result.range_max_q16_16,
        "tile_width": result.tile_width,
        "tile_height": result.tile_height,
        "tile_count": result.tiles.len(),
        "tiles": result.tiles.iter().map(field_tile_json).collect::<Vec<_>>(),
        "catalog": result.catalog.iter().map(field_catalog_json).collect::<Vec<_>>(),
        "next_cursor": cursor_json(&result.next_cursor),
    })
}

pub fn organism_json(result: &OrganismViewV1) -> Value {
    json!({
        "anchor_cell_id": result.anchor_cell_id,
        "organism_id": result.organism_id,
        "component_cell_count": result.component_cell_count,
        "cell_count": result.cell_ids.len(),
        "cell_ids": result.cell_ids,
        "next_cursor": cursor_json(&result.next_cursor),
    })
}

fn lineage_node_json(node: &LineageNodeV1) -> Value {
    json!({
        "lineage_id": node.lineage_id,
        "parent_lineage_id": node.parent_lineage_id,
        "birth_tick": node.birth_tick,
        "birth_depth": node.birth_depth,
        "genome_digest": node.genome_digest.to_hex(),
        "mutation_count": node.mutation_count,
    })
}

fn lineage_payload_json(payload: &LineageEventPayloadV1) -> Value {
    match payload {
        LineageEventPayloadV1::Birth {
            lineage_id,
            cell_id,
            parent_lineage_id,
            genome,
        } => json!({
            "kind": "Birth",
            "lineage_id": lineage_id,
            "cell_id": cell_id,
            "parent_lineage_id": parent_lineage_id,
            "genome": genome_ref_json(genome),
        }),
        LineageEventPayloadV1::Division {
            parent_cell_id,
            child_cell_id,
            parent_lineage_id,
            child_lineage_id,
            genome,
        } => json!({
            "kind": "Division",
            "parent_cell_id": parent_cell_id,
            "child_cell_id": child_cell_id,
            "parent_lineage_id": parent_lineage_id,
            "child_lineage_id": child_lineage_id,
            "genome": genome_ref_json(genome),
        }),
        LineageEventPayloadV1::Death {
            lineage_id,
            cell_id,
        } => json!({
            "kind": "Death",
            "lineage_id": lineage_id,
            "cell_id": cell_id,
        }),
        LineageEventPayloadV1::Mutation {
            lineage_id,
            cell_id,
            from_genome,
            to_genome,
        } => json!({
            "kind": "Mutation",
            "lineage_id": lineage_id,
            "cell_id": cell_id,
            "from_genome": genome_ref_json(from_genome),
            "to_genome": genome_ref_json(to_genome),
        }),
        LineageEventPayloadV1::HorizontalTransfer {
            donor_lineage_id,
            recipient_lineage_id,
            recipient_cell_id,
            genome,
        } => json!({
            "kind": "HorizontalTransfer",
            "donor_lineage_id": donor_lineage_id,
            "recipient_lineage_id": recipient_lineage_id,
            "recipient_cell_id": recipient_cell_id,
            "genome": genome_ref_json(genome),
        }),
    }
}

fn lineage_event_json(event: &LineageEventV1) -> Value {
    json!({
        "sequence": event.sequence,
        "tick": event.tick,
        "kind": event.payload.kind().name(),
        "payload": lineage_payload_json(&event.payload),
    })
}

pub fn lineage_json(result: &LineageViewV1) -> Value {
    json!({
        "start_lineage_id": result.start_lineage_id,
        "node_count": result.nodes.len(),
        "nodes": result.nodes.iter().map(lineage_node_json).collect::<Vec<_>>(),
        "event_count": result.events.len(),
        "events": result.events.iter().map(lineage_event_json).collect::<Vec<_>>(),
        "next_cursor": cursor_json(&result.next_cursor),
    })
}

fn analytics_field_total_json(total: &AnalyticsFieldTotalV1) -> Value {
    json!({
        "field_id": total.field_id,
        "total_q16_16": total.total_q16_16,
    })
}

fn analytics_sample_json(sample: &AnalyticsSampleV1) -> Value {
    json!({
        "tick": sample.tick,
        "cell_count": sample.cell_count,
        "organism_count": sample.organism_count,
        "unique_genomes": sample.unique_genomes,
        "median_birth_depth_q16_16": sample.median_birth_depth_q16_16,
        "median_birth_depth_x2": sample.median_birth_depth_x2,
        "p95_birth_depth_q16_16": sample.p95_birth_depth_q16_16,
        "max_birth_depth": sample.max_birth_depth,
        "mean_energy_q16_16": sample.mean_energy_q16_16,
        "median_energy_q16_16": sample.median_energy_q16_16,
        "mean_age_ticks": sample.mean_age_ticks,
        "diversity_q16_16": sample.diversity_q16_16,
        "gini_simpson_q16_16": sample.gini_simpson_q16_16,
        "shannon_entropy_q16_16": sample.shannon_entropy_q16_16,
        "effective_genomes_q16_16": sample.effective_genomes_q16_16,
        "largest_organism_size": sample.largest_organism_size,
        "mean_organism_size_q16_16": sample.mean_organism_size_q16_16,
        "field_totals": sample.field_totals.iter().map(analytics_field_total_json).collect::<Vec<_>>(),
    })
}

pub fn analytics_json(result: &AnalyticsViewV1) -> Value {
    json!({
        "from_tick": result.from_tick,
        "to_tick": result.to_tick,
        "sample_count": result.samples.len(),
        "truncated": result.truncated,
        "samples": result.samples.iter().map(analytics_sample_json).collect::<Vec<_>>(),
    })
}

fn milestone_reason_json(reason: &MilestoneReasonV1) -> Value {
    let mut map = match reason {
        MilestoneReasonV1::GenerationThreshold {
            threshold,
            median_birth_depth_q16_16,
            lineage_id,
        } => json!({
            "kind": "GenerationThreshold",
            "category": "Generation",
            "threshold": threshold,
            "median_birth_depth_q16_16": median_birth_depth_q16_16,
            "lineage_id": lineage_id,
        }),
        MilestoneReasonV1::PopulationCrash {
            baseline,
            population,
            drop_percent,
        } => json!({
            "kind": "PopulationCrash",
            "category": "PopulationCrash",
            "baseline": baseline,
            "population": population,
            "drop_percent": drop_percent,
        }),
        MilestoneReasonV1::Extinction { last_population } => json!({
            "kind": "Extinction",
            "category": "Extinction",
            "last_population": last_population,
        }),
        MilestoneReasonV1::FirstStableMulticellularLineage {
            organism_id,
            cell_count,
            sustained_ticks,
            reproduced,
        } => json!({
            "kind": "FirstStableMulticellularLineage",
            "category": "Multicellular",
            "organism_id": organism_id,
            "cell_count": cell_count,
            "sustained_ticks": sustained_ticks,
            "reproduced": reproduced,
        }),
        MilestoneReasonV1::NewLineage {
            lineage_id,
            novelty_q16_16,
            sustained_ticks,
        } => json!({
            "kind": "NewLineage",
            "category": "NewLineage",
            "lineage_id": lineage_id,
            "novelty_q16_16": novelty_q16_16,
            "sustained_ticks": sustained_ticks,
        }),
    };
    if let Value::Object(obj) = &mut map {
        obj.insert("kind_id".to_owned(), json!(reason.kind().as_u16()));
        obj.insert("category_id".to_owned(), json!(reason.category().as_u16()));
    }
    map
}

fn milestone_metrics_json(metrics: &MilestoneMetricsV1) -> Value {
    json!({
        "population": metrics.population,
        "baseline_population": metrics.baseline_population,
        "median_birth_depth_q16_16": metrics.median_birth_depth_q16_16,
        "median_birth_depth_x2": metrics.median_birth_depth_x2,
        "max_birth_depth": metrics.max_birth_depth,
        "generation_threshold": metrics.generation_threshold,
        "organism_id": metrics.organism_id,
        "organism_cell_count": metrics.organism_cell_count,
        "lineage_id": metrics.lineage_id,
        "lineage_distance_q16_16": metrics.lineage_distance_q16_16,
        "living_descendants": metrics.living_descendants,
        "vertical_transmissions": metrics.vertical_transmissions,
    })
}

fn milestone_event_json(event: &MilestoneEventV1) -> Value {
    json!({
        "sequence": event.sequence,
        "tick": event.tick,
        "reasons": event.reasons.iter().map(milestone_reason_json).collect::<Vec<_>>(),
        "metrics": milestone_metrics_json(&event.metrics),
    })
}

fn lineage_high_water_json(entry: &LineageHighWaterV1) -> Value {
    json!({
        "lineage_id": entry.lineage_id,
        "high_water_q16_16": entry.high_water_q16_16,
    })
}

fn lineage_threshold_json(entry: &LineageThresholdV1) -> Value {
    json!({
        "lineage_id": entry.lineage_id,
        "threshold": entry.threshold,
    })
}

fn generation_state_json(state: &GenerationDetectorStateV1) -> Value {
    json!({
        "overall_high_water_q16_16": state.overall_high_water_q16_16,
        "overall_high_water_x2": state.overall_high_water_x2,
        "per_lineage_high_water": state.per_lineage_high_water.iter().map(lineage_high_water_json).collect::<Vec<_>>(),
        "next_generation_threshold": state.next_generation_threshold,
        "highest_threshold_emitted": state.highest_threshold_emitted,
        "per_lineage_next_threshold": state.per_lineage_next_threshold.iter().map(lineage_threshold_json).collect::<Vec<_>>(),
        "per_lineage_highest_threshold_emitted": state.per_lineage_highest_threshold_emitted.iter().map(lineage_threshold_json).collect::<Vec<_>>(),
    })
}

fn crash_sample_json(sample: &CrashSampleV1) -> Value {
    json!({
        "tick": sample.tick,
        "population": sample.population,
    })
}

fn crash_state_json(state: &CrashDetectorStateV1) -> Value {
    json!({
        "samples": state.samples.iter().map(crash_sample_json).collect::<Vec<_>>(),
        "armed": state.armed,
        "saved_baseline": state.saved_baseline,
        "rearm_streak": state.rearm_streak,
        "cooldown_until_tick": state.cooldown_until_tick,
        "last_trigger_tick": state.last_trigger_tick,
        "last_sample_tick": state.last_sample_tick,
        "highest_population": state.highest_population,
    })
}

fn extinction_state_json(state: &ExtinctionDetectorStateV1) -> Value {
    json!({
        "seen_life": state.seen_life,
        "emitted": state.emitted,
        "last_nonzero_population": state.last_nonzero_population,
        "previous_positive": state.previous_positive,
    })
}

fn multicellular_streak_json(streak: &MulticellularStreakV1) -> Value {
    json!({
        "organism_id": streak.organism_id,
        "start_tick": streak.start_tick,
        "last_tick": streak.last_tick,
        "reproduced": streak.reproduced,
        "max_cell_count": streak.max_cell_count,
    })
}

fn multicellular_state_json(state: &MulticellularDetectorStateV1) -> Value {
    json!({
        "emitted": state.emitted,
        "streaks": state.streaks.iter().map(multicellular_streak_json).collect::<Vec<_>>(),
    })
}

fn novelty_streak_json(streak: &LineageNoveltyStreakV1) -> Value {
    json!({
        "lineage_id": streak.lineage_id,
        "start_tick": streak.start_tick,
        "last_tick": streak.last_tick,
        "novelty_q16_16": streak.novelty_q16_16,
    })
}

fn new_lineage_state_json(state: &NewLineageDetectorStateV1) -> Value {
    json!({
        "emitted_lineages": state.emitted_lineages,
        "streaks": state.streaks.iter().map(novelty_streak_json).collect::<Vec<_>>(),
    })
}

fn cooldown_json(entry: &CooldownEntryV1) -> Value {
    json!({
        "category": entry.category.name(),
        "category_id": entry.category.as_u16(),
        "last_emitted_tick": entry.last_emitted_tick,
    })
}

fn emitted_count_json(entry: &EmittedCountEntryV1) -> Value {
    json!({
        "category": entry.category.name(),
        "category_id": entry.category.as_u16(),
        "count": entry.count,
    })
}

pub fn detector_state_json(state: &DetectorStateV1) -> Value {
    json!({
        "schema_version": state.schema_version,
        "generation": generation_state_json(&state.generation),
        "crash": crash_state_json(&state.crash),
        "extinction": extinction_state_json(&state.extinction),
        "multicellular": multicellular_state_json(&state.multicellular),
        "new_lineage": new_lineage_state_json(&state.new_lineage),
        "cooldowns": state.cooldowns.iter().map(cooldown_json).collect::<Vec<_>>(),
        "emitted_counts": state.emitted_counts.iter().map(emitted_count_json).collect::<Vec<_>>(),
    })
}

pub fn milestones_json(result: &MilestonesResultV1) -> Value {
    json!({
        "event_count": result.events.len(),
        "events": result.events.iter().map(milestone_event_json).collect::<Vec<_>>(),
        "detector_state": result.detector_state.as_ref().map(detector_state_json),
        "next_cursor": cursor_json(&result.next_cursor),
    })
}

fn world_metadata_json(world: &WorldMetadataViewV1) -> Value {
    json!({
        "world_id": world.world_id.to_hex(),
        "seed": world.seed,
        "tick_rate_hz": world.tick_rate_hz,
        "chunk_size": world.chunk_size,
        "width_chunks": world.width_chunks,
        "height_chunks": world.height_chunks,
        "topology": world.topology.name(),
        "scenario_id": world.scenario_id,
        "isa_version": world.isa_version,
        "ruleset_version": world.ruleset_version,
        "ruleset_hash": world.ruleset_hash.to_hex(),
        "determinism_profile": world.determinism_profile,
    })
}

fn branch_summary_json(branch: &BranchSummaryV1) -> Value {
    json!({
        "branch_id": branch.branch_id.to_hex(),
        "branch_name": branch.branch_name,
        "parent_branch_id": branch.parent_branch_id.map(|id| id.to_hex()),
        "fork_checkpoint_id": branch.fork_checkpoint_id.map(|id| id.to_hex()),
        "head_checkpoint_id": branch.head_checkpoint_id.map(|id| id.to_hex()),
        "is_current": branch.is_current,
    })
}

pub fn branches_json(result: &BranchesViewV1) -> Value {
    json!({
        "world": world_metadata_json(&result.world),
        "current_branch_id": result.current_branch_id.to_hex(),
        "branch_count": result.branches.len(),
        "branches": result.branches.iter().map(branch_summary_json).collect::<Vec<_>>(),
        "next_cursor": cursor_json(&result.next_cursor),
    })
}

fn register_delta_json(delta: &TraceRegisterDeltaV1) -> Value {
    json!({
        "register_index": delta.register_index,
        "before_q16_16": delta.before_q16_16,
        "after_q16_16": delta.after_q16_16,
    })
}

fn memory_delta_json(delta: &TraceMemoryDeltaV1) -> Value {
    json!({
        "address": delta.address,
        "before_raw": delta.before_raw,
        "after_raw": delta.after_raw,
    })
}

fn action_intent_json(intent: &ActionIntentPayloadV1) -> Value {
    match intent {
        ActionIntentPayloadV1::Move { heading, distance } => json!({
            "kind": "Move",
            "heading": heading,
            "distance": distance,
        }),
        ActionIntentPayloadV1::Rotate { delta } => json!({
            "kind": "Rotate",
            "delta": delta,
        }),
        ActionIntentPayloadV1::Thrust { force } => json!({
            "kind": "Thrust",
            "force": force,
        }),
        ActionIntentPayloadV1::Absorb { channel, amount } => json!({
            "kind": "Absorb",
            "channel": channel,
            "amount": amount,
        }),
        ActionIntentPayloadV1::Synthesize { product, amount } => json!({
            "kind": "Synthesize",
            "product": product,
            "amount": amount,
        }),
        ActionIntentPayloadV1::Convert { from, to, amount } => json!({
            "kind": "Convert",
            "from": from,
            "to": to,
            "amount": amount,
        }),
        ActionIntentPayloadV1::Emit { channel, strength } => json!({
            "kind": "Emit",
            "channel": channel,
            "strength": strength,
        }),
        ActionIntentPayloadV1::Receive { slot } => json!({
            "kind": "Receive",
            "slot": slot,
        }),
        ActionIntentPayloadV1::Attach { target } => json!({
            "kind": "Attach",
            "target": target,
        }),
        ActionIntentPayloadV1::Detach { target } => json!({
            "kind": "Detach",
            "target": target,
        }),
        ActionIntentPayloadV1::Transfer {
            substance,
            amount,
            target,
        } => json!({
            "kind": "Transfer",
            "substance": substance,
            "amount": amount,
            "target": target,
        }),
        ActionIntentPayloadV1::Replicate => json!({"kind": "Replicate"}),
        ActionIntentPayloadV1::Divide => json!({"kind": "Divide"}),
        ActionIntentPayloadV1::Express { gene } => json!({
            "kind": "Express",
            "gene": gene,
        }),
        ActionIntentPayloadV1::Silence { gene } => json!({
            "kind": "Silence",
            "gene": gene,
        }),
        ActionIntentPayloadV1::Repair { amount } => json!({
            "kind": "Repair",
            "amount": amount,
        }),
        ActionIntentPayloadV1::Reinforce { amount } => json!({
            "kind": "Reinforce",
            "amount": amount,
        }),
        ActionIntentPayloadV1::Digest { target, amount } => json!({
            "kind": "Digest",
            "target": target,
            "amount": amount,
        }),
        ActionIntentPayloadV1::Puncture { target } => json!({
            "kind": "Puncture",
            "target": target,
        }),
        ActionIntentPayloadV1::Exchange { partner } => json!({
            "kind": "Exchange",
            "partner": partner,
        }),
        ActionIntentPayloadV1::Integrate { locus } => json!({
            "kind": "Integrate",
            "locus": locus,
        }),
    }
}

fn trace_entry_json(entry: &TraceEntryV2) -> Value {
    json!({
        "sequence": entry.sequence,
        "tick": entry.tick,
        "cell_id": entry.cell_id,
        "genome": genome_ref_json(&entry.genome),
        "gene_index": entry.gene_index,
        "ip_before": entry.ip_before,
        "ip_after": entry.ip_after,
        "instruction_word": entry.instruction_word,
        "flags_before": entry.flags_before,
        "flags_after": entry.flags_after,
        "fuel_before": entry.fuel_before,
        "fuel_after": entry.fuel_after,
        "budget_before": entry.budget_before,
        "budget_after": entry.budget_after,
        "energy_before_q16_16": entry.energy_before_q16_16,
        "energy_after_q16_16": entry.energy_after_q16_16,
        "register_deltas": entry.register_deltas.iter().map(register_delta_json).collect::<Vec<_>>(),
        "memory_deltas": entry.memory_deltas.iter().map(memory_delta_json).collect::<Vec<_>>(),
        "intent": entry.intent.as_ref().map(action_intent_json),
        "fault": entry.fault.map(|fault| fault.name()),
        "promoter_reason": entry.promoter_reason.name(),
        "hit_count": entry.hit_count,
    })
}

pub fn trace_page_json(page: &TracePageV2) -> Value {
    json!({
        "subscription_id": page.subscription_id.as_u64(),
        "world_epoch": page.world_epoch,
        "branch_id": page.branch_id.to_hex(),
        "capacity": page.capacity,
        "dropped_count": page.dropped_count,
        "entry_count": page.entries.len(),
        "entries": page.entries.iter().map(trace_entry_json).collect::<Vec<_>>(),
        "next_cursor": cursor_json(&page.next_cursor),
    })
}

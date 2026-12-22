//! Golden, roundtrip, validation, registry, limits and fuzz tests for the
//! v2 query/DTO extension round (`vitagene_protocol::sim_v2_queries`).

#![allow(dead_code)]

mod common;

use std::collections::BTreeSet;

use common::*;
use proptest::prelude::*;
use vitagene_protocol::canonical::Encoder;
use vitagene_protocol::dto::{FIELD_TILE_HEIGHT, FIELD_TILE_VALUES, FIELD_TILE_WIDTH};
use vitagene_protocol::sim::{
    CommandId, EventType, GenomeRefV1, PageRequestV1, QueryId, SIM_MAX_CURSOR_BYTES,
    SIM_MAX_PAGE_LIMIT, SimErrorCode, SimMessageKindV1, SimMessageV1, SimStatus, SubscriptionId,
    TraceMemoryDeltaV1, TraceRegisterDeltaV1,
};
use vitagene_protocol::sim_v2::{SimV2ErrorV1, SimV2Message, SimV2MessageKindV1, SimV2RequestType};
use vitagene_protocol::sim_v2_queries::*;
use vitagene_protocol::{BranchId, Digest, ProtocolError};

const GET_CELL_VM_REQUEST_FIXTURE: &[u8] =
    include_bytes!("fixtures/sim_v2_queries_get_cell_vm_request.bin");
const GET_FIELD_REQUEST_FIXTURE: &[u8] =
    include_bytes!("fixtures/sim_v2_queries_get_field_request.bin");
const CELL_VM_REPLY_FIXTURE: &[u8] = include_bytes!("fixtures/sim_v2_queries_cell_vm_reply.bin");
const FIELD_REPLY_FIXTURE: &[u8] = include_bytes!("fixtures/sim_v2_queries_field_reply.bin");
const ORGANISM_REPLY_FIXTURE: &[u8] = include_bytes!("fixtures/sim_v2_queries_organism_reply.bin");
const LINEAGE_REPLY_FIXTURE: &[u8] = include_bytes!("fixtures/sim_v2_queries_lineage_reply.bin");
const ANALYTICS_REPLY_FIXTURE: &[u8] =
    include_bytes!("fixtures/sim_v2_queries_analytics_reply.bin");
const MILESTONES_REPLY_FIXTURE: &[u8] =
    include_bytes!("fixtures/sim_v2_queries_milestones_reply.bin");
const BRANCHES_REPLY_FIXTURE: &[u8] = include_bytes!("fixtures/sim_v2_queries_branches_reply.bin");
const TRACE_V2_REPLY_FIXTURE: &[u8] = include_bytes!("fixtures/sim_v2_queries_trace_v2_reply.bin");
const ERROR_REPLY_FIXTURE: &[u8] = include_bytes!("fixtures/sim_v2_queries_error_reply.bin");

// ---------------------------------------------------------------------------
// Deterministic DTO builders
// ---------------------------------------------------------------------------

fn default_page() -> PageRequestV1 {
    PageRequestV1 {
        limit: 64,
        cursor: None,
    }
}

fn cell_vm_result() -> CellVmViewV1 {
    CellVmViewV1 {
        snapshot: snapshot_ref(),
        cell_id: 7,
        vm_tick: 12,
        ip: 4,
        active_gene: Some(1),
        halted: true,
        stop_reason: Some(SimV2StopReason::BudgetExhausted),
        flags: 0x01,
        registers: vec![0, 65_536, -1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14],
        memory: (0..64u8).map(|i| i.wrapping_mul(3)).collect(),
        fuel_q16_16: 744,
        faults: 2,
        last_fault: Some(SimV2VmFault::InvalidAddress),
        gene_count: 3,
        gene_states: vec![
            SimV2GeneState::Executing,
            SimV2GeneState::Halted,
            SimV2GeneState::Silenced,
        ],
        promoter_reasons: vec![
            SimV2PromoterReason::AllConditionsSatisfied,
            SimV2PromoterReason::AnyConditionSatisfied,
            SimV2PromoterReason::SilencedByEpigenome,
        ],
        epigenome: vec![0b0000_0101],
    }
}

fn field_catalog_entry(
    field_id: u16,
    layer: u16,
    channel: SimV2FieldChannel,
) -> FieldCatalogEntryV1 {
    FieldCatalogEntryV1 {
        field_id,
        layer,
        channel,
        units: Some("mmol/tile".to_owned()),
        scale: SimV2FieldScale::Relative,
        derived: false,
        opacity_q16_16: 32_768,
        range_min_q16_16: -32_768,
        range_max_q16_16: 32_768,
    }
}

fn field_result() -> FieldTilesResultV1 {
    let values: Vec<i32> = (0..FIELD_TILE_VALUES)
        .map(|i| (i as i32 - 2048) * 16)
        .collect();
    FieldTilesResultV1 {
        snapshot: snapshot_ref(),
        field_id: 7,
        layer: 2,
        channel: SimV2FieldChannel::Nutrients,
        units: Some("mmol/tile".to_owned()),
        scale: SimV2FieldScale::Relative,
        derived: false,
        opacity_q16_16: 32_768,
        range_min_q16_16: -32_768,
        range_max_q16_16: 32_768,
        tile_width: FIELD_TILE_WIDTH as u16,
        tile_height: FIELD_TILE_HEIGHT as u16,
        tiles: vec![FieldTileDataV1 {
            chunk_x: 0,
            chunk_y: 0,
            values_q16_16: values,
        }],
        catalog: vec![
            field_catalog_entry(7, 2, SimV2FieldChannel::Nutrients),
            field_catalog_entry(9, 0, SimV2FieldChannel::Light),
        ],
        next_cursor: Some(b"next-tile".to_vec()),
    }
}

fn organism_result() -> OrganismViewV1 {
    OrganismViewV1 {
        snapshot: snapshot_ref(),
        anchor_cell_id: 12,
        organism_id: 10,
        component_cell_count: 5,
        cell_ids: vec![10, 12, 18],
        next_cursor: None,
    }
}

fn lineage_result() -> LineageViewV1 {
    LineageViewV1 {
        snapshot: snapshot_ref(),
        start_lineage_id: Some(1),
        nodes: vec![
            LineageNodeV1 {
                lineage_id: 1,
                parent_lineage_id: None,
                birth_tick: 0,
                birth_depth: 0,
                genome_digest: digest(0x10),
                mutation_count: 0,
            },
            LineageNodeV1 {
                lineage_id: 2,
                parent_lineage_id: Some(1),
                birth_tick: 20,
                birth_depth: 1,
                genome_digest: digest(0x77),
                mutation_count: 2,
            },
        ],
        events: vec![
            LineageEventV1 {
                sequence: 1,
                tick: 10,
                payload: LineageEventPayloadV1::Birth {
                    lineage_id: 1,
                    cell_id: 10,
                    parent_lineage_id: None,
                    genome: genome_ref(),
                },
            },
            LineageEventV1 {
                sequence: 2,
                tick: 20,
                payload: LineageEventPayloadV1::Division {
                    parent_cell_id: 10,
                    child_cell_id: 12,
                    parent_lineage_id: 1,
                    child_lineage_id: 2,
                    genome: genome_ref(),
                },
            },
            LineageEventV1 {
                sequence: 3,
                tick: 30,
                payload: LineageEventPayloadV1::Mutation {
                    lineage_id: 2,
                    cell_id: 12,
                    from_genome: genome_ref(),
                    to_genome: GenomeRefV1::new(1, digest(0x77)),
                },
            },
        ],
        next_cursor: None,
    }
}

fn analytics_result() -> AnalyticsViewV1 {
    AnalyticsViewV1 {
        snapshot: snapshot_ref(),
        from_tick: 0,
        to_tick: 100,
        samples: vec![
            AnalyticsSampleV1 {
                tick: 0,
                cell_count: 0,
                organism_count: 0,
                unique_genomes: 0,
                median_birth_depth_q16_16: None,
                median_birth_depth_x2: None,
                p95_birth_depth_q16_16: None,
                max_birth_depth: None,
                mean_energy_q16_16: None,
                median_energy_q16_16: None,
                mean_age_ticks: None,
                diversity_q16_16: None,
                gini_simpson_q16_16: None,
                shannon_entropy_q16_16: None,
                effective_genomes_q16_16: None,
                largest_organism_size: None,
                mean_organism_size_q16_16: None,
                field_totals: vec![],
            },
            AnalyticsSampleV1 {
                tick: 60,
                cell_count: 32,
                organism_count: 4,
                unique_genomes: 3,
                median_birth_depth_q16_16: Some(196_608),
                median_birth_depth_x2: Some(7),
                p95_birth_depth_q16_16: Some(262_144),
                max_birth_depth: Some(5),
                mean_energy_q16_16: Some(50_000),
                median_energy_q16_16: Some(49_000),
                mean_age_ticks: Some(120),
                diversity_q16_16: Some(9_830),
                gini_simpson_q16_16: Some(49_152),
                shannon_entropy_q16_16: Some(98_304),
                effective_genomes_q16_16: Some(196_608),
                largest_organism_size: Some(12),
                mean_organism_size_q16_16: Some(524_288),
                field_totals: vec![
                    AnalyticsFieldTotalV1 {
                        field_id: 1,
                        total_q16_16: 123_456,
                    },
                    AnalyticsFieldTotalV1 {
                        field_id: 2,
                        total_q16_16: -65_536,
                    },
                ],
            },
        ],
        truncated: false,
    }
}

fn detector_state() -> DetectorStateV1 {
    DetectorStateV1 {
        schema_version: SIM_V2_QUERY_DETECTOR_STATE_SCHEMA_VERSION,
        generation: GenerationDetectorStateV1 {
            overall_high_water_q16_16: Some(196_608),
            overall_high_water_x2: Some(7),
            per_lineage_high_water: vec![
                LineageHighWaterV1 {
                    lineage_id: 1,
                    high_water_q16_16: 131_072,
                },
                LineageHighWaterV1 {
                    lineage_id: 2,
                    high_water_q16_16: 196_608,
                },
            ],
            next_generation_threshold: 200,
            highest_threshold_emitted: 100,
            per_lineage_next_threshold: vec![LineageThresholdV1 {
                lineage_id: 1,
                threshold: 150,
            }],
            per_lineage_highest_threshold_emitted: vec![LineageThresholdV1 {
                lineage_id: 1,
                threshold: 100,
            }],
        },
        crash: CrashDetectorStateV1 {
            samples: vec![
                CrashSampleV1 {
                    tick: 60,
                    population: 40,
                },
                CrashSampleV1 {
                    tick: 120,
                    population: 5,
                },
            ],
            armed: false,
            saved_baseline: Some(40),
            rearm_streak: 2,
            cooldown_until_tick: Some(360),
            last_trigger_tick: Some(120),
            last_sample_tick: Some(120),
            highest_population: 40,
        },
        extinction: ExtinctionDetectorStateV1 {
            seen_life: true,
            emitted: false,
            last_nonzero_population: 5,
            previous_positive: true,
        },
        multicellular: MulticellularDetectorStateV1 {
            emitted: false,
            streaks: vec![MulticellularStreakV1 {
                organism_id: 10,
                start_tick: 60,
                last_tick: 120,
                reproduced: true,
                max_cell_count: 8,
            }],
        },
        new_lineage: NewLineageDetectorStateV1 {
            emitted_lineages: vec![1, 2],
            streaks: vec![LineageNoveltyStreakV1 {
                lineage_id: 3,
                start_tick: 60,
                last_tick: 120,
                novelty_q16_16: 32_768,
            }],
        },
        cooldowns: vec![
            CooldownEntryV1 {
                category: SimV2MilestoneCategory::Generation,
                last_emitted_tick: 50,
            },
            CooldownEntryV1 {
                category: SimV2MilestoneCategory::Extinction,
                last_emitted_tick: 120,
            },
        ],
        emitted_counts: vec![
            EmittedCountEntryV1 {
                category: SimV2MilestoneCategory::Generation,
                count: 1,
            },
            EmittedCountEntryV1 {
                category: SimV2MilestoneCategory::Multicellular,
                count: 0,
            },
        ],
    }
}

fn milestones_result() -> MilestonesResultV1 {
    MilestonesResultV1 {
        snapshot: snapshot_ref(),
        events: vec![
            MilestoneEventV1 {
                sequence: 1,
                tick: 50,
                reasons: vec![
                    MilestoneReasonV1::GenerationThreshold {
                        threshold: 100,
                        median_birth_depth_q16_16: 6_553_600,
                        lineage_id: None,
                    },
                    MilestoneReasonV1::NewLineage {
                        lineage_id: 2,
                        novelty_q16_16: 32_768,
                        sustained_ticks: 600,
                    },
                ],
                metrics: MilestoneMetricsV1 {
                    population: 40,
                    baseline_population: Some(38),
                    median_birth_depth_q16_16: Some(6_553_600),
                    median_birth_depth_x2: Some(200),
                    max_birth_depth: Some(12),
                    generation_threshold: Some(100),
                    organism_id: None,
                    organism_cell_count: None,
                    lineage_id: Some(2),
                    lineage_distance_q16_16: Some(32_768),
                    living_descendants: Some(8),
                    vertical_transmissions: Some(2),
                },
            },
            MilestoneEventV1 {
                sequence: 2,
                tick: 75,
                reasons: vec![MilestoneReasonV1::PopulationCrash {
                    baseline: 40,
                    population: 5,
                    drop_percent: 87,
                }],
                metrics: MilestoneMetricsV1 {
                    population: 5,
                    baseline_population: Some(40),
                    median_birth_depth_q16_16: None,
                    median_birth_depth_x2: None,
                    max_birth_depth: None,
                    generation_threshold: None,
                    organism_id: None,
                    organism_cell_count: None,
                    lineage_id: None,
                    lineage_distance_q16_16: None,
                    living_descendants: None,
                    vertical_transmissions: None,
                },
            },
        ],
        detector_state: Some(detector_state()),
        next_cursor: Some(b"next-event".to_vec()),
    }
}

fn world_metadata() -> WorldMetadataViewV1 {
    WorldMetadataViewV1 {
        world_id: world_id(),
        seed: 42,
        tick_rate_hz: 60,
        chunk_size: 64,
        width_chunks: 16,
        height_chunks: 12,
        topology: SimV2Topology::Toroidal,
        scenario_id: "golden-scenario".to_owned(),
        isa_version: 1,
        ruleset_version: 1,
        ruleset_hash: digest(0x44),
        determinism_profile: "cpu-reference".to_owned(),
    }
}

fn branches_result() -> BranchesViewV1 {
    BranchesViewV1 {
        snapshot: snapshot_ref(),
        world: world_metadata(),
        current_branch_id: branch_id(),
        branches: vec![
            BranchSummaryV1 {
                branch_id: BranchId::from_bytes([0x21; 16]),
                branch_name: "main-alt".to_owned(),
                parent_branch_id: None,
                fork_checkpoint_id: None,
                head_checkpoint_id: Some(checkpoint_id(0xa5)),
                is_current: false,
            },
            BranchSummaryV1 {
                branch_id: branch_id(),
                branch_name: "main".to_owned(),
                parent_branch_id: Some(BranchId::from_bytes([0x21; 16])),
                fork_checkpoint_id: Some(checkpoint_id(0x99)),
                head_checkpoint_id: Some(checkpoint_id(0xb6)),
                is_current: true,
            },
        ],
        next_cursor: None,
    }
}

fn trace_result() -> TracePageV2 {
    TracePageV2 {
        subscription_id: SubscriptionId::new(9),
        world_epoch: 2,
        branch_id: branch_id(),
        capacity: 16_384,
        dropped_count: 2,
        entries: vec![
            TraceEntryV2 {
                sequence: 100,
                tick: 100,
                cell_id: 7,
                genome: genome_ref(),
                gene_index: 0,
                ip_before: 3,
                ip_after: 4,
                instruction_word: 0x1234_5678,
                flags_before: 0x00,
                flags_after: 0x01,
                fuel_before: 1000,
                fuel_after: 744,
                budget_before: 4096,
                budget_after: 4095,
                energy_before_q16_16: 65_536,
                energy_after_q16_16: 65_000,
                register_deltas: vec![TraceRegisterDeltaV1 {
                    register_index: 1,
                    before_q16_16: 0,
                    after_q16_16: 65_536,
                }],
                memory_deltas: vec![TraceMemoryDeltaV1 {
                    address: 0,
                    before_raw: 0,
                    after_raw: 42,
                }],
                intent: Some(ActionIntentPayloadV1::Absorb {
                    channel: 3,
                    amount: 65_536,
                }),
                fault: None,
                promoter_reason: SimV2PromoterReason::AllConditionsSatisfied,
                hit_count: 1,
            },
            TraceEntryV2 {
                sequence: 101,
                tick: 100,
                cell_id: 7,
                genome: genome_ref(),
                gene_index: 1,
                ip_before: 0,
                ip_after: 1,
                instruction_word: 0xdead_beef,
                flags_before: 0x02,
                flags_after: 0x02,
                fuel_before: 744,
                fuel_after: 488,
                budget_before: 4095,
                budget_after: 4094,
                energy_before_q16_16: 65_000,
                energy_after_q16_16: 64_464,
                register_deltas: vec![],
                memory_deltas: vec![],
                intent: None,
                fault: Some(SimV2VmFault::InvalidAddress),
                promoter_reason: SimV2PromoterReason::AnyConditionSatisfied,
                hit_count: 0,
            },
        ],
        next_cursor: None,
    }
}

fn visual_phenotype_at(digest_byte: u8, rgb8: [u8; 3]) -> VisualPhenotypeV1 {
    VisualPhenotypeV1 {
        schema_version: VISUAL_PHENOTYPE_SCHEMA_VERSION,
        palette_version: VISUAL_PHENOTYPE_PALETTE_VERSION,
        rgb8,
        wall_thickness_q16: 32_768,
        wall_waviness_q16: 16_384,
        shape_class: 2,
        shape_param_q16: 21_845,
        phenotype_digest: digest(digest_byte).0,
    }
}

fn phenotype_result() -> PhenotypeResultV1 {
    PhenotypeResultV1 {
        snapshot: snapshot_ref(),
        genome: genome_ref(),
        cell_id: Some(7),
        cassette_present: true,
        phenotype: visual_phenotype_at(0x90, [0x7a, 0xbe, 0xef]),
    }
}

fn phenotype_table_result() -> PhenotypeTableV1 {
    let first = visual_phenotype_at(0x10, [0x20, 0x40, 0x60]);
    let second = visual_phenotype_at(0x20, [0x7a, 0xbe, 0xef]);
    PhenotypeTableV1 {
        snapshot: snapshot_ref(),
        schema_version: VISUAL_PHENOTYPE_SCHEMA_VERSION,
        palette_version: VISUAL_PHENOTYPE_PALETTE_VERSION,
        palette: vec![
            PhenotypeSlotV1 {
                slot: 0,
                color_index: visual_phenotype_color_index(first.rgb8),
                phenotype: first,
            },
            PhenotypeSlotV1 {
                slot: 1,
                color_index: visual_phenotype_color_index(second.rgb8),
                phenotype: second,
            },
        ],
        genomes: vec![
            GenomeSlotV1 {
                slot: 0,
                genome: GenomeRefV1::new(1, digest(0x10)),
            },
            GenomeSlotV1 {
                slot: 1,
                genome: GenomeRefV1::new(1, digest(0x20)),
            },
        ],
        cells: vec![
            CellPhenotypeSlotV1 {
                cell_id: 7,
                genome_slot: 0,
                phenotype_slot: 0,
            },
            CellPhenotypeSlotV1 {
                cell_id: 12,
                genome_slot: 1,
                phenotype_slot: 1,
            },
        ],
    }
}

fn query_request(payload: SimV2QueryPayloadV1) -> SimV2QueryRequest {
    let snapshot = payload.snapshot().clone();
    SimV2QueryRequest {
        protocol_major: SIM_V2_QUERY_PROTOCOL_MAJOR,
        protocol_minor: SIM_V2_QUERY_PROTOCOL_MINOR,
        request_id: FIXTURE_REQUEST_ID,
        session_id: FIXTURE_SESSION_ID,
        world_id: world_id(),
        branch_id: snapshot.branch_id,
        world_epoch: snapshot.world_epoch,
        revision: snapshot.revision,
        payload,
    }
}

fn query_reply(query_id: SimV2QueryId, result: SimV2QueryResultV1) -> SimV2QueryReply {
    SimV2QueryReply {
        request_id: FIXTURE_REQUEST_ID,
        message_type: query_id.as_u16(),
        world_epoch: 2,
        branch_id: branch_id(),
        revision: 7,
        status: SimStatus::Completed,
        accepted_at_tick: Some(100),
        applied_at_tick: Some(100),
        effective_from_tick: Some(100),
        body: SimV2QueryReplyBodyV1::Result(result),
    }
}

fn request_payloads() -> Vec<(SimV2QueryId, SimV2QueryPayloadV1)> {
    vec![
        (
            SimV2QueryId::GetCellVm,
            SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
                snapshot: snapshot_ref(),
                cell_id: 7,
            })),
        ),
        (
            SimV2QueryId::GetField,
            SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
                snapshot: snapshot_ref(),
                range: FieldTileRangeV1 {
                    field_id: 7,
                    layer: 2,
                    min_chunk_x: 0,
                    min_chunk_y: 0,
                    max_chunk_x: 1,
                    max_chunk_y: 1,
                },
                page: PageRequestV1 {
                    limit: 32,
                    cursor: Some(b"p1".to_vec()),
                },
            })),
        ),
        (
            SimV2QueryId::GetOrganism,
            SimV2QueryPayloadV1::GetOrganism(Box::new(GetOrganismQueryV1 {
                snapshot: snapshot_ref(),
                anchor_cell_id: 12,
                page: default_page(),
            })),
        ),
        (
            SimV2QueryId::GetLineage,
            SimV2QueryPayloadV1::GetLineage(Box::new(GetLineageQueryV1 {
                snapshot: snapshot_ref(),
                start_lineage_id: Some(1),
                include_events: true,
                page: default_page(),
            })),
        ),
        (
            SimV2QueryId::GetAnalytics,
            SimV2QueryPayloadV1::GetAnalytics(Box::new(GetAnalyticsQueryV1 {
                snapshot: snapshot_ref(),
                from_tick: 0,
                to_tick: 100,
                max_samples: 64,
            })),
        ),
        (
            SimV2QueryId::GetMilestones,
            SimV2QueryPayloadV1::GetMilestones(Box::new(GetMilestonesQueryV1 {
                snapshot: snapshot_ref(),
                include_detector_state: true,
                page: default_page(),
            })),
        ),
        (
            SimV2QueryId::GetBranches,
            SimV2QueryPayloadV1::GetBranches(Box::new(GetBranchesQueryV1 {
                snapshot: snapshot_ref(),
                page: default_page(),
            })),
        ),
        (
            SimV2QueryId::GetTraceV2,
            SimV2QueryPayloadV1::GetTraceV2(Box::new(GetTraceV2QueryV1 {
                snapshot: snapshot_ref(),
                subscription_id: SubscriptionId::new(9),
                page: default_page(),
            })),
        ),
        (
            SimV2QueryId::GetPhenotype,
            SimV2QueryPayloadV1::GetPhenotype(Box::new(GetPhenotypeQueryV1 {
                snapshot: snapshot_ref(),
                target: PhenotypeTargetV1::Genome(genome_ref()),
            })),
        ),
        (
            SimV2QueryId::GetPhenotype,
            SimV2QueryPayloadV1::GetPhenotype(Box::new(GetPhenotypeQueryV1 {
                snapshot: snapshot_ref(),
                target: PhenotypeTargetV1::Cell { cell_id: 7 },
            })),
        ),
        (
            SimV2QueryId::GetPhenotypeTable,
            SimV2QueryPayloadV1::GetPhenotypeTable(Box::new(GetPhenotypeTableQueryV1 {
                snapshot: snapshot_ref(),
            })),
        ),
    ]
}

fn reply_results() -> Vec<(SimV2QueryId, SimV2QueryResultV1)> {
    vec![
        (
            SimV2QueryId::GetCellVm,
            SimV2QueryResultV1::CellVm(Box::new(cell_vm_result())),
        ),
        (
            SimV2QueryId::GetField,
            SimV2QueryResultV1::FieldTiles(Box::new(field_result())),
        ),
        (
            SimV2QueryId::GetOrganism,
            SimV2QueryResultV1::Organism(Box::new(organism_result())),
        ),
        (
            SimV2QueryId::GetLineage,
            SimV2QueryResultV1::Lineage(Box::new(lineage_result())),
        ),
        (
            SimV2QueryId::GetAnalytics,
            SimV2QueryResultV1::Analytics(Box::new(analytics_result())),
        ),
        (
            SimV2QueryId::GetMilestones,
            SimV2QueryResultV1::Milestones(Box::new(milestones_result())),
        ),
        (
            SimV2QueryId::GetBranches,
            SimV2QueryResultV1::Branches(Box::new(branches_result())),
        ),
        (
            SimV2QueryId::GetTraceV2,
            SimV2QueryResultV1::TraceV2(Box::new(trace_result())),
        ),
        (
            SimV2QueryId::GetPhenotype,
            SimV2QueryResultV1::Phenotype(Box::new(phenotype_result())),
        ),
        (
            SimV2QueryId::GetPhenotypeTable,
            SimV2QueryResultV1::PhenotypeTable(Box::new(phenotype_table_result())),
        ),
    ]
}

fn golden_get_cell_vm_request() -> SimV2QueryMessage {
    SimV2QueryMessage::from(query_request(SimV2QueryPayloadV1::GetCellVm(Box::new(
        GetCellVmQueryV1 {
            snapshot: snapshot_ref(),
            cell_id: 7,
        },
    ))))
}

fn golden_get_field_request() -> SimV2QueryMessage {
    SimV2QueryMessage::from(query_request(SimV2QueryPayloadV1::GetField(Box::new(
        GetFieldQueryV1 {
            snapshot: snapshot_ref(),
            range: FieldTileRangeV1 {
                field_id: 7,
                layer: 2,
                min_chunk_x: 0,
                min_chunk_y: 0,
                max_chunk_x: 1,
                max_chunk_y: 1,
            },
            page: PageRequestV1 {
                limit: 32,
                cursor: Some(b"p1".to_vec()),
            },
        },
    ))))
}

fn golden_error_reply() -> SimV2QueryMessage {
    SimV2QueryMessage::from(SimV2QueryReply {
        request_id: FIXTURE_REQUEST_ID,
        message_type: SimV2QueryId::GetCellVm.as_u16(),
        world_epoch: 2,
        branch_id: branch_id(),
        revision: 7,
        status: SimStatus::Rejected,
        accepted_at_tick: None,
        applied_at_tick: None,
        effective_from_tick: None,
        body: SimV2QueryReplyBodyV1::Error(SimV2ErrorV1::core(
            SimErrorCode::StaleSnapshot,
            false,
            "stale snapshot token",
        )),
    })
}

fn golden_messages() -> Vec<(&'static str, SimV2QueryMessage, &'static [u8])> {
    vec![
        (
            "sim_v2_queries_get_cell_vm_request.bin",
            golden_get_cell_vm_request(),
            GET_CELL_VM_REQUEST_FIXTURE,
        ),
        (
            "sim_v2_queries_get_field_request.bin",
            golden_get_field_request(),
            GET_FIELD_REQUEST_FIXTURE,
        ),
        (
            "sim_v2_queries_cell_vm_reply.bin",
            SimV2QueryMessage::from(query_reply(
                SimV2QueryId::GetCellVm,
                SimV2QueryResultV1::CellVm(Box::new(cell_vm_result())),
            )),
            CELL_VM_REPLY_FIXTURE,
        ),
        (
            "sim_v2_queries_field_reply.bin",
            SimV2QueryMessage::from(query_reply(
                SimV2QueryId::GetField,
                SimV2QueryResultV1::FieldTiles(Box::new(field_result())),
            )),
            FIELD_REPLY_FIXTURE,
        ),
        (
            "sim_v2_queries_organism_reply.bin",
            SimV2QueryMessage::from(query_reply(
                SimV2QueryId::GetOrganism,
                SimV2QueryResultV1::Organism(Box::new(organism_result())),
            )),
            ORGANISM_REPLY_FIXTURE,
        ),
        (
            "sim_v2_queries_lineage_reply.bin",
            SimV2QueryMessage::from(query_reply(
                SimV2QueryId::GetLineage,
                SimV2QueryResultV1::Lineage(Box::new(lineage_result())),
            )),
            LINEAGE_REPLY_FIXTURE,
        ),
        (
            "sim_v2_queries_analytics_reply.bin",
            SimV2QueryMessage::from(query_reply(
                SimV2QueryId::GetAnalytics,
                SimV2QueryResultV1::Analytics(Box::new(analytics_result())),
            )),
            ANALYTICS_REPLY_FIXTURE,
        ),
        (
            "sim_v2_queries_milestones_reply.bin",
            SimV2QueryMessage::from(query_reply(
                SimV2QueryId::GetMilestones,
                SimV2QueryResultV1::Milestones(Box::new(milestones_result())),
            )),
            MILESTONES_REPLY_FIXTURE,
        ),
        (
            "sim_v2_queries_branches_reply.bin",
            SimV2QueryMessage::from(query_reply(
                SimV2QueryId::GetBranches,
                SimV2QueryResultV1::Branches(Box::new(branches_result())),
            )),
            BRANCHES_REPLY_FIXTURE,
        ),
        (
            "sim_v2_queries_trace_v2_reply.bin",
            SimV2QueryMessage::from(query_reply(
                SimV2QueryId::GetTraceV2,
                SimV2QueryResultV1::TraceV2(Box::new(trace_result())),
            )),
            TRACE_V2_REPLY_FIXTURE,
        ),
        (
            "sim_v2_queries_error_reply.bin",
            golden_error_reply(),
            ERROR_REPLY_FIXTURE,
        ),
    ]
}

// ---------------------------------------------------------------------------
// Registry permanence and non-overlap
// ---------------------------------------------------------------------------

#[test]
fn query_registries_are_permanent_and_disjoint() {
    assert_eq!(SimV2QueryMessageKind::Request.as_u16(), 0x0203);
    assert_eq!(SimV2QueryMessageKind::Reply.as_u16(), 0x0204);
    assert_eq!(SIM_V2_QUERY_MESSAGE_SCHEMA_VERSION, 1);
    assert_eq!(SIM_V2_QUERY_PROTOCOL_MAJOR, 2);
    assert_eq!(SIM_V2_QUERY_PROTOCOL_MINOR, 1);
    assert_eq!(SIM_V2_QUERY_ID_START, 0x4001);
    assert_eq!(SIM_V2_QUERY_ID_V1_END, 0x4008);
    assert_eq!(SIM_V2_QUERY_ID_IMPLEMENTED_END, 0x4014);
    assert_eq!(SIM_V2_QUERY_ID_END, 0x4FFF);
    assert_eq!(SIM_V2_QUERY_RESULT_ID_START, 0x5001);
    assert_eq!(SIM_V2_QUERY_RESULT_ID_V1_END, 0x5008);
    assert_eq!(SIM_V2_QUERY_RESULT_ID_IMPLEMENTED_END, 0x5014);
    assert_eq!(SIM_V2_QUERY_RESULT_ID_END, 0x5FFF);

    let expected_queries = [
        (SimV2QueryId::GetCellVm, 0x4001, "GetCellVm"),
        (SimV2QueryId::GetField, 0x4002, "GetField"),
        (SimV2QueryId::GetOrganism, 0x4003, "GetOrganism"),
        (SimV2QueryId::GetLineage, 0x4004, "GetLineage"),
        (SimV2QueryId::GetAnalytics, 0x4005, "GetAnalytics"),
        (SimV2QueryId::GetMilestones, 0x4006, "GetMilestones"),
        (SimV2QueryId::GetBranches, 0x4007, "GetBranches"),
        (SimV2QueryId::GetTraceV2, 0x4008, "GetTraceV2"),
        (SimV2QueryId::GetPhenotype, 0x4009, "GetPhenotype"),
        (SimV2QueryId::GetPhenotypeTable, 0x400A, "GetPhenotypeTable"),
        (SimV2QueryId::GetCellScorecard, 0x400B, "GetCellScorecard"),
        (
            SimV2QueryId::GetGenomeLeaderboard,
            0x400C,
            "GetGenomeLeaderboard",
        ),
        (
            SimV2QueryId::GetGenomeScorecard,
            0x400D,
            "GetGenomeScorecard",
        ),
        (SimV2QueryId::GetEnergyLedger, 0x400E, "GetEnergyLedger"),
        (SimV2QueryId::GetLineageMap, 0x400F, "GetLineageMap"),
        (SimV2QueryId::GetLineageJournal, 0x4010, "GetLineageJournal"),
        (SimV2QueryId::CompareGenomes, 0x4011, "CompareGenomes"),
        (SimV2QueryId::EvaluatePromoters, 0x4012, "EvaluatePromoters"),
        (
            SimV2QueryId::GetLineageRelationship,
            0x4013,
            "GetLineageRelationship",
        ),
        (SimV2QueryId::GetLineageHead, 0x4014, "GetLineageHead"),
    ];
    assert_eq!(SimV2QueryId::ALL.len(), expected_queries.len());
    let mut seen = BTreeSet::new();
    for (id, raw, name) in expected_queries {
        assert_eq!(id.as_u16(), raw);
        assert_eq!(id.name(), name);
        assert_eq!(id.to_string(), name);
        assert_eq!(u16::from(id), raw);
        assert_eq!(SimV2QueryId::try_from(raw).unwrap(), id);
        assert_eq!(SimV2QueryId::from_u16(raw).unwrap(), id);
        assert!(seen.insert(raw));
        assert!(CommandId::from_u16(raw).is_err());
        assert!(QueryId::from_u16(raw).is_err());
        assert!(EventType::from_u16(raw).is_err());
        assert!(SimMessageKindV1::from_u16(raw).is_err());
        assert!(SimV2RequestType::from_u16(raw).is_err());
        assert!(SimV2MessageKindV1::from_u16(raw).is_err());
        let result_type = id.expected_result_type();
        assert_eq!(result_type.query_id(), id);
        assert_eq!(id.expected_result_type().as_u16(), raw + 0x1000);
    }

    let expected_results = [
        (SimV2QueryResultType::CellVm, 0x5001, "CellVm"),
        (SimV2QueryResultType::FieldTiles, 0x5002, "FieldTiles"),
        (SimV2QueryResultType::Organism, 0x5003, "Organism"),
        (SimV2QueryResultType::Lineage, 0x5004, "Lineage"),
        (SimV2QueryResultType::Analytics, 0x5005, "Analytics"),
        (SimV2QueryResultType::Milestones, 0x5006, "Milestones"),
        (SimV2QueryResultType::Branches, 0x5007, "Branches"),
        (SimV2QueryResultType::TraceV2, 0x5008, "TraceV2"),
        (SimV2QueryResultType::Phenotype, 0x5009, "Phenotype"),
        (
            SimV2QueryResultType::PhenotypeTable,
            0x500A,
            "PhenotypeTable",
        ),
        (SimV2QueryResultType::CellScorecard, 0x500B, "CellScorecard"),
        (
            SimV2QueryResultType::GenomeLeaderboard,
            0x500C,
            "GenomeLeaderboard",
        ),
        (
            SimV2QueryResultType::GenomeScorecard,
            0x500D,
            "GenomeScorecard",
        ),
        (SimV2QueryResultType::EnergyLedger, 0x500E, "EnergyLedger"),
        (SimV2QueryResultType::LineageMap, 0x500F, "LineageMap"),
        (
            SimV2QueryResultType::LineageJournal,
            0x5010,
            "LineageJournal",
        ),
        (
            SimV2QueryResultType::GenomeComparison,
            0x5011,
            "GenomeComparison",
        ),
        (
            SimV2QueryResultType::PromoterEvaluation,
            0x5012,
            "PromoterEvaluation",
        ),
        (
            SimV2QueryResultType::LineageRelationship,
            0x5013,
            "LineageRelationship",
        ),
        (SimV2QueryResultType::LineageHead, 0x5014, "LineageHead"),
    ];
    assert_eq!(SimV2QueryResultType::ALL.len(), expected_results.len());
    for (id, raw, name) in expected_results {
        assert_eq!(id.as_u16(), raw);
        assert_eq!(id.name(), name);
        assert_eq!(SimV2QueryResultType::from_u16(raw).unwrap(), id);
        assert!(seen.insert(raw));
        assert!(CommandId::from_u16(raw).is_err());
        assert!(QueryId::from_u16(raw).is_err());
        assert!(EventType::from_u16(raw).is_err());
        assert!(SimMessageKindV1::from_u16(raw).is_err());
        assert!(SimV2RequestType::from_u16(raw).is_err());
    }

    for kind in SimV2QueryMessageKind::ALL {
        let raw = kind.as_u16();
        assert!(seen.insert(raw));
        assert!(SimMessageKindV1::from_u16(raw).is_err());
        assert!(SimV2MessageKindV1::from_u16(raw).is_err());
        assert!(SimV2RequestType::from_u16(raw).is_err());
        assert_eq!(SimV2QueryMessageKind::from_u16(raw).unwrap(), *kind);
    }

    for reserved in [
        0x0000u16, 0x0001, 0x000F, 0x0201, 0x0202, 0x3001, 0x3003, 0x3004, 0x3FFF, 0x4000, 0x4015,
        0x4FFF, 0x5000, 0x5015, 0x5FFF, 0x1001, 0x100A, 0x2001,
    ] {
        assert!(
            SimV2QueryId::from_u16(reserved).is_err(),
            "reserved 0x{reserved:04x} accepted as query"
        );
        assert!(
            SimV2QueryResultType::from_u16(reserved).is_err(),
            "reserved 0x{reserved:04x} accepted as result"
        );
        assert!(
            SimV2QueryMessageKind::from_u16(reserved).is_err(),
            "reserved 0x{reserved:04x} accepted as kind"
        );
    }

    // Every query/result/semantic registry has unique values within itself.
    let registries: [&[u16]; 12] = [
        &[0x0203, 0x0204],
        &[
            0x4001, 0x4002, 0x4003, 0x4004, 0x4005, 0x4006, 0x4007, 0x4008, 0x4009, 0x400A, 0x400B,
            0x400C, 0x400D, 0x400E, 0x400F, 0x4010, 0x4011, 0x4012, 0x4013, 0x4014,
        ],
        &[
            0x5001, 0x5002, 0x5003, 0x5004, 0x5005, 0x5006, 0x5007, 0x5008, 0x5009, 0x500A, 0x500B,
            0x500C, 0x500D, 0x500E, 0x500F, 0x5010, 0x5011, 0x5012, 0x5013, 0x5014,
        ],
        &[1, 2, 3, 4, 5],
        &[1, 2, 3, 4, 5, 6],
        &[1, 2, 3, 4, 5, 6],
        &[
            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21,
        ],
        &[1, 2, 3, 4, 5, 6, 7],
        &[1, 2, 3],
        &[1, 2, 3, 4, 5],
        &[1, 2, 3, 4, 5],
        &[1, 2],
    ];
    for registry in registries {
        let unique: BTreeSet<u16> = registry.iter().copied().collect();
        assert_eq!(unique.len(), registry.len());
    }
    assert_eq!(SimV2VmFault::ALL.len(), 5);
    assert_eq!(SimV2GeneState::ALL.len(), 6);
    assert_eq!(SimV2PromoterReason::ALL.len(), 6);
    assert_eq!(SimV2IntentKind::ALL.len(), 21);
    assert_eq!(SimV2FieldChannel::ALL.len(), 7);
    assert_eq!(SimV2FieldScale::ALL.len(), 3);
    assert_eq!(SimV2MilestoneCategory::ALL.len(), 5);
    assert_eq!(SimV2MilestoneReasonKind::ALL.len(), 5);
    assert_eq!(SimV2StopReason::ALL.len(), 5);
    assert_eq!(SimV2LineageEventKind::ALL.len(), 5);
    assert_eq!(SimV2Topology::ALL.len(), 2);
    assert_eq!(RankingGroup::ALL.len(), 3);
    assert_eq!(LifeFilter::ALL.len(), 3);
    assert_eq!(RankingMetric::ALL.len(), 13);
    assert_eq!(SimV2VmFault::ALL[0].name(), "DivisionByZero");
    assert_eq!(SimV2GeneState::ALL[0].name(), "Silenced");
    assert_eq!(SimV2IntentKind::ALL[20].name(), "Integrate");
    assert_eq!(SimV2FieldChannel::ALL[6].name(), "Signal");
}

// ---------------------------------------------------------------------------
// Golden fixtures and strict decoding
// ---------------------------------------------------------------------------

#[test]
fn golden_query_fixtures_are_stable_and_roundtrip() {
    let expected_lengths: [usize; 11] = [146, 169, 332, 16_657, 183, 537, 301, 605, 441, 397, 88];
    for ((name, message, fixture), expected_len) in
        golden_messages().into_iter().zip(expected_lengths)
    {
        assert_eq!(fixture.len(), expected_len, "fixture {name} length");
        let encoded = message.encode().unwrap();
        assert_eq!(encoded.as_slice(), fixture, "fixture {name} bytes");
        assert_eq!(SimV2QueryMessage::decode(fixture).unwrap(), message);
        assert_eq!(
            message.encode().unwrap(),
            encoded,
            "fixture {name} deterministic"
        );

        // Every truncated prefix of small fixtures must fail cleanly.
        if fixture.len() <= 800 {
            for cut in 0..fixture.len() {
                assert!(
                    SimV2QueryMessage::decode(&fixture[..cut]).is_err(),
                    "fixture {name} prefix {cut} decoded"
                );
            }
        } else {
            for cut in [
                0usize,
                1,
                2,
                3,
                4,
                10,
                64,
                128,
                fixture.len() / 2,
                fixture.len() - 1,
            ] {
                assert!(
                    SimV2QueryMessage::decode(&fixture[..cut]).is_err(),
                    "fixture {name} prefix {cut} decoded"
                );
            }
        }

        // Trailing bytes and standalone request/reply body framing.
        let mut trailing = fixture.to_vec();
        trailing.push(0);
        assert!(matches!(
            SimV2QueryMessage::decode(&trailing),
            Err(ProtocolError::TrailingBytes(1))
        ));
        assert!(matches!(
            SimV2QueryMessage::decode(&trailing[..0]),
            Err(ProtocolError::UnexpectedEof { .. })
        ));

        match &message {
            SimV2QueryMessage::Request(request) => {
                let body = request.encode().unwrap();
                assert_eq!(&fixture[4..], body.as_slice());
                assert_eq!(SimV2QueryRequest::decode(&body).unwrap(), **request);
            }
            SimV2QueryMessage::Reply(reply) => {
                let body = reply.encode().unwrap();
                assert_eq!(&fixture[4..], body.as_slice());
                assert_eq!(SimV2QueryReply::decode(&body).unwrap(), **reply);
            }
        }
    }
}

#[test]
fn all_query_requests_and_results_roundtrip() {
    for (expected_id, payload) in request_payloads() {
        assert_eq!(payload.query_id(), expected_id);
        let request = query_request(payload);
        let message = SimV2QueryMessage::from(request.clone());
        let encoded = message.encode().unwrap();
        assert_eq!(SimV2QueryMessage::decode(&encoded).unwrap(), message);
        assert_eq!(message.encode().unwrap(), encoded);
        assert_eq!(request.message_type(), expected_id.as_u16());
        let body = request.encode().unwrap();
        assert_eq!(&encoded[4..], body.as_slice());
        assert_eq!(SimV2QueryRequest::decode(&body).unwrap(), request);
        assert_eq!(request.encode().unwrap(), body);
    }

    for (expected_id, result) in reply_results() {
        assert!(result.is_compatible_with(expected_id));
        assert_eq!(result.result_type().query_id(), expected_id);
        for (other_id, _) in reply_results() {
            assert_eq!(result.is_compatible_with(other_id), other_id == expected_id);
        }
        let standalone = result.encode().unwrap();
        assert_eq!(SimV2QueryResultV1::decode(&standalone).unwrap(), result);
        assert_eq!(result.encode().unwrap(), standalone);

        let reply = query_reply(expected_id, result);
        let message = SimV2QueryMessage::from(reply.clone());
        let encoded = message.encode().unwrap();
        assert_eq!(SimV2QueryMessage::decode(&encoded).unwrap(), message);
        assert_eq!(message.encode().unwrap(), encoded);
        let body = reply.encode().unwrap();
        assert_eq!(&encoded[4..], body.as_slice());
        assert_eq!(SimV2QueryReply::decode(&body).unwrap(), reply);
        assert_eq!(reply.encode().unwrap(), body);
    }

    // Empty success reply.
    let empty_reply = SimV2QueryReply {
        request_id: FIXTURE_REQUEST_ID,
        message_type: SimV2QueryId::GetBranches.as_u16(),
        world_epoch: 2,
        branch_id: branch_id(),
        revision: 7,
        status: SimStatus::Accepted,
        accepted_at_tick: Some(100),
        applied_at_tick: None,
        effective_from_tick: None,
        body: SimV2QueryReplyBodyV1::Empty,
    };
    let message = SimV2QueryMessage::from(empty_reply.clone());
    let bytes = message.encode().unwrap();
    assert_eq!(SimV2QueryMessage::decode(&bytes).unwrap(), message);
    assert_eq!(
        SimV2QueryReply::decode(&empty_reply.encode().unwrap()).unwrap(),
        empty_reply
    );

    // Error replies (retryable and non-retryable).
    for (status, retryable) in [(SimStatus::Rejected, false), (SimStatus::Failed, true)] {
        let reply = SimV2QueryReply {
            request_id: FIXTURE_REQUEST_ID,
            message_type: SimV2QueryId::GetAnalytics.as_u16(),
            world_epoch: 2,
            branch_id: branch_id(),
            revision: 7,
            status,
            accepted_at_tick: None,
            applied_at_tick: None,
            effective_from_tick: None,
            body: SimV2QueryReplyBodyV1::Error(SimV2ErrorV1::core(
                SimErrorCode::NotFound,
                retryable,
                "no analytics segment",
            )),
        };
        let message = SimV2QueryMessage::from(reply.clone());
        let bytes = message.encode().unwrap();
        assert_eq!(SimV2QueryMessage::decode(&bytes).unwrap(), message);
    }

    // v1 and v2 intervention codecs reject query frames as unknown kinds.
    let query_frame = golden_get_cell_vm_request().encode().unwrap();
    assert!(matches!(
        SimMessageV1::decode(&query_frame),
        Err(ProtocolError::UnknownMessageKind(0x0203))
    ));
    assert!(matches!(
        SimV2Message::decode(&query_frame),
        Err(ProtocolError::UnknownMessageKind(0x0203))
    ));
    let v1_frame = include_bytes!("fixtures/sim_request_step_v1.bin");
    let v2_frame = include_bytes!("fixtures/sim_v2_propose_inject_request.bin");
    assert!(matches!(
        SimV2QueryMessage::decode(v1_frame),
        Err(ProtocolError::UnknownMessageKind(_))
    ));
    assert!(matches!(
        SimV2QueryMessage::decode(v2_frame),
        Err(ProtocolError::UnknownMessageKind(0x0201))
    ));
}

// ---------------------------------------------------------------------------
// Malformed, versions, limits and validation
// ---------------------------------------------------------------------------

fn patched(bytes: &[u8], start: usize, replacement: &[u8]) -> Vec<u8> {
    let mut out = bytes.to_vec();
    out[start..start + replacement.len()].copy_from_slice(replacement);
    out
}

#[test]
fn framing_versions_unknown_ids_and_malformed_bytes_are_rejected() {
    let request = golden_get_cell_vm_request().encode().unwrap();
    assert_eq!(request.len(), 146);

    // Unknown top-level kind: v1 kind and v2 intervention kind.
    assert!(matches!(
        SimV2QueryMessage::decode(&patched(&request, 0, &0x0001u16.to_le_bytes())),
        Err(ProtocolError::UnknownMessageKind(1))
    ));
    assert!(matches!(
        SimV2QueryMessage::decode(&patched(&request, 0, &0x0201u16.to_le_bytes())),
        Err(ProtocolError::UnknownMessageKind(0x0201))
    ));
    assert!(matches!(
        SimV2QueryMessage::decode(&patched(&request, 0, &0x02FFu16.to_le_bytes())),
        Err(ProtocolError::UnknownMessageKind(0x02FF))
    ));

    // Unsupported frame schema version.
    assert!(matches!(
        SimV2QueryMessage::decode(&patched(&request, 2, &2u16.to_le_bytes())),
        Err(ProtocolError::UnsupportedMessageSchemaVersion {
            message: "sim_v2_queries.message",
            version: 2
        })
    ));
    assert!(matches!(
        SimV2QueryMessage::decode(&patched(&request, 2, &0u16.to_le_bytes())),
        Err(ProtocolError::UnsupportedMessageSchemaVersion { version: 0, .. })
    ));

    // Unsupported protocol versions (v1.0 and v2.0 intervention envelope).
    assert!(matches!(
        SimV2QueryMessage::decode(&patched(&request, 4, &1u16.to_le_bytes())),
        Err(ProtocolError::UnsupportedProtocolVersion { major: 1, minor: 1 })
    ));
    assert!(matches!(
        SimV2QueryMessage::decode(&patched(&request, 6, &0u16.to_le_bytes())),
        Err(ProtocolError::UnsupportedProtocolVersion { major: 2, minor: 0 })
    ));
    assert!(matches!(
        SimV2QueryMessage::decode(&patched(&request, 6, &2u16.to_le_bytes())),
        Err(ProtocolError::UnsupportedProtocolVersion { major: 2, minor: 2 })
    ));

    // Unknown / reserved / foreign query IDs at offset 88..90.
    for bad in [0x4000u16, 0x4015, 0x4FFF, 0x3001, 0x1001, 0x2001, 0x0001] {
        assert!(
            matches!(
                SimV2QueryMessage::decode(&patched(&request, 88, &bad.to_le_bytes())),
                Err(ProtocolError::UnknownMessageType(value)) if value == bad
            ),
            "query id 0x{bad:04x} was accepted"
        );
    }

    // Malformed option tag inside SnapshotRefV1 payload at offset 130.
    assert!(matches!(
        SimV2QueryMessage::decode(&patched(&request, 130, &[2])),
        Err(ProtocolError::InvalidOptionTag(2))
    ));

    // Envelope snapshot mismatch is a validation error on encode/decode.
    let mut mismatched =
        query_request(SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
            snapshot: snapshot_ref(),
            cell_id: 7,
        })));
    mismatched.world_epoch += 1;
    assert!(matches!(
        mismatched.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    assert!(mismatched.encode().is_err());
    let mut mismatched =
        query_request(SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
            snapshot: snapshot_ref(),
            cell_id: 7,
        })));
    mismatched.branch_id = BranchId::from_bytes([0x99; 16]);
    assert!(matches!(
        mismatched.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));
}

#[test]
fn reply_status_body_and_result_compatibility_are_enforced() {
    let result = SimV2QueryResultV1::CellVm(Box::new(cell_vm_result()));
    let good = query_reply(SimV2QueryId::GetCellVm, result.clone());
    assert!(good.validate().is_ok());

    // Result type does not match echoed query ID: re-label a valid GetField
    // reply as answering GetCellVm (body decodes, compatibility check fails).
    let field_reply = query_reply(
        SimV2QueryId::GetField,
        SimV2QueryResultV1::FieldTiles(Box::new(field_result())),
    );
    let mut wrong_query_bytes = field_reply.encode().unwrap();
    wrong_query_bytes[16..18].copy_from_slice(&SimV2QueryId::GetCellVm.as_u16().to_le_bytes());
    assert!(matches!(
        SimV2QueryReply::decode(&wrong_query_bytes),
        Err(ProtocolError::InvalidPayload(_))
    ));
    let mut wrong_query = good.clone();
    wrong_query.message_type = SimV2QueryId::GetField.as_u16();
    assert!(matches!(
        wrong_query.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    assert!(wrong_query.encode().is_err());

    // Unknown echoed query ID.
    let mut unknown_query = good.clone();
    unknown_query.message_type = 0x4015;
    assert!(matches!(
        unknown_query.validate(),
        Err(ProtocolError::UnknownMessageType(0x4015))
    ));

    // Rejected/Failed must carry an Error body.
    for status in [SimStatus::Rejected, SimStatus::Failed] {
        let mut reply = good.clone();
        reply.status = status;
        assert!(matches!(
            reply.validate(),
            Err(ProtocolError::InvalidPayload(_))
        ));
    }

    // Non-error statuses must not carry Error body.
    let mut error_with_completed = good.clone();
    error_with_completed.body =
        SimV2QueryReplyBodyV1::Error(SimV2ErrorV1::core(SimErrorCode::NotFound, false, "missing"));
    assert!(matches!(
        error_with_completed.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    // Corrupting the result type tag inside a valid reply must fail.
    let encoded = good.encode().unwrap();
    let mut corrupted = encoded.clone();
    let result_type_offset = 16 + 2 + 8 + 16 + 8 + 2 + 3 * 9 + 1;
    corrupted[result_type_offset..result_type_offset + 2].copy_from_slice(&0x50FFu16.to_le_bytes());
    assert!(matches!(
        SimV2QueryReply::decode(&corrupted),
        Err(ProtocolError::InvalidEnumValue {
            name: "SimV2QueryResultType",
            value: 0x50FF
        })
    ));

    // Body tag 3 is invalid.
    let mut bad_body_tag = encoded;
    let body_tag_offset = 16 + 2 + 8 + 16 + 8 + 2 + 3 * 9;
    bad_body_tag[body_tag_offset] = 3;
    assert!(matches!(
        SimV2QueryReply::decode(&bad_body_tag),
        Err(ProtocolError::InvalidEnumValue { .. })
    ));
}

fn raw_field_reply_with_tile_count(tile_count: u32) -> Vec<u8> {
    let mut enc = Encoder::new();
    enc.write_u16(SimV2QueryMessageKind::Reply.as_u16());
    enc.write_u16(SIM_V2_QUERY_MESSAGE_SCHEMA_VERSION);
    enc.write_u128(FIXTURE_REQUEST_ID);
    enc.write_u16(SimV2QueryId::GetField.as_u16());
    enc.write_u64(2);
    enc.write_raw(branch_id().as_bytes());
    enc.write_u64(7);
    enc.write_u16(SimStatus::Completed.as_u16());
    enc.write_option_tag(false);
    enc.write_option_tag(false);
    enc.write_option_tag(false);
    enc.write_u8(1); // Result
    enc.write_u16(SimV2QueryResultType::FieldTiles.as_u16());
    // SnapshotRefV1
    enc.write_u64(2);
    enc.write_raw(branch_id().as_bytes());
    enc.write_u64(100);
    enc.write_u64(7);
    enc.write_option_tag(false);
    // FieldTilesResultV1 metadata before tile count
    enc.write_u16(7);
    enc.write_u16(2);
    enc.write_u16(SimV2FieldChannel::Nutrients.as_u16());
    enc.write_option_tag(false);
    enc.write_u16(SimV2FieldScale::Relative.as_u16());
    enc.write_bool(false);
    enc.write_u32(32_768);
    enc.write_i32(-32_768);
    enc.write_i32(32_768);
    enc.write_u16(FIELD_TILE_WIDTH as u16);
    enc.write_u16(FIELD_TILE_HEIGHT as u16);
    enc.write_u32(tile_count);
    enc.into_bytes()
}

#[test]
fn decoder_enforces_count_limits_and_oversized_messages() {
    // Tile count 257 exceeds SIM_V2_QUERY_MAX_FIELD_TILES (256).
    let bytes = raw_field_reply_with_tile_count(257);
    assert!(matches!(
        SimV2QueryMessage::decode(&bytes),
        Err(ProtocolError::LengthLimitExceeded {
            field: "field.tiles",
            actual: 257,
            limit: 256
        })
    ));
    // Count 4096 (page limit) is still rejected by the result-specific limit.
    let bytes = raw_field_reply_with_tile_count(4096);
    assert!(matches!(
        SimV2QueryMessage::decode(&bytes),
        Err(ProtocolError::LengthLimitExceeded {
            field: "field.tiles",
            actual: 4096,
            limit: 256
        })
    ));

    // Defensive message-size cap rejects oversized buffers before decoding.
    let oversized = vec![0u8; SIM_V2_QUERY_MAX_MESSAGE_BYTES + 1];
    assert!(matches!(
        SimV2QueryMessage::decode(&oversized),
        Err(ProtocolError::LengthLimitExceeded {
            field: "sim_v2_queries.message",
            ..
        })
    ));
    assert!(matches!(
        SimV2QueryRequest::decode(&oversized),
        Err(ProtocolError::LengthLimitExceeded { .. })
    ));
    assert!(matches!(
        SimV2QueryReply::decode(&oversized),
        Err(ProtocolError::LengthLimitExceeded { .. })
    ));
    assert!(matches!(
        SimV2QueryResultV1::decode(&oversized),
        Err(ProtocolError::LengthLimitExceeded { .. })
    ));
}

#[test]
fn request_validation_rejects_out_of_range_fields() {
    let base_snapshot = snapshot_ref();

    // Page limits and cursors.
    for (limit, cursor) in [
        (0u32, None),
        (SIM_MAX_PAGE_LIMIT + 1, None),
        (64, Some(Vec::new())),
        (64, Some(vec![0u8; SIM_MAX_CURSOR_BYTES + 1])),
    ] {
        let payload = SimV2QueryPayloadV1::GetOrganism(Box::new(GetOrganismQueryV1 {
            snapshot: base_snapshot.clone(),
            anchor_cell_id: 1,
            page: PageRequestV1 { limit, cursor },
        }));
        assert!(
            matches!(
                payload.validate(),
                Err(ProtocolError::InvalidPayload(_) | ProtocolError::LengthLimitExceeded { .. })
            ),
            "page limit {limit} accepted"
        );
    }

    // Field tile ranges.
    for range in [
        FieldTileRangeV1 {
            field_id: 1,
            layer: 0,
            min_chunk_x: 5,
            max_chunk_x: 4,
            min_chunk_y: 0,
            max_chunk_y: 0,
        },
        FieldTileRangeV1 {
            field_id: 1,
            layer: 0,
            min_chunk_x: 0,
            max_chunk_x: 0,
            min_chunk_y: 3,
            max_chunk_y: 2,
        },
        FieldTileRangeV1 {
            field_id: 1,
            layer: 0,
            min_chunk_x: 0,
            max_chunk_x: 16,
            min_chunk_y: 0,
            max_chunk_y: 16,
        },
    ] {
        assert!(matches!(
            range.validate(),
            Err(ProtocolError::InvalidPayload(_) | ProtocolError::LengthLimitExceeded { .. })
        ));
    }
    assert!(
        FieldTileRangeV1 {
            field_id: 7,
            layer: 2,
            min_chunk_x: 0,
            min_chunk_y: 0,
            max_chunk_x: 1,
            max_chunk_y: 1,
        }
        .validate()
        .is_ok()
    );

    // Analytics window and sample limits.
    let mut analytics = GetAnalyticsQueryV1 {
        snapshot: base_snapshot.clone(),
        from_tick: 10,
        to_tick: 9,
        max_samples: 1,
    };
    assert!(matches!(
        analytics.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    analytics.to_tick = 10;
    analytics.max_samples = 0;
    assert!(matches!(
        analytics.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    analytics.max_samples = SIM_V2_QUERY_MAX_ANALYTICS_SAMPLES as u32 + 1;
    assert!(matches!(
        analytics.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    // Snapshot token bounds.
    let mut bad_snapshot = base_snapshot;
    bad_snapshot.snapshot_token = Some(vec![0u8; 65]);
    assert!(matches!(
        GetCellVmQueryV1 {
            snapshot: bad_snapshot,
            cell_id: 1
        }
        .validate(),
        Err(ProtocolError::LengthLimitExceeded { .. })
    ));
}

#[test]
fn result_validation_rejects_noncanonical_and_malformed_dtos() {
    // CellVmViewV1 invariants.
    let mut cell = cell_vm_result();
    cell.registers.pop();
    assert!(matches!(
        SimV2QueryResultV1::CellVm(Box::new(cell)).encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    let mut cell = cell_vm_result();
    cell.memory.push(0);
    assert!(SimV2QueryResultV1::CellVm(Box::new(cell)).encode().is_err());
    let mut cell = cell_vm_result();
    cell.gene_states.pop();
    assert!(SimV2QueryResultV1::CellVm(Box::new(cell)).encode().is_err());
    let mut cell = cell_vm_result();
    cell.promoter_reasons.pop();
    assert!(SimV2QueryResultV1::CellVm(Box::new(cell)).encode().is_err());
    let mut cell = cell_vm_result();
    cell.epigenome = vec![0b1000_0101];
    assert!(SimV2QueryResultV1::CellVm(Box::new(cell)).encode().is_err());
    let mut cell = cell_vm_result();
    cell.active_gene = Some(3);
    assert!(SimV2QueryResultV1::CellVm(Box::new(cell)).encode().is_err());
    let mut cell = cell_vm_result();
    cell.flags = 0x08;
    assert!(SimV2QueryResultV1::CellVm(Box::new(cell)).encode().is_err());
    let mut cell = cell_vm_result();
    cell.gene_count = (SIM_V2_QUERY_MAX_GENES + 1) as u16;
    cell.gene_states.clear();
    cell.promoter_reasons.clear();
    cell.epigenome.clear();
    cell.active_gene = None;
    assert!(matches!(
        SimV2QueryResultV1::CellVm(Box::new(cell)).encode(),
        Err(ProtocolError::LengthLimitExceeded { .. })
    ));

    // FieldTilesResultV1 invariants.
    let mut field = field_result();
    field.tiles[0].values_q16_16.pop();
    assert!(
        SimV2QueryResultV1::FieldTiles(Box::new(field))
            .encode()
            .is_err()
    );
    let mut field = field_result();
    field.tile_width = 32;
    assert!(
        SimV2QueryResultV1::FieldTiles(Box::new(field))
            .encode()
            .is_err()
    );
    let mut field = field_result();
    field.opacity_q16_16 = 65_537;
    assert!(
        SimV2QueryResultV1::FieldTiles(Box::new(field))
            .encode()
            .is_err()
    );
    let mut field = field_result();
    field.range_min_q16_16 = 10;
    field.range_max_q16_16 = 9;
    assert!(
        SimV2QueryResultV1::FieldTiles(Box::new(field))
            .encode()
            .is_err()
    );
    let mut field = field_result();
    field.units = Some(String::new());
    assert!(
        SimV2QueryResultV1::FieldTiles(Box::new(field))
            .encode()
            .is_err()
    );
    let mut field = field_result();
    field.units = Some("x".repeat(SIM_V2_QUERY_MAX_UNITS_BYTES + 1));
    assert!(
        SimV2QueryResultV1::FieldTiles(Box::new(field))
            .encode()
            .is_err()
    );
    let mut field = field_result();
    field.tiles.push(FieldTileDataV1 {
        chunk_x: 0,
        chunk_y: 0,
        values_q16_16: vec![0; FIELD_TILE_VALUES],
    });
    assert!(matches!(
        SimV2QueryResultV1::FieldTiles(Box::new(field)).encode(),
        Err(ProtocolError::DuplicateEntry(_))
    ));
    let mut field = field_result();
    field.tiles.push(FieldTileDataV1 {
        chunk_x: -1,
        chunk_y: 0,
        values_q16_16: vec![0; FIELD_TILE_VALUES],
    });
    assert!(matches!(
        SimV2QueryResultV1::FieldTiles(Box::new(field)).encode(),
        Err(ProtocolError::NonCanonicalOrdering(_))
    ));
    let mut field = field_result();
    field.catalog.reverse();
    assert!(matches!(
        SimV2QueryResultV1::FieldTiles(Box::new(field)).encode(),
        Err(ProtocolError::NonCanonicalOrdering(_))
    ));

    // OrganismViewV1 invariants.
    let mut org = organism_result();
    org.cell_ids.clear();
    assert!(
        SimV2QueryResultV1::Organism(Box::new(org))
            .encode()
            .is_err()
    );
    let mut org = organism_result();
    org.cell_ids = vec![12, 10, 18];
    assert!(matches!(
        SimV2QueryResultV1::Organism(Box::new(org)).encode(),
        Err(ProtocolError::NonCanonicalOrdering(_))
    ));
    let mut org = organism_result();
    org.cell_ids = vec![10, 10];
    assert!(matches!(
        SimV2QueryResultV1::Organism(Box::new(org)).encode(),
        Err(ProtocolError::DuplicateEntry(_))
    ));
    let mut org = organism_result();
    org.component_cell_count = 2;
    assert!(
        SimV2QueryResultV1::Organism(Box::new(org))
            .encode()
            .is_err()
    );
    let mut org = organism_result();
    org.organism_id = 13;
    assert!(
        SimV2QueryResultV1::Organism(Box::new(org))
            .encode()
            .is_err()
    );

    // LineageViewV1 invariants.
    let mut lineage = lineage_result();
    lineage.nodes[0].parent_lineage_id = Some(2);
    lineage.nodes[1].parent_lineage_id = Some(1);
    assert!(matches!(
        SimV2QueryResultV1::Lineage(Box::new(lineage)).encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    let mut lineage = lineage_result();
    lineage.nodes[0].parent_lineage_id = Some(1);
    assert!(
        SimV2QueryResultV1::Lineage(Box::new(lineage))
            .encode()
            .is_err()
    );
    let mut lineage = lineage_result();
    lineage.events.reverse();
    assert!(matches!(
        SimV2QueryResultV1::Lineage(Box::new(lineage)).encode(),
        Err(ProtocolError::NonCanonicalOrdering(_))
    ));
    let mut lineage = lineage_result();
    lineage.events[2].payload = LineageEventPayloadV1::Mutation {
        lineage_id: 2,
        cell_id: 12,
        from_genome: genome_ref(),
        to_genome: genome_ref(),
    };
    assert!(
        SimV2QueryResultV1::Lineage(Box::new(lineage))
            .encode()
            .is_err()
    );

    // AnalyticsViewV1 invariants.
    let mut analytics = analytics_result();
    analytics.from_tick = 101;
    assert!(
        SimV2QueryResultV1::Analytics(Box::new(analytics))
            .encode()
            .is_err()
    );
    let mut analytics = analytics_result();
    analytics.samples.reverse();
    assert!(matches!(
        SimV2QueryResultV1::Analytics(Box::new(analytics)).encode(),
        Err(ProtocolError::NonCanonicalOrdering(_))
    ));
    let mut analytics = analytics_result();
    analytics.to_tick = 50;
    assert!(
        SimV2QueryResultV1::Analytics(Box::new(analytics))
            .encode()
            .is_err()
    );
    let mut analytics = analytics_result();
    analytics.samples[1].field_totals.reverse();
    assert!(matches!(
        SimV2QueryResultV1::Analytics(Box::new(analytics)).encode(),
        Err(ProtocolError::NonCanonicalOrdering(_))
    ));
    let mut analytics = analytics_result();
    analytics.samples.push(analytics.samples[0].clone());
    assert!(
        SimV2QueryResultV1::Analytics(Box::new(analytics))
            .encode()
            .is_err()
    );

    // MilestonesResultV1 and DetectorStateV1 invariants.
    let mut milestones = milestones_result();
    milestones.events.reverse();
    assert!(matches!(
        SimV2QueryResultV1::Milestones(Box::new(milestones)).encode(),
        Err(ProtocolError::NonCanonicalOrdering(_))
    ));
    let mut milestones = milestones_result();
    milestones.events[0].reasons.clear();
    assert!(
        SimV2QueryResultV1::Milestones(Box::new(milestones))
            .encode()
            .is_err()
    );
    let mut milestones = milestones_result();
    milestones.events[1].reasons = vec![MilestoneReasonV1::PopulationCrash {
        baseline: 40,
        population: 5,
        drop_percent: 101,
    }];
    assert!(
        SimV2QueryResultV1::Milestones(Box::new(milestones))
            .encode()
            .is_err()
    );
    let mut milestones = milestones_result();
    milestones.detector_state.as_mut().unwrap().schema_version = 2;
    assert!(matches!(
        SimV2QueryResultV1::Milestones(Box::new(milestones)).encode(),
        Err(ProtocolError::UnsupportedMessageSchemaVersion {
            message: "sim_v2_queries.detector_state",
            version: 2
        })
    ));
    let mut milestones = milestones_result();
    milestones
        .detector_state
        .as_mut()
        .unwrap()
        .cooldowns
        .reverse();
    assert!(matches!(
        SimV2QueryResultV1::Milestones(Box::new(milestones)).encode(),
        Err(ProtocolError::NonCanonicalOrdering(_))
    ));
    let mut milestones = milestones_result();
    milestones
        .detector_state
        .as_mut()
        .unwrap()
        .generation
        .per_lineage_high_water
        .reverse();
    assert!(matches!(
        SimV2QueryResultV1::Milestones(Box::new(milestones)).encode(),
        Err(ProtocolError::NonCanonicalOrdering(_))
    ));
    let mut milestones = milestones_result();
    milestones
        .detector_state
        .as_mut()
        .unwrap()
        .new_lineage
        .emitted_lineages = vec![2, 1];
    assert!(matches!(
        SimV2QueryResultV1::Milestones(Box::new(milestones)).encode(),
        Err(ProtocolError::NonCanonicalOrdering(_))
    ));

    // BranchesViewV1 invariants.
    let mut branches = branches_result();
    branches.branches.reverse();
    assert!(matches!(
        SimV2QueryResultV1::Branches(Box::new(branches)).encode(),
        Err(ProtocolError::NonCanonicalOrdering(_))
    ));
    let mut branches = branches_result();
    branches.branches[1].is_current = false;
    assert!(
        SimV2QueryResultV1::Branches(Box::new(branches))
            .encode()
            .is_err()
    );
    let mut branches = branches_result();
    branches.branches[0].is_current = true;
    assert!(
        SimV2QueryResultV1::Branches(Box::new(branches))
            .encode()
            .is_err()
    );
    let mut branches = branches_result();
    branches.branches[1].branch_name = String::new();
    assert!(
        SimV2QueryResultV1::Branches(Box::new(branches))
            .encode()
            .is_err()
    );
    let mut branches = branches_result();
    branches.branches[1].branch_name = "bad\u{0007}name".to_owned();
    assert!(
        SimV2QueryResultV1::Branches(Box::new(branches))
            .encode()
            .is_err()
    );
    let mut branches = branches_result();
    branches.world.tick_rate_hz = 0;
    assert!(
        SimV2QueryResultV1::Branches(Box::new(branches))
            .encode()
            .is_err()
    );
    let mut branches = branches_result();
    branches.world.scenario_id = "x".repeat(SIM_V2_QUERY_MAX_SCENARIO_ID_BYTES + 1);
    assert!(
        SimV2QueryResultV1::Branches(Box::new(branches))
            .encode()
            .is_err()
    );

    // TracePageV2 / TraceEntryV2 / ActionIntentPayloadV1 invariants.
    let mut trace = trace_result();
    trace.entries.reverse();
    assert!(matches!(
        SimV2QueryResultV1::TraceV2(Box::new(trace)).encode(),
        Err(ProtocolError::NonCanonicalOrdering(_))
    ));
    let mut trace = trace_result();
    trace.capacity = 0;
    assert!(
        SimV2QueryResultV1::TraceV2(Box::new(trace))
            .encode()
            .is_err()
    );
    let mut trace = trace_result();
    trace.entries[0].register_deltas.push(TraceRegisterDeltaV1 {
        register_index: 1,
        before_q16_16: 0,
        after_q16_16: 1,
    });
    assert!(matches!(
        SimV2QueryResultV1::TraceV2(Box::new(trace)).encode(),
        Err(ProtocolError::DuplicateEntry(_))
    ));
    let mut trace = trace_result();
    trace.entries[0].register_deltas[0].register_index = 16;
    assert!(
        SimV2QueryResultV1::TraceV2(Box::new(trace))
            .encode()
            .is_err()
    );
    let mut trace = trace_result();
    trace.entries[0].flags_before = 0x80;
    assert!(
        SimV2QueryResultV1::TraceV2(Box::new(trace))
            .encode()
            .is_err()
    );
    let mut trace = trace_result();
    trace.entries[0].intent = Some(ActionIntentPayloadV1::Absorb {
        channel: 16,
        amount: 1,
    });
    assert!(
        SimV2QueryResultV1::TraceV2(Box::new(trace))
            .encode()
            .is_err()
    );
    for invalid_intent in [
        ActionIntentPayloadV1::Synthesize {
            product: 16,
            amount: 0,
        },
        ActionIntentPayloadV1::Convert {
            from: 0,
            to: 16,
            amount: 0,
        },
        ActionIntentPayloadV1::Emit {
            channel: 16,
            strength: 0,
        },
        ActionIntentPayloadV1::Receive { slot: 16 },
        ActionIntentPayloadV1::Transfer {
            substance: 16,
            amount: 0,
            target: 0,
        },
        ActionIntentPayloadV1::Express { gene: 256 },
        ActionIntentPayloadV1::Silence { gene: 256 },
        ActionIntentPayloadV1::Integrate { locus: 256 },
    ] {
        assert!(invalid_intent.validate().is_err());
    }
    for valid_intent in [
        ActionIntentPayloadV1::Move {
            heading: 1,
            distance: 2,
        },
        ActionIntentPayloadV1::Rotate { delta: -1 },
        ActionIntentPayloadV1::Thrust { force: 3 },
        ActionIntentPayloadV1::Absorb {
            channel: 15,
            amount: 4,
        },
        ActionIntentPayloadV1::Synthesize {
            product: 0,
            amount: 5,
        },
        ActionIntentPayloadV1::Convert {
            from: 1,
            to: 2,
            amount: 6,
        },
        ActionIntentPayloadV1::Emit {
            channel: 7,
            strength: 8,
        },
        ActionIntentPayloadV1::Receive { slot: 15 },
        ActionIntentPayloadV1::Attach { target: 9 },
        ActionIntentPayloadV1::Detach { target: 10 },
        ActionIntentPayloadV1::Transfer {
            substance: 15,
            amount: 11,
            target: 12,
        },
        ActionIntentPayloadV1::Replicate,
        ActionIntentPayloadV1::Divide,
        ActionIntentPayloadV1::Express { gene: 255 },
        ActionIntentPayloadV1::Silence { gene: 0 },
        ActionIntentPayloadV1::Repair { amount: 13 },
        ActionIntentPayloadV1::Reinforce { amount: 14 },
        ActionIntentPayloadV1::Digest {
            target: 15,
            amount: 16,
        },
        ActionIntentPayloadV1::Puncture { target: 17 },
        ActionIntentPayloadV1::Exchange { partner: 18 },
        ActionIntentPayloadV1::Integrate { locus: 255 },
    ] {
        assert!(valid_intent.validate().is_ok());
        let mut trace = trace_result();
        trace.entries[0].intent = Some(valid_intent);
        assert!(
            SimV2QueryResultV1::TraceV2(Box::new(trace))
                .encode()
                .is_ok()
        );
    }
}

fn try_decode_queries(data: &[u8]) {
    let _ = SimV2QueryMessage::decode(data);
    let _ = SimV2QueryRequest::decode(data);
    let _ = SimV2QueryReply::decode(data);
    let _ = SimV2QueryResultV1::decode(data);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn random_bytes_never_panic_in_query_codecs(data in proptest::collection::vec(any::<u8>(), 0..=1024)) {
        try_decode_queries(&data);
    }

    #[test]
    fn random_bytes_with_query_framing_never_panic(
        kind in prop_oneof![
            Just(SimV2QueryMessageKind::Request.as_u16()),
            Just(SimV2QueryMessageKind::Reply.as_u16()),
            any::<u16>(),
        ],
        schema in 0u16..=3,
        tail in proptest::collection::vec(any::<u8>(), 0..=512),
    ) {
        let mut data = Vec::with_capacity(tail.len() + 4);
        data.extend_from_slice(&kind.to_le_bytes());
        data.extend_from_slice(&schema.to_le_bytes());
        data.extend_from_slice(&tail);
        let _ = SimV2QueryMessage::decode(&data);
    }

    #[test]
    fn random_bytes_with_query_request_prefix_exercise_payload_decoders(
        query_id in prop_oneof![
            Just(SimV2QueryId::GetCellVm.as_u16()),
            Just(SimV2QueryId::GetField.as_u16()),
            Just(SimV2QueryId::GetOrganism.as_u16()),
            Just(SimV2QueryId::GetLineage.as_u16()),
            Just(SimV2QueryId::GetAnalytics.as_u16()),
            Just(SimV2QueryId::GetMilestones.as_u16()),
            Just(SimV2QueryId::GetBranches.as_u16()),
            Just(SimV2QueryId::GetTraceV2.as_u16()),
            any::<u16>(),
        ],
        tail in proptest::collection::vec(any::<u8>(), 0..=512),
    ) {
        let valid = golden_get_cell_vm_request().encode().unwrap();
        let mut data = valid[..88].to_vec();
        data.extend_from_slice(&query_id.to_le_bytes());
        data.extend_from_slice(&tail);
        let _ = SimV2QueryRequest::decode(&data);
        let mut framed = Vec::with_capacity(data.len() + 4);
        framed.extend_from_slice(&SimV2QueryMessageKind::Request.as_u16().to_le_bytes());
        framed.extend_from_slice(&SIM_V2_QUERY_MESSAGE_SCHEMA_VERSION.to_le_bytes());
        framed.extend_from_slice(&data);
        let _ = SimV2QueryMessage::decode(&framed);
    }

    #[test]
    fn golden_query_fixture_mutations_never_panic(
        fixture_index in 0usize..11,
        byte_index in any::<prop::sample::Index>(),
        replacement in any::<u8>(),
    ) {
        let fixture: &[u8] = match fixture_index {
            0 => GET_CELL_VM_REQUEST_FIXTURE,
            1 => GET_FIELD_REQUEST_FIXTURE,
            2 => CELL_VM_REPLY_FIXTURE,
            3 => FIELD_REPLY_FIXTURE,
            4 => ORGANISM_REPLY_FIXTURE,
            5 => LINEAGE_REPLY_FIXTURE,
            6 => ANALYTICS_REPLY_FIXTURE,
            7 => MILESTONES_REPLY_FIXTURE,
            8 => BRANCHES_REPLY_FIXTURE,
            9 => TRACE_V2_REPLY_FIXTURE,
            _ => ERROR_REPLY_FIXTURE,
        };
        let mut data = fixture.to_vec();
        if !data.is_empty() {
            let index = byte_index.index(data.len());
            data[index] = replacement;
        }
        try_decode_queries(&data);
    }

    #[test]
    fn proptest_cell_vm_roundtrip(
        cell_id in any::<u64>(),
        vm_tick in any::<u64>(),
        ip in any::<u32>(),
        active_gene_seed in prop::option::of(any::<u16>()),
        halted in any::<bool>(),
        stop_reason in prop::option::of((1u16..=5).prop_map(|v| SimV2StopReason::from_u16(v).unwrap())),
        flags in 0u8..=7,
        registers in prop::collection::vec(any::<i32>(), SIM_V2_QUERY_REGISTER_COUNT),
        memory in prop::collection::vec(any::<u8>(), SIM_V2_QUERY_MEMORY_BYTES),
        fuel_q16_16 in any::<u32>(),
        faults in any::<u32>(),
        last_fault in prop::option::of((1u16..=5).prop_map(|v| SimV2VmFault::from_u16(v).unwrap())),
        genes in prop::collection::vec(
            (
                (1u16..=6).prop_map(|v| SimV2GeneState::from_u16(v).unwrap()),
                (1u16..=6).prop_map(|v| SimV2PromoterReason::from_u16(v).unwrap()),
                any::<bool>(),
            ),
            0..=16,
        ),
    ) {
        let gene_count = genes.len();
        let mut gene_states = Vec::with_capacity(gene_count);
        let mut promoter_reasons = Vec::with_capacity(gene_count);
        let mut epigenome = vec![0u8; gene_count.div_ceil(8)];
        for (index, (state, reason, active)) in genes.into_iter().enumerate() {
            gene_states.push(state);
            promoter_reasons.push(reason);
            if active {
                epigenome[index / 8] |= 1 << (index % 8);
            }
        }
        let active_gene = if gene_count == 0 {
            None
        } else {
            active_gene_seed.map(|value| value % gene_count as u16)
        };
        let result = CellVmViewV1 {
            snapshot: snapshot_ref(),
            cell_id,
            vm_tick,
            ip,
            active_gene,
            halted,
            stop_reason,
            flags,
            registers,
            memory,
            fuel_q16_16,
            faults,
            last_fault,
            gene_count: gene_count as u16,
            gene_states,
            promoter_reasons,
            epigenome,
        };
        let encoded = SimV2QueryResultV1::CellVm(Box::new(result.clone())).encode().unwrap();
        let decoded = SimV2QueryResultV1::decode(&encoded).unwrap();
        prop_assert_eq!(decoded, SimV2QueryResultV1::CellVm(Box::new(result)));
    }

    #[test]
    fn proptest_action_intent_and_trace_entry_roundtrip(
        intent in prop_oneof![
            Just(None),
            (
                any::<i32>(), any::<i32>(),
            ).prop_map(|(heading, distance)| Some(ActionIntentPayloadV1::Move { heading, distance })),
            any::<i32>().prop_map(|delta| Some(ActionIntentPayloadV1::Rotate { delta })),
            any::<i32>().prop_map(|force| Some(ActionIntentPayloadV1::Thrust { force })),
            (0u8..16, any::<i32>()).prop_map(|(channel, amount)| Some(ActionIntentPayloadV1::Absorb { channel, amount })),
            (0u8..16, any::<i32>()).prop_map(|(product, amount)| Some(ActionIntentPayloadV1::Synthesize { product, amount })),
            (0u8..16, 0u8..16, any::<i32>()).prop_map(|(from, to, amount)| Some(ActionIntentPayloadV1::Convert { from, to, amount })),
            (0u8..16, any::<i32>()).prop_map(|(channel, strength)| Some(ActionIntentPayloadV1::Emit { channel, strength })),
            (0u8..16).prop_map(|slot| Some(ActionIntentPayloadV1::Receive { slot })),
            any::<i32>().prop_map(|target| Some(ActionIntentPayloadV1::Attach { target })),
            any::<i32>().prop_map(|target| Some(ActionIntentPayloadV1::Detach { target })),
            (0u8..16, any::<i32>(), any::<i32>()).prop_map(|(substance, amount, target)| Some(ActionIntentPayloadV1::Transfer { substance, amount, target })),
            Just(Some(ActionIntentPayloadV1::Replicate)),
            Just(Some(ActionIntentPayloadV1::Divide)),
            (0u16..256).prop_map(|gene| Some(ActionIntentPayloadV1::Express { gene })),
            (0u16..256).prop_map(|gene| Some(ActionIntentPayloadV1::Silence { gene })),
            any::<i32>().prop_map(|amount| Some(ActionIntentPayloadV1::Repair { amount })),
            any::<i32>().prop_map(|amount| Some(ActionIntentPayloadV1::Reinforce { amount })),
            (any::<i32>(), any::<i32>()).prop_map(|(target, amount)| Some(ActionIntentPayloadV1::Digest { target, amount })),
            any::<i32>().prop_map(|target| Some(ActionIntentPayloadV1::Puncture { target })),
            any::<i32>().prop_map(|partner| Some(ActionIntentPayloadV1::Exchange { partner })),
            (0u16..256).prop_map(|locus| Some(ActionIntentPayloadV1::Integrate { locus })),
        ],
        flags_before in 0u8..=7,
        flags_after in 0u8..=7,
        ip_after in any::<u32>(),
        budget_before in any::<u32>(),
        budget_after in any::<u32>(),
        hit_count in any::<u32>(),
        fault in prop::option::of((1u16..=5).prop_map(|v| SimV2VmFault::from_u16(v).unwrap())),
        promoter_reason in (1u16..=6).prop_map(|v| SimV2PromoterReason::from_u16(v).unwrap()),
    ) {
        let entry = TraceEntryV2 {
            sequence: 100,
            tick: 100,
            cell_id: 7,
            genome: genome_ref(),
            gene_index: 0,
            ip_before: 3,
            ip_after,
            instruction_word: 0x1234_5678,
            flags_before,
            flags_after,
            fuel_before: 1000,
            fuel_after: 744,
            budget_before,
            budget_after,
            energy_before_q16_16: 65_536,
            energy_after_q16_16: 65_000,
            register_deltas: vec![TraceRegisterDeltaV1 {
                register_index: 1,
                before_q16_16: 0,
                after_q16_16: 65_536,
            }],
            memory_deltas: vec![TraceMemoryDeltaV1 {
                address: 0,
                before_raw: 0,
                after_raw: 42,
            }],
            intent,
            fault,
            promoter_reason,
            hit_count,
        };
        let result = TracePageV2 {
            subscription_id: SubscriptionId::new(9),
            world_epoch: 2,
            branch_id: branch_id(),
            capacity: 16_384,
            dropped_count: 2,
            entries: vec![entry],
            next_cursor: None,
        };
        let encoded = SimV2QueryResultV1::TraceV2(Box::new(result.clone())).encode().unwrap();
        let decoded = SimV2QueryResultV1::decode(&encoded).unwrap();
        prop_assert_eq!(decoded, SimV2QueryResultV1::TraceV2(Box::new(result)));
    }

    #[test]
    fn proptest_analytics_roundtrip(
        generated in prop::collection::vec(
            (
                0u64..=100,
                (any::<u32>(), any::<u32>(), any::<u32>()),
                (
                    prop::option::of(any::<i32>()),
                    prop::option::of(any::<u64>()),
                    prop::option::of(any::<i32>()),
                    prop::option::of(any::<u32>()),
                    prop::option::of(any::<i32>()),
                    prop::option::of(any::<i32>()),
                ),
                (
                    prop::option::of(any::<u64>()),
                    prop::option::of(any::<i32>()),
                    prop::option::of(any::<i32>()),
                    prop::option::of(any::<i32>()),
                    prop::option::of(any::<i32>()),
                    prop::option::of(any::<u32>()),
                    prop::option::of(any::<i32>()),
                ),
                prop::collection::vec((0u16..=200, any::<i32>()), 0..=4),
            ),
            0..=5,
        ),
        truncated in any::<bool>(),
    ) {
        let mut rows: Vec<(u64, AnalyticsSampleV1)> = generated
            .into_iter()
            .map(|row| {
                let (
                    tick,
                    (cell_count, organism_count, unique_genomes),
                    (
                        median_birth_depth_q16_16,
                        median_birth_depth_x2,
                        p95_birth_depth_q16_16,
                        max_birth_depth,
                        mean_energy_q16_16,
                        median_energy_q16_16,
                    ),
                    (
                        mean_age_ticks,
                        diversity_q16_16,
                        gini_simpson_q16_16,
                        shannon_entropy_q16_16,
                        effective_genomes_q16_16,
                        largest_organism_size,
                        mean_organism_size_q16_16,
                    ),
                    raw_totals,
                ) = row;
                let mut totals: Vec<AnalyticsFieldTotalV1> = raw_totals
                    .into_iter()
                    .map(|(field_id, total_q16_16)| AnalyticsFieldTotalV1 {
                        field_id,
                        total_q16_16,
                    })
                    .collect();
                totals.sort_by_key(|total| total.field_id);
                totals.dedup_by_key(|total| total.field_id);
                (
                    tick,
                    AnalyticsSampleV1 {
                        tick,
                        cell_count,
                        organism_count,
                        unique_genomes,
                        median_birth_depth_q16_16,
                        median_birth_depth_x2,
                        p95_birth_depth_q16_16,
                        max_birth_depth,
                        mean_energy_q16_16,
                        median_energy_q16_16,
                        mean_age_ticks,
                        diversity_q16_16,
                        gini_simpson_q16_16,
                        shannon_entropy_q16_16,
                        effective_genomes_q16_16,
                        largest_organism_size,
                        mean_organism_size_q16_16,
                        field_totals: totals,
                    },
                )
            })
            .collect();
        rows.sort_by_key(|(tick, _)| *tick);
        rows.dedup_by_key(|(tick, _)| *tick);
        let result = AnalyticsViewV1 {
            snapshot: snapshot_ref(),
            from_tick: 0,
            to_tick: 100,
            samples: rows.into_iter().map(|(_, sample)| sample).collect(),
            truncated,
        };
        let encoded = SimV2QueryResultV1::Analytics(Box::new(result.clone())).encode().unwrap();
        let decoded = SimV2QueryResultV1::decode(&encoded).unwrap();
        prop_assert_eq!(decoded, SimV2QueryResultV1::Analytics(Box::new(result)));
    }

    #[test]
    fn proptest_lineage_roundtrip(
        node_count in 1usize..=5,
        parent_seeds in prop::collection::vec(prop::option::of(0u64..=5), 1..=5),
        digests in prop::collection::vec(proptest::array::uniform32(any::<u8>()), 1..=5),
        birth_ticks in prop::collection::vec(any::<u64>(), 1..=5),
        birth_depths in prop::collection::vec(any::<u32>(), 1..=5),
        mutation_counts in prop::collection::vec(any::<u32>(), 1..=5),
        raw_events in prop::collection::vec(
            (
                0u64..=100,
                any::<u64>(),
                prop_oneof![
                    (any::<u64>(), any::<u64>(), prop::option::of(any::<u64>()), arb_genome_ref())
                        .prop_map(|(lineage_id, cell_id, parent_lineage_id, genome)| LineageEventPayloadV1::Birth { lineage_id, cell_id, parent_lineage_id, genome }),
                    (any::<u64>(), any::<u64>(), any::<u64>(), any::<u64>(), arb_genome_ref())
                        .prop_map(|(parent_cell_id, child_cell_id, parent_lineage_id, child_lineage_id, genome)| LineageEventPayloadV1::Division { parent_cell_id, child_cell_id, parent_lineage_id, child_lineage_id, genome }),
                    (any::<u64>(), any::<u64>())
                        .prop_map(|(lineage_id, cell_id)| LineageEventPayloadV1::Death { lineage_id, cell_id }),
                    (any::<u64>(), any::<u64>(), arb_genome_ref(), arb_genome_ref())
                        .prop_map(|(lineage_id, cell_id, from_genome, to_genome)| {
                            let to_genome = if from_genome == to_genome {
                                GenomeRefV1::new(to_genome.isa_version.wrapping_add(1), to_genome.digest)
                            } else {
                                to_genome
                            };
                            LineageEventPayloadV1::Mutation { lineage_id, cell_id, from_genome, to_genome }
                        }),
                    (any::<u64>(), any::<u64>(), any::<u64>(), arb_genome_ref())
                        .prop_map(|(donor_lineage_id, recipient_lineage_id, recipient_cell_id, genome)| LineageEventPayloadV1::HorizontalTransfer { donor_lineage_id, recipient_lineage_id, recipient_cell_id, genome }),
                ],
            ),
            0..=5,
        ),
        start_lineage_id in prop::option::of(any::<u64>()),
    ) {
        let n = node_count.min(parent_seeds.len()).min(digests.len()).min(birth_ticks.len()).min(birth_depths.len()).min(mutation_counts.len());
        let mut nodes = Vec::with_capacity(n);
        for index in 0..n {
            let lineage_id = index as u64 + 1;
            let parent_lineage_id = parent_seeds[index].filter(|parent| *parent < lineage_id);
            nodes.push(LineageNodeV1 {
                lineage_id,
                parent_lineage_id,
                birth_tick: birth_ticks[index],
                birth_depth: birth_depths[index],
                genome_digest: Digest::from_bytes(digests[index]),
                mutation_count: mutation_counts[index],
            });
        }
        let mut events: Vec<(u64, u64, LineageEventPayloadV1)> = raw_events;
        events.sort_by_key(|(tick, sequence, _)| (*tick, *sequence));
        events.dedup_by_key(|(tick, sequence, _)| (*tick, *sequence));
        let result = LineageViewV1 {
            snapshot: snapshot_ref(),
            start_lineage_id,
            nodes,
            events: events.into_iter().map(|(tick, sequence, payload)| LineageEventV1 { sequence, tick, payload }).collect(),
            next_cursor: None,
        };
        let encoded = SimV2QueryResultV1::Lineage(Box::new(result.clone())).encode().unwrap();
        let decoded = SimV2QueryResultV1::decode(&encoded).unwrap();
        prop_assert_eq!(decoded, SimV2QueryResultV1::Lineage(Box::new(result)));
    }

    #[test]
    fn proptest_milestones_roundtrip(
        raw_events in prop::collection::vec(
            (
                0u64..=100,
                any::<u64>(),
                prop::collection::vec(arb_milestone_reason(), 1..=3),
                (
                    any::<u32>(),
                    prop::option::of(any::<u32>()),
                    prop::option::of(any::<i32>()),
                    prop::option::of(any::<u64>()),
                    prop::option::of(any::<u32>()),
                    prop::option::of(any::<u32>()),
                    prop::option::of(any::<u64>()),
                    prop::option::of(any::<u32>()),
                    prop::option::of(any::<u64>()),
                    prop::option::of(any::<i32>()),
                    prop::option::of(any::<u32>()),
                    prop::option::of(any::<u32>()),
                ),
            ),
            0..=5,
        ),
    ) {
        let mut events: Vec<(u64, u64, Vec<MilestoneReasonV1>, MilestoneMetricsV1)> = raw_events
            .into_iter()
            .map(|(tick, sequence, reasons, metrics_tuple)| {
                let (
                    population,
                    baseline_population,
                    median_birth_depth_q16_16,
                    median_birth_depth_x2,
                    max_birth_depth,
                    generation_threshold,
                    organism_id,
                    organism_cell_count,
                    lineage_id,
                    lineage_distance_q16_16,
                    living_descendants,
                    vertical_transmissions,
                ) = metrics_tuple;
                (
                    tick,
                    sequence,
                    reasons,
                    MilestoneMetricsV1 {
                        population,
                        baseline_population,
                        median_birth_depth_q16_16,
                        median_birth_depth_x2,
                        max_birth_depth,
                        generation_threshold,
                        organism_id,
                        organism_cell_count,
                        lineage_id,
                        lineage_distance_q16_16,
                        living_descendants,
                        vertical_transmissions,
                    },
                )
            })
            .collect();
        events.sort_by_key(|(tick, sequence, _, _)| (*tick, *sequence));
        events.dedup_by_key(|(tick, sequence, _, _)| (*tick, *sequence));
        let result = MilestonesResultV1 {
            snapshot: snapshot_ref(),
            events: events
                .into_iter()
                .map(|(tick, sequence, reasons, metrics)| MilestoneEventV1 {
                    sequence,
                    tick,
                    reasons,
                    metrics,
                })
                .collect(),
            detector_state: None,
            next_cursor: None,
        };
        let encoded = SimV2QueryResultV1::Milestones(Box::new(result.clone())).encode().unwrap();
        let decoded = SimV2QueryResultV1::decode(&encoded).unwrap();
        prop_assert_eq!(decoded, SimV2QueryResultV1::Milestones(Box::new(result)));
    }
}

fn arb_genome_ref() -> impl Strategy<Value = GenomeRefV1> {
    (any::<u32>(), proptest::array::uniform32(any::<u8>()))
        .prop_map(|(isa_version, bytes)| GenomeRefV1::new(isa_version, Digest::from_bytes(bytes)))
}

fn arb_milestone_reason() -> impl Strategy<Value = MilestoneReasonV1> {
    prop_oneof![
        (any::<u32>(), any::<i32>(), prop::option::of(any::<u64>())).prop_map(
            |(threshold, median_birth_depth_q16_16, lineage_id)| {
                MilestoneReasonV1::GenerationThreshold {
                    threshold,
                    median_birth_depth_q16_16,
                    lineage_id,
                }
            }
        ),
        (any::<u32>(), any::<u32>(), 0u32..=100).prop_map(
            |(baseline, population, drop_percent)| MilestoneReasonV1::PopulationCrash {
                baseline,
                population,
                drop_percent,
            }
        ),
        any::<u32>().prop_map(|last_population| MilestoneReasonV1::Extinction { last_population }),
        (any::<u64>(), any::<u32>(), any::<u64>(), any::<bool>()).prop_map(
            |(organism_id, cell_count, sustained_ticks, reproduced)| {
                MilestoneReasonV1::FirstStableMulticellularLineage {
                    organism_id,
                    cell_count,
                    sustained_ticks,
                    reproduced,
                }
            }
        ),
        (any::<u64>(), any::<i32>(), any::<u64>()).prop_map(
            |(lineage_id, novelty_q16_16, sustained_ticks)| MilestoneReasonV1::NewLineage {
                lineage_id,
                novelty_q16_16,
                sustained_ticks,
            }
        ),
    ]
}

// ---------------------------------------------------------------------------
// VIT-83 visual phenotype extension (0x4009/0x400A, 0x5009/0x500A)
// ---------------------------------------------------------------------------

#[test]
fn visual_phenotype_golden_bytes_roundtrip_and_color_index() {
    let phenotype = visual_phenotype_at(0x90, [0x7a, 0xbe, 0xef]);
    let mut expected = Vec::with_capacity(52);
    expected.extend_from_slice(&1u16.to_le_bytes());
    expected.extend_from_slice(&1u16.to_le_bytes());
    expected.extend_from_slice(&[0x7a, 0xbe, 0xef]);
    expected.extend_from_slice(&32_768i32.to_le_bytes());
    expected.extend_from_slice(&16_384i32.to_le_bytes());
    expected.push(2);
    expected.extend_from_slice(&21_845i32.to_le_bytes());
    expected.extend_from_slice(&[0x90; 32]);
    let encoded = phenotype.encode().unwrap();
    assert_eq!(encoded, expected);
    assert_eq!(VisualPhenotypeV1::decode(&encoded).unwrap(), phenotype);
    assert_eq!(
        phenotype.color_index(),
        visual_phenotype_color_index([0x7a, 0xbe, 0xef])
    );
    assert_eq!(
        visual_phenotype_color_index([0x7a, 0xbe, 0xef]),
        ((0x7au16 >> 3) << 10) | ((0xbeu16 >> 3) << 5) | (0xefu16 >> 3)
    );

    // Every truncated prefix is a typed error, never a panic.
    for len in 0..encoded.len() {
        assert!(matches!(
            VisualPhenotypeV1::decode(&encoded[..len]),
            Err(ProtocolError::UnexpectedEof { .. })
        ));
    }
    let mut trailing = encoded.clone();
    trailing.push(0);
    assert!(matches!(
        VisualPhenotypeV1::decode(&trailing),
        Err(ProtocolError::TrailingBytes(1))
    ));
}

#[test]
fn phenotype_dtos_validate_and_reject_malformed_wire_data() {
    let base = visual_phenotype_at(0x90, [0x7a, 0xbe, 0xef]);

    for mutated in [
        VisualPhenotypeV1 {
            schema_version: 2,
            ..base
        },
        VisualPhenotypeV1 {
            palette_version: 0,
            ..base
        },
        VisualPhenotypeV1 {
            shape_class: 5,
            ..base
        },
        VisualPhenotypeV1 {
            wall_thickness_q16: -1,
            ..base
        },
        VisualPhenotypeV1 {
            wall_thickness_q16: 65_537,
            ..base
        },
        VisualPhenotypeV1 {
            wall_waviness_q16: -1,
            ..base
        },
        VisualPhenotypeV1 {
            wall_waviness_q16: 65_537,
            ..base
        },
        VisualPhenotypeV1 {
            shape_param_q16: -1,
            ..base
        },
        VisualPhenotypeV1 {
            shape_param_q16: 65_537,
            ..base
        },
    ] {
        assert!(
            mutated.validate().is_err(),
            "accepted invalid phenotype {mutated:?}"
        );
        assert!(mutated.encode().is_err());
    }
    assert!(matches!(
        VisualPhenotypeV1 {
            schema_version: 2,
            ..base
        }
        .validate(),
        Err(ProtocolError::UnsupportedMessageSchemaVersion {
            message: "sim_v2_queries.visual_phenotype",
            version: 2
        })
    ));

    // Unknown target tag in a GetPhenotype payload.
    let request = query_request(SimV2QueryPayloadV1::GetPhenotype(Box::new(
        GetPhenotypeQueryV1 {
            snapshot: snapshot_ref(),
            target: PhenotypeTargetV1::Genome(genome_ref()),
        },
    )));
    let mut bytes = request.encode().unwrap();
    let tag_offset = bytes.len() - 37;
    assert_eq!(bytes[tag_offset], 0);
    bytes[tag_offset] = 9;
    assert!(matches!(
        SimV2QueryRequest::decode(&bytes),
        Err(ProtocolError::InvalidEnumValue {
            name: "PhenotypeTargetTag",
            value: 9
        })
    ));

    // PhenotypeResultV1 and table validation invariants.
    let mut result = phenotype_result();
    result.phenotype.shape_class = 5;
    assert!(
        SimV2QueryResultV1::Phenotype(Box::new(result))
            .encode()
            .is_err()
    );

    let mut table = phenotype_table_result();
    table.palette.reverse();
    assert!(matches!(
        SimV2QueryResultV1::PhenotypeTable(Box::new(table)).encode(),
        Err(ProtocolError::NonCanonicalOrdering(_))
    ));
    let mut table = phenotype_table_result();
    table.palette[0].slot = 1;
    assert!(matches!(
        SimV2QueryResultV1::PhenotypeTable(Box::new(table)).encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    let mut table = phenotype_table_result();
    table.palette[0].color_index ^= 1;
    assert!(matches!(
        SimV2QueryResultV1::PhenotypeTable(Box::new(table)).encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    let mut table = phenotype_table_result();
    table.genomes.reverse();
    assert!(matches!(
        SimV2QueryResultV1::PhenotypeTable(Box::new(table)).encode(),
        Err(ProtocolError::NonCanonicalOrdering(_))
    ));
    let mut table = phenotype_table_result();
    table.genomes[0].slot = 1;
    assert!(matches!(
        SimV2QueryResultV1::PhenotypeTable(Box::new(table)).encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    let mut table = phenotype_table_result();
    table.cells.reverse();
    assert!(matches!(
        SimV2QueryResultV1::PhenotypeTable(Box::new(table)).encode(),
        Err(ProtocolError::NonCanonicalOrdering(_))
    ));
    let mut table = phenotype_table_result();
    table.cells[0].genome_slot = 2;
    assert!(matches!(
        SimV2QueryResultV1::PhenotypeTable(Box::new(table)).encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    let mut table = phenotype_table_result();
    table.cells[0].phenotype_slot = 2;
    assert!(matches!(
        SimV2QueryResultV1::PhenotypeTable(Box::new(table)).encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    let mut table = phenotype_table_result();
    table.palette[0].phenotype.palette_version = 2;
    assert!(matches!(
        SimV2QueryResultV1::PhenotypeTable(Box::new(table)).encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    let mut table = phenotype_table_result();
    table.schema_version = 2;
    assert!(matches!(
        SimV2QueryResultV1::PhenotypeTable(Box::new(table)).encode(),
        Err(ProtocolError::UnsupportedMessageSchemaVersion {
            message: "sim_v2_queries.phenotype_table",
            version: 2
        })
    ));

    // Oversized decoded palette count and non-dense slots are rejected.
    let encoded = SimV2QueryResultV1::PhenotypeTable(Box::new(phenotype_table_result()))
        .encode()
        .unwrap();
    // result_type(2) + snapshot_ref(48) + schema(2) + palette_version(2) = 54.
    let mut oversized = encoded.clone();
    let too_many = (SIM_V2_QUERY_MAX_PHENOTYPE_TABLE_SLOTS + 1) as u32;
    oversized[54..58].copy_from_slice(&too_many.to_le_bytes());
    assert!(matches!(
        SimV2QueryResultV1::decode(&oversized),
        Err(ProtocolError::LengthLimitExceeded { .. })
    ));
    let mut truncated = encoded.clone();
    truncated.pop();
    assert!(matches!(
        SimV2QueryResultV1::decode(&truncated),
        Err(ProtocolError::UnexpectedEof { .. })
    ));
    let mut trailing = encoded;
    trailing.push(0xff);
    assert!(matches!(
        SimV2QueryResultV1::decode(&trailing),
        Err(ProtocolError::TrailingBytes(1))
    ));
}

fn arb_visual_phenotype() -> impl Strategy<Value = VisualPhenotypeV1> {
    (
        1u16..=3,
        proptest::array::uniform3(any::<u8>()),
        0i32..=65_536,
        0i32..=65_536,
        0u8..=4,
        0i32..=65_536,
        proptest::array::uniform32(any::<u8>()),
    )
        .prop_map(
            |(
                palette_version,
                rgb8,
                wall_thickness_q16,
                wall_waviness_q16,
                shape_class,
                shape_param_q16,
                digest,
            )| VisualPhenotypeV1 {
                schema_version: VISUAL_PHENOTYPE_SCHEMA_VERSION,
                palette_version,
                rgb8,
                wall_thickness_q16,
                wall_waviness_q16,
                shape_class,
                shape_param_q16,
                phenotype_digest: digest,
            },
        )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn proptest_visual_phenotype_and_get_phenotype_roundtrip(
        phenotype in arb_visual_phenotype(),
        cell_id in any::<u64>(),
        is_cell in any::<bool>(),
        cassette_present in any::<bool>(),
    ) {
        let encoded = phenotype.encode().unwrap();
        prop_assert_eq!(VisualPhenotypeV1::decode(&encoded).unwrap(), phenotype);

        let target = if is_cell {
            PhenotypeTargetV1::Cell { cell_id }
        } else {
            PhenotypeTargetV1::Genome(genome_ref())
        };
        let request = query_request(SimV2QueryPayloadV1::GetPhenotype(Box::new(
            GetPhenotypeQueryV1 {
                snapshot: snapshot_ref(),
                target,
            },
        )));
        let request_bytes = request.encode().unwrap();
        prop_assert_eq!(SimV2QueryRequest::decode(&request_bytes).unwrap(), request);

        let result = PhenotypeResultV1 {
            snapshot: snapshot_ref(),
            genome: genome_ref(),
            cell_id: is_cell.then_some(cell_id),
            cassette_present,
            phenotype,
        };
        let result = SimV2QueryResultV1::Phenotype(Box::new(result));
        let result_bytes = result.encode().unwrap();
        prop_assert_eq!(SimV2QueryResultV1::decode(&result_bytes).unwrap(), result);
    }
}

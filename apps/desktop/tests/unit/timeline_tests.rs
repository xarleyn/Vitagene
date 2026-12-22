//! VIT-69 tests: SimBridge v2 query transport against a real SimHost, pure
//! deterministic Timeline/Analytics/Milestones/Event Log state and golden view
//! models, honest Unavailable/empty/error paths, i18n parity, palette/shortcut
//! wiring and real-bridge preview/restore/fork UX smoke.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use gpui::{KeyDownEvent, Keystroke, Modifiers, TestApp, TestAppWindow};
use vitagene_protocol::sim::{
    CheckpointSummaryV1, GenomeRefV1, JobStateV1, SimErrorCode, SimErrorV1, SimState, SnapshotRefV1,
};
use vitagene_protocol::sim_v2::SimV2ErrorCode;
use vitagene_protocol::sim_v2_queries::{
    AnalyticsFieldTotalV1, AnalyticsSampleV1, AnalyticsViewV1, BranchSummaryV1, BranchesViewV1,
    CooldownEntryV1, CrashDetectorStateV1, DetectorStateV1, EmittedCountEntryV1,
    ExtinctionDetectorStateV1, GenerationDetectorStateV1, LineageEventPayloadV1, LineageEventV1,
    LineageNodeV1, LineageViewV1, MilestoneEventV1, MilestoneMetricsV1, MilestoneReasonV1,
    MilestonesResultV1, MulticellularDetectorStateV1, NewLineageDetectorStateV1,
    SimV2LineageEventKind, SimV2MilestoneCategory, SimV2Topology, WorldMetadataViewV1,
};
use vitagene_protocol::{BranchId, CheckpointId, CheckpointReason, Digest, WorldId};
use vitagene_scheduler::{HOST_BRANCH_ID, HOST_WORLD_ID};

use crate::checkpoints::LastCheckpointAction;
use crate::command_palette::{
    PaletteAction, PaletteContext, PaletteGroup, build_palette_entries, filter_entries,
};
use crate::i18n::{Language, catalog_parity_report, tr};
use crate::sim_bridge::{
    BridgeConfig, CheckpointSupport, SimBridge, V2BridgeError, V2BridgeResult,
};
use crate::timeline::{
    AnalyticsMetric, EventLogFilter, TIMELINE_ANALYTICS_MAX_SAMPLES, TimelineFocus,
    TimelineLoadState, TimelineQueryKind, TimelineState, TimelineTab, ValueMode,
    analytics_gap_notices, build_analytics_charts, build_detector_statuses,
    build_event_log_entries, build_milestone_cards, event_log_gap_notices, format_metric_value,
    format_q16_16, format_query_error, milestone_gap_notices, replay_availability,
};
use crate::{Overlay, UiSession, VitageneDesktop};

struct TestDir {
    path: PathBuf,
}

impl TestDir {
    fn new(tag: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "vitagene-timeline-test-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temp dir");
        Self { path }
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn wait_until(mut predicate: impl FnMut() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if predicate() {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(3));
    }
}

fn wait_v2(bridge: &SimBridge, request_id: u128) -> Result<V2BridgeResult, V2BridgeError> {
    let mut result = None;
    wait_until(
        || {
            for reply in bridge.take_v2_results() {
                if reply.request_id == request_id {
                    result = Some(reply.result);
                    return true;
                }
            }
            false
        },
        "v2 query reply",
    );
    result.expect("v2 reply captured")
}

fn v2_core_error(error: V2BridgeError) -> SimErrorCode {
    match error {
        V2BridgeError::V2(error) => match error.code {
            SimV2ErrorCode::Core(code) => code,
            other => panic!("expected core error code, got {other:?}"),
        },
        V2BridgeError::Sim(error) => panic!("expected V2 domain error, got Sim({error:?})"),
    }
}

fn sample_snapshot(
    world_epoch: u64,
    branch_id: BranchId,
    tick: u64,
    revision: u64,
) -> SnapshotRefV1 {
    SnapshotRefV1 {
        world_epoch,
        branch_id,
        tick,
        revision,
        snapshot_token: None,
    }
}

fn analytics_sample(tick: u64, cell_count: u32) -> AnalyticsSampleV1 {
    AnalyticsSampleV1 {
        tick,
        cell_count,
        organism_count: 2,
        unique_genomes: 1,
        median_birth_depth_q16_16: Some(0),
        median_birth_depth_x2: Some(0),
        p95_birth_depth_q16_16: Some(0),
        max_birth_depth: Some(0),
        mean_energy_q16_16: Some(1_048_576),
        median_energy_q16_16: Some(524_288),
        mean_age_ticks: Some(12),
        diversity_q16_16: Some(32_768),
        gini_simpson_q16_16: Some(32_768),
        shannon_entropy_q16_16: Some(0),
        effective_genomes_q16_16: Some(65_536),
        largest_organism_size: Some(4),
        mean_organism_size_q16_16: Some(4 * 65_536),
        field_totals: vec![AnalyticsFieldTotalV1 {
            field_id: 1,
            total_q16_16: 12_345,
        }],
    }
}

fn golden_analytics_view() -> AnalyticsViewV1 {
    let branch = BranchId::from_bytes(*b"golden-branch-01");
    let mut first = analytics_sample(0, 10);
    first.max_birth_depth = Some(1);
    let mut second = analytics_sample(60, 16);
    second.median_birth_depth_q16_16 = Some(32_768);
    second.median_birth_depth_x2 = Some(1);
    second.max_birth_depth = Some(2);
    second.mean_energy_q16_16 = Some(2_097_152);
    second.mean_age_ticks = Some(30);
    second.diversity_q16_16 = Some(65_536);
    second.gini_simpson_q16_16 = Some(49_152);
    let mut third = analytics_sample(180, 12);
    third.median_birth_depth_q16_16 = Some(98_304);
    third.median_birth_depth_x2 = Some(3);
    third.max_birth_depth = Some(3);
    third.mean_energy_q16_16 = None;
    third.median_energy_q16_16 = None;
    third.mean_age_ticks = Some(42);
    third.diversity_q16_16 = Some(21_845);
    third.gini_simpson_q16_16 = Some(43_690);
    third.effective_genomes_q16_16 = Some(98_304);
    third.field_totals = vec![AnalyticsFieldTotalV1 {
        field_id: 2,
        total_q16_16: 9_000,
    }];
    AnalyticsViewV1 {
        snapshot: sample_snapshot(1, branch, 300, 300),
        from_tick: 0,
        to_tick: 300,
        samples: vec![first, second, third],
        truncated: false,
    }
}

#[test]
fn analytics_charts_golden_views_and_raw_displayed_metadata() {
    let view = golden_analytics_view();
    view.validate().expect("golden view valid");
    let raw_charts = build_analytics_charts(&view, Language::En, ValueMode::Raw);
    assert_eq!(raw_charts.len(), AnalyticsMetric::ALL.len());
    let cell = raw_charts
        .iter()
        .find(|chart| chart.metric == AnalyticsMetric::CellCount)
        .expect("cell_count chart");
    assert_eq!(cell.sparkline, "▁█▃");
    assert_eq!(cell.latest_raw, Some(12));
    assert_eq!(cell.latest_value_raw.as_deref(), Some("12 cells"));
    assert_eq!(cell.latest_value_displayed.as_deref(), Some("12 cells"));
    assert_eq!(cell.min_raw, Some(10));
    assert_eq!(cell.max_raw, Some(16));
    assert_eq!(cell.min_sample_delta_ticks, Some(60));
    assert_eq!(cell.spacing_gaps, vec![(60, 180)]);
    assert_eq!(cell.present_count, 3);
    assert_eq!(cell.missing_count, 0);
    assert_eq!(cell.metadata_lines(Language::En)[0], "UNIT: cells");
    assert!(
        cell.metadata_lines(Language::En)[3]
            .contains("GetAnalytics (0x4005) -> AnalyticsViewV1 -> AnalyticsSampleV1.cell_count")
    );
    assert_eq!(
        cell.golden_dump(Language::En),
        "\
Cell count = 12 cells
sparkline = ▁█▃
UNIT: cells
RAW UNIT: cells
DISPLAYED UNIT: cells
SOURCE: GetAnalytics (0x4005) -> AnalyticsViewV1 -> AnalyticsSampleV1.cell_count
AGGREGATION: none — one raw recorded sample per tick (no UI resampling or smoothing)
WINDOW: 0..=300 (snapshot tick 300)
SAMPLES: 3 (present: 3 · missing: 0)
LATEST RAW: 12 cells (180) · LATEST DISPLAYED: 12 cells · SHOWN: RAW
RAW RANGE: 10..16 (raw min..max) · min Δt: 60
SPACING GAPS: 1 (60->180)
"
    );

    // Raw vs Displayed: Q16.16 median birth depth 98304 raw = 1.500 depth.
    let depth = raw_charts
        .iter()
        .find(|chart| chart.metric == AnalyticsMetric::MedianBirthDepth)
        .expect("median_birth_depth chart");
    assert_eq!(
        depth.latest_value_raw.as_deref(),
        Some("98304 Q16.16 depth")
    );
    assert_eq!(depth.latest_value_displayed.as_deref(), Some("1.500 depth"));
    assert_eq!(depth.latest_display.as_deref(), Some("98304 Q16.16 depth"));
    let displayed_charts = build_analytics_charts(&view, Language::En, ValueMode::Displayed);
    let depth_displayed = displayed_charts
        .iter()
        .find(|chart| chart.metric == AnalyticsMetric::MedianBirthDepth)
        .expect("median_birth_depth displayed");
    assert_eq!(
        depth_displayed.latest_display.as_deref(),
        Some("1.500 depth")
    );
    assert_eq!(depth_displayed.unit, "depth");
    assert!(
        depth_displayed
            .metadata_lines(Language::En)
            .iter()
            .any(|line| line.contains("SHOWN: DISPLAYED"))
    );
    // Exact ×2 depth displayed as 1.5 depth while raw remains 3 depth ×2 (u64).
    let x2 = raw_charts
        .iter()
        .find(|chart| chart.metric == AnalyticsMetric::MedianBirthDepthX2)
        .expect("x2 chart");
    assert_eq!(x2.latest_value_raw.as_deref(), Some("3 depth ×2 (u64)"));
    assert_eq!(x2.latest_value_displayed.as_deref(), Some("1.5 depth"));

    // Missing value is explicit (·), never zero; latest energy at tick 180 is None.
    let energy = raw_charts
        .iter()
        .find(|chart| chart.metric == AnalyticsMetric::MeanEnergy)
        .expect("mean energy chart");
    assert_eq!(energy.sparkline, "▁█·");
    assert_eq!(energy.present_count, 2);
    assert_eq!(energy.missing_count, 1);
    assert_eq!(energy.latest_raw, None);
    assert_eq!(energy.latest_display, None);
    assert_eq!(energy.latest_value_raw, None);
    assert_eq!(energy.latest_value_displayed, None);
    assert_eq!(
        energy.metadata_lines(Language::En)[7],
        "LATEST RAW: Unavailable (180) · LATEST DISPLAYED: Unavailable · SHOWN: RAW"
    );
    assert!(energy.points[2].formatted.is_none());

    let notices = analytics_gap_notices(&view, Language::En);
    assert!(
        notices
            .iter()
            .any(|n| n.contains("History is host in-memory"))
    );
    assert!(
        notices
            .iter()
            .any(|n| n.contains("Field totals are attached only"))
    );
    assert!(
        notices
            .iter()
            .any(|n| n.contains("never replaced with zero"))
    );
    assert!(
        notices
            .iter()
            .any(|n| n.contains("60->180") && n.contains("min Δt=60"))
    );
    assert!(!notices.iter().any(|n| n.contains("Truncated")));
}

#[test]
fn analytics_empty_truncated_and_fixed_point_formatting_are_honest() {
    let branch = BranchId::from_bytes(*b"empty-branch-001");
    let empty = AnalyticsViewV1 {
        snapshot: sample_snapshot(3, branch, 20, 20),
        from_tick: 10,
        to_tick: 20,
        samples: Vec::new(),
        truncated: true,
    };
    empty.validate().unwrap();
    let notices = analytics_gap_notices(&empty, Language::En);
    assert!(
        notices
            .iter()
            .any(|n| n.contains("Truncated: host returned 0 samples"))
    );
    assert!(
        notices
            .iter()
            .any(|n| n.contains("No recorded MetricRow samples in window 10..=20"))
    );
    let charts = build_analytics_charts(&empty, Language::En, ValueMode::Displayed);
    assert!(charts.iter().all(|chart| chart.latest_display.is_none()));
    assert!(charts.iter().all(|chart| chart.sparkline.is_empty()));
    assert!(charts.iter().all(|chart| chart.present_count == 0));

    // Q16.16 helper uses deterministic integer rounding.
    assert_eq!(format_q16_16(0, 3), "0.000");
    assert_eq!(format_q16_16(65_536, 3), "1.000");
    assert_eq!(format_q16_16(98_304, 3), "1.500");
    assert_eq!(format_q16_16(-32_768, 3), "-0.500");
    assert_eq!(format_q16_16(i64::from(i32::MIN), 3), "-32768.000");
    assert_eq!(
        format_metric_value(
            AnalyticsMetric::MeanEnergy,
            65_536,
            ValueMode::Displayed,
            Language::En
        ),
        "1.000 E"
    );
    assert_eq!(
        format_metric_value(
            AnalyticsMetric::MeanEnergy,
            65_536,
            ValueMode::Raw,
            Language::Ru
        ),
        "65536 Q16.16 E"
    );
}

fn golden_milestones() -> MilestonesResultV1 {
    let branch = BranchId::from_bytes(*b"milestone-branch");
    let event = MilestoneEventV1 {
        sequence: 2,
        tick: 600,
        reasons: vec![
            MilestoneReasonV1::GenerationThreshold {
                threshold: 100,
                median_birth_depth_q16_16: 65_536,
                lineage_id: Some(7),
            },
            MilestoneReasonV1::PopulationCrash {
                baseline: 40,
                population: 7,
                drop_percent: 82,
            },
        ],
        metrics: MilestoneMetricsV1 {
            population: 7,
            baseline_population: Some(40),
            median_birth_depth_q16_16: Some(65_536),
            median_birth_depth_x2: Some(2),
            max_birth_depth: Some(3),
            generation_threshold: Some(100),
            organism_id: None,
            organism_cell_count: None,
            lineage_id: Some(7),
            lineage_distance_q16_16: Some(22_937),
            living_descendants: None,
            vertical_transmissions: None,
        },
    };
    let detector = DetectorStateV1 {
        schema_version: 1,
        generation: GenerationDetectorStateV1 {
            overall_high_water_q16_16: Some(0),
            overall_high_water_x2: Some(0),
            per_lineage_high_water: Vec::new(),
            next_generation_threshold: 100,
            highest_threshold_emitted: 100,
            per_lineage_next_threshold: Vec::new(),
            per_lineage_highest_threshold_emitted: Vec::new(),
        },
        crash: CrashDetectorStateV1 {
            samples: Vec::new(),
            armed: true,
            saved_baseline: Some(40),
            rearm_streak: 0,
            cooldown_until_tick: Some(4200),
            last_trigger_tick: Some(600),
            last_sample_tick: Some(600),
            highest_population: 40,
        },
        extinction: ExtinctionDetectorStateV1 {
            seen_life: true,
            emitted: false,
            last_nonzero_population: 7,
            previous_positive: true,
        },
        multicellular: MulticellularDetectorStateV1 {
            emitted: false,
            streaks: Vec::new(),
        },
        new_lineage: NewLineageDetectorStateV1 {
            emitted_lineages: Vec::new(),
            streaks: Vec::new(),
        },
        cooldowns: vec![CooldownEntryV1 {
            category: SimV2MilestoneCategory::Generation,
            last_emitted_tick: 600,
        }],
        emitted_counts: vec![
            EmittedCountEntryV1 {
                category: SimV2MilestoneCategory::Generation,
                count: 1,
            },
            EmittedCountEntryV1 {
                category: SimV2MilestoneCategory::PopulationCrash,
                count: 1,
            },
        ],
    };
    MilestonesResultV1 {
        snapshot: sample_snapshot(4, branch, 600, 600),
        events: vec![event],
        detector_state: Some(detector),
        next_cursor: Some(vec![1, 2, 3]),
    }
}

#[test]
fn milestone_cards_detector_status_evidence_and_unavailable_provenance() {
    let result = golden_milestones();
    result.validate().expect("milestone fixture valid");
    let cards = build_milestone_cards(&result.events, Language::En);
    assert_eq!(cards.len(), 1);
    let card = &cards[0];
    assert_eq!(card.tick, 600);
    assert_eq!(card.sequence, 2);
    assert_eq!(card.categories, vec!["Generation", "Population crash"]);
    assert_eq!(card.reasons.len(), 2);
    assert!(card.reasons[0].summary.contains("GenerationThreshold"));
    assert!(card.reasons[0].summary.contains("threshold=100"));
    assert!(card.reasons[0].summary.contains("1.000 (raw 65536 Q16.16)"));
    assert!(card.reasons[1].summary.contains("PopulationCrash"));
    assert!(card.reasons[1].summary.contains("drop_percent=82%"));
    assert!(card.source.contains("GetMilestones (0x4006)"));
    assert!(card.selection_origin.contains("SelectionOrigin"));
    assert!(card.selection_origin.contains("Unavailable"));
    assert!(card.provenance.contains("Provenance"));
    assert!(card.provenance.contains("Unavailable"));
    assert!(card.provisional_note.contains("Provisional"));
    assert!(card.provisional_note.contains("not labelled"));
    let population = card
        .evidence
        .iter()
        .find(|row| row.label == "population")
        .unwrap();
    assert_eq!(population.value, "7 cells");
    let baseline = card
        .evidence
        .iter()
        .find(|row| row.label == "baseline_population")
        .unwrap();
    assert_eq!(baseline.value, "40");
    let organism = card
        .evidence
        .iter()
        .find(|row| row.label == "organism_id")
        .unwrap();
    assert_eq!(organism.value, "Unavailable");
    let distance = card
        .evidence
        .iter()
        .find(|row| row.label == "lineage_distance")
        .unwrap();
    assert!(distance.value.contains("0.350 (raw 22937 Q16.16)"));

    let statuses = build_detector_statuses(
        result.detector_state.as_ref().expect("detector state"),
        Language::En,
    );
    assert_eq!(statuses.len(), 5);
    let generation = statuses
        .iter()
        .find(|status| status.category == SimV2MilestoneCategory::Generation)
        .unwrap();
    assert_eq!(generation.emitted_count, 1);
    assert_eq!(generation.cooldown_last_tick, Some(600));
    assert!(
        generation
            .status_line
            .contains("next_generation_threshold=100")
    );
    assert!(generation.selection_origin.contains("Unavailable"));
    let crash = statuses
        .iter()
        .find(|status| status.category == SimV2MilestoneCategory::PopulationCrash)
        .unwrap();
    assert_eq!(crash.emitted_count, 1);
    assert!(crash.status_line.contains("armed=true"));
    assert!(crash.status_line.contains("saved_baseline=40"));
    let extinction = statuses
        .iter()
        .find(|status| status.category == SimV2MilestoneCategory::Extinction)
        .unwrap();
    assert!(extinction.status_line.contains("last_nonzero_population=7"));
    let notices = milestone_gap_notices(Language::En);
    assert_eq!(notices.len(), 3);
    assert!(notices.iter().any(|n| n.contains("SelectionOrigin")));
    assert!(notices.iter().any(|n| n.contains("DetectorConfig replay")));

    // Empty milestone list stays empty, detector state still renders separately.
    let empty = MilestonesResultV1 {
        snapshot: result.snapshot.clone(),
        events: Vec::new(),
        detector_state: result.detector_state.clone(),
        next_cursor: None,
    };
    empty.validate().unwrap();
    assert!(build_milestone_cards(&empty.events, Language::En).is_empty());
}

fn golden_lineage() -> LineageViewV1 {
    let branch = BranchId::from_bytes(*b"lineage-branch-1");
    let genome = GenomeRefV1 {
        isa_version: 1,
        digest: Digest::from_bytes([0xAB; 32]),
    };
    let other_genome = GenomeRefV1 {
        isa_version: 1,
        digest: Digest::from_bytes([0xCD; 32]),
    };
    let node = LineageNodeV1 {
        lineage_id: 1,
        parent_lineage_id: None,
        birth_tick: 0,
        birth_depth: 0,
        genome_digest: Digest::from_bytes([0xAB; 32]),
        mutation_count: 0,
    };
    let events = vec![
        LineageEventV1 {
            sequence: 1,
            tick: 0,
            payload: LineageEventPayloadV1::Birth {
                lineage_id: 1,
                cell_id: 1,
                parent_lineage_id: None,
                genome: genome.clone(),
            },
        },
        LineageEventV1 {
            sequence: 2,
            tick: 60,
            payload: LineageEventPayloadV1::Division {
                parent_cell_id: 1,
                child_cell_id: 9,
                parent_lineage_id: 1,
                child_lineage_id: 2,
                genome: genome.clone(),
            },
        },
        LineageEventV1 {
            sequence: 3,
            tick: 61,
            payload: LineageEventPayloadV1::Death {
                lineage_id: 2,
                cell_id: 9,
            },
        },
        LineageEventV1 {
            sequence: 4,
            tick: 62,
            payload: LineageEventPayloadV1::Mutation {
                lineage_id: 2,
                cell_id: 1,
                from_genome: genome.clone(),
                to_genome: other_genome.clone(),
            },
        },
        LineageEventV1 {
            sequence: 5,
            tick: 63,
            payload: LineageEventPayloadV1::HorizontalTransfer {
                donor_lineage_id: 1,
                recipient_lineage_id: 2,
                recipient_cell_id: 1,
                genome: other_genome,
            },
        },
    ];
    LineageViewV1 {
        snapshot: sample_snapshot(2, branch, 100, 100),
        start_lineage_id: None,
        nodes: vec![node],
        events,
        next_cursor: Some(vec![9, 9]),
    }
}

#[test]
fn event_log_identity_filter_and_gap_notices() {
    let view = golden_lineage();
    view.validate().expect("lineage fixture valid");
    let all = build_event_log_entries(
        &view.snapshot,
        &view.events,
        Language::En,
        EventLogFilter::All,
    );
    assert_eq!(all.len(), 5);
    let branch_hex = view.snapshot.branch_id.to_hex();
    for (index, entry) in all.iter().enumerate() {
        assert_eq!(entry.world_epoch, 2);
        assert_eq!(entry.branch_id_hex, branch_hex);
        assert_eq!(entry.sequence, index as u64 + 1);
        assert!(entry.identity_line().contains("world_epoch=2"));
        assert!(
            entry
                .identity_line()
                .contains(&format!("branch_id={branch_hex}"))
        );
        assert!(
            entry
                .identity_line()
                .contains(&format!("seq={}", index + 1))
        );
    }
    assert_eq!(all[0].kind, SimV2LineageEventKind::Birth);
    assert_eq!(all[0].glyph, "✚");
    assert!(all[0].detail.contains("lineage_id=1"));
    assert!(all[1].detail.contains("parent_cell_id=1"));
    assert!(all[1].detail.contains("child_cell_id=9"));
    assert!(all[2].detail.contains("cell_id=9"));
    assert_eq!(all[4].kind, SimV2LineageEventKind::HorizontalTransfer);
    assert!(all[4].detail.contains("donor_lineage_id=1"));
    assert!(all[4].detail.contains("recipient_cell_id=1"));
    let division = build_event_log_entries(
        &view.snapshot,
        &view.events,
        Language::En,
        EventLogFilter::Division,
    );
    assert_eq!(division.len(), 1);
    assert_eq!(division[0].kind_label, "Division");
    let hgt = build_event_log_entries(
        &view.snapshot,
        &view.events,
        Language::En,
        EventLogFilter::HorizontalTransfer,
    );
    assert_eq!(hgt.len(), 1);
    assert_eq!(hgt[0].kind_label, "HorizontalTransfer");
    let none = build_event_log_entries(&view.snapshot, &[], Language::En, EventLogFilter::All);
    assert!(none.is_empty());
    let notices = event_log_gap_notices(Language::En);
    assert_eq!(notices.len(), 3);
    assert!(notices.iter().any(|n| n.contains("No full event journal")));
    assert!(notices.iter().any(|n| n.contains("session-scoped")));
    assert!(notices.iter().any(|n| n.contains("incomplete")));
}

#[test]
fn timeline_state_handles_context_loading_errors_empty_and_paging() {
    let mut state = TimelineState::new();
    assert_eq!(state.analytics_state, TimelineLoadState::Idle);
    let world = WorldId::from_bytes(*b"timeline-world-1");
    let branch = BranchId::from_bytes(*b"timeline-branch1");
    let changed = state.observe_context(
        Some(world),
        Some(branch),
        Some(0),
        10,
        10,
        SimState::Paused,
        CheckpointSupport::Available {
            directory: "repo".to_owned(),
        },
    );
    assert!(!changed);
    assert!(state.is_available());

    // Loading then typed Unavailable (demo-style CheckpointUnavailable).
    state.mark_request(TimelineQueryKind::Analytics, 11);
    assert_eq!(state.analytics_state, TimelineLoadState::Loading);
    assert!(state.is_pending(11));
    assert!(!state.on_query_reply(
        999,
        Ok(V2BridgeResult::Analytics(Box::new(golden_analytics_view())))
    ));
    let unavailable = V2BridgeError::Sim(SimErrorV1 {
        code: SimErrorCode::CheckpointUnavailable,
        retryable: false,
        detail: "no query support".to_owned(),
    });
    assert!(state.on_query_reply(11, Err(unavailable.clone())));
    assert_eq!(state.analytics_state, TimelineLoadState::Unavailable);
    let error = state.analytics_error.clone().expect("error recorded");
    assert!(
        format_query_error(Language::En, "timeline.source.get_analytics", &error)
            .contains("CheckpointUnavailable")
    );
    assert!(
        format_query_error(Language::En, "timeline.source.get_analytics", &error)
            .contains("UNAVAILABLE")
    );
    assert!(state.analytics_view.is_none());

    // Retryable domain error from host V2 body.
    state.mark_request(TimelineQueryKind::Analytics, 12);
    let stale = V2BridgeError::Sim(SimErrorV1 {
        code: SimErrorCode::StaleSnapshot,
        retryable: true,
        detail: "stale".to_owned(),
    });
    assert!(state.on_query_reply(12, Err(stale)));
    assert_eq!(state.analytics_state, TimelineLoadState::Error);
    assert_eq!(
        state.analytics_error.as_ref().unwrap().code_name(),
        "StaleSnapshot"
    );
    assert!(state.analytics_error.as_ref().unwrap().retryable());

    // Empty analytics result is Empty, not fabricated values.
    let empty_view = AnalyticsViewV1 {
        snapshot: sample_snapshot(0, branch, 10, 10),
        from_tick: 0,
        to_tick: 10,
        samples: Vec::new(),
        truncated: false,
    };
    state.mark_request(TimelineQueryKind::Analytics, 13);
    assert!(state.on_query_reply(13, Ok(V2BridgeResult::Analytics(Box::new(empty_view)))));
    assert_eq!(state.analytics_state, TimelineLoadState::Empty);
    assert!(state.analytics_view.is_some());

    // Loaded analytics result.
    state.mark_request(TimelineQueryKind::Analytics, 14);
    assert!(state.on_query_reply(
        14,
        Ok(V2BridgeResult::Analytics(Box::new(golden_analytics_view())))
    ));
    assert_eq!(state.analytics_state, TimelineLoadState::Loaded);

    // Lineage first page + paged append.
    state.mark_request(TimelineQueryKind::Lineage, 15);
    let lineage = golden_lineage();
    assert!(state.on_query_reply(15, Ok(V2BridgeResult::Lineage(Box::new(lineage.clone())))));
    assert_eq!(state.lineage_state, TimelineLoadState::Loaded);
    assert_eq!(state.lineage_events.len(), 5);
    assert_eq!(state.lineage_nodes.len(), 1);
    assert_eq!(state.lineage_next_cursor, Some(vec![9, 9]));
    state.mark_request(TimelineQueryKind::LineageMore, 16);
    let mut next = golden_lineage();
    next.events = vec![LineageEventV1 {
        sequence: 6,
        tick: 64,
        payload: LineageEventPayloadV1::Death {
            lineage_id: 1,
            cell_id: 1,
        },
    }];
    next.next_cursor = None;
    assert!(state.on_query_reply(16, Ok(V2BridgeResult::Lineage(Box::new(next)))));
    assert_eq!(state.lineage_events.len(), 6);
    assert_eq!(state.lineage_next_cursor, None);
    let filtered = {
        state.event_filter = EventLogFilter::Death;
        state.lineage_event_entries(Language::En)
    };
    assert_eq!(filtered.len(), 2);
    state.event_filter = EventLogFilter::All;

    // Milestones first page + append.
    state.mark_request(TimelineQueryKind::Milestones, 17);
    let milestones = golden_milestones();
    assert!(state.on_query_reply(
        17,
        Ok(V2BridgeResult::Milestones(Box::new(milestones.clone())))
    ));
    assert_eq!(state.milestones_state, TimelineLoadState::Loaded);
    assert_eq!(state.milestones_events.len(), 1);
    assert!(state.milestones_detector.is_some());

    // Branches result.
    state.mark_request(TimelineQueryKind::Branches, 18);
    let branches = BranchesViewV1 {
        snapshot: sample_snapshot(0, branch, 10, 10),
        world: WorldMetadataViewV1 {
            world_id: world,
            seed: 42,
            tick_rate_hz: 60,
            chunk_size: 16,
            width_chunks: 2,
            height_chunks: 2,
            topology: SimV2Topology::Toroidal,
            scenario_id: "default".to_owned(),
            isa_version: 1,
            ruleset_version: 1,
            ruleset_hash: Digest::from_bytes([0x11; 32]),
            determinism_profile: "deterministic".to_owned(),
        },
        current_branch_id: branch,
        branches: vec![BranchSummaryV1 {
            branch_id: branch,
            branch_name: "main".to_owned(),
            parent_branch_id: None,
            fork_checkpoint_id: None,
            head_checkpoint_id: None,
            is_current: true,
        }],
        next_cursor: Some(vec![1]),
    };
    assert!(state.on_query_reply(18, Ok(V2BridgeResult::Branches(Box::new(branches.clone())))));
    assert_eq!(state.branches_state, TimelineLoadState::Loaded);
    assert_eq!(state.branches_view.as_ref().unwrap().branches.len(), 1);
    let mut checkpoints =
        crate::checkpoints::CheckpointsState::new(state.checkpoint_support.clone());
    checkpoints.observe_context(world, branch, 0, 10, 10);
    checkpoints.observe_branch_page(state.take_branch_page().unwrap());
    assert!(state.take_branch_page().is_none());
    let other = BranchId::from_bytes([0xfe; 16]);
    let mut next = branches.clone();
    next.branches[0].branch_id = other;
    next.branches[0].branch_name = "saved fork".to_owned();
    next.branches[0].is_current = false;
    next.next_cursor = None;
    state.mark_next_branch_page(19);
    assert!(state.on_query_reply(19, Ok(V2BridgeResult::Branches(Box::new(next.clone())))));
    checkpoints.observe_branch_page(state.take_branch_page().unwrap());
    assert_eq!(state.earlier_branches, branches.branches);
    assert!(checkpoints.select_browse_branch(other));
    assert_eq!(checkpoints.active_branch, Some(branch));
    assert_eq!(checkpoints.branches.len(), 2);
    // A late page must not replace a newer list or cross the epoch boundary.
    state.mark_request(TimelineQueryKind::Branches, 20);
    state.mark_request(TimelineQueryKind::Branches, 21);
    assert!(!state.on_query_reply(20, Ok(V2BridgeResult::Branches(Box::new(next)))));
    assert!(state.on_query_reply(21, Ok(V2BridgeResult::Branches(Box::new(branches.clone())))));
    assert!(state.take_branch_page().is_some());
    state.mark_next_branch_page(22);
    assert!(state.on_query_reply(22, Ok(V2BridgeResult::Branches(Box::new(branches.clone())))));
    assert_eq!(state.branches_state, TimelineLoadState::Error);
    assert!(state.take_branch_page().is_none());
    state.mark_request(TimelineQueryKind::Branches, 23);

    // Context change clears cached data and flags refresh.
    let changed = state.observe_context(
        Some(world),
        Some(branch),
        Some(1),
        0,
        0,
        SimState::Paused,
        CheckpointSupport::Available {
            directory: "repo".to_owned(),
        },
    );
    assert!(changed);
    assert!(state.needs_refresh());
    assert!(state.take_refresh_needed());
    assert!(state.analytics_view.is_none());
    assert!(state.lineage_events.is_empty());
    assert!(state.milestones_events.is_empty());
    assert!(state.branches_view.is_none());
    assert!(state.earlier_branches.is_empty());
    assert!(!state.on_query_reply(23, Ok(V2BridgeResult::Branches(Box::new(branches)))));
    assert_eq!(state.analytics_state, TimelineLoadState::Idle);

    // Send error is mapped honestly.
    state.on_send_error(TimelineQueryKind::Branches, unavailable);
    assert_eq!(state.branches_state, TimelineLoadState::Unavailable);
    assert!(!state.needs_refresh());

    // Waiting snapshot helpers.
    state.mark_waiting_for_snapshot();
    assert!(state.needs_attention());
    state.clear_waiting_for_snapshot();
    assert!(!state.needs_attention());
}

#[test]
fn replay_stays_unavailable_with_metadata_only_compatibility_lines() {
    let branch = BranchId::from_bytes(*b"replay-branch-01");
    let world = WorldMetadataViewV1 {
        world_id: HOST_WORLD_ID,
        seed: 42,
        tick_rate_hz: 60,
        chunk_size: 16,
        width_chunks: 2,
        height_chunks: 2,
        topology: SimV2Topology::Bounded,
        scenario_id: "default".to_owned(),
        isa_version: 1,
        ruleset_version: 1,
        ruleset_hash: Digest::from_bytes([0x22; 32]),
        determinism_profile: "profile-a".to_owned(),
    };
    let checkpoint = CheckpointSummaryV1 {
        checkpoint_id: CheckpointId::from_bytes([3; 32]),
        world_id: HOST_WORLD_ID,
        branch_id: branch,
        tick: 5,
        sim_time_q32_32: 0,
        reasons: vec![CheckpointReason::Manual],
        parent_checkpoint_id: None,
        engine_build_id: "build-1".to_owned(),
        ruleset_hash: Digest::from_bytes([0x22; 32]),
        isa_version: 1,
        snapshot_schema_version: 2,
        determinism_profile: "profile-a".to_owned(),
        state_hash: Digest::from_bytes([0x33; 32]),
        section_count: 2,
        label: Some("cp".to_owned()),
        pinned: true,
    };
    let matching = replay_availability(Some(&checkpoint), Some(&world), Language::En);
    assert!(!matching.available);
    assert!(matching.reason.contains("no replay query/command"));
    assert!(
        matching
            .compatibility_lines
            .iter()
            .any(|line| line.contains("MATCH"))
    );
    assert!(
        matching
            .compatibility_lines
            .iter()
            .any(|line| line.contains("journal segment") || line.contains("Journal segment"))
    );
    assert!(
        !matching
            .compatibility_lines
            .iter()
            .any(|line| line.contains("MISMATCH"))
    );

    let mut mismatch = checkpoint.clone();
    mismatch.ruleset_hash = Digest::from_bytes([0x99; 32]);
    mismatch.isa_version = 2;
    mismatch.determinism_profile = "profile-b".to_owned();
    let mismatched = replay_availability(Some(&mismatch), Some(&world), Language::Ru);
    assert!(!mismatched.available);
    assert!(
        mismatched
            .compatibility_lines
            .iter()
            .any(|line| line.contains("НЕ СОВПАДАЕТ"))
    );

    let missing = replay_availability(None, Some(&world), Language::En);
    assert!(!missing.available);
    assert!(
        missing
            .compatibility_lines
            .first()
            .unwrap()
            .contains("Compatibility metadata Unavailable")
    );
}

#[test]
fn timeline_panel_title_and_summary_avoid_status_telemetry_duplication() {
    for language in Language::ALL {
        let title = tr(language, "panel.timeline");
        assert_eq!(
            title,
            if language == Language::En {
                "Population"
            } else {
                "Популяция"
            }
        );
        assert!(!title.to_uppercase().contains("FRAME SUMMARY"));
        assert!(!title.to_uppercase().contains("SIMFRAMEV1"));

        let summary = tr(language, "timeline.summary_game");
        assert!(
            !summary.contains("{}"),
            "hint must be self-contained: {summary}"
        );
        let upper = summary.to_uppercase();
        for duplicate in ["TICK", "CELLS", "STATE", "SPEED", "FPS", "SIMFRAMEV1"] {
            assert!(
                !upper.contains(duplicate),
                "{language:?} timeline summary duplicates status telemetry {duplicate}: {summary}"
            );
        }
        assert!(!tr(language, "timeline.summary_game").contains("⟦missing:"));
    }
    // Dev Mode keeps the technical field summary without repeating status telemetry.
    let dev_summary = tr(Language::En, "timeline.summary");
    assert!(dev_summary.contains("FIELD TILES"));
    assert!(!dev_summary.contains("TICK") && !dev_summary.contains("CELLS"));
}

#[test]
fn timeline_i18n_catalog_parity_and_labels() {
    catalog_parity_report().expect("EN/RU catalog parity");
    let mut keys: Vec<&'static str> = vec![
        "palette.action.open_timeline",
        "panel.timeline",
        "timeline.rail",
        "timeline.summary_game",
        "timeline.title",
        "timeline.subtitle",
        "timeline.protocol_badge",
        "timeline.hint",
        "timeline.refresh",
        "timeline.loading",
        "timeline.loading_more",
        "timeline.load_more",
        "timeline.more_available",
        "timeline.waiting_snapshot",
        "timeline.truncated",
        "timeline.complete",
        "timeline.error",
        "timeline.error.class.unavailable",
        "timeline.error.class.retryable",
        "timeline.error.class.terminal",
        "timeline.value.unavailable",
        "timeline.yes",
        "timeline.no",
        "timeline.none",
        "timeline.field.unit",
        "timeline.field.raw_unit",
        "timeline.field.displayed_unit",
        "timeline.field.source",
        "timeline.field.aggregation",
        "timeline.field.window",
        "timeline.field.snapshot",
        "timeline.field.snapshot_tick",
        "timeline.field.samples",
        "timeline.field.present",
        "timeline.field.missing",
        "timeline.field.latest_raw",
        "timeline.field.latest_displayed",
        "timeline.field.shown",
        "timeline.field.range",
        "timeline.field.spacing_min_delta",
        "timeline.field.spacing_gaps",
        "timeline.field.sparkline",
        "timeline.analytics.metadata_title",
        "timeline.analytics.aggregation",
        "timeline.analytics.sparkline_note",
        "timeline.analytics.empty",
        "timeline.analytics.field_totals",
        "timeline.analytics.field_totals_note",
        "timeline.analytics.field_total",
        "timeline.analytics.field_totals_empty",
        "timeline.analytics.gap.truncated",
        "timeline.analytics.gap.truncated_short",
        "timeline.analytics.gap.empty",
        "timeline.analytics.gap.history_limited",
        "timeline.analytics.gap.missing",
        "timeline.analytics.gap.field_totals_history",
        "timeline.analytics.gap.spacing",
        "timeline.milestones.detectors_title",
        "timeline.milestones.detector_unavailable",
        "timeline.milestones.empty",
        "timeline.milestones.evidence",
        "timeline.milestones.emitted_count",
        "timeline.milestones.cooldown",
        "timeline.milestones.selection_origin",
        "timeline.milestones.selection_origin_unavailable",
        "timeline.milestones.provenance",
        "timeline.milestones.provenance_unavailable",
        "timeline.milestones.card_provisional",
        "timeline.milestones.gap.replay",
        "timeline.milestones.gap.provisional",
        "timeline.milestones.gap.origin",
        "timeline.events.title",
        "timeline.events.source_note",
        "timeline.events.identity",
        "timeline.events.count",
        "timeline.events.nodes_count",
        "timeline.events.filter",
        "timeline.events.empty",
        "timeline.events.empty_filter",
        "timeline.events.gap.no_journal",
        "timeline.events.gap.session_capture",
        "timeline.events.gap.lineage_incomplete",
        "timeline.timeline.title",
        "timeline.timeline.preview_note",
        "timeline.timeline.last_action",
        "timeline.host_state",
        "timeline.timeline.world_title",
        "timeline.timeline.scenario",
        "timeline.timeline.world_seed",
        "timeline.timeline.tick_rate",
        "timeline.timeline.chunk_size",
        "timeline.timeline.dimensions",
        "timeline.timeline.topology",
        "timeline.timeline.isa_version",
        "timeline.timeline.ruleset_version",
        "timeline.timeline.ruleset_hash",
        "timeline.timeline.determinism_profile",
        "timeline.timeline.current_branch",
        "timeline.timeline.branches_title",
        "timeline.timeline.branches_empty",
        "timeline.timeline.checkpoints_title",
        "timeline.timeline.checkpoints_loading",
        "timeline.timeline.checkpoints_empty",
        "timeline.timeline.preview_title",
        "timeline.timeline.preview_button",
        "timeline.timeline.preview_empty",
        "timeline.timeline.checkpoint_id",
        "timeline.timeline.label",
        "timeline.timeline.tick",
        "timeline.timeline.branch_id",
        "timeline.timeline.state_hash",
        "timeline.timeline.reasons",
        "timeline.timeline.pinned",
        "timeline.timeline.parent",
        "timeline.timeline.engine_build",
        "timeline.timeline.schema_version",
        "timeline.timeline.section_count",
        "timeline.timeline.replay_title",
        "timeline.replay.unavailable_detail",
        "timeline.replay.match",
        "timeline.replay.mismatch",
        "timeline.replay.compat.metadata_only",
        "timeline.replay.compat.ruleset_hash",
        "timeline.replay.compat.isa_version",
        "timeline.replay.compat.determinism_profile",
        "timeline.replay.compat.unavailable",
        "timeline.replay.compat.journal_unavailable",
        "timeline.timeline.restore_button",
        "timeline.timeline.fork_button",
        "timeline.timeline.fork_placeholder",
    ];
    for tab in TimelineTab::ALL {
        keys.push(tab.label_key());
        let _ = tab.id();
    }
    for focus in TimelineFocus::ALL {
        keys.push(focus.label_key());
    }
    for filter in EventLogFilter::ALL {
        keys.push(filter.label_key());
        let _ = filter.id();
    }
    for metric in AnalyticsMetric::ALL {
        keys.push(metric.label_key());
        keys.push(metric.raw_unit_key());
        keys.push(metric.displayed_unit_key());
        assert!(!metric.id().is_empty());
    }
    for state in [
        TimelineLoadState::Idle,
        TimelineLoadState::Loading,
        TimelineLoadState::Loaded,
        TimelineLoadState::Empty,
        TimelineLoadState::Unavailable,
        TimelineLoadState::Error,
    ] {
        keys.push(state.label_key());
        assert!(!state.glyph().is_empty());
    }
    for mode in ValueMode::ALL {
        keys.push(mode.label_key());
    }
    for kind in [
        SimV2LineageEventKind::Birth,
        SimV2LineageEventKind::Division,
        SimV2LineageEventKind::Death,
        SimV2LineageEventKind::Mutation,
        SimV2LineageEventKind::HorizontalTransfer,
    ] {
        keys.push(match kind {
            SimV2LineageEventKind::Birth => "timeline.events.kind.birth",
            SimV2LineageEventKind::Division => "timeline.events.kind.division",
            SimV2LineageEventKind::Death => "timeline.events.kind.death",
            SimV2LineageEventKind::Mutation => "timeline.events.kind.mutation",
            SimV2LineageEventKind::HorizontalTransfer => "timeline.events.kind.hgt",
        });
    }
    for key in &keys {
        for lang in Language::ALL {
            let text = tr(lang, key);
            assert!(!text.contains("⟦missing:"), "{lang:?} missing {key}");
            assert!(!text.contains("⟦EN fallback:"), "{lang:?} fallback {key}");
        }
    }
    // Technical IDs and units remain untranslated/stable.
    assert_eq!(
        TimelineTab::from_id("event_log"),
        Some(TimelineTab::EventLog)
    );
    assert_eq!(ValueMode::from_id("displayed"), Some(ValueMode::Displayed));
    assert_eq!(
        tr(Language::Ru, "timeline.unit.q16_depth"),
        "Q16.16 глубина"
    );
    assert_eq!(tr(Language::En, "timeline.unit.e"), "E");
}

#[test]
fn timeline_ui_session_preferences_persist_and_palette_has_entry() {
    let mut session = UiSession::new(Language::En);
    session.timeline_tab = TimelineTab::EventLog;
    session.timeline_value_mode = ValueMode::Displayed;
    let persisted = session.persist_local();
    assert!(persisted.contains("timeline_tab=event_log"));
    assert!(persisted.contains("timeline_value_mode=displayed"));
    let mut restored = UiSession::new(Language::En);
    restored.restore_local(&persisted).unwrap();
    assert_eq!(restored.timeline_tab, TimelineTab::EventLog);
    assert_eq!(restored.timeline_value_mode, ValueMode::Displayed);
    // Legacy session without timeline keys restores defaults.
    let mut legacy = UiSession::new(Language::Ru);
    legacy
        .restore_local("version=1\nlanguage=en\ncollapsed=000000\n")
        .unwrap();
    assert_eq!(legacy.timeline_tab, TimelineTab::Analytics);
    assert_eq!(legacy.timeline_value_mode, ValueMode::Raw);
    let mut invalid = UiSession::new(Language::En);
    assert!(invalid.restore_local("timeline_tab=nope\n").is_err());
    assert!(invalid.restore_local("timeline_value_mode=nope\n").is_err());
    assert_eq!(invalid.timeline_tab, TimelineTab::Analytics);

    let layout = crate::ui_session::PanelLayout::default();
    let paused = PaletteContext::new(SimState::Paused, true, false, true, false);
    for lang in Language::ALL {
        let entries = build_palette_entries(paused, &layout, lang);
        let entry = entries
            .iter()
            .find(|entry| entry.id == "settings.timeline")
            .expect("timeline palette entry");
        assert_eq!(entry.action, Some(PaletteAction::OpenTimeline));
        assert_eq!(entry.shortcut, Some("Ctrl+Shift+T"));
        assert!(entry.is_executable());
        assert_eq!(entry.group, PaletteGroup::Settings);
        assert!(!filter_entries(&entries, "timeline").is_empty());
    }
    // Capability-driven analytics palette entry is available on a v2 host.
    let entries = build_palette_entries(paused, &layout, Language::En);
    let analytics = entries
        .iter()
        .find(|entry| entry.id == "action.analytics")
        .expect("analytics action entry");
    assert!(analytics.is_executable());
    assert_eq!(analytics.action, Some(PaletteAction::OpenAnalytics));
}

fn open_desktop(bridge: SimBridge) -> (TestApp, TestAppWindow<VitageneDesktop>) {
    let mut app = TestApp::new();
    let mut window =
        app.open_window(|window, cx| VitageneDesktop::new_for_test(window, cx, bridge));
    window.update(|view, _, _| {
        view.poll_requested = false;
    });
    window.draw();
    (app, window)
}

fn key_event(key: &str, modifiers: Modifiers) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: Keystroke {
            modifiers,
            key: key.to_owned(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    }
}

fn pump(
    window: &mut TestAppWindow<VitageneDesktop>,
    what: &str,
    mut done: Box<dyn FnMut(&VitageneDesktop) -> bool>,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let mut finished = false;
        window.update(|view, _, cx| {
            view.poll_bridge(Instant::now());
            finished = done(view);
            cx.notify();
        });
        if finished {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(4));
    }
}

#[test]
fn extinction_running_world_opens_chronicle_once_even_with_sparse_frames() {
    use crate::sim_bridge::SchedulerBackend;
    use vitagene_scheduler::{G0_PHOTOTROPH_ASM, SimConfig, SimHost, Simulation};
    let mut config = SimConfig {
        initial_cells: 1,
        max_cells: 4,
        ..SimConfig::default()
    };
    config.cell.maintenance_cost_raw = config.cell.initial_energy_raw * 2;
    let sim = Simulation::from_asm(config, G0_PHOTOTROPH_ASM).unwrap();
    let backend = SchedulerBackend::from_host(SimHost::spawn(sim).unwrap());
    let (mut app, mut window) =
        open_desktop(SimBridge::spawn(Box::new(backend), BridgeConfig::default()));
    pump(
        &mut window,
        "startup",
        Box::new(|v| v.frames.observations.is_some()),
    );
    window.update(|view, _, _| {
        view.bridge.play().unwrap();
    });
    pump(
        &mut window,
        "extinction",
        Box::new(|v| {
            v.frames
                .observations
                .as_ref()
                .is_some_and(|o| o.extinction.is_some())
        }),
    );
    window.update(|view, _, cx| {
        assert_eq!(view.bridge.status().state, SimState::Paused);
        assert_eq!(view.bridge.status().tick, 1);
        view.on_animation_frame(cx);
        assert_eq!(view.ui.overlay, Overlay::Timeline);
        assert_eq!(view.timeline.tab, TimelineTab::Chronicle);
    });
    for lang in Language::ALL {
        window.update(|view, _, cx| {
            view.ui.language = lang;
            cx.notify();
        });
        window.draw();
    }
    window.update(|view, _, cx| {
        view.close_overlay(cx);
        view.on_animation_frame(cx);
        assert_eq!(view.ui.overlay, Overlay::None);
    });
    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn chronicle_receives_real_mutations_on_step_and_opens_in_both_languages() {
    use crate::sim_bridge::SchedulerBackend;
    use vitagene_scheduler::{G0_PHOTOTROPH_ASM, SimConfig, SimHost, Simulation};
    let mut config = SimConfig {
        initial_cells: 1,
        max_cells: 16,
        ..SimConfig::default()
    };
    config.offspring.mutation_enabled = true;
    config.offspring.mutation_rate_ppm = 1_000_000;
    let sim = Simulation::from_asm(config, G0_PHOTOTROPH_ASM).unwrap();
    let backend = SchedulerBackend::from_host(SimHost::spawn(sim).unwrap());
    let (mut app, mut window) =
        open_desktop(SimBridge::spawn(Box::new(backend), BridgeConfig::default()));
    pump(
        &mut window,
        "first frame",
        Box::new(|v| v.frames.observations.is_some()),
    );
    window.update(|view, window, cx| {
        window.focus(&view.focus_handle, cx);
        view.on_root_key_down(
            &key_event(
                "t",
                Modifiers {
                    control: true,
                    shift: true,
                    ..Modifiers::none()
                },
            ),
            window,
            cx,
        );
        view.timeline_handle_key(&key_event("5", Modifiers::none()), cx);
        assert_eq!(view.timeline.tab, TimelineTab::Chronicle);
        view.bridge.step(150).unwrap();
    });
    pump(
        &mut window,
        "mutation stories",
        Box::new(|v| {
            v.frames
                .observations
                .as_ref()
                .is_some_and(|r| r.tick == 150)
        }),
    );
    for lang in Language::ALL {
        window.update(|view, _, cx| {
            let r = view.frames.observations.as_ref().unwrap();
            assert_eq!(r.tick, view.frames.current_frame.as_ref().unwrap().tick);
            assert!(r.gas.is_none() && r.seasonal_phase.is_none());
            assert!(
                r.chronicle
                    .stories
                    .iter()
                    .any(|f| f.parent == 1 && f.birth_tick <= r.tick)
            );
            view.ui.language = lang;
            cx.notify();
        });
        window.draw();
    }
    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn timeline_shortcut_palette_render_and_demo_unavailable_states() {
    let (mut app, mut window) = open_desktop(SimBridge::spawn_demo(4));
    window.update(|view, window, cx| {
        window.focus(&view.focus_handle, cx);
        // Ctrl+Shift+T opens the Timeline overlay.
        view.on_root_key_down(
            &key_event(
                "t",
                Modifiers {
                    control: true,
                    shift: true,
                    ..Modifiers::none()
                },
            ),
            window,
            cx,
        );
        assert_eq!(view.ui.overlay, Overlay::Timeline);
        assert_eq!(view.timeline.tab, TimelineTab::Analytics);
        assert_eq!(view.timeline.focus, TimelineFocus::Tabs);
        // Keyboard tab switching, focus cycling and raw/displayed toggle.
        view.timeline_handle_key(&key_event("2", Modifiers::none()), cx);
        assert_eq!(view.timeline.tab, TimelineTab::Milestones);
        assert_eq!(view.ui.timeline_tab, TimelineTab::Milestones);
        view.timeline_handle_key(&key_event("3", Modifiers::none()), cx);
        assert_eq!(view.timeline.tab, TimelineTab::EventLog);
        view.timeline_handle_key(&key_event("4", Modifiers::none()), cx);
        assert_eq!(view.timeline.tab, TimelineTab::Timeline);
        view.timeline_handle_key(&key_event("1", Modifiers::none()), cx);
        assert_eq!(view.timeline.tab, TimelineTab::Analytics);
        view.timeline_handle_key(&key_event("tab", Modifiers::none()), cx);
        assert_eq!(view.timeline.focus, TimelineFocus::Metrics);
        view.timeline_handle_key(&key_event("r", Modifiers::none()), cx);
        assert_eq!(view.timeline.value_mode, ValueMode::Displayed);
        assert_eq!(view.ui.timeline_value_mode, ValueMode::Displayed);
        view.timeline_handle_key(&key_event("r", Modifiers::none()), cx);
        assert_eq!(view.timeline.value_mode, ValueMode::Raw);
        view.ui.close_overlay();
        // Palette action also opens Timeline.
        view.invoke_palette_action(PaletteAction::OpenTimeline, cx);
        assert_eq!(view.ui.overlay, Overlay::Timeline);
        cx.notify();
    });
    // Demo backend has no v2 query support: pump until the honest
    // CheckpointUnavailable replies land, then render every tab.
    pump(
        &mut window,
        "demo timeline unavailable",
        Box::new(|view| {
            view.timeline.analytics_state == TimelineLoadState::Unavailable
                && view.timeline.milestones_state == TimelineLoadState::Unavailable
                && view.timeline.lineage_state == TimelineLoadState::Unavailable
                && view.timeline.branches_state == TimelineLoadState::Unavailable
        }),
    );
    window.update(|view, _, cx| {
        for (name, error) in [
            ("analytics", view.timeline.analytics_error.as_ref()),
            ("milestones", view.timeline.milestones_error.as_ref()),
            ("lineage", view.timeline.lineage_error.as_ref()),
            ("branches", view.timeline.branches_error.as_ref()),
        ] {
            let error = error.unwrap_or_else(|| panic!("{name} error recorded"));
            assert_eq!(error.code_name(), "CheckpointUnavailable");
        }
        assert!(view.timeline.analytics_view.is_none());
        assert!(view.timeline.milestones_events.is_empty());
        assert!(view.timeline.lineage_events.is_empty());
        assert!(view.timeline.branches_view.is_none());
        // No fabricated data on any tab.
        for tab in TimelineTab::ALL {
            view.timeline.tab = tab;
            cx.notify();
        }
    });
    for tab in TimelineTab::ALL {
        window.update(|view, _, cx| {
            view.timeline.tab = tab;
            cx.notify();
        });
        window.draw();
    }
    window.update(|view, window, cx| {
        view.on_root_key_down(&key_event("escape", Modifiers::none()), window, cx);
        assert_eq!(view.ui.overlay, Overlay::None);
    });
    window.draw();
    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn sim_bridge_v2_queries_roundtrip_and_typed_errors_against_real_host() {
    let dir = TestDir::new("bridge-v2-queries");
    let bridge = SimBridge::spawn_scheduler_with_config(BridgeConfig {
        repository_path: Some(dir.path.clone()),
        ..BridgeConfig::default()
    })
    .expect("scheduler bridge spawns");
    assert!(bridge.status().checkpoint_support.is_available());
    wait_until(
        || {
            let status = bridge.status();
            status.subscription.is_some()
                && status.branch_id == Some(HOST_BRANCH_ID)
                && status.world_epoch.is_some()
        },
        "initial subscription/frame",
    );
    bridge.step(60).unwrap();
    wait_until(
        || {
            let status = bridge.status();
            status.state == SimState::Paused
                && status.tick == 60
                && status.revision == 60
                && !status.pending_any()
        },
        "step to tick 60",
    );
    let status = bridge.status();
    let snapshot = SnapshotRefV1 {
        world_epoch: status.world_epoch.unwrap(),
        branch_id: status.branch_id.unwrap(),
        tick: status.tick,
        revision: status.revision,
        snapshot_token: None,
    };

    let request_id = bridge
        .v2_query_analytics(snapshot.clone(), 0, snapshot.tick, 1024)
        .expect("analytics query queued");
    let analytics = match wait_v2(&bridge, request_id).expect("analytics reply") {
        V2BridgeResult::Analytics(view) => *view,
        other => panic!("expected Analytics result, got {other:?}"),
    };
    analytics.validate().unwrap();
    assert_eq!(analytics.snapshot, snapshot);
    assert_eq!(analytics.from_tick, 0);
    assert_eq!(analytics.to_tick, 60);
    let sample = analytics
        .samples
        .iter()
        .find(|sample| sample.tick == 60)
        .expect("tick 60 analytics sample");
    assert!(sample.cell_count >= 8);
    assert!(!analytics.truncated);
    let charts = build_analytics_charts(&analytics, Language::En, ValueMode::Raw);
    let cell_chart = charts
        .iter()
        .find(|chart| chart.metric == AnalyticsMetric::CellCount)
        .unwrap();
    assert_eq!(cell_chart.sample_count, analytics.samples.len());
    assert_eq!(cell_chart.latest_raw, Some(i64::from(sample.cell_count)));

    let request_id = bridge
        .v2_query_milestones(snapshot.clone(), true, 256, None)
        .expect("milestones query queued");
    let milestones = match wait_v2(&bridge, request_id).expect("milestones reply") {
        V2BridgeResult::Milestones(view) => *view,
        other => panic!("expected Milestones result, got {other:?}"),
    };
    milestones.validate().unwrap();
    assert_eq!(milestones.snapshot, snapshot);
    let detector = milestones.detector_state.as_ref().expect("detector state");
    assert_eq!(detector.schema_version, 1);
    assert!(detector.crash.armed);
    assert!(detector.extinction.seen_life);
    assert_eq!(detector.generation.next_generation_threshold, 100);
    assert!(
        milestones
            .events
            .windows(2)
            .all(|pair| (pair[0].tick, pair[0].sequence) < (pair[1].tick, pair[1].sequence))
    );

    let request_id = bridge
        .v2_query_lineage(snapshot.clone(), None, true, 256, None)
        .expect("lineage query queued");
    let lineage = match wait_v2(&bridge, request_id).expect("lineage reply") {
        V2BridgeResult::Lineage(view) => *view,
        other => panic!("expected Lineage result, got {other:?}"),
    };
    lineage.validate().unwrap();
    assert_eq!(lineage.snapshot, snapshot);
    assert!(!lineage.nodes.is_empty());
    assert!(!lineage.events.is_empty());
    assert!(
        lineage
            .events
            .iter()
            .any(|event| matches!(event.payload, LineageEventPayloadV1::Birth { .. }))
    );
    let entries = build_event_log_entries(
        &lineage.snapshot,
        &lineage.events,
        Language::En,
        EventLogFilter::All,
    );
    assert_eq!(entries.len(), lineage.events.len());
    assert!(
        entries
            .iter()
            .all(|entry| entry.world_epoch == snapshot.world_epoch)
    );

    let request_id = bridge
        .v2_query_branches(snapshot.clone(), 64, None)
        .expect("branches query queued");
    let branches = match wait_v2(&bridge, request_id).expect("branches reply") {
        V2BridgeResult::Branches(view) => *view,
        other => panic!("expected Branches result, got {other:?}"),
    };
    branches.validate().unwrap();
    assert_eq!(branches.snapshot, snapshot);
    assert_eq!(branches.world.world_id, HOST_WORLD_ID);
    assert_eq!(branches.world.seed, 42);
    assert_eq!(branches.world.tick_rate_hz, 60);
    assert_eq!(branches.world.scenario_id, "default");
    assert_eq!(branches.current_branch_id, HOST_BRANCH_ID);
    assert!(
        branches
            .branches
            .iter()
            .any(|branch| branch.branch_id == HOST_BRANCH_ID && branch.is_current)
    );

    // Stale snapshot and stale epoch surface typed host V2 errors.
    let mut stale = snapshot.clone();
    stale.tick = stale.tick.saturating_sub(1);
    stale.revision = stale.revision.saturating_sub(1);
    let request_id = bridge
        .v2_query_branches(stale, 64, None)
        .expect("stale query queued");
    let error = wait_v2(&bridge, request_id).expect_err("stale snapshot rejected");
    assert_eq!(v2_core_error(error), SimErrorCode::StaleSnapshot);

    let mut stale_epoch = snapshot.clone();
    stale_epoch.world_epoch = stale_epoch.world_epoch.saturating_add(1);
    let request_id = bridge
        .v2_query_branches(stale_epoch, 64, None)
        .expect("stale epoch query queued");
    let error = wait_v2(&bridge, request_id).expect_err("stale epoch rejected");
    assert_eq!(v2_core_error(error), SimErrorCode::StaleEpoch);

    // Invalid payload is rejected by bridge-side protocol validation.
    let error = bridge
        .v2_query_analytics(snapshot.clone(), 5, 4, 1024)
        .expect_err("from_tick > to_tick rejected");
    match error {
        V2BridgeError::Sim(error) => assert_eq!(error.code, SimErrorCode::InvalidPayload),
        other => panic!("expected Sim InvalidPayload, got {other:?}"),
    }
    let error = bridge
        .v2_query_analytics(snapshot.clone(), 0, 60, 0)
        .expect_err("max_samples 0 rejected");
    match error {
        V2BridgeError::Sim(error) => assert_eq!(error.code, SimErrorCode::InvalidPayload),
        other => panic!("expected Sim InvalidPayload, got {other:?}"),
    }

    // Malformed cursor is rejected by the host with a typed V2 InvalidPayload.
    let request_id = bridge
        .v2_query_lineage(snapshot.clone(), None, true, 256, Some(vec![0u8; 12]))
        .expect("malformed cursor query queued");
    let error = wait_v2(&bridge, request_id).expect_err("malformed cursor rejected");
    assert_eq!(v2_core_error(error), SimErrorCode::InvalidPayload);

    // Demo backend reports typed CheckpointUnavailable (no fabricated reply).
    let demo = SimBridge::spawn_demo(4);
    let request_id = demo
        .v2_query_branches(snapshot, 64, None)
        .expect("demo query queued");
    let error = wait_v2(&demo, request_id).expect_err("demo query unavailable");
    match error {
        V2BridgeError::Sim(error) => {
            assert_eq!(error.code, SimErrorCode::CheckpointUnavailable);
        }
        other => panic!("expected Sim CheckpointUnavailable, got {other:?}"),
    }
    // Default constants unchanged for UI request sizing.
    assert_eq!(TIMELINE_ANALYTICS_MAX_SAMPLES, 1024);

    drop(bridge);
    drop(demo);
}

#[test]
fn timeline_overlay_preview_restore_fork_through_real_bridge() {
    let dir = TestDir::new("ui-flow");
    let bridge = SimBridge::spawn_scheduler_with_config(BridgeConfig {
        repository_path: Some(dir.path.clone()),
        ..BridgeConfig::default()
    })
    .expect("bridge spawns");
    let (mut app, mut window) = open_desktop(bridge);
    pump(
        &mut window,
        "initial frame",
        Box::new(|view| {
            let status = view.bridge.status();
            status.subscription.is_some() && status.branch_id == Some(HOST_BRANCH_ID)
        }),
    );
    window.update(|view, _, cx| {
        view.open_timeline(cx);
        assert_eq!(view.ui.overlay, Overlay::Timeline);
        assert!(view.timeline.is_available());
        view.bridge.step(2).unwrap();
        cx.notify();
    });
    pump(
        &mut window,
        "step to tick 2 and timeline queries loaded",
        Box::new(|view| {
            let status = view.bridge.status();
            let timeline = &view.timeline;
            status.state == SimState::Paused
                && status.tick == 2
                && !status.pending_any()
                && timeline.branches_state == TimelineLoadState::Loaded
                && timeline.milestones_loaded
                && timeline.lineage_loaded
                && matches!(
                    timeline.analytics_state,
                    TimelineLoadState::Loaded | TimelineLoadState::Empty
                )
                && view.checkpoints.list_loaded
        }),
    );
    window.update(|view, _, _| {
        let timeline = &view.timeline;
        assert_eq!(timeline.active_branch, Some(HOST_BRANCH_ID));
        let branches = timeline.branches_view.as_ref().expect("branches view");
        assert_eq!(branches.world.seed, 42);
        assert_eq!(branches.current_branch_id, HOST_BRANCH_ID);
        assert_eq!(branches.world.scenario_id, "default");
        assert!(!timeline.lineage_events.is_empty());
        assert!(timeline.milestones_detector.is_some());
    });
    // Save a checkpoint through the existing VIT-80 Save path, then use the
    // Timeline preview/restore/fork actions.
    window.update(|view, _, cx| {
        view.checkpoints.save_draft.label = "tl-save".to_owned();
        view.checkpoints_save_action(cx);
        cx.notify();
    });
    pump(
        &mut window,
        "checkpoint saved and listed",
        Box::new(|view| {
            matches!(
                view.checkpoints.last_action,
                LastCheckpointAction::Saved { .. }
            ) && view.checkpoints.checkpoints.len() == 1
                && view
                    .checkpoints
                    .job
                    .as_ref()
                    .is_some_and(|job| job.status.state == JobStateV1::Committed)
        }),
    );
    let checkpoint_id = window.update(|view, _, cx| {
        let checkpoint_id = view.checkpoints.checkpoints[0].checkpoint_id;
        assert_eq!(view.checkpoints.checkpoints[0].tick, 2);
        view.timeline_select_checkpoint_action(checkpoint_id, cx);
        view.timeline_preview_action(cx);
        cx.notify();
        checkpoint_id
    });
    pump(
        &mut window,
        "checkpoint preview details loaded",
        Box::new(move |view| {
            view.checkpoints
                .inspected_checkpoint
                .as_ref()
                .is_some_and(|summary| {
                    summary.checkpoint_id == checkpoint_id
                        && summary.tick == 2
                        && summary.label.as_deref() == Some("tl-save")
                })
        }),
    );
    // Preview is not Restore: world epoch/tick unchanged until Restore.
    window.update(|view, _, _| {
        let status = view.bridge.status();
        assert_eq!(status.world_epoch, Some(0));
        assert_eq!(status.state, SimState::Paused);
        assert_eq!(status.tick, 2);
    });
    window.update(|view, _, cx| {
        view.timeline_restore_action(cx);
        cx.notify();
    });
    pump(
        &mut window,
        "timeline restore completed paused epoch 1 and refreshed",
        Box::new(move |view| {
            let status = view.bridge.status();
            matches!(
                view.checkpoints.last_action,
                LastCheckpointAction::Restored { checkpoint_id: id, .. } if id == checkpoint_id
            ) && status.state == SimState::Paused
                && status.world_epoch == Some(1)
                && status.tick == 2
                && view.timeline.active_epoch == Some(1)
                && view.timeline.branches_state == TimelineLoadState::Loaded
                && view
                    .timeline
                    .branches_view
                    .as_ref()
                    .is_some_and(|branches| branches.snapshot.world_epoch == 1)
        }),
    );
    window.update(|view, _, cx| {
        let status = view.bridge.status();
        assert_eq!(status.state, SimState::Paused);
        assert_eq!(view.timeline.host_state, SimState::Paused);
        view.checkpoints.branch_name_input = "tl-fork".to_owned();
        // Reloaded list keeps the same checkpoint on the main branch.
        let id = view
            .checkpoints
            .checkpoints
            .iter()
            .find(|summary| summary.checkpoint_id == checkpoint_id)
            .map(|summary| summary.checkpoint_id)
            .expect("checkpoint still listed after restore");
        view.timeline_select_checkpoint_action(id, cx);
        view.timeline_fork_action(cx);
        cx.notify();
    });
    pump(
        &mut window,
        "timeline fork completed with new branch/epoch and refreshed branches",
        Box::new(move |view| {
            let status = view.bridge.status();
            matches!(
                view.checkpoints.last_action,
                LastCheckpointAction::Forked { .. }
            ) && status.state == SimState::Paused
                && status.world_epoch == Some(2)
                && status.tick == 2
                && status
                    .branch_id
                    .is_some_and(|branch| branch != HOST_BRANCH_ID)
                && view.timeline.active_epoch == Some(2)
                && view.timeline.branches_state == TimelineLoadState::Loaded
                && view
                    .timeline
                    .branches_view
                    .as_ref()
                    .is_some_and(|branches| {
                        branches.snapshot.world_epoch == 2
                            && branches.branches.len() >= 2
                            && branches
                                .branches
                                .iter()
                                .any(|branch| branch.branch_id == status.branch_id.unwrap())
                    })
        }),
    );
    window.update(|view, _, cx| {
        assert_eq!(view.bridge.status().state, SimState::Paused);
        // Render every Timeline tab with populated real data.
        for tab in TimelineTab::ALL {
            view.timeline.tab = tab;
            cx.notify();
        }
        cx.notify();
    });
    for tab in TimelineTab::ALL {
        window.update(|view, _, cx| {
            view.timeline.tab = tab;
            cx.notify();
        });
        window.draw();
    }
    window.update(|view, _, cx| {
        view.close_overlay(cx);
    });
    window.draw();
    drop(window);
    app.update(|cx| cx.shutdown());
}

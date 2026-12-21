//! Leaderboard archive builder/export/compare/Hall-of-Fame tests (VIT-143).

use serde_json::Value;
use vitagene_analytics::leaderboard_archive::{
    LeaderboardComparisonV1, LeaderboardExportFormat, LeaderboardSnapshotBuildParams,
    build_export_document, build_hall_of_fame, build_leaderboard_snapshot, compare_snapshots,
    export_leaderboard, hall_of_fame_to_json,
};
use vitagene_protocol::career::{CareerCounters, CellCareerSummary};
use vitagene_protocol::leaderboard_archive::{
    LeaderboardSnapshotQueryV1, LeaderboardSnapshotV1, LeaderboardVersionsV1,
};
use vitagene_protocol::sim::{GenomeRefV1, SnapshotRefV1};
use vitagene_protocol::sim_v2_queries::{RankingGroup, RankingMetric};
use vitagene_protocol::{BranchId, Digest, WorldId};

fn versions() -> LeaderboardVersionsV1 {
    LeaderboardVersionsV1::current(1, Digest::from_bytes([0x33; 32]), 1, 1)
}

fn careers_at(tick: u64) -> Vec<CellCareerSummary> {
    let live_birth = 0u64;
    let dead_birth = tick / 10;
    let dead_tick = (tick / 2).max(dead_birth + 1).min(tick);
    let partial_observed = (tick - tick / 4).max(1).min(tick);
    let living = CellCareerSummary {
        cell_id: 1,
        genome: GenomeRefV1::new(1, Digest::from_bytes([0x11; 32])),
        lineage_id: 0,
        parent: None,
        birth_depth: 0,
        birth_tick: live_birth,
        observed_from: live_birth,
        age_ticks: tick,
        death: None,
        counts: CareerCounters {
            useful_raw: 100 + tick,
            external_raw: 200,
            built_raw: 50,
            converted_raw: 100,
            offspring: 2,
            actions: 5,
            mutations: 1,
            absorb_attempts: 4,
            absorptions: 2,
            ..CareerCounters::default()
        },
    };
    let dead = CellCareerSummary {
        cell_id: 2,
        genome: GenomeRefV1::new(1, Digest::from_bytes([0x22; 32])),
        lineage_id: 1,
        parent: None,
        birth_depth: 2,
        birth_tick: dead_birth,
        observed_from: dead_birth,
        age_ticks: dead_tick - dead_birth,
        death: Some((dead_tick, 1)),
        counts: CareerCounters {
            useful_raw: 300 + tick * 2,
            external_raw: 100,
            built_raw: 50,
            converted_raw: 100,
            offspring: 4,
            actions: 8,
            mutations: 2,
            ..CareerCounters::default()
        },
    };
    let partial = CellCareerSummary {
        cell_id: 3,
        genome: GenomeRefV1::new(1, Digest::from_bytes([0x33; 32])),
        lineage_id: 2,
        parent: None,
        birth_depth: 1,
        birth_tick: 0,
        observed_from: partial_observed,
        age_ticks: tick / 5,
        death: None,
        counts: CareerCounters {
            actions: 1,
            ..CareerCounters::default()
        },
    };
    vec![living, dead, partial]
}

fn params_at(
    tick: u64,
    world: WorldId,
    branch: BranchId,
    query: LeaderboardSnapshotQueryV1,
    versions: LeaderboardVersionsV1,
) -> LeaderboardSnapshotBuildParams {
    LeaderboardSnapshotBuildParams {
        world_id: world,
        branch_id: branch,
        tick,
        state_hash: Digest::from_bytes([0x44; 32]),
        snapshot_ref: SnapshotRefV1 {
            world_epoch: 0,
            branch_id: branch,
            tick,
            revision: 0,
            snapshot_token: None,
        },
        versions,
        query,
        base_hz: 60,
        evicted: 0,
    }
}

fn snapshot_at(tick: u64) -> LeaderboardSnapshotV1 {
    let query = LeaderboardSnapshotQueryV1::default_cells();
    let params = params_at(
        tick,
        WorldId::from_bytes([1; 16]),
        BranchId::from_bytes([2; 16]),
        query,
        versions(),
    );
    build_leaderboard_snapshot(&params, &careers_at(tick)).unwrap()
}

#[test]
fn builder_is_deterministic_and_preserves_censoring_and_partial_accounting() {
    let careers = careers_at(100);
    let query = LeaderboardSnapshotQueryV1::default_cells();
    let params = params_at(
        100,
        WorldId::from_bytes([1; 16]),
        BranchId::from_bytes([2; 16]),
        query.clone(),
        versions(),
    );
    let first = build_leaderboard_snapshot(&params, &careers).unwrap();
    let second = build_leaderboard_snapshot(&params, &careers).unwrap();
    assert_eq!(first, second);
    assert_eq!(first.total, 3);
    assert_eq!(first.rows.len(), 3);
    assert!(!first.truncated);
    assert_eq!(first.summary.living_records, 2);
    assert_eq!(first.summary.dead_records, 1);
    assert_eq!(first.summary.partial_records, 1);
    assert_eq!(first.summary.right_censored_records, 2);
    assert_eq!(first.summary.max_depth, 2);
    // Rows are ranked 1..=3 and sorted by age descending.
    assert_eq!(
        first
            .rows
            .iter()
            .map(|row| row.scorecard.rank)
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert!(
        first
            .rows
            .windows(2)
            .all(|pair| { pair[0].scorecard.max_age >= pair[1].scorecard.max_age })
    );
    // Dead complete record has completed lifespan; living/dead rows have no invented zeros.
    let dead_row = first
        .rows
        .iter()
        .find(|row| row.scorecard.sample.cell_id == 2)
        .unwrap();
    assert_eq!(dead_row.scorecard.living, 0);
    assert_eq!(dead_row.scorecard.dead, 1);
    assert!(dead_row.scorecard.metrics.lifespan_ticks.is_some());
    assert!(dead_row.scorecard.metrics.seconds_q16.is_some());
    let living_row = first
        .rows
        .iter()
        .find(|row| row.scorecard.sample.cell_id == 1)
        .unwrap();
    assert_eq!(living_row.scorecard.living, 1);
    assert_eq!(living_row.scorecard.metrics.lifespan_ticks, None);
    let partial_row = first
        .rows
        .iter()
        .find(|row| row.scorecard.sample.cell_id == 3)
        .unwrap();
    assert_eq!(partial_row.scorecard.partial, 1);
    assert_eq!(partial_row.scorecard.metrics, Default::default());
    assert!(partial_row.scorecard.sample.partial());

    // Truncation is explicit and retains only top-N rows while total stays full.
    let mut top_one = query.clone();
    top_one.top_n = 1;
    let params_one = params_at(
        100,
        WorldId::from_bytes([1; 16]),
        BranchId::from_bytes([2; 16]),
        top_one,
        versions(),
    );
    let truncated = build_leaderboard_snapshot(&params_one, &careers).unwrap();
    assert!(truncated.truncated);
    assert_eq!(truncated.total, 3);
    assert_eq!(truncated.rows.len(), 1);
    assert_eq!(truncated.rows[0].scorecard.rank, 1);
}

#[test]
fn exports_have_units_derived_values_csv_escaping_and_unavailable_notes() {
    let snapshot = snapshot_at(100);
    let json = export_leaderboard(&snapshot, LeaderboardExportFormat::Json).unwrap();
    let json_again = export_leaderboard(&snapshot, LeaderboardExportFormat::Json).unwrap();
    assert_eq!(json, json_again);
    let value: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["schema"], "vitagene.leaderboard-export");
    assert_eq!(value["units"]["lifespan_ticks"], "ticks");
    assert_eq!(value["units"]["efficiency_q16"], "ratio_q16.16");
    assert_eq!(value["summary"]["right_censored_records"], 2);
    assert_eq!(value["summary"]["partial_records"], 1);
    assert!(
        value["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note.as_str().unwrap().contains("censored"))
    );

    let rows = value["rows"].as_array().unwrap();
    let living = rows
        .iter()
        .find(|row| row["career_ref"]["cell_id"] == 1)
        .unwrap();
    let lifespan = living["metrics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|metric| metric["name"] == "lifespan_ticks")
        .unwrap();
    assert!(lifespan["raw"].is_null());
    assert!(lifespan["derived"].is_null());
    assert!(
        lifespan["status"]
            .as_str()
            .unwrap()
            .starts_with("Unavailable:")
    );
    assert_eq!(living["censoring"]["censored"], true);
    assert!(
        living["censoring"]["note"]
            .as_str()
            .unwrap()
            .contains("censored=true")
    );

    let partial = rows
        .iter()
        .find(|row| row["career_ref"]["cell_id"] == 3)
        .unwrap();
    assert_eq!(partial["censoring"]["partial"], true);
    let efficiency = partial["metrics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|metric| metric["name"] == "efficiency_q16")
        .unwrap();
    assert!(efficiency["raw"].is_null());
    assert!(efficiency["derived"].is_null());

    // CSV: deterministic, header carries units, missing values are explicit
    // Unavailable strings and comma-bearing notes are quoted/escaped.
    let csv = export_leaderboard(&snapshot, LeaderboardExportFormat::Csv).unwrap();
    let csv_again = export_leaderboard(&snapshot, LeaderboardExportFormat::Csv).unwrap();
    assert_eq!(csv, csv_again);
    let lines: Vec<&str> = csv.lines().collect();
    assert_eq!(lines.len(), 1 + snapshot.rows.len());
    assert!(lines[0].contains("metric_lifespan_ticks_raw[ticks]"));
    assert!(lines[0].contains("metric_efficiency_q16_derived[ratio_q16.16]"));
    assert!(lines[0].contains("counter_useful_raw[raw]"));
    assert!(csv.contains("Unavailable: no_completed_lifespans"));
    assert!(csv.contains("\"metric_policy: partial ignored, right-censored excluded\""));
    assert!(csv.contains("censored=true"));
    // First data row is rank 1 and has the same number of commas as header
    // (no embedded comma broke the layout because it is quoted).
    assert!(lines[1].starts_with("1,"));

    let markdown = export_leaderboard(&snapshot, LeaderboardExportFormat::Markdown).unwrap();
    let markdown_again = export_leaderboard(&snapshot, LeaderboardExportFormat::Markdown).unwrap();
    assert_eq!(markdown, markdown_again);
    assert!(markdown.contains("# Vitagene leaderboard snapshot"));
    assert!(markdown.contains("## Units"));
    assert!(markdown.contains("| Metric | Unit | Raw | Derived | Status |"));
    assert!(markdown.contains("Unavailable"));
    assert!(markdown.contains("censored=true"));
    assert!(markdown.contains("ratio_q16.16"));

    let document = build_export_document(&snapshot).unwrap();
    assert_eq!(document.rows.len(), 3);
}

#[test]
fn comparison_requires_compatible_versions_and_reports_incomparable_explicitly() {
    let left = snapshot_at(100);
    let right_params = params_at(
        80,
        WorldId::from_bytes([9; 16]),
        BranchId::from_bytes([8; 16]),
        LeaderboardSnapshotQueryV1::default_cells(),
        versions(),
    );
    let right = build_leaderboard_snapshot(&right_params, &careers_at(80)).unwrap();
    let comparison = compare_snapshots(&left, &right).unwrap();
    let report = match comparison {
        LeaderboardComparisonV1::Comparable { report } => report,
        other => panic!("expected comparable, got {other:?}"),
    };
    assert_eq!(report.left.world_id, WorldId::from_bytes([1; 16]));
    assert_eq!(report.right.world_id, WorldId::from_bytes([9; 16]));
    assert!(!report.rows.is_empty());
    assert!(report.notes.iter().any(|note| note.contains("censored=")));
    assert!(
        report
            .rows
            .iter()
            .flat_map(|row| row.metrics.iter())
            .any(|metric| metric.status.starts_with("Unavailable:") && metric.delta.is_none())
    );
    // A metric missing on both sides is never reported as a fabricated zero delta.
    let defense = report
        .rows
        .iter()
        .flat_map(|row| row.metrics.iter())
        .find(|metric| metric.name == "defense_q16")
        .unwrap();
    assert_eq!(defense.left, None);
    assert_eq!(defense.right, None);
    assert_eq!(defense.delta, None);

    let mut incompatible_versions = versions();
    incompatible_versions.ruleset_version = 2;
    let incompatible_params = params_at(
        100,
        WorldId::from_bytes([9; 16]),
        BranchId::from_bytes([8; 16]),
        LeaderboardSnapshotQueryV1::default_cells(),
        incompatible_versions,
    );
    let incompatible = build_leaderboard_snapshot(&incompatible_params, &careers_at(100)).unwrap();
    let outcome = compare_snapshots(&left, &incompatible).unwrap();
    assert!(!outcome.is_comparable());
    match outcome {
        LeaderboardComparisonV1::Incomparable { reasons, .. } => {
            assert!(
                reasons
                    .iter()
                    .any(|reason| reason.field == "versions.ruleset_version")
            );
        }
        _ => panic!("expected Incomparable"),
    }

    let mut query = LeaderboardSnapshotQueryV1::default_cells();
    query.group = RankingGroup::Genomes;
    query.sort = RankingMetric::Efficiency;
    let incompatible_query_params = params_at(
        100,
        WorldId::from_bytes([1; 16]),
        BranchId::from_bytes([2; 16]),
        query,
        versions(),
    );
    let incompatible_query =
        build_leaderboard_snapshot(&incompatible_query_params, &careers_at(100)).unwrap();
    match compare_snapshots(&left, &incompatible_query).unwrap() {
        LeaderboardComparisonV1::Incomparable { reasons, .. } => {
            assert!(reasons.iter().any(|reason| reason.field == "query.group"));
            assert!(reasons.iter().any(|reason| reason.field == "query.sort"));
        }
        _ => panic!("expected Incomparable"),
    }
}

#[test]
fn hall_of_fame_has_best_by_category_and_tick_generation_evolution() {
    let first = snapshot_at(50);
    let second = snapshot_at(100);
    let archive = build_hall_of_fame(&[second.clone(), first.clone()]).unwrap();
    assert_eq!(archive.boards.len(), 1);
    let board = &archive.boards[0];
    assert_eq!(board.snapshot_count, 2);
    assert_eq!(
        board
            .evolution
            .iter()
            .map(|point| point.tick)
            .collect::<Vec<_>>(),
        vec![50, 100]
    );
    assert!(board.evolution.iter().all(|point| point.generation == 2));
    assert_eq!(board.snapshots[0].digest, first.digest);
    assert_eq!(board.snapshots[1].digest, second.digest);

    let longevity = board
        .best_by_category
        .iter()
        .find(|best| best.category == RankingMetric::Longevity)
        .unwrap();
    assert_eq!(longevity.status, "available");
    assert!(longevity.value.unwrap() > 0);
    assert_eq!(longevity.tick, Some(100));
    assert_eq!(longevity.generation, Some(2));
    assert_eq!(
        longevity.genome.as_ref().unwrap().digest,
        Digest::from_bytes([0x22; 32])
    );

    let efficiency = board
        .best_by_category
        .iter()
        .find(|best| best.category == RankingMetric::Efficiency)
        .unwrap();
    // Dead cell efficiency grows with tick, so tick 100 wins.
    assert_eq!(efficiency.tick, Some(100));

    let defense = board
        .best_by_category
        .iter()
        .find(|best| best.category == RankingMetric::Defense)
        .unwrap();
    assert_eq!(defense.value, None);
    assert!(defense.status.starts_with("Unavailable:"));

    let json = hall_of_fame_to_json(&archive).unwrap();
    let json_again = hall_of_fame_to_json(&archive).unwrap();
    assert_eq!(json, json_again);
    assert!(json.contains("\"best_by_category\""));
    assert!(json.contains("\"evolution\""));

    // Same tick duplicate digest is deduplicated deterministically.
    let dedup = build_hall_of_fame(&[second.clone(), second]).unwrap();
    assert_eq!(dedup.boards[0].snapshot_count, 1);
    assert_eq!(dedup.boards[0].evolution.len(), 1);

    // Incompatible versions land in a separate board rather than being mixed.
    let mut other_versions = versions();
    other_versions.fitness_version = 2;
    let other_params = params_at(
        100,
        WorldId::from_bytes([1; 16]),
        BranchId::from_bytes([2; 16]),
        LeaderboardSnapshotQueryV1::default_cells(),
        other_versions,
    );
    let other = build_leaderboard_snapshot(&other_params, &careers_at(100)).unwrap();
    let mixed = build_hall_of_fame(&[first, other]).unwrap();
    assert_eq!(mixed.boards.len(), 2);
    assert!(mixed.boards[0].versions != mixed.boards[1].versions);
}

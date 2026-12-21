//! Headless controller tests for the VIT-142 Leaderboard crate.

mod support;

use support::*;
use vitagene_protocol::sim_v2_queries::{
    LifeFilter, RankingGroup, RankingMetric, SimV2QueryId, SimV2QueryResultV1,
};
use vitagene_render::PreviewTheme;
use vitagene_ui_leaderboard::*;

#[test]
fn fixtures_are_protocol_valid() {
    let snap = snapshot(100);
    let page = sample_page(&snap);
    page.validate().expect("sample page valid");

    let counts = rich_counters();
    let four = page_from_rows(
        &snap,
        vec![
            dead_row(100, 1, 10, 1, 7, 0, 100, counts.clone()),
            alive_row(100, 2, 11, 2, 8, 20, counts.clone()),
            partial_alive_row(100, 3, 12, 3, 7, 0, 50, counts.clone()),
            dead_row(100, 4, 13, 4, 9, 10, 80, counts),
        ],
        4,
        None,
        0,
    );
    four.validate().expect("four-row page valid");
}

#[test]
fn state_machine_covers_unavailable_loading_empty_error_and_ready() {
    let mut model = LeaderboardModel::new();
    assert_eq!(model.status(), LeaderboardStatus::Unavailable);
    assert_eq!(model.effective_snapshot(), None);
    assert_eq!(model.take_request(), None);

    let snap = snapshot(100);
    model.update_live_snapshot(snap.clone(), 0);
    let request = model.take_request().expect("initial request");
    assert_eq!(model.status(), LeaderboardStatus::Loading);
    assert_eq!(request.query_id(), SimV2QueryId::GetGenomeLeaderboard);
    assert_eq!(request.validate(), Ok(()));

    let outcome = model.accept_page(request.request_id, empty_page(&snap));
    assert_eq!(
        outcome,
        LeaderboardResponseOutcome::Applied { rows_added: 0 }
    );
    assert_eq!(model.status(), LeaderboardStatus::Empty);
    assert_eq!(model.total(), 0);
    assert_eq!(model.rows().len(), 0);
    assert_eq!(model.loaded_pages(), 1);
    assert!(!model.can_load_more());

    assert!(model.refresh());
    let request = model.take_request().expect("refresh request");
    assert_eq!(model.status(), LeaderboardStatus::Loading);
    let outcome = model.accept_error(request.request_id, "host refused query");
    assert_eq!(
        outcome,
        LeaderboardResponseOutcome::Error("host refused query".into())
    );
    assert_eq!(model.status(), LeaderboardStatus::Error);
    assert_eq!(model.error_message(), Some("host refused query"));

    assert!(model.refresh());
    let request = model.take_request().expect("retry request");
    let outcome = model.accept_unavailable(request.request_id, "capability unavailable");
    assert_eq!(outcome, LeaderboardResponseOutcome::Unavailable);
    assert_eq!(model.status(), LeaderboardStatus::Unavailable);
    assert_eq!(model.unavailable_reason(), Some("capability unavailable"));
    assert_eq!(model.error_message(), None);

    model.mark_unavailable("manual");
    assert_eq!(model.status(), LeaderboardStatus::Unavailable);
    assert_eq!(model.unavailable_reason(), Some("manual"));
    model.clear_unavailable();
    assert_eq!(model.effective_snapshot(), Some(snap.clone()));
    assert!(model.refresh());
    let request = model.take_request().expect("request after clear");
    let outcome = model.accept_page(request.request_id, sample_page(&snap));
    assert!(matches!(
        outcome,
        LeaderboardResponseOutcome::Applied { rows_added: 3 }
    ));
    assert_eq!(model.status(), LeaderboardStatus::Ready);
    assert_eq!(model.rows().len(), 3);
}

#[test]
fn invalid_page_and_unexpected_result_land_in_error_state() {
    let mut model = LeaderboardModel::new();
    let snap = snapshot(100);
    model.update_live_snapshot(snap.clone(), 0);
    let request = model.take_request().expect("request");
    let mut invalid = empty_page(&snap);
    invalid.total = 5;
    let outcome = model.accept_page(request.request_id, invalid);
    assert!(matches!(outcome, LeaderboardResponseOutcome::Error(_)));
    assert_eq!(model.status(), LeaderboardStatus::Error);
    assert!(
        model
            .error_message()
            .is_some_and(|message| message.starts_with("Invalid leaderboard page"))
    );

    assert!(model.refresh());
    let request = model.take_request().expect("request");
    let page = sample_page(&snap);
    let result = SimV2QueryResultV1::GenomeLeaderboard(Box::new(page.clone()));
    assert!(matches!(
        model.accept_result(request.request_id, &result),
        LeaderboardResponseOutcome::Applied { rows_added: 3 }
    ));
    assert_eq!(model.status(), LeaderboardStatus::Ready);
    assert_eq!(model.rows().len(), 3);

    assert!(model.refresh());
    let request = model.take_request().expect("request");
    let wrong = SimV2QueryResultV1::CellScorecard(Box::new(page));
    let outcome = model.accept_result(request.request_id, &wrong);
    assert!(matches!(outcome, LeaderboardResponseOutcome::Error(_)));
    assert_eq!(model.status(), LeaderboardStatus::Error);
}

#[test]
fn filters_sort_and_tabs_build_valid_snapshot_bound_queries() {
    let mut model = LeaderboardModel::new();
    let snap = snapshot(100);
    model.update_live_snapshot(snap.clone(), 0);
    let request = model.take_request().expect("request");
    assert_eq!(request.query.snapshot, snap);
    assert_eq!(request.query.group, RankingGroup::Cells);
    assert_eq!(request.query.life, LifeFilter::All);
    assert_eq!(request.query.sort, RankingMetric::Longevity);
    assert!(request.query.descending);
    assert_eq!(request.query.from_tick, 0);
    assert_eq!(request.query.to_tick, None);
    assert_eq!(request.query.min_observations, 1);
    assert_eq!(request.query.page.limit, LEADERBOARD_DEFAULT_PAGE_SIZE);
    assert_eq!(request.query.page.cursor, None);
    assert_eq!(request.query.pareto_x, RankingMetric::Efficiency);
    assert_eq!(request.query.pareto_y, RankingMetric::Reproduction);
    let payload = request.payload();
    assert_eq!(payload.query_id(), SimV2QueryId::GetGenomeLeaderboard);
    assert_eq!(payload.snapshot(), &snap);

    assert!(model.set_life_filter(LifeFilter::Alive));
    let request = model.take_request().expect("life request");
    assert_eq!(request.query.life, LifeFilter::Alive);

    assert!(model.set_time_window(120, Some(50)));
    let request = model.take_request().expect("window request");
    assert_eq!(request.query.from_tick, 50);
    assert_eq!(request.query.to_tick, Some(100));
    assert_eq!(request.validate(), Ok(()));

    let filter_genome = genome(3);
    assert!(model.set_genome_filter(Some(filter_genome.clone())));
    let request = model.take_request().expect("genome request");
    assert_eq!(request.query.genome, Some(filter_genome));

    assert!(model.set_lineage_filter(Some(7)));
    let request = model.take_request().expect("lineage request");
    assert_eq!(request.query.lineage, Some(7));

    assert!(model.set_min_age(25));
    let request = model.take_request().expect("age request");
    assert_eq!(request.query.min_age, 25);

    assert!(model.set_min_observations(3));
    let request = model.take_request().expect("observations request");
    assert_eq!(request.query.min_observations, 3);

    let mut raw_filters = model.filters().clone();
    raw_filters.min_observations = 0;
    raw_filters.min_age = 7;
    assert!(model.set_filters(raw_filters));
    assert_eq!(model.filters().min_observations, 1);
    let request = model.take_request().expect("normalized request");
    assert_eq!(request.query.min_observations, 1);
    assert_eq!(request.query.min_age, 7);

    assert!(model.sort_by_column(LeaderboardColumn::Efficiency));
    let request = model.take_request().expect("sort request");
    assert_eq!(request.query.sort, RankingMetric::Efficiency);
    assert!(request.query.descending);
    let first_generation = request.generation;
    assert!(model.sort_by_column(LeaderboardColumn::Efficiency));
    let request = model.take_request().expect("sort toggle request");
    assert_eq!(request.query.sort, RankingMetric::Efficiency);
    assert!(!request.query.descending);
    assert!(request.generation > first_generation);

    assert!(model.set_group(RankingGroup::Genomes));
    let request = model.take_request().expect("genomes tab request");
    assert_eq!(request.query.group, RankingGroup::Genomes);
    assert!(model.set_group(RankingGroup::Lineages));
    let request = model.take_request().expect("lineages tab request");
    assert_eq!(request.query.group, RankingGroup::Lineages);

    for column in [
        LeaderboardColumn::Offspring,
        LeaderboardColumn::EnergyRate,
        LeaderboardColumn::MatterRate,
        LeaderboardColumn::Actions,
        LeaderboardColumn::Mutations,
        LeaderboardColumn::Lifespan,
    ] {
        assert!(model.sort_by_column(column));
        let request = model.take_request().expect("column request");
        assert_eq!(request.query.sort, column.metric());
        assert!(request.query.descending);
        assert_eq!(request.validate(), Ok(()));
    }
}

#[test]
fn active_filter_count_tracks_every_non_default_filter_except_search() {
    let mut filters = LeaderboardFilters::for_group(RankingGroup::Cells);
    assert_eq!(filters.active_filter_count(), 0);
    assert!(filters.is_query_default());

    filters.search = "cell".to_string();
    assert_eq!(filters.active_filter_count(), 0);
    assert!(filters.is_query_default());

    filters.life = LifeFilter::Alive;
    assert_eq!(filters.active_filter_count(), 1);
    filters.from_tick = 5;
    assert_eq!(filters.active_filter_count(), 2);
    filters.to_tick = Some(50);
    assert_eq!(filters.active_filter_count(), 3);
    filters.min_age = 10;
    assert_eq!(filters.active_filter_count(), 4);
    filters.min_observations = 2;
    assert_eq!(filters.active_filter_count(), 5);
    filters.genome = Some(genome(1));
    assert_eq!(filters.active_filter_count(), 6);
    filters.lineage = Some(7);
    assert_eq!(filters.active_filter_count(), 7);
    assert!(!filters.is_query_default());

    filters.life = LifeFilter::All;
    filters.min_observations = 1;
    assert_eq!(filters.active_filter_count(), 5);
    filters = LeaderboardFilters::for_group(RankingGroup::Cells);
    filters.search = "still-local".to_string();
    assert_eq!(filters.active_filter_count(), 0);
    assert!(filters.is_query_default());
}

#[test]
fn search_filters_loaded_rows_locally_without_requests() {
    let mut model = LeaderboardModel::new();
    let snap = snapshot(100);
    model.update_live_snapshot(snap.clone(), 0);
    let request = model.take_request().expect("request");
    assert!(matches!(
        model.accept_page(request.request_id, sample_page(&snap)),
        LeaderboardResponseOutcome::Applied { rows_added: 3 }
    ));
    assert_eq!(model.visible_len(), 3);
    assert_eq!(model.podium_rows().len(), 3);
    assert_eq!(model.table_len(), 0);
    assert_eq!(model.table_visible_index(0), None);
    assert_eq!(model.queued_request_count(), 0);

    assert!(model.set_search("12"));
    assert_eq!(model.visible_len(), 1);
    assert_eq!(model.visible_row(0).unwrap().score.sample.cell_id, 12);
    assert_eq!(model.podium_rows().len(), 1);
    assert_eq!(model.table_len(), 0);
    assert_eq!(model.queued_request_count(), 0);
    assert_eq!(model.status(), LeaderboardStatus::Ready);

    assert!(model.set_search("02020202"));
    assert_eq!(model.visible_len(), 1);
    assert_eq!(model.visible_row(0).unwrap().score.sample.cell_id, 11);

    let hex_prefix = genome(3).digest.to_hex();
    assert!(model.set_search(hex_prefix[..16].to_string()));
    assert_eq!(model.visible_len(), 1);
    assert_eq!(model.visible_row(0).unwrap().score.sample.cell_id, 12);

    assert!(model.set_search("7"));
    assert_eq!(model.visible_len(), 2);
    assert!(
        model
            .visible_rows()
            .iter()
            .all(|row| row.score.sample.lineage_id == 7)
    );

    assert!(model.set_search("does-not-exist"));
    assert_eq!(model.visible_len(), 0);
    assert_eq!(model.podium_rows().len(), 0);
    assert!(model.set_search(""));
    assert_eq!(model.visible_len(), 3);
    assert_eq!(model.queued_request_count(), 0);
}

#[test]
fn table_projection_skips_top_three_and_preserves_visible_indices() {
    let mut model = LeaderboardModel::new();
    let snap = snapshot(100);
    model.update_live_snapshot(snap.clone(), 0);
    let request = model.take_request().expect("request");
    let page = page_for_request(&request, 5, 0, |rank| {
        dead_row(
            100,
            rank,
            200 + u64::from(rank),
            rank as u8,
            1,
            0,
            100,
            rich_counters(),
        )
    });
    assert!(matches!(
        model.accept_page(request.request_id, page),
        LeaderboardResponseOutcome::Applied { rows_added: 5 }
    ));

    assert_eq!(model.visible_len(), 5);
    assert_eq!(model.podium_rows().len(), 3);
    assert_eq!(model.table_len(), 2);
    assert_eq!(model.table_visible_index(0), Some(3));
    assert_eq!(model.table_visible_index(1), Some(4));
    assert_eq!(model.table_visible_index(2), None);
    let first_table_row = model.table_row(0).expect("rank 4 row");
    assert_eq!(first_table_row.score.rank, 4);
    assert_eq!(first_table_row.score.sample.cell_id, 204);
    assert_eq!(model.table_row(1).unwrap().score.rank, 5);
    assert_eq!(model.table_row(2), None);

    // Selection/compare use full visible indices so table index 0 maps to 3
    // without any offset in model actions or keys.
    assert!(model.select_visible(3));
    assert_eq!(model.selected_visible_index(), Some(3));
    assert_eq!(model.selected_row().unwrap().score.rank, 4);
    assert_eq!(model.toggle_compare_selected(), Some(CompareToggle::Added));
    let key = model.selected_row().unwrap().key();
    assert!(model.is_compared(&CompareKey {
        group: RankingGroup::Cells,
        key,
    }));
    assert!(model.open_detail_for_visible(3));
    assert_eq!(model.selected_row().unwrap().score.rank, 4);
    assert!(model.open_detail_for_visible(0));
    assert_eq!(model.selected_row().unwrap().score.rank, 1);

    // Local search can leave fewer than three or exactly three candidates:
    // they stay in the top strip and the table has no rows.
    assert!(model.set_search("204"));
    assert_eq!(model.visible_len(), 1);
    assert_eq!(model.podium_rows().len(), 1);
    assert_eq!(model.table_len(), 0);
    assert_eq!(model.table_visible_index(0), None);
    assert!(model.set_search(""));
    assert_eq!(model.table_len(), 2);
}

#[test]
fn visible_metric_columns_hide_secondary_metrics_but_keep_sorting_and_detail() {
    assert_eq!(VISIBLE_METRIC_COLUMNS.len(), 4);
    for visible in VISIBLE_METRIC_COLUMNS {
        assert!(LeaderboardColumn::ALL.contains(&visible));
    }
    for hidden in [
        LeaderboardColumn::EnergyRate,
        LeaderboardColumn::MatterRate,
        LeaderboardColumn::Mutations,
    ] {
        assert!(!VISIBLE_METRIC_COLUMNS.contains(&hidden));
        assert!(LeaderboardColumn::ALL.contains(&hidden));
    }
    assert_eq!(LeaderboardColumn::ALL.len(), 7);

    let mut model = LeaderboardModel::new();
    let snap = snapshot(100);
    model.update_live_snapshot(snap.clone(), 0);
    let request = model.take_request().expect("request");
    assert!(matches!(
        model.accept_page(request.request_id, sample_page(&snap)),
        LeaderboardResponseOutcome::Applied { rows_added: 3 }
    ));
    assert!(model.open_detail_for_visible(0));
    let detail = model.selected_detail().expect("detail");
    for key in [
        "lifespan_ticks",
        "efficiency_q16",
        "energy_rate_q16",
        "matter_rate_q16",
    ] {
        assert!(
            detail.metrics.iter().any(|row| row.key == key),
            "detail keeps hidden/secondary metric {key}"
        );
    }
    for field in ["offspring", "actions", "mutations"] {
        assert!(
            detail.counters.iter().any(|row| row.field == field),
            "detail keeps career counter {field}"
        );
    }

    for (column, metric) in [
        (LeaderboardColumn::EnergyRate, RankingMetric::EnergyRate),
        (LeaderboardColumn::MatterRate, RankingMetric::MatterRate),
        (LeaderboardColumn::Mutations, RankingMetric::Mutations),
    ] {
        assert!(model.sort_by_column(column));
        let request = model.take_request().expect("hidden metric sort request");
        assert_eq!(request.query.sort, metric);
    }
}

#[test]
fn pagination_uses_protocol_cursors_and_appends_pages() {
    let mut model = LeaderboardModel::new();
    assert!(model.set_page_size(2));
    let snap = snapshot(100);
    model.update_live_snapshot(snap.clone(), 0);
    let request = model.take_request().expect("first page request");
    assert!(!request.append);
    let page = page_for_request(&request, 5, 0, |rank| {
        dead_row(
            100,
            rank,
            100 + u64::from(rank),
            rank as u8,
            1,
            0,
            50 + u64::from(rank),
            rich_counters(),
        )
    });
    page.validate().expect("page 1 valid");
    assert_eq!(
        model.accept_page(request.request_id, page),
        LeaderboardResponseOutcome::Applied { rows_added: 2 }
    );
    assert_eq!(model.rows().len(), 2);
    assert_eq!(model.total(), 5);
    assert_eq!(model.loaded_pages(), 1);
    assert!(model.next_cursor().is_some());
    assert!(model.can_load_more());
    let first_generation = request.generation;

    assert!(model.load_next_page());
    let request2 = model.take_request().expect("page 2 request");
    assert!(request2.append);
    assert!(request2.query.page.cursor.is_some());
    assert_eq!(
        request2.query.page.cursor,
        model.next_cursor().map(|c| c.to_vec())
    );
    assert_eq!(request2.generation, first_generation);
    let page2 = page_for_request(&request2, 5, 0, |rank| {
        dead_row(
            100,
            rank,
            100 + u64::from(rank),
            rank as u8,
            1,
            0,
            50 + u64::from(rank),
            rich_counters(),
        )
    });
    page2.validate().expect("page 2 valid");
    assert_eq!(
        model.accept_page(request2.request_id, page2),
        LeaderboardResponseOutcome::Applied { rows_added: 2 }
    );
    assert_eq!(model.rows().len(), 4);
    assert_eq!(model.loaded_pages(), 2);
    assert!(model.next_cursor().is_some());

    assert!(model.load_next_page());
    let request3 = model.take_request().expect("page 3 request");
    let page3 = page_for_request(&request3, 5, 0, |rank| {
        dead_row(
            100,
            rank,
            100 + u64::from(rank),
            rank as u8,
            1,
            0,
            50 + u64::from(rank),
            rich_counters(),
        )
    });
    assert_eq!(
        model.accept_page(request3.request_id, page3),
        LeaderboardResponseOutcome::Applied { rows_added: 1 }
    );
    assert_eq!(model.rows().len(), 5);
    assert_eq!(model.loaded_pages(), 3);
    let ranks: Vec<u32> = model.rows().iter().map(|row| row.score.rank).collect();
    assert_eq!(ranks, vec![1, 2, 3, 4, 5]);
    assert_eq!(model.next_cursor(), None);
    assert!(!model.can_load_more());
    assert!(!model.load_next_page());
    assert_eq!(model.take_request(), None);

    // Changing sort resets rows/cursor and starts a fresh page-1 query.
    assert!(model.sort_by_column(LeaderboardColumn::Offspring));
    assert_eq!(model.rows().len(), 0);
    assert_eq!(model.total(), 0);
    assert_eq!(model.loaded_pages(), 0);
    assert_eq!(model.status(), LeaderboardStatus::Loading);
    let request = model.take_request().expect("sort reset request");
    assert!(!request.append);
    assert_eq!(request.query.page.cursor, None);
    assert_eq!(request.query.sort, RankingMetric::Offspring);
    assert_eq!(request.query.page.limit, 2);
    assert!(request.generation > first_generation);
}

#[test]
fn stale_snapshot_and_generation_responses_are_ignored() {
    let mut model = LeaderboardModel::new();
    model.set_throttle(LeaderboardThrottle::disabled());
    model.update_live_snapshot(snapshot(10), 0);
    let request1 = model.take_request().expect("request 1");
    // Snapshot advances while request 1 is still in flight.
    model.update_live_snapshot(snapshot(11), 10);
    assert!(model.take_request().is_none());
    assert!(model.in_flight_request_id().is_some());
    let page1 = sample_page(&snapshot(10));
    assert_eq!(
        model.accept_page(request1.request_id, page1),
        LeaderboardResponseOutcome::Stale
    );
    assert_eq!(model.stale_responses(), 1);
    let request2 = model.take_request().expect("request for newer snapshot");
    assert_eq!(request2.snapshot.tick, 11);
    let page2 = sample_page(&snapshot(11));
    assert!(matches!(
        model.accept_page(request2.request_id, page2),
        LeaderboardResponseOutcome::Applied { rows_added: 3 }
    ));
    assert_eq!(model.stale_responses(), 1);
    assert_eq!(model.status(), LeaderboardStatus::Ready);
    assert_eq!(model.data_snapshot().map(|s| s.tick), Some(11));

    // Filter change increments generation and cancels the previous request.
    assert!(model.set_life_filter(LifeFilter::Dead));
    let old = model.take_request().expect("old generation request");
    assert!(model.set_life_filter(LifeFilter::All));
    let current = model.take_request().expect("new generation request");
    assert!(current.generation > old.generation);
    let old_page = sample_page(&snapshot(11));
    assert_eq!(
        model.accept_page(old.request_id, old_page),
        LeaderboardResponseOutcome::Stale
    );
    assert_eq!(model.stale_responses(), 2);
    assert_eq!(model.status(), LeaderboardStatus::Loading);
    assert_eq!(model.in_flight_request_id(), Some(current.request_id));
    assert_eq!(
        model.accept_error(old.request_id, "late error"),
        LeaderboardResponseOutcome::Stale
    );
    assert_eq!(model.error_message(), None);
    let current_page = sample_page(&snapshot(11));
    assert!(matches!(
        model.accept_page(current.request_id, current_page),
        LeaderboardResponseOutcome::Applied { .. }
    ));
    assert_eq!(model.status(), LeaderboardStatus::Ready);

    // Snapshot mismatch for the *current* request id is also stale.
    assert!(model.refresh());
    let current = model.take_request().expect("refresh request");
    let wrong_snapshot = sample_page(&snapshot(12));
    assert_eq!(
        model.accept_page(current.request_id, wrong_snapshot),
        LeaderboardResponseOutcome::Stale
    );
}

#[test]
fn transient_stale_rejection_recovers_in_live_without_error_state() {
    let mut model = LeaderboardModel::new();
    model.set_throttle(LeaderboardThrottle::disabled());
    let snap10 = snapshot(10);
    model.update_live_snapshot(snap10.clone(), 0);
    let request = model.take_request().expect("initial request");
    assert!(matches!(
        model.accept_page(request.request_id, sample_page(&snap10)),
        LeaderboardResponseOutcome::Applied { .. }
    ));
    let snap11 = snapshot(11);
    model.update_live_snapshot(snap11.clone(), 10);
    let request = model.take_request().expect("tick 11 request");
    assert_eq!(request.snapshot, snap11);
    assert_eq!(
        model.accept_transient_stale(request.request_id),
        LeaderboardResponseOutcome::Stale
    );
    assert_eq!(model.stale_responses(), 1);
    assert_eq!(model.error_message(), None);
    // Live mode schedules a fresh request for the newest snapshot.
    let retry = model.take_request().expect("scheduled retry");
    assert_eq!(retry.snapshot, snap11);
    assert!(matches!(
        model.accept_page(retry.request_id, sample_page(&snap11)),
        LeaderboardResponseOutcome::Applied { .. }
    ));
    assert_eq!(model.status(), LeaderboardStatus::Ready);
    // Stale/unknown ids remain ignored and counted.
    assert_eq!(
        model.accept_transient_stale(retry.request_id),
        LeaderboardResponseOutcome::Stale
    );
    assert_eq!(model.stale_responses(), 2);
}

#[test]
fn live_refresh_is_throttled_by_time_and_tick_delta() {
    let mut model = LeaderboardModel::new();
    model.set_throttle(LeaderboardThrottle::new(100, 10));
    let snap10 = snapshot(10);
    model.update_live_snapshot(snap10.clone(), 0);
    let request = model.take_request().expect("initial request");
    assert!(matches!(
        model.accept_page(request.request_id, sample_page(&snap10)),
        LeaderboardResponseOutcome::Applied { .. }
    ));
    assert_eq!(model.status(), LeaderboardStatus::Ready);

    // Too soon and too small tick delta: throttled.
    model.update_live_snapshot(snapshot(15), 50);
    assert!(model.take_request().is_none());
    assert!(!model.poll(60));
    assert_eq!(model.take_request(), None);
    assert_eq!(model.status(), LeaderboardStatus::Loading);

    // Time passes but tick delta is still under 10 until tick 21.
    model.update_live_snapshot(snapshot(21), 50);
    assert_eq!(model.take_request(), None);
    assert!(!model.poll(99));
    assert!(model.poll(100));
    let request = model.take_request().expect("throttled request emitted");
    assert_eq!(request.snapshot.tick, 21);
    let snap21 = snapshot(21);
    assert!(matches!(
        model.accept_page(request.request_id, sample_page(&snap21)),
        LeaderboardResponseOutcome::Applied { .. }
    ));

    // Time is ample but tick delta is 1: still throttled.
    model.update_live_snapshot(snapshot(22), 1_000);
    assert_eq!(model.take_request(), None);
    assert!(!model.poll(5_000));
    // Tick advances enough and time is past: emits on update/poll.
    model.update_live_snapshot(snapshot(32), 5_000);
    assert!(model.take_request().is_some() || model.poll(5_000));
}

#[test]
fn frozen_ranking_drops_rows_comparisons_and_actions_across_branch_or_epoch() {
    let mut branch = snapshot(0);
    branch.branch_id = vitagene_protocol::BranchId::from_bytes([0x75; 16]);
    for target in [snapshot_in_epoch(8, 0), branch] {
        let mut model = LeaderboardModel::new();
        let old = snapshot(100);
        model.update_live_snapshot(old.clone(), 0);
        let request = model.take_request().unwrap();
        model.accept_page(request.request_id, sample_page(&old));
        assert!(model.set_frozen(true));
        assert!(model.open_detail_for_visible(0));
        assert!(model.trigger_detail_action(LeaderboardDetailAction::ToggleCompare));
        assert!(model.trigger_detail_action(LeaderboardDetailAction::OpenGenomeLab));
        model.update_live_snapshot(target.clone(), 1);
        assert_eq!(model.snapshot_mode(), LeaderboardSnapshotMode::Live);
        assert!(model.data_snapshot().is_none());
        assert!(model.rows().is_empty());
        assert!(model.selected_key().is_none());
        assert!(!model.detail_open());
        assert!(model.compare_keys().is_empty());
        assert!(model.take_actions().is_empty());
        let fresh = model.take_request().unwrap();
        assert!(fresh.request_id > request.request_id);
        assert_eq!(fresh.snapshot, target);
        assert_eq!(
            model.accept_page(request.request_id, sample_page(&old)),
            LeaderboardResponseOutcome::Stale
        );
        assert_eq!(model.in_flight_request_id(), Some(fresh.request_id));
    }
}

#[test]
fn frozen_mode_ignores_live_updates_and_live_mode_resumes() {
    let mut model = LeaderboardModel::new();
    model.set_throttle(LeaderboardThrottle::disabled());
    let snap10 = snapshot(10);
    model.update_live_snapshot(snap10.clone(), 0);
    let request = model.take_request().expect("request");
    let page10 = sample_page(&snap10);
    assert!(matches!(
        model.accept_page(request.request_id, page10),
        LeaderboardResponseOutcome::Applied { .. }
    ));
    assert_eq!(model.snapshot_mode(), LeaderboardSnapshotMode::Live);

    assert!(model.set_frozen(true));
    assert_eq!(model.snapshot_mode(), LeaderboardSnapshotMode::Frozen);
    assert_eq!(model.effective_snapshot(), Some(snap10.clone()));
    assert_eq!(model.take_request(), None);

    // Live updates are remembered but do not trigger requests while frozen.
    let snap20 = snapshot(20);
    model.update_live_snapshot(snap20.clone(), 1_000);
    assert_eq!(model.take_request(), None);
    assert_eq!(model.effective_snapshot(), Some(snap10.clone()));
    assert_eq!(model.data_snapshot(), Some(&snap10));
    assert_eq!(model.status(), LeaderboardStatus::Ready);
    assert!(!model.poll(2_000));

    // Returning to live mode binds the newest snapshot immediately.
    assert!(model.set_frozen(false));
    assert_eq!(model.snapshot_mode(), LeaderboardSnapshotMode::Live);
    let request = model.take_request().expect("live resume request");
    assert_eq!(request.snapshot, snap20);
    assert!(matches!(
        model.accept_page(request.request_id, sample_page(&snap20)),
        LeaderboardResponseOutcome::Applied { .. }
    ));
    assert_eq!(model.data_snapshot(), Some(&snap20));
}

#[test]
fn freezing_cancels_in_flight_newer_request_and_late_reply_is_stale() {
    let mut model = LeaderboardModel::new();
    model.set_throttle(LeaderboardThrottle::disabled());
    let snap10 = snapshot(10);
    model.update_live_snapshot(snap10.clone(), 0);
    let request = model.take_request().expect("request");
    let page10 = sample_page(&snap10);
    assert!(matches!(
        model.accept_page(request.request_id, page10),
        LeaderboardResponseOutcome::Applied { .. }
    ));

    let snap20 = snapshot(20);
    model.update_live_snapshot(snap20.clone(), 1_000);
    let newer = model.take_request().expect("newer request");
    assert_eq!(newer.snapshot, snap20);

    assert!(model.set_frozen(true));
    assert_eq!(model.effective_snapshot(), Some(snap10.clone()));
    assert_eq!(model.in_flight_request_id(), None);
    assert_eq!(model.data_snapshot(), Some(&snap10));

    let late = sample_page(&snap20);
    assert_eq!(
        model.accept_page(newer.request_id, late),
        LeaderboardResponseOutcome::Stale
    );
    assert_eq!(model.stale_responses(), 1);
    assert_eq!(model.data_snapshot(), Some(&snap10));
}

#[test]
fn detail_has_full_career_metrics_breakdown_and_typed_actions() {
    let mut model = LeaderboardModel::new();
    let snap = snapshot(100);
    model.update_live_snapshot(snap.clone(), 0);
    let request = model.take_request().expect("request");
    assert!(matches!(
        model.accept_page(request.request_id, sample_page(&snap)),
        LeaderboardResponseOutcome::Applied { .. }
    ));
    assert!(model.open_detail_for_visible(0));
    assert!(model.detail_open());
    let detail = model.selected_detail().expect("detail");
    assert_eq!(detail.group, RankingGroup::Cells);
    assert_eq!(detail.rank, 1);
    assert_eq!(detail.key, LeaderboardRowKey::Cell(10));
    assert_eq!(detail.identity.cell_id, 10);
    assert_eq!(detail.identity.genome, genome(1));
    assert_eq!(detail.identity.genome_short, "g1:01010101");
    assert_eq!(detail.identity.lineage_id, 7);
    assert_eq!(detail.life.state, CandidateLifeState::Dead);
    assert!(!detail.life.any_censored);
    assert!(!detail.life.any_partial);
    assert_eq!(detail.life.death.unwrap().tick, 100);
    assert_eq!(detail.life.death.unwrap().cause_code, 2);
    assert_eq!(
        detail.life.death.unwrap().label(LeaderboardLanguage::En),
        "Membrane ruptured"
    );
    assert_eq!(
        detail.life.death.unwrap().label(LeaderboardLanguage::Ru),
        "Мембрана разорвана"
    );
    assert_eq!(detail.career.parent, Some(9));
    assert_eq!(detail.career.birth_tick, 0);
    assert_eq!(detail.career.observed_from, 0);
    assert_eq!(detail.career.age_ticks, 100);
    assert_eq!(detail.counters.len(), rich_counters().fields().count());
    let useful = detail
        .counters
        .iter()
        .find(|row| row.field == "useful_raw")
        .unwrap();
    assert_eq!(useful.value, 500);
    assert_eq!(useful.unit, UnitKind::Raw);
    let offspring = detail
        .counters
        .iter()
        .find(|row| row.field == "offspring")
        .unwrap();
    assert_eq!(offspring.value, 2);
    assert_eq!(offspring.unit, UnitKind::Count);
    assert_eq!(detail.metrics.len(), 16);
    let efficiency = detail
        .metrics
        .iter()
        .find(|row| row.key == "efficiency_q16")
        .unwrap();
    assert_eq!(efficiency.q16, Some(32_768));
    assert_eq!(efficiency.raw, None);
    assert_eq!(efficiency.value.as_deref(), Some("0.5000"));
    assert_eq!(efficiency.unit, UnitKind::Ratio);
    assert!(efficiency.available());
    let lifespan = detail
        .metrics
        .iter()
        .find(|row| row.key == "lifespan_ticks")
        .unwrap();
    assert_eq!(lifespan.raw, Some(100));
    assert_eq!(lifespan.unit, UnitKind::Ticks);
    let seconds = detail
        .metrics
        .iter()
        .find(|row| row.key == "seconds_q16")
        .unwrap();
    assert_eq!(seconds.q16, Some(109_226));
    assert_eq!(seconds.value.as_deref(), Some(format_q16(109_226).as_str()));
    let defense = detail
        .metrics
        .iter()
        .find(|row| row.key == "defense_q16")
        .unwrap();
    assert_eq!(defense.q16, Some(16_384));
    assert_eq!(detail.efficiency.useful_raw, 500);
    assert_eq!(detail.efficiency.consumed_raw, 1_000);
    assert_eq!(detail.efficiency.efficiency_q16, Some(32_768));
    assert_eq!(detail.efficiency.built_raw, 100);
    assert_eq!(detail.efficiency.converted_raw, 200);
    assert_eq!(detail.efficiency.matter_efficiency_q16, Some(32_768));
    assert_eq!(detail.efficiency.spent_raw, 495);
    assert_eq!(detail.efficiency.spent_parts.len(), 10);
    let spent_sum: u64 = detail
        .efficiency
        .spent_parts
        .iter()
        .map(|part| part.raw)
        .sum();
    assert_eq!(spent_sum, 495);
    assert!(detail.efficiency.spent_parts[0].share_q16.is_some());
    assert_eq!(format_q16_percent(32_768), "50.0%");

    // Dead representative: follow is unavailable, other actions emit typed values.
    assert!(!model.detail_action_enabled(LeaderboardDetailAction::FollowCell));
    assert!(!model.trigger_detail_action(LeaderboardDetailAction::FollowCell));
    assert!(model.take_actions().is_empty());
    assert!(model.trigger_detail_action(LeaderboardDetailAction::OpenGenomeLab));
    assert_eq!(
        model.take_actions(),
        vec![LeaderboardAction::OpenGenomeLab {
            snapshot: snap.clone(),
            genome: genome(1),
            cell_id: 10,
            lineage_id: 7,
        }]
    );
    assert!(model.trigger_detail_action(LeaderboardDetailAction::ShowOnTimeline));
    assert_eq!(
        model.take_actions(),
        vec![LeaderboardAction::ShowOnTimeline {
            snapshot: snap.clone(),
            cell_id: 10,
            lineage_id: 7,
            genome: genome(1),
        }]
    );
    assert!(model.trigger_detail_action(LeaderboardDetailAction::ShowInLineage));
    assert_eq!(
        model.take_actions(),
        vec![LeaderboardAction::ShowInLineage {
            snapshot: snap.clone(),
            cell_id: 10,
            lineage_id: 7,
            genome: genome(1),
        }]
    );
    assert!(model.trigger_detail_action(LeaderboardDetailAction::ToggleCompare));
    assert_eq!(model.compare_keys().len(), 1);

    // Alive row: censored caveat and follow action available.
    assert!(model.open_detail_for_visible(2));
    let alive = model.selected_detail().unwrap();
    assert_eq!(alive.life.state, CandidateLifeState::Alive);
    assert!(alive.life.sample_censored);
    assert!(alive.life.any_censored);
    assert_eq!(alive.life.death, None);
    assert!(model.detail_action_enabled(LeaderboardDetailAction::FollowCell));
    assert!(model.trigger_detail_action(LeaderboardDetailAction::FollowCell));
    assert_eq!(
        model.take_actions(),
        vec![LeaderboardAction::FollowCell {
            snapshot: snap,
            cell_id: 12,
            lineage_id: 7,
        }]
    );
    assert!(model.trigger_detail_action(LeaderboardDetailAction::Close));
    assert!(!model.detail_open());
}

#[test]
fn compare_is_capped_at_three_and_reports_honest_caveats_without_verdict() {
    let mut model = LeaderboardModel::new();
    let snap = snapshot(100);
    model.update_live_snapshot(snap.clone(), 0);
    let request = model.take_request().expect("request");
    let counts = rich_counters();
    let page = page_from_rows(
        &snap,
        vec![
            dead_row(100, 1, 10, 1, 7, 0, 100, counts.clone()),
            alive_row(100, 2, 11, 2, 8, 20, counts.clone()),
            partial_alive_row(100, 3, 12, 3, 7, 0, 50, counts.clone()),
            dead_row(100, 4, 13, 4, 9, 10, 80, counts),
        ],
        4,
        None,
        0,
    );
    page.validate().expect("four-row page valid");
    assert!(matches!(
        model.accept_page(request.request_id, page),
        LeaderboardResponseOutcome::Applied { rows_added: 4 }
    ));

    assert!(model.select_visible(0));
    assert_eq!(model.toggle_compare_selected(), Some(CompareToggle::Added));
    assert!(model.select_visible(1));
    assert_eq!(model.toggle_compare_selected(), Some(CompareToggle::Added));
    assert!(model.select_visible(2));
    assert_eq!(model.toggle_compare_selected(), Some(CompareToggle::Added));
    assert_eq!(model.compare_keys().len(), 3);
    assert!(!model.compare_limit_reached());
    assert!(model.select_visible(3));
    assert_eq!(
        model.toggle_compare_selected(),
        Some(CompareToggle::LimitReached)
    );
    assert!(model.compare_limit_reached());
    assert_eq!(model.compare_keys().len(), 3);

    let compare = model.compare_model();
    assert_eq!(compare.candidates.len(), 3);
    assert_eq!(compare.candidates[0].key.key, LeaderboardRowKey::Cell(10));
    assert!(compare.candidates.iter().all(|candidate| candidate.found));
    assert!(compare.has_caveat(CompareCaveat::Censored));
    assert!(compare.has_caveat(CompareCaveat::Partial));
    assert!(compare.has_caveat(CompareCaveat::Incomparable));
    assert!(compare.incomparable);
    assert_eq!(compare.metrics.len(), 19);
    assert!(compare.metrics.iter().all(|row| row.cells.len() == 3));
    let lifespan = compare
        .metrics
        .iter()
        .find(|row| row.key == "lifespan_ticks")
        .unwrap();
    assert!(!lifespan.comparable);
    assert_eq!(lifespan.caveat, Some(CompareCaveat::Censored));
    let offspring = compare
        .metrics
        .iter()
        .find(|row| row.key == "totals.offspring")
        .unwrap();
    assert!(!offspring.comparable);
    assert_eq!(offspring.caveat, Some(CompareCaveat::Partial));
    assert!(!offspring.cells[2].available);
    assert!(offspring.cells[2].display.contains('◇'));
    assert!(
        compare.candidates[1]
            .caveats
            .contains(&CompareCaveat::Censored)
    );
    assert!(
        compare.candidates[2]
            .caveats
            .contains(&CompareCaveat::Partial)
    );

    // Removing a candidate frees the slot and clears the limit notice.
    let removed_key = model.compare_keys()[1].clone();
    assert_eq!(
        model.toggle_compare_key(removed_key),
        CompareToggle::Removed
    );
    assert!(!model.compare_limit_reached());
    assert_eq!(model.compare_keys().len(), 2);

    // Two complete dead rows with all measurements: comparable, no caveats.
    let mut clean = LeaderboardModel::new();
    let snap_clean = snapshot(100);
    clean.update_live_snapshot(snap_clean.clone(), 0);
    let request = clean.take_request().expect("request");
    let page = page_from_rows(
        &snap_clean,
        vec![
            dead_row(100, 1, 20, 5, 1, 0, 80, rich_counters()),
            dead_row(100, 2, 21, 6, 2, 0, 90, rich_counters()),
        ],
        2,
        None,
        0,
    );
    assert!(matches!(
        clean.accept_page(request.request_id, page),
        LeaderboardResponseOutcome::Applied { .. }
    ));
    clean.select_visible(0);
    clean.toggle_compare_selected();
    clean.select_visible(1);
    clean.toggle_compare_selected();
    let clean_compare = clean.compare_model();
    assert!(
        !clean_compare.incomparable,
        "caveats: {:?}",
        clean_compare.caveats
    );
    assert!(clean_compare.caveats.is_empty());
    assert!(clean_compare.metrics.iter().all(|row| row.comparable));

    // Direct cross-group comparison is explicitly marked DifferentGroup + Incomparable.
    let cell_row = dead_row(100, 1, 30, 1, 1, 0, 80, rich_counters());
    let genome_row = grouped_dead_row(100, 1, 31, 1, 5, 0, 80, rich_counters(), 2);
    let cell_key = CompareKey {
        group: RankingGroup::Cells,
        key: LeaderboardRowKey::Cell(30),
    };
    let genome_key = CompareKey {
        group: RankingGroup::Genomes,
        key: LeaderboardRowKey::Genome(genome_row.sample.genome.clone()),
    };
    let cell_lr = LeaderboardRow::new(RankingGroup::Cells, cell_row, None);
    let genome_lr = LeaderboardRow::new(RankingGroup::Genomes, genome_row, None);
    let rows = vec![
        (RankingGroup::Cells, &cell_lr),
        (RankingGroup::Genomes, &genome_lr),
    ];
    let cross = build_compare_model(
        LeaderboardLanguage::En,
        &[cell_key, genome_key],
        &rows,
        BASE_HZ,
    );
    assert!(cross.has_caveat(CompareCaveat::DifferentGroup));
    assert!(cross.has_caveat(CompareCaveat::Incomparable));
    assert!(cross.incomparable);
}

#[test]
fn keyboard_navigation_drives_tabs_search_filters_headers_table_and_detail() {
    let mut model = LeaderboardModel::new();
    let snap = snapshot(100);
    model.update_live_snapshot(snap.clone(), 0);
    let request = model.take_request().expect("request");
    assert!(matches!(
        model.accept_page(request.request_id, sample_page(&snap)),
        LeaderboardResponseOutcome::Applied { .. }
    ));
    assert_eq!(model.focus_area(), LeaderboardFocusArea::Tabs);

    assert!(model.handle_key(LeaderboardKey::Right));
    assert_eq!(model.filters().group, RankingGroup::Genomes);
    let request = model.take_request().expect("genomes request");
    assert_eq!(request.query.group, RankingGroup::Genomes);
    assert!(model.handle_key(LeaderboardKey::Left));
    assert_eq!(model.filters().group, RankingGroup::Cells);
    let request = model.take_request().expect("cells request");
    assert!(matches!(
        model.accept_page(request.request_id, sample_page(&snap)),
        LeaderboardResponseOutcome::Applied { .. }
    ));

    assert!(model.handle_key(LeaderboardKey::Tab));
    assert_eq!(model.focus_area(), LeaderboardFocusArea::Search);
    assert!(model.handle_key(LeaderboardKey::Char('1')));
    assert!(model.handle_key(LeaderboardKey::Char('2')));
    assert_eq!(model.filters().search, "12");
    assert_eq!(model.visible_len(), 1);
    assert!(model.handle_key(LeaderboardKey::Backspace));
    assert_eq!(model.filters().search, "1");
    assert!(model.handle_key(LeaderboardKey::Delete));
    assert_eq!(model.filters().search, "");
    assert_eq!(model.visible_len(), 3);

    assert!(model.handle_key(LeaderboardKey::Tab));
    assert_eq!(model.focus_area(), LeaderboardFocusArea::Filters);
    assert_eq!(model.focused_filter(), FilterControl::Life);
    assert!(model.handle_key(LeaderboardKey::Enter));
    assert_eq!(model.filters().life, LifeFilter::Alive);
    assert!(model.handle_key(LeaderboardKey::Enter));
    assert_eq!(model.filters().life, LifeFilter::Dead);
    let _ = model.drain_requests();
    assert!(model.handle_key(LeaderboardKey::Enter));
    assert_eq!(model.filters().life, LifeFilter::All);
    let request = model.take_request().expect("life reset request");
    assert!(matches!(
        model.accept_page(request.request_id, sample_page(&snap)),
        LeaderboardResponseOutcome::Applied { .. }
    ));

    assert!(model.handle_key(LeaderboardKey::Right));
    assert_eq!(model.focused_filter(), FilterControl::FromTick);
    assert!(model.handle_key(LeaderboardKey::Enter));
    assert_eq!(model.filter_edit().unwrap().buffer, "0");
    assert!(model.handle_key(LeaderboardKey::Backspace));
    assert!(model.handle_key(LeaderboardKey::Char('5')));
    assert_eq!(model.filter_edit().unwrap().buffer, "5");
    assert!(model.handle_key(LeaderboardKey::Enter));
    assert_eq!(model.filters().from_tick, 5);
    let request = model.take_request().expect("window request");
    assert_eq!(request.query.from_tick, 5);
    assert!(matches!(
        model.accept_page(request.request_id, sample_page(&snap)),
        LeaderboardResponseOutcome::Applied { .. }
    ));

    assert!(model.handle_key(LeaderboardKey::End));
    assert_eq!(model.focused_filter(), FilterControl::Reset);
    assert!(model.handle_key(LeaderboardKey::Enter));
    assert_eq!(model.filters().from_tick, 0);
    let request = model.take_request().expect("reset request");
    assert!(matches!(
        model.accept_page(request.request_id, sample_page(&snap)),
        LeaderboardResponseOutcome::Applied { .. }
    ));

    assert!(model.handle_key(LeaderboardKey::Tab));
    assert_eq!(model.focus_area(), LeaderboardFocusArea::Headers);
    assert!(model.handle_key(LeaderboardKey::Right));
    assert_eq!(model.focused_column(), 1);
    assert!(model.handle_key(LeaderboardKey::Enter));
    assert_eq!(model.sort().metric, RankingMetric::Efficiency);
    assert!(model.sort().descending);
    let request = model.take_request().expect("sort request");
    assert!(matches!(
        model.accept_page(request.request_id, sample_page(&snap)),
        LeaderboardResponseOutcome::Applied { .. }
    ));
    assert!(model.handle_key(LeaderboardKey::Enter));
    assert_eq!(model.sort().metric, RankingMetric::Efficiency);
    assert!(!model.sort().descending);
    let request = model.take_request().expect("sort asc request");
    assert!(matches!(
        model.accept_page(request.request_id, sample_page(&snap)),
        LeaderboardResponseOutcome::Applied { .. }
    ));

    assert!(model.handle_key(LeaderboardKey::Tab));
    assert_eq!(model.focus_area(), LeaderboardFocusArea::Table);
    assert!(model.handle_key(LeaderboardKey::Down));
    assert_eq!(model.selected_visible_index(), Some(0));
    assert!(model.handle_key(LeaderboardKey::Down));
    assert_eq!(model.selected_visible_index(), Some(1));
    assert!(model.handle_key(LeaderboardKey::Home));
    assert_eq!(model.selected_visible_index(), Some(0));
    assert!(model.handle_key(LeaderboardKey::Enter));
    assert!(model.detail_open());
    assert_eq!(model.focus_area(), LeaderboardFocusArea::Detail);
    assert_eq!(model.detail_action_index(), 0);
    assert!(model.handle_key(LeaderboardKey::Down));
    assert_eq!(model.detail_action_index(), 1);
    assert!(model.handle_key(LeaderboardKey::Enter));
    assert_eq!(
        model.take_actions(),
        vec![LeaderboardAction::ShowOnTimeline {
            snapshot: snap,
            cell_id: 10,
            lineage_id: 7,
            genome: genome(1),
        }]
    );
    assert!(model.handle_key(LeaderboardKey::Escape));
    assert!(!model.detail_open());
    assert_eq!(model.focus_area(), LeaderboardFocusArea::Table);
    assert!(model.take_actions().is_empty());
    assert!(model.handle_key(LeaderboardKey::Escape));
    assert_eq!(model.take_actions(), vec![LeaderboardAction::Close]);
    assert!(model.handle_key(LeaderboardKey::Char(' ')));
    assert_eq!(model.compare_keys().len(), 1);
    assert!(model.handle_key(LeaderboardKey::Char(' ')));
    assert_eq!(model.compare_keys().len(), 0);

    // Tab skips Detail while the drawer is closed and includes it when open.
    model.set_focus_area(LeaderboardFocusArea::Tabs);
    assert!(model.handle_key(LeaderboardKey::BackTab));
    assert_eq!(model.focus_area(), LeaderboardFocusArea::Table);
    assert!(model.open_detail_for_visible(0));
    model.set_focus_area(LeaderboardFocusArea::Table);
    assert!(model.handle_key(LeaderboardKey::Tab));
    assert_eq!(model.focus_area(), LeaderboardFocusArea::Detail);
    assert!(model.handle_key(LeaderboardKey::Tab));
    assert_eq!(model.focus_area(), LeaderboardFocusArea::Tabs);
}

#[test]
fn filter_editing_parses_numeric_lineage_and_genome_values() {
    let mut model = LeaderboardModel::new();
    let snap = snapshot(100);
    model.update_live_snapshot(snap.clone(), 0);
    let _ = model.take_request();

    model.set_focus_area(LeaderboardFocusArea::Filters);
    model.set_focused_filter(FilterControl::ToTick);
    assert!(model.activate_filter_control());
    for ch in "77".chars() {
        assert!(model.handle_key(LeaderboardKey::Char(ch)));
    }
    assert!(model.handle_key(LeaderboardKey::Enter));
    assert_eq!(model.filters().to_tick, Some(77));
    let request = model.take_request().expect("window request");
    assert_eq!(request.query.to_tick, Some(77));
    let _ = model.drain_requests();

    model.set_focused_filter(FilterControl::MinObservations);
    assert!(model.activate_filter_control());
    assert!(model.handle_key(LeaderboardKey::Backspace));
    assert!(model.handle_key(LeaderboardKey::Char('3')));
    assert!(model.handle_key(LeaderboardKey::Enter));
    assert_eq!(model.filters().min_observations, 3);
    let request = model.take_request().expect("min obs request");
    assert_eq!(request.query.min_observations, 3);
    let _ = model.drain_requests();

    model.set_focused_filter(FilterControl::Lineage);
    assert!(model.activate_filter_control());
    for ch in "42".chars() {
        assert!(model.handle_key(LeaderboardKey::Char(ch)));
    }
    assert!(model.handle_key(LeaderboardKey::Enter));
    assert_eq!(model.filters().lineage, Some(42));
    let request = model.take_request().expect("lineage request");
    assert_eq!(request.query.lineage, Some(42));
    let _ = model.drain_requests();

    model.set_focused_filter(FilterControl::Genome);
    assert!(model.activate_filter_control());
    let genome_hex = format!("1:{}", genome(3).digest.to_hex());
    for ch in genome_hex.chars() {
        assert!(model.handle_key(LeaderboardKey::Char(ch)));
    }
    assert!(model.handle_key(LeaderboardKey::Enter));
    assert_eq!(model.filters().genome, Some(genome(3)));
    let request = model.take_request().expect("genome request");
    assert_eq!(request.query.genome, Some(genome(3)));
    let _ = model.drain_requests();

    // Escape cancels an active edit without applying.
    model.set_focused_filter(FilterControl::MinAge);
    assert!(model.activate_filter_control());
    assert!(model.handle_key(LeaderboardKey::Char('9')));
    assert!(model.handle_key(LeaderboardKey::Escape));
    assert_eq!(model.filter_edit(), None);
    assert_eq!(model.filters().min_age, 0);
    assert!(model.take_request().is_none());
}

#[test]
fn every_career_field_has_a_distinct_localized_name_and_an_explicit_unit() {
    use vitagene_protocol::career::CareerCounters;
    use vitagene_ui_leaderboard::localization::counter_labels;
    let counters = CareerCounters::default();
    for language in LeaderboardLanguage::ALL {
        let mut names = std::collections::HashSet::new();
        for (field, _) in counters.fields() {
            let (label, unit) = counter_labels(language, field);
            assert!(
                names.insert(label),
                "duplicate {language:?} label for {field}"
            );
            assert_ne!(label, field);
            assert_ne!(
                label,
                text(language, LeaderboardTextKey::Unavailable),
                "{field}"
            );
            assert!(!label.contains('_') && !label.is_empty(), "{field}");
            if language == LeaderboardLanguage::Ru {
                assert!(label.chars().any(|c| ('А'..='я').contains(&c)), "{field}");
            }
            let expected = match field {
                "damage_taken_raw" | "damage_dealt_raw" | "healed_raw" | "mitigated_raw" => {
                    text(language, LeaderboardTextKey::UnitDamage)
                }
                "built_raw" | "absorbed_raw" | "converted_raw" | "received_raw"
                | "transferred_raw" | "lost_raw" => "q/65536",
                _ if field.ends_with("_raw") => "E/65536",
                _ => UnitKind::Count.label(language),
            };
            assert_eq!(unit, expected, "{field}");
        }
        assert_eq!(names.len(), 41);
        for &key in LeaderboardTextKey::ALL {
            let label = text(language, key).to_lowercase();
            assert!(
                !label.contains("сыр") && !label.split_whitespace().any(|word| word == "raw"),
                "{} still exposes a storage label: {label}",
                key.name()
            );
        }
    }
}

#[test]
fn localization_parity_and_command_metadata_are_complete() {
    assert!(!LeaderboardTextKey::ALL.is_empty());
    for key in LeaderboardTextKey::ALL {
        let en = key.text(LeaderboardLanguage::En);
        let ru = key.text(LeaderboardLanguage::Ru);
        assert!(!en.is_empty(), "empty EN for {}", key.name());
        assert!(!ru.is_empty(), "empty RU for {}", key.name());
        assert_ne!(en, ru, "EN and RU must differ for {}", key.name());
        assert!(
            ru.chars().any(|ch| ('\u{0400}'..='\u{04FF}').contains(&ch)),
            "RU string lacks Cyrillic for {}: {ru}",
            key.name()
        );
        assert_eq!(text(LeaderboardLanguage::En, *key), en);
    }

    for group in [
        RankingGroup::Cells,
        RankingGroup::Genomes,
        RankingGroup::Lineages,
    ] {
        assert_ne!(tab_label(LeaderboardLanguage::En, group), "");
        assert_ne!(tab_label(LeaderboardLanguage::Ru, group), "");
        assert_ne!(
            tab_label(LeaderboardLanguage::En, group),
            tab_label(LeaderboardLanguage::Ru, group)
        );
    }
    for life in [LifeFilter::All, LifeFilter::Alive, LifeFilter::Dead] {
        assert_ne!(
            life_label(LeaderboardLanguage::En, life),
            life_label(LeaderboardLanguage::Ru, life)
        );
    }
    for code in 1..=7u8 {
        let en = death_cause_label(LeaderboardLanguage::En, code);
        let ru = death_cause_label(LeaderboardLanguage::Ru, code);
        assert_ne!(en, ru, "death cause {code}");
        assert!(ru.chars().any(|ch| ('\u{0400}'..='\u{04FF}').contains(&ch)));
        assert_ne!(death_cause_key(code), "unknown");
    }
    assert_eq!(
        death_cause_label(LeaderboardLanguage::En, 99),
        "Unknown cause"
    );
    for key in FITNESS_METRIC_KEYS {
        assert_ne!(metric_label(LeaderboardLanguage::En, key), "");
        assert_ne!(metric_label(LeaderboardLanguage::Ru, key), "");
        assert_ne!(
            metric_label(LeaderboardLanguage::En, key),
            metric_label(LeaderboardLanguage::Ru, key)
        );
        assert!(!metric_label(LeaderboardLanguage::En, key).contains("Unavailable"));
    }
    for metric in [
        RankingMetric::Longevity,
        RankingMetric::Efficiency,
        RankingMetric::Reproduction,
        RankingMetric::Foraging,
        RankingMetric::Defense,
        RankingMetric::Innovation,
        RankingMetric::EnergyRate,
        RankingMetric::MatterRate,
        RankingMetric::Offspring,
        RankingMetric::Actions,
        RankingMetric::Mutations,
        RankingMetric::MatterEfficiency,
        RankingMetric::Age,
    ] {
        assert_ne!(
            ranking_metric_label(LeaderboardLanguage::En, metric),
            ranking_metric_label(LeaderboardLanguage::Ru, metric)
        );
    }
    for unit in [
        UnitKind::Raw,
        UnitKind::Count,
        UnitKind::Ticks,
        UnitKind::Seconds,
        UnitKind::Ratio,
        UnitKind::RawPerSecond,
        UnitKind::PerSecond,
        UnitKind::RawPerChild,
    ] {
        assert_ne!(
            unit.label(LeaderboardLanguage::En),
            unit.label(LeaderboardLanguage::Ru)
        );
    }

    let visual = phenotype_visual_from_dto(&wavy_cyan_visual());
    let en = describe_preview_localized(
        LeaderboardLanguage::En,
        Some(&visual),
        24,
        PreviewTheme::Dark,
    );
    let ru = describe_preview_localized(
        LeaderboardLanguage::Ru,
        Some(&visual),
        24,
        PreviewTheme::Dark,
    );
    assert!(en.aria_label.contains("Wavy"));
    assert!(en.aria_label.contains("24 px"));
    assert!(en.alt_text.contains("stipple"));
    assert!(ru.aria_label.contains("Волнистая"));
    assert!(ru.aria_label.contains("крапинки"));
    assert_ne!(en.aria_label, ru.aria_label);
    assert_ne!(en.alt_text, ru.alt_text);
    assert!(!en.caption.is_empty());
    let default_en =
        describe_preview_localized(LeaderboardLanguage::En, None, 24, PreviewTheme::Dark);
    let default_ru =
        describe_preview_localized(LeaderboardLanguage::Ru, None, 24, PreviewTheme::Dark);
    assert!(default_en.alt_text.contains("Default portrait"));
    assert!(default_ru.alt_text.contains("Базовый портрет"));

    assert_eq!(shortcut(), LEADERBOARD_SHORTCUT);
    assert_eq!(LEADERBOARD_SHORTCUT, "ctrl-shift-h");
    assert!(matches_shortcut("h", true, true, false, false));
    assert!(matches_shortcut("H", true, true, false, false));
    assert!(!matches_shortcut("h", false, true, false, false));
    assert!(!matches_shortcut("h", true, false, false, false));
    assert!(!matches_shortcut("h", true, true, true, false));
    assert!(!matches_shortcut("l", true, true, false, false));
    let command = command();
    assert_eq!(command, LEADERBOARD_OPEN_COMMAND);
    assert_eq!(command.id, "leaderboard.open");
    assert_eq!(command.shortcut, "ctrl-shift-h");
    assert_eq!(command.action_id, "open-leaderboard");
    assert_ne!(
        command.title(LeaderboardLanguage::En),
        command.title(LeaderboardLanguage::Ru)
    );
    assert_ne!(
        command.description(LeaderboardLanguage::En),
        command.description(LeaderboardLanguage::Ru)
    );
    assert!(command.keywords.contains(&"leaderboard"));
    assert!(command.keywords.contains(&"рейтинг"));
}

#[test]
fn virtualization_window_range_is_bounded_and_clamped() {
    assert_eq!(virtual_window_range(10_000, 5_000, 12), 5_000..5_012);
    assert_eq!(virtual_window_range(10_000, 9_995, 12), 9_995..10_000);
    assert_eq!(virtual_window_range(10_000, 20_000, 12), 10_000..10_000);
    assert_eq!(virtual_window_range(0, 0, 12), 0..0);
    assert_eq!(virtual_window_range(10, 0, 0), 0..0);
    assert_eq!(virtual_window_range(10_000, 0, 40).len(), 40);
}

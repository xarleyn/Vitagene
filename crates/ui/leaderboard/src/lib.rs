//! Standalone GPUI Leaderboard / Hall of Fame panel and headless controller
//! (VIT-142).
//!
//! This crate is a read-only `vitagene-ui-*` presentation crate: it depends on
//! `gpui`, `vitagene-protocol`, `vitagene-analytics`, `vitagene-render` and
//! `vitagene-ui-phenotype`, owns no simulation state and never touches the
//! world, RNG or `state_hash`. The headless [`LeaderboardModel`] handles
//! snapshot-bound `GetGenomeLeaderboard` requests, throttling, stale-ignore,
//! live/frozen binding, local search filtering, pagination/cursors,
//! selection/detail/compare state and keyboard navigation.
//!
//! The crate never depends on `apps/desktop`; desktop integration lives in
//! `apps/desktop/src/leaderboard_ui.rs` and is driven only through the typed
//! public API: [`LeaderboardPanel`], [`LeaderboardAction`],
//! [`LeaderboardRequest`], [`LeaderboardCommand`], [`shortcut`] and
//! [`command`].
#![forbid(unsafe_code)]

pub mod command;
pub mod localization;
pub mod model;
pub mod panel;
pub mod presentation;

pub use command::{
    LEADERBOARD_COMMAND_ID, LEADERBOARD_OPEN_COMMAND, LEADERBOARD_SHORTCUT, LeaderboardAction,
    LeaderboardCommand, command, matches_shortcut, shortcut,
};
pub use localization::{
    LeaderboardLanguage, LeaderboardTextKey, LocalizedPreviewDescription, UnitKind,
    death_cause_key, death_cause_label, describe_preview_localized, life_label, metric_label,
    phenotype_visual_from_dto, ranking_metric_label, tab_label, text,
};
pub use model::{
    CompareToggle, FilterControl, FilterEdit, LEADERBOARD_COMPARE_LIMIT,
    LEADERBOARD_DEFAULT_MIN_INTERVAL_MS, LEADERBOARD_DEFAULT_MIN_TICK_DELTA,
    LEADERBOARD_DEFAULT_PAGE_SIZE, LEADERBOARD_PODIUM_ROWS, LeaderboardColumn,
    LeaderboardDetailAction, LeaderboardFilters, LeaderboardFocusArea, LeaderboardKey,
    LeaderboardModel, LeaderboardRequest, LeaderboardResponseOutcome, LeaderboardRow,
    LeaderboardRowKey, LeaderboardSnapshotMode, LeaderboardSort, LeaderboardStatus,
    LeaderboardThrottle, virtual_window_range,
};
pub use panel::{
    LEADERBOARD_DETAIL_PREVIEW_PX, LEADERBOARD_HEADER_HEIGHT_PX, LEADERBOARD_PODIUM_PREVIEW_PX,
    LEADERBOARD_PODIUM_STRIP_HEIGHT_PX, LEADERBOARD_ROW_HEIGHT_PX, LEADERBOARD_ROW_PREVIEW_PX,
    LEADERBOARD_TABLE_HEIGHT_PX, LeaderboardPanel, LeaderboardRequestsQueued, LeaderboardTheme,
};
pub use presentation::{
    CandidateIdentity, CandidateLifeState, CareerSampleInfo, CompareCandidate, CompareCaveat,
    CompareCell, CompareKey, CompareMetricRow, CompareModel, CounterRow, DeathInfo, DetailView,
    EfficiencyBreakdown, FITNESS_METRIC_KEYS, GroupStats, LifeSummary, MAIN_COLUMNS, MetricRow,
    SpentPart, VISIBLE_METRIC_COLUMNS, build_compare_model, build_detail, candidate_aria_label,
    candidate_label, career_counter_rows, column_value, column_value_text, efficiency_breakdown,
    fitness_metric_rows, format_q16, format_q16_percent, genome_full_id, genome_short_id,
    life_summary, q16_ratio, ranking_metric_value_text, row_key, row_matches_search,
};

//! Headless leaderboard snapshot generation (VIT-143).
//!
//! Builds one canonical `LeaderboardSnapshotV1` from the final committed
//! simulation state using the same career filters/sort/Pareto semantics as
//! the v2.2 host query. Observational only: no RNG is consumed and no
//! simulation state or `state_hash` changes.

use vitagene_analytics::leaderboard_archive::{
    LeaderboardSnapshotBuildParams, build_leaderboard_snapshot,
};
use vitagene_protocol::Digest;
use vitagene_protocol::leaderboard_archive::{LeaderboardSnapshotQueryV1, LeaderboardVersionsV1};
use vitagene_protocol::sim::SnapshotRefV1;
use vitagene_protocol::sim_v2_queries::{
    LifeFilter, RankingGroup, RankingMetric, VISUAL_PHENOTYPE_PALETTE_VERSION,
};
use vitagene_scheduler::Simulation;

use crate::cli::CliArgs;
use crate::{HEADLESS_BRANCH_ID, HEADLESS_WORLD_ID};

pub(crate) fn has_tuning_flags(args: &CliArgs) -> bool {
    args.leaderboard_group.is_some()
        || args.leaderboard_life.is_some()
        || args.leaderboard_sort.is_some()
        || args.leaderboard_top.is_some()
        || args.leaderboard_from_tick.is_some()
        || args.leaderboard_to_tick.is_some()
        || args.leaderboard_min_age.is_some()
        || args.leaderboard_min_observations.is_some()
        || args.leaderboard_pareto_x.is_some()
        || args.leaderboard_pareto_y.is_some()
        || args.leaderboard_asc
}

pub(crate) fn parse_leaderboard_query(
    args: &CliArgs,
) -> Result<LeaderboardSnapshotQueryV1, String> {
    let mut query = LeaderboardSnapshotQueryV1::default_cells();
    if let Some(value) = args.leaderboard_group.as_deref() {
        query.group = RankingGroup::parse(value).ok_or_else(|| {
            format!(
                "invalid value `{value}` for --leaderboard-group: expected cells, genomes or lineages"
            )
        })?;
    }
    if let Some(value) = args.leaderboard_life.as_deref() {
        query.life = LifeFilter::parse(value).ok_or_else(|| {
            format!("invalid value `{value}` for --leaderboard-life: expected all, alive or dead")
        })?;
    }
    if let Some(value) = args.leaderboard_sort.as_deref() {
        query.sort = RankingMetric::parse(value).ok_or_else(|| {
            format!("invalid value `{value}` for --leaderboard-sort: unknown ranking metric")
        })?;
    }
    if let Some(value) = args.leaderboard_pareto_x.as_deref() {
        query.pareto_x = RankingMetric::parse(value).ok_or_else(|| {
            format!("invalid value `{value}` for --leaderboard-pareto-x: unknown ranking metric")
        })?;
    }
    if let Some(value) = args.leaderboard_pareto_y.as_deref() {
        query.pareto_y = RankingMetric::parse(value).ok_or_else(|| {
            format!("invalid value `{value}` for --leaderboard-pareto-y: unknown ranking metric")
        })?;
    }
    if let Some(value) = args.leaderboard_top {
        query.top_n = value;
    }
    if let Some(value) = args.leaderboard_from_tick {
        query.from_tick = value;
    }
    if let Some(value) = args.leaderboard_to_tick {
        query.to_tick = Some(value);
    }
    if let Some(value) = args.leaderboard_min_age {
        query.min_age = value;
    }
    if let Some(value) = args.leaderboard_min_observations {
        query.min_observations = value;
    }
    if args.leaderboard_asc {
        query.descending = false;
    }
    Ok(query)
}

pub(crate) fn build_run_leaderboard_json(
    sim: &Simulation,
    args: &CliArgs,
) -> Result<String, String> {
    let query = parse_leaderboard_query(args)?;
    let snapshot_v2 = sim
        .to_snapshot_v2(HEADLESS_WORLD_ID)
        .map_err(|error| format!("failed to capture v2 snapshot for leaderboard: {error}"))?;
    let world_config = &snapshot_v2.world_config;
    let versions = LeaderboardVersionsV1::current(
        world_config.ruleset_version,
        world_config.ruleset_hash,
        world_config.isa_version,
        VISUAL_PHENOTYPE_PALETTE_VERSION,
    );
    let tick = sim.tick().get();
    let snapshot_ref = SnapshotRefV1 {
        world_epoch: 0,
        branch_id: HEADLESS_BRANCH_ID,
        tick,
        revision: 0,
        snapshot_token: None,
    };
    let career_snapshot = sim.career_snapshot();
    let mut careers =
        Vec::with_capacity(career_snapshot.live.len() + career_snapshot.archived.len());
    careers.extend(career_snapshot.live);
    careers.extend(career_snapshot.archived);
    let params = LeaderboardSnapshotBuildParams {
        world_id: HEADLESS_WORLD_ID,
        branch_id: HEADLESS_BRANCH_ID,
        tick,
        state_hash: Digest::from_bytes(sim.state_hash()),
        snapshot_ref,
        versions,
        query,
        base_hz: sim.config().cadence.base_hz,
        evicted: sim.careers_evicted(),
    };
    let snapshot = build_leaderboard_snapshot(&params, &careers)
        .map_err(|error| format!("failed to build leaderboard snapshot: {error}"))?;
    snapshot
        .to_canonical_json()
        .map_err(|error| format!("failed to serialize leaderboard snapshot: {error}"))
}

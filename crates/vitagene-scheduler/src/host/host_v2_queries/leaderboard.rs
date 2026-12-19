//! VIT-140 v2.2 read-only career scorecards and leaderboards.
//!
//! The host selects and filters committed career records, groups them, and
//! delegates metric/ratio and Pareto math to `vitagene_analytics::fitness`.
//! No simulation state, RNG stream or `state_hash` input is modified. The only
//! interior-mutability side effect is the existing ephemeral visual-phenotype
//! cache, which is derived and never persisted or hashed.

use super::*;
use std::cmp::Ordering;

use vitagene_analytics::fitness::{
    GroupFlows, career_age_ticks, metrics_and_flows_for_group, pareto_flags_ordered,
};
use vitagene_protocol::career::{CareerCounters, CellCareerSummary};
use vitagene_protocol::sim_v2_queries::{
    LeaderboardPageV1, LeaderboardQueryV1, LifeFilter, MAX_LEADERBOARD_PAGE, MAX_LEADERBOARD_SCAN,
    RankingGroup, ScorecardV1,
};

fn enforce_scan_limit(count: usize, what: &str) -> Result<(), SimV2ErrorV1> {
    if count > MAX_LEADERBOARD_SCAN {
        return Err(qerr(
            SimErrorCode::QuotaExceeded,
            false,
            format!("{what} has {count} entries, limit is {MAX_LEADERBOARD_SCAN}"),
        ));
    }
    Ok(())
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum GroupKey {
    Cell(u64),
    Genome(GenomeRefV1),
    Lineage(u64),
}

fn median_age(sorted: &[u64]) -> u64 {
    let len = sorted.len();
    let mid = len / 2;
    if len % 2 == 1 {
        sorted[mid]
    } else {
        let lo = sorted[mid - 1];
        let hi = sorted[mid];
        lo + (hi - lo) / 2
    }
}

fn scorecard_from_group(
    mut careers: Vec<CellCareerSummary>,
    snapshot_tick: u64,
    base_hz: u32,
) -> (ScorecardV1, GroupFlows) {
    // Input records are scanned in ascending cell_id order, so the first
    // record is the canonical representative (lowest cell_id) of the group.
    careers.sort_unstable_by_key(|career| career.cell_id);
    let sample = careers[0].clone();
    let living = careers
        .iter()
        .filter(|career| career.death.is_none())
        .count();
    let dead = careers
        .iter()
        .filter(|career| career.death.is_some())
        .count();
    let partial = careers.iter().filter(|career| career.partial()).count();
    let mut ages: Vec<u64> = careers
        .iter()
        .map(|career| career_age_ticks(career, snapshot_tick))
        .collect();
    ages.sort_unstable();
    let max_age = *ages.last().unwrap_or(&0);
    let median_age = median_age(&ages);
    let total_ticks = ages
        .iter()
        .fold(0u64, |total, age| total.saturating_add(*age));
    let max_depth = careers
        .iter()
        .map(|career| career.birth_depth)
        .max()
        .unwrap_or(0);
    let mut totals = CareerCounters::default();
    for career in &careers {
        totals.merge(&career.counts);
    }
    let (metrics, flows) = metrics_and_flows_for_group(&careers, snapshot_tick, base_hz);
    let score = ScorecardV1 {
        sample,
        living: living as u32,
        dead: dead as u32,
        partial: partial as u32,
        total_ticks,
        max_age,
        median_age,
        max_depth,
        totals,
        metrics,
        rank: 0,
        pareto: None,
        preview: None,
    };
    (score, flows)
}

impl HostCore {
    pub(crate) fn query_leaderboard(
        &self,
        query: &LeaderboardQueryV1,
        single: bool,
    ) -> Result<LeaderboardPageV1, SimV2ErrorV1> {
        self.check_v2_query_snapshot(&query.snapshot)?;
        let snapshot_tick = self.tick_u64();
        let to_tick = query.to_tick.unwrap_or(snapshot_tick);
        let base_hz = self.sim.config().cadence.base_hz;

        // Bound the full scan before any group work. Query work budget is
        // charged deterministically for every scanned record.
        let mut records: Vec<CellCareerSummary> = self.sim.careers().cloned().collect();
        let scanned = records.len();
        enforce_scan_limit(scanned, "leaderboard career scan")?;
        self.charge_query_work_v2((scanned as u64).max(1))?;
        records.sort_unstable_by_key(|career| career.cell_id);

        // Filter whole careers; an overlapping window includes the career
        // unchanged without inventing a spend split inside the window.
        let filtered: Vec<CellCareerSummary> = records
            .into_iter()
            .filter(|career| {
                if let Some(cell_id) = query.cell_id
                    && career.cell_id != cell_id
                {
                    return false;
                }
                if let Some(genome) = &query.genome
                    && &career.genome != genome
                {
                    return false;
                }
                if let Some(lineage) = query.lineage
                    && career.lineage_id != lineage
                {
                    return false;
                }
                let life_ok = match query.life {
                    LifeFilter::All => true,
                    LifeFilter::Alive => career.death.is_none(),
                    LifeFilter::Dead => career.death.is_some(),
                };
                if !life_ok {
                    return false;
                }
                let end_tick = career
                    .death
                    .map_or(snapshot_tick, |(death_tick, _)| death_tick);
                if career.birth_tick > to_tick || end_tick < query.from_tick {
                    return false;
                }
                career_age_ticks(career, snapshot_tick) >= query.min_age
            })
            .collect();

        let mut groups: BTreeMap<GroupKey, Vec<CellCareerSummary>> = BTreeMap::new();
        for career in filtered {
            let key = match query.group {
                RankingGroup::Cells => GroupKey::Cell(career.cell_id),
                RankingGroup::Genomes => GroupKey::Genome(career.genome.clone()),
                RankingGroup::Lineages => GroupKey::Lineage(career.lineage_id),
            };
            groups.entry(key).or_default().push(career);
        }

        let mut rows = Vec::with_capacity(groups.len());
        for group in groups.into_values() {
            if (group.len() as u64) < u64::from(query.min_observations) {
                continue;
            }
            rows.push(scorecard_from_group(group, snapshot_tick, base_hz));
        }
        enforce_scan_limit(rows.len(), "leaderboard result groups")?;

        // Pareto front is computed over the complete filtered result set,
        // before pagination, using the configurable axes.
        let keys: Vec<_> = rows
            .iter()
            .map(|(row, flows)| {
                (
                    flows.key(row, query.pareto_x),
                    flows.key(row, query.pareto_y),
                )
            })
            .collect();
        let flags = pareto_flags_ordered(&keys);
        for ((row, _), flag) in rows.iter_mut().zip(flags) {
            row.pareto = Some(flag);
        }

        // Sort by the requested metric (unavailable keys always sort last),
        // then by canonical group representative cell_id for determinism.
        rows.sort_by(|(left, left_flows), (right, right_flows)| {
            let left_key = left_flows.key(left, query.sort);
            let right_key = right_flows.key(right, query.sort);
            match (left_key, right_key) {
                (Some(a), Some(b)) => {
                    let order = if query.descending {
                        b.cmp(&a)
                    } else {
                        a.cmp(&b)
                    };
                    order.then_with(|| left.sample.cell_id.cmp(&right.sample.cell_id))
                }
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => left.sample.cell_id.cmp(&right.sample.cell_id),
            }
        });
        let total_usize = rows.len();
        let total = u32::try_from(total_usize).map_err(|_| {
            qerr(
                SimErrorCode::Internal,
                false,
                "leaderboard total does not fit u32",
            )
        })?;
        for (index, (row, _)) in rows.iter_mut().enumerate() {
            row.rank = u32::try_from(index + 1).map_err(|_| {
                qerr(
                    SimErrorCode::Internal,
                    false,
                    "leaderboard rank does not fit u32",
                )
            })?;
        }

        if single && total != 1 {
            if total == 0 {
                return Err(qerr(
                    SimErrorCode::NotFound,
                    false,
                    "scorecard target not found for the requested filters",
                ));
            }
            return Err(qerr(
                SimErrorCode::Internal,
                false,
                "scorecard query matched more than one group",
            ));
        }

        let (start, end, next_cursor) = if single {
            (0usize, total_usize, None)
        } else {
            let offset = query.offset().map_err(|_| {
                qerr(
                    SimErrorCode::InvalidPayload,
                    false,
                    "invalid leaderboard cursor",
                )
            })?;
            if offset > 0 && offset >= total_usize {
                return Err(qerr(
                    SimErrorCode::StaleSnapshot,
                    true,
                    "leaderboard cursor is out of bounds for the current result set",
                ));
            }
            if query.page.limit == 0 || query.page.limit as usize > MAX_LEADERBOARD_PAGE {
                return Err(qerr(
                    SimErrorCode::InvalidPayload,
                    false,
                    "invalid leaderboard page limit",
                ));
            }
            let limit = query.page.limit as usize;
            let end = offset.saturating_add(limit).min(total_usize);
            let next_cursor = if end < total_usize {
                let next_offset = u32::try_from(end).map_err(|_| {
                    qerr(
                        SimErrorCode::Internal,
                        false,
                        "leaderboard cursor offset overflow",
                    )
                })?;
                Some(query.cursor(next_offset).map_err(|error| {
                    qerr(
                        SimErrorCode::Internal,
                        false,
                        format!("failed to build leaderboard cursor: {error}"),
                    )
                })?)
            } else {
                None
            };
            (offset, end, next_cursor)
        };
        let mut page_rows: Vec<ScorecardV1> = rows.drain(start..end).map(|(row, _)| row).collect();

        // Unique previews for the returned page only, sorted by canonical
        // GenomeRefV1 and resolved through one batched phenotype-cache lock.
        let unique_genomes: Vec<GenomeRefV1> = page_rows
            .iter()
            .map(|row| row.sample.genome.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let genome_ids: Vec<GenomeId> = unique_genomes
            .iter()
            .map(|genome| {
                self.find_genome_id(genome).ok_or_else(|| {
                    qerr(
                        SimErrorCode::Internal,
                        false,
                        "leaderboard genome missing from interned store",
                    )
                })
            })
            .collect::<Result<_, _>>()?;
        let mut previews: Vec<(GenomeRefV1, VisualPhenotypeV1)> =
            Vec::with_capacity(unique_genomes.len());
        let mut preview_slots: BTreeMap<GenomeRefV1, u16> = BTreeMap::new();
        {
            let mut cache = self.sim.lock_phenotype_cache();
            for (index, (genome, genome_id)) in
                unique_genomes.into_iter().zip(genome_ids).enumerate()
            {
                let entry = cache.resolve(&self.sim.genomes, genome_id).ok_or_else(|| {
                    qerr(
                        SimErrorCode::Internal,
                        false,
                        "failed to resolve leaderboard phenotype",
                    )
                })?;
                let slot = u16::try_from(index).map_err(|_| {
                    qerr(
                        SimErrorCode::QuotaExceeded,
                        false,
                        "too many leaderboard previews",
                    )
                })?;
                preview_slots.insert(genome.clone(), slot);
                previews.push((genome, entry.visual));
            }
        }
        for row in &mut page_rows {
            row.preview = Some(*preview_slots.get(&row.sample.genome).ok_or_else(|| {
                qerr(
                    SimErrorCode::Internal,
                    false,
                    "leaderboard preview missing for row",
                )
            })?);
        }

        let page = LeaderboardPageV1 {
            snapshot: self.current_snapshot(),
            base_hz,
            total,
            evicted: self.sim.careers_evicted(),
            next_cursor,
            rows: page_rows,
            previews,
        };
        page.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid LeaderboardPageV1: {error}"),
            )
        })?;
        Ok(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vitagene_protocol::sim_v2::SimV2ErrorCode;

    #[test]
    fn leaderboard_scan_limit_boundary_returns_non_retryable_quota_error() {
        assert!(enforce_scan_limit(0, "scan").is_ok());
        assert!(enforce_scan_limit(MAX_LEADERBOARD_SCAN, "scan").is_ok());
        let error = enforce_scan_limit(MAX_LEADERBOARD_SCAN + 1, "scan")
            .expect_err("one above scan limit must fail");
        assert!(!error.retryable);
        match error.code {
            SimV2ErrorCode::Core(SimErrorCode::QuotaExceeded) => {}
            other => panic!("expected QuotaExceeded, got {other:?}"),
        }
    }
}

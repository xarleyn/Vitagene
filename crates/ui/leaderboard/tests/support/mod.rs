#![allow(dead_code)]
#![allow(clippy::too_many_arguments)]

use vitagene_analytics::fitness::metrics_for_career;
use vitagene_protocol::career::{CareerCounters, CellCareerSummary};
use vitagene_protocol::ids::{BranchId, Digest};
use vitagene_protocol::sim::{GenomeRefV1, SnapshotRefV1};
use vitagene_protocol::sim_v2_queries::{LeaderboardPageV1, ScorecardV1, VisualPhenotypeV1};

use vitagene_ui_leaderboard::LeaderboardRequest;

pub const BASE_HZ: u32 = 60;

pub fn snapshot(tick: u64) -> SnapshotRefV1 {
    SnapshotRefV1 {
        world_epoch: 7,
        branch_id: BranchId::from_bytes([0x42; 16]),
        tick,
        revision: tick.saturating_add(1),
        snapshot_token: None,
    }
}

pub fn snapshot_in_epoch(epoch: u64, tick: u64) -> SnapshotRefV1 {
    let mut snapshot = snapshot(tick);
    snapshot.world_epoch = epoch;
    snapshot
}

pub fn genome(seed: u8) -> GenomeRefV1 {
    let mut bytes = [seed; 32];
    bytes[0] = seed;
    bytes[31] = seed.wrapping_mul(3);
    GenomeRefV1::new(1, Digest::from_bytes(bytes))
}

pub fn default_visual_for_genome(genome: &GenomeRefV1) -> VisualPhenotypeV1 {
    let bytes = genome.digest.as_bytes();
    VisualPhenotypeV1 {
        schema_version: 1,
        palette_version: 1,
        rgb8: [bytes[0], bytes[1], bytes[2]],
        wall_thickness_q16: 32_768,
        wall_waviness_q16: 24_000,
        shape_class: bytes[3] % 5,
        shape_param_q16: 16_384,
        phenotype_digest: *bytes,
    }
}

pub fn wavy_cyan_visual() -> VisualPhenotypeV1 {
    VisualPhenotypeV1 {
        schema_version: 1,
        palette_version: 1,
        rgb8: [181, 255, 255],
        wall_thickness_q16: 26_000,
        wall_waviness_q16: 40_000,
        shape_class: 1,
        shape_param_q16: 10_000,
        phenotype_digest: [0xAB; 32],
    }
}

pub fn rich_counters() -> CareerCounters {
    CareerCounters {
        offspring: 2,
        mutations: 1,
        hgt_exchanges: 1,
        hgt_integrations: 1,
        external_raw: 600,
        chemical_raw: 400,
        useful_raw: 500,
        prey_energy_raw: 100,
        energy_lost_raw: 50,
        vm_raw: 100,
        maintenance_raw: 200,
        movement_raw: 50,
        actions_raw: 40,
        bonds_raw: 10,
        repair_raw: 20,
        reinforce_raw: 5,
        division_raw: 30,
        envelope_raw: 15,
        metabolism_raw: 25,
        absorbed_raw: 300,
        converted_raw: 200,
        built_raw: 100,
        actions: 12,
        reactions: 3,
        absorb_attempts: 4,
        absorptions: 2,
        attack_attempts: 2,
        attacks: 1,
        repair_attempts: 3,
        repairs: 2,
        transfer_attempts: 2,
        transfers: 1,
        signals: 5,
        bonds: 1,
        damage_dealt_raw: 20,
        damage_taken_raw: 30,
        healed_raw: 10,
        mitigated_raw: 10,
        ..Default::default()
    }
}

pub fn dead_sample(
    cell_id: u64,
    genome_seed: u8,
    lineage_id: u64,
    birth_tick: u64,
    death_tick: u64,
    counts: CareerCounters,
) -> CellCareerSummary {
    CellCareerSummary {
        cell_id,
        genome: genome(genome_seed),
        lineage_id,
        parent: (cell_id > 1).then_some(cell_id - 1),
        birth_depth: 1,
        birth_tick,
        observed_from: birth_tick,
        age_ticks: death_tick.saturating_sub(birth_tick),
        death: Some((death_tick, 2)),
        counts,
    }
}

pub fn alive_sample(
    cell_id: u64,
    genome_seed: u8,
    lineage_id: u64,
    birth_tick: u64,
    now_tick: u64,
    counts: CareerCounters,
) -> CellCareerSummary {
    CellCareerSummary {
        cell_id,
        genome: genome(genome_seed),
        lineage_id,
        parent: (cell_id > 1).then_some(cell_id - 1),
        birth_depth: 1,
        birth_tick,
        observed_from: birth_tick,
        age_ticks: now_tick.saturating_sub(birth_tick),
        death: None,
        counts,
    }
}

pub fn partial_sample(
    cell_id: u64,
    genome_seed: u8,
    lineage_id: u64,
    birth_tick: u64,
    observed_from: u64,
    end_tick: u64,
    death: Option<(u64, u8)>,
    counts: CareerCounters,
) -> CellCareerSummary {
    CellCareerSummary {
        cell_id,
        genome: genome(genome_seed),
        lineage_id,
        parent: (cell_id > 1).then_some(cell_id - 1),
        birth_depth: 1,
        birth_tick,
        observed_from,
        age_ticks: end_tick.saturating_sub(birth_tick),
        death,
        counts,
    }
}

pub fn scorecard_from_sample(
    sample: CellCareerSummary,
    now_tick: u64,
    rank: u32,
    living: u32,
    dead: u32,
    partial: u32,
) -> ScorecardV1 {
    let end_tick = sample.death.map_or(now_tick, |(tick, _)| tick);
    let age = end_tick.saturating_sub(sample.birth_tick);
    let records = u64::from((living.saturating_add(dead)).max(1));
    let total_ticks = age.saturating_mul(records).max(age);
    let metrics = metrics_for_career(&sample, now_tick, BASE_HZ);
    let totals = sample.counts.clone();
    ScorecardV1 {
        sample,
        living,
        dead,
        partial,
        total_ticks,
        max_age: age,
        median_age: age,
        max_depth: 2,
        totals,
        metrics,
        rank,
        pareto: Some(rank <= 2),
        preview: None,
    }
}

pub fn dead_row(
    now_tick: u64,
    rank: u32,
    cell_id: u64,
    genome_seed: u8,
    lineage_id: u64,
    birth_tick: u64,
    death_tick: u64,
    counts: CareerCounters,
) -> ScorecardV1 {
    let sample = dead_sample(
        cell_id,
        genome_seed,
        lineage_id,
        birth_tick,
        death_tick,
        counts,
    );
    scorecard_from_sample(sample, now_tick, rank, 0, 1, 0)
}

pub fn alive_row(
    now_tick: u64,
    rank: u32,
    cell_id: u64,
    genome_seed: u8,
    lineage_id: u64,
    birth_tick: u64,
    counts: CareerCounters,
) -> ScorecardV1 {
    let sample = alive_sample(
        cell_id,
        genome_seed,
        lineage_id,
        birth_tick,
        now_tick,
        counts,
    );
    scorecard_from_sample(sample, now_tick, rank, 1, 0, 0)
}

pub fn partial_alive_row(
    now_tick: u64,
    rank: u32,
    cell_id: u64,
    genome_seed: u8,
    lineage_id: u64,
    birth_tick: u64,
    observed_from: u64,
    counts: CareerCounters,
) -> ScorecardV1 {
    let sample = partial_sample(
        cell_id,
        genome_seed,
        lineage_id,
        birth_tick,
        observed_from,
        now_tick,
        None,
        counts,
    );
    scorecard_from_sample(sample, now_tick, rank, 1, 0, 1)
}

pub fn partial_dead_row(
    now_tick: u64,
    rank: u32,
    cell_id: u64,
    genome_seed: u8,
    lineage_id: u64,
    birth_tick: u64,
    observed_from: u64,
    death_tick: u64,
    counts: CareerCounters,
) -> ScorecardV1 {
    let sample = partial_sample(
        cell_id,
        genome_seed,
        lineage_id,
        birth_tick,
        observed_from,
        death_tick,
        Some((death_tick, 4)),
        counts,
    );
    scorecard_from_sample(sample, now_tick, rank, 0, 1, 1)
}

pub fn grouped_dead_row(
    now_tick: u64,
    rank: u32,
    cell_id: u64,
    genome_seed: u8,
    lineage_id: u64,
    birth_tick: u64,
    death_tick: u64,
    counts: CareerCounters,
    dead: u32,
) -> ScorecardV1 {
    let sample = dead_sample(
        cell_id,
        genome_seed,
        lineage_id,
        birth_tick,
        death_tick,
        counts,
    );
    scorecard_from_sample(sample, now_tick, rank, 0, dead, 0)
}

pub fn grouped_alive_row(
    now_tick: u64,
    rank: u32,
    cell_id: u64,
    genome_seed: u8,
    lineage_id: u64,
    birth_tick: u64,
    counts: CareerCounters,
    living: u32,
) -> ScorecardV1 {
    let sample = alive_sample(
        cell_id,
        genome_seed,
        lineage_id,
        birth_tick,
        now_tick,
        counts,
    );
    scorecard_from_sample(sample, now_tick, rank, living, 0, 0)
}

/// Build a valid page; previews are generated for unique row genomes in
/// canonical sorted order and every row receives its preview index.
pub fn page_from_rows(
    snapshot: &SnapshotRefV1,
    mut rows: Vec<ScorecardV1>,
    total: u32,
    next_cursor: Option<Vec<u8>>,
    evicted: u64,
) -> LeaderboardPageV1 {
    let mut genomes: Vec<GenomeRefV1> = rows.iter().map(|row| row.sample.genome.clone()).collect();
    genomes.sort();
    genomes.dedup();
    let previews: Vec<(GenomeRefV1, VisualPhenotypeV1)> = genomes
        .iter()
        .map(|genome| (genome.clone(), default_visual_for_genome(genome)))
        .collect();
    for row in &mut rows {
        row.preview = genomes
            .iter()
            .position(|genome| genome == &row.sample.genome)
            .map(|index| index as u16);
    }
    LeaderboardPageV1 {
        snapshot: snapshot.clone(),
        base_hz: BASE_HZ,
        total,
        evicted,
        next_cursor,
        rows,
        previews,
    }
}

pub fn page_with_visuals(
    snapshot: &SnapshotRefV1,
    mut rows: Vec<ScorecardV1>,
    visuals: &[(GenomeRefV1, VisualPhenotypeV1)],
    total: u32,
    next_cursor: Option<Vec<u8>>,
    evicted: u64,
) -> LeaderboardPageV1 {
    let mut previews = visuals.to_vec();
    previews.sort_by(|left, right| left.0.cmp(&right.0));
    for row in &mut rows {
        row.preview = previews
            .iter()
            .position(|(genome, _)| genome == &row.sample.genome)
            .map(|index| index as u16);
    }
    LeaderboardPageV1 {
        snapshot: snapshot.clone(),
        base_hz: BASE_HZ,
        total,
        evicted,
        next_cursor,
        rows,
        previews,
    }
}

pub fn empty_page(snapshot: &SnapshotRefV1) -> LeaderboardPageV1 {
    page_from_rows(snapshot, Vec::new(), 0, None, 0)
}

/// Build the next page for an outgoing request, using a canonically valid
/// cursor produced by the protocol query itself.
pub fn page_for_request(
    request: &LeaderboardRequest,
    total: u32,
    evicted: u64,
    mut row_for_rank: impl FnMut(u32) -> ScorecardV1,
) -> LeaderboardPageV1 {
    let offset = request.query.offset().unwrap_or(0) as u32;
    let limit = request.query.page.limit;
    let count = limit.min(total.saturating_sub(offset));
    let rows = (0..count)
        .map(|index| row_for_rank(offset + index + 1))
        .collect();
    let next_cursor = if offset + count < total {
        request
            .query
            .cursor(offset + count)
            .expect("protocol cursor")
            .into()
    } else {
        None
    };
    page_from_rows(&request.snapshot, rows, total, next_cursor, evicted)
}

/// Simple sorted page for a request: `ranks` are consecutive and `row_for_rank`
/// decides alive/dead/group shape.
pub fn page_with_group(
    request: &LeaderboardRequest,
    total: u32,
    mut row_for_rank: impl FnMut(u32) -> ScorecardV1,
) -> LeaderboardPageV1 {
    let offset = request.query.offset().unwrap_or(0) as u32;
    let limit = request.query.page.limit;
    let count = limit.min(total.saturating_sub(offset));
    let rows = (0..count)
        .map(|index| row_for_rank(offset + index + 1))
        .collect();
    let next_cursor = if offset + count < total {
        request
            .query
            .cursor(offset + count)
            .expect("protocol cursor")
            .into()
    } else {
        None
    };
    page_from_rows(&request.snapshot, rows, total, next_cursor, 0)
}

/// One standard dead/alive mix page (3 rows: 2 dead, 1 alive) valid for the
/// supplied snapshot tick.
pub fn sample_page(snapshot: &SnapshotRefV1) -> LeaderboardPageV1 {
    let now = snapshot.tick;
    let counts = rich_counters();
    let rows = vec![
        dead_row(now, 1, 10, 1, 7, 0, now, counts.clone()),
        dead_row(now, 2, 11, 2, 8, 0, now, counts.clone()),
        alive_row(now, 3, 12, 3, 7, 0, counts),
    ];
    page_from_rows(snapshot, rows, 3, None, 0)
}

/// Page with an explicit PHN1 wavy cyan visual for the podium winner, a
/// polygon visual for rank 2 and no preview for rank 3 (default portrait).
pub fn phn1_page(snapshot: &SnapshotRefV1) -> LeaderboardPageV1 {
    let now = snapshot.tick;
    let counts = rich_counters();
    let rows = vec![
        dead_row(now, 1, 10, 11, 7, 0, now, counts.clone()),
        dead_row(now, 2, 11, 12, 8, 0, now, counts.clone()),
        alive_row(now, 3, 12, 13, 7, 0, counts),
    ];
    let polygon = VisualPhenotypeV1 {
        schema_version: 1,
        palette_version: 1,
        rgb8: [230, 160, 90],
        wall_thickness_q16: 40_000,
        wall_waviness_q16: 12_000,
        shape_class: 4,
        shape_param_q16: 20_000,
        phenotype_digest: [0xCD; 32],
    };
    let visuals = vec![(genome(11), wavy_cyan_visual()), (genome(12), polygon)];
    page_with_visuals(snapshot, rows, &visuals, 3, None, 0)
}

/// Five-row page: PHN1 top-3 visuals plus rank 4/5 rows for the main table.
pub fn podium_table_page(snapshot: &SnapshotRefV1) -> LeaderboardPageV1 {
    let now = snapshot.tick;
    let counts = rich_counters();
    let rows = vec![
        dead_row(now, 1, 10, 11, 7, 0, now, counts.clone()),
        dead_row(now, 2, 11, 12, 8, 0, now, counts.clone()),
        alive_row(now, 3, 12, 13, 7, 0, counts.clone()),
        dead_row(now, 4, 14, 14, 9, 0, now, counts.clone()),
        dead_row(now, 5, 15, 15, 10, 0, now, counts),
    ];
    let polygon = VisualPhenotypeV1 {
        schema_version: 1,
        palette_version: 1,
        rgb8: [230, 160, 90],
        wall_thickness_q16: 40_000,
        wall_waviness_q16: 12_000,
        shape_class: 4,
        shape_param_q16: 20_000,
        phenotype_digest: [0xCD; 32],
    };
    let visuals = vec![(genome(11), wavy_cyan_visual()), (genome(12), polygon)];
    page_with_visuals(snapshot, rows, &visuals, 5, None, 0)
}

/// Four-row page with dead, censored (alive), partial and another dead row.
pub fn mixed_comparison_page(snapshot: &SnapshotRefV1) -> LeaderboardPageV1 {
    let now = snapshot.tick;
    let counts = rich_counters();
    page_from_rows(
        snapshot,
        vec![
            dead_row(now, 1, 10, 1, 7, 0, now, counts.clone()),
            alive_row(now, 2, 11, 2, 8, 0, counts.clone()),
            partial_alive_row(
                now,
                3,
                12,
                3,
                7,
                0,
                now.saturating_sub(now / 2).max(1),
                counts.clone(),
            ),
            dead_row(now, 4, 13, 4, 9, 0, now, counts),
        ],
        4,
        None,
        0,
    )
}

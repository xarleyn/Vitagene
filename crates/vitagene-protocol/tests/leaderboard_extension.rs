//! VIT-140 additive v2.2 leaderboard/scorecard protocol extension:
//! registry, roundtrip, validation, cursor, limits and malformed input tests.

use vitagene_protocol::career::{CareerCounters, CellCareerSummary};
use vitagene_protocol::sim::{
    GenomeRefV1, PageRequestV1, SIM_MAX_PAGE_LIMIT, SimStatus, SnapshotRefV1,
};
use vitagene_protocol::sim_v2_queries::*;
use vitagene_protocol::{BranchId, Digest, ProtocolError, WorldId};

fn digest(byte: u8) -> Digest {
    Digest::from_bytes([byte; 32])
}

fn snapshot(tick: u64) -> SnapshotRefV1 {
    SnapshotRefV1 {
        world_epoch: 2,
        branch_id: BranchId::from_bytes([0x22; 16]),
        tick,
        revision: 7,
        snapshot_token: Some(vec![0xca, 0xfe, 0x01]),
    }
}

fn genome_ref(byte: u8) -> GenomeRefV1 {
    GenomeRefV1::new(1, digest(byte))
}

fn visual(byte: u8) -> VisualPhenotypeV1 {
    VisualPhenotypeV1 {
        schema_version: VISUAL_PHENOTYPE_SCHEMA_VERSION,
        palette_version: VISUAL_PHENOTYPE_PALETTE_VERSION,
        rgb8: [byte, byte / 2, byte / 3],
        wall_thickness_q16: 32_768,
        wall_waviness_q16: 16_384,
        shape_class: 2,
        shape_param_q16: 21_845,
        phenotype_digest: [byte; 32],
    }
}

fn sample(
    cell_id: u64,
    genome: GenomeRefV1,
    lineage_id: u64,
    birth_tick: u64,
    observed_from: u64,
    age_ticks: u64,
    death: Option<(u64, u8)>,
) -> CellCareerSummary {
    CellCareerSummary {
        cell_id,
        genome,
        lineage_id,
        parent: None,
        birth_depth: 1,
        birth_tick,
        observed_from,
        age_ticks,
        death,
        counts: CareerCounters {
            offspring: 2,
            actions: 10,
            mutations: 1,
            ..CareerCounters::default()
        },
    }
}

fn metrics() -> FitnessMetricsV1 {
    FitnessMetricsV1 {
        lifespan_ticks: Some(30),
        seconds_q16: Some(1_966_080),
        efficiency_q16: Some(65_536),
        matter_efficiency_q16: Some(32_768),
        energy_per_child_raw: Some(1_000),
        matter_per_child_raw: Some(500),
        energy_rate_q16: Some(12_345),
        matter_rate_q16: Some(6_789),
        reproduction_q16: Some(43_210),
        foraging_q16: Some(54_321),
        defense_q16: Some(10_000),
        innovation_q16: Some(20_000),
        absorption_success_q16: Some(30_000),
        attack_success_q16: Some(40_000),
        repair_success_q16: Some(50_000),
        transfer_success_q16: Some(60_000),
    }
}

fn scorecard_row(rank: u32, sample: CellCareerSummary, preview: Option<u16>) -> ScorecardV1 {
    ScorecardV1 {
        sample,
        living: 0,
        dead: 1,
        partial: 0,
        total_ticks: 30,
        max_age: 30,
        median_age: 30,
        max_depth: 1,
        totals: CareerCounters {
            offspring: 2,
            actions: 10,
            mutations: 1,
            ..CareerCounters::default()
        },
        metrics: metrics(),
        rank,
        pareto: Some(true),
        preview,
    }
}

fn page_with_row() -> LeaderboardPageV1 {
    let g = genome_ref(0x11);
    LeaderboardPageV1 {
        snapshot: snapshot(100),
        base_hz: 60,
        total: 1,
        evicted: 5,
        next_cursor: None,
        rows: vec![scorecard_row(
            1,
            sample(7, g.clone(), 1, 10, 10, 30, Some((40, 1))),
            Some(0),
        )],
        previews: vec![(g, visual(0x11))],
    }
}

fn request(snapshot: SnapshotRefV1, payload: SimV2QueryPayloadV1) -> SimV2QueryRequest {
    let minor = payload.query_id().protocol_minor();
    SimV2QueryRequest {
        protocol_major: SIM_V2_QUERY_PROTOCOL_MAJOR,
        protocol_minor: minor,
        request_id: 0x1234,
        session_id: 0x5678,
        world_id: WorldId::from_bytes([0x33; 16]),
        branch_id: snapshot.branch_id,
        world_epoch: snapshot.world_epoch,
        revision: snapshot.revision,
        payload,
    }
}

#[test]
fn leaderboard_registry_ids_versions_and_defaults() {
    assert_eq!(LEADERBOARD_MINOR, 2);
    assert_eq!(MAX_LEADERBOARD_PAGE, 256);
    assert_eq!(MAX_LEADERBOARD_SCAN, 131_072);
    assert_eq!(SIM_V2_QUERY_ID_IMPLEMENTED_END, 0x400E);
    assert_eq!(SIM_V2_QUERY_RESULT_ID_IMPLEMENTED_END, 0x500E);

    assert_eq!(
        SimV2QueryId::from_u16(0x400B).unwrap(),
        SimV2QueryId::GetCellScorecard
    );
    assert_eq!(
        SimV2QueryId::from_u16(0x400C).unwrap(),
        SimV2QueryId::GetGenomeLeaderboard
    );
    assert_eq!(
        SimV2QueryId::from_u16(0x400D).unwrap(),
        SimV2QueryId::GetGenomeScorecard
    );
    assert_eq!(
        SimV2QueryResultType::from_u16(0x500B).unwrap(),
        SimV2QueryResultType::CellScorecard
    );
    assert_eq!(
        SimV2QueryResultType::from_u16(0x500C).unwrap(),
        SimV2QueryResultType::GenomeLeaderboard
    );
    assert_eq!(
        SimV2QueryResultType::from_u16(0x500D).unwrap(),
        SimV2QueryResultType::GenomeScorecard
    );
    for (query, result) in [
        (
            SimV2QueryId::GetCellScorecard,
            SimV2QueryResultType::CellScorecard,
        ),
        (
            SimV2QueryId::GetGenomeLeaderboard,
            SimV2QueryResultType::GenomeLeaderboard,
        ),
        (
            SimV2QueryId::GetGenomeScorecard,
            SimV2QueryResultType::GenomeScorecard,
        ),
    ] {
        assert_eq!(query.expected_result_type(), result);
        assert_eq!(result.query_id(), query);
        assert_eq!(query.protocol_minor(), 2);
    }
    assert_eq!(SimV2QueryId::GetPhenotype.protocol_minor(), 1);
    assert_eq!(SimV2QueryId::GetPhenotypeTable.protocol_minor(), 1);
    assert!(SimV2QueryId::from_u16(0x400F).is_err());
    assert!(SimV2QueryResultType::from_u16(0x500F).is_err());

    let defaults = LeaderboardQueryV1::new(snapshot(100));
    assert_eq!(defaults.group, RankingGroup::Cells);
    assert_eq!(defaults.life, LifeFilter::All);
    assert_eq!(defaults.cell_id, None);
    assert_eq!(defaults.genome, None);
    assert_eq!(defaults.lineage, None);
    assert_eq!(defaults.from_tick, 0);
    assert_eq!(defaults.to_tick, None);
    assert_eq!(defaults.min_age, 0);
    assert_eq!(defaults.min_observations, 1);
    assert_eq!(defaults.sort, RankingMetric::Age);
    assert!(defaults.descending);
    assert_eq!(defaults.pareto_x, RankingMetric::Efficiency);
    assert_eq!(defaults.pareto_y, RankingMetric::Reproduction);
    assert_eq!(defaults.page, PageRequestV1::default());
    assert_eq!(RankingMetric::ALL.len(), 13);
    assert_eq!(RankingGroup::ALL.len(), 3);
    assert_eq!(LifeFilter::ALL.len(), 3);
}

#[test]
fn leaderboard_queries_roundtrip_with_protocol_minor_two() {
    let snapshot = snapshot(100);
    let mut query = LeaderboardQueryV1::new(snapshot.clone());
    query.group = RankingGroup::Genomes;
    query.life = LifeFilter::Dead;
    query.cell_id = Some(12);
    query.genome = Some(genome_ref(0x44));
    query.lineage = Some(9);
    query.from_tick = 5;
    query.to_tick = Some(90);
    query.min_age = 4;
    query.min_observations = 2;
    query.sort = RankingMetric::Foraging;
    query.descending = false;
    query.pareto_x = RankingMetric::MatterRate;
    query.pareto_y = RankingMetric::Age;
    query.page = PageRequestV1 {
        limit: 64,
        cursor: None,
    };
    query.page.cursor = Some(query.cursor(3).unwrap());
    let payload = SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(query.clone()));
    let req = request(snapshot.clone(), payload.clone());
    assert_eq!(req.message_type(), 0x400C);
    let bytes = req.encode().unwrap();
    let decoded = SimV2QueryRequest::decode(&bytes).unwrap();
    assert_eq!(decoded, req);
    decoded.validate().unwrap();
    let message = SimV2QueryMessage::Request(Box::new(req.clone()));
    let framed = message.encode().unwrap();
    assert_eq!(SimV2QueryMessage::decode(&framed).unwrap(), message);

    // Scorecard variants encode/decode with their own required filters.
    let mut cell = LeaderboardQueryV1::new(snapshot.clone());
    cell.cell_id = Some(7);
    let cell_payload = SimV2QueryPayloadV1::GetCellScorecard(Box::new(cell));
    let cell_req = request(snapshot.clone(), cell_payload);
    assert_eq!(cell_req.message_type(), 0x400B);
    assert_eq!(
        SimV2QueryRequest::decode(&cell_req.encode().unwrap()).unwrap(),
        cell_req
    );

    let mut genome = LeaderboardQueryV1::new(snapshot.clone());
    genome.group = RankingGroup::Genomes;
    genome.genome = Some(genome_ref(0x55));
    let genome_payload = SimV2QueryPayloadV1::GetGenomeScorecard(Box::new(genome));
    let genome_req = request(snapshot.clone(), genome_payload);
    assert_eq!(genome_req.message_type(), 0x400D);
    assert_eq!(
        SimV2QueryRequest::decode(&genome_req.encode().unwrap()).unwrap(),
        genome_req
    );

    let mut lineage = LeaderboardQueryV1::new(snapshot.clone());
    lineage.group = RankingGroup::Lineages;
    lineage.lineage = Some(42);
    let lineage_payload = SimV2QueryPayloadV1::GetGenomeScorecard(Box::new(lineage));
    let lineage_req = request(snapshot, lineage_payload);
    assert_eq!(
        SimV2QueryRequest::decode(&lineage_req.encode().unwrap()).unwrap(),
        lineage_req
    );

    // Protocol minor must match the query's version; v2.1 remains unchanged.
    let mut wrong_minor = req.clone();
    wrong_minor.protocol_minor = SIM_V2_QUERY_PROTOCOL_MINOR;
    assert!(matches!(
        wrong_minor.validate(),
        Err(ProtocolError::UnsupportedProtocolVersion { major: 2, minor: 1 })
    ));
    let mut bytes = req.encode().unwrap();
    bytes[2..4].copy_from_slice(&3u16.to_le_bytes());
    assert!(matches!(
        SimV2QueryRequest::decode(&bytes),
        Err(ProtocolError::UnsupportedProtocolVersion { major: 2, minor: 3 })
    ));
    bytes[2..4].copy_from_slice(&1u16.to_le_bytes());
    assert!(matches!(
        SimV2QueryRequest::decode(&bytes),
        Err(ProtocolError::UnsupportedProtocolVersion { major: 2, minor: 1 })
    ));
}

#[test]
fn leaderboard_query_validation_filters_limits_and_cursors() {
    let snapshot = snapshot(100);
    let mut cell = LeaderboardQueryV1::new(snapshot.clone());

    // GetCellScorecard requires group Cells and a cell_id.
    assert!(cell.validate(SimV2QueryId::GetCellScorecard).is_err());
    cell.group = RankingGroup::Genomes;
    cell.cell_id = Some(7);
    assert!(cell.validate(SimV2QueryId::GetCellScorecard).is_err());
    cell.group = RankingGroup::Cells;
    assert!(cell.validate(SimV2QueryId::GetCellScorecard).is_ok());
    cell.page.cursor = Some(vec![0; 36]);
    assert!(cell.validate(SimV2QueryId::GetCellScorecard).is_err());
    cell.page.cursor = None;

    // GetGenomeScorecard requires the matching filter for Genomes/Lineages.
    let mut genome = LeaderboardQueryV1::new(snapshot.clone());
    assert!(genome.validate(SimV2QueryId::GetGenomeScorecard).is_err());
    genome.group = RankingGroup::Genomes;
    assert!(genome.validate(SimV2QueryId::GetGenomeScorecard).is_err());
    genome.genome = Some(genome_ref(0x10));
    assert!(genome.validate(SimV2QueryId::GetGenomeScorecard).is_ok());
    genome.group = RankingGroup::Lineages;
    assert!(genome.validate(SimV2QueryId::GetGenomeScorecard).is_err());
    genome.lineage = Some(3);
    assert!(genome.validate(SimV2QueryId::GetGenomeScorecard).is_ok());
    genome.page.cursor = Some(vec![0; 36]);
    assert!(genome.validate(SimV2QueryId::GetGenomeScorecard).is_err());

    // Leaderboard filters allow all groups and optional specific filters.
    let mut leaderboard = LeaderboardQueryV1::new(snapshot.clone());
    leaderboard.page.cursor = Some(leaderboard.cursor(5).unwrap());
    assert!(
        leaderboard
            .validate(SimV2QueryId::GetGenomeLeaderboard)
            .is_ok()
    );
    assert_eq!(leaderboard.offset().unwrap(), 5);
    let encoded = request(
        snapshot.clone(),
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(leaderboard.clone())),
    )
    .encode()
    .unwrap();
    assert_eq!(
        SimV2QueryRequest::decode(&encoded).unwrap().payload,
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(leaderboard.clone()))
    );

    // Cursor is bound to the exact query and rejects tamper/wrong offset.
    let mut tampered = leaderboard.page.cursor.clone().unwrap();
    tampered[35] ^= 0x80;
    leaderboard.page.cursor = Some(tampered);
    assert!(
        leaderboard
            .validate(SimV2QueryId::GetGenomeLeaderboard)
            .is_err()
    );
    let mut other = LeaderboardQueryV1::new(snapshot.clone());
    other.min_age = 1;
    let token = other.cursor(5).unwrap();
    other.min_age = 2;
    other.page.cursor = Some(token);
    assert!(other.validate(SimV2QueryId::GetGenomeLeaderboard).is_err());
    let mut too_far = LeaderboardQueryV1::new(snapshot.clone());
    too_far.page.cursor = Some(too_far.cursor(MAX_LEADERBOARD_SCAN as u32 + 1).unwrap());
    assert!(
        too_far
            .validate(SimV2QueryId::GetGenomeLeaderboard)
            .is_err()
    );
    let mut zero = LeaderboardQueryV1::new(snapshot.clone());
    zero.page.cursor = Some(zero.cursor(0).unwrap());
    assert!(zero.validate(SimV2QueryId::GetGenomeLeaderboard).is_err());
    let mut short = LeaderboardQueryV1::new(snapshot.clone());
    short.page.cursor = Some(vec![0; 35]);
    assert!(short.validate(SimV2QueryId::GetGenomeLeaderboard).is_err());

    // Time window, min_observations and page limit validation.
    let mut bad = LeaderboardQueryV1::new(snapshot.clone());
    bad.from_tick = 101;
    assert!(bad.validate(SimV2QueryId::GetGenomeLeaderboard).is_err());
    let mut bad = LeaderboardQueryV1::new(snapshot.clone());
    bad.to_tick = Some(101);
    assert!(bad.validate(SimV2QueryId::GetGenomeLeaderboard).is_err());
    let mut bad = LeaderboardQueryV1::new(snapshot.clone());
    bad.to_tick = Some(50);
    bad.from_tick = 51;
    assert!(bad.validate(SimV2QueryId::GetGenomeLeaderboard).is_err());
    let mut bad = LeaderboardQueryV1::new(snapshot.clone());
    bad.min_observations = 0;
    assert!(bad.validate(SimV2QueryId::GetGenomeLeaderboard).is_err());
    let mut bad = LeaderboardQueryV1::new(snapshot.clone());
    bad.page.limit = MAX_LEADERBOARD_PAGE as u32 + 1;
    assert!(matches!(
        bad.validate(SimV2QueryId::GetGenomeLeaderboard),
        Err(ProtocolError::LengthLimitExceeded { .. })
    ));
    let mut bad = LeaderboardQueryV1::new(snapshot.clone());
    bad.page.limit = 0;
    assert!(bad.validate(SimV2QueryId::GetGenomeLeaderboard).is_err());
    let mut ok = LeaderboardQueryV1::new(snapshot);
    ok.page.limit = MAX_LEADERBOARD_PAGE as u32;
    assert!(ok.validate(SimV2QueryId::GetGenomeLeaderboard).is_ok());
    ok.page.limit = SIM_MAX_PAGE_LIMIT + 1;
    assert!(ok.validate(SimV2QueryId::GetGenomeLeaderboard).is_err());
}

#[test]
fn leaderboard_query_decoder_rejects_enum_bool_and_trailing_corruption() {
    let snapshot = snapshot(100);
    let query = LeaderboardQueryV1::new(snapshot.clone());
    let payload = SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(query));
    let req = request(snapshot, payload);
    let bytes = req.encode().unwrap();
    // Fixed layout: 86-byte request envelope + 48-byte snapshot + 35-byte query.
    assert_eq!(bytes.len(), 169);
    assert!(
        SimV2QueryRequest::decode(&bytes)
            .unwrap()
            .validate()
            .is_ok()
    );

    for offset in [134usize, 135, 160, 162, 163] {
        let mut bad = bytes.clone();
        bad[offset] = 0xFF;
        assert!(
            SimV2QueryRequest::decode(&bad).is_err(),
            "offset {offset} must reject invalid enum tag"
        );
    }
    let mut bad_bool = bytes.clone();
    bad_bool[161] = 2;
    assert!(SimV2QueryRequest::decode(&bad_bool).is_err());
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(matches!(
        SimV2QueryRequest::decode(&trailing),
        Err(ProtocolError::TrailingBytes(_))
    ));
    assert!(matches!(
        SimV2QueryRequest::decode(&bytes[..bytes.len() - 1]),
        Err(ProtocolError::UnexpectedEof { .. })
    ));
    let mut bad_limit = bytes.clone();
    bad_limit[164..168].copy_from_slice(&(MAX_LEADERBOARD_PAGE as u32 + 1).to_le_bytes());
    assert!(SimV2QueryRequest::decode(&bad_limit).is_err());
    let mut bad_page_bool = bytes;
    bad_page_bool[168] = 2;
    assert!(SimV2QueryRequest::decode(&bad_page_bool).is_err());
}

#[test]
fn leaderboard_page_and_scorecards_roundtrip_and_validate() {
    let page = page_with_row();
    page.validate().unwrap();
    let result = SimV2QueryResultV1::CellScorecard(Box::new(page.clone()));
    result.validate().unwrap();
    let bytes = result.encode().unwrap();
    assert_eq!(SimV2QueryResultV1::decode(&bytes).unwrap(), result);
    let reply = SimV2QueryReply {
        request_id: 1,
        message_type: SimV2QueryId::GetCellScorecard.as_u16(),
        world_epoch: 2,
        branch_id: snapshot(100).branch_id,
        revision: 7,
        status: SimStatus::Completed,
        accepted_at_tick: Some(100),
        applied_at_tick: Some(100),
        effective_from_tick: Some(100),
        body: SimV2QueryReplyBodyV1::Result(result.clone()),
    };
    let encoded_reply = reply.encode().unwrap();
    assert_eq!(SimV2QueryReply::decode(&encoded_reply).unwrap(), reply);
    let framed = SimV2QueryMessage::Reply(Box::new(reply.clone()));
    assert_eq!(
        SimV2QueryMessage::decode(&framed.encode().unwrap()).unwrap(),
        framed
    );
    assert!(
        SimV2QueryResultV1::GenomeScorecard(Box::new(page))
            .validate()
            .is_ok()
    );

    // FitnessMetrics fields and Scorecard key semantics.
    let names: Vec<&str> = metrics().fields().map(|(name, _)| name).collect();
    assert_eq!(names.len(), 16);
    assert_eq!(names[0], "lifespan_ticks");
    assert_eq!(names[15], "transfer_success_q16");
    let row = &scorecard_row(
        1,
        sample(7, genome_ref(0x11), 1, 10, 10, 30, Some((40, 1))),
        None,
    );
    assert_eq!(row.key(RankingMetric::Longevity), Some(30));
    assert_eq!(row.key(RankingMetric::Efficiency), Some(65_536));
    assert_eq!(row.key(RankingMetric::Reproduction), Some(43_210));
    assert_eq!(row.key(RankingMetric::Foraging), Some(54_321));
    assert_eq!(row.key(RankingMetric::Defense), Some(10_000));
    assert_eq!(row.key(RankingMetric::Innovation), Some(20_000));
    assert_eq!(row.key(RankingMetric::EnergyRate), Some(12_345));
    assert_eq!(row.key(RankingMetric::MatterRate), Some(6_789));
    assert_eq!(row.key(RankingMetric::MatterEfficiency), Some(32_768));
    assert_eq!(row.key(RankingMetric::Age), Some(30));
    assert_eq!(row.key(RankingMetric::Offspring), Some(2));
    assert_eq!(row.key(RankingMetric::Actions), Some(10));
    assert_eq!(row.key(RankingMetric::Mutations), Some(1));
    let mut partial = row.clone();
    partial.partial = 1;
    assert_eq!(partial.key(RankingMetric::Offspring), None);
    assert_eq!(partial.key(RankingMetric::Actions), None);
    assert_eq!(partial.key(RankingMetric::Mutations), None);
    assert_eq!(partial.key(RankingMetric::Efficiency), Some(65_536));

    // Total=2 with two ranked rows and sorted unique previews.
    let g1 = genome_ref(0x11);
    let g2 = genome_ref(0x22);
    let two = LeaderboardPageV1 {
        snapshot: snapshot(100),
        base_hz: 60,
        total: 2,
        evicted: 0,
        next_cursor: None,
        rows: vec![
            scorecard_row(
                1,
                sample(7, g1.clone(), 1, 10, 10, 30, Some((40, 1))),
                Some(0),
            ),
            scorecard_row(
                2,
                sample(8, g2.clone(), 2, 12, 12, 20, Some((35, 2))),
                Some(1),
            ),
        ],
        previews: vec![(g1.clone(), visual(0x11)), (g2.clone(), visual(0x22))],
    };
    two.validate().unwrap();
    let leaderboard_result = SimV2QueryResultV1::GenomeLeaderboard(Box::new(two.clone()));
    let encoded = leaderboard_result.encode().unwrap();
    assert_eq!(
        SimV2QueryResultV1::decode(&encoded).unwrap(),
        leaderboard_result
    );

    // Partial page with cursor matching query offset and total > rows.
    let mut query = LeaderboardQueryV1::new(snapshot(100));
    query.page.limit = 2;
    let cursor = query.cursor(2).unwrap();
    assert_eq!(cursor.len(), 36);
    query.page.cursor = Some(cursor.clone());
    let mut truncated = two;
    truncated.total = 3;
    truncated.next_cursor = Some(cursor);
    truncated.validate().unwrap();
}

#[test]
fn leaderboard_page_validation_rejects_inconsistent_rows_and_previews() {
    let base = page_with_row();
    let assert_invalid = |page: LeaderboardPageV1| {
        assert!(page.validate().is_err(), "expected invalid page: {page:?}");
    };

    let mut bad = base.clone();
    bad.rows.clear();
    assert_invalid(bad);
    let mut bad = base.clone();
    bad.total = 0;
    assert_invalid(bad);
    let mut bad = base.clone();
    bad.total = (MAX_LEADERBOARD_SCAN as u32).saturating_add(1);
    assert_invalid(bad);
    let mut bad = base.clone();
    bad.base_hz = 0;
    assert_invalid(bad);
    let mut bad = base.clone();
    bad.next_cursor = Some(vec![0; 35]);
    assert_invalid(bad);
    let mut bad = base.clone();
    bad.next_cursor = Some(vec![0; 36]);
    assert_invalid(bad); // last rank == total but truncated
    let mut bad = base.clone();
    bad.rows[0].rank = 0;
    assert_invalid(bad);
    let mut bad = base.clone();
    bad.rows[0].rank = 2;
    assert_invalid(bad);
    let mut bad = base.clone();
    bad.rows[0].living = 1;
    bad.rows[0].dead = 1;
    bad.rows[0].partial = 3;
    assert_invalid(bad);
    let mut bad = base.clone();
    bad.rows[0].living = 1;
    bad.rows[0].dead = 0;
    bad.rows[0].metrics.lifespan_ticks = Some(1);
    assert_invalid(bad);
    let mut bad = base.clone();
    bad.rows[0].median_age = 31;
    assert_invalid(bad);
    let mut bad = base.clone();
    bad.rows[0].total_ticks = 29;
    assert_invalid(bad);
    let mut bad = base.clone();
    bad.rows[0].living = 0;
    bad.rows[0].dead = 0;
    assert_invalid(bad);
    let mut bad = base.clone();
    bad.rows[0].preview = Some(1);
    assert_invalid(bad);
    let mut bad = base.clone();
    bad.previews[0].0 = genome_ref(0x99);
    assert_invalid(bad);
    let mut bad = base.clone();
    bad.previews.push((genome_ref(0x11), visual(0x11)));
    assert_invalid(bad);
    let mut bad = base.clone();
    bad.previews[0].1.schema_version = 2;
    assert_invalid(bad);
    let mut bad = base.clone();
    bad.rows[0].sample.death = Some((101, 1));
    assert_invalid(bad);

    // Non-consecutive ranks and rows exceeding page limits.
    let g2 = genome_ref(0x22);
    let mut bad = base.clone();
    bad.total = 3;
    bad.rows.push(scorecard_row(
        3,
        sample(8, g2, 2, 10, 10, 30, Some((40, 1))),
        None,
    ));
    assert_invalid(bad);
    let mut bad = base.clone();
    bad.rows = (0..=MAX_LEADERBOARD_PAGE)
        .map(|i| {
            scorecard_row(
                i as u32 + 1,
                sample(i as u64 + 1, genome_ref(0x11), 1, 10, 10, 30, Some((40, 1))),
                None,
            )
        })
        .collect();
    bad.total = bad.rows.len() as u32;
    bad.previews.clear();
    assert_invalid(bad);

    // Scorecard results require total == 1.
    let mut bad_score = base.clone();
    bad_score.total = 2;
    let result = SimV2QueryResultV1::CellScorecard(Box::new(bad_score));
    assert!(matches!(
        result.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    // Result type must match query id in reply validation.
    let reply = SimV2QueryReply {
        request_id: 1,
        message_type: SimV2QueryId::GetGenomeLeaderboard.as_u16(),
        world_epoch: 2,
        branch_id: snapshot(100).branch_id,
        revision: 7,
        status: SimStatus::Completed,
        accepted_at_tick: Some(100),
        applied_at_tick: Some(100),
        effective_from_tick: Some(100),
        body: SimV2QueryReplyBodyV1::Result(SimV2QueryResultV1::CellScorecard(Box::new(base))),
    };
    assert!(reply.validate().is_err());
}

//! Canonical leaderboard snapshot archive DTO tests (VIT-143).

use vitagene_protocol::career::{CareerCounters, CellCareerSummary};
use vitagene_protocol::leaderboard_archive::{
    LeaderboardCareerRefV1, LeaderboardSnapshotQueryV1, LeaderboardSnapshotRowV1,
    LeaderboardSnapshotV1, LeaderboardVersionsV1,
};
use vitagene_protocol::sim::{GenomeRefV1, SnapshotRefV1};
use vitagene_protocol::sim_v2_queries::{FitnessMetricsV1, ScorecardV1};
use vitagene_protocol::{BranchId, Digest, ProtocolError, WorldId};

fn sample_summary() -> LeaderboardSnapshotV1 {
    let world_id = WorldId::from_bytes(*b"vitagene-test-w1");
    let branch_id = BranchId::from_bytes(*b"vitagene-test-b1");
    let genome = GenomeRefV1::new(1, Digest::from_bytes([0x22; 32]));
    let counts = CareerCounters {
        actions: 3,
        useful_raw: 100,
        external_raw: 200,
        ..CareerCounters::default()
    };
    let sample = CellCareerSummary {
        cell_id: 7,
        genome: genome.clone(),
        lineage_id: 0,
        parent: None,
        birth_depth: 0,
        birth_tick: 2,
        observed_from: 2,
        age_ticks: 8,
        death: None,
        counts,
    };
    let metrics = FitnessMetricsV1 {
        efficiency_q16: Some(32_768),
        reproduction_q16: Some(0),
        ..FitnessMetricsV1::default()
    };
    let scorecard = ScorecardV1 {
        sample: sample.clone(),
        living: 1,
        dead: 0,
        partial: 0,
        total_ticks: 8,
        max_age: 8,
        median_age: 8,
        max_depth: 0,
        totals: sample.counts.clone(),
        metrics,
        rank: 1,
        pareto: Some(true),
        preview: None,
    };
    let row = LeaderboardSnapshotRowV1 {
        career_ref: LeaderboardCareerRefV1::from_sample(&sample),
        scorecard,
    };
    let versions = LeaderboardVersionsV1::current(1, Digest::from_bytes([0x33; 32]), 1, 1);
    LeaderboardSnapshotV1::new(
        world_id,
        branch_id,
        10,
        Digest::from_bytes([0x44; 32]),
        SnapshotRefV1 {
            world_epoch: 0,
            branch_id,
            tick: 10,
            revision: 0,
            snapshot_token: None,
        },
        versions,
        LeaderboardSnapshotQueryV1::default_cells(),
        60,
        1,
        0,
        vec![row],
    )
    .sealed()
    .unwrap()
}

#[test]
fn canonical_json_is_deterministic_and_roundtrips() {
    let snapshot = sample_summary();
    assert_eq!(snapshot.digest.len(), 64);
    assert!(snapshot.digest.bytes().all(|b| b.is_ascii_hexdigit()));
    let first = snapshot.to_canonical_json().unwrap();
    let second = snapshot.clone().to_canonical_json().unwrap();
    assert_eq!(first, second);
    assert!(first.ends_with('\n'));

    let parsed = LeaderboardSnapshotV1::from_canonical_json(first.as_bytes()).unwrap();
    assert_eq!(parsed, snapshot);
    assert_eq!(parsed.to_canonical_json().unwrap(), first);
    assert_eq!(parsed.rows[0].career_ref.cell_id, 7);
    assert_eq!(parsed.summary.right_censored_records, 1);
    assert_eq!(parsed.summary.partial_records, 0);
}

#[test]
fn tampered_field_digest_and_noncanonical_json_are_rejected() {
    let snapshot = sample_summary();

    let mut tampered_field = snapshot.clone();
    tampered_field.state_hash = Digest::from_bytes([0x99; 32]);
    let bytes = format!(
        "{}\n",
        serde_json::to_string_pretty(&tampered_field).unwrap()
    );
    assert!(matches!(
        LeaderboardSnapshotV1::from_canonical_json(bytes.as_bytes()),
        Err(ProtocolError::DigestMismatch { .. })
    ));

    let mut tampered_digest = snapshot.clone();
    tampered_digest.digest = "00".repeat(32);
    let bytes = format!(
        "{}\n",
        serde_json::to_string_pretty(&tampered_digest).unwrap()
    );
    assert!(matches!(
        LeaderboardSnapshotV1::from_canonical_json(bytes.as_bytes()),
        Err(ProtocolError::DigestMismatch { .. })
    ));

    // Valid digest but non-canonical formatting/extra field.
    let canonical = snapshot.to_canonical_json().unwrap();
    let spaced = canonical.replacen("\"schema\":", "\"schema\" :", 1);
    assert!(matches!(
        LeaderboardSnapshotV1::from_canonical_json(spaced.as_bytes()),
        Err(ProtocolError::InvalidPayload(_))
    ));
    let extra = canonical.replacen("\"rows\": [", "\"unexpected_field\": 1,\n  \"rows\": [", 1);
    assert!(matches!(
        LeaderboardSnapshotV1::from_canonical_json(extra.as_bytes()),
        Err(ProtocolError::InvalidPayload(_))
    ));
}

#[test]
fn invalid_bindings_rows_and_versions_are_rejected() {
    let world_id = WorldId::from_bytes(*b"vitagene-test-w1");
    let branch_id = BranchId::from_bytes(*b"vitagene-test-b1");
    let versions = LeaderboardVersionsV1::current(1, Digest::from_bytes([0x33; 32]), 1, 1);

    let mut bad_versions = versions.clone();
    bad_versions.fitness_version = 0;
    let result = LeaderboardSnapshotV1::new(
        world_id,
        branch_id,
        10,
        Digest::from_bytes([0x44; 32]),
        SnapshotRefV1 {
            world_epoch: 0,
            branch_id,
            tick: 10,
            revision: 0,
            snapshot_token: None,
        },
        bad_versions,
        LeaderboardSnapshotQueryV1::default_cells(),
        60,
        0,
        0,
        Vec::new(),
    )
    .sealed();
    assert!(matches!(result, Err(ProtocolError::InvalidPayload(_))));

    let mut query = LeaderboardSnapshotQueryV1::default_cells();
    query.top_n = 257;
    let result = LeaderboardSnapshotV1::new(
        world_id,
        branch_id,
        10,
        Digest::from_bytes([0x44; 32]),
        SnapshotRefV1 {
            world_epoch: 0,
            branch_id,
            tick: 10,
            revision: 0,
            snapshot_token: None,
        },
        versions,
        query,
        60,
        0,
        0,
        Vec::new(),
    )
    .sealed();
    assert!(matches!(
        result,
        Err(ProtocolError::LengthLimitExceeded { .. })
    ));

    // Branch/tick binding mismatch is rejected by validation.
    let result = LeaderboardSnapshotV1::new(
        world_id,
        branch_id,
        10,
        Digest::from_bytes([0x44; 32]),
        SnapshotRefV1 {
            world_epoch: 0,
            branch_id,
            tick: 11,
            revision: 0,
            snapshot_token: None,
        },
        LeaderboardVersionsV1::current(1, Digest::from_bytes([0x33; 32]), 1, 1),
        LeaderboardSnapshotQueryV1::default_cells(),
        60,
        0,
        0,
        Vec::new(),
    )
    .sealed();
    assert!(matches!(result, Err(ProtocolError::InvalidPayload(_))));
}

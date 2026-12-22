//! VIT-253/VIT-252 lineage explorer protocol extension (v2.4): registry,
//! shared typed fixture validation, canonical round-trips and malformed input.

use vitagene_protocol::sim_v2_queries::*;
use vitagene_protocol::{BranchId, ProtocolError, WorldId};

fn world_id() -> WorldId {
    WorldId::from_bytes(*b"vitagene-genesis")
}

fn request(payload: SimV2QueryPayloadV1) -> SimV2QueryRequest {
    let snapshot = payload.snapshot().clone();
    SimV2QueryRequest {
        protocol_major: SIM_V2_QUERY_PROTOCOL_MAJOR,
        protocol_minor: LINEAGE_EXPLORER_MINOR,
        request_id: 77,
        session_id: 5,
        world_id: world_id(),
        branch_id: snapshot.branch_id,
        world_epoch: snapshot.world_epoch,
        revision: snapshot.revision,
        payload,
    }
}

fn assert_result_roundtrip(result: SimV2QueryResultV1) {
    result.validate().unwrap();
    let bytes = result.encode().unwrap();
    let decoded = SimV2QueryResultV1::decode(&bytes).unwrap();
    assert_eq!(decoded, result);
    assert_eq!(decoded.encode().unwrap(), bytes);
}

#[test]
fn lineage_explorer_registry_is_additive() {
    assert_eq!(LINEAGE_EXPLORER_MINOR, 4);
    assert_eq!(SimV2QueryId::GetLineageMap.as_u16(), 0x400F);
    assert_eq!(SimV2QueryId::GetLineageJournal.as_u16(), 0x4010);
    assert_eq!(SimV2QueryId::CompareGenomes.as_u16(), 0x4011);
    assert_eq!(SimV2QueryId::EvaluatePromoters.as_u16(), 0x4012);
    assert_eq!(SimV2QueryId::GetLineageRelationship.as_u16(), 0x4013);
    assert_eq!(SimV2QueryId::GetLineageHead.as_u16(), 0x4014);
    assert_eq!(SimV2QueryResultType::LineageMap.as_u16(), 0x500F);
    assert_eq!(SimV2QueryResultType::LineageJournal.as_u16(), 0x5010);
    assert_eq!(SimV2QueryResultType::GenomeComparison.as_u16(), 0x5011);
    assert_eq!(SimV2QueryResultType::PromoterEvaluation.as_u16(), 0x5012);
    assert_eq!(SimV2QueryResultType::LineageRelationship.as_u16(), 0x5013);
    assert_eq!(SimV2QueryResultType::LineageHead.as_u16(), 0x5014);
    for id in [
        SimV2QueryId::GetLineageMap,
        SimV2QueryId::GetLineageJournal,
        SimV2QueryId::CompareGenomes,
        SimV2QueryId::EvaluatePromoters,
        SimV2QueryId::GetLineageRelationship,
        SimV2QueryId::GetLineageHead,
    ] {
        assert_eq!(id.protocol_minor(), LINEAGE_EXPLORER_MINOR);
        assert_eq!(id.expected_result_type().query_id(), id);
    }
    assert_eq!(SIM_V2_QUERY_ID_IMPLEMENTED_END, 0x4014);
    assert_eq!(SIM_V2_QUERY_RESULT_ID_IMPLEMENTED_END, 0x5014);
    // Existing rounds keep their permanent IDs/minors.
    assert_eq!(SimV2QueryId::GetCellVm.protocol_minor(), 1);
    assert_eq!(SimV2QueryId::GetGenomeLeaderboard.protocol_minor(), 2);
    assert_eq!(SimV2QueryId::GetEnergyLedger.protocol_minor(), 3);
}

#[test]
fn shared_fixture_covers_required_cases_and_roundtrips() {
    let fixture = shared_lineage_fixture_v1();
    assert_eq!(fixture.expected_focus_cell_id, 4);
    assert_eq!(fixture.expected_parent_cell_id, 2);
    assert_eq!(
        fixture.expected_parent_genome_at_division,
        fixture.genomes.founder
    );
    assert_ne!(
        fixture.expected_focus_genome,
        fixture.expected_parent_genome_at_division
    );
    assert_eq!(fixture.promoter_truth_table.len(), 10);
    assert_eq!(
        fixture.snapshot.branch_id,
        BranchId::from_bytes(*b"main-branch-0001")
    );

    // Required scenario coverage in the single shared example.
    assert!(fixture.map.nodes.iter().any(|n| n.cell_id == 2));
    assert!(
        fixture.map.passport.parent_genome_at_division.as_ref() == Some(&fixture.genomes.founder)
    );
    assert!(fixture.map.passport.genome.as_ref() == Some(&fixture.genomes.threshold_32));
    assert!(
        fixture
            .map
            .relations
            .iter()
            .any(|r| r.kind == LineageRelationKindV1::HorizontalTransfer)
    );
    // Unchanged child: same digest before/after birth.
    assert!(
        fixture
            .journal
            .events
            .iter()
            .any(|e| e.kind == LineageEventKindV1::BirthUnchanged
                && e.genome_before == e.genome_after)
    );
    // Foster fork with two thresholds.
    assert!(fixture.journal.events.iter().any(|e| {
        e.change
            .as_ref()
            .and_then(|c| c.energy_threshold_after_q16_16)
            == Some(fixture.expected_threshold_56_q16_16)
    }));
    assert!(fixture.journal.events.iter().any(|e| {
        e.change
            .as_ref()
            .and_then(|c| c.energy_threshold_after_q16_16)
            == Some(fixture.expected_threshold_32_q16_16)
    }));
    // Repeated program occurrence in independent cells (#3 and #6).
    let repeated: Vec<_> = fixture
        .map
        .nodes
        .iter()
        .filter(|n| n.genome.as_ref() == Some(&fixture.genomes.threshold_56))
        .map(|n| n.cell_id)
        .collect();
    assert_eq!(repeated, vec![3, 6]);
    // Extinct branch is distinguished from unknown fate.
    assert!(
        fixture
            .journal
            .branches
            .iter()
            .any(|b| b.fate == LineageBranchFateV1::Extinct && b.fate_confirmed)
    );
    assert!(
        fixture
            .archive_gap_map
            .completeness
            .notices
            .iter()
            .any(|n| { n.reason == LineageUnavailableReasonV1::ArchiveEvicted })
    );
    assert_eq!(
        fixture.archive_gap_map.passport.origin,
        LineageOriginKindV1::Unknown
    );
    assert!(fixture.archive_gap_map.relations.is_empty());
    // Crossover keeps a physical birth and a separate second source.
    assert_eq!(fixture.crossover_map.relations.len(), 2);
    assert_eq!(
        fixture.crossover_map.relations[0].kind,
        LineageRelationKindV1::Birth
    );
    assert_eq!(
        fixture.crossover_map.relations[1].kind,
        LineageRelationKindV1::CrossoverSource
    );
    assert_eq!(fixture.crossover_map.passport.birth_depth, Some(3));
    // Independent founder shares the exact founder genome but has no relation to #1.
    assert_eq!(
        fixture.independent_founder_map.nodes[0].genome.as_ref(),
        Some(&fixture.genomes.founder)
    );
    assert!(fixture.independent_founder_map.relations.is_empty());
    assert_eq!(
        fixture.independent_founder_map.passport.origin,
        LineageOriginKindV1::Founder
    );

    assert_result_roundtrip(SimV2QueryResultV1::LineageMap(Box::new(
        fixture.map.clone(),
    )));
    assert_result_roundtrip(SimV2QueryResultV1::LineageJournal(Box::new(
        fixture.journal.clone(),
    )));
    assert_result_roundtrip(SimV2QueryResultV1::GenomeComparison(Box::new(
        fixture.compare_thresholds.clone(),
    )));
    assert_result_roundtrip(SimV2QueryResultV1::GenomeComparison(Box::new(
        fixture.compare_parent_child.clone(),
    )));
    assert_result_roundtrip(SimV2QueryResultV1::GenomeComparison(Box::new(
        fixture.compare_identical.clone(),
    )));
    assert_result_roundtrip(SimV2QueryResultV1::PromoterEvaluation(Box::new(
        fixture.promoter_evaluation.clone(),
    )));
    assert_result_roundtrip(SimV2QueryResultV1::LineageMap(Box::new(
        fixture.archive_gap_map.clone(),
    )));
    assert_result_roundtrip(SimV2QueryResultV1::LineageMap(Box::new(
        fixture.crossover_map.clone(),
    )));
    assert_result_roundtrip(SimV2QueryResultV1::LineageMap(Box::new(
        fixture.independent_founder_map.clone(),
    )));
    assert_result_roundtrip(SimV2QueryResultV1::LineageRelationship(Box::new(
        fixture.relationship_siblings.clone(),
    )));
    assert_result_roundtrip(SimV2QueryResultV1::LineageRelationship(Box::new(
        fixture.relationship_unknown.clone(),
    )));
    assert_result_roundtrip(SimV2QueryResultV1::LineageRelationship(Box::new(
        fixture.relationship_independent.clone(),
    )));
    assert_result_roundtrip(SimV2QueryResultV1::LineageHead(Box::new(
        LineageHeadViewV1 {
            snapshot: fixture.snapshot.clone(),
        },
    )));
    // Promoters stay available for existing genes even when unchanged.
    assert!(
        fixture
            .compare_identical
            .genes
            .iter()
            .all(|gene| gene.promoter_left.is_some() && gene.promoter_right.is_some())
    );
    assert_eq!(
        fixture.relationship_siblings.kind,
        LineageRelationshipKindV1::Siblings
    );
    assert_eq!(
        fixture.relationship_unknown.kind,
        LineageRelationshipKindV1::Unknown
    );
    assert_eq!(
        fixture.relationship_independent.kind,
        LineageRelationshipKindV1::Unrelated
    );
}

#[test]
fn lineage_queries_roundtrip_with_minor_four() {
    let fixture = shared_lineage_fixture_v1();
    let payloads = [
        SimV2QueryPayloadV1::GetLineageMap(Box::new(fixture.map_query.clone())),
        SimV2QueryPayloadV1::GetLineageJournal(Box::new(fixture.journal_query.clone())),
        SimV2QueryPayloadV1::CompareGenomes(Box::new(fixture.compare_thresholds_query.clone())),
        SimV2QueryPayloadV1::EvaluatePromoters(Box::new(fixture.promoter_query.clone())),
        SimV2QueryPayloadV1::GetLineageMap(Box::new(fixture.archive_gap_query.clone())),
        SimV2QueryPayloadV1::GetLineageMap(Box::new(fixture.crossover_query.clone())),
        SimV2QueryPayloadV1::GetLineageMap(Box::new(fixture.independent_founder_query.clone())),
        SimV2QueryPayloadV1::GetLineageRelationship(Box::new(
            fixture.relationship_siblings_query.clone(),
        )),
        SimV2QueryPayloadV1::GetLineageRelationship(Box::new(
            fixture.relationship_unknown_query.clone(),
        )),
        SimV2QueryPayloadV1::GetLineageHead(Box::new(GetLineageHeadQueryV1 {
            snapshot: fixture.snapshot.clone(),
        })),
    ];
    for payload in payloads {
        let message = request(payload);
        assert_eq!(message.validate(), Ok(()));
        let bytes = message.encode().unwrap();
        let decoded = SimV2QueryRequest::decode(&bytes).unwrap();
        assert_eq!(decoded, message);
        assert_eq!(decoded.encode().unwrap(), bytes);
    }
}

#[test]
fn lineage_extension_rejects_malformed_payloads() {
    let fixture = shared_lineage_fixture_v1();
    let mut bad_count = LineageCountV1::unknown();
    bad_count.value = 9;
    assert!(bad_count.validate().is_err());

    let mut bad_promoter = LineagePromoterConditionV1 {
        source_kind: LineageConditionSourceKindV1::Channel,
        source_index: 16,
        op: LineageCompareOpV1::Ge,
        threshold_q16_16: 0,
    };
    assert!(bad_promoter.validate().is_err());
    bad_promoter.source_index = 1;
    assert!(bad_promoter.validate().is_ok());

    let mut bad_map = fixture.map.clone();
    bad_map.nodes.push(bad_map.nodes[0].clone());
    assert!(bad_map.validate().is_err());

    let mut bad_targets = fixture.promoter_query.clone();
    bad_targets.targets = vec![bad_targets.targets[0].clone(); 3];
    assert!(bad_targets.validate().is_err());

    let mut bad_compare = fixture.compare_thresholds.clone();
    bad_compare.available = false;
    bad_compare.unavailable_reason = None;
    assert!(bad_compare.validate().is_err());

    let mut bad_head = GetLineageHeadQueryV1 {
        snapshot: fixture.snapshot.clone(),
    };
    bad_head.snapshot.snapshot_token = Some(vec![1, 2, 3]);
    assert!(matches!(
        bad_head.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    let mut stale_bytes = request(SimV2QueryPayloadV1::GetLineageMap(Box::new(
        fixture.map_query.clone(),
    )))
    .encode()
    .unwrap();
    // Protocol minor 5 is unknown to this build.
    stale_bytes[2..4].copy_from_slice(&5u16.to_le_bytes());
    assert!(SimV2QueryRequest::decode(&stale_bytes).is_err());
}

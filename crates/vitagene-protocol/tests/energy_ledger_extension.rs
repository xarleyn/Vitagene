//! VIT-29 additive v2.3 energy ledger query/result protocol extension:
//! registry, minor 3, roundtrip, validation and malformed input tests.

use vitagene_protocol::sim::{SimStatus, SnapshotRefV1};
use vitagene_protocol::sim_v2_queries::*;
use vitagene_protocol::{BranchId, ProtocolError, WorldId};

fn world_id() -> WorldId {
    WorldId::from_bytes(*b"vitagene-genesis")
}

fn branch_id() -> BranchId {
    BranchId::from_bytes(*b"main-branch-0001")
}

fn snapshot(tick: u64) -> SnapshotRefV1 {
    SnapshotRefV1 {
        world_epoch: 3,
        branch_id: branch_id(),
        tick,
        revision: 11,
        snapshot_token: None,
    }
}

fn valid_view() -> EnergyLedgerViewV1 {
    EnergyLedgerViewV1 {
        snapshot: snapshot(42),
        live_cells: 4,
        matter_by_resource: (0..SIM_V2_ENERGY_LEDGER_RESOURCE_COUNT as u8)
            .map(|resource_id| EnergyLedgerResourceV1 {
                resource_id,
                raw_q: i64::from(resource_id) * 65_536,
            })
            .collect(),
        matter_cells_raw: 100,
        matter_fields_raw: 200,
        matter_organic_raw: 300,
        matter_detritus_pool_raw: 50,
        matter_total_raw: 600,
        matter_initial_raw: 600,
        external_matter_input_raw: 0,
        matter_decay_sink_raw: 0,
        matter_residual_raw: 0,
        cell_free_energy_raw: 1_000,
        potential_raw: 2_000,
        energy_pool_raw: 3_000,
        initial_energy_pool_raw: 3_000,
        external_energy_input_raw: 0,
        heat_raw: 0,
        energy_residual_raw: 0,
        balanced: true,
        spend_by_category: vec![
            EnergyLedgerCostEntryV1 {
                category: SimV2EnergyCostCategory::VmFuel,
                spent_raw: 256,
            },
            EnergyLedgerCostEntryV1 {
                category: SimV2EnergyCostCategory::Maintenance,
                spent_raw: 128,
            },
        ],
    }
}

fn request(payload: SimV2QueryPayloadV1, minor: u16) -> SimV2QueryRequest {
    SimV2QueryRequest {
        protocol_major: SIM_V2_QUERY_PROTOCOL_MAJOR,
        protocol_minor: minor,
        request_id: 77,
        session_id: 5,
        world_id: world_id(),
        branch_id: branch_id(),
        world_epoch: 3,
        revision: 11,
        payload,
    }
}

#[test]
fn energy_ledger_registry_and_minor_are_additive() {
    assert_eq!(SimV2QueryId::GetEnergyLedger.as_u16(), 0x400E);
    assert_eq!(SimV2QueryResultType::EnergyLedger.as_u16(), 0x500E);
    assert_eq!(ENERGY_LEDGER_MINOR, 3);
    assert_eq!(SimV2QueryId::GetEnergyLedger.protocol_minor(), 3);
    assert_eq!(
        SimV2QueryId::GetEnergyLedger.expected_result_type(),
        SimV2QueryResultType::EnergyLedger
    );
    assert_eq!(
        SimV2QueryResultType::EnergyLedger.query_id(),
        SimV2QueryId::GetEnergyLedger
    );
    assert_eq!(SIM_V2_QUERY_ID_IMPLEMENTED_END, 0x400E);
    assert_eq!(SIM_V2_QUERY_RESULT_ID_IMPLEMENTED_END, 0x500E);
    // Existing rounds keep their permanent IDs/minors.
    assert_eq!(SimV2QueryId::GetCellVm.protocol_minor(), 1);
    assert_eq!(SimV2QueryId::GetPhenotypeTable.protocol_minor(), 1);
    assert_eq!(SimV2QueryId::GetGenomeLeaderboard.protocol_minor(), 2);
    assert_eq!(SimV2QueryId::GetGenomeScorecard.protocol_minor(), 2);
    assert_eq!(SimV2EnergyCostCategory::ALL.len(), 28);
    for (index, category) in SimV2EnergyCostCategory::ALL.into_iter().enumerate() {
        assert_eq!(u16::from(category), index as u16 + 1);
        assert_eq!(
            SimV2EnergyCostCategory::from_u16(category.as_u16()).unwrap(),
            category
        );
        assert!(!category.name().is_empty());
    }
}

#[test]
fn energy_ledger_query_roundtrips_and_enforces_minor_three() {
    let payload = SimV2QueryPayloadV1::GetEnergyLedger(Box::new(GetEnergyLedgerQueryV1 {
        snapshot: snapshot(42),
    }));
    let valid = request(payload.clone(), ENERGY_LEDGER_MINOR);
    let bytes = valid.encode().unwrap();
    let decoded = SimV2QueryRequest::decode(&bytes).unwrap();
    assert_eq!(decoded, valid);
    assert_eq!(decoded.message_type(), 0x400E);

    let message = SimV2QueryMessage::from(valid.clone());
    let framed = message.encode().unwrap();
    assert_eq!(SimV2QueryMessage::decode(&framed).unwrap(), message);

    for wrong_minor in [1u16, 2, 4] {
        let mut bad = valid.clone();
        bad.protocol_minor = wrong_minor;
        assert!(matches!(
            bad.encode(),
            Err(ProtocolError::UnsupportedProtocolVersion { .. })
        ));
        let mut bad_decode = bytes.clone();
        // protocol_minor is the second u16 after protocol_major.
        bad_decode[2..4].copy_from_slice(&wrong_minor.to_le_bytes());
        assert_eq!(
            SimV2QueryRequest::decode(&bad_decode).unwrap_err(),
            ProtocolError::UnsupportedProtocolVersion {
                major: 2,
                minor: wrong_minor
            }
        );
    }

    let _ = payload;
}

#[test]
fn energy_ledger_result_roundtrips_through_reply_and_message() {
    let view = valid_view();
    view.validate().unwrap();
    let result = SimV2QueryResultV1::EnergyLedger(Box::new(view.clone()));
    let result_bytes = result.encode().unwrap();
    assert_eq!(SimV2QueryResultV1::decode(&result_bytes).unwrap(), result);

    let reply = SimV2QueryReply {
        request_id: 77,
        message_type: SimV2QueryId::GetEnergyLedger.as_u16(),
        world_epoch: 3,
        branch_id: branch_id(),
        revision: 11,
        status: SimStatus::Completed,
        accepted_at_tick: Some(42),
        applied_at_tick: None,
        effective_from_tick: None,
        body: SimV2QueryReplyBodyV1::Result(result.clone()),
    };
    reply.validate().unwrap();
    let reply_bytes = reply.encode().unwrap();
    assert_eq!(SimV2QueryReply::decode(&reply_bytes).unwrap(), reply);
    let message = SimV2QueryMessage::Reply(Box::new(reply));
    let framed = message.encode().unwrap();
    assert_eq!(SimV2QueryMessage::decode(&framed).unwrap(), message);

    // Deterministic canonical bytes.
    assert_eq!(result.encode().unwrap(), result_bytes);
}

#[test]
fn energy_ledger_validation_rejects_inconsistent_payloads() {
    let mut view = valid_view();
    view.balanced = false;
    assert!(matches!(
        view.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    let mut view = valid_view();
    view.energy_residual_raw = 5;
    assert!(matches!(
        view.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    let mut view = valid_view();
    view.matter_by_resource.pop();
    assert!(matches!(
        view.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    let mut view = valid_view();
    view.matter_by_resource.swap(1, 2);
    assert!(matches!(
        view.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    let mut view = valid_view();
    view.spend_by_category.reverse();
    assert!(view.validate().is_err());
    let mut view = valid_view();
    view.spend_by_category[0].spent_raw = -1;
    assert!(matches!(
        view.validate(),
        Err(ProtocolError::InvalidPayload(_))
    ));
    let mut view = valid_view();
    view.spend_by_category = (0..=SIM_V2_ENERGY_LEDGER_MAX_COST_CATEGORIES)
        .map(|index| EnergyLedgerCostEntryV1 {
            category: SimV2EnergyCostCategory::VmFuel,
            spent_raw: index as i64,
        })
        .collect();
    assert!(matches!(
        view.validate(),
        Err(ProtocolError::LengthLimitExceeded { .. })
    ));
}

#[test]
fn energy_ledger_decode_rejects_malformed_and_trailing_bytes() {
    let view = valid_view();
    let result = SimV2QueryResultV1::EnergyLedger(Box::new(view));
    let bytes = result.encode().unwrap();
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert_eq!(
        SimV2QueryResultV1::decode(&trailing).unwrap_err(),
        ProtocolError::TrailingBytes(1)
    );
    for cut in 0..bytes.len() {
        assert!(SimV2QueryResultV1::decode(&bytes[..cut]).is_err());
    }
    // Unknown cost category tag: locate by encoding a single-entry view.
    let mut one = valid_view();
    one.spend_by_category.truncate(1);
    let encoded = SimV2QueryResultV1::EnergyLedger(Box::new(one))
        .encode()
        .unwrap();
    let category_offset = encoded.len() - 10;
    let mut bad_category = encoded.clone();
    bad_category[category_offset..category_offset + 2].copy_from_slice(&0xFFFFu16.to_le_bytes());
    assert!(matches!(
        SimV2QueryResultV1::decode(&bad_category),
        Err(ProtocolError::InvalidEnumValue {
            name: "SimV2EnergyCostCategory",
            value: 0xFFFF
        })
    ));
    // Negative cost spent_raw on the wire.
    let mut negative = encoded;
    negative[category_offset + 2..category_offset + 10].copy_from_slice(&(-1i64).to_le_bytes());
    assert!(matches!(
        SimV2QueryResultV1::decode(&negative),
        Err(ProtocolError::InvalidPayload(_))
    ));
}

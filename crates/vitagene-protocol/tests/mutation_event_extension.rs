//! VIT-29 additive Mutation event payload (event schema version 2):
//! legacy schema 1 rejection/bytes preserved; schema 2 payload roundtrip,
//! validation and malformed input tests.

use vitagene_protocol::sim::*;
use vitagene_protocol::{BranchId, Digest, ProtocolError, WorldId};

fn world_id() -> WorldId {
    WorldId::from_bytes(*b"vitagene-genesis")
}

fn branch_id() -> BranchId {
    BranchId::from_bytes(*b"main-branch-0001")
}

fn genome_ref(isa_version: u32, byte: u8) -> GenomeRefV1 {
    GenomeRefV1::new(isa_version, Digest::from_bytes([byte; 32]))
}

fn event(sequence: u64, payload: SimEventPayloadV1) -> SimEventV1 {
    SimEventV1 {
        world_id: world_id(),
        branch_id: branch_id(),
        world_epoch: 4,
        tick: 10,
        sequence,
        payload,
    }
}

fn batch_bytes(events: Vec<SimEventV1>) -> Vec<u8> {
    SimEventBatchV1 { events }
        .encode()
        .expect("encode event batch")
}

fn valid_mutation() -> MutationEventV2 {
    MutationEventV2 {
        lineage_event_id: 9,
        mutation_kind: MutationKindV2::Point,
        cell_id: 12,
        parent_cell_id: Some(7),
        genome: genome_ref(1, 0xAA),
        parent_genomes: vec![genome_ref(1, 0x11)],
        lineage_id: 3,
        birth_depth: 2,
    }
}

#[test]
fn mutation_event_v2_roundtrips_with_schema_version_two() {
    let payload = SimEventPayloadV1::Mutation(valid_mutation());
    let event = event(1, payload);
    assert_eq!(event.event_type(), EventType::Mutation);
    assert_eq!(event.event_type().as_u16(), 0x2003);
    let bytes = batch_bytes(vec![event.clone()]);
    // Batch count (4 bytes) then event_type + schema_version.
    assert_eq!(&bytes[0..4], &1u32.to_le_bytes());
    assert_eq!(&bytes[4..6], &0x2003u16.to_le_bytes());
    assert_eq!(&bytes[6..8], &SIM_EVENT_SCHEMA_VERSION_V2.to_le_bytes());
    assert_eq!(SIM_EVENT_SCHEMA_VERSION_V2, 2);
    let decoded = SimEventBatchV1::decode(&bytes).unwrap();
    assert_eq!(decoded.events, vec![event.clone()]);
    assert_eq!(batch_bytes(decoded.events), bytes);

    let message = SimMessageV1::from(SimEventBatchV1 {
        events: vec![event],
    });
    let framed = message.encode().unwrap();
    assert_eq!(SimMessageV1::decode(&framed).unwrap(), message);
}

#[test]
fn legacy_events_stay_schema_one_and_mutation_schema_one_stays_rejected() {
    let legacy = event(
        1,
        SimEventPayloadV1::CellBorn(CellBornEventV1 {
            cell_id: 2,
            parent_cell_id: Some(1),
            genome: genome_ref(1, 0x22),
            birth_depth: 1,
            x_q16_16: 65_536,
            y_q16_16: -65_536,
        }),
    );
    let legacy_bytes = batch_bytes(vec![legacy.clone()]);
    assert_eq!(
        &legacy_bytes[6..8],
        &SIM_EVENT_SCHEMA_VERSION_V1.to_le_bytes()
    );
    let decoded = SimEventBatchV1::decode(&legacy_bytes).unwrap();
    assert_eq!(decoded.events, vec![legacy]);

    // Rewriting the event type to Mutation while keeping schema 1 preserves
    // the legacy v1 rejection path.
    let mut reserved = legacy_bytes;
    reserved[4..6].copy_from_slice(&0x2003u16.to_le_bytes());
    assert_eq!(
        SimEventBatchV1::decode(&reserved).unwrap_err(),
        ProtocolError::UnsupportedMessageType(0x2003)
    );

    // Mutation with unknown schema version is a schema error.
    let mutation_bytes = batch_bytes(vec![event(
        1,
        SimEventPayloadV1::Mutation(valid_mutation()),
    )]);
    let mut bad_schema = mutation_bytes.clone();
    bad_schema[6..8].copy_from_slice(&3u16.to_le_bytes());
    assert_eq!(
        SimEventBatchV1::decode(&bad_schema).unwrap_err(),
        ProtocolError::UnsupportedMessageSchemaVersion {
            message: "sim.event",
            version: 3
        }
    );

    // Unknown mutation kind tag.
    let mut bad_kind = mutation_bytes;
    // count(4) + event header(60) + lineage_event_id(8).
    bad_kind[72..74].copy_from_slice(&0xFFFFu16.to_le_bytes());
    assert!(matches!(
        SimEventBatchV1::decode(&bad_kind),
        Err(ProtocolError::InvalidEnumValue {
            name: "MutationKindV2",
            value: 0xFFFF
        })
    ));
}

#[test]
fn mutation_event_supports_all_kinds_and_parent_order_validation() {
    assert_eq!(MutationKindV2::ALL.len(), 15);
    for (index, kind) in MutationKindV2::ALL.into_iter().enumerate() {
        assert_eq!(kind.as_u16(), index as u16 + 1);
        assert_eq!(MutationKindV2::from_u16(kind.as_u16()).unwrap(), kind);
        assert!(!kind.name().is_empty());
    }

    let crossover = MutationEventV2 {
        lineage_event_id: 10,
        mutation_kind: MutationKindV2::Crossover,
        cell_id: 20,
        parent_cell_id: Some(19),
        genome: genome_ref(1, 0xAA),
        parent_genomes: vec![genome_ref(1, 0x11), genome_ref(1, 0x22)],
        lineage_id: 4,
        birth_depth: 3,
    };
    let bytes = batch_bytes(vec![event(
        1,
        SimEventPayloadV1::Mutation(crossover.clone()),
    )]);
    assert_eq!(
        SimEventBatchV1::decode(&bytes).unwrap().events[0].payload,
        SimEventPayloadV1::Mutation(crossover)
    );

    let mut unsorted = valid_mutation();
    unsorted.parent_genomes = vec![genome_ref(1, 0x22), genome_ref(1, 0x11)];
    assert!(matches!(
        SimEventBatchV1 {
            events: vec![event(1, SimEventPayloadV1::Mutation(unsorted))]
        }
        .encode(),
        Err(ProtocolError::NonCanonicalOrdering(_))
    ));

    let mut duplicate = valid_mutation();
    duplicate.parent_genomes = vec![genome_ref(1, 0x11), genome_ref(1, 0x11)];
    assert!(matches!(
        SimEventBatchV1 {
            events: vec![event(1, SimEventPayloadV1::Mutation(duplicate))]
        }
        .encode(),
        Err(ProtocolError::DuplicateEntry(_))
    ));

    let mut origin_with_parent = valid_mutation();
    origin_with_parent.mutation_kind = MutationKindV2::Founder;
    assert!(matches!(
        SimEventBatchV1 {
            events: vec![event(1, SimEventPayloadV1::Mutation(origin_with_parent))]
        }
        .encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    let mut self_parent = valid_mutation();
    self_parent.parent_cell_id = Some(self_parent.cell_id);
    assert!(matches!(
        SimEventBatchV1 {
            events: vec![event(1, SimEventPayloadV1::Mutation(self_parent))]
        }
        .encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    let mut zero_isa = valid_mutation();
    zero_isa.genome = genome_ref(0, 0xAA);
    assert!(matches!(
        SimEventBatchV1 {
            events: vec![event(1, SimEventPayloadV1::Mutation(zero_isa))]
        }
        .encode(),
        Err(ProtocolError::InvalidPayload(_))
    ));

    let mut too_many = valid_mutation();
    too_many.parent_genomes = (1..=5).map(|byte| genome_ref(1, byte)).collect();
    assert!(matches!(
        SimEventBatchV1 {
            events: vec![event(1, SimEventPayloadV1::Mutation(too_many))]
        }
        .encode(),
        Err(ProtocolError::LengthLimitExceeded { .. })
    ));

    let mut empty_parents_non_origin = valid_mutation();
    empty_parents_non_origin.parent_genomes.clear();
    let bytes = batch_bytes(vec![event(
        1,
        SimEventPayloadV1::Mutation(empty_parents_non_origin.clone()),
    )]);
    assert_eq!(
        SimEventBatchV1::decode(&bytes).unwrap().events[0].payload,
        SimEventPayloadV1::Mutation(empty_parents_non_origin)
    );
}

#[test]
fn mutation_event_mixed_with_legacy_events_batch_roundtrips() {
    let events = vec![
        event(
            1,
            SimEventPayloadV1::CellBorn(CellBornEventV1 {
                cell_id: 2,
                parent_cell_id: Some(1),
                genome: genome_ref(1, 0x22),
                birth_depth: 1,
                x_q16_16: 0,
                y_q16_16: 0,
            }),
        ),
        event(2, SimEventPayloadV1::Mutation(valid_mutation())),
        event(
            3,
            SimEventPayloadV1::StateChanged(StateChangedEventV1 {
                state: SimState::Paused,
                revision: 5,
            }),
        ),
    ];
    let bytes = batch_bytes(events.clone());
    assert_eq!(SimEventBatchV1::decode(&bytes).unwrap().events, events);
    let mut trailing = bytes;
    trailing.push(0);
    assert_eq!(
        SimEventBatchV1::decode(&trailing).unwrap_err(),
        ProtocolError::TrailingBytes(1)
    );
}

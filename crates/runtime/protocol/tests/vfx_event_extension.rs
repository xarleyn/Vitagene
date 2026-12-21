//! VIT-162 additive VFX event payloads (event schema version 3, ADR-0025):
//! permanent event codes `0x200C..=0x2012`, canonical encode/decode,
//! validation, version gating and legacy v1/v2 compatibility.

use vitagene_protocol::sim::*;
use vitagene_protocol::{BranchId, ProtocolError, WorldId};

fn world_id() -> WorldId {
    WorldId::from_bytes(*b"vitagene-genesis")
}

fn branch_id() -> BranchId {
    BranchId::from_bytes(*b"main-branch-0001")
}

fn event(sequence: u64, payload: SimEventPayloadV1) -> SimEventV1 {
    SimEventV1 {
        world_id: world_id(),
        branch_id: branch_id(),
        world_epoch: 3,
        tick: 7,
        sequence,
        payload,
    }
}

fn batch(events: Vec<SimEventV1>) -> SimEventBatchV1 {
    SimEventBatchV1 { events }
}

fn batch_bytes(events: Vec<SimEventV1>) -> Vec<u8> {
    batch(events).encode().expect("encode event batch")
}

fn assert_rejects_payload(payload: SimEventPayloadV1) {
    let encoded = batch(vec![event(1, payload)]).encode();
    assert!(
        matches!(encoded, Err(ProtocolError::InvalidPayload(_))),
        "expected InvalidPayload, got {encoded:?}"
    );
}

fn sample_attack(kind: AttackKindV1) -> CellAttackEventV1 {
    let digest = kind == AttackKindV1::Digest;
    CellAttackEventV1 {
        source_cell: 10,
        target_cell: 20,
        attack_kind: kind,
        damage_applied_raw: 32_768,
        damage_mitigated_raw: 64,
        energy_received_raw: if digest { 144 * 256 } else { 0 },
        biomass_raw: if digest { 2 * 65_536 } else { 0 },
        membrane_raw: if digest { 65_536 } else { 0 },
        ruptured: digest,
    }
}

fn sample_damage(kind: DamageKindV1) -> CellDamageEventV1 {
    CellDamageEventV1 {
        target_cell: 20,
        damage_kind: kind,
        requested_raw: 8_192,
        envelope_mitigated_raw: 100,
        pigment_mitigated_raw: 200,
        reinforcement_mitigated_raw: 500,
        applied_raw: 7_392,
    }
}

fn sample_transfer(substance: u8) -> CellTransferEventV1 {
    CellTransferEventV1 {
        source_cell: 10,
        target_cell: 20,
        bond_id: Some(5),
        substance,
        amount_raw: 65_536,
    }
}

fn sample_impulse(amplitude_raw: i64) -> TransmissionImpulseEventV1 {
    TransmissionImpulseEventV1 {
        source_cell: 10,
        target_cell: 20,
        bond_id: 5,
        due_tick: 9,
        amplitude_raw,
    }
}

fn sample_fire() -> TransmissionFireEventV1 {
    TransmissionFireEventV1 {
        cell_id: 20,
        bond_id: 5,
        potential_before_raw: 69_632,
        threshold_raw: 65_536,
        potential_after_raw: 4_096,
    }
}

fn sample_plasticity() -> TransmissionPlasticityEventV1 {
    TransmissionPlasticityEventV1 {
        cell_id: 20,
        bond_id: 5,
        old_weight_raw: 65_536,
        new_weight_raw: 81_920,
        strengthened: true,
        energy_spent_raw: 10,
    }
}

fn sample_signal(channel: u8) -> SignalEmitEventV1 {
    SignalEmitEventV1 {
        cell_id: 10,
        channel,
        strength_raw: 65_536,
    }
}

fn all_vfx_events() -> Vec<SimEventV1> {
    vec![
        event(
            1,
            SimEventPayloadV1::CellAttack(sample_attack(AttackKindV1::Puncture)),
        ),
        event(
            2,
            SimEventPayloadV1::CellAttack(sample_attack(AttackKindV1::Digest)),
        ),
        event(
            3,
            SimEventPayloadV1::CellDamage(sample_damage(DamageKindV1::Toxin)),
        ),
        event(
            4,
            SimEventPayloadV1::CellDamage(sample_damage(DamageKindV1::Photo)),
        ),
        event(
            5,
            SimEventPayloadV1::CellDamage(sample_damage(DamageKindV1::Thermal)),
        ),
        event(
            6,
            SimEventPayloadV1::CellDamage(sample_damage(DamageKindV1::Other)),
        ),
        event(7, SimEventPayloadV1::CellTransfer(sample_transfer(5))),
        event(
            8,
            SimEventPayloadV1::TransmissionImpulse(sample_impulse(-32_768)),
        ),
        event(9, SimEventPayloadV1::TransmissionFire(sample_fire())),
        event(
            10,
            SimEventPayloadV1::TransmissionPlasticity(sample_plasticity()),
        ),
        event(11, SimEventPayloadV1::SignalEmit(sample_signal(15))),
    ]
}

#[test]
fn vfx_events_roundtrip_with_schema_version_three_and_fixed_codes() {
    let events = all_vfx_events();
    let expected = [
        0x200C, 0x200C, 0x200D, 0x200D, 0x200D, 0x200D, 0x200E, 0x200F, 0x2010, 0x2011, 0x2012,
    ];
    for (event, code) in events.iter().zip(expected) {
        assert_eq!(event.event_type().as_u16(), code);
        assert_eq!(event.event_type().as_u16() & 0x2000, 0x2000);
        let bytes = batch_bytes(vec![event.clone()]);
        assert_eq!(&bytes[4..6], &code.to_le_bytes());
        assert_eq!(&bytes[6..8], &SIM_EVENT_SCHEMA_VERSION_V3.to_le_bytes());
    }
    assert_eq!(SIM_EVENT_SCHEMA_VERSION_V3, 3);
    assert_eq!(SIM_EVENT_TYPE_V3_END, 0x2012);

    let events = all_vfx_events();
    let bytes = batch_bytes(events.clone());
    assert_eq!(batch(events.clone()).encode().unwrap(), bytes);
    assert_eq!(
        SimEventBatchV1::decode(&bytes).unwrap(),
        batch(events.clone())
    );

    let message = SimMessageV1::from(batch(events));
    let framed = message.encode().unwrap();
    assert_eq!(SimMessageV1::decode(&framed).unwrap(), message);
}

#[test]
fn vfx_events_require_schema_three_and_legacy_versions_stay_strict() {
    // Each new event type rejects schema 1 and schema 2.
    for payload in [
        SimEventPayloadV1::CellAttack(sample_attack(AttackKindV1::Puncture)),
        SimEventPayloadV1::CellDamage(sample_damage(DamageKindV1::Toxin)),
        SimEventPayloadV1::CellTransfer(sample_transfer(0)),
        SimEventPayloadV1::TransmissionImpulse(sample_impulse(1)),
        SimEventPayloadV1::TransmissionFire(sample_fire()),
        SimEventPayloadV1::TransmissionPlasticity(sample_plasticity()),
        SimEventPayloadV1::SignalEmit(sample_signal(0)),
    ] {
        let bytes = batch_bytes(vec![event(1, payload)]);
        for version in [SIM_EVENT_SCHEMA_VERSION_V1, SIM_EVENT_SCHEMA_VERSION_V2] {
            let mut bad = bytes.clone();
            bad[6..8].copy_from_slice(&version.to_le_bytes());
            assert_eq!(
                SimEventBatchV1::decode(&bad).unwrap_err(),
                ProtocolError::UnsupportedMessageSchemaVersion {
                    message: "sim.event",
                    version
                }
            );
        }
        // Wrong version on the wrong old event is also rejected.
        let mut bad_old_schema = bytes.clone();
        bad_old_schema[4..6].copy_from_slice(&0x2001u16.to_le_bytes());
        assert_eq!(
            SimEventBatchV1::decode(&bad_old_schema).unwrap_err(),
            ProtocolError::UnsupportedMessageSchemaVersion {
                message: "sim.event",
                version: 3
            }
        );
    }

    // Legacy v1 and Mutation v2 encodings keep their schema versions.
    let legacy = event(
        1,
        SimEventPayloadV1::CellDied(CellDiedEventV1 {
            cell_id: 20,
            cause_code: 2,
            age_ticks: 10,
            returned_matter_raw: 1_024,
        }),
    );
    let legacy_bytes = batch_bytes(vec![legacy.clone()]);
    assert_eq!(
        &legacy_bytes[6..8],
        &SIM_EVENT_SCHEMA_VERSION_V1.to_le_bytes()
    );
    assert_eq!(
        SimEventBatchV1::decode(&legacy_bytes).unwrap().events,
        vec![legacy]
    );

    let mutation = event(
        1,
        SimEventPayloadV1::Mutation(MutationEventV2 {
            lineage_event_id: 1,
            mutation_kind: MutationKindV2::Point,
            cell_id: 20,
            parent_cell_id: Some(10),
            genome: GenomeRefV1::new(1, vitagene_protocol::Digest::from_bytes([0xAA; 32])),
            parent_genomes: vec![GenomeRefV1::new(
                1,
                vitagene_protocol::Digest::from_bytes([0x11; 32]),
            )],
            lineage_id: 2,
            birth_depth: 1,
        }),
    );
    let mutation_bytes = batch_bytes(vec![mutation.clone()]);
    assert_eq!(
        &mutation_bytes[6..8],
        &SIM_EVENT_SCHEMA_VERSION_V2.to_le_bytes()
    );
    assert_eq!(
        SimEventBatchV1::decode(&mutation_bytes).unwrap().events,
        vec![mutation]
    );

    // Reserved/unknown event type stays UnknownMessageType.
    let mut unknown = legacy_bytes;
    unknown[4..6].copy_from_slice(&0x2013u16.to_le_bytes());
    assert_eq!(
        SimEventBatchV1::decode(&unknown).unwrap_err(),
        ProtocolError::UnknownMessageType(0x2013)
    );

    // Trailing bytes remain rejected.
    let vfx = batch_bytes(vec![event(
        1,
        SimEventPayloadV1::CellAttack(sample_attack(AttackKindV1::Puncture)),
    )]);
    let mut trailing = vfx.clone();
    trailing.push(0);
    assert_eq!(
        SimEventBatchV1::decode(&trailing).unwrap_err(),
        ProtocolError::TrailingBytes(1)
    );
    assert_eq!(
        SimEventBatchV1::decode(&vfx[..vfx.len() - 1]).unwrap_err(),
        ProtocolError::UnexpectedEof {
            needed: 1,
            available: 0
        }
    );
}

#[test]
fn vfx_enum_tags_are_permanent_and_reject_unknown_values() {
    assert_eq!(AttackKindV1::ALL.len(), 2);
    for (index, kind) in AttackKindV1::ALL.into_iter().enumerate() {
        assert_eq!(kind.as_u8(), index as u8 + 1);
        assert_eq!(AttackKindV1::from_u8(kind.as_u8()).unwrap(), kind);
        assert!(!kind.name().is_empty());
    }
    assert_eq!(
        AttackKindV1::from_u8(3).unwrap_err(),
        ProtocolError::InvalidEnumValue {
            name: "AttackKindV1",
            value: 3
        }
    );

    assert_eq!(DamageKindV1::ALL.len(), 5);
    for (index, kind) in DamageKindV1::ALL.into_iter().enumerate() {
        assert_eq!(kind.as_u8(), index as u8 + 1);
        assert_eq!(DamageKindV1::from_u8(kind.as_u8()).unwrap(), kind);
        assert!(!kind.name().is_empty());
    }
    assert_eq!(
        DamageKindV1::from_u8(6).unwrap_err(),
        ProtocolError::InvalidEnumValue {
            name: "DamageKindV1",
            value: 6
        }
    );

    // Corrupt attack_kind on the wire.
    let mut bytes = batch_bytes(vec![event(
        1,
        SimEventPayloadV1::CellAttack(sample_attack(AttackKindV1::Puncture)),
    )]);
    // count(4) + event header(60) + source(8) + target(8).
    bytes[80] = 9;
    assert_eq!(
        SimEventBatchV1::decode(&bytes).unwrap_err(),
        ProtocolError::InvalidEnumValue {
            name: "AttackKindV1",
            value: 9
        }
    );

    // Corrupt damage_kind on the wire.
    let mut bytes = batch_bytes(vec![event(
        1,
        SimEventPayloadV1::CellDamage(sample_damage(DamageKindV1::Toxin)),
    )]);
    // count(4) + event header(60) + target_cell(8).
    bytes[72] = 0;
    assert_eq!(
        SimEventBatchV1::decode(&bytes).unwrap_err(),
        ProtocolError::InvalidEnumValue {
            name: "DamageKindV1",
            value: 0
        }
    );
}

#[test]
fn cell_attack_and_damage_validation_is_strict() {
    // Puncture with transfer fields is rejected; Digest accepts them.
    let mut puncture = sample_attack(AttackKindV1::Puncture);
    puncture.energy_received_raw = 1;
    assert_rejects_payload(SimEventPayloadV1::CellAttack(puncture));

    let mut zero_source = sample_attack(AttackKindV1::Puncture);
    zero_source.source_cell = 0;
    assert_rejects_payload(SimEventPayloadV1::CellAttack(zero_source));

    let mut same_cell = sample_attack(AttackKindV1::Digest);
    same_cell.target_cell = same_cell.source_cell;
    assert_rejects_payload(SimEventPayloadV1::CellAttack(same_cell));

    let mut negative = sample_attack(AttackKindV1::Digest);
    negative.damage_mitigated_raw = -1;
    assert_rejects_payload(SimEventPayloadV1::CellAttack(negative));

    // Digest with all transfer fields roundtrips.
    let roll_trip = batch_bytes(vec![event(
        1,
        SimEventPayloadV1::CellAttack(sample_attack(AttackKindV1::Digest)),
    )]);
    assert_eq!(
        SimEventBatchV1::decode(&roll_trip).unwrap().events[0].payload,
        SimEventPayloadV1::CellAttack(sample_attack(AttackKindV1::Digest))
    );

    // Damage breakdown may leave an unapplied remainder (lethal clamp) but
    // never exceed requested; zero requested/target are rejected.
    let mut clamped = sample_damage(DamageKindV1::Other);
    clamped.applied_raw = 0;
    let bytes = batch_bytes(vec![event(2, SimEventPayloadV1::CellDamage(clamped))]);
    assert_eq!(
        SimEventBatchV1::decode(&bytes).unwrap().events[0].payload,
        SimEventPayloadV1::CellDamage(clamped)
    );

    let mut over = sample_damage(DamageKindV1::Toxin);
    over.applied_raw = over.requested_raw;
    assert_rejects_payload(SimEventPayloadV1::CellDamage(over));

    let mut zero_requested = sample_damage(DamageKindV1::Toxin);
    zero_requested.requested_raw = 0;
    zero_requested.applied_raw = 0;
    zero_requested.envelope_mitigated_raw = 0;
    zero_requested.pigment_mitigated_raw = 0;
    zero_requested.reinforcement_mitigated_raw = 0;
    assert_rejects_payload(SimEventPayloadV1::CellDamage(zero_requested));

    let mut zero_target = sample_damage(DamageKindV1::Toxin);
    zero_target.target_cell = 0;
    assert_rejects_payload(SimEventPayloadV1::CellDamage(zero_target));

    let mut negative_mitigation = sample_damage(DamageKindV1::Toxin);
    negative_mitigation.envelope_mitigated_raw = -1;
    assert_rejects_payload(SimEventPayloadV1::CellDamage(negative_mitigation));
}

#[test]
fn energy_and_matter_transfer_schemas_cannot_be_interchanged() {
    for (channel, version, wrong) in [
        (
            SIM_TRANSFER_ENERGY,
            SIM_EVENT_SCHEMA_VERSION_V4,
            SIM_EVENT_SCHEMA_VERSION_V3,
        ),
        (1, SIM_EVENT_SCHEMA_VERSION_V3, SIM_EVENT_SCHEMA_VERSION_V4),
    ] {
        let mut bytes = batch_bytes(vec![event(
            1,
            SimEventPayloadV1::CellTransfer(sample_transfer(channel)),
        )]);
        assert_eq!(&bytes[6..8], &version.to_le_bytes());
        bytes[6..8].copy_from_slice(&wrong.to_le_bytes());
        assert!(matches!(
            SimEventBatchV1::decode(&bytes),
            Err(ProtocolError::UnsupportedMessageSchemaVersion { .. })
        ));
    }
}

#[test]
fn cell_transfer_validation_covers_substance_amount_and_bond_semantics() {
    for substance in 0..=SIM_MAX_EVENT_TRANSFER_SUBSTANCE {
        let bytes = batch_bytes(vec![event(
            1,
            SimEventPayloadV1::CellTransfer(sample_transfer(substance)),
        )]);
        assert_eq!(
            SimEventBatchV1::decode(&bytes).unwrap().events[0].payload,
            SimEventPayloadV1::CellTransfer(sample_transfer(substance))
        );
    }

    // Degraded recovery allows bond_id = None.
    let mut degraded = sample_transfer(1);
    degraded.bond_id = None;
    let bytes = batch_bytes(vec![event(1, SimEventPayloadV1::CellTransfer(degraded))]);
    assert_eq!(
        SimEventBatchV1::decode(&bytes).unwrap().events[0].payload,
        SimEventPayloadV1::CellTransfer(degraded)
    );

    let mut too_high = sample_transfer(0);
    too_high.substance = SIM_MAX_EVENT_TRANSFER_SUBSTANCE + 1;
    assert_rejects_payload(SimEventPayloadV1::CellTransfer(too_high));

    let mut zero_amount = sample_transfer(0);
    zero_amount.amount_raw = 0;
    assert_rejects_payload(SimEventPayloadV1::CellTransfer(zero_amount));

    let mut zero_bond = sample_transfer(0);
    zero_bond.bond_id = Some(0);
    assert_rejects_payload(SimEventPayloadV1::CellTransfer(zero_bond));

    let mut same_cell = sample_transfer(0);
    same_cell.target_cell = same_cell.source_cell;
    assert_rejects_payload(SimEventPayloadV1::CellTransfer(same_cell));

    let mut zero_source = sample_transfer(0);
    zero_source.source_cell = 0;
    assert_rejects_payload(SimEventPayloadV1::CellTransfer(zero_source));
}

#[test]
fn transmission_fire_plasticity_and_signal_validation_is_strict() {
    // Impulse preserves signed amplitudes and rejects zero ids/bonds.
    for amplitude in [i64::from(i32::MIN), -1, 0, 1, i64::from(i32::MAX)] {
        let payload = SimEventPayloadV1::TransmissionImpulse(sample_impulse(amplitude));
        let bytes = batch_bytes(vec![event(1, payload.clone())]);
        assert_eq!(
            SimEventBatchV1::decode(&bytes).unwrap().events[0].payload,
            payload
        );
    }
    let mut zero_bond = sample_impulse(1);
    zero_bond.bond_id = 0;
    assert_rejects_payload(SimEventPayloadV1::TransmissionImpulse(zero_bond));
    let mut same_cell = sample_impulse(1);
    same_cell.target_cell = same_cell.source_cell;
    assert_rejects_payload(SimEventPayloadV1::TransmissionImpulse(same_cell));

    // Fire invariant: threshold must be reached and remainder is non-negative.
    let mut below_threshold = sample_fire();
    below_threshold.potential_before_raw = below_threshold.threshold_raw - 1;
    assert_rejects_payload(SimEventPayloadV1::TransmissionFire(below_threshold));
    let mut negative_after = sample_fire();
    negative_after.potential_after_raw = -1;
    assert_rejects_payload(SimEventPayloadV1::TransmissionFire(negative_after));
    let mut too_large_after = sample_fire();
    too_large_after.potential_after_raw =
        too_large_after.potential_before_raw - too_large_after.threshold_raw + 1;
    assert_rejects_payload(SimEventPayloadV1::TransmissionFire(too_large_after));
    let mut zero_threshold = sample_fire();
    zero_threshold.threshold_raw = 0;
    zero_threshold.potential_before_raw = 1;
    zero_threshold.potential_after_raw = 1;
    assert_rejects_payload(SimEventPayloadV1::TransmissionFire(zero_threshold));
    let mut zero_cell = sample_fire();
    zero_cell.cell_id = 0;
    assert_rejects_payload(SimEventPayloadV1::TransmissionFire(zero_cell));

    // Plasticity: weight must change in the declared direction and energy is
    // non-negative. Weakening roundtrips too.
    let weakened = TransmissionPlasticityEventV1 {
        strengthened: false,
        new_weight_raw: 49_152,
        ..sample_plasticity()
    };
    let bytes = batch_bytes(vec![event(
        1,
        SimEventPayloadV1::TransmissionPlasticity(weakened),
    )]);
    assert_eq!(
        SimEventBatchV1::decode(&bytes).unwrap().events[0].payload,
        SimEventPayloadV1::TransmissionPlasticity(weakened)
    );
    let mut wrong_flag = sample_plasticity();
    wrong_flag.strengthened = false;
    assert_rejects_payload(SimEventPayloadV1::TransmissionPlasticity(wrong_flag));
    let mut unchanged = sample_plasticity();
    unchanged.new_weight_raw = unchanged.old_weight_raw;
    unchanged.strengthened = false;
    assert_rejects_payload(SimEventPayloadV1::TransmissionPlasticity(unchanged));
    let mut negative_energy = sample_plasticity();
    negative_energy.energy_spent_raw = -1;
    assert_rejects_payload(SimEventPayloadV1::TransmissionPlasticity(negative_energy));
    let mut zero_bond = sample_plasticity();
    zero_bond.bond_id = 0;
    assert_rejects_payload(SimEventPayloadV1::TransmissionPlasticity(zero_bond));

    // SignalEmit channel is 0..=15 and strength is positive.
    let bytes = batch_bytes(vec![event(
        1,
        SimEventPayloadV1::SignalEmit(sample_signal(SIM_MAX_EVENT_SIGNAL_CHANNEL)),
    )]);
    assert_eq!(
        SimEventBatchV1::decode(&bytes).unwrap().events[0].payload,
        SimEventPayloadV1::SignalEmit(sample_signal(SIM_MAX_EVENT_SIGNAL_CHANNEL))
    );
    let mut bad_channel = sample_signal(0);
    bad_channel.channel = SIM_MAX_EVENT_SIGNAL_CHANNEL + 1;
    assert_rejects_payload(SimEventPayloadV1::SignalEmit(bad_channel));
    let mut zero_strength = sample_signal(0);
    zero_strength.strength_raw = 0;
    assert_rejects_payload(SimEventPayloadV1::SignalEmit(zero_strength));
    let mut zero_cell = sample_signal(0);
    zero_cell.cell_id = 0;
    assert_rejects_payload(SimEventPayloadV1::SignalEmit(zero_cell));
}

#[test]
fn vfx_events_mix_with_legacy_and_mutation_batch_in_canonical_order() {
    let events = vec![
        event(
            1,
            SimEventPayloadV1::StateChanged(StateChangedEventV1 {
                state: SimState::Running,
                revision: 4,
            }),
        ),
        event(
            2,
            SimEventPayloadV1::CellAttack(sample_attack(AttackKindV1::Digest)),
        ),
        event(
            3,
            SimEventPayloadV1::CellDamage(sample_damage(DamageKindV1::Photo)),
        ),
        event(4, SimEventPayloadV1::SignalEmit(sample_signal(0))),
    ];
    let bytes = batch_bytes(events.clone());
    assert_eq!(SimEventBatchV1::decode(&bytes).unwrap().events, events);
    let mut trailing = bytes;
    trailing.push(1);
    assert_eq!(
        SimEventBatchV1::decode(&trailing).unwrap_err(),
        ProtocolError::TrailingBytes(1)
    );
}

#[test]
fn legacy_v1_v2_event_batch_bytes_match_golden_fixtures() {
    use std::fs;
    use std::path::PathBuf;

    let v1_events = vec![
        event(
            1,
            SimEventPayloadV1::StateChanged(StateChangedEventV1 {
                state: SimState::Running,
                revision: 4,
            }),
        ),
        event(
            2,
            SimEventPayloadV1::CellBorn(CellBornEventV1 {
                cell_id: 30,
                parent_cell_id: Some(10),
                genome: GenomeRefV1::new(1, vitagene_protocol::Digest::from_bytes([0x22; 32])),
                birth_depth: 1,
                x_q16_16: 65_536,
                y_q16_16: -65_536,
            }),
        ),
        event(
            3,
            SimEventPayloadV1::CellDied(CellDiedEventV1 {
                cell_id: 20,
                cause_code: 2,
                age_ticks: 10,
                returned_matter_raw: 1_024,
            }),
        ),
        event(
            4,
            SimEventPayloadV1::FrameGap(FrameGapEventV1 {
                subscription_id: SubscriptionId(7),
                last_frame_id: 11,
                next_available_frame_id: 15,
            }),
        ),
    ];
    let v2_events = vec![event(
        1,
        SimEventPayloadV1::Mutation(MutationEventV2 {
            lineage_event_id: 1,
            mutation_kind: MutationKindV2::Point,
            cell_id: 20,
            parent_cell_id: Some(10),
            genome: GenomeRefV1::new(1, vitagene_protocol::Digest::from_bytes([0xAA; 32])),
            parent_genomes: vec![GenomeRefV1::new(
                1,
                vitagene_protocol::Digest::from_bytes([0x11; 32]),
            )],
            lineage_id: 2,
            birth_depth: 1,
        }),
    )];
    let v1_bytes = batch_bytes(v1_events.clone());
    let v2_bytes = batch_bytes(v2_events.clone());
    assert_eq!(&v1_bytes[6..8], &SIM_EVENT_SCHEMA_VERSION_V1.to_le_bytes());
    assert_eq!(&v2_bytes[6..8], &SIM_EVENT_SCHEMA_VERSION_V2.to_le_bytes());
    assert_eq!(
        SimEventBatchV1::decode(&v1_bytes).unwrap().events,
        v1_events
    );
    assert_eq!(
        SimEventBatchV1::decode(&v2_bytes).unwrap().events,
        v2_events
    );

    // VFX schema v3 is additive: these legacy canonical byte streams must stay
    // byte-for-byte unchanged. Regenerate intentionally with
    // UPDATE_VITAGENE_GOLDENS=1 cargo test -p vitagene-protocol --test vfx_event_extension.
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures");
    let update = std::env::var_os("UPDATE_VITAGENE_GOLDENS").is_some();
    for (name, bytes) in [
        ("legacy_event_batch_v1.bin", v1_bytes),
        ("legacy_event_batch_v2.bin", v2_bytes),
    ] {
        let path = dir.join(name);
        if update {
            fs::create_dir_all(&dir).expect("create fixture directory");
            fs::write(&path, &bytes).expect("write legacy event fixture");
        } else {
            let expected = fs::read(&path).unwrap_or_else(|error| {
                panic!(
                    "missing legacy event fixture {}: {error}; run UPDATE_VITAGENE_GOLDENS=1 cargo test -p vitagene-protocol --test vfx_event_extension",
                    path.display()
                )
            });
            assert_eq!(
                bytes, expected,
                "legacy event bytes changed for {name}; v1/v2 encoding must stay additive"
            );
        }
    }
}

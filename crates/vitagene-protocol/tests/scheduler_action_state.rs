//! VIT-33 scheduler action-state extension (v8): action queue envelopes carry
//! phase/ordinal/reservation provenance and the additive scheduler extension
//! persists commit phase, next tick, reservation ledger counters and active
//! reservations next to all prior optional sections.
use std::collections::BTreeMap;
use vitagene_protocol::snapshot_v2::{
    ReservationV2, SchedulerActionStateV2, SchedulerConjugationV2, SchedulerDifferentiationV2,
    SchedulerStateV2, WorldSnapshotV2,
};

fn sample_action_state() -> SchedulerActionStateV2 {
    SchedulerActionStateV2 {
        phase: 3,
        next_tick: 1,
        next_reservation_id: 9,
        settled_reservations: 3,
        released_reservations: 2,
        reservations: vec![
            ReservationV2 {
                id: 1,
                tick: 0,
                phase: 3,
                source_cell: 1,
                action_ordinal: 0,
                kind: 0,
                target_cell: None,
                channel: None,
                amount_raw: 64,
            },
            ReservationV2 {
                id: 2,
                tick: 0,
                phase: 3,
                source_cell: 1,
                action_ordinal: 1,
                kind: 1,
                target_cell: None,
                channel: Some(1),
                amount_raw: 10,
            },
            ReservationV2 {
                id: 3,
                tick: 0,
                phase: 3,
                source_cell: 1,
                action_ordinal: 1,
                kind: 2,
                target_cell: Some(2),
                channel: Some(1),
                amount_raw: 10,
            },
            ReservationV2 {
                id: 4,
                tick: 0,
                phase: 3,
                source_cell: 1,
                action_ordinal: 2,
                kind: 4,
                target_cell: Some(2),
                channel: None,
                amount_raw: 1,
            },
            ReservationV2 {
                id: 5,
                tick: 0,
                phase: 3,
                source_cell: 2,
                action_ordinal: 3,
                kind: 5,
                target_cell: None,
                channel: None,
                amount_raw: 1,
            },
            ReservationV2 {
                id: 6,
                tick: 0,
                phase: 3,
                source_cell: 3,
                action_ordinal: 4,
                kind: 6,
                target_cell: Some(4),
                channel: None,
                amount_raw: 128,
            },
            ReservationV2 {
                id: 7,
                tick: 0,
                phase: 3,
                source_cell: 4,
                action_ordinal: 5,
                kind: 7,
                target_cell: None,
                channel: None,
                amount_raw: 32,
            },
        ],
    }
}

#[test]
fn action_state_v8_is_additive_and_roundtrips_with_prior_extensions() {
    let mut snapshot = WorldSnapshotV2::fixture_v2();
    assert!(snapshot.scheduler.action_state.is_none());
    let base = snapshot.scheduler.encode_payload().unwrap();
    snapshot.scheduler.conjugation = Some(SchedulerConjugationV2 {
        conjugation_crossovers: 1,
        conjugation_energy_spent_raw: 256,
    });
    snapshot.scheduler.differentiation = Some(SchedulerDifferentiationV2 {
        epigenome_inheritance_events: 2,
        epigenome_inheritance_marks: 6,
        epigenome_inheritance_energy_spent_raw: 512,
        oriented_divisions: 1,
    });
    snapshot.scheduler.action_state = Some(sample_action_state());
    let payload = snapshot.scheduler.encode_payload().unwrap();
    assert_eq!(&payload[..base.len()], &base[..]);
    assert_eq!(payload[base.len()], 8);
    assert_eq!(
        SchedulerStateV2::decode_payload(&payload).unwrap(),
        snapshot.scheduler
    );
    let sections = snapshot.encode_sections().unwrap();
    let manifest = snapshot
        .build_manifest(
            &sections,
            vitagene_protocol::fixture_manifest_params_v2(
                vitagene_protocol::BranchId::from_u128(1),
                None,
            ),
        )
        .unwrap();
    let payloads: BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
        .iter()
        .map(|section| {
            (
                (section.kind.as_u16(), section.logical_key.clone()),
                section.canonical_payload.clone(),
            )
        })
        .collect();
    let restored = WorldSnapshotV2::from_manifest_sections(&manifest, &payloads).unwrap();
    assert_eq!(restored, snapshot);
    assert_eq!(restored.state_hash().unwrap(), manifest.state_hash);
}

#[test]
fn legacy_scheduler_payload_without_action_state_still_decodes() {
    let snapshot = WorldSnapshotV2::fixture_v2();
    let payload = snapshot.scheduler.encode_payload().unwrap();
    let decoded = SchedulerStateV2::decode_payload(&payload).unwrap();
    assert_eq!(decoded, snapshot.scheduler);
    assert!(decoded.action_state.is_none());
}

#[test]
fn action_state_v8_rejects_malformed_reservations_and_state() {
    let base = WorldSnapshotV2::fixture_v2();
    let mut bad = base.clone();
    let mut state = sample_action_state();
    state.next_tick = 2;
    bad.scheduler.action_state = Some(state);
    assert!(bad.scheduler.encode_payload().is_err());

    for mutate in [
        |state: &mut SchedulerActionStateV2| state.next_reservation_id = 0,
        |state: &mut SchedulerActionStateV2| state.reservations.swap(0, 6),
        |state: &mut SchedulerActionStateV2| state.reservations[0].amount_raw = -1,
        |state: &mut SchedulerActionStateV2| state.reservations[0].kind = 99,
        |state: &mut SchedulerActionStateV2| state.reservations[1].channel = Some(6),
        |state: &mut SchedulerActionStateV2| state.reservations[3].target_cell = None,
        |state: &mut SchedulerActionStateV2| state.reservations[5].phase = 4,
        |state: &mut SchedulerActionStateV2| state.reservations[6].id = 9,
        |state: &mut SchedulerActionStateV2| state.phase = 4,
    ] {
        let mut candidate = base.clone();
        let mut state = sample_action_state();
        mutate(&mut state);
        candidate.scheduler.action_state = Some(state);
        assert!(candidate.scheduler.encode_payload().is_err());
    }
}

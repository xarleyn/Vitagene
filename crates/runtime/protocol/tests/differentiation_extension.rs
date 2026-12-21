//! VIT-110 / ADR-0019 additive snapshot protocol extensions v7/v8.

use std::collections::BTreeMap;

use vitagene_protocol::snapshot_v2::{
    ConjugationConfigV2, DifferentiationConfigV2, SchedulerConjugationV2,
    SchedulerDifferentiationV2, SchedulerStateV2, WorldConfigV2, WorldSnapshotV2,
};

#[test]
fn differentiation_config_v8_and_scheduler_v7_roundtrip_canonically() {
    let mut snapshot = WorldSnapshotV2::fixture_v2();
    assert!(snapshot.world_config.differentiation.is_none());
    assert!(snapshot.scheduler.differentiation.is_none());
    let base_config = snapshot.world_config.encode_payload().unwrap();
    let base_scheduler = snapshot.scheduler.encode_payload().unwrap();

    snapshot.world_config.differentiation = Some(DifferentiationConfigV2 {
        epigenome_inheritance: 2,
        oriented_division: true,
        inheritance_cost_per_mark_raw: 512,
        division_energy_child_share_q16: 40_960,
        division_matter_child_share_q16: 24_576,
    });
    snapshot.scheduler.differentiation = Some(SchedulerDifferentiationV2 {
        epigenome_inheritance_events: 3,
        epigenome_inheritance_marks: 12,
        epigenome_inheritance_energy_spent_raw: 6_144,
        oriented_divisions: 2,
    });

    let config_payload = snapshot.world_config.encode_payload().unwrap();
    let scheduler_payload = snapshot.scheduler.encode_payload().unwrap();
    assert_eq!(&config_payload[..base_config.len()], &base_config[..]);
    assert_eq!(
        &scheduler_payload[..base_scheduler.len()],
        &base_scheduler[..]
    );
    assert_eq!(config_payload[base_config.len()], 8);
    assert_eq!(scheduler_payload[base_scheduler.len()], 7);
    assert_eq!(
        WorldConfigV2::decode_payload(&config_payload).unwrap(),
        snapshot.world_config
    );
    assert_eq!(
        SchedulerStateV2::decode_payload(&scheduler_payload).unwrap(),
        snapshot.scheduler
    );

    // Canonical sections/manifest state hash include the extension bytes.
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
        .map(|s| {
            (
                (s.kind.as_u16(), s.logical_key.clone()),
                s.canonical_payload.clone(),
            )
        })
        .collect();
    let restored = WorldSnapshotV2::from_manifest_sections(&manifest, &payloads).unwrap();
    assert_eq!(restored, snapshot);
    assert_eq!(restored.state_hash().unwrap(), manifest.state_hash);
}

#[test]
fn differentiation_v8_preserves_optional_fidelity_conjugation_and_rejects_bad_values() {
    let mut snapshot = WorldSnapshotV2::fixture_v2();
    snapshot.world_config.offspring.fidelity_cost_per_full_raw = Some(768);
    snapshot.world_config.conjugation = Some(ConjugationConfigV2 {
        enabled: true,
        crossover_cost_raw: 1_024,
    });
    snapshot.scheduler.conjugation = Some(SchedulerConjugationV2 {
        conjugation_crossovers: 2,
        conjugation_energy_spent_raw: 2_048,
    });
    snapshot.world_config.differentiation = Some(DifferentiationConfigV2 {
        epigenome_inheritance: 1,
        oriented_division: true,
        inheritance_cost_per_mark_raw: 256,
        division_energy_child_share_q16: 32_768,
        division_matter_child_share_q16: 32_768,
    });
    snapshot.scheduler.differentiation = Some(SchedulerDifferentiationV2 {
        epigenome_inheritance_events: 1,
        epigenome_inheritance_marks: 4,
        epigenome_inheritance_energy_spent_raw: 1_024,
        oriented_divisions: 1,
    });
    let config_bytes = snapshot.world_config.encode_payload().unwrap();
    assert_eq!(
        WorldConfigV2::decode_payload(&config_bytes).unwrap(),
        snapshot.world_config
    );
    let scheduler_bytes = snapshot.scheduler.encode_payload().unwrap();
    assert_eq!(
        SchedulerStateV2::decode_payload(&scheduler_bytes).unwrap(),
        snapshot.scheduler
    );

    let mut bad_mode = snapshot.world_config.clone();
    bad_mode
        .differentiation
        .as_mut()
        .unwrap()
        .epigenome_inheritance = 3;
    assert!(bad_mode.encode_payload().is_err());

    let mut bad_share = snapshot.world_config.clone();
    bad_share
        .differentiation
        .as_mut()
        .unwrap()
        .division_energy_child_share_q16 = 65_537;
    assert!(bad_share.encode_payload().is_err());

    let mut bad_cost = snapshot.world_config.clone();
    bad_cost
        .differentiation
        .as_mut()
        .unwrap()
        .inheritance_cost_per_mark_raw = -1;
    assert!(bad_cost.encode_payload().is_err());

    let mut bad_scheduler = snapshot.scheduler.clone();
    bad_scheduler
        .differentiation
        .as_mut()
        .unwrap()
        .epigenome_inheritance_energy_spent_raw = -1;
    assert!(bad_scheduler.encode_payload().is_err());
}

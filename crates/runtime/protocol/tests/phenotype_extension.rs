//! VIT-87 additive snapshot v2 phenotype/envelope extensions (config v9,
//! scheduler v9): roundtrip, additive byte compatibility and validation.

use std::collections::BTreeMap;

use vitagene_protocol::snapshot_v2::{
    CellEnvelopeStateV2, PhenotypeMechanicsConfigV2, SchedulerPhenotypeV2, SchedulerStateV2,
    WorldConfigV2, WorldSnapshotV2,
};
use vitagene_protocol::{BranchId, fixture_manifest_params_v2};

fn phenotype_config() -> PhenotypeMechanicsConfigV2 {
    PhenotypeMechanicsConfigV2 {
        version: 1,
        envelope_full_mass_q_raw: 4 * 65_536,
        envelope_build_rate_q16: 4_096,
        envelope_build_energy_per_full_raw: 64 * 256,
        envelope_maint_linear_raw: 2 * 256,
        envelope_maint_quadratic_raw: 6 * 256,
        envelope_decay_rate_q16: 1_024,
        envelope_protect_k_q16: 22_938,
        envelope_diffusion_penalty_k_q16: 26_214,
        pigment_warm_maint_raw: 256,
        pigment_cool_maint_raw: 256,
        pigment_dark_maint_raw: 256,
        pigment_warm_antenna_gain_q16: 32_768,
        pigment_dark_shade_q16: 9_830,
        pigment_dark_protect_k_q16: 16_384,
        pigment_cool_protect_k_q16: 16_384,
        photo_safe_threshold_q16: 65_536,
        photo_damage_per_excess_raw: 16_384,
    }
}

fn scheduler_phenotype() -> SchedulerPhenotypeV2 {
    SchedulerPhenotypeV2 {
        envelope_build_energy_spent_raw: 1_024,
        envelope_maint_paid_raw: 640,
        envelope_maint_unpaid_ticks: 2,
        envelope_thickness_degraded_q16: 2_048,
        envelope_repair_energy_spent_raw: 38,
        pigment_maint_paid_raw: 0,
        pigment_maint_unpaid_ticks: 0,
        photodamage_applied_raw: 0,
        toxin_damage_applied_raw: 0,
        puncture_attempts: 0,
        puncture_damage_applied_raw: 0,
        digest_damage_applied_raw: 0,
        cells: vec![
            CellEnvelopeStateV2 {
                cell_id: 1,
                envelope_q16: 16_384,
                envelope_integrity_q16: 65_536,
                phenotype_maintained: true,
            },
            CellEnvelopeStateV2 {
                cell_id: 2,
                envelope_q16: 32_768,
                envelope_integrity_q16: 60_000,
                phenotype_maintained: false,
            },
        ],
    }
}

#[test]
fn phenotype_config_extension_v9_is_additive_and_roundtrips() {
    let fixture = WorldSnapshotV2::fixture_v2();
    let base_config = fixture.world_config.clone();
    assert!(base_config.phenotype.is_none());
    let base_payload = base_config.encode_payload().unwrap();
    assert_eq!(
        WorldConfigV2::decode_payload(&base_payload).unwrap(),
        base_config
    );

    let mut config = base_config.clone();
    config.phenotype = Some(phenotype_config());
    let payload = config.encode_payload().unwrap();
    assert_eq!(&payload[..base_payload.len()], &base_payload[..]);
    assert_eq!(payload[base_payload.len()], 9);
    assert_eq!(WorldConfigV2::decode_payload(&payload).unwrap(), config);

    let mut bad = config.clone();
    bad.phenotype.as_mut().unwrap().version = 2;
    assert!(bad.encode_payload().is_err());
    let mut bad = config.clone();
    bad.phenotype.as_mut().unwrap().envelope_protect_k_q16 = 0;
    assert!(bad.encode_payload().is_err());
    let mut bad = config.clone();
    bad.phenotype
        .as_mut()
        .unwrap()
        .envelope_diffusion_penalty_k_q16 = 65_536;
    assert!(bad.encode_payload().is_err());
    let mut bad = config.clone();
    bad.phenotype.as_mut().unwrap().envelope_build_rate_q16 = -1;
    assert!(bad.encode_payload().is_err());
}

#[test]
fn phenotype_config_extension_v10_pigment_fields_roundtrip_and_validate() {
    let fixture = WorldSnapshotV2::fixture_v2();
    let base_payload = fixture.world_config.encode_payload().unwrap();
    let mut config = fixture.world_config.clone();
    let mut phenotype = phenotype_config();
    phenotype.photo_safe_threshold_q16 = 49_152;
    phenotype.pigment_dark_protect_k_q16 = 20_000;
    config.phenotype = Some(phenotype);
    let payload = config.encode_payload().unwrap();
    assert_eq!(&payload[..base_payload.len()], &base_payload[..]);
    assert_eq!(payload[base_payload.len()], 10);
    assert_eq!(WorldConfigV2::decode_payload(&payload).unwrap(), config);

    for mutate in [
        |p: &mut PhenotypeMechanicsConfigV2| p.pigment_warm_maint_raw = -1,
        |p: &mut PhenotypeMechanicsConfigV2| p.pigment_dark_protect_k_q16 = 0,
        |p: &mut PhenotypeMechanicsConfigV2| p.pigment_cool_protect_k_q16 = 0,
        |p: &mut PhenotypeMechanicsConfigV2| p.photo_safe_threshold_q16 = 65_537,
        |p: &mut PhenotypeMechanicsConfigV2| p.photo_damage_per_excess_raw = -1,
    ] {
        let mut bad = config.clone();
        mutate(bad.phenotype.as_mut().unwrap());
        assert!(bad.encode_payload().is_err());
    }
}

#[test]
fn scheduler_phenotype_extension_v9_is_additive_and_roundtrips() {
    let fixture = WorldSnapshotV2::fixture_v2();
    let base_scheduler = fixture.scheduler.clone();
    assert!(base_scheduler.phenotype.is_none());
    let base_payload = base_scheduler.encode_payload().unwrap();
    assert_eq!(
        SchedulerStateV2::decode_payload(&base_payload).unwrap(),
        base_scheduler
    );

    let mut scheduler = base_scheduler.clone();
    scheduler.phenotype = Some(scheduler_phenotype());
    let payload = scheduler.encode_payload().unwrap();
    assert_eq!(&payload[..base_payload.len()], &base_payload[..]);
    assert_eq!(payload[base_payload.len()], 9);
    assert_eq!(
        SchedulerStateV2::decode_payload(&payload).unwrap(),
        scheduler
    );

    let mut bad = scheduler.clone();
    bad.phenotype
        .as_mut()
        .unwrap()
        .envelope_build_energy_spent_raw = -1;
    assert!(bad.encode_payload().is_err());
    let mut bad = scheduler.clone();
    bad.phenotype.as_mut().unwrap().cells[0].envelope_q16 = 65_537;
    assert!(bad.encode_payload().is_err());
    let mut bad = scheduler.clone();
    bad.phenotype.as_mut().unwrap().cells[1].cell_id = 1;
    assert!(bad.encode_payload().is_err());
    let mut bad = scheduler;
    bad.phenotype.as_mut().unwrap().cells[0].envelope_integrity_q16 = -1;
    assert!(bad.encode_payload().is_err());
}

#[test]
fn phenotype_extension_v11_extended_counters_roundtrips() {
    let fixture = WorldSnapshotV2::fixture_v2();
    let mut scheduler = fixture.scheduler.clone();
    let mut phenotype = scheduler_phenotype();
    phenotype.pigment_maint_paid_raw = 320;
    phenotype.toxin_damage_applied_raw = 4096;
    phenotype.puncture_attempts = 1;
    scheduler.phenotype = Some(phenotype);
    scheduler.careers = Some(vitagene_protocol::career::CareerSnapshotV1 {
        capacity: 4,
        evicted: 0,
        live: Vec::new(),
        archived: Vec::new(),
    });
    let payload = scheduler.encode_payload().unwrap();
    assert_eq!(
        payload[fixture.scheduler.encode_payload().unwrap().len()],
        11
    );
    assert_eq!(
        SchedulerStateV2::decode_payload(&payload).unwrap(),
        scheduler
    );
}

#[test]
fn phenotype_extension_v9_snapshot_manifest_roundtrip_changes_hash() {
    let base = WorldSnapshotV2::fixture_v2();
    let base_hash = base.state_hash().unwrap();
    let mut snapshot = base.clone();
    snapshot.world_config.phenotype = Some(phenotype_config());
    snapshot.scheduler.phenotype = Some(scheduler_phenotype());
    assert_ne!(snapshot.state_hash().unwrap(), base_hash);
    let sections = snapshot.encode_sections().unwrap();
    let manifest = snapshot
        .build_manifest(
            &sections,
            fixture_manifest_params_v2(BranchId::from_u128(1), None),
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
    // The legacy fixture without the extension still decodes byte-identically.
    let legacy_sections = base.encode_sections().unwrap();
    let legacy_manifest = base
        .build_manifest(
            &legacy_sections,
            fixture_manifest_params_v2(BranchId::from_u128(1), None),
        )
        .unwrap();
    let legacy_payloads: BTreeMap<(u16, Vec<u8>), Vec<u8>> = legacy_sections
        .iter()
        .map(|section| {
            (
                (section.kind.as_u16(), section.logical_key.clone()),
                section.canonical_payload.clone(),
            )
        })
        .collect();
    let legacy_restored =
        WorldSnapshotV2::from_manifest_sections(&legacy_manifest, &legacy_payloads).unwrap();
    assert_eq!(legacy_restored, base);
    assert_eq!(legacy_restored.state_hash().unwrap(), base_hash);
}

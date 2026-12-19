//! VIT-157 / ADR-0026 additive world-config extension v11: kin recognition
//! configuration, default fallback and validation.

use vitagene_protocol::snapshot_v2::{
    KinRecognitionConfigV2, PhenotypeMechanicsConfigV2, V2_DEFAULT_KIN_MUTATION_PROBABILITY_PPM,
    V2_DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16, WorldConfigV2, WorldSnapshotV2,
};

fn non_default_kin() -> KinRecognitionConfigV2 {
    KinRecognitionConfigV2 {
        relatedness_threshold_q16: 16_384,
        mutation_probability_ppm: 25_000,
    }
}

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
        photo_safe_threshold_q16: 49_152,
        photo_damage_per_excess_raw: 16_384,
    }
}

#[test]
fn kin_config_extension_v11_is_additive_and_roundtrips() {
    let fixture = WorldSnapshotV2::fixture_v2();
    let base_config = fixture.world_config.clone();
    assert!(base_config.kin.is_none());
    assert_eq!(
        KinRecognitionConfigV2::default(),
        KinRecognitionConfigV2 {
            relatedness_threshold_q16: V2_DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16,
            mutation_probability_ppm: V2_DEFAULT_KIN_MUTATION_PROBABILITY_PPM,
        }
    );
    assert!(KinRecognitionConfigV2::default().is_default());
    let base_payload = base_config.encode_payload().unwrap();
    assert_eq!(
        WorldConfigV2::decode_payload(&base_payload).unwrap(),
        base_config
    );

    let mut config = base_config.clone();
    config.kin = Some(non_default_kin());
    let payload = config.encode_payload().unwrap();
    assert_eq!(&payload[..base_payload.len()], &base_payload[..]);
    assert_eq!(payload[base_payload.len()], 11);
    let decoded = WorldConfigV2::decode_payload(&payload).unwrap();
    assert_eq!(decoded, config);
    assert_eq!(decoded.kin, Some(non_default_kin()));
    assert!(!non_default_kin().is_default());

    // Non-default kin config changes the canonical config/ruleset bytes.
    assert_ne!(payload, base_payload);

    // A world-config value with only one field non-default roundtrips too.
    let mut threshold_only = base_config.clone();
    threshold_only.kin = Some(KinRecognitionConfigV2 {
        relatedness_threshold_q16: 49_152,
        mutation_probability_ppm: V2_DEFAULT_KIN_MUTATION_PROBABILITY_PPM,
    });
    let payload = threshold_only.encode_payload().unwrap();
    assert_eq!(
        WorldConfigV2::decode_payload(&payload).unwrap(),
        threshold_only
    );

    let mut ppm_only = base_config.clone();
    ppm_only.kin = Some(KinRecognitionConfigV2 {
        relatedness_threshold_q16: V2_DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16,
        mutation_probability_ppm: 0,
    });
    let payload = ppm_only.encode_payload().unwrap();
    assert_eq!(WorldConfigV2::decode_payload(&payload).unwrap(), ppm_only);
}

#[test]
fn kin_config_v11_validation_rejects_out_of_range_values() {
    let fixture = WorldSnapshotV2::fixture_v2();
    for threshold in [-1, 65_537, i32::MAX] {
        let mut config = fixture.world_config.clone();
        config.kin = Some(KinRecognitionConfigV2 {
            relatedness_threshold_q16: threshold,
            mutation_probability_ppm: 5_000,
        });
        assert!(config.encode_payload().is_err(), "threshold {threshold}");
    }
    for ppm in [1_000_001, u32::MAX] {
        let mut config = fixture.world_config.clone();
        config.kin = Some(KinRecognitionConfigV2 {
            relatedness_threshold_q16: 32_768,
            mutation_probability_ppm: ppm,
        });
        assert!(config.encode_payload().is_err(), "ppm {ppm}");
    }
    for threshold in [0, 32_768, 65_536] {
        for ppm in [0, 5_000, 1_000_000] {
            let mut config = fixture.world_config.clone();
            config.kin = Some(KinRecognitionConfigV2 {
                relatedness_threshold_q16: threshold,
                mutation_probability_ppm: ppm,
            });
            let payload = config.encode_payload().unwrap();
            assert_eq!(WorldConfigV2::decode_payload(&payload).unwrap(), config);
        }
    }
}

#[test]
fn kin_config_v11_composes_with_existing_sections_and_extended_phenotype() {
    let mut snapshot = WorldSnapshotV2::fixture_v2();
    snapshot.world_config.surface = Some(vitagene_protocol::snapshot_v2::SurfaceConfigV2 {
        surface_sensor_radius_raw: 2 * 65_536,
        compatibility_enabled: true,
        attach_min_similarity_raw: 32_768,
        exchange_min_similarity_raw: 32_768,
        puncture_min_similarity_raw: 32_768,
        digest_min_similarity_raw: 32_768,
    });
    snapshot.world_config.offspring.fidelity_cost_per_full_raw = Some(12_345);
    snapshot.world_config.conjugation = Some(vitagene_protocol::snapshot_v2::ConjugationConfigV2 {
        enabled: true,
        crossover_cost_raw: 256,
    });
    snapshot.world_config.differentiation =
        Some(vitagene_protocol::snapshot_v2::DifferentiationConfigV2 {
            epigenome_inheritance: 2,
            oriented_division: true,
            inheritance_cost_per_mark_raw: 256,
            division_energy_child_share_q16: 32_768,
            division_matter_child_share_q16: 32_768,
        });
    snapshot.world_config.phenotype = Some(phenotype_config());
    snapshot.world_config.kin = Some(non_default_kin());

    let payload = snapshot.world_config.encode_payload().unwrap();
    assert_eq!(
        WorldConfigV2::decode_payload(&payload).unwrap(),
        snapshot.world_config
    );

    // The same configuration without the kin section stays on v10 and its
    // decoded kin fallback is None (legacy defaults).
    let mut without_kin = snapshot.world_config.clone();
    without_kin.kin = None;
    let legacy_payload = without_kin.encode_payload().unwrap();
    let base = WorldSnapshotV2::fixture_v2()
        .world_config
        .encode_payload()
        .unwrap();
    assert_eq!(legacy_payload[base.len()], 10);
    let decoded = WorldConfigV2::decode_payload(&legacy_payload).unwrap();
    assert_eq!(decoded, without_kin);
    assert!(decoded.kin.is_none());

    // Snapshot hash includes the v11 payload when kin is non-default and the
    // snapshot roundtrips through manifest sections.
    let base_snapshot = WorldSnapshotV2::fixture_v2();
    assert_ne!(
        snapshot.state_hash().unwrap(),
        base_snapshot.state_hash().unwrap()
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
    let payloads: std::collections::BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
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
    assert_eq!(restored.world_config.kin, Some(non_default_kin()));
}

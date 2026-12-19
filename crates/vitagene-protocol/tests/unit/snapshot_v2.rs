use super::*;

#[test]
fn fixture_v2_roundtrips_through_manifest_and_payloads() {
    let snapshot = WorldSnapshotV2::fixture_v2();
    let sections = snapshot.encode_sections().unwrap();
    assert_eq!(sections.len(), 12);
    assert!(sections.iter().all(|s| s.schema_version == 2));
    let manifest = snapshot
        .build_manifest(
            &sections,
            fixture_manifest_params_v2(crate::ids::BranchId::from_u128(1), None),
        )
        .unwrap();
    assert_eq!(manifest.snapshot_schema_version, 2);
    assert_eq!(manifest.state_hash, snapshot.state_hash().unwrap());
    manifest.verify_state_hash().unwrap();
    let bytes = manifest.encode_payload().unwrap();
    let decoded = ManifestV1::decode_payload(&bytes).unwrap();
    assert_eq!(decoded, manifest);

    let payloads: std::collections::BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
        .iter()
        .map(|s| {
            (
                (s.kind.as_u16(), s.logical_key.clone()),
                s.canonical_payload.clone(),
            )
        })
        .collect();
    let restored = WorldSnapshotV2::from_manifest_sections(&decoded, &payloads).unwrap();
    assert_eq!(restored, snapshot);
    assert_eq!(
        restored.state_hash().unwrap(),
        snapshot.state_hash().unwrap()
    );
}

#[test]
fn v2_payloads_reject_truncation_trailing_bytes_and_wrong_version() {
    let snapshot = WorldSnapshotV2::fixture_v2();
    let sections = snapshot.encode_sections().unwrap();
    for section in &sections {
        let payload = &section.canonical_payload;
        for cut in [0, 1, payload.len() / 2, payload.len() - 1] {
            if cut >= payload.len() {
                continue;
            }
            let result = match section.kind {
                ObjectKind::WorldConfig => {
                    WorldConfigV2::decode_payload(&payload[..cut]).map(|_| ())
                }
                ObjectKind::SchedulerState => {
                    SchedulerStateV2::decode_payload(&payload[..cut]).map(|_| ())
                }
                ObjectKind::CellPage => CellPageV2::decode_payload(&payload[..cut]).map(|_| ()),
                ObjectKind::VmPage => VmPageV2::decode_payload(&payload[..cut]).map(|_| ()),
                ObjectKind::BondPage => BondPageV2::decode_payload(&payload[..cut]).map(|_| ()),
                ObjectKind::FieldTile => FieldStateV2::decode_payload(&payload[..cut]).map(|_| ()),
                ObjectKind::Genome => GenomeStoreV2::decode_payload(&payload[..cut]).map(|_| ()),
                ObjectKind::RngState => RngStateV2::decode_payload(&payload[..cut]).map(|_| ()),
                ObjectKind::LineageSegment => {
                    LineageStateV2::decode_payload(&payload[..cut]).map(|_| ())
                }
                ObjectKind::PhysicsState => {
                    PhysicsStateV2::decode_payload(&payload[..cut]).map(|_| ())
                }
                ObjectKind::EvolutionState => {
                    OrganismStateV2::decode_payload(&payload[..cut]).map(|_| ())
                }
                ObjectKind::JournalSegment => {
                    ReplayStateV2::decode_payload(&payload[..cut]).map(|_| ())
                }
                other => panic!("unexpected fixture section kind {other}"),
            };
            assert!(result.is_err(), "truncated v2 payload should fail");
        }
        let mut extended = payload.clone();
        extended.push(0);
        let result = match section.kind {
            ObjectKind::WorldConfig => WorldConfigV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::SchedulerState => SchedulerStateV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::CellPage => CellPageV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::VmPage => VmPageV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::BondPage => BondPageV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::FieldTile => FieldStateV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::Genome => GenomeStoreV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::RngState => RngStateV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::LineageSegment => LineageStateV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::PhysicsState => PhysicsStateV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::EvolutionState => OrganismStateV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::JournalSegment => ReplayStateV2::decode_payload(&extended).map(|_| ()),
            other => panic!("unexpected fixture section kind {other}"),
        };
        assert_eq!(result.unwrap_err(), ProtocolError::TrailingBytes(1));

        let mut bad_version = payload.clone();
        bad_version[0..2].copy_from_slice(&1u16.to_le_bytes());
        assert!(matches!(
            WorldConfigV2::decode_payload(&bad_version),
            Err(ProtocolError::UnsupportedSnapshotSchemaVersion(1))
        ));
    }
}

#[test]
fn v2_state_hash_changes_with_state_and_is_order_independent() {
    let base = WorldSnapshotV2::fixture_v2();
    let hash = base.state_hash().unwrap();
    let mut changed = base.clone();
    changed.scheduler.tick = 7;
    changed.scheduler.sim_state_hash = Digest::from_bytes([0x99; 32]);
    assert_ne!(hash, changed.state_hash().unwrap());

    let mut sections = base.encode_sections().unwrap();
    sections.reverse();
    let params = fixture_manifest_params_v2(crate::ids::BranchId::from_u128(1), None);
    let m1 = base
        .build_manifest(&base.encode_sections().unwrap(), params.clone())
        .unwrap();
    let m2 = base.build_manifest(&sections, params).unwrap();
    assert_eq!(m1, m2);
}

#[test]
fn signaling_extension_and_extra_field_layers_roundtrip_canonically() {
    let mut snapshot = WorldSnapshotV2::fixture_v2();
    // Default fixture omits the additive signaling extension.
    assert!(snapshot.world_config.signaling.is_none());
    let mut emit_routes = vec![V2_UNMAPPED_SIGNAL_ID; V2_SIGNAL_ID_COUNT];
    emit_routes[0] = 0;
    emit_routes[1] = 1;
    let mut receive_slots = vec![V2_UNMAPPED_SIGNAL_ID; V2_SIGNAL_ID_COUNT];
    receive_slots[0] = 1;
    receive_slots[1] = 0;
    snapshot.world_config.signaling = Some(SignalingConfigV2 {
        channel_count: 2,
        channel_rates: vec![
            None,
            Some(SignalChannelRateV2 {
                diffusion_rate_raw: 16_384,
                decay_rate_raw: 32_768,
            }),
        ],
        emit_routes,
        receive_slots,
    });
    snapshot.fields.channels.push(FieldChannelBufferV2 {
        channel_index: V2_FIELD_CHANNEL_COUNT as u8,
        current_raw: vec![1, 2, 3, 4],
        next_raw: vec![5, 6, 7, 8],
    });
    snapshot.fields.chemistry_cumulative_sinks_raw.push(99);

    let sections = snapshot.encode_sections().unwrap();
    assert_eq!(sections.len(), 12);
    let manifest = snapshot
        .build_manifest(
            &sections,
            fixture_manifest_params_v2(crate::ids::BranchId::from_u128(1), None),
        )
        .unwrap();
    let payloads: std::collections::BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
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
    // Unknown extension version is rejected explicitly; legacy encoding is
    // exactly the prefix of the extended encoding plus the marker byte.
    let mut payload = snapshot.world_config.encode_payload().unwrap();
    let mut legacy = snapshot.world_config.clone();
    legacy.signaling = None;
    let legacy_payload = legacy.encode_payload().unwrap();
    let marker_offset = legacy_payload.len();
    assert_eq!(payload[marker_offset], 1);
    payload[marker_offset] = 9;
    assert!(WorldConfigV2::decode_payload(&payload).is_err());
    assert!(
        WorldConfigV2::decode_payload(&legacy.encode_payload().unwrap())
            .unwrap()
            .signaling
            .is_none()
    );
}

#[test]
fn v2_rejects_v1_manifest_snapshot_version() {
    let snapshot = crate::snapshot::WorldSnapshot::fixture_v1();
    let sections = snapshot.encode_sections().unwrap();
    let params = crate::snapshot::fixture_manifest_params(crate::ids::BranchId::from_u128(1), None);
    let manifest = snapshot.build_manifest(&sections, params).unwrap();
    let payloads = std::collections::BTreeMap::new();
    assert_eq!(
        WorldSnapshotV2::from_manifest_sections(&manifest, &payloads).unwrap_err(),
        ProtocolError::UnsupportedSnapshotSchemaVersion(1)
    );
}

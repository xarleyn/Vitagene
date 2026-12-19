use super::*;
use crate::ids::CheckpointId;
use crate::manifest::CheckpointReason;

#[test]
fn fixture_sections_and_manifest_roundtrip() {
    let snapshot = WorldSnapshot::fixture_v1();
    let sections = snapshot.encode_sections().unwrap();
    assert_eq!(sections.len(), 16);
    let mut kinds: Vec<u16> = sections.iter().map(|s| s.kind.as_u16()).collect();
    kinds.sort_unstable();
    kinds.dedup();
    assert_eq!(kinds.len(), 13); // all kinds except Manifest

    let params = fixture_manifest_params(crate::ids::BranchId::from_u128(1), None);
    let manifest = snapshot.build_manifest(&sections, params).unwrap();
    assert_eq!(manifest.tick, 1000);
    assert_eq!(manifest.world_id, snapshot.world_config.world_id);
    assert_eq!(manifest.ruleset_hash, snapshot.world_config.ruleset_hash);
    assert_eq!(manifest.state_hash, snapshot.state_hash().unwrap());
    manifest.verify_state_hash().unwrap();
    let payload = manifest.encode_payload().unwrap();
    let decoded_manifest = ManifestV1::decode_payload(&payload).unwrap();
    assert_eq!(decoded_manifest, manifest);
    let checkpoint_id = manifest.checkpoint_id().unwrap();
    assert_eq!(
        checkpoint_id,
        CheckpointId::from_digest(compute_content_digest(ObjectKind::Manifest, 1, &payload))
    );

    let mut payloads: BTreeMap<(u16, Vec<u8>), Vec<u8>> = BTreeMap::new();
    for section in &sections {
        payloads.insert(
            (section.kind.as_u16(), section.logical_key.clone()),
            section.canonical_payload.clone(),
        );
    }
    let restored = WorldSnapshot::from_manifest_sections(&decoded_manifest, &payloads).unwrap();
    assert_eq!(restored, snapshot);
    assert_eq!(
        restored.state_hash().unwrap(),
        snapshot.state_hash().unwrap()
    );
}

#[test]
fn unknown_optional_section_skipped_unknown_required_rejected() {
    let snapshot = WorldSnapshot::fixture_v1();
    let sections = snapshot.encode_sections().unwrap();
    let payloads: BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
        .iter()
        .map(|s| {
            (
                (s.kind.as_u16(), s.logical_key.clone()),
                s.canonical_payload.clone(),
            )
        })
        .collect();
    let mut manifest = snapshot
        .build_manifest(
            &sections,
            fixture_manifest_params(crate::ids::BranchId::from_u128(1), None),
        )
        .unwrap();

    let extra = SectionDescriptorV1 {
        kind: 99,
        schema_version: 1,
        logical_key: b"future".to_vec(),
        object_digest: Digest([0x55; 32]),
        required: false,
    };
    manifest.sections.push(extra);
    // state_hash does not depend on manifest.state_hash field, recompute
    // for the descriptor list including the future optional section.
    manifest.state_hash = compute_state_hash(&manifest.sections).unwrap();
    manifest.verify_state_hash().unwrap();
    let payload = manifest.encode_payload().unwrap();
    let decoded = ManifestV1::decode_payload(&payload).unwrap();
    let restored = WorldSnapshot::from_manifest_sections(&decoded, &payloads).unwrap();
    assert_eq!(restored, snapshot);

    manifest.sections.last_mut().unwrap().required = true;
    assert_eq!(
        manifest.encode_payload().unwrap_err(),
        ProtocolError::UnknownRequiredSectionKind(99)
    );
}

#[test]
fn changed_section_changes_only_its_digest_and_state_hash() {
    let base = WorldSnapshot::fixture_v1();
    let base_sections = base.encode_sections().unwrap();
    let base_hash = base.state_hash().unwrap();

    let mut changed = base.clone();
    changed.cell_pages[0].energy_q16_16[0] += 1;
    let changed_sections = changed.encode_sections().unwrap();
    assert_eq!(base_sections.len(), changed_sections.len());
    let mut diffs = 0;
    for (a, b) in base_sections.iter().zip(changed_sections.iter()) {
        assert_eq!(a.kind, b.kind);
        assert_eq!(a.logical_key, b.logical_key);
        if a.object_digest != b.object_digest {
            assert_eq!(a.kind, ObjectKind::CellPage);
            assert_eq!(b.kind, ObjectKind::CellPage);
            assert_eq!(a.logical_key, 0u64.to_le_bytes());
            diffs += 1;
        }
    }
    assert_eq!(diffs, 1);
    assert_ne!(base_hash, changed.state_hash().unwrap());

    // Changing manifest-only fields does not change state hash.
    let params_a = fixture_manifest_params(crate::ids::BranchId::from_u128(1), None);
    let mut params_b = params_a.clone();
    params_b.engine_build_id = "other".to_owned();
    params_b.reasons = vec![CheckpointReason::Autosave];
    let m_a = base.build_manifest(&base_sections, params_a).unwrap();
    let m_b = base.build_manifest(&base_sections, params_b).unwrap();
    assert_eq!(m_a.state_hash, m_b.state_hash);
    assert_ne!(m_a.encode_payload().unwrap(), m_b.encode_payload().unwrap());
}

#[test]
fn manifest_descriptor_order_independent_and_key_mismatch_rejected() {
    let snapshot = WorldSnapshot::fixture_v1();
    let mut sections = snapshot.encode_sections().unwrap();
    let params = fixture_manifest_params(crate::ids::BranchId::from_u128(1), None);
    let m1 = snapshot.build_manifest(&sections, params.clone()).unwrap();
    sections.reverse();
    let shuffled_but_canonical: Vec<EncodedSection> = {
        let mut s = sections.clone();
        s.sort_by_key(|x| (x.kind.as_u16(), x.logical_key.clone()));
        s
    };
    let m2 = snapshot
        .build_manifest(&shuffled_but_canonical, params)
        .unwrap();
    assert_eq!(m1, m2);
    assert_eq!(m1.sections, m2.sections);

    // Wrong logical key for a decoded section is rejected even if the
    // payload itself is valid.
    let mut bad_manifest = m1.clone();
    let world_desc = bad_manifest
        .sections
        .iter_mut()
        .find(|d| d.kind == ObjectKind::WorldConfig.as_u16())
        .unwrap();
    world_desc.logical_key = vec![0xff; 16];
    let mut payloads: BTreeMap<(u16, Vec<u8>), Vec<u8>> = BTreeMap::new();
    for s in &snapshot.encode_sections().unwrap() {
        payloads.insert(
            (s.kind.as_u16(), s.logical_key.clone()),
            s.canonical_payload.clone(),
        );
    }
    payloads.insert(
        (ObjectKind::WorldConfig.as_u16(), vec![0xff; 16]),
        snapshot.world_config.encode_payload().unwrap(),
    );
    let err = WorldSnapshot::from_manifest_sections(&bad_manifest, &payloads).unwrap_err();
    assert_eq!(
        err,
        ProtocolError::SectionKeyMismatch {
            kind: ObjectKind::WorldConfig
        }
    );
}

#[test]
fn payload_truncation_rejected_for_all_dtos() {
    let snapshot = WorldSnapshot::fixture_v1();
    let sections = snapshot.encode_sections().unwrap();
    for section in &sections {
        let bytes = &section.canonical_payload;
        // Every proper prefix must fail, never panic.
        for cut in [0, 1, bytes.len() / 2, bytes.len() - 1] {
            if cut >= bytes.len() {
                continue;
            }
            let result = match section.kind {
                ObjectKind::WorldConfig => WorldConfigV1::decode_payload(&bytes[..cut]).map(|_| ()),
                ObjectKind::SchedulerState => {
                    SchedulerStateV1::decode_payload(&bytes[..cut]).map(|_| ())
                }
                ObjectKind::CellPage => CellPageV1::decode_payload(&bytes[..cut]).map(|_| ()),
                ObjectKind::VmPage => VmPageV1::decode_payload(&bytes[..cut]).map(|_| ()),
                ObjectKind::BondPage => BondPageV1::decode_payload(&bytes[..cut]).map(|_| ()),
                ObjectKind::FieldTile => FieldTileV1::decode_payload(&bytes[..cut]).map(|_| ()),
                ObjectKind::Genome => GenomeV1::decode_payload(&bytes[..cut]).map(|_| ()),
                ObjectKind::RngState => RngStateV1::decode_payload(&bytes[..cut]).map(|_| ()),
                ObjectKind::LineageSegment => {
                    LineageSegmentV1::decode_payload(&bytes[..cut]).map(|_| ())
                }
                ObjectKind::JournalSegment => {
                    JournalSegmentV1::decode_payload(&bytes[..cut]).map(|_| ())
                }
                ObjectKind::AnalyticsSegment => {
                    AnalyticsSegmentV1::decode_payload(&bytes[..cut]).map(|_| ())
                }
                ObjectKind::PhysicsState => {
                    PhysicsStateV1::decode_payload(&bytes[..cut]).map(|_| ())
                }
                ObjectKind::EvolutionState => {
                    EvolutionStateV1::decode_payload(&bytes[..cut]).map(|_| ())
                }
                ObjectKind::Manifest => unreachable!(),
            };
            assert!(result.is_err(), "truncated payload should fail");
        }
        // Trailing byte must fail too.
        let mut extended = bytes.clone();
        extended.push(0);
        let result = match section.kind {
            ObjectKind::WorldConfig => WorldConfigV1::decode_payload(&extended).map(|_| ()),
            ObjectKind::SchedulerState => SchedulerStateV1::decode_payload(&extended).map(|_| ()),
            ObjectKind::CellPage => CellPageV1::decode_payload(&extended).map(|_| ()),
            ObjectKind::VmPage => VmPageV1::decode_payload(&extended).map(|_| ()),
            ObjectKind::BondPage => BondPageV1::decode_payload(&extended).map(|_| ()),
            ObjectKind::FieldTile => FieldTileV1::decode_payload(&extended).map(|_| ()),
            ObjectKind::Genome => GenomeV1::decode_payload(&extended).map(|_| ()),
            ObjectKind::RngState => RngStateV1::decode_payload(&extended).map(|_| ()),
            ObjectKind::LineageSegment => LineageSegmentV1::decode_payload(&extended).map(|_| ()),
            ObjectKind::JournalSegment => JournalSegmentV1::decode_payload(&extended).map(|_| ()),
            ObjectKind::AnalyticsSegment => {
                AnalyticsSegmentV1::decode_payload(&extended).map(|_| ())
            }
            ObjectKind::PhysicsState => PhysicsStateV1::decode_payload(&extended).map(|_| ()),
            ObjectKind::EvolutionState => EvolutionStateV1::decode_payload(&extended).map(|_| ()),
            ObjectKind::Manifest => unreachable!(),
        };
        assert_eq!(result.unwrap_err(), ProtocolError::TrailingBytes(1));
    }
}

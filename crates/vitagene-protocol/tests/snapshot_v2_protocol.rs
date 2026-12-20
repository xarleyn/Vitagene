//! Additive v2 snapshot schema protocol tests: canonical roundtrip, manifest
//! version wiring, section rejection and arbitrary-byte decoder robustness.

use std::collections::BTreeMap;

use proptest::prelude::*;
use vitagene_protocol::canonical::{Decoder, Encoder};
use vitagene_protocol::snapshot_v2::{
    BondPageV2, BondStateV2, CellPageV2, FieldStateV2, GenomeStoreV2, LineageStateV2,
    OrganismStateV2, PhysicsStateV2, ReplayStateV2, RngStateV2, SchedulerStateV2, VmPageV2,
    WorldConfigV2, WorldSnapshotV2,
};
use vitagene_protocol::{
    BranchId, CheckpointReason, ManifestV1, ObjectKind, V2_SCHEMA_VERSION, VersionRegistry,
    WorldSnapshot,
};

#[test]
fn v2_snapshot_manifest_roundtrip_and_version_registry() {
    assert_eq!(V2_SCHEMA_VERSION, 2);
    let registry = VersionRegistry::V2;
    assert!(registry.is_supported(ObjectKind::CellPage, 2));
    assert!(!registry.is_supported(ObjectKind::Manifest, 2));
    assert!(VersionRegistry::V1.check(ObjectKind::CellPage, 2).is_err());

    let snapshot = WorldSnapshotV2::fixture_v2();
    let sections = snapshot.encode_sections().unwrap();
    assert_eq!(sections.len(), 12);
    assert!(sections.iter().all(|section| section.schema_version == 2));
    let params = vitagene_protocol::fixture_manifest_params_v2(BranchId::from_u128(7), None);
    let manifest = snapshot.build_manifest(&sections, params).unwrap();
    assert_eq!(manifest.snapshot_schema_version, 2);
    assert_eq!(manifest.state_hash, snapshot.state_hash().unwrap());
    let bytes = manifest.encode_payload().unwrap();
    let decoded = ManifestV1::decode_payload(&bytes).unwrap();
    assert_eq!(decoded, manifest);
    decoded.verify_state_hash().unwrap();

    let payloads: BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
        .iter()
        .map(|section| {
            (
                (section.kind.as_u16(), section.logical_key.clone()),
                section.canonical_payload.clone(),
            )
        })
        .collect();
    let restored = WorldSnapshotV2::from_manifest_sections(&decoded, &payloads).unwrap();
    assert_eq!(restored, snapshot);
    assert_eq!(restored.state_hash().unwrap(), manifest.state_hash);

    // v1 snapshot fixtures remain untouched and cannot be decoded as v2.
    let v1 = WorldSnapshot::fixture_v1();
    let v1_sections = v1.encode_sections().unwrap();
    assert!(
        v1_sections
            .iter()
            .all(|section| section.schema_version == 1)
    );
    let v1_manifest = v1
        .build_manifest(
            &v1_sections,
            vitagene_protocol::snapshot::fixture_manifest_params(BranchId::from_u128(1), None),
        )
        .unwrap();
    assert_eq!(v1_manifest.snapshot_schema_version, 1);
    assert!(WorldSnapshotV2::from_manifest_sections(&v1_manifest, &BTreeMap::new()).is_err());
}

#[test]
#[ignore = "large: legacy single-object repository with an increased CAS limit"]
fn legacy_oversize_field_retains_its_original_checkpoint_hash() {
    let mut snapshot = WorldSnapshotV2::fixture_v2();
    let params = || vitagene_protocol::fixture_manifest_params_v2(BranchId::from_u128(209), None);
    snapshot.world_config.geometry.width_cells = 1024;
    snapshot.world_config.geometry.height_cells = 1024;
    let mut sections = snapshot.encode_sections().unwrap();
    let field = &mut snapshot.fields;
    field.width = snapshot.world_config.geometry.width_cells;
    field.height = snapshot.world_config.geometry.height_cells;
    let n = (field.width * field.height) as usize;
    for channel in &mut field.channels {
        channel.current_raw.resize(n, 7);
        channel.next_raw.resize(n, 11);
    }
    field.flow.resize(n, field.flow[0]);
    field.organic_fuel.resize(n, 0);
    field.organic_detritus.resize(n, 0);
    // Simulate the old writer independently of the placement policy.
    let old = sections
        .iter_mut()
        .find(|s| s.kind == ObjectKind::FieldTile)
        .unwrap();
    old.canonical_payload = field.encode_payload().unwrap();
    old.object_digest = vitagene_protocol::compute_content_digest(
        old.kind,
        old.schema_version,
        &old.canonical_payload,
    );
    let old_manifest = snapshot.build_manifest(&sections, params()).unwrap();
    let payloads = sections
        .into_iter()
        .map(|s| ((s.kind.as_u16(), s.logical_key), s.canonical_payload))
        .collect();
    let copy = WorldSnapshotV2::from_manifest_sections(&old_manifest, &payloads).unwrap();
    assert!(copy == snapshot);
    drop(payloads);
    assert_eq!(
        copy.state_hash_like(&old_manifest).unwrap(),
        old_manifest.state_hash
    );
    assert_ne!(copy.state_hash().unwrap(), old_manifest.state_hash);
    let paged = copy
        .build_manifest(&copy.encode_sections().unwrap(), params())
        .unwrap();
    assert_eq!(copy.state_hash_like(&paged).unwrap(), paged.state_hash);
}

#[test]
fn v2_manifest_rejects_duplicate_or_missing_required_sections() {
    let snapshot = WorldSnapshotV2::fixture_v2();
    let sections = snapshot.encode_sections().unwrap();
    let mut manifest = snapshot
        .build_manifest(
            &sections,
            vitagene_protocol::fixture_manifest_params_v2(BranchId::from_u128(1), None),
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

    let mut missing = manifest.clone();
    missing
        .sections
        .retain(|desc| desc.kind != ObjectKind::PhysicsState.as_u16());
    assert!(WorldSnapshotV2::from_manifest_sections(&missing, &payloads).is_err());

    let dup = manifest.sections[0].clone();
    manifest.sections.push(dup);
    assert_eq!(
        manifest.encode_payload().unwrap_err(),
        vitagene_protocol::ProtocolError::DuplicateEntry("section descriptors")
    );
}

#[test]
fn v1_reader_rejects_v2_manifest_and_future_snapshot_schema() {
    let snapshot_v2 = WorldSnapshotV2::fixture_v2();
    let sections = snapshot_v2.encode_sections().unwrap();
    let manifest = snapshot_v2
        .build_manifest(
            &sections,
            vitagene_protocol::fixture_manifest_params_v2(BranchId::from_u128(1), None),
        )
        .unwrap();
    let err = WorldSnapshot::from_manifest_sections(&manifest, &BTreeMap::new()).unwrap_err();
    assert_eq!(
        err,
        vitagene_protocol::ProtocolError::UnsupportedSnapshotSchemaVersion(2)
    );

    // Unknown/future manifest snapshot schema version is rejected explicitly
    // on decode (no try-both / heuristic format guessing).
    let mut bytes = manifest.encode_payload().unwrap();
    let mut offset = 2 + 16 + 16 + 8 + 8 + 4;
    let mut reasons = manifest.reasons.clone();
    reasons.sort_by_key(|r| r.as_u16());
    reasons.dedup();
    offset += reasons.len() * 2;
    offset += 1; // parent_checkpoint_id option tag (None)
    offset += 4 + manifest.engine_build_id.len();
    offset += 32; // ruleset_hash
    offset += 4; // isa_version
    assert_eq!(&bytes[offset..offset + 2], &2u16.to_le_bytes());
    bytes[offset..offset + 2].copy_from_slice(&3u16.to_le_bytes());
    assert_eq!(
        ManifestV1::decode_payload(&bytes),
        Err(vitagene_protocol::ProtocolError::UnsupportedSnapshotSchemaVersion(3))
    );

    // Manifest codec itself also rejects constructing unknown versions.
    let mut bad = manifest.clone();
    bad.snapshot_schema_version = 3;
    assert_eq!(
        bad.encode_payload(),
        Err(vitagene_protocol::ProtocolError::UnsupportedSnapshotSchemaVersion(3))
    );
}

#[test]
fn bond_page_v2_non_empty_roundtrip_and_truncation_rejection() {
    let page = BondPageV2 {
        next_bond_id: 3,
        bonds: vec![
            BondStateV2 {
                bond_id: 1,
                cell_a: 10,
                cell_b: 20,
                slot_a: 0,
                slot_b: 1,
                rest_length_raw: 65_536,
                stiffness_raw: 32_768,
                damping_raw: 1_024,
                strain_ticks: 7,
            },
            BondStateV2 {
                bond_id: 2,
                cell_a: 20,
                cell_b: 30,
                slot_a: 2,
                slot_b: 3,
                rest_length_raw: -65_536,
                stiffness_raw: 16_384,
                damping_raw: 512,
                strain_ticks: 0,
            },
        ],
    };
    let bytes = page.encode_payload().unwrap();
    assert_eq!(bytes.len(), 2 + 8 + 4 + 2 * 42);
    let decoded = BondPageV2::decode_payload(&bytes).unwrap();
    assert_eq!(decoded, page);
    assert!(BondPageV2::decode_payload(&bytes[..bytes.len() - 1]).is_err());
    let empty = BondPageV2 {
        next_bond_id: 1,
        bonds: Vec::new(),
    };
    let empty_bytes = empty.encode_payload().unwrap();
    assert_eq!(BondPageV2::decode_payload(&empty_bytes).unwrap(), empty);
}

#[test]
fn v2_section_schema_two_only_for_known_non_manifest_kinds() {
    let mut manifest = WorldSnapshotV2::fixture_v2()
        .build_manifest(
            &WorldSnapshotV2::fixture_v2().encode_sections().unwrap(),
            vitagene_protocol::fixture_manifest_params_v2(BranchId::from_u128(1), None),
        )
        .unwrap();
    assert_eq!(manifest.reasons, vec![CheckpointReason::Manual]);
    manifest.snapshot_schema_version = 3;
    assert!(matches!(
        manifest.encode_payload(),
        Err(vitagene_protocol::ProtocolError::UnsupportedSnapshotSchemaVersion(3))
    ));
    manifest.snapshot_schema_version = 1;
    assert!(manifest.encode_payload().is_ok());
}

fn decode_all_v2(data: &[u8]) {
    let _ = WorldConfigV2::decode_payload(data);
    let _ = SchedulerStateV2::decode_payload(data);
    let _ = CellPageV2::decode_payload(data);
    let _ = VmPageV2::decode_payload(data);
    let _ = BondPageV2::decode_payload(data);
    let _ = FieldStateV2::decode_payload(data);
    let _ = GenomeStoreV2::decode_payload(data);
    let _ = RngStateV2::decode_payload(data);
    let _ = LineageStateV2::decode_payload(data);
    let _ = PhysicsStateV2::decode_payload(data);
    let _ = OrganismStateV2::decode_payload(data);
    let _ = ReplayStateV2::decode_payload(data);
    let _ = ManifestV1::decode_payload(data);
    let _ = Decoder::new(data).read_u16();
    let mut enc = Encoder::new();
    enc.write_u16(2);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn arbitrary_bytes_never_panic_v2_decoders(data in proptest::collection::vec(any::<u8>(), 0..=512)) {
        decode_all_v2(&data);
        let mut with_version = 2u16.to_le_bytes().to_vec();
        with_version.extend_from_slice(&data);
        decode_all_v2(&with_version);
    }
}

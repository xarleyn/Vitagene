//! Golden persistence fixtures: a checked-in `.vgs` container and a `.vgo`
//! object envelope generated from the deterministic snapshot fixture.

use vitagene_persistence::cas::{CasLimits, decode_vgo_bytes};
use vitagene_persistence::read_vgs_bytes;
use vitagene_protocol::snapshot::fixture_manifest_v1;
use vitagene_protocol::vgs::VgsLimits;
use vitagene_protocol::{CheckpointId, ObjectKind, WorldSnapshot, compute_content_digest};

const VGS_FIXTURE: &[u8] = include_bytes!("fixtures/fixture_checkpoint.vgs");
const VGS_CHECKPOINT_ID: &str = include_str!("fixtures/fixture_checkpoint.id");
const VGO_FIXTURE: &[u8] = include_bytes!("fixtures/world_config_v1.vgo");

#[test]
fn golden_vgs_fixture_validates_and_matches_protocol_manifest() {
    let id = CheckpointId::from_hex(VGS_CHECKPOINT_ID.trim()).unwrap();
    let expected_manifest = fixture_manifest_v1().unwrap();
    assert_eq!(expected_manifest.checkpoint_id().unwrap(), id);

    let validated = read_vgs_bytes(VGS_FIXTURE, &VgsLimits::default()).unwrap();
    assert_eq!(validated.roots, vec![id.to_digest()]);
    assert_eq!(validated.entries.len(), 17);
    assert_eq!(validated.objects.len(), 17);
    let manifests = validated.root_manifests().unwrap();
    assert_eq!(manifests.len(), 1);
    assert_eq!(manifests[0], expected_manifest);
    let snapshot = WorldSnapshot::fixture_v1();
    assert_eq!(manifests[0].state_hash, snapshot.state_hash().unwrap());
    assert_eq!(
        validated.object(&id.to_digest()).unwrap().payload,
        expected_manifest.encode_payload().unwrap()
    );
}

#[test]
fn golden_vgo_fixture_decodes_and_verifies() {
    let snapshot = WorldSnapshot::fixture_v1();
    let payload = snapshot.world_config.encode_payload().unwrap();
    let digest = compute_content_digest(ObjectKind::WorldConfig, 1, &payload);
    let decoded = decode_vgo_bytes(VGO_FIXTURE, &digest, &CasLimits::default()).unwrap();
    assert_eq!(decoded.kind, ObjectKind::WorldConfig);
    assert_eq!(decoded.schema_version, 1);
    assert_eq!(decoded.raw_bytes, payload.len() as u64);
    assert_eq!(decoded.stored_bytes, VGO_FIXTURE.len() as u64);
    assert_eq!(decoded.payload, payload);
    assert_eq!(
        vitagene_protocol::WorldConfigV1::decode_payload(&decoded.payload).unwrap(),
        snapshot.world_config
    );

    // Wrong address for the same bytes is rejected.
    let other = compute_content_digest(ObjectKind::Genome, 1, &payload);
    assert!(decode_vgo_bytes(VGO_FIXTURE, &other, &CasLimits::default()).is_err());
}

//! Golden binary fixture tests and fuzz-style robustness tests for the
//! canonical protocol codecs.

use std::collections::BTreeMap;

use proptest::prelude::*;
use vitagene_protocol::canonical::{Decoder, Encoder};
use vitagene_protocol::dto::{
    AnalyticsSegmentV1, BondPageV1, CellPageV1, EvolutionStateV1, FieldTileV1, GenomeV1,
    JournalSegmentV1, LineageSegmentV1, PhysicsStateV1, RngStateV1, SchedulerStateV1, VmPageV1,
    WorldConfigV1,
};
use vitagene_protocol::manifest::{CheckpointReason, ManifestV1};
use vitagene_protocol::snapshot::{fixture_manifest_params, fixture_manifest_v1};
use vitagene_protocol::vgs::{VgsFooter, VgsHeader, VgsIndex, VgsLimits};
use vitagene_protocol::{
    BranchId, ObjectKind, V1_SCHEMA_VERSION, VgoEnvelope, VgoHeader, VgoLimits, WorldSnapshot,
    compute_content_digest, compute_state_hash,
};

const HEADER_FIXTURE: &[u8] = include_bytes!("fixtures/vgo_header_v1.bin");
const WORLD_CONFIG_FIXTURE: &[u8] = include_bytes!("fixtures/world_config_v1.bin");
const RNG_STATE_FIXTURE: &[u8] = include_bytes!("fixtures/rng_state_v1.bin");
const SCHEDULER_STATE_FIXTURE: &[u8] = include_bytes!("fixtures/scheduler_state_v1.bin");
const CELL_PAGE_FIXTURE: &[u8] = include_bytes!("fixtures/cell_page_v1.bin");
const MANIFEST_FIXTURE: &[u8] = include_bytes!("fixtures/manifest_v1.bin");

#[test]
fn golden_vgo_header_layout_and_roundtrip() {
    assert_eq!(HEADER_FIXTURE.len(), 64);
    assert_eq!(&HEADER_FIXTURE[0..4], b"VGO1");
    assert_eq!(&HEADER_FIXTURE[4..6], &1u16.to_le_bytes());
    assert_eq!(HEADER_FIXTURE[6], 1);
    assert_eq!(HEADER_FIXTURE[7], 0);
    assert_eq!(
        &HEADER_FIXTURE[8..10],
        &(ObjectKind::WorldConfig.as_u16()).to_le_bytes()
    );
    assert_eq!(&HEADER_FIXTURE[10..12], &1u16.to_le_bytes());
    assert_eq!(&HEADER_FIXTURE[12..16], &[0, 0, 0, 0]);

    let snapshot = WorldSnapshot::fixture_v1();
    let cfg_bytes = snapshot.world_config.encode_payload().unwrap();
    assert_eq!(WORLD_CONFIG_FIXTURE, cfg_bytes.as_slice());
    let digest = compute_content_digest(ObjectKind::WorldConfig, 1, &cfg_bytes);
    let expected = VgoHeader::new_v1(
        ObjectKind::WorldConfig,
        V1_SCHEMA_VERSION,
        cfg_bytes.len() as u64,
        64,
        digest,
    );
    let decoded = VgoHeader::decode(HEADER_FIXTURE).unwrap();
    assert_eq!(decoded, expected);
    assert_eq!(
        decoded.encode(&VgoLimits::default()).unwrap(),
        HEADER_FIXTURE
    );

    let mut envelope_bytes = HEADER_FIXTURE.to_vec();
    envelope_bytes.extend_from_slice(&[0x5a; 64]);
    let envelope = VgoEnvelope::parse(&envelope_bytes, &VgoLimits::default()).unwrap();
    assert_eq!(*envelope.header(), expected);
    assert_eq!(envelope.compressed_payload(), &[0x5a; 64]);
    assert_eq!(envelope.encoded_len(), 128);
}

#[test]
fn golden_dto_and_manifest_fixtures_decode_and_reencode_identically() {
    let snapshot = WorldSnapshot::fixture_v1();

    let world_config = WorldConfigV1::decode_payload(WORLD_CONFIG_FIXTURE).unwrap();
    assert_eq!(world_config, snapshot.world_config);
    assert_eq!(world_config.encode_payload().unwrap(), WORLD_CONFIG_FIXTURE);

    let rng = RngStateV1::decode_payload(RNG_STATE_FIXTURE).unwrap();
    assert_eq!(rng, snapshot.rng_state);
    assert_eq!(rng.encode_payload().unwrap(), RNG_STATE_FIXTURE);

    let scheduler = SchedulerStateV1::decode_payload(SCHEDULER_STATE_FIXTURE).unwrap();
    assert_eq!(scheduler, snapshot.scheduler);
    assert_eq!(scheduler.encode_payload().unwrap(), SCHEDULER_STATE_FIXTURE);

    let cell_page = CellPageV1::decode_payload(CELL_PAGE_FIXTURE).unwrap();
    assert_eq!(cell_page, snapshot.cell_pages[0]);
    assert_eq!(cell_page.encode_payload().unwrap(), CELL_PAGE_FIXTURE);

    let manifest = ManifestV1::decode_payload(MANIFEST_FIXTURE).unwrap();
    let expected_manifest = fixture_manifest_v1().unwrap();
    assert_eq!(manifest, expected_manifest);
    assert_eq!(manifest.encode_payload().unwrap(), MANIFEST_FIXTURE);
    assert_eq!(
        manifest.checkpoint_id().unwrap().to_digest(),
        compute_content_digest(ObjectKind::Manifest, 1, MANIFEST_FIXTURE)
    );
    manifest.verify_state_hash().unwrap();
    assert_eq!(manifest.state_hash, snapshot.state_hash().unwrap());
}

#[test]
fn golden_manifest_is_independent_of_section_reason_order() {
    let snapshot = WorldSnapshot::fixture_v1();
    let mut sections = snapshot.encode_sections().unwrap();
    let mut params = fixture_manifest_params(BranchId::from_u128(1), None);
    params.reasons = vec![CheckpointReason::Manual, CheckpointReason::Manual];
    let manifest_a = snapshot.build_manifest(&sections, params.clone()).unwrap();

    sections.reverse();
    params.reasons.reverse();
    let manifest_b = snapshot.build_manifest(&sections, params).unwrap();
    assert_eq!(manifest_a, manifest_b);
    assert_eq!(manifest_a.encode_payload().unwrap(), MANIFEST_FIXTURE);
    assert_eq!(
        compute_state_hash(&manifest_a.sections).unwrap(),
        manifest_a.state_hash
    );
}

#[test]
fn snapshot_all_sections_roundtrip_through_manifest_and_payload_map() {
    let snapshot = WorldSnapshot::fixture_v1();
    let sections = snapshot.encode_sections().unwrap();
    let manifest = snapshot
        .build_manifest(
            &sections,
            fixture_manifest_params(BranchId::from_u128(9), None),
        )
        .unwrap();
    let manifest_bytes = manifest.encode_payload().unwrap();
    let decoded_manifest = ManifestV1::decode_payload(&manifest_bytes).unwrap();
    let payloads: BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
        .iter()
        .map(|s| {
            (
                (s.kind.as_u16(), s.logical_key.clone()),
                s.canonical_payload.clone(),
            )
        })
        .collect();
    let restored = WorldSnapshot::from_manifest_sections(&decoded_manifest, &payloads).unwrap();
    assert_eq!(restored, snapshot);
    assert_eq!(restored.state_hash().unwrap(), manifest.state_hash);

    // Section digests cover kind, schema version and payload bytes.
    for section in &sections {
        let digest = compute_content_digest(
            section.kind,
            section.schema_version,
            &section.canonical_payload,
        );
        assert_eq!(digest, section.object_digest);
    }
}

#[test]
fn malformed_vgs_wire_types_are_rejected() {
    let limits = VgsLimits::default();
    assert!(VgsHeader::decode(&[0u8; 32]).is_err());
    assert!(VgsFooter::decode(&[0u8; 63]).is_err());
    let footer = VgsFooter {
        index_offset: 32,
        index_length: 16,
        total_file_length: 32 + 16 + 64,
        index_digest: compute_content_digest(ObjectKind::Manifest, 1, b"x"),
    };
    let bytes = footer.encode();
    assert_eq!(VgsFooter::decode(&bytes).unwrap(), footer);
    let mut bad = bytes;
    bad[63] ^= 1;
    // Footer field digest itself is checked against the index by the reader,
    // while layout fields are validated here.
    assert!(VgsFooter::decode(&bad).is_ok());
    let mut bad_magic = bytes;
    bad_magic[0] = b'X';
    assert!(VgsFooter::decode(&bad_magic).is_err());
    assert!(VgsIndex::decode(&[0u8; 15], &limits).is_err());
    let mut weird_counts = [0u8; 16];
    weird_counts[0..4].copy_from_slice(b"VGIX");
    weird_counts[4..6].copy_from_slice(&1u16.to_le_bytes());
    weird_counts[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    weird_counts[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(VgsIndex::decode(&weird_counts, &limits).is_err());
}

#[test]
fn relaxed_extra_dto_roundtrips() {
    let snapshot = WorldSnapshot::fixture_v1();
    for vm in &snapshot.vm_pages {
        let bytes = vm.encode_payload().unwrap();
        assert_eq!(&VmPageV1::decode_payload(&bytes).unwrap(), vm);
    }
    for bond in &snapshot.bond_pages {
        let bytes = bond.encode_payload().unwrap();
        assert_eq!(&BondPageV1::decode_payload(&bytes).unwrap(), bond);
    }
    for tile in &snapshot.field_tiles {
        let bytes = tile.encode_payload().unwrap();
        assert_eq!(&FieldTileV1::decode_payload(&bytes).unwrap(), tile);
    }
    for genome in &snapshot.genomes {
        let bytes = genome.encode_payload().unwrap();
        assert_eq!(&GenomeV1::decode_payload(&bytes).unwrap(), genome);
    }
    for seg in &snapshot.lineage_segments {
        let bytes = seg.encode_payload().unwrap();
        assert_eq!(&LineageSegmentV1::decode_payload(&bytes).unwrap(), seg);
    }
    for seg in &snapshot.journal_segments {
        let bytes = seg.encode_payload().unwrap();
        assert_eq!(&JournalSegmentV1::decode_payload(&bytes).unwrap(), seg);
    }
    for seg in &snapshot.analytics_segments {
        let bytes = seg.encode_payload().unwrap();
        assert_eq!(&AnalyticsSegmentV1::decode_payload(&bytes).unwrap(), seg);
    }
    let bytes = snapshot.physics_state.encode_payload().unwrap();
    assert_eq!(
        &PhysicsStateV1::decode_payload(&bytes).unwrap(),
        &snapshot.physics_state
    );
    let bytes = snapshot.evolution_state.encode_payload().unwrap();
    assert_eq!(
        &EvolutionStateV1::decode_payload(&bytes).unwrap(),
        &snapshot.evolution_state
    );
    // Manifest params helper sanity: building via a different branch id changes
    // manifest identity but not the state hash.
    let sections = snapshot.encode_sections().unwrap();
    let m1 = snapshot
        .build_manifest(
            &sections,
            fixture_manifest_params(BranchId::from_u128(1), None),
        )
        .unwrap();
    let m2 = snapshot
        .build_manifest(
            &sections,
            fixture_manifest_params(BranchId::from_u128(2), None),
        )
        .unwrap();
    assert_eq!(m1.state_hash, m2.state_hash);
    assert_ne!(m1.checkpoint_id().unwrap(), m2.checkpoint_id().unwrap());
}

fn try_decode_all(data: &[u8]) {
    // Primitive decoder: sequential reads until exhaustion; must never panic.
    let mut dec = Decoder::new(data);
    let _ = dec.read_u8();
    let _ = dec.read_u16();
    let _ = dec.read_u32();
    let _ = dec.read_u64();
    let _ = dec.read_i64();
    let _ = dec.read_bool();
    let _ = dec.read_option_tag();
    let _ = dec.read_len_bytes_u32(1 << 20, "fuzz");
    let _ = dec.read_string_u32(1 << 20, "fuzz");
    let _ = dec.read_f64_finite();
    let _ = dec.finish();

    let mut enc = Encoder::new();
    enc.write_len_bytes_u32(data, 1 << 20, "fuzz").unwrap();
    enc.write_str_u32("ok", 8, "fuzz").unwrap();

    let _ = VgoHeader::decode(data);
    let limits = VgoLimits::default();
    let _ = VgoEnvelope::parse(data, &limits);
    let _ = ManifestV1::decode_payload(data);
    let _ = WorldConfigV1::decode_payload(data);
    let _ = CellPageV1::decode_payload(data);
    let _ = VmPageV1::decode_payload(data);
    let _ = BondPageV1::decode_payload(data);
    let _ = FieldTileV1::decode_payload(data);
    let _ = GenomeV1::decode_payload(data);
    let _ = RngStateV1::decode_payload(data);
    let _ = SchedulerStateV1::decode_payload(data);
    let _ = LineageSegmentV1::decode_payload(data);
    let _ = JournalSegmentV1::decode_payload(data);
    let _ = AnalyticsSegmentV1::decode_payload(data);
    let _ = PhysicsStateV1::decode_payload(data);
    let _ = EvolutionStateV1::decode_payload(data);
    let _ = VgsHeader::decode(data);
    let _ = VgsFooter::decode(data);
    let _ = VgsIndex::decode(data, &VgsLimits::default());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn random_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..=512)) {
        try_decode_all(&data);
    }

    #[test]
    fn random_bytes_with_vgo_magic_never_panic(
        tail in proptest::collection::vec(any::<u8>(), 0..=256),
        head in prop::array::uniform6(any::<u8>()),
    ) {
        let mut data = b"VGO1".to_vec();
        data.extend_from_slice(&head);
        data.extend_from_slice(&tail);
        try_decode_all(&data);
    }

    #[test]
    fn single_byte_mutations_of_valid_payloads_never_panic(
        payload_kind in 0usize..5,
        index in 0usize..1024,
        value in any::<u8>(),
    ) {
        let payloads: Vec<Vec<u8>> = vec![
            WORLD_CONFIG_FIXTURE.to_vec(),
            RNG_STATE_FIXTURE.to_vec(),
            SCHEDULER_STATE_FIXTURE.to_vec(),
            CELL_PAGE_FIXTURE.to_vec(),
            MANIFEST_FIXTURE.to_vec(),
        ];
        let mut bytes = payloads[payload_kind].clone();
        let idx = index % bytes.len();
        bytes[idx] = value;
        try_decode_all(&bytes);
        match payload_kind {
            0 => { let _ = WorldConfigV1::decode_payload(&bytes); }
            1 => { let _ = RngStateV1::decode_payload(&bytes); }
            2 => { let _ = SchedulerStateV1::decode_payload(&bytes); }
            3 => { let _ = CellPageV1::decode_payload(&bytes); }
            _ => { let _ = ManifestV1::decode_payload(&bytes); }
        }
    }
}

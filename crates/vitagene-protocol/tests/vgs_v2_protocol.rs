//! Portable `.vgs` v2 wire types: explicit major/minor/required-flags policy,
//! branch metadata and VGIX v2 canonical encoding/validation.

use vitagene_protocol::vgs::{
    VGIX_VERSION_V1, VGIX_VERSION_V2, VGS_MAJOR_V2, VgsBranchMetadata, VgsHeader, VgsIndex,
    VgsIndexV2, VgsLimits,
};
use vitagene_protocol::{BranchId, CheckpointId, Digest};

#[test]
fn vgs_header_major_minor_required_flags_policy() {
    let v1 = VgsHeader::v1();
    assert_eq!(VgsHeader::decode(&v1.encode().unwrap()).unwrap(), v1);
    let v2 = VgsHeader::v2();
    assert_eq!(v2.major, VGS_MAJOR_V2);
    assert_eq!(VgsHeader::decode(&v2.encode().unwrap()).unwrap(), v2);

    // Unknown major -> explicit error.
    let mut bad_major = VgsHeader::v2();
    bad_major.major = 3;
    assert!(matches!(
        bad_major.encode(),
        Err(vitagene_protocol::ProtocolError::InvalidVgs(ref msg))
            if msg.contains("unsupported .vgs major version 3")
    ));
    let mut major3_bytes = v2.encode().unwrap();
    major3_bytes[8..10].copy_from_slice(&3u16.to_le_bytes());
    assert!(VgsHeader::decode(&major3_bytes).is_err());

    // Unknown minor is additive only with flags == 0.
    let mut minor1 = v2.encode().unwrap();
    minor1[10..12].copy_from_slice(&1u16.to_le_bytes());
    assert_eq!(VgsHeader::decode(&minor1).unwrap().minor, 1);

    // Any unknown flag bit is treated as an unknown required feature.
    let mut flags = v2.encode().unwrap();
    flags[12..16].copy_from_slice(&1u32.to_le_bytes());
    assert!(matches!(
        VgsHeader::decode(&flags),
        Err(vitagene_protocol::ProtocolError::InvalidVgs(ref msg))
            if msg.contains("unsupported .vgs flags 0x00000001")
    ));
    let mut minor1_flags1 = v2.encode().unwrap();
    minor1_flags1[10..12].copy_from_slice(&1u16.to_le_bytes());
    minor1_flags1[12..16].copy_from_slice(&1u32.to_le_bytes());
    assert!(VgsHeader::decode(&minor1_flags1).is_err());
}

#[test]
fn vgix_v2_branch_metadata_roundtrip_and_validation() {
    let limits = VgsLimits::default();
    let index = VgsIndexV2 {
        roots: vec![Digest::from_bytes([2; 32]), Digest::from_bytes([1; 32])],
        entries: vec![
            vitagene_protocol::vgs::VgsIndexEntry {
                digest: Digest::from_bytes([2; 32]),
                offset: 32,
                record_length: 100,
            },
            vitagene_protocol::vgs::VgsIndexEntry {
                digest: Digest::from_bytes([1; 32]),
                offset: 132,
                record_length: 90,
            },
        ],
        branches: vec![
            VgsBranchMetadata {
                branch_id: BranchId::from_u128(2),
                name: "experiment".to_owned(),
                head_checkpoint: Some(CheckpointId::from_bytes([2; 32])),
                fork_checkpoint: Some(CheckpointId::from_bytes([1; 32])),
                created_at: 1_700_000_000,
            },
            VgsBranchMetadata {
                branch_id: BranchId::from_u128(1),
                name: "main".to_owned(),
                head_checkpoint: Some(CheckpointId::from_bytes([1; 32])),
                fork_checkpoint: None,
                created_at: 1_700_000_001,
            },
        ],
    };
    let bytes = index.encode(&limits).unwrap();
    assert_eq!(&bytes[0..4], b"VGIX");
    assert_eq!(&bytes[4..6], &VGIX_VERSION_V2.to_le_bytes());
    let decoded = VgsIndexV2::decode(&bytes, &limits).unwrap();
    assert_eq!(
        decoded.roots,
        vec![Digest::from_bytes([1; 32]), Digest::from_bytes([2; 32])]
    );
    assert_eq!(decoded.branches.len(), 2);
    assert_eq!(decoded.branches[0].name, "main");
    assert_eq!(decoded.branches[1].name, "experiment");
    assert_eq!(
        decoded.branches[1].fork_checkpoint,
        Some(CheckpointId::from_bytes([1; 32]))
    );

    // v1 index is not accepted as a v2 index and vice versa.
    let v1_index = VgsIndex {
        version: VGIX_VERSION_V1,
        roots: vec![Digest::from_bytes([1; 32])],
        entries: vec![],
    }
    .encode(&limits)
    .unwrap();
    assert!(VgsIndexV2::decode(&v1_index, &limits).is_err());
    assert!(VgsIndex::decode(&bytes, &limits).is_err());

    // Limits: branch count.
    let tiny = VgsLimits {
        max_branches: 0,
        ..Default::default()
    };
    assert!(matches!(
        VgsIndexV2::decode(&bytes, &tiny),
        Err(vitagene_protocol::ProtocolError::LengthLimitExceeded {
            field: "vgs.branch_count",
            ..
        })
    ));

    // Truncation and trailing bytes are rejected.
    assert!(VgsIndexV2::decode(&bytes[..bytes.len() - 1], &limits).is_err());
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(VgsIndexV2::decode(&trailing, &limits).is_err());

    // Duplicate branch ids are rejected on encode.
    let mut dup = index.clone();
    dup.branches.push(index.branches[0].clone());
    assert_eq!(
        dup.encode(&limits),
        Err(vitagene_protocol::ProtocolError::DuplicateEntry(
            "vgs branch metadata"
        ))
    );

    // Unknown branch metadata flag bits are rejected on decode.
    let mut bad_flag = bytes.clone();
    let branch_start = 24 + 2 * 32 + 2 * 48;
    bad_flag[branch_start + 16] = 0x80;
    assert!(VgsIndexV2::decode(&bad_flag, &limits).is_err());
}

use super::*;

#[test]
fn header_layout_is_64_bytes() {
    let header = VgoHeader::new_v1(
        ObjectKind::CellPage,
        1,
        0x0102_0304,
        0x0112_1314,
        Digest::from_bytes([0xab; 32]),
    );
    let bytes = header.encode(&VgoLimits::default()).unwrap();
    assert_eq!(bytes.len(), 64);
    assert_eq!(&bytes[0..4], b"VGO1");
    assert_eq!(&bytes[4..6], &1u16.to_le_bytes());
    assert_eq!(bytes[6], 1);
    assert_eq!(bytes[7], 0);
    assert_eq!(&bytes[8..10], &3u16.to_le_bytes());
    assert_eq!(&bytes[10..12], &1u16.to_le_bytes());
    assert_eq!(&bytes[12..16], &[0, 0, 0, 0]);
    assert_eq!(&bytes[16..24], &0x0102_0304u64.to_le_bytes());
    assert_eq!(&bytes[24..32], &0x0112_1314u64.to_le_bytes());
    assert_eq!(&bytes[32..64], &[0xab; 32]);
    assert_eq!(VgoHeader::decode(&bytes).unwrap(), header);
}

#[test]
fn rejects_bad_headers_and_framing() {
    let limits = VgoLimits::default();
    let header = VgoHeader::new_v1(ObjectKind::WorldConfig, 1, 5, 4, Digest([7; 32]));
    let bytes = header.encode(&limits).unwrap();

    let mut bad_magic = bytes;
    bad_magic[0] = b'X';
    assert!(matches!(
        VgoHeader::decode(&bad_magic).unwrap_err(),
        ProtocolError::InvalidMagic { .. }
    ));

    let mut bad_version = bytes;
    bad_version[4] = 2;
    assert_eq!(
        VgoHeader::decode(&bad_version).unwrap_err(),
        ProtocolError::UnsupportedEnvelopeVersion(2)
    );

    let mut bad_codec = bytes;
    bad_codec[6] = 2;
    assert_eq!(
        VgoHeader::decode(&bad_codec).unwrap_err(),
        ProtocolError::UnsupportedCodec(2)
    );

    let mut bad_flags = bytes;
    bad_flags[7] = 1;
    assert_eq!(
        VgoHeader::decode(&bad_flags).unwrap_err(),
        ProtocolError::UnsupportedFlags(1)
    );

    let mut bad_kind = bytes;
    bad_kind[8] = 15;
    assert_eq!(
        VgoHeader::decode(&bad_kind).unwrap_err(),
        ProtocolError::UnknownObjectKind(15)
    );

    let mut bad_reserved = bytes;
    bad_reserved[12] = 1;
    assert_eq!(
        VgoHeader::decode(&bad_reserved).unwrap_err(),
        ProtocolError::NonZeroReserved(1)
    );

    assert!(matches!(
        VgoHeader::decode(&bytes[..63]).unwrap_err(),
        ProtocolError::LengthMismatch(_)
    ));

    let mut file = bytes.to_vec();
    file.extend_from_slice(&[1, 2, 3, 4]);
    let env = VgoEnvelope::parse(&file, &limits).unwrap();
    assert_eq!(*env.header(), header);
    assert_eq!(env.compressed_payload(), &[1, 2, 3, 4]);

    file.push(5);
    assert!(matches!(
        VgoEnvelope::parse(&file, &limits).unwrap_err(),
        ProtocolError::LengthMismatch(_)
    ));

    let trunc = &file[..63];
    assert!(matches!(
        VgoEnvelope::parse(trunc, &limits).unwrap_err(),
        ProtocolError::UnexpectedEof { .. }
    ));

    let tight = VgoLimits {
        max_uncompressed_bytes: 4,
        max_compressed_bytes: 100,
    };
    assert!(matches!(
        VgoEnvelope::parse(&file, &tight).unwrap_err(),
        ProtocolError::LengthLimitExceeded {
            field: "uncompressed_length",
            ..
        }
    ));
}

#[test]
fn digest_preimage_is_domain_separated() {
    let d = compute_content_digest(ObjectKind::Genome, 1, b"abc");
    let mut manual = blake3::Hasher::new();
    manual.update(b"VGO1");
    manual.update(&7u16.to_le_bytes());
    manual.update(&1u16.to_le_bytes());
    manual.update(b"abc");
    assert_eq!(d, Digest::from_bytes(*manual.finalize().as_bytes()));
    assert_ne!(d, compute_content_digest(ObjectKind::Genome, 2, b"abc"));
    assert_ne!(d, compute_content_digest(ObjectKind::VmPage, 1, b"abc"));
}

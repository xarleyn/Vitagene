use super::*;

#[test]
fn header_footer_and_index_roundtrip() {
    let header = VgsHeader::v1();
    let bytes = header.encode().unwrap();
    assert_eq!(bytes.len(), 32);
    assert_eq!(&bytes[0..8], b"VITASAVE");
    assert_eq!(VgsHeader::decode(&bytes).unwrap(), header);
    let mut bad = bytes;
    bad[0] = b'X';
    assert!(VgsHeader::decode(&bad).is_err());
    let mut bad_major = bytes;
    bad_major[8] = 3;
    assert!(VgsHeader::decode(&bad_major).is_err());

    let v2 = VgsHeader::v2();
    assert_eq!(VgsHeader::decode(&v2.encode().unwrap()).unwrap(), v2);

    let index = VgsIndex {
        version: 1,
        roots: vec![Digest([2; 32]), Digest([1; 32])],
        entries: vec![
            VgsIndexEntry {
                digest: Digest([2; 32]),
                offset: 32,
                record_length: 100,
            },
            VgsIndexEntry {
                digest: Digest([1; 32]),
                offset: 132,
                record_length: 90,
            },
        ],
    };
    let limits = VgsLimits::default();
    let index_bytes = index.encode(&limits).unwrap();
    let decoded = VgsIndex::decode(&index_bytes, &limits).unwrap();
    assert_eq!(decoded.roots, vec![Digest([1; 32]), Digest([2; 32])]);
    assert_eq!(decoded.entries[0].digest, Digest([1; 32]));
    assert_eq!(decoded.entries[1].digest, Digest([2; 32]));

    let footer = VgsFooter {
        index_offset: 222,
        index_length: index_bytes.len() as u64,
        total_file_length: 222 + index_bytes.len() as u64 + 64,
        index_digest: Digest::from_bytes(*blake3::hash(&index_bytes).as_bytes()),
    };
    let footer_bytes = footer.encode();
    assert_eq!(footer_bytes.len(), 64);
    assert_eq!(&footer_bytes[0..8], b"VGSEND01");
    assert_eq!(VgsFooter::decode(&footer_bytes).unwrap(), footer);

    let mut bad_footer = footer_bytes;
    bad_footer[63] ^= 1;
    assert!(VgsFooter::decode(&bad_footer).is_ok()); // digest is checked by reader
    let mut bad_layout = footer_bytes;
    bad_layout[24] ^= 1;
    assert!(VgsFooter::decode(&bad_layout).is_err());
}

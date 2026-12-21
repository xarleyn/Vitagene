use super::*;
use proptest::prelude::*;

fn encode(ids: &[u64]) -> Vec<u8> {
    let mut enc = Encoder::new();
    write(&mut enc, ids).unwrap();
    enc.into_bytes()
}

fn decode(bytes: &[u8]) -> Result<Vec<u64>, ProtocolError> {
    let mut dec = Decoder::new(bytes);
    let mut total = 0;
    let ids = read(&mut dec, u64::MAX - 1, u64::MAX, &mut total)?;
    dec.finish()?;
    assert_eq!(total, ids.len() as u64);
    Ok(ids)
}

#[test]
fn golden_dense_history_and_canonical_sparse_tie() {
    let dense = [12, 14, 19, 20, 33];
    let bytes = encode(&dense);
    assert_eq!(
        bytes,
        [
            5, 0, 0, 128, // bitmap, five IDs
            12, 0, 0, 0, 0, 0, 0, 0, // first
            3, 0, 0, 0, // bytes
            0x85, 0x01, 0x20,
        ]
    );
    assert_eq!(decode(&bytes).unwrap(), dense);
    // At 12 + 4 == 2 * 8 the list form wins.
    let sparse = [1, 25];
    let bytes = encode(&sparse);
    assert_eq!(&bytes[..4], &2u32.to_le_bytes());
    assert_eq!(decode(&bytes).unwrap(), sparse);
    assert_eq!(encode(&[1, 24])[3], 128);
    for ids in [
        vec![],
        vec![1],
        vec![1, u64::MAX - 2],
        vec![u64::MAX - 4, u64::MAX - 2],
    ] {
        assert_eq!(decode(&encode(&ids)).unwrap(), ids);
    }
}

#[test]
fn reject_forged_lengths_aliases_overflows_and_wrong_populations() {
    let bytes = encode(&[12, 14, 19, 20, 33]);
    for cut in 0..bytes.len() {
        assert!(decode(&bytes[..cut]).is_err());
    }
    for (offset, replacement) in [(0, 4), (0, 6), (4, 0), (12, 0), (16, 0x86), (18, 0)] {
        let mut bad = bytes.clone();
        bad[offset] = replacement;
        assert!(decode(&bad).is_err());
    }
    let mut bad = bytes.clone();
    bad[4..12].copy_from_slice(&(u64::MAX - 3).to_le_bytes());
    assert!(decode(&bad).is_err());
    let mut bad = bytes.clone();
    bad[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(decode(&bad).is_err());
    assert!(read(&mut Decoder::new(&bytes), 19, 99, &mut 0).is_err());
    assert!(read(&mut Decoder::new(&bytes), 98, 33, &mut 0).is_err());
    for ids in [
        [1, 1],
        [25, 1],
        [1, 2],
        [0, 25],
        [1, u64::MAX - 1],
        [1, u64::MAX],
    ] {
        let mut bad = Encoder::new();
        write_u64_vec(&mut bad, &ids, HISTORY).unwrap();
        assert!(decode(bad.as_bytes()).is_err());
    }
    let count = MAX_COMPONENT_PREDECESSORS as u32 + 1;
    assert!(matches!(
        decode(&count.to_le_bytes()),
        Err(ProtocolError::LengthLimitExceeded { .. })
    ));
    let mut total = MAX_TOTAL_PREDECESSORS - 5;
    read(&mut Decoder::new(&bytes), 99, 100, &mut total).unwrap();
    assert!(matches!(
        read(&mut Decoder::new(&bytes), 99, 100, &mut total),
        Err(ProtocolError::LengthLimitExceeded { .. })
    ));
}

#[test]
fn only_oversized_histories_may_use_compact_pages() {
    let mut state = OrganismStateV2 {
        next_organism_id: 4,
        components: vec![OrganismComponentV2 {
            id: 1,
            cells: vec![1],
            creation_tick: 0,
            predecessors: vec![],
        }],
        edges: vec![],
    };
    let mut original = state.encode_payload().unwrap();
    assert!(!state.requires_compact_history().unwrap());
    for (id, predecessors) in [(0, vec![]), (1, vec![0]), (1, vec![1]), (1, vec![4])] {
        let mut bad = state.clone();
        bad.components[0].id = id;
        bad.components[0].predecessors = predecessors;
        assert!(bad.encode_payload().is_err());
    }
    assert_eq!(&original[..2], &2u16.to_le_bytes());
    assert!(OrganismStateV2::decode_from_storage(&original, true).is_err());
    original[..2].copy_from_slice(&COMPACT_HISTORY_VERSION.to_le_bytes());
    assert!(OrganismStateV2::decode_payload(&original).is_err());
    assert!(OrganismStateV2::decode_from_storage(&original, true).is_err());
    // Exceed the original per-list limit while fitting in a single short page.
    state.next_organism_id = V2_MAX_ORGANISM_COMPONENTS as u64 + 3;
    state.components[0].predecessors = (2..state.next_organism_id).collect();
    assert!(state.requires_compact_history().unwrap());
    assert!(state.encode_payload().is_err());
    let (compact, forced) = state.encode_for_storage(true).unwrap();
    assert!(forced);
    assert_eq!(&compact[..2], &COMPACT_HISTORY_VERSION.to_le_bytes());
    assert!(compact.len() < PAGE_DATA_BYTES);
    assert!(OrganismStateV2::decode_payload(&compact).is_err());
    let restored = OrganismStateV2::decode_from_storage(&compact, true).unwrap();
    assert!(state == restored);
    assert!(restored.encode_for_storage(true).unwrap().0 == compact);
}

#[test]
fn measure_many_dense_groups_without_materializing_their_combined_history() {
    let dense: Vec<u64> = (1..=V2_MAX_ORGANISM_COMPONENTS as u64).collect();
    let plan = |groups| {
        EvolutionLayout::measure(
            groups,
            0,
            std::iter::repeat_n(dense.as_slice(), groups),
            |id| *id,
        )
    };
    assert!(!plan(31).unwrap().compact);
    let large = plan(32).unwrap();
    assert!(large.compact);
    assert_eq!(large.payload_bytes, 18 + 32 * (24 + 8 + 12 + 131_072));
    assert_eq!(large.largest_object_bytes, MAX_PAGE_RAW_BYTES);
    assert_eq!(plan(256).unwrap().predecessors, MAX_TOTAL_PREDECESSORS);
    assert!(plan(257).is_err());
    let sparse: Vec<u64> = dense.iter().map(|n| n * 100).collect();
    assert!(
        EvolutionLayout::measure(32, 0, std::iter::repeat_n(sparse.as_slice(), 32), |id| *id)
            .is_err()
    );
}

proptest! {
    #[test]
    fn arbitrary_shifted_sets_round_trip(
        base in 1u64..u64::MAX - 65536,
        offsets in proptest::collection::btree_set(0u16..8192, 0..300)
    ) {
        let ids: Vec<_> = offsets.into_iter().map(|x| base + u64::from(x)).collect();
        let bytes = encode(&ids);
        prop_assert_eq!(decode(&bytes).unwrap(), ids);
    }
}

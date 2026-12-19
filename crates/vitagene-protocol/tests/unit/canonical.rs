use super::*;

#[test]
fn primitives_roundtrip() {
    let mut enc = Encoder::new();
    enc.write_u8(0xab);
    enc.write_i8(-5);
    enc.write_u16(0x1234);
    enc.write_i16(-1234);
    enc.write_u32(0xdead_beef);
    enc.write_i32(-123_456);
    enc.write_u64(0x0123_4567_89ab_cdef);
    enc.write_i64(-9_876_543_210);
    enc.write_u128(0x0011_2233_4455_6677_8899_aabb_ccdd_eeff);
    enc.write_bool(true);
    enc.write_option_tag(false);
    enc.write_f32_finite(-0.0).unwrap();
    enc.write_f64_finite(1.5).unwrap();
    enc.write_str_u32("héllo", 16, "s").unwrap();
    let bytes = enc.into_bytes();

    let mut dec = Decoder::new(&bytes);
    assert_eq!(dec.read_u8().unwrap(), 0xab);
    assert_eq!(dec.read_i8().unwrap(), -5);
    assert_eq!(dec.read_u16().unwrap(), 0x1234);
    assert_eq!(dec.read_i16().unwrap(), -1234);
    assert_eq!(dec.read_u32().unwrap(), 0xdead_beef);
    assert_eq!(dec.read_i32().unwrap(), -123_456);
    assert_eq!(dec.read_u64().unwrap(), 0x0123_4567_89ab_cdef);
    assert_eq!(dec.read_i64().unwrap(), -9_876_543_210);
    assert_eq!(
        dec.read_u128().unwrap(),
        0x0011_2233_4455_6677_8899_aabb_ccdd_eeff
    );
    assert!(dec.read_bool().unwrap());
    assert!(!dec.read_option_tag().unwrap());
    let f = dec.read_f32_finite().unwrap();
    assert_eq!(f.to_bits(), (-0.0f32).to_bits());
    assert_eq!(dec.read_f64_finite().unwrap(), 1.5);
    assert_eq!(dec.read_string_u32(16, "s").unwrap(), "héllo");
    dec.finish().unwrap();
}

#[test]
fn u128_little_endian_roundtrip_and_truncation() {
    for value in [
        0u128,
        1u128,
        u128::MAX,
        0x0123_4567_89ab_cdef_fedc_ba98_7654_3210u128,
    ] {
        let mut enc = Encoder::new();
        enc.write_u128(value);
        let bytes = enc.into_bytes();
        assert_eq!(bytes, value.to_le_bytes());
        let mut dec = Decoder::new(&bytes);
        assert_eq!(dec.read_u128().unwrap(), value);
        dec.finish().unwrap();
    }
    let mut dec = Decoder::new(&[0xaa; 15]);
    assert_eq!(
        dec.read_u128().unwrap_err(),
        ProtocolError::UnexpectedEof {
            needed: 16,
            available: 15
        }
    );
}

#[test]
fn rejects_bad_tags_and_non_finite() {
    assert_eq!(
        Decoder::new(&[2]).read_bool().unwrap_err(),
        ProtocolError::InvalidBool(2)
    );
    assert_eq!(
        Decoder::new(&[2]).read_option_tag().unwrap_err(),
        ProtocolError::InvalidOptionTag(2)
    );
    let mut enc = Encoder::new();
    assert_eq!(
        enc.write_f32_finite(f32::NAN).unwrap_err(),
        ProtocolError::NonFiniteFloat
    );
    assert_eq!(
        enc.write_f64_finite(f64::INFINITY).unwrap_err(),
        ProtocolError::NonFiniteFloat
    );
    let nan_bytes = f64::NAN.to_bits().to_le_bytes();
    let mut dec = Decoder::new(&nan_bytes);
    assert_eq!(
        dec.read_f64_finite().unwrap_err(),
        ProtocolError::NonFiniteFloat
    );
}

#[test]
fn rejects_truncated_oversized_and_trailing() {
    let mut dec = Decoder::new(&[3, 0, 0, 0, 0xff, 0xee, 0xdd]);
    assert_eq!(
        dec.read_len_bytes_u32(2, "field").unwrap_err(),
        ProtocolError::LengthLimitExceeded {
            field: "field",
            actual: 3,
            limit: 2
        }
    );

    let mut dec = Decoder::new(&[10, 0, 0, 0, 1]);
    assert_eq!(
        dec.read_len_bytes_u32(16, "field").unwrap_err(),
        ProtocolError::UnexpectedEof {
            needed: 10,
            available: 1
        }
    );

    let mut dec = Decoder::new(&[0xff, 0xff]);
    assert!(matches!(
        dec.read_u32().unwrap_err(),
        ProtocolError::UnexpectedEof { .. }
    ));

    let dec = Decoder::new(&[1, 2, 3]);
    assert_eq!(dec.finish().unwrap_err(), ProtocolError::TrailingBytes(3));
}

#[test]
fn string_limits_and_utf8() {
    let mut enc = Encoder::new();
    assert_eq!(
        enc.write_str_u32("toolong", 3, "s").unwrap_err(),
        ProtocolError::LengthLimitExceeded {
            field: "s",
            actual: 7,
            limit: 3
        }
    );
    let mut dec = Decoder::new(&[2, 0, 0, 0, 0xff, 0xfe]);
    assert!(matches!(
        dec.read_string_u32(16, "s").unwrap_err(),
        ProtocolError::InvalidUtf8(_)
    ));
}

#[test]
fn ordering_helpers() {
    let items = [1, 2, 3];
    validate_strictly_sorted_by(&items, |x| *x, "ints").unwrap();
    assert_eq!(
        validate_strictly_sorted_by(&[1, 1], |x| *x, "ints").unwrap_err(),
        ProtocolError::DuplicateEntry("ints")
    );
    assert_eq!(
        validate_strictly_sorted_by(&[3, 2], |x| *x, "ints").unwrap_err(),
        ProtocolError::NonCanonicalOrdering("ints")
    );
    let mut shuffled = [3, 1, 2];
    sort_by_canonical_key(&mut shuffled, |x| *x);
    assert_eq!(shuffled, [1, 2, 3]);
}

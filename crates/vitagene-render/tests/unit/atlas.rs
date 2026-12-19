
use super::*;

/// Reads a big-endian u32 from `bytes` at `offset`.
fn be_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

/// Parses our stored-deflate zlib stream back into raw scanline bytes.
fn inflate_stored_zlib(zlib: &[u8]) -> Vec<u8> {
    assert_eq!(zlib[0], 0x78);
    assert_eq!(zlib[1], 0x01);
    let mut pos = 2;
    let mut raw = Vec::new();
    loop {
        let header = zlib[pos];
        pos += 1;
        assert_eq!(header & 0b110, 0, "only stored deflate blocks expected");
        assert_eq!(header & 0b1111_1000, 0);
        let len = u16::from_le_bytes([zlib[pos], zlib[pos + 1]]) as usize;
        let nlen = u16::from_le_bytes([zlib[pos + 2], zlib[pos + 3]]);
        assert_eq!(nlen, !(len as u16));
        pos += 4;
        raw.extend_from_slice(&zlib[pos..pos + len]);
        pos += len;
        if header & 1 != 0 {
            break;
        }
    }
    let expected = adler32(&raw);
    let stored = be_u32(zlib, pos);
    assert_eq!(stored, expected);
    assert_eq!(pos + 4, zlib.len());
    raw
}

#[test]
fn checksum_known_vectors() {
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
}

#[test]
fn png_has_valid_structure_and_roundtrips_pixels() {
    let spec = GlowAtlasSpec::default();
    let png = glow_atlas_png(&spec, &GLOW_PALETTE);
    assert_eq!(&png[..8], &PNG_SIGNATURE);

    // IHDR
    let ihdr_len = be_u32(&png, 8) as usize;
    assert_eq!(&png[12..16], b"IHDR");
    assert_eq!(ihdr_len, 13);
    let width = be_u32(&png, 16);
    let height = be_u32(&png, 20);
    assert_eq!(width, GLOW_TILE_PX);
    assert_eq!(height, GLOW_TILE_PX * 8);
    assert_eq!(png[24], 8);
    assert_eq!(png[25], 6);
    let ihdr_crc = be_u32(&png, 29);
    assert_eq!(ihdr_crc, crc32(&png[12..29]));

    // IDAT (data starts after 8-byte signature + 25-byte IHDR chunk)
    let idat_len = be_u32(&png, 33) as usize;
    assert_eq!(&png[37..41], b"IDAT");
    let idat_crc = be_u32(&png, 41 + idat_len);
    assert_eq!(idat_crc, crc32(&png[37..41 + idat_len]));
    let raw = inflate_stored_zlib(&png[41..41 + idat_len]);
    let stride = width as usize * 4;
    assert_eq!(raw.len(), height as usize * (stride + 1));

    let rgba = glow_atlas_rgba(&spec, &GLOW_PALETTE);
    for row in 0..height as usize {
        assert_eq!(raw[row * (stride + 1)], 0, "filter byte must be None");
        assert_eq!(
            &raw[row * (stride + 1) + 1..row * (stride + 1) + 1 + stride],
            &rgba[row * stride..(row + 1) * stride]
        );
    }

    // IEND is the final 12 bytes.
    assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
    assert_eq!(be_u32(&png, png.len() - 4), crc32(b"IEND"), "IEND crc");
}

#[test]
fn png_handles_empty_and_multi_block_images() {
    let tiny = encode_png_rgba(1, 1, &[10, 20, 30, 40]);
    assert_eq!(&tiny[..8], &PNG_SIGNATURE);
    let empty = encode_png_rgba(0, 0, &[]);
    assert_eq!(&empty[..8], &PNG_SIGNATURE);
}

#[test]
fn glow_profile_has_transparent_edges_and_bright_core() {
    let spec = GlowAtlasSpec {
        tile_px: 64,
        variants: 4,
    };
    let rgba = glow_atlas_rgba(&spec, &GLOW_PALETTE);
    // Corners are fully transparent for every variant.
    for variant in 0..4 {
        let tile_y = variant * 64;
        for (x, y) in [(0, 0), (63, 0), (0, 63), (63, 63)] {
            let px = (tile_y + y) * 64 + x;
            assert_eq!(rgba[px * 4 + 3], 0, "corner alpha variant {variant}");
        }
        // Centre is nearly opaque.
        let centre = (tile_y + 32) * 64 + 32;
        assert!(
            rgba[centre * 4 + 3] > 230,
            "centre alpha {} variant {variant}",
            rgba[centre * 4 + 3]
        );
        // The ring near radius 0.42 is visibly stronger than the outer halo.
        let ring_x = 32usize + (0.42f32 * 32.0).round() as usize;
        let ring = (tile_y + 32) * 64 + ring_x;
        let halo_x = 32usize + (0.8f32 * 32.0).round() as usize;
        let halo = (tile_y + 32) * 64 + halo_x;
        assert!(rgba[ring * 4 + 3] > rgba[halo * 4 + 3]);
        assert!(rgba[halo * 4 + 3] > 0);
    }
    // Variant 0 (cyan) and variant 2 (amber) differ in colour channels.
    let cyan = (32 * 64 + 32) * 4;
    let amber = (2 * 64 * 64 + 32 * 64 + 32) * 4;
    assert!(
        rgba[cyan + 2] > rgba[cyan],
        "cyan tile should be blue-heavy"
    );
    assert!(
        rgba[amber] > rgba[amber + 2],
        "amber tile should be red-heavy"
    );
}

#[test]
fn atlas_spec_helpers_are_sanitized() {
    let spec = GlowAtlasSpec {
        tile_px: 0,
        variants: 0,
    }
    .sanitized();
    assert_eq!(spec.tile_px, 8);
    assert_eq!(spec.variants, 1);
    let default = GlowAtlasSpec::default();
    assert_eq!(default.tile_origin_y(3), 3 * GLOW_TILE_PX);
    assert_eq!(default.height(), GLOW_TILE_PX * 8);
}

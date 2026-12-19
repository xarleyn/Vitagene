use super::*;

#[test]
fn padded_row_stride_aligns_to_256_bytes() {
    assert_eq!(padded_bytes_per_row(1, 4), 256);
    assert_eq!(padded_bytes_per_row(64, 4), 256);
    assert_eq!(padded_bytes_per_row(65, 4), 512);
    assert_eq!(padded_bytes_per_row(1920, 4), 7680);
    assert_eq!(padded_bytes_per_row(2560, 4), 10240);
}

#[test]
fn pack_rows_strips_padding_and_swizzles() {
    let mut source = vec![0u8; 256 * 2];
    // Row 0: pixel (R=1, G=2, B=3, A=4), then padding untouched.
    source[0..4].copy_from_slice(&[1, 2, 3, 4]);
    // Row 1 starts at the padded stride.
    source[256..260].copy_from_slice(&[10, 20, 30, 40]);

    let mut packed = Vec::new();
    pack_rows(&source, 1, 2, 256, true, &mut packed);
    assert_eq!(packed, vec![3, 2, 1, 4, 30, 20, 10, 40]);

    let mut passthrough = Vec::new();
    pack_rows(&source, 1, 2, 256, false, &mut passthrough);
    assert_eq!(passthrough, vec![1, 2, 3, 4, 10, 20, 30, 40]);
}

#[test]
fn gpu_gradient_readback_matches_shader() {
    let mut renderer = match OffscreenRenderer::new(64, 32) {
        Ok(renderer) => renderer,
        Err(OffscreenError::NoAdapter(message)) | Err(OffscreenError::DeviceRequest(message)) => {
            eprintln!("skipping GPU readback test: {message}");
            return;
        }
        Err(error) => panic!("unexpected renderer setup error: {error}"),
    };

    let frame = renderer.render_frame().expect("readback succeeds");
    assert_eq!(frame.width, 64);
    assert_eq!(frame.height, 32);
    assert_eq!(frame.pixels_bgra.len(), 64 * 32 * 4);

    let pixel = |x: usize, y: usize| -> [u8; 4] {
        let offset = (y * 64 + x) * 4;
        [
            frame.pixels_bgra[offset],
            frame.pixels_bgra[offset + 1],
            frame.pixels_bgra[offset + 2],
            frame.pixels_bgra[offset + 3],
        ]
    };

    // BGRA memory order: blue = 0.25, green = v, red = u, alpha = 1.
    let top_left = pixel(0, 0);
    let bottom_right = pixel(63, 31);
    assert!(
        (top_left[0] as i32 - 64).abs() <= 2,
        "top-left blue {top_left:?}"
    );
    assert!(top_left[1] <= 4, "top-left green {top_left:?}");
    assert!(top_left[2] <= 4, "top-left red {top_left:?}");
    assert_eq!(top_left[3], 255);

    assert!(
        (bottom_right[0] as i32 - 64).abs() <= 2,
        "bottom-right blue {bottom_right:?}"
    );
    assert!(
        (bottom_right[1] as i32 - 251).abs() <= 4,
        "bottom-right green {bottom_right:?}"
    );
    assert!(
        (bottom_right[2] as i32 - 253).abs() <= 4,
        "bottom-right red {bottom_right:?}"
    );
    assert_eq!(bottom_right[3], 255);
}

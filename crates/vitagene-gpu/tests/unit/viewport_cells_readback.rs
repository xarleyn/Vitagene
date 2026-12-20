use super::*;
use crate::{GRIDS, RESOLUTIONS};
use vitagene_gpu::FramePixelFormat;

#[test]
fn all_workloads_pack_distinct_visible_instances() {
    let mut bytes = Vec::new();
    for (width, height) in RESOLUTIONS {
        for ((cols, rows), expected) in GRIDS.into_iter().zip([10_000, 100_000]) {
            let grid = Grid {
                width,
                height,
                cols,
                rows,
            };
            grid.prepare(0, &mut bytes);
            assert_eq!(grid.count(), expected);
            assert_eq!(bytes.len(), expected as usize * INSTANCE_BYTES as usize);
            let mut last_pixel = None;
            for record in bytes.chunks_exact(INSTANCE_BYTES as usize) {
                let f32_at = |i: usize| f32::from_le_bytes(record[i..i + 4].try_into().unwrap());
                let (x, y) = (f32_at(0), f32_at(4));
                let (rx, ry) = (f32_at(8), f32_at(12));
                assert!(rx > 0.0 && ry > 0.0);
                assert!(x.abs() + rx < 1.0 && y.abs() + ry < 1.0);
                let col = ((1.0 + x) * 0.5 * width as f32) as u32;
                let row = ((1.0 - y) * 0.5 * height as f32) as u32;
                let pixel = row * width + col;
                assert!(last_pixel.is_none_or(|last| pixel > last));
                last_pixel = Some(pixel);
            }
        }
    }
}

#[test]
fn verification_rejects_repeated_pixels_wrong_order_and_short_rows() {
    let grid = Grid {
        width: 12,
        height: 8,
        cols: 2,
        rows: 1,
    };
    let mut image = RenderedFrame {
        width: grid.width,
        height: grid.height,
        pixels_bgra: [0, 0, 0, 255].repeat(12 * 8),
        pixel_format: FramePixelFormat::Bgra8Unorm,
    };
    let left = (4 * 12 + 3) * 4;
    let right = (4 * 12 + 9) * 4;
    image.pixels_bgra[left..left + 4].copy_from_slice(&[156, 223, 35, 255]);
    image.pixels_bgra[right..right + 4].copy_from_slice(&[51, 180, 242, 255]);
    assert!(grid.verify(0, &image, true).is_err());
    image.pixels_bgra[left + 4..left + 8].copy_from_slice(&[103, 148, 23, 255]);
    grid.verify(0, &image, true).unwrap();
    assert!(grid.verify(1, &image, false).is_err());
    image.pixels_bgra.swap(right, right + 2);
    assert!(grid.verify(0, &image, true).is_err());
    image.pixels_bgra.swap(right, right + 2);
    image.pixels_bgra.pop();
    assert!(grid.verify(0, &image, true).is_err());
}

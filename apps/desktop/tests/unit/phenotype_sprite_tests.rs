use super::*;
use vitagene_render::{PhenotypeVisual, Rgb8};

fn phenotype(shape: CellWallShape, radius: f32, angle: f32) -> CellPhenotypeInstance {
    let visual = PhenotypeVisual::from_parts(
        1,
        [211, 89, 23],
        38000,
        41000,
        shape.shape_class(),
        51234,
        None,
    );
    CellPhenotypeInstance::from_visual(&visual, radius, LodTier::Near, angle)
}

#[test]
fn sprite_channels_orientation_padding_and_inner_wall_are_preserved() {
    let body = phenotype(CellWallShape::Rod, 32.0, std::f32::consts::FRAC_PI_4);
    let key = SpriteKey::new(&body, 32.0, 1.0).unwrap();
    let image = key.raster(body).unwrap();
    let bytes = image.as_bytes(0).unwrap();
    let side = key.side() as usize;
    assert_eq!(bytes.len(), side * side * 4);
    let pixel = |x: isize, y: isize| {
        let center = (side / 2) as isize;
        let i = 4 * ((center + y) as usize * side + (center + x) as usize);
        &bytes[i..i + 4]
    };
    let center = pixel(0, 0);
    for (&actual, expected) in center.iter().zip([23, 89, 211, 235]) {
        assert!(actual.abs_diff(expected) <= 1);
    }
    assert!(pixel(18, -18)[3] > 220);
    assert_eq!(pixel(18, 18)[3], 0);
    assert!(pixel(20, -20)[0] > center[0]);
    let (pixels, trailing) = bytes.as_chunks::<4>();
    assert!(trailing.is_empty());
    assert!(pixels.iter().any(|p| p[3] > 0 && p[3] < 220));
    for shape in CellWallShape::ALL {
        let mut p = phenotype(shape, 64.0, 0.0);
        p.wall_waviness_q16 = 65536;
        p.screen_wall_px = 64.0 * 0.22;
        let key = SpriteKey::new(&p, 64.0, 1.0).unwrap();
        let sprite = key.raster(p).unwrap();
        let side = key.side() as usize;
        let (pixels, trailing) = sprite.as_bytes(0).unwrap().as_chunks::<4>();
        assert!(trailing.is_empty());
        assert_eq!(pixels.len(), side * side);
        for (index, pixel) in pixels.iter().enumerate() {
            if matches!(index % side, 0)
                || index % side == side - 1
                || index < side
                || index >= side * (side - 1)
            {
                assert_eq!(pixel[3], 0, "{shape:?} clipped at {index}");
            }
        }
    }
}

#[test]
fn key_depends_on_rendered_features_not_cell_id_or_invisible_heading() {
    let p = phenotype(CellWallShape::Wavy, 24.0, 0.0);
    let key = |p: CellPhenotypeInstance| SpriteKey::new(&p, 24.0, 1.0).unwrap();
    let k = key(p);
    assert_eq!(
        k,
        key(CellPhenotypeInstance {
            orientation_rad: 1.5,
            phenotype_digest: Some([7; 32]),
            ..p
        })
    );
    assert_ne!(
        k,
        key(CellPhenotypeInstance {
            color: Rgb8::new(1, 2, 3),
            ..p
        })
    );
    assert_ne!(
        k,
        key(CellPhenotypeInstance {
            shape_param_q16: 555,
            ..p
        })
    );
    assert_ne!(
        k,
        key(CellPhenotypeInstance {
            wall_waviness_q16: 5,
            ..p
        })
    );
    assert_ne!(
        k,
        key(CellPhenotypeInstance {
            screen_wall_px: 1.0,
            ..p
        })
    );
    assert_ne!(
        k,
        key(CellPhenotypeInstance {
            detail: PhenotypeShapeDetail::Simplified,
            ..p
        })
    );
    let rod = phenotype(CellWallShape::Rod, 24.0, 0.0);
    assert_ne!(
        key(rod),
        key(CellPhenotypeInstance {
            orientation_rad: 1.0,
            ..rod
        })
    );
    assert_eq!(
        key(rod),
        key(CellPhenotypeInstance {
            orientation_rad: std::f32::consts::PI,
            ..rod
        })
    );
    assert_eq!(SpriteKey::new(&p, 24.0, 2.0).unwrap().radius, 64);
    assert!(SpriteKey::new(&p, 33.0, 2.0).is_none());
    assert!(SpriteKey::new(&p, f32::NAN, 1.0).is_none());
}

#[test]
fn burst_is_bounded_and_repeated_pixels_share_the_same_gpui_image() {
    let mut sprites = PhenotypeSprites::default();
    let mut p = phenotype(CellWallShape::Lobed, 16.0, 0.0);
    let key = SpriteKey::new(&p, 16.0, 1.0).unwrap();
    sprites.begin_frame();
    let first = sprites.get(key, &p).unwrap();
    assert!(Arc::ptr_eq(&first, &sprites.get(key, &p).unwrap()));
    for i in 1..=MAX_RASTERS_PER_FRAME {
        p.shape_param_q16 = i as i32;
        let next = SpriteKey::new(&p, 16.0, 1.0).unwrap();
        assert_eq!(sprites.get(next, &p).is_some(), i < MAX_RASTERS_PER_FRAME);
    }
    assert_eq!(sprites.stats.rasters, MAX_RASTERS_PER_FRAME);
    assert!(Arc::ptr_eq(&first, &sprites.get(key, &p).unwrap()));
    for i in 0..100 {
        sprites.begin_frame();
        p.shape_param_q16 = i;
        let large = SpriteKey::new(&p, 64.0, 1.0).unwrap();
        assert!(sprites.get(large, &p).is_some());
        assert!(sprites.bytes <= MAX_BYTES && sprites.entries.len() <= MAX_ENTRIES);
    }
    assert!(!sprites.entries.contains_key(&key));
    assert_eq!(
        sprites.bytes,
        sprites
            .entries
            .values()
            .map(|entry| entry.image.as_bytes(0).unwrap().len())
            .sum::<usize>()
    );
}

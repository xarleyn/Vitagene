//! Deterministic phenotype preview renderer, cache/atlas and accessibility
//! tests (VIT-141).

use std::cell::Cell;
use std::sync::Arc;

use vitagene_render::{
    CellWallShape, PREVIEW_MIN_HIT_PX, PREVIEW_PALETTE_VERSION, PREVIEW_SIZE_MAX_PX,
    PREVIEW_SIZE_MIN_PX, PREVIEW_SIZES_PX, PhenotypeLoci, PhenotypeVisual, PreviewAtlas,
    PreviewCache, PreviewKey, PreviewLayout, PreviewLod, PreviewPattern, PreviewPigmentCast,
    PreviewTheme, describe_preview, render_preview, render_preview_optional, sanitize_preview_size,
    sanitize_preview_visual,
};

fn visual_for(
    rgb8: [u8; 3],
    shape_class: u8,
    wall_thickness_q16: i32,
    wall_waviness_q16: i32,
    shape_param_q16: i32,
) -> PhenotypeVisual {
    PhenotypeVisual::from_parts(
        1,
        rgb8,
        wall_thickness_q16,
        wall_waviness_q16,
        shape_class,
        shape_param_q16,
        None,
    )
}

/// Canonical five-shape set used by render and golden tests.
fn canonical_shape_visual(shape: u8) -> PhenotypeVisual {
    match shape {
        0 => visual_for([193, 177, 158], 0, 32_768, 32_768, 0), // Round, warm
        1 => visual_for([181, 255, 255], 1, 49_152, 49_152, 8_192), // Wavy, cool
        2 => visual_for([230, 160, 90], 2, 65_536, 49_152, 24_576), // Lobed, warm
        3 => visual_for([109, 129, 110], 3, 16_384, 0, 65_536), // Rod, neutral/mixed
        _ => visual_for([64, 72, 84], 4, 32_768, 0, 2),         // Polygon, dark
    }
}

/// Five pigment/colour sets spanning neutral, light warm, cool, deep warm and
/// low-luminance dark, so even grayscale/CVD renderings remain distinct.
fn five_colors() -> [[u8; 3]; 5] {
    [
        [128, 128, 128],
        [240, 210, 140],
        [181, 255, 255],
        [170, 95, 50],
        [56, 64, 78],
    ]
}

fn luma(pixel: [u8; 4]) -> u32 {
    (299 * u32::from(pixel[0]) + 587 * u32::from(pixel[1]) + 114 * u32::from(pixel[2]) + 500) / 1000
}

fn background_mask(raster: &vitagene_render::PreviewRaster) -> Vec<bool> {
    let bg = raster.theme().background_rgb();
    raster
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| pixel[..3] != bg)
        .collect()
}

fn mask_difference(a: &[bool], b: &[bool]) -> usize {
    a.iter()
        .zip(b)
        .filter(|(left, right)| left != right)
        .count()
}

fn mask_iou(a: &[bool], b: &[bool]) -> f32 {
    let mut intersection = 0u32;
    let mut union = 0u32;
    for (left, right) in a.iter().zip(b) {
        if *left || *right {
            union += 1;
        }
        if *left && *right {
            intersection += 1;
        }
    }
    intersection as f32 / union.max(1) as f32
}

#[test]
fn preview_key_contract_sanitizes_and_tracks_fallback_digest() {
    let invalid =
        PhenotypeVisual::from_parts(0, [10, 20, 30], 70_000, -5, 255, 999_999, Some([7u8; 32]));
    let key = PreviewKey::from_visual(&invalid, 0, PreviewTheme::Dark);
    assert_eq!(key.palette_version, PREVIEW_PALETTE_VERSION);
    assert_eq!(key.shape, CellWallShape::Polygon);
    assert_eq!(key.size_px, PREVIEW_SIZE_MIN_PX);
    assert_eq!(key.phenotype_digest, [7u8; 32]);

    let key_64 = PreviewKey::from_visual(&invalid, 64, PreviewTheme::Dark);
    let key_light = PreviewKey::from_visual(&invalid, 64, PreviewTheme::Light);
    assert_eq!(key_64.size_px, 64);
    assert_ne!(key_64, key_light);
    assert_eq!(
        PreviewKey::new(
            [7u8; 32],
            0,
            CellWallShape::Polygon,
            9999,
            PreviewTheme::Dark
        ),
        PreviewKey::new(
            [7u8; 32],
            1,
            CellWallShape::Polygon,
            PREVIEW_SIZE_MAX_PX,
            PreviewTheme::Dark
        )
    );

    let fallback = visual_for([10, 20, 30], 1, 32_768, 16_384, 0);
    let first = PreviewKey::from_visual(&fallback, 40, PreviewTheme::Dark);
    let second = PreviewKey::from_visual(&fallback, 40, PreviewTheme::Dark);
    assert_eq!(first, second, "fallback digest must be deterministic");
    assert_ne!(first.phenotype_digest, [7u8; 32]);

    let changed_rgb = visual_for([11, 20, 30], 1, 32_768, 16_384, 0);
    assert_ne!(
        first.phenotype_digest,
        PreviewKey::from_visual(&changed_rgb, 40, PreviewTheme::Dark).phenotype_digest
    );
    let changed_shape = visual_for([10, 20, 30], 2, 32_768, 16_384, 0);
    assert_ne!(
        first.phenotype_digest,
        PreviewKey::from_visual(&changed_shape, 40, PreviewTheme::Dark).phenotype_digest
    );

    assert_eq!(
        PreviewKey::from_optional_visual(None, 64, PreviewTheme::Dark),
        PreviewKey::from_visual(&PhenotypeVisual::default(), 64, PreviewTheme::Dark)
    );
    assert_eq!(
        PreviewKey::from_optional_visual(Some(&fallback), 64, PreviewTheme::Light),
        PreviewKey::from_visual(&fallback, 64, PreviewTheme::Light)
    );
}

#[test]
fn default_invalid_and_truncated_inputs_do_not_panic() {
    let default_visual = PhenotypeVisual::default();
    let default_raster = render_preview(&default_visual, 64, PreviewTheme::Dark);
    assert_eq!(default_raster.size_px(), 64);
    assert_eq!(default_raster.pixels.len(), 64 * 64 * 4);
    assert!(
        default_raster
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[3] == 255)
    );
    assert_eq!(
        default_raster.pixel(0, 0),
        Some([0x05, 0x09, 0x0F, 255]),
        "corner must be the dark theme background"
    );
    assert_eq!(default_raster.key.palette_version, 1);
    assert_eq!(default_raster.description.shape_label, "Round");
    assert_eq!(default_raster.description.shape_glyph, "●");
    assert_eq!(
        default_raster.description.pigment_cast,
        PreviewPigmentCast::Neutral
    );
    assert_eq!(default_raster.description.pattern, PreviewPattern::Solid);
    assert_eq!(default_raster.description.color_hex, "#808080");
    assert_eq!(default_raster.description.wall_thickness_percent, 0);
    assert_eq!(default_raster.description.accessible_role(), "img");
    assert!(!default_raster.description.aria_label.is_empty());
    assert!(!default_raster.description.alt_text.is_empty());

    // Absent (None), malformed and truncated-digest inputs all behave like
    // neutral sanitized data and never panic.
    let optional_none = render_preview_optional(None, 64, PreviewTheme::Dark);
    assert_eq!(optional_none, default_raster);

    let invalid = PhenotypeVisual {
        palette_version: 0,
        rgb8: [9, 8, 7],
        wall_thickness_q16: i32::MAX,
        wall_waviness_q16: i32::MIN,
        shape_class: 250,
        shape_param_q16: i32::MIN,
        phenotype_digest: None,
    };
    let sanitized = invalid.sanitized();
    assert_eq!(sanitize_preview_visual(Some(&invalid)), sanitized);
    assert_eq!(sanitize_preview_visual(None), PhenotypeVisual::default());
    let invalid_raster = render_preview(&invalid, 40, PreviewTheme::Light);
    let sanitized_raster = render_preview(&sanitized, 40, PreviewTheme::Light);
    assert_eq!(invalid_raster.pixels, sanitized_raster.pixels);
    assert_eq!(invalid_raster.key.palette_version, PREVIEW_PALETTE_VERSION);
    assert_eq!(invalid_raster.description.shape_label, "Polygon");
    assert_eq!(invalid_raster.description.shape_class, 4);
    assert_eq!(invalid_raster.description.wall_thickness_percent, 100);
    assert_eq!(invalid_raster.description.wall_waviness_percent, 0);
    assert_eq!(invalid_raster.description.theme, PreviewTheme::Light);

    let no_digest = PhenotypeVisual {
        phenotype_digest: None,
        ..default_visual
    };
    let truncated_digest = PhenotypeVisual {
        phenotype_digest: Some([0; 32]),
        ..default_visual
    };
    let a = render_preview(&no_digest, 24, PreviewTheme::Dark);
    let b = render_preview(&no_digest, 24, PreviewTheme::Dark);
    let c = render_preview(&truncated_digest, 24, PreviewTheme::Dark);
    assert_eq!(a, b);
    assert_eq!(
        a.pixels, c.pixels,
        "pixels depend on fields, not digest bytes"
    );
    assert_ne!(a.key.phenotype_digest, c.key.phenotype_digest);

    // Invalid/zero/oversized sizes clamp instead of panicking.
    assert_eq!(sanitize_preview_size(0), PREVIEW_SIZE_MIN_PX);
    assert_eq!(sanitize_preview_size(7), PREVIEW_SIZE_MIN_PX);
    assert_eq!(sanitize_preview_size(64), 64);
    assert_eq!(sanitize_preview_size(u16::MAX), PREVIEW_SIZE_MAX_PX);
    for size in [0, 1, 7, 8, 17, 64, 256, u16::MAX] {
        let raster = render_preview(&default_visual, size, PreviewTheme::Dark);
        let expected = sanitize_preview_size(size);
        assert_eq!(raster.size_px(), expected);
        assert_eq!(
            raster.pixels.len(),
            usize::from(expected) * usize::from(expected) * 4
        );
    }
}

#[test]
fn five_shapes_and_sizes_are_deterministic_and_distinct() {
    let mut masks = Vec::new();
    for shape in 0..5u8 {
        let visual = canonical_shape_visual(shape);
        let raster = render_preview(&visual, 64, PreviewTheme::Dark);
        let repeat = render_preview(&visual, 64, PreviewTheme::Dark);
        assert_eq!(raster, repeat);
        assert_eq!(raster.lod(), PreviewLod::Detailed);
        assert_eq!(raster.description.shape_label, visual.shape().label());
        assert_eq!(raster.description.shape_glyph, visual.shape().glyph());
        assert_eq!(raster.description.shape_class, shape);
        let description = describe_preview(Some(&visual), 64, PreviewTheme::Dark);
        assert_eq!(description, raster.description);
        assert!(description.aria_label.contains(visual.shape().label()));
        assert!(description.aria_label.contains(visual.shape().glyph()));
        assert!(description.aria_label.contains("palette v1"));
        assert!(description.alt_text.contains(description.pattern.label()));
        assert!(!description.aria_label.to_lowercase().contains("alive"));
        assert!(!description.aria_label.to_lowercase().contains("predator"));
        assert!(!description.alt_text.to_lowercase().contains("status"));
        let mask = background_mask(&raster);
        let covered = mask.iter().filter(|&&value| value).count();
        assert!(covered > 100, "shape {shape} covers {covered} px");
        masks.push(mask);

        let png = raster.to_png();
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        assert_eq!(png, repeat.to_png());
        let ppm = raster.to_ppm();
        assert!(ppm.starts_with(b"P6\n64 64\n255\n"));
        assert_eq!(ppm.len(), b"P6\n64 64\n255\n".len() + 64 * 64 * 3);

        for size in PREVIEW_SIZES_PX {
            let sized = render_preview(&visual, size, PreviewTheme::Dark);
            assert_eq!(sized.size_px(), size);
            assert_eq!(sized.width(), u32::from(size));
            assert_eq!(sized.height(), u32::from(size));
            assert_eq!(
                sized.pixels.len(),
                usize::from(size) * usize::from(size) * 4
            );
            assert_eq!(sized.lod(), PreviewLod::for_size(size));
        }
    }
    for first in 0..masks.len() {
        for second in first + 1..masks.len() {
            let difference = mask_difference(&masks[first], &masks[second]);
            let iou = mask_iou(&masks[first], &masks[second]);
            assert!(
                difference > 150 && iou < 0.97,
                "shapes {first} and {second} too similar: diff={difference} iou={iou}"
            );
        }
    }

    // Small (16 px) silhouettes remain distinguishable too, with Compact LOD.
    let small_masks: Vec<Vec<bool>> = (0..5u8)
        .map(|shape| {
            let raster = render_preview(&canonical_shape_visual(shape), 16, PreviewTheme::Dark);
            assert_eq!(raster.lod(), PreviewLod::Compact);
            background_mask(&raster)
        })
        .collect();
    for first in 0..small_masks.len() {
        for second in first + 1..small_masks.len() {
            assert!(
                mask_difference(&small_masks[first], &small_masks[second]) > 8,
                "16 px shapes {first} and {second} must stay distinct"
            );
        }
    }
}

#[test]
fn lod_tiers_simplify_geometry_and_wall_precision() {
    assert_eq!(PreviewLod::for_size(8), PreviewLod::Compact);
    assert_eq!(PreviewLod::for_size(16), PreviewLod::Compact);
    assert_eq!(PreviewLod::for_size(17), PreviewLod::Standard);
    assert_eq!(PreviewLod::for_size(24), PreviewLod::Standard);
    assert_eq!(PreviewLod::for_size(32), PreviewLod::Standard);
    assert_eq!(PreviewLod::for_size(33), PreviewLod::Detailed);
    assert_eq!(PreviewLod::for_size(40), PreviewLod::Detailed);
    assert_eq!(PreviewLod::for_size(64), PreviewLod::Detailed);
    assert_eq!(PreviewLod::for_size(256), PreviewLod::Detailed);

    assert!(PreviewLod::Compact.boundary_segments() < PreviewLod::Standard.boundary_segments());
    assert!(PreviewLod::Standard.boundary_segments() < PreviewLod::Detailed.boundary_segments());
    assert!(PreviewLod::Compact.wall_quantum_q16() > PreviewLod::Standard.wall_quantum_q16());
    assert!(PreviewLod::Standard.wall_quantum_q16() > PreviewLod::Detailed.wall_quantum_q16());
    assert!(PreviewLod::Compact.supersampling() <= PreviewLod::Detailed.supersampling());
    assert_eq!(PreviewLod::Compact.label(), "compact");
    assert_eq!(PreviewLod::Standard.label(), "standard");
    assert_eq!(PreviewLod::Detailed.label(), "detailed");

    // Thick and thin walls are quantized differently by LOD tier but both
    // stay non-empty and deterministic.
    let thin = canonical_shape_visual(0);
    let thick = visual_for([193, 177, 158], 0, 65_536, 32_768, 0);
    for size in [16, 24, 64] {
        let thin_raster = render_preview(&thin, size, PreviewTheme::Dark);
        let thick_raster = render_preview(&thick, size, PreviewTheme::Dark);
        assert_ne!(thin_raster.pixels, thick_raster.pixels, "size {size}");
        assert_eq!(thin_raster.description.lod, PreviewLod::for_size(size));
    }
}

#[test]
fn cvd_noncolor_cues_and_contrast_hold_across_pigments_and_themes() {
    let casts = five_colors().map(|rgb| {
        let description = describe_preview(
            Some(&visual_for(rgb, 0, 32_768, 32_768, 0)),
            64,
            PreviewTheme::Dark,
        );
        (rgb, description)
    });
    let expected_casts = [
        PreviewPigmentCast::Neutral,
        PreviewPigmentCast::Warm,
        PreviewPigmentCast::Cool,
        PreviewPigmentCast::Warm,
        PreviewPigmentCast::Dark,
    ];
    for (index, ((rgb, description), expected)) in casts.iter().zip(expected_casts).enumerate() {
        assert_eq!(description.pigment_cast, expected, "colour {index} {rgb:?}");
        assert_eq!(description.pigment_label, expected.label());
        assert_eq!(description.pattern, expected.pattern());
        assert_eq!(description.pattern_label, expected.pattern().label());
        assert!(description.aria_label.contains(expected.label()));
        assert!(description.alt_text.contains(expected.pattern().label()));
        assert!(description.aria_label.contains(&description.color_hex));
        assert!(description.alt_text.contains("shape class 0"));
    }
    // All four pigment casts produce distinct patterns and labels.
    let pattern_set: std::collections::BTreeSet<PreviewPattern> = casts
        .iter()
        .map(|(_, description)| description.pattern)
        .collect();
    assert_eq!(pattern_set.len(), 4);
    let pattern_set: std::collections::BTreeSet<PreviewPigmentCast> = casts
        .iter()
        .map(|(_, description)| description.pigment_cast)
        .collect();
    assert_eq!(pattern_set.len(), 4);

    // Same shape, different pigment casts: grayscale portraits stay distinct
    // (pattern + contrast cues), and wall/body contrast is visible in pixels.
    let mut gray_raster_hashes = Vec::new();
    for theme in PreviewTheme::ALL {
        let bg = theme.background_rgb();
        let bg_luma = luma([bg[0], bg[1], bg[2], 255]);
        for (index, rgb) in five_colors().into_iter().enumerate() {
            let visual = visual_for(rgb, 0, 32_768, 32_768, 0);
            let raster = render_preview(&visual, 64, theme);
            let gray: Vec<u8> = raster
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .map(|pixel| {
                    luma([pixel[0], pixel[1], pixel[2], pixel[3]])
                        .try_into()
                        .unwrap_or(255)
                })
                .collect();
            gray_raster_hashes.push((theme, index, gray));

            // Exact body-ish and contrast-wall pixels both occur; corners stay
            // the theme background.
            let exact_bg = [bg[0], bg[1], bg[2], 255];
            assert_eq!(raster.pixel(0, 0), Some(exact_bg));
            let non_bg_lumas: Vec<u32> = raster
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|pixel| pixel[..3] != bg)
                .map(|pixel| luma([pixel[0], pixel[1], pixel[2], pixel[3]]))
                .collect();
            assert!(!non_bg_lumas.is_empty());
            let min_luma = *non_bg_lumas.iter().min().unwrap();
            let max_luma = *non_bg_lumas.iter().max().unwrap();
            assert!(
                max_luma.abs_diff(min_luma) >= 40,
                "theme {theme:?} colour {index}: luma range {min_luma}..{max_luma} (bg {bg_luma})"
            );
        }
    }
    for first in 0..gray_raster_hashes.len() {
        for second in first + 1..gray_raster_hashes.len() {
            let (theme_a, index_a, ref gray_a) = gray_raster_hashes[first];
            let (theme_b, index_b, ref gray_b) = gray_raster_hashes[second];
            if theme_a == theme_b {
                let differing = gray_a
                    .iter()
                    .zip(gray_b)
                    .filter(|(a, b)| a.abs_diff(**b) >= 8)
                    .count();
                assert!(
                    differing > 100,
                    "grayscale previews {index_a} vs {index_b} on {theme_a:?} too similar: {differing}"
                );
            }
        }
    }
}

#[test]
fn preview_cache_lru_stats_and_shared_handles() {
    let visuals: Vec<PhenotypeVisual> = (0..3u8)
        .map(|index| visual_for([100 + index * 20, 120, 140], 0, 32_768, 32_768, 0))
        .collect();
    let keys: Vec<PreviewKey> = visuals
        .iter()
        .map(|visual| PreviewKey::from_visual(visual, 24, PreviewTheme::Dark))
        .collect();

    let mut cache = PreviewCache::new(2);
    assert_eq!(cache.capacity(), 2);
    assert!(cache.is_empty());
    assert_eq!(cache.peek(&keys[0]).map(|r| r.size_px()), None);
    assert_eq!(cache.get(&keys[0]).map(|r| r.size_px()), None);
    assert_eq!(cache.stats().misses, 1);

    let calls = Cell::new(0u32);
    let ptr_a = {
        let a = cache.get_or_render(keys[0], || {
            calls.set(calls.get() + 1);
            render_preview(&visuals[0], 24, PreviewTheme::Dark)
        });
        assert_eq!(a.key, keys[0]);
        a as *const _
    };
    assert_eq!(calls.get(), 1);
    assert_eq!(cache.stats().hits, 0);
    assert_eq!(cache.stats().misses, 2);

    // Borrowed hit: no allocation, no re-render, touches LRU.
    let hit = cache.get(&keys[0]).unwrap();
    assert_eq!(hit as *const _, ptr_a);
    assert_eq!(calls.get(), 1);
    assert_eq!(cache.stats().hits, 1);

    // Second entry becomes MRU, so inserting a third with capacity 2 evicts A
    // after A was not touched again.
    {
        let b = cache.get_or_render(keys[1], || {
            calls.set(calls.get() + 1);
            render_preview(&visuals[1], 24, PreviewTheme::Dark)
        });
        assert_eq!(b.key, keys[1]);
    }
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.stats().misses, 3);
    {
        let c = cache.get_or_render(keys[2], || {
            calls.set(calls.get() + 1);
            render_preview(&visuals[2], 24, PreviewTheme::Dark)
        });
        assert_eq!(c.key, keys[2]);
    }
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.stats().evictions, 1);
    assert!(!cache.contains(&keys[0]));

    // Touch B (now LRU) then resolve shared handles; repeated hits share the
    // same raster allocation.
    let shared_b = cache.get_arc(&keys[1]).unwrap();
    let shared_b_again = cache.get_arc(&keys[1]).unwrap();
    assert!(Arc::ptr_eq(&shared_b, &shared_b_again));
    let ptr_b = Arc::as_ptr(&shared_b);
    let before = cache.stats();
    {
        let resolved = cache.resolve_arc(keys[1], || unreachable!("must be a cache hit"));
        assert_eq!(Arc::as_ptr(&resolved), ptr_b);
    }
    let after = cache.stats();
    assert_eq!(after.hits, before.hits + 1);
    assert_eq!(after.misses, before.misses);
    assert_eq!(Arc::as_ptr(&cache.get_arc(&keys[1]).unwrap()), ptr_b);

    // remove returns the handle; a freed slot is reused by the next insert
    // without evicting the remaining entry.
    let stats_before_peek = cache.stats();
    let evictions_before = stats_before_peek.evictions;
    assert!(cache.peek(&keys[2]).is_some());
    assert_eq!(cache.stats(), stats_before_peek);
    assert!(cache.remove(&keys[2]).is_some());
    assert!(!cache.contains(&keys[2]));
    assert_eq!(cache.len(), 1);
    let reinserted = cache.resolve_arc(keys[2], || {
        render_preview(&visuals[2], 24, PreviewTheme::Dark)
    });
    assert_eq!(reinserted.key, keys[2]);
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.stats().evictions, evictions_before);
    assert!(cache.contains(&keys[1]));
    cache.clear();
    assert!(cache.is_empty());
    assert_eq!(cache.capacity(), 2);
}

#[test]
fn preview_atlas_1000_thumbnails_cache_hits_without_new_allocations() {
    let visuals: Vec<PhenotypeVisual> = (0..1000u32)
        .map(|index| {
            let rgb = [
                (index % 251) as u8,
                ((index * 7 + 13) % 251) as u8,
                ((index * 13 + 29) % 251) as u8,
            ];
            let shape = (index % 5) as u8;
            visual_for(
                rgb,
                shape,
                8192 + (index % 3) as i32 * 16_384,
                16_384 + (index % 4) as i32 * 12_288,
                0,
            )
        })
        .collect();

    let mut atlas = PreviewAtlas::new(1024);
    let mut out: Vec<Arc<vitagene_render::PreviewRaster>> = Vec::with_capacity(1000);
    let first = atlas.render_batch(&visuals, 24, PreviewTheme::Dark, &mut out);
    assert_eq!(
        first,
        vitagene_render::PreviewBatchStats {
            total: 1000,
            hits: 0,
            misses: 1000,
            evictions: 0,
        }
    );
    assert_eq!(out.len(), 1000);
    assert_eq!(atlas.cache().len(), 1000);
    let out_capacity = out.capacity();
    let out_buffer = out.as_ptr();
    let pointers: Vec<*const vitagene_render::PreviewRaster> =
        out.iter().map(Arc::as_ptr).collect();
    let pixel_pointers: Vec<*const u8> = out.iter().map(|raster| raster.pixels.as_ptr()).collect();

    let second = atlas.render_batch(&visuals, 24, PreviewTheme::Dark, &mut out);
    assert_eq!(
        second,
        vitagene_render::PreviewBatchStats {
            total: 1000,
            hits: 1000,
            misses: 0,
            evictions: 0,
        }
    );
    assert_eq!(out.len(), 1000);
    assert_eq!(out.capacity(), out_capacity);
    assert_eq!(out.as_ptr(), out_buffer);
    for (index, raster) in out.iter().enumerate() {
        assert_eq!(Arc::as_ptr(raster), pointers[index]);
        assert_eq!(raster.pixels.as_ptr(), pixel_pointers[index]);
        assert_eq!(raster.size_px(), 24);
        assert_eq!(
            raster.key,
            PreviewAtlas::key_for(&visuals[index], 24, PreviewTheme::Dark)
        );
    }
    let stats = atlas.stats();
    assert_eq!(stats.hits, 1000);
    assert_eq!(stats.misses, 1000);
    assert_eq!(stats.inserts, 1000);
    assert_eq!(stats.evictions, 0);

    // Single-entry lookups hit the same stored allocation and default/optional
    // input resolves consistently without host access.
    let key0 = PreviewAtlas::key_for(&visuals[0], 24, PreviewTheme::Dark);
    assert!(Arc::ptr_eq(&atlas.get_arc(&key0).unwrap(), &out[0]));
    let default_key = PreviewAtlas::key_for_optional(None, 32, PreviewTheme::Light);
    {
        let default_raster = atlas.get_or_render_optional(None, 32, PreviewTheme::Light);
        assert_eq!(default_raster.description.shape_label, "Round");
        assert_eq!(default_raster.key, default_key);
    }
    assert!(atlas.contains(&default_key));
    let expected_default = render_preview_optional(None, 32, PreviewTheme::Light);
    let default_hit = atlas.get(&default_key).unwrap();
    assert_eq!(default_hit.pixels, expected_default.pixels);

    // The bounded LRU never exceeds capacity and counts evictions.
    let mut tiny = PreviewAtlas::new(64);
    let mut tiny_out = Vec::with_capacity(1000);
    let first = tiny.render_batch(&visuals, 16, PreviewTheme::Light, &mut tiny_out);
    assert_eq!(first.misses, 1000);
    assert_eq!(first.evictions, 936);
    assert_eq!(tiny.cache().len(), 64);
    let second = tiny.render_batch(&visuals, 16, PreviewTheme::Light, &mut tiny_out);
    assert_eq!(second.misses, 1000, "cyclic 1000 > 64 thrashes LRU");
    assert_eq!(second.hits, 0);
}

#[test]
fn preview_layout_descriptor_for_leaderboard_and_inspector() {
    let row = PreviewLayout::leaderboard_row(PreviewTheme::Dark);
    assert_eq!(row.size_px, 24);
    assert!(row.size_px >= PREVIEW_MIN_HIT_PX);
    assert_eq!(row.hit_target_size_px(), PREVIEW_MIN_HIT_PX);
    assert_eq!(row.gap_px, 8);
    assert!(!row.show_label);
    assert_eq!(
        row.cell_rect(5, 3),
        vitagene_render::PreviewRect {
            x: 2 * (24 + 8),
            y: 24 + 8,
            width: 24,
            height: 24,
        }
    );
    assert_eq!(row.sheet_size_px(5, 3), (3 * 24 + 2 * 8, 2 * 24 + 8));
    assert_eq!(row.sheet_size_px(0, 3), (0, 0));

    let inspector = PreviewLayout::inspector(PreviewTheme::Light);
    assert_eq!(inspector.size_px, 64);
    assert!(inspector.show_label);
    assert_eq!(inspector.theme, PreviewTheme::Light);

    let tiny = PreviewLayout::thumbnail(0, PreviewTheme::Dark).sanitized();
    assert_eq!(tiny.size_px, PREVIEW_SIZE_MIN_PX);
    assert_eq!(tiny.hit_target_size_px(), PREVIEW_MIN_HIT_PX);
    let capped = PreviewLayout {
        size_px: 999,
        gap_px: 999,
        theme: PreviewTheme::Dark,
        show_label: false,
    }
    .sanitized();
    assert_eq!(capped.size_px, PREVIEW_SIZE_MAX_PX);
    assert_eq!(capped.gap_px, 64);
    assert_eq!(row.cell_rect(u32::MAX, 0).width, 24);
}

#[test]
fn phenotype_loci_visuals_render_without_changing_simulation_types() {
    let loci = PhenotypeLoci {
        pigment_warm: 32_768,
        pigment_cool: 16_384,
        pigment_dark: 8_192,
        pigment_sat: 49_152,
        wall_thickness: 32_768,
        wall_waviness: 32_768,
        shape_class: 1,
        shape_param: 0,
    };
    let visual = PhenotypeVisual::from_loci(&loci);
    let raster = render_preview(&visual, 40, PreviewTheme::Dark);
    assert_eq!(raster.description.shape_label, "Wavy");
    assert_eq!(raster.description.wall_thickness_percent, 50);
    assert_eq!(raster.description.wall_waviness_percent, 50);
    assert_eq!(
        raster.key,
        PreviewKey::from_visual(&visual, 40, PreviewTheme::Dark)
    );
    assert_eq!(
        raster,
        render_preview(&PhenotypeVisual::from_loci(&loci), 40, PreviewTheme::Dark)
    );
}

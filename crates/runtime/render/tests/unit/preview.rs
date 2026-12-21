use super::*;
use crate::phenotype_visual::PhenotypeVisual;

#[test]
fn fixed_trig_cardinal_and_diagonal_accuracy() {
    let (sin0, cos0) = sin_cos_q16(0);
    assert_eq!((sin0, cos0), (0, Q16_ONE));
    let (sin90, cos90) = sin_cos_q16(16_384);
    assert_eq!((sin90, cos90), (Q16_ONE, 0));
    let (sin180, cos180) = sin_cos_q16(32_768);
    assert_eq!((sin180, cos180), (0, -Q16_ONE));
    let (sin270, cos270) = sin_cos_q16(49_152);
    assert_eq!((sin270, cos270), (-Q16_ONE, 0));

    let (sin45, cos45) = sin_cos_q16(8_192);
    let expected = 46_341; // round(0.70710678 * 65536)
    assert!((sin45 - expected).abs() <= 4, "sin45 = {sin45}");
    assert!((cos45 - expected).abs() <= 4, "cos45 = {cos45}");
    let norm = (i128::from(sin45) * i128::from(sin45) + i128::from(cos45) * i128::from(cos45))
        * 1000
        / (i128::from(Q16_ONE) * i128::from(Q16_ONE));
    assert!((997..=1003).contains(&norm), "norm = {norm}");

    // Negative and wrapped turns agree with the canonical quarter.
    let (wrapped_sin, wrapped_cos) = sin_cos_q16(16_384 + 65_536 * 3);
    assert_eq!((wrapped_sin, wrapped_cos), (Q16_ONE, 0));
    let (neg_sin, neg_cos) = sin_cos_q16(-16_384);
    assert_eq!((neg_sin, neg_cos), (-Q16_ONE, 0));
}

#[test]
fn fallback_digest_is_deterministic_and_field_sensitive() {
    let visual = PhenotypeVisual::default();
    let first = preview_fallback_digest(&visual);
    assert_eq!(first, preview_fallback_digest(&visual));

    let mut changed = visual;
    changed.rgb8 = [visual.rgb8[0] + 1, visual.rgb8[1], visual.rgb8[2]];
    assert_ne!(first, preview_fallback_digest(&changed));

    let mut changed_shape = visual;
    changed_shape.shape_class = 2;
    assert_ne!(first, preview_fallback_digest(&changed_shape));
}

#[test]
fn wall_color_contrasts_with_body_and_theme_background() {
    let samples = [
        [128, 128, 128],
        [193, 177, 158],
        [181, 255, 255],
        [109, 129, 110],
        [32, 32, 32],
    ];
    for theme in PreviewTheme::ALL {
        let bg_luma = luma8(theme.background_rgb());
        for body in samples {
            let body_luma = luma8(body);
            let wall = derive_wall_rgb(body, theme);
            let wall_luma = luma8(wall);
            assert!(
                wall_luma.abs_diff(body_luma) >= 40,
                "wall {wall:?} vs body {body:?} on {theme:?}"
            );
            assert!(
                wall_luma.abs_diff(bg_luma) >= 60,
                "wall {wall:?} vs bg on {theme:?}"
            );
        }
    }
}

#[test]
fn pattern_cues_are_distinct_per_pigment_cast() {
    let casts = [
        PreviewPigmentCast::Neutral,
        PreviewPigmentCast::Warm,
        PreviewPigmentCast::Cool,
        PreviewPigmentCast::Dark,
    ];
    for (index, first) in casts.iter().enumerate() {
        for second in &casts[index + 1..] {
            assert_ne!(first.pattern(), second.pattern());
            assert_ne!(first.label(), second.label());
        }
        let pattern = first.pattern();
        let matches = (0..8)
            .flat_map(|y| (0..8).map(move |x| (x, y)))
            .filter(|&(x, y)| pattern_matches(pattern, x, y))
            .count();
        if pattern == PreviewPattern::Solid {
            assert_eq!(matches, 0);
        } else {
            assert!(matches > 0, "pattern {pattern:?} must draw marks");
        }
    }
}

//! Golden artifacts for the deterministic phenotype preview renderer
//! (VIT-141): canonical RGBA PNGs plus a digest manifest covering all five
//! shapes, five colours, four wall thicknesses and all canonical sizes.
//!
//! Run with `UPDATE_VITAGENE_GOLDENS=1` to regenerate the files under
//! `tests/goldens/preview/` after an intentional renderer change.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use vitagene_render::{
    PREVIEW_SIZES_PX, PhenotypeVisual, PreviewKey, PreviewTheme, adler32, crc32, render_preview,
};

const FIVE_COLORS: [[u8; 3]; 5] = [
    [128, 128, 128],
    [240, 210, 140],
    [181, 255, 255],
    [170, 95, 50],
    [56, 64, 78],
];

const THICKNESS_SWEEP: [i32; 4] = [0, 21_845, 43_690, 65_536];

fn update_goldens() -> bool {
    std::env::var_os("UPDATE_VITAGENE_GOLDENS").is_some()
}

fn goldens_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("goldens")
        .join("preview")
}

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

fn canonical_shape_visual(shape: u8) -> PhenotypeVisual {
    match shape {
        0 => visual_for([193, 177, 158], 0, 32_768, 32_768, 0),
        1 => visual_for([181, 255, 255], 1, 49_152, 49_152, 8_192),
        2 => visual_for([230, 160, 90], 2, 65_536, 49_152, 24_576),
        3 => visual_for([109, 129, 110], 3, 16_384, 0, 65_536),
        _ => visual_for([64, 72, 84], 4, 32_768, 0, 2),
    }
}

#[derive(Clone)]
struct GoldenCase {
    id: String,
    visual: PhenotypeVisual,
    size_px: u16,
    theme: PreviewTheme,
}

fn manifest_cases() -> Vec<GoldenCase> {
    let mut cases = Vec::new();
    // 5 shapes x 4 canonical sizes.
    for shape in 0..5u8 {
        let visual = canonical_shape_visual(shape);
        for size in PREVIEW_SIZES_PX {
            cases.push(GoldenCase {
                id: format!("shape_{}_size_{}", shape, size),
                visual,
                size_px: size,
                theme: PreviewTheme::Dark,
            });
        }
    }
    // 5 pigment/colour sets on Round 40 px.
    for (index, rgb) in FIVE_COLORS.into_iter().enumerate() {
        cases.push(GoldenCase {
            id: format!("color_{}_round40", index),
            visual: visual_for(rgb, 0, 32_768, 32_768, 0),
            size_px: 40,
            theme: PreviewTheme::Dark,
        });
    }
    // 4 wall thickness presets on Wavy 64 px.
    for (index, thickness) in THICKNESS_SWEEP.into_iter().enumerate() {
        cases.push(GoldenCase {
            id: format!("thickness_{}_wavy64", index),
            visual: visual_for([230, 160, 90], 1, thickness, 49_152, 8_192),
            size_px: 64,
            theme: PreviewTheme::Dark,
        });
    }
    // Both themes on Lobed 64 px.
    for theme in PreviewTheme::ALL {
        cases.push(GoldenCase {
            id: format!("theme_{}_lobed64", theme.label()),
            visual: canonical_shape_visual(2),
            size_px: 64,
            theme,
        });
    }
    cases
}

fn png_goldens() -> Vec<(String, PhenotypeVisual, u16, PreviewTheme)> {
    let mut files = Vec::new();
    for shape in 0..5u8 {
        let label = canonical_shape_visual(shape).shape().label().to_lowercase();
        files.push((
            format!("{label}_64_dark.png"),
            canonical_shape_visual(shape),
            64,
            PreviewTheme::Dark,
        ));
    }
    for size in [16u16, 24, 40] {
        files.push((
            format!("round_{size}_dark.png"),
            canonical_shape_visual(0),
            size,
            PreviewTheme::Dark,
        ));
    }
    files.push((
        "round_64_light.png".to_owned(),
        canonical_shape_visual(0),
        64,
        PreviewTheme::Light,
    ));
    files
}

fn hex_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xCBF2_9CE4_8422_2325u64;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
    }
    hash
}

fn build_manifest() -> String {
    let mut out = String::new();
    out.push_str("# vitagene-render preview goldens v1\n");
    out.push_str("# id|shape|rgb|wall_thickness_q16|wall_waviness_q16|shape_param_q16|size|theme|bytes|crc32|adler32|fnv1a64|key_digest\n");
    for case in manifest_cases() {
        let raster = render_preview(&case.visual, case.size_px, case.theme);
        let visual = case.visual.sanitized();
        out.push_str(&format!(
            "{}|{}|#{:02X}{:02X}{:02X}|{}|{}|{}|{}|{}|{}|{:08x}|{:08x}|{:016x}|{}\n",
            case.id,
            visual.shape().label(),
            visual.rgb8[0],
            visual.rgb8[1],
            visual.rgb8[2],
            visual.wall_thickness_q16,
            visual.wall_waviness_q16,
            visual.shape_param_q16,
            raster.size_px(),
            raster.theme().label(),
            raster.pixels.len(),
            crc32(&raster.pixels),
            adler32(&raster.pixels),
            fnv1a64(&raster.pixels),
            hex_bytes(
                &PreviewKey::from_visual(&case.visual, case.size_px, case.theme).phenotype_digest
            ),
        ));
    }
    out
}

#[test]
fn preview_golden_pngs_match_committed_artifacts() {
    let dir = goldens_dir();
    if update_goldens() {
        fs::create_dir_all(&dir).expect("create golden directory");
    }
    for (name, visual, size, theme) in png_goldens() {
        let raster = render_preview(&visual, size, theme);
        let png = raster.to_png();
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        let path = dir.join(&name);
        if update_goldens() {
            fs::write(&path, &png).expect("write golden png");
        } else {
            let expected = fs::read(&path).unwrap_or_else(|error| {
                panic!(
                    "missing golden {}: {error}; run UPDATE_VITAGENE_GOLDENS=1 cargo test -p vitagene-render --test preview_goldens",
                    path.display()
                )
            });
            assert_eq!(
                png, expected,
                "golden PNG mismatch for {}; regenerate with UPDATE_VITAGENE_GOLDENS=1",
                name
            );
        }
    }
}

#[test]
fn preview_golden_manifest_covers_matrix_and_matches() {
    let dir = goldens_dir();
    let path = dir.join("manifest.txt");
    let manifest = build_manifest();
    if update_goldens() {
        fs::create_dir_all(&dir).expect("create golden directory");
        fs::write(&path, manifest.as_bytes()).expect("write golden manifest");
    } else {
        let expected = fs::read(&path).unwrap_or_else(|error| {
            panic!(
                "missing golden {}: {error}; run UPDATE_VITAGENE_GOLDENS=1 cargo test -p vitagene-render --test preview_goldens",
                path.display()
            )
        });
        assert_eq!(
            manifest.as_bytes(),
            expected.as_slice(),
            "preview golden manifest mismatch; regenerate with UPDATE_VITAGENE_GOLDENS=1"
        );
    }

    let cases = manifest_cases();
    let shapes: BTreeSet<u8> = cases
        .iter()
        .map(|case| case.visual.sanitized().shape_class)
        .collect();
    assert_eq!(shapes, BTreeSet::from([0, 1, 2, 3, 4]));
    let colors: BTreeSet<[u8; 3]> = cases
        .iter()
        .map(|case| case.visual.sanitized().rgb8)
        .collect();
    for color in FIVE_COLORS {
        assert!(colors.contains(&color), "missing colour {color:?}");
    }
    let thicknesses: BTreeSet<i32> = cases
        .iter()
        .filter(|case| case.id.starts_with("thickness_"))
        .map(|case| case.visual.sanitized().wall_thickness_q16)
        .collect();
    assert_eq!(
        thicknesses,
        THICKNESS_SWEEP.iter().copied().collect::<BTreeSet<_>>()
    );
    let sizes: BTreeSet<u16> = cases
        .iter()
        .filter(|case| case.id.starts_with("shape_"))
        .map(|case| case.size_px)
        .collect();
    assert_eq!(sizes, PREVIEW_SIZES_PX.into_iter().collect::<BTreeSet<_>>());
    let themes: BTreeSet<&str> = cases
        .iter()
        .filter(|case| case.id.starts_with("theme_"))
        .map(|case| case.theme.label())
        .collect();
    assert_eq!(themes, BTreeSet::from(["dark", "light"]));
    assert_eq!(cases.len(), 5 * 4 + 5 + 4 + 2);
    assert_eq!(
        manifest
            .lines()
            .filter(|line| !line.starts_with('#'))
            .count(),
        cases.len()
    );
}

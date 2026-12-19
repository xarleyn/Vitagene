//! Widget and model tests for the GPUI phenotype preview crate (VIT-141).

use std::sync::Arc;

use gpui::{ImageFormat, TestApp};
use vitagene_render::{PhenotypeVisual, PreviewKey, PreviewLayout, PreviewTheme, render_preview};
use vitagene_ui_phenotype::{PhenotypePreview, PhenotypePreviewModel};

fn visual(rgb: [u8; 3], shape: u8) -> PhenotypeVisual {
    PhenotypeVisual::from_parts(
        1,
        rgb,
        32_768,
        32_768,
        shape,
        if shape == 4 { 2 } else { 0 },
        None,
    )
}

#[test]
fn preview_model_caches_images_and_bounds_image_map() {
    let a = visual([193, 177, 158], 0);
    let b = visual([181, 255, 255], 1);
    let c = visual([230, 160, 90], 2);

    let mut model = PhenotypePreviewModel::new(2);
    assert_eq!(model.capacity(), 2);
    let img_a = model.image_for_visual(&a, 24, PreviewTheme::Dark);
    assert_eq!(img_a.format, ImageFormat::Png);
    assert_eq!(
        img_a.bytes,
        render_preview(&a, 24, PreviewTheme::Dark).to_png()
    );
    assert_eq!(model.cached_images(), 1);

    let img_a2 = model.image_for_visual(&a, 24, PreviewTheme::Dark);
    assert!(Arc::ptr_eq(&img_a, &img_a2));
    let stats = model.stats();
    assert_eq!(stats.misses, 1);
    assert_eq!(stats.hits, 1);

    let img_b = model.image_for_visual(&b, 24, PreviewTheme::Dark);
    assert_eq!(
        img_b.bytes,
        render_preview(&b, 24, PreviewTheme::Dark).to_png()
    );
    assert_eq!(model.cached_images(), 2);

    let img_c = model.image_for_visual(&c, 24, PreviewTheme::Dark);
    assert_eq!(
        img_c.bytes,
        render_preview(&c, 24, PreviewTheme::Dark).to_png()
    );
    assert_eq!(model.cached_images(), 2, "image map stays bounded");
    assert_eq!(model.atlas().stats().evictions, 1);

    // Optional missing phenotype uses the neutral default and caches it.
    let default_a = model.image_for_optional(None, 24, PreviewTheme::Light);
    let default_b = model.image_for_optional(None, 24, PreviewTheme::Light);
    assert!(Arc::ptr_eq(&default_a, &default_b));
    assert_eq!(
        default_a.bytes,
        render_preview(&PhenotypeVisual::default(), 24, PreviewTheme::Light).to_png()
    );

    // A raster from a leaderboard batch can be wrapped without re-rendering.
    let raster = render_preview(&c, 40, PreviewTheme::Light);
    let via_raster = model.image_for_raster(&raster);
    assert_eq!(via_raster.bytes, raster.to_png());
    let via_visual = model.image_for_visual(&c, 40, PreviewTheme::Light);
    assert!(Arc::ptr_eq(&via_raster, &via_visual));
    assert_eq!(
        PreviewKey::from_visual(&c, 40, PreviewTheme::Light),
        raster.key
    );

    model.clear();
    assert_eq!(model.cached_images(), 0);
    assert!(model.atlas().cache().is_empty());
}

#[test]
fn widget_builds_accessible_layout_without_panicking() {
    let visual = visual([181, 255, 255], 1);
    let preview = PhenotypePreview::from_layout(
        PreviewLayout {
            size_px: 0,
            gap_px: 8,
            theme: PreviewTheme::Dark,
            show_label: true,
        },
        visual,
    );
    assert_eq!(preview.size_px(), vitagene_render::PREVIEW_SIZE_MIN_PX);
    assert!(preview.show_label());
    assert_eq!(preview.description().shape_label, "Wavy");
    assert_eq!(preview.description().accessible_role(), "img");
    assert!(preview.description().aria_label.contains("Wavy"));
    assert!(preview.description().alt_text.contains("stipple"));
    assert_eq!(
        preview.layout().size_px,
        vitagene_render::PREVIEW_SIZE_MIN_PX
    );
}

#[test]
fn gpui_widget_renders_and_reuses_cached_image() {
    let visual = visual([181, 255, 255], 1);
    let mut app = TestApp::new();
    let mut window = app.open_window(move |_, _| {
        PhenotypePreview::new(visual, 24, PreviewTheme::Dark)
            .with_element_id("leaderboard-preview-row-0")
            .with_label(true)
    });
    window.draw();

    let description = window.read(|view, _| view.description().clone());
    assert_eq!(description.shape_label, "Wavy");
    assert_eq!(description.palette_version, 1);
    assert!(description.aria_label.contains("24 px"));
    assert!(description.alt_text.contains("dark background"));

    let ptr_first = window.update(|view, _, _| Arc::as_ptr(&view.image()));
    let ptr_second = window.update(|view, _, _| Arc::as_ptr(&view.image()));
    assert_eq!(ptr_first, ptr_second);
    let stats = window.read(|view, _| view.model().stats());
    assert_eq!(stats.misses, 1, "one raster render for repeated frames");
    assert!(stats.hits >= 2, "image/atlas cache hits on repeated frames");

    window.update(|view, _, cx| {
        view.set_theme(PreviewTheme::Light, cx);
        view.set_layout(PreviewLayout::leaderboard_row(PreviewTheme::Light), cx);
    });
    window.draw();
    let (theme, size, desc) =
        window.read(|view, _| (view.theme(), view.size_px(), view.description().clone()));
    assert_eq!(theme, PreviewTheme::Light);
    assert_eq!(size, 24);
    assert!(desc.alt_text.contains("light background"));
    assert!(desc.alt_text.contains("24 px"));
}

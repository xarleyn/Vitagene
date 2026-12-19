//! Contract tests for design tokens v0, contrast and theme registration.

use gpui::{Hsla, TestAppContext, px, rgb};
use vitagene_ui_kit::theme::{
    FOCUS_RING_OFFSET_PX, FOCUS_RING_WIDTH_PX, LINE_HEIGHT_RATIO, MIN_HIT_AREA_PX, RADIUS_MD_PX,
    RADIUS_SM_PX, SPACING_GRID_PX, TOKEN_AMBER, TOKEN_BG, TOKEN_CYAN, TOKEN_LINE, TOKEN_MAGENTA,
    TOKEN_MUTED, TOKEN_PANEL, TOKEN_PANEL_ALT, TOKEN_SELECTION, TOKEN_TEAL, TOKEN_TEXT,
    TOKEN_VIEWPORT_BG, Theme,
};
use vitagene_ui_kit::{ActiveTheme, StatusTone};

fn expected(hex: u32) -> Hsla {
    rgb(hex).into()
}

fn srgb_to_linear(channel: u32) -> f64 {
    let s = f64::from(channel & 0xFF) / 255.0;
    if s <= 0.040_45 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

fn relative_luminance(hex: u32) -> f64 {
    let r = srgb_to_linear(hex >> 16);
    let g = srgb_to_linear(hex >> 8);
    let b = srgb_to_linear(hex);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn contrast_ratio(fg: u32, bg: u32) -> f64 {
    let a = relative_luminance(fg);
    let b = relative_luminance(bg);
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn theme_dark_uses_exact_design_tokens_v0() {
    let theme = Theme::dark();
    assert_eq!(theme.colors.bg, expected(TOKEN_BG));
    assert_eq!(theme.colors.panel, expected(TOKEN_PANEL));
    assert_eq!(theme.colors.panel_alt, expected(TOKEN_PANEL_ALT));
    assert_eq!(theme.colors.viewport_bg, expected(TOKEN_VIEWPORT_BG));
    assert_eq!(theme.colors.line, expected(TOKEN_LINE));
    assert_eq!(theme.colors.selection, expected(TOKEN_SELECTION));
    assert_eq!(theme.colors.cyan, expected(TOKEN_CYAN));
    assert_eq!(theme.colors.teal, expected(TOKEN_TEAL));
    assert_eq!(theme.colors.amber, expected(TOKEN_AMBER));
    assert_eq!(theme.colors.magenta, expected(TOKEN_MAGENTA));
    assert_eq!(theme.colors.text, expected(TOKEN_TEXT));
    assert_eq!(theme.colors.muted, expected(TOKEN_MUTED));

    assert_eq!(TOKEN_BG, 0x05_09_0F);
    assert_eq!(TOKEN_PANEL, 0x06_0C_14);
    assert_eq!(TOKEN_PANEL_ALT, 0x07_0E_17);
    assert_eq!(TOKEN_VIEWPORT_BG, 0x03_07_0D);
    assert_eq!(TOKEN_LINE, 0x18_30_42);
    assert_eq!(TOKEN_CYAN, 0x4D_E8_FF);
    assert_eq!(TOKEN_TEAL, 0x2A_E6_B4);
    assert_eq!(TOKEN_AMBER, 0xFF_C8_57);
    assert_eq!(TOKEN_MAGENTA, 0xFF_5C_D6);
    assert_eq!(TOKEN_TEXT, 0xD7_F3_FF);
    assert_eq!(TOKEN_MUTED, 0x6C_8C_A3);
    assert_eq!(TOKEN_SELECTION, 0x1D_3D_52);
}

#[test]
fn theme_metrics_match_design_tokens_v0() {
    let theme = Theme::dark();
    assert_eq!(theme.radii.sm, px(RADIUS_SM_PX));
    assert_eq!(theme.radii.md, px(RADIUS_MD_PX));
    assert_eq!(theme.spacing.grid, px(SPACING_GRID_PX));
    assert_eq!(theme.typography.line_height_ratio, LINE_HEIGHT_RATIO);
    assert!(theme.typography.line_height_ratio >= 1.4);
    assert_eq!(
        theme.typography.mono_family,
        vitagene_ui_kit::system_mono_family()
    );
    assert_eq!(theme.focus_ring.width, px(FOCUS_RING_WIDTH_PX));
    assert_eq!(theme.focus_ring.offset, px(FOCUS_RING_OFFSET_PX));
    assert_eq!(theme.focus_ring.color, theme.colors.cyan);
    assert!(theme.focus_ring.always_visible);
    assert_eq!(theme.min_hit_area, px(MIN_HIT_AREA_PX));
    assert_eq!(theme.min_hit_area, px(24.0));
    assert_eq!(theme.radii.sm, px(4.0));
    assert_eq!(theme.radii.md, px(8.0));
}

#[test]
fn text_and_accent_contrast_meets_wcag_contract() {
    // Normal text: >= 4.5:1 on every primary surface.
    for surface in [TOKEN_BG, TOKEN_PANEL, TOKEN_PANEL_ALT, TOKEN_SELECTION] {
        let ratio = contrast_ratio(TOKEN_TEXT, surface);
        assert!(
            ratio >= 4.5,
            "text contrast {ratio:.2} on surface {surface:#08x} is below 4.5"
        );
    }
    // Secondary text is used on panel surfaces (not on selection, where VIT-172
    // records the current 3.21:1 contrast debt).
    for surface in [TOKEN_BG, TOKEN_PANEL, TOKEN_PANEL_ALT] {
        let ratio = contrast_ratio(TOKEN_MUTED, surface);
        assert!(
            ratio >= 4.5,
            "muted contrast {ratio:.2} on surface {surface:#08x} is below 4.5"
        );
    }
    // Accents/icons/focus ring: >= 3:1 on panel surfaces.
    for accent in [TOKEN_CYAN, TOKEN_TEAL, TOKEN_AMBER, TOKEN_MAGENTA] {
        for surface in [TOKEN_BG, TOKEN_PANEL, TOKEN_PANEL_ALT] {
            let ratio = contrast_ratio(accent, surface);
            assert!(
                ratio >= 3.0,
                "accent {accent:#08x} contrast {ratio:.2} on {surface:#08x} is below 3.0"
            );
        }
    }
}

#[test]
fn status_tones_map_to_semantic_tokens_and_non_color_glyphs() {
    let theme = Theme::dark();
    assert_eq!(theme.colors.status(StatusTone::Neutral), theme.colors.muted);
    assert_eq!(theme.colors.status(StatusTone::Info), theme.colors.cyan);
    assert_eq!(theme.colors.status(StatusTone::Positive), theme.colors.teal);
    assert_eq!(theme.colors.status(StatusTone::Warning), theme.colors.amber);
    assert_eq!(
        theme.colors.status(StatusTone::Critical),
        theme.colors.magenta
    );
    for tone in StatusTone::ALL {
        assert!(
            !tone.default_glyph().trim().is_empty(),
            "tone {tone:?} needs a non-color glyph"
        );
    }
}

#[test]
fn init_registers_theme_as_gpui_global() {
    let app = TestAppContext::single();
    app.update(|cx| {
        vitagene_ui_kit::init(cx);
        assert_eq!(cx.global::<Theme>(), &Theme::dark());
        assert_eq!(cx.theme(), &Theme::dark());
    });
    app.update(|cx| cx.shutdown());
}

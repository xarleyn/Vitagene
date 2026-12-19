//! Vitagene design tokens v0 and theme access for GPUI.
//!
//! The values here are the normative tokens from
//! `docs/06-interface-gpui.md` §6.6. This module is the single source of truth
//! for the shared UI layer: new semantic tokens must be documented there (and
//! contrast-checked) before they are added here. No second palette or light
//! theme is introduced.

use gpui::{App, Global, Hsla, Pixels, px, rgb};

/// Window background token `bg`.
pub const TOKEN_BG: u32 = 0x05_09_0F;
/// Panel/card background token `panel`.
pub const TOKEN_PANEL: u32 = 0x06_0C_14;
/// Elevated/alternate panel background token `panel_alt`.
pub const TOKEN_PANEL_ALT: u32 = 0x07_0E_17;
/// Viewport background token, slightly darker than `bg`.
pub const TOKEN_VIEWPORT_BG: u32 = 0x03_07_0D;
/// Border/divider token `line`.
pub const TOKEN_LINE: u32 = 0x18_30_42;
/// Selected-row/selected-item surface already used by existing panels.
pub const TOKEN_SELECTION: u32 = 0x1D_3D_52;
/// Primary accent and focus-ring token `cyan`.
pub const TOKEN_CYAN: u32 = 0x4D_E8_FF;
/// Positive status/metric token `teal`.
pub const TOKEN_TEAL: u32 = 0x2A_E6_B4;
/// Warning/energy token `amber`.
pub const TOKEN_AMBER: u32 = 0xFF_C8_57;
/// Mutation/replay/selection accent token `magenta`.
pub const TOKEN_MAGENTA: u32 = 0xFF_5C_D6;
/// Primary text token `text`.
pub const TOKEN_TEXT: u32 = 0xD7_F3_FF;
/// Secondary/muted text token `muted`.
pub const TOKEN_MUTED: u32 = 0x6C_8C_A3;

/// Small corner radius token in logical pixels.
pub const RADIUS_SM_PX: f32 = 4.0;
/// Medium corner radius token in logical pixels.
pub const RADIUS_MD_PX: f32 = 8.0;

/// Base spacing grid in logical pixels.
pub const SPACING_GRID_PX: f32 = 8.0;
/// Half-step spacing (used sparingly for compact controls).
pub const SPACING_XS_PX: f32 = 4.0;
/// One grid step.
pub const SPACING_SM_PX: f32 = 8.0;
/// Two grid steps.
pub const SPACING_MD_PX: f32 = 16.0;
/// Three grid steps.
pub const SPACING_LG_PX: f32 = 24.0;

/// Sans UI text size token: small.
pub const FONT_UI_SM_PX: f32 = 12.0;
/// Sans UI text size token: base.
pub const FONT_UI_BASE_PX: f32 = 13.0;
/// Sans UI text size token: large.
pub const FONT_UI_LG_PX: f32 = 16.0;
/// Sans UI text size token: extra large.
pub const FONT_UI_XL_PX: f32 = 20.0;
/// Mono text size token: small.
pub const FONT_MONO_SM_PX: f32 = 11.0;
/// Mono text size token: base.
pub const FONT_MONO_BASE_PX: f32 = 12.0;
/// Mono text size token: large.
pub const FONT_MONO_LG_PX: f32 = 13.0;
/// Metric heading size token (uppercase, tracked).
pub const FONT_METRIC_LABEL_PX: f32 = 11.0;
/// Minimum line-height multiplier.
pub const LINE_HEIGHT_RATIO: f32 = 1.4;

/// Focus ring color token (2 px cyan, offset 2 px, always visible).
pub const FOCUS_RING_WIDTH_PX: f32 = 2.0;
/// Focus ring offset from the control bounds.
pub const FOCUS_RING_OFFSET_PX: f32 = 2.0;
/// Minimum pointer hit area from design tokens v0.
pub const MIN_HIT_AREA_PX: f32 = 24.0;

/// Semantic tone for statuses, badges and other UI indicators.
///
/// A tone is never the only carrier of meaning: every status also renders a
/// glyph and a text/aria label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StatusTone {
    Neutral,
    Info,
    Positive,
    Warning,
    Critical,
}

impl StatusTone {
    /// All tones in deterministic order.
    pub const ALL: [StatusTone; 5] = [
        StatusTone::Neutral,
        StatusTone::Info,
        StatusTone::Positive,
        StatusTone::Warning,
        StatusTone::Critical,
    ];

    /// Default non-color glyph for this tone.
    pub const fn default_glyph(self) -> &'static str {
        match self {
            StatusTone::Neutral => "•",
            StatusTone::Info => "i",
            StatusTone::Positive => "✓",
            StatusTone::Warning => "⚠",
            StatusTone::Critical => "✕",
        }
    }
}

/// Convert a `0xRRGGBB` design token into an [`Hsla`] color.
pub fn token_hsla(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// Semantic design-token colors (docs/06 §6.6).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Colors {
    /// Window background (`bg`).
    pub bg: Hsla,
    /// Panel/card background (`panel`).
    pub panel: Hsla,
    /// Elevated/alternate panel background (`panel_alt`).
    pub panel_alt: Hsla,
    /// Viewport/preview background.
    pub viewport_bg: Hsla,
    /// Border/divider (`line`).
    pub line: Hsla,
    /// Selected-row/item surface.
    pub selection: Hsla,
    /// Primary accent/focus ring (`cyan`).
    pub cyan: Hsla,
    /// Positive status/metric (`teal`).
    pub teal: Hsla,
    /// Warning/energy (`amber`).
    pub amber: Hsla,
    /// Mutation/replay/selection accent (`magenta`).
    pub magenta: Hsla,
    /// Primary text (`text`).
    pub text: Hsla,
    /// Secondary/muted text (`muted`).
    pub muted: Hsla,
}

impl Colors {
    /// Construct the normative v0 palette.
    pub fn v0() -> Self {
        Self {
            bg: token_hsla(TOKEN_BG),
            panel: token_hsla(TOKEN_PANEL),
            panel_alt: token_hsla(TOKEN_PANEL_ALT),
            viewport_bg: token_hsla(TOKEN_VIEWPORT_BG),
            line: token_hsla(TOKEN_LINE),
            selection: token_hsla(TOKEN_SELECTION),
            cyan: token_hsla(TOKEN_CYAN),
            teal: token_hsla(TOKEN_TEAL),
            amber: token_hsla(TOKEN_AMBER),
            magenta: token_hsla(TOKEN_MAGENTA),
            text: token_hsla(TOKEN_TEXT),
            muted: token_hsla(TOKEN_MUTED),
        }
    }

    /// Resolve a semantic [`StatusTone`] to a v0 color token.
    pub fn status(&self, tone: StatusTone) -> Hsla {
        match tone {
            StatusTone::Neutral => self.muted,
            StatusTone::Info => self.cyan,
            StatusTone::Positive => self.teal,
            StatusTone::Warning => self.amber,
            StatusTone::Critical => self.magenta,
        }
    }
}

/// Corner radius tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Radii {
    /// Small radius: buttons, chips (4 px).
    pub sm: Pixels,
    /// Medium radius: panels, cards (8 px).
    pub md: Pixels,
}

/// Spacing tokens derived from the 8 px grid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spacing {
    /// Base grid step (8 px).
    pub grid: Pixels,
    /// Half-step spacing (4 px).
    pub xs: Pixels,
    /// One grid step (8 px).
    pub sm: Pixels,
    /// Two grid steps (16 px).
    pub md: Pixels,
    /// Three grid steps (24 px).
    pub lg: Pixels,
}

/// Typography tokens from docs/06 §6.6.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Typography {
    /// Sans UI size: small (12 px).
    pub ui_sm: Pixels,
    /// Sans UI size: base (13 px).
    pub ui_base: Pixels,
    /// Sans UI size: large (16 px).
    pub ui_lg: Pixels,
    /// Sans UI size: extra large (20 px).
    pub ui_xl: Pixels,
    /// Mono size: small (11 px).
    pub mono_sm: Pixels,
    /// Mono size: base (12 px).
    pub mono_base: Pixels,
    /// Mono size: large (13 px).
    pub mono_lg: Pixels,
    /// Uppercase metric heading size (11 px).
    pub metric_label: Pixels,
    /// Minimum line-height multiplier (>= 1.4).
    pub line_height_ratio: f32,
    /// System monospace family for numbers, IDs and code.
    pub mono_family: &'static str,
}

/// Resolve the system monospace font family for the current platform.
pub const fn system_mono_family() -> &'static str {
    if cfg!(target_os = "windows") {
        "Consolas"
    } else if cfg!(target_os = "macos") {
        "Menlo"
    } else {
        "monospace"
    }
}

/// Focus-ring specification (2 px cyan, 2 px offset, always visible).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FocusRing {
    /// Ring color (`cyan`).
    pub color: Hsla,
    /// Ring width (2 px).
    pub width: Pixels,
    /// Offset from the control bounds (2 px).
    pub offset: Pixels,
    /// Focus ring is never hidden for pointer users.
    pub always_visible: bool,
}

/// Shared Vitagene UI theme stored in GPUI's global state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    /// v0 color tokens.
    pub colors: Colors,
    /// Corner radii.
    pub radii: Radii,
    /// Spacing scale.
    pub spacing: Spacing,
    /// Typography tokens.
    pub typography: Typography,
    /// Focus-ring spec.
    pub focus_ring: FocusRing,
    /// Minimum pointer hit area (24x24 px).
    pub min_hit_area: Pixels,
}

impl Theme {
    /// Build the normative dark theme (design tokens v0).
    pub fn dark() -> Self {
        let colors = Colors::v0();
        Self {
            colors,
            radii: Radii {
                sm: px(RADIUS_SM_PX),
                md: px(RADIUS_MD_PX),
            },
            spacing: Spacing {
                grid: px(SPACING_GRID_PX),
                xs: px(SPACING_XS_PX),
                sm: px(SPACING_SM_PX),
                md: px(SPACING_MD_PX),
                lg: px(SPACING_LG_PX),
            },
            typography: Typography {
                ui_sm: px(FONT_UI_SM_PX),
                ui_base: px(FONT_UI_BASE_PX),
                ui_lg: px(FONT_UI_LG_PX),
                ui_xl: px(FONT_UI_XL_PX),
                mono_sm: px(FONT_MONO_SM_PX),
                mono_base: px(FONT_MONO_BASE_PX),
                mono_lg: px(FONT_MONO_LG_PX),
                metric_label: px(FONT_METRIC_LABEL_PX),
                line_height_ratio: LINE_HEIGHT_RATIO,
                mono_family: system_mono_family(),
            },
            focus_ring: FocusRing {
                color: colors.cyan,
                width: px(FOCUS_RING_WIDTH_PX),
                offset: px(FOCUS_RING_OFFSET_PX),
                always_visible: true,
            },
            min_hit_area: px(MIN_HIT_AREA_PX),
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::dark()
    }
}

impl Global for Theme {}

/// Convenience accessor for the active theme from GPUI contexts.
pub trait ActiveTheme {
    /// Return the active [`Theme`] registered by [`crate::init`].
    fn theme(&self) -> &Theme;
}

impl ActiveTheme for App {
    fn theme(&self) -> &Theme {
        self.global::<Theme>()
    }
}

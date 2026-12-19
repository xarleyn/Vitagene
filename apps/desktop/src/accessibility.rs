//! Accessibility baseline and AccessKit wiring state (`docs/06` §6.6, §6.9;
//! `docs/research/visual-encoding.md` §3.3; VIT-118).
//!
//! GPUI 0.3 builds a real `accesskit::TreeUpdate` through its built-in
//! AccessKit support; the desktop shell opts every interactive control into
//! that tree with roles, names, descriptions, states, focus handles and a
//! deterministic tab order (`crate::a11y_ui`, `crate::shell::widgets`). No
//! external accessibility dependency is added beyond GPUI's own re-export.
//! This module keeps non-color status cues, visible focus-ring and contrast
//! tokens, CVD simulations and the honest spike state in one place so tests can
//! verify them headlessly. The wired tree is not a full WCAG/screen-reader
//! certification.

use vitagene_protocol::sim::SimState;

/// Focus ring: 2 px cyan `#4DE8FF`, offset 2 px, always visible.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FocusRingSpec {
    pub color: u32,
    pub width_px: f32,
    pub offset_px: f32,
    pub always_visible: bool,
}

pub const FOCUS_RING: FocusRingSpec = FocusRingSpec {
    color: 0x4DE8FF,
    width_px: 2.0,
    offset_px: 2.0,
    always_visible: true,
};

/// Minimum pointer hit area from design tokens v0.
pub const MIN_HIT_AREA_PX: f32 = 24.0;

/// Design tokens used by contrast checks (`docs/06` §6.6).
pub const TOKEN_BG: u32 = 0x05090F;
pub const TOKEN_PANEL: u32 = 0x060C14;
pub const TOKEN_PANEL_ALT: u32 = 0x070E17;
pub const TOKEN_VIEWPORT_BG: u32 = 0x03070D;
pub const TOKEN_TEXT: u32 = 0xD7F3FF;
pub const TOKEN_MUTED: u32 = 0x6C8CA3;
pub const TOKEN_CYAN: u32 = 0x4DE8FF;
pub const TOKEN_TEAL: u32 = 0x2AE6B4;
pub const TOKEN_AMBER: u32 = 0xFFC857;
pub const TOKEN_MAGENTA: u32 = 0xFF5CD6;
pub const TOKEN_LINE: u32 = 0x183042;

/// WCAG contrast thresholds from `docs/06` §6.6: normal text ≥ 4.5:1,
/// large text / borders / icons / focus-ring ≥ 3:1.
pub const MIN_TEXT_CONTRAST: f32 = 4.5;
pub const MIN_UI_CONTRAST: f32 = 3.0;

/// Color-vision deficiency simulations used by headless palette/status checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CvdKind {
    Deuteranopia,
    Protanopia,
    Tritanopia,
}

impl CvdKind {
    pub const ALL: [CvdKind; 3] = [
        CvdKind::Deuteranopia,
        CvdKind::Protanopia,
        CvdKind::Tritanopia,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            CvdKind::Deuteranopia => "deuteranopia",
            CvdKind::Protanopia => "protanopia",
            CvdKind::Tritanopia => "tritanopia",
        }
    }
}

fn srgb_to_linear(value: u32) -> f32 {
    let s = (value & 0xFF) as f32 / 255.0;
    if s <= 0.040_45 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb_u8(value: f32) -> u32 {
    let v = value.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round().clamp(0.0, 255.0) as u32
}

/// Simulates a `0xRRGGBB` color under common dichromatic CVD using the
/// Viénot/Brettel linear-RGB matrices (illustrative test proxy, not a clinical
/// model). Used only in tests to prove that palette/status distinctions survive
/// color-vision deficiency through non-color channels as well.
pub fn simulate_cvd(rgb: u32, kind: CvdKind) -> u32 {
    let r = srgb_to_linear(rgb >> 16);
    let g = srgb_to_linear(rgb >> 8);
    let b = srgb_to_linear(rgb);
    let matrix: [[f32; 3]; 3] = match kind {
        CvdKind::Deuteranopia => [
            [0.367_322, 0.860_646, -0.227_968],
            [0.280_085, 0.672_501, 0.047_413],
            [-0.011_820, 0.042_940, 0.968_881],
        ],
        CvdKind::Protanopia => [
            [0.152_286, 1.052_583, -0.204_868],
            [0.114_503, 0.786_281, 0.099_216],
            [-0.003_882, -0.048_116, 1.051_998],
        ],
        CvdKind::Tritanopia => [
            [1.255_528, -0.076_749, -0.178_779],
            [-0.078_411, 0.930_809, 0.147_602],
            [0.004_733, 0.691_367, 0.303_900],
        ],
    };
    let out_r = matrix[0][0] * r + matrix[0][1] * g + matrix[0][2] * b;
    let out_g = matrix[1][0] * r + matrix[1][1] * g + matrix[1][2] * b;
    let out_b = matrix[2][0] * r + matrix[2][1] * g + matrix[2][2] * b;
    (linear_to_srgb_u8(out_r) << 16) | (linear_to_srgb_u8(out_g) << 8) | linear_to_srgb_u8(out_b)
}

/// Euclidean distance between two colors in simulated linear RGB (0..√3).
pub fn cvd_distance(a: u32, b: u32, kind: CvdKind) -> f32 {
    let sa = simulate_cvd(a, kind);
    let sb = simulate_cvd(b, kind);
    let dr = srgb_to_linear(sa >> 16) - srgb_to_linear(sb >> 16);
    let dg = srgb_to_linear(sa >> 8) - srgb_to_linear(sb >> 8);
    let db = srgb_to_linear(sa) - srgb_to_linear(sb);
    (dr * dr + dg * dg + db * db).sqrt()
}

/// A status cue that never relies on color alone: glyph + localized text +
/// border/pattern. Covers simulation states and app-level statuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusCue {
    pub id: &'static str,
    pub label_key: &'static str,
    pub glyph: &'static str,
    pub pattern: &'static str,
    pub color: u32,
    pub dashed: bool,
}

pub const STATUS_CUES: &[StatusCue] = &[
    StatusCue {
        id: "running",
        label_key: "a11y.status.running",
        glyph: "▶",
        pattern: "solid",
        color: 0x2AE6B4,
        dashed: false,
    },
    StatusCue {
        id: "paused",
        label_key: "a11y.status.paused",
        glyph: "‖",
        pattern: "solid",
        color: 0x6C8CA3,
        dashed: false,
    },
    StatusCue {
        id: "stepping",
        label_key: "a11y.status.stepping",
        glyph: "»",
        pattern: "solid",
        color: 0x4DE8FF,
        dashed: false,
    },
    StatusCue {
        id: "restoring",
        label_key: "a11y.status.restoring",
        glyph: "↻",
        pattern: "dashed",
        color: 0xFFC857,
        dashed: true,
    },
    StatusCue {
        id: "error",
        label_key: "a11y.status.error",
        glyph: "⚠",
        pattern: "dashed",
        color: 0xFFC857,
        dashed: true,
    },
    StatusCue {
        id: "intervention",
        label_key: "a11y.status.intervention",
        glyph: "✎",
        pattern: "double",
        color: 0xFFC857,
        dashed: false,
    },
    StatusCue {
        id: "replay",
        label_key: "a11y.status.replay",
        glyph: "↺",
        pattern: "dotted",
        color: 0xFF5CD6,
        dashed: true,
    },
    StatusCue {
        id: "breakpoint",
        label_key: "a11y.status.breakpoint",
        glyph: "⏸",
        pattern: "double",
        color: 0x4DE8FF,
        dashed: false,
    },
    StatusCue {
        id: "unavailable",
        label_key: "a11y.status.unavailable",
        glyph: "◇",
        pattern: "dashed",
        color: 0xFFC857,
        dashed: true,
    },
    StatusCue {
        id: "dead",
        label_key: "a11y.status.dead",
        glyph: "✖",
        pattern: "dashed",
        color: 0xFFC857,
        dashed: true,
    },
];

/// Resolves the non-color cue for a simulation state. Pending/progress states
/// use the `restoring` cue (dashed) with the existing pending label in UI.
pub fn cue_for_sim_state(state: SimState) -> &'static StatusCue {
    let id = match state {
        SimState::Paused => "paused",
        SimState::Running => "running",
        SimState::Stepping => "stepping",
        SimState::Restoring => "restoring",
        SimState::Error => "error",
    };
    STATUS_CUES
        .iter()
        .find(|cue| cue.id == id)
        .expect("all SimState values have a status cue")
}

/// Honest AccessKit/platform accessibility state. GPUI 0.3's built-in
/// AccessKit support is wired and verified headlessly via the test-support
/// tree dump; no new external dependency is added, and this is not a claim of
/// full WCAG/screen-reader certification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccessibilitySpikeState {
    pub wired: bool,
    pub dependency_added: bool,
    pub platform_tree: &'static str,
    pub note_key: &'static str,
}

pub const ACCESSIBILITY_SPIKE: AccessibilitySpikeState = AccessibilitySpikeState {
    wired: true,
    dependency_added: false,
    platform_tree: "GPUI 0.3 built-in AccessKit tree (real accesskit::TreeUpdate, verified headlessly; no new dependency; platform screen-reader certification not claimed)",
    note_key: "a11y.accesskit",
};

/// WCAG relative-luminance contrast ratio for two `0xRRGGBB` tokens. Used in
/// headless tests to keep design tokens consistent with docs/06.
pub fn contrast_ratio(foreground: u32, background: u32) -> f32 {
    fn channel(value: u32) -> f32 {
        let s = (value & 0xFF) as f32 / 255.0;
        if s <= 0.039_28 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    fn luminance(rgb: u32) -> f32 {
        0.2126 * channel(rgb >> 16) + 0.7152 * channel(rgb >> 8) + 0.0722 * channel(rgb)
    }
    let a = luminance(foreground);
    let b = luminance(background);
    if a > b {
        (a + 0.05) / (b + 0.05)
    } else {
        (b + 0.05) / (a + 0.05)
    }
}

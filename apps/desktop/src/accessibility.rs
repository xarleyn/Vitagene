//! Accessibility baseline and honest AccessKit spike state (`docs/06` §6.6,
//! §6.9; `docs/research/visual-encoding.md` §3.3).
//!
//! The desktop shell keeps non-color status cues, a visible focus ring token,
//! minimum hit-area and contrast tokens in one place so tests can verify them
//! headlessly. No platform accessibility dependency is added: the AccessKit
//! state below is explicitly "not wired" rather than pretending to expose a
//! platform tree.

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
pub const TOKEN_TEXT: u32 = 0xD7F3FF;
pub const TOKEN_MUTED: u32 = 0x6C8CA3;
pub const TOKEN_CYAN: u32 = 0x4DE8FF;
pub const TOKEN_LINE: u32 = 0x183042;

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

/// Honest AccessKit/platform accessibility spike state. No external dependency
/// is added and no platform tree is exposed in this build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccessibilitySpikeState {
    pub wired: bool,
    pub dependency_added: bool,
    pub platform_tree: &'static str,
    pub note_key: &'static str,
}

pub const ACCESSIBILITY_SPIKE: AccessibilitySpikeState = AccessibilitySpikeState {
    wired: false,
    dependency_added: false,
    platform_tree: "Unavailable: GPUI 0.3 AccessKit bridge is not verified in this build",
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

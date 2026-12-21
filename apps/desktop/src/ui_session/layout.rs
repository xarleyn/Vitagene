#[allow(unused_imports)]
use super::*;

pub const MIN_INSPECTOR_WIDTH: f32 = 240.0;

pub const MAX_INSPECTOR_WIDTH: f32 = 560.0;

pub const DEFAULT_INSPECTOR_WIDTH: f32 = 360.0;

pub const MIN_TIMELINE_HEIGHT: f32 = 76.0;

pub const MAX_TIMELINE_HEIGHT: f32 = 320.0;

pub const DEFAULT_TIMELINE_HEIGHT: f32 = 96.0;

/// Below this workspace width the layout is compact (adaptive state).
pub const COMPACT_WORKSPACE_WIDTH: f32 = 980.0;

/// Below this workspace height the timeline auto-collapses to keep the
/// viewport usable.
pub const COMPACT_WORKSPACE_HEIGHT: f32 = 560.0;

/// Panel layout state. Clamps replace silent overflow; reset restores docs/06
/// default geometry (right panel 360 px matching the existing shell, compact
/// bottom timeline 96 px without the old population bar chart).
#[derive(Debug, Clone, PartialEq)]
pub struct PanelLayout {
    pub inspector_width: f32,
    pub timeline_height: f32,
    pub collapsed: [bool; PanelId::COUNT],
}

impl Default for PanelLayout {
    fn default() -> Self {
        Self::new()
    }
}

impl PanelLayout {
    pub const fn new() -> Self {
        Self {
            inspector_width: DEFAULT_INSPECTOR_WIDTH,
            timeline_height: DEFAULT_TIMELINE_HEIGHT,
            collapsed: [false; PanelId::COUNT],
        }
    }

    pub fn is_collapsed(&self, panel: PanelId) -> bool {
        self.collapsed[panel.index()]
    }

    pub fn set_collapsed(&mut self, panel: PanelId, collapsed: bool) {
        self.collapsed[panel.index()] = collapsed;
    }

    /// Toggles panel collapse; returns the new collapsed state.
    pub fn toggle(&mut self, panel: PanelId) -> bool {
        let next = !self.is_collapsed(panel);
        self.set_collapsed(panel, next);
        next
    }

    pub fn set_inspector_width(&mut self, width: f32) {
        self.inspector_width = width.clamp(MIN_INSPECTOR_WIDTH, MAX_INSPECTOR_WIDTH);
    }

    pub fn resize_inspector(&mut self, delta: f32) {
        self.set_inspector_width(self.inspector_width + delta);
    }

    pub fn set_timeline_height(&mut self, height: f32) {
        self.timeline_height = height.clamp(MIN_TIMELINE_HEIGHT, MAX_TIMELINE_HEIGHT);
    }

    pub fn resize_timeline(&mut self, delta: f32) {
        self.set_timeline_height(self.timeline_height + delta);
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Computes adaptive geometry for a workspace size at 100% UI scale. User
    /// collapse choices are preserved; compact workspaces additionally
    /// auto-hide the side panel (width < 720) and/or timeline (height < 480)
    /// without mutating the persisted user preference.
    pub fn effective(&self, workspace_width: f32, workspace_height: f32) -> EffectiveLayout {
        self.effective_with_metrics(
            workspace_width,
            workspace_height,
            UiMetrics::from_percent(100),
        )
    }

    /// Adaptive geometry with the current UI scale applied once through
    /// [`UiMetrics`]. Both the physical window thresholds and the panel
    /// geometry scale with the UI so a 200% layout becomes compact sooner and
    /// panel pixel sizes stay in proportion to the scaled tokens.
    pub fn effective_with_metrics(
        &self,
        workspace_width: f32,
        workspace_height: f32,
        metrics: UiMetrics,
    ) -> EffectiveLayout {
        let factor = metrics.factor();
        let compact = workspace_width < COMPACT_WORKSPACE_WIDTH * factor
            || workspace_height < COMPACT_WORKSPACE_HEIGHT * factor;
        let hide_inspector = self.is_collapsed(PanelId::Inspector)
            || workspace_width < MIN_INSPECTOR_WORKSPACE_WIDTH * factor;
        let hide_timeline = self.is_collapsed(PanelId::Timeline)
            || workspace_height < MIN_TIMELINE_WORKSPACE_HEIGHT * factor;
        let min_width = metrics.scaled(MIN_INSPECTOR_WIDTH);
        let max_width = metrics.scaled(MAX_INSPECTOR_WIDTH);
        let inspector_width = if hide_inspector {
            None
        } else {
            let requested = metrics.scaled(
                self.inspector_width
                    .clamp(MIN_INSPECTOR_WIDTH, MAX_INSPECTOR_WIDTH),
            );
            let max_for_window = (workspace_width * 0.45).max(min_width);
            Some(requested.clamp(min_width, max_width).min(max_for_window))
        };
        let timeline_height = if hide_timeline {
            None
        } else {
            Some(
                metrics.scaled(
                    self.timeline_height
                        .clamp(MIN_TIMELINE_HEIGHT, MAX_TIMELINE_HEIGHT),
                ),
            )
        };
        EffectiveLayout {
            compact,
            inspector_width,
            timeline_height,
        }
    }
}

/// Adaptive workspace thresholds at 100% scale (docs/06 adaptive layout).
pub const MIN_INSPECTOR_WORKSPACE_WIDTH: f32 = 720.0;

pub const MIN_TIMELINE_WORKSPACE_HEIGHT: f32 = 480.0;

/// Computed adaptive layout for one render/test snapshot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EffectiveLayout {
    pub compact: bool,
    pub inspector_width: Option<f32>,
    pub timeline_height: Option<f32>,
}

impl Default for EffectiveLayout {
    fn default() -> Self {
        Self {
            compact: false,
            inspector_width: Some(DEFAULT_INSPECTOR_WIDTH),
            timeline_height: Some(DEFAULT_TIMELINE_HEIGHT),
        }
    }
}

/// Visual preferences stored in the UI session only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisualPrefs {
    pub color_mode: CellColorMode,
    pub reduced_motion: bool,
    /// Game View (`false`, default) hides protocol/developer jargon; Dev Mode
    /// (`true`, F3) restores technical identifiers and diagnostics.
    pub dev_mode: bool,
    pub ui_scale_percent: u16,
}

pub const MIN_UI_SCALE_PERCENT: u16 = 75;

pub const MAX_UI_SCALE_PERCENT: u16 = 200;

impl Default for VisualPrefs {
    fn default() -> Self {
        Self {
            color_mode: CellColorMode::PhenotypeNatural,
            reduced_motion: false,
            dev_mode: false,
            ui_scale_percent: 100,
        }
    }
}

impl VisualPrefs {
    pub fn set_scale_percent(&mut self, percent: u16) {
        self.ui_scale_percent = percent.clamp(MIN_UI_SCALE_PERCENT, MAX_UI_SCALE_PERCENT);
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

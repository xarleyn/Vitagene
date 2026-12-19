//! UI-local session state: language, adaptive panel layout, visual
//! preferences, onboarding, wizard, overlays, command palette and focus model.
//!
//! Nothing in this module talks to the simulation. Layout/session state can be
//! exercised headlessly and serialized to a deterministic local key=value
//! string for the current app session; it is never stored in the world,
//! checkpoint or `state_hash` (`docs/06` §6.4 invariant 9).

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use vitagene_protocol::CheckpointReason;
use vitagene_render::CellColorMode;

use crate::accessibility::{FOCUS_RING, MIN_HIT_AREA_PX};
use crate::ai_activity::{ActivityKindFilter, AiActivityFocus, AiActivityTab, TickWindow};
use crate::command_palette::CommandPaletteState;
use crate::game_modes::{GameMode, ScenarioId, SessionIntent, WizardBlock, WorldWizard};
use crate::i18n::Language;
use crate::onboarding::OnboardingState;
use crate::timeline::{TimelineTab, ValueMode};

/// Collapsible/resizable panels owned by the UI layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PanelId {
    Inspector,
    Timeline,
    GenomeViewer,
    LiveDebugger,
    VisualEncoding,
    Onboarding,
}

impl PanelId {
    pub const COUNT: usize = 6;
    pub const ALL: [PanelId; Self::COUNT] = [
        PanelId::Inspector,
        PanelId::Timeline,
        PanelId::GenomeViewer,
        PanelId::LiveDebugger,
        PanelId::VisualEncoding,
        PanelId::Onboarding,
    ];

    pub const fn index(self) -> usize {
        match self {
            PanelId::Inspector => 0,
            PanelId::Timeline => 1,
            PanelId::GenomeViewer => 2,
            PanelId::LiveDebugger => 3,
            PanelId::VisualEncoding => 4,
            PanelId::Onboarding => 5,
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            PanelId::Inspector => "inspector",
            PanelId::Timeline => "timeline",
            PanelId::GenomeViewer => "genome_viewer",
            PanelId::LiveDebugger => "live_debugger",
            PanelId::VisualEncoding => "visual_encoding",
            PanelId::Onboarding => "onboarding",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            PanelId::Inspector => "panel.inspector",
            PanelId::Timeline => "panel.timeline",
            PanelId::GenomeViewer => "panel.genome_viewer",
            PanelId::LiveDebugger => "panel.live_debugger",
            PanelId::VisualEncoding => "panel.visual_encoding",
            PanelId::Onboarding => "panel.onboarding",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|panel| panel.id() == id)
    }
}

/// Collapsible section groups inside the right inspector panel.
///
/// Kept separate from [`PanelId`]: a panel can be hidden entirely via the
/// layout model while each inspector section still preserves its own
/// expand/collapse state independently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InspectorSection {
    Selection,
    GetCell,
    SimFrame,
    Camera,
    FrameSource,
    VisualEncoding,
    FieldOverlays,
    Bonds,
    GenomeViewer,
    LiveDebugger,
    Unavailable,
    Vm,
    Regulation,
    Energy,
}

impl InspectorSection {
    pub const COUNT: usize = 14;
    /// v1 layout mask length (before VIT-116 VM/Regulation/Energy sections).
    pub const LEGACY_COUNT: usize = 11;
    pub const ALL: [InspectorSection; Self::COUNT] = [
        InspectorSection::Selection,
        InspectorSection::GetCell,
        InspectorSection::SimFrame,
        InspectorSection::Camera,
        InspectorSection::FrameSource,
        InspectorSection::VisualEncoding,
        InspectorSection::FieldOverlays,
        InspectorSection::Bonds,
        InspectorSection::GenomeViewer,
        InspectorSection::LiveDebugger,
        InspectorSection::Unavailable,
        InspectorSection::Vm,
        InspectorSection::Regulation,
        InspectorSection::Energy,
    ];

    pub const fn index(self) -> usize {
        match self {
            InspectorSection::Selection => 0,
            InspectorSection::GetCell => 1,
            InspectorSection::SimFrame => 2,
            InspectorSection::Camera => 3,
            InspectorSection::FrameSource => 4,
            InspectorSection::VisualEncoding => 5,
            InspectorSection::FieldOverlays => 6,
            InspectorSection::Bonds => 7,
            InspectorSection::GenomeViewer => 8,
            InspectorSection::LiveDebugger => 9,
            InspectorSection::Unavailable => 10,
            InspectorSection::Vm => 11,
            InspectorSection::Regulation => 12,
            InspectorSection::Energy => 13,
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            InspectorSection::Selection => "selection",
            InspectorSection::GetCell => "getcell",
            InspectorSection::SimFrame => "simframe",
            InspectorSection::Camera => "camera",
            InspectorSection::FrameSource => "frame_source",
            InspectorSection::VisualEncoding => "visual_encoding",
            InspectorSection::FieldOverlays => "field_overlays",
            InspectorSection::Bonds => "bonds",
            InspectorSection::GenomeViewer => "genome_viewer",
            InspectorSection::LiveDebugger => "live_debugger",
            InspectorSection::Unavailable => "unavailable",
            InspectorSection::Vm => "vm",
            InspectorSection::Regulation => "regulation",
            InspectorSection::Energy => "energy",
        }
    }

    pub const fn toggle_id(self) -> &'static str {
        match self {
            InspectorSection::Selection => "inspector-toggle-selection",
            InspectorSection::GetCell => "inspector-toggle-getcell",
            InspectorSection::SimFrame => "inspector-toggle-simframe",
            InspectorSection::Camera => "inspector-toggle-camera",
            InspectorSection::FrameSource => "inspector-toggle-frame-source",
            InspectorSection::VisualEncoding => "inspector-toggle-visual-encoding",
            InspectorSection::FieldOverlays => "inspector-toggle-field-overlays",
            InspectorSection::Bonds => "inspector-toggle-bonds",
            InspectorSection::GenomeViewer => "inspector-toggle-genome-viewer",
            InspectorSection::LiveDebugger => "inspector-toggle-live-debugger",
            InspectorSection::Unavailable => "inspector-toggle-unavailable",
            InspectorSection::Vm => "inspector-toggle-vm",
            InspectorSection::Regulation => "inspector-toggle-regulation",
            InspectorSection::Energy => "inspector-toggle-energy",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            InspectorSection::Selection => "inspector.section.selection",
            InspectorSection::GetCell => "inspector.section.getcell",
            InspectorSection::SimFrame => "inspector.section.simframe",
            InspectorSection::Camera => "inspector.section.camera",
            InspectorSection::FrameSource => "inspector.section.frame_source",
            InspectorSection::VisualEncoding => "inspector.section.visual_encoding",
            InspectorSection::FieldOverlays => "inspector.section.field_overlays",
            InspectorSection::Bonds => "inspector.section.bonds",
            InspectorSection::GenomeViewer => "inspector.section.genome_viewer",
            InspectorSection::LiveDebugger => "inspector.section.live_debugger",
            InspectorSection::Unavailable => "inspector.section.unavailable",
            InspectorSection::Vm => "inspector.section.vm",
            InspectorSection::Regulation => "inspector.section.regulation",
            InspectorSection::Energy => "inspector.section.energy",
        }
    }

    /// Verbose Unavailable/host blocks start collapsed; primary selection
    /// details and existing viewer/debugger content start expanded.
    pub const fn default_collapsed(self) -> bool {
        matches!(
            self,
            InspectorSection::FrameSource
                | InspectorSection::FieldOverlays
                | InspectorSection::Bonds
                | InspectorSection::Unavailable
        )
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|section| section.id() == id)
    }
}

/// Per-section expand/collapse flags persisted with the UI session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectorSectionState {
    collapsed: [bool; InspectorSection::COUNT],
}

impl Default for InspectorSectionState {
    fn default() -> Self {
        Self::new()
    }
}

impl InspectorSectionState {
    pub fn new() -> Self {
        Self {
            collapsed: std::array::from_fn(|index| {
                InspectorSection::ALL[index].default_collapsed()
            }),
        }
    }

    pub fn is_collapsed(&self, section: InspectorSection) -> bool {
        self.collapsed[section.index()]
    }

    pub fn set_collapsed(&mut self, section: InspectorSection, collapsed: bool) {
        self.collapsed[section.index()] = collapsed;
    }

    /// Toggles one section; returns the new collapsed state.
    pub fn toggle(&mut self, section: InspectorSection) -> bool {
        let next = !self.is_collapsed(section);
        self.set_collapsed(section, next);
        next
    }

    pub fn expand_all(&mut self) {
        self.collapsed = [false; InspectorSection::COUNT];
    }

    pub fn collapse_all(&mut self) {
        self.collapsed = [true; InspectorSection::COUNT];
    }

    pub fn all_collapsed(&self) -> bool {
        self.collapsed.iter().all(|collapsed| *collapsed)
    }

    pub fn all_expanded(&self) -> bool {
        self.collapsed.iter().all(|collapsed| !*collapsed)
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Deterministic bitmask in [`InspectorSection::ALL`] order (`1` = collapsed).
    pub fn mask(&self) -> String {
        self.collapsed
            .iter()
            .map(|collapsed| if *collapsed { '1' } else { '0' })
            .collect()
    }

    /// Restores a mask produced by [`mask`]. Validates the full mask before
    /// mutating state so malformed snapshots leave the session unchanged.
    pub fn restore_mask(&mut self, value: &str) -> Result<(), String> {
        let chars: Vec<char> = value.chars().collect();
        if chars.len() != InspectorSection::COUNT && chars.len() != InspectorSection::LEGACY_COUNT {
            return Err(format!("invalid inspector_sections mask: {value}"));
        }
        if let Some(ch) = chars.iter().find(|ch| !matches!(ch, '0' | '1')) {
            return Err(format!("invalid inspector_sections character: {ch}"));
        }
        // Legacy masks cover the first 11 sections in order; newly added
        // VM/Regulation/Energy sections keep their defaults.
        for (index, section) in InspectorSection::ALL.into_iter().enumerate() {
            let collapsed = chars
                .get(index)
                .map(|ch| *ch == '1')
                .unwrap_or_else(|| section.default_collapsed());
            self.set_collapsed(section, collapsed);
        }
        Ok(())
    }
}

pub const MIN_INSPECTOR_WIDTH: f32 = 240.0;
pub const MAX_INSPECTOR_WIDTH: f32 = 560.0;
pub const DEFAULT_INSPECTOR_WIDTH: f32 = 360.0;
pub const MIN_TIMELINE_HEIGHT: f32 = 96.0;
pub const MAX_TIMELINE_HEIGHT: f32 = 320.0;
pub const DEFAULT_TIMELINE_HEIGHT: f32 = 148.0;
/// Below this workspace width the layout is compact (adaptive state).
pub const COMPACT_WORKSPACE_WIDTH: f32 = 980.0;
/// Below this workspace height the timeline auto-collapses to keep the
/// viewport usable.
pub const COMPACT_WORKSPACE_HEIGHT: f32 = 560.0;

/// Panel layout state. Clamps replace silent overflow; reset restores docs/06
/// default geometry (right panel 360 px matching the existing shell, bottom
/// timeline 148 px).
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
    pub ui_scale_percent: u16,
}

pub const MIN_UI_SCALE_PERCENT: u16 = 75;
pub const MAX_UI_SCALE_PERCENT: u16 = 200;

impl Default for VisualPrefs {
    fn default() -> Self {
        Self {
            color_mode: CellColorMode::GenomeHash,
            reduced_motion: false,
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

// Base design-token metrics at 100% UI scale. Tailwind-style GPUI helpers
// (`text_xs`, `p_3`, `gap_2`, ...) are rem-based and scale automatically once
// the window rem size is derived from `UiMetrics`; explicit pixel metrics go
// through `UiMetrics` methods or `UiMetrics::rem_units` so no renderer invents
// its own multiplier.
pub const BASE_REM_PX: f32 = 16.0;
pub const BASE_TOP_BAR_HEIGHT_PX: f32 = 46.0;
pub const BASE_STATUS_BAR_HEIGHT_PX: f32 = 26.0;
pub const BASE_LEFT_RAIL_WIDTH_PX: f32 = 52.0;
pub const BASE_RAIL_BUTTON_SIZE_PX: f32 = 30.0;
pub const BASE_DRAG_HANDLE_PX: f32 = 8.0;
pub const MIN_DRAG_HANDLE_PX: f32 = 6.0;
pub const BASE_LINE_HEIGHT_XS_PX: f32 = 16.0;
pub const BASE_METRIC_ROW_PADDING_Y_PX: f32 = 5.0;
pub const BASE_VIEWPORT_INSET_PX: f32 = 12.0;
pub const BASE_TIMELINE_CHART_MIN_PX: f32 = 6.0;
pub const BASE_TIMELINE_CHART_RANGE_PX: f32 = 62.0;
pub const BASE_STATE_DOT_PX: f32 = 6.0;
pub const BASE_SWATCH_PX: f32 = 10.0;
pub const BASE_ENERGY_BAR_PX: f32 = 5.0;
pub const BASE_FONT_XS_PX: f32 = 12.0;
pub const BASE_FONT_SM_PX: f32 = 14.0;
pub const BASE_FONT_BASE_PX: f32 = 16.0;
pub const BASE_FONT_LG_PX: f32 = 18.0;
/// Logical step used by keyboard and palette panel resize commands.
pub const RESIZE_STEP_LOGICAL_PX: f32 = 16.0;

/// Centralized scale helper for the whole desktop UI. `100%` maps to the
/// existing design-token sizes; `75%..=200%` is clamped before use.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiMetrics {
    percent: u16,
    factor: f32,
}

impl UiMetrics {
    pub fn from_percent(percent: u16) -> Self {
        let percent = percent.clamp(MIN_UI_SCALE_PERCENT, MAX_UI_SCALE_PERCENT);
        Self {
            percent,
            factor: f32::from(percent) / 100.0,
        }
    }

    pub fn from_session(session: &UiSession) -> Self {
        Self::from_percent(session.visual.ui_scale_percent)
    }

    pub const fn percent(self) -> u16 {
        self.percent
    }

    pub const fn factor(self) -> f32 {
        self.factor
    }

    pub fn scaled(self, base_px: f32) -> f32 {
        base_px * self.factor
    }

    /// Converts a 100%-scale pixel metric into rem units for GPUI layout
    /// helpers; the window rem size (`rem_size_px`) applies the scale once.
    pub fn rem_units(base_px: f32) -> f32 {
        base_px / BASE_REM_PX
    }

    pub fn rem_size_px(self) -> f32 {
        self.scaled(BASE_REM_PX)
    }

    pub fn top_bar_height(self) -> f32 {
        self.scaled(BASE_TOP_BAR_HEIGHT_PX)
    }

    pub fn status_bar_height(self) -> f32 {
        self.scaled(BASE_STATUS_BAR_HEIGHT_PX)
    }

    pub fn left_rail_width(self) -> f32 {
        self.scaled(BASE_LEFT_RAIL_WIDTH_PX)
    }

    pub fn rail_button_size(self) -> f32 {
        self.scaled(BASE_RAIL_BUTTON_SIZE_PX)
    }

    pub fn drag_handle_thickness(self) -> f32 {
        self.scaled(BASE_DRAG_HANDLE_PX).max(MIN_DRAG_HANDLE_PX)
    }

    pub fn line_height_xs(self) -> f32 {
        self.scaled(BASE_LINE_HEIGHT_XS_PX)
    }

    pub fn metric_row_padding_y(self) -> f32 {
        self.scaled(BASE_METRIC_ROW_PADDING_Y_PX)
    }

    pub fn viewport_inset(self) -> f32 {
        self.scaled(BASE_VIEWPORT_INSET_PX)
    }

    pub fn timeline_chart_min_height(self) -> f32 {
        self.scaled(BASE_TIMELINE_CHART_MIN_PX)
    }

    pub fn timeline_chart_range_height(self) -> f32 {
        self.scaled(BASE_TIMELINE_CHART_RANGE_PX)
    }

    pub fn state_dot_size(self) -> f32 {
        self.scaled(BASE_STATE_DOT_PX)
    }

    pub fn swatch_size(self) -> f32 {
        self.scaled(BASE_SWATCH_PX)
    }

    pub fn energy_bar_height(self) -> f32 {
        self.scaled(BASE_ENERGY_BAR_PX)
    }

    pub fn font_xs(self) -> f32 {
        self.scaled(BASE_FONT_XS_PX)
    }

    pub fn font_sm(self) -> f32 {
        self.scaled(BASE_FONT_SM_PX)
    }

    pub fn font_base(self) -> f32 {
        self.scaled(BASE_FONT_BASE_PX)
    }

    pub fn font_lg(self) -> f32 {
        self.scaled(BASE_FONT_LG_PX)
    }

    /// Accessibility minimum hit area never shrinks below the 24px token.
    pub fn min_hit_area(self) -> f32 {
        self.scaled(MIN_HIT_AREA_PX).max(MIN_HIT_AREA_PX)
    }

    pub const fn resize_step_logical(self) -> f32 {
        RESIZE_STEP_LOGICAL_PX
    }
}

/// Modal/overlay currently shown above the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    None,
    CommandPalette,
    Settings,
    WorldWizard,
    GenomeLab,
    Checkpoints,
    Interventions,
    Timeline,
    WorldBrowser,
    AiActivity,
}

/// Logical keyboard focus region (visible focus ring in the UI).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FocusRegion {
    Viewport,
    TopBar,
    LeftRail,
    Timeline,
    Inspector,
    Onboarding,
    Overlay,
}

impl FocusRegion {
    pub const ALL: [FocusRegion; 7] = [
        FocusRegion::Viewport,
        FocusRegion::TopBar,
        FocusRegion::LeftRail,
        FocusRegion::Timeline,
        FocusRegion::Inspector,
        FocusRegion::Onboarding,
        FocusRegion::Overlay,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            FocusRegion::Viewport => "viewport",
            FocusRegion::TopBar => "top_bar",
            FocusRegion::LeftRail => "left_rail",
            FocusRegion::Timeline => "timeline",
            FocusRegion::Inspector => "inspector",
            FocusRegion::Onboarding => "onboarding",
            FocusRegion::Overlay => "overlay",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            FocusRegion::Viewport => "focus.viewport",
            FocusRegion::TopBar => "focus.top_bar",
            FocusRegion::LeftRail => "focus.left_rail",
            FocusRegion::Timeline => "focus.timeline",
            FocusRegion::Inspector => "focus.inspector",
            FocusRegion::Onboarding => "focus.onboarding",
            FocusRegion::Overlay => "focus.overlay",
        }
    }
}

/// Visible focus indicator derived from the focus ring design tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FocusIndicator {
    pub region: FocusRegion,
    pub color: u32,
    pub width_px: f32,
    pub offset_px: f32,
    pub always_visible: bool,
}

/// Keyboard focus model (Tab/Shift+Tab cycles visible regions).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FocusModel {
    focused: FocusRegion,
}

impl Default for FocusModel {
    fn default() -> Self {
        Self {
            focused: FocusRegion::Viewport,
        }
    }
}

impl FocusModel {
    pub const fn focused(&self) -> FocusRegion {
        self.focused
    }

    pub fn set(&mut self, region: FocusRegion) {
        self.focused = region;
    }

    pub fn cycle(&mut self, visible: &[FocusRegion], forward: bool) -> FocusRegion {
        if visible.is_empty() {
            return self.focused;
        }
        let position = visible.iter().position(|region| *region == self.focused);
        let next = match (position, forward) {
            (Some(index), true) if index + 1 < visible.len() => visible[index + 1],
            (Some(_), true) => visible[0],
            (Some(index), false) if index > 0 => visible[index - 1],
            (Some(_), false) => visible[visible.len() - 1],
            (None, true) => visible[0],
            (None, false) => visible[visible.len() - 1],
        };
        self.focused = next;
        next
    }

    pub const fn indicator(&self) -> FocusIndicator {
        FocusIndicator {
            region: self.focused,
            color: FOCUS_RING.color,
            width_px: FOCUS_RING.width_px,
            offset_px: FOCUS_RING.offset_px,
            always_visible: FOCUS_RING.always_visible,
        }
    }
}

/// Complete UI session. Cloning preserves layout/onboarding/settings for
/// headless tests and an in-memory app session (no world involvement).
#[derive(Debug, Clone)]
pub struct UiSession {
    pub language: Language,
    pub layout: PanelLayout,
    pub visual: VisualPrefs,
    pub inspector_sections: InspectorSectionState,
    /// Focused inspector section for keyboard expand/collapse navigation.
    pub inspector_section_focus: InspectorSection,
    pub onboarding: OnboardingState,
    pub wizard: WorldWizard,
    pub session_intent: Option<SessionIntent>,
    pub overlay: Overlay,
    pub palette: CommandPaletteState,
    pub focus: FocusModel,
    /// Last save-dialog reason/pin choice (UI-local preference only; never
    /// checkpoint IDs or world identity).
    pub checkpoint_reason: CheckpointReason,
    pub checkpoint_pin: bool,
    /// UI-local Timeline overlay preferences (never sent to the world).
    pub timeline_tab: TimelineTab,
    pub timeline_value_mode: ValueMode,
    /// UI-local AI Activity overlay preferences (never sent to the world).
    pub ai_activity_tab: AiActivityTab,
    pub ai_activity_focus: AiActivityFocus,
    pub ai_activity_actor_filter: String,
    pub ai_activity_kind_filter: ActivityKindFilter,
    pub ai_activity_branch_scoped: bool,
    pub ai_activity_tick_window: TickWindow,
}

impl Default for UiSession {
    fn default() -> Self {
        Self::new(Language::En)
    }
}

impl UiSession {
    pub fn new(language: Language) -> Self {
        Self {
            language,
            layout: PanelLayout::default(),
            visual: VisualPrefs::default(),
            inspector_sections: InspectorSectionState::default(),
            inspector_section_focus: InspectorSection::Selection,
            onboarding: OnboardingState::default(),
            wizard: WorldWizard::new(),
            session_intent: None,
            overlay: Overlay::None,
            palette: CommandPaletteState::new(),
            focus: FocusModel::default(),
            checkpoint_reason: CheckpointReason::Manual,
            checkpoint_pin: true,
            timeline_tab: TimelineTab::Analytics,
            timeline_value_mode: ValueMode::Raw,
            ai_activity_tab: AiActivityTab::Activity,
            ai_activity_focus: AiActivityFocus::Tabs,
            ai_activity_actor_filter: String::new(),
            ai_activity_kind_filter: ActivityKindFilter::All,
            ai_activity_branch_scoped: true,
            ai_activity_tick_window: TickWindow::All,
        }
    }

    pub fn set_language(&mut self, language: Language) {
        self.language = language;
    }

    pub fn toggle_language(&mut self) -> Language {
        self.language = match self.language {
            Language::En => Language::Ru,
            Language::Ru => Language::En,
        };
        self.language
    }

    pub fn open_overlay(&mut self, overlay: Overlay) {
        if overlay == Overlay::CommandPalette && self.overlay != Overlay::CommandPalette {
            self.palette.clear();
        }
        self.overlay = overlay;
        if overlay != Overlay::None {
            self.focus.set(FocusRegion::Overlay);
        } else if self.focus.focused() == FocusRegion::Overlay {
            self.focus.set(FocusRegion::Viewport);
        }
    }

    pub fn close_overlay(&mut self) {
        self.open_overlay(Overlay::None);
    }

    pub fn toggle_overlay(&mut self, overlay: Overlay) -> Overlay {
        if self.overlay == overlay {
            self.close_overlay();
        } else {
            self.open_overlay(overlay);
        }
        self.overlay
    }

    pub fn toggle_panel(&mut self, panel: PanelId) -> bool {
        self.layout.toggle(panel)
    }

    pub fn reset_layout(&mut self) {
        self.layout.reset();
        self.inspector_sections.reset();
    }

    /// Current centralized UI metrics for this session's scale preference.
    pub fn metrics(&self) -> UiMetrics {
        UiMetrics::from_percent(self.ui_scale_percent())
    }

    fn ui_scale_percent(&self) -> u16 {
        self.visual.ui_scale_percent
    }

    /// Adaptive effective layout for a workspace size, with the session's UI
    /// scale applied consistently to thresholds and panel geometry.
    pub fn effective_layout(&self, workspace_width: f32, workspace_height: f32) -> EffectiveLayout {
        self.layout
            .effective_with_metrics(workspace_width, workspace_height, self.metrics())
    }

    pub fn is_inspector_section_collapsed(&self, section: InspectorSection) -> bool {
        self.inspector_sections.is_collapsed(section)
    }

    pub fn set_inspector_section_collapsed(&mut self, section: InspectorSection, collapsed: bool) {
        self.inspector_sections.set_collapsed(section, collapsed);
    }

    /// Toggles one inspector section; returns the new collapsed state.
    pub fn toggle_inspector_section(&mut self, section: InspectorSection) -> bool {
        self.inspector_sections.toggle(section)
    }

    pub fn expand_all_inspector_sections(&mut self) {
        self.inspector_sections.expand_all();
    }

    pub fn collapse_all_inspector_sections(&mut self) {
        self.inspector_sections.collapse_all();
    }

    pub fn reset_onboarding(&mut self) {
        self.onboarding.reset();
    }

    /// Regions reachable with Tab for the current visibility state.
    pub fn visible_focus_regions(&self) -> Vec<FocusRegion> {
        if self.overlay != Overlay::None {
            return vec![FocusRegion::Overlay];
        }
        let mut regions = vec![
            FocusRegion::Viewport,
            FocusRegion::TopBar,
            FocusRegion::LeftRail,
        ];
        if !self.layout.is_collapsed(PanelId::Timeline) {
            regions.push(FocusRegion::Timeline);
        }
        if !self.layout.is_collapsed(PanelId::Inspector) {
            regions.push(FocusRegion::Inspector);
        }
        if self
            .onboarding
            .is_visible(self.layout.is_collapsed(PanelId::Onboarding))
        {
            regions.push(FocusRegion::Onboarding);
        }
        regions
    }

    pub fn cycle_focus(&mut self, forward: bool) -> FocusRegion {
        let visible = self.visible_focus_regions();
        self.focus.cycle(&visible, forward)
    }

    /// Saves a validated wizard intent if the draft is currently valid.
    pub fn apply_wizard_intent(&mut self) -> Result<SessionIntent, WizardBlock> {
        let intent = self.wizard.apply_session_intent()?;
        self.session_intent = Some(intent.clone());
        Ok(intent)
    }

    /// Deterministic local session snapshot (layout + UI prefs + onboarding).
    /// This is intentionally plain `key=value` lines: no world state, no
    /// secrets, stable order for tests/round-trip.
    pub fn persist_local(&self) -> String {
        let mut collapsed = String::new();
        for panel in PanelId::ALL {
            collapsed.push(if self.layout.is_collapsed(panel) {
                '1'
            } else {
                '0'
            });
        }
        let mut completed = String::new();
        for flag in self.onboarding.completed {
            completed.push(if flag { '1' } else { '0' });
        }
        let mut out = String::new();
        out.push_str("version=1\n");
        out.push_str(&format!("language={}\n", self.language.code()));
        out.push_str(&format!(
            "inspector_width={:.1}\n",
            self.layout.inspector_width
        ));
        out.push_str(&format!(
            "timeline_height={:.1}\n",
            self.layout.timeline_height
        ));
        out.push_str(&format!("collapsed={collapsed}\n"));
        out.push_str(&format!(
            "inspector_sections={}\n",
            self.inspector_sections.mask()
        ));
        out.push_str(&format!(
            "inspector_section_focus={}\n",
            self.inspector_section_focus.id()
        ));
        out.push_str(&format!("reduced_motion={}\n", self.visual.reduced_motion));
        out.push_str(&format!("ui_scale={}\n", self.visual.ui_scale_percent));
        out.push_str(&format!(
            "color_mode={}\n",
            crate::command_palette::visual_mode_id(self.visual.color_mode)
        ));
        out.push_str(&format!(
            "checkpoint_reason={}\n",
            self.checkpoint_reason.name()
        ));
        out.push_str(&format!("checkpoint_pin={}\n", self.checkpoint_pin));
        out.push_str(&format!("timeline_tab={}\n", self.timeline_tab.id()));
        out.push_str(&format!(
            "timeline_value_mode={}\n",
            self.timeline_value_mode.id()
        ));
        out.push_str(&format!("ai_activity_tab={}\n", self.ai_activity_tab.id()));
        out.push_str(&format!(
            "ai_activity_focus={}\n",
            self.ai_activity_focus.id()
        ));
        out.push_str(&format!(
            "ai_activity_actor_filter={}\n",
            crate::i18n::sanitize_display(&self.ai_activity_actor_filter)
        ));
        out.push_str(&format!(
            "ai_activity_kind_filter={}\n",
            self.ai_activity_kind_filter.id()
        ));
        out.push_str(&format!(
            "ai_activity_branch_scoped={}\n",
            self.ai_activity_branch_scoped
        ));
        out.push_str(&format!(
            "ai_activity_tick_window={}\n",
            self.ai_activity_tick_window.id()
        ));
        out.push_str(&format!("onboarding_current={}\n", self.onboarding.current));
        out.push_str(&format!("onboarding_completed={completed}\n"));
        out.push_str(&format!(
            "onboarding_dismissed={}\n",
            self.onboarding.dismissed
        ));
        out.push_str(&format!(
            "onboarding_finished={}\n",
            self.onboarding.finished
        ));
        if let Some(intent) = &self.session_intent {
            out.push_str(&format!("intent_mode={}\n", intent.mode.id()));
            out.push_str(&format!("intent_scenario={}\n", intent.scenario.id()));
            out.push_str("intent_ui_local_only=1\n");
        }
        out
    }

    /// Restores a snapshot produced by [`persist_local`]. Unknown keys are
    /// ignored; malformed values return an error and leave state unchanged
    /// (parsed into a staging copy first).
    pub fn restore_local(&mut self, data: &str) -> Result<(), String> {
        let mut staged = self.clone();
        let mut intent_mode: Option<GameMode> = None;
        let mut intent_scenario: Option<ScenarioId> = None;
        for line in data.lines() {
            let Some((key, value)) = line.split_once('=') else {
                return Err(format!("malformed session line: {line}"));
            };
            staged.apply_local_entry(key, value, &mut intent_mode, &mut intent_scenario)?;
        }
        staged.apply_local_intent(intent_mode, intent_scenario);
        *self = staged;
        Ok(())
    }

    /// Tolerant restore for the local session file: unknown keys, malformed
    /// or truncated lines and invalid individual values are ignored while
    /// every valid field still loads. Returns the count of ignored malformed
    /// entries. An unsupported version rejects the whole file so a future
    /// format can never be silently mangled.
    pub fn restore_local_tolerant(&mut self, data: &str) -> Result<usize, String> {
        let mut staged = self.clone();
        let mut ignored = 0usize;
        let mut intent_mode: Option<GameMode> = None;
        let mut intent_scenario: Option<ScenarioId> = None;
        for raw in data.lines() {
            let line = raw.trim_end_matches('\r').trim();
            if line.is_empty() {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                ignored += 1;
                continue;
            };
            let key = key.trim();
            let value = value.trim();
            if key == "version" && value != "1" {
                return Err(format!("unsupported session version: {value}"));
            }
            if staged
                .apply_local_entry(key, value, &mut intent_mode, &mut intent_scenario)
                .is_err()
            {
                ignored += 1;
            }
        }
        staged.apply_local_intent(intent_mode, intent_scenario);
        *self = staged;
        Ok(ignored)
    }

    fn apply_local_intent(
        &mut self,
        intent_mode: Option<GameMode>,
        intent_scenario: Option<ScenarioId>,
    ) {
        if let (Some(mode), Some(scenario)) = (intent_mode, intent_scenario) {
            self.session_intent = Some(SessionIntent {
                mode,
                scenario,
                draft: scenario.fixture(),
                ui_local_only: true,
            });
        }
    }

    fn apply_local_entry(
        &mut self,
        key: &str,
        value: &str,
        intent_mode: &mut Option<GameMode>,
        intent_scenario: &mut Option<ScenarioId>,
    ) -> Result<(), String> {
        match key {
            "version" => {
                if value != "1" {
                    return Err(format!("unsupported session version: {value}"));
                }
            }
            "language" => {
                self.language = Language::from_code(value)
                    .ok_or_else(|| format!("unknown language: {value}"))?;
            }
            "inspector_width" => {
                let width = value
                    .parse::<f32>()
                    .map_err(|_| format!("invalid inspector_width: {value}"))?;
                if !width.is_finite() {
                    return Err(format!("invalid inspector_width: {value}"));
                }
                self.layout.set_inspector_width(width);
            }
            "timeline_height" => {
                let height = value
                    .parse::<f32>()
                    .map_err(|_| format!("invalid timeline_height: {value}"))?;
                if !height.is_finite() {
                    return Err(format!("invalid timeline_height: {value}"));
                }
                self.layout.set_timeline_height(height);
            }
            "collapsed" => {
                let chars: Vec<char> = value.chars().collect();
                if chars.len() != PanelId::COUNT {
                    return Err(format!("invalid collapsed mask: {value}"));
                }
                for (index, panel) in PanelId::ALL.into_iter().enumerate() {
                    self.layout.set_collapsed(panel, chars[index] == '1');
                }
            }
            "inspector_sections" => {
                self.inspector_sections.restore_mask(value)?;
            }
            "inspector_section_focus" => {
                self.inspector_section_focus = InspectorSection::from_id(value)
                    .ok_or_else(|| format!("unknown inspector_section_focus: {value}"))?;
            }
            "reduced_motion" => {
                self.visual.reduced_motion =
                    parse_bool(value).ok_or_else(|| format!("invalid bool: {value}"))?;
            }
            "ui_scale" => {
                let percent = value
                    .parse::<u16>()
                    .map_err(|_| format!("invalid ui_scale: {value}"))?;
                self.visual.set_scale_percent(percent);
            }
            "color_mode" => {
                self.visual.color_mode = CellColorMode::ALL
                    .into_iter()
                    .find(|mode| crate::command_palette::visual_mode_id(*mode) == value)
                    .ok_or_else(|| format!("unknown color_mode: {value}"))?;
            }
            "checkpoint_reason" => {
                self.checkpoint_reason = CheckpointReason::ALL
                    .into_iter()
                    .find(|reason| reason.name() == value)
                    .ok_or_else(|| format!("unknown checkpoint_reason: {value}"))?;
            }
            "checkpoint_pin" => {
                self.checkpoint_pin =
                    parse_bool(value).ok_or_else(|| format!("invalid bool: {value}"))?;
            }
            "timeline_tab" => {
                self.timeline_tab = TimelineTab::from_id(value)
                    .ok_or_else(|| format!("unknown timeline_tab: {value}"))?;
            }
            "timeline_value_mode" => {
                self.timeline_value_mode = ValueMode::from_id(value)
                    .ok_or_else(|| format!("unknown timeline_value_mode: {value}"))?;
            }
            "ai_activity_tab" => {
                self.ai_activity_tab = AiActivityTab::from_id(value)
                    .ok_or_else(|| format!("unknown ai_activity_tab: {value}"))?;
            }
            "ai_activity_focus" => {
                self.ai_activity_focus = AiActivityFocus::from_id(value)
                    .ok_or_else(|| format!("unknown ai_activity_focus: {value}"))?;
            }
            "ai_activity_actor_filter" => {
                if value.chars().any(char::is_control) {
                    return Err(format!("invalid ai_activity_actor_filter: {value}"));
                }
                self.ai_activity_actor_filter = value.to_owned();
            }
            "ai_activity_kind_filter" => {
                self.ai_activity_kind_filter = ActivityKindFilter::from_id(value)
                    .ok_or_else(|| format!("unknown ai_activity_kind_filter: {value}"))?;
            }
            "ai_activity_branch_scoped" => {
                self.ai_activity_branch_scoped =
                    parse_bool(value).ok_or_else(|| format!("invalid bool: {value}"))?;
            }
            "ai_activity_tick_window" => {
                self.ai_activity_tick_window = TickWindow::from_id(value)
                    .ok_or_else(|| format!("unknown ai_activity_tick_window: {value}"))?;
            }
            "onboarding_current" => {
                let index = value
                    .parse::<usize>()
                    .map_err(|_| format!("invalid onboarding_current: {value}"))?;
                if !self.onboarding.goto(index) {
                    return Err(format!("onboarding step out of range: {value}"));
                }
            }
            "onboarding_completed" => {
                let chars: Vec<char> = value.chars().collect();
                if chars.len() != self.onboarding.completed.len() {
                    return Err(format!("invalid onboarding_completed: {value}"));
                }
                for (index, ch) in chars.into_iter().enumerate() {
                    self.onboarding.completed[index] = ch == '1';
                }
            }
            "onboarding_dismissed" => {
                self.onboarding.dismissed =
                    parse_bool(value).ok_or_else(|| format!("invalid bool: {value}"))?;
            }
            "onboarding_finished" => {
                self.onboarding.finished =
                    parse_bool(value).ok_or_else(|| format!("invalid bool: {value}"))?;
            }
            "intent_mode" => {
                *intent_mode = Some(
                    GameMode::from_id(value).ok_or_else(|| format!("unknown mode id: {value}"))?,
                );
            }
            "intent_scenario" => {
                *intent_scenario = Some(
                    ScenarioId::from_id(value)
                        .ok_or_else(|| format!("unknown scenario id: {value}"))?,
                );
            }
            "intent_ui_local_only" if value != "1" => {
                return Err("session intent must be ui_local_only".to_string());
            }
            "intent_ui_local_only" => {}
            _ => {}
        }
        Ok(())
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.visual.reduced_motion = reduced;
    }

    pub fn toggle_reduced_motion(&mut self) -> bool {
        self.visual.reduced_motion = !self.visual.reduced_motion;
        self.visual.reduced_motion
    }
}

fn parse_bool(value: &str) -> Option<bool> {
    match value {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

static TEMP_SESSION_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub enum SessionLoadError {
    Io(io::Error),
    UnsupportedVersion(String),
}

impl SessionLoadError {
    pub fn is_not_found(&self) -> bool {
        matches!(self, SessionLoadError::Io(error) if error.kind() == io::ErrorKind::NotFound)
    }
}

impl std::fmt::Display for SessionLoadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SessionLoadError::Io(error) => write!(formatter, "I/O error: {error}"),
            SessionLoadError::UnsupportedVersion(value) => {
                write!(formatter, "unsupported session version: {value}")
            }
        }
    }
}

impl std::error::Error for SessionLoadError {}

/// Pure path selection helper so Windows/Linux/X11 rules are testable without
/// mutating process environment variables.
pub fn session_path_for(
    windows: bool,
    local_app_data: Option<&str>,
    xdg_data_home: Option<&str>,
    home: Option<&str>,
) -> Option<PathBuf> {
    if windows {
        let local = local_app_data.filter(|value| !value.is_empty())?;
        Some(PathBuf::from(local).join("Vitagene").join("ui_session.txt"))
    } else if let Some(xdg) = xdg_data_home.filter(|value| !value.is_empty()) {
        Some(PathBuf::from(xdg).join("vitagene").join("ui_session.txt"))
    } else {
        let home = home.filter(|value| !value.is_empty())?;
        Some(
            PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("vitagene")
                .join("ui_session.txt"),
        )
    }
}

/// Default local UI-session file location:
/// - Windows: `%LOCALAPPDATA%/Vitagene/ui_session.txt`
/// - Linux: `$XDG_DATA_HOME/vitagene/ui_session.txt` or
///   `~/.local/share/vitagene/ui_session.txt`
/// - other platforms: `None` (session stays in memory)
pub fn default_session_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let local = std::env::var("LOCALAPPDATA").ok();
        session_path_for(true, local.as_deref(), None, None)
    }
    #[cfg(target_os = "linux")]
    {
        let xdg = std::env::var("XDG_DATA_HOME").ok();
        let home = std::env::var("HOME").ok();
        session_path_for(false, None, xdg.as_deref(), home.as_deref())
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = session_path_for;
        None
    }
}

/// Atomic local save: write a unique sibling temp file, flush+sync it, then
/// rename over the target. Any failure removes the temp file so no partial
/// session file is left behind.
pub fn save_session_file(path: &Path, data: &str) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("ui_session.txt");
    let unique = TEMP_SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp_path = parent.join(format!(
        ".{file_name}.tmp.{}.{}",
        std::process::id(),
        unique
    ));
    let mut created_temp = false;
    let write_result = (|| -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        created_temp = true;
        file.write_all(data.as_bytes())?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp_path, path)
    })();
    if write_result.is_err() && created_temp {
        let _ = fs::remove_file(&temp_path);
    }
    write_result
}

/// Loads a UI session file from disk. Missing files and invalid fields are
/// handled by the caller; malformed individual lines are ignored by the
/// tolerant parser, while an unsupported file version is reported as an error.
pub fn load_session_file(path: &Path) -> Result<UiSession, SessionLoadError> {
    let data = fs::read_to_string(path).map_err(SessionLoadError::Io)?;
    let mut session = UiSession::default();
    session
        .restore_local_tolerant(&data)
        .map_err(SessionLoadError::UnsupportedVersion)?;
    Ok(session)
}

impl UiSession {
    /// Saves this session's UI-local state to `path` atomically.
    pub fn save_to_path(&self, path: &Path) -> io::Result<()> {
        save_session_file(path, &self.persist_local())
    }

    /// Loads UI-local state from `path` into this session. Returns the count of
    /// ignored malformed entries; invalid values never panic or corrupt state.
    pub fn load_from_path(&mut self, path: &Path) -> Result<usize, SessionLoadError> {
        let data = fs::read_to_string(path).map_err(SessionLoadError::Io)?;
        self.restore_local_tolerant(&data)
            .map_err(SessionLoadError::UnsupportedVersion)
    }
}

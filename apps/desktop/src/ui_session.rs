//! UI-local session state: language, adaptive panel layout, visual
//! preferences, onboarding, wizard, overlays, command palette and focus model.
//!
//! Nothing in this module talks to the simulation. Layout/session state can be
//! exercised headlessly and serialized to a deterministic local key=value
//! string for the current app session; it is never stored in the world,
//! checkpoint or `state_hash` (`docs/06` §6.4 invariant 9).

use vitagene_protocol::CheckpointReason;
use vitagene_render::CellColorMode;

use crate::accessibility::FOCUS_RING;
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

    /// Computes adaptive geometry for a workspace size. User collapse choices
    /// are preserved; compact workspaces additionally auto-hide the side panel
    /// (width < 720) and/or timeline (height < 480) without mutating the
    /// persisted user preference.
    pub fn effective(&self, workspace_width: f32, workspace_height: f32) -> EffectiveLayout {
        let compact = workspace_width < COMPACT_WORKSPACE_WIDTH
            || workspace_height < COMPACT_WORKSPACE_HEIGHT;
        let hide_inspector = self.is_collapsed(PanelId::Inspector) || workspace_width < 720.0;
        let hide_timeline = self.is_collapsed(PanelId::Timeline) || workspace_height < 480.0;
        let inspector_width = if hide_inspector {
            None
        } else {
            let max_for_window = (workspace_width * 0.45).max(MIN_INSPECTOR_WIDTH);
            Some(
                self.inspector_width
                    .clamp(MIN_INSPECTOR_WIDTH, MAX_INSPECTOR_WIDTH)
                    .min(max_for_window),
            )
        };
        let timeline_height = if hide_timeline {
            None
        } else {
            Some(
                self.timeline_height
                    .clamp(MIN_TIMELINE_HEIGHT, MAX_TIMELINE_HEIGHT),
            )
        };
        EffectiveLayout {
            compact,
            inspector_width,
            timeline_height,
        }
    }
}

/// Computed adaptive layout for one render/test snapshot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EffectiveLayout {
    pub compact: bool,
    pub inspector_width: Option<f32>,
    pub timeline_height: Option<f32>,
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
        out.push_str(&format!("reduced_motion={}\n", self.visual.reduced_motion));
        out.push_str(&format!("ui_scale={}\n", self.visual.ui_scale_percent));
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
            match key {
                "version" => {
                    if value != "1" {
                        return Err(format!("unsupported session version: {value}"));
                    }
                }
                "language" => {
                    staged.language = Language::from_code(value)
                        .ok_or_else(|| format!("unknown language: {value}"))?;
                }
                "inspector_width" => {
                    let width = value
                        .parse::<f32>()
                        .map_err(|_| format!("invalid inspector_width: {value}"))?;
                    staged.layout.set_inspector_width(width);
                }
                "timeline_height" => {
                    let height = value
                        .parse::<f32>()
                        .map_err(|_| format!("invalid timeline_height: {value}"))?;
                    staged.layout.set_timeline_height(height);
                }
                "collapsed" => {
                    let chars: Vec<char> = value.chars().collect();
                    if chars.len() != PanelId::COUNT {
                        return Err(format!("invalid collapsed mask: {value}"));
                    }
                    for (index, panel) in PanelId::ALL.into_iter().enumerate() {
                        staged.layout.set_collapsed(panel, chars[index] == '1');
                    }
                }
                "inspector_sections" => {
                    staged.inspector_sections.restore_mask(value)?;
                }
                "reduced_motion" => {
                    staged.visual.reduced_motion =
                        parse_bool(value).ok_or_else(|| format!("invalid bool: {value}"))?;
                }
                "ui_scale" => {
                    let percent = value
                        .parse::<u16>()
                        .map_err(|_| format!("invalid ui_scale: {value}"))?;
                    staged.visual.set_scale_percent(percent);
                }
                "checkpoint_reason" => {
                    staged.checkpoint_reason = CheckpointReason::ALL
                        .into_iter()
                        .find(|reason| reason.name() == value)
                        .ok_or_else(|| format!("unknown checkpoint_reason: {value}"))?;
                }
                "checkpoint_pin" => {
                    staged.checkpoint_pin =
                        parse_bool(value).ok_or_else(|| format!("invalid bool: {value}"))?;
                }
                "timeline_tab" => {
                    staged.timeline_tab = TimelineTab::from_id(value)
                        .ok_or_else(|| format!("unknown timeline_tab: {value}"))?;
                }
                "timeline_value_mode" => {
                    staged.timeline_value_mode = ValueMode::from_id(value)
                        .ok_or_else(|| format!("unknown timeline_value_mode: {value}"))?;
                }
                "ai_activity_tab" => {
                    staged.ai_activity_tab = AiActivityTab::from_id(value)
                        .ok_or_else(|| format!("unknown ai_activity_tab: {value}"))?;
                }
                "ai_activity_focus" => {
                    staged.ai_activity_focus = AiActivityFocus::from_id(value)
                        .ok_or_else(|| format!("unknown ai_activity_focus: {value}"))?;
                }
                "ai_activity_actor_filter" => {
                    if value.chars().any(char::is_control) {
                        return Err(format!("invalid ai_activity_actor_filter: {value}"));
                    }
                    staged.ai_activity_actor_filter = value.to_owned();
                }
                "ai_activity_kind_filter" => {
                    staged.ai_activity_kind_filter = ActivityKindFilter::from_id(value)
                        .ok_or_else(|| format!("unknown ai_activity_kind_filter: {value}"))?;
                }
                "ai_activity_branch_scoped" => {
                    staged.ai_activity_branch_scoped =
                        parse_bool(value).ok_or_else(|| format!("invalid bool: {value}"))?;
                }
                "ai_activity_tick_window" => {
                    staged.ai_activity_tick_window = TickWindow::from_id(value)
                        .ok_or_else(|| format!("unknown ai_activity_tick_window: {value}"))?;
                }
                "onboarding_current" => {
                    let index = value
                        .parse::<usize>()
                        .map_err(|_| format!("invalid onboarding_current: {value}"))?;
                    if !staged.onboarding.goto(index) {
                        return Err(format!("onboarding step out of range: {value}"));
                    }
                }
                "onboarding_completed" => {
                    let chars: Vec<char> = value.chars().collect();
                    if chars.len() != staged.onboarding.completed.len() {
                        return Err(format!("invalid onboarding_completed: {value}"));
                    }
                    for (index, ch) in chars.into_iter().enumerate() {
                        staged.onboarding.completed[index] = ch == '1';
                    }
                }
                "onboarding_dismissed" => {
                    staged.onboarding.dismissed =
                        parse_bool(value).ok_or_else(|| format!("invalid bool: {value}"))?;
                }
                "onboarding_finished" => {
                    staged.onboarding.finished =
                        parse_bool(value).ok_or_else(|| format!("invalid bool: {value}"))?;
                }
                "intent_mode" => {
                    intent_mode = Some(
                        GameMode::from_id(value)
                            .ok_or_else(|| format!("unknown mode id: {value}"))?,
                    );
                }
                "intent_scenario" => {
                    intent_scenario = Some(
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
        }
        if let (Some(mode), Some(scenario)) = (intent_mode, intent_scenario) {
            staged.session_intent = Some(SessionIntent {
                mode,
                scenario,
                draft: scenario.fixture(),
                ui_local_only: true,
            });
        }
        *self = staged;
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

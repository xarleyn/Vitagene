#[allow(unused_imports)]
use super::*;

use crate::genome_lab::{GenomeLabTab, MAX_RECENT_FILES};
use crate::help::HelpState;

#[cfg(test)]
thread_local! {
    static SERIALIZATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Default detached Genome Editor window size (logical pixels).
pub(crate) const GENOME_EDITOR_DEFAULT_WIDTH_PX: f32 = 1280.0;
pub(crate) const GENOME_EDITOR_DEFAULT_HEIGHT_PX: f32 = 900.0;
/// Minimum usable detached window size (`docs/06` §6.10).
pub(crate) const GENOME_EDITOR_MIN_WIDTH_PX: f32 = 900.0;
pub(crate) const GENOME_EDITOR_MIN_HEIGHT_PX: f32 = 600.0;
/// Sanity upper bound for persisted bounds (guards corrupted session files).
pub(crate) const GENOME_EDITOR_MAX_WIDTH_PX: f32 = 16_384.0;
pub(crate) const GENOME_EDITOR_MAX_HEIGHT_PX: f32 = 16_384.0;
const GENOME_EDITOR_MAX_COORDINATE_PX: f32 = 1_000_000.0;

/// Persisted window presentation state of the detached Genome Editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GenomeEditorWindowState {
    #[default]
    Windowed,
    Maximized,
    Fullscreen,
}

impl GenomeEditorWindowState {
    pub const fn id(self) -> &'static str {
        match self {
            GenomeEditorWindowState::Windowed => "windowed",
            GenomeEditorWindowState::Maximized => "maximized",
            GenomeEditorWindowState::Fullscreen => "fullscreen",
        }
    }

    pub fn from_id(value: &str) -> Option<Self> {
        match value {
            "windowed" => Some(GenomeEditorWindowState::Windowed),
            "maximized" => Some(GenomeEditorWindowState::Maximized),
            "fullscreen" => Some(GenomeEditorWindowState::Fullscreen),
            _ => None,
        }
    }
}

/// Persisted detached Genome Editor bounds (logical pixels, `WindowBounds`
/// restore size for maximized/fullscreen states).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GenomeEditorBounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub state: GenomeEditorWindowState,
}

impl Default for GenomeEditorBounds {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            width: GENOME_EDITOR_DEFAULT_WIDTH_PX,
            height: GENOME_EDITOR_DEFAULT_HEIGHT_PX,
            state: GenomeEditorWindowState::Windowed,
        }
    }
}

impl GenomeEditorBounds {
    pub fn parse_bounds(value: &str) -> Result<(f32, f32, f32, f32), String> {
        let parts: Vec<&str> = value.split(',').collect();
        if parts.len() != 4 {
            return Err(format!("invalid genome_editor_bounds: {value}"));
        }
        let mut numbers = [0.0f32; 4];
        for (index, part) in parts.iter().enumerate() {
            let parsed = part
                .trim()
                .parse::<f32>()
                .map_err(|_| format!("invalid genome_editor_bounds: {value}"))?;
            if !parsed.is_finite() {
                return Err(format!("invalid genome_editor_bounds: {value}"));
            }
            numbers[index] = parsed;
        }
        let [x, y, width, height] = numbers;
        if x.abs() > GENOME_EDITOR_MAX_COORDINATE_PX
            || y.abs() > GENOME_EDITOR_MAX_COORDINATE_PX
            || !(GENOME_EDITOR_MIN_WIDTH_PX..=GENOME_EDITOR_MAX_WIDTH_PX).contains(&width)
            || !(GENOME_EDITOR_MIN_HEIGHT_PX..=GENOME_EDITOR_MAX_HEIGHT_PX).contains(&height)
        {
            return Err(format!("out-of-range genome_editor_bounds: {value}"));
        }
        Ok((x, y, width, height))
    }

    pub fn format_bounds(&self) -> String {
        format!(
            "{:.1},{:.1},{:.1},{:.1}",
            self.x, self.y, self.width, self.height
        )
    }

    /// Clamps these bounds into a display's visible rectangle so a restored
    /// window can never open fully off-screen.
    pub fn clamped_to(
        self,
        visible_x: f32,
        visible_y: f32,
        visible_width: f32,
        visible_height: f32,
    ) -> Self {
        let visible_width = visible_width.max(1.0);
        let visible_height = visible_height.max(1.0);
        let min_width = GENOME_EDITOR_MIN_WIDTH_PX.min(visible_width);
        let min_height = GENOME_EDITOR_MIN_HEIGHT_PX.min(visible_height);
        let width = self.width.clamp(min_width, visible_width);
        let height = self.height.clamp(min_height, visible_height);
        let max_x = visible_x + visible_width - width;
        let max_y = visible_y + visible_height - height;
        let x = self.x.clamp(visible_x, max_x.max(visible_x));
        let y = self.y.clamp(visible_y, max_y.max(visible_y));
        Self {
            x,
            y,
            width,
            height,
            state: self.state,
        }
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
    Nexus,
    Help,
    Leaderboard,
    LineageExplorer,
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
    pub(super) focused: FocusRegion,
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
#[derive(Debug, Clone, PartialEq)]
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
    /// UI-local Help overlay focus state (ISA row selection).
    pub help: HelpState,
    pub focus: FocusModel,
    /// Last save-dialog reason/pin choice (UI-local preference only; never
    /// checkpoint IDs or world identity).
    pub checkpoint_reason: CheckpointReason,
    pub checkpoint_pin: bool,
    pub autosave_minutes: u16,
    pub autosave_by_tick: bool,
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
    /// Viewport overview minimap visibility (UI-local preference, VIT-120).
    pub minimap_visible: bool,
    /// Follow-selected-cell preference (UI-local, VIT-120). Auto-clears when
    /// the followed cell dies or the world/branch/epoch context changes.
    pub follow_selection: bool,
    /// Detached Genome Editor window state (VIT-134, additive v1 keys).
    pub genome_editor_detached: bool,
    pub genome_editor_tab: GenomeLabTab,
    pub genome_editor_bounds: Option<GenomeEditorBounds>,
    /// Active Genome Lab document tab id (additive v1 key, no document
    /// contents persisted).
    pub genome_editor_active_document: Option<u64>,
    /// Bounded recent `.asm`/`.vgen` document paths (additive v1 keys).
    pub genome_editor_recent_files: Vec<PathBuf>,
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
            help: HelpState::default(),
            focus: FocusModel::default(),
            checkpoint_reason: CheckpointReason::Manual,
            checkpoint_pin: true,
            autosave_minutes: crate::world_saving::DEFAULT_AUTOSAVE_MINUTES,
            autosave_by_tick: true,
            timeline_tab: TimelineTab::Analytics,
            timeline_value_mode: ValueMode::Raw,
            ai_activity_tab: AiActivityTab::Activity,
            ai_activity_focus: AiActivityFocus::Tabs,
            ai_activity_actor_filter: String::new(),
            ai_activity_kind_filter: ActivityKindFilter::All,
            ai_activity_branch_scoped: true,
            ai_activity_tick_window: TickWindow::All,
            minimap_visible: true,
            follow_selection: false,
            genome_editor_detached: false,
            genome_editor_tab: GenomeLabTab::Editor,
            genome_editor_bounds: None,
            genome_editor_active_document: None,
            genome_editor_recent_files: Vec::new(),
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

    pub(super) fn ui_scale_percent(&self) -> u16 {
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

    /// Cheap unchanged-frame check. Compare the model as a whole so a new
    /// preference automatically participates. Float equality ignores signed
    /// zero and Path equality normalizes separators, unlike the file format.
    pub(crate) fn same_file_input(&self, other: &Self) -> bool {
        let bounds = |b: GenomeEditorBounds| [b.x, b.y, b.width, b.height].map(f32::to_bits);
        self == other
            && self.layout.inspector_width.to_bits() == other.layout.inspector_width.to_bits()
            && self.layout.timeline_height.to_bits() == other.layout.timeline_height.to_bits()
            && self.genome_editor_bounds.map(bounds) == other.genome_editor_bounds.map(bounds)
            && self
                .genome_editor_recent_files
                .iter()
                .zip(&other.genome_editor_recent_files)
                .all(|(a, b)| a.as_os_str() == b.as_os_str())
    }

    #[cfg(test)]
    pub(crate) fn serialization_count() -> usize {
        SERIALIZATIONS.get()
    }

    /// Deterministic local session snapshot (layout + UI prefs + onboarding).
    /// This is intentionally plain `key=value` lines: no world state, no
    /// secrets, stable order for tests/round-trip.
    pub fn persist_local(&self) -> String {
        #[cfg(test)]
        SERIALIZATIONS.set(SERIALIZATIONS.get() + 1);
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
            "inspector_order={}\n",
            self.inspector_sections.order_ids()
        ));
        out.push_str(&format!(
            "inspector_section_focus={}\n",
            self.inspector_section_focus.id()
        ));
        out.push_str(&format!("reduced_motion={}\n", self.visual.reduced_motion));
        out.push_str(&format!("dev_mode={}\n", self.visual.dev_mode));
        out.push_str(&format!("minimap_visible={}\n", self.minimap_visible));
        out.push_str(&format!("follow_selection={}\n", self.follow_selection));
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
        out.push_str(&format!("autosave_minutes={}\n", self.autosave_minutes));
        out.push_str(&format!("autosave_tick_limit={}\n", self.autosave_by_tick));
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
        out.push_str(&format!(
            "genome_editor_detached={}\n",
            self.genome_editor_detached
        ));
        out.push_str(&format!(
            "genome_editor_tab={}\n",
            self.genome_editor_tab.id()
        ));
        if let Some(bounds) = &self.genome_editor_bounds {
            out.push_str(&format!(
                "genome_editor_bounds={}\n",
                bounds.format_bounds()
            ));
            out.push_str(&format!(
                "genome_editor_bounds_state={}\n",
                bounds.state.id()
            ));
        }
        if let Some(tab_id) = self.genome_editor_active_document
            && tab_id != 0
        {
            out.push_str(&format!("genome_editor_active_document={tab_id}\n"));
        }
        let recent: Vec<String> = self
            .genome_editor_recent_files
            .iter()
            .filter_map(|path| path.to_str())
            .filter(|value| !value.is_empty() && !value.chars().any(char::is_control))
            .take(MAX_RECENT_FILES)
            .map(str::to_owned)
            .collect();
        if !recent.is_empty() {
            out.push_str(&format!("genome_editor_recent_count={}\n", recent.len()));
            for (index, path) in recent.iter().enumerate() {
                out.push_str(&format!("genome_editor_recent_{index}={path}\n"));
            }
        }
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
        staged.finalize_recent_files();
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
        staged.finalize_recent_files();
        *self = staged;
        Ok(ignored)
    }

    /// Removes placeholder/duplicate/control-character/overflow entries from
    /// restored recent document paths.
    fn finalize_recent_files(&mut self) {
        let mut clean: Vec<PathBuf> = Vec::new();
        for path in std::mem::take(&mut self.genome_editor_recent_files) {
            let Some(text) = path.to_str() else {
                continue;
            };
            if text.is_empty() || text.chars().any(char::is_control) {
                continue;
            }
            if !clean.iter().any(|existing| existing == &path) {
                clean.push(path);
            }
            if clean.len() >= MAX_RECENT_FILES {
                break;
            }
        }
        self.genome_editor_recent_files = clean;
    }

    pub(super) fn apply_local_intent(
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

    pub(super) fn apply_local_entry(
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
            "inspector_order" => self.inspector_sections.restore_order(value),
            "inspector_section_focus" => {
                self.inspector_section_focus = InspectorSection::from_id(value)
                    .ok_or_else(|| format!("unknown inspector_section_focus: {value}"))?;
            }
            "reduced_motion" => {
                self.visual.reduced_motion =
                    parse_bool(value).ok_or_else(|| format!("invalid bool: {value}"))?;
            }
            "dev_mode" => {
                self.visual.dev_mode =
                    parse_bool(value).ok_or_else(|| format!("invalid bool: {value}"))?;
            }
            "minimap_visible" => {
                self.minimap_visible =
                    parse_bool(value).ok_or_else(|| format!("invalid bool: {value}"))?;
            }
            "follow_selection" => {
                self.follow_selection =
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
            "autosave_minutes" => {
                self.autosave_minutes = value
                    .parse::<u16>()
                    .ok()
                    .filter(|value| crate::world_saving::AUTOSAVE_CHOICES.contains(value))
                    .ok_or_else(|| format!("invalid autosave_minutes: {value}"))?;
            }
            "autosave_tick_limit" => {
                self.autosave_by_tick =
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
            "genome_editor_detached" => {
                self.genome_editor_detached =
                    parse_bool(value).ok_or_else(|| format!("invalid bool: {value}"))?;
            }
            "genome_editor_tab" => {
                self.genome_editor_tab = GenomeLabTab::from_id(value)
                    .ok_or_else(|| format!("unknown genome_editor_tab: {value}"))?;
            }
            "genome_editor_bounds" => {
                let (x, y, width, height) = GenomeEditorBounds::parse_bounds(value)?;
                let state = self
                    .genome_editor_bounds
                    .map(|bounds| bounds.state)
                    .unwrap_or_default();
                self.genome_editor_bounds = Some(GenomeEditorBounds {
                    x,
                    y,
                    width,
                    height,
                    state,
                });
            }
            "genome_editor_bounds_state" => {
                let state = GenomeEditorWindowState::from_id(value)
                    .ok_or_else(|| format!("unknown genome_editor_bounds_state: {value}"))?;
                let mut bounds = self.genome_editor_bounds.unwrap_or_default();
                bounds.state = state;
                self.genome_editor_bounds = Some(bounds);
            }
            "genome_editor_active_document" => {
                let raw = value
                    .parse::<u64>()
                    .map_err(|_| format!("invalid genome_editor_active_document: {value}"))?;
                if raw == 0 {
                    return Err(format!("invalid genome_editor_active_document: {value}"));
                }
                self.genome_editor_active_document = Some(raw);
            }
            "genome_editor_recent_count" => {
                let count = value
                    .parse::<usize>()
                    .map_err(|_| format!("invalid genome_editor_recent_count: {value}"))?;
                if count > MAX_RECENT_FILES {
                    return Err(format!("out-of-range genome_editor_recent_count: {value}"));
                }
                self.genome_editor_recent_files = vec![PathBuf::new(); count];
            }
            key if key.starts_with("genome_editor_recent_") => {
                let index = key["genome_editor_recent_".len()..]
                    .parse::<usize>()
                    .map_err(|_| format!("invalid recent key: {key}"))?;
                if index >= MAX_RECENT_FILES {
                    return Err(format!("out-of-range recent index: {index}"));
                }
                if value.is_empty() || value.chars().any(char::is_control) {
                    return Err(format!("invalid recent path at index {index}"));
                }
                if self.genome_editor_recent_files.len() <= index {
                    self.genome_editor_recent_files
                        .resize(index + 1, PathBuf::new());
                }
                self.genome_editor_recent_files[index] = PathBuf::from(value);
            }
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

    pub fn set_dev_mode(&mut self, enabled: bool) {
        self.visual.dev_mode = enabled;
    }

    pub fn toggle_dev_mode(&mut self) -> bool {
        self.visual.dev_mode = !self.visual.dev_mode;
        self.visual.dev_mode
    }

    pub fn toggle_minimap_visible(&mut self) -> bool {
        self.minimap_visible = !self.minimap_visible;
        self.minimap_visible
    }

    pub fn set_follow_selection(&mut self, enabled: bool) {
        self.follow_selection = enabled;
    }
}

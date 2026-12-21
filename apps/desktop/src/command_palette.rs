//! Command palette: discoverable UI/simulation actions, panels, visual modes
//! and ISA v1 reference entries.
//!
//! The palette is not an arbitrary console. Every executable entry carries an
//! explicit [`PaletteAction`] routed by the desktop shell through the existing
//! `SimBridge` methods or UI-session methods; unavailable actions stay visible
//! with an explicit reason and never execute.

use vitagene_protocol::sim::SimState;
use vitagene_render::CellColorMode;
use vitagene_ui_editor::POWER_TOOLS_COMMANDS;

use crate::game_modes::{GameMode, HostCapabilityFacts, ToolAvailability};
use crate::i18n::{ISA_V1_MNEMONICS, Language, tr};
use crate::ui_session::{InspectorSection, PanelId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteGroup {
    Action,
    Panel,
    Visual,
    Settings,
    Reference,
}

impl PaletteGroup {
    pub const ALL: [PaletteGroup; 5] = [
        PaletteGroup::Action,
        PaletteGroup::Panel,
        PaletteGroup::Visual,
        PaletteGroup::Settings,
        PaletteGroup::Reference,
    ];

    pub const fn label_key(self) -> &'static str {
        match self {
            PaletteGroup::Action => "palette.group.action",
            PaletteGroup::Panel => "palette.group.panel",
            PaletteGroup::Visual => "palette.group.visual",
            PaletteGroup::Settings => "palette.group.settings",
            PaletteGroup::Reference => "palette.group.reference",
        }
    }
}

/// Executable UI actions. Simulation-affecting actions map to explicit
/// `SimBridge` calls in `VitageneDesktop::invoke_palette_action`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteAction {
    TogglePlay,
    StepOne,
    FitWorld,
    ResetZoom,
    GoToCellPrompt,
    ToggleMinimap,
    ToggleFollowSelection,
    OpenSettings,
    OpenWorldWizard,
    OpenGenomeLab,
    OpenGenomeEditorWindow,
    GenomeNewTab,
    GenomeNewFromTemplate,
    GenomeOpenFile,
    GenomeSaveFile,
    GenomeSaveFileAs,
    GenomeImportVgen,
    GenomeExportVgen,
    GenomeImportSelectedCell,
    GenomeCloseTab,
    GenomeExplorerTab,
    OpenCheckpoints,
    OpenInterventions,
    OpenTimeline,
    OpenWorldBrowser,
    OpenAiActivity,
    OpenNexus,
    OpenLeaderboard,
    OpenHelp,
    OpenEditEnvironment,
    OpenInjectGenome,
    OpenApplyGenome,
    OpenSaveCheckpoint,
    OpenAnalytics,
    FocusInspectorSection(InspectorSection),
    ToggleOnboarding,
    TogglePanel(PanelId),
    SetColorMode(CellColorMode),
    SetLanguage(Language),
    ResetLayout,
    ResetOnboarding,
    ResetSession,
    InspectorNarrower,
    InspectorWider,
    TimelineShorter,
    TimelineTaller,
    ToggleReducedMotion,
    ToggleDevMode,
    EditorFind,
    EditorReplace,
    EditorFindNext,
    EditorFindPrevious,
    EditorReplaceAll,
    EditorGoToLine,
    EditorOutline,
    EditorToggleFold,
    EditorFoldAll,
    EditorUnfoldAll,
    EditorDuplicateLine,
    EditorDuplicateSelection,
    EditorMoveLineUp,
    EditorMoveLineDown,
    EditorDeleteLine,
    EditorToggleLineComment,
    EditorMatchBracket,
    EditorFormatDocument,
    EditorCompletion,
    EditorGoToDefinition,
    EditorFindReferences,
}

impl PaletteAction {
    /// Localization key for editor command entries (both catalog languages
    /// are indexed in palette search).
    pub const fn editor_title_key(self) -> Option<&'static str> {
        match self {
            PaletteAction::EditorFind => Some("command.editor.find"),
            PaletteAction::EditorReplace => Some("command.editor.replace"),
            PaletteAction::EditorFindNext => Some("command.editor.findNext"),
            PaletteAction::EditorFindPrevious => Some("command.editor.findPrevious"),
            PaletteAction::EditorReplaceAll => Some("command.editor.replaceAll"),
            PaletteAction::EditorGoToLine => Some("command.editor.gotoLine"),
            PaletteAction::EditorOutline => Some("command.editor.outline"),
            PaletteAction::EditorToggleFold => Some("command.editor.toggleFold"),
            PaletteAction::EditorFoldAll => Some("command.editor.foldAll"),
            PaletteAction::EditorUnfoldAll => Some("command.editor.unfoldAll"),
            PaletteAction::EditorDuplicateLine => Some("command.editor.duplicateLine"),
            PaletteAction::EditorDuplicateSelection => Some("command.editor.duplicateSelection"),
            PaletteAction::EditorMoveLineUp => Some("command.editor.moveLineUp"),
            PaletteAction::EditorMoveLineDown => Some("command.editor.moveLineDown"),
            PaletteAction::EditorDeleteLine => Some("command.editor.deleteLine"),
            PaletteAction::EditorToggleLineComment => Some("command.editor.toggleLineComment"),
            PaletteAction::EditorMatchBracket => Some("command.editor.matchBracket"),
            PaletteAction::EditorFormatDocument => Some("command.editor.formatDocument"),
            PaletteAction::EditorCompletion => Some("command.editor.completion"),
            PaletteAction::EditorGoToDefinition => Some("command.editor.gotoDefinition"),
            PaletteAction::EditorFindReferences => Some("command.editor.findReferences"),
            _ => None,
        }
    }
}

/// Map a stable power-tools command id to its palette action.
pub fn editor_command_action(id: &str) -> Option<PaletteAction> {
    match id {
        "editor.find" => Some(PaletteAction::EditorFind),
        "editor.replace" => Some(PaletteAction::EditorReplace),
        "editor.findNext" => Some(PaletteAction::EditorFindNext),
        "editor.findPrevious" => Some(PaletteAction::EditorFindPrevious),
        "editor.replaceAll" => Some(PaletteAction::EditorReplaceAll),
        "editor.gotoLine" => Some(PaletteAction::EditorGoToLine),
        "editor.outline" => Some(PaletteAction::EditorOutline),
        "editor.toggleFold" => Some(PaletteAction::EditorToggleFold),
        "editor.foldAll" => Some(PaletteAction::EditorFoldAll),
        "editor.unfoldAll" => Some(PaletteAction::EditorUnfoldAll),
        "editor.duplicateLine" => Some(PaletteAction::EditorDuplicateLine),
        "editor.duplicateSelection" => Some(PaletteAction::EditorDuplicateSelection),
        "editor.moveLineUp" => Some(PaletteAction::EditorMoveLineUp),
        "editor.moveLineDown" => Some(PaletteAction::EditorMoveLineDown),
        "editor.deleteLine" => Some(PaletteAction::EditorDeleteLine),
        "editor.toggleLineComment" => Some(PaletteAction::EditorToggleLineComment),
        "editor.matchBracket" => Some(PaletteAction::EditorMatchBracket),
        "editor.formatDocument" => Some(PaletteAction::EditorFormatDocument),
        "editor.completion" => Some(PaletteAction::EditorCompletion),
        "editor.gotoDefinition" => Some(PaletteAction::EditorGoToDefinition),
        "editor.findReferences" => Some(PaletteAction::EditorFindReferences),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteAvailability {
    Available,
    Unavailable(&'static str),
    Reference(&'static str),
}

impl PaletteAvailability {
    pub const fn reason_key(self) -> Option<&'static str> {
        match self {
            PaletteAvailability::Available => None,
            PaletteAvailability::Unavailable(reason) | PaletteAvailability::Reference(reason) => {
                Some(reason)
            }
        }
    }

    pub const fn is_available(self) -> bool {
        matches!(self, PaletteAvailability::Available)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteEntry {
    pub id: String,
    pub group: PaletteGroup,
    pub label: String,
    pub detail: String,
    /// Lowercased search haystack (localized + EN labels, id, shortcut, ISA).
    pub search: String,
    pub shortcut: Option<&'static str>,
    pub action: Option<PaletteAction>,
    pub availability: PaletteAvailability,
}

impl PaletteEntry {
    pub fn is_executable(&self) -> bool {
        self.action.is_some() && self.availability.is_available()
    }
}

/// Simulation state snapshot + host capability facts needed to compute action
/// availability without touching `SimBridge`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaletteContext {
    pub sim_state: SimState,
    pub can_play: bool,
    pub can_pause: bool,
    pub can_step: bool,
    pub pending: bool,
    pub mode: GameMode,
    pub facts: HostCapabilityFacts,
    pub checkpoint_available: bool,
}

impl PaletteContext {
    pub const fn new(
        sim_state: SimState,
        can_play: bool,
        can_pause: bool,
        can_step: bool,
        pending: bool,
    ) -> Self {
        Self {
            sim_state,
            can_play,
            can_pause,
            can_step,
            pending,
            mode: GameMode::Genesis,
            facts: HostCapabilityFacts::desktop_default(),
            checkpoint_available: true,
        }
    }

    pub const fn with_policy(
        mut self,
        mode: GameMode,
        facts: HostCapabilityFacts,
        checkpoint_available: bool,
    ) -> Self {
        self.mode = mode;
        self.facts = facts;
        self.checkpoint_available = checkpoint_available;
        self
    }
}

/// Builds deterministic palette entries for the current status, layout and
/// language. Pure UI state; no simulation calls.
pub fn build_palette_entries(
    ctx: PaletteContext,
    layout: &crate::ui_session::PanelLayout,
    lang: Language,
) -> Vec<PaletteEntry> {
    let mut entries = Vec::new();
    let sim_available = |available: bool| {
        if available {
            PaletteAvailability::Available
        } else {
            PaletteAvailability::Unavailable("palette.reason.sim_state")
        }
    };

    // Action group.
    let running = ctx.sim_state == SimState::Running && !ctx.pending;
    let play_pause_label = if running {
        tr(lang, "palette.action.pause")
    } else {
        tr(lang, "palette.action.play")
    };
    let play_pause_reason = if running {
        if ctx.can_pause {
            PaletteAvailability::Available
        } else {
            PaletteAvailability::Unavailable("palette.reason.sim_state")
        }
    } else if ctx.can_play {
        PaletteAvailability::Available
    } else {
        PaletteAvailability::Unavailable("palette.reason.sim_state")
    };
    entries.push(entry(
        "action.play_pause",
        PaletteGroup::Action,
        play_pause_label,
        tr(lang, "palette.action.play_pause_detail"),
        Some("Space"),
        Some(PaletteAction::TogglePlay),
        play_pause_reason,
        lang,
    ));
    entries.push(entry(
        "action.step",
        PaletteGroup::Action,
        tr(lang, "palette.action.step"),
        tr(lang, "palette.action.step_detail"),
        None,
        Some(PaletteAction::StepOne),
        sim_available(ctx.can_step),
        lang,
    ));
    entries.push(entry(
        "action.fit_world",
        PaletteGroup::Action,
        tr(lang, "palette.action.fit_world"),
        tr(lang, "palette.action.fit_world_detail"),
        Some("Home"),
        Some(PaletteAction::FitWorld),
        PaletteAvailability::Available,
        lang,
    ));
    entries.push(entry(
        "action.reset_zoom",
        PaletteGroup::Action,
        tr(lang, "palette.action.reset_zoom"),
        tr(lang, "palette.action.reset_zoom_detail"),
        Some("0"),
        Some(PaletteAction::ResetZoom),
        PaletteAvailability::Available,
        lang,
    ));
    entries.push(entry(
        "action.go_to_cell",
        PaletteGroup::Action,
        tr(lang, "palette.action.go_to_cell"),
        tr(lang, "palette.action.go_to_cell_detail"),
        Some("Ctrl+Shift+F"),
        Some(PaletteAction::GoToCellPrompt),
        PaletteAvailability::Available,
        lang,
    ));
    entries.push(entry(
        "action.toggle_minimap",
        PaletteGroup::Action,
        tr(lang, "palette.action.toggle_minimap"),
        tr(lang, "palette.action.toggle_minimap_detail"),
        Some("M"),
        Some(PaletteAction::ToggleMinimap),
        PaletteAvailability::Available,
        lang,
    ));
    entries.push(entry(
        "action.toggle_follow_selection",
        PaletteGroup::Action,
        tr(lang, "palette.action.toggle_follow_selection"),
        tr(lang, "palette.action.toggle_follow_selection_detail"),
        Some("Ctrl+Shift+O"),
        Some(PaletteAction::ToggleFollowSelection),
        PaletteAvailability::Available,
        lang,
    ));
    // Capability/mode-driven mutation actions. Availability is derived from
    // real GetCapabilities + host facts; available entries route to the real
    // UI panel that performs the workflow.
    let mode_tool_availability = |tool_id: &str| match ctx.facts.tool_availability(tool_id) {
        ToolAvailability::Available => PaletteAvailability::Available,
        ToolAvailability::Unavailable(reason) => PaletteAvailability::Unavailable(reason),
    };
    for (id, label_key, action, availability) in [
        (
            "action.edit_environment",
            "palette.action.edit_environment",
            PaletteAction::OpenEditEnvironment,
            mode_tool_availability("environment_edit"),
        ),
        (
            "action.inject_genome",
            "palette.action.inject_genome",
            PaletteAction::OpenInjectGenome,
            mode_tool_availability("genome_inject"),
        ),
        (
            "action.save_checkpoint",
            "palette.action.save_checkpoint",
            PaletteAction::OpenSaveCheckpoint,
            if ctx.checkpoint_available {
                PaletteAvailability::Available
            } else {
                PaletteAvailability::Unavailable("unavailable.checkpoint_ui")
            },
        ),
        (
            "action.apply_genome",
            "palette.action.apply_genome",
            PaletteAction::OpenApplyGenome,
            mode_tool_availability("genome_apply"),
        ),
        (
            "action.analytics",
            "palette.action.analytics",
            PaletteAction::OpenAnalytics,
            mode_tool_availability("analytics"),
        ),
    ] {
        let mode_label = ctx.mode.canonical_name();
        let detail = match availability {
            PaletteAvailability::Available => {
                format!("{} · {mode_label}", tr(lang, label_key))
            }
            PaletteAvailability::Unavailable(reason) | PaletteAvailability::Reference(reason) => {
                format!("{} · {mode_label}", tr(lang, reason))
            }
        };
        entries.push(entry(
            id,
            PaletteGroup::Action,
            tr(lang, label_key),
            detail,
            None,
            Some(action),
            availability,
            lang,
        ));
    }

    // Panel toggles.
    for panel in PanelId::ALL {
        let collapsed = layout.is_collapsed(panel);
        let prefix_key = if collapsed {
            "palette.action.show_panel"
        } else {
            "palette.action.hide_panel"
        };
        let label = format!("{}: {}", tr(lang, prefix_key), tr(lang, panel.label_key()));
        entries.push(entry(
            &format!("panel.{}", panel.id()),
            PaletteGroup::Panel,
            label,
            tr(lang, panel.label_key()),
            None,
            Some(PaletteAction::TogglePanel(panel)),
            PaletteAvailability::Available,
            lang,
        ));
    }

    // Visual modes.
    for mode in CellColorMode::ALL {
        let label = format!("{} {}", mode.glyph(), tr(lang, visual_mode_key(mode)));
        entries.push(entry(
            &format!("visual.{}", visual_mode_id(mode)),
            PaletteGroup::Visual,
            label,
            tr(lang, visual_mode_key(mode)),
            None,
            Some(PaletteAction::SetColorMode(mode)),
            PaletteAvailability::Available,
            lang,
        ));
    }

    // Session/settings actions.
    for (id, label_key, shortcut, action) in [
        (
            "settings.open",
            "palette.action.open_settings",
            Some("Ctrl+,"),
            PaletteAction::OpenSettings,
        ),
        (
            "settings.world_wizard",
            "palette.action.new_world",
            Some("Ctrl+Shift+W"),
            PaletteAction::OpenWorldWizard,
        ),
        (
            "settings.genome_lab",
            "palette.action.open_genome_lab",
            Some("Ctrl+Shift+G"),
            PaletteAction::OpenGenomeLab,
        ),
        (
            "settings.genome_editor_window",
            "palette.action.open_genome_editor_window",
            Some("Ctrl+Shift+E"),
            PaletteAction::OpenGenomeEditorWindow,
        ),
        (
            "settings.checkpoints",
            "palette.action.open_checkpoints",
            Some("Ctrl+Shift+K"),
            PaletteAction::OpenCheckpoints,
        ),
        (
            "settings.interventions",
            "palette.action.open_interventions",
            Some("Ctrl+Shift+I"),
            PaletteAction::OpenInterventions,
        ),
        (
            "settings.timeline",
            "palette.action.open_timeline",
            Some("Ctrl+Shift+T"),
            PaletteAction::OpenTimeline,
        ),
        (
            "settings.world_browser",
            "palette.action.open_world_browser",
            Some("Ctrl+Shift+B"),
            PaletteAction::OpenWorldBrowser,
        ),
        (
            "settings.ai_activity",
            "palette.action.open_ai_activity",
            Some("Ctrl+Shift+A"),
            PaletteAction::OpenAiActivity,
        ),
        (
            "settings.nexus",
            "palette.action.open_nexus",
            Some("Ctrl+Shift+N"),
            PaletteAction::OpenNexus,
        ),
        (
            "settings.help",
            "palette.action.open_help",
            Some("F1"),
            PaletteAction::OpenHelp,
        ),
        (
            "settings.controls",
            "palette.action.controls",
            None,
            PaletteAction::OpenHelp,
        ),
        (
            "settings.toggle_onboarding",
            "palette.action.toggle_onboarding",
            None,
            PaletteAction::ToggleOnboarding,
        ),
        (
            "settings.reset_layout",
            "palette.action.reset_layout",
            None,
            PaletteAction::ResetLayout,
        ),
        (
            "settings.reset_onboarding",
            "palette.action.reset_onboarding",
            None,
            PaletteAction::ResetOnboarding,
        ),
        (
            "settings.reset_session",
            "palette.action.reset_session",
            None,
            PaletteAction::ResetSession,
        ),
        (
            "settings.inspector_narrower",
            "palette.action.inspector_narrower",
            Some("Inspector focus · Right"),
            PaletteAction::InspectorNarrower,
        ),
        (
            "settings.inspector_wider",
            "palette.action.inspector_wider",
            Some("Inspector focus · Left"),
            PaletteAction::InspectorWider,
        ),
        (
            "settings.timeline_shorter",
            "palette.action.timeline_shorter",
            Some("Timeline focus · Down"),
            PaletteAction::TimelineShorter,
        ),
        (
            "settings.timeline_taller",
            "palette.action.timeline_taller",
            Some("Timeline focus · Up"),
            PaletteAction::TimelineTaller,
        ),
        (
            "settings.toggle_reduced_motion",
            "palette.action.toggle_reduced_motion",
            None,
            PaletteAction::ToggleReducedMotion,
        ),
        (
            "settings.toggle_dev_mode",
            "palette.action.toggle_dev_mode",
            Some("F3"),
            PaletteAction::ToggleDevMode,
        ),
        (
            "settings.language_en",
            "palette.action.language_en",
            None,
            PaletteAction::SetLanguage(Language::En),
        ),
        (
            "settings.language_ru",
            "palette.action.language_ru",
            None,
            PaletteAction::SetLanguage(Language::Ru),
        ),
    ] {
        entries.push(entry(
            id,
            PaletteGroup::Settings,
            tr(lang, label_key),
            tr(lang, label_key),
            shortcut,
            Some(action),
            PaletteAvailability::Available,
            lang,
        ));
    }

    // Genome Editor documents/files (VIT-130): UI-local file commands.
    for (id, label_key, shortcut, action) in [
        (
            "settings.genome_new_tab",
            "palette.action.genome_new_tab",
            Some("Ctrl+N"),
            PaletteAction::GenomeNewTab,
        ),
        (
            "settings.genome_new_from_template",
            "palette.action.genome_new_from_template",
            None,
            PaletteAction::GenomeNewFromTemplate,
        ),
        (
            "settings.genome_open_file",
            "palette.action.genome_open_file",
            Some("Ctrl+O"),
            PaletteAction::GenomeOpenFile,
        ),
        (
            "settings.genome_save_file",
            "palette.action.genome_save_file",
            Some("Ctrl+S"),
            PaletteAction::GenomeSaveFile,
        ),
        (
            "settings.genome_save_file_as",
            "palette.action.genome_save_file_as",
            Some("Ctrl+Shift+S"),
            PaletteAction::GenomeSaveFileAs,
        ),
        (
            "settings.genome_import_vgen",
            "palette.action.genome_import_vgen",
            None,
            PaletteAction::GenomeImportVgen,
        ),
        (
            "settings.genome_export_vgen",
            "palette.action.genome_export_vgen",
            None,
            PaletteAction::GenomeExportVgen,
        ),
        (
            "settings.genome_import_cell",
            "palette.action.genome_import_cell",
            None,
            PaletteAction::GenomeImportSelectedCell,
        ),
        (
            "settings.genome_close_tab",
            "palette.action.genome_close_tab",
            Some("Ctrl+W"),
            PaletteAction::GenomeCloseTab,
        ),
        (
            "settings.genome_explorer_tab",
            "palette.action.genome_explorer_tab",
            None,
            PaletteAction::GenomeExplorerTab,
        ),
    ] {
        entries.push(entry(
            id,
            PaletteGroup::Action,
            tr(lang, label_key),
            tr(lang, label_key),
            shortcut,
            Some(action),
            PaletteAvailability::Available,
            lang,
        ));
    }

    // Debugger v2.1 inspector sections (non-mutating focus shortcuts).
    for (id, label_key, section) in [
        (
            "settings.debugger_vm",
            "palette.action.focus_vm",
            InspectorSection::Vm,
        ),
        (
            "settings.debugger_regulation",
            "palette.action.focus_regulation",
            InspectorSection::Regulation,
        ),
        (
            "settings.debugger_energy",
            "palette.action.focus_energy",
            InspectorSection::Energy,
        ),
    ] {
        entries.push(entry(
            id,
            PaletteGroup::Settings,
            tr(lang, label_key),
            tr(lang, "palette.action.focus_section_detail"),
            None,
            Some(PaletteAction::FocusInspectorSection(section)),
            PaletteAvailability::Available,
            lang,
        ));
    }

    // ISA v1 reference entries: mnemonics stay untranslated in all languages;
    // the detail line exposes descriptor operands/encoding/description.
    for mnemonic in ISA_V1_MNEMONICS {
        let label = format!("ISA v1 · {mnemonic}");
        entries.push(entry(
            &format!("isa.{}", mnemonic.to_ascii_lowercase()),
            PaletteGroup::Reference,
            label,
            crate::help::palette_opcode_detail(lang, mnemonic),
            None,
            None,
            PaletteAvailability::Reference("palette.reason.reference_only"),
            lang,
        ));
    }

    // Genome editor power tools (VIT-136): descriptors come from the
    // vitagene-ui-editor crate; format-document is desktop-specific. Appended
    // after ISA reference entries so existing palette selection order is kept.
    for descriptor in POWER_TOOLS_COMMANDS {
        if let Some(action) = editor_command_action(descriptor.id) {
            entries.push(entry(
                descriptor.id,
                PaletteGroup::Action,
                tr(lang, descriptor.title_key).to_string(),
                tr(lang, descriptor.title_key).to_string(),
                Some(descriptor.shortcut),
                Some(action),
                PaletteAvailability::Available,
                lang,
            ));
        }
    }
    entries.push(entry(
        "editor.formatDocument",
        PaletteGroup::Action,
        tr(lang, "command.editor.formatDocument").to_string(),
        tr(lang, "command.editor.formatDocument").to_string(),
        Some("Shift+Alt+F"),
        Some(PaletteAction::EditorFormatDocument),
        PaletteAvailability::Available,
        lang,
    ));

    // Leaderboard / Hall of Fame overlay (VIT-142). Stable id comes from the
    // standalone UI crate; EN/RU title/detail stay in the desktop catalog.
    entries.push(entry(
        vitagene_ui_leaderboard::LEADERBOARD_COMMAND_ID,
        PaletteGroup::Action,
        tr(lang, "palette.action.open_leaderboard"),
        tr(lang, "palette.action.open_leaderboard_detail"),
        Some("Ctrl+Shift+H"),
        Some(PaletteAction::OpenLeaderboard),
        PaletteAvailability::Available,
        lang,
    ));

    entries
}

#[allow(clippy::too_many_arguments)]
fn entry(
    id: &str,
    group: PaletteGroup,
    label: String,
    detail: String,
    shortcut: Option<&'static str>,
    action: Option<PaletteAction>,
    availability: PaletteAvailability,
    _lang: Language,
) -> PaletteEntry {
    // Search includes both languages so a user can find an action regardless
    // of current language (deterministic, no locale-specific case folding).
    let mut haystack = String::new();
    haystack.push_str(id);
    haystack.push(' ');
    haystack.push_str(&label);
    haystack.push(' ');
    haystack.push_str(&detail);
    if let Some(shortcut) = shortcut {
        haystack.push(' ');
        haystack.push_str(shortcut);
    }
    for key in extra_search_keys(id) {
        haystack.push(' ');
        haystack.push_str(&tr(Language::En, key));
        haystack.push(' ');
        haystack.push_str(&tr(Language::Ru, key));
    }
    if let Some(reason) = availability.reason_key() {
        haystack.push(' ');
        haystack.push_str(&tr(Language::En, reason));
        haystack.push(' ');
        haystack.push_str(&tr(Language::Ru, reason));
    }
    if let Some(PaletteAction::TogglePanel(panel)) = action {
        haystack.push(' ');
        haystack.push_str(&tr(Language::En, panel.label_key()));
        haystack.push(' ');
        haystack.push_str(&tr(Language::Ru, panel.label_key()));
    }
    if let Some(key) = action.and_then(PaletteAction::editor_title_key) {
        haystack.push(' ');
        haystack.push_str(&tr(Language::En, key));
        haystack.push(' ');
        haystack.push_str(&tr(Language::Ru, key));
    }
    PaletteEntry {
        id: id.to_string(),
        group,
        search: haystack.to_lowercase(),
        label,
        detail,
        shortcut,
        action,
        availability,
    }
}

/// Extra catalog keys searched for a stable entry id, so actions are findable
/// in both languages regardless of the active UI locale.
fn extra_search_keys(id: &str) -> &'static [&'static str] {
    match id {
        "action.play_pause" => &["palette.action.play", "palette.action.pause"],
        "action.step" => &["palette.action.step"],
        "action.fit_world" => &["palette.action.fit_world"],
        "action.reset_zoom" => &["palette.action.reset_zoom"],
        "action.go_to_cell" => &[
            "palette.action.go_to_cell",
            "palette.action.go_to_cell_detail",
        ],
        "action.toggle_minimap" => &[
            "palette.action.toggle_minimap",
            "palette.action.toggle_minimap_detail",
        ],
        "action.toggle_follow_selection" => &[
            "palette.action.toggle_follow_selection",
            "palette.action.toggle_follow_selection_detail",
        ],
        "action.edit_environment" => &["palette.action.edit_environment"],
        "action.inject_genome" => &["palette.action.inject_genome"],
        "action.save_checkpoint" => &["palette.action.save_checkpoint"],
        "action.apply_genome" => &["palette.action.apply_genome"],
        "action.analytics" => &["palette.action.analytics"],
        "settings.debugger_vm" => &["inspector.section.vm"],
        "settings.debugger_regulation" => &["inspector.section.regulation"],
        "settings.debugger_energy" => &["inspector.section.energy"],
        "settings.open" => &["palette.action.open_settings"],
        "settings.world_wizard" => &["palette.action.new_world"],
        "settings.genome_lab" => &["palette.action.open_genome_lab"],
        "settings.genome_editor_window" => &["palette.action.open_genome_editor_window"],
        "settings.genome_new_tab" => &["palette.action.genome_new_tab"],
        "settings.genome_new_from_template" => &["palette.action.genome_new_from_template"],
        "settings.genome_open_file" => &["palette.action.genome_open_file"],
        "settings.genome_save_file" => &["palette.action.genome_save_file"],
        "settings.genome_save_file_as" => &["palette.action.genome_save_file_as"],
        "settings.genome_import_vgen" => &["palette.action.genome_import_vgen"],
        "settings.genome_export_vgen" => &["palette.action.genome_export_vgen"],
        "settings.genome_import_cell" => &["palette.action.genome_import_cell"],
        "settings.genome_close_tab" => &["palette.action.genome_close_tab"],
        "settings.checkpoints" => &["palette.action.open_checkpoints"],
        "settings.interventions" => &["palette.action.open_interventions"],
        "settings.timeline" => &["palette.action.open_timeline"],
        "settings.ai_activity" => &["palette.action.open_ai_activity"],
        "settings.nexus" => &["palette.action.open_nexus"],
        vitagene_ui_leaderboard::LEADERBOARD_COMMAND_ID => &[
            "palette.action.open_leaderboard",
            "palette.action.open_leaderboard_detail",
        ],
        "settings.help" => &["palette.action.open_help"],
        "settings.controls" => &["palette.action.controls"],
        "settings.toggle_onboarding" => &["palette.action.toggle_onboarding"],
        "settings.reset_layout" => &["palette.action.reset_layout"],
        "settings.reset_onboarding" => &["palette.action.reset_onboarding"],
        "settings.reset_session" => &["palette.action.reset_session", "settings.session_untouched"],
        "settings.inspector_narrower" => &["palette.action.inspector_narrower"],
        "settings.inspector_wider" => &["palette.action.inspector_wider"],
        "settings.timeline_shorter" => &["palette.action.timeline_shorter"],
        "settings.timeline_taller" => &["palette.action.timeline_taller"],
        "settings.toggle_reduced_motion" => &["palette.action.toggle_reduced_motion"],
        "settings.toggle_dev_mode" => &["palette.action.toggle_dev_mode"],
        "settings.language_en" => &["palette.action.language_en"],
        "settings.language_ru" => &["palette.action.language_ru"],
        _ => &[],
    }
}

pub const fn visual_mode_key(mode: CellColorMode) -> &'static str {
    match mode {
        CellColorMode::GenomeHash => "visual.mode.genome_hash",
        CellColorMode::PhenotypeNatural => "visual.mode.phenotype_natural",
        CellColorMode::EnergyRawEmax => "visual.mode.energy_raw_emax",
        CellColorMode::DamageVsMutation => "visual.mode.damage_vs_mutation",
        CellColorMode::ObservedBehavior => "visual.mode.observed_behavior",
    }
}

pub const fn visual_mode_id(mode: CellColorMode) -> &'static str {
    match mode {
        CellColorMode::GenomeHash => "genome_hash",
        CellColorMode::PhenotypeNatural => "phenotype_natural",
        CellColorMode::EnergyRawEmax => "energy_raw_emax",
        CellColorMode::DamageVsMutation => "damage_vs_mutation",
        CellColorMode::ObservedBehavior => "observed_behavior",
    }
}

/// Human-readable Game View label for a cell color mode (no protocol jargon).
pub const fn visual_mode_game_key(mode: CellColorMode) -> &'static str {
    match mode {
        CellColorMode::GenomeHash => "visual.mode.genome_hash_game",
        CellColorMode::PhenotypeNatural => "visual.mode.phenotype_natural_game",
        CellColorMode::EnergyRawEmax => "visual.mode.energy_raw_emax_game",
        CellColorMode::DamageVsMutation => "visual.mode.damage_vs_mutation_game",
        CellColorMode::ObservedBehavior => "visual.mode.observed_behavior_game",
    }
}

/// Deterministic case-insensitive multi-token filter. Every whitespace token
/// in `query` must appear in the entry's search haystack.
pub fn filter_entries<'a>(entries: &'a [PaletteEntry], query: &str) -> Vec<&'a PaletteEntry> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|token| token.to_lowercase())
        .collect();
    if tokens.is_empty() {
        return entries.iter().collect();
    }
    entries
        .iter()
        .filter(|entry| tokens.iter().all(|token| entry.search.contains(token)))
        .collect()
}

/// Palette input mode: normal command filtering or the dedicated decimal/hex
/// cell-ID prompt opened by "Go to cell…".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PaletteMode {
    #[default]
    Filter,
    GoToCell,
}

/// Palette editing state stored in the UI session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandPaletteState {
    pub query: String,
    pub selected: usize,
    pub mode: PaletteMode,
}

impl CommandPaletteState {
    pub const fn new() -> Self {
        Self {
            query: String::new(),
            selected: 0,
            mode: PaletteMode::Filter,
        }
    }

    pub fn clear(&mut self) {
        self.query.clear();
        self.selected = 0;
        self.mode = PaletteMode::Filter;
    }

    pub fn begin_go_to_cell(&mut self) {
        self.query.clear();
        self.selected = 0;
        self.mode = PaletteMode::GoToCell;
    }

    pub fn cancel_go_to_cell(&mut self) {
        self.query.clear();
        self.selected = 0;
        self.mode = PaletteMode::Filter;
    }

    pub fn set_query(&mut self, query: impl Into<String>) {
        self.query = query.into();
        self.selected = 0;
    }

    pub fn push_char(&mut self, ch: char) {
        if ch.is_control() {
            return;
        }
        self.query.push(ch);
        self.selected = 0;
    }

    pub fn backspace(&mut self) {
        self.query.pop();
        self.selected = 0;
    }

    pub fn move_selection(&mut self, delta: i32, match_count: usize) {
        if match_count == 0 {
            self.selected = 0;
            return;
        }
        let count = match_count as i64;
        let next = (self.selected as i64 + i64::from(delta)).rem_euclid(count);
        self.selected = next as usize;
    }

    pub fn clamp_selection(&mut self, match_count: usize) {
        if match_count == 0 {
            self.selected = 0;
        } else if self.selected >= match_count {
            self.selected = match_count - 1;
        }
    }
}

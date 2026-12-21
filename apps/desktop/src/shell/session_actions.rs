#[allow(unused_imports)]
use crate::*;

use crate::genome_lab_ui::LabFocusTarget;
use vitagene_ui_editor::EditorShortcut;

impl DesktopRuntime {
    // ----------------------------------------------------------------------
    // UI session: localization, overlays, palette, onboarding, wizard
    // ----------------------------------------------------------------------

    pub(crate) fn metrics(&self) -> UiMetrics {
        self.ui.metrics()
    }

    /// Writes UI-local state to the configured session file only when the
    /// canonical snapshot changed. Never called from tests without a temp path.
    pub(crate) fn sync_ui_session_file(&mut self) {
        let Some(path) = self.session_path.as_deref() else {
            return;
        };
        let (source, saved) = &mut self.last_persisted_ui;
        if self.ui.same_file_input(source) {
            return;
        }
        let snapshot = self.ui.persist_local();
        if snapshot != *saved {
            if let Err(error) = ui_session::save_session_file(path, &snapshot) {
                eprintln!(
                    "[vitagene-desktop] failed to save UI session {}: {error}",
                    path.display()
                );
                return;
            }
            *saved = snapshot;
        }
        // Transient UI changes and sub-pixel changes can serialize identically.
        // Never advance the comparison baseline after a failed write.
        source.as_mut().clone_from(&self.ui);
    }

    pub(crate) fn adjust_ui_scale(&mut self, delta: i32, cx: &mut Context<Self>) {
        let current = i32::from(self.ui.visual.ui_scale_percent);
        let next = (current + delta).clamp(
            i32::from(MIN_UI_SCALE_PERCENT),
            i32::from(MAX_UI_SCALE_PERCENT),
        ) as u16;
        self.ui.visual.set_scale_percent(next);
        self.sync_ui_session_file();
        cx.notify();
    }

    pub(crate) fn resize_inspector_by(&mut self, logical_delta: f32, cx: &mut Context<Self>) {
        self.ui.layout.resize_inspector(logical_delta);
        self.sync_ui_session_file();
        cx.notify();
    }

    pub(crate) fn resize_timeline_by(&mut self, logical_delta: f32, cx: &mut Context<Self>) {
        self.ui.layout.resize_timeline(logical_delta);
        self.sync_ui_session_file();
        cx.notify();
    }

    pub(crate) fn reset_ui_session(&mut self, cx: &mut Context<Self>) {
        self.ui = UiSession::default();
        self.color_mode = self.ui.visual.color_mode;
        self.shared.borrow_mut().color_mode = self.color_mode;
        self.drag = None;
        self.panel_drag = None;
        self.viewport_controls_open = false;
        self.viewport_controls_dismissed_pointer = false;
        self.sync_leaderboard_language(cx);
        self.sync_ui_session_file();
        cx.notify();
    }

    pub(crate) fn set_language(&mut self, language: Language, cx: &mut Context<Self>) {
        self.ui.set_language(language);
        self.sync_leaderboard_language(cx);
        self.sync_ui_session_file();
        cx.notify();
    }

    pub(crate) fn open_world_wizard(&mut self, cx: &mut Context<Self>) {
        self.open_world_wizard_with_catalog(cx);
    }

    pub(crate) fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.viewport_controls_open = false;
        self.ui.open_overlay(Overlay::Settings);
        cx.notify();
    }

    pub(crate) fn set_viewport_controls_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.viewport_controls_open != open {
            self.viewport_controls_open = open;
            cx.notify();
        }
    }

    pub(crate) fn open_help_from_controls(&mut self, cx: &mut Context<Self>) {
        self.viewport_controls_open = false;
        self.open_help(cx);
    }

    pub(crate) fn dismiss_viewport_controls_from_pointer(&mut self, cx: &mut Context<Self>) {
        self.viewport_controls_dismissed_pointer = true;
        self.set_viewport_controls_open(false, cx);
    }

    pub(crate) fn toggle_command_palette(&mut self, cx: &mut Context<Self>) {
        self.ui.toggle_overlay(Overlay::CommandPalette);
        self.palette_scroll.scroll_to_item(0);
        cx.notify();
    }

    pub(crate) fn close_overlay(&mut self, cx: &mut Context<Self>) {
        self.ui.close_overlay();
        cx.notify();
    }

    pub(crate) fn palette_context(&self) -> PaletteContext {
        let status = self.bridge.status();
        let facts = self.host_capability_facts();
        PaletteContext::new(
            status.state,
            status.can_play(),
            status.can_pause(),
            status.can_step(),
            status.pending_any(),
        )
        .with_policy(
            self.active_mode(),
            facts,
            status.checkpoint_support.is_available(),
        )
    }

    pub(crate) fn palette_entries(&self) -> Vec<PaletteEntry> {
        build_palette_entries(self.palette_context(), &self.ui.layout, self.ui.language)
    }

    pub(crate) fn filtered_palette_entries(&self) -> Vec<PaletteEntry> {
        let entries = self.palette_entries();
        filter_entries(&entries, &self.ui.palette.query)
            .into_iter()
            .cloned()
            .collect()
    }

    /// Routes palette actions: simulation-affecting commands go through
    /// `SimBridge`; everything else is UI-session-only. Unavailable entries
    /// are never executed.
    pub(crate) fn invoke_palette_action(&mut self, action: PaletteAction, cx: &mut Context<Self>) {
        match action {
            PaletteAction::TogglePlay => {
                self.ui.close_overlay();
                self.toggle_play_inner(cx);
            }
            PaletteAction::StepOne => {
                self.ui.close_overlay();
                self.step_ticks(1, cx);
            }
            PaletteAction::FitWorld => {
                self.ui.close_overlay();
                self.fit_world_to_bounds(cx);
            }
            PaletteAction::ResetZoom => {
                self.ui.close_overlay();
                self.reset_zoom(cx);
            }
            PaletteAction::GoToCellPrompt => {
                self.open_go_to_cell_prompt(cx);
            }
            PaletteAction::ToggleMinimap => {
                self.ui.close_overlay();
                self.toggle_minimap(cx);
            }
            PaletteAction::ToggleFollowSelection => {
                self.ui.close_overlay();
                self.toggle_follow_selection(cx);
            }
            PaletteAction::OpenSettings => {
                self.ui.open_overlay(Overlay::Settings);
                cx.notify();
            }
            PaletteAction::OpenWorldWizard => {
                self.open_world_wizard(cx);
            }
            PaletteAction::OpenGenomeLab => {
                self.open_genome_lab(cx);
            }
            PaletteAction::OpenGenomeEditorWindow => {
                self.open_detached_genome_editor(cx);
            }
            PaletteAction::GenomeNewTab => {
                self.ui.close_overlay();
                self.genome_lab_ensure_surface(cx);
                self.genome_lab_new_empty_tab(cx);
            }
            PaletteAction::GenomeNewFromTemplate => {
                self.ui.close_overlay();
                self.genome_lab_ensure_surface(cx);
                self.lab_popup = crate::genome_lab_ui::LabPopup::Templates(0);
                cx.notify();
            }
            PaletteAction::GenomeOpenFile => {
                self.ui.close_overlay();
                self.genome_lab_ensure_surface(cx);
                self.genome_lab_open_prompt(cx);
            }
            PaletteAction::GenomeSaveFile => {
                self.ui.close_overlay();
                self.genome_lab_ensure_surface(cx);
                self.genome_lab_file_save_action(cx);
            }
            PaletteAction::GenomeSaveFileAs => {
                self.ui.close_overlay();
                self.genome_lab_ensure_surface(cx);
                self.genome_lab_save_as_action(cx);
            }
            PaletteAction::GenomeImportVgen => {
                self.ui.close_overlay();
                self.genome_lab_ensure_surface(cx);
                self.genome_lab_import_vgen_prompt(cx);
            }
            PaletteAction::GenomeExportVgen => {
                self.ui.close_overlay();
                self.genome_lab_ensure_surface(cx);
                self.genome_lab_export_prompt(cx);
            }
            PaletteAction::GenomeImportSelectedCell => {
                self.ui.close_overlay();
                self.genome_lab_ensure_surface(cx);
                self.genome_lab_import_selected_cell_action(cx);
            }
            PaletteAction::GenomeCloseTab => {
                self.ui.close_overlay();
                self.genome_lab_ensure_surface(cx);
                self.genome_lab_request_close_active_tab(cx);
            }
            PaletteAction::GenomeExplorerTab => {
                self.ui.close_overlay();
                self.genome_lab_ensure_surface(cx);
                self.sync_lab_editor(cx);
                self.catalogue_genome_lab_tab(GenomeLabTab::Explorer, cx);
            }
            PaletteAction::OpenCheckpoints => {
                self.open_checkpoints(cx);
            }
            PaletteAction::OpenInterventions => {
                self.open_interventions(cx);
            }
            PaletteAction::OpenTimeline => {
                self.open_timeline(cx);
            }
            PaletteAction::OpenWorldBrowser => {
                self.open_world_browser(cx);
            }
            PaletteAction::OpenAiActivity => {
                self.open_ai_activity(cx);
            }
            PaletteAction::OpenNexus => self.open_nexus(cx),
            PaletteAction::OpenLeaderboard => {
                self.open_leaderboard(cx);
            }
            PaletteAction::OpenHelp => {
                self.open_help(cx);
            }
            PaletteAction::OpenEditEnvironment => {
                self.open_interventions(cx);
            }
            PaletteAction::OpenInjectGenome | PaletteAction::OpenApplyGenome => {
                self.open_genome_lab(cx);
            }
            PaletteAction::OpenSaveCheckpoint => {
                self.open_checkpoints(cx);
            }
            PaletteAction::OpenAnalytics => {
                self.open_timeline(cx);
            }
            PaletteAction::FocusInspectorSection(section) => {
                self.ui.focus.set(FocusRegion::Inspector);
                self.ui.set_inspector_section_collapsed(section, false);
                self.ui.inspector_section_focus = section;
                self.ui.close_overlay();
                self.poll_requested = true;
                cx.notify();
            }
            PaletteAction::ToggleOnboarding => {
                self.ui.onboarding.toggle();
                self.ui.close_overlay();
                self.sync_ui_session_file();
                cx.notify();
            }
            PaletteAction::TogglePanel(panel) => {
                self.ui.toggle_panel(panel);
                self.ui.close_overlay();
                cx.notify();
            }
            PaletteAction::SetColorMode(mode) => {
                self.ui.close_overlay();
                self.set_color_mode(mode, cx);
            }
            PaletteAction::SetLanguage(language) => {
                self.ui.close_overlay();
                self.set_language(language, cx);
            }
            PaletteAction::ResetLayout => {
                self.ui.reset_layout();
                self.ui.close_overlay();
                self.sync_ui_session_file();
                cx.notify();
            }
            PaletteAction::ResetOnboarding => {
                self.ui.reset_onboarding();
                self.ui.close_overlay();
                self.sync_ui_session_file();
                cx.notify();
            }
            PaletteAction::ResetSession => {
                self.reset_ui_session(cx);
            }
            PaletteAction::InspectorNarrower => {
                self.ui.close_overlay();
                let step = self.metrics().resize_step_logical();
                self.resize_inspector_by(-step, cx);
            }
            PaletteAction::InspectorWider => {
                self.ui.close_overlay();
                let step = self.metrics().resize_step_logical();
                self.resize_inspector_by(step, cx);
            }
            PaletteAction::TimelineShorter => {
                self.ui.close_overlay();
                let step = self.metrics().resize_step_logical();
                self.resize_timeline_by(-step, cx);
            }
            PaletteAction::TimelineTaller => {
                self.ui.close_overlay();
                let step = self.metrics().resize_step_logical();
                self.resize_timeline_by(step, cx);
            }
            PaletteAction::ToggleReducedMotion => {
                self.ui.toggle_reduced_motion();
                self.ui.close_overlay();
                self.sync_ui_session_file();
                cx.notify();
            }
            PaletteAction::ToggleDevMode => {
                self.ui.toggle_dev_mode();
                self.ui.close_overlay();
                self.sync_ui_session_file();
                cx.notify();
            }
            PaletteAction::EditorFind
            | PaletteAction::EditorReplace
            | PaletteAction::EditorFindNext
            | PaletteAction::EditorFindPrevious
            | PaletteAction::EditorReplaceAll
            | PaletteAction::EditorGoToLine
            | PaletteAction::EditorOutline
            | PaletteAction::EditorToggleFold
            | PaletteAction::EditorFoldAll
            | PaletteAction::EditorUnfoldAll
            | PaletteAction::EditorDuplicateLine
            | PaletteAction::EditorDuplicateSelection
            | PaletteAction::EditorMoveLineUp
            | PaletteAction::EditorMoveLineDown
            | PaletteAction::EditorDeleteLine
            | PaletteAction::EditorToggleLineComment
            | PaletteAction::EditorMatchBracket
            | PaletteAction::EditorFormatDocument
            | PaletteAction::EditorCompletion
            | PaletteAction::EditorGoToDefinition
            | PaletteAction::EditorFindReferences => {
                let shortcut = match action {
                    PaletteAction::EditorFind => EditorShortcut::Find,
                    PaletteAction::EditorReplace => EditorShortcut::Replace,
                    PaletteAction::EditorFindNext => EditorShortcut::FindNext,
                    PaletteAction::EditorFindPrevious => EditorShortcut::FindPrevious,
                    PaletteAction::EditorReplaceAll => EditorShortcut::ReplaceAll,
                    PaletteAction::EditorGoToLine => EditorShortcut::GoToLine,
                    PaletteAction::EditorOutline => EditorShortcut::Outline,
                    PaletteAction::EditorToggleFold => EditorShortcut::ToggleFold,
                    PaletteAction::EditorFoldAll => EditorShortcut::FoldAll,
                    PaletteAction::EditorUnfoldAll => EditorShortcut::UnfoldAll,
                    PaletteAction::EditorDuplicateLine => EditorShortcut::DuplicateLine,
                    PaletteAction::EditorDuplicateSelection => EditorShortcut::DuplicateSelection,
                    PaletteAction::EditorMoveLineUp => EditorShortcut::MoveLineUp,
                    PaletteAction::EditorMoveLineDown => EditorShortcut::MoveLineDown,
                    PaletteAction::EditorDeleteLine => EditorShortcut::DeleteLine,
                    PaletteAction::EditorToggleLineComment => EditorShortcut::ToggleLineComment,
                    PaletteAction::EditorMatchBracket => EditorShortcut::MatchBracket,
                    PaletteAction::EditorFormatDocument => EditorShortcut::FormatDocument,
                    PaletteAction::EditorCompletion => EditorShortcut::Completion,
                    PaletteAction::EditorGoToDefinition => EditorShortcut::GoToDefinition,
                    PaletteAction::EditorFindReferences => EditorShortcut::FindReferences,
                    _ => EditorShortcut::FormatDocument,
                };
                self.ui.close_overlay();
                self.genome_lab_ensure_surface(cx);
                self.sync_lab_editor(cx);
                if matches!(
                    shortcut,
                    EditorShortcut::Completion
                        | EditorShortcut::GoToDefinition
                        | EditorShortcut::FindReferences
                ) {
                    self.lab_editor.pending_focus = Some(LabFocusTarget::Editor);
                }
                self.handle_lab_editor_shortcut(shortcut, cx);
                cx.notify();
            }
        }
        self.sync_ui_session_file();
    }

    pub(crate) fn invoke_palette_selected(&mut self, cx: &mut Context<Self>) {
        let entries = self.filtered_palette_entries();
        if entries.is_empty() {
            return;
        }
        let selected = self
            .ui
            .palette
            .selected
            .min(entries.len().saturating_sub(1));
        if entries[selected].is_executable()
            && let Some(action) = entries[selected].action
        {
            self.invoke_palette_action(action, cx);
        }
        cx.notify();
    }

    pub(crate) fn cycle_focus_region(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.ui.cycle_focus(forward);
        if self.ui.focus.focused() == FocusRegion::Inspector {
            let visible = self.visible_inspector_sections();
            if !visible.contains(&self.ui.inspector_section_focus)
                && let Some(first) = visible.first()
            {
                self.ui.inspector_section_focus = *first;
            }
        }
        cx.notify();
    }

    pub(crate) fn reset_onboarding(&mut self, cx: &mut Context<Self>) {
        self.ui.reset_onboarding();
        self.ui.help.clear();
        self.sync_ui_session_file();
        cx.notify();
    }

    pub(crate) fn reset_layout(&mut self, cx: &mut Context<Self>) {
        self.ui.reset_layout();
        self.sync_ui_session_file();
        cx.notify();
    }

    pub(crate) fn toggle_reduced_motion(&mut self, cx: &mut Context<Self>) {
        self.ui.toggle_reduced_motion();
        self.sync_ui_session_file();
        cx.notify();
    }

    pub(crate) fn toggle_dev_mode(&mut self, cx: &mut Context<Self>) {
        self.ui.toggle_dev_mode();
        self.sync_ui_session_file();
        cx.notify();
    }
}

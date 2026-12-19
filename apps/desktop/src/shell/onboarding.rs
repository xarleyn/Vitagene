#[allow(unused_imports)]
use crate::*;

impl DesktopRuntime {
    /// Records one real UI event for onboarding and persists UI-local progress
    /// when completion changed. Never touches the bridge or world state.
    pub(crate) fn record_onboarding_event(&mut self, event: OnboardingEvent) -> bool {
        let changed = self.ui.onboarding.record_event(event);
        if changed {
            self.sync_ui_session_file();
        }
        changed
    }

    /// Honest Blocked/Unavailable reason for a step in the current UI context.
    pub(crate) fn onboarding_step_block(&self, step: OnboardingStep) -> Option<OnboardingBlock> {
        let status = self.bridge.status();
        let has_frame = self.frames.current_frame.is_some();
        let has_selection = self.selected_cell_id().is_some();
        match step {
            OnboardingStep::LaunchObserve => None,
            OnboardingStep::ControlExperiment | OnboardingStep::TraceDebug => {
                if !has_frame {
                    Some(OnboardingBlock::NoFrame)
                } else if !has_selection {
                    Some(OnboardingBlock::SelectCell)
                } else {
                    None
                }
            }
            OnboardingStep::CheckpointBranch => {
                if !has_frame {
                    Some(OnboardingBlock::NoFrame)
                } else if status.checkpoint_support.unavailable_reason().is_some() {
                    Some(OnboardingBlock::CheckpointUnavailable)
                } else {
                    None
                }
            }
            OnboardingStep::GenomeLab => None,
            OnboardingStep::EnvironmentExperiment => {
                if !has_frame {
                    Some(OnboardingBlock::NoFrame)
                } else if !self.host_capability_facts().supports_v2_host() {
                    Some(OnboardingBlock::V2Unavailable)
                } else {
                    None
                }
            }
        }
    }

    /// Localized Blocked/Unavailable reason text, including an honest
    /// host-provided detail when persistence is unavailable.
    pub(crate) fn onboarding_block_text(&self, step: OnboardingStep) -> Option<String> {
        let block = self.onboarding_step_block(step)?;
        let lang = self.ui.language;
        let base = tr(lang, block.reason_key());
        if block == OnboardingBlock::CheckpointUnavailable
            && let Some(reason) = self.bridge.status().checkpoint_support.unavailable_reason()
        {
            return Some(format!("{} · {}", base, i18n::sanitize_display(reason)));
        }
        Some(base)
    }

    /// "Show me" navigation: opens/focuses the relevant panel or overlay using
    /// UI state only (no bridge command, no world/state_hash mutation).
    pub(crate) fn show_onboarding_step(&mut self, step: OnboardingStep, cx: &mut Context<Self>) {
        match step {
            OnboardingStep::LaunchObserve => {
                self.ui.close_overlay();
                if self.ui.layout.is_collapsed(PanelId::Timeline) {
                    self.ui.layout.set_collapsed(PanelId::Timeline, false);
                }
                self.ui.focus.set(FocusRegion::Viewport);
            }
            OnboardingStep::ControlExperiment => {
                self.ui.close_overlay();
                if self.ui.layout.is_collapsed(PanelId::Inspector) {
                    self.ui.layout.set_collapsed(PanelId::Inspector, false);
                }
                self.ui.focus.set(FocusRegion::Inspector);
                self.ui
                    .set_inspector_section_collapsed(InspectorSection::GetCell, false);
                self.ui
                    .set_inspector_section_collapsed(InspectorSection::GenomeViewer, false);
                self.ui.inspector_section_focus = InspectorSection::GetCell;
                self.poll_requested = true;
            }
            OnboardingStep::TraceDebug => {
                self.ui.close_overlay();
                if self.ui.layout.is_collapsed(PanelId::Inspector) {
                    self.ui.layout.set_collapsed(PanelId::Inspector, false);
                }
                self.ui.focus.set(FocusRegion::Inspector);
                self.ui
                    .set_inspector_section_collapsed(InspectorSection::LiveDebugger, false);
                self.ui.inspector_section_focus = InspectorSection::LiveDebugger;
                self.poll_requested = true;
            }
            OnboardingStep::CheckpointBranch => {
                if self.ui.overlay != Overlay::Checkpoints {
                    self.open_checkpoints(cx);
                } else {
                    self.ui.focus.set(FocusRegion::Overlay);
                }
            }
            OnboardingStep::GenomeLab => {
                if self.ui.overlay != Overlay::GenomeLab {
                    self.open_genome_lab(cx);
                } else {
                    self.ui.focus.set(FocusRegion::Overlay);
                }
            }
            OnboardingStep::EnvironmentExperiment => {
                if self.ui.overlay != Overlay::Interventions {
                    self.open_interventions(cx);
                } else {
                    self.ui.focus.set(FocusRegion::Overlay);
                }
            }
        }
        self.sync_ui_session_file();
        cx.notify();
    }
}

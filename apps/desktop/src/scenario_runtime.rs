//! Runtime integration for shared scenario launch and capability policy.

#[allow(unused_imports)]
use crate::*;

use vitagene_protocol::sim::SimQueryV1;

use crate::game_modes::{HostCapabilityFacts, SessionIntent, WizardNotice};
use crate::scenario_catalog::ScenarioCatalog;
use crate::scenario_launch::{
    PendingWorldLaunch, PreparedScenarioLaunch, WorldLaunchMeta, start_background_launch,
};
use crate::sim_bridge::{BridgeConfig, CheckpointSupport};

impl DesktopRuntime {
    pub(crate) fn active_mode(&self) -> GameMode {
        self.ui
            .session_intent
            .as_ref()
            .map(|intent| intent.mode)
            .unwrap_or(self.ui.wizard.mode)
    }

    pub(crate) fn host_capability_facts(&self) -> HostCapabilityFacts {
        let status = self.bridge.status();
        HostCapabilityFacts {
            capabilities: self.host_capabilities,
            v2_host: !Self::is_synthetic_source(&status),
            checkpoints: status.checkpoint_support.is_available(),
            scenario_launch: self.scenario_catalog.has_any_available(),
        }
    }

    pub(crate) fn request_capabilities(&mut self) {
        self.host_capabilities = None;
        self.capabilities_request = None;
        self.capabilities_error = None;
        match self.bridge.query(SimQueryV1::GetCapabilities) {
            Ok(request_id) => {
                self.capabilities_request = Some(request_id);
                self.poll_requested = true;
            }
            Err(error) => {
                self.capabilities_error = Some(format!(
                    "GetCapabilities unavailable: {} ({})",
                    error.code.name(),
                    error.detail
                ));
            }
        }
    }

    /// Handles the correlated `GetCapabilities` reply. Returns true when the
    /// reply belonged to the capability request.
    pub(crate) fn handle_capabilities_reply(&mut self, reply: &QueryReply) -> bool {
        let Some(request_id) = self.capabilities_request else {
            return false;
        };
        if request_id != reply.request_id {
            return false;
        }
        self.capabilities_request = None;
        match &reply.result {
            Ok(SimReplyResultV1::Capabilities(capabilities)) => match capabilities.validate() {
                Ok(()) => {
                    self.host_capabilities = Some(*capabilities);
                    self.capabilities_error = None;
                }
                Err(error) => {
                    self.host_capabilities = None;
                    self.capabilities_error = Some(format!("invalid capabilities: {error}"));
                }
            },
            Ok(_) => {
                self.host_capabilities = None;
                self.capabilities_error = Some("GetCapabilities returned unexpected reply".into());
            }
            Err(error) => {
                self.host_capabilities = None;
                self.capabilities_error = Some(format!(
                    "GetCapabilities failed: {} ({})",
                    error.code.name(),
                    error.detail
                ));
            }
        }
        self.poll_requested = true;
        true
    }

    pub(crate) fn reload_scenario_catalog(&mut self) {
        self.scenario_catalog = ScenarioCatalog::load_from_env();
    }

    #[cfg(test)]
    pub(crate) fn set_scenario_catalog_for_test(&mut self, catalog: ScenarioCatalog) {
        self.scenario_catalog = catalog;
    }

    pub(crate) fn select_wizard_scenario(&mut self, scenario: ScenarioId, cx: &mut Context<Self>) {
        self.world_launch_error = None;
        let Some(entry) = self.scenario_catalog.entry(scenario).cloned() else {
            self.ui.wizard.notice = Some(WizardNotice::ScenarioUnavailable);
            cx.notify();
            return;
        };
        if !entry.is_available() {
            self.ui.wizard.notice = Some(WizardNotice::ScenarioUnavailable);
            self.world_launch_error = entry.unavailable_detail;
            cx.notify();
            return;
        }
        if let Some(draft) = entry.draft {
            self.ui.wizard.select_scenario_with_draft(scenario, draft);
        }
        cx.notify();
    }

    pub(crate) fn open_world_wizard_with_catalog(&mut self, cx: &mut Context<Self>) {
        self.workshop.visible = false;
        self.reload_scenario_catalog();
        self.world_launch_error = None;
        self.ui.open_overlay(Overlay::WorldWizard);
        cx.notify();
    }

    fn next_world_epoch(&self) -> u64 {
        let current = self
            .bridge
            .status()
            .world_epoch
            .or_else(|| {
                self.frames
                    .current_frame
                    .as_ref()
                    .map(|frame| frame.world_epoch)
            })
            .unwrap_or(0);
        current.saturating_add(1)
    }

    fn launch_repository_dir(&self) -> Option<PathBuf> {
        match &self.bridge.status().checkpoint_support {
            CheckpointSupport::Available { directory } => Some(PathBuf::from(directory)),
            CheckpointSupport::Unavailable(_) => None,
        }
    }

    fn record_launch_failure(&mut self, detail: String, reason_key: &'static str) {
        self.ui.wizard.confirmation_pending = false;
        self.ui.wizard.notice = Some(match reason_key {
            "wizard.invalid" => WizardNotice::InvalidConfig,
            _ => WizardNotice::LaunchFailed,
        });
        self.world_launch_error = Some(detail);
        self.poll_requested = true;
    }

    /// Runs the pure validation gate and starts a background host launch. The
    /// existing bridge/session is untouched until the new host is ready.
    pub(crate) fn launch_wizard_world(&mut self, cx: &mut Context<Self>) {
        if self.pending_world_launch.is_some() {
            self.ui.wizard.notice = Some(WizardNotice::Launching);
            cx.notify();
            return;
        }
        self.world_launch_error = None;
        if let Err(block) = self.ui.wizard.request_confirmation() {
            self.record_launch_failure(block.message(self.ui.language), block.reason_key);
            cx.notify();
            return;
        }
        let mode = self.ui.wizard.mode;
        let scenario_id = self.ui.wizard.scenario;
        let draft = self.ui.wizard.draft.clone();
        let entry = match self.scenario_catalog.entry(scenario_id).cloned() {
            Some(entry) => entry,
            None => {
                self.record_launch_failure(
                    format!(
                        "scenario `{}` is not in the desktop catalog",
                        scenario_id.id()
                    ),
                    "wizard.scenario_unavailable",
                );
                cx.notify();
                return;
            }
        };
        let prepared = match PreparedScenarioLaunch::from_catalog_entry(
            self.scenario_catalog.resolver(),
            &entry,
            &draft,
            mode,
        ) {
            Ok(prepared) => prepared,
            Err(detail) => {
                self.record_launch_failure(detail, "wizard.launch_failed");
                cx.notify();
                return;
            }
        };
        self.start_studio_world(prepared, cx);
    }

    pub(crate) fn start_studio_world(
        &mut self,
        prepared: PreparedScenarioLaunch,
        cx: &mut Context<Self>,
    ) {
        if self.pending_world_launch.is_some() {
            return;
        }
        self.world_launch_error = None;
        let world_epoch = self.next_world_epoch();
        let repository_dir = self.launch_repository_dir();
        match start_background_launch(
            prepared,
            world_epoch,
            repository_dir,
            BridgeConfig::default(),
        ) {
            Ok(pending) => {
                self.pending_world_launch = Some(pending);
                self.ui.wizard.notice = Some(WizardNotice::Launching);
                self.poll_requested = true;
            }
            Err(detail) => {
                self.record_launch_failure(detail, "wizard.launch_failed");
            }
        }
        cx.notify();
    }

    /// Polls the background launch thread from the animation frame loop.
    /// Returns true when the launch finished (successfully or with an error).
    pub(crate) fn poll_world_launch(&mut self) -> bool {
        let Some(result) = self
            .pending_world_launch
            .as_ref()
            .and_then(PendingWorldLaunch::try_take)
        else {
            return false;
        };
        let Some(pending) = self.pending_world_launch.take() else {
            return false;
        };
        match result {
            Ok(bridge) => {
                self.apply_launched_world(bridge, pending.meta);
                true
            }
            Err(detail) => {
                self.record_launch_failure(detail, "wizard.launch_failed");
                true
            }
        }
    }

    fn apply_launched_world(&mut self, bridge: SimBridge, meta: WorldLaunchMeta) {
        self.workshop.visible = false;
        let checkpoint_support = bridge.status().checkpoint_support;
        // Replace the bridge only after the new host + worker exist.
        self.bridge = bridge;
        self.frames = FramePipeline::new();
        self.summary_history.clear();
        self.reset_cell_query_state();
        self.reset_genome_view();
        self.live_debugger = LiveDebuggerState::default();
        self.debugger_v2 = DebuggerV2State::default();
        self.field_layers = FieldLayerState::default();
        self.phenotype_ui = PhenotypeUiState::default();
        self.timeline = TimelineState::new();
        self.world_browser = WorldBrowserState::new();
        self.interventions = InterventionsState::new();
        self.ai_activity = AiActivityState::new();
        self.checkpoints = CheckpointsState::new(checkpoint_support);
        self.world_saving = Default::default();
        self.pending_fit = None;
        self.navigation.minimap_density = None;
        self.navigation.minimap_dragging = false;
        self.gap_banner = None;
        self.gap_banner_at = None;
        self.capabilities_error = None;
        self.host_capabilities = None;
        self.capabilities_request = None;
        self.ui.inspector_sections.set_cell_context(false);
        {
            let mut shared = self.shared.borrow_mut();
            shared.selection = None;
            shared.hover = None;
            shared.selected_genome_slot = None;
            shared.frame = None;
            shared.reset_overview();
            shared.has_minimap_bounds = false;
            shared.vfx.reset();
        }
        let intent = SessionIntent {
            mode: meta.mode,
            scenario: meta.scenario_id,
            draft: meta.draft.clone(),
            ui_local_only: true,
        };
        self.ui.session_intent = Some(intent.clone());
        self.ui.wizard.saved_intent = Some(intent);
        self.ui.wizard.notice = Some(WizardNotice::Launched);
        self.ui.wizard.confirmation_pending = false;
        self.ui.close_overlay();
        self.ui.focus.set(FocusRegion::Viewport);
        self.world_launch_error = None;
        self.last_animation_at = None;
        self.request_capabilities();
        self.poll_requested = true;
        self.sync_ui_session_file();
    }

    pub(crate) fn launch_error_text(&self, lang: Language) -> Option<String> {
        let detail = self.world_launch_error.as_ref()?;
        Some(format!("{}: {detail}", tr(lang, "wizard.launch_failed")))
    }

    pub(crate) fn has_pending_world_launch(&self) -> bool {
        self.pending_world_launch.is_some()
    }
}

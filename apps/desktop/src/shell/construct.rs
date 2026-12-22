#[allow(unused_imports)]
use crate::*;

impl DesktopRuntime {
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        copy: Option<vitagene_scheduler::SimHost>,
    ) -> Self {
        let is_copy = copy.is_some();
        let bridge = if let Some(host) = copy {
            SimBridge::spawn(
                Box::new(sim_bridge::SchedulerBackend::from_host(host)),
                Default::default(),
            )
        } else {
            SimBridge::spawn_living_scenario().unwrap_or_else(|error| {
                eprintln!(
                    "[vitagene-desktop] failed to start scheduler host: {} ({}) — using explicit synthetic demo fallback",
                    error.code.name(),
                    error.detail
                );
                SimBridge::spawn_demo(1)
            })
        };
        // The host starts paused. Leave tick zero visible on explicit request.
        let startup = crate::scenario_launch::StartupOptions::current();
        if !is_copy && !startup.start_paused {
            let _ = bridge.play();
        }
        let session_path = ui_session::default_session_path();
        let (ui, loaded) = match session_path.as_deref() {
            Some(path) => match ui_session::load_session_file(path) {
                Ok(session) => (session, true),
                Err(error) if error.is_not_found() => (UiSession::default(), false),
                Err(error) => {
                    eprintln!(
                        "[vitagene-desktop] ignoring UI session {}: {error}",
                        path.display()
                    );
                    (UiSession::default(), false)
                }
            },
            None => (UiSession::default(), false),
        };
        let mut view = Self::from_bridge_with_session(window, cx, bridge, ui, session_path);
        if !is_copy {
            Self::start_background_autosave(cx);
        }
        if !loaded
            && matches!(
                startup.preset,
                Some(
                    crate::game_modes::ScenarioId::GuardedLagoon
                        | crate::game_modes::ScenarioId::FilterBay
                )
            )
        {
            view.set_color_mode(CellColorMode::ObservedBehavior, cx);
        } else if !loaded {
            view.set_color_mode(CellColorMode::PhenotypeNatural, cx);
        }
        if !loaded
            && matches!(
                startup.preset,
                Some(
                    crate::game_modes::ScenarioId::FilterBay
                        | crate::game_modes::ScenarioId::FilterGarden
                        | crate::game_modes::ScenarioId::SunlitRefuge
                )
            )
        {
            // A fresh preset can choose its own layer without recording a user action.
            view.field_layers.clear();
            view.field_layers.toggle(field_layers::TOXIN_LAYER_ID);
        }
        view.sync_ui_session_file();
        view
    }

    pub(crate) fn from_bridge_with_session(
        window: &mut Window,
        cx: &mut Context<Self>,
        bridge: SimBridge,
        ui: UiSession,
        session_path: Option<PathBuf>,
    ) -> Self {
        let atlas_spec = GlowAtlasSpec::default();
        let atlas_png = glow_atlas_png(&atlas_spec, &GLOW_PALETTE);
        let atlas_image = Arc::new(Image::from_bytes(ImageFormat::Png, atlas_png));

        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let color_mode = ui.visual.color_mode;
        let last_persisted_ui = (Box::new(ui.clone()), ui.persist_local());
        let last_effective = ui.effective_layout(1680.0, 1000.0);
        let mut checkpoints = CheckpointsState::new(bridge.status().checkpoint_support);
        checkpoints.save_draft.reason = ui.checkpoint_reason;
        checkpoints.save_draft.pin = ui.checkpoint_pin;
        let shared = Rc::new(RefCell::new(SharedViewport::new()));
        shared.borrow_mut().color_mode = color_mode;
        let ui_detached = ui.genome_editor_detached;
        let language = ui.language;
        let untitled_label = tr(ui.language, "lab.doc.untitled");
        let genome_lab = GenomeLabWorkspace::new_with_active_id(
            &untitled_label,
            ui.genome_editor_active_document,
        );
        let weak_closed = cx.weak_entity();
        let window_closed_subscription = Some(cx.on_window_closed(move |app, window_id| {
            // Window-close notifications may fire during a nested
            // `AnyWindowHandle::update` while the runtime entity is already
            // leased; defer the runtime callback until the outer update ends.
            let weak = weak_closed.clone();
            app.defer(move |app| {
                if let Some(entity) = weak.upgrade() {
                    entity.update(app, |runtime, cx| {
                        runtime.on_window_closed_callback(window_id, cx);
                    });
                }
            });
        }));
        let app_quit_subscription = Some(cx.on_app_quit(|runtime, _cx| {
            runtime.sync_ui_session_file();
            async {}
        }));
        let lab_editor = crate::genome_lab_ui::LabEditorState::new(cx, language);
        let leaderboard = leaderboard_ui::LeaderboardDesktopState::new(cx, language);

        let mut view = Self {
            bridge,
            focus_handle,
            shared,
            atlas_image,
            frames: FramePipeline::new(),
            summary_history: VecDeque::new(),
            drag: None,
            space_down: false,
            space_toggle_armed: false,
            space_dragging: false,
            last_animation_at: None,
            pending_main_frame: None,
            pending_editor_frame: None,
            poll_requested: true,
            stats: PerfStats::default(),
            gap_banner: None,
            gap_banner_at: None,
            gap_banner_label: "viewport.gap_game",
            cell_details: None,
            pending_cell_query: None,
            pending_cell_query_retry: None,
            cell_query_attempt: 0,
            last_cell_query_snapshot: None,
            last_cell_query_error: None,
            pending_fit: None,
            genome_view: GenomeViewerState::default(),
            live_debugger: LiveDebuggerState::default(),
            debugger_v2: DebuggerV2State::default(),
            live_reads: Default::default(),
            field_layers: FieldLayerState::default(),
            genome_lab,
            library: Default::default(),
            lab_file_io: Rc::new(StdFileIo),
            lab_notice: None,
            lab_guard: None,
            lab_popup: Default::default(),
            lab_tab_scroll: gpui::ScrollHandle::new(),
            lab_pending_cell_import: None,
            lab_pending_close_after_save: None,
            lab_editor,
            color_mode,
            phenotype_ui: PhenotypeUiState::default(),
            ui,
            session_path,
            last_persisted_ui,
            last_effective,
            palette_scroll: gpui::ScrollHandle::new(),
            panel_drag: None,
            checkpoints,
            world_saving: Default::default(),
            timeline: TimelineState::new(),
            world_browser: WorldBrowserState::new(),
            leaderboard,
            lineage: lineage_explorer::LineageScreenState::default(),
            lineage_pan_drag: None,
            lineage_map_viewport: Rc::new(RefCell::new((820.0, 430.0))),
            lineage_slider_bounds: Rc::new(RefCell::new(None)),
            lineage_chart_bounds: Rc::new(RefCell::new(None)),
            lineage_slider_drag: false,
            lineage_career_expanded: std::collections::BTreeMap::new(),
            lineage_journal_scroll: gpui::ScrollHandle::new(),
            lineage_scrolls: Default::default(),
            interventions: InterventionsState::new(),
            ai_activity: AiActivityState::new(),
            nexus: Default::default(),
            genome_lab_apply_pending: None,
            scenario_catalog: scenario_catalog::ScenarioCatalog::load_from_env(),
            workshop: Default::default(),
            host_capabilities: None,
            capabilities_request: None,
            capabilities_error: None,
            pending_world_launch: None,
            world_launch_error: None,
            navigation: NavigationState::default(),
            viewport_controls_open: false,
            viewport_controls_dismissed_pointer: false,
            viewport_controls_guide_focus: None,
            rail_tooltip_hovered: None,
            restore_detached_on_first_render: ui_detached,
            detached: DetachedPanels::default(),
            main_window: None,
            main_window_open: false,
            main_window_opening: false,
            main_window_visible: false,
            pending_close_prompt: None,
            close_allow: false,
            lab_focus: None,
            genome_lab_scroll_offset: 0.0,
            genome_lab_selection: None,
            genome_editor_error: None,
            window_closed_subscription,
            app_quit_subscription,
            pending_reattach_after_main_open: None,
            main_visibility_subscription: None,
            a11y_focus: Rc::new(RefCell::new(a11y_ui::A11yFocusRegistry::default())),
            overlay_return_focus: None,
            last_rendered_overlay: Overlay::None,
        };
        view.bind_main_window(window, cx);
        view.sync_lab_editor(cx);
        view.request_capabilities();
        view
    }
}

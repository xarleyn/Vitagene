#[allow(unused_imports)]
use crate::*;

impl VitageneDesktop {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let bridge = SimBridge::spawn_living_scenario().unwrap_or_else(|error| {
            eprintln!(
                "[vitagene-desktop] failed to start scheduler host: {} ({}) — using explicit synthetic demo fallback",
                error.code.name(),
                error.detail
            );
            SimBridge::spawn_demo(1)
        });
        // Auto-play the real headless core on launch; the protocol state still
        // starts Paused and transitions through a normal Play command.
        let _ = bridge.play();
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
        if !loaded {
            view.set_color_mode(CellColorMode::ObservedBehavior, cx);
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
        let last_persisted_ui = ui.persist_local();
        let last_effective = ui.effective_layout(1680.0, 1000.0);
        let mut checkpoints = CheckpointsState::new(bridge.status().checkpoint_support);
        checkpoints.save_draft.reason = ui.checkpoint_reason;
        checkpoints.save_draft.pin = ui.checkpoint_pin;
        let shared = Rc::new(RefCell::new(SharedViewport::new()));
        shared.borrow_mut().color_mode = color_mode;

        Self {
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
            frame_scheduled: false,
            poll_requested: true,
            stats: PerfStats::default(),
            gap_banner: None,
            gap_banner_at: None,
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
            field_layers: FieldLayerState::default(),
            genome_lab: GenomeLabState::new(),
            library: Default::default(),
            color_mode,
            ui,
            session_path,
            last_persisted_ui,
            last_effective,
            panel_drag: None,
            checkpoints,
            timeline: TimelineState::new(),
            world_browser: WorldBrowserState::new(),
            interventions: InterventionsState::new(),
            ai_activity: AiActivityState::new(),
            genome_lab_apply_pending: None,
            navigation: NavigationState::default(),
        }
    }
}

use super::*;

impl DesktopRuntime {
    /// Builds the desktop view over an already-spawned bridge without sending
    /// an initial Play command. Test seam for deterministic GPUI window tests.
    pub(crate) fn from_bridge(
        window: &mut Window,
        cx: &mut Context<Self>,
        bridge: SimBridge,
    ) -> Self {
        Self::from_bridge_with_session(window, cx, bridge, UiSession::default(), None)
    }

    pub(crate) fn new_for_test(
        window: &mut Window,
        cx: &mut Context<Self>,
        bridge: SimBridge,
    ) -> Self {
        vitagene_ui_kit::init(cx);
        Self::from_bridge(window, cx, bridge)
    }

    pub(crate) fn new_for_test_with_session_path(
        window: &mut Window,
        cx: &mut Context<Self>,
        bridge: SimBridge,
        path: PathBuf,
    ) -> Self {
        vitagene_ui_kit::init(cx);
        let ui = match crate::ui_session::load_session_file(&path) {
            Ok(session) => session,
            Err(error) if error.is_not_found() => UiSession::default(),
            Err(error) => {
                eprintln!(
                    "[vitagene-desktop] ignoring UI session {}: {error}",
                    path.display()
                );
                UiSession::default()
            }
        };
        Self::from_bridge_with_session(window, cx, bridge, ui, Some(path))
    }

    pub(crate) fn inspector_empty_state(
        has_frame: bool,
        total_cells: usize,
    ) -> (&'static str, &'static str) {
        if !has_frame {
            (
                "EMPTY · NO FRAME YET",
                "Waiting for the first SimFrameV1 frame — there are no cells to inspect.",
            )
        } else if total_cells == 0 {
            (
                "EMPTY WORLD · 0 CELLS",
                "The current SimFrameV1 has no cells; nothing can be selected in the inspector.",
            )
        } else {
            (
                "No selection",
                "Click a cell in the viewport — the inspector shows its SimFrameV1 snapshot cell and committed GetCell details.",
            )
        }
    }

    pub(crate) fn empty_world_notice(has_frame: bool, total_cells: usize) -> Option<String> {
        (has_frame && total_cells == 0).then(|| {
            "◇ EMPTY FRAME · SimFrameV1 has 0 cells · nothing to pick or inspect".to_string()
        })
    }

    pub(crate) fn hover_status_text(
        has_frame: bool,
        total_cells: usize,
        hover: Option<u64>,
    ) -> String {
        if !has_frame {
            "NO FRAME · PICKING UNAVAILABLE".to_string()
        } else if total_cells == 0 {
            "EMPTY FRAME · 0 CELLS · NOTHING TO PICK".to_string()
        } else if let Some(id) = hover {
            format!("HOVER · CELL #{id} · CLICK TO SELECT")
        } else {
            "PICKING READY · CPU INDEX · DETERMINISTIC TIE-BREAK".to_string()
        }
    }
}

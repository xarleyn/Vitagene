//! Detached window lifecycle and runtime ownership glue (VIT-134).
//!
//! `DesktopRuntime` is the single process-wide owner of the bridge, frame
//! pipeline, Genome Lab draft/apply state and UI session. The main window
//! root and the detached `GenomeEditorWindow` both observe this entity; no
//! second `SimBridge`/`SimHost` is ever created.

#[allow(unused_imports)]
use crate::*;

use gpui::{TitlebarOptions, point};

/// Window title for the detached Genome Editor window.
pub(crate) const GENOME_EDITOR_WINDOW_TITLE: &str = "VITAGENE · GENOME EDITOR";
/// Application grouping id passed to `WindowOptions::app_id`.
pub(crate) const GENOME_EDITOR_APP_ID: &str = "vitagene";
/// Main window default size (logical pixels), matching the original launch.
const MAIN_WINDOW_DEFAULT_WIDTH_PX: f32 = 1680.0;
const MAIN_WINDOW_DEFAULT_HEIGHT_PX: f32 = 1000.0;
const MAIN_WINDOW_TITLE: &str = "VITAGENE";
/// Fallback display rectangle when `App::displays()` is empty.
const FALLBACK_DISPLAY_WIDTH_PX: f32 = 1920.0;
const FALLBACK_DISPLAY_HEIGHT_PX: f32 = 1080.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CloseChoice {
    Save,
    Skip,
    Cancel,
    DiscardDraft,
}

impl CloseChoice {
    fn button(self) -> (&'static str, &'static str, u32) {
        match self {
            Self::Save => ("close-prompt-save", "world.close.save", CYAN),
            Self::Skip => ("close-prompt-skip", "world.close.skip", AMBER),
            Self::Cancel => ("close-prompt-cancel", "world.close.cancel", CYAN),
            Self::DiscardDraft => ("close-prompt-discard", "lab.close_prompt.discard", AMBER),
        }
    }
}

impl DesktopRuntime {
    // ------------------------------------------------------------------
    // Window options / bounds
    // ------------------------------------------------------------------

    pub(crate) fn main_window_options(cx: &App) -> WindowOptions {
        let bounds = Bounds::centered(
            None,
            size(
                px(MAIN_WINDOW_DEFAULT_WIDTH_PX),
                px(MAIN_WINDOW_DEFAULT_HEIGHT_PX),
            ),
            cx,
        );
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(MAIN_WINDOW_TITLE.into()),
                ..Default::default()
            }),
            app_id: Some(GENOME_EDITOR_APP_ID.to_string()),
            ..Default::default()
        }
    }

    pub(crate) fn genome_editor_window_options_with(window_bounds: WindowBounds) -> WindowOptions {
        WindowOptions {
            window_bounds: Some(window_bounds),
            titlebar: Some(TitlebarOptions {
                title: Some(GENOME_EDITOR_WINDOW_TITLE.into()),
                ..Default::default()
            }),
            focus: true,
            show: true,
            kind: WindowKind::Normal,
            is_resizable: true,
            is_minimizable: true,
            app_id: Some(GENOME_EDITOR_APP_ID.to_string()),
            window_min_size: Some(size(
                px(ui_session::GENOME_EDITOR_MIN_WIDTH_PX),
                px(ui_session::GENOME_EDITOR_MIN_HEIGHT_PX),
            )),
            ..Default::default()
        }
    }

    /// Converts a GPUI window-bounds value into the persisted logical-pixel
    /// snapshot (restore size for maximized/fullscreen).
    pub(crate) fn genome_editor_bounds_snapshot(window_bounds: WindowBounds) -> GenomeEditorBounds {
        let bounds = window_bounds.get_bounds();
        let state = match window_bounds {
            WindowBounds::Windowed(_) => GenomeEditorWindowState::Windowed,
            WindowBounds::Maximized(_) => GenomeEditorWindowState::Maximized,
            WindowBounds::Fullscreen(_) => GenomeEditorWindowState::Fullscreen,
        };
        GenomeEditorBounds {
            x: bounds.origin.x.as_f32(),
            y: bounds.origin.y.as_f32(),
            width: bounds.size.width.as_f32(),
            height: bounds.size.height.as_f32(),
            state,
        }
    }

    /// Computes the editor window bounds from the UI session, clamped into a
    /// visible display rectangle. Missing/corrupt bounds fall back to centered
    /// 1280x900.
    pub(crate) fn genome_editor_window_bounds(
        &self,
        cx: &App,
    ) -> (GenomeEditorBounds, WindowBounds) {
        let desired = match self.ui.genome_editor_bounds {
            Some(bounds) => bounds,
            None => {
                let centered = Bounds::centered(
                    None,
                    size(
                        px(ui_session::GENOME_EDITOR_DEFAULT_WIDTH_PX),
                        px(ui_session::GENOME_EDITOR_DEFAULT_HEIGHT_PX),
                    ),
                    cx,
                );
                GenomeEditorBounds {
                    x: centered.origin.x.as_f32(),
                    y: centered.origin.y.as_f32(),
                    width: centered.size.width.as_f32(),
                    height: centered.size.height.as_f32(),
                    state: GenomeEditorWindowState::Windowed,
                }
            }
        };
        let (display_x, display_y, display_w, display_h) =
            Self::visible_display_rect_for(cx, desired);
        let clamped = desired.clamped_to(display_x, display_y, display_w, display_h);
        let bounds = Bounds::new(
            point(px(clamped.x), px(clamped.y)),
            size(px(clamped.width), px(clamped.height)),
        );
        let window_bounds = match clamped.state {
            GenomeEditorWindowState::Windowed => WindowBounds::Windowed(bounds),
            GenomeEditorWindowState::Maximized => WindowBounds::Maximized(bounds),
            GenomeEditorWindowState::Fullscreen => WindowBounds::Fullscreen(bounds),
        };
        (clamped, window_bounds)
    }

    fn visible_display_rect_for(cx: &App, desired: GenomeEditorBounds) -> (f32, f32, f32, f32) {
        let center_x = desired.x + desired.width * 0.5;
        let center_y = desired.y + desired.height * 0.5;
        let displays = cx.displays();
        let mut best: Option<((f32, f32, f32, f32), f32)> = None;
        for display in &displays {
            let visible = display.visible_bounds();
            let rect = (
                visible.origin.x.as_f32(),
                visible.origin.y.as_f32(),
                visible.size.width.as_f32().max(1.0),
                visible.size.height.as_f32().max(1.0),
            );
            let inside = center_x >= rect.0
                && center_x <= rect.0 + rect.2
                && center_y >= rect.1
                && center_y <= rect.1 + rect.3;
            let overlap_w =
                (desired.x + desired.width).min(rect.0 + rect.2) - desired.x.max(rect.0);
            let overlap_h =
                (desired.y + desired.height).min(rect.1 + rect.3) - desired.y.max(rect.1);
            let score = if inside {
                f32::MAX
            } else {
                overlap_w.max(0.0) * overlap_h.max(0.0)
            };
            if best.is_none_or(|(_, best_score)| score > best_score) {
                best = Some((rect, score));
            }
        }
        if let Some((rect, _)) = best {
            return rect;
        }
        match cx.primary_display() {
            Some(display) => {
                let visible = display.visible_bounds();
                (
                    visible.origin.x.as_f32(),
                    visible.origin.y.as_f32(),
                    visible.size.width.as_f32().max(1.0),
                    visible.size.height.as_f32().max(1.0),
                )
            }
            None => (
                0.0,
                0.0,
                FALLBACK_DISPLAY_WIDTH_PX,
                FALLBACK_DISPLAY_HEIGHT_PX,
            ),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn genome_editor_window_options(&self, cx: &App) -> WindowOptions {
        let (_, window_bounds) = self.genome_editor_window_bounds(cx);
        Self::genome_editor_window_options_with(window_bounds)
    }

    // ------------------------------------------------------------------
    // Runtime binding / global ownership
    // ------------------------------------------------------------------

    /// Bind close and visibility handlers once for each main window.
    pub(crate) fn bind_main_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = window.window_handle();
        if self.main_window == Some(handle) && self.main_visibility_subscription.is_some() {
            return;
        }
        let window_id = handle.window_id();
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |_window, app| {
            weak.update(app, |runtime, cx| {
                runtime.main_window_should_close(window_id, cx)
            })
            .unwrap_or(true)
        });
        self.main_visibility_subscription = Some(cx.observe_window_visibility(
            window,
            move |runtime, visibility, _, cx| {
                if runtime.main_window == Some(handle) {
                    runtime.main_window_visible = visibility.is_visible();
                    cx.notify();
                }
            },
        ));
        self.main_window = Some(handle);
        self.main_window_open = true;
        self.main_window_visible = window.is_visible();
        self.drag = None;
        self.panel_drag = None;
    }

    fn unbind_main_window(&mut self) {
        self.main_window = None;
        self.main_window_open = false;
        self.main_window_visible = false;
        self.main_visibility_subscription = None;
        self.pending_main_frame = None;
    }

    pub(crate) fn publish_runtime_global(&mut self, cx: &mut Context<Self>) {
        if !cx.has_global::<DesktopRuntimeGlobal>() {
            let entity = cx.entity();
            cx.set_global(DesktopRuntimeGlobal(entity));
        }
    }

    /// Runs once on the first main-window render to restore a detached editor
    /// from `UiSession::genome_editor_detached`.
    pub(crate) fn maybe_restore_detached_editor(&mut self, cx: &mut Context<Self>) {
        if !self.restore_detached_on_first_render {
            return;
        }
        self.restore_detached_on_first_render = false;
        if self.ui.genome_editor_detached {
            let tab = self.ui.genome_editor_tab;
            self.open_detached_genome_editor_with_tab(tab, cx);
        }
    }

    pub(crate) fn detached_genome_editor_active(&self) -> bool {
        self.detached.genome_editor.window_id.is_some()
    }

    pub(crate) fn detached_genome_editor_opening(&self) -> bool {
        self.detached.genome_editor.opening
    }

    pub(crate) fn genome_lab_has_unsaved_changes(&self) -> bool {
        self.genome_lab.has_unsaved_changes()
    }

    /// Prefer the viewport, and let the detached editor take over while the
    /// main window is closed or no longer getting frames from the platform.
    fn owns_runtime_frame(&self, window: &Window) -> bool {
        let handle = window.window_handle();
        window.is_visible()
            && if self.main_window_visible {
                self.main_window == Some(handle)
            } else {
                self.detached.genome_editor.window_id == Some(handle.window_id())
            }
    }

    pub(crate) fn schedule_runtime_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.owns_runtime_frame(window) || !self.should_schedule_frame() {
            return;
        }
        // Keep the poll due across a handoff, even if a pending command
        // completes and the worker transitions to Paused before delivery.
        self.poll_requested = true;
        let id = window.window_handle().window_id();
        let main = self.main_window_visible;
        let pending = self.pending_frame_slot(main);
        if *pending == Some(id) {
            return;
        }
        *pending = Some(id);
        cx.on_next_frame(window, move |runtime, window, cx| {
            // A minimized window can deliver an old callback on restore.
            // Never consume a replacement window's request or poll twice.
            let pending = runtime.pending_frame_slot(main);
            if *pending != Some(id) {
                return;
            }
            *pending = None;
            if runtime.poll_requested && runtime.owns_runtime_frame(window) {
                runtime.on_animation_frame(cx);
                runtime.drive_exit_save(window, cx);
            }
        });
    }

    fn pending_frame_slot(&mut self, main: bool) -> &mut Option<WindowId> {
        if main {
            &mut self.pending_main_frame
        } else {
            &mut self.pending_editor_frame
        }
    }

    /// True when either window needs another animation/pump frame.
    pub(crate) fn should_schedule_frame(&self) -> bool {
        if self.poll_requested || self.exit_save_in_progress() {
            return true;
        }
        let status = self.bridge.status();
        status.state == SimState::Running
            || status.state == SimState::Stepping
            || status.pending_any()
            || self.pending_cell_query_retry.is_some()
            || self.has_pending_debug_work()
            || self.checkpoints_has_pending_work()
            || self.timeline_has_pending_work()
            || self.world_browser_has_pending_work()
            || self.ai_activity_has_pending_work()
            || self.phenotype_ui.has_pending_work()
            || self.v2_has_pending_work()
            || self.leaderboard_has_pending_work()
            || self.lineage.has_pending_work()
            || self.lineage.request_flags_any()
            || self.gap_banner.is_some()
            || self.navigation.notice.is_some()
            || self.lab_editor.diagnostics.is_pending()
    }

    pub(crate) fn genome_lab_apply_in_flight(&self) -> bool {
        self.genome_lab_apply_pending.is_some()
    }

    // ------------------------------------------------------------------
    // Detach / focus / reattach
    // ------------------------------------------------------------------

    pub(crate) fn open_detached_genome_editor(&mut self, cx: &mut Context<Self>) {
        let tab = self.genome_lab.tab();
        self.open_detached_genome_editor_with_tab(tab, cx);
    }

    pub(crate) fn open_detached_genome_editor_with_tab(
        &mut self,
        tab: GenomeLabTab,
        cx: &mut Context<Self>,
    ) {
        if let Some(handle) = self.detached.genome_editor.handle {
            if handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
            {
                if self.ui.overlay != Overlay::None {
                    self.ui.close_overlay();
                    self.sync_ui_session_file();
                }
                cx.notify();
                return;
            }
            self.detached.genome_editor.handle = None;
            self.detached.genome_editor.window_id = None;
            self.ui.genome_editor_detached = false;
        }
        if self.detached.genome_editor.opening {
            return;
        }
        self.try_load_selected_genome_into_lab();
        self.sync_lab_editor(cx);
        self.capture_active_tab_view_state();
        self.genome_lab.set_tab(tab);
        self.ui.genome_editor_tab = tab;
        self.genome_lab_sync_workspace_metadata();
        let view_state = self.genome_lab_current_view_state(tab);
        let (persisted, window_bounds) = self.genome_editor_window_bounds(cx);
        self.ui.genome_editor_bounds = Some(persisted);
        {
            let slot = &mut self.detached.genome_editor;
            slot.opening = true;
            slot.active_tab = tab;
            slot.view_state = view_state;
            slot.bounds = Some(persisted);
        }
        self.genome_editor_error = None;
        let options = Self::genome_editor_window_options_with(window_bounds);
        let runtime = cx.entity();
        let task = cx.open_window(options, move |window, cx| {
            cx.new(|cx| GenomeEditorWindow::new(runtime.clone(), window, cx))
        });
        cx.spawn(async move |this, cx| match task.await {
            Ok(handle) => {
                let any: AnyWindowHandle = handle.into();
                let _ = this.update(cx, |runtime, cx| {
                    runtime.finish_open_detached_genome_editor(any, cx);
                });
            }
            Err(error) => {
                let _ = this.update(cx, |runtime, cx| {
                    runtime.fail_open_detached_genome_editor(format!("{error:#}"), cx);
                });
            }
        })
        .detach();
        self.sync_ui_session_file();
        cx.notify();
    }

    pub(crate) fn finish_open_detached_genome_editor(
        &mut self,
        handle: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        self.detached.genome_editor.opening = false;
        self.detached.genome_editor.handle = Some(handle);
        self.detached.genome_editor.window_id = Some(handle.window_id());
        self.ui.genome_editor_detached = true;
        self.ui.close_overlay();
        self.sync_ui_session_file();
        cx.notify();
    }

    pub(crate) fn fail_open_detached_genome_editor(
        &mut self,
        error: String,
        cx: &mut Context<Self>,
    ) {
        self.detached.genome_editor.opening = false;
        self.detached.genome_editor.handle = None;
        self.detached.genome_editor.window_id = None;
        self.ui.genome_editor_detached = false;
        self.genome_editor_error = Some(error);
        // Keep the overlay as the honest fallback surface.
        self.genome_lab.set_tab(self.ui.genome_editor_tab);
        self.ui.open_overlay(Overlay::GenomeLab);
        self.sync_ui_session_file();
        cx.notify();
    }

    pub(crate) fn focus_detached_genome_editor(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = self.detached.genome_editor.handle else {
            return;
        };
        if handle
            .update(cx, |_, window, _| window.activate_window())
            .is_err()
        {
            self.detached.genome_editor.handle = None;
            self.detached.genome_editor.window_id = None;
            self.detached.genome_editor.opening = false;
            self.ui.genome_editor_detached = false;
            self.sync_ui_session_file();
        }
        cx.notify();
    }

    pub(crate) fn apply_reattach_view_state(&mut self, view_state: &GenomeEditorViewState) {
        self.genome_lab.set_tab(view_state.tab);
        self.genome_lab.set_cursor(view_state.cursor);
        self.genome_lab_selection = view_state.selection;
        self.genome_lab_scroll_offset = view_state.scroll_offset;
        let active = self.genome_lab.active_tab_mut();
        active.selection = view_state.selection;
        active.scroll_offset = view_state.scroll_offset;
        active.document.set_tab(view_state.tab);
        self.ui.genome_editor_tab = view_state.tab;
        self.detached.genome_editor.active_tab = view_state.tab;
        self.detached.genome_editor.view_state = view_state.clone();
    }

    /// Reattaches the editor into the main window overlay, closing the
    /// detached window from the main-window banner command.
    pub(crate) fn reattach_genome_editor(&mut self, cx: &mut Context<Self>) {
        let view_state = self.detached.genome_editor.view_state.clone();
        self.apply_reattach_view_state(&view_state);
        self.ui.genome_editor_detached = false;
        self.ui.open_overlay(Overlay::GenomeLab);
        self.detached.genome_editor.opening = false;
        self.detached.genome_editor.window_id = None;
        self.lab_focus = None;
        if let Some(handle) = self.detached.genome_editor.handle.take() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        if let Some(main) = self.main_window {
            let _ = main.update(cx, |_, window, _| window.activate_window());
        }
        self.sync_ui_session_file();
        cx.notify();
    }

    /// Called by the detached editor window's Reattach button. Returns `true`
    /// when the caller window should call `window.remove_window()` itself.
    pub(crate) fn reattach_from_editor(
        &mut self,
        view_state: &GenomeEditorViewState,
        editor_window_id: Option<WindowId>,
        cx: &mut Context<Self>,
    ) -> bool {
        let main_alive = self
            .main_window
            .map(|handle| {
                handle
                    .update(cx, |_, window, _| window.activate_window())
                    .is_ok()
            })
            .unwrap_or(false);
        if main_alive {
            self.apply_reattach_view_state(view_state);
            self.ui.genome_editor_detached = false;
            self.ui.open_overlay(Overlay::GenomeLab);
            self.detached.genome_editor.opening = false;
            self.detached.genome_editor.window_id = None;
            self.detached.genome_editor.handle = None;
            self.lab_focus = None;
            self.sync_ui_session_file();
            cx.notify();
            true
        } else {
            self.unbind_main_window();
            self.detached.genome_editor.active_tab = view_state.tab;
            self.detached.genome_editor.view_state = view_state.clone();
            self.pending_reattach_after_main_open = Some((view_state.clone(), editor_window_id));
            self.open_main_window_internal(cx);
            false
        }
    }

    pub(crate) fn store_detached_view_state(&mut self, view_state: &GenomeEditorViewState) {
        if !self.ui.genome_editor_detached {
            return;
        }
        self.genome_lab_selection = view_state.selection;
        self.genome_lab_scroll_offset = view_state.scroll_offset;
        let active = self.genome_lab.active_tab_mut();
        active.selection = view_state.selection;
        active.scroll_offset = view_state.scroll_offset;
        active.document.set_tab(view_state.tab);
        self.detached.genome_editor.active_tab = view_state.tab;
        self.detached.genome_editor.view_state = view_state.clone();
    }

    pub(crate) fn update_detached_bounds(
        &mut self,
        window_bounds: WindowBounds,
        cx: &mut Context<Self>,
    ) {
        let snapshot = Self::genome_editor_bounds_snapshot(window_bounds);
        self.detached.genome_editor.bounds = Some(snapshot);
        self.ui.genome_editor_bounds = Some(snapshot);
        self.sync_ui_session_file();
        cx.notify();
    }

    /// Clears detached-window state before the last (editor) window closes so
    /// a clean shutdown never persists a stale `genome_editor_detached=true`.
    pub(crate) fn finalize_editor_last_window_close(&mut self, cx: &mut Context<Self>) {
        self.detached.genome_editor.opening = false;
        self.detached.genome_editor.window_id = None;
        self.detached.genome_editor.handle = None;
        self.lab_focus = None;
        self.ui.genome_editor_detached = false;
        self.sync_ui_session_file();
        cx.notify();
    }

    // ------------------------------------------------------------------
    // Main window reopen / close
    // ------------------------------------------------------------------

    pub(crate) fn open_main_window(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.main_window {
            if handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
            {
                self.sync_ui_session_file();
                cx.notify();
                return;
            }
            self.unbind_main_window();
        }
        self.open_main_window_internal(cx);
    }

    fn open_main_window_internal(&mut self, cx: &mut Context<Self>) {
        if self.main_window_opening {
            return;
        }
        self.main_window_opening = true;
        let options = Self::main_window_options(cx);
        let runtime = cx.entity();
        let task = cx.open_window(options, move |_window, _cx| runtime.clone());
        cx.spawn(async move |this, cx| match task.await {
            Ok(handle) => {
                let any: AnyWindowHandle = handle.into();
                let _ = this.update(cx, |runtime, cx| {
                    runtime.finish_open_main_window(any, cx);
                });
            }
            Err(error) => {
                let _ = this.update(cx, |runtime, cx| {
                    runtime.main_window_opening = false;
                    runtime.pending_reattach_after_main_open = None;
                    runtime.genome_editor_error = Some(format!("{error:#}"));
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn finish_open_main_window(
        &mut self,
        handle: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        self.main_window_opening = false;
        self.main_window = Some(handle);
        self.main_window_open = true;
        self.pending_close_prompt = None;
        self.close_allow = false;
        if let Some((view_state, editor_id)) = self.pending_reattach_after_main_open.take()
            && editor_id == self.detached.genome_editor.window_id
        {
            self.apply_reattach_view_state(&view_state);
            self.ui.genome_editor_detached = false;
            self.ui.open_overlay(Overlay::GenomeLab);
            self.detached.genome_editor.opening = false;
            self.detached.genome_editor.window_id = None;
            if let Some(editor) = self.detached.genome_editor.handle.take() {
                let _ = editor.update(cx, |_, window, _| window.remove_window());
            }
            self.lab_focus = None;
            self.sync_ui_session_file();
        }
        cx.notify();
    }

    pub(crate) fn main_window_should_close(
        &mut self,
        window_id: WindowId,
        cx: &mut Context<Self>,
    ) -> bool {
        if self
            .main_window
            .is_some_and(|handle| handle.window_id() == window_id)
            && (self.detached_genome_editor_active() || self.detached_genome_editor_opening())
        {
            // Closing the main window keeps the runtime/draft/bridge alive in
            // the detached editor (and the process-wide global).
            if self.ui.overlay == Overlay::GenomeLab {
                self.ui.close_overlay();
            }
            self.sync_ui_session_file();
            return true;
        }
        self.last_window_should_close(cx)
    }

    pub(crate) fn last_window_should_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.exit_save_in_progress() {
            return false;
        }
        self.space_down = false;
        self.space_toggle_armed = false;
        if self.genome_lab_apply_in_flight() {
            self.pending_close_prompt = Some(ClosePromptKind::ApplyInFlight);
            self.close_allow = false;
            cx.notify();
            return false;
        }
        if self.genome_lab_has_unsaved_changes() && !self.close_allow {
            self.pending_close_prompt = Some(ClosePromptKind::UnsavedDraft);
            cx.notify();
            return false;
        }
        if !Self::is_synthetic_source(&self.bridge.status()) {
            self.pending_close_prompt = Some(ClosePromptKind::World);
            cx.notify();
            return false;
        }
        self.sync_ui_session_file();
        true
    }

    pub(crate) fn finish_last_window_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.genome_lab_apply_in_flight()
            || (self.genome_lab_has_unsaved_changes() && !self.close_allow)
        {
            self.pending_close_prompt = None;
            self.last_window_should_close(cx);
            return;
        }
        if self.main_window == Some(window.window_handle()) {
            self.sync_ui_session_file();
        } else {
            self.finalize_editor_last_window_close(cx);
        }
        window.remove_window();
    }

    pub(crate) fn on_window_closed_callback(
        &mut self,
        window_id: WindowId,
        cx: &mut Context<Self>,
    ) {
        if self.pending_editor_frame == Some(window_id) {
            self.pending_editor_frame = None;
        }
        if self
            .main_window
            .is_some_and(|handle| handle.window_id() == window_id)
        {
            self.unbind_main_window();
            self.pending_close_prompt = None;
            self.close_allow = false;
            self.drag = None;
            self.panel_drag = None;
            if self.ui.genome_editor_detached && self.ui.overlay == Overlay::GenomeLab {
                self.ui.close_overlay();
            }
            self.sync_ui_session_file();
            cx.notify();
            return;
        }
        let is_editor = self
            .detached
            .genome_editor
            .window_id
            .is_some_and(|id| id == window_id);
        if is_editor {
            let was_detached = self.ui.genome_editor_detached;
            let view_state = self.detached.genome_editor.view_state.clone();
            self.detached.genome_editor.opening = false;
            self.detached.genome_editor.window_id = None;
            self.detached.genome_editor.handle = None;
            self.lab_focus = None;
            if was_detached && self.main_window_open && self.main_window.is_some() {
                // User closed the detached window via the OS/close path
                // without the explicit reattach command: return to overlay.
                self.apply_reattach_view_state(&view_state);
                self.ui.genome_editor_detached = false;
                self.ui.open_overlay(Overlay::GenomeLab);
            } else {
                self.ui.genome_editor_detached = false;
            }
            self.sync_ui_session_file();
            cx.notify();
        }
    }

    // ------------------------------------------------------------------
    // Main-window banners / close prompt
    // ------------------------------------------------------------------

    pub(crate) fn detached_editor_banner(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let mut banner = div()
            .id("genome-editor-detached-banner")
            .absolute()
            .top(px(56.0))
            .right(px(16.0))
            .max_w(scaled_rem(520.0))
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(rgb(CYAN))
            .bg(rgb(PANEL))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "lab.window.detached_banner")),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(Self::compact_button(
                        "lab-window-focus",
                        tr(lang, "lab.window.focus"),
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.focus_detached_genome_editor(cx),
                    ))
                    .child(Self::compact_button(
                        "lab-window-reattach",
                        tr(lang, "lab.window.reattach"),
                        false,
                        AMBER,
                        cx,
                        |this, _window, cx| this.reattach_genome_editor(cx),
                    )),
            );
        if let Some(error) = &self.genome_editor_error {
            banner = banner.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!("⚠ {}: {error}", tr(lang, "lab.window.open_failed"))),
            );
        }
        banner.into_any_element()
    }

    pub(crate) fn genome_editor_error_banner(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let mut banner = div()
            .id("genome-editor-error-banner")
            .absolute()
            .top(px(56.0))
            .right(px(16.0))
            .max_w(scaled_rem(520.0))
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(rgb(AMBER))
            .bg(rgb(PANEL))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "lab.window.open_failed")),
            );
        if let Some(error) = &self.genome_editor_error {
            banner = banner.child(div().text_xs().text_color(rgb(TEXT)).child(error.clone()));
        }
        banner = banner.child(Self::compact_button(
            "lab-window-error-dismiss",
            tr(lang, "lab.close"),
            false,
            CYAN,
            cx,
            |this, _window, cx| {
                this.genome_editor_error = None;
                cx.notify();
            },
        ));
        banner.into_any_element()
    }

    fn close_choices(&self, prompt: ClosePromptKind) -> &'static [CloseChoice] {
        use CloseChoice::*;
        match prompt {
            ClosePromptKind::UnsavedDraft => &[Cancel, DiscardDraft],
            ClosePromptKind::World if self.checkpoints.is_available() => &[Save, Skip, Cancel],
            ClosePromptKind::World => &[Cancel, Skip],
            _ => &[Cancel],
        }
    }

    fn choose_close_action(
        &mut self,
        choice: CloseChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .pending_close_prompt
            .is_some_and(|p| self.close_choices(p).contains(&choice))
        {
            return;
        }
        match choice {
            CloseChoice::Save => self.begin_exit_save(cx),
            CloseChoice::Skip => self.finish_last_window_close(window, cx),
            CloseChoice::Cancel => self.cancel_close(cx),
            CloseChoice::DiscardDraft => {
                self.close_allow = true;
                if self.last_window_should_close(cx) {
                    self.finish_last_window_close(window, cx);
                }
            }
        }
    }

    pub(crate) fn sync_close_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.pending_close_prompt else {
            if let Some(target) = self.world_saving.return_focus.take() {
                window.focus(&target, cx);
            }
            return;
        };
        if self.world_saving.return_focus.is_none() {
            self.world_saving.return_focus = window.focused(cx);
        }
        let choices = self.close_choices(prompt);
        let registry = self.a11y_focus.borrow();
        if !registry
            .lookup_focused(window, cx)
            .is_some_and(|(key, _, _)| choices.iter().any(|choice| choice.button().0 == key))
            && let Some(handle) = registry.control_handle(choices[0].button().0)
        {
            window.focus(&handle, cx);
        }
    }

    pub(crate) fn close_prompt_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(prompt) = self.pending_close_prompt else {
            return false;
        };
        window.prevent_default();
        if !event.is_held {
            let choices = self.close_choices(prompt);
            let index = self
                .a11y_focus
                .borrow()
                .lookup_focused(window, cx)
                .and_then(|(key, _, _)| choices.iter().position(|choice| choice.button().0 == key))
                .unwrap_or(0);
            match event.keystroke.key.as_str() {
                "escape" => self.cancel_close(cx),
                "enter" | "space" => self.choose_close_action(choices[index], window, cx),
                key @ ("tab" | "left" | "right") => {
                    let backwards =
                        key == "left" || (key == "tab" && event.keystroke.modifiers.shift);
                    let step = if backwards { choices.len() - 1 } else { 1 };
                    let next = choices[(index + step) % choices.len()];
                    if let Some(handle) = self.a11y_focus.borrow().control_handle(next.button().0) {
                        window.focus(&handle, cx);
                    }
                }
                _ => {}
            }
        }
        true
    }

    pub(crate) fn close_prompt_overlay(
        &self,
        prompt: ClosePromptKind,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lang = self.ui.language;
        let (title, detail) = match prompt {
            ClosePromptKind::UnsavedDraft => (
                tr(lang, "lab.close_prompt.title"),
                tr(lang, "lab.close_prompt.unsaved"),
            ),
            ClosePromptKind::ApplyInFlight => (
                tr(lang, "lab.close_prompt.title"),
                tr(lang, "lab.close_prompt.apply_busy"),
            ),
            ClosePromptKind::World => (
                tr(lang, "world.close.title"),
                self.world_saving.exit_error.clone().unwrap_or_else(|| {
                    if let Some(why) = self.checkpoints.unavailable_reason() {
                        tr_fmt(
                            lang,
                            "world.close.unavailable",
                            &[&i18n::sanitize_display(why)],
                        )
                    } else {
                        tr(lang, "world.close.detail")
                    }
                }),
            ),
            ClosePromptKind::PreparingSave | ClosePromptKind::Saving => {
                (tr(lang, "world.close.saving"), tr(lang, "world.close.wait"))
            }
        };
        let mut actions = div().flex().flex_wrap().items_center().gap_2();
        for &choice in self.close_choices(prompt) {
            let (id, label, accent) = choice.button();
            actions = actions.child(Self::compact_button(
                id,
                tr(lang, label),
                choice == CloseChoice::Save,
                accent,
                cx,
                move |this, window, cx| this.choose_close_action(choice, window, cx),
            ));
        }
        let title_label = title.clone();
        let card = div()
            .id("close-prompt-card")
            .role(gpui::Role::Dialog)
            .aria_label(title_label)
            .max_w(scaled_rem(520.0))
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .rounded_md()
            .border_2()
            .border_color(rgb(AMBER))
            .bg(rgb(PANEL))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(AMBER))
                    .child(title),
            )
            .child(div().text_xs().text_color(rgb(TEXT)).child(detail))
            .child(actions);
        vitagene_ui_kit::ModalWindow::backdrop(
            "close-prompt-backdrop",
            tr(lang, "a11y.region.overlay"),
            card,
            cx,
            cx.listener(|this, _: &ClickEvent, _, cx| this.cancel_close(cx)),
        )
        .into_any_element()
    }
}

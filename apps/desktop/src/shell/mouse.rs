#[allow(unused_imports)]
use crate::*;

impl DesktopRuntime {
    // ----------------------------------------------------------------------
    // Panel resize handles (drag + keyboard alternatives)
    // ----------------------------------------------------------------------

    pub(crate) fn start_panel_drag(
        &mut self,
        kind: PanelDragKind,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button != MouseButton::Left {
            return;
        }
        window.focus(&self.focus_handle, cx);
        self.ui.focus.set(match kind {
            PanelDragKind::Inspector => FocusRegion::Inspector,
            PanelDragKind::Timeline => FocusRegion::Timeline,
        });
        self.drag = None;
        self.panel_drag = Some(PanelDragState {
            kind,
            start_x: event.position.x.as_f32(),
            start_y: event.position.y.as_f32(),
            start_inspector_width: self.ui.layout.inspector_width,
            start_timeline_height: self.ui.layout.timeline_height,
        });
        cx.stop_propagation();
        cx.notify();
    }

    pub(crate) fn on_inspector_resize_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_panel_drag(PanelDragKind::Inspector, event, window, cx);
    }

    pub(crate) fn on_timeline_resize_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_panel_drag(PanelDragKind::Timeline, event, window, cx);
    }

    pub(crate) fn on_root_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.lineage_root_mouse_move(event, cx) {
            return;
        }
        let Some(drag) = self.panel_drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.panel_drag = None;
            self.sync_ui_session_file();
            cx.notify();
            return;
        }
        let scale = self.metrics().factor().max(0.01);
        match drag.kind {
            PanelDragKind::Inspector => {
                // Inspector sits on the right: dragging left widens it.
                let delta = (event.position.x.as_f32() - drag.start_x) / scale;
                self.ui
                    .layout
                    .set_inspector_width(drag.start_inspector_width - delta);
            }
            PanelDragKind::Timeline => {
                // Timeline sits at the bottom: dragging up makes it taller.
                let delta = (event.position.y.as_f32() - drag.start_y) / scale;
                self.ui
                    .layout
                    .set_timeline_height(drag.start_timeline_height - delta);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(crate) fn finish_panel_drag(&mut self, cx: &mut Context<Self>) {
        if self.panel_drag.take().is_some() {
            self.sync_ui_session_file();
            cx.notify();
        }
    }

    pub(crate) fn on_root_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button == MouseButton::Left && self.lineage_root_mouse_up(cx) {
            cx.stop_propagation();
            return;
        }
        if event.button == MouseButton::Left && self.panel_drag.is_some() {
            self.panel_drag = None;
            self.sync_ui_session_file();
            cx.stop_propagation();
            cx.notify();
        }
    }

    pub(crate) fn on_root_mouse_up_out(
        &mut self,
        event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button == MouseButton::Left {
            self.finish_panel_drag(cx);
        }
    }

    /// Visible right-panel drag strip; also reachable via Inspector focus
    /// with Left/Right arrow keys.
    pub(crate) fn inspector_resize_handle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.ui.language;
        let active = self
            .panel_drag
            .is_some_and(|drag| drag.kind == PanelDragKind::Inspector);
        let handle =
            a11y_ui::a11y_focus_handle(cx, "inspector-resize-handle", a11y_ui::ControlKind::Button);
        let label = tr(lang, "layout.resize.inspector");
        let element = div()
            .id("inspector-resize-handle")
            .w(px(self.metrics().drag_handle_thickness()))
            .h_full()
            .flex_none()
            .cursor(CursorStyle::ResizeLeftRight)
            .bg(rgb(if active { CYAN } else { LINE }))
            .hover(|style| style.bg(rgb(CYAN)))
            .aria_label(label.clone())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(Self::on_inspector_resize_mouse_down),
            );
        a11y_ui::a11y_style_control(
            element,
            &handle,
            "inspector-resize-handle",
            gpui::Role::Splitter,
            label,
        )
        .aria_description(tr(lang, "a11y.control.focus_hint"))
    }

    /// Visible timeline drag strip; also reachable via Timeline focus with
    /// Up/Down arrow keys.
    pub(crate) fn timeline_resize_handle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.ui.language;
        let active = self
            .panel_drag
            .is_some_and(|drag| drag.kind == PanelDragKind::Timeline);
        let handle =
            a11y_ui::a11y_focus_handle(cx, "timeline-resize-handle", a11y_ui::ControlKind::Button);
        let label = tr(lang, "layout.resize.timeline");
        let element = div()
            .id("timeline-resize-handle")
            .h(px(self.metrics().drag_handle_thickness()))
            .w_full()
            .flex_none()
            .cursor(CursorStyle::ResizeUpDown)
            .bg(rgb(if active { CYAN } else { LINE }))
            .hover(|style| style.bg(rgb(CYAN)))
            .aria_label(label.clone())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(Self::on_timeline_resize_mouse_down),
            );
        a11y_ui::a11y_style_control(
            element,
            &handle,
            "timeline-resize-handle",
            gpui::Role::Splitter,
            label,
        )
        .aria_description(tr(lang, "a11y.control.focus_hint"))
    }

    // ----------------------------------------------------------------------
    // Viewport input handlers (local coordinates, screen-space picking)
    // ----------------------------------------------------------------------

    pub(crate) fn on_viewport_capture_mouse_down(
        &mut self,
        _event: &MouseDownEvent,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        if self.viewport_controls_open || self.viewport_controls_dismissed_pointer {
            // Keep GPUI's automatic focus transfer on the viewport from
            // stealing focus when the controls popover dismisses on this click.
            window.prevent_default();
        }
    }

    pub(crate) fn on_viewport_mouse_down_left(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.viewport_controls_dismissed_pointer {
            self.viewport_controls_dismissed_pointer = false;
        } else if !self.viewport_controls_open {
            window.focus(&self.focus_handle, cx);
        }
        let Some(local) = self.local_point(event.position) else {
            return;
        };
        let space_pan = self.space_down;
        if space_pan {
            self.space_dragging = true;
            self.space_toggle_armed = false;
        }
        self.drag = Some(DragState {
            last: local,
            total_moved: 0.0,
            mode: if space_pan {
                DragMode::Pan
            } else {
                DragMode::Click
            },
            button: MouseButton::Left,
            moved: false,
            space_pan,
        });
    }

    pub(crate) fn on_viewport_mouse_down_middle(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.viewport_controls_dismissed_pointer {
            self.viewport_controls_dismissed_pointer = false;
        } else if !self.viewport_controls_open {
            window.focus(&self.focus_handle, cx);
        }
        let Some(local) = self.local_point(event.position) else {
            return;
        };
        self.drag = Some(DragState {
            last: local,
            total_moved: 0.0,
            mode: DragMode::Pan,
            button: MouseButton::Middle,
            moved: false,
            space_pan: false,
        });
    }

    pub(crate) fn on_viewport_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.panel_drag.is_some() {
            return;
        }
        let Some(local) = self.local_point(event.position) else {
            return;
        };
        if event.pressed_button.is_none() {
            self.drag = None;
        }
        let mut pan_delta: Option<(f32, f32)> = None;
        let mut dragging = false;
        if let Some(drag) = self.drag.as_mut()
            && event.pressed_button == Some(drag.button)
        {
            dragging = true;
            let dx = local.x - drag.last.x;
            let dy = local.y - drag.last.y;
            drag.last = local;
            drag.total_moved += (dx * dx + dy * dy).sqrt();
            match drag.mode {
                DragMode::Pan => {
                    if dx != 0.0 || dy != 0.0 {
                        pan_delta = Some((dx, dy));
                    }
                }
                DragMode::Click => {
                    if drag.total_moved > CLICK_DRAG_THRESHOLD_PX {
                        drag.moved = true;
                    }
                }
            }
        }
        if let Some((dx, dy)) = pan_delta {
            let mut shared = self.shared.borrow_mut();
            shared.camera.pan_by_screen_delta(dx, dy);
            shared.mark_camera_manual();
            drop(shared);
            cx.notify();
            return;
        }
        if dragging {
            return;
        }

        // Not dragging: hover picks through the latest `ViewFrame` picking index
        // (deterministic nearest-then-smallest-id tie-break lives in vitagene-render).
        let hit = {
            let shared = self.shared.borrow();
            if shared.local_in_bounds(local) {
                shared
                    .frame
                    .as_ref()
                    .and_then(|frame| frame.pick(local))
                    .map(|pick| pick.cell_id)
            } else {
                None
            }
        };
        let changed = {
            let mut shared = self.shared.borrow_mut();
            if shared.hover != hit {
                shared.hover = hit;
                true
            } else {
                false
            }
        };
        if changed {
            cx.notify();
        }
    }

    pub(crate) fn on_viewport_mouse_up_left(
        &mut self,
        event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        if drag.button != MouseButton::Left {
            self.drag = Some(drag);
            return;
        }
        if drag.mode == DragMode::Pan || drag.space_pan || drag.moved {
            return;
        }
        let Some(local) = self.local_point(event.position) else {
            return;
        };
        let hit = {
            let shared = self.shared.borrow();
            if shared.local_in_bounds(local) {
                shared
                    .frame
                    .as_ref()
                    .and_then(|frame| frame.pick(local))
                    .map(|pick| pick.cell_id)
            } else {
                None
            }
        };
        if event.modifiers.control {
            // Ctrl+LMB removes the clicked cell if it is the selected one.
            let selected_id = self
                .shared
                .borrow()
                .selection
                .as_ref()
                .map(SelectionState::cell_id);
            if hit.is_some() && hit == selected_id {
                self.clear_selection_inner(cx);
            }
            return;
        }
        match hit {
            Some(cell_id) => {
                self.select_cell(cell_id);
                self.shared.borrow_mut().hover = Some(cell_id);
                cx.notify();
            }
            None => {
                if self.shared.borrow().selection.is_some() {
                    self.clear_selection_inner(cx);
                }
            }
        }
    }

    pub(crate) fn on_viewport_mouse_up_middle(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        if self
            .drag
            .as_ref()
            .is_some_and(|drag| drag.button == MouseButton::Middle)
        {
            self.drag = None;
        }
    }

    pub(crate) fn on_viewport_mouse_up_out_left(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        if self
            .drag
            .as_ref()
            .is_some_and(|drag| drag.button == MouseButton::Left)
        {
            self.drag = None;
        }
    }

    pub(crate) fn on_viewport_mouse_up_out_middle(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        if self
            .drag
            .as_ref()
            .is_some_and(|drag| drag.button == MouseButton::Middle)
        {
            self.drag = None;
        }
    }

    pub(crate) fn on_viewport_scroll(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Overlays fully own the wheel: nothing over any overlay area (map,
        // panels, chart, header or non-scrollable margins) may zoom the world.
        if self.ui.overlay != Overlay::None || self.pending_close_prompt.is_some() {
            return;
        }
        let Some(local) = self.local_point(event.position) else {
            return;
        };
        let steps = match event.delta {
            ScrollDelta::Lines(delta) => delta.y,
            ScrollDelta::Pixels(delta) => delta.y.as_f32() / 48.0,
        };
        if !steps.is_finite() || steps == 0.0 {
            return;
        }
        let steps = if event.modifiers.control {
            steps * 0.25
        } else {
            steps
        };
        let mut shared = self.shared.borrow_mut();
        let view_size = shared.view_size;
        if !view_size.is_valid() {
            return;
        }
        // Zoom toward the cursor, clamped to the viewport so edge scrolling
        // still anchors sensibly.
        let cursor = Vec2::new(
            local.x.clamp(0.0, view_size.width),
            local.y.clamp(0.0, view_size.height),
        );
        if shared.camera.zoom_by_steps(steps, cursor, view_size) {
            shared.mark_camera_manual();
            drop(shared);
            cx.notify();
        }
    }

    pub(crate) fn on_viewport_pinch(
        &mut self,
        event: &PinchEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ui.overlay != Overlay::None || self.pending_close_prompt.is_some() {
            return;
        }
        let Some(local) = self.local_point(event.position) else {
            return;
        };
        let mut shared = self.shared.borrow_mut();
        let view_size = shared.view_size;
        if !view_size.is_valid() {
            return;
        }
        let factor = (1.0 + event.delta).clamp(0.1, 10.0);
        let cursor = Vec2::new(
            local.x.clamp(0.0, view_size.width),
            local.y.clamp(0.0, view_size.height),
        );
        if shared.camera.zoom_at_screen(cursor, factor, view_size) {
            shared.mark_camera_manual();
            drop(shared);
            cx.notify();
        }
    }
}

#[allow(unused_imports)]
use crate::*;

impl Render for DesktopRuntime {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _a11y_scope = a11y_ui::enter_a11y_render(
            Rc::clone(&self.a11y_focus),
            self.ui.overlay != Overlay::None || self.pending_close_prompt.is_some(),
            a11y_ui::FocusSurface::Main,
            self.overlay_return_focus.as_ref(),
        );
        self.viewport_controls_guide_focus = Some(a11y_ui::a11y_focus_handle(
            cx,
            "viewport-controls-open-guide",
            a11y_ui::ControlKind::Button,
        ));
        self.sync_a11y_overlay_focus(window, cx);
        self.bind_main_window(window, cx);
        self.publish_runtime_global(cx);
        if self.ui.overlay != Overlay::None && self.viewport_controls_open {
            self.viewport_controls_open = false;
        }
        if self.ui.overlay != Overlay::None {
            self.rail_tooltip_hovered = None;
        }
        self.viewport_controls_dismissed_pointer = false;
        let reduced_motion = self.ui.visual.reduced_motion;
        self.shared
            .borrow_mut()
            .vfx
            .set_reduced_motion(reduced_motion);
        self.maybe_restore_detached_editor(cx);
        self.sync_lab_editor(cx);
        self.apply_lab_pending_focus(window, cx);
        let _ = self.apply_pending_fit();
        if self.pending_fit.is_some() {
            self.poll_requested = true;
        }
        // Keep a GPU animation frame loop only while the bridge is active or a
        // one-shot poll (initial frame / command result) was requested. Paused
        // windows schedule no frames and repaint only on input. When the
        // detached editor exists it owns the single pump loop and notifies the
        // shared runtime, which invalidates the main window as an observer.
        let should_schedule = !self.detached_genome_editor_active() && self.should_schedule_frame();
        if should_schedule && !self.frame_scheduled {
            self.frame_scheduled = true;
            cx.on_next_frame(window, |this, _window, cx| {
                this.frame_scheduled = false;
                this.on_animation_frame(cx);
            });
        }

        let metrics = self.metrics();
        window.set_rem_size(px(metrics.rem_size_px()));
        let viewport = window.viewport_size();
        // The world may occupy a fraction of the window when panels are open.
        let previous_view = self.shared.borrow().view_size;
        let available = |outer: f32, inner: f32| {
            if inner > 0.0 { outer.min(inner) } else { outer }
        };
        self.navigation.minimap_layout = minimap_layout(
            available(viewport.width.as_f32(), previous_view.width),
            available(viewport.height.as_f32(), previous_view.height),
            metrics.factor(),
            window.scale_factor(),
            self.ui.visual.reduced_motion,
            self.current_minimap_density().bounds,
        );
        let effective = self
            .ui
            .effective_layout(viewport.width.as_f32(), viewport.height.as_f32());
        self.last_effective = effective;
        if self.panel_drag.is_none() {
            self.sync_ui_session_file();
        }
        let hud = self.hud();
        let overlay = a11y_ui::with_overlay_surface(|| self.overlay_view(window, cx));
        let show_inspector = effective.inspector_width.is_some();

        let mut workspace = div()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .overflow_hidden()
            .child(self.left_rail(window, cx))
            .child(self.center_column(&hud, effective, cx));
        if show_inspector {
            workspace = workspace
                .child(self.inspector_resize_handle(cx))
                .child(self.inspector(&hud, effective, cx));
        }

        let lang = self.ui.language;
        let mut root = div()
            .id("vitagene-root")
            .track_focus(&self.focus_handle)
            .role(gpui::Role::Application)
            .aria_label(tr(lang, "a11y.region.app"))
            .key_context("VitageneLab")
            .capture_key_down(cx.listener(|this, event, _, cx| {
                if this.ui.overlay == Overlay::GenomeLab && this.lab_chrome_key(event, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(Self::on_root_key_down))
            .on_key_up(cx.listener(Self::on_root_key_up))
            .on_mouse_move(cx.listener(Self::on_root_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_root_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_root_mouse_up_out))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .child(self.top_bar(&hud, cx))
            .child(workspace)
            .child(self.status_bar(&hud));
        if let Some(overlay) = overlay {
            root = root.child(overlay);
        }
        if self.detached_genome_editor_active() {
            root = root.child(self.detached_editor_banner(cx));
        } else if self.genome_editor_error.is_some() {
            root = root.child(self.genome_editor_error_banner(cx));
        }
        if let Some(prompt) = self.pending_close_prompt {
            let prompt_overlay =
                a11y_ui::with_overlay_surface(|| self.close_prompt_overlay(prompt, cx));
            root = root.child(prompt_overlay);
        }
        root
    }
}

/// Fills `{}` placeholders in a localized catalog string from left to right.
pub(crate) fn tr_fmt(lang: Language, key: &str, args: &[&str]) -> String {
    let mut out = tr(lang, key);
    for arg in args {
        out = out.replacen("{}", arg, 1);
    }
    out
}

/// Formats an integer with `,` thousands separators.
pub(crate) fn fmt_count(value: usize) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub(crate) fn short_hex(hex: &str, chars: usize) -> String {
    hex.chars().take(chars).collect()
}

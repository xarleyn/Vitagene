#[allow(unused_imports)]
use crate::*;

impl Render for VitageneDesktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = self.apply_pending_fit();
        if self.pending_fit.is_some() {
            self.poll_requested = true;
        }
        // Keep a GPU animation frame loop only while the bridge is active or a
        // one-shot poll (initial frame / command result) was requested. Paused
        // windows schedule no frames and repaint only on input.
        let status = self.bridge.status();
        let should_schedule = status.state == SimState::Running
            || status.state == SimState::Stepping
            || status.pending_any()
            || self.pending_cell_query_retry.is_some()
            || self.has_pending_debug_work()
            || self.checkpoints_has_pending_work()
            || self.timeline_has_pending_work()
            || self.world_browser_has_pending_work()
            || self.ai_activity_has_pending_work()
            || self.v2_has_pending_work()
            || self.gap_banner.is_some()
            || self.navigation.notice.is_some()
            || self.poll_requested;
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
        self.navigation.minimap_layout = minimap_layout(
            viewport.width.as_f32(),
            viewport.height.as_f32(),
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
        let overlay = self.overlay_view(cx);
        let show_inspector = effective.inspector_width.is_some();

        let mut workspace = div()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .overflow_hidden()
            .child(self.left_rail(cx))
            .child(self.center_column(&hud, effective, cx));
        if show_inspector {
            workspace = workspace
                .child(self.inspector_resize_handle(cx))
                .child(self.inspector(&hud, effective, cx));
        }

        let mut root = div()
            .id("vitagene-root")
            .track_focus(&self.focus_handle)
            .key_context("VitageneLab")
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

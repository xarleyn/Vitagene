//! Genome Explorer tab (VIT-137): synchronized Assembly / Raw words /
//! Bit-fields views over the active draft edit buffer.
//!
//! The panel entity lives in the shared `LabEditorState` inside
//! `DesktopRuntime`, so overlay and detached window render the same model and
//! selection state. Patches are applied through the existing viewport
//! document edit path (one undo transaction) and mirrored into the draft edit
//! buffer; the world, `SimBridge`, RNG and `state_hash` are never touched.

#[allow(unused_imports)]
use super::*;

/// Height of the desktop Genome Explorer panel in logical pixels.
pub(crate) const LAB_EXPLORER_HEIGHT_PX: f32 = 560.0;

impl DesktopRuntime {
    pub(crate) fn genome_lab_explorer_tab(&self, _cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let mut body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .gap_2()
            .child(
                Self::lab_section(tr(lang, "lab.explorer"), CYAN)
                    .flex_1()
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "lab.explorer_help")),
                    )
                    .child(
                        div()
                            .id("lab-explorer-panel-frame")
                            .w_full()
                            .flex_1()
                            .min_h(px(LAB_EXPLORER_HEIGHT_PX))
                            .min_w(px(0.0))
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(LINE))
                            .overflow_hidden()
                            .child(self.lab_editor.explorer_panel.clone()),
                    ),
            );
        if self.genome_lab.draft().is_none() {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "lab.no_draft")),
            );
        }
        if let Some(key) = self.lab_editor.notice_key {
            let mut line = tr(lang, key);
            if let Some(detail) = self.lab_editor.notice_detail.as_ref() {
                line = format!("{line} · {detail}");
            }
            let color = if key.ends_with(".failed") {
                AMBER
            } else {
                TEAL
            };
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(color))
                    .child(format!("◇ {line}")),
            );
        }
        body
    }
}

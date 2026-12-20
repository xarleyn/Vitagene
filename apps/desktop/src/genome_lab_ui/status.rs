//! One shared summary and drill-down for both Genome Lab surfaces.
use super::*;

impl DesktopRuntime {
    pub(super) fn toggle_lab_status(&mut self, cx: &mut Context<Self>) {
        self.lab_popup = if self.lab_popup == LabPopup::Status {
            LabPopup::Closed
        } else {
            LabPopup::Status
        };
        cx.notify();
    }

    fn lab_status_message(&self) -> (String, bool) {
        let lang = self.ui.language;
        let lab = &self.genome_lab;
        // File notices expire on edits. Keep the latest save or import failure
        // visible even when there are structural errors in the buffer.
        if let Some(notice) = &self.lab_notice {
            let mut line = tr(lang, notice.message_key);
            if let Some(detail) = &notice.detail {
                line.push_str(&format!(" · {}", crate::i18n::sanitize_display(detail)));
            }
            if let Some(error) = &notice.error {
                line.push_str(&format!(
                    " · {} {}",
                    tr(lang, error.label_key()),
                    crate::i18n::sanitize_display(&error.detail())
                ));
            }
            return (
                line,
                notice.error.is_some()
                    || notice.message_key.contains(".err.")
                    || notice.message_key.ends_with("_failed"),
            );
        }
        if let Some(error) = lab.last_error().or_else(|| lab.validation_error()) {
            return (crate::i18n::sanitize_display(error), true);
        }
        if lab.is_dirty()
            && !self.lab_editor.diagnostics.is_pending()
            && let Some(entry) =
                self.lab_editor.problems.entries().iter().find(|entry| {
                    entry.severity == vitagene_genome_editor::DiagnosticSeverity::Error
                })
        {
            return (
                format!(
                    "{}:{} · {}",
                    entry.line,
                    entry.column,
                    crate::i18n::sanitize_display(&entry.message)
                ),
                true,
            );
        }
        if let Some(key) = self.lab_editor.notice_key {
            let mut text = tr(lang, key);
            if let Some(detail) = self.lab_editor.notice_detail.as_ref() {
                text.push_str(&format!(" · {}", crate::i18n::sanitize_display(detail)));
            }
            return (
                text,
                key.ends_with(".failed")
                    || key.ends_with("_failed")
                    || (key.contains(".format.") && self.lab_editor.notice_detail.is_some()),
            );
        }
        if let Some(key) = self.lab_editor.fold_notice_key {
            return (
                tr_fmt(
                    lang,
                    key,
                    &[&self.lab_editor.folding.folded_count().to_string()],
                ),
                false,
            );
        }
        let key = lab
            .last_message_key()
            .filter(|k| *k != "lab.validated" && !lab.is_dirty())
            .unwrap_or("lab.chrome.status");
        (tr(lang, key), false)
    }

    pub(super) fn lab_workspace_status_slot(
        &self,
        layout: LabWorkspaceLayout,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let lang = self.ui.language;
        let lab = &self.genome_lab;
        let (message, is_error) = self.lab_status_message();
        let draft = if lab.is_dirty() {
            Some(vitagene_genome_lab::DraftState::Editing)
        } else {
            lab.draft_state()
        };
        let (glyph, key, tone) = match draft {
            Some(vitagene_genome_lab::DraftState::Editing) => ("✎", "lab.state.editing", AMBER),
            Some(vitagene_genome_lab::DraftState::Valid) => ("✓", "lab.state.valid", TEAL),
            Some(vitagene_genome_lab::DraftState::Invalid) => ("⚠", "lab.state.invalid", AMBER),
            None => ("—", "lab.chrome.empty_state", MUTED),
        };
        let state = format!("{glyph} {}", tr(lang, key));
        let (count, digest) = lab
            .compiled()
            .filter(|_| !lab.is_dirty())
            .map(|genome| {
                let digest = genome.digest[..5]
                    .iter()
                    .map(|b| format!("{b:02X}"))
                    .collect::<String>();
                (genome.instruction_count().to_string(), digest)
            })
            .unwrap_or_else(|| ("—".to_owned(), "—".to_owned()));
        let info = format!("{} {count} · {digest}", tr(lang, "lab.chrome.count"));
        let saved = tr(
            lang,
            if lab.active_tab().is_dirty() {
                "lab.doc.status_unsaved"
            } else if lab.active_tab().path.is_some() {
                "lab.doc.status_saved"
            } else {
                "lab.doc.path_none"
            },
        );
        let message = if is_error {
            format!("⚠ {message}")
        } else {
            message
        };
        let tooltip = tr_fmt(
            lang,
            "lab.chrome.alt",
            &[&format!("{state} · {info} · {saved} · {message}"), "I"],
        );
        let handle = a11y_ui::a11y_focus_handle(
            cx,
            "lab-status-slot".to_owned(),
            a11y_ui::ControlKind::Button,
        );
        let status = div()
            .id("lab-status-slot")
            .debug_selector(|| "lab-workspace-status-slot".into())
            .flex_none()
            .flex()
            .items_center()
            .gap(px(12.0))
            .w_full()
            .h(px(layout.status_slot_height_px.max(24.0)))
            .min_w(px(0.0))
            .px(px(8.0))
            .overflow_hidden()
            .border_t_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL_ALT))
            .text_size(px(11.0))
            .text_color(rgb(MUTED))
            .cursor_pointer()
            .child(div().flex_none().text_color(rgb(tone)).child(state))
            .child(
                div()
                    .flex_none()
                    .font_family(vitagene_ui_kit::theme::system_mono_family())
                    .child(info),
            )
            .child(div().flex_none().child(saved))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_color(rgb(if is_error { AMBER } else { TEXT }))
                    .child(message),
            )
            .child(if self.lab_popup == LabPopup::Status {
                "▾"
            } else {
                "▴"
            })
            .on_click(cx.listener(|rt, _, _, cx| {
                cx.stop_propagation();
                rt.toggle_lab_status(cx);
            }));
        let status = a11y_ui::a11y_style_control(
            status,
            &handle,
            "lab-status-slot",
            gpui::Role::Button,
            tooltip.clone(),
        )
        .aria_expanded(self.lab_popup == LabPopup::Status);
        attach_tooltip(status, tooltip)
    }

    pub(super) fn lab_status_panel(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let lang = self.ui.language;
        let (message, is_error) = self.lab_status_message();
        div()
            .id("lab-status-details")
            .debug_selector(|| "lab-status-details".into())
            .role(gpui::Role::Region)
            .aria_label(tr(lang, "lab.chrome.status"))
            .absolute()
            .right_0()
            .bottom(px(self
                .ui
                .metrics()
                .scaled(LAB_WORKSPACE_STATUS_SLOT_HEIGHT_PX)
                .max(24.0)))
            .max_h(relative(0.85))
            .w(px(600.0))
            .max_w(relative(1.0))
            .overflow_y_scroll()
            .occlude()
            .p(px(8.0))
            .bg(rgb(PANEL_ALT))
            .shadow_lg()
            .border_1()
            .border_color(rgb(LINE))
            .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(13.0))
                    .text_color(rgb(TEXT))
                    .font_weight(FontWeight::BOLD)
                    .child(tr(lang, "lab.chrome.status"))
                    .child(Self::lab_compact_button(
                        "lab-status-dismiss",
                        tr(lang, "lab.chrome.dismiss"),
                        false,
                        CYAN,
                        cx,
                        |rt, _, cx| rt.toggle_lab_status(cx),
                    )),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(if is_error { AMBER } else { TEXT }))
                    .child(message),
            )
            .child(self.lab_editor_problems_panel(cx))
            .child(self.lab_validation_panel(cx))
            .child(self.lab_inspector_details(lang))
    }
}

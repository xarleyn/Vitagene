#[allow(unused_imports)]
use super::*;

impl DesktopRuntime {
    pub(crate) fn checkpoints_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let availability_badge = match &self.checkpoints.availability {
            crate::sim_bridge::CheckpointSupport::Available { directory } => format!(
                "● {} · {}: {}",
                tr(lang, "checkpoint.available"),
                tr(lang, "checkpoint.repo"),
                sanitize_display(directory)
            ),
            crate::sim_bridge::CheckpointSupport::Unavailable(reason) => format!(
                "◇ {}: {}",
                tr(lang, "checkpoint.unavailable"),
                sanitize_display(reason)
            ),
        };
        let availability_color = if self.checkpoints.is_available() {
            TEAL
        } else {
            AMBER
        };
        let branch_buttons = self
            .checkpoints
            .branches
            .iter()
            .map(|branch| {
                let browsing = self.checkpoints.browse_branch == Some(branch.id);
                let active = self.checkpoints.active_branch == Some(branch.id);
                let name = branch
                    .name
                    .as_deref()
                    .map(sanitize_display)
                    .unwrap_or_else(|| format!("{}…", short_hex(&branch.id.to_hex(), 10)));
                let label = format!(
                    "{} {} {}{}",
                    if browsing { "▸" } else { "·" },
                    name,
                    if active {
                        format!(" [{}]", tr(lang, "checkpoint.branch_active_tag"))
                    } else {
                        String::new()
                    },
                    if branch.forked_from.is_some() {
                        format!(" ({})", tr(lang, "checkpoint.branch_forked"))
                    } else {
                        String::new()
                    }
                );
                let id = branch.id;
                let key = format!("checkpoint-branch-select-{}", branch.id.to_hex());
                let handle = a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Row);
                let focus_for_click = handle.clone();
                let accessible = a11y_ui::accessible_label(&label);
                let button = div()
                    .id(SharedString::from(key.clone()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if browsing { CYAN } else { LINE }))
                    .bg(rgb(if browsing { 0x0E2635 } else { 0x0A131D }))
                    .text_xs()
                    .text_color(rgb(if browsing { CYAN } else { MUTED }))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(0x12283A)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        window.focus(&focus_for_click, cx);
                        this.checkpoints_select_branch_action(id, cx);
                    }))
                    .child(label);
                a11y_ui::a11y_style_control(
                    button,
                    &handle,
                    &key,
                    gpui::Role::ListBoxOption,
                    accessible,
                )
                .aria_selected(browsing)
            })
            .collect::<Vec<_>>();
        let mut body = div()
            .id("checkpoints-content")
            .debug_selector(|| "checkpoints-content".into())
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "checkpoint.subtitle")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(availability_color))
                    .child(availability_badge),
            )
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "◎ {} · {}",
                tr(lang, self.checkpoints.focus.label_key()),
                tr(lang, "checkpoint.hint")
            )));
        if let Some(reason) = self.checkpoints.unavailable_reason() {
            body = body.child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(AMBER))
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!(
                        "◇ {}: {}",
                        tr(lang, "checkpoint.unavailable"),
                        sanitize_display(reason)
                    )),
            );
        }
        body = body
            .child(self.checkpoint_identity_line(lang))
            .child(div().flex().flex_wrap().gap_1().children(branch_buttons));
        if self.checkpoints.is_available()
            && let Some(error) = self.timeline.branches_error.as_ref()
        {
            body = body.child(div().text_xs().text_color(rgb(AMBER)).child(
                crate::timeline::format_query_error(lang, "timeline.source.get_branches", error),
            ));
        }
        body = body
            .child(self.checkpoint_save_section(lang, cx))
            .child(self.checkpoint_job_section(lang, cx))
            .child(self.checkpoint_list_section(lang, cx))
            .child(self.checkpoint_fork_section(lang, cx))
            .child(self.checkpoint_last_action_section(lang));
        if let Some(inspected) = self.checkpoint_inspected_section(lang) {
            body = body.child(inspected);
        }
        let mut card = div()
            .id("checkpoints-overlay")
            .debug_selector(|| "checkpoints-overlay".into())
            .role(gpui::Role::Dialog)
            .aria_label(tr(lang, "checkpoint.title"))
            .w(relative(0.9))
            .max_w(scaled_rem(1320.0))
            .max_h(relative(0.92))
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .overflow_hidden()
            .rounded_md()
            .border_2()
            .border_color(rgb(CYAN))
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "checkpoint.title")),
                    )
                    .child(Self::compact_button(
                        "checkpoints-close",
                        tr(lang, "common.close"),
                        false,
                        AMBER,
                        cx,
                        |this, _window, cx| this.close_overlay(cx),
                    )),
            );
        if let Some(hint) = self.checkpoint_action_hint(lang) {
            card = card.child(hint);
        }
        if let Some(error) = &self.checkpoints.last_error {
            let message = error.display(lang);
            let diagnostic = error.diagnostic();
            let show_detail = self.ui.visual.dev_mode && !message.contains(&diagnostic);
            let mut alert = div()
                .id("checkpoint-error")
                .debug_selector(|| "checkpoint-error".into())
                .role(gpui::Role::Alert)
                .aria_label(message.clone())
                .aria_description(diagnostic.clone())
                .flex_none()
                .max_h(scaled_rem(112.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_sm()
                .border_1()
                .border_color(rgb(AMBER))
                .text_xs()
                .text_color(rgb(AMBER))
                .child(div().flex_none().child(message));
            if show_detail {
                alert = alert.child(
                    div()
                        .id("checkpoint-diagnostic")
                        .flex_none()
                        .debug_selector(|| "checkpoint-diagnostic".into())
                        .child(diagnostic),
                );
            }
            if error.is_stale_cursor() {
                alert = alert.child(Self::compact_button(
                    "checkpoint-error-refresh",
                    tr(lang, "checkpoint.refresh"),
                    false,
                    AMBER,
                    cx,
                    |this, _window, cx| this.checkpoints_refresh_action(cx),
                ));
            }
            card = card.child(alert);
        }
        self.modal_backdrop(cx, card.child(body), |this, cx| this.close_overlay(cx))
    }
}

pub(super) fn unexpected_error(detail: String) -> SimErrorV1 {
    SimErrorV1 {
        code: SimErrorCode::Internal,
        retryable: false,
        detail,
    }
}

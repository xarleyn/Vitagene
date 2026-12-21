use super::*;
use crate::i18n::{sanitize_display, tr_fmt};

pub(super) fn stack() -> Div {
    div().flex().flex_col().min_w_0().gap_2()
}

pub(super) fn row() -> Div {
    div().flex().flex_wrap().min_w_0().items_center().gap_2()
}

pub(super) fn band() -> Div {
    stack()
        .p_3()
        .border_1()
        .border_color(rgb(LINE))
        .bg(rgb(PANEL_ALT))
        .rounded_md()
}

pub(super) fn text(label: impl Into<SharedString>, color: u32) -> Div {
    div()
        .text_xs()
        .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
        .text_color(rgb(color))
        .child(label.into())
}

pub(super) fn heading(label: impl Into<SharedString>) -> Div {
    div()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT))
        .child(label.into())
}

fn network_label(raw: &str) -> String {
    sanitize_display(raw).chars().take(256).collect()
}

fn mode(mode: LanMode) -> (&'static str, u32) {
    match mode {
        LanMode::Off => ("nexus.mode.off", MUTED),
        LanMode::Hosting => ("nexus.mode.host", TEAL),
        LanMode::Searching => ("nexus.mode.search", CYAN),
        LanMode::Connecting => ("nexus.mode.connect", AMBER),
        LanMode::Working => ("nexus.mode.worker", TEAL),
    }
}

impl DesktopRuntime {
    fn nexus_start(&self, wide: bool, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let choices = [
            (
                "nexus-host",
                "nexus.host.title",
                "nexus.host.detail",
                "nexus.host.button",
                LanAction::Host,
                CYAN,
            ),
            (
                "nexus-search",
                "nexus.search.title",
                "nexus.search.detail",
                "nexus.search.button",
                LanAction::Search,
                TEAL,
            ),
        ];
        let options = choices
            .into_iter()
            .map(|(id, title, detail, label, action, color)| {
                band()
                    .when(wide, |d| d.flex_1())
                    .child(heading(tr(lang, title)))
                    .child(text(tr(lang, detail), TEXT).flex_grow(1.0))
                    .child(Self::pill_button(
                        id,
                        tr(lang, label),
                        true,
                        color,
                        cx,
                        move |this, _, cx| this.network_command(action.clone(), cx),
                    ))
            });
        stack().child(heading(tr(lang, "nexus.start"))).child(
            div()
                .flex()
                .gap_3()
                .when(!wide, |d| d.flex_col())
                .children(options),
        )
    }

    fn nexus_field(&self, field: &'static str, window: &Window, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let form = &self.nexus.form;
        let (label, value, accessible, action, button) = if field == ADDRESS {
            (
                tr(lang, "nexus.address"),
                form.address.clone(),
                form.address.clone(),
                "nexus-probe",
                "nexus.probe",
            )
        } else {
            let entered = tr_fmt(lang, "nexus.entered", &[&form.code.len().to_string()]);
            (
                tr(lang, "nexus.code"),
                "●".repeat(form.code.len()),
                entered,
                "nexus-join",
                "nexus.join",
            )
        };
        let handle = a11y_ui::a11y_focus_handle(cx, field, a11y_ui::ControlKind::TextInput);
        let focus = handle.clone();
        let selected = handle.is_focused(window) && form.select_all == Some(field);
        let shown = if handle.is_focused(window) && !selected {
            format!("{value}│")
        } else if value.is_empty() {
            if field == ADDRESS {
                format!("192.168.1.5:{}", vitagene_lan::DISCOVERY_PORT)
            } else {
                "○ ○ ○ ○  ○ ○ ○ ○".into()
            }
        } else {
            value
        };
        let input = div()
            .id(field)
            .debug_selector(move || field.into())
            .min_h(scaled_rem(32.0))
            .min_w_0()
            .flex_1()
            .flex()
            .items_center()
            .px_2()
            .cursor_text()
            .rounded_sm()
            .border_1()
            .border_color(rgb(MUTED))
            .bg(rgb(BG))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                window.focus(&focus, cx);
                this.nexus.form.select_all = Some(field);
                cx.notify();
            }))
            .child(
                text(shown, if accessible.is_empty() { MUTED } else { TEXT })
                    .min_w_0()
                    .truncate()
                    .when(selected, |d| d.bg(rgb(CYAN)).text_color(rgb(BG))),
            );
        let input = a11y_ui::a11y_style_control(
            input,
            &handle,
            field,
            gpui::Role::TextInput,
            label.clone(),
        )
        .aria_value(accessible);
        stack()
            .child(text(label, TEXT))
            .child(row().child(input).child(Self::pill_button(
                action,
                tr(lang, button),
                true,
                CYAN,
                cx,
                move |this, _, cx| this.submit_nexus(field, cx),
            )))
    }

    fn nexus_search(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let form = &self.nexus.form;
        let hosts = &self.nexus.snapshot.servers;
        let mut results = stack().child(heading(tr(lang, "nexus.discovery")));
        if hosts.is_empty() {
            results = results.child(text(tr(lang, "nexus.no_hosts"), MUTED));
        }
        for server in hosts {
            let label = format!(
                "{} · {}",
                network_label(&server.name),
                network_label(&server.address)
            );
            let candidate = server.clone();
            let key = format!("nexus-server-{}", server.address);
            let handle = a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Row);
            let selected = form.is_selected(server);
            let button = div()
                .id(SharedString::from(key.clone()))
                .cursor_pointer()
                .min_h(scaled_rem(36.0))
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_2()
                .border_1()
                .border_color(rgb(if selected { TEAL } else { MUTED }))
                .rounded_sm()
                .bg(rgb(PANEL))
                .hover(|d| d.border_color(rgb(CYAN)))
                .child(text(if selected { "✓" } else { "○" }, TEAL))
                .child(text(label.clone(), TEXT).min_w_0())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.nexus.form.select(candidate.clone());
                    this.nexus.focus = Some(CODE);
                    cx.notify();
                }));
            results = results.child(
                a11y_ui::a11y_style_control(button, &handle, &key, gpui::Role::Button, label)
                    .aria_toggled(a11y_ui::toggled(selected)),
            );
        }
        let mut pane = band().child(results);
        if self.nexus.form.selected.is_some() {
            pane = pane
                .child(text(tr(lang, "nexus.verify"), AMBER))
                .child(self.nexus_field(CODE, window, cx));
        }
        pane.child(self.nexus_field(ADDRESS, window, cx))
    }

    fn nexus_host_info(&self) -> Div {
        let lang = self.ui.language;
        let data = &self.nexus.snapshot;
        if data.code.is_empty() {
            return band().child(text(tr(lang, "nexus.host.wait"), MUTED));
        }
        let code = stack()
            .child(text(tr(lang, "nexus.host.code"), MUTED))
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(CYAN))
                    .child(data.code.clone()),
            );
        let address = stack()
            .child(text(tr(lang, "nexus.host.address"), MUTED))
            .child(heading(network_label(&data.address)));
        band()
            .child(row().gap_4().child(code).child(address))
            .child(text(tr(lang, "nexus.callout"), TEXT))
    }

    pub(crate) fn nexus_overlay(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let data = &self.nexus.snapshot;
        let (mode_key, color) = mode(data.mode);
        let viewport = window.viewport_size();
        let scale = self.metrics().factor();
        let logical_size = gpui::size(
            viewport.width.as_f32() / scale,
            viewport.height.as_f32() / scale,
        );
        let title = tr(lang, "nexus.title");
        let stop_key = match data.mode {
            _ if data.expanding => None,
            LanMode::Off => None,
            LanMode::Hosting => Some("nexus.stop.host"),
            LanMode::Searching => Some("nexus.stop.search"),
            _ => Some("nexus.stop.join"),
        };
        let mut header = row()
            .flex_none()
            .child(heading(title.clone()))
            .child(text(tr(lang, mode_key), color).flex_grow(1.0));
        if let Some(key) = stop_key {
            header = header.child(Self::compact_button(
                "nexus-stop",
                tr(lang, key),
                true,
                AMBER,
                cx,
                |this, _, cx| this.network_command(LanAction::Stop, cx),
            ));
        }
        header = header.child(Self::compact_button(
            "nexus-close",
            tr(lang, "common.close"),
            false,
            TEXT,
            cx,
            |this, _, cx| this.close_overlay(cx),
        ));
        let mut body = stack().gap_3().flex_none();
        if !data.status.is_empty() {
            body = body.child(text(network_label(&data.status), TEXT));
        }
        for (index, msg) in [
            data.error.as_deref().map(network_label),
            data.expansion_error.as_deref().map(network_label),
            self.nexus.form.notice.map(|key| tr(lang, key)),
        ]
        .into_iter()
        .flatten()
        .enumerate()
        {
            body = body.child(
                text(format!("! {msg}"), AMBER)
                    .id(("nexus-alert", index))
                    .role(gpui::Role::Alert)
                    .aria_label(msg),
            );
        }
        match data.mode {
            LanMode::Off => body = body.child(self.nexus_start(logical_size.width >= 640.0, cx)),
            LanMode::Searching => body = body.child(self.nexus_search(window, cx)),
            LanMode::Connecting => body = body.child(text(tr(lang, "nexus.pending"), CYAN)),
            LanMode::Hosting | LanMode::Working => {
                if data.mode == LanMode::Hosting {
                    body = body
                        .child(self.nexus_host_info())
                        .child(self.nexus_expansion(cx));
                }
                body = body.child(work::telemetry(
                    data,
                    logical_size,
                    lang,
                    self.nexus.inspected,
                    cx,
                ));
            }
        }
        let card = stack()
            .id("nexus-overlay")
            .debug_selector(|| "nexus-overlay".into())
            .role(gpui::Role::Dialog)
            .aria_label(title)
            .w(relative(0.94))
            .max_w(scaled_rem(960.0))
            .max_h(relative(0.92))
            .overflow_hidden()
            .rounded_md()
            .border_1()
            .border_color(rgb(CYAN))
            .bg(rgb(PANEL))
            .p_3()
            .gap_3()
            .child(header)
            .child(
                div()
                    .id("nexus-scroll")
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .child(body.child(text(tr(lang, "nexus.trust"), MUTED))),
            );
        self.modal_backdrop(cx, card, |this, cx| this.close_overlay(cx))
    }
}

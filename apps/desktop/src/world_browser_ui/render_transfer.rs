#[allow(unused_imports)]
use super::*;

impl DesktopRuntime {
    // ------------------------------------------------------------------
    // Transfer tab (staged VGS preview, apply unavailable)
    // ------------------------------------------------------------------
    pub(super) fn wb_transfer_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let state = &self.world_browser;
        let mut body = div().flex().flex_col().gap_2();
        body = body.child(Self::wb_notice_box(&[
            tr(lang, "wb.transfer.preview_only"),
            tr(lang, "wb.transfer.apply_unavailable"),
        ]));

        // Import preview card.
        let mut import_children: Vec<Div> = Vec::new();
        let import_input = div()
            .flex()
            .items_center()
            .gap_2()
            .p_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(self.wb_focus_border(WorldBrowserFocus::ImportPath)))
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "wb.transfer.import_path")),
            )
            .child(
                div()
                    .min_w(px(0.0))
                    .flex_1()
                    .text_xs()
                    .text_color(rgb(TEXT))
                    .child(if state.import_path.is_empty() {
                        tr(lang, "wb.transfer.import_path_placeholder")
                    } else {
                        sanitize_display(&state.import_path)
                    }),
            );
        import_children.push(import_input);
        let policy_box = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .p_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(self.wb_focus_border(WorldBrowserFocus::ImportPolicy)))
            .child(Self::compact_button(
                "wb-import-cycle-collision",
                format!(
                    "{}: {}",
                    tr(lang, "wb.transfer.collision_policy"),
                    collision_policy_label(lang, state.import_collision_policy)
                ),
                false,
                CYAN,
                cx,
                |this, _window, cx| this.world_browser_cycle_import_policy_action(true, cx),
            ))
            .child(Self::compact_button(
                "wb-import-cycle-head",
                format!(
                    "{}: {}",
                    tr(lang, "wb.transfer.head_policy"),
                    head_policy_label(lang, state.import_head_policy)
                ),
                false,
                CYAN,
                cx,
                |this, _window, cx| this.world_browser_cycle_head_policy_action(cx),
            ))
            .child(Self::compact_button(
                "wb-import-preview",
                tr(lang, "wb.transfer.import_preview"),
                false,
                TEAL,
                cx,
                |this, _window, cx| this.world_browser_preview_import_action(cx),
            ));
        import_children.push(policy_box);
        import_children.push(Self::wb_state_line(lang, state.import_preview_state));
        if let Some(error) = &state.import_preview_error {
            import_children.push(self.wb_error_box(
                lang,
                WbQueryKind::VgsImportPreview.label_key(),
                error,
                cx,
            ));
        }
        let import_view = state.import_preview_view(lang);
        for line in &import_view.lines {
            import_children.push(Self::wb_detail_line(line));
        }
        for issue in &import_view.issues {
            import_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(sanitize_display(issue)),
            );
        }
        import_children.push(div().text_xs().text_color(rgb(AMBER)).child(
            if import_view.has_preview && !import_view.apply_available {
                tr(lang, "wb.transfer.apply_unavailable_detail")
            } else {
                tr(lang, "wb.transfer.import_hint")
            },
        ));
        body = body.child(Self::wb_card(
            tr(lang, "wb.transfer.import_title"),
            import_children,
        ));

        // Export preview card.
        let mut export_children: Vec<Div> = Vec::new();
        let export_input = div()
            .flex()
            .items_center()
            .gap_2()
            .p_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(self.wb_focus_border(WorldBrowserFocus::ExportPath)))
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "wb.transfer.export_path")),
            )
            .child(
                div()
                    .min_w(px(0.0))
                    .flex_1()
                    .text_xs()
                    .text_color(rgb(TEXT))
                    .child(if state.export_path.is_empty() {
                        tr(lang, "wb.transfer.export_path_placeholder")
                    } else {
                        sanitize_display(&state.export_path)
                    }),
            );
        export_children.push(export_input);
        let selected_cp_line = match state.selected_checkpoint {
            Some(id) => format!(
                "{}: {}…",
                tr(lang, "wb.transfer.export_root"),
                short_hex(&id.to_hex(), 16)
            ),
            None => tr(lang, "wb.transfer.export_select_checkpoint"),
        };
        export_children.push(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(selected_cp_line),
        );
        export_children.push(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(Self::compact_button(
                    "wb-export-preview",
                    tr(lang, "wb.transfer.export_preview"),
                    false,
                    TEAL,
                    cx,
                    |this, _window, cx| this.world_browser_preview_export_action(cx),
                )),
        );
        export_children.push(Self::wb_state_line(lang, state.export_preview_state));
        if let Some(error) = &state.export_preview_error {
            export_children.push(self.wb_error_box(
                lang,
                WbQueryKind::VgsExportPreview.label_key(),
                error,
                cx,
            ));
        }
        let export_view = state.export_preview_view(lang);
        for line in &export_view.lines {
            export_children.push(Self::wb_detail_line(line));
        }
        for issue in &export_view.issues {
            export_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(sanitize_display(issue)),
            );
        }
        export_children.push(div().text_xs().text_color(rgb(AMBER)).child(
            if export_view.has_preview && !export_view.apply_available {
                tr(lang, "wb.transfer.apply_unavailable_detail")
            } else {
                tr(lang, "wb.transfer.export_hint")
            },
        ));
        body = body.child(Self::wb_card(
            tr(lang, "wb.transfer.export_title"),
            export_children,
        ));
        body
    }

    pub(crate) fn world_browser_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let state = &self.world_browser;
        let status = self.bridge.status();
        let context_line = format!(
            "world={} · branch={} · epoch={} · tick {} · rev {} · state={}",
            state
                .active_world
                .map(|id| format!("{}…", short_hex(&id.to_hex(), 12)))
                .unwrap_or_else(|| "—".to_owned()),
            state
                .active_branch
                .map(|id| format!("{}…", short_hex(&id.to_hex(), 12)))
                .unwrap_or_else(|| "—".to_owned()),
            state
                .active_epoch
                .map(|epoch| epoch.to_string())
                .unwrap_or_else(|| "—".to_owned()),
            status.tick,
            status.revision,
            status.state_label(),
        );
        let tabs = WorldBrowserTab::ALL
            .into_iter()
            .map(|tab| {
                let active = state.tab == tab;
                Self::compact_button(
                    match tab {
                        WorldBrowserTab::Catalog => "wb-tab-catalog",
                        WorldBrowserTab::Lineage => "wb-tab-lineage",
                        WorldBrowserTab::Species => "wb-tab-species",
                        WorldBrowserTab::Transfer => "wb-tab-transfer",
                    },
                    format!(
                        "{} {} · {}",
                        if active { "▸" } else { "·" },
                        tr(lang, tab.label_key()),
                        tab.index() + 1
                    ),
                    active,
                    CYAN,
                    cx,
                    move |this, _window, cx| {
                        this.world_browser.tab = tab;
                        cx.notify();
                    },
                )
            })
            .collect::<Vec<_>>();
        let content = match state.tab {
            WorldBrowserTab::Catalog => self.wb_catalog_section(lang, cx),
            WorldBrowserTab::Lineage => self.wb_lineage_section(lang, cx),
            WorldBrowserTab::Species => self.wb_species_section(lang, cx),
            WorldBrowserTab::Transfer => self.wb_transfer_section(lang, cx),
        };
        let card = div()
            .id("world-browser-overlay")
            .role(gpui::Role::Dialog)
            .aria_label(tr(lang, "wb.title"))
            .w(relative(0.92))
            .max_w(scaled_rem(1480.0))
            .max_h(scaled_rem(920.0))
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .overflow_y_scroll()
            .rounded_md()
            .border_2()
            .border_color(rgb(CYAN))
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(CYAN))
                                    .child(tr(lang, "wb.title")),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(tr(lang, "wb.subtitle")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(Self::compact_button(
                                "wb-refresh",
                                tr(lang, "wb.refresh"),
                                false,
                                CYAN,
                                cx,
                                |this, _window, cx| this.world_browser_refresh_action(cx),
                            ))
                            .child(Self::compact_button(
                                "wb-close",
                                tr(lang, "common.close"),
                                false,
                                AMBER,
                                cx,
                                |this, _window, cx| this.close_overlay(cx),
                            )),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(sanitize_display(&context_line)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "wb.protocol_badge")),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .children(tabs),
            )
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "◎ {} · {}",
                tr(lang, state.focus.label_key()),
                tr(lang, "wb.hint")
            )))
            .child(content);
        self.modal_backdrop(cx, card, |this, cx| this.close_overlay(cx))
    }
}

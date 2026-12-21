#[allow(unused_imports)]
use crate::*;

impl DesktopRuntime {
    fn inspector_world_summary(&self, hud: &Hud) -> Div {
        let lang = self.ui.language;
        let source = Self::source_visual_for_mode(lang, false, &hud.status);
        let mut summary = div().flex().flex_col().gap_1().flex_none().child(
            div()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(CYAN))
                .child(tr(lang, "inspector.world_title")),
        );
        if let Some(frame) = &self.frames.current_frame {
            summary = summary.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .text_sm()
                    .text_color(rgb(TEXT))
                    .child(tr_fmt(
                        lang,
                        "inspector.world_counts",
                        &[&fmt_count(hud.total_cells), &fmt_count(hud.total_bonds)],
                    )),
            );
            if let Some(config) = self.bridge.world_configuration(frame) {
                summary = summary.child(Self::metric_row(
                    tr(lang, "inspector.world_rate"),
                    tr_fmt(lang, "inspector.hz", &[&config.cadence.base_hz.to_string()]),
                ));
                // Only a matching configuration can distinguish an inactive
                // profile from a missing report or a frame still in transit.
                if matches!(config.ruleset_version, 1..=3) {
                    summary = summary.child(
                        div()
                            .debug_selector(|| "gas-off".into())
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "gas.off")),
                    );
                }
            }
        }
        summary.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(rgb(source.color))
                .child(source.glyph)
                .child(source.text),
        )
    }

    pub(crate) fn inspector(
        &self,
        hud: &Hud,
        effective: EffectiveLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.ui.language;
        let dev_mode = self.ui.visual.dev_mode;
        let focus_ring_visible = self.ui.focus.focused() == FocusRegion::Inspector;
        let mut panel = div()
            .id("inspector-panel")
            .role(gpui::Role::Complementary)
            .aria_label(tr(lang, "a11y.region.inspector"))
            .w(px(effective.inspector_width.unwrap_or_default()))
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .min_h_0()
            .overflow_hidden()
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(if focus_ring_visible { CYAN } else { LINE }));

        let notices = self.inspector_critical_notices(hud);
        if !notices.is_empty() {
            let mut notice_column = div()
                .id("inspector-notices")
                .flex_none()
                .max_h(px(88.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_1()
                .role(gpui::Role::Alert);
            for notice in notices {
                notice_column = notice_column.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(rgb(AMBER))
                        .child(notice),
                );
            }
            panel = panel.child(notice_column);
        }
        let mut content = div()
            .id(if hud.selected.is_some() {
                "inspector-cell-scroll"
            } else {
                "inspector-world-scroll"
            })
            .debug_selector(|| "inspector-body".into())
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .overflow_y_scroll();
        if let Some(view) = &hud.selected {
            panel = panel.child(self.inspector_passport(hud, view, cx));
        } else {
            let (empty_title_key, empty_detail_key) = if !hud.has_frame {
                if dev_mode {
                    ("inspector.no_frame_title", "inspector.no_frame_body")
                } else {
                    (
                        "inspector.no_frame_title_game",
                        "inspector.no_frame_body_game",
                    )
                }
            } else if hud.total_cells == 0 {
                if dev_mode {
                    ("inspector.empty_world_title", "inspector.empty_world_body")
                } else {
                    (
                        "inspector.empty_world_title_game",
                        "inspector.empty_world_body_game",
                    )
                }
            } else {
                ("inspector.world", "inspector.world_hint")
            };
            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child(tr(lang, empty_title_key)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, empty_detail_key)),
                    ),
            );
        }

        if hud.selected.is_none() {
            content = content.child(self.inspector_world_summary(hud));
        }
        let mut sections = Vec::with_capacity(InspectorSection::COUNT);
        if let Some(report) = self.frames.gas_report.as_deref() {
            let section = InspectorSection::GasCycle;
            let gas = if self.ui.is_inspector_section_collapsed(section) {
                div()
            } else {
                self.gas_inspector(hud, report, cx)
            };
            sections.push((
                section,
                self.inspector_section_with_body(section, String::new(), gas, cx),
            ));
        }
        if let Some(view) = &hud.selected {
            sections.extend(self.inspector_selected(hud, view, cx));
        }
        if hud.selected.is_some() && dev_mode {
            if !self.ui.layout.is_collapsed(PanelId::LiveDebugger) {
                sections.push((
                    InspectorSection::LiveDebugger,
                    self.inspector_live_debugger_section(hud, cx),
                ));
            }
            if self.show_unavailable_inspector_section() {
                sections.push((
                    InspectorSection::Unavailable,
                    self.inspector_unavailable_section(hud, cx),
                ));
            }
        }
        panel = panel.child(self.inspector_section_toolbar(cx));
        if !self.ui.layout.is_collapsed(PanelId::VisualEncoding) {
            sections.extend([
                (
                    InspectorSection::VisualEncoding,
                    self.inspector_visual_encoding_section(hud, cx),
                ),
                (
                    InspectorSection::FieldOverlays,
                    self.inspector_field_overlays_section(hud, cx),
                ),
                (
                    InspectorSection::Bonds,
                    self.inspector_bonds_section(hud, cx),
                ),
            ]);
        }

        let camera_body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(Self::metric_row(
                        tr(lang, "inspector.zoom"),
                        format!("{:.2}×", hud.zoom),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "inspector.center"),
                        format!("x {:+.1} · y {:+.1}", hud.center.x, hud.center.y),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "inspector.viewport"),
                        format!("{:.0} × {:.0} px", hud.view_w, hud.view_h),
                    ))
                    .when(dev_mode, |camera| {
                        camera.child(Self::metric_row(
                            tr(lang, "inspector.alpha"),
                            format!("{:.2}", hud.alpha),
                        ))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(Self::pill_button(
                        "fit-view",
                        tr(lang, "inspector.fit_world"),
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.fit_world_to_bounds(cx),
                    ))
                    .child(Self::pill_button(
                        "reset-zoom",
                        tr(lang, "inspector.reset_zoom"),
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.reset_zoom(cx),
                    ))
                    .child(Self::pill_button(
                        "go-to-cell-button",
                        tr(lang, "inspector.go_to_cell"),
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.open_go_to_cell_prompt(cx),
                    ))
                    .child(Self::pill_button(
                        "minimap-toggle-button",
                        tr(lang, "inspector.minimap_toggle"),
                        self.ui.minimap_visible,
                        CYAN,
                        cx,
                        |this, _window, cx| this.toggle_minimap(cx),
                    )),
            );
        let camera_summary = self.inspector_section_summary(hud, InspectorSection::Camera);
        sections.push((
            InspectorSection::Camera,
            self.inspector_section_with_body(
                InspectorSection::Camera,
                camera_summary,
                camera_body,
                cx,
            ),
        ));

        let status = &hud.status;
        let synthetic = Self::is_synthetic_source(status);
        let source_color = if synthetic { AMBER } else { TEAL };
        let source_description = tr(
            lang,
            if synthetic {
                "framesource.desc.synthetic"
            } else {
                "framesource.desc.real"
            },
        );
        let frame_source_body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_xs().text_color(rgb(source_color)).child(tr(
                lang,
                if synthetic {
                    "framesource.title.synthetic"
                } else {
                    "framesource.title.real"
                },
            )))
            .child(Self::metric_row(
                tr(lang, "framesource.source"),
                self.bridge.source_label(),
            ))
            .child(Self::metric_row(
                tr(lang, "framesource.live_cells"),
                fmt_count(
                    self.frames
                        .current_frame
                        .as_ref()
                        .map(|f| f.summary.cell_count as usize)
                        .unwrap_or(0),
                ),
            ))
            .child(Self::metric_row(
                tr(lang, "framesource.subscription"),
                status
                    .subscription
                    .map(|sub| {
                        tr_fmt(
                            lang,
                            "framesource.subscription_value",
                            &[
                                &sub.subscription_id.as_u64().to_string(),
                                &sub.max_rate_hz.to_string(),
                                sub.frame_kind.name(),
                            ],
                        )
                    })
                    .unwrap_or_else(|| tr(lang, "framesource.pending")),
            ))
            .child(Self::metric_row(
                tr(lang, "framesource.query_replies"),
                tr_fmt(
                    lang,
                    "framesource.in_flight",
                    &[&usize::from(self.pending_cell_query.is_some()).to_string()],
                ),
            ))
            .child(
                div()
                    .text_xs()
                    .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                    .text_color(rgb(MUTED))
                    .child(source_description),
            );
        if dev_mode {
            let frame_source_summary =
                self.inspector_section_summary(hud, InspectorSection::FrameSource);
            sections.push((
                InspectorSection::FrameSource,
                self.inspector_section_with_body(
                    InspectorSection::FrameSource,
                    frame_source_summary,
                    frame_source_body,
                    cx,
                ),
            ));
        }

        sections.sort_by_key(|(id, _)| self.ui.inspector_sections.rank(*id));
        for (id, section) in sections {
            content = content.child(self.inspector_drop_target(id, section, cx));
        }

        panel.child(content)
    }

    pub(crate) fn status_bar(&self, hud: &Hud) -> impl IntoElement {
        let lang = self.ui.language;
        let status = &hud.status;
        let dev_mode = self.ui.visual.dev_mode;
        let running = status.state == SimState::Running;
        let state_visual = Self::state_visual_for(lang, status);
        let state_color = state_visual.color;
        let state_glyph = state_visual.glyph;
        let source_visual = Self::source_visual_for_mode(lang, dev_mode, status);
        let fps_text = if running && self.stats.fps > 0.0 {
            tr_fmt(lang, "statusbar.fps", &[&format!("{:.1}", self.stats.fps)])
        } else {
            tr(lang, "statusbar.idle")
        };
        let frame_id = status
            .last_frame_id
            .map(|id| format!("#{id}"))
            .unwrap_or_else(|| "—".to_string());
        let right_text = if dev_mode {
            tr_fmt(
                lang,
                "statusbar.right",
                &[
                    &status.tick.to_string(),
                    &frame_id,
                    &DEFAULT_FRAME_RATE_HZ.to_string(),
                    &fps_text,
                    &status.frame_gap_count.to_string(),
                    &status.coalesced_frames.to_string(),
                    &status.stale_frames.to_string(),
                    &status.frames_delivered.to_string(),
                    &fmt_count(hud.total_cells),
                    &fmt_count(hud.visible),
                    &fmt_count(hud.total_bonds),
                    &fmt_count(hud.near),
                    &fmt_count(hud.mid),
                    &fmt_count(hud.far),
                    &format!("{:.2}", self.stats.viewport_cpu_ms),
                ],
            )
        } else {
            tr_fmt(
                lang,
                "statusbar.right_game",
                &[
                    &status.tick.to_string(),
                    &fmt_count(hud.total_cells),
                    &fmt_count(hud.total_bonds),
                    &fps_text,
                ],
            )
        };
        let telemetry = div()
            .id("statusbar-telemetry")
            .debug_selector(|| "statusbar-telemetry".to_string())
            .role(gpui::Role::Group)
            .aria_label(right_text.clone())
            .flex()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(rgb(TEXT))
            .min_w_0()
            .flex_1()
            .justify_end()
            .overflow_hidden()
            .child(div().min_w_0().truncate().child(right_text.clone()));
        let telemetry = attach_tooltip(telemetry, right_text.clone());
        let focus = self.focus_indicator();
        let metrics = self.metrics();
        let live_announcement = self.a11y_live_status_text(lang, status, hud.gap_banner.as_deref());
        let live_region = a11y_ui::with_a11y_extra(
            div()
                .id("a11y-live-status")
                .role(gpui::Role::Status)
                .accessibility_id("a11y-live-status")
                .aria_label(live_announcement)
                .w(px(1.0))
                .h(px(1.0))
                .overflow_hidden(),
            a11y_ui::A11yExtra::live_polite(),
        );
        let layout_mode = tr(
            lang,
            if self.last_effective.compact {
                "layout.mode.compact"
            } else {
                "layout.mode.standard"
            },
        );
        let layout_label = format!(
            "{} {}% · {} {}",
            tr(lang, "settings.scale"),
            metrics.percent(),
            tr(lang, "layout.mode.label"),
            layout_mode
        );
        let compact = self.last_effective.compact;
        div()
            .id("status-bar")
            .debug_selector(|| "status-bar".to_string())
            .role(gpui::Role::Region)
            .aria_label(tr(lang, "a11y.region.status_bar"))
            .h(px(metrics.status_bar_height()))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .px_4()
            .bg(rgb(PANEL_ALT))
            .border_t_1()
            .border_color(rgb(LINE))
            .text_xs()
            .text_color(rgb(MUTED))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .max_w(relative(0.56))
                    .overflow_hidden()
                    .child(
                        div()
                            .id("statusbar-state")
                            .flex_none()
                            .role(gpui::Role::Group)
                            .aria_label(format!("{} {}", state_glyph, state_visual.label))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(state_color))
                                    .child(state_glyph),
                            )
                            .child(
                                div()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(state_color))
                                    .child(state_visual.label.clone()),
                            ),
                    )
                    .child(
                        vitagene_ui_kit::TruncatedText::new(
                            "statusbar-source",
                            if dev_mode {
                                tr_fmt(
                                    lang,
                                    "statusbar.source",
                                    &[
                                        source_visual.glyph,
                                        &source_visual.text,
                                        &if Self::is_synthetic_source(status) {
                                            tr(lang, "statusbar.fallback")
                                        } else {
                                            String::new()
                                        },
                                    ],
                                )
                            } else {
                                tr_fmt(
                                    lang,
                                    "statusbar.source_game",
                                    &[source_visual.glyph, &source_visual.text],
                                )
                            },
                        )
                        .text_xs()
                        .text_color(rgb(source_visual.color)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px_2()
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(focus.color))
                            .text_color(rgb(focus.color))
                            .child(format!(
                                "◎ {} {}",
                                tr(self.ui.language, focus.region.label_key()),
                                self.ui.language.code().to_ascii_uppercase()
                            )),
                    )
                    .child(
                        vitagene_ui_kit::TruncatedText::new(
                            "statusbar-layout",
                            if compact {
                                format!("{}%", metrics.percent())
                            } else {
                                layout_label.clone()
                            },
                        )
                        .tooltip_text(layout_label)
                        .when(compact, |indicator| indicator.flex_none())
                        .text_xs()
                        .px_2()
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(LINE))
                        .text_color(rgb(TEXT)),
                    ),
            )
            .child(telemetry)
            .child(live_region)
    }

    pub(crate) fn focus_indicator(&self) -> FocusIndicator {
        self.ui.focus.indicator()
    }
}

#[allow(unused_imports)]
use crate::*;

impl VitageneDesktop {
    pub(crate) fn inspector(
        &self,
        hud: &Hud,
        effective: EffectiveLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.ui.language;
        let focus_ring_visible = self.ui.focus.focused() == FocusRegion::Inspector;
        let mut panel = div()
            .id("inspector-panel")
            .w(px(effective.inspector_width.unwrap_or_default()))
            .flex_none()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .overflow_y_scroll()
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(if focus_ring_visible { CYAN } else { LINE }));

        if let Some(view) = &hud.selected {
            panel = panel.child(self.inspector_selected(hud, view, cx));
        } else {
            let (empty_title_key, empty_detail_key) = if !hud.has_frame {
                ("inspector.no_frame_title", "inspector.no_frame_body")
            } else if hud.total_cells == 0 {
                ("inspector.empty_world_title", "inspector.empty_world_body")
            } else {
                (
                    "inspector.no_selection_title",
                    "inspector.no_selection_body",
                )
            };
            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "panel.inspector")),
                    )
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(TEXT))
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

        let notices = self.inspector_critical_notices(hud);
        if !notices.is_empty() {
            let mut notice_column = div().flex().flex_col().gap_1();
            for notice in notices {
                notice_column =
                    notice_column.child(div().text_xs().text_color(rgb(AMBER)).child(notice));
            }
            panel = panel.child(notice_column);
        }
        panel = panel.child(self.inspector_section_toolbar(cx));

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
                    .child(Self::metric_row(
                        tr(lang, "inspector.alpha"),
                        format!("{:.2}", hud.alpha),
                    )),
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
                        "follow-selection-button",
                        tr(lang, "inspector.follow_selection"),
                        self.ui.follow_selection,
                        AMBER,
                        cx,
                        |this, _window, cx| this.toggle_follow_selection(cx),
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
        panel = panel.child(self.inspector_section_with_body(
            InspectorSection::Camera,
            camera_summary,
            camera_body,
            cx,
        ));

        let status = &hud.status;
        let synthetic = status.source_label == "SYNTHETIC DEMO";
        let source_color = if synthetic { AMBER } else { TEAL };
        let source_description = if synthetic {
            "DemoFrameBackend emits deterministic synthetic SimFrameV1 Full frames through SimBridge. This is an explicit fallback source, not the simulation core."
        } else {
            "vitagene-scheduler SimHost runs the real deterministic headless core (embedded G0 phototroph, seed 42, 8 founders, 60 Hz base ticks) and streams 30 Hz Full SimFrameV1 frames. GetCell queries read committed snapshots through the protocol."
        };
        let frame_source_body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(source_color))
                    .child(if synthetic {
                        "FRAME SOURCE · SYNTHETIC DEMO FALLBACK"
                    } else {
                        "FRAME SOURCE · REAL SCHEDULER HOST"
                    }),
            )
            .child(Self::metric_row("Source", self.bridge.source_label()))
            .child(Self::metric_row(
                "Live cells",
                fmt_count(
                    self.frames
                        .current_frame
                        .as_ref()
                        .map(|f| f.summary.cell_count as usize)
                        .unwrap_or(0),
                ),
            ))
            .child(Self::metric_row(
                "Subscription",
                status
                    .subscription
                    .map(|sub| {
                        format!(
                            "id {} · {} Hz · {}",
                            sub.subscription_id.as_u64(),
                            sub.max_rate_hz,
                            sub.frame_kind.name()
                        )
                    })
                    .unwrap_or_else(|| "pending".to_string()),
            ))
            .child(Self::metric_row(
                "Query replies",
                format!(
                    "{} in flight",
                    usize::from(self.pending_cell_query.is_some())
                ),
            ))
            .child(
                div()
                    .text_xs()
                    .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                    .text_color(rgb(MUTED))
                    .child(source_description),
            );
        let frame_source_summary =
            self.inspector_section_summary(hud, InspectorSection::FrameSource);
        panel = panel.child(self.inspector_section_with_body(
            InspectorSection::FrameSource,
            frame_source_summary,
            frame_source_body,
            cx,
        ));

        if !self.ui.layout.is_collapsed(PanelId::VisualEncoding) {
            panel = panel.child(self.inspector_visual_encoding_section(hud, cx));
            panel = panel.child(self.inspector_field_overlays_section(hud, cx));
            panel = panel.child(self.inspector_bonds_section(hud, cx));
        }
        if !self.ui.layout.is_collapsed(PanelId::GenomeViewer) {
            panel = panel.child(self.inspector_genome_viewer_section(hud, cx));
        }
        if !self.ui.layout.is_collapsed(PanelId::LiveDebugger) {
            panel = panel.child(self.inspector_live_debugger_section(hud, cx));
        }
        if self.show_unavailable_inspector_section() {
            panel = panel.child(self.inspector_unavailable_section(hud, cx));
        }

        panel
    }

    pub(crate) fn status_bar(&self, hud: &Hud) -> impl IntoElement {
        let status = &hud.status;
        let running = status.state == SimState::Running;
        let state_visual = Self::state_visual(status);
        let state_color = state_visual.color;
        let state_glyph = state_visual.glyph;
        let source_visual = Self::source_visual(status);
        let fps_text = if running && self.stats.fps > 0.0 {
            format!("{:.1} FPS", self.stats.fps)
        } else {
            "IDLE".to_string()
        };
        let frame_id = status
            .last_frame_id
            .map(|id| format!("#{id}"))
            .unwrap_or_else(|| "—".to_string());
        let right_text = format!(
            "STATE {} · SPEED {}/{} · TICK {} · FRAME {} · TARGET {} Hz · {} · GAPS {} (COALESCED {}) · STALE {} · FRAMES {} · CELLS {} · VISIBLE {} · BONDS {} · LOD N/M/F {}/{}/{} · VIEWPORT CPU {:.2} ms",
            status.state_label(),
            status.speed_numerator,
            status.speed_denominator,
            status.tick,
            frame_id,
            DEFAULT_FRAME_RATE_HZ,
            fps_text,
            status.frame_gap_count,
            status.coalesced_frames,
            status.stale_frames,
            status.frames_delivered,
            fmt_count(hud.total_cells),
            fmt_count(hud.visible),
            fmt_count(hud.total_bonds),
            fmt_count(hud.near),
            fmt_count(hud.mid),
            fmt_count(hud.far),
            self.stats.viewport_cpu_ms,
        );
        let focus = self.focus_indicator();
        let metrics = self.metrics();
        let lang = self.ui.language;
        let layout_mode = tr(
            lang,
            if self.last_effective.compact {
                "layout.mode.compact"
            } else {
                "layout.mode.standard"
            },
        );
        div()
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
                    .flex_none()
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(state_color))
                            .child(state_glyph),
                    )
                    .child(div().text_color(rgb(source_visual.color)).child(format!(
                        "{} {} · SIMBRIDGE · SimFrameV1 FULL{}",
                        source_visual.glyph,
                        source_visual.text,
                        if Self::is_synthetic_source(status) {
                            " · FALLBACK"
                        } else {
                            ""
                        }
                    )))
                    .child(
                        div()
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
                        div()
                            .px_2()
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(LINE))
                            .text_color(rgb(TEXT))
                            .child(format!(
                                "{} {}% · {} {}",
                                tr(lang, "settings.scale"),
                                metrics.percent(),
                                tr(lang, "layout.mode.label"),
                                layout_mode
                            )),
                    ),
            )
            .child(div().truncate().child(right_text))
    }

    pub(crate) fn focus_indicator(&self) -> FocusIndicator {
        self.ui.focus.indicator()
    }
}

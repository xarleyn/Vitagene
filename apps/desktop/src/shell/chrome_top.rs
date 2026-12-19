#[allow(unused_imports)]
use crate::*;

impl DesktopRuntime {
    // ----------------------------------------------------------------------
    // Layout sections
    // ----------------------------------------------------------------------

    pub(crate) fn top_bar(&self, hud: &Hud, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.ui.language;
        let status = &hud.status;
        let state_visual = Self::state_visual_for(lang, status);
        let dev_mode = self.ui.visual.dev_mode;
        let source_visual = Self::source_visual_for_mode(lang, dev_mode, status);
        let mode = self.active_mode();
        let mut state_chip = div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .rounded_full()
            .border_1()
            .border_color(rgb(state_visual.color))
            .bg(rgb(0x0A131D))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(state_visual.color))
                    .child(state_visual.glyph),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(state_visual.color))
                    .child(format!(
                        "{} · {}",
                        tr(lang, "top.state"),
                        state_visual.label
                    )),
            );
        if state_visual.dashed {
            state_chip = state_chip.border_dashed();
        }
        let mut source_chip = div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .rounded_full()
            .border_1()
            .border_color(rgb(source_visual.border))
            .bg(rgb(source_visual.bg))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(source_visual.color))
                    .child(source_visual.glyph),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(source_visual.color))
                    .child(source_visual.text.clone()),
            );
        if source_visual.dashed {
            source_chip = source_chip.border_dashed();
        }
        let world_hex = status
            .world_id
            .map(|id| short_hex(&id.to_hex(), 8))
            .unwrap_or_else(|| "—".to_string());
        div()
            .id("top-bar")
            .role(gpui::Role::Toolbar)
            .aria_label(tr(lang, "a11y.region.top_bar"))
            .h(px(self.metrics().top_bar_height()))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px_4()
            .bg(rgb(PANEL_ALT))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child("VITAGENE"),
                    )
                    .child(div().text_xs().text_color(rgb(MUTED)).child("//"))
                    .child(div().text_sm().text_color(rgb(TEXT)).child(format!(
                        "{} {} · {} {} · {} {} · {} {}",
                        tr(lang, "top.world"),
                        world_hex,
                        tr(lang, "top.epoch"),
                        status.world_epoch.unwrap_or(0),
                        tr(lang, "top.tick"),
                        status.tick,
                        tr(lang, "top.mode"),
                        mode.canonical_name(),
                    )))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "app.subtitle")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Self::compact_button_with_hint(
                        "open-world-wizard",
                        tr(lang, "btn.new_world"),
                        tooltips::button_tooltip(lang, "open-world-wizard"),
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.open_world_wizard(cx),
                    ))
                    .child(Self::compact_button_with_hint(
                        "open-command-palette",
                        tr(lang, "btn.palette"),
                        tooltips::button_tooltip(lang, "open-command-palette"),
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.toggle_command_palette(cx),
                    ))
                    .child(Self::compact_button_with_hint(
                        "open-settings",
                        tr(lang, "btn.settings"),
                        tooltips::button_tooltip(lang, "open-settings"),
                        self.ui.overlay == Overlay::Settings,
                        CYAN,
                        cx,
                        |this, _window, cx| this.open_settings(cx),
                    ))
                    .child(Self::compact_button_with_hint(
                        "open-help",
                        tr(lang, "btn.help"),
                        tooltips::button_tooltip(lang, "open-help"),
                        self.ui.overlay == Overlay::Help,
                        CYAN,
                        cx,
                        |this, _window, cx| this.toggle_help(cx),
                    ))
                    .child(Self::compact_button_with_hint(
                        "toggle-onboarding",
                        tr(lang, "btn.guide"),
                        tooltips::button_tooltip(lang, "toggle-onboarding"),
                        !self.ui.onboarding.dismissed,
                        CYAN,
                        cx,
                        |this, _window, cx| {
                            this.ui.onboarding.toggle();
                            this.sync_ui_session_file();
                            cx.notify();
                        },
                    ))
                    .child(state_chip)
                    .child(source_chip)
                    .child(if dev_mode {
                        div().child(
                            div()
                                .id("dev-mode-badge")
                                .role(gpui::Role::Status)
                                .aria_label(format!(
                                    "{} · {}",
                                    tr(lang, "dev_mode.badge"),
                                    tr(lang, "dev_mode.badge_aria")
                                ))
                                .flex()
                                .items_center()
                                .gap_2()
                                .px_3()
                                .py_1()
                                .rounded_full()
                                .border_1()
                                .border_color(rgb(AMBER))
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(AMBER))
                                .child("◆")
                                .child(tr(lang, "dev_mode.badge")),
                        )
                    } else {
                        div()
                    }),
            )
    }

    pub(crate) fn rail_button(
        label: &'static str,
        active: bool,
        metrics: UiMetrics,
    ) -> impl IntoElement {
        let (bg, border, fg) = if active {
            (rgb(0x0E2635), rgb(CYAN), rgb(CYAN))
        } else {
            (rgb(0x0B141F), rgb(LINE), rgb(MUTED))
        };

        div()
            .size(px(metrics.rail_button_size()))
            .flex()
            .justify_center()
            .items_center()
            .rounded_md()
            .border_1()
            .border_color(border)
            .bg(bg)
            .text_xs()
            .text_color(fg)
            .child(label)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn rail_action_button(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        active: bool,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let label: SharedString = label.into();
        let label_text = label.clone();
        let key = id.to_string();
        let focus_handle =
            a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Button);
        let accessible = a11y_ui::accessible_label(label.as_ref());
        let focus_for_click = focus_handle.clone();
        let button_size = self.metrics().rail_button_size();
        let button = div()
            .id(id)
            .size(px(button_size))
            .flex()
            .justify_center()
            .items_center()
            .rounded_md()
            .border_1()
            .border_color(if active { rgb(CYAN) } else { rgb(LINE) })
            .bg(if active { rgb(0x0E2635) } else { rgb(0x0B141F) })
            .text_xs()
            .text_color(if active { rgb(CYAN) } else { rgb(MUTED) })
            .cursor_pointer()
            .hover(|style| style.bg(rgb(0x12283A)))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                window.focus(&focus_for_click, cx);
                on_click(this, cx);
                cx.notify();
            }))
            .child(label_text);
        let button = a11y_ui::a11y_style_control(
            button,
            &focus_handle,
            &key,
            gpui::Role::Button,
            accessible,
        )
        .aria_toggled(a11y_ui::toggled(active))
        .aria_description(tr(self.ui.language, "a11y.control.focus_hint"));
        attach_tooltip(button, label)
    }

    pub(crate) fn left_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.ui.language;
        let genome_button = self.rail_action_button(
            "rail-genome-lab",
            tr(lang, "a11y.rail.genome_lab"),
            self.ui.overlay == Overlay::GenomeLab,
            cx,
            |this, cx| this.open_genome_lab(cx),
        );
        let interventions_button = self.rail_action_button(
            "rail-interventions",
            tr(lang, "interventions.rail"),
            self.ui.overlay == Overlay::Interventions,
            cx,
            |this, cx| this.open_interventions(cx),
        );
        let checkpoints_button = self.rail_action_button(
            "rail-checkpoints",
            tr(lang, "checkpoint.rail"),
            self.ui.overlay == Overlay::Checkpoints,
            cx,
            |this, cx| this.open_checkpoints(cx),
        );
        let timeline_button = self.rail_action_button(
            "rail-timeline",
            tr(lang, "timeline.rail"),
            self.ui.overlay == Overlay::Timeline,
            cx,
            |this, cx| this.open_timeline(cx),
        );
        let world_browser_button = self.rail_action_button(
            "rail-world-browser",
            tr(lang, "wb.rail"),
            self.ui.overlay == Overlay::WorldBrowser,
            cx,
            |this, cx| this.open_world_browser(cx),
        );
        let ai_activity_button = self.rail_action_button(
            "rail-ai-activity",
            tr(lang, "ai.rail"),
            self.ui.overlay == Overlay::AiActivity,
            cx,
            |this, cx| this.open_ai_activity(cx),
        );
        div()
            .id("left-rail")
            .role(gpui::Role::Navigation)
            .aria_label(tr(lang, "a11y.region.left_rail"))
            .w(px(self.metrics().left_rail_width()))
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .py_4()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(LINE))
            .child(Self::rail_button("W", true, self.metrics()))
            .child(genome_button)
            .child(checkpoints_button)
            .child(timeline_button)
            .child(world_browser_button)
            .child(interventions_button)
            .child(ai_activity_button)
            .child(Self::rail_button("L", false, self.metrics()))
            .child(Self::rail_button("S", false, self.metrics()))
    }

    pub(crate) fn viewport_area(&self, hud: &Hud, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.ui.language;
        let metrics = self.metrics();
        let inset = metrics.viewport_inset();
        let viewport_handle =
            a11y_ui::a11y_focus_handle(cx, "viewport", a11y_ui::ControlKind::Viewport);
        let element = WorldViewport::new(
            Rc::clone(&self.shared),
            Arc::clone(&self.frames.previous_snapshot),
            Arc::clone(&self.frames.current_snapshot),
            self.frames.alpha,
            Arc::clone(&self.atlas_image),
            LodConfig::default(),
        )
        .size_full();
        let cell_count = fmt_count(hud.total_cells);
        let bond_count = fmt_count(hud.total_bonds);
        let visible = fmt_count(hud.visible);
        let near = fmt_count(hud.near);
        let mid = fmt_count(hud.mid);
        let far = fmt_count(hud.far);

        let synthetic = Self::is_synthetic_source(&hud.status);
        let dev_mode = self.ui.visual.dev_mode;
        let source_visual = Self::source_visual_for_mode(lang, dev_mode, &hud.status);
        let source_line = if synthetic {
            source_visual.text.clone()
        } else if dev_mode {
            format!(
                "{} · {} · {}",
                source_visual.glyph,
                tr(lang, "viewport.source_live"),
                hud.status.source_label
            )
        } else {
            source_visual.text.clone()
        };
        let mut top_left = Self::overlay_chip()
            .absolute()
            .top(px(inset))
            .left(px(inset))
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_xs().text_color(rgb(CYAN)).child(tr(
                lang,
                if dev_mode {
                    "viewport.title"
                } else {
                    "viewport.title_game"
                },
            )))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(source_visual.color))
                    .child(if synthetic || !dev_mode {
                        format!("{} {}", source_visual.glyph, source_line)
                    } else {
                        source_line
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(if !hud.has_frame {
                        tr(
                            lang,
                            if dev_mode {
                                "viewport.waiting"
                            } else {
                                "viewport.waiting_game"
                            },
                        )
                    } else {
                        format!(
                            "{} {} · {} {} · {}",
                            cell_count,
                            tr(lang, "unit.cells"),
                            bond_count,
                            tr(lang, "unit.bonds"),
                            if dev_mode {
                                tr(lang, "viewport.target")
                                    .replacen("{}", &DEFAULT_FRAME_RATE_HZ.to_string(), 1)
                                    .replacen("{:.2}", &format!("{:.2}", hud.alpha), 1)
                            } else {
                                tr_fmt(
                                    lang,
                                    "viewport.target_game",
                                    &[&DEFAULT_FRAME_RATE_HZ.to_string()],
                                )
                            }
                        )
                    }),
            );
        if synthetic {
            top_left = top_left.border_dashed();
        } else if hud.color_mode == CellColorMode::ObservedBehavior
            && !self.shared.borrow().ecology.colors.is_empty()
        {
            top_left = top_left.child(self.ecology_panel(cx));
        }
        if let Some(error) = Self::bridge_error_notice_for_mode(lang, dev_mode, &hud.status) {
            top_left = top_left.child(div().text_xs().text_color(rgb(AMBER)).child(error));
        }
        if hud.has_frame && hud.total_cells == 0 {
            top_left = top_left.child(div().text_xs().text_color(rgb(AMBER)).child(tr(
                lang,
                if dev_mode {
                    "viewport.empty_notice"
                } else {
                    "viewport.empty_notice_game"
                },
            )));
        }
        if let Some(notice) = &self.navigation.notice {
            top_left = top_left.child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(AMBER))
                    .child(format!("⚠ {}", notice.text)),
            );
        }

        let field_status_short = if dev_mode {
            if hud.field_overlay.available {
                format!("✓ {}", hud.field_overlay.status)
            } else {
                tr(lang, "viewport.field_unavailable")
            }
        } else if hud.field_overlay.available {
            format!("✓ {}", tr(lang, "viewport.field_available_game"))
        } else {
            tr(lang, "viewport.field_unavailable_game")
        };
        let mut top_right = Self::overlay_chip()
            .absolute()
            .top(px(inset))
            .right(px(inset))
            .flex()
            .flex_col()
            .items_end()
            .gap_1()
            .child(div().text_xs().text_color(rgb(CYAN)).child(format!(
                "{} {:.2}×",
                tr(lang, "viewport.zoom"),
                hud.zoom
            )))
            .child(div().text_xs().text_color(rgb(MUTED)).child(if dev_mode {
                tr_fmt(
                    lang,
                    "viewport.visible_lod",
                    &[
                        &tr(lang, "viewport.visible"),
                        &visible.to_string(),
                        &near.to_string(),
                        &mid.to_string(),
                        &far.to_string(),
                    ],
                )
            } else {
                tr_fmt(lang, "viewport.visible_game", &[&visible.to_string()])
            }))
            .child(div().text_xs().text_color(rgb(CYAN)).child(if dev_mode {
                tr_fmt(
                    lang,
                    "viewport.visual_palette",
                    &[
                        &tr(lang, "viewport.visual"),
                        hud.color_mode.glyph(),
                        &tr(lang, visual_mode_key(hud.color_mode)),
                        &if hud.color_mode == CellColorMode::PhenotypeNatural {
                            PHENOTYPE_PALETTE_VERSION.to_string()
                        } else {
                            CELL_PALETTE_VERSION.to_string()
                        },
                    ],
                )
            } else {
                tr_fmt(
                    lang,
                    "viewport.visual_game",
                    &[
                        hud.color_mode.glyph(),
                        &tr(lang, visual_mode_game_key(hud.color_mode)),
                    ],
                )
            }))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(if hud.field_overlay.available {
                        TEAL
                    } else {
                        MUTED
                    }))
                    .child(field_status_short),
            );
        if dev_mode && hud.color_mode == CellColorMode::PhenotypeNatural {
            top_right = top_right.child(
                div()
                    .text_xs()
                    .text_color(rgb(
                        if hud.phenotype_table_mapped > 0 && hud.phenotype_table_error.is_none() {
                            TEAL
                        } else {
                            AMBER
                        },
                    ))
                    .child(self.phenotype_legend_line(lang)),
            );
            if let Some(error) = &hud.phenotype_table_error {
                top_right = top_right.child(
                    div()
                        .text_xs()
                        .text_color(rgb(AMBER))
                        .child(format!("◇ {error}")),
                );
            }
        }
        if self.ui.follow_selection
            && let Some(target) = &self.navigation.follow_target
        {
            top_right = top_right.child(div().text_xs().text_color(rgb(AMBER)).child(tr_fmt(
                lang,
                "viewport.follow_active",
                &[&target.cell_id.to_string()],
            )));
        }
        if self.ui.minimap_visible {
            top_right = top_right.child(self.minimap_panel(cx));
        }

        let bottom_left = Self::overlay_chip()
            .absolute()
            .left(px(inset))
            .bottom(px(inset))
            .max_w(px(metrics.scaled(820.0)))
            .flex()
            .flex_col()
            .gap_1()
            .text_xs()
            .text_color(rgb(MUTED))
            .child(tr(lang, "viewport.controls_mouse"))
            .child(tr(lang, "viewport.controls_keys"));

        let hover_text = if !hud.has_frame {
            tr(
                lang,
                if dev_mode {
                    "viewport.no_frame"
                } else {
                    "viewport.no_frame_game"
                },
            )
        } else if hud.total_cells == 0 {
            tr(
                lang,
                if dev_mode {
                    "viewport.empty_frame"
                } else {
                    "viewport.empty_frame_game"
                },
            )
        } else if let Some(id) = hud.hover {
            format!(
                "{} #{id} · {}",
                tr(lang, "viewport.hover_cell"),
                tr(lang, "viewport.click_select")
            )
        } else {
            tr(
                lang,
                if dev_mode {
                    "viewport.pick_ready"
                } else {
                    "viewport.pick_ready_game"
                },
            )
        };
        let hover_border = if hud.hover.is_some() {
            rgb(CYAN)
        } else {
            rgb(LINE)
        };
        let picking_unavailable = !hud.has_frame || hud.total_cells == 0;
        let mut bottom_right = Self::overlay_chip()
            .absolute()
            .right(px(inset))
            .bottom(px(inset))
            .border_color(hover_border)
            .text_xs()
            .text_color(if hud.hover.is_some() {
                rgb(TEXT)
            } else {
                rgb(MUTED)
            })
            .child(hover_text);
        if picking_unavailable {
            bottom_right = bottom_right.border_dashed();
        }

        let banner = hud.gap_banner.as_ref().map(|gap_text| {
            div()
                .absolute()
                .top(px(metrics.scaled(84.0)))
                .left(px(inset))
                .right(px(inset))
                .flex()
                .justify_center()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(AMBER))
                        .bg(rgba(0x1A1408F2))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(AMBER))
                                .child(gap_text.clone()),
                        )
                        .child(Self::pill_button(
                            "resync-banner",
                            tr(lang, "viewport.resync"),
                            false,
                            AMBER,
                            cx,
                            |this, _window, cx| this.request_resync(cx),
                        )),
                )
        });

        let viewport = div()
            .id("world-viewport")
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .overflow_hidden()
            .bg(rgb(VIEWPORT_BG))
            .cursor(CursorStyle::Crosshair)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(Self::on_viewport_mouse_down_left),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(Self::on_viewport_mouse_down_middle),
            )
            .on_mouse_move(cx.listener(Self::on_viewport_mouse_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(Self::on_viewport_mouse_up_left),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(Self::on_viewport_mouse_up_middle),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(Self::on_viewport_mouse_up_out_left),
            )
            .on_mouse_up_out(
                MouseButton::Middle,
                cx.listener(Self::on_viewport_mouse_up_out_middle),
            )
            .on_scroll(cx.listener(Self::on_viewport_scroll))
            .on_pinch(cx.listener(Self::on_viewport_pinch))
            .child(element)
            .child(top_left)
            .child(top_right)
            .child(bottom_left)
            .child(bottom_right)
            .children(banner);
        a11y_ui::a11y_style_control(
            viewport,
            &viewport_handle,
            "viewport",
            gpui::Role::Canvas,
            tr(lang, "a11y.region.viewport"),
        )
        .aria_description(format!(
            "{} {}",
            tr(lang, "viewport.controls_mouse"),
            tr(lang, "viewport.controls_keys")
        ))
    }
}

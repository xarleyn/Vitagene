#[allow(unused_imports)]
use crate::*;
use gpui::{Anchor, AnchoredPositionMode, anchored, deferred, point};
use vitagene_ui_kit::{Glyph, Popover, TruncatedText, token_hsla};

const RAIL_TOOLTIP_LAYER_PRIORITY: usize = 120;

fn controls_group(lang: Language, title_key: &str, rows: &[&str]) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(MUTED))
                .child(tr(lang, title_key)),
        )
        .children(rows.iter().map(|key| {
            div()
                .text_xs()
                .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                .text_color(rgb(TEXT))
                .child(tr(lang, key))
        }))
}

/// Primary navigation actions in the left rail, in deterministic order.
///
/// The rail is icon-only: each action renders a compact glyph, while the full
/// localized name lives in `aria_label` and the right-side tooltip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RailAction {
    GenomeLab,
    Checkpoints,
    Timeline,
    WorldBrowser,
    Interventions,
    AiActivity,
    Nexus,
}

impl RailAction {
    pub(crate) const ALL: [RailAction; 7] = [
        RailAction::GenomeLab,
        RailAction::Checkpoints,
        RailAction::Timeline,
        RailAction::WorldBrowser,
        RailAction::Interventions,
        RailAction::AiActivity,
        RailAction::Nexus,
    ];

    pub(crate) const fn id(self) -> &'static str {
        match self {
            RailAction::GenomeLab => "rail-genome-lab",
            RailAction::Checkpoints => "rail-checkpoints",
            RailAction::Timeline => "rail-timeline",
            RailAction::WorldBrowser => "rail-world-browser",
            RailAction::Interventions => "rail-interventions",
            RailAction::AiActivity => "rail-ai-activity",
            RailAction::Nexus => "rail-nexus",
        }
    }

    pub(crate) const fn glyph(self) -> &'static str {
        match self {
            RailAction::GenomeLab => "✎",
            RailAction::Checkpoints => "★",
            RailAction::Timeline => "◷",
            RailAction::WorldBrowser => "◈",
            RailAction::Interventions => "⚡",
            RailAction::AiActivity => "✦",
            RailAction::Nexus => "⊞",
        }
    }

    pub(crate) const fn label_key(self) -> &'static str {
        match self {
            RailAction::GenomeLab => "rail.genome_lab",
            RailAction::Checkpoints => "rail.checkpoints",
            RailAction::Timeline => "rail.timeline",
            RailAction::WorldBrowser => "rail.world_browser",
            RailAction::Interventions => "rail.interventions",
            RailAction::AiActivity => "rail.ai_activity",
            RailAction::Nexus => "rail.nexus",
        }
    }

    pub(crate) const fn overlay(self) -> Overlay {
        match self {
            RailAction::GenomeLab => Overlay::GenomeLab,
            RailAction::Checkpoints => Overlay::Checkpoints,
            RailAction::Timeline => Overlay::Timeline,
            RailAction::WorldBrowser => Overlay::WorldBrowser,
            RailAction::Interventions => Overlay::Interventions,
            RailAction::AiActivity => Overlay::AiActivity,
            RailAction::Nexus => Overlay::Nexus,
        }
    }

    pub(crate) fn open(self, runtime: &mut DesktopRuntime, cx: &mut Context<DesktopRuntime>) {
        match self {
            RailAction::GenomeLab => runtime.open_genome_lab(cx),
            RailAction::Checkpoints => runtime.open_checkpoints(cx),
            RailAction::Timeline => runtime.open_timeline(cx),
            RailAction::WorldBrowser => runtime.open_world_browser(cx),
            RailAction::Interventions => runtime.open_interventions(cx),
            RailAction::AiActivity => runtime.open_ai_activity(cx),
            RailAction::Nexus => runtime.open_nexus(cx),
        }
    }
}

impl DesktopRuntime {
    // ----------------------------------------------------------------------
    // Layout sections
    // ----------------------------------------------------------------------

    pub(crate) fn top_bar(&self, hud: &Hud, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.ui.language;
        let status = &hud.status;
        let dev_mode = self.ui.visual.dev_mode;
        let mode = self.active_mode();
        let world_hex = status
            .world_id
            .map(|id| short_hex(&id.to_hex(), 8))
            .unwrap_or_else(|| "—".to_string());
        let world_summary = format!(
            "{} {} · {} {} · {} {}",
            tr(lang, "top.world"),
            world_hex,
            tr(lang, "top.epoch"),
            status.world_epoch.unwrap_or(0),
            tr(lang, "top.mode"),
            mode.canonical_name(),
        );
        div()
            .id("top-bar")
            .debug_selector(|| "top-bar".into())
            .overflow_hidden()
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
                    .min_w_0()
                    .flex_1()
                    .overflow_hidden()
                    .pr_2()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex_none()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child("VITAGENE"),
                    )
                    .child(
                        TruncatedText::new("top-world", world_summary)
                            .text_sm()
                            .text_color(rgb(MUTED)),
                    ),
            )
            .child(
                div()
                    .id("top-actions")
                    .debug_selector(|| "top-actions".into())
                    .min_w_0()
                    .max_w(relative(0.79))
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

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn rail_action_button(
        &self,
        action: RailAction,
        active: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let lang = self.ui.language;
        let id = action.id();
        let label = tr(lang, action.label_key());
        let glyph = action.glyph();
        let key = id.to_string();
        let metrics = self.metrics();
        let button_size = metrics.rail_button_size();
        let rail_width = metrics.left_rail_width();
        let focus_handle =
            a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Button);
        let accessible = a11y_ui::accessible_label(&label);
        let focus_for_click = focus_handle.clone();
        let focused = focus_handle.is_focused(window);
        let hovered = self.rail_tooltip_hovered == Some(id);
        let show_tooltip = self.ui.overlay == Overlay::None && (hovered || focused);
        let debug_id = id;
        let button = div()
            .id(id)
            .debug_selector(move || debug_id.to_string())
            .size(px(button_size))
            .flex()
            .justify_center()
            .items_center()
            .rounded_md()
            .border_1()
            .border_color(if active { rgb(CYAN) } else { rgb(LINE) })
            .bg(if active { rgb(0x0E2635) } else { rgb(0x0B141F) })
            .cursor_pointer()
            .hover(|style| style.bg(rgb(0x12283A)))
            .on_hover(cx.listener(move |this, is_hovered: &bool, _window, cx| {
                if *is_hovered {
                    if this.rail_tooltip_hovered != Some(id) {
                        this.rail_tooltip_hovered = Some(id);
                        cx.notify();
                    }
                } else if this.rail_tooltip_hovered == Some(id) {
                    this.rail_tooltip_hovered = None;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                window.focus(&focus_for_click, cx);
                action.open(this, cx);
                cx.notify();
            }))
            .child(
                Glyph::new(glyph)
                    .size(px(metrics.scaled(16.0)))
                    .color(token_hsla(if active { CYAN } else { MUTED })),
            );
        let button = a11y_ui::a11y_style_control(
            button,
            &focus_handle,
            &key,
            gpui::Role::Button,
            accessible,
        )
        .aria_toggled(a11y_ui::toggled(active))
        .aria_description(tr(lang, "a11y.control.focus_hint"));
        let mut wrapper = div().relative();
        if show_tooltip {
            let gap = metrics.scaled(8.0);
            let tooltip_x = button_size + (rail_width - button_size) / 2.0 + gap;
            wrapper = wrapper.child(
                deferred(
                    anchored()
                        .position_mode(AnchoredPositionMode::Local)
                        .anchor(Anchor::LeftCenter)
                        .position(point(px(tooltip_x), px(button_size / 2.0)))
                        .snap_to_window_with_margin(px(metrics.scaled(8.0)))
                        .child(rail_tooltip_bubble(label)),
                )
                .priority(RAIL_TOOLTIP_LAYER_PRIORITY),
            );
        }
        wrapper.child(button)
    }

    pub(crate) fn left_rail(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.ui.language;
        div()
            .id("left-rail")
            .debug_selector(|| "left-rail".into())
            .role(gpui::Role::Navigation)
            .aria_label(tr(lang, "a11y.region.left_rail"))
            .w(px(self.metrics().left_rail_width()))
            .overflow_y_scroll()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .py_4()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(LINE))
            .children(RailAction::ALL.into_iter().map(|action| {
                let active = self.ui.overlay == action.overlay();
                self.rail_action_button(action, active, window, cx)
            }))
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
        .diagnostic_labels(self.ui.visual.dev_mode)
        .defer_overview_fit(self.ui.overlay == Overlay::LineageExplorer)
        .size_full();
        let cell_count = fmt_count(hud.total_cells);
        let bond_count = fmt_count(hud.total_bonds);
        let visible = fmt_count(hud.visible);
        let near = fmt_count(hud.near);
        let mid = fmt_count(hud.mid);
        let far = fmt_count(hud.far);

        let synthetic = Self::is_synthetic_source(&hud.status);
        let dev_mode = self.ui.visual.dev_mode;
        let mut critical_items: Vec<Div> = Vec::new();
        if let Some(error) = Self::bridge_error_notice_for_mode(lang, dev_mode, &hud.status) {
            critical_items.push(div().text_xs().text_color(rgb(AMBER)).child(error));
        }
        if hud.has_frame && hud.total_cells == 0 {
            critical_items.push(div().text_xs().text_color(rgb(AMBER)).child(tr(
                lang,
                if dev_mode {
                    "viewport.empty_notice"
                } else {
                    "viewport.empty_notice_game"
                },
            )));
        }
        if let Some(notice) = &self.navigation.notice {
            critical_items.push(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(AMBER))
                    .child(format!("⚠ {}", notice.text)),
            );
        }
        let show_activity = !synthetic
            && hud.color_mode == CellColorMode::ObservedBehavior
            && !self.shared.borrow().ecology.colors.is_empty();
        let top_left = if dev_mode {
            let source_visual = Self::source_visual_for_mode(lang, true, &hud.status);
            let source_line = if synthetic {
                source_visual.text.clone()
            } else {
                format!(
                    "{} · {} · {}",
                    source_visual.glyph,
                    tr(lang, "viewport.source_live"),
                    hud.status.source_label
                )
            };
            let mut chip = Self::overlay_chip()
                .debug_selector(|| "viewport-source".into())
                .absolute()
                .max_w(relative(0.48))
                .top(px(inset))
                .left(px(inset))
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    TruncatedText::new("viewport-title", tr(lang, "viewport.title"))
                        .text_xs()
                        .text_color(rgb(CYAN)),
                )
                .child(
                    TruncatedText::new(
                        "viewport-source-label",
                        if synthetic {
                            format!("{} {}", source_visual.glyph, source_line)
                        } else {
                            source_line
                        },
                    )
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(source_visual.color)),
                )
                .child(
                    TruncatedText::new(
                        "viewport-source-counts",
                        if !hud.has_frame {
                            tr(lang, "viewport.waiting")
                        } else {
                            format!(
                                "{} {} · {} {} · {}",
                                cell_count,
                                tr(lang, "unit.cells"),
                                bond_count,
                                tr(lang, "unit.bonds"),
                                tr(lang, "viewport.target")
                                    .replacen("{}", &DEFAULT_FRAME_RATE_HZ.to_string(), 1)
                                    .replacen("{:.2}", &format!("{:.2}", hud.alpha), 1)
                            )
                        },
                    )
                    .text_xs()
                    .text_color(rgb(MUTED)),
                );
            if synthetic {
                chip = chip.border_dashed();
            } else if show_activity {
                chip = chip.child(self.ecology_panel(cx));
            }
            Some(
                chip.children(critical_items)
                    .id("source-details")
                    .max_h(relative(0.72))
                    .overflow_y_scroll(),
            )
        } else if critical_items.is_empty() && !show_activity {
            None
        } else {
            Some(
                Self::overlay_chip()
                    .id("source-notices")
                    .absolute()
                    .max_w(relative(0.48))
                    .max_h(relative(0.72))
                    .overflow_y_scroll()
                    .top(px(inset))
                    .left(px(inset))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .when(show_activity, |chip| chip.child(self.ecology_panel(cx)))
                    .children(critical_items),
            )
        };

        let compact = self.navigation.minimap_layout.compact;
        let mut view_info = div().flex().flex_col().items_end().min_w_0().child(
            div().text_xs().text_color(rgb(CYAN)).child(format!(
                "{} {:.2}×",
                tr(lang, "viewport.zoom"),
                hud.zoom
            )),
        );
        if self.ui.follow_selection
            && let Some(target) = &self.navigation.follow_target
        {
            view_info = view_info.child(
                TruncatedText::new(
                    "viewport-follow",
                    tr_fmt(
                        lang,
                        "viewport.follow_active",
                        &[&target.cell_id.to_string()],
                    ),
                )
                .text_xs()
                .text_color(rgb(AMBER)),
            );
        }
        let mut corner = Self::overlay_chip()
            .debug_selector(|| "viewport-corner".into())
            .absolute()
            .top(px(inset))
            .right(px(inset))
            .max_w(relative(0.46))
            .max_h(relative(0.76))
            .flex()
            .flex_col()
            .items_end()
            .gap_1()
            .when(compact, |corner| corner.p_1().flex_row().items_center())
            .child(view_info);
        if dev_mode && !compact {
            let mut top_right = div().min_w_0().flex().flex_col().items_end().gap_1();
            let field_status_short = if hud.field_overlay.available {
                format!("✓ {}", hud.field_overlay.status)
            } else {
                tr(lang, "viewport.field_unavailable")
            };
            top_right = top_right
                .child(div().text_xs().text_color(rgb(MUTED)).child(tr_fmt(
                    lang,
                    "viewport.visible_lod",
                    &[
                        &tr(lang, "viewport.visible"),
                        &visible.to_string(),
                        &near.to_string(),
                        &mid.to_string(),
                        &far.to_string(),
                    ],
                )))
                .child(div().text_xs().text_color(rgb(CYAN)).child(tr_fmt(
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
                )))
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
            if hud.color_mode == CellColorMode::PhenotypeNatural {
                top_right = top_right.child(
                    div()
                        .text_xs()
                        .text_color(rgb(
                            if hud.phenotype_table_mapped > 0 && hud.phenotype_table_error.is_none()
                            {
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
                if let Some(legend) = self.phenotype_archetype_legend(lang) {
                    top_right = top_right.child(legend);
                }
            }
            // Scroll extra diagnostic rows inside the chip. The map below
            // stays visible, even with a long phenotype legend.
            corner = corner.child(
                div()
                    .id("viewport-diagnostics")
                    .debug_selector(|| "viewport-diagnostics".into())
                    .min_h_0()
                    .max_h(px(metrics.scaled(160.0)))
                    .overflow_y_scroll()
                    .child(top_right),
            );
        }
        if self.ui.minimap_visible {
            corner = corner.child(div().flex_none().child(self.minimap_panel(cx)));
        }

        let controls_label = tr(lang, "controls.button");
        let controls_open = self.viewport_controls_open;
        let controls_trigger_focus = a11y_ui::a11y_focus_handle(
            cx,
            "viewport-controls-trigger",
            a11y_ui::ControlKind::Button,
        );
        let entity_toggle = cx.entity();
        let entity_dismiss = cx.entity();
        let mut controls_popover = Popover::new("viewport-controls", controls_label.clone())
            .focus_handle(controls_trigger_focus)
            .trigger_content(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child("?"),
                    )
                    .child(div().text_color(rgb(TEXT)).child(controls_label.clone()))
                    .child(if controls_open { "▴" } else { "▾" }),
            )
            .open(controls_open)
            .on_toggle(move |_window, app| {
                entity_toggle.update(app, |this, cx| {
                    this.set_viewport_controls_open(!controls_open, cx);
                });
            })
            .on_dismiss(move |_window, app| {
                entity_dismiss.update(app, |this, cx| {
                    this.dismiss_viewport_controls_from_pointer(cx);
                });
            });
        if controls_open {
            let panel_label = tr(lang, "controls.panel_label");
            let full_controls_hint = format!(
                "{} {}",
                tr(lang, "viewport.controls_mouse"),
                tr(lang, "viewport.controls_keys")
            );
            let mouse_rows = [
                "controls.mouse.select",
                "controls.mouse.pan_zoom",
                "controls.mouse.space_pan",
            ];
            let keyboard_rows = [
                "controls.keyboard.time",
                "controls.keyboard.view",
                "controls.keyboard.focus",
                "controls.keyboard.dev_mode",
            ];
            let controls_content = div()
                .id("viewport-controls-content")
                .debug_selector(|| "viewport-controls-content".into())
                .role(gpui::Role::Group)
                .aria_label(panel_label.clone())
                .aria_description(full_controls_hint)
                .flex()
                .flex_col()
                .gap_2()
                .w(px(metrics.scaled(360.0)))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(CYAN))
                        .child(tr(lang, "controls.panel_title")),
                )
                .child(controls_group(lang, "controls.section.mouse", &mouse_rows))
                .child(controls_group(
                    lang,
                    "controls.section.keyboard",
                    &keyboard_rows,
                ))
                .child(Self::compact_button_with_hint(
                    "viewport-controls-open-guide",
                    tr(lang, "controls.open_guide"),
                    tr(lang, "controls.open_guide_hint"),
                    false,
                    CYAN,
                    cx,
                    |this, _window, cx| this.open_help_from_controls(cx),
                ));
            controls_popover = controls_popover
                .panel_label(panel_label)
                .content(controls_content);
        }
        let controls_corner = div()
            .id("viewport-controls-anchor")
            .debug_selector(|| "viewport-controls-anchor".into())
            .flex_none()
            .child(controls_popover);
        let controls_corner = attach_tooltip(
            controls_corner,
            tooltips::button_tooltip(lang, "viewport-controls"),
        );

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
        } else if let Some(id) = self.selected_cell_id()
            && hud.hover.is_none_or(|hover| hover == id)
        {
            tr_fmt(lang, "inspector.selected_heading_game", &[&id.to_string()])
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
            .debug_selector(|| "viewport-hover-hint".into())
            .min_w_0()
            .max_w(relative(0.62))
            .border_color(hover_border)
            .text_xs()
            .text_color(if hud.hover.is_some() {
                rgb(TEXT)
            } else {
                rgb(MUTED)
            })
            .child(
                TruncatedText::new("viewport-hover", hover_text)
                    .text_xs()
                    .text_color(rgb(if hud.hover.is_some() { TEXT } else { MUTED })),
            );
        if picking_unavailable {
            bottom_right = bottom_right.border_dashed();
        }

        // An actionable gap notice replaces the passive pick hint, so it
        // never sits over the current cell, controls or corner map.
        let banner = hud.gap_banner.as_ref().map(|gap_text| {
            div()
                .id("viewport-gap-banner")
                .occlude()
                .debug_selector(|| "viewport-gap-banner".into())
                .min_w_0()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(rgb(AMBER))
                .bg(rgba(0x1A1408F2))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    TruncatedText::new(
                        "viewport-gap",
                        if dev_mode {
                            gap_text.clone()
                        } else {
                            tr(lang, self.gap_banner_label)
                        },
                    )
                    .tooltip_text(gap_text.clone())
                    .text_xs()
                    .text_color(rgb(AMBER)),
                )
                .child(
                    Self::pill_button(
                        "resync-banner",
                        tr(
                            lang,
                            if dev_mode {
                                "viewport.resync"
                            } else {
                                "viewport.refresh"
                            },
                        ),
                        false,
                        AMBER,
                        cx,
                        |this, _window, cx| this.request_resync(cx),
                    )
                    .flex_none(),
                )
        });

        let mut viewport = div()
            .id("world-viewport")
            .debug_selector(|| "world-viewport".into())
            // Reserve the focus ring. Losing focus to the inspector or an
            // overlay must not resize the world and trigger a new auto-fit.
            .border_2()
            .border_color(gpui::transparent_black())
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .overflow_hidden()
            .bg(rgb(VIEWPORT_BG))
            .cursor(CursorStyle::Crosshair)
            .capture_any_mouse_down(cx.listener(Self::on_viewport_capture_mouse_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(Self::on_viewport_mouse_down_left),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(Self::on_viewport_mouse_down_middle),
            )
            .on_mouse_move(cx.listener(Self::on_viewport_mouse_move))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered && this.shared.borrow_mut().hover.take().is_some() {
                    cx.notify();
                }
            }))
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
            .child(element);
        if let Some(top_left) = top_left {
            viewport = viewport.child(top_left);
        }
        let bottom_row = div()
            .absolute()
            .bottom(px(inset))
            .left(px(inset))
            .right(px(inset))
            .flex()
            .items_end()
            .justify_between()
            .gap_2()
            .child(controls_corner)
            .when(banner.is_none(), |area| area.child(bottom_right))
            .children(banner);
        let viewport = viewport.child(corner).child(bottom_row);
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

#[allow(unused_imports)]
use crate::*;

impl DesktopRuntime {
    pub(crate) fn inspector_visual_encoding_section(
        &self,
        hud: &Hud,
        cx: &mut Context<Self>,
    ) -> Div {
        let lang = self.ui.language;
        let mode = hud.color_mode;
        let dev = self.ui.visual.dev_mode;
        let mut info = if dev {
            localize::cell_color_mode_description(lang, mode)
        } else if mode == CellColorMode::PhenotypeNatural {
            tr(lang, "visual.mode.phenotype_natural.desc_game")
        } else {
            tr(lang, "visual.description_game")
        };
        if dev && mode == CellColorMode::PhenotypeNatural {
            let shapes = CellWallShape::ALL
                .iter()
                .map(|shape| {
                    format!(
                        "{} {}",
                        shape.glyph(),
                        localize::cell_wall_shape_label(lang, *shape)
                    )
                })
                .collect::<Vec<_>>()
                .join(" · ");
            info.push_str(&format!("\n{}\n{shapes}", tr(lang, "phenotype.legend")));
        }
        let label_for = |candidate: CellColorMode| {
            tr(
                lang,
                if dev {
                    visual_mode_key(candidate)
                } else {
                    visual_mode_game_key(candidate)
                },
            )
        };
        let active_label = label_for(mode);
        let opened = self.navigation.color_picker_open;
        let trigger_id = "inspector-color-picker";
        let trigger_handle =
            a11y_ui::a11y_focus_handle(cx, trigger_id, a11y_ui::ControlKind::Button);
        let hit = px(self.metrics().min_hit_area());
        let trigger = Self::compact_button_with_hint(
            trigger_id,
            format!(
                "{}  {}  {}",
                mode.glyph(),
                active_label,
                if opened { "▴" } else { "▾" }
            ),
            info.clone(),
            opened,
            CYAN,
            cx,
            |this, _, cx| {
                this.navigation.color_picker_open = !this.navigation.color_picker_open;
                cx.notify();
            },
        )
        .aria_expanded(opened)
        .aria_label(format!(
            "{} · {}",
            tr(lang, "visual.mode_label"),
            active_label
        ))
        .min_h(hit)
        .min_w_0()
        .w_full()
        .text_color(rgb(TEXT));
        let return_handle = trigger_handle.clone();
        let mut body = div()
            .flex()
            .flex_col()
            .gap_1()
            .min_w_0()
            .w_full()
            .on_key_down(
                cx.listener(move |this, key: &gpui::KeyDownEvent, window, cx| {
                    if this.navigation.color_picker_open && key.keystroke.key == "escape" {
                        this.navigation.color_picker_open = false;
                        window.focus(&return_handle, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }),
            )
            .child(trigger);
        if opened {
            for candidate in CellColorMode::ALL {
                let active = candidate == mode;
                let handle = trigger_handle.clone();
                body = body.child(
                    Self::compact_button(
                        Self::color_mode_button_id(candidate),
                        format!(
                            "{} {} {}",
                            if active { "✓" } else { "○" },
                            candidate.glyph(),
                            label_for(candidate)
                        ),
                        active,
                        CYAN,
                        cx,
                        move |this, window, cx| {
                            this.navigation.color_picker_open = false;
                            this.set_color_mode(candidate, cx);
                            window.focus(&handle, cx);
                        },
                    )
                    .w_full()
                    .min_h(hit)
                    .justify_start()
                    .text_color(rgb(if active { CYAN } else { TEXT })),
                );
            }
        }
        if let Some(style) = &hud.selected_visual {
            let input = hud
                .selected
                .as_ref()
                .map(Self::selected_visual_input)
                .unwrap_or_default();
            let status = if style.available {
                if dev {
                    localize::cell_visual_label(lang, style, &input)
                } else {
                    active_label
                }
            } else if dev {
                localize::cell_visual_unavailable_reason(lang, style, &input)
                    .unwrap_or_else(|| tr(lang, "visual.unavailable"))
            } else {
                tr(lang, "inspector.no_color_data")
            };
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .text_xs()
                    .text_color(rgb(if style.available { TEXT } else { AMBER }))
                    .child(
                        div()
                            .flex_none()
                            .size(px(self.metrics().swatch_size()))
                            .rounded_sm()
                            .bg(rgb(style.color.to_rgb_hex())),
                    )
                    .child(div().min_w_0().child(format!(
                        "{} {status}",
                        if style.available { "✓" } else { "◇" }
                    ))),
            );
            if dev {
                let pattern = localize::visual_pattern_label(lang, style.pattern);
                let lifecycle = if hud
                    .selected
                    .as_ref()
                    .is_some_and(|view| view.current_present && !view.stale)
                {
                    vitagene_render::CellLifecycleStatus::Alive
                } else {
                    vitagene_render::CellLifecycleStatus::Unknown
                };
                info.push_str(&format!(
                    "\n{} · {}",
                    tr(lang, "visual.lifecycle"),
                    localize::cell_lifecycle_label(lang, lifecycle)
                ));
                info.push_str(&format!(
                    "\n{} v{} · {pattern}",
                    tr(lang, "visual.palette_pattern"),
                    style.palette_version
                ));
                if let Some(secondary) =
                    localize::cell_visual_secondary_label(lang, style.mode, &input)
                {
                    info.push_str(&format!(
                        "\n{} {secondary}",
                        style.secondary_glyph.unwrap_or("◇")
                    ));
                }
            }
        }
        self.inspector_section_with_info(
            InspectorSection::VisualEncoding,
            self.inspector_section_summary(hud, InspectorSection::VisualEncoding),
            Some(info),
            body,
            cx,
        )
    }

    pub(crate) fn inspector_field_overlays_section(
        &self,
        hud: &Hud,
        cx: &mut Context<Self>,
    ) -> Div {
        let lang = self.ui.language;
        let overlay = &hud.field_overlay;
        let dev = self.ui.visual.dev_mode;
        let hit = px(self.metrics().min_hit_area());
        let mut body = div().flex().flex_col().gap_1().w_full().min_w_0();
        let mut row = div().flex().items_stretch().gap_1().w_full().min_w_0();
        for (index, (field_id, label_key)) in FIELD_LAYER_CHANNELS.into_iter().enumerate() {
            let active = self.field_layers.is_selected(field_id);
            let key = format!("field-layer-{field_id}");
            let label = tr(lang, label_key);
            let handle = a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Button);
            let focus = handle.clone();
            let button = div()
                .id(key.clone())
                .flex()
                .flex_1()
                .items_center()
                .min_w_0()
                .min_h(hit)
                .gap_1()
                .px_1()
                .py_1()
                .rounded_sm()
                .border_1()
                .cursor_pointer()
                .border_color(rgb(if active { TEAL } else { LINE }))
                .bg(rgb(if active { PANEL_ALT } else { PANEL }))
                .hover(|s| s.border_color(rgb(CYAN)))
                .text_xs()
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    window.focus(&focus, cx);
                    this.toggle_field_layer(field_id, cx);
                }))
                .child(
                    div()
                        .flex_none()
                        .text_color(rgb(if active { TEAL } else { MUTED }))
                        .child(if active { "✓" } else { "○" }),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(TEXT))
                        .child(label.clone()),
                );
            let button = a11y_ui::a11y_style_control(
                button,
                &handle,
                &key,
                gpui::Role::Button,
                label.clone(),
            )
            .aria_toggled(a11y_ui::toggled(active));
            row = row.child(attach_tooltip(button, label));
            if index % 2 == 1 {
                body = body.child(row);
                row = div().flex().items_stretch().gap_1().w_full().min_w_0();
            }
        }
        // The seventh channel shares its row with the reset action.
        let clear = Self::compact_button(
            "field-layer-clear",
            tr(lang, "inspector.clear_layers"),
            false,
            CYAN,
            cx,
            |this, _, cx| this.clear_field_layers(cx),
        )
        .min_h(hit)
        .min_w_0()
        .flex_1()
        .text_color(rgb(CYAN))
        .border_color(rgb(PANEL));
        body = body.child(row.child(clear));
        let mut info = tr(lang, "inspector.layer_help");
        if dev {
            info.push_str(&format!("\n{}\n{}", overlay.source_note, overlay.status));
        }
        let selected = self.field_layers.selected.len();
        let active = overlay.legends.len();
        let busy = FIELD_LAYER_CHANNELS
            .iter()
            .filter(|(id, _)| self.field_layers.busy_exhausted(*id))
            .map(|(_, key)| tr(lang, key))
            .collect::<Vec<_>>();
        let status = if selected == 0 {
            tr(lang, "inspector.layers_off")
        } else if let Some(grid) = self.field_layers.oversized_grid {
            localize::field_size_limit(lang, grid.width, grid.height)
        } else if !busy.is_empty() {
            tr_fmt(
                lang,
                "inspector.layers_busy",
                &[
                    &busy.join(", "),
                    &field_layers::FIELD_BUSY_MAX_ATTEMPTS.to_string(),
                ],
            )
        } else if self.field_layers.loading() {
            tr(lang, "inspector.layers_loading")
        } else if !overlay.available {
            tr(lang, "inspector.layers_waiting")
        } else {
            tr_fmt(
                lang,
                "inspector.layers_count",
                &[&active.to_string(), &overlay.max_layers.to_string()],
            )
        };
        body = body.child(
            div()
                .text_xs()
                .text_color(rgb(if selected == 0 {
                    MUTED
                } else if active == 0 || !busy.is_empty() {
                    AMBER
                } else {
                    TEAL
                }))
                .child(status),
        );
        if self.field_layers.limit_notice {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "field_layers.limit")),
            );
        }
        if let Some(error) = &self.field_layers.last_error {
            body = body.child(div().text_xs().text_color(rgb(AMBER)).child(if dev {
                format!("⚠ {error}")
            } else {
                tr(lang, "inspector.layers_error")
            }));
        }
        if !overlay.legends.is_empty() {
            let mut ramp = div()
                .flex()
                .h(scaled_rem(BASE_STATE_DOT_PX))
                .w_full()
                .rounded_full()
                .overflow_hidden();
            for step in 0..5 {
                let color = vitagene_render::field_ramp_color(step as f32 / 4.0);
                ramp = ramp.child(div().flex_1().h_full().bg(rgb(color.to_rgb_hex())));
            }
            body = body.child(ramp);
            for legend in &overlay.legends {
                let title = FIELD_LAYER_CHANNELS
                    .iter()
                    .find(|entry| entry.0 == legend.field_id)
                    .map(|(_, key)| tr(lang, key))
                    .unwrap_or_else(|| localize::field_legend_title(lang, legend));
                let range = localize::field_legend_range_label(lang, legend.range);
                let units = localize::field_legend_units_label(lang, legend);
                let stale = if legend.stale {
                    tr_fmt(lang, "field.legend.stale", &[&legend.tick.to_string()])
                } else {
                    String::new()
                };
                let metadata = format!(
                    "{}\n{}",
                    localize::field_legend_title(lang, legend),
                    localize::field_legend_metadata(lang, legend)
                );
                let line = div()
                    .id(format!(
                        "inspector-legend-{}-{}",
                        legend.field_id, legend.layer
                    ))
                    .text_xs()
                    .text_color(rgb(if legend.stale { AMBER } else { TEXT }))
                    .child(format!("{title} · {range} {units} {stale}"));
                body = body.child(attach_tooltip(line, metadata));
            }
        }
        if overlay.skipped_due_to_limit > 0 {
            body = body.child(div().text_xs().text_color(rgb(AMBER)).child(tr_fmt(
                lang,
                "field.skipped_limit",
                &[
                    &overlay.skipped_due_to_limit.to_string(),
                    &overlay.max_layers.to_string(),
                    &MAX_FIELD_OVERLAY_LAYERS.to_string(),
                ],
            )));
        }
        for reason in &overlay.unavailable {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!("◇ {reason}")),
            );
        }
        self.inspector_section_with_info(
            InspectorSection::FieldOverlays,
            self.inspector_section_summary(hud, InspectorSection::FieldOverlays),
            Some(info),
            body,
            cx,
        )
    }

    pub(crate) fn inspector_bonds_section(&self, hud: &Hud, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let mut info = tr(lang, "inspector.bonds_help");
        if self.ui.visual.dev_mode {
            info.push_str(&format!("\n{}", hud.bond_overlay.strain_note));
            for (_, note) in localize::bond_availability_lines(lang, &hud.bond_overlay.availability)
            {
                info.push_str(&format!("\n{note}"));
            }
        }
        let body = div().child(Self::metric_row(
            tr(lang, "inspector.bond_count"),
            if hud.has_frame {
                fmt_count(hud.total_bonds)
            } else {
                tr(lang, "inspector.layers_waiting")
            },
        ));
        self.inspector_section_with_info(
            InspectorSection::Bonds,
            self.inspector_section_summary(hud, InspectorSection::Bonds),
            Some(info),
            body,
            cx,
        )
    }

    pub(crate) fn inspector_genome_viewer_section(&self, hud: &Hud, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let state = &self.genome_view;
        let mut panel = div().flex().flex_col().gap_1().w_full().min_w_0();
        let summary = self.inspector_section_summary(hud, InspectorSection::GenomeViewer);
        let hit = px(self.metrics().min_hit_area());
        if let Some(view) = &hud.selected {
            if let Some(info) = &view.details {
                let genome = info.details.genome.clone();
                let digest = genome.digest.to_hex();
                let cell_id = view.state.reference.cell_id;
                let copy_hint = format!("{} · {digest}", tr(lang, "inspector.copy_digest"));
                let copy = Self::compact_button_with_hint(
                    "inspector-copy-genome",
                    format!("{}…  ⧉", short_hex(&digest, 8)),
                    copy_hint.clone(),
                    false,
                    CYAN,
                    cx,
                    move |_, _, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(digest.clone()))
                    },
                )
                .aria_label(copy_hint)
                .min_h(hit)
                .text_color(rgb(CYAN));
                panel = panel
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .child(copy)
                            .child(format!("ISA v{}", genome.isa_version)),
                    )
                    .child(Self::metric_row(
                        tr(lang, "inspector.birth_depth"),
                        info.details.birth_depth.to_string(),
                    ))
                    .child(
                        Self::compact_button(
                            "open-genome-lab",
                            format!("{} ↗", tr(lang, "inspector.open_lab")),
                            false,
                            CYAN,
                            cx,
                            move |this, _, cx| {
                                this.open_genome_lab(cx);
                                let loaded = this
                                    .genome_lab
                                    .base()
                                    .and_then(|base| base.genome_ref.as_ref());
                                if loaded != Some(&genome) {
                                    this.genome_lab_request_cell_import(
                                        cell_id,
                                        genome.clone(),
                                        cx,
                                    );
                                }
                            },
                        )
                        .min_h(hit)
                        .w_full()
                        .text_color(rgb(CYAN)),
                    );
            } else {
                panel = panel.child(
                    div()
                        .text_xs()
                        .text_color(rgb(AMBER))
                        .child(self.inspector_cell_status(view)),
                );
            }
        }
        if !self.ui.visual.dev_mode || state.genome.is_none() {
            return self.inspector_section_with_body(
                InspectorSection::GenomeViewer,
                summary,
                panel,
                cx,
            );
        }
        if state.pending_genome_request.is_some() {
            panel = panel.child(Self::metric_row("GetGenome", tr(lang, "genome.pending")));
        } else if let Some(len) = state.bytes_len {
            panel = panel
                .child(Self::metric_row(
                    tr(lang, "genome.vgen_bytes"),
                    tr(lang, "genome.bytes").replacen("{}", &len.to_string(), 1),
                ))
                .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                    "{}: {}",
                    tr(lang, "genome.raw_hex"),
                    state.bytes_preview
                )));
        } else if state.genome.is_some() {
            panel = panel.child(Self::metric_row(
                tr(lang, "genome.vgen_bytes"),
                tr(lang, "inspector.unavailable_short"),
            ));
        }
        if state.pending_disassembly_request.is_some() {
            panel = panel.child(Self::metric_row(
                tr(lang, "genome.disassembly"),
                tr(lang, "genome.pending"),
            ));
        } else if state.instructions.is_empty() {
            if state.genome.is_some() {
                panel = panel.child(Self::metric_row(
                    tr(lang, "genome.disassembly"),
                    tr(lang, "inspector.unavailable_short"),
                ));
            }
        } else {
            panel = panel.child(Self::metric_row(
                tr(lang, "genome.disassembly"),
                tr_fmt(
                    lang,
                    "genome.instructions_count",
                    &[&state.instructions.len().to_string()],
                ),
            ));
            let shown = state
                .instructions
                .iter()
                .take(MAX_GENOME_INSTRUCTIONS_SHOWN)
                .map(|instruction| {
                    div().text_xs().text_color(rgb(TEXT)).child(format!(
                        "0x{:04X} · {:08X} · {} {}",
                        instruction.address,
                        instruction.raw_word,
                        instruction.mnemonic,
                        instruction.operands
                    ))
                })
                .collect::<Vec<_>>();
            panel = panel.child(div().flex().flex_col().gap_1().children(shown));
            if state.instructions.len() > MAX_GENOME_INSTRUCTIONS_SHOWN {
                panel = panel.child(
                    div().text_xs().text_color(rgb(MUTED)).child(
                        tr(lang, "genome.showing_instructions")
                            .replacen("{}", &MAX_GENOME_INSTRUCTIONS_SHOWN.to_string(), 1)
                            .replacen("{}", &state.instructions.len().to_string(), 1),
                    ),
                );
            }
        }
        self.inspector_section_with_body(InspectorSection::GenomeViewer, summary, panel, cx)
    }

    pub(crate) fn inspector_live_debugger_section(&self, hud: &Hud, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let debug = &self.live_debugger;
        let selected = self.selected_cell_id();
        let mut panel = div().flex().flex_col().gap_2().child(Self::metric_row(
            tr(lang, "debugger.selected_cell"),
            selected
                .map(|id| format!("{} {id}", tr(lang, "debugger.cell")))
                .unwrap_or_else(|| tr(lang, "debugger.none")),
        ));
        let mode_buttons = TraceMode::ALL
            .into_iter()
            .map(|mode| {
                let active = debug.mode == mode;
                let id = match mode {
                    TraceMode::Off => "trace-mode-off",
                    TraceMode::Summary => "trace-mode-summary",
                    TraceMode::Instructions => "trace-mode-instructions",
                    TraceMode::StateChanges => "trace-mode-state-changes",
                    TraceMode::Full => "trace-mode-full",
                };
                Self::compact_button(
                    id,
                    tr(lang, mode.label_key()),
                    active,
                    CYAN,
                    cx,
                    move |this, _w, cx| {
                        this.set_trace_mode(mode, cx);
                    },
                )
            })
            .collect::<Vec<_>>();
        panel = panel.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "debugger.trace_mode")),
                )
                .children(mode_buttons)
                .child(Self::compact_button(
                    "trace-clear",
                    tr(lang, "debugger.clear_trace"),
                    false,
                    AMBER,
                    cx,
                    |this, _w, cx| this.clear_trace_entries(cx),
                )),
        );
        let subscription_text = match (&debug.subscription, debug.mode) {
            (Some(sub), _) => tr_fmt(
                lang,
                "debugger.subscription_value",
                &[
                    &sub.subscription_id.as_u64().to_string(),
                    &sub.capacity.to_string(),
                    &debug.dropped_count.to_string(),
                ],
            ),
            (None, TraceMode::Off) => tr(lang, "debugger.subscription_off"),
            (None, _) => tr(lang, "debugger.subscription_pending"),
        };
        panel = panel.child(Self::metric_row(
            tr(lang, "debugger.trace"),
            subscription_text,
        ));
        panel = panel.child(self.inspector_live_debugger_v2_rows(lang));
        if let Some(dropped) = &debug.last_trace_dropped {
            panel = panel.child(
                div().text_xs().text_color(rgb(AMBER)).child(
                    tr(lang, "debugger.trace_dropped")
                        .replacen("{}", &dropped.subscription_id.as_u64().to_string(), 1)
                        .replacen("{}", &dropped.dropped_count.to_string(), 1)
                        .replacen("{}", &dropped.oldest_available_sequence.to_string(), 1),
                ),
            );
        }
        if let Some(hit) = &debug.last_breakpoint_hit {
            panel = panel.child(
                div().text_xs().text_color(rgb(AMBER)).child(
                    tr(lang, "debugger.breakpoint_hit")
                        .replacen("{}", &hit.breakpoint_id.as_u64().to_string(), 1)
                        .replacen("{}", &hit.cell_id.to_string(), 1)
                        .replacen("{}", &hit.gene_index.to_string(), 1)
                        .replacen("{}", &hit.ip.to_string(), 1)
                        .replacen("{}", &hit.hit_tick.to_string(), 1),
                ),
            );
        }
        let v2_active = self.debugger_v2.trace_v2_supported == Some(true)
            || !self.debugger_v2.trace_v2_entries.is_empty();
        let entries_view = if debug.mode == TraceMode::Off {
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "debugger.trace_off_note"))
        } else if v2_active {
            self.debugger_v2_entries_view(lang)
        } else if debug.entries.is_empty() {
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "debugger.entries_empty"))
        } else {
            let rows = debug
                .entries
                .iter()
                .take(MAX_TRACE_ENTRIES_SHOWN)
                .map(|entry| {
                    let text = match debug.mode {
                        TraceMode::Summary => format!(
                            "t{} c{} g{} ip{} word 0x{:08X}",
                            entry.tick,
                            entry.cell_id,
                            entry.gene_index,
                            entry.ip_before,
                            entry.instruction_word
                        ),
                        _ => format!(
                            "#{} t{} c{} g{} ip{} word 0x{:08X} flags {}→{} fuel {}→{} energy {}→{} Δr{} Δm{} intent {:?} fault {:?}",
                            entry.sequence,
                            entry.tick,
                            entry.cell_id,
                            entry.gene_index,
                            entry.ip_before,
                            entry.instruction_word,
                            entry.flags_before,
                            entry.flags_after,
                            entry.fuel_before,
                            entry.fuel_after,
                            entry.energy_before_q16_16,
                            entry.energy_after_q16_16,
                            entry.register_deltas.len(),
                            entry.memory_deltas.len(),
                            entry.intent,
                            entry.fault
                        ),
                    };
                    div().text_xs().text_color(rgb(TEXT)).child(text)
                })
                .collect::<Vec<_>>();
            let mut list = div().flex().flex_col().gap_1().children(rows);
            if debug.entries.len() > MAX_TRACE_ENTRIES_SHOWN {
                list = list.child(
                    div().text_xs().text_color(rgb(MUTED)).child(
                        tr(lang, "debugger.showing_entries")
                            .replacen("{}", &MAX_TRACE_ENTRIES_SHOWN.to_string(), 1)
                            .replacen("{}", &debug.entries.len().to_string(), 1),
                    ),
                );
            }
            list
        };
        panel = panel.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div().text_xs().text_color(rgb(MUTED)).child(
                        tr(lang, "debugger.entries_count").replacen(
                            "{}",
                            &if v2_active {
                                self.debugger_v2.trace_v2_entries.len()
                            } else {
                                debug.entries.len()
                            }
                            .to_string(),
                            1,
                        ),
                    ),
                )
                .child(entries_view),
        );

        let bp_kinds: [(BreakpointSpecKindV1, &'static str, &'static str); 7] = [
            (
                BreakpointSpecKindV1::GeneEntry,
                "bp-add-gene",
                "debugger.bp.add.gene",
            ),
            (BreakpointSpecKindV1::Ip, "bp-add-ip", "debugger.bp.add.ip"),
            (
                BreakpointSpecKindV1::Opcode,
                "bp-add-opcode",
                "debugger.bp.add.opcode",
            ),
            (
                BreakpointSpecKindV1::RegisterChange,
                "bp-add-reg",
                "debugger.bp.add.register",
            ),
            (
                BreakpointSpecKindV1::Fault,
                "bp-add-fault",
                "debugger.bp.add.fault",
            ),
            (
                BreakpointSpecKindV1::IntentFormed,
                "bp-add-intent",
                "debugger.bp.add.intent",
            ),
            (
                BreakpointSpecKindV1::DivisionOrDeath,
                "bp-add-division",
                "debugger.bp.add.division",
            ),
        ];
        let bp_buttons = bp_kinds
            .into_iter()
            .map(|(kind, id, label_key)| {
                Self::compact_button(
                    id,
                    tr(lang, label_key),
                    false,
                    CYAN,
                    cx,
                    move |this, _w, cx| {
                        this.add_breakpoint_for_selected(kind, cx);
                    },
                )
            })
            .collect::<Vec<_>>();
        panel = panel.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "debugger.breakpoints")),
                )
                .children(bp_buttons)
                .child(Self::compact_button(
                    "bp-clear",
                    tr(lang, "debugger.clear_bps"),
                    false,
                    AMBER,
                    cx,
                    |this, _w, cx| this.clear_breakpoints(cx),
                )),
        );
        if debug.breakpoints.is_empty() {
            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "debugger.no_bps")),
            );
        } else {
            let rows = debug
                .breakpoints
                .iter()
                .map(|entry| {
                    let breakpoint_id = entry.id;
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(div().text_xs().text_color(rgb(TEXT)).child(tr_fmt(
                            lang,
                            "debugger.breakpoint_row",
                            &[
                                &entry.id.as_u64().to_string(),
                                &format_breakpoint_spec_localized(lang, &entry.spec),
                                &tr(
                                    lang,
                                    if entry.enabled {
                                        "debugger.bp.enabled"
                                    } else {
                                        "debugger.bp.disabled"
                                    },
                                ),
                            ],
                        )))
                        .child(Self::compact_button(
                            format!("bp-remove-row-{}", breakpoint_id.as_u64()),
                            tr(lang, "debugger.remove"),
                            false,
                            AMBER,
                            cx,
                            move |this, _w, cx| this.remove_breakpoint_row(breakpoint_id, cx),
                        ))
                })
                .collect::<Vec<_>>();
            panel = panel.child(div().flex().flex_col().gap_1().children(rows));
        }
        let summary = self.inspector_section_summary(hud, InspectorSection::LiveDebugger);
        self.inspector_section_with_body(InspectorSection::LiveDebugger, summary, panel, cx)
    }

    pub(crate) fn inspector_unavailable_section(&self, _hud: &Hud, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let mut body = div().flex().flex_col().gap_2();
        if self.selected_cell_id().is_none() {
            body = body.child(Self::inspector_unavailable(lang));
        }
        if !self.ui.layout.is_collapsed(PanelId::LiveDebugger) {
            let mut debugger_unavailable = div().flex().flex_col().gap_1().child(
                div()
                    .text_xs()
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "debugger.unavailable_v1")),
            );
            for &(label_key, value_key) in DEBUGGER_UNAVAILABLE_ROWS {
                debugger_unavailable = debugger_unavailable
                    .child(Self::metric_row(tr(lang, label_key), tr(lang, value_key)));
            }
            debugger_unavailable = debugger_unavailable.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "debugger.note")),
            );
            body = body.child(debugger_unavailable);
        }
        let summary = tr_fmt(
            lang,
            "inspector.summary.unavailable",
            &[&self.inspector_unavailable_item_count().to_string()],
        );
        self.inspector_section_with_body(InspectorSection::Unavailable, summary, body, cx)
    }
}

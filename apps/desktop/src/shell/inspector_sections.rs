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
        if !self.ui.visual.dev_mode {
            let mut body = div().flex().flex_col().gap_2().child(
                div()
                    .text_xs()
                    .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                    .text_color(rgb(MUTED))
                    .child(tr(
                        lang,
                        if mode == CellColorMode::PhenotypeNatural {
                            "visual.mode.phenotype_natural.desc_game"
                        } else {
                            "visual.description_game"
                        },
                    )),
            );
            let mut mode_row = div().flex().flex_wrap().items_center().gap_2();
            for candidate in CellColorMode::ALL {
                let active = candidate == mode;
                let marker = if active { "●" } else { "○" };
                let label = format!(
                    "{marker} {} {}",
                    candidate.glyph(),
                    tr(lang, visual_mode_game_key(candidate))
                );
                mode_row = mode_row.child(Self::compact_button(
                    Self::color_mode_button_id(candidate),
                    label,
                    active,
                    CYAN,
                    cx,
                    move |this, _window, cx| this.set_color_mode(candidate, cx),
                ));
            }
            body = body.child(mode_row);
            let summary = self.inspector_section_summary(hud, InspectorSection::VisualEncoding);
            return self.inspector_section_with_body(
                InspectorSection::VisualEncoding,
                summary,
                body,
                cx,
            );
        }
        let mut body = div().flex().flex_col().gap_2().child(
            div()
                .text_xs()
                .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                .text_color(rgb(MUTED))
                .child(localize::cell_color_mode_description(lang, mode)),
        );

        let mut mode_row = div().flex().flex_wrap().items_center().gap_2();
        for candidate in CellColorMode::ALL {
            let active = candidate == mode;
            let marker = if active { "●" } else { "○" };
            let label = format!(
                "{marker} {} {}",
                candidate.glyph(),
                tr(lang, visual_mode_key(candidate))
            );
            mode_row = mode_row.child(Self::compact_button(
                Self::color_mode_button_id(candidate),
                label,
                active,
                CYAN,
                cx,
                move |this, _window, cx| this.set_color_mode(candidate, cx),
            ));
        }
        body = body.child(mode_row);

        if mode == CellColorMode::PhenotypeNatural {
            body = body
                .child(
                    div()
                        .text_xs()
                        .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "phenotype.legend")),
                )
                .child(Self::metric_row(
                    tr(lang, "phenotype.shape"),
                    CellWallShape::ALL
                        .iter()
                        .map(|shape| {
                            format!(
                                "{} {}",
                                shape.glyph(),
                                localize::cell_wall_shape_label(lang, *shape)
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(" · "),
                ));
        }

        if let Some(style) = &hud.selected_visual {
            let visual_input = hud
                .selected
                .as_ref()
                .map(Self::selected_visual_input)
                .unwrap_or_default();
            let style_label = localize::cell_visual_label(lang, style, &visual_input);
            let status_color = if style.available { TEAL } else { AMBER };
            let status_label = if style.available {
                tr(lang, "visual.available")
            } else {
                tr(lang, "visual.unavailable")
            };
            let mut style_chip = div()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(rgb(status_color))
                .text_xs()
                .text_color(rgb(status_color))
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .child(style.glyph.to_string()),
                )
                .child(div().child(status_label));
            if !style.available {
                style_chip = style_chip.border_dashed();
            }
            body = body
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .size(px(self.metrics().swatch_size()))
                                .rounded_sm()
                                .bg(rgb(style.color.to_rgb_hex())),
                        )
                        .child(div().text_xs().text_color(rgb(TEXT)).child(style_label)),
                )
                .child(style_chip)
                .child(Self::metric_row(
                    tr(lang, "visual.mode_label"),
                    format!("{} {}", style.glyph, tr(lang, visual_mode_key(style.mode))),
                ))
                .child(Self::metric_row(
                    tr(lang, "visual.palette_pattern"),
                    format!(
                        "v{} · {}",
                        style.palette_version,
                        localize::visual_pattern_label(lang, style.pattern)
                    ),
                ));
            if let Some(secondary_label) =
                localize::cell_visual_secondary_label(lang, style.mode, &visual_input)
            {
                body = body.child(Self::metric_row(
                    tr(lang, "visual.secondary"),
                    format!(
                        "{} · {}",
                        style.secondary_glyph.unwrap_or("◇"),
                        secondary_label
                    ),
                ));
            }
            if let Some(reason) =
                localize::cell_visual_unavailable_reason(lang, style, &visual_input)
            {
                body = body.child(Self::metric_row(
                    tr(lang, "visual.unavailable_reason"),
                    reason,
                ));
            }
        } else {
            body = body.child(Self::metric_row(
                tr(lang, "visual.selected_cell"),
                tr(lang, "visual.no_selection_hint"),
            ));
        }

        let lifecycle = CellLifecycleStatus::Unknown;
        body = body.child(Self::metric_row(
            tr(lang, "visual.lifecycle"),
            format!(
                "{} {} · {} {}",
                lifecycle.glyph(),
                localize::cell_lifecycle_label(lang, lifecycle),
                tr(lang, "visual.pattern_label"),
                localize::visual_pattern_label(lang, lifecycle.pattern())
            ),
        ));
        let summary = self.inspector_section_summary(hud, InspectorSection::VisualEncoding);
        self.inspector_section_with_body(InspectorSection::VisualEncoding, summary, body, cx)
    }

    pub(crate) fn inspector_field_overlays_section(
        &self,
        hud: &Hud,
        cx: &mut Context<Self>,
    ) -> Div {
        // Field overlays: legend + honest unavailable/skip state.
        let field_color = if hud.field_overlay.available {
            TEAL
        } else {
            AMBER
        };
        let mut field_chip = div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(field_color))
            .text_xs()
            .text_color(rgb(field_color))
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(if hud.field_overlay.available {
                        "✓"
                    } else {
                        "◇"
                    }),
            )
            .child(div().child(hud.field_overlay.status.clone()));
        if !hud.field_overlay.available {
            field_chip = field_chip.border_dashed();
        }
        let lang = self.ui.language;
        let mut body = div().flex().flex_col().gap_2().child(field_chip).child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(hud.field_overlay.source_note.clone()),
        );
        let mut layer_buttons = div().flex().flex_wrap().gap_1();
        for (field_id, label_key) in FIELD_LAYER_CHANNELS {
            let active = self.field_layers.is_selected(field_id);
            let color = if active { TEAL } else { MUTED };
            let border = if active { TEAL } else { LINE };
            let key = format!("field-layer-{field_id}");
            let channel_label = tr(lang, label_key);
            let label = format!("{} {}", if active { "●" } else { "○" }, channel_label);
            let handle = a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Button);
            let focus_for_click = handle.clone();
            let button = div()
                .id(SharedString::from(key.clone()))
                .px_2()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(rgb(border))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    window.focus(&focus_for_click, cx);
                    this.toggle_field_layer(field_id, cx);
                }))
                .child(div().text_xs().text_color(rgb(color)).child(label));
            let button = a11y_ui::a11y_style_control(
                button,
                &handle,
                &key,
                gpui::Role::Button,
                channel_label,
            )
            .aria_toggled(a11y_ui::toggled(active));
            layer_buttons = layer_buttons.child(button);
        }
        let mut picker = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "field_layers.pick")),
            )
            .child(layer_buttons)
            .child({
                let handle = a11y_ui::a11y_focus_handle(
                    cx,
                    "field-layer-clear",
                    a11y_ui::ControlKind::Button,
                );
                let focus_for_click = handle.clone();
                let clear_label = tr(lang, "field_layers.clear");
                let button = div()
                    .id("field-layer-clear")
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(LINE))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        window.focus(&focus_for_click, cx);
                        this.clear_field_layers(cx);
                    }))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(clear_label.clone()),
                    );
                a11y_ui::a11y_style_control(
                    button,
                    &handle,
                    "field-layer-clear",
                    gpui::Role::Button,
                    clear_label,
                )
            });
        if self.field_layers.limit_notice {
            picker = picker.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "field_layers.limit")),
            );
        }
        if self.field_layers.loading {
            picker = picker.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "field_layers.loading")),
            );
        }
        if let Some(error) = &self.field_layers.last_error {
            picker = picker.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!("◇ {error}")),
            );
        }
        body = body.child(picker);
        if !hud.field_overlay.legends.is_empty() {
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
            for legend in &hud.field_overlay.legends {
                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(LINE))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT))
                                .child(localize::field_legend_title(lang, legend)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                                .text_color(rgb(MUTED))
                                .child(localize::field_legend_metadata(lang, legend)),
                        ),
                );
            }
        }
        if hud.field_overlay.skipped_due_to_limit > 0 {
            body = body.child(div().text_xs().text_color(rgb(MUTED)).child(tr_fmt(
                lang,
                "field.skipped_limit",
                &[
                    &hud.field_overlay.skipped_due_to_limit.to_string(),
                    &hud.field_overlay.max_layers.to_string(),
                    &MAX_FIELD_OVERLAY_LAYERS.to_string(),
                ],
            )));
        }
        for reason in &hud.field_overlay.unavailable {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!("◇ {reason}")),
            );
        }
        let summary = self.inspector_section_summary(hud, InspectorSection::FieldOverlays);
        self.inspector_section_with_body(InspectorSection::FieldOverlays, summary, body, cx)
    }

    pub(crate) fn inspector_bonds_section(&self, hud: &Hud, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        // Bonds/signals/transport availability (no fake flow from strain).
        let mut body = div().flex().flex_col().gap_2().child(
            div()
                .text_xs()
                .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                .text_color(rgb(MUTED))
                .child(hud.bond_overlay.strain_note.clone()),
        );
        for (available, line) in
            localize::bond_availability_lines(lang, &hud.bond_overlay.availability)
        {
            body = body.child(
                div()
                    .text_xs()
                    .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                    .text_color(rgb(if available { TEAL } else { MUTED }))
                    .child(format!("{} {line}", if available { "✓" } else { "◇" })),
            );
        }
        let summary = self.inspector_section_summary(hud, InspectorSection::Bonds);
        self.inspector_section_with_body(InspectorSection::Bonds, summary, body, cx)
    }

    pub(crate) fn inspector_genome_viewer_section(&self, hud: &Hud, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let state = &self.genome_view;
        let mut panel = div().flex().flex_col().gap_2();
        if let Some(genome) = &state.genome {
            panel = panel
                .child(Self::metric_row(
                    tr(lang, "genome.digest"),
                    short_hex(&genome.digest.to_hex(), 24),
                ))
                .child(Self::metric_row(
                    tr(lang, "genome.isa_vgen"),
                    tr_fmt(
                        lang,
                        "genome.isa_vgen_value",
                        &[&genome.isa_version.to_string()],
                    ),
                ));
        } else {
            panel = panel.child(Self::metric_row(
                tr(lang, "genome.label"),
                tr(lang, "inspector.unavailable_short"),
            ));

            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "genome.select_hint")),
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
        panel = panel.child(Self::compact_button(
            "open-genome-lab",
            tr(lang, "lab.open_button"),
            false,
            CYAN,
            cx,
            |this, _w, cx| this.open_genome_lab(cx),
        ));
        let summary = self.inspector_section_summary(hud, InspectorSection::GenomeViewer);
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

#[allow(unused_imports)]
use crate::*;

impl VitageneDesktop {
    pub(crate) fn inspector_selected(
        &self,
        hud: &Hud,
        view: &SelectedView,
        cx: &mut Context<Self>,
    ) -> Div {
        let lang = self.ui.language;
        let selection_summary = self.inspector_section_summary(hud, InspectorSection::Selection);
        let getcell_summary = self.inspector_section_summary(hud, InspectorSection::GetCell);
        let simframe_summary = self.inspector_section_summary(hud, InspectorSection::SimFrame);
        let cell = &view.cell;
        let details = view.details.as_ref();
        let palette_index = usize::from(cell.kind) % GLOW_PALETTE.len();
        let palette_color = rgb(GLOW_PALETTE[palette_index].to_rgb_hex());
        let status_visual = Self::selection_visual(view.current_present, view.stale);
        let status_text = status_visual.label;
        let status_color = status_visual.color;
        let status_glyph = status_visual.glyph;
        let mut status_chip = div()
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
            .child(div().font_weight(FontWeight::BOLD).child(status_glyph))
            .child(div().child(status_text));
        if status_visual.dashed {
            status_chip = status_chip.border_dashed();
        }
        let x_raw = details.map(|d| d.details.x_q16_16).unwrap_or(cell.x_q16_16);
        let y_raw = details.map(|d| d.details.y_q16_16).unwrap_or(cell.y_q16_16);
        let vx_raw = details
            .map(|d| d.details.vx_q16_16)
            .unwrap_or(cell.vx_q16_16);
        let vy_raw = details
            .map(|d| d.details.vy_q16_16)
            .unwrap_or(cell.vy_q16_16);
        let radius_raw = details
            .map(|d| d.details.radius_q16_16)
            .unwrap_or(cell.radius_q16_16);
        let energy_raw = details
            .map(|d| d.details.energy_q16_16)
            .unwrap_or(cell.energy_q16_16);
        let x = fixed_to_f32(x_raw);
        let y = fixed_to_f32(y_raw);
        let radius = fixed_to_f32(radius_raw);
        let vx = fixed_to_f32(vx_raw);
        let vy = fixed_to_f32(vy_raw);
        let reference = &view.state.reference;

        let mut metrics = div().flex().flex_col().flex_none();
        metrics = metrics.child(Self::energy_row(lang, energy_raw));
        metrics = metrics.child(Self::metric_row(
            tr(lang, "inspector.position"),
            format!("x {x:+.3} · y {y:+.3} u"),
        ));
        metrics = metrics.child(Self::metric_row(
            tr(lang, "inspector.position_raw"),
            format!("x {x_raw} · y {y_raw}"),
        ));
        metrics = metrics.child(Self::metric_row(
            tr(lang, "inspector.radius"),
            format!("{radius:.3} u · raw {radius_raw}"),
        ));
        metrics = metrics.child(Self::metric_row(
            tr(lang, "inspector.velocity"),
            format!("vx {vx:+.3} · vy {vy:+.3}"),
        ));
        metrics = metrics.child(Self::metric_row(
            tr(lang, "inspector.velocity_raw"),
            format!("vx {vx_raw} · vy {vy_raw}"),
        ));

        let genome_text = details
            .map(|d| {
                format!(
                    "isa v{} · {}…",
                    d.details.genome.isa_version,
                    short_hex(&d.details.genome.digest.to_hex(), 16)
                )
            })
            .unwrap_or_else(|| tr(lang, "inspector.genome_unavailable"));
        let integrity_text = details
            .map(|d| {
                format!(
                    "{:.4} · raw {}",
                    d.details.integrity_q16_16 as f32 / 65_536.0,
                    d.details.integrity_q16_16
                )
            })
            .unwrap_or_else(|| tr(lang, "inspector.unavailable_short"));
        let age_text = details
            .map(|d| format!("{} {}", d.details.age_ticks, tr(lang, "unit.ticks")))
            .unwrap_or_else(|| tr(lang, "inspector.unavailable_short"));
        let birth_depth_text = details
            .map(|d| d.details.birth_depth.to_string())
            .unwrap_or_else(|| tr(lang, "inspector.unavailable_short"));
        let orientation_text = details
            .map(|d| {
                tr(lang, "inspector.not_tracked").replacen(
                    "{}",
                    &d.details.orientation_q16_16.to_string(),
                    1,
                )
            })
            .unwrap_or_else(|| tr(lang, "inspector.unavailable_short"));
        let phenotype_text = details
            .map(|d| {
                tr(lang, "inspector.not_evaluated").replacen(
                    "{}",
                    &d.details.phenotype_q16_16.to_string(),
                    1,
                )
            })
            .unwrap_or_else(|| tr(lang, "inspector.unavailable_short"));
        let bonds_details_text = details
            .map(|d| {
                if d.details.bond_ids.is_empty() {
                    "0".to_string()
                } else {
                    let ids: Vec<String> = d
                        .details
                        .bond_ids
                        .iter()
                        .take(4)
                        .map(u64::to_string)
                        .collect();
                    let suffix = if d.details.bond_ids.len() > 4 {
                        "…"
                    } else {
                        ""
                    };
                    format!(
                        "{} · [{}{}]",
                        d.details.bond_ids.len(),
                        ids.join(", "),
                        suffix
                    )
                }
            })
            .unwrap_or_else(|| tr(lang, "inspector.unavailable_short"));
        let get_cell_metrics = div()
            .flex()
            .flex_col()
            .flex_none()
            .child(Self::metric_row(
                tr(lang, "inspector.query"),
                view.query_note.clone(),
            ))
            .child(Self::metric_row(
                tr(lang, "inspector.genome_ref"),
                genome_text,
            ))
            .child(Self::metric_row(
                tr(lang, "inspector.integrity"),
                integrity_text,
            ))
            .child(Self::metric_row(tr(lang, "inspector.age"), age_text))
            .child(Self::metric_row(
                tr(lang, "inspector.birth_depth"),
                birth_depth_text,
            ))
            .child(Self::metric_row(
                tr(lang, "inspector.orientation"),
                orientation_text,
            ))
            .child(Self::metric_row(
                tr(lang, "inspector.phenotype"),
                phenotype_text,
            ))
            .child(Self::metric_row(
                tr(lang, "inspector.bonds_getcell"),
                bonds_details_text,
            ))
            .child(Self::metric_row(
                tr(lang, "inspector.omitted"),
                "VM registers/trace, resources, sensors, organism",
            ));

        let mut frame_metrics = div()
            .flex()
            .flex_col()
            .flex_none()
            .child(Self::metric_row(
                tr(lang, "inspector.kind_flags"),
                format!("kind {} · flags 0x{:04X}", cell.kind, cell.visual_flags),
            ))
            .child(Self::metric_row(
                tr(lang, "inspector.phenotype_render"),
                format!(
                    "idx {} · render_id {}",
                    cell.phenotype_color_index, cell.render_id
                ),
            ))
            .child(Self::metric_row(
                tr(lang, "inspector.bonds_frame"),
                format!("{}", view.bond_count),
            ));
        let lod_text = match (view.view_tier, view.view_visible) {
            (Some(tier), true) => format!("{} · visible", tier.label()),
            _ => "culled / off-screen".to_string(),
        };
        frame_metrics =
            frame_metrics.child(Self::metric_row(tr(lang, "inspector.view_lod"), lod_text));
        frame_metrics = frame_metrics.child(Self::metric_row(
            tr(lang, "inspector.unavailable_gaps"),
            "Resources N/F/B/M/X · VM/trace · Sensors · Organism",
        ));

        let snapshot_line = if let Some(d) = details {
            let relation = if d.matches_current {
                tr(lang, "inspector.matches_live")
            } else {
                tr(lang, "inspector.cached")
            };
            format!(
                "GetCell #{} · tick {} · rev {} · epoch {} · {}",
                d.details.cell_id,
                d.snapshot.tick,
                d.snapshot.revision,
                d.snapshot.world_epoch,
                relation
            )
        } else {
            format!(
                "frame #{} · tick {} · rev {} · epoch {} · {}",
                view.state.frame_id,
                reference.tick,
                reference.revision,
                reference.world_epoch,
                view.state.frame_state.name()
            )
        };
        let identity_line = format!(
            "world {}… · branch {}… · cell {}",
            short_hex(&reference.world_id.to_hex(), 8),
            short_hex(&reference.branch_id.to_hex(), 8),
            reference.cell_id
        );
        let current_line = match (view.current_tick, view.current_revision) {
            (Some(tick), Some(revision)) => {
                let presence = if view.current_present {
                    tr(lang, "inspector.alive")
                } else {
                    tr(lang, "inspector.not_present")
                };
                format!("tick {tick} · rev {revision} · {presence}")
            }
            _ => tr(lang, "inspector.no_current_frame"),
        };

        // Selection identity/status stays visible regardless of section state;
        // only detailed rows live inside collapsible sections.
        let selection_header = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .size(px(self.metrics().swatch_size()))
                            .rounded_sm()
                            .bg(palette_color),
                    )
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(TEXT))
                            .child(format!(
                                "{} #{}",
                                tr(lang, "inspector.cell"),
                                reference.cell_id
                            )),
                    ),
            )
            .child(status_chip)
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("snapshot-bound SelectionRef · GetCell + SimFrameV1"),
            );
        let selection_section = self.inspector_section_with_body(
            InspectorSection::Selection,
            selection_summary,
            metrics,
            cx,
        );
        let getcell_section = self.inspector_section_with_body(
            InspectorSection::GetCell,
            getcell_summary,
            get_cell_metrics,
            cx,
        );
        let snapshot_block = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "inspector.snapshot")),
            )
            .child(div().text_xs().text_color(rgb(TEXT)).child(snapshot_line))
            .child(div().text_xs().text_color(rgb(MUTED)).child(identity_line))
            .child(
                div()
                    .text_xs()
                    .text_color(if view.current_present {
                        rgb(MUTED)
                    } else {
                        rgb(AMBER)
                    })
                    .child(current_line),
            );
        let simframe_body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(frame_metrics)
            .child(snapshot_block);
        let simframe_section = self.inspector_section_with_body(
            InspectorSection::SimFrame,
            simframe_summary,
            simframe_body,
            cx,
        );
        let vm_section = self.inspector_vm_section(hud, cx);
        let regulation_section = self.inspector_regulation_section(hud, cx);
        let energy_section = self.inspector_energy_section(hud, cx);
        let selection_actions = div()
            .flex()
            .items_center()
            .gap_2()
            .child(Self::pill_button(
                "focus-selection",
                tr(lang, "inspector.focus_button"),
                false,
                CYAN,
                cx,
                |this, _window, cx| this.focus_selection(cx),
            ))
            .child(Self::pill_button(
                "clear-selection",
                tr(lang, "inspector.clear_button"),
                false,
                CYAN,
                cx,
                |this, _window, cx| this.clear_selection_inner(cx),
            ));

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(selection_header)
            .child(selection_section)
            .child(getcell_section)
            .child(simframe_section)
            .child(vm_section)
            .child(regulation_section)
            .child(energy_section)
            .child(selection_actions)
    }

    pub(crate) fn inspector_unavailable(lang: Language) -> Div {
        let unavailable = tr(lang, "inspector.unavailable_short");
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "inspector.unavailable_title")),
            )
            .child(Self::metric_row("Resources N/F/B/M/X", unavailable.clone()))
            .child(Self::metric_row(
                "VM / registers / trace",
                unavailable.clone(),
            ))
            .child(Self::metric_row(
                "Sensors / ActionResolution",
                unavailable.clone(),
            ))
            .child(Self::metric_row("Organism", unavailable))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "inspector.unavailable_note")),
            )
    }
}

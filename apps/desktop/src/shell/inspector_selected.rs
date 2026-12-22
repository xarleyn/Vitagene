#[allow(unused_imports)]
use crate::*;

impl DesktopRuntime {
    /// The protocol digest identifies the entire assembled genome. A shared
    /// phenotype is not sufficient evidence for a reference name.
    pub(crate) fn inspector_reference_name(lang: Language, genome: &GenomeRefV1) -> Option<String> {
        static CATALOG: std::sync::OnceLock<Vec<(GenomeRefV1, String)>> =
            std::sync::OnceLock::new();
        let catalog = CATALOG.get_or_init(|| {
            let isa = u32::from(vitagene_genome::ISA_VERSION);
            crate::genome_lab::library_genomes()
                .iter()
                .filter_map(|(name, source)| {
                    let bytes = vitagene_genome::assemble(source).ok()?.encode().ok()?;
                    let digest = vitagene_protocol::dto::GenomeV1::compute_genome_hash(isa, &bytes);
                    Some((GenomeRefV1::new(isa, digest), format!("lab.library.{name}")))
                })
                .collect()
        });
        let mut matches = catalog.iter().filter(|(reference, _)| reference == genome);
        let (_, key) = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        Some(tr(lang, key))
    }

    /// Prefer the current frame over stale details from the periodic query.
    pub(crate) fn inspector_energy_raw(view: &SelectedView) -> i32 {
        view.details
            .as_ref()
            .filter(|data| data.matches_current)
            .map_or(view.cell.energy_q16_16, |data| data.details.energy_q16_16)
    }

    pub(crate) fn inspector_cell_status(&self, view: &SelectedView) -> String {
        let lang = self.ui.language;
        if let Some(info) = &view.details {
            return if info.matches_current {
                String::new()
            } else {
                tr_fmt(
                    lang,
                    "inspector.data_tick",
                    &[&info.snapshot.tick.to_string()],
                )
            };
        }
        if view.query_error.is_some() || !view.current_present {
            tr(lang, "inspector.no_cell_data")
        } else if self.pending_cell_query.is_some() || self.pending_cell_query_retry.is_some() {
            tr(lang, "inspector.await_cell")
        } else {
            tr(lang, "inspector.no_cell_data")
        }
    }

    pub(crate) fn inspector_passport(
        &self,
        hud: &Hud,
        view: &SelectedView,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.ui.language;
        let hit = px(self.metrics().min_hit_area());
        let status = Self::selection_visual_for(lang, view.current_present, view.stale);
        let state = if !view.current_present {
            "inspector.not_in_frame"
        } else if view.stale {
            "inspector.stale"
        } else {
            "inspector.live"
        };
        let cell = &view.cell;
        let color = hud
            .selected_visual
            .as_ref()
            .filter(|style| style.available)
            .map(|style| style.color.to_rgb_hex())
            .unwrap_or_else(|| {
                GLOW_PALETTE[usize::from(cell.kind) % GLOW_PALETTE.len()].to_rgb_hex()
            });
        let heading = format!(
            "{} #{}",
            tr(lang, "inspector.cell"),
            view.state.reference.cell_id
        );
        let mut header = div()
            .id("inspector-passport")
            .debug_selector(|| "inspector-passport".into())
            .flex()
            .flex_none()
            .flex_col()
            .gap_1()
            .w_full()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .size(px(self.metrics().swatch_size()))
                            .rounded_sm()
                            .bg(rgb(color)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(TEXT))
                            .child(heading),
                    )
                    .child(div().text_xs().text_color(rgb(status.color)).child(format!(
                        "{} {}",
                        status.glyph,
                        tr(lang, state)
                    ))),
            );
        let mut identity = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(rgb(TEXT));
        if let Some(info) = &view.details {
            if let Some(name) = Self::inspector_reference_name(lang, &info.details.genome) {
                identity = identity.child(
                    div()
                        .text_color(rgb(CYAN))
                        .font_weight(FontWeight::BOLD)
                        .child(name),
                );
            }
            identity = identity.child(tr_fmt(
                lang,
                "inspector.age_ticks",
                &[&info.details.age_ticks.to_string()],
            ));
        }
        let note = self.inspector_cell_status(view);
        if !note.is_empty() {
            identity = identity.child(div().text_color(rgb(AMBER)).child(note));
        }
        let xy = format!(
            "x {:+.2}  ·  y {:+.2}",
            fixed_to_f32(cell.x_q16_16),
            fixed_to_f32(cell.y_q16_16)
        );
        header = header
            .child(identity)
            .child(div().text_xs().text_color(rgb(TEXT)).child(xy));
        let follow = self.ui.follow_selection;
        let controls = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .items_center()
            .min_w_0()
            .child(
                Self::compact_button_with_hint(
                    "focus-selection",
                    tr(lang, "inspector.focus_short"),
                    tr(lang, "inspector.focus_button"),
                    false,
                    CYAN,
                    cx,
                    |this, _, cx| this.focus_selection(cx),
                )
                .min_h(hit)
                .text_color(rgb(TEXT)),
            )
            .child(
                Self::compact_button_with_hint(
                    "follow-selection-button",
                    format!(
                        "{} {}",
                        if follow { "✓" } else { "○" },
                        tr(lang, "inspector.follow_short")
                    ),
                    format!("{} · Ctrl+Shift+O", tr(lang, "inspector.follow_selection")),
                    follow,
                    TEAL,
                    cx,
                    |this, _, cx| this.toggle_follow_selection(cx),
                )
                .min_h(hit)
                .text_color(rgb(if follow { TEAL } else { TEXT })),
            )
            .child(
                Self::compact_button_with_hint(
                    "lineage-open-inspector",
                    tr(lang, "lineage.open_button"),
                    tr(lang, "lineage.open_hint"),
                    false,
                    CYAN,
                    cx,
                    |this, _window, cx| this.lineage_open_from_inspector(cx),
                )
                .min_h(hit)
                .text_color(rgb(CYAN)),
            )
            .child(
                Self::compact_button_with_hint(
                    "clear-selection",
                    tr(lang, "inspector.clear_short"),
                    tr(lang, "inspector.clear_button"),
                    false,
                    CYAN,
                    cx,
                    |this, window, cx| {
                        this.clear_selection_inner(cx);
                        window.focus(&this.focus_handle, cx);
                    },
                )
                .min_h(hit)
                .text_color(rgb(TEXT)),
            );
        header.child(controls)
    }

    pub(crate) fn inspector_selected(
        &self,
        hud: &Hud,
        view: &SelectedView,
        cx: &mut Context<Self>,
    ) -> Vec<(InspectorSection, Div)> {
        let lang = self.ui.language;
        let dev_mode = self.ui.visual.dev_mode;
        let selection_summary = self.inspector_section_summary(hud, InspectorSection::Selection);
        let getcell_summary = self.inspector_section_summary(hud, InspectorSection::GetCell);
        let simframe_summary = self.inspector_section_summary(hud, InspectorSection::SimFrame);
        let cell = &view.cell;
        let details = view.details.as_ref();
        let reference = &view.state.reference;
        let capacity = self
            .frames
            .current_frame
            .as_deref()
            .filter(|frame| reference.matches_context(frame))
            .and_then(|frame| self.bridge.world_configuration(frame))
            .map(|config| config.metabolism.max_energy_raw);
        let mut metrics =
            div()
                .flex()
                .flex_col()
                .gap_1()
                .flex_none()
                .min_w_0()
                .child(Self::energy_row(
                    lang,
                    Self::inspector_energy_raw(view),
                    capacity,
                    dev_mode,
                ));
        if let Some(info) = details {
            let raw = info.details.integrity_q16_16;
            let integrity = f64::from(raw) / 65_536.0;
            let label = tr(lang, "inspector.integrity_short");
            let value = format!("{integrity:.4} · {:.1}%", integrity * 100.0);
            metrics = metrics
                .child(vitagene_ui_kit::KeyValueRow::new(
                    label.clone(),
                    value.clone(),
                ))
                .child(
                    vitagene_ui_kit::ProgressBar::new("inspector-integrity-bar", integrity as f32)
                        .aria_label(label)
                        .aria_value(value)
                        .tone(vitagene_ui_kit::StatusTone::Positive)
                        .w_full(),
                );
        }
        let bond_count = details.filter(|info| info.matches_current).map_or_else(
            || view.bond_count.to_string(),
            |info| info.details.bond_ids.len().to_string(),
        );
        metrics = metrics.child(Self::metric_row(
            tr(lang, "inspector.bond_count"),
            bond_count,
        ));
        if dev_mode {
            let x_raw = cell.x_q16_16;
            let y_raw = cell.y_q16_16;
            let radius_raw = cell.radius_q16_16;
            let vx_raw = cell.vx_q16_16;
            let vy_raw = cell.vy_q16_16;
            metrics = metrics
                .child(Self::metric_row(
                    tr(lang, "inspector.position_raw"),
                    format!("x {x_raw} · y {y_raw}"),
                ))
                .child(Self::metric_row(
                    tr(lang, "inspector.radius"),
                    format!("{:.3} u · raw {radius_raw}", fixed_to_f32(radius_raw)),
                ))
                .child(Self::metric_row(
                    tr(lang, "inspector.velocity"),
                    format!(
                        "vx {:+.3} · vy {:+.3}",
                        fixed_to_f32(vx_raw),
                        fixed_to_f32(vy_raw)
                    ),
                ))
                .child(Self::metric_row(
                    tr(lang, "inspector.velocity_raw"),
                    format!("vx {vx_raw} · vy {vy_raw}"),
                ));
        }
        let selection_section = self.inspector_section_with_body(
            InspectorSection::Selection,
            selection_summary,
            metrics,
            cx,
        );
        let mut selected = vec![(InspectorSection::Selection, selection_section)];
        if !self.ui.layout.is_collapsed(PanelId::GenomeViewer) {
            selected.push((
                InspectorSection::GenomeViewer,
                self.inspector_genome_viewer_section(hud, cx),
            ));
        }
        if !dev_mode {
            return selected;
        }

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
                tr(lang, "inspector.omitted.value"),
            ));

        let mut frame_metrics = div()
            .flex()
            .flex_col()
            .flex_none()
            .child(Self::metric_row(
                tr(lang, "inspector.kind_flags"),
                tr_fmt(
                    lang,
                    "inspector.kind_flags.value",
                    &[
                        &cell.kind.to_string(),
                        &format!("{:04X}", cell.visual_flags),
                    ],
                ),
            ))
            .child(Self::metric_row(
                tr(lang, "inspector.phenotype_render"),
                tr_fmt(
                    lang,
                    "inspector.phenotype_render.value",
                    &[
                        &cell.phenotype_color_index.to_string(),
                        &cell.render_id.to_string(),
                    ],
                ),
            ))
            .child(Self::metric_row(
                tr(lang, "inspector.bonds_frame"),
                format!("{}", view.bond_count),
            ));
        let lod_text = match (view.view_tier, view.view_visible) {
            (Some(tier), true) => tr_fmt(lang, "inspector.lod_visible", &[tier.label()]),
            _ => tr(lang, "inspector.lod_culled"),
        };
        frame_metrics =
            frame_metrics.child(Self::metric_row(tr(lang, "inspector.view_lod"), lod_text));
        frame_metrics = frame_metrics.child(Self::metric_row(
            tr(lang, "inspector.unavailable_gaps"),
            tr(lang, "inspector.unavailable_gaps.value"),
        ));

        let snapshot_line = if let Some(d) = details {
            let relation = if d.matches_current {
                tr(lang, "inspector.matches_live")
            } else {
                tr(lang, "inspector.cached")
            };
            tr_fmt(
                lang,
                "inspector.snapshot.getcell",
                &[
                    &d.details.cell_id.to_string(),
                    &d.snapshot.tick.to_string(),
                    &d.snapshot.revision.to_string(),
                    &d.snapshot.world_epoch.to_string(),
                    &relation,
                ],
            )
        } else {
            tr_fmt(
                lang,
                "inspector.snapshot.frame",
                &[
                    &view.state.frame_id.to_string(),
                    &reference.tick.to_string(),
                    &reference.revision.to_string(),
                    &reference.world_epoch.to_string(),
                    view.state.frame_state.name(),
                ],
            )
        };
        let identity_line = tr_fmt(
            lang,
            "inspector.identity",
            &[
                &format!("{}…", short_hex(&reference.world_id.to_hex(), 8)),
                &format!("{}…", short_hex(&reference.branch_id.to_hex(), 8)),
                &reference.cell_id.to_string(),
            ],
        );
        let current_line = match (view.current_tick, view.current_revision) {
            (Some(tick), Some(revision)) => {
                let presence = if view.current_present {
                    tr(lang, "inspector.alive")
                } else {
                    tr(lang, "inspector.not_present")
                };
                tr_fmt(
                    lang,
                    "inspector.current_line",
                    &[&tick.to_string(), &revision.to_string(), &presence],
                )
            }
            _ => tr(lang, "inspector.no_current_frame"),
        };

        let get_cell_metrics = if details.is_some() {
            get_cell_metrics
        } else {
            div().child(Self::metric_row(
                tr(lang, "inspector.query"),
                view.query_note.clone(),
            ))
        };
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
        let details = div()
            .flex()
            .flex_none()
            .flex_col()
            .gap_2()
            .child(self.phenotype_block(lang, hud.selected_phenotype.as_ref()))
            .child(getcell_section);
        selected.extend([
            (InspectorSection::GetCell, details),
            (InspectorSection::SimFrame, simframe_section),
            (InspectorSection::Vm, vm_section),
            (InspectorSection::Regulation, regulation_section),
            (InspectorSection::Energy, energy_section),
        ]);
        selected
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
            .child(Self::metric_row(
                tr(lang, "inspector.unavailable.resources"),
                unavailable.clone(),
            ))
            .child(Self::metric_row(
                tr(lang, "inspector.unavailable.vm"),
                unavailable.clone(),
            ))
            .child(Self::metric_row(
                tr(lang, "inspector.unavailable.sensors"),
                unavailable.clone(),
            ))
            .child(Self::metric_row(
                tr(lang, "inspector.unavailable.organism"),
                unavailable,
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "inspector.unavailable_note")),
            )
    }
}

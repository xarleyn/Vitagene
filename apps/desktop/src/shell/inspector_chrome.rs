#[allow(unused_imports)]
use crate::*;

impl DesktopRuntime {
    // ----------------------------------------------------------------------
    // Collapsible inspector sections
    // ----------------------------------------------------------------------

    pub(crate) fn show_unavailable_inspector_section(&self) -> bool {
        self.selected_cell_id().is_none() || !self.ui.layout.is_collapsed(PanelId::LiveDebugger)
    }

    pub(crate) fn inspector_unavailable_item_count(&self) -> usize {
        let mut count = 0;
        if self.selected_cell_id().is_none() {
            count += INSPECTOR_UNAVAILABLE_ROWS;
        }
        if !self.ui.layout.is_collapsed(PanelId::LiveDebugger) {
            count += DEBUGGER_UNAVAILABLE_ROWS.len();
        }
        count
    }

    /// Sections currently present in the inspector (layout/selection aware),
    /// used for keyboard focus movement so hidden sections are skipped.
    pub(crate) fn visible_inspector_sections(&self) -> Vec<InspectorSection> {
        let mut sections = Vec::new();
        if self.selected_cell_id().is_some() {
            sections.push(InspectorSection::Selection);
            sections.push(InspectorSection::GetCell);
            sections.push(InspectorSection::SimFrame);
            sections.push(InspectorSection::Vm);
            sections.push(InspectorSection::Regulation);
            sections.push(InspectorSection::Energy);
        }
        sections.push(InspectorSection::Camera);
        sections.push(InspectorSection::FrameSource);
        if !self.ui.layout.is_collapsed(PanelId::VisualEncoding) {
            sections.push(InspectorSection::VisualEncoding);
            sections.push(InspectorSection::FieldOverlays);
            sections.push(InspectorSection::Bonds);
        }
        if !self.ui.layout.is_collapsed(PanelId::GenomeViewer) {
            sections.push(InspectorSection::GenomeViewer);
        }
        if !self.ui.layout.is_collapsed(PanelId::LiveDebugger) {
            sections.push(InspectorSection::LiveDebugger);
        }
        if self.show_unavailable_inspector_section() {
            sections.push(InspectorSection::Unavailable);
        }
        sections
    }

    pub(crate) fn toggle_inspector_section(
        &mut self,
        section: InspectorSection,
        cx: &mut Context<Self>,
    ) {
        self.ui.inspector_section_focus = section;
        self.ui.toggle_inspector_section(section);
        self.sync_ui_session_file();
        cx.notify();
    }

    pub(crate) fn move_inspector_section_focus(&mut self, forward: bool, cx: &mut Context<Self>) {
        let visible = self.visible_inspector_sections();
        if visible.is_empty() {
            return;
        }
        let current = visible
            .iter()
            .position(|section| *section == self.ui.inspector_section_focus);
        let next = match (current, forward) {
            (Some(index), true) => visible[(index + 1) % visible.len()],
            (Some(index), false) => visible[(index + visible.len() - 1) % visible.len()],
            (None, true) => visible[0],
            (None, false) => visible[visible.len() - 1],
        };
        self.ui.inspector_section_focus = next;
        cx.notify();
    }

    /// Compact, data-derived summary shown in a collapsed section header.
    /// Never invents placeholder values when data is unavailable.
    pub(crate) fn inspector_section_summary(&self, hud: &Hud, section: InspectorSection) -> String {
        let lang = self.ui.language;
        match section {
            InspectorSection::Selection => {
                if let Some(view) = &hud.selected {
                    let energy_raw = view
                        .details
                        .as_ref()
                        .map(|details| details.details.energy_q16_16)
                        .unwrap_or(view.cell.energy_q16_16);
                    let energy = format!("{:.3}", energy_raw as f32 / 65_536.0);
                    tr_fmt(
                        lang,
                        "inspector.summary.selection",
                        &[&SELECTION_METRIC_ROWS.to_string(), &energy],
                    )
                } else {
                    tr(lang, "inspector.no_selection_title")
                }
            }
            InspectorSection::GetCell => {
                if let Some(view) = &hud.selected {
                    if let Some(details) = &view.details {
                        let key = if details.matches_current {
                            "inspector.summary.getcell_live"
                        } else {
                            "inspector.summary.getcell_cached"
                        };
                        tr_fmt(lang, key, &[&GETCELL_DETAIL_FIELDS.to_string()])
                    } else if let Some(pending) = &self.pending_cell_query {
                        tr_fmt(
                            lang,
                            "inspector.summary.getcell_pending",
                            &[
                                &pending.attempt.to_string(),
                                &MAX_CELL_QUERY_ATTEMPTS.to_string(),
                            ],
                        )
                    } else if self.pending_cell_query_retry.is_some()
                        || self.last_cell_query_error.is_some()
                    {
                        tr(lang, "inspector.summary.getcell_error")
                    } else {
                        tr(lang, "inspector.summary.getcell_unavailable")
                    }
                } else {
                    tr(lang, "inspector.summary.getcell_unavailable")
                }
            }
            InspectorSection::SimFrame => {
                if let Some(view) = &hud.selected {
                    tr_fmt(
                        lang,
                        "inspector.summary.simframe",
                        &[
                            &view.cell.kind.to_string(),
                            &format!("{:04X}", view.cell.visual_flags),
                            &view.bond_count.to_string(),
                        ],
                    )
                } else {
                    tr(lang, "inspector.no_selection_title")
                }
            }
            InspectorSection::Camera => tr_fmt(
                lang,
                "inspector.summary.camera",
                &[
                    &format!("{:.2}", hud.zoom),
                    &format!("{:+.1}", hud.center.x),
                    &format!("{:+.1}", hud.center.y),
                ],
            ),
            InspectorSection::FrameSource => {
                let synthetic = Self::is_synthetic_source(&hud.status);
                let host = if synthetic {
                    tr(lang, "inspector.host.synthetic")
                } else {
                    tr(lang, "inspector.host.real")
                };
                let live_cells = self
                    .frames
                    .current_frame
                    .as_ref()
                    .map(|frame| frame.summary.cell_count as usize)
                    .unwrap_or(0);
                tr_fmt(
                    lang,
                    "inspector.summary.frame_source",
                    &[&host, &fmt_count(live_cells)],
                )
            }
            InspectorSection::VisualEncoding => {
                let mode = hud.color_mode;
                let mode_text = format!("{} {}", mode.glyph(), tr(lang, visual_mode_key(mode)));
                tr_fmt(
                    lang,
                    "inspector.summary.visual_encoding",
                    &[&mode_text, &CELL_PALETTE_VERSION.to_string()],
                )
            }
            InspectorSection::FieldOverlays => {
                let overlays = &hud.field_overlay;
                let availability = tr(
                    lang,
                    if overlays.available {
                        "visual.available"
                    } else {
                        "visual.unavailable"
                    },
                );
                tr_fmt(
                    lang,
                    "inspector.summary.field_overlays",
                    &[
                        &availability,
                        &overlays.legends.len().to_string(),
                        &overlays.max_layers.to_string(),
                        &MAX_FIELD_OVERLAY_LAYERS.to_string(),
                    ],
                )
            }
            InspectorSection::Bonds => {
                let bonds = &hud.bond_overlay;
                let lines = localize::bond_availability_lines(lang, &bonds.availability);
                let available = lines.iter().filter(|(available, _)| *available).count();
                tr_fmt(
                    lang,
                    "inspector.summary.bonds",
                    &[
                        &bonds.bond_count.to_string(),
                        &available.to_string(),
                        &lines.len().to_string(),
                    ],
                )
            }
            InspectorSection::GenomeViewer => {
                let state = &self.genome_view;
                if state.pending_genome_request.is_some()
                    || state.pending_disassembly_request.is_some()
                {
                    tr(lang, "genome.pending")
                } else if let Some(genome) = &state.genome {
                    let digest = format!("{}…", short_hex(&genome.digest.to_hex(), 12));
                    tr_fmt(
                        lang,
                        "inspector.summary.genome_loaded",
                        &[&state.instructions.len().to_string(), &digest],
                    )
                } else {
                    tr(lang, "inspector.summary.genome_none")
                }
            }
            InspectorSection::LiveDebugger => {
                let debug = &self.live_debugger;
                let v2_active = self.debugger_v2.trace_v2_supported == Some(true)
                    || !self.debugger_v2.trace_v2_entries.is_empty();
                let entry_count = if v2_active {
                    self.debugger_v2.trace_v2_entries.len()
                } else {
                    debug.entries.len()
                };
                tr_fmt(
                    lang,
                    "inspector.summary.live_debugger",
                    &[
                        &tr(lang, debug.mode.label_key()),
                        &entry_count.to_string(),
                        &debug.breakpoints.len().to_string(),
                    ],
                )
            }
            InspectorSection::Unavailable => tr_fmt(
                lang,
                "inspector.summary.unavailable",
                &[&self.inspector_unavailable_item_count().to_string()],
            ),
            InspectorSection::Vm => self.inspector_summary_vm(lang),
            InspectorSection::Regulation => self.inspector_summary_regulation(lang),
            InspectorSection::Energy => self.inspector_summary_energy(lang),
        }
    }

    /// Critical notices are always rendered above the collapsible sections so
    /// collapsing (or collapsing all) can never hide an active error.
    pub(crate) fn inspector_critical_notices(&self, hud: &Hud) -> Vec<String> {
        let lang = self.ui.language;
        let mut notices = Vec::new();
        if let Some(notice) = Self::bridge_error_notice_for(lang, &hud.status) {
            notices.push(notice);
        }
        if let Some(view) = &hud.selected
            && let Some(error) = &view.query_error
        {
            notices.push(error.clone());
        }
        for error in [
            self.genome_view.last_error.as_deref(),
            self.live_debugger.last_error.as_deref(),
            self.debugger_v2.vm_last_error.as_deref(),
            self.debugger_v2.trace_v2_last_error.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if error.starts_with('⚠') {
                notices.push(error.to_string());
            } else {
                notices.push(format!("⚠ {error}"));
            }
        }
        notices
    }

    pub(crate) fn inspector_section_toggle(
        &self,
        section: InspectorSection,
        summary: String,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let lang = self.ui.language;
        let expanded = !self.ui.is_inspector_section_collapsed(section);
        let glyph = if expanded { "▾" } else { "▸" };
        let state_label = tr(
            lang,
            if expanded {
                "inspector.section.expanded"
            } else {
                "inspector.section.collapsed"
            },
        );
        let focused = self.ui.focus.focused() == FocusRegion::Inspector
            && self.ui.inspector_section_focus == section;
        let section_handle =
            a11y_ui::a11y_focus_handle(cx, section.toggle_id(), a11y_ui::ControlKind::Button);
        let focus_for_click = section_handle.clone();
        let mut header = div()
            .id(section.toggle_id())
            .flex()
            .flex_col()
            .gap_1()
            .min_h(px(self.metrics().min_hit_area()))
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(if focused { FOCUS_RING.color } else { LINE }))
            .bg(rgb(if focused { 0x0E2635 } else { PANEL_ALT }))
            .cursor_pointer()
            .hover(|style| style.bg(rgb(0x12283A)))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                window.focus(&focus_for_click, cx);
                this.toggle_inspector_section(section, cx);
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w(px(0.0))
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(CYAN))
                                    .child(glyph),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child(tr(lang, section.label_key())),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(state_label),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(summary),
            );
        if focused {
            header = header.border_2();
        }
        let header = a11y_ui::a11y_style_control(
            header,
            &section_handle,
            section.toggle_id(),
            gpui::Role::Button,
            tr(lang, section.label_key()),
        )
        .aria_expanded(expanded)
        .aria_description(tr(lang, "inspector.section.keyboard_hint"));
        attach_tooltip(header, tr(lang, "inspector.section.keyboard_hint"))
    }

    pub(crate) fn inspector_section_with_body(
        &self,
        section: InspectorSection,
        summary: String,
        body: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        let collapsed = self.ui.is_inspector_section_collapsed(section);
        let mut wrapper = div()
            .flex()
            .flex_col()
            .gap_2()
            .pt_2()
            .border_t_1()
            .border_color(rgb(LINE))
            .child(self.inspector_section_toggle(section, summary, cx));
        if !collapsed {
            wrapper = wrapper.child(body);
        }
        wrapper
    }

    pub(crate) fn inspector_section_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(Self::compact_button(
                        "inspector-expand-all",
                        tr(lang, "inspector.expand_all"),
                        self.ui.inspector_sections.all_expanded(),
                        CYAN,
                        cx,
                        |this, _window, cx| {
                            this.ui.expand_all_inspector_sections();
                            this.sync_ui_session_file();
                            cx.notify();
                        },
                    ))
                    .child(Self::compact_button(
                        "inspector-collapse-all",
                        tr(lang, "inspector.collapse_all"),
                        self.ui.inspector_sections.all_collapsed(),
                        CYAN,
                        cx,
                        |this, _window, cx| {
                            this.ui.collapse_all_inspector_sections();
                            this.sync_ui_session_file();
                            cx.notify();
                        },
                    )),
            )
            .child(
                div()
                    .text_xs()
                    .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "inspector.section.keyboard_hint")),
            )
    }
}

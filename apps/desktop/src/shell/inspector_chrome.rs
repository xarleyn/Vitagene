#[allow(unused_imports)]
use crate::*;
use vitagene_ui_kit::{InspectorSection as KitInspectorSection, Selectable};

struct SectionDrag(String);

impl gpui::Render for SectionDrag {
    fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_2()
            .rounded_sm()
            .bg(rgb(PANEL_ALT))
            .border_1()
            .border_color(rgb(CYAN))
            .text_xs()
            .text_color(rgb(TEXT))
            .child(self.0.clone())
    }
}

impl DesktopRuntime {
    pub(crate) fn reorder_inspector(
        &mut self,
        from: InspectorSection,
        to: InspectorSection,
        cx: &mut Context<Self>,
    ) {
        let visible = self.visible_inspector_sections();
        if from == to || !visible.contains(&from) || !visible.contains(&to) {
            return;
        }
        self.ui.inspector_sections.move_to(from, to);
        self.ui.inspector_section_focus = from;
        self.sync_ui_session_file();
        cx.notify();
    }

    pub(crate) fn inspector_drop_target(
        &self,
        id: InspectorSection,
        section: Div,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let entity = cx.entity();
        div()
            .id(format!("inspector-drop-{}", id.id()))
            .debug_selector(move || format!("inspector-drop-{}", id.id()))
            .flex_none()
            .w_full()
            .min_w_0()
            .border_y_2()
            .border_color(rgb(PANEL))
            .drag_over::<InspectorSection>(move |style, source, _, _| {
                if *source == id {
                    style
                } else {
                    style.border_color(rgb(CYAN))
                }
            })
            .on_drop(move |source: &InspectorSection, _, app| {
                entity.update(app, |this, cx| this.reorder_inspector(*source, id, cx));
            })
            .child(section)
    }
    // ----------------------------------------------------------------------
    // Collapsible inspector sections
    // ----------------------------------------------------------------------

    pub(crate) fn show_unavailable_inspector_section(&self) -> bool {
        self.ui.visual.dev_mode
            && self.selected_cell_id().is_some()
            && !self.ui.layout.is_collapsed(PanelId::LiveDebugger)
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
        let dev = self.ui.visual.dev_mode;
        if self.frames.gas_report.is_some() {
            sections.push(InspectorSection::GasCycle);
        }
        if self.selected_cell_id().is_some() {
            sections.push(InspectorSection::Selection);
            if !self.ui.layout.is_collapsed(PanelId::GenomeViewer) {
                sections.push(InspectorSection::GenomeViewer);
            }
            if dev {
                sections.extend([
                    InspectorSection::GetCell,
                    InspectorSection::SimFrame,
                    InspectorSection::Vm,
                    InspectorSection::Regulation,
                    InspectorSection::Energy,
                ]);
                if !self.ui.layout.is_collapsed(PanelId::LiveDebugger) {
                    sections.push(InspectorSection::LiveDebugger);
                }
                if self.show_unavailable_inspector_section() {
                    sections.push(InspectorSection::Unavailable);
                }
            }
        }
        if !self.ui.layout.is_collapsed(PanelId::VisualEncoding) {
            sections.push(InspectorSection::VisualEncoding);
            sections.push(InspectorSection::FieldOverlays);
            sections.push(InspectorSection::Bonds);
        }
        sections.push(InspectorSection::Camera);
        if dev {
            sections.push(InspectorSection::FrameSource);
        }
        sections.sort_by_key(|section| self.ui.inspector_sections.rank(*section));
        sections
    }

    pub(crate) fn toggle_inspector_section(
        &mut self,
        section: InspectorSection,
        cx: &mut Context<Self>,
    ) {
        self.ui.inspector_section_focus = section;
        self.navigation.color_picker_open = false;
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
    pub(crate) fn inspector_section_title(&self, section: InspectorSection) -> String {
        let lang = self.ui.language;
        if section == InspectorSection::Selection {
            return tr(lang, "inspector.vitals");
        }
        if section == InspectorSection::GenomeViewer {
            return tr(lang, "inspector.lineage");
        }
        if self.ui.visual.dev_mode {
            return tr(lang, section.label_key());
        }
        match section {
            InspectorSection::Selection => tr(lang, "inspector.section.selection_game"),
            InspectorSection::Camera => tr(lang, "inspector.section.camera_game"),
            InspectorSection::VisualEncoding => tr(lang, "inspector.section.visual_encoding_game"),
            InspectorSection::FieldOverlays => tr(lang, "inspector.fields"),
            InspectorSection::Bonds => tr(lang, "inspector.bond_count"),
            _ => tr(lang, section.label_key()),
        }
    }

    pub(crate) fn inspector_section_summary(&self, hud: &Hud, section: InspectorSection) -> String {
        let lang = self.ui.language;
        if !self.ui.visual.dev_mode {
            return match section {
                InspectorSection::Selection => {
                    if let Some(view) = &hud.selected {
                        let energy = f64::from(Self::inspector_energy_raw(view)) / 65_536.0;
                        format!(
                            "{energy:.4} E · {} {}",
                            tr(lang, "inspector.bond_count"),
                            view.bond_count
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
                InspectorSection::VisualEncoding => {
                    let mode = hud.color_mode;
                    let mode_text =
                        format!("{} {}", mode.glyph(), tr(lang, visual_mode_game_key(mode)));
                    tr_fmt(
                        lang,
                        "inspector.visual_summary",
                        &[&mode_text, &hud.field_overlay.legends.len().to_string()],
                    )
                }
                InspectorSection::FieldOverlays => format!(
                    "{} / {}",
                    hud.field_overlay.legends.len(),
                    hud.field_overlay.max_layers
                ),
                InspectorSection::Bonds if hud.has_frame => fmt_count(hud.total_bonds),
                InspectorSection::Bonds => tr(lang, "inspector.layers_waiting"),
                InspectorSection::GenomeViewer => hud
                    .selected
                    .as_ref()
                    .and_then(|view| view.details.as_ref())
                    .map(|info| format!("{}…", short_hex(&info.details.genome.digest.to_hex(), 8)))
                    .unwrap_or_else(|| {
                        hud.selected
                            .as_ref()
                            .map(|view| self.inspector_cell_status(view))
                            .unwrap_or_default()
                    }),
                _ => tr(lang, "inspector.summary.game_hidden"),
            };
        }
        match section {
            InspectorSection::Selection => {
                if let Some(view) = &hud.selected {
                    let energy_raw = Self::inspector_energy_raw(view);
                    let energy = format!("{:.3}", energy_raw as f32 / 65_536.0);
                    tr_fmt(
                        lang,
                        "inspector.summary.selection",
                        &[
                            &(SELECTION_METRIC_ROWS + usize::from(view.details.is_some()))
                                .to_string(),
                            &energy,
                        ],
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
            InspectorSection::GasCycle => String::new(),
        }
    }

    /// Critical notices are always rendered above the collapsible sections so
    /// collapsing (or collapsing all) can never hide an active error.
    pub(crate) fn inspector_critical_notices(&self, hud: &Hud) -> Vec<String> {
        let lang = self.ui.language;
        let dev_mode = self.ui.visual.dev_mode;
        let mut notices = Vec::new();
        if let Some(notice) = Self::bridge_error_notice_for_mode(lang, dev_mode, &hud.status) {
            notices.push(notice);
        }
        if dev_mode {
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
        }
        notices
    }

    pub(crate) fn inspector_section_toggle(
        &self,
        section: InspectorSection,
        summary: String,
        cx: &mut Context<Self>,
    ) -> KitInspectorSection {
        let lang = self.ui.language;
        let expanded = !self.ui.is_inspector_section_collapsed(section);
        let focused = self.ui.focus.focused() == FocusRegion::Inspector
            && self.ui.inspector_section_focus == section;
        let section_handle =
            a11y_ui::a11y_focus_handle(cx, section.toggle_id(), a11y_ui::ControlKind::Button);
        let hint = format!(
            "{} · {}",
            tr(lang, "inspector.section.keyboard_hint"),
            tr(lang, "inspector.reorder")
        );
        let entity = cx.entity();
        let title = self.inspector_section_title(section);
        let handle = div()
            .id(format!("inspector-grip-{}", section.id()))
            .debug_selector(move || format!("inspector-grip-{}", section.id()))
            .flex_none()
            .flex()
            .justify_center()
            .items_center()
            .min_w(px(self.metrics().min_hit_area()))
            .min_h(px(self.metrics().min_hit_area()))
            .cursor(gpui::CursorStyle::OpenHand)
            .text_color(rgb(MUTED))
            .hover(|s| s.text_color(rgb(CYAN)))
            .child("⠿")
            .on_drag(section, move |_, _, _, app| {
                app.new(|_| SectionDrag(title.clone()))
            });
        let compact_hint = if expanded || summary.is_empty() {
            hint.clone()
        } else {
            format!("{summary} · {hint}")
        };
        let mut header = KitInspectorSection::new(
            section.toggle_id(),
            self.inspector_section_title(section),
            expanded,
        )
        .compact(true)
        .accessory(handle)
        .selected(focused)
        .tooltip(compact_hint.clone())
        .aria_description(compact_hint)
        .focus_handle(section_handle)
        .on_toggle(move |_next, _window, app| {
            entity.update(app, |this, cx| {
                this.toggle_inspector_section(section, cx);
            });
        });
        if !expanded && !summary.is_empty() {
            header = header.summary(summary);
        }
        header
    }

    pub(crate) fn inspector_section_with_body(
        &self,
        section: InspectorSection,
        summary: String,
        body: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        self.inspector_section_with_info(section, summary, None, body, cx)
    }

    pub(crate) fn inspector_section_with_info(
        &self,
        section: InspectorSection,
        summary: String,
        description: Option<String>,
        body: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut section_element = self
            .inspector_section_toggle(section, summary, cx)
            .pt_2()
            .border_t_1()
            .border_color(rgb(LINE))
            .content(body);
        if let Some(info) = description {
            section_element = section_element.description(info);
        }
        div().flex_none().min_w_0().w_full().child(section_element)
    }

    pub(crate) fn inspector_section_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let visible = self.visible_inspector_sections();
        div().flex().flex_col().gap_1().child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(Self::compact_button(
                    "inspector-expand-all",
                    tr(lang, "inspector.expand_all"),
                    visible
                        .iter()
                        .all(|section| !self.ui.is_inspector_section_collapsed(*section)),
                    CYAN,
                    cx,
                    |this, _window, cx| {
                        for section in this.visible_inspector_sections() {
                            this.ui.set_inspector_section_collapsed(section, false);
                        }
                        this.sync_ui_session_file();
                        cx.notify();
                    },
                ))
                .child(Self::compact_button(
                    "inspector-collapse-all",
                    tr(lang, "inspector.collapse_all"),
                    visible
                        .iter()
                        .all(|section| self.ui.is_inspector_section_collapsed(*section)),
                    CYAN,
                    cx,
                    |this, _window, cx| {
                        for section in this.visible_inspector_sections() {
                            this.ui.set_inspector_section_collapsed(section, true);
                        }
                        this.sync_ui_session_file();
                        cx.notify();
                    },
                )),
        )
    }
}

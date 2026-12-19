#[allow(unused_imports)]
use super::*;

impl DesktopRuntime {
    // ------------------------------------------------------------------
    // Overlay rendering
    // ------------------------------------------------------------------

    pub(crate) fn genome_lab_overlay(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if self.lab_guard.is_some() {
            return self.genome_lab_guard_overlay(cx);
        }
        if self.genome_lab.apply_state().open {
            return self.genome_lab_apply_overlay(cx);
        }
        let lang = self.ui.language;
        let metrics = self.ui.metrics();
        let viewport = window.viewport_size();
        let available_width = lab_overlay_available_width(viewport.width.as_f32(), metrics);
        let card_width = (viewport.width.as_f32() * LAB_WORKSPACE_OVERLAY_WIDTH_FRACTION)
            .min(metrics.scaled(LAB_WORKSPACE_OVERLAY_MAX_WIDTH_PX));
        let card_height = (viewport.height.as_f32() * LAB_WORKSPACE_OVERLAY_HEIGHT_FRACTION)
            .min(metrics.scaled(LAB_WORKSPACE_OVERLAY_MAX_HEIGHT_PX));
        let tabs = GenomeLabTab::ALL
            .into_iter()
            .map(|tab| {
                let active = self.genome_lab.tab() == tab;
                let label = format!(
                    "{} {}",
                    if active { "▸" } else { "·" },
                    tr(lang, tab.label_key())
                );
                Self::lab_compact_button(
                    match tab {
                        GenomeLabTab::Editor => "lab-tab-editor",
                        GenomeLabTab::Explorer => "lab-tab-explorer",
                        GenomeLabTab::Compare => "lab-tab-compare",
                        GenomeLabTab::Sandbox => "lab-tab-sandbox",
                        GenomeLabTab::Apply => "lab-tab-apply",
                    },
                    label,
                    active,
                    CYAN,
                    cx,
                    move |this, _w, cx| {
                        this.catalogue_genome_lab_tab(tab, cx);
                    },
                )
            })
            .collect::<Vec<_>>();
        let workspace = self.genome_lab_workspace(available_width, self.genome_lab.tab(), cx);
        let card = div()
            .id("genome-lab-overlay")
            .debug_selector(|| "genome-lab-overlay".into())
            .role(gpui::Role::Dialog)
            .aria_label(tr(self.ui.language, "lab.title"))
            .aria_description(tr(lang, "lab.subtitle"))
            .w(px(card_width))
            .h(px(card_height))
            .min_h(px(0.0))
            .max_w(px(metrics.scaled(LAB_WORKSPACE_OVERLAY_MAX_WIDTH_PX)))
            .max_h(px(metrics.scaled(LAB_WORKSPACE_OVERLAY_MAX_HEIGHT_PX)))
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .rounded_md()
            .border_2()
            .border_color(rgb(CYAN))
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div().flex().items_center().gap_2().child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(CYAN))
                                .child(tr(lang, "lab.title")),
                        ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_end()
                            .gap_1()
                            .children(tabs)
                            .child(Self::lab_compact_button(
                                "lab-popout",
                                tr(lang, "lab.window.pop_out"),
                                false,
                                CYAN,
                                cx,
                                |this, _w, cx| this.open_detached_genome_editor(cx),
                            ))
                            .child(Self::lab_compact_button(
                                "lab-close",
                                tr(lang, "lab.close"),
                                false,
                                AMBER,
                                cx,
                                |this, _w, cx| this.close_overlay(cx),
                            )),
                    ),
            )
            .child(div().flex_none().child(self.genome_lab_documents_bar(cx)))
            .child(workspace);
        self.modal_backdrop(cx, card, |this, cx| this.close_overlay(cx))
    }

    pub(super) fn lab_section(title: impl Into<SharedString>, color: u32) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL_ALT))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(color))
                    .child(title.into()),
            )
    }

    pub(super) fn lab_badge(label: impl Into<SharedString>, color: u32, dashed: bool) -> Div {
        let mut badge = div()
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(color))
            .text_xs()
            .text_color(rgb(color))
            .child(label.into());
        if dashed {
            badge = badge.border_dashed();
        }
        badge
    }

    pub(super) fn reference_library(&self, cx: &mut Context<Self>) -> Div {
        use vitagene_scheduler::host::REFERENCE_GENOMES;
        let lang = self.ui.language;
        let title = tr(lang, "lab.library.title");
        let active_reference = match &self.genome_lab.active_tab().origin {
            crate::genome_lab::DocumentOrigin::Reference { index, .. } => Some(*index),
            _ => None,
        };
        let mut buttons = div().flex().flex_col().gap_1().w_full().min_w(px(0.0));
        for (index, &(name, _)) in REFERENCE_GENOMES.iter().enumerate() {
            let key = match name {
                "g0_phototroph" => Some("lab.library.g0_phototroph"),
                "g1_dark_response" => Some("lab.library.g1_dark_response"),
                "g2_detritivore" => Some("lab.library.g2_detritivore"),
                "g3_sunseed" => Some("lab.library.g3_sunseed"),
                "g4_drifter" => Some("lab.library.g4_drifter"),
                "g5_skittish" => Some("lab.library.g5_skittish"),
                "g6_filament" => Some("lab.library.g6_filament"),
                "g7_rosette" => Some("lab.library.g7_rosette"),
                "g8_recycler" => Some("lab.library.g8_recycler"),
                "g9_reservoir" => Some("lab.library.g9_reservoir"),
                "g10_stalker" => Some("lab.library.g10_stalker"),
                "g11_ambush" => Some("lab.library.g11_ambush"),
                "g12_lancer" => Some("lab.library.g12_lancer"),
                "g13_reef" => Some("lab.library.g13_reef"),
                "g14_tide" => Some("lab.library.g14_tide"),
                "g15_siphon" => Some("lab.library.g15_siphon"),
                _ => None,
            };
            let text = key
                .map(|key| tr(lang, key))
                .unwrap_or_else(|| name.to_string());
            buttons = buttons.child(
                Self::lab_compact_button(
                    name,
                    format!("G{index} {text}"),
                    active_reference == Some(index),
                    TEAL,
                    cx,
                    move |this, _, cx| {
                        this.genome_lab_import_reference(index, cx);
                    },
                )
                .w_full()
                .min_w(px(0.0))
                .justify_start()
                .debug_selector(move || format!("lab-library-{name}")),
            );
        }
        Self::lab_section(title, TEAL)
            .w_full()
            .min_w(px(0.0))
            .child(buttons)
    }
}

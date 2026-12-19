#[allow(unused_imports)]
use super::*;

impl DesktopRuntime {
    // ------------------------------------------------------------------
    // Overlay rendering
    // ------------------------------------------------------------------

    pub(crate) fn genome_lab_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.genome_lab.apply_state().open {
            return self.genome_lab_apply_overlay(cx);
        }
        let lang = self.ui.language;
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
        let body = match self.genome_lab.tab() {
            GenomeLabTab::Editor => self.genome_lab_editor_tab(cx),
            GenomeLabTab::Compare => self.genome_lab_compare_tab(cx),
            GenomeLabTab::Sandbox => self.genome_lab_sandbox_tab(cx),
            GenomeLabTab::Apply => self.genome_lab_apply_tab(cx),
        };
        let card = div()
            .id("genome-lab-overlay")
            .w(relative(0.9))
            .max_w(scaled_rem(1320.0))
            .max_h(scaled_rem(920.0))
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .overflow_y_scroll()
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _window, cx| {
                let delta = match event.delta {
                    ScrollDelta::Pixels(delta) => delta.y.as_f32(),
                    ScrollDelta::Lines(delta) => delta.y * 16.0,
                };
                this.genome_lab_scroll_offset = (this.genome_lab_scroll_offset - delta).max(0.0);
                cx.notify();
            }))
            .rounded_md()
            .border_2()
            .border_color(rgb(CYAN))
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(CYAN))
                                    .child(tr(lang, "lab.title")),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(tr(lang, "lab.subtitle")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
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
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .children(tabs),
            )
            .child(body);
        Self::modal_backdrop(cx, card, |this, cx| this.close_overlay(cx))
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
        let mut buttons = div().flex().flex_wrap().gap_1();
        buttons = buttons.child(Self::lab_compact_button(
            "lab-original",
            tr(lang, "lab.library.my_draft"),
            self.library.active().is_none(),
            CYAN,
            cx,
            |this, _, cx| {
                if this.genome_lab_apply_pending.is_none() {
                    this.library.switch(&mut this.genome_lab, None);
                    this.try_load_selected_genome_into_lab();
                    cx.notify();
                }
            },
        ));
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
            buttons = buttons.child(Self::lab_compact_button(
                name,
                format!("G{index} {text}"),
                self.library.active() == Some(index),
                TEAL,
                cx,
                move |this, _, cx| {
                    if this.genome_lab_apply_pending.is_none() {
                        this.library.switch(&mut this.genome_lab, Some(index));
                        cx.notify();
                    }
                },
            ));
        }
        Self::lab_section(title, TEAL).child(buttons)
    }
}

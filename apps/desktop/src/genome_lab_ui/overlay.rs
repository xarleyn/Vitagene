#[allow(unused_imports)]
use super::*;

impl VitageneDesktop {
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
                Self::compact_button(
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
                        this.genome_lab.set_tab(tab);
                        cx.notify();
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
                    .child(Self::compact_button(
                        "lab-close",
                        tr(lang, "lab.close"),
                        false,
                        AMBER,
                        cx,
                        |this, _w, cx| this.close_overlay(cx),
                    )),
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
        let ru = self.ui.language == Language::Ru;
        let title = if ru {
            "Геномы · отдельные черновики"
        } else {
            "Genomes · independent drafts"
        };
        let mut buttons = div().flex().flex_wrap().gap_1();
        buttons = buttons.child(Self::compact_button(
            "lab-original",
            if ru {
                "Мой черновик"
            } else {
                "My draft"
            },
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
            let (en, ru_name) = match name {
                "g0_phototroph" => ("Sun eater", "Солнцеед"),
                "g1_dark_response" => ("Light sensor", "Светочувствительная"),
                "g2_detritivore" => ("Detritus control", "Детритофаг"),
                "g3_sunseed" => ("Sunseed", "Семечко"),
                "g4_drifter" => ("Drifter", "Спираль"),
                "g5_skittish" => ("Escape", "Беглянка"),
                "g6_filament" => ("Filament", "Нить"),
                "g7_rosette" => ("Rosette", "Розетка"),
                "g8_recycler" => ("Recycler", "Сборщик"),
                "g9_reservoir" => ("Fuel reserve", "Запасливая"),
                "g10_stalker" => ("Pursuit", "Следопыт"),
                "g11_ambush" => ("Ambush", "Засада"),
                "g12_lancer" => ("Night lance", "Ночное копьё"),
                "g13_reef" => ("Reef", "Риф"),
                "g14_tide" => ("Tide", "Прилив"),
                "g15_siphon" => ("Siphon", "Сифон"),
                _ => (name, name),
            };
            let text = if ru { ru_name } else { en };
            buttons = buttons.child(Self::compact_button(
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

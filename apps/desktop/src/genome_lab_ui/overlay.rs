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
                    .id("lab-header")
                    .debug_selector(|| "lab-header".into())
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.0))
                    .h(px(36.0))
                    .min_w(px(0.0))
                    .w_full()
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .child(self.genome_lab_documents_bar(cx))
                    .child(Self::lab_doc_button(
                        "lab-popout".into(),
                        "⤢",
                        tr(lang, "lab.window.pop_out"),
                        false,
                        cx,
                        |rt, _, cx| rt.open_detached_genome_editor(cx),
                    ))
                    .child(Self::lab_doc_button(
                        "lab-close".into(),
                        "✕",
                        tr(lang, "lab.close"),
                        false,
                        cx,
                        |rt, _, cx| rt.close_overlay(cx),
                    )),
            )
            .child(workspace);
        self.modal_backdrop(cx, card, |this, cx| this.close_overlay(cx))
    }

    pub(super) fn lab_section(title: impl Into<SharedString>, _color: u32) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(8.0))
            .border_b_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL_ALT))
            .text_size(px(11.0))
            .text_color(rgb(MUTED))
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(TEXT))
                    .child(title.into()),
            )
    }

    pub(super) fn lab_badge(label: impl Into<SharedString>, color: u32, _dashed: bool) -> Div {
        div()
            .text_size(px(12.0))
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(color))
            .child(label.into())
    }

    pub(super) fn reference_library(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let title = tr(lang, "lab.library.title");
        let active_reference = match &self.genome_lab.active_tab().origin {
            crate::genome_lab::DocumentOrigin::Reference { index, .. } => Some(*index),
            _ => None,
        };
        let mut buttons = div().flex().flex_col().gap_1().w_full().min_w(px(0.0));
        for (index, &(name, _)) in crate::genome_lab::library_genomes().iter().enumerate() {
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
                "g16_family_hunter" => Some("lab.library.g16_family_hunter"),
                "g17_swarm" => Some("lab.library.g17_swarm"),
                "g18_mimic" => Some("lab.library.g18_mimic"),
                "g19_needle" => Some("lab.library.g19_needle"),
                "g20_ember" => Some("lab.library.g20_ember"),
                "g21_sail" => Some("lab.library.g21_sail"),
                "g22_skimmer" => Some("lab.library.g22_skimmer"),
                "g23_meadow" => Some("lab.library.g23_meadow"),
                "g24_bough" => Some("lab.library.g24_bough"),
                "g25_grazer" => Some("lab.library.g25_grazer"),
                "sail_guard" => Some("lab.library.sail_guard"),
                "skimmer_guard" => Some("lab.library.skimmer_guard"),
                "ink_sail" => Some("lab.library.ink_sail"),
                "mantle" => Some("lab.library.mantle"),
                "filter" => Some("lab.library.filter"),
                "alert_sail" => Some("lab.library.alert_sail"),
                "armored_filter" => Some("lab.library.armored_filter"),
                "toxin_bloom" => Some("lab.library.toxin_bloom"),
                "dawn_spore" => Some("lab.library.dawn_spore"),
                "night_keeper" => Some("lab.library.night_keeper"),
                "night_blind" => Some("lab.library.night_blind"),
                "resting_fin" => Some("lab.library.resting_fin"),
                "restless_fin" => Some("lab.library.restless_fin"),
                "patcher" => Some("lab.library.patcher"),
                "brittle" => Some("lab.library.brittle"),
                "reclaim_sail" => Some("lab.library.reclaim_sail"),
                "reef_scout" => Some("lab.library.reef_scout"),
                "pathfinder" => Some("lab.library.pathfinder"),
                "wake_follower" => Some("lab.library.wake_follower"),
                "g26_corona" => Some("lab.library.g26_corona"),
                "g27_mantle" => Some("lab.library.g27_mantle"),
                "g28_suture" => Some("lab.library.g28_suture"),
                "g29_pulse" => Some("lab.library.g29_pulse"),
                _ => None,
            };
            let text = key
                .map(|key| tr(lang, key))
                .unwrap_or_else(|| name.to_string());
            buttons = buttons.child(
                Self::lab_compact_button(
                    name,
                    crate::genome_lab::library_label(index, text),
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

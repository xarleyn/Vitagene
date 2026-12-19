//! Shared GPUI phenotype block for Inspector and Genome Lab (VIT-84).

#[allow(unused_imports)]
use crate::*;

use crate::phenotype_view::{PhenotypeBlockModel, PhenotypeBlockSource, digest_preview};
use vitagene_render::PHENOTYPE_PALETTE_VERSION;

impl DesktopRuntime {
    /// Renders the `PHENOTYPE · PHN1` block: colour swatch, pigment loci,
    /// wall thickness, shape, waviness, palette version, cassette hex and
    /// `phenotype_digest`, with an explicit default/unavailable state.
    pub(crate) fn phenotype_block(
        &self,
        lang: Language,
        model: Option<&PhenotypeBlockModel>,
    ) -> Div {
        let title = tr(lang, "phenotype.title");
        let mut block = div()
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
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child(title),
                    )
                    .child(
                        div().text_xs().text_color(rgb(MUTED)).child(
                            tr(lang, "phenotype.palette_version")
                                .replace("{}", &PHENOTYPE_PALETTE_VERSION.to_string()),
                        ),
                    ),
            );
        let Some(model) = model else {
            return block.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "phenotype.no_selection")),
            );
        };
        if model.source == PhenotypeBlockSource::Unavailable {
            return block.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "phenotype.unavailable")),
            );
        }

        let visual = &model.visual;
        let uc = tr(lang, "visual.unavailable");
        block = block
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .size(px(22.0))
                            .rounded_sm()
                            .bg(rgb(visual.color().to_rgb_hex())),
                    )
                    .child(
                        div()
                            .min_w(px(0.0))
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .child(localize::phenotype_summary_label(lang, visual)),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(if model.cassette_present { TEAL } else { AMBER }))
                    .child(format!(
                        "{} · {}",
                        tr(lang, model.source.label_key()),
                        if model.cassette_present {
                            tr(lang, "phenotype.cassette.present")
                        } else {
                            tr(lang, "phenotype.cassette.absent")
                        }
                    )),
            );

        let pigments = match model.loci {
            Some(loci) => tr_fmt(
                lang,
                "phenotype.pigments_value",
                &[
                    &format!("{:.0}", f32::from(loci.pigment_warm) / 655.35),
                    &format!("{:.0}", f32::from(loci.pigment_cool) / 655.35),
                    &format!("{:.0}", f32::from(loci.pigment_dark) / 655.35),
                    &format!("{:.0}", f32::from(loci.pigment_sat) / 655.35),
                ],
            ),
            None => uc.clone(),
        };
        let thickness = tr_fmt(
            lang,
            "phenotype.thickness_value",
            &[
                &format!(
                    "{:.0}",
                    visual.wall_thickness_q16.clamp(0, 65_536) as f32 * 100.0 / 65_536.0
                ),
                &format!("{:.2}", visual.wall_thickness_ratio()),
            ],
        );
        let shape = format!(
            "{} {} · {} {}",
            visual.shape().glyph(),
            localize::cell_wall_shape_label(lang, visual.shape()),
            tr(lang, "phenotype.class"),
            visual.shape_class
        );
        let waviness = tr_fmt(
            lang,
            "phenotype.waviness_value",
            &[
                &format!(
                    "{:.0}",
                    visual.wall_waviness_q16.clamp(0, 65_536) as f32 * 100.0 / 65_536.0
                ),
                &format!("{:.2}", visual.wall_waviness_norm()),
            ],
        );
        let cassette = model.cassette_hex.clone().unwrap_or_else(|| {
            if model.cassette_present {
                uc.clone()
            } else {
                tr(lang, "phenotype.no_cassette")
            }
        });
        let digest = model
            .digest
            .map(|digest| digest_preview(&digest, 32))
            .unwrap_or_else(|| uc.clone());

        block = block
            .child(Self::metric_row(tr(lang, "phenotype.pigments"), pigments))
            .child(Self::metric_row(tr(lang, "phenotype.thickness"), thickness))
            .child(Self::metric_row(tr(lang, "phenotype.shape"), shape))
            .child(Self::metric_row(tr(lang, "phenotype.waviness"), waviness))
            .child(Self::metric_row(tr(lang, "phenotype.cassette"), cassette))
            .child(Self::metric_row(tr(lang, "phenotype.digest"), digest));

        if !model.cassette_present {
            block = block.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "phenotype.default_notice")),
            );
        }
        if self.phenotype_ui.selected_request.is_some()
            && model.source != PhenotypeBlockSource::Protocol
        {
            block = block.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "phenotype.pending")),
            );
        }
        if let Some(error) = &self.phenotype_ui.selected_error {
            block = block.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!("◇ {error}")),
            );
        }
        block.child(
            div()
                .text_xs()
                .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                .text_color(rgb(MUTED))
                .child(tr(lang, "phenotype.legend")),
        )
    }

    /// Compact legend line used in the viewport HUD for natural phenotype
    /// mode (palette version + shape/wall summary).
    pub(crate) fn phenotype_legend_line(&self, lang: Language) -> String {
        let mapped = self
            .phenotype_ui
            .table
            .as_ref()
            .map(|table| table.cells.len())
            .unwrap_or(0);
        let palette_version = self
            .phenotype_ui
            .table
            .as_ref()
            .map_or(PHENOTYPE_PALETTE_VERSION, |table| table.palette_version);
        tr_fmt(
            lang,
            "viewport.phenotype_legend",
            &[
                &palette_version.to_string(),
                &mapped.to_string(),
                &tr(lang, "phenotype.legend_short"),
            ],
        )
    }
}

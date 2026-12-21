//! Shared GPUI phenotype block for Inspector and Genome Lab (VIT-84).

#[allow(unused_imports)]
use crate::*;

use crate::phenotype_view::{PhenotypeBlockModel, PhenotypeBlockSource, digest_preview, hex_bytes};
use gpui::{ClipboardItem, PathBuilder, point};
use vitagene_render::{
    CellPhenotypeInstance, LodTier, PHENOTYPE_PALETTE_VERSION, PreviewLayout, PreviewTheme,
};
use vitagene_ui_kit::{
    Button, ButtonVariant, ControlSize, InspectorSection, KeyValueRow, ProgressBar, Sizable,
    TruncatedText,
};

/// Short digest length shown in compact inspector rows (full digest stays in
/// the tooltip, aria label and clipboard).
pub(crate) const PHENOTYPE_DIGEST_SHORT_CHARS: usize = 8;
/// Fixed compact key-column width for Genome Lab phenotype rows.
pub(crate) const PHENOTYPE_KEY_WIDTH_PX: f32 = 112.0;

/// First 8 uppercase hex characters of a phenotype digest.
pub(crate) fn phenotype_short_digest(digest: &[u8; 32]) -> String {
    digest_preview(digest, PHENOTYPE_DIGEST_SHORT_CHARS)
}

/// Complete canonical 64-character uppercase hex phenotype digest.
pub(crate) fn phenotype_full_digest(digest: &[u8; 32]) -> String {
    hex_bytes(digest)
}

fn phenotype_kv(
    id: &'static str,
    label: impl Into<gpui::SharedString>,
    value: impl Into<gpui::SharedString>,
    mono: bool,
) -> KeyValueRow {
    KeyValueRow::new(label, value)
        .id(id)
        .justify_start()
        .key_width(px(PHENOTYPE_KEY_WIDTH_PX))
        .mono(mono)
}

fn lighten_phenotype_rgb(rgb8: [u8; 3], amount: f32) -> u32 {
    let amount = amount.clamp(0.0, 1.0);
    let mix = |channel: u8| -> u32 {
        (f32::from(channel) + (255.0 - f32::from(channel)) * amount)
            .round()
            .clamp(0.0, 255.0) as u32
    };
    (mix(rgb8[0]) << 16) | (mix(rgb8[1]) << 8) | mix(rgb8[2])
}

/// Deterministic live cell preview (64 px `PreviewLayout::inspector`): flat
/// phenotype fill, render-crate membrane geometry (Round/Wavy/Lobed/Rod/
/// Polygon) and inner wall stroke proportional to `wall_thickness_ratio()`.
/// No raster decode, RNG or simulation state is involved.
fn phenotype_preview_widget(
    lang: Language,
    visual: vitagene_render::PhenotypeVisual,
    cassette_present: bool,
) -> Stateful<Div> {
    let size_px = PreviewLayout::inspector(PreviewTheme::Dark).size_px;
    let summary = localize::phenotype_summary_label(lang, &visual);
    let cassette = if cassette_present {
        tr(lang, "phenotype.cassette.present")
    } else {
        tr(lang, "phenotype.cassette.absent")
    };
    let aria_label = format!(
        "{} · {cassette}",
        tr_fmt(lang, "lab.phenotype.preview_aria", &[&summary])
    );
    let radius = (f32::from(size_px) * 0.34).max(8.0);
    div()
        .id("lab-phenotype-preview")
        .debug_selector(|| "lab-phenotype-preview".into())
        .role(gpui::Role::Image)
        .aria_label(aria_label)
        .flex_none()
        .size(px(f32::from(size_px)))
        .min_w(px(24.0))
        .min_h(px(24.0))
        .rounded_sm()
        .border_1()
        .border_color(rgb(LINE))
        .bg(rgb(VIEWPORT_BG))
        .overflow_hidden()
        .child(
            gpui::canvas(
                move |bounds, _window, _cx| {
                    // Validate the actual drawing surface, not just the outer frame.
                    #[cfg(test)]
                    assert!(bounds.size.height >= px(f32::from(size_px) - 2.0));
                    bounds
                },
                move |bounds, _prepaint, window, _cx| {
                    let center_x = bounds.origin.x.as_f32() + bounds.size.width.as_f32() * 0.5;
                    let center_y = bounds.origin.y.as_f32() + bounds.size.height.as_f32() * 0.5;
                    let instance =
                        CellPhenotypeInstance::from_visual(&visual, radius, LodTier::Near, 0.0);
                    let boundary = instance.boundary(radius);
                    if boundary.len() < 3 {
                        return;
                    }
                    let mut fill = PathBuilder::fill();
                    for (index, offset) in boundary.iter().enumerate() {
                        let vertex = point(px(center_x + offset.x), px(center_y + offset.y));
                        if index == 0 {
                            fill.move_to(vertex);
                        } else {
                            fill.line_to(vertex);
                        }
                    }
                    fill.close();
                    if let Ok(path) = fill.build() {
                        window.paint_path(path, rgb(visual.color().to_rgb_hex()));
                    }
                    if let Some(stroke_px) = instance.wall_stroke_px() {
                        let inner = instance.inner_boundary(radius);
                        let stroke_points = if inner.len() >= 3 {
                            inner.as_slice()
                        } else {
                            boundary.as_slice()
                        };
                        let mut stroke = PathBuilder::stroke(px(stroke_px.max(1.0)));
                        for (index, offset) in stroke_points.iter().enumerate() {
                            let vertex = point(px(center_x + offset.x), px(center_y + offset.y));
                            if index == 0 {
                                stroke.move_to(vertex);
                            } else {
                                stroke.line_to(vertex);
                            }
                        }
                        stroke.close();
                        let wall = lighten_phenotype_rgb(visual.rgb8, 0.35);
                        if let Ok(path) = stroke.build() {
                            window.paint_path(path, rgb(wall));
                        }
                    }
                },
            )
            .size_full(),
        )
}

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
        if let Some(digest) = model.digest
            && let Some(entry) = crate::reference_visuals::reference_visual_for_digest(&digest)
        {
            let name_key = format!("lab.library.{}", entry.name);
            block = block.child(Self::metric_row(
                tr(lang, "phenotype.library"),
                format!("{} {}", entry.visual.shape().glyph(), tr(lang, &name_key)),
            ));
        }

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

    pub(crate) fn set_phenotype_details_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.lab_editor.phenotype_details_open = open;
        cx.notify();
    }

    /// Copy the complete canonical phenotype digest (never the 8-char visual
    /// short form) and show compact copied feedback in the inspector.
    pub(crate) fn phenotype_copy_digest(&mut self, digest: [u8; 32], cx: &mut Context<Self>) {
        let full = phenotype_full_digest(&digest);
        cx.write_to_clipboard(ClipboardItem::new_string(full));
        self.lab_editor.phenotype_digest_copied = Some(digest);
        cx.notify();
    }

    /// Compact Genome Lab phenotype inspector (VIT-176): 64 px live cell
    /// preview, fixed-width key-value cards (~112 px muted key + inline value),
    /// short digest with full-digest Copy, and a controlled Details accordion
    /// for cassette/raw fields/caveats. The HUD Inspector keeps the existing
    /// `phenotype_block`; unavailable/default states stay explicit and honest.
    pub(crate) fn phenotype_inspector_compact(
        &self,
        lang: Language,
        model: Option<&PhenotypeBlockModel>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let title = tr(lang, "phenotype.title");
        let palette_version = tr(lang, "phenotype.palette_version")
            .replace("{}", &PHENOTYPE_PALETTE_VERSION.to_string());
        let mut block = div()
            .id("lab-phenotype-inspector")
            .debug_selector(|| "lab-phenotype-inspector".into())
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL_ALT))
            .w_full()
            .min_w(px(0.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .w_full()
                    .min_w(px(0.0))
                    .child(
                        div()
                            .min_w(px(0.0))
                            .truncate()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child(title),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(palette_version),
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

        let visual = model.visual;
        let uc = tr(lang, "visual.unavailable");
        let rgb_value = tr_fmt(
            lang,
            "lab.phenotype.rgb_value",
            &[
                &visual.rgb8[0].to_string(),
                &visual.rgb8[1].to_string(),
                &visual.rgb8[2].to_string(),
            ],
        );
        let shape_text = format!(
            "{} {} · {} {}",
            visual.shape().glyph(),
            localize::cell_wall_shape_label(lang, visual.shape()),
            tr(lang, "phenotype.class"),
            visual.shape_class
        );
        let source_text = format!(
            "{} · {}",
            tr(lang, model.source.label_key()),
            if model.cassette_present {
                tr(lang, "phenotype.cassette.present")
            } else {
                tr(lang, "phenotype.cassette.absent")
            }
        );
        block = block.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .w_full()
                .min_w(px(0.0))
                .child(phenotype_preview_widget(
                    lang,
                    visual,
                    model.cassette_present,
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .w_full()
                                .min_w(px(0.0))
                                .child(Self::phenotype_color_swatch(lang, visual)),
                        )
                        .child(
                            TruncatedText::new("lab-phenotype-rgb", rgb_value)
                                .mono(true)
                                .w_full()
                                .text_color(rgb(TEXT)),
                        )
                        .child(
                            TruncatedText::new("lab-phenotype-shape", shape_text)
                                .w_full()
                                .text_color(rgb(CYAN)),
                        )
                        .child(
                            TruncatedText::new("lab-phenotype-source", source_text)
                                .w_full()
                                .text_color(rgb(if model.cassette_present { TEAL } else { AMBER })),
                        ),
                ),
        );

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
        let thickness_fraction = visual.wall_thickness_q16.clamp(0, 65_536) as f32 / 65_536.0;
        let appearance = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL))
            .w_full()
            .min_w(px(0.0))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "lab.phenotype.appearance")),
            )
            .child(phenotype_kv(
                "lab-phenotype-thickness",
                tr(lang, "phenotype.thickness"),
                thickness.clone(),
                true,
            ))
            .child(
                ProgressBar::new("lab-phenotype-thickness-bar", thickness_fraction)
                    .aria_label(tr(lang, "phenotype.thickness"))
                    .aria_value(thickness)
                    .w_full(),
            );
        block = block.child(appearance);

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
        let pigments_card = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL))
            .w_full()
            .min_w(px(0.0))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "lab.phenotype.pigments")),
            )
            .child(phenotype_kv(
                "lab-phenotype-pigments",
                tr(lang, "phenotype.pigments"),
                pigments,
                true,
            ));
        block = block.child(pigments_card);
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
        // The tab origin identifies a template, not necessarily the current
        // edited phenotype. Show it as provenance only in the details.
        let reference = match &self.genome_lab.active_tab().origin {
            crate::genome_lab::DocumentOrigin::Reference { index, .. } => {
                crate::genome_lab::library_genomes()
                    .get(*index)
                    .map(|(name, _)| tr(lang, &format!("lab.library.{name}")))
            }
            _ => None,
        };
        let structure = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL))
            .w_full()
            .min_w(px(0.0))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "lab.phenotype.structure")),
            )
            .child(phenotype_kv(
                "lab-phenotype-waviness",
                tr(lang, "phenotype.waviness"),
                waviness,
                true,
            ));
        block = block.child(structure);

        let digest_row = if let Some(digest) = model.digest {
            let short = phenotype_short_digest(&digest);
            let full = phenotype_full_digest(&digest);
            let copied = self.lab_editor.phenotype_digest_copied == Some(digest);
            let copy_label = if copied {
                format!("✓ {}", tr(lang, "lab.phenotype.copied"))
            } else {
                format!("⧉ {}", tr(lang, "lab.phenotype.copy"))
            };
            let copy_aria = if copied {
                tr_fmt(lang, "lab.phenotype.copied_aria", &[&full])
            } else {
                tr_fmt(lang, "lab.phenotype.copy_aria", &[&full])
            };
            let entity = cx.entity();
            let button = Sizable::size(
                Button::new("lab-phenotype-copy-digest", copy_label)
                    .variant(ButtonVariant::Secondary),
                ControlSize::Sm,
            )
            .tooltip(full.clone())
            .aria_label(copy_aria)
            .aria_description(format!("{}: {full}", tr(lang, "phenotype.digest")))
            .on_click(move |_, _window, app| {
                entity.update(app, |runtime, cx| {
                    runtime.phenotype_copy_digest(digest, cx);
                });
            });
            div()
                .flex()
                .items_center()
                .gap_1()
                .w_full()
                .min_w(px(0.0))
                .child(
                    div()
                        .flex_none()
                        .w(px(PHENOTYPE_KEY_WIDTH_PX))
                        .truncate()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "phenotype.digest")),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .debug_selector(|| "lab-phenotype-digest-short".into())
                        .child(
                            div()
                                .id("lab-phenotype-digest-value")
                                .role(gpui::Role::Label)
                                .aria_label(full.clone())
                                .debug_selector(|| "lab-phenotype-digest-value".into())
                                .min_w(px(0.0))
                                .w_full()
                                .child(
                                    TruncatedText::new("lab-phenotype-digest-text", short)
                                        .mono(true)
                                        .tooltip_text(full.clone())
                                        .w_full(),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .debug_selector(|| "lab-phenotype-copy-digest".into())
                        .child(button),
                )
        } else {
            div()
                .flex()
                .items_center()
                .gap_1()
                .w_full()
                .min_w(px(0.0))
                .child(
                    div()
                        .flex_none()
                        .w(px(PHENOTYPE_KEY_WIDTH_PX))
                        .truncate()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "phenotype.digest")),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .debug_selector(|| "lab-phenotype-digest-missing".into())
                        .child(
                            TruncatedText::new("lab-phenotype-digest-missing-value", uc.clone())
                                .mono(true)
                                .w_full(),
                        ),
                )
        };
        block = block.child(digest_row);

        let mut details_body = div()
            .flex()
            .flex_col()
            .gap_1()
            .w_full()
            .min_w(px(0.0))
            .child(phenotype_kv(
                "lab-phenotype-detail-source",
                tr(lang, "lab.phenotype.source"),
                tr(lang, model.source.label_key()),
                false,
            ))
            .child(phenotype_kv(
                "lab-phenotype-detail-palette",
                tr(lang, "lab.phenotype.palette"),
                tr(lang, "phenotype.palette_version")
                    .replace("{}", &visual.palette_version.to_string()),
                false,
            ))
            .child(phenotype_kv(
                "lab-phenotype-detail-shape-class",
                tr(lang, "lab.phenotype.shape_class"),
                format!(
                    "{} {} · {} {} · param {:.2}",
                    visual.shape().glyph(),
                    localize::cell_wall_shape_label(lang, visual.shape()),
                    tr(lang, "phenotype.class"),
                    visual.shape_class,
                    visual.shape_param_norm()
                ),
                false,
            ))
            .child(phenotype_kv(
                "lab-phenotype-detail-wall-raw",
                tr(lang, "lab.phenotype.wall_raw"),
                visual.wall_thickness_q16.to_string(),
                true,
            ))
            .child(phenotype_kv(
                "lab-phenotype-detail-waviness-raw",
                tr(lang, "lab.phenotype.waviness_raw"),
                visual.wall_waviness_q16.to_string(),
                true,
            ))
            .child(phenotype_kv(
                "lab-phenotype-detail-cassette",
                tr(lang, "phenotype.cassette"),
                model.cassette_hex.clone().unwrap_or_else(|| {
                    if model.cassette_present {
                        uc.clone()
                    } else {
                        tr(lang, "phenotype.no_cassette")
                    }
                }),
                true,
            ))
            .child(phenotype_kv(
                "lab-phenotype-detail-digest",
                tr(lang, "phenotype.digest"),
                model
                    .digest
                    .map(|digest| phenotype_full_digest(&digest))
                    .unwrap_or_else(|| uc.clone()),
                true,
            ));
        if let Some(reference) = reference {
            details_body = details_body.child(phenotype_kv(
                "lab-phenotype-detail-archetype",
                tr(lang, "lab.phenotype.template"),
                reference,
                false,
            ));
        }
        if !model.cassette_present {
            details_body = details_body.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "phenotype.default_notice")),
            );
        }
        if self.phenotype_ui.selected_request.is_some()
            && model.source != PhenotypeBlockSource::Protocol
        {
            details_body = details_body.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "phenotype.pending")),
            );
        }
        if let Some(error) = &self.phenotype_ui.selected_error {
            details_body = details_body.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!("◇ {error}")),
            );
        }
        details_body = details_body.child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "phenotype.legend")),
        );

        let expanded = self.lab_editor.phenotype_details_open;
        let entity = cx.entity();
        let details = InspectorSection::new(
            "lab-phenotype-details",
            tr(lang, "lab.phenotype.details"),
            expanded,
        )
        .compact(true)
        .summary(tr(lang, "lab.phenotype.details_summary"))
        .description(tr(lang, "phenotype.legend"))
        .state_labels(
            tr(lang, "inspector.section.expanded"),
            tr(lang, "inspector.section.collapsed"),
        )
        .tooltip(tr(lang, "inspector.section.keyboard_hint"))
        .on_toggle(move |next, _window, app| {
            entity.update(app, |runtime, cx| {
                runtime.set_phenotype_details_open(next, cx);
            });
        })
        .content(details_body)
        .w_full();
        block.child(details)
    }

    fn phenotype_color_swatch(
        lang: Language,
        visual: vitagene_render::PhenotypeVisual,
    ) -> Stateful<Div> {
        div()
            .id("lab-phenotype-swatch")
            .debug_selector(|| "lab-phenotype-swatch".into())
            .flex_none()
            .size(px(22.0))
            .rounded_sm()
            .border_1()
            .border_color(rgb(TEXT))
            .bg(rgb(visual.color().to_rgb_hex()))
            .aria_label(localize::phenotype_summary_label(lang, &visual))
    }

    /// Swatch legend of reference-genome archetypes currently visible in the
    /// phenotype table. Entries are derived from `phenotype_digest` matches
    /// against the shipped `PHN1` reference cassettes and use the existing
    /// Genome Lab library names; mutated/unmatched cells are aggregated as
    /// "other". Presentation only (never affects simulation state).
    pub(crate) fn phenotype_archetype_legend(&self, lang: Language) -> Option<Div> {
        let table = self.phenotype_ui.table.as_ref()?;
        let counts = table.digest_counts();
        if counts.is_empty() {
            return None;
        }
        let mut known: Vec<(&'static crate::reference_visuals::ReferenceVisual, usize)> =
            Vec::new();
        let mut other = 0usize;
        for (digest, count) in counts {
            if let Some(entry) = crate::reference_visuals::reference_visual_for_digest(&digest) {
                known.push((entry, count));
            } else {
                other = other.saturating_add(count);
            }
        }
        if known.is_empty() {
            return None;
        }
        known.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.name.cmp(b.0.name)));
        let mut block = div().flex().flex_col().items_end().gap_1().pt_1().child(
            div()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(MUTED))
                .child(tr(lang, "viewport.archetype_legend")),
        );
        for (entry, count) in known.into_iter().take(16) {
            let name_key = format!("lab.library.{}", entry.name);
            let label = format!(
                "{} {} ×{}",
                entry.visual.shape().glyph(),
                tr(lang, &name_key),
                count
            );
            block = block.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_none()
                            .size(px(8.0))
                            .rounded_full()
                            .bg(rgb(entry.visual.color().to_rgb_hex())),
                    )
                    .child(div().text_xs().text_color(rgb(TEXT)).child(label)),
            );
        }
        if other > 0 {
            block = block.child(div().text_xs().text_color(rgb(MUTED)).child(tr_fmt(
                lang,
                "viewport.archetype_other",
                &[&other.to_string()],
            )));
        }
        Some(block)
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
            "viewport.phenotype_legend_compact",
            &[&palette_version.to_string(), &mapped.to_string()],
        )
    }
}

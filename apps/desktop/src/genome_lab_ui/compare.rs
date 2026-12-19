#[allow(unused_imports)]
use super::*;

impl DesktopRuntime {
    pub(crate) fn genome_lab_compare_tab(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let compare = self.genome_lab.compare_state();
        let mut body = div().flex().flex_col().min_w(px(0.0)).gap_2();
        if self.genome_lab.draft().is_none() {
            return Self::lab_section(tr(lang, "lab.compare"), CYAN).child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "lab.no_draft")),
            );
        }
        body = body.child(
            Self::lab_badge(format!("◇ {}", tr(lang, "lab.compare_label")), AMBER, true).child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.compare_note")),
            ),
        );
        let source_button = |side_left: bool,
                             source: CompareSource,
                             label_key: &'static str,
                             cx: &mut Context<Self>| {
            let active = if side_left {
                compare.left == source
            } else {
                compare.right == source
            };
            Self::lab_compact_button(
                match (side_left, source) {
                    (true, CompareSource::Base) => "lab-cmp-left-base",
                    (true, CompareSource::Parent) => "lab-cmp-left-parent",
                    (true, CompareSource::Current) => "lab-cmp-left-current",
                    (false, CompareSource::Base) => "lab-cmp-right-base",
                    (false, CompareSource::Parent) => "lab-cmp-right-parent",
                    (false, CompareSource::Current) => "lab-cmp-right-current",
                    _ => "lab-cmp-other",
                },
                tr(lang, label_key),
                active,
                CYAN,
                cx,
                move |this, _w, cx| {
                    let (left, right) = {
                        let c = this.genome_lab.compare_state();
                        (c.left, c.right)
                    };
                    if side_left {
                        this.genome_lab.set_compare_sides(source, right);
                    } else {
                        this.genome_lab.set_compare_sides(left, source);
                    }
                    cx.notify();
                },
            )
        };
        body = body.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "lab.compare_left")),
                )
                .child(source_button(
                    true,
                    CompareSource::Base,
                    "lab.compare_base",
                    cx,
                ))
                .child(source_button(
                    true,
                    CompareSource::Parent,
                    "lab.compare_parent",
                    cx,
                ))
                .child(source_button(
                    true,
                    CompareSource::Current,
                    "lab.compare_current",
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "lab.compare_right")),
                )
                .child(source_button(
                    false,
                    CompareSource::Base,
                    "lab.compare_base",
                    cx,
                ))
                .child(source_button(
                    false,
                    CompareSource::Parent,
                    "lab.compare_parent",
                    cx,
                ))
                .child(source_button(
                    false,
                    CompareSource::Current,
                    "lab.compare_current",
                    cx,
                )),
        );
        body = body.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(Self::lab_compact_button(
                    "lab-cmp-base",
                    tr(lang, "lab.compare_to_base"),
                    false,
                    CYAN,
                    cx,
                    |this, _w, cx| {
                        let _ = this.genome_lab.compare_current_to_base();
                        cx.notify();
                    },
                ))
                .child(Self::lab_compact_button(
                    "lab-cmp-parent",
                    tr(lang, "lab.compare_to_parent"),
                    false,
                    CYAN,
                    cx,
                    |this, _w, cx| {
                        let _ = this.genome_lab.compare_current_to_parent();
                        cx.notify();
                    },
                ))
                .child(Self::lab_compact_button(
                    "lab-cmp-run",
                    tr(lang, "lab.compare_run"),
                    true,
                    CYAN,
                    cx,
                    |this, _w, cx| {
                        let _ = this.genome_lab.run_compare();
                        cx.notify();
                    },
                ))
                .child(div().text_xs().text_color(rgb(MUTED)).child(tr_fmt(
                    lang,
                    "lab.compare.vs",
                    &[&compare.left_label, &compare.right_label],
                ))),
        );
        if let Some(error) = &compare.error {
            body = body.child(div().text_xs().text_color(rgb(AMBER)).child(tr_fmt(
                lang,
                "lab.compare_error",
                &[error],
            )));
        }
        if let Some(report) = &compare.report {
            body = body.child(self.compare_report_view(report));
        } else if compare.error.is_none() {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.compare_no_report")),
            );
        }
        body
    }

    pub(super) fn compare_report_view(&self, report: &vitagene_genome_lab::CompareReport) -> Div {
        let lang = self.ui.language;
        let mut section = Self::lab_section(tr(lang, "lab.compare"), CYAN)
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!("◇ {}", tr(lang, "lab.compare_label"))),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(report.alignment.note()),
            );
        let (glyph, label, color) = if report.is_identical() {
            ("✓", tr(lang, "lab.compare_identical"), TEAL)
        } else {
            ("~", tr(lang, "lab.compare_changed"), AMBER)
        };
        section = section.child(Self::lab_badge(
            format!("{glyph} {label}"),
            color,
            !report.is_identical(),
        ));
        section = section.child(div().text_xs().text_color(rgb(TEXT)).child(tr_fmt(
            lang,
            "lab.compare_distance",
            &[&report.summary.distance.total_feature_changes().to_string()],
        )));
        section = section.child(div().text_xs().text_color(rgb(MUTED)).child(tr_fmt(
            lang,
            "lab.compare.genome_summary",
            &[
                &report.left.gene_count.to_string(),
                &report.left.instruction_count.to_string(),
                &report.left.constant_count.to_string(),
                &report.left.noncoding_bytes.to_string(),
            ],
        )));
        if !report.genes.is_empty() {
            section = section.child(div().text_xs().text_color(rgb(CYAN)).child(tr_fmt(
                lang,
                "lab.compare_genes",
                &[&report.genes.len().to_string()],
            )));
            for gene in &report.genes {
                let (kind_glyph, kind_label, kind_color) = match gene.kind {
                    GeneDiffKind::Added => ("+", tr(lang, "lab.compare_gene_added"), TEAL),
                    GeneDiffKind::Removed => ("−", tr(lang, "lab.compare_gene_removed"), AMBER),
                    GeneDiffKind::Modified => ("~", tr(lang, "lab.compare_gene_modified"), CYAN),
                };
                let mut gene_row = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(LINE))
                    .child(div().text_xs().text_color(rgb(kind_color)).child(format!(
                        "{kind_glyph} G{} · {} · {} → {}",
                        gene.index,
                        kind_label,
                        gene.name_left.as_deref().unwrap_or("—"),
                        gene.name_right.as_deref().unwrap_or("—")
                    )));
                let mut meta = Vec::new();
                if gene.name_changed {
                    meta.push(tr(lang, "lab.compare.meta_name"));
                }
                if gene.promoter_changed {
                    meta.push(tr(lang, "lab.compare.meta_promoter"));
                }
                if gene.priority_changed {
                    meta.push(tr(lang, "lab.compare.meta_priority"));
                }
                if gene.expression_cost_changed {
                    meta.push(tr(lang, "lab.compare.meta_cost"));
                }
                if !meta.is_empty() {
                    gene_row =
                        gene_row.child(div().text_xs().text_color(rgb(MUTED)).child(tr_fmt(
                            lang,
                            "lab.compare.metadata",
                            &[&meta.join(", ")],
                        )));
                }
                for diff in gene.instruction_diffs.iter().take(MAX_LAB_DIFF_ROWS) {
                    let (diff_glyph, diff_label) = match diff.kind {
                        InstructionChangeKind::Replaced => {
                            ("~", tr(lang, "lab.compare_instr_replaced"))
                        }
                        InstructionChangeKind::Inserted => {
                            ("+", tr(lang, "lab.compare_instr_inserted"))
                        }
                        InstructionChangeKind::Removed => {
                            ("−", tr(lang, "lab.compare_instr_removed"))
                        }
                    };
                    gene_row =
                        gene_row.child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                            "  PC{} {diff_glyph} {diff_label} · {} → {}",
                            diff.pc,
                            word_and_opcode(lang, diff.left, diff.left_opcode),
                            word_and_opcode(lang, diff.right, diff.right_opcode)
                        )));
                }
                section = section.child(gene_row);
            }
        }
        if !report.constants.is_empty() {
            section = section.child(div().text_xs().text_color(rgb(CYAN)).child(tr_fmt(
                lang,
                "lab.compare_constants",
                &[&report.constants.len().to_string()],
            )));
            for constant in report.constants.iter().take(MAX_LAB_DIFF_ROWS) {
                let glyph = match constant.kind {
                    ConstantDiffKind::Changed => "~",
                    ConstantDiffKind::Inserted => "+",
                    ConstantDiffKind::Removed => "−",
                };
                section = section.child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                    "  {glyph} [{}] {:?} → {:?}",
                    constant.index, constant.left, constant.right
                )));
            }
        }
        if report.noncoding.changed {
            section = section.child(div().text_xs().text_color(rgb(TEXT)).child(tr_fmt(
                lang,
                "lab.compare.noncoding",
                &[
                    &tr(lang, "lab.compare_noncoding"),
                    &report.noncoding.differing_bytes.to_string(),
                    &report.noncoding.bytes_added.to_string(),
                    &report.noncoding.bytes_removed.to_string(),
                    &report.noncoding.left_len.to_string(),
                    &report.noncoding.right_len.to_string(),
                ],
            )));
        }
        section.child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(format!("◇ {}", tr(lang, "lab.compare_note"))),
        )
    }
}

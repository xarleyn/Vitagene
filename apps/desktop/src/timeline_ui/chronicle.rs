//! Read-only stories from the same committed frame as the world view.
use super::*;
use vitagene_scheduler::{MutationFamily, ProgramChange};

fn numbers(lang: Language, key: &str, values: &[u64]) -> String {
    let values: Vec<_> = values.iter().map(u64::to_string).collect();
    tr_fmt(
        lang,
        key,
        &values.iter().map(String::as_str).collect::<Vec<_>>(),
    )
}

fn program_lines(lang: Language, change: &ProgramChange) -> Vec<String> {
    let line = |label, value: &str| format!("{} · {}", tr(lang, label), sanitize_display(value));
    let mut lines = Vec::new();
    match change {
        ProgramChange::Moved { command, from, to } => {
            lines.push(tr_fmt(
                lang,
                "chronicle.moved",
                &[&sanitize_display(command)],
            ));
            if command == "REPLICATE" {
                lines.push(tr(lang, "chronicle.copy"));
            }
            lines.push(line("chronicle.before", from));
            lines.push(line("chronicle.after", to));
        }
        ProgramChange::Edit {
            gene,
            before,
            after,
        } => {
            lines.push(tr(lang, "chronicle.sample"));
            if !gene.is_empty() && !before.starts_with("GENE ") && !after.starts_with("GENE ") {
                lines.push(sanitize_display(gene));
            }
            if before.is_empty() {
                lines.push(line("chronicle.added", after));
            } else if after.is_empty() {
                lines.push(line("chronicle.removed", before));
            } else {
                lines.push(line("chronicle.before", before));
                lines.push(line("chronicle.after", after));
            }
        }
        ProgramChange::Unavailable => lines.push(tr(lang, "chronicle.unavailable")),
    }
    lines
}

fn label(text: String, color: u32) -> Div {
    div().text_xs().text_color(rgb(color)).child(text)
}

fn story(
    lang: Language,
    f: &MutationFamily,
    population: u64,
    observing_bites: bool,
    cx: &mut Context<DesktopRuntime>,
) -> Div {
    let color = if f.extinct_tick.is_some() {
        AMBER
    } else {
        TEAL
    };
    let founder_cell_id = f.founder;
    let share = f.living as f32 / population.max(1) as f32;
    let state = if let Some(tick) = f.extinct_tick {
        numbers(lang, "chronicle.extinct", &[tick])
    } else {
        tr_fmt(
            lang,
            "chronicle.live",
            &[
                &f.living.to_string(),
                &population.to_string(),
                &format!("{:.1}", 100.0 * share),
            ],
        )
    };
    let mut body = div()
        .flex()
        .flex_col()
        .gap_1()
        .p_3()
        .rounded_sm()
        .border_1()
        .border_color(rgb(LINE))
        .bg(rgb(PANEL_ALT))
        .child(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .justify_between()
                .gap_2()
                .child(
                    label(
                        numbers(
                            lang,
                            "chronicle.birth",
                            &[f.founder, f.birth_tick, f.parent, f.parent_genome, f.genome],
                        ),
                        CYAN,
                    )
                    .font_weight(FontWeight::BOLD),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(label(state, color).font_weight(FontWeight::BOLD))
                        .child(DesktopRuntime::compact_button(
                            format!("lineage-open-chronicle-{founder_cell_id}"),
                            tr(lang, "lineage.open_button"),
                            false,
                            CYAN,
                            cx,
                            move |this, _window, cx| {
                                this.lineage_open_from_chronicle(founder_cell_id, cx)
                            },
                        )),
                ),
        )
        .child(
            div().w_full().h(px(3.0)).bg(rgb(LINE)).child(
                div()
                    .h_full()
                    .w(relative(share.clamp(0.0, 1.0)))
                    .bg(rgb(color)),
            ),
        )
        .child(label(tr(lang, "chronicle.observed"), color).font_weight(FontWeight::BOLD))
        .child(div().text_xs().child(numbers(
            lang,
            "chronicle.spread",
            &[f.descendants, f.peak, f.peak_tick],
        )));
    if let Some(tick) = f.majority_tick {
        body = body.child(label(numbers(lang, "chronicle.majority", &[tick]), TEAL));
    }
    if let (Some(tick), Some(eater), Some(donor)) =
        (f.first_bite_tick, f.first_eater, f.first_donor)
    {
        let q = crate::timeline::format_q16_16(f.transferred_raw, 5);
        body = body.child(label(
            tr_fmt(
                lang,
                "chronicle.bites",
                &[
                    &tick.to_string(),
                    &eater.to_string(),
                    &donor.to_string(),
                    &f.successful_bites.to_string(),
                    &q,
                ],
            ),
            TEAL,
        ));
        if eater == f.founder && donor == f.parent {
            body = body.child(label(tr(lang, "chronicle.parent_bite"), AMBER));
        }
    } else if observing_bites && f.gained_digest {
        body = body.child(label(tr(lang, "chronicle.no_bites"), MUTED));
    }
    body = body.child(label(tr(lang, "chronicle.program"), CYAN).font_weight(FontWeight::BOLD));
    if f.gained_digest {
        body = body.child(label(tr(lang, "chronicle.digest"), CYAN));
    }
    body.children(
        program_lines(lang, &f.change)
            .into_iter()
            .map(|line| div().text_xs().child(line)),
    )
}

impl DesktopRuntime {
    pub(super) fn timeline_chronicle_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let mut panel = div().flex().flex_col().gap_2().child(
            div()
                .text_sm()
                .text_color(rgb(CYAN))
                .font_weight(FontWeight::BOLD)
                .child(tr(lang, "chronicle.title")),
        );
        let Some(report) = &self.frames.observations else {
            return panel.child(label(tr(lang, "chronicle.offline"), MUTED));
        };
        let c = &report.chronicle;
        panel = panel
            .child(label(
                numbers(
                    lang,
                    "chronicle.scope",
                    &[
                        report.tick,
                        c.stories.len() as u64,
                        c.active as u64,
                        c.archived as u64,
                    ],
                ),
                TEAL,
            ))
            .child(label(tr(lang, "chronicle.method"), MUTED))
            .child(label(tr(lang, "chronicle.note"), MUTED));
        if c.since_tick > 0 || c.lost_careers > 0 {
            panel = panel.child(label(
                numbers(lang, "chronicle.since", &[c.since_tick, c.lost_careers]),
                AMBER,
            ));
        }
        if let Some(tick) = c.bite_baseline
            && tick > 0
        {
            panel = panel.child(label(
                numbers(lang, "chronicle.bite_baseline", &[tick]),
                AMBER,
            ));
        }
        if c.skipped_births > 0 || c.forgotten_families > 0 {
            panel = panel.child(label(
                numbers(
                    lang,
                    "chronicle.limits",
                    &[c.skipped_births, c.forgotten_families],
                ),
                AMBER,
            ));
        }
        if c.stories.is_empty() {
            panel = panel.child(label(tr(lang, "chronicle.empty"), MUTED));
        }
        panel.children(
            c.stories
                .iter()
                .map(|f| story(lang, f, c.population, c.bite_baseline.is_some(), cx)),
        )
    }
}

#[cfg(test)]
#[path = "../../tests/unit/chronicle_ui_tests.rs"]
mod tests;

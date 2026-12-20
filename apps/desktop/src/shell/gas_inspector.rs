//! Read-only gas balances for a single published interval (ADR-0034).
use crate::sim_bridge::{GasFailure, GasRegion, GasReport};
use crate::*;

// Protocol field IDs, shared with the layer picker.
const GAS_FIELDS: [(&str, usize); 2] = [("O₂", 4), ("CO₂", 5)];
const SEASON_FIELDS: [u16; 2] = [FIELD_LAYER_CHANNELS[0].0, field_layers::TOXIN_LAYER_ID];
const FEEDING_FIELDS: [u16; 2] = [FIELD_LAYER_CHANNELS[1].0, FIELD_LAYER_CHANNELS[6].0];

fn season_label(lang: Language, phase: vitagene_scheduler::SeasonalPhase) -> String {
    let key = match phase.index {
        0 => "season.growth",
        1 => "season.abundance",
        2 => "season.turbidity",
        3 => "season.lull",
        _ => return String::new(),
    };
    tr_fmt(
        lang,
        "season.progress",
        &[
            &tr(lang, key),
            &phase.tick_in_season.saturating_add(1).to_string(),
            &phase.season_ticks.to_string(),
        ],
    )
}

#[cfg(test)]
#[path = "../../tests/unit/gas_inspector_tests.rs"]
mod gas_inspector_tests;

/// Keep tiny fluxes visible. A negative net inflow is an outflow.
fn quantity(raw: i64, signed: bool) -> String {
    let decimals = if raw.unsigned_abs() < (1 << 16) / 100 {
        5
    } else {
        2
    };
    let value = timeline::format_q16_16(raw, decimals);
    let value = value.trim_end_matches('0').trim_end_matches('.');
    if signed && raw > 0 {
        format!("+{value}")
    } else {
        value.to_owned()
    }
}

fn interval_label(lang: Language, report: &GasReport) -> String {
    let end = report.end_tick.to_string();
    if report.start_tick == report.end_tick {
        tr_fmt(lang, "gas.initial", &[&end])
    } else {
        tr_fmt(
            lang,
            "gas.interval",
            &[&(report.start_tick + 1).to_string(), &end],
        )
    }
}

/// Coordinates belong to the committed frame, never the interpolated viewport.
fn local_region(
    report: &GasReport,
    x_raw: i32,
    y_raw: i32,
    lang: Language,
) -> Option<(&GasRegion, String)> {
    let size = u32::try_from(report.cell_size_raw).ok()?;
    let coordinate = |raw: i32, extent: u32| {
        let value = u32::try_from(raw).ok()?;
        if value > extent.checked_mul(size)? {
            return None;
        }
        let field = value.checked_div(size)?.min(extent.checked_sub(1)?);
        let start = field.checked_div(report.tile_size)? * report.tile_size;
        let end = start.saturating_add(report.tile_size).min(extent) - 1;
        Some((start, end))
    };
    let (left, right) = coordinate(x_raw, report.width)?;
    let (bottom, top) = coordinate(y_raw, report.height)?;
    Some((
        report.region(left, bottom)?,
        tr_fmt(
            lang,
            "gas.area",
            &[
                &left.to_string(),
                &right.to_string(),
                &bottom.to_string(),
                &top.to_string(),
            ],
        ),
    ))
}

fn gas_rows(area: &GasRegion) -> [(&'static str, i64, i64); 4] {
    // Each reaction exchanges equal equivalents of the two gases.
    [
        ("gas.stock", area.oxygen_raw, area.carbon_dioxide_raw),
        ("gas.production", area.produced_raw, area.consumed_raw),
        ("gas.consumption", area.consumed_raw, area.produced_raw),
        (
            "gas.transport",
            area.oxygen_inflow_raw,
            area.carbon_dioxide_inflow_raw,
        ),
    ]
}

fn failure_key(reason: GasFailure) -> &'static str {
    match reason {
        GasFailure::Oxygen => "gas.failure.oxygen",
        GasFailure::CarbonDioxide => "gas.failure.carbon",
        GasFailure::GasCapacity => "gas.failure.capacity",
        GasFailure::Reaction => "gas.failure.reaction",
        GasFailure::Temperature => "gas.failure.temperature",
    }
}

impl DesktopRuntime {
    pub(crate) fn gas_inspector(
        &self,
        hud: &Hud,
        report: &GasReport,
        cx: &mut Context<Self>,
    ) -> Div {
        let lang = self.ui.language;
        let hit = px(self.metrics().min_hit_area());
        let mut body = div()
            .debug_selector(|| "gas-inspector".into())
            .flex()
            .flex_none()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap_1()
            .p_2()
            .rounded_sm()
            .bg(rgb(PANEL_ALT))
            .text_xs()
            .text_color(rgb(TEXT))
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "gas.title")),
            );
        if let Some(phase) = self.frames.seasonal_phase {
            body = body.child(
                div()
                    .debug_selector(|| "season-label".into())
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(if phase.toxin_center.is_some() {
                        AMBER
                    } else {
                        TEAL
                    }))
                    .child(season_label(lang, phase)),
            );
            if phase.toxin_center.is_some() {
                body = body.child(Self::metric_row(
                    tr(lang, "season.plume"),
                    quantity(self.frames.seasonal_toxin_raw, false),
                ));
            }
            if self.shared.borrow().straits.is_some() {
                let direction = match vitagene_scheduler::straits_nutrient_direction(phase.index) {
                    Some((1, 0)) => "→",
                    Some((0, -1)) => "↓",
                    Some((-1, 0)) => "←",
                    Some((0, 1)) => "↑",
                    _ => "—",
                };
                body = body
                    .child(div().text_color(rgb(TEAL)).child(tr(lang, "straits.map")))
                    .child(Self::metric_row(
                        tr(lang, "straits.drift"),
                        direction.to_string(),
                    ))
                    .child(
                        div()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "straits.reefs")),
                    )
                    .child(
                        Self::compact_button(
                            "straits-feeding",
                            tr(lang, "straits.feeding"),
                            self.field_layers.selected == FEEDING_FIELDS,
                            TEAL,
                            cx,
                            |this, _, cx| {
                                let enabled = this.field_layers.selected != FEEDING_FIELDS;
                                this.clear_field_layers(cx);
                                if enabled {
                                    for id in FEEDING_FIELDS {
                                        this.toggle_field_layer(id, cx);
                                    }
                                }
                            },
                        )
                        .debug_selector(|| "straits-feeding".into())
                        .min_h(hit),
                    );
            }
            body = body.child(
                Self::compact_button(
                    "season-layers",
                    tr(lang, "season.layers"),
                    self.field_layers.selected == SEASON_FIELDS,
                    TEAL,
                    cx,
                    |this, _, cx| {
                        this.clear_field_layers(cx);
                        for id in SEASON_FIELDS {
                            this.toggle_field_layer(id, cx);
                        }
                    },
                )
                .debug_selector(|| "season-layers".into())
                .min_h(hit),
            );
        }
        let selected = hud.selected.as_ref().filter(|view| view.current_present);
        let focus = if let Some(view) = selected {
            let id = view.cell.cell_id.to_string();
            body = body.child(tr_fmt(lang, "gas.selected", &[&id]));
            Some((view.cell.x_q16_16, view.cell.y_q16_16))
        } else {
            let mut scope = div().flex().gap_1();
            for (key, camera) in [("gas.world", false), ("gas.center", true)] {
                scope = scope.child(
                    Self::compact_button(
                        key,
                        tr(lang, key),
                        self.frames.gas_at_camera == camera,
                        CYAN,
                        cx,
                        move |this, _, cx| {
                            this.frames.gas_at_camera = camera;
                            cx.notify();
                        },
                    )
                    .flex_1()
                    .min_h(hit),
                );
            }
            body = body.child(scope);
            self.frames
                .gas_at_camera
                .then(|| (fixed_from_f32(hud.center.x), fixed_from_f32(hud.center.y)))
        };
        let area = if let Some((x, y)) = focus {
            let Some((area, label)) = local_region(report, x, y, lang) else {
                return body.child(tr(lang, "gas.outside"));
            };
            body = body.child(label);
            area
        } else {
            &report.total
        };
        body = body.child(
            div()
                .text_color(rgb(MUTED))
                .child(interval_label(lang, report)),
        );
        if area.producer.is_some() || area.eater.is_some() || area.scavenger.is_some() {
            body = body.child(self.gas_links(area, selected, cx));
        }
        let row = || div().flex().items_center().gap_1().w_full().min_w_0();
        let label = |key| {
            div()
                .w(relative(0.42))
                .text_color(rgb(MUTED))
                .child(tr(lang, key))
        };
        let mut header = row().child(label("gas.map"));
        for (symbol, field) in GAS_FIELDS {
            let (id, name) = FIELD_LAYER_CHANNELS[field];
            header = header.child(
                Self::compact_button_with_hint(
                    format!("gas-field-{id}"),
                    symbol,
                    tr(lang, name),
                    self.field_layers.is_selected(id),
                    TEAL,
                    cx,
                    move |this, _, cx| this.toggle_field_layer(id, cx),
                )
                .debug_selector(move || format!("gas-field-{id}"))
                .flex_1()
                .min_h(hit),
            );
        }
        body = body.child(header);
        // Both slots are occupied by light and nutrients in a fresh session.
        // Replacing other layers is an explicit choice.
        if self.field_layers.selected.iter().any(|id| {
            !GAS_FIELDS
                .iter()
                .any(|(_, field)| FIELD_LAYER_CHANNELS[*field].0 == *id)
        }) {
            body = body.child(
                Self::compact_button(
                    "gas-layers",
                    tr(lang, "gas.layers"),
                    false,
                    TEAL,
                    cx,
                    |this, _, cx| {
                        this.clear_field_layers(cx);
                        for (_, field) in GAS_FIELDS {
                            this.toggle_field_layer(FIELD_LAYER_CHANNELS[field].0, cx);
                        }
                    },
                )
                .debug_selector(|| "gas-layers".into())
                .min_h(hit),
            );
        }
        if self.field_layers.limit_notice {
            body = body.child(
                div()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "field_layers.limit")),
            );
        }
        for (key, oxygen, carbon) in gas_rows(area) {
            let value = |raw| {
                div()
                    .flex_1()
                    .min_w_0()
                    .text_center()
                    .child(quantity(raw, key == "gas.transport"))
            };
            body = body.child(
                row()
                    .child(label(key))
                    .child(value(oxygen))
                    .child(value(carbon)),
            );
        }
        for (key, raw) in [
            ("gas.detritus", area.detritus_raw),
            ("gas.grazed", area.grazed_raw),
            ("gas.returned", area.returned_nutrients_raw),
        ] {
            body = body.child(Self::metric_row(tr(lang, key), quantity(raw, false)));
        }
        body = body
            .child(Self::metric_row(
                tr(lang, "gas.toxins"),
                quantity(area.toxins_raw, false),
            ))
            .child(Self::metric_row(
                tr(lang, "gas.uptake"),
                quantity(area.toxin_absorbed_raw, false),
            ))
            .child(Self::metric_row(
                tr(lang, "gas.detox"),
                quantity(area.detoxified_raw, false),
            ));
        if report.photooxidation_enabled {
            body = body.child(Self::metric_row(
                tr(lang, "gas.photooxidized"),
                quantity(area.photooxidized_raw, false),
            ));
        }
        if report.total.toxins_raw > 0
            || report.total.toxin_absorbed_raw > 0
            || report.total.detoxified_raw > 0
            || report.total.photooxidized_raw > 0
        {
            body = body.child(
                Self::compact_button(
                    "gas-toxin-layer",
                    tr(lang, "gas.toxin_layer"),
                    self.field_layers.selected == [field_layers::TOXIN_LAYER_ID],
                    CYAN,
                    cx,
                    |this, _, cx| {
                        this.clear_field_layers(cx);
                        this.toggle_field_layer(field_layers::TOXIN_LAYER_ID, cx);
                    },
                )
                .debug_selector(|| "gas-toxin-layer".into())
                .min_h(hit),
            );
        }
        body = body.child(Self::metric_row(
            tr(lang, "gas.shortages"),
            area.shortages.to_string(),
        ));
        if let Some(reason) = area.last_failure {
            body = body.child(div().text_color(rgb(AMBER)).child(tr_fmt(
                lang,
                "gas.failure",
                &[&tr(lang, failure_key(reason))],
            )));
        }
        body
    }

    fn gas_links(
        &self,
        area: &GasRegion,
        selected: Option<&SelectedView>,
        cx: &mut Context<Self>,
    ) -> Div {
        let lang = self.ui.language;
        let mut links = div().flex().flex_wrap().gap_1();
        let Some(frame) = self.frames.current_frame.as_deref() else {
            return links;
        };
        for (key, actor) in [
            ("gas.producer", area.producer),
            ("gas.eater", area.eater),
            ("gas.scavenger", area.scavenger),
        ] {
            let Some(id) = actor.map(|cell| cell.raw()) else {
                continue;
            };
            let title = tr_fmt(lang, "gas.actor", &[&tr(lang, key), &id.to_string()]);
            if find_cell(frame, id).is_none() {
                links = links.child(div().text_color(rgb(MUTED)).child(tr_fmt(
                    lang,
                    "gas.absent",
                    &[&title],
                )));
                continue;
            }
            let target = SelectionRef::from_frame(frame, id);
            links = links.child(
                Self::compact_button_with_hint(
                    key,
                    title,
                    tr(lang, "gas.follow"),
                    selected.is_some_and(|v| v.cell.cell_id == id),
                    CYAN,
                    cx,
                    move |this, _, cx| {
                        if this
                            .frames
                            .current_frame
                            .as_deref()
                            .is_some_and(|frame| target.matches_context(frame))
                        {
                            this.jump_to_cell_id(id, cx);
                        }
                    },
                )
                .debug_selector(move || key.to_owned())
                .min_h(px(self.metrics().min_hit_area())),
            );
        }
        links
    }
}

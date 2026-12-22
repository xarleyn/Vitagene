//! Journal list (branch lanes + localized events) and A/B genome comparison
//! with interactive promoter truth check (VIT-261, VIT-262).

#[allow(unused_imports)]
use crate::*;

use std::collections::{BTreeMap, BTreeSet};

use gpui::{AnyElement, PathBuilder, point};

use crate::i18n::sanitize_display;
use crate::lineage_explorer::*;
use crate::lineage_explorer_ui::render::{lineage_energy_unit, lineage_portrait_widget};
use crate::timeline::format_q16_16;
use vitagene_protocol::sim_v2_queries::{
    LineageConditionSourceKindV1, LineageEventKindV1, LineageGeneComparisonV1,
    LineageGeneDiffKindV1, LineageGenomeSideV1, LineageInputOriginV1, LineageInstructionDiffV1,
    LineageJournalEventV1, LineagePromoterOutcomeV1, LineageRelationshipKindV1,
    LineageWordDiffKindV1,
};

/// Paints one continuous git-like journal lane row: vertical through-lanes,
/// a confirmed fork curve from the parent lane, dot shapes for birth/event/
/// death/replacement, lane end caps and an emphasized selected path.
fn paint_journal_track_row(
    window: &mut Window,
    bounds: gpui::Bounds<gpui::Pixels>,
    row: &JournalTrackRow,
    lane_colors: &BTreeMap<u32, u32>,
    emphasized: bool,
) {
    let origin_x = bounds.origin.x.as_f32();
    let origin_y = bounds.origin.y.as_f32();
    let width = bounds.size.width.as_f32();
    let height = bounds.size.height.as_f32();
    if width <= 2.0 || height <= 2.0 {
        return;
    }
    let last_lane = lane_colors.keys().next_back().copied().unwrap_or(0).max(1);
    let spacing = ((width - 20.0) / last_lane as f32).min(20.0);
    let lane_x = |lane: u32| origin_x + 10.0 + (lane.min(5) as f32) * spacing;
    let center_y = origin_y + height * 0.5;
    let color_for = |lane: u32| {
        lane_colors
            .get(&lane)
            .copied()
            .unwrap_or_else(|| branch_color(None, lane))
    };
    let line = |window: &mut Window,
                x0: f32,
                y0: f32,
                x1: f32,
                y1: f32,
                width: f32,
                color: u32,
                alpha: f32| {
        let mut builder = PathBuilder::stroke(px(width));
        builder.move_to(point(px(x0), px(y0)));
        builder.line_to(point(px(x1), px(y1)));
        if let Ok(path) = builder.build() {
            window.paint_path(path, rgb(color).alpha(alpha));
        }
    };
    for lane in &row.lanes_before {
        let selected_lane = emphasized && *lane == row.lane;
        line(
            window,
            lane_x(*lane),
            origin_y,
            lane_x(*lane),
            center_y,
            if selected_lane { 2.6 } else { 1.6 },
            color_for(*lane),
            if selected_lane { 0.95 } else { 0.55 },
        );
    }
    let fork_targets: BTreeSet<u32> = row
        .fork_out
        .iter()
        .map(|(_, child_lane)| *child_lane)
        .collect();
    for lane in &row.lanes_after {
        if fork_targets.contains(lane) {
            // The branch curve from this row's dot reaches the child lane at
            // the bottom edge; the next row continues it vertically.
            continue;
        }
        let selected_lane = emphasized && *lane == row.lane;
        line(
            window,
            lane_x(*lane),
            center_y,
            lane_x(*lane),
            origin_y + height,
            if selected_lane { 2.6 } else { 1.6 },
            color_for(*lane),
            if selected_lane { 0.95 } else { 0.55 },
        );
    }
    // Fork curves start at the parent cell row's dot and sweep down to the
    // child lane at the row bottom, so the child lane is continuous through
    // every intermediate row up to the child event (and later death) row.
    for &(parent_lane, child_lane) in &row.fork_out {
        let start = (lane_x(parent_lane), center_y);
        let control_a = (lane_x(parent_lane), center_y + height * 0.55);
        let control_b = (lane_x(child_lane), origin_y + height * 0.55);
        let end = (lane_x(child_lane), origin_y + height);
        let mut builder = PathBuilder::stroke(px(2.2));
        let steps = 18;
        for index in 0..=steps {
            let t = index as f32 / steps as f32;
            let mt = 1.0 - t;
            let x = mt * mt * mt * start.0
                + 3.0 * mt * mt * t * control_a.0
                + 3.0 * mt * t * t * control_b.0
                + t * t * t * end.0;
            let y = mt * mt * mt * start.1
                + 3.0 * mt * mt * t * control_a.1
                + 3.0 * mt * t * t * control_b.1
                + t * t * t * end.1;
            if index == 0 {
                builder.move_to(point(px(x), px(y)));
            } else {
                builder.line_to(point(px(x), px(y)));
            }
        }
        if let Ok(path) = builder.build() {
            window.paint_path(path, rgb(color_for(child_lane)).alpha(0.95));
        }
    }
    if row.fork_from_inline
        && let Some((parent_lane, child_lane)) = row.fork_from
    {
        let start = (lane_x(parent_lane), origin_y);
        let control = (lane_x(parent_lane), center_y);
        let end = (lane_x(child_lane), center_y);
        let mut builder = PathBuilder::stroke(px(2.2));
        let steps = 14;
        for index in 0..=steps {
            let t = index as f32 / steps as f32;
            let mt = 1.0 - t;
            let x = mt * mt * start.0 + 2.0 * mt * t * control.0 + t * t * end.0;
            let y = mt * mt * start.1 + 2.0 * mt * t * control.1 + t * t * end.1;
            if index == 0 {
                builder.move_to(point(px(x), px(y)));
            } else {
                builder.line_to(point(px(x), px(y)));
            }
        }
        if let Ok(path) = builder.build() {
            window.paint_path(path, rgb(color_for(child_lane)).alpha(0.95));
        }
    }
    let x = lane_x(row.lane);
    let color = color_for(row.lane);
    if emphasized {
        let mut outline = PathBuilder::stroke(px(1.2));
        let steps = 16;
        for index in 0..=steps {
            let angle = std::f32::consts::TAU * index as f32 / steps as f32;
            let px_x = x + 8.5 * angle.cos();
            let px_y = center_y + 8.5 * angle.sin();
            if index == 0 {
                outline.move_to(point(px(px_x), px(px_y)));
            } else {
                outline.line_to(point(px(px_x), px(px_y)));
            }
        }
        if let Ok(path) = outline.build() {
            window.paint_path(path, rgb(CYAN).alpha(0.55));
        }
    }
    let radius = match row.dot {
        JournalTrackDot::Founder => 6.0,
        JournalTrackDot::Birth | JournalTrackDot::Replacement => 5.8,
        JournalTrackDot::Event | JournalTrackDot::Death => 4.8,
    };
    let dot_color = match row.dot {
        JournalTrackDot::Death => AMBER,
        JournalTrackDot::Replacement => MAGENTA,
        _ => color,
    };
    if row.dot == JournalTrackDot::Death {
        // Cell death is marked with an amber dagger (†), matching the map
        // legend and passport. The lane line behind is masked so the glyph
        // reads as a single symbol, never as branch extinction (✕).
        let mut mask = PathBuilder::fill();
        let steps = 14;
        for index in 0..steps {
            let angle = std::f32::consts::TAU * index as f32 / steps as f32;
            let px_x = x + 6.0 * angle.cos();
            let px_y = center_y + 6.0 * angle.sin();
            if index == 0 {
                mask.move_to(point(px(px_x), px(px_y)));
            } else {
                mask.line_to(point(px(px_x), px(px_y)));
            }
        }
        mask.close();
        if let Ok(path) = mask.build() {
            window.paint_path(path, rgb(PANEL));
        }
        line(
            window,
            x,
            center_y - 5.4,
            x,
            center_y + 4.8,
            1.9,
            AMBER,
            0.95,
        );
        line(
            window,
            x - 3.4,
            center_y - 1.0,
            x + 3.4,
            center_y - 1.0,
            1.6,
            AMBER,
            0.95,
        );
    } else {
        let mut dot = PathBuilder::fill();
        let corners = if matches!(
            row.dot,
            JournalTrackDot::Replacement | JournalTrackDot::Birth
        ) {
            4
        } else {
            12
        };
        let rot = if corners == 4 {
            std::f32::consts::FRAC_PI_4
        } else {
            0.0
        };
        for index in 0..corners {
            let angle = std::f32::consts::TAU * index as f32 / corners as f32 + rot;
            let px_x = x + radius * angle.cos();
            let px_y = center_y + radius * angle.sin();
            if index == 0 {
                dot.move_to(point(px(px_x), px(px_y)));
            } else {
                dot.line_to(point(px(px_x), px(px_y)));
            }
        }
        dot.close();
        if let Ok(path) = dot.build() {
            window.paint_path(path, rgb(dot_color));
        }
    }
    if row.dot == JournalTrackDot::Founder {
        let mut ring = PathBuilder::stroke(px(1.2));
        let steps = 14;
        for index in 0..=steps {
            let angle = std::f32::consts::TAU * index as f32 / steps as f32;
            let px_x = x + 7.0 * angle.cos();
            let px_y = center_y + 7.0 * angle.sin();
            if index == 0 {
                ring.move_to(point(px(px_x), px(px_y)));
            } else {
                ring.line_to(point(px(px_x), px(px_y)));
            }
        }
        if let Ok(path) = ring.build() {
            window.paint_path(path, rgb(color).alpha(0.8));
        }
    }
    if row.ends_lane && row.branch_extinct_confirmed {
        line(
            window,
            x - 5.0,
            origin_y + height - 2.0,
            x + 5.0,
            origin_y + height - 2.0,
            2.0,
            AMBER,
            0.95,
        );
    }
}

fn compact_label(text: impl Into<gpui::SharedString>, color: u32) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(color))
        .child(text.into())
}

fn status_badge(lang: Language, outcome: LineagePromoterOutcomeV1) -> (u32, &'static str, String) {
    match outcome {
        LineagePromoterOutcomeV1::Satisfied => (TEAL, "✓", tr(lang, "lineage.promoter.satisfied")),
        LineagePromoterOutcomeV1::Unsatisfied => {
            (AMBER, "✕", tr(lang, "lineage.promoter.unsatisfied"))
        }
        LineagePromoterOutcomeV1::Unavailable => {
            (MUTED, "?", tr(lang, "lineage.promoter.unavailable"))
        }
    }
}

impl DesktopRuntime {
    pub(super) fn lineage_journal_mode(
        &self,
        lang: Language,
        compact: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let viewport_h = window.viewport_size().height.as_f32();
        let list_height = compact.then(|| ((viewport_h * 0.94 - 180.0) * 0.55).clamp(220.0, 360.0));
        let list_panel = self.lineage_journal_list_panel(lang, compact, list_height, cx);
        let compare_panel = self.lineage_comparison_panel(lang, cx);
        if compact {
            div()
                .id("lineage-journal-compact-scroll")
                .track_scroll(&self.lineage_scrolls.stacked_journal)
                .debug_selector(|| "lineage-journal-compact-scroll".to_owned())
                .flex()
                .flex_col()
                .gap_2()
                .w_full()
                .min_h(px(0.0))
                .overflow_y_scroll()
                .child(list_panel)
                .child(compare_panel)
                .into_any_element()
        } else {
            div()
                .flex()
                .gap_2()
                .w_full()
                .min_h(px(0.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .w(relative(0.42))
                        .min_w(px(360.0))
                        .max_w(px(520.0))
                        .min_h(px(0.0))
                        .h_full()
                        .child(list_panel),
                )
                .child(
                    div()
                        .id("lineage-compare-scroll")
                        .track_scroll(&self.lineage_scrolls.comparison)
                        .debug_selector(|| "lineage-compare-scroll".to_owned())
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(0.0))
                        .overflow_y_scroll()
                        .child(compare_panel),
                )
                .into_any_element()
        }
    }

    // ------------------------------------------------------------------
    // Left: journal with branch lanes
    // ------------------------------------------------------------------

    fn lineage_journal_list_panel(
        &self,
        lang: Language,
        compact: bool,
        list_height: Option<f32>,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &self.lineage;
        let focus = state.focus_cell_id;
        let known = state
            .journal
            .as_ref()
            .map(|journal| journal.family.known_cells)
            .or_else(|| state.map.as_ref().map(|map| map.family.known_cells));
        let branches = state
            .journal
            .as_ref()
            .map(|journal| journal.branches.as_slice())
            .or_else(|| state.map.as_ref().map(|map| map.branches.as_slice()))
            .unwrap_or(&[]);
        let track = build_journal_track(&state.journal_events, branches);
        let mut lane_colors: BTreeMap<u32, u32> = BTreeMap::new();
        for event in &state.journal_events {
            lane_colors.insert(event.lane.min(5), branch_color(event.branch_id, event.lane));
        }
        let mut focus_path = BTreeSet::new();
        let mut cursor = state.focus_cell_id;
        while let Some(id) = cursor {
            if !focus_path.insert(id) {
                break;
            }
            cursor = state
                .map_nodes
                .get(&id)
                .and_then(|node| node.parent_cell_id);
        }
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL_ALT))
            .when(!compact, |el| el.flex_1().min_h(px(0.0)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(compact_label(tr(lang, "lineage.journal.title"), CYAN))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(match known {
                        Some(count) => format!(
                            "{} {}",
                            count,
                            plural_form(
                                lang,
                                count,
                                &tr(lang, "lineage.plural.cell.one"),
                                &tr(lang, "lineage.plural.cell.few"),
                                &tr(lang, "lineage.plural.cell.many"),
                            )
                        ),
                        None => tr(lang, "lineage.unknown"),
                    })),
            )
            .child(
                div()
                    .text_size(px(10.0))
                    .text_color(rgb(MUTED))
                    .child(branch_summary(lang, branches)),
            );
        if state.journal_error.is_some() {
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "lineage.error.load_generic"))
                    .child(Self::compact_button(
                        "lineage-journal-retry",
                        tr(lang, "lineage.retry"),
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.lineage_retry(cx),
                    )),
            );
        }
        if state.pending_journal.is_some() || state.journal_request_needed {
            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lineage.journal.loading")),
            );
        }
        if state.journal_state == LineageLoadState::Loaded && state.journal_events.is_empty() {
            let reason = state
                .journal
                .as_ref()
                .and_then(|journal| journal.completeness.notices.first())
                .map(|notice| reason_label(lang, notice.reason));
            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lineage.journal.empty"))
                    .children(reason.map(|reason| div().text_color(rgb(AMBER)).child(reason))),
            );
        }
        let mut list = div()
            .id("lineage-journal-list")
            .debug_selector(|| "lineage-journal-list".to_owned())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .track_scroll(&self.lineage_journal_scroll);
        // Column header row.
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_1()
                .py_1()
                .text_size(px(10.0))
                .text_color(rgb(MUTED))
                .child(
                    div()
                        .w(px(66.0))
                        .child(tr(lang, "lineage.journal.col.branches")),
                )
                .child(
                    div()
                        .w(px(64.0))
                        .child(tr(lang, "lineage.journal.col.cell")),
                )
                .child(div().flex_1().child(tr(lang, "lineage.journal.col.event")))
                .child(
                    div()
                        .w(px(56.0))
                        .child(tr(lang, "lineage.journal.col.tick")),
                ),
        );
        for (index, event) in state.journal_events.iter().enumerate() {
            let row_track = track.get(index);
            let emphasized = focus_path.contains(&event.cell_id)
                || state.anchor_a == Some(event.cell_id)
                || state.anchor_b == Some(event.cell_id);
            list = list.child(self.lineage_journal_row(
                lang,
                event,
                row_track,
                &lane_colors,
                emphasized,
                cx,
            ));
        }
        if state.journal_events.is_empty() && state.pending_journal.is_none() {
            list = list.child(div().p_2().text_xs().text_color(rgb(MUTED)).child(
                if state.journal_state == LineageLoadState::Loaded {
                    tr(lang, "lineage.journal.empty")
                } else if state.journal_state == LineageLoadState::Error {
                    tr(lang, "lineage.journal.error_state")
                } else {
                    tr(lang, "lineage.journal.loading")
                },
            ));
        }
        panel = panel.child(match list_height {
            Some(height) => div()
                .h(px(height))
                .min_h(px(160.0))
                .flex_none()
                .flex()
                .flex_col()
                .child(list),
            None => div().flex_1().min_h(px(0.0)).flex().flex_col().child(list),
        });
        if state.journal_next_cursor.is_some() {
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Self::compact_button(
                        "lineage-journal-load-more",
                        tr(lang, "lineage.load_more"),
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.lineage_load_more_journal(cx),
                    ))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(AMBER))
                            .child(tr(lang, "lineage.more_available")),
                    ),
            );
        }
        if state.journal_append_requested
            || state.pending_journal.as_ref().is_some_and(|p| p.append)
        {
            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lineage.journal.loading_more")),
            );
        }
        if let Some(focus) = focus {
            panel = panel.child(
                div()
                    .text_size(px(10.0))
                    .text_color(rgb(MUTED))
                    .child(tr_fmt(
                        lang,
                        "lineage.journal.focus_note",
                        &[&focus.to_string()],
                    )),
            );
        }
        panel
    }

    #[allow(clippy::too_many_arguments)]
    fn lineage_journal_row(
        &self,
        lang: Language,
        event: &LineageJournalEventV1,
        track: Option<&JournalTrackRow>,
        lane_colors: &BTreeMap<u32, u32>,
        emphasized: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = &self.lineage;
        let selected = state.selected_event_id == Some(event.event_id);
        let color = branch_color(event.branch_id, event.lane);
        let event_id = event.event_id;
        let cell_id = event.cell_id;
        let title = describe_event_title(lang, event);
        let mut detail = describe_event_detail(lang, event);
        if event.kind == LineageEventKindV1::Mutation
            && let Some(parent) = event.related_cell_id
        {
            let source = tr_fmt(lang, "lineage.journal.from_parent", &[&parent.to_string()]);
            detail = if detail.is_empty() {
                source
            } else {
                format!("{source} · {detail}")
            };
        }
        let branch_title = format_event_kind(lang, event.kind);
        let aria = format!(
            "#{cell_id} · {branch_title} · {title} · {detail} · {}",
            tr_fmt(lang, "lineage.ticks_value", &[&event.tick.to_string()])
        );
        let pin = |slot: char, active: bool, pin_color: u32, cx: &mut Context<Self>| {
            let key = format!("lineage-journal-pin-{slot}-{event_id}");
            let glyph = if slot == 'a' {
                side_label(lang, LineageGenomeSideV1::Left)
            } else {
                side_label(lang, LineageGenomeSideV1::Right)
            };
            div()
                .id(SharedString::from(key.clone()))
                .debug_selector(move || key.clone())
                .role(gpui::Role::Button)
                .aria_label(tr_fmt(
                    lang,
                    if slot == 'a' {
                        "lineage.journal.pin_a_aria"
                    } else {
                        "lineage.journal.pin_b_aria"
                    },
                    &[&cell_id.to_string()],
                ))
                .min_w(px(24.0))
                .min_h(px(24.0))
                .px(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .border_1()
                .border_color(rgb(if active { pin_color } else { LINE }))
                .bg(rgb(if active { 0x0E_2635 } else { PANEL }))
                .text_size(px(11.0))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(if active { pin_color } else { MUTED }))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(0x12283A)))
                .child(glyph)
                .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    this.lineage_pin_cell(slot, cell_id, cx);
                }))
        };
        let track_row = track.cloned();
        let lane_colors = lane_colors.clone();
        let track_canvas = gpui::canvas(
            move |bounds, _window, _cx| bounds,
            move |bounds, _prepaint, window, _cx| {
                if let Some(row) = track_row.as_ref() {
                    paint_journal_track_row(window, bounds, row, &lane_colors, emphasized);
                }
            },
        )
        .w(px(66.0))
        .h(px(44.0))
        .flex_none();
        div()
            .id(SharedString::from(format!(
                "lineage-journal-row-{event_id}"
            )))
            .debug_selector(move || format!("lineage-journal-row-{event_id}"))
            .role(gpui::Role::Button)
            .aria_label(aria)
            .flex()
            .items_center()
            .gap_2()
            .h(px(44.0))
            .flex_none()
            .px_1()
            .rounded_sm()
            .border_1()
            .border_color(gpui::transparent_black())
            .when(selected, |el| {
                el.border_1().border_color(rgb(CYAN)).bg(rgb(0x10_2A_3A))
            })
            .when(!selected && emphasized, |el| {
                el.border_1().border_color(rgb(LINE)).bg(rgb(0x0C_1C_28))
            })
            .hover(|style| style.bg(rgb(0x0C_1C_28)))
            .cursor_pointer()
            .child(track_canvas)
            .child(
                div()
                    .w(px(62.0))
                    .flex_none()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(color))
                    .child(format!("#{cell_id}")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .gap_0()
                    .child(
                        div()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .child(sanitize_display(&title)),
                    )
                    .when(!detail.is_empty(), |el| {
                        el.child(
                            div()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .text_size(px(10.0))
                                .text_color(rgb(MUTED))
                                .child(sanitize_display(&detail)),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .flex_none()
                    .child(pin('a', state.anchor_a == Some(cell_id), TEAL, cx))
                    .child(pin('b', state.anchor_b == Some(cell_id), MAGENTA, cx)),
            )
            .child(
                div()
                    .w(px(56.0))
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(event.tick.to_string()),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                this.lineage_select_event_open_map(event_id, cx);
            }))
            .into_any_element()
    }

    // ------------------------------------------------------------------
    // Right: A/B comparison and promoter check
    // ------------------------------------------------------------------

    fn lineage_comparison_panel(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let state = &self.lineage;
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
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
                    .child(compact_label(tr(lang, "lineage.compare.title"), CYAN))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .when(state.journal_compare.as_ref().is_some_and(|v| v.alignment == vitagene_protocol::sim_v2_queries::LineageAlignmentBasisV1::AssumedByPosition), |el| {
                                el.child(tr(lang, "lineage.compare.alignment_assumed_badge"))
                            })
                            .when(state.journal_compare.as_ref().is_some_and(|v| v.provenance.confirmed), |el| {
                                el.child(format!(" · {}", tr(lang, "lineage.compare.confirmed_event_badge")))
                            }),
                    ),
            );
        let cards = div()
            .flex()
            .items_center()
            .gap_2()
            .child(self.lineage_anchor_card(lang, 'a', true, cx));
        let cards = cards
            .child(Self::compact_button(
                "lineage-swap-ab",
                "⇄",
                false,
                AMBER,
                cx,
                |this, _window, cx| this.lineage_swap_anchors(cx),
            ))
            .child(self.lineage_anchor_card(lang, 'b', false, cx));
        panel = panel.child(cards);
        if let Some(slot) = state.journal_picker {
            let (current, color) = if slot == 'a' {
                (state.anchor_a, TEAL)
            } else {
                (state.anchor_b, MAGENTA)
            };
            let mut row = div()
                .id("lineage-journal-picker")
                .debug_selector(|| "lineage-journal-picker".to_owned())
                .flex()
                .items_center()
                .flex_wrap()
                .gap_1()
                .max_h(px(100.0))
                .overflow_y_scroll();
            for cell_id in state.journal_comparison_cells() {
                row = row.child(Self::compact_button(
                    format!("lineage-anchor-{slot}-{cell_id}"),
                    format!("#{cell_id}"),
                    current == Some(cell_id),
                    color,
                    cx,
                    move |this, _window, cx| this.lineage_pin_cell(slot, cell_id, cx),
                ));
            }
            panel = panel.child(row);
        }
        panel
            .child(self.lineage_relationship_section(lang, cx))
            .child(self.lineage_comparison_body(lang, cx))
    }

    fn lineage_anchor_card(
        &self,
        lang: Language,
        slot: char,
        left: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = &self.lineage;
        let (cell_id, color, side) = if left {
            (state.anchor_a, TEAL, LineageGenomeSideV1::Left)
        } else {
            (state.anchor_b, MAGENTA, LineageGenomeSideV1::Right)
        };
        let genome = state
            .journal_compare
            .as_ref()
            .map(|view| {
                if left {
                    view.left.clone()
                } else {
                    view.right.clone()
                }
            })
            .or_else(|| cell_id.and_then(|id| state.resolve_cell_genome(id)));
        let depth = cell_id
            .and_then(|id| state.map_nodes.get(&id))
            .and_then(|node| node.birth_depth);
        let visual = self.lineage_visual_for(cell_id, genome.as_ref());
        let label = format!(
            "{}  {}",
            side_label(lang, side),
            cell_id
                .map(|id| format!("#{id}"))
                .unwrap_or_else(|| tr(lang, "lineage.unknown"))
        );
        let mut detail = genome
            .as_ref()
            .map(short_genome)
            .unwrap_or_else(|| tr(lang, "lineage.compare.no_genome"));
        if let Some(depth) = depth {
            detail.push_str(" · ");
            detail.push_str(&tr_fmt(
                lang,
                "lineage.compare.depth",
                &[&depth.to_string()],
            ));
        }
        let open = state.journal_picker == Some(slot);
        div()
            .id(SharedString::from(format!("lineage-anchor-{slot}")))
            .debug_selector(move || format!("lineage-anchor-{slot}"))
            .role(gpui::Role::Button)
            .aria_label(format!(
                "{label} · {detail} · {}",
                tr(lang, "lineage.journal.pick")
            ))
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(color))
            .bg(rgb(if open { 0x10_2A_3A } else { PANEL }))
            .cursor_pointer()
            .hover(|style| style.bg(rgb(0x12_28_3A)))
            .when_some(cell_id, |el, id| {
                el.child(lineage_portrait_widget(visual, 34.0, color, false, id))
            })
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(compact_label(label, color))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(rgb(MUTED))
                            .child(detail),
                    ),
            )
            .child(compact_label(if open { "▴" } else { "▾" }, color))
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                this.lineage.promoter_input = None;
                this.lineage.journal_picker = (!open).then_some(slot);
                cx.notify();
            }))
            .into_any_element()
    }

    fn lineage_relationship_section(&self, lang: Language, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.lineage;
        let mut section = div().flex().flex_wrap().items_center().gap_2();
        if state.relationship_error.is_some() {
            section = section.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "lineage.error.load_generic"))
                    .child(Self::compact_button(
                        "lineage-relationship-retry",
                        tr(lang, "lineage.retry"),
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.lineage_retry(cx),
                    )),
            );
            return section.into_any_element();
        }
        let Some(view) = state.relationship.as_ref() else {
            return section
                .child(div().text_xs().text_color(rgb(MUTED)).child(
                    if state.relationship_request_needed || state.pending_relationship.is_some() {
                        tr(lang, "lineage.relationship.loading")
                    } else {
                        tr(lang, "lineage.relationship.none")
                    },
                ))
                .into_any_element();
        };
        let kind_key = match view.kind {
            LineageRelationshipKindV1::SameCell => "lineage.relationship.kind.same_cell",
            LineageRelationshipKindV1::DirectAncestor => {
                "lineage.relationship.kind.direct_ancestor"
            }
            LineageRelationshipKindV1::Siblings => "lineage.relationship.kind.siblings",
            LineageRelationshipKindV1::Related => "lineage.relationship.kind.related",
            LineageRelationshipKindV1::Unrelated => "lineage.relationship.kind.unrelated",
            LineageRelationshipKindV1::Unknown => "lineage.relationship.kind.unknown",
        };
        let (glyph, color) = match view.kind {
            LineageRelationshipKindV1::SameCell => ("●", MUTED),
            LineageRelationshipKindV1::DirectAncestor => ("⇡", TEAL),
            LineageRelationshipKindV1::Siblings => ("⇄", CYAN),
            LineageRelationshipKindV1::Related => ("◆", CYAN),
            LineageRelationshipKindV1::Unrelated => ("◇", AMBER),
            LineageRelationshipKindV1::Unknown => ("?", AMBER),
        };
        section = section.child(
            div()
                .text_xs()
                .text_color(rgb(color))
                .child(format!("{glyph} {}", tr(lang, kind_key))),
        );
        if view.kind == LineageRelationshipKindV1::Unknown || !view.complete {
            let reasons: Vec<String> = view
                .completeness
                .notices
                .iter()
                .map(|notice| reason_label(lang, notice.reason))
                .collect();
            section = section.child(div().text_size(px(10.0)).text_color(rgb(AMBER)).child(
                if reasons.is_empty() {
                    tr(lang, "lineage.relationship.archive_incomplete")
                } else {
                    format!(
                        "{}: {}",
                        tr(lang, "lineage.relationship.archive_incomplete"),
                        reasons.join(" · ")
                    )
                },
            ));
        }
        if view.common_ancestors.len() > 1 {
            section = section.child(div().text_size(px(10.0)).text_color(rgb(AMBER)).child(
                tr_fmt(
                    lang,
                    "lineage.relationship.multiple",
                    &[&view.common_ancestors.len().to_string()],
                ),
            ));
        }
        if !view.common_ancestors.is_empty() {
            let mut row = div().flex().items_center().flex_wrap().gap_1().child(
                div()
                    .text_size(px(10.0))
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lineage.relationship.common_ancestors")),
            );
            for ancestor in &view.common_ancestors {
                let cell_id = ancestor.cell_id;
                let label = tr_fmt(
                    lang,
                    "lineage.relationship.ancestor_button",
                    &[
                        &cell_id.to_string(),
                        &ancestor.generation_gap_left.to_string(),
                        &ancestor.generation_gap_right.to_string(),
                    ],
                );
                row = row.child(Self::compact_button(
                    format!("lineage-ancestor-{cell_id}"),
                    label,
                    false,
                    if ancestor.confirmed { TEAL } else { AMBER },
                    cx,
                    move |this, _window, cx| {
                        this.lineage.mode = LineageMode::Map;
                        this.lineage.focus_area = LineageFocusArea::Map;
                        this.lineage.select_cell(cell_id);
                        this.lineage_drive(cx);
                        cx.notify();
                    },
                ));
            }
            section = section.child(row);
        }
        let mut aria = format!(
            "{} · {}",
            tr(lang, "lineage.relationship.common_ancestors"),
            tr(lang, kind_key)
        );
        for ancestor in &view.common_ancestors {
            aria.push_str(&format!(" · #{}", ancestor.cell_id));
        }
        section
            .id("lineage-relationship")
            .accessibility_id("lineage-relationship")
            .role(gpui::Role::Group)
            .aria_label(aria)
            .into_any_element()
    }

    fn lineage_comparison_body(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let state = &self.lineage;
        let mut body = div().flex().flex_col().gap_2();
        if let Some(blocker) = state.journal_compare_blocker.as_ref() {
            return body.child(
                div()
                    .p_2()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(LINE))
                    .bg(rgb(PANEL))
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(compare_blocker_label(lang, blocker)),
            );
        }
        if state.journal_compare_error.is_some() {
            return body.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "lineage.compare.error_generic"))
                    .child(Self::compact_button(
                        "lineage-compare-retry",
                        tr(lang, "lineage.retry"),
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.lineage_retry(cx),
                    )),
            );
        }
        let Some(view) = state.journal_compare.as_ref() else {
            return body.child(div().text_xs().text_color(rgb(MUTED)).child(
                if state.journal_compare_request_needed || state.pending_journal_compare.is_some() {
                    tr(lang, "lineage.compare.loading")
                } else {
                    tr(lang, "lineage.compare.no_pair")
                },
            ));
        };
        if !view.available {
            let side = view.unavailable_side;
            let reason = view
                .unavailable_reason
                .map(|reason| reason_label(lang, reason))
                .unwrap_or_else(|| tr(lang, "lineage.compare.unavailable"));
            let text = match side {
                Some(side) => tr_fmt(
                    lang,
                    "lineage.compare.unavailable_side",
                    &[side_label(lang, side).as_str(), reason.as_str()],
                ),
                None => reason,
            };
            body = body.child(
                div()
                    .p_2()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(AMBER))
                    .bg(rgb(PANEL))
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(text),
            );
        } else {
            let summary_line = comparison_summary_line(lang, view);
            body = body.child(
                div()
                    .id("lineage-compare-summary")
                    .debug_selector(|| "lineage-compare-summary".to_owned())
                    .role(gpui::Role::Group)
                    .aria_label(summary_line.clone())
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child(summary_line),
                    )
                    // The shared mutation card discloses the detailed alignment and event evidence.
                    .children(view.gaps.iter().map(|reason| {
                        div()
                            .text_color(rgb(AMBER))
                            .child(reason_label(lang, *reason))
                    })),
            );
            body = body.child(self.lineage_genes_table(lang, view, cx));
            if let Some(card) = self.lineage_mutation_card(lang, view, CompareSource::Journal, cx) {
                body = body.child(card);
            }
            if view.next_cursor.is_some() {
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(Self::compact_button(
                            "lineage-compare-load-more",
                            tr(lang, "lineage.load_more"),
                            false,
                            CYAN,
                            cx,
                            |this, _window, cx| {
                                this.lineage_load_more_compare(CompareSource::Journal, cx)
                            },
                        ))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(AMBER))
                                .child(tr(lang, "lineage.more_available")),
                        ),
                );
            }
            if state.details_open {
                body = body.child(self.lineage_genome_other_diffs(lang, view));
            }
        }
        body = body.child(self.lineage_promoter_section(lang, cx));
        body
    }

    fn lineage_genes_table(
        &self,
        lang: Language,
        view: &vitagene_protocol::sim_v2_queries::LineageGenomeComparisonViewV1,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &self.lineage;
        let mut table = div().flex().flex_col().gap(px(2.0));
        let col_gene = tr(lang, "lineage.compare.col.gene");
        let col_a = format!(
            "{} · #{}",
            tr(lang, "lineage.side.a"),
            state
                .anchor_a
                .map(|id| id.to_string())
                .unwrap_or_else(|| "—".to_owned())
        );
        let col_b = format!(
            "{} · #{}",
            tr(lang, "lineage.side.b"),
            state
                .anchor_b
                .map(|id| id.to_string())
                .unwrap_or_else(|| "—".to_owned())
        );
        table = table.child(
            div()
                .id("lineage-genes-header")
                .debug_selector(|| "lineage-genes-header".to_owned())
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .text_size(px(10.0))
                .text_color(rgb(MUTED))
                .role(gpui::Role::Group)
                .aria_label(format!("{col_gene} · {col_a} · {col_b}"))
                .child(div().flex_1().child(col_gene))
                .child(div().w(px(118.0)).child(col_a))
                .child(div().w(px(118.0)).child(col_b)),
        );
        for gene in &view.genes {
            let index = gene.index;
            let selected = state.selected_gene == Some(index);
            let (glyph, color) = match gene.kind {
                LineageGeneDiffKindV1::Identical => ("·", MUTED),
                LineageGeneDiffKindV1::Added => ("+", TEAL),
                LineageGeneDiffKindV1::Removed => ("−", MAGENTA),
                LineageGeneDiffKindV1::Modified => ("◆", MAGENTA),
            };
            let name = gene
                .name_left
                .as_deref()
                .or(gene.name_right.as_deref())
                .unwrap_or("?");
            let name_cell = if gene.name_changed {
                format!(
                    "{} → {}",
                    gene.name_left.as_deref().unwrap_or("—"),
                    gene.name_right.as_deref().unwrap_or("—")
                )
            } else {
                name.to_owned()
            };
            let replacement = gene_replacement_ops(view, gene.index);
            let left_summary = match &replacement {
                Some((old, _)) => format!("− {old}"),
                None => gene_side_summary(lang, gene, true),
            };
            let right_summary = match &replacement {
                Some((_, new)) => format!("+ {new}"),
                None => gene_side_summary(lang, gene, false),
            };
            let row_aria = match &replacement {
                Some((old, new)) => format!("#{index} {name_cell} · {old} → {new}"),
                None => format!(
                    "#{index} {name_cell} · {} · {}",
                    sanitize_display(&left_summary),
                    sanitize_display(&right_summary)
                ),
            };
            let row = div()
                .id(SharedString::from(format!("lineage-gene-row-{index}")))
                .debug_selector(move || format!("lineage-gene-row-{index}"))
                .role(gpui::Role::Button)
                .aria_label(row_aria)
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .min_h(px(24.0))
                .py(px(2.0))
                .rounded_sm()
                .border_1()
                .border_color(rgb(if selected { CYAN } else { LINE }))
                .bg(rgb(if selected { 0x10_2A_3A } else { PANEL }))
                .text_xs()
                .cursor_pointer()
                .hover(|style| style.bg(rgb(0x0C_1C_28)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(div().text_color(rgb(color)).child(glyph))
                        .child(
                            div()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .text_color(rgb(if gene.kind == LineageGeneDiffKindV1::Identical {
                                    MUTED
                                } else {
                                    TEXT
                                }))
                                .child(sanitize_display(&name_cell)),
                        )
                        .when_some(replacement.clone(), |el, (old, new)| {
                            el.child(
                                div()
                                    .text_size(px(9.0))
                                    .text_color(rgb(AMBER))
                                    .child(format!("{old} → {new}")),
                            )
                        }),
                )
                .child(
                    div()
                        .w(px(118.0))
                        .text_color(rgb(if replacement.is_some() {
                            MAGENTA
                        } else if gene.kind == LineageGeneDiffKindV1::Identical {
                            MUTED
                        } else {
                            TEAL
                        }))
                        .child(sanitize_display(&left_summary)),
                )
                .child(
                    div()
                        .w(px(118.0))
                        .text_color(rgb(if replacement.is_some() {
                            TEAL
                        } else if gene.kind == LineageGeneDiffKindV1::Identical {
                            MUTED
                        } else {
                            TEAL
                        }))
                        .child(sanitize_display(&right_summary)),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    this.lineage_select_gene(index, cx);
                }));
            table = table.child(row);
        }
        table
    }

    fn lineage_gene_diffs_section(
        &self,
        lang: Language,
        view: &vitagene_protocol::sim_v2_queries::LineageGenomeComparisonViewV1,
        gene_index: u16,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut section = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL));
        let rows: Vec<&LineageInstructionDiffV1> = view
            .instructions
            .iter()
            .filter(|row| row.gene_index == gene_index)
            .collect();
        let total_for_gene = view
            .genes
            .iter()
            .find(|gene| gene.index == gene_index)
            .map(|gene| gene.instruction_diff_count)
            .unwrap_or(0);
        section = section.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(compact_label(
                    tr_fmt(
                        lang,
                        "lineage.compare.instructions_title",
                        &[&rows.len().to_string(), &total_for_gene.to_string()],
                    ),
                    CYAN,
                ))
                .when(view.next_cursor.is_some(), |el| {
                    el.child(Self::compact_button(
                        "lineage-compare-load-more",
                        tr(lang, "lineage.load_more"),
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| {
                            this.lineage_load_more_compare(CompareSource::Journal, cx)
                        },
                    ))
                }),
        );
        if rows.is_empty() {
            section = section.child(div().text_xs().text_color(rgb(MUTED)).child(
                if total_for_gene == 0 {
                    tr(lang, "lineage.compare.no_gene_instruction_diffs")
                } else {
                    tr(lang, "lineage.compare.diffs_not_loaded")
                },
            ));
            return section;
        }
        let mut list = div()
            .id("lineage-diff-list")
            .flex()
            .flex_col()
            .gap_1()
            .max_h(px(190.0))
            .overflow_y_scroll();
        for row in rows {
            let mut row_box = div()
                .flex()
                .flex_col()
                .gap_0()
                .p_1()
                .rounded_sm()
                .border_1()
                .border_color(rgb(LINE))
                .bg(rgb(PANEL_ALT))
                .text_size(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(div().text_color(rgb(CYAN)).child(format!(
                            "pc {} · {}",
                            row.pc,
                            format_word_diff_kind(lang, row.kind)
                        )))
                        .child(div().text_color(rgb(MUTED)).child(format!(
                                "{} {} / {} {}",
                                tr(lang, "lineage.side.a"),
                                row.left_line
                                    .map(|line| line.to_string())
                                    .unwrap_or_else(|| "—".to_owned()),
                                tr(lang, "lineage.side.b"),
                                row.right_line
                                    .map(|line| line.to_string())
                                    .unwrap_or_else(|| "—".to_owned())
                            ))),
                );
            if matches!(
                row.kind,
                LineageWordDiffKindV1::Replaced | LineageWordDiffKindV1::Removed
            ) && (row.left_text.is_some() || row.left_word.is_some())
            {
                row_box = row_box.child(div().text_color(rgb(MAGENTA)).child(format!(
                            "− {}",
                            row.left_text
                                .as_deref()
                                .map(sanitize_display)
                                .unwrap_or_else(|| format!(
                                    "word {:?}",
                                    row.left_word.unwrap_or(0)
                                ))
                        )));
                for line in &row.left_context {
                    row_box = row_box.child(
                        div()
                            .text_color(rgb(MUTED))
                            .child(format!("  {}", sanitize_display(line))),
                    );
                }
            }
            if matches!(
                row.kind,
                LineageWordDiffKindV1::Replaced | LineageWordDiffKindV1::Inserted
            ) && (row.right_text.is_some() || row.right_word.is_some())
            {
                row_box = row_box.child(div().text_color(rgb(TEAL)).child(format!(
                            "+ {}",
                            row.right_text
                                .as_deref()
                                .map(sanitize_display)
                                .unwrap_or_else(|| format!(
                                    "word {:?}",
                                    row.right_word.unwrap_or(0)
                                ))
                        )));
                for line in &row.right_context {
                    row_box = row_box.child(
                        div()
                            .text_color(rgb(MUTED))
                            .child(format!("  {}", sanitize_display(line))),
                    );
                }
            }
            list = list.child(row_box);
        }
        section.child(list)
    }

    fn lineage_genome_other_diffs(
        &self,
        lang: Language,
        view: &vitagene_protocol::sim_v2_queries::LineageGenomeComparisonViewV1,
    ) -> Div {
        let mut section = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL))
            .text_xs();
        // Constants.
        section = section.child(compact_label(
            tr(lang, "lineage.compare.constants_title"),
            CYAN,
        ));
        if view.constants.is_empty() {
            section = section.child(
                div()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lineage.compare.constants_same")),
            );
        } else {
            for row in &view.constants {
                section = section.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_color(rgb(TEXT))
                        .child(div().text_color(rgb(CYAN)).child(tr_fmt(
                            lang,
                            "lineage.compare.constant_index",
                            &[&row.index.to_string()],
                        )))
                        .child(
                            div()
                                .text_color(rgb(AMBER))
                                .child(format_constant_diff_kind(lang, row.kind)),
                        )
                        .child(format!(
                            "{} → {}",
                            row.left
                                .map(|v| v.to_string())
                                .unwrap_or_else(|| "—".to_owned()),
                            row.right
                                .map(|v| v.to_string())
                                .unwrap_or_else(|| "—".to_owned())
                        )),
                );
            }
        }
        // Noncoding.
        section = section.child(compact_label(
            tr(lang, "lineage.compare.noncoding_title"),
            CYAN,
        ));
        section = section.child(
            div()
                .text_color(rgb(if view.noncoding.changed { AMBER } else { MUTED }))
                .child(if view.noncoding.changed {
                    tr_fmt(
                        lang,
                        "lineage.compare.noncoding_changed",
                        &[
                            &view.noncoding.differing_bytes.to_string(),
                            &view.noncoding.left_len.to_string(),
                            &view.noncoding.right_len.to_string(),
                            &view.noncoding.bytes_added.to_string(),
                            &view.noncoding.bytes_removed.to_string(),
                        ],
                    )
                } else {
                    tr(lang, "lineage.compare.noncoding_same")
                }),
        );
        // Mutator locus (VGEN v2).
        section = section.child(compact_label(
            tr(lang, "lineage.compare.mutator_title"),
            CYAN,
        ));
        let left_mutator = view
            .left_description
            .as_ref()
            .and_then(|descriptor| descriptor.mutator.as_ref());
        let right_mutator = view
            .right_description
            .as_ref()
            .and_then(|descriptor| descriptor.mutator.as_ref());
        if left_mutator.is_none() && right_mutator.is_none() {
            section = section.child(
                div()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lineage.compare.mutator_absent")),
            );
        } else {
            for (side, mutator) in [
                (side_label(lang, LineageGenomeSideV1::Left), left_mutator),
                (side_label(lang, LineageGenomeSideV1::Right), right_mutator),
            ] {
                section = section.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_color(rgb(TEXT))
                        .child(div().text_color(rgb(CYAN)).child(side))
                        .child(match mutator {
                            Some(mutator) => format!(
                                "{} · {} · {} · {}",
                                tr(lang, "lineage.compare.mutator_identity"),
                                tr_fmt(
                                    lang,
                                    "lineage.compare.mutator_fidelity",
                                    &[&localize_decimal(
                                        lang,
                                        &format_q16_16(i64::from(mutator.fidelity_q16), 4),
                                    )]
                                ),
                                tr_fmt(
                                    lang,
                                    "lineage.compare.mutator_crossover",
                                    &[&mutator.crossover_weight.to_string()]
                                ),
                                tr_fmt(
                                    lang,
                                    "lineage.compare.mutator_weights",
                                    &[&mutator
                                        .weights
                                        .iter()
                                        .map(u16::to_string)
                                        .collect::<Vec<_>>()
                                        .join(",")]
                                )
                            ),
                            None => tr(lang, "lineage.compare.mutator_absent"),
                        }),
                );
            }
        }
        if !view.gaps.is_empty() {
            let gaps: Vec<String> = view
                .gaps
                .iter()
                .map(|reason| reason_label(lang, *reason))
                .collect();
            section = section.child(div().text_color(rgb(AMBER)).child(format!(
                "{}: {}",
                tr(lang, "lineage.compare.gaps"),
                gaps.join(" · ")
            )));
        }
        section
    }

    // ------------------------------------------------------------------
    // Promoter check (VIT-262)
    // ------------------------------------------------------------------

    fn lineage_promoter_section(&self, lang: Language, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.lineage;
        let mut aria_parts: Vec<String> = vec![
            tr(lang, "lineage.promoter.title"),
            tr(lang, "lineage.promoter.condition_only"),
        ];
        let mut section = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(compact_label(tr(lang, "lineage.promoter.title"), MAGENTA))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "lineage.promoter.condition_only")),
                    ),
            );
        if let Some(view) = state
            .journal_compare
            .as_ref()
            .filter(|view| !view.available)
        {
            let side_name = view
                .unavailable_side
                .map(|side| side_label(lang, side))
                .unwrap_or_else(|| tr(lang, "lineage.unknown"));
            let mut text = tr_fmt(lang, "lineage.promoter.program_unavailable", &[&side_name]);
            if let Some(reason) = view.unavailable_reason {
                text.push_str(" · ");
                text.push_str(&reason_label(lang, reason));
            }
            aria_parts.push(text.clone());
            return section
                .child(
                    div().text_xs().text_color(rgb(AMBER)).child(text).child(
                        div()
                            .text_size(px(10.0))
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "lineage.promoter.not_division_note")),
                    ),
                )
                .into_any_element();
        }
        if let Some(blocker) = state.promoter_blocker.as_ref() {
            return section
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(AMBER))
                        .child(promoter_blocker_label(lang, blocker))
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(rgb(MUTED))
                                .child(tr(lang, "lineage.promoter.not_division_note")),
                        ),
                )
                .into_any_element();
        }
        let Some(gene) = state.selected_journal_gene().cloned() else {
            return section
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "lineage.promoter.gene_not_found"))
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(rgb(MUTED))
                                .child(tr(lang, "lineage.promoter.not_division_note")),
                        ),
                )
                .into_any_element();
        };
        let gene_name = gene
            .name_right
            .as_deref()
            .or(gene.name_left.as_deref())
            .unwrap_or("?");
        let slider = state.promoter_slider();
        let value_text =
            lineage_energy_unit(lang, &format_energy_u_lang(lang, slider.value_q16_16));
        let origin = self.lineage_energy_source(lang);
        let energy_label = tr_fmt(
            lang,
            "lineage.promoter.energy_label",
            &[&sanitize_display(gene_name)],
        );
        let range = tr_fmt(
            lang,
            "lineage.promoter.slider_range",
            &[
                &lineage_energy_unit(lang, &format_energy_u_lang(lang, slider.min_q16_16)),
                &lineage_energy_unit(lang, &format_energy_u_lang(lang, slider.max_q16_16)),
            ],
        );
        aria_parts.extend([
            energy_label.clone(),
            value_text.clone(),
            origin.clone(),
            range.clone(),
        ]);
        let same = gene.promoter_left.is_some() && gene.promoter_left == gene.promoter_right;
        if same {
            aria_parts.push(tr(lang, "lineage.promoter.both_same"));
        }
        let sides = [
            (true, TEAL, LineageGenomeSideV1::Left, &gene.promoter_left),
            (
                false,
                MAGENTA,
                LineageGenomeSideV1::Right,
                &gene.promoter_right,
            ),
        ];
        for (left, color, side, promoter) in sides {
            let label = side_label(lang, side);
            let expression = match promoter {
                None => tr_fmt(lang, "lineage.promoter.gene_absent", &[&label]),
                Some(promoter) if promoter.conditions.is_empty() => {
                    tr(lang, "lineage.promoter.constitutive")
                }
                Some(promoter) => {
                    let op = tr(
                        lang,
                        match promoter.logic {
                            vitagene_protocol::sim_v2_queries::LineagePromoterLogicV1::All => {
                                "lineage.promoter.all"
                            }
                            vitagene_protocol::sim_v2_queries::LineagePromoterLogicV1::Any => {
                                "lineage.promoter.any"
                            }
                        },
                    );
                    aria_parts.push(format_promoter_logic(lang, promoter.logic));
                    promoter
                        .conditions
                        .iter()
                        .map(|cond| format_condition(lang, cond))
                        .collect::<Vec<_>>()
                        .join(&format!("  {op}  "))
                }
            };
            aria_parts.push(format!(
                "{} · {expression}",
                tr_fmt(lang, "lineage.promoter.side_conditions", &[&label])
            ));
            if same && !left {
                continue;
            }
            section = section.child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(compact_label(
                        if same {
                            format!("{label} = {}", tr(lang, "lineage.side.b"))
                        } else {
                            label
                        },
                        if same { CYAN } else { color },
                    ))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(expression)),
            );
        }

        let editing = state.promoter_input.as_deref();
        let invalid = editing.is_some_and(|s| !s.is_empty() && slider.parse_input(s).is_none());
        let hint = if invalid {
            tr_fmt(
                lang,
                "lineage.promoter.invalid",
                &[
                    &format_energy_u_lang(lang, slider.min_q16_16),
                    &format_energy_u_lang(lang, slider.max_q16_16),
                ],
            )
        } else if editing.is_some() {
            tr(lang, "lineage.promoter.editing")
        } else {
            origin
        };
        let value_button = Self::compact_button_with_hint(
            "lineage-promoter-input",
            editing
                .map(|input| format!("{input}│"))
                .unwrap_or(value_text),
            tr(lang, "lineage.promoter.edit"),
            editing.is_some(),
            AMBER,
            cx,
            |this, window, cx| {
                window.focus(&this.focus_handle, cx);
                this.lineage.focus_area = LineageFocusArea::PromoterSlider;
                this.lineage.promoter_input = Some(String::new());
                cx.notify();
            },
        )
        .min_w(px(84.0))
        .flex_none();
        section = section
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(compact_label(energy_label, TEXT))
                    .child(value_button)
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(if invalid { AMBER } else { MUTED }))
                            .child(hint),
                    ),
            )
            .child(self.lineage_promoter_slider_widget(lang, slider, cx));

        let busy = state.promoter_request_needed
            || state.pending_promoter.is_some()
            || state.promoter_state == LineageLoadState::Loading;
        let mut results = div().flex().items_center().gap_2().min_h(px(26.0));
        let mut missing = false;
        for (left, color, side, _) in sides {
            let label = side_label(lang, side);
            let (badge_color, result) = if let Some(target) = state.promoter_target_for_side(left) {
                let (badge_color, glyph, mut outcome_label) = status_badge(lang, target.outcome);
                if target.outcome == LineagePromoterOutcomeV1::Unavailable
                    && let Some(missing) = target
                        .conditions
                        .iter()
                        .find(|condition| condition.origin == LineageInputOriginV1::Missing)
                {
                    outcome_label = tr_fmt(
                        lang,
                        "lineage.promoter.missing_input",
                        &[&condition_source_label(&missing.condition)],
                    );
                }
                aria_parts.push(format!(
                    "{label} · {}",
                    format_outcome(lang, target.outcome)
                ));
                if let Some(reason) = target.unavailable_reason {
                    aria_parts.push(reason_label(lang, reason));
                }
                (badge_color, format!("{glyph} {outcome_label}"))
            } else if busy {
                (MUTED, tr(lang, "lineage.promoter.pending"))
            } else {
                missing = true;
                (AMBER, tr(lang, "lineage.promoter.unavailable"))
            };
            let slot = if left { 'a' } else { 'b' };
            results = results.child(
                div()
                    .id(SharedString::from(format!(
                        "lineage-promoter-result-{slot}"
                    )))
                    .debug_selector(move || format!("lineage-promoter-result-{slot}"))
                    .role(gpui::Role::Group)
                    .aria_label(format!("{label} · {result}"))
                    .flex_1()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(compact_label(label, color))
                    .child(compact_label(result, badge_color)),
            );
        }
        section = section.child(results.child(Self::compact_button(
            "lineage-promoter-details",
            tr(
                lang,
                if state.promoter_details_open {
                    "lineage.promoter.collapse"
                } else {
                    "lineage.promoter.details"
                },
            ),
            state.promoter_details_open,
            CYAN,
            cx,
            |this, _window, cx| {
                this.lineage.promoter_details_open = !this.lineage.promoter_details_open;
                cx.notify();
            },
        )));
        if state.promoter_error.is_some() || missing {
            section = section.child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(compact_label(tr(lang, "lineage.promoter.no_result"), AMBER))
                    .child(Self::compact_button(
                        "lineage-promoter-retry",
                        tr(lang, "lineage.retry"),
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.lineage_retry(cx),
                    )),
            );
        }

        // Derive the number of input rows from the comparison, not the
        // transient reply. Pending checks must not reflow the scroll panel.
        if state.promoter_details_open {
            for (left, color, side, promoter) in sides {
                let target = state.promoter_target_for_side(left);
                let label = side_label(lang, side);
                let reason = target
                    .and_then(|t| t.unavailable_reason)
                    .map(|r| reason_label(lang, r))
                    .unwrap_or_default();
                let mut detail = div()
                    .flex()
                    .flex_col()
                    .gap_0()
                    .p_1()
                    .rounded_sm()
                    .bg(rgb(PANEL_ALT))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(compact_label(label, color))
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(rgb(AMBER))
                                    .child(reason),
                            ),
                    );
                if let Some(promoter) = promoter {
                    for condition in &promoter.conditions {
                        let evaluation = target
                            .and_then(|t| t.conditions.iter().find(|c| &c.condition == condition));
                        let input = target.and_then(|t| {
                            t.inputs.iter().find(|v| {
                                v.source_kind == condition.source_kind
                                    && v.source_index == condition.source_index
                            })
                        });
                        let (raw, origin, unavailable) = if let Some(evaluation) = evaluation {
                            (
                                evaluation.value_q16_16,
                                evaluation.origin,
                                evaluation.unavailable_reason,
                            )
                        } else if let Some(input) = input {
                            (input.value_q16_16, input.origin, input.unavailable_reason)
                        } else {
                            (None, LineageInputOriginV1::Missing, None)
                        };
                        let value = raw
                            .map(|raw| {
                                format_promoter_value(
                                    lang,
                                    condition.source_kind,
                                    condition.source_index,
                                    raw,
                                )
                            })
                            .unwrap_or_else(|| "—".to_owned());
                        let source = if busy && target.is_none() {
                            tr(lang, "lineage.promoter.pending")
                        } else if origin == LineageInputOriginV1::PlayerOverride
                            && condition.source_kind == LineageConditionSourceKindV1::Channel
                            && condition.source_index == vitagene_genome::Channel::Energy as u8
                        {
                            if state.promoter_energy_user_set {
                                tr(lang, "lineage.promoter.manual")
                            } else {
                                self.lineage_energy_source(lang)
                            }
                        } else if origin == LineageInputOriginV1::Snapshot
                            && let Some(id) = target.and_then(|t| t.cell_id)
                            && let Some(reply) = state.promoter_evaluation.as_ref()
                        {
                            tr_fmt(
                                lang,
                                "lineage.promoter.measured",
                                &[&id.to_string(), &reply.snapshot.tick.to_string()],
                            )
                        } else {
                            format_input_origin(lang, origin)
                        };
                        let truth = evaluation
                            .map(|v| format_truth(lang, v.outcome))
                            .unwrap_or_else(|| "—".to_owned());
                        let description = format!(
                            "{} · {truth} · {value} · {source}{}",
                            format_condition(lang, condition),
                            unavailable
                                .map(|r| format!(" · {}", reason_label(lang, r)))
                                .unwrap_or_default()
                        );
                        aria_parts.push(description.clone());
                        detail = detail.child(
                            div()
                                .min_h(px(18.0))
                                .text_size(px(11.0))
                                .text_color(rgb(TEXT))
                                .child(description),
                        );
                    }
                }
                section = section.child(detail);
            }
            section = section
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(rgb(MUTED))
                        .child(range),
                )
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "lineage.promoter.slider_hint")),
                )
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "lineage.promoter.not_division_note")),
                );
        }
        section
            .id("lineage-promoter-section")
            .debug_selector(|| "lineage-promoter-section".to_owned())
            .role(gpui::Role::Group)
            .aria_label(aria_parts.join(" · "))
            .into_any_element()
    }

    fn lineage_energy_source(&self, lang: Language) -> String {
        let state = &self.lineage;
        let measured = match (state.focus_cell_id, state.promoter_measurement()) {
            (Some(id), Some((energy, tick))) => {
                let previous = state.map.as_ref().is_some_and(|map| {
                    map.passport.status
                        == vitagene_protocol::sim_v2_queries::LineageLifeStatusV1::Dead
                        || tick.is_some_and(|t| t < map.snapshot.tick)
                });
                let source = tr_fmt(
                    lang,
                    if previous {
                        "lineage.promoter.last_measurement"
                    } else {
                        "lineage.promoter.measured"
                    },
                    &[
                        &id.to_string(),
                        &tick
                            .map(|t| t.to_string())
                            .unwrap_or_else(|| "—".to_owned()),
                    ],
                );
                if state.promoter_energy_user_set {
                    let value = lineage_energy_unit(lang, &format_energy_u_lang(lang, energy));
                    format!(
                        "{} · {source}",
                        tr_fmt(lang, "lineage.promoter.baseline", &[&value])
                    )
                } else {
                    source
                }
            }
            _ if state.promoter_energy_user_set => return tr(lang, "lineage.promoter.manual"),
            _ => tr(lang, "lineage.promoter.origin_missing"),
        };
        if state.promoter_energy_user_set {
            format!("{} · {measured}", tr(lang, "lineage.promoter.manual"))
        } else {
            measured
        }
    }

    fn lineage_promoter_slider_widget(
        &self,
        lang: Language,
        slider: PromoterSliderModel,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let bounds_rc = self.lineage_slider_bounds.clone();
        let fraction = slider.fraction();
        let focused = self.lineage.focus_area == LineageFocusArea::PromoterSlider;
        let canvas = gpui::canvas(
            move |bounds, _window, _cx| {
                *bounds_rc.borrow_mut() = Some((
                    bounds.origin.x.as_f32(),
                    bounds.origin.y.as_f32(),
                    bounds.size.width.as_f32(),
                    bounds.size.height.as_f32(),
                ));
                bounds
            },
            move |bounds, _prepaint, window, _cx| {
                let origin_x = bounds.origin.x.as_f32();
                let origin_y = bounds.origin.y.as_f32();
                let width = bounds.size.width.as_f32();
                let height = bounds.size.height.as_f32();
                let y = origin_y + height * 0.5;
                let x_end = origin_x + width.max(1.0);
                let mut track = PathBuilder::stroke(px(4.0));
                track.move_to(point(px(origin_x), px(y)));
                track.line_to(point(px(x_end), px(y)));
                if let Ok(path) = track.build() {
                    window.paint_path(path, rgb(LINE));
                }
                let x_value = origin_x + width * fraction;
                let mut fill = PathBuilder::stroke(px(4.0));
                fill.move_to(point(px(origin_x), px(y)));
                fill.line_to(point(px(x_value), px(y)));
                if let Ok(path) = fill.build() {
                    window.paint_path(path, rgb(AMBER));
                }
                let thumb = Bounds {
                    origin: point(px(x_value - 6.0), px(y - 6.0)),
                    size: size(px(12.0), px(12.0)),
                };
                window.paint_quad(gpui::fill(thumb, rgb(AMBER)));
            },
        )
        .absolute()
        .inset_0()
        .size_full();
        div()
            .id("lineage-promoter-slider")
            .debug_selector(|| "lineage-promoter-slider".to_owned())
            .role(gpui::Role::Slider)
            .aria_label(tr(lang, "lineage.promoter.slider_aria"))
            .aria_value(lineage_energy_unit(
                lang,
                &format_energy_u_lang(lang, slider.value_q16_16),
            ))
            .relative()
            .w_full()
            .h(px(24.0))
            .flex_none()
            .rounded_sm()
            .border_1()
            .border_color(gpui::transparent_black())
            .when(focused, |el| el.border_1().border_color(rgb(CYAN)))
            .cursor_pointer()
            .child(canvas)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    this.lineage_slider_mouse_down(event, cx);
                }),
            )
            .into_any_element()
    }
}

fn gene_side_summary(lang: Language, gene: &LineageGeneComparisonV1, left: bool) -> String {
    let promoter = if left {
        &gene.promoter_left
    } else {
        &gene.promoter_right
    };
    if let Some(promoter) = promoter
        && (gene.promoter_changed || gene.kind != LineageGeneDiffKindV1::Identical)
    {
        let thresholds: Vec<String> = promoter
            .conditions
            .iter()
            .map(|condition| match condition.source_kind {
                LineageConditionSourceKindV1::Channel => {
                    if condition.source_index == 1 {
                        lineage_energy_unit(
                            lang,
                            &format!(
                                "{} {}",
                                compare_op_symbol(condition.op),
                                format_units_q16_lang(lang, condition.threshold_q16_16)
                            ),
                        )
                    } else {
                        format_condition(lang, condition)
                    }
                }
                LineageConditionSourceKindV1::GeneActive => format_condition(lang, condition),
            })
            .collect();
        if !thresholds.is_empty() {
            return thresholds.join(match promoter.logic {
                vitagene_protocol::sim_v2_queries::LineagePromoterLogicV1::All => " ∧ ",
                vitagene_protocol::sim_v2_queries::LineagePromoterLogicV1::Any => " ∨ ",
            });
        }
    }
    let cost = if left {
        gene.expression_cost_left
    } else {
        gene.expression_cost_right
    };
    let instructions = if left {
        gene.instruction_count_left
    } else {
        gene.instruction_count_right
    };
    match (gene.kind, left) {
        (LineageGeneDiffKindV1::Added, true) => tr(lang, "lineage.gene.side.absent").to_owned(),
        (LineageGeneDiffKindV1::Removed, false) => tr(lang, "lineage.gene.side.absent").to_owned(),
        _ => {
            let mut parts = Vec::new();
            if let Some(cost) = cost {
                parts.push(lineage_energy_unit(lang, &format_energy_u_lang(lang, cost)));
            }
            if let Some(instructions) = instructions {
                parts.push(tr_fmt(
                    lang,
                    "lineage.gene.side.instructions",
                    &[&instructions.to_string()],
                ));
            }
            if parts.is_empty() {
                tr(lang, "lineage.gene.side.present").to_owned()
            } else {
                parts.join(" · ")
            }
        }
    }
}

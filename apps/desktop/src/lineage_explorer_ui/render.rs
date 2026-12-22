//! GPUI rendering for the cell lineage explorer overlay (map + passport +
//! energy chart). Journal/comparison rendering lives in `journal.rs`.

#[allow(unused_imports)]
use crate::*;

use std::collections::{BTreeMap, BTreeSet};

use gpui::{AnyElement, PathBuilder, fill, point};
use vitagene_render::{CellPhenotypeInstance, LodTier, PhenotypeVisual};

use crate::i18n::sanitize_display;
use crate::lineage_explorer::*;
use crate::phenotype_view::phenotype_visual_from_dto;
use vitagene_protocol::sim_v2_queries::LineageCountV1;
use vitagene_protocol::sim_v2_queries::{
    LineageAlignmentBasisV1, LineageBranchFateV1, LineageGeneComparisonV1, LineageGeneDiffKindV1,
    LineageGenomeSideV1, LineageInstructionDiffV1, LineageLifeStatusV1, LineageMapNodeV1,
    LineageOriginKindV1, LineagePassportV1, LineageProgramChangeKindV1, LineagePromoterConditionV1,
    LineageRelationKindV1, LineageWordDiffKindV1,
};

pub(super) fn lineage_energy_unit(lang: Language, value: &str) -> String {
    tr_fmt(lang, "lineage.unit.energy", &[value])
}

pub(super) fn lineage_biomass_unit(lang: Language, value: &str) -> String {
    tr_fmt(lang, "lineage.unit.biomass", &[value])
}

pub(super) fn lineage_count_text(lang: Language, count: &LineageCountV1) -> String {
    format_count_precision(lang, count)
}

fn lineage_kv_row(
    label: impl Into<gpui::SharedString>,
    value: impl Into<gpui::SharedString>,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .justify_between()
        .items_center()
        .gap_x_2()
        .text_xs()
        .child(div().text_color(rgb(MUTED)).child(label.into()))
        .child(
            div()
                .min_w(px(0.0))
                .text_color(rgb(TEXT))
                .font_weight(FontWeight::BOLD)
                .child(value.into()),
        )
}

/// Real phenotype portrait when data exists; neutral `#id` fallback without
/// any invented phenotype colour or shape.
pub(super) fn lineage_portrait_widget(
    visual: Option<PhenotypeVisual>,
    size_px: f32,
    ring_color: u32,
    focused: bool,
    cell_id: u64,
) -> AnyElement {
    let size = size_px.max(18.0);
    let radius = (size * 0.38).max(7.0);
    let border = if focused { CYAN } else { ring_color };
    let mut frame = div()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .border_2()
        .border_color(rgb(border))
        .bg(rgb(VIEWPORT_BG))
        .overflow_hidden();
    if let Some(visual) = visual {
        let color = visual.color().to_rgb_hex();
        frame = frame.child(
            gpui::canvas(
                move |bounds, _window, _cx| bounds,
                move |bounds, _prepaint, window, _cx| {
                    let center_x = bounds.origin.x.as_f32() + bounds.size.width.as_f32() * 0.5;
                    let center_y = bounds.origin.y.as_f32() + bounds.size.height.as_f32() * 0.5;
                    let local_radius = radius.min(bounds.size.width.as_f32() * 0.42);
                    let instance = CellPhenotypeInstance::from_visual(
                        &visual,
                        local_radius,
                        LodTier::Near,
                        0.0,
                    );
                    let boundary = instance.boundary(local_radius);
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
                        window.paint_path(path, rgb(color));
                    }
                    if let Some(stroke_px) = instance.wall_stroke_px() {
                        let inner = instance.inner_boundary(local_radius);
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
                        let wall = lighten_portrait_rgb(visual.rgb8);
                        if let Ok(path) = stroke.build() {
                            window.paint_path(path, rgb(wall));
                        }
                    }
                },
            )
            .size_full(),
        );
    } else {
        let text_size = (size * 0.30).clamp(7.0, 12.0);
        frame = frame.child(
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(MUTED))
                .child(div().text_size(px(text_size)).child(format!("#{cell_id}"))),
        );
    }
    frame.into_any_element()
}

fn lighten_portrait_rgb(rgb8: [u8; 3]) -> u32 {
    let mix = |channel: u8| -> u32 {
        (f32::from(channel) + (255.0 - f32::from(channel)) * 0.35)
            .round()
            .clamp(0.0, 255.0) as u32
    };
    (mix(rgb8[0]) << 16) | (mix(rgb8[1]) << 8) | mix(rgb8[2])
}

impl DesktopRuntime {
    pub(super) fn lineage_visual_for(
        &self,
        cell_id: Option<u64>,
        genome: Option<&GenomeRefV1>,
    ) -> Option<PhenotypeVisual> {
        if let Some(result) =
            genome.and_then(|genome| self.lineage.portrait_for_genome(Some(genome)))
        {
            return Some(phenotype_visual_from_dto(&result.phenotype));
        }
        if let Some(result) = self.phenotype_ui.selected.as_ref()
            && (result.cell_id.is_some() && result.cell_id == cell_id
                || genome.is_some_and(|genome| &result.genome == genome))
        {
            return Some(phenotype_visual_from_dto(&result.phenotype));
        }
        if let (Some(cell_id), Some(table)) = (cell_id, self.phenotype_ui.table.as_ref())
            && let Some(visual) = table.visual_for(cell_id)
        {
            return Some(visual);
        }
        None
    }

    // ------------------------------------------------------------------
    // Overlay root
    // ------------------------------------------------------------------

    pub(crate) fn lineage_overlay(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let viewport = window.viewport_size();
        let overlay_width = (viewport.width.as_f32() * 0.96).min(1500.0);
        let compact = overlay_width < 980.0;
        let state = &self.lineage;
        let header = self.lineage_header(lang, cx);
        let banners = self.lineage_status_banners(lang, cx);
        let content = if state.awaiting_recovery() {
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .child(banners.max_w(scaled_rem(580.0)))
        } else {
            let body = match state.mode {
                LineageMode::Map => self.lineage_map_mode(lang, compact, window, cx),
                LineageMode::Journal => self.lineage_journal_mode(lang, compact, window, cx),
            };
            let scrolls = &self.lineage_scrolls;
            let handles = match (state.mode, compact) {
                (LineageMode::Map, true) => [Some(scrolls.stacked_map.clone()), None],
                (LineageMode::Map, false) => {
                    [Some(scrolls.map.clone()), Some(scrolls.passport.clone())]
                }
                (LineageMode::Journal, true) => [
                    Some(scrolls.stacked_journal.clone()),
                    Some(self.lineage_journal_scroll.clone()),
                ],
                (LineageMode::Journal, false) => [
                    Some(scrolls.comparison.clone()),
                    Some(self.lineage_journal_scroll.clone()),
                ],
            };
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.0))
                .gap_2()
                .child(banners)
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h(px(0.0))
                        .flex()
                        .overflow_hidden()
                        .child(body)
                        .child(
                            gpui::canvas(
                                |_, _, _| (),
                                move |_, _, window, _| {
                                    // Read offsets after layout, including nested lists. The
                                    // indicator has no hitbox and never takes wheel input.
                                    for handle in handles.iter().flatten() {
                                        let bounds = handle.bounds();
                                        let height = bounds.size.height.as_f32();
                                        let overflow = handle.max_offset().y.as_f32();
                                        if overflow < 1.0 || height <= 0.0 {
                                            continue;
                                        }
                                        let thumb = (height * height / (height + overflow))
                                            .max(20.0)
                                            .min(height);
                                        let fraction = (-handle.offset().y.as_f32() / overflow)
                                            .clamp(0.0, 1.0);
                                        let left = bounds.right() - px(4.0);
                                        let top = bounds.top() + px((height - thumb) * fraction);
                                        let track = gpui::Bounds::new(
                                            point(left, bounds.top()),
                                            gpui::size(px(3.0), px(height)),
                                        );
                                        let marker = gpui::Bounds::new(
                                            point(left, top),
                                            gpui::size(px(3.0), px(thumb)),
                                        );
                                        window.paint_quad(fill(track, rgb(LINE)));
                                        window.paint_quad(
                                            fill(marker, rgb(MUTED)).corner_radii(px(1.5)),
                                        );
                                    }
                                },
                            )
                            .absolute()
                            .size_full(),
                        ),
                )
        };
        let card = div()
            .id("lineage-explorer-overlay")
            .debug_selector(|| "lineage-explorer-overlay".to_owned())
            // This dialog occludes the root hitbox and the modal swallows
            // mouse-up. Keep dragging live within the card, including when
            // the pointer leaves the track, and release before bubbling.
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.lineage_root_mouse_move(event, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_any_mouse_up(cx.listener(|this, event: &MouseUpEvent, _, cx| {
                if event.button == MouseButton::Left {
                    this.lineage_root_mouse_up(cx);
                }
            }))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.lineage_root_mouse_up(cx);
                }),
            )
            .accessibility_id("lineage-explorer-overlay")
            .role(gpui::Role::Dialog)
            .aria_label(tr(lang, "lineage.title"))
            .aria_description(tr(lang, "lineage.subtitle"))
            .w(relative(0.96))
            .max_w(scaled_rem(1500.0))
            .h(relative(0.94))
            .max_h(scaled_rem(960.0))
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .overflow_hidden()
            .occlude()
            .rounded_md()
            .border_2()
            .border_color(rgb(CYAN))
            .bg(rgb(PANEL))
            .child(header)
            .child(content);
        self.modal_backdrop(cx, card, |this, cx| this.lineage_close(cx))
    }

    fn lineage_header(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let state = &self.lineage;
        let tabs = LineageMode::ALL
            .into_iter()
            .filter(|_| !state.awaiting_recovery())
            .map(|mode| {
                let active = state.mode == mode;
                Self::compact_button(
                    format!("lineage-mode-{}", mode.id()),
                    format!(
                        "{} {}",
                        if active { "▸" } else { "·" },
                        tr(lang, mode.label_key())
                    ),
                    active,
                    CYAN,
                    cx,
                    move |this, window, cx| {
                        this.lineage_switch_mode(mode, cx);
                        if this.lineage.awaiting_recovery() {
                            window.focus(&this.focus_handle, cx);
                        }
                    },
                )
                .h(scaled_rem(31.0))
            })
            .collect::<Vec<_>>();
        let map_summary = state
            .map
            .as_ref()
            .map(|map| {
                family_summary(
                    lang,
                    map.family.known_cells,
                    map.family.branch_count,
                    map.family.extinct_branches,
                )
            })
            .or_else(|| {
                state.journal.as_ref().map(|journal| {
                    family_summary(
                        lang,
                        journal.family.known_cells,
                        journal.family.branch_count,
                        journal.family.extinct_branches,
                    )
                })
            });
        let snapshot_tick = state
            .active_snapshot
            .as_ref()
            .map(|snapshot| snapshot.tick)
            .or_else(|| state.map.as_ref().map(|map| map.snapshot.tick))
            .or_else(|| state.journal.as_ref().map(|journal| journal.snapshot.tick));
        let mut meta = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .min_w(px(0.0))
            .text_xs()
            .text_color(rgb(MUTED));
        let mut meta_aria: Vec<String> = Vec::new();
        if let Some(summary) = map_summary {
            let line = format!("{}: {}", tr(lang, "lineage.header.family"), summary);
            meta_aria.push(line.clone());
            meta = meta.child(div().text_color(rgb(TEAL)).child(line));
        }
        let cell_line = tr_fmt(
            lang,
            "lineage.passport.cell_title",
            &[&state
                .focus_cell_id
                .map(|id| id.to_string())
                .unwrap_or_else(|| "—".to_owned())],
        );
        meta_aria.push(cell_line.clone());
        meta = meta.child(div().text_color(rgb(TEXT)).child(cell_line));
        if let Some(tick) = snapshot_tick {
            let tick_line = tr_fmt(lang, "lineage.header.snapshot_tick", &[&tick.to_string()]);
            meta_aria.push(tick_line.clone());
            meta = meta.child(div().child(tick_line));
        }
        meta = meta.child(
            div()
                .px_1()
                .rounded_sm()
                .border_1()
                .border_color(rgb(TEAL))
                .text_color(rgb(TEAL))
                .child(format!(
                    "{} #{}",
                    side_label(lang, LineageGenomeSideV1::Left),
                    state
                        .anchor_a
                        .map(|id| id.to_string())
                        .unwrap_or_else(|| "—".to_owned())
                )),
        );
        meta = meta.child(
            div()
                .px_1()
                .rounded_sm()
                .border_1()
                .border_color(rgb(MAGENTA))
                .text_color(rgb(MAGENTA))
                .child(format!(
                    "{} #{}",
                    side_label(lang, LineageGenomeSideV1::Right),
                    state
                        .anchor_b
                        .map(|id| id.to_string())
                        .unwrap_or_else(|| "—".to_owned())
                )),
        );
        if !state.awaiting_recovery() {
            meta = meta.child(
                div()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lineage.readonly")),
            );
            meta_aria.push(tr(lang, "lineage.readonly"));
        }
        let meta = meta
            .id("lineage-header-meta")
            .debug_selector(|| "lineage-header-meta".to_owned())
            .role(gpui::Role::Group)
            .aria_label(meta_aria.join(" · "));
        div()
            .flex()
            .items_start()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .min_w(px(0.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(CYAN))
                                    .child(tr(lang, "lineage.title")),
                            )
                            .children(tabs),
                    )
                    .child(meta),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .flex_none()
                    .when(!state.awaiting_recovery(), |row| {
                        row.child(Self::compact_button(
                            "lineage-help-toggle",
                            if state.help_open {
                                tr(lang, "lineage.help.hide")
                            } else {
                                tr(lang, "lineage.help.show")
                            },
                            state.help_open,
                            CYAN,
                            cx,
                            |this, _window, cx| this.lineage_toggle_help(cx),
                        ))
                    })
                    .child(Self::compact_button(
                        "lineage-close",
                        tr(lang, "lineage.close"),
                        false,
                        AMBER,
                        cx,
                        |this, _window, cx| this.lineage_close(cx),
                    )),
            )
    }

    fn lineage_status_banners(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let state = &self.lineage;
        let mut banners = div().flex().flex_col().gap_1();
        if state.world_changed_notice && state.focus_cell_id.is_none() {
            banners = banners.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_2()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(AMBER))
                    .bg(rgb(PANEL_ALT))
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "lineage.notice.world_changed"))
                    .child(Self::compact_button(
                        "lineage-world-retry",
                        tr(lang, "lineage.retry"),
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.lineage_retry(cx),
                    )),
            );
            return banners;
        }
        if state.help_open && !state.awaiting_recovery() {
            let keys = tr(lang, "lineage.help.keys");
            let note = tr(lang, "lineage.legend.branch_note");
            banners = banners.child(
                div()
                    .id("lineage-help-panel")
                    .debug_selector(|| "lineage-help-panel".to_owned())
                    .role(gpui::Role::Group)
                    .aria_label(format!("{keys} · {note}"))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(LINE))
                    .bg(rgb(PANEL_ALT))
                    .text_size(px(10.0))
                    .text_color(rgb(MUTED))
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "lineage.help.title")),
                    )
                    .child(keys)
                    .child(note),
            );
        }
        if state.pause_and_open_requested {
            let text = tr(lang, "lineage.generation.waiting_pause");
            banners = banners.child(
                div()
                    .id("lineage-banner-waiting-pause")
                    .debug_selector(|| "lineage-banner-waiting-pause".to_owned())
                    .role(gpui::Role::Group)
                    .aria_label(text.clone())
                    .p_2()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(CYAN))
                    .bg(rgb(PANEL_ALT))
                    .text_xs()
                    .text_color(rgb(CYAN))
                    .child(text),
            );
            return banners;
        }
        if state.head_request_id.is_some() && state.head_attempts > 0 {
            let text = tr(lang, "lineage.generation.retrying");
            banners = banners.child(
                div()
                    .id("lineage-banner-retrying")
                    .debug_selector(|| "lineage-banner-retrying".to_owned())
                    .role(gpui::Role::Group)
                    .aria_label(text.clone())
                    .p_2()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(CYAN))
                    .bg(rgb(PANEL_ALT))
                    .text_xs()
                    .text_color(rgb(CYAN))
                    .child(text),
            );
        }
        if state.head_exhausted {
            let failed_message = tr(lang, "lineage.generation.failed");
            let mut exhausted_aria = vec![failed_message.clone()];
            let mut row = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_sm()
                .border_1()
                .border_color(rgb(AMBER))
                .bg(rgb(PANEL_ALT))
                .text_xs()
                .text_color(rgb(AMBER))
                .child(failed_message);
            let mut actions = div().flex().items_center().gap_2();
            actions = actions
                .child(Self::compact_button(
                    "lineage-pause-and-open",
                    tr(lang, "lineage.generation.pause_and_open"),
                    false,
                    CYAN,
                    cx,
                    |this, window, cx| {
                        // The button disappears immediately, so give keyboard
                        // control back to the persistent root before retrying.
                        window.focus(&this.focus_handle, cx);
                        this.lineage_pause_and_open(cx);
                    },
                ))
                .child(Self::compact_button(
                    "lineage-generation-details",
                    tr(lang, "lineage.generation.details"),
                    state.details_open,
                    MUTED,
                    cx,
                    |this, _window, cx| this.lineage_toggle_details(cx),
                ));
            row = row.child(actions);
            if state.details_open {
                let raw =
                    sanitize_display(state.head_error.as_deref().unwrap_or("core:StaleSnapshot"));
                exhausted_aria.push(raw.clone());
                row = row.child(div().text_size(px(10.0)).text_color(rgb(MUTED)).child(raw));
            }
            let row = row
                .id("lineage-banner-exhausted")
                .debug_selector(|| "lineage-banner-exhausted".to_owned())
                .role(gpui::Role::Group)
                .aria_label(exhausted_aria.join(" · "));
            banners = banners.child(row);
            return banners;
        }
        let incomplete_lines = state.completeness_lines(lang);
        if !incomplete_lines.is_empty() {
            banners = banners.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .p_2()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(AMBER))
                    .bg(rgb(PANEL_ALT))
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .when(!state.only_map_radius_limited(), |row| {
                        row.child(tr(lang, "lineage.notice.incomplete"))
                    })
                    .children(
                        incomplete_lines
                            .into_iter()
                            .map(|reason| div().child(reason)),
                    ),
            );
        }
        if state.map_error.is_some() && state.map.is_none() && !state.head_exhausted {
            let mut row = div()
                .flex()
                .items_center()
                .gap_2()
                .p_2()
                .rounded_sm()
                .border_1()
                .border_color(rgb(AMBER))
                .bg(rgb(PANEL_ALT))
                .text_xs()
                .text_color(rgb(AMBER))
                .child(tr(lang, "lineage.map.error_state"))
                .child(Self::compact_button(
                    "lineage-map-retry",
                    tr(lang, "lineage.retry"),
                    false,
                    CYAN,
                    cx,
                    |this, _window, cx| this.lineage_retry(cx),
                ))
                .child(Self::compact_button(
                    "lineage-generation-details",
                    tr(lang, "lineage.generation.details"),
                    state.details_open,
                    MUTED,
                    cx,
                    |this, _window, cx| this.lineage_toggle_details(cx),
                ));
            if state.details_open
                && let Some(error) = state.map_error.as_ref()
            {
                row = row.child(
                    div()
                        .text_size(px(10.0))
                        .text_color(rgb(MUTED))
                        .child(sanitize_display(error)),
                );
            }
            banners = banners.child(row);
        }
        banners
    }

    // ------------------------------------------------------------------
    // Map mode layout
    // ------------------------------------------------------------------

    fn lineage_map_mode(
        &self,
        lang: Language,
        compact: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let viewport_h = window.viewport_size().height.as_f32();
        // Reserve the real overlay chrome (header, padding, legend, controls)
        // before assigning the map its own visible area; the map never
        // collapses to zero and lower panels stay reachable by scrolling.
        let overlay_h = viewport_h * 0.94;
        let available = (overlay_h - 140.0).max(320.0);
        let map_height = if compact {
            (available * 0.72).clamp(300.0, 380.0)
        } else {
            (available * 0.55).clamp(320.0, 460.0)
        };
        let map_panel = self.lineage_map_panel(lang, compact, map_height, cx);
        let energy = self.lineage_energy_panel(lang, cx);
        let passport = self.lineage_passport_panel(lang, compact, cx);
        if compact {
            div()
                .id("lineage-map-compact-scroll")
                .track_scroll(&self.lineage_scrolls.stacked_map)
                .debug_selector(|| "lineage-map-compact-scroll".to_owned())
                .flex()
                .flex_col()
                .gap_2()
                .w_full()
                .min_h(px(0.0))
                .overflow_y_scroll()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .flex_none()
                        .w_full()
                        .min_w(px(0.0))
                        .child(map_panel)
                        .child(energy),
                )
                .child(passport)
                .into_any_element()
        } else {
            div()
                .id("lineage-map-wide")
                .flex()
                .gap_2()
                .w_full()
                .min_h(px(0.0))
                .child(
                    div()
                        .id("lineage-map-left-scroll")
                        .track_scroll(&self.lineage_scrolls.map)
                        .debug_selector(|| "lineage-map-left-scroll".to_owned())
                        .flex()
                        .flex_col()
                        .gap_2()
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(0.0))
                        .overflow_y_scroll()
                        .child(map_panel)
                        .child(energy),
                )
                .child(
                    div()
                        .id("lineage-passport-scroll")
                        .track_scroll(&self.lineage_scrolls.passport)
                        .debug_selector(|| "lineage-passport-scroll".to_owned())
                        .flex_none()
                        .w(px(336.0))
                        .min_h(px(0.0))
                        .overflow_y_scroll()
                        .child(passport),
                )
                .into_any_element()
        }
    }

    fn lineage_map_panel(
        &self,
        lang: Language,
        _compact: bool,
        map_height: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &self.lineage;
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_1()
            .flex_none()
            .child(self.lineage_map_legend(lang));
        if state.focus_cell_id.is_none() || state.world_changed_notice {
            return panel.child(
                div()
                    .h(px(map_height))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(if state.pause_and_open_requested {
                        tr(lang, "lineage.generation.waiting_pause")
                    } else {
                        tr(lang, "lineage.map.no_focus")
                    }),
            );
        }
        if state.map.is_none() {
            let message = match state.map_state {
                LineageLoadState::Error => tr(lang, "lineage.map.error_state"),
                LineageLoadState::Loading | LineageLoadState::Idle => {
                    tr(lang, "lineage.map.loading")
                }
                LineageLoadState::Stale => tr(lang, "lineage.map.stale"),
                LineageLoadState::Loaded | LineageLoadState::WorldChanged => {
                    tr(lang, "lineage.map.no_history")
                }
            };
            return panel.child(
                div()
                    .h(px(map_height))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(LINE))
                    .bg(rgb(VIEWPORT_BG))
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(message),
            );
        }
        let layout = state.layout();
        panel = panel.child(self.lineage_map_controls(lang, &layout, cx));
        if layout.nodes.is_empty() {
            return panel.child(
                div()
                    .h(px(map_height))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lineage.map.empty")),
            );
        }
        let zoom = state.zoom;
        let metrics = LineageMapMetrics::new(zoom, state.map_column_width);
        let pan_x = state.pan_x;
        let pan_y = state.pan_y;
        let (viewport_w, viewport_h) = *self.lineage_map_viewport.borrow();
        let visible_ids: BTreeSet<u64> = layout
            .visible_nodes(
                zoom,
                pan_x,
                pan_y,
                viewport_w.max(320.0),
                viewport_h.max(map_height - 8.0),
            )
            .into_iter()
            .map(|node| node.cell_id)
            .collect();

        // Edges canvas (positions captured from the current layout).
        let edges = layout.edges.clone();
        let edge_nodes: BTreeMap<u64, (Option<u64>, u32)> = layout
            .nodes
            .iter()
            .map(|node| (node.cell_id, (node.branch_id, node.branch_lane)))
            .collect();
        let bounds_rc = self.lineage_map_viewport.clone();
        let canvas_origin = Rc::new(std::cell::Cell::new((0.0, 0.0)));
        let measured_origin = Rc::clone(&canvas_origin);
        let wanted_viewport_h = (map_height - 8.0).max(120.0);
        let edge_canvas = gpui::canvas(
            move |bounds, _window, _cx| {
                measured_origin.set((bounds.origin.x.as_f32(), bounds.origin.y.as_f32()));
                let mut vp = bounds_rc.borrow_mut();
                *vp = (bounds.size.width.as_f32().max(1.0), wanted_viewport_h);
                bounds
            },
            move |bounds, _prepaint, window, _cx| {
                let origin_x = bounds.origin.x.as_f32();
                let origin_y = bounds.origin.y.as_f32();
                paint_lineage_edges(
                    window,
                    origin_x,
                    origin_y,
                    &edges,
                    &edge_nodes,
                    zoom,
                    pan_x,
                    pan_y,
                );
            },
        )
        .absolute()
        .inset_0()
        .size_full();

        let mut map_box = div()
            .id("lineage-map-canvas")
            .debug_selector(|| "lineage-map-canvas".to_owned())
            .relative()
            .w_full()
            .h(px(map_height))
            .flex_none()
            .overflow_hidden()
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(VIEWPORT_BG));

        // Background interaction layer (pan + wheel zoom).
        let background = div()
            .id("lineage-map-background")
            .absolute()
            .inset_0()
            .size_full()
            .cursor(CursorStyle::OpenHand);
        map_box = map_box
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                    this.lineage_map_mouse_down(event, cx);
                }),
            )
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                this.lineage_map_scroll(event, canvas_origin.get(), cx);
            }))
            .child(edge_canvas)
            .child(background);

        // Mutation markers are painted on the incoming birth edge, in their
        // own layer, so A/B portrait badges never cover them.
        for node_layout in &layout.nodes {
            if let Some((mx, my)) = node_layout.mutation_point {
                let sx = mx * zoom + pan_x;
                let sy = my * zoom + pan_y;
                map_box = map_box.child(
                    div()
                        .id(SharedString::from(format!(
                            "lineage-mutation-{}",
                            node_layout.cell_id
                        )))
                        .debug_selector({
                            let cell_id = node_layout.cell_id;
                            move || format!("lineage-mutation-{cell_id}")
                        })
                        .absolute()
                        .left(px(sx - 8.0))
                        .top(px(sy - 8.0))
                        .size(px(16.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(rgb(PANEL))
                        .text_size(px(12.0))
                        .text_color(rgb(MAGENTA))
                        .child("◆"),
                );
            }
        }

        // Node elements positioned in screen space.
        for node_layout in &layout.nodes {
            if !visible_ids.contains(&node_layout.cell_id) {
                continue;
            }
            let Some(node) = state.map_nodes.get(&node_layout.cell_id) else {
                continue;
            };
            let (sx, sy) = (node_layout.x * zoom + pan_x, node_layout.y * zoom + pan_y);
            let radius = metrics.radius;
            let label_width = metrics.label_width;
            let label_left = sx - label_width * 0.5;
            let branch_col =
                branch_color(node.branch_id.or(node_layout.branch_id), node.branch_lane);
            let visual = self.lineage_visual_for(
                Some(node.cell_id),
                node.genome.as_ref().or(node.birth_genome.as_ref()),
            );
            // A two-pixel gap separates the cyan focus outline from the branch ring.
            let portrait =
                lineage_portrait_widget(visual, radius * 2.0, branch_col, false, node.cell_id);
            let mut portrait_wrap = div()
                .relative()
                .flex_none()
                .size(px((radius + MAP_FOCUS_OUTSET) * 2.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(rgb(VIEWPORT_BG))
                .when(node_layout.is_focus, |el| {
                    el.border_2().border_color(rgb(CYAN))
                })
                .child(portrait);
            let cell_id = node.cell_id;
            let pinned_a = state.anchor_a == Some(cell_id);
            let pinned_b = state.anchor_b == Some(cell_id);
            for (pinned, side, color, left) in [
                (pinned_a, LineageGenomeSideV1::Left, TEAL, true),
                (pinned_b, LineageGenomeSideV1::Right, MAGENTA, false),
            ] {
                if pinned && metrics.label_rows > 0 {
                    portrait_wrap = portrait_wrap.child(
                        div()
                            .absolute()
                            .top(px(-1.0))
                            .when(left, |el| el.left(px(-23.0)))
                            .when(!left, |el| el.right(px(-23.0)))
                            .size(px(18.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_sm()
                            .bg(rgb(PANEL))
                            .border_1()
                            .border_color(rgb(color))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(color))
                            .child(side_label(lang, side)),
                    );
                }
            }

            // Do not request another page to undo a local collapse.
            let uncollapse = node_layout.collapsed && node_layout.hidden_descendants > 0;
            if (uncollapse || node_layout.has_more_children) && metrics.label_rows > 0 {
                let action = if uncollapse { "uncollapse" } else { "expand" };
                let color = if uncollapse { AMBER } else { CYAN };
                let offset = if pinned_b { -52.0 } else { -29.0 };
                portrait_wrap = portrait_wrap.child(
                    div()
                        .id(SharedString::from(format!("lineage-{action}-{cell_id}")))
                        .debug_selector(move || format!("lineage-{action}-{cell_id}"))
                        .role(gpui::Role::Button)
                        .aria_label(tr_fmt(
                            lang,
                            "lineage.node.expand_aria",
                            &[&cell_id.to_string()],
                        ))
                        .absolute()
                        .right(px(offset))
                        .top(px(0.0))
                        .size(px(24.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(color))
                        .bg(rgb(PANEL))
                        .text_size(px(14.0))
                        .text_color(rgb(color))
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(0x12283A)))
                        .child(if uncollapse { "▸" } else { "+" })
                        .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                            cx.stop_propagation();
                            if uncollapse {
                                this.lineage_collapse_cell(cell_id, cx);
                            } else {
                                this.lineage_expand_cell(cell_id, cx);
                            }
                        })),
                );
            }

            // The first row contains the id and events. The second row is
            // reserved for the change. Never wrap into the next generation's
            // neighbours; keep the full descriptions for accessibility.
            let caption = lineage_node_caption(lang, node);
            let mut events = Vec::new();
            if node_layout.dead {
                let death = match node_layout.death_tick {
                    Some(tick) => tr_fmt(lang, "lineage.node.death_tick", &[&tick.to_string()]),
                    None => "†".to_owned(),
                };
                events.push((death, AMBER));
            }
            if node_layout.branch_end {
                match (node_layout.branch_fate, node_layout.branch_fate_confirmed) {
                    (Some(LineageBranchFateV1::Extinct), true) => {
                        events.push((tr(lang, "lineage.node.branch_extinct"), AMBER));
                    }
                    (Some(LineageBranchFateV1::Unknown) | None, _) => {
                        events.push((tr(lang, "lineage.node.branch_unknown"), MUTED));
                    }
                    (_, false) => {
                        events.push((tr(lang, "lineage.node.branch_unconfirmed"), MUTED));
                    }
                    _ => {}
                }
            }
            if node_layout.transfer_target {
                let key = if node_layout.unknown_source {
                    "lineage.node.transfer_unknown_source"
                } else {
                    "lineage.node.transfer"
                };
                events.push((tr(lang, key), MAGENTA));
            }
            if node_layout.crossover_target {
                events.push((tr(lang, "lineage.node.crossover"), 0xA7_8B_FF));
            }
            if node_layout.hidden_descendants > 0 {
                events.push((format!("+{}", node_layout.hidden_descendants), AMBER));
            }
            let mut identity = div()
                .max_w(px(label_width))
                .h(px(MAP_LABEL_LINE))
                .line_height(px(MAP_LABEL_LINE))
                .flex()
                .items_center()
                .justify_center()
                .gap_1()
                .overflow_hidden()
                .bg(rgb(VIEWPORT_BG))
                .child(
                    div()
                        .max_w(px(label_width))
                        .flex_none()
                        .truncate()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(branch_col))
                        .child(format!("#{cell_id}")),
                );
            for (text, color) in &events {
                identity = identity.child(
                    div()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(11.0))
                        .text_color(rgb(*color))
                        .child(text.clone()),
                );
            }
            let mut label_box = div().flex().flex_col().items_center().child(identity);
            if !caption.is_empty() && metrics.label_rows > 1 {
                label_box = label_box.child(
                    div()
                        .max_w(px(label_width))
                        .h(px(MAP_LABEL_LINE))
                        .line_height(px(MAP_LABEL_LINE))
                        .truncate()
                        .bg(rgb(VIEWPORT_BG))
                        .text_size(px(11.0))
                        .text_color(rgb(if node_layout.dead { AMBER } else { MUTED }))
                        .child(caption.clone()),
                );
            }
            let mut aria = format!(
                "#{} · {} · {} · {}",
                node.cell_id,
                format_life_status(lang, node.status),
                format_origin(lang, node.origin),
                if caption.is_empty() {
                    format_branch_fate(
                        lang,
                        node_layout
                            .branch_fate
                            .unwrap_or(LineageBranchFateV1::Unknown),
                    )
                } else {
                    caption
                }
            );
            if node_layout.mutation {
                aria.push_str(&format!(" · {}", tr(lang, "lineage.legend.mutation")));
            }
            for (extra, _) in events {
                aria.push_str(" · ");
                aria.push_str(&extra);
            }
            let node_el = div()
                .id(SharedString::from(format!("lineage-node-{cell_id}")))
                .debug_selector(move || format!("lineage-node-{cell_id}"))
                .role(gpui::Role::Button)
                .aria_label(aria)
                .absolute()
                .left(px(label_left))
                .top(px(sy - radius - MAP_FOCUS_OUTSET))
                .w(px(label_width))
                .flex()
                .flex_col()
                .items_center()
                .cursor_pointer()
                .child(portrait_wrap)
                .when(metrics.label_rows > 0, |el| el.child(label_box))
                .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    this.lineage_select_node(cell_id, cx);
                }));
            map_box = map_box.child(node_el);
        }

        // The generation strip stays above the content during manual pan and zoom.
        let mut headers = div()
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h(px(MAP_HEADER_HEIGHT))
            .bg(rgb(VIEWPORT_BG));
        let header_width = (state.map_column_width * zoom - 4.0).min(96.0);
        for &depth in &layout.columns {
            let world_x = MAP_MARGIN_X + depth as f32 * state.map_column_width;
            let screen_x = world_x * zoom + pan_x;
            if screen_x < -header_width || screen_x > viewport_w.max(320.0) + header_width {
                continue;
            }
            let label = if depth == 0 {
                tr(lang, "lineage.column.root")
            } else {
                tr_fmt(lang, "lineage.column.generation", &[&depth.to_string()])
            };
            headers = headers.child(
                div()
                    .absolute()
                    .left(px(screen_x - header_width * 0.5))
                    .top_0()
                    .w(px(header_width))
                    .truncate()
                    .text_center()
                    .text_size(px(11.0))
                    .line_height(px(MAP_HEADER_HEIGHT))
                    .text_color(rgb(MUTED))
                    .child(label),
            );
        }
        map_box = map_box.child(headers);

        // Loading more indicator and map load-more overlay.
        let mut footer = div().flex().items_center().flex_wrap().gap_2();
        if state.map_loading_more {
            footer = footer.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lineage.map.loading_more")),
            );
        }
        if state.map_next_cursor().is_some() {
            footer = footer.child(Self::compact_button(
                "lineage-map-load-more",
                tr(lang, "lineage.load_more"),
                false,
                CYAN,
                cx,
                |this, _window, cx| this.lineage_load_more_map(cx),
            ));
        }
        if state.map_error.is_some() && state.map.is_some() {
            footer = footer.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "lineage.error.load_generic")),
            );
        }
        let mut out = panel.child(map_box);
        if state.map_next_cursor().is_some() || state.map_loading_more || state.map_error.is_some()
        {
            out = out.child(footer);
        }
        out
    }

    fn lineage_map_legend(&self, lang: Language) -> Div {
        let state = &self.lineage;
        let item = |glyph: &'static str, color: u32, label: String| {
            let aria = format!("{glyph} {label}");
            div()
                .id(SharedString::from(format!("lineage-legend-{aria}")))
                .role(gpui::Role::Group)
                .aria_label(aria)
                .flex()
                .items_center()
                .gap_1()
                .text_xs()
                .text_color(rgb(color))
                .child(glyph.to_owned())
                .child(label)
        };
        let mut legend = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .child(item("◆", MAGENTA, tr(lang, "lineage.legend.mutation")))
            .child(item("┄▶", MAGENTA, tr(lang, "lineage.legend.transfer")))
            .child(item("◇", 0xA7_8B_FF, tr(lang, "lineage.legend.crossover")))
            .child(item("†", AMBER, tr(lang, "lineage.legend.cell_death")))
            .child(item("✕", AMBER, tr(lang, "lineage.legend.branch_extinct")))
            .child(item("?", MUTED, tr(lang, "lineage.legend.fate_unknown")));
        if let Some(map) = state.map.as_ref() {
            for branch in map.branches.iter().take(10) {
                let color = branch_color(Some(branch.branch_id), branch.lane);
                let fate = match (branch.fate, branch.fate_confirmed) {
                    (LineageBranchFateV1::Alive, true) => "●",
                    (LineageBranchFateV1::Extinct, true) => "✕",
                    _ => "?",
                };
                legend =
                    legend.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_xs()
                            .text_color(rgb(color))
                            .child(format!(
                                "{fate} {}",
                                tr_fmt(
                                    lang,
                                    "lineage.legend.branch",
                                    &[&branch.branch_id.to_string()]
                                )
                            ))
                            .child(div().text_color(rgb(MUTED)).text_size(px(10.0)).child(
                                format!(
                                    "{}{}",
                                    format_branch_fate(lang, branch.fate),
                                    if branch.fate_confirmed {
                                        String::new()
                                    } else {
                                        tr(lang, "lineage.suffix.unconfirmed")
                                    }
                                ),
                            )),
                    );
            }
        }
        legend
    }

    fn lineage_map_controls(
        &self,
        lang: Language,
        layout: &LineageLayout,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &self.lineage;
        let focus = state.focus_cell_id;
        let collapsed = focus.is_some_and(|id| state.collapsed.contains(&id));
        let mut controls = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_1()
            .child(Self::compact_button(
                "lineage-zoom-out",
                "−",
                false,
                CYAN,
                cx,
                |this, _window, cx| this.lineage_zoom_by(1.0 / 1.22, cx),
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(format!("{:.0}%", state.zoom * 100.0)),
            )
            .child(Self::compact_button(
                "lineage-zoom-in",
                "+",
                false,
                CYAN,
                cx,
                |this, _window, cx| this.lineage_zoom_by(1.22, cx),
            ))
            .child(Self::compact_button(
                "lineage-fit-focus",
                tr(lang, "lineage.map.fit_focus"),
                false,
                CYAN,
                cx,
                |this, _window, cx| {
                    let (vw, vh) = *this.lineage_map_viewport.borrow();
                    this.lineage.center_on_focus(vw, vh);
                    cx.notify();
                },
            ))
            .child(Self::compact_button(
                "lineage-fit-all",
                tr(lang, "lineage.map.fit_all"),
                false,
                CYAN,
                cx,
                |this, _window, cx| this.lineage_reset_map_view(cx),
            ));
        let visible = layout.visible_count(state, *self.lineage_map_viewport.borrow());
        let total = state.map.as_ref().map_or(0, |map| map.family.known_cells);
        if total >= visible as u64 && total > 0 {
            let progress = tr_fmt(
                lang,
                "lineage.map.visible",
                &[&visible.to_string(), &total.to_string()],
            );
            controls = controls.child(
                div()
                    .id("lineage-map-visible")
                    .debug_selector(|| "lineage-map-visible".to_owned())
                    .aria_label(progress.clone())
                    .px_1()
                    .text_xs()
                    .text_color(rgb(if visible as u64 == total {
                        MUTED
                    } else {
                        AMBER
                    }))
                    .child(progress),
            );
        }
        let expansion = layout
            .next_expansion()
            .filter(|node| node.collapsed || (layout.nodes.len() as u64) < total);
        if let Some(node) = expansion {
            let cell_id = node.cell_id;
            let local = node.collapsed;
            controls = controls.child(Self::compact_button(
                "lineage-expand-branch",
                tr_fmt(lang, "lineage.map.expand_branch", &[&cell_id.to_string()]),
                false,
                CYAN,
                cx,
                move |this, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    if local {
                        this.lineage_collapse_cell(cell_id, cx);
                        this.lineage_reset_map_view(cx);
                    } else {
                        this.lineage_expand_cell(cell_id, cx);
                    }
                },
            ));
        }
        if let Some(cell_id) = focus {
            controls = controls
                .child(Self::compact_button(
                    "lineage-pin-a",
                    tr_fmt(lang, "lineage.map.pin_a", &[&cell_id.to_string()]),
                    state.anchor_a == Some(cell_id),
                    TEAL,
                    cx,
                    move |this, _window, cx| this.lineage_pin_cell('a', cell_id, cx),
                ))
                .child(Self::compact_button(
                    "lineage-pin-b",
                    tr_fmt(lang, "lineage.map.pin_b", &[&cell_id.to_string()]),
                    state.anchor_b == Some(cell_id),
                    MAGENTA,
                    cx,
                    move |this, _window, cx| this.lineage_pin_cell('b', cell_id, cx),
                ));
            let already_offered = expansion.is_some_and(|node| node.cell_id == cell_id);
            if !already_offered && !collapsed && state.node_layout_incomplete(cell_id) {
                controls = controls.child(Self::compact_button(
                    "lineage-expand-focus",
                    tr(lang, "lineage.map.expand"),
                    false,
                    CYAN,
                    cx,
                    move |this, _window, cx| this.lineage_expand_cell(cell_id, cx),
                ));
            }
            if !already_offered && (collapsed || !state.focus_children_cells().is_empty()) {
                controls = controls.child(Self::compact_button(
                    "lineage-collapse-focus",
                    if collapsed {
                        tr(lang, "lineage.map.uncollapse")
                    } else {
                        tr(lang, "lineage.map.collapse")
                    },
                    collapsed,
                    AMBER,
                    cx,
                    move |this, _window, cx| this.lineage_collapse_cell(cell_id, cx),
                ));
            }
            if let Some(parent) = state.focus_parent_cell() {
                controls = controls.child(Self::compact_button(
                    "lineage-goto-parent",
                    tr_fmt(lang, "lineage.map.goto_parent", &[&parent.to_string()]),
                    false,
                    CYAN,
                    cx,
                    move |this, _window, cx| this.lineage_select_node(parent, cx),
                ));
            }
            for child in state.focus_children_cells().into_iter().take(4) {
                controls = controls.child(Self::compact_button(
                    format!("lineage-goto-child-{child}"),
                    tr_fmt(lang, "lineage.map.goto_child", &[&child.to_string()]),
                    false,
                    TEAL,
                    cx,
                    move |this, _window, cx| this.lineage_select_node(child, cx),
                ));
            }
            for donor in state.focus_donor_cells().into_iter().take(3) {
                controls = controls.child(Self::compact_button(
                    format!("lineage-goto-donor-{donor}"),
                    tr_fmt(lang, "lineage.map.goto_donor", &[&donor.to_string()]),
                    false,
                    MAGENTA,
                    cx,
                    move |this, _window, cx| this.lineage_select_node(donor, cx),
                ));
            }
        }
        controls
    }

    // ------------------------------------------------------------------
    // Passport (right panel in map mode)
    // ------------------------------------------------------------------

    fn lineage_passport_panel(
        &self,
        lang: Language,
        _compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = &self.lineage;
        let panel = div()
            .id("lineage-passport-panel")
            .debug_selector(|| "lineage-passport-panel".to_owned())
            .accessibility_id("lineage-passport-panel")
            .role(gpui::Role::Group)
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL_ALT));
        let Some(map) = state.map.as_ref() else {
            return panel
                .child(div().text_xs().text_color(rgb(MUTED)).child(
                    if state.map_state == LineageLoadState::Loading {
                        tr(lang, "lineage.passport.loading")
                    } else {
                        tr(lang, "lineage.passport.no_data")
                    },
                ))
                .into_any_element();
        };
        let passport = &map.passport;
        let node = state.map_nodes.get(&passport.cell_id);
        let visual = self.lineage_visual_for(
            Some(passport.cell_id),
            passport.genome.as_ref().or(passport.birth_genome.as_ref()),
        );
        let branch_color_hex = node
            .map(|node| branch_color(node.branch_id, node.branch_lane))
            .unwrap_or(CYAN);
        let status_color = match passport.status {
            LineageLifeStatusV1::Alive => TEAL,
            LineageLifeStatusV1::Dead => AMBER,
            LineageLifeStatusV1::Unknown => MUTED,
        };

        let status_text = match passport.status {
            LineageLifeStatusV1::Alive => {
                format!("● {}", format_life_status(lang, passport.status))
            }
            LineageLifeStatusV1::Dead => match passport.death_tick {
                Some(tick) => tr_fmt(
                    lang,
                    "lineage.passport.status_dead_tick",
                    &[&tick.to_string()],
                ),
                None => tr(lang, "lineage.passport.status_dead"),
            },
            LineageLifeStatusV1::Unknown => {
                format!("? {}", format_life_status(lang, passport.status))
            }
        };
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .child(lineage_portrait_widget(
                visual,
                76.0,
                branch_color_hex,
                false,
                passport.cell_id,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .min_w(px(0.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(status_color))
                            .child(status_text.clone()),
                    )
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(TEXT))
                            .child(tr_fmt(
                                lang,
                                "lineage.passport.cell_title",
                                &[&passport.cell_id.to_string()],
                            )),
                    )
                    .when_some(passport.birth_depth, |el, depth| {
                        el.child(div().text_xs().text_color(rgb(MUTED)).child(
                            match passport.birth_tick {
                                Some(tick) => tr_fmt(
                                    lang,
                                    "lineage.passport.depth_tick",
                                    &[&depth.to_string(), &tick.to_string()],
                                ),
                                None => {
                                    tr_fmt(lang, "lineage.passport.depth", &[&depth.to_string()])
                                }
                            },
                        ))
                    })
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(format_origin(lang, passport.origin)),
                    ),
            );
        let mut body = panel.child(header);

        let dead = passport.status == LineageLifeStatusV1::Dead;
        let age_text = match (passport.age_ticks, passport.age_lower_bound) {
            (Some(age), true) => tr_fmt(
                lang,
                "lineage.passport.age_lower_bound",
                &[&age.to_string()],
            ),
            (Some(age), false) => tr_fmt(lang, "lineage.passport.age_ticks", &[&age.to_string()]),
            (None, _) => tr(lang, "lineage.unknown"),
        };
        let biomass = passport.biomass_q16_16.map_or_else(
            || tr(lang, "lineage.unknown"),
            |raw| lineage_biomass_unit(lang, &format_biomass_q_lang(lang, raw)),
        );
        let energy_label = tr(
            lang,
            if dead && passport.energy_q16_16.is_some() {
                "lineage.passport.last_energy"
            } else {
                "lineage.passport.energy"
            },
        );
        let energy = match (passport.energy_q16_16, passport.measured_at_tick) {
            (Some(raw), Some(tick)) => {
                let unit = lineage_energy_unit(lang, &format_energy_u_lang(lang, raw));
                tr_fmt(
                    lang,
                    "lineage.passport.energy_with_tick",
                    &[&unit, &tick.to_string()],
                )
            }
            (Some(raw), None) => lineage_energy_unit(lang, &format_energy_u_lang(lang, raw)),
            (None, _) => tr(lang, "lineage.unknown"),
        };
        let death_line = dead.then(|| {
            passport.death_cause.map_or_else(
                || tr(lang, "lineage.death.unknown"),
                |cause| format_death_cause(lang, cause),
            )
        });
        let mut stat_grid = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(lineage_kv_row(
                tr(
                    lang,
                    if dead {
                        "lineage.passport.lifetime"
                    } else {
                        "lineage.passport.age"
                    },
                ),
                age_text,
            ))
            .child(lineage_kv_row(
                tr(lang, "lineage.passport.biomass"),
                biomass,
            ))
            .child(lineage_kv_row(energy_label.clone(), energy.clone()))
            .child(lineage_kv_row(
                tr(lang, "lineage.passport.children"),
                paired_count_value(lang, &passport.direct_children, &passport.living_children),
            ))
            .child(lineage_kv_row(
                tr(lang, "lineage.passport.all_descendants"),
                paired_count_value(
                    lang,
                    &passport.direct_descendants,
                    &passport.living_descendants,
                ),
            ))
            .child(lineage_kv_row(
                tr(lang, "lineage.passport.branch_fate"),
                format!(
                    "{}{}",
                    format_branch_fate(lang, passport.branch_fate),
                    if passport.branch_fate_confirmed {
                        String::new()
                    } else {
                        tr(lang, "lineage.suffix.unconfirmed")
                    }
                ),
            ));
        if let Some(death) = death_line.clone() {
            stat_grid = stat_grid.child(lineage_kv_row(
                tr(lang, "lineage.passport.death_cause"),
                death,
            ));
        }
        if passport.energy_q16_16.is_none()
            && let Some(tick) = passport.measured_at_tick
        {
            stat_grid = stat_grid.child(lineage_kv_row(
                tr(lang, "lineage.passport.measured_at"),
                tr_fmt(lang, "lineage.ticks_value", &[&tick.to_string()]),
            ));
        }
        if let Some(observed_from) = passport.observed_from
            && passport
                .birth_tick
                .is_some_and(|birth| observed_from > birth)
        {
            stat_grid = stat_grid.child(lineage_kv_row(
                tr(lang, "lineage.passport.observed_from"),
                tr_fmt(lang, "lineage.ticks_value", &[&observed_from.to_string()]),
            ));
        }
        if !passport.gaps.is_empty() {
            let gaps: Vec<String> = passport
                .gaps
                .iter()
                .map(|reason| reason_label(lang, *reason))
                .collect();
            stat_grid = stat_grid.child(lineage_kv_row(
                tr(lang, "lineage.passport.gaps"),
                gaps.join(" · "),
            ));
        }
        body = body.child(stat_grid);

        // Collapsible biography details from CareerCounters.
        let details_key = format!("lineage-career-details-{}", passport.cell_id);
        let expanded = self
            .lineage_career_expanded
            .get(&passport.cell_id)
            .copied()
            .unwrap_or(false);
        let counters = &passport.counters;
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(Self::compact_button(
                    details_key,
                    format!(
                        "{} {}",
                        if expanded { "▾" } else { "▸" },
                        tr(lang, "lineage.passport.career_details")
                    ),
                    expanded,
                    CYAN,
                    cx,
                    move |this, _window, cx| {
                        let cell_id = this.lineage.focus_cell_id;
                        if let Some(cell_id) = cell_id {
                            let entry =
                                this.lineage_career_expanded.entry(cell_id).or_insert(false);
                            *entry = !*entry;
                        }
                        cx.notify();
                    },
                ))
                .when(expanded, |el| {
                    el.child(lineage_kv_row(
                        tr(lang, "lineage.career.spent"),
                        lineage_energy_unit(
                            lang,
                            &format_energy_u_lang(
                                lang,
                                counters.spent_raw().min(i32::MAX as u64) as i32,
                            ),
                        ),
                    ))
                    .child(lineage_kv_row(
                        tr(lang, "lineage.career.absorbed"),
                        lineage_energy_unit(
                            lang,
                            &format_energy_u_lang(
                                lang,
                                counters.absorbed_raw.min(i32::MAX as u64) as i32,
                            ),
                        ),
                    ))
                    .child(lineage_kv_row(
                        tr(lang, "lineage.career.absorb"),
                        tr_fmt(
                            lang,
                            "lineage.career.attempts_done",
                            &[
                                &counters.absorb_attempts.to_string(),
                                &counters.absorptions.to_string(),
                            ],
                        ),
                    ))
                    .child(lineage_kv_row(
                        tr(lang, "lineage.career.attack"),
                        tr_fmt(
                            lang,
                            "lineage.career.attempts_done",
                            &[
                                &counters.attack_attempts.to_string(),
                                &counters.attacks.to_string(),
                            ],
                        ),
                    ))
                    .child(lineage_kv_row(
                        tr(lang, "lineage.career.repair"),
                        tr_fmt(
                            lang,
                            "lineage.career.attempts_done",
                            &[
                                &counters.repair_attempts.to_string(),
                                &counters.repairs.to_string(),
                            ],
                        ),
                    ))
                    .child(lineage_kv_row(
                        tr(lang, "lineage.career.transfer"),
                        tr_fmt(
                            lang,
                            "lineage.career.attempts_done",
                            &[
                                &counters.transfer_attempts.to_string(),
                                &counters.transfers.to_string(),
                            ],
                        ),
                    ))
                    .child(lineage_kv_row(
                        tr(lang, "lineage.career.received"),
                        lineage_energy_unit(
                            lang,
                            &format_energy_u_lang(
                                lang,
                                counters.received_raw.min(i32::MAX as u64) as i32,
                            ),
                        ),
                    ))
                    .child(lineage_kv_row(
                        tr(lang, "lineage.career.transferred"),
                        lineage_energy_unit(
                            lang,
                            &format_energy_u_lang(
                                lang,
                                counters.transferred_raw.min(i32::MAX as u64) as i32,
                            ),
                        ),
                    ))
                    .child(lineage_kv_row(
                        tr(lang, "lineage.career.damage_taken"),
                        lineage_energy_unit(
                            lang,
                            &format_energy_u_lang(
                                lang,
                                counters.damage_taken_raw.min(i32::MAX as u64) as i32,
                            ),
                        ),
                    ))
                    .child(lineage_kv_row(
                        tr(lang, "lineage.career.signals"),
                        counters.signals.to_string(),
                    ))
                    .child(lineage_kv_row(
                        tr(lang, "lineage.career.mutations"),
                        counters.mutations.to_string(),
                    ))
                    .child(lineage_kv_row(
                        tr(lang, "lineage.career.hgt"),
                        tr_fmt(
                            lang,
                            "lineage.career.attempts_done",
                            &[
                                &counters.hgt_exchanges.to_string(),
                                &counters.hgt_integrations.to_string(),
                            ],
                        ),
                    ))
                    .child(lineage_kv_row(
                        tr(lang, "lineage.career.healed"),
                        lineage_energy_unit(
                            lang,
                            &format_energy_u_lang(
                                lang,
                                counters.healed_raw.min(i32::MAX as u64) as i32,
                            ),
                        ),
                    ))
                }),
        );

        // Genome comparison section (default parent at division).
        body = body.child(self.lineage_passport_genome_section(lang, passport, cx));
        let children_aria = paired_count_summary(
            lang,
            &passport.direct_children,
            &passport.living_children,
            true,
        );
        let descendants_aria = paired_count_summary(
            lang,
            &passport.direct_descendants,
            &passport.living_descendants,
            false,
        );
        let fate_aria = format!(
            "{}: {}{}",
            tr(lang, "lineage.passport.branch_fate"),
            format_branch_fate(lang, passport.branch_fate),
            if passport.branch_fate_confirmed {
                String::new()
            } else {
                tr(lang, "lineage.suffix.unconfirmed")
            }
        );
        let mut passport_aria = vec![
            tr_fmt(
                lang,
                "lineage.passport.cell_title",
                &[&passport.cell_id.to_string()],
            ),
            status_text,
            format!("{energy_label}: {energy}"),
            children_aria,
            descendants_aria,
            fate_aria,
        ];
        if let Some(death) = death_line.as_ref() {
            passport_aria.push(format!(
                "{}: {}",
                tr(lang, "lineage.passport.death_cause"),
                death
            ));
        }
        body = body.aria_label(passport_aria.join(" · "));
        body.into_any_element()
    }

    fn lineage_passport_genome_section(
        &self,
        lang: Language,
        passport: &LineagePassportV1,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &self.lineage;
        let founder_original = (passport.origin == LineageOriginKindV1::Founder
            && passport.parent_genome_at_division.is_none())
            || state.passport_target == PassportCompareTarget::FounderGenome;
        let blocked_founder = founder_original
            && (state.passport_compare_blocker == Some(LineageCompareBlocker::FounderBaseGenome)
                || state.passport_target == PassportCompareTarget::FounderGenome);
        let summary_text = if let Some(view) = state.passport_compare.as_ref() {
            comparison_summary_line(lang, view)
        } else if blocked_founder {
            passport
                .birth_genome
                .as_ref()
                .or(passport.genome.as_ref())
                .map(short_genome)
                .unwrap_or_else(|| tr(lang, "lineage.unknown"))
        } else if let Some(blocker) = state.passport_compare_blocker.as_ref() {
            compare_blocker_label(lang, blocker)
        } else if state.passport_compare_state == LineageLoadState::Loading
            || state.passport_compare_request_needed
            || state.pending_passport_compare.is_some()
        {
            tr(lang, "lineage.genome.loading")
        } else {
            tr(lang, "lineage.unknown")
        };
        let mut section = div()
            .flex()
            .flex_col()
            .gap_1()
            .pt_1()
            .border_t_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_x_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child(tr(
                                lang,
                                if blocked_founder {
                                    "lineage.genome.original_title"
                                } else {
                                    "lineage.genome.title"
                                },
                            )),
                    )
                    .child(
                        div()
                            .id("lineage-passport-summary")
                            .debug_selector(|| "lineage-passport-summary".to_owned())
                            .role(gpui::Role::Group)
                            .aria_label(summary_text.clone())
                            .text_xs()
                            .text_color(rgb(if blocked_founder { TEAL } else { MUTED }))
                            .child(summary_text),
                    ),
            );
        if blocked_founder {
            let hint = tr(lang, "lineage.genome.original_hint");
            section = section.child(
                div()
                    .id("lineage-founder-original")
                    .debug_selector(|| "lineage-founder-original".to_owned())
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .role(gpui::Role::Group)
                    .aria_label(format!(
                        "{} · {}",
                        tr(lang, "lineage.genome.original_title"),
                        hint
                    ))
                    .child(hint),
            );
        }
        let options = state.passport_compare_options();
        if !options.is_empty() {
            let option_label = |target| match target {
                PassportCompareTarget::ParentAtDivision => tr_fmt(
                    lang,
                    "lineage.genome.parent_option",
                    &[&passport
                        .parent_cell_id
                        .map(|id| id.to_string())
                        .unwrap_or_else(|| "?".to_owned())],
                ),
                PassportCompareTarget::FounderGenome => tr(lang, "lineage.genome.original_title"),
                PassportCompareTarget::OtherCell(id) => {
                    tr_fmt(lang, "lineage.genome.other_option", &[&id.to_string()])
                }
            };
            let open = state.passport_picker_open;
            let current = if blocked_founder {
                tr(lang, "lineage.genome.compare_action")
            } else {
                option_label(state.passport_target)
            };
            section = section.child(Self::compact_button_with_hint(
                "lineage-compare-picker",
                format!("{} {current}", if open { "▾" } else { "▸" }),
                tr(lang, "lineage.genome.compare_with"),
                open,
                CYAN,
                cx,
                |this, _window, cx| {
                    this.lineage.passport_picker_open = !this.lineage.passport_picker_open;
                    cx.notify();
                },
            ));
            if open {
                let mut selector = div()
                    .id("lineage-compare-options")
                    .debug_selector(|| "lineage-compare-options".to_owned())
                    .role(gpui::Role::Group)
                    .aria_label(tr(lang, "lineage.genome.compare_with"))
                    .flex()
                    .flex_wrap()
                    .gap_1();
                let original = (founder_original && !blocked_founder)
                    .then_some(PassportCompareTarget::FounderGenome);
                for target in original
                    .into_iter()
                    .chain(options.into_iter().map(|o| o.target))
                {
                    selector = selector.child(Self::compact_button(
                        match target {
                            PassportCompareTarget::ParentAtDivision => {
                                "lineage-compare-parent".to_owned()
                            }
                            PassportCompareTarget::FounderGenome => {
                                "lineage-compare-founder".to_owned()
                            }
                            PassportCompareTarget::OtherCell(id) => {
                                format!("lineage-compare-cell-{id}")
                            }
                        },
                        option_label(target),
                        state.passport_target == target,
                        CYAN,
                        cx,
                        move |this, window, cx| {
                            this.lineage_set_passport_target(target, cx);
                            let root = this.focus_handle.clone();
                            window.focus(&root, cx);
                        },
                    ));
                }
                section = section.child(selector);
            }
        }
        if state.passport_compare_error.is_some() {
            section = section.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "lineage.compare.error_generic"))
                    .child(Self::compact_button(
                        "lineage-passport-compare-retry",
                        tr(lang, "lineage.retry"),
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.lineage_retry(cx),
                    )),
            );
        }
        if let Some(view) = state
            .passport_compare
            .as_ref()
            .filter(|view| view.available)
        {
            let alignment_assumed = view.alignment == LineageAlignmentBasisV1::AssumedByPosition;
            section = section.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .when(alignment_assumed, |el| {
                        el.child(
                            div()
                                .text_color(rgb(AMBER))
                                .child(tr(lang, "lineage.compare.alignment_assumed_badge")),
                        )
                    })
                    .when(view.provenance.confirmed, |el| {
                        el.child(
                            div()
                                .text_color(rgb(TEAL))
                                .child(tr(lang, "lineage.compare.confirmed_event_badge")),
                        )
                    }),
            );
            // Gene chips (selectable).
            let mut chips = div().flex().flex_wrap().gap_1();
            for gene in &view.genes {
                let index = gene.index;
                let name = gene
                    .name_left
                    .as_deref()
                    .or(gene.name_right.as_deref())
                    .unwrap_or("?");
                let active = state.selected_gene == Some(index);
                let prefix = match gene.kind {
                    LineageGeneDiffKindV1::Identical => "·",
                    LineageGeneDiffKindV1::Added => "+",
                    LineageGeneDiffKindV1::Removed => "−",
                    LineageGeneDiffKindV1::Modified => "◆",
                };
                chips = chips.child(Self::compact_button(
                    format!("lineage-gene-chip-{index}"),
                    format!("{prefix} {name}"),
                    active,
                    if active { MAGENTA } else { CYAN },
                    cx,
                    move |this, _window, cx| this.lineage_select_gene(index, cx),
                ));
            }
            section = section.child(chips);
            if let Some(card) = self.lineage_mutation_card(lang, view, CompareSource::Passport, cx)
            {
                section = section.child(card);
            }
            if view.next_cursor.is_some() {
                section = section.child(Self::compact_button(
                    "lineage-passport-compare-more",
                    tr(lang, "lineage.load_more"),
                    false,
                    CYAN,
                    cx,
                    |this, _window, cx| this.lineage_load_more_compare(CompareSource::Passport, cx),
                ));
            }
            let passport_parent = passport.parent_cell_id;
            let passport_cell = passport.cell_id;
            let compare_left = match state.passport_target {
                PassportCompareTarget::ParentAtDivision => passport_parent,
                PassportCompareTarget::OtherCell(id) => Some(id),
                PassportCompareTarget::FounderGenome => None,
            };
            if let Some(compare_left) = compare_left {
                section = section.child(Self::compact_button(
                    "lineage-open-journal-compare",
                    tr(lang, "lineage.genome.open_full_compare"),
                    false,
                    CYAN,
                    cx,
                    move |this, _window, cx| {
                        this.lineage.anchor_a = Some(compare_left);
                        this.lineage.anchor_b = Some(passport_cell);
                        this.lineage.invalidate_journal_anchors_for_ui();
                        this.lineage_switch_mode(LineageMode::Journal, cx);
                    },
                ));
            }
        }
        section
    }

    pub(super) fn lineage_gene_change_box(
        &self,
        lang: Language,
        gene: &LineageGeneComparisonV1,
    ) -> Div {
        let mut boxed = div()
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
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(CYAN))
                    .child(format!(
                        "{} · {}",
                        gene.name_right
                            .as_deref()
                            .or(gene.name_left.as_deref())
                            .unwrap_or("?"),
                        format_gene_diff_kind(lang, gene.kind)
                    )),
            );
        if let (Some(left), Some(right)) = (&gene.promoter_left, &gene.promoter_right) {
            for condition in &left.conditions {
                boxed = boxed.child(lineage_condition_diff_row(lang, "-", condition, MAGENTA));
            }
            for condition in &right.conditions {
                boxed = boxed.child(lineage_condition_diff_row(lang, "+", condition, TEAL));
            }
            boxed = boxed.child(
                div()
                    .text_size(px(10.0))
                    .text_color(rgb(MUTED))
                    .child(format!(
                        "{}: {} · {}: {}",
                        tr(lang, "lineage.side.a"),
                        format_promoter_logic(lang, left.logic),
                        tr(lang, "lineage.side.b"),
                        format_promoter_logic(lang, right.logic)
                    )),
            );
        } else {
            if let (Some(left), Some(right)) = (&gene.promoter_left, &gene.promoter_right) {
                boxed = boxed.child(lineage_kv_row(
                    tr(lang, "lineage.promoter.logic"),
                    format!(
                        "{} / {}",
                        format_promoter_logic(lang, left.logic),
                        format_promoter_logic(lang, right.logic)
                    ),
                ));
            }
            if gene.name_changed {
                boxed = boxed.child(lineage_kv_row(
                    tr(lang, "lineage.gene.name"),
                    format!(
                        "{} → {}",
                        gene.name_left.as_deref().unwrap_or("—"),
                        gene.name_right.as_deref().unwrap_or("—")
                    ),
                ));
            }
            if gene.priority_changed {
                boxed = boxed.child(lineage_kv_row(
                    tr(lang, "lineage.gene.priority"),
                    format!(
                        "{} → {}",
                        gene.priority_left
                            .map_or_else(|| "—".to_owned(), |v| v.to_string()),
                        gene.priority_right
                            .map_or_else(|| "—".to_owned(), |v| v.to_string())
                    ),
                ));
            }
            if gene.expression_cost_changed {
                let format_cost = |cost: Option<i32>| {
                    cost.map(|raw| format_energy_u_lang(lang, raw))
                        .unwrap_or_else(|| "—".to_owned())
                };
                boxed = boxed.child(lineage_kv_row(
                    tr(lang, "lineage.gene.cost"),
                    format!(
                        "{} → {}",
                        format_cost(gene.expression_cost_left),
                        format_cost(gene.expression_cost_right)
                    ),
                ));
            }
            if gene.instruction_diff_count > 0 {
                boxed = boxed.child(lineage_kv_row(
                    tr(lang, "lineage.gene.instruction_diffs"),
                    gene.instruction_diff_count.to_string(),
                ));
            }
            if gene.kind == LineageGeneDiffKindV1::Identical
                && !gene.promoter_changed
                && !gene.name_changed
                && !gene.priority_changed
                && !gene.expression_cost_changed
            {
                boxed = boxed.child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEAL))
                        .child(tr(lang, "lineage.gene.identical_note")),
                );
            }
        }
        boxed
    }

    /// Mutation essence card (VIT-260/261): headline, one-command replacement
    /// with adjacent old/new lines, plain explanation, and collapsible VGEN
    /// technical details/context. Used by both passport and journal.
    pub(super) fn lineage_mutation_card(
        &self,
        lang: Language,
        view: &vitagene_protocol::sim_v2_queries::LineageGenomeComparisonViewV1,
        source: CompareSource,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = &self.lineage;
        let gene = state.selected_gene_row_for(source)?.clone();
        let rows = gene_instruction_diffs(view, gene.index);
        let gene_name = gene
            .name_right
            .as_deref()
            .or(gene.name_left.as_deref())
            .unwrap_or("?");
        let mut card = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(CYAN))
            .bg(rgb(PANEL));
        let mut aria_parts: Vec<String> = Vec::new();
        let event = state.mutation_headline(lang, source);
        if let Some(mut headline) = state.comparison_headline(lang, source) {
            if event.is_none() {
                headline.push_str(" · ");
                headline.push_str(&sanitize_display(gene_name));
            }
            aria_parts.push(headline.clone());
            card = card.child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(CYAN))
                    .child(headline),
            );
        }
        let gene_meta = format!(
            "{} · {}",
            sanitize_display(gene_name),
            format_gene_diff_kind(lang, gene.kind)
        );
        aria_parts.push(gene_meta);
        aria_parts.push(format!(
            "{}: {}",
            tr(lang, "lineage.gene.instruction_diffs"),
            gene.instruction_diff_count
        ));
        // First-plane plain-language essence.
        let essence =
            explain_mutation_essence(lang, view, Some(gene.index), state.snapshot_energy_q16_16());
        aria_parts.push(essence.clone());
        card = card.child(div().text_xs().text_color(rgb(TEXT)).child(essence));
        let command_row = |sign: &'static str, text: &str, color: u32| {
            div()
                .flex()
                .items_baseline()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_sm()
                .bg(rgb(color).alpha(0.12))
                .text_size(px(11.0))
                .text_color(rgb(color))
                .child(div().font_weight(FontWeight::BOLD).child(sign))
                .child(div().min_w_0().child(sanitize_display(text)))
        };
        if let Some(primary) = rows
            .iter()
            .find(|row| row.kind == LineageWordDiffKindV1::Replaced)
            .or_else(|| rows.first())
        {
            if matches!(
                primary.kind,
                LineageWordDiffKindV1::Replaced | LineageWordDiffKindV1::Removed
            ) && let Some(text) = primary.left_text.as_deref()
            {
                aria_parts.push(text.to_owned());
                card = card.child(command_row("−", text, MAGENTA));
            }
            if matches!(
                primary.kind,
                LineageWordDiffKindV1::Replaced | LineageWordDiffKindV1::Inserted
            ) && let Some(text) = primary.right_text.as_deref()
            {
                aria_parts.push(text.to_owned());
                card = card.child(command_row("+", text, TEAL));
            }
            if gene.instruction_diff_count > 1 {
                card = card.child(
                    div()
                        .text_size(px(10.0))
                        .text_color(rgb(MUTED))
                        .child(tr_fmt(
                            lang,
                            "lineage.compare.instructions_title",
                            &["1", &gene.instruction_diff_count.to_string()],
                        )),
                );
            }
        } else if gene.promoter_changed {
            if let Some(left) = gene.promoter_left.as_ref() {
                for condition in &left.conditions {
                    card = card.child(lineage_condition_diff_row(lang, "−", condition, MAGENTA));
                }
            }
            if let Some(right) = gene.promoter_right.as_ref() {
                for condition in &right.conditions {
                    card = card.child(lineage_condition_diff_row(lang, "+", condition, TEAL));
                }
            }
        }
        // Keep the historical direction separate from the selected diff order.
        if let Some(event) = event {
            let event_label = tr_fmt(lang, "lineage.mutation.event", &[&sanitize_display(&event)]);
            aria_parts.push(event_label.clone());
            card = card.child(div().text_xs().text_color(rgb(MAGENTA)).child(event_label));
        }
        card = card.child(Self::compact_button(
            "lineage-details-toggle",
            tr(
                lang,
                if state.details_open {
                    "lineage.journal.details_hide"
                } else {
                    "lineage.journal.details_show"
                },
            ),
            state.details_open,
            CYAN,
            cx,
            |this, _window, cx| this.lineage_toggle_details(cx),
        ));
        if state.details_open {
            // Technical badges, unchanged parts and full diff context live in
            // the disclosed details area, never hidden from the user.
            let mut badges = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .text_size(px(10.0));
            if view.alignment == LineageAlignmentBasisV1::AssumedByPosition {
                badges = badges.child(
                    div()
                        .text_color(rgb(AMBER))
                        .child(tr(lang, "lineage.compare.alignment_assumed")),
                );
            }
            if view.provenance.confirmed {
                let text = match (view.provenance.event_kind, view.provenance.event_tick) {
                    (Some(kind), Some(tick)) => tr_fmt(
                        lang,
                        "lineage.compare.confirmed_event",
                        &[
                            &format_event_kind(lang, kind),
                            &tick.to_string(),
                            &view
                                .provenance
                                .event_id
                                .map(|id| id.to_string())
                                .unwrap_or_else(|| "—".to_owned()),
                        ],
                    ),
                    _ => tr(lang, "lineage.compare.confirmed_event_badge"),
                };
                badges = badges.child(div().text_color(rgb(TEAL)).child(text));
            }
            card = card.child(badges);
            let summary_details = comparison_summary_details(lang, &view.summary);
            if !summary_details.is_empty() {
                let joined = summary_details.join(" · ");
                let mut details_box = div()
                    .id("lineage-compare-technical-details")
                    .debug_selector(|| "lineage-compare-technical-details".to_owned())
                    .role(gpui::Role::Group)
                    .aria_label(joined)
                    .flex()
                    .flex_col()
                    .gap_0()
                    .text_size(px(10.0))
                    .text_color(rgb(MUTED));
                for line in summary_details {
                    details_box = details_box.child(div().child(line));
                }
                card = card.child(details_box);
            }
            // Unchanged technical areas are disclosed here as well.
            let constants_line = if view.constants.is_empty() {
                tr(lang, "lineage.compare.constants_same")
            } else {
                format!(
                    "{}: {}",
                    tr(lang, "lineage.compare.constants_title"),
                    view.constants.len()
                )
            };
            let noncoding_line = if view.noncoding.changed {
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
            };
            aria_parts.push(constants_line.clone());
            aria_parts.push(noncoding_line.clone());
            card = card.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .text_size(px(10.0))
                    .text_color(rgb(MUTED))
                    .child(constants_line)
                    .child(noncoding_line),
            );
            // Both promoter conditions (equal, empty/constitutive or absent).
            for (side_left, side_name) in [
                (true, side_label(lang, LineageGenomeSideV1::Left)),
                (false, side_label(lang, LineageGenomeSideV1::Right)),
            ] {
                let promoter = if side_left {
                    &gene.promoter_left
                } else {
                    &gene.promoter_right
                };
                let mut side_box = div().flex().flex_col().gap_0().text_size(px(10.0)).child(
                    div().text_color(rgb(CYAN)).child(tr_fmt(
                        lang,
                        "lineage.promoter.side_conditions",
                        &[&side_name],
                    )),
                );
                match promoter {
                    None => {
                        side_box = side_box.child(div().text_color(rgb(AMBER)).child(tr_fmt(
                            lang,
                            "lineage.promoter.gene_absent",
                            &[&side_name],
                        )));
                    }
                    Some(promoter) if promoter.conditions.is_empty() => {
                        side_box = side_box.child(
                            div()
                                .text_color(rgb(TEAL))
                                .child(tr(lang, "lineage.promoter.constitutive")),
                        );
                    }
                    Some(promoter) => {
                        side_box = side_box.child(
                            div()
                                .text_color(rgb(MUTED))
                                .child(format_promoter_logic(lang, promoter.logic)),
                        );
                        for condition in &promoter.conditions {
                            side_box = side_box.child(
                                div()
                                    .text_color(rgb(TEXT))
                                    .child(format_condition(lang, condition)),
                            );
                        }
                    }
                }
                card = card.child(side_box);
            }
            if gene.name_changed {
                card = card.child(lineage_kv_row(
                    tr(lang, "lineage.gene.name"),
                    format!(
                        "{} → {}",
                        gene.name_left.as_deref().unwrap_or("—"),
                        gene.name_right.as_deref().unwrap_or("—")
                    ),
                ));
            }
            if gene.priority_changed {
                card = card.child(lineage_kv_row(
                    tr(lang, "lineage.gene.priority"),
                    format!(
                        "{} → {}",
                        gene.priority_left
                            .map_or_else(|| "—".to_owned(), |v| v.to_string()),
                        gene.priority_right
                            .map_or_else(|| "—".to_owned(), |v| v.to_string())
                    ),
                ));
            }
            if gene.expression_cost_changed {
                let format_cost = |cost: Option<i32>| {
                    cost.map(|raw| format_energy_u_lang(lang, raw))
                        .unwrap_or_else(|| "—".to_owned())
                };
                card = card.child(lineage_kv_row(
                    tr(lang, "lineage.gene.cost"),
                    format!(
                        "{} → {}",
                        format_cost(gene.expression_cost_left),
                        format_cost(gene.expression_cost_right)
                    ),
                ));
            }
            if rows.is_empty() {
                card = card.child(
                    div()
                        .text_size(px(10.0))
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "lineage.compare.no_gene_instruction_diffs")),
                );
            } else {
                card = card.child(
                    div()
                        .text_size(px(10.0))
                        .text_color(rgb(CYAN))
                        .child(tr(lang, "lineage.journal.diff_context")),
                );
            }
            for row in &rows {
                if let Some(text) = row.left_text.as_deref() {
                    aria_parts.push(sanitize_display(text));
                }
                if let Some(text) = row.right_text.as_deref() {
                    aria_parts.push(sanitize_display(text));
                }
                for line in row.left_context.iter().chain(row.right_context.iter()) {
                    let clean = sanitize_display(line);
                    if !aria_parts.contains(&clean) {
                        aria_parts.push(clean);
                    }
                }
                card = card.child(render_instruction_diff_row(lang, row));
            }
            let note = tr(lang, "lineage.mutation.note_limits");
            aria_parts.push(note.clone());
            card = card.child(div().text_size(px(10.0)).text_color(rgb(MUTED)).child(note));
        }
        Some(
            card.id("lineage-mutation-card")
                .debug_selector(|| "lineage-mutation-card".to_owned())
                .role(gpui::Role::Group)
                .aria_label(aria_parts.join(" · "))
                .into_any_element(),
        )
    }

    // ------------------------------------------------------------------
    // Energy chart (bottom of map mode)
    // ------------------------------------------------------------------

    fn lineage_energy_panel(&self, lang: Language, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.lineage;
        let Some(chart) = state.energy_chart() else {
            return div().into_any_element();
        };
        let panel = div()
            .flex()
            .flex_col()
            .gap_1()
            .flex_none()
            .min_h(px(0.0))
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL_ALT));
        let dead = state
            .map
            .as_ref()
            .is_some_and(|map| map.passport.status == LineageLifeStatusV1::Dead);
        // The chart header shows its own last sample with the measurement
        // tick; the passport shows the snapshot measurement separately.
        let chart_last = chart
            .points
            .last()
            .map(|point| (point.energy_q16_16, Some(point.tick)))
            .or_else(|| {
                chart
                    .last_known_energy_q16_16
                    .map(|raw| (raw, chart.last_known_tick))
            });
        let header_value = match chart_last {
            Some((raw, Some(tick))) => {
                let unit = lineage_energy_unit(lang, &format_energy_u_lang(lang, raw));
                tr_fmt(
                    lang,
                    if dead {
                        "lineage.passport.energy_last_known_tick"
                    } else {
                        "lineage.passport.energy_with_tick"
                    },
                    &[&unit, &tick.to_string()],
                )
            }
            Some((raw, None)) => lineage_energy_unit(lang, &format_energy_u_lang(lang, raw)),
            None => tr(lang, "lineage.unknown"),
        };
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_x_2()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(AMBER))
                    .child(tr_fmt(
                        lang,
                        "lineage.energy.title",
                        &[&chart.cell_id.to_string()],
                    )),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(AMBER))
                    .child(header_value.clone()),
            );
        let energy_aria = header_value.clone();
        let focused = state.focus_area == LineageFocusArea::EnergyChart;
        let mut out = panel
            .id("lineage-energy-panel")
            .debug_selector(|| "lineage-energy-panel".to_owned())
            .accessibility_id("lineage-energy-panel")
            .role(gpui::Role::Group)
            .aria_label(format!(
                "{} · {}",
                tr_fmt(lang, "lineage.energy.title", &[&chart.cell_id.to_string()]),
                energy_aria
            ))
            .child(header);
        let chart_for_canvas = chart.clone();
        let bounds_rc = self.lineage_chart_bounds.clone();
        let active = state.energy_active_point();
        let active_index = active.map(|(index, _)| index);
        let active_label = active.map(|(_, point)| {
            let unit = lineage_energy_unit(lang, &format_energy_u_lang(lang, point.energy_q16_16));
            tr_fmt(
                lang,
                "lineage.energy.point_line",
                &[&point.tick.to_string(), &unit],
            )
        });
        let chart_canvas = gpui::canvas(
            move |bounds, _window, _cx| {
                *bounds_rc.borrow_mut() = Some((
                    bounds.origin.x.as_f32() + ENERGY_PLOT_MARGIN,
                    bounds.origin.y.as_f32(),
                    (bounds.size.width.as_f32() - 2.0 * ENERGY_PLOT_MARGIN).max(1.0),
                    bounds.size.height.as_f32(),
                ));
                bounds
            },
            move |bounds, _prepaint, window, _cx| {
                paint_energy_chart(window, bounds, &chart_for_canvas, active_index);
            },
        )
        .absolute()
        .inset_0()
        .size_full();
        let y_max = lineage_energy_unit(lang, &format_energy_u_lang(lang, chart.max_energy_q16_16));
        let y_min = lineage_energy_unit(lang, &format_energy_u_lang(lang, chart.min_energy_q16_16));
        let chart_widget = div()
            .id("lineage-energy-chart")
            .debug_selector(|| "lineage-energy-chart".to_owned())
            .role(gpui::Role::Slider)
            .aria_label(tr_fmt(
                lang,
                "lineage.energy.chart_aria",
                &[&chart.cell_id.to_string()],
            ))
            .aria_value(active_label.clone().unwrap_or(header_value))
            .relative()
            .w_full()
            .h(px(ENERGY_PLOT_HEIGHT))
            .flex_none()
            .rounded_sm()
            .when(focused, |el| el.border_1().border_color(rgb(CYAN)))
            .cursor_pointer()
            .child(chart_canvas)
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                this.lineage_chart_mouse_move(event, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                    this.lineage_chart_mouse_down(event, cx);
                }),
            );
        let mid_tick = chart.min_tick + (chart.max_tick.saturating_sub(chart.min_tick)) / 2;
        let x_axis = div()
            .flex()
            .items_center()
            .justify_between()
            .text_size(px(10.0))
            .text_color(rgb(MUTED))
            .child(format!(
                "{} {}",
                tr(lang, "lineage.energy.ticks"),
                chart.min_tick
            ))
            .child(mid_tick.to_string())
            .child(chart.max_tick.to_string());
        // Keep Y labels outside the plot so even a flat series cannot cross them.
        let y_axis = div()
            .flex()
            .flex_col()
            .flex_none()
            .items_end()
            .justify_between()
            .h(px(ENERGY_PLOT_HEIGHT))
            .text_size(px(10.0))
            .text_color(rgb(MUTED))
            .child(y_max)
            .child(y_min);
        out = out.child(
            div().flex().items_start().gap_1().child(y_axis).child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(chart_widget)
                    .child(x_axis),
            ),
        );
        // Hover/keyboard point tooltip with tick, energy, biomass and child
        // link at division markers.
        if let (Some((_, point)), Some(mut line)) = (active, active_label) {
            if let Some(biomass) = point.biomass_q16_16 {
                line.push_str(" · ");
                line.push_str(&tr_fmt(
                    lang,
                    "lineage.energy.point_biomass",
                    &[&lineage_biomass_unit(
                        lang,
                        &format_biomass_q_lang(lang, biomass),
                    )],
                ));
            }
            let selected_line = format!("{}: {}", tr(lang, "lineage.energy.selected"), line);
            let mut tip_aria = vec![selected_line.clone()];
            let mut tip = div()
                .flex()
                .flex_col()
                .gap_0()
                .text_size(px(10.0))
                .child(div().text_color(rgb(CYAN)).child(selected_line));
            if let Some(marker) = state.energy_division_near_point(&point) {
                if let Some(child) = marker.child_cell_id {
                    let child_line = tr_fmt(
                        lang,
                        "lineage.energy.division_child_hint",
                        &[&child.to_string(), &marker.tick.to_string()],
                    );
                    tip_aria.push(child_line.clone());
                    tip = tip.child(div().text_color(rgb(TEAL)).child(child_line));
                } else {
                    let marker_line = tr_fmt(
                        lang,
                        "lineage.energy.division_marker",
                        &[&marker.tick.to_string()],
                    );
                    tip_aria.push(marker_line.clone());
                    tip = tip.child(div().text_color(rgb(MUTED)).child(marker_line));
                }
            }
            out = out.child(
                tip.id("lineage-energy-tip")
                    .debug_selector(|| "lineage-energy-tip".to_owned())
                    .role(gpui::Role::Group)
                    .aria_label(tip_aria.join(" · ")),
            );
        } else {
            out = out.child(
                div()
                    .text_size(px(10.0))
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lineage.energy.hover_hint")),
            );
        }
        // Distinct states: empty / single measurement / zero values / gaps.
        match chart.kind {
            EnergyChartKind::Empty => {
                let mut text = tr(lang, "lineage.energy.empty");
                if let (Some(energy), Some(tick)) =
                    (chart.last_known_energy_q16_16, chart.last_known_tick)
                {
                    text = format!(
                        "{text} · {}",
                        tr_fmt(
                            lang,
                            "lineage.energy.last_known",
                            &[
                                &lineage_energy_unit(lang, &format_energy_u_lang(lang, energy)),
                                &tick.to_string()
                            ]
                        )
                    );
                }
                out = out.child(div().text_xs().text_color(rgb(MUTED)).child(text));
            }
            EnergyChartKind::SinglePoint => {
                let point = &chart.points[0];
                out = out.child(div().text_xs().text_color(rgb(MUTED)).child(tr_fmt(
                    lang,
                    "lineage.energy.single",
                    &[
                        &lineage_energy_unit(
                            lang,
                            &format_energy_u_lang(lang, point.energy_q16_16),
                        ),
                        &point.tick.to_string(),
                    ],
                )));
            }
            EnergyChartKind::Line => {}
        }
        if chart.all_zero && chart.kind != EnergyChartKind::Empty {
            out = out.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lineage.energy.all_zero")),
            );
        }
        if chart.segments.len() > 1 {
            out = out.child(
                div()
                    .text_size(px(10.0))
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "lineage.energy.gap_note")),
            );
        }
        let mut meta = format!(
            "{} · {}",
            tr(lang, "lineage.energy.samples"),
            chart.points.len()
        );
        if chart.evicted_samples > 0 {
            meta.push_str(&format!(
                " · {}",
                tr_fmt(
                    lang,
                    "lineage.energy.evicted",
                    &[&chart.evicted_samples.to_string()]
                )
            ));
        }
        if chart.sampling_interval_ticks > 0 {
            meta.push_str(&format!(
                " · {}",
                tr_fmt(
                    lang,
                    "lineage.energy.sampling",
                    &[&chart.sampling_interval_ticks.to_string()]
                )
            ));
        }
        if let Some(tick) = chart.observed_until_tick {
            meta.push_str(" · ");
            meta.push_str(&tr_fmt(
                lang,
                "lineage.energy.observed_until",
                &[&tick.to_string()],
            ));
        }
        out = out.child(div().text_size(px(10.0)).text_color(rgb(MUTED)).child(meta));
        if !chart.gaps.is_empty() {
            let gaps: Vec<String> = chart
                .gaps
                .iter()
                .map(|reason| reason_label(lang, *reason))
                .collect();
            out = out.child(
                div()
                    .text_size(px(10.0))
                    .text_color(rgb(AMBER))
                    .child(format!(
                        "{}: {}",
                        tr(lang, "lineage.energy.gaps"),
                        gaps.join(" · ")
                    )),
            );
        }
        if !chart.divisions.is_empty() {
            let mut markers = div().flex().flex_wrap().items_center().gap_1();
            for marker in &chart.divisions {
                let tick = marker.tick;
                match marker.child_cell_id {
                    Some(child_id) => {
                        markers = markers.child(Self::compact_button(
                            format!("lineage-division-{tick}-{child_id}"),
                            tr_fmt(
                                lang,
                                "lineage.energy.division_child",
                                &[&child_id.to_string(), &tick.to_string()],
                            ),
                            false,
                            TEAL,
                            cx,
                            move |this, window, cx| {
                                // The division chip list changes when the
                                // child becomes the focus, so return focus to
                                // the root; otherwise Escape/keys would stay
                                // bound to a detached button handle.
                                this.lineage_open_child(child_id, cx);
                                let root = this.focus_handle.clone();
                                window.focus(&root, cx);
                            },
                        ));
                    }
                    None => {
                        markers = markers.child(div().text_xs().text_color(rgb(MUTED)).child(
                            tr_fmt(lang, "lineage.energy.division_marker", &[&tick.to_string()]),
                        ));
                    }
                }
            }
            out = out.child(markers);
        }
        out.into_any_element()
    }
}

fn render_instruction_diff_row(lang: Language, row: &LineageInstructionDiffV1) -> Div {
    let mut boxed = div()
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
                            side_label(lang, LineageGenomeSideV1::Left),
                            row.left_line
                                .map(|line| line.to_string())
                                .unwrap_or_else(|| "—".to_owned()),
                            side_label(lang, LineageGenomeSideV1::Right),
                            row.right_line
                                .map(|line| line.to_string())
                                .unwrap_or_else(|| "—".to_owned())
                        ))),
        );
    let show_left = matches!(
        row.kind,
        LineageWordDiffKindV1::Replaced | LineageWordDiffKindV1::Removed
    );
    let show_right = matches!(
        row.kind,
        LineageWordDiffKindV1::Replaced | LineageWordDiffKindV1::Inserted
    );
    let left_text = row
        .left_text
        .as_deref()
        .map(sanitize_display)
        .or_else(|| row.left_word.map(|word| format!("word {word}")));
    let right_text = row
        .right_text
        .as_deref()
        .map(sanitize_display)
        .or_else(|| row.right_word.map(|word| format!("word {word}")));
    if show_left && let Some(text) = left_text {
        boxed = boxed.child(div().text_color(rgb(MAGENTA)).child(format!("− {text}")));
    }
    if show_right && let Some(text) = right_text {
        boxed = boxed.child(div().text_color(rgb(TEAL)).child(format!("+ {text}")));
    }
    // Program-order context follows the adjacent old/new command lines.
    let mut context_lines: Vec<String> = Vec::new();
    for line in row.left_context.iter().chain(row.right_context.iter()) {
        let clean = sanitize_display(line);
        if context_lines.last() != Some(&clean) {
            context_lines.push(clean);
        }
    }
    for line in context_lines {
        boxed = boxed.child(div().text_color(rgb(MUTED)).child(format!("  {line}")));
    }
    boxed
}

fn lineage_condition_diff_row(
    lang: Language,
    sign: &'static str,
    condition: &LineagePromoterConditionV1,
    color: u32,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .rounded_sm()
        .bg(rgb(color).alpha(0.12))
        .text_xs()
        .text_color(rgb(color))
        .child(div().child(sign))
        .child(
            div()
                .text_color(rgb(color))
                .child(format_condition(lang, condition)),
        )
}

fn lineage_node_caption(lang: Language, node: &LineageMapNodeV1) -> String {
    match node.origin {
        LineageOriginKindV1::Founder => tr(lang, "lineage.node.origin_founder"),
        LineageOriginKindV1::Injection => tr(lang, "lineage.node.origin_injection"),
        LineageOriginKindV1::Unknown => tr(lang, "lineage.node.origin_unknown"),
        LineageOriginKindV1::Division => match &node.latest_change {
            Some(change)
                if !matches!(
                    change.kind,
                    LineageProgramChangeKindV1::Identical | LineageProgramChangeKindV1::Unavailable
                ) =>
            {
                describe_program_change(lang, change)
            }
            Some(change) if change.kind == LineageProgramChangeKindV1::Identical => {
                tr(lang, "lineage.node.unchanged")
            }
            _ => String::new(),
        },
    }
}

#[allow(clippy::too_many_arguments)]
/// Branch colour + thickness for one map edge. Selection (`on_path`) keeps
/// the branch colour and only increases thickness (plus a same-hue glow in
/// the painter); it never swaps to a generic selection blue.
pub(super) fn lineage_edge_color_width(
    edge: &LineageEdgeLayout,
    branch_id: Option<u64>,
    lane: u32,
) -> (u32, f32) {
    let branch_col = branch_color(branch_id, lane);
    match edge.kind {
        LineageRelationKindV1::Birth => {
            if edge.on_path {
                (branch_col, 3.4)
            } else if edge.confirmed {
                (branch_col, 1.5)
            } else {
                (branch_col, 1.4)
            }
        }
        LineageRelationKindV1::CrossoverSource => (0xA7_8B_FF, 1.8),
        LineageRelationKindV1::HorizontalTransfer => (MAGENTA, 1.9),
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_lineage_edges(
    window: &mut Window,
    origin_x: f32,
    origin_y: f32,
    edges: &[LineageEdgeLayout],
    node_info: &BTreeMap<u64, (Option<u64>, u32)>,
    zoom: f32,
    pan_x: f32,
    pan_y: f32,
) {
    let to_screen = |p: (f32, f32)| -> (f32, f32) {
        (origin_x + p.0 * zoom + pan_x, origin_y + p.1 * zoom + pan_y)
    };
    for edge in edges {
        let p0 = to_screen(edge.from_point);
        let p1 = to_screen(edge.control);
        let p2 = to_screen(edge.to_point);
        let (branch_id, lane) = node_info
            .get(&edge.to)
            .copied()
            .or_else(|| edge.from.and_then(|id| node_info.get(&id).copied()))
            .unwrap_or((None, 0));
        // Selection/path never replaces the branch colour: it adds width and
        // a same-hue glow/underlay on top of the branch-coloured edge.
        let branch_col = branch_color(branch_id, lane);
        let (color, width) = lineage_edge_color_width(edge, branch_id, lane);
        let pattern: Option<&[bool]> = match edge.kind {
            LineageRelationKindV1::Birth => (!edge.confirmed).then_some(&DASH_PATTERN),
            LineageRelationKindV1::CrossoverSource => Some(&DASH_DOT_PATTERN),
            LineageRelationKindV1::HorizontalTransfer => Some(&DASH_PATTERN),
        };
        let steps = 28;
        let mut points = Vec::with_capacity(steps + 1);
        for index in 0..=steps {
            let t = index as f32 / steps as f32;
            let mt = 1.0 - t;
            let x = mt * mt * p0.0 + 2.0 * mt * t * p1.0 + t * t * p2.0;
            let y = mt * mt * p0.1 + 2.0 * mt * t * p1.1 + t * t * p2.1;
            points.push((x, y));
        }
        if edge.kind == LineageRelationKindV1::Birth && edge.on_path && pattern.is_none() {
            let mut glow = PathBuilder::stroke(px(width + 4.2));
            if let Some((first, rest)) = points.split_first() {
                glow.move_to(point(px(first.0), px(first.1)));
                for point_xy in rest {
                    glow.line_to(point(px(point_xy.0), px(point_xy.1)));
                }
                if let Ok(path) = glow.build() {
                    window.paint_path(path, rgb(branch_col).alpha(0.25));
                }
            }
        }
        match pattern {
            None => {
                let mut builder = PathBuilder::stroke(px(width));
                if let Some((first, rest)) = points.split_first() {
                    builder.move_to(point(px(first.0), px(first.1)));
                    for point_xy in rest {
                        builder.line_to(point(px(point_xy.0), px(point_xy.1)));
                    }
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, rgb(color).alpha(0.92));
                    }
                }
            }
            Some(pattern) => {
                // Sample the polyline into dashes along parameter t.
                let mut dash_on = pattern[0];
                let mut dash_len = 0.0f32;
                let mut pattern_index = 0usize;
                let mut builder = PathBuilder::stroke(px(width));
                let mut current_start: Option<(f32, f32)> = None;
                let mut last = points[0];
                let mut pen_down = false;
                for &next in points.iter().skip(1) {
                    let seg_len = ((next.0 - last.0).powi(2) + (next.1 - last.1).powi(2)).sqrt();
                    let mut remaining = seg_len;
                    let mut from = last;
                    while remaining > 0.0001 {
                        let take = remaining.min((dash_len - 0.0).max(0.01));
                        let _ = take;
                        if dash_on && !pen_down {
                            current_start = Some(from);
                            pen_down = true;
                        }
                        let t = if seg_len > 0.0 {
                            1.0 - (remaining / seg_len)
                        } else {
                            1.0
                        };
                        let step_frac = if seg_len > 0.0 {
                            // move by one remaining slice
                            (remaining / seg_len).min(1.0)
                        } else {
                            1.0
                        };
                        let _ = t;
                        let advance = remaining.min(4.0);
                        let advance_frac = advance / seg_len;
                        let target = (
                            from.0 + (next.0 - last.0) * advance_frac,
                            from.1 + (next.1 - last.1) * advance_frac,
                        );
                        if let Some(start) = current_start
                            && pen_down
                        {
                            let mut dash = PathBuilder::stroke(px(width));
                            dash.move_to(point(px(start.0), px(start.1)));
                            dash.line_to(point(px(target.0), px(target.1)));
                            if let Ok(path) = dash.build() {
                                window.paint_path(path, rgb(color).alpha(0.92));
                            }
                            current_start = Some(target);
                        }
                        let _ = step_frac;
                        // Dash budget advances with segment length.
                        dash_len += advance;
                        remaining -= advance;
                        from = target;
                        if dash_len >= 7.0 {
                            dash_len = 0.0;
                            pattern_index = (pattern_index + 1) % pattern.len();
                            dash_on = pattern[pattern_index];
                            pen_down = false;
                            current_start = None;
                        }
                    }
                    last = next;
                }
                let _ = &mut builder;
            }
        }
        // Arrowhead for horizontal transfer and crossover second source.
        if matches!(
            edge.kind,
            LineageRelationKindV1::HorizontalTransfer | LineageRelationKindV1::CrossoverSource
        ) {
            let dir_x = p2.0 - p1.0;
            let dir_y = p2.1 - p1.1;
            let len = (dir_x * dir_x + dir_y * dir_y).sqrt().max(0.001);
            let ux = dir_x / len;
            let uy = dir_y / len;
            let size = 7.0 * zoom.clamp(0.7, 1.4);
            let left = (
                p2.0 - ux * size - uy * size * 0.5,
                p2.1 - uy * size + ux * size * 0.5,
            );
            let right = (
                p2.0 - ux * size + uy * size * 0.5,
                p2.1 - uy * size - ux * size * 0.5,
            );
            let mut builder = PathBuilder::stroke(px(width));
            builder.move_to(point(px(left.0), px(left.1)));
            builder.line_to(point(px(p2.0), px(p2.1)));
            builder.line_to(point(px(right.0), px(right.1)));
            if let Ok(path) = builder.build() {
                window.paint_path(path, rgb(color).alpha(0.95));
            }
        }
    }
}

const DASH_PATTERN: [bool; 4] = [true, true, false, false];
const DASH_DOT_PATTERN: [bool; 6] = [true, true, true, false, true, false];

const ENERGY_PLOT_MARGIN: f32 = 8.0;
const ENERGY_PLOT_HEIGHT: f32 = 132.0;

fn paint_energy_chart(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    chart: &EnergyChartModel,
    active_index: Option<usize>,
) {
    let origin_x = bounds.origin.x.as_f32();
    let origin_y = bounds.origin.y.as_f32();
    let width = bounds.size.width.as_f32();
    let height = bounds.size.height.as_f32();
    if width <= 2.0 || height <= 2.0 {
        return;
    }
    let pad_x = ENERGY_PLOT_MARGIN;
    let pad_y = ENERGY_PLOT_MARGIN;
    let plot_w = (width - pad_x * 2.0).max(1.0);
    let plot_h = (height - pad_y * 2.0).max(1.0);
    // Baseline and mid line.
    for (fraction, alpha) in [(0.0f32, 0.35f32), (0.5, 0.20), (1.0, 0.35)] {
        let y = origin_y + pad_y + plot_h * fraction;
        let mut builder = PathBuilder::stroke(px(1.0));
        builder.move_to(point(px(origin_x + pad_x), px(y)));
        builder.line_to(point(px(origin_x + pad_x + plot_w), px(y)));
        if let Ok(path) = builder.build() {
            window.paint_path(path, rgb(LINE).alpha(alpha));
        }
    }
    let to_screen = |x_norm: f32, y_norm: f32| -> (f32, f32) {
        (
            origin_x + pad_x + x_norm.clamp(0.0, 1.0) * plot_w,
            origin_y + pad_y + y_norm.clamp(0.0, 1.0) * plot_h,
        )
    };
    // Division vertical markers.
    for division in &chart.divisions {
        let (x, _) = to_screen(division.x_norm, 0.0);
        let mut builder = PathBuilder::stroke(px(1.0));
        builder.move_to(point(px(x), px(origin_y + pad_y)));
        builder.line_to(point(px(x), px(origin_y + pad_y + plot_h)));
        if let Ok(path) = builder.build() {
            window.paint_path(path, rgb(CYAN).alpha(0.55));
        }
    }
    // Segments: break between incompatible measurements.
    for segment in &chart.segments {
        if segment.len() >= 2 {
            let mut builder = PathBuilder::stroke(px(2.0));
            for (index, point_index) in segment.iter().enumerate() {
                let point_data = &chart.points[*point_index];
                let (x, y) = to_screen(point_data.x_norm, point_data.y_norm);
                if index == 0 {
                    builder.move_to(point(px(x), px(y)));
                } else {
                    builder.line_to(point(px(x), px(y)));
                }
            }
            if let Ok(path) = builder.build() {
                window.paint_path(path, rgb(AMBER).alpha(0.95));
            }
        }
        // Every sample gets a visible dot (including single-point histories
        // and isolated segment edges).
        for point_index in segment {
            let point_data = &chart.points[*point_index];
            let (x, y) = to_screen(point_data.x_norm, point_data.y_norm);
            let dot = Bounds {
                origin: point(px(x - 2.5), px(y - 2.5)),
                size: size(px(5.0), px(5.0)),
            };
            window.paint_quad(fill(dot, rgb(AMBER)));
        }
    }
    if let Some(sample) = active_index.and_then(|index| chart.points.get(index)) {
        let (x, y) = to_screen(sample.x_norm, sample.y_norm);
        let guide = Bounds {
            origin: point(px(x - 1.0), px(origin_y + pad_y)),
            size: size(px(2.0), px(plot_h)),
        };
        window.paint_quad(fill(guide, rgb(CYAN).alpha(0.82)));
        for (radius, color) in [(7.0, CYAN), (5.0, PANEL), (3.0, TEXT)] {
            let marker = Bounds {
                origin: point(px(x - radius), px(y - radius)),
                size: size(px(2.0 * radius), px(2.0 * radius)),
            };
            window.paint_quad(fill(marker, rgb(color)).corner_radii(px(radius)));
        }
    }
}

impl LineageScreenState {
    /// UI helper used by the "open full comparison" link: invalidates the
    /// journal comparison so the next drive re-fetches it for the chosen pair.
    pub(crate) fn invalidate_journal_anchors_for_ui(&mut self) {
        self.journal_compare = None;
        self.journal_compare_state = LineageLoadState::Idle;
        self.journal_compare_error = None;
        self.journal_compare_blocker = None;
        self.pending_journal_compare = None;
        self.promoter_evaluation = None;
        self.pending_promoter = None;
        self.promoter_state = LineageLoadState::Idle;
        self.promoter_error = None;
        self.promoter_blocker = None;
        self.journal_compare_request_needed = true;
        self.relationship_request_needed = true;
        self.promoter_request_needed = false;
        self.promoter_energy_user_set = false;
        self.promoter_energy_initialized = false;
    }
}

#[allow(unused_imports)]
use super::*;

impl DesktopRuntime {
    // ------------------------------------------------------------------
    // Lineage tab
    // ------------------------------------------------------------------
    pub(super) fn wb_lineage_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let state = &self.world_browser;
        let mut body = div().flex().flex_col().gap_2();
        body = body.child(Self::wb_state_line(lang, state.lineage_state));
        if let Some(error) = &state.lineage_error {
            body = body.child(self.wb_error_box(lang, WbQueryKind::Lineage.label_key(), error, cx));
        }
        if state.lineage_loading_more {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "wb.lineage.loading_more")),
            );
        }
        body = body.child(Self::wb_notice_box(&state.lineage_gaps(lang)));
        let layout = state.lineage_layout();
        let mut dag_children: Vec<Div> = Vec::new();
        dag_children.push(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(sanitize_display(&layout.layout_note)),
        );
        dag_children.push(div().text_xs().text_color(rgb(CYAN)).child(format!(
            "{} {} · {} {} · {} {}",
            "columns:",
            layout.columns.len(),
            tr(lang, "wb.lineage.vertical_edges"),
            layout.vertical_edge_count,
            tr(lang, "wb.lineage.hgt_edges"),
            layout.hgt_edge_count
        )));
        if layout.nodes.is_empty() && state.lineage_state == WbLoadState::Loaded {
            dag_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "wb.lineage.empty")),
            );
        }
        // Deterministic column layout: depth columns, rows ordered by birth/ID.
        for column in &layout.columns {
            let mut col_box = div()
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
                        .child(sanitize_display(&column.header)),
                );
            for node_id in &column.node_ids {
                let Some(node) = layout.nodes.iter().find(|node| node.lineage_id == *node_id)
                else {
                    continue;
                };
                let id = *node_id;
                let key = format!("wb-lineage-node-{id}");
                let handle = a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Row);
                let focus_for_click = handle.clone();
                let accessible = sanitize_display(&node.label);
                let mut row = div()
                    .id(SharedString::from(key.clone()))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if node.is_selected { CYAN } else { LINE }))
                    .bg(rgb(if node.is_selected {
                        0x0E2635
                    } else {
                        PANEL_ALT
                    }))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        window.focus(&focus_for_click, cx);
                        this.world_browser_select_node_action(id, cx);
                    }))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .child(sanitize_display(&node.label)),
                    )
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "lineage_id={} · depth={} · genome={} · parent={}",
                        node.lineage_id, node.depth, node.genome_short, node.parent_note
                    )));
                if !node.hgt_donor_lineage_ids.is_empty() {
                    row = row.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                            "⇠ {}: {}",
                            tr(lang, "wb.lineage.hgt_donors"),
                            node.hgt_donor_lineage_ids
                                .iter()
                                .map(u64::to_string)
                                .collect::<Vec<_>>()
                                .join(", ")
                        )));
                }
                let row = a11y_ui::a11y_style_control(
                    row,
                    &handle,
                    &key,
                    gpui::Role::ListBoxOption,
                    accessible,
                )
                .aria_selected(node.is_selected);
                col_box = col_box.child(row);
            }
            dag_children.push(col_box);
        }
        // Typed edges with non-color glyphs + text labels.
        let mut edges_box = div()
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
                    .child(tr(lang, "wb.lineage.edges_title")),
            )
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "{} ──▶ · {} ┄┄▶",
                tr(lang, LineageEdgeKind::Vertical.label_key()),
                tr(lang, LineageEdgeKind::Hgt.label_key())
            )))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "wb.lineage.hgt_depth_note")),
            );
        for edge in &layout.edges {
            let color = match edge.kind {
                LineageEdgeKind::Vertical => TEXT,
                LineageEdgeKind::Hgt => AMBER,
            };
            edges_box = edges_box
                .child(div().text_xs().text_color(rgb(color)).child(format!(
                    "{} {}",
                    edge.kind.glyph(),
                    sanitize_display(&edge.label)
                )))
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                            "style={} · from L{} · to L{} · tick={} · in_page={}/{}",
                            edge.kind.style(),
                            edge.from_lineage_id,
                            edge.to_lineage_id,
                            edge.tick
                                .map(|tick| tick.to_string())
                                .unwrap_or_else(|| "—".to_owned()),
                            edge.from_in_page,
                            edge.to_in_page
                        )));
        }
        dag_children.push(edges_box);
        let mut dag_buttons = div().flex().items_center().gap_2();
        if state.lineage_next_cursor.is_some() {
            dag_buttons = dag_buttons.child(Self::compact_button(
                "wb-lineage-load-more",
                tr(lang, "wb.lineage.load_more"),
                false,
                CYAN,
                cx,
                |this, _window, cx| this.world_browser_load_more_lineage_action(cx),
            ));
        }
        dag_children.push(dag_buttons);
        let dag_card = Self::wb_card(tr(lang, "wb.lineage.title"), dag_children).border_color(rgb(
            if state.focus == WorldBrowserFocus::LineageDag {
                CYAN
            } else {
                LINE
            },
        ));
        body = body.child(dag_card);

        // Node details + genome provenance + organism.
        let detail = state.node_detail_view(lang);
        let mut detail_children: Vec<Div> = Vec::new();
        if detail.has_selection {
            detail_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT))
                    .child(sanitize_display(&detail.title)),
            );
            for line in &detail.lines {
                detail_children.push(Self::wb_detail_line(line));
            }
            detail_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(CYAN))
                    .child(sanitize_display(&detail.genome_ref_line)),
            );
            for line in &detail.provenance_lines {
                detail_children.push(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(sanitize_display(line)),
                );
            }
            for line in &detail.organism_lines {
                detail_children.push(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(sanitize_display(line)),
                );
            }
            if let Some(error) = &state.organism_error {
                detail_children.push(self.wb_error_box(
                    lang,
                    WbQueryKind::Organism.label_key(),
                    error,
                    cx,
                ));
            }
            detail_children.push(div().text_xs().text_color(rgb(AMBER)).child(format!(
                "{}: {}",
                tr(lang, "wb.lineage.gaps"),
                detail.gaps.join(" · ")
            )));
            detail_children.push(div().child(Self::compact_button(
                "wb-lineage-organism-retry",
                tr(lang, "wb.lineage.organism_refresh"),
                false,
                CYAN,
                cx,
                |this, _window, cx| this.world_browser_request_organism_action(cx),
            )));
        } else {
            detail_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(sanitize_display(&detail.title)),
            );
        }
        let mut detail_card = Self::wb_card(tr(lang, "wb.lineage.details_title"), detail_children)
            .border_color(rgb(if state.focus == WorldBrowserFocus::LineageDetails {
                CYAN
            } else {
                LINE
            }));
        if state.lineage_next_cursor.is_some() {
            detail_card = detail_card.child(Self::compact_button(
                "wb-lineage-details-load-more",
                tr(lang, "wb.lineage.load_more"),
                false,
                CYAN,
                cx,
                |this, _window, cx| this.world_browser_load_more_lineage_action(cx),
            ));
        }
        body = body.child(detail_card);
        body
    }

    // ------------------------------------------------------------------
    // Species heuristic + extinct archive tab
    // ------------------------------------------------------------------
    pub(super) fn wb_species_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let state = &self.world_browser;
        let mut body = div().flex().flex_col().gap_2();
        body = body.child(Self::wb_state_line(lang, state.lineage_state));
        let species = state.species_heuristic(lang);
        let mut heuristic_children: Vec<Div> = vec![
            div().text_xs().text_color(rgb(AMBER)).child(format!(
                "◇ {} · {}",
                tr(lang, "wb.species.heuristic_label"),
                tr(lang, "wb.species.subtitle")
            )),
            div().text_xs().text_color(rgb(MUTED)).child(format!(
                "{}: {}",
                tr(lang, "wb.species.tick"),
                species.tick
            )),
        ];
        for input in &species.inputs {
            heuristic_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(sanitize_display(input)),
            );
        }
        for line in &species.analytics_lines {
            heuristic_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(sanitize_display(line)),
            );
        }
        for caveat in &species.caveats {
            heuristic_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!("▲ {}", sanitize_display(caveat))),
            );
        }
        if !species.available {
            heuristic_children.push(div().text_xs().text_color(rgb(AMBER)).child(format!(
                        "◇ {}: {}",
                        tr(lang, "wb.unavailable"),
                        species
                            .unavailable_reason
                            .as_deref()
                            .map(sanitize_display)
                            .unwrap_or_else(|| tr(lang, "wb.species.unavailable"))
                    )));
        } else if species.clusters.is_empty() {
            heuristic_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "wb.species.clusters_empty")),
            );
        } else {
            let mut cluster_list = div().flex().flex_col().gap_1();
            for cluster in &species.clusters {
                let id = cluster.cluster_id;
                let key = format!("wb-cluster-{id}");
                let handle = a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Row);
                let focus_for_click = handle.clone();
                let accessible = sanitize_display(&cluster.label);
                let row = div()
                    .id(SharedString::from(key.clone()))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if cluster.is_selected { CYAN } else { LINE }))
                    .bg(rgb(PANEL))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        window.focus(&focus_for_click, cx);
                        this.world_browser_select_cluster_action(id, cx);
                    }))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .child(sanitize_display(&cluster.label)),
                    )
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "{}: {} · {}: {}..={} · {}: {}..={} · {}: {}..={} · {}: {}",
                        tr(lang, "wb.species.lineage_count"),
                        cluster.lineage_count,
                        tr(lang, "wb.species.depth_range"),
                        cluster.birth_depth_min,
                        cluster.birth_depth_max,
                        tr(lang, "wb.species.mutation_range"),
                        cluster.mutation_min,
                        cluster.mutation_max,
                        tr(lang, "wb.species.birth_range"),
                        cluster.birth_tick_min,
                        cluster.birth_tick_max,
                        tr(lang, "wb.species.genome"),
                        cluster.genome_short,
                    )))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "{}: {}",
                        tr(lang, "wb.species.lineage_ids"),
                        cluster
                            .lineage_ids
                            .iter()
                            .map(u64::to_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    )));
                let row = a11y_ui::a11y_style_control(
                    row,
                    &handle,
                    &key,
                    gpui::Role::ListBoxOption,
                    accessible,
                )
                .aria_selected(cluster.is_selected);
                cluster_list = cluster_list.child(row);
            }
            heuristic_children.push(cluster_list);
        }
        let heuristic_card = Self::wb_card(tr(lang, "wb.species.title"), heuristic_children)
            .border_color(rgb(if state.focus == WorldBrowserFocus::Species {
                CYAN
            } else {
                LINE
            }));
        body = body.child(heuristic_card);

        // Extinct archive (observed death events only).
        let extinct = state.extinct_archive(lang);
        let mut extinct_children: Vec<Div> = vec![
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(sanitize_display(&extinct.state_line)),
        ];
        for caveat in &extinct.caveats {
            extinct_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!("▲ {}", sanitize_display(caveat))),
            );
        }
        for row in &extinct.rows {
            extinct_children.push(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(LINE))
                    .bg(rgb(PANEL))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .child(format!("✖ {}", sanitize_display(&row.summary))),
                    )
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "lineage_id={} · cell_id={} · tick={} · seq={}",
                        row.lineage_id, row.cell_id, row.tick, row.sequence
                    ))),
            );
        }
        body = body.child(Self::wb_card(
            tr(lang, "wb.species.extinct_title"),
            extinct_children,
        ));
        body
    }
}

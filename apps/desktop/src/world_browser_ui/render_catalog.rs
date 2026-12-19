#[allow(unused_imports)]
use super::*;

impl DesktopRuntime {
    // ------------------------------------------------------------------
    // Rendering helpers
    // ------------------------------------------------------------------
    pub(super) fn wb_focus_border(&self, focus: WorldBrowserFocus) -> u32 {
        if self.world_browser.focus == focus {
            CYAN
        } else {
            LINE
        }
    }

    pub(super) fn wb_state_line(lang: Language, state: WbLoadState) -> Div {
        div().text_xs().text_color(rgb(MUTED)).child(format!(
            "{} {}",
            state.glyph(),
            tr(lang, state.label_key())
        ))
    }

    pub(super) fn wb_error_box(
        &self,
        lang: Language,
        operation_key: &str,
        error: &V2BridgeError,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(AMBER))
            .text_xs()
            .text_color(rgb(AMBER))
            .child(format_wb_error(lang, operation_key, error))
            .child(Self::compact_button(
                "wb-error-refresh",
                tr(lang, "wb.refresh"),
                false,
                AMBER,
                cx,
                |this, _window, cx| this.world_browser_refresh_action(cx),
            ))
    }

    pub(super) fn wb_card(title: impl Into<SharedString>, children: Vec<Div>) -> Div {
        let mut card = div()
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
                    .text_color(rgb(CYAN))
                    .child(title.into()),
            );
        for child in children {
            card = card.child(child);
        }
        card
    }

    pub(super) fn wb_detail_line(line: &DetailLine) -> Div {
        div()
            .flex()
            .items_start()
            .justify_between()
            .gap_2()
            .py(scaled_rem(1.0))
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(sanitize_display(&line.label)),
            )
            .child(
                div()
                    .min_w(px(0.0))
                    .text_xs()
                    .text_color(rgb(TEXT))
                    .child(sanitize_display(&line.value)),
            )
    }

    pub(super) fn wb_notice_box(notices: &[String]) -> Div {
        let mut boxed = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(0x4A3A1A))
            .bg(rgb(0x1A1408))
            .text_xs()
            .text_color(rgb(AMBER));
        for notice in notices {
            boxed = boxed.child(div().child(format!("▲ {}", sanitize_display(notice))));
        }
        boxed
    }

    // ------------------------------------------------------------------
    // Catalog tab
    // ------------------------------------------------------------------
    pub(super) fn wb_catalog_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let state = &self.world_browser;
        let mut body = div().flex().flex_col().gap_2();

        // World metadata + repository status.
        let mut world_children: Vec<Div> = Vec::new();
        if let Some(reason) = state.checkpoint_support.unavailable_reason() {
            world_children.push(div().text_xs().text_color(rgb(AMBER)).child(format!(
                "◇ {}: {}",
                tr(lang, "wb.unavailable"),
                sanitize_display(reason)
            )));
        } else if let CheckpointSupport::Available { directory } = &state.checkpoint_support {
            world_children.push(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "{}: {}",
                tr(lang, "wb.world.repo_dir"),
                sanitize_display(directory)
            )));
        }
        world_children.push(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "wb.world.single_repo_note")),
        );
        if let Some(world) = &state.world_metadata {
            let rows = [
                ("wb.world.id", world.world_id.to_hex()),
                ("wb.world.seed", world.seed.to_string()),
                ("wb.world.scenario", sanitize_display(&world.scenario_id)),
                ("wb.world.tick_rate", format!("{} Hz", world.tick_rate_hz)),
                ("wb.world.chunk_size", world.chunk_size.to_string()),
                (
                    "wb.world.dimensions",
                    tr_fmt(
                        lang,
                        "wb.chunks",
                        &[
                            &world.width_chunks.to_string(),
                            &world.height_chunks.to_string(),
                        ],
                    ),
                ),
                ("wb.world.topology", format!("{:?}", world.topology)),
                ("wb.world.isa", world.isa_version.to_string()),
                (
                    "wb.world.ruleset_version",
                    world.ruleset_version.to_string(),
                ),
                ("wb.world.ruleset_hash", world.ruleset_hash.to_hex()),
                (
                    "wb.world.determinism",
                    sanitize_display(&world.determinism_profile),
                ),
            ];
            for (key, value) in rows {
                world_children.push(Self::timeline_metadata_row(lang, key, value));
            }
        } else {
            world_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "wb.world.no_world")),
            );
        }
        body = body.child(Self::wb_card(tr(lang, "wb.world.title"), world_children));

        // Branches card (focus ring).
        let mut branch_children: Vec<Div> = Vec::new();
        branch_children.push(Self::wb_state_line(lang, state.branches_state));
        if let Some(error) = &state.branches_error {
            branch_children.push(self.wb_error_box(
                lang,
                WbQueryKind::Branches.label_key(),
                error,
                cx,
            ));
        }
        let branch_rows = state.branch_rows(lang);
        if branch_rows.is_empty() {
            branch_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "wb.branches.empty")),
            );
        }
        let mut branch_list = div().flex().flex_col().gap_1();
        for row in branch_rows {
            let id = row.branch_id;
            let key = format!("wb-branch-{}", id.to_hex());
            let handle = a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Row);
            let focus_for_click = handle.clone();
            let accessible = sanitize_display(&row.name);
            let mut item = div()
                .id(SharedString::from(key.clone()))
                .flex()
                .flex_col()
                .gap_1()
                .px_2()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(rgb(if row.is_selected { CYAN } else { LINE }))
                .bg(rgb(if row.is_selected { 0x0E2635 } else { PANEL }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    window.focus(&focus_for_click, cx);
                    this.world_browser_select_branch_action(id, cx);
                }))
                .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                    "{} {}{}",
                    if row.is_selected { "▸" } else { "·" },
                    row.name,
                    if row.is_current {
                        format!(" [{}]", tr(lang, "wb.branches.current"))
                    } else {
                        String::new()
                    }
                )))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(sanitize_display(&row.summary)),
                )
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                    "{}: {} · {}",
                    tr(lang, "wb.branches.id"),
                    row.id_short,
                    row.parent_line
                )));
            if let Some(line) = &row.fork_checkpoint_line {
                item = item.child(div().text_xs().text_color(rgb(MUTED)).child(line.clone()));
            }
            if let Some(line) = &row.head_checkpoint_line {
                item = item.child(div().text_xs().text_color(rgb(MUTED)).child(line.clone()));
            }
            let item = a11y_ui::a11y_style_control(
                item,
                &handle,
                &key,
                gpui::Role::ListBoxOption,
                accessible,
            )
            .aria_selected(row.is_selected);
            branch_list = branch_list.child(item);
        }
        branch_children.push(branch_list);
        branch_children.push(div().text_xs().text_color(rgb(CYAN)).child(format!(
            "{} · {}: {}",
            tr(lang, "wb.branches.fork_note"),
            tr(lang, "wb.replay.title"),
            {
                let replay = replay_availability(
                    None,
                    state.branches_view.as_ref().map(|view| &view.world),
                    lang,
                );
                format!(
                    "{} — {}",
                    tr(lang, "wb.replay.unavailable"),
                    sanitize_display(&replay.reason)
                )
            }
        )));
        let branches_card = Self::wb_card(tr(lang, "wb.branches.title"), branch_children)
            .border_color(rgb(if state.focus == WorldBrowserFocus::Branches {
                CYAN
            } else {
                LINE
            }));
        body = body.child(branches_card);

        // Catalog checkpoints card.
        let mut cp_children: Vec<Div> = Vec::new();
        cp_children.push(Self::wb_state_line(lang, state.catalog_state));
        if state.branch_filter.is_none() {
            cp_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(TEAL))
                    .child(format!("● {}", tr(lang, "wb.checkpoints.all_branches"))),
            );
        }
        if let Some(error) = &state.catalog_error {
            cp_children.push(self.wb_error_box(
                lang,
                WbQueryKind::CatalogSnapshot.label_key(),
                error,
                cx,
            ));
        }
        let catalog_rows = state.catalog_checkpoint_rows(lang);
        if catalog_rows.is_empty() && state.catalog_state == WbLoadState::Loaded {
            cp_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "wb.checkpoints.empty")),
            );
        }
        let mut cp_list = div().flex().flex_col().gap_1();
        for row in catalog_rows {
            let id = row.checkpoint_id;
            let key = format!("wb-checkpoint-{}", id.to_hex());
            let handle = a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Row);
            let focus_for_click = handle.clone();
            let accessible = format!("{} · {}", sanitize_display(&row.id_short), row.tick);
            let mut item = div()
                .id(SharedString::from(key.clone()))
                .flex()
                .flex_col()
                .gap_1()
                .px_2()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(rgb(if row.is_selected { CYAN } else { LINE }))
                .bg(rgb(if row.is_selected { 0x0E2635 } else { PANEL }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    window.focus(&focus_for_click, cx);
                    this.world_browser_select_checkpoint_action(id, cx);
                }))
                .child(div().text_xs().text_color(rgb(TEXT)).child(tr_fmt(
                    lang,
                    "wb.checkpoints.row",
                    &[
                        if row.is_selected { "▸" } else { "·" },
                        &row.id_short,
                        &row.branch_name,
                        &row.tick.to_string(),
                        &row.status_line,
                    ],
                )))
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                    "{}: {} · {}: {} · {}",
                    tr(lang, "wb.checkpoints.tags"),
                    sanitize_display(&row.tags_line),
                    tr(lang, "wb.checkpoints.reasons"),
                    sanitize_display(&row.reasons_line),
                    row.manifest_line
                )));
            if row.is_selected {
                item = item.child(div().text_xs().text_color(rgb(TEAL)).child(format!(
                    "{} {}",
                    "✓",
                    tr(lang, "wb.checkpoints.selected")
                )));
            }
            let item = a11y_ui::a11y_style_control(
                item,
                &handle,
                &key,
                gpui::Role::ListBoxOption,
                accessible,
            )
            .aria_selected(row.is_selected);
            cp_list = cp_list.child(item);
        }
        cp_children.push(cp_list);
        let protocol_rows = state.branch_protocol_checkpoint_rows(lang);
        let mut protocol_children: Vec<Div> =
            vec![Self::wb_state_line(lang, state.branch_checkpoints_state)];
        if let Some(error) = &state.branch_checkpoints_error {
            protocol_children.push(self.wb_error_box(
                lang,
                WbQueryKind::CheckpointList.label_key(),
                error,
                cx,
            ));
        }
        if protocol_rows.is_empty() {
            protocol_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "wb.checkpoints.protocol_empty")),
            );
        }
        let mut protocol_list = div().flex().flex_col().gap_1();
        for row in protocol_rows {
            let id = row.checkpoint_id;
            let key = format!("wb-protocol-checkpoint-{}", id.to_hex());
            let handle = a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Row);
            let focus_for_click = handle.clone();
            let accessible = format!("{} · {}", sanitize_display(&row.summary), row.tick);
            let item = div()
                .id(SharedString::from(key.clone()))
                .px_2()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(rgb(if row.is_selected { CYAN } else { LINE }))
                .bg(rgb(PANEL))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    window.focus(&focus_for_click, cx);
                    this.world_browser_select_checkpoint_action(id, cx);
                }))
                .child(div().text_xs().text_color(rgb(TEXT)).child(row.summary))
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                    "GetCheckpoints (0x1006) · label={} · tick={}",
                    row.label, row.tick
                )));
            let item = a11y_ui::a11y_style_control(
                item,
                &handle,
                &key,
                gpui::Role::ListBoxOption,
                accessible,
            )
            .aria_selected(row.is_selected);
            protocol_list = protocol_list.child(item);
        }
        protocol_children.push(protocol_list);
        let cp_card = Self::wb_card(tr(lang, "wb.checkpoints.title"), cp_children)
            .border_color(rgb(if state.focus == WorldBrowserFocus::Checkpoints {
                CYAN
            } else {
                LINE
            }))
            .child(
                div()
                    .mt_1()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "wb.checkpoints.protocol_title")),
            )
            .child(div().flex().flex_col().gap_1().children(protocol_children));
        body = body.child(cp_card);

        // Checkpoint detail + replay card.
        let detail = state.checkpoint_detail_view(lang);
        let mut detail_children: Vec<Div> = Vec::new();
        if !detail.has_selection {
            detail_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(detail.title.clone()),
            );
        } else {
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
                    .text_color(rgb(MUTED))
                    .child(sanitize_display(&detail.protocol_state_line)),
            );
            if let Some(error) = &state.checkpoint_detail_error {
                detail_children.push(self.wb_error_box(
                    lang,
                    WbQueryKind::CheckpointDetail.label_key(),
                    error,
                    cx,
                ));
            }
            detail_children.push(div().text_xs().text_color(rgb(CYAN)).child(format!(
                "{}: {}",
                tr(lang, "wb.detail.branches_forked"),
                if detail.derived_branches.is_empty() {
                    tr(lang, "wb.branches.none")
                } else {
                    detail.derived_branches.join(", ")
                }
            )));
        }
        detail_children.push(div().text_xs().text_color(rgb(CYAN)).child(format!(
            "{}: {} ({})",
            tr(lang, "wb.replay.title"),
            if detail.replay.available {
                tr(lang, "wb.replay.available")
            } else {
                tr(lang, "wb.replay.unavailable")
            },
            sanitize_display(&detail.replay.reason)
        )));
        for line in &detail.replay.compatibility_lines {
            detail_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(sanitize_display(line)),
            );
        }
        body = body.child(Self::wb_card(tr(lang, "wb.detail.title"), detail_children));

        // Usage / dedup / physical bytes card.
        let usage = state.usage_view(lang);
        let mut usage_children: Vec<Div> = vec![
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(sanitize_display(&usage.state_line)),
        ];
        if usage.available {
            usage_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT))
                    .child(format!("{} {}", usage.pressure_glyph, usage.pressure_label)),
            );
            for line in &usage.lines {
                usage_children.push(Self::wb_detail_line(line));
            }
            for issue in &usage.catalog_issues {
                usage_children.push(
                    div()
                        .text_xs()
                        .text_color(rgb(AMBER))
                        .child(format!("⚠ {}", issue)),
                );
            }
        }
        body = body.child(Self::wb_card(tr(lang, "wb.usage.title"), usage_children));

        // Verify card.
        let verify = state.verify_view(lang);
        let mut verify_children: Vec<Div> = Vec::new();
        verify_children.push(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(Self::compact_button(
                    "wb-verify-quick",
                    tr(lang, "wb.verify.quick"),
                    state.verify_state == WbLoadState::Loading,
                    CYAN,
                    cx,
                    |this, _window, cx| this.world_browser_verify_action(false, cx),
                ))
                .child(Self::compact_button(
                    "wb-verify-full",
                    tr(lang, "wb.verify.full"),
                    false,
                    CYAN,
                    cx,
                    |this, _window, cx| this.world_browser_verify_action(true, cx),
                )),
        );
        verify_children.push(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(sanitize_display(&verify.state_line)),
        );
        for line in &verify.summary_lines {
            verify_children.push(Self::wb_detail_line(line));
        }
        if let Some(error) = &state.verify_error {
            verify_children.push(self.wb_error_box(
                lang,
                WbQueryKind::VerifyQuick.label_key(),
                error,
                cx,
            ));
        }
        for issue in &verify.issues {
            verify_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(sanitize_display(issue)),
            );
        }
        let verify_card = Self::wb_card(tr(lang, "wb.verify.title"), verify_children).border_color(
            rgb(if state.focus == WorldBrowserFocus::Diagnostics {
                CYAN
            } else {
                LINE
            }),
        );
        body = body.child(verify_card);
        body
    }
}

//! GPUI rendering and desktop wiring for the World Browser / Timeline
//! branches / Lineage Explorer & Species overlay (VIT-71). Transport requests
//! go through `SimBridge`; all state transitions live in
//! [`crate::world_browser`].

use super::*;

use crate::i18n::{Language, sanitize_display, tr};
use crate::sim_bridge::{CheckpointSupport, V2BridgeError};
use crate::timeline::replay_availability;
use crate::world_browser::{
    DetailLine, LineageEdgeKind, WB_ANALYTICS_MAX_SAMPLES, WB_BRANCH_PAGE_LIMIT,
    WB_CHECKPOINT_PAGE_LIMIT, WB_LINEAGE_PAGE_LIMIT, WB_ORGANISM_PAGE_LIMIT, WbLoadState,
    WbQueryKind, WorldBrowserFocus, WorldBrowserTab, collision_policy_label, format_wb_error,
    head_policy_label,
};
use vitagene_protocol::{BranchId, CheckpointId};

impl VitageneDesktop {
    pub(super) fn open_world_browser(&mut self, cx: &mut Context<Self>) {
        if self.ui.overlay == Overlay::WorldBrowser {
            self.ui.close_overlay();
            cx.notify();
            return;
        }
        self.world_browser_sync_context();
        self.ui.open_overlay(Overlay::WorldBrowser);
        let _ = self.world_browser.take_refresh_needed();
        self.world_browser_request_all();
        cx.notify();
    }

    pub(super) fn world_browser_sync_context(&mut self) {
        let status = self.bridge.status();
        self.world_browser.observe_context(
            status.world_id,
            status.branch_id,
            status.world_epoch,
            status.tick,
            status.revision,
            status.state,
            status.checkpoint_support.clone(),
        );
    }

    fn world_browser_snapshot(&self) -> Option<SnapshotRefV1> {
        if let Some(frame) = self.frames.current_frame.as_ref() {
            return Some(SnapshotRefV1 {
                world_epoch: frame.world_epoch,
                branch_id: frame.branch_id,
                tick: frame.tick,
                revision: frame.revision,
                snapshot_token: None,
            });
        }
        let status = self.bridge.status();
        Some(SnapshotRefV1 {
            world_epoch: status.world_epoch?,
            branch_id: status.branch_id?,
            tick: status.tick,
            revision: status.revision,
            snapshot_token: None,
        })
    }

    pub(super) fn world_browser_has_pending_work(&self) -> bool {
        self.world_browser.has_pending_requests()
            || (self.ui.overlay == Overlay::WorldBrowser && self.world_browser.needs_attention())
    }

    pub(super) fn world_browser_drive(&mut self) {
        self.world_browser_sync_context();
        if self.ui.overlay != Overlay::WorldBrowser {
            return;
        }
        let waiting_snapshot =
            self.world_browser.waiting_for_snapshot && self.world_browser_snapshot().is_some();
        if self.world_browser.take_refresh_needed() || waiting_snapshot {
            self.world_browser_request_all();
        }
        self.world_browser_maybe_request_organism();
    }

    pub(super) fn world_browser_request_all(&mut self) {
        self.world_browser_sync_context();
        let _ = self.world_browser.take_refresh_needed();
        let Some(snapshot) = self.world_browser_snapshot() else {
            self.world_browser.mark_waiting_for_snapshot();
            self.poll_requested = true;
            return;
        };
        self.world_browser.clear_waiting_for_snapshot();
        match self
            .bridge
            .v2_query_branches(snapshot.clone(), WB_BRANCH_PAGE_LIMIT, None)
        {
            Ok(request_id) => {
                self.world_browser
                    .mark_request(WbQueryKind::Branches, request_id);
                self.poll_requested = true;
            }
            Err(error) => self
                .world_browser
                .on_send_error(WbQueryKind::Branches, error),
        }
        match self.bridge.v2_query_lineage(
            snapshot.clone(),
            None,
            true,
            WB_LINEAGE_PAGE_LIMIT,
            None,
        ) {
            Ok(request_id) => {
                self.world_browser
                    .mark_request(WbQueryKind::Lineage, request_id);
                self.poll_requested = true;
            }
            Err(error) => self
                .world_browser
                .on_send_error(WbQueryKind::Lineage, error),
        }
        match self.bridge.v2_query_analytics(
            snapshot.clone(),
            0,
            snapshot.tick,
            WB_ANALYTICS_MAX_SAMPLES,
        ) {
            Ok(request_id) => {
                self.world_browser
                    .mark_request(WbQueryKind::Analytics, request_id);
                self.poll_requested = true;
            }
            Err(error) => self
                .world_browser
                .on_send_error(WbQueryKind::Analytics, error),
        }
        match self.bridge.world_catalog_snapshot() {
            Ok(request_id) => {
                self.world_browser
                    .mark_request(WbQueryKind::CatalogSnapshot, request_id);
                self.poll_requested = true;
            }
            Err(error) => self
                .world_browser
                .on_send_error(WbQueryKind::CatalogSnapshot, error),
        }
        let branch = self
            .world_browser
            .selected_branch
            .or(Some(snapshot.branch_id));
        if let Some(branch) = branch {
            self.world_browser_request_checkpoint_list(branch, false);
        }
    }

    fn world_browser_request_checkpoint_list(&mut self, branch_id: BranchId, append: bool) {
        if append
            && (self.world_browser.branch_checkpoints_loading_more
                || self.world_browser.branch_checkpoints_request.is_some())
        {
            return;
        }
        let cursor = if append {
            match self.world_browser.branch_checkpoints_next_cursor.clone() {
                Some(cursor) => Some(cursor),
                None => return,
            }
        } else {
            None
        };
        match self
            .bridge
            .get_checkpoints(branch_id, WB_CHECKPOINT_PAGE_LIMIT, cursor)
        {
            Ok(request_id) => {
                let kind = if append {
                    WbQueryKind::CheckpointListMore
                } else {
                    WbQueryKind::CheckpointList
                };
                self.world_browser.mark_request(kind, request_id);
                self.poll_requested = true;
            }
            Err(error) => {
                let kind = if append {
                    WbQueryKind::CheckpointListMore
                } else {
                    WbQueryKind::CheckpointList
                };
                self.world_browser
                    .on_send_error(kind, V2BridgeError::Sim(error));
            }
        }
    }

    fn world_browser_request_checkpoint_detail(&mut self, checkpoint_id: CheckpointId) {
        match self.bridge.get_checkpoint(checkpoint_id) {
            Ok(request_id) => {
                self.world_browser
                    .mark_request(WbQueryKind::CheckpointDetail, request_id);
                self.poll_requested = true;
            }
            Err(error) => self
                .world_browser
                .on_send_error(WbQueryKind::CheckpointDetail, V2BridgeError::Sim(error)),
        }
    }

    fn world_browser_maybe_request_organism(&mut self) {
        if self.world_browser.organism_request.is_some() {
            return;
        }
        let Some(node_id) = self.world_browser.selected_node else {
            return;
        };
        let Some((_, cell_id)) = self.world_browser.selected_node_cell() else {
            return;
        };
        if self.world_browser.organism_anchor == Some((node_id, cell_id)) {
            return;
        }
        let Some(snapshot) = self.world_browser_snapshot() else {
            return;
        };
        match self
            .bridge
            .v2_query_organism(snapshot, cell_id, WB_ORGANISM_PAGE_LIMIT, None)
        {
            Ok(request_id) => {
                self.world_browser.organism_anchor = Some((node_id, cell_id));
                self.world_browser
                    .mark_request(WbQueryKind::Organism, request_id);
                self.poll_requested = true;
            }
            Err(error) => {
                self.world_browser.organism_anchor = Some((node_id, cell_id));
                self.world_browser
                    .on_send_error(WbQueryKind::Organism, error);
            }
        }
    }

    pub(super) fn world_browser_refresh_action(&mut self, cx: &mut Context<Self>) {
        self.world_browser_refresh_only();
        cx.notify();
    }

    fn world_browser_refresh_only(&mut self) {
        self.world_browser_sync_context();
        if self.world_browser.is_available() {
            self.world_browser.request_refresh();
        }
        self.world_browser_request_all();
    }

    pub(super) fn world_browser_load_more_lineage_action(&mut self, cx: &mut Context<Self>) {
        if self.world_browser.lineage_loading_more || self.world_browser.lineage_request.is_some() {
            return;
        }
        let Some(snapshot) = self.world_browser.lineage_snapshot.clone() else {
            return;
        };
        let Some(cursor) = self.world_browser.lineage_next_cursor.clone() else {
            return;
        };
        match self.bridge.v2_query_lineage(
            snapshot,
            None,
            true,
            WB_LINEAGE_PAGE_LIMIT,
            Some(cursor),
        ) {
            Ok(request_id) => {
                self.world_browser
                    .mark_request(WbQueryKind::LineageMore, request_id);
                self.poll_requested = true;
            }
            Err(error) => self
                .world_browser
                .on_send_error(WbQueryKind::LineageMore, error),
        }
        cx.notify();
    }

    pub(super) fn world_browser_load_more_checkpoints_action(&mut self, cx: &mut Context<Self>) {
        if self.world_browser.branch_checkpoints_next_cursor.is_none() {
            return;
        }
        let branch = self
            .world_browser
            .selected_branch
            .or(self.world_browser.active_branch);
        if let Some(branch) = branch {
            self.world_browser_request_checkpoint_list(branch, true);
        }
        cx.notify();
    }

    pub(super) fn world_browser_select_branch_action(
        &mut self,
        branch_id: BranchId,
        cx: &mut Context<Self>,
    ) {
        self.world_browser.selected_branch = Some(branch_id);
        self.world_browser.branch_filter = Some(branch_id);
        self.world_browser_request_checkpoint_list(branch_id, false);
        cx.notify();
    }

    pub(super) fn world_browser_select_all_branches_action(&mut self, cx: &mut Context<Self>) {
        self.world_browser.select_all_branches();
        cx.notify();
    }

    pub(super) fn world_browser_select_checkpoint_action(
        &mut self,
        checkpoint_id: CheckpointId,
        cx: &mut Context<Self>,
    ) {
        self.world_browser.selected_checkpoint = Some(checkpoint_id);
        self.world_browser_request_checkpoint_detail(checkpoint_id);
        cx.notify();
    }

    pub(super) fn world_browser_select_node_action(
        &mut self,
        node_id: u64,
        cx: &mut Context<Self>,
    ) {
        if self.world_browser.selected_node != Some(node_id) {
            self.world_browser.selected_node = Some(node_id);
            self.world_browser.organism_view = None;
            self.world_browser.organism_anchor = None;
            self.world_browser.organism_state = WbLoadState::Idle;
            self.world_browser.organism_error = None;
        }
        self.world_browser_maybe_request_organism();
        cx.notify();
    }

    pub(super) fn world_browser_select_cluster_action(
        &mut self,
        cluster_id: u64,
        cx: &mut Context<Self>,
    ) {
        self.world_browser.selected_cluster_id = Some(cluster_id);
        cx.notify();
    }

    pub(super) fn world_browser_request_organism_action(&mut self, cx: &mut Context<Self>) {
        if let Some(node_id) = self.world_browser.selected_node {
            self.world_browser.organism_anchor = None;
            let _ = node_id;
        }
        self.world_browser_maybe_request_organism();
        cx.notify();
    }

    pub(super) fn world_browser_verify_action(&mut self, full: bool, cx: &mut Context<Self>) {
        let kind = if full {
            WbQueryKind::VerifyFull
        } else {
            WbQueryKind::VerifyQuick
        };
        match self.bridge.world_verify(full) {
            Ok(request_id) => {
                self.world_browser.mark_request(kind, request_id);
                self.poll_requested = true;
            }
            Err(error) => self.world_browser.on_send_error(kind, error),
        }
        cx.notify();
    }

    pub(super) fn world_browser_preview_import_action(&mut self, cx: &mut Context<Self>) {
        let path = self.world_browser.import_path.clone();
        match self.bridge.world_preview_vgs_import(
            path,
            self.world_browser.import_collision_policy,
            self.world_browser.import_head_policy,
        ) {
            Ok(request_id) => {
                self.world_browser
                    .mark_request(WbQueryKind::VgsImportPreview, request_id);
                self.poll_requested = true;
            }
            Err(error) => self
                .world_browser
                .on_send_error(WbQueryKind::VgsImportPreview, error),
        }
        cx.notify();
    }

    pub(super) fn world_browser_preview_export_action(&mut self, cx: &mut Context<Self>) {
        let Some(checkpoint_id) = self.world_browser.selected_checkpoint else {
            return;
        };
        let path = self.world_browser.export_path.clone();
        match self
            .bridge
            .world_preview_vgs_export(vec![checkpoint_id], path)
        {
            Ok(request_id) => {
                self.world_browser
                    .mark_request(WbQueryKind::VgsExportPreview, request_id);
                self.poll_requested = true;
            }
            Err(error) => self
                .world_browser
                .on_send_error(WbQueryKind::VgsExportPreview, error),
        }
        cx.notify();
    }

    pub(super) fn world_browser_cycle_import_policy_action(
        &mut self,
        forward: bool,
        cx: &mut Context<Self>,
    ) {
        self.world_browser.cycle_collision_policy(forward);
        cx.notify();
    }

    pub(super) fn world_browser_cycle_head_policy_action(&mut self, cx: &mut Context<Self>) {
        self.world_browser.cycle_head_policy(true);
        cx.notify();
    }

    pub(super) fn handle_world_browser_query_reply(&mut self, reply: &QueryReply) -> bool {
        if self.world_browser.is_pending_v1(reply.request_id) {
            self.world_browser
                .on_query_reply(reply.request_id, reply.result.clone());
            self.poll_requested = true;
            return true;
        }
        false
    }

    // ------------------------------------------------------------------
    // Keyboard handling inside the overlay
    // ------------------------------------------------------------------
    pub(super) fn world_browser_handle_key(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        let modifiers = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            self.close_overlay(cx);
            return;
        }
        if key == "tab" {
            self.world_browser.focus = self.world_browser.focus.cycle(!modifiers.shift);
            cx.notify();
            return;
        }
        if key == "f5" {
            self.world_browser_refresh_action(cx);
            return;
        }
        let text = event.keystroke.key_char.as_deref().unwrap_or(key);
        match self.world_browser.focus {
            WorldBrowserFocus::ImportPath => {
                match key {
                    "enter" => self.world_browser_preview_import_action(cx),
                    "backspace" => {
                        self.world_browser.import_path_backspace();
                        cx.notify();
                    }
                    "space" => {
                        if !event.is_held {
                            self.world_browser.import_path_push(' ');
                            cx.notify();
                        }
                    }
                    _ => {
                        if !event.is_held
                            && !modifiers.control
                            && text.chars().count() == 1
                            && let Some(ch) = text.chars().next()
                        {
                            self.world_browser.import_path_push(ch);
                            cx.notify();
                        }
                    }
                }
                return;
            }
            WorldBrowserFocus::ExportPath => {
                match key {
                    "enter" => self.world_browser_preview_export_action(cx),
                    "backspace" => {
                        self.world_browser.export_path_backspace();
                        cx.notify();
                    }
                    "space" => {
                        if !event.is_held {
                            self.world_browser.export_path_push(' ');
                            cx.notify();
                        }
                    }
                    _ => {
                        if !event.is_held
                            && !modifiers.control
                            && text.chars().count() == 1
                            && let Some(ch) = text.chars().next()
                        {
                            self.world_browser.export_path_push(ch);
                            cx.notify();
                        }
                    }
                }
                return;
            }
            _ => {}
        }
        if matches!(key, "1" | "2" | "3" | "4") {
            let index = key.parse::<usize>().unwrap_or(1).saturating_sub(1);
            if let Some(tab) = WorldBrowserTab::ALL.get(index).copied() {
                self.world_browser.tab = tab;
                cx.notify();
            }
            return;
        }
        match self.world_browser.focus {
            WorldBrowserFocus::Tabs => match key {
                "left" | "up" => {
                    let next = self.world_browser.tab.prev();
                    self.world_browser.tab = next;
                    cx.notify();
                }
                "right" | "down" => {
                    let next = self.world_browser.tab.next();
                    self.world_browser.tab = next;
                    cx.notify();
                }
                _ => {}
            },
            WorldBrowserFocus::Branches => match key {
                "up" | "left" => {
                    if let Some(branch) = self.world_browser.select_relative_branch(-1) {
                        self.world_browser_request_checkpoint_list(branch, false);
                    }
                    cx.notify();
                }
                "down" | "right" => {
                    if let Some(branch) = self.world_browser.select_relative_branch(1) {
                        self.world_browser_request_checkpoint_list(branch, false);
                    }
                    cx.notify();
                }
                "0" => self.world_browser_select_all_branches_action(cx),
                "enter" => {
                    if let Some(branch) = self.world_browser.selected_branch {
                        self.world_browser_request_checkpoint_list(branch, false);
                    }
                    cx.notify();
                }
                _ => {}
            },
            WorldBrowserFocus::Checkpoints => match key {
                "up" | "left" => {
                    if let Some(id) = self.world_browser.select_relative_catalog_checkpoint(-1) {
                        self.world_browser_request_checkpoint_detail(id);
                    }
                    cx.notify();
                }
                "down" | "right" => {
                    if let Some(id) = self.world_browser.select_relative_catalog_checkpoint(1) {
                        self.world_browser_request_checkpoint_detail(id);
                    }
                    cx.notify();
                }
                "enter" => {
                    if let Some(id) = self.world_browser.selected_checkpoint {
                        self.world_browser_request_checkpoint_detail(id);
                    }
                    cx.notify();
                }
                "m" => self.world_browser_load_more_checkpoints_action(cx),
                _ => {}
            },
            WorldBrowserFocus::Diagnostics => match key {
                "q" => self.world_browser_verify_action(false, cx),
                "f" => self.world_browser_verify_action(true, cx),
                _ => {}
            },
            WorldBrowserFocus::LineageDag => match key {
                "up" | "left" => {
                    if let Some(id) = self.world_browser.select_relative_node(-1) {
                        let _ = id;
                        self.world_browser_maybe_request_organism();
                    }
                    cx.notify();
                }
                "down" | "right" => {
                    if let Some(id) = self.world_browser.select_relative_node(1) {
                        let _ = id;
                        self.world_browser_maybe_request_organism();
                    }
                    cx.notify();
                }
                "enter" => self.world_browser_load_more_lineage_action(cx),
                "o" => self.world_browser_request_organism_action(cx),
                _ => {}
            },
            WorldBrowserFocus::LineageDetails => match key {
                "o" | "enter" => self.world_browser_request_organism_action(cx),
                "m" => self.world_browser_load_more_lineage_action(cx),
                _ => {}
            },
            WorldBrowserFocus::Species => match key {
                "up" | "left" => {
                    if let Some(id) = self.world_browser.select_relative_cluster(-1) {
                        self.world_browser_select_cluster_action(id, cx);
                    }
                }
                "down" | "right" => {
                    if let Some(id) = self.world_browser.select_relative_cluster(1) {
                        self.world_browser_select_cluster_action(id, cx);
                    }
                }
                _ => {}
            },
            WorldBrowserFocus::ImportPolicy => match key {
                "left" | "right" => {
                    self.world_browser.cycle_collision_policy(key == "right");
                    cx.notify();
                }
                "h" => {
                    self.world_browser.cycle_head_policy(true);
                    cx.notify();
                }
                "enter" => self.world_browser_preview_import_action(cx),
                _ => {}
            },
            WorldBrowserFocus::ImportPath | WorldBrowserFocus::ExportPath => {}
        }
    }

    // ------------------------------------------------------------------
    // Rendering helpers
    // ------------------------------------------------------------------
    fn wb_focus_border(&self, focus: WorldBrowserFocus) -> u32 {
        if self.world_browser.focus == focus {
            CYAN
        } else {
            LINE
        }
    }

    fn wb_state_line(lang: Language, state: WbLoadState) -> Div {
        div().text_xs().text_color(rgb(MUTED)).child(format!(
            "{} {}",
            state.glyph(),
            tr(lang, state.label_key())
        ))
    }

    fn wb_error_box(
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

    fn wb_card(title: impl Into<SharedString>, children: Vec<Div>) -> Div {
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

    fn wb_detail_line(line: &DetailLine) -> Div {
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

    fn wb_notice_box(notices: &[String]) -> Div {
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
    fn wb_catalog_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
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
                    format!("{}x{} chunks", world.width_chunks, world.height_chunks),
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
            let mut item = div()
                .id(SharedString::from(format!("wb-branch-{}", id.to_hex())))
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
                    window.focus(&this.focus_handle, cx);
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
            let mut item = div()
                .id(SharedString::from(format!("wb-checkpoint-{}", id.to_hex())))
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
                    window.focus(&this.focus_handle, cx);
                    this.world_browser_select_checkpoint_action(id, cx);
                }))
                .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                    "{} {} · {} · tick {} · {}",
                    if row.is_selected { "▸" } else { "·" },
                    row.id_short,
                    row.branch_name,
                    row.tick,
                    row.status_line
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
            protocol_list = protocol_list.child(
                div()
                    .id(SharedString::from(format!(
                        "wb-protocol-checkpoint-{}",
                        id.to_hex()
                    )))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if row.is_selected { CYAN } else { LINE }))
                    .bg(rgb(PANEL))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        window.focus(&this.focus_handle, cx);
                        this.world_browser_select_checkpoint_action(id, cx);
                    }))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(row.summary))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "GetCheckpoints (0x1006) · label={} · tick={}",
                        row.label, row.tick
                    ))),
            );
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

    // ------------------------------------------------------------------
    // Lineage tab
    // ------------------------------------------------------------------
    fn wb_lineage_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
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
                let mut row = div()
                    .id(SharedString::from(format!("wb-lineage-node-{id}")))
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
                        window.focus(&this.focus_handle, cx);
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
    fn wb_species_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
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
                cluster_list = cluster_list.child(
                    div()
                        .id(SharedString::from(format!("wb-cluster-{id}")))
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
                            window.focus(&this.focus_handle, cx);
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
                                ))),
                );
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

    // ------------------------------------------------------------------
    // Transfer tab (staged VGS preview, apply unavailable)
    // ------------------------------------------------------------------
    fn wb_transfer_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let state = &self.world_browser;
        let mut body = div().flex().flex_col().gap_2();
        body = body.child(Self::wb_notice_box(&[
            tr(lang, "wb.transfer.preview_only"),
            tr(lang, "wb.transfer.apply_unavailable"),
        ]));

        // Import preview card.
        let mut import_children: Vec<Div> = Vec::new();
        let import_input = div()
            .flex()
            .items_center()
            .gap_2()
            .p_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(self.wb_focus_border(WorldBrowserFocus::ImportPath)))
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "wb.transfer.import_path")),
            )
            .child(
                div()
                    .min_w(px(0.0))
                    .flex_1()
                    .text_xs()
                    .text_color(rgb(TEXT))
                    .child(if state.import_path.is_empty() {
                        tr(lang, "wb.transfer.import_path_placeholder")
                    } else {
                        sanitize_display(&state.import_path)
                    }),
            );
        import_children.push(import_input);
        let policy_box = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .p_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(self.wb_focus_border(WorldBrowserFocus::ImportPolicy)))
            .child(Self::compact_button(
                "wb-import-cycle-collision",
                format!(
                    "{}: {}",
                    tr(lang, "wb.transfer.collision_policy"),
                    collision_policy_label(lang, state.import_collision_policy)
                ),
                false,
                CYAN,
                cx,
                |this, _window, cx| this.world_browser_cycle_import_policy_action(true, cx),
            ))
            .child(Self::compact_button(
                "wb-import-cycle-head",
                format!(
                    "{}: {}",
                    tr(lang, "wb.transfer.head_policy"),
                    head_policy_label(lang, state.import_head_policy)
                ),
                false,
                CYAN,
                cx,
                |this, _window, cx| this.world_browser_cycle_head_policy_action(cx),
            ))
            .child(Self::compact_button(
                "wb-import-preview",
                tr(lang, "wb.transfer.import_preview"),
                false,
                TEAL,
                cx,
                |this, _window, cx| this.world_browser_preview_import_action(cx),
            ));
        import_children.push(policy_box);
        import_children.push(Self::wb_state_line(lang, state.import_preview_state));
        if let Some(error) = &state.import_preview_error {
            import_children.push(self.wb_error_box(
                lang,
                WbQueryKind::VgsImportPreview.label_key(),
                error,
                cx,
            ));
        }
        let import_view = state.import_preview_view(lang);
        for line in &import_view.lines {
            import_children.push(Self::wb_detail_line(line));
        }
        for issue in &import_view.issues {
            import_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(sanitize_display(issue)),
            );
        }
        import_children.push(div().text_xs().text_color(rgb(AMBER)).child(
            if import_view.has_preview && !import_view.apply_available {
                tr(lang, "wb.transfer.apply_unavailable_detail")
            } else {
                tr(lang, "wb.transfer.import_hint")
            },
        ));
        body = body.child(Self::wb_card(
            tr(lang, "wb.transfer.import_title"),
            import_children,
        ));

        // Export preview card.
        let mut export_children: Vec<Div> = Vec::new();
        let export_input = div()
            .flex()
            .items_center()
            .gap_2()
            .p_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(self.wb_focus_border(WorldBrowserFocus::ExportPath)))
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "wb.transfer.export_path")),
            )
            .child(
                div()
                    .min_w(px(0.0))
                    .flex_1()
                    .text_xs()
                    .text_color(rgb(TEXT))
                    .child(if state.export_path.is_empty() {
                        tr(lang, "wb.transfer.export_path_placeholder")
                    } else {
                        sanitize_display(&state.export_path)
                    }),
            );
        export_children.push(export_input);
        let selected_cp_line = match state.selected_checkpoint {
            Some(id) => format!(
                "{}: {}…",
                tr(lang, "wb.transfer.export_root"),
                short_hex(&id.to_hex(), 16)
            ),
            None => tr(lang, "wb.transfer.export_select_checkpoint"),
        };
        export_children.push(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(selected_cp_line),
        );
        export_children.push(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(Self::compact_button(
                    "wb-export-preview",
                    tr(lang, "wb.transfer.export_preview"),
                    false,
                    TEAL,
                    cx,
                    |this, _window, cx| this.world_browser_preview_export_action(cx),
                )),
        );
        export_children.push(Self::wb_state_line(lang, state.export_preview_state));
        if let Some(error) = &state.export_preview_error {
            export_children.push(self.wb_error_box(
                lang,
                WbQueryKind::VgsExportPreview.label_key(),
                error,
                cx,
            ));
        }
        let export_view = state.export_preview_view(lang);
        for line in &export_view.lines {
            export_children.push(Self::wb_detail_line(line));
        }
        for issue in &export_view.issues {
            export_children.push(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(sanitize_display(issue)),
            );
        }
        export_children.push(div().text_xs().text_color(rgb(AMBER)).child(
            if export_view.has_preview && !export_view.apply_available {
                tr(lang, "wb.transfer.apply_unavailable_detail")
            } else {
                tr(lang, "wb.transfer.export_hint")
            },
        ));
        body = body.child(Self::wb_card(
            tr(lang, "wb.transfer.export_title"),
            export_children,
        ));
        body
    }

    pub(super) fn world_browser_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let state = &self.world_browser;
        let status = self.bridge.status();
        let context_line = format!(
            "world={} · branch={} · epoch={} · tick {} · rev {} · state={}",
            state
                .active_world
                .map(|id| format!("{}…", short_hex(&id.to_hex(), 12)))
                .unwrap_or_else(|| "—".to_owned()),
            state
                .active_branch
                .map(|id| format!("{}…", short_hex(&id.to_hex(), 12)))
                .unwrap_or_else(|| "—".to_owned()),
            state
                .active_epoch
                .map(|epoch| epoch.to_string())
                .unwrap_or_else(|| "—".to_owned()),
            status.tick,
            status.revision,
            status.state_label(),
        );
        let tabs = WorldBrowserTab::ALL
            .into_iter()
            .map(|tab| {
                let active = state.tab == tab;
                Self::compact_button(
                    match tab {
                        WorldBrowserTab::Catalog => "wb-tab-catalog",
                        WorldBrowserTab::Lineage => "wb-tab-lineage",
                        WorldBrowserTab::Species => "wb-tab-species",
                        WorldBrowserTab::Transfer => "wb-tab-transfer",
                    },
                    format!(
                        "{} {} · {}",
                        if active { "▸" } else { "·" },
                        tr(lang, tab.label_key()),
                        tab.index() + 1
                    ),
                    active,
                    CYAN,
                    cx,
                    move |this, _window, cx| {
                        this.world_browser.tab = tab;
                        cx.notify();
                    },
                )
            })
            .collect::<Vec<_>>();
        let content = match state.tab {
            WorldBrowserTab::Catalog => self.wb_catalog_section(lang, cx),
            WorldBrowserTab::Lineage => self.wb_lineage_section(lang, cx),
            WorldBrowserTab::Species => self.wb_species_section(lang, cx),
            WorldBrowserTab::Transfer => self.wb_transfer_section(lang, cx),
        };
        let card = div()
            .id("world-browser-overlay")
            .w(relative(0.92))
            .max_w(scaled_rem(1480.0))
            .max_h(scaled_rem(920.0))
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .overflow_y_scroll()
            .rounded_md()
            .border_2()
            .border_color(rgb(CYAN))
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(CYAN))
                                    .child(tr(lang, "wb.title")),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(tr(lang, "wb.subtitle")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(Self::compact_button(
                                "wb-refresh",
                                tr(lang, "wb.refresh"),
                                false,
                                CYAN,
                                cx,
                                |this, _window, cx| this.world_browser_refresh_action(cx),
                            ))
                            .child(Self::compact_button(
                                "wb-close",
                                tr(lang, "common.close"),
                                false,
                                AMBER,
                                cx,
                                |this, _window, cx| this.close_overlay(cx),
                            )),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(sanitize_display(&context_line)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "wb.protocol_badge")),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .children(tabs),
            )
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "◎ {} · {}",
                tr(lang, state.focus.label_key()),
                tr(lang, "wb.hint")
            )))
            .child(content);
        Self::modal_backdrop(cx, card, |this, cx| this.close_overlay(cx))
    }
}

#[allow(unused_imports)]
use super::*;

impl VitageneDesktop {
    pub(crate) fn open_world_browser(&mut self, cx: &mut Context<Self>) {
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

    pub(crate) fn world_browser_sync_context(&mut self) {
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

    pub(super) fn world_browser_snapshot(&self) -> Option<SnapshotRefV1> {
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

    pub(crate) fn world_browser_has_pending_work(&self) -> bool {
        self.world_browser.has_pending_requests()
            || (self.ui.overlay == Overlay::WorldBrowser && self.world_browser.needs_attention())
    }

    pub(crate) fn world_browser_drive(&mut self) {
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

    pub(crate) fn world_browser_request_all(&mut self) {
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

    pub(super) fn world_browser_request_checkpoint_list(
        &mut self,
        branch_id: BranchId,
        append: bool,
    ) {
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

    pub(super) fn world_browser_request_checkpoint_detail(&mut self, checkpoint_id: CheckpointId) {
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

    pub(super) fn world_browser_maybe_request_organism(&mut self) {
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

    pub(crate) fn world_browser_refresh_action(&mut self, cx: &mut Context<Self>) {
        self.world_browser_refresh_only();
        cx.notify();
    }

    pub(super) fn world_browser_refresh_only(&mut self) {
        self.world_browser_sync_context();
        if self.world_browser.is_available() {
            self.world_browser.request_refresh();
        }
        self.world_browser_request_all();
    }

    pub(crate) fn world_browser_load_more_lineage_action(&mut self, cx: &mut Context<Self>) {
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

    pub(crate) fn world_browser_load_more_checkpoints_action(&mut self, cx: &mut Context<Self>) {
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

    pub(crate) fn world_browser_select_branch_action(
        &mut self,
        branch_id: BranchId,
        cx: &mut Context<Self>,
    ) {
        self.world_browser.selected_branch = Some(branch_id);
        self.world_browser.branch_filter = Some(branch_id);
        self.world_browser_request_checkpoint_list(branch_id, false);
        cx.notify();
    }

    pub(crate) fn world_browser_select_all_branches_action(&mut self, cx: &mut Context<Self>) {
        self.world_browser.select_all_branches();
        cx.notify();
    }

    pub(crate) fn world_browser_select_checkpoint_action(
        &mut self,
        checkpoint_id: CheckpointId,
        cx: &mut Context<Self>,
    ) {
        self.world_browser.selected_checkpoint = Some(checkpoint_id);
        self.world_browser_request_checkpoint_detail(checkpoint_id);
        cx.notify();
    }

    pub(crate) fn world_browser_select_node_action(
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

    pub(crate) fn world_browser_select_cluster_action(
        &mut self,
        cluster_id: u64,
        cx: &mut Context<Self>,
    ) {
        self.world_browser.selected_cluster_id = Some(cluster_id);
        cx.notify();
    }

    pub(crate) fn world_browser_request_organism_action(&mut self, cx: &mut Context<Self>) {
        if let Some(node_id) = self.world_browser.selected_node {
            self.world_browser.organism_anchor = None;
            let _ = node_id;
        }
        self.world_browser_maybe_request_organism();
        cx.notify();
    }

    pub(crate) fn world_browser_verify_action(&mut self, full: bool, cx: &mut Context<Self>) {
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

    pub(crate) fn world_browser_preview_import_action(&mut self, cx: &mut Context<Self>) {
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

    pub(crate) fn world_browser_preview_export_action(&mut self, cx: &mut Context<Self>) {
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

    pub(crate) fn world_browser_cycle_import_policy_action(
        &mut self,
        forward: bool,
        cx: &mut Context<Self>,
    ) {
        self.world_browser.cycle_collision_policy(forward);
        cx.notify();
    }

    pub(crate) fn world_browser_cycle_head_policy_action(&mut self, cx: &mut Context<Self>) {
        self.world_browser.cycle_head_policy(true);
        cx.notify();
    }

    pub(crate) fn handle_world_browser_query_reply(&mut self, reply: &QueryReply) -> bool {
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
    pub(crate) fn world_browser_handle_key(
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
}

#[allow(unused_imports)]
use super::*;

impl DesktopRuntime {
    pub(crate) fn open_timeline(&mut self, cx: &mut Context<Self>) {
        if self.ui.overlay == Overlay::Timeline {
            self.ui.close_overlay();
            cx.notify();
            return;
        }
        self.timeline.tab = self.ui.timeline_tab;
        self.timeline.value_mode = self.ui.timeline_value_mode;
        self.timeline_sync_context();
        self.ui.open_overlay(Overlay::Timeline);
        self.sync_checkpoint_ui_prefs();
        self.checkpoints_sync_context();
        if self.checkpoints.is_available() {
            self.checkpoints_request_refresh(false);
        }
        let _ = self.timeline.take_refresh_needed();
        self.timeline_request_all();
        cx.notify();
    }

    pub(crate) fn timeline_sync_context(&mut self) {
        let status = self.bridge.status();
        self.timeline.observe_context(
            status.world_id,
            status.branch_id,
            status.world_epoch,
            status.tick,
            status.revision,
            status.state,
            status.checkpoint_support.clone(),
        );
    }

    pub(super) fn timeline_snapshot(&self) -> Option<SnapshotRefV1> {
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

    pub(crate) fn timeline_has_pending_work(&self) -> bool {
        self.timeline.has_pending_requests()
            || (self.ui.overlay == Overlay::Timeline && self.timeline.needs_attention())
    }

    pub(crate) fn timeline_drive(&mut self) {
        self.timeline_sync_context();
        // Both overlays use the same catalog. Only request branch metadata
        // when opening Checkpoints, without the Timeline analytics queries.
        if let Some(page) = self.timeline.take_branch_page() {
            self.checkpoints.observe_branch_page(page);
            if let Some(cursor) = page.next_cursor.clone() {
                let snapshot = page.snapshot.clone();
                self.request_branch_page(snapshot, Some(cursor));
            }
        }
        if self.ui.overlay == Overlay::Checkpoints
            && self.timeline.branches_state == TimelineLoadState::Idle
        {
            self.refresh_checkpoint_branches();
        }
        if self.ui.overlay != Overlay::Timeline {
            return;
        }
        let waiting_snapshot =
            self.timeline.waiting_for_snapshot && self.timeline_snapshot().is_some();
        if self.timeline.take_refresh_needed() || waiting_snapshot {
            self.timeline_request_all();
        }
    }

    pub(crate) fn timeline_request_all(&mut self) {
        self.timeline_sync_context();
        let _ = self.timeline.take_refresh_needed();
        let Some(snapshot) = self.timeline_snapshot() else {
            self.timeline.mark_waiting_for_snapshot();
            self.poll_requested = true;
            return;
        };
        self.timeline.clear_waiting_for_snapshot();
        let from_tick = self.timeline.analytics_from_tick.unwrap_or(0);
        let to_tick = self
            .timeline
            .analytics_to_tick
            .unwrap_or(snapshot.tick)
            .max(from_tick);
        let max_samples = self
            .timeline
            .analytics_max_samples
            .clamp(1, TIMELINE_ANALYTICS_MAX_SAMPLES);
        match self
            .bridge
            .v2_query_analytics(snapshot.clone(), from_tick, to_tick, max_samples)
        {
            Ok(request_id) => {
                self.timeline
                    .mark_request(TimelineQueryKind::Analytics, request_id);
                self.poll_requested = true;
            }
            Err(error) => self
                .timeline
                .on_send_error(TimelineQueryKind::Analytics, error),
        }
        match self
            .bridge
            .v2_query_milestones(snapshot.clone(), true, TIMELINE_PAGE_LIMIT, None)
        {
            Ok(request_id) => {
                self.timeline
                    .mark_request(TimelineQueryKind::Milestones, request_id);
                self.poll_requested = true;
            }
            Err(error) => self
                .timeline
                .on_send_error(TimelineQueryKind::Milestones, error),
        }
        match self
            .bridge
            .v2_query_lineage(snapshot.clone(), None, true, TIMELINE_PAGE_LIMIT, None)
        {
            Ok(request_id) => {
                self.timeline
                    .mark_request(TimelineQueryKind::Lineage, request_id);
                self.poll_requested = true;
            }
            Err(error) => self
                .timeline
                .on_send_error(TimelineQueryKind::Lineage, error),
        }
        self.request_branch_page(snapshot, None);
    }

    pub(crate) fn refresh_checkpoint_branches(&mut self) {
        self.timeline_sync_context();
        if self.checkpoints.is_available()
            && self.timeline.branches_request.is_none()
            && let Some(snapshot) = self.timeline_snapshot()
        {
            self.request_branch_page(snapshot, None);
        }
    }

    fn request_branch_page(&mut self, snapshot: SnapshotRefV1, cursor: Option<Vec<u8>>) {
        let append = cursor.is_some();
        match self
            .bridge
            .v2_query_branches(snapshot, TIMELINE_BRANCH_PAGE_LIMIT, cursor)
        {
            Ok(request_id) => {
                if append {
                    self.timeline.mark_next_branch_page(request_id);
                } else {
                    self.timeline
                        .mark_request(TimelineQueryKind::Branches, request_id);
                }
                self.poll_requested = true;
            }
            Err(error) => self
                .timeline
                .on_send_error(TimelineQueryKind::Branches, error),
        }
    }

    pub(crate) fn timeline_refresh_action(&mut self, cx: &mut Context<Self>) {
        self.timeline_sync_context();
        self.sync_checkpoint_ui_prefs();
        self.checkpoints_sync_context();
        if self.checkpoints.is_available() {
            self.checkpoints_request_refresh(false);
        }
        self.timeline_request_all();
        cx.notify();
    }

    pub(crate) fn timeline_load_more_milestones_action(&mut self, cx: &mut Context<Self>) {
        if self.timeline.milestones_loading_more || self.timeline.milestones_request.is_some() {
            return;
        }
        let Some(snapshot) = self.timeline.milestones_snapshot.clone() else {
            return;
        };
        let Some(cursor) = self.timeline.milestones_next_cursor.clone() else {
            return;
        };
        match self
            .bridge
            .v2_query_milestones(snapshot, true, TIMELINE_PAGE_LIMIT, Some(cursor))
        {
            Ok(request_id) => {
                self.timeline
                    .mark_request(TimelineQueryKind::MilestonesMore, request_id);
                self.poll_requested = true;
            }
            Err(error) => self
                .timeline
                .on_send_error(TimelineQueryKind::MilestonesMore, error),
        }
        cx.notify();
    }

    pub(crate) fn timeline_load_more_events_action(&mut self, cx: &mut Context<Self>) {
        if self.timeline.lineage_loading_more || self.timeline.lineage_request.is_some() {
            return;
        }
        let Some(snapshot) = self.timeline.lineage_snapshot.clone() else {
            return;
        };
        let Some(cursor) = self.timeline.lineage_next_cursor.clone() else {
            return;
        };
        match self
            .bridge
            .v2_query_lineage(snapshot, None, true, TIMELINE_PAGE_LIMIT, Some(cursor))
        {
            Ok(request_id) => {
                self.timeline
                    .mark_request(TimelineQueryKind::LineageMore, request_id);
                self.poll_requested = true;
            }
            Err(error) => self
                .timeline
                .on_send_error(TimelineQueryKind::LineageMore, error),
        }
        cx.notify();
    }

    pub(crate) fn timeline_select_tab_action(&mut self, tab: TimelineTab, cx: &mut Context<Self>) {
        self.timeline.tab = tab;
        self.ui.timeline_tab = tab;
        cx.notify();
    }

    pub(crate) fn timeline_toggle_value_mode_action(&mut self, cx: &mut Context<Self>) {
        let next = self.timeline.value_mode.toggle();
        self.timeline.value_mode = next;
        self.ui.timeline_value_mode = next;
        cx.notify();
    }

    pub(crate) fn timeline_set_event_filter_action(
        &mut self,
        filter: EventLogFilter,
        cx: &mut Context<Self>,
    ) {
        self.timeline.event_filter = filter;
        cx.notify();
    }

    pub(super) fn timeline_cycle_event_filter(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.timeline.event_filter = if forward {
            self.timeline.event_filter.next()
        } else {
            self.timeline.event_filter.prev()
        };
        cx.notify();
    }

    pub(crate) fn timeline_select_checkpoint_action(
        &mut self,
        checkpoint_id: vitagene_protocol::CheckpointId,
        cx: &mut Context<Self>,
    ) {
        self.checkpoints.select_checkpoint(checkpoint_id);
        cx.notify();
    }

    pub(crate) fn timeline_preview_action(&mut self, cx: &mut Context<Self>) {
        self.checkpoints_inspect_action(cx);
    }

    pub(crate) fn timeline_restore_action(&mut self, cx: &mut Context<Self>) {
        self.checkpoints_restore_action(cx);
    }

    pub(crate) fn timeline_fork_action(&mut self, cx: &mut Context<Self>) {
        self.checkpoints_fork_action(cx);
    }

    pub(crate) fn timeline_select_branch_action(
        &mut self,
        branch_id: vitagene_protocol::BranchId,
        cx: &mut Context<Self>,
    ) {
        self.checkpoints_select_branch_action(branch_id, cx);
    }

    pub(crate) fn timeline_focus_action(&mut self, focus: TimelineFocus, cx: &mut Context<Self>) {
        self.timeline.focus = focus;
        cx.notify();
    }

    // ------------------------------------------------------------------
    // Keyboard handling inside the overlay
    // ------------------------------------------------------------------
    pub(crate) fn timeline_handle_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            self.close_overlay(cx);
            return;
        }
        if key == "tab" {
            self.timeline.focus = self.timeline.focus.cycle(!modifiers.shift);
            cx.notify();
            return;
        }
        if key == "f5" {
            self.timeline_refresh_action(cx);
            return;
        }
        if self.timeline.focus == TimelineFocus::ForkName {
            match key {
                "enter" => self.timeline_fork_action(cx),
                "backspace" => {
                    self.checkpoints.branch_name_backspace();
                    cx.notify();
                }
                "space" => {
                    if !event.is_held {
                        self.checkpoints.branch_name_push(' ');
                        cx.notify();
                    }
                }
                _ => {
                    let text = event.keystroke.key_char.as_deref().unwrap_or(key);
                    if !event.is_held
                        && text.chars().count() == 1
                        && let Some(ch) = text.chars().next()
                    {
                        self.checkpoints.branch_name_push(ch);
                        cx.notify();
                    }
                }
            }
            return;
        }
        if matches!(key, "1" | "2" | "3" | "4" | "5")
            && self.timeline.focus != TimelineFocus::ForkName
        {
            let index = key.parse::<usize>().unwrap_or(1).saturating_sub(1);
            if let Some(tab) = TimelineTab::ALL.get(index).copied() {
                self.timeline_select_tab_action(tab, cx);
            }
            return;
        }
        match self.timeline.focus {
            TimelineFocus::Tabs => match key {
                "left" | "up" => {
                    let next = self.timeline.tab.prev();
                    self.timeline_select_tab_action(next, cx);
                }
                "right" | "down" => {
                    let next = self.timeline.tab.next();
                    self.timeline_select_tab_action(next, cx);
                }
                _ => {}
            },
            TimelineFocus::Metrics => {
                if key == "r" || key == "enter" {
                    self.timeline_toggle_value_mode_action(cx);
                }
            }
            TimelineFocus::Milestones => {
                if key == "enter" && self.timeline.milestones_next_cursor.is_some() {
                    self.timeline_load_more_milestones_action(cx);
                }
            }
            TimelineFocus::Events => match key {
                "left" | "up" => self.timeline_cycle_event_filter(false, cx),
                "right" | "down" => self.timeline_cycle_event_filter(true, cx),
                "enter" if self.timeline.lineage_next_cursor.is_some() => {
                    self.timeline_load_more_events_action(cx);
                }
                _ => {}
            },
            TimelineFocus::Checkpoints => match key {
                "up" => {
                    self.checkpoints.select_relative_checkpoint(-1);
                    cx.notify();
                }
                "down" => {
                    self.checkpoints.select_relative_checkpoint(1);
                    cx.notify();
                }
                "enter" => self.timeline_preview_action(cx),
                _ => {}
            },
            TimelineFocus::ForkName => {}
        }
    }
}

//! Runtime glue for the native GPUI cell lineage screen (VIT-258…VIT-262).
//!
//! The screen opens from the inspector selection ("Lineage") or from a
//! chronicle/event-log link. It owns one [`LineageScreenState`], sends only
//! read-only protocol v2.4 queries through `SimBridge`, cancels stale
//! selections (latest request id wins) and never sends Play/Pause/Step or
//! camera commands while open or on return.
#![allow(dead_code)]

#[allow(unused_imports)]
use crate::*;

use std::time::{Duration, Instant};

use gpui::{KeyDownEvent, MouseDownEvent, MouseMoveEvent, ScrollDelta, ScrollEvent};
use vitagene_protocol::sim::PageRequestV1;
use vitagene_protocol::sim_v2_queries::{
    CompareLineageGenomesQueryV1, GetLineageHeadQueryV1, GetLineageJournalQueryV1,
    GetLineageMapQueryV1, GetLineageRelationshipQueryV1, LineageCompareContextV1,
    PhenotypeTargetV1,
};

use crate::i18n::sanitize_display;
use crate::lineage_explorer::*;
use crate::sim_bridge::{V2BridgeError, V2BridgeResult, V2Reply};

mod journal;
mod render;

#[derive(Default)]
pub(crate) struct LineageScrollHandles {
    map: gpui::ScrollHandle,
    passport: gpui::ScrollHandle,
    stacked_map: gpui::ScrollHandle,
    comparison: gpui::ScrollHandle,
    stacked_journal: gpui::ScrollHandle,
}

const LINEAGE_PORTRAIT_BATCH: usize = 4;
const LINEAGE_PORTRAIT_PENDING_LIMIT: usize = 12;

#[cfg(test)]
pub(crate) fn edge_color_width_for_test(
    edge: &LineageEdgeLayout,
    branch_id: Option<u64>,
    lane: u32,
) -> (u32, f32) {
    render::lineage_edge_color_width(edge, branch_id, lane)
}

fn bridge_error_text(error: &V2BridgeError) -> String {
    format!(
        "{}: {}",
        error.code_name(),
        sanitize_display(error.detail())
    )
}

impl DesktopRuntime {
    // ------------------------------------------------------------------
    // Entry points / close
    // ------------------------------------------------------------------

    pub(crate) fn lineage_current_key(&self) -> LineageWorldKey {
        if let Some(frame) = self.frames.current_frame.as_ref() {
            return LineageWorldKey {
                world_id: Some(frame.world_id),
                branch_id: Some(frame.branch_id),
                world_epoch: Some(frame.world_epoch),
            };
        }
        let status = self.bridge.status();
        LineageWorldKey {
            world_id: status.world_id,
            branch_id: status.branch_id,
            world_epoch: status.world_epoch,
        }
    }

    pub(crate) fn lineage_latest_snapshot(&self) -> Option<SnapshotRefV1> {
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

    /// The single snapshot pinned for the current generation. Never falls
    /// back to a fresher frame: mixing ticks is forbidden by contract.
    fn lineage_pinned_snapshot(&self) -> Option<SnapshotRefV1> {
        self.lineage
            .generation_snapshot
            .clone()
            .or_else(|| self.lineage.active_snapshot.clone())
    }

    /// Reference snapshot used to ask GetLineageHead for the current
    /// world/branch/epoch; tick/revision may lag and are resolved by the host.
    fn lineage_head_reference_snapshot(&self) -> Option<SnapshotRefV1> {
        let key = &self.lineage.key;
        let latest = self.lineage_latest_snapshot()?;
        let branch_id = key.branch_id.or(Some(latest.branch_id))?;
        let world_epoch = key.world_epoch.or(Some(latest.world_epoch))?;
        Some(SnapshotRefV1 {
            world_epoch,
            branch_id,
            tick: latest.tick,
            revision: latest.revision,
            snapshot_token: None,
        })
    }

    /// Entry from the selected-cell inspector: opens the same selected cell.
    pub(crate) fn lineage_open_from_inspector(&mut self, cx: &mut Context<Self>) {
        let Some(cell_id) = self.selected_cell_id() else {
            self.navigation_notice_localized("lineage.notice.no_selection", &[], Instant::now());
            cx.notify();
            return;
        };
        self.lineage_open_for(cell_id, LineageEntryOrigin::Inspector, cx);
    }

    /// Entry from the chronicle / event log: opens the family/cell link.
    pub(crate) fn lineage_open_from_chronicle(&mut self, cell_id: u64, cx: &mut Context<Self>) {
        self.lineage_open_for(cell_id, LineageEntryOrigin::Chronicle, cx);
    }

    /// Observes window resizes while the lineage overlay is open and requests
    /// a fresh auto-fit frame (manual zoom/pan stays untouched).
    pub(crate) fn lineage_observe_window(&mut self, width: f32, height: f32) -> bool {
        if self.ui.overlay != Overlay::LineageExplorer {
            return false;
        }
        let resized = self.lineage.observe_window_size(width, height);
        if self.lineage.map_auto_fit_wanted() {
            self.poll_requested = true;
            return true;
        }
        resized && !self.lineage.map_view_manual
    }

    pub(crate) fn lineage_open_for(
        &mut self,
        cell_id: u64,
        origin: LineageEntryOrigin,
        cx: &mut Context<Self>,
    ) {
        let was_paused = self.bridge.status().state != SimState::Running;
        let previous_overlay = match origin {
            LineageEntryOrigin::Inspector => self.ui.overlay,
            LineageEntryOrigin::Chronicle => Overlay::Timeline,
        };
        let previous_overlay = if origin == LineageEntryOrigin::Inspector {
            if previous_overlay == Overlay::LineageExplorer {
                Overlay::None
            } else {
                previous_overlay
            }
        } else {
            Overlay::Timeline
        };
        let focus_region = self.ui.focus.focused();
        self.lineage_scrolls = LineageScrollHandles::default();
        self.lineage_journal_scroll = gpui::ScrollHandle::new();
        self.lineage.open(
            self.lineage_current_key(),
            cell_id,
            LineageReturnPoint {
                origin,
                overlay: previous_overlay,
                focus_region,
                was_paused,
            },
        );
        self.ui.open_overlay(Overlay::LineageExplorer);
        // Paused worlds stay paused (no Play/Pause/Step command is sent).
        // Running worlds keep running; queries are snapshot-bound and stale
        // replies are dropped.
        self.poll_requested = true;
        self.lineage_drive(cx);
        cx.notify();
    }

    /// Esc / Close / Back: returns to the entry point and restores focus and
    /// pause state without moving the world camera.
    pub(crate) fn lineage_close(&mut self, cx: &mut Context<Self>) {
        let return_point = self.lineage.close();
        let Some(return_point) = return_point else {
            if self.ui.overlay == Overlay::LineageExplorer {
                self.ui.close_overlay();
            }
            cx.notify();
            return;
        };
        self.lineage_pan_drag = None;
        self.lineage_slider_drag = false;
        if return_point.overlay == Overlay::LineageExplorer {
            self.ui.close_overlay();
        } else {
            self.ui.open_overlay(return_point.overlay);
        }
        self.ui.focus.set(return_point.focus_region);
        // The saved pause state is untouched: no Play/Pause/Step command is
        // ever sent by open/close, so a paused world remains paused and a
        // running world keeps its previous state.
        let _ = return_point.was_paused;
        self.poll_requested = true;
        cx.notify();
    }

    // ------------------------------------------------------------------
    // Query orchestration
    // ------------------------------------------------------------------

    pub(crate) fn lineage_drive(&mut self, cx: &mut Context<Self>) {
        let _ = cx;
        self.lineage_drive_now();
    }

    /// Drives the lineage request state machine without waiting for the next
    /// animation frame. While the world is running, the bounded synchronous
    /// pump keeps the whole generation on one host tick: each reply is applied
    /// and its dependent queries are sent before returning to the frame loop.
    /// Paused worlds and timeouts keep the normal asynchronous path.
    pub(crate) fn lineage_drive_now(&mut self) {
        if self.ui.overlay != Overlay::LineageExplorer {
            return;
        }
        const LIVE_CHAIN_BUDGET: Duration = Duration::from_millis(250);
        let deadline = Instant::now() + LIVE_CHAIN_BUDGET;
        loop {
            self.lineage_drive_pass();
            if self.bridge.status().state != SimState::Running {
                break;
            }
            let pending = self.lineage.pending_generation_request_ids();
            if pending.is_empty() {
                break;
            }
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let Some(reply) = self
                .bridge
                .wait_v2_reply_any(&pending, deadline.saturating_duration_since(now))
            else {
                break;
            };
            self.lineage_apply_v2_reply(reply);
        }
    }

    fn lineage_drive_pass(&mut self) {
        if self.ui.overlay != Overlay::LineageExplorer {
            return;
        }
        let key = self.lineage_current_key();
        self.lineage.observe_context(&key);

        // Explicit player action "Pause and open": wait until the host really
        // reports Paused, then start one fresh generation on the paused head.
        if self.lineage.pause_and_open_requested {
            if self.bridge.status().state != SimState::Paused {
                self.poll_requested = true;
                return;
            }
            self.lineage.begin_paused_generation();
        }

        // 0. Every fresh generation starts with GetLineageHead; all parts of
        // the generation are then queried on that exact SnapshotRefV1.
        if self.lineage.head_request_needed && self.lineage.head_request_id.is_none() {
            if self.lineage.focus_cell_id.is_none() {
                return;
            }
            let Some(reference) = self.lineage_head_reference_snapshot() else {
                return;
            };
            match self.bridge.v2_query_lineage_head(GetLineageHeadQueryV1 {
                snapshot: reference,
            }) {
                Ok(request_id) => {
                    self.lineage.begin_head_request(request_id);
                    self.poll_requested = true;
                }
                Err(error) => {
                    self.lineage.fail_head_request(bridge_error_text(&error));
                }
            }
            return;
        }
        if self.lineage.head_request_id.is_some() {
            return;
        }

        // 1. Fresh focus map around the selected cell, strictly on the head
        // snapshot of this generation.
        if self.lineage.map_request_needed
            && self.lineage.pending_map.is_none()
            && let Some(cell_id) = self.lineage.focus_cell_id
            && let Some(snapshot) = self.lineage_pinned_snapshot()
        {
            self.lineage_send_map_fresh(snapshot, cell_id);
        }
        // 2. Expand incomplete edge around the same pinned snapshot.
        if self.lineage.pending_map.is_none()
            && let Some(cell_id) = self.lineage.map_expand_cell
            && let Some(focus) = self.lineage.focus_cell_id
            && let Some(snapshot) = self.lineage_pinned_snapshot()
        {
            let query = GetLineageMapQueryV1 {
                snapshot: snapshot.clone(),
                cell_id: focus,
                expand_cell_id: Some(cell_id),
                max_depth: LINEAGE_MAP_MAX_DEPTH,
                page: PageRequestV1 {
                    limit: LINEAGE_MAP_PAGE_LIMIT,
                    cursor: None,
                },
            };
            match self.bridge.v2_query_lineage_map(query) {
                Ok(request_id) => {
                    self.lineage.begin_map_request(
                        request_id,
                        snapshot,
                        focus,
                        Some(cell_id),
                        MapMergeKind::Expand(cell_id),
                    );
                    self.poll_requested = true;
                }
                Err(error) => {
                    self.lineage.map_expand_cell = None;
                    self.lineage.map_loading_more = false;
                    self.lineage.map_error = Some(bridge_error_text(&error));
                }
            }
        }
        // 3. Next map page on the pinned snapshot.
        if self.lineage.pending_map.is_none()
            && self.lineage.map_more_requested
            && let Some(focus) = self.lineage.focus_cell_id
            && let Some(snapshot) = self.lineage_pinned_snapshot()
        {
            let cursor = self.lineage.map_next_cursor();
            if let Some(cursor) = cursor {
                let query = GetLineageMapQueryV1 {
                    snapshot: snapshot.clone(),
                    cell_id: focus,
                    expand_cell_id: None,
                    max_depth: LINEAGE_MAP_MAX_DEPTH,
                    page: PageRequestV1 {
                        limit: LINEAGE_MAP_PAGE_LIMIT,
                        cursor: Some(cursor),
                    },
                };
                match self.bridge.v2_query_lineage_map(query) {
                    Ok(request_id) => {
                        self.lineage.begin_map_request(
                            request_id,
                            snapshot,
                            focus,
                            None,
                            MapMergeKind::More,
                        );
                        self.poll_requested = true;
                    }
                    Err(error) => {
                        self.lineage.map_more_requested = false;
                        self.lineage.map_loading_more = false;
                        self.lineage.map_error = Some(bridge_error_text(&error));
                    }
                }
            } else {
                self.lineage.map_more_requested = false;
            }
        }
        // 4. Journal fresh page (only in Journal mode).
        if self.lineage.mode == LineageMode::Journal
            && self.lineage.journal_request_needed
            && self.lineage.pending_journal.is_none()
            && let Some(focus) = self.lineage.focus_cell_id
            && let Some(snapshot) = self.lineage_pinned_snapshot()
        {
            let query = GetLineageJournalQueryV1 {
                snapshot: snapshot.clone(),
                focus_cell_id: focus,
                page: PageRequestV1 {
                    limit: LINEAGE_JOURNAL_PAGE_LIMIT,
                    cursor: None,
                },
            };
            match self.bridge.v2_query_lineage_journal(query) {
                Ok(request_id) => {
                    self.lineage
                        .begin_journal_request(request_id, snapshot, focus, false);
                    self.poll_requested = true;
                }
                Err(error) => {
                    self.lineage
                        .fail_journal_request(false, bridge_error_text(&error));
                }
            }
        }
        // 5. Journal next page.
        if self.lineage.mode == LineageMode::Journal
            && self.lineage.journal_append_requested
            && self.lineage.pending_journal.is_none()
            && let Some(focus) = self.lineage.journal_focus_cell_id
            && let Some(cursor) = self.lineage.journal_next_cursor.clone()
            && let Some(snapshot) = self.lineage_pinned_snapshot()
        {
            let query = GetLineageJournalQueryV1 {
                snapshot: snapshot.clone(),
                focus_cell_id: focus,
                page: PageRequestV1 {
                    limit: LINEAGE_JOURNAL_PAGE_LIMIT,
                    cursor: Some(cursor),
                },
            };
            match self.bridge.v2_query_lineage_journal(query) {
                Ok(request_id) => {
                    self.lineage
                        .begin_journal_request(request_id, snapshot, focus, true);
                    self.poll_requested = true;
                }
                Err(error) => {
                    self.lineage
                        .fail_journal_request(true, bridge_error_text(&error));
                }
            }
        }
        // 6. Passport comparison (map right panel).
        if self.lineage.passport_compare_request_needed
            && self.lineage.pending_passport_compare.is_none()
        {
            self.lineage_try_passport_compare();
        }
        if self.lineage.passport_compare_more_requested
            && self.lineage.pending_passport_compare.is_none()
        {
            self.lineage_try_passport_compare_more();
        }
        // 7. Journal A/B comparison.
        if self.lineage.mode == LineageMode::Journal
            && self.lineage.journal_compare_request_needed
            && self.lineage.pending_journal_compare.is_none()
        {
            self.lineage_try_journal_compare();
        }
        if self.lineage.mode == LineageMode::Journal
            && self.lineage.journal_compare_more_requested
            && self.lineage.pending_journal_compare.is_none()
        {
            self.lineage_try_journal_compare_more();
        }
        // 8. Relationship.
        if self.lineage.mode == LineageMode::Journal
            && self.lineage.relationship_request_needed
            && self.lineage.pending_relationship.is_none()
            && let (Some(a), Some(b)) = (self.lineage.anchor_a, self.lineage.anchor_b)
            && let Some(snapshot) = self.lineage_pinned_snapshot()
        {
            let query = GetLineageRelationshipQueryV1 {
                snapshot: snapshot.clone(),
                left_cell_id: a,
                right_cell_id: b,
            };
            match self.bridge.v2_query_lineage_relationship(query) {
                Ok(request_id) => {
                    self.lineage
                        .begin_relationship_request(request_id, snapshot, a, b);
                    self.poll_requested = true;
                }
                Err(error) => {
                    self.lineage
                        .fail_relationship_request(bridge_error_text(&error));
                }
            }
        }
        // 9. Promoter check (latest energy wins; stale replies dropped).
        if self.lineage.mode == LineageMode::Journal
            && self.lineage.promoter_request_needed
            && self.lineage.pending_promoter.is_none()
        {
            self.lineage_try_promoter();
        }
        // 9b. Re-fit automatically once the real viewport is captured (first
        // paint), after a resize/layout change, or for a new map generation.
        // A manual zoom/pan is preserved unless the player presses Fit all.
        if self.lineage.map.is_some() && !self.lineage.map_view_manual {
            let (vw, vh) = *self.lineage_map_viewport.borrow();
            if vw > 1.0
                && vh > 1.0
                && (self.lineage.map_fit_pending
                    || !self.lineage.map_view_initialized
                    || self.lineage.map_fitted_viewport != Some((vw, vh)))
            {
                let layout = self.lineage.layout();
                if !layout.nodes.is_empty() {
                    self.lineage.fit_map_to_viewport(vw, vh, &layout);
                }
            }
        }
        // 10. Real phenotype portraits for visible nodes (cached by genome).
        self.lineage_request_portraits();
    }

    fn lineage_send_map_fresh(&mut self, snapshot: SnapshotRefV1, cell_id: u64) {
        let query = GetLineageMapQueryV1 {
            snapshot: snapshot.clone(),
            cell_id,
            expand_cell_id: None,
            max_depth: LINEAGE_MAP_MAX_DEPTH,
            page: PageRequestV1 {
                limit: LINEAGE_MAP_PAGE_LIMIT,
                cursor: None,
            },
        };
        match self.bridge.v2_query_lineage_map(query) {
            Ok(request_id) => {
                self.lineage.begin_map_request(
                    request_id,
                    snapshot,
                    cell_id,
                    None,
                    MapMergeKind::Fresh,
                );
                self.poll_requested = true;
            }
            Err(error) => {
                self.lineage.fail_map_request(bridge_error_text(&error));
            }
        }
    }

    fn lineage_try_passport_compare(&mut self) {
        let Some(snapshot) = self.lineage_pinned_snapshot() else {
            return;
        };
        match self.lineage.passport_compare_spec(snapshot.clone()) {
            CompareSpec::Blocked(blocker) => {
                self.lineage.passport_compare_request_needed = false;
                self.lineage.passport_compare_blocker = Some(blocker);
                self.lineage.passport_compare_error = None;
                self.lineage.passport_compare_state = LineageLoadState::Idle;
            }
            CompareSpec::Ready {
                query,
                left,
                right,
                context,
            } => match self.bridge.v2_compare_genomes(query) {
                Ok(request_id) => {
                    self.lineage.begin_compare_request(
                        request_id,
                        snapshot,
                        CompareSource::Passport,
                        left,
                        right,
                        context,
                        None,
                    );
                    self.poll_requested = true;
                }
                Err(error) => {
                    self.lineage.fail_compare_request(
                        CompareSource::Passport,
                        false,
                        bridge_error_text(&error),
                    );
                }
            },
        }
    }

    fn lineage_try_passport_compare_more(&mut self) {
        let Some(existing) = self.lineage.passport_compare.clone() else {
            self.lineage.passport_compare_more_requested = false;
            return;
        };
        let Some(cursor) = existing.next_cursor.clone() else {
            self.lineage.passport_compare_more_requested = false;
            return;
        };
        let Some(snapshot) = self.lineage_pinned_snapshot() else {
            return;
        };
        let context = match self.lineage.passport_target {
            PassportCompareTarget::ParentAtDivision => {
                self.lineage
                    .map
                    .as_ref()
                    .map(|map| LineageCompareContextV1 {
                        cell_id: map.passport.cell_id,
                        parent_cell_id: map.passport.parent_cell_id,
                    })
            }
            _ => None,
        };
        let query = CompareLineageGenomesQueryV1 {
            snapshot: snapshot.clone(),
            left: existing.left.clone(),
            right: existing.right.clone(),
            context: context.clone(),
            page: PageRequestV1 {
                limit: LINEAGE_COMPARE_PAGE_LIMIT,
                cursor: Some(cursor.clone()),
            },
        };
        match self.bridge.v2_compare_genomes(query) {
            Ok(request_id) => {
                self.lineage.begin_compare_request(
                    request_id,
                    snapshot,
                    CompareSource::Passport,
                    existing.left,
                    existing.right,
                    context,
                    Some(cursor),
                );
                self.poll_requested = true;
            }
            Err(error) => {
                self.lineage.fail_compare_request(
                    CompareSource::Passport,
                    true,
                    bridge_error_text(&error),
                );
            }
        }
    }

    fn lineage_try_journal_compare(&mut self) {
        let Some(snapshot) = self.lineage_pinned_snapshot() else {
            return;
        };
        match self.lineage.journal_compare_spec(snapshot.clone()) {
            CompareSpec::Blocked(blocker) => {
                self.lineage.journal_compare_request_needed = false;
                self.lineage.journal_compare_blocker = Some(blocker);
                self.lineage.journal_compare_error = None;
                self.lineage.journal_compare_state = LineageLoadState::Idle;
            }
            CompareSpec::Ready {
                query,
                left,
                right,
                context,
            } => match self.bridge.v2_compare_genomes(query) {
                Ok(request_id) => {
                    self.lineage.begin_compare_request(
                        request_id,
                        snapshot,
                        CompareSource::Journal,
                        left,
                        right,
                        context,
                        None,
                    );
                    self.poll_requested = true;
                }
                Err(error) => {
                    self.lineage.fail_compare_request(
                        CompareSource::Journal,
                        false,
                        bridge_error_text(&error),
                    );
                }
            },
        }
    }

    fn lineage_try_journal_compare_more(&mut self) {
        let Some(existing) = self.lineage.journal_compare.clone() else {
            self.lineage.journal_compare_more_requested = false;
            return;
        };
        let Some(cursor) = existing.next_cursor.clone() else {
            self.lineage.journal_compare_more_requested = false;
            return;
        };
        let Some(snapshot) = self.lineage_pinned_snapshot() else {
            return;
        };
        let query = CompareLineageGenomesQueryV1 {
            snapshot: snapshot.clone(),
            left: existing.left.clone(),
            right: existing.right.clone(),
            context: None,
            page: PageRequestV1 {
                limit: LINEAGE_COMPARE_PAGE_LIMIT,
                cursor: Some(cursor.clone()),
            },
        };
        match self.bridge.v2_compare_genomes(query) {
            Ok(request_id) => {
                self.lineage.begin_compare_request(
                    request_id,
                    snapshot,
                    CompareSource::Journal,
                    existing.left,
                    existing.right,
                    None,
                    Some(cursor),
                );
                self.poll_requested = true;
            }
            Err(error) => {
                self.lineage.fail_compare_request(
                    CompareSource::Journal,
                    true,
                    bridge_error_text(&error),
                );
            }
        }
    }

    fn lineage_try_promoter(&mut self) {
        let Some(snapshot) = self.lineage_pinned_snapshot() else {
            return;
        };
        if self.lineage.selected_gene.is_none() || !self.lineage.promoter_energy_initialized {
            self.lineage.ensure_promoter_energy();
        }
        match self.lineage.promoter_spec(snapshot.clone()) {
            PromoterSpec::Blocked(blocker) => {
                self.lineage.promoter_request_needed = false;
                self.lineage.promoter_blocker = Some(blocker);
                self.lineage.promoter_state = LineageLoadState::Idle;
            }
            PromoterSpec::Ready { query, left, right } => {
                let energy = query.energy_q16_16;
                match self.bridge.v2_evaluate_promoters(query) {
                    Ok(request_id) => {
                        self.lineage
                            .begin_promoter_request(request_id, snapshot, energy, left, right);
                        self.poll_requested = true;
                    }
                    Err(error) => {
                        self.lineage
                            .fail_promoter_request(bridge_error_text(&error));
                    }
                }
            }
        }
    }

    fn lineage_request_portraits(&mut self) {
        if self.lineage.pending_portraits.len() >= LINEAGE_PORTRAIT_PENDING_LIMIT {
            return;
        }
        let Some(snapshot) = self.lineage_pinned_snapshot() else {
            return;
        };
        let layout = self.lineage.layout();
        let (viewport_w, viewport_h) = *self.lineage_map_viewport.borrow();
        let visible: Vec<u64> = layout
            .visible_nodes(
                self.lineage.zoom,
                self.lineage.pan_x,
                self.lineage.pan_y,
                viewport_w,
                viewport_h,
            )
            .into_iter()
            .map(|node| node.cell_id)
            .collect();
        let mut genomes = Vec::new();
        for cell_id in visible.into_iter().chain(self.lineage.focus_cell_id) {
            let Some(node) = self.lineage.map_nodes.get(&cell_id) else {
                continue;
            };
            let Some(genome) = node.genome.clone().or_else(|| node.birth_genome.clone()) else {
                continue;
            };
            if self.lineage.portraits.contains_key(&genome)
                || self.lineage.failed_portraits.contains(&genome)
                || self
                    .lineage
                    .pending_portraits
                    .values()
                    .any(|g| *g == genome)
                || genomes.contains(&genome)
            {
                continue;
            }
            genomes.push(genome);
            if genomes.len() >= LINEAGE_PORTRAIT_BATCH {
                break;
            }
        }
        for genome in genomes {
            if self.lineage.pending_portraits.len() >= LINEAGE_PORTRAIT_PENDING_LIMIT {
                break;
            }
            match self
                .bridge
                .v2_query_phenotype(snapshot.clone(), PhenotypeTargetV1::Genome(genome.clone()))
            {
                Ok(request_id) => {
                    self.lineage.begin_portrait_request(request_id, genome);
                    self.poll_requested = true;
                }
                Err(_) => {
                    self.lineage.failed_portraits.insert(genome);
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // Reply correlation
    // ------------------------------------------------------------------

    fn lineage_apply_v2_reply(&mut self, reply: V2Reply) {
        let request_id = reply.request_id;
        if self.lineage.head_request_id == Some(request_id) {
            match reply.result {
                Ok(V2BridgeResult::LineageHead(view)) => {
                    if self.lineage.apply_head_reply(request_id, view.snapshot) {
                        self.lineage.map_view_initialized = false;
                    }
                }
                Ok(_) => self
                    .lineage
                    .fail_head_request("unexpected lineage head query reply".to_owned()),
                Err(error) => {
                    self.lineage.fail_head_request(bridge_error_text(&error));
                }
            }
            self.poll_requested = true;
            return;
        }
        if self.lineage.is_pending_portrait(request_id) {
            let outcome = match reply.result {
                Ok(V2BridgeResult::Phenotype(result)) => Ok(*result),
                Ok(_) => Err("unexpected phenotype reply".to_owned()),
                Err(error) => Err(bridge_error_text(&error)),
            };
            self.lineage.apply_portrait_reply(request_id, outcome);
            self.poll_requested = true;
            return;
        }
        let map_pending = self
            .lineage
            .pending_map
            .clone()
            .filter(|pending| pending.request_id == request_id);
        let journal_pending = self
            .lineage
            .pending_journal
            .clone()
            .filter(|pending| pending.request_id == request_id);
        let passport_pending = self
            .lineage
            .pending_passport_compare
            .clone()
            .filter(|pending| pending.request_id == request_id);
        let journal_compare_pending = self
            .lineage
            .pending_journal_compare
            .clone()
            .filter(|pending| pending.request_id == request_id);
        let relationship_pending = self
            .lineage
            .pending_relationship
            .clone()
            .filter(|pending| pending.request_id == request_id);
        let promoter_pending = self
            .lineage
            .pending_promoter
            .clone()
            .filter(|pending| pending.request_id == request_id);

        let fail_all = |this: &mut Self, message: String| {
            if let Some(pending) = map_pending.clone() {
                this.lineage.fail_map_request(message.clone());
                if matches!(pending.merge, MapMergeKind::Fresh) {
                    this.lineage.map_error = Some(message.clone());
                }
            }
            if let Some(pending) = journal_pending.clone() {
                this.lineage
                    .fail_journal_request(pending.append, message.clone());
            }
            if let Some(pending) = passport_pending.clone() {
                this.lineage.fail_compare_request(
                    CompareSource::Passport,
                    pending.cursor.is_some(),
                    message.clone(),
                );
            }
            if let Some(pending) = journal_compare_pending.clone() {
                this.lineage.fail_compare_request(
                    CompareSource::Journal,
                    pending.cursor.is_some(),
                    message.clone(),
                );
            }
            if relationship_pending.is_some() {
                this.lineage.fail_relationship_request(message.clone());
            }
            if promoter_pending.is_some() {
                this.lineage.fail_promoter_request(message);
            }
        };

        let result = reply.result;
        match result {
            Ok(V2BridgeResult::LineageMap(view)) => {
                let fresh = map_pending
                    .as_ref()
                    .is_some_and(|pending| matches!(pending.merge, MapMergeKind::Fresh));
                let accepted = self.lineage.apply_map_reply(request_id, *view);
                if accepted {
                    self.lineage.update_layout_cache();
                    if fresh {
                        // The old canvas size belongs to the previous map;
                        // wait for the next paint to capture the new viewport.
                        *self.lineage_map_viewport.borrow_mut() = (0.0, 0.0);
                    }
                } else if self.lineage.map_state == LineageLoadState::Stale {
                    self.lineage
                        .note_stale_generation("core:StaleSnapshot".to_owned());
                }
            }
            Ok(V2BridgeResult::LineageJournal(view)) => {
                let accepted = self.lineage.apply_journal_reply(request_id, *view);
                if !accepted && self.lineage.journal_state == LineageLoadState::Stale {
                    self.lineage
                        .note_stale_generation("core:StaleSnapshot".to_owned());
                }
            }
            Ok(V2BridgeResult::GenomeComparison(view)) => {
                let accepted = self.lineage.apply_compare_reply(request_id, *view);
                if !accepted
                    && (self.lineage.passport_compare_state == LineageLoadState::Stale
                        || self.lineage.journal_compare_state == LineageLoadState::Stale)
                {
                    self.lineage
                        .note_stale_generation("core:StaleSnapshot".to_owned());
                }
            }
            Ok(V2BridgeResult::PromoterEvaluation(view)) => {
                let accepted = self.lineage.apply_promoter_reply(request_id, *view);
                if !accepted && self.lineage.promoter_state == LineageLoadState::Stale {
                    self.lineage
                        .note_stale_generation("core:StaleSnapshot".to_owned());
                }
            }
            Ok(V2BridgeResult::LineageRelationship(view)) => {
                let accepted = self.lineage.apply_relationship_reply(request_id, *view);
                if !accepted && self.lineage.relationship_state == LineageLoadState::Stale {
                    self.lineage
                        .note_stale_generation("core:StaleSnapshot".to_owned());
                }
            }
            Ok(_) => {
                fail_all(self, "unexpected lineage query reply".to_owned());
            }
            Err(error) => {
                let message = bridge_error_text(&error);
                let code = error.code_name();
                if code.contains("StaleSnapshot")
                    || code.contains("StaleEpoch")
                    || code.contains("RevisionConflict")
                {
                    self.lineage.note_stale_generation(message);
                    self.poll_requested = true;
                    return;
                }
                if let Some(pending) = map_pending.clone() {
                    self.lineage.fail_map_request(message.clone());
                    if matches!(pending.merge, MapMergeKind::Fresh) {
                        self.lineage.map_error = Some(message.clone());
                    }
                }
                if let Some(pending) = journal_pending.clone() {
                    self.lineage
                        .fail_journal_request(pending.append, message.clone());
                }
                if let Some(pending) = passport_pending.clone() {
                    self.lineage.fail_compare_request(
                        CompareSource::Passport,
                        pending.cursor.is_some(),
                        message.clone(),
                    );
                }
                if let Some(pending) = journal_compare_pending.clone() {
                    self.lineage.fail_compare_request(
                        CompareSource::Journal,
                        pending.cursor.is_some(),
                        message.clone(),
                    );
                }
                if relationship_pending.is_some() {
                    self.lineage.fail_relationship_request(message.clone());
                }
                if promoter_pending.is_some() {
                    self.lineage.fail_promoter_request(message);
                }
            }
        }
        self.poll_requested = true;
    }

    pub(crate) fn lineage_on_v2_reply(&mut self, reply: V2Reply) {
        self.lineage_apply_v2_reply(reply);
        // Send every unlocked query of the same generation immediately,
        // strictly on the pinned snapshot, without a frame delay.
        self.lineage_drive_now();
        self.poll_requested = true;
    }

    // ------------------------------------------------------------------
    // Actions / interactions
    // ------------------------------------------------------------------

    pub(crate) fn lineage_switch_mode(&mut self, mode: LineageMode, cx: &mut Context<Self>) {
        self.lineage.journal_scroll = self.lineage_journal_scroll.offset().y.as_f32().max(0.0);
        self.lineage.set_mode(mode);
        self.poll_requested = true;
        self.lineage_drive(cx);
        cx.notify();
    }

    pub(crate) fn lineage_retry(&mut self, cx: &mut Context<Self>) {
        if self.lineage.world_changed_notice
            && self.lineage.focus_cell_id.is_none()
            && let Some(cell_id) = self.selected_cell_id()
        {
            let origin = self
                .lineage
                .return_point
                .as_ref()
                .map_or(LineageEntryOrigin::Inspector, |point| point.origin);
            self.lineage_open_for(cell_id, origin, cx);
            return;
        }
        if self.lineage.head_exhausted
            || (self.lineage.map.is_none() && self.lineage.focus_cell_id.is_some())
        {
            self.lineage.retry_generation();
            self.poll_requested = true;
            self.lineage_drive(cx);
            cx.notify();
            return;
        }
        self.lineage.map_error = None;
        self.lineage.journal_error = None;
        self.lineage.passport_compare_error = None;
        self.lineage.journal_compare_error = None;
        self.lineage.relationship_error = None;
        self.lineage.promoter_error = None;
        match self.lineage.mode {
            LineageMode::Map => {
                if self.lineage.map.is_some() && self.lineage.passport_compare.is_none() {
                    self.lineage.passport_compare_request_needed = true;
                    self.lineage.passport_compare_blocker = None;
                }
                if self.lineage.passport_compare.is_some() {
                    self.lineage.passport_compare_state = LineageLoadState::Loading;
                    self.lineage.passport_compare_request_needed = true;
                }
            }
            LineageMode::Journal => {
                if self.lineage.journal.is_none() && self.lineage.focus_cell_id.is_some() {
                    self.lineage.journal_state = LineageLoadState::Loading;
                    self.lineage.journal_request_needed = true;
                }
                self.lineage.journal_compare_blocker = None;
                self.lineage.promoter_blocker = None;
                self.lineage.journal_compare_request_needed = true;
                self.lineage.relationship_request_needed = true;
                if self.lineage.journal_compare.is_some() {
                    self.lineage.promoter_request_needed = true;
                }
            }
        }
        self.poll_requested = true;
        self.lineage_drive(cx);
        cx.notify();
    }

    /// Explicit player action from the exhausted-stale banner: sends Pause,
    /// waits for the host to report Paused, then builds one fresh generation
    /// on the paused snapshot. Never called automatically.
    pub(crate) fn lineage_pause_and_open(&mut self, cx: &mut Context<Self>) {
        self.lineage.prepare_pause_and_open();
        if self.bridge.status().state != SimState::Paused {
            let _ = self.bridge.pause();
        }
        self.poll_requested = true;
        self.lineage_drive(cx);
        cx.notify();
    }

    pub(crate) fn lineage_toggle_help(&mut self, cx: &mut Context<Self>) {
        self.lineage.help_open = !self.lineage.help_open;
        cx.notify();
    }

    pub(crate) fn lineage_toggle_details(&mut self, cx: &mut Context<Self>) {
        self.lineage.details_open = !self.lineage.details_open;
        cx.notify();
    }

    pub(crate) fn lineage_select_node(&mut self, cell_id: u64, cx: &mut Context<Self>) {
        self.lineage.focus_area = LineageFocusArea::Map;
        self.lineage.select_cell(cell_id);
        self.poll_requested = true;
        self.lineage_drive(cx);
        cx.notify();
    }

    pub(crate) fn lineage_select_event_open_map(&mut self, event_id: u64, cx: &mut Context<Self>) {
        self.lineage.select_event_open_map(event_id);
        self.poll_requested = true;
        self.lineage_drive(cx);
        cx.notify();
    }

    pub(crate) fn lineage_select_journal_row(&mut self, event_id: u64, cx: &mut Context<Self>) {
        self.lineage.selected_event_id = Some(event_id);
        self.lineage.focus_area = LineageFocusArea::JournalList;
        cx.notify();
    }

    pub(crate) fn lineage_pin_selected(&mut self, slot: char, cx: &mut Context<Self>) {
        let Some(cell_id) = self.lineage.focus_cell_id else {
            return;
        };
        self.lineage.pin_anchor(slot, cell_id);
        self.poll_requested = true;
        self.lineage_drive(cx);
        cx.notify();
    }

    pub(crate) fn lineage_pin_cell(&mut self, slot: char, cell_id: u64, cx: &mut Context<Self>) {
        self.lineage.pin_anchor(slot, cell_id);
        self.poll_requested = true;
        self.lineage_drive(cx);
        cx.notify();
    }

    pub(crate) fn lineage_swap_anchors(&mut self, cx: &mut Context<Self>) {
        self.lineage.swap_anchors();
        self.poll_requested = true;
        self.lineage_drive(cx);
        cx.notify();
    }

    pub(crate) fn lineage_set_passport_target(
        &mut self,
        target: PassportCompareTarget,
        cx: &mut Context<Self>,
    ) {
        self.lineage.set_passport_target(target);
        self.poll_requested = true;
        self.lineage_drive(cx);
        cx.notify();
    }

    pub(crate) fn lineage_select_gene(&mut self, gene_index: u16, cx: &mut Context<Self>) {
        self.lineage.select_gene(gene_index);
        self.poll_requested = true;
        self.lineage_drive(cx);
        cx.notify();
    }

    pub(crate) fn lineage_expand_cell(&mut self, cell_id: u64, cx: &mut Context<Self>) {
        self.lineage.request_expand(cell_id);
        self.poll_requested = true;
        self.lineage_drive(cx);
        cx.notify();
    }

    pub(crate) fn lineage_collapse_cell(&mut self, cell_id: u64, cx: &mut Context<Self>) {
        self.lineage.toggle_collapse(cell_id);
        self.lineage.update_layout_cache();
        cx.notify();
    }

    pub(crate) fn lineage_load_more_map(&mut self, cx: &mut Context<Self>) {
        self.lineage.request_map_more();
        self.poll_requested = true;
        self.lineage_drive(cx);
        cx.notify();
    }

    pub(crate) fn lineage_load_more_journal(&mut self, cx: &mut Context<Self>) {
        self.lineage.request_journal_more();
        self.poll_requested = true;
        self.lineage_drive(cx);
        cx.notify();
    }

    pub(crate) fn lineage_load_more_compare(
        &mut self,
        source: CompareSource,
        cx: &mut Context<Self>,
    ) {
        match source {
            CompareSource::Passport => self.lineage.request_passport_compare_more(),
            CompareSource::Journal => self.lineage.request_journal_compare_more(),
        }
        self.poll_requested = true;
        self.lineage_drive(cx);
        cx.notify();
    }

    pub(crate) fn lineage_open_child(&mut self, child_cell_id: u64, cx: &mut Context<Self>) {
        // Division marker/chart click selects the child cell on the map.
        self.lineage.mode = LineageMode::Map;
        self.lineage.focus_area = LineageFocusArea::Map;
        self.lineage.select_cell(child_cell_id);
        self.poll_requested = true;
        self.lineage_drive(cx);
        cx.notify();
    }

    pub(crate) fn lineage_set_promoter_energy(&mut self, raw: i32, cx: &mut Context<Self>) {
        if self.lineage.set_promoter_energy(raw) {
            self.poll_requested = true;
            self.lineage_drive(cx);
            cx.notify();
        }
    }

    pub(crate) fn lineage_reset_map_view(&mut self, cx: &mut Context<Self>) {
        let (vw, vh) = *self.lineage_map_viewport.borrow();
        let layout = self.lineage.layout();
        self.lineage.fit_map_to_viewport(vw, vh, &layout);
        cx.notify();
    }

    pub(crate) fn lineage_zoom_by(&mut self, factor: f32, cx: &mut Context<Self>) {
        let (vw, vh) = *self.lineage_map_viewport.borrow();
        self.lineage.zoom_at(vw * 0.5, vh * 0.5, factor);
        self.lineage.keep_tree_visible(vw, vh);
        cx.notify();
    }

    pub(crate) fn lineage_chart_hover(&mut self, x_fraction: f32, cx: &mut Context<Self>) {
        let Some(index) = self.lineage.energy_point_for_x(x_fraction) else {
            return;
        };
        if self.lineage.energy_hover_index != Some(index) {
            self.lineage.energy_hover_index = Some(index);
            cx.notify();
        }
    }

    pub(crate) fn lineage_chart_leave(&mut self, cx: &mut Context<Self>) {
        if self.lineage.energy_hover_index.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn lineage_chart_select(&mut self, index: usize, cx: &mut Context<Self>) {
        self.lineage.focus_area = LineageFocusArea::EnergyChart;
        self.lineage.energy_selected_index = Some(index);
        self.lineage.energy_hover_index = Some(index);
        cx.notify();
    }

    pub(crate) fn lineage_chart_activate_selected(&mut self, cx: &mut Context<Self>) {
        let Some((_, point)) = self.lineage.energy_active_point() else {
            return;
        };
        if let Some(marker) = self.lineage.energy_division_near_point(&point)
            && let Some(child) = marker.child_cell_id
        {
            self.lineage_open_child(child, cx);
        }
    }

    fn lineage_chart_fraction_at(&self, window_x: f32) -> Option<f32> {
        let bounds = *self.lineage_chart_bounds.borrow();
        let (bx, _, bw, _) = bounds?;
        if bw <= 1.0 {
            return None;
        }
        Some(((window_x - bx) / bw).clamp(0.0, 1.0))
    }

    pub(crate) fn lineage_chart_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        if self.ui.overlay != Overlay::LineageExplorer {
            return;
        }
        if let Some(fraction) = self.lineage_chart_fraction_at(event.position.x.as_f32())
            && let Some(index) = self.lineage.energy_point_for_x(fraction)
            && self.lineage.energy_hover_index != Some(index)
        {
            self.lineage.energy_hover_index = Some(index);
            cx.notify();
        }
    }

    pub(crate) fn lineage_chart_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        if let Some(fraction) = self.lineage_chart_fraction_at(event.position.x.as_f32())
            && let Some(index) = self.lineage.energy_point_for_x(fraction)
        {
            self.lineage_chart_select(index, cx);
        }
    }

    // ------------------------------------------------------------------
    // Keyboard handling
    // ------------------------------------------------------------------

    pub(crate) fn lineage_handle_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        let lower = key.to_ascii_lowercase();
        if self.lineage.awaiting_recovery() {
            if key == "escape" {
                self.lineage_close(cx);
            }
            return;
        }
        if self.lineage.mode == LineageMode::Journal
            && self.lineage.focus_area == LineageFocusArea::PromoterSlider
            && self.lineage.selected_journal_gene().is_some()
            && !modifiers.control
            && !modifiers.alt
            && !modifiers.platform
        {
            if self.lineage.promoter_input.is_some() {
                if lower == "tab" {
                    self.lineage.promoter_input = None;
                } else {
                    self.lineage_edit_energy(&lower, cx);
                    return;
                }
            } else if lower == "enter" {
                self.lineage.promoter_input = Some(String::new());
                cx.notify();
                return;
            }
        }
        if key == "escape" {
            self.lineage_close(cx);
            return;
        }
        if !modifiers.control && !modifiers.alt && !modifiers.platform {
            match lower.as_str() {
                "1" => {
                    self.lineage_switch_mode(LineageMode::Map, cx);
                    return;
                }
                "2" => {
                    self.lineage_switch_mode(LineageMode::Journal, cx);
                    return;
                }
                "tab" => {
                    let forward = !modifiers.shift;
                    self.lineage.cycle_focus_area(forward);
                    cx.notify();
                    return;
                }
                "?" | "h" => {
                    self.lineage_toggle_help(cx);
                    return;
                }
                "r" => {
                    self.lineage_retry(cx);
                    return;
                }
                _ => {}
            }
        }
        if self.lineage.help_open && lower == "escape" {
            self.lineage.help_open = false;
            cx.notify();
            return;
        }
        match self.lineage.mode {
            LineageMode::Map if self.lineage.focus_area == LineageFocusArea::EnergyChart => {
                match lower.as_str() {
                    "left" | "down" => {
                        self.lineage.energy_step_selection(-1);
                        cx.notify();
                    }
                    "right" | "up" => {
                        self.lineage.energy_step_selection(1);
                        cx.notify();
                    }
                    "home" => {
                        self.lineage.energy_select_endpoint(false);
                        cx.notify();
                    }
                    "end" => {
                        self.lineage.energy_select_endpoint(true);
                        cx.notify();
                    }
                    "enter" => self.lineage_chart_activate_selected(cx),
                    _ => {
                        self.lineage.focus_area = LineageFocusArea::Map;
                    }
                }
            }
            LineageMode::Map => match lower.as_str() {
                "left" | "right" | "up" | "down" => {
                    if let Some(next) = self.lineage.navigate_map_direction(&lower) {
                        self.lineage_select_node(next, cx);
                    }
                }
                "enter" => {
                    if let Some(focus) = self.lineage.focus_cell_id
                        && self.lineage.node_layout_incomplete(focus)
                    {
                        self.lineage_expand_cell(focus, cx);
                    }
                }
                "a" => self.lineage_pin_selected('a', cx),
                "b" => self.lineage_pin_selected('b', cx),
                "c" => {
                    if let Some(focus) = self.lineage.focus_cell_id {
                        self.lineage_collapse_cell(focus, cx);
                    }
                }
                "e" => {
                    if let Some(focus) = self.lineage.focus_cell_id {
                        self.lineage_expand_cell(focus, cx);
                    }
                }
                "=" | "+" => self.lineage_zoom_by(1.22, cx),
                "-" | "_" => self.lineage_zoom_by(1.0 / 1.22, cx),
                "0" | "f" => self.lineage_reset_map_view(cx),
                _ => {}
            },
            LineageMode::Journal => {
                if self.lineage.focus_area == LineageFocusArea::PromoterSlider
                    && matches!(
                        lower.as_str(),
                        "left" | "right" | "up" | "down" | "pageup" | "pagedown" | "home" | "end"
                    )
                {
                    if self.lineage.promoter_apply_key(&lower) {
                        self.poll_requested = true;
                        self.lineage_drive(cx);
                    }
                    cx.notify();
                    return;
                }
                match lower.as_str() {
                    "up" => {
                        self.lineage.cycle_journal_selection(false);
                        cx.notify();
                    }
                    "down" => {
                        self.lineage.cycle_journal_selection(true);
                        cx.notify();
                    }
                    "home" => {
                        if let Some(first) = self.lineage.journal_events.first() {
                            let id = first.event_id;
                            self.lineage.selected_event_id = Some(id);
                            cx.notify();
                        }
                    }
                    "end" => {
                        if let Some(last) = self.lineage.journal_events.last() {
                            let id = last.event_id;
                            self.lineage.selected_event_id = Some(id);
                            cx.notify();
                        }
                    }
                    "enter" => {
                        if let Some(id) = self.lineage.selected_event_id {
                            self.lineage_select_event_open_map(id, cx);
                        }
                    }
                    "a" | "b" => {
                        if let Some(cell_id) = self.lineage.selected_event_cell() {
                            let slot = lower.chars().next().unwrap_or('a');
                            self.lineage_pin_cell(slot, cell_id, cx);
                        }
                    }
                    "pageup" => {
                        self.lineage.journal_scroll =
                            (self.lineage.journal_scroll - 240.0).max(0.0);
                        cx.notify();
                    }
                    "pagedown" => {
                        self.lineage.journal_scroll += 240.0;
                        cx.notify();
                    }
                    _ => {}
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // Mouse handling (map pan/zoom, slider drag)
    // ------------------------------------------------------------------

    pub(crate) fn lineage_map_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        self.lineage_pan_drag = Some((event.position.x.as_f32(), event.position.y.as_f32()));
        self.lineage.focus_area = LineageFocusArea::Map;
        cx.notify();
    }

    pub(crate) fn lineage_map_scroll(
        &mut self,
        event: &ScrollEvent,
        (origin_x, origin_y): (f32, f32),
        cx: &mut Context<Self>,
    ) {
        let steps = match event.delta {
            ScrollDelta::Lines(delta) => delta.y,
            ScrollDelta::Pixels(delta) => delta.y.as_f32() / 48.0,
        };
        if !steps.is_finite() || steps == 0.0 {
            return;
        }
        // ScrollEvent.position is in window coordinates. The viewport canvas
        // origin is captured separately; fall back to zooming around centre.
        let local_x = event.position.x.as_f32() - origin_x;
        let local_y = event.position.y.as_f32() - origin_y;
        let (vw, vh) = *self.lineage_map_viewport.borrow();
        let local_x = if local_x.is_finite() && local_x >= 0.0 && local_x <= vw {
            local_x
        } else {
            vw * 0.5
        };
        let local_y = if local_y.is_finite() && local_y >= 0.0 && local_y <= vh {
            local_y
        } else {
            vh * 0.5
        };
        let base = if steps > 0.0 {
            1.12f32
        } else {
            1.0f32 / 1.12f32
        };
        let factor = base.powf(steps.abs().min(4.0));
        self.lineage.zoom_at(local_x, local_y, factor);
        self.lineage.keep_tree_visible(vw, vh);
        cx.notify();
    }

    fn lineage_edit_energy(&mut self, key: &str, cx: &mut Context<Self>) {
        let slider = self.lineage.promoter_slider();
        let Some(input) = self.lineage.promoter_input.as_mut() else {
            return;
        };
        match key {
            "escape" => self.lineage.promoter_input = None,
            "enter" => {
                if let Some(raw) = slider.parse_input(input) {
                    self.lineage_set_promoter_energy(raw, cx);
                }
            }
            "backspace" => {
                input.pop();
            }
            "delete" => input.clear(),
            "-" if input.is_empty() => input.push('-'),
            "." | "," | "decimal" if !input.contains(['.', ',']) => {
                if input.is_empty() || input == "-" {
                    input.push('0');
                }
                input.push(if key == "," { ',' } else { '.' });
            }
            key if key.len() == 1 && key.as_bytes()[0].is_ascii_digit() && input.len() < 9 => {
                input.push_str(key);
            }
            _ => {}
        }
        cx.notify();
    }

    pub(crate) fn lineage_slider_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        self.lineage.focus_area = LineageFocusArea::PromoterSlider;
        self.lineage.promoter_input = None;
        self.lineage_slider_drag = true;
        self.lineage_apply_slider_pointer(event.position.x.as_f32(), cx);
        cx.notify();
    }

    fn lineage_apply_slider_pointer(&mut self, window_x: f32, cx: &mut Context<Self>) {
        let bounds = *self.lineage_slider_bounds.borrow();
        let Some((bx, _, bw, _)) = bounds else {
            return;
        };
        if bw <= 1.0 {
            return;
        }
        let fraction = ((window_x - bx) / bw).clamp(0.0, 1.0);
        let value = self.lineage.promoter_slider().value_for_fraction(fraction);
        self.lineage_set_promoter_energy(value, cx);
    }

    pub(crate) fn lineage_root_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.ui.overlay != Overlay::LineageExplorer {
            return false;
        }
        if let Some((last_x, last_y)) = self.lineage_pan_drag {
            if event.pressed_button != Some(MouseButton::Left) {
                self.lineage_pan_drag = None;
                return false;
            }
            let dx = event.position.x.as_f32() - last_x;
            let dy = event.position.y.as_f32() - last_y;
            if dx != 0.0 || dy != 0.0 {
                self.lineage.pan_by_screen_delta(dx, dy);
                let (vw, vh) = *self.lineage_map_viewport.borrow();
                self.lineage.keep_tree_visible(vw, vh);
                self.lineage_pan_drag =
                    Some((event.position.x.as_f32(), event.position.y.as_f32()));
                cx.notify();
            }
            return true;
        }
        if self.lineage_slider_drag {
            if event.pressed_button != Some(MouseButton::Left) {
                self.lineage_slider_drag = false;
                return false;
            }
            self.lineage_apply_slider_pointer(event.position.x.as_f32(), cx);
            return true;
        }
        false
    }

    pub(crate) fn lineage_root_mouse_up(&mut self, cx: &mut Context<Self>) -> bool {
        if self.ui.overlay != Overlay::LineageExplorer {
            return false;
        }
        let mut consumed = false;
        if self.lineage_pan_drag.take().is_some() {
            consumed = true;
        }
        if self.lineage_slider_drag {
            self.lineage_slider_drag = false;
            consumed = true;
        }
        if consumed {
            cx.notify();
        }
        consumed
    }

    /// Test helper: click a node at local map coordinates (world picking via
    /// the same screen transform used by the renderer).
    pub(crate) fn lineage_click_map_at(
        &mut self,
        local_x: f32,
        local_y: f32,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let hit = self.lineage.hit_test_screen(local_x, local_y);
        if let Some(cell_id) = hit {
            self.lineage_select_node(cell_id, cx);
        }
        hit
    }
}

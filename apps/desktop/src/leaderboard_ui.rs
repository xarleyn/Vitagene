//! Desktop integration for the standalone Leaderboard / Hall of Fame UI
//! (VIT-142).
//!
//! The reusable headless controller and GPUI panel live in
//! `vitagene-ui-leaderboard`. This module owns only the desktop glue:
//! `Overlay::Leaderboard`, snapshot/time feeding, read-only `SimBridge`
//! v2-query transport with request correlation, typed `LeaderboardAction`
//! routing into existing panels (Genome Lab, Timeline, World Browser, follow
//! selection) and the i18n/localized overlay shell.

#[allow(unused_imports)]
use crate::*;

use std::collections::BTreeMap;
use std::time::Instant;

use crate::sim_bridge::V2BridgeError;
use crate::world_browser::WorldBrowserTab;
use gpui::{AnyElement, Context, Entity, Role, Subscription};
use vitagene_protocol::sim::SimErrorCode;
use vitagene_ui_leaderboard::{
    LeaderboardAction, LeaderboardLanguage, LeaderboardModel, LeaderboardPanel,
    LeaderboardRequestsQueued, LeaderboardSnapshotMode, LeaderboardStatus, LeaderboardThrottle,
};

/// Desktop-owned leaderboard panel entity and v2 query correlation state.
pub(crate) struct LeaderboardDesktopState {
    pub(crate) panel: Entity<LeaderboardPanel>,
    /// Bridge request id (`u128`) → standalone model request id (`u64`).
    pub(crate) pending: BTreeMap<u128, u64>,
    /// Correlated v2 replies queued by `handle_v2_reply` for the next drive.
    pub(crate) incoming: Vec<V2Reply>,
    /// Logical clock origin for `LeaderboardModel` throttling (ms).
    pub(crate) started_at: Instant,
    /// Keep the runtime pump alive for pending throttled refreshes.
    pub(crate) keep_driving: bool,
    /// GPUI subscriptions forwarding panel requests/actions (kept alive).
    pub(crate) _subscriptions: Vec<Subscription>,
}

impl LeaderboardDesktopState {
    pub(crate) fn new(cx: &mut Context<DesktopRuntime>, language: Language) -> Self {
        let panel_language = leaderboard_language(language);
        let panel = cx.new(|cx| {
            let mut model = LeaderboardModel::with_language(panel_language);
            model.set_throttle(LeaderboardThrottle::default());
            LeaderboardPanel::new(model, cx)
        });
        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe(
            &panel,
            |this: &mut DesktopRuntime, _panel, action: &LeaderboardAction, cx| {
                this.handle_leaderboard_action(action.clone(), cx);
            },
        ));
        subscriptions.push(cx.subscribe(
            &panel,
            |this: &mut DesktopRuntime, _panel, _event: &LeaderboardRequestsQueued, cx| {
                this.poll_requested = true;
                cx.notify();
            },
        ));
        Self {
            panel,
            pending: BTreeMap::new(),
            incoming: Vec::new(),
            started_at: Instant::now(),
            keep_driving: false,
            _subscriptions: subscriptions,
        }
    }
}

pub(crate) const fn leaderboard_language(language: Language) -> LeaderboardLanguage {
    match language {
        Language::En => LeaderboardLanguage::En,
        Language::Ru => LeaderboardLanguage::Ru,
    }
}

impl DesktopRuntime {
    fn leaderboard_now_ms(&self, now: Instant) -> u64 {
        let millis = now
            .saturating_duration_since(self.leaderboard.started_at)
            .as_millis();
        u64::try_from(millis).unwrap_or(u64::MAX)
    }

    fn leaderboard_snapshot(&self) -> Option<SnapshotRefV1> {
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

    /// Keep the standalone panel's local EN/RU dictionary aligned with the
    /// desktop UI language. Cheap no-op when already in sync.
    pub(crate) fn sync_leaderboard_language(&mut self, cx: &mut Context<Self>) {
        let target = leaderboard_language(self.ui.language);
        let panel = self.leaderboard.panel.clone();
        let current = panel.read_with(cx, |panel, _| panel.model().language());
        if current != target {
            panel.update(cx, |panel, cx| panel.set_language(target, cx));
        }
    }

    /// Open (or toggle closed) the Leaderboard / Hall of Fame overlay.
    pub(crate) fn open_leaderboard(&mut self, cx: &mut Context<Self>) {
        if self.ui.overlay == Overlay::Leaderboard {
            self.ui.close_overlay();
            cx.notify();
            return;
        }
        self.ui.open_overlay(Overlay::Leaderboard);
        self.sync_leaderboard_language(cx);
        self.leaderboard_drive(cx);
        cx.notify();
    }

    /// True while the runtime pump should keep driving leaderboard replies or
    /// throttled refresh scheduling.
    pub(crate) fn leaderboard_has_pending_work(&self) -> bool {
        self.leaderboard.keep_driving
            || !self.leaderboard.pending.is_empty()
            || !self.leaderboard.incoming.is_empty()
    }

    /// Drain incoming replies/outgoing requests, update the live snapshot,
    /// poll throttling and transport queued `LeaderboardRequest` payloads
    /// through the existing `SimBridge::v2_query` mechanism.
    pub(crate) fn leaderboard_drive(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let now_ms = self.leaderboard_now_ms(now);
        let panel = self.leaderboard.panel.clone();
        self.sync_leaderboard_language(cx);
        let overlay_open = self.ui.overlay == Overlay::Leaderboard;

        // A new bridge may reuse request IDs. Discard old correlations even
        // while the overlay is closed, before processing any incoming replies.
        let snapshot = self.leaderboard_snapshot();
        let changed = panel.read_with(cx, |panel, _| {
            panel
                .model()
                .latest_live_snapshot()
                .is_some_and(|previous| {
                    snapshot.as_ref().is_none_or(|current| {
                        current.world_epoch != previous.world_epoch
                            || current.branch_id != previous.branch_id
                    })
                })
        });
        if changed {
            self.leaderboard.pending.clear();
            self.leaderboard.incoming.clear();
            panel.update(cx, |panel, cx| panel.reset_world_context(cx));
        }
        if overlay_open && let Some(snapshot) = snapshot {
            panel.update(cx, |panel, cx| {
                panel.update_live_snapshot(snapshot, now_ms, cx);
            });
        }

        // Apply replies correlated in `handle_v2_reply`.
        let incoming = std::mem::take(&mut self.leaderboard.incoming);
        for reply in incoming {
            if let Some(model_request_id) = self.leaderboard.pending.remove(&reply.request_id) {
                self.apply_leaderboard_reply(model_request_id, reply, cx);
            }
        }

        // Advance throttled refresh scheduling using the logical clock.
        if overlay_open {
            panel.update(cx, |panel, cx| {
                let _ = panel.poll_refresh(now_ms, cx);
            });
        }

        // Drain and submit any requests produced by open/filter/sort/refresh/
        // pagination/transient-stale state changes.
        let requests = panel.update(cx, |panel, _cx| panel.take_requests());
        for request in requests {
            let model_request_id = request.request_id;
            let payload = request.payload();
            match self.bridge.v2_query(payload) {
                Ok(bridge_request_id) => {
                    self.leaderboard
                        .pending
                        .insert(bridge_request_id, model_request_id);
                    self.poll_requested = true;
                }
                Err(error) => {
                    self.apply_leaderboard_transport_error(model_request_id, error, cx);
                }
            }
        }

        let loading = overlay_open
            && panel.read_with(cx, |panel, _| {
                panel.model().status() == LeaderboardStatus::Loading
            });
        self.leaderboard.keep_driving = loading || !self.leaderboard.pending.is_empty();
        if self.leaderboard.keep_driving {
            self.poll_requested = true;
        }
    }

    fn apply_leaderboard_reply(
        &mut self,
        model_request_id: u64,
        reply: V2Reply,
        cx: &mut Context<Self>,
    ) {
        let lang = self.ui.language;
        let panel = self.leaderboard.panel.clone();
        match reply.result {
            Ok(V2BridgeResult::Leaderboard(page)) => {
                panel.update(cx, |panel, cx| {
                    let _ = panel.accept_page(model_request_id, *page, cx);
                });
            }
            Ok(_) => {
                let message = tr(lang, "leaderboard.unexpected_reply");
                panel.update(cx, |panel, cx| {
                    let _ = panel.accept_error(model_request_id, message, cx);
                });
            }
            Err(error) => {
                let transient = error.is_core(SimErrorCode::StaleSnapshot)
                    || error.is_core(SimErrorCode::StaleEpoch)
                    || error.is_core(SimErrorCode::RevisionConflict)
                    || error.is_core(SimErrorCode::Busy);
                let mode = panel.read_with(cx, |panel, _| panel.model().snapshot_mode());
                let reason = tr_fmt(
                    lang,
                    "leaderboard.query_error",
                    &[&error.code_name(), error.detail()],
                );
                if transient && mode == LeaderboardSnapshotMode::Live {
                    panel.update(cx, |panel, cx| {
                        let _ = panel.accept_transient_stale(model_request_id, cx);
                    });
                } else if matches!(
                    error,
                    V2BridgeError::Sim(ref error)
                        if error.code == SimErrorCode::CheckpointUnavailable
                            || error.code == SimErrorCode::UnsupportedVersion
                ) {
                    panel.update(cx, |panel, cx| {
                        let _ = panel.accept_unavailable(model_request_id, reason, cx);
                    });
                } else {
                    panel.update(cx, |panel, cx| {
                        let _ = panel.accept_error(model_request_id, reason, cx);
                    });
                }
            }
        }
        self.poll_requested = true;
        cx.notify();
    }

    fn apply_leaderboard_transport_error(
        &mut self,
        model_request_id: u64,
        error: V2BridgeError,
        cx: &mut Context<Self>,
    ) {
        let lang = self.ui.language;
        let panel = self.leaderboard.panel.clone();
        let reason = tr_fmt(
            lang,
            "leaderboard.query_error",
            &[&error.code_name(), error.detail()],
        );
        if matches!(
            error,
            V2BridgeError::Sim(ref error)
                if error.code == SimErrorCode::CheckpointUnavailable
                    || error.code == SimErrorCode::UnsupportedVersion
        ) {
            panel.update(cx, |panel, cx| {
                let _ = panel.accept_unavailable(model_request_id, reason, cx);
            });
        } else {
            panel.update(cx, |panel, cx| {
                let _ = panel.accept_error(model_request_id, reason, cx);
            });
        }
        self.leaderboard.keep_driving = false;
        self.poll_requested = true;
        cx.notify();
    }

    /// Route one typed panel action into existing desktop surfaces without
    /// mutating simulation state.
    pub(crate) fn handle_leaderboard_action(
        &mut self,
        action: LeaderboardAction,
        cx: &mut Context<Self>,
    ) {
        let now = Instant::now();
        if let Some(origin) = action.snapshot() {
            let status = self.bridge.status();
            if status.world_epoch != Some(origin.world_epoch)
                || status.branch_id != Some(origin.branch_id)
                || self.frames.current_frame.as_ref().is_none_or(|frame| {
                    frame.world_epoch != origin.world_epoch
                        || frame.branch_id != origin.branch_id
                        || status.world_id != Some(frame.world_id)
                })
            {
                self.leaderboard_drive(cx);
                cx.notify();
                return;
            }
        }
        match action {
            LeaderboardAction::Close => {
                self.close_overlay(cx);
            }
            LeaderboardAction::OpenGenomeLab {
                genome, cell_id, ..
            } => {
                self.ui.close_overlay();
                if self
                    .frames
                    .current_frame
                    .as_ref()
                    .is_some_and(|frame| find_cell(frame, cell_id).is_some())
                {
                    self.select_cell(cell_id);
                    self.request_genome_view(&genome);
                }
                self.genome_lab_ensure_surface(cx);
                self.genome_lab_request_cell_import(cell_id, genome, cx);
                cx.notify();
            }
            LeaderboardAction::ShowOnTimeline { cell_id, .. } => {
                self.ui.close_overlay();
                let cell_live = self
                    .frames
                    .current_frame
                    .as_ref()
                    .is_some_and(|frame| find_cell(frame, cell_id).is_some());
                if cell_live {
                    self.select_cell(cell_id);
                    self.focus_selection(cx);
                } else {
                    let id = cell_id.to_string();
                    self.navigation_notice_localized(
                        "leaderboard.notice.timeline_cell_missing",
                        &[&id],
                        now,
                    );
                }
                self.open_timeline(cx);
                cx.notify();
            }
            LeaderboardAction::ShowInLineage { lineage_id, .. } => {
                self.ui.close_overlay();
                let found = self
                    .world_browser
                    .lineage_nodes
                    .iter()
                    .any(|node| node.lineage_id == lineage_id);
                let lineage_loaded = self.world_browser.lineage_loaded
                    || !self.world_browser.lineage_nodes.is_empty();
                self.open_world_browser(cx);
                // Open requests reset lineage selection when they start loading;
                // apply the requested lineage node after opening.
                self.world_browser.tab = WorldBrowserTab::Lineage;
                self.world_browser_select_node_action(lineage_id, cx);
                if lineage_loaded && !found {
                    let id = lineage_id.to_string();
                    self.navigation_notice_localized(
                        "leaderboard.notice.lineage_missing",
                        &[&id],
                        now,
                    );
                }
                cx.notify();
            }
            LeaderboardAction::FollowCell { cell_id, .. } => {
                self.ui.close_overlay();
                let cell_live = self
                    .frames
                    .current_frame
                    .as_ref()
                    .is_some_and(|frame| find_cell(frame, cell_id).is_some());
                if !cell_live {
                    let id = cell_id.to_string();
                    self.navigation_notice_localized(
                        "leaderboard.notice.follow_unavailable",
                        &[&id],
                        now,
                    );
                    cx.notify();
                    return;
                }
                self.select_cell(cell_id);
                if self.ui.follow_selection {
                    // Already following this exact live cell; just re-center.
                    self.focus_selection(cx);
                } else {
                    self.toggle_follow_selection(cx);
                }
                cx.notify();
            }
        }
    }

    /// Leaderboard overlay shell rendered inside the shared modal backdrop.
    pub(crate) fn leaderboard_overlay(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lang = self.ui.language;
        let size = vitagene_ui_leaderboard::panel::leaderboard_overlay_size(window);
        let card = div()
            .id("leaderboard-overlay")
            .debug_selector(|| "leaderboard-overlay".to_owned())
            .accessibility_id("leaderboard-overlay")
            .role(Role::Dialog)
            .aria_label(tr(lang, "leaderboard.title"))
            .aria_description(tr(lang, "leaderboard.subtitle"))
            .w(size.width)
            .h(size.height)
            .flex_none()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded_md()
            .border_2()
            .border_color(rgb(CYAN))
            .bg(rgb(PANEL))
            .child(self.leaderboard.panel.clone());
        self.modal_backdrop(cx, card, |this, cx| this.close_overlay(cx))
    }
}

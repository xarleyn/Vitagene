#[allow(unused_imports)]
use super::*;

// ---------------------------------------------------------------------------
// Timeline state machine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineState {
    pub tab: TimelineTab,
    pub focus: TimelineFocus,
    pub value_mode: ValueMode,
    pub event_filter: EventLogFilter,
    pub active_world: Option<WorldId>,
    pub active_branch: Option<BranchId>,
    pub active_epoch: Option<u64>,
    pub active_tick: u64,
    pub active_revision: u64,
    pub host_state: SimState,
    pub checkpoint_support: CheckpointSupport,
    pub waiting_for_snapshot: bool,

    // Analytics
    pub analytics_view: Option<AnalyticsViewV1>,
    pub analytics_state: TimelineLoadState,
    pub analytics_error: Option<V2BridgeError>,
    pub analytics_request: Option<u128>,
    pub analytics_from_tick: Option<u64>,
    pub analytics_to_tick: Option<u64>,
    pub analytics_max_samples: u32,

    // Milestones
    pub milestones_events: Vec<MilestoneEventV1>,
    pub milestones_detector: Option<DetectorStateV1>,
    pub milestones_snapshot: Option<SnapshotRefV1>,
    pub milestones_next_cursor: Option<Vec<u8>>,
    pub milestones_loaded: bool,
    pub milestones_loading_more: bool,
    pub milestones_state: TimelineLoadState,
    pub milestones_error: Option<V2BridgeError>,
    pub milestones_request: Option<u128>,

    // Event Log / lineage
    pub lineage_nodes: Vec<LineageNodeV1>,
    pub lineage_events: Vec<vitagene_protocol::sim_v2_queries::LineageEventV1>,
    pub lineage_snapshot: Option<SnapshotRefV1>,
    pub lineage_next_cursor: Option<Vec<u8>>,
    pub lineage_loaded: bool,
    pub lineage_loading_more: bool,
    pub lineage_state: TimelineLoadState,
    pub lineage_error: Option<V2BridgeError>,
    pub lineage_request: Option<u128>,

    // World metadata / branches
    pub branches_view: Option<BranchesViewV1>,
    // Keep each wire view within its page limit. Only the UI spans pages.
    pub earlier_branches: Vec<vitagene_protocol::sim_v2_queries::BranchSummaryV1>,
    branch_page_ready: bool,
    pub branches_state: TimelineLoadState,
    pub branches_error: Option<V2BridgeError>,
    pub branches_request: Option<u128>,

    pub(super) pending: Vec<(u128, TimelineQueryKind)>,
    pub(super) refresh_needed: bool,
}

impl Default for TimelineState {
    fn default() -> Self {
        Self::new()
    }
}

impl TimelineState {
    pub fn new() -> Self {
        Self {
            tab: TimelineTab::Analytics,
            focus: TimelineFocus::Tabs,
            value_mode: ValueMode::Raw,
            event_filter: EventLogFilter::All,
            active_world: None,
            active_branch: None,
            active_epoch: None,
            active_tick: 0,
            active_revision: 0,
            host_state: SimState::Paused,
            checkpoint_support: CheckpointSupport::Unavailable(
                "timeline opened before the bridge status was available".to_owned(),
            ),
            waiting_for_snapshot: false,
            analytics_view: None,
            analytics_state: TimelineLoadState::Idle,
            analytics_error: None,
            analytics_request: None,
            analytics_from_tick: None,
            analytics_to_tick: None,
            analytics_max_samples: TIMELINE_ANALYTICS_MAX_SAMPLES,
            milestones_events: Vec::new(),
            milestones_detector: None,
            milestones_snapshot: None,
            milestones_next_cursor: None,
            milestones_loaded: false,
            milestones_loading_more: false,
            milestones_state: TimelineLoadState::Idle,
            milestones_error: None,
            milestones_request: None,
            lineage_nodes: Vec::new(),
            lineage_events: Vec::new(),
            lineage_snapshot: None,
            lineage_next_cursor: None,
            lineage_loaded: false,
            lineage_loading_more: false,
            lineage_state: TimelineLoadState::Idle,
            lineage_error: None,
            lineage_request: None,
            branches_view: None,
            earlier_branches: Vec::new(),
            branch_page_ready: false,
            branches_state: TimelineLoadState::Idle,
            branches_error: None,
            branches_request: None,
            pending: Vec::new(),
            refresh_needed: false,
        }
    }

    pub fn clear_data(&mut self) {
        self.pending.clear();
        self.waiting_for_snapshot = false;
        self.analytics_view = None;
        self.analytics_state = TimelineLoadState::Idle;
        self.analytics_error = None;
        self.analytics_request = None;
        self.milestones_events.clear();
        self.milestones_detector = None;
        self.milestones_snapshot = None;
        self.milestones_next_cursor = None;
        self.milestones_loaded = false;
        self.milestones_loading_more = false;
        self.milestones_state = TimelineLoadState::Idle;
        self.milestones_error = None;
        self.milestones_request = None;
        self.lineage_nodes.clear();
        self.lineage_events.clear();
        self.lineage_snapshot = None;
        self.lineage_next_cursor = None;
        self.lineage_loaded = false;
        self.lineage_loading_more = false;
        self.lineage_state = TimelineLoadState::Idle;
        self.lineage_error = None;
        self.lineage_request = None;
        self.branches_view = None;
        self.earlier_branches.clear();
        self.branch_page_ready = false;
        self.branches_state = TimelineLoadState::Idle;
        self.branches_error = None;
        self.branches_request = None;
    }

    /// Observes authoritative host context. A world/branch/epoch change clears
    /// all cached query data (including stale cursors) and requests a refresh.
    /// Returns true when an existing context changed.
    #[allow(clippy::too_many_arguments)]
    pub fn observe_context(
        &mut self,
        world_id: Option<WorldId>,
        branch_id: Option<BranchId>,
        world_epoch: Option<u64>,
        tick: u64,
        revision: u64,
        host_state: SimState,
        checkpoint_support: CheckpointSupport,
    ) -> bool {
        self.host_state = host_state;
        self.checkpoint_support = checkpoint_support;
        self.active_tick = tick;
        self.active_revision = revision;
        let (Some(world), Some(branch), Some(epoch)) = (world_id, branch_id, world_epoch) else {
            return false;
        };
        let had_context = self.active_world.is_some();
        let changed = had_context
            && (self.active_world != Some(world)
                || self.active_branch != Some(branch)
                || self.active_epoch != Some(epoch));
        self.active_world = Some(world);
        self.active_branch = Some(branch);
        self.active_epoch = Some(epoch);
        if changed {
            self.clear_data();
            self.refresh_needed = true;
        }
        changed
    }

    pub fn is_available(&self) -> bool {
        self.checkpoint_support.is_available()
    }

    pub fn request_refresh(&mut self) {
        self.refresh_needed = true;
    }

    pub fn take_refresh_needed(&mut self) -> bool {
        let needed = self.refresh_needed;
        self.refresh_needed = false;
        needed
    }

    pub fn needs_attention(&self) -> bool {
        self.refresh_needed || self.waiting_for_snapshot
    }

    pub fn has_pending_requests(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn mark_waiting_for_snapshot(&mut self) {
        self.waiting_for_snapshot = true;
    }

    pub fn clear_waiting_for_snapshot(&mut self) {
        self.waiting_for_snapshot = false;
    }

    pub fn is_pending(&self, request_id: u128) -> bool {
        self.pending
            .iter()
            .any(|(pending, _)| *pending == request_id)
    }

    pub fn take_pending(&mut self, request_id: u128) -> Option<TimelineQueryKind> {
        let index = self
            .pending
            .iter()
            .position(|(pending, _)| *pending == request_id)?;
        Some(self.pending.remove(index).1)
    }

    pub fn mark_request(&mut self, kind: TimelineQueryKind, request_id: u128) {
        self.waiting_for_snapshot = false;
        if kind == TimelineQueryKind::Branches {
            self.pending
                .retain(|(_, pending)| *pending != TimelineQueryKind::Branches);
            self.earlier_branches.clear();
            self.branch_page_ready = false;
        }
        self.pending.push((request_id, kind));
        match kind {
            TimelineQueryKind::Analytics => {
                self.analytics_request = Some(request_id);
                self.analytics_state = TimelineLoadState::Loading;
                self.analytics_error = None;
                self.analytics_view = None;
            }
            TimelineQueryKind::Milestones => {
                self.milestones_request = Some(request_id);
                self.milestones_state = TimelineLoadState::Loading;
                self.milestones_error = None;
                self.milestones_events.clear();
                self.milestones_detector = None;
                self.milestones_snapshot = None;
                self.milestones_next_cursor = None;
                self.milestones_loaded = false;
                self.milestones_loading_more = false;
            }
            TimelineQueryKind::MilestonesMore => {
                self.milestones_request = Some(request_id);
                self.milestones_loading_more = true;
                self.milestones_error = None;
            }
            TimelineQueryKind::Lineage => {
                self.lineage_request = Some(request_id);
                self.lineage_state = TimelineLoadState::Loading;
                self.lineage_error = None;
                self.lineage_nodes.clear();
                self.lineage_events.clear();
                self.lineage_snapshot = None;
                self.lineage_next_cursor = None;
                self.lineage_loaded = false;
                self.lineage_loading_more = false;
            }
            TimelineQueryKind::LineageMore => {
                self.lineage_request = Some(request_id);
                self.lineage_loading_more = true;
                self.lineage_error = None;
            }
            TimelineQueryKind::Branches => {
                self.branches_request = Some(request_id);
                self.branches_state = TimelineLoadState::Loading;
                self.branches_error = None;
                self.branches_view = None;
            }
        }
    }

    pub fn mark_next_branch_page(&mut self, request_id: u128) {
        self.pending.push((request_id, TimelineQueryKind::Branches));
        self.branches_request = Some(request_id);
        self.branches_state = TimelineLoadState::Loading;
    }

    pub fn take_branch_page(&mut self) -> Option<&BranchesViewV1> {
        if !std::mem::take(&mut self.branch_page_ready) {
            return None;
        }
        self.branches_view.as_ref()
    }

    fn branch_page_matches(&self, page: &BranchesViewV1) -> bool {
        self.active_world.is_none_or(|id| id == page.world.world_id)
            && self
                .active_epoch
                .is_none_or(|epoch| epoch == page.snapshot.world_epoch)
            && self
                .active_branch
                .is_none_or(|id| id == page.current_branch_id)
            && page.current_branch_id == page.snapshot.branch_id
            && (page.next_cursor.is_none() || !page.branches.is_empty())
            && self.branches_view.as_ref().is_none_or(|previous| {
                previous.snapshot == page.snapshot
                    && previous.world == page.world
                    && previous.next_cursor.is_some()
                    && previous.next_cursor != page.next_cursor
                    && previous
                        .branches
                        .last()
                        .zip(page.branches.first())
                        .is_some_and(|(last, first)| last.branch_id < first.branch_id)
            })
    }

    pub(super) fn apply_send_error(&mut self, kind: TimelineQueryKind, error: V2BridgeError) {
        let state = query_error_state(&error);
        match kind {
            TimelineQueryKind::Analytics => {
                self.analytics_request = None;
                self.analytics_error = Some(error);
                self.analytics_state = state;
            }
            TimelineQueryKind::Milestones => {
                self.milestones_request = None;
                self.milestones_error = Some(error);
                self.milestones_state = state;
            }
            TimelineQueryKind::MilestonesMore => {
                self.milestones_request = None;
                self.milestones_loading_more = false;
                self.milestones_error = Some(error);
                if self.milestones_events.is_empty() {
                    self.milestones_state = state;
                }
            }
            TimelineQueryKind::Lineage => {
                self.lineage_request = None;
                self.lineage_error = Some(error);
                self.lineage_state = state;
            }
            TimelineQueryKind::LineageMore => {
                self.lineage_request = None;
                self.lineage_loading_more = false;
                self.lineage_error = Some(error);
                if self.lineage_events.is_empty() {
                    self.lineage_state = state;
                }
            }
            TimelineQueryKind::Branches => {
                self.branches_request = None;
                self.branches_error = Some(error);
                self.branches_state = state;
            }
        }
    }

    pub fn on_send_error(&mut self, kind: TimelineQueryKind, error: V2BridgeError) {
        self.apply_send_error(kind, error);
    }

    /// Feeds one correlated `SimBridge` v2 reply into the matching slot.
    /// Returns false for unsolicited/late request ids (ignored).
    pub fn on_query_reply(
        &mut self,
        request_id: u128,
        result: Result<V2BridgeResult, V2BridgeError>,
    ) -> bool {
        let Some(kind) = self.take_pending(request_id) else {
            return false;
        };
        let append = matches!(
            kind,
            TimelineQueryKind::MilestonesMore | TimelineQueryKind::LineageMore
        );
        match kind {
            TimelineQueryKind::Analytics => {
                self.analytics_request = None;
                match result {
                    Ok(V2BridgeResult::Analytics(view)) => match view.validate() {
                        Ok(()) => {
                            let empty = view.samples.is_empty();
                            self.analytics_view = Some(*view);
                            self.analytics_error = None;
                            self.analytics_state = if empty {
                                TimelineLoadState::Empty
                            } else {
                                TimelineLoadState::Loaded
                            };
                        }
                        Err(error) => {
                            self.analytics_view = None;
                            self.analytics_error = Some(unexpected_query(&format!(
                                "invalid AnalyticsViewV1: {error}"
                            )));
                            self.analytics_state = TimelineLoadState::Error;
                        }
                    },
                    Ok(other) => {
                        self.analytics_view = None;
                        self.analytics_error = Some(unexpected_query(&format!(
                            "GetAnalytics returned an unexpected bridge payload: {}",
                            bridge_result_name(&other)
                        )));
                        self.analytics_state = TimelineLoadState::Error;
                    }
                    Err(error) => {
                        self.analytics_view = None;
                        self.analytics_state = query_error_state(&error);
                        self.analytics_error = Some(error);
                    }
                }
            }
            TimelineQueryKind::Milestones | TimelineQueryKind::MilestonesMore => {
                self.milestones_request = None;
                self.milestones_loading_more = false;
                match result {
                    Ok(V2BridgeResult::Milestones(view)) => match view.validate() {
                        Ok(()) => {
                            let view = *view;
                            if append {
                                let last_key = self
                                    .milestones_events
                                    .iter()
                                    .map(|event| (event.tick, event.sequence))
                                    .max();
                                for event in view.events {
                                    let key = (event.tick, event.sequence);
                                    if last_key.is_none_or(|last| key > last)
                                        && !self.milestones_events.iter().any(|existing| {
                                            (existing.tick, existing.sequence) == key
                                        })
                                    {
                                        self.milestones_events.push(event);
                                    }
                                }
                            } else {
                                self.milestones_events = view.events;
                            }
                            if view.detector_state.is_some() {
                                self.milestones_detector = view.detector_state;
                            }
                            self.milestones_snapshot = Some(view.snapshot);
                            self.milestones_next_cursor = view.next_cursor;
                            self.milestones_loaded = true;
                            self.milestones_error = None;
                            self.milestones_state = if self.milestones_events.is_empty() {
                                TimelineLoadState::Empty
                            } else {
                                TimelineLoadState::Loaded
                            };
                        }
                        Err(error) => {
                            self.milestones_error = Some(unexpected_query(&format!(
                                "invalid MilestonesResultV1: {error}"
                            )));
                            if self.milestones_events.is_empty() {
                                self.milestones_state = TimelineLoadState::Error;
                            }
                        }
                    },
                    Ok(other) => {
                        self.milestones_error = Some(unexpected_query(&format!(
                            "GetMilestones returned an unexpected bridge payload: {}",
                            bridge_result_name(&other)
                        )));
                        if self.milestones_events.is_empty() {
                            self.milestones_state = TimelineLoadState::Error;
                        }
                    }
                    Err(error) => {
                        self.milestones_error = Some(error.clone());
                        if self.milestones_events.is_empty() {
                            self.milestones_state = query_error_state(&error);
                        }
                    }
                }
            }
            TimelineQueryKind::Lineage | TimelineQueryKind::LineageMore => {
                self.lineage_request = None;
                self.lineage_loading_more = false;
                match result {
                    Ok(V2BridgeResult::Lineage(view)) => match view.validate() {
                        Ok(()) => {
                            let view = *view;
                            if append {
                                for node in view.nodes {
                                    if !self
                                        .lineage_nodes
                                        .iter()
                                        .any(|existing| existing.lineage_id == node.lineage_id)
                                    {
                                        self.lineage_nodes.push(node);
                                    }
                                }
                                let last_key = self
                                    .lineage_events
                                    .iter()
                                    .map(|event| (event.tick, event.sequence))
                                    .max();
                                for event in view.events {
                                    let key = (event.tick, event.sequence);
                                    if last_key.is_none_or(|last| key > last)
                                        && !self.lineage_events.iter().any(|existing| {
                                            (existing.tick, existing.sequence) == key
                                        })
                                    {
                                        self.lineage_events.push(event);
                                    }
                                }
                                self.lineage_nodes.sort_by_key(|node| node.lineage_id);
                                self.lineage_events
                                    .sort_by_key(|event| (event.tick, event.sequence));
                            } else {
                                self.lineage_nodes = view.nodes;
                                self.lineage_events = view.events;
                            }
                            self.lineage_snapshot = Some(view.snapshot);
                            self.lineage_next_cursor = view.next_cursor;
                            self.lineage_loaded = true;
                            self.lineage_error = None;
                            self.lineage_state = if self.lineage_events.is_empty() {
                                TimelineLoadState::Empty
                            } else {
                                TimelineLoadState::Loaded
                            };
                        }
                        Err(error) => {
                            self.lineage_error =
                                Some(unexpected_query(&format!("invalid LineageViewV1: {error}")));
                            if self.lineage_events.is_empty() {
                                self.lineage_state = TimelineLoadState::Error;
                            }
                        }
                    },
                    Ok(other) => {
                        self.lineage_error = Some(unexpected_query(&format!(
                            "GetLineage returned an unexpected bridge payload: {}",
                            bridge_result_name(&other)
                        )));
                        if self.lineage_events.is_empty() {
                            self.lineage_state = TimelineLoadState::Error;
                        }
                    }
                    Err(error) => {
                        self.lineage_error = Some(error.clone());
                        if self.lineage_events.is_empty() {
                            self.lineage_state = query_error_state(&error);
                        }
                    }
                }
            }
            TimelineQueryKind::Branches => {
                self.branches_request = None;
                match result {
                    Ok(V2BridgeResult::Branches(view)) => match view.validate() {
                        Ok(()) if self.branch_page_matches(&view) => {
                            let empty = view.branches.is_empty();
                            if let Some(previous) = self.branches_view.take() {
                                self.earlier_branches.extend(previous.branches);
                            }
                            self.branches_view = Some(*view);
                            self.branch_page_ready = true;
                            self.branches_error = None;
                            self.branches_state = if empty {
                                TimelineLoadState::Empty
                            } else {
                                TimelineLoadState::Loaded
                            };
                        }
                        Ok(()) => {
                            self.branches_error = Some(unexpected_query(
                                "GetBranches returned a mismatched snapshot or non-advancing page",
                            ));
                            self.branches_state = TimelineLoadState::Error;
                        }
                        Err(error) => {
                            self.branches_view = None;
                            self.branches_error = Some(unexpected_query(&format!(
                                "invalid BranchesViewV1: {error}"
                            )));
                            self.branches_state = TimelineLoadState::Error;
                        }
                    },
                    Ok(other) => {
                        self.branches_view = None;
                        self.branches_error = Some(unexpected_query(&format!(
                            "GetBranches returned an unexpected bridge payload: {}",
                            bridge_result_name(&other)
                        )));
                        self.branches_state = TimelineLoadState::Error;
                    }
                    Err(error) => {
                        self.branches_view = None;
                        self.branches_state = query_error_state(&error);
                        self.branches_error = Some(error);
                    }
                }
            }
        }
        true
    }

    pub fn lineage_event_entries(&self, lang: Language) -> Vec<EventLogEntryView> {
        let Some(snapshot) = &self.lineage_snapshot else {
            return Vec::new();
        };
        build_event_log_entries(snapshot, &self.lineage_events, lang, self.event_filter)
    }
}

pub(super) fn bridge_result_name(result: &V2BridgeResult) -> &'static str {
    match result {
        V2BridgeResult::Host(_) => "Host",
        V2BridgeResult::Proposal(_) => "Proposal",
        V2BridgeResult::ProposalPayload(_) => "ProposalPayload",
        V2BridgeResult::Proposals(_) => "Proposals",
        V2BridgeResult::Approval(_) => "Approval",
        V2BridgeResult::Provenance(_) => "Provenance",
        V2BridgeResult::ProvenanceRow(_) => "ProvenanceRow",
        V2BridgeResult::Capabilities(_) => "Capabilities",
        V2BridgeResult::Grant(_) => "Grant",
        V2BridgeResult::Ack => "Ack",
        V2BridgeResult::Quota(_) => "Quota",
        V2BridgeResult::Idempotency(_) => "Idempotency",
        V2BridgeResult::Analytics(_) => "Analytics",
        V2BridgeResult::Milestones(_) => "Milestones",
        V2BridgeResult::Lineage(_) => "Lineage",
        V2BridgeResult::Branches(_) => "Branches",
        V2BridgeResult::Organism(_) => "Organism",
        V2BridgeResult::FieldTiles(_) => "FieldTiles",
        V2BridgeResult::CellVm(_) => "CellVm",
        V2BridgeResult::TraceV2(_) => "TraceV2",
        V2BridgeResult::Phenotype(_) => "Phenotype",
        V2BridgeResult::PhenotypeTable(_) => "PhenotypeTable",
        V2BridgeResult::Leaderboard(_) => "Leaderboard",
        V2BridgeResult::LineageHead(_) => "LineageHead",
        V2BridgeResult::LineageMap(_) => "LineageMap",
        V2BridgeResult::LineageJournal(_) => "LineageJournal",
        V2BridgeResult::GenomeComparison(_) => "GenomeComparison",
        V2BridgeResult::PromoterEvaluation(_) => "PromoterEvaluation",
        V2BridgeResult::LineageRelationship(_) => "LineageRelationship",
        V2BridgeResult::V2Query(_) => "V2Query",
        V2BridgeResult::WorldCatalog(_) => "WorldCatalog",
        V2BridgeResult::WorldVerify(_) => "WorldVerify",
        V2BridgeResult::VgsImportPreview(_) => "VgsImportPreview",
        V2BridgeResult::VgsExportPreview(_) => "VgsExportPreview",
        V2BridgeResult::AiActivity(_) => "AiActivity",
        V2BridgeResult::StateHash(_) => "StateHash",
    }
}

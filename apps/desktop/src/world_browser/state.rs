#[allow(unused_imports)]
use super::*;

/// Full World Browser / Lineage state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldBrowserState {
    pub tab: WorldBrowserTab,
    pub focus: WorldBrowserFocus,
    pub active_world: Option<WorldId>,
    pub active_branch: Option<BranchId>,
    pub active_epoch: Option<u64>,
    pub active_tick: u64,
    pub active_revision: u64,
    pub host_state: SimState,
    pub checkpoint_support: CheckpointSupport,
    pub waiting_for_snapshot: bool,
    pub world_metadata: Option<WorldMetadataViewV1>,

    // Branches (GetBranches v2)
    pub branches_view: Option<BranchesViewV1>,
    pub branches_state: WbLoadState,
    pub branches_error: Option<V2BridgeError>,
    pub branches_request: Option<u128>,
    pub selected_branch: Option<BranchId>,
    pub branch_filter: Option<BranchId>,

    // v1 checkpoint list + detail for the selected branch/checkpoint
    pub branch_checkpoints: Vec<CheckpointSummaryV1>,
    pub branch_checkpoints_next_cursor: Option<Vec<u8>>,
    pub branch_checkpoints_loaded: bool,
    pub branch_checkpoints_loading_more: bool,
    pub branch_checkpoints_state: WbLoadState,
    pub branch_checkpoints_error: Option<V2BridgeError>,
    pub branch_checkpoints_request: Option<u128>,
    pub selected_checkpoint: Option<CheckpointId>,
    pub checkpoint_detail: Option<CheckpointSummaryV1>,
    pub checkpoint_detail_state: WbLoadState,
    pub checkpoint_detail_error: Option<V2BridgeError>,
    pub checkpoint_detail_request: Option<u128>,

    // Repository catalog diagnostics
    pub catalog_snapshot: Option<WorldCatalogSnapshot>,
    pub catalog_state: WbLoadState,
    pub catalog_error: Option<V2BridgeError>,
    pub catalog_request: Option<u128>,
    pub verify_report: Option<WorldVerifyReport>,
    pub verify_state: WbLoadState,
    pub verify_error: Option<V2BridgeError>,
    pub verify_request: Option<u128>,

    // Lineage DAG (GetLineage v2)
    pub lineage_nodes: Vec<LineageNodeV1>,
    pub lineage_events: Vec<LineageEventV1>,
    pub lineage_snapshot: Option<SnapshotRefV1>,
    pub lineage_next_cursor: Option<Vec<u8>>,
    pub lineage_loaded: bool,
    pub lineage_loading_more: bool,
    pub lineage_state: WbLoadState,
    pub lineage_error: Option<V2BridgeError>,
    pub lineage_request: Option<u128>,
    pub selected_node: Option<u64>,

    // Selected node organism view (GetOrganism v2)
    pub organism_view: Option<OrganismViewV1>,
    pub organism_anchor: Option<(u64, u64)>,
    pub organism_state: WbLoadState,
    pub organism_error: Option<V2BridgeError>,
    pub organism_request: Option<u128>,

    // Analytics context (GetAnalytics v2)
    pub analytics_view: Option<AnalyticsViewV1>,
    pub analytics_state: WbLoadState,
    pub analytics_error: Option<V2BridgeError>,
    pub analytics_request: Option<u128>,

    // Staged VGS previews (never mutate)
    pub import_path: String,
    pub export_path: String,
    pub import_collision_policy: vitagene_persistence::ImportCollisionPolicy,
    pub import_head_policy: vitagene_persistence::ImportHeadPolicy,
    pub import_preview: Option<VgsImportPreview>,
    pub import_preview_state: WbLoadState,
    pub import_preview_error: Option<V2BridgeError>,
    pub import_preview_request: Option<u128>,
    pub export_preview: Option<VgsExportPreview>,
    pub export_preview_state: WbLoadState,
    pub export_preview_error: Option<V2BridgeError>,
    pub export_preview_request: Option<u128>,

    // Species heuristic selection
    pub selected_cluster_id: Option<u64>,

    /// v2 query/diagnostic requests share the bridge's v2 request-id space.
    pub(super) pending_v2: Vec<(u128, WbQueryKind)>,
    /// v1 `Query` requests use a separate bridge id space; never mix them.
    pub(super) pending_v1: Vec<(u128, WbQueryKind)>,
    pub(super) refresh_needed: bool,
}

impl Default for WorldBrowserState {
    fn default() -> Self {
        Self::new()
    }
}

impl WorldBrowserState {
    pub fn new() -> Self {
        Self {
            tab: WorldBrowserTab::Catalog,
            focus: WorldBrowserFocus::Tabs,
            active_world: None,
            active_branch: None,
            active_epoch: None,
            active_tick: 0,
            active_revision: 0,
            host_state: SimState::Paused,
            checkpoint_support: CheckpointSupport::Unavailable(
                "world browser opened before the bridge status was available".to_owned(),
            ),
            waiting_for_snapshot: false,
            world_metadata: None,
            branches_view: None,
            branches_state: WbLoadState::Idle,
            branches_error: None,
            branches_request: None,
            selected_branch: None,
            branch_filter: None,
            branch_checkpoints: Vec::new(),
            branch_checkpoints_next_cursor: None,
            branch_checkpoints_loaded: false,
            branch_checkpoints_loading_more: false,
            branch_checkpoints_state: WbLoadState::Idle,
            branch_checkpoints_error: None,
            branch_checkpoints_request: None,
            selected_checkpoint: None,
            checkpoint_detail: None,
            checkpoint_detail_state: WbLoadState::Idle,
            checkpoint_detail_error: None,
            checkpoint_detail_request: None,
            catalog_snapshot: None,
            catalog_state: WbLoadState::Idle,
            catalog_error: None,
            catalog_request: None,
            verify_report: None,
            verify_state: WbLoadState::Idle,
            verify_error: None,
            verify_request: None,
            lineage_nodes: Vec::new(),
            lineage_events: Vec::new(),
            lineage_snapshot: None,
            lineage_next_cursor: None,
            lineage_loaded: false,
            lineage_loading_more: false,
            lineage_state: WbLoadState::Idle,
            lineage_error: None,
            lineage_request: None,
            selected_node: None,
            organism_view: None,
            organism_anchor: None,
            organism_state: WbLoadState::Idle,
            organism_error: None,
            organism_request: None,
            analytics_view: None,
            analytics_state: WbLoadState::Idle,
            analytics_error: None,
            analytics_request: None,
            import_path: String::new(),
            export_path: String::new(),
            import_collision_policy: vitagene_persistence::ImportCollisionPolicy::FailOnConflict,
            import_head_policy: vitagene_persistence::ImportHeadPolicy::NeverOverwrite,
            import_preview: None,
            import_preview_state: WbLoadState::Idle,
            import_preview_error: None,
            import_preview_request: None,
            export_preview: None,
            export_preview_state: WbLoadState::Idle,
            export_preview_error: None,
            export_preview_request: None,
            selected_cluster_id: None,
            pending_v2: Vec::new(),
            pending_v1: Vec::new(),
            refresh_needed: false,
        }
    }

    pub fn clear_data(&mut self) {
        self.pending_v2.clear();
        self.pending_v1.clear();
        self.waiting_for_snapshot = false;
        self.world_metadata = None;
        self.branches_view = None;
        self.branches_state = WbLoadState::Idle;
        self.branches_error = None;
        self.branches_request = None;
        self.selected_branch = None;
        self.branch_filter = None;
        self.branch_checkpoints.clear();
        self.branch_checkpoints_next_cursor = None;
        self.branch_checkpoints_loaded = false;
        self.branch_checkpoints_loading_more = false;
        self.branch_checkpoints_state = WbLoadState::Idle;
        self.branch_checkpoints_error = None;
        self.branch_checkpoints_request = None;
        self.selected_checkpoint = None;
        self.checkpoint_detail = None;
        self.checkpoint_detail_state = WbLoadState::Idle;
        self.checkpoint_detail_error = None;
        self.checkpoint_detail_request = None;
        self.catalog_snapshot = None;
        self.catalog_state = WbLoadState::Idle;
        self.catalog_error = None;
        self.catalog_request = None;
        self.verify_report = None;
        self.verify_state = WbLoadState::Idle;
        self.verify_error = None;
        self.verify_request = None;
        self.lineage_nodes.clear();
        self.lineage_events.clear();
        self.lineage_snapshot = None;
        self.lineage_next_cursor = None;
        self.lineage_loaded = false;
        self.lineage_loading_more = false;
        self.lineage_state = WbLoadState::Idle;
        self.lineage_error = None;
        self.lineage_request = None;
        self.selected_node = None;
        self.organism_view = None;
        self.organism_anchor = None;
        self.organism_state = WbLoadState::Idle;
        self.organism_error = None;
        self.organism_request = None;
        self.analytics_view = None;
        self.analytics_state = WbLoadState::Idle;
        self.analytics_error = None;
        self.analytics_request = None;
        self.import_preview = None;
        self.import_preview_state = WbLoadState::Idle;
        self.import_preview_error = None;
        self.import_preview_request = None;
        self.export_preview = None;
        self.export_preview_state = WbLoadState::Idle;
        self.export_preview_error = None;
        self.export_preview_request = None;
        self.selected_cluster_id = None;
    }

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
        !self.pending_v2.is_empty() || !self.pending_v1.is_empty()
    }

    pub fn mark_waiting_for_snapshot(&mut self) {
        self.waiting_for_snapshot = true;
    }

    pub fn clear_waiting_for_snapshot(&mut self) {
        self.waiting_for_snapshot = false;
    }

    pub fn is_pending_v2(&self, request_id: u128) -> bool {
        self.pending_v2
            .iter()
            .any(|(pending, _)| *pending == request_id)
    }

    pub fn is_pending_v1(&self, request_id: u128) -> bool {
        self.pending_v1
            .iter()
            .any(|(pending, _)| *pending == request_id)
    }

    pub fn take_pending_v2(&mut self, request_id: u128) -> Option<WbQueryKind> {
        let index = self
            .pending_v2
            .iter()
            .position(|(pending, _)| *pending == request_id)?;
        Some(self.pending_v2.remove(index).1)
    }

    pub fn take_pending_v1(&mut self, request_id: u128) -> Option<WbQueryKind> {
        let index = self
            .pending_v1
            .iter()
            .position(|(pending, _)| *pending == request_id)?;
        Some(self.pending_v1.remove(index).1)
    }
}

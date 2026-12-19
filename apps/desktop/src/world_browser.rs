//! Desktop World Browser / Timeline branches / Lineage Explorer & Species
//! state and deterministic view models (VIT-71).
//!
//! Pure, deterministic UI state over:
//! - protocol v2.1 read-only queries (`GetBranches`/`GetLineage`/`GetOrganism`/
//!   `GetAnalytics`, VIT-54 codec + VIT-81 host execution);
//! - protocol v1 VIT-80 checkpoint queries (`GetCheckpoints`/`GetCheckpoint`)
//!   for checkpoint detail previews;
//! - read-only persistence repository diagnostics (`WorldRepository` catalog
//!   snapshot/storage usage/verify + staged `.vgs` previews, VIT-67) routed
//!   through the `SimBridge` worker — never direct UI access to SQLite/CAS and
//!   never mutating catalog operations.
//!
//! Everything absent is shown as explicit `Unavailable` with a reason; no
//! fabricated habitat/role/fitness labels (no `Worker`/`Queen`/`Predator`
//! classes or "engine species" claims).

use std::collections::{BTreeMap, BTreeSet};

use vitagene_protocol::sim::{
    CheckpointSummaryV1, GenomeRefV1, SimErrorCode, SimErrorV1, SimState, SnapshotRefV1,
};
use vitagene_protocol::sim_v2_queries::{
    AnalyticsViewV1, BranchesViewV1, LineageEventPayloadV1, LineageEventV1, LineageNodeV1,
    OrganismViewV1, WorldMetadataViewV1,
};
use vitagene_protocol::{BranchId, CheckpointId, WorldId};

use crate::checkpoints::checkpoint_reason_label;
use crate::i18n::{Language, sanitize_display, tr};
use crate::sim_bridge::{
    CatalogQuotaPressure, CheckpointSupport, V2BridgeError, V2BridgeResult, VgsExportPreview,
    VgsImportPreview, VgsPreviewBranchAction, VgsPreviewCheckpointAction, WorldCatalogSnapshot,
    WorldVerifyReport,
};
use crate::timeline::{ReplayAvailability, format_q16_16, replay_availability};

/// Page size for `GetLineage` (protocol max 4096; matches Timeline).
pub const WB_LINEAGE_PAGE_LIMIT: u32 = 256;
/// Page size for `GetOrganism` component cells.
pub const WB_ORGANISM_PAGE_LIMIT: u32 = 256;
/// Page size for `GetBranches` (protocol max 1024 branches).
pub const WB_BRANCH_PAGE_LIMIT: u32 = 1024;
/// Page size for v1 `GetCheckpoints`.
pub const WB_CHECKPOINT_PAGE_LIMIT: u32 = 256;
/// `GetAnalytics` max samples (protocol 1..=1024).
pub const WB_ANALYTICS_MAX_SAMPLES: u32 = 1024;

fn tf(lang: Language, key: &str, args: &[&str]) -> String {
    let mut out = tr(lang, key);
    for arg in args {
        out = out.replacen("{}", arg, 1);
    }
    out
}

fn short_hex(hex: &str, chars: usize) -> String {
    hex.chars().take(chars).collect()
}

fn digest_short(hex: &str) -> String {
    format!("{}…", short_hex(hex, 12))
}

fn checkpoint_short(id: CheckpointId) -> String {
    digest_short(&id.to_hex())
}

fn branch_short(id: BranchId) -> String {
    format!("{}…", short_hex(&id.to_hex(), 12))
}

fn unavailable(lang: Language) -> String {
    tr(lang, "wb.value.unavailable")
}

/// Tabs inside the World Browser overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WorldBrowserTab {
    #[default]
    Catalog,
    Lineage,
    Species,
    Transfer,
}

impl WorldBrowserTab {
    pub const ALL: [WorldBrowserTab; 4] = [
        WorldBrowserTab::Catalog,
        WorldBrowserTab::Lineage,
        WorldBrowserTab::Species,
        WorldBrowserTab::Transfer,
    ];

    pub const fn index(self) -> usize {
        match self {
            WorldBrowserTab::Catalog => 0,
            WorldBrowserTab::Lineage => 1,
            WorldBrowserTab::Species => 2,
            WorldBrowserTab::Transfer => 3,
        }
    }

    #[allow(dead_code)]
    pub const fn id(self) -> &'static str {
        match self {
            WorldBrowserTab::Catalog => "catalog",
            WorldBrowserTab::Lineage => "lineage",
            WorldBrowserTab::Species => "species",
            WorldBrowserTab::Transfer => "transfer",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            WorldBrowserTab::Catalog => "wb.tab.catalog",
            WorldBrowserTab::Lineage => "wb.tab.lineage",
            WorldBrowserTab::Species => "wb.tab.species",
            WorldBrowserTab::Transfer => "wb.tab.transfer",
        }
    }

    #[allow(dead_code)]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tab| tab.id() == id)
    }

    pub const fn next(self) -> Self {
        let index = self.index();
        Self::ALL[(index + 1) % Self::ALL.len()]
    }

    pub const fn prev(self) -> Self {
        let index = self.index();
        Self::ALL[(index + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

/// Keyboard focus inside the World Browser overlay (visible focus ring).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WorldBrowserFocus {
    Tabs,
    Branches,
    Checkpoints,
    Diagnostics,
    LineageDag,
    LineageDetails,
    Species,
    ImportPath,
    ImportPolicy,
    ExportPath,
}

impl WorldBrowserFocus {
    pub const ALL: [WorldBrowserFocus; 10] = [
        WorldBrowserFocus::Tabs,
        WorldBrowserFocus::Branches,
        WorldBrowserFocus::Checkpoints,
        WorldBrowserFocus::Diagnostics,
        WorldBrowserFocus::LineageDag,
        WorldBrowserFocus::LineageDetails,
        WorldBrowserFocus::Species,
        WorldBrowserFocus::ImportPath,
        WorldBrowserFocus::ImportPolicy,
        WorldBrowserFocus::ExportPath,
    ];

    pub const fn label_key(self) -> &'static str {
        match self {
            WorldBrowserFocus::Tabs => "wb.focus.tabs",
            WorldBrowserFocus::Branches => "wb.focus.branches",
            WorldBrowserFocus::Checkpoints => "wb.focus.checkpoints",
            WorldBrowserFocus::Diagnostics => "wb.focus.diagnostics",
            WorldBrowserFocus::LineageDag => "wb.focus.lineage_dag",
            WorldBrowserFocus::LineageDetails => "wb.focus.lineage_details",
            WorldBrowserFocus::Species => "wb.focus.species",
            WorldBrowserFocus::ImportPath => "wb.focus.import_path",
            WorldBrowserFocus::ImportPolicy => "wb.focus.import_policy",
            WorldBrowserFocus::ExportPath => "wb.focus.export_path",
        }
    }

    pub fn cycle(self, forward: bool) -> Self {
        let index = Self::ALL.iter().position(|item| *item == self).unwrap_or(0);
        let next = if forward {
            (index + 1) % Self::ALL.len()
        } else {
            (index + Self::ALL.len() - 1) % Self::ALL.len()
        };
        Self::ALL[next]
    }
}

/// Loading/lifecycle state of one World Browser slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WbLoadState {
    Idle,
    Loading,
    Loaded,
    Empty,
    Unavailable,
    Error,
}

impl WbLoadState {
    pub const fn label_key(self) -> &'static str {
        match self {
            WbLoadState::Idle => "wb.state.idle",
            WbLoadState::Loading => "wb.state.loading",
            WbLoadState::Loaded => "wb.state.loaded",
            WbLoadState::Empty => "wb.state.empty",
            WbLoadState::Unavailable => "wb.state.unavailable",
            WbLoadState::Error => "wb.state.error",
        }
    }

    pub const fn glyph(self) -> &'static str {
        match self {
            WbLoadState::Idle => "·",
            WbLoadState::Loading => "…",
            WbLoadState::Loaded => "●",
            WbLoadState::Empty => "○",
            WbLoadState::Unavailable => "◇",
            WbLoadState::Error => "⚠",
        }
    }
}

fn error_state(error: &V2BridgeError) -> WbLoadState {
    match error {
        V2BridgeError::Sim(SimErrorV1 {
            code: SimErrorCode::CheckpointUnavailable,
            ..
        }) => WbLoadState::Unavailable,
        _ => WbLoadState::Error,
    }
}

fn unexpected_query(detail: &str) -> V2BridgeError {
    V2BridgeError::Sim(SimErrorV1 {
        code: SimErrorCode::Internal,
        retryable: false,
        detail: detail.to_owned(),
    })
}

/// Localized, non-color status line for a typed World Browser query error.
pub fn format_wb_error(lang: Language, operation_key: &str, error: &V2BridgeError) -> String {
    let class_key = if error_state(error) == WbLoadState::Unavailable {
        "wb.error.class.unavailable"
    } else if error.retryable() {
        "wb.error.class.retryable"
    } else {
        "wb.error.class.terminal"
    };
    format!(
        "⚠ {}: {} · {} · {} · {}",
        tr(lang, "wb.error"),
        tr(lang, operation_key),
        error.code_name(),
        tr(lang, class_key),
        sanitize_display(error.detail())
    )
}

/// Which correlated query a pending request belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WbQueryKind {
    Branches,
    Lineage,
    LineageMore,
    Organism,
    Analytics,
    CatalogSnapshot,
    VerifyQuick,
    VerifyFull,
    VgsImportPreview,
    VgsExportPreview,
    CheckpointList,
    CheckpointListMore,
    CheckpointDetail,
}

impl WbQueryKind {
    pub const fn label_key(self) -> &'static str {
        match self {
            WbQueryKind::Branches => "wb.source.get_branches",
            WbQueryKind::Lineage | WbQueryKind::LineageMore => "wb.source.get_lineage",
            WbQueryKind::Organism => "wb.source.get_organism",
            WbQueryKind::Analytics => "wb.source.get_analytics",
            WbQueryKind::CatalogSnapshot => "wb.source.catalog",
            WbQueryKind::VerifyQuick | WbQueryKind::VerifyFull => "wb.source.verify",
            WbQueryKind::VgsImportPreview => "wb.source.vgs_import_preview",
            WbQueryKind::VgsExportPreview => "wb.source.vgs_export_preview",
            WbQueryKind::CheckpointList | WbQueryKind::CheckpointListMore => {
                "wb.source.get_checkpoints"
            }
            WbQueryKind::CheckpointDetail => "wb.source.get_checkpoint",
        }
    }
}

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
    pending_v2: Vec<(u128, WbQueryKind)>,
    /// v1 `Query` requests use a separate bridge id space; never mix them.
    pending_v1: Vec<(u128, WbQueryKind)>,
    refresh_needed: bool,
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

    pub fn mark_request(&mut self, kind: WbQueryKind, request_id: u128) {
        self.waiting_for_snapshot = false;
        if matches!(
            kind,
            WbQueryKind::CheckpointList
                | WbQueryKind::CheckpointListMore
                | WbQueryKind::CheckpointDetail
        ) {
            self.pending_v1.push((request_id, kind));
        } else {
            self.pending_v2.push((request_id, kind));
        }
        match kind {
            WbQueryKind::Branches => {
                self.branches_request = Some(request_id);
                self.branches_state = WbLoadState::Loading;
                self.branches_error = None;
            }
            WbQueryKind::Lineage => {
                self.lineage_request = Some(request_id);
                self.lineage_state = WbLoadState::Loading;
                self.lineage_error = None;
                self.lineage_nodes.clear();
                self.lineage_events.clear();
                self.lineage_snapshot = None;
                self.lineage_next_cursor = None;
                self.lineage_loaded = false;
                self.lineage_loading_more = false;
                self.selected_node = None;
                self.organism_view = None;
                self.organism_anchor = None;
                self.organism_state = WbLoadState::Idle;
                self.organism_error = None;
                self.organism_request = None;
            }
            WbQueryKind::LineageMore => {
                self.lineage_request = Some(request_id);
                self.lineage_loading_more = true;
                self.lineage_error = None;
            }
            WbQueryKind::Organism => {
                self.organism_request = Some(request_id);
                self.organism_state = WbLoadState::Loading;
                self.organism_error = None;
            }
            WbQueryKind::Analytics => {
                self.analytics_request = Some(request_id);
                self.analytics_state = WbLoadState::Loading;
                self.analytics_error = None;
            }
            WbQueryKind::CatalogSnapshot => {
                self.catalog_request = Some(request_id);
                self.catalog_state = WbLoadState::Loading;
                self.catalog_error = None;
            }
            WbQueryKind::VerifyQuick | WbQueryKind::VerifyFull => {
                self.verify_request = Some(request_id);
                self.verify_state = WbLoadState::Loading;
                self.verify_error = None;
                self.verify_report = None;
            }
            WbQueryKind::VgsImportPreview => {
                self.import_preview_request = Some(request_id);
                self.import_preview_state = WbLoadState::Loading;
                self.import_preview_error = None;
            }
            WbQueryKind::VgsExportPreview => {
                self.export_preview_request = Some(request_id);
                self.export_preview_state = WbLoadState::Loading;
                self.export_preview_error = None;
            }
            WbQueryKind::CheckpointList => {
                self.branch_checkpoints_request = Some(request_id);
                self.branch_checkpoints_state = WbLoadState::Loading;
                self.branch_checkpoints_error = None;
                self.branch_checkpoints.clear();
                self.branch_checkpoints_next_cursor = None;
                self.branch_checkpoints_loaded = false;
                self.branch_checkpoints_loading_more = false;
            }
            WbQueryKind::CheckpointListMore => {
                self.branch_checkpoints_request = Some(request_id);
                self.branch_checkpoints_loading_more = true;
                self.branch_checkpoints_error = None;
            }
            WbQueryKind::CheckpointDetail => {
                self.checkpoint_detail_request = Some(request_id);
                self.checkpoint_detail_state = WbLoadState::Loading;
                self.checkpoint_detail_error = None;
            }
        }
    }

    fn apply_send_error(&mut self, kind: WbQueryKind, error: V2BridgeError) {
        let state = error_state(&error);
        match kind {
            WbQueryKind::Branches => {
                self.branches_request = None;
                self.branches_error = Some(error);
                self.branches_state = state;
            }
            WbQueryKind::Lineage => {
                self.lineage_request = None;
                self.lineage_error = Some(error);
                self.lineage_state = state;
            }
            WbQueryKind::LineageMore => {
                self.lineage_request = None;
                self.lineage_loading_more = false;
                self.lineage_error = Some(error);
                if self.lineage_nodes.is_empty() {
                    self.lineage_state = state;
                }
            }
            WbQueryKind::Organism => {
                self.organism_request = None;
                self.organism_error = Some(error);
                self.organism_state = state;
            }
            WbQueryKind::Analytics => {
                self.analytics_request = None;
                self.analytics_error = Some(error);
                self.analytics_state = state;
            }
            WbQueryKind::CatalogSnapshot => {
                self.catalog_request = None;
                self.catalog_error = Some(error);
                self.catalog_state = state;
            }
            WbQueryKind::VerifyQuick | WbQueryKind::VerifyFull => {
                self.verify_request = None;
                self.verify_error = Some(error);
                self.verify_state = state;
            }
            WbQueryKind::VgsImportPreview => {
                self.import_preview_request = None;
                self.import_preview_error = Some(error);
                self.import_preview_state = state;
            }
            WbQueryKind::VgsExportPreview => {
                self.export_preview_request = None;
                self.export_preview_error = Some(error);
                self.export_preview_state = state;
            }
            WbQueryKind::CheckpointList => {
                self.branch_checkpoints_request = None;
                self.branch_checkpoints_error = Some(error);
                self.branch_checkpoints_state = state;
            }
            WbQueryKind::CheckpointListMore => {
                self.branch_checkpoints_request = None;
                self.branch_checkpoints_loading_more = false;
                self.branch_checkpoints_error = Some(error);
                if self.branch_checkpoints.is_empty() {
                    self.branch_checkpoints_state = state;
                }
            }
            WbQueryKind::CheckpointDetail => {
                self.checkpoint_detail_request = None;
                self.checkpoint_detail_error = Some(error);
                self.checkpoint_detail_state = state;
            }
        }
    }

    pub fn on_send_error(&mut self, kind: WbQueryKind, error: V2BridgeError) {
        self.apply_send_error(kind, error);
    }

    /// Feeds one correlated v2 reply (v2 query or repository diagnostics).
    pub fn on_v2_reply(
        &mut self,
        request_id: u128,
        result: Result<V2BridgeResult, V2BridgeError>,
    ) -> bool {
        let Some(kind) = self.take_pending_v2(request_id) else {
            return false;
        };
        let append = matches!(kind, WbQueryKind::LineageMore);
        match kind {
            WbQueryKind::Branches => {
                self.branches_request = None;
                match result {
                    Ok(V2BridgeResult::Branches(view)) => match view.validate() {
                        Ok(()) => {
                            let view = *view;
                            let empty = view.branches.is_empty();
                            self.world_metadata = Some(view.world.clone());
                            if self.selected_branch.is_none() {
                                self.selected_branch = Some(view.current_branch_id);
                                self.branch_filter = Some(view.current_branch_id);
                            }
                            if self.selected_branch.is_some_and(|branch| {
                                !view.branches.iter().any(|b| b.branch_id == branch)
                            }) {
                                self.selected_branch = Some(view.current_branch_id);
                                self.branch_filter = Some(view.current_branch_id);
                            }
                            self.branches_view = Some(view);
                            self.branches_error = None;
                            self.branches_state = if empty {
                                WbLoadState::Empty
                            } else {
                                WbLoadState::Loaded
                            };
                        }
                        Err(error) => {
                            self.branches_view = None;
                            self.branches_error = Some(unexpected_query(&format!(
                                "invalid BranchesViewV1: {error}"
                            )));
                            self.branches_state = WbLoadState::Error;
                        }
                    },
                    Ok(other) => {
                        self.branches_view = None;
                        self.branches_error = Some(unexpected_query(&format!(
                            "GetBranches returned an unexpected bridge payload: {}",
                            v2_result_name(&other)
                        )));
                        self.branches_state = WbLoadState::Error;
                    }
                    Err(error) => {
                        self.branches_view = None;
                        self.branches_state = error_state(&error);
                        self.branches_error = Some(error);
                    }
                }
            }
            WbQueryKind::Lineage | WbQueryKind::LineageMore => {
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
                            self.lineage_state = if self.lineage_nodes.is_empty()
                                && self.lineage_events.is_empty()
                            {
                                WbLoadState::Empty
                            } else {
                                WbLoadState::Loaded
                            };
                            if self.selected_node.is_none() {
                                self.selected_node =
                                    self.lineage_nodes.first().map(|node| node.lineage_id);
                            }
                        }
                        Err(error) => {
                            self.lineage_error =
                                Some(unexpected_query(&format!("invalid LineageViewV1: {error}")));
                            if self.lineage_nodes.is_empty() {
                                self.lineage_state = WbLoadState::Error;
                            }
                        }
                    },
                    Ok(other) => {
                        self.lineage_error = Some(unexpected_query(&format!(
                            "GetLineage returned an unexpected bridge payload: {}",
                            v2_result_name(&other)
                        )));
                        if self.lineage_nodes.is_empty() {
                            self.lineage_state = WbLoadState::Error;
                        }
                    }
                    Err(error) => {
                        self.lineage_error = Some(error.clone());
                        if self.lineage_nodes.is_empty() {
                            self.lineage_state = error_state(&error);
                        }
                    }
                }
            }
            WbQueryKind::Organism => {
                self.organism_request = None;
                match result {
                    Ok(V2BridgeResult::Organism(view)) => match view.validate() {
                        Ok(()) => {
                            self.organism_view = Some(*view);
                            self.organism_error = None;
                            self.organism_state = WbLoadState::Loaded;
                        }
                        Err(error) => {
                            self.organism_view = None;
                            self.organism_error = Some(unexpected_query(&format!(
                                "invalid OrganismViewV1: {error}"
                            )));
                            self.organism_state = WbLoadState::Error;
                        }
                    },
                    Ok(other) => {
                        self.organism_view = None;
                        self.organism_error = Some(unexpected_query(&format!(
                            "GetOrganism returned an unexpected bridge payload: {}",
                            v2_result_name(&other)
                        )));
                        self.organism_state = WbLoadState::Error;
                    }
                    Err(error) => {
                        self.organism_view = None;
                        self.organism_state = error_state(&error);
                        self.organism_error = Some(error);
                    }
                }
            }
            WbQueryKind::Analytics => {
                self.analytics_request = None;
                match result {
                    Ok(V2BridgeResult::Analytics(view)) => match view.validate() {
                        Ok(()) => {
                            let empty = view.samples.is_empty();
                            self.analytics_view = Some(*view);
                            self.analytics_error = None;
                            self.analytics_state = if empty {
                                WbLoadState::Empty
                            } else {
                                WbLoadState::Loaded
                            };
                        }
                        Err(error) => {
                            self.analytics_view = None;
                            self.analytics_error = Some(unexpected_query(&format!(
                                "invalid AnalyticsViewV1: {error}"
                            )));
                            self.analytics_state = WbLoadState::Error;
                        }
                    },
                    Ok(other) => {
                        self.analytics_view = None;
                        self.analytics_error = Some(unexpected_query(&format!(
                            "GetAnalytics returned an unexpected bridge payload: {}",
                            v2_result_name(&other)
                        )));
                        self.analytics_state = WbLoadState::Error;
                    }
                    Err(error) => {
                        self.analytics_view = None;
                        self.analytics_state = error_state(&error);
                        self.analytics_error = Some(error);
                    }
                }
            }
            WbQueryKind::CatalogSnapshot => {
                self.catalog_request = None;
                match result {
                    Ok(V2BridgeResult::WorldCatalog(snapshot)) => {
                        self.catalog_snapshot = Some(*snapshot);
                        self.catalog_error = None;
                        self.catalog_state = WbLoadState::Loaded;
                    }
                    Ok(other) => {
                        self.catalog_snapshot = None;
                        self.catalog_error = Some(unexpected_query(&format!(
                            "catalog snapshot returned an unexpected bridge payload: {}",
                            v2_result_name(&other)
                        )));
                        self.catalog_state = WbLoadState::Error;
                    }
                    Err(error) => {
                        self.catalog_snapshot = None;
                        self.catalog_state = error_state(&error);
                        self.catalog_error = Some(error);
                    }
                }
            }
            WbQueryKind::VerifyQuick | WbQueryKind::VerifyFull => {
                self.verify_request = None;
                match result {
                    Ok(V2BridgeResult::WorldVerify(report)) => {
                        self.verify_report = Some(*report);
                        self.verify_error = None;
                        self.verify_state = WbLoadState::Loaded;
                    }
                    Ok(other) => {
                        self.verify_report = None;
                        self.verify_error = Some(unexpected_query(&format!(
                            "verify returned an unexpected bridge payload: {}",
                            v2_result_name(&other)
                        )));
                        self.verify_state = WbLoadState::Error;
                    }
                    Err(error) => {
                        self.verify_report = None;
                        self.verify_state = error_state(&error);
                        self.verify_error = Some(error);
                    }
                }
            }
            WbQueryKind::VgsImportPreview => {
                self.import_preview_request = None;
                match result {
                    Ok(V2BridgeResult::VgsImportPreview(preview)) => {
                        self.import_preview = Some(*preview);
                        self.import_preview_error = None;
                        self.import_preview_state = WbLoadState::Loaded;
                    }
                    Ok(other) => {
                        self.import_preview = None;
                        self.import_preview_error = Some(unexpected_query(&format!(
                            "VGS import preview returned an unexpected bridge payload: {}",
                            v2_result_name(&other)
                        )));
                        self.import_preview_state = WbLoadState::Error;
                    }
                    Err(error) => {
                        self.import_preview = None;
                        self.import_preview_state = error_state(&error);
                        self.import_preview_error = Some(error);
                    }
                }
            }
            WbQueryKind::VgsExportPreview => {
                self.export_preview_request = None;
                match result {
                    Ok(V2BridgeResult::VgsExportPreview(preview)) => {
                        self.export_preview = Some(*preview);
                        self.export_preview_error = None;
                        self.export_preview_state = WbLoadState::Loaded;
                    }
                    Ok(other) => {
                        self.export_preview = None;
                        self.export_preview_error = Some(unexpected_query(&format!(
                            "VGS export preview returned an unexpected bridge payload: {}",
                            v2_result_name(&other)
                        )));
                        self.export_preview_state = WbLoadState::Error;
                    }
                    Err(error) => {
                        self.export_preview = None;
                        self.export_preview_state = error_state(&error);
                        self.export_preview_error = Some(error);
                    }
                }
            }
            _ => {}
        }
        true
    }

    /// Feeds one correlated v1 query reply (`GetCheckpoints`/`GetCheckpoint`).
    pub fn on_query_reply(
        &mut self,
        request_id: u128,
        result: Result<vitagene_protocol::sim::SimReplyResultV1, SimErrorV1>,
    ) -> bool {
        let Some(kind) = self.take_pending_v1(request_id) else {
            return false;
        };
        let mapped: Result<_, V2BridgeError> = result.map_err(V2BridgeError::Sim);
        match kind {
            WbQueryKind::CheckpointList | WbQueryKind::CheckpointListMore => {
                let append = matches!(kind, WbQueryKind::CheckpointListMore);
                self.branch_checkpoints_request = None;
                self.branch_checkpoints_loading_more = false;
                match mapped {
                    Ok(vitagene_protocol::sim::SimReplyResultV1::Checkpoints(list)) => {
                        match list.validate() {
                            Ok(()) => {
                                if append {
                                    for checkpoint in list.checkpoints {
                                        if !self.branch_checkpoints.iter().any(|existing| {
                                            existing.checkpoint_id == checkpoint.checkpoint_id
                                        }) {
                                            self.branch_checkpoints.push(checkpoint);
                                        }
                                    }
                                    self.branch_checkpoints.sort_by_key(|checkpoint| {
                                        (checkpoint.tick, checkpoint.checkpoint_id)
                                    });
                                } else {
                                    self.branch_checkpoints = list.checkpoints;
                                }
                                self.branch_checkpoints_next_cursor = list.next_cursor;
                                self.branch_checkpoints_loaded = true;
                                self.branch_checkpoints_error = None;
                                self.branch_checkpoints_state =
                                    if self.branch_checkpoints.is_empty() {
                                        WbLoadState::Empty
                                    } else {
                                        WbLoadState::Loaded
                                    };
                            }
                            Err(error) => {
                                self.branch_checkpoints_error = Some(unexpected_query(&format!(
                                    "invalid CheckpointListV1: {error}"
                                )));
                                if self.branch_checkpoints.is_empty() {
                                    self.branch_checkpoints_state = WbLoadState::Error;
                                }
                            }
                        }
                    }
                    Ok(_) => {
                        self.branch_checkpoints_error = Some(unexpected_query(
                            "GetCheckpoints returned an unexpected reply payload",
                        ));
                        if self.branch_checkpoints.is_empty() {
                            self.branch_checkpoints_state = WbLoadState::Error;
                        }
                    }
                    Err(error) => {
                        self.branch_checkpoints_error = Some(error.clone());
                        if self.branch_checkpoints.is_empty() {
                            self.branch_checkpoints_state = error_state(&error);
                        }
                    }
                }
            }
            WbQueryKind::CheckpointDetail => {
                self.checkpoint_detail_request = None;
                match mapped {
                    Ok(vitagene_protocol::sim::SimReplyResultV1::Checkpoint(summary)) => {
                        match summary.validate() {
                            Ok(()) => {
                                self.checkpoint_detail = Some(*summary);
                                self.checkpoint_detail_error = None;
                                self.checkpoint_detail_state = WbLoadState::Loaded;
                            }
                            Err(error) => {
                                self.checkpoint_detail = None;
                                self.checkpoint_detail_error = Some(unexpected_query(&format!(
                                    "invalid CheckpointSummaryV1: {error}"
                                )));
                                self.checkpoint_detail_state = WbLoadState::Error;
                            }
                        }
                    }
                    Ok(_) => {
                        self.checkpoint_detail = None;
                        self.checkpoint_detail_error = Some(unexpected_query(
                            "GetCheckpoint returned an unexpected reply payload",
                        ));
                        self.checkpoint_detail_state = WbLoadState::Error;
                    }
                    Err(error) => {
                        self.checkpoint_detail = None;
                        self.checkpoint_detail_state = error_state(&error);
                        self.checkpoint_detail_error = Some(error);
                    }
                }
            }
            _ => {}
        }
        true
    }

    pub fn select_relative_branch(&mut self, delta: i32) -> Option<BranchId> {
        let view = self.branches_view.as_ref()?;
        if view.branches.is_empty() {
            return None;
        }
        let current = self
            .selected_branch
            .and_then(|selected| {
                view.branches
                    .iter()
                    .position(|branch| branch.branch_id == selected)
            })
            .unwrap_or(0) as i32;
        let len = view.branches.len() as i32;
        let next = (current + delta).rem_euclid(len) as usize;
        let branch_id = view.branches[next].branch_id;
        self.selected_branch = Some(branch_id);
        self.branch_filter = Some(branch_id);
        Some(branch_id)
    }

    pub fn select_all_branches(&mut self) {
        self.branch_filter = None;
    }

    pub fn select_relative_catalog_checkpoint(&mut self, delta: i32) -> Option<CheckpointId> {
        let snapshot = self.catalog_snapshot.as_ref()?;
        let filter = self.branch_filter;
        let ids: Vec<CheckpointId> = catalog_checkpoint_ids(snapshot, filter);
        if ids.is_empty() {
            return None;
        }
        let current = self
            .selected_checkpoint
            .and_then(|selected| ids.iter().position(|id| *id == selected))
            .unwrap_or(0) as i32;
        let len = ids.len() as i32;
        let next = (current + delta).rem_euclid(len) as usize;
        let id = ids[next];
        self.selected_checkpoint = Some(id);
        Some(id)
    }

    pub fn select_relative_node(&mut self, delta: i32) -> Option<u64> {
        let layout = self.lineage_layout();
        if layout.nodes.is_empty() {
            return None;
        }
        let ids: Vec<u64> = layout.nodes.iter().map(|node| node.lineage_id).collect();
        let current = self
            .selected_node
            .and_then(|selected| ids.iter().position(|id| *id == selected))
            .unwrap_or(0) as i32;
        let len = ids.len() as i32;
        let next = (current + delta).rem_euclid(len) as usize;
        let id = ids[next];
        self.selected_node = Some(id);
        self.organism_view = None;
        self.organism_anchor = None;
        self.organism_state = WbLoadState::Idle;
        self.organism_error = None;
        Some(id)
    }

    pub fn select_relative_cluster(&mut self, delta: i32) -> Option<u64> {
        let species = self.species_heuristic(Language::En);
        if species.clusters.is_empty() {
            return None;
        }
        let ids: Vec<u64> = species
            .clusters
            .iter()
            .map(|cluster| cluster.cluster_id)
            .collect();
        let current = self
            .selected_cluster_id
            .and_then(|selected| ids.iter().position(|id| *id == selected))
            .unwrap_or(0) as i32;
        let len = ids.len() as i32;
        let next = (current + delta).rem_euclid(len) as usize;
        let id = ids[next];
        self.selected_cluster_id = Some(id);
        Some(id)
    }

    pub fn lineage_layout(&self) -> LineageLayout {
        build_lineage_layout(
            &self.lineage_nodes,
            &self.lineage_events,
            self.selected_node,
            Language::En,
        )
    }

    /// Cell anchor for the selected lineage node from returned typed events.
    pub fn selected_node_cell(&self) -> Option<(u64, u64)> {
        let node_id = self.selected_node?;
        lineage_cells_for_node(node_id, &self.lineage_events)
            .first()
            .map(|cell_id| (node_id, *cell_id))
    }

    pub fn cycle_collision_policy(&mut self, forward: bool) {
        use vitagene_persistence::ImportCollisionPolicy::*;
        let all = [FailOnConflict, SkipIdentical];
        let index = all
            .iter()
            .position(|policy| *policy == self.import_collision_policy)
            .unwrap_or(0);
        let next = if forward {
            (index + 1) % all.len()
        } else {
            (index + all.len() - 1) % all.len()
        };
        self.import_collision_policy = all[next];
    }

    pub fn cycle_head_policy(&mut self, forward: bool) {
        use vitagene_persistence::ImportHeadPolicy::*;
        let all = [NeverOverwrite, FillEmpty, ReplaceHead];
        let index = all
            .iter()
            .position(|policy| *policy == self.import_head_policy)
            .unwrap_or(0);
        let next = if forward {
            (index + 1) % all.len()
        } else {
            (index + all.len() - 1) % all.len()
        };
        self.import_head_policy = all[next];
    }

    pub fn import_path_push(&mut self, ch: char) {
        if self.import_path.chars().count() < 512 {
            self.import_path.push(ch);
        }
    }

    pub fn import_path_backspace(&mut self) {
        self.import_path.pop();
    }

    pub fn export_path_push(&mut self, ch: char) {
        if self.export_path.chars().count() < 512 {
            self.export_path.push(ch);
        }
    }

    pub fn export_path_backspace(&mut self) {
        self.export_path.pop();
    }

    // ------------------------------------------------------------------
    // View-model builders (pure, deterministic)
    // ------------------------------------------------------------------

    pub fn branch_rows(&self, lang: Language) -> Vec<BranchRowView> {
        let Some(view) = &self.branches_view else {
            return Vec::new();
        };
        build_branch_rows(view, self.selected_branch, lang)
    }

    pub fn catalog_checkpoint_rows(&self, lang: Language) -> Vec<CheckpointCatalogRowView> {
        let Some(snapshot) = &self.catalog_snapshot else {
            return Vec::new();
        };
        build_catalog_checkpoint_rows(snapshot, self.branch_filter, self.selected_checkpoint, lang)
    }

    pub fn branch_protocol_checkpoint_rows(
        &self,
        lang: Language,
    ) -> Vec<ProtocolCheckpointRowView> {
        let Some(view) = &self.branches_view else {
            return Vec::new();
        };
        build_protocol_checkpoint_rows(
            &self.branch_checkpoints,
            view,
            self.selected_checkpoint,
            lang,
        )
    }

    pub fn checkpoint_detail_view(&self, lang: Language) -> CheckpointDetailView {
        build_checkpoint_detail_view(
            self.catalog_snapshot.as_ref(),
            self.selected_checkpoint,
            self.checkpoint_detail.as_ref(),
            self.checkpoint_detail_state,
            self.branches_view.as_ref().map(|view| &view.world),
            &self.branch_rows(lang),
            lang,
        )
    }

    pub fn usage_view(&self, lang: Language) -> UsageView {
        build_usage_view(self.catalog_snapshot.as_ref(), self.catalog_state, lang)
    }

    pub fn verify_view(&self, lang: Language) -> VerifyView {
        build_verify_view(self.verify_report.as_ref(), self.verify_state, lang)
    }

    pub fn lineage_gaps(&self, lang: Language) -> Vec<String> {
        lineage_gap_notices(
            self.lineage_next_cursor.is_some(),
            self.lineage_snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.tick < self.active_tick),
            lang,
        )
    }

    pub fn node_detail_view(&self, lang: Language) -> LineageNodeDetailView {
        build_lineage_node_detail_view(
            self.selected_node,
            &self.lineage_nodes,
            &self.lineage_events,
            self.organism_view.as_ref(),
            self.organism_anchor,
            self.organism_state,
            self.organism_error.as_ref(),
            lang,
        )
    }

    pub fn species_heuristic(&self, lang: Language) -> SpeciesHeuristicView {
        build_species_heuristic(
            &self.lineage_nodes,
            &self.lineage_events,
            self.lineage_snapshot.as_ref(),
            self.active_tick,
            self.analytics_view.as_ref(),
            self.selected_cluster_id,
            lang,
        )
    }

    pub fn extinct_archive(&self, lang: Language) -> ExtinctArchiveView {
        build_extinct_archive(&self.lineage_nodes, &self.lineage_events, lang)
    }

    pub fn import_preview_view(&self, lang: Language) -> TransferPreviewView {
        build_import_preview_view(
            self.import_preview.as_ref(),
            self.import_preview_state,
            self.import_preview_error.as_ref(),
            lang,
        )
    }

    pub fn export_preview_view(&self, lang: Language) -> TransferPreviewView {
        build_export_preview_view(
            self.export_preview.as_ref(),
            self.export_preview_state,
            self.export_preview_error.as_ref(),
            lang,
        )
    }
}

fn v2_result_name(result: &V2BridgeResult) -> &'static str {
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
        V2BridgeResult::V2Query(_) => "V2Query",
        V2BridgeResult::WorldCatalog(_) => "WorldCatalog",
        V2BridgeResult::WorldVerify(_) => "WorldVerify",
        V2BridgeResult::VgsImportPreview(_) => "VgsImportPreview",
        V2BridgeResult::VgsExportPreview(_) => "VgsExportPreview",
        V2BridgeResult::AiActivity(_) => "AiActivity",
    }
}

// ---------------------------------------------------------------------------
// Catalog view models: worlds / branches / checkpoints / storage / verify
// ---------------------------------------------------------------------------

/// Deterministic catalog checkpoint ordering for a branch filter.
fn catalog_checkpoint_ids(
    snapshot: &WorldCatalogSnapshot,
    filter: Option<BranchId>,
) -> Vec<CheckpointId> {
    snapshot
        .checkpoints
        .iter()
        .filter(|checkpoint| filter.is_none_or(|branch| checkpoint.branch_id == branch))
        .map(|checkpoint| checkpoint.checkpoint_id)
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchRowView {
    pub branch_id: BranchId,
    pub id_short: String,
    pub name: String,
    pub is_current: bool,
    pub is_selected: bool,
    pub parent_line: String,
    pub fork_checkpoint_line: Option<String>,
    pub head_checkpoint_line: Option<String>,
    pub summary: String,
}

pub fn build_branch_rows(
    view: &BranchesViewV1,
    selected_branch: Option<BranchId>,
    lang: Language,
) -> Vec<BranchRowView> {
    view.branches
        .iter()
        .map(|branch| {
            let parent_line = match branch.parent_branch_id {
                Some(parent) => tf(lang, "wb.branches.parent_value", &[&branch_short(parent)]),
                None => tr(lang, "wb.branches.parent_unavailable"),
            };
            let fork_checkpoint_line = branch
                .fork_checkpoint_id
                .map(|id| tf(lang, "wb.branches.forked_from", &[&checkpoint_short(id)]));
            let head_checkpoint_line = branch
                .head_checkpoint_id
                .map(|id| tf(lang, "wb.branches.head", &[&checkpoint_short(id)]));
            let marker = if branch.is_current { "●" } else { "○" };
            let summary = format!(
                "{marker} {} · {} · tick_rate={} Hz · seed={} · {}",
                sanitize_display(&branch.branch_name),
                branch_short(branch.branch_id),
                view.world.tick_rate_hz,
                view.world.seed,
                sanitize_display(&view.world.scenario_id),
            );
            BranchRowView {
                branch_id: branch.branch_id,
                id_short: branch_short(branch.branch_id),
                name: sanitize_display(&branch.branch_name),
                is_current: branch.is_current,
                is_selected: selected_branch == Some(branch.branch_id),
                parent_line,
                fork_checkpoint_line,
                head_checkpoint_line,
                summary,
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointCatalogRowView {
    pub checkpoint_id: CheckpointId,
    pub id_short: String,
    pub branch_id_short: String,
    pub branch_name: String,
    pub tick: u64,
    pub status_line: String,
    pub committed: bool,
    pub pinned: bool,
    pub tags_line: String,
    pub reasons_line: String,
    pub parent_line: String,
    pub manifest_line: String,
    pub is_selected: bool,
    pub summary: String,
}

pub fn build_catalog_checkpoint_rows(
    snapshot: &WorldCatalogSnapshot,
    branch_filter: Option<BranchId>,
    selected_checkpoint: Option<CheckpointId>,
    lang: Language,
) -> Vec<CheckpointCatalogRowView> {
    let branch_names: BTreeMap<BranchId, String> = snapshot
        .branches
        .iter()
        .map(|branch| (branch.branch_id, sanitize_display(&branch.name)))
        .collect();
    snapshot
        .checkpoints
        .iter()
        .filter(|checkpoint| branch_filter.is_none_or(|branch| checkpoint.branch_id == branch))
        .map(|checkpoint| {
            let branch_name = branch_names
                .get(&checkpoint.branch_id)
                .cloned()
                .unwrap_or_else(|| tr(lang, "wb.checkpoints.branch_external"));
            let status_line = if checkpoint.committed {
                tr(lang, "wb.checkpoints.status.committed")
            } else {
                tr(lang, "wb.checkpoints.status.pruned")
            };
            let pin_marker = if checkpoint.pinned { "📌" } else { "·" };
            let tags_line = if checkpoint.tags.is_empty() {
                tr(lang, "wb.checkpoints.no_tags")
            } else {
                checkpoint
                    .tags
                    .iter()
                    .map(|tag| sanitize_display(tag))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let reasons_line = if checkpoint.reasons.is_empty() {
                unavailable(lang)
            } else {
                checkpoint
                    .reasons
                    .iter()
                    .map(|reason| checkpoint_reason_label(lang, *reason))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let parent_line = checkpoint
                .parent_checkpoint_id
                .map(checkpoint_short)
                .unwrap_or_else(|| "—".to_owned());
            let manifest_line = if checkpoint.manifest_ok {
                tr(lang, "wb.checkpoints.manifest_ok")
            } else {
                tf(
                    lang,
                    "wb.checkpoints.manifest_bad",
                    &[&sanitize_display(
                        checkpoint.manifest_error.as_deref().unwrap_or("unknown"),
                    )],
                )
            };
            let selected_marker = if selected_checkpoint == Some(checkpoint.checkpoint_id) {
                "▸"
            } else {
                "·"
            };
            let summary = format!(
                "{selected_marker} {pin_marker} {} · branch={} · tick={} · {} · tags=[{}]",
                checkpoint_short(checkpoint.checkpoint_id),
                branch_name,
                checkpoint.tick,
                status_line,
                tags_line
            );
            CheckpointCatalogRowView {
                checkpoint_id: checkpoint.checkpoint_id,
                id_short: checkpoint_short(checkpoint.checkpoint_id),
                branch_id_short: branch_short(checkpoint.branch_id),
                branch_name,
                tick: checkpoint.tick,
                status_line,
                committed: checkpoint.committed,
                pinned: checkpoint.pinned,
                tags_line,
                reasons_line,
                parent_line,
                manifest_line,
                is_selected: selected_checkpoint == Some(checkpoint.checkpoint_id),
                summary,
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolCheckpointRowView {
    pub checkpoint_id: CheckpointId,
    pub id_short: String,
    pub tick: u64,
    pub label: String,
    pub pinned: bool,
    pub reasons_line: String,
    pub is_selected: bool,
    pub summary: String,
}

pub fn build_protocol_checkpoint_rows(
    checkpoints: &[CheckpointSummaryV1],
    _branches: &BranchesViewV1,
    selected_checkpoint: Option<CheckpointId>,
    lang: Language,
) -> Vec<ProtocolCheckpointRowView> {
    checkpoints
        .iter()
        .map(|checkpoint| {
            let label = checkpoint
                .label
                .as_deref()
                .map(sanitize_display)
                .unwrap_or_else(|| "—".to_owned());
            let reasons_line = if checkpoint.reasons.is_empty() {
                unavailable(lang)
            } else {
                checkpoint
                    .reasons
                    .iter()
                    .map(|reason| checkpoint_reason_label(lang, *reason))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let marker = if selected_checkpoint == Some(checkpoint.checkpoint_id) {
                "▸"
            } else {
                "·"
            };
            let pin = if checkpoint.pinned { "📌" } else { "·" };
            let summary = format!(
                "{marker} {pin} {} · tick={} · label={} · reasons=[{}]",
                checkpoint_short(checkpoint.checkpoint_id),
                checkpoint.tick,
                label,
                reasons_line
            );
            ProtocolCheckpointRowView {
                checkpoint_id: checkpoint.checkpoint_id,
                id_short: checkpoint_short(checkpoint.checkpoint_id),
                tick: checkpoint.tick,
                label,
                pinned: checkpoint.pinned,
                reasons_line,
                is_selected: selected_checkpoint == Some(checkpoint.checkpoint_id),
                summary,
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailLine {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointDetailView {
    pub has_selection: bool,
    pub title: String,
    pub lines: Vec<DetailLine>,
    pub protocol_state_line: String,
    pub derived_branches: Vec<String>,
    pub replay: ReplayAvailability,
}

pub fn build_checkpoint_detail_view(
    snapshot: Option<&WorldCatalogSnapshot>,
    selected_checkpoint: Option<CheckpointId>,
    detail: Option<&CheckpointSummaryV1>,
    detail_state: WbLoadState,
    world: Option<&WorldMetadataViewV1>,
    branches: &[BranchRowView],
    lang: Language,
) -> CheckpointDetailView {
    let replay = replay_availability(detail, world, lang);
    let Some(selected) = selected_checkpoint else {
        return CheckpointDetailView {
            has_selection: false,
            title: tr(lang, "wb.detail.no_selection"),
            lines: Vec::new(),
            protocol_state_line: format!(
                "{} {} · {}",
                detail_state.glyph(),
                tr(lang, detail_state.label_key()),
                tr(lang, "wb.detail.protocol_idle")
            ),
            derived_branches: Vec::new(),
            replay,
        };
    };
    let catalog_row = snapshot.and_then(|snapshot| {
        snapshot
            .checkpoints
            .iter()
            .find(|checkpoint| checkpoint.checkpoint_id == selected)
    });
    let mut lines = Vec::new();
    let mut add = |label_key: &str, value: String| {
        lines.push(DetailLine {
            label: tr(lang, label_key),
            value,
        });
    };
    add("wb.detail.checkpoint_id", selected.to_hex());
    if let Some(row) = catalog_row {
        add("wb.detail.world_id", row.world_id.to_hex());
        add("wb.detail.branch_id", row.branch_id.to_hex());
        add("wb.detail.tick", row.tick.to_string());
        add(
            "wb.detail.parent",
            row.parent_checkpoint_id
                .map(checkpoint_short)
                .unwrap_or_else(|| "—".to_owned()),
        );
        add("wb.detail.state_hash", row.state_hash.to_hex());
        add(
            "wb.detail.status_catalog",
            if row.committed {
                tr(lang, "wb.checkpoints.status.committed")
            } else {
                tr(lang, "wb.checkpoints.status.pruned")
            },
        );
        add(
            "wb.detail.pinned",
            if row.pinned {
                tr(lang, "wb.checkpoints.pinned")
            } else {
                tr(lang, "wb.checkpoints.unpinned")
            },
        );
        add(
            "wb.detail.tags",
            if row.tags.is_empty() {
                tr(lang, "wb.checkpoints.no_tags")
            } else {
                row.tags
                    .iter()
                    .map(|tag| sanitize_display(tag))
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        );
        add(
            "wb.detail.reasons",
            if row.reasons.is_empty() {
                unavailable(lang)
            } else {
                row.reasons
                    .iter()
                    .map(|reason| checkpoint_reason_label(lang, *reason))
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        );
        add("wb.detail.created_at", row.created_at.to_string());
        if !row.manifest_ok {
            add(
                "wb.detail.manifest",
                format!(
                    "{}: {}",
                    tr(lang, "wb.checkpoints.manifest_bad"),
                    sanitize_display(row.manifest_error.as_deref().unwrap_or("unknown"))
                ),
            );
        }
    } else {
        add(
            "wb.detail.catalog_row",
            tr(lang, "wb.detail.catalog_row_unavailable"),
        );
    }
    let protocol_state_line = match detail_state {
        WbLoadState::Loaded => {
            if let Some(detail) = detail {
                add(
                    "wb.detail.label",
                    detail
                        .label
                        .as_deref()
                        .map(sanitize_display)
                        .unwrap_or_else(|| "—".to_owned()),
                );
                add(
                    "wb.detail.engine_build",
                    sanitize_display(&detail.engine_build_id),
                );
                add("wb.detail.ruleset_hash", detail.ruleset_hash.to_hex());
                add("wb.detail.isa_version", detail.isa_version.to_string());
                add(
                    "wb.detail.schema_version",
                    detail.snapshot_schema_version.to_string(),
                );
                add(
                    "wb.detail.determinism_profile",
                    sanitize_display(&detail.determinism_profile),
                );
                add("wb.detail.section_count", detail.section_count.to_string());
                add("wb.detail.sim_time", detail.sim_time_q32_32.to_string());
                add(
                    "wb.detail.reasons",
                    if detail.reasons.is_empty() {
                        unavailable(lang)
                    } else {
                        detail
                            .reasons
                            .iter()
                            .map(|reason| checkpoint_reason_label(lang, *reason))
                            .collect::<Vec<_>>()
                            .join(", ")
                    },
                );
                format!(
                    "{} {} · GetCheckpoint (0x1007)",
                    detail_state.glyph(),
                    tr(lang, "wb.state.loaded")
                )
            } else {
                format!(
                    "{} {} · GetCheckpoint (0x1007): {}",
                    detail_state.glyph(),
                    tr(lang, detail_state.label_key()),
                    tr(lang, "wb.detail.protocol_no_payload")
                )
            }
        }
        WbLoadState::Loading => format!(
            "{} {} · GetCheckpoint (0x1007)",
            detail_state.glyph(),
            tr(lang, "wb.state.loading")
        ),
        WbLoadState::Unavailable => format!(
            "{} {} · GetCheckpoint (0x1007): {}",
            detail_state.glyph(),
            tr(lang, "wb.state.unavailable"),
            tr(lang, "wb.detail.protocol_unavailable")
        ),
        other => format!(
            "{} {} · GetCheckpoint (0x1007)",
            other.glyph(),
            tr(lang, other.label_key())
        ),
    };
    let derived_branches = branches
        .iter()
        .filter(|branch| {
            branch
                .fork_checkpoint_line
                .as_deref()
                .is_some_and(|line| line.contains(&checkpoint_short(selected)))
        })
        .map(|branch| format!("{} ({})", branch.name, branch.id_short))
        .collect();
    CheckpointDetailView {
        has_selection: true,
        title: format!(
            "{} {}",
            tr(lang, "wb.detail.title"),
            checkpoint_short(selected)
        ),
        lines,
        protocol_state_line,
        derived_branches,
        replay,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageView {
    pub available: bool,
    pub state_line: String,
    pub lines: Vec<DetailLine>,
    pub pressure_glyph: String,
    pub pressure_label: String,
    pub catalog_issues: Vec<String>,
}

fn bytes_line(bytes: u64) -> String {
    format!("{bytes} B")
}

pub fn build_usage_view(
    snapshot: Option<&WorldCatalogSnapshot>,
    state: WbLoadState,
    lang: Language,
) -> UsageView {
    let Some(snapshot) = snapshot else {
        return UsageView {
            available: false,
            state_line: format!(
                "{} {} · {}",
                state.glyph(),
                tr(lang, state.label_key()),
                tr(lang, "wb.usage.unavailable")
            ),
            lines: Vec::new(),
            pressure_glyph: state.glyph().to_owned(),
            pressure_label: tr(lang, state.label_key()),
            catalog_issues: Vec::new(),
        };
    };
    let usage = &snapshot.usage;
    let (pressure_glyph, pressure_key) = match usage.pressure {
        CatalogQuotaPressure::Ok => ("✓", "wb.usage.pressure.ok"),
        CatalogQuotaPressure::SoftExceeded => ("⚠", "wb.usage.pressure.soft"),
        CatalogQuotaPressure::HardExceeded => ("⛔", "wb.usage.pressure.hard"),
    };
    let line = |label_key: &str, value: String| DetailLine {
        label: tr(lang, label_key),
        value,
    };
    let lines = vec![
        line("wb.usage.logical", bytes_line(usage.logical_bytes)),
        line("wb.usage.unique_raw", bytes_line(usage.unique_raw_bytes)),
        line("wb.usage.shared_dedup", bytes_line(usage.shared_bytes)),
        line(
            "wb.usage.physical_object",
            bytes_line(usage.physical_object_bytes),
        ),
        line("wb.usage.catalog", bytes_line(usage.catalog_bytes)),
        line("wb.usage.staging", bytes_line(usage.staging_bytes)),
        line("wb.usage.overhead", bytes_line(usage.overhead_bytes)),
        line("wb.usage.physical_total", bytes_line(usage.physical_bytes)),
        line("wb.usage.objects", usage.object_count.to_string()),
        line("wb.usage.checkpoints", usage.checkpoint_count.to_string()),
        line("wb.usage.pruned", usage.pruned_checkpoint_count.to_string()),
        line(
            "wb.usage.dedup_ratio",
            format!(
                "{}× (Q16.16 {})",
                format_q16_16(usage.dedup_ratio_q16_16.min(i64::MAX as u64) as i64, 4),
                usage.dedup_ratio_q16_16
            ),
        ),
        line(
            "wb.usage.storage_ratio",
            format!(
                "{}× (Q16.16 {})",
                format_q16_16(usage.storage_ratio_q16_16.min(i64::MAX as u64) as i64, 4),
                usage.storage_ratio_q16_16
            ),
        ),
        line("wb.usage.soft_quota", bytes_line(usage.soft_quota_bytes)),
        line("wb.usage.hard_quota", bytes_line(usage.hard_quota_bytes)),
    ];
    UsageView {
        available: true,
        state_line: format!(
            "{} {} · {} · {}",
            state.glyph(),
            tr(lang, state.label_key()),
            tr(lang, "wb.source.catalog"),
            sanitize_display(&snapshot.directory),
        ),
        lines,
        pressure_glyph: pressure_glyph.to_owned(),
        pressure_label: tr(lang, pressure_key),
        catalog_issues: snapshot
            .catalog_issues
            .iter()
            .map(|issue| sanitize_display(issue))
            .collect(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyView {
    pub state_line: String,
    pub ok: Option<bool>,
    pub summary_lines: Vec<DetailLine>,
    pub issues: Vec<String>,
}

pub fn build_verify_view(
    report: Option<&WorldVerifyReport>,
    state: WbLoadState,
    lang: Language,
) -> VerifyView {
    let Some(report) = report else {
        return VerifyView {
            state_line: format!(
                "{} {} · {}",
                state.glyph(),
                tr(lang, state.label_key()),
                tr(lang, "wb.verify.none")
            ),
            ok: None,
            summary_lines: Vec::new(),
            issues: Vec::new(),
        };
    };
    let line = |label_key: &str, value: String| DetailLine {
        label: tr(lang, label_key),
        value,
    };
    let mut issues = Vec::new();
    issues.extend(
        report
            .missing_objects
            .iter()
            .map(|digest| tf(lang, "wb.verify.issue_missing", &[&digest.to_hex()])),
    );
    issues.extend(report.corrupt_objects.iter().map(|corrupt| {
        tf(
            lang,
            "wb.verify.issue_corrupt",
            &[&corrupt.digest.to_hex(), &sanitize_display(&corrupt.reason)],
        )
    }));
    issues.extend(
        report
            .catalog_issues
            .iter()
            .map(|issue| format!("catalog: {}", sanitize_display(issue))),
    );
    issues.extend(
        report
            .closure_issues
            .iter()
            .map(|issue| format!("closure: {}", sanitize_display(issue))),
    );
    VerifyView {
        state_line: format!(
            "{} {} · {} · {}",
            state.glyph(),
            tr(lang, state.label_key()),
            tr(lang, "wb.source.verify"),
            if report.full {
                tr(lang, "wb.verify.full")
            } else {
                tr(lang, "wb.verify.quick")
            }
        ),
        ok: Some(report.ok),
        summary_lines: vec![
            line(
                "wb.verify.result",
                if report.ok {
                    format!("✓ {}", tr(lang, "wb.verify.result_ok"))
                } else {
                    format!("⚠ {}", tr(lang, "wb.verify.result_issues"))
                },
            ),
            line(
                "wb.verify.objects_checked",
                report.objects_checked.to_string(),
            ),
            line(
                "wb.verify.checkpoints_checked",
                report.checkpoints_checked.to_string(),
            ),
            line(
                "wb.verify.missing",
                report.missing_objects.len().to_string(),
            ),
            line(
                "wb.verify.corrupt",
                report.corrupt_objects.len().to_string(),
            ),
        ],
        issues,
    }
}

// ---------------------------------------------------------------------------
// Lineage DAG layout, node details, species heuristic, extinct archive
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineageEdgeKind {
    Vertical,
    Hgt,
}

impl LineageEdgeKind {
    pub const fn label_key(self) -> &'static str {
        match self {
            LineageEdgeKind::Vertical => "wb.lineage.edge.vertical",
            LineageEdgeKind::Hgt => "wb.lineage.edge.hgt",
        }
    }

    /// Non-color structural distinction: solid vs dashed glyph and style name.
    pub const fn style(self) -> &'static str {
        match self {
            LineageEdgeKind::Vertical => "solid",
            LineageEdgeKind::Hgt => "dashed",
        }
    }

    pub const fn glyph(self) -> &'static str {
        match self {
            LineageEdgeKind::Vertical => "──▶",
            LineageEdgeKind::Hgt => "┄┄▶",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageEdgeView {
    pub kind: LineageEdgeKind,
    pub from_lineage_id: u64,
    pub to_lineage_id: u64,
    pub from_in_page: bool,
    pub to_in_page: bool,
    pub tick: Option<u64>,
    pub sequence: Option<u64>,
    pub cell_id: Option<u64>,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageNodeView {
    pub lineage_id: u64,
    pub depth: u32,
    pub column: usize,
    pub row: usize,
    pub birth_tick: u64,
    pub mutation_count: u32,
    pub parent_lineage_id: Option<u64>,
    pub parent_note: String,
    pub genome_digest: String,
    pub genome_short: String,
    pub hgt_donor_lineage_ids: Vec<u64>,
    pub is_selected: bool,
    pub marker: &'static str,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageColumnView {
    pub depth: u32,
    pub node_ids: Vec<u64>,
    pub header: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageLayout {
    pub nodes: Vec<LineageNodeView>,
    pub columns: Vec<LineageColumnView>,
    pub edges: Vec<LineageEdgeView>,
    pub vertical_edge_count: usize,
    pub hgt_edge_count: usize,
    pub layout_note: String,
}

impl LineageLayout {
    /// Deterministic golden text dump for tests/golden views.
    #[cfg(test)]
    pub fn golden_dump(&self, lang: Language) -> String {
        let mut out = String::new();
        out.push_str(&format!("LAYOUT: {}\n", tr(lang, "wb.lineage.layout_note")));
        out.push_str(&format!(
            "COLUMNS: {} · VERTICAL_EDGES: {} · HGT_EDGES: {}\n",
            self.columns.len(),
            self.vertical_edge_count,
            self.hgt_edge_count
        ));
        for column in &self.columns {
            out.push_str(&format!("{}\n", column.header));
            for node_id in &column.node_ids {
                if let Some(node) = self.nodes.iter().find(|node| node.lineage_id == *node_id) {
                    out.push_str(&format!("  {}\n", node.label));
                }
            }
        }
        for edge in &self.edges {
            out.push_str(&format!("{}\n", edge.label));
        }
        out
    }
}

pub fn lineage_cells_for_node(node_id: u64, events: &[LineageEventV1]) -> Vec<u64> {
    let mut cells = BTreeSet::new();
    for event in events {
        match &event.payload {
            LineageEventPayloadV1::Birth {
                lineage_id,
                cell_id,
                ..
            } if *lineage_id == node_id => {
                cells.insert(*cell_id);
            }
            LineageEventPayloadV1::Division {
                parent_lineage_id,
                child_lineage_id,
                parent_cell_id,
                child_cell_id,
                ..
            } => {
                if *parent_lineage_id == node_id {
                    cells.insert(*parent_cell_id);
                }
                if *child_lineage_id == node_id {
                    cells.insert(*child_cell_id);
                }
            }
            LineageEventPayloadV1::Death {
                lineage_id,
                cell_id,
                ..
            } if *lineage_id == node_id => {
                cells.insert(*cell_id);
            }
            LineageEventPayloadV1::Mutation {
                lineage_id,
                cell_id,
                ..
            } if *lineage_id == node_id => {
                cells.insert(*cell_id);
            }
            LineageEventPayloadV1::HorizontalTransfer {
                recipient_lineage_id,
                recipient_cell_id,
                ..
            } if *recipient_lineage_id == node_id => {
                cells.insert(*recipient_cell_id);
            }
            _ => {}
        }
    }
    cells.into_iter().collect()
}

fn genome_ref_for_node(node: &LineageNodeV1, events: &[LineageEventV1]) -> Option<GenomeRefV1> {
    let digest_hex = node.genome_digest.to_hex();
    let mut fallback: Option<GenomeRefV1> = None;
    for event in events {
        let candidate = match &event.payload {
            LineageEventPayloadV1::Birth {
                lineage_id, genome, ..
            } if *lineage_id == node.lineage_id => Some(genome),
            LineageEventPayloadV1::Division {
                child_lineage_id,
                genome,
                ..
            } if *child_lineage_id == node.lineage_id => Some(genome),
            LineageEventPayloadV1::Mutation {
                lineage_id,
                to_genome,
                ..
            } if *lineage_id == node.lineage_id => Some(to_genome),
            LineageEventPayloadV1::HorizontalTransfer {
                recipient_lineage_id,
                genome,
                ..
            } if *recipient_lineage_id == node.lineage_id => Some(genome),
            _ => None,
        };
        if let Some(genome) = candidate {
            if genome.digest.to_hex() == digest_hex {
                return Some(genome.clone());
            }
            if fallback.is_none() {
                fallback = Some(genome.clone());
            }
        }
    }
    fallback
}

/// Builds the deterministic typed lineage DAG layout. Columns are vertical
/// birth depth from `LineageNodeV1.birth_depth`; HGT edges are separate dashed
/// edges and never create or shift a depth column.
pub fn build_lineage_layout(
    nodes: &[LineageNodeV1],
    events: &[LineageEventV1],
    selected_node: Option<u64>,
    lang: Language,
) -> LineageLayout {
    let node_ids: BTreeSet<u64> = nodes.iter().map(|node| node.lineage_id).collect();
    let hgt_donors: BTreeMap<u64, Vec<u64>> = {
        let mut map: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
        for event in events {
            if let LineageEventPayloadV1::HorizontalTransfer {
                donor_lineage_id,
                recipient_lineage_id,
                ..
            } = &event.payload
            {
                map.entry(*recipient_lineage_id)
                    .or_default()
                    .insert(*donor_lineage_id);
            }
        }
        map.into_iter()
            .map(|(k, v)| (k, v.into_iter().collect()))
            .collect()
    };

    let mut ordered: Vec<&LineageNodeV1> = nodes.iter().collect();
    ordered.sort_by_key(|node| (node.birth_depth, node.birth_tick, node.lineage_id));
    let mut columns: Vec<(u32, Vec<u64>)> = Vec::new();
    for node in &ordered {
        match columns.last_mut() {
            Some((depth, ids)) if *depth == node.birth_depth => ids.push(node.lineage_id),
            _ => columns.push((node.birth_depth, vec![node.lineage_id])),
        }
    }
    let mut node_views = Vec::with_capacity(ordered.len());
    for (column_index, (depth, ids)) in columns.iter().enumerate() {
        for (row, id) in ids.iter().enumerate() {
            let node = ordered
                .iter()
                .find(|node| node.lineage_id == *id)
                .expect("column node exists");
            let parent_note = match node.parent_lineage_id {
                Some(parent) if node_ids.contains(&parent) => {
                    tf(lang, "wb.lineage.parent_vertical", &[&parent.to_string()])
                }
                Some(parent) => tf(lang, "wb.lineage.parent_outside", &[&parent.to_string()]),
                None => tr(lang, "wb.lineage.parent_unknown"),
            };
            let selected = selected_node == Some(node.lineage_id);
            let marker = if selected { "▸" } else { "●" };
            let digest = node.genome_digest.to_hex();
            let short = digest_short(&digest);
            let label = tf(
                lang,
                "wb.lineage.node_line",
                &[
                    marker,
                    &node.lineage_id.to_string(),
                    &node.birth_depth.to_string(),
                    &node.birth_tick.to_string(),
                    &short,
                    &node.mutation_count.to_string(),
                    &parent_note,
                ],
            );
            node_views.push(LineageNodeView {
                lineage_id: node.lineage_id,
                depth: *depth,
                column: column_index,
                row,
                birth_tick: node.birth_tick,
                mutation_count: node.mutation_count,
                parent_lineage_id: node.parent_lineage_id,
                parent_note,
                genome_digest: digest,
                genome_short: short,
                hgt_donor_lineage_ids: hgt_donors
                    .get(&node.lineage_id)
                    .cloned()
                    .unwrap_or_default(),
                is_selected: selected,
                marker,
                label,
            });
        }
    }
    let column_views: Vec<LineageColumnView> = columns
        .iter()
        .map(|(depth, ids)| LineageColumnView {
            depth: *depth,
            node_ids: ids.clone(),
            header: format!(
                "{} depth={} ({})",
                tr(lang, "wb.lineage.column_header"),
                depth,
                tf(lang, "wb.lineage.node_count", &[&ids.len().to_string()])
            ),
        })
        .collect();

    let mut edges = Vec::new();
    let mut sorted_nodes: Vec<&LineageNodeV1> = nodes.iter().collect();
    sorted_nodes.sort_by_key(|node| node.lineage_id);
    for node in &sorted_nodes {
        if let Some(parent) = node.parent_lineage_id {
            edges.push(LineageEdgeView {
                kind: LineageEdgeKind::Vertical,
                from_lineage_id: parent,
                to_lineage_id: node.lineage_id,
                from_in_page: node_ids.contains(&parent),
                to_in_page: true,
                tick: None,
                sequence: None,
                cell_id: None,
                label: tf(
                    lang,
                    "wb.lineage.vertical_edge_line",
                    &[
                        &tr(lang, LineageEdgeKind::Vertical.label_key()),
                        &parent.to_string(),
                        &node.lineage_id.to_string(),
                        &tr(
                            lang,
                            if node_ids.contains(&parent) {
                                "wb.lineage.edge_in_page"
                            } else {
                                "wb.lineage.edge_outside"
                            },
                        ),
                    ],
                ),
            });
        }
    }
    let mut hgt_raw: Vec<(u64, u64, u64, u64, u64)> = Vec::new();
    for event in events {
        if let LineageEventPayloadV1::HorizontalTransfer {
            donor_lineage_id,
            recipient_lineage_id,
            recipient_cell_id,
            ..
        } = &event.payload
        {
            hgt_raw.push((
                *donor_lineage_id,
                *recipient_lineage_id,
                event.tick,
                event.sequence,
                *recipient_cell_id,
            ));
        }
    }
    hgt_raw.sort();
    for (donor, recipient, tick, sequence, cell_id) in hgt_raw {
        edges.push(LineageEdgeView {
            kind: LineageEdgeKind::Hgt,
            from_lineage_id: donor,
            to_lineage_id: recipient,
            from_in_page: node_ids.contains(&donor),
            to_in_page: node_ids.contains(&recipient),
            tick: Some(tick),
            sequence: Some(sequence),
            cell_id: Some(cell_id),
            label: tf(
                lang,
                "wb.lineage.hgt_edge_line",
                &[
                    &tr(lang, LineageEdgeKind::Hgt.label_key()),
                    &donor.to_string(),
                    &recipient.to_string(),
                    &tick.to_string(),
                    &sequence.to_string(),
                    &tr(
                        lang,
                        if node_ids.contains(&donor) && node_ids.contains(&recipient) {
                            "wb.lineage.edge_in_page"
                        } else {
                            "wb.lineage.edge_outside"
                        },
                    ),
                ],
            ),
        });
    }
    let vertical_edge_count = edges
        .iter()
        .filter(|edge| edge.kind == LineageEdgeKind::Vertical)
        .count();
    let hgt_edge_count = edges
        .iter()
        .filter(|edge| edge.kind == LineageEdgeKind::Hgt)
        .count();
    LineageLayout {
        nodes: node_views,
        columns: column_views,
        edges,
        vertical_edge_count,
        hgt_edge_count,
        layout_note: tr(lang, "wb.lineage.layout_note"),
    }
}

pub fn lineage_gap_notices(has_more: bool, stale_snapshot: bool, lang: Language) -> Vec<String> {
    let mut notices = vec![
        tr(lang, "wb.lineage.gap.prehost"),
        tr(lang, "wb.lineage.gap.session_events"),
    ];
    if has_more {
        notices.push(tr(lang, "wb.lineage.gap.next_page"));
    }
    if stale_snapshot {
        notices.push(tr(lang, "wb.lineage.gap.stale_snapshot"));
    }
    notices
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageNodeDetailView {
    pub has_selection: bool,
    pub title: String,
    pub lines: Vec<DetailLine>,
    pub genome_ref_line: String,
    pub provenance_lines: Vec<String>,
    pub organism_lines: Vec<String>,
    pub gaps: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
pub fn build_lineage_node_detail_view(
    selected_node: Option<u64>,
    nodes: &[LineageNodeV1],
    events: &[LineageEventV1],
    organism: Option<&OrganismViewV1>,
    organism_anchor: Option<(u64, u64)>,
    organism_state: WbLoadState,
    organism_error: Option<&V2BridgeError>,
    lang: Language,
) -> LineageNodeDetailView {
    let Some(selected) = selected_node else {
        return LineageNodeDetailView {
            has_selection: false,
            title: tr(lang, "wb.lineage.no_selection"),
            lines: Vec::new(),
            genome_ref_line: unavailable(lang),
            provenance_lines: Vec::new(),
            organism_lines: Vec::new(),
            gaps: vec![
                tr(lang, "wb.lineage.mutation_kind_unavailable"),
                tr(lang, "wb.lineage.fate_unavailable"),
            ],
        };
    };
    let Some(node) = nodes.iter().find(|node| node.lineage_id == selected) else {
        return LineageNodeDetailView {
            has_selection: false,
            title: tr(lang, "wb.lineage.no_selection"),
            lines: Vec::new(),
            genome_ref_line: unavailable(lang),
            provenance_lines: Vec::new(),
            organism_lines: Vec::new(),
            gaps: vec![
                tr(lang, "wb.lineage.mutation_kind_unavailable"),
                tr(lang, "wb.lineage.fate_unavailable"),
            ],
        };
    };
    let genome = genome_ref_for_node(node, events);
    let genome_ref_line = match &genome {
        Some(genome) => format!(
            "GenomeRefV1 isa_version={} · digest={}",
            genome.isa_version,
            genome.digest.to_hex()
        ),
        None => tf(
            lang,
            "wb.lineage.genome_ref_unavailable",
            &[&node.genome_digest.to_hex()],
        ),
    };
    let parent_line = match node.parent_lineage_id {
        Some(parent) => tf(lang, "wb.lineage.parent_primary", &[&parent.to_string()]),
        None => tr(lang, "wb.lineage.parent_unknown"),
    };
    let cells = lineage_cells_for_node(node.lineage_id, events);
    let cells_line = if cells.is_empty() {
        tr(lang, "wb.lineage.no_cells")
    } else {
        cells
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let hgt_donors: BTreeSet<u64> = events
        .iter()
        .filter_map(|event| match &event.payload {
            LineageEventPayloadV1::HorizontalTransfer {
                donor_lineage_id,
                recipient_lineage_id,
                ..
            } if *recipient_lineage_id == node.lineage_id => Some(*donor_lineage_id),
            _ => None,
        })
        .collect();
    let hgt_line = if hgt_donors.is_empty() {
        tr(lang, "wb.lineage.no_hgt_donors")
    } else {
        hgt_donors
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let line = |label_key: &str, value: String| DetailLine {
        label: tr(lang, label_key),
        value,
    };
    let lines = vec![
        line("wb.lineage.lineage_id", node.lineage_id.to_string()),
        line("wb.lineage.birth_tick", node.birth_tick.to_string()),
        line("wb.lineage.birth_depth", node.birth_depth.to_string()),
        line("wb.lineage.mutations", node.mutation_count.to_string()),
        line("wb.lineage.genome_digest", node.genome_digest.to_hex()),
        line("wb.lineage.parent", parent_line),
        line("wb.lineage.cells", cells_line),
    ];
    let provenance_lines = vec![
        format!("{}: {}", tr(lang, "wb.lineage.hgt_donors"), hgt_line),
        format!(
            "{}: {}",
            tr(lang, "wb.lineage.mutation_kind"),
            tr(lang, "wb.lineage.mutation_kind_unavailable")
        ),
        format!(
            "{}: {}",
            tr(lang, "wb.lineage.secondary_parents"),
            tr(lang, "wb.lineage.secondary_parents_unavailable")
        ),
        format!(
            "{}: {}",
            tr(lang, "wb.lineage.fate"),
            tr(lang, "wb.lineage.fate_unavailable")
        ),
    ];
    let anchor_cell = cells.first().copied();
    let organism_lines = match (anchor_cell, organism_state) {
        (None, _) => vec![format!(
            "{}: {}",
            tr(lang, "wb.lineage.organism"),
            tr(lang, "wb.lineage.organism_no_cell")
        )],
        (Some(cell_id), WbLoadState::Loaded) => {
            if let Some(view) = organism {
                if organism_anchor.is_none_or(|(_, anchor)| anchor == cell_id) {
                    vec![
                        format!(
                            "{}: GetOrganism (0x4003) · anchor_cell_id={cell_id}",
                            tr(lang, "wb.lineage.organism")
                        ),
                        format!(
                            "{}: {}",
                            tr(lang, "wb.lineage.organism_id"),
                            view.organism_id
                        ),
                        format!(
                            "{}: {} ({} {})",
                            tr(lang, "wb.lineage.organism_count"),
                            view.component_cell_count,
                            tr(lang, "wb.lineage.organism_cells_returned"),
                            view.cell_ids.len()
                        ),
                    ]
                } else {
                    vec![format!(
                        "{}: {}",
                        tr(lang, "wb.lineage.organism"),
                        tr(lang, "wb.lineage.organism_loading")
                    )]
                }
            } else {
                vec![format!(
                    "{}: {}",
                    tr(lang, "wb.lineage.organism"),
                    tr(lang, "wb.lineage.organism_unavailable")
                )]
            }
        }
        (Some(cell_id), WbLoadState::Loading | WbLoadState::Idle) => vec![format!(
            "{}: {} (anchor_cell_id={cell_id})",
            tr(lang, "wb.lineage.organism"),
            tr(lang, "wb.lineage.organism_loading")
        )],
        (Some(_), WbLoadState::Unavailable) => {
            let detail = organism_error
                .map(|error| sanitize_display(error.detail()))
                .unwrap_or_else(|| unavailable(lang));
            vec![format!(
                "{}: {} · {detail}",
                tr(lang, "wb.lineage.organism"),
                tr(lang, "wb.lineage.organism_unavailable")
            )]
        }
        (Some(_), WbLoadState::Error) => {
            let detail = organism_error
                .map(|error| {
                    format!(
                        "{} · {}",
                        error.code_name(),
                        sanitize_display(error.detail())
                    )
                })
                .unwrap_or_else(|| unavailable(lang));
            vec![format!(
                "{}: ⚠ {} · {detail}",
                tr(lang, "wb.lineage.organism"),
                tr(lang, "wb.lineage.organism_error")
            )]
        }
        (Some(_), WbLoadState::Empty) => vec![format!(
            "{}: {}",
            tr(lang, "wb.lineage.organism"),
            tr(lang, "wb.lineage.organism_unavailable")
        )],
    };
    LineageNodeDetailView {
        has_selection: true,
        title: format!(
            "{} #{}",
            tr(lang, "wb.lineage.details_title"),
            node.lineage_id
        ),
        lines,
        genome_ref_line,
        provenance_lines,
        organism_lines,
        gaps: vec![
            tr(lang, "wb.lineage.mutation_kind_unavailable"),
            tr(lang, "wb.lineage.secondary_parents_unavailable"),
            tr(lang, "wb.lineage.fate_unavailable"),
        ],
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeciesClusterView {
    pub cluster_id: u64,
    pub label: String,
    pub genome_digest: String,
    pub genome_short: String,
    pub lineage_count: usize,
    pub lineage_ids: Vec<u64>,
    pub birth_depth_min: u32,
    pub birth_depth_max: u32,
    pub mutation_min: u32,
    pub mutation_max: u32,
    pub birth_tick_min: u64,
    pub birth_tick_max: u64,
    pub is_selected: bool,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeciesHeuristicView {
    pub available: bool,
    pub title: String,
    pub tick: u64,
    pub inputs: Vec<String>,
    pub caveats: Vec<String>,
    pub clusters: Vec<SpeciesClusterView>,
    pub analytics_lines: Vec<String>,
    pub unavailable_reason: Option<String>,
}

pub fn build_species_heuristic(
    nodes: &[LineageNodeV1],
    events: &[LineageEventV1],
    snapshot: Option<&SnapshotRefV1>,
    active_tick: u64,
    analytics: Option<&AnalyticsViewV1>,
    selected_cluster_id: Option<u64>,
    lang: Language,
) -> SpeciesHeuristicView {
    let tick = snapshot
        .map(|snapshot| snapshot.tick)
        .unwrap_or(active_tick);
    let mut analytics_lines = Vec::new();
    match analytics {
        Some(view) if !view.samples.is_empty() => {
            let sample = view.samples.last().expect("non-empty samples");
            analytics_lines.push(format!(
                "GetAnalytics (0x4005) · tick {} · cell_count={} · organism_count={} · unique_genomes={} · diversity_q16_16={}",
                sample.tick,
                sample.cell_count,
                sample.organism_count,
                sample.unique_genomes,
                sample
                    .diversity_q16_16
                    .map(|value| format!("{value} ({})", format_q16_16(i64::from(value), 4)))
                    .unwrap_or_else(|| unavailable(lang)),
            ));
        }
        Some(_) => analytics_lines.push(tr(lang, "wb.species.input_analytics_empty")),
        None => analytics_lines.push(tr(lang, "wb.species.input_analytics_unavailable")),
    }
    let caveats = vec![
        tr(lang, "wb.species.caveat_heuristic"),
        tr(lang, "wb.species.caveat_hgt"),
        tr(lang, "wb.species.caveat_page"),
        tr(lang, "wb.species.caveat_no_roles"),
    ];
    if nodes.is_empty() {
        return SpeciesHeuristicView {
            available: false,
            title: tr(lang, "wb.species.title"),
            tick,
            inputs: vec![format!(
                "GetLineage (0x4004) · nodes=0 · events={} · tick={tick}",
                events.len()
            )],
            caveats,
            clusters: Vec::new(),
            analytics_lines,
            unavailable_reason: Some(tr(lang, "wb.species.unavailable")),
        };
    }
    let mut groups: BTreeMap<String, Vec<&LineageNodeV1>> = BTreeMap::new();
    for node in nodes {
        groups
            .entry(node.genome_digest.to_hex())
            .or_default()
            .push(node);
    }
    let mut clusters: Vec<SpeciesClusterView> = groups
        .into_iter()
        .map(|(digest, mut members)| {
            members.sort_by_key(|node| node.lineage_id);
            let cluster_id = members
                .iter()
                .map(|node| node.lineage_id)
                .min()
                .unwrap_or(0);
            let lineage_ids: Vec<u64> = members.iter().map(|node| node.lineage_id).collect();
            let birth_depth_min = members
                .iter()
                .map(|node| node.birth_depth)
                .min()
                .unwrap_or(0);
            let birth_depth_max = members
                .iter()
                .map(|node| node.birth_depth)
                .max()
                .unwrap_or(0);
            let mutation_min = members
                .iter()
                .map(|node| node.mutation_count)
                .min()
                .unwrap_or(0);
            let mutation_max = members
                .iter()
                .map(|node| node.mutation_count)
                .max()
                .unwrap_or(0);
            let birth_tick_min = members
                .iter()
                .map(|node| node.birth_tick)
                .min()
                .unwrap_or(0);
            let birth_tick_max = members
                .iter()
                .map(|node| node.birth_tick)
                .max()
                .unwrap_or(0);
            let short = digest_short(&digest);
            let label = tf(
                lang,
                "wb.species.cluster_label",
                &[&cluster_id.to_string(), &short],
            );
            let summary = tf(
                lang,
                "wb.species.cluster_summary",
                &[
                    &label,
                    &lineage_ids.len().to_string(),
                    &format!("{birth_depth_min}..={birth_depth_max}"),
                    &format!("{mutation_min}..={mutation_max}"),
                ],
            );
            SpeciesClusterView {
                cluster_id,
                label,
                genome_digest: digest,
                genome_short: short,
                lineage_count: members.len(),
                lineage_ids,
                birth_depth_min,
                birth_depth_max,
                mutation_min,
                mutation_max,
                birth_tick_min,
                birth_tick_max,
                is_selected: selected_cluster_id == Some(cluster_id),
                summary,
            }
        })
        .collect();
    clusters.sort_by_key(|cluster| cluster.cluster_id);
    SpeciesHeuristicView {
        available: true,
        title: tr(lang, "wb.species.title"),
        tick,
        inputs: vec![format!(
            "GetLineage (0x4004) · nodes={} · events={} · snapshot_tick={tick}",
            nodes.len(),
            events.len()
        )],
        caveats,
        clusters,
        analytics_lines,
        unavailable_reason: None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtinctArchiveRow {
    pub lineage_id: u64,
    pub cell_id: u64,
    pub tick: u64,
    pub sequence: u64,
    pub genome_digest: Option<String>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtinctArchiveView {
    pub rows: Vec<ExtinctArchiveRow>,
    pub state_line: String,
    pub caveats: Vec<String>,
}

pub fn build_extinct_archive(
    nodes: &[LineageNodeV1],
    events: &[LineageEventV1],
    lang: Language,
) -> ExtinctArchiveView {
    let digests: BTreeMap<u64, String> = nodes
        .iter()
        .map(|node| (node.lineage_id, node.genome_digest.to_hex()))
        .collect();
    let mut deaths: Vec<&LineageEventV1> = events
        .iter()
        .filter(|event| matches!(event.payload, LineageEventPayloadV1::Death { .. }))
        .collect();
    deaths.sort_by_key(|event| (event.tick, event.sequence));
    let rows: Vec<ExtinctArchiveRow> = deaths
        .into_iter()
        .filter_map(|event| match &event.payload {
            LineageEventPayloadV1::Death {
                lineage_id,
                cell_id,
            } => {
                let genome_digest = digests.get(lineage_id).cloned();
                let genome_line = genome_digest
                    .as_deref()
                    .map(|digest| format!("genome={}", digest_short(digest)))
                    .unwrap_or_else(|| tr(lang, "wb.species.extinct_no_genome"));
                let summary = tf(
                    lang,
                    "wb.species.extinct_row",
                    &[
                        &lineage_id.to_string(),
                        &cell_id.to_string(),
                        &event.tick.to_string(),
                        &genome_line,
                    ],
                );
                Some(ExtinctArchiveRow {
                    lineage_id: *lineage_id,
                    cell_id: *cell_id,
                    tick: event.tick,
                    sequence: event.sequence,
                    genome_digest,
                    summary,
                })
            }
            _ => None,
        })
        .collect();
    let state_line = if rows.is_empty() {
        tr(lang, "wb.species.extinct_empty")
    } else {
        tf(lang, "wb.species.extinct_count", &[&rows.len().to_string()])
    };
    ExtinctArchiveView {
        rows,
        state_line,
        caveats: vec![tr(lang, "wb.species.extinct_caveat")],
    }
}

// ---------------------------------------------------------------------------
// VGS transfer preview view models
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferPreviewView {
    pub has_preview: bool,
    pub lines: Vec<DetailLine>,
    pub issues: Vec<String>,
    pub apply_available: bool,
}

pub fn collision_policy_label(
    lang: Language,
    policy: vitagene_persistence::ImportCollisionPolicy,
) -> String {
    match policy {
        vitagene_persistence::ImportCollisionPolicy::FailOnConflict => {
            tr(lang, "wb.transfer.policy.fail_on_conflict")
        }
        vitagene_persistence::ImportCollisionPolicy::SkipIdentical => {
            tr(lang, "wb.transfer.policy.skip_identical")
        }
    }
}

pub fn head_policy_label(lang: Language, policy: vitagene_persistence::ImportHeadPolicy) -> String {
    match policy {
        vitagene_persistence::ImportHeadPolicy::NeverOverwrite => {
            tr(lang, "wb.transfer.head_policy.never_overwrite")
        }
        vitagene_persistence::ImportHeadPolicy::FillEmpty => {
            tr(lang, "wb.transfer.head_policy.fill_empty")
        }
        vitagene_persistence::ImportHeadPolicy::ReplaceHead => {
            tr(lang, "wb.transfer.head_policy.replace_head")
        }
    }
}

pub fn build_import_preview_view(
    preview: Option<&VgsImportPreview>,
    _state: WbLoadState,
    error: Option<&V2BridgeError>,
    lang: Language,
) -> TransferPreviewView {
    let Some(preview) = preview else {
        return TransferPreviewView {
            has_preview: false,
            lines: Vec::new(),
            issues: match error {
                Some(error) => vec![format_wb_error(lang, "wb.source.vgs_import_preview", error)],
                None => Vec::new(),
            },
            apply_available: false,
        };
    };
    let line = |label_key: &str, value: String| DetailLine {
        label: tr(lang, label_key),
        value,
    };
    let mut lines = vec![
        line(
            "wb.transfer.validation",
            if preview.validation_ok {
                format!("✓ {}", tr(lang, "wb.transfer.import_validation_ok"))
            } else {
                format!("⚠ {}", tr(lang, "wb.transfer.import_validation_failed"))
            },
        ),
        line(
            "wb.transfer.collision_policy",
            collision_policy_label(lang, preview.collision_policy),
        ),
        line(
            "wb.transfer.head_policy",
            head_policy_label(lang, preview.head_policy),
        ),
    ];
    let mut issues = Vec::new();
    if let Some(error) = &preview.validation_error {
        issues.push(sanitize_display(error));
    }
    if preview.validation_ok {
        lines.push(line(
            "wb.transfer.container_bytes",
            bytes_line(preview.container_bytes),
        ));
        lines.push(line(
            "wb.transfer.root_count",
            preview.root_count.to_string(),
        ));
        lines.push(line(
            "wb.transfer.object_count",
            preview.object_count.to_string(),
        ));
        lines.push(line(
            "wb.transfer.decompressed_bytes",
            bytes_line(preview.decompressed_bytes),
        ));
        lines.push(line(
            "wb.transfer.world_id",
            preview
                .world_id
                .map(|world| world.to_hex())
                .unwrap_or_else(|| unavailable(lang)),
        ));
        lines.push(line(
            "wb.transfer.schema_versions",
            if preview.schema_versions.is_empty() {
                unavailable(lang)
            } else {
                preview
                    .schema_versions
                    .iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        ));
        lines.push(line(
            "wb.transfer.preview_outcome",
            if preview.would_reject {
                format!("⚠ {}", tr(lang, "wb.transfer.would_reject"))
            } else {
                format!(
                    "✓ {} · {}",
                    tr(lang, "wb.transfer.would_import"),
                    tf(
                        lang,
                        "wb.transfer.would_summary",
                        &[
                            &preview.would_insert_checkpoints.to_string(),
                            &preview.would_skip_checkpoints.to_string(),
                            &preview.would_create_branches.to_string(),
                            &preview.would_update_heads.to_string(),
                        ]
                    )
                )
            },
        ));
        for checkpoint in &preview.checkpoints {
            let action = match checkpoint.action {
                VgsPreviewCheckpointAction::Insert => tr(lang, "wb.transfer.cp_action.insert"),
                VgsPreviewCheckpointAction::SkipIdentical => tr(lang, "wb.transfer.cp_action.skip"),
                VgsPreviewCheckpointAction::Conflict => tr(lang, "wb.transfer.cp_action.conflict"),
                VgsPreviewCheckpointAction::PrunedConflict => {
                    tr(lang, "wb.transfer.cp_action.pruned_conflict")
                }
            };
            lines.push(line(
                "wb.transfer.derived_checkpoints",
                tf(
                    lang,
                    "wb.transfer.checkpoint_line",
                    &[
                        &checkpoint
                            .checkpoint_id
                            .map(checkpoint_short)
                            .unwrap_or_else(|| unavailable(lang)),
                        &checkpoint.tick.to_string(),
                        &checkpoint.snapshot_schema_version.to_string(),
                        &action,
                    ],
                ),
            ));
        }
        for branch in &preview.branches {
            let action = match branch.action {
                VgsPreviewBranchAction::Create => tr(lang, "wb.transfer.br_action.create"),
                VgsPreviewBranchAction::SkipExisting => tr(lang, "wb.transfer.br_action.skip"),
                VgsPreviewBranchAction::Conflict => tr(lang, "wb.transfer.br_action.conflict"),
            };
            let head = if branch.head_would_update {
                format!(" · {}", tr(lang, "wb.transfer.head_would_update"))
            } else {
                String::new()
            };
            lines.push(line(
                "wb.transfer.derived_branches",
                tf(
                    lang,
                    "wb.transfer.branch_line",
                    &[
                        &sanitize_display(&branch.name),
                        &branch_short(branch.branch_id),
                        &action,
                        &head,
                    ],
                ),
            ));
        }
        if preview.conflicts.is_empty() {
            lines.push(line(
                "wb.transfer.conflicts",
                format!("✓ {}", tr(lang, "wb.transfer.no_conflicts")),
            ));
        } else {
            for conflict in &preview.conflicts {
                issues.push(format!("⚠ {}", sanitize_display(conflict)));
            }
        }
    }
    TransferPreviewView {
        has_preview: true,
        lines,
        issues,
        apply_available: preview.apply_available,
    }
}

pub fn build_export_preview_view(
    preview: Option<&VgsExportPreview>,
    _state: WbLoadState,
    error: Option<&V2BridgeError>,
    lang: Language,
) -> TransferPreviewView {
    let Some(preview) = preview else {
        return TransferPreviewView {
            has_preview: false,
            lines: Vec::new(),
            issues: match error {
                Some(error) => vec![format_wb_error(lang, "wb.source.vgs_export_preview", error)],
                None => Vec::new(),
            },
            apply_available: false,
        };
    };
    let line = |label_key: &str, value: String| DetailLine {
        label: tr(lang, label_key),
        value,
    };
    let mut lines = vec![
        line(
            "wb.transfer.validation",
            if preview.validation_ok {
                format!("✓ {}", tr(lang, "wb.transfer.export_ok"))
            } else {
                format!("⚠ {}", tr(lang, "wb.transfer.import_validation_failed"))
            },
        ),
        line(
            "wb.transfer.output_path",
            if preview.output_path.is_empty() {
                tr(lang, "wb.transfer.export_output_empty")
            } else {
                sanitize_display(&preview.output_path)
            },
        ),
        line(
            "wb.transfer.output_collision",
            if preview.output_exists {
                format!("⚠ {}", tr(lang, "wb.transfer.export_output_exists"))
            } else {
                format!("✓ {}", tr(lang, "wb.transfer.export_output_absent"))
            },
        ),
        line("wb.transfer.root_count", preview.root_count.to_string()),
        line("wb.transfer.object_count", preview.object_count.to_string()),
    ];
    for root in &preview.roots {
        lines.push(line(
            "wb.transfer.export_roots",
            tf(
                lang,
                "wb.transfer.export_root_line",
                &[
                    &checkpoint_short(root.checkpoint_id),
                    &branch_short(root.branch_id),
                    &root.tick.to_string(),
                    &root.snapshot_schema_version.to_string(),
                    &tr(
                        lang,
                        if root.v1_supported {
                            "wb.transfer.export_root_v1_supported"
                        } else {
                            "wb.transfer.export_root_v1_unsupported"
                        },
                    ),
                ],
            ),
        ));
    }
    let issues: Vec<String> = preview
        .errors
        .iter()
        .map(|error| format!("⚠ {}", sanitize_display(error)))
        .collect();
    TransferPreviewView {
        has_preview: true,
        lines,
        issues,
        apply_available: preview.apply_available,
    }
}

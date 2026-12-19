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

mod catalog_views;
mod checkpoint_views;
mod lineage_views;
mod model;
mod navigation;
mod replies;
mod species_transfer_views;
mod state;
#[allow(unused_imports)]
use catalog_views::*;
#[allow(unused_imports)]
use checkpoint_views::*;
#[allow(unused_imports)]
use lineage_views::*;
#[allow(unused_imports)]
use model::*;
#[allow(unused_imports)]
use navigation::*;
#[allow(unused_imports)]
use replies::*;
#[allow(unused_imports)]
use species_transfer_views::*;
#[allow(unused_imports)]
use state::*;
#[cfg(test)]
#[path = "../tests/unit/world_browser_support.rs"]
mod test_support;
#[allow(unused_imports)]
pub(crate) use catalog_views::BranchRowView;
#[allow(unused_imports)]
pub(crate) use catalog_views::CheckpointCatalogRowView;
#[allow(unused_imports)]
pub(crate) use catalog_views::ProtocolCheckpointRowView;
#[allow(unused_imports)]
pub(crate) use catalog_views::build_branch_rows;
#[allow(unused_imports)]
pub(crate) use catalog_views::build_catalog_checkpoint_rows;
#[allow(unused_imports)]
pub(crate) use catalog_views::build_protocol_checkpoint_rows;
#[allow(unused_imports)]
pub(crate) use checkpoint_views::CheckpointDetailView;
#[allow(unused_imports)]
pub(crate) use checkpoint_views::DetailLine;
#[allow(unused_imports)]
pub(crate) use checkpoint_views::UsageView;
#[allow(unused_imports)]
pub(crate) use checkpoint_views::VerifyView;
#[allow(unused_imports)]
pub(crate) use checkpoint_views::build_checkpoint_detail_view;
#[allow(unused_imports)]
pub(crate) use checkpoint_views::build_usage_view;
#[allow(unused_imports)]
pub(crate) use checkpoint_views::build_verify_view;
#[allow(unused_imports)]
pub(crate) use lineage_views::LineageColumnView;
#[allow(unused_imports)]
pub(crate) use lineage_views::LineageEdgeKind;
#[allow(unused_imports)]
pub(crate) use lineage_views::LineageEdgeView;
#[allow(unused_imports)]
pub(crate) use lineage_views::LineageLayout;
#[allow(unused_imports)]
pub(crate) use lineage_views::LineageNodeDetailView;
#[allow(unused_imports)]
pub(crate) use lineage_views::LineageNodeView;
#[allow(unused_imports)]
pub(crate) use lineage_views::build_lineage_layout;
#[allow(unused_imports)]
pub(crate) use lineage_views::build_lineage_node_detail_view;
#[allow(unused_imports)]
pub(crate) use lineage_views::lineage_cells_for_node;
#[allow(unused_imports)]
pub(crate) use lineage_views::lineage_gap_notices;
#[allow(unused_imports)]
pub(crate) use model::WB_ANALYTICS_MAX_SAMPLES;
#[allow(unused_imports)]
pub(crate) use model::WB_BRANCH_PAGE_LIMIT;
#[allow(unused_imports)]
pub(crate) use model::WB_CHECKPOINT_PAGE_LIMIT;
#[allow(unused_imports)]
pub(crate) use model::WB_LINEAGE_PAGE_LIMIT;
#[allow(unused_imports)]
pub(crate) use model::WB_ORGANISM_PAGE_LIMIT;
#[allow(unused_imports)]
pub(crate) use model::WbLoadState;
#[allow(unused_imports)]
pub(crate) use model::WbQueryKind;
#[allow(unused_imports)]
pub(crate) use model::WorldBrowserFocus;
#[allow(unused_imports)]
pub(crate) use model::WorldBrowserTab;
#[allow(unused_imports)]
pub(crate) use model::format_wb_error;
#[allow(unused_imports)]
pub(crate) use species_transfer_views::ExtinctArchiveRow;
#[allow(unused_imports)]
pub(crate) use species_transfer_views::ExtinctArchiveView;
#[allow(unused_imports)]
pub(crate) use species_transfer_views::SpeciesClusterView;
#[allow(unused_imports)]
pub(crate) use species_transfer_views::SpeciesHeuristicView;
#[allow(unused_imports)]
pub(crate) use species_transfer_views::TransferPreviewView;
#[allow(unused_imports)]
pub(crate) use species_transfer_views::build_export_preview_view;
#[allow(unused_imports)]
pub(crate) use species_transfer_views::build_extinct_archive;
#[allow(unused_imports)]
pub(crate) use species_transfer_views::build_import_preview_view;
#[allow(unused_imports)]
pub(crate) use species_transfer_views::build_species_heuristic;
#[allow(unused_imports)]
pub(crate) use species_transfer_views::collision_policy_label;
#[allow(unused_imports)]
pub(crate) use species_transfer_views::head_policy_label;
#[allow(unused_imports)]
pub(crate) use state::WorldBrowserState;

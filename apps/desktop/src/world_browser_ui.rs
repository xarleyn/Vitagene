//! GPUI rendering and desktop wiring for the World Browser / Timeline
//! branches / Lineage Explorer & Species overlay (VIT-71). Transport requests
//! go through `SimBridge`; all state transitions live in
//! [`crate::world_browser`].

#[allow(unused_imports)]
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

mod render_catalog;
mod render_lineage_species;
mod render_transfer;
mod request;
#[allow(unused_imports)]
use render_catalog::*;
#[allow(unused_imports)]
use render_lineage_species::*;
#[allow(unused_imports)]
use render_transfer::*;
#[allow(unused_imports)]
use request::*;

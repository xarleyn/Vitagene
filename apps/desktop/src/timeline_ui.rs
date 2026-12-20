//! GPUI rendering and desktop wiring for the Timeline / Analytics / Milestones
//! / Event Log overlay (VIT-69). Transport requests go through `SimBridge`; all
//! state transitions live in [`crate::timeline`].

#[allow(unused_imports)]
use super::*;

use crate::checkpoints::LastCheckpointAction;
use crate::i18n::{Language, sanitize_display, tr};
use crate::sim_bridge::V2BridgeError;
use crate::timeline::{
    AnalyticsChart, EventLogFilter, TIMELINE_ANALYTICS_MAX_SAMPLES, TIMELINE_BRANCH_PAGE_LIMIT,
    TIMELINE_PAGE_LIMIT, TimelineFocus, TimelineLoadState, TimelineQueryKind, TimelineTab,
    ValueMode, analytics_gap_notices, build_analytics_charts, build_detector_statuses,
    build_milestone_cards, event_log_gap_notices, format_query_error, milestone_gap_notices,
    replay_availability,
};

mod actions;
mod chronicle;
mod panel;
mod render_helpers;
mod sections;
#[allow(unused_imports)]
use actions::*;
#[allow(unused_imports)]
use panel::*;
#[allow(unused_imports)]
use render_helpers::*;
#[allow(unused_imports)]
use sections::*;

//! Desktop Timeline / Analytics / Milestones / Event Log state and view models
//! (VIT-69).
//!
//! Pure, deterministic UI state over the protocol v2.1 read-only query DTOs
//! (VIT-54 codec, VIT-81 host execution). Nothing here talks to the simulation
//! directly: correlated requests are issued through `SimBridge` and typed
//! replies are fed back into these handlers. Every displayed metric carries
//! explicit units, window, source query, aggregation and gap metadata; `None`
//! values are shown as absent, never as zero or fabricated numbers.

use std::collections::BTreeSet;

use vitagene_protocol::sim::{
    CheckpointSummaryV1, SimErrorCode, SimErrorV1, SimState, SnapshotRefV1,
};
use vitagene_protocol::sim_v2_queries::{
    AnalyticsSampleV1, AnalyticsViewV1, BranchesViewV1, DetectorStateV1, LineageEventPayloadV1,
    LineageNodeV1, MilestoneEventV1, MilestoneMetricsV1, MilestoneReasonV1, SimV2LineageEventKind,
    SimV2MilestoneCategory, WorldMetadataViewV1,
};
use vitagene_protocol::{BranchId, WorldId};

use crate::i18n::{Language, sanitize_display, tr};
use crate::sim_bridge::{CheckpointSupport, V2BridgeError, V2BridgeResult};

mod analytics;
mod events;
mod milestones;
mod model;
mod state;
#[allow(unused_imports)]
use analytics::*;
#[allow(unused_imports)]
use events::*;
#[allow(unused_imports)]
use milestones::*;
#[allow(unused_imports)]
use model::*;
#[allow(unused_imports)]
use state::*;
#[cfg(test)]
#[path = "../tests/unit/timeline_support.rs"]
mod test_support;
#[allow(unused_imports)]
pub(crate) use analytics::AnalyticsChart;
#[allow(unused_imports)]
pub(crate) use analytics::AnalyticsChartPoint;
#[allow(unused_imports)]
pub(crate) use analytics::AnalyticsMetric;
#[allow(unused_imports)]
pub(crate) use analytics::MetricFormat;
#[allow(unused_imports)]
pub(crate) use analytics::analytics_gap_notices;
#[allow(unused_imports)]
pub(crate) use analytics::analytics_source;
#[allow(unused_imports)]
pub(crate) use analytics::build_analytics_charts;
#[allow(unused_imports)]
pub(crate) use analytics::format_metric_number;
#[allow(unused_imports)]
pub(crate) use analytics::format_metric_value;
#[allow(unused_imports)]
pub(crate) use analytics::format_q16_16;
#[allow(unused_imports)]
pub(crate) use events::EventLogEntryView;
#[allow(unused_imports)]
pub(crate) use events::EventLogFilter;
#[allow(unused_imports)]
pub(crate) use events::ReplayAvailability;
#[allow(unused_imports)]
pub(crate) use events::build_event_log_entries;
#[allow(unused_imports)]
pub(crate) use events::event_log_gap_notices;
#[allow(unused_imports)]
pub(crate) use events::lineage_event_kind_label;
#[allow(unused_imports)]
pub(crate) use events::replay_availability;
#[allow(unused_imports)]
pub(crate) use milestones::DetectorStatusView;
#[allow(unused_imports)]
pub(crate) use milestones::MilestoneCardView;
#[allow(unused_imports)]
pub(crate) use milestones::MilestoneEvidenceRow;
#[allow(unused_imports)]
pub(crate) use milestones::MilestoneReasonView;
#[allow(unused_imports)]
pub(crate) use milestones::build_detector_statuses;
#[allow(unused_imports)]
pub(crate) use milestones::build_milestone_cards;
#[allow(unused_imports)]
pub(crate) use milestones::milestone_category_label;
#[allow(unused_imports)]
pub(crate) use milestones::milestone_gap_notices;
#[allow(unused_imports)]
pub(crate) use model::TIMELINE_ANALYTICS_MAX_SAMPLES;
#[allow(unused_imports)]
pub(crate) use model::TIMELINE_BRANCH_PAGE_LIMIT;
#[allow(unused_imports)]
pub(crate) use model::TIMELINE_PAGE_LIMIT;
#[allow(unused_imports)]
pub(crate) use model::TimelineFocus;
#[allow(unused_imports)]
pub(crate) use model::TimelineLoadState;
#[allow(unused_imports)]
pub(crate) use model::TimelineQueryKind;
#[allow(unused_imports)]
pub(crate) use model::TimelineTab;
#[allow(unused_imports)]
pub(crate) use model::ValueMode;
#[allow(unused_imports)]
pub(crate) use model::format_query_error;
#[allow(unused_imports)]
pub(crate) use model::is_unavailable_error;
#[allow(unused_imports)]
pub(crate) use state::TimelineState;

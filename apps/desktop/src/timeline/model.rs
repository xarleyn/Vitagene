#[allow(unused_imports)]
use super::*;

/// Page size requested for paged Timeline queries (milestones / lineage).
pub const TIMELINE_PAGE_LIMIT: u32 = 256;

/// Page size requested for `GetBranches` (protocol max 1024 branches).
pub const TIMELINE_BRANCH_PAGE_LIMIT: u32 = 1024;

/// Maximum analytics samples accepted by the protocol (`1..=1024`).
pub const TIMELINE_ANALYTICS_MAX_SAMPLES: u32 = 1024;

pub(super) fn tf(lang: Language, key: &str, args: &[&str]) -> String {
    let mut out = tr(lang, key);
    for arg in args {
        out = out.replacen("{}", arg, 1);
    }
    out
}

pub(super) fn short_hex(hex: &str, chars: usize) -> String {
    hex.chars().take(chars).collect()
}

/// Which representation of a metric value the Analytics view shows. Raw is
/// always preserved in the chart model and shown next to the displayed value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ValueMode {
    #[default]
    Raw,
    Displayed,
}

impl ValueMode {
    pub const fn label_key(self) -> &'static str {
        match self {
            ValueMode::Raw => "timeline.value.raw",
            ValueMode::Displayed => "timeline.value.displayed",
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            ValueMode::Raw => "raw",
            ValueMode::Displayed => "displayed",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "raw" => Some(ValueMode::Raw),
            "displayed" => Some(ValueMode::Displayed),
            _ => None,
        }
    }

    pub const fn toggle(self) -> Self {
        match self {
            ValueMode::Raw => ValueMode::Displayed,
            ValueMode::Displayed => ValueMode::Raw,
        }
    }
}

/// Tabs inside the Timeline overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TimelineTab {
    #[default]
    Analytics,
    Milestones,
    EventLog,
    Timeline,
    Chronicle,
}

impl TimelineTab {
    pub const ALL: [TimelineTab; 5] = [
        TimelineTab::Analytics,
        TimelineTab::Milestones,
        TimelineTab::EventLog,
        TimelineTab::Timeline,
        TimelineTab::Chronicle,
    ];

    pub const fn index(self) -> usize {
        match self {
            TimelineTab::Analytics => 0,
            TimelineTab::Milestones => 1,
            TimelineTab::EventLog => 2,
            TimelineTab::Timeline => 3,
            TimelineTab::Chronicle => 4,
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            TimelineTab::Analytics => "analytics",
            TimelineTab::Milestones => "milestones",
            TimelineTab::EventLog => "event_log",
            TimelineTab::Timeline => "timeline",
            TimelineTab::Chronicle => "chronicle",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            TimelineTab::Analytics => "timeline.tab.analytics",
            TimelineTab::Milestones => "timeline.tab.milestones",
            TimelineTab::EventLog => "timeline.tab.event_log",
            TimelineTab::Timeline => "timeline.tab.timeline",
            TimelineTab::Chronicle => "timeline.tab.chronicle",
        }
    }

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

/// Keyboard focus inside the Timeline overlay (visible focus ring).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimelineFocus {
    Tabs,
    Metrics,
    Milestones,
    Events,
    Checkpoints,
    ForkName,
}

impl TimelineFocus {
    pub const ALL: [TimelineFocus; 6] = [
        TimelineFocus::Tabs,
        TimelineFocus::Metrics,
        TimelineFocus::Milestones,
        TimelineFocus::Events,
        TimelineFocus::Checkpoints,
        TimelineFocus::ForkName,
    ];

    pub const fn label_key(self) -> &'static str {
        match self {
            TimelineFocus::Tabs => "timeline.focus.tabs",
            TimelineFocus::Metrics => "timeline.focus.metrics",
            TimelineFocus::Milestones => "timeline.focus.milestones",
            TimelineFocus::Events => "timeline.focus.events",
            TimelineFocus::Checkpoints => "timeline.focus.checkpoints",
            TimelineFocus::ForkName => "timeline.focus.fork_name",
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

/// Loading/lifecycle state of one Timeline query slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimelineLoadState {
    Idle,
    Loading,
    Loaded,
    Empty,
    Unavailable,
    Error,
}

impl TimelineLoadState {
    pub const fn label_key(self) -> &'static str {
        match self {
            TimelineLoadState::Idle => "timeline.state.idle",
            TimelineLoadState::Loading => "timeline.state.loading",
            TimelineLoadState::Loaded => "timeline.state.loaded",
            TimelineLoadState::Empty => "timeline.state.empty",
            TimelineLoadState::Unavailable => "timeline.state.unavailable",
            TimelineLoadState::Error => "timeline.state.error",
        }
    }

    pub const fn glyph(self) -> &'static str {
        match self {
            TimelineLoadState::Idle => "·",
            TimelineLoadState::Loading => "…",
            TimelineLoadState::Loaded => "●",
            TimelineLoadState::Empty => "○",
            TimelineLoadState::Unavailable => "◇",
            TimelineLoadState::Error => "⚠",
        }
    }
}

/// Which section a pending correlated v2 query belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimelineQueryKind {
    Analytics,
    Milestones,
    MilestonesMore,
    Lineage,
    LineageMore,
    Branches,
}

impl TimelineQueryKind {
    pub const fn label_key(self) -> &'static str {
        match self {
            TimelineQueryKind::Analytics => "timeline.source.get_analytics",
            TimelineQueryKind::Milestones | TimelineQueryKind::MilestonesMore => {
                "timeline.source.get_milestones"
            }
            TimelineQueryKind::Lineage | TimelineQueryKind::LineageMore => {
                "timeline.source.get_lineage"
            }
            TimelineQueryKind::Branches => "timeline.source.get_branches",
        }
    }
}

pub(super) fn query_error_state(error: &V2BridgeError) -> TimelineLoadState {
    match error {
        V2BridgeError::Sim(SimErrorV1 {
            code: SimErrorCode::CheckpointUnavailable,
            ..
        }) => TimelineLoadState::Unavailable,
        _ => TimelineLoadState::Error,
    }
}

pub(super) fn unexpected_query(detail: &str) -> V2BridgeError {
    V2BridgeError::Sim(SimErrorV1 {
        code: SimErrorCode::Internal,
        retryable: false,
        detail: detail.to_owned(),
    })
}

pub fn is_unavailable_error(error: &V2BridgeError) -> bool {
    query_error_state(error) == TimelineLoadState::Unavailable
}

/// Localized, non-color status line for a typed v2 query error.
pub fn format_query_error(lang: Language, operation_key: &str, error: &V2BridgeError) -> String {
    let class_key = if is_unavailable_error(error) {
        "timeline.error.class.unavailable"
    } else if error.retryable() {
        "timeline.error.class.retryable"
    } else {
        "timeline.error.class.terminal"
    };
    format!(
        "⚠ {}: {} · {} · {} · {}",
        tr(lang, "timeline.error"),
        tr(lang, operation_key),
        error.code_name(),
        tr(lang, class_key),
        sanitize_display(error.detail())
    )
}

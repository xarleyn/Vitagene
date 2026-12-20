//! Headless Leaderboard model/controller (VIT-142).
//!
//! The model is snapshot-bound and read-only: it builds `LeaderboardQueryV1`
//! requests, enforces throttling/stale-ignore semantics, keeps loaded rows,
//! filtering/sorting/page-cursor state, selection/detail/compare state and
//! keyboard navigation. It never calls the simulation, never mutates the
//! world and never touches RNG or `state_hash`.

use std::collections::VecDeque;
use std::ops::Range;

use vitagene_analytics::fitness::DEFAULT_PARETO_AXES;
use vitagene_protocol::ProtocolError;
use vitagene_protocol::ids::Digest;
use vitagene_protocol::sim::{GenomeRefV1, PageRequestV1, SnapshotRefV1};
use vitagene_protocol::sim_v2_queries::{
    LeaderboardPageV1, LeaderboardQueryV1, LifeFilter, MAX_LEADERBOARD_PAGE, RankingGroup,
    RankingMetric, ScorecardV1, SimV2QueryId, SimV2QueryPayloadV1, SimV2QueryResultV1,
};
use vitagene_render::PhenotypeVisual;

use crate::command::LeaderboardAction;
use crate::localization::{
    LeaderboardLanguage, LeaderboardTextKey, UnitKind, phenotype_visual_from_dto, text,
};
use crate::presentation::{
    CompareKey, CompareModel, DetailView, build_compare_model, build_detail, row_key,
    row_search_text,
};

/// Requested page size for `GetGenomeLeaderboard` (clamped to the protocol
/// maximum of 256 rows per page).
pub const LEADERBOARD_DEFAULT_PAGE_SIZE: u32 = 64;

/// Default minimum interval between live snapshot refreshes in logical ms.
pub const LEADERBOARD_DEFAULT_MIN_INTERVAL_MS: u64 = 500;

/// Default minimum tick delta between live snapshot refreshes.
pub const LEADERBOARD_DEFAULT_MIN_TICK_DELTA: u64 = 30;

/// Maximum candidates selected for side-by-side comparison.
pub const LEADERBOARD_COMPARE_LIMIT: usize = 3;

/// Number of top-ranked visible candidates shown in the compact top-3 strip.
/// The main table renders the remaining visible rows starting at index 3.
pub const LEADERBOARD_PODIUM_ROWS: usize = 3;

/// Stable row identity inside a ranking group.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LeaderboardRowKey {
    /// Cell row keyed by `cell_id` (Cells group).
    Cell(u64),
    /// Genome row keyed by content-addressed genome reference.
    Genome(GenomeRefV1),
    /// Lineage row keyed by `lineage_id`.
    Lineage(u64),
}

/// Sortable main-table column with its protocol ranking metric.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LeaderboardColumn {
    /// Completed lifespan (`RankingMetric::Longevity`).
    Lifespan,
    /// Energy efficiency (`RankingMetric::Efficiency`).
    Efficiency,
    /// Offspring count (`RankingMetric::Offspring`).
    Offspring,
    /// Energy throughput rate (`RankingMetric::EnergyRate`).
    EnergyRate,
    /// Matter throughput rate (`RankingMetric::MatterRate`).
    MatterRate,
    /// Action count (`RankingMetric::Actions`).
    Actions,
    /// Mutation count (`RankingMetric::Mutations`).
    Mutations,
}

impl LeaderboardColumn {
    /// Columns in main-table display order.
    pub const ALL: [Self; 7] = [
        Self::Lifespan,
        Self::Efficiency,
        Self::Offspring,
        Self::EnergyRate,
        Self::MatterRate,
        Self::Actions,
        Self::Mutations,
    ];

    /// Protocol ranking metric bound to this column.
    pub const fn metric(self) -> RankingMetric {
        match self {
            Self::Lifespan => RankingMetric::Longevity,
            Self::Efficiency => RankingMetric::Efficiency,
            Self::Offspring => RankingMetric::Offspring,
            Self::EnergyRate => RankingMetric::EnergyRate,
            Self::MatterRate => RankingMetric::MatterRate,
            Self::Actions => RankingMetric::Actions,
            Self::Mutations => RankingMetric::Mutations,
        }
    }

    /// Default sort direction when switching to this column.
    pub const fn default_descending(self) -> bool {
        true
    }

    /// Localized column header.
    pub const fn label(self, language: LeaderboardLanguage) -> &'static str {
        match self {
            Self::Lifespan => text(language, LeaderboardTextKey::ColumnLifespan),
            Self::Efficiency => text(language, LeaderboardTextKey::ColumnEfficiency),
            Self::Offspring => text(language, LeaderboardTextKey::ColumnOffspring),
            Self::EnergyRate => text(language, LeaderboardTextKey::ColumnEnergyRate),
            Self::MatterRate => text(language, LeaderboardTextKey::ColumnMatterRate),
            Self::Actions => text(language, LeaderboardTextKey::ColumnActions),
            Self::Mutations => text(language, LeaderboardTextKey::ColumnMutations),
        }
    }

    /// Unit kind shown in the header.
    pub const fn unit(self) -> UnitKind {
        match self {
            Self::Lifespan => UnitKind::Ticks,
            Self::Efficiency => UnitKind::Ratio,
            Self::Offspring => UnitKind::Count,
            Self::EnergyRate | Self::MatterRate => UnitKind::RawPerSecond,
            Self::Actions | Self::Mutations => UnitKind::Count,
        }
    }
}

/// Snapshot-bound server query filters plus the local-only search string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaderboardFilters {
    /// Active ranking group tab.
    pub group: RankingGroup,
    /// Alive/dead/all filter.
    pub life: LifeFilter,
    /// Inclusive window start tick (`0` = from genesis).
    pub from_tick: u64,
    /// Inclusive window end tick (`None` = snapshot tick).
    pub to_tick: Option<u64>,
    /// Optional genome filter (`GenomeRefV1`).
    pub genome: Option<GenomeRefV1>,
    /// Optional lineage filter.
    pub lineage: Option<u64>,
    /// Minimum career age in ticks.
    pub min_age: u64,
    /// Minimum included records per group (`>= 1`).
    pub min_observations: u32,
    /// Client-side search over loaded rows only.
    pub search: String,
}

impl Default for LeaderboardFilters {
    fn default() -> Self {
        Self {
            group: RankingGroup::Cells,
            life: LifeFilter::All,
            from_tick: 0,
            to_tick: None,
            genome: None,
            lineage: None,
            min_age: 0,
            min_observations: 1,
            search: String::new(),
        }
    }
}

impl LeaderboardFilters {
    /// True when all query filters (except local search) equal `other`.
    pub fn query_affecting_eq(&self, other: &Self) -> bool {
        self.group == other.group
            && self.life == other.life
            && self.from_tick == other.from_tick
            && self.to_tick == other.to_tick
            && self.genome == other.genome
            && self.lineage == other.lineage
            && self.min_age == other.min_age
            && self.min_observations == other.min_observations
    }

    /// Default filters for one ranking group.
    pub fn for_group(group: RankingGroup) -> Self {
        Self {
            group,
            ..Self::default()
        }
    }

    /// Number of active non-default filters, excluding local search and the
    /// ranking group. `Life != All` counts as one active filter; each of the
    /// six secondary filters counts individually.
    pub fn active_filter_count(&self) -> usize {
        usize::from(self.life != LifeFilter::All)
            + usize::from(self.from_tick != 0)
            + usize::from(self.to_tick.is_some())
            + usize::from(self.genome.is_some())
            + usize::from(self.lineage.is_some())
            + usize::from(self.min_age != 0)
            + usize::from(self.min_observations > 1)
    }

    /// True when no query filters are active besides the ranking group.
    pub fn is_query_default(&self) -> bool {
        self.active_filter_count() == 0
    }
}

/// Server-side sort state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeaderboardSort {
    /// Ranking metric sent to `LeaderboardQueryV1::sort`.
    pub metric: RankingMetric,
    /// Descending when true (default for all main columns).
    pub descending: bool,
}

impl Default for LeaderboardSort {
    fn default() -> Self {
        Self {
            metric: RankingMetric::Longevity,
            descending: true,
        }
    }
}

/// Live refresh throttling parameters (logical milliseconds + tick delta).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeaderboardThrottle {
    /// Minimum logical ms between page-1 refresh requests.
    pub min_interval_ms: u64,
    /// Minimum snapshot tick advance since the last requested snapshot.
    pub min_tick_delta: u64,
}

impl Default for LeaderboardThrottle {
    fn default() -> Self {
        Self {
            min_interval_ms: LEADERBOARD_DEFAULT_MIN_INTERVAL_MS,
            min_tick_delta: LEADERBOARD_DEFAULT_MIN_TICK_DELTA,
        }
    }
}

impl LeaderboardThrottle {
    /// Custom throttle.
    pub const fn new(min_interval_ms: u64, min_tick_delta: u64) -> Self {
        Self {
            min_interval_ms,
            min_tick_delta,
        }
    }

    /// Disable throttling (used by tests or paused playback).
    pub const fn disabled() -> Self {
        Self {
            min_interval_ms: 0,
            min_tick_delta: 0,
        }
    }
}

/// Live vs frozen snapshot binding mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LeaderboardSnapshotMode {
    /// Follow the newest committed snapshot with throttling.
    #[default]
    Live,
    /// Keep queries bound to the frozen snapshot and ignore live updates.
    Frozen,
}

/// Visible model state, mapped directly from protocol observation state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LeaderboardStatus {
    /// No bound snapshot or host marked the query unavailable.
    Unavailable,
    /// A page request is in flight or a throttled refresh is pending.
    Loading,
    /// Loaded successfully with zero rows.
    Empty,
    /// Last request failed or returned an invalid page.
    Error,
    /// Loaded rows are available.
    Ready,
}

/// One loaded scorecard row with its resolved phenotype visual.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaderboardRow {
    /// Protocol scorecard DTO.
    pub score: ScorecardV1,
    /// Resolved phenotype visual for the representative genome, if present.
    pub visual: Option<PhenotypeVisual>,
    group: RankingGroup,
    search_text: String,
}

impl LeaderboardRow {
    /// Construct a row and precompute its searchable text blob.
    pub fn new(group: RankingGroup, score: ScorecardV1, visual: Option<PhenotypeVisual>) -> Self {
        let search_text = row_search_text(group, &score);
        Self {
            score,
            visual,
            group,
            search_text,
        }
    }

    /// Ranking group the row was loaded for.
    pub const fn group(&self) -> RankingGroup {
        self.group
    }

    /// Stable row key within its ranking group.
    pub fn key(&self) -> LeaderboardRowKey {
        row_key(self.group, &self.score)
    }

    /// Lowercase searchable text (cell/lineage/rank/genome short+hex).
    pub fn search_text(&self) -> &str {
        &self.search_text
    }
}

/// One outgoing read-only `GetGenomeLeaderboard` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaderboardRequest {
    /// Monotonic request id used to correlate replies and ignore stale ones.
    pub request_id: u64,
    /// Query-context generation; increments for each new page-1 query context.
    pub generation: u64,
    /// Snapshot binding carried by the query.
    pub snapshot: SnapshotRefV1,
    /// True when this request appends the next cursor page to existing rows.
    pub append: bool,
    /// Canonical protocol query (sort/filters/page cursor/limit).
    pub query: LeaderboardQueryV1,
}

impl LeaderboardRequest {
    /// Protocol query id (`GetGenomeLeaderboard = 0x400C`).
    pub const fn query_id(&self) -> SimV2QueryId {
        SimV2QueryId::GetGenomeLeaderboard
    }

    /// Typed protocol payload ready for desktop/SimHost transport.
    pub fn payload(&self) -> SimV2QueryPayloadV1 {
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(self.query.clone()))
    }

    /// Validate the protocol query.
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.query.validate(self.query_id())
    }

    /// Cursor requested by this page request.
    pub fn cursor(&self) -> Option<&[u8]> {
        self.query.page.cursor.as_deref()
    }

    /// Zero-based row offset encoded by the cursor (`0` for first page).
    pub fn offset(&self) -> Result<usize, ProtocolError> {
        self.query.offset()
    }
}

/// Result of accepting a response/error for a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaderboardResponseOutcome {
    /// Page applied to the model (replaced or appended).
    Applied {
        /// Number of rows newly added by this page.
        rows_added: usize,
    },
    /// Response was for an outdated snapshot/request and was ignored.
    Stale,
    /// Response was malformed or carried a host error.
    Error(String),
    /// Host reported the query as unavailable.
    Unavailable,
}

/// Keyboard key understood by the headless model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LeaderboardKey {
    /// Tab: next focus area.
    Tab,
    /// Shift+Tab: previous focus area.
    BackTab,
    /// Up arrow.
    Up,
    /// Down arrow.
    Down,
    /// Left arrow.
    Left,
    /// Right arrow.
    Right,
    /// Home key.
    Home,
    /// End key.
    End,
    /// PageUp key.
    PageUp,
    /// PageDown key.
    PageDown,
    /// Enter key.
    Enter,
    /// Escape key.
    Escape,
    /// Backspace key.
    Backspace,
    /// Delete key.
    Delete,
    /// Printable character (including space).
    Char(char),
}

/// Internal keyboard focus sections of the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LeaderboardFocusArea {
    /// Ranking group tabs.
    Tabs,
    /// Local search field.
    Search,
    /// Filter chips and editable values.
    Filters,
    /// Sortable column headers.
    Headers,
    /// Virtualized table rows.
    Table,
    /// Detail drawer actions (included in Tab order only while open).
    Detail,
}

impl LeaderboardFocusArea {
    /// Deterministic Tab order including detail.
    pub const ALL: [Self; 6] = [
        Self::Tabs,
        Self::Search,
        Self::Filters,
        Self::Headers,
        Self::Table,
        Self::Detail,
    ];

    /// Localized focus-area label key.
    pub const fn label_key(self) -> LeaderboardTextKey {
        match self {
            Self::Tabs => LeaderboardTextKey::FocusTabs,
            Self::Search => LeaderboardTextKey::FocusSearch,
            Self::Filters => LeaderboardTextKey::FocusFilters,
            Self::Headers => LeaderboardTextKey::FocusHeaders,
            Self::Table => LeaderboardTextKey::FocusTable,
            Self::Detail => LeaderboardTextKey::FocusDetail,
        }
    }
}

/// Focusable filter control inside the Filters area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FilterControl {
    /// Life filter chip (Enter cycles All/Alive/Dead).
    Life,
    /// Window start tick.
    FromTick,
    /// Window end tick (empty = snapshot).
    ToTick,
    /// Minimum age.
    MinAge,
    /// Minimum observations.
    MinObservations,
    /// Genome filter (`isa:hex` or 64-hex).
    Genome,
    /// Lineage filter.
    Lineage,
    /// Reset filters action.
    Reset,
}

impl FilterControl {
    /// Filter control order.
    pub const ALL: [Self; 8] = [
        Self::Life,
        Self::FromTick,
        Self::ToTick,
        Self::MinAge,
        Self::MinObservations,
        Self::Genome,
        Self::Lineage,
        Self::Reset,
    ];

    /// True when Enter starts inline text editing.
    pub const fn editable(self) -> bool {
        matches!(
            self,
            Self::FromTick
                | Self::ToTick
                | Self::MinAge
                | Self::MinObservations
                | Self::Genome
                | Self::Lineage
        )
    }

    /// Allowed characters for inline editing.
    pub fn allows_char(self, ch: char) -> bool {
        match self {
            Self::FromTick | Self::ToTick | Self::MinAge | Self::MinObservations => {
                ch.is_ascii_digit()
            }
            Self::Lineage => ch.is_ascii_digit(),
            Self::Genome => ch.is_ascii_hexdigit() || ch == ':',
            Self::Life | Self::Reset => false,
        }
    }

    /// Localized label.
    pub const fn label(self, language: LeaderboardLanguage) -> &'static str {
        match self {
            Self::Life => text(language, LeaderboardTextKey::LifeFilter),
            Self::FromTick => text(language, LeaderboardTextKey::FromTick),
            Self::ToTick => text(language, LeaderboardTextKey::ToTick),
            Self::MinAge => text(language, LeaderboardTextKey::MinAge),
            Self::MinObservations => text(language, LeaderboardTextKey::MinObservations),
            Self::Genome => text(language, LeaderboardTextKey::GenomeFilter),
            Self::Lineage => text(language, LeaderboardTextKey::LineageFilter),
            Self::Reset => text(language, LeaderboardTextKey::ResetFilters),
        }
    }
}

/// Active inline filter edit buffer (applied on Enter, cancelled by Esc).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterEdit {
    /// Control being edited.
    pub control: FilterControl,
    /// Current text buffer.
    pub buffer: String,
}

/// Result of toggling a compare candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CompareToggle {
    /// Candidate added to compare.
    Added,
    /// Candidate removed from compare.
    Removed,
    /// Limit of 3 candidates reached; nothing changed.
    LimitReached,
}

/// Action groups shown in the detail drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LeaderboardDetailAction {
    /// Emit `LeaderboardAction::OpenGenomeLab`.
    OpenGenomeLab,
    /// Emit `LeaderboardAction::ShowOnTimeline`.
    ShowOnTimeline,
    /// Emit `LeaderboardAction::ShowInLineage`.
    ShowInLineage,
    /// Emit `LeaderboardAction::FollowCell` (only for living sample).
    FollowCell,
    /// Toggle compare membership of the selected row.
    ToggleCompare,
    /// Close the detail drawer.
    Close,
}

impl LeaderboardDetailAction {
    /// Detail action order.
    pub const ALL: [Self; 6] = [
        Self::OpenGenomeLab,
        Self::ShowOnTimeline,
        Self::ShowInLineage,
        Self::FollowCell,
        Self::ToggleCompare,
        Self::Close,
    ];

    /// Localized action label.
    pub const fn label(self, language: LeaderboardLanguage) -> &'static str {
        match self {
            Self::OpenGenomeLab => text(language, LeaderboardTextKey::ActionOpenGenomeLab),
            Self::ShowOnTimeline => text(language, LeaderboardTextKey::ActionShowTimeline),
            Self::ShowInLineage => text(language, LeaderboardTextKey::ActionShowLineage),
            Self::FollowCell => text(language, LeaderboardTextKey::ActionFollowCell),
            Self::ToggleCompare => text(language, LeaderboardTextKey::ActionCompare),
            Self::Close => text(language, LeaderboardTextKey::ActionCloseDetail),
        }
    }
}

/// Compute the bounded visible row range for a virtualized table.
pub fn virtual_window_range(
    row_count: usize,
    first_visible: usize,
    visible_rows: usize,
) -> Range<usize> {
    if row_count == 0 || visible_rows == 0 {
        return 0..0;
    }
    let start = first_visible.min(row_count);
    let end = start.saturating_add(visible_rows).min(row_count);
    start..end
}

/// Headless snapshot-bound Leaderboard controller.
#[derive(Debug, Clone)]
pub struct LeaderboardModel {
    language: LeaderboardLanguage,
    filters: LeaderboardFilters,
    sort: LeaderboardSort,
    page_size: u32,
    throttle: LeaderboardThrottle,
    now_ms: u64,
    mode: LeaderboardSnapshotMode,
    latest_live_snapshot: Option<SnapshotRefV1>,
    frozen_snapshot: Option<SnapshotRefV1>,
    data_snapshot: Option<SnapshotRefV1>,
    unavailable_reason: Option<String>,
    error: Option<String>,
    in_flight: Option<LeaderboardRequest>,
    pending_refresh: bool,
    generation: u64,
    next_request_id: u64,
    last_request_at_ms: Option<u64>,
    last_request_snapshot: Option<SnapshotRefV1>,
    requests_issued: u64,
    stale_responses: u64,
    rows: Vec<LeaderboardRow>,
    visible_indices: Vec<usize>,
    total: u32,
    evicted: u64,
    base_hz: u32,
    next_cursor: Option<Vec<u8>>,
    loaded_pages: usize,
    selected_visible: Option<usize>,
    selected_key: Option<LeaderboardRowKey>,
    detail_open: bool,
    detail_action_index: usize,
    compare_keys: Vec<CompareKey>,
    compare_limit_reached: bool,
    focus_area: LeaderboardFocusArea,
    focused_filter: FilterControl,
    filter_edit: Option<FilterEdit>,
    focused_column: usize,
    outbox: VecDeque<LeaderboardRequest>,
    pending_actions: Vec<LeaderboardAction>,
}

impl Default for LeaderboardModel {
    fn default() -> Self {
        Self::new()
    }
}

impl LeaderboardModel {
    /// Create a model with EN language, default filters/sort and live mode.
    pub fn new() -> Self {
        Self::with_language(LeaderboardLanguage::En)
    }

    /// Create a model with a specific UI language.
    pub fn with_language(language: LeaderboardLanguage) -> Self {
        Self {
            language,
            filters: LeaderboardFilters::default(),
            sort: LeaderboardSort::default(),
            page_size: LEADERBOARD_DEFAULT_PAGE_SIZE,
            throttle: LeaderboardThrottle::default(),
            now_ms: 0,
            mode: LeaderboardSnapshotMode::Live,
            latest_live_snapshot: None,
            frozen_snapshot: None,
            data_snapshot: None,
            unavailable_reason: None,
            error: None,
            in_flight: None,
            pending_refresh: false,
            generation: 0,
            next_request_id: 0,
            last_request_at_ms: None,
            last_request_snapshot: None,
            requests_issued: 0,
            stale_responses: 0,
            rows: Vec::new(),
            visible_indices: Vec::new(),
            total: 0,
            evicted: 0,
            base_hz: 0,
            next_cursor: None,
            loaded_pages: 0,
            selected_visible: None,
            selected_key: None,
            detail_open: false,
            detail_action_index: 0,
            compare_keys: Vec::new(),
            compare_limit_reached: false,
            focus_area: LeaderboardFocusArea::Tabs,
            focused_filter: FilterControl::Life,
            filter_edit: None,
            focused_column: 0,
            outbox: VecDeque::new(),
            pending_actions: Vec::new(),
        }
    }

    // ------------------------------------------------------------------
    // Basic configuration/getters
    // ------------------------------------------------------------------

    /// Current UI language.
    pub const fn language(&self) -> LeaderboardLanguage {
        self.language
    }

    /// Change UI language (no request, presentation only).
    pub fn set_language(&mut self, language: LeaderboardLanguage) -> bool {
        let changed = self.language != language;
        self.language = language;
        changed
    }

    /// Current filters.
    pub const fn filters(&self) -> &LeaderboardFilters {
        &self.filters
    }

    /// Current sort.
    pub const fn sort(&self) -> LeaderboardSort {
        self.sort
    }

    /// Page size sent in `PageRequestV1::limit`.
    pub const fn page_size(&self) -> u32 {
        self.page_size
    }

    /// Change page size (clamped to `1..=MAX_LEADERBOARD_PAGE`); starts a new
    /// page-1 query when changed.
    pub fn set_page_size(&mut self, page_size: u32) -> bool {
        let clamped = page_size.clamp(1, MAX_LEADERBOARD_PAGE as u32);
        if clamped == self.page_size {
            return false;
        }
        self.page_size = clamped;
        self.start_new_query();
        true
    }

    /// Current throttle parameters.
    pub const fn throttle(&self) -> LeaderboardThrottle {
        self.throttle
    }

    /// Replace throttle parameters.
    pub fn set_throttle(&mut self, throttle: LeaderboardThrottle) {
        self.throttle = throttle;
    }

    /// Current logical clock in ms.
    pub const fn now_ms(&self) -> u64 {
        self.now_ms
    }

    /// Update the logical clock used by throttling.
    pub fn set_now_ms(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
    }

    /// Current snapshot mode (live/frozen).
    pub const fn snapshot_mode(&self) -> LeaderboardSnapshotMode {
        self.mode
    }

    /// Latest host snapshot received via [`Self::update_live_snapshot`].
    pub fn latest_live_snapshot(&self) -> Option<&SnapshotRefV1> {
        self.latest_live_snapshot.as_ref()
    }

    /// Snapshot currently bound to queries (live newest or frozen snapshot).
    pub fn effective_snapshot(&self) -> Option<SnapshotRefV1> {
        match self.mode {
            LeaderboardSnapshotMode::Live => self.latest_live_snapshot.clone(),
            LeaderboardSnapshotMode::Frozen => self
                .frozen_snapshot
                .clone()
                .or_else(|| self.data_snapshot.clone()),
        }
    }

    /// Snapshot of the currently loaded rows.
    pub fn data_snapshot(&self) -> Option<&SnapshotRefV1> {
        self.data_snapshot.as_ref()
    }

    /// Current status derived from snapshot/loading/error/rows state.
    pub fn status(&self) -> LeaderboardStatus {
        if self.unavailable_reason.is_some() || self.effective_snapshot().is_none() {
            LeaderboardStatus::Unavailable
        } else if self.in_flight.is_some() || self.pending_refresh {
            LeaderboardStatus::Loading
        } else if self.error.is_some() {
            LeaderboardStatus::Error
        } else if self.data_snapshot.is_none() || self.rows.is_empty() {
            LeaderboardStatus::Empty
        } else {
            LeaderboardStatus::Ready
        }
    }

    /// Last error message, if any.
    pub fn error_message(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Host-provided unavailable reason, if any.
    pub fn unavailable_reason(&self) -> Option<&str> {
        self.unavailable_reason.as_deref()
    }

    // ------------------------------------------------------------------
    // Rows and visible projection
    // ------------------------------------------------------------------

    /// All loaded rows (possibly accumulated over multiple pages).
    pub fn rows(&self) -> &[LeaderboardRow] {
        &self.rows
    }

    /// Number of rows passing the local search filter.
    pub fn visible_len(&self) -> usize {
        self.visible_indices.len()
    }

    /// Indices into [`Self::rows`] after local search filtering.
    pub fn visible_indices(&self) -> &[usize] {
        &self.visible_indices
    }

    /// Row at a visible index (after local search filtering).
    pub fn visible_row(&self, visible_index: usize) -> Option<&LeaderboardRow> {
        self.visible_indices
            .get(visible_index)
            .and_then(|index| self.rows.get(*index))
    }

    /// All visible rows as references.
    pub fn visible_rows(&self) -> Vec<&LeaderboardRow> {
        self.visible_indices
            .iter()
            .filter_map(|index| self.rows.get(*index))
            .collect()
    }

    /// Top-3 visible rows for the compact podium strip (in ranking order).
    pub fn podium_rows(&self) -> Vec<&LeaderboardRow> {
        (0..LEADERBOARD_PODIUM_ROWS)
            .filter_map(|index| self.visible_row(index))
            .collect()
    }

    /// Number of visible rows rendered in the main table. The top-3 strip
    /// candidates are excluded, so a full page of `page_size` loaded rows
    /// shows `page_size - 3` table rows.
    pub fn table_len(&self) -> usize {
        self.visible_indices
            .len()
            .saturating_sub(LEADERBOARD_PODIUM_ROWS)
    }

    /// Map a main-table row index (0-based) to the full visible/selection
    /// index, which starts at [`LEADERBOARD_PODIUM_ROWS`] (rank 4 when ranks
    /// are consecutive).
    pub fn table_visible_index(&self, table_index: usize) -> Option<usize> {
        let visible_index = table_index.checked_add(LEADERBOARD_PODIUM_ROWS)?;
        (visible_index < self.visible_indices.len()).then_some(visible_index)
    }

    /// Row at a main-table row index (top-3 strip candidates excluded).
    pub fn table_row(&self, table_index: usize) -> Option<&LeaderboardRow> {
        self.table_visible_index(table_index)
            .and_then(|visible_index| self.visible_row(visible_index))
    }

    /// Server-reported total number of matching rows.
    pub const fn total(&self) -> u32 {
        self.total
    }

    /// Server-reported evicted career records count.
    pub const fn evicted(&self) -> u64 {
        self.evicted
    }

    /// World base frequency from the last page.
    pub const fn base_hz(&self) -> u32 {
        self.base_hz
    }

    /// Number of loaded pages accumulated into [`Self::rows`].
    pub const fn loaded_pages(&self) -> usize {
        self.loaded_pages
    }

    /// Cursor for the next page, if the server reported one.
    pub fn next_cursor(&self) -> Option<&[u8]> {
        self.next_cursor.as_deref()
    }

    /// True when a next cursor exists and a page can be requested now.
    pub fn can_load_more(&self) -> bool {
        if self.unavailable_reason.is_some() || self.in_flight.is_some() {
            return false;
        }
        let Some(snapshot) = self.effective_snapshot() else {
            return false;
        };
        if self.data_snapshot.as_ref() != Some(&snapshot) {
            return false;
        }
        self.next_cursor.is_some()
    }

    /// True when the in-flight request is an append/next-page request.
    pub fn is_loading_more(&self) -> bool {
        self.in_flight
            .as_ref()
            .is_some_and(|request| request.append)
    }

    /// Number of stale responses ignored so far.
    pub const fn stale_responses(&self) -> u64 {
        self.stale_responses
    }

    /// Number of requests emitted so far.
    pub const fn requests_issued(&self) -> u64 {
        self.requests_issued
    }

    /// Current in-flight request id, if any.
    pub fn in_flight_request_id(&self) -> Option<u64> {
        self.in_flight.as_ref().map(|request| request.request_id)
    }

    /// Current in-flight request, if any.
    pub fn in_flight_request(&self) -> Option<&LeaderboardRequest> {
        self.in_flight.as_ref()
    }

    // ------------------------------------------------------------------
    // Snapshot binding, throttle, live/frozen
    // ------------------------------------------------------------------

    /// Drop all references to a previous world while preserving UI preferences
    /// and monotonic request IDs so late replies cannot match new requests.
    pub fn reset_world_context(&mut self) {
        self.reset_for_new_query();
        self.clear_compare();
        self.mode = LeaderboardSnapshotMode::Live;
        self.frozen_snapshot = None;
        self.latest_live_snapshot = None;
        self.last_request_snapshot = None;
        self.last_request_at_ms = None;
        self.unavailable_reason = None;
        self.filters = LeaderboardFilters::for_group(self.filters.group);
        self.focus_area = LeaderboardFocusArea::Tabs;
        self.outbox.clear();
        self.pending_actions.clear();
    }

    /// Feed the newest committed host snapshot and update the logical clock.
    ///
    /// In live mode this schedules a throttled page-1 refresh; in frozen mode
    /// the snapshot is remembered for later but queries stay frozen.
    pub fn update_live_snapshot(&mut self, snapshot: SnapshotRefV1, now_ms: u64) {
        self.now_ms = now_ms;
        if self.latest_live_snapshot.as_ref() == Some(&snapshot) {
            return;
        }
        let context_changed = self.latest_live_snapshot.as_ref().is_some_and(|old| {
            old.world_epoch != snapshot.world_epoch || old.branch_id != snapshot.branch_id
        });
        if context_changed {
            self.reset_world_context();
        }
        let target = snapshot.clone();
        self.latest_live_snapshot = Some(target.clone());
        if self.mode == LeaderboardSnapshotMode::Frozen {
            return;
        }
        if let Some(in_flight) = &self.in_flight {
            if in_flight.snapshot == target {
                return;
            }
            self.pending_refresh = true;
            return;
        }
        if self.data_snapshot.as_ref() == Some(&target)
            && self.error.is_none()
            && self.unavailable_reason.is_none()
        {
            self.pending_refresh = false;
            return;
        }
        self.maybe_request_live(now_ms, context_changed);
    }

    /// Poll throttled refresh scheduling using the supplied logical time.
    pub fn poll(&mut self, now_ms: u64) -> bool {
        self.now_ms = now_ms;
        if self.mode != LeaderboardSnapshotMode::Live
            || !self.pending_refresh
            || self.in_flight.is_some()
        {
            return false;
        }
        let Some(target) = self.latest_live_snapshot.clone() else {
            return false;
        };
        if self.data_snapshot.as_ref() == Some(&target)
            && self.error.is_none()
            && self.unavailable_reason.is_none()
        {
            self.pending_refresh = false;
            return false;
        }
        if !self.throttle_allows(&target, now_ms) {
            return false;
        }
        self.emit_page_request(target, false, None, now_ms)
    }

    /// Switch between live and frozen snapshot binding.
    pub fn set_snapshot_mode(&mut self, mode: LeaderboardSnapshotMode) -> bool {
        if mode == self.mode {
            return false;
        }
        match mode {
            LeaderboardSnapshotMode::Frozen => {
                self.frozen_snapshot = self
                    .data_snapshot
                    .clone()
                    .or_else(|| self.latest_live_snapshot.clone());
                self.mode = LeaderboardSnapshotMode::Frozen;
                if let Some(in_flight) = &self.in_flight
                    && Some(&in_flight.snapshot) != self.frozen_snapshot.as_ref()
                {
                    self.in_flight = None;
                }
                self.pending_refresh = false;
                if let Some(snapshot) = self.frozen_snapshot.clone()
                    && self.data_snapshot.as_ref() != Some(&snapshot)
                    && self
                        .in_flight
                        .as_ref()
                        .is_none_or(|request| request.snapshot != snapshot)
                {
                    self.error = None;
                    self.emit_page_request(snapshot, false, None, self.now_ms);
                }
            }
            LeaderboardSnapshotMode::Live => {
                self.mode = LeaderboardSnapshotMode::Live;
                self.frozen_snapshot = None;
                let target = self.latest_live_snapshot.clone();
                if let Some(in_flight) = &self.in_flight
                    && Some(&in_flight.snapshot) != target.as_ref()
                {
                    self.in_flight = None;
                }
                self.pending_refresh = false;
                if let Some(snapshot) = target
                    && self.data_snapshot.as_ref() != Some(&snapshot)
                    && self
                        .in_flight
                        .as_ref()
                        .is_none_or(|request| request.snapshot != snapshot)
                {
                    self.error = None;
                    self.emit_page_request(snapshot, false, None, self.now_ms);
                }
            }
        }
        true
    }

    /// Freeze or unfreeze the current snapshot.
    pub fn set_frozen(&mut self, frozen: bool) -> bool {
        self.set_snapshot_mode(if frozen {
            LeaderboardSnapshotMode::Frozen
        } else {
            LeaderboardSnapshotMode::Live
        })
    }

    /// Toggle live/frozen mode and return the new mode.
    pub fn toggle_snapshot_mode(&mut self) -> LeaderboardSnapshotMode {
        let next = match self.mode {
            LeaderboardSnapshotMode::Live => LeaderboardSnapshotMode::Frozen,
            LeaderboardSnapshotMode::Frozen => LeaderboardSnapshotMode::Live,
        };
        self.set_snapshot_mode(next);
        self.mode
    }

    fn throttle_allows(&self, snapshot: &SnapshotRefV1, now_ms: u64) -> bool {
        let (Some(last_at), Some(last_snapshot)) =
            (self.last_request_at_ms, self.last_request_snapshot.as_ref())
        else {
            return true;
        };
        if last_snapshot.world_epoch != snapshot.world_epoch
            || last_snapshot.branch_id != snapshot.branch_id
        {
            return true;
        }
        let time_ok = now_ms.saturating_sub(last_at) >= self.throttle.min_interval_ms;
        // A newer committed tick must advance by `min_tick_delta`; retries at
        // the same snapshot are gated by the time interval alone so a
        // transient rejection cannot wedge the loading state forever.
        let tick_ok = snapshot.tick <= last_snapshot.tick
            || snapshot.tick.saturating_sub(last_snapshot.tick) >= self.throttle.min_tick_delta;
        time_ok && tick_ok
    }

    fn maybe_request_live(&mut self, now_ms: u64, force: bool) -> bool {
        let Some(target) = self.latest_live_snapshot.clone() else {
            return false;
        };
        if self.unavailable_reason.is_some() {
            return false;
        }
        if let Some(in_flight) = &self.in_flight {
            if in_flight.snapshot == target {
                self.pending_refresh = false;
                return false;
            }
            self.pending_refresh = true;
            return false;
        }
        if !force
            && self.data_snapshot.as_ref() == Some(&target)
            && self.error.is_none()
            && self.unavailable_reason.is_none()
        {
            self.pending_refresh = false;
            return false;
        }
        if !force && !self.throttle_allows(&target, now_ms) {
            self.pending_refresh = true;
            return false;
        }
        self.emit_page_request(target, false, None, now_ms)
    }

    fn schedule_after_stale(&mut self) {
        if self.mode != LeaderboardSnapshotMode::Live {
            return;
        }
        let Some(target) = self.latest_live_snapshot.clone() else {
            return;
        };
        if self.data_snapshot.as_ref() == Some(&target)
            && self.error.is_none()
            && self.unavailable_reason.is_none()
        {
            return;
        }
        self.pending_refresh = true;
        self.maybe_request_live(self.now_ms, false);
    }

    /// Host explicitly marks the leaderboard unavailable (e.g. capability not
    /// implemented or snapshot not available).
    pub fn mark_unavailable(&mut self, reason: impl Into<String>) {
        self.unavailable_reason = Some(reason.into());
        self.error = None;
        self.in_flight = None;
        self.pending_refresh = false;
    }

    /// Clear a host unavailable mark; does not emit a request by itself.
    pub fn clear_unavailable(&mut self) {
        self.unavailable_reason = None;
    }

    // ------------------------------------------------------------------
    // Request construction and query context changes
    // ------------------------------------------------------------------

    fn normalized_window(filters: &LeaderboardFilters, snapshot_tick: u64) -> (u64, Option<u64>) {
        let mut from = filters.from_tick.min(snapshot_tick);
        let mut end = filters
            .to_tick
            .map_or(snapshot_tick, |to| to.min(snapshot_tick));
        if from > end {
            std::mem::swap(&mut from, &mut end);
        }
        let to = filters.to_tick.map(|_| end);
        (from, to)
    }

    fn build_query(
        &self,
        snapshot: &SnapshotRefV1,
        cursor: Option<Vec<u8>>,
    ) -> Result<LeaderboardQueryV1, ProtocolError> {
        let (from_tick, to_tick) = Self::normalized_window(&self.filters, snapshot.tick);
        let mut query = LeaderboardQueryV1::new(snapshot.clone());
        query.group = self.filters.group;
        query.life = self.filters.life;
        query.cell_id = None;
        query.genome = self.filters.genome.clone();
        query.lineage = self.filters.lineage;
        query.from_tick = from_tick;
        query.to_tick = to_tick;
        query.min_age = self.filters.min_age;
        query.min_observations = self.filters.min_observations.max(1);
        query.sort = self.sort.metric;
        query.descending = self.sort.descending;
        query.pareto_x = DEFAULT_PARETO_AXES.x;
        query.pareto_y = DEFAULT_PARETO_AXES.y;
        query.page = PageRequestV1 {
            limit: self.page_size.clamp(1, MAX_LEADERBOARD_PAGE as u32),
            cursor,
        };
        query.validate(SimV2QueryId::GetGenomeLeaderboard)?;
        Ok(query)
    }

    fn emit_page_request(
        &mut self,
        snapshot: SnapshotRefV1,
        append: bool,
        cursor: Option<Vec<u8>>,
        now_ms: u64,
    ) -> bool {
        let query = match self.build_query(&snapshot, cursor) {
            Ok(query) => query,
            Err(error) => {
                self.in_flight = None;
                self.pending_refresh = false;
                self.error = Some(format!(
                    "{}{error}",
                    text(self.language, LeaderboardTextKey::ErrorInvalidQuery)
                ));
                return false;
            }
        };
        if !append {
            self.generation = self.generation.saturating_add(1);
        }
        self.next_request_id = self.next_request_id.saturating_add(1);
        let request = LeaderboardRequest {
            request_id: self.next_request_id,
            generation: self.generation,
            snapshot: snapshot.clone(),
            append,
            query,
        };
        self.outbox.push_back(request.clone());
        self.in_flight = Some(request);
        self.requests_issued = self.requests_issued.saturating_add(1);
        self.error = None;
        self.unavailable_reason = None;
        self.pending_refresh = false;
        self.last_request_at_ms = Some(now_ms);
        self.last_request_snapshot = Some(snapshot);
        true
    }

    fn reset_for_new_query(&mut self) {
        self.in_flight = None;
        self.pending_refresh = false;
        self.rows.clear();
        self.visible_indices.clear();
        self.total = 0;
        self.evicted = 0;
        self.base_hz = 0;
        self.next_cursor = None;
        self.loaded_pages = 0;
        self.data_snapshot = None;
        self.selected_visible = None;
        self.selected_key = None;
        self.detail_open = false;
        self.detail_action_index = 0;
        self.error = None;
        self.filter_edit = None;
    }

    fn start_new_query(&mut self) -> bool {
        self.reset_for_new_query();
        let Some(snapshot) = self.effective_snapshot() else {
            return false;
        };
        let now_ms = self.now_ms;
        self.emit_page_request(snapshot, false, None, now_ms)
    }

    /// Replace all filters. Query-affecting changes start a new page-1 query;
    /// a search-only change filters loaded rows locally without a request.
    pub fn set_filters(&mut self, mut filters: LeaderboardFilters) -> bool {
        filters.min_observations = filters.min_observations.max(1);
        if filters == self.filters {
            return false;
        }
        let query_changed = !filters.query_affecting_eq(&self.filters);
        let group_changed = filters.group != self.filters.group;
        let search_changed = filters.search != self.filters.search;
        self.filters = filters;
        if group_changed {
            self.compare_keys.clear();
            self.compare_limit_reached = false;
            self.focused_filter = FilterControl::Life;
            self.filter_edit = None;
        }
        if query_changed {
            self.start_new_query();
            return true;
        }
        if search_changed {
            self.rebuild_visible_preserving_selection();
            return true;
        }
        false
    }

    /// Switch active ranking tab (Cells/Genomes/Lineages).
    pub fn set_group(&mut self, group: RankingGroup) -> bool {
        if self.filters.group == group {
            return false;
        }
        let mut filters = self.filters.clone();
        filters.group = group;
        self.set_filters(filters)
    }

    /// Set life filter (all/alive/dead).
    pub fn set_life_filter(&mut self, life: LifeFilter) -> bool {
        if self.filters.life == life {
            return false;
        }
        let mut filters = self.filters.clone();
        filters.life = life;
        self.set_filters(filters)
    }

    /// Set inclusive time window (`to_tick = None` means snapshot tick).
    pub fn set_time_window(&mut self, from_tick: u64, to_tick: Option<u64>) -> bool {
        if self.filters.from_tick == from_tick && self.filters.to_tick == to_tick {
            return false;
        }
        let mut filters = self.filters.clone();
        filters.from_tick = from_tick;
        filters.to_tick = to_tick;
        self.set_filters(filters)
    }

    /// Set genome filter.
    pub fn set_genome_filter(&mut self, genome: Option<GenomeRefV1>) -> bool {
        if self.filters.genome == genome {
            return false;
        }
        let mut filters = self.filters.clone();
        filters.genome = genome;
        self.set_filters(filters)
    }

    /// Set lineage filter.
    pub fn set_lineage_filter(&mut self, lineage: Option<u64>) -> bool {
        if self.filters.lineage == lineage {
            return false;
        }
        let mut filters = self.filters.clone();
        filters.lineage = lineage;
        self.set_filters(filters)
    }

    /// Set minimum career age.
    pub fn set_min_age(&mut self, min_age: u64) -> bool {
        if self.filters.min_age == min_age {
            return false;
        }
        let mut filters = self.filters.clone();
        filters.min_age = min_age;
        self.set_filters(filters)
    }

    /// Set minimum observations per group.
    pub fn set_min_observations(&mut self, min_observations: u32) -> bool {
        let min_observations = min_observations.max(1);
        if self.filters.min_observations == min_observations {
            return false;
        }
        let mut filters = self.filters.clone();
        filters.min_observations = min_observations;
        self.set_filters(filters)
    }

    /// Set local search query over loaded rows (no protocol request).
    pub fn set_search(&mut self, search: impl Into<String>) -> bool {
        let search = search.into();
        if self.filters.search == search {
            return false;
        }
        self.filters.search = search;
        self.rebuild_visible_preserving_selection();
        true
    }

    /// Reset query filters and search for the current group.
    pub fn reset_filters(&mut self) -> bool {
        let mut filters = LeaderboardFilters::for_group(self.filters.group);
        filters.min_observations = 1;
        self.filter_edit = None;
        self.set_filters(filters)
    }

    /// Set sort metric/direction and start a new page-1 query.
    pub fn set_sort(&mut self, sort: LeaderboardSort) -> bool {
        if sort == self.sort {
            return false;
        }
        self.sort = sort;
        self.start_new_query();
        true
    }

    /// Click/activate a sortable column header.
    ///
    /// Clicking the active column toggles descending/ascending; clicking a
    /// different column selects it with its default descending direction.
    pub fn sort_by_column(&mut self, column: LeaderboardColumn) -> bool {
        let metric = column.metric();
        let descending = if self.sort.metric == metric {
            !self.sort.descending
        } else {
            column.default_descending()
        };
        self.set_sort(LeaderboardSort { metric, descending })
    }

    /// Toggle sort on an arbitrary protocol metric.
    pub fn toggle_sort_metric(&mut self, metric: RankingMetric, default_descending: bool) -> bool {
        let descending = if self.sort.metric == metric {
            !self.sort.descending
        } else {
            default_descending
        };
        self.set_sort(LeaderboardSort { metric, descending })
    }

    /// Re-query the current effective snapshot from the first page.
    ///
    /// Keeps currently loaded rows until the reply arrives (for retry/refresh),
    /// cancels any older in-flight request (its late reply becomes stale).
    pub fn refresh(&mut self) -> bool {
        self.in_flight = None;
        self.pending_refresh = false;
        self.error = None;
        let Some(snapshot) = self.effective_snapshot() else {
            return false;
        };
        let now_ms = self.now_ms;
        self.emit_page_request(snapshot, false, None, now_ms)
    }

    /// Request and append the next cursor page.
    pub fn load_next_page(&mut self) -> bool {
        if self.unavailable_reason.is_some() || self.in_flight.is_some() {
            return false;
        }
        let Some(snapshot) = self.effective_snapshot() else {
            return false;
        };
        if self.data_snapshot.as_ref() != Some(&snapshot) {
            return false;
        }
        let Some(cursor) = self.next_cursor.clone() else {
            return false;
        };
        self.error = None;
        let now_ms = self.now_ms;
        self.emit_page_request(snapshot, true, Some(cursor), now_ms)
    }

    // ------------------------------------------------------------------
    // Response handling
    // ------------------------------------------------------------------

    fn rebuild_visible(&mut self, select_key: Option<LeaderboardRowKey>) {
        let query = self.filters.search.trim().to_lowercase();
        self.visible_indices.clear();
        if query.is_empty() {
            self.visible_indices.extend(0..self.rows.len());
        } else {
            self.visible_indices.extend(
                self.rows
                    .iter()
                    .enumerate()
                    .filter_map(|(index, row)| row.search_text().contains(&query).then_some(index)),
            );
        }
        self.selected_visible = select_key.and_then(|key| {
            self.visible_indices
                .iter()
                .position(|index| self.rows.get(*index).is_some_and(|row| row.key() == key))
        });
        self.selected_key = self
            .selected_visible
            .and_then(|index| self.visible_row(index).map(|row| row.key()));
        if self.selected_visible.is_none() {
            self.detail_open = false;
            self.detail_action_index = 0;
        }
    }

    fn rebuild_visible_preserving_selection(&mut self) {
        let key = self.selected_key.clone();
        self.rebuild_visible(key);
    }

    /// Accept a `LeaderboardPageV1` reply for `request_id`.
    pub fn accept_page(
        &mut self,
        request_id: u64,
        page: LeaderboardPageV1,
    ) -> LeaderboardResponseOutcome {
        let Some(request) = self.in_flight.as_ref() else {
            self.stale_responses = self.stale_responses.saturating_add(1);
            return LeaderboardResponseOutcome::Stale;
        };
        if request.request_id != request_id {
            self.stale_responses = self.stale_responses.saturating_add(1);
            return LeaderboardResponseOutcome::Stale;
        }
        if page.snapshot != request.snapshot {
            self.stale_responses = self.stale_responses.saturating_add(1);
            self.in_flight = None;
            self.schedule_after_stale();
            return LeaderboardResponseOutcome::Stale;
        }
        if self.effective_snapshot().as_ref() != Some(&page.snapshot) {
            self.stale_responses = self.stale_responses.saturating_add(1);
            self.in_flight = None;
            self.schedule_after_stale();
            return LeaderboardResponseOutcome::Stale;
        }
        if let Err(error) = page.validate() {
            self.in_flight = None;
            let message = format!(
                "{}{error}",
                text(self.language, LeaderboardTextKey::ErrorInvalidPage)
            );
            self.error = Some(message.clone());
            return LeaderboardResponseOutcome::Error(message);
        }

        let request = self.in_flight.take().expect("checked in-flight request");
        let append = request.append;
        let group = self.filters.group;
        let LeaderboardPageV1 {
            snapshot,
            base_hz,
            total,
            evicted,
            next_cursor,
            rows,
            previews,
        } = page;
        let mut new_rows = Vec::with_capacity(rows.len());
        for mut score in rows {
            let visual = score.preview.and_then(|index| {
                previews.get(index as usize).and_then(|(genome, visual)| {
                    (genome == &score.sample.genome).then(|| phenotype_visual_from_dto(visual))
                })
            });
            // Keep the DTO's preview slot index intact for debugging, but store
            // the resolved visual on the row so rows survive page eviction.
            let _ = &mut score;
            new_rows.push(LeaderboardRow::new(group, score, visual));
        }
        let rows_added = new_rows.len();
        self.data_snapshot = Some(snapshot);
        self.base_hz = base_hz;
        self.total = total;
        self.evicted = evicted;
        self.next_cursor = next_cursor;
        if append {
            self.rows.extend(new_rows);
            self.loaded_pages = self.loaded_pages.max(1).saturating_add(1);
        } else {
            self.rows = new_rows;
            self.loaded_pages = 1;
        }
        self.error = None;
        self.unavailable_reason = None;
        self.pending_refresh = false;
        let previous_key = self.selected_key.clone();
        self.rebuild_visible(previous_key);
        LeaderboardResponseOutcome::Applied { rows_added }
    }

    /// Accept a typed `SimV2QueryResultV1` reply for `request_id`.
    pub fn accept_result(
        &mut self,
        request_id: u64,
        result: &SimV2QueryResultV1,
    ) -> LeaderboardResponseOutcome {
        match result {
            SimV2QueryResultV1::GenomeLeaderboard(page) => {
                self.accept_page(request_id, (**page).clone())
            }
            _ => {
                if self
                    .in_flight
                    .as_ref()
                    .is_none_or(|request| request.request_id != request_id)
                {
                    self.stale_responses = self.stale_responses.saturating_add(1);
                    return LeaderboardResponseOutcome::Stale;
                }
                self.in_flight = None;
                let message =
                    text(self.language, LeaderboardTextKey::ErrorUnexpectedResult).to_string();
                self.error = Some(message.clone());
                LeaderboardResponseOutcome::Error(message)
            }
        }
    }

    /// Accept a host error for `request_id`; outdated errors are ignored.
    pub fn accept_error(
        &mut self,
        request_id: u64,
        message: impl Into<String>,
    ) -> LeaderboardResponseOutcome {
        let Some(request) = self.in_flight.as_ref() else {
            self.stale_responses = self.stale_responses.saturating_add(1);
            return LeaderboardResponseOutcome::Stale;
        };
        if request.request_id != request_id {
            self.stale_responses = self.stale_responses.saturating_add(1);
            return LeaderboardResponseOutcome::Stale;
        }
        let request = self.in_flight.take().expect("checked in-flight request");
        if self.effective_snapshot().as_ref() != Some(&request.snapshot) {
            self.stale_responses = self.stale_responses.saturating_add(1);
            self.schedule_after_stale();
            return LeaderboardResponseOutcome::Stale;
        }
        let message = message.into();
        self.pending_refresh = false;
        self.error = Some(message.clone());
        LeaderboardResponseOutcome::Error(message)
    }

    /// Accept a retryable host rejection (for example `StaleSnapshot` while
    /// the live world advances between frame capture and query execution).
    ///
    /// The current request is cleared as stale and counted, never entering the
    /// terminal `Error` state; live mode schedules another throttled refresh.
    /// The caller should use [`Self::accept_error`] for non-retryable failures
    /// or for frozen-snapshot queries that cannot be re-bound to the host.
    pub fn accept_transient_stale(&mut self, request_id: u64) -> LeaderboardResponseOutcome {
        let Some(request) = self.in_flight.as_ref() else {
            self.stale_responses = self.stale_responses.saturating_add(1);
            return LeaderboardResponseOutcome::Stale;
        };
        if request.request_id != request_id {
            self.stale_responses = self.stale_responses.saturating_add(1);
            return LeaderboardResponseOutcome::Stale;
        }
        let _request = self.in_flight.take().expect("checked in-flight request");
        self.stale_responses = self.stale_responses.saturating_add(1);
        if self.mode == LeaderboardSnapshotMode::Live {
            self.schedule_after_stale();
        }
        LeaderboardResponseOutcome::Stale
    }

    /// Accept a host "unavailable/unsupported" reply for `request_id`.
    pub fn accept_unavailable(
        &mut self,
        request_id: u64,
        reason: impl Into<String>,
    ) -> LeaderboardResponseOutcome {
        let Some(request) = self.in_flight.as_ref() else {
            self.stale_responses = self.stale_responses.saturating_add(1);
            return LeaderboardResponseOutcome::Stale;
        };
        if request.request_id != request_id {
            self.stale_responses = self.stale_responses.saturating_add(1);
            return LeaderboardResponseOutcome::Stale;
        }
        let request = self.in_flight.take().expect("checked in-flight request");
        if self.effective_snapshot().as_ref() != Some(&request.snapshot) {
            self.stale_responses = self.stale_responses.saturating_add(1);
            self.schedule_after_stale();
            return LeaderboardResponseOutcome::Stale;
        }
        self.pending_refresh = false;
        self.error = None;
        self.unavailable_reason = Some(reason.into());
        LeaderboardResponseOutcome::Unavailable
    }

    // ------------------------------------------------------------------
    // Outgoing transport queues
    // ------------------------------------------------------------------

    /// Take the next queued outgoing request.
    pub fn take_request(&mut self) -> Option<LeaderboardRequest> {
        self.outbox.pop_front()
    }

    /// Drain all queued outgoing requests.
    pub fn drain_requests(&mut self) -> Vec<LeaderboardRequest> {
        self.outbox.drain(..).collect()
    }

    /// Number of queued outgoing requests.
    pub fn queued_request_count(&self) -> usize {
        self.outbox.len()
    }

    /// Drain typed host actions emitted by user interactions.
    pub fn take_actions(&mut self) -> Vec<LeaderboardAction> {
        std::mem::take(&mut self.pending_actions)
    }

    // ------------------------------------------------------------------
    // Selection, detail and compare
    // ------------------------------------------------------------------

    /// Selected visible index, if any.
    pub const fn selected_visible_index(&self) -> Option<usize> {
        self.selected_visible
    }

    /// Selected row key, if any.
    pub fn selected_key(&self) -> Option<&LeaderboardRowKey> {
        self.selected_key.as_ref()
    }

    /// Selected visible row, if any.
    pub fn selected_row(&self) -> Option<&LeaderboardRow> {
        self.selected_visible
            .and_then(|index| self.visible_row(index))
    }

    /// Detail model for the selected row, if any.
    pub fn selected_detail(&self) -> Option<DetailView> {
        self.selected_row()
            .map(|row| build_detail(self.filters.group, row, self.base_hz))
    }

    /// Select a visible row index (clamped/validated).
    pub fn select_visible(&mut self, index: usize) -> bool {
        if index >= self.visible_indices.len() {
            return false;
        }
        self.selected_visible = Some(index);
        self.selected_key = self.visible_row(index).map(|row| row.key());
        true
    }

    /// Select a visible row and open the detail drawer.
    pub fn open_detail_for_visible(&mut self, index: usize) -> bool {
        if !self.select_visible(index) {
            return false;
        }
        self.detail_open = true;
        self.detail_action_index = 0;
        true
    }

    /// True when the detail drawer is open.
    pub const fn detail_open(&self) -> bool {
        self.detail_open
    }

    /// Close the detail drawer.
    pub fn close_detail(&mut self) -> bool {
        let was_open = self.detail_open;
        self.detail_open = false;
        self.detail_action_index = 0;
        was_open
    }

    /// Focused detail action index.
    pub const fn detail_action_index(&self) -> usize {
        self.detail_action_index
    }

    /// Focused detail action.
    pub fn focused_detail_action(&self) -> LeaderboardDetailAction {
        LeaderboardDetailAction::ALL[self
            .detail_action_index
            .min(LeaderboardDetailAction::ALL.len() - 1)]
    }

    /// True when a detail action can be activated for the selected row.
    pub fn detail_action_enabled(&self, action: LeaderboardDetailAction) -> bool {
        if action == LeaderboardDetailAction::Close {
            return true;
        }
        let Some(detail) = self.selected_detail() else {
            return false;
        };
        if action == LeaderboardDetailAction::FollowCell {
            return detail.life.sample_censored;
        }
        true
    }

    /// Activate a typed detail action; pushes host actions/navigation.
    pub fn trigger_detail_action(&mut self, action: LeaderboardDetailAction) -> bool {
        if action == LeaderboardDetailAction::Close {
            self.close_detail();
            return true;
        }
        let Some(detail) = self.selected_detail() else {
            return false;
        };
        let Some(snapshot) = self.data_snapshot.clone() else {
            return false;
        };
        match action {
            LeaderboardDetailAction::OpenGenomeLab => {
                self.pending_actions.push(LeaderboardAction::OpenGenomeLab {
                    snapshot,
                    genome: detail.identity.genome.clone(),
                    cell_id: detail.identity.cell_id,
                    lineage_id: detail.identity.lineage_id,
                });
                true
            }
            LeaderboardDetailAction::ShowOnTimeline => {
                self.pending_actions
                    .push(LeaderboardAction::ShowOnTimeline {
                        snapshot,
                        cell_id: detail.identity.cell_id,
                        lineage_id: detail.identity.lineage_id,
                        genome: detail.identity.genome.clone(),
                    });
                true
            }
            LeaderboardDetailAction::ShowInLineage => {
                self.pending_actions.push(LeaderboardAction::ShowInLineage {
                    snapshot,
                    cell_id: detail.identity.cell_id,
                    lineage_id: detail.identity.lineage_id,
                    genome: detail.identity.genome.clone(),
                });
                true
            }
            LeaderboardDetailAction::FollowCell => {
                if !detail.life.sample_censored {
                    return false;
                }
                self.pending_actions.push(LeaderboardAction::FollowCell {
                    snapshot,
                    cell_id: detail.identity.cell_id,
                    lineage_id: detail.identity.lineage_id,
                });
                true
            }
            LeaderboardDetailAction::ToggleCompare => {
                let key = CompareKey {
                    group: detail.group,
                    key: detail.key.clone(),
                };
                self.toggle_compare_key(key);
                true
            }
            LeaderboardDetailAction::Close => unreachable!("handled above"),
        }
    }

    /// Compare slots in selection order (max 3).
    pub fn compare_keys(&self) -> &[CompareKey] {
        &self.compare_keys
    }

    /// True when the compare limit notice should be shown.
    pub const fn compare_limit_reached(&self) -> bool {
        self.compare_limit_reached
    }

    /// True when `key` is in the compare set.
    pub fn is_compared(&self, key: &CompareKey) -> bool {
        self.compare_keys.contains(key)
    }

    /// Toggle compare membership; enforces the 3-candidate limit.
    pub fn toggle_compare_key(&mut self, key: CompareKey) -> CompareToggle {
        if let Some(position) = self.compare_keys.iter().position(|entry| entry == &key) {
            self.compare_keys.remove(position);
            self.compare_limit_reached = false;
            return CompareToggle::Removed;
        }
        if self.compare_keys.len() >= LEADERBOARD_COMPARE_LIMIT {
            self.compare_limit_reached = true;
            return CompareToggle::LimitReached;
        }
        self.compare_keys.push(key);
        self.compare_limit_reached = false;
        CompareToggle::Added
    }

    /// Toggle compare for the currently selected row.
    pub fn toggle_compare_selected(&mut self) -> Option<CompareToggle> {
        let row = self.selected_row()?;
        let key = CompareKey {
            group: self.filters.group,
            key: row.key(),
        };
        Some(self.toggle_compare_key(key))
    }

    /// Build the honest side-by-side comparison model.
    pub fn compare_model(&self) -> CompareModel {
        let rows: Vec<(RankingGroup, &LeaderboardRow)> = self
            .rows
            .iter()
            .map(|row| (self.filters.group, row))
            .collect();
        build_compare_model(self.language, &self.compare_keys, &rows, self.base_hz)
    }

    /// Clear all compare selections.
    pub fn clear_compare(&mut self) {
        self.compare_keys.clear();
        self.compare_limit_reached = false;
    }

    // ------------------------------------------------------------------
    // Focus and keyboard handling
    // ------------------------------------------------------------------

    /// Current keyboard focus area.
    pub const fn focus_area(&self) -> LeaderboardFocusArea {
        self.focus_area
    }

    /// Set keyboard focus area.
    pub fn set_focus_area(&mut self, area: LeaderboardFocusArea) {
        self.focus_area = area;
        if area != LeaderboardFocusArea::Filters {
            self.filter_edit = None;
        }
        if area == LeaderboardFocusArea::Detail {
            self.detail_action_index = 0;
        }
    }

    /// Focused filter control.
    pub const fn focused_filter(&self) -> FilterControl {
        self.focused_filter
    }

    /// Set the focused filter control (click/accessibility integration).
    pub fn set_focused_filter(&mut self, control: FilterControl) {
        self.focused_filter = control;
    }

    /// Activate the focused filter control (Enter/click integration).
    pub fn activate_filter_control(&mut self) -> bool {
        self.activate_focused_filter()
    }

    /// Active filter edit buffer, if editing.
    pub const fn filter_edit(&self) -> Option<&FilterEdit> {
        self.filter_edit.as_ref()
    }

    /// Focused column header index.
    pub const fn focused_column(&self) -> usize {
        self.focused_column
    }

    fn focus_areas(&self) -> Vec<LeaderboardFocusArea> {
        let mut areas = vec![
            LeaderboardFocusArea::Tabs,
            LeaderboardFocusArea::Search,
            LeaderboardFocusArea::Filters,
            LeaderboardFocusArea::Headers,
            LeaderboardFocusArea::Table,
        ];
        if self.detail_open {
            areas.push(LeaderboardFocusArea::Detail);
        }
        areas
    }

    fn focus_next(&mut self, backwards: bool) {
        let areas = self.focus_areas();
        let current = areas
            .iter()
            .position(|area| *area == self.focus_area)
            .unwrap_or(0);
        let next = if backwards {
            if current == 0 {
                areas.len() - 1
            } else {
                current - 1
            }
        } else {
            (current + 1) % areas.len()
        };
        self.set_focus_area(areas[next]);
    }

    fn move_selection(&mut self, target: Option<usize>) -> bool {
        let Some(index) = target else {
            return false;
        };
        if index >= self.visible_indices.len() {
            return false;
        }
        let changed = self.selected_visible != Some(index);
        self.selected_visible = Some(index);
        self.selected_key = self.visible_row(index).map(|row| row.key());
        if self.selected_key.is_none() {
            self.detail_open = false;
        }
        changed
    }

    fn selection_step(&mut self, delta: isize) -> bool {
        if self.visible_indices.is_empty() {
            return false;
        }
        let len = self.visible_indices.len();
        let target = match self.selected_visible {
            Some(current) => {
                if delta < 0 {
                    current.saturating_sub(delta.unsigned_abs())
                } else {
                    current.saturating_add(delta as usize).min(len - 1)
                }
            }
            None => {
                if delta < 0 {
                    len - 1
                } else {
                    0
                }
            }
        };
        self.move_selection(Some(target))
    }

    fn filter_edit_initial_text(&self, control: FilterControl) -> String {
        match control {
            FilterControl::FromTick => self.filters.from_tick.to_string(),
            FilterControl::ToTick => self
                .filters
                .to_tick
                .map(|tick| tick.to_string())
                .unwrap_or_default(),
            FilterControl::MinAge => self.filters.min_age.to_string(),
            FilterControl::MinObservations => self.filters.min_observations.to_string(),
            FilterControl::Genome => self
                .filters
                .genome
                .as_ref()
                .map(|genome| format!("{}:{}", genome.isa_version, genome.digest.to_hex()))
                .unwrap_or_default(),
            FilterControl::Lineage => self
                .filters
                .lineage
                .map(|lineage| lineage.to_string())
                .unwrap_or_default(),
            FilterControl::Life | FilterControl::Reset => String::new(),
        }
    }

    fn activate_focused_filter(&mut self) -> bool {
        match self.focused_filter {
            FilterControl::Life => {
                let next = match self.filters.life {
                    LifeFilter::All => LifeFilter::Alive,
                    LifeFilter::Alive => LifeFilter::Dead,
                    LifeFilter::Dead => LifeFilter::All,
                };
                self.set_life_filter(next);
                true
            }
            FilterControl::Reset => {
                self.reset_filters();
                true
            }
            control if control.editable() => {
                let buffer = self.filter_edit_initial_text(control);
                self.filter_edit = Some(FilterEdit { control, buffer });
                true
            }
            _ => false,
        }
    }

    fn commit_filter_edit(&mut self) -> bool {
        let Some(edit) = self.filter_edit.clone() else {
            return false;
        };
        let buffer = edit.buffer.trim().to_string();
        let applied = match edit.control {
            FilterControl::FromTick => match buffer.parse::<u64>() {
                Ok(from) => {
                    self.set_time_window(from, self.filters.to_tick);
                    true
                }
                Err(_) if buffer.is_empty() => {
                    self.set_time_window(0, self.filters.to_tick);
                    true
                }
                Err(_) => false,
            },
            FilterControl::ToTick => {
                if buffer.is_empty() {
                    self.set_time_window(self.filters.from_tick, None);
                    true
                } else {
                    match buffer.parse::<u64>() {
                        Ok(to) => {
                            self.set_time_window(self.filters.from_tick, Some(to));
                            true
                        }
                        Err(_) => false,
                    }
                }
            }
            FilterControl::MinAge => match buffer.parse::<u64>() {
                Ok(min_age) => {
                    self.set_min_age(min_age);
                    true
                }
                Err(_) => false,
            },
            FilterControl::MinObservations => match buffer.parse::<u32>() {
                Ok(min_observations) => {
                    self.set_min_observations(min_observations);
                    true
                }
                Err(_) => false,
            },
            FilterControl::Lineage => {
                if buffer.is_empty() {
                    self.set_lineage_filter(None);
                    true
                } else {
                    match buffer.parse::<u64>() {
                        Ok(lineage) => {
                            self.set_lineage_filter(Some(lineage));
                            true
                        }
                        Err(_) => false,
                    }
                }
            }
            FilterControl::Genome => {
                if buffer.is_empty() {
                    self.set_genome_filter(None);
                    true
                } else {
                    let (isa, hex) = match buffer.split_once(':') {
                        Some((isa, hex)) => match isa.parse::<u32>() {
                            Ok(isa) => (isa, hex),
                            Err(_) => return false,
                        },
                        None => (1, buffer.as_str()),
                    };
                    match Digest::from_hex(hex) {
                        Ok(digest) => {
                            self.set_genome_filter(Some(GenomeRefV1::new(isa, digest)));
                            true
                        }
                        Err(_) => false,
                    }
                }
            }
            FilterControl::Life | FilterControl::Reset => false,
        };
        if applied {
            self.filter_edit = None;
        }
        applied
    }

    /// Handle one keyboard key; pushes requests/actions into model queues.
    ///
    /// Returns `true` when the key was handled and should stop propagation.
    pub fn handle_key(&mut self, key: LeaderboardKey) -> bool {
        // Inline filter editing captures text keys first.
        if let Some(edit) = self.filter_edit.clone() {
            match key {
                LeaderboardKey::Escape => {
                    self.filter_edit = None;
                    return true;
                }
                LeaderboardKey::Enter => {
                    let _ = self.commit_filter_edit();
                    return true;
                }
                LeaderboardKey::Backspace => {
                    if let Some(edit) = &mut self.filter_edit {
                        edit.buffer.pop();
                    }
                    return true;
                }
                LeaderboardKey::Char(ch) => {
                    if edit.control.allows_char(ch)
                        && let Some(edit) = &mut self.filter_edit
                    {
                        edit.buffer.push(ch);
                    }
                    return true;
                }
                LeaderboardKey::Tab | LeaderboardKey::BackTab => {
                    let committed = self.commit_filter_edit();
                    if !committed {
                        self.filter_edit = None;
                    }
                    self.focus_next(key == LeaderboardKey::BackTab);
                    return true;
                }
                _ => return true,
            }
        }

        match key {
            LeaderboardKey::Tab => {
                self.focus_next(false);
                return true;
            }
            LeaderboardKey::BackTab => {
                self.focus_next(true);
                return true;
            }
            LeaderboardKey::Escape => {
                if self.focus_area == LeaderboardFocusArea::Search
                    && !self.filters.search.is_empty()
                {
                    self.set_search("");
                    return true;
                }
                if self.detail_open {
                    self.close_detail();
                    self.focus_area = LeaderboardFocusArea::Table;
                    return true;
                }
                self.pending_actions.push(LeaderboardAction::Close);
                return true;
            }
            _ => {}
        }

        match self.focus_area {
            LeaderboardFocusArea::Tabs => match key {
                LeaderboardKey::Left | LeaderboardKey::Up => {
                    let next = match self.filters.group {
                        RankingGroup::Cells => RankingGroup::Lineages,
                        RankingGroup::Genomes => RankingGroup::Cells,
                        RankingGroup::Lineages => RankingGroup::Genomes,
                    };
                    self.set_group(next);
                    true
                }
                LeaderboardKey::Right | LeaderboardKey::Down => {
                    let next = match self.filters.group {
                        RankingGroup::Cells => RankingGroup::Genomes,
                        RankingGroup::Genomes => RankingGroup::Lineages,
                        RankingGroup::Lineages => RankingGroup::Cells,
                    };
                    self.set_group(next);
                    true
                }
                LeaderboardKey::Home => {
                    self.set_group(RankingGroup::Cells);
                    true
                }
                LeaderboardKey::End => {
                    self.set_group(RankingGroup::Lineages);
                    true
                }
                _ => false,
            },
            LeaderboardFocusArea::Search => match key {
                LeaderboardKey::Char(ch) if !ch.is_control() => {
                    let mut search = self.filters.search.clone();
                    if search.chars().count() < 128 {
                        search.push(ch);
                        self.set_search(search);
                    }
                    true
                }
                LeaderboardKey::Backspace => {
                    let mut search = self.filters.search.clone();
                    search.pop();
                    self.set_search(search);
                    true
                }
                LeaderboardKey::Delete => {
                    self.set_search("");
                    true
                }
                LeaderboardKey::Enter => {
                    self.focus_area = LeaderboardFocusArea::Table;
                    true
                }
                _ => false,
            },
            LeaderboardFocusArea::Filters => match key {
                LeaderboardKey::Left => {
                    let index = FilterControl::ALL
                        .iter()
                        .position(|control| *control == self.focused_filter)
                        .unwrap_or(0);
                    self.focused_filter = FilterControl::ALL[index.saturating_sub(1)];
                    true
                }
                LeaderboardKey::Right => {
                    let index = FilterControl::ALL
                        .iter()
                        .position(|control| *control == self.focused_filter)
                        .unwrap_or(0);
                    self.focused_filter =
                        FilterControl::ALL[(index + 1).min(FilterControl::ALL.len() - 1)];
                    true
                }
                LeaderboardKey::Home => {
                    self.focused_filter = FilterControl::ALL[0];
                    true
                }
                LeaderboardKey::End => {
                    self.focused_filter = FilterControl::ALL[FilterControl::ALL.len() - 1];
                    true
                }
                LeaderboardKey::Enter => self.activate_focused_filter(),
                LeaderboardKey::Char(ch)
                    if self.focused_filter.editable() && self.focused_filter.allows_char(ch) =>
                {
                    self.filter_edit = Some(FilterEdit {
                        control: self.focused_filter,
                        buffer: ch.to_string(),
                    });
                    true
                }
                _ => false,
            },
            LeaderboardFocusArea::Headers => match key {
                LeaderboardKey::Left => {
                    self.focused_column = self.focused_column.saturating_sub(1);
                    true
                }
                LeaderboardKey::Right => {
                    self.focused_column =
                        (self.focused_column + 1).min(LeaderboardColumn::ALL.len() - 1);
                    true
                }
                LeaderboardKey::Home => {
                    self.focused_column = 0;
                    true
                }
                LeaderboardKey::End => {
                    self.focused_column = LeaderboardColumn::ALL.len() - 1;
                    true
                }
                LeaderboardKey::Enter | LeaderboardKey::Char(' ') => {
                    let column = LeaderboardColumn::ALL
                        [self.focused_column.min(LeaderboardColumn::ALL.len() - 1)];
                    self.sort_by_column(column);
                    true
                }
                _ => false,
            },
            LeaderboardFocusArea::Table => match key {
                LeaderboardKey::Up => {
                    self.selection_step(-1);
                    true
                }
                LeaderboardKey::Down => {
                    self.selection_step(1);
                    true
                }
                LeaderboardKey::Home => {
                    self.move_selection((!self.visible_indices.is_empty()).then_some(0));
                    true
                }
                LeaderboardKey::End => {
                    self.move_selection(
                        (!self.visible_indices.is_empty())
                            .then_some(self.visible_indices.len() - 1),
                    );
                    true
                }
                LeaderboardKey::PageUp => {
                    self.selection_step(-10);
                    true
                }
                LeaderboardKey::PageDown => {
                    self.selection_step(10);
                    true
                }
                LeaderboardKey::Enter => {
                    if self.selected_visible.is_none() && !self.visible_indices.is_empty() {
                        let _ = self.select_visible(0);
                    }
                    if self.detail_open_for_selected_or_open() {
                        self.focus_area = LeaderboardFocusArea::Detail;
                        self.detail_action_index = 0;
                        true
                    } else {
                        false
                    }
                }
                LeaderboardKey::Char(' ') => {
                    if self.selected_visible.is_none() && !self.visible_indices.is_empty() {
                        let _ = self.select_visible(0);
                    }
                    self.toggle_compare_selected().is_some()
                }
                _ => false,
            },
            LeaderboardFocusArea::Detail => {
                if !self.detail_open {
                    self.focus_area = LeaderboardFocusArea::Table;
                    return false;
                }
                match key {
                    LeaderboardKey::Up => {
                        self.detail_action_index = self.detail_action_index.saturating_sub(1);
                        true
                    }
                    LeaderboardKey::Down => {
                        self.detail_action_index = (self.detail_action_index + 1)
                            .min(LeaderboardDetailAction::ALL.len() - 1);
                        true
                    }
                    LeaderboardKey::Home => {
                        self.detail_action_index = 0;
                        true
                    }
                    LeaderboardKey::End => {
                        self.detail_action_index = LeaderboardDetailAction::ALL.len() - 1;
                        true
                    }
                    LeaderboardKey::Enter => {
                        let action = self.focused_detail_action();
                        self.trigger_detail_action(action);
                        if action == LeaderboardDetailAction::Close {
                            self.focus_area = LeaderboardFocusArea::Table;
                        }
                        true
                    }
                    _ => false,
                }
            }
        }
    }

    fn detail_open_for_selected_or_open(&mut self) -> bool {
        if self.selected_row().is_none() {
            return false;
        }
        self.detail_open = true;
        self.detail_action_index = 0;
        true
    }
}

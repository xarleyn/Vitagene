//! GPUI Leaderboard / Hall of Fame overlay panel (VIT-142).
//!
//! The panel is a pure projection over [`LeaderboardModel`] and the shared
//! [`PhenotypePreviewModel`] from `vitagene-ui-phenotype`. It never depends on
//! `apps/desktop`; host navigation is requested through typed
//! [`LeaderboardAction`] events and read-only queries through
//! [`LeaderboardRequest`] values.

use std::ops::Range;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt, AnyElement, App, Context, Div, EventEmitter, FocusHandle, Focusable,
    FontWeight, Hsla, IntoElement, KeyDownEvent, Render, SharedString, Toggled, Window, div, img,
    px, uniform_list,
};
use vitagene_protocol::sim::SnapshotRefV1;
use vitagene_protocol::sim_v2_queries::{
    LeaderboardPageV1, LifeFilter, RankingGroup, RankingMetric, SimV2QueryResultV1,
};
use vitagene_render::{PhenotypeVisual, PreviewTheme};
use vitagene_ui_kit::theme::{ActiveTheme, Theme as UiTheme};
use vitagene_ui_kit::{FilterDropdown, Popover, TruncatedText, attach_tooltip};
use vitagene_ui_phenotype::PhenotypePreviewModel;

use crate::command::LeaderboardAction;
use crate::localization::{
    ENERGY_INCREMENT, LeaderboardLanguage, LeaderboardTextKey, MATTER_INCREMENT, counter_labels,
    describe_preview_localized, life_label, metric_label, metric_unit_label, ranking_metric_label,
    tab_label, text,
};
use crate::model::{
    CompareToggle, FilterControl, LEADERBOARD_PODIUM_ROWS, LeaderboardColumn,
    LeaderboardDetailAction, LeaderboardFocusArea, LeaderboardKey, LeaderboardModel,
    LeaderboardRequest, LeaderboardResponseOutcome, LeaderboardRow, LeaderboardSnapshotMode,
    LeaderboardStatus,
};
use crate::presentation::{
    CandidateLifeState, CompareCaveat, CompareKey, CompareModel, MAIN_COLUMNS,
    VISIBLE_METRIC_COLUMNS, candidate_aria_label, candidate_label, column_value_text,
    ranking_metric_value_text,
};

/// Fixed row height of the virtualized table (logical px).
pub const LEADERBOARD_ROW_HEIGHT_PX: f32 = 30.0;
/// Row preview thumbnail size (protocol token minimum hit area).
pub const LEADERBOARD_ROW_PREVIEW_PX: u16 = 24;
/// Compact top-3 strip preview size (same compact thumbnail as table rows).
pub const LEADERBOARD_PODIUM_PREVIEW_PX: u16 = 24;
/// Total height of the compact top-3 strip including padding (VIT-170).
pub const LEADERBOARD_PODIUM_STRIP_HEIGHT_PX: f32 = 56.0;
/// Detail drawer large portrait size.
pub const LEADERBOARD_DETAIL_PREVIEW_PX: u16 = 64;
/// Reference height for the virtualized table. The live list fills its pane.
pub const LEADERBOARD_TABLE_HEIGHT_PX: f32 = 300.0;
/// Compact single-row header height (logical px, VIT-168).
pub const LEADERBOARD_HEADER_HEIGHT_PX: f32 = 40.0;
const TABLE_HEADER_HEIGHT_PX: f32 = 26.0;
/// Primary readable UI text size (design token `FONT_UI_SM_PX` = 12 px).
const TEXT_BODY_PX: f32 = vitagene_ui_kit::theme::FONT_UI_SM_PX;
/// Smallest allowed meta/caption text size (design token `FONT_MONO_SM_PX` = 11 px).
const TEXT_META_PX: f32 = vitagene_ui_kit::theme::FONT_MONO_SM_PX;
/// Panel/table heading text size (design token `FONT_UI_BASE_PX` = 13 px).
const TEXT_TITLE_PX: f32 = vitagene_ui_kit::theme::FONT_UI_BASE_PX;
const ROW_HOVER_OPACITY: f32 = 0.45;
const LIFESPAN_COLUMN_WIDTH_PX: f32 = 176.0;
const EFFICIENCY_COLUMN_WIDTH_PX: f32 = 112.0;
const OFFSPRING_COLUMN_WIDTH_PX: f32 = 84.0;
const ACTIONS_COLUMN_WIDTH_PX: f32 = 76.0;
const COMPARE_COLUMN_WIDTH_PX: f32 = 60.0;
const HEADER_SUBTITLE_MIN_VIEWPORT_WIDTH_PX: f32 = 1360.0;
// Widths below are the 100%-scale design grid. Keep all seven columns
// visible down to 1024x576 at 150%, including the comparison checkbox.
const TABLE_MIN_WIDTH_PX: f32 = 638.0;
const TABLE_FULL_WIDTH_PX: f32 = 860.0;
const BASE_REM_PX: f32 = 16.0;
const SIDE_PANE_WIDTH_PX: f32 = 574.0;
const OVERLAY_FRAME_PX: f32 = 6.0;
const OVERLAY_MARGIN_PX: f32 = 16.0;
const METRIC_WIDTHS: [f32; 5] = [159.0, 58.0, 91.0, 91.0, 111.0];
const COUNTER_WIDTHS: [f32; 3] = [238.0, 158.0, 114.0];
const STATUS_SPINNER_FRAMES: [&str; 4] = ["◐", "◓", "◑", "◒"];
const STATUS_SPINNER_FRAME_MS: u64 = 180;

fn ui(base_px: f32) -> gpui::Rems {
    gpui::rems(base_px / BASE_REM_PX)
}

#[derive(Clone, Copy)]
struct TableLayout {
    compact: bool,
}

impl TableLayout {
    fn candidate_width(self) -> gpui::Rems {
        ui(if self.compact { 140.0 } else { 200.0 })
    }

    fn status_width(self) -> gpui::Rems {
        ui(if self.compact { 68.0 } else { 80.0 })
    }

    fn metric_width(self, column: LeaderboardColumn) -> gpui::Rems {
        ui(match column {
            LeaderboardColumn::Lifespan if self.compact => 90.0,
            LeaderboardColumn::Efficiency if self.compact => 102.0,
            LeaderboardColumn::Offspring if self.compact => 78.0,
            LeaderboardColumn::Actions if self.compact => 72.0,
            LeaderboardColumn::Lifespan => LIFESPAN_COLUMN_WIDTH_PX,
            LeaderboardColumn::Efficiency => EFFICIENCY_COLUMN_WIDTH_PX,
            LeaderboardColumn::Offspring => OFFSPRING_COLUMN_WIDTH_PX,
            _ => ACTIONS_COLUMN_WIDTH_PX,
        })
    }
}

/// The host's modal shield sizes itself to its content, so relative lengths
/// inside it would let the detail drawer grow the dialog beyond the window.
pub fn leaderboard_overlay_size(window: &Window) -> gpui::Size<gpui::Pixels> {
    let viewport = window.viewport_size();
    let scale = (window.rem_size().as_f32() / BASE_REM_PX).max(1.0);
    let bounded = |axis: gpui::Pixels, max| {
        px((axis.as_f32() - OVERLAY_MARGIN_PX * 2.0).clamp(1.0, max * scale))
    };
    gpui::size(
        bounded(viewport.width, 1480.0),
        bounded(viewport.height, 920.0),
    )
}

/// Visual theme of the leaderboard panel using design tokens v0 (docs/06 §6.6).
#[derive(Debug, Clone, PartialEq)]
pub struct LeaderboardTheme {
    /// Window/overlay background.
    pub background: Hsla,
    /// Panel background.
    pub panel: Hsla,
    /// Alternate panel/row background.
    pub panel_alt: Hsla,
    /// Deep viewport/preview background.
    pub viewport_background: Hsla,
    /// Border/divider token.
    pub line: Hsla,
    /// Primary text token.
    pub text: Hsla,
    /// Secondary text token.
    pub muted: Hsla,
    /// Primary accent/focus ring token.
    pub cyan: Hsla,
    /// Positive/status token.
    pub teal: Hsla,
    /// Warning/caveat token.
    pub amber: Hsla,
    /// Mutation/replay/compare token.
    pub magenta: Hsla,
    /// Selected row background.
    pub selection: Hsla,
    /// Focus ring/stroke color (2 px cyan token).
    pub focus_ring: Hsla,
    /// Preview raster theme.
    pub preview_theme: PreviewTheme,
}

impl Default for LeaderboardTheme {
    fn default() -> Self {
        let colors = UiTheme::dark().colors;
        Self {
            background: colors.bg,
            panel: colors.panel,
            panel_alt: colors.panel_alt,
            viewport_background: colors.viewport_bg,
            line: colors.line,
            text: colors.text,
            muted: colors.muted,
            cyan: colors.cyan,
            teal: colors.teal,
            amber: colors.amber,
            magenta: colors.magenta,
            selection: colors.selection,
            focus_ring: colors.cyan,
            preview_theme: PreviewTheme::Dark,
        }
    }
}

fn focus_ring_color(theme: &LeaderboardTheme) -> Hsla {
    theme.focus_ring
}

/// Event emitted when panel interactions queued outgoing read-only requests.
///
/// Hosts subscribe to this event and drain [`LeaderboardPanel::take_requests`]
/// on the next turn, then forward the typed payloads through their query
/// transport (for example `SimBridge::v2_query`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeaderboardRequestsQueued;

/// GPUI Leaderboard / Hall of Fame panel entity.
pub struct LeaderboardPanel {
    model: LeaderboardModel,
    theme: LeaderboardTheme,
    previews: PhenotypePreviewModel,
    focus_handle: FocusHandle,
    emitted_actions: Vec<LeaderboardAction>,
    last_built_range: Option<Range<usize>>,
    filters_open: bool,
    metrics_open: bool,
}

impl EventEmitter<LeaderboardAction> for LeaderboardPanel {}
impl EventEmitter<LeaderboardRequestsQueued> for LeaderboardPanel {}

impl LeaderboardPanel {
    /// Create a panel over a headless model.
    pub fn new(model: LeaderboardModel, cx: &App) -> Self {
        Self {
            model,
            theme: LeaderboardTheme::default(),
            previews: PhenotypePreviewModel::default(),
            focus_handle: cx.focus_handle(),
            emitted_actions: Vec::new(),
            last_built_range: None,
            filters_open: false,
            metrics_open: false,
        }
    }

    /// Create a panel with a custom theme.
    pub fn with_theme(model: LeaderboardModel, theme: LeaderboardTheme, cx: &App) -> Self {
        let mut panel = Self::new(model, cx);
        panel.theme = theme;
        panel
    }

    /// Read-only model access.
    pub const fn model(&self) -> &LeaderboardModel {
        &self.model
    }

    /// Mutable model access for host integration; call [`Self::flush_events`]
    /// afterwards to forward any emitted host actions.
    pub fn model_mut(&mut self) -> &mut LeaderboardModel {
        &mut self.model
    }

    /// Current theme.
    pub const fn theme(&self) -> &LeaderboardTheme {
        &self.theme
    }

    /// Replace theme; resets cached GPUI preview images if preview theme changed.
    pub fn set_theme(&mut self, theme: LeaderboardTheme) {
        if theme.preview_theme != self.theme.preview_theme {
            self.previews.clear();
        }
        self.theme = theme;
    }

    /// Shared phenotype preview model (atlas + GPUI image cache).
    pub const fn previews(&self) -> &PhenotypePreviewModel {
        &self.previews
    }

    /// Mutable phenotype preview cache access.
    pub fn previews_mut(&mut self) -> &mut PhenotypePreviewModel {
        &mut self.previews
    }

    /// Focus handle for host focus bookkeeping.
    pub fn focus_handle_ref(&self) -> FocusHandle {
        self.focus_handle.clone()
    }

    /// Move keyboard focus to the leaderboard panel.
    pub fn focus_self(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
    }

    /// Last visible row range built by the virtualized table processor.
    pub fn last_built_range(&self) -> Option<Range<usize>> {
        self.last_built_range.clone()
    }

    /// Whether the secondary filters popover is open.
    pub const fn filters_popover_open(&self) -> bool {
        self.filters_open
    }

    /// Open or close the secondary filters popover.
    pub fn set_filters_popover_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.filters_open == open {
            return;
        }
        self.filters_open = open;
        if open {
            self.model.set_focus_area(LeaderboardFocusArea::Filters);
        } else if self.model.filter_edit().is_some() {
            let _ = self.model.handle_key(LeaderboardKey::Escape);
        }
        cx.notify();
    }

    /// Whether the `Metrics` sorting menu is open.
    pub const fn metrics_menu_open(&self) -> bool {
        self.metrics_open
    }

    /// Open or close the `Metrics` sorting menu.
    pub fn set_metrics_menu_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.metrics_open == open {
            return;
        }
        self.metrics_open = open;
        cx.notify();
    }

    /// Drain typed host actions queued by panel interactions.
    pub fn take_actions(&mut self) -> Vec<LeaderboardAction> {
        let mut actions = std::mem::take(&mut self.emitted_actions);
        actions.extend(self.model.take_actions());
        actions
    }

    /// Drain outgoing read-only requests queued by model changes.
    pub fn take_requests(&mut self) -> Vec<LeaderboardRequest> {
        self.model.drain_requests()
    }

    /// Forward any actions queued on the model to the GPUI event stream and
    /// notify the host when outgoing query requests are waiting to be drained.
    pub fn flush_events(&mut self, cx: &mut Context<Self>) {
        let actions = self.model.take_actions();
        if !actions.is_empty() {
            for action in actions {
                self.emitted_actions.push(action.clone());
                cx.emit(action);
            }
            cx.notify();
        }
        if self.model.queued_request_count() > 0 {
            cx.emit(LeaderboardRequestsQueued);
        }
    }

    fn after_change(&mut self, cx: &mut Context<Self>) {
        self.flush_events(cx);
        cx.notify();
    }

    fn emit_action(&mut self, action: LeaderboardAction, cx: &mut Context<Self>) {
        self.emitted_actions.push(action.clone());
        cx.emit(action);
        cx.notify();
    }

    /// Change UI language.
    pub fn set_language(&mut self, language: LeaderboardLanguage, cx: &mut Context<Self>) {
        self.model.set_language(language);
        cx.notify();
    }

    /// Select a ranking group tab.
    pub fn set_group(&mut self, group: RankingGroup, cx: &mut Context<Self>) {
        self.model.set_group(group);
        self.after_change(cx);
    }

    /// Replace filters.
    pub fn set_filters(
        &mut self,
        filters: crate::model::LeaderboardFilters,
        cx: &mut Context<Self>,
    ) {
        self.model.set_filters(filters);
        self.after_change(cx);
    }

    /// Set local search text.
    pub fn set_search(&mut self, search: impl Into<String>, cx: &mut Context<Self>) {
        self.model.set_search(search);
        self.after_change(cx);
    }

    /// Click/activate a sortable column.
    pub fn sort_by_column(&mut self, column: LeaderboardColumn, cx: &mut Context<Self>) {
        self.model.sort_by_column(column);
        self.after_change(cx);
    }

    /// Feed a newest committed live snapshot.
    pub fn update_live_snapshot(
        &mut self,
        snapshot: SnapshotRefV1,
        now_ms: u64,
        cx: &mut Context<Self>,
    ) {
        self.model.update_live_snapshot(snapshot, now_ms);
        self.after_change(cx);
    }

    /// Clear stale world references without replacing the focused entity.
    pub fn reset_world_context(&mut self, cx: &mut Context<Self>) {
        self.model.reset_world_context();
        self.emitted_actions.clear();
        self.filters_open = false;
        self.metrics_open = false;
        self.last_built_range = None;
        cx.notify();
    }

    /// Poll throttled refresh scheduling.
    pub fn poll_refresh(&mut self, now_ms: u64, cx: &mut Context<Self>) -> bool {
        let emitted = self.model.poll(now_ms);
        self.after_change(cx);
        emitted
    }

    /// Toggle live/frozen snapshot mode.
    pub fn toggle_snapshot_mode(&mut self, cx: &mut Context<Self>) {
        self.model.toggle_snapshot_mode();
        self.after_change(cx);
    }

    /// Re-query the current snapshot from the first page.
    pub fn refresh(&mut self, cx: &mut Context<Self>) -> bool {
        let emitted = self.model.refresh();
        self.after_change(cx);
        emitted
    }

    /// Request the next cursor page.
    pub fn load_next_page(&mut self, cx: &mut Context<Self>) -> bool {
        let emitted = self.model.load_next_page();
        self.after_change(cx);
        emitted
    }

    /// Accept a page reply for a request id.
    pub fn accept_page(
        &mut self,
        request_id: u64,
        page: LeaderboardPageV1,
        cx: &mut Context<Self>,
    ) -> LeaderboardResponseOutcome {
        let outcome = self.model.accept_page(request_id, page);
        self.after_change(cx);
        outcome
    }

    /// Accept a typed query result reply for a request id.
    pub fn accept_result(
        &mut self,
        request_id: u64,
        result: &SimV2QueryResultV1,
        cx: &mut Context<Self>,
    ) -> LeaderboardResponseOutcome {
        let outcome = self.model.accept_result(request_id, result);
        self.after_change(cx);
        outcome
    }

    /// Accept a host error reply for a request id.
    pub fn accept_error(
        &mut self,
        request_id: u64,
        message: impl Into<String>,
        cx: &mut Context<Self>,
    ) -> LeaderboardResponseOutcome {
        let outcome = self.model.accept_error(request_id, message);
        self.after_change(cx);
        outcome
    }

    /// Accept a retryable stale/busy host rejection for a request id
    /// (clears the request without entering `Error`; live mode re-schedules).
    pub fn accept_transient_stale(
        &mut self,
        request_id: u64,
        cx: &mut Context<Self>,
    ) -> LeaderboardResponseOutcome {
        let outcome = self.model.accept_transient_stale(request_id);
        self.after_change(cx);
        outcome
    }

    /// Accept a host unavailable reply for a request id.
    pub fn accept_unavailable(
        &mut self,
        request_id: u64,
        reason: impl Into<String>,
        cx: &mut Context<Self>,
    ) -> LeaderboardResponseOutcome {
        let outcome = self.model.accept_unavailable(request_id, reason);
        self.after_change(cx);
        outcome
    }

    /// Select a visible row and open the detail drawer.
    pub fn open_detail_for_visible(&mut self, index: usize, cx: &mut Context<Self>) -> bool {
        let opened = self.model.open_detail_for_visible(index);
        self.after_change(cx);
        opened
    }

    /// Toggle compare membership for a visible row.
    pub fn toggle_compare_for_visible(
        &mut self,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Option<CompareToggle> {
        let result = if self.model.select_visible(index) {
            self.model.toggle_compare_selected()
        } else {
            None
        };
        self.after_change(cx);
        result
    }

    /// Toggle compare membership by key.
    pub fn toggle_compare_key(&mut self, key: CompareKey, cx: &mut Context<Self>) -> CompareToggle {
        let toggle = self.model.toggle_compare_key(key);
        self.after_change(cx);
        toggle
    }

    /// Activate a typed detail action.
    pub fn activate_detail_action(
        &mut self,
        action: LeaderboardDetailAction,
        cx: &mut Context<Self>,
    ) -> bool {
        let activated = self.model.trigger_detail_action(action);
        if action == LeaderboardDetailAction::Close {
            self.model.set_focus_area(LeaderboardFocusArea::Table);
        }
        self.after_change(cx);
        activated
    }

    /// Handle one translated keyboard key.
    pub fn handle_key(&mut self, key: LeaderboardKey, cx: &mut Context<Self>) -> bool {
        let handled = self.model.handle_key(key);
        if handled {
            self.after_change(cx);
        }
        handled
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = map_key_event(event) else {
            return;
        };
        if key == LeaderboardKey::Escape {
            if self.filters_open {
                self.set_filters_popover_open(false, cx);
                cx.stop_propagation();
                return;
            }
            if self.metrics_open {
                self.set_metrics_menu_open(false, cx);
                cx.stop_propagation();
                return;
            }
        }
        if self.model.handle_key(key) {
            let focus_area = self.model.focus_area();
            if focus_area == LeaderboardFocusArea::Filters
                && self.model.focused_filter() != FilterControl::Life
            {
                self.filters_open = true;
            } else if focus_area != LeaderboardFocusArea::Filters && self.filters_open {
                self.filters_open = false;
                window.focus(&self.focus_handle, cx);
            }
            self.after_change(cx);
            cx.stop_propagation();
        }
    }

    // ------------------------------------------------------------------
    // Rendering helpers
    // ------------------------------------------------------------------

    fn render_header(
        &self,
        language: LeaderboardLanguage,
        theme: &LeaderboardTheme,
        tabs_focused: bool,
        available_width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let status = self.model.status();
        let status_aria = status_text(&self.model, language);
        let status_compact = status_chip_text(&self.model, language);
        let snapshot_details = snapshot_text(&self.model, language);
        let status_tone = status_color(status, theme);
        let mode = self.model.snapshot_mode();
        let mode_label = match mode {
            LeaderboardSnapshotMode::Live => text(language, LeaderboardTextKey::SnapshotModeLive),
            LeaderboardSnapshotMode::Frozen => {
                text(language, LeaderboardTextKey::SnapshotModeFrozen)
            }
        };
        let mode_action = match mode {
            LeaderboardSnapshotMode::Live => text(language, LeaderboardTextKey::FreezeAction),
            LeaderboardSnapshotMode::Frozen => text(language, LeaderboardTextKey::LiveAction),
        };
        let mode_hint = match mode {
            LeaderboardSnapshotMode::Live => text(language, LeaderboardTextKey::LiveHint),
            LeaderboardSnapshotMode::Frozen => text(language, LeaderboardTextKey::FrozenHint),
        };

        let tabs = self.render_tabs(language, theme, tabs_focused, cx);

        let compact = available_width < 1100.0;
        let narrow = available_width < TABLE_FULL_WIDTH_PX;
        let mut title_block = div().flex().flex_row().items_center().gap_2().flex_none();
        title_block = title_block.child(
            div()
                .id("leaderboard-title")
                .debug_selector(|| "leaderboard-title".to_string())
                .text_size(ui(TEXT_TITLE_PX))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.cyan)
                .whitespace_nowrap()
                .child(text(language, LeaderboardTextKey::HeaderTitle)),
        );
        if available_width >= HEADER_SUBTITLE_MIN_VIEWPORT_WIDTH_PX {
            title_block = title_block.child(
                div()
                    .text_size(ui(TEXT_META_PX))
                    .text_color(theme.muted)
                    .max_w(px(280.0))
                    .truncate()
                    .child(text(language, LeaderboardTextKey::Subtitle)),
            );
        }

        let status_indicator: AnyElement = if status == LeaderboardStatus::Loading {
            let spinner_duration =
                Duration::from_millis(STATUS_SPINNER_FRAME_MS * STATUS_SPINNER_FRAMES.len() as u64);
            div()
                .id("leaderboard-status-spinner")
                .debug_selector(|| "leaderboard-status-spinner".to_string())
                .flex()
                .items_center()
                .justify_center()
                .w(ui(12.0))
                .h(ui(12.0))
                .text_size(ui(TEXT_BODY_PX))
                .text_color(status_tone)
                .with_animation(
                    "leaderboard-status-spinner-anim",
                    Animation::new(spinner_duration)
                        .repeat_synced()
                        .with_steps(STATUS_SPINNER_FRAMES.len()),
                    |this, delta| {
                        let index = ((delta * STATUS_SPINNER_FRAMES.len() as f32).floor() as usize)
                            % STATUS_SPINNER_FRAMES.len();
                        this.child(STATUS_SPINNER_FRAMES[index])
                    },
                )
                .into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .justify_center()
                .w(ui(12.0))
                .text_size(ui(TEXT_BODY_PX))
                .text_color(status_tone)
                .child(status_glyph(status))
                .into_any_element()
        };

        let tooltip_title = text(language, LeaderboardTextKey::SnapshotTooltipTitle).to_string();
        let tooltip_aria = text(language, LeaderboardTextKey::StatusTooltipAria).to_string();
        let tooltip_status = status_aria.clone();
        let tooltip_snapshot = snapshot_details.clone();
        let tooltip_theme = theme.clone();
        let status_node = div()
            .id("leaderboard-status")
            .debug_selector(|| "leaderboard-status".to_string())
            .accessibility_id("leaderboard-status")
            .role(gpui::Role::Status)
            .aria_label(SharedString::from(status_aria))
            .aria_description(SharedString::from(snapshot_details))
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .h(ui(24.0))
            .px_1()
            .rounded_sm()
            .text_size(ui(TEXT_BODY_PX))
            .text_color(theme.text)
            .tooltip(move |_window, cx| {
                cx.new(|_| LeaderboardStatusTooltip {
                    title: tooltip_title.clone(),
                    aria_prefix: tooltip_aria.clone(),
                    status: tooltip_status.clone(),
                    snapshot: tooltip_snapshot.clone(),
                    theme: tooltip_theme.clone(),
                })
                .into()
            })
            .child(status_indicator)
            .when(!narrow, |node| {
                node.child(div().whitespace_nowrap().child(status_compact))
            });

        let mode_button = div()
            .id("leaderboard-snapshot-mode")
            .debug_selector(|| "leaderboard-snapshot-mode".to_string())
            .accessibility_id("leaderboard-snapshot-mode")
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(format!(
                "{}: {mode_label} · {mode_action}",
                text(language, LeaderboardTextKey::Snapshot)
            )))
            .aria_description(mode_hint)
            .flex()
            .flex_none()
            .whitespace_nowrap()
            .items_center()
            .h(ui(24.0))
            .px_2()
            .rounded_sm()
            .bg(theme.panel)
            .cursor_pointer()
            .text_size(ui(TEXT_BODY_PX))
            .text_color(theme.cyan)
            .child(format!("{} {mode_label}", mode_glyph(mode)))
            .on_click(cx.listener(|this, _event, _window, cx| {
                this.toggle_snapshot_mode(cx);
            }));

        let refresh_button = div()
            .id("leaderboard-refresh")
            .debug_selector(|| "leaderboard-refresh".to_string())
            .accessibility_id("leaderboard-refresh")
            .role(gpui::Role::Button)
            .aria_label(text(language, LeaderboardTextKey::Refresh))
            .flex()
            .flex_none()
            .whitespace_nowrap()
            .items_center()
            .h(ui(24.0))
            .px_2()
            .rounded_sm()
            .bg(theme.panel)
            .cursor_pointer()
            .text_size(ui(TEXT_BODY_PX))
            .text_color(theme.teal)
            .child(if compact {
                "↻".to_owned()
            } else {
                format!("↻ {}", text(language, LeaderboardTextKey::Refresh))
            })
            .on_click(cx.listener(|this, _event, _window, cx| {
                this.refresh(cx);
            }));

        let close_button = div()
            .id("leaderboard-close")
            .debug_selector(|| "leaderboard-close".to_string())
            .accessibility_id("leaderboard-close")
            .role(gpui::Role::Button)
            .aria_label(text(language, LeaderboardTextKey::CloseHint))
            .flex()
            .flex_none()
            .whitespace_nowrap()
            .items_center()
            .h(ui(24.0))
            .px_2()
            .rounded_sm()
            .bg(theme.panel)
            .cursor_pointer()
            .text_size(ui(TEXT_BODY_PX))
            .text_color(theme.amber)
            .child(if compact {
                "✕".to_owned()
            } else {
                format!("✕ {}", text(language, LeaderboardTextKey::CloseButton))
            })
            .on_click(cx.listener(|this, _event, _window, cx| {
                this.emit_action(LeaderboardAction::Close, cx);
            }));

        div()
            .id("leaderboard-header")
            .debug_selector(|| "leaderboard-header".to_string())
            .w_full()
            .h(ui(LEADERBOARD_HEADER_HEIGHT_PX))
            .flex_none()
            .px_3()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .overflow_hidden()
            .border_b_1()
            .border_color(theme.line)
            .bg(theme.panel_alt)
            .child(
                div()
                    .id("leaderboard-header-scroll")
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .items_center()
                    .gap_2()
                    .overflow_x_scroll()
                    .child(title_block)
                    .child(tabs)
                    .child(div().flex_1().min_w(px(0.0)))
                    .child(status_node)
                    .child(attach_tooltip(
                        mode_button,
                        format!("{mode_action}. {mode_hint}"),
                    )),
            )
            .child(attach_tooltip(
                refresh_button,
                text(language, LeaderboardTextKey::Refresh),
            ))
            .child(attach_tooltip(
                close_button,
                text(language, LeaderboardTextKey::CloseHint),
            ))
            .into_any_element()
    }

    fn render_tabs(
        &self,
        language: LeaderboardLanguage,
        theme: &LeaderboardTheme,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut tabs = div()
            .id("leaderboard-tabs")
            .debug_selector(|| "leaderboard-tabs".to_string())
            .accessibility_id("leaderboard-tabs")
            .role(gpui::Role::TabList)
            .aria_label(text(language, LeaderboardTextKey::TabsAria))
            .flex()
            .flex_none()
            .flex_row()
            .items_center()
            .gap_1()
            .px_1()
            .py(px(2.0))
            .rounded_sm()
            .border_1()
            .border_color(if focused {
                focus_ring_color(theme)
            } else {
                theme.line.opacity(0.0)
            });

        for group in [
            RankingGroup::Cells,
            RankingGroup::Genomes,
            RankingGroup::Lineages,
        ] {
            let active = self.model.filters().group == group;
            let label = tab_label(language, group);
            let tab = div()
                .id(("leaderboard-tab", group as usize))
                .accessibility_id(format!("leaderboard-tab-{}", group.name()))
                .role(gpui::Role::Tab)
                .aria_label(SharedString::from(format!(
                    "{label} — {}",
                    text(language, LeaderboardTextKey::TabAriaSuffix)
                )))
                .aria_selected(active)
                .aria_description(text(language, LeaderboardTextKey::TabsAria))
                .flex()
                .items_center()
                .h(ui(24.0))
                .px_2()
                .rounded_sm()
                .border_1()
                .border_color(if active {
                    theme.cyan
                } else {
                    theme.line.opacity(0.0)
                })
                .bg(if active { theme.selection } else { theme.panel })
                .cursor_pointer()
                .text_size(ui(TEXT_BODY_PX))
                .text_color(if active { theme.cyan } else { theme.text })
                .child(format!("{} {label}", if active { "●" } else { "○" }))
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    this.set_group(group, cx);
                }));
            tabs = tabs.child(tab);
        }
        tabs.into_any_element()
    }

    fn render_search_control(
        &self,
        language: LeaderboardLanguage,
        theme: &LeaderboardTheme,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let search = self.model.filters().search.clone();
        let display = if search.is_empty() {
            text(language, LeaderboardTextKey::SearchPlaceholder).to_string()
        } else if focused {
            format!("{search}_")
        } else {
            search.clone()
        };
        let is_empty = search.is_empty();
        let value = if is_empty {
            text(language, LeaderboardTextKey::SearchPlaceholder).to_string()
        } else {
            search
        };
        div()
            .id("leaderboard-search")
            .debug_selector(|| "leaderboard-search".to_string())
            .accessibility_id("leaderboard-search")
            .role(gpui::Role::TextInput)
            .aria_label(text(language, LeaderboardTextKey::Search))
            .aria_value(SharedString::from(value))
            .aria_placeholder(text(language, LeaderboardTextKey::SearchPlaceholder))
            .aria_description(text(language, LeaderboardTextKey::SearchHint))
            .flex()
            .items_center()
            .flex_1()
            .min_w(ui(110.0))
            .max_w(ui(320.0))
            .h(ui(24.0))
            .px_2()
            .rounded_sm()
            .border_1()
            .border_color(if focused {
                focus_ring_color(theme)
            } else {
                theme.line.opacity(0.0)
            })
            .bg(theme.viewport_background)
            .text_color(if is_empty { theme.muted } else { theme.text })
            .cursor_pointer()
            .overflow_hidden()
            .whitespace_nowrap()
            .child(div().flex_1().min_w(px(0.0)).truncate().child(display))
            .on_click(cx.listener(|this, _event, _window, cx| {
                this.model.set_focus_area(LeaderboardFocusArea::Search);
                cx.notify();
            }))
            .into_any_element()
    }

    fn filter_control_text(&self, language: LeaderboardLanguage, control: FilterControl) -> String {
        let editing = self
            .model
            .filter_edit()
            .is_some_and(|edit| edit.control == control);
        if editing {
            let buffer = self
                .model
                .filter_edit()
                .map(|edit| edit.buffer.clone())
                .unwrap_or_default();
            return format!("{}: {buffer}_", control.label(language));
        }
        let value = match control {
            FilterControl::Life => life_label(language, self.model.filters().life).to_string(),
            FilterControl::FromTick => self.model.filters().from_tick.to_string(),
            FilterControl::ToTick => self
                .model
                .filters()
                .to_tick
                .map(|tick| tick.to_string())
                .unwrap_or_else(|| text(language, LeaderboardTextKey::ToTickUnbounded).to_string()),
            FilterControl::MinAge => self.model.filters().min_age.to_string(),
            FilterControl::MinObservations => self.model.filters().min_observations.to_string(),
            FilterControl::Genome => self
                .model
                .filters()
                .genome
                .as_ref()
                .map(crate::presentation::genome_short_id)
                .unwrap_or_else(|| text(language, LeaderboardTextKey::Any).to_string()),
            FilterControl::Lineage => self
                .model
                .filters()
                .lineage
                .map(|id| format!("#{id}"))
                .unwrap_or_else(|| text(language, LeaderboardTextKey::Any).to_string()),
            FilterControl::Reset => {
                return text(language, LeaderboardTextKey::ResetFilters).to_string();
            }
        };
        format!("{}: {value}", control.label(language))
    }

    fn filter_control_hint(
        &self,
        language: LeaderboardLanguage,
        control: FilterControl,
    ) -> &'static str {
        match control {
            FilterControl::Life => text(language, LeaderboardTextKey::FilterLifeHint),
            FilterControl::Reset => text(language, LeaderboardTextKey::FilterResetHint),
            FilterControl::Genome => text(language, LeaderboardTextKey::FilterGenomeHint),
            _ => text(language, LeaderboardTextKey::FilterNumericHint),
        }
    }

    fn render_filters(
        &self,
        language: LeaderboardLanguage,
        theme: &LeaderboardTheme,
        focused_area: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let focus_area = self.model.focus_area();
        let focused_filter = self.model.focused_filter();
        let editing = self.model.filter_edit().is_some();
        let search_focused = focus_area == LeaderboardFocusArea::Search;
        let search = self.render_search_control(language, theme, search_focused, cx);

        let mut life_group = div()
            .id("leaderboard-life-filters")
            .debug_selector(|| "leaderboard-life-filters".to_string())
            .accessibility_id("leaderboard-life-filters")
            .role(gpui::Role::Group)
            .aria_label(text(language, LeaderboardTextKey::LifeFilter))
            .flex()
            .flex_row()
            .flex_none()
            .items_center()
            .gap_1()
            .h(ui(24.0))
            .px_1()
            .rounded_sm()
            .border_1()
            .border_color(if focused_area && focused_filter == FilterControl::Life {
                focus_ring_color(theme)
            } else {
                theme.line.opacity(0.0)
            });
        for life in [LifeFilter::All, LifeFilter::Alive, LifeFilter::Dead] {
            let active = self.model.filters().life == life;
            let label = life_label(language, life);
            life_group = life_group.child(
                div()
                    .id(("leaderboard-life", life as usize))
                    .debug_selector(move || format!("leaderboard-life-{}", life.name()))
                    .accessibility_id(format!("leaderboard-life-{}", life.name()))
                    .role(gpui::Role::RadioButton)
                    .aria_label(label)
                    .aria_selected(active)
                    .flex()
                    .items_center()
                    .h(ui(24.0))
                    .px_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(if active {
                        theme.teal
                    } else {
                        theme.line.opacity(0.0)
                    })
                    .bg(if active {
                        theme.selection
                    } else {
                        theme.panel_alt
                    })
                    .text_size(ui(TEXT_BODY_PX))
                    .text_color(if active { theme.teal } else { theme.text })
                    .cursor_pointer()
                    .child(format!("{} {label}", if active { "●" } else { "○" }))
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.model.set_life_filter(life);
                        this.after_change(cx);
                    })),
            );
        }

        let mut controls = div()
            .id("leaderboard-filter-controls")
            .debug_selector(|| "leaderboard-filter-controls".to_string())
            .accessibility_id("leaderboard-filter-controls")
            .role(gpui::Role::Group)
            .aria_label(text(language, LeaderboardTextKey::FiltersPopoverAria))
            .flex()
            .flex_col()
            .gap_1()
            .w(ui(300.0));

        for (index, control) in FilterControl::ALL.iter().copied().enumerate() {
            if control == FilterControl::Life || control == FilterControl::Reset {
                continue;
            }
            let focused = focus_area == LeaderboardFocusArea::Filters && focused_filter == control;
            let text = self.filter_control_text(language, control);
            let hint = self.filter_control_hint(language, control);
            let control_element = div()
                .id(("leaderboard-filter", index))
                .debug_selector(move || format!("leaderboard-filter-{index}"))
                .accessibility_id(format!("leaderboard-filter-{index}"))
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(text.clone()))
                .aria_description(hint)
                .flex()
                .items_center()
                .h(ui(24.0))
                .px_2()
                .rounded_sm()
                .border_1()
                .border_color(if focused {
                    focus_ring_color(theme)
                } else {
                    theme.line.opacity(0.0)
                })
                .bg(theme.panel_alt)
                .text_size(ui(TEXT_BODY_PX))
                .text_color(if focused { theme.cyan } else { theme.text })
                .cursor_pointer()
                .child(text)
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    this.filters_open = true;
                    this.model.set_focus_area(LeaderboardFocusArea::Filters);
                    this.model.set_focused_filter(control);
                    if control.editable() {
                        let _ = this.model.activate_filter_control();
                    }
                    this.after_change(cx);
                }));
            controls = controls.child(control_element);
        }

        if self.filters_open
            && focus_area == LeaderboardFocusArea::Filters
            && focused_filter != FilterControl::Life
        {
            let hint_text = if editing {
                text(language, LeaderboardTextKey::FilterEditingHint)
            } else {
                self.filter_control_hint(language, focused_filter)
            };
            controls = controls.child(
                div()
                    .id("leaderboard-filter-hint")
                    .debug_selector(|| "leaderboard-filter-hint".to_string())
                    .text_size(ui(TEXT_META_PX))
                    .text_color(theme.muted)
                    .child(hint_text),
            );
        }

        let active_count = self.model.filters().active_filter_count();
        let toggle_entity = cx.entity();
        let dismiss_entity = cx.entity();
        let reset_entity = cx.entity();
        let popover = FilterDropdown::new(
            "leaderboard-filters-popover",
            text(language, LeaderboardTextKey::FiltersButton),
        )
        .active_count(active_count)
        .reset_label(text(language, LeaderboardTextKey::ResetFilters))
        .open(self.filters_open)
        .content(controls)
        .on_toggle(move |_window, cx| {
            toggle_entity.update(cx, |panel, cx| {
                let open = !panel.filters_open;
                panel.set_filters_popover_open(open, cx);
            });
        })
        .on_dismiss(move |_window, cx| {
            dismiss_entity.update(cx, |panel, cx| {
                panel.set_filters_popover_open(false, cx);
            });
        })
        .on_reset(move |_window, cx| {
            reset_entity.update(cx, |panel, cx| {
                panel.model.reset_filters();
                panel.after_change(cx);
            });
        });

        let sort = self.model.sort();
        let mut metrics_list = div()
            .id("leaderboard-metrics-list")
            .debug_selector(|| "leaderboard-metrics-list".to_string())
            .accessibility_id("leaderboard-metrics-list")
            .role(gpui::Role::Group)
            .aria_label(text(language, LeaderboardTextKey::MetricsMenuAria))
            .flex()
            .flex_col()
            .gap_1()
            .w(ui(250.0));
        for (index, column) in LeaderboardColumn::ALL.iter().copied().enumerate() {
            let active = sort.metric == column.metric();
            let label = column.label(language);
            let arrow = if active {
                if sort.descending { "▼" } else { "▲" }
            } else {
                ""
            };
            let aria = if active {
                format!(
                    "{}: {} ({})",
                    text(language, LeaderboardTextKey::SortBy),
                    label,
                    if sort.descending {
                        text(language, LeaderboardTextKey::SortedDescending)
                    } else {
                        text(language, LeaderboardTextKey::SortedAscending)
                    }
                )
            } else {
                format!("{}: {}", text(language, LeaderboardTextKey::SortBy), label)
            };
            let item = div()
                .id(("leaderboard-metrics-item", index))
                .debug_selector(move || format!("leaderboard-metrics-item-{index}"))
                .accessibility_id(format!("leaderboard-metrics-item-{index}"))
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(aria))
                .aria_selected(active)
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .h(ui(24.0))
                .px_2()
                .rounded_sm()
                .border_1()
                .border_color(if active {
                    theme.cyan
                } else {
                    theme.line.opacity(0.0)
                })
                .bg(if active { theme.selection } else { theme.panel })
                .text_size(ui(TEXT_BODY_PX))
                .text_color(if active { theme.cyan } else { theme.text })
                .cursor_pointer()
                .child(format!("{} {label}", if active { "●" } else { "○" }))
                .child(arrow.to_string())
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    this.set_metrics_menu_open(false, cx);
                    this.sort_by_column(column, cx);
                }));
            metrics_list = metrics_list.child(item);
        }
        let metrics_toggle_entity = cx.entity();
        let metrics_dismiss_entity = cx.entity();
        let metrics_menu = Popover::new(
            "leaderboard-metrics",
            text(language, LeaderboardTextKey::MetricsButton),
        )
        .panel_label(text(language, LeaderboardTextKey::MetricsMenuAria))
        .open(self.metrics_open)
        .content(metrics_list)
        .on_toggle(move |_window, cx| {
            metrics_toggle_entity.update(cx, |panel, cx| {
                let open = !panel.metrics_open;
                panel.set_metrics_menu_open(open, cx);
            });
        })
        .on_dismiss(move |_window, cx| {
            metrics_dismiss_entity.update(cx, |panel, cx| {
                panel.set_metrics_menu_open(false, cx);
            });
        });

        div()
            .id("leaderboard-filters")
            .debug_selector(|| "leaderboard-filters".to_string())
            .accessibility_id("leaderboard-filters")
            .role(gpui::Role::Region)
            .aria_label(text(language, LeaderboardTextKey::FiltersAria))
            .w_full()
            .px_3()
            .py_1()
            .flex()
            .flex_row()
            .flex_none()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(theme.line)
            .bg(theme.panel)
            .when(focused_area, |bar| {
                bar.border_1().border_color(focus_ring_color(theme))
            })
            .child(search)
            .child(life_group)
            .child(div().flex_none().child(popover))
            .child(div().flex_none().child(metrics_menu))
            .into_any_element()
    }

    fn render_podium(
        &mut self,
        language: LeaderboardLanguage,
        theme: &LeaderboardTheme,
        layout: TableLayout,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let rows: Vec<LeaderboardRow> = self.model.podium_rows().into_iter().cloned().collect();
        if rows.is_empty() {
            return None;
        }
        let group = self.model.filters().group;
        let sort = self.model.sort();
        let selected_visible = self.model.selected_visible_index();
        let mut strip = div()
            .id("leaderboard-podium")
            .debug_selector(|| "leaderboard-podium".to_string())
            .accessibility_id("leaderboard-podium")
            .role(gpui::Role::Group)
            .aria_label(text(language, LeaderboardTextKey::PodiumAria))
            .w_full()
            .h(ui(if layout.compact {
                46.0
            } else {
                LEADERBOARD_PODIUM_STRIP_HEIGHT_PX
            }))
            .flex_none()
            .px_2()
            .flex()
            .flex_row()
            .items_center()
            .gap_1();

        for (index, row) in rows.iter().enumerate() {
            let aria = candidate_aria_label(language, group, &row.score);
            let preview = preview_any(
                &mut self.previews,
                row.visual.as_ref(),
                LEADERBOARD_PODIUM_PREVIEW_PX,
                format!("leaderboard-podium-preview-{index}"),
                format!("podium-{index}"),
                language,
                theme.preview_theme,
            );
            let label = candidate_label(group, &row.score);
            let active_label = compact_ranking_metric_label(language, sort.metric);
            let active_value = ranking_metric_value_text(language, &row.score, sort.metric);
            let offspring_label = text(language, LeaderboardTextKey::ColumnOffspring);
            let offspring_value =
                ranking_metric_value_text(language, &row.score, RankingMetric::Offspring);
            let metrics_summary = if sort.metric == RankingMetric::Offspring {
                format!("{offspring_label}: {offspring_value}")
            } else {
                format!("{active_label}: {active_value} · {offspring_label}: {offspring_value}")
            };
            let short_label = if sort.metric == RankingMetric::Longevity {
                text(language, LeaderboardTextKey::PodiumLifespan)
            } else {
                active_label
            };
            let short_metrics = if sort.metric == RankingMetric::Offspring {
                metrics_summary.clone()
            } else {
                let offspring = text(language, LeaderboardTextKey::PodiumOffspring);
                format!("{short_label} {active_value} · {offspring} {offspring_value}")
            };
            let tooltip = format!("{label} · {metrics_summary}");
            let rank_glyph = match index {
                0 => "★",
                1 => "◆",
                _ => "◇",
            };
            let card_aria = format!(
                "{}: {}, {} #{}",
                text(language, LeaderboardTextKey::PodiumCardAria),
                aria,
                text(language, LeaderboardTextKey::RankLabel),
                row.score.rank
            );
            let selected = selected_visible == Some(index);
            let card = div()
                .id(("leaderboard-podium-card", index))
                .debug_selector(move || format!("leaderboard-podium-card-{index}"))
                .accessibility_id(format!("leaderboard-podium-card-{index}"))
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(card_aria))
                .aria_description(SharedString::from(metrics_summary.clone()))
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .flex_1()
                .min_w(px(0.0))
                .h(ui(42.0))
                .px_1()
                .rounded_sm()
                .border_1()
                .border_color(if selected {
                    theme.cyan
                } else {
                    theme.line.opacity(0.0)
                })
                .bg(if selected {
                    theme.selection
                } else {
                    theme.panel_alt
                })
                .cursor_pointer()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .flex_none()
                        .text_size(ui(TEXT_BODY_PX))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.cyan)
                        .child(format!("{rank_glyph} #{}", row.score.rank)),
                )
                .child(preview)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w(px(0.0))
                        .flex_1()
                        .gap(px(1.0))
                        .child(
                            div()
                                .text_size(ui(TEXT_BODY_PX))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.text)
                                .truncate()
                                .child(label),
                        )
                        .child(
                            TruncatedText::new(format!("podium-metrics-{index}"), short_metrics)
                                .tooltip_text(tooltip.clone())
                                .text_size(ui(TEXT_META_PX))
                                .line_height(ui(14.0))
                                .text_color(secondary_text_color(theme, selected)),
                        ),
                )
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    this.open_detail_for_visible(index, cx);
                }));
            strip = strip.child(attach_tooltip(card, tooltip));
        }
        Some(strip.into_any_element())
    }

    fn render_table_header(
        &self,
        language: LeaderboardLanguage,
        theme: &LeaderboardTheme,
        focused_headers: bool,
        layout: TableLayout,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut header = div()
            .id("leaderboard-table-header")
            .debug_selector(|| "leaderboard-table-header".to_string())
            .w_full()
            .h(ui(TABLE_HEADER_HEIGHT_PX))
            .flex_none()
            .px(ui(6.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(ui(2.0))
            .border_b_1()
            .border_color(theme.line)
            .bg(theme.panel_alt)
            .text_size(ui(TEXT_META_PX))
            .text_color(theme.muted)
            .child(
                div()
                    .id("leaderboard-header-candidate")
                    .debug_selector(|| "leaderboard-header-candidate".to_string())
                    .accessibility_id("leaderboard-header-candidate")
                    .role(gpui::Role::ColumnHeader)
                    .aria_label(text(language, LeaderboardTextKey::ColumnCandidate))
                    .flex_1()
                    .min_w(layout.candidate_width())
                    .whitespace_nowrap()
                    .child(text(language, LeaderboardTextKey::ColumnCandidate)),
            )
            .child(
                div()
                    .id("leaderboard-header-status")
                    .debug_selector(|| "leaderboard-header-status".to_string())
                    .accessibility_id("leaderboard-header-status")
                    .role(gpui::Role::ColumnHeader)
                    .aria_label(text(language, LeaderboardTextKey::ColumnStatus))
                    .w(layout.status_width())
                    .flex_none()
                    .whitespace_nowrap()
                    .child(text(language, LeaderboardTextKey::ColumnStatus)),
            );

        for column in VISIBLE_METRIC_COLUMNS {
            let index = MAIN_COLUMNS
                .iter()
                .position(|entry| *entry == column)
                .unwrap_or(0);
            let active = self.model.sort().metric == column.metric();
            let direction = if active {
                if self.model.sort().descending {
                    text(language, LeaderboardTextKey::SortedDescending)
                } else {
                    text(language, LeaderboardTextKey::SortedAscending)
                }
            } else {
                ""
            };
            let label = if layout.compact && column == LeaderboardColumn::Lifespan {
                text(language, LeaderboardTextKey::LifespanShort)
            } else {
                column.label(language)
            };
            let aria = if active {
                format!(
                    "{}: {} ({direction})",
                    text(language, LeaderboardTextKey::SortBy),
                    column.label(language)
                )
            } else {
                format!(
                    "{}: {}",
                    text(language, LeaderboardTextKey::SortBy),
                    column.label(language)
                )
            };
            let focused = focused_headers && self.model.focused_column() == index;
            header = header.child(
                div()
                    .id(("leaderboard-header", index))
                    .debug_selector(move || format!("leaderboard-header-{index}"))
                    .accessibility_id(format!("leaderboard-header-{index}"))
                    .role(gpui::Role::ColumnHeader)
                    .aria_label(SharedString::from(aria))
                    .aria_description(text(language, LeaderboardTextKey::SortHint))
                    .aria_selected(active)
                    .w(layout.metric_width(column))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .text_right()
                    .px(ui(2.0))
                    .h(ui(24.0))
                    .rounded_sm()
                    .border_1()
                    .border_color(if focused {
                        focus_ring_color(theme)
                    } else if active {
                        theme.cyan
                    } else {
                        theme.line.opacity(0.0)
                    })
                    .text_color(if active { theme.cyan } else { theme.text })
                    .cursor_pointer()
                    .whitespace_nowrap()
                    .child(
                        TruncatedText::new(format!("leaderboard-header-label-{index}"), label)
                            .tooltip_text(column.label(language))
                            .text_size(ui(TEXT_META_PX))
                            .line_height(ui(15.0))
                            .text_color(if active { theme.cyan } else { theme.text }),
                    )
                    .when(active, |header| {
                        header.child(div().flex_none().child(if self.model.sort().descending {
                            " ▼"
                        } else {
                            " ▲"
                        }))
                    })
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.sort_by_column(column, cx);
                    })),
            );
        }
        header
            .child(
                div()
                    .id("leaderboard-header-compare")
                    .debug_selector(|| "leaderboard-header-compare".to_string())
                    .accessibility_id("leaderboard-header-compare")
                    .role(gpui::Role::ColumnHeader)
                    .aria_label(text(language, LeaderboardTextKey::ColumnCompare))
                    .w(ui(COMPARE_COLUMN_WIDTH_PX))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .text_center()
                    .whitespace_nowrap()
                    .child(text(language, LeaderboardTextKey::ColumnCompare)),
            )
            .into_any_element()
    }

    fn render_row(
        args: RowRenderArgs<'_>,
        previews: &mut PhenotypePreviewModel,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let RowRenderArgs {
            layout,
            group,
            language,
            theme,
            visible_index,
            row,
            selected,
            compared,
        } = args;
        let mono_family = cx.theme().typography.mono_family;
        let table_index = visible_index.saturating_sub(LEADERBOARD_PODIUM_ROWS);
        let row_bg = zebra_row_background(theme, selected, table_index);
        let hover_bg = row_hover_background(theme);
        let secondary_color = secondary_text_color(theme, selected);
        let label = candidate_label(group, &row.score);
        let aria = candidate_aria_label(language, group, &row.score);
        let life = crate::presentation::life_summary(&row.score);
        let life_label_text = match life.state {
            CandidateLifeState::Alive => text(language, LeaderboardTextKey::StatusAlive),
            CandidateLifeState::Dead => text(language, LeaderboardTextKey::StatusDead),
            CandidateLifeState::Mixed => text(language, LeaderboardTextKey::StatusMixed),
        };
        let life_glyph = match life.state {
            CandidateLifeState::Alive => "●",
            CandidateLifeState::Dead => "✕",
            CandidateLifeState::Mixed => "◐",
        };
        let mut metric_labels = String::new();
        for column in MAIN_COLUMNS {
            let _ = std::fmt::Write::write_fmt(
                &mut metric_labels,
                format_args!(
                    "{}: {}; ",
                    column.label(language),
                    column_value_text(language, row, column)
                ),
            );
        }
        let row_aria = format!(
            "{} {}, {} — {} #{}; {life_label_text}; {} — {}",
            text(language, LeaderboardTextKey::RowAriaPrefix),
            visible_index + 1,
            aria,
            text(language, LeaderboardTextKey::RankLabel),
            row.score.rank,
            metric_labels,
            if compared {
                text(language, LeaderboardTextKey::CompareSelected)
            } else {
                text(language, LeaderboardTextKey::CompareNotSelected)
            }
        );
        let row_description = format!(
            "{}{}{}",
            if life.any_censored {
                format!("{} ", text(language, LeaderboardTextKey::Censored))
            } else {
                String::new()
            },
            if life.any_partial {
                format!("{} ", text(language, LeaderboardTextKey::Partial))
            } else {
                String::new()
            },
            text(language, LeaderboardTextKey::TableHint)
        );
        let preview = preview_any(
            previews,
            row.visual.as_ref(),
            LEADERBOARD_ROW_PREVIEW_PX,
            format!("leaderboard-row-preview-{visible_index}"),
            format!("row-{visible_index}"),
            language,
            theme.preview_theme,
        );

        let mut element = div()
            .id(("leaderboard-row", visible_index))
            .debug_selector(move || format!("leaderboard-row-{visible_index}"))
            .accessibility_id(format!("leaderboard-row-{visible_index}"))
            .role(gpui::Role::Row)
            .aria_label(SharedString::from(row_aria))
            .aria_description(SharedString::from(row_description))
            .aria_selected(selected)
            .aria_row_index(visible_index)
            .w_full()
            .h(ui(LEADERBOARD_ROW_HEIGHT_PX))
            .line_height(ui(14.0))
            .px(ui(6.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(ui(2.0))
            .bg(row_bg)
            .when(!selected, |row| row.hover(move |style| style.bg(hover_bg)))
            .text_size(ui(TEXT_BODY_PX))
            .text_color(theme.text)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _event, _window, cx| {
                this.open_detail_for_visible(visible_index, cx);
            }))
            .child(
                div()
                    .flex_1()
                    .min_w(layout.candidate_width())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(
                        TruncatedText::new(
                            format!("leaderboard-rank-{visible_index}"),
                            format!("#{}", row.score.rank),
                        )
                        .w(ui(40.0))
                        .flex_none()
                        .text_size(ui(TEXT_BODY_PX))
                        .line_height(ui(16.0))
                        .font_family(mono_family)
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.cyan),
                    )
                    .child(preview)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .child(
                                TruncatedText::new(
                                    format!("leaderboard-candidate-{visible_index}"),
                                    label,
                                )
                                .text_size(ui(TEXT_BODY_PX))
                                .line_height(ui(14.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.text),
                            )
                            .child(
                                TruncatedText::new(
                                    format!("leaderboard-genome-{visible_index}"),
                                    format!(
                                        "{} · L#{}",
                                        crate::presentation::genome_short_id(
                                            &row.score.sample.genome
                                        ),
                                        row.score.sample.lineage_id
                                    ),
                                )
                                .text_size(ui(TEXT_META_PX))
                                .line_height(ui(14.0))
                                .text_color(secondary_color)
                                .font_family(mono_family),
                            ),
                    ),
            )
            .child(
                TruncatedText::new(
                    format!("leaderboard-life-state-{visible_index}"),
                    format!("{life_glyph} {life_label_text}"),
                )
                .w(layout.status_width())
                .text_size(ui(TEXT_BODY_PX))
                .line_height(ui(16.0))
                .flex_none()
                .text_color(if selected {
                    theme.text
                } else if life.state == CandidateLifeState::Dead {
                    theme.amber
                } else if life.state == CandidateLifeState::Alive {
                    theme.teal
                } else {
                    theme.magenta
                }),
            );

        for (index, column) in VISIBLE_METRIC_COLUMNS.into_iter().enumerate() {
            element = element.child(
                TruncatedText::new(
                    format!("leaderboard-metric-{visible_index}-{index}"),
                    column_value_text(language, row, column),
                )
                .w(layout.metric_width(column))
                .text_size(ui(TEXT_BODY_PX))
                .line_height(ui(16.0))
                .flex_none()
                .text_right()
                .font_family(mono_family)
                .text_color(theme.text),
            );
        }

        let compare_aria = format!(
            "{}: {} — {}",
            text(language, LeaderboardTextKey::ActionCompare),
            aria,
            if compared {
                text(language, LeaderboardTextKey::CompareSelected)
            } else {
                text(language, LeaderboardTextKey::CompareNotSelected)
            }
        );
        let compare_button = div()
            .id(("leaderboard-compare-toggle", visible_index))
            .debug_selector(move || format!("leaderboard-compare-toggle-{visible_index}"))
            .accessibility_id(format!("leaderboard-compare-toggle-{visible_index}"))
            .role(gpui::Role::CheckBox)
            .aria_label(SharedString::from(compare_aria))
            .aria_description(text(
                language,
                if compared {
                    LeaderboardTextKey::CompareRemove
                } else {
                    LeaderboardTextKey::CompareAdd
                },
            ))
            .aria_toggled(if compared {
                Toggled::True
            } else {
                Toggled::False
            })
            .w(ui(COMPARE_COLUMN_WIDTH_PX))
            .h(ui(24.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .px_1()
            .rounded_sm()
            .border_1()
            .border_color(if compared {
                theme.magenta
            } else {
                theme.line.opacity(0.0)
            })
            .text_color(if compared {
                if selected { theme.text } else { theme.magenta }
            } else {
                secondary_color
            })
            .cursor_pointer()
            .child(if compared { "☑" } else { "☐" })
            .on_click(cx.listener(move |this, _event, _window, cx| {
                cx.stop_propagation();
                if this.model.select_visible(visible_index) {
                    this.model.toggle_compare_selected();
                }
                this.after_change(cx);
            }));
        element = element.child(compare_button);
        element.into_any_element()
    }

    fn render_table(
        &mut self,
        language: LeaderboardLanguage,
        theme: &LeaderboardTheme,
        focused_table: bool,
        focused_headers: bool,
        layout: TableLayout,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let visible_len = self.model.visible_len();
        let table_len = self.model.table_len();
        let header = self.render_table_header(language, theme, focused_headers, layout, cx);
        let table_aria = format!(
            "{} — {} {} {}",
            text(language, LeaderboardTextKey::TableAria),
            text(language, LeaderboardTextKey::LoadedLabel),
            table_len,
            text(language, LeaderboardTextKey::RowsLabel)
        );
        let mut table = div()
            .id("leaderboard-table")
            .debug_selector(|| "leaderboard-table".to_string())
            .accessibility_id("leaderboard-table")
            .role(gpui::Role::Table)
            .aria_label(SharedString::from(table_aria))
            .aria_description(text(language, LeaderboardTextKey::TableHint))
            .w_full()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded_sm()
            .border_1()
            .border_color(if focused_table {
                focus_ring_color(theme)
            } else {
                theme.line.opacity(0.0)
            })
            .bg(theme.panel)
            .child(header);

        if visible_len == 0 {
            table = table.child(
                div()
                    .id("leaderboard-no-matches")
                    .accessibility_id("leaderboard-no-matches")
                    .role(gpui::Role::Status)
                    .aria_label(text(language, LeaderboardTextKey::NoSearchMatches))
                    .p_3()
                    .text_color(theme.muted)
                    .child(text(language, LeaderboardTextKey::NoSearchMatches)),
            );
        } else if table_len == 0 {
            table = table.child(
                div()
                    .id("leaderboard-top-three-only")
                    .accessibility_id("leaderboard-top-three-only")
                    .role(gpui::Role::Status)
                    .aria_label(text(language, LeaderboardTextKey::TableTopThreeOnly))
                    .p_3()
                    .text_color(theme.muted)
                    .child(text(language, LeaderboardTextKey::TableTopThreeOnly)),
            );
        } else {
            let theme_clone = theme.clone();
            let list = uniform_list(
                "vitagene-leaderboard-rows",
                table_len,
                cx.processor(move |this, range: Range<usize>, _window, cx| {
                    this.last_built_range = Some(range.clone());
                    let language = this.model.language();
                    let theme = theme_clone.clone();
                    let group = this.model.filters().group;
                    let selected = this.model.selected_visible_index();
                    let mut rows = Vec::with_capacity(range.len());
                    for table_index in range {
                        let Some(visible_index) = this.model.table_visible_index(table_index)
                        else {
                            continue;
                        };
                        let Some(row) = this.model.visible_row(visible_index).cloned() else {
                            continue;
                        };
                        let is_selected = selected == Some(visible_index);
                        let key = CompareKey {
                            group,
                            key: row.key(),
                        };
                        let compared = this.model.is_compared(&key);
                        let element = Self::render_row(
                            RowRenderArgs {
                                layout,
                                group,
                                language,
                                theme: &theme,
                                visible_index,
                                row: &row,
                                selected: is_selected,
                                compared,
                            },
                            &mut this.previews,
                            cx,
                        );
                        rows.push(element);
                    }
                    rows
                }),
            )
            .flex_1()
            .w_full();
            table = table.child(list);
        }
        table.into_any_element()
    }

    fn render_footer(
        &self,
        language: LeaderboardLanguage,
        theme: &LeaderboardTheme,
        cx: &mut Context<Self>,
    ) -> Div {
        let loaded = self.model.rows().len();
        let total = self.model.total();
        let pages = self.model.loaded_pages();
        let mut footer = div()
            .w_full()
            .flex_none()
            .px_3()
            .py(ui(2.0))
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .text_size(ui(TEXT_META_PX))
            .text_color(theme.muted)
            .child({
                let summary = format!(
                    "{} {loaded} {} {total} · {}: {pages}",
                    text(language, LeaderboardTextKey::LoadedLabel),
                    text(language, LeaderboardTextKey::OfLabel),
                    text(language, LeaderboardTextKey::PagesLabel),
                );
                div()
                    .id("leaderboard-page-count")
                    .flex_none()
                    .role(gpui::Role::Label)
                    .aria_label(summary.clone())
                    .child(summary)
            });

        if self.model.next_cursor().is_some() {
            let enabled = self.model.can_load_more();
            let label = if self.model.is_loading_more() {
                text(language, LeaderboardTextKey::LoadingMore)
            } else {
                text(language, LeaderboardTextKey::LoadMore)
            };
            let button = div()
                .id("leaderboard-load-more")
                .debug_selector(|| "leaderboard-load-more".to_string())
                .accessibility_id("leaderboard-load-more")
                .role(gpui::Role::Button)
                .aria_label(label)
                .flex_none()
                .flex()
                .items_center()
                .px_2()
                .h(ui(24.0))
                .rounded_sm()
                .bg(theme.panel_alt)
                .text_color(if enabled { theme.cyan } else { theme.muted })
                .when(enabled, |button| {
                    button
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _event, _window, cx| {
                            if this.model.load_next_page() {
                                this.after_change(cx);
                            }
                        }))
                })
                .child(label);
            footer = footer.child(button);
        } else if self.model.status() == LeaderboardStatus::Ready && loaded >= total as usize {
            footer = footer.child(
                div()
                    .flex_none()
                    .child(text(language, LeaderboardTextKey::NoMorePages)),
            );
        }

        let note = |id: &'static str, message: String, explanation: Option<&str>, tone| {
            let full = explanation
                .map(|extra| format!("{message} — {extra}"))
                .unwrap_or_else(|| message.clone());
            attach_tooltip(
                div()
                    .id(id)
                    .accessibility_id(id)
                    .role(gpui::Role::Status)
                    .aria_label(full.clone())
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_color(tone)
                    .child(message),
                full,
            )
        };
        if self.model.evicted() > 0 {
            footer = footer.child(note(
                "leaderboard-evicted-note",
                format!(
                    "⚠ {}{}",
                    text(language, LeaderboardTextKey::EvictedPrefix),
                    self.model.evicted(),
                ),
                Some(text(language, LeaderboardTextKey::EvictedNotice)),
                theme.amber,
            ));
        }
        if self.model.stale_responses() > 0 {
            footer = footer.child(note(
                "leaderboard-stale-note",
                format!(
                    "↺ {}{}",
                    text(language, LeaderboardTextKey::StaleIgnoredPrefix),
                    self.model.stale_responses()
                ),
                None,
                theme.muted,
            ));
        }
        if !self.model.filters().search.is_empty() {
            footer = footer.child(note(
                "leaderboard-search-hint",
                text(language, LeaderboardTextKey::SearchHint).to_owned(),
                None,
                theme.muted,
            ));
        }
        footer.child(
            TruncatedText::new(
                "leaderboard-key-hint",
                text(language, LeaderboardTextKey::KeyHint),
            )
            .flex_1()
            .text_size(ui(TEXT_META_PX))
            .line_height(ui(16.0))
            .text_color(theme.muted),
        )
    }

    fn render_detail(
        &mut self,
        language: LeaderboardLanguage,
        theme: &LeaderboardTheme,
        focused_detail: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let detail = self.model.selected_detail()?;
        let aria = candidate_aria_label(language, detail.group, &self.model.selected_row()?.score);
        let preview = preview_any(
            &mut self.previews,
            detail.visual.as_ref(),
            LEADERBOARD_DETAIL_PREVIEW_PX,
            "leaderboard-detail-preview".to_string(),
            "detail".to_string(),
            language,
            theme.preview_theme,
        );
        let life_state_label = match detail.life.state {
            CandidateLifeState::Alive => text(language, LeaderboardTextKey::StatusAlive),
            CandidateLifeState::Dead => text(language, LeaderboardTextKey::StatusDead),
            CandidateLifeState::Mixed => text(language, LeaderboardTextKey::StatusMixed),
        };
        let life_state_glyph = match detail.life.state {
            CandidateLifeState::Alive => "●",
            CandidateLifeState::Dead => "✕",
            CandidateLifeState::Mixed => "◐",
        };
        let mut description_parts = vec![
            text(language, LeaderboardTextKey::DetailAria).to_string(),
            format!(
                "{}{life_state_label}",
                text(language, LeaderboardTextKey::StatusPrefix)
            ),
        ];
        if detail.life.any_censored {
            description_parts.push(text(language, LeaderboardTextKey::Censored).to_string());
        }
        if detail.life.any_partial {
            description_parts.push(text(language, LeaderboardTextKey::Partial).to_string());
        }
        if let Some(death) = detail.career.death {
            description_parts.push(format!(
                "{} {} · {}: {}",
                text(language, LeaderboardTextKey::DeathTick),
                death.tick,
                text(language, LeaderboardTextKey::DeathCause),
                death.label(language)
            ));
        }
        if detail.life.any_censored {
            description_parts.push(text(language, LeaderboardTextKey::CensoredCaveat).to_string());
        }
        if detail.life.any_partial {
            description_parts.push(text(language, LeaderboardTextKey::PartialCaveat).to_string());
        }
        let detail_description = description_parts.join(" · ");
        let mut drawer = div()
            .id("leaderboard-detail")
            .debug_selector(|| "leaderboard-detail".to_string())
            .accessibility_id("leaderboard-detail")
            .role(gpui::Role::Complementary)
            .aria_label(SharedString::from(format!(
                "{} — {aria}",
                text(language, LeaderboardTextKey::DetailTitle)
            )))
            .aria_description(SharedString::from(detail_description))
            .flex_none()
            .min_w(ui(SIDE_PANE_WIDTH_PX - 24.0))
            .flex()
            .flex_col()
            .gap_2()
            .p(px(8.0))
            .rounded_sm()
            .border_1()
            .border_color(if focused_detail {
                focus_ring_color(theme)
            } else {
                theme.line.opacity(0.0)
            })
            .bg(theme.panel)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(ui(TEXT_BODY_PX))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.cyan)
                            .child(text(language, LeaderboardTextKey::DetailTitle)),
                    )
                    .child(
                        div()
                            .id("leaderboard-detail-close")
                            .debug_selector(|| "leaderboard-detail-close".to_string())
                            .accessibility_id("leaderboard-detail-close")
                            .role(gpui::Role::Button)
                            .aria_label(text(language, LeaderboardTextKey::CloseHint))
                            .px_1()
                            .rounded_sm()
                            .bg(theme.panel_alt)
                            .cursor_pointer()
                            .text_color(theme.amber)
                            .child(format!(
                                "✕ {}",
                                text(language, LeaderboardTextKey::CloseButton)
                            ))
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                this.model.close_detail();
                                this.model.set_focus_area(LeaderboardFocusArea::Table);
                                this.after_change(cx);
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .items_center()
                    .child(preview)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w(px(0.0))
                            .gap_1()
                            .child(
                                div()
                                    .text_size(ui(TEXT_TITLE_PX))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text)
                                    .child(candidate_label(
                                        detail.group,
                                        &self.model.selected_row()?.score,
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(ui(TEXT_META_PX))
                                    .text_color(theme.muted)
                                    .child(format!(
                                        "{}: {}",
                                        text(language, LeaderboardTextKey::GenomeIdShort),
                                        detail.identity.genome_short
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(ui(TEXT_META_PX))
                                    .text_color(theme.muted)
                                    .child(format!(
                                        "{} #{} · {} #{}",
                                        text(language, LeaderboardTextKey::CellIdShort),
                                        detail.identity.cell_id,
                                        text(language, LeaderboardTextKey::LineageIdShort),
                                        detail.identity.lineage_id
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(ui(TEXT_META_PX))
                                    .text_color(theme.cyan)
                                    .child(format!(
                                        "{} #{} · {}: {}",
                                        text(language, LeaderboardTextKey::RankLabel),
                                        detail.rank,
                                        text(language, LeaderboardTextKey::ParetoFront),
                                        pareto_text(language, detail.pareto)
                                    )),
                            ),
                    ),
            );

        // Life / censoring chips with non-color glyphs and honest caveats.
        let mut life_chips = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap_1()
            .text_size(ui(TEXT_META_PX))
            .child(
                div()
                    .px_1()
                    .rounded_sm()
                    .bg(theme.panel_alt)
                    .text_color(theme.text)
                    .child(format!("{life_state_glyph} {life_state_label}")),
            );
        if detail.life.any_censored {
            life_chips = life_chips.child(
                div()
                    .px_1()
                    .rounded_sm()
                    .bg(theme.panel_alt)
                    .text_color(theme.amber)
                    .child(format!(
                        "⧗ {}",
                        text(language, LeaderboardTextKey::Censored)
                    )),
            );
        }
        if detail.life.any_partial {
            life_chips = life_chips.child(
                div()
                    .px_1()
                    .rounded_sm()
                    .bg(theme.panel_alt)
                    .text_color(theme.amber)
                    .child(format!("◌ {}", text(language, LeaderboardTextKey::Partial))),
            );
        }
        drawer = drawer.child(life_chips);
        if detail.life.any_censored {
            drawer = drawer.child(
                div()
                    .text_size(ui(TEXT_META_PX))
                    .text_color(theme.amber)
                    .child(text(language, LeaderboardTextKey::CensoredCaveat)),
            );
        }
        if detail.life.any_partial {
            drawer = drawer.child(
                div()
                    .text_size(ui(TEXT_META_PX))
                    .text_color(theme.amber)
                    .child(text(language, LeaderboardTextKey::PartialCaveat)),
            );
        }

        // Representative sample and group summary.
        let parent_text = detail
            .career
            .parent
            .map(|parent| format!("#{parent}"))
            .unwrap_or_else(|| text(language, LeaderboardTextKey::NoneValue).to_string());
        let death_text = detail
            .career
            .death
            .map(|death| {
                format!(
                    "{} {} · {}: {}",
                    text(language, LeaderboardTextKey::DeathTick),
                    death.tick,
                    text(language, LeaderboardTextKey::DeathCause),
                    death.label(language)
                )
            })
            .unwrap_or_else(|| text(language, LeaderboardTextKey::Censored).to_string());
        drawer = drawer.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .text_size(ui(TEXT_META_PX))
                .child(section_label(
                    language,
                    LeaderboardTextKey::SampleInfo,
                    theme,
                ))
                .child(info_row(
                    text(language, LeaderboardTextKey::ParentCell),
                    parent_text,
                    theme,
                ))
                .child(info_row(
                    text(language, LeaderboardTextKey::BirthDepth),
                    detail.career.birth_depth.to_string(),
                    theme,
                ))
                .child(info_row(
                    text(language, LeaderboardTextKey::BirthTick),
                    detail.career.birth_tick.to_string(),
                    theme,
                ))
                .child(info_row(
                    text(language, LeaderboardTextKey::ObservedFrom),
                    detail.career.observed_from.to_string(),
                    theme,
                ))
                .child(info_row(
                    text(language, LeaderboardTextKey::AgeTicks),
                    detail.career.age_ticks.to_string(),
                    theme,
                ))
                .child(info_row(
                    text(language, LeaderboardTextKey::DeathCause),
                    death_text,
                    theme,
                )),
        );
        drawer = drawer.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .text_size(ui(TEXT_META_PX))
                .child(section_label(
                    language,
                    LeaderboardTextKey::GroupSummary,
                    theme,
                ))
                .child(info_row(
                    text(language, LeaderboardTextKey::LivingCount),
                    detail.group_stats.living.to_string(),
                    theme,
                ))
                .child(info_row(
                    text(language, LeaderboardTextKey::DeadCount),
                    detail.group_stats.dead.to_string(),
                    theme,
                ))
                .child(info_row(
                    text(language, LeaderboardTextKey::PartialCount),
                    detail.group_stats.partial.to_string(),
                    theme,
                ))
                .child(info_row(
                    text(language, LeaderboardTextKey::TotalTicks),
                    detail.group_stats.total_ticks.to_string(),
                    theme,
                ))
                .child(info_row(
                    text(language, LeaderboardTextKey::MaxAge),
                    detail.group_stats.max_age.to_string(),
                    theme,
                ))
                .child(info_row(
                    text(language, LeaderboardTextKey::MedianAge),
                    detail.group_stats.median_age.to_string(),
                    theme,
                ))
                .child(info_row(
                    text(language, LeaderboardTextKey::MaxDepth),
                    detail.group_stats.max_depth.to_string(),
                    theme,
                )),
        );

        // Detail actions.
        let mut actions = div()
            .id("leaderboard-detail-actions")
            .accessibility_id("leaderboard-detail-actions")
            .role(gpui::Role::Group)
            .aria_label(text(language, LeaderboardTextKey::DetailActions))
            .aria_description(text(language, LeaderboardTextKey::DetailActionsHint))
            .flex()
            .flex_row()
            .flex_wrap()
            .gap_1();
        let compare_selected = self.model.is_compared(&CompareKey {
            group: detail.group,
            key: detail.key.clone(),
        });
        for (index, action) in LeaderboardDetailAction::ALL.iter().copied().enumerate() {
            let enabled = match action {
                LeaderboardDetailAction::Close => true,
                LeaderboardDetailAction::FollowCell => detail.life.sample_censored,
                _ => true,
            };
            let focused_action = focused_detail && self.model.detail_action_index() == index;
            let label = action.label(language);
            let compare_selected =
                action == LeaderboardDetailAction::ToggleCompare && compare_selected;
            let display_label = if action == LeaderboardDetailAction::ToggleCompare {
                format!(
                    "{} {}",
                    if compare_selected { "☑" } else { "☐" },
                    if compare_selected {
                        text(language, LeaderboardTextKey::ActionRemoveCompare)
                    } else {
                        text(language, LeaderboardTextKey::ActionAddCompare)
                    }
                )
            } else if enabled {
                format!("▸ {label}")
            } else {
                format!("◇ {label}")
            };
            let button = div()
                .id(("leaderboard-detail-action", index))
                .accessibility_id(format!("leaderboard-detail-action-{index}"))
                .role(gpui::Role::Button)
                .aria_label(label)
                .aria_description(if enabled {
                    ""
                } else {
                    text(language, LeaderboardTextKey::FollowUnavailable)
                })
                .aria_selected(focused_action)
                .px_1()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(if focused_action {
                    focus_ring_color(theme)
                } else {
                    theme.line.opacity(0.0)
                })
                .bg(theme.panel_alt)
                .text_color(if enabled { theme.cyan } else { theme.muted })
                .child(display_label);
            let button = if enabled {
                button
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.activate_detail_action(action, cx);
                    }))
            } else {
                button
            };
            actions = actions.child(button);
        }
        drawer = drawer.child(actions);

        // Keep the stored integer and the decimal projection in separate columns.
        let mut metrics = div()
            .id("leaderboard-detail-metrics")
            .accessibility_id("leaderboard-detail-metrics")
            .role(gpui::Role::Group)
            .aria_label(text(language, LeaderboardTextKey::FitnessMetrics))
            .flex()
            .flex_col()
            .gap_1()
            .text_size(ui(TEXT_META_PX))
            .child(section_label(
                language,
                LeaderboardTextKey::FitnessMetrics,
                theme,
            ))
            .child(
                div()
                    .text_color(theme.muted)
                    .child(text(language, LeaderboardTextKey::FixedPointHint)),
            )
            .child(table_header_row(
                &[
                    text(language, LeaderboardTextKey::MetricLabel),
                    text(language, LeaderboardTextKey::Q16Column),
                    text(language, LeaderboardTextKey::RawColumn),
                    text(language, LeaderboardTextKey::ValueColumn),
                    text(language, LeaderboardTextKey::UnitsColumn),
                ],
                &METRIC_WIDTHS,
                theme,
            ));
        for (index, row) in detail.metrics.iter().enumerate() {
            let stored = row
                .raw
                .or(row.q16)
                .map(|value| value.to_string())
                .unwrap_or_else(|| "—".to_string());
            let tone = if row.available() {
                theme.text
            } else {
                theme.muted
            };
            let value = row.value_text(language);
            let unit = metric_unit_label(language, row.key, row.unit);
            let tooltip = fixed_value_tooltip(row.key, &value, row.q16);
            metrics = metrics.child(
                div()
                    .id(("leaderboard-detail-metric", index))
                    .flex()
                    .flex_row()
                    .gap(px(4.0))
                    .text_color(tone)
                    .child(field_box(
                        "metric-label",
                        row.label(language),
                        row.key,
                        METRIC_WIDTHS[0],
                        tone,
                    ))
                    .child(number_box(
                        "metric-format",
                        metric_format(row.key),
                        METRIC_WIDTHS[1],
                        tone,
                    ))
                    .child(number_box("metric-integer", stored, METRIC_WIDTHS[2], tone))
                    .child(
                        number_box("metric-value", value, METRIC_WIDTHS[3], tone)
                            .tooltip_text(tooltip),
                    )
                    .child(number_box("metric-unit", unit, METRIC_WIDTHS[4], tone)),
            );
        }
        drawer = drawer.child(metrics);

        // Efficiency breakdown.
        let eff = &detail.efficiency;
        let eff_text = |value: Option<u64>| {
            value
                .map(|raw| format!("{} (Q16.16 · {raw})", crate::presentation::format_q16(raw)))
                .unwrap_or_else(|| format!("◇ {}", text(language, LeaderboardTextKey::Unavailable)))
        };
        let mut efficiency = div()
            .id("leaderboard-detail-efficiency")
            .accessibility_id("leaderboard-detail-efficiency")
            .role(gpui::Role::Group)
            .aria_label(text(language, LeaderboardTextKey::EfficiencyBreakdown))
            .flex()
            .flex_col()
            .gap_1()
            .text_size(ui(TEXT_META_PX))
            .child(section_label(
                language,
                LeaderboardTextKey::EfficiencyBreakdown,
                theme,
            ))
            .child(info_row(
                text(language, LeaderboardTextKey::EnergyEfficiency),
                format!(
                    "{} · {}",
                    text(language, LeaderboardTextKey::FormulaUseful),
                    eff_text(eff.efficiency_q16)
                ),
                theme,
            ))
            .child(info_row(
                text(language, LeaderboardTextKey::UsefulRaw),
                format!("{} {ENERGY_INCREMENT}", eff.useful_raw),
                theme,
            ))
            .child(info_row(
                text(language, LeaderboardTextKey::ExternalRaw),
                format!("{} {ENERGY_INCREMENT}", eff.external_raw),
                theme,
            ))
            .child(info_row(
                text(language, LeaderboardTextKey::ChemicalRaw),
                format!("{} {ENERGY_INCREMENT}", eff.chemical_raw),
                theme,
            ))
            .child(info_row(
                text(language, LeaderboardTextKey::ConsumedRaw),
                format!("{} {ENERGY_INCREMENT}", eff.consumed_raw),
                theme,
            ))
            .child(info_row(
                text(language, LeaderboardTextKey::MatterEfficiency),
                format!(
                    "{} · {}",
                    text(language, LeaderboardTextKey::FormulaMatter),
                    eff_text(eff.matter_efficiency_q16)
                ),
                theme,
            ))
            .child(info_row(
                text(language, LeaderboardTextKey::BuiltRaw),
                format!("{} {MATTER_INCREMENT}", eff.built_raw),
                theme,
            ))
            .child(info_row(
                text(language, LeaderboardTextKey::ConvertedRaw),
                format!("{} {MATTER_INCREMENT}", eff.converted_raw),
                theme,
            ))
            .child(info_row(
                text(language, LeaderboardTextKey::SpentRaw),
                format!("{} {ENERGY_INCREMENT}", eff.spent_raw),
                theme,
            ))
            .child(section_label(
                language,
                LeaderboardTextKey::SpentBreakdown,
                theme,
            ))
            .child(table_header_row(
                &[
                    text(language, LeaderboardTextKey::SpendingCategory),
                    text(language, LeaderboardTextKey::SpendingAmount),
                    text(language, LeaderboardTextKey::Share),
                ],
                &COUNTER_WIDTHS,
                theme,
            ));
        for (index, part) in eff.spent_parts.iter().enumerate() {
            let (label, _) = counter_labels(language, part.field);
            let share = part
                .share_q16
                .map(crate::presentation::format_q16_percent)
                .unwrap_or_else(|| "—".to_string());
            efficiency = efficiency.child(
                div()
                    .id(("leaderboard-expense", index))
                    .flex()
                    .flex_row()
                    .gap(px(4.0))
                    .child(field_box(
                        format!("expense-label-{index}"),
                        label,
                        part.field,
                        COUNTER_WIDTHS[0],
                        theme.text,
                    ))
                    .child(number_box(
                        "expense-value",
                        part.raw.to_string(),
                        COUNTER_WIDTHS[1],
                        theme.text,
                    ))
                    .child(number_box(
                        "expense-share",
                        share,
                        COUNTER_WIDTHS[2],
                        theme.text,
                    )),
            );
        }
        drawer = drawer.child(efficiency);

        // Full career counters table.
        let mut counters = div()
            .id("leaderboard-detail-counters")
            .accessibility_id("leaderboard-detail-counters")
            .role(gpui::Role::Group)
            .aria_label(text(language, LeaderboardTextKey::CareerCounters))
            .flex()
            .flex_col()
            .gap_1()
            .text_size(ui(TEXT_META_PX))
            .child(section_label(
                language,
                LeaderboardTextKey::CareerCounters,
                theme,
            ))
            .child(
                div()
                    .text_color(theme.muted)
                    .child(text(language, LeaderboardTextKey::CounterUnitsHint)),
            )
            .child(table_header_row(
                &[
                    text(language, LeaderboardTextKey::Counter),
                    text(language, LeaderboardTextKey::ValueColumn),
                    text(language, LeaderboardTextKey::UnitsColumn),
                ],
                &COUNTER_WIDTHS,
                theme,
            ));
        for (index, row) in detail.counters.iter().enumerate() {
            let (label, unit) = counter_labels(language, row.field);
            counters = counters.child(
                div()
                    .id(("leaderboard-career-counter", index))
                    .flex()
                    .flex_row()
                    .gap(px(4.0))
                    .text_color(theme.text)
                    .child(field_box(
                        format!("counter-label-{index}"),
                        label,
                        row.field,
                        COUNTER_WIDTHS[0],
                        theme.text,
                    ))
                    .child(number_box(
                        format!("counter-value-{index}"),
                        row.value.to_string(),
                        COUNTER_WIDTHS[1],
                        theme.text,
                    ))
                    .child(number_box(
                        format!("counter-unit-{index}"),
                        unit,
                        COUNTER_WIDTHS[2],
                        theme.text,
                    )),
            );
        }
        drawer = drawer.child(counters);
        Some(drawer.into_any_element())
    }

    fn render_compare(
        &mut self,
        language: LeaderboardLanguage,
        theme: &LeaderboardTheme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.model.compare_keys().is_empty() {
            return None;
        }
        let compare = self.model.compare_model();
        let mut panel = div()
            .id("leaderboard-compare")
            .debug_selector(|| "leaderboard-compare".to_string())
            .accessibility_id("leaderboard-compare")
            .role(gpui::Role::Region)
            .aria_label(text(language, LeaderboardTextKey::CompareAria))
            .flex_none()
            .min_w(ui(SIDE_PANE_WIDTH_PX - 24.0))
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_sm()
            .bg(theme.panel)
            .text_size(ui(TEXT_META_PX))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(ui(TEXT_BODY_PX))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.magenta)
                            .child(text(language, LeaderboardTextKey::CompareTitle)),
                    )
                    .child(
                        div()
                            .text_color(theme.muted)
                            .child(format!("{} / 3", compare.candidates.len())),
                    ),
            )
            .child(text(language, LeaderboardTextKey::CompareNoVerdict));

        if self.model.compare_limit_reached() {
            panel = panel.child(
                div()
                    .id("leaderboard-compare-limit")
                    .accessibility_id("leaderboard-compare-limit")
                    .role(gpui::Role::Status)
                    .aria_label(text(language, LeaderboardTextKey::CompareLimit))
                    .text_color(theme.amber)
                    .child(format!(
                        "⚠ {}",
                        text(language, LeaderboardTextKey::CompareLimit)
                    )),
            );
        }
        if !compare.caveats.is_empty() {
            let mut caveats = div()
                .id("leaderboard-compare-caveats")
                .accessibility_id("leaderboard-compare-caveats")
                .role(gpui::Role::Status)
                .aria_label(compare_caveats_text(language, &compare))
                .flex()
                .flex_row()
                .flex_wrap()
                .gap_1();
            for caveat in &compare.caveats {
                caveats = caveats.child(
                    div()
                        .px_1()
                        .rounded_sm()
                        .bg(theme.panel_alt)
                        .text_color(
                            if *caveat == CompareCaveat::Censored
                                || *caveat == CompareCaveat::Partial
                            {
                                theme.amber
                            } else {
                                theme.magenta
                            },
                        )
                        .child(format!("⚠ {}", caveat_label(language, *caveat))),
                );
            }
            panel = panel.child(caveats);
            if compare.incomparable {
                panel = panel.child(
                    div()
                        .text_color(theme.magenta)
                        .child(text(language, LeaderboardTextKey::CompareIncomparable)),
                );
            }
        }

        let mut header = div().flex().flex_row().gap_1().items_start().child(
            div()
                .w(ui(112.0))
                .flex_none()
                .child(text(language, LeaderboardTextKey::MetricLabel)),
        );
        for candidate in &compare.candidates {
            let preview = preview_any(
                &mut self.previews,
                candidate.visual.as_ref(),
                LEADERBOARD_ROW_PREVIEW_PX,
                format!("leaderboard-compare-preview-{}", candidate.display_name),
                format!("compare-{}", candidate.display_name),
                language,
                theme.preview_theme,
            );
            let key = candidate.key.clone();
            let mut column = div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(preview)
                        .child(
                            TruncatedText::new(
                                format!("compare-name-{}", candidate.display_name),
                                candidate.display_name.clone(),
                            )
                            .text_size(ui(TEXT_META_PX))
                            .line_height(ui(16.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text),
                        ),
                );
            for caveat in &candidate.caveats {
                column = column.child(
                    div()
                        .text_color(theme.amber)
                        .child(format!("⚠ {}", caveat_label(language, *caveat))),
                );
            }
            if !candidate.found {
                column = column.child(
                    div()
                        .text_color(theme.amber)
                        .child(text(language, LeaderboardTextKey::CompareNotLoaded)),
                );
            }
            column = column.child(
                div()
                    .id((
                        "leaderboard-compare-remove",
                        compare
                            .candidates
                            .iter()
                            .position(|entry| entry.key == key)
                            .unwrap_or(0),
                    ))
                    .accessibility_id(format!(
                        "leaderboard-compare-remove-{}",
                        compare
                            .candidates
                            .iter()
                            .position(|entry| entry.key == key)
                            .unwrap_or(0)
                    ))
                    .role(gpui::Role::Button)
                    .aria_label(text(language, LeaderboardTextKey::CompareRemove))
                    .px_1()
                    .rounded_sm()
                    .bg(theme.panel_alt)
                    .text_color(theme.amber)
                    .cursor_pointer()
                    .child(format!(
                        "✕ {}",
                        text(language, LeaderboardTextKey::CompareRemove)
                    ))
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.toggle_compare_key(key.clone(), cx);
                    })),
            );
            header = header.child(column);
        }
        panel = panel.child(header);

        for row in &compare.metrics {
            let mut metric_line = div().flex().flex_row().gap_1().items_start().child(
                div()
                    .w(ui(112.0))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .child(field_box(
                        format!("compare-label-{}", row.key),
                        metric_label(language, row.key),
                        row.key,
                        112.0,
                        theme.text,
                    ))
                    .child(
                        div()
                            .text_color(theme.muted)
                            .child(metric_unit_label(language, row.key, row.unit)),
                    )
                    .when(!row.comparable, |label| {
                        let caveat = row.caveat.unwrap_or(CompareCaveat::Incomparable);
                        label.child(
                            div()
                                .text_color(theme.amber)
                                .child(format!("⚠ {}", caveat_label(language, caveat))),
                        )
                    }),
            );
            for (index, cell) in row.cells.iter().enumerate() {
                metric_line = metric_line.child(
                    TruncatedText::new(
                        format!("compare-{}-{index}", row.key),
                        cell.display.clone(),
                    )
                    .tooltip_text(fixed_value_tooltip(row.key, &cell.display, cell.q16))
                    .text_size(ui(TEXT_META_PX))
                    .line_height(ui(16.0))
                    .flex_1()
                    .text_color(if cell.available {
                        theme.text
                    } else {
                        theme.muted
                    }),
                );
            }
            panel = panel.child(metric_line);
        }
        Some(panel.into_any_element())
    }

    fn render_state(
        &self,
        language: LeaderboardLanguage,
        theme: &LeaderboardTheme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let status = self.model.status();
        let content = match status {
            LeaderboardStatus::Unavailable => {
                let reason = self
                    .model
                    .unavailable_reason()
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        text(language, LeaderboardTextKey::UnavailableNoSnapshot).to_string()
                    });
                let mut block = div()
                    .id("leaderboard-state-unavailable")
                    .accessibility_id("leaderboard-state-unavailable")
                    .role(gpui::Role::Status)
                    .aria_label(SharedString::from(format!(
                        "{} — {reason}",
                        text(language, LeaderboardTextKey::UnavailableStatus)
                    )))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_3()
                    .text_color(theme.amber)
                    .child(format!(
                        "◇ {}",
                        text(language, LeaderboardTextKey::UnavailableStatus)
                    ))
                    .child(div().text_color(theme.muted).child(reason));
                if self.model.effective_snapshot().is_some() {
                    block = block.child(
                        div()
                            .id("leaderboard-state-retry")
                            .accessibility_id("leaderboard-state-retry")
                            .role(gpui::Role::Button)
                            .aria_label(text(language, LeaderboardTextKey::Retry))
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(theme.panel_alt)
                            .cursor_pointer()
                            .text_color(theme.cyan)
                            .child(text(language, LeaderboardTextKey::Retry))
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                this.refresh(cx);
                            })),
                    );
                }
                block
            }
            LeaderboardStatus::Error => {
                let message = self.model.error_message().unwrap_or("").to_string();
                div()
                    .id("leaderboard-state-error")
                    .accessibility_id("leaderboard-state-error")
                    .role(gpui::Role::Alert)
                    .aria_label(SharedString::from(format!(
                        "{} — {message}",
                        text(language, LeaderboardTextKey::ErrorStatus)
                    )))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_3()
                    .text_color(theme.amber)
                    .child(format!(
                        "⚠ {}",
                        text(language, LeaderboardTextKey::ErrorStatus)
                    ))
                    .child(div().text_color(theme.muted).child(message))
                    .child(
                        div()
                            .id("leaderboard-state-retry")
                            .accessibility_id("leaderboard-state-retry")
                            .role(gpui::Role::Button)
                            .aria_label(text(language, LeaderboardTextKey::Retry))
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(theme.panel_alt)
                            .cursor_pointer()
                            .text_color(theme.cyan)
                            .child(text(language, LeaderboardTextKey::Retry))
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                this.refresh(cx);
                            })),
                    )
            }
            LeaderboardStatus::Loading => return None,
            LeaderboardStatus::Empty => div()
                .id("leaderboard-state-empty")
                .accessibility_id("leaderboard-state-empty")
                .role(gpui::Role::Status)
                .aria_label(text(language, LeaderboardTextKey::Empty))
                .flex()
                .flex_col()
                .gap_1()
                .p_3()
                .text_color(theme.muted)
                .child(format!(
                    "◇ {}",
                    text(language, LeaderboardTextKey::EmptyWorld)
                ))
                .child(text(language, LeaderboardTextKey::Empty)),
            LeaderboardStatus::Ready => return None,
        };
        Some(
            div()
                .id("leaderboard-state")
                .accessibility_id("leaderboard-state")
                .w_full()
                .flex()
                .flex_col()
                .child(content)
                .into_any_element(),
        )
    }

    fn render_body(
        &mut self,
        language: LeaderboardLanguage,
        theme: &LeaderboardTheme,
        focused: bool,
        available_width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let status = self.model.status();
        let focus_area = self.model.focus_area();
        let side_by_side = available_width >= TABLE_MIN_WIDTH_PX + SIDE_PANE_WIDTH_PX;
        let with_side = self.model.detail_open() || !self.model.compare_keys().is_empty();
        let table_width = if side_by_side && with_side {
            available_width - SIDE_PANE_WIDTH_PX
        } else {
            available_width
        };
        let layout = TableLayout {
            compact: table_width < TABLE_FULL_WIDTH_PX,
        };
        let mut body = div()
            .flex()
            .when(!side_by_side, |body| body.flex_col())
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .overflow_hidden();

        let has_rows = !self.model.rows().is_empty();
        if status != LeaderboardStatus::Ready && !(status == LeaderboardStatus::Loading && has_rows)
        {
            if let Some(state) = self.render_state(language, theme, cx) {
                return body.child(div().flex_1().min_w(px(0.0)).flex().flex_col().child(state));
            }
            return body;
        }

        let mut left = div()
            .w_full()
            .h_full()
            .min_w(ui(TABLE_MIN_WIDTH_PX))
            .flex()
            .flex_col()
            .when(!layout.compact, |table| table.gap_1())
            .overflow_hidden();
        if let Some(podium) = self.render_podium(language, theme, layout, cx) {
            left = left.child(podium);
        }
        left = left.child(self.render_table(
            language,
            theme,
            focused && focus_area == LeaderboardFocusArea::Table,
            focused && focus_area == LeaderboardFocusArea::Headers,
            layout,
            cx,
        ));
        left = left.child(self.render_footer(language, theme, cx));
        body = body.child(
            div()
                .id("leaderboard-table-scroll")
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .overflow_x_scroll()
                .child(left),
        );

        let detail = if self.model.detail_open() {
            self.render_detail(
                language,
                theme,
                focused && focus_area == LeaderboardFocusArea::Detail,
                cx,
            )
        } else {
            None
        };
        let compare = self.render_compare(language, theme, cx);
        if detail.is_some() || compare.is_some() {
            let mut right = div()
                .id("leaderboard-right-column")
                .debug_selector(|| "leaderboard-right-column".to_string())
                .when(side_by_side, |pane| {
                    pane.w(ui(SIDE_PANE_WIDTH_PX)).flex_none().border_l_1()
                })
                .when(!side_by_side, |pane| pane.w_full().flex_1().border_t_1())
                .min_h(px(0.0))
                .flex()
                .flex_col()
                .gap_2()
                .p(px(8.0))
                .border_color(theme.line)
                .bg(theme.panel_alt)
                .overflow_hidden();
            // Separate scroll positions keep a new comparison visible even
            // when the user is deep in a candidate's career statistics.
            let section = |id: &'static str, content| {
                div()
                    .id(id)
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .overflow_x_scroll()
                    .child(content)
            };
            if let Some(detail) = detail {
                right = right.child(section("leaderboard-detail-scroll", detail));
            }
            if let Some(compare) = compare {
                right = right.child(section("leaderboard-compare-scroll", compare));
            }
            body = body.child(right);
        }
        body
    }
}

impl Focusable for LeaderboardPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for LeaderboardPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !cx.has_global::<UiTheme>() {
            vitagene_ui_kit::init(cx);
        }
        let language = self.model.language();
        let theme = self.theme.clone();
        let focused = self.focus_handle.contains_focused(window, cx);
        let focus_area = self.model.focus_area();

        let scale = window.rem_size().as_f32() / BASE_REM_PX;
        let available_width =
            (leaderboard_overlay_size(window).width.as_f32() - OVERLAY_FRAME_PX) / scale;
        let header = self.render_header(
            language,
            &theme,
            focused && focus_area == LeaderboardFocusArea::Tabs,
            available_width,
            cx,
        );
        let filters = self.render_filters(
            language,
            &theme,
            focused && focus_area == LeaderboardFocusArea::Filters,
            cx,
        );
        let body = self.render_body(language, &theme, focused, available_width, cx);

        let mut root = div()
            .id("vitagene-leaderboard-panel")
            .accessibility_id("vitagene-leaderboard-panel")
            .role(gpui::Role::Region)
            .aria_label(SharedString::from(format!(
                "{} — {}",
                text(language, LeaderboardTextKey::Title),
                text(language, LeaderboardTextKey::Subtitle)
            )))
            .aria_description(text(language, LeaderboardTextKey::KeyHint))
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(theme.panel)
            .text_size(ui(TEXT_BODY_PX))
            .text_color(theme.text)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .when(focused, |root| {
                root.border_1().border_color(focus_ring_color(&theme))
            })
            .child(header)
            .child(filters)
            .child(body);

        if let Some(focus_area) = Some(focus_area) {
            root = root.aria_description(SharedString::from(format!(
                "{}: {} — {}",
                text(language, LeaderboardTextKey::FocusAreaAria),
                text(language, focus_area.label_key()),
                text(language, LeaderboardTextKey::KeyHint)
            )));
        }
        root
    }
}

// ----------------------------------------------------------------------
// Free rendering helpers
// ----------------------------------------------------------------------

struct RowRenderArgs<'a> {
    layout: TableLayout,
    group: RankingGroup,
    language: LeaderboardLanguage,
    theme: &'a LeaderboardTheme,
    visible_index: usize,
    row: &'a LeaderboardRow,
    selected: bool,
    compared: bool,
}

/// Hover tooltip for the compact header status chip: shows the snapshot
/// details (tick/epoch/revision/mode) that used to occupy a second row.
struct LeaderboardStatusTooltip {
    title: String,
    aria_prefix: String,
    status: String,
    snapshot: String,
    theme: LeaderboardTheme,
}

impl Render for LeaderboardStatusTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("leaderboard-status-tooltip")
            .role(gpui::Role::Tooltip)
            .aria_label(SharedString::from(format!(
                "{} — {}: {} — {}",
                self.aria_prefix, self.title, self.status, self.snapshot
            )))
            .max_w(px(360.0))
            .flex()
            .flex_col()
            .gap_1()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(self.theme.panel_alt)
            .text_size(ui(TEXT_META_PX))
            .text_color(self.theme.text)
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .text_color(self.theme.cyan)
                    .child(self.title.clone()),
            )
            .child(div().child(self.status.clone()))
            .child(
                div()
                    .text_size(ui(TEXT_META_PX))
                    .text_color(self.theme.muted)
                    .child(self.snapshot.clone()),
            )
    }
}

fn map_key_event(event: &KeyDownEvent) -> Option<LeaderboardKey> {
    let key = event.keystroke.key.as_str();
    let modifiers = &event.keystroke.modifiers;
    if modifiers.control || modifiers.alt || modifiers.platform {
        return None;
    }
    match key {
        "tab" => Some(if modifiers.shift {
            LeaderboardKey::BackTab
        } else {
            LeaderboardKey::Tab
        }),
        "up" => Some(LeaderboardKey::Up),
        "down" => Some(LeaderboardKey::Down),
        "left" => Some(LeaderboardKey::Left),
        "right" => Some(LeaderboardKey::Right),
        "home" => Some(LeaderboardKey::Home),
        "end" => Some(LeaderboardKey::End),
        "pageup" => Some(LeaderboardKey::PageUp),
        "pagedown" => Some(LeaderboardKey::PageDown),
        "enter" => Some(LeaderboardKey::Enter),
        "escape" | "esc" => Some(LeaderboardKey::Escape),
        "backspace" => Some(LeaderboardKey::Backspace),
        "delete" => Some(LeaderboardKey::Delete),
        "space" => Some(LeaderboardKey::Char(' ')),
        _ => {
            if event.is_held {
                return None;
            }
            let text = event.keystroke.key_char.as_deref().unwrap_or(key);
            let mut chars = text.chars();
            let ch = chars.next()?;
            if chars.next().is_none() && !ch.is_control() {
                Some(LeaderboardKey::Char(ch))
            } else {
                None
            }
        }
    }
}

fn zebra_row_background(theme: &LeaderboardTheme, selected: bool, table_index: usize) -> Hsla {
    if selected {
        theme.selection
    } else if table_index.is_multiple_of(2) {
        theme.panel
    } else {
        theme.panel_alt
    }
}

fn row_hover_background(theme: &LeaderboardTheme) -> Hsla {
    theme.selection.opacity(ROW_HOVER_OPACITY)
}

/// Secondary/meta text on a selected surface uses the primary text token:
/// `muted` on `selection` is only 3.21:1 (below WCAG AA), while `text` on
/// `selection` is 9.86:1. Unselected rows keep `muted` (5.53:1 on `panel`,
/// 5.46:1 on `panel_alt`).
fn secondary_text_color(theme: &LeaderboardTheme, selected: bool) -> Hsla {
    if selected { theme.text } else { theme.muted }
}

fn compact_ranking_metric_label(
    language: LeaderboardLanguage,
    metric: RankingMetric,
) -> &'static str {
    match metric {
        RankingMetric::Longevity => text(language, LeaderboardTextKey::ColumnLifespan),
        RankingMetric::Efficiency => text(language, LeaderboardTextKey::ColumnEfficiency),
        RankingMetric::Offspring | RankingMetric::Reproduction => {
            text(language, LeaderboardTextKey::ColumnOffspring)
        }
        RankingMetric::EnergyRate => text(language, LeaderboardTextKey::ColumnEnergyRate),
        RankingMetric::MatterRate => text(language, LeaderboardTextKey::ColumnMatterRate),
        RankingMetric::Actions => text(language, LeaderboardTextKey::ColumnActions),
        RankingMetric::Mutations => text(language, LeaderboardTextKey::ColumnMutations),
        _ => ranking_metric_label(language, metric),
    }
}

fn status_glyph(status: LeaderboardStatus) -> &'static str {
    match status {
        LeaderboardStatus::Unavailable => "◇",
        LeaderboardStatus::Loading => "…",
        LeaderboardStatus::Empty => "○",
        LeaderboardStatus::Error => "⚠",
        LeaderboardStatus::Ready => "●",
    }
}

fn status_color(status: LeaderboardStatus, theme: &LeaderboardTheme) -> Hsla {
    match status {
        LeaderboardStatus::Unavailable | LeaderboardStatus::Error => theme.amber,
        LeaderboardStatus::Loading => theme.cyan,
        LeaderboardStatus::Empty => theme.muted,
        LeaderboardStatus::Ready => theme.teal,
    }
}

fn status_chip_text(model: &LeaderboardModel, language: LeaderboardLanguage) -> String {
    match model.status() {
        LeaderboardStatus::Unavailable => {
            text(language, LeaderboardTextKey::Unavailable).to_string()
        }
        LeaderboardStatus::Loading => {
            if model.is_loading_more() {
                text(language, LeaderboardTextKey::LoadingMoreCompact).to_string()
            } else {
                text(language, LeaderboardTextKey::LoadingCompact).to_string()
            }
        }
        LeaderboardStatus::Empty => text(language, LeaderboardTextKey::EmptyCompact).to_string(),
        LeaderboardStatus::Error => text(language, LeaderboardTextKey::ErrorCompact).to_string(),
        LeaderboardStatus::Ready => format!(
            "{} {} {} {}",
            text(language, LeaderboardTextKey::LoadedLabel),
            model.rows().len(),
            text(language, LeaderboardTextKey::OfLabel),
            model.total()
        ),
    }
}

fn mode_glyph(mode: LeaderboardSnapshotMode) -> &'static str {
    match mode {
        LeaderboardSnapshotMode::Live => "▶",
        LeaderboardSnapshotMode::Frozen => "■",
    }
}

fn status_text(model: &LeaderboardModel, language: LeaderboardLanguage) -> String {
    match model.status() {
        LeaderboardStatus::Unavailable => {
            let mut value = text(language, LeaderboardTextKey::UnavailableStatus).to_string();
            if let Some(reason) = model.unavailable_reason() {
                value.push_str(" — ");
                value.push_str(reason);
            }
            value
        }
        LeaderboardStatus::Loading => {
            if model.is_loading_more() {
                text(language, LeaderboardTextKey::LoadingMore).to_string()
            } else {
                text(language, LeaderboardTextKey::Loading).to_string()
            }
        }
        LeaderboardStatus::Empty => text(language, LeaderboardTextKey::Empty).to_string(),
        LeaderboardStatus::Error => {
            let mut value = text(language, LeaderboardTextKey::ErrorStatus).to_string();
            if let Some(message) = model.error_message() {
                value.push_str(" — ");
                value.push_str(message);
            }
            value
        }
        LeaderboardStatus::Ready => format!(
            "{} {} {} {}",
            text(language, LeaderboardTextKey::LoadedLabel),
            model.rows().len(),
            text(language, LeaderboardTextKey::OfLabel),
            model.total()
        ),
    }
}

fn snapshot_text(model: &LeaderboardModel, language: LeaderboardLanguage) -> String {
    let Some(snapshot) = model.effective_snapshot() else {
        return text(language, LeaderboardTextKey::UnavailableNoSnapshot).to_string();
    };
    let mode = match model.snapshot_mode() {
        LeaderboardSnapshotMode::Live => text(language, LeaderboardTextKey::SnapshotModeLive),
        LeaderboardSnapshotMode::Frozen => text(language, LeaderboardTextKey::SnapshotModeFrozen),
    };
    format!(
        "{}: {} {} · {} {} · {} {} · {}",
        text(language, LeaderboardTextKey::Snapshot),
        text(language, LeaderboardTextKey::Tick),
        snapshot.tick,
        text(language, LeaderboardTextKey::Epoch),
        snapshot.world_epoch,
        text(language, LeaderboardTextKey::Revision),
        snapshot.revision,
        mode
    )
}

fn preview_any(
    previews: &mut PhenotypePreviewModel,
    visual: Option<&PhenotypeVisual>,
    size_px: u16,
    element_id: String,
    accessibility_suffix: String,
    language: LeaderboardLanguage,
    preview_theme: PreviewTheme,
) -> AnyElement {
    let description = describe_preview_localized(language, visual, size_px, preview_theme);
    let image = previews.image_for_optional(visual, size_px, preview_theme);
    let size = f32::from(size_px);
    div()
        .debug_selector({
            let selector = element_id.clone();
            move || selector
        })
        .id(SharedString::from(element_id))
        .accessibility_id(format!("leaderboard-preview-{accessibility_suffix}"))
        .role(gpui::Role::Image)
        .aria_label(SharedString::from(description.aria_label))
        .aria_description(SharedString::from(description.alt_text))
        .w(ui(size))
        .h(ui(size))
        .flex_none()
        .rounded_sm()
        .overflow_hidden()
        .child(img(image).w(ui(size)).h(ui(size)))
        .into_any_element()
}

fn section_label(
    language: LeaderboardLanguage,
    key: LeaderboardTextKey,
    theme: &LeaderboardTheme,
) -> Div {
    div()
        .text_size(ui(TEXT_META_PX))
        .font_weight(FontWeight::BOLD)
        .text_color(theme.cyan)
        .child(text(language, key))
}

fn info_row(
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    theme: &LeaderboardTheme,
) -> Div {
    let label = label.into();
    div()
        .flex()
        .flex_row()
        .gap_1()
        .child(number_box(
            format!("leaderboard-detail-info-{label}"),
            label,
            150.0,
            theme.muted,
        ))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_color(theme.text)
                .child(value.into()),
        )
}

fn table_header_row(headers: &[&str], widths: &[f32], theme: &LeaderboardTheme) -> Div {
    let mut row = div()
        .flex()
        .flex_row()
        .gap(px(4.0))
        .text_color(theme.muted)
        .font_weight(FontWeight::BOLD);
    for (header, width) in headers.iter().zip(widths.iter()) {
        row = row.child(cell_box(*header, *width));
    }
    row
}

fn cell_box(value: impl Into<SharedString>, width: f32) -> Div {
    div().w(ui(width)).flex_none().child(value.into())
}

fn number_box(
    id: impl Into<SharedString>,
    value: impl Into<SharedString>,
    width: f32,
    tone: Hsla,
) -> TruncatedText {
    TruncatedText::new(id, value)
        .w(ui(width))
        .flex_none()
        .text_size(ui(TEXT_META_PX))
        .line_height(ui(16.0))
        .text_color(tone)
}

fn field_box(
    id: impl Into<SharedString>,
    label: &'static str,
    key: &str,
    width: f32,
    tone: Hsla,
) -> TruncatedText {
    number_box(id, label, width, tone).tooltip_text(format!("{label} · {key}"))
}

fn metric_format(key: &str) -> &'static str {
    match key {
        "energy_rate_q16" | "matter_rate_q16" => "Q48.16",
        _ if key.ends_with("_q16") => "Q16.16",
        _ => "u64",
    }
}

fn fixed_value_tooltip(key: &str, value: &str, fixed: Option<u64>) -> String {
    match fixed {
        Some(raw) => {
            // The fractional numerator is at most 65535. Multiplication by
            // 5^16 converts /2^16 to /10^16 without losing any low bits.
            let whole = raw >> 16;
            let fraction = (raw & 0xffff) * 5_u64.pow(16);
            let bound = if raw == u64::MAX { "≥" } else { "" };
            format!(
                "{bound}{whole}.{fraction:016} · {} · {raw}/65536",
                metric_format(key)
            )
        }
        None => value.to_owned(),
    }
}

fn pareto_text(language: LeaderboardLanguage, pareto: Option<bool>) -> &'static str {
    match pareto {
        Some(true) => text(language, LeaderboardTextKey::ParetoYes),
        Some(false) => text(language, LeaderboardTextKey::ParetoNo),
        None => text(language, LeaderboardTextKey::ParetoUnknown),
    }
}

fn caveat_label(language: LeaderboardLanguage, caveat: CompareCaveat) -> &'static str {
    match caveat {
        CompareCaveat::Censored => text(language, LeaderboardTextKey::CompareCensored),
        CompareCaveat::Partial => text(language, LeaderboardTextKey::ComparePartial),
        CompareCaveat::DifferentGroup => text(language, LeaderboardTextKey::CompareDifferentGroup),
        CompareCaveat::MissingData => text(language, LeaderboardTextKey::CompareMissing),
        CompareCaveat::Incomparable => text(language, LeaderboardTextKey::CompareIncomparable),
    }
}

fn compare_caveats_text(language: LeaderboardLanguage, compare: &CompareModel) -> String {
    let mut out = String::new();
    for (index, caveat) in compare.caveats.iter().enumerate() {
        if index > 0 {
            out.push_str("; ");
        }
        out.push_str(caveat_label(language, *caveat));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use vitagene_ui_kit::theme::{
        TOKEN_AMBER, TOKEN_BG, TOKEN_CYAN, TOKEN_MAGENTA, TOKEN_MUTED, TOKEN_PANEL,
        TOKEN_PANEL_ALT, TOKEN_SELECTION, TOKEN_TEAL, TOKEN_TEXT, TOKEN_VIEWPORT_BG,
    };

    fn srgb_to_linear(channel: u32) -> f64 {
        let s = f64::from(channel & 0xFF) / 255.0;
        if s <= 0.040_45 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }

    fn relative_luminance(hex: u32) -> f64 {
        let r = srgb_to_linear(hex >> 16);
        let g = srgb_to_linear(hex >> 8);
        let b = srgb_to_linear(hex);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    fn contrast_ratio(fg: u32, bg: u32) -> f64 {
        let a = relative_luminance(fg);
        let b = relative_luminance(bg);
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    fn blend_hex(fg: u32, bg: u32, alpha: f32) -> u32 {
        let mix = |shift: u32| -> u32 {
            let f = f32::from(((fg >> shift) & 0xFF) as u8);
            let b = f32::from(((bg >> shift) & 0xFF) as u8);
            (f * alpha + b * (1.0 - alpha)).round().clamp(0.0, 255.0) as u32
        };
        (mix(16) << 16) | (mix(8) << 8) | mix(0)
    }

    #[test]
    fn fixed_tooltips_preserve_the_least_significant_bit_and_full_flow_range() {
        assert_eq!(
            fixed_value_tooltip("efficiency_q16", "0.0000", Some(1)),
            "0.0000152587890625 · Q16.16 · 1/65536"
        );
        assert_eq!(
            fixed_value_tooltip("matter_rate_q16", "≥281474976710655.9999", Some(u64::MAX)),
            "≥281474976710655.9999847412109375 · Q48.16 · 18446744073709551615/65536"
        );
        assert_eq!(fixed_value_tooltip("lifespan_ticks", "55", None), "55");
    }

    #[test]
    fn row_surfaces_keep_zebra_selected_and_hover_distinct() {
        let theme = LeaderboardTheme::default();
        let even = zebra_row_background(&theme, false, 0);
        let odd = zebra_row_background(&theme, false, 1);
        let selected = zebra_row_background(&theme, true, 0);
        let hover = row_hover_background(&theme);
        assert_ne!(even, odd, "zebra rows use panel and panel_alt");
        assert_ne!(selected, even, "selected differs from even zebra row");
        assert_ne!(selected, odd, "selected differs from odd zebra row");
        assert_ne!(hover, even, "hover differs from even zebra row");
        assert_ne!(hover, odd, "hover differs from odd zebra row");
        assert_ne!(hover, theme.selection, "hover is distinct from selected");
    }

    #[test]
    fn leaderboard_text_token_pairs_meet_wcag_aa_including_selection_and_hover() {
        const AA: f64 = 4.5;
        // Primary text is high contrast on every surface.
        for surface in [
            TOKEN_BG,
            TOKEN_PANEL,
            TOKEN_PANEL_ALT,
            TOKEN_VIEWPORT_BG,
            TOKEN_SELECTION,
        ] {
            let ratio = contrast_ratio(TOKEN_TEXT, surface);
            assert!(ratio >= AA, "text on {surface:#08x}: {ratio:.2}");
        }
        // Muted secondary text passes AA on all unselected surfaces.
        for surface in [TOKEN_BG, TOKEN_PANEL, TOKEN_PANEL_ALT, TOKEN_VIEWPORT_BG] {
            let ratio = contrast_ratio(TOKEN_MUTED, surface);
            assert!(ratio >= AA, "muted on {surface:#08x}: {ratio:.2}");
        }
        // Muted on selection is the documented 3.21:1 debt; selected rows use
        // the primary text token (9.86:1) for secondary/meta text instead.
        assert!(contrast_ratio(TOKEN_MUTED, TOKEN_SELECTION) < AA);
        let theme = LeaderboardTheme::default();
        assert_eq!(secondary_text_color(&theme, true), theme.text);
        assert_eq!(secondary_text_color(&theme, false), theme.muted);
        let selected_secondary = contrast_ratio(TOKEN_TEXT, TOKEN_SELECTION);
        assert!(
            selected_secondary >= AA,
            "selected secondary text: {selected_secondary:.2}"
        );

        // Text accents used on panel/alt/selection; magenta is text-safe on
        // panel surfaces and only a >=3:1 border/glyph cue on selection.
        for accent in [TOKEN_CYAN, TOKEN_TEAL, TOKEN_AMBER] {
            for surface in [TOKEN_BG, TOKEN_PANEL, TOKEN_PANEL_ALT, TOKEN_SELECTION] {
                let ratio = contrast_ratio(accent, surface);
                assert!(
                    ratio >= AA,
                    "accent {accent:#08x} on {surface:#08x}: {ratio:.2}"
                );
            }
        }
        for surface in [TOKEN_BG, TOKEN_PANEL, TOKEN_PANEL_ALT] {
            let ratio = contrast_ratio(TOKEN_MAGENTA, surface);
            assert!(ratio >= AA, "magenta text on {surface:#08x}: {ratio:.2}");
        }
        assert!(contrast_ratio(TOKEN_MAGENTA, TOKEN_SELECTION) >= 3.0);

        // Hover surface blends selection over the zebra base; all text hues
        // remain AA-readable on hovered rows.
        let hover_panel = blend_hex(TOKEN_SELECTION, TOKEN_PANEL, ROW_HOVER_OPACITY);
        let hover_alt = blend_hex(TOKEN_SELECTION, TOKEN_PANEL_ALT, ROW_HOVER_OPACITY);
        for surface in [hover_panel, hover_alt] {
            for text_color in [
                TOKEN_TEXT,
                TOKEN_MUTED,
                TOKEN_CYAN,
                TOKEN_TEAL,
                TOKEN_AMBER,
                TOKEN_MAGENTA,
            ] {
                let ratio = contrast_ratio(text_color, surface);
                assert!(
                    ratio >= AA,
                    "hover text {text_color:#08x} on {surface:#08x}: {ratio:.2}"
                );
            }
        }

        // Minimum typography floor from the design tokens (meta >=11, body >=12).
        const { assert!(TEXT_META_PX >= 11.0) };
        const { assert!(TEXT_BODY_PX >= 12.0) };
        const { assert!(TEXT_TITLE_PX >= 13.0) };
    }

    #[test]
    fn panel_source_has_no_text_below_11px() {
        let source = include_str!("panel.rs");
        assert!(
            !source.contains(concat!("text_size(px(10", ".0))")),
            "leaderboard panel must not use 10 px text"
        );
        assert!(!source.contains(concat!("text_size(px(9", ".0))")));
    }
}

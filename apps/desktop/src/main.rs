//! Vitagene desktop shell on GPUI 0.3.
//!
//! Stage 3 slice: the viewport is driven by protocol [`SimFrameV1`] full
//! frames that arrive through [`SimBridge`] from the real `vitagene-scheduler`
//! host (`SchedulerBackend` over `SimHost`) and are converted to
//! `vitagene_render::ViewFrame` (camera, LOD, picking, interpolation). The
//! deterministic synthetic `DemoFrameBackend` remains only as an explicit
//! fallback/tests and is labelled honestly.
//!
//! Ownership rules (see `docs/06-interface-gpui.md`): GPUI lives only here, the
//! render layer stays UI-agnostic, and no simulation internals are imported —
//! only protocol DTOs (`vitagene_protocol::sim`), the scheduler host adapter
//! and `vitagene_render`.

#[cfg_attr(not(test), allow(dead_code))]
mod a11y_ui;
#[cfg_attr(not(test), allow(dead_code))]
mod accessibility;
#[cfg(test)]
#[path = "../tests/unit/accessibility_tests.rs"]
mod accessibility_tests;
#[cfg_attr(not(test), allow(dead_code))]
mod ai_activity;
#[cfg(test)]
#[path = "../tests/unit/ai_activity_tests.rs"]
mod ai_activity_tests;
#[cfg_attr(not(test), allow(dead_code))]
mod ai_activity_ui;
#[allow(dead_code)]
#[path = "../../headless/src/assets.rs"]
mod assets;
#[cfg(test)]
#[path = "../tests/unit/checkpoint_tests.rs"]
mod checkpoint_tests;
mod checkpoints;
mod checkpoints_ui;
#[cfg_attr(not(test), allow(dead_code))]
mod command_palette;
#[path = "../../headless/src/data_dir.rs"]
mod data_dir;
#[cfg_attr(not(test), allow(dead_code))]
mod debugger_v2;
#[cfg(test)]
#[path = "../tests/unit/debugger_v2_tests.rs"]
mod debugger_v2_tests;
#[cfg_attr(not(test), allow(dead_code))]
mod debugger_v2_ui;
mod demo_world;
mod editor_window;
mod scenario_catalog;
mod scenario_ecology;
#[allow(dead_code)]
#[path = "../../headless/src/scenario_json.rs"]
mod scenario_json;
mod scenario_launch;
mod scenario_runtime;
#[allow(dead_code)]
#[path = "../../headless/src/scenario_shared.rs"]
mod scenario_shared;
mod scenario_shelf;
mod workshop;
pub(crate) use editor_window::GenomeEditorWindow;
#[cfg(test)]
#[path = "../tests/unit/desktop_support.rs"]
mod desktop_support;
#[cfg(test)]
#[path = "../tests/unit/desktop_tests.rs"]
mod desktop_tests;
mod ecology;
mod field_layers;
mod frame_timings;
#[cfg_attr(not(test), allow(dead_code))]
mod game_modes;
#[cfg(test)]
#[path = "../tests/unit/game_ux_tests.rs"]
mod game_ux_tests;
#[cfg(test)]
#[path = "../tests/unit/genome_editor_documents_tests.rs"]
mod genome_editor_documents_tests;
#[cfg(test)]
#[path = "../tests/unit/genome_editor_integration_tests.rs"]
mod genome_editor_integration_tests;
#[cfg(test)]
#[path = "../tests/unit/genome_editor_window_tests.rs"]
mod genome_editor_window_tests;
#[cfg_attr(not(test), allow(dead_code))]
mod genome_lab;
#[cfg(test)]
#[path = "../tests/unit/genome_lab_tests.rs"]
mod genome_lab_tests;
mod genome_lab_ui;
#[cfg_attr(not(test), allow(dead_code))]
mod help;
#[cfg_attr(not(test), allow(dead_code))]
mod i18n;
#[cfg(test)]
#[path = "../tests/unit/intervention_tests.rs"]
mod intervention_tests;
#[cfg_attr(not(test), allow(dead_code))]
mod interventions;
#[cfg_attr(not(test), allow(dead_code))]
mod interventions_ui;
mod lan;
#[cfg(test)]
#[path = "../tests/unit/leaderboard_tests.rs"]
mod leaderboard_tests;
#[cfg_attr(not(test), allow(dead_code))]
mod leaderboard_ui;
mod lineage_explorer;
#[cfg(test)]
#[path = "../tests/unit/lineage_explorer_tests.rs"]
mod lineage_explorer_tests;
mod lineage_explorer_ui;
#[cfg(test)]
#[path = "../tests/unit/lineage_explorer_ui_tests.rs"]
mod lineage_explorer_ui_tests;
#[cfg(test)]
#[path = "../tests/unit/lineage_real_host_tests.rs"]
mod lineage_real_host_tests;
mod localize;
#[cfg(test)]
#[path = "../tests/unit/navigation_tests.rs"]
mod navigation_tests;
mod nexus_ui;
#[cfg_attr(not(test), allow(dead_code))]
mod onboarding;
mod phenotype_batch;
mod phenotype_ui;
mod phenotype_view;
#[cfg(test)]
#[path = "../tests/unit/phenotype_visual_tests.rs"]
mod phenotype_visual_tests;
mod reference_visuals;
#[cfg(test)]
#[path = "../tests/unit/release_env_tests.rs"]
mod release_env_tests;
mod runtime_windows;
#[cfg(test)]
#[path = "../tests/unit/scenario_launch_tests.rs"]
mod scenario_launch_tests;
mod sim_bridge;
mod timeline;
#[cfg(test)]
#[path = "../tests/unit/timeline_tests.rs"]
mod timeline_tests;
mod timeline_ui;
mod tooltips;
#[cfg_attr(not(test), allow(dead_code))]
mod ui_session;
#[cfg(test)]
#[path = "../tests/unit/ui_session_tests.rs"]
mod ui_session_tests;
#[cfg(test)]
#[path = "../tests/unit/vfx_tests.rs"]
mod vfx_tests;
#[allow(dead_code)]
mod vfx_ui;
mod world_browser;
#[cfg(test)]
#[path = "../tests/unit/world_browser_tests.rs"]
mod world_browser_tests;
mod world_browser_ui;
mod world_saving;
mod world_viewport;
#[cfg(test)]
#[path = "../tests/unit/world_viewport_perf.rs"]
mod world_viewport_perf;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use field_layers::{
    FIELD_LAYER_CHANNELS, FIELD_QUERY_PAGE_LIMIT, FieldGrid, FieldLayerState, FieldRequestKey,
};
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext, Bounds, ClickEvent, Context, CursorStyle, Div,
    Entity, FocusHandle, FontWeight, Global, Image, ImageFormat, KeyDownEvent, KeyUpEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PinchEvent, Pixels, Point, QuitMode,
    Render, ScrollDelta, ScrollEvent, SharedString, Stateful, Subscription, Window, WindowBounds,
    WindowId, WindowKind, WindowOptions, div, prelude::*, px, relative, rems, rgb, rgba, size,
};
#[cfg(not(target_os = "linux"))]
use gpui_platform::application;

#[cfg(target_os = "linux")]
fn application() -> gpui::Application {
    gpui_platform::linux(gpui::WindowingModes::WAYLAND | gpui::WindowingModes::X11)
}
use vitagene_protocol::sim::{
    BreakpointHitEventV1, BreakpointId, BreakpointSpecKindV1, BreakpointSpecV1, CellDetailsV1,
    DisassemblyInstructionV1, FrameCellV1, GenomeRefV1, GenomeResultV1,
    SIM_DEFAULT_TRACE_RING_CAPACITY, SimErrorCode, SimErrorV1, SimEventPayloadV1, SimEventV1,
    SimFrameV1, SimReplyResultV1, SimState, SnapshotRefV1, TraceDroppedEventV1, TraceEntryV1,
    TraceFilterV1, TracePageV1, TraceSubscriptionV1,
};
#[cfg(test)]
use vitagene_render::build_field_overlays_from_render_layers;
use vitagene_render::{
    BondOverlayAvailability, CELL_PALETTE_VERSION, CellColorMode, CellVisualInput, CellVisualStyle,
    CellWallShape, FIELD_PALETTE_VERSION, FieldLegend, GLOW_PALETTE, GlowAtlasSpec, LodConfig,
    LodTier, MAX_FIELD_OVERLAY_LAYERS, PHENOTYPE_PALETTE_VERSION, RenderBond, RenderCell,
    RenderFieldLayer, Vec2, WorldRect, WorldSnapshot, bond_overlay_availability,
    compute_cell_visual, fixed_from_f32, fixed_to_f32, genome_palette_slot, glow_atlas_png,
};

use accessibility::{ACCESSIBILITY_SPIKE, FOCUS_RING, STATUS_CUES, cue_for_sim_state};
use ai_activity::AiActivityState;
use checkpoints::CheckpointsState;
use command_palette::{
    PaletteAction, PaletteContext, PaletteEntry, build_palette_entries, filter_entries,
    visual_mode_game_key, visual_mode_key,
};
use debugger_v2::DebuggerV2State;
use demo_world::WORLD_BOUNDS;
use game_modes::{ConfigField, GameMode, ScenarioId, WizardBlock, WizardNotice, WizardStep};
use genome_lab::{
    DocumentTabId, GenomeFileIo, GenomeLabTab, GenomeLabWorkspace, LabGuardRequest, LabNotice,
    StdFileIo,
};
use i18n::{Language, tr};
use interventions::InterventionsState;
use onboarding::{OnboardingBlock, OnboardingEvent, OnboardingStep};
use phenotype_view::{PhenotypeBlockModel, PhenotypeUiState};
use sim_bridge::{
    BridgeNotice, BridgeStatus, CommandOutcome, DEFAULT_FRAME_RATE_HZ, DebugReply, FrameDelivery,
    QueryReply, SPEED_PRESETS, SimBridge, V2BridgeResult, V2Reply, format_speed,
};
use timeline::TimelineState;
use ui_session::{
    BASE_LINE_HEIGHT_XS_PX, BASE_METRIC_ROW_PADDING_Y_PX, BASE_STATE_DOT_PX, EffectiveLayout,
    FocusIndicator, FocusRegion, GenomeEditorBounds, GenomeEditorWindowState, InspectorSection,
    MAX_UI_SCALE_PERCENT, MIN_UI_SCALE_PERCENT, Overlay, PanelId, UiMetrics, UiSession,
};
use world_browser::WorldBrowserState;
use world_viewport::{SelectionRef, SelectionState, SharedViewport, WorldViewport};

// Design tokens v0 (docs/06-interface-gpui.md, section 6.6) come from the
// shared UI-kit crate; keep the historical short names used by desktop views.
pub(crate) use vitagene_ui_kit::theme::{
    TOKEN_AMBER as AMBER, TOKEN_BG as BG, TOKEN_CYAN as CYAN, TOKEN_LINE as LINE,
    TOKEN_MAGENTA as MAGENTA, TOKEN_MUTED as MUTED, TOKEN_PANEL as PANEL,
    TOKEN_PANEL_ALT as PANEL_ALT, TOKEN_TEAL as TEAL, TOKEN_TEXT as TEXT,
    TOKEN_VIEWPORT_BG as VIEWPORT_BG,
};

/// Converts a 100%-scale pixel metric into rem units. The window rem size is
/// set from [`UiMetrics::rem_size_px`] in `render`, so GPUI rem helpers and
/// this converter share one scale factor.
fn scaled_rem(base_px: f32) -> gpui::Rems {
    rems(UiMetrics::rem_units(base_px))
}

/// Log a one-line bridge/viewport performance summary to stderr every N frames.
const LOG_EVERY_FRAMES: u64 = 90;
const DEFAULT_FRAME_INTERVAL_S: f32 = 1.0 / 30.0;
const MAX_SUMMARY_HISTORY: usize = 48;
const CLICK_DRAG_THRESHOLD_PX: f32 = 4.0;
const ARROW_PAN_STEP_PX: f32 = 72.0;
const FOCUS_MIN_ZOOM: f32 = 2.0;
/// Bounded UI-side retry budget for one `GetCell` snapshot query.
const MAX_CELL_QUERY_ATTEMPTS: u8 = 3;
/// Linear backoff base between retryable `GetCell` attempts.
const CELL_QUERY_RETRY_BASE_MS: u64 = 120;

/// Non-blocking notice banner auto-hidden after this long.
const GAP_BANNER_AUTO_HIDE: Duration = Duration::from_secs(5);

fn gap_banner_expired(set_at: Option<Instant>, now: Instant) -> bool {
    set_at.is_some_and(|shown_at| now.saturating_duration_since(shown_at) >= GAP_BANNER_AUTO_HIDE)
}

/// Protocol frame pipeline: previous/current render snapshots plus the
/// interpolation weight. `alpha` is forced to `1.0` on pause, step, selection,
/// epoch/branch change, frame gap and resync (docs/06 §6.5).
struct FramePipeline {
    previous_snapshot: Arc<WorldSnapshot>,
    current_snapshot: Arc<WorldSnapshot>,
    previous_frame: Option<Arc<SimFrameV1>>,
    current_frame: Option<Arc<SimFrameV1>>,
    gas_report: Option<Arc<sim_bridge::GasReport>>,
    observations: Option<Arc<sim_bridge::LocalObservations>>,
    pub(crate) seasonal_phase: Option<vitagene_scheduler::SeasonalPhase>,
    pub(crate) seasonal_toxin_raw: i64,
    gas_at_camera: bool,
    alpha: f32,
    interpolating: bool,
    alpha_started: Option<Instant>,
    interval_estimate_s: f32,
    last_frame_at: Option<Instant>,
    /// Set by resync/stale/gap notices so the next delivered frame snaps too.
    snap_next: bool,
}

impl FramePipeline {
    fn new() -> Self {
        let empty = Arc::new(WorldSnapshot::new(0));
        Self {
            previous_snapshot: Arc::clone(&empty),
            current_snapshot: empty,
            previous_frame: None,
            current_frame: None,
            gas_report: None,
            observations: None,
            seasonal_phase: None,
            seasonal_toxin_raw: 0,
            gas_at_camera: false,
            alpha: 1.0,
            interpolating: false,
            alpha_started: None,
            interval_estimate_s: DEFAULT_FRAME_INTERVAL_S,
            last_frame_at: None,
            snap_next: false,
        }
    }

    /// Snaps visual interpolation to the latest committed snapshot (`alpha = 1`).
    fn snap(&mut self) {
        self.previous_snapshot = Arc::clone(&self.current_snapshot);
        self.previous_frame = self.current_frame.clone();
        self.alpha = 1.0;
        self.interpolating = false;
        self.alpha_started = None;
    }

    /// Gap/resync reset: snap now and make the next delivered frame snap too.
    fn snap_for_resync(&mut self) {
        self.snap();
        self.snap_next = true;
    }

    /// Replaces the live `GetField` overlay layers carried by both snapshots.
    /// Frames arriving later keep the same layers (with their original tick,
    /// which the legend marks `STALE` when it differs from the frame tick)
    /// until the next `GetField` reply replaces them.
    fn set_field_layers(&mut self, layers: Vec<RenderFieldLayer>) {
        Arc::make_mut(&mut self.current_snapshot).field_layers = layers.clone();
        Arc::make_mut(&mut self.previous_snapshot).field_layers = layers;
    }

    fn accept(&mut self, frame: Arc<SimFrameV1>, gap: bool, running: bool, now: Instant) {
        self.gas_report = None;
        self.observations = None;
        self.seasonal_phase = None;
        self.seasonal_toxin_raw = 0;
        let mut snapshot = snapshot_from_sim_frame(&frame);
        let same_context = self.current_frame.as_ref().is_some_and(|previous| {
            previous.world_id == frame.world_id
                && previous.branch_id == frame.branch_id
                && previous.world_epoch == frame.world_epoch
        });
        if same_context {
            snapshot.field_layers = self.current_snapshot.field_layers.clone();
        } else {
            snapshot.field_layers.clear();
        }
        let snapshot = Arc::new(snapshot);
        let same_committed_state = self.current_frame.as_ref().is_some_and(|previous| {
            previous.tick == frame.tick && previous.revision == frame.revision
        });
        let snap_next = std::mem::take(&mut self.snap_next);
        if running && let Some(last) = self.last_frame_at {
            let dt = now.saturating_duration_since(last).as_secs_f32();
            if (0.002..0.5).contains(&dt) {
                self.interval_estimate_s += (dt - self.interval_estimate_s) * 0.2;
                self.interval_estimate_s = self.interval_estimate_s.clamp(1.0 / 240.0, 0.5);
            }
        }
        self.last_frame_at = Some(now);

        let first = self.current_frame.is_none();
        if first || !same_context {
            self.gas_at_camera = false;
            // First frame or epoch/branch/world change: drop the old history.
            self.snap_next = false;
            self.previous_frame = None;
            self.previous_snapshot = Arc::clone(&snapshot);
            self.current_frame = Some(frame);
            self.current_snapshot = snapshot;
            self.alpha = 1.0;
            self.interpolating = false;
            self.alpha_started = None;
        } else if gap || !running || snap_next || same_committed_state {
            // Frame gap / paused / step / resync / keyframe at the same
            // committed state: show the exact current frame (alpha = 1).
            self.previous_frame = self.current_frame.replace(frame);
            self.previous_snapshot = std::mem::replace(&mut self.current_snapshot, snapshot);
            self.alpha = 1.0;
            self.interpolating = false;
            self.alpha_started = None;
        } else {
            self.previous_frame = self.current_frame.replace(frame);
            self.previous_snapshot = std::mem::replace(&mut self.current_snapshot, snapshot);
            self.alpha = 0.0;
            self.interpolating = true;
            self.alpha_started = Some(now);
        }
    }

    fn advance(&mut self, now: Instant, running: bool) {
        if !running {
            self.snap();
            return;
        }
        if !self.interpolating {
            self.alpha = 1.0;
            return;
        }
        let Some(started) = self.alpha_started else {
            self.alpha = 1.0;
            self.interpolating = false;
            return;
        };
        let elapsed = now.saturating_duration_since(started).as_secs_f32();
        let interval = self.interval_estimate_s.max(1.0 / 240.0);
        let alpha = (elapsed / interval).clamp(0.0, 1.0);
        if alpha >= 1.0 {
            self.alpha = 1.0;
            self.interpolating = false;
            self.alpha_started = None;
            self.previous_snapshot = Arc::clone(&self.current_snapshot);
            self.previous_frame = self.current_frame.clone();
        } else {
            self.alpha = alpha;
        }
    }
}

fn snapshot_from_sim_frame(frame: &SimFrameV1) -> WorldSnapshot {
    let mut snapshot = WorldSnapshot::new(frame.tick);
    snapshot.cells.reserve_exact(frame.cells.len());
    for cell in &frame.cells {
        let orientation = if cell.vx_q16_16 == 0 && cell.vy_q16_16 == 0 {
            0.0
        } else {
            fixed_to_f32(cell.vy_q16_16).atan2(fixed_to_f32(cell.vx_q16_16))
        };
        snapshot.cells.push(RenderCell {
            id: cell.cell_id,
            x: cell.x_q16_16,
            y: cell.y_q16_16,
            radius: cell.radius_q16_16,
            kind: cell.kind,
            energy: cell.energy_q16_16,
            orientation_q16_16: fixed_from_f32(orientation),
            phenotype: None,
        });
    }
    snapshot.bonds.reserve_exact(frame.bonds.len());
    for bond in &frame.bonds {
        // Visual-only strength encoding derived from |strain|. SimFrameV1 v1
        // carries no force/tension field; never present this as physics.
        let strain = fixed_to_f32(bond.strain_q16_16).abs();
        let strength = (1.0 / (1.0 + strain)).clamp(0.25, 1.0);
        snapshot.bonds.push(RenderBond::from_strength(
            bond.bond_id,
            bond.cell_a_id,
            bond.cell_b_id,
            bond.kind,
            strength,
        ));
    }
    snapshot
}

fn find_cell(frame: &SimFrameV1, cell_id: u64) -> Option<&FrameCellV1> {
    frame
        .cells
        .binary_search_by_key(&cell_id, |cell| cell.cell_id)
        .ok()
        .map(|index| &frame.cells[index])
}

fn cell_bond_count(frame: &SimFrameV1, cell_id: u64) -> u32 {
    frame
        .bonds
        .iter()
        .filter(|bond| bond.cell_a_id == cell_id || bond.cell_b_id == cell_id)
        .count() as u32
}

fn frame_world_bounds(frame: &SimFrameV1) -> WorldRect {
    if frame.cells.is_empty() {
        return WORLD_BOUNDS;
    }
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for cell in &frame.cells {
        let x = fixed_to_f32(cell.x_q16_16);
        let y = fixed_to_f32(cell.y_q16_16);
        let radius = fixed_to_f32(cell.radius_q16_16).max(0.0);
        min_x = min_x.min(x - radius);
        min_y = min_y.min(y - radius);
        max_x = max_x.max(x + radius);
        max_y = max_y.max(y + radius);
    }
    if ![min_x, min_y, max_x, max_y].iter().all(|v| v.is_finite()) {
        return WORLD_BOUNDS;
    }
    let pad_x = ((max_x - min_x) * 0.05).max(1.0);
    let pad_y = ((max_y - min_y) * 0.05).max(1.0);
    WorldRect::new(min_x - pad_x, min_y - pad_y, max_x + pad_x, max_y + pad_y)
}

/// Values copied out of shared state for one UI frame.
struct Hud {
    status: BridgeStatus,
    alpha: f32,
    zoom: f32,
    center: Vec2,
    view_w: f32,
    view_h: f32,
    visible: usize,
    has_frame: bool,
    total_cells: usize,
    total_bonds: usize,
    near: usize,
    mid: usize,
    far: usize,
    hover: Option<u64>,
    selected: Option<SelectedView>,
    gap_banner: Option<String>,
    color_mode: CellColorMode,
    selected_visual: Option<CellVisualStyle>,
    selected_phenotype: Option<PhenotypeBlockModel>,
    phenotype_table_mapped: usize,
    phenotype_table_error: Option<String>,
    field_overlay: FieldOverlayHud,
    bond_overlay: BondOverlayHud,
}

/// Committed `GetCell` details cached for the selected cell, bound to one
/// snapshot reference and correlated by request id.
#[derive(Debug, Clone)]
struct CachedCellDetails {
    snapshot: SnapshotRefV1,
    details: CellDetailsV1,
}

/// UI-side correlation state for one in-flight `GetCell` query.
#[derive(Debug, Clone)]
struct PendingCellQuery {
    request_id: u128,
    cell_id: u64,
    snapshot: SnapshotRefV1,
    attempt: u8,
}

/// Scheduled retry for a retryable `GetCell` failure on one snapshot key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CellQueryRetry {
    key: (u64, u64, u64),
    next_attempt: u8,
    not_before: Instant,
}

#[derive(Clone)]
struct SelectedDetails {
    snapshot: SnapshotRefV1,
    details: CellDetailsV1,
    matches_current: bool,
}

/// Live Debugger trace settings (docs/13 §13.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum TraceMode {
    #[default]
    Off,
    Summary,
    Instructions,
    StateChanges,
    Full,
}

impl TraceMode {
    const ALL: [TraceMode; 5] = [
        TraceMode::Off,
        TraceMode::Summary,
        TraceMode::Instructions,
        TraceMode::StateChanges,
        TraceMode::Full,
    ];

    const fn label_key(self) -> &'static str {
        match self {
            TraceMode::Off => "debugger.trace_mode.off",
            TraceMode::Summary => "debugger.trace_mode.summary",
            TraceMode::Instructions => "debugger.trace_mode.instructions",
            TraceMode::StateChanges => "debugger.trace_mode.state_changes",
            TraceMode::Full => "debugger.trace_mode.full",
        }
    }

    /// TraceFilterV1 for the selected cell and mode; `None` for Off (no
    /// subscription, scheduler keeps `trace_capacity = 0`).
    fn filter(self, cell_id: u64) -> Option<TraceFilterV1> {
        match self {
            TraceMode::Off => None,
            TraceMode::Summary | TraceMode::Instructions => Some(TraceFilterV1 {
                cell_ids: vec![cell_id],
                gene_ids: Vec::new(),
                opcode_mask: None,
                only_faults: false,
                include_registers: false,
                include_memory_writes: false,
                include_intents: false,
            }),
            TraceMode::StateChanges => Some(TraceFilterV1 {
                cell_ids: vec![cell_id],
                gene_ids: Vec::new(),
                opcode_mask: None,
                only_faults: false,
                include_registers: true,
                include_memory_writes: true,
                include_intents: false,
            }),
            TraceMode::Full => Some(TraceFilterV1 {
                cell_ids: vec![cell_id],
                gene_ids: Vec::new(),
                opcode_mask: None,
                only_faults: false,
                include_registers: true,
                include_memory_writes: true,
                include_intents: true,
            }),
        }
    }
}

/// Only an explicit import can turn a matching read reply into a new tab.
struct PendingGenomeImport {
    request_id: u128,
    cell_id: u64,
    genome: GenomeRefV1,
}

/// Read-only Genome Viewer state (GetGenome + DisassembleGenome).
#[derive(Debug, Clone, Default)]
struct GenomeViewerState {
    genome: Option<GenomeRefV1>,
    bytes_len: Option<usize>,
    bytes_preview: String,
    raw_bytes: Option<Vec<u8>>,
    instructions: Vec<DisassemblyInstructionV1>,
    pending_genome_request: Option<u128>,
    pending_disassembly_request: Option<u128>,
    last_error: Option<String>,
}

/// Breakpoint row tracked from `SetBreakpoint`/`RemoveBreakpoint` replies.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BreakpointView {
    id: BreakpointId,
    spec: BreakpointSpecV1,
    enabled: bool,
}

/// Correlated debugger command awaiting its reply.
#[derive(Debug, Clone)]
enum PendingDebugAction {
    SubscribeTrace {
        cell_id: u64,
        mode: TraceMode,
    },
    UnsubscribeTrace,
    AddBreakpoint {
        spec: BreakpointSpecV1,
        enabled: bool,
    },
    RemoveBreakpoint {
        breakpoint_id: BreakpointId,
    },
}

impl PendingDebugAction {
    fn label(&self) -> &'static str {
        match self {
            PendingDebugAction::SubscribeTrace { .. } => "SubscribeTrace",
            PendingDebugAction::UnsubscribeTrace => "UnsubscribeTrace",
            PendingDebugAction::AddBreakpoint { .. } => "SetBreakpoint",
            PendingDebugAction::RemoveBreakpoint { .. } => "RemoveBreakpoint",
        }
    }
}

/// Live Debugger state: trace entries, breakpoints and honest gaps.
#[derive(Debug, Clone)]
struct LiveDebuggerState {
    mode: TraceMode,
    subscription: Option<TraceSubscriptionV1>,
    subscription_cell: Option<u64>,
    entries: Vec<TraceEntryV1>,
    dropped_count: u64,
    page_request: Option<u128>,
    pages_in_refresh: u8,
    next_cursor: Option<Vec<u8>>,
    pending_debug: Vec<(u128, PendingDebugAction)>,
    breakpoints: Vec<BreakpointView>,
    last_breakpoint_hit: Option<BreakpointHitEventV1>,
    last_trace_dropped: Option<TraceDroppedEventV1>,
    last_error: Option<String>,
}

impl Default for LiveDebuggerState {
    fn default() -> Self {
        Self {
            mode: TraceMode::Off,
            subscription: None,
            subscription_cell: None,
            entries: Vec::new(),
            dropped_count: 0,
            page_request: None,
            pages_in_refresh: 0,
            next_cursor: None,
            pending_debug: Vec::new(),
            breakpoints: Vec::new(),
            last_breakpoint_hit: None,
            last_trace_dropped: None,
            last_error: None,
        }
    }
}

/// Honest v1 debugger gaps (`docs/13-debugger-contract.md` §13.13).
/// Entries are catalog keys so the inspector row is localized at render time.
const DEBUGGER_UNAVAILABLE_ROWS: &[(&str, &str)] = &[
    ("debugger.unavailable.getcellvm", "debugger.unavailable.v1"),
    ("debugger.unavailable.sensors", "debugger.unavailable.v1"),
    (
        "debugger.unavailable.action_resolution",
        "debugger.unavailable.v1",
    ),
    ("debugger.unavailable.regulation", "debugger.unavailable.v1"),
    (
        "debugger.unavailable.extra_fields",
        "debugger.unavailable.v1",
    ),
];

const MAX_GENOME_PREVIEW_BYTES: usize = 96;
const MAX_GENOME_INSTRUCTIONS_SHOWN: usize = 96;
const MAX_TRACE_ENTRIES_SHOWN: usize = 64;
/// Metric rows rendered by the selection details section.
const SELECTION_METRIC_ROWS: usize = 6;
/// Detail rows rendered by the GetCell section (query + seven fields).
const GETCELL_DETAIL_FIELDS: usize = 8;
/// Metric rows rendered by the static v1 unavailable block.
const INSPECTOR_UNAVAILABLE_ROWS: usize = 4;
const MAX_TRACE_PAGES_PER_REFRESH: u8 = 4;
const TRACE_PAGE_LIMIT: u32 = 256;

/// Byte-exact hex preview (raw bytes are never rounded through a string).
fn genome_preview_hex(bytes: &[u8], max_bytes: usize) -> String {
    let shown = bytes.len().min(max_bytes);
    let mut out = String::with_capacity(shown * 3);
    for (index, byte) in bytes[..shown].iter().enumerate() {
        if index > 0 {
            out.push(' ');
        }
        out.push_str(&format!("{byte:02X}"));
    }
    if bytes.len() > shown {
        out.push_str(" …");
    }
    out
}

#[cfg_attr(not(test), allow(dead_code))]
fn format_breakpoint_spec(spec: &BreakpointSpecV1) -> String {
    format_breakpoint_spec_localized(Language::En, spec)
}

fn format_breakpoint_spec_localized(lang: Language, spec: &BreakpointSpecV1) -> String {
    match spec {
        BreakpointSpecV1::GeneEntry {
            cell_id,
            gene_index,
        } => tr_fmt(
            lang,
            "debugger.bp.gene_entry",
            &[&cell_id.to_string(), &gene_index.to_string()],
        ),
        BreakpointSpecV1::Ip { cell_id, ip } => tr_fmt(
            lang,
            "debugger.bp.ip",
            &[&cell_id.to_string(), &ip.to_string()],
        ),
        BreakpointSpecV1::Opcode { cell_id, opcode } => tr_fmt(
            lang,
            "debugger.bp.opcode",
            &[&cell_id.to_string(), &opcode.to_string()],
        ),
        BreakpointSpecV1::RegisterChange {
            cell_id,
            register_index,
        } => tr_fmt(
            lang,
            "debugger.bp.register",
            &[&cell_id.to_string(), &register_index.to_string()],
        ),
        BreakpointSpecV1::Fault { cell_id } => {
            tr_fmt(lang, "debugger.bp.fault", &[&cell_id.to_string()])
        }
        BreakpointSpecV1::IntentFormed { cell_id } => {
            tr_fmt(lang, "debugger.bp.intent", &[&cell_id.to_string()])
        }
        BreakpointSpecV1::DivisionOrDeath { cell_id } => {
            tr_fmt(lang, "debugger.bp.division", &[&cell_id.to_string()])
        }
        BreakpointSpecV1::MemoryWrite { cell_id, address } => tr_fmt(
            lang,
            "debugger.bp.memory_write",
            &[&cell_id.to_string(), &address.to_string()],
        ),
    }
}

/// Builds the default breakpoint spec for one of the 7 v1 kinds.
fn breakpoint_spec_for_kind(kind: BreakpointSpecKindV1, cell_id: u64) -> BreakpointSpecV1 {
    match kind {
        BreakpointSpecKindV1::GeneEntry => BreakpointSpecV1::GeneEntry {
            cell_id,
            gene_index: 0,
        },
        BreakpointSpecKindV1::Ip => BreakpointSpecV1::Ip { cell_id, ip: 0 },
        BreakpointSpecKindV1::Opcode => BreakpointSpecV1::Opcode { cell_id, opcode: 0 },
        BreakpointSpecKindV1::RegisterChange => BreakpointSpecV1::RegisterChange {
            cell_id,
            register_index: 0,
        },
        BreakpointSpecKindV1::Fault => BreakpointSpecV1::Fault { cell_id },
        BreakpointSpecKindV1::IntentFormed => BreakpointSpecV1::IntentFormed { cell_id },
        BreakpointSpecKindV1::DivisionOrDeath => BreakpointSpecV1::DivisionOrDeath { cell_id },
        BreakpointSpecKindV1::MemoryWrite => BreakpointSpecV1::MemoryWrite {
            cell_id,
            address: 0,
        },
    }
}

/// Non-color status cue: glyph + text + border style accompany color.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StateVisual {
    label: String,
    glyph: &'static str,
    color: u32,
    dashed: bool,
}

/// Source badge visual; synthetic fallback is dashed and explicitly labelled.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SourceVisual {
    glyph: &'static str,
    text: String,
    color: u32,
    border: u32,
    bg: u32,
    dashed: bool,
}

/// Selection/liveness cue with glyph, label and border style in addition to color.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SelectionVisual {
    glyph: &'static str,
    label: String,
    color: u32,
    dashed: bool,
}

struct SelectedView {
    state: SelectionState,
    /// Cell data displayed by the inspector: live frame data while the cell is
    /// present in the current committed frame, last known snapshot otherwise.
    cell: FrameCellV1,
    bond_count: u32,
    stale: bool,
    current_present: bool,
    current_tick: Option<u64>,
    current_revision: Option<u64>,
    view_tier: Option<LodTier>,
    view_visible: bool,
    details: Option<SelectedDetails>,
    query_note: String,
    query_error: Option<String>,
}

/// Honest field-overlay legend state shown in the inspector/viewport HUD.
#[derive(Debug, Clone, PartialEq)]
struct FieldOverlayHud {
    available: bool,
    status: String,
    legends: Vec<FieldLegend>,
    unavailable: Vec<String>,
    skipped_due_to_limit: usize,
    max_layers: usize,
    source_note: String,
}

/// Honest bond/signal/transport availability state for the inspector.
#[derive(Debug, Clone, PartialEq)]
struct BondOverlayHud {
    bond_count: usize,
    availability: BondOverlayAvailability,
    strain_note: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SummarySample {
    tick: u64,
    cell_count: u32,
    bond_count: u32,
    field_tile_count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragMode {
    Click,
    Pan,
}

#[derive(Clone, Copy)]
struct DragState {
    last: Vec2,
    total_moved: f32,
    mode: DragMode,
    button: MouseButton,
    moved: bool,
    space_pan: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelDragKind {
    Inspector,
    Timeline,
}

#[derive(Debug, Clone, Copy)]
struct PanelDragState {
    kind: PanelDragKind,
    start_x: f32,
    start_y: f32,
    start_inspector_width: f32,
    start_timeline_height: f32,
}

#[derive(Default)]
struct PerfStats {
    timings: frame_timings::FrameTimings,
    frame_ema_ms: f32,
    fps: f32,
    /// Viewport prepaint + paint CPU time from the last painted frame.
    viewport_cpu_ms: f32,
    /// `[build, grid, bonds, cells]` diagnostics from the last painted frame.
    breakdown_ms: [f32; 4],
    /// Total rendered animation frames.
    frames: u64,
}

/// Compatibility alias used by the existing desktop tests and helpers. The
/// single process-wide runtime entity is also the root view of the main
/// window (`DesktopRuntime`); the detached Genome Editor window observes it.
pub(crate) type VitageneDesktop = DesktopRuntime;

/// Process-wide typed global holding a strong reference to the shared
/// desktop runtime. Closing the main window therefore cannot drop the
/// `SimBridge`/draft/session while the process (or the detached editor) lives.
pub(crate) struct DesktopRuntimeGlobal(#[allow(dead_code)] pub(crate) Entity<DesktopRuntime>);

impl Global for DesktopRuntimeGlobal {}

/// Modal close prompt kind shown by the window that is being closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClosePromptKind {
    UnsavedDraft,
    ApplyInFlight,
    World,
    PreparingSave,
    Saving,
}

/// Per-window Genome Editor view state (tab/cursor/selection/scroll). It is
/// transferred between the overlay and the detached window on detach/reattach.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GenomeEditorViewState {
    pub(crate) tab: GenomeLabTab,
    pub(crate) document_tab_id: Option<DocumentTabId>,
    pub(crate) cursor: usize,
    pub(crate) selection: Option<(usize, usize)>,
    pub(crate) scroll_offset: f32,
}

impl Default for GenomeEditorViewState {
    fn default() -> Self {
        Self {
            tab: GenomeLabTab::Editor,
            document_tab_id: None,
            cursor: 0,
            selection: None,
            scroll_offset: 0.0,
        }
    }
}

/// Single detached panel slot (v1: Genome Editor). One instance per runtime.
#[derive(Debug, Clone)]
pub(crate) struct DetachedPanelSlot {
    pub(crate) opening: bool,
    pub(crate) window_id: Option<WindowId>,
    pub(crate) handle: Option<AnyWindowHandle>,
    pub(crate) bounds: Option<GenomeEditorBounds>,
    pub(crate) active_tab: GenomeLabTab,
    pub(crate) view_state: GenomeEditorViewState,
}

impl Default for DetachedPanelSlot {
    fn default() -> Self {
        Self {
            opening: false,
            window_id: None,
            handle: None,
            bounds: None,
            active_tab: GenomeLabTab::Editor,
            view_state: GenomeEditorViewState::default(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct DetachedPanels {
    pub(crate) genome_editor: DetachedPanelSlot,
}

/// Captured promoter-slider track bounds (window coordinates).
pub(crate) type LineageSliderBoundsCell = Rc<RefCell<Option<(f32, f32, f32, f32)>>>;
/// Captured energy-chart plot bounds (window coordinates).
pub(crate) type LineageChartBoundsCell = Rc<RefCell<Option<(f32, f32, f32, f32)>>>;

struct DesktopRuntime {
    bridge: SimBridge,
    focus_handle: gpui::FocusHandle,
    shared: Rc<RefCell<SharedViewport>>,
    atlas_image: Arc<Image>,
    frames: FramePipeline,
    summary_history: VecDeque<SummarySample>,
    drag: Option<DragState>,
    space_down: bool,
    space_toggle_armed: bool,
    space_dragging: bool,
    last_animation_at: Option<Instant>,
    /// GPUI queues callbacks on individual windows, even across minimization.
    pending_main_frame: Option<WindowId>,
    pending_editor_frame: Option<WindowId>,
    poll_requested: bool,
    stats: PerfStats,
    gap_banner: Option<String>,
    gap_banner_at: Option<Instant>,
    gap_banner_label: &'static str,
    cell_details: Option<CachedCellDetails>,
    pending_cell_query: Option<PendingCellQuery>,
    pending_cell_query_retry: Option<CellQueryRetry>,
    cell_query_attempt: u8,
    last_cell_query_snapshot: Option<(u64, u64, u64)>,
    last_cell_query_error: Option<SimErrorV1>,
    pending_fit: Option<WorldRect>,
    genome_view: GenomeViewerState,
    live_debugger: LiveDebuggerState,
    /// Protocol v2.1 debugger state (`GetCellVm` + `GetTraceV2`, VIT-116).
    debugger_v2: DebuggerV2State,
    live_reads: shell::LiveReads,
    field_layers: FieldLayerState,
    /// Local Genome Lab document workspace (VIT-130/VIT-70): multi-tab draft
    /// editor, validation, compare, VM-only sandbox and safe apply dialog.
    /// Never sent to the world.
    genome_lab: GenomeLabWorkspace,
    #[allow(dead_code)]
    library: genome_lab::ReferenceLibrary,
    /// Local file I/O seam for `.asm`/`.vgen` document workflows.
    lab_file_io: Rc<dyn GenomeFileIo>,
    /// Last document/file status notice (root-level, non-color glyph + text).
    lab_notice: Option<LabNotice>,
    /// Pending in-window dirty guard (tab close: Cancel/Discard/Save).
    lab_guard: Option<LabGuardRequest>,
    /// Shared file menu and validation details, including keyboard selection.
    lab_popup: genome_lab_ui::LabPopup,
    /// Reveal the active document without moving the mode or window controls.
    lab_tab_scroll: gpui::ScrollHandle,
    /// Explicit import, separate from background selection/trace reads.
    lab_pending_cell_import: Option<PendingGenomeImport>,
    /// Tab to close after a successful Save As invoked from the dirty guard.
    lab_pending_close_after_save: Option<DocumentTabId>,
    /// Editor viewport, live diagnostics, Problems, Find/Replace, outline and
    /// power-tools integration (VIT-136); never sent to the world.
    lab_editor: genome_lab_ui::LabEditorState,
    /// Explicit, UI-local cell colour mode (never persisted in the world).
    color_mode: CellColorMode,
    /// Derived visual phenotype table/selected DTO state (VIT-84, UI-local).
    phenotype_ui: PhenotypeUiState,
    /// UI-local session state: language, layout, onboarding, wizard, palette,
    /// focus model and visual preferences (never sent to the world).
    ui: UiSession,
    /// Local UI-session file destination (`None` in tests / unsupported OS).
    session_path: Option<PathBuf>,
    /// Last canonical snapshot written to `session_path`, used to avoid
    /// redundant writes while the UI is unchanged.
    last_persisted_ui: (Box<UiSession>, String),
    /// Effective adaptive layout computed for the last rendered workspace.
    last_effective: EffectiveLayout,
    palette_scroll: gpui::ScrollHandle,
    /// Active drag on an inspector/timeline resize handle.
    panel_drag: Option<PanelDragState>,
    /// Checkpoints / Timeline panel state (VIT-80).
    checkpoints: CheckpointsState,
    world_saving: world_saving::WorldSaving,
    /// Timeline / Analytics / Milestones / Event Log state (VIT-69).
    timeline: TimelineState,
    /// World Browser / branches / Lineage Explorer & Species state (VIT-71).
    world_browser: WorldBrowserState,
    /// Standalone Leaderboard / Hall of Fame panel + v2 query correlation
    /// (VIT-142).
    leaderboard: leaderboard_ui::LeaderboardDesktopState,
    /// Cell lineage explorer screen state (VIT-258…VIT-262). Read-only,
    /// UI-local selection and correlated protocol v2.4 requests.
    lineage: lineage_explorer::LineageScreenState,
    /// Active map pan drag (window coordinates of the last pointer position).
    lineage_pan_drag: Option<(f32, f32)>,
    /// Captured map viewport dimensions from the last map canvas prepaint.
    lineage_map_viewport: Rc<RefCell<(f32, f32)>>,
    /// Captured promoter slider track bounds (window coordinates).
    lineage_slider_bounds: LineageSliderBoundsCell,
    /// Captured energy chart plot bounds (window coordinates).
    lineage_chart_bounds: LineageChartBoundsCell,
    /// True while dragging the promoter energy slider.
    lineage_slider_drag: bool,
    /// Expanded CareerCounters biography rows in the lineage passport.
    lineage_career_expanded: std::collections::BTreeMap<u64, bool>,
    /// Persistent journal list scroll handle (preserved across mode switches).
    lineage_journal_scroll: gpui::ScrollHandle,
    lineage_scrolls: lineage_explorer_ui::LineageScrollHandles,
    /// AI Activity / Interventions panel state (VIT-65 desktop flow).
    interventions: InterventionsState,
    /// AI Activity & provenance read-only panel + approvals/revocation state (VIT-73).
    ai_activity: AiActivityState,
    /// Ephemeral LAN controls and the last observed execution window.
    nexus: nexus_ui::Nexus,
    /// Correlated in-flight Genome Lab safe-apply v2 operation.
    genome_lab_apply_pending: Option<PendingLabApply>,
    /// Desktop scenario catalog resolved through the shared asset resolver.
    scenario_catalog: scenario_catalog::ScenarioCatalog,
    workshop: workshop::Workshop,
    /// Real `GetCapabilities` reply from the attached host (when available).
    host_capabilities: Option<vitagene_protocol::sim::CapabilitiesV1>,
    /// Correlation id of the in-flight `GetCapabilities` query.
    capabilities_request: Option<u128>,
    /// Honest error detail when `GetCapabilities` could not be obtained.
    capabilities_error: Option<String>,
    /// Background new-world launch in flight (old bridge stays active).
    pending_world_launch: Option<scenario_launch::PendingWorldLaunch>,
    /// Last failed launch detail (validation, catalog, background host error).
    world_launch_error: Option<String>,
    /// UI-local navigation state (VIT-120): minimap density, jump/follow
    /// target and transient navigation notices.
    navigation: NavigationState,
    /// UI-local transient viewport controls popover state (VIT-193); never
    /// persisted to the session or world.
    viewport_controls_open: bool,
    /// One-shot guard so the outside click that dismisses the controls
    /// popover returns focus to its trigger instead of the viewport canvas.
    viewport_controls_dismissed_pointer: bool,
    /// Focus handle of the popover's Open GUIDE button (UI-local).
    viewport_controls_guide_focus: Option<FocusHandle>,
    /// Currently hovered left-rail action for the right-side tooltip (VIT-194).
    /// UI-local and never persisted to the session or world.
    rail_tooltip_hovered: Option<&'static str>,
    /// Detached Genome Editor window slot and lifecycle state (VIT-134).
    detached: DetachedPanels,
    /// Main window handle (if open); the runtime outlives it via the global.
    main_window: Option<AnyWindowHandle>,
    main_window_open: bool,
    main_window_opening: bool,
    main_window_visible: bool,
    /// In-window close prompt state for the main window.
    pending_close_prompt: Option<ClosePromptKind>,
    close_allow: bool,
    /// Focus handle of the currently rendered Genome Lab surface (overlay or
    /// detached editor window); buttons route focus there.
    lab_focus: Option<FocusHandle>,
    /// Main overlay per-window view state preserved across detach/reattach.
    genome_lab_scroll_offset: f32,
    genome_lab_selection: Option<(usize, usize)>,
    /// Honest banner error for detached-window open failures.
    genome_editor_error: Option<String>,
    /// Startup restore request driven by `UiSession::genome_editor_detached`.
    restore_detached_on_first_render: bool,
    /// Subscription kept alive for `App::on_window_closed`.
    #[allow(dead_code)]
    window_closed_subscription: Option<Subscription>,
    /// Subscription kept alive for `App::on_app_quit` session flush.
    #[allow(dead_code)]
    app_quit_subscription: Option<Subscription>,
    /// Pending reattach after a closed main window is reopened.
    pending_reattach_after_main_open: Option<(GenomeEditorViewState, Option<WindowId>)>,
    /// Replaced together with the main window, which may outlive one editor.
    main_visibility_subscription: Option<Subscription>,
    /// Stable per-runtime focus handles for AccessKit controls (VIT-118).
    a11y_focus: Rc<RefCell<a11y_ui::A11yFocusRegistry>>,
    /// Focus handle to restore when the active overlay closes.
    overlay_return_focus: Option<FocusHandle>,
    /// Overlay value observed by the last render pass (focus capture/restore).
    last_rendered_overlay: Overlay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LabApplyOperation {
    Propose,
    Approve,
    Execute,
    ProposalMeta,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PendingLabApply {
    request_id: u128,
    operation: LabApplyOperation,
}

mod shell;
#[allow(unused_imports)]
pub(crate) use shell::*;

fn main() {
    #[cfg(target_os = "linux")]
    if !["WAYLAND_DISPLAY", "DISPLAY"]
        .iter()
        .any(|key| std::env::var_os(key).is_some_and(|s| !s.is_empty()))
    {
        eprintln!(
            "Vitagene требует графический сеанс Wayland или X11. Проверьте WAYLAND_DISPLAY и DISPLAY."
        );
        std::process::exit(1);
    }
    let mut args = std::env::args_os().skip(1);
    let copy = if args.any(|arg| arg == "--open-copy") {
        let Some(path) = args.next() else {
            eprintln!("Для --open-copy нужен путь к файлу .vgs");
            std::process::exit(2);
        };
        let sim = scenario_launch::read_copy(std::path::Path::new(&path)).unwrap_or_else(|error| {
            eprintln!("Не удалось открыть копию мира: {error}");
            std::process::exit(1);
        });
        eprintln!(
            "[vitagene-desktop] copy tick={} ruleset={} cells={} hash={} start_paused=true",
            sim.tick().get(),
            sim.config().ruleset as u32,
            sim.cells().len(),
            sim.state_hash_hex()
        );
        Some(
            vitagene_scheduler::SimHost::spawn(sim).unwrap_or_else(|error| {
                eprintln!("Не удалось запустить копию мира: {}", error.detail);
                std::process::exit(1);
            }),
        )
    } else {
        None
    };
    vitagene_mcp::desktop::DesktopLink::enable();
    application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            vitagene_ui_kit::init(cx);
            let options = DesktopRuntime::main_window_options(cx);
            let opening = cx.open_window(options, move |window, cx| {
                cx.new(|cx| DesktopRuntime::new(window, cx, copy))
            });
            cx.spawn(async move |_| {
                if let Err(error) = opening.await {
                    eprintln!("Не удалось открыть главное окно Vitagene: {error:#}");
                    std::process::exit(1);
                }
            })
            .detach();
            cx.activate(true);
        });
}

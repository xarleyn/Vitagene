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
mod accessibility;
#[cfg_attr(not(test), allow(dead_code))]
mod ai_activity;
#[cfg(test)]
mod ai_activity_tests;
#[cfg_attr(not(test), allow(dead_code))]
mod ai_activity_ui;
#[cfg(test)]
mod checkpoint_tests;
mod checkpoints;
mod checkpoints_ui;
#[cfg_attr(not(test), allow(dead_code))]
mod command_palette;
#[cfg_attr(not(test), allow(dead_code))]
mod debugger_v2;
#[cfg(test)]
mod debugger_v2_tests;
#[cfg_attr(not(test), allow(dead_code))]
mod debugger_v2_ui;
mod demo_world;
#[cfg(test)]
mod desktop_tests;
mod ecology;
mod field_layers;
#[cfg_attr(not(test), allow(dead_code))]
mod game_modes;
#[cfg(test)]
mod game_ux_tests;
#[cfg_attr(not(test), allow(dead_code))]
mod genome_lab;
#[cfg(test)]
mod genome_lab_tests;
mod genome_lab_ui;
#[cfg_attr(not(test), allow(dead_code))]
mod i18n;
#[cfg(test)]
mod intervention_tests;
#[cfg_attr(not(test), allow(dead_code))]
mod interventions;
#[cfg_attr(not(test), allow(dead_code))]
mod interventions_ui;
#[cfg_attr(not(test), allow(dead_code))]
mod onboarding;
mod sim_bridge;
mod timeline;
#[cfg(test)]
mod timeline_tests;
mod timeline_ui;
#[cfg_attr(not(test), allow(dead_code))]
mod ui_session;
#[cfg(test)]
mod ui_session_tests;
mod world_browser;
#[cfg(test)]
mod world_browser_tests;
mod world_browser_ui;
mod world_viewport;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext, Bounds, ClickEvent, Context, CursorStyle, Div, FontWeight, Image,
    ImageFormat, KeyDownEvent, KeyUpEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PinchEvent, Pixels, Point, QuitMode, Render, ScrollDelta, ScrollEvent,
    SharedString, Stateful, Window, WindowBounds, WindowOptions, div, prelude::*, px, relative,
    rems, rgb, rgba, size,
};
use gpui_platform::application;
use vitagene_protocol::sim::{
    BreakpointHitEventV1, BreakpointId, BreakpointSpecKindV1, BreakpointSpecV1, CellDetailsV1,
    DisassemblyInstructionV1, FrameCellV1, GenomeRefV1, GenomeResultV1,
    SIM_DEFAULT_TRACE_RING_CAPACITY, SimErrorCode, SimErrorV1, SimEventPayloadV1, SimEventV1,
    SimFrameV1, SimReplyResultV1, SimState, SnapshotRefV1, TraceDroppedEventV1, TraceEntryV1,
    TraceFilterV1, TracePageV1, TraceSubscriptionV1,
};
use vitagene_render::{
    BondOverlayAvailability, CELL_PALETTE_VERSION, CellColorMode, CellLifecycleStatus,
    CellVisualInput, CellVisualStyle, FIELD_PALETTE_VERSION, FieldLegend, GLOW_PALETTE,
    GlowAtlasSpec, LodConfig, LodTier, MAX_FIELD_OVERLAY_LAYERS, RenderBond, RenderCell,
    RenderFieldLayer, Vec2, WorldRect, WorldSnapshot, bond_overlay_availability,
    build_field_overlays_from_render_layers, compute_cell_visual, fixed_to_f32,
    genome_palette_slot, glow_atlas_png,
};
use vitagene_scheduler::DESKTOP_LIVING_WORLD_CELLS;

use field_layers::{
    FIELD_LAYER_CHANNELS, FIELD_QUERY_PAGE_LIMIT, FieldLayerState, FieldRequestKey,
    field_tile_range_for_world, render_field_layer_from_tiles,
};

use accessibility::{ACCESSIBILITY_SPIKE, FOCUS_RING, STATUS_CUES, cue_for_sim_state};
use ai_activity::AiActivityState;
use checkpoints::CheckpointsState;
use command_palette::{
    PaletteAction, PaletteContext, PaletteEntry, build_palette_entries, filter_entries,
    visual_mode_key,
};
use debugger_v2::DebuggerV2State;
use demo_world::WORLD_BOUNDS;
use game_modes::{ConfigField, GameMode, ScenarioId, WizardBlock, WizardNotice, WizardStep};
use genome_lab::GenomeLabState;
use i18n::{Language, tr};
use interventions::InterventionsState;
use sim_bridge::{
    BridgeNotice, BridgeStatus, CommandOutcome, DEFAULT_FRAME_RATE_HZ, DebugReply, FrameDelivery,
    QueryReply, SPEED_PRESETS, SimBridge, V2BridgeResult, V2Reply, format_speed,
};
use timeline::TimelineState;
use ui_session::{
    BASE_ENERGY_BAR_PX, BASE_LINE_HEIGHT_XS_PX, BASE_METRIC_ROW_PADDING_Y_PX, BASE_STATE_DOT_PX,
    EffectiveLayout, FocusIndicator, FocusRegion, InspectorSection, MAX_UI_SCALE_PERCENT,
    MIN_UI_SCALE_PERCENT, Overlay, PanelId, UiMetrics, UiSession,
};
use world_browser::WorldBrowserState;
use world_viewport::{SelectionRef, SelectionState, SharedViewport, WorldViewport};

// Design tokens (docs/06-interface-gpui.md, section 6.6).
const BG: u32 = 0x05090F;
const PANEL: u32 = 0x060C14;
const PANEL_ALT: u32 = 0x070E17;
const LINE: u32 = 0x183042;
const CYAN: u32 = 0x4DE8FF;
const TEAL: u32 = 0x2AE6B4;
const AMBER: u32 = 0xFFC857;
const TEXT: u32 = 0xD7F3FF;
const MUTED: u32 = 0x6C8CA3;
const VIEWPORT_BG: u32 = 0x03070D;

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
/// Minimum committed-tick distance between background `GetCell` refreshes for
/// a live selection while the world is running (30 ticks ≈ 0.5 s at 60 Hz).
/// Paused/step frames still fetch the exact snapshot.
const CELL_DETAILS_REFRESH_TICKS: u64 = 30;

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
        snapshot.cells.push(RenderCell {
            id: cell.cell_id,
            x: cell.x_q16_16,
            y: cell.y_q16_16,
            radius: cell.radius_q16_16,
            kind: cell.kind,
            energy: cell.energy_q16_16,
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

    fn label(self) -> &'static str {
        match self {
            TraceMode::Off => "OFF",
            TraceMode::Summary => "SUMMARY",
            TraceMode::Instructions => "INSTRUCTIONS",
            TraceMode::StateChanges => "STATE CHANGES",
            TraceMode::Full => "FULL",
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
const DEBUGGER_UNAVAILABLE_ROWS: &[(&str, &str)] = &[
    (
        "GetCellVm · registers/memory/flags/IP/fuel/faults",
        "Unavailable in v1",
    ),
    ("Sensors · Observer / Cell Perspective", "Unavailable in v1"),
    (
        "ActionResolution · intents success/reason/reserves",
        "Unavailable in v1",
    ),
    (
        "Regulation Inspector · promoter/epigenome state",
        "Unavailable in v1",
    ),
    (
        "ip_after / budget_before·after / hit count",
        "Unavailable in v1",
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

fn format_breakpoint_spec(spec: &BreakpointSpecV1) -> String {
    match spec {
        BreakpointSpecV1::GeneEntry {
            cell_id,
            gene_index,
        } => {
            format!("GeneEntry cell {cell_id} gene {gene_index}")
        }
        BreakpointSpecV1::Ip { cell_id, ip } => format!("Ip cell {cell_id} ip {ip}"),
        BreakpointSpecV1::Opcode { cell_id, opcode } => {
            format!("Opcode cell {cell_id} opcode {opcode}")
        }
        BreakpointSpecV1::RegisterChange {
            cell_id,
            register_index,
        } => format!("RegisterChange cell {cell_id} R{register_index}"),
        BreakpointSpecV1::Fault { cell_id } => format!("Fault cell {cell_id}"),
        BreakpointSpecV1::IntentFormed { cell_id } => format!("IntentFormed cell {cell_id}"),
        BreakpointSpecV1::DivisionOrDeath { cell_id } => {
            format!("DivisionOrDeath cell {cell_id}")
        }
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
    }
}

/// Non-color status cue: glyph + text + border style accompany color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StateVisual {
    label: &'static str,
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SelectionVisual {
    glyph: &'static str,
    label: &'static str,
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
    strain_note: &'static str,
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
    frame_ema_ms: f32,
    fps: f32,
    /// Viewport prepaint + paint CPU time from the last painted frame.
    viewport_cpu_ms: f32,
    /// `[build, grid, bonds, cells]` diagnostics from the last painted frame.
    breakdown_ms: [f32; 4],
    /// Total rendered animation frames.
    frames: u64,
}

struct VitageneDesktop {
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
    frame_scheduled: bool,
    poll_requested: bool,
    stats: PerfStats,
    gap_banner: Option<String>,
    gap_banner_at: Option<Instant>,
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
    field_layers: FieldLayerState,
    /// Local Genome Lab state (VIT-70): draft editor, validation, compare,
    /// VM-only sandbox and safe apply dialog. Never sent to the world.
    genome_lab: GenomeLabState,
    library: genome_lab::ReferenceLibrary,
    /// Explicit, UI-local cell colour mode (never persisted in the world).
    color_mode: CellColorMode,
    /// UI-local session state: language, layout, onboarding, wizard, palette,
    /// focus model and visual preferences (never sent to the world).
    ui: UiSession,
    /// Local UI-session file destination (`None` in tests / unsupported OS).
    session_path: Option<PathBuf>,
    /// Last canonical snapshot written to `session_path`, used to avoid
    /// redundant writes while the UI is unchanged.
    last_persisted_ui: String,
    /// Effective adaptive layout computed for the last rendered workspace.
    last_effective: EffectiveLayout,
    /// Active drag on an inspector/timeline resize handle.
    panel_drag: Option<PanelDragState>,
    /// Checkpoints / Timeline panel state (VIT-80).
    checkpoints: CheckpointsState,
    /// Timeline / Analytics / Milestones / Event Log state (VIT-69).
    timeline: TimelineState,
    /// World Browser / branches / Lineage Explorer & Species state (VIT-71).
    world_browser: WorldBrowserState,
    /// AI Activity / Interventions panel state (VIT-65 desktop flow).
    interventions: InterventionsState,
    /// AI Activity & provenance read-only panel + approvals/revocation state (VIT-73).
    ai_activity: AiActivityState,
    /// Correlated in-flight Genome Lab safe-apply v2 operation.
    genome_lab_apply_pending: Option<PendingLabApply>,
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

impl VitageneDesktop {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let bridge = SimBridge::spawn_living_scenario().unwrap_or_else(|error| {
            eprintln!(
                "[vitagene-desktop] failed to start scheduler host: {} ({}) — using explicit synthetic demo fallback",
                error.code.name(),
                error.detail
            );
            SimBridge::spawn_demo(1)
        });
        // Auto-play the real headless core on launch; the protocol state still
        // starts Paused and transitions through a normal Play command.
        let _ = bridge.play();
        let session_path = ui_session::default_session_path();
        let (ui, loaded) = match session_path.as_deref() {
            Some(path) => match ui_session::load_session_file(path) {
                Ok(session) => (session, true),
                Err(error) if error.is_not_found() => (UiSession::default(), false),
                Err(error) => {
                    eprintln!(
                        "[vitagene-desktop] ignoring UI session {}: {error}",
                        path.display()
                    );
                    (UiSession::default(), false)
                }
            },
            None => (UiSession::default(), false),
        };
        let mut view = Self::from_bridge_with_session(window, cx, bridge, ui, session_path);
        if !loaded {
            view.set_color_mode(CellColorMode::ObservedBehavior, cx);
        }
        view.sync_ui_session_file();
        view
    }

    /// Builds the desktop view over an already-spawned bridge without sending
    /// an initial Play command. Test seam for deterministic GPUI window tests.
    #[cfg(test)]
    fn from_bridge(window: &mut Window, cx: &mut Context<Self>, bridge: SimBridge) -> Self {
        Self::from_bridge_with_session(window, cx, bridge, UiSession::default(), None)
    }

    fn from_bridge_with_session(
        window: &mut Window,
        cx: &mut Context<Self>,
        bridge: SimBridge,
        ui: UiSession,
        session_path: Option<PathBuf>,
    ) -> Self {
        let atlas_spec = GlowAtlasSpec::default();
        let atlas_png = glow_atlas_png(&atlas_spec, &GLOW_PALETTE);
        let atlas_image = Arc::new(Image::from_bytes(ImageFormat::Png, atlas_png));

        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let color_mode = ui.visual.color_mode;
        let last_persisted_ui = ui.persist_local();
        let last_effective = ui.effective_layout(1680.0, 1000.0);
        let mut checkpoints = CheckpointsState::new(bridge.status().checkpoint_support);
        checkpoints.save_draft.reason = ui.checkpoint_reason;
        checkpoints.save_draft.pin = ui.checkpoint_pin;
        let shared = Rc::new(RefCell::new(SharedViewport::new()));
        shared.borrow_mut().color_mode = color_mode;

        Self {
            bridge,
            focus_handle,
            shared,
            atlas_image,
            frames: FramePipeline::new(),
            summary_history: VecDeque::new(),
            drag: None,
            space_down: false,
            space_toggle_armed: false,
            space_dragging: false,
            last_animation_at: None,
            frame_scheduled: false,
            poll_requested: true,
            stats: PerfStats::default(),
            gap_banner: None,
            gap_banner_at: None,
            cell_details: None,
            pending_cell_query: None,
            pending_cell_query_retry: None,
            cell_query_attempt: 0,
            last_cell_query_snapshot: None,
            last_cell_query_error: None,
            pending_fit: None,
            genome_view: GenomeViewerState::default(),
            live_debugger: LiveDebuggerState::default(),
            debugger_v2: DebuggerV2State::default(),
            field_layers: FieldLayerState::default(),
            genome_lab: GenomeLabState::new(),
            library: Default::default(),
            color_mode,
            ui,
            session_path,
            last_persisted_ui,
            last_effective,
            panel_drag: None,
            checkpoints,
            timeline: TimelineState::new(),
            world_browser: WorldBrowserState::new(),
            interventions: InterventionsState::new(),
            ai_activity: AiActivityState::new(),
            genome_lab_apply_pending: None,
        }
    }

    #[cfg(test)]
    fn new_for_test(window: &mut Window, cx: &mut Context<Self>, bridge: SimBridge) -> Self {
        Self::from_bridge(window, cx, bridge)
    }

    #[cfg(test)]
    fn new_for_test_with_session_path(
        window: &mut Window,
        cx: &mut Context<Self>,
        bridge: SimBridge,
        path: PathBuf,
    ) -> Self {
        let ui = match ui_session::load_session_file(&path) {
            Ok(session) => session,
            Err(error) if error.is_not_found() => UiSession::default(),
            Err(error) => {
                eprintln!(
                    "[vitagene-desktop] ignoring UI session {}: {error}",
                    path.display()
                );
                UiSession::default()
            }
        };
        Self::from_bridge_with_session(window, cx, bridge, ui, Some(path))
    }

    // ----------------------------------------------------------------------
    // State helpers
    // ----------------------------------------------------------------------

    fn local_point(&self, position: Point<Pixels>) -> Option<Vec2> {
        self.shared.borrow().window_to_local(position)
    }

    fn hud(&self) -> Hud {
        let status = self.bridge.status();
        let shared = self.shared.borrow();
        let view_frame = shared.frame.as_deref();
        let (visible, near, mid, far) = view_frame
            .map(|frame| {
                (
                    frame.visible_cell_count(),
                    frame.lod_counts.near,
                    frame.lod_counts.mid,
                    frame.lod_counts.far,
                )
            })
            .unwrap_or((0, 0, 0, 0));
        let current = self.frames.current_frame.as_ref();
        let running = current.is_some_and(|frame| frame.summary.state == SimState::Running)
            || status.state == SimState::Running;
        let total_cells = current
            .map(|frame| frame.summary.cell_count as usize)
            .or_else(|| view_frame.map(|frame| frame.total_cells))
            .unwrap_or(0);
        let total_bonds = current
            .map(|frame| frame.summary.bond_count as usize)
            .unwrap_or(0);
        let selected = shared.selection.as_ref().map(|state| {
            // Selection identity is (world/epoch, branch, cell_id). The
            // reference is rebound to each accepted frame while the cell is
            // present, so the live frame is authoritative and stale/dead only
            // applies when the cell is absent or the context no longer matches.
            let current_cell = current
                .filter(|frame| state.reference.matches_context(frame))
                .and_then(|frame| find_cell(frame, state.reference.cell_id));
            let current_present = current_cell.is_some();
            let stale = current.is_none_or(|frame| !state.reference.is_same_snapshot(frame));
            let cell = current_cell.copied().unwrap_or(state.cell);
            let bond_count = if current_present {
                current
                    .map(|frame| cell_bond_count(frame, state.reference.cell_id))
                    .unwrap_or(state.bond_count)
            } else {
                state.bond_count
            };
            let view_cell = view_frame.and_then(|frame| frame.cell(state.reference.cell_id));
            let details = self
                .cell_details
                .as_ref()
                .filter(|cache| {
                    cache.details.cell_id == state.reference.cell_id
                        && cache.snapshot.world_epoch == state.reference.world_epoch
                        && cache.snapshot.branch_id == state.reference.branch_id
                })
                .map(|cache| {
                    let matches_current = current.is_some_and(|frame| {
                        cache.snapshot.world_epoch == frame.world_epoch
                            && cache.snapshot.branch_id == frame.branch_id
                            && cache.snapshot.tick == frame.tick
                            && cache.snapshot.revision == frame.revision
                    });
                    SelectedDetails {
                        snapshot: cache.snapshot.clone(),
                        details: cache.details.clone(),
                        matches_current,
                    }
                });
            let query_note = if let Some(details) = &details {
                if details.matches_current {
                    "GetCell · live committed snapshot (CellDetailsV1)".to_string()
                } else if running {
                    format!(
                        "GetCell · snapshot tick {} rev {} (periodic refresh pauses while running; frame data only)",
                        details.snapshot.tick, details.snapshot.revision
                    )
                } else {
                    format!(
                        "GetCell · snapshot tick {} rev {} (periodic refresh)",
                        details.snapshot.tick, details.snapshot.revision
                    )
                }
            } else if running {
                "GetCell · paused while running · pause or step to fetch details (frame data only)"
                    .to_string()
            } else if let Some(pending) = &self.pending_cell_query {
                format!(
                    "GetCell · query in flight (attempt {}/{})…",
                    pending.attempt, MAX_CELL_QUERY_ATTEMPTS
                )
            } else if let Some(retry) = &self.pending_cell_query_retry {
                let code = self
                    .last_cell_query_error
                    .as_ref()
                    .map(|error| error.code.name())
                    .unwrap_or("retryable");
                format!(
                    "GetCell · {code} · retry {}/{} scheduled · frame data only",
                    retry.next_attempt, MAX_CELL_QUERY_ATTEMPTS
                )
            } else if let Some(error) = &self.last_cell_query_error {
                let retry_state = if error.retryable {
                    "retry limit reached"
                } else {
                    "non-retryable"
                };
                format!(
                    "GetCell error · {} · {retry_state} · frame data only",
                    error.code.name()
                )
            } else {
                "GetCell · not available · frame data only".to_string()
            };
            let query_error = self.last_cell_query_error.as_ref().and_then(|error| {
                if running
                    && (error.code == SimErrorCode::StaleSnapshot || error.retryable)
                {
                    // A running world advances between the delivered frame and
                    // the host query; never flash a transient stale-retry
                    // banner (it jitters the inspector while playing).
                    return None;
                }
                Some(if let Some(retry) = &self.pending_cell_query_retry {
                    format!(
                        "⚠ GETCELL RETRY · {} · attempt {}/{} in {} ms · {}",
                        error.code.name(),
                        retry.next_attempt,
                        MAX_CELL_QUERY_ATTEMPTS,
                        retry
                            .not_before
                            .saturating_duration_since(Instant::now())
                            .as_millis(),
                        error.detail
                    )
                } else if error.retryable {
                    format!(
                        "⚠ GETCELL ERROR · {} · retry limit reached after {} attempts · {}",
                        error.code.name(),
                        MAX_CELL_QUERY_ATTEMPTS,
                        error.detail
                    )
                } else {
                    format!(
                        "⚠ GETCELL ERROR · {} · non-retryable · {}",
                        error.code.name(),
                        error.detail
                    )
                })
            });
            SelectedView {
                state: state.clone(),
                cell,
                bond_count,
                stale,
                current_present,
                current_tick: current.map(|frame| frame.tick),
                current_revision: current.map(|frame| frame.revision),
                view_tier: view_cell.map(|cell| cell.tier),
                view_visible: view_cell.is_some(),
                details,
                query_note,
                query_error,
            }
        });
        let selected_visual = selected
            .as_ref()
            .map(|view| Self::selected_cell_visual(view, self.color_mode));
        let field_overlay = Self::field_overlay_hud(
            current.map(|frame| frame.as_ref()),
            Some(self.frames.current_snapshot.as_ref()),
        );
        let bond_overlay = Self::bond_overlay_hud(current.map(|frame| frame.as_ref()));
        Hud {
            status,
            alpha: if self.ui.visual.reduced_motion {
                1.0
            } else {
                self.frames.alpha.clamp(0.0, 1.0)
            },
            zoom: shared.camera.zoom(),
            center: shared.camera.center(),
            view_w: shared.view_size.width,
            view_h: shared.view_size.height,
            has_frame: current.is_some(),
            visible,
            total_cells,
            total_bonds,
            near,
            mid,
            far,
            hover: shared.hover,
            selected,
            gap_banner: self.gap_banner.clone(),
            color_mode: self.color_mode,
            selected_visual,
            field_overlay,
            bond_overlay,
        }
    }

    /// Builds the visual input for the selected cell from committed details
    /// (only when the details match the current frame) plus frame attributes.
    fn selected_visual_input(view: &SelectedView) -> CellVisualInput {
        let mut input = CellVisualInput {
            energy_q16_16: Some(view.cell.energy_q16_16),
            observed_behavior: ecology::behavior(view.cell.visual_flags),
            ..CellVisualInput::default()
        };
        if let Some(details) = &view.details {
            // Genome digest and integrity come from the latest cached GetCell
            // snapshot; the live energy always comes from the current frame so
            // the color does not flicker while a refresh is in flight.
            input.genome_digest = Some(*details.details.genome.digest.as_bytes());
            input.integrity_q16_16 = Some(details.details.integrity_q16_16);
        }
        input
    }

    fn selected_cell_visual(view: &SelectedView, mode: CellColorMode) -> CellVisualStyle {
        compute_cell_visual(mode, Self::selected_visual_input(view))
    }

    /// Field overlay legend/status. When the snapshot carries render field
    /// layers they are planned through `vitagene-render` (metadata validated,
    /// Absolute scale, max 2 layers). `SimFrameV1` wire v1 has no field
    /// metadata and the scheduler emits no tiles, so the v1 path reports the
    /// exact `Unavailable` reason instead of inventing pixels.
    fn field_overlay_hud(
        frame: Option<&SimFrameV1>,
        snapshot: Option<&WorldSnapshot>,
    ) -> FieldOverlayHud {
        if let Some(snapshot) = snapshot
            && !snapshot.field_layers.is_empty()
        {
            let plan = build_field_overlays_from_render_layers(
                &snapshot.field_layers,
                snapshot.tick,
                MAX_FIELD_OVERLAY_LAYERS,
            );
            return FieldOverlayHud {
                available: plan.has_active(),
                status: plan.summary(),
                legends: plan
                    .active
                    .iter()
                    .map(|heatmap| heatmap.legend.clone())
                    .collect(),
                unavailable: plan
                    .unavailable
                    .iter()
                    .map(vitagene_render::FieldUnavailable::message)
                    .collect(),
                skipped_due_to_limit: plan.skipped_due_to_limit.len(),
                max_layers: plan.max_layers,
                source_note: format!(
                    "CPU RenderImage heatmap · {}-{} layers max · ABSOLUTE scale · palette v{}",
                    vitagene_render::MIN_FIELD_OVERLAY_LAYERS,
                    MAX_FIELD_OVERLAY_LAYERS,
                    FIELD_PALETTE_VERSION
                ),
            };
        }
        let (status, source_note) = match frame {
            None => (
                "FIELD OVERLAY UNAVAILABLE · waiting for the first SimFrameV1 frame"
                    .to_string(),
                "No fabricated field data — values are never replaced with zero".to_string(),
            ),
            Some(frame) if frame.field_tiles.is_empty() => (
                format!(
                    "FIELD OVERLAY UNAVAILABLE · waiting for live GetField v2 reply (SimFrameV1.field_tiles is empty, {} tiles)",
                    frame.field_tiles.len()
                ),
                "Live layers come from SimHost GetField v2.1 (Light/Nutrients/...); no fabricated field data — values are never replaced with zero".to_string(),
            ),
            Some(frame) => (
                format!(
                    "FIELD OVERLAY UNAVAILABLE · {} field tile(s) present, but SimFrameV1 wire v1 lacks units/range/scale/derived metadata; use GetField v2",
                    frame.field_tiles.len()
                ),
                "Tile values cannot be normalized or labelled without metadata".to_string(),
            ),
        };
        FieldOverlayHud {
            available: false,
            status,
            legends: Vec::new(),
            unavailable: Vec::new(),
            skipped_due_to_limit: 0,
            max_layers: MAX_FIELD_OVERLAY_LAYERS,
            source_note,
        }
    }

    fn bond_overlay_hud(frame: Option<&SimFrameV1>) -> BondOverlayHud {
        BondOverlayHud {
            bond_count: frame.map(|frame| frame.bonds.len()).unwrap_or(0),
            // SimFrameV1 v1: endpoints are cell centers, no force/F_break,
            // no EMIT/RECEIVE or TRANSFER event DTOs.
            availability: bond_overlay_availability(false, None, None, false, false),
            strain_note: "strength = clamp(1/(1+|strain|), 0.25, 1.0) is a visual estimate only, not physical tension",
        }
    }

    fn color_mode_button_id(mode: CellColorMode) -> &'static str {
        match mode {
            CellColorMode::GenomeHash => "color-mode-genome",
            CellColorMode::EnergyRawEmax => "color-mode-energy",
            CellColorMode::DamageVsMutation => "color-mode-damage",
            CellColorMode::ObservedBehavior => "color-mode-behavior",
        }
    }

    fn set_color_mode(&mut self, mode: CellColorMode, cx: &mut Context<Self>) {
        self.color_mode = mode;
        self.ui.visual.color_mode = mode;
        self.shared.borrow_mut().color_mode = mode;
        self.sync_ui_session_file();
        cx.notify();
    }

    // ----------------------------------------------------------------------
    // UI session: localization, overlays, palette, onboarding, wizard
    // ----------------------------------------------------------------------

    fn metrics(&self) -> UiMetrics {
        self.ui.metrics()
    }

    /// Writes UI-local state to the configured session file only when the
    /// canonical snapshot changed. Never called from tests without a temp path.
    fn sync_ui_session_file(&mut self) {
        let Some(path) = self.session_path.as_deref() else {
            return;
        };
        let snapshot = self.ui.persist_local();
        if snapshot == self.last_persisted_ui {
            return;
        }
        match ui_session::save_session_file(path, &snapshot) {
            Ok(()) => self.last_persisted_ui = snapshot,
            Err(error) => eprintln!(
                "[vitagene-desktop] failed to save UI session {}: {error}",
                path.display()
            ),
        }
    }

    fn adjust_ui_scale(&mut self, delta: i32, cx: &mut Context<Self>) {
        let current = i32::from(self.ui.visual.ui_scale_percent);
        let next = (current + delta).clamp(
            i32::from(MIN_UI_SCALE_PERCENT),
            i32::from(MAX_UI_SCALE_PERCENT),
        ) as u16;
        self.ui.visual.set_scale_percent(next);
        self.sync_ui_session_file();
        cx.notify();
    }

    fn resize_inspector_by(&mut self, logical_delta: f32, cx: &mut Context<Self>) {
        self.ui.layout.resize_inspector(logical_delta);
        self.sync_ui_session_file();
        cx.notify();
    }

    fn resize_timeline_by(&mut self, logical_delta: f32, cx: &mut Context<Self>) {
        self.ui.layout.resize_timeline(logical_delta);
        self.sync_ui_session_file();
        cx.notify();
    }

    fn reset_ui_session(&mut self, cx: &mut Context<Self>) {
        self.ui = UiSession::default();
        self.color_mode = self.ui.visual.color_mode;
        self.shared.borrow_mut().color_mode = self.color_mode;
        self.drag = None;
        self.panel_drag = None;
        self.sync_ui_session_file();
        cx.notify();
    }

    fn set_language(&mut self, language: Language, cx: &mut Context<Self>) {
        self.ui.set_language(language);
        self.sync_ui_session_file();
        cx.notify();
    }

    fn open_world_wizard(&mut self, cx: &mut Context<Self>) {
        self.ui.open_overlay(Overlay::WorldWizard);
        cx.notify();
    }

    fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.ui.open_overlay(Overlay::Settings);
        cx.notify();
    }

    fn toggle_command_palette(&mut self, cx: &mut Context<Self>) {
        self.ui.toggle_overlay(Overlay::CommandPalette);
        cx.notify();
    }

    fn close_overlay(&mut self, cx: &mut Context<Self>) {
        self.ui.close_overlay();
        cx.notify();
    }

    fn palette_context(&self) -> PaletteContext {
        let status = self.bridge.status();
        PaletteContext::new(
            status.state,
            status.can_play(),
            status.can_pause(),
            status.can_step(),
            status.pending_any(),
        )
    }

    fn palette_entries(&self) -> Vec<PaletteEntry> {
        build_palette_entries(self.palette_context(), &self.ui.layout, self.ui.language)
    }

    fn filtered_palette_entries(&self) -> Vec<PaletteEntry> {
        let entries = self.palette_entries();
        filter_entries(&entries, &self.ui.palette.query)
            .into_iter()
            .cloned()
            .collect()
    }

    /// Routes palette actions: simulation-affecting commands go through
    /// `SimBridge`; everything else is UI-session-only. Unavailable entries
    /// are never executed.
    fn invoke_palette_action(&mut self, action: PaletteAction, cx: &mut Context<Self>) {
        match action {
            PaletteAction::TogglePlay => {
                self.ui.close_overlay();
                self.toggle_play_inner(cx);
            }
            PaletteAction::StepOne => {
                self.ui.close_overlay();
                self.step_ticks(1, cx);
            }
            PaletteAction::FitWorld => {
                self.ui.close_overlay();
                self.fit_world_to_bounds(cx);
            }
            PaletteAction::ResetZoom => {
                self.ui.close_overlay();
                self.reset_zoom(cx);
            }
            PaletteAction::OpenSettings => {
                self.ui.open_overlay(Overlay::Settings);
                cx.notify();
            }
            PaletteAction::OpenWorldWizard => {
                self.ui.open_overlay(Overlay::WorldWizard);
                cx.notify();
            }
            PaletteAction::OpenGenomeLab => {
                self.open_genome_lab(cx);
            }
            PaletteAction::OpenCheckpoints => {
                self.open_checkpoints(cx);
            }
            PaletteAction::OpenInterventions => {
                self.open_interventions(cx);
            }
            PaletteAction::OpenTimeline => {
                self.open_timeline(cx);
            }
            PaletteAction::OpenWorldBrowser => {
                self.open_world_browser(cx);
            }
            PaletteAction::OpenAiActivity => {
                self.open_ai_activity(cx);
            }
            PaletteAction::FocusInspectorSection(section) => {
                self.ui.focus.set(FocusRegion::Inspector);
                self.ui.set_inspector_section_collapsed(section, false);
                self.ui.inspector_section_focus = section;
                self.ui.close_overlay();
                self.poll_requested = true;
                cx.notify();
            }
            PaletteAction::ToggleOnboarding => {
                self.ui.onboarding.toggle();
                self.ui.close_overlay();
                cx.notify();
            }
            PaletteAction::TogglePanel(panel) => {
                self.ui.toggle_panel(panel);
                self.ui.close_overlay();
                cx.notify();
            }
            PaletteAction::SetColorMode(mode) => {
                self.ui.close_overlay();
                self.set_color_mode(mode, cx);
            }
            PaletteAction::SetLanguage(language) => {
                self.ui.close_overlay();
                self.set_language(language, cx);
            }
            PaletteAction::ResetLayout => {
                self.ui.reset_layout();
                self.ui.close_overlay();
                self.sync_ui_session_file();
                cx.notify();
            }
            PaletteAction::ResetOnboarding => {
                self.ui.reset_onboarding();
                self.ui.close_overlay();
                self.sync_ui_session_file();
                cx.notify();
            }
            PaletteAction::ResetSession => {
                self.reset_ui_session(cx);
            }
            PaletteAction::InspectorNarrower => {
                self.ui.close_overlay();
                let step = self.metrics().resize_step_logical();
                self.resize_inspector_by(-step, cx);
            }
            PaletteAction::InspectorWider => {
                self.ui.close_overlay();
                let step = self.metrics().resize_step_logical();
                self.resize_inspector_by(step, cx);
            }
            PaletteAction::TimelineShorter => {
                self.ui.close_overlay();
                let step = self.metrics().resize_step_logical();
                self.resize_timeline_by(-step, cx);
            }
            PaletteAction::TimelineTaller => {
                self.ui.close_overlay();
                let step = self.metrics().resize_step_logical();
                self.resize_timeline_by(step, cx);
            }
            PaletteAction::ToggleReducedMotion => {
                self.ui.toggle_reduced_motion();
                self.ui.close_overlay();
                self.sync_ui_session_file();
                cx.notify();
            }
        }
        self.sync_ui_session_file();
    }

    fn invoke_palette_selected(&mut self, cx: &mut Context<Self>) {
        let entries = self.filtered_palette_entries();
        if entries.is_empty() {
            return;
        }
        let selected = self
            .ui
            .palette
            .selected
            .min(entries.len().saturating_sub(1));
        if entries[selected].is_executable()
            && let Some(action) = entries[selected].action
        {
            self.invoke_palette_action(action, cx);
        }
        cx.notify();
    }

    fn cycle_focus_region(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.ui.cycle_focus(forward);
        if self.ui.focus.focused() == FocusRegion::Inspector {
            let visible = self.visible_inspector_sections();
            if !visible.contains(&self.ui.inspector_section_focus)
                && let Some(first) = visible.first()
            {
                self.ui.inspector_section_focus = *first;
            }
        }
        cx.notify();
    }

    fn reset_onboarding(&mut self, cx: &mut Context<Self>) {
        self.ui.reset_onboarding();
        self.sync_ui_session_file();
        cx.notify();
    }

    fn reset_layout(&mut self, cx: &mut Context<Self>) {
        self.ui.reset_layout();
        self.sync_ui_session_file();
        cx.notify();
    }

    fn toggle_reduced_motion(&mut self, cx: &mut Context<Self>) {
        self.ui.toggle_reduced_motion();
        self.sync_ui_session_file();
        cx.notify();
    }

    // ----------------------------------------------------------------------
    // Collapsible inspector sections
    // ----------------------------------------------------------------------

    fn show_unavailable_inspector_section(&self) -> bool {
        self.selected_cell_id().is_none() || !self.ui.layout.is_collapsed(PanelId::LiveDebugger)
    }

    fn inspector_unavailable_item_count(&self) -> usize {
        let mut count = 0;
        if self.selected_cell_id().is_none() {
            count += INSPECTOR_UNAVAILABLE_ROWS;
        }
        if !self.ui.layout.is_collapsed(PanelId::LiveDebugger) {
            count += DEBUGGER_UNAVAILABLE_ROWS.len();
        }
        count
    }

    /// Sections currently present in the inspector (layout/selection aware),
    /// used for keyboard focus movement so hidden sections are skipped.
    fn visible_inspector_sections(&self) -> Vec<InspectorSection> {
        let mut sections = Vec::new();
        if self.selected_cell_id().is_some() {
            sections.push(InspectorSection::Selection);
            sections.push(InspectorSection::GetCell);
            sections.push(InspectorSection::SimFrame);
            sections.push(InspectorSection::Vm);
            sections.push(InspectorSection::Regulation);
            sections.push(InspectorSection::Energy);
        }
        sections.push(InspectorSection::Camera);
        sections.push(InspectorSection::FrameSource);
        if !self.ui.layout.is_collapsed(PanelId::VisualEncoding) {
            sections.push(InspectorSection::VisualEncoding);
            sections.push(InspectorSection::FieldOverlays);
            sections.push(InspectorSection::Bonds);
        }
        if !self.ui.layout.is_collapsed(PanelId::GenomeViewer) {
            sections.push(InspectorSection::GenomeViewer);
        }
        if !self.ui.layout.is_collapsed(PanelId::LiveDebugger) {
            sections.push(InspectorSection::LiveDebugger);
        }
        if self.show_unavailable_inspector_section() {
            sections.push(InspectorSection::Unavailable);
        }
        sections
    }

    fn toggle_inspector_section(&mut self, section: InspectorSection, cx: &mut Context<Self>) {
        self.ui.inspector_section_focus = section;
        self.ui.toggle_inspector_section(section);
        self.sync_ui_session_file();
        cx.notify();
    }

    fn move_inspector_section_focus(&mut self, forward: bool, cx: &mut Context<Self>) {
        let visible = self.visible_inspector_sections();
        if visible.is_empty() {
            return;
        }
        let current = visible
            .iter()
            .position(|section| *section == self.ui.inspector_section_focus);
        let next = match (current, forward) {
            (Some(index), true) => visible[(index + 1) % visible.len()],
            (Some(index), false) => visible[(index + visible.len() - 1) % visible.len()],
            (None, true) => visible[0],
            (None, false) => visible[visible.len() - 1],
        };
        self.ui.inspector_section_focus = next;
        cx.notify();
    }

    /// Compact, data-derived summary shown in a collapsed section header.
    /// Never invents placeholder values when data is unavailable.
    fn inspector_section_summary(&self, hud: &Hud, section: InspectorSection) -> String {
        let lang = self.ui.language;
        match section {
            InspectorSection::Selection => {
                if let Some(view) = &hud.selected {
                    let energy_raw = view
                        .details
                        .as_ref()
                        .map(|details| details.details.energy_q16_16)
                        .unwrap_or(view.cell.energy_q16_16);
                    let energy = format!("{:.3}", energy_raw as f32 / 65_536.0);
                    tr_fmt(
                        lang,
                        "inspector.summary.selection",
                        &[&SELECTION_METRIC_ROWS.to_string(), &energy],
                    )
                } else {
                    tr(lang, "inspector.no_selection_title")
                }
            }
            InspectorSection::GetCell => {
                if let Some(view) = &hud.selected {
                    if let Some(details) = &view.details {
                        let key = if details.matches_current {
                            "inspector.summary.getcell_live"
                        } else {
                            "inspector.summary.getcell_cached"
                        };
                        tr_fmt(lang, key, &[&GETCELL_DETAIL_FIELDS.to_string()])
                    } else if let Some(pending) = &self.pending_cell_query {
                        tr_fmt(
                            lang,
                            "inspector.summary.getcell_pending",
                            &[
                                &pending.attempt.to_string(),
                                &MAX_CELL_QUERY_ATTEMPTS.to_string(),
                            ],
                        )
                    } else if self.pending_cell_query_retry.is_some()
                        || self.last_cell_query_error.is_some()
                    {
                        tr(lang, "inspector.summary.getcell_error")
                    } else {
                        tr(lang, "inspector.summary.getcell_unavailable")
                    }
                } else {
                    tr(lang, "inspector.summary.getcell_unavailable")
                }
            }
            InspectorSection::SimFrame => {
                if let Some(view) = &hud.selected {
                    tr_fmt(
                        lang,
                        "inspector.summary.simframe",
                        &[
                            &view.cell.kind.to_string(),
                            &format!("{:04X}", view.cell.visual_flags),
                            &view.bond_count.to_string(),
                        ],
                    )
                } else {
                    tr(lang, "inspector.no_selection_title")
                }
            }
            InspectorSection::Camera => tr_fmt(
                lang,
                "inspector.summary.camera",
                &[
                    &format!("{:.2}", hud.zoom),
                    &format!("{:+.1}", hud.center.x),
                    &format!("{:+.1}", hud.center.y),
                ],
            ),
            InspectorSection::FrameSource => {
                let synthetic = hud.status.source_label == "SYNTHETIC DEMO";
                let host = if synthetic {
                    tr(lang, "inspector.host.synthetic")
                } else {
                    tr(lang, "inspector.host.real")
                };
                let live_cells = self
                    .frames
                    .current_frame
                    .as_ref()
                    .map(|frame| frame.summary.cell_count as usize)
                    .unwrap_or(0);
                tr_fmt(
                    lang,
                    "inspector.summary.frame_source",
                    &[&host, &fmt_count(live_cells)],
                )
            }
            InspectorSection::VisualEncoding => {
                let mode = hud.color_mode;
                let mode_text = format!("{} {}", mode.glyph(), tr(lang, visual_mode_key(mode)));
                tr_fmt(
                    lang,
                    "inspector.summary.visual_encoding",
                    &[&mode_text, &CELL_PALETTE_VERSION.to_string()],
                )
            }
            InspectorSection::FieldOverlays => {
                let overlays = &hud.field_overlay;
                let availability = tr(
                    lang,
                    if overlays.available {
                        "visual.available"
                    } else {
                        "visual.unavailable"
                    },
                );
                tr_fmt(
                    lang,
                    "inspector.summary.field_overlays",
                    &[
                        &availability,
                        &overlays.legends.len().to_string(),
                        &overlays.max_layers.to_string(),
                        &MAX_FIELD_OVERLAY_LAYERS.to_string(),
                    ],
                )
            }
            InspectorSection::Bonds => {
                let bonds = &hud.bond_overlay;
                let lines = bonds.availability.lines();
                let available = lines
                    .iter()
                    .filter(|line| !line.contains("Unavailable"))
                    .count();
                tr_fmt(
                    lang,
                    "inspector.summary.bonds",
                    &[
                        &bonds.bond_count.to_string(),
                        &available.to_string(),
                        &lines.len().to_string(),
                    ],
                )
            }
            InspectorSection::GenomeViewer => {
                let state = &self.genome_view;
                if state.pending_genome_request.is_some()
                    || state.pending_disassembly_request.is_some()
                {
                    tr(lang, "genome.pending")
                } else if let Some(genome) = &state.genome {
                    let digest = format!("{}…", short_hex(&genome.digest.to_hex(), 12));
                    tr_fmt(
                        lang,
                        "inspector.summary.genome_loaded",
                        &[&state.instructions.len().to_string(), &digest],
                    )
                } else {
                    tr(lang, "inspector.summary.genome_none")
                }
            }
            InspectorSection::LiveDebugger => {
                let debug = &self.live_debugger;
                let v2_active = self.debugger_v2.trace_v2_supported == Some(true)
                    || !self.debugger_v2.trace_v2_entries.is_empty();
                let entry_count = if v2_active {
                    self.debugger_v2.trace_v2_entries.len()
                } else {
                    debug.entries.len()
                };
                tr_fmt(
                    lang,
                    "inspector.summary.live_debugger",
                    &[
                        debug.mode.label(),
                        &entry_count.to_string(),
                        &debug.breakpoints.len().to_string(),
                    ],
                )
            }
            InspectorSection::Unavailable => tr_fmt(
                lang,
                "inspector.summary.unavailable",
                &[&self.inspector_unavailable_item_count().to_string()],
            ),
            InspectorSection::Vm => self.inspector_summary_vm(lang),
            InspectorSection::Regulation => self.inspector_summary_regulation(lang),
            InspectorSection::Energy => self.inspector_summary_energy(lang),
        }
    }

    /// Critical notices are always rendered above the collapsible sections so
    /// collapsing (or collapsing all) can never hide an active error.
    fn inspector_critical_notices(&self, hud: &Hud) -> Vec<String> {
        let mut notices = Vec::new();
        if let Some(notice) = Self::bridge_error_notice(&hud.status) {
            notices.push(notice);
        }
        if let Some(view) = &hud.selected
            && let Some(error) = &view.query_error
        {
            notices.push(error.clone());
        }
        for error in [
            self.genome_view.last_error.as_deref(),
            self.live_debugger.last_error.as_deref(),
            self.debugger_v2.vm_last_error.as_deref(),
            self.debugger_v2.trace_v2_last_error.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if error.starts_with('⚠') {
                notices.push(error.to_string());
            } else {
                notices.push(format!("⚠ {error}"));
            }
        }
        notices
    }

    fn inspector_section_toggle(
        &self,
        section: InspectorSection,
        summary: String,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let lang = self.ui.language;
        let expanded = !self.ui.is_inspector_section_collapsed(section);
        let glyph = if expanded { "▾" } else { "▸" };
        let state_label = tr(
            lang,
            if expanded {
                "inspector.section.expanded"
            } else {
                "inspector.section.collapsed"
            },
        );
        let focused = self.ui.focus.focused() == FocusRegion::Inspector
            && self.ui.inspector_section_focus == section;
        let mut header = div()
            .id(section.toggle_id())
            .flex()
            .flex_col()
            .gap_1()
            .min_h(px(self.metrics().min_hit_area()))
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(if focused { FOCUS_RING.color } else { LINE }))
            .bg(rgb(if focused { 0x0E2635 } else { PANEL_ALT }))
            .cursor_pointer()
            .hover(|style| style.bg(rgb(0x12283A)))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                window.focus(&this.focus_handle, cx);
                this.toggle_inspector_section(section, cx);
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w(px(0.0))
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(CYAN))
                                    .child(glyph),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child(tr(lang, section.label_key())),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(state_label),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(summary),
            );
        if focused {
            header = header.border_2();
        }
        header
    }

    fn inspector_section_with_body(
        &self,
        section: InspectorSection,
        summary: String,
        body: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        let collapsed = self.ui.is_inspector_section_collapsed(section);
        let mut wrapper = div()
            .flex()
            .flex_col()
            .gap_2()
            .pt_2()
            .border_t_1()
            .border_color(rgb(LINE))
            .child(self.inspector_section_toggle(section, summary, cx));
        if !collapsed {
            wrapper = wrapper.child(body);
        }
        wrapper
    }

    fn inspector_section_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(Self::compact_button(
                        "inspector-expand-all",
                        tr(lang, "inspector.expand_all"),
                        self.ui.inspector_sections.all_expanded(),
                        CYAN,
                        cx,
                        |this, _window, cx| {
                            this.ui.expand_all_inspector_sections();
                            this.sync_ui_session_file();
                            cx.notify();
                        },
                    ))
                    .child(Self::compact_button(
                        "inspector-collapse-all",
                        tr(lang, "inspector.collapse_all"),
                        self.ui.inspector_sections.all_collapsed(),
                        CYAN,
                        cx,
                        |this, _window, cx| {
                            this.ui.collapse_all_inspector_sections();
                            this.sync_ui_session_file();
                            cx.notify();
                        },
                    )),
            )
            .child(
                div()
                    .text_xs()
                    .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "inspector.section.keyboard_hint")),
            )
    }

    fn refresh_selected_genome_slot(&mut self) {
        let slot = self.cell_details.as_ref().and_then(|cache| {
            let frame = self.frames.current_frame.as_ref()?;
            let matches = cache.snapshot.world_epoch == frame.world_epoch
                && cache.snapshot.branch_id == frame.branch_id
                && cache.snapshot.tick == frame.tick
                && cache.snapshot.revision == frame.revision;
            matches.then(|| {
                (
                    cache.details.cell_id,
                    genome_palette_slot(
                        cache.details.genome.digest.as_bytes(),
                        CELL_PALETTE_VERSION,
                    ),
                )
            })
        });
        self.shared.borrow_mut().selected_genome_slot = slot;
    }

    fn snap_interpolation(&mut self) {
        self.frames.snap();
    }

    fn toggle_play_inner(&mut self, cx: &mut Context<Self>) {
        let status = self.bridge.status();
        let result = if status.can_pause() {
            self.bridge.pause()
        } else if status.can_play() || status.state == SimState::Error {
            self.bridge.play()
        } else {
            Ok(CommandOutcome::IgnoredNoOp)
        };
        let _ = result;
        self.poll_requested = true;
        self.last_animation_at = None;
        cx.notify();
    }

    fn step_ticks(&mut self, count: u32, cx: &mut Context<Self>) {
        if !self.bridge.status().can_step() {
            return;
        }
        let _ = self.bridge.step(count);
        self.poll_requested = true;
        cx.notify();
    }

    fn set_speed(&mut self, numerator: u32, denominator: u32, cx: &mut Context<Self>) {
        if !self.bridge.status().can_set_speed() {
            return;
        }
        let _ = self.bridge.set_speed(numerator, denominator);
        self.poll_requested = true;
        cx.notify();
    }

    fn set_gap_banner(&mut self, text: String, now: Instant) {
        self.gap_banner = Some(text);
        self.gap_banner_at = Some(now);
    }

    fn request_resync(&mut self, cx: &mut Context<Self>) {
        let _ = self.bridge.request_keyframe();
        self.gap_banner = None;
        self.gap_banner_at = None;
        self.frames.snap_for_resync();
        self.poll_requested = true;
        cx.notify();
    }

    fn apply_pending_fit(&mut self) -> bool {
        let Some(bounds) = self.pending_fit else {
            return false;
        };
        let fitted = self.shared.borrow_mut().fit_bounds(bounds, 0.10);
        if fitted {
            self.pending_fit = None;
        }
        fitted
    }

    fn reset_cell_query_state(&mut self) {
        self.cell_details = None;
        self.pending_cell_query = None;
        self.pending_cell_query_retry = None;
        self.cell_query_attempt = 0;
        self.last_cell_query_snapshot = None;
        self.last_cell_query_error = None;
        self.shared.borrow_mut().selected_genome_slot = None;
    }

    fn cell_query_retry_delay(failed_attempt: u8) -> Duration {
        Duration::from_millis(
            CELL_QUERY_RETRY_BASE_MS.saturating_mul(u64::from(failed_attempt.max(1))),
        )
    }

    /// Schedules a bounded retry for the same snapshot key. Selection is never
    /// touched here; a terminal error remains visible to the inspector.
    fn schedule_cell_query_retry(
        &mut self,
        key: (u64, u64, u64),
        failed_attempt: u8,
        now: Instant,
    ) {
        if failed_attempt >= MAX_CELL_QUERY_ATTEMPTS {
            self.pending_cell_query_retry = None;
            return;
        }
        let next_attempt = failed_attempt.saturating_add(1);
        self.pending_cell_query_retry = Some(CellQueryRetry {
            key,
            next_attempt,
            not_before: now + Self::cell_query_retry_delay(failed_attempt),
        });
        self.poll_requested = true;
    }

    fn drain_query_results(&mut self, now: Instant) {
        for reply in self.bridge.take_checkpoint_results() {
            self.handle_checkpoint_command_reply(reply, now);
        }
        for reply in self.bridge.take_query_results() {
            self.handle_query_reply(reply, now);
        }
        for reply in self.bridge.take_debug_results() {
            self.handle_debug_reply(reply);
        }
        for event in self.bridge.take_debug_events() {
            self.handle_debug_event(event);
        }
        for reply in self.bridge.take_v2_results() {
            self.handle_v2_reply(reply, now);
        }
    }

    /// Correlates one query reply with its in-flight request (`GetCell`,
    /// Genome Viewer or Live Debugger trace page).
    fn handle_query_reply(&mut self, reply: QueryReply, now: Instant) {
        self.handle_non_cell_query_reply(&reply, now);
        let Some(pending) = self.pending_cell_query.as_ref() else {
            // Late/unsolicited reply after selection/context reset: ignore.
            return;
        };
        if pending.request_id != reply.request_id {
            return;
        }
        let Some(pending) = self.pending_cell_query.take() else {
            return;
        };
        let key = (
            pending.snapshot.tick,
            pending.snapshot.revision,
            pending.cell_id,
        );
        match reply.result {
            Ok(SimReplyResultV1::Cell(details)) => {
                if details.cell_id == pending.cell_id
                    && details.snapshot.world_epoch == pending.snapshot.world_epoch
                    && details.snapshot.branch_id == pending.snapshot.branch_id
                    && details.snapshot.tick == pending.snapshot.tick
                    && details.snapshot.revision == pending.snapshot.revision
                {
                    let genome = details.genome.clone();
                    self.cell_details = Some(CachedCellDetails {
                        snapshot: details.snapshot.clone(),
                        details,
                    });
                    self.refresh_selected_genome_slot();
                    self.request_genome_view(&genome);
                    self.last_cell_query_error = None;
                    self.pending_cell_query_retry = None;
                    self.cell_query_attempt = 0;
                }
            }
            Ok(_) => {}
            Err(error) => {
                let running_now = self.bridge.status().state == SimState::Running
                    || self
                        .frames
                        .current_frame
                        .as_ref()
                        .is_some_and(|frame| frame.summary.state == SimState::Running);
                if running_now
                    && (error.code == SimErrorCode::StaleSnapshot
                        || error.code == SimErrorCode::Busy)
                {
                    // Expected race while the wall-clock host is running: the
                    // committed tick moved past the frame snapshot before the
                    // worker handled GetCell. Stay quiet, drop any retry state
                    // and let the next paused/step frame fetch authoritative
                    // details instead of flashing a retry banner.
                    self.last_cell_query_error = None;
                    self.pending_cell_query_retry = None;
                    self.cell_query_attempt = 0;
                    self.last_cell_query_snapshot = None;
                } else {
                    self.last_cell_query_error = Some(error.clone());
                    if error.retryable {
                        self.schedule_cell_query_retry(key, pending.attempt, now);
                    } else {
                        self.pending_cell_query_retry = None;
                    }
                }
            }
        }
    }

    fn maybe_query_cell_details(&mut self, now: Instant) {
        if self.pending_cell_query.is_some() {
            return;
        }
        let Some(frame) = self.frames.current_frame.clone() else {
            return;
        };
        let selected = {
            let shared = self.shared.borrow();
            shared
                .selection
                .as_ref()
                .map(|selection| (selection.reference.cell_id, selection.reference.clone()))
        };
        let Some((cell_id, reference)) = selected else {
            return;
        };
        if !reference.matches_context(&frame) || find_cell(&frame, cell_id).is_none() {
            return;
        }
        if frame.summary.state == SimState::Running {
            // SimHost validates SnapshotRefV1 strictly against the committed
            // tick/revision. A frame delivered while the wall-clock host is
            // running is already one or more ticks behind when GetCell reaches
            // the worker, so periodic running refreshes would deterministically
            // fail with StaleSnapshot and flash the retry banner. Keep the live
            // frame data flowing and fetch exact GetCell details immediately
            // on pause/step/keyframe instead.
            self.pending_cell_query_retry = None;
            if self
                .last_cell_query_error
                .as_ref()
                .is_some_and(|error| error.code == SimErrorCode::StaleSnapshot || error.retryable)
            {
                self.last_cell_query_error = None;
            }
            return;
        }
        // Throttle background `GetCell` refreshes while the world is running:
        // querying every 30 Hz frame floods the bridge worker and makes the
        // inspector values churn. Paused/step/keyframe frames still fetch the
        // exact snapshot so single-step inspection stays authoritative.
        let cached = self.cell_details.as_ref().filter(|cache| {
            cache.details.cell_id == cell_id
                && cache.snapshot.world_epoch == frame.world_epoch
                && cache.snapshot.branch_id == frame.branch_id
        });
        let cached_matches = cached.is_some_and(|cache| {
            cache.snapshot.tick == frame.tick && cache.snapshot.revision == frame.revision
        });
        let refresh_due = match cached {
            Some(_) if cached_matches => false,
            Some(cache) if frame.summary.state == SimState::Running => {
                frame.tick
                    >= cache
                        .snapshot
                        .tick
                        .saturating_add(CELL_DETAILS_REFRESH_TICKS)
            }
            Some(_) => true,
            None => true,
        };
        if !refresh_due {
            return;
        }
        let query_key = (frame.tick, frame.revision, cell_id);
        if frame.summary.state == SimState::Running
            && let Some((last_tick, _, last_cell)) = self.last_cell_query_snapshot
            && last_cell == cell_id
            && last_tick != frame.tick
            && frame.tick < last_tick.saturating_add(CELL_DETAILS_REFRESH_TICKS)
        {
            // Previous attempt (successful or failed) belongs to a recent
            // running snapshot; wait for the next refresh window.
            return;
        }
        if self
            .last_cell_query_snapshot
            .is_some_and(|key| key != query_key)
        {
            // Frame advanced while the selection stayed put: start a fresh
            // query for the new committed snapshot and drop old retry state.
            self.last_cell_query_error = None;
            self.pending_cell_query_retry = None;
            self.cell_query_attempt = 0;
        }
        let attempt = if let Some(retry) = self.pending_cell_query_retry {
            if retry.key != query_key {
                self.pending_cell_query_retry = None;
                self.cell_query_attempt = 0;
                1
            } else if now < retry.not_before {
                return;
            } else {
                retry.next_attempt
            }
        } else if self.last_cell_query_snapshot == Some(query_key) {
            // Already attempted for this key and no retry is pending
            // (non-retryable error or retry budget exhausted).
            return;
        } else {
            1
        };
        let snapshot = SnapshotRefV1 {
            world_epoch: frame.world_epoch,
            branch_id: frame.branch_id,
            tick: frame.tick,
            revision: frame.revision,
            snapshot_token: None,
        };
        match self.bridge.get_cell(snapshot.clone(), cell_id) {
            Ok(request_id) => {
                self.pending_cell_query = Some(PendingCellQuery {
                    request_id,
                    cell_id,
                    snapshot,
                    attempt,
                });
                self.last_cell_query_snapshot = Some(query_key);
                self.pending_cell_query_retry = None;
                self.cell_query_attempt = attempt;
                self.poll_requested = true;
            }
            Err(error) => {
                self.last_cell_query_snapshot = Some(query_key);
                self.cell_query_attempt = attempt;
                let retryable = error.retryable;
                self.last_cell_query_error = Some(error);
                if retryable {
                    self.schedule_cell_query_retry(query_key, attempt, now);
                } else {
                    self.pending_cell_query_retry = None;
                }
            }
        }
    }

    // ----------------------------------------------------------------------
    // Genome Viewer + Live Debugger state
    // ----------------------------------------------------------------------

    fn selected_cell_id(&self) -> Option<u64> {
        self.shared
            .borrow()
            .selection
            .as_ref()
            .map(|selection| selection.reference.cell_id)
    }

    fn reset_genome_view(&mut self) {
        self.genome_view = GenomeViewerState::default();
        // Context/selection changes invalidate any apply proposal/approval
        // review; the local draft itself stays in the lab until another
        // genome is loaded.
        self.genome_lab.apply_state_mut().reset_all();
        if let Some(pending) = self.genome_lab_apply_pending
            && pending.operation != LabApplyOperation::ProposalMeta
        {
            self.genome_lab_apply_pending = None;
        }
    }

    fn request_genome_view(&mut self, genome: &GenomeRefV1) {
        if self.genome_view.genome.as_ref() == Some(genome)
            && (self.genome_view.bytes_len.is_some()
                || !self.genome_view.instructions.is_empty()
                || self.genome_view.pending_genome_request.is_some()
                || self.genome_view.pending_disassembly_request.is_some())
        {
            return;
        }
        self.genome_view = GenomeViewerState {
            genome: Some(genome.clone()),
            ..GenomeViewerState::default()
        };
        match self.bridge.get_genome(genome.clone()) {
            Ok(request_id) => {
                self.genome_view.pending_genome_request = Some(request_id);
                self.poll_requested = true;
            }
            Err(error) => {
                self.genome_view.last_error = Some(format!(
                    "GetGenome: {} · {}",
                    error.code.name(),
                    error.detail
                ));
            }
        }
        match self.bridge.disassemble_genome(genome.clone()) {
            Ok(request_id) => {
                self.genome_view.pending_disassembly_request = Some(request_id);
                self.poll_requested = true;
            }
            Err(error) => {
                self.genome_view.last_error = Some(format!(
                    "DisassembleGenome: {} · {}",
                    error.code.name(),
                    error.detail
                ));
            }
        }
    }

    fn apply_genome_result(&mut self, result: GenomeResultV1) {
        self.genome_view.bytes_len = Some(result.genome_bytes.len());
        self.genome_view.bytes_preview =
            genome_preview_hex(&result.genome_bytes, MAX_GENOME_PREVIEW_BYTES);
        self.genome_view.raw_bytes = Some(result.genome_bytes.clone());
        self.genome_view.genome = Some(result.genome.clone());
        self.genome_view.last_error = None;
        // Keep a visible applied result in the safe-apply dialog while the
        // post-apply GetCell/GetGenome refresh brings in the replacement
        // genome; a fresh genome selection still reloads the local draft.
        let preserve_applied =
            self.genome_lab
                .apply_state()
                .applied
                .as_ref()
                .is_some_and(|applied| match &applied.outcome {
                    vitagene_protocol::sim_v2::InterventionOutcomeV1::InjectedGenome {
                        genome,
                        ..
                    } => *genome == result.genome,
                    vitagene_protocol::sim_v2::InterventionOutcomeV1::ReplacedGenomeResetVm {
                        new_genome,
                        ..
                    } => *new_genome == result.genome,
                    _ => false,
                });
        if preserve_applied {
            return;
        }
        // Load the selected cell's canonical VGEN bytes into a local draft.
        // Draft loading never mutates the world or live VM registers.
        let _ = self
            .genome_lab
            .load_genome(Some(result.genome), &result.genome_bytes);
    }

    fn apply_disassembly_result(
        &mut self,
        genome: GenomeRefV1,
        instructions: Vec<DisassemblyInstructionV1>,
    ) {
        self.genome_view.genome = Some(genome);
        self.genome_view.instructions = instructions;
        self.genome_view.last_error = None;
    }

    fn handle_non_cell_query_reply(&mut self, reply: &QueryReply, now: Instant) {
        if self.handle_checkpoint_query_reply(reply, now) {
            return;
        }
        if self.handle_world_browser_query_reply(reply) {
            return;
        }
        if self.genome_view.pending_genome_request == Some(reply.request_id) {
            self.genome_view.pending_genome_request = None;
            match &reply.result {
                Ok(SimReplyResultV1::Genome(result)) => {
                    self.apply_genome_result(result.clone());
                }
                Ok(_) => {
                    self.genome_view.last_error =
                        Some("GetGenome returned an unexpected reply".to_string());
                }
                Err(error) => {
                    self.genome_view.last_error = Some(format!(
                        "GetGenome: {} · {}",
                        error.code.name(),
                        error.detail
                    ));
                }
            }
            return;
        }
        if self.genome_view.pending_disassembly_request == Some(reply.request_id) {
            self.genome_view.pending_disassembly_request = None;
            match &reply.result {
                Ok(SimReplyResultV1::Disassembly(result)) => {
                    self.apply_disassembly_result(
                        result.genome.clone(),
                        result.instructions.clone(),
                    );
                }
                Ok(_) => {
                    self.genome_view.last_error =
                        Some("DisassembleGenome returned an unexpected reply".to_string());
                }
                Err(error) => {
                    self.genome_view.last_error = Some(format!(
                        "DisassembleGenome: {} · {}",
                        error.code.name(),
                        error.detail
                    ));
                }
            }
            return;
        }
        if self.live_debugger.page_request == Some(reply.request_id) {
            self.live_debugger.page_request = None;
            match &reply.result {
                Ok(SimReplyResultV1::TracePage(page)) => {
                    self.apply_trace_page(page.clone());
                }
                Ok(_) => {
                    self.live_debugger.last_error =
                        Some("GetTrace returned an unexpected reply".to_string());
                    self.live_debugger.pages_in_refresh = 0;
                }
                Err(error) => {
                    self.live_debugger.last_error = Some(format!(
                        "GetTrace: {} · {}",
                        error.code.name(),
                        error.detail
                    ));
                    self.live_debugger.pages_in_refresh = 0;
                }
            }
        }
    }

    fn request_trace_page(&mut self, cursor: Option<Vec<u8>>) {
        if self.live_debugger.page_request.is_some() {
            return;
        }
        let Some(subscription) = self.live_debugger.subscription else {
            return;
        };
        match self
            .bridge
            .get_trace(subscription.subscription_id, TRACE_PAGE_LIMIT, cursor)
        {
            Ok(request_id) => {
                self.live_debugger.page_request = Some(request_id);
                self.poll_requested = true;
            }
            Err(error) => {
                self.live_debugger.pages_in_refresh = 0;
                self.live_debugger.last_error = Some(format!(
                    "GetTrace: {} · {}",
                    error.code.name(),
                    error.detail
                ));
            }
        }
    }

    fn apply_trace_page(&mut self, page: TracePageV1) {
        let first_page = self.live_debugger.pages_in_refresh == 0;
        if first_page {
            self.live_debugger.entries = page.entries.clone();
        } else {
            for entry in &page.entries {
                if self
                    .live_debugger
                    .entries
                    .last()
                    .is_none_or(|last| entry.sequence > last.sequence)
                {
                    self.live_debugger.entries.push(entry.clone());
                }
            }
        }
        self.live_debugger.pages_in_refresh = self.live_debugger.pages_in_refresh.saturating_add(1);
        self.live_debugger.dropped_count = self.live_debugger.dropped_count.max(page.dropped_count);
        self.live_debugger.last_error = None;
        let more_within_budget = page.next_cursor.is_some()
            && self.live_debugger.pages_in_refresh < MAX_TRACE_PAGES_PER_REFRESH;
        if more_within_budget
            && let Some(cursor) = page.next_cursor.clone()
            && let Some(subscription) = self.live_debugger.subscription
        {
            match self.bridge.get_trace(
                subscription.subscription_id,
                TRACE_PAGE_LIMIT,
                Some(cursor.clone()),
            ) {
                Ok(request_id) => {
                    self.live_debugger.page_request = Some(request_id);
                    self.live_debugger.next_cursor = Some(cursor);
                    self.poll_requested = true;
                }
                Err(error) => {
                    self.live_debugger.pages_in_refresh = 0;
                    self.live_debugger.last_error = Some(format!(
                        "GetTrace: {} · {}",
                        error.code.name(),
                        error.detail
                    ));
                }
            }
        } else {
            self.live_debugger.next_cursor = page.next_cursor;
            self.live_debugger.pages_in_refresh = 0;
        }
        // A trace entry carries the selected cell's GenomeRefV1; use it to
        // drive the read-only Genome Viewer when GetCell details are absent.
        if self.genome_view.genome.is_none()
            && let Some(cell_id) = self.selected_cell_id()
            && let Some(genome) = self
                .live_debugger
                .entries
                .iter()
                .find(|entry| entry.cell_id == cell_id)
                .map(|entry| entry.genome.clone())
        {
            self.request_genome_view(&genome);
        }
    }

    fn unsubscribe_current_trace(&mut self) {
        self.debugger_v2.reset_trace_v2();
        if let Some(subscription) = self.live_debugger.subscription.take() {
            match self.bridge.unsubscribe_trace(subscription.subscription_id) {
                Ok(request_id) => self
                    .live_debugger
                    .pending_debug
                    .push((request_id, PendingDebugAction::UnsubscribeTrace)),
                Err(error) => {
                    self.live_debugger.last_error = Some(format!(
                        "UnsubscribeTrace: {} · {}",
                        error.code.name(),
                        error.detail
                    ));
                }
            }
        }
        self.live_debugger.page_request = None;
        self.live_debugger.pages_in_refresh = 0;
        self.live_debugger.next_cursor = None;
    }

    fn subscribe_trace_for(&mut self, cell_id: u64, mode: TraceMode) {
        self.unsubscribe_current_trace();
        self.debugger_v2.reset_trace_v2();
        self.live_debugger.entries.clear();
        self.live_debugger.dropped_count = 0;
        self.live_debugger.subscription_cell = Some(cell_id);
        let Some(filter) = mode.filter(cell_id) else {
            return;
        };
        match self
            .bridge
            .subscribe_trace(filter, SIM_DEFAULT_TRACE_RING_CAPACITY)
        {
            Ok(request_id) => {
                self.live_debugger.pending_debug.push((
                    request_id,
                    PendingDebugAction::SubscribeTrace { cell_id, mode },
                ));
                self.poll_requested = true;
            }
            Err(error) => {
                self.live_debugger.last_error = Some(format!(
                    "SubscribeTrace: {} · {}",
                    error.code.name(),
                    error.detail
                ));
            }
        }
    }

    /// Reconciles the trace subscription with the current selection and mode.
    fn sync_trace_for_selection_change(&mut self, selected: Option<u64>) {
        let mode = self.live_debugger.mode;
        if mode == TraceMode::Off {
            self.unsubscribe_current_trace();
            self.live_debugger.entries.clear();
            self.live_debugger.subscription_cell = None;
            return;
        }
        match selected {
            Some(cell_id)
                if self.live_debugger.subscription.is_some()
                    && self.live_debugger.subscription_cell == Some(cell_id) =>
            {
                // Same cell already subscribed for the active mode.
            }
            Some(cell_id) => self.subscribe_trace_for(cell_id, mode),
            None => {
                self.unsubscribe_current_trace();
                self.live_debugger.entries.clear();
                self.live_debugger.subscription_cell = None;
            }
        }
    }

    fn set_trace_mode(&mut self, mode: TraceMode, cx: &mut Context<Self>) {
        if self.live_debugger.mode == mode
            && (mode == TraceMode::Off || self.live_debugger.subscription.is_some())
        {
            return;
        }
        self.live_debugger.mode = mode;
        let selected = self.selected_cell_id();
        match selected {
            Some(cell_id) if mode != TraceMode::Off => {
                self.subscribe_trace_for(cell_id, mode);
            }
            _ => {
                self.unsubscribe_current_trace();
                self.live_debugger.entries.clear();
                self.live_debugger.dropped_count = 0;
                self.live_debugger.subscription_cell = None;
            }
        }
        cx.notify();
    }

    fn send_set_breakpoint(&mut self, spec: BreakpointSpecV1, enabled: bool) {
        match self.bridge.set_breakpoint(spec, enabled) {
            Ok(request_id) => {
                self.live_debugger.pending_debug.push((
                    request_id,
                    PendingDebugAction::AddBreakpoint { spec, enabled },
                ));
                self.poll_requested = true;
            }
            Err(error) => {
                self.live_debugger.last_error = Some(format!(
                    "SetBreakpoint: {} · {}",
                    error.code.name(),
                    error.detail
                ));
            }
        }
    }

    fn add_breakpoint_for_selected(&mut self, kind: BreakpointSpecKindV1, cx: &mut Context<Self>) {
        let Some(cell_id) = self.selected_cell_id() else {
            self.live_debugger.last_error = Some("SetBreakpoint: select a cell first".to_string());
            cx.notify();
            return;
        };
        let spec = breakpoint_spec_for_kind(kind, cell_id);
        self.send_set_breakpoint(spec, true);
        cx.notify();
    }

    fn remove_breakpoint_row(&mut self, breakpoint_id: BreakpointId, cx: &mut Context<Self>) {
        match self.bridge.remove_breakpoint(breakpoint_id) {
            Ok(request_id) => {
                self.live_debugger.pending_debug.push((
                    request_id,
                    PendingDebugAction::RemoveBreakpoint { breakpoint_id },
                ));
                self.poll_requested = true;
            }
            Err(error) => {
                self.live_debugger.last_error = Some(format!(
                    "RemoveBreakpoint: {} · {}",
                    error.code.name(),
                    error.detail
                ));
            }
        }
        cx.notify();
    }

    fn clear_breakpoints(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<BreakpointId> = self
            .live_debugger
            .breakpoints
            .iter()
            .map(|entry| entry.id)
            .collect();
        for breakpoint_id in ids {
            match self.bridge.remove_breakpoint(breakpoint_id) {
                Ok(request_id) => {
                    self.live_debugger.pending_debug.push((
                        request_id,
                        PendingDebugAction::RemoveBreakpoint { breakpoint_id },
                    ));
                    self.poll_requested = true;
                }
                Err(error) => {
                    self.live_debugger.last_error = Some(format!(
                        "RemoveBreakpoint: {} · {}",
                        error.code.name(),
                        error.detail
                    ));
                }
            }
        }
        cx.notify();
    }

    fn clear_trace_entries(&mut self, cx: &mut Context<Self>) {
        self.live_debugger.entries.clear();
        self.live_debugger.last_error = None;
        self.debugger_v2.trace_v2_entries.clear();
        self.debugger_v2.trace_v2_last_error = None;
        cx.notify();
    }

    fn handle_debug_reply(&mut self, reply: DebugReply) {
        let Some(index) = self
            .live_debugger
            .pending_debug
            .iter()
            .position(|(request_id, _)| *request_id == reply.request_id)
        else {
            return;
        };
        let (_, action) = self.live_debugger.pending_debug.remove(index);
        let action_label = action.label();
        match (action, reply.result) {
            (
                PendingDebugAction::SubscribeTrace { cell_id, mode },
                Ok(Some(SimReplyResultV1::TraceSubscription(subscription))),
            ) => {
                if self.live_debugger.mode == mode
                    && self.live_debugger.subscription_cell == Some(cell_id)
                {
                    self.live_debugger.subscription = Some(subscription);
                    self.live_debugger.entries.clear();
                    self.live_debugger.dropped_count = 0;
                    self.live_debugger.pages_in_refresh = 0;
                    self.live_debugger.last_error = None;
                    self.debugger_v2.reset_trace_v2();
                    self.maybe_refresh_trace();
                    self.poll_requested = true;
                } else {
                    // Stale subscription from a superseded selection/mode.
                    let _ = self.bridge.unsubscribe_trace(subscription.subscription_id);
                }
            }
            (PendingDebugAction::UnsubscribeTrace, Ok(_)) => {}
            (
                PendingDebugAction::AddBreakpoint { spec, enabled },
                Ok(Some(SimReplyResultV1::Breakpoint(result))),
            ) => {
                self.live_debugger.breakpoints.push(BreakpointView {
                    id: result.breakpoint_id,
                    spec,
                    enabled,
                });
                self.live_debugger.last_error = None;
            }
            (PendingDebugAction::RemoveBreakpoint { breakpoint_id }, Ok(_)) => {
                self.live_debugger
                    .breakpoints
                    .retain(|entry| entry.id != breakpoint_id);
                self.live_debugger.last_error = None;
            }
            (_, Ok(_)) => {
                self.live_debugger.last_error =
                    Some(format!("{action_label}: unexpected reply payload"));
            }
            (_, Err(error)) => {
                self.live_debugger.last_error = Some(format!(
                    "{action_label}: {} · {}",
                    error.code.name(),
                    error.detail
                ));
            }
        }
    }

    fn handle_debug_event(&mut self, event: SimEventV1) {
        match event.payload {
            SimEventPayloadV1::BreakpointHit(hit) => {
                self.live_debugger.last_breakpoint_hit = Some(hit);
                self.poll_requested = true;
            }
            SimEventPayloadV1::TraceDropped(dropped) => {
                self.live_debugger.dropped_count =
                    self.live_debugger.dropped_count.max(dropped.dropped_count);
                self.live_debugger.last_trace_dropped = Some(dropped);
            }
            _ => {}
        }
    }

    fn has_pending_debug_work(&self) -> bool {
        self.genome_view.pending_genome_request.is_some()
            || self.genome_view.pending_disassembly_request.is_some()
            || self.live_debugger.page_request.is_some()
            || !self.live_debugger.pending_debug.is_empty()
    }

    fn maybe_refresh_trace(&mut self) {
        if self.live_debugger.subscription.is_none()
            || self.live_debugger.page_request.is_some()
            || self.live_debugger.pages_in_refresh != 0
        {
            return;
        }
        if self.maybe_refresh_trace_v2() {
            return;
        }
        if self.debugger_v2.trace_v2_supported == Some(false) {
            self.request_trace_page(None);
        }
    }

    // ----------------------------------------------------------------------
    // Frame polling + interpolation
    // ----------------------------------------------------------------------

    fn poll_bridge(&mut self, now: Instant) {
        if gap_banner_expired(self.gap_banner_at, now) {
            self.gap_banner = None;
            self.gap_banner_at = None;
        }
        for notice in self.bridge.drain_notices() {
            match notice {
                BridgeNotice::FrameGap(gap) => {
                    self.set_gap_banner(
                        format!(
                            "FRAME GAP · frames {}..{} skipped · α snapped to 1",
                            gap.last_frame_id, gap.next_available_frame_id
                        ),
                        now,
                    );
                    self.frames.snap_for_resync();
                }
                BridgeNotice::StaleFrame {
                    reason, frame_id, ..
                } => {
                    self.set_gap_banner(
                        format!(
                            "STALE FRAME #{frame_id} DROPPED · {} · keyframe requested",
                            reason.label()
                        ),
                        now,
                    );
                    self.frames.snap_for_resync();
                }
                BridgeNotice::InvalidFrame { frame_id, detail } => {
                    self.set_gap_banner(
                        format!("INVALID FRAME #{frame_id} DROPPED · {detail}"),
                        now,
                    );
                    self.frames.snap_for_resync();
                }
                BridgeNotice::Resync { reason, count } => {
                    self.set_gap_banner(format!("RESYNC #{count} · {reason}"), now);
                    self.frames.snap_for_resync();
                }
                BridgeNotice::CommandError(_) | BridgeNotice::SourceError(_) => {
                    // Surfaced through `status.last_error` and the state chip.
                }
            }
        }

        let was_running = self.bridge.status().state == SimState::Running;
        let delivered_frame = if let Some(delivery) = self.bridge.poll_frame() {
            self.accept_delivery(delivery, was_running, now);
            true
        } else {
            false
        };
        self.drain_query_results(now);
        self.checkpoints_drive(now);
        self.timeline_drive();
        self.world_browser_drive();
        self.ai_activity_drive();
        self.interventions_sync_context();
        if delivered_frame {
            self.maybe_refresh_trace();
        }
        self.maybe_query_cell_details(now);
        self.maybe_query_cell_vm();
        self.maybe_query_field_layers();
        let _ = self.apply_pending_fit();
        if self.bridge.status().state != SimState::Running {
            self.frames.snap();
        }
    }

    /// Issues read-only `GetField` v2.1 queries for the selected overlay layers.
    /// Deduplicated/throttled per snapshot (`FIELD_LAYER_REFRESH_TICKS_RUNNING`
    /// while running; immediate on selection toggle, pause/step and context
    /// change). Queries never mutate simulation state.
    fn maybe_query_field_layers(&mut self) {
        let Some(frame) = self.frames.current_frame.clone() else {
            return;
        };
        let status = self.bridge.status();
        if status.pending_any() || matches!(status.state, SimState::Restoring) {
            return;
        }
        let running = status.state == SimState::Running;
        let fields = self.field_layers.fields_to_request(
            frame.world_epoch,
            frame.branch_id,
            frame.tick,
            frame.revision,
            running,
            frame.tick,
        );
        if fields.is_empty() {
            return;
        }
        let snapshot = SnapshotRefV1 {
            world_epoch: frame.world_epoch,
            branch_id: frame.branch_id,
            tick: frame.tick,
            revision: frame.revision,
            snapshot_token: None,
        };
        for field_id in fields {
            let key = FieldRequestKey {
                world_epoch: frame.world_epoch,
                branch_id: frame.branch_id,
                tick: frame.tick,
                revision: frame.revision,
                field_id,
            };
            let range = match field_tile_range_for_world(DESKTOP_LIVING_WORLD_CELLS, field_id, 0) {
                Ok(range) => range,
                Err(error) => {
                    self.field_layers.last_error = Some(format!("GetField {field_id}: {error}"));
                    self.field_layers.mark_requested(field_id, key);
                    continue;
                }
            };
            match self.bridge.v2_query_field_range(
                snapshot.clone(),
                range,
                FIELD_QUERY_PAGE_LIMIT,
                None,
            ) {
                Ok(request_id) => {
                    self.field_layers.mark_pending(request_id, field_id);
                    self.field_layers.mark_requested(field_id, key);
                }
                Err(error) => {
                    self.field_layers.last_error = Some(format!(
                        "GetField {field_id}: {} — {}",
                        error.code_name(),
                        error.detail()
                    ));
                    self.field_layers.mark_requested(field_id, key);
                }
            }
        }
    }

    fn handle_field_layer_reply(&mut self, reply: V2Reply) {
        let Some(field_id) = self.field_layers.take_pending(reply.request_id) else {
            return;
        };
        match reply.result {
            Ok(V2BridgeResult::FieldTiles(result)) => {
                if result.field_id != field_id || result.layer != 0 {
                    self.field_layers.last_error = Some(format!(
                        "GetField {field_id}: reply field/layer mismatch ({}/{})",
                        result.field_id, result.layer
                    ));
                    return;
                }
                if result.next_cursor.is_some() {
                    self.field_layers.last_error = Some(format!(
                        "GetField {field_id}: incomplete tiles (next_cursor present)"
                    ));
                    return;
                }
                match render_field_layer_from_tiles(&result, DESKTOP_LIVING_WORLD_CELLS) {
                    Some(layer) => {
                        if self.field_layers.apply_layer(field_id, layer) {
                            self.frames
                                .set_field_layers(self.field_layers.selected_layers());
                        }
                    }
                    None => {
                        self.field_layers.last_error =
                            Some(format!("GetField {field_id}: empty or invalid field tiles"));
                    }
                }
            }
            Ok(_) => {
                self.field_layers.last_error =
                    Some(format!("GetField {field_id}: unexpected reply kind"));
            }
            Err(error) => {
                let transient = error.is_core(SimErrorCode::StaleSnapshot)
                    || error.is_core(SimErrorCode::StaleEpoch)
                    || error.is_core(SimErrorCode::RevisionConflict)
                    || error.is_core(SimErrorCode::Busy);
                if transient {
                    // Snapshot moved between request and reply: retry on the
                    // next accepted frame instead of flashing an error.
                    self.field_layers.last_requested.remove(&field_id);
                    self.field_layers.last_error = None;
                } else {
                    self.field_layers.last_error = Some(format!(
                        "GetField {field_id}: {} — {}",
                        error.code_name(),
                        error.detail()
                    ));
                }
            }
        }
    }

    fn toggle_field_layer(&mut self, field_id: u16, cx: &mut Context<Self>) {
        if self.field_layers.toggle(field_id) {
            self.frames
                .set_field_layers(self.field_layers.selected_layers());
            self.poll_requested = true;
        }
        cx.notify();
    }

    fn clear_field_layers(&mut self, cx: &mut Context<Self>) {
        if self.field_layers.clear() {
            self.frames.set_field_layers(Vec::new());
            self.poll_requested = true;
        }
        cx.notify();
    }

    fn accept_delivery(&mut self, delivery: FrameDelivery, was_running: bool, now: Instant) {
        let frame = delivery.frame;
        let gap = delivery.gap;
        if let Some(gap_event) = &gap {
            // A first-ever delivery skipping startup frames (last_frame_id == 0)
            // snaps silently; gaps relative to displayed history raise a banner.
            if !(self.frames.current_frame.is_none() && gap_event.last_frame_id == 0) {
                self.set_gap_banner(
                    format!(
                        "FRAME GAP · frames {}..{} skipped · α snapped to 1",
                        gap_event.last_frame_id, gap_event.next_available_frame_id
                    ),
                    now,
                );
            }
        }
        let first_or_context_changed = self.frames.current_frame.as_ref().is_none_or(|previous| {
            previous.world_id != frame.world_id
                || previous.branch_id != frame.branch_id
                || previous.world_epoch != frame.world_epoch
        });
        let selection_context_changed = {
            let mut shared = self.shared.borrow_mut();
            let changed = shared
                .selection
                .as_ref()
                .is_some_and(|selection| !selection.reference.matches_context(&frame));
            if changed {
                // Epoch/branch/world changed: entity references do not carry over.
                shared.selection = None;
                shared.hover = None;
            }
            changed
        };
        if selection_context_changed || first_or_context_changed {
            self.reset_cell_query_state();
            self.reset_genome_view();
            self.debugger_v2.reset_context();
            self.sync_trace_for_selection_change(None);
            self.field_layers.reset_context();
            self.frames.set_field_layers(Vec::new());
        }
        let has_gap = gap.is_some();
        self.frames
            .accept(Arc::clone(&frame), has_gap, was_running && !has_gap, now);
        // Keep a live selection bound to the current committed frame so the
        // selection ring and inspector follow the cell smoothly instead of
        // flipping between the click-time snapshot and the live frame every
        // tick (visible as "STALE SNAPSHOT" flicker and a jumping ring).
        {
            let mut shared = self.shared.borrow_mut();
            shared.ecology = Rc::new(ecology::EcologyOverlay::from_frame(&frame));
            if let Some(selection) = shared.selection.as_mut()
                && selection.reference.matches_context(frame.as_ref())
                && let Some(cell) = find_cell(frame.as_ref(), selection.reference.cell_id).copied()
            {
                let cell_id = selection.reference.cell_id;
                selection.reference = SelectionRef::from_frame(frame.as_ref(), cell_id);
                selection.cell = cell;
                selection.bond_count = cell_bond_count(frame.as_ref(), cell_id);
                selection.frame_id = frame.frame_id;
                selection.frame_state = frame.summary.state;
            }
        }
        self.refresh_selected_genome_slot();
        self.checkpoints_sync_context();
        self.summary_history.push_back(SummarySample {
            tick: frame.tick,
            cell_count: frame.summary.cell_count,
            bond_count: frame.summary.bond_count,
            field_tile_count: frame.summary.field_tile_count,
        });
        if self.summary_history.len() > MAX_SUMMARY_HISTORY {
            self.summary_history.pop_front();
        }
        if first_or_context_changed {
            // Fit the real scheduler world (near-origin 32x32 field units)
            // instead of the older synthetic demo frame region.
            self.pending_fit = Some(frame_world_bounds(&frame));
            let _ = self.apply_pending_fit();
        }
    }

    fn on_animation_frame(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.poll_bridge(now);
        let running = self.bridge.status().state == SimState::Running;
        self.frames.advance(now, running);

        if let Some(previous) = self.last_animation_at {
            let dt_ms = now.saturating_duration_since(previous).as_secs_f32() * 1000.0;
            if running && (0.1..1000.0).contains(&dt_ms) {
                if self.stats.frame_ema_ms <= 0.0 {
                    self.stats.frame_ema_ms = dt_ms;
                } else {
                    self.stats.frame_ema_ms += (dt_ms - self.stats.frame_ema_ms) * 0.08;
                }
                self.stats.fps = if self.stats.frame_ema_ms > 0.0 {
                    1000.0 / self.stats.frame_ema_ms
                } else {
                    0.0
                };
            }
        }
        self.last_animation_at = Some(now);
        if !running {
            self.stats.fps = 0.0;
            self.stats.frame_ema_ms = 0.0;
        }
        {
            let shared = self.shared.borrow();
            self.stats.viewport_cpu_ms = shared.last_cpu_ms;
            self.stats.breakdown_ms = shared.last_breakdown_ms;
        }
        self.stats.frames += 1;
        self.poll_requested = false;
        if self.pending_cell_query.is_some()
            || self.pending_cell_query_retry.is_some()
            || self.pending_fit.is_some()
            || self.has_pending_debug_work()
            || self.checkpoints_has_pending_work()
            || self.timeline_has_pending_work()
            || self.world_browser_has_pending_work()
            || self.ai_activity_has_pending_work()
            || self.v2_has_pending_work()
        {
            self.poll_requested = true;
        }

        if self.stats.frames.is_multiple_of(LOG_EVERY_FRAMES) {
            self.log_perf();
        }
        cx.notify();
    }

    fn log_perf(&self) {
        let status = self.bridge.status();
        let shared = self.shared.borrow();
        let (visible, near, mid, far, rendered_bonds, view_alpha) = shared
            .frame
            .as_ref()
            .map(|frame| {
                (
                    frame.visible_cell_count(),
                    frame.lod_counts.near,
                    frame.lod_counts.mid,
                    frame.lod_counts.far,
                    frame.bonds.len(),
                    frame.alpha,
                )
            })
            .unwrap_or((0, 0, 0, 0, 0, self.frames.alpha));
        let zoom = shared.camera.zoom();
        let [build_ms, grid_ms, bonds_ms, cells_ms] = self.stats.breakdown_ms;
        let cells = self
            .frames
            .current_frame
            .as_ref()
            .map(|frame| frame.summary.cell_count)
            .unwrap_or(0);
        let bond_count = self
            .frames
            .current_frame
            .as_ref()
            .map(|frame| frame.summary.bond_count)
            .unwrap_or(0);
        let current_tick = self
            .frames
            .current_frame
            .as_ref()
            .map(|frame| frame.tick)
            .unwrap_or(0);
        let previous_tick = self
            .frames
            .previous_frame
            .as_ref()
            .map(|frame| frame.tick)
            .unwrap_or(current_tick);
        eprintln!(
            "[vitagene-desktop] simbridge source=\"{}\" state={} speed={}/{} tick={} frame_id={} cells={} bonds={} visible={} lod_near/mid/far={}/{}/{} rendered_bonds={} alpha={:.2} interp_tick={}→{} zoom={:.2} fps={:.1} frame_ms={:.2} viewport_cpu_ms={:.2} [build={:.2} grid={:.2} bonds={:.2} cells={:.2}] gaps={} coalesced={} stale={} delivered={} notices_errors={}",
            status.source_label,
            status.state_label(),
            status.speed_numerator,
            status.speed_denominator,
            status.tick,
            status
                .last_frame_id
                .map(|id| format!("#{id}"))
                .unwrap_or_else(|| "—".to_string()),
            cells,
            bond_count,
            visible,
            near,
            mid,
            far,
            rendered_bonds,
            view_alpha,
            previous_tick,
            current_tick,
            zoom,
            self.stats.fps,
            self.stats.frame_ema_ms,
            self.stats.viewport_cpu_ms,
            build_ms,
            grid_ms,
            bonds_ms,
            cells_ms,
            status.frame_gap_count,
            status.coalesced_frames,
            status.stale_frames,
            status.frames_delivered,
            status.command_errors,
        );
    }

    // ----------------------------------------------------------------------
    // Camera / selection helpers
    // ----------------------------------------------------------------------

    fn fit_world_to_bounds(&mut self, cx: &mut Context<Self>) {
        let bounds = self
            .frames
            .current_frame
            .as_ref()
            .map(|frame| frame_world_bounds(frame))
            .unwrap_or(WORLD_BOUNDS);
        let fitted = self.shared.borrow_mut().fit_bounds(bounds, 0.04);
        if fitted {
            self.shared.borrow_mut().hover = None;
            cx.notify();
        }
    }

    fn focus_selection(&mut self, cx: &mut Context<Self>) {
        let target = {
            let shared = self.shared.borrow();
            let Some(selection) = shared.selection.as_ref() else {
                return;
            };
            let current = self
                .frames
                .current_frame
                .as_ref()
                .and_then(|frame| find_cell(frame, selection.reference.cell_id))
                .map(|cell| (cell.x_q16_16, cell.y_q16_16));
            let (x_raw, y_raw) =
                current.unwrap_or((selection.cell.x_q16_16, selection.cell.y_q16_16));
            (fixed_to_f32(x_raw), fixed_to_f32(y_raw))
        };
        {
            let mut shared = self.shared.borrow_mut();
            shared.camera.set_center(Vec2::new(target.0, target.1));
            if shared.camera.zoom() < FOCUS_MIN_ZOOM {
                shared.camera.set_zoom(FOCUS_MIN_ZOOM);
            }
            shared.camera_fitted = true;
        }
        cx.notify();
    }

    fn reset_zoom(&mut self, cx: &mut Context<Self>) {
        let changed = {
            let mut shared = self.shared.borrow_mut();
            let changed = shared.camera.set_zoom(1.0);
            shared.camera_fitted = true;
            changed
        };
        if changed {
            cx.notify();
        }
    }

    fn pan_view_pixels(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        {
            let mut shared = self.shared.borrow_mut();
            shared.camera.pan_by_screen_delta(dx, dy);
            shared.camera_fitted = true;
        }
        cx.notify();
    }

    fn select_cell(&mut self, cell_id: u64) {
        let Some(frame) = self.frames.current_frame.clone() else {
            return;
        };
        let Some(cell) = find_cell(&frame, cell_id).copied() else {
            return;
        };
        let bond_count = cell_bond_count(&frame, cell_id);
        let state = SelectionState {
            reference: SelectionRef::from_frame(&frame, cell_id),
            cell,
            bond_count,
            frame_id: frame.frame_id,
            frame_state: frame.summary.state,
        };
        self.reset_cell_query_state();
        self.reset_genome_view();
        self.debugger_v2.reset_vm();
        self.shared.borrow_mut().selection = Some(state);
        // Selection changes snap visual interpolation to the committed frame.
        self.snap_interpolation();
        self.maybe_query_cell_details(Instant::now());
        self.maybe_query_cell_vm();
        self.sync_trace_for_selection_change(Some(cell_id));
    }

    fn clear_selection_inner(&mut self, cx: &mut Context<Self>) {
        let had_selection = {
            let mut shared = self.shared.borrow_mut();
            let had = shared.selection.take().is_some();
            shared.hover = None;
            had
        };
        self.reset_cell_query_state();
        self.reset_genome_view();
        self.debugger_v2.reset_vm();
        self.sync_trace_for_selection_change(None);
        if had_selection {
            self.snap_interpolation();
            cx.notify();
        }
    }

    // ----------------------------------------------------------------------
    // Keyboard handlers (root focus only; skips text inputs by focus guard)
    // ----------------------------------------------------------------------

    fn on_root_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Never intercept keys when focus is not the lab root (e.g. a future
        // text input / gene editor focused inside the workspace).
        if !self.focus_handle.is_focused(window) {
            return;
        }
        let modifiers = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        let lower = key.to_ascii_lowercase();
        // Global UI shortcuts (explicitly whitelisted; other Ctrl shortcuts
        // remain ignored by the root handler, see desktop_tests).
        if modifiers.control && !modifiers.alt && !modifiers.platform {
            if modifiers.shift && lower == "p" {
                self.toggle_command_palette(cx);
                cx.stop_propagation();
                return;
            }
            if modifiers.shift && lower == "w" {
                self.open_world_wizard(cx);
                cx.stop_propagation();
                return;
            }
            if modifiers.shift && lower == "l" {
                self.ui.toggle_language();
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if modifiers.shift && lower == "g" {
                self.open_genome_lab(cx);
                cx.stop_propagation();
                return;
            }
            if modifiers.shift && lower == "k" {
                self.open_checkpoints(cx);
                cx.stop_propagation();
                return;
            }
            if modifiers.shift && lower == "i" {
                self.open_interventions(cx);
                cx.stop_propagation();
                return;
            }
            if modifiers.shift && lower == "t" {
                self.open_timeline(cx);
                cx.stop_propagation();
                return;
            }
            if modifiers.shift && lower == "b" {
                self.open_world_browser(cx);
                cx.stop_propagation();
                return;
            }
            if modifiers.shift && lower == "a" {
                self.open_ai_activity(cx);
                cx.stop_propagation();
                return;
            }
            if !modifiers.shift
                && lower == "s"
                && self.ui.overlay == Overlay::GenomeLab
                && !self.genome_lab.apply_state().open
            {
                self.genome_lab_save_draft(cx);
                cx.stop_propagation();
                return;
            }
            if !modifiers.shift && lower == "s" && self.ui.overlay == Overlay::Checkpoints {
                self.checkpoints_save_action(cx);
                cx.stop_propagation();
                return;
            }
            if !modifiers.shift && (key == "," || lower == "comma") {
                self.open_settings(cx);
                cx.stop_propagation();
                return;
            }
            return;
        }
        if modifiers.alt || modifiers.platform {
            return;
        }
        if key == "f1" {
            self.ui.onboarding.toggle();
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if self.ui.overlay != Overlay::None {
            match self.ui.overlay {
                Overlay::CommandPalette => match key {
                    "escape" => self.close_overlay(cx),
                    "up" => {
                        let count = self.filtered_palette_entries().len();
                        self.ui.palette.clamp_selection(count);
                        self.ui.palette.move_selection(-1, count);
                        cx.notify();
                    }
                    "down" => {
                        let count = self.filtered_palette_entries().len();
                        self.ui.palette.clamp_selection(count);
                        self.ui.palette.move_selection(1, count);
                        cx.notify();
                    }
                    "enter" => self.invoke_palette_selected(cx),
                    "backspace" => {
                        self.ui.palette.backspace();
                        cx.notify();
                    }
                    "space" => {
                        if !event.is_held {
                            self.ui.palette.push_char(' ');
                            cx.notify();
                        }
                    }
                    _ => {
                        let text = event.keystroke.key_char.as_deref().unwrap_or(key);
                        if text.chars().count() == 1
                            && !event.is_held
                            && let Some(ch) = text.chars().next()
                        {
                            self.ui.palette.push_char(ch);
                            cx.notify();
                        }
                    }
                },
                Overlay::Settings => {
                    if key == "escape" {
                        self.close_overlay(cx);
                    }
                }
                Overlay::WorldWizard => {
                    if key == "escape" {
                        self.ui.wizard.active_config_field = None;
                        self.close_overlay(cx);
                    } else if self.ui.wizard.step == WizardStep::WorldConfig {
                        let edit_key = event.keystroke.key_char.as_deref().unwrap_or(key);
                        if self.ui.wizard.edit_active_field(edit_key) {
                            cx.notify();
                        }
                    }
                }
                Overlay::GenomeLab => {
                    self.genome_lab_handle_key(event, cx);
                }
                Overlay::Checkpoints => {
                    self.checkpoints_handle_key(event, cx);
                }
                Overlay::Interventions => {
                    self.interventions_handle_key(event, cx);
                }
                Overlay::Timeline => {
                    self.timeline_handle_key(event, cx);
                }
                Overlay::WorldBrowser => {
                    self.world_browser_handle_key(event, cx);
                }
                Overlay::AiActivity => {
                    self.ai_activity_handle_key(event, cx);
                }
                Overlay::None => {}
            }
            cx.stop_propagation();
            return;
        }
        if key == "tab" {
            self.cycle_focus_region(!modifiers.shift, cx);
            cx.stop_propagation();
            return;
        }
        if self.ui.focus.focused() == FocusRegion::Inspector {
            match key {
                "up" => {
                    self.move_inspector_section_focus(false, cx);
                    cx.stop_propagation();
                    return;
                }
                "down" => {
                    self.move_inspector_section_focus(true, cx);
                    cx.stop_propagation();
                    return;
                }
                "enter" => {
                    let visible = self.visible_inspector_sections();
                    let target = if visible.contains(&self.ui.inspector_section_focus) {
                        Some(self.ui.inspector_section_focus)
                    } else {
                        visible.first().copied()
                    };
                    if let Some(section) = target {
                        self.toggle_inspector_section(section, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "left" => {
                    let step = self.metrics().resize_step_logical();
                    self.resize_inspector_by(step, cx);
                    cx.stop_propagation();
                    return;
                }
                "right" => {
                    let step = self.metrics().resize_step_logical();
                    self.resize_inspector_by(-step, cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        if self.ui.focus.focused() == FocusRegion::Timeline {
            match key {
                "up" => {
                    let step = self.metrics().resize_step_logical();
                    self.resize_timeline_by(step, cx);
                    cx.stop_propagation();
                    return;
                }
                "down" => {
                    let step = self.metrics().resize_step_logical();
                    self.resize_timeline_by(-step, cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        match key {
            "space" => {
                if event.is_held {
                    return;
                }
                self.space_down = true;
                self.space_toggle_armed = true;
                self.space_dragging = false;
                cx.stop_propagation();
            }
            "f" => {
                self.focus_selection(cx);
                cx.stop_propagation();
            }
            "home" => {
                self.fit_world_to_bounds(cx);
                cx.stop_propagation();
            }
            "0" => {
                self.reset_zoom(cx);
                cx.stop_propagation();
            }
            "escape" => {
                self.clear_selection_inner(cx);
                cx.stop_propagation();
            }
            "up" | "down" | "left" | "right" => {
                let step = ARROW_PAN_STEP_PX * if modifiers.shift { 1.8 } else { 1.0 };
                let (dx, dy) = match key {
                    "left" => (step, 0.0),
                    "right" => (-step, 0.0),
                    "up" => (0.0, step),
                    "down" => (0.0, -step),
                    _ => (0.0, 0.0),
                };
                self.pan_view_pixels(dx, dy, cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn on_root_key_up(&mut self, event: &KeyUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key != "space" {
            return;
        }
        let was_down = self.space_down;
        let toggle = self.space_toggle_armed && !self.space_dragging;
        self.space_down = false;
        self.space_toggle_armed = false;
        self.space_dragging = false;
        if was_down && toggle {
            // Short Space press: toggle Play/Pause. Space+drag consumes it.
            self.toggle_play_inner(cx);
        }
        cx.stop_propagation();
    }

    // ----------------------------------------------------------------------
    // Panel resize handles (drag + keyboard alternatives)
    // ----------------------------------------------------------------------

    fn start_panel_drag(
        &mut self,
        kind: PanelDragKind,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button != MouseButton::Left {
            return;
        }
        window.focus(&self.focus_handle, cx);
        self.ui.focus.set(match kind {
            PanelDragKind::Inspector => FocusRegion::Inspector,
            PanelDragKind::Timeline => FocusRegion::Timeline,
        });
        self.drag = None;
        self.panel_drag = Some(PanelDragState {
            kind,
            start_x: event.position.x.as_f32(),
            start_y: event.position.y.as_f32(),
            start_inspector_width: self.ui.layout.inspector_width,
            start_timeline_height: self.ui.layout.timeline_height,
        });
        cx.stop_propagation();
        cx.notify();
    }

    fn on_inspector_resize_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_panel_drag(PanelDragKind::Inspector, event, window, cx);
    }

    fn on_timeline_resize_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_panel_drag(PanelDragKind::Timeline, event, window, cx);
    }

    fn on_root_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.panel_drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.panel_drag = None;
            self.sync_ui_session_file();
            cx.notify();
            return;
        }
        let scale = self.metrics().factor().max(0.01);
        match drag.kind {
            PanelDragKind::Inspector => {
                // Inspector sits on the right: dragging left widens it.
                let delta = (event.position.x.as_f32() - drag.start_x) / scale;
                self.ui
                    .layout
                    .set_inspector_width(drag.start_inspector_width - delta);
            }
            PanelDragKind::Timeline => {
                // Timeline sits at the bottom: dragging up makes it taller.
                let delta = (event.position.y.as_f32() - drag.start_y) / scale;
                self.ui
                    .layout
                    .set_timeline_height(drag.start_timeline_height - delta);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn finish_panel_drag(&mut self, cx: &mut Context<Self>) {
        if self.panel_drag.take().is_some() {
            self.sync_ui_session_file();
            cx.notify();
        }
    }

    fn on_root_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button == MouseButton::Left && self.panel_drag.is_some() {
            self.panel_drag = None;
            self.sync_ui_session_file();
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn on_root_mouse_up_out(
        &mut self,
        event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button == MouseButton::Left {
            self.finish_panel_drag(cx);
        }
    }

    /// Visible right-panel drag strip; also reachable via Inspector focus
    /// with Left/Right arrow keys.
    fn inspector_resize_handle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.ui.language;
        let active = self
            .panel_drag
            .is_some_and(|drag| drag.kind == PanelDragKind::Inspector);
        div()
            .id("inspector-resize-handle")
            .w(px(self.metrics().drag_handle_thickness()))
            .h_full()
            .flex_none()
            .cursor(CursorStyle::ResizeLeftRight)
            .bg(rgb(if active { CYAN } else { LINE }))
            .hover(|style| style.bg(rgb(CYAN)))
            .aria_label(tr(lang, "layout.resize.inspector"))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(Self::on_inspector_resize_mouse_down),
            )
    }

    /// Visible timeline drag strip; also reachable via Timeline focus with
    /// Up/Down arrow keys.
    fn timeline_resize_handle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.ui.language;
        let active = self
            .panel_drag
            .is_some_and(|drag| drag.kind == PanelDragKind::Timeline);
        div()
            .id("timeline-resize-handle")
            .h(px(self.metrics().drag_handle_thickness()))
            .w_full()
            .flex_none()
            .cursor(CursorStyle::ResizeUpDown)
            .bg(rgb(if active { CYAN } else { LINE }))
            .hover(|style| style.bg(rgb(CYAN)))
            .aria_label(tr(lang, "layout.resize.timeline"))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(Self::on_timeline_resize_mouse_down),
            )
    }

    // ----------------------------------------------------------------------
    // Viewport input handlers (local coordinates, screen-space picking)
    // ----------------------------------------------------------------------

    fn on_viewport_mouse_down_left(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        let Some(local) = self.local_point(event.position) else {
            return;
        };
        let space_pan = self.space_down;
        if space_pan {
            self.space_dragging = true;
            self.space_toggle_armed = false;
        }
        self.drag = Some(DragState {
            last: local,
            total_moved: 0.0,
            mode: if space_pan {
                DragMode::Pan
            } else {
                DragMode::Click
            },
            button: MouseButton::Left,
            moved: false,
            space_pan,
        });
    }

    fn on_viewport_mouse_down_middle(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        let Some(local) = self.local_point(event.position) else {
            return;
        };
        self.drag = Some(DragState {
            last: local,
            total_moved: 0.0,
            mode: DragMode::Pan,
            button: MouseButton::Middle,
            moved: false,
            space_pan: false,
        });
    }

    fn on_viewport_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.panel_drag.is_some() {
            return;
        }
        let Some(local) = self.local_point(event.position) else {
            return;
        };
        if event.pressed_button.is_none() {
            self.drag = None;
        }
        let mut pan_delta: Option<(f32, f32)> = None;
        let mut dragging = false;
        if let Some(drag) = self.drag.as_mut()
            && event.pressed_button == Some(drag.button)
        {
            dragging = true;
            let dx = local.x - drag.last.x;
            let dy = local.y - drag.last.y;
            drag.last = local;
            drag.total_moved += (dx * dx + dy * dy).sqrt();
            match drag.mode {
                DragMode::Pan => {
                    if dx != 0.0 || dy != 0.0 {
                        pan_delta = Some((dx, dy));
                    }
                }
                DragMode::Click => {
                    if drag.total_moved > CLICK_DRAG_THRESHOLD_PX {
                        drag.moved = true;
                    }
                }
            }
        }
        if let Some((dx, dy)) = pan_delta {
            let mut shared = self.shared.borrow_mut();
            shared.camera.pan_by_screen_delta(dx, dy);
            shared.camera_fitted = true;
            drop(shared);
            cx.notify();
            return;
        }
        if dragging {
            return;
        }

        // Not dragging: hover picks through the latest `ViewFrame` picking index
        // (deterministic nearest-then-smallest-id tie-break lives in vitagene-render).
        let hit = {
            let shared = self.shared.borrow();
            if shared.local_in_bounds(local) {
                shared
                    .frame
                    .as_ref()
                    .and_then(|frame| frame.pick(local))
                    .map(|pick| pick.cell_id)
            } else {
                None
            }
        };
        let changed = {
            let mut shared = self.shared.borrow_mut();
            if shared.hover != hit {
                shared.hover = hit;
                true
            } else {
                false
            }
        };
        if changed {
            cx.notify();
        }
    }

    fn on_viewport_mouse_up_left(
        &mut self,
        event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        if drag.button != MouseButton::Left {
            self.drag = Some(drag);
            return;
        }
        if drag.mode == DragMode::Pan || drag.space_pan || drag.moved {
            return;
        }
        let Some(local) = self.local_point(event.position) else {
            return;
        };
        let hit = {
            let shared = self.shared.borrow();
            if shared.local_in_bounds(local) {
                shared
                    .frame
                    .as_ref()
                    .and_then(|frame| frame.pick(local))
                    .map(|pick| pick.cell_id)
            } else {
                None
            }
        };
        if event.modifiers.control {
            // Ctrl+LMB removes the clicked cell if it is the selected one.
            let selected_id = self
                .shared
                .borrow()
                .selection
                .as_ref()
                .map(SelectionState::cell_id);
            if hit.is_some() && hit == selected_id {
                self.clear_selection_inner(cx);
            }
            return;
        }
        match hit {
            Some(cell_id) => {
                self.select_cell(cell_id);
                self.shared.borrow_mut().hover = Some(cell_id);
                cx.notify();
            }
            None => {
                if self.shared.borrow().selection.is_some() {
                    self.clear_selection_inner(cx);
                }
            }
        }
    }

    fn on_viewport_mouse_up_middle(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        if self
            .drag
            .as_ref()
            .is_some_and(|drag| drag.button == MouseButton::Middle)
        {
            self.drag = None;
        }
    }

    fn on_viewport_mouse_up_out_left(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        if self
            .drag
            .as_ref()
            .is_some_and(|drag| drag.button == MouseButton::Left)
        {
            self.drag = None;
        }
    }

    fn on_viewport_mouse_up_out_middle(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        if self
            .drag
            .as_ref()
            .is_some_and(|drag| drag.button == MouseButton::Middle)
        {
            self.drag = None;
        }
    }

    fn on_viewport_scroll(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(local) = self.local_point(event.position) else {
            return;
        };
        let steps = match event.delta {
            ScrollDelta::Lines(delta) => delta.y,
            ScrollDelta::Pixels(delta) => delta.y.as_f32() / 48.0,
        };
        if !steps.is_finite() || steps == 0.0 {
            return;
        }
        let steps = if event.modifiers.control {
            steps * 0.25
        } else {
            steps
        };
        let mut shared = self.shared.borrow_mut();
        let view_size = shared.view_size;
        if !view_size.is_valid() {
            return;
        }
        // Zoom toward the cursor, clamped to the viewport so edge scrolling
        // still anchors sensibly.
        let cursor = Vec2::new(
            local.x.clamp(0.0, view_size.width),
            local.y.clamp(0.0, view_size.height),
        );
        if shared.camera.zoom_by_steps(steps, cursor, view_size) {
            shared.camera_fitted = true;
            drop(shared);
            cx.notify();
        }
    }

    fn on_viewport_pinch(
        &mut self,
        event: &PinchEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(local) = self.local_point(event.position) else {
            return;
        };
        let mut shared = self.shared.borrow_mut();
        let view_size = shared.view_size;
        if !view_size.is_valid() {
            return;
        }
        let factor = (1.0 + event.delta).clamp(0.1, 10.0);
        let cursor = Vec2::new(
            local.x.clamp(0.0, view_size.width),
            local.y.clamp(0.0, view_size.height),
        );
        if shared.camera.zoom_at_screen(cursor, factor, view_size) {
            shared.camera_fitted = true;
            drop(shared);
            cx.notify();
        }
    }

    // ----------------------------------------------------------------------
    // Reusable UI pieces
    // ----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn pill_button(
        id: &'static str,
        label: impl Into<SharedString>,
        active: bool,
        accent: u32,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut VitageneDesktop, &mut Window, &mut Context<VitageneDesktop>) + 'static,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .gap_2()
            .px_3()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(if active { rgb(accent) } else { rgb(LINE) })
            .bg(if active { rgb(0x0E2635) } else { rgb(0x0A131D) })
            .text_xs()
            .text_color(if active { rgb(accent) } else { rgb(MUTED) })
            .cursor_pointer()
            .hover(|style| style.bg(rgb(0x12283A)))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                window.focus(&this.focus_handle, cx);
                on_click(this, window, cx);
            }))
            .child(label.into())
    }

    #[allow(clippy::too_many_arguments)]
    fn compact_button(
        id: &'static str,
        label: impl Into<SharedString>,
        active: bool,
        accent: u32,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut VitageneDesktop, &mut Window, &mut Context<VitageneDesktop>) + 'static,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(if active { rgb(accent) } else { rgb(LINE) })
            .bg(if active { rgb(0x0E2635) } else { rgb(0x0A131D) })
            .text_xs()
            .text_color(if active { rgb(accent) } else { rgb(MUTED) })
            .cursor_pointer()
            .hover(|style| style.bg(rgb(0x12283A)))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                window.focus(&this.focus_handle, cx);
                on_click(this, window, cx);
            }))
            .child(label.into())
    }

    fn metric_row(
        label: impl Into<SharedString>,
        value: impl Into<SharedString>,
    ) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .py(scaled_rem(BASE_METRIC_ROW_PADDING_Y_PX))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(label.into()),
            )
            .child(
                div()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .text_xs()
                    .text_color(rgb(TEXT))
                    .text_right()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(value.into()),
            )
    }

    /// Energy row with explicit raw / `u` / `E` units (`1u = 256 raw`,
    /// `1E = 65536 raw`). The bar is the normalized `E` value for display only.
    fn energy_row(lang: Language, raw: i32) -> impl IntoElement {
        let e_value = raw as f32 / 65536.0;
        let u_value = raw as f32 / 256.0;
        let bar_fraction = e_value.clamp(0.0, 1.0);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .py(scaled_rem(BASE_METRIC_ROW_PADDING_Y_PX))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "inspector.energy")),
                    )
                    .child(
                        div()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .text_right()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(format!("E {e_value:.4} · u {u_value:.2} · raw {raw}")),
                    ),
            )
            .child(
                div()
                    .h(scaled_rem(BASE_ENERGY_BAR_PX))
                    .w_full()
                    .rounded_full()
                    .bg(rgb(0x0E1F2C))
                    .child(
                        div()
                            .h(scaled_rem(BASE_ENERGY_BAR_PX))
                            .w(relative(bar_fraction.max(0.02)))
                            .rounded_full()
                            .bg(rgb(AMBER)),
                    ),
            )
    }

    fn overlay_chip() -> Div {
        div()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgba(0x060C14E6))
    }

    /// Visual status cue duplicated by glyph, text and border style so state is
    /// never communicated by color alone (docs/06 §6.6, T17).
    fn state_visual(status: &BridgeStatus) -> StateVisual {
        let label = status.state_label();
        if status.pending_any() {
            return StateVisual {
                label,
                glyph: "…",
                color: CYAN,
                dashed: true,
            };
        }
        let cue = cue_for_sim_state(status.state);
        StateVisual {
            label,
            glyph: cue.glyph,
            color: cue.color,
            dashed: cue.dashed,
        }
    }

    fn is_synthetic_source(status: &BridgeStatus) -> bool {
        status.source_label == "SYNTHETIC DEMO"
    }

    /// Source badge with an explicit glyph and label; synthetic fallback also
    /// uses a dashed border instead of amber color alone.
    fn source_visual(status: &BridgeStatus) -> SourceVisual {
        if Self::is_synthetic_source(status) {
            SourceVisual {
                glyph: "◇",
                text: "SYNTHETIC DEMO · NOT SIM CORE".to_string(),
                color: AMBER,
                border: 0x4A3A1A,
                bg: 0x1A1408,
                dashed: true,
            }
        } else {
            SourceVisual {
                glyph: "◆",
                text: format!("{} · LIVE", status.source_label),
                color: TEAL,
                border: 0x1C4A3A,
                bg: 0x0A1A16,
                dashed: false,
            }
        }
    }

    fn selection_visual(current_present: bool, stale: bool) -> SelectionVisual {
        if !current_present {
            SelectionVisual {
                glyph: "✖",
                label: "DEAD / NOT IN CURRENT FRAME",
                color: AMBER,
                dashed: true,
            }
        } else if stale {
            SelectionVisual {
                glyph: "◐",
                label: "STALE SNAPSHOT · showing selection data",
                color: AMBER,
                dashed: true,
            }
        } else {
            SelectionVisual {
                glyph: "✓",
                label: "LIVE · current frame",
                color: TEAL,
                dashed: false,
            }
        }
    }

    #[cfg(test)]
    fn inspector_empty_state(has_frame: bool, total_cells: usize) -> (&'static str, &'static str) {
        if !has_frame {
            (
                "EMPTY · NO FRAME YET",
                "Waiting for the first SimFrameV1 frame — there are no cells to inspect.",
            )
        } else if total_cells == 0 {
            (
                "EMPTY WORLD · 0 CELLS",
                "The current SimFrameV1 has no cells; nothing can be selected in the inspector.",
            )
        } else {
            (
                "No selection",
                "Click a cell in the viewport — the inspector shows its SimFrameV1 snapshot cell and committed GetCell details.",
            )
        }
    }

    fn bridge_error_notice(status: &BridgeStatus) -> Option<String> {
        if let Some(error) = &status.last_error {
            let retry = if error.retryable {
                "retryable"
            } else {
                "non-retryable"
            };
            return Some(format!(
                "⚠ ERROR · {} · {} · {retry}",
                error.code.name(),
                i18n::sanitize_display(&error.detail)
            ));
        }
        if status.worker_stopped {
            return Some(
                "⚠ NO CONNECTION · SimBridge worker stopped · last valid frame stays visible"
                    .to_string(),
            );
        }
        if status.state == SimState::Error {
            return Some(
                "⚠ ERROR · simulation entered error state · last valid frame stays visible"
                    .to_string(),
            );
        }
        None
    }

    #[cfg(test)]
    fn empty_world_notice(has_frame: bool, total_cells: usize) -> Option<String> {
        (has_frame && total_cells == 0).then(|| {
            "◇ EMPTY FRAME · SimFrameV1 has 0 cells · nothing to pick or inspect".to_string()
        })
    }

    #[cfg(test)]
    fn hover_status_text(has_frame: bool, total_cells: usize, hover: Option<u64>) -> String {
        if !has_frame {
            "NO FRAME · PICKING UNAVAILABLE".to_string()
        } else if total_cells == 0 {
            "EMPTY FRAME · 0 CELLS · NOTHING TO PICK".to_string()
        } else if let Some(id) = hover {
            format!("HOVER · CELL #{id} · CLICK TO SELECT")
        } else {
            "PICKING READY · CPU INDEX · DETERMINISTIC TIE-BREAK".to_string()
        }
    }

    // ----------------------------------------------------------------------
    // Layout sections
    // ----------------------------------------------------------------------

    fn top_bar(&self, hud: &Hud, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.ui.language;
        let status = &hud.status;
        let state_visual = Self::state_visual(status);
        let source_visual = Self::source_visual(status);
        let mode = self
            .ui
            .session_intent
            .as_ref()
            .map(|intent| intent.mode)
            .unwrap_or(self.ui.wizard.mode);
        let mut state_chip = div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .rounded_full()
            .border_1()
            .border_color(rgb(state_visual.color))
            .bg(rgb(0x0A131D))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(state_visual.color))
                    .child(state_visual.glyph),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(state_visual.color))
                    .child(format!(
                        "{} · {}",
                        tr(lang, "top.state"),
                        state_visual.label
                    )),
            );
        if state_visual.dashed {
            state_chip = state_chip.border_dashed();
        }
        let mut source_chip = div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .rounded_full()
            .border_1()
            .border_color(rgb(source_visual.border))
            .bg(rgb(source_visual.bg))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(source_visual.color))
                    .child(source_visual.glyph),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(source_visual.color))
                    .child(source_visual.text.clone()),
            );
        if source_visual.dashed {
            source_chip = source_chip.border_dashed();
        }
        let world_hex = status
            .world_id
            .map(|id| short_hex(&id.to_hex(), 8))
            .unwrap_or_else(|| "—".to_string());
        div()
            .h(px(self.metrics().top_bar_height()))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px_4()
            .bg(rgb(PANEL_ALT))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child("VITAGENE"),
                    )
                    .child(div().text_xs().text_color(rgb(MUTED)).child("//"))
                    .child(div().text_sm().text_color(rgb(TEXT)).child(format!(
                        "{} {} · {} {} · {} {} · {} {}",
                        tr(lang, "top.world"),
                        world_hex,
                        tr(lang, "top.epoch"),
                        status.world_epoch.unwrap_or(0),
                        tr(lang, "top.tick"),
                        status.tick,
                        tr(lang, "top.mode"),
                        mode.canonical_name(),
                    )))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "app.subtitle")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Self::compact_button(
                        "open-world-wizard",
                        tr(lang, "btn.new_world"),
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.open_world_wizard(cx),
                    ))
                    .child(Self::compact_button(
                        "open-command-palette",
                        tr(lang, "btn.palette"),
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.toggle_command_palette(cx),
                    ))
                    .child(Self::compact_button(
                        "open-settings",
                        tr(lang, "btn.settings"),
                        self.ui.overlay == Overlay::Settings,
                        CYAN,
                        cx,
                        |this, _window, cx| this.open_settings(cx),
                    ))
                    .child(Self::compact_button(
                        "toggle-onboarding",
                        tr(lang, "btn.guide"),
                        !self.ui.onboarding.dismissed,
                        CYAN,
                        cx,
                        |this, _window, cx| {
                            this.ui.onboarding.toggle();
                            cx.notify();
                        },
                    ))
                    .child(state_chip)
                    .child(source_chip)
                    .child(
                        div()
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .border_1()
                            .border_color(rgb(LINE))
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("GPUI 0.3"),
                    ),
            )
    }

    fn rail_button(label: &'static str, active: bool, metrics: UiMetrics) -> impl IntoElement {
        let (bg, border, fg) = if active {
            (rgb(0x0E2635), rgb(CYAN), rgb(CYAN))
        } else {
            (rgb(0x0B141F), rgb(LINE), rgb(MUTED))
        };

        div()
            .size(px(metrics.rail_button_size()))
            .flex()
            .justify_center()
            .items_center()
            .rounded_md()
            .border_1()
            .border_color(border)
            .bg(bg)
            .text_xs()
            .text_color(fg)
            .child(label)
    }

    fn left_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let button_size = self.metrics().rail_button_size();
        let genome_active = self.ui.overlay == Overlay::GenomeLab;
        let genome_button = div()
            .id("rail-genome-lab")
            .size(px(button_size))
            .flex()
            .justify_center()
            .items_center()
            .rounded_md()
            .border_1()
            .border_color(if genome_active { rgb(CYAN) } else { rgb(LINE) })
            .bg(if genome_active {
                rgb(0x0E2635)
            } else {
                rgb(0x0B141F)
            })
            .text_xs()
            .text_color(if genome_active { rgb(CYAN) } else { rgb(MUTED) })
            .cursor_pointer()
            .hover(|style| style.bg(rgb(0x12283A)))
            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                this.open_genome_lab(cx);
            }))
            .child("G");
        let interventions_active = self.ui.overlay == Overlay::Interventions;
        let interventions_button = div()
            .id("rail-interventions")
            .size(px(button_size))
            .flex()
            .justify_center()
            .items_center()
            .rounded_md()
            .border_1()
            .border_color(if interventions_active {
                rgb(CYAN)
            } else {
                rgb(LINE)
            })
            .bg(if interventions_active {
                rgb(0x0E2635)
            } else {
                rgb(0x0B141F)
            })
            .text_xs()
            .text_color(if interventions_active {
                rgb(CYAN)
            } else {
                rgb(MUTED)
            })
            .cursor_pointer()
            .hover(|style| style.bg(rgb(0x12283A)))
            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                this.open_interventions(cx);
            }))
            .child(tr(self.ui.language, "interventions.rail"));
        let checkpoints_active = self.ui.overlay == Overlay::Checkpoints;
        let checkpoints_button = div()
            .id("rail-checkpoints")
            .size(px(button_size))
            .flex()
            .justify_center()
            .items_center()
            .rounded_md()
            .border_1()
            .border_color(if checkpoints_active {
                rgb(CYAN)
            } else {
                rgb(LINE)
            })
            .bg(if checkpoints_active {
                rgb(0x0E2635)
            } else {
                rgb(0x0B141F)
            })
            .text_xs()
            .text_color(if checkpoints_active {
                rgb(CYAN)
            } else {
                rgb(MUTED)
            })
            .cursor_pointer()
            .hover(|style| style.bg(rgb(0x12283A)))
            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                this.open_checkpoints(cx);
            }))
            .child(tr(self.ui.language, "checkpoint.rail"));
        let timeline_active = self.ui.overlay == Overlay::Timeline;
        let timeline_button = div()
            .id("rail-timeline")
            .size(px(button_size))
            .flex()
            .justify_center()
            .items_center()
            .rounded_md()
            .border_1()
            .border_color(if timeline_active {
                rgb(CYAN)
            } else {
                rgb(LINE)
            })
            .bg(if timeline_active {
                rgb(0x0E2635)
            } else {
                rgb(0x0B141F)
            })
            .text_xs()
            .text_color(if timeline_active {
                rgb(CYAN)
            } else {
                rgb(MUTED)
            })
            .cursor_pointer()
            .hover(|style| style.bg(rgb(0x12283A)))
            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                this.open_timeline(cx);
            }))
            .child(tr(self.ui.language, "timeline.rail"));
        let world_browser_active = self.ui.overlay == Overlay::WorldBrowser;
        let world_browser_button = div()
            .id("rail-world-browser")
            .size(px(button_size))
            .flex()
            .justify_center()
            .items_center()
            .rounded_md()
            .border_1()
            .border_color(if world_browser_active {
                rgb(CYAN)
            } else {
                rgb(LINE)
            })
            .bg(if world_browser_active {
                rgb(0x0E2635)
            } else {
                rgb(0x0B141F)
            })
            .text_xs()
            .text_color(if world_browser_active {
                rgb(CYAN)
            } else {
                rgb(MUTED)
            })
            .cursor_pointer()
            .hover(|style| style.bg(rgb(0x12283A)))
            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                this.open_world_browser(cx);
            }))
            .child(tr(self.ui.language, "wb.rail"));
        let ai_activity_active = self.ui.overlay == Overlay::AiActivity;
        let ai_activity_button = div()
            .id("rail-ai-activity")
            .size(px(button_size))
            .flex()
            .justify_center()
            .items_center()
            .rounded_md()
            .border_1()
            .border_color(if ai_activity_active {
                rgb(CYAN)
            } else {
                rgb(LINE)
            })
            .bg(if ai_activity_active {
                rgb(0x0E2635)
            } else {
                rgb(0x0B141F)
            })
            .text_xs()
            .text_color(if ai_activity_active {
                rgb(CYAN)
            } else {
                rgb(MUTED)
            })
            .cursor_pointer()
            .hover(|style| style.bg(rgb(0x12283A)))
            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                this.open_ai_activity(cx);
            }))
            .child(tr(self.ui.language, "ai.rail"));
        div()
            .w(px(self.metrics().left_rail_width()))
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .py_4()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(LINE))
            .child(Self::rail_button("W", true, self.metrics()))
            .child(genome_button)
            .child(checkpoints_button)
            .child(timeline_button)
            .child(world_browser_button)
            .child(interventions_button)
            .child(ai_activity_button)
            .child(Self::rail_button("L", false, self.metrics()))
            .child(Self::rail_button("S", false, self.metrics()))
    }

    fn viewport_area(&self, hud: &Hud, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.ui.language;
        let metrics = self.metrics();
        let inset = metrics.viewport_inset();
        let element = WorldViewport::new(
            Rc::clone(&self.shared),
            Arc::clone(&self.frames.previous_snapshot),
            Arc::clone(&self.frames.current_snapshot),
            self.frames.alpha,
            Arc::clone(&self.atlas_image),
            LodConfig::default(),
        )
        .size_full();
        let cell_count = fmt_count(hud.total_cells);
        let bond_count = fmt_count(hud.total_bonds);
        let visible = fmt_count(hud.visible);
        let near = fmt_count(hud.near);
        let mid = fmt_count(hud.mid);
        let far = fmt_count(hud.far);

        let synthetic = Self::is_synthetic_source(&hud.status);
        let source_visual = Self::source_visual(&hud.status);
        let source_line = if synthetic {
            format!(
                "{} {}",
                source_visual.glyph,
                tr(lang, "viewport.source_synthetic")
            )
        } else {
            format!(
                "{} · {} · {}",
                source_visual.glyph,
                tr(lang, "viewport.source_live"),
                hud.status.source_label
            )
        };
        let mut top_left = Self::overlay_chip()
            .absolute()
            .top(px(inset))
            .left(px(inset))
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "viewport.title")),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(source_visual.color))
                    .child(source_line),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(if !hud.has_frame {
                        tr(lang, "viewport.waiting")
                    } else {
                        format!(
                            "{} {} · {} {} · {}",
                            cell_count,
                            tr(lang, "unit.cells"),
                            bond_count,
                            tr(lang, "unit.bonds"),
                            tr(lang, "viewport.target")
                                .replacen("{}", &DEFAULT_FRAME_RATE_HZ.to_string(), 1)
                                .replacen("{:.2}", &format!("{:.2}", hud.alpha), 1)
                        )
                    }),
            );
        if synthetic {
            top_left = top_left.border_dashed();
        } else if hud.color_mode == CellColorMode::ObservedBehavior
            && !self.shared.borrow().ecology.colors.is_empty()
        {
            top_left = top_left.child(self.ecology_panel(cx));
        }
        if let Some(error) = Self::bridge_error_notice(&hud.status) {
            top_left = top_left.child(div().text_xs().text_color(rgb(AMBER)).child(error));
        }
        if hud.has_frame && hud.total_cells == 0 {
            top_left = top_left.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "viewport.empty_notice")),
            );
        }

        let field_status_short = if hud.field_overlay.available {
            format!("✓ {}", hud.field_overlay.status)
        } else {
            tr(lang, "viewport.field_unavailable")
        };
        let top_right = Self::overlay_chip()
            .absolute()
            .top(px(inset))
            .right(px(inset))
            .flex()
            .flex_col()
            .items_end()
            .gap_1()
            .child(div().text_xs().text_color(rgb(CYAN)).child(format!(
                "{} {:.2}×",
                tr(lang, "viewport.zoom"),
                hud.zoom
            )))
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "{} {visible} · LOD N {near} / M {mid} / F {far}",
                tr(lang, "viewport.visible")
            )))
            .child(div().text_xs().text_color(rgb(CYAN)).child(format!(
                "{} {} {} · palette v{}",
                tr(lang, "viewport.visual"),
                hud.color_mode.glyph(),
                tr(lang, visual_mode_key(hud.color_mode)),
                CELL_PALETTE_VERSION
            )))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(if hud.field_overlay.available {
                        TEAL
                    } else {
                        MUTED
                    }))
                    .child(field_status_short),
            );

        let bottom_left = Self::overlay_chip()
            .absolute()
            .left(px(inset))
            .bottom(px(inset))
            .max_w(px(metrics.scaled(820.0)))
            .flex()
            .flex_col()
            .gap_1()
            .text_xs()
            .text_color(rgb(MUTED))
            .child(tr(lang, "viewport.controls_mouse"))
            .child(tr(lang, "viewport.controls_keys"));

        let hover_text = if !hud.has_frame {
            tr(lang, "viewport.no_frame")
        } else if hud.total_cells == 0 {
            tr(lang, "viewport.empty_frame")
        } else if let Some(id) = hud.hover {
            format!(
                "{} #{id} · {}",
                tr(lang, "viewport.hover_cell"),
                tr(lang, "viewport.click_select")
            )
        } else {
            tr(lang, "viewport.pick_ready")
        };
        let hover_border = if hud.hover.is_some() {
            rgb(CYAN)
        } else {
            rgb(LINE)
        };
        let picking_unavailable = !hud.has_frame || hud.total_cells == 0;
        let mut bottom_right = Self::overlay_chip()
            .absolute()
            .right(px(inset))
            .bottom(px(inset))
            .border_color(hover_border)
            .text_xs()
            .text_color(if hud.hover.is_some() {
                rgb(TEXT)
            } else {
                rgb(MUTED)
            })
            .child(hover_text);
        if picking_unavailable {
            bottom_right = bottom_right.border_dashed();
        }

        let banner = hud.gap_banner.as_ref().map(|gap_text| {
            div()
                .absolute()
                .top(px(metrics.scaled(84.0)))
                .left(px(inset))
                .right(px(inset))
                .flex()
                .justify_center()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(AMBER))
                        .bg(rgba(0x1A1408F2))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(AMBER))
                                .child(gap_text.clone()),
                        )
                        .child(Self::pill_button(
                            "resync-banner",
                            tr(lang, "viewport.resync"),
                            false,
                            AMBER,
                            cx,
                            |this, _window, cx| this.request_resync(cx),
                        )),
                )
        });

        div()
            .id("world-viewport")
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .overflow_hidden()
            .bg(rgb(VIEWPORT_BG))
            .cursor(CursorStyle::Crosshair)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(Self::on_viewport_mouse_down_left),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(Self::on_viewport_mouse_down_middle),
            )
            .on_mouse_move(cx.listener(Self::on_viewport_mouse_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(Self::on_viewport_mouse_up_left),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(Self::on_viewport_mouse_up_middle),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(Self::on_viewport_mouse_up_out_left),
            )
            .on_mouse_up_out(
                MouseButton::Middle,
                cx.listener(Self::on_viewport_mouse_up_out_middle),
            )
            .on_scroll(cx.listener(Self::on_viewport_scroll))
            .on_pinch(cx.listener(Self::on_viewport_pinch))
            .child(element)
            .child(top_left)
            .child(top_right)
            .child(bottom_left)
            .child(bottom_right)
            .children(banner)
    }

    fn timeline(
        &self,
        hud: &Hud,
        effective: EffectiveLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let metrics = self.metrics();
        let timeline_height = effective.timeline_height.unwrap_or_default();
        let samples: Vec<&SummarySample> = self.summary_history.iter().collect();
        let peak = samples
            .iter()
            .map(|sample| sample.cell_count)
            .max()
            .unwrap_or(1)
            .max(1) as f32;
        let bar_count = samples.len();
        let mut chart = div()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .flex()
            .items_end()
            .gap(scaled_rem(2.0));
        if samples.is_empty() {
            chart = chart
                .items_center()
                .text_xs()
                .text_color(rgb(MUTED))
                .child("WAITING FOR SimFrameV1 SUMMARY…");
        } else {
            for (index, sample) in samples.iter().enumerate() {
                let ratio = (sample.cell_count as f32 / peak).clamp(0.0, 1.0);
                let height = metrics.timeline_chart_min_height()
                    + ratio * metrics.timeline_chart_range_height();
                let color = if index + 1 == bar_count {
                    rgb(CYAN)
                } else if index % 2 == 0 {
                    rgb(0x15495C)
                } else {
                    rgb(0x113645)
                };
                chart = chart.child(div().flex_1().h(px(height)).bg(color));
            }
        }

        let status = &hud.status;
        let running = status.state == SimState::Running;
        let play_label = if running {
            tr(self.ui.language, "timeline.pause")
        } else {
            tr(self.ui.language, "timeline.play")
        };
        let speed_label = format_speed(status.speed_numerator, status.speed_denominator);
        let summary = samples.last().copied();
        let summary_text = summary
            .map(|sample| {
                format!(
                    "TICK {} · CELLS {} · BONDS {} · FIELD TILES {} · α {:.2} · SPEED {} · {}",
                    sample.tick,
                    fmt_count(sample.cell_count as usize),
                    fmt_count(sample.bond_count as usize),
                    sample.field_tile_count,
                    hud.alpha,
                    speed_label,
                    status.state_label()
                )
            })
            .unwrap_or_else(|| {
                format!(
                    "TICK {} · NO FRAME YET · SPEED {} · {}",
                    status.tick,
                    speed_label,
                    status.state_label()
                )
            });

        let speed_buttons: Vec<Stateful<Div>> = SPEED_PRESETS
            .iter()
            .enumerate()
            .map(|(index, &(numerator, denominator, label))| {
                let active =
                    status.speed_numerator == numerator && status.speed_denominator == denominator;
                let id: &'static str = match index {
                    0 => "speed-0",
                    1 => "speed-1",
                    2 => "speed-2",
                    3 => "speed-3",
                    4 => "speed-4",
                    5 => "speed-5",
                    6 => "speed-6",
                    7 => "speed-7",
                    _ => "speed-8",
                };
                Self::compact_button(id, label, active, CYAN, cx, move |this, _window, cx| {
                    this.set_speed(numerator, denominator, cx);
                })
            })
            .collect();

        let lang = self.ui.language;
        div()
            .h(px(timeline_height))
            .flex_none()
            .flex()
            .flex_col()
            .child(self.timeline_resize_handle(cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_3()
                    .bg(rgb(PANEL))
                    .border_t_1()
                    .border_color(rgb(if self.ui.focus.focused() == FocusRegion::Timeline {
                        CYAN
                    } else {
                        LINE
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .flex_none()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(CYAN))
                                            .child(tr(lang, "panel.timeline")),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(AMBER))
                                            .child(tr(lang, "timeline.no_analytics")),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Self::pill_button(
                                            "play-toggle",
                                            play_label,
                                            running,
                                            if running { TEAL } else { AMBER },
                                            cx,
                                            |this, _window, cx| this.toggle_play_inner(cx),
                                        )
                                        .child(
                                            div()
                                                .size(px(metrics.state_dot_size()))
                                                .rounded_full()
                                                .bg(rgb(if running { TEAL } else { AMBER })),
                                        ),
                                    )
                                    .child(Self::compact_button(
                                        "step-one",
                                        tr(lang, "timeline.step"),
                                        false,
                                        CYAN,
                                        cx,
                                        |this, _window, cx| this.step_ticks(1, cx),
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .flex_none()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(MUTED))
                                            .child(tr(lang, "timeline.speed")),
                                    )
                                    .children(speed_buttons),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(summary_text),
                            ),
                    )
                    .child(chart),
            )
    }

    fn onboarding_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let collapsed = self.ui.layout.is_collapsed(PanelId::Onboarding);
        if !self.ui.onboarding.is_visible(collapsed) {
            return None;
        }
        let lang = self.ui.language;
        let state = &self.ui.onboarding;
        let step = state.step();
        let (index, total) = state.progress();
        let mut panel = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py_2()
            .bg(rgb(0x081520))
            .border_b_1()
            .border_color(rgb(CYAN))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child(format!(
                                "{} · {} {}/{}",
                                tr(lang, "onboarding.title"),
                                tr(lang, "onboarding.progress"),
                                index,
                                total
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(Self::compact_button(
                                "onboarding-prev",
                                tr(lang, "onboarding.prev"),
                                false,
                                CYAN,
                                cx,
                                |this, _window, cx| {
                                    this.ui.onboarding.back();
                                    cx.notify();
                                },
                            ))
                            .child(Self::compact_button(
                                "onboarding-next",
                                tr(lang, "onboarding.next"),
                                false,
                                CYAN,
                                cx,
                                |this, _window, cx| {
                                    this.ui.onboarding.advance();
                                    cx.notify();
                                },
                            ))
                            .child(Self::compact_button(
                                "onboarding-dismiss",
                                tr(lang, "onboarding.dismiss"),
                                false,
                                AMBER,
                                cx,
                                |this, _window, cx| {
                                    this.ui.onboarding.dismiss();
                                    cx.notify();
                                },
                            )),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(TEXT))
                    .child(tr(lang, step.title_key())),
            )
            .child(
                div()
                    .text_xs()
                    .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                    .text_color(rgb(TEXT))
                    .child(tr(lang, step.body_key())),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "onboarding.note")),
            );
        if state.finished {
            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(TEAL))
                    .child(format!("✓ {}", tr(lang, "onboarding.done"))),
            );
        }
        Some(panel)
    }

    fn center_column(
        &self,
        hud: &Hud,
        effective: EffectiveLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut column = div()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(self.viewport_area(hud, cx));
        if let Some(banner) = self.onboarding_banner(cx) {
            column = column.child(banner);
        }
        if effective.timeline_height.is_some() {
            column = column.child(self.timeline(hud, effective, cx));
        }
        column
    }

    fn inspector_selected(&self, hud: &Hud, view: &SelectedView, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let selection_summary = self.inspector_section_summary(hud, InspectorSection::Selection);
        let getcell_summary = self.inspector_section_summary(hud, InspectorSection::GetCell);
        let simframe_summary = self.inspector_section_summary(hud, InspectorSection::SimFrame);
        let cell = &view.cell;
        let details = view.details.as_ref();
        let palette_index = usize::from(cell.kind) % GLOW_PALETTE.len();
        let palette_color = rgb(GLOW_PALETTE[palette_index].to_rgb_hex());
        let status_visual = Self::selection_visual(view.current_present, view.stale);
        let status_text = status_visual.label;
        let status_color = status_visual.color;
        let status_glyph = status_visual.glyph;
        let mut status_chip = div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(status_color))
            .text_xs()
            .text_color(rgb(status_color))
            .child(div().font_weight(FontWeight::BOLD).child(status_glyph))
            .child(div().child(status_text));
        if status_visual.dashed {
            status_chip = status_chip.border_dashed();
        }
        let x_raw = details.map(|d| d.details.x_q16_16).unwrap_or(cell.x_q16_16);
        let y_raw = details.map(|d| d.details.y_q16_16).unwrap_or(cell.y_q16_16);
        let vx_raw = details
            .map(|d| d.details.vx_q16_16)
            .unwrap_or(cell.vx_q16_16);
        let vy_raw = details
            .map(|d| d.details.vy_q16_16)
            .unwrap_or(cell.vy_q16_16);
        let radius_raw = details
            .map(|d| d.details.radius_q16_16)
            .unwrap_or(cell.radius_q16_16);
        let energy_raw = details
            .map(|d| d.details.energy_q16_16)
            .unwrap_or(cell.energy_q16_16);
        let x = fixed_to_f32(x_raw);
        let y = fixed_to_f32(y_raw);
        let radius = fixed_to_f32(radius_raw);
        let vx = fixed_to_f32(vx_raw);
        let vy = fixed_to_f32(vy_raw);
        let reference = &view.state.reference;

        let mut metrics = div().flex().flex_col().flex_none();
        metrics = metrics.child(Self::energy_row(lang, energy_raw));
        metrics = metrics.child(Self::metric_row(
            tr(lang, "inspector.position"),
            format!("x {x:+.3} · y {y:+.3} u"),
        ));
        metrics = metrics.child(Self::metric_row(
            tr(lang, "inspector.position_raw"),
            format!("x {x_raw} · y {y_raw}"),
        ));
        metrics = metrics.child(Self::metric_row(
            tr(lang, "inspector.radius"),
            format!("{radius:.3} u · raw {radius_raw}"),
        ));
        metrics = metrics.child(Self::metric_row(
            tr(lang, "inspector.velocity"),
            format!("vx {vx:+.3} · vy {vy:+.3}"),
        ));
        metrics = metrics.child(Self::metric_row(
            tr(lang, "inspector.velocity_raw"),
            format!("vx {vx_raw} · vy {vy_raw}"),
        ));

        let genome_text = details
            .map(|d| {
                format!(
                    "isa v{} · {}…",
                    d.details.genome.isa_version,
                    short_hex(&d.details.genome.digest.to_hex(), 16)
                )
            })
            .unwrap_or_else(|| tr(lang, "inspector.genome_unavailable"));
        let integrity_text = details
            .map(|d| {
                format!(
                    "{:.4} · raw {}",
                    d.details.integrity_q16_16 as f32 / 65_536.0,
                    d.details.integrity_q16_16
                )
            })
            .unwrap_or_else(|| tr(lang, "inspector.unavailable_short"));
        let age_text = details
            .map(|d| format!("{} {}", d.details.age_ticks, tr(lang, "unit.ticks")))
            .unwrap_or_else(|| tr(lang, "inspector.unavailable_short"));
        let birth_depth_text = details
            .map(|d| d.details.birth_depth.to_string())
            .unwrap_or_else(|| tr(lang, "inspector.unavailable_short"));
        let orientation_text = details
            .map(|d| {
                tr(lang, "inspector.not_tracked").replacen(
                    "{}",
                    &d.details.orientation_q16_16.to_string(),
                    1,
                )
            })
            .unwrap_or_else(|| tr(lang, "inspector.unavailable_short"));
        let phenotype_text = details
            .map(|d| {
                tr(lang, "inspector.not_evaluated").replacen(
                    "{}",
                    &d.details.phenotype_q16_16.to_string(),
                    1,
                )
            })
            .unwrap_or_else(|| tr(lang, "inspector.unavailable_short"));
        let bonds_details_text = details
            .map(|d| {
                if d.details.bond_ids.is_empty() {
                    "0".to_string()
                } else {
                    let ids: Vec<String> = d
                        .details
                        .bond_ids
                        .iter()
                        .take(4)
                        .map(u64::to_string)
                        .collect();
                    let suffix = if d.details.bond_ids.len() > 4 {
                        "…"
                    } else {
                        ""
                    };
                    format!(
                        "{} · [{}{}]",
                        d.details.bond_ids.len(),
                        ids.join(", "),
                        suffix
                    )
                }
            })
            .unwrap_or_else(|| tr(lang, "inspector.unavailable_short"));
        let get_cell_metrics = div()
            .flex()
            .flex_col()
            .flex_none()
            .child(Self::metric_row(
                tr(lang, "inspector.query"),
                view.query_note.clone(),
            ))
            .child(Self::metric_row(
                tr(lang, "inspector.genome_ref"),
                genome_text,
            ))
            .child(Self::metric_row(
                tr(lang, "inspector.integrity"),
                integrity_text,
            ))
            .child(Self::metric_row(tr(lang, "inspector.age"), age_text))
            .child(Self::metric_row(
                tr(lang, "inspector.birth_depth"),
                birth_depth_text,
            ))
            .child(Self::metric_row(
                tr(lang, "inspector.orientation"),
                orientation_text,
            ))
            .child(Self::metric_row(
                tr(lang, "inspector.phenotype"),
                phenotype_text,
            ))
            .child(Self::metric_row(
                tr(lang, "inspector.bonds_getcell"),
                bonds_details_text,
            ))
            .child(Self::metric_row(
                tr(lang, "inspector.omitted"),
                "VM registers/trace, resources, sensors, organism",
            ));

        let mut frame_metrics = div()
            .flex()
            .flex_col()
            .flex_none()
            .child(Self::metric_row(
                tr(lang, "inspector.kind_flags"),
                format!("kind {} · flags 0x{:04X}", cell.kind, cell.visual_flags),
            ))
            .child(Self::metric_row(
                tr(lang, "inspector.phenotype_render"),
                format!(
                    "idx {} · render_id {}",
                    cell.phenotype_color_index, cell.render_id
                ),
            ))
            .child(Self::metric_row(
                tr(lang, "inspector.bonds_frame"),
                format!("{}", view.bond_count),
            ));
        let lod_text = match (view.view_tier, view.view_visible) {
            (Some(tier), true) => format!("{} · visible", tier.label()),
            _ => "culled / off-screen".to_string(),
        };
        frame_metrics =
            frame_metrics.child(Self::metric_row(tr(lang, "inspector.view_lod"), lod_text));
        frame_metrics = frame_metrics.child(Self::metric_row(
            tr(lang, "inspector.unavailable_gaps"),
            "Resources N/F/B/M/X · VM/trace · Sensors · Organism",
        ));

        let snapshot_line = if let Some(d) = details {
            let relation = if d.matches_current {
                tr(lang, "inspector.matches_live")
            } else {
                tr(lang, "inspector.cached")
            };
            format!(
                "GetCell #{} · tick {} · rev {} · epoch {} · {}",
                d.details.cell_id,
                d.snapshot.tick,
                d.snapshot.revision,
                d.snapshot.world_epoch,
                relation
            )
        } else {
            format!(
                "frame #{} · tick {} · rev {} · epoch {} · {}",
                view.state.frame_id,
                reference.tick,
                reference.revision,
                reference.world_epoch,
                view.state.frame_state.name()
            )
        };
        let identity_line = format!(
            "world {}… · branch {}… · cell {}",
            short_hex(&reference.world_id.to_hex(), 8),
            short_hex(&reference.branch_id.to_hex(), 8),
            reference.cell_id
        );
        let current_line = match (view.current_tick, view.current_revision) {
            (Some(tick), Some(revision)) => {
                let presence = if view.current_present {
                    tr(lang, "inspector.alive")
                } else {
                    tr(lang, "inspector.not_present")
                };
                format!("tick {tick} · rev {revision} · {presence}")
            }
            _ => tr(lang, "inspector.no_current_frame"),
        };

        // Selection identity/status stays visible regardless of section state;
        // only detailed rows live inside collapsible sections.
        let selection_header = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .size(px(self.metrics().swatch_size()))
                            .rounded_sm()
                            .bg(palette_color),
                    )
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(TEXT))
                            .child(format!(
                                "{} #{}",
                                tr(lang, "inspector.cell"),
                                reference.cell_id
                            )),
                    ),
            )
            .child(status_chip)
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("snapshot-bound SelectionRef · GetCell + SimFrameV1"),
            );
        let selection_section = self.inspector_section_with_body(
            InspectorSection::Selection,
            selection_summary,
            metrics,
            cx,
        );
        let getcell_section = self.inspector_section_with_body(
            InspectorSection::GetCell,
            getcell_summary,
            get_cell_metrics,
            cx,
        );
        let snapshot_block = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "inspector.snapshot")),
            )
            .child(div().text_xs().text_color(rgb(TEXT)).child(snapshot_line))
            .child(div().text_xs().text_color(rgb(MUTED)).child(identity_line))
            .child(
                div()
                    .text_xs()
                    .text_color(if view.current_present {
                        rgb(MUTED)
                    } else {
                        rgb(AMBER)
                    })
                    .child(current_line),
            );
        let simframe_body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(frame_metrics)
            .child(snapshot_block);
        let simframe_section = self.inspector_section_with_body(
            InspectorSection::SimFrame,
            simframe_summary,
            simframe_body,
            cx,
        );
        let vm_section = self.inspector_vm_section(hud, cx);
        let regulation_section = self.inspector_regulation_section(hud, cx);
        let energy_section = self.inspector_energy_section(hud, cx);
        let selection_actions = div()
            .flex()
            .items_center()
            .gap_2()
            .child(Self::pill_button(
                "focus-selection",
                tr(lang, "inspector.focus_button"),
                false,
                CYAN,
                cx,
                |this, _window, cx| this.focus_selection(cx),
            ))
            .child(Self::pill_button(
                "clear-selection",
                tr(lang, "inspector.clear_button"),
                false,
                CYAN,
                cx,
                |this, _window, cx| this.clear_selection_inner(cx),
            ));

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(selection_header)
            .child(selection_section)
            .child(getcell_section)
            .child(simframe_section)
            .child(vm_section)
            .child(regulation_section)
            .child(energy_section)
            .child(selection_actions)
    }

    fn inspector_unavailable(lang: Language) -> Div {
        let unavailable = tr(lang, "inspector.unavailable_short");
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "inspector.unavailable_title")),
            )
            .child(Self::metric_row("Resources N/F/B/M/X", unavailable.clone()))
            .child(Self::metric_row(
                "VM / registers / trace",
                unavailable.clone(),
            ))
            .child(Self::metric_row(
                "Sensors / ActionResolution",
                unavailable.clone(),
            ))
            .child(Self::metric_row("Organism", unavailable))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "inspector.unavailable_note")),
            )
    }

    fn inspector_visual_encoding_section(&self, hud: &Hud, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let mode = hud.color_mode;
        let mut body = div().flex().flex_col().gap_2().child(
            div()
                .text_xs()
                .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                .text_color(rgb(MUTED))
                .child(mode.description()),
        );

        let mut mode_row = div().flex().flex_wrap().items_center().gap_2();
        for candidate in CellColorMode::ALL {
            let active = candidate == mode;
            let marker = if active { "●" } else { "○" };
            let label = format!(
                "{marker} {} {}",
                candidate.glyph(),
                tr(lang, visual_mode_key(candidate))
            );
            mode_row = mode_row.child(Self::compact_button(
                Self::color_mode_button_id(candidate),
                label,
                active,
                CYAN,
                cx,
                move |this, _window, cx| this.set_color_mode(candidate, cx),
            ));
        }
        body = body.child(mode_row);

        if let Some(style) = &hud.selected_visual {
            let status_color = if style.available { TEAL } else { AMBER };
            let status_label = if style.available {
                tr(lang, "visual.available")
            } else {
                tr(lang, "visual.unavailable")
            };
            let mut style_chip = div()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(rgb(status_color))
                .text_xs()
                .text_color(rgb(status_color))
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .child(style.glyph.to_string()),
                )
                .child(div().child(status_label));
            if !style.available {
                style_chip = style_chip.border_dashed();
            }
            body = body
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .size(px(self.metrics().swatch_size()))
                                .rounded_sm()
                                .bg(rgb(style.color.to_rgb_hex())),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT))
                                .child(style.label.clone()),
                        ),
                )
                .child(style_chip)
                .child(Self::metric_row(
                    tr(lang, "visual.mode_label"),
                    format!("{} {}", style.glyph, tr(lang, visual_mode_key(style.mode))),
                ))
                .child(Self::metric_row(
                    tr(lang, "visual.palette_pattern"),
                    format!("v{} · {}", style.palette_version, style.pattern.label()),
                ));
            if let Some(secondary_label) = &style.secondary_label {
                body = body.child(Self::metric_row(
                    tr(lang, "visual.secondary"),
                    format!(
                        "{} · {}",
                        style.secondary_glyph.unwrap_or("◇"),
                        secondary_label
                    ),
                ));
            }
            if let Some(reason) = style.unavailable_reason {
                body = body.child(Self::metric_row(
                    tr(lang, "visual.unavailable_reason"),
                    reason,
                ));
            }
        } else {
            body = body.child(Self::metric_row(
                tr(lang, "visual.selected_cell"),
                tr(lang, "visual.no_selection_hint"),
            ));
        }

        let lifecycle = CellLifecycleStatus::Unknown;
        body = body.child(Self::metric_row(
            tr(lang, "visual.lifecycle"),
            format!(
                "{} {} · pattern {}",
                lifecycle.glyph(),
                lifecycle.label(),
                lifecycle.pattern().label()
            ),
        ));
        let summary = self.inspector_section_summary(hud, InspectorSection::VisualEncoding);
        self.inspector_section_with_body(InspectorSection::VisualEncoding, summary, body, cx)
    }

    fn inspector_field_overlays_section(&self, hud: &Hud, cx: &mut Context<Self>) -> Div {
        // Field overlays: legend + honest unavailable/skip state.
        let field_color = if hud.field_overlay.available {
            TEAL
        } else {
            AMBER
        };
        let mut field_chip = div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(field_color))
            .text_xs()
            .text_color(rgb(field_color))
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(if hud.field_overlay.available {
                        "✓"
                    } else {
                        "◇"
                    }),
            )
            .child(div().child(hud.field_overlay.status.clone()));
        if !hud.field_overlay.available {
            field_chip = field_chip.border_dashed();
        }
        let lang = self.ui.language;
        let mut body = div().flex().flex_col().gap_2().child(field_chip).child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(hud.field_overlay.source_note.clone()),
        );
        let mut layer_buttons = div().flex().flex_wrap().gap_1();
        for (field_id, label_key) in FIELD_LAYER_CHANNELS {
            let active = self.field_layers.is_selected(field_id);
            let color = if active { TEAL } else { MUTED };
            let border = if active { TEAL } else { LINE };
            let label = format!("{} {}", if active { "●" } else { "○" }, tr(lang, label_key));
            layer_buttons = layer_buttons.child(
                div()
                    .id(SharedString::from(format!("field-layer-{field_id}")))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(border))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.toggle_field_layer(field_id, cx);
                    }))
                    .child(div().text_xs().text_color(rgb(color)).child(label)),
            );
        }
        let mut picker = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "field_layers.pick")),
            )
            .child(layer_buttons)
            .child(
                div()
                    .id("field-layer-clear")
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(LINE))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.clear_field_layers(cx);
                    }))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "field_layers.clear")),
                    ),
            );
        if self.field_layers.limit_notice {
            picker = picker.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "field_layers.limit")),
            );
        }
        if self.field_layers.loading {
            picker = picker.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "field_layers.loading")),
            );
        }
        if let Some(error) = &self.field_layers.last_error {
            picker = picker.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!("◇ {error}")),
            );
        }
        body = body.child(picker);
        if !hud.field_overlay.legends.is_empty() {
            let mut ramp = div()
                .flex()
                .h(scaled_rem(BASE_STATE_DOT_PX))
                .w_full()
                .rounded_full()
                .overflow_hidden();
            for step in 0..5 {
                let color = vitagene_render::field_ramp_color(step as f32 / 4.0);
                ramp = ramp.child(div().flex_1().h_full().bg(rgb(color.to_rgb_hex())));
            }
            body = body.child(ramp);
            for legend in &hud.field_overlay.legends {
                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(LINE))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT))
                                .child(legend.format_title()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                                .text_color(rgb(MUTED))
                                .child(legend.format_metadata()),
                        ),
                );
            }
        }
        if hud.field_overlay.skipped_due_to_limit > 0 {
            body = body.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "◇ {} valid layer(s) not rendered — limit {}/{}",
                hud.field_overlay.skipped_due_to_limit,
                hud.field_overlay.max_layers,
                MAX_FIELD_OVERLAY_LAYERS
            )));
        }
        for reason in &hud.field_overlay.unavailable {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!("◇ {reason}")),
            );
        }
        let summary = self.inspector_section_summary(hud, InspectorSection::FieldOverlays);
        self.inspector_section_with_body(InspectorSection::FieldOverlays, summary, body, cx)
    }

    fn inspector_bonds_section(&self, hud: &Hud, cx: &mut Context<Self>) -> Div {
        // Bonds/signals/transport availability (no fake flow from strain).
        let mut body = div().flex().flex_col().gap_2().child(
            div()
                .text_xs()
                .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                .text_color(rgb(MUTED))
                .child(hud.bond_overlay.strain_note),
        );
        for line in hud.bond_overlay.availability.lines() {
            let available = !line.contains("Unavailable");
            body = body.child(
                div()
                    .text_xs()
                    .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                    .text_color(rgb(if available { TEAL } else { MUTED }))
                    .child(format!("{} {line}", if available { "✓" } else { "◇" })),
            );
        }
        let summary = self.inspector_section_summary(hud, InspectorSection::Bonds);
        self.inspector_section_with_body(InspectorSection::Bonds, summary, body, cx)
    }

    fn inspector_genome_viewer_section(&self, hud: &Hud, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let state = &self.genome_view;
        let mut panel = div().flex().flex_col().gap_2();
        if let Some(genome) = &state.genome {
            panel = panel
                .child(Self::metric_row(
                    tr(lang, "genome.digest"),
                    short_hex(&genome.digest.to_hex(), 24),
                ))
                .child(Self::metric_row(
                    tr(lang, "genome.isa_vgen"),
                    format!("ISA v{} · VGEN v1", genome.isa_version),
                ));
        } else {
            panel = panel.child(Self::metric_row(
                "Genome",
                tr(lang, "inspector.unavailable_short"),
            ));

            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "genome.select_hint")),
            );
        }
        if state.pending_genome_request.is_some() {
            panel = panel.child(Self::metric_row("GetGenome", tr(lang, "genome.pending")));
        } else if let Some(len) = state.bytes_len {
            panel = panel
                .child(Self::metric_row(
                    tr(lang, "genome.vgen_bytes"),
                    tr(lang, "genome.bytes").replacen("{}", &len.to_string(), 1),
                ))
                .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                    "{}: {}",
                    tr(lang, "genome.raw_hex"),
                    state.bytes_preview
                )));
        } else if state.genome.is_some() {
            panel = panel.child(Self::metric_row(
                tr(lang, "genome.vgen_bytes"),
                tr(lang, "inspector.unavailable_short"),
            ));
        }
        if state.pending_disassembly_request.is_some() {
            panel = panel.child(Self::metric_row(
                tr(lang, "genome.disassembly"),
                tr(lang, "genome.pending"),
            ));
        } else if state.instructions.is_empty() {
            if state.genome.is_some() {
                panel = panel.child(Self::metric_row(
                    tr(lang, "genome.disassembly"),
                    tr(lang, "inspector.unavailable_short"),
                ));
            }
        } else {
            panel = panel.child(Self::metric_row(
                tr(lang, "genome.disassembly"),
                format!("{} instructions", state.instructions.len()),
            ));
            let shown = state
                .instructions
                .iter()
                .take(MAX_GENOME_INSTRUCTIONS_SHOWN)
                .map(|instruction| {
                    div().text_xs().text_color(rgb(TEXT)).child(format!(
                        "0x{:04X} · {:08X} · {} {}",
                        instruction.address,
                        instruction.raw_word,
                        instruction.mnemonic,
                        instruction.operands
                    ))
                })
                .collect::<Vec<_>>();
            panel = panel.child(div().flex().flex_col().gap_1().children(shown));
            if state.instructions.len() > MAX_GENOME_INSTRUCTIONS_SHOWN {
                panel = panel.child(
                    div().text_xs().text_color(rgb(MUTED)).child(
                        tr(lang, "genome.showing_instructions")
                            .replacen("{}", &MAX_GENOME_INSTRUCTIONS_SHOWN.to_string(), 1)
                            .replacen("{}", &state.instructions.len().to_string(), 1),
                    ),
                );
            }
        }
        panel = panel.child(Self::compact_button(
            "open-genome-lab",
            tr(lang, "lab.open_button"),
            false,
            CYAN,
            cx,
            |this, _w, cx| this.open_genome_lab(cx),
        ));
        let summary = self.inspector_section_summary(hud, InspectorSection::GenomeViewer);
        self.inspector_section_with_body(InspectorSection::GenomeViewer, summary, panel, cx)
    }

    fn inspector_live_debugger_section(&self, hud: &Hud, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let debug = &self.live_debugger;
        let selected = self.selected_cell_id();
        let mut panel = div().flex().flex_col().gap_2().child(Self::metric_row(
            tr(lang, "debugger.selected_cell"),
            selected
                .map(|id| format!("{} {id}", tr(lang, "debugger.cell")))
                .unwrap_or_else(|| tr(lang, "debugger.none")),
        ));
        let mode_buttons = TraceMode::ALL
            .into_iter()
            .map(|mode| {
                let active = debug.mode == mode;
                let id = match mode {
                    TraceMode::Off => "trace-mode-off",
                    TraceMode::Summary => "trace-mode-summary",
                    TraceMode::Instructions => "trace-mode-instructions",
                    TraceMode::StateChanges => "trace-mode-state-changes",
                    TraceMode::Full => "trace-mode-full",
                };
                Self::compact_button(id, mode.label(), active, CYAN, cx, move |this, _w, cx| {
                    this.set_trace_mode(mode, cx);
                })
            })
            .collect::<Vec<_>>();
        panel = panel.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "debugger.trace_mode")),
                )
                .children(mode_buttons)
                .child(Self::compact_button(
                    "trace-clear",
                    tr(lang, "debugger.clear_trace"),
                    false,
                    AMBER,
                    cx,
                    |this, _w, cx| this.clear_trace_entries(cx),
                )),
        );
        let subscription_text = match (&debug.subscription, debug.mode) {
            (Some(sub), _) => format!(
                "id {} · ring {} · dropped {}",
                sub.subscription_id.as_u64(),
                sub.capacity,
                debug.dropped_count
            ),
            (None, TraceMode::Off) => tr(lang, "debugger.subscription_off"),
            (None, _) => tr(lang, "debugger.subscription_pending"),
        };
        panel = panel.child(Self::metric_row(
            tr(lang, "debugger.trace"),
            subscription_text,
        ));
        panel = panel.child(self.inspector_live_debugger_v2_rows(lang));
        if let Some(dropped) = &debug.last_trace_dropped {
            panel = panel.child(
                div().text_xs().text_color(rgb(AMBER)).child(
                    tr(lang, "debugger.trace_dropped")
                        .replacen("{}", &dropped.subscription_id.as_u64().to_string(), 1)
                        .replacen("{}", &dropped.dropped_count.to_string(), 1)
                        .replacen("{}", &dropped.oldest_available_sequence.to_string(), 1),
                ),
            );
        }
        if let Some(hit) = &debug.last_breakpoint_hit {
            panel = panel.child(
                div().text_xs().text_color(rgb(AMBER)).child(
                    tr(lang, "debugger.breakpoint_hit")
                        .replacen("{}", &hit.breakpoint_id.as_u64().to_string(), 1)
                        .replacen("{}", &hit.cell_id.to_string(), 1)
                        .replacen("{}", &hit.gene_index.to_string(), 1)
                        .replacen("{}", &hit.ip.to_string(), 1)
                        .replacen("{}", &hit.hit_tick.to_string(), 1),
                ),
            );
        }
        let v2_active = self.debugger_v2.trace_v2_supported == Some(true)
            || !self.debugger_v2.trace_v2_entries.is_empty();
        let entries_view = if debug.mode == TraceMode::Off {
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "debugger.trace_off_note"))
        } else if v2_active {
            self.debugger_v2_entries_view(lang)
        } else if debug.entries.is_empty() {
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "debugger.entries_empty"))
        } else {
            let rows = debug
                .entries
                .iter()
                .take(MAX_TRACE_ENTRIES_SHOWN)
                .map(|entry| {
                    let text = match debug.mode {
                        TraceMode::Summary => format!(
                            "t{} c{} g{} ip{} word 0x{:08X}",
                            entry.tick,
                            entry.cell_id,
                            entry.gene_index,
                            entry.ip_before,
                            entry.instruction_word
                        ),
                        _ => format!(
                            "#{} t{} c{} g{} ip{} word 0x{:08X} flags {}→{} fuel {}→{} energy {}→{} Δr{} Δm{} intent {:?} fault {:?}",
                            entry.sequence,
                            entry.tick,
                            entry.cell_id,
                            entry.gene_index,
                            entry.ip_before,
                            entry.instruction_word,
                            entry.flags_before,
                            entry.flags_after,
                            entry.fuel_before,
                            entry.fuel_after,
                            entry.energy_before_q16_16,
                            entry.energy_after_q16_16,
                            entry.register_deltas.len(),
                            entry.memory_deltas.len(),
                            entry.intent,
                            entry.fault
                        ),
                    };
                    div().text_xs().text_color(rgb(TEXT)).child(text)
                })
                .collect::<Vec<_>>();
            let mut list = div().flex().flex_col().gap_1().children(rows);
            if debug.entries.len() > MAX_TRACE_ENTRIES_SHOWN {
                list = list.child(
                    div().text_xs().text_color(rgb(MUTED)).child(
                        tr(lang, "debugger.showing_entries")
                            .replacen("{}", &MAX_TRACE_ENTRIES_SHOWN.to_string(), 1)
                            .replacen("{}", &debug.entries.len().to_string(), 1),
                    ),
                );
            }
            list
        };
        panel = panel.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div().text_xs().text_color(rgb(MUTED)).child(
                        tr(lang, "debugger.entries_count").replacen(
                            "{}",
                            &if v2_active {
                                self.debugger_v2.trace_v2_entries.len()
                            } else {
                                debug.entries.len()
                            }
                            .to_string(),
                            1,
                        ),
                    ),
                )
                .child(entries_view),
        );

        let bp_kinds: [(BreakpointSpecKindV1, &'static str, &'static str); 7] = [
            (BreakpointSpecKindV1::GeneEntry, "bp-add-gene", "+ GENE 0"),
            (BreakpointSpecKindV1::Ip, "bp-add-ip", "+ IP 0"),
            (BreakpointSpecKindV1::Opcode, "bp-add-opcode", "+ OPCODE 0"),
            (
                BreakpointSpecKindV1::RegisterChange,
                "bp-add-reg",
                "+ R0 CHANGE",
            ),
            (BreakpointSpecKindV1::Fault, "bp-add-fault", "+ FAULT"),
            (
                BreakpointSpecKindV1::IntentFormed,
                "bp-add-intent",
                "+ INTENT",
            ),
            (
                BreakpointSpecKindV1::DivisionOrDeath,
                "bp-add-division",
                "+ DIV/DEATH",
            ),
        ];
        let bp_buttons = bp_kinds
            .into_iter()
            .map(|(kind, id, label)| {
                Self::compact_button(id, label, false, CYAN, cx, move |this, _w, cx| {
                    this.add_breakpoint_for_selected(kind, cx);
                })
            })
            .collect::<Vec<_>>();
        panel = panel.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "debugger.breakpoints")),
                )
                .children(bp_buttons)
                .child(Self::compact_button(
                    "bp-clear",
                    tr(lang, "debugger.clear_bps"),
                    false,
                    AMBER,
                    cx,
                    |this, _w, cx| this.clear_breakpoints(cx),
                )),
        );
        if debug.breakpoints.is_empty() {
            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "debugger.no_bps")),
            );
        } else {
            let rows = debug
                .breakpoints
                .iter()
                .map(|entry| {
                    let breakpoint_id = entry.id;
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                            "#{} {} · {}",
                            entry.id.as_u64(),
                            format_breakpoint_spec(&entry.spec),
                            if entry.enabled { "enabled" } else { "disabled" }
                        )))
                        .child(Self::compact_button(
                            "bp-remove-row",
                            tr(lang, "debugger.remove"),
                            false,
                            AMBER,
                            cx,
                            move |this, _w, cx| this.remove_breakpoint_row(breakpoint_id, cx),
                        ))
                })
                .collect::<Vec<_>>();
            panel = panel.child(div().flex().flex_col().gap_1().children(rows));
        }
        let summary = self.inspector_section_summary(hud, InspectorSection::LiveDebugger);
        self.inspector_section_with_body(InspectorSection::LiveDebugger, summary, panel, cx)
    }

    fn inspector_unavailable_section(&self, _hud: &Hud, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let mut body = div().flex().flex_col().gap_2();
        if self.selected_cell_id().is_none() {
            body = body.child(Self::inspector_unavailable(lang));
        }
        if !self.ui.layout.is_collapsed(PanelId::LiveDebugger) {
            let mut debugger_unavailable = div().flex().flex_col().gap_1().child(
                div()
                    .text_xs()
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "debugger.unavailable_v1")),
            );
            for &(label, value) in DEBUGGER_UNAVAILABLE_ROWS {
                debugger_unavailable = debugger_unavailable.child(Self::metric_row(label, value));
            }
            debugger_unavailable = debugger_unavailable.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "debugger.note")),
            );
            body = body.child(debugger_unavailable);
        }
        let summary = tr_fmt(
            lang,
            "inspector.summary.unavailable",
            &[&self.inspector_unavailable_item_count().to_string()],
        );
        self.inspector_section_with_body(InspectorSection::Unavailable, summary, body, cx)
    }

    fn inspector(
        &self,
        hud: &Hud,
        effective: EffectiveLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.ui.language;
        let focus_ring_visible = self.ui.focus.focused() == FocusRegion::Inspector;
        let mut panel = div()
            .id("inspector-panel")
            .w(px(effective.inspector_width.unwrap_or_default()))
            .flex_none()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .overflow_y_scroll()
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(if focus_ring_visible { CYAN } else { LINE }));

        if let Some(view) = &hud.selected {
            panel = panel.child(self.inspector_selected(hud, view, cx));
        } else {
            let (empty_title_key, empty_detail_key) = if !hud.has_frame {
                ("inspector.no_frame_title", "inspector.no_frame_body")
            } else if hud.total_cells == 0 {
                ("inspector.empty_world_title", "inspector.empty_world_body")
            } else {
                (
                    "inspector.no_selection_title",
                    "inspector.no_selection_body",
                )
            };
            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "panel.inspector")),
                    )
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(TEXT))
                            .child(tr(lang, empty_title_key)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, empty_detail_key)),
                    ),
            );
        }

        let notices = self.inspector_critical_notices(hud);
        if !notices.is_empty() {
            let mut notice_column = div().flex().flex_col().gap_1();
            for notice in notices {
                notice_column =
                    notice_column.child(div().text_xs().text_color(rgb(AMBER)).child(notice));
            }
            panel = panel.child(notice_column);
        }
        panel = panel.child(self.inspector_section_toolbar(cx));

        let camera_body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(Self::metric_row(
                        tr(lang, "inspector.zoom"),
                        format!("{:.2}×", hud.zoom),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "inspector.center"),
                        format!("x {:+.1} · y {:+.1}", hud.center.x, hud.center.y),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "inspector.viewport"),
                        format!("{:.0} × {:.0} px", hud.view_w, hud.view_h),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "inspector.alpha"),
                        format!("{:.2}", hud.alpha),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(Self::pill_button(
                        "fit-view",
                        tr(lang, "inspector.fit_world"),
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.fit_world_to_bounds(cx),
                    ))
                    .child(Self::pill_button(
                        "reset-zoom",
                        tr(lang, "inspector.reset_zoom"),
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.reset_zoom(cx),
                    )),
            );
        let camera_summary = self.inspector_section_summary(hud, InspectorSection::Camera);
        panel = panel.child(self.inspector_section_with_body(
            InspectorSection::Camera,
            camera_summary,
            camera_body,
            cx,
        ));

        let status = &hud.status;
        let synthetic = status.source_label == "SYNTHETIC DEMO";
        let source_color = if synthetic { AMBER } else { TEAL };
        let source_description = if synthetic {
            "DemoFrameBackend emits deterministic synthetic SimFrameV1 Full frames through SimBridge. This is an explicit fallback source, not the simulation core."
        } else {
            "vitagene-scheduler SimHost runs the real deterministic headless core (embedded G0 phototroph, seed 42, 8 founders, 60 Hz base ticks) and streams 30 Hz Full SimFrameV1 frames. GetCell queries read committed snapshots through the protocol."
        };
        let frame_source_body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(source_color))
                    .child(if synthetic {
                        "FRAME SOURCE · SYNTHETIC DEMO FALLBACK"
                    } else {
                        "FRAME SOURCE · REAL SCHEDULER HOST"
                    }),
            )
            .child(Self::metric_row("Source", self.bridge.source_label()))
            .child(Self::metric_row(
                "Live cells",
                fmt_count(
                    self.frames
                        .current_frame
                        .as_ref()
                        .map(|f| f.summary.cell_count as usize)
                        .unwrap_or(0),
                ),
            ))
            .child(Self::metric_row(
                "Subscription",
                status
                    .subscription
                    .map(|sub| {
                        format!(
                            "id {} · {} Hz · {}",
                            sub.subscription_id.as_u64(),
                            sub.max_rate_hz,
                            sub.frame_kind.name()
                        )
                    })
                    .unwrap_or_else(|| "pending".to_string()),
            ))
            .child(Self::metric_row(
                "Query replies",
                format!(
                    "{} in flight",
                    usize::from(self.pending_cell_query.is_some())
                ),
            ))
            .child(
                div()
                    .text_xs()
                    .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                    .text_color(rgb(MUTED))
                    .child(source_description),
            );
        let frame_source_summary =
            self.inspector_section_summary(hud, InspectorSection::FrameSource);
        panel = panel.child(self.inspector_section_with_body(
            InspectorSection::FrameSource,
            frame_source_summary,
            frame_source_body,
            cx,
        ));

        if !self.ui.layout.is_collapsed(PanelId::VisualEncoding) {
            panel = panel.child(self.inspector_visual_encoding_section(hud, cx));
            panel = panel.child(self.inspector_field_overlays_section(hud, cx));
            panel = panel.child(self.inspector_bonds_section(hud, cx));
        }
        if !self.ui.layout.is_collapsed(PanelId::GenomeViewer) {
            panel = panel.child(self.inspector_genome_viewer_section(hud, cx));
        }
        if !self.ui.layout.is_collapsed(PanelId::LiveDebugger) {
            panel = panel.child(self.inspector_live_debugger_section(hud, cx));
        }
        if self.show_unavailable_inspector_section() {
            panel = panel.child(self.inspector_unavailable_section(hud, cx));
        }

        panel
    }

    fn status_bar(&self, hud: &Hud) -> impl IntoElement {
        let status = &hud.status;
        let running = status.state == SimState::Running;
        let state_visual = Self::state_visual(status);
        let state_color = state_visual.color;
        let state_glyph = state_visual.glyph;
        let source_visual = Self::source_visual(status);
        let fps_text = if running && self.stats.fps > 0.0 {
            format!("{:.1} FPS", self.stats.fps)
        } else {
            "IDLE".to_string()
        };
        let frame_id = status
            .last_frame_id
            .map(|id| format!("#{id}"))
            .unwrap_or_else(|| "—".to_string());
        let right_text = format!(
            "STATE {} · SPEED {}/{} · TICK {} · FRAME {} · TARGET {} Hz · {} · GAPS {} (COALESCED {}) · STALE {} · FRAMES {} · CELLS {} · VISIBLE {} · BONDS {} · LOD N/M/F {}/{}/{} · VIEWPORT CPU {:.2} ms",
            status.state_label(),
            status.speed_numerator,
            status.speed_denominator,
            status.tick,
            frame_id,
            DEFAULT_FRAME_RATE_HZ,
            fps_text,
            status.frame_gap_count,
            status.coalesced_frames,
            status.stale_frames,
            status.frames_delivered,
            fmt_count(hud.total_cells),
            fmt_count(hud.visible),
            fmt_count(hud.total_bonds),
            fmt_count(hud.near),
            fmt_count(hud.mid),
            fmt_count(hud.far),
            self.stats.viewport_cpu_ms,
        );
        let focus = self.focus_indicator();
        let metrics = self.metrics();
        let lang = self.ui.language;
        let layout_mode = tr(
            lang,
            if self.last_effective.compact {
                "layout.mode.compact"
            } else {
                "layout.mode.standard"
            },
        );
        div()
            .h(px(metrics.status_bar_height()))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .px_4()
            .bg(rgb(PANEL_ALT))
            .border_t_1()
            .border_color(rgb(LINE))
            .text_xs()
            .text_color(rgb(MUTED))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_none()
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(state_color))
                            .child(state_glyph),
                    )
                    .child(div().text_color(rgb(source_visual.color)).child(format!(
                        "{} {} · SIMBRIDGE · SimFrameV1 FULL{}",
                        source_visual.glyph,
                        source_visual.text,
                        if Self::is_synthetic_source(status) {
                            " · FALLBACK"
                        } else {
                            ""
                        }
                    )))
                    .child(
                        div()
                            .px_2()
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(focus.color))
                            .text_color(rgb(focus.color))
                            .child(format!(
                                "◎ {} {}",
                                tr(self.ui.language, focus.region.label_key()),
                                self.ui.language.code().to_ascii_uppercase()
                            )),
                    )
                    .child(
                        div()
                            .px_2()
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(LINE))
                            .text_color(rgb(TEXT))
                            .child(format!(
                                "{} {}% · {} {}",
                                tr(lang, "settings.scale"),
                                metrics.percent(),
                                tr(lang, "layout.mode.label"),
                                layout_mode
                            )),
                    ),
            )
            .child(div().truncate().child(right_text))
    }

    fn focus_indicator(&self) -> FocusIndicator {
        self.ui.focus.indicator()
    }

    /// Full-screen modal backdrop. Clicking the dimmed area outside the card
    /// dismisses the modal via `on_dismiss`; clicks inside the card are
    /// shielded (propagation stops at the card boundary) so controls keep
    /// working and never accidentally close the dialog.
    fn modal_backdrop(
        cx: &mut Context<Self>,
        content: impl IntoElement,
        on_dismiss: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        div()
            .id("modal-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .justify_center()
            .items_center()
            .bg(rgba(0x03070DE6))
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                on_dismiss(this, cx);
            }))
            .on_scroll(cx.listener(|_, _: &ScrollEvent, _window, cx| {
                // Modals own the wheel/pinch: never let the world viewport behind
                // zoom while a modal is open.
                cx.stop_propagation();
            }))
            .on_pinch(cx.listener(|_, _: &PinchEvent, _window, cx| {
                cx.stop_propagation();
            }))
            .child(
                div()
                    .id("modal-card-shield")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _: &MouseDownEvent, _window, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|_, _: &MouseUpEvent, _window, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .on_scroll(cx.listener(|_, _: &ScrollEvent, _window, cx| {
                        cx.stop_propagation();
                    }))
                    .on_pinch(cx.listener(|_, _: &PinchEvent, _window, cx| {
                        cx.stop_propagation();
                    }))
                    .child(content),
            )
            .into_any_element()
    }

    fn command_palette_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let entries = self.filtered_palette_entries();
        let count = entries.len();
        let selected = if count == 0 {
            0
        } else {
            self.ui.palette.selected.min(count - 1)
        };
        let query_line = if self.ui.palette.query.is_empty() {
            tr(lang, "palette.placeholder")
        } else {
            format!("> {}", self.ui.palette.query)
        };
        let row_count = entries.len().min(14);
        let rows = entries
            .into_iter()
            .enumerate()
            .take(row_count)
            .map(|(index, entry)| {
                let active = index == selected;
                let (glyph, status_color) = match entry.availability {
                    command_palette::PaletteAvailability::Available => ("▸", CYAN),
                    command_palette::PaletteAvailability::Unavailable(_) => ("◇", AMBER),
                    command_palette::PaletteAvailability::Reference(_) => ("≡", MUTED),
                };
                let action = entry.action;
                let executable = entry.is_executable();
                let mut row = div()
                    .id(SharedString::from(format!("palette-row-{index}")))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if active { CYAN } else { LINE }))
                    .bg(rgb(if active { 0x0E2635 } else { 0x070E17 }))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        window.focus(&this.focus_handle, cx);
                        if executable && let Some(action) = action {
                            this.invoke_palette_action(action, cx);
                        } else {
                            this.ui.palette.selected = index;
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(status_color))
                                            .child(glyph),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(if executable { TEXT } else { MUTED }))
                                            .child(entry.label.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(MUTED))
                                            .child(tr(lang, entry.group.label_key())),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(CYAN))
                                            .child(entry.shortcut.unwrap_or("").to_string()),
                                    ),
                            ),
                    );
                if active {
                    let detail = if let Some(reason) = entry.availability.reason_key() {
                        format!("{} · {}", entry.detail, tr(lang, reason))
                    } else {
                        entry.detail.clone()
                    };
                    row = row.child(
                        div()
                            .text_xs()
                            .text_color(rgb(if executable { MUTED } else { AMBER }))
                            .child(detail),
                    );
                }
                row
            })
            .collect::<Vec<_>>();
        let list = if count == 0 {
            div()
                .text_xs()
                .text_color(rgb(AMBER))
                .child(tr(lang, "palette.no_matches"))
        } else {
            let mut list = div().flex().flex_col().gap_1().children(rows);
            if count > row_count {
                list = list.child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(format!("… {} total", count)),
                );
            }
            list
        };
        let card = div()
            .w(relative(0.72))
            .max_w(px(self.metrics().scaled(980.0)))
            .max_h(px(self.metrics().scaled(860.0)))
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .rounded_md()
            .border_2()
            .border_color(rgb(CYAN))
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "palette.title")),
                    )
                    .child(Self::compact_button(
                        "palette-close",
                        tr(lang, "common.close"),
                        false,
                        AMBER,
                        cx,
                        |this, _w, cx| this.close_overlay(cx),
                    )),
            )
            .child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(PANEL_ALT))
                    .border_1()
                    .border_color(rgb(LINE))
                    .text_xs()
                    .text_color(rgb(if self.ui.palette.query.is_empty() {
                        MUTED
                    } else {
                        TEXT
                    }))
                    .child(query_line),
            )
            .child(list)
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "palette.hint")),
            );
        Self::modal_backdrop(cx, card, |this, cx| this.close_overlay(cx))
    }

    fn settings_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let language_buttons = Language::ALL
            .into_iter()
            .map(|language| {
                let active = self.ui.language == language;
                let label = format!(
                    "{} {} · {}",
                    if active { "●" } else { "○" },
                    language.code().to_ascii_uppercase(),
                    language.endonym()
                );
                let id = match language {
                    Language::En => "settings-lang-en",
                    Language::Ru => "settings-lang-ru",
                };
                Self::compact_button(id, label, active, CYAN, cx, move |this, _w, cx| {
                    this.set_language(language, cx);
                })
            })
            .collect::<Vec<_>>();
        let status_legend = STATUS_CUES
            .iter()
            .map(|cue| {
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(cue.color))
                    .text_xs()
                    .text_color(rgb(cue.color))
                    .child(format!(
                        "{} {} ({})",
                        cue.glyph,
                        tr(lang, cue.label_key),
                        cue.pattern
                    ))
            })
            .collect::<Vec<_>>();
        let onboarding_label = if self.ui.onboarding.dismissed {
            tr(lang, "onboarding.reopen")
        } else {
            tr(lang, "onboarding.dismiss")
        };
        let scale = self.ui.visual.ui_scale_percent;
        let effective = self.last_effective;
        let inspector_text = match effective.inspector_width {
            Some(width) => format!("{width:.0}px"),
            None if self.ui.layout.is_collapsed(PanelId::Inspector) => {
                tr(lang, "settings.panel_hidden").to_string()
            }
            None => tr(lang, "settings.panel_auto_hidden").to_string(),
        };
        let timeline_text = match effective.timeline_height {
            Some(height) => format!("{height:.0}px"),
            None if self.ui.layout.is_collapsed(PanelId::Timeline) => {
                tr(lang, "settings.panel_hidden").to_string()
            }
            None => tr(lang, "settings.panel_auto_hidden").to_string(),
        };
        let layout_mode = tr(
            lang,
            if effective.compact {
                "layout.mode.compact"
            } else {
                "layout.mode.standard"
            },
        );
        let card = div()
            .id("settings-overlay")
            .w(relative(0.76))
            .max_w(px(self.metrics().scaled(1040.0)))
            .max_h(px(self.metrics().scaled(880.0)))
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .overflow_y_scroll()
            .rounded_md()
            .border_2()
            .border_color(rgb(CYAN))
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "settings.title")),
                    )
                    .child(Self::compact_button(
                        "settings-close",
                        tr(lang, "settings.close"),
                        false,
                        AMBER,
                        cx,
                        |this, _w, cx| this.close_overlay(cx),
                    )),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "settings.world_untouched")),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "settings.language")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "settings.language_help")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .children(language_buttons),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "settings.onboarding")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "settings.onboarding_help")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(Self::compact_button(
                                "settings-onboarding-toggle",
                                onboarding_label,
                                false,
                                CYAN,
                                cx,
                                |this, _w, cx| {
                                    this.ui.onboarding.toggle();
                                    this.sync_ui_session_file();
                                    cx.notify();
                                },
                            ))
                            .child(Self::compact_button(
                                "settings-onboarding-reset",
                                tr(lang, "settings.onboarding_reset"),
                                false,
                                AMBER,
                                cx,
                                |this, _w, cx| this.reset_onboarding(cx),
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "settings.layout")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "settings.layout_help")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(Self::compact_button(
                                "settings-layout-reset",
                                tr(lang, "settings.layout_reset"),
                                false,
                                CYAN,
                                cx,
                                |this, _w, cx| this.reset_layout(cx),
                            ))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                "{}: {} · {} {} · {} {}",
                                tr(lang, "layout.mode.label"),
                                layout_mode,
                                tr(lang, "settings.effective_inspector"),
                                inspector_text,
                                tr(lang, "settings.effective_timeline"),
                                timeline_text,
                            ))),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "settings.layout_hint")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "settings.visual")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(Self::compact_button(
                                "settings-reduced-motion",
                                format!(
                                    "{} {}",
                                    if self.ui.visual.reduced_motion {
                                        "●"
                                    } else {
                                        "○"
                                    },
                                    tr(lang, "settings.reduced_motion")
                                ),
                                self.ui.visual.reduced_motion,
                                CYAN,
                                cx,
                                |this, _w, cx| this.toggle_reduced_motion(cx),
                            ))
                            .child(Self::compact_button(
                                "settings-scale-down",
                                "− 25%",
                                false,
                                CYAN,
                                cx,
                                |this, _w, cx| this.adjust_ui_scale(-25, cx),
                            ))
                            .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                                "{} {}%",
                                tr(lang, "settings.scale"),
                                scale
                            )))
                            .child(Self::compact_button(
                                "settings-scale-up",
                                "+ 25%",
                                false,
                                CYAN,
                                cx,
                                |this, _w, cx| this.adjust_ui_scale(25, cx),
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "settings.reduced_motion_help")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "settings.scale_help")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(AMBER))
                            .child(tr(lang, "settings.reset_session")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "settings.session_untouched")),
                    )
                    .child(Self::compact_button(
                        "settings-session-reset",
                        tr(lang, "settings.reset_session"),
                        false,
                        AMBER,
                        cx,
                        |this, _w, cx| this.reset_ui_session(cx),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "settings.a11y")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "settings.a11y_help")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(AMBER))
                            .child(tr(lang, ACCESSIBILITY_SPIKE.note_key)),
                    )
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "{} · {}",
                        tr(lang, "a11y.focus_ring"),
                        ACCESSIBILITY_SPIKE.platform_tree
                    )))
                    .child(div().flex().flex_wrap().gap_1().children(status_legend)),
            );
        Self::modal_backdrop(cx, card, |this, cx| this.close_overlay(cx))
    }

    fn world_wizard_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let wizard = self.ui.wizard.clone();
        let steps = WizardStep::ALL
            .into_iter()
            .map(|step| {
                let active = wizard.step == step;
                let label = format!(
                    "{} {}",
                    if active { "●" } else { "○" },
                    tr(lang, step.label_key())
                );
                let id = match step {
                    WizardStep::Mode => "wizard-tab-mode",
                    WizardStep::Scenario => "wizard-tab-scenario",
                    WizardStep::WorldConfig => "wizard-tab-config",
                    WizardStep::Review => "wizard-tab-review",
                };
                Self::compact_button(id, label, active, CYAN, cx, move |this, _w, cx| {
                    let _ = this.ui.wizard.goto_step(step);
                    cx.notify();
                })
            })
            .collect::<Vec<_>>();

        let mut body = div().flex().flex_col().gap_2();
        match wizard.step {
            WizardStep::Mode => {
                body = body
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "wizard.mode_help")),
                    )
                    .child(
                        div().flex().flex_col().gap_1().child(
                            div()
                                .text_xs()
                                .text_color(rgb(CYAN))
                                .child(tr(lang, "wizard.mode_help_label")),
                        ),
                    );
                let mode_buttons = GameMode::ALL
                    .into_iter()
                    .map(|mode| {
                        let active = wizard.mode == mode;
                        let label = format!(
                            "{} {}",
                            if active { "●" } else { "○" },
                            mode.canonical_name()
                        );
                        let id = match mode {
                            GameMode::Genesis => "wizard-mode-genesis",
                            GameMode::GodMode => "wizard-mode-god-mode",
                            GameMode::EvolutionLab => "wizard-mode-evolution-lab",
                            GameMode::Survival => "wizard-mode-survival",
                            GameMode::Arena => "wizard-mode-arena",
                            GameMode::DirectedEvolution => "wizard-mode-directed-evolution",
                            GameMode::Ecosystem => "wizard-mode-ecosystem",
                            GameMode::Observer => "wizard-mode-observer",
                            GameMode::Multiverse => "wizard-mode-multiverse",
                        };
                        Self::compact_button(id, label, active, CYAN, cx, move |this, _w, cx| {
                            this.ui.wizard.set_mode(mode);
                            cx.notify();
                        })
                    })
                    .collect::<Vec<_>>();
                let tools = wizard
                    .mode
                    .tools()
                    .into_iter()
                    .map(|tool| {
                        let (glyph, _color) = match tool.availability {
                            game_modes::ToolAvailability::Available => ("✓", TEAL),
                            game_modes::ToolAvailability::Unavailable(_) => ("◇", AMBER),
                        };
                        Self::metric_row(
                            tr(lang, tool.label_key),
                            format!(
                                "{glyph} {}",
                                if tool.availability.is_available() {
                                    tr(lang, "common.available")
                                } else {
                                    tr(lang, "common.unavailable")
                                }
                            ),
                        )
                    })
                    .collect::<Vec<_>>();
                body = body
                    .child(div().flex().flex_wrap().gap_1().children(mode_buttons))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .pt_2()
                            .border_t_1()
                            .border_color(rgb(LINE))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child(format!(
                                        "{} · {}",
                                        wizard.mode.canonical_name(),
                                        wizard.mode.id()
                                    )),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT))
                                    .child(tr(lang, wizard.mode.description_key())),
                            )
                            .child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                                "{}: {}",
                                tr(lang, "wizard.honest_support"),
                                tr(lang, wizard.mode.support_key())
                            ))),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "wizard.tool_availability")),
                    )
                    .child(div().flex().flex_col().children(tools));
            }
            WizardStep::Scenario => {
                body = body
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "wizard.scenario_help")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "wizard.scenario_help_label")),
                    );
                let scenario_buttons = ScenarioId::ALL
                    .into_iter()
                    .map(|scenario| {
                        let active = wizard.scenario == scenario;
                        let label = format!("{} {}", if active { "●" } else { "○" }, scenario.id());
                        let id = match scenario {
                            ScenarioId::GenesisPhototroph => "wizard-scenario-genesis",
                            ScenarioId::DarkStarvation => "wizard-scenario-dark",
                            ScenarioId::S1LightGradient => "wizard-scenario-s1",
                            ScenarioId::S1LightGradientG1 => "wizard-scenario-s1-g1",
                            ScenarioId::S2PatchyNutrients => "wizard-scenario-s2-patchy",
                            ScenarioId::S2UniformControl => "wizard-scenario-s2-uniform",
                            ScenarioId::S3PeriodicStress => "wizard-scenario-s3",
                        };
                        Self::compact_button(id, label, active, CYAN, cx, move |this, _w, cx| {
                            this.ui.wizard.select_scenario(scenario);
                            cx.notify();
                        })
                    })
                    .collect::<Vec<_>>();
                let recommended = wizard.mode.recommended_scenario();
                body = body
                    .child(div().flex().flex_wrap().gap_1().children(scenario_buttons))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .pt_2()
                            .border_t_1()
                            .border_color(rgb(LINE))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child(wizard.scenario.id()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT))
                                    .child(tr(lang, wizard.scenario.description_key())),
                            )
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                "{}: {}",
                                tr(lang, "wizard.recommended"),
                                recommended.id()
                            )))
                            .child(Self::compact_button(
                                "wizard-use-recommended-scenario",
                                format!("{} {}", tr(lang, "wizard.recommended"), recommended.id()),
                                false,
                                CYAN,
                                cx,
                                |this, _w, cx| {
                                    this.ui.wizard.use_recommended_scenario();
                                    cx.notify();
                                },
                            )),
                    );
            }
            WizardStep::WorldConfig => {
                let draft = wizard.draft.clone();
                let errors = wizard.validation();
                let field_rows = [
                    (
                        "wizard-field-seed",
                        "wizard.field.seed",
                        draft.seed.clone(),
                        ConfigField::Seed,
                    ),
                    (
                        "wizard-field-ticks",
                        "wizard.field.ticks",
                        draft.ticks.clone(),
                        ConfigField::Ticks,
                    ),
                    (
                        "wizard-field-cells",
                        "wizard.field.initial_cells",
                        draft.initial_cells.clone(),
                        ConfigField::InitialCells,
                    ),
                    (
                        "wizard-field-width",
                        "wizard.field.width",
                        draft.world_width_cells.clone(),
                        ConfigField::Width,
                    ),
                    (
                        "wizard-field-height",
                        "wizard.field.height",
                        draft.world_height_cells.clone(),
                        ConfigField::Height,
                    ),
                    (
                        "wizard-field-rate",
                        "wizard.field.mutation_rate",
                        draft.mutation_rate_ppm.clone(),
                        ConfigField::MutationRate,
                    ),
                    (
                        "wizard-field-light",
                        "wizard.field.light",
                        draft.light_q16.clone(),
                        ConfigField::Light,
                    ),
                    (
                        "wizard-field-nutrients",
                        "wizard.field.nutrients",
                        draft.nutrients_q16.clone(),
                        ConfigField::Nutrients,
                    ),
                    (
                        "wizard-field-toxins",
                        "wizard.field.toxins",
                        draft.toxins_q16.clone(),
                        ConfigField::Toxins,
                    ),
                    (
                        "wizard-field-temperature",
                        "wizard.field.temperature",
                        draft.temperature_q16.clone(),
                        ConfigField::Temperature,
                    ),
                ]
                .into_iter()
                .map(|(id, label_key, value, field)| {
                    let error = errors
                        .iter()
                        .find(|error| error.field == field)
                        .map(|error| tr(lang, error.error.key()));
                    let active = wizard.active_config_field == Some(field);
                    div()
                        .id(id)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .px_2()
                        .py(scaled_rem(3.0))
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(if active {
                            CYAN
                        } else if error.is_some() {
                            AMBER
                        } else {
                            LINE
                        }))
                        .bg(rgb(if active { 0x0E2635 } else { PANEL_ALT }))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            window.focus(&this.focus_handle, cx);
                            this.ui.wizard.active_config_field = Some(field);
                            cx.notify();
                        }))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(tr(lang, label_key)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .items_end()
                                .child(
                                    div()
                                        .px_2()
                                        .py(scaled_rem(2.0))
                                        .rounded_sm()
                                        .border_1()
                                        .border_color(rgb(if error.is_some() {
                                            AMBER
                                        } else {
                                            LINE
                                        }))
                                        .text_xs()
                                        .text_color(rgb(TEXT))
                                        .child(value),
                                )
                                .children(error.map(|text| {
                                    div()
                                        .text_xs()
                                        .text_color(rgb(AMBER))
                                        .child(format!("⚠ {text}"))
                                })),
                        )
                })
                .collect::<Vec<_>>();
                let differs = !draft.matches_scenario(wizard.scenario);
                body = body
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "wizard.config_help")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "wizard.config_help_label")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "wizard.edit_hint")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(if differs { AMBER } else { TEAL }))
                            .child(tr(
                                lang,
                                if differs {
                                    "wizard.config_differs"
                                } else {
                                    "wizard.config_matches"
                                },
                            )),
                    )
                    .child(Self::compact_button(
                        "wizard-toggle-mutation",
                        format!(
                            "{} {}: {}",
                            if draft.mutation_enabled { "●" } else { "○" },
                            tr(lang, "wizard.field.mutation"),
                            tr(
                                lang,
                                if draft.mutation_enabled {
                                    "common.on"
                                } else {
                                    "common.off"
                                }
                            )
                        ),
                        draft.mutation_enabled,
                        CYAN,
                        cx,
                        |this, _w, cx| {
                            this.ui.wizard.draft.mutation_enabled =
                                !this.ui.wizard.draft.mutation_enabled;
                            cx.notify();
                        },
                    ))
                    .child(div().flex().flex_col().children(field_rows));
                if errors.is_empty() {
                    body = body.child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEAL))
                            .child(format!("✓ {}", tr(lang, "common.available"))),
                    );
                } else {
                    body = body.child(
                        div()
                            .text_xs()
                            .text_color(rgb(AMBER))
                            .child(format!("⚠ {}", tr(lang, "wizard.invalid"))),
                    );
                }
            }
            WizardStep::Review => {
                let intent = self.ui.session_intent.as_ref();
                body = body
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "wizard.review_help")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "wizard.review_help_label")),
                    )
                    .child(Self::metric_row(
                        tr(lang, "wizard.step_mode"),
                        format!("{} ({})", wizard.mode.canonical_name(), wizard.mode.id()),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "wizard.step_scenario"),
                        wizard.scenario.id(),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "wizard.field.seed"),
                        wizard.draft.seed.clone(),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "wizard.field.ticks"),
                        wizard.draft.ticks.clone(),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "wizard.field.initial_cells"),
                        wizard.draft.initial_cells.clone(),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "wizard.field.width"),
                        format!(
                            "{} × {}",
                            wizard.draft.world_width_cells, wizard.draft.world_height_cells
                        ),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "wizard.field.mutation"),
                        tr(
                            lang,
                            if wizard.draft.mutation_enabled {
                                "common.on"
                            } else {
                                "common.off"
                            },
                        ),
                    ))
                    .child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                        "⚠ {}: {}",
                        tr(lang, "wizard.launch_unavailable_title"),
                        tr(lang, "wizard.launch_unavailable_body")
                    )))
                    .child(Self::compact_button(
                        "wizard-apply-intent",
                        tr(lang, "wizard.apply_intent"),
                        false,
                        CYAN,
                        cx,
                        |this, _w, cx| {
                            let result = this.ui.apply_wizard_intent();
                            if let Err(WizardBlock::InvalidConfig(_)) = result {
                                this.ui.wizard.notice = Some(WizardNotice::InvalidConfig);
                            }
                            cx.notify();
                        },
                    ))
                    .child(Self::compact_button(
                        "wizard-launch-unavailable",
                        tr(lang, "wizard.launch"),
                        false,
                        AMBER,
                        cx,
                        |this, _w, cx| {
                            this.ui.wizard.notice = Some(WizardNotice::InvalidConfig);
                            cx.notify();
                        },
                    ));
                if let Some(saved) = intent {
                    body = body.child(div().text_xs().text_color(rgb(TEAL)).child(format!(
                        "✓ {} · {} · {} · {}",
                        tr(lang, "wizard.saved_intent"),
                        saved.mode.canonical_name(),
                        saved.scenario.id(),
                        if saved.ui_local_only {
                            "UI-local"
                        } else {
                            "world"
                        }
                    )));
                }
            }
        }
        if let Some(notice) = wizard.notice {
            let (glyph, text) = match notice {
                WizardNotice::InvalidConfig => ("⚠", tr(lang, "wizard.invalid")),
                WizardNotice::IntentSaved => ("✓", tr(lang, "wizard.saved_intent")),
            };
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(if notice == WizardNotice::InvalidConfig {
                        AMBER
                    } else {
                        TEAL
                    }))
                    .child(format!("{glyph} {text}")),
            );
        }

        let nav = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(Self::compact_button(
                        "wizard-back",
                        tr(lang, "common.back"),
                        false,
                        CYAN,
                        cx,
                        |this, _w, cx| {
                            this.ui.wizard.back();
                            cx.notify();
                        },
                    ))
                    .child(Self::compact_button(
                        "wizard-next",
                        tr(lang, "common.next"),
                        false,
                        CYAN,
                        cx,
                        |this, _w, cx| {
                            let _ = this.ui.wizard.advance();
                            cx.notify();
                        },
                    )),
            )
            .child(Self::compact_button(
                "wizard-close",
                tr(lang, "wizard.close"),
                false,
                AMBER,
                cx,
                |this, _w, cx| this.close_overlay(cx),
            ));

        let card = div()
            .id("wizard-overlay")
            .w(relative(0.82))
            .max_w(px(self.metrics().scaled(1120.0)))
            .max_h(px(self.metrics().scaled(880.0)))
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .overflow_y_scroll()
            .rounded_md()
            .border_2()
            .border_color(rgb(CYAN))
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "wizard.title")),
                    )
                    .child(Self::metric_row(
                        tr(lang, "wizard.current_mode"),
                        format!(
                            "{} · {}",
                            wizard.mode.canonical_name(),
                            wizard.scenario.id()
                        ),
                    )),
            )
            .child(div().flex().flex_wrap().gap_1().children(steps))
            .child(body)
            .child(nav);
        Self::modal_backdrop(cx, card, |this, cx| this.close_overlay(cx))
    }

    fn overlay_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        match self.ui.overlay {
            Overlay::None => None,
            Overlay::CommandPalette => Some(self.command_palette_overlay(cx)),
            Overlay::Settings => Some(self.settings_overlay(cx)),
            Overlay::WorldWizard => Some(self.world_wizard_overlay(cx)),
            Overlay::GenomeLab => Some(self.genome_lab_overlay(cx)),
            Overlay::Checkpoints => Some(self.checkpoints_overlay(cx)),
            Overlay::Interventions => Some(self.interventions_overlay(cx)),
            Overlay::Timeline => Some(self.timeline_overlay(cx)),
            Overlay::WorldBrowser => Some(self.world_browser_overlay(cx)),
            Overlay::AiActivity => Some(self.ai_activity_overlay(cx)),
        }
    }
}

impl Render for VitageneDesktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = self.apply_pending_fit();
        if self.pending_fit.is_some() {
            self.poll_requested = true;
        }
        // Keep a GPU animation frame loop only while the bridge is active or a
        // one-shot poll (initial frame / command result) was requested. Paused
        // windows schedule no frames and repaint only on input.
        let status = self.bridge.status();
        let should_schedule = status.state == SimState::Running
            || status.state == SimState::Stepping
            || status.pending_any()
            || self.pending_cell_query_retry.is_some()
            || self.has_pending_debug_work()
            || self.checkpoints_has_pending_work()
            || self.timeline_has_pending_work()
            || self.world_browser_has_pending_work()
            || self.ai_activity_has_pending_work()
            || self.v2_has_pending_work()
            || self.gap_banner.is_some()
            || self.poll_requested;
        if should_schedule && !self.frame_scheduled {
            self.frame_scheduled = true;
            cx.on_next_frame(window, |this, _window, cx| {
                this.frame_scheduled = false;
                this.on_animation_frame(cx);
            });
        }

        let metrics = self.metrics();
        window.set_rem_size(px(metrics.rem_size_px()));
        let viewport = window.viewport_size();
        let effective = self
            .ui
            .effective_layout(viewport.width.as_f32(), viewport.height.as_f32());
        self.last_effective = effective;
        if self.panel_drag.is_none() {
            self.sync_ui_session_file();
        }
        let hud = self.hud();
        let overlay = self.overlay_view(cx);
        let show_inspector = effective.inspector_width.is_some();

        let mut workspace = div()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .overflow_hidden()
            .child(self.left_rail(cx))
            .child(self.center_column(&hud, effective, cx));
        if show_inspector {
            workspace = workspace
                .child(self.inspector_resize_handle(cx))
                .child(self.inspector(&hud, effective, cx));
        }

        let mut root = div()
            .id("vitagene-root")
            .track_focus(&self.focus_handle)
            .key_context("VitageneLab")
            .on_key_down(cx.listener(Self::on_root_key_down))
            .on_key_up(cx.listener(Self::on_root_key_up))
            .on_mouse_move(cx.listener(Self::on_root_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_root_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_root_mouse_up_out))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .child(self.top_bar(&hud, cx))
            .child(workspace)
            .child(self.status_bar(&hud));
        if let Some(overlay) = overlay {
            root = root.child(overlay);
        }
        root
    }
}

/// Fills `{}` placeholders in a localized catalog string from left to right.
fn tr_fmt(lang: Language, key: &str, args: &[&str]) -> String {
    let mut out = tr(lang, key);
    for arg in args {
        out = out.replacen("{}", arg, 1);
    }
    out
}

/// Formats an integer with `,` thousands separators.
fn fmt_count(value: usize) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn short_hex(hex: &str, chars: usize) -> String {
    hex.chars().take(chars).collect()
}

fn main() {
    application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx: &mut App| {
            let bounds = Bounds::centered(None, size(px(1680.0), px(1000.0)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                |window, cx| cx.new(|cx| VitageneDesktop::new(window, cx)),
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}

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

mod demo_world;
#[cfg(test)]
mod desktop_tests;
mod sim_bridge;
mod world_viewport;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext, Bounds, ClickEvent, Context, CursorStyle, Div, FontWeight, Image, ImageFormat,
    KeyDownEvent, KeyUpEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PinchEvent, Pixels, Point, QuitMode, Render, ScrollDelta, ScrollEvent, SharedString, Stateful,
    Window, WindowBounds, WindowOptions, div, prelude::*, px, relative, rgb, rgba, size,
};
use gpui_platform::application;
use vitagene_protocol::sim::{
    CellDetailsV1, FrameCellV1, SimErrorV1, SimFrameV1, SimReplyResultV1, SimState, SnapshotRefV1,
};
use vitagene_render::{
    GLOW_PALETTE, GlowAtlasSpec, LodConfig, LodTier, RenderBond, RenderCell, Vec2, WorldRect,
    WorldSnapshot, fixed_to_f32, glow_atlas_png,
};

use demo_world::WORLD_BOUNDS;
use sim_bridge::{
    BridgeNotice, BridgeStatus, CommandOutcome, DEFAULT_FRAME_RATE_HZ, FrameDelivery, QueryReply,
    SPEED_PRESETS, SimBridge, format_speed,
};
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

    fn accept(&mut self, frame: Arc<SimFrameV1>, gap: bool, running: bool, now: Instant) {
        let snapshot = Arc::new(snapshot_from_sim_frame(&frame));
        let same_context = self.current_frame.as_ref().is_some_and(|previous| {
            previous.world_id == frame.world_id
                && previous.branch_id == frame.branch_id
                && previous.world_epoch == frame.world_epoch
        });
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
    /// Cell data displayed by the inspector (snapshot data when stale).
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
    cell_details: Option<CachedCellDetails>,
    pending_cell_query: Option<PendingCellQuery>,
    pending_cell_query_retry: Option<CellQueryRetry>,
    cell_query_attempt: u8,
    last_cell_query_snapshot: Option<(u64, u64, u64)>,
    last_cell_query_error: Option<SimErrorV1>,
    pending_fit: Option<WorldRect>,
}

impl VitageneDesktop {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let bridge = SimBridge::spawn_scheduler().unwrap_or_else(|error| {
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
        Self::from_bridge(window, cx, bridge)
    }

    /// Builds the desktop view over an already-spawned bridge without sending
    /// an initial Play command. Test seam for deterministic GPUI window tests.
    fn from_bridge(window: &mut Window, cx: &mut Context<Self>, bridge: SimBridge) -> Self {
        let atlas_spec = GlowAtlasSpec::default();
        let atlas_png = glow_atlas_png(&atlas_spec, &GLOW_PALETTE);
        let atlas_image = Arc::new(Image::from_bytes(ImageFormat::Png, atlas_png));

        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        Self {
            bridge,
            focus_handle,
            shared: Rc::new(RefCell::new(SharedViewport::new())),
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
            cell_details: None,
            pending_cell_query: None,
            pending_cell_query_retry: None,
            cell_query_attempt: 0,
            last_cell_query_snapshot: None,
            last_cell_query_error: None,
            pending_fit: None,
        }
    }

    #[cfg(test)]
    fn new_for_test(window: &mut Window, cx: &mut Context<Self>, bridge: SimBridge) -> Self {
        Self::from_bridge(window, cx, bridge)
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
        let total_cells = current
            .map(|frame| frame.summary.cell_count as usize)
            .or_else(|| view_frame.map(|frame| frame.total_cells))
            .unwrap_or(0);
        let total_bonds = current
            .map(|frame| frame.summary.bond_count as usize)
            .unwrap_or(0);
        let selected = shared.selection.as_ref().map(|state| {
            let stale = current.is_none_or(|frame| !state.reference.is_same_snapshot(frame));
            let current_cell = current.and_then(|frame| find_cell(frame, state.reference.cell_id));
            let current_present = current_cell.is_some();
            let cell = if stale {
                state.cell
            } else {
                current_cell.copied().unwrap_or(state.cell)
            };
            let bond_count = if stale {
                state.bond_count
            } else {
                current
                    .map(|frame| cell_bond_count(frame, state.reference.cell_id))
                    .unwrap_or(state.bond_count)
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
                } else {
                    format!(
                        "GetCell · cached snapshot tick {} rev {} (frame advanced)",
                        details.snapshot.tick, details.snapshot.revision
                    )
                }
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
            let query_error = self.last_cell_query_error.as_ref().map(|error| {
                if let Some(retry) = &self.pending_cell_query_retry {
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
                }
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
        Hud {
            status,
            alpha: self.frames.alpha.clamp(0.0, 1.0),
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
        }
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

    fn request_resync(&mut self, cx: &mut Context<Self>) {
        let _ = self.bridge.request_keyframe();
        self.gap_banner = None;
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
        for reply in self.bridge.take_query_results() {
            self.handle_query_reply(reply, now);
        }
    }

    /// Correlates one query reply with the single in-flight `GetCell` request.
    /// A retryable failure schedules a bounded retry for the same snapshot key
    /// without touching selection or cached details.
    fn handle_query_reply(&mut self, reply: QueryReply, now: Instant) {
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
                    self.cell_details = Some(CachedCellDetails {
                        snapshot: details.snapshot.clone(),
                        details,
                    });
                    self.last_cell_query_error = None;
                    self.pending_cell_query_retry = None;
                    self.cell_query_attempt = 0;
                }
            }
            Ok(_) => {}
            Err(error) => {
                self.last_cell_query_error = Some(error.clone());
                if error.retryable {
                    self.schedule_cell_query_retry(key, pending.attempt, now);
                } else {
                    self.pending_cell_query_retry = None;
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
        let query_key = (frame.tick, frame.revision, cell_id);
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
        let already_cached = self.cell_details.as_ref().is_some_and(|cache| {
            cache.details.cell_id == cell_id
                && cache.snapshot.tick == frame.tick
                && cache.snapshot.revision == frame.revision
        });
        if already_cached {
            return;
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
    // Frame polling + interpolation
    // ----------------------------------------------------------------------

    fn poll_bridge(&mut self, now: Instant) {
        for notice in self.bridge.drain_notices() {
            match notice {
                BridgeNotice::FrameGap(gap) => {
                    self.gap_banner = Some(format!(
                        "FRAME GAP · frames {}..{} skipped · α snapped to 1",
                        gap.last_frame_id, gap.next_available_frame_id
                    ));
                    self.frames.snap_for_resync();
                }
                BridgeNotice::StaleFrame {
                    reason, frame_id, ..
                } => {
                    self.gap_banner = Some(format!(
                        "STALE FRAME #{frame_id} DROPPED · {} · keyframe requested",
                        reason.label()
                    ));
                    self.frames.snap_for_resync();
                }
                BridgeNotice::InvalidFrame { frame_id, detail } => {
                    self.gap_banner = Some(format!("INVALID FRAME #{frame_id} DROPPED · {detail}"));
                    self.frames.snap_for_resync();
                }
                BridgeNotice::Resync { reason, count } => {
                    self.gap_banner = Some(format!("RESYNC #{count} · {reason}"));
                    self.frames.snap_for_resync();
                }
                BridgeNotice::CommandError(_) | BridgeNotice::SourceError(_) => {
                    // Surfaced through `status.last_error` and the state chip.
                }
            }
        }

        let was_running = self.bridge.status().state == SimState::Running;
        if let Some(delivery) = self.bridge.poll_frame() {
            self.accept_delivery(delivery, was_running, now);
        }
        self.drain_query_results(now);
        self.maybe_query_cell_details(now);
        let _ = self.apply_pending_fit();
        if self.bridge.status().state != SimState::Running {
            self.frames.snap();
        }
    }

    fn accept_delivery(&mut self, delivery: FrameDelivery, was_running: bool, now: Instant) {
        let frame = delivery.frame;
        let gap = delivery.gap;
        if let Some(gap_event) = &gap {
            // A first-ever delivery skipping startup frames (last_frame_id == 0)
            // snaps silently; gaps relative to displayed history raise a banner.
            if !(self.frames.current_frame.is_none() && gap_event.last_frame_id == 0) {
                self.gap_banner = Some(format!(
                    "FRAME GAP · frames {}..{} skipped · α snapped to 1",
                    gap_event.last_frame_id, gap_event.next_available_frame_id
                ));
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
        }
        let has_gap = gap.is_some();
        self.frames
            .accept(Arc::clone(&frame), has_gap, was_running && !has_gap, now);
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
        self.shared.borrow_mut().selection = Some(state);
        // Selection changes snap visual interpolation to the committed frame.
        self.snap_interpolation();
        self.maybe_query_cell_details(Instant::now());
    }

    fn clear_selection_inner(&mut self, cx: &mut Context<Self>) {
        let had_selection = {
            let mut shared = self.shared.borrow_mut();
            let had = shared.selection.take().is_some();
            shared.hover = None;
            had
        };
        self.reset_cell_query_state();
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
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        let key = event.keystroke.key.as_str();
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

    fn metric_row(label: &'static str, value: impl Into<SharedString>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .py(px(5.0))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(label),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT))
                    .text_right()
                    .child(value.into()),
            )
    }

    /// Energy row with explicit raw / `u` / `E` units (`1u = 256 raw`,
    /// `1E = 65536 raw`). The bar is the normalized `E` value for display only.
    fn energy_row(raw: i32) -> impl IntoElement {
        let e_value = raw as f32 / 65536.0;
        let u_value = raw as f32 / 256.0;
        let bar_fraction = e_value.clamp(0.0, 1.0);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .py(px(5.0))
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
                            .child("Energy"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .text_right()
                            .child(format!("E {e_value:.4} · u {u_value:.2} · raw {raw}")),
                    ),
            )
            .child(
                div()
                    .h(px(5.0))
                    .w_full()
                    .rounded_full()
                    .bg(rgb(0x0E1F2C))
                    .child(
                        div()
                            .h(px(5.0))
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
        match status.state {
            SimState::Paused => StateVisual {
                label,
                glyph: "‖",
                color: MUTED,
                dashed: false,
            },
            SimState::Running => StateVisual {
                label,
                glyph: "▶",
                color: TEAL,
                dashed: false,
            },
            SimState::Stepping => StateVisual {
                label,
                glyph: "»",
                color: CYAN,
                dashed: false,
            },
            SimState::Restoring => StateVisual {
                label,
                glyph: "↻",
                color: AMBER,
                dashed: true,
            },
            SimState::Error => StateVisual {
                label,
                glyph: "⚠",
                color: AMBER,
                dashed: true,
            },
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
                error.detail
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

    fn empty_world_notice(has_frame: bool, total_cells: usize) -> Option<String> {
        (has_frame && total_cells == 0).then(|| {
            "◇ EMPTY FRAME · SimFrameV1 has 0 cells · nothing to pick or inspect".to_string()
        })
    }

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

    fn top_bar(&self, hud: &Hud) -> impl IntoElement {
        let status = &hud.status;
        let state_visual = Self::state_visual(status);
        let source_visual = Self::source_visual(status);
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
                    .child(format!("STATE · {}", state_visual.label)),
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
            .h(px(46.0))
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
                        "WORLD {} · EPOCH {} · TICK {}",
                        world_hex,
                        status.world_epoch.unwrap_or(0),
                        status.tick
                    )))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("ARTIFICIAL LIFE SANDBOX"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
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

    fn rail_button(label: &'static str, active: bool) -> impl IntoElement {
        let (bg, border, fg) = if active {
            (rgb(0x0E2635), rgb(CYAN), rgb(CYAN))
        } else {
            (rgb(0x0B141F), rgb(LINE), rgb(MUTED))
        };

        div()
            .size(px(30.0))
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

    fn left_rail(&self) -> impl IntoElement {
        div()
            .w(px(52.0))
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .py_4()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(LINE))
            .child(Self::rail_button("W", true))
            .child(Self::rail_button("G", false))
            .child(Self::rail_button("L", false))
            .child(Self::rail_button("A", false))
            .child(Self::rail_button("S", false))
    }

    fn viewport_area(&self, hud: &Hud, cx: &mut Context<Self>) -> impl IntoElement {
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
                "{} SYNTHETIC DEMO · SIMBRIDGE PROTOCOL · FALLBACK",
                source_visual.glyph
            )
        } else {
            format!(
                "{} LIVE · {} · SimFrameV1 FULL",
                source_visual.glyph, hud.status.source_label
            )
        };
        let mut top_left = Self::overlay_chip()
            .absolute()
            .top(px(12.0))
            .left(px(12.0))
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(CYAN))
                    .child("WORLD VIEWPORT · SIMBRIDGE PROTOCOL"),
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
                        "WAITING FOR FIRST SimFrameV1 FULL FRAME…".to_string()
                    } else if hud.total_cells == 0 {
                        format!(
                            "0 cells · {bond_count} bonds · Full SimFrameV1 @ {} Hz target · α {:.2}",
                            DEFAULT_FRAME_RATE_HZ, hud.alpha
                        )
                    } else {
                        format!(
                            "{cell_count} cells · {bond_count} bonds · Full SimFrameV1 @ {} Hz target · α {:.2}",
                            DEFAULT_FRAME_RATE_HZ, hud.alpha
                        )
                    }),
            );
        if synthetic {
            top_left = top_left.border_dashed();
        }
        if let Some(error) = Self::bridge_error_notice(&hud.status) {
            top_left = top_left.child(div().text_xs().text_color(rgb(AMBER)).child(error));
        }
        if let Some(empty) = Self::empty_world_notice(hud.has_frame, hud.total_cells) {
            top_left = top_left.child(div().text_xs().text_color(rgb(AMBER)).child(empty));
        }

        let top_right = Self::overlay_chip()
            .absolute()
            .top(px(12.0))
            .right(px(12.0))
            .flex()
            .flex_col()
            .items_end()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(CYAN))
                    .child(format!("ZOOM {:.2}×", hud.zoom)),
            )
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "VISIBLE {visible} · LOD N {near} / M {mid} / F {far}"
            )));

        let bottom_left = Self::overlay_chip()
            .absolute()
            .left(px(12.0))
            .bottom(px(12.0))
            .max_w(px(820.0))
            .flex()
            .flex_col()
            .gap_1()
            .text_xs()
            .text_color(rgb(MUTED))
            .child(
                "LMB click — select · Ctrl+LMB — deselect cell · Space+drag / MMB drag — pan · wheel — zoom to cursor · Ctrl+wheel — fine zoom",
            )
            .child(
                "F — focus selection · Home — fit world · 0 — reset zoom · Esc — clear selection · Arrows — pan · Space — play/pause",
            );

        let hover_text = Self::hover_status_text(hud.has_frame, hud.total_cells, hud.hover);
        let hover_border = if hud.hover.is_some() {
            rgb(CYAN)
        } else {
            rgb(LINE)
        };
        let picking_unavailable = !hud.has_frame || hud.total_cells == 0;
        let mut bottom_right = Self::overlay_chip()
            .absolute()
            .right(px(12.0))
            .bottom(px(12.0))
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
                .top(px(84.0))
                .left(px(12.0))
                .right(px(12.0))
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
                            "RESYNC KEYFRAME",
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

    fn timeline(&self, hud: &Hud, cx: &mut Context<Self>) -> impl IntoElement {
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
            .gap(px(2.0));
        if samples.is_empty() {
            chart = chart
                .items_center()
                .text_xs()
                .text_color(rgb(MUTED))
                .child("WAITING FOR SimFrameV1 SUMMARY…");
        } else {
            for (index, sample) in samples.iter().enumerate() {
                let ratio = (sample.cell_count as f32 / peak).clamp(0.0, 1.0);
                let height = 6.0 + ratio * 62.0;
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
            "PAUSE [SPACE]"
        } else {
            "PLAY [SPACE]"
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

        div()
            .h(px(148.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .bg(rgb(PANEL))
            .border_t_1()
            .border_color(rgb(LINE))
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
                                    .child("POPULATION · FRAME SUMMARY (CELLS/BONDS) · SIMFRAMEV1"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(AMBER))
                                    .child("NO ANALYTICS QUERY IN V1"),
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
                                    div().size(px(6.0)).rounded_full().bg(rgb(if running {
                                        TEAL
                                    } else {
                                        AMBER
                                    })),
                                ),
                            )
                            .child(Self::compact_button(
                                "step-one",
                                "STEP +1",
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
                            .child(div().text_xs().text_color(rgb(MUTED)).child("SPEED"))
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
            .child(chart)
    }

    fn center_column(&self, hud: &Hud, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(self.viewport_area(hud, cx))
            .child(self.timeline(hud, cx))
    }

    fn inspector_selected(&self, view: &SelectedView, cx: &mut Context<Self>) -> Div {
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
        metrics = metrics.child(Self::energy_row(energy_raw));
        metrics = metrics.child(Self::metric_row(
            "Position",
            format!("x {x:+.3} · y {y:+.3} u"),
        ));
        metrics = metrics.child(Self::metric_row(
            "Position raw",
            format!("x {x_raw} · y {y_raw}"),
        ));
        metrics = metrics.child(Self::metric_row(
            "Radius",
            format!("{radius:.3} u · raw {radius_raw}"),
        ));
        metrics = metrics.child(Self::metric_row(
            "Velocity",
            format!("vx {vx:+.3} · vy {vy:+.3}"),
        ));
        metrics = metrics.child(Self::metric_row(
            "Velocity raw",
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
            .unwrap_or_else(|| "Unavailable (GetCell pending/stale)".to_string());
        let integrity_text = details
            .map(|d| {
                format!(
                    "{:.4} · raw {}",
                    d.details.integrity_q16_16 as f32 / 65_536.0,
                    d.details.integrity_q16_16
                )
            })
            .unwrap_or_else(|| "Unavailable".to_string());
        let age_text = details
            .map(|d| format!("{} ticks", d.details.age_ticks))
            .unwrap_or_else(|| "Unavailable".to_string());
        let birth_depth_text = details
            .map(|d| d.details.birth_depth.to_string())
            .unwrap_or_else(|| "Unavailable".to_string());
        let orientation_text = details
            .map(|d| format!("raw {} · not tracked in v1", d.details.orientation_q16_16))
            .unwrap_or_else(|| "Unavailable".to_string());
        let phenotype_text = details
            .map(|d| format!("raw {} · not evaluated in v1", d.details.phenotype_q16_16))
            .unwrap_or_else(|| "Unavailable".to_string());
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
            .unwrap_or_else(|| "Unavailable".to_string());
        let mut get_cell_metrics = div()
            .flex()
            .flex_col()
            .flex_none()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(CYAN))
                    .child("GETCELL · CELLDETAILSV1"),
            )
            .child(Self::metric_row("Query", view.query_note.clone()))
            .child(Self::metric_row("Genome ref", genome_text))
            .child(Self::metric_row("Integrity (Q16.16)", integrity_text))
            .child(Self::metric_row("Age", age_text))
            .child(Self::metric_row("Birth depth", birth_depth_text))
            .child(Self::metric_row("Orientation", orientation_text))
            .child(Self::metric_row("Phenotype", phenotype_text))
            .child(Self::metric_row("Bonds (GetCell)", bonds_details_text));
        get_cell_metrics = get_cell_metrics.child(Self::metric_row(
            "Omitted v1 data",
            "VM registers/trace, resources, sensors, organism",
        ));
        if let Some(error_text) = &view.query_error {
            get_cell_metrics = get_cell_metrics.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(error_text.clone()),
            );
        }

        let mut frame_metrics = div()
            .flex()
            .flex_col()
            .flex_none()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(CYAN))
                    .child("SIMFRAMEV1 · FRAME CELL"),
            )
            .child(Self::metric_row(
                "Kind / visual flags",
                format!("kind {} · flags 0x{:04X}", cell.kind, cell.visual_flags),
            ))
            .child(Self::metric_row(
                "Phenotype color / render",
                format!(
                    "idx {} · render_id {}",
                    cell.phenotype_color_index, cell.render_id
                ),
            ))
            .child(Self::metric_row(
                "Bonds (frame snapshot)",
                format!("{}", view.bond_count),
            ));
        let lod_text = match (view.view_tier, view.view_visible) {
            (Some(tier), true) => format!("{} · visible", tier.label()),
            _ => "culled / off-screen".to_string(),
        };
        frame_metrics = frame_metrics.child(Self::metric_row("View LOD", lod_text));
        frame_metrics = frame_metrics.child(Self::metric_row(
            "Unavailable (v1 gaps)",
            "Resources N/F/B/M/X · VM/trace · Sensors · Organism",
        ));

        let snapshot_line = if let Some(d) = details {
            let relation = if d.matches_current {
                "matches live frame"
            } else {
                "cached snapshot; frame advanced"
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
                    "alive in current frame"
                } else {
                    "NOT PRESENT in current frame"
                };
                format!("tick {tick} · rev {revision} · {presence}")
            }
            _ => "no current frame".to_string(),
        };

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().size(px(10.0)).rounded_sm().bg(palette_color))
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child(format!("CELL #{}", reference.cell_id)),
                            ),
                    )
                    .child(status_chip)
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("snapshot-bound SelectionRef · GetCell + SimFrameV1"),
                    ),
            )
            .child(metrics)
            .child(get_cell_metrics)
            .child(frame_metrics)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(rgb(CYAN)).child("SNAPSHOT"))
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
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Self::pill_button(
                        "focus-selection",
                        "FOCUS [F]",
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.focus_selection(cx),
                    ))
                    .child(Self::pill_button(
                        "clear-selection",
                        "CLEAR [ESC]",
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.clear_selection_inner(cx),
                    )),
            )
    }

    fn inspector_unavailable() -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(CYAN))
                    .child("UNAVAILABLE IN V1"),
            )
            .child(Self::metric_row("Resources N/F/B/M/X", "Unavailable"))
            .child(Self::metric_row("VM / registers / trace", "Unavailable"))
            .child(Self::metric_row("Sensors / ActionResolution", "Unavailable"))
            .child(Self::metric_row("Organism", "Unavailable"))
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Not zero: select a cell for GetCell (genome ref, integrity, age, birth depth, bonds); GetCellVm/trace/organism are not in v1.",
            ))
    }

    fn inspector(&self, hud: &Hud, cx: &mut Context<Self>) -> impl IntoElement {
        let mut panel = div()
            .id("inspector-panel")
            .w(px(310.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .overflow_y_scroll()
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(LINE));

        if let Some(view) = &hud.selected {
            panel = panel.child(self.inspector_selected(view, cx));
        } else {
            let (empty_title, empty_detail) =
                Self::inspector_empty_state(hud.has_frame, hud.total_cells);
            panel = panel
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_xs().text_color(rgb(CYAN)).child("INSPECTOR"))
                        .child(
                            div()
                                .text_lg()
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(TEXT))
                                .child(empty_title),
                        )
                        .child(div().text_xs().text_color(rgb(MUTED)).child(empty_detail)),
                )
                .child(Self::inspector_unavailable());
        }
        if let Some(notice) = Self::bridge_error_notice(&hud.status) {
            panel = panel.child(div().text_xs().text_color(rgb(AMBER)).child(notice));
        }

        let status = &hud.status;
        panel = panel.child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(CYAN))
                        .child("CAMERA · LOCAL VIEW"),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(Self::metric_row("Zoom", format!("{:.2}×", hud.zoom)))
                        .child(Self::metric_row(
                            "Center",
                            format!("x {:+.1} · y {:+.1}", hud.center.x, hud.center.y),
                        ))
                        .child(Self::metric_row(
                            "Viewport",
                            format!("{:.0} × {:.0} px", hud.view_w, hud.view_h),
                        ))
                        .child(Self::metric_row("Alpha", format!("{:.2}", hud.alpha))),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(Self::pill_button(
                            "fit-view",
                            "FIT WORLD [HOME]",
                            false,
                            CYAN,
                            cx,
                            |this, _window, cx| this.fit_world_to_bounds(cx),
                        ))
                        .child(Self::pill_button(
                            "reset-zoom",
                            "ZOOM 1× [0]",
                            false,
                            CYAN,
                            cx,
                            |this, _window, cx| this.reset_zoom(cx),
                        )),
                ),
        );

        let synthetic = status.source_label == "SYNTHETIC DEMO";
        let source_color = if synthetic { AMBER } else { TEAL };
        let source_description = if synthetic {
            "DemoFrameBackend emits deterministic synthetic SimFrameV1 Full frames through SimBridge. This is an explicit fallback source, not the simulation core."
        } else {
            "vitagene-scheduler SimHost runs the real deterministic headless core (embedded G0 phototroph, seed 42, 8 founders, 60 Hz base ticks) and streams 30 Hz Full SimFrameV1 frames. GetCell queries read committed snapshots through the protocol."
        };
        panel = panel.child(
            div()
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
                        .line_height(px(16.0))
                        .text_color(rgb(MUTED))
                        .child(source_description),
                ),
        );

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
        div()
            .h(px(26.0))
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
                    ))),
            )
            .child(div().truncate().child(right_text))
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
            || self.poll_requested;
        if should_schedule && !self.frame_scheduled {
            self.frame_scheduled = true;
            cx.on_next_frame(window, |this, _window, cx| {
                this.frame_scheduled = false;
                this.on_animation_frame(cx);
            });
        }

        let hud = self.hud();

        div()
            .id("vitagene-root")
            .track_focus(&self.focus_handle)
            .key_context("VitageneLab")
            .on_key_down(cx.listener(Self::on_root_key_down))
            .on_key_up(cx.listener(Self::on_root_key_up))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .child(self.top_bar(&hud))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .overflow_hidden()
                    .child(self.left_rail())
                    .child(self.center_column(&hud, cx))
                    .child(self.inspector(&hud, cx)),
            )
            .child(self.status_bar(&hud))
    }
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
            let bounds = Bounds::centered(None, size(px(1320.0), px(820.0)), cx);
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

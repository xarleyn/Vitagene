//! Vitagene desktop shell on GPUI 0.3.
//!
//! Stage 3 visual slice: the static laboratory shell is now wired to a real
//! interactive [`WorldViewport`] driven by `vitagene-render`. The world shown
//! is a **synthetic demo** (drifting bioluminescent cells) — the simulation
//! core is not connected yet; every panel clearly labels it as such.
//!
//! Ownership rules (see `docs/06-interface-gpui.md`): GPUI lives only here, the
//! render layer stays UI-agnostic, and no simulation internals are imported
//! (only the existing `vitagene_core::Tick` marker type).

mod demo_world;
mod world_viewport;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    App, AppContext, Bounds, ClickEvent, Context, CursorStyle, Div, FontWeight, Image, ImageFormat,
    KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PinchEvent, Pixels,
    Point, QuitMode, Render, ScrollDelta, ScrollEvent, SharedString, Stateful, Window,
    WindowBounds, WindowOptions, actions, div, prelude::*, px, relative, rgb, rgba, size,
};
use gpui_platform::application;
use vitagene_core::Tick;
use vitagene_render::{
    GLOW_PALETTE, GlowAtlasSpec, LodConfig, LodTier, PALETTE_SLOTS, Vec2, glow_atlas_png,
};

use demo_world::{DEMO_KINDS, DENSITY_LABELS, DENSITY_PRESETS, DemoWorld};
use world_viewport::{SharedViewport, WorldViewport};

// Design tokens (docs/06-interface-gpui.md, section 6.5).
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

/// Log a one-line performance summary to stderr every N rendered frames.
const LOG_EVERY_FRAMES: u64 = 90;

actions!(vitagene, [TogglePlay, FitView, ClearSelection]);

/// Values copied out of shared state for one UI frame.
struct Hud {
    tick: u64,
    alpha: f32,
    zoom: f32,
    center: Vec2,
    view_w: f32,
    view_h: f32,
    visible: usize,
    total_cells: usize,
    near: usize,
    mid: usize,
    far: usize,
    hover: Option<u64>,
    selected: Option<SelectedInfo>,
}

struct SelectedInfo {
    id: u64,
    kind: u16,
    palette: u8,
    energy: f32,
    world_x: f32,
    world_y: f32,
    radius_world: f32,
    screen_radius: Option<f32>,
    glow: Option<f32>,
    tier: Option<LodTier>,
    visible: bool,
    bonds: u32,
}

#[derive(Clone, Copy)]
struct DragState {
    last: Vec2,
    total_moved: f32,
    panning: bool,
}

#[derive(Default)]
struct PerfStats {
    frame_ema_ms: f32,
    fps: f32,
    /// Viewport prepaint + paint CPU time from the last painted frame.
    viewport_cpu_ms: f32,
    /// Demo snapshot generation time EMA.
    demo_update_ms: f32,
    /// `[build, grid, bonds, cells]` diagnostics from the last painted frame.
    breakdown_ms: [f32; 4],
    /// Total rendered animation frames.
    frames: u64,
}

struct VitageneDesktop {
    world_name: SharedString,
    seed: u64,
    focus_handle: gpui::FocusHandle,
    demo: DemoWorld,
    density_preset: usize,
    playing: bool,
    shared: Rc<RefCell<SharedViewport>>,
    atlas_image: Arc<Image>,
    drag: Option<DragState>,
    last_frame_time: Option<Instant>,
    frame_scheduled: bool,
    stats: PerfStats,
}

impl VitageneDesktop {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let atlas_spec = GlowAtlasSpec::default();
        let atlas_png = glow_atlas_png(&atlas_spec, &GLOW_PALETTE);
        let atlas_image = Arc::new(Image::from_bytes(ImageFormat::Png, atlas_png));

        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        Self {
            world_name: "WORLD_001".into(),
            seed: 42,
            focus_handle,
            demo: DemoWorld::new(DENSITY_PRESETS[0]),
            density_preset: 0,
            playing: true,
            shared: Rc::new(RefCell::new(SharedViewport::new())),
            atlas_image,
            drag: None,
            last_frame_time: None,
            frame_scheduled: false,
            stats: PerfStats::default(),
        }
    }

    // ----------------------------------------------------------------------
    // State helpers
    // ----------------------------------------------------------------------

    fn hud(&self) -> Hud {
        let shared = self.shared.borrow();
        let frame = shared.frame.as_deref();
        let (visible, near, mid, far) = frame
            .map(|f| {
                (
                    f.visible_cell_count(),
                    f.lod_counts.near,
                    f.lod_counts.mid,
                    f.lod_counts.far,
                )
            })
            .unwrap_or((0, 0, 0, 0));
        let total_cells = frame
            .map(|f| f.total_cells)
            .unwrap_or_else(|| self.demo.cell_count());
        let selected = shared.selection.and_then(|id| {
            if let Some(cell) = frame.and_then(|f| f.cell(id)) {
                let meta = self.demo.cell_meta(id);
                Some(SelectedInfo {
                    id,
                    kind: cell.kind,
                    palette: cell.palette,
                    energy: cell.energy,
                    world_x: cell.world_x,
                    world_y: cell.world_y,
                    radius_world: meta.map(|m| m.radius_world).unwrap_or(0.0),
                    screen_radius: Some(cell.screen_radius),
                    glow: Some(cell.glow),
                    tier: Some(cell.tier),
                    visible: true,
                    bonds: meta.map(|m| m.bond_count).unwrap_or(0),
                })
            } else {
                self.demo.cell_state(id).map(|state| SelectedInfo {
                    id,
                    kind: state.kind,
                    palette: (state.kind % u16::from(PALETTE_SLOTS)) as u8,
                    energy: state.energy,
                    world_x: state.world_x,
                    world_y: state.world_y,
                    radius_world: state.radius_world,
                    screen_radius: None,
                    glow: None,
                    tier: None,
                    visible: false,
                    bonds: state.bond_count,
                })
            }
        });
        Hud {
            tick: self.demo.step(),
            alpha: self.demo.alpha(),
            zoom: shared.camera.zoom(),
            center: shared.camera.center(),
            view_w: shared.view_size.width,
            view_h: shared.view_size.height,
            visible,
            total_cells,
            near,
            mid,
            far,
            hover: shared.hover,
            selected,
        }
    }

    fn local_point(&self, position: Point<Pixels>) -> Option<Vec2> {
        self.shared.borrow().window_to_local(position)
    }

    fn toggle_play_inner(&mut self, cx: &mut Context<Self>) {
        self.playing = !self.playing;
        self.last_frame_time = None;
        cx.notify();
    }

    fn do_fit_view(&mut self) {
        let mut shared = self.shared.borrow_mut();
        shared.fit_world();
        shared.hover = None;
    }

    fn set_density(&mut self, preset: usize, cx: &mut Context<Self>) {
        if preset >= DENSITY_PRESETS.len() || self.density_preset == preset {
            return;
        }
        self.density_preset = preset;
        self.demo = DemoWorld::new(DENSITY_PRESETS[preset]);
        self.last_frame_time = None;
        self.drag = None;
        self.stats.frame_ema_ms = 0.0;
        self.stats.fps = 0.0;
        let mut shared = self.shared.borrow_mut();
        shared.selection = None;
        shared.hover = None;
        shared.frame = None;
        drop(shared);
        cx.notify();
    }

    fn toggle_play(&mut self, _: &TogglePlay, _window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_play_inner(cx);
    }

    fn fit_view(&mut self, _: &FitView, _window: &mut Window, cx: &mut Context<Self>) {
        self.do_fit_view();
        let mut shared = self.shared.borrow_mut();
        shared.hover = None;
        shared.camera_fitted = true;
        drop(shared);
        cx.notify();
    }

    fn clear_selection(
        &mut self,
        _: &ClearSelection,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut shared = self.shared.borrow_mut();
        if shared.selection.is_some() {
            shared.selection = None;
            shared.hover = None;
            drop(shared);
            cx.notify();
        }
    }

    // ----------------------------------------------------------------------
    // Animation loop + timing
    // ----------------------------------------------------------------------

    fn on_animation_frame(&mut self, cx: &mut Context<Self>) {
        if !self.playing {
            self.last_frame_time = None;
            return;
        }
        let now = Instant::now();
        let dt = match self.last_frame_time {
            Some(previous) => now.duration_since(previous).as_secs_f32(),
            None => 1.0 / 60.0,
        };
        self.last_frame_time = Some(now);

        let update_started = Instant::now();
        self.demo.advance(dt.clamp(0.0005, 0.1));
        let update_ms = update_started.elapsed().as_secs_f32() * 1000.0;

        let interval_ms = dt * 1000.0;
        if self.stats.frame_ema_ms <= 0.0 {
            self.stats.frame_ema_ms = interval_ms;
            self.stats.demo_update_ms = update_ms;
        } else {
            self.stats.frame_ema_ms += (interval_ms - self.stats.frame_ema_ms) * 0.08;
            self.stats.demo_update_ms += (update_ms - self.stats.demo_update_ms) * 0.08;
        }
        self.stats.fps = if self.stats.frame_ema_ms > 0.0 {
            1000.0 / self.stats.frame_ema_ms
        } else {
            0.0
        };
        let shared_snapshot = self.shared.borrow();
        self.stats.viewport_cpu_ms = shared_snapshot.last_cpu_ms;
        self.stats.breakdown_ms = shared_snapshot.last_breakdown_ms;
        drop(shared_snapshot);
        self.stats.frames += 1;

        if self.stats.frames.is_multiple_of(LOG_EVERY_FRAMES) {
            let shared = self.shared.borrow();
            let (visible, near, mid, far, bonds, alpha) = shared
                .frame
                .as_ref()
                .map(|f| {
                    (
                        f.visible_cell_count(),
                        f.lod_counts.near,
                        f.lod_counts.mid,
                        f.lod_counts.far,
                        f.bonds.len(),
                        f.alpha,
                    )
                })
                .unwrap_or((0, 0, 0, 0, 0, 0.0));
            let zoom = shared.camera.zoom();
            drop(shared);
            let [build_ms, grid_ms, bonds_ms, cells_ms] = self.stats.breakdown_ms;
            eprintln!(
                "[vitagene-desktop] synthetic-demo cells={} visible={} lod_near/mid/far={}/{}/{} bonds={} alpha={:.2} zoom={:.2} fps={:.1} frame_ms={:.2} viewport_cpu_ms={:.2} [build={:.2} grid={:.2} bonds={:.2} cells={:.2}] demo_update_ms={:.2}",
                self.demo.cell_count(),
                visible,
                near,
                mid,
                far,
                bonds,
                alpha,
                zoom,
                self.stats.fps,
                self.stats.frame_ema_ms,
                self.stats.viewport_cpu_ms,
                build_ms,
                grid_ms,
                bonds_ms,
                cells_ms,
                self.stats.demo_update_ms,
            );
        }
        cx.notify();
    }

    // ----------------------------------------------------------------------
    // Viewport input handlers (local coordinates, screen-space picking)
    // ----------------------------------------------------------------------

    fn on_viewport_mouse_down(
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
            panning: false,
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

        if event.pressed_button == Some(MouseButton::Left) {
            let Some(drag) = self.drag.as_mut() else {
                return;
            };
            let dx = local.x - drag.last.x;
            let dy = local.y - drag.last.y;
            drag.last = local;
            drag.total_moved += (dx * dx + dy * dy).sqrt();
            if drag.panning || drag.total_moved > 3.0 {
                drag.panning = true;
                let mut shared = self.shared.borrow_mut();
                shared.camera.pan_by_screen_delta(dx, dy);
                shared.camera_fitted = true;
                drop(shared);
                cx.notify();
            }
            return;
        }

        // Not dragging: track hover via CPU picking over the last ViewFrame.
        self.drag = None;
        let hit = {
            let shared = self.shared.borrow();
            if !shared.local_in_bounds(local) {
                None
            } else {
                shared
                    .frame
                    .as_ref()
                    .and_then(|frame| frame.pick(local))
                    .map(|pick| pick.cell_id)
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

    fn on_viewport_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let drag = self.drag.take();
        let was_panning = drag.map(|drag| drag.panning).unwrap_or(false);
        let Some(local) = self.local_point(event.position) else {
            return;
        };
        if was_panning {
            return;
        }
        let shared = self.shared.borrow();
        if !shared.local_in_bounds(local) {
            return;
        }
        let hit = shared
            .frame
            .as_ref()
            .and_then(|frame| frame.pick(local))
            .map(|pick| pick.cell_id);
        drop(shared);
        let mut shared = self.shared.borrow_mut();
        shared.selection = hit;
        shared.hover = hit;
        drop(shared);
        cx.notify();
    }

    fn on_viewport_mouse_up_out(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        self.drag = None;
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

    fn metric_row(label: &'static str, value: impl Into<SharedString>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .justify_between()
            .py_2()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(div().text_sm().text_color(rgb(MUTED)).child(label))
            .child(div().text_sm().text_color(rgb(TEXT)).child(value.into()))
    }

    fn energy_row(energy: f32) -> impl IntoElement {
        let energy = energy.clamp(0.0, 1.0);
        let pct = (energy * 100.0).round() as u32;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .py_2()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_sm().text_color(rgb(MUTED)).child("Energy"))
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(TEXT))
                            .child(format!("{energy:.2} · {pct}%")),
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
                            .w(relative(energy.max(0.02)))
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

    // ----------------------------------------------------------------------
    // Layout sections
    // ----------------------------------------------------------------------

    fn top_bar(&self, tick: Tick, playing: bool) -> impl IntoElement {
        let state_label = if playing {
            "RUNNING · SYNTHETIC DEMO"
        } else {
            "PAUSED · SYNTHETIC DEMO"
        };
        let state_color = if playing { CYAN } else { AMBER };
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
                        "{} · SEED {} · TICK {}",
                        self.world_name, self.seed, tick.0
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
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .border_1()
                            .border_color(rgb(LINE))
                            .bg(rgb(0x0A131D))
                            .child(div().size(px(6.0)).rounded_full().bg(rgb(state_color)))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(state_color))
                                    .child(state_label),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .border_1()
                            .border_color(rgb(0x4A3A1A))
                            .bg(rgb(0x1A1408))
                            .child(div().size(px(6.0)).rounded_full().bg(rgb(AMBER)))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(AMBER))
                                    .child("SIM CORE OFFLINE"),
                            ),
                    )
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
            self.demo.prev_snapshot(),
            self.demo.cur_snapshot(),
            self.demo.alpha(),
            Arc::clone(&self.atlas_image),
            LodConfig::default(),
        )
        .size_full();
        let cell_count = fmt_count(self.demo.cell_count());
        let visible = fmt_count(hud.visible);
        let near = fmt_count(hud.near);
        let mid = fmt_count(hud.mid);
        let far = fmt_count(hud.far);

        let top_left = Self::overlay_chip()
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
                    .child("WORLD VIEWPORT · SYNTHETIC DEMO"),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(AMBER))
                    .child("SIM CORE NOT CONNECTED YET"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(format!(
                        "{cell_count} drifting cells · deterministic sine drift · 30 Hz snapshots + interpolation"
                    )),
            );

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
            .max_w(px(740.0))
            .line_height(px(16.0))
            .text_xs()
            .text_color(rgb(MUTED))
            .child(
                "ЛКМ перетаскивание — панорама · колесо — зум к курсору · клик — выбор клетки · Space — пауза · F — вписать мир",
            );

        let (hover_text, hover_border) = match hud.hover {
            Some(id) => (
                format!("HOVER · CELL #{id:04} · CLICK TO SELECT"),
                rgb(CYAN),
            ),
            None => ("PICKING READY · CPU INDEX".to_string(), rgb(LINE)),
        };
        let bottom_right = Self::overlay_chip()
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

        div()
            .id("world-viewport")
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .overflow_hidden()
            .bg(rgb(VIEWPORT_BG))
            .cursor(CursorStyle::Crosshair)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_viewport_mouse_down))
            .on_mouse_move(cx.listener(Self::on_viewport_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_viewport_mouse_up))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(Self::on_viewport_mouse_up_out),
            )
            .on_scroll(cx.listener(Self::on_viewport_scroll))
            .on_pinch(cx.listener(Self::on_viewport_pinch))
            .child(element)
            .child(top_left)
            .child(top_right)
            .child(bottom_left)
            .child(bottom_right)
    }

    fn timeline(&self, hud: &Hud, cx: &mut Context<Self>) -> impl IntoElement {
        let bars: Vec<f32> = self.demo.history().iter().copied().collect();
        let bar_count = bars.len();
        let mut chart = div()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .items_end()
            .gap(px(2.0));
        for (index, sample) in bars.iter().enumerate() {
            let height = 6.0 + (sample.clamp(0.0, 100.0) / 100.0) * 74.0;
            let color = if index + 1 == bar_count {
                rgb(CYAN)
            } else if index % 2 == 0 {
                rgb(0x15495C)
            } else {
                rgb(0x113645)
            };
            chart = chart.child(div().flex_1().h(px(height)).bg(color));
        }

        let play_label = if self.playing {
            "PAUSE · SPACE"
        } else {
            "PLAY · SPACE"
        };
        let state_text = if self.playing { "RUNNING" } else { "PAUSED" };

        div()
            .h(px(148.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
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
                                    .child("POPULATION HISTORY · SYNTHETIC DEMO TELEMETRY"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(AMBER))
                                    .child("NO SIM TELEMETRY"),
                            )
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                "TICK {} · α {:.2} · 30 Hz SNAPSHOTS · {state_text}",
                                hud.tick, hud.alpha
                            ))),
                    )
                    .child(
                        Self::pill_button(
                            "play-toggle",
                            play_label,
                            self.playing,
                            if self.playing { CYAN } else { AMBER },
                            cx,
                            |this, _window, cx| this.toggle_play_inner(cx),
                        )
                        .child(
                            div().size(px(6.0)).rounded_full().bg(rgb(if self.playing {
                                CYAN
                            } else {
                                AMBER
                            })),
                        ),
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

    fn inspector_selected(&self, info: &SelectedInfo, cx: &mut Context<Self>) -> Div {
        let kind = DEMO_KINDS[info.kind as usize % DEMO_KINDS.len()];
        let palette_color =
            rgb(GLOW_PALETTE[info.palette as usize % GLOW_PALETTE.len()].to_rgb_hex());

        let mut metrics = div().flex().flex_col().flex_none();
        metrics = metrics.child(Self::energy_row(info.energy));
        let radius_text = match info.screen_radius {
            Some(px_radius) if info.visible => {
                format!("{:.2} u · {:.1} px", info.radius_world, px_radius)
            }
            _ => format!("{:.2} u · off-screen", info.radius_world),
        };
        metrics = metrics.child(Self::metric_row("Radius", radius_text));
        metrics = metrics.child(Self::metric_row(
            "Position",
            format!("x {:+.1} · y {:+.1}", info.world_x, info.world_y),
        ));
        let lod_text = match (info.tier, info.glow) {
            (Some(tier), Some(glow)) => format!("{} · glow {:.2}", tier.label(), glow),
            _ => "CULLED · outside viewport".to_string(),
        };
        metrics = metrics.child(Self::metric_row("LOD", lod_text));
        metrics = metrics.child(Self::metric_row("Bonds", format!("{}", info.bonds)));
        metrics = metrics.child(Self::metric_row("World", "SYNTHETIC DEMO"));

        div()
            .flex()
            .flex_col()
            .gap_4()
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
                                    .child(format!("CELL #{:04}", info.id)),
                            ),
                    )
                    .child(div().text_xs().text_color(rgb(CYAN)).child(format!(
                        "{} · {} · kind {}",
                        kind.name, kind.role, info.kind
                    )))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("SYNTHETIC DEMO CELL · click empty space to deselect"),
                    ),
            )
            .child(metrics)
            .child(div().flex().items_center().gap_2().child(Self::pill_button(
                "clear-selection",
                "CLEAR SELECTION [ESC]",
                false,
                CYAN,
                cx,
                |this, _window, cx| {
                    this.shared.borrow_mut().selection = None;
                    this.shared.borrow_mut().hover = None;
                    cx.notify();
                },
            )))
    }

    fn inspector(&self, hud: &Hud, cx: &mut Context<Self>) -> impl IntoElement {
        let mut panel = div()
            .w(px(310.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap_4()
            .p_4()
            .overflow_hidden()
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(LINE));

        if let Some(info) = &hud.selected {
            panel = panel.child(self.inspector_selected(info, cx));
        } else {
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
                                .child("No selection"),
                        )
                        .child(div().text_xs().text_color(rgb(MUTED)).child(
                            "Кликните по клетке во вьюпорте — инспектор покажет её параметры.",
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(Self::metric_row("Energy", "—"))
                        .child(Self::metric_row("Radius", "—"))
                        .child(Self::metric_row("Position", "—"))
                        .child(Self::metric_row("LOD", "—")),
                );
        }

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
                        )),
                )
                .child(div().flex().items_center().gap_2().child(Self::pill_button(
                    "fit-view",
                    "FIT VIEW [F]",
                    false,
                    CYAN,
                    cx,
                    |this, _window, cx| {
                        this.do_fit_view();
                        cx.notify();
                    },
                ))),
        );

        panel = panel.child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_xs().text_color(rgb(CYAN)).child("SYNTHETIC DEMO DENSITY"))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(Self::pill_button(
                            "density-0",
                            DENSITY_LABELS[0],
                            self.density_preset == 0,
                            CYAN,
                            cx,
                            |this, _window, cx| this.set_density(0, cx),
                        ))
                        .child(Self::pill_button(
                            "density-1",
                            DENSITY_LABELS[1],
                            self.density_preset == 1,
                            CYAN,
                            cx,
                            |this, _window, cx| this.set_density(1, cx),
                        ))
                        .child(Self::pill_button(
                            "density-2",
                            DENSITY_LABELS[2],
                            self.density_preset == 2,
                            CYAN,
                            cx,
                            |this, _window, cx| this.set_density(2, cx),
                        ))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(format!("{} cells", fmt_count(self.demo.cell_count()))),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .line_height(px(16.0))
                        .text_color(rgb(MUTED))
                        .child("Демо-мир: детерминированный дрейф, 30 Hz снапшоты, интерполяция. Ядро симуляции не подключено."),
                ),
        );

        panel.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_xs().text_color(rgb(CYAN)).child("GENOME"))
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(TEXT))
                        .child("GeneVM not attached"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child("Редактор и отладчик генома появятся после этапа 02."),
                ),
        )
    }

    fn status_bar(&self, hud: &Hud, playing: bool) -> impl IntoElement {
        let state_word = if playing { "PLAYING" } else { "PAUSED" };
        let fps_text = if self.stats.fps > 0.0 {
            format!("{:.1} FPS", self.stats.fps)
        } else {
            "— FPS".to_string()
        };
        let interval_text = if self.stats.frame_ema_ms > 0.0 {
            format!("{:.1} ms interval", self.stats.frame_ema_ms)
        } else {
            "— ms interval".to_string()
        };
        let right_text = format!(
            "TICK {} · α {:.2} · CELLS {} · VISIBLE {} · BONDS {} · LOD N/M/F {}/{}/{} · {} · {} · VIEWPORT CPU {:.2} ms · {}",
            hud.tick,
            hud.alpha,
            fmt_count(hud.total_cells),
            fmt_count(hud.visible),
            fmt_count(self.demo.bond_count()),
            fmt_count(hud.near),
            fmt_count(hud.mid),
            fmt_count(hud.far),
            fps_text,
            interval_text,
            self.stats.viewport_cpu_ms,
            state_word,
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
                    .child(div().size(px(6.0)).rounded_full().bg(rgb(TEAL)))
                    .child(
                        div()
                            .text_color(rgb(AMBER))
                            .child("SYNTHETIC DEMO · SIM CORE NOT CONNECTED YET"),
                    ),
            )
            .child(div().truncate().child(right_text))
    }
}

impl Render for VitageneDesktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Schedule the next animation frame only while playing. When paused no
        // frame is requested, so the window only repaints on input events.
        if self.playing && !self.frame_scheduled {
            self.frame_scheduled = true;
            cx.on_next_frame(window, |this, _window, cx| {
                this.frame_scheduled = false;
                this.on_animation_frame(cx);
            });
        }

        let hud = self.hud();
        let tick = Tick(self.demo.step());

        div()
            .id("vitagene-root")
            .track_focus(&self.focus_handle)
            .key_context("VitageneLab")
            .on_action(cx.listener(Self::toggle_play))
            .on_action(cx.listener(Self::fit_view))
            .on_action(cx.listener(Self::clear_selection))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .child(self.top_bar(tick, self.playing))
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
            .child(self.status_bar(&hud, self.playing))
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

fn main() {
    application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx: &mut App| {
            // Global key bindings for the lab shell.
            cx.bind_keys([
                KeyBinding::new("space", TogglePlay, Some("VitageneLab")),
                KeyBinding::new("f", FitView, Some("VitageneLab")),
                KeyBinding::new("escape", ClearSelection, Some("VitageneLab")),
            ]);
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

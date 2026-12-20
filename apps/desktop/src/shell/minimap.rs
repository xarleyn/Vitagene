//! Viewport minimap / world overview (VIT-120).
//!
//! All aggregation is deterministic CPU work over the current committed
//! `SimFrameV1` snapshot: cells are binned into a fixed grid, the camera
//! rectangle is drawn in world space and clicks/drags recenter the camera with
//! a clamp to the world bounds. Nothing here talks to the simulation host,
//! mutates world state, consumes RNG or changes `state_hash`.

#[allow(unused_imports)]
use crate::*;

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId, PathBuilder,
    Pixels, Point, Rgba, Style, StyleRefinement, Styled, Window, fill, point, px, rgb, size,
};
use vitagene_protocol::sim::SimFrameV1;
use vitagene_protocol::snapshot_v2::WorldGeometryV2;
use vitagene_render::{Camera, Vec2, ViewSize, WorldRect, fixed_to_f32};

use crate::demo_world::WORLD_BOUNDS;
use crate::world_viewport::SharedViewport;

/// Fixed minimap density grid columns (deterministic across frames).
pub(crate) const MINIMAP_BINS_X: usize = 48;
/// Fixed minimap density grid rows (deterministic across frames).
pub(crate) const MINIMAP_BINS_Y: usize = 32;
/// Upper bound for the minimap width in logical pixels at 100% UI scale.
pub(crate) const MINIMAP_MAX_WIDTH_PX: f32 = 196.0;
/// Lower bound for the minimap width in normal (non-compact) layouts.
pub(crate) const MINIMAP_MIN_WIDTH_PX: f32 = 96.0;
/// Lower bound for the minimap width in compact/small-window layouts.
pub(crate) const MINIMAP_MIN_COMPACT_WIDTH_PX: f32 = 48.0;
/// Width/height threshold (scaled by UI scale) below which the minimap is
/// rendered in its compact form.
pub(crate) const MINIMAP_COMPACT_WIDTH_PX: f32 = 720.0;
/// Height threshold (scaled by UI scale) below which the minimap is compact.
pub(crate) const MINIMAP_COMPACT_HEIGHT_PX: f32 = 480.0;
/// Declared CPU budget for one minimap density refresh over a 10k-cell frame.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const MINIMAP_UPDATE_BUDGET_MS: f32 = 5.0;

/// Adaptive minimap geometry for one viewport/DPR/scale snapshot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MinimapLayout {
    pub width_px: f32,
    pub height_px: f32,
    pub physical_width_px: u32,
    pub physical_height_px: u32,
    pub compact: bool,
    /// `false` when reduced motion is requested; the minimap uses no animated
    /// camera tweening or pulsing in either case.
    pub animations_enabled: bool,
}

impl Default for MinimapLayout {
    fn default() -> Self {
        Self {
            width_px: 160.0,
            height_px: 100.0,
            physical_width_px: 160,
            physical_height_px: 100,
            compact: false,
            animations_enabled: true,
        }
    }
}

/// Computes the minimap size for the current viewport, UI scale and DPR.
/// Sizes are snapped to whole physical device pixels so the overview stays
/// crisp on HiDPI displays and still fits small windows.
pub(crate) fn minimap_layout(
    viewport_width: f32,
    viewport_height: f32,
    ui_scale: f32,
    dpr: f32,
    reduced_motion: bool,
    world: WorldRect,
) -> MinimapLayout {
    let viewport_width = if viewport_width.is_finite() && viewport_width > 0.0 {
        viewport_width
    } else {
        1280.0
    };
    let viewport_height = if viewport_height.is_finite() && viewport_height > 0.0 {
        viewport_height
    } else {
        800.0
    };
    let ui_scale = if ui_scale.is_finite() {
        ui_scale.clamp(0.75, 2.0)
    } else {
        1.0
    };
    let dpr = if dpr.is_finite() {
        dpr.clamp(1.0, 4.0)
    } else {
        1.0
    };
    let world = if world.is_valid() && world.width() > 0.0 && world.height() > 0.0 {
        world
    } else {
        WORLD_BOUNDS
    };
    let aspect = (world.height() / world.width()).clamp(0.4, 1.2);
    let compact = viewport_width < MINIMAP_COMPACT_WIDTH_PX * ui_scale
        || viewport_height < MINIMAP_COMPACT_HEIGHT_PX * ui_scale;

    let preferred = (viewport_width * 0.17).clamp(
        MINIMAP_MIN_WIDTH_PX * ui_scale,
        MINIMAP_MAX_WIDTH_PX * ui_scale,
    );
    let mut width_px = if compact {
        preferred
            .min(112.0 * ui_scale)
            .max(MINIMAP_MIN_COMPACT_WIDTH_PX * ui_scale)
    } else {
        preferred
    };
    let max_width = (viewport_width * 0.34).max(24.0);
    width_px = width_px.min(max_width);
    let min_width = (MINIMAP_MIN_COMPACT_WIDTH_PX * ui_scale)
        .min(max_width)
        .max(1.0);
    width_px = width_px.max(min_width);
    let mut height_px = width_px * aspect;
    let max_height = (viewport_height * 0.34).max(24.0);
    if height_px > max_height {
        let scale = max_height / height_px;
        width_px = (width_px * scale).max(1.0);
        height_px = max_height;
    }
    // Snap to the physical device pixel grid.
    let physical_width = (width_px * dpr).round().max(1.0);
    let physical_height = (height_px * dpr).round().max(1.0);
    MinimapLayout {
        width_px: physical_width / dpr,
        height_px: physical_height / dpr,
        physical_width_px: physical_width as u32,
        physical_height_px: physical_height as u32,
        compact,
        animations_enabled: !reduced_motion,
    }
}

/// The physical world is stable across births, migration and extinction.
/// Synthetic sources with no geometry keep their snapshot-based fallback.
pub(crate) fn physical_world_bounds(grid: &WorldGeometryV2) -> Option<WorldRect> {
    let extent = |cells: u32| {
        let raw = i64::from(cells) * i64::from(grid.cell_size_raw);
        i32::try_from(raw).ok().filter(|v| *v > 0).map(fixed_to_f32)
    };
    Some(WorldRect::new(
        0.0,
        0.0,
        extent(grid.width_cells)?,
        extent(grid.height_cells)?,
    ))
}

/// Deterministic binned cell-presence grid over the world bounds.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MinimapDensity {
    pub bounds: WorldRect,
    pub bins_x: usize,
    pub bins_y: usize,
    /// Row-major (`y * bins_x + x`) cell counts; row 0 is the top (max y).
    pub counts: Vec<u32>,
    pub total_cells: u32,
    pub max_bin: u32,
}

impl MinimapDensity {
    pub(crate) fn empty(bounds: WorldRect) -> Self {
        let bounds = if bounds.is_valid() {
            bounds
        } else {
            WORLD_BOUNDS
        };
        Self {
            bounds,
            bins_x: MINIMAP_BINS_X,
            bins_y: MINIMAP_BINS_Y,
            counts: vec![0; MINIMAP_BINS_X * MINIMAP_BINS_Y],
            total_cells: 0,
            max_bin: 0,
        }
    }

    /// Aggregates the committed frame cells into fixed world bins.
    pub(crate) fn from_frame(frame: &SimFrameV1, bounds: WorldRect) -> Self {
        let points = frame
            .cells
            .iter()
            .map(|cell| Vec2::new(fixed_to_f32(cell.x_q16_16), fixed_to_f32(cell.y_q16_16)));
        Self::from_points(bounds, points)
    }

    pub(crate) fn from_points(bounds: WorldRect, points: impl IntoIterator<Item = Vec2>) -> Self {
        let bounds = if bounds.is_valid() && bounds.width() > 0.0 && bounds.height() > 0.0 {
            bounds
        } else {
            WORLD_BOUNDS
        };
        let mut density = Self::empty(bounds);
        let width = bounds.width();
        let height = bounds.height();
        for point in points {
            if !point.is_finite() {
                continue;
            }
            let nx = ((point.x - bounds.min_x) / width).clamp(0.0, 1.0);
            let ny = ((bounds.max_y - point.y) / height).clamp(0.0, 1.0);
            let ix = ((nx * density.bins_x as f32).floor() as usize).min(density.bins_x - 1);
            let iy = ((ny * density.bins_y as f32).floor() as usize).min(density.bins_y - 1);
            let index = iy * density.bins_x + ix;
            density.counts[index] = density.counts[index].saturating_add(1);
            density.total_cells = density.total_cells.saturating_add(1);
            density.max_bin = density.max_bin.max(density.counts[index]);
        }
        density
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn at(&self, ix: usize, iy: usize) -> u32 {
        if ix >= self.bins_x || iy >= self.bins_y {
            return 0;
        }
        self.counts[iy * self.bins_x + ix]
    }

    pub(crate) fn non_empty_bins(&self) -> impl Iterator<Item = (usize, usize, u32)> + '_ {
        self.counts
            .iter()
            .enumerate()
            .filter(|(_, count)| **count > 0)
            .map(|(index, count)| (index % self.bins_x, index / self.bins_x, *count))
    }
}

/// World point -> minimap-local logical pixels (y down); clamped to the map.
pub(crate) fn minimap_world_to_map(
    bounds: WorldRect,
    width_px: f32,
    height_px: f32,
    world: Vec2,
) -> (f32, f32) {
    let bounds = if bounds.is_valid() && bounds.width() > 0.0 && bounds.height() > 0.0 {
        bounds
    } else {
        WORLD_BOUNDS
    };
    let width_px = if width_px.is_finite() && width_px > 0.0 {
        width_px
    } else {
        1.0
    };
    let height_px = if height_px.is_finite() && height_px > 0.0 {
        height_px
    } else {
        1.0
    };
    let nx = ((world.x - bounds.min_x) / bounds.width()).clamp(0.0, 1.0);
    let ny = ((bounds.max_y - world.y) / bounds.height()).clamp(0.0, 1.0);
    (nx * width_px, ny * height_px)
}

/// Minimap-local logical pixels -> world point, clamped to the world bounds.
pub(crate) fn minimap_map_to_world(
    bounds: WorldRect,
    width_px: f32,
    height_px: f32,
    local: Vec2,
) -> Vec2 {
    let bounds = if bounds.is_valid() && bounds.width() > 0.0 && bounds.height() > 0.0 {
        bounds
    } else {
        WORLD_BOUNDS
    };
    let width_px = if width_px.is_finite() && width_px > 0.0 {
        width_px
    } else {
        1.0
    };
    let height_px = if height_px.is_finite() && height_px > 0.0 {
        height_px
    } else {
        1.0
    };
    let lx = if local.x.is_finite() { local.x } else { 0.0 };
    let ly = if local.y.is_finite() { local.y } else { 0.0 };
    let nx = (lx / width_px).clamp(0.0, 1.0);
    let ny = (ly / height_px).clamp(0.0, 1.0);
    Vec2::new(
        (bounds.min_x + nx * bounds.width()).clamp(bounds.min_x, bounds.max_x),
        (bounds.max_y - ny * bounds.height()).clamp(bounds.min_y, bounds.max_y),
    )
}

/// Intersection of two valid world rectangles, if they overlap.
pub(crate) fn minimap_intersect_rects(a: WorldRect, b: WorldRect) -> Option<WorldRect> {
    if !a.is_valid() || !b.is_valid() {
        return None;
    }
    let min_x = a.min_x.max(b.min_x);
    let min_y = a.min_y.max(b.min_y);
    let max_x = a.max_x.min(b.max_x);
    let max_y = a.max_y.min(b.max_y);
    (max_x >= min_x && max_y >= min_y).then_some(WorldRect::new(min_x, min_y, max_x, max_y))
}

/// Recents the camera to the world point under a minimap-local click.
/// Returns `true` when the camera centre changed.
pub(crate) fn minimap_recenter_camera(
    camera: &mut Camera,
    bounds: WorldRect,
    width_px: f32,
    height_px: f32,
    local: Vec2,
) -> bool {
    let target = minimap_map_to_world(bounds, width_px, height_px, local);
    let changed = camera.center() != target;
    camera.set_center(target);
    changed
}

struct MinimapElement {
    shared: Rc<RefCell<SharedViewport>>,
    density: MinimapDensity,
    camera: Camera,
    view_size: ViewSize,
    layout: MinimapLayout,
    selection_world: Option<Vec2>,
    follow_active: bool,
    style: StyleRefinement,
}

impl MinimapElement {
    fn new(
        shared: Rc<RefCell<SharedViewport>>,
        density: MinimapDensity,
        camera: Camera,
        view_size: ViewSize,
        layout: MinimapLayout,
        selection_world: Option<Vec2>,
        follow_active: bool,
    ) -> Self {
        Self {
            shared,
            density,
            camera,
            view_size,
            layout,
            selection_world,
            follow_active,
            style: StyleRefinement::default(),
        }
    }
}

impl Styled for MinimapElement {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl Element for MinimapElement {
    type RequestLayoutState = Style;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.refine(&self.style);
        let layout_id = window.request_layout(style.clone(), [], cx);
        (layout_id, style)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        let mut shared = self.shared.borrow_mut();
        if !shared.has_minimap_bounds || shared.minimap_bounds != bounds {
            window.request_animation_frame();
        }
        shared.minimap_bounds = bounds;
        shared.has_minimap_bounds = true;
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        _cx: &mut App,
    ) {
        let origin_x = bounds.origin.x.as_f32();
        let origin_y = bounds.origin.y.as_f32();
        let width = bounds.size.width.as_f32();
        let height = bounds.size.height.as_f32();
        window.paint_quad(fill(bounds, rgb(0x03070D)));
        if width <= 0.0 || height <= 0.0 || !self.density.bounds.is_valid() {
            return;
        }

        let max_bin = self.density.max_bin.max(1) as f32;
        let bin_w = width / self.density.bins_x as f32;
        let bin_h = height / self.density.bins_y as f32;
        for (ix, iy, count) in self.density.non_empty_bins() {
            if ix >= MINIMAP_BINS_X || iy >= MINIMAP_BINS_Y {
                continue;
            }
            let ratio = (count as f32 / max_bin).clamp(0.0, 1.0);
            let alpha = 0.20 + 0.72 * ratio;
            let x = origin_x + ix as f32 * bin_w;
            let y = origin_y + iy as f32 * bin_h;
            let rect = Bounds {
                origin: point(px(x), px(y)),
                size: size(px(bin_w.max(0.5)), px(bin_h.max(0.5))),
            };
            window.paint_quad(fill(rect, rgb(CYAN).alpha(alpha)));
        }

        // World bounds border (solid, non-color glyph + label live in the DOM).
        paint_rect_outline(
            window,
            origin_x,
            origin_y,
            width,
            height,
            1.0,
            rgb(LINE).alpha(0.95),
        );

        // Camera viewport rectangle in world space, clipped to world bounds.
        if let Some(view_rect) = minimap_intersect_rects(
            self.camera.visible_world_rect(self.view_size),
            self.density.bounds,
        ) {
            let (x0, y0) = minimap_world_to_map(
                self.density.bounds,
                width,
                height,
                Vec2::new(view_rect.min_x, view_rect.max_y),
            );
            let (x1, y1) = minimap_world_to_map(
                self.density.bounds,
                width,
                height,
                Vec2::new(view_rect.max_x, view_rect.min_y),
            );
            let left = x0.min(x1);
            let top = y0.min(y1);
            let right = x0.max(x1);
            let bottom = y0.max(y1);
            let camera_rect = Bounds {
                origin: point(px(origin_x + left), px(origin_y + top)),
                size: size(px((right - left).max(1.0)), px((bottom - top).max(1.0))),
            };
            window.paint_quad(fill(camera_rect, rgb(AMBER).alpha(0.10)));
            paint_rect_outline(
                window,
                origin_x + left,
                origin_y + top,
                (right - left).max(1.0),
                (bottom - top).max(1.0),
                if self.follow_active { 2.0 } else { 1.25 },
                rgb(AMBER).alpha(0.95),
            );
        }

        // Selection marker: a non-color cross unless reduced motion asks for
        // the simplest static marker (no extra halo, never animated).
        if let Some(selection) = self.selection_world {
            let (sx, sy) = minimap_world_to_map(self.density.bounds, width, height, selection);
            let marker = Bounds {
                origin: point(px(origin_x + sx - 2.0), px(origin_y + sy - 2.0)),
                size: size(px(4.0), px(4.0)),
            };
            window.paint_quad(fill(marker, rgb(TEAL)));
            let mut builder = PathBuilder::stroke(px(1.5));
            builder.move_to(point(px(origin_x + sx - 4.0), px(origin_y + sy)));
            builder.line_to(point(px(origin_x + sx + 4.0), px(origin_y + sy)));
            builder.move_to(point(px(origin_x + sx), px(origin_y + sy - 4.0)));
            builder.line_to(point(px(origin_x + sx), px(origin_y + sy + 4.0)));
            if self.layout.animations_enabled {
                builder.move_to(point(px(origin_x + sx + 4.0), px(origin_y + sy + 4.0)));
                builder.line_to(point(px(origin_x + sx + 6.0), px(origin_y + sy + 6.0)));
            }
            if let Ok(path) = builder.build() {
                window.paint_path(path, rgb(TEAL).alpha(0.95));
            }
        }
    }
}

/// Paints a stroked rectangle outline for the minimap overlay.
#[allow(clippy::too_many_arguments)]
fn paint_rect_outline(
    window: &mut Window,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    stroke: f32,
    color: Rgba,
) {
    let mut builder = PathBuilder::stroke(px(stroke));
    builder.move_to(point(px(x), px(y)));
    builder.line_to(point(px(x + width), px(y)));
    builder.line_to(point(px(x + width), px(y + height)));
    builder.line_to(point(px(x), px(y + height)));
    builder.line_to(point(px(x), px(y)));
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

impl DesktopRuntime {
    /// Minimap panel overlay shown in the viewport corner when enabled.
    pub(crate) fn minimap_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let layout = self.navigation.minimap_layout;
        let density = self.current_minimap_density();
        let (camera, view_size) = {
            let shared = self.shared.borrow();
            (shared.camera, shared.view_size)
        };
        let selected_id = self
            .shared
            .borrow()
            .selection
            .as_ref()
            .map(SelectionState::cell_id);
        let selection_world = self.frames.current_frame.as_ref().and_then(|frame| {
            selected_id.and_then(|id| {
                find_cell(frame, id)
                    .map(|cell| Vec2::new(fixed_to_f32(cell.x_q16_16), fixed_to_f32(cell.y_q16_16)))
            })
        });
        let follow_active = self.ui.follow_selection && self.navigation.follow_target.is_some();
        let aria = format!(
            "{} · {} {} · {} {:.0}×{:.0} px",
            tr(lang, "minimap.aria_label"),
            density.total_cells,
            tr(lang, "unit.cells"),
            tr(lang, "minimap.legend_view"),
            layout.width_px,
            layout.height_px
        );
        let element = MinimapElement::new(
            Rc::clone(&self.shared),
            density.clone(),
            camera,
            view_size,
            layout,
            selection_world,
            follow_active,
        )
        .w(px(layout.width_px))
        .h(px(layout.height_px));

        let minimap_handle =
            a11y_ui::a11y_focus_handle(cx, "minimap-map", a11y_ui::ControlKind::Viewport);
        let map = div()
            .id("minimap-map")
            .debug_selector(|| "minimap-map".into())
            .relative()
            .w(px(layout.width_px))
            .h(px(layout.height_px))
            .cursor(CursorStyle::PointingHand)
            .aria_label(aria.clone())
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_minimap_mouse_down))
            .on_mouse_move(cx.listener(Self::on_minimap_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_minimap_mouse_up))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(Self::on_minimap_mouse_up_out),
            )
            .on_scroll(cx.listener(|_, _: &ScrollEvent, _window, cx| {
                cx.stop_propagation();
            }))
            .on_pinch(cx.listener(|_, _: &PinchEvent, _window, cx| {
                cx.stop_propagation();
            }))
            .child(element);
        let map = a11y_ui::a11y_style_control(
            map,
            &minimap_handle,
            "minimap-map",
            gpui::Role::Canvas,
            aria,
        );

        let legend = format!(
            "■ {} · ▭ {} · ◆ {}{}",
            tr(lang, "minimap.legend_density"),
            tr(lang, "minimap.legend_view"),
            tr(lang, "minimap.legend_selection"),
            if self.ui.visual.reduced_motion {
                format!(" · {}", tr(lang, "minimap.static_reduced_motion"))
            } else {
                String::new()
            }
        );
        let title = format!(
            "▦ {} · {} {}",
            tr(lang, "minimap.title"),
            density.total_cells,
            tr(lang, "unit.cells")
        );
        if layout.compact {
            let description = format!("{title} · {legend}");
            return attach_tooltip(map.aria_description(description.clone()), description)
                .into_any_element();
        }
        let panel = Self::overlay_chip()
            .flex()
            .flex_col()
            .gap_1()
            .border_color(rgb(if follow_active { AMBER } else { LINE }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child(title),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(if follow_active { AMBER } else { MUTED }))
                            .child(if follow_active {
                                tr(lang, "minimap.follow")
                            } else {
                                String::new()
                            }),
                    ),
            )
            .child(map)
            .child(div().text_xs().text_color(rgb(MUTED)).child(legend));
        panel.into_any_element()
    }

    fn minimap_local_point(&self, position: Point<Pixels>) -> Option<(Vec2, f32, f32)> {
        let shared = self.shared.borrow();
        if !shared.has_minimap_bounds {
            return None;
        }
        let bounds = shared.minimap_bounds;
        let width = bounds.size.width.as_f32();
        let height = bounds.size.height.as_f32();
        if width <= 0.0 || height <= 0.0 {
            return None;
        }
        let lx = position.x.as_f32() - bounds.origin.x.as_f32();
        let ly = position.y.as_f32() - bounds.origin.y.as_f32();
        Some((
            Vec2::new(lx.clamp(0.0, width), ly.clamp(0.0, height)),
            width,
            height,
        ))
    }

    fn recenter_camera_from_minimap_local(&mut self, local: Vec2, width: f32, height: f32) -> bool {
        let bounds = self.current_minimap_density().bounds;
        let mut shared = self.shared.borrow_mut();
        let changed = minimap_recenter_camera(&mut shared.camera, bounds, width, height, local);
        shared.mark_camera_manual();
        changed
    }

    pub(crate) fn on_minimap_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        self.navigation.minimap_dragging = true;
        if let Some((local, width, height)) = self.minimap_local_point(event.position) {
            self.recenter_camera_from_minimap_local(local, width, height);
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(crate) fn on_minimap_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.navigation.minimap_dragging {
            if event.pressed_button != Some(MouseButton::Left) {
                self.navigation.minimap_dragging = false;
            } else if let Some((local, width, height)) = self.minimap_local_point(event.position) {
                self.recenter_camera_from_minimap_local(local, width, height);
            }
            cx.notify();
        }
        cx.stop_propagation();
    }

    pub(crate) fn on_minimap_mouse_up(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.navigation.minimap_dragging {
            self.navigation.minimap_dragging = false;
            cx.notify();
        }
        cx.stop_propagation();
    }

    pub(crate) fn on_minimap_mouse_up_out(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.navigation.minimap_dragging {
            self.navigation.minimap_dragging = false;
            cx.notify();
        }
    }
}

//! World camera: pan, zoom, zoom-to-cursor and fit-to-bounds.
//!
//! Coordinate convention:
//! - world space is 2D with **y pointing up** (simulation convention);
//! - screen space is in logical pixels with **y pointing down**;
//! - `zoom` is measured in screen pixels per world unit.
//!
//! Screen transform:
//! ```text
//! sx = viewport.width  * 0.5 + (wx - camera.center_x) * zoom
//! sy = viewport.height * 0.5 - (wy - camera.center_y) * zoom
//! ```

use crate::math::{Vec2, ViewSize, WorldRect};

/// Smallest allowed zoom (pixels per world unit).
pub const MIN_ZOOM: f32 = 0.02;
/// Largest allowed zoom (pixels per world unit).
pub const MAX_ZOOM: f32 = 64.0;
/// Multiplicative zoom applied per wheel/zoom step.
pub const ZOOM_STEP_FACTOR: f32 = 1.2;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    center_x: f32,
    center_y: f32,
    zoom: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self::new(0.0, 0.0, 1.0)
    }
}

impl Camera {
    /// Creates a camera. Non-finite inputs fall back to the default camera;
    /// zoom is clamped to [`MIN_ZOOM`]..=[`MAX_ZOOM`].
    pub fn new(center_x: f32, center_y: f32, zoom: f32) -> Self {
        if !center_x.is_finite() || !center_y.is_finite() || !zoom.is_finite() || zoom <= 0.0 {
            return Self {
                center_x: 0.0,
                center_y: 0.0,
                zoom: 1.0,
            };
        }
        Self {
            center_x,
            center_y,
            zoom: zoom.clamp(MIN_ZOOM, MAX_ZOOM),
        }
    }

    #[inline]
    pub fn center(&self) -> Vec2 {
        Vec2::new(self.center_x, self.center_y)
    }

    #[inline]
    pub fn center_x(&self) -> f32 {
        self.center_x
    }

    #[inline]
    pub fn center_y(&self) -> f32 {
        self.center_y
    }

    /// Pixels per world unit.
    #[inline]
    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    /// Replaces the camera centre.
    pub fn set_center(&mut self, center: Vec2) {
        if center.is_finite() {
            self.center_x = center.x;
            self.center_y = center.y;
        }
    }

    /// Replaces the zoom while keeping the world point at the viewport centre fixed.
    /// Returns `true` when the stored zoom changed.
    pub fn set_zoom(&mut self, zoom: f32) -> bool {
        if !zoom.is_finite() || zoom <= 0.0 {
            return false;
        }
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        if zoom == self.zoom {
            return false;
        }
        self.zoom = zoom;
        true
    }

    /// Maps a world point (y up) to screen pixels (y down).
    #[inline]
    pub fn world_to_screen(&self, world: Vec2, viewport: ViewSize) -> Vec2 {
        Vec2::new(
            viewport.width * 0.5 + (world.x - self.center_x) * self.zoom,
            viewport.height * 0.5 - (world.y - self.center_y) * self.zoom,
        )
    }

    /// Maps screen pixels (y down) to a world point (y up).
    #[inline]
    pub fn screen_to_world(&self, screen: Vec2, viewport: ViewSize) -> Vec2 {
        Vec2::new(
            self.center_x + (screen.x - viewport.width * 0.5) / self.zoom,
            self.center_y - (screen.y - viewport.height * 0.5) / self.zoom,
        )
    }

    /// World-space rectangle currently visible through `viewport` (unclamped).
    pub fn visible_world_rect(&self, viewport: ViewSize) -> WorldRect {
        let top_left = self.screen_to_world(Vec2::new(0.0, 0.0), viewport);
        let bottom_right =
            self.screen_to_world(Vec2::new(viewport.width, viewport.height), viewport);
        WorldRect::new(
            top_left.x.min(bottom_right.x),
            bottom_right.y.min(top_left.y),
            top_left.x.max(bottom_right.x),
            top_left.y.max(bottom_right.y),
        )
    }

    /// Pans the camera so world content follows a screen-space drag delta.
    ///
    /// Dragging the mouse right by `dx` pixels shifts the content right by `dx`
    /// pixels, i.e. the camera centre moves left in world units. Dragging down
    /// (`dy > 0`, screen y down) moves the centre up in world y.
    pub fn pan_by_screen_delta(&mut self, dx: f32, dy: f32) {
        if !dx.is_finite() || !dy.is_finite() {
            return;
        }
        self.center_x -= dx / self.zoom;
        self.center_y += dy / self.zoom;
    }

    /// Zooms by `factor` around a screen-space anchor (typically the cursor).
    ///
    /// Invariant: the world point under `cursor` before the call maps back to
    /// `cursor` after the call, including when the zoom hits a clamp.
    /// Returns `true` when the zoom changed.
    pub fn zoom_at_screen(&mut self, cursor: Vec2, factor: f32, viewport: ViewSize) -> bool {
        if !viewport.is_valid() || !cursor.is_finite() || !factor.is_finite() || factor <= 0.0 {
            return false;
        }
        let new_zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        if new_zoom == self.zoom {
            return false;
        }
        let anchor = self.screen_to_world(cursor, viewport);
        self.zoom = new_zoom;
        self.center_x = anchor.x - (cursor.x - viewport.width * 0.5) / new_zoom;
        self.center_y = anchor.y + (cursor.y - viewport.height * 0.5) / new_zoom;
        true
    }

    /// Zooms by whole/fractional wheel steps around a screen-space anchor.
    /// Positive `steps` zoom in, negative steps zoom out.
    pub fn zoom_by_steps(&mut self, steps: f32, cursor: Vec2, viewport: ViewSize) -> bool {
        if !steps.is_finite() {
            return false;
        }
        self.zoom_at_screen(cursor, ZOOM_STEP_FACTOR.powf(steps), viewport)
    }

    /// Fits `bounds` (world units) into `viewport` with `padding_fraction` of the
    /// viewport kept free on each side (clamped to `0.0..=0.45`).
    /// Returns `false` for degenerate inputs without changing the camera.
    pub fn fit_bounds(
        &mut self,
        bounds: WorldRect,
        viewport: ViewSize,
        padding_fraction: f32,
    ) -> bool {
        if !bounds.is_valid()
            || !viewport.is_valid()
            || bounds.width() <= 0.0
            || bounds.height() <= 0.0
        {
            return false;
        }
        let padding = if padding_fraction.is_finite() {
            padding_fraction.clamp(0.0, 0.45)
        } else {
            0.0
        };
        let available_w = viewport.width * (1.0 - 2.0 * padding);
        let available_h = viewport.height * (1.0 - 2.0 * padding);
        if available_w <= 0.0 || available_h <= 0.0 {
            return false;
        }
        let zoom_w = available_w / bounds.width();
        let zoom_h = available_h / bounds.height();
        let zoom = zoom_w.min(zoom_h).clamp(MIN_ZOOM, MAX_ZOOM);
        let center = bounds.center();
        self.center_x = center.x;
        self.center_y = center.y;
        self.zoom = zoom;
        true
    }
}

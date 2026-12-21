//! Read-only chart projected from the published configuration and tick.
use super::*;
use vitagene_protocol::snapshot_v2::WorldConfigV2;
use vitagene_scheduler::{Ruleset, straits_current_at, straits_reef};

const MAX_SAMPLES: u32 = 192;
const ARROW_GAP: f32 = 62.0;
const Q: f32 = 65_536.0;

#[derive(Clone, Copy, Debug)]
pub(crate) struct StraitsOverlay {
    width: u32,
    height: u32,
    spacing: f32,
    seed: u64,
    tick: u64,
}

impl StraitsOverlay {
    pub(crate) fn from_config(cfg: &WorldConfigV2, tick: u64) -> Option<Self> {
        let geometry = cfg.geometry;
        (Ruleset::from_version(cfg.ruleset_version)?.uses_straits()
            && geometry.width_cells > 0
            && geometry.height_cells > 0
            && geometry.cell_size_raw > 0)
            .then_some(Self {
                width: geometry.width_cells,
                height: geometry.height_cells,
                spacing: geometry.cell_size_raw as f32 / Q,
                seed: cfg.seed,
                tick,
            })
    }

    fn rock(&self, x: u32, y: u32) -> bool {
        straits_reef(self.width, self.height, x, y)
    }

    /// Limit both dimensions when viewing a whole custom world. At normal
    /// scales every visible field cell matches the exact collision grid.
    fn region(&self, view: WorldRect) -> Option<(u32, u32, u32, u32, u32)> {
        let min_x = ((view.min_x / self.spacing).floor() as u32).min(self.width);
        let max_x = ((view.max_x / self.spacing).ceil() as u32).min(self.width);
        let min_y = ((view.min_y / self.spacing).floor() as u32).min(self.height);
        let max_y = ((view.max_y / self.spacing).ceil() as u32).min(self.height);
        if min_x >= max_x || min_y >= max_y {
            return None;
        }
        let stride = (max_x - min_x).max(max_y - min_y).div_ceil(MAX_SAMPLES);
        Some((
            min_x / stride * stride,
            min_y / stride * stride,
            max_x,
            max_y,
            stride,
        ))
    }

    fn arrow(&self, x: u32, y: u32) -> Option<(f32, f32)> {
        let v = straits_current_at(self.seed, self.tick, self.width, self.height, x, y);
        let (u, v) = (v.x.raw() as f32 / Q, -(v.y.raw() as f32 / Q));
        let speed = u.hypot(v);
        if speed < 0.25 {
            return None;
        }
        let scale = (6.0 + 2.6 * speed) / speed;
        Some((u * scale, v * scale))
    }

    pub(super) fn paint(self, window: &mut Window, bounds: Bounds<Pixels>, frame: &ViewFrame) {
        let Some((x0, y0, x1, y1, step)) = self.region(frame.view_rect) else {
            return;
        };
        let zoom = frame.camera.zoom();
        if !zoom.is_finite() || zoom <= 0.0 {
            return;
        }
        let (ox, oy) = (px_f32(bounds.origin.x), px_f32(bounds.origin.y));
        let project = |x: f32, y: f32| {
            let p = frame.camera.world_to_screen(
                Vec2::new(x * self.spacing, y * self.spacing),
                frame.viewport,
            );
            (ox + p.x, oy + p.y)
        };
        let mut shore = PathBuilder::stroke(px(1.2));
        let mut has_shore = false;
        for y in (y0..y1).step_by(step as usize) {
            let mut x = x0;
            while x < x1 {
                if !self.rock(x, y) {
                    x = x.saturating_add(step);
                    continue;
                }
                let start = x;
                while x < x1 && self.rock(x, y) {
                    let right = x.saturating_add(step).min(self.width);
                    let top = y.saturating_add(step).min(self.height);
                    let (l, b) = project(x as f32, y as f32);
                    let (r, t) = project(right as f32, top as f32);
                    for (water, ax, ay, bx, by) in [
                        (x < step || !self.rock(x - step, y), l, t, l, b),
                        (!self.rock(right, y), r, t, r, b),
                        (y < step || !self.rock(x, y - step), l, b, r, b),
                        (!self.rock(x, top), l, t, r, t),
                    ] {
                        if water {
                            shore.move_to(point(px(ax), px(ay)));
                            shore.line_to(point(px(bx), px(by)));
                            has_shore = true;
                        }
                    }
                    x = right;
                }
                let (l, b) = project(start as f32, y as f32);
                let (r, t) = project(x as f32, y.saturating_add(step).min(self.height) as f32);
                let slab = Bounds {
                    origin: point(px(l), px(t)),
                    size: size(px(r - l), px(b - t + 0.2)),
                };
                window.paint_quad(fill(slab, rgb(0x203849).alpha(0.94)));
            }
        }
        if has_shore && let Ok(path) = shore.build() {
            window.paint_path(path, rgb(0x88BCBD).alpha(0.78));
        }
        let gap = ((ARROW_GAP / (self.spacing * zoom)).ceil() as u32).max(step);
        let mut arrows = PathBuilder::stroke(px(1.35));
        let mut any = false;
        // Anchor samples to the world rather than the viewport to keep
        // arrows fixed in place when the camera pans.
        let first = |i: u32| (i / gap * gap).saturating_add(gap / 2);
        for y in (first(y0)..y1).step_by(gap as usize) {
            for x in (first(x0)..x1).step_by(gap as usize) {
                let Some((dx, dy)) = self.arrow(x, y) else {
                    continue;
                };
                let (cx, cy) = project(x as f32 + 0.5, y as f32 + 0.5);
                let (tx, ty) = (cx + dx * 0.5, cy + dy * 0.5);
                let tip = point(px(tx), px(ty));
                arrows.move_to(point(px(tx - dx), px(ty - dy)));
                arrows.line_to(tip);
                for side in [-0.27, 0.27] {
                    arrows.move_to(tip);
                    arrows.line_to(point(
                        px(tx - 0.36 * dx + side * dy),
                        px(ty - 0.36 * dy - side * dx),
                    ));
                }
                any = true;
            }
        }
        if any && let Ok(path) = arrows.build() {
            window.paint_path(path, rgb(0x4DCECB).alpha(0.52));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overview_samples_match_the_solver_and_stay_bounded() {
        let map = StraitsOverlay {
            width: 96,
            height: 96,
            spacing: 8.,
            seed: 43,
            tick: 360,
        };
        let all = WorldRect {
            min_x: 0.,
            min_y: 0.,
            max_x: 768.,
            max_y: 768.,
        };
        assert_eq!(map.region(all), Some((0, 0, 96, 96, 1)));
        assert!(map.rock(14, 19));
        assert!(map.arrow(14, 19).is_none());
        let v = straits_current_at(43, 360, 96, 96, 0, 0);
        let (x, y) = map.arrow(0, 0).unwrap();
        assert_eq!(x.signum(), (v.x.raw() as f32).signum());
        assert_eq!(y.signum(), (-(v.y.raw() as f32)).signum());
        let huge = StraitsOverlay {
            width: 6144,
            height: 6144,
            spacing: 0.125,
            ..map
        };
        assert_eq!(huge.region(all), Some((0, 0, 6144, 6144, 32)));
        assert!(
            map.region(WorldRect {
                min_x: 800.,
                max_x: 900.,
                ..all
            })
            .is_none()
        );
    }
}

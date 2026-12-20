//! Natural phenotype painter for the GPUI viewport.
//!
//! A circle is one rounded quad. More complex silhouettes reuse a BGRA
//! raster of the canonical PHN1 boundary at an appropriate device resolution.
//! Uncached, fading and extreme close-up cells can still use the vector path.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{Bounds, Corners, Pixels, RenderImage, Window, fill, point, px, rgb, size};
use tiny_skia::{FillRule, LineJoin, Paint, Path, PathBuilder, Pixmap, Stroke, Transform};
use vitagene_render::{
    CellInstance, CellPhenotypeInstance, CellWallShape, LodTier, PhenotypeShapeDetail, Vec2,
};

use crate::world_viewport::lighten_rgb8;

const NEUTRAL: u32 = 0x6C_8C_A3;
const MAX_ENTRIES: usize = 256;
const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_RASTERS_PER_FRAME: usize = 8;
const MAX_RADIUS: u16 = 64;
const MIN_RADIUS: u16 = 8;
// Rods are symmetric under half-turns. Rounding to the nearest degree
// moves the tip by at most 0.56 device pixels at the largest cached radius.
const ROD_STEPS: f32 = 180.0;
const WALL_STEPS: f32 = 1024.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct SpriteKey {
    color: u32,
    shape: CellWallShape,
    detail: PhenotypeShapeDetail,
    param: i32,
    waviness: i32,
    angle: u8,
    wall: u16,
    radius: u16,
}

impl SpriteKey {
    fn new(p: &CellPhenotypeInstance, radius: f32, scale: f32) -> Option<Self> {
        let physical = radius * scale;
        if !physical.is_finite() || physical <= 0.0 || physical > f32::from(MAX_RADIUS) {
            return None;
        }
        let angle = if p.shape == CellWallShape::Rod {
            let half_turns = p.orientation_rad / std::f32::consts::PI;
            ((half_turns.rem_euclid(1.0) * ROD_STEPS).round() % ROD_STEPS) as u8
        } else {
            0
        };
        Some(Self {
            color: p.color.to_rgb_hex(),
            shape: p.shape,
            detail: p.detail,
            param: p.shape_param_q16,
            waviness: p.wall_waviness_q16,
            angle,
            wall: ((p.screen_wall_px / radius).clamp(0.0, 1.0) * WALL_STEPS).round() as u16,
            radius: (physical.ceil() as u16).next_power_of_two().max(MIN_RADIUS),
        })
    }

    fn side(self) -> u32 {
        // A wavy outline reaches 1.18 R, a round join adds at most 0.11 R.
        // Leave a transparent rim for linear filtering in the sprite atlas.
        2 * ((f32::from(self.radius) * 1.30).ceil() as u32 + 2)
    }

    fn raster(self, mut p: CellPhenotypeInstance) -> Option<Arc<RenderImage>> {
        let side = self.side();
        let center = side as f32 * 0.5;
        let radius = f32::from(self.radius);
        p.screen_wall_px = radius * f32::from(self.wall) / WALL_STEPS;
        p.orientation_rad = f32::from(self.angle) * std::f32::consts::PI / ROD_STEPS;
        let outline = path(&p.boundary(radius), center)?;
        let mut pixmap = Pixmap::new(side, side)?;
        let mut paint = Paint::default();
        paint.set_color_rgba8(p.color.r, p.color.g, p.color.b, 235);
        pixmap.fill_path(
            &outline,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
        if let Some(width) = p.wall_stroke_px() {
            let wall = lighten_rgb8(p.color, 0.35);
            paint.set_color_rgba8((wall >> 16) as u8, (wall >> 8) as u8, wall as u8, 242);
            let inner = path(&p.inner_boundary(radius), center)?;
            let stroke = Stroke {
                width,
                line_join: LineJoin::Round,
                ..Default::default()
            };
            pixmap.stroke_path(&inner, &paint, &stroke, Transform::identity(), None);
        }
        // Tiny-skia outputs premultiplied RGBA. GPUI expects straight BGRA.
        let mut bytes = Vec::with_capacity(pixmap.data().len());
        for pixel in pixmap.pixels() {
            let color = pixel.demultiply();
            bytes.extend_from_slice(&[color.blue(), color.green(), color.red(), color.alpha()]);
        }
        let buffer = image::RgbaImage::from_raw(side, side, bytes)?;
        Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
    }
}

fn path(points: &[Vec2], center: f32) -> Option<Path> {
    let (first, rest) = points.split_first()?;
    let mut path = PathBuilder::new();
    path.move_to(center + first.x, center + first.y);
    for p in rest {
        path.line_to(center + p.x, center + p.y);
    }
    path.close();
    path.finish()
}

struct Entry {
    image: Arc<RenderImage>,
    used: u64,
}

#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct PaintStats {
    pub quads: usize,
    pub images: usize,
    pub rasters: usize,
    pub paths: usize,
}

#[derive(Default)]
pub(crate) struct PhenotypeSprites {
    entries: HashMap<SpriteKey, Entry>,
    bytes: usize,
    frame: u64,
    pub stats: PaintStats,
}

impl PhenotypeSprites {
    pub fn begin_frame(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        self.stats = PaintStats::default();
    }

    fn get(&mut self, key: SpriteKey, p: &CellPhenotypeInstance) -> Option<Arc<RenderImage>> {
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.used = self.frame;
            return Some(Arc::clone(&entry.image));
        }
        if self.stats.rasters == MAX_RASTERS_PER_FRAME {
            return None;
        }
        let bytes = (key.side() as usize).pow(2) * 4;
        while self.entries.len() >= MAX_ENTRIES || self.bytes + bytes > MAX_BYTES {
            // Keep all images used in this frame alive until GPUI has drawn them.
            let victim = self
                .entries
                .iter()
                .filter(|(_, entry)| entry.used != self.frame)
                .min_by_key(|(_, entry)| entry.used)
                .map(|(&key, _)| key)?;
            self.entries.remove(&victim);
            self.bytes -= (victim.side() as usize).pow(2) * 4;
        }
        self.stats.rasters += 1;
        let image = key.raster(*p)?;
        self.entries.insert(
            key,
            Entry {
                image: Arc::clone(&image),
                used: self.frame,
            },
        );
        self.bytes += bytes;
        Some(image)
    }

    /// Return false only when the caller should trace the original outline.
    pub fn paint(&mut self, window: &mut Window, x: f32, y: f32, cell: &CellInstance) -> bool {
        if !x.is_finite()
            || !y.is_finite()
            || !cell.screen_radius.is_finite()
            || cell.screen_radius <= 0.0
            || !cell.alpha.is_finite()
            || cell.alpha <= 0.0
        {
            return true;
        }
        let alpha = cell.alpha.min(1.0);
        let p = cell.phenotype.as_ref();
        let color = p.map_or(NEUTRAL, |p| p.color.to_rgb_hex());
        let Some(body) =
            p.filter(|p| cell.tier != LodTier::Far && p.detail != PhenotypeShapeDetail::Flat)
        else {
            let radius = cell.screen_radius.max(0.8);
            window.paint_quad(
                fill(square(x, y, radius), rgb(color).alpha(0.88 * alpha)).corner_radii(px(radius)),
            );
            self.stats.quads += 1;
            return true;
        };
        let radius = cell.screen_radius;
        if body.shape == CellWallShape::Round {
            let mut quad =
                fill(square(x, y, radius), rgb(color).alpha(0.92 * alpha)).corner_radii(px(radius));
            if let Some(width) = body.wall_stroke_px() {
                quad = quad
                    .border_widths(px(width))
                    .border_color(rgb(lighten_rgb8(body.color, 0.35)).alpha(0.95 * alpha));
            }
            window.paint_quad(quad);
            self.stats.quads += 1;
            return true;
        }
        // A transient fade must not generate a unique atlas tile per alpha.
        if alpha == 1.0
            && let Some(key) = SpriteKey::new(body, radius, window.scale_factor())
            && let Some(image) = self.get(key, body)
        {
            let half = radius * key.side() as f32 / (2.0 * f32::from(key.radius));
            let dest = square(x, y, half);
            if window
                .paint_image(dest, dest, Corners::default(), image, 0, false)
                .is_ok()
            {
                self.stats.images += 1;
                return true;
            }
        }
        self.stats.paths += 1;
        false
    }
}

fn square(x: f32, y: f32, half: f32) -> Bounds<Pixels> {
    Bounds {
        origin: point(px(x - half), px(y - half)),
        size: size(px(half * 2.0), px(half * 2.0)),
    }
}

#[cfg(test)]
#[path = "../tests/unit/phenotype_sprite_tests.rs"]
mod tests;

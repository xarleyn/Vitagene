//! `ViewFrame`: the UI-agnostic output of the render pipeline.
//!
//! [`build_view_frame`] converts a [`WorldSnapshotLike`] plus a [`Camera`] into
//! screen-space, LOD-classified, culled, deterministically ordered draw lists
//! and a CPU picking index. [`build_view_frame_interpolated`] additionally
//! blends positions/radii/energy between a previous and a current snapshot.
//!
//! No GPUI types appear here; `apps/desktop` only consumes `ViewFrame`.

use std::cmp::Ordering;
use std::collections::HashMap;

use crate::camera::Camera;
use crate::math::{ScreenRect, Vec2, ViewSize, WorldRect, fixed_to_f32, lerp_f32};
use crate::picking::{PickHit, PickingIndex};
use crate::snapshot::{RenderBond, RenderCell, RenderFieldLayer, WorldSnapshotLike};

/// Number of palette/glow-sprite slots. A cell's palette slot is
/// `kind % PALETTE_SLOTS`; the glow atlas contains one tile per slot.
pub const PALETTE_SLOTS: u8 = 8;

/// Level-of-detail tier, ordered from least (`Far`) to most (`Near`) detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LodTier {
    /// Small on-screen radius: flat point quad, no glow sprite, no bonds.
    Far,
    /// Medium radius: glow sprite at reduced strength, bonds may be drawn.
    Mid,
    /// Large radius: full glow, full bond width.
    Near,
}

impl LodTier {
    /// Short label for status bars and diagnostics.
    pub fn label(self) -> &'static str {
        match self {
            LodTier::Near => "NEAR",
            LodTier::Mid => "MID",
            LodTier::Far => "FAR",
        }
    }
}

/// Tunable thresholds for culling and LOD classification.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LodConfig {
    /// On-screen radius (px) at or above which a cell is `Near`.
    pub near_radius_px: f32,
    /// On-screen radius (px) at or above which a cell is `Mid` (below: `Far`).
    pub mid_radius_px: f32,
    /// Glow factor multiplier for `Near` cells.
    pub near_glow_factor: f32,
    /// Glow factor multiplier for `Mid` cells (`Far` never glows).
    pub mid_glow_factor: f32,
    /// Glow sprite radius as a multiple of the cell radius.
    pub glow_radius_scale: f32,
    /// Minimum drawn radius (px) for `Far` cells so they remain visible points.
    pub far_point_radius_px: f32,
    /// When `false` (default), bonds whose endpoints are both `Far` are skipped.
    pub connections_in_far: bool,
    /// Extra screen-space margin (px) kept around the viewport during culling.
    pub cull_margin_px: f32,
    /// Bonds weaker than this normalized strength are skipped.
    pub bond_alpha_floor: f32,
    /// Bond stroke width (px) for bonds with at least one `Near` endpoint.
    pub bond_width_near_px: f32,
    /// Bond stroke width (px) for bonds with no `Near` endpoint.
    pub bond_width_mid_px: f32,
    /// Extra pick radius (px) added around each cell body.
    pub pick_slop_px: f32,
    /// Screen-space bucket size (px) for the picking grid.
    pub pick_grid_px: f32,
}

impl Default for LodConfig {
    fn default() -> Self {
        Self {
            near_radius_px: 4.5,
            mid_radius_px: 1.6,
            near_glow_factor: 1.0,
            mid_glow_factor: 0.45,
            glow_radius_scale: 2.6,
            far_point_radius_px: 0.8,
            connections_in_far: false,
            cull_margin_px: 16.0,
            bond_alpha_floor: 0.2,
            bond_width_near_px: 1.4,
            bond_width_mid_px: 1.0,
            pick_slop_px: 4.0,
            pick_grid_px: 32.0,
        }
    }
}

/// Per-tier number of visible cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LodCounts {
    pub near: usize,
    pub mid: usize,
    pub far: usize,
}

impl LodCounts {
    #[inline]
    pub fn total(&self) -> usize {
        self.near + self.mid + self.far
    }
}

/// One visible cell, ready to be painted in screen space.
#[derive(Debug, Clone, PartialEq)]
pub struct CellInstance {
    /// Stable simulation id used for picking and interpolation.
    pub id: u64,
    /// Cell kind from the snapshot (opaque to the renderer).
    pub kind: u16,
    /// Palette/glow-atlas slot, always `kind % PALETTE_SLOTS`.
    pub palette: u8,
    /// Interpolated world position (world units, y up).
    pub world_x: f32,
    pub world_y: f32,
    /// Screen-space centre (pixels, y down).
    pub screen_x: f32,
    pub screen_y: f32,
    /// Rendered body radius in pixels. For `Far` cells this is clamped to at
    /// least `LodConfig::far_point_radius_px`.
    pub screen_radius: f32,
    /// Glow sprite radius in pixels (`0.0` when no glow is drawn).
    pub glow_radius: f32,
    /// Interpolated normalized energy `0.0..=1.0`.
    pub energy: f32,
    /// Glow factor `0.0..=1.0` (`0.0` for `Far` cells).
    pub glow: f32,
    /// Opacity factor `0.0..=1.0` (fades in newly appearing cells).
    pub alpha: f32,
    /// LOD tier.
    pub tier: LodTier,
}

/// One visible bond, already projected to screen space.
#[derive(Debug, Clone, PartialEq)]
pub struct BondInstance {
    pub bond_id: u64,
    pub a_id: u64,
    pub b_id: u64,
    /// Screen-space endpoints of the two cells.
    pub a: Vec2,
    pub b: Vec2,
    /// Opaque signal selector from [`RenderBond::signal`].
    pub signal: u16,
    /// Normalized bond strength `0.0..=1.0`.
    pub strength: f32,
    /// Opacity factor `0.0..=1.0` (equals strength).
    pub alpha: f32,
    /// Stroke width in pixels, chosen from the bond's LOD tier.
    pub width_px: f32,
    /// Effective bond tier: the stronger tier of its two endpoints.
    pub tier: LodTier,
}

/// A visible field layer descriptor. Raw values stay in the source snapshot at
/// `layer_index`; this stage only positions and culls the layer.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldLayerView {
    pub id: u32,
    /// Index into `WorldSnapshotLike::field_layers` of the source snapshot.
    pub layer_index: usize,
    pub screen_bounds: ScreenRect,
    pub width: u16,
    pub height: u16,
    pub opacity: f32,
}

/// The complete render-ready description of one viewport frame.
#[derive(Debug, Clone)]
pub struct ViewFrame {
    /// Camera used to produce this frame.
    pub camera: Camera,
    /// Viewport size used to produce this frame.
    pub viewport: ViewSize,
    /// Visible world-space rectangle (exact, unexpanded).
    pub view_rect: WorldRect,
    /// Visible cells, sorted by ascending `id`.
    pub cells: Vec<CellInstance>,
    /// Visible bonds, sorted by ascending `bond_id`.
    pub bonds: Vec<BondInstance>,
    /// Visible field layers, sorted by `(id, layer_index)`.
    pub field_layers: Vec<FieldLayerView>,
    /// CPU picking grid over `cells`.
    pub picking: PickingIndex,
    /// Counts of visible cells per LOD tier.
    pub lod_counts: LodCounts,
    /// Number of cells in the input snapshot before culling.
    pub total_cells: usize,
    /// Number of bonds in the input snapshot before culling.
    pub total_bonds: usize,
    /// `true` when the frame blended a previous and current snapshot.
    pub interpolated: bool,
    /// Interpolation weight clamped to `0.0..=1.0`.
    pub alpha: f32,
}

impl ViewFrame {
    /// Picks the nearest visible cell under `screen_point` using the frame's
    /// picking index and configured slop.
    pub fn pick(&self, screen_point: Vec2) -> Option<PickHit> {
        self.picking.pick(screen_point, &self.cells)
    }

    /// Looks up a visible cell by id.
    pub fn cell(&self, id: u64) -> Option<&CellInstance> {
        self.cells
            .binary_search_by_key(&id, |cell| cell.id)
            .ok()
            .map(|index| &self.cells[index])
    }

    /// Number of cells that survived culling.
    #[inline]
    pub fn visible_cell_count(&self) -> usize {
        self.cells.len()
    }

    /// Empty frame for invalid viewports/zoom etc.
    fn empty(camera: Camera, viewport: ViewSize, total_cells: usize, total_bonds: usize) -> Self {
        Self {
            camera,
            viewport,
            view_rect: WorldRect::default(),
            cells: Vec::new(),
            bonds: Vec::new(),
            field_layers: Vec::new(),
            picking: PickingIndex::empty(0.0, 32.0),
            lod_counts: LodCounts::default(),
            total_cells,
            total_bonds,
            interpolated: false,
            alpha: 1.0,
        }
    }
}

/// Builds a view frame for a single snapshot (no interpolation).
///
/// The result is deterministic: cells, bonds and field layers are sorted by id
/// before being returned, independent of the input iteration order.
pub fn build_view_frame(
    snapshot: &dyn WorldSnapshotLike,
    camera: &Camera,
    viewport: ViewSize,
    config: &LodConfig,
) -> ViewFrame {
    build_internal(None, snapshot, 1.0, camera, viewport, config)
}

/// Builds a view frame by linearly interpolating between `previous` and
/// `current` with weight `alpha` (`0.0` = previous, `1.0` = current).
///
/// Cells are matched by `RenderCell::id`. Position, radius and energy are
/// interpolated; kind comes from `current`. Cells absent from `previous` fade in
/// with `alpha` as their opacity; cells absent from `current` are dropped.
pub fn build_view_frame_interpolated(
    previous: &dyn WorldSnapshotLike,
    current: &dyn WorldSnapshotLike,
    alpha: f32,
    camera: &Camera,
    viewport: ViewSize,
    config: &LodConfig,
) -> ViewFrame {
    let alpha = if alpha.is_finite() {
        alpha.clamp(0.0, 1.0)
    } else {
        1.0
    };
    build_internal(Some(previous), current, alpha, camera, viewport, config)
}

#[allow(clippy::too_many_lines)]
fn build_internal(
    previous: Option<&dyn WorldSnapshotLike>,
    current: &dyn WorldSnapshotLike,
    alpha: f32,
    camera: &Camera,
    viewport: ViewSize,
    config: &LodConfig,
) -> ViewFrame {
    if !viewport.is_valid() {
        return ViewFrame::empty(
            *camera,
            viewport,
            current.cells().len(),
            current.bonds().len(),
        );
    }

    let prev_by_id: Option<HashMap<u64, &RenderCell>> = match previous {
        Some(prev) if alpha < 1.0 => {
            let mut map = HashMap::with_capacity(prev.cells().len());
            for cell in prev.cells() {
                map.insert(cell.id, cell);
            }
            Some(map)
        }
        _ => None,
    };

    let viewport_rect = ScreenRect::from_viewport(viewport);
    let mut cells: Vec<CellInstance> = Vec::with_capacity(current.cells().len());

    for cell in current.cells() {
        let prev_cell = prev_by_id
            .as_ref()
            .and_then(|map| map.get(&cell.id))
            .copied();
        let cur_pos = cell.world_position();
        let cur_radius = cell.world_radius();
        let cur_energy = cell.energy_norm();

        let (world_x, world_y, radius_world, energy, alpha_cell) = match prev_cell {
            Some(prev) => (
                lerp_f32(prev.world_position().x, cur_pos.x, alpha),
                lerp_f32(prev.world_position().y, cur_pos.y, alpha),
                lerp_f32(prev.world_radius(), cur_radius, alpha),
                lerp_f32(prev.energy_norm(), cur_energy, alpha),
                1.0,
            ),
            None => {
                // With a previous snapshot present, a cell missing from it is a
                // new arrival and fades in with the interpolation weight.
                let cell_alpha = if previous.is_some() && alpha < 1.0 {
                    alpha
                } else {
                    1.0
                };
                (cur_pos.x, cur_pos.y, cur_radius, cur_energy, cell_alpha)
            }
        };

        if radius_world <= 0.0 || alpha_cell <= 0.0 {
            continue;
        }
        if !world_x.is_finite() || !world_y.is_finite() || !radius_world.is_finite() {
            continue;
        }

        let screen = camera.world_to_screen(Vec2::new(world_x, world_y), viewport);
        let raw_radius = radius_world * camera.zoom();
        let energy = energy.clamp(0.0, 1.0);
        let tier = if raw_radius >= config.near_radius_px {
            LodTier::Near
        } else if raw_radius >= config.mid_radius_px {
            LodTier::Mid
        } else {
            LodTier::Far
        };

        let energy_factor = 0.45 + 0.55 * energy;
        let glow = match tier {
            LodTier::Near => (config.near_glow_factor * energy_factor).clamp(0.0, 1.0),
            LodTier::Mid => (config.mid_glow_factor * energy_factor).clamp(0.0, 1.0),
            LodTier::Far => 0.0,
        };
        let glow_radius = if glow > 0.0 {
            raw_radius * config.glow_radius_scale
        } else {
            0.0
        };

        // Viewport culling: circle/glow AABB against the viewport plus margin.
        let reach =
            raw_radius.max(glow_radius).max(config.far_point_radius_px) + config.cull_margin_px;
        if screen.x + reach < 0.0
            || screen.x - reach > viewport.width
            || screen.y + reach < 0.0
            || screen.y - reach > viewport.height
        {
            continue;
        }

        let screen_radius = if tier == LodTier::Far {
            raw_radius.max(config.far_point_radius_px)
        } else {
            raw_radius
        };

        cells.push(CellInstance {
            id: cell.id,
            kind: cell.kind,
            palette: (cell.kind % u16::from(PALETTE_SLOTS)) as u8,
            world_x,
            world_y,
            screen_x: screen.x,
            screen_y: screen.y,
            screen_radius,
            glow_radius,
            energy,
            glow,
            alpha: alpha_cell.clamp(0.0, 1.0),
            tier,
        });
    }

    // Stable id order makes rendering and tests deterministic regardless of the
    // input cell order. Already-sorted snapshots (the common case) skip the sort.
    if !cells.windows(2).all(|pair| pair[0].id <= pair[1].id) {
        cells.sort_by_key(|cell| cell.id);
    }

    let mut lod_counts = LodCounts::default();
    for cell in &cells {
        match cell.tier {
            LodTier::Near => lod_counts.near += 1,
            LodTier::Mid => lod_counts.mid += 1,
            LodTier::Far => lod_counts.far += 1,
        }
    }

    let bonds = build_bonds(current.bonds(), &cells, viewport_rect, config);
    let field_layers = build_field_layers(current.field_layers(), camera, viewport, viewport_rect);
    let picking = PickingIndex::build(&cells, viewport, config.pick_grid_px, config.pick_slop_px);

    ViewFrame {
        camera: *camera,
        viewport,
        view_rect: camera.visible_world_rect(viewport),
        cells,
        bonds,
        field_layers,
        picking,
        lod_counts,
        total_cells: current.cells().len(),
        total_bonds: current.bonds().len(),
        interpolated: previous.is_some() && alpha > 0.0 && alpha < 1.0,
        alpha,
    }
}

fn build_bonds(
    raw_bonds: &[RenderBond],
    cells: &[CellInstance],
    viewport: ScreenRect,
    config: &LodConfig,
) -> Vec<BondInstance> {
    if raw_bonds.is_empty() || cells.is_empty() {
        return Vec::new();
    }
    let mut index_by_id: HashMap<u64, usize> = HashMap::with_capacity(cells.len());
    for (index, cell) in cells.iter().enumerate() {
        index_by_id.insert(cell.id, index);
    }

    let mut bonds = Vec::new();
    for bond in raw_bonds {
        if bond.a == bond.b {
            continue;
        }
        let strength = bond.strength_norm();
        if strength < config.bond_alpha_floor || strength <= 0.0 {
            continue;
        }
        let (Some(&a_index), Some(&b_index)) = (index_by_id.get(&bond.a), index_by_id.get(&bond.b))
        else {
            continue;
        };
        let a = &cells[a_index];
        let b = &cells[b_index];

        let tier = match a.tier.cmp(&b.tier) {
            Ordering::Less => b.tier,
            Ordering::Greater => a.tier,
            Ordering::Equal => a.tier,
        };
        if tier == LodTier::Far && !config.connections_in_far {
            continue;
        }

        // Conservative screen-space AABB cull for the segment.
        let seg_min_x = a.screen_x.min(b.screen_x);
        let seg_max_x = a.screen_x.max(b.screen_x);
        let seg_min_y = a.screen_y.min(b.screen_y);
        let seg_max_y = a.screen_y.max(b.screen_y);
        if seg_max_x < viewport.min_x
            || seg_min_x > viewport.max_x
            || seg_max_y < viewport.min_y
            || seg_min_y > viewport.max_y
        {
            continue;
        }

        let width_px = if tier == LodTier::Near {
            config.bond_width_near_px
        } else {
            config.bond_width_mid_px
        };
        bonds.push(BondInstance {
            bond_id: bond.id,
            a_id: bond.a,
            b_id: bond.b,
            a: Vec2::new(a.screen_x, a.screen_y),
            b: Vec2::new(b.screen_x, b.screen_y),
            signal: bond.signal,
            strength,
            alpha: strength,
            width_px,
            tier,
        });
    }
    if !bonds
        .windows(2)
        .all(|pair| pair[0].bond_id <= pair[1].bond_id)
    {
        bonds.sort_by_key(|bond| bond.bond_id);
    }
    bonds
}

fn build_field_layers(
    raw_layers: &[RenderFieldLayer],
    camera: &Camera,
    viewport: ViewSize,
    viewport_rect: ScreenRect,
) -> Vec<FieldLayerView> {
    let mut layers = Vec::new();
    for (layer_index, layer) in raw_layers.iter().enumerate() {
        if layer.width == 0 || layer.height == 0 || !layer.bounds.is_valid() {
            continue;
        }
        let expected = usize::from(layer.width) * usize::from(layer.height);
        if layer.values.len() != expected {
            continue;
        }
        if !layer.opacity.is_finite() || layer.opacity <= 0.0 {
            continue;
        }
        let top_left =
            camera.world_to_screen(Vec2::new(layer.bounds.min_x, layer.bounds.max_y), viewport);
        let bottom_right =
            camera.world_to_screen(Vec2::new(layer.bounds.max_x, layer.bounds.min_y), viewport);
        let screen_bounds = ScreenRect::new(
            top_left.x.min(bottom_right.x),
            top_left.y.min(bottom_right.y),
            top_left.x.max(bottom_right.x),
            top_left.y.max(bottom_right.y),
        );
        if !screen_bounds.intersects(viewport_rect) {
            continue;
        }
        layers.push(FieldLayerView {
            id: layer.id,
            layer_index,
            screen_bounds,
            width: layer.width,
            height: layer.height,
            opacity: layer.opacity.clamp(0.0, 1.0),
        });
    }
    if !layers
        .windows(2)
        .all(|pair| (pair[0].id, pair[0].layer_index) <= (pair[1].id, pair[1].layer_index))
    {
        layers.sort_by_key(|layer| (layer.id, layer.layer_index));
    }
    layers
}

/// Converts a Q16.16 raw coordinate for tests/diagnostics.
#[inline]
pub fn raw_to_world(raw: i32) -> f32 {
    fixed_to_f32(raw)
}

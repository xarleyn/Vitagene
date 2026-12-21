use std::cmp::Ordering;
use std::collections::HashMap;

use crate::camera::Camera;
use crate::fx::{FxCellAnchor, FxLodTier, FxWorldSize};
use crate::math::{ScreenRect, Vec2, ViewSize, fixed_to_f32, lerp_f32};
use crate::phenotype_visual::CellPhenotypeInstance;
use crate::picking::PickingIndex;
use crate::snapshot::{RenderBond, RenderCell, RenderFieldLayer, WorldSnapshotLike};

use super::lod::*;
use super::topology;
use super::view::*;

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
    build_internal(None, snapshot, 1.0, camera, viewport, config, None, None)
}

/// Builds a view frame for a single snapshot while keeping per-cell target LOD
/// levels in `lod_state` and applying hysteresis across calls.
pub fn build_view_frame_with_lod_state(
    snapshot: &dyn WorldSnapshotLike,
    camera: &Camera,
    viewport: ViewSize,
    config: &LodConfig,
    lod_state: &mut LodState,
) -> ViewFrame {
    build_internal(
        None,
        snapshot,
        1.0,
        camera,
        viewport,
        config,
        Some(lod_state),
        None,
    )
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
    build_view_frame_interpolated_with_topology(
        previous, current, alpha, camera, viewport, config, None,
    )
}

/// Builds an interpolated frame using the shortest displacement on a torus.
/// Supply the current world's physical dimensions in world units. Missing or
/// invalid dimensions preserve the planar behavior of [`build_view_frame_interpolated`].
/// A bond crossing a seam emits separate segments with the same stable IDs.
pub fn build_view_frame_interpolated_with_topology(
    previous: &dyn WorldSnapshotLike,
    current: &dyn WorldSnapshotLike,
    alpha: f32,
    camera: &Camera,
    viewport: ViewSize,
    config: &LodConfig,
    torus: Option<FxWorldSize>,
) -> ViewFrame {
    build_internal(
        Some(previous),
        current,
        clamp_alpha(alpha),
        camera,
        viewport,
        config,
        None,
        torus.filter(|size| size.is_valid()),
    )
}

/// Interpolated counterpart of [`build_view_frame_with_lod_state`].
pub fn build_view_frame_interpolated_with_lod_state(
    previous: &dyn WorldSnapshotLike,
    current: &dyn WorldSnapshotLike,
    alpha: f32,
    camera: &Camera,
    viewport: ViewSize,
    config: &LodConfig,
    lod_state: &mut LodState,
) -> ViewFrame {
    let alpha = clamp_alpha(alpha);
    build_internal(
        Some(previous),
        current,
        alpha,
        camera,
        viewport,
        config,
        Some(lod_state),
        None,
    )
}

fn clamp_alpha(alpha: f32) -> f32 {
    if alpha.is_finite() {
        alpha.clamp(0.0, 1.0)
    } else {
        1.0
    }
}

/// Protocol frames have sorted, unique cell ids. Walk those arrays once
/// and keep the general snapshot API independent of input order.
enum PreviousCells<'a> {
    Sorted(&'a [RenderCell]),
    Indexed(HashMap<u64, &'a RenderCell>),
}

impl<'a> PreviousCells<'a> {
    fn new(previous: &'a [RenderCell], current: &[RenderCell]) -> Self {
        if previous.windows(2).all(|pair| pair[0].id < pair[1].id)
            && current.is_sorted_by_key(|cell| cell.id)
        {
            Self::Sorted(previous)
        } else {
            Self::Indexed(previous.iter().map(|cell| (cell.id, cell)).collect())
        }
    }

    fn lookup(&mut self, id: u64) -> Option<&'a RenderCell> {
        match self {
            Self::Sorted(remaining) => {
                while remaining.first().is_some_and(|cell| cell.id < id) {
                    *remaining = &remaining[1..];
                }
                remaining.first().filter(|cell| cell.id == id)
            }
            Self::Indexed(cells) => cells.get(&id).copied(),
        }
    }
}

#[derive(Clone, Copy)]
struct BondEndpoint {
    world: Vec2,
    tier: LodTier,
    level: LodLevel,
    radius_px: f32,
    culled: bool,
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn build_internal(
    previous: Option<&dyn WorldSnapshotLike>,
    current: &dyn WorldSnapshotLike,
    alpha: f32,
    camera: &Camera,
    viewport: ViewSize,
    config: &LodConfig,
    mut lod_state: Option<&mut LodState>,
    torus: Option<FxWorldSize>,
) -> ViewFrame {
    if !viewport.is_valid() {
        return ViewFrame::empty(
            *camera,
            viewport,
            current.cells().len(),
            current.bonds().len(),
        );
    }

    let mut prev_by_id = previous
        .filter(|_| alpha < 1.0)
        .map(|prev| PreviousCells::new(prev.cells(), current.cells()));

    let viewport_rect = ScreenRect::from_viewport(viewport);
    let mut cells: Vec<CellInstance> = Vec::with_capacity(current.cells().len());
    // A seam can be visible even when the far endpoint was culled. Keep
    // lightweight positions only for endpoints referenced by this snapshot.
    let mut endpoints = HashMap::with_capacity(
        current
            .bonds()
            .len()
            .saturating_mul(2)
            .min(current.cells().len()),
    );
    for bond in current.bonds() {
        endpoints.insert(bond.a, None);
        endpoints.insert(bond.b, None);
    }

    for cell in current.cells() {
        let prev_cell = prev_by_id.as_mut().and_then(|cells| cells.lookup(cell.id));
        let world = topology::position(
            prev_cell.map(RenderCell::world_position),
            cell.world_position(),
            alpha,
            torus,
        );
        let cur_radius = cell.world_radius();
        let cur_energy = cell.energy_norm();

        let (radius_world, energy, alpha_cell) = match prev_cell {
            Some(prev) => (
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
                (cur_radius, cur_energy, cell_alpha)
            }
        };

        if radius_world <= 0.0 || alpha_cell <= 0.0 {
            if let Some(state) = lod_state.as_mut() {
                state.remove(cell.id);
            }
            continue;
        }
        if !world.is_finite() || !radius_world.is_finite() {
            if let Some(state) = lod_state.as_mut() {
                state.remove(cell.id);
            }
            continue;
        }

        let screen = camera.world_to_screen(world, viewport);
        let raw_radius = radius_world * camera.zoom();
        let energy = energy.clamp(0.0, 1.0);
        let tier = if raw_radius >= config.near_radius_px {
            LodTier::Near
        } else if raw_radius >= config.mid_radius_px {
            LodTier::Mid
        } else {
            LodTier::Far
        };
        let lod_level = match lod_state.as_mut() {
            Some(state) => state.update(cell.id, raw_radius, &config.target_lod),
            None => LodState::classify_radius(raw_radius, None, &config.target_lod),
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
        let culled = screen.x + reach < 0.0
            || screen.x - reach > viewport.width
            || screen.y + reach < 0.0
            || screen.y - reach > viewport.height;
        if (!culled || torus.is_some())
            && !endpoints.is_empty()
            && let Some(slot) = endpoints.get_mut(&cell.id)
        {
            *slot = Some(BondEndpoint {
                world,
                tier,
                level: lod_level,
                radius_px: raw_radius,
                culled,
            });
        }
        if culled {
            continue;
        }

        let screen_radius = if tier == LodTier::Far {
            raw_radius.max(config.far_point_radius_px)
        } else {
            raw_radius
        };
        let phenotype = cell.phenotype.as_ref().map(|visual| {
            CellPhenotypeInstance::from_visual(visual, screen_radius, tier, cell.orientation_rad())
        });

        cells.push(CellInstance {
            id: cell.id,
            kind: cell.kind,
            palette: (cell.kind % u16::from(PALETTE_SLOTS)) as u8,
            world_x: world.x,
            world_y: world.y,
            screen_x: screen.x,
            screen_y: screen.y,
            screen_radius,
            glow_radius,
            energy,
            glow,
            alpha: alpha_cell.clamp(0.0, 1.0),
            tier,
            lod_level,
            phenotype,
        });
    }

    if let Some(state) = lod_state.as_mut() {
        state.retain_ids(current.cells().iter().map(|cell| cell.id));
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

    let phenotype_palette_version = cells.iter().find_map(|cell| {
        cell.phenotype
            .as_ref()
            .map(|phenotype| phenotype.palette_version)
    });
    let (bonds, offscreen_bond_cells) =
        build_bonds(current.bonds(), &endpoints, camera, viewport, config, torus);
    let field_layers = build_field_layers(current.field_layers(), camera, viewport, viewport_rect);
    let picking = PickingIndex::build(&cells, viewport, config.pick_grid_px, config.pick_slop_px);

    ViewFrame {
        camera: *camera,
        viewport,
        view_rect: camera.visible_world_rect(viewport),
        cells,
        bonds,
        torus,
        offscreen_bond_cells,
        field_layers,
        picking,
        lod_counts,
        total_cells: current.cells().len(),
        total_bonds: current.bonds().len(),
        interpolated: previous.is_some() && alpha > 0.0 && alpha < 1.0,
        alpha,
        phenotype_palette_version,
    }
}

fn build_bonds(
    raw_bonds: &[RenderBond],
    endpoints: &HashMap<u64, Option<BondEndpoint>>,
    camera: &Camera,
    viewport: ViewSize,
    config: &LodConfig,
    torus: Option<FxWorldSize>,
) -> (Vec<BondInstance>, Vec<FxCellAnchor>) {
    let mut bonds = Vec::new();
    let mut hidden = Vec::new();
    for bond in raw_bonds {
        if bond.a == bond.b {
            continue;
        }
        let strength = bond.strength_norm();
        if strength < config.bond_alpha_floor || strength <= 0.0 {
            continue;
        }
        let (Some(Some(a)), Some(Some(b))) = (endpoints.get(&bond.a), endpoints.get(&bond.b))
        else {
            continue;
        };

        let tier = match a.tier.cmp(&b.tier) {
            Ordering::Less => b.tier,
            Ordering::Greater => a.tier,
            Ordering::Equal => a.tier,
        };
        if tier == LodTier::Far && !config.connections_in_far {
            continue;
        }

        let width_px = if tier == LodTier::Near {
            config.bond_width_near_px
        } else {
            config.bond_width_mid_px
        };
        let before = bonds.len();
        let mut emit = |a, b| {
            let a = camera.world_to_screen(a, viewport);
            let b = camera.world_to_screen(b, viewport);
            if a.x.max(b.x) < 0.0
                || a.x.min(b.x) > viewport.width
                || a.y.max(b.y) < 0.0
                || a.y.min(b.y) > viewport.height
            {
                return;
            }
            bonds.push(BondInstance {
                bond_id: bond.id,
                a_id: bond.a,
                b_id: bond.b,
                a,
                b,
                signal: bond.signal,
                strength,
                alpha: strength,
                width_px,
                tier,
            });
        };
        if let Some(size) = torus {
            topology::bond_segments(a.world, b.world, size, emit);
            if bonds.len() > before && (a.culled || b.culled) {
                // At close zoom a wrapped bond is visible at only one edge.
                // The packet still traverses the full length of that bond.
                for (id, endpoint) in [(bond.a, a), (bond.b, b)] {
                    if endpoint.culled {
                        hidden.push(FxCellAnchor::new(
                            id,
                            endpoint.world,
                            camera.world_to_screen(endpoint.world, viewport),
                            endpoint.radius_px,
                            FxLodTier::from_lod_level(endpoint.level),
                        ));
                    }
                }
            }
        } else {
            emit(a.world, b.world);
        }
    }
    if !bonds
        .windows(2)
        .all(|pair| pair[0].bond_id <= pair[1].bond_id)
    {
        bonds.sort_by_key(|bond| bond.bond_id);
    }
    hidden.sort_unstable_by_key(|anchor| anchor.cell_id);
    hidden.dedup_by_key(|anchor| anchor.cell_id);
    (bonds, hidden)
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
            field_id: layer.field_id,
            layer: layer.layer,
            channel: layer.channel,
            units: layer.units.clone(),
            range: layer.range,
            scale: layer.scale,
            derived: layer.derived,
            tick: layer.tick,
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

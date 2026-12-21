//! Screen-space envelopes of bonded cells. Each visible component gets its own
//! compact density field, so touching strangers can never weld two envelopes.

use crate::{CellInstance, LodTier, Vec2, ViewFrame};

// Hard limits on topology, field work and path submission per frame.
const MAX_CELLS: usize = 2048;
const MAX_SEGMENTS: usize = 4096;
const MAX_GROUPS: usize = 32;
const MAX_SAMPLES: usize = 24 * 1024;
const MAX_VERTICES: usize = 1600;
const SUPPORT: f32 = 1.86;
const ISO: f32 = 0.27;
const MAX_NECK_RATIO: f32 = 1.42;
const FLATNESS_PX: f32 = 0.5;

/// One fill with closed subpaths, including holes. Vertices are viewport-local.
#[derive(Debug, PartialEq)]
pub struct Membrane {
    pub loops: Vec<Vec<Vec2>>,
    pub radius_px: f32,
}

/// Build only local, unbroken near-LOD groups. Long and seam-split bonds
/// retain their ordinary line rendering. Favour the selected group, then size.
pub fn membranes(frame: &ViewFrame, selected: Option<u64>) -> Vec<Membrane> {
    let cells = &frame.cells;
    if frame.lod_counts.near < 2
        || frame.bonds.is_empty()
        || cells.len() > MAX_CELLS
        || frame.bonds.len() > MAX_SEGMENTS
    {
        return Vec::new();
    }

    let mut adjacent = vec![Vec::new(); cells.len()];
    let endpoint = |id, p: Vec2| {
        let i = cells.binary_search_by_key(&id, |c| c.id).ok()?;
        let c = &cells[i];
        (c.tier == LodTier::Near && c.alpha > 0.0 && c.screen_x == p.x && c.screen_y == p.y)
            .then_some(i)
    };
    for bond in &frame.bonds {
        let (Some(a), Some(b)) = (endpoint(bond.a_id, bond.a), endpoint(bond.b_id, bond.b)) else {
            continue;
        };
        // Beyond this distance the two compact kernels no longer form a neck.
        if bond.a.distance(bond.b)
            <= MAX_NECK_RATIO * (cells[a].screen_radius + cells[b].screen_radius)
        {
            adjacent[a].push(b);
            adjacent[b].push(a);
        }
    }

    let mut groups = Vec::new();
    let mut pending = Vec::new();
    for start in 0..cells.len() {
        if adjacent[start].is_empty() {
            continue;
        }
        let mut group = Vec::new();
        pending.push(start);
        while let Some(i) = pending.pop() {
            if !adjacent[i].is_empty() {
                group.push(&cells[i]);
                pending.append(&mut adjacent[i]);
            }
        }
        let chosen = group.iter().any(|c| Some(c.id) == selected);
        groups.push((!chosen, std::cmp::Reverse(group.len()), group));
    }
    groups.sort_by_key(|(other, size, group)| (*other, *size, group[0].id));
    let mut samples = MAX_SAMPLES;
    let mut vertices = MAX_VERTICES;
    let mut output = Vec::new();
    for (_, _, group) in groups.into_iter().take(MAX_GROUPS) {
        if vertices == 0 || samples == 0 {
            break;
        }
        if let Some(shape) = envelope(&group, &mut samples, &mut vertices) {
            output.push(shape);
        }
    }
    output
}

fn envelope(
    group: &[&CellInstance],
    samples: &mut usize,
    vertices: &mut usize,
) -> Option<Membrane> {
    let mut lo = Vec2::new(f32::INFINITY, f32::INFINITY);
    let mut hi = Vec2::new(f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut radius = 0.0_f32;
    for c in group {
        let r = SUPPORT * c.screen_radius;
        radius = radius.max(c.screen_radius);
        lo.x = lo.x.min(c.screen_x - r);
        lo.y = lo.y.min(c.screen_y - r);
        hi.x = hi.x.max(c.screen_x + r);
        hi.y = hi.y.max(c.screen_y + r);
    }
    // Sample in cell radii, independent of display resolution. A one-sample
    // empty border guarantees that no trace can escape the local grid.
    let spacing = |steps: f32| {
        let step = radius / steps;
        let width = ((hi.x - lo.x) / step).ceil() as usize + 3;
        let height = ((hi.y - lo.y) / step).ceil() as usize + 3;
        (width * height <= *samples).then_some((step, width, height))
    };
    let (step, w, h) = [4.0, 3.0, 2.0].into_iter().find_map(spacing)?;
    *samples -= w * h;
    let mut field = vec![0.0; w * h];
    for c in group {
        let x = 1.0 + (c.screen_x - lo.x) / step;
        let y = 1.0 + (c.screen_y - lo.y) / step;
        let r = SUPPORT * c.screen_radius / step;
        let inv = 1.0 / (r * r);
        for j in ((y - r).ceil() as usize).max(1)..=((y + r) as usize).min(h - 2) {
            let dy2 = (j as f32 - y).powi(2);
            for i in ((x - r).ceil() as usize).max(1)..=((x + r) as usize).min(w - 2) {
                let d2 = (i as f32 - x).powi(2) + dy2;
                let weight = (1.0 - d2 * inv).max(0.0);
                field[j * w + i] += weight * weight * c.alpha;
            }
        }
    }
    let origin = Vec2::new(lo.x - step, lo.y - step);
    let loops = contours(&field, w, origin, step, vertices)?;
    (!loops.is_empty()).then_some(Membrane {
        loops,
        radius_px: radius,
    })
}

// Marching squares. Each loop has a left-to-right rising crossing on some
// horizontal grid edge. Follow that crossing clockwise around the high side,
// resolving a diagonal saddle by keeping its two high corners separate.
fn contours(
    field: &[f32],
    w: usize,
    origin: Vec2,
    step: f32,
    vertices: &mut usize,
) -> Option<Vec<Vec<Vec2>>> {
    let mut seen = vec![false; field.len()];
    let mut loops = Vec::new();
    for start in 0..field.len() - w {
        if seen[start] || field[start] >= ISO || field[start + 1] < ISO {
            continue;
        }
        let mut points = Vec::new();
        let (mut i, mut edge) = (start, 0);
        loop {
            // Drop this entire component on exhaustion, including any holes.
            *vertices = vertices.checked_sub(1)?;
            if edge == 0 {
                seen[i] = true;
            }
            let v = [field[i], field[i + 1], field[i + w + 1], field[i + w]];
            let t = (ISO - v[edge]) / (v[(edge + 1) % 4] - v[edge]);
            let (dx, dy) = [(t, 0.0), (1.0, t), (1.0 - t, 1.0), (0.0, 1.0 - t)][edge];
            points.push(Vec2::new(
                origin.x + ((i % w) as f32 + dx) * step,
                origin.y + ((i / w) as f32 + dy) * step,
            ));
            let mut exit = (edge + 1) % 4;
            while v[(exit + 1) % 4] >= ISO {
                exit = (exit + 1) % 4;
            }
            i = match exit {
                0 => i - w,
                1 => i + 1,
                2 => i + w,
                _ => i - 1,
            };
            edge = (exit + 2) % 4;
            if (i, edge) == (start, 0) {
                break;
            }
        }
        smooth_outline(&mut points);
        loops.push(points);
    }
    Some(loops)
}

// Smooth the sampled contour, then skip alternating vertices wherever even a
// straight chord deviates by less than half a pixel. Never skip two in a row.
fn smooth_outline(ring: &mut Vec<Vec2>) {
    let first = ring[0];
    let mut prev = ring[ring.len() - 1];
    for i in 0..ring.len() {
        let p = ring[i];
        let next = ring.get(i + 1).copied().unwrap_or(first);
        ring[i] = Vec2::new(
            (prev.x + 2.0 * p.x + next.x) * 0.25,
            (prev.y + 2.0 * p.y + next.y) * 0.25,
        );
        prev = p;
    }
    if ring.len() < 8 {
        return;
    }
    let mut kept = 1;
    let mut skipped = false;
    for i in 1..ring.len() {
        let a = ring[kept - 1];
        let b = ring[i];
        let c = ring.get(i + 1).copied().unwrap_or(ring[0]);
        let dx = c.x - a.x;
        let dy = c.y - a.y;
        let cross = (b.x - a.x) * dy - (b.y - a.y) * dx;
        skipped = !skipped && cross * cross < FLATNESS_PX * FLATNESS_PX * (dx * dx + dy * dy);
        if !skipped {
            ring[kept] = b;
            kept += 1;
        }
    }
    ring.truncate(kept);
}

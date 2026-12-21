use crate::camera::Camera;
use crate::fx::{FxCellAnchor, FxWorldSize};
use crate::math::{ScreenRect, Vec2, ViewSize, WorldRect};
use crate::phenotype_visual::CellPhenotypeInstance;
use crate::picking::{PickHit, PickingIndex};
use crate::snapshot::{FieldRange, FieldScale};

use super::lod::{LodCounts, LodLevel, LodTier};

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
    /// Target five-level LOD bucket (nominal thresholds, or hysteresis state
    /// when rendered with [`LodState`]).
    pub lod_level: LodLevel,
    /// LOD-aware phenotype colour/wall/shape metadata when the source cell
    /// carried a `VisualPhenotypeV1`/`PHN1` phenotype.
    pub phenotype: Option<CellPhenotypeInstance>,
}

impl CellInstance {
    /// Outer membrane boundary in screen-local pixel offsets (relative to the
    /// cell centre, y down). `None` when the cell has no phenotype data.
    pub fn phenotype_boundary(&self) -> Option<Vec<Vec2>> {
        self.phenotype
            .as_ref()
            .map(|phenotype| phenotype.boundary(self.screen_radius))
    }

    /// Inner wall stroke boundary in screen-local pixel offsets; `None` when
    /// the phenotype wall stroke is hidden at this LOD.
    pub fn phenotype_inner_boundary(&self) -> Option<Vec<Vec2>> {
        self.phenotype.as_ref().and_then(|phenotype| {
            let boundary = phenotype.inner_boundary(self.screen_radius);
            (!boundary.is_empty()).then_some(boundary)
        })
    }
}

/// One visible bond segment, already projected to screen space. Segments
/// split at a periodic seam retain the original bond and endpoint IDs.
#[derive(Debug, Clone, PartialEq)]
pub struct BondInstance {
    pub bond_id: u64,
    pub a_id: u64,
    pub b_id: u64,
    /// Screen-space segment endpoints, possibly on a world edge.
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
/// `layer_index`; this stage only positions and culls the layer and copies its
/// metadata for legends.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldLayerView {
    pub id: u32,
    /// Index into `WorldSnapshotLike::field_layers` of the source snapshot.
    pub layer_index: usize,
    pub screen_bounds: ScreenRect,
    pub width: u16,
    pub height: u16,
    pub opacity: f32,
    /// Stable field identifier from the simulation field catalog.
    pub field_id: u16,
    /// Layer index within the field.
    pub layer: u16,
    /// Scalar channel selector (opaque to the renderer).
    pub channel: u16,
    /// Human-readable units for legends and tooltips.
    pub units: String,
    /// Raw value range of the source values.
    pub range: FieldRange,
    /// Display scale mode.
    pub scale: FieldScale,
    /// `true` when the field is derived rather than authoritative state.
    pub derived: bool,
    /// Simulation tick the layer values belong to.
    pub tick: u64,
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
    /// Visible bond segments sorted by `bond_id`, then in traversal order
    /// from A to B. A bond crossing a periodic seam can have multiple segments.
    pub bonds: Vec<BondInstance>,
    /// Dimensions used for the current projection, if periodic.
    pub torus: Option<FxWorldSize>,
    /// Culled endpoints of visible bonds, sorted by cell ID for FX only.
    /// These are never included in the cell draw list, LOD counts or picking.
    pub offscreen_bond_cells: Vec<FxCellAnchor>,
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
    /// Palette version of the phenotype colour mapping present in this frame
    /// (`Some` when at least one visible cell carries phenotype metadata).
    pub phenotype_palette_version: Option<u16>,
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

    /// Finds a visible field layer descriptor by `(field_id, layer)`.
    pub fn field_layer(&self, field_id: u16, layer: u16) -> Option<&FieldLayerView> {
        self.field_layers
            .iter()
            .find(|view| view.field_id == field_id && view.layer == layer)
    }

    /// Number of cells that survived culling.
    #[inline]
    pub fn visible_cell_count(&self) -> usize {
        self.cells.len()
    }

    /// Empty frame for invalid viewports/zoom etc.
    pub(super) fn empty(
        camera: Camera,
        viewport: ViewSize,
        total_cells: usize,
        total_bonds: usize,
    ) -> Self {
        Self {
            camera,
            viewport,
            view_rect: WorldRect::default(),
            cells: Vec::new(),
            bonds: Vec::new(),
            torus: None,
            offscreen_bond_cells: Vec::new(),
            field_layers: Vec::new(),
            picking: PickingIndex::empty(0.0, 32.0),
            lod_counts: LodCounts::default(),
            total_cells,
            total_bonds,
            interpolated: false,
            alpha: 1.0,
            phenotype_palette_version: None,
        }
    }
}

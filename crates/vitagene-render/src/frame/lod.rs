use std::collections::{HashMap, HashSet};

/// Number of palette/glow-sprite slots. A cell's palette slot is
/// `kind % PALETTE_SLOTS`; the glow atlas contains one tile per slot.
pub const PALETTE_SLOTS: u8 = 8;

/// Target screen-radius thresholds (px) between the five LOD levels.
///
/// Index `i` is the boundary between `LodLevel::Lod{i}` and
/// `LodLevel::Lod{i + 1}` (docs/06: 1.5 / 4 / 12 / 32 px).
pub const TARGET_LOD_THRESHOLDS_PX: [f32; 4] = [1.5, 4.0, 12.0, 32.0];

/// Relative width of the target LOD hysteresis band (±10% of each threshold).
pub const LOD_HYSTERESIS_RATIO: f32 = 0.10;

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

/// Target five-level LOD buckets from docs/06 (`LOD0`..`LOD4`).
///
/// This is additive to the current three-level [`LodTier`] renderer contract:
/// [`LodTier`] keeps driving the stage A drawing path, while [`LodLevel`]
/// classifies cells on the target 1.5 / 4 / 12 / 32 px scale with hysteresis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LodLevel {
    /// Below the first threshold (aggregated density).
    Lod0,
    /// First detail band (coloured point).
    Lod1,
    /// Second detail band (circle, membrane, bonds).
    Lod2,
    /// Third detail band (energy, orientation, damage).
    Lod3,
    /// At or above the last threshold (research overlays).
    Lod4,
}

impl LodLevel {
    /// Number of target LOD levels.
    pub const COUNT: usize = 5;

    /// Numeric level index in `0..=4`.
    #[inline]
    pub const fn index(self) -> usize {
        match self {
            LodLevel::Lod0 => 0,
            LodLevel::Lod1 => 1,
            LodLevel::Lod2 => 2,
            LodLevel::Lod3 => 3,
            LodLevel::Lod4 => 4,
        }
    }

    /// Reconstructs a level from an index in `0..=4`.
    #[inline]
    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(LodLevel::Lod0),
            1 => Some(LodLevel::Lod1),
            2 => Some(LodLevel::Lod2),
            3 => Some(LodLevel::Lod3),
            4 => Some(LodLevel::Lod4),
            _ => None,
        }
    }

    /// Short label for status bars and diagnostics.
    pub const fn label(self) -> &'static str {
        match self {
            LodLevel::Lod0 => "LOD0",
            LodLevel::Lod1 => "LOD1",
            LodLevel::Lod2 => "LOD2",
            LodLevel::Lod3 => "LOD3",
            LodLevel::Lod4 => "LOD4",
        }
    }
}

/// Configuration for the target five-level LOD classifier.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TargetLodConfig {
    /// Screen-radius boundaries (px) between adjacent levels:
    /// `[LOD0|LOD1, LOD1|LOD2, LOD2|LOD3, LOD3|LOD4]`.
    pub thresholds_px: [f32; 4],
    /// Hysteresis half-width as a fraction of each boundary.
    pub hysteresis_ratio: f32,
}

impl Default for TargetLodConfig {
    fn default() -> Self {
        Self {
            thresholds_px: TARGET_LOD_THRESHOLDS_PX,
            hysteresis_ratio: LOD_HYSTERESIS_RATIO,
        }
    }
}

impl TargetLodConfig {
    /// Returns a safe copy for classification: invalid thresholds fall back to
    /// the defaults and hysteresis is clamped to `0.0..=1.0`.
    fn sanitized(self) -> Self {
        let thresholds_ok = self
            .thresholds_px
            .iter()
            .all(|threshold| threshold.is_finite() && *threshold > 0.0)
            && self.thresholds_px.windows(2).all(|pair| pair[0] < pair[1]);
        let thresholds_px = if thresholds_ok {
            self.thresholds_px
        } else {
            TARGET_LOD_THRESHOLDS_PX
        };
        let hysteresis_ratio = if self.hysteresis_ratio.is_finite() {
            self.hysteresis_ratio.clamp(0.0, 1.0)
        } else {
            LOD_HYSTERESIS_RATIO
        };
        Self {
            thresholds_px,
            hysteresis_ratio,
        }
    }
}

/// Per-cell LOD level memory used to apply hysteresis across frames.
///
/// The renderer owns one instance and passes it to
/// [`build_view_frame_with_lod_state`] or
/// [`build_view_frame_interpolated_with_lod_state`]. Levels are keyed by the
/// stable cell id, so the result does not depend on snapshot iteration order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LodState {
    levels: HashMap<u64, LodLevel>,
}

impl LodState {
    /// Creates empty per-cell LOD state.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the remembered level for a cell, if any.
    #[must_use]
    pub fn level(&self, cell_id: u64) -> Option<LodLevel> {
        self.levels.get(&cell_id).copied()
    }

    /// Number of cells with remembered state.
    #[must_use]
    pub fn len(&self) -> usize {
        self.levels.len()
    }

    /// Returns `true` when no cell state is remembered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.levels.is_empty()
    }

    /// Drops all remembered levels.
    pub fn clear(&mut self) {
        self.levels.clear();
    }

    /// Drops the remembered level for a single cell.
    pub fn remove(&mut self, cell_id: u64) -> Option<LodLevel> {
        self.levels.remove(&cell_id)
    }

    /// Keeps only cells whose ids are present in `ids`.
    pub fn retain_ids(&mut self, ids: impl IntoIterator<Item = u64>) {
        let keep: HashSet<u64> = ids.into_iter().collect();
        self.levels.retain(|id, _| keep.contains(id));
    }

    /// Pure classification of a screen radius with optional previous level.
    ///
    /// With `previous == None` the nominal thresholds are used (lower bound
    /// inclusive, matching docs/06 ranges). With a previous level, a level
    /// change happens only after crossing the boundary widened by
    /// `config.hysteresis_ratio` (±10% by default).
    #[must_use]
    pub fn classify_radius(
        radius_px: f32,
        previous: Option<LodLevel>,
        config: &TargetLodConfig,
    ) -> LodLevel {
        let config = config.sanitized();
        let thresholds = config.thresholds_px;
        let hysteresis = config.hysteresis_ratio;
        let radius_px = if radius_px.is_nan() {
            0.0
        } else if radius_px == f32::INFINITY {
            f32::MAX
        } else if radius_px == f32::NEG_INFINITY {
            0.0
        } else {
            radius_px.max(0.0)
        };

        let Some(previous) = previous else {
            let mut index = 0usize;
            for boundary in thresholds {
                if radius_px >= boundary {
                    index += 1;
                }
            }
            return LodLevel::from_index(index).unwrap_or(LodLevel::Lod4);
        };

        let mut index = previous.index();
        while index < LodLevel::COUNT - 1 {
            let upper = thresholds[index] * (1.0 + hysteresis);
            if radius_px >= upper {
                index += 1;
            } else {
                break;
            }
        }
        while index > 0 {
            let lower = thresholds[index - 1] * (1.0 - hysteresis);
            if radius_px <= lower {
                index -= 1;
            } else {
                break;
            }
        }
        LodLevel::from_index(index).unwrap_or(LodLevel::Lod0)
    }

    /// Updates and returns a cell's level, applying hysteresis from stored
    /// state.
    pub fn update(&mut self, cell_id: u64, radius_px: f32, config: &TargetLodConfig) -> LodLevel {
        let previous = self.level(cell_id);
        let level = Self::classify_radius(radius_px, previous, config);
        self.levels.insert(cell_id, level);
        level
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
    /// Target five-level LOD classification (1.5 / 4 / 12 / 32 px, ±10%).
    pub target_lod: TargetLodConfig,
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
            target_lod: TargetLodConfig::default(),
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

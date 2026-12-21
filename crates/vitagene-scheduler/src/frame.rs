//! Derived protocol v1 frame builder (`SimFrameV1`, Full frames only).
//!
//! Frames are non-authoritative UI/status snapshots: they are never part of
//! `state_hash` or persistence. Field tiles are left empty in the vertical
//! slice (cells and bonds are fully populated); `state` is reported as
//! [`SimState::Paused`] because a frame is captured at a tick boundary.

use vitagene_protocol::sim::{
    FrameBondV1, FrameCellV1, FrameKindV1, FrameSummaryV1, SIM_FRAME_SCHEMA_VERSION_V1, SimFrameV1,
    SimState,
};
use vitagene_protocol::{BranchId, WorldId};

use crate::error::SimError;
use crate::sim::Simulation;

/// Short-lived display data. Never consulted by the VM or persisted.
#[derive(Default, Debug, Clone)]
pub(crate) struct Activity {
    pub light: u64,
    pub feeding: u64,
    pub strike: u64,
    pub transfer: u64,
    pub recycling: u64,
    pub reinforced: u64,
    pub toxin_release: u64,
    pub toxin_uptake: u64,
    pub detoxification: u64,
    pub alarm: u64,
    pub regrown: u64,
}

impl Simulation {
    pub(crate) fn activity_flags(&self, cell: &vitagene_cell::Cell) -> u16 {
        let now = self.tick.get();
        let duration = u64::from(self.config.cadence.base_hz).div_ceil(2);
        let recent = |tick| tick != 0 && now.saturating_sub(tick) < duration;
        let mut flags = FrameCellV1::ACTIVITY_AVAILABLE;
        if let Some(a) = self.activity.get(&cell.id) {
            for (at, bit) in [
                (a.light, FrameCellV1::LIGHT_CAPTURE),
                (a.feeding, FrameCellV1::CONTACT_FEED),
                (a.strike, FrameCellV1::STRIKE),
                (a.transfer, FrameCellV1::TRANSFER),
                (a.recycling, FrameCellV1::RECYCLE),
                (a.reinforced, FrameCellV1::REINFORCED),
                (a.toxin_release, FrameCellV1::TOXIN_RELEASE),
                (a.toxin_uptake, FrameCellV1::TOXIN_UPTAKE),
                (a.detoxification, FrameCellV1::DETOXIFICATION),
                (a.alarm, FrameCellV1::ALARM),
                (a.regrown, FrameCellV1::REGROWN),
            ] {
                if recent(at) {
                    flags |= bit;
                }
            }
        }
        if self.tissue.get(&cell.id).is_some_and(|t| t.gap_until > now) {
            flags |= FrameCellV1::OPEN_GAP;
        }
        if recent(cell.birth_tick.get()) {
            flags |= FrameCellV1::NEWBORN;
        }
        if cell.damage_raw > 0 {
            flags |= FrameCellV1::DAMAGED;
        }
        if self.bonds.slots(cell.id).iter().any(Option::is_some) {
            flags |= FrameCellV1::LINKED;
        }
        flags
    }

    /// Builds and validates a protocol v1 Full [`SimFrameV1`] for the current
    /// committed tick.
    ///
    /// * `frame_id` must be non-zero (validated by [`SimFrameV1::validate`]).
    /// * `revision` is caller-supplied gateway/session revision metadata.
    /// * Cells are sorted by `CellId`; bonds by `BondId`; `field_tiles` empty.
    /// * `kind`/`visual_flags`/`phenotype_color_index` are integer presentation
    ///   tags. Kind is a short genome fingerprint, never a species identifier.
    /// * `phenotype_color_index` is the cached derived visual phenotype RGB555
    ///   palette index (see [`crate::phenotype`]); the v1 wire layout is
    ///   unchanged.
    pub fn snapshot_frame(
        &self,
        frame_id: u64,
        world_id: WorldId,
        branch_id: BranchId,
        revision: u64,
    ) -> Result<SimFrameV1, SimError> {
        let mut phenotype_cache = self.lock_phenotype_cache();
        let cells: Vec<FrameCellV1> = self
            .cells
            .iter()
            .map(|cell| FrameCellV1 {
                cell_id: cell.id.raw(),
                render_id: cell.id.raw(),
                x_q16_16: cell.position.x.raw(),
                y_q16_16: cell.position.y.raw(),
                vx_q16_16: cell.velocity.x.raw(),
                vy_q16_16: cell.velocity.y.raw(),
                radius_q16_16: cell.radius.raw(),
                energy_q16_16: cell.energy_raw,
                kind: self
                    .genomes
                    .get_digest(cell.genome)
                    .map_or(0, |digest| u16::from_le_bytes([digest[0], digest[1]])),
                visual_flags: self.activity_flags(cell),
                phenotype_color_index: phenotype_cache
                    .resolve(&self.genomes, cell.genome)
                    .map_or(0, |entry| entry.color_index),
            })
            .collect();
        drop(phenotype_cache);
        let bonds: Vec<FrameBondV1> = self
            .bonds
            .iter()
            .map(|(bond_id, bond)| FrameBondV1 {
                bond_id: bond_id.raw(),
                cell_a_id: bond.cell_a.raw(),
                cell_b_id: bond.cell_b.raw(),
                rest_length_q16_16: bond.rest_length.raw(),
                strain_q16_16: i32::try_from(bond.strain_ticks.saturating_mul(65_536))
                    .unwrap_or(i32::MAX),
                kind: 0,
                visual_flags: 0,
            })
            .collect();
        let mut depths: Vec<u32> = self.cells.iter().map(|cell| cell.birth_depth).collect();
        depths.sort_unstable();
        let median_birth_depth_q16_16 = if depths.is_empty() {
            None
        } else if depths.len() % 2 == 1 {
            Some(i64::from(depths[depths.len() / 2]) * 65_536)
        } else {
            let left = i64::from(depths[depths.len() / 2 - 1]);
            let right = i64::from(depths[depths.len() / 2]);
            Some((left + right) * 32_768)
        };
        let max_birth_depth = depths.last().copied().unwrap_or(0);
        let base_hz = i128::from(self.config.cadence.base_hz.max(1));
        let sim_time_q32_32 = ((i128::from(self.tick.get()) << 32) / base_hz)
            .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
        let summary = FrameSummaryV1 {
            cell_count: u32::try_from(cells.len()).unwrap_or(u32::MAX),
            bond_count: u32::try_from(bonds.len()).unwrap_or(u32::MAX),
            field_tile_count: 0,
            state: SimState::Paused,
            speed_numerator: 1,
            speed_denominator: 1,
            sim_time_q32_32,
            median_birth_depth_q16_16,
            max_birth_depth,
        };
        let frame = SimFrameV1 {
            schema_version: SIM_FRAME_SCHEMA_VERSION_V1,
            frame_id,
            frame_kind: FrameKindV1::Full,
            base_frame_id: None,
            world_id,
            branch_id,
            world_epoch: 0,
            revision,
            tick: self.tick.get(),
            summary,
            cells,
            bonds,
            field_tiles: Vec::new(),
        };
        frame.validate()?;
        Ok(frame)
    }
}

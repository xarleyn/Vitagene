//! Local environment adapter bridging `vitagene-metabolism` to the world.
//!
//! # Mapping (v1)
//!
//! | [`ResourceKind`] | Local pool |
//! | --- | --- |
//! | `N` (Nutrients) | `World` field [`FieldChannel::Nutrients`] at the cell's nearest field cell |
//! | `X` (Toxin) | `World` field [`FieldChannel::Toxins`] at the cell's nearest field cell |
//! | `F` (Fuel) | scheduler-owned local organic fuel grid, indexed by field cell |
//! | `D` (Detritus) | scheduler-owned local detritus grid, indexed by field cell |
//! | `B`, `M` | none (not absorbable / no local pool) |
//!
//! Field matter values are raw Q16.16 quanta (`1q = 65_536 raw`), matching
//! `EnvironmentExchange`'s raw `q` convention directly. Light is supplied as
//! Q16.16 `[0, 1]` sampled from [`FieldChannel::Light`]; it is not matter.

use vitagene_core::Fx;
use vitagene_metabolism::{EnvironmentExchange, ResourceKind};
use vitagene_world::{FieldChannel, World};

/// Maps a continuous world position to the nearest field cell coordinates
/// `(x, y, row_major_index)` clamped into the grid.
pub fn field_cell_coords(world: &World, pos: vitagene_core::Vec2) -> (u32, u32, usize) {
    let (mut x, mut y) = world.world_to_cell(pos).unwrap_or((0, 0));
    let max_x = world.width_cells().saturating_sub(1);
    let max_y = world.height_cells().saturating_sub(1);
    x = x.min(max_x);
    y = y.min(max_y);
    let index = y as usize * world.width_cells() as usize + x as usize;
    (x, y, index)
}

/// Samples local light intensity in Q16.16 raw `[0, 1]` at `pos`.
pub fn sample_local_light_raw(world: &World, pos: vitagene_core::Vec2) -> i32 {
    world
        .sample_field(FieldChannel::Light, pos)
        .raw()
        .clamp(0, 65_536)
}

/// Local environment view used by metabolism for one cell.
///
/// Borrows the world fields and the two scheduler-owned organic grids
/// separately so the caller can also hold a mutable borrow of the cell being
/// metabolized.
pub struct WorldEnv<'a> {
    /// World providing the Nutrients/Toxins fields.
    pub world: &'a mut World,
    /// Local organic fuel (`F`) per field cell in raw Q16.16 q.
    pub organic_fuel: &'a mut [i64],
    /// Local detritus (`D`) per field cell in raw Q16.16 q.
    pub organic_detritus: &'a mut [i64],
    /// Field cell X coordinate of the metabolizing cell.
    pub cell_x: u32,
    /// Field cell Y coordinate of the metabolizing cell.
    pub cell_y: u32,
    /// Local light intensity `I` in Q16.16 raw `[0, 1]`.
    pub light_raw: i32,
}

impl<'a> WorldEnv<'a> {
    /// Creates a local environment view for field cell `(cell_x, cell_y)`.
    pub fn new(
        world: &'a mut World,
        organic_fuel: &'a mut [i64],
        organic_detritus: &'a mut [i64],
        cell_x: u32,
        cell_y: u32,
        light_raw: i32,
    ) -> Self {
        Self {
            world,
            organic_fuel,
            organic_detritus,
            cell_x,
            cell_y,
            light_raw,
        }
    }

    fn index(&self) -> usize {
        self.cell_y as usize * self.world.width_cells() as usize + self.cell_x as usize
    }

    fn field_raw(&self, channel: FieldChannel) -> i64 {
        i64::from(
            self.world
                .get_field(channel, self.cell_x, self.cell_y)
                .raw(),
        )
    }

    fn set_field_raw(&mut self, channel: FieldChannel, raw: i64) {
        let clamped = raw.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        self.world
            .set_field(channel, self.cell_x, self.cell_y, Fx::from_raw(clamped));
    }
}

impl EnvironmentExchange for WorldEnv<'_> {
    fn local_light_raw(&self) -> i32 {
        self.light_raw
    }

    fn local_available(&self, resource: ResourceKind) -> i64 {
        match resource {
            ResourceKind::Nutrients => self.field_raw(FieldChannel::Nutrients),
            ResourceKind::Toxin => self.field_raw(FieldChannel::Toxins),
            ResourceKind::Fuel => self.organic_fuel[self.index()],
            ResourceKind::Detritus => self.organic_detritus[self.index()],
            ResourceKind::Biomass | ResourceKind::Membrane => 0,
        }
    }

    fn local_capacity_raw(&self, resource: ResourceKind) -> i64 {
        match resource {
            ResourceKind::Nutrients | ResourceKind::Toxin => i64::from(i32::MAX),
            ResourceKind::Fuel | ResourceKind::Detritus => i64::MAX,
            ResourceKind::Biomass | ResourceKind::Membrane => 0,
        }
    }

    fn withdraw_local(&mut self, resource: ResourceKind, amount_raw: i64) -> bool {
        if amount_raw < 0 {
            return false;
        }
        match resource {
            ResourceKind::Nutrients => {
                let current = self.field_raw(FieldChannel::Nutrients);
                if current < amount_raw {
                    return false;
                }
                self.set_field_raw(FieldChannel::Nutrients, current - amount_raw);
                true
            }
            ResourceKind::Toxin => {
                let current = self.field_raw(FieldChannel::Toxins);
                if current < amount_raw {
                    return false;
                }
                self.set_field_raw(FieldChannel::Toxins, current - amount_raw);
                true
            }
            ResourceKind::Fuel => {
                let index = self.index();
                let slot = &mut self.organic_fuel[index];
                if *slot < amount_raw {
                    return false;
                }
                *slot -= amount_raw;
                true
            }
            ResourceKind::Detritus => {
                let index = self.index();
                let slot = &mut self.organic_detritus[index];
                if *slot < amount_raw {
                    return false;
                }
                *slot -= amount_raw;
                true
            }
            ResourceKind::Biomass | ResourceKind::Membrane => amount_raw == 0,
        }
    }

    fn deposit_local(&mut self, resource: ResourceKind, amount_raw: i64) {
        if amount_raw <= 0 {
            return;
        }
        // v1 reactions never deposit into local B/M pools; ignore safely.
        match resource {
            ResourceKind::Nutrients => {
                let current = self.field_raw(FieldChannel::Nutrients);
                self.set_field_raw(FieldChannel::Nutrients, current.saturating_add(amount_raw));
            }
            ResourceKind::Toxin => {
                let current = self.field_raw(FieldChannel::Toxins);
                self.set_field_raw(FieldChannel::Toxins, current.saturating_add(amount_raw));
            }
            ResourceKind::Fuel => {
                let index = self.index();
                let slot = &mut self.organic_fuel[index];
                *slot = slot.saturating_add(amount_raw);
            }
            ResourceKind::Detritus => {
                let index = self.index();
                let slot = &mut self.organic_detritus[index];
                *slot = slot.saturating_add(amount_raw);
            }
            ResourceKind::Biomass | ResourceKind::Membrane => {}
        }
    }
}

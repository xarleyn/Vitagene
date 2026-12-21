//! ADR-0063. Translate the existing lattice by one whole base territory.

use super::*;
use vitagene_protocol::snapshot_v2::{
    V2_FIELD_CHANNEL_COUNT, V2_MAX_FIELD_CELLS, largest_section_object,
};
use vitagene_world::{WorldConfigError, min_image_delta};

#[cfg(test)]
#[path = "../../tests/unit/expansion.rs"]
mod tests;

struct Expansion {
    config: SimConfig,
    margin_x: u32,
    margin_y: u32,
}

impl Expansion {
    fn plan(old: &SimConfig, current_side: u8) -> Result<Self, SimError> {
        if current_side != old.territory_side {
            return Err(SimError::Snapshot(
                "Размер исходной территории изменился. Обновите карту.".into(),
            ));
        }
        if !matches!(current_side, 1 | 3 | 5) {
            return Err(SimError::Snapshot(
                "Расширение доступно до размера 7×7.".into(),
            ));
        }
        old.validate()?;
        let margin_x = old.world.width_cells / u32::from(current_side);
        let margin_y = old.world.height_cells / u32::from(current_side);
        let mut config = old.clone();
        config.territory_side += 2;
        let expanded = |length: u32| {
            length
                .checked_mul(u32::from(config.territory_side))
                .ok_or(SimError::Overflow("expanded territory"))
        };
        config.world.width_cells = expanded(margin_x)?;
        config.world.height_cells = expanded(margin_y)?;
        // Check the coordinate extent, spatial index and save format *before*
        // allocating the new grid. Extra signals add two buffers per species.
        config.validate().map_err(|error| match error {
            crate::SimConfigError::World(WorldConfigError::ExtentOverflow) => SimError::Snapshot(
                "Новая карта выходит за пределы мира по физическим координатам.".into(),
            ),
            crate::SimConfigError::World(WorldConfigError::SpatialGridTooLarge) => {
                SimError::Snapshot(
                    "Для новой карты не хватит места в пространственной сетке.".into(),
                )
            }
            other => SimError::Config(other),
        })?;
        let area = config.world.total_cells();
        if area > V2_MAX_FIELD_CELLS {
            return Err(SimError::Snapshot(format!(
                "Для новой карты нужно {area} узлов сетки. Предел сохранения — {V2_MAX_FIELD_CELLS}."
            )));
        }
        let channels = V2_FIELD_CHANNEL_COUNT - 1 + usize::from(config.signaling.channel_count());
        let bytes = crate::host::field_tile_v2_bytes(area as u64, channels as u64);
        largest_section_object(bytes).map_err(|_| {
            SimError::Snapshot(format!(
                "Слои новой карты займут {bytes} байт и превысят предел сохранения полей."
            ))
        })?;
        if old.ruleset.uses_straits() {
            for y in 0..old.world.height_cells {
                for x in 0..old.world.width_cells {
                    if straits_reef(old.world.width_cells, old.world.height_cells, x, y)
                        != straits_reef(
                            config.world.width_cells,
                            config.world.height_cells,
                            x + margin_x,
                            y + margin_y,
                        )
                    {
                        return Err(SimError::Snapshot(
                            "Расширение изменит рифы «Проливов» на прежней территории.".into(),
                        ));
                    }
                }
            }
        }
        Ok(Self {
            config,
            margin_x,
            margin_y,
        })
    }

    fn offset(&self) -> Vec2 {
        // The entire new extent was checked by WorldConfig::validate.
        let size = self.config.world.cell_size;
        Vec2::new(
            size.saturating_mul_int(i64::from(self.margin_x)),
            size.saturating_mul_int(i64::from(self.margin_y)),
        )
    }

    fn copy_center<T: Copy>(&self, old: &[T], new: &mut [T]) -> Result<(), SimError> {
        let width = self.config.world.width_cells as usize;
        let left = self.margin_x as usize;
        let top = self.margin_y as usize;
        let old_width = width - 2 * left;
        let old_height = self.config.world.height_cells as usize - 2 * top;
        if old.len() != old_width * old_height || new.len() != self.config.world.total_cells() {
            return Err(SimError::Invariant("inconsistent expansion grid length"));
        }
        for (src, dst) in old
            .chunks_exact(old_width)
            .zip(new.chunks_exact_mut(width).skip(top))
        {
            dst[left..left + old_width].copy_from_slice(src);
        }
        Ok(())
    }

    fn organic_grid(&self, old: &[i64]) -> Result<Vec<i64>, SimError> {
        let mut grid = Vec::new();
        let area = self.config.world.total_cells();
        grid.try_reserve_exact(area)
            .map_err(|_| SimError::Snapshot("Недостаточно памяти для расширения карты.".into()))?;
        grid.resize(area, 0);
        self.copy_center(old, &mut grid)?;
        Ok(grid)
    }

    fn build_world(&self, old: &World) -> Result<World, SimError> {
        let mut world = World::with_signaling(self.config.world, self.config.signaling)?;
        let src = old.fields();
        let dst = world.fields_mut();
        for channel in FieldChannel::ALL {
            self.copy_center(src.current(channel), dst.current_mut(channel))?;
            self.copy_center(src.next(channel), dst.next_mut(channel))?;
        }
        // Species zero is already stored in FieldChannel::Signal.
        for species in 1..self.config.signaling.channel_count() {
            self.copy_center(src.current_signal(species), dst.current_signal_mut(species))?;
            self.copy_center(src.next_signal(species), dst.next_signal_mut(species))?;
        }
        self.copy_center(old.flow().data(), world.flow_mut().data_mut())?;
        Ok(world)
    }
}

impl Simulation {
    /// Begin a checkpoint-based branch with one empty ring around the old map.
    /// The caller retains the original checkpoint and its replay journal.
    /// The live world is unchanged on any error.
    pub fn expand_ring(&mut self, current_side: u8) -> Result<(), SimError> {
        let plan = Expansion::plan(&self.config, current_side)?;
        let boundary = self.world.boundary();
        if boundary.is_toroidal() {
            let extent = plan.config.world.world_size();
            for (id, bond) in self.bonds.iter() {
                let position = |id| {
                    self.cells
                        .get(id)
                        .map(|c| c.position)
                        .ok_or(SimError::MissingCell(id))
                };
                let a = position(bond.cell_a)?;
                let b = position(bond.cell_b)?;
                // Exact half-extent ties resolve toward the positive axis.
                for (from, to) in [(a, b), (b, a)] {
                    if self.world.min_image_delta(from, to)
                        != min_image_delta(extent, boundary, from, to)
                    {
                        return Err(SimError::Snapshot(format!(
                            "Связь {id} проходит через границу тора. Расширение изменит её направление или длину."
                        )));
                    }
                }
            }
        }
        let offset = plan.offset();
        // The new outer walls lie a full margin beyond the translated map.
        // Canonical old positions (including the closed wall) cannot overflow.
        if self
            .cells
            .iter()
            .map(|cell| cell.position)
            .chain(self.bodies.iter().map(|body| body.pos))
            .any(|position| self.world.normalize_position(position) != position)
        {
            return Err(SimError::Snapshot(
                "Координаты клеток или тел выходят за пределы исходного мира.".into(),
            ));
        }
        let mut world = plan.build_world(&self.world)?;
        for cell in self.cells.iter() {
            world
                .insert_cell(cell.id, cell.position.saturating_add(offset))
                .map_err(WorldError::Spatial)?;
        }
        let fuel = plan.organic_grid(&self.organic_fuel)?;
        let detritus = plan.organic_grid(&self.organic_detritus)?;

        // No fallible work after this point. Keep the existing stores, IDs,
        // RNG streams, ledgers, integration remainders and pending intents.
        for cell in self.cells.iter_mut() {
            cell.position = cell.position.saturating_add(offset);
        }
        for body in &mut self.bodies {
            body.pos = body.pos.saturating_add(offset);
        }
        self.config = plan.config;
        self.world = world;
        self.organic_fuel = fuel;
        self.organic_detritus = detritus;
        self.replay = ReplayLog::new(self.replay.limits());
        self.tick_capture = TickCapture::default();
        self.gas_activity = crate::GasActivity::default();
        self.activity.clear();
        Ok(())
    }
}

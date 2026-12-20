use super::*;
use crate::config::PHOTOOXIDATION_DIVISOR;
use crate::{GasFailure, REACTION_PHOTOOXIDATION};
use vitagene_metabolism::{REACTION_DECOMPOSITION, REACTION_PHOTOSYNTHESIS};

const Q16_ONE_RAW: i64 = Fx::ONE_RAW as i64;

/// One local exchange, checked before the corresponding matter transaction.
/// Only environmental exchanges may take less than the requested amount.
pub(super) struct GasExchange {
    oxygen: Fx,
    carbon_dioxide: Fx,
    amount: i64,
}

impl GasExchange {
    pub(super) fn plan(
        world: &World,
        x: u32,
        y: u32,
        reaction: u8,
        requested: i64,
    ) -> Result<Self, GasFailure> {
        let oxygen = i64::from(world.get_field(FieldChannel::Oxygen, x, y).raw());
        let carbon = i64::from(world.get_field(FieldChannel::CarbonDioxide, x, y).raw());
        let producing = reaction == REACTION_PHOTOSYNTHESIS;
        let (source, target) = if producing {
            (carbon, oxygen)
        } else {
            (oxygen, carbon)
        };
        let minimum = if matches!(reaction, REACTION_DECOMPOSITION | REACTION_PHOTOOXIDATION) {
            1
        } else {
            requested
        };
        let room = i64::from(i32::MAX) - target;
        if room < minimum {
            return Err(GasFailure::GasCapacity);
        }
        if source < minimum {
            return Err(if producing {
                GasFailure::CarbonDioxide
            } else {
                GasFailure::Oxygen
            });
        }
        let amount = requested.min(source).min(room);
        let delta = if producing { amount } else { -amount };
        Ok(Self {
            oxygen: Fx::from_raw((oxygen + delta) as i32),
            carbon_dioxide: Fx::from_raw((carbon - delta) as i32),
            amount,
        })
    }

    pub(super) fn commit(self, world: &mut World, x: u32, y: u32) {
        world.set_field(FieldChannel::Oxygen, x, y, self.oxygen);
        world.set_field(FieldChannel::CarbonDioxide, x, y, self.carbon_dioxide);
    }
}

/// Deterministic gate offset for one `(cell, reaction)` pair in Q16.16.
///
/// Spreads temperature-slowed reaction executions across cells/reactions while
/// keeping the long-run rate monotone in the temperature factor.
pub(super) fn temperature_gate_offset(cell_id: CellId, reaction_id: u8) -> i32 {
    let mixed = cell_id.raw().wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ u64::from(reaction_id).wrapping_mul(0x85EB_CA6B);
    (mixed & 0xFFFF) as i32
}

enum Substrate {
    Detritus { index: usize, in_plume: bool },
    DissolvedToxin(i32),
}

impl Simulation {
    /// Runs deterministic abiotic decomposition (`REACTION_DECOMPOSITION`, id
    /// 7): each field cell's local detritus `D` loses
    /// `floor(D * decomposition_rate_q16 / 1.0)` raw units per environment
    /// step to the local `Nutrients` field. ADR-0034 adds a one-raw-unit
    /// floor and limits the transfer by local gas exchange. ADR-0040 diverts
    /// part of this amount into X inside the seasonal plume. Nothing enters
    /// the cell metabolic queue.
    ///
    /// Matter total is unchanged (`D` -> `N + X`); the chemical
    /// potential drop (`D = 48u/q`, `X = 32u/q`) is recorded in `heat_raw` using
    /// the same global weighted-matter rounding as every other phase
    /// transition, so the exact energy audit closes.
    pub(super) fn abiotic_decomposition_step(&mut self) -> Result<(), SimError> {
        let rate_raw = i64::from(self.config.abiotic.decomposition_rate_q16.raw());
        if rate_raw <= 0 {
            return Ok(());
        }
        let width = self.world.width_cells();
        let height = self.world.height_cells();
        let gas_cycle = self.config.ruleset.uses_gas_cycle();
        let plume = self
            .seasonal_phase()
            .filter(|phase| phase.toxin_center.is_some());

        for y in 0..height {
            for x in 0..width {
                let index = (y as usize)
                    .checked_mul(width as usize)
                    .and_then(|base| base.checked_add(x as usize))
                    .ok_or(SimError::Invariant("detritus grid index"))?;
                let detritus = self
                    .organic_detritus
                    .get(index)
                    .copied()
                    .ok_or(SimError::Invariant("detritus grid index"))?;
                if detritus <= 0 {
                    continue;
                }
                let amount = ((i128::from(detritus) * i128::from(rate_raw))
                    / i128::from(Q16_ONE_RAW)) as i64;
                if amount <= 0 && !gas_cycle {
                    continue;
                }
                let in_plume = plume.is_some_and(|phase| phase.in_plume(&self.config.world, x, y));
                self.mineralize(x, y, Substrate::Detritus { index, in_plume }, amount.max(1))?;
            }
        }

        Ok(())
    }

    /// ADR-0037. Light gates the rate, never the material or energy balance.
    /// The product fits in i64 (positive i32 times at most 65536).
    pub(super) fn photooxidation_step(&mut self) -> Result<(), SimError> {
        if self.world.field_total_raw(FieldChannel::Toxins) == 0 {
            return Ok(());
        }
        for y in 0..self.world.height_cells() {
            for x in 0..self.world.width_cells() {
                let stock = self.world.get_field(FieldChannel::Toxins, x, y).raw();
                if stock <= 0 {
                    continue;
                }
                let light = self.world.get_field(FieldChannel::Light, x, y).raw();
                if light <= 0 {
                    continue;
                }
                let dose = i64::from(stock) * i64::from(light.min(Fx::ONE_RAW))
                    / (Q16_ONE_RAW * PHOTOOXIDATION_DIVISOR);
                self.mineralize(x, y, Substrate::DissolvedToxin(stock), dose.max(1))?;
            }
        }
        Ok(())
    }

    /// Both substrates produce dissolved N. Only the detritus path can run
    /// under the old gas-free profiles and contributes to the legacy ledger.
    fn mineralize(
        &mut self,
        x: u32,
        y: u32,
        source: Substrate,
        requested: i64,
    ) -> Result<(), SimError> {
        let (reaction, resource) = match source {
            Substrate::Detritus { .. } => (REACTION_DECOMPOSITION, ResourceKind::Detritus),
            Substrate::DissolvedToxin(_) => (REACTION_PHOTOOXIDATION, ResourceKind::Toxin),
        };
        let current_n = i64::from(self.world.get_field(FieldChannel::Nutrients, x, y).raw());
        let amount = requested.min(i64::from(i32::MAX) - current_n);
        let gas_cycle = self.config.ruleset.uses_gas_cycle();
        if amount <= 0 {
            if gas_cycle {
                self.gas_activity
                    .record(None, x, y, reaction, 0, Some(GasFailure::Reaction));
            }
            return Ok(());
        }
        let mut exchange = if gas_cycle {
            match GasExchange::plan(&self.world, x, y, reaction, amount) {
                Ok(exchange) => Some(exchange),
                Err(reason) => {
                    self.gas_activity
                        .record(None, x, y, reaction, 0, Some(reason));
                    return Ok(());
                }
            }
        } else {
            None
        };
        let amount = exchange.as_ref().map_or(amount, |gas| gas.amount);
        // Only D -> N changes the organic inventory. Reduce the planned
        // O2 -> CO2 exchange by exactly the part of D retained as organic X.
        let mut released = 0;
        if matches!(source, Substrate::Detritus { in_plume: true, .. }) {
            let stock = self.world.get_field(FieldChannel::Toxins, x, y).raw();
            released = seasons::plume_yield_raw(amount, stock);
            if released > 0 {
                let gas = exchange
                    .as_mut()
                    .ok_or(SimError::Invariant("plume without gas cycle"))?;
                gas.amount -= released;
                gas.oxygen = Fx::from_raw(gas.oxygen.raw() + released as i32);
                gas.carbon_dioxide = Fx::from_raw(gas.carbon_dioxide.raw() - released as i32);
            }
        }
        let mineralized = amount - released;
        let before = self.weighted_matter_sum;
        let after = before - i128::from(amount) * i128::from(resource.potential_u_per_q())
            + i128::from(released) * i128::from(ResourceKind::Toxin.potential_u_per_q());
        let heat = potential_from_weighted_matter(before)
            .checked_sub(potential_from_weighted_matter(after))
            .ok_or(SimError::Overflow("heat"))?;
        if heat < 0 {
            return Err(SimError::Invariant("decomposition heat negative"));
        }
        let heat_after = self
            .heat_raw
            .checked_add(heat)
            .ok_or(SimError::Overflow("heat"))?;

        // All fallible checks precede the first mutation of this site.
        match source {
            Substrate::Detritus { index, .. } => {
                self.counters.decomposition_processed_raw = self
                    .counters
                    .decomposition_processed_raw
                    .checked_add(amount)
                    .ok_or(SimError::Overflow("decomposition ledger"))?;
                self.organic_detritus[index] -= amount;
                if released > 0 {
                    let stock = self.world.get_field(FieldChannel::Toxins, x, y).raw();
                    self.world.set_field(
                        FieldChannel::Toxins,
                        x,
                        y,
                        Fx::from_raw(stock + released as i32),
                    );
                    // This tick's releases are bounded by the checked
                    // cumulative decomposition ledger above.
                    self.gas_activity.seasonal_toxin_raw += released;
                }
            }
            Substrate::DissolvedToxin(stock) => {
                self.world.set_field(
                    FieldChannel::Toxins,
                    x,
                    y,
                    Fx::from_raw(stock - amount as i32),
                );
            }
        }
        self.world.set_field(
            FieldChannel::Nutrients,
            x,
            y,
            Fx::from_raw((current_n + mineralized) as i32),
        );
        self.weighted_matter_sum = after;
        self.heat_raw = heat_after;
        if let Some(exchange) = exchange {
            exchange.commit(&mut self.world, x, y);
            self.gas_activity
                .record(None, x, y, reaction, mineralized, None);
        }
        Ok(())
    }

    /// Applies temperature-driven thermal stress each base tick (ecology
    /// ruleset 2). Damage is read from the local `Temperature` field sample via
    /// [`TemperatureConfig::thermal_damage_raw_per_tick`] and goes through the
    /// shared `REINFORCE`-aware damage pipeline.
    pub(super) fn temperature_stress_phase(
        &mut self,
        cell_cfg: &CellConfig,
        deaths: &mut super::lifecycle::DeathBatch,
        temperature: Option<i32>,
    ) -> Result<(), SimError> {
        let config = self.config.abiotic.temperature;
        let uniform_dose = temperature.map(|t| config.thermal_damage_raw_per_tick(t));
        if uniform_dose == Some(0) || config.thermal_damage_per_span_raw == 0 {
            return Ok(());
        }
        let ids: Vec<CellId> = self.cells.ids().collect();
        for id in ids {
            let Some(position) = self
                .cells
                .get(id)
                .filter(|cell| cell.is_alive())
                .map(|cell| cell.position)
            else {
                continue;
            };
            let dose = uniform_dose.unwrap_or_else(|| {
                let local = self.world.sample_field(FieldChannel::Temperature, position);
                config.thermal_damage_raw_per_tick(local.raw())
            });
            if dose <= 0 {
                continue;
            }
            let (applied, _mitigated) =
                self.apply_mitigated_damage(id, dose, crate::DamageKind::Thermal)?;
            if applied > 0 {
                self.counters.thermal_damage_raw = self
                    .counters
                    .thermal_damage_raw
                    .saturating_add(i64::from(applied));
            }
            let lethal = self.cells.get(id).is_some_and(|cell| {
                cell.membrane_integrity_raw <= 0
                    || cell.damage_raw >= cell_cfg.max_damage_raw.max(1)
            });
            if lethal {
                self.kill_cell_in_batch(id, DeathCause::Environmental, deaths)?;
            }
        }
        Ok(())
    }
}

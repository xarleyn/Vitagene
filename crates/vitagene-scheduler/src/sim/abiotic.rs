use super::*;
use crate::GasFailure;
use vitagene_metabolism::{REACTION_DECOMPOSITION, REACTION_PHOTOSYNTHESIS};

const Q16_ONE_RAW: i64 = Fx::ONE_RAW as i64;

/// One local exchange, checked before the corresponding matter transaction.
/// Only environmental decomposition may take less than the requested amount.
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
        let minimum = if reaction == REACTION_DECOMPOSITION {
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

impl Simulation {
    /// Runs deterministic abiotic decomposition (`REACTION_DECOMPOSITION`, id
    /// 7): each field cell's local detritus `D` loses
    /// `floor(D * decomposition_rate_q16 / 1.0)` raw units per environment
    /// step and the exact same amount is deposited into the local `Nutrients`
    /// field `N`. ADR-0034 adds a one-raw-unit floor and limits the transfer
    /// by the local gas exchange. Nothing enters the cell metabolic queue.
    ///
    /// Matter total is unchanged (`D` -> `N`, `1q -> 1q`); the chemical
    /// potential drop (`D = 48u/q`, `N = 0`) is recorded in `heat_raw` using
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
                let current_n =
                    i64::from(self.world.get_field(FieldChannel::Nutrients, x, y).raw());
                // Keep the field cell within its i32 raw storage without
                // dropping matter: any remainder stays in detritus for a later
                // environment step.
                let headroom = (i64::from(i32::MAX) - current_n).max(0);
                let amount = amount.max(1).min(headroom);
                if amount == 0 {
                    if gas_cycle {
                        self.gas_activity.record(
                            None,
                            x,
                            y,
                            REACTION_DECOMPOSITION,
                            0,
                            Some(GasFailure::Reaction),
                        );
                    }
                    continue;
                }
                let exchange = if gas_cycle {
                    match GasExchange::plan(&self.world, x, y, REACTION_DECOMPOSITION, amount) {
                        Ok(exchange) => Some(exchange),
                        Err(reason) => {
                            self.gas_activity.record(
                                None,
                                x,
                                y,
                                REACTION_DECOMPOSITION,
                                0,
                                Some(reason),
                            );
                            continue;
                        }
                    }
                } else {
                    None
                };
                let amount = exchange.as_ref().map_or(amount, |gas| gas.amount);

                let weighted_before = self.weighted_matter_sum;
                let weighted_after = weighted_before
                    - i128::from(amount) * i128::from(ResourceKind::Detritus.potential_u_per_q());
                let potential_before = potential_from_weighted_matter(weighted_before);
                let potential_after = potential_from_weighted_matter(weighted_after);
                let heat = potential_before
                    .checked_sub(potential_after)
                    .ok_or(SimError::Overflow("heat"))?;
                if heat < 0 {
                    return Err(SimError::Invariant("decomposition heat negative"));
                }
                let heat_after = self
                    .heat_raw
                    .checked_add(heat)
                    .ok_or(SimError::Overflow("heat"))?;
                let processed = self
                    .counters
                    .decomposition_processed_raw
                    .checked_add(amount)
                    .ok_or(SimError::Overflow("decomposition ledger"))?;

                // Every fallible check precedes the first mutation of this site.
                self.organic_detritus[index] = detritus - amount;
                self.world.set_field(
                    FieldChannel::Nutrients,
                    x,
                    y,
                    Fx::from_raw((current_n + amount) as i32),
                );
                self.weighted_matter_sum = weighted_after;
                self.heat_raw = heat_after;
                self.counters.decomposition_processed_raw = processed;
                if let Some(exchange) = exchange {
                    exchange.commit(&mut self.world, x, y);
                    self.gas_activity
                        .record(None, x, y, REACTION_DECOMPOSITION, amount, None);
                }
            }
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

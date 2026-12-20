use super::*;

const Q16_ONE_RAW: i64 = Fx::ONE_RAW as i64;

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
    /// field `N`. Nothing is routed through the cell metabolic queue.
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
        let mut processed_total: i64 = 0;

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
                if amount <= 0 {
                    continue;
                }
                let current_n =
                    i64::from(self.world.get_field(FieldChannel::Nutrients, x, y).raw());
                // Keep the field cell within its i32 raw storage without
                // dropping matter: any remainder stays in detritus for a later
                // environment step.
                let headroom = (i64::from(i32::MAX) - current_n).max(0);
                let amount = amount.min(headroom);
                if amount <= 0 {
                    continue;
                }
                let slot = &mut self.organic_detritus[index];
                *slot = slot
                    .checked_sub(amount)
                    .ok_or(SimError::Overflow("organic detritus"))?;
                self.world.set_field(
                    FieldChannel::Nutrients,
                    x,
                    y,
                    Fx::from_raw((current_n + amount) as i32),
                );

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
                self.weighted_matter_sum = weighted_after;
                self.heat_raw = self
                    .heat_raw
                    .checked_add(heat)
                    .ok_or(SimError::Overflow("heat"))?;
                processed_total = processed_total
                    .checked_add(amount)
                    .ok_or(SimError::Overflow("decomposition ledger"))?;
            }
        }

        if processed_total > 0 {
            self.counters.decomposition_processed_raw = self
                .counters
                .decomposition_processed_raw
                .checked_add(processed_total)
                .ok_or(SimError::Overflow("decomposition ledger"))?;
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

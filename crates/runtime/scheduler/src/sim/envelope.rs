//! Functional phenotype/envelope phase (VIT-87, ADR-0013).
//!
//! Runs on each 10 Hz metabolic tick in canonical `CellId` order:
//! 1. wall maintenance charge or starvation degradation
//!    ([`Simulation::phenotype_maintenance_phase`]);
//! 2. light capture and existing metabolic intents (with wall diffusion
//!    scaling applied to `ABSORB`);
//! 3. wall growth toward the `PHN1` `wall_thickness` target from free `M`
//!    and free energy ([`Simulation::envelope_build_phase`]).
//!
//! All transfers close the exact audit: building moves `M` into implicit
//! `M_env(e)`, degradation moves `M_env(e)` back into cell `D`/local detritus
//! (both 48u/q), and every charged energy amount is added to `heat_raw`.

use super::*;
use vitagene_cell::envelope::Q16_ONE_RAW;
use vitagene_genome::q0_16_to_q16;

/// Active (paid) pigment loci for one cell in Q16.16.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct ActivePigments {
    pub warm_q16: i32,
    pub cool_q16: i32,
    pub dark_q16: i32,
}

impl ActivePigments {
    pub const ZERO: Self = Self {
        warm_q16: 0,
        cool_q16: 0,
        dark_q16: 0,
    };

    pub(super) fn resolve(
        cache: &mut crate::phenotype::PhenotypeCache,
        genomes: &vitagene_genome::GenomeStore,
        genome: GenomeId,
        maintained: bool,
    ) -> Result<ActivePigments, SimError> {
        if !maintained {
            return Ok(ActivePigments::ZERO);
        }
        let entry = cache
            .resolve(genomes, genome)
            .ok_or(SimError::MissingGenome(genome))?;
        let phenotype = entry.phenotype.clamped();
        Ok(ActivePigments {
            warm_q16: q0_16_to_q16(phenotype.pigment_warm),
            cool_q16: q0_16_to_q16(phenotype.pigment_cool),
            dark_q16: q0_16_to_q16(phenotype.pigment_dark),
        })
    }
}

impl Simulation {
    /// Resolves a genome's pigment loci in Q16.16, zeroed when phenotype
    /// maintenance was not paid on the last metabolic tick (ADR-0013 §4/§6).
    pub(super) fn active_pigments_for_genome(
        &self,
        genome: GenomeId,
        maintained: bool,
    ) -> Result<ActivePigments, SimError> {
        ActivePigments::resolve(
            &mut self.lock_phenotype_cache(),
            &self.genomes,
            genome,
            maintained,
        )
    }

    /// Active pigments for a live cell id, or zeros when the cell is absent,
    /// dead, or failed to pay phenotype maintenance this metabolic tick.
    pub(super) fn active_pigments_for_cell(
        &self,
        cell_id: CellId,
    ) -> Result<ActivePigments, SimError> {
        let Some(cell) = self.cells.get(cell_id) else {
            return Ok(ActivePigments::ZERO);
        };
        if !cell.is_alive() {
            return Ok(ActivePigments::ZERO);
        }
        self.active_pigments_for_genome(cell.genome, cell.phenotype_maintained)
    }

    /// Charges wall + pigment maintenance for every live cell and degrades
    /// unpaid walls (ADR-0013 §3.3, §4.1).
    pub(super) fn phenotype_maintenance_phase(&mut self) -> Result<(), SimError> {
        let phenotype = self.config.phenotype;
        let detritus_capacity = self.config.metabolism.max_detritus_raw;
        let cache = self
            .phenotype_cache
            .get_mut()
            .unwrap_or_else(|e| e.into_inner());
        for cell in self.cells.iter_mut() {
            let id = cell.id;
            if !cell.is_alive() {
                continue;
            }
            let energy_before = i64::from(cell.energy_raw);
            let envelope = cell.envelope_q16.clamp(0, Q16_ONE_RAW);
            let integrity = cell.envelope_integrity_q16.clamp(0, Q16_ONE_RAW);
            let genome = cell.genome;
            let position = cell.position;
            let loci = cache
                .resolve(&self.genomes, genome)
                .ok_or(SimError::MissingGenome(genome))?
                .phenotype
                .clamped();
            let warm = q0_16_to_q16(loci.pigment_warm);
            let cool = q0_16_to_q16(loci.pigment_cool);
            let dark = q0_16_to_q16(loci.pigment_dark);
            let envelope_cost = phenotype.envelope_maintenance_cost_raw(envelope);
            let pigment_cost = phenotype.pigment_maintenance_cost_raw(warm, cool, dark);
            let cost = envelope_cost.saturating_add(pigment_cost);
            let payable = cost <= i128::from(i32::MAX) && i128::from(energy_before) >= cost;
            if payable {
                let paid_raw = i64::try_from(cost).unwrap_or(i64::from(i32::MAX));
                let paid_env_raw = i64::try_from(envelope_cost).unwrap_or(0);
                let paid_pig_raw = i64::try_from(pigment_cost).unwrap_or(0);
                let paid_i32 = paid_raw as i32;
                cell.energy_raw = cell.energy_raw.saturating_sub(paid_i32);
                cell.phenotype_maintained = true;
                if paid_raw > 0 {
                    self.careers
                        .phenotype_maintenance(id, paid_env_raw, paid_raw);
                    if paid_env_raw > 0 {
                        self.counters.envelope_maint_paid_raw = self
                            .counters
                            .envelope_maint_paid_raw
                            .saturating_add(paid_env_raw);
                    }
                    if paid_pig_raw > 0 {
                        self.counters.pigment_maint_paid_raw = self
                            .counters
                            .pigment_maint_paid_raw
                            .saturating_add(paid_pig_raw);
                    }
                    self.heat_raw = self
                        .heat_raw
                        .checked_add(paid_raw)
                        .ok_or(SimError::Overflow("heat"))?;
                }
            } else {
                let pos = position;
                let decay = phenotype.envelope_decay_rate_q16.max(0);
                let degraded = envelope.min(decay);
                let integrity_degraded = integrity.min(decay);
                let new_envelope = envelope - degraded;
                let new_integrity = integrity - integrity_degraded;
                let release_m = phenotype.envelope_mass_raw(envelope)
                    - phenotype.envelope_mass_raw(new_envelope);
                let current_d = i64::from(cell.d_raw.max(0));
                let room = (detritus_capacity - current_d).max(0);
                let i32_room = (i64::from(i32::MAX) - current_d).max(0);
                let to_cell = release_m.min(room).min(i32_room);
                let excess = release_m - to_cell;
                cell.phenotype_maintained = false;
                cell.envelope_q16 = new_envelope;
                cell.envelope_integrity_q16 = new_integrity;
                cell.d_raw = (current_d + to_cell) as i32;
                self.counters.envelope_maint_unpaid_ticks =
                    self.counters.envelope_maint_unpaid_ticks.saturating_add(1);
                if pigment_cost > 0 {
                    self.counters.pigment_maint_unpaid_ticks =
                        self.counters.pigment_maint_unpaid_ticks.saturating_add(1);
                }
                self.counters.envelope_thickness_degraded_q16 = self
                    .counters
                    .envelope_thickness_degraded_q16
                    .saturating_add(u64::try_from(degraded).unwrap_or(0));
                if excess > 0 {
                    self.careers.record(id, |c| credit(&mut c.lost_raw, excess));
                    let (_, _, index) = field_cell_coords(&self.world, pos);
                    let slot = self
                        .organic_detritus
                        .get_mut(index)
                        .ok_or(SimError::Invariant("detritus grid index"))?;
                    *slot = slot
                        .checked_add(excess)
                        .ok_or(SimError::Overflow("organic detritus"))?;
                }
            }
        }
        Ok(())
    }

    /// Applies photodamage for each live cell at the current local light
    /// sample (ADR-0013 §4.3). Runs on each metabolic tick; default threshold
    /// `1.0` yields zero damage for normal light ranges.
    pub(super) fn photodamage_phase(&mut self) -> Result<(), SimError> {
        let phenotype = self.config.phenotype;
        // The light sample is clamped to [0, 1] and damage is monotone.
        if phenotype.photo_base_damage_raw(LIGHT_FULL_RAW) == 0 {
            return Ok(());
        }
        let ids: Vec<CellId> = self.cells.ids().collect();
        for id in ids {
            let Some((position, genome, maintained)) = self.cells.get(id).and_then(|cell| {
                cell.is_alive()
                    .then_some((cell.position, cell.genome, cell.phenotype_maintained))
            }) else {
                continue;
            };
            let light_raw = sample_local_light_raw(&self.world, position);
            let base = phenotype.photo_base_damage_raw(light_raw);
            if base <= 0 {
                continue;
            }
            let base = base.clamp(0, i64::from(i32::MAX)) as i32;
            let active = self.active_pigments_for_genome(genome, maintained)?;
            let (applied, _mitigated) = self.apply_damage_chain(
                id,
                base,
                false,
                active.dark_q16,
                active.cool_q16,
                Some(crate::DamageKind::Photo),
            )?;
            if applied > 0 {
                self.counters.photodamage_applied_raw = self
                    .counters
                    .photodamage_applied_raw
                    .saturating_add(i64::from(applied));
            }
        }
        Ok(())
    }

    /// Builds wall thickness toward the genome target using free `M` and
    /// energy for cells whose phenotype maintenance was paid this tick.
    pub(super) fn envelope_build_phase(&mut self) -> Result<(), SimError> {
        let phenotype = self.config.phenotype;
        let mut targets: BTreeMap<GenomeId, i32> = BTreeMap::new();
        for cell in self.cells.iter() {
            if !cell.is_alive() || !cell.phenotype_maintained || targets.contains_key(&cell.genome)
            {
                continue;
            }
            let entry = self
                .cached_phenotype(cell.genome)
                .ok_or(SimError::MissingGenome(cell.genome))?;
            targets.insert(cell.genome, q0_16_to_q16(entry.phenotype.wall_thickness));
        }
        if targets.is_empty() {
            return Ok(());
        }
        for cell in self.cells.iter_mut() {
            let id = cell.id;
            if !cell.is_alive() || !cell.phenotype_maintained {
                continue;
            }
            let target = targets.get(&cell.genome).copied().unwrap_or(0);
            let envelope = cell.envelope_q16.clamp(0, Q16_ONE_RAW);
            if envelope >= target {
                continue;
            }
            let dx_cap = (target - envelope).min(phenotype.envelope_build_rate_q16.max(0));
            if dx_cap <= 0 {
                continue;
            }
            let free_m = i64::from(cell.free_membrane_raw());
            let energy = i64::from(cell.energy_raw);
            let dx_m = phenotype.build_max_dx_for_mass(envelope, dx_cap, free_m);
            let dx_e = phenotype.build_max_dx_for_energy(dx_cap, energy);
            let dx = dx_m.min(dx_e);
            if dx <= 0 {
                continue;
            }
            let cost = phenotype.envelope_build_cost_raw(dx);
            if cost > i128::from(i64::MAX) {
                continue;
            }
            let cost_raw = cost as i64;
            let cost_i32 = i32::try_from(cost_raw).map_err(|_| {
                SimError::Invariant("envelope build cost must fit i32 after energy cap")
            })?;
            let new_envelope = envelope + dx;
            let mass_delta =
                phenotype.envelope_mass_raw(new_envelope) - phenotype.envelope_mass_raw(envelope);
            if mass_delta < 0 || mass_delta > i64::from(cell.free_membrane_raw()) {
                continue;
            }
            let mass_delta_i32 = i32::try_from(mass_delta)
                .map_err(|_| SimError::Invariant("envelope build mass delta must fit i32"))?;
            cell.envelope_q16 = new_envelope;
            cell.m_raw -= mass_delta_i32;
            cell.energy_raw -= cost_i32;
            if cost_raw > 0 {
                self.careers
                    .record(id, |c| credit(&mut c.envelope_raw, cost_raw));
                self.heat_raw = self
                    .heat_raw
                    .checked_add(cost_raw)
                    .ok_or(SimError::Overflow("heat"))?;
                self.counters.envelope_build_energy_spent_raw = self
                    .counters
                    .envelope_build_energy_spent_raw
                    .saturating_add(cost_raw);
            }
        }
        Ok(())
    }

    /// True when VIT-89 pigment/photodamage/combat phenotype config or
    /// counters differ from the neutral legacy baseline. Kept separate from
    /// the VIT-87 extension so wall-only worlds keep their canonical bytes.
    pub(crate) fn phenotype_v2_extension_active(&self) -> bool {
        !self.config.phenotype.pigment_controls_are_default()
            || self.counters.pigment_maint_paid_raw != 0
            || self.counters.pigment_maint_unpaid_ticks != 0
            || self.counters.photodamage_applied_raw != 0
            || self.counters.toxin_damage_applied_raw != 0
            || self.counters.puncture_attempts != 0
            || self.counters.puncture_damage_applied_raw != 0
            || self.counters.digest_damage_applied_raw != 0
    }

    /// True when phenotype config, wall state, or wall counters differ from
    /// the neutral legacy baseline. Used to omit additive hash/snapshot
    /// extensions for default worlds so old canonical bytes/hashes stay exact.
    pub(crate) fn phenotype_extension_active(&self) -> bool {
        !crate::config::phenotype_config_is_default(&self.config)
            || self.counters.envelope_build_energy_spent_raw != 0
            || self.counters.envelope_maint_paid_raw != 0
            || self.counters.envelope_maint_unpaid_ticks != 0
            || self.counters.envelope_thickness_degraded_q16 != 0
            || self.counters.envelope_repair_energy_spent_raw != 0
            || self.phenotype_v2_extension_active()
            || self
                .cells
                .iter()
                .any(|cell| cell.envelope_q16 != 0 || cell.envelope_integrity_q16 != Q16_ONE_RAW)
    }
}

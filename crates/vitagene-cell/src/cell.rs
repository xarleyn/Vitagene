//! Cell state and cell-local lifecycle operations.

use vitagene_core::{BondId, CellId, Fx, GenomeId, Tick, Vec2};

use crate::config::{BOND_SLOTS, CellConfig};
use crate::envelope::{PhenotypeMechanicsConfig, Q16_ONE_RAW, effective_thickness_q16};
use crate::error::CellError;
use crate::lifecycle::{
    DeathCause, DeathOutcome, EnvelopeRepairOutcome, LifecycleState, RepairOutcome,
    ReplicationAdvance, ReplicationCancellation, ReplicationStart,
};
use crate::units::{
    POTENTIAL_B_U_PER_Q, POTENTIAL_D_U_PER_Q, POTENTIAL_F_U_PER_Q, POTENTIAL_M_U_PER_Q,
    POTENTIAL_N_U_PER_Q, POTENTIAL_X_U_PER_Q, potential_from_weighted_matter,
};

/// Deterministic cell state.
///
/// Energy is stored in `energy_raw` as raw Q16.16 (`1u = 256 raw`, `1E = 65_536
/// raw`). Matter pools (`n_raw`, `f_raw`, `b_raw`, `m_raw`, `d_raw`, `x_raw`)
/// are stored as raw Q16.16 `q` units (`1q = 65_536 raw`). Pools are never
/// negative in valid states.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// Stable cell identifier.
    pub id: CellId,
    /// Interned genome handle; cells never own a copy of the genome.
    pub genome: GenomeId,
    /// World position (fixed point).
    pub position: Vec2,
    /// World velocity (fixed point).
    pub velocity: Vec2,
    /// Physical radius in world units (fixed point).
    pub radius: Fx,
    /// Free usable energy (raw Q16.16 energy).
    pub energy_raw: i32,
    /// Nutrients `N` pool (raw Q16.16 matter).
    pub n_raw: i32,
    /// Energy-rich organic `F` pool (raw Q16.16 matter).
    pub f_raw: i32,
    /// Structural biomass `B` pool (raw Q16.16 matter).
    pub b_raw: i32,
    /// Membrane material `M` pool (raw Q16.16 matter).
    pub m_raw: i32,
    /// Detritus `D` pool (raw Q16.16 matter).
    ///
    /// big_research leaves cell-side `D` storage undefined; v1 stores it
    /// uniformly here with a configurable capacity in `vitagene-metabolism`
    /// (default 16q). Reaction 2 can still consume local detritus directly.
    pub d_raw: i32,
    /// Toxin `X` pool (raw Q16.16 matter).
    pub x_raw: i32,
    /// Age in base ticks (cached; callers may advance it with [`Cell::advance_age`]).
    pub age_ticks: u64,
    /// Base tick of birth.
    pub birth_tick: Tick,
    /// Horizontal birth depth (founders are 0).
    pub birth_depth: u32,
    /// Membrane integrity in Q16.16 units (`0..=max`).
    pub membrane_integrity_raw: i32,
    /// Accumulated non-heritable damage in Q16.16 units.
    pub damage_raw: i32,
    /// Built cell-wall/envelope thickness in Q16.16 (`0..=Q`; ADR-0013).
    pub envelope_q16: i32,
    /// Cell-wall/envelope structural integrity in Q16.16 (`0..=Q`; ADR-0013).
    pub envelope_integrity_q16: i32,
    /// Whether phenotype maintenance was paid on the last metabolic tick.
    pub phenotype_maintained: bool,
    /// Light accumulator `a` in Q16.16 `[0, 1]`.
    pub light_accumulator_raw: i32,
    /// Whether the cell is alive (mirrors `!Dead`; maintained by cell methods).
    pub alive: bool,
    /// Replication / division lifecycle state.
    pub lifecycle: LifecycleState,
    /// Deterministic connection slots to other cells.
    pub bond_slots: [Option<BondId>; BOND_SLOTS],
}

impl Cell {
    /// Creates a new active cell at the configured initial energy/mass.
    pub fn new(
        id: CellId,
        genome: GenomeId,
        position: Vec2,
        birth_tick: Tick,
        birth_depth: u32,
        config: &CellConfig,
    ) -> Self {
        Self {
            id,
            genome,
            position,
            velocity: Vec2::ZERO,
            radius: Fx::from_raw(config.default_radius_raw.max(0)),
            energy_raw: config.initial_energy_raw.max(0),
            n_raw: 0,
            f_raw: 0,
            b_raw: config.initial_biomass_raw.max(0),
            m_raw: config.initial_membrane_raw.max(0),
            d_raw: 0,
            x_raw: 0,
            age_ticks: 0,
            birth_tick,
            birth_depth,
            membrane_integrity_raw: config.max_membrane_integrity_raw.max(0),
            damage_raw: 0,
            envelope_q16: 0,
            envelope_integrity_q16: Q16_ONE_RAW,
            phenotype_maintained: false,
            light_accumulator_raw: 0,
            alive: true,
            lifecycle: LifecycleState::Active,
            bond_slots: [None; BOND_SLOTS],
        }
    }

    /// Returns `true` when the cell is alive and not in the `Dead` state.
    pub fn is_alive(&self) -> bool {
        self.alive && !self.lifecycle.is_dead()
    }

    /// Returns `true` if the cell is currently replicating.
    pub fn is_replicating(&self) -> bool {
        self.lifecycle.is_replicating()
    }

    /// Returns `true` if the cell is ready to divide.
    pub fn is_ready_to_divide(&self) -> bool {
        self.lifecycle.is_ready_to_divide()
    }

    /// Marks the cell dead with the given cause (does not release resources;
    /// use `CellStore::kill_cell` for resource return and removal).
    pub fn mark_dead(&mut self, cause: DeathCause) {
        self.alive = false;
        self.lifecycle = LifecycleState::Dead { cause };
    }

    /// Advances cached age by `base_ticks`.
    pub fn advance_age(&mut self, base_ticks: u64) {
        self.age_ticks = self.age_ticks.saturating_add(base_ticks);
    }

    /// Age at `tick` derived from `birth_tick`.
    pub fn age_at(&self, tick: Tick) -> u64 {
        tick.get().saturating_sub(self.birth_tick.get())
    }

    /// Reserved biomass raw amount while replicating or ready; otherwise 0.
    pub fn reserved_b_raw(&self) -> i32 {
        self.lifecycle.reserved_b_raw()
    }

    /// Reserved membrane raw amount while replicating or ready; otherwise 0.
    pub fn reserved_m_raw(&self) -> i32 {
        self.lifecycle.reserved_m_raw()
    }

    /// Free (unreserved) biomass raw amount.
    pub fn free_biomass_raw(&self) -> i32 {
        self.b_raw.saturating_sub(self.reserved_b_raw()).max(0)
    }

    /// Free (unreserved) membrane raw amount.
    pub fn free_membrane_raw(&self) -> i32 {
        self.m_raw.saturating_sub(self.reserved_m_raw()).max(0)
    }

    /// Total matter held by the explicit cell pools (raw Q16.16 `q`),
    /// counting reserved pools exactly once because reserves stay in `b_raw`
    /// and `m_raw`.
    pub fn explicit_matter_raw(&self) -> i64 {
        self.n_raw as i64
            + self.f_raw as i64
            + self.b_raw as i64
            + self.m_raw as i64
            + self.d_raw as i64
            + self.x_raw as i64
    }

    /// Implicit wall mass `M_env(e)` in raw Q16.16 `q` for `phenotype`.
    pub fn envelope_mass_raw(&self, phenotype: &PhenotypeMechanicsConfig) -> i64 {
        phenotype.envelope_mass_raw(self.envelope_q16)
    }

    /// Total matter held by the cell including the built wall mass `M_env(e)`
    /// exactly once (raw Q16.16 `q`).
    pub fn total_matter_raw_with(&self, phenotype: &PhenotypeMechanicsConfig) -> i64 {
        self.explicit_matter_raw()
            .saturating_add(self.envelope_mass_raw(phenotype))
    }

    /// Total matter held by the cell in raw Q16.16 `q`, including wall mass
    /// under the default phenotype mechanics configuration.
    ///
    /// Callers with a custom [`PhenotypeMechanicsConfig`] must use
    /// [`Cell::total_matter_raw_with`] so the wall mass uses the configured
    /// `envelope_full_mass_q_raw`.
    pub fn total_matter_raw(&self) -> i64 {
        self.total_matter_raw_with(&PhenotypeMechanicsConfig::default())
    }

    /// Effective wall thickness `x_eff = floor(e * q_env / Q)` used by
    /// protection and diffusion penalties.
    pub fn effective_envelope_q16(&self) -> i32 {
        effective_thickness_q16(self.envelope_q16, self.envelope_integrity_q16)
    }

    /// Restores wall integrity first and then cell damage using the combined
    /// energy cost (ADR-0013 §3.6). Validation is atomic.
    ///
    /// For legacy cells (`q_env = Q`, `damage_raw` reduced integrity by the
    /// same amount), restoring cell damage adds it back to
    /// `membrane_integrity_raw` via `saturating_add`, matching the existing
    /// `Cell::repair` contract exactly.
    pub fn repair_with_envelope(
        &mut self,
        envelope_repaired_raw: i32,
        cell_repaired_raw: i32,
        energy_cost_raw: i32,
    ) -> Result<EnvelopeRepairOutcome, CellError> {
        if !self.is_alive() {
            return Err(CellError::CellDead(self.id));
        }
        if envelope_repaired_raw < 0 {
            return Err(CellError::InvalidAmount(envelope_repaired_raw));
        }
        if cell_repaired_raw < 0 {
            return Err(CellError::InvalidAmount(cell_repaired_raw));
        }
        if energy_cost_raw < 0 {
            return Err(CellError::InvalidEnergyCost(energy_cost_raw));
        }
        if envelope_repaired_raw == 0 && cell_repaired_raw == 0 {
            return Ok(EnvelopeRepairOutcome {
                envelope_repaired_raw: 0,
                cell_repaired_raw: 0,
                energy_paid_raw: 0,
            });
        }
        let integrity = self.envelope_integrity_q16.clamp(0, Q16_ONE_RAW);
        if envelope_repaired_raw > Q16_ONE_RAW - integrity {
            return Err(CellError::InvalidAmount(envelope_repaired_raw));
        }
        if cell_repaired_raw > self.damage_raw.max(0) {
            return Err(CellError::InvalidAmount(cell_repaired_raw));
        }
        if self.energy_raw < energy_cost_raw {
            return Err(CellError::InsufficientEnergy {
                required_raw: i64::from(energy_cost_raw),
                available_raw: i64::from(self.energy_raw),
            });
        }
        self.energy_raw -= energy_cost_raw;
        self.envelope_integrity_q16 = integrity + envelope_repaired_raw;
        self.damage_raw -= cell_repaired_raw;
        self.membrane_integrity_raw = self
            .membrane_integrity_raw
            .saturating_add(cell_repaired_raw);
        Ok(EnvelopeRepairOutcome {
            envelope_repaired_raw,
            cell_repaired_raw,
            energy_paid_raw: energy_cost_raw,
        })
    }

    /// Structural mass (`B + M`) in raw Q16.16 `q` units.
    pub fn structural_mass_raw(&self) -> i64 {
        self.b_raw as i64 + self.m_raw as i64
    }

    /// Charges one base tick of maintenance from free energy.
    ///
    /// Returns the amount charged, or `InsufficientEnergy` without changing
    /// the cell when the cell cannot pay.
    pub fn charge_maintenance(&mut self, config: &CellConfig) -> Result<i32, CellError> {
        if !self.is_alive() {
            return Err(CellError::CellDead(self.id));
        }
        let cost = config.maintenance_cost_raw.max(0);
        if self.energy_raw < cost {
            return Err(CellError::InsufficientEnergy {
                required_raw: cost as i64,
                available_raw: self.energy_raw as i64,
            });
        }
        self.energy_raw -= cost;
        Ok(cost)
    }

    /// Starts genome replication, charging `64u + L*u` immediately and
    /// reserving `8q` biomass and `4q` membrane for the daughter.
    ///
    /// Validation is atomic: on error no energy is spent and the lifecycle is
    /// unchanged. Reserves stay inside `b_raw`/`m_raw` (counted once) and are
    /// represented by the `reserved_*` fields of [`LifecycleState`].
    pub fn start_replication(
        &mut self,
        tick: Tick,
        genome_len_instructions: u32,
        config: &CellConfig,
    ) -> Result<ReplicationStart, CellError> {
        if !self.is_alive() {
            return Err(CellError::CellDead(self.id));
        }
        if !matches!(self.lifecycle, LifecycleState::Active) {
            return Err(CellError::InvalidLifecycle(
                "start_replication requires Active state",
            ));
        }
        let min_len = config.replication_min_instructions;
        let max_len = config.replication_max_instructions;
        if genome_len_instructions < min_len || genome_len_instructions > max_len {
            return Err(CellError::InvalidGenomeLength {
                instructions: genome_len_instructions,
                min: min_len,
                max: max_len,
            });
        }

        let reserve_b = config.replication_reserve_biomass_raw.max(0);
        let reserve_m = config.replication_reserve_membrane_raw.max(0);
        let need_b = (config.replication_min_biomass_raw.max(0) as i64).max(reserve_b as i64);
        let need_m = (config.replication_min_membrane_raw.max(0) as i64).max(reserve_m as i64);
        if (self.b_raw as i64) < need_b {
            return Err(CellError::InsufficientBiomass {
                required_raw: need_b,
                available_raw: self.b_raw as i64,
            });
        }
        if (self.m_raw as i64) < need_m {
            return Err(CellError::InsufficientMembrane {
                required_raw: need_m,
                available_raw: self.m_raw as i64,
            });
        }

        let required_energy = config.replication_required_energy_raw(genome_len_instructions);
        if (self.energy_raw as i64) < required_energy {
            return Err(CellError::InsufficientEnergy {
                required_raw: required_energy,
                available_raw: self.energy_raw as i64,
            });
        }
        let copy_cost = config.replication_copy_cost_raw(genome_len_instructions);
        if copy_cost > self.energy_raw as i64 {
            return Err(CellError::InsufficientEnergy {
                required_raw: copy_cost,
                available_raw: self.energy_raw as i64,
            });
        }
        let duration_ticks = config.replication_duration_ticks(genome_len_instructions);

        self.energy_raw -= copy_cost as i32;
        self.lifecycle = LifecycleState::Replicating {
            started_tick: tick,
            genome_len_instructions,
            duration_ticks,
            elapsed_ticks: 0,
            reserved_b_raw: reserve_b,
            reserved_m_raw: reserve_m,
        };
        Ok(ReplicationStart {
            started_tick: tick,
            genome_len_instructions,
            duration_ticks,
            copy_cost_raw: copy_cost,
            reserved_b_raw: reserve_b,
            reserved_m_raw: reserve_m,
        })
    }

    /// Advances the replication/division state machine to `tick`.
    ///
    /// Copy progress is derived deterministically from `tick - started_tick`,
    /// so missed intermediate calls do not slow the copy. On completion the
    /// state becomes `ReadyToDivide` with `expires_tick = ready_tick + timeout`.
    /// When `tick >= expires_tick`, reserves are released in place (the cell
    /// returns to `Active`; copying energy is not refunded) and `TimedOut` is
    /// returned.
    pub fn advance_replication(
        &mut self,
        tick: Tick,
        config: &CellConfig,
    ) -> Result<ReplicationAdvance, CellError> {
        if !self.is_alive() {
            return Err(CellError::CellDead(self.id));
        }
        match self.lifecycle.clone() {
            LifecycleState::Active => Ok(ReplicationAdvance::NotReplicating),
            LifecycleState::Dead { .. } => Err(CellError::CellDead(self.id)),
            LifecycleState::Replicating {
                started_tick,
                genome_len_instructions,
                duration_ticks,
                elapsed_ticks: _,
                reserved_b_raw,
                reserved_m_raw,
            } => {
                let elapsed_total = tick.get().saturating_sub(started_tick.get());
                if elapsed_total < u64::from(duration_ticks) {
                    let elapsed_ticks = elapsed_total.min(u64::from(u32::MAX)) as u32;
                    self.lifecycle = LifecycleState::Replicating {
                        started_tick,
                        genome_len_instructions,
                        duration_ticks,
                        elapsed_ticks,
                        reserved_b_raw,
                        reserved_m_raw,
                    };
                    return Ok(ReplicationAdvance::InProgress {
                        elapsed_ticks,
                        duration_ticks,
                    });
                }

                let ready_raw = started_tick.get().saturating_add(u64::from(duration_ticks));
                let expires_raw = ready_raw.saturating_add(config.replication_timeout_ticks);
                let ready_tick = Tick::new(ready_raw);
                let expires_tick = Tick::new(expires_raw);
                if tick >= expires_tick {
                    self.lifecycle = LifecycleState::Active;
                    return Ok(ReplicationAdvance::TimedOut {
                        released_b_raw: reserved_b_raw,
                        released_m_raw: reserved_m_raw,
                    });
                }
                self.lifecycle = LifecycleState::ReadyToDivide {
                    started_tick,
                    ready_tick,
                    expires_tick,
                    genome_len_instructions,
                    duration_ticks,
                    reserved_b_raw,
                    reserved_m_raw,
                };
                Ok(ReplicationAdvance::Ready {
                    ready_tick,
                    expires_tick,
                })
            }
            LifecycleState::ReadyToDivide {
                ready_tick,
                expires_tick,
                reserved_b_raw,
                reserved_m_raw,
                ..
            } => {
                if tick >= expires_tick {
                    self.lifecycle = LifecycleState::Active;
                    Ok(ReplicationAdvance::TimedOut {
                        released_b_raw: reserved_b_raw,
                        released_m_raw: reserved_m_raw,
                    })
                } else {
                    Ok(ReplicationAdvance::Ready {
                        ready_tick,
                        expires_tick,
                    })
                }
            }
        }
    }

    /// Cancels an in-progress replication or a ready reservation.
    ///
    /// Reserves are released in place; already spent copying energy is not
    /// refunded.
    pub fn cancel_replication(&mut self) -> Result<ReplicationCancellation, CellError> {
        if !self.is_alive() {
            return Err(CellError::CellDead(self.id));
        }
        match self.lifecycle.clone() {
            LifecycleState::Active => Err(CellError::NotReplicating),
            LifecycleState::Dead { .. } => Err(CellError::CellDead(self.id)),
            LifecycleState::Replicating {
                reserved_b_raw,
                reserved_m_raw,
                ..
            }
            | LifecycleState::ReadyToDivide {
                reserved_b_raw,
                reserved_m_raw,
                ..
            } => {
                self.lifecycle = LifecycleState::Active;
                Ok(ReplicationCancellation {
                    released_b_raw: reserved_b_raw,
                    released_m_raw: reserved_m_raw,
                    energy_refunded_raw: 0,
                })
            }
        }
    }

    /// Applies physical damage, lowering membrane integrity and accumulating
    /// damage. Damage is not mutation and is never inherited by daughters.
    ///
    /// Returns the amount of damage actually applied (bounded by remaining
    /// integrity).
    pub fn apply_damage(&mut self, amount_raw: i32) -> Result<i32, CellError> {
        if !self.is_alive() {
            return Err(CellError::CellDead(self.id));
        }
        if amount_raw <= 0 {
            return Err(CellError::InvalidAmount(amount_raw));
        }
        let actual = amount_raw.min(self.membrane_integrity_raw.max(0));
        self.membrane_integrity_raw -= actual;
        self.damage_raw = self.damage_raw.saturating_add(actual);
        Ok(actual)
    }

    /// Repairs accumulated damage using the supplied energy cost.
    ///
    /// If there is no damage, no energy is charged and `repaired_raw == 0` is
    /// returned. The full `energy_cost_raw` is charged whenever any damage is
    /// repaired. Repairing does not modify the genome (no mutation logic here).
    pub fn repair(
        &mut self,
        amount_raw: i32,
        energy_cost_raw: i32,
    ) -> Result<RepairOutcome, CellError> {
        if !self.is_alive() {
            return Err(CellError::CellDead(self.id));
        }
        if amount_raw <= 0 {
            return Err(CellError::InvalidAmount(amount_raw));
        }
        if energy_cost_raw < 0 {
            return Err(CellError::InvalidEnergyCost(energy_cost_raw));
        }
        let actual = amount_raw.min(self.damage_raw.max(0));
        if actual == 0 {
            return Ok(RepairOutcome {
                repaired_raw: 0,
                energy_paid_raw: 0,
            });
        }
        if self.energy_raw < energy_cost_raw {
            return Err(CellError::InsufficientEnergy {
                required_raw: energy_cost_raw as i64,
                available_raw: self.energy_raw as i64,
            });
        }
        self.energy_raw -= energy_cost_raw;
        self.damage_raw -= actual;
        self.membrane_integrity_raw = self.membrane_integrity_raw.saturating_add(actual);
        Ok(RepairOutcome {
            repaired_raw: actual,
            energy_paid_raw: energy_cost_raw,
        })
    }

    /// Computes the death outcome and resource return without mutating the cell.
    ///
    /// Reserves are already part of `b_raw`/`m_raw` and are therefore included
    /// once. Built wall mass `M_env(e)` is returned to detritus with the same
    /// `48u/q` potential (ADR-0013 §3.1/§7). Return rules (ADR-0009):
    /// `B, M, M_env(e), F, D -> detritus`; `F` additionally loses `16u` potential
    /// per full q as heat; `N -> nutrient field`; `X -> toxin field`; remaining
    /// free energy `E -> heat`.
    pub fn preview_death(&self, cause: DeathCause) -> Result<DeathOutcome, CellError> {
        self.preview_death_with_config(cause, &PhenotypeMechanicsConfig::default())
    }

    /// Computes the death outcome with an explicit phenotype mechanics config
    /// so implicit wall mass uses the configured `envelope_full_mass_q_raw`.
    /// Energy is for the isolated cell. The scheduler accounts for the
    /// fractional potential of the surrounding world when committing a death.
    pub fn preview_death_with_config(
        &self,
        cause: DeathCause,
        phenotype: &PhenotypeMechanicsConfig,
    ) -> Result<DeathOutcome, CellError> {
        if !self.is_alive() {
            return Err(CellError::CellDead(self.id));
        }
        let n = i64::from(self.n_raw.max(0));
        let f = i64::from(self.f_raw.max(0));
        let b = i64::from(self.b_raw.max(0));
        let m = i64::from(self.m_raw.max(0));
        let wall = self.envelope_mass_raw(phenotype);
        let d = i64::from(self.d_raw.max(0));
        let x = i64::from(self.x_raw.max(0));
        let energy = i64::from(self.energy_raw.max(0));

        let matter_in_raw = wall
            .checked_add(n + f + b + m + d + x)
            .ok_or(CellError::InvalidLifecycle("death matter exceeds i64"))?;
        let to_detritus_q = b + m + wall + f + d;
        let matter_out_raw = to_detritus_q + n + x;

        let weight = |raw: i64, rate: i64| i128::from(raw) * i128::from(rate);
        let unchanged = weight(n, POTENTIAL_N_U_PER_Q) + weight(x, POTENTIAL_X_U_PER_Q);
        let potential_in = potential_from_weighted_matter(
            unchanged
                + weight(f, POTENTIAL_F_U_PER_Q)
                + weight(b, POTENTIAL_B_U_PER_Q)
                + weight(m + wall, POTENTIAL_M_U_PER_Q)
                + weight(d, POTENTIAL_D_U_PER_Q),
        );
        let potential_out =
            potential_from_weighted_matter(unchanged + weight(to_detritus_q, POTENTIAL_D_U_PER_Q));
        let energy_in_raw = energy + potential_in;
        let heat_raw = energy_in_raw - potential_out;
        let energy_out_raw = potential_out + heat_raw;

        Ok(DeathOutcome {
            cell_id: self.id,
            cause,
            to_detritus_q,
            to_field_nutrients_q: n,
            to_field_toxin_q: x,
            heat_raw,
            matter_in_raw,
            matter_out_raw,
            energy_in_raw,
            energy_out_raw,
        })
    }

    /// Returns the bond occupying `slot`, if any.
    pub fn bond_at(&self, slot: usize) -> Option<BondId> {
        self.bond_slots.get(slot).copied().flatten()
    }

    /// Occupies an empty bond slot with `bond`. Returns `false` if the slot is
    /// out of range or already occupied.
    pub fn attach_bond(&mut self, slot: usize, bond: BondId) -> bool {
        match self.bond_slots.get_mut(slot) {
            Some(entry) if entry.is_none() => {
                *entry = Some(bond);
                true
            }
            _ => false,
        }
    }

    /// Clears a bond slot, returning the previous bond id if present.
    pub fn detach_bond(&mut self, slot: usize) -> Option<BondId> {
        self.bond_slots.get_mut(slot).and_then(Option::take)
    }

    /// Number of occupied bond slots.
    pub fn bond_count(&self) -> usize {
        self.bond_slots.iter().filter(|slot| slot.is_some()).count()
    }
}

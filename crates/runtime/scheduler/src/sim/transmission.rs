//! Bond-mediated neural-like transmission v1 scheduler integration (VIT-114).
//!
//! When `SimConfig::transmission.enabled` is false (the legacy default) none
//! of the functions below mutate state or counters, so existing hashes,
//! snapshots and behavior are unchanged. When enabled:
//!
//! * `EMIT` on the configured channel injects signed impulses into every
//!   incident bond junction's deterministic delay ring (payload =
//!   `strength * junction.weight`, excitatory positive / inhibitory negative);
//! * every base tick the transmission phase charges per-side junction
//!   maintenance, drains due impulses in canonical `(BondId, direction)`
//!   order, accumulates directional potential with clamping, checks the
//!   junction threshold for firing, applies bounded activity-dependent
//!   plasticity (charging its own energy/heat cost) and decays potential;
//! * `RECEIVE` on the configured receiving slot reads the receiving cell's
//!   aggregated incoming junction potential (through the VIT-108 receptor
//!   route validated in `TransmissionConfig::validate`);
//! * all energy is deducted from cells through `spend_action_energy`, which
//!   credits the exact same raw amount to `heat_raw`, so the conservation
//!   audit stays closed.

use super::*;
use crate::capture::{
    CapturedTransmission, CapturedTransmissionFire, CapturedTransmissionPlasticity,
};
use vitagene_physics::Bond;
use vitagene_signaling::{JunctionState, q16_decay_raw, q16_mul_raw};

impl Simulation {
    /// True when additive transmission config/state/counters must be hashed,
    /// snapshotted or shown in the additive scheduler extension.
    pub(crate) fn transmission_extension_active(&self) -> bool {
        !self.config.transmission.is_default()
            || !self.transmission_junctions.is_empty()
            || self.counters.transmission_emits != 0
            || self.counters.transmission_impulses_queued != 0
            || self.counters.transmission_impulses_delivered != 0
            || self.counters.transmission_impulses_dropped != 0
            || self.counters.transmission_fires != 0
            || self.counters.transmission_plasticity_updates != 0
            || self.counters.transmission_plasticity_strengthened != 0
            || self.counters.transmission_plasticity_weakened != 0
            || self.counters.transmission_rejections != 0
            || self.counters.transmission_energy_spent_raw != 0
            || self.counters.transmission_maintenance_charged != 0
            || self.counters.transmission_maintenance_energy_spent_raw != 0
            || self.counters.transmission_plasticity_energy_spent_raw != 0
    }

    /// Per-cell aggregate incoming junction potential in canonical `CellId`
    /// order (O(bonds)); used to build VM `RECEIVE` inputs.
    pub(crate) fn transmission_potentials(&self) -> BTreeMap<CellId, i32> {
        if self.transmission_junctions.is_empty() {
            return BTreeMap::new();
        }
        let mut totals: BTreeMap<CellId, i64> = BTreeMap::new();
        for junction in self.transmission_junctions.values() {
            let Some(bond) = self.bonds.get(junction.bond_id) else {
                continue;
            };
            *totals.entry(bond.cell_a).or_insert(0) += i64::from(junction.b_to_a.potential_raw);
            *totals.entry(bond.cell_b).or_insert(0) += i64::from(junction.a_to_b.potential_raw);
        }
        let cap = i64::from(self.config.transmission.potential_cap.raw()).max(0);
        totals
            .into_iter()
            .map(|(id, total)| (id, total.clamp(-cap, cap) as i32))
            .collect()
    }

    /// Aggregated postsynaptic potential at one cell from its incident bonds
    /// (O(MAX_BOND_SLOTS)); cells without junctions read zero.
    pub fn transmission_potential_raw(&self, cell_id: CellId) -> i32 {
        let Some(cell) = self.cells.get(cell_id) else {
            return 0;
        };
        let mut total = 0i64;
        for slot in &cell.bond_slots {
            let Some(bond_id) = slot else {
                continue;
            };
            let Some(bond) = self.bonds.get(*bond_id) else {
                continue;
            };
            let Some(junction) = self.transmission_junctions.get(bond_id) else {
                continue;
            };
            let part = if cell_id == bond.cell_a {
                junction.b_to_a.potential_raw
            } else if cell_id == bond.cell_b {
                junction.a_to_b.potential_raw
            } else {
                0
            };
            total = total.saturating_add(i64::from(part));
        }
        let cap = i64::from(self.config.transmission.potential_cap.raw()).max(0);
        total.clamp(-cap, cap) as i32
    }

    /// Junction state for one bond, if transmission state exists.
    pub fn transmission_junction(&self, bond_id: BondId) -> Option<&JunctionState> {
        self.transmission_junctions.get(&bond_id)
    }

    /// Number of active bond junctions tracked by transmission.
    pub fn transmission_junction_count(&self) -> usize {
        self.transmission_junctions.len()
    }

    /// Receptor input tuple for one cell when transmission is enabled.
    pub(super) fn transmission_receive_input(&self, cell_id: CellId) -> Option<(u8, i32)> {
        self.config.transmission.enabled.then(|| {
            (
                self.config.transmission.receive_slot,
                self.transmission_potential_raw(cell_id),
            )
        })
    }

    /// Ensures a freshly formed bond has a default junction when enabled.
    pub(super) fn ensure_transmission_junction(&mut self, bond_id: BondId) {
        if self.config.transmission.enabled {
            let config = self.config.transmission;
            self.transmission_junctions
                .entry(bond_id)
                .or_insert_with(|| JunctionState::new(bond_id, &config));
        }
    }

    pub(super) fn reject_transmission(&mut self) {
        self.counters.transmission_rejections =
            self.counters.transmission_rejections.saturating_add(1);
        self.reject_mechanical_action();
    }

    fn sync_transmission_junctions(&mut self) {
        let config = self.config.transmission;
        let bond_ids: Vec<BondId> = self.bonds.iter().map(|(id, _)| id).collect();
        let existing: BTreeSet<BondId> = bond_ids.iter().copied().collect();
        self.transmission_junctions
            .retain(|bond_id, _| existing.contains(bond_id));
        for bond_id in bond_ids {
            self.transmission_junctions
                .entry(bond_id)
                .or_insert_with(|| JunctionState::new(bond_id, &config));
        }
    }

    /// Resolves an `EMIT` intent routed to the configured neural channel:
    /// injects impulses into every incident bond junction with an atomic
    /// per-bond transmission energy cost (credited to heat).
    pub(super) fn handle_transmission_emit(
        &mut self,
        cell_id: CellId,
        strength: i32,
    ) -> Result<(), SimError> {
        let config = self.config.transmission;
        if strength <= 0 || !self.cell_is_live(cell_id) {
            self.reject_transmission();
            return Ok(());
        }
        let max_strength = config.max_impulse_strength.raw().max(0);
        let clamped = strength.min(max_strength);
        if clamped <= 0 {
            self.reject_transmission();
            return Ok(());
        }
        let mut incident: Vec<(BondId, CellId, bool)> = Vec::new();
        {
            let Some(cell) = self.cells.get(cell_id) else {
                self.reject_transmission();
                return Ok(());
            };
            for slot in &cell.bond_slots {
                let Some(bond_id) = slot else {
                    continue;
                };
                let Some(bond) = self.bonds.get(*bond_id) else {
                    continue;
                };
                let Some(other) = bond.other(cell_id) else {
                    continue;
                };
                if !self.cell_is_live(other) {
                    continue;
                }
                incident.push((*bond_id, other, bond.cell_a == cell_id));
            }
        }
        incident.sort_unstable_by_key(|(bond_id, _, _)| bond_id.raw());
        if incident.is_empty() {
            self.reject_transmission();
            return Ok(());
        }
        let cost = config
            .transmit_cost_raw
            .saturating_mul(incident.len() as i64);
        if !self.spend_action_energy(cell_id, cost)? {
            self.reject_transmission();
            return Ok(());
        }
        let tick = self.tick.get();
        for (bond_id, target, source_is_a) in incident {
            let (pushed, due_tick, amplitude_raw) =
                {
                    let junction = self
                        .transmission_junctions
                        .entry(bond_id)
                        .or_insert_with(|| JunctionState::new(bond_id, &config));
                    let due_tick = tick.saturating_add(u64::from(junction.delay_ticks));
                    let amplitude_raw = q16_mul_raw(clamped, junction.weight_raw);
                    let pushed = junction.outgoing_from(source_is_a).pending.push(
                        vitagene_signaling::Impulse {
                            due_tick,
                            amplitude_raw,
                        },
                    );
                    (pushed, due_tick, amplitude_raw)
                };
            if pushed {
                self.counters.transmission_impulses_queued =
                    self.counters.transmission_impulses_queued.saturating_add(1);
            } else {
                self.counters.transmission_impulses_dropped = self
                    .counters
                    .transmission_impulses_dropped
                    .saturating_add(1);
            }
            self.tick_capture.transmissions.push(CapturedTransmission {
                tick,
                source_cell: cell_id,
                target_cell: target,
                bond_id: bond_id.raw(),
                due_tick,
                amplitude_raw,
            });
        }
        self.counters.transmission_emits = self.counters.transmission_emits.saturating_add(1);
        self.counters.emits = self.counters.emits.saturating_add(1);
        self.careers.record(cell_id, |c| {
            credit(&mut c.signals, 1);
            credit(&mut c.actions_raw, cost)
        });
        self.counters.transmission_energy_spent_raw = self
            .counters
            .transmission_energy_spent_raw
            .saturating_add(cost);
        self.counters.emit_energy_spent_raw =
            self.counters.emit_energy_spent_raw.saturating_add(cost);
        Ok(())
    }

    fn process_junction(
        &mut self,
        bond: Bond,
        junction: &mut JunctionState,
    ) -> Result<(), SimError> {
        let config = self.config.transmission;
        let tick = self.tick.get();
        let cap = i64::from(config.potential_cap.raw()).max(0);
        for source_is_a in [true, false] {
            let target = if source_is_a {
                bond.cell_b
            } else {
                bond.cell_a
            };
            if !self.cell_is_live(target) {
                continue;
            }
            loop {
                let due = {
                    let direction = junction.outgoing_from(source_is_a);
                    match direction.pending.front() {
                        Some(impulse) if impulse.due_tick <= tick => direction.pending.pop_front(),
                        _ => None,
                    }
                };
                let Some(impulse) = due else {
                    break;
                };
                let threshold = junction.threshold_raw;
                let (potential_before_fire, potential_after, fired) = {
                    let direction = junction.outgoing_from(source_is_a);
                    let combined =
                        i64::from(direction.potential_raw) + i64::from(impulse.amplitude_raw);
                    let mut updated = combined.clamp(-cap, cap) as i32;
                    let before_fire = updated;
                    let fired = updated >= threshold;
                    if fired {
                        updated =
                            (i64::from(updated) - i64::from(threshold)).clamp(-cap, cap) as i32;
                    }
                    direction.potential_raw = updated;
                    (before_fire, updated, fired)
                };
                self.counters.transmission_impulses_delivered = self
                    .counters
                    .transmission_impulses_delivered
                    .saturating_add(1);
                if fired {
                    self.counters.transmission_fires =
                        self.counters.transmission_fires.saturating_add(1);
                    self.tick_capture
                        .transmission_fires
                        .push(CapturedTransmissionFire {
                            tick,
                            cell_id: target,
                            bond_id: bond.bond_id.raw(),
                            potential_before_raw: potential_before_fire,
                            threshold_raw: threshold,
                            potential_after_raw: potential_after,
                        });
                }
                if let Some((new_weight, strengthened)) = junction.plastic_weight(fired, &config)
                    && self.spend_action_energy(target, config.plasticity_cost_raw)?
                {
                    let old_weight = junction.weight_raw;
                    junction.weight_raw = new_weight;
                    self.counters.transmission_plasticity_updates = self
                        .counters
                        .transmission_plasticity_updates
                        .saturating_add(1);
                    if strengthened {
                        self.counters.transmission_plasticity_strengthened = self
                            .counters
                            .transmission_plasticity_strengthened
                            .saturating_add(1);
                    } else {
                        self.counters.transmission_plasticity_weakened = self
                            .counters
                            .transmission_plasticity_weakened
                            .saturating_add(1);
                    }
                    self.careers.record(target, |c| {
                        credit(&mut c.bonds_raw, config.plasticity_cost_raw)
                    });
                    self.counters.transmission_plasticity_energy_spent_raw = self
                        .counters
                        .transmission_plasticity_energy_spent_raw
                        .saturating_add(config.plasticity_cost_raw);
                    self.tick_capture.transmission_plasticity.push(
                        CapturedTransmissionPlasticity {
                            tick,
                            cell_id: target,
                            bond_id: bond.bond_id.raw(),
                            old_weight_raw: old_weight,
                            new_weight_raw: new_weight,
                            strengthened,
                            energy_spent_raw: config.plasticity_cost_raw,
                        },
                    );
                }
            }
            let decay_rate = junction.decay_rate_raw;
            {
                let direction = junction.outgoing_from(source_is_a);
                direction.potential_raw = q16_decay_raw(direction.potential_raw, decay_rate);
            }
        }
        Ok(())
    }

    /// Base-tick transmission phase: maintenance, delayed deliveries, firing,
    /// plasticity and leak. No-op (zero cost/state) when disabled.
    pub(super) fn transmission_phase(&mut self) -> Result<(), SimError> {
        if !self.config.transmission.enabled {
            return Ok(());
        }
        self.sync_transmission_junctions();
        let config = self.config.transmission;
        let bonds: Vec<(CellId, CellId)> = self
            .bonds
            .iter()
            .map(|(_, bond)| (bond.cell_a, bond.cell_b))
            .collect();
        if config.maintenance_cost_per_side_raw > 0 {
            for (cell_a, cell_b) in bonds {
                for cell_id in [cell_a, cell_b] {
                    if !self.cell_is_live(cell_id) {
                        continue;
                    }
                    if self.spend_action_energy(cell_id, config.maintenance_cost_per_side_raw)? {
                        self.careers.record(cell_id, |c| {
                            credit(&mut c.bonds_raw, config.maintenance_cost_per_side_raw)
                        });
                        self.counters.transmission_maintenance_charged = self
                            .counters
                            .transmission_maintenance_charged
                            .saturating_add(1);
                        self.counters.transmission_maintenance_energy_spent_raw = self
                            .counters
                            .transmission_maintenance_energy_spent_raw
                            .saturating_add(config.maintenance_cost_per_side_raw);
                    }
                }
            }
        }
        let bond_ids: Vec<BondId> = self.transmission_junctions.keys().copied().collect();
        for bond_id in bond_ids {
            let Some(bond) = self.bonds.get(bond_id).copied() else {
                continue;
            };
            let Some(mut junction) = self.transmission_junctions.remove(&bond_id) else {
                continue;
            };
            self.process_junction(bond, &mut junction)?;
            self.transmission_junctions.insert(bond_id, junction);
        }
        Ok(())
    }
}

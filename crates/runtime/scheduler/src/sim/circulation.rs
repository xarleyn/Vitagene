//! A transient pressure gradient over consenting, bonded cells (ADR-0053).
//! No routes or cargo survive an action batch outside ordinary cell stocks.
use super::*;
use crate::config::{PULSE_ENERGY_RAW, PULSE_MATTER_RAW};
use std::collections::btree_map::Entry;
use vitagene_cell::units::U_RAW;
use vitagene_protocol::sim::SIM_TRANSFER_ENERGY;

#[derive(Default)]
pub(super) struct Pulse {
    lanes: BTreeMap<u8, BTreeMap<CellId, Valve>>,
}

struct Valve {
    target: i32,
    ordinal: u16,
    // Frozen surplus, or negative demand. Arrivals cannot be re-exported.
    excess: i32,
    toward: Option<(CellId, CellId)>,
}

impl Pulse {
    pub(super) fn open(&mut self, id: CellId, channel: u8, amount: i32, ordinal: u16) -> bool {
        let target = match channel {
            SIM_TRANSFER_ENERGY => amount / (Fx::ONE.raw() / U_RAW as i32),
            _ => match ResourceKind::from_channel(channel) {
                Some(ResourceKind::Fuel | ResourceKind::Biomass | ResourceKind::Membrane) => amount,
                _ => return false,
            },
        };
        if target <= 0 {
            return false;
        }
        let Entry::Vacant(slot) = self.lanes.entry(channel).or_default().entry(id) else {
            return false;
        };
        slot.insert(Valve {
            target,
            ordinal,
            excess: 0,
            toward: None,
        });
        true
    }

    pub(super) fn resolve(self, sim: &mut Simulation) -> Result<(), SimError> {
        // Energy goes first, so a rescued relay can afford a matter shipment.
        for (channel, mut valves) in self.lanes.into_iter().rev() {
            let resource = ResourceKind::from_channel(channel);
            let capacity = resource
                .map_or(sim.config.metabolism.max_energy_raw, |r| {
                    sim.config.metabolism.capacity_raw(r)
                })
                .min(i64::from(i32::MAX)) as i32;
            let fee = i64::from(sim.config.mechanics.transfer_cost_raw);
            let mut wave = Vec::new();
            valves.retain(|&id, valve| {
                let Some(cell) = sim.cells.get(id).filter(|c| c.is_alive()) else {
                    return false;
                };
                let stock = resource.map_or(cell.energy_raw, |r| cell_pool_raw(cell, r));
                let desired = valve.target.min(capacity);
                valve.excess = stock - desired;
                if valve.excess < 0 {
                    valve.toward = Some((id, id));
                    wave.push(id);
                } else {
                    let free = match resource {
                        Some(ResourceKind::Biomass) => cell.free_biomass_raw(),
                        Some(ResourceKind::Membrane) => cell.free_membrane_raw(),
                        _ => stock,
                    };
                    let available = if resource.is_some() {
                        i64::from(free) - sim.reservations.reserved_pool_debit(id, channel)
                    } else {
                        sim.available_cell_energy_raw(id) - fee - i64::from(desired)
                    };
                    valve.excess = valve.excess.min(available.max(0) as i32);
                }
                true
            });
            if wave.is_empty() || !valves.values().any(|v| v.excess > 0) {
                continue;
            }
            // Multi-source BFS. Each node joins once; no per-donor graph search.
            wave.sort_unstable_by_key(|id| (valves[id].excess, *id));
            let roots = wave.len();
            let radius_sq = i128::from(sim.config.mechanics.partner_search_radius.raw()).pow(2);
            let mut cursor = 0;
            while cursor < wave.len() {
                let id = wave[cursor];
                cursor += 1;
                let (_, root) = valves[&id].toward.expect("queued valve");
                let origin = sim.cells.get(id).expect("live valve").position;
                for bond in sim.bonds.slots(id).into_iter().flatten() {
                    let Some(other) = sim.bonds.get(bond).and_then(|b| b.other(id)) else {
                        continue;
                    };
                    let Some(next) = valves.get_mut(&other) else {
                        continue;
                    };
                    if next.toward.is_some() {
                        continue;
                    }
                    let pos = sim.cells.get(other).expect("live valve").position;
                    if tissue::distance_sq(&sim.world, origin, pos) > radius_sq {
                        continue;
                    }
                    next.toward = Some((id, root));
                    wave.push(other);
                }
            }
            // Nearest surplus serves each request first. Its parent has already
            // acted, freeing space without relying on cell ID or worker order.
            for &id in &wave[roots..] {
                let valve = &valves[&id];
                let (partner, root) = valve.toward.expect("queued valve");
                let offered = valve.excess.min(-valves[&root].excess);
                if offered <= 0 || sim.available_cell_energy_raw(id) < fee {
                    continue;
                }
                let recipient = sim.cells.get(partner).expect("live valve");
                let room = if let Some(r) = resource {
                    i64::from(capacity - cell_pool_raw(recipient, r))
                        - sim.reservations.reserved_pool_credit(partner, channel)
                } else {
                    i64::from(capacity - recipient.energy_raw)
                };
                let limit = if resource.is_some() {
                    PULSE_MATTER_RAW
                } else {
                    PULSE_ENERGY_RAW
                };
                let amount = offered.min(limit).min(room.max(0) as i32);
                if amount <= 0 {
                    continue;
                }
                let accepted = if let Some(r) = resource {
                    sim.transfer_matter(id, partner, r, amount, valve.ordinal)?
                } else {
                    sim.transfer_energy(id, partner, amount, fee, valve.ordinal)?
                };
                if accepted {
                    valves.get_mut(&root).expect("demand root").excess += amount;
                }
            }
        }
        Ok(())
    }
}

impl Simulation {
    fn transfer_energy(
        &mut self,
        from: CellId,
        to: CellId,
        amount: i32,
        fee: i64,
        ordinal: u16,
    ) -> Result<bool, SimError> {
        let charge = fee + i64::from(amount);
        let request = ReservationRequest::new(ReservationKey::EnergyDebit(from), charge);
        let Some(ids) = self.reserve_action(from, ordinal, &[request]) else {
            return Ok(false);
        };
        // Only the fee is dissipated. Do not mix energy into the matter ledger.
        let Some(heat) = self.heat_raw.checked_add(fee) else {
            self.reservations.release_batch(&ids);
            return Err(SimError::Overflow("heat"));
        };
        self.cells.get_mut(from).expect("live donor").energy_raw -= charge as i32;
        self.cells.get_mut(to).expect("live recipient").energy_raw += amount;
        self.heat_raw = heat;
        self.reservations.settle_batch(&ids);
        self.record_transfer(from, to, SIM_TRANSFER_ENERGY, i64::from(amount), fee);
        Ok(true)
    }
}

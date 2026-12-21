//! Committed tick-boundary emission of lifecycle and ephemeral VFX events
//! (ADR-0025, VIT-162).
//!
//! The host converts the debugger/VFX [`TickCapture`] of a completed tick into
//! protocol events on the existing observational event queue. Emission is
//! strictly observational: it never mutates the simulation, RNG, audit,
//! snapshots or `state_hash`. Every category is sorted by a stable key before
//! pushing, so the resulting `sequence` order is deterministic regardless of
//! capture insertion order.

use super::*;
use crate::capture::TickCapture;
use vitagene_cell::DeathCause;
use vitagene_protocol::sim::{
    AttackKindV1, CellAttackEventV1, CellBornEventV1, CellDamageEventV1, CellDiedEventV1,
    CellTransferEventV1, DamageKindV1, SignalEmitEventV1, TransmissionFireEventV1,
    TransmissionImpulseEventV1, TransmissionPlasticityEventV1,
};

impl HostCore {
    /// Converts the completed tick capture into protocol events and appends
    /// them to the host event queue. Capture-derived events whose required
    /// immutable data was not retained (for example a death whose career
    /// archive entry was evicted or disabled) are not fabricated: they are
    /// skipped and counted in the host's explicit loss counter.
    pub(super) fn emit_vfx_events(&mut self, capture: &TickCapture) {
        self.emit_cell_born_events(capture);
        self.emit_cell_died_events(capture);
        self.emit_cell_attack_events(capture);
        self.emit_cell_damage_events(capture);
        self.emit_cell_transfer_events(capture);
        self.emit_transmission_impulse_events(capture);
        self.emit_transmission_fire_events(capture);
        self.emit_transmission_plasticity_events(capture);
        self.emit_signal_emit_events(capture);
    }

    fn emit_cell_born_events(&mut self, capture: &TickCapture) {
        let mut divisions = capture.divisions.clone();
        divisions.sort_unstable_by_key(|d| (d.child_cell_id, d.parent_cell_id));
        for division in divisions {
            let Some(child) = self
                .sim
                .cells()
                .get(CellId::new(division.child_cell_id))
                .cloned()
            else {
                // The child died or was removed before the commit boundary;
                // pose/genome cannot be reconstructed consistently here.
                self.shared.record_lost_events(1);
                continue;
            };
            let Some(genome) = self.genome_ref(division.child_genome_id) else {
                self.shared.record_lost_events(1);
                continue;
            };
            let parent_cell_id = (division.parent_cell_id != 0
                && division.parent_cell_id != division.child_cell_id)
                .then_some(division.parent_cell_id);
            self.push_event(SimEventPayloadV1::CellBorn(CellBornEventV1 {
                cell_id: division.child_cell_id,
                parent_cell_id,
                genome,
                birth_depth: child.birth_depth,
                x_q16_16: child.position.x.raw(),
                y_q16_16: child.position.y.raw(),
            }));
        }
    }

    fn emit_cell_died_events(&mut self, capture: &TickCapture) {
        let mut deaths = capture.deaths.clone();
        deaths.sort_unstable_by_key(|d| (d.cell_id, death_cause_code(d.cause)));
        for death in deaths {
            let Some(career) = self.sim.career(CellId::new(death.cell_id)) else {
                // Age and returned matter live in the observational career
                // archive; without it we must not invent zeros.
                self.shared.record_lost_events(1);
                continue;
            };
            let Some((death_tick, _)) = career.death else {
                self.shared.record_lost_events(1);
                continue;
            };
            let age_ticks = death_tick.saturating_sub(career.birth_tick);
            self.push_event(SimEventPayloadV1::CellDied(CellDiedEventV1 {
                cell_id: death.cell_id,
                cause_code: death_cause_code(death.cause),
                age_ticks,
                returned_matter_raw: career.counts.lost_raw,
            }));
        }
    }

    fn emit_cell_attack_events(&mut self, capture: &TickCapture) {
        let mut contacts = capture.contacts.clone();
        contacts.sort_unstable_by_key(|c| (c.source.raw(), c.target.raw(), c.digest));
        for contact in contacts {
            let attack_kind = if contact.digest {
                AttackKindV1::Digest
            } else {
                AttackKindV1::Puncture
            };
            self.push_event(SimEventPayloadV1::CellAttack(CellAttackEventV1 {
                source_cell: contact.source.raw(),
                target_cell: contact.target.raw(),
                attack_kind,
                damage_applied_raw: contact.damage_raw,
                damage_mitigated_raw: contact.mitigated_raw,
                energy_received_raw: contact.energy_received_raw,
                biomass_raw: contact.biomass_raw,
                membrane_raw: contact.membrane_raw,
                ruptured: contact.ruptured,
            }));
        }
    }

    fn emit_cell_damage_events(&mut self, capture: &TickCapture) {
        let mut damages = capture.damage.clone();
        damages.sort_unstable_by_key(|d| {
            (
                d.cell_id.raw(),
                capture_damage_rank(d.kind),
                d.requested_raw,
                d.applied_raw,
            )
        });
        for damage in damages {
            // Contact damage is carried by CellAttack and never duplicated in
            // TickCapture::damage; skip defensively if a contact kind appears.
            let Some(damage_kind) = map_capture_damage_kind(damage.kind) else {
                continue;
            };
            self.push_event(SimEventPayloadV1::CellDamage(CellDamageEventV1 {
                target_cell: damage.cell_id.raw(),
                damage_kind,
                requested_raw: damage.requested_raw,
                envelope_mitigated_raw: damage.envelope_mitigated_raw,
                pigment_mitigated_raw: damage.pigment_mitigated_raw,
                reinforcement_mitigated_raw: damage.reinforcement_mitigated_raw,
                applied_raw: damage.applied_raw,
            }));
        }
    }

    fn emit_cell_transfer_events(&mut self, capture: &TickCapture) {
        let mut transfers = capture.transfers.clone();
        transfers.sort_unstable_by_key(|t| {
            (
                t.source.raw(),
                t.target.raw(),
                t.bond_id.unwrap_or(0),
                t.bond_id.is_none(),
                t.substance,
                t.amount_raw,
            )
        });
        for transfer in transfers {
            self.push_event(SimEventPayloadV1::CellTransfer(CellTransferEventV1 {
                source_cell: transfer.source.raw(),
                target_cell: transfer.target.raw(),
                bond_id: transfer.bond_id,
                substance: transfer.substance,
                amount_raw: transfer.amount_raw,
            }));
        }
    }

    fn emit_transmission_impulse_events(&mut self, capture: &TickCapture) {
        let mut impulses = capture.transmissions.clone();
        impulses.sort_unstable_by_key(|t| {
            (
                t.source_cell.raw(),
                t.target_cell.raw(),
                t.bond_id,
                t.due_tick,
                t.amplitude_raw,
            )
        });
        for impulse in impulses {
            self.push_event(SimEventPayloadV1::TransmissionImpulse(
                TransmissionImpulseEventV1 {
                    source_cell: impulse.source_cell.raw(),
                    target_cell: impulse.target_cell.raw(),
                    bond_id: impulse.bond_id,
                    due_tick: impulse.due_tick,
                    amplitude_raw: i64::from(impulse.amplitude_raw),
                },
            ));
        }
    }

    fn emit_transmission_fire_events(&mut self, capture: &TickCapture) {
        let mut fires = capture.transmission_fires.clone();
        fires.sort_unstable_by_key(|f| {
            (
                f.cell_id.raw(),
                f.bond_id,
                f.potential_before_raw,
                f.threshold_raw,
                f.potential_after_raw,
            )
        });
        for fire in fires {
            self.push_event(SimEventPayloadV1::TransmissionFire(
                TransmissionFireEventV1 {
                    cell_id: fire.cell_id.raw(),
                    bond_id: fire.bond_id,
                    potential_before_raw: fire.potential_before_raw,
                    threshold_raw: fire.threshold_raw,
                    potential_after_raw: fire.potential_after_raw,
                },
            ));
        }
    }

    fn emit_transmission_plasticity_events(&mut self, capture: &TickCapture) {
        let mut plasticity = capture.transmission_plasticity.clone();
        plasticity.sort_unstable_by_key(|p| {
            (
                p.cell_id.raw(),
                p.bond_id,
                p.old_weight_raw,
                p.new_weight_raw,
                p.strengthened,
            )
        });
        for update in plasticity {
            self.push_event(SimEventPayloadV1::TransmissionPlasticity(
                TransmissionPlasticityEventV1 {
                    cell_id: update.cell_id.raw(),
                    bond_id: update.bond_id,
                    old_weight_raw: update.old_weight_raw,
                    new_weight_raw: update.new_weight_raw,
                    strengthened: update.strengthened,
                    energy_spent_raw: update.energy_spent_raw,
                },
            ));
        }
    }

    fn emit_signal_emit_events(&mut self, capture: &TickCapture) {
        let mut emits = capture.signal_emits.clone();
        emits.sort_unstable_by_key(|s| (s.cell_id.raw(), s.channel, s.strength_raw));
        for emit in emits {
            self.push_event(SimEventPayloadV1::SignalEmit(SignalEmitEventV1 {
                cell_id: emit.cell_id.raw(),
                channel: emit.channel,
                strength_raw: emit.strength_raw,
            }));
        }
    }
}

/// Stable death code matching the career ledger (`1..=7`).
pub(super) const fn death_cause_code(cause: DeathCause) -> u16 {
    match cause {
        DeathCause::MaintenanceUnpaid => 1,
        DeathCause::MembraneRuptured => 2,
        DeathCause::DamageLimitExceeded => 3,
        DeathCause::BiomassCollapsed => 4,
        DeathCause::Environmental => 5,
        DeathCause::ToxinDamage => 6,
        DeathCause::UserCommand => 7,
    }
}

fn map_capture_damage_kind(kind: crate::DamageKind) -> Option<DamageKindV1> {
    match kind {
        crate::DamageKind::ContactPuncture | crate::DamageKind::ContactDigest => None,
        crate::DamageKind::Toxin => Some(DamageKindV1::Toxin),
        crate::DamageKind::Photo => Some(DamageKindV1::Photo),
        crate::DamageKind::Thermal => Some(DamageKindV1::Thermal),
        crate::DamageKind::Other => Some(DamageKindV1::Other),
    }
}

fn capture_damage_rank(kind: crate::DamageKind) -> u8 {
    match kind {
        crate::DamageKind::ContactPuncture => 0,
        crate::DamageKind::ContactDigest => 1,
        crate::DamageKind::Toxin => 2,
        crate::DamageKind::Photo => 3,
        crate::DamageKind::Thermal => 4,
        crate::DamageKind::Other => 5,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_damage_and_death_cause_mappings_are_stable() {
        assert_eq!(
            map_capture_damage_kind(crate::DamageKind::ContactPuncture),
            None
        );
        assert_eq!(
            map_capture_damage_kind(crate::DamageKind::ContactDigest),
            None
        );
        assert_eq!(
            map_capture_damage_kind(crate::DamageKind::Toxin),
            Some(DamageKindV1::Toxin)
        );
        assert_eq!(
            map_capture_damage_kind(crate::DamageKind::Photo),
            Some(DamageKindV1::Photo)
        );
        assert_eq!(
            map_capture_damage_kind(crate::DamageKind::Thermal),
            Some(DamageKindV1::Thermal)
        );
        assert_eq!(
            map_capture_damage_kind(crate::DamageKind::Other),
            Some(DamageKindV1::Other)
        );
        let causes = [
            (DeathCause::MaintenanceUnpaid, 1),
            (DeathCause::MembraneRuptured, 2),
            (DeathCause::DamageLimitExceeded, 3),
            (DeathCause::BiomassCollapsed, 4),
            (DeathCause::Environmental, 5),
            (DeathCause::ToxinDamage, 6),
            (DeathCause::UserCommand, 7),
        ];
        for (cause, code) in causes {
            assert_eq!(death_cause_code(cause), code);
        }
    }
}

//! ADR-0034. DIGEST moves existing fuel without changing its potential.
use super::*;
use crate::{GasBite, Ruleset};
use vitagene_cell::units::{u_raw, u_to_raw};
use vitagene_world::WorldConfig;

const Q: i32 = Fx::ONE.raw();
const EATER: CellId = CellId(1);
const DONOR: CellId = CellId(2);
const REST: &str = "GENE Rest\n    HALT\nEND\n";

fn config() -> SimConfig {
    let mut cfg = SimConfig {
        world: WorldConfig::new(8, 8, Fx::ONE).with_chunk_size(8),
        light_uniform_raw: Q,
        ..SimConfig::default()
    };
    cfg.set_ruleset_profile(Ruleset::EcologyV4);
    cfg.abiotic.oxygen_uniform_raw = 8 * Q;
    cfg.abiotic.carbon_dioxide_uniform_raw = 8 * Q;
    cfg.physics.contact_stiffness = Fx::ZERO;
    cfg.physics.contact_damping = Fx::ZERO;
    cfg
}

fn arena(mut cfg: SimConfig, programs: &[&str], fuel: i32) -> Simulation {
    // The first two neighbors touch across the seam. A third, if present,
    // touches the donor on its other side.
    let positions = [
        Vec2::from_ints(7, 2),
        Vec2::from_ints(0, 2),
        Vec2::from_ints(1, 2),
    ];
    cfg.initial_cells = programs.len() as u32;
    cfg.initial_fuel_raw_per_cell = i64::from(fuel);
    let genomes: Vec<_> = programs.iter().map(|p| assemble(p).unwrap()).collect();
    let mut sim =
        Simulation::new_with_founders_at(cfg, &genomes, Some(&positions[..programs.len()]))
            .unwrap();
    // Relocate, rather than mint, test stock so the independent audit applies.
    sim.organic_fuel[0] -= i64::from(fuel);
    sim.cells.get_mut(DONOR).unwrap().f_raw = fuel;
    assert!(sim.audit().balanced);
    sim
}

fn digest(id: CellId, target: i32, amount: i32) -> ActionEnvelope {
    ActionEnvelope::new(Tick::ZERO, id, 0, ActionIntent::Digest { target, amount })
}

fn stock(sim: &Simulation, id: CellId) -> [i32; 3] {
    let cell = sim.cells.get(id).unwrap();
    [cell.f_raw, cell.b_raw, cell.m_raw]
}

fn bite(sim: &mut Simulation, amount: i32) {
    let inventory = sim.gas_inventory();
    let action = ActionEnvelope::new(
        sim.tick(),
        EATER,
        0,
        ActionIntent::Digest { target: 0, amount },
    );
    sim.resolve_action_envelopes(&[action]).unwrap();
    assert_eq!(sim.gas_inventory(), inventory);
    assert!(sim.audit().balanced);
}

#[test]
fn fuel_replaces_only_the_delivered_share_of_biomass() {
    for (fuel, dose, ratio, expected_f, expected_b, expected_m) in [
        (2 * Q, i32::MAX, 2, Q, Q, Q),
        (Q / 4, Q, 2, Q / 4, 7 * Q / 4, Q),
        (0, Q, 2, 0, 2 * Q, Q),
        (Q, Q, 0, 0, 0, Q),
        (Q, Q / 2, 1, Q / 2, 0, Q / 2),
        (Q, 1, 2, 1, 1, 1),
    ] {
        let mut cfg = config();
        cfg.combat.digest_biomass_ratio = ratio;
        let mut sim = arena(cfg, &[REST, REST], fuel);
        let before = sim.audit();
        bite(&mut sim, dose);
        let [f, b, m] = [expected_f, expected_b, expected_m];
        assert_eq!(stock(&sim, EATER), [f, 8 * Q + b, 4 * Q + m]);
        assert_eq!(stock(&sim, DONOR), [fuel - f, 8 * Q - b, 4 * Q - m]);
        assert_eq!(
            sim.gas_activity().bites,
            [GasBite {
                eater: EATER,
                donor: DONOR,
                x: 0,
                y: 2,
                fuel_raw: f.into(),
                biomass_raw: b.into(),
                membrane_raw: m.into(),
            }]
        );
        assert_eq!(
            sim.career(EATER).unwrap().counts.absorbed_raw,
            (f + b + m) as u64
        );
        assert_eq!(
            sim.career(DONOR).unwrap().counts.lost_raw,
            (f + b + m) as u64
        );
        let after = sim.audit();
        assert_eq!(after.matter_by_resource, before.matter_by_resource);
        assert_eq!(after.potential_raw, before.potential_raw);
        if dose >= Q {
            assert_eq!(after.heat_raw - before.heat_raw, u_to_raw(4 + 48));
            assert_eq!(
                sim.tick_capture().contacts[0].energy_received_raw,
                u_raw(144)
            );
        }
    }
}

#[test]
fn old_profiles_keep_their_original_diets() {
    for ruleset in [Ruleset::Legacy, Ruleset::Ecology, Ruleset::EcologyV3] {
        let mut cfg = config();
        cfg.set_ruleset_profile(ruleset);
        let mut sim = arena(cfg, &[REST, REST], Q);
        bite(&mut sim, Q);
        assert!(sim.gas_activity().bites.is_empty());
        if ruleset == Ruleset::Legacy {
            assert_eq!(stock(&sim, DONOR), [Q, 8 * Q, 4 * Q]);
            assert!(sim.tick_capture().contacts.is_empty());
        } else {
            assert_eq!(stock(&sim, DONOR), [Q, 6 * Q, 3 * Q]);
            assert_eq!(stock(&sim, EATER), [0, 10 * Q, 5 * Q]);
        }
    }
}

#[test]
fn fuel_debits_and_incoming_credits_limit_the_bite_before_biomass_fallback() {
    for (debit, credit, f) in [
        (Q, 0, 0),
        (Q / 2, Q / 4, Q / 2),
        (Q / 2, 3 * Q / 4, Q / 4),
        (0, Q, 0),
    ] {
        let mut cfg = config();
        cfg.metabolism.max_fuel_raw = Q_RAW;
        let mut sim = arena(cfg, &[REST, REST], Q);
        let channel = ResourceKind::Fuel.channel();
        let ids = sim
            .reserve_action(
                DONOR,
                0,
                &[
                    ReservationRequest::new(
                        ReservationKey::PoolDebit {
                            cell: DONOR,
                            channel,
                        },
                        debit.into(),
                    ),
                    ReservationRequest::new(
                        ReservationKey::PoolCredit {
                            cell: EATER,
                            channel,
                        },
                        credit.into(),
                    ),
                ],
            )
            .unwrap();
        bite(&mut sim, Q);
        assert_eq!(stock(&sim, DONOR), [Q - f, 6 * Q + f, 3 * Q]);
        assert_eq!(stock(&sim, EATER), [f, 10 * Q - f, 5 * Q]);
        assert_eq!(
            sim.reservations.reserved_pool_debit(DONOR, channel),
            i64::from(debit)
        );
        assert_eq!(
            sim.reservations.reserved_pool_credit(EATER, channel),
            i64::from(credit)
        );
        sim.reservations.release_batch(&ids);
    }
}

#[test]
fn reserved_daughter_material_stays_with_the_donor() {
    let mut cfg = config();
    cfg.cell.initial_energy_raw = u_raw(1600);
    cfg.cell.initial_biomass_raw = 16 * Q;
    cfg.cell.initial_membrane_raw = 8 * Q;
    cfg.cell.replication_reserve_biomass_raw = 16 * Q;
    cfg.cell.replication_reserve_membrane_raw = 8 * Q;
    cfg.metabolism.max_biomass_raw = 20 * Q_RAW;
    cfg.metabolism.max_membrane_raw = 10 * Q_RAW;
    let mut sim = arena(cfg, &[REST, REST], Q);
    sim.resolve_action_envelopes(&[ActionEnvelope::new(
        Tick::ZERO,
        DONOR,
        0,
        ActionIntent::Replicate,
    )])
    .unwrap();
    assert_eq!(sim.counters().replication_starts, 1);
    bite(&mut sim, Q);
    assert_eq!(stock(&sim, DONOR), [0, 16 * Q, 8 * Q]);
    assert_eq!(stock(&sim, EATER), [Q, 16 * Q, 8 * Q]);
}

#[test]
fn only_successful_digest_moves_fuel_and_kinship_is_a_selector() {
    let variant = format!("{REST}GENE Extra\n    HALT\nEND\n");
    let mut cfg = config();
    cfg.mechanics.surface_compatibility_enabled = true;
    let mut sim = arena(cfg.clone(), &[REST, &variant], Q);
    assert_eq!(sim.relatedness_q16(EATER, DONOR), Some(Q / 2));
    let before = sim.audit();
    for request in [
        digest(EATER, 0, 0),
        digest(EATER, 0, -1),
        digest(EATER, 2, Q),
    ] {
        sim.resolve_action_envelopes(&[request]).unwrap();
        assert_eq!(sim.audit(), before);
        assert!(sim.gas_activity().bites.is_empty());
    }
    sim.resolve_action_envelopes(&[ActionEnvelope::new(
        Tick::ZERO,
        EATER,
        0,
        ActionIntent::Puncture { target: 0 },
    )])
    .unwrap();
    assert_eq!(stock(&sim, DONOR), [Q, 8 * Q, 4 * Q]);
    assert!(sim.gas_activity().bites.is_empty());
    sim.resolve_action_envelopes(&[digest(EATER, 1, Q)])
        .unwrap();
    assert_eq!(sim.gas_activity().bites.len(), 1);
    assert_eq!(sim.gas_activity().bites[0].fuel_raw, Q_RAW);
    assert!(sim.audit().balanced);

    // Same pair and selector, stricter compatibility: nothing crosses.
    cfg.combat.digest_min_surface_similarity_raw = Q / 2 + 1;
    let mut blocked = arena(cfg, &[REST, &variant], Q);
    let before = blocked.audit();
    blocked
        .resolve_action_envelopes(&[digest(EATER, 1, Q)])
        .unwrap();
    assert_eq!(blocked.counters().immune_rejections, 1);
    assert_eq!(blocked.audit(), before);
    assert!(blocked.gas_activity().bites.is_empty());
    assert_eq!(stock(&blocked, DONOR), [Q, 8 * Q, 4 * Q]);
}

#[test]
fn fully_mitigated_fuel_only_bite_still_counts_as_feeding() {
    let mut cfg = config();
    cfg.metabolism.max_biomass_raw = 8 * Q_RAW;
    cfg.metabolism.max_membrane_raw = 4 * Q_RAW;
    cfg.combat.digest_energy_raw = 0;
    let wall = format!(
        "NONCODING PHN1 WARM 0 COOL 0 DARK 0 SAT 0 WALL 1 WAVINESS 0 SHAPE Round PARAM 0\n{REST}"
    );
    let mut sim = arena(cfg, &[REST, &wall], Q);
    sim.run_ticks(6).unwrap();
    assert!(sim.cells.get(DONOR).unwrap().envelope_q16 > 0);
    bite(&mut sim, Q);
    assert_eq!(stock(&sim, EATER), [Q, 8 * Q, 4 * Q]);
    assert_eq!(sim.tick_capture().contacts[0].damage_raw, 0);
    assert_eq!(sim.career(EATER).unwrap().counts.attacks, 1);
    assert_eq!(sim.career(EATER).unwrap().counts.absorbed_raw, Q as u64);
    assert_eq!(sim.activity[&EATER].feeding, sim.tick().get());
}

#[test]
fn competing_and_reciprocal_bites_use_live_stock_in_canonical_order() {
    for reciprocal in [false, true] {
        let mut sim = arena(config(), &[REST, REST, REST], Q);
        let mut reversed = arena(config(), &[REST, REST, REST], Q);
        let next = if reciprocal { DONOR } else { CellId(3) };
        let first = digest(EATER, 0, Q);
        let second = digest(next, 0, Q);
        sim.resolve_action_envelopes(&[first.clone(), second.clone()])
            .unwrap();
        reversed.resolve_action_envelopes(&[second, first]).unwrap();
        assert_eq!(sim.state_hash(), reversed.state_hash());
        assert_eq!(sim.gas_activity(), reversed.gas_activity());
        assert!(sim.audit().balanced);
        assert_eq!(sim.gas_activity().bites.len(), 2);
        assert_eq!(sim.gas_activity().bites[0].fuel_raw, Q_RAW);
        if reciprocal {
            assert_eq!(sim.gas_activity().bites[1].donor, EATER);
            assert_eq!(stock(&sim, DONOR), [Q, 8 * Q, 4 * Q]);
            assert_eq!(stock(&sim, EATER), [0, 8 * Q, 4 * Q]);
        } else {
            assert_eq!(sim.gas_activity().bites[1].fuel_raw, 0);
            assert_eq!(stock(&sim, DONOR), [0, 5 * Q, 2 * Q]);
            assert_eq!(stock(&sim, next), [0, 10 * Q, 5 * Q]);
        }
    }
}

#[test]
fn fatal_bite_returns_only_uneaten_fuel_as_detritus_and_heat() {
    let mut cfg = config();
    cfg.combat.digest_damage_raw = Q;
    let mut sim = arena(cfg, &[REST, REST], 2 * Q);
    let before = sim.audit();
    bite(&mut sim, Q);
    let after = sim.audit();
    assert!(sim.cells.get(DONOR).is_none());
    assert_eq!(stock(&sim, EATER), [Q, 9 * Q, 5 * Q]);
    assert_eq!(
        after.matter_detritus_pool_raw - before.matter_detritus_pool_raw,
        11 * Q_RAW
    );
    assert_eq!(before.potential_raw - after.potential_raw, u_to_raw(16));
    assert_eq!(
        after.heat_raw - before.heat_raw,
        u_to_raw(4 + 48 + (512 - 192) + 16)
    );
    assert_eq!(sim.gas_activity().bites.len(), 1);
}

#[test]
fn lit_donor_regrows_after_a_half_bite_through_paid_vm_actions() {
    let eater =
        "GENE Taste WHEN AGE >= 14\n    LOAD R1, 0.5\n    DIGEST R0, R1\n    SILENCE Taste\nEND\n";
    let donor = "GENE Day PRIORITY 20\n    LOAD R0, #1\n    CONVERT R0, 0, 1\nEND\n\
                 GENE Heal PRIORITY 10 WHEN DAMAGE > 0\n    REPAIR R0\n    SYNTHESIZE 2, R0\n    SYNTHESIZE 3, R0\nEND\n";
    let mut sim = arena(config(), &[eater, donor], 0);
    let initial = sim.gas_inventory().unwrap();
    sim.run_ticks(12).unwrap();
    assert_eq!(stock(&sim, DONOR), [2 * Q, 8 * Q, 4 * Q]);
    let before = sim.gas_inventory().unwrap();
    assert_eq!(before.oxygen_raw - initial.oxygen_raw, 2 * Q_RAW);
    sim.run_ticks(2).unwrap();
    assert_eq!(sim.gas_inventory(), Some(before));
    assert_eq!(sim.gas_activity().bites[0].fuel_raw, Q_RAW / 2);
    assert_eq!(stock(&sim, DONOR), [3 * Q / 2, 15 * Q / 2, 7 * Q / 2]);
    assert!(sim.cells.get(DONOR).unwrap().damage_raw > 0);
    sim.run_ticks(4).unwrap();
    assert_eq!(stock(&sim, DONOR), [Q / 2, 17 * Q / 2, 9 * Q / 2]);
    assert_eq!(sim.cells.get(DONOR).unwrap().damage_raw, 0);
    assert_eq!(sim.counters().digests, 1);
    assert!(sim.gas_activity().bites.is_empty());
    assert_eq!(
        sim.gas_inventory().unwrap().closed_sums(),
        initial.closed_sums()
    );
    assert!(sim.audit().balanced);
}

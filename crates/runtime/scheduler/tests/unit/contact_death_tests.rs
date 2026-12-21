use super::*;
use vitagene_physics::Bond;

const STRIKE: ActionIntent = ActionIntent::Puncture { target: 0 };
const REST: &str = "GENE Rest WHEN ENERGY > 5000\n    HALT\nEND\n";

fn arena() -> Simulation {
    let mut config = SimConfig {
        initial_cells: 8,
        transmission: vitagene_signaling::TransmissionConfig::default().with_enabled(true),
        ..SimConfig::default()
    };
    config.combat.puncture_damage_raw = Fx::ONE.raw();
    config.combat.digest_damage_raw = Fx::ONE.raw();
    let founders = [
        assemble("GENE Alpha\n    HALT\nEND\n").unwrap(),
        assemble("GENE Beta\n    HALT\nEND\n").unwrap(),
        assemble(REST).unwrap(),
    ];
    let positions = [Vec2::from_ints(2, 2); 8];
    let mut sim = Simulation::new_with_founders_at(config, &founders, Some(&positions)).unwrap();
    sim.set_career_retention(4).unwrap();
    sim
}

fn action(source: u64, ordinal: u16, intent: ActionIntent) -> ActionEnvelope {
    ActionEnvelope::new(Tick::ZERO, CellId(source), ordinal, intent)
}

fn bond(sim: &mut Simulation, first: u64, second: u64) {
    let (a, b) = (CellId(first), CellId(second));
    let id = sim.bonds.allocate_bond_id();
    let slot_a = sim.bonds.find_free_slot(a, 2).unwrap();
    let slot_b = sim.bonds.find_free_slot(b, 2).unwrap();
    sim.bonds
        .insert(Bond {
            bond_id: id,
            cell_a: a,
            cell_b: b,
            slot_a,
            slot_b,
            rest_length: Fx::ONE,
            stiffness: Fx::ONE,
            damping: Fx::ZERO,
            strain_ticks: 0,
        })
        .unwrap();
    for (cell, slot) in [(a, slot_a), (b, slot_b)] {
        assert!(
            sim.cells
                .get_mut(cell)
                .unwrap()
                .attach_bond(slot as usize, id)
        );
    }
    sim.components.add_bond(a, b, sim.tick);
    sim.ensure_transmission_junction(id);
}

fn assert_same(actual: &Simulation, expected: &Simulation) {
    assert_eq!(actual.world, expected.world);
    assert_eq!(actual.cells.snapshot(), expected.cells.snapshot());
    assert_eq!(actual.bodies, expected.bodies);
    assert_eq!(actual.bonds, expected.bonds);
    assert_eq!(actual.components, expected.components);
    assert_eq!(actual.lineage, expected.lineage);
    assert_eq!(
        actual.transmission_junctions,
        expected.transmission_junctions
    );
    assert_eq!(actual.pending_attach, expected.pending_attach);
    assert_eq!(actual.pending_hgt, expected.pending_hgt);
    assert_eq!(actual.headings, expected.headings);
    assert_eq!(actual.vm_states, expected.vm_states);
    assert_eq!(actual.reservations, expected.reservations);
    assert_eq!(actual.divide_requests, expected.divide_requests);
    assert_eq!(actual.pending_metabolic, expected.pending_metabolic);
    assert_eq!(actual.career_snapshot(), expected.career_snapshot());
    assert_eq!(actual.tick_capture, expected.tick_capture);
    assert_eq!(actual.counters, expected.counters);
    assert_eq!(actual.audit(), expected.audit());
    assert!(actual.audit().balanced);
    assert_eq!(actual.state_hash(), expected.state_hash());
}

/// Keep all requests in one batch: calling the public entry point per
/// envelope would commit attachment requests too early.
fn reference(sim: &mut Simulation, requests: &[ActionEnvelope]) -> Result<(), SimError> {
    for e in requests {
        sim.careers.intent(e.source_cell, &e.intent);
    }
    let mut sorted = requests.to_vec();
    order_action_envelopes(&mut sorted);
    let mut deaths = ContactDeaths {
        immediate: true,
        ..ContactDeaths::default()
    };
    for e in &sorted {
        sim.resolve_non_metabolic_envelope(e, &mut deaths)?;
    }
    sim.resolve_attach_batch()
}

fn compare_prefixes(build: fn() -> Simulation, requests: &[ActionEnvelope]) -> Simulation {
    for n in 0..requests.len() {
        let (mut actual, mut expected) = (build(), build());
        actual.resolve_action_envelopes(&requests[..n]).unwrap();
        reference(&mut expected, &requests[..n]).unwrap();
        assert_same(&actual, &expected);
    }
    let (mut actual, mut expected) = (build(), build());
    actual.resolve_action_envelopes(requests).unwrap();
    reference(&mut expected, requests).unwrap();
    assert_same(&actual, &expected);
    actual
}

#[test]
fn only_a_bonded_donor_can_stop_a_bite_and_the_shield_is_consumed_once() {
    let one = Fx::ONE.raw();
    let bite = ActionIntent::Digest {
        target: 0,
        amount: one,
    };
    for (linked, amount) in [(false, one), (true, one), (true, one / 2)] {
        let mut sim = arena();
        sim.config.ruleset = crate::Ruleset::EcologyV7;
        if linked {
            bond(&mut sim, 2, 3);
        }
        sim.resolve_action_envelopes(&[action(3, 0, ActionIntent::Reinforce { amount })])
            .unwrap();
        let cost = sim.config.combat.digest_cost_raw;
        sim.config.combat.digest_cost_raw = i64::from(i32::MAX);
        sim.resolve_action_envelopes(&[action(1, 0, bite)]).unwrap();
        assert!(sim.tick_capture.contacts.is_empty() && sim.tissue.is_empty());
        assert_eq!(sim.reinforcements[&CellId(3)].amount_raw, amount);
        sim.config.combat.digest_cost_raw = cost;
        sim.resolve_action_envelopes(&[action(1, 1, bite)]).unwrap();
        let hit = &sim.tick_capture.contacts[0];
        assert_eq!(hit.target, CellId(2));
        let blocked = if linked { amount } else { 0 };
        assert_eq!(hit.mitigated_raw, blocked);
        assert_eq!(hit.damage_raw, one - blocked);
        assert_eq!(sim.reinforcements.contains_key(&CellId(3)), !linked);
        if blocked == one {
            assert_eq!(hit.energy_received_raw, 0);
            sim.resolve_action_envelopes(&[action(1, 2, bite)]).unwrap();
            let second = &sim.tick_capture.contacts[1];
            assert_eq!((second.mitigated_raw, second.damage_raw), (0, one));
            assert!(second.energy_received_raw > 0);
        } else {
            assert!(hit.energy_received_raw > 0);
        }
        assert!(sim.audit().balanced);
    }
}

#[test]
fn contact_deaths_retarget_and_cancel_only_current_requests() {
    fn setup() -> Simulation {
        let mut sim = arena();
        // A reservation owned by the first victim blocks the next attack
        // unless its release is visible immediately.
        let reserved = i64::from(sim.cells.get(CellId(1)).unwrap().energy_raw)
            - sim.config.combat.puncture_cost_raw;
        sim.reserve_action(
            CellId(2),
            0,
            &[ReservationRequest::new(
                ReservationKey::EnergyDebit(CellId(1)),
                reserved,
            )],
        )
        .unwrap();
        sim.divide_requests.insert(CellId(2));
        sim.reserve_action(
            CellId(2),
            1,
            &[ReservationRequest::new(
                ReservationKey::Division(CellId(2)),
                1,
            )],
        )
        .unwrap();
        sim
    }
    // At equal distances the selector ranks by ID. Replacing an old
    // request before its target dies must preserve the newer request.
    let requests = [
        action(
            1,
            0,
            ActionIntent::Attach {
                target: Fx::ONE.raw(),
            },
        ), // -> 3
        action(1, 1, STRIKE), // kills 2
        action(
            1,
            2,
            ActionIntent::Attach {
                target: 2 * Fx::ONE.raw(),
            },
        ), // -> 5
        action(1, 3, STRIKE), // kills 3
        action(1, 4, ActionIntent::Attach { target: 0 }), // -> 4
        action(
            1,
            5,
            ActionIntent::Digest {
                target: 0,
                amount: Fx::ONE.raw(),
            },
        ),
        action(1, 6, ActionIntent::Attach { target: 0 }), // -> 5
        action(
            1,
            7,
            ActionIntent::Move {
                heading: 0,
                distance: Fx::ONE.raw(),
            },
        ),
        action(2, 0, STRIKE), // dead actor
        action(
            5,
            0,
            ActionIntent::Attach {
                target: 3 * Fx::ONE.raw(),
            },
        ), // -> 1
    ];
    let actual = compare_prefixes(setup, &requests);
    assert_eq!(actual.counters.deaths, 3);
    assert_eq!(actual.counters.digests, 1);
    assert!(actual.bonds.has_bond(CellId(1), CellId(5)));
    assert!(actual.reservations.is_empty());
}

#[test]
fn integrations_before_and_after_first_death_retire_only_the_last_carrier() {
    let original = arena().cells.get(CellId(1)).unwrap().genome;
    for with_deaths in [false, true] {
        let mut requests = Vec::new();
        // The three recipients use the same genome. Each takes the same
        // gene from cell 2 or its surviving clone 5.
        for (source, rank) in [(1, 0), (4, 1), (7, if with_deaths { 2 } else { 1 })] {
            requests.push(action(
                source,
                0,
                ActionIntent::Exchange {
                    partner: rank * Fx::ONE.raw(),
                },
            ));
            requests.push(action(source, 1, ActionIntent::Integrate { locus: 0 }));
            if source == 1 && with_deaths {
                requests.extend([action(1, 2, STRIKE), action(1, 3, STRIKE)]);
            }
        }
        let sim = compare_prefixes(arena, &requests);
        assert_eq!(sim.counters.deaths, if with_deaths { 2 } else { 0 });
        assert_eq!(sim.counters.hgt_integrations, 3);
        let transferred = sim.cells.get(CellId(1)).unwrap().genome;
        assert_ne!(original, transferred);
        assert_eq!(sim.lineage.records_for_genome(transferred).len(), 3);
        assert_eq!(
            sim.lineage.fate_of(original),
            Some(vitagene_lineage::LineageFate::Extinct)
        );
    }
}

#[test]
fn contact_deaths_preserve_component_ids_across_detach_and_hgt() {
    fn setup() -> Simulation {
        let mut sim = arena();
        for (a, b) in [(1, 2), (2, 3), (3, 4), (4, 5), (1, 6), (6, 7), (7, 8)] {
            bond(&mut sim, a, b);
        }
        sim
    }
    let requests = [
        action(1, 0, ActionIntent::Exchange { partner: 0 }),
        action(1, 1, STRIKE),
        action(1, 2, ActionIntent::Integrate { locus: 0 }),
        action(1, 3, ActionIntent::Detach { target: 0 }),
        action(1, 4, STRIKE),
        action(1, 5, STRIKE),
        action(1, 6, STRIKE),
        action(1, 7, STRIKE),
        action(1, 8, STRIKE),
        action(1, 9, STRIKE),
    ];
    let actual = compare_prefixes(setup, &requests);
    assert_eq!(actual.counters.detaches, 1);
    assert_eq!(actual.counters.hgt_integrations, 1);
    assert_eq!(actual.counters.deaths, 7);
    assert_eq!(actual.cells.len(), 1);
}

#[test]
fn contact_deaths_finalize_committed_prefix_on_field_overflow() {
    let (mut actual, mut expected) = (arena(), arena());
    for sim in [&mut actual, &mut expected] {
        bond(sim, 1, 2);
        bond(sim, 2, 3);
        let (x, y, _) = field_cell_coords(&sim.world, Vec2::from_ints(2, 2));
        sim.world
            .set_field(FieldChannel::Toxins, x, y, Fx::from_raw(i32::MAX - 2));
        for cell in sim.cells.iter_mut() {
            cell.x_raw = 1;
        }
        sim.weighted_matter_sum = sim.recompute_weighted_matter_sum();
        let baseline = sim.audit();
        sim.initial_matter_raw = baseline.matter_total_raw;
        sim.initial_energy_pool_raw = baseline.energy_pool_raw;
    }
    let requests = [
        action(1, 0, STRIKE),
        action(1, 1, ActionIntent::Attach { target: 0 }),
        action(1, 2, STRIKE),
        action(1, 3, STRIKE),
        action(1, 4, STRIKE),
    ];
    assert!(matches!(
        actual.resolve_action_envelopes(&requests),
        Err(SimError::Overflow("field"))
    ));
    assert!(matches!(
        reference(&mut expected, &requests),
        Err(SimError::Overflow("field"))
    ));
    assert_same(&actual, &expected);
    assert_eq!(actual.counters.deaths, 2);
    assert_eq!(actual.tick_capture.contacts.len(), 3);
    assert_eq!(actual.cells.get(CellId(4)).unwrap().x_raw, 1);
}

#[test]
fn simultaneous_contact_deaths_match_across_workers_and_restore() {
    let config = SimConfig {
        initial_cells: 128,
        max_cells: 128,
        world: vitagene_world::WorldConfig::new(80, 80, Fx::ONE).with_chunk_size(16),
        light_uniform_raw: 0,
        nutrients_uniform_raw: 0,
        ..SimConfig::default()
    };
    let founders = [
        assemble("GENE Break\n    PUNCTURE R0\nEND\n").unwrap(),
        assemble(REST).unwrap(),
    ];
    let mut positions = Vec::new();
    for pair in 0..64 {
        let (x, y) = (2 + 10 * (pair % 8), 2 + 10 * (pair / 8));
        positions.extend([Vec2::from_ints(x, y), Vec2::from_ints(x + 2, y)]);
    }
    let build =
        || Simulation::new_with_founders_at(config.clone(), &founders, Some(&positions)).unwrap();
    let (mut first, mut parallel) = (build(), build());
    parallel.set_workers(4).unwrap();
    for _ in 0..4 {
        first.step().unwrap();
        parallel.step().unwrap();
        assert_same(&first, &parallel);
    }
    assert_eq!(first.counters.deaths, 64);
    assert_eq!(first.tick_capture.contacts.len(), 64);
    assert_eq!(first.bodies.len(), 64);
    for (index, event) in first.tick_capture.deaths.iter().enumerate() {
        assert_eq!(event.cell_id, (index as u64 + 1) * 2);
    }
    let world_id = crate::host::HOST_WORLD_ID;
    let snapshot = first.to_snapshot_v2_complete(world_id).unwrap();
    let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    for _ in 0..4 {
        first.step().unwrap();
        restored.step().unwrap();
        assert_eq!(
            first.state_root_v2(world_id).unwrap().root(),
            restored.state_root_v2(world_id).unwrap().root()
        );
        assert_eq!(first.tick_capture, restored.tick_capture);
        assert_eq!(first.audit(), restored.audit());
    }
}

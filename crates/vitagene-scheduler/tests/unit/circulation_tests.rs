use super::*;
use crate::config::{CIRCULATION_SELECTOR, PULSE_ENERGY_RAW};
use vitagene_protocol::sim::SIM_TRANSFER_ENERGY;

const Q: i32 = Fx::ONE.raw();

#[test]
fn genevm_grows_a_chain_and_delivers_biomass_beyond_sensor_range() {
    let mut cfg = base_config();
    cfg.set_ruleset_profile(Ruleset::EcologyV11);
    cfg.initial_cells = 17;
    cfg.world = WorldConfig::new(16, 8, Fx::from_int(4)).with_chunk_size(8);
    cfg.cell.initial_energy_raw = 2048 * vitagene_cell::units::U_RAW as i32;
    let genomes: Vec<_> = (0..17).map(|i| {
        let target = match i { 0 => 7, 16 => 9, _ => 8 };
        assemble(&format!("GENE Vessel\n ATTACH R0\n LOAD R1, 0.000091552734375\n LOAD R2, #{target}\n TRANSFER R2, R1, 2\nEND\n")).unwrap()
    }).collect();
    let positions: Vec<_> = (0..17).map(|i| Vec2::from_ints(2 * i + 1, 4)).collect();
    let mut sim = Simulation::new_with_founders_at(cfg, &genomes, Some(&positions)).unwrap();
    let mut events = Vec::new();
    for _ in 0..100 {
        step_checked(&mut sim);
        for event in &sim.tick_capture().transfers {
            assert!(event.bond_id.is_some());
            assert_eq!(event.amount_raw, Q as u64);
            assert_eq!(
                (event.source.raw(), event.target.raw()),
                (events.len() as u64 + 1, events.len() as u64 + 2)
            );
            events.push(event.tick);
        }
    }
    println!(
        "GeneVM chain: bonds={} transfer ticks={events:?}",
        sim.bonds().len()
    );
    assert_eq!(sim.bonds().len(), 16);
    assert_eq!(events.len(), 16);
    assert!(events.windows(2).all(|p| p[0] < p[1]));
    assert_eq!(sim.cells().get(CellId(17)).unwrap().b_raw, 9 * Q);
    assert_eq!(sim.cells().get(CellId(1)).unwrap().b_raw, 7 * Q);
}

fn chain(n: i32) -> (Simulation, Vec<CellId>) {
    let mut cfg = base_config();
    cfg.set_ruleset_profile(Ruleset::EcologyV11);
    let mut sim = Simulation::from_asm(cfg, "GENE Rest\n HALT\nEND\n").unwrap();
    let genome = sim.genomes().iter().next().unwrap().0;
    let ids: Vec<_> = (1..=n)
        .map(|x| sim.spawn_cell_at(genome, Vec2::from_ints(x, 2)).unwrap())
        .collect();
    for pair in ids.windows(2) {
        insert_manual_bond(&mut sim, pair[0], pair[1]);
    }
    (sim, ids)
}

fn open(sim: &Simulation, id: CellId, channel: u8, target: i32) -> ActionEnvelope {
    ActionEnvelope::new(
        sim.tick(),
        id,
        channel.into(),
        ActionIntent::Transfer {
            substance: channel,
            amount: target * Q,
            target: CIRCULATION_SELECTOR,
        },
    )
}

#[test]
fn energy_crosses_sixteen_bonds_one_per_pulse_and_pays_each_hop() {
    let (mut sim, ids) = chain(17);
    let base = sim.config().cell.initial_energy_raw;
    let fee = sim.config().mechanics.transfer_cost_raw;
    set_cell_energy(&mut sim, ids[0], base + PULSE_ENERGY_RAW);
    set_cell_energy(&mut sim, ids[16], base - PULSE_ENERGY_RAW);
    let calls: Vec<_> = ids
        .iter()
        .rev()
        .map(|&id| open(&sim, id, SIM_TRANSFER_ENERGY, 512))
        .collect();
    for (i, pair) in ids.windows(2).enumerate() {
        sim.resolve_action_envelopes(&calls).unwrap();
        assert!(sim.audit().balanced);
        assert_eq!(sim.tick_capture().transfers.len(), i + 1);
        let tr = &sim.tick_capture().transfers[i];
        assert_eq!((tr.source, tr.target), (pair[0], pair[1]));
        assert_eq!(
            tr.amount_raw,
            (PULSE_ENERGY_RAW - (i as i32 + 1) * fee) as u64
        );
        assert_eq!(sim.cells().get(pair[0]).unwrap().energy_raw, base);
    }
    assert_eq!(
        sim.cells().get(ids[16]).unwrap().energy_raw,
        base - 16 * fee
    );
    assert_eq!(
        sim.counters().transfer_energy_spent_raw,
        16 * i64::from(fee)
    );
    sim.resolve_action_envelopes(&calls).unwrap();
    assert_eq!(sim.counters().transfers, 16);
}

#[test]
fn independent_counterflows_reverse_when_the_request_moves() {
    let (mut sim, ids) = chain(17);
    let mut calls = Vec::new();
    for &id in &ids {
        calls.push(open(&sim, id, 2, 8));
        calls.push(open(&sim, id, 3, 4));
    }
    for (a, b) in [(0, 16), (16, 0)] {
        grant_cell_pool(&mut sim, ids[a], ResourceKind::Biomass, Q);
        grant_cell_pool(&mut sim, ids[b], ResourceKind::Biomass, -Q);
        grant_cell_pool(&mut sim, ids[b], ResourceKind::Membrane, Q);
        grant_cell_pool(&mut sim, ids[a], ResourceKind::Membrane, -Q);
        for i in 0..16 {
            let before = sim.tick_capture().transfers.len();
            sim.resolve_action_envelopes(&calls).unwrap();
            let moved = &sim.tick_capture().transfers[before..];
            assert_eq!(moved.len(), 2);
            for tr in moved {
                let (from, to) = if (a == 0) == (tr.substance == 2) {
                    (i, i + 1)
                } else {
                    (16 - i, 15 - i)
                };
                assert_eq!(
                    (tr.source, tr.target, tr.amount_raw),
                    (ids[from], ids[to], Q as u64)
                );
            }
            assert!(sim.audit().balanced);
        }
        for &id in &ids {
            let c = sim.cells().get(id).unwrap();
            assert_eq!((c.b_raw, c.m_raw), (8 * Q, 4 * Q));
        }
        let done = sim.counters().transfers;
        sim.resolve_action_envelopes(&calls).unwrap();
        assert_eq!(sim.counters().transfers, done);
    }
}

#[test]
fn silenced_or_severed_path_stops_and_a_live_loop_reroutes() {
    let (mut sim, ids) = chain(5);
    let calls: Vec<_> = ids.iter().map(|&id| open(&sim, id, 2, 8)).collect();
    grant_cell_pool(&mut sim, ids[0], ResourceKind::Biomass, Q);
    grant_cell_pool(&mut sim, ids[4], ResourceKind::Biomass, -Q);
    let mut silent = calls.clone();
    silent.remove(2);
    sim.resolve_action_envelopes(&silent).unwrap();
    assert_eq!(sim.counters().transfers, 0);
    sim.resolve_action_envelopes(&calls).unwrap();
    assert_eq!(sim.tick_capture().transfers[0].target, ids[1]);
    sim.bonds.remove_between(ids[1], ids[2]).unwrap();
    sim.resolve_action_envelopes(&calls).unwrap();
    assert_eq!(sim.counters().transfers, 1);
    insert_manual_bond(&mut sim, ids[0], ids[3]);
    insert_manual_bond(&mut sim, ids[0], ids[2]);
    for target in [ids[0], ids[3], ids[4]] {
        sim.resolve_action_envelopes(&calls).unwrap();
        assert_eq!(sim.tick_capture().transfers.last().unwrap().target, target);
        assert!(sim.audit().balanced);
    }
    assert_eq!(sim.counters().transfers, 4);
    assert_eq!(sim.cells().get(ids[4]).unwrap().b_raw, 8 * Q);
}

#[test]
fn circulation_protects_replication_and_caps_converging_donors() {
    let (mut sim, ids) = chain(3);
    let [a, b, c] = ids[..] else { unreachable!() };
    sim.cells.get_mut(a).unwrap().lifecycle = vitagene_cell::LifecycleState::Replicating {
        started_tick: sim.tick(),
        genome_len_instructions: 1,
        duration_ticks: 2,
        elapsed_ticks: 0,
        reserved_b_raw: 4 * Q,
        reserved_m_raw: 2 * Q,
    };
    for (channel, stock, ceiling) in [(2, 8, 16), (3, 4, 8)] {
        let calls = [
            open(&sim, a, channel, 1),
            open(&sim, b, channel, ceiling),
            open(&sim, c, channel, 1),
        ];
        for _ in 0..10 {
            sim.resolve_action_envelopes(&calls).unwrap();
            assert!(sim.audit().balanced);
        }
        let r = ResourceKind::from_channel(channel).unwrap();
        assert_eq!(cell_pool(sim.cells().get(b).unwrap(), r), ceiling * Q);
        assert_eq!(cell_pool(sim.cells().get(a).unwrap(), r), stock * Q / 2);
    }
    let next = [
        open(&sim, a, 2, 1),
        open(&sim, b, 2, 16),
        open(&sim, c, 2, 10),
    ];
    let before = sim.counters().transfers;
    sim.resolve_action_envelopes(&next).unwrap();
    assert_eq!(sim.counters().transfers, before);
    assert!(sim.audit().balanced);
}

#[test]
fn old_profile_and_invalid_circulation_intents_cannot_move_resources() {
    for rules in [Ruleset::EcologyV9, Ruleset::EcologyV11] {
        let (mut sim, ids) = chain(2);
        sim.config.set_ruleset_profile(rules);
        for (channel, target) in [(0, 2), (4, 2), (5, 2), (15, 2), (2, 0), (2, -1)] {
            let calls = [
                open(&sim, ids[0], channel, target),
                open(&sim, ids[1], channel, 12),
            ];
            sim.resolve_action_envelopes(&calls).unwrap();
        }
        let calls = [
            open(&sim, ids[0], SIM_TRANSFER_ENERGY, 256),
            open(&sim, ids[1], SIM_TRANSFER_ENERGY, 1024),
        ];
        sim.resolve_action_envelopes(&calls).unwrap();
        assert_eq!(
            sim.counters().transfers,
            u64::from(rules.uses_circulation())
        );
        assert!(sim.audit().balanced);
    }
}

#[test]
fn stronger_request_wins_ties_and_repeated_valves_cannot_double_spend() {
    let (mut sim, ids) = chain(3);
    let mut calls: Vec<_> = ids.iter().map(|&id| open(&sim, id, 2, 8)).collect();
    calls.push(open(&sim, ids[1], 2, 1));
    grant_cell_pool(&mut sim, ids[0], ResourceKind::Biomass, -Q);
    grant_cell_pool(&mut sim, ids[1], ResourceKind::Biomass, 2 * Q);
    grant_cell_pool(&mut sim, ids[2], ResourceKind::Biomass, -2 * Q);
    sim.resolve_action_envelopes(&calls).unwrap();
    assert_eq!(sim.counters().transfers, 1);
    assert_eq!(sim.tick_capture().transfers[0].target, ids[2]);
    assert!(sim.audit().balanced);
    sim.resolve_action_envelopes(&calls).unwrap();
    assert_eq!(sim.tick_capture().transfers[1].target, ids[0]);
    assert_eq!(sim.cells().get(ids[1]).unwrap().b_raw, 8 * Q);
}

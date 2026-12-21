//! ADR-0039. Actual simultaneous requests, including the GeneVM and placement.

use vitagene_core::{CellId, Fx, Vec2};
use vitagene_evolution::OffspringConfig;
use vitagene_genome::assemble;
use vitagene_scheduler::{HOST_WORLD_ID, Ruleset, SimConfig, Simulation};
use vitagene_world::WorldConfig;

const G0: &str = include_str!("../../../../assets/genomes/reference/g0_phototroph.asm");
const PARENTS: u32 = 8;

fn config(rules: Ruleset, seed: u64, slots: u32) -> SimConfig {
    let mut cfg = SimConfig {
        seed,
        initial_cells: PARENTS,
        max_cells: PARENTS + slots,
        // Both light circles together cover the entire 2x2 torus in v6.
        // The physical world is 24x24, leaving room around each parent.
        world: WorldConfig::new(2, 2, Fx::from_int(12)).with_chunk_size(2),
        initial_spacing: Fx::from_int(6),
        nutrients_uniform_raw: Fx::from_int(256).raw(),
        offspring: OffspringConfig::with_mutation(1_000_000),
        ..SimConfig::default()
    };
    cfg.set_ruleset_profile(rules);
    if rules.uses_gas_cycle() {
        cfg.abiotic.carbon_dioxide_uniform_raw = cfg.nutrients_uniform_raw;
        cfg.abiotic.oxygen_uniform_raw = Fx::from_int(4).raw();
    }
    cfg
}

fn first_round(sim: &mut Simulation) -> Vec<u64> {
    for _ in 0..180 {
        sim.step().unwrap();
        if sim.counters().division_attempts > 0 {
            assert!(sim.audit().balanced);
            assert!(sim.reservation_ledger().is_empty());
            return sim
                .tick_capture()
                .divisions
                .iter()
                .map(|d| d.parent_cell_id)
                .collect();
        }
    }
    panic!("no division attempt");
}

#[test]
fn each_of_eight_equal_parents_can_win_the_last_slot() {
    const TRIALS: u64 = 256;
    for rules in [Ruleset::EcologyV5, Ruleset::EcologyV6] {
        let mut wins = [0; PARENTS as usize];
        for seed in 0..TRIALS {
            let mut sim = Simulation::from_asm(config(rules, seed, 1), G0).unwrap();
            let parents = first_round(&mut sim);
            assert_eq!(sim.tick().get(), 104);
            assert_eq!(sim.counters().division_attempts, u64::from(PARENTS));
            assert_eq!(parents.len(), 1);
            wins[(parents[0] - 1) as usize] += 1;
        }
        println!("{rules:?}, single-slot wins, seeds 0..{TRIALS}: {wins:?}");
        if rules == Ruleset::EcologyV5 {
            assert_eq!(wins[0], TRIALS);
        } else {
            let mean = TRIALS / u64::from(PARENTS);
            assert!(wins.into_iter().all(|n| (mean / 2..=2 * mean).contains(&n)));
        }
    }
}

#[test]
fn delaying_equal_parents_changes_the_ticket_order_for_the_same_seed() {
    let mut cfg = config(Ruleset::EcologyV6, 42, 3);
    let mut regular = Simulation::from_asm(cfg.clone(), G0).unwrap();
    cfg.cell.initial_energy_raw /= 2;
    let mut delayed = Simulation::from_asm(cfg, G0).unwrap();
    let early = first_round(&mut regular);
    let late = first_round(&mut delayed);
    assert_eq!(regular.counters().division_attempts, u64::from(PARENTS));
    assert_eq!(delayed.counters().division_attempts, u64::from(PARENTS));
    assert_eq!((regular.tick().get(), delayed.tick().get()), (104, 128));
    assert_eq!(early, [3, 2, 4]);
    assert_eq!(late, [7, 4, 6]);
}

#[test]
fn no_draw_when_full_or_uncontested_and_no_draw_under_old_rules() {
    for rules in [
        Ruleset::Legacy,
        Ruleset::Ecology,
        Ruleset::EcologyV3,
        Ruleset::EcologyV4,
        Ruleset::EcologyV5,
        Ruleset::EcologyV6,
    ] {
        for slots in [0, 1, 3, PARENTS] {
            let mut sim = Simulation::from_asm(config(rules, 42, slots), G0).unwrap();
            let initial_rng = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap().rng;
            let parents = first_round(&mut sim);
            let births = u64::from(slots);
            let rejected = u64::from(PARENTS - slots);
            if rules != Ruleset::EcologyV6 || slots == PARENTS || slots == 0 {
                assert_eq!(parents, (1..=births).collect::<Vec<_>>());
            } else {
                assert_eq!(parents, [3, 2, 4][..slots as usize]);
            }
            assert_eq!(sim.counters().births, births);
            assert_eq!(sim.counters().division_attempts, births + rejected);
            assert_eq!(sim.counters().division_rejections, rejected);
            assert_eq!(
                sim.counters().division_energy_spent_raw,
                i64::from(slots) * i64::from(sim.config().cell.division_cost_raw)
            );
            assert_eq!(sim.reservation_ledger().settled_count(), births);
            assert_eq!(sim.reservation_ledger().released_count(), rejected);
            assert_eq!(sim.cells().len(), sim.config().max_cells as usize);
            for id in 1..=u64::from(PARENTS) {
                let cell = sim.cells().get(CellId(id)).unwrap();
                assert_eq!(cell.is_ready_to_divide(), !parents.contains(&id));
            }
            let rng = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap().rng;
            assert_eq!(rng == initial_rng, births == 0);
            if rules == Ruleset::EcologyV6 {
                let mut old =
                    Simulation::from_asm(config(Ruleset::EcologyV5, 42, slots), G0).unwrap();
                first_round(&mut old);
                assert_eq!(rng, old.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap().rng);
            }
        }
    }
}

#[test]
fn a_snapshot_immediately_before_the_draw_preserves_winners_and_mutations() {
    let cfg = config(Ruleset::EcologyV6, 42, 3);
    let mut original = Simulation::from_asm(cfg.clone(), G0).unwrap();
    let mut replay = Simulation::from_asm(cfg, G0).unwrap();
    let closed = original.gas_inventory().unwrap().closed_sums();
    let expected = first_round(&mut original);
    replay.run_ticks(original.tick().get() - 1).unwrap();
    let snapshot = replay.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(replay.state_hash(), restored.state_hash());
    for sim in [&mut replay, &mut restored] {
        assert_eq!(first_round(sim), expected);
        assert_eq!(sim.tick_capture(), original.tick_capture());
        assert_eq!(sim.state_hash(), original.state_hash());
    }
    for _ in 0..12 {
        original.step().unwrap();
        restored.step().unwrap();
        assert_eq!(original.state_hash(), restored.state_hash());
        assert_eq!(original.counters(), restored.counters());
        assert!(restored.audit().balanced);
        assert_eq!(restored.gas_inventory().unwrap().closed_sums(), closed);
    }
}

#[test]
fn blocked_first_ticket_leaves_the_slot_to_the_other_parent() {
    // The eight fixed neighbors form a closed ring at distance 3 or sqrt(8).
    // Both parents have the same energy and body size in both trials.
    let mut genomes = vec![assemble(G0).unwrap(); 2];
    genomes.resize(10, assemble("GENE Idle\n    HALT\nEND\n").unwrap());
    let mut positions = [
        (6, 6),
        (18, 18),
        (3, 6),
        (9, 6),
        (6, 3),
        (6, 9),
        (4, 4),
        (4, 8),
        (8, 4),
        (8, 8),
    ]
    .map(|(x, y)| Vec2::from_ints(x, y));
    let mut cfg = config(Ruleset::EcologyV6, 42, 1);
    cfg.initial_cells = genomes.len() as u32;
    cfg.max_cells = cfg.initial_cells + 1;
    let mut probe_cfg = cfg.clone();
    probe_cfg.initial_cells = 2;
    probe_cfg.max_cells = 3;
    let mut free =
        Simulation::new_with_founders_at(probe_cfg, &genomes[..2], Some(&positions[..2])).unwrap();
    let winner = first_round(&mut free)[0];
    if winner == 2 {
        positions.swap(0, 1);
    }
    let mut sim = Simulation::new_with_founders_at(cfg, &genomes, Some(&positions)).unwrap();
    let parents = first_round(&mut sim);
    assert_eq!(sim.tick(), free.tick());
    assert_eq!(parents, [3 - winner]);
    assert_eq!(sim.counters().division_attempts, 2);
    assert_eq!(sim.counters().division_rejections, 1);
    assert_eq!(
        sim.counters().division_energy_spent_raw,
        free.counters().division_energy_spent_raw
    );
    assert!(
        sim.cells()
            .get(CellId(winner))
            .unwrap()
            .is_ready_to_divide()
    );
    assert_eq!(
        sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap().rng,
        free.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap().rng
    );
    let child = sim
        .cells()
        .get(CellId(sim.tick_capture().divisions[0].child_cell_id))
        .unwrap();
    for other in sim.cells().iter().filter(|cell| cell.id != child.id) {
        let delta = sim.world().min_image_delta(other.position, child.position);
        let radii = i64::from(other.radius.raw()) + i64::from(child.radius.raw());
        assert!(i64::from(delta.x.raw()).pow(2) + i64::from(delta.y.raw()).pow(2) >= radii.pow(2));
    }
}

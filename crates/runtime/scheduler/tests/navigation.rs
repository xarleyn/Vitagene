//! VIT-238. Controlled navigation trials using only founder programs.
use vitagene_cell::units::{q_raw, u_raw};
use vitagene_core::{CellId, Fx, Vec2};
use vitagene_genevm::ActionIntent;
use vitagene_genome::assemble;
use vitagene_scheduler::{HOST_WORLD_ID, Ruleset, SimConfig, Simulation, TickCapturePlan};
use vitagene_world::WorldConfig;

const SCOUT: &str = include_str!("../../../../assets/genomes/navigation/pathfinder.asm");
const RIDER: &str = include_str!("../../../../assets/genomes/navigation/wake_follower.asm");
const FOOD: &str = "GENE Idle PRIORITY 10\n HALT\nEND";
const GUIDE: CellId = CellId(1);
const PREY: CellId = CellId(2);
const FOLLOWER: CellId = CellId(3);
const SOUTH: u32 = Fx::ONE_RAW as u32 * 5 / 4;

fn config() -> SimConfig {
    let mut cfg = SimConfig {
        world: WorldConfig::new(16, 16, Fx::from_int(8)).with_chunk_size(16),
        light_uniform_raw: 0,
        nutrients_uniform_raw: q_raw(24),
        ..SimConfig::default()
    };
    cfg.set_ruleset_profile(Ruleset::Ecology);
    cfg.offspring.mutation_enabled = false;
    cfg
}

fn start(mut cfg: SimConfig, founders: &[(&str, i32, i32)]) -> Simulation {
    cfg.initial_cells = founders.len() as u32;
    let (programs, positions): (Vec<_>, Vec<_>) = founders
        .iter()
        .map(|&(source, x, y)| (assemble(source).unwrap(), Vec2::from_ints(x, y)))
        .unzip();
    Simulation::new_with_founders_at(cfg, &programs, Some(&positions)).unwrap()
}

fn step(sim: &mut Simulation) {
    sim.step().unwrap();
    assert!(sim.audit().balanced);
    assert_eq!(sim.counters().vm_faults, 0);
}

fn position(sim: &Simulation, id: CellId) -> Vec2 {
    sim.cells().get(id).unwrap().position
}

fn memory(sim: &Simulation) -> u32 {
    sim.vm_state(GUIDE).unwrap().memory_word(0)
}

fn movement(sim: &Simulation) -> u64 {
    sim.career(FOLLOWER).unwrap().counts.movement_raw
}

fn trial(scout: &str, rider: &str) -> Simulation {
    start(
        config(),
        &[(scout, 36, 36), (FOOD, 36, 38), (rider, 32, 36)],
    )
}

#[test]
fn all_four_courses_are_learned_and_recalled_after_losing_the_target() {
    for (quarter, (dx, dy)) in [(1, 0), (0, 1), (-1, 0), (0, -1)].into_iter().enumerate() {
        let basis = Vec2::from_ints(dx, dy);
        let mut sim = start(
            config(),
            &[(SCOUT, 36, 36), (FOOD, 36 + dx * 2, 36 + dy * 2)],
        );
        let code = Fx::ONE_RAW as u32 + quarter as u32 * Fx::ONE_RAW as u32 / 4;
        for tick in 1..=6 {
            step(&mut sim);
            assert_eq!(memory(&sim), if tick < 4 { 0 } else { code });
        }
        assert!(sim.cells().get(PREY).is_none());
        let from = position(&sim, GUIDE);
        for _ in 7..=16 {
            step(&mut sim);
            assert_eq!(memory(&sim), code);
        }
        let distance = position(&sim, GUIDE) - from;
        assert!(distance.dot(basis) > Fx::from_int(9), "{distance:?}");
        assert_eq!(distance.dot(basis.perp()), Fx::ZERO);
    }
}

#[test]
fn reading_the_written_word_reaches_a_second_meal_beyond_sensor_range() {
    // Both arms pay for the same STORE. Only its destination changes.
    let disconnected = SCOUT.replace("STORE R10, [R7 + 0]", "STORE R10, [R7 + 1]");
    for (enabled, source) in [(true, SCOUT), (false, disconnected.as_str())] {
        let mut sim = start(
            config(),
            &[(source, 36, 36), (FOOD, 36, 38), (FOOD, 36, 56)],
        );
        let mut first = 0;
        let mut second = Vec::new();
        for tick in 1..=30 {
            step(&mut sim);
            for hit in &sim.tick_capture().contacts {
                if hit.source == GUIDE && hit.digest && hit.biomass_raw > 0 {
                    if hit.target == PREY {
                        first += hit.biomass_raw;
                    } else {
                        second.push((tick, hit.biomass_raw));
                    }
                }
            }
            if tick == 6 {
                let vm = sim.vm_state(GUIDE).unwrap();
                assert_eq!(vm.memory_word(usize::from(!enabled)), SOUTH);
                assert_eq!(vm.memory_word(usize::from(enabled)), 0);
                assert!(sim.cells().get(PREY).is_none());
            }
        }
        println!(
            "memory={enabled} first={first} second={second:?} at={:?}",
            position(&sim, GUIDE)
        );
        assert_eq!(first, q_raw(6));
        assert_eq!(
            second,
            if enabled {
                vec![(26, q_raw(2))]
            } else {
                vec![]
            }
        );
    }
}

#[test]
fn failed_attempt_and_hungry_success_have_different_receipts() {
    // A genuine dose, but still too far away after disabling the closing stride.
    let stranded = SCOUT.replace("MOVE R2, R10", "MOVE R2, R7");
    let mut missed = start(
        config(),
        &[(&stranded, 36, 36), (FOOD, 36, 39), (RIDER, 32, 36)],
    );
    missed.set_capture_plan(TickCapturePlan {
        instruction_cells: [GUIDE].into(),
    });
    let mut low = config();
    low.cell.initial_energy_raw = u_raw(160);
    let mut hungry = start(low, &[(SCOUT, 36, 36), (FOOD, 36, 38), (RIDER, 32, 36)]);
    for tick in 1..=6 {
        step(&mut missed);
        step(&mut hungry);
        assert!(missed.tick_capture().contacts.is_empty());
        if tick == 2 {
            assert!(missed.tick_capture().entries.iter().any(|entry| matches!(
                entry.intent_action,
                Some(ActionIntent::Digest {
                    target: 2,
                    amount: Fx::ONE_RAW
                })
            )));
            assert_eq!(hungry.tick_capture().contacts[0].biomass_raw, q_raw(2));
        }
    }
    assert_eq!(memory(&missed), 0);
    assert_ne!(memory(&hungry), 0);
    for sim in [&missed, &hungry] {
        assert_eq!(movement(sim), 0);
        assert_eq!(sim.counters().emits, 0);
    }
}

#[test]
fn a_paid_pulse_drives_approach_even_past_a_closer_stranger() {
    let muted = SCOUT.replace("EMIT SIGNAL, R0", "EMIT SIGNAL, R7");
    for (enabled, source) in [(true, SCOUT), (false, muted.as_str())] {
        // The extra stranger is three units to the left of the listener.
        let mut sim = start(
            config(),
            &[
                (source, 36, 36),
                (FOOD, 36, 38),
                (RIDER, 32, 36),
                (FOOD, 29, 36),
            ],
        );
        let start = position(&sim, FOLLOWER);
        let mut before = Fx::ZERO;
        for tick in 1..=6 {
            step(&mut sim);
            if tick == 2 {
                let meal = &sim.tick_capture().contacts[0];
                assert_eq!(
                    (meal.source, meal.target, meal.biomass_raw),
                    (GUIDE, PREY, q_raw(2))
                );
                assert_eq!(sim.counters().emits, 0);
            }
            if tick == 4 {
                assert_eq!(sim.counters().emits, u64::from(enabled));
                assert_eq!(
                    sim.counters().emit_energy_spent_raw,
                    if enabled { i64::from(u_raw(3)) / 2 } else { 0 }
                );
            }
            if tick < 6 {
                assert_eq!(movement(&sim), 0);
                before = (position(&sim, GUIDE) - position(&sim, FOLLOWER)).length();
            }
        }
        let after = (position(&sim, GUIDE) - position(&sim, FOLLOWER)).length();
        let dx = position(&sim, FOLLOWER).x - start.x;
        println!(
            "pulse={enabled} before={before:?} after={after:?} dx={dx:?} cost={}",
            movement(&sim)
        );
        if enabled {
            assert!(dx > Fx::from_ratio(19, 10) && before - after > Fx::from_ratio(18, 10));
            assert_eq!(movement(&sim), u_raw(9) as u64 / 4);
        } else {
            assert_eq!(movement(&sim), 0);
            assert_eq!(dx, Fx::ZERO);
        }
    }
}

#[test]
fn an_unmatched_or_ambiguous_signature_cannot_open_the_helm() {
    // An eight-of-eight relative is another listener, not a guide.
    let twin = SCOUT.replace("07C108C1", "07D108D1");
    let unrelated = SCOUT.replace(
        "01C102C103C104C105C106C107C108C1",
        "01F102F103F104F105F106F107F108F1",
    );
    let second_guide = format!("NONCODING 4B494E31010001C102C103C104C105C106C107C108C1\n{FOOD}");
    for source in [twin.as_str(), unrelated.as_str(), SCOUT] {
        let mut founders = vec![(source, 36, 36), (FOOD, 36, 38), (RIDER, 32, 36)];
        if source == SCOUT {
            founders.push((&second_guide, 28, 36));
        }
        let mut sim = start(config(), &founders);
        for _ in 1..=6 {
            step(&mut sim);
        }
        assert!(sim.vm_state(FOLLOWER).unwrap().registers[5] > 0);
        assert!(sim.counters().emits > 0);
        assert_eq!(movement(&sim), 0);
    }
}

#[test]
fn an_anonymous_beacon_can_be_spoofed_beside_one_matching_relative() {
    let inert = format!("NONCODING 4B494E31010001C102C103C104C105C106C107C108C1\n{FOOD}");
    let decoy = "GENE Flash PRIORITY 40\n LOAD R0, #1\n EMIT SIGNAL, R0\n SILENCE Flash\nEND";
    let mut sim = start(
        config(),
        &[(&inert, 36, 36), (decoy, 32, 41), (RIDER, 32, 36)],
    );
    for tick in 1..=4 {
        step(&mut sim);
        assert!(sim.tick_capture().contacts.is_empty());
        if tick == 2 {
            assert_eq!(sim.tick_capture().signal_emits[0].cell_id, PREY);
        }
    }
    assert_eq!(sim.career(GUIDE).unwrap().counts.signals, 0);
    assert!(movement(&sim) > 0);
    assert!(position(&sim, FOLLOWER).x > Fx::from_int(33));
}

#[test]
fn the_program_is_inherited_but_the_course_is_personal() {
    let mut cfg = config();
    cfg.light_uniform_raw = Fx::ONE_RAW;
    let mut sim = start(
        cfg,
        &[
            (SCOUT, 36, 36),
            (FOOD, 36, 38),
            (RIDER, 32, 36),
            (FOOD, 36, 44),
        ],
    );
    let mut from_guide = false;
    let mut from_follower = false;
    for tick in 1..=150 {
        step(&mut sim);
        for birth in &sim.tick_capture().divisions {
            let parent = CellId(birth.parent_cell_id);
            if parent != GUIDE && parent != FOLLOWER {
                continue;
            }
            let child = CellId(birth.child_cell_id);
            println!("tick={tick} parent={parent:?} child={child:?}");
            assert_eq!(birth.parent_genome_id, birth.child_genome_id);
            assert_eq!(sim.vm_state(child).unwrap().memory_word(0), 0);
            if parent == GUIDE {
                assert_ne!(memory(&sim), 0);
                from_guide = true;
            } else {
                from_follower = true;
            }
        }
        if from_guide && from_follower {
            return;
        }
    }
    panic!("missing offspring, guide={from_guide} follower={from_follower}");
}

#[test]
fn contact_feeding_never_targets_the_guide_even_when_both_are_in_reach() {
    let mut sim = start(
        config(),
        &[(SCOUT, 36, 36), (FOOD, 40, 36), (RIDER, 38, 36)],
    );
    let mut meals = 0;
    for _ in 1..=12 {
        step(&mut sim);
        for bite in &sim.tick_capture().contacts {
            assert_eq!(bite.target, PREY);
            if bite.source == FOLLOWER {
                meals += bite.biomass_raw;
            }
        }
    }
    assert!(meals > 0);
}

#[test]
fn the_listener_sleeps_below_the_floor_and_clears_a_faded_pulse() {
    let weak = SCOUT.replace(
        "EMIT SIGNAL, R0",
        "LOAD R12, 0.00390625\n    EMIT SIGNAL, R12",
    );
    let audible = SCOUT.replace("EMIT SIGNAL, R0", "LOAD R12, 0.125\n    EMIT SIGNAL, R12");
    let mut quiet = trial(&weak, RIDER);
    let mut loud = trial(&audible, RIDER);
    for tick in 1..=60 {
        step(&mut quiet);
        step(&mut loud);
        if tick == 6 {
            assert!(quiet.counters().emits > 0);
            assert_eq!(quiet.vm_state(FOLLOWER).unwrap().registers[5], 0);
            assert!(loud.vm_state(FOLLOWER).unwrap().registers[5] > 0);
        }
    }
    assert_eq!(movement(&quiet), 0);
    assert!(movement(&loud) > 0);
    assert_eq!(loud.vm_state(FOLLOWER).unwrap().registers[5], 0);
}

#[test]
fn falling_signal_is_ignored_even_while_the_guide_is_in_reach() {
    let level = RIDER.replace("CMP R5, R4", "CMP R7, R4");
    let mut edge = trial(SCOUT, RIDER);
    let mut any = trial(SCOUT, &level);
    for _ in 1..=8 {
        step(&mut edge);
        step(&mut any);
    }
    let previous = edge.vm_state(FOLLOWER).unwrap().registers[5];
    let cost = movement(&edge);
    assert_eq!(cost, movement(&any));
    for _ in 9..=10 {
        step(&mut edge);
        step(&mut any);
    }
    let sample = edge.vm_state(FOLLOWER).unwrap().registers[5];
    assert!(sample > 0 && sample < previous);
    assert_eq!(movement(&edge), cost);
    assert!(movement(&any) > cost);
}

#[test]
fn a_checkpoint_keeps_the_course_the_pending_receipt_and_the_signal() {
    let mut original = trial(SCOUT, RIDER);
    for _ in 1..=4 {
        step(&mut original);
    }
    assert_ne!(memory(&original), 0);
    assert_eq!(original.counters().emits, 1);
    let snapshot = original.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let mut copy = Simulation::from_snapshot_v2(&snapshot).unwrap();
    copy.set_workers(2).unwrap();
    for _ in 5..=18 {
        step(&mut original);
        step(&mut copy);
        assert_eq!(original.state_hash(), copy.state_hash());
        assert_eq!(memory(&copy), memory(&original));
    }
    assert!(movement(&copy) > 0);
}

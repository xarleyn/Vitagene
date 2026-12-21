//! VIT-222. Real reference attackers, no artificial damage or resource grants.
use vitagene_cell::units::{q_raw, u_raw};
use vitagene_core::{CellId, Fx, Vec2};
use vitagene_genevm::{ActionIntent, CellActions, GeneVm, SenseInputs, StopReason, VmConfig};
use vitagene_genome::{Channel, Genome, ScanChannel, assemble};
use vitagene_scheduler::{Ruleset, SimConfig, Simulation};
use vitagene_world::WorldConfig;

const NEEDLE: &str = include_str!("../../../../assets/genomes/reference/g19_needle.asm");
const EMBER: &str = include_str!("../../../../assets/genomes/reference/g20_ember.asm");
const SAIL: &str = include_str!("../../../../assets/genomes/defense/sail_guard.asm");
const SKIMMER: &str = include_str!("../../../../assets/genomes/defense/skimmer_guard.asm");
const INERT: &str = "LOAD R14, #0";
const WARD: &str = "REINFORCE R3";
const DODGE: &str = "MOVE R7, R1";
const MEND: &str = "REPAIR R0";

fn control(source: &str) -> String {
    assert!(!source.contains("R14"));
    source
        .replace(WARD, INERT)
        .replace(MEND, INERT)
        .replace(DODGE, INERT)
}

#[derive(Debug, Default)]
struct Outcome {
    founders_alive: usize,
    linked: bool,
    bites: u32,
    damage: i32,
    blocked: i32,
    food: i32,
    energy: i32,
    ward_cost: u64,
    repair_cost: u64,
    movement_cost: u64,
}

fn arena(programs: &[Genome], positions: &[Vec2]) -> Simulation {
    let mut cfg = SimConfig {
        world: WorldConfig::new(64, 64, Fx::ONE).with_chunk_size(16),
        initial_cells: positions.len() as u32,
        light_uniform_raw: Fx::ONE_RAW,
        ..SimConfig::default()
    };
    cfg.set_ruleset_profile(Ruleset::Ecology);
    let sim = Simulation::new_with_founders_at(cfg, programs, Some(positions)).unwrap();
    assert!(sim.cells().iter().all(|cell| cell.energy_raw == u_raw(512)));
    sim
}

fn duel(prey: &str, hunter: &str, pair: bool, hunter_first: bool) -> Outcome {
    let mut positions = if pair {
        vec![Vec2::from_ints(24, 21), Vec2::from_ints(24, 23)]
    } else {
        vec![Vec2::from_ints(24, 22)]
    };
    let mut programs = vec![assemble(prey).unwrap(); positions.len()];
    let index = if hunter_first { 0 } else { positions.len() };
    let hunter_id = CellId(index as u64 + 1);
    let first = CellId(if hunter_first { 2 } else { 1 });
    let second = CellId(first.0 + 1);
    let ids = if pair {
        vec![first, second]
    } else {
        vec![first]
    };
    programs.insert(index, assemble(hunter).unwrap());
    // Start 7.5 units away from the midpoint, beyond the default sensor radius.
    positions.insert(index, Vec2::new(Fx::from_ratio(33, 2), Fx::from_int(22)));
    let mut sim = arena(&programs, &positions);
    let mut result = Outcome::default();
    for _ in 0..180 {
        sim.step().unwrap();
        for hit in &sim.tick_capture().contacts {
            if hit.source == hunter_id && ids.contains(&hit.target) && hit.digest {
                result.bites += 1;
                result.damage += hit.damage_raw;
                result.blocked += hit.mitigated_raw;
                result.food += hit.biomass_raw + hit.membrane_raw;
                result.energy += hit.energy_received_raw;
            }
        }
        assert!(sim.audit().balanced);
    }
    assert_eq!(sim.counters().vm_faults, 0);
    result.linked = pair && sim.bonds().bond_between(first, second).is_some();
    for id in ids {
        let career = sim.career(id).unwrap();
        if career.death.is_none() {
            result.founders_alive += 1;
        }
        result.ward_cost += career.counts.reinforce_raw;
        result.repair_cost += career.counts.repair_raw;
        result.movement_cost += career.counts.movement_raw;
    }
    result
}

#[test]
fn both_turn_orders_and_both_hunters_leave_more_original_defenders_alive() {
    for hunter in [NEEDLE, EMBER] {
        for first in [true, false] {
            for (pair, source) in [(false, SKIMMER), (true, SAIL)] {
                let active = duel(source, hunter, pair, first);
                let inactive = duel(&control(source), hunter, pair, first);
                assert_eq!(inactive.founders_alive, 0, "{inactive:?}");
                assert_eq!((inactive.ward_cost, inactive.repair_cost), (0, 0));
                assert!(active.bites < inactive.bites);
                assert!(active.energy < inactive.energy);
                assert!(active.ward_cost > 0);
                // Ember can take one sail before its first escape. Count only the
                // actual founders and their own bond, never a replacement daughter.
                let intact_pair = pair && !(first && hunter == EMBER);
                assert_eq!(
                    active.founders_alive,
                    1 + usize::from(intact_pair),
                    "{active:?}"
                );
                assert_eq!(active.linked, intact_pair, "{active:?}");
                if intact_pair {
                    // Five two-unit strides per sail, 2.25u per stride.
                    assert_eq!(active.movement_cost, u_raw(45) as u64 / 2);
                    assert!(active.repair_cost > 0);
                }
                if !pair && first {
                    assert_eq!(active.bites, 2);
                    assert_eq!((active.food, active.energy), (q_raw(6), u_raw(288)));
                    assert_eq!((active.damage, active.blocked), (0, q_raw(1) / 4));
                    assert_eq!(active.ward_cost, u_raw(5) as u64);
                    // 90 routine strokes at 0.375u plus three at 2.25u.
                    assert_eq!(active.movement_cost, u_raw(81) as u64 / 2);
                }
            }
        }
    }
}

#[test]
fn a_ward_prevents_damage_but_cannot_replace_the_escape() {
    let no_ward = duel(&SKIMMER.replace(WARD, INERT), NEEDLE, false, true);
    assert_eq!(no_ward.founders_alive, 1);
    assert_eq!((no_ward.food, no_ward.energy), (q_raw(6), u_raw(288)));
    assert_eq!((no_ward.damage, no_ward.blocked), (q_raw(1) / 4, 0));
    assert_eq!(no_ward.repair_cost, u_raw(3) as u64);

    let no_escape = duel(&SKIMMER.replace(DODGE, INERT), NEEDLE, false, true);
    assert_eq!(no_escape.founders_alive, 0);
    assert_eq!(no_escape.bites, 6);
    assert!(no_escape.blocked > 0);
}

#[test]
fn removing_the_sails_wall_exposes_contact_damage() {
    let wall = duel(SAIL, NEEDLE, true, true);
    let bare = duel(&SAIL.replace("WALL 0.125 ", "WALL 0 "), NEEDLE, true, true);
    assert!(wall.bites > 0 && bare.bites > 0);
    assert_eq!(wall.damage, 0);
    assert!(bare.damage > 0);
    assert!(wall.repair_cost > 0);
}

#[test]
fn skimmer_distinguishes_a_stranger_due_east_from_kin_or_empty_water() {
    // A heading of zero is also the empty-scan value. Test real perception.
    for nearby in [None, Some(SAIL), Some(NEEDLE)] {
        let mut programs = vec![assemble(SKIMMER).unwrap()];
        let mut positions = vec![Vec2::from_ints(24, 22)];
        if let Some(other) = nearby {
            programs.push(assemble(other).unwrap());
            positions.push(Vec2::from_ints(26, 22));
        }
        let mut sim = arena(&programs, &positions);
        let cell = CellId(1);
        let sense = sim.sense_inputs(cell).unwrap();
        assert_eq!(sense.scan_value(ScanChannel::NonKinNearestDir), 0);
        let stranger = nearby == Some(NEEDLE);
        assert_eq!(
            sense.scan_value(ScanChannel::NonKinNearestDist) > 0,
            stranger
        );
        for _ in 0..sim.cadence().base_hz / sim.cadence().genevm_hz {
            sim.step().unwrap();
        }
        let costs = &sim.career(cell).unwrap().counts;
        let drift = u_raw(3) as u64 / 8;
        let burst = u_raw(27) as u64 / 4;
        assert_eq!(costs.movement_raw, drift + if stranger { burst } else { 0 });
        assert!(sim.audit().balanced);
    }
}

// Stress the budget by combining first-tick initialization with full stores.
// Both genomes get identical sensor values in each arm, without world feedback.
#[test]
fn guard_control_preserves_work_and_metabolic_intents() {
    for source in [SAIL, SKIMMER] {
        let active = assemble(source).unwrap();
        let inactive = assemble(&control(source)).unwrap();
        let mut vm = GeneVm::with_fuel(VmConfig::default(), u_raw(512));
        let mut other = GeneVm::with_fuel(VmConfig::default(), u_raw(512));
        for (age, stock, energy, light, sail_steps, skimmer_steps) in [
            (1, 16, 2000, 1, 31, 27),
            (12, 16, 2000, 1, 22, 16),
            (18, 8, 512, 0, 17, 10),
        ] {
            let input = SenseInputs::new()
                .with_channel(Channel::Age, q_raw(age))
                .with_channel(Channel::Biomass, q_raw(stock))
                .with_channel(Channel::Energy, q_raw(energy))
                .with_channel(Channel::Light, q_raw(light))
                .with_channel(Channel::Damage, q_raw(1) / 4)
                .with_channel(Channel::Waste, q_raw(2))
                .with_channel(Channel::Neighbors, q_raw(2))
                .with_scan(ScanChannel::NonKinNearestDist, q_raw(2))
                .with_scan(ScanChannel::NonKinNearestDir, q_raw(1) / 2);
            let mut moves = CellActions::new();
            let mut baseline = CellActions::new();
            let run = vm.run_tick(&active, &input, &mut moves);
            let reference = other.run_tick(&inactive, &input, &mut baseline);
            assert_eq!(run.stop_reason, StopReason::AllGenesDone);
            assert_eq!(run.stop_reason, reference.stop_reason);
            assert_eq!(run.faults, 0);
            assert_eq!(reference.faults, 0);
            assert_eq!(
                run.executed_instructions,
                if source == SAIL {
                    sail_steps
                } else {
                    skimmer_steps
                }
            );
            assert_eq!(run.executed_instructions, reference.executed_instructions);
            assert_eq!(run.total_fuel_spent, reference.total_fuel_spent);
            assert_eq!(vm.state.registers, other.state.registers);
            let ordinary: Vec<_> = moves
                .iter()
                .copied()
                .filter(|action| match action {
                    ActionIntent::Reinforce { .. } | ActionIntent::Repair { .. } => false,
                    ActionIntent::Move { distance, .. } => *distance != q_raw(2),
                    _ => true,
                })
                .collect();
            assert_eq!(ordinary, baseline.as_slice());
            assert!(ordinary.contains(&ActionIntent::Convert {
                from: 1 - light as u8,
                to: light as u8,
                amount: q_raw(1),
            }));
            if stock >= 16 {
                assert!(ordinary.ends_with(&[ActionIntent::Replicate, ActionIntent::Divide]));
            }
        }
    }
}

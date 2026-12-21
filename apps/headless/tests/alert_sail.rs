//! VIT-227. One world per program and seed; no interventions after genesis.
//! cargo test --release -p vitagene-headless --test alert_sail -- --ignored --nocapture
#[allow(dead_code)]
#[path = "../src/assets.rs"]
mod assets;
#[allow(dead_code)]
#[path = "../src/scenario_json.rs"]
mod scenario_json;
#[allow(dead_code)]
#[path = "../src/scenario_shared.rs"]
mod scenario_shared;

use assets::AssetResolver;
use scenario_shared::{apply_scenario, load_founders, parse_scenario_str, validate_scenario};
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use vitagene_cell::units::{Q_RAW, U_RAW};
use vitagene_core::{CellId, Fx, Vec2};
use vitagene_genome::assemble;
use vitagene_scheduler::{Ruleset, SimConfig, Simulation};
use vitagene_world::FieldChannel::Toxins;

const INK: &str = include_str!("../../../assets/genomes/defense/ink_sail.asm");
const ALERT: &str = include_str!("../../../assets/genomes/defense/alert_sail.asm");
const RECLAIM: &str = include_str!("../../../assets/genomes/defense/reclaim_sail.asm");
const NEEDLE: &str = include_str!("../../../assets/genomes/reference/g19_needle.asm");
const PHOTO: u8 = 0;
const DETOX: u8 = 6;
const X: usize = 5; // ADR-0009: X in the water and in the cells.
const END: u64 = 130_006;
const SAIL: &str = "ink_sail";
const SAMPLES: &[u64] = &[
    0, 300, 3600, 36000, 60000, 70010, 75056, 80010, 82351, 90010, 120000, 129706, END,
];

#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
enum Arm {
    Ink,
    Alert,
    Recycle,
}
impl Arm {
    fn source(self) -> &'static str {
        match self {
            Arm::Ink => INK,
            Arm::Alert => ALERT,
            Arm::Recycle => RECLAIM,
        }
    }
}

#[test]
fn published_recovery_matches_the_one_instruction_trial() {
    assert_eq!(ALERT.matches("LOAD R15, #0").count(), 1);
    let trial = ALERT.replace("LOAD R15, #0", "CONVERT R0, 5, 0");
    let bytes = |src: &str| assemble(src).unwrap().encode().unwrap();
    assert_eq!(bytes(RECLAIM), bytes(&trial));
}

fn launch(seed: u64, arm: Arm) -> (Simulation, Vec<String>) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let resolver = AssetResolver::new(None, None, None, root.clone());
    let input = resolver
        .load_scenario(root.join("scenarios/filter_bay.json").to_str().unwrap())
        .unwrap();
    let file = parse_scenario_str(&input.source).unwrap();
    validate_scenario(&file).unwrap();
    let mut cfg = SimConfig::default();
    apply_scenario(&mut cfg, &file);
    cfg.seed = seed;
    assert_eq!(cfg.ruleset, Ruleset::EcologyV4);
    assert!(cfg.offspring.mutation_enabled);
    let founders = load_founders(&resolver, None, Some(&file), input.dir.as_deref(), &cfg).unwrap();
    let replacement = arm.source();
    let (programs, names): (Vec<_>, Vec<_>) = founders
        .roster
        .iter()
        .map(|(path, src)| {
            let name = Path::new(path).file_stem().unwrap().to_str().unwrap();
            let source = if name == SAIL {
                assert_eq!(src, INK);
                replacement
            } else {
                src
            };
            (assemble(source).unwrap(), name.to_owned())
        })
        .unzip();
    let sim =
        Simulation::new_with_founders_at(cfg, &programs, founders.positions.as_deref()).unwrap();
    (sim, names)
}

#[derive(Default, Serialize)]
struct Family {
    founders: u64,
    alive: u64,
    births: u64,
    deaths: u64,
    last_birth: Option<u64>,
    last_death: Option<(u64, &'static str)>,
    causes: BTreeMap<&'static str, u64>,
    converted: u64,
    last_conversion: Option<u64>,
    emitted_raw: i64,
    emit_cost_raw: i64,
    armor_cost_raw: i64,
    bitten: u64,
    survived_first_tick: u64,
    fed: u64,
    last_food: Option<u64>,
}

#[derive(Default, Serialize)]
struct Budget {
    water: i64,
    body: i64,
    absorbed: i64,
    converted: i64,
    emitted: i64,
    synthesized: i64,
    returned: i64,
    last_bite: Option<u64>,
    last_photo: Option<u64>,
    last_conversion: Option<u64>,
    last_birth: Option<u64>,
    last_death: Option<(u64, u64, &'static str)>,
    last_emit: Option<u64>,
}

fn run(seed: u64, arm: Arm, end: u64) {
    let (mut sim, names) = launch(seed, arm);
    let mut family = BTreeMap::<&str, Family>::new();
    let mut live = BTreeMap::new();
    for (c, name) in sim.cells().iter().zip(names.iter().cycle()) {
        let f = family.entry(name).or_default();
        f.alive += 1;
        f.founders += 1;
        live.insert(c.id.raw(), (name.as_str(), false));
    }
    assert_eq!(family[SAIL].founders, 8);
    let initial = sim.world().field_total_raw(Toxins);
    let closed = sim.gas_inventory().unwrap().closed_sums();
    let mut budget = Budget::default();
    for t in 0..=end {
        if t > 0 {
            sim.step().unwrap();
        }
        let events = sim.tick_capture();
        let gas = sim.gas_activity();
        for b in &events.divisions {
            let origin = live[&b.parent_cell_id].0;
            assert!(live.insert(b.child_cell_id, (origin, false)).is_none());
            let f = family.get_mut(origin).unwrap();
            f.alive += 1;
            f.births += 1;
            f.last_birth = Some(t);
            budget.last_birth = Some(t);
        }
        for hit in events.contacts.iter().filter(|h| h.digest) {
            budget.last_bite = Some(t);
            let (origin, seen) = live.get_mut(&hit.target.raw()).unwrap();
            if !*seen {
                *seen = true;
                let f = family.get_mut(*origin).unwrap();
                f.bitten += 1;
                f.survived_first_tick += u64::from(sim.cells().get(hit.target).is_some());
            }
        }
        for hit in &gas.bites {
            if hit.fuel_raw + hit.biomass_raw + hit.membrane_raw > 0 {
                let f = family.get_mut(live[&hit.eater.raw()].0).unwrap();
                f.fed += 1;
                f.last_food = Some(t);
            }
        }
        for e in &events.reinforcements {
            family
                .get_mut(live[&e.cell_id.raw()].0)
                .unwrap()
                .armor_cost_raw += e.energy_spent_raw;
        }
        for e in &events.excretions {
            let f = family.get_mut(live[&e.cell_id.raw()].0).unwrap();
            f.emitted_raw += i64::from(e.amount_raw);
            f.emit_cost_raw += e.energy_spent_raw;
            budget.emitted += i64::from(e.amount_raw);
            budget.last_emit = Some(t);
        }
        budget.absorbed += gas.toxin_absorbed_raw;
        for flow in gas.flows.iter().filter(|v| v.amount_raw > 0) {
            if flow.reaction_id == PHOTO {
                budget.last_photo = Some(t);
            }
            if flow.reaction_id == DETOX {
                let f = family
                    .get_mut(live[&flow.cell_id.unwrap().raw()].0)
                    .unwrap();
                assert_eq!(flow.amount_raw, Q_RAW);
                f.converted += 1;
                f.last_conversion = Some(t);
                budget.converted += flow.amount_raw;
                budget.last_conversion = Some(t);
            }
        }
        let mut lost = false;
        for d in &events.deaths {
            let origin = live.remove(&d.cell_id).unwrap().0;
            let f = family.get_mut(origin).unwrap();
            f.alive -= 1;
            f.deaths += 1;
            f.last_death = Some((t, d.cause.name()));
            *f.causes.entry(d.cause.name()).or_default() += 1;
            budget.last_death = Some((t, d.cell_id, d.cause.name()));
            lost |= f.alive == 0;
        }
        // Death and EMIT are the only returns into this closed field. The
        // entire X stock changes only through synthesis or reaction 6.
        let water = sim.world().field_total_raw(Toxins);
        let body = sim.cells().iter().map(|c| i64::from(c.x_raw)).sum::<i64>();
        let returned = water + budget.absorbed - initial - budget.emitted;
        let synthesized = water + body + budget.converted - initial;
        assert!(returned >= budget.returned);
        if events.deaths.is_empty() {
            assert_eq!(returned, budget.returned);
        }
        assert!(synthesized >= budget.synthesized);
        assert_eq!(synthesized % Q_RAW, 0);
        budget.water = water;
        budget.body = body;
        budget.returned = returned;
        budget.synthesized = synthesized;
        if lost || SAMPLES.contains(&t) || t == end {
            let audit = sim.audit();
            assert!(audit.balanced);
            assert_eq!(audit.external_matter_input_raw, 0);
            assert_eq!(audit.matter_decay_sink_raw, 0);
            assert_eq!(sim.gas_inventory().unwrap().closed_sums(), closed);
            assert_eq!(sim.counters().toxin_excreted_raw, budget.emitted);
            assert_eq!(live.len(), sim.cells().len());
            assert_eq!(audit.matter_by_resource[X], water + body);
            for f in family.values() {
                assert_eq!(f.alive + f.deaths, f.founders + f.births);
            }
            println!(
                "\n{}",
                json!({
                    "arm":arm, "seed":seed, "tick":t, "alive":live.len(),
                    "family":family, "budget":budget, "hash":sim.state_hash_hex()
                })
            );
        }
    }
    if arm == Arm::Ink && seed == 42 && end == END {
        // VIT-226: independently read from the paused game.
        assert_eq!(
            sim.state_hash_hex(),
            "f3529b0fd918f4082bb772793d8644e0dd28c89969bcb7cdc1b728e441490c76"
        );
    }
}

#[test]
#[ignore = "VIT-227: compare nine full worlds"]
fn long_trial() {
    let mut matched = false;
    for seed in [42, 43, 44] {
        for arm in [Arm::Ink, Arm::Alert, Arm::Recycle] {
            if std::env::var("ALERT_SEED").is_ok_and(|v| v != seed.to_string())
                || std::env::var("ALERT_ARM").is_ok_and(|v| v != format!("{arm:?}"))
            {
                continue;
            }
            matched = true;
            run(seed, arm, END)
        }
    }
    assert!(
        matched,
        "use ALERT_SEED=42,43,44 and ALERT_ARM=Ink,Alert,Recycle (one value each)"
    );
}

const IDLE: &str = "GENE Still\n    HALT\nEND";

fn arena(size: u32) -> SimConfig {
    let mut cfg = SimConfig::default();
    cfg.set_ruleset_profile(Ruleset::EcologyV4);
    cfg.initial_cells = size;
    cfg.max_cells = size;
    cfg.world.width_cells = 32;
    cfg.world.height_cells = 32;
    cfg.offspring.mutation_enabled = false;
    cfg.nutrients_uniform_raw = Fx::from_int(48).raw();
    cfg.abiotic.oxygen_uniform_raw = Fx::from_int(4).raw();
    cfg.abiotic.carbon_dioxide_uniform_raw = Fx::from_int(48).raw();
    cfg
}

fn pair(first: &str, other: &str, gap: i32, reverse: bool) -> (Simulation, CellId) {
    let cfg = arena(2);
    let mut programs = [first, other].map(|s| assemble(s).unwrap());
    let mut positions = [0, gap].map(|d| {
        Vec2::new(
            Fx::from_ratio(25 + 2 * i64::from(d), 2),
            Fx::from_ratio(33, 2),
        )
    });
    if reverse {
        positions.reverse();
        programs.reverse();
    }
    let sim = Simulation::new_with_founders_at(cfg, &programs, Some(&positions)).unwrap();
    (sim, CellId(if reverse { 2 } else { 1 }))
}

#[test]
fn watch_before_or_after_the_first_bite() {
    for arm in [Arm::Ink, Arm::Alert, Arm::Recycle] {
        for gap in [2, 3, 4, 5, 7] {
            for reverse in [false, true] {
                let (mut sim, id) = pair(arm.source(), NEEDLE, gap, reverse);
                let closed = sim.gas_inventory().unwrap().closed_sums();
                let mut first = None;
                let mut shield = None;
                let mut dose = None;
                let mut release = None;
                let mut convert = None;
                let mut died = None;
                let mut hits = 0;
                let mut charge = 0;
                let mut converted = 0;
                for t in 1..=240 {
                    sim.step().unwrap();
                    for h in &sim.tick_capture().contacts {
                        if h.target == id && h.digest {
                            hits += 1;
                            first.get_or_insert(t);
                        }
                    }
                    if !sim.tick_capture().reinforcements.is_empty() {
                        shield.get_or_insert(t);
                    }
                    if !sim.tick_capture().excretions.is_empty() {
                        release = Some(t);
                    }
                    for f in &sim.gas_activity().flows {
                        if f.reaction_id == DETOX && f.amount_raw > 0 {
                            convert = Some(t);
                            converted += f.amount_raw;
                        }
                    }
                    if let Some(c) = sim.cells().get(id) {
                        if c.x_raw > 0 {
                            dose.get_or_insert(t);
                        }
                        charge = charge.max(c.x_raw);
                    } else {
                        died = Some(t);
                        break;
                    }
                }
                assert!(sim.audit().balanced);
                assert_eq!(closed, sim.gas_inventory().unwrap().closed_sums());
                assert_eq!(sim.counters().vm_faults, 0);
                if arm != Arm::Ink {
                    assert!(sim.audit().matter_by_resource[X] + converted <= Q_RAW);
                    if gap <= 3 {
                        assert_eq!((shield, dose, died), (Some(2), Some(6), None));
                        assert_eq!(hits, 0);
                    }
                    if gap == 4 {
                        assert_eq!(first, Some(40));
                        assert_eq!(died, reverse.then_some(44));
                    }
                }
                let costs = &sim.career(id).unwrap().counts;
                println!(
                    "PAIR {arm:?} gap {gap} hunter_first {reverse} shield {shield:?} dose {dose:?} peak {charge} release {release:?} convert {convert:?} first {first:?} hits {hits} death {died:?} vm {} u move {} u",
                    costs.vm_raw / U_RAW as u64,
                    costs.movement_raw / U_RAW as u64
                );
            }
        }
    }
}

#[test]
fn no_charge_for_a_relative_or_a_distant_stranger() {
    for arm in [Arm::Alert, Arm::Recycle] {
        for (other, gap) in [(ALERT, 2), (IDLE, 4)] {
            let (mut sim, id) = pair(arm.source(), other, gap, false);
            for _ in 0..120 {
                sim.step().unwrap();
                assert_eq!(sim.audit().matter_by_resource[X], 0);
                assert_eq!(sim.counters().reinforces, 0);
            }
            assert!(sim.cells().get(id).is_some());
        }
    }
}

#[test]
fn stranger_after_the_turn_triggers_one_paid_release() {
    // The second visitor is beyond the initial sensor horizon and close
    // to the end of the escape. Neither visitor synthesizes nor takes up X.
    let positions = [(25, 33), (29, 33), (25, 53)]
        .map(|(x, y)| Vec2::new(Fx::from_ratio(x, 2), Fx::from_ratio(y, 2)));
    for arm in [Arm::Alert, Arm::Recycle] {
        let programs = [arm.source(), IDLE, IDLE].map(|s| assemble(s).unwrap());
        let mut sim =
            Simulation::new_with_founders_at(arena(3), &programs, Some(&positions)).unwrap();
        let mut releases = Vec::new();
        for t in 1..=120 {
            sim.step().unwrap();
            for e in &sim.tick_capture().excretions {
                releases.push((t, e.cell_id, i64::from(e.amount_raw), e.energy_spent_raw));
            }
        }
        assert_eq!(releases, vec![(8, CellId(1), Q_RAW, 3 * U_RAW)]);
        assert_eq!(sim.world().field_total_raw(Toxins), Q_RAW);
        assert_eq!(sim.audit().matter_by_resource[X], Q_RAW);
        assert!(sim.audit().balanced);
    }
}

#[test]
fn one_false_alarm_costs_one_portion_and_recovery_spends_oxygen() {
    let plain = ALERT.replace("SYNTHESIZE 5, R0", "LOAD R15, #0");
    let (mut store, id) = pair(ALERT, IDLE, 2, false);
    let (mut control, _) = pair(&plain, IDLE, 2, false);
    let (mut reuse, _) = pair(RECLAIM, IDLE, 2, false);
    for tick in 1..=12 {
        for sim in [&mut control, &mut store, &mut reuse] {
            sim.step().unwrap();
            assert!(sim.audit().balanced);
            assert_eq!(sim.counters().toxin_excretions, 0);
        }
        let a = store.cells().get(id).unwrap();
        let b = reuse.cells().get(id).unwrap();
        let c = control.cells().get(id).unwrap();
        assert_eq!(a.position, b.position);
        assert_eq!(a.position, c.position);
        assert_eq!(i64::from(a.x_raw), if tick < 6 { 0 } else { Q_RAW });
        assert_eq!(
            i64::from(b.x_raw),
            if (6..12).contains(&tick) { Q_RAW } else { 0 }
        );
        if tick == 6 {
            assert_eq!(i64::from(c.energy_raw - a.energy_raw), 8 * U_RAW);
            assert_eq!(i64::from(c.f_raw - a.f_raw), Q_RAW);
        }
        if tick == 12 {
            assert_eq!(i64::from(a.energy_raw - b.energy_raw), 8 * U_RAW);
            assert_eq!(i64::from(b.n_raw - a.n_raw), Q_RAW);
            let held = store.gas_inventory().unwrap();
            let paid = reuse.gas_inventory().unwrap();
            assert_eq!(held.oxygen_raw - paid.oxygen_raw, Q_RAW);
            assert_eq!(paid.carbon_dioxide_raw - held.carbon_dioxide_raw, Q_RAW);
            assert_eq!(store.counters().reinforce_energy_spent_raw, 4 * U_RAW);
        }
    }
}

#[test]
fn same_positions_and_repeatable_start() {
    let (reference, names) = launch(42, Arm::Ink);
    let positions = |s: &Simulation| {
        s.cells()
            .iter()
            .map(|c| (c.id, c.position))
            .collect::<Vec<_>>()
    };
    for arm in [Arm::Ink, Arm::Alert, Arm::Recycle] {
        let (mut sim, labels) = launch(42, arm);
        let (mut repeat, _) = launch(42, arm);
        assert_eq!(sim.config(), reference.config());
        assert_eq!(labels, names);
        assert_eq!(positions(&sim), positions(&reference));
        assert_eq!(sim.audit(), reference.audit());
        sim.run_ticks(300).unwrap();
        repeat.run_ticks(300).unwrap();
        assert_eq!(sim.state_hash(), repeat.state_hash());
        assert!(sim.audit().balanced);
    }
}

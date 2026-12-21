//! VIT-241. Isolate each inherited behaviour and exercise the embedded scenario loader.
#[allow(dead_code)]
#[path = "../src/assets.rs"]
mod assets;
#[allow(dead_code)]
#[path = "../src/scenario_json.rs"]
mod scenario_json;
#[allow(dead_code)]
#[path = "../src/scenario_shared.rs"]
mod scenario_shared;

use assets::{AssetOrigin, AssetResolver};
use scenario_shared::{apply_scenario, load_founders, parse_scenario_str, validate_scenario};
use serde_json::json;
use vitagene_cell::{
    DeathCause,
    units::{q_raw, u_raw},
};
use vitagene_core::{CellId, Fx};
use vitagene_genome::assemble;
use vitagene_scheduler::{Ruleset, SimConfig, Simulation};

const KEEPER: &str = "../genomes/traits/night_keeper.asm";
const BLIND: &str = "../genomes/traits/night_blind.asm";
const FIN: &str = "../genomes/traits/resting_fin.asm";
const RESTLESS: &str = "../genomes/traits/restless_fin.asm";
const PATCHER: &str = "../genomes/traits/patcher.asm";
const BRITTLE: &str = "../genomes/traits/brittle.asm";
const ALL: [&str; 6] = [KEEPER, BLIND, FIN, RESTLESS, PATCHER, BRITTLE];
const FIRST: CellId = CellId(1);
const SECOND: CellId = CellId(2);
const PERIOD: u64 = 300;
const DUSK: u64 = 240;
const STRESS: i32 = q_raw(4);
const RESPIRATION: u8 = 1;

fn launch(roster: &[&str], on: u64, x: i32) -> Simulation {
    let mut recipe = json!({
        "name": "traits",
        "schema_version": 2,
        "ruleset_version": 4,
        "seed": 43,
        "max_cells": 256,
        "initial_cells": roster.len(),
        "founder_spacing_q16": q_raw(64),
        "world_width_cells": 32,
        "world_height_cells": 32,
        "cell_size_q16": q_raw(8),
        "chunk_size": 16,
        "light_cycle": {
            "period_ticks": PERIOD,
            "on_ticks": on,
            "on_level_q16": Fx::ONE_RAW,
            "off_level_q16": 0
        },
        "nutrients_q16": q_raw(48),
        "oxygen_q16": q_raw(4),
        "carbon_dioxide_q16": q_raw(48),
        "toxins_q16": x,
        "initial_fuel_raw": 0,
        "initial_detritus_raw": 0,
        "mutation_enabled": false
    });
    if roster.len() == 1 {
        recipe["genome"] = json!(roster[0]);
    } else {
        recipe["founder_roster"] = json!(roster);
    }
    from_recipe(&recipe, roster, Ruleset::EcologyV4)
}

fn from_recipe(recipe: &serde_json::Value, roster: &[&str], ruleset: Ruleset) -> Simulation {
    let empty = tempfile::tempdir().unwrap();
    let resolver = AssetResolver::new(None, None, None, empty.path().to_owned());
    let file = parse_scenario_str(&recipe.to_string()).unwrap();
    validate_scenario(&file).unwrap();
    let mut cfg = SimConfig::default();
    apply_scenario(&mut cfg, &file);
    assert_eq!(cfg.ruleset, ruleset);
    let inputs = load_founders(&resolver, None, Some(&file), None, &cfg).unwrap();
    assert_eq!(inputs.roster.len(), roster.len());
    let programs = inputs
        .roster
        .iter()
        .zip(roster)
        .map(|((label, source), &path)| {
            let canonical = path.strip_prefix("../").unwrap();
            assert_eq!(label, canonical);
            let asset = resolver.resolve_scenario_genome(path, None).unwrap();
            assert!(matches!(asset.origin, AssetOrigin::Embedded(key) if key == canonical));
            assemble(source).unwrap()
        })
        .collect::<Vec<_>>();
    Simulation::new_with_founders_at(cfg, &programs, inputs.positions.as_deref()).unwrap()
}

fn step(sim: &mut Simulation) {
    sim.step().unwrap();
    assert!(sim.audit().balanced);
    assert_eq!(sim.counters().vm_faults, 0);
    for birth in &sim.tick_capture().divisions {
        assert_eq!(birth.parent_genome_id, birth.child_genome_id);
    }
}

#[test]
fn each_single_founder_passes_its_program_on_and_twins_match_without_the_stressor() {
    for pair in ALL.as_chunks::<2>().0 {
        let mut a = launch(&pair[..1], PERIOD, 0);
        let mut b = launch(&pair[1..], PERIOD, 0);
        let original = a.gas_inventory().unwrap().closed_sums();
        for _ in 1..=PERIOD {
            step(&mut a);
            step(&mut b);
            assert_eq!(a.audit(), b.audit(), "{pair:?}");
            assert_eq!(a.counters().vm_instructions, b.counters().vm_instructions);
            assert_eq!(a.cells().len(), b.cells().len());
        }
        for sim in [&a, &b] {
            assert!(sim.career(FIRST).unwrap().counts.offspring > 0, "{pair:?}");
            assert_eq!(sim.gas_inventory().unwrap().closed_sums(), original);
        }
    }
}

fn at_dusk(pair: &[&str]) -> Simulation {
    let mut sim = launch(pair, DUSK, 0);
    let one = sim.cells().get(FIRST).unwrap().position;
    let two = sim.cells().get(SECOND).unwrap().position;
    assert_eq!((two - one).length(), Fx::from_int(64));
    for _ in 1..DUSK {
        step(&mut sim);
    }
    let a = sim.cells().get(FIRST).unwrap();
    let b = sim.cells().get(SECOND).unwrap();
    assert_eq!(
        (a.energy_raw, a.f_raw, a.b_raw, a.m_raw),
        (b.energy_raw, b.f_raw, b.b_raw, b.m_raw)
    );
    assert_eq!(
        sim.career(FIRST).unwrap().counts,
        sim.career(SECOND).unwrap().counts
    );
    sim
}

#[test]
fn a_dark_reaction_converts_real_fuel_into_an_energy_lead() {
    let mut sim = at_dusk(&[KEEPER, BLIND]);
    let sums = sim.gas_inventory().unwrap().closed_sums();
    assert_eq!(sim.cells().get(FIRST).unwrap().f_raw, q_raw(9) / 2);
    let mut doses = [0i64; 2];
    for _ in DUSK..PERIOD {
        step(&mut sim);
        for flow in &sim.gas_activity().flows {
            if flow.reaction_id == RESPIRATION && flow.failure.is_none() {
                match flow.cell_id {
                    Some(FIRST) => doses[0] += flow.amount_raw,
                    Some(SECOND) => doses[1] += flow.amount_raw,
                    _ => {}
                }
            }
        }
    }
    let a = sim.cells().get(FIRST).unwrap();
    let b = sim.cells().get(SECOND).unwrap();
    println!(
        "night raw energy {:?} fuel {:?} respired {doses:?}",
        [a.energy_raw, b.energy_raw],
        [a.f_raw, b.f_raw]
    );
    assert_eq!(doses, [i64::from(q_raw(4)), 0]);
    assert_eq!((a.f_raw, b.f_raw), (q_raw(1) / 2, q_raw(9) / 2));
    assert_eq!(a.energy_raw - b.energy_raw, u_raw(224));
    assert_eq!(sim.gas_inventory().unwrap().closed_sums(), sums);
}

#[test]
fn the_sleeper_saves_thirty_strokes_and_the_swimmer_reaches_new_water() {
    let mut sim = at_dusk(&[FIN, RESTLESS]);
    let sums = sim.gas_inventory().unwrap().closed_sums();
    let dusk_cost = sim.career(FIRST).unwrap().counts.movement_raw;
    assert!(dusk_cost > 0);
    let origins = [FIRST, SECOND].map(|id| sim.cells().get(id).unwrap().position);
    let mut previous = dusk_cost;
    let mut strokes = 0;
    for _ in DUSK..PERIOD {
        step(&mut sim);
        let cost = sim.career(SECOND).unwrap().counts.movement_raw;
        if cost > previous {
            strokes += 1;
        }
        previous = cost;
    }
    let travel = [FIRST, SECOND]
        .map(|id| sim.cells().get(id).unwrap().position - origins[id.0 as usize - 1]);
    println!(
        "fin strokes {strokes} raw cost {} travel {travel:?}",
        previous - dusk_cost
    );
    assert_eq!(strokes, 30);
    assert_eq!(sim.career(FIRST).unwrap().counts.movement_raw, dusk_cost);
    assert_eq!(previous - dusk_cost, u_raw(135) as u64 / 2);
    assert!(travel[0].length() < Fx::from_int(2));
    assert!(travel[1].length() > Fx::from_int(50));
    assert_eq!(sim.gas_inventory().unwrap().closed_sums(), sums);
}

#[test]
fn the_patcher_spends_energy_and_survives_the_same_exposure() {
    let mut sim = launch(&[PATCHER, BRITTLE], DUSK, STRESS);
    let sums = sim.gas_inventory().unwrap().closed_sums();
    let mut death = None;
    for tick in 1..PERIOD {
        step(&mut sim);
        if tick == 60 {
            let a = sim.cells().get(FIRST).unwrap();
            let b = sim.cells().get(SECOND).unwrap();
            let ca = &sim.career(FIRST).unwrap().counts;
            let cb = &sim.career(SECOND).unwrap().counts;
            assert_eq!(ca.damage_taken_raw, cb.damage_taken_raw);
            assert_eq!((ca.healed_raw, cb.healed_raw), (28708, 0));
            assert_eq!((a.damage_raw, b.damage_raw), (342, 29050));
            assert_eq!(
                u64::try_from(b.energy_raw - a.energy_raw).unwrap(),
                ca.repair_raw
            );
            assert_eq!(cb.repair_raw, 0);
        }
        for event in &sim.tick_capture().deaths {
            if event.cell_id == SECOND.0 {
                death = Some((tick, event.cause));
            }
        }
    }
    let c = &sim.career(FIRST).unwrap().counts;
    println!(
        "repair raw {} healed {} death {death:?}",
        c.repair_raw, c.healed_raw
    );
    assert_eq!(death, Some((167, DeathCause::ToxinDamage)));
    assert!(sim.cells().get(FIRST).is_some());
    assert_eq!(c.repair_raw, 5298);
    assert_eq!(sim.gas_inventory().unwrap().closed_sums(), sums);
}

#[test]
fn all_six_replace_the_roster_of_living_straits_without_changing_the_recipe() {
    let mut recipe: serde_json::Value = serde_json::from_str(include_str!(
        "../../../assets/scenarios/living_straits.json"
    ))
    .unwrap();
    recipe["founder_roster"] = json!(ALL);
    let mut sim = from_recipe(&recipe, &ALL, Ruleset::EcologyV8);
    let sums = sim.gas_inventory().unwrap().closed_sums();
    assert_eq!(sim.cells().len(), 128);
    let mut family = sim
        .cells()
        .iter()
        .enumerate()
        .map(|(i, c)| (c.id.0, i % ALL.len()))
        .collect::<std::collections::BTreeMap<_, _>>();
    for _ in 1..=PERIOD {
        sim.step().unwrap();
        for birth in &sim.tick_capture().divisions {
            family.insert(birth.child_cell_id, family[&birth.parent_cell_id]);
        }
        for death in &sim.tick_capture().deaths {
            family.remove(&death.cell_id);
        }
    }
    let mut alive = [0usize; ALL.len()];
    for index in family.values() {
        alive[*index] += 1;
    }
    println!(
        "mixed t={PERIOD} alive={alive:?} births={} deaths={}",
        sim.counters().births,
        sim.counters().deaths
    );
    assert_eq!(alive.iter().sum::<usize>(), sim.cells().len());
    assert_eq!(alive, [30, 27, 38, 35, 33, 30]);
    assert_eq!((sim.counters().births, sim.counters().deaths), (66, 1));
    assert!(sim.audit().balanced);
    assert_eq!(sim.gas_inventory().unwrap().closed_sums(), sums);
}

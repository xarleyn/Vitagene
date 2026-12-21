//! VIT-222. Isolated Open Lagoon trials, starting at genesis. No world edits.
//! Run with --release --test lagoon_defense -- --ignored --nocapture.
//! VIT222_OUT is a new output directory. VIT222_SEEDS (comma separated),
//! VIT222_SIDE and VIT222_TICKS adjust the paired worlds. The default control
//! is Open Lagoon. VIT222_CONTROL=unarmed uses the same three new programs
//! with the defense instructions neutralized. One JSON line per census.
#![allow(dead_code)]

#[path = "../src/assets.rs"]
mod assets;
#[path = "../src/scenario_json.rs"]
mod scenario_json;
#[path = "../src/scenario_shared.rs"]
mod scenario_shared;

use assets::AssetResolver;
use scenario_shared::{apply_scenario, load_founders, parse_scenario_str, validate_scenario};
use serde::Serialize;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use vitagene_cell::units::{Q_RAW, U_RAW};
use vitagene_core::GenomeId;
use vitagene_genome::assemble;
use vitagene_scheduler::host::{OPEN_LAGOON_ROSTER, REFERENCE_GENOMES};
use vitagene_scheduler::{Ruleset, SimConfig, Simulation};

const FOCUS: [&str; 5] = ["19", "20", "21", "22", "ink_sail"];

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Arm {
    Open,
    Unarmed,
    Guarded,
}

// Keep the probes, markers, idle motion, photosynthesis and instruction
// counts. Replacing only the emission would still release stored X at death.
fn disarm(source: &str, family: &str) -> String {
    let (register, actions, expected): (_, &[_], _) = match family {
        "21" => ("R14", &["MOVE R7, R1", "REINFORCE R3", "REPAIR R0"], 7),
        "22" => ("R14", &["MOVE R7, R1", "REINFORCE R3", "REPAIR R0"], 6),
        "ink_sail" => (
            "R15",
            &[
                "MOVE R2, R6",
                "REINFORCE R0",
                "SYNTHESIZE 5, R0",
                "EMIT TOXINS, R0",
            ],
            7,
        ),
        _ => return source.to_owned(),
    };
    assert!(!source.contains(register));
    let mut result = source.to_owned();
    let noop = format!("LOAD {register}, #0");
    for action in actions {
        result = result.replace(action, &noop);
    }
    assert_eq!(result.matches(&noop).count(), expected);
    assert_eq!(
        assemble(source).unwrap().instruction_count(),
        assemble(&result).unwrap().instruction_count()
    );
    result
}

fn launch(arm: Arm, seed: u64, side: u32) -> (Simulation, Vec<String>) {
    let scenario = match arm {
        Arm::Open => "scenarios/open_lagoon.json",
        _ => "scenarios/guarded_lagoon.json",
    };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let resolver = AssetResolver::new(None, None, None, root.clone());
    let input = resolver
        .load_scenario(root.join(scenario).to_str().unwrap())
        .unwrap();
    let file = parse_scenario_str(&input.source).unwrap();
    validate_scenario(&file).unwrap();
    let mut cfg = SimConfig::default();
    apply_scenario(&mut cfg, &file);
    assert_eq!(cfg.ruleset, Ruleset::Ecology);
    assert_eq!((cfg.initial_cells, cfg.max_cells), (128, 2048));
    assert!(cfg.offspring.mutation_enabled);
    cfg.seed = seed;
    cfg.world.width_cells = side;
    cfg.world.height_cells = side;
    let founders = load_founders(&resolver, None, Some(&file), input.dir.as_deref(), &cfg).unwrap();
    assert_eq!(founders.roster.len(), OPEN_LAGOON_ROSTER.len());
    let mut families = Vec::new();
    let mut genomes = Vec::new();
    for (index, ((path, source), &slot)) in
        founders.roster.iter().zip(OPEN_LAGOON_ROSTER).enumerate()
    {
        let mut family = slot.to_string();
        if arm != Arm::Open {
            let expected = match index {
                6 | 8 | 17 => {
                    assert_eq!(slot, 21);
                    family = "ink_sail".into();
                    "ink_sail.asm"
                }
                0 | 10 | 25 => {
                    assert_eq!(slot, 21);
                    "sail_guard.asm"
                }
                5 => {
                    assert_eq!(slot, 22);
                    "skimmer_guard.asm"
                }
                _ => {
                    let (name, original) = REFERENCE_GENOMES[slot];
                    assert_eq!(source, original, "unexpected genome at slot {index}");
                    &format!("{name}.asm")
                }
            };
            assert!(
                path.ends_with(expected),
                "slot {index}: {path}, expected {expected}"
            );
        }
        genomes.push(if arm == Arm::Unarmed {
            assemble(&disarm(source, &family)).unwrap()
        } else {
            assemble(source).unwrap()
        });
        families.push(family);
    }
    assert!(founders.positions.is_some());
    let sim =
        Simulation::new_with_founders_at(cfg, &genomes, founders.positions.as_deref()).unwrap();
    (sim, families)
}

#[derive(Clone, Copy)]
struct Origin<'a> {
    family: &'a str,
    root: u64,
    genome: GenomeId,
    exact: bool,
}

#[derive(Default, Serialize)]
struct Family {
    founders: u64,
    births: u64,
    deaths: u64,
    causes: BTreeMap<&'static str, u64>,
    last_death: u64,
    digests: u64,
    // At least one of energy, biomass and membrane actually reached the cell.
    fed: u64,
    energy_meals: u64,
    last_energy_meal: u64,
    exact_last_energy_meal: u64,
    received_energy_raw: i64,
    biomass_raw: i64,
    membrane_raw: i64,
    last_meal: u64,
    exact_digests: u64,
    exact_fed: u64,
    exact_last_meal: u64,
    bitten: u64,
    killed_by_digest: u64,
    digest_damage_raw: i64,
    mitigated_bites: u64,
    digest_mitigated_raw: i64,
    reinforces: u64,
    exact_reinforces: u64,
    reinforce_cost_raw: i64,
    other_mitigated_raw: i64,
    x_emits: u64,
    exact_x_emits: u64,
    x_emitted_raw: i64,
    last_x_emit: u64,
    x_cost_raw: i64,
    x_damage_raw: i64,
}

#[derive(Default, Serialize)]
struct Population {
    alive: u64,
    exact: u64,
    exact_with_prey_energy: u64,
    exact_faults: u64,
    roots: BTreeSet<u64>,
}

#[derive(Default, Serialize)]
struct Diet {
    digests: u64,
    fed: u64,
    energy_raw: i64,
    kills: u64,
}

#[derive(Default)]
struct Census<'a> {
    origins: BTreeMap<u64, Origin<'a>>,
    integrations: u64,
    families: BTreeMap<&'a str, Family>,
    by_source_target: BTreeMap<&'a str, BTreeMap<&'a str, Diet>>,
}

impl<'a> Census<'a> {
    fn new(sim: &Simulation, roster: &'a [String]) -> Self {
        let mut census = Self::default();
        for (c, family) in sim.cells().iter().zip(roster.iter().cycle()) {
            let root = c.id.raw();
            census.origins.insert(
                root,
                Origin {
                    family,
                    root,
                    genome: c.genome,
                    exact: true,
                },
            );
            census.families.entry(family).or_default().founders += 1;
        }
        census
    }

    fn observe(&mut self, sim: &Simulation) {
        let tick = sim.tick().get();
        let capture = sim.tick_capture();
        for birth in &capture.divisions {
            let parent = self.origins[&birth.parent_cell_id];
            let child = Origin {
                exact: birth.child_genome_id == parent.genome,
                ..parent
            };
            assert!(self.origins.insert(birth.child_cell_id, child).is_none());
            self.families.get_mut(&parent.family).unwrap().births += 1;
        }
        // Family always follows descent. The "exact" subset uses the genome
        // at the end of the observation tick, including any horizontal edits.
        if self.integrations != sim.counters().hgt_integrations {
            self.integrations = sim.counters().hgt_integrations;
            for c in sim.cells().iter() {
                let origin = self.origins.get_mut(&c.id.raw()).unwrap();
                origin.exact = origin.genome == c.genome;
            }
            for d in &capture.deaths {
                let origin = self.origins.get_mut(&d.cell_id).unwrap();
                origin.exact = origin.genome == d.genome_id;
            }
        }
        for hit in &capture.contacts {
            let actor = self.origins[&hit.source.raw()];
            let victim = self.origins[&hit.target.raw()];
            let target = self.families.get_mut(&victim.family).unwrap();
            // Contact mitigation is REINFORCE only, after wall and pigment.
            if !hit.digest {
                target.other_mitigated_raw += i64::from(hit.mitigated_raw);
                continue;
            }
            target.bitten += 1;
            target.killed_by_digest += u64::from(hit.ruptured);
            target.digest_damage_raw += i64::from(hit.damage_raw);
            target.mitigated_bites += u64::from(hit.mitigated_raw > 0);
            target.digest_mitigated_raw += i64::from(hit.mitigated_raw);
            let fed = hit.energy_received_raw > 0 || hit.biomass_raw > 0 || hit.membrane_raw > 0;
            let row = self.families.get_mut(&actor.family).unwrap();
            row.digests += 1;
            row.fed += u64::from(fed);
            row.received_energy_raw += i64::from(hit.energy_received_raw);
            row.biomass_raw += i64::from(hit.biomass_raw);
            row.membrane_raw += i64::from(hit.membrane_raw);
            row.exact_digests += u64::from(actor.exact);
            row.exact_fed += u64::from(actor.exact && fed);
            if hit.energy_received_raw > 0 {
                row.energy_meals += 1;
                row.last_energy_meal = tick;
                if actor.exact {
                    row.exact_last_energy_meal = tick;
                }
            }
            if fed {
                row.last_meal = tick;
                if actor.exact {
                    row.exact_last_meal = tick;
                }
            }
            let pair = self
                .by_source_target
                .entry(actor.family)
                .or_default()
                .entry(victim.family)
                .or_default();
            pair.digests += 1;
            pair.fed += u64::from(fed);
            pair.energy_raw += i64::from(hit.energy_received_raw);
            pair.kills += u64::from(hit.ruptured);
        }
        for event in &capture.reinforcements {
            let origin = self.origins[&event.cell_id.raw()];
            let row = self.families.get_mut(&origin.family).unwrap();
            row.reinforces += 1;
            row.exact_reinforces += u64::from(origin.exact);
            row.reinforce_cost_raw += event.energy_spent_raw;
        }
        for event in &capture.excretions {
            let origin = self.origins[&event.cell_id.raw()];
            let row = self.families.get_mut(&origin.family).unwrap();
            row.x_emits += 1;
            row.last_x_emit = tick;
            row.exact_x_emits += u64::from(origin.exact);
            row.x_emitted_raw += i64::from(event.amount_raw);
            row.x_cost_raw += event.energy_spent_raw;
        }
        for event in &capture.damage {
            let origin = self.origins[&event.cell_id.raw()];
            let row = self.families.get_mut(&origin.family).unwrap();
            row.other_mitigated_raw += i64::from(event.reinforcement_mitigated_raw);
            if event.kind == vitagene_scheduler::DamageKind::Toxin {
                row.x_damage_raw += i64::from(event.applied_raw);
            }
        }
        // Include actions by cells which also died this tick.
        for death in &capture.deaths {
            let origin = self.origins.remove(&death.cell_id).unwrap();
            assert_eq!(origin.exact, origin.genome == death.genome_id);
            let row = self.families.get_mut(&origin.family).unwrap();
            row.deaths += 1;
            row.last_death = tick;
            *row.causes.entry(death.cause.name()).or_default() += 1;
        }
    }

    fn sample(&self, sim: &Simulation) -> serde_json::Value {
        let mut live = BTreeMap::<&str, Population>::new();
        for c in sim.cells().iter() {
            let origin = self.origins[&c.id.raw()];
            let pop = live.entry(origin.family).or_default();
            pop.alive += 1;
            pop.roots.insert(origin.root);
            assert_eq!(origin.exact, c.genome == origin.genome);
            if origin.exact {
                pop.exact += 1;
                pop.exact_with_prey_energy +=
                    u64::from(sim.career(c.id).unwrap().counts.prey_energy_raw > 0);
                pop.exact_faults += u64::from(sim.vm_state(c.id).unwrap().faults);
            }
        }
        for (slot, row) in &self.families {
            assert_eq!(
                row.founders + row.births,
                row.deaths + live.entry(*slot).or_default().alive
            );
        }
        let audit = sim.audit();
        assert!(audit.balanced, "{audit:?}");
        assert_eq!(audit.external_matter_input_raw, 0);
        assert_eq!(audit.matter_total_raw, audit.matter_initial_raw);
        let c = sim.counters();
        let rows = self.families.values();
        assert_eq!(c.births, rows.clone().map(|r| r.births).sum::<u64>());
        assert_eq!(c.deaths, rows.clone().map(|r| r.deaths).sum::<u64>());
        assert_eq!(c.digests, rows.clone().map(|r| r.digests).sum::<u64>());
        assert_eq!(c.digests, rows.clone().map(|r| r.bitten).sum::<u64>());
        assert_eq!(
            c.digest_damage_applied_raw,
            rows.clone().map(|r| r.digest_damage_raw).sum::<i64>()
        );
        assert_eq!(
            c.reinforces,
            rows.clone().map(|r| r.reinforces).sum::<u64>()
        );
        assert_eq!(
            c.reinforce_energy_spent_raw,
            rows.clone().map(|r| r.reinforce_cost_raw).sum::<i64>()
        );
        assert_eq!(
            c.damage_mitigated_raw,
            rows.clone()
                .map(|r| r.digest_mitigated_raw + r.other_mitigated_raw)
                .sum::<i64>()
        );
        assert_eq!(
            c.toxin_excretions,
            rows.clone().map(|r| r.x_emits).sum::<u64>()
        );
        assert_eq!(
            c.toxin_excreted_raw,
            rows.clone().map(|r| r.x_emitted_raw).sum::<i64>()
        );
        assert_eq!(
            c.toxin_excretion_energy_spent_raw,
            rows.clone().map(|r| r.x_cost_raw).sum::<i64>()
        );
        assert_eq!(
            c.toxin_damage_raw,
            rows.map(|r| r.x_damage_raw).sum::<i64>()
        );
        json!({
            "tick":sim.tick().get(), "hash":sim.state_hash_hex(), "alive":sim.cells().len(),
            "live": live, "cumulative":self.families, "by_source_target":self.by_source_target,
            "digests":c.digests, "reinforces":c.reinforces, "x_emits":c.toxin_excretions,
            "faults":c.vm_faults, "bonds":sim.bonds().len(), "hgt_integrations": self.integrations,
            "matter_raw":audit.matter_total_raw, "external_matter_raw":audit.external_matter_input_raw,
            "energy_input_raw":audit.external_energy_input_raw, "heat_raw":audit.heat_raw,
            "matter_residual_raw":audit.matter_residual_raw, "energy_residual_raw":audit.energy_residual_raw,
        })
    }
}

#[test]
fn census_attributes_actions_without_changing_the_simulation() {
    for arm in [Arm::Open, Arm::Unarmed, Arm::Guarded] {
        let (mut observed, roster) = launch(arm, 42, 64);
        let mut census = Census::new(&observed, &roster);
        for _ in 0..60 {
            observed.step().unwrap();
            census.observe(&observed);
        }
        census.sample(&observed);
        assert!(census.families["19"].fed + census.families["20"].fed > 0);
        assert_eq!(
            observed.counters().toxin_excreted_raw > 0,
            arm == Arm::Guarded
        );
        assert_eq!(observed.counters().reinforces > 0, arm == Arm::Guarded);
        if arm == Arm::Guarded {
            assert!(census.families["ink_sail"].x_emitted_raw > 0);
            let (mut untouched, _) = launch(arm, 42, 64);
            untouched.run_ticks(observed.tick().get()).unwrap();
            assert_eq!(observed.state_hash(), untouched.state_hash());
        }
    }
}

#[test]
#[ignore = "VIT-222, set VIT222_OUT"]
fn lagoon_defense() {
    let out = PathBuf::from(env::var_os("VIT222_OUT").expect("set VIT222_OUT"));
    let ticks: u64 = env::var("VIT222_TICKS")
        .unwrap_or_else(|_| "36000".into())
        .parse()
        .unwrap();
    let side: u32 = env::var("VIT222_SIDE")
        .unwrap_or_else(|_| "512".into())
        .parse()
        .unwrap();
    let seeds = env::var("VIT222_SEEDS").unwrap_or_else(|_| "42,43,44".into());
    assert!((1..=1_000_000).contains(&ticks) && (48..=512).contains(&side));
    let control = match env::var("VIT222_CONTROL").as_deref() {
        Ok("unarmed") => Arm::Unarmed,
        Ok("open") | Err(env::VarError::NotPresent) => Arm::Open,
        _ => panic!("VIT222_CONTROL must be open or unarmed"),
    };
    fs::create_dir_all(&out).unwrap();
    for seed in seeds.split(',').map(|s| s.trim().parse::<u64>().unwrap()) {
        let mut start = None;
        for (label, arm) in [("control", control), ("variant", Arm::Guarded)] {
            let (mut sim, roster) = launch(arm, seed, side);
            let positions: Vec<_> = sim.cells().iter().map(|c| (c.id, c.position)).collect();
            let actual = (positions, sim.audit(), sim.config().clone());
            assert_eq!(start.get_or_insert_with(|| actual.clone()), &actual);
            let mut census = Census::new(&sim, &roster);
            let mut file = File::create_new(out.join(format!("{seed}-{label}.jsonl"))).unwrap();
            let day = sim.config().light_cycle.unwrap().period_ticks;
            writeln!(
                file,
                "{}",
                json!({
                    "recipe":arm, "origin":"ScenarioDirected", "seed":seed, "side":side,
                    "arm":label, "ticks":ticks, "day":day, "genesis":sim.genesis_digest_hex(),
                    "u_raw":U_RAW, "q_raw":Q_RAW,
                })
            )
            .unwrap();
            writeln!(file, "{}", census.sample(&sim)).unwrap();
            for tick in 1..=ticks {
                sim.step().unwrap();
                census.observe(&sim);
                if tick.is_multiple_of(day) || tick == 10_000 || tick == ticks {
                    let row = census.sample(&sim);
                    writeln!(file, "{row}").unwrap();
                    let focus = FOCUS.map(|g| row["live"][g]["alive"].as_u64().unwrap_or_default());
                    eprintln!(
                        "{seed} {label} {tick} G19..22/ink {focus:?} bites={} reinforce={} X={}",
                        row["digests"], row["reinforces"], row["x_emits"]
                    );
                }
            }
        }
    }
}

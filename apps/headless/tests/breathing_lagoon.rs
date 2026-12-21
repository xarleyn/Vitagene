//! VIT-213/218/220. Exercise the same parser and founder loader as the desktop.
#![allow(dead_code)]

#[path = "../src/assets.rs"]
mod assets;
#[path = "../src/scenario_json.rs"]
mod scenario_json;
#[path = "../src/scenario_shared.rs"]
mod scenario_shared;

use assets::AssetResolver;
use scenario_shared::{
    FounderLoad, ScenarioFile, apply_scenario, load_founders, parse_scenario_str, validate_scenario,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use vitagene_core::{CellId, Fx};
use vitagene_genome::assemble;
use vitagene_scheduler::{GasFailure, Ruleset, SimConfig, Simulation};
use vitagene_world::FieldChannel;

// One (founder id, reference programme) per family in the shipped roster.
const REPRESENTATIVES: [(u64, u8); 4] = [(1, 23), (2, 25), (4, 22), (10, 24)];

fn configured(file: &ScenarioFile) -> Result<SimConfig, String> {
    validate_scenario(file)?;
    let mut config = SimConfig::default();
    apply_scenario(&mut config, file);
    config.validate().map_err(|e| e.to_string())?;
    Ok(config)
}

fn parse(input: &str) -> Result<SimConfig, String> {
    configured(&parse_scenario_str(input)?)
}

#[test]
fn finite_gas_settings_require_explicit_rules_and_validate_both_channels() {
    let patch = r#"{"count":1,"radius":2,"inside_q16":1,"outside_q16":0}"#;
    for gas in ["oxygen", "carbon_dioxide"] {
        let diffusion = format!("{gas}_diffusion_q16");
        let patches = format!("{gas}_patches");
        for prefix in [
            "",
            r#""ruleset_version":1,"#,
            r#""ruleset_version":2,"#,
            r#""ruleset_version":3,"#,
        ] {
            assert!(parse(&format!(r#"{{{prefix}"{diffusion}":0}}"#)).is_err());
            assert!(parse(&format!(r#"{{{prefix}"{patches}":{patch}}}"#)).is_err());
        }
        for rate in [-1, 65537] {
            assert!(parse(&format!(r#"{{"ruleset_version":4,"{diffusion}":{rate}}}"#)).is_err());
        }
        assert!(parse(&format!(r#"{{"ruleset_version":4,"{gas}_q16":-1}}"#)).is_err());
        for pattern in [
            patch.replace("count\":1", "count\":0"),
            patch.replace("count\":1", "count\":4294967295"),
            patch.replace("radius\":2", "radius\":0"),
            patch.replace("inside_q16\":1", "inside_q16\":-1"),
            patch.replace("outside_q16\":0", "outside_q16\":-1"),
        ] {
            assert!(parse(&format!(r#"{{"ruleset_version":4,"{patches}":{pattern}}}"#)).is_err());
        }
    }
    let legacy = parse(r#"{"schema_version":2,"o2_q16":123,"co2_q16":321}"#).unwrap();
    assert_eq!(legacy.ruleset, Ruleset::Ecology);
    assert_eq!(
        (
            legacy.abiotic.oxygen_uniform_raw,
            legacy.abiotic.carbon_dioxide_uniform_raw
        ),
        (123, 321)
    );
    let input = format!(
        r#"{{
        "schema_version":2,"ruleset_version":4,"seed":45,
        "oxygen_diffusion_q16":65536,"carbon_dioxide_diffusion_q16":0,
        "oxygen_patches":{patch},
        "carbon_dioxide_patches":{{"seed":67,"count":3,"radius":1,"inside_q16":0,"outside_q16":32000}}
    }}"#
    );
    let v4 = parse(&input).unwrap();
    assert_eq!(v4.abiotic.oxygen_patches.unwrap().seed, 45);
    assert_eq!(v4.abiotic.carbon_dioxide_patches.unwrap().seed, 67);
    assert_eq!(v4.chemistry.diffusion_rate(FieldChannel::Oxygen), Fx::ONE);
    assert_eq!(
        v4.chemistry.diffusion_rate(FieldChannel::CarbonDioxide),
        Fx::ZERO
    );
}

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets")
}

fn lagoon(root: PathBuf) -> (SimConfig, FounderLoad) {
    const SCENARIO: &str = "scenarios/breathing_lagoon.json";
    let on_disk = root.join(SCENARIO).is_file();
    let resolver = AssetResolver::new(None, None, None, root);
    let loaded = resolver.load_scenario(SCENARIO).unwrap();
    assert_eq!(loaded.dir.is_some(), on_disk);
    let file = parse_scenario_str(&loaded.source).unwrap();
    let config = configured(&file).unwrap();
    assert_eq!(config.ruleset, Ruleset::EcologyV4);
    let period = config.light_cycle.unwrap().period_ticks;
    assert_eq!(file.ticks, Some(60 * period));
    assert_eq!(config.initial_detritus_raw_per_cell, 0);
    let founders =
        load_founders(&resolver, None, Some(&file), loaded.dir.as_deref(), &config).unwrap();
    (config, founders)
}

fn launch(config: SimConfig, founders: &FounderLoad) -> Simulation {
    let genomes: Vec<_> = founders
        .roster
        .iter()
        .map(|(_, source)| assemble(source))
        .collect::<Result<_, _>>()
        .unwrap();
    Simulation::new_with_founders_at(config, &genomes, founders.positions.as_deref()).unwrap()
}

#[test]
fn packaged_and_repository_lagoon_start_identically() {
    let dir = tempfile::TempDir::new().unwrap();
    let (disk, files) = lagoon(repository());
    let (packaged, embedded) = lagoon(dir.path().to_path_buf());
    assert_eq!(
        launch(disk, &files).state_hash(),
        launch(packaged, &embedded).state_hash()
    );
}

#[test]
fn individual_founders_pay_for_life_and_cannot_graze_empty_water() {
    let (mut config, files) = lagoon(repository());
    config.initial_cells = 1;
    config.offspring.mutation_enabled = false;
    let day = config.light_cycle.unwrap().period_ticks;
    for (name, needs_food) in [
        ("g23_meadow.asm", false),
        ("g24_bough.asm", false),
        ("g25_grazer.asm", true),
        ("g22_skimmer.asm", false),
    ] {
        let (_, source) = files
            .roster
            .iter()
            .find(|(path, _)| path.ends_with(name))
            .unwrap();
        let mut sim = Simulation::from_asm(config.clone(), source).unwrap();
        let inventory = sim.gas_inventory().unwrap();
        sim.run_ticks(day).unwrap();
        let counts = sim.counters();
        println!(
            "{name} day=1 live={} births={} moves={} reactions={} vm_raw={} maintenance_raw={} bonds={} oxygen_change_raw={}",
            sim.cells().len(),
            counts.births,
            counts.moves,
            counts.metabolic_applied,
            counts.vm_energy_spent_raw,
            counts.maintenance_paid_raw,
            sim.bonds().len(),
            sim.gas_inventory().unwrap().oxygen_raw - inventory.oxygen_raw
        );
        assert_eq!(counts.vm_faults, 0, "{name}");
        assert_eq!(counts.digests, 0, "{name}");
        assert!(
            counts.vm_energy_spent_raw > 0 && counts.maintenance_paid_raw > 0,
            "{name}"
        );
        assert_eq!(
            sim.gas_inventory().unwrap().closed_sums(),
            inventory.closed_sums()
        );
        assert!(sim.audit().balanced);
        if needs_food {
            assert!(counts.moves > 0 && sim.cells().is_empty());
        } else {
            assert!(counts.births > 0, "{name}");
            assert!(sim.gas_inventory().unwrap().oxygen_raw > inventory.oxygen_raw);
        }
    }
}

#[test]
fn lagoon_grows_branches_and_cycles_real_food() {
    let (config, files) = lagoon(repository());
    let mut sim = launch(config, &files);
    let closed = sim.gas_inventory().unwrap().closed_sums();
    let cycle = sim.config().light_cycle.unwrap();
    let mut branch = None;
    let mut graze = None;
    let mut regrown = None;
    let mut respired = None;
    let mut recycled = None;
    let mut decomposed = None;
    let mut night_reserve = None;
    let mut low_oxygen = None;
    let mut night_breaths = 0;
    let mut split = None;
    let [meadow, grazer, skimmer, bough] =
        REPRESENTATIVES.map(|(id, _)| sim.cells().get(CellId(id)).unwrap().genome);
    let mut damage = BTreeMap::new();
    let mut took_fuel = BTreeSet::new();
    for tick in 1..=cycle.period_ticks * 2 {
        sim.step().unwrap();
        let dark = cycle.level_raw_at(sim.tick()) == 0;
        if branch.is_none()
            && let Some(cell) = sim
                .cells()
                .iter()
                .find(|c| c.genome == bough && c.bond_slots.iter().flatten().count() >= 3)
        {
            branch = Some((
                tick,
                cell.id,
                sim.world().world_to_cell(cell.position).unwrap(),
            ));
        }
        if split.is_none()
            && let Some(cell) = sim
                .cells()
                .iter()
                .find(|c| c.genome == meadow && c.birth_depth > 0)
        {
            split = Some((
                tick,
                cell.id,
                sim.world().world_to_cell(cell.position).unwrap(),
            ));
        }
        for bite in &sim.gas_activity().bites {
            if sim
                .cells()
                .get(bite.eater)
                .is_none_or(|c| c.genome != grazer)
            {
                continue;
            }
            if bite.fuel_raw > 0 {
                took_fuel.insert(bite.eater);
            }
            if let Some(cell) = sim.cells().get(bite.donor)
                && (cell.genome == meadow || cell.genome == bough)
                && bite.biomass_raw + bite.membrane_raw > 0
            {
                graze.get_or_insert((tick, bite.eater, bite.donor, bite.x, bite.y));
                damage
                    .entry(bite.donor)
                    .or_insert((tick, cell.b_raw + cell.m_raw, bite.x, bite.y));
            }
        }
        for flow in &sim.gas_activity().flows {
            if dark
                && flow.failure == Some(GasFailure::Oxygen)
                && let Some(id) = flow.cell_id
                && let Some(cell) = sim.cells().get(id)
                && match flow.reaction_id {
                    1 => cell.f_raw >= Fx::ONE.raw(),
                    2 => cell.d_raw >= Fx::ONE.raw(),
                    _ => false,
                }
            {
                low_oxygen.get_or_insert((tick, flow.cell_id, flow.x, flow.y, flow.reaction_id));
            }
            if flow.amount_raw == 0 {
                continue;
            }
            if dark && flow.reaction_id == 1 {
                night_breaths += 1;
            }
            if flow.reaction_id == 7 && flow.cell_id.is_none() {
                decomposed.get_or_insert((tick, flow.x, flow.y));
            }
            if let Some(id) = flow.cell_id
                && let Some(cell) = sim.cells().get(id)
            {
                match flow.reaction_id {
                    0 if let Some(&(bitten, stock, x, y)) = damage.get(&id)
                        && tick > bitten
                        && cell.b_raw + cell.m_raw > stock =>
                    {
                        regrown.get_or_insert((
                            bitten,
                            tick,
                            id,
                            x,
                            y,
                            flow.x,
                            flow.y,
                            stock,
                            cell.b_raw + cell.m_raw,
                        ));
                    }
                    1 if took_fuel.contains(&id) => {
                        respired.get_or_insert((tick, id, flow.x, flow.y));
                    }
                    1 if dark && cell.genome == bough => {
                        night_reserve.get_or_insert((tick, id, flow.x, flow.y));
                    }
                    2 if cell.genome == skimmer => {
                        recycled.get_or_insert((tick, id, flow.x, flow.y));
                    }
                    _ => {}
                }
            }
        }
        if tick % cycle.period_ticks == 0 {
            assert_eq!(sim.gas_inventory().unwrap().closed_sums(), closed);
            assert!(sim.audit().balanced);
        }
        if tick == cycle.period_ticks {
            // Same day-one state as the CLI run in breathing-lagoon-genomes.md.
            assert_eq!(
                sim.state_hash_hex(),
                "c86b24aab143173bf0bda4eaf4d55cf0b8ae4c2bd9ece184c55fd759f8ec14b2"
            );
        }
    }
    println!(
        "branch={branch:?} split={split:?} graze={graze:?} regrown={regrown:?} fuel_respired={respired:?} recycled={recycled:?} low_oxygen={low_oxygen:?} night_breaths={night_breaths}"
    );
    println!("night_reserve={night_reserve:?} field_decomposition={decomposed:?}");
    assert!(branch.is_some() && split.is_some());
    assert!(graze.is_some() && regrown.is_some());
    assert!(respired.is_some() && recycled.is_some());
    assert!(low_oxygen.is_some() && night_reserve.is_some() && night_breaths > 0);
    assert!(decomposed.is_some() && sim.counters().decomposition_processed_raw > 0);
}

#[test]
fn linking_control_starts_at_the_same_positions_without_bonds() {
    let (mut config, mut files) = lagoon(repository());
    config.offspring.mutation_enabled = false;
    let mut linked = launch(config.clone(), &files);
    // Keep an instruction in the same slot and leave the other genes unchanged.
    let mut changes = 0;
    for (_, source) in &mut files.roster {
        if !source.contains("ATTACH R1") {
            continue;
        }
        assert!(!source.contains("R7"));
        changes += source.matches("ATTACH R1").count();
        *source = source.replace("ATTACH R1", "LOAD R7, #0");
    }
    assert_eq!(changes, 5);
    let mut control = launch(config, &files);
    assert_eq!(
        control
            .cells()
            .iter()
            .map(|c| c.position)
            .collect::<Vec<_>>(),
        linked
            .cells()
            .iter()
            .map(|c| c.position)
            .collect::<Vec<_>>()
    );
    assert_eq!(control.gas_inventory(), linked.gas_inventory());
    control.run_ticks(60).unwrap();
    linked.run_ticks(60).unwrap();
    println!(
        "tick=60 linked={} without_attach={}",
        linked.bonds().len(),
        control.bonds().len()
    );
    assert!(control.bonds().is_empty());
    assert!(!linked.bonds().is_empty());
    assert!(control.audit().balanced && linked.audit().balanced);
}

#[test]
fn offspring_and_food_are_accounted_for_by_founder_program_and_genome() {
    let (config, files) = lagoon(repository());
    let mut sim = launch(config, &files);
    let founders = REPRESENTATIVES.map(|(id, _)| sim.career(CellId(id)).unwrap().genome.clone());
    let mut meals = BTreeMap::<u64, [i64; 3]>::new();
    for _ in 0..2 * sim.config().light_cycle.unwrap().period_ticks {
        sim.step().unwrap();
        for flow in &sim.gas_activity().flows {
            if let Some(cell) = flow.cell_id {
                match flow.reaction_id {
                    0 => meals.entry(cell.0).or_default()[0] += flow.amount_raw,
                    2 => meals.entry(cell.0).or_default()[1] += flow.amount_raw,
                    _ => {}
                }
            }
        }
        for bite in &sim.gas_activity().bites {
            meals.entry(bite.eater.0).or_default()[2] +=
                bite.biomass_raw + bite.membrane_raw + bite.fuel_raw;
        }
    }

    // Parents precede children by id, so a change of genome cannot change the
    // ancestor assigned to a descendant. This roster has no HGT programme.
    #[derive(Debug, Default)]
    struct Cohort {
        lives: u64,
        offspring: u64,
        deaths: u64,
        photo_raw: i64,
        recycled_raw: i64,
        grazed_raw: i64,
    }
    assert_eq!(sim.careers_evicted(), 0);
    let mut careers = sim.careers().collect::<Vec<_>>();
    careers.sort_unstable_by_key(|row| row.cell_id);
    let mut families = BTreeMap::new();
    let mut groups = BTreeMap::<(usize, bool), Cohort>::new();
    for row in careers {
        let family = match row.parent {
            Some(parent) => families[&parent],
            None => founders.iter().position(|g| *g == row.genome).unwrap(),
        };
        families.insert(row.cell_id, family);
        let group = groups
            .entry((family, row.genome != founders[family]))
            .or_default();
        group.lives += 1;
        group.offspring += row.counts.offspring;
        group.deaths += u64::from(row.death.is_some());
        let [photo, recycled, grazed] = meals.remove(&row.cell_id).unwrap_or_default();
        group.photo_raw += photo;
        group.recycled_raw += recycled;
        group.grazed_raw += grazed;
    }
    for (&(family, changed), group) in &groups {
        println!("G{} changed={changed} {group:?}", REPRESENTATIVES[family].1);
    }
    assert!(meals.is_empty());
    assert!(groups.keys().any(|&(_, changed)| changed));
    assert_eq!(
        groups.values().map(|g| g.offspring).sum::<u64>(),
        sim.counters().births
    );
    assert_eq!(
        groups.values().map(|g| g.deaths).sum::<u64>(),
        sim.counters().deaths
    );
    assert_eq!(
        groups.values().map(|g| g.lives - g.deaths).sum::<u64>(),
        sim.cells().len() as u64
    );
}

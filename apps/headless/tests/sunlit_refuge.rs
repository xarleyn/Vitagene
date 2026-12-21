//! VIT-229/230. Compare each community under rules 4 and 5, with no external inputs.
//! cargo test --release -p vitagene-headless --test sunlit_refuge -- --ignored --nocapture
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
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use vitagene_core::CellId;
use vitagene_genome::assemble;
use vitagene_persistence::{CommitRequest, WorldRepository};
use vitagene_scheduler::{GasMonitor, HOST_BRANCH_ID};
use vitagene_scheduler::{HOST_WORLD_ID, REACTION_PHOTOOXIDATION, Ruleset, SimConfig, Simulation};
use vitagene_world::FieldChannel::Toxins;

const REFUGE: &str = "scenarios/sunlit_refuge.json";
const BAY: &str = "scenarios/filter_bay.json";
const END: u64 = 130_006;
const PHOTO: u8 = 0;
const DETOX: u8 = 6;

fn launch(scenario: &str, seed: u64, rules: Ruleset) -> (Simulation, Vec<String>) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let resolver = AssetResolver::new(None, None, None, root.clone());
    let input = resolver
        .load_scenario(root.join(scenario).to_str().unwrap())
        .unwrap();
    let file = parse_scenario_str(&input.source).unwrap();
    validate_scenario(&file).unwrap();
    let mut cfg = SimConfig::default();
    apply_scenario(&mut cfg, &file);
    assert_eq!(cfg.ruleset.uses_photooxidation(), scenario == REFUGE);
    cfg.set_ruleset_profile(rules);
    cfg.seed = seed;
    let founders = load_founders(&resolver, None, Some(&file), input.dir.as_deref(), &cfg).unwrap();
    let (programs, names): (Vec<_>, Vec<_>) = founders
        .roster
        .iter()
        .map(|(name, src)| {
            let label = Path::new(name).file_stem().unwrap().to_str().unwrap();
            (assemble(src).unwrap(), label.to_owned())
        })
        .unzip();
    let sim =
        Simulation::new_with_founders_at(cfg, &programs, founders.positions.as_deref()).unwrap();
    (sim, names)
}

fn compare(scenario: &str, seed: u64, rules: Ruleset) {
    let (mut sim, names) = launch(scenario, seed, rules);
    let start = sim.gas_inventory().unwrap().closed_sums();
    let mut family = BTreeMap::new();
    let mut last_deaths = BTreeMap::new();
    let mut last_births = BTreeMap::new();
    let mut last_meals = BTreeMap::new();
    let mut causes = BTreeMap::<_, BTreeMap<_, u64>>::new();
    for (cell, name) in sim.cells().iter().zip(names.iter().cycle()) {
        family.insert(cell.id.raw(), name.as_str());
    }
    let mut oxidized = 0;
    let mut uptake = 0;
    let mut cleaned = 0;
    let mut poison_deaths = 0;
    let mut extinct = None;
    let mut last_clean = None;
    let mut last_bite = None;
    let mut last_photo = None;
    let mut births = 0;
    for tick in 1..=END {
        sim.step().unwrap();
        let activity = sim.gas_activity();
        uptake += activity.toxin_absorbed_raw;
        for flow in activity.flows.iter().filter(|f| f.amount_raw > 0) {
            match flow.reaction_id {
                REACTION_PHOTOOXIDATION => oxidized += flow.amount_raw,
                DETOX => {
                    cleaned += flow.amount_raw;
                    last_clean = Some(tick);
                }
                PHOTO => last_photo = Some(tick),
                _ => {}
            }
        }
        for bite in &activity.bites {
            if bite.fuel_raw + bite.biomass_raw + bite.membrane_raw > 0 {
                last_bite = Some(tick);
                last_meals.insert(family[&bite.eater.raw()], tick);
            }
        }
        for b in &sim.tick_capture().divisions {
            births += 1;
            let origin = family[&b.parent_cell_id];
            last_births.insert(origin, tick);
            family.insert(b.child_cell_id, origin);
        }
        for d in &sim.tick_capture().deaths {
            let origin = family.remove(&d.cell_id).unwrap();
            last_deaths.insert(origin, (tick, d.cause.name()));
            *causes
                .entry(origin)
                .or_default()
                .entry(d.cause.name())
                .or_default() += 1;
            poison_deaths += u64::from(d.cause == vitagene_cell::DeathCause::ToxinDamage);
        }
        if family.is_empty() && extinct.is_none() {
            extinct = Some(tick);
        }
        if [3_600, 36_000, 72_724, 82_351, END].contains(&tick) {
            let audit = sim.audit();
            assert!(audit.balanced);
            assert_eq!(audit.external_matter_input_raw, 0);
            assert_eq!(audit.matter_decay_sink_raw, 0);
            assert_eq!(sim.gas_inventory().unwrap().closed_sums(), start);
            assert_eq!(family.len(), sim.cells().len());
            let mut composition = BTreeMap::new();
            for f in family.values() {
                *composition.entry(*f).or_insert(0_u32) += 1;
            }
            let report = serde_json::json!({
                "scenario":scenario,"rules":rules as u32,"seed":seed,"tick":tick,"live":family.len(),
                "lines":composition,"births":births,"last_birth":sim.counters().last_birth_tick.map(|t|t.get()),
                "last_deaths":last_deaths,"causes":causes,"last_births":last_births,"last_meals":last_meals,
                "x_body_raw":sim.cells().iter().map(|c| i64::from(c.x_raw)).sum::<i64>(),
                "last_photo":last_photo,"last_bite":last_bite,"last_clean":last_clean,
                "poison_deaths":poison_deaths,"extinct":extinct,"x_raw":sim.world().field_total_raw(Toxins),
                "photo_raw":oxidized,"uptake_raw":uptake,"cleaned_raw":cleaned,"hash":sim.state_hash_hex()
            });
            println!("{report}");
        }
    }
    assert_eq!(oxidized > 0, rules.uses_photooxidation());
    if seed == 42 && scenario == REFUGE && rules == Ruleset::EcologyV5 {
        assert_eq!(
            sim.state_hash_hex(),
            "87f93853193d68dc3a07a99f8a77fd14fa4ac505067033663ff3267cb429f6a9"
        );
    }
    if seed == 42 && scenario == BAY && rules == Ruleset::EcologyV4 {
        assert_eq!(extinct, Some(82_351));
        assert_eq!(
            sim.state_hash_hex(),
            "f3529b0fd918f4082bb772793d8644e0dd28c89969bcb7cdc1b728e441490c76"
        );
    }
}

fn run_worlds(designs: &[(&str, Ruleset)]) {
    std::thread::scope(|scope| {
        for seed in [42, 43, 44] {
            scope.spawn(move || {
                for &(scenario, rules) in designs {
                    compare(scenario, seed, rules);
                }
            });
        }
    });
}

#[test]
#[ignore = "three full games of 130006 ticks"]
fn long_refuge_trajectories() {
    run_worlds(&[(REFUGE, Ruleset::EcologyV5)]);
}

#[test]
#[ignore = "nine paired controls of 130006 ticks"]
fn long_controls() {
    run_worlds(&[
        (REFUGE, Ruleset::EcologyV4),
        (BAY, Ruleset::EcologyV5),
        (BAY, Ruleset::EcologyV4),
    ]);
}

/// Follow the unexpected meal after the last Needle in seed 43.
/// Attribute the action by actual parentage and the program at birth.
#[test]
#[ignore = "replay 72724 ticks to verify an acquired behavior"]
fn trace_sail_meal() {
    use vitagene_genome::{Genome, Opcode};

    const SAIL: CellId = CellId(7319);
    let has_digest = |genome: &Genome| {
        genome.genes.iter().any(|gene| {
            gene.instructions
                .iter()
                .any(|op| op.opcode() == Some(Opcode::Digest))
        })
    };
    let (mut sim, names) = launch(REFUGE, 43, Ruleset::EcologyV5);
    let mut origin = BTreeMap::new();
    for (cell, name) in sim.cells().iter().zip(names.iter().cycle()) {
        if name == "alert_sail" {
            assert!(!has_digest(sim.genomes().get(cell.genome).unwrap()));
        }
        origin.insert(cell.id.raw(), (name.as_str(), cell.genome));
    }
    let mut last_needle = None;
    let mut targets = BTreeSet::new();
    let mut first_meal = None;
    let mut last_meal = None;
    let mut death_tick = None;
    let mut transferred = 0;
    let mut meals = 0;
    for tick in 1..=72_724 {
        sim.step().unwrap();
        let events = sim.tick_capture();
        for b in &events.divisions {
            let (line, parent) = origin[&b.parent_cell_id];
            assert_eq!(b.parent_genome_id, parent);
            assert_ne!(
                b.parent_cell_id,
                SAIL.raw(),
                "this carrier left no offspring"
            );
            if b.child_cell_id == SAIL.raw() {
                assert_eq!((tick, line, b.parent_cell_id), (62_804, "alert_sail", 7008));
                let before = sim.genomes().get(parent).unwrap();
                assert!(!has_digest(before));
                let mut after = sim.genomes().get(b.child_genome_id).unwrap().clone();
                let gene = after
                    .genes
                    .iter_mut()
                    .find(|g| g.name == "HoldFast")
                    .unwrap();
                let mutation = gene.instructions.pop().unwrap();
                assert_eq!(mutation.opcode(), Some(Opcode::Digest));
                assert_eq!(&after, before, "the only change is the appended bite");
                let site = sim.cells().get(SAIL).unwrap().position;
                println!(
                    "new bite at {tick}: mutation={mutation:?} position={site:?} genome={:?}",
                    b.child_genome_id
                );
                assert_eq!(
                    sim.state_hash_hex(),
                    "856dbb738e22cd42ccb19a6124dbd1171df88093cccba6c40ed2c2dcca1ddc1c"
                );
            }
            origin.insert(b.child_cell_id, (line, b.child_genome_id));
        }
        for bite in &sim.gas_activity().bites {
            let (line, genome) = origin[&bite.eater.raw()];
            let amount = bite.fuel_raw + bite.biomass_raw + bite.membrane_raw;
            if line != "alert_sail" || amount == 0 {
                continue;
            }
            assert_eq!(bite.eater, SAIL);
            assert!(has_digest(sim.genomes().get(genome).unwrap()));
            assert_eq!(origin[&bite.donor.raw()].0, "alert_sail");
            first_meal.get_or_insert((tick, bite.donor.raw()));
            last_meal = Some((tick, bite.donor.raw()));
            targets.insert(bite.donor);
            transferred += amount;
            meals += 1;
        }
        for death in &events.deaths {
            let (line, _) = origin.remove(&death.cell_id).unwrap();
            if line == "g19_needle" {
                last_needle = Some(tick);
            }
            if death.cell_id == SAIL.raw() {
                death_tick = Some(tick);
                assert_eq!(death.cause, vitagene_cell::DeathCause::MaintenanceUnpaid);
            }
        }
    }
    println!("successful bites={meals} transferred_raw={transferred} targets={targets:?}");
    assert_eq!(sim.counters().hgt_integrations, 0);
    assert_eq!(last_needle, Some(57_197));
    assert_eq!(first_meal, Some((62_816, 7221)));
    assert_eq!(last_meal, Some((64_344, 7420)));
    assert_eq!(death_tick, Some(65_488));
    assert_eq!((meals, targets.len(), transferred), (61, 7, 2_391_808));
    assert_eq!(
        sim.state_hash_hex(),
        "1aedf26846df6282b9d45da846e3357b1c76219f105d187baba00f9806120dab"
    );
    assert!(sim.audit().balanced);
}

fn active(sim: &Simulation, id: CellId, gene: &str) -> bool {
    let genome = sim
        .genomes()
        .get(sim.cells().get(id).unwrap().genome)
        .unwrap();
    let index = genome.genes.iter().position(|g| g.name == gene).unwrap();
    sim.vm_state(id).unwrap().epigenome.is_active(index as u16)
}

#[test]
fn founders_sleep_then_wake_and_replay_from_their_actual_mask() {
    let (mut sim, names) = launch(REFUGE, 42, Ruleset::EcologyV5);
    let spores: Vec<_> = sim
        .cells()
        .iter()
        .zip(names.iter().cycle())
        .filter_map(|(c, name)| (name == "dawn_spore").then_some(c.id))
        .collect();
    let mut slept = BTreeSet::new();
    let mut woke = BTreeSet::new();
    let mut fed = BTreeSet::new();
    let mut divided = BTreeSet::new();
    let mut restored: Option<Simulation> = None;
    let mut monitor = GasMonitor::new(&sim).unwrap();
    let mut absorbed = 0;
    let mut reported = 0;
    for tick in 1..=600 {
        sim.step().unwrap();
        monitor.observe(&sim);
        absorbed += sim.gas_activity().toxin_absorbed_raw;
        if tick % u64::from(sim.config().cadence.base_hz) == 0 {
            let report = monitor.report(&sim);
            assert!(report.photooxidation_enabled);
            assert_eq!(report.end_tick, tick);
            reported += report.total.toxin_absorbed_raw;
            assert_eq!(reported, absorbed);
            assert_eq!(
                report
                    .regions
                    .iter()
                    .map(|r| r.toxin_absorbed_raw)
                    .sum::<i64>(),
                report.total.toxin_absorbed_raw
            );
        }
        if let Some(copy) = &mut restored {
            copy.step().unwrap();
            if tick % 60 == 0 {
                assert_eq!(copy.state_hash(), sim.state_hash());
            }
        }
        if tick < 2 {
            continue;
        }
        for &id in &spores {
            if sim.cells().get(id).is_none() {
                continue;
            }
            if !active(&sim, id, "Leaf") {
                assert!(active(&sim, id, "Dawn"));
                assert!(!active(&sim, id, "Bud"));
                slept.insert(id);
            } else if slept.contains(&id) {
                woke.insert(id);
            }
        }
        for flow in &sim.gas_activity().flows {
            if flow.reaction_id == PHOTO
                && flow.amount_raw > 0
                && let Some(id) = flow.cell_id
                && woke.contains(&id)
            {
                fed.insert(id);
            }
        }
        for d in &sim.tick_capture().divisions {
            let parent = CellId(d.parent_cell_id);
            if fed.contains(&parent) {
                divided.insert(parent);
            }
        }
        if tick == 2 {
            assert!(!slept.is_empty());
            let dir = tempfile::tempdir().unwrap();
            let repo = WorldRepository::open(dir.path()).unwrap();
            let saved = repo
                .commit_snapshot_v2(
                    &sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap(),
                    CommitRequest::manual(HOST_BRANCH_ID, None, "VIT-230"),
                )
                .unwrap();
            drop(repo);
            let repo = WorldRepository::open(dir.path()).unwrap();
            let copy =
                Simulation::from_snapshot_v2(&repo.load_checkpoint_v2(saved).unwrap()).unwrap();
            assert_eq!(copy.state_hash(), sim.state_hash());
            for &id in &slept {
                assert!(!active(&copy, id, "Leaf"));
            }
            restored = Some(copy);
        }
    }
    println!(
        "spores slept={slept:?} woke={woke:?} photosynthesis={fed:?} offspring={divided:?} hash={}",
        sim.state_hash_hex()
    );
    assert!(reported > 0);
    assert_eq!(slept.len(), 6);
    assert_eq!(slept, woke);
    assert_eq!(woke, fed);
    assert_eq!(fed, divided);
    assert_eq!(
        sim.state_hash_hex(),
        "36639613ba5980da3941cb7d950c8c446e61a0a546862af592142e4f2f35e0b5"
    );
}

#[test]
fn finite_reserves_buy_time_without_making_a_spore_invulnerable() {
    use vitagene_cell::units::q_raw;
    use vitagene_core::Fx;
    const SPORE: &str = include_str!("../../../assets/genomes/defense/dawn_spore.asm");
    const CELL: CellId = CellId(1);
    // Both face a sustained pulse in a sealed, initially gas-free site.
    // Raising both entry guards keeps growth active on the same budget.
    let awake = SPORE
        .replace("TOXINS >= 2", "TOXINS >= 20")
        .replace("TOXINS < 2", "TOXINS < 20");
    let run = |source: &str| {
        let mut cfg = SimConfig::default();
        cfg.set_ruleset_profile(Ruleset::EcologyV5);
        cfg.world.width_cells = 8;
        cfg.world.height_cells = 8;
        cfg.world.chunk_size = 4;
        cfg.initial_cells = 1;
        cfg.offspring.mutation_enabled = false;
        cfg.toxins_uniform_raw = q_raw(4);
        cfg.nutrients_uniform_raw = q_raw(12);
        cfg.light_uniform_raw = Fx::ONE_RAW;
        cfg.abiotic.oxygen_uniform_raw = 0;
        cfg.abiotic.carbon_dioxide_uniform_raw = 0;
        let mut sim = Simulation::from_asm(cfg, source).unwrap();
        let mut spent = 0;
        let mut energy = 0;
        for tick in 1..=1000 {
            sim.step().unwrap();
            assert!(sim.audit().balanced);
            assert_eq!(sim.counters().births, 0);
            if tick == 48 {
                spent = sim.counters().vm_energy_spent_raw;
                let cell = sim.cells().get(CELL).unwrap();
                energy = cell.energy_raw;
                // Repairs can bring current damage back to zero.
                assert!(sim.counters().toxin_damage_applied_raw > 0);
                assert_eq!(active(&sim, CELL, "Leaf"), source != SPORE);
            }
            if sim.cells().is_empty() {
                println!(
                    "dormant={} tick={tick} vm_raw={spent} energy_raw={energy} cause={:?}",
                    source == SPORE,
                    sim.tick_capture().deaths[0].cause
                );
                return (tick, spent, energy);
            }
        }
        panic!("reserves should be exhausted");
    };
    let sleeping = run(SPORE);
    let working = run(&awake);
    assert!(sleeping.0 > working.0);
    assert!(sleeping.1 < working.1);
    assert!(sleeping.2 > working.2);
}

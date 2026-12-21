//! VIT-238. Play the shipped straits roster and its silent twin.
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
use scenario_shared::{
    FounderRoster, apply_scenario, load_founders, parse_scenario_str, validate_scenario,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use vitagene_core::CellId;
use vitagene_genome::assemble;
use vitagene_scheduler::{Ruleset, SimConfig, Simulation};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Trial {
    Shipped,
    OriginalRoster,
    Muted,
    AlwaysListening,
}

fn launch(mute: bool) -> (Simulation, Vec<CellId>, Vec<CellId>) {
    launch_trial(if mute { Trial::Muted } else { Trial::Shipped })
}

// Recreate the first prototype. It heard even a zero sample and did a
// redundant scan before asking the world to resolve a NonKinOnly bite.
fn always_listening(source: &str) -> String {
    let normalized = source.replace("\r\n", "\n");
    let (helm, rest) = normalized.split_once("GENE Flush").unwrap();
    let (_, listen) = rest.split_once("    EXPRESS Flush\n").unwrap();
    let template = format!("{helm}GENE Listen PRIORITY 50\n{listen}");
    let old_share = "    SCAN NONKIN_NEAREST_DIST -> R6
    CMP R6, R7
    JEQ Skip
    CMP R3, R6
    JLT Skip
    DIGEST R1, R0
Skip:
    HALT";
    template.replace("    DIGEST R1, R0", old_share)
}

fn launch_trial(trial: Trial) -> (Simulation, Vec<CellId>, Vec<CellId>) {
    // Resolve the complete embedded roster as a build shipped without assets.
    let empty = tempfile::tempdir().unwrap();
    let resolver = AssetResolver::new(None, None, None, empty.path().to_owned());
    let input = resolver
        .load_scenario("scenarios/living_straits.json")
        .unwrap();
    assert!(matches!(input.origin, AssetOrigin::Embedded(_)));
    let mut file = parse_scenario_str(&input.source).unwrap();
    if matches!(trial, Trial::OriginalRoster | Trial::AlwaysListening) {
        let Some(FounderRoster::VariedV1(paths)) = file.founder_roster.take() else {
            panic!("expected the varied roster");
        };
        file.founder_roster = Some(FounderRoster::Paths(paths));
    }
    validate_scenario(&file).unwrap();
    let mut cfg = SimConfig::default();
    apply_scenario(&mut cfg, &file);
    assert_eq!(cfg.ruleset, Ruleset::EcologyV8);
    let founders = load_founders(&resolver, None, Some(&file), input.dir.as_deref(), &cfg).unwrap();
    let (programs, names): (Vec<_>, Vec<_>) = founders
        .roster
        .iter()
        .map(|(name, src)| {
            let label = Path::new(name).file_stem().unwrap().to_str().unwrap();
            let genome = if trial == Trial::Muted && label == "pathfinder" {
                assert!(src.contains("EMIT SIGNAL, R0"));
                assemble(&src.replace("EMIT SIGNAL, R0", "EMIT SIGNAL, R7")).unwrap()
            } else if trial == Trial::AlwaysListening && label == "wake_follower" {
                assemble(&always_listening(src)).unwrap()
            } else {
                assemble(src).unwrap()
            };
            (genome, label)
        })
        .unzip();
    let sim =
        Simulation::new_with_founders_at(cfg, &programs, founders.positions.as_deref()).unwrap();
    let ids = |wanted: &str| {
        sim.cells()
            .iter()
            .zip(names.iter().cycle())
            .filter_map(|(cell, name)| (*name == wanted).then_some(cell.id))
            .collect::<Vec<_>>()
    };
    let guides = ids("pathfinder");
    let listeners = ids("wake_follower");
    assert!(!guides.is_empty() && !listeners.is_empty());
    (sim, guides, listeners)
}

#[test]
fn each_shoal_starts_with_inherited_colors_and_silhouettes() {
    use vitagene_genome::PHN1_CASSETTE_LEN;
    use vitagene_scheduler::visual_phenotype;

    let empty = tempfile::tempdir().unwrap();
    let resolver = AssetResolver::new(None, None, None, empty.path().to_owned());
    for asset in assets::EMBEDDED_SCENARIOS {
        let name = asset.relative_path;
        let input = resolver.load_scenario(name).unwrap();
        let file = parse_scenario_str(&input.source).unwrap();
        let Some(FounderRoster::VariedV1(paths)) = &file.founder_roster else {
            assert_ne!(name, "scenarios/living_straits.json");
            continue;
        };
        let mut cfg = SimConfig::default();
        apply_scenario(&mut cfg, &file);
        let founders = load_founders(&resolver, None, Some(&file), None, &cfg).unwrap();
        let originals: Vec<_> = paths
            .iter()
            .map(|path| {
                assemble(&resolver.resolve_scenario_genome(path, None).unwrap().source).unwrap()
            })
            .collect();
        let genomes: Vec<_> = founders
            .roster
            .iter()
            .map(|(_, src)| assemble(src).unwrap())
            .collect();
        assert_eq!(genomes.len(), 128);
        for (i, genome) in genomes.iter().enumerate() {
            let parent = &originals[i % paths.len()];
            assert_eq!(
                parent.phenotype().wall_thickness,
                genome.phenotype().wall_thickness
            );
            let mut restored = genome.clone();
            restored.noncoding[..PHN1_CASSETTE_LEN]
                .copy_from_slice(&parent.noncoding[..PHN1_CASSETTE_LEN]);
            assert_eq!(&restored, parent, "program or kin markers changed at {i}");
        }
        for (i, original) in originals.iter().enumerate() {
            let variants = genomes.iter().skip(i).step_by(paths.len());
            assert!(variants.clone().any(|g| g == original));
            let looks: BTreeSet<_> = variants.map(|g| g.phenotype_digest()).collect();
            assert_eq!(looks.len(), 8);
        }
        let describe = |genomes: &[vitagene_genome::Genome]| {
            let mut colors = BTreeSet::new();
            let mut shapes = BTreeSet::new();
            let mut white = 0;
            for genome in genomes {
                let look = visual_phenotype(&genome.phenotype());
                colors.insert(look.rgb8);
                shapes.insert(look.shape_class);
                white += usize::from(look.rgb8 == [255; 3]);
            }
            (colors.len(), shapes.len(), white)
        };
        println!(
            "{name} (colors, shapes, white): {:?} per original cycle, {:?} for all founders",
            describe(&originals),
            describe(&genomes)
        );
        for shoal in genomes.as_chunks::<32>().0 {
            let (colors, shapes, white) = describe(shoal);
            assert!(colors >= 16, "{colors} colors");
            assert_eq!(shapes, 5);
            assert!(white <= 3, "{white} white cells");
        }
        let mut sim =
            Simulation::new_with_founders_at(cfg, &genomes, founders.positions.as_deref()).unwrap();
        assert_eq!(sim.genomes().len(), 9 * 8);
        let sums = sim.gas_inventory().unwrap().closed_sums();
        let mut inherited = 0;
        for _ in 0..sim.config().light_cycle.unwrap().period_ticks {
            sim.step().unwrap();
            for birth in &sim.tick_capture().divisions {
                let parent = sim.genomes().get(birth.parent_genome_id).unwrap();
                let child = sim.genomes().get(birth.child_genome_id).unwrap();
                assert_eq!(child.phenotype(), parent.phenotype());
                inherited += 1;
            }
        }
        let looks: BTreeSet<_> = sim
            .cells()
            .iter()
            .map(|c| sim.genomes().get(c.genome).unwrap().phenotype_digest())
            .collect();
        println!(
            "{name} day one: {} living, {} looks, {inherited} births",
            sim.cells().len(),
            looks.len()
        );
        assert!(inherited > 0 && looks.len() >= 16);
        assert!(sim.audit().balanced);
        assert_eq!(sums, sim.gas_inventory().unwrap().closed_sums());
    }
}

#[test]
#[ignore = "one seasonal cycle, use --release"]
fn inherited_looks_after_a_year_in_the_straits() {
    let (mut sim, _, _) = launch(false);
    let founders: BTreeSet<_> = sim.cells().iter().map(|c| c.genome).collect();
    let year = sim.config().light_cycle.unwrap().period_ticks * 16;
    for _ in 0..year {
        let faults = sim.counters().vm_faults;
        sim.step().unwrap();
        if sim.counters().vm_faults != faults {
            for cell in sim.cells().iter() {
                if let Some(reason) = sim.vm_state(cell.id).unwrap().last_fault {
                    println!(
                        "tick={} fault={reason:?} genome={:?}",
                        sim.tick(),
                        cell.genome
                    );
                    assert!(!founders.contains(&cell.genome));
                }
            }
        }
    }
    let mut looks = BTreeMap::new();
    for cell in sim.cells().iter() {
        let genome = sim.genomes().get(cell.genome).unwrap();
        *looks.entry(genome.phenotype_digest()).or_insert(0) += 1;
    }
    println!(
        "year one: {} living, phenotype counts {:?}",
        sim.cells().len(),
        looks.values()
    );
    assert!(sim.audit().balanced);
    assert!(looks.len() > 1);
}

#[test]
fn plain_paths_still_reproduce_the_original_straits() {
    let (mut original, _, _) = launch_trial(Trial::OriginalRoster);
    assert_eq!(original.genomes().len(), 9);
    original
        .run_ticks(original.config().light_cycle.unwrap().period_ticks)
        .unwrap();
    assert_eq!(
        original.state_hash_hex(),
        "9a03e9e0e05c381dc6d2319c179c58b4e5c59f02df5baf80b651a11507dfebce"
    );
}

#[derive(Default, Debug)]
struct FirstEvents {
    meal: BTreeMap<CellId, u64>,
    course: BTreeMap<CellId, u64>,
    pulse: BTreeMap<CellId, u64>,
    stroke: BTreeMap<CellId, u64>,
    movement_raw: u64,
    emit_cost_raw: i64,
}

fn observe(mute: bool) -> FirstEvents {
    let (mut sim, guides, listeners) = launch(mute);
    let initial = sim.gas_inventory().unwrap().closed_sums();
    let mut observation = FirstEvents::default();
    let mut receipts = BTreeSet::new();
    for tick in 1u64..=34 {
        sim.step().unwrap();
        assert!(sim.audit().balanced);
        for bite in &sim.gas_activity().bites {
            if guides.contains(&bite.eater) && bite.biomass_raw > 0 {
                receipts.insert((bite.eater, tick));
                observation.meal.entry(bite.eater).or_insert(tick);
            }
        }
        for &id in &guides {
            if sim.vm_state(id).is_some_and(|vm| vm.memory_word(0) != 0) {
                observation.course.entry(id).or_insert(tick);
            }
        }
        for emit in &sim.tick_capture().signal_emits {
            if guides.contains(&emit.cell_id) {
                // No pulse counted from a bare intent, a distant prey or just light.
                assert!(tick >= 2 && receipts.contains(&(emit.cell_id, tick - 2)));
                assert!(observation.course.contains_key(&emit.cell_id));
                observation.pulse.entry(emit.cell_id).or_insert(tick);
            }
        }
        for &id in &listeners {
            if sim.career(id).unwrap().counts.movement_raw > 0 {
                observation.stroke.entry(id).or_insert(tick);
            }
        }
    }
    observation.movement_raw = listeners
        .iter()
        .map(|&id| sim.career(id).unwrap().counts.movement_raw)
        .sum();
    observation.emit_cost_raw = sim.counters().emit_energy_spent_raw;
    assert_eq!(sim.gas_inventory().unwrap().closed_sums(), initial);
    println!("seed={} muted={mute} {observation:?}", sim.config().seed);
    observation
}

#[test]
fn founders_swim_after_real_meals_only_with_a_working_beacon() {
    let active = observe(false);
    let silent = observe(true);
    // Both arms start with the same successful hunters and learned bearings.
    // Drift from currents is not credited as a paid stroke.
    assert_eq!(active.meal, silent.meal);
    assert_eq!(active.course, silent.course);
    assert_eq!(active.pulse.len(), 8);
    assert_eq!(active.stroke.len(), 8);
    assert_eq!(active.stroke.values().filter(|&&t| t <= 8).count(), 6);
    assert_eq!(active.stroke.values().max(), Some(&18));
    assert!(active.movement_raw > 0 && active.emit_cost_raw > 0);
    assert!(silent.pulse.is_empty() && silent.stroke.is_empty());
    assert_eq!((silent.movement_raw, silent.emit_cost_raw), (0, 0));
    assert_eq!(active.meal.get(&CellId(2)), Some(&4));
    assert_eq!(active.pulse.get(&CellId(2)), Some(&6));
    assert_eq!(active.stroke.get(&CellId(7)), Some(&8));
}

#[test]
#[ignore = "two three-year runs of the full scenario, use --release"]
fn three_year_listener_comparison() {
    // Both arms of this historical comparison use the pre-variation roster.
    for arm in [Trial::AlwaysListening, Trial::OriginalRoster] {
        let (mut sim, guides, riders) = launch_trial(arm);
        let sums = sim.gas_inventory().unwrap().closed_sums();
        let mut guides: BTreeSet<_> = guides.into_iter().collect();
        let mut riders: BTreeSet<_> = riders.into_iter().collect();
        let mut births = 0;
        let mut strokes = 0;
        let mut last_stroke = 0;
        let mut last_pulse = 0;
        let mut paid = BTreeMap::new();
        let mut cross_bites = 0;
        let mut last_guide = None;
        let mut last_rider = None;
        let year = sim.config().light_cycle.unwrap().period_ticks * 16;
        for tick in 1..=year * 3 {
            sim.step().unwrap();
            if sim
                .tick_capture()
                .signal_emits
                .iter()
                .any(|e| guides.contains(&e.cell_id))
            {
                last_pulse = tick;
            }
            if tick % 2 == 0 {
                for &id in &riders {
                    let cost = sim.career(id).unwrap().counts.movement_raw;
                    if cost > paid.insert(id, cost).unwrap_or_default() {
                        strokes += 1;
                        last_stroke = tick;
                    }
                }
            }
            for bite in &sim.gas_activity().bites {
                if (riders.contains(&bite.eater) && guides.contains(&bite.donor))
                    || (guides.contains(&bite.eater) && riders.contains(&bite.donor))
                {
                    cross_bites += 1;
                }
            }
            for b in &sim.tick_capture().divisions {
                if guides.contains(&CellId(b.parent_cell_id)) {
                    guides.insert(CellId(b.child_cell_id));
                }
                if riders.contains(&CellId(b.parent_cell_id)) {
                    riders.insert(CellId(b.child_cell_id));
                    births += 1;
                }
            }
            for d in &sim.tick_capture().deaths {
                let id = CellId(d.cell_id);
                paid.remove(&id);
                if guides.remove(&id) && guides.is_empty() {
                    last_guide = Some(tick);
                }
                if riders.remove(&id) && riders.is_empty() {
                    last_rider = Some(tick);
                }
            }
            if tick % year == 0 {
                println!(
                    "{arm:?} t={tick} live={} followers={} births={births} guides={} last_guide={last_guide:?} last_follower={last_rider:?} cross_bites={cross_bites} strokes={strokes} last_stroke={last_stroke} last_pulse={last_pulse}",
                    sim.cells().len(),
                    riders.len(),
                    guides.len()
                );
                assert!(sim.audit().balanced);
                assert_eq!(sim.gas_inventory().unwrap().closed_sums(), sums);
            }
        }
        assert_eq!(cross_bites, 0);
        if arm == Trial::AlwaysListening {
            assert_eq!(last_rider, Some(422));
        } else {
            assert!(!riders.is_empty());
        }
    }
}

#[test]
fn straits_resume_across_the_night_with_the_same_flow_memory_and_energy() {
    use vitagene_persistence::{CommitRequest, VgsImportOptions, WorldRepository};
    use vitagene_scheduler::{HOST_BRANCH_ID, HOST_WORLD_ID};
    let (mut original, _, _) = launch(false);
    let sums = original.gas_inventory().unwrap().closed_sums();
    let cycle = original.config().light_cycle.unwrap();
    original.run_ticks(cycle.on_ticks - 1).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = WorldRepository::open(dir.path().join("source")).unwrap();
    let snapshot = original.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let id = store
        .commit_snapshot_v2(
            &snapshot,
            CommitRequest::manual(HOST_BRANCH_ID, None, "straits"),
        )
        .unwrap();
    let archive = dir.path().join("straits.vgs");
    store.export_vgs_v2(&[id], &archive).unwrap();
    let other = WorldRepository::open(dir.path().join("destination")).unwrap();
    other
        .import_vgs(&archive, &VgsImportOptions::default())
        .unwrap();
    let mut copy = Simulation::from_snapshot_v2(&other.load_checkpoint_v2(id).unwrap()).unwrap();
    assert_eq!(original.state_hash(), copy.state_hash());
    copy.set_workers(2).unwrap();
    while original.tick().get() < cycle.period_ticks {
        original.step().unwrap();
        copy.step().unwrap();
        assert!(copy.cells().iter().all(|c| !copy.is_reef(c.position)));
        assert_eq!(original.gas_activity(), copy.gas_activity());
    }
    assert!(original.audit().balanced && copy.audit().balanced);
    assert_eq!(sums, copy.gas_inventory().unwrap().closed_sums());
    assert_eq!(original.state_hash(), copy.state_hash());
    assert_eq!(
        original.state_hash_hex(),
        "f1e73974f6fffb04f92f62c78a451d7286990144d05e0c80c63b9a1cdaf77fc3"
    );
}

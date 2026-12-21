//! VIT-234. Observe the actual shipped recipe, without reseeding after launch.
#[allow(dead_code)]
#[path = "../src/assets.rs"]
mod assets;
#[path = "tidal_archipelago/chronicle.rs"]
mod chronicle;
#[path = "tidal_archipelago/predation.rs"]
mod predation;
#[allow(dead_code)]
#[path = "../src/scenario_json.rs"]
mod scenario_json;
#[allow(dead_code)]
#[path = "../src/scenario_shared.rs"]
mod scenario_shared;

use assets::AssetResolver;
use scenario_shared::{apply_scenario, load_founders, parse_scenario_str, validate_scenario};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use vitagene_genome::assemble;
use vitagene_scheduler::{Ruleset, SimConfig, Simulation};

const RECIPE: &str = "scenarios/tidal_archipelago.json";
const Q: i32 = 1 << 16;

fn launch(seed: u64, adjust: impl FnOnce(&mut SimConfig)) -> (Simulation, Vec<String>) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let resolver = AssetResolver::new(None, None, None, root.clone());
    let input = resolver
        .load_scenario(root.join(RECIPE).to_str().unwrap())
        .unwrap();
    let file = parse_scenario_str(&input.source).unwrap();
    validate_scenario(&file).unwrap();
    let mut cfg = SimConfig::default();
    apply_scenario(&mut cfg, &file);
    assert_eq!(cfg.ruleset, Ruleset::EcologyV6);
    cfg.seed = seed;
    adjust(&mut cfg);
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

#[derive(Default, Debug, Eq, PartialEq)]
struct Census {
    live: usize,
    peak: usize,
    capped: u64,
    births: u64,
    deaths: u64,
    last_birth: u64,
    last_bite: u64,
    bites: u64,
    meals: i64,
    photo: i64,
    detox: i64,
    scavenged: i64,
    changes: u64,
    seasonal_x: i64,
    pressure: u64,
    curve: Vec<(usize, u64, u64)>,
}

#[test]
fn first_day_survives_a_portable_save_at_dusk() {
    use vitagene_persistence::{CommitRequest, VgsImportOptions, WorldRepository};
    use vitagene_scheduler::{HOST_BRANCH_ID, HOST_WORLD_ID};
    let (mut original, _) = launch(43, |_| {});
    let inventory = original.gas_inventory().unwrap().closed_sums();
    let cycle = original.config().light_cycle.unwrap();
    original.run_ticks(cycle.on_ticks).unwrap();
    let snapshot = original.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("dusk.vgs");
    let source = WorldRepository::open(dir.path().join("source")).unwrap();
    let id = source
        .commit_snapshot_v2(
            &snapshot,
            CommitRequest::manual(HOST_BRANCH_ID, None, "dusk"),
        )
        .unwrap();
    source.export_vgs_v2(&[id], &path).unwrap();
    let target = WorldRepository::open(dir.path().join("restored")).unwrap();
    target
        .import_vgs(&path, &VgsImportOptions::default())
        .unwrap();
    let mut copy = Simulation::from_snapshot_v2(&target.load_checkpoint_v2(id).unwrap()).unwrap();
    assert_eq!(copy.state_hash(), original.state_hash());
    copy.set_workers(2).unwrap();
    for _ in cycle.on_ticks..cycle.period_ticks {
        original.step().unwrap();
        copy.step().unwrap();
        assert_eq!(original.gas_activity(), copy.gas_activity());
        assert_eq!(original.seasonal_phase(), copy.seasonal_phase());
    }
    assert!(copy.audit().balanced && original.audit().balanced);
    assert_eq!(copy.gas_inventory().unwrap().closed_sums(), inventory);
    assert_eq!(original.state_hash(), copy.state_hash());
    assert_eq!(
        original.state_hash_hex(),
        "5786feed3a32500ee5341a1c1e168c0ff85ea07fb43b08e08396da634d064dc1"
    );
}

fn observe((mut sim, names): (Simulation, Vec<String>), end: u64) -> Census {
    let initial = sim.gas_inventory().unwrap().closed_sums();
    let mut family: BTreeMap<_, _> = sim
        .cells()
        .iter()
        .zip(names.iter().cycle())
        .map(|(c, name)| (c.id.raw(), name.as_str()))
        .collect();
    let mut c = Census {
        peak: family.len(),
        ..Default::default()
    };
    let config = sim.config();
    let label = format!(
        "seed={} cap={} N={} C={} O={}",
        config.seed,
        config.max_cells,
        config.nutrients_uniform_raw / Q,
        config.abiotic.carbon_dioxide_uniform_raw / Q,
        config.abiotic.oxygen_uniform_raw / Q
    );
    for tick in 1..=end {
        sim.step().unwrap();
        let activity = sim.gas_activity();
        c.seasonal_x += activity.seasonal_toxin_raw;
        for f in &activity.flows {
            c.pressure += u64::from(f.failure.is_some());
            match f.reaction_id {
                0 => c.photo += f.amount_raw,
                6 => c.detox += f.amount_raw,
                _ => {}
            }
        }
        c.scavenged += activity.detritus_absorbed_raw;
        for bite in &activity.bites {
            let transferred = bite.fuel_raw + bite.biomass_raw + bite.membrane_raw;
            if transferred > 0 {
                c.bites += 1;
                c.meals += transferred;
                c.last_bite = tick;
            }
        }
        for b in &sim.tick_capture().divisions {
            family.insert(b.child_cell_id, family[&b.parent_cell_id]);
            c.births += 1;
            c.changes += u64::from(b.parent_genome_id != b.child_genome_id);
            c.last_birth = tick;
        }
        for d in &sim.tick_capture().deaths {
            family.remove(&d.cell_id).unwrap();
            c.deaths += 1;
        }
        c.live = sim.cells().len();
        c.capped += u64::from(c.live == sim.config().max_cells as usize);
        c.peak = c.peak.max(c.live);
        assert_eq!(c.live, family.len());
        c.curve.push((c.live, c.births, c.deaths));
        if [300, 1200, 4800, 9600, 19200, 28800, 38400, 48000, end].contains(&tick) {
            let mut composition = BTreeMap::new();
            for name in family.values() {
                *composition.entry(*name).or_insert(0_u32) += 1;
            }
            let audit = sim.audit();
            assert!(audit.balanced);
            assert_eq!(audit.external_matter_input_raw, 0);
            assert_eq!(audit.matter_decay_sink_raw, 0);
            assert_eq!(sim.gas_inventory().unwrap().closed_sums(), initial);
            let report = serde_json::json!({
                "live":c.live,"peak":c.peak,"capped_ticks":c.capped,
                "births":c.births,"deaths":c.deaths,"last_birth":c.last_birth,
                "bites":c.bites,"last_bite":c.last_bite,"eaten_raw":c.meals,
                "photo_raw":c.photo,"detox_raw":c.detox,"scavenged_raw":c.scavenged,
                "changes":c.changes,"seasonal_x_raw":c.seasonal_x,"failed_exchanges":c.pressure,
                "families":composition,"hash":sim.state_hash_hex()
            });
            println!("{label} t={tick} {report}");
        }
    }
    c
}

#[test]
#[ignore = "compare nutrient levels"]
fn gradient() {
    std::thread::scope(|s| {
        for (n, co, o) in [(16, 24, 8), (24, 32, 12), (32, 40, 8), (40, 48, 8)] {
            s.spawn(move || {
                observe(
                    launch(42, |cfg| {
                        cfg.nutrients_uniform_raw = n * Q;
                        cfg.abiotic.carbon_dioxide_uniform_raw = co * Q;
                        cfg.abiotic.oxygen_uniform_raw = o * Q;
                    }),
                    14_400,
                )
            });
        }
    });
}

#[test]
#[ignore = "four seasonal years on three seeds, doubled safety limit and scarcity control"]
fn long_trajectories() {
    const END: u64 = 19_200;
    std::thread::scope(|s| {
        let standard = s.spawn(|| observe(launch(43, |_| {}), END));
        let doubled = s.spawn(|| observe(launch(43, |cfg| cfg.max_cells *= 2), END));
        let scarce = s.spawn(|| observe(launch(43, |cfg| cfg.nutrients_uniform_raw /= 2), END));
        for seed in [42, 44] {
            s.spawn(move || {
                let c = observe(launch(seed, |_| {}), END);
                assert_eq!(c.capped, 0);
                assert!(c.live > 0 && c.last_birth > END - 300 && c.bites > 0 && c.seasonal_x > 0);
            });
        }
        let c = standard.join().unwrap();
        let other = doubled.join().unwrap();
        assert!(c == other, "safety ceiling affected the trajectory");
        assert_eq!(c.capped, 0);
        assert!(c.live > 0 && c.last_birth > END - 300 && c.bites > 0 && c.seasonal_x > 0);
        let poor = scarce.join().unwrap();
        assert!(poor.peak < c.peak);
    });
}

#[test]
#[ignore = "extended observation of the default world"]
fn twelve_years() {
    let c = observe(launch(43, |_| {}), 57_600);
    assert_eq!(c.capped, 0);
}

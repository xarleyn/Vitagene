#![allow(dead_code)]
//! VIT-115: the shared scenario launch preparation (used by the desktop
//! wizard) produces the same tick-0 and N-tick state_hash/summary as
//! `vitagene-headless --scenario`.

#[path = "../src/assets.rs"]
mod assets;
#[path = "../src/scenario_json.rs"]
mod scenario_json;
#[path = "../src/scenario_shared.rs"]
mod scenario_shared;

use std::path::{Path, PathBuf};
use std::process::Command;

use assets::AssetResolver;
use scenario_shared::{
    ScenarioFile, apply_scenario, load_founders, parse_scenario_str, validate_scenario,
};
use vitagene_scheduler::{SimConfig, Simulation};

fn asset_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("assets")
}

fn headless_bin() -> &'static str {
    env!("CARGO_BIN_EXE_vitagene-headless")
}

fn build_reference(
    resolver: &AssetResolver,
    file: &str,
    overrides: &ScenarioOverrides,
) -> Result<Simulation, String> {
    let loaded = resolver
        .load_scenario(&format!("scenarios/{file}"))
        .map_err(|error| format!("load {file}: {error}"))?;
    let mut scenario: ScenarioFile = parse_scenario_str(&loaded.source)?;
    overrides.apply(&mut scenario);
    validate_scenario(&scenario)?;
    let mut config = SimConfig::default();
    apply_scenario(&mut config, &scenario);
    config.validate().map_err(|error| error.to_string())?;
    let founders = load_founders(
        resolver,
        None,
        Some(&scenario),
        loaded.dir.as_deref(),
        &config,
    )?;
    let genomes: Vec<_> = founders
        .roster
        .iter()
        .map(|(_, source)| vitagene_genome::assemble(source).map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    Simulation::new_with_founders_at(config, &genomes, founders.positions.as_deref())
        .map_err(|e| e.to_string())
}

struct ScenarioOverrides {
    ticks: u64,
    width: Option<u32>,
    height: Option<u32>,
    cells: Option<u32>,
}

impl ScenarioOverrides {
    fn apply(&self, scenario: &mut ScenarioFile) {
        scenario.ticks = Some(self.ticks);
        if let Some(width) = self.width {
            scenario.world_width_cells = Some(width);
        }
        if let Some(height) = self.height {
            scenario.world_height_cells = Some(height);
        }
        if let Some(cells) = self.cells {
            scenario.initial_cells = Some(cells);
        }
    }

    fn cli_args(&self) -> Vec<String> {
        let mut args = vec!["--ticks".to_owned(), self.ticks.to_string()];
        if let Some(width) = self.width {
            args.push("--width".to_owned());
            args.push(width.to_string());
        }
        if let Some(height) = self.height {
            args.push("--height".to_owned());
            args.push(height.to_string());
        }
        if let Some(cells) = self.cells {
            args.push("--cells".to_owned());
            args.push(cells.to_string());
        }
        args
    }
}

fn run_cli(
    scenario_path: &Path,
    overrides: &ScenarioOverrides,
    report: &Path,
) -> serde_json::Value {
    let output = Command::new(headless_bin())
        .arg("--scenario")
        .arg(scenario_path)
        .args(overrides.cli_args())
        .arg("--report-json")
        .arg(report)
        .arg("--no-timing")
        .output()
        .expect("run headless binary");
    assert!(
        output.status.success(),
        "headless failed for {}: {}",
        scenario_path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&std::fs::read(report).expect("read report")).expect("report json")
}

#[test]
fn desktop_living_json_matches_the_embedded_lagoon_and_all_64_founders() {
    use scenario_shared::FounderRoster;
    use vitagene_scheduler::host::{LIVING_ROSTER, REFERENCE_GENOMES};

    let scenario = parse_scenario_str(include_str!(
        "../../../assets/scenarios/desktop_living.json"
    ))
    .unwrap();
    assert_eq!(
        scenario.founder_roster,
        Some(FounderRoster::Preset("lagoon".into()))
    );
    assert_eq!(scenario.ruleset_version, Some(2));
    let from_json = build_reference(
        &AssetResolver::new(None, None, None, asset_root()),
        "desktop_living.json",
        &ScenarioOverrides {
            ticks: 0,
            width: None,
            height: None,
            cells: None,
        },
    )
    .unwrap();
    // The embedded launch uses desktop_living_config(). Compare the entire
    // effective config, including defaults absent from the scenario file.
    let embedded = vitagene_scheduler::desktop_living_simulation().unwrap();
    assert_eq!(from_json.config(), embedded.config());
    assert_eq!(from_json.config().seed, 42);
    assert_eq!(LIVING_ROSTER.len(), 32);

    // Pin the founder mix independently of pigments and genome digests.
    // The library includes G2, which has no slot in this particular preset.
    let counts_by_genome = [4, 2, 0, 8, 2, 6, 8, 8, 4, 4, 2, 2, 2, 8, 2, 2];
    let programs: Vec<_> = REFERENCE_GENOMES
        .iter()
        .map(|(_, source)| vitagene_genome::assemble(source).unwrap().encode().unwrap())
        .collect();
    for (label, sim) in [("JSON", &from_json), ("embedded", &embedded)] {
        assert_eq!(sim.cells().len(), 64, "{label}");
        assert_eq!(sim.genomes().len(), 15, "{label}");
        let mut actual = [0; 16];
        for (slot, cell) in sim.cells().iter().enumerate() {
            let index = LIVING_ROSTER[slot % LIVING_ROSTER.len()];
            let name = REFERENCE_GENOMES[index].0;
            assert!(
                name.starts_with(&format!("g{index}_")),
                "{label} slot {slot}: {name}"
            );
            assert!(cell.is_alive());
            assert_eq!(
                sim.genomes().get_bytes(cell.genome),
                Some(programs[index].as_slice()),
                "{label} founder {slot} should carry {name}"
            );
            actual[index] += 1;
        }
        assert_eq!(actual, counts_by_genome, "{label}");
    }
    assert_eq!(from_json.state_hash(), embedded.state_hash());
}

#[test]
fn open_lagoon_survives_portable_save_and_continues_on_two_workers() {
    use vitagene_persistence::{CommitRequest, VgsImportOptions, WorldRepository};
    use vitagene_scheduler::{HOST_BRANCH_ID, HOST_WORLD_ID};
    let mut sim = build_reference(
        &AssetResolver::new(None, None, None, asset_root()),
        "open_lagoon.json",
        &ScenarioOverrides {
            ticks: 0,
            width: None,
            height: None,
            cells: None,
        },
    )
    .unwrap();
    assert_eq!(sim.config().max_cells, 2048);
    assert_eq!(sim.cells().len(), 128);
    assert_eq!(sim.genomes().len(), 14);
    let mut groups = [0; 4];
    let midpoint = vitagene_core::Fx::from_int(256);
    for cell in sim.cells().iter() {
        let quadrant =
            usize::from(cell.position.x > midpoint) + 2 * usize::from(cell.position.y > midpoint);
        groups[quadrant] += 1;
    }
    assert_eq!(groups, [32; 4]);
    sim.run_ticks(300).unwrap();
    assert!(sim.counters().digests > 0 && sim.counters().births > 0);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lagoon.vgs");
    let id = {
        let source = WorldRepository::open(dir.path().join("source")).unwrap();
        let id = source
            .commit_snapshot_v2(
                &sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap(),
                CommitRequest::manual(HOST_BRANCH_ID, None, "open-lagoon"),
            )
            .unwrap();
        source.export_vgs_v2(&[id], &file).unwrap();
        id
    };
    let target = WorldRepository::open(dir.path().join("import")).unwrap();
    target
        .import_vgs(&file, &VgsImportOptions::default())
        .unwrap();
    let mut restored =
        Simulation::from_snapshot_v2(&target.load_checkpoint_v2(id).unwrap()).unwrap();
    assert_eq!(sim.state_hash(), restored.state_hash());
    restored.set_workers(2).unwrap();
    sim.run_ticks(60).unwrap();
    restored.run_ticks(60).unwrap();
    assert_eq!(sim.state_hash(), restored.state_hash());
    assert!(restored.audit().balanced);
}

#[test]
fn shared_launch_plan_matches_cli_scenario_at_tick_0_and_after_n_ticks() {
    let root = asset_root();
    let resolver = AssetResolver::new(None, None, None, root.clone());
    let temp = std::env::temp_dir().join(format!("vitagene-vit115-parity-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir_all(&temp).unwrap();
    let cases = [
        (
            "open_lagoon.json",
            ScenarioOverrides {
                ticks: 6,
                width: None,
                height: None,
                cells: None,
            },
            6u64,
        ),
        (
            "desktop_living.json",
            ScenarioOverrides {
                ticks: 6,
                width: None,
                height: None,
                cells: None,
            },
            6u64,
        ),
        (
            "genesis_phototroph.json",
            ScenarioOverrides {
                ticks: 10,
                width: None,
                height: None,
                cells: None,
            },
            10u64,
        ),
        (
            "dark_starvation.json",
            ScenarioOverrides {
                ticks: 10,
                width: None,
                height: None,
                cells: None,
            },
            10u64,
        ),
        (
            "s1_light_gradient.json",
            ScenarioOverrides {
                ticks: 12,
                width: Some(32),
                height: Some(32),
                cells: Some(8),
            },
            12u64,
        ),
        (
            "s3_periodic_stress.json",
            ScenarioOverrides {
                ticks: 12,
                width: Some(32),
                height: Some(32),
                cells: Some(8),
            },
            12u64,
        ),
    ];
    for (file, overrides, ticks) in cases {
        let scenario_path = root.join("scenarios").join(file);
        for (label, run_ticks) in [("tick0", 0u64), ("tickN", ticks)] {
            let mut run_overrides = ScenarioOverrides {
                ticks: run_ticks,
                width: overrides.width,
                height: overrides.height,
                cells: overrides.cells,
            };
            if run_ticks == ticks {
                run_overrides.ticks = ticks;
            }
            // Build reference from the launch-plan parser/apply path.
            let mut reference = build_reference(
                &resolver,
                file,
                &ScenarioOverrides {
                    ticks: run_ticks,
                    width: overrides.width,
                    height: overrides.height,
                    cells: overrides.cells,
                },
            )
            .expect("reference simulation");
            for _ in 0..run_ticks {
                reference.step().expect("reference step");
            }
            let summary = reference.summary();
            let report_path = temp.join(format!("{}-{label}.json", file.trim_end_matches(".json")));
            let manifest = run_cli(&scenario_path, &run_overrides, &report_path);
            assert_eq!(
                manifest["state_hash"].as_str().unwrap(),
                reference.state_hash_hex(),
                "{file} {label} state_hash"
            );
            assert_eq!(
                manifest["final_summary"]["tick"].as_u64().unwrap(),
                run_ticks,
                "{file} {label} tick"
            );
            assert_eq!(
                manifest["final_summary"]["live_cells"].as_u64().unwrap(),
                u64::from(summary.live_cells),
                "{file} {label} live_cells"
            );
            assert_eq!(
                manifest["final_summary"]["bonds"].as_u64().unwrap(),
                summary.bonds as u64,
                "{file} {label} bonds"
            );
            assert_eq!(
                manifest["final_summary"]["genomes"].as_u64().unwrap(),
                summary.genomes as u64,
                "{file} {label} genomes"
            );
            assert!(
                manifest["audit"]["balanced"].as_bool().unwrap(),
                "{file} {label} balanced"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn cli_rejects_unknown_scenario_fields_with_shared_parser_error() {
    let dir = std::env::temp_dir().join(format!("vitagene-vit115-badfield-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("unknown_field.json");
    std::fs::write(
        &path,
        r#"{
            "name": "unknown_field",
            "genome": "genomes/reference/g0_phototroph.asm",
            "seed": 42,
            "unknown_field": 1
        }"#,
    )
    .unwrap();
    let output = Command::new(headless_bin())
        .args(["--scenario", path.to_str().unwrap(), "--ticks", "1"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let shared_error = parse_scenario_str(&std::fs::read_to_string(&path).unwrap()).unwrap_err();
    assert!(
        stderr.contains(&shared_error),
        "stderr `{stderr}` must contain shared parser error `{shared_error}`"
    );
    assert!(shared_error.contains("unknown field `unknown_field`"));
    let _ = std::fs::remove_dir_all(&dir);
}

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

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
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
        config.initial_cells,
    )?;
    if founders.positions.is_some() {
        return Err("parity fixtures do not use explicit positions".into());
    }
    let genomes: Vec<_> = founders
        .roster
        .iter()
        .map(|(_, source)| vitagene_genome::assemble(source).map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    Simulation::new_with_founders(config, &genomes).map_err(|e| e.to_string())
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
fn shared_launch_plan_matches_cli_scenario_at_tick_0_and_after_n_ticks() {
    let root = repo_root();
    let resolver = AssetResolver::new(None, None, None, root.clone());
    let temp = std::env::temp_dir().join(format!("vitagene-vit115-parity-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir_all(&temp).unwrap();
    let cases = [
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

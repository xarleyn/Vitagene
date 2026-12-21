use super::*;

use crate::cli::{CliArgs, CompareHashFormat, ExportProfile, parse_args};
use crate::run::run;
use crate::scenario::{
    ScenarioFile, apply_scenario, bench_config, parse_scenario_str, validate_scenario,
};
use vitagene_core::Tick;
use vitagene_scheduler::lod::LodLevel;
use vitagene_scheduler::{LightAxis, LightGradient, SimConfig};

#[test]
fn parse_args_parses_all_flags() {
    let args = parse_args(
        [
            "--seed",
            "7",
            "--ticks",
            "15",
            "--cells",
            "3",
            "--width",
            "16",
            "--height",
            "20",
            "--max-cells",
            "50",
            "--genome",
            "g.asm",
            "--scenario",
            "s.json",
            "--summary-every",
            "5",
            "--gas-region",
            "3,9",
            "--report-json",
            "out.json",
            "--lod-level",
            "2",
            "--lod-out",
            "lod.json",
            "--lod-offset",
            "4",
            "--lod-limit",
            "8",
            "--lod-cell",
            "7",
            "--hash-every",
            "10",
            "--hash-checks",
            "checks.json",
            "--compare-hash-files",
            "a.json",
            "b.json",
            "--compare-hash-format",
            "text",
            "--metrics-out",
            "metrics.json",
            "--checkpoint-out",
            "checkpoint",
            "--replay-out",
            "replay.jsonl",
            "--artifacts-out",
            "artifacts.json",
            "--bundle-out",
            "bundle.json",
            "--verify-artifacts",
            "verify-artifacts.json",
            "--verify-bundle",
            "verify-bundle.json",
            "--verify-report",
            "verify-report.json",
            "--pre-registration",
            "pre.json",
            "--device-info",
            "device.json",
            "--assets-dir",
            "assets",
            "--no-timing",
            "--bench",
        ]
        .into_iter()
        .map(String::from),
    )
    .unwrap();
    assert_eq!(
        args,
        CliArgs {
            seed: Some(7),
            ticks: Some(15),
            cells: Some(3),
            width: Some(16),
            height: Some(20),
            max_cells: Some(50),
            genome: Some("g.asm".to_owned()),
            scenario: Some("s.json".to_owned()),
            summary_every: Some(5),
            gas_region: Some((3, 9)),
            report_json: Some("out.json".to_owned()),
            lod_level: Some(LodLevel::Cells),
            lod_out: Some("lod.json".to_owned()),
            lod_offset: Some(4),
            lod_limit: Some(8),
            lod_cell: Some(7),
            hash_every: Some(10),
            hash_checks: Some("checks.json".to_owned()),
            hash_checks_out: None,
            replay_journal: None,
            checkpoint_in: None,
            json_out: None,
            compare_hash_files: Some(("a.json".to_owned(), "b.json".to_owned())),
            compare_hash_format: Some(CompareHashFormat::Text),
            metrics_out: Some("metrics.json".to_owned()),
            checkpoint_out: Some("checkpoint".to_owned()),
            export_profile: ExportProfile::Current,
            replay_out: Some("replay.jsonl".to_owned()),
            artifacts_out: Some("artifacts.json".to_owned()),
            bundle_out: Some("bundle.json".to_owned()),
            verify_artifacts: Some("verify-artifacts.json".to_owned()),
            verify_bundle: Some("verify-bundle.json".to_owned()),
            verify_report: Some("verify-report.json".to_owned()),
            pre_registration: Some("pre.json".to_owned()),
            device_info: Some("device.json".to_owned()),
            assets_dir: Some("assets".to_owned()),
            leaderboard_out: None,
            leaderboard_group: None,
            leaderboard_life: None,
            leaderboard_sort: None,
            leaderboard_top: None,
            leaderboard_from_tick: None,
            leaderboard_to_tick: None,
            leaderboard_min_age: None,
            leaderboard_min_observations: None,
            leaderboard_pareto_x: None,
            leaderboard_pareto_y: None,
            leaderboard_asc: false,
            no_timing: true,
            bench: true,
            help: false,
            version: false,
        }
    );
}

#[test]
fn legacy_export_requires_an_explicit_profile_and_an_output() {
    let profile = |name| parse_args(["--export-profile", name].into_iter().map(String::from));
    assert_eq!(
        profile("current").unwrap().export_profile,
        ExportProfile::Current
    );
    let legacy = profile("legacy-v11").unwrap().export_profile;
    assert_eq!(legacy, ExportProfile::LegacyV11);
    assert!(legacy.validate(false).is_err());
    assert!(legacy.validate(true).is_ok());
    assert!(profile("legacy").is_err());
}

#[test]
fn parse_args_rejects_bad_input() {
    assert!(parse_args(["--seed"].into_iter().map(String::from)).is_err());
    assert!(parse_args(["--seed", "abc"].into_iter().map(String::from)).is_err());
    assert!(parse_args(["--ticks", "-1"].into_iter().map(String::from)).is_err());
    assert!(parse_args(["--lod-level", "9"].into_iter().map(String::from)).is_err());
    assert!(
        parse_args(
            ["--compare-hash-files", "only.json"]
                .into_iter()
                .map(String::from)
        )
        .is_err()
    );
    assert!(
        parse_args(
            ["--compare-hash-format", "yaml"]
                .into_iter()
                .map(String::from)
        )
        .is_err()
    );
    assert!(parse_args(["--bogus"].into_iter().map(String::from)).is_err());
    let help = parse_args(["--help"].into_iter().map(String::from)).unwrap();
    assert!(help.help);
}

#[test]
fn scenario_json_applies_overrides_and_rejects_unknown_fields() {
    let text = r#"{
            "name": "test",
            "seed": 9,
            "ticks": 12,
            "initial_cells": 2,
            "world_width_cells": 8,
            "world_height_cells": 6,
            "light_q16": 0,
            "nutrients_q16": 65536,
            "mutation_enabled": false
        }"#;
    let scenario: ScenarioFile = parse_scenario_str(text).unwrap();
    let mut config = SimConfig::default();
    apply_scenario(&mut config, &scenario);
    assert_eq!(config.seed, 9);
    assert_eq!(config.initial_cells, 2);
    assert_eq!(config.world.width_cells, 8);
    assert_eq!(config.world.height_cells, 6);
    assert_eq!(config.light_uniform_raw, 0);
    assert_eq!(config.nutrients_uniform_raw, 65_536);
    config.validate().unwrap();
    let bad = parse_scenario_str(r#"{"unknown_field": 1}"#);
    assert!(bad.is_err());

    let patterned: ScenarioFile = parse_scenario_str(
            r#"{
                "name": "patterns",
                "seeds_planned": [1, 2],
                "light_gradient": {"min_q16": 6554, "max_q16": 65536, "axis": "x"},
                "nutrient_patches": {"count": 2, "radius": 3, "inside_q16": 4194304, "outside_q16": 131072},
                "light_cycle": {"period_ticks": 12, "on_ticks": 8, "on_level_q16": 65536, "off_level_q16": 0},
                "seed": 77
            }"#,
        )
        .unwrap();
    let mut config = SimConfig::default();
    apply_scenario(&mut config, &patterned);
    assert_eq!(
        config.light_gradient,
        Some(LightGradient {
            min_raw: 6554,
            max_raw: 65536,
            axis: LightAxis::X
        })
    );
    let patches = config.nutrient_patches.unwrap();
    assert_eq!(patches.seed, 77);
    assert_eq!(patches.count, 2);
    let cycle = config.light_cycle.unwrap();
    assert_eq!(cycle.period_ticks, 12);
    assert_eq!(cycle.level_raw_at(Tick(8)), 0);
    assert!(config.validate().is_err(), "gradient + cycle conflict");
    config.light_gradient = None;
    config.validate().unwrap();
}

#[test]
fn scenario_schema_v2_parses_mixed_founders_patches_cycle_and_response() {
    let text = r#"{
            "schema_version": 2,
            "name": "v2",
            "founders": [
                {"genome": "g0.asm", "count": 2},
                {"genome": "g2.asm", "count": 1}
            ],
            "founder_positions_q16": [[65536, 131072], {"x_q16": 262144, "y_q16": 327680}, [393216, 458752]],
            "toxin_patches": {"seed": 5, "count": 2, "radius": 3, "inside_q16": 65536, "outside_q16": 0},
            "temperature_cycle": {"period_ticks": 24, "high_ticks": 12, "high_level_q16": 32768, "low_level_q16": -32768},
            "oxygen_q16": 65536,
            "carbon_dioxide_q16": 65536,
            "decomposition_rate_q16": 512,
            "temperature_response": {
                "reference_q16": 0,
                "safe_min_q16": -65536,
                "safe_max_q16": 65536,
                "reaction_min_factor_q16": 16384,
                "maintenance_slope_q16": 32768,
                "thermal_damage_per_span_raw": 256
            }
        }"#;
    let scenario: ScenarioFile = parse_scenario_str(text).unwrap();
    validate_scenario(&scenario).unwrap();
    let mut config = SimConfig::default();
    apply_scenario(&mut config, &scenario);
    config.validate().unwrap();
    assert_eq!(config.initial_cells, 3);
    assert_eq!(config.abiotic.decomposition_rate_q16.raw(), 512);
    assert_eq!(config.abiotic.oxygen_uniform_raw, 65_536);
    assert_eq!(config.abiotic.carbon_dioxide_uniform_raw, 65_536);
    assert_eq!(config.abiotic.toxin_patches.unwrap().count, 2);
    assert_eq!(config.abiotic.temperature_cycle.unwrap().high_ticks, 12);
    assert_eq!(config.abiotic.temperature.reaction_min_factor_raw, 16_384);
    assert_eq!(config.abiotic.temperature.thermal_damage_per_span_raw, 256);
    let positions = scenario.founder_positions_q16.as_ref().unwrap();
    assert_eq!(positions.len(), 3);

    // v1 scenario JSON without schema_version remains accepted and unchanged.
    let v1: ScenarioFile = parse_scenario_str(
        r#"{"name":"v1","genome":"g0.asm","seed":9,"initial_cells":2,"light_q16":0}"#,
    )
    .unwrap();
    validate_scenario(&v1).unwrap();
    let mut v1_config = SimConfig::default();
    apply_scenario(&mut v1_config, &v1);
    v1_config.validate().unwrap();
    assert_eq!(v1_config.seed, 9);
    assert_eq!(v1_config.initial_cells, 2);

    // Bad schema versions and conflicting patterns are rejected.
    let mut bad = scenario.clone();
    bad.schema_version = Some(3);
    assert!(validate_scenario(&bad).is_err());
    let conflict: ScenarioFile = parse_scenario_str(
        r#"{
            "schema_version": 2,
            "founders": [{"genome": "g0.asm", "count": 1}],
            "temperature_cycle": {"period_ticks": 12, "high_ticks": 6, "high_level_q16": 1, "low_level_q16": 0},
            "temperature_patches": {"count": 1, "radius": 1, "inside_q16": 1, "outside_q16": 0}
        }"#,
    )
    .unwrap();
    let mut conflict_config = SimConfig::default();
    apply_scenario(&mut conflict_config, &conflict);
    assert!(conflict_config.validate().is_err());
    assert!(parse_scenario_str(r#"{"schema_version":2,"bogus":1}"#).is_err());
}

#[test]
fn scenario_kin_fields_are_optional_defaulted_and_range_checked() {
    // Legacy scenarios without kin fields keep SimConfig defaults.
    let legacy: ScenarioFile =
        parse_scenario_str(r#"{"name":"legacy_kin","genome":"g0.asm","seed":1,"initial_cells":1}"#)
            .unwrap();
    assert_eq!(legacy.kin_relatedness_threshold_q16, None);
    assert_eq!(legacy.kin_mutation_probability_ppm, None);
    validate_scenario(&legacy).unwrap();
    let mut config = SimConfig::default();
    apply_scenario(&mut config, &legacy);
    assert_eq!(config.mechanics.kin_relatedness_threshold_q16, 32_768);
    assert_eq!(config.offspring.kin_mutation_probability_ppm, 5_000);
    config.validate().unwrap();

    // Non-default schema v2 values map to mechanics/offspring.
    let kin: ScenarioFile = parse_scenario_str(
        r#"{
            "schema_version": 2,
            "name": "kin",
            "kin_relatedness_threshold_q16": 49152,
            "kin_mutation_probability_ppm": 1000000
        }"#,
    )
    .unwrap();
    assert_eq!(kin.kin_relatedness_threshold_q16, Some(49_152));
    assert_eq!(kin.kin_mutation_probability_ppm, Some(1_000_000));
    validate_scenario(&kin).unwrap();
    let mut config = SimConfig::default();
    apply_scenario(&mut config, &kin);
    assert_eq!(config.mechanics.kin_relatedness_threshold_q16, 49_152);
    assert_eq!(config.offspring.kin_mutation_probability_ppm, 1_000_000);
    config.validate().unwrap();

    // Inclusive range boundaries are accepted.
    for source in [
        r#"{"schema_version":2,"kin_relatedness_threshold_q16":0,"kin_mutation_probability_ppm":0}"#,
        r#"{"schema_version":2,"kin_relatedness_threshold_q16":65536,"kin_mutation_probability_ppm":1000000}"#,
    ] {
        let boundary: ScenarioFile = parse_scenario_str(source).unwrap();
        validate_scenario(&boundary).unwrap();
        let mut boundary_config = SimConfig::default();
        apply_scenario(&mut boundary_config, &boundary);
        boundary_config.validate().unwrap();
    }

    // Out-of-range values are rejected with field-specific errors.
    let low_threshold: ScenarioFile =
        parse_scenario_str(r#"{"schema_version":2,"kin_relatedness_threshold_q16":-1}"#).unwrap();
    let error = validate_scenario(&low_threshold).unwrap_err();
    assert!(error.contains("kin_relatedness_threshold_q16"), "{error}");
    let high_threshold: ScenarioFile =
        parse_scenario_str(r#"{"schema_version":2,"kin_relatedness_threshold_q16":65537}"#)
            .unwrap();
    let error = validate_scenario(&high_threshold).unwrap_err();
    assert!(error.contains("kin_relatedness_threshold_q16"), "{error}");
    let high_ppm: ScenarioFile =
        parse_scenario_str(r#"{"schema_version":2,"kin_mutation_probability_ppm":1000001}"#)
            .unwrap();
    let error = validate_scenario(&high_ppm).unwrap_err();
    assert!(error.contains("kin_mutation_probability_ppm"), "{error}");

    // Wrong types are rejected at parse time.
    for source in [
        r#"{"kin_relatedness_threshold_q16":"0.5"}"#,
        r#"{"kin_relatedness_threshold_q16":32768.5}"#,
        r#"{"kin_mutation_probability_ppm":-1}"#,
        r#"{"kin_mutation_probability_ppm":true}"#,
        r#"{"kin_mutation_probability_ppm":1,"kin_mutation_probability_ppm":2}"#,
    ] {
        assert!(
            parse_scenario_str(source).is_err(),
            "expected parse error for {source}"
        );
    }
}

#[test]
fn bench_config_auto_sizes_world_for_thousand_and_ten_thousand_cells() {
    let c1k = bench_config(1_000, 42, None, None, None).unwrap();
    c1k.validate().unwrap();
    assert_eq!(c1k.initial_cells, 1_000);
    assert_eq!(c1k.max_cells, 2_016);
    assert_eq!(c1k.cell.initial_energy_raw, BENCH_INITIAL_ENERGY_RAW);
    assert!(c1k.world.width_cells >= 80);

    let c10k = bench_config(10_000, 42, None, None, None).unwrap();
    c10k.validate().unwrap();
    assert_eq!(c10k.initial_cells, 10_000);
    assert!(c10k.world.width_cells >= 224);
    assert!(bench_config(0, 42, None, None, None).is_err());
    assert!(bench_config(10, 42, None, None, Some(5)).is_err());
}

#[test]
fn run_small_simulation_succeeds_and_reports_division() {
    let args = CliArgs {
        seed: Some(42),
        ticks: Some(100),
        cells: Some(2),
        summary_every: Some(0),
        ..CliArgs::default()
    };
    run(args).unwrap();
}

#[test]
fn s2_uniform_control_scenario_has_equal_total_nutrient_mass() {
    let patchy: ScenarioFile = parse_scenario_str(include_str!(
        "../../../../assets/scenarios/s2_patchy_nutrients.json"
    ))
    .unwrap();
    let uniform: ScenarioFile = parse_scenario_str(include_str!(
        "../../../../assets/scenarios/s2_uniform_control.json"
    ))
    .unwrap();
    let mut patchy_config = SimConfig::default();
    apply_scenario(&mut patchy_config, &patchy);
    patchy_config.validate().unwrap();
    let mut uniform_config = SimConfig::default();
    apply_scenario(&mut uniform_config, &uniform);
    uniform_config.validate().unwrap();
    assert_eq!(patchy_config.world.width_cells, 512);
    assert_eq!(patchy_config.world.height_cells, 512);

    let pattern = patchy_config.nutrient_patches.unwrap();
    let width = patchy_config.world.width_cells;
    let height = patchy_config.world.height_cells;
    let mut grid = vec![false; (width * height) as usize];
    for (cx, cy) in vitagene_scheduler::nutrient_patch_centers(&pattern, width, height) {
        let r = i64::from(pattern.radius);
        let y0 = (i64::from(cy) - r).max(0) as u32;
        let y1 = (i64::from(cy) + r).min(i64::from(height) - 1) as u32;
        let x0 = (i64::from(cx) - r).max(0) as u32;
        let x1 = (i64::from(cx) + r).min(i64::from(width) - 1) as u32;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let dx = i64::from(x) - i64::from(cx);
                let dy = i64::from(y) - i64::from(cy);
                if dx * dx + dy * dy <= r * r {
                    grid[(y * width + x) as usize] = true;
                }
            }
        }
    }
    let inside = grid.iter().filter(|value| **value).count() as i64;
    let cells = i64::from(width) * i64::from(height);
    let patchy_total =
        inside * i64::from(pattern.inside_raw) + (cells - inside) * i64::from(pattern.outside_raw);
    let uniform_total = cells * i64::from(uniform_config.nutrients_uniform_raw);
    assert_eq!(inside, 5_654);
    assert_eq!(patchy_total, uniform_total);
    assert_eq!(patchy_total, 57_333_252_096);
}

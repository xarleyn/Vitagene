//! Shared scenario schema, parser, validation, founder loading and config
//! application for the headless CLI and the desktop application.
//!
//! This file is included by `apps/headless/src/main.rs` and by
//! `apps/desktop/src/main.rs` through `#[path]`. It intentionally depends only
//! on `std`, `vitagene_genome`, `vitagene_scheduler` and the shared `assets`/`scenario_json`
//! modules so both binaries validate scenario JSON through one implementation.

use std::collections::BTreeMap;
use std::path::Path;

use vitagene_scheduler::{
    FounderPosition, LightAxis, LightCycle, LightGradient, NutrientPatchPattern, Ruleset,
    ScenarioFieldChannel, SimConfig, TemperatureCycle, TemperaturePatchPattern, ToxinPatchPattern,
    four_shoals,
};

use crate::assets::{AssetResolver, DEFAULT_GENOME_REL};
use crate::scenario_json::{JsonValue, parse_json};

/// Default run length when a scenario omits `ticks` (matches the CLI default).
pub const DEFAULT_SCENARIO_TICKS: u64 = 120;
/// Default summary cadence when a scenario omits `summary_every`.
pub const DEFAULT_SCENARIO_SUMMARY_EVERY: u64 = 60;
/// Denominator for `kin_mutation_probability_ppm` (matches
/// `vitagene_evolution::MUTATION_RATE_SCALE`).
pub const KIN_MUTATION_PROBABILITY_MAX_PPM: u32 = 1_000_000;
/// Maximum Q16.16 relatedness threshold (`1.0`, matches `LIGHT_FULL_RAW`).
pub const KIN_RELATEDNESS_THRESHOLD_MAX_Q16: i32 = vitagene_scheduler::LIGHT_FULL_RAW;

/// Optional JSON scenario file applied on top of `SimConfig::default()`;
/// explicit CLI arguments / desktop draft fields override scenario values.
///
/// Schema v1 fields (`genome`, `founder_roster`, ...) remain accepted; schema
/// v2 adds `schema_version: 2`, an ordered `founders` list with optional
/// explicit `founder_positions_q16`, toxin/temperature patches, temperature
/// cycle, static gas fields, abiotic decomposition rate, temperature response
/// and optional kin-recognition and surface-compatibility overrides. Ruleset 4
/// additionally permits per-gas patch patterns and diffusion coefficients.
/// Unknown fields are rejected.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScenarioFile {
    pub schema_version: Option<u32>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub seeds_planned: Option<Vec<u64>>,
    pub founder_roster: Option<FounderRoster>,
    /// Schema v2 ordered founder list; repeated `genome` entries with `count`
    /// change abundance, never behavior.
    pub founders: Option<Vec<FounderSpecFile>>,
    /// Optional explicit deterministic founder positions in roster order.
    pub founder_positions_q16: Option<Vec<FounderPositionFile>>,
    /// Optional founder layout (`lattice` default, `four_shoals` or `explicit`).
    pub founder_layout: Option<String>,
    pub ruleset_version: Option<u32>,
    pub genome: Option<String>,
    pub seed: Option<u64>,
    pub ticks: Option<u64>,
    pub initial_cells: Option<u32>,
    pub max_cells: Option<u32>,
    pub world_width_cells: Option<u32>,
    pub world_height_cells: Option<u32>,
    pub cell_size_q16: Option<i32>,
    pub chunk_size: Option<u32>,
    pub founder_spacing_q16: Option<i32>,
    pub light_q16: Option<i32>,
    pub light_gradient_q16: Option<i32>,
    pub light_gradient: Option<LightGradientFile>,
    pub light_cycle: Option<LightCycleFile>,
    pub nutrients_q16: Option<i32>,
    pub nutrient_patches: Option<NutrientPatchesFile>,
    pub toxin_patches: Option<NutrientPatchesFile>,
    pub toxins_q16: Option<i32>,
    pub temperature_q16: Option<i32>,
    pub temperature_patches: Option<NutrientPatchesFile>,
    pub temperature_cycle: Option<TemperatureCycleFile>,
    pub oxygen_q16: Option<i32>,
    pub carbon_dioxide_q16: Option<i32>,
    pub oxygen_patches: Option<NutrientPatchesFile>,
    pub carbon_dioxide_patches: Option<NutrientPatchesFile>,
    pub oxygen_diffusion_q16: Option<i32>,
    pub carbon_dioxide_diffusion_q16: Option<i32>,
    pub decomposition_rate_q16: Option<i32>,
    pub temperature_response: Option<TemperatureResponseFile>,
    pub initial_fuel_raw: Option<i64>,
    pub initial_detritus_raw: Option<i64>,
    pub mutation_enabled: Option<bool>,
    pub mutation_rate_ppm: Option<u32>,
    /// Optional schema v2 kin relatedness threshold (`r >= threshold` means
    /// kin, Q16.16 in `[0, 65_536]`); default `32_768`.
    pub kin_relatedness_threshold_q16: Option<i32>,
    /// Optional schema v2 `KIN1` mutation retarget probability in ppm
    /// (`[0, 1_000_000]`); default `5_000`.
    pub kin_mutation_probability_ppm: Option<u32>,
    /// Optional contact gate applied after partner selection. An omitted
    /// switch preserves the base config, including the living preset's off state.
    pub surface_compatibility_enabled: Option<bool>,
    pub attach_min_surface_similarity_q16: Option<i32>,
    pub exchange_min_surface_similarity_q16: Option<i32>,
    pub puncture_min_surface_similarity_q16: Option<i32>,
    pub digest_min_surface_similarity_q16: Option<i32>,
    pub summary_every: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FounderSpecFile {
    pub genome: String,
    pub count: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FounderPositionFile {
    Object { x_q16: i32, y_q16: i32 },
    Pair([i32; 2]),
}

impl FounderPositionFile {
    fn position(self) -> FounderPosition {
        let (x, y) = match self {
            Self::Object { x_q16, y_q16 } | Self::Pair([x_q16, y_q16]) => (x_q16, y_q16),
        };
        let mut position = FounderPosition::ZERO;
        position.x.0 = x;
        position.y.0 = y;
        position
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemperatureCycleFile {
    pub period_ticks: u64,
    pub high_ticks: u64,
    pub high_level_q16: i32,
    pub low_level_q16: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TemperatureResponseFile {
    pub reference_q16: Option<i32>,
    pub safe_min_q16: Option<i32>,
    pub safe_max_q16: Option<i32>,
    pub reaction_min_factor_q16: Option<i32>,
    pub maintenance_slope_q16: Option<i32>,
    pub thermal_damage_per_span_raw: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GradientAxisFile {
    X,
    Y,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LightGradientFile {
    pub min_q16: i32,
    pub max_q16: i32,
    pub axis: GradientAxisFile,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NutrientPatchesFile {
    pub seed: Option<u64>,
    pub count: u32,
    pub radius: u32,
    pub inside_q16: i32,
    pub outside_q16: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LightCycleFile {
    pub period_ticks: u64,
    pub on_ticks: u64,
    pub on_level_q16: i32,
    pub off_level_q16: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FounderRoster {
    Preset(String),
    Paths(Vec<String>),
    /// Schema v2: cycle eight inherited PHN1 variants per roster slot.
    VariedV1(Vec<String>),
}

fn set_field<T>(
    slot: &mut Option<T>,
    value: JsonValue,
    field: &str,
    parse: impl FnOnce(JsonValue, &str) -> Result<T, String>,
) -> Result<(), String> {
    if slot.is_some() {
        return Err(format!("duplicate field `{field}`"));
    }
    *slot = Some(parse(value, field)?);
    Ok(())
}

fn missing(field: &str, context: &str) -> String {
    format!("missing field `{field}` in {context}")
}

fn require<T>(slot: Option<T>, field: &str, context: &str) -> Result<T, String> {
    slot.ok_or_else(|| missing(field, context))
}

fn parse_founder_spec(value: JsonValue) -> Result<FounderSpecFile, String> {
    let entries = value.into_object("founders entry")?;
    let mut genome = None;
    let mut count = None;
    for (key, value) in entries {
        match key.as_str() {
            "genome" | "path" => set_field(&mut genome, value, "genome", |v, f| v.into_string(f))?,
            "count" => set_field(&mut count, value, "count", JsonValue::into_u32)?,
            other => {
                return Err(format!(
                    "unknown field `{other}` in founders entry; expected genome/path or count"
                ));
            }
        }
    }
    Ok(FounderSpecFile {
        genome: require(genome, "genome", "founders entry")?,
        count,
    })
}

fn parse_founder_position(value: JsonValue) -> Result<FounderPositionFile, String> {
    match value {
        JsonValue::Array(values) => {
            if values.len() != 2 {
                return Err("founder position array must contain exactly two integers".into());
            }
            let mut iter = values.into_iter();
            let x = iter
                .next()
                .expect("length checked")
                .into_i32("founder_positions_q16")?;
            let y = iter
                .next()
                .expect("length checked")
                .into_i32("founder_positions_q16")?;
            Ok(FounderPositionFile::Pair([x, y]))
        }
        JsonValue::Object(entries) => {
            let mut x = None;
            let mut y = None;
            for (key, value) in entries {
                match key.as_str() {
                    "x_q16" => set_field(&mut x, value, "x_q16", JsonValue::into_i32)?,
                    "y_q16" => set_field(&mut y, value, "y_q16", JsonValue::into_i32)?,
                    other => {
                        return Err(format!(
                            "unknown field `{other}` in founder position; expected x_q16 or y_q16"
                        ));
                    }
                }
            }
            Ok(FounderPositionFile::Object {
                x_q16: require(x, "x_q16", "founder position")?,
                y_q16: require(y, "y_q16", "founder position")?,
            })
        }
        other => Err(format!(
            "invalid founder position: expected [x, y] or object, found {}",
            other.kind()
        )),
    }
}

fn parse_positions(value: JsonValue) -> Result<Vec<FounderPositionFile>, String> {
    value
        .into_array("founder_positions_q16")?
        .into_iter()
        .map(parse_founder_position)
        .collect()
}

fn parse_founder_roster(value: JsonValue) -> Result<FounderRoster, String> {
    let paths = |values: Vec<JsonValue>| {
        values
            .into_iter()
            .map(|value| value.into_string("founder_roster"))
            .collect::<Result<Vec<_>, _>>()
    };
    match value {
        JsonValue::String(preset) => Ok(FounderRoster::Preset(preset)),
        JsonValue::Array(values) => Ok(FounderRoster::Paths(paths(values)?)),
        JsonValue::Object(mut fields) => {
            if fields.len() != 1 || fields[0].0 != "varied_v1" {
                return Err("founder_roster object requires exactly one varied_v1 list".into());
            }
            let values = fields.remove(0).1.into_array("varied_v1")?;
            Ok(FounderRoster::VariedV1(paths(values)?))
        }
        other => Err(format!(
            "invalid type for `founder_roster`: expected string, array or varied_v1 object, found {}",
            other.kind()
        )),
    }
}

fn parse_light_gradient(value: JsonValue) -> Result<LightGradientFile, String> {
    let entries = value.into_object("light_gradient")?;
    let mut min = None;
    let mut max = None;
    let mut axis = None;
    for (key, value) in entries {
        match key.as_str() {
            "min_q16" => set_field(&mut min, value, "min_q16", JsonValue::into_i32)?,
            "max_q16" => set_field(&mut max, value, "max_q16", JsonValue::into_i32)?,
            "axis" => {
                if axis.is_some() {
                    return Err("duplicate field `axis`".into());
                }
                let raw = value.into_string("axis")?;
                axis = Some(match raw.as_str() {
                    "x" => GradientAxisFile::X,
                    "y" => GradientAxisFile::Y,
                    other => {
                        return Err(format!(
                            "unknown light_gradient axis `{other}`: expected `x` or `y`"
                        ));
                    }
                });
            }
            other => {
                return Err(format!(
                    "unknown field `{other}` in light_gradient; expected min_q16, max_q16 or axis"
                ));
            }
        }
    }
    Ok(LightGradientFile {
        min_q16: require(min, "min_q16", "light_gradient")?,
        max_q16: require(max, "max_q16", "light_gradient")?,
        axis: require(axis, "axis", "light_gradient")?,
    })
}

fn parse_patches(value: JsonValue, context: &str) -> Result<NutrientPatchesFile, String> {
    let entries = value.into_object(context)?;
    let mut seed = None;
    let mut count = None;
    let mut radius = None;
    let mut inside = None;
    let mut outside = None;
    for (key, value) in entries {
        match key.as_str() {
            "seed" => set_field(&mut seed, value, "seed", JsonValue::into_u64)?,
            "count" => set_field(&mut count, value, "count", JsonValue::into_u32)?,
            "radius" => set_field(&mut radius, value, "radius", JsonValue::into_u32)?,
            "inside_q16" => set_field(&mut inside, value, "inside_q16", JsonValue::into_i32)?,
            "outside_q16" => set_field(&mut outside, value, "outside_q16", JsonValue::into_i32)?,
            other => {
                return Err(format!(
                    "unknown field `{other}` in {context}; expected seed, count, radius, inside_q16 or outside_q16"
                ));
            }
        }
    }
    Ok(NutrientPatchesFile {
        seed,
        count: require(count, "count", context)?,
        radius: require(radius, "radius", context)?,
        inside_q16: require(inside, "inside_q16", context)?,
        outside_q16: require(outside, "outside_q16", context)?,
    })
}

fn parse_light_cycle(value: JsonValue) -> Result<LightCycleFile, String> {
    let entries = value.into_object("light_cycle")?;
    let mut period = None;
    let mut on = None;
    let mut on_level = None;
    let mut off_level = None;
    for (key, value) in entries {
        match key.as_str() {
            "period_ticks" => set_field(&mut period, value, "period_ticks", JsonValue::into_u64)?,
            "on_ticks" => set_field(&mut on, value, "on_ticks", JsonValue::into_u64)?,
            "on_level_q16" => set_field(&mut on_level, value, "on_level_q16", JsonValue::into_i32)?,
            "off_level_q16" => {
                set_field(&mut off_level, value, "off_level_q16", JsonValue::into_i32)?
            }
            other => {
                return Err(format!(
                    "unknown field `{other}` in light_cycle; expected period_ticks, on_ticks, on_level_q16 or off_level_q16"
                ));
            }
        }
    }
    Ok(LightCycleFile {
        period_ticks: require(period, "period_ticks", "light_cycle")?,
        on_ticks: require(on, "on_ticks", "light_cycle")?,
        on_level_q16: require(on_level, "on_level_q16", "light_cycle")?,
        off_level_q16: require(off_level, "off_level_q16", "light_cycle")?,
    })
}

fn parse_temperature_cycle(value: JsonValue) -> Result<TemperatureCycleFile, String> {
    let entries = value.into_object("temperature_cycle")?;
    let mut period = None;
    let mut high = None;
    let mut high_level = None;
    let mut low_level = None;
    for (key, value) in entries {
        match key.as_str() {
            "period_ticks" => set_field(&mut period, value, "period_ticks", JsonValue::into_u64)?,
            "high_ticks" | "on_ticks" => {
                set_field(&mut high, value, "high_ticks", JsonValue::into_u64)?
            }
            "high_level_q16" | "on_level_q16" => set_field(
                &mut high_level,
                value,
                "high_level_q16",
                JsonValue::into_i32,
            )?,
            "low_level_q16" | "off_level_q16" => {
                set_field(&mut low_level, value, "low_level_q16", JsonValue::into_i32)?
            }
            other => {
                return Err(format!(
                    "unknown field `{other}` in temperature_cycle; expected period_ticks, high_ticks, high_level_q16 or low_level_q16"
                ));
            }
        }
    }
    Ok(TemperatureCycleFile {
        period_ticks: require(period, "period_ticks", "temperature_cycle")?,
        high_ticks: require(high, "high_ticks", "temperature_cycle")?,
        high_level_q16: require(high_level, "high_level_q16", "temperature_cycle")?,
        low_level_q16: require(low_level, "low_level_q16", "temperature_cycle")?,
    })
}

fn parse_temperature_response(value: JsonValue) -> Result<TemperatureResponseFile, String> {
    let entries = value.into_object("temperature_response")?;
    let mut response = TemperatureResponseFile::default();
    for (key, value) in entries {
        match key.as_str() {
            "reference_q16" => set_field(
                &mut response.reference_q16,
                value,
                "reference_q16",
                JsonValue::into_i32,
            )?,
            "safe_min_q16" => set_field(
                &mut response.safe_min_q16,
                value,
                "safe_min_q16",
                JsonValue::into_i32,
            )?,
            "safe_max_q16" => set_field(
                &mut response.safe_max_q16,
                value,
                "safe_max_q16",
                JsonValue::into_i32,
            )?,
            "reaction_min_factor_q16" => set_field(
                &mut response.reaction_min_factor_q16,
                value,
                "reaction_min_factor_q16",
                JsonValue::into_i32,
            )?,
            "maintenance_slope_q16" => set_field(
                &mut response.maintenance_slope_q16,
                value,
                "maintenance_slope_q16",
                JsonValue::into_i32,
            )?,
            "thermal_damage_per_span_raw" => set_field(
                &mut response.thermal_damage_per_span_raw,
                value,
                "thermal_damage_per_span_raw",
                JsonValue::into_i32,
            )?,
            other => {
                return Err(format!(
                    "unknown field `{other}` in temperature_response; expected reference_q16, safe_min_q16, safe_max_q16, reaction_min_factor_q16, maintenance_slope_q16 or thermal_damage_per_span_raw"
                ));
            }
        }
    }
    Ok(response)
}

/// Parses scenario JSON into the canonical `ScenarioFile` schema. Unknown
/// fields, duplicate fields, wrong types and malformed JSON are rejected with
/// deterministic errors shared by the CLI and desktop.
pub fn parse_scenario_str(source: &str) -> Result<ScenarioFile, String> {
    let root = parse_json(source)?;
    let entries = root.into_object("scenario")?;
    let mut file = ScenarioFile::default();
    for (key, value) in entries {
        match key.as_str() {
            "schema_version" => set_field(
                &mut file.schema_version,
                value,
                "schema_version",
                JsonValue::into_u32,
            )?,
            "name" => set_field(&mut file.name, value, "name", JsonValue::into_string)?,
            "description" => set_field(
                &mut file.description,
                value,
                "description",
                JsonValue::into_string,
            )?,
            "seeds_planned" => {
                if file.seeds_planned.is_some() {
                    return Err("duplicate field `seeds_planned`".into());
                }
                let values = value.into_array("seeds_planned")?;
                let mut seeds = Vec::with_capacity(values.len());
                for item in values {
                    seeds.push(item.into_u64("seeds_planned")?);
                }
                file.seeds_planned = Some(seeds);
            }
            "founder_roster" => {
                if file.founder_roster.is_some() {
                    return Err("duplicate field `founder_roster`".into());
                }
                file.founder_roster = Some(parse_founder_roster(value)?);
            }
            "founders" => {
                if file.founders.is_some() {
                    return Err("duplicate field `founders`".into());
                }
                let values = value.into_array("founders")?;
                let mut founders = Vec::with_capacity(values.len());
                for item in values {
                    founders.push(parse_founder_spec(item)?);
                }
                file.founders = Some(founders);
            }
            "founder_positions_q16" | "founder_positions" => {
                if file.founder_positions_q16.is_some() {
                    return Err("duplicate field `founder_positions_q16`".into());
                }
                file.founder_positions_q16 = Some(parse_positions(value)?);
            }
            "founder_layout" => set_field(
                &mut file.founder_layout,
                value,
                "founder_layout",
                JsonValue::into_string,
            )?,
            "ruleset_version" => set_field(
                &mut file.ruleset_version,
                value,
                "ruleset_version",
                JsonValue::into_u32,
            )?,
            "genome" => set_field(&mut file.genome, value, "genome", JsonValue::into_string)?,
            "seed" => set_field(&mut file.seed, value, "seed", JsonValue::into_u64)?,
            "ticks" => set_field(&mut file.ticks, value, "ticks", JsonValue::into_u64)?,
            "initial_cells" => set_field(
                &mut file.initial_cells,
                value,
                "initial_cells",
                JsonValue::into_u32,
            )?,
            "max_cells" => set_field(&mut file.max_cells, value, "max_cells", JsonValue::into_u32)?,
            "world_width_cells" => set_field(
                &mut file.world_width_cells,
                value,
                "world_width_cells",
                JsonValue::into_u32,
            )?,
            "world_height_cells" => set_field(
                &mut file.world_height_cells,
                value,
                "world_height_cells",
                JsonValue::into_u32,
            )?,
            "cell_size_q16" => set_field(
                &mut file.cell_size_q16,
                value,
                "cell_size_q16",
                JsonValue::into_i32,
            )?,
            "chunk_size" => set_field(
                &mut file.chunk_size,
                value,
                "chunk_size",
                JsonValue::into_u32,
            )?,
            "founder_spacing_q16" => set_field(
                &mut file.founder_spacing_q16,
                value,
                "founder_spacing_q16",
                JsonValue::into_i32,
            )?,
            "light_q16" => set_field(&mut file.light_q16, value, "light_q16", JsonValue::into_i32)?,
            "light_gradient_q16" => set_field(
                &mut file.light_gradient_q16,
                value,
                "light_gradient_q16",
                JsonValue::into_i32,
            )?,
            "light_gradient" => {
                if file.light_gradient.is_some() {
                    return Err("duplicate field `light_gradient`".into());
                }
                file.light_gradient = Some(parse_light_gradient(value)?);
            }
            "light_cycle" => {
                if file.light_cycle.is_some() {
                    return Err("duplicate field `light_cycle`".into());
                }
                file.light_cycle = Some(parse_light_cycle(value)?);
            }
            "nutrients_q16" => set_field(
                &mut file.nutrients_q16,
                value,
                "nutrients_q16",
                JsonValue::into_i32,
            )?,
            "nutrient_patches" => {
                if file.nutrient_patches.is_some() {
                    return Err("duplicate field `nutrient_patches`".into());
                }
                file.nutrient_patches = Some(parse_patches(value, "nutrient_patches")?);
            }
            "toxin_patches" => {
                if file.toxin_patches.is_some() {
                    return Err("duplicate field `toxin_patches`".into());
                }
                file.toxin_patches = Some(parse_patches(value, "toxin_patches")?);
            }
            "toxins_q16" => set_field(
                &mut file.toxins_q16,
                value,
                "toxins_q16",
                JsonValue::into_i32,
            )?,
            "temperature_q16" => set_field(
                &mut file.temperature_q16,
                value,
                "temperature_q16",
                JsonValue::into_i32,
            )?,
            "temperature_patches" => {
                if file.temperature_patches.is_some() {
                    return Err("duplicate field `temperature_patches`".into());
                }
                file.temperature_patches = Some(parse_patches(value, "temperature_patches")?);
            }
            "temperature_cycle" => {
                if file.temperature_cycle.is_some() {
                    return Err("duplicate field `temperature_cycle`".into());
                }
                file.temperature_cycle = Some(parse_temperature_cycle(value)?);
            }
            "oxygen_q16" | "o2_q16" => set_field(
                &mut file.oxygen_q16,
                value,
                "oxygen_q16",
                JsonValue::into_i32,
            )?,
            "carbon_dioxide_q16" | "co2_q16" => set_field(
                &mut file.carbon_dioxide_q16,
                value,
                "carbon_dioxide_q16",
                JsonValue::into_i32,
            )?,
            "oxygen_patches" => set_field(
                &mut file.oxygen_patches,
                value,
                "oxygen_patches",
                parse_patches,
            )?,
            "carbon_dioxide_patches" => set_field(
                &mut file.carbon_dioxide_patches,
                value,
                "carbon_dioxide_patches",
                parse_patches,
            )?,
            "oxygen_diffusion_q16" => set_field(
                &mut file.oxygen_diffusion_q16,
                value,
                "oxygen_diffusion_q16",
                JsonValue::into_i32,
            )?,
            "carbon_dioxide_diffusion_q16" => set_field(
                &mut file.carbon_dioxide_diffusion_q16,
                value,
                "carbon_dioxide_diffusion_q16",
                JsonValue::into_i32,
            )?,
            "decomposition_rate_q16" => set_field(
                &mut file.decomposition_rate_q16,
                value,
                "decomposition_rate_q16",
                JsonValue::into_i32,
            )?,
            "temperature_response" => {
                if file.temperature_response.is_some() {
                    return Err("duplicate field `temperature_response`".into());
                }
                file.temperature_response = Some(parse_temperature_response(value)?);
            }
            "initial_fuel_raw" => set_field(
                &mut file.initial_fuel_raw,
                value,
                "initial_fuel_raw",
                JsonValue::into_i64,
            )?,
            "initial_detritus_raw" => set_field(
                &mut file.initial_detritus_raw,
                value,
                "initial_detritus_raw",
                JsonValue::into_i64,
            )?,
            "mutation_enabled" => set_field(
                &mut file.mutation_enabled,
                value,
                "mutation_enabled",
                JsonValue::into_bool,
            )?,
            "mutation_rate_ppm" => set_field(
                &mut file.mutation_rate_ppm,
                value,
                "mutation_rate_ppm",
                JsonValue::into_u32,
            )?,
            "kin_relatedness_threshold_q16" => set_field(
                &mut file.kin_relatedness_threshold_q16,
                value,
                "kin_relatedness_threshold_q16",
                JsonValue::into_i32,
            )?,
            "kin_mutation_probability_ppm" => set_field(
                &mut file.kin_mutation_probability_ppm,
                value,
                "kin_mutation_probability_ppm",
                JsonValue::into_u32,
            )?,
            "surface_compatibility_enabled" => set_field(
                &mut file.surface_compatibility_enabled,
                value,
                "surface_compatibility_enabled",
                JsonValue::into_bool,
            )?,
            "attach_min_surface_similarity_q16" => set_field(
                &mut file.attach_min_surface_similarity_q16,
                value,
                "attach_min_surface_similarity_q16",
                JsonValue::into_i32,
            )?,
            "exchange_min_surface_similarity_q16" => set_field(
                &mut file.exchange_min_surface_similarity_q16,
                value,
                "exchange_min_surface_similarity_q16",
                JsonValue::into_i32,
            )?,
            "puncture_min_surface_similarity_q16" => set_field(
                &mut file.puncture_min_surface_similarity_q16,
                value,
                "puncture_min_surface_similarity_q16",
                JsonValue::into_i32,
            )?,
            "digest_min_surface_similarity_q16" => set_field(
                &mut file.digest_min_surface_similarity_q16,
                value,
                "digest_min_surface_similarity_q16",
                JsonValue::into_i32,
            )?,
            "summary_every" => set_field(
                &mut file.summary_every,
                value,
                "summary_every",
                JsonValue::into_u64,
            )?,
            other => {
                return Err(format!(
                    "unknown field `{other}` in scenario; expected a schema v1/v2 scenario field"
                ));
            }
        }
    }
    Ok(file)
}

/// Validates schema version and founder/pattern declarations for a scenario
/// file. Returns deterministic, user-readable errors; semantic field ranges
/// are additionally validated by [`SimConfig::validate`].
pub fn validate_scenario(scenario: &ScenarioFile) -> Result<(), String> {
    if let Some(version) = scenario.schema_version
        && version != 1
        && version != 2
    {
        return Err(format!(
            "unsupported scenario schema_version {version}: expected 1 or 2"
        ));
    }
    if let Some(version) = scenario.ruleset_version
        && Ruleset::from_version(version).is_none()
    {
        return Err(format!("unknown ruleset_version {version}"));
    }
    let gas_cycle = scenario
        .ruleset_version
        .and_then(Ruleset::from_version)
        .is_some_and(Ruleset::uses_gas_cycle);
    for (name, initial, patches, rate) in [
        (
            "oxygen",
            scenario.oxygen_q16,
            &scenario.oxygen_patches,
            scenario.oxygen_diffusion_q16,
        ),
        (
            "carbon_dioxide",
            scenario.carbon_dioxide_q16,
            &scenario.carbon_dioxide_patches,
            scenario.carbon_dioxide_diffusion_q16,
        ),
    ] {
        if !gas_cycle && (patches.is_some() || rate.is_some()) {
            return Err(format!(
                "{name} patches and diffusion require the gas cycle"
            ));
        }
        if let Some(rate) = rate
            && !(0..=vitagene_scheduler::LIGHT_FULL_RAW).contains(&rate)
        {
            return Err(format!(
                "{name}_diffusion_q16 {rate} must be within Q16.16 [0, 65536]"
            ));
        }
        if gas_cycle && initial.is_some_and(|v| v < 0) {
            return Err(format!("{name}_q16 must be non-negative"));
        }
        if let Some(pattern) = patches
            && (!(1..=vitagene_scheduler::MAX_GAS_PATCHES).contains(&pattern.count)
                || pattern.radius == 0
                || pattern.inside_q16 < 0
                || pattern.outside_q16 < 0)
        {
            return Err(format!(
                "{name}_patches require count within [1, {}], positive radius and non-negative levels",
                vitagene_scheduler::MAX_GAS_PATCHES
            ));
        }
    }
    if let Some(threshold) = scenario.kin_relatedness_threshold_q16
        && !(0..=KIN_RELATEDNESS_THRESHOLD_MAX_Q16).contains(&threshold)
    {
        return Err(format!(
            "kin_relatedness_threshold_q16 {threshold} must be within Q16.16 [0, {KIN_RELATEDNESS_THRESHOLD_MAX_Q16}]"
        ));
    }
    if let Some(ppm) = scenario.kin_mutation_probability_ppm
        && ppm > KIN_MUTATION_PROBABILITY_MAX_PPM
    {
        return Err(format!(
            "kin_mutation_probability_ppm {ppm} must be within [0, {KIN_MUTATION_PROBABILITY_MAX_PPM}]"
        ));
    }
    for (name, threshold) in [
        (
            "attach_min_surface_similarity_q16",
            scenario.attach_min_surface_similarity_q16,
        ),
        (
            "exchange_min_surface_similarity_q16",
            scenario.exchange_min_surface_similarity_q16,
        ),
        (
            "puncture_min_surface_similarity_q16",
            scenario.puncture_min_surface_similarity_q16,
        ),
        (
            "digest_min_surface_similarity_q16",
            scenario.digest_min_surface_similarity_q16,
        ),
    ] {
        let max = vitagene_scheduler::SURFACE_SIMILARITY_ONE_RAW;
        if let Some(value) = threshold
            && !(0..=max).contains(&value)
        {
            return Err(format!("{name} {value} must be within Q16.16 [0, {max}]"));
        }
    }
    let selected = usize::from(scenario.genome.is_some())
        + usize::from(scenario.founder_roster.is_some())
        + usize::from(scenario.founders.is_some());
    if selected > 1 {
        return Err("use only one of genome, founder_roster or founders".into());
    }
    if let Some(FounderRoster::VariedV1(paths)) = &scenario.founder_roster
        && (scenario.schema_version != Some(2) || paths.is_empty())
    {
        return Err("varied_v1 requires schema_version 2 and a non-empty founder roster".into());
    }
    if scenario.founder_positions_q16.is_some() && scenario.founders.is_none() {
        return Err("founder_positions_q16 requires founders".into());
    }
    if let Some(layout) = scenario.founder_layout.as_deref() {
        match layout {
            "lattice" | "four_shoals" => {
                if scenario.founder_positions_q16.is_some() {
                    return Err(format!(
                        "founder_layout={layout} conflicts with founder_positions_q16"
                    ));
                }
            }
            "explicit" => {
                if scenario.founders.is_none() || scenario.founder_positions_q16.is_none() {
                    return Err(
                        "founder_layout=explicit requires founders and founder_positions_q16"
                            .into(),
                    );
                }
            }
            other => {
                return Err(format!(
                    "unknown founder_layout `{other}`: expected `lattice`, `four_shoals` or `explicit`"
                ));
            }
        }
    }
    if let Some(specs) = &scenario.founders {
        if specs.is_empty() {
            return Err("founders must be a non-empty array".into());
        }
        let mut total: u64 = 0;
        for spec in specs {
            let count = spec.count.unwrap_or(1);
            if count == 0 {
                return Err(format!(
                    "founder genome `{}` requires count >= 1",
                    spec.genome
                ));
            }
            total = total
                .checked_add(u64::from(count))
                .ok_or_else(|| "founder count overflow".to_owned())?;
        }
        let total = u32::try_from(total).map_err(|_| "founder count overflow".to_owned())?;
        if let Some(cells) = scenario.initial_cells
            && cells != total
        {
            return Err(format!(
                "initial_cells {cells} does not match founders slot total {total}"
            ));
        }
        if let Some(positions) = &scenario.founder_positions_q16
            && positions.len() != total as usize
        {
            return Err(format!(
                "founder_positions_q16 length {} must equal founder slot total {total}",
                positions.len()
            ));
        }
    }
    Ok(())
}

fn read_resolved_genome(
    resolver: &AssetResolver,
    requested: &str,
    scenario_dir: Option<&Path>,
    from_scenario: bool,
) -> Result<(String, String), String> {
    let loaded = if from_scenario {
        resolver.resolve_scenario_genome(requested, scenario_dir)
    } else {
        resolver.resolve_cli_genome(Some(requested))
    };
    match loaded {
        Ok(asset) => Ok((asset.label, asset.source)),
        Err(error) => Err(format!("failed to read genome `{requested}`: {error}")),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FounderLoad {
    pub roster: Vec<(String, String)>,
    /// Explicit or generated positions in slot order. None keeps the legacy lattice.
    pub positions: Option<Vec<FounderPosition>>,
}

#[derive(Clone, Copy)]
enum PigmentShift {
    Original,
    Warm(u16),
    Cool(u16),
}

/// PHN1 v1 shape class, parameter, waviness, saturation and pigment shift.
type FounderLook = (u8, u16, u16, u16, PigmentShift);
const LIGHT_SHADE: u16 = 12_288;
const DEEP_SHADE: u16 = 40_960;
/// The first entry preserves the original genome including its source.
const FOUNDER_LOOKS: [Option<FounderLook>; 8] = [
    None,
    Some((3, 60_000, 0, 0, PigmentShift::Original)), // Long, muted rod
    Some((2, 1, 60_000, u16::MAX, PigmentShift::Cool(LIGHT_SHADE))), // Six lobes
    Some((4, 0, 0, u16::MAX, PigmentShift::Warm(LIGHT_SHADE))), // Pentagon
    Some((0, 0, 0, 24_576, PigmentShift::Original)), // Pearl
    Some((1, 32_765, 60_000, u16::MAX, PigmentShift::Cool(DEEP_SHADE))), // Three waves
    Some((3, 30_000, 0, u16::MAX, PigmentShift::Warm(DEEP_SHADE))), // Copper rod
    Some((2, 0, 52_000, 12_288, PigmentShift::Original)), // Five lobes
];

/// One full cycle per input slot, independent of world size and simulation RNG.
/// The stride is coprime to the cycle length so each slot visits every variant.
fn varied_founders(
    originals: &[(String, String)],
    initial_cells: usize,
) -> Result<Vec<(String, String)>, String> {
    use vitagene_genome::{PHN1_CASSETTE_LEN, PhenotypeV1, assemble, disassemble};

    const STRIDE: usize = 3;
    let count = initial_cells.min(originals.len().saturating_mul(FOUNDER_LOOKS.len()));
    let mut roster = Vec::with_capacity(count);
    for (index, (path, source)) in originals.iter().cycle().take(count).enumerate() {
        let slot = index % originals.len();
        let pass = index / originals.len();
        let variant = (slot + STRIDE * pass) % FOUNDER_LOOKS.len();
        let mut genome = assemble(source).map_err(|error| format!("{path}: {error}"))?;
        let mut phn = PhenotypeV1::decode_cassette(&genome.noncoding)
            .ok_or_else(|| format!("{path}: varied_v1 requires a PHN1 cassette"))?;
        let Some((shape, param, waves, saturation, shift)) = FOUNDER_LOOKS[variant] else {
            roster.push((path.clone(), source.clone()));
            continue;
        };
        phn.shape_class = shape;
        phn.shape_param = param;
        phn.wall_waviness = waves;
        phn.pigment_sat = saturation;
        let tint = match shift {
            PigmentShift::Original => {
                // Reserve headroom when both light pigments are near full strength.
                let headroom = u16::MAX - phn.pigment_warm.min(phn.pigment_cool);
                phn.pigment_sat = phn.pigment_sat.min(headroom);
                None
            }
            PigmentShift::Warm(shade) => {
                Some((&mut phn.pigment_warm, &mut phn.pigment_cool, shade))
            }
            PigmentShift::Cool(shade) => {
                Some((&mut phn.pigment_cool, &mut phn.pigment_warm, shade))
            }
        };
        if let Some((primary, secondary, shade)) = tint {
            *primary += (u16::MAX - *primary) / 2;
            *secondary /= 4;
            phn.pigment_dark = phn.pigment_dark.max(shade);
        }
        genome.noncoding[..PHN1_CASSETTE_LEN].copy_from_slice(&phn.encode_cassette());
        roster.push((path.clone(), disassemble(&genome)));
    }
    Ok(roster)
}

pub fn load_founders(
    resolver: &AssetResolver,
    override_path: Option<&str>,
    scenario: Option<&ScenarioFile>,
    dir: Option<&Path>,
    config: &SimConfig,
) -> Result<FounderLoad, String> {
    use vitagene_scheduler::host::{LIVING_ROSTER, OPEN_LAGOON_ROSTER, REFERENCE_GENOMES};
    if let Some(scenario) = scenario {
        validate_scenario(scenario)?;
    }
    let initial_cells = config.initial_cells;
    // Use the final configuration, including CLI, lab and wizard overrides.
    // A genome override keeps generated geometry but discards file-specific
    // explicit slot coordinates as it always has.
    let positions = if scenario.and_then(|s| s.founder_layout.as_deref()) == Some("four_shoals") {
        Some(four_shoals(config).map_err(|error| error.to_string())?)
    } else {
        None
    };
    let single = scenario.and_then(|s| s.genome.as_deref());
    let roster = scenario.and_then(|s| s.founder_roster.as_ref());
    let founders = scenario.and_then(|s| s.founders.as_ref());
    if usize::from(single.is_some())
        + usize::from(roster.is_some())
        + usize::from(founders.is_some())
        > 1
    {
        return Err("use only one of genome, founder_roster or founders".into());
    }
    if let Some(path) = override_path {
        return Ok(FounderLoad {
            roster: vec![read_resolved_genome(resolver, path, dir, false)?],
            positions,
        });
    }
    if let Some(genome) = single {
        return Ok(FounderLoad {
            roster: vec![read_resolved_genome(resolver, genome, dir, true)?],
            positions,
        });
    }
    if let Some(specs) = founders {
        let declared: usize = specs
            .iter()
            .map(|spec| spec.count.unwrap_or(1) as usize)
            .sum();
        let target = initial_cells as usize;
        let mut expanded: Vec<(String, String)> = Vec::with_capacity(declared.min(target));
        let mut cache: BTreeMap<&str, (String, String)> = BTreeMap::new();
        for spec in specs {
            let count = spec.count.unwrap_or(1) as usize;
            if count == 0 {
                return Err(format!(
                    "founder genome `{}` requires count >= 1",
                    spec.genome
                ));
            }
            let resolved = if let Some(cached) = cache.get(spec.genome.as_str()) {
                cached.clone()
            } else {
                let value = read_resolved_genome(resolver, &spec.genome, dir, true)?;
                cache.insert(spec.genome.as_str(), value.clone());
                value
            };
            for _ in 0..count.min(target - expanded.len()) {
                expanded.push(resolved.clone());
            }
        }
        if target == 0 {
            return Err("founders require initial_cells >= 1".into());
        }
        if expanded.is_empty() {
            return Err("founders must expand to at least one slot".into());
        }
        while expanded.len() < target {
            let extra = expanded.len().min(target - expanded.len());
            expanded.extend_from_within(..extra);
        }
        let positions = match scenario.and_then(|s| s.founder_positions_q16.as_ref()) {
            Some(positions) => {
                if positions.len() != declared {
                    return Err(format!(
                        "founder_positions_q16 length {} must equal founder slot total {declared}",
                        positions.len()
                    ));
                }
                if positions.len() < target {
                    return Err(format!(
                        "founder_positions_q16 has {} positions, need {target}",
                        positions.len()
                    ));
                }
                Some(
                    positions
                        .iter()
                        .take(target)
                        .copied()
                        .map(FounderPositionFile::position)
                        .collect(),
                )
            }
            None => positions,
        };
        return Ok(FounderLoad {
            roster: expanded,
            positions,
        });
    }
    if roster.is_none() {
        let loaded = resolver
            .default_genome()
            .map_err(|error| format!("failed to read genome `{DEFAULT_GENOME_REL}`: {error}"))?;
        return Ok(FounderLoad {
            roster: vec![(loaded.label, loaded.source)],
            positions,
        });
    }
    let loaded = match roster {
        Some(FounderRoster::Preset(name)) => match name.as_str() {
            "lagoon" => LIVING_ROSTER,
            "open_lagoon" => OPEN_LAGOON_ROSTER,
            _ => return Err(format!("unknown founder_roster preset `{name}`")),
        }
        .iter()
        .take(initial_cells as usize)
        .map(|&index| {
            let (name, source) = REFERENCE_GENOMES[index];
            (format!("genomes/reference/{name}.asm"), source.to_owned())
        })
        .collect(),
        Some(FounderRoster::Paths(paths) | FounderRoster::VariedV1(paths))
            if !paths.is_empty() && paths.len() <= initial_cells as usize =>
        {
            let originals = paths
                .iter()
                .map(|path| read_resolved_genome(resolver, path, dir, true))
                .collect::<Result<Vec<_>, _>>()?;
            if matches!(roster, Some(FounderRoster::VariedV1(_))) {
                varied_founders(&originals, initial_cells as usize)?
            } else {
                originals
            }
        }
        _ => {
            return Err(
                "founder_roster must be lagoon, open_lagoon or 1..initial_cells genome paths (plain or varied_v1)".into(),
            );
        }
    };
    Ok(FounderLoad {
        roster: loaded,
        positions,
    })
}

macro_rules! set_fx_raw {
    ($slot:expr, $raw:expr) => {{
        let mut value = $slot;
        value.0 = $raw;
        $slot = value;
    }};
}

/// Applies a scenario after [`validate_scenario`] has checked its versions.
pub fn apply_scenario(config: &mut SimConfig, scenario: &ScenarioFile) {
    config.set_ruleset_profile(
        scenario
            .ruleset_version
            .and_then(Ruleset::from_version)
            .unwrap_or(Ruleset::Ecology),
    );
    if let Some(seed) = scenario.seed {
        config.seed = seed;
    }
    if let Some(cells) = scenario.initial_cells {
        config.initial_cells = cells;
    } else if let Some(specs) = &scenario.founders {
        let total = specs.iter().fold(0u64, |acc, spec| {
            acc.saturating_add(u64::from(spec.count.unwrap_or(1)))
        });
        config.initial_cells = u32::try_from(total).unwrap_or(u32::MAX);
    }
    if let Some(max_cells) = scenario.max_cells {
        config.max_cells = max_cells;
    }
    if let Some(width) = scenario.world_width_cells {
        config.world.width_cells = width;
    }
    if let Some(height) = scenario.world_height_cells {
        config.world.height_cells = height;
    }
    if let Some(cell_size) = scenario.cell_size_q16 {
        set_fx_raw!(config.world.cell_size, cell_size);
        set_fx_raw!(config.world.spatial_cell_size, cell_size);
    }
    if let Some(chunk_size) = scenario.chunk_size {
        config.world.chunk_size = chunk_size;
    }
    if let Some(spacing) = scenario.founder_spacing_q16 {
        set_fx_raw!(config.initial_spacing, spacing);
    }
    if let Some(light) = scenario.light_q16 {
        config.light_uniform_raw = light;
    }
    if let Some(gradient) = scenario.light_gradient_q16 {
        config.light_gradient_raw_per_cell = gradient;
    }
    if let Some(gradient) = &scenario.light_gradient {
        config.light_gradient = Some(LightGradient {
            min_raw: gradient.min_q16,
            max_raw: gradient.max_q16,
            axis: match gradient.axis {
                GradientAxisFile::X => LightAxis::X,
                GradientAxisFile::Y => LightAxis::Y,
            },
        });
    }
    if let Some(cycle) = &scenario.light_cycle {
        config.light_cycle = Some(LightCycle {
            period_ticks: cycle.period_ticks,
            on_ticks: cycle.on_ticks,
            on_level_raw: cycle.on_level_q16,
            off_level_raw: cycle.off_level_q16,
        });
    }
    if let Some(nutrients) = scenario.nutrients_q16 {
        config.nutrients_uniform_raw = nutrients;
    }
    if let Some(patches) = &scenario.nutrient_patches {
        config.nutrient_patches = Some(NutrientPatchPattern {
            seed: patches.seed.unwrap_or(config.seed),
            count: patches.count,
            radius: patches.radius,
            inside_raw: patches.inside_q16,
            outside_raw: patches.outside_q16,
        });
    }
    if let Some(toxins) = scenario.toxins_q16 {
        config.toxins_uniform_raw = toxins;
    }
    if let Some(patches) = &scenario.toxin_patches {
        config.abiotic.toxin_patches = Some(ToxinPatchPattern {
            seed: patches.seed.unwrap_or(config.seed),
            count: patches.count,
            radius: patches.radius,
            inside_raw: patches.inside_q16,
            outside_raw: patches.outside_q16,
        });
    }
    if let Some(temperature) = scenario.temperature_q16 {
        config.temperature_uniform_raw = temperature;
    }
    if let Some(patches) = &scenario.temperature_patches {
        config.abiotic.temperature_patches = Some(TemperaturePatchPattern {
            seed: patches.seed.unwrap_or(config.seed),
            count: patches.count,
            radius: patches.radius,
            inside_raw: patches.inside_q16,
            outside_raw: patches.outside_q16,
        });
    }
    if let Some(cycle) = &scenario.temperature_cycle {
        config.abiotic.temperature_cycle = Some(TemperatureCycle {
            period_ticks: cycle.period_ticks,
            high_ticks: cycle.high_ticks,
            high_level_raw: cycle.high_level_q16,
            low_level_raw: cycle.low_level_q16,
        });
    }
    if let Some(oxygen) = scenario.oxygen_q16 {
        config.abiotic.oxygen_uniform_raw = oxygen;
    }
    if let Some(carbon_dioxide) = scenario.carbon_dioxide_q16 {
        config.abiotic.carbon_dioxide_uniform_raw = carbon_dioxide;
    }
    let patch = |p: &NutrientPatchesFile| ToxinPatchPattern {
        seed: p.seed.unwrap_or(config.seed),
        count: p.count,
        radius: p.radius,
        inside_raw: p.inside_q16,
        outside_raw: p.outside_q16,
    };
    if let Some(pattern) = &scenario.oxygen_patches {
        config.abiotic.oxygen_patches = Some(patch(pattern));
    }
    if let Some(pattern) = &scenario.carbon_dioxide_patches {
        config.abiotic.carbon_dioxide_patches = Some(patch(pattern));
    }
    for (channel, rate) in [
        (ScenarioFieldChannel::Oxygen, scenario.oxygen_diffusion_q16),
        (
            ScenarioFieldChannel::CarbonDioxide,
            scenario.carbon_dioxide_diffusion_q16,
        ),
    ] {
        if let Some(raw) = rate {
            set_fx_raw!(config.chemistry.diffusion_rates[channel.index()], raw);
        }
    }
    if let Some(rate) = scenario.decomposition_rate_q16 {
        set_fx_raw!(config.abiotic.decomposition_rate_q16, rate);
    }
    if let Some(response) = &scenario.temperature_response {
        let temperature = &mut config.abiotic.temperature;
        if let Some(value) = response.reference_q16 {
            temperature.reference_raw = value;
        }
        if let Some(value) = response.safe_min_q16 {
            temperature.safe_min_raw = value;
        }
        if let Some(value) = response.safe_max_q16 {
            temperature.safe_max_raw = value;
        }
        if let Some(value) = response.reaction_min_factor_q16 {
            temperature.reaction_min_factor_raw = value;
        }
        if let Some(value) = response.maintenance_slope_q16 {
            temperature.maintenance_slope_raw = value;
        }
        if let Some(value) = response.thermal_damage_per_span_raw {
            temperature.thermal_damage_per_span_raw = value;
        }
    }
    if let Some(fuel) = scenario.initial_fuel_raw {
        config.initial_fuel_raw_per_cell = fuel;
    }
    if let Some(detritus) = scenario.initial_detritus_raw {
        config.initial_detritus_raw_per_cell = detritus;
    }
    if let Some(enabled) = scenario.mutation_enabled {
        config.offspring.mutation_enabled = enabled;
    }
    if let Some(rate) = scenario.mutation_rate_ppm {
        config.offspring.mutation_rate_ppm = rate;
    }
    if let Some(threshold) = scenario.kin_relatedness_threshold_q16 {
        config.mechanics.kin_relatedness_threshold_q16 = threshold;
    }
    if let Some(ppm) = scenario.kin_mutation_probability_ppm {
        config.offspring.kin_mutation_probability_ppm = ppm;
    }
    if let Some(enabled) = scenario.surface_compatibility_enabled {
        config.mechanics.surface_compatibility_enabled = enabled;
    }
    if let Some(value) = scenario.attach_min_surface_similarity_q16 {
        config.mechanics.attach_min_surface_similarity_raw = value;
    }
    if let Some(value) = scenario.exchange_min_surface_similarity_q16 {
        config.mechanics.exchange_min_surface_similarity_raw = value;
    }
    if let Some(value) = scenario.puncture_min_surface_similarity_q16 {
        config.combat.puncture_min_surface_similarity_raw = value;
    }
    if let Some(value) = scenario.digest_min_surface_similarity_q16 {
        config.combat.digest_min_surface_similarity_raw = value;
    }
}

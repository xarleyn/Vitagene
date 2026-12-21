//! Freeze external scenario and founder files before assigning any workers.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vitagene_scheduler::SimConfig;

use crate::{
    assets::AssetResolver,
    scenario::{apply_scenario, load_founders, parse_scenario_str, validate_scenario},
    scenario_shared::FounderRoster,
    version,
};

use super::{Shard, encode, hash, read_file};

pub(super) const MAX_RUNS: usize = 100_000;
const PLAN_SCHEMA: &str = "vitagene.grid-plan.v1";
const MAX_PLAN_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Plan {
    schema: String,
    engine: String,
    pub ticks: u64,
    seeds: Vec<u64>,
    conditions: BTreeMap<String, Condition>,
}

#[derive(Serialize, Deserialize)]
struct PlanFile {
    content_blake3: String,
    #[serde(flatten)]
    plan: Plan,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Condition {
    scenario: Value,
    genomes: BTreeMap<String, String>,
}

#[derive(Clone, Copy)]
pub(super) struct Trial<'a> {
    pub seed: u64,
    pub name: &'a str,
    pub condition: &'a Condition,
}

impl Trial<'_> {
    pub fn path(self) -> String {
        format!("runs/{}/{}", self.seed, self.name)
    }
}

fn engine() -> String {
    format!(
        "vitagene-headless/{}+{}",
        version::VERSION,
        version::GIT_COMMIT
    )
}

fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 80
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-'))
        || matches!(name, "con" | "aux" | "nul" | "prn")
        || (name.len() == 4
            && (name.starts_with("com") || name.starts_with("lpt"))
            && name.as_bytes()[3].is_ascii_digit())
    {
        return Err(format!(
            "недопустимое имя условия {name:?}, используйте буквы ASCII, цифры, дефис или подчёркивание"
        ));
    }
    Ok(())
}

impl Plan {
    pub fn new(paths: &[String], seeds: Vec<u64>, ticks: u64) -> Result<Self, String> {
        let resolver = AssetResolver::from_env(None);
        let mut conditions = BTreeMap::new();
        for path in paths {
            let name = Path::new(path)
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or("неверное имя сценария")?
                .to_ascii_lowercase();
            check_name(&name)?;
            if conditions.contains_key(&name) {
                return Err(format!("имя условия {name} указано повторно"));
            }
            conditions.insert(name, Condition::load(&resolver, path)?);
        }
        let plan = Self {
            schema: PLAN_SCHEMA.into(),
            engine: engine(),
            ticks,
            seeds,
            conditions,
        };
        plan.validate()?;
        Ok(plan)
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let bytes = read_file(path, MAX_PLAN_BYTES)?;
        let file: PlanFile =
            serde_json::from_slice(&bytes).map_err(|e| format!("ошибка чтения плана: {e}"))?;
        file.plan.validate()?;
        if file.plan.bytes()? != bytes {
            return Err("не совпадает контрольная сумма или формат plan.json".into());
        }
        Ok(file.plan)
    }

    pub fn bytes(&self) -> Result<Vec<u8>, String> {
        #[derive(Serialize)]
        struct Output<'a> {
            content_blake3: String,
            #[serde(flatten)]
            plan: &'a Plan,
        }
        let bytes = encode(&Output {
            content_blake3: hash(&encode(self)?),
            plan: self,
        })?;
        if bytes.len() as u64 > MAX_PLAN_BYTES {
            return Err("размер плана превышает 64 МиБ".into());
        }
        Ok(bytes)
    }

    pub fn len(&self) -> usize {
        self.seeds.len().saturating_mul(self.conditions.len())
    }

    pub fn trials(&self, shard: Shard) -> impl Iterator<Item = Trial<'_>> {
        self.seeds
            .iter()
            .flat_map(|&seed| {
                self.conditions.iter().map(move |(name, condition)| Trial {
                    seed,
                    name,
                    condition,
                })
            })
            .skip(shard.index - 1)
            .step_by(shard.count)
    }

    fn validate(&self) -> Result<(), String> {
        if self.schema != PLAN_SCHEMA || self.engine != engine() {
            return Err(format!(
                "несовместимая версия плана или движка, требуется {PLAN_SCHEMA} / {}",
                engine()
            ));
        }
        if !(1..=MAX_RUNS).contains(&self.len()) || !self.seeds.windows(2).all(|p| p[0] < p[1]) {
            return Err(format!(
                "план должен содержать от 1 до {MAX_RUNS} прогонов, зёрна строго возрастают"
            ));
        }
        for (name, condition) in &self.conditions {
            check_name(name)?;
            condition.validate()?;
        }
        Ok(())
    }
}

impl Condition {
    fn load(resolver: &AssetResolver, path: &str) -> Result<Self, String> {
        let source = resolver.load_scenario(path).map_err(|e| e.to_string())?;
        let parsed = parse_scenario_str(&source.source)?;
        validate_scenario(&parsed)?;
        let mut scenario: Value =
            serde_json::from_str(&source.source).map_err(|e| e.to_string())?;
        let mut genomes = BTreeMap::new();
        let mut include = |text: String| {
            let text = text.replace("\r\n", "\n");
            let path = format!("genomes/{}.asm", hash(text.as_bytes()));
            genomes.insert(path.clone(), text);
            Value::String(path)
        };
        let dir = source.dir.as_deref();
        if let Some(founders) = &parsed.founders {
            for (i, spec) in founders.iter().enumerate() {
                let genome = resolver
                    .resolve_scenario_genome(&spec.genome, dir)
                    .map_err(|e| e.to_string())?;
                scenario["founders"][i]["genome"] = include(genome.source);
            }
        } else {
            // Expand built-in presets as well as implicit G0, preserving founder order.
            let mut config = SimConfig::default();
            apply_scenario(&mut config, &parsed);
            config.validate().map_err(|e| e.to_string())?;
            let loaded = load_founders(resolver, None, Some(&parsed), dir, &config)?;
            let roster: Vec<_> = loaded
                .roster
                .into_iter()
                .map(|(_, text)| include(text))
                .collect();
            if parsed.founder_roster.is_some() {
                scenario["founder_roster"] = json!(roster);
            } else {
                scenario["genome"] = roster.into_iter().next().ok_or("нет генома основателя")?;
            }
        }
        scenario.sort_all_objects();
        Ok(Self { scenario, genomes })
    }

    fn validate(&self) -> Result<(), String> {
        let parsed = parse_scenario_str(&self.scenario.to_string())?;
        validate_scenario(&parsed)?;
        let mut config = SimConfig::default();
        apply_scenario(&mut config, &parsed);
        config.validate().map_err(|e| e.to_string())?;
        // Never consult a filesystem or fallback resolver when reading a transferred plan.
        let paths: BTreeSet<&str> = match (&parsed.genome, &parsed.founders, &parsed.founder_roster)
        {
            (Some(path), None, None) => BTreeSet::from([path.as_str()]),
            (None, Some(rows), None) => rows.iter().map(|r| r.genome.as_str()).collect(),
            (None, None, Some(FounderRoster::Paths(rows))) => {
                rows.iter().map(String::as_str).collect()
            }
            _ => return Err("план должен включать все геномы основателей".into()),
        };
        if paths.is_empty() || paths.len() != self.genomes.len() {
            return Err("набор геномов отличается от плана".into());
        }
        for (path, text) in &self.genomes {
            if path != &format!("genomes/{}.asm", hash(text.as_bytes()))
                || !paths.contains(path.as_str())
            {
                return Err("внешняя ссылка или неверный геном в плане".into());
            }
            vitagene_genome::assemble(text)
                .map_err(|e| format!("ошибка в геноме основателя: {e}"))?;
        }
        Ok(())
    }

    pub fn materialize(&self, dir: &Path) -> Result<(), String> {
        fs::create_dir(dir.join("genomes")).map_err(|e| e.to_string())?;
        for (path, source) in &self.genomes {
            fs::write(dir.join(path), source).map_err(|e| e.to_string())?;
        }
        fs::write(dir.join("scenario.json"), encode(&self.scenario)?).map_err(|e| e.to_string())
    }
}

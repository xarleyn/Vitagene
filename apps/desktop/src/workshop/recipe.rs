//! Versioned editor inputs. A file can select only a known template and known actions.
use super::*;
use crate::game_modes::WorldConfigDraft;
use crate::scenario_catalog::ScenarioCatalog;
use crate::scenario_ecology::trial_template;
use crate::scenario_shared::ScenarioFile;
use serde::{Deserialize, Serialize};
use vitagene_scheduler::{ScenarioFieldChannel as Channel, Simulation, straits_reef};

const FORMAT: u32 = 1;
const PREVIEW_SIZE: u32 = 96;
const PREVIEW_SPOTS: usize = 2048;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Recipe {
    pub base: String,
    pub mode: String,
    pub trial: bool,
    pub draft: WorldConfigDraft,
    pub ecology: EcologyOptions,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u32,
    recipe: Recipe,
    source_digest: String,
}

pub(super) struct Ready {
    pub plan: PreparedScenarioLaunch,
    pub digest: String,
    pub hash: String,
    pub map: Arc<Chart>,
}

pub(super) struct Chart {
    pub width: u32,
    pub height: u32,
    pub columns: u32,
    pub rows: u32,
    pub tiles: Vec<(bool, u8, u8, u8)>,
    pub cells: Vec<(f32, f32, u64)>,
    pub total: usize,
    pub variants: usize,
}

impl Chart {
    fn new(sim: &Simulation, reefs: bool) -> Self {
        let w = sim.world();
        let (width, height) = (w.width_cells(), w.height_cells());
        let (columns, rows) = (width.min(PREVIEW_SIZE), height.min(PREVIEW_SIZE));
        let mut tiles = Vec::with_capacity((columns * rows) as usize);
        let mut peaks = [1; 3];
        let mut samples = Vec::with_capacity(tiles.capacity());
        for v in 0..rows {
            let y = height - 1 - ((2 * v + 1) * height) / (2 * rows);
            for u in 0..columns {
                let x = ((2 * u + 1) * width) / (2 * columns);
                let rock = reefs && straits_reef(width, height, x, y);
                let values = [Channel::Nutrients, Channel::Toxins, Channel::Light]
                    .map(|c| w.get_field(c, x, y).raw().max(0));
                for (peak, value) in peaks.iter_mut().zip(values) {
                    *peak = (*peak).max(value);
                }
                samples.push((rock, values));
            }
        }
        for (rock, values) in samples {
            let [food, toxin, light] =
                std::array::from_fn(|i| (i64::from(values[i]) * 255 / i64::from(peaks[i])) as u8);
            tiles.push((rock, food, toxin, light));
        }
        let total = sim.cells().len();
        let stride = total.div_ceil(PREVIEW_SPOTS).max(1);
        let mut cells = Vec::with_capacity(total.min(PREVIEW_SPOTS));
        let mut genomes = std::collections::BTreeSet::new();
        for (i, c) in sim.cells().iter().enumerate() {
            genomes.insert(c.genome);
            if i % stride == 0 {
                cells.push((
                    c.position.x.raw() as f32 / w.world_width().raw() as f32,
                    1.0 - c.position.y.raw() as f32 / w.world_height().raw() as f32,
                    c.genome.raw(),
                ));
            }
        }
        Self {
            width,
            height,
            columns,
            rows,
            tiles,
            cells,
            total,
            variants: genomes.len(),
        }
    }
}

fn base_file(catalog: &ScenarioCatalog, id: ScenarioId) -> Result<&ScenarioFile, String> {
    let entry = catalog.entry(id).ok_or("Шаблон отсутствует в каталоге")?;
    if let Some(reason) = &entry.unavailable_detail {
        return Err(reason.clone());
    }
    entry
        .file
        .as_ref()
        .ok_or_else(|| "Шаблон недоступен".to_owned())
}

impl Recipe {
    pub fn from_base(
        catalog: &ScenarioCatalog,
        base: ScenarioId,
        mode: GameMode,
    ) -> Result<Self, String> {
        Ok(Self {
            base: base.id().to_owned(),
            mode: mode.id().to_owned(),
            trial: false,
            draft: EcologyOptions::draft(base_file(catalog, base)?)?,
            ecology: EcologyOptions::default(),
        })
    }
    pub fn pair(founders: FounderMode, mode: GameMode) -> Result<Self, String> {
        let mut draft = EcologyOptions::draft(&trial_template())?;
        if founders == FounderMode::ShellPair {
            draft.toxins_q16 = (4 * 65_536).to_string();
        }
        Ok(Self {
            base: ScenarioId::BreathingLagoon.id().to_owned(),
            mode: mode.id().to_owned(),
            trial: true,
            draft,
            ecology: EcologyOptions {
                founders,
                ..Default::default()
            },
        })
    }
    pub fn encode(&self, digest: &str) -> Result<String, String> {
        serde_json::to_string(&Saved {
            version: FORMAT,
            recipe: self.clone(),
            source_digest: digest.to_owned(),
        })
        .map_err(|e| e.to_string())
    }
    pub fn decode(text: &str) -> Result<(Self, String), String> {
        let saved: Saved =
            serde_json::from_str(text).map_err(|e| format!("Ошибочный рецепт. {e}"))?;
        if saved.version != FORMAT {
            return Err("Эта версия рецепта не поддерживается".into());
        }
        if saved.source_digest.len() != 64
            || !saved.source_digest.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Err("Повреждён отпечаток исходных материалов".into());
        }
        saved.recipe.ids()?;
        Ok((saved.recipe, saved.source_digest))
    }
    fn ids(&self) -> Result<(ScenarioId, GameMode), String> {
        let id = ScenarioId::from_id(&self.base).ok_or("Неизвестный шаблон мира")?;
        if self.trial && id != ScenarioId::BreathingLagoon {
            return Err("Неизвестная основа опыта".into());
        }
        let mode = GameMode::from_id(&self.mode).ok_or("Неизвестный режим")?;
        Ok((id, mode))
    }

    /// Build through exactly the same loader and scheduler as a real launch.
    pub fn prepare(&self, catalog: &ScenarioCatalog) -> Result<Ready, String> {
        let (id, mode) = self.ids()?;
        let trial;
        let (source, dir, raw) = if self.trial {
            trial = trial_template();
            (&trial, None, "trait-trial-v1")
        } else {
            let file = base_file(catalog, id)?;
            let loaded = catalog
                .entry(id)
                .and_then(|e| e.loaded.as_ref())
                .ok_or("Нет исходных данных")?;
            (file, loaded.dir.as_deref(), loaded.source.as_str())
        };
        let expanded = self.ecology.apply(source, &self.draft)?;
        let effective_draft = WorldConfigDraft::from_scenario_file(&expanded)?;
        let mut plan = PreparedScenarioLaunch::from_file(
            catalog.resolver(),
            &expanded,
            dir,
            &effective_draft,
            mode,
        )?;
        plan.scenario_id = id;
        let mut hasher = blake3::Hasher::new_derive_key("vitagene workshop sources v1");
        for input in std::iter::once(raw).chain(
            plan.founders
                .roster
                .iter()
                .map(|(_, source)| source.as_str()),
        ) {
            let stable = input.replace("\r\n", "\n");
            hasher.update(&(stable.len() as u64).to_le_bytes());
            hasher.update(stable.as_bytes());
        }
        let digest = hasher.finalize().to_hex().to_string();
        let sim = plan.build_simulation()?;
        let hash = sim.state_hash_hex();
        let map = Arc::new(Chart::new(&sim, plan.config.ruleset.uses_straits()));
        Ok(Ready {
            plan,
            digest,
            hash,
            map,
        })
    }
}

//! Scenario catalog for the desktop wizard.
//!
//! Every entry is resolved through the shared [`AssetResolver`] and parsed /
//! validated through the same `scenario_shared` implementation as
//! `vitagene-headless --scenario`. Missing or invalid scenarios remain visible
//! in the catalog with an explicit honest `Unavailable` detail instead of a
//! fabricated draft.

use crate::assets::{AssetResolver, LoadedScenario};
use crate::game_modes::{ScenarioId, WorldConfigDraft};
use crate::scenario_shared::{ScenarioFile, parse_scenario_str, validate_scenario};

#[derive(Debug, Clone)]
pub struct ScenarioCatalogEntry {
    pub id: ScenarioId,
    pub path: &'static str,
    /// Loaded source + optional directory used to resolve relative genomes.
    pub loaded: Option<LoadedScenario>,
    /// Validated scenario file when available.
    pub file: Option<ScenarioFile>,
    /// Draft derived from the validated file (never hardcoded).
    pub draft: Option<WorldConfigDraft>,
    /// Honest failure detail when the catalog entry is unavailable.
    pub unavailable_detail: Option<String>,
}

impl ScenarioCatalogEntry {
    pub fn is_available(&self) -> bool {
        self.unavailable_detail.is_none() && self.file.is_some() && self.draft.is_some()
    }
}

#[derive(Debug, Clone)]
pub struct ScenarioCatalog {
    resolver: AssetResolver,
    entries: Vec<ScenarioCatalogEntry>,
}

impl ScenarioCatalog {
    /// Loads every shipped scenario through `resolver` and validates it with
    /// the shared parser. A scenario failing resolution/parse/validation stays
    /// in the catalog with `unavailable_detail` set.
    pub fn load(resolver: AssetResolver) -> Self {
        let entries = ScenarioId::ALL
            .into_iter()
            .map(|id| load_entry(&resolver, id))
            .collect();
        Self { resolver, entries }
    }

    /// Loads the catalog from the standard asset/env/exe resolution chain
    /// (same resolver as the CLI) without an explicit `--assets-dir`.
    pub fn load_from_env() -> Self {
        Self::load(AssetResolver::from_env(None))
    }

    pub fn resolver(&self) -> &AssetResolver {
        &self.resolver
    }

    pub fn entries(&self) -> &[ScenarioCatalogEntry] {
        &self.entries
    }

    pub fn entry(&self, id: ScenarioId) -> Option<&ScenarioCatalogEntry> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    pub fn has_any_available(&self) -> bool {
        self.entries.iter().any(ScenarioCatalogEntry::is_available)
    }
}

fn load_entry(resolver: &AssetResolver, id: ScenarioId) -> ScenarioCatalogEntry {
    let path = id.asset_path();
    let loaded = match resolver.load_scenario(path) {
        Ok(loaded) => loaded,
        Err(error) => {
            return ScenarioCatalogEntry {
                id,
                path,
                loaded: None,
                file: None,
                draft: None,
                unavailable_detail: Some(format!("scenario `{path}` unavailable: {error}")),
            };
        }
    };
    let file = match parse_scenario_str(&loaded.source) {
        Ok(file) => file,
        Err(error) => {
            return ScenarioCatalogEntry {
                id,
                path,
                loaded: Some(loaded),
                file: None,
                draft: None,
                unavailable_detail: Some(format!("failed to parse scenario `{path}`: {error}")),
            };
        }
    };
    if let Err(error) = validate_scenario(&file) {
        return ScenarioCatalogEntry {
            id,
            path,
            loaded: Some(loaded),
            file: None,
            draft: None,
            unavailable_detail: Some(format!("invalid scenario `{path}`: {error}")),
        };
    }
    let draft = match WorldConfigDraft::from_scenario_file(&file) {
        Ok(draft) if draft.validate().is_empty() => draft,
        Ok(draft) => {
            return ScenarioCatalogEntry {
                id,
                path,
                loaded: Some(loaded),
                file: Some(file),
                draft: None,
                unavailable_detail: Some(format!(
                    "scenario `{path}` draft validation failed: {} error(s)",
                    draft.validate().len()
                )),
            };
        }
        Err(error) => {
            return ScenarioCatalogEntry {
                id,
                path,
                loaded: Some(loaded),
                file: Some(file),
                draft: None,
                unavailable_detail: Some(format!("scenario `{path}` draft unavailable: {error}")),
            };
        }
    };
    ScenarioCatalogEntry {
        id,
        path,
        loaded: Some(loaded),
        file: Some(file),
        draft: Some(draft),
        unavailable_detail: None,
    }
}

//! Real desktop scenario launch pipeline.
//!
//! A launch builds a fresh local `SimHost` from the validated `ScenarioFile`
//! plus the `WorldConfigDraft` overrides, wraps it in `SchedulerBackend` and
//! `SimBridge`, and only then replaces the runtime's bridge. No live-world
//! mutation or wire-v1 change is involved; the new host starts Paused on a new
//! `world_epoch` and old UI subscriptions/selections/breakpoints are reset.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;

use vitagene_genome::Genome;
use vitagene_persistence::WorldRepository;
use vitagene_scheduler::{HOST_BRANCH_ID, HOST_WORLD_ID, SimConfig, SimHost, Simulation};

use crate::assets::AssetResolver;
use crate::game_modes::{GameMode, ScenarioId, WorldConfigDraft};
use crate::scenario_catalog::ScenarioCatalogEntry;
use crate::scenario_shared::{
    FounderLoad, ScenarioFile, apply_scenario, load_founders, validate_scenario,
};
use crate::sim_bridge::{BridgeConfig, SchedulerBackend, SimBridge};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct StartupOptions {
    pub preset: Option<ScenarioId>,
    pub start_paused: bool,
    pub wound_demo: bool,
}

impl StartupOptions {
    pub(crate) fn from_args(args: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>) -> Self {
        let mut options = Self::default();
        for arg in args {
            let arg = arg.as_ref();
            if arg == "--living-straits" {
                options.preset = Some(ScenarioId::LivingStraits);
            } else if arg == "--reef-contact" {
                options.preset = Some(ScenarioId::ReefContact);
            } else if arg == "--toxin-bloom" {
                options.preset = Some(ScenarioId::ToxinBloom);
            } else if arg == "--tidal-archipelago" {
                options.preset = Some(ScenarioId::TidalArchipelago);
            } else if arg == "--open-lagoon" {
                options.preset = Some(ScenarioId::OpenLagoon);
            } else if arg == "--breathing-lagoon" {
                options.preset = Some(ScenarioId::BreathingLagoon);
            } else if arg == "--guarded-lagoon" {
                options.preset = Some(ScenarioId::GuardedLagoon);
            } else if arg == "--filter-bay" {
                options.preset = Some(ScenarioId::FilterBay);
            } else if arg == "--filter-garden" {
                options.preset = Some(ScenarioId::FilterGarden);
            } else if arg == "--sunlit-refuge" {
                options.preset = Some(ScenarioId::SunlitRefuge);
            } else if arg == "--solar-corona" {
                options.preset = Some(ScenarioId::SolarCorona);
            } else if arg == "--living-corona" {
                options.preset = Some(ScenarioId::LivingCorona);
            } else if arg == "--pulse-corona" || arg == "--pulse-demo" {
                options.preset = Some(ScenarioId::PulseCorona);
                options.wound_demo = arg == "--pulse-demo";
            } else if arg == "--mending-corona" || arg == "--mending-demo" {
                options.preset = Some(ScenarioId::MendingCorona);
                options.wound_demo = arg == "--mending-demo";
            }
            options.start_paused |= arg == "--start-paused";
        }
        options.wound_demo &= matches!(
            options.preset,
            Some(ScenarioId::MendingCorona | ScenarioId::PulseCorona)
        );
        options.start_paused |= options.wound_demo;
        options
    }

    pub(crate) fn current() -> Self {
        Self::from_args(std::env::args_os().skip(1))
    }
}

/// Validated, pure launch plan derived from a scenario catalog entry and the
/// wizard draft. It can be built synchronously (fast, reports validation/file
/// errors before touching the existing session) and then finalized in a
/// background thread.
#[derive(Debug, Clone)]
pub struct PreparedScenarioLaunch {
    pub scenario_id: ScenarioId,
    pub mode: GameMode,
    pub config: SimConfig,
    pub founders: FounderLoad,
    pub draft: WorldConfigDraft,
    wound_demo: bool,
}

impl PreparedScenarioLaunch {
    /// Always boot from the shipped recipe, independent of the working directory.
    pub fn startup() -> Result<Self, String> {
        Self::from_startup_options(StartupOptions::current())
    }

    pub(crate) fn from_startup_options(options: StartupOptions) -> Result<Self, String> {
        let preset = options
            .preset
            .unwrap_or(GameMode::Ecosystem.recommended_scenario());
        let recipe = crate::assets::EMBEDDED_SCENARIOS
            .iter()
            .find(|asset| asset.relative_path == preset.asset_path())
            .ok_or_else(|| format!("missing embedded scenario {}", preset.id()))?;
        let scenario = crate::scenario_shared::parse_scenario_str(recipe.source)?;
        let draft = WorldConfigDraft::from_scenario_file(&scenario)?;
        let mut plan = Self::from_file(
            &AssetResolver::from_env(None),
            &scenario,
            None,
            &draft,
            GameMode::Ecosystem,
        )?;
        plan.wound_demo = options.wound_demo;
        Ok(plan)
    }

    pub fn from_catalog_entry(
        resolver: &AssetResolver,
        entry: &ScenarioCatalogEntry,
        draft: &WorldConfigDraft,
        mode: GameMode,
    ) -> Result<Self, String> {
        if let Some(detail) = &entry.unavailable_detail {
            return Err(detail.clone());
        }
        let loaded = entry
            .loaded
            .as_ref()
            .ok_or_else(|| format!("scenario `{}` was not loaded", entry.path))?;
        let file = entry
            .file
            .as_ref()
            .ok_or_else(|| format!("scenario `{}` is unavailable", entry.path))?;
        Self::from_file(resolver, file, loaded.dir.as_deref(), draft, mode)
    }

    pub fn from_file(
        resolver: &AssetResolver,
        scenario: &ScenarioFile,
        scenario_dir: Option<&Path>,
        draft: &WorldConfigDraft,
        mode: GameMode,
    ) -> Result<Self, String> {
        let effective = draft.apply_to_scenario(scenario)?;
        validate_scenario(&effective)?;
        let mut config = SimConfig::default();
        apply_scenario(&mut config, &effective);
        config
            .validate()
            .map_err(|error| format!("invalid configuration: {error}"))?;
        let founders = load_founders(resolver, None, Some(&effective), scenario_dir, &config)?;
        let scenario_name = effective
            .name
            .clone()
            .unwrap_or_else(|| "scenario".to_owned());
        Ok(Self {
            scenario_id: ScenarioId::from_id(&scenario_name)
                .unwrap_or(ScenarioId::GenesisPhototroph),
            mode,
            config,
            founders,
            draft: draft.clone(),
            wound_demo: false,
        })
    }

    pub fn assemble_genomes(&self) -> Result<Vec<Genome>, String> {
        if self.founders.roster.is_empty() {
            return Err("scenario founder roster is empty".to_owned());
        }
        let mut genomes = Vec::with_capacity(self.founders.roster.len());
        for (path, source) in &self.founders.roster {
            let genome =
                vitagene_genome::assemble(source).map_err(|error| format!("{path}: {error}"))?;
            genomes.push(genome);
        }
        Ok(genomes)
    }

    /// Builds the exact starting `Simulation` used by the launched host. Shared
    /// by the real background launch and parity tests.
    pub fn build_simulation(&self) -> Result<Simulation, String> {
        if self.wound_demo {
            return restore_wound_demo(self.scenario_id).map_err(|error| error.to_string());
        }
        let genomes: Vec<Genome> = self.assemble_genomes()?;
        Simulation::new_with_founders_at(
            self.config.clone(),
            &genomes,
            self.founders.positions.as_deref(),
        )
        .map_err(|error| format!("failed to initialize scenario simulation: {error}"))
    }
}

// Embedded, single-root fixture only. Do not import anything into the live catalog.
fn restore_wound_demo(scenario: ScenarioId) -> Result<Simulation, Box<dyn std::error::Error>> {
    let bytes: &[u8] = match scenario {
        ScenarioId::MendingCorona => {
            include_bytes!("../../../assets/scenarios/mending_corona_120.vgs")
        }
        ScenarioId::PulseCorona => include_bytes!("../../../assets/scenarios/pulse_corona_120.vgs"),
        _ => return Err("no embedded wound demo for this scenario".into()),
    };
    let container = vitagene_persistence::read_vgs_bytes(bytes, &Default::default())?;
    restore_single_root(&container)
}

/// Open a validated, independent copy without importing into the live catalog.
pub(crate) fn read_copy(path: &Path) -> Result<Simulation, Box<dyn std::error::Error>> {
    let container = vitagene_persistence::read_vgs_file(path, &Default::default())?;
    restore_single_root(&container)
}

fn restore_single_root(
    container: &vitagene_persistence::ValidatedVgs,
) -> Result<Simulation, Box<dyn std::error::Error>> {
    let manifests = container.root_manifests()?;
    let [manifest] = manifests.as_slice() else {
        return Err("Ожидается VGS с одним корневым снимком".into());
    };
    let mut payloads = std::collections::BTreeMap::new();
    for desc in &manifest.sections {
        let object = container
            .object(&desc.object_digest)
            .ok_or("В VGS отсутствует секция снимка")?;
        payloads.insert(
            (desc.kind, desc.logical_key.clone()),
            object.payload.clone(),
        );
    }
    let snapshot = vitagene_protocol::WorldSnapshotV2::from_manifest_sections(manifest, &payloads)?;
    if snapshot.state_hash_like(manifest)? != manifest.state_hash {
        return Err("Хеш состояния VGS не совпадает".into());
    }
    Ok(Simulation::from_snapshot_v2(&snapshot)?)
}

/// Spawns a new local `SimHost` (with repository when available) wrapped in a
/// fresh `SimBridge`. The host starts Paused with the supplied `world_epoch`.
pub(crate) fn spawn_launched_bridge(
    prepared: &PreparedScenarioLaunch,
    world_epoch: u64,
    repository_dir: Option<PathBuf>,
    bridge_config: &BridgeConfig,
) -> Result<SimBridge, String> {
    let sim = prepared.build_simulation()?;
    let opened_repo = repository_dir
        .clone()
        .and_then(|dir| match WorldRepository::open(&dir) {
            Ok(repo) => Some((dir, repo)),
            Err(_) => None,
        });
    let backend = match opened_repo {
        Some((dir, repo)) => {
            let host = SimHost::spawn_with_repository(
                sim,
                HOST_WORLD_ID,
                HOST_BRANCH_ID,
                world_epoch,
                repo,
            )
            .map_err(|error| format!("failed to spawn scenario host: {}", error.detail))?;
            SchedulerBackend::from_host_with_repository_dir(host, &dir)
        }
        None => {
            let host = SimHost::spawn_with(sim, HOST_WORLD_ID, HOST_BRANCH_ID, world_epoch)
                .map_err(|error| format!("failed to spawn scenario host: {}", error.detail))?;
            SchedulerBackend::from_host(host)
        }
    };
    let mut config = bridge_config.clone();
    config.repository_path = repository_dir.clone();
    Ok(SimBridge::spawn(Box::new(backend), config))
}

/// Metadata retained while the background launch thread is running.
#[derive(Debug, Clone)]
pub struct WorldLaunchMeta {
    pub mode: GameMode,
    pub scenario_id: ScenarioId,
    pub draft: WorldConfigDraft,
}

pub struct PendingWorldLaunch {
    receiver: Receiver<Result<SimBridge, String>>,
    pub meta: WorldLaunchMeta,
}

impl PendingWorldLaunch {
    pub fn try_take(&self) -> Option<Result<SimBridge, String>> {
        match self.receiver.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(
                "scenario launch thread stopped without a result".to_owned(),
            )),
        }
    }
}

/// Starts a background launch thread; the caller's current bridge/session is
/// never touched until the returned receiver yields a successful bridge.
pub(crate) fn start_background_launch(
    prepared: PreparedScenarioLaunch,
    world_epoch: u64,
    repository_dir: Option<PathBuf>,
    bridge_config: BridgeConfig,
) -> Result<PendingWorldLaunch, String> {
    let meta = WorldLaunchMeta {
        mode: prepared.mode,
        scenario_id: prepared.scenario_id,
        draft: prepared.draft.clone(),
    };
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("vitagene-world-launch".to_owned())
        .spawn(move || {
            let result =
                spawn_launched_bridge(&prepared, world_epoch, repository_dir, &bridge_config);
            let _ = tx.send(result);
        })
        .map_err(|error| format!("failed to spawn launch thread: {error}"))?;
    Ok(PendingWorldLaunch { receiver: rx, meta })
}

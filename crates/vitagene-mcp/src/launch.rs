//! Deterministic local headless world construction for the MCP adapter.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};
use vitagene_core::{Fx, Vec2};
use vitagene_protocol::{dto::GenomeV1, sim::GenomeRefV1};
use vitagene_scheduler::{G0_PHOTOTROPH_ASM, SimConfig, SimHost, Simulation};

use crate::assets::{AssetResolver, EMBEDDED_GENOMES, EMBEDDED_SCENARIOS};
use crate::formats::genome_ref_json;
use crate::host::WorldGateway;
use crate::limits::{LaunchInfo, LaunchSources, MAX_PAGE_LIMIT, MAX_PRE_RUN_TICKS};
use crate::scenario_shared::{
    FounderLoad, FounderRoster, apply_scenario, load_founders, parse_scenario_str,
    validate_scenario,
};

/// Builds a deterministic default Genesis-like world with the requested seed,
/// optionally advances it offline for `pre_run_ticks`, spawns the in-process
/// paused `SimHost`, and wraps it in a read-only `WorldGateway`.
///
/// Pre-run ticks happen before serving and are part of the launch
/// configuration, not an MCP tool.
pub fn build_gateway(seed: u64, pre_run_ticks: u64) -> Result<WorldGateway, String> {
    build_gateway_with_progress(seed, pre_run_ticks, |_, _| {})
}

/// Same deterministic launch as [`build_gateway`], reporting bounded offline
/// pre-run progress (`completed`, `total`) to the supplied callback. The
/// callback only observes progress; it cannot alter the simulation, and the
/// resulting world is bit-identical to [`build_gateway`].
pub fn build_gateway_with_progress<F>(
    seed: u64,
    pre_run_ticks: u64,
    progress: F,
) -> Result<WorldGateway, String>
where
    F: FnMut(u64, u64),
{
    build_read_only_gateway(Some(seed), pre_run_ticks, None, None, None, progress)
}

fn asset_stem(path: &'static str) -> &'static str {
    Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("custom")
}

/// Count the materialized founders before any pre-run, independently of
/// roster repetitions, interned but unused programs and later mutations.
fn describe_founders(
    sim: &Simulation,
    source: &str,
    slots: usize,
    explicit: bool,
) -> (String, Value) {
    let mut indices = BTreeMap::new();
    let mut counts = Vec::new();
    let mut order = Vec::new();
    for cell in sim.cells().iter() {
        let index = *indices.entry(cell.genome).or_insert_with(|| {
            counts.push((cell.genome, 0usize));
            counts.len() - 1
        });
        counts[index].1 += 1;
        if order.len() < MAX_PAGE_LIMIT as usize {
            order.push(index);
        }
    }
    // Only the canonical program can identify a reference. A local file
    // called g0_phototroph.asm may contain completely different instructions.
    let references: BTreeMap<_, _> = EMBEDDED_GENOMES
        .iter()
        .filter_map(|asset| {
            let program = vitagene_genome::assemble(asset.source)
                .ok()?
                .encode()
                .ok()?;
            Some((program, asset_stem(asset.relative_path)))
        })
        .collect();
    let isa = u32::from(vitagene_genome::ISA_VERSION);
    let genomes: Vec<_> = counts
        .iter()
        .take(MAX_PAGE_LIMIT as usize)
        .map(|&(id, count)| {
            let bytes = sim
                .genomes()
                .get_bytes(id)
                .expect("founder must be interned");
            let reference = GenomeRefV1::new(isa, GenomeV1::compute_genome_hash(isa, bytes));
            json!({
                "name": references.get(bytes).copied().unwrap_or("custom"),
                "genome": genome_ref_json(&reference),
                "count": count,
            })
        })
        .collect();
    let label = match genomes.as_slice() {
        [] => "no founders".to_owned(),
        [one] => one["name"].as_str().unwrap_or("custom").to_owned(),
        _ => format!("mixed founders ({} genomes)", counts.len()),
    };
    (
        label,
        json!({
            "source": source,
            "layout": if explicit { "explicit" } else { "lattice" },
            "roster_slots": slots,
            "cell_count": sim.cells().len(),
            "unique_genomes": counts.len(),
            "order": order,
            "genomes": genomes,
            "truncated": order.len() < sim.cells().len() || genomes.len() < counts.len(),
        }),
    )
}

/// Load local CLI inputs before the read-only server starts. No MCP method
/// can pass these paths, change the scenario or step the world.
pub fn build_read_only_gateway(
    seed: Option<u64>,
    pre_run_ticks: u64,
    scenario: Option<&str>,
    genome: Option<&str>,
    assets_dir: Option<&str>,
    mut progress: impl FnMut(u64, u64),
) -> Result<WorldGateway, String> {
    if pre_run_ticks > MAX_PRE_RUN_TICKS {
        return Err(format!(
            "pre-run ticks {pre_run_ticks} exceed maximum {MAX_PRE_RUN_TICKS}"
        ));
    }
    if assets_dir.is_some_and(|dir| !Path::new(dir).is_dir()) {
        return Err("--assets-dir must be an existing directory".to_owned());
    }
    let resolver = AssetResolver::from_env(assets_dir);
    let loaded = scenario
        .map(|path| resolver.load_scenario(path))
        .transpose()
        .map_err(|_| "failed to load --scenario")?;
    let file = loaded
        .as_ref()
        .map(|asset| parse_scenario_str(&asset.source))
        .transpose()
        .map_err(|_| "invalid --scenario JSON or unsupported field")?;
    let mut config = SimConfig::default();
    if let Some(file) = &file {
        validate_scenario(file)
            .map_err(|_| "invalid --scenario schema, ruleset_version or founder configuration")?;
        apply_scenario(&mut config, file);
    }
    let seed_source = if let Some(seed) = seed {
        config.seed = seed;
        "explicit"
    } else if file.as_ref().is_some_and(|file| file.seed.is_some()) {
        "scenario"
    } else {
        "default"
    };
    config
        .validate()
        .map_err(|error| format!("invalid world configuration: {error}"))?;

    // Preserve the original built-in G0 launch even under an assets environment.
    let embedded = scenario.is_none() && genome.is_none() && assets_dir.is_none();
    let founders = if embedded {
        FounderLoad {
            roster: vec![(String::new(), G0_PHOTOTROPH_ASM.to_owned())],
            positions: None,
        }
    } else {
        load_founders(
            &resolver,
            genome,
            file.as_ref(),
            loaded.as_ref().and_then(|asset| asset.dir.as_deref()),
            config.initial_cells,
        )
        .map_err(|_| "failed to resolve founder genome or positions")?
    };
    let genomes = founders
        .roster
        .iter()
        .enumerate()
        .map(|(slot, (_, source))| {
            vitagene_genome::assemble(source)
                .map_err(|_| format!("invalid founder genome at roster slot {slot}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let positions = founders.positions.map(|positions| {
        positions
            .into_iter()
            .map(|(x, y)| Vec2::new(Fx::from_raw(x), Fx::from_raw(y)))
            .collect::<Vec<_>>()
    });
    let mut simulation =
        Simulation::new_with_founders_at(config, &genomes, positions.as_deref())
            .map_err(|error| format!("failed to build deterministic world: {error}"))?;
    let mut launch = LaunchInfo::from_config(simulation.config(), pre_run_ticks);
    let source = if embedded {
        "embedded_g0"
    } else if genome.is_some() {
        "genome"
    } else if matches!(file.as_ref().and_then(|f| f.founder_roster.as_ref()), Some(FounderRoster::Preset(name)) if name == "lagoon")
    {
        "lagoon"
    } else if file.is_some() {
        "scenario"
    } else {
        "assets_default"
    };
    let (label, founders) =
        describe_founders(&simulation, source, genomes.len(), positions.is_some());
    if !embedded {
        launch.founder_genome = label;
    }
    let scenario = loaded.as_ref().map(|loaded| {
        EMBEDDED_SCENARIOS
            .iter()
            .find(|asset| asset.source.lines().eq(loaded.source.lines()))
            .map_or("custom", |asset| asset_stem(asset.relative_path))
    });
    launch.read_only_sources = Some(LaunchSources {
        seed_source,
        scenario,
        founders,
        genesis_binding_v1: simulation.replay_log().genesis_binding_v1_hex(),
    });
    if pre_run_ticks > 0 {
        progress(0, pre_run_ticks);
        let chunk = (pre_run_ticks / 10).max(1);
        let mut completed = 0u64;
        while completed < pre_run_ticks {
            let step = chunk.min(pre_run_ticks - completed);
            simulation
                .run_ticks(step)
                .map_err(|error| format!("failed to pre-run world ticks: {error}"))?;
            completed = completed.saturating_add(step);
            progress(completed, pre_run_ticks);
        }
    }
    let host = SimHost::spawn(simulation)
        .map_err(|error| format!("failed to spawn Simulation Gateway host: {}", error.detail))?;
    Ok(WorldGateway::new(host, launch))
}

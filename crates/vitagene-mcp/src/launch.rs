//! Deterministic local headless world construction for the MCP adapter.

use vitagene_scheduler::{G0_PHOTOTROPH_ASM, SimConfig, SimHost, Simulation};

use crate::host::WorldGateway;
use crate::limits::{LaunchInfo, MAX_PRE_RUN_TICKS};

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
    mut progress: F,
) -> Result<WorldGateway, String>
where
    F: FnMut(u64, u64),
{
    if pre_run_ticks > MAX_PRE_RUN_TICKS {
        return Err(format!(
            "pre-run ticks {pre_run_ticks} exceed maximum {MAX_PRE_RUN_TICKS}"
        ));
    }
    let config = SimConfig {
        seed,
        ..SimConfig::default()
    };
    let mut simulation = Simulation::from_asm(config, G0_PHOTOTROPH_ASM)
        .map_err(|error| format!("failed to build deterministic world: {error}"))?;
    let launch = LaunchInfo::from_config(simulation.config(), pre_run_ticks);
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

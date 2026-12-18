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
        simulation
            .run_ticks(pre_run_ticks)
            .map_err(|error| format!("failed to pre-run world ticks: {error}"))?;
    }
    let host = SimHost::spawn(simulation)
        .map_err(|error| format!("failed to spawn Simulation Gateway host: {}", error.detail))?;
    Ok(WorldGateway::new(host, launch))
}

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use rmcp::ServiceExt;
use vitagene_mcp::governance::GovernanceConfig;
use vitagene_mcp::launch::build_read_only_gateway;
use vitagene_mcp::limits::{DEFAULT_PRE_RUN_TICKS, DEFAULT_SEED};
use vitagene_mcp::{Adapter, ControlOptions, VitageneMcpServer, WorldSpec, spawn_built_world};
use vitagene_persistence::catalog::Catalog;
use vitagene_protocol::sim_v2::ActorId;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Cli {
    seed: Option<u64>,
    scenario: Option<String>,
    genome: Option<String>,
    assets_dir: Option<String>,
    pre_run_ticks: u64,
    sidecar: Option<String>,
    principal: Option<String>,
    session: u64,
    rate_limit: Option<u32>,
    rate_window_ms: Option<u64>,
    max_in_flight: Option<usize>,
    control: bool,
    prefer_desktop: bool,
    auto_approve: bool,
    data_dir: Option<String>,
    help: bool,
    version: bool,
    build_info: bool,
}

impl Default for Cli {
    fn default() -> Self {
        Self {
            seed: None,
            scenario: None,
            genome: None,
            assets_dir: None,
            pre_run_ticks: DEFAULT_PRE_RUN_TICKS,
            sidecar: None,
            principal: None,
            session: 1,
            rate_limit: None,
            rate_window_ms: None,
            max_in_flight: None,
            control: false,
            prefer_desktop: false,
            auto_approve: false,
            data_dir: None,
            help: false,
            version: false,
            build_info: false,
        }
    }
}

const USAGE: &str = "vitagene-mcp — local headless stdio MCP server over Simulation Gateway v1 + v2.1 (read-only by default; optional --control lab mode)
USAGE:
    vitagene-mcp [--seed <u64>] [--ticks <u64>] [--sidecar <path> --principal <actor>]
                 [--scenario <path>] [--genome <path>] [--assets-dir <dir>]
                 [--session <u64>] [--rate-limit <u32>] [--rate-window-ms <u64>]
                 [--max-in-flight <usize>] [--control [--prefer-desktop] [--auto-approve] [--data-dir <path>]]
                 [--help] [--version] [--build-info]
OPTIONS:
    --scenario <path>       Read-only: load a scenario JSON before serving
    --genome <path>         Read-only: use a founder ASM instead of the scenario roster
    --assets-dir <dir>      Read-only: asset root for local scenarios and genomes
    --seed <u64>            Override the scenario seed (fallback: 42)
    --ticks <u64>           Offline deterministic ticks simulated before serving (default: 0, max: 100000)
    --control               Enable control-mode tools: reset_world, step/play/pause/set_speed, get_state_hash,
                            assemble_genome, inject_genome, replace_genome_reset_vm, edit_environment,
                            save/list/get/restore checkpoints, fork_branch and get_job
    --auto-approve          With --control: operator opt-in for local-headless automatic approval of v2
                            interventions on MCP-owned lab worlds (durable checkpoints/provenance kept)
    --data-dir <path>       With --control: persistent repository/data root (default: per-process temp dir)
    --sidecar <path>        Opt-in sidecar v2 SQLite catalog path; enforces capability grants and sidecar quotas before gateway calls
    --principal <actor>     Principal/actor id bound to the session (required with --sidecar; default: anonymous)
    --session <u64>         Session id bound to policy/quota scopes (default: 1)
    --rate-limit <u32>      In-memory request rate limit per window (default: 600)
    --rate-window-ms <u64>  In-memory rate-limit window in milliseconds (default: 60000)
    --max-in-flight <usize> Maximum concurrent tool calls (default: 4)
    --prefer-desktop        With --control, follow the active local desktop, otherwise use this lab
    --help                  Print this help and exit
    --version               Print version and exit
    --build-info            Print JSON build identity and tool schema hash for this mode without starting a world
MCP CLIENT (stdio) EXAMPLE:
    command: vitagene-mcp
    args: []
    transport: stdio (newline-delimited JSON-RPC 2.0; stdout carries protocol only, logs go to stderr)
Without --control the world is spawned paused and never advances through MCP:
only read-only tools/resources are exposed. With --control the adapter owns a
local headless lab world that agents can reset, step/play, intervene in and
checkpoint; --auto-approve additionally authorizes the local MCP authority to
approve those v2 interventions automatically (still recorded as external
provenance, never natural mutations). Sidecar policy/quota integration remains
opt-in and local-only; no network listener is created.";

fn parse_u64(value: &str, flag: &str) -> Result<u64, String> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!(
            "invalid value `{value}` for {flag}: expected an unsigned decimal integer"
        ));
    }
    value
        .parse::<u64>()
        .map_err(|_| format!("invalid value `{value}` for {flag}: out of range"))
}

fn parse_u32(value: &str, flag: &str) -> Result<u32, String> {
    let parsed = parse_u64(value, flag)?;
    u32::try_from(parsed).map_err(|_| format!("invalid value `{value}` for {flag}: out of range"))
}

fn parse_usize(value: &str, flag: &str) -> Result<usize, String> {
    let parsed = parse_u64(value, flag)?;
    usize::try_from(parsed).map_err(|_| format!("invalid value `{value}` for {flag}: out of range"))
}

fn parse_args<I>(args: I) -> Result<Cli, String>
where
    I: IntoIterator<Item = String>,
{
    let mut cli = Cli::default();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--help" | "-h" => cli.help = true,
            "--version" | "-V" => cli.version = true,
            "--build-info" => cli.build_info = true,
            "--seed" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value for --seed".to_owned())?;
                cli.seed = Some(parse_u64(&value, "--seed")?);
            }
            "--scenario" | "--genome" | "--assets-dir" => {
                let path = iter
                    .next()
                    .filter(|value| !value.trim().is_empty() && !value.starts_with("--"))
                    .ok_or_else(|| format!("missing value for {arg}"))?;
                let slot = match arg.as_str() {
                    "--scenario" => &mut cli.scenario,
                    "--genome" => &mut cli.genome,
                    _ => &mut cli.assets_dir,
                };
                if slot.replace(path).is_some() {
                    return Err(format!("duplicate {arg}"));
                }
            }
            "--ticks" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value for --ticks".to_owned())?;
                cli.pre_run_ticks = parse_u64(&value, "--ticks")?;
            }
            "--sidecar" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value for --sidecar".to_owned())?;
                if value.is_empty() {
                    return Err("--sidecar path must not be empty".to_owned());
                }
                cli.sidecar = Some(value);
            }
            "--principal" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value for --principal".to_owned())?;
                if value.is_empty() {
                    return Err("--principal must not be empty".to_owned());
                }
                cli.principal = Some(value);
            }
            "--session" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value for --session".to_owned())?;
                cli.session = parse_u64(&value, "--session")?;
            }
            "--rate-limit" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value for --rate-limit".to_owned())?;
                cli.rate_limit = Some(parse_u32(&value, "--rate-limit")?);
            }
            "--rate-window-ms" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value for --rate-window-ms".to_owned())?;
                cli.rate_window_ms = Some(parse_u64(&value, "--rate-window-ms")?);
            }
            "--max-in-flight" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value for --max-in-flight".to_owned())?;
                cli.max_in_flight = Some(parse_usize(&value, "--max-in-flight")?);
            }
            "--control" => cli.control = true,
            "--prefer-desktop" => cli.prefer_desktop = true,
            "--auto-approve" => cli.auto_approve = true,
            "--data-dir" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value for --data-dir".to_owned())?;
                if value.is_empty() {
                    return Err("--data-dir path must not be empty".to_owned());
                }
                cli.data_dir = Some(value);
            }
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    if cli.sidecar.is_some() && cli.principal.is_none() {
        return Err("--sidecar requires an explicit --principal".to_owned());
    }
    if cli.auto_approve && !cli.control {
        return Err("--auto-approve requires --control".to_owned());
    }
    if cli.prefer_desktop && (!cli.control || cli.sidecar.is_some()) {
        return Err(
            "--prefer-desktop requires --control and is incompatible with --sidecar".into(),
        );
    }
    if cli.data_dir.is_some() && !cli.control {
        return Err("--data-dir requires --control".to_owned());
    }
    if cli.control && (cli.scenario.is_some() || cli.genome.is_some() || cli.assets_dir.is_some()) {
        return Err(
            "--scenario, --genome and --assets-dir are for read-only startup only".to_owned(),
        );
    }
    Ok(cli)
}

fn build_governance(cli: &Cli) -> Result<GovernanceConfig, String> {
    let principal_text = cli.principal.as_deref().unwrap_or("anonymous");
    let principal =
        ActorId::new(principal_text).map_err(|error| format!("invalid --principal: {error}"))?;
    let mut config = GovernanceConfig::new(principal, cli.session);
    if let Some(path) = &cli.sidecar {
        let catalog = Catalog::open(Path::new(path))
            .map_err(|error| format!("failed to open sidecar catalog: {error}"))?;
        config = config.with_sidecar(Arc::new(catalog));
    }
    if cli.rate_limit.is_some() || cli.rate_window_ms.is_some() {
        let defaults = config.rate_limit;
        config = config.with_rate_limit(
            cli.rate_limit.unwrap_or(defaults.max_requests),
            Duration::from_millis(
                cli.rate_window_ms
                    .unwrap_or(defaults.window.as_millis() as u64),
            ),
        );
    }
    if let Some(max_in_flight) = cli.max_in_flight {
        config = config.with_max_in_flight(max_in_flight);
    }
    Ok(config)
}

async fn serve(cli: Cli) -> Result<(), String> {
    let governance = build_governance(&cli)?;
    let adapter = if cli.control {
        let options = ControlOptions {
            enabled: true,
            auto_approve: cli.auto_approve,
            data_dir: cli.data_dir.as_ref().map(std::path::PathBuf::from),
            seed: cli.seed.unwrap_or(DEFAULT_SEED),
            pre_run_ticks: cli.pre_run_ticks,
        };
        let data_root = options.data_dir.clone().unwrap_or_else(|| {
            std::env::temp_dir().join(format!("vitagene-mcp-lab-{}", std::process::id()))
        });
        std::fs::create_dir_all(&data_root)
            .map_err(|error| format!("failed to create control data root: {error}"))?;
        let initial_repo = data_root.join(format!("world-{}-initial", std::process::id()));
        let spec = WorldSpec {
            pre_run_ticks: Some(cli.pre_run_ticks),
            ..WorldSpec::default()
        };
        let built = spawn_built_world(&spec, options.seed, 0, initial_repo, true)?;
        Adapter::with_control_config(built.gateway, built.meta, governance, options)?
    } else {
        let gateway = build_read_only_gateway(
            cli.seed,
            cli.pre_run_ticks,
            cli.scenario.as_deref(),
            cli.genome.as_deref(),
            cli.assets_dir.as_deref(),
            |completed, total| {
                if total > 0
                    && (completed == 0
                        || completed == total
                        || completed % (total / 10).max(1) == 0)
                {
                    eprintln!("vitagene-mcp: pre-run {completed}/{total} ticks");
                }
            },
        )?;
        Adapter::with_config(gateway, governance)?
    };
    let adapter = if cli.prefer_desktop {
        adapter.prefer_desktop()?
    } else {
        adapter
    };
    let server = VitageneMcpServer::new(adapter);
    let running = server
        .serve(rmcp::transport::stdio())
        .await
        .map_err(|error| format!("MCP stdio startup failed: {error}"))?;
    running
        .waiting()
        .await
        .map_err(|error| format!("MCP server task failed: {error}"))?;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let cli = match parse_args(std::env::args().skip(1)) {
        Ok(cli) => cli,
        Err(message) => {
            eprintln!("vitagene-mcp: {message}");
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    if cli.help {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if cli.version {
        println!("vitagene-mcp {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    if cli.build_info {
        println!(
            "{}",
            vitagene_mcp::build_info::build_info(cli.control, None)
        );
        return ExitCode::SUCCESS;
    }
    if let Err(message) = serve(cli).await {
        eprintln!("vitagene-mcp: {message}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

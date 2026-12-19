use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use rmcp::ServiceExt;
use vitagene_mcp::governance::GovernanceConfig;
use vitagene_mcp::limits::{DEFAULT_PRE_RUN_TICKS, DEFAULT_SEED};
use vitagene_mcp::{Adapter, VitageneMcpServer, build_gateway_with_progress};
use vitagene_persistence::catalog::Catalog;
use vitagene_protocol::sim_v2::ActorId;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Cli {
    seed: u64,
    pre_run_ticks: u64,
    sidecar: Option<String>,
    principal: Option<String>,
    session: u64,
    rate_limit: Option<u32>,
    rate_window_ms: Option<u64>,
    max_in_flight: Option<usize>,
    help: bool,
    version: bool,
}

impl Default for Cli {
    fn default() -> Self {
        Self {
            seed: DEFAULT_SEED,
            pre_run_ticks: DEFAULT_PRE_RUN_TICKS,
            sidecar: None,
            principal: None,
            session: 1,
            rate_limit: None,
            rate_window_ms: None,
            max_in_flight: None,
            help: false,
            version: false,
        }
    }
}

const USAGE: &str = "vitagene-mcp — read-only local headless stdio MCP server over Simulation Gateway v1 + v2.1 read-only queries
USAGE:
    vitagene-mcp [--seed <u64>] [--ticks <u64>] [--sidecar <path> --principal <actor>]
                 [--session <u64>] [--rate-limit <u32>] [--rate-window-ms <u64>]
                 [--max-in-flight <usize>] [--help] [--version]
OPTIONS:
    --seed <u64>            Deterministic world seed (default: 42)
    --ticks <u64>           Offline deterministic ticks simulated before serving (default: 0, max: 100000)
    --sidecar <path>        Opt-in sidecar v2 SQLite catalog path; enforces capability grants and sidecar quotas before gateway calls
    --principal <actor>     Principal/actor id bound to the session (required with --sidecar; default: anonymous)
    --session <u64>         Session id bound to policy/quota scopes (default: 1)
    --rate-limit <u32>      In-memory request rate limit per window (default: 600)
    --rate-window-ms <u64>  In-memory rate-limit window in milliseconds (default: 60000)
    --max-in-flight <usize> Maximum concurrent tool calls (default: 4)
    --help                  Print this help and exit
    --version               Print version and exit
MCP CLIENT (stdio) EXAMPLE:
    command: vitagene-mcp
    args: []
    transport: stdio (newline-delimited JSON-RPC 2.0; stdout carries protocol only, logs go to stderr)
The world is spawned paused and never advances through MCP: the adapter exposes
only read-only tools/resources and no mutating or control commands. Sidecar
policy/quota integration is opt-in and local-only; no prompts or secrets are
stored and no network listener or online service is created.";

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
            "--seed" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value for --seed".to_owned())?;
                cli.seed = parse_u64(&value, "--seed")?;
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
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    if cli.sidecar.is_some() && cli.principal.is_none() {
        return Err("--sidecar requires an explicit --principal".to_owned());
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
    let gateway = build_gateway_with_progress(cli.seed, cli.pre_run_ticks, |completed, total| {
        if total > 0
            && (completed == 0 || completed == total || completed % (total / 10).max(1) == 0)
        {
            eprintln!("vitagene-mcp: pre-run {completed}/{total} ticks");
        }
    })?;
    let adapter = Adapter::with_config(gateway, governance)?;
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
    if let Err(message) = serve(cli).await {
        eprintln!("vitagene-mcp: {message}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

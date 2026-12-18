//! `vitagene-mcp`: local headless stdio MCP server (read-only).

use std::process::ExitCode;

use rmcp::ServiceExt;
use vitagene_mcp::limits::{DEFAULT_PRE_RUN_TICKS, DEFAULT_SEED};
use vitagene_mcp::{Adapter, VitageneMcpServer, build_gateway};

#[derive(Debug, Clone, PartialEq, Eq)]
struct Cli {
    seed: u64,
    pre_run_ticks: u64,
    help: bool,
    version: bool,
}

impl Default for Cli {
    fn default() -> Self {
        Self {
            seed: DEFAULT_SEED,
            pre_run_ticks: DEFAULT_PRE_RUN_TICKS,
            help: false,
            version: false,
        }
    }
}

const USAGE: &str = "vitagene-mcp — read-only local headless stdio MCP server over Simulation Gateway v1

USAGE:
    vitagene-mcp [--seed <u64>] [--ticks <u64>] [--help] [--version]

OPTIONS:
    --seed <u64>    Deterministic world seed (default: 42)
    --ticks <u64>   Offline deterministic ticks simulated before serving (default: 0, max: 100000)
    --help          Print this help and exit
    --version       Print version and exit

MCP CLIENT (stdio) EXAMPLE:
    command: vitagene-mcp
    args: []
    transport: stdio (newline-delimited JSON-RPC 2.0; stdout carries protocol only, logs go to stderr)

The world is spawned paused and never advances through MCP: the adapter exposes
only read-only tools/resources and no mutating or control commands.";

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
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    Ok(cli)
}

async fn serve(cli: Cli) -> Result<(), String> {
    let gateway = build_gateway(cli.seed, cli.pre_run_ticks)?;
    let adapter = Adapter::new(gateway);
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

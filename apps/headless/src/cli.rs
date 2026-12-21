use vitagene_scheduler::{Simulation, lod::LodLevel};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ExportProfile {
    #[default]
    Current,
    LegacyV11,
}

impl ExportProfile {
    pub(crate) fn validate(self, has_export: bool) -> Result<(), String> {
        if self == Self::LegacyV11 && !has_export {
            return Err(
                "--export-profile legacy-v11 requires a manifest, journal or checkpoint output"
                    .to_owned(),
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CompareHashFormat {
    Json,
    Text,
}

fn parse_compare_hash_format(value: &str) -> Result<CompareHashFormat, String> {
    match value {
        "json" => Ok(CompareHashFormat::Json),
        "text" => Ok(CompareHashFormat::Text),
        other => Err(format!(
            "invalid value `{other}` for --compare-hash-format: expected json or text"
        )),
    }
}

fn parse_lod_level(value: &str) -> Result<LodLevel, String> {
    LodLevel::parse(value).ok_or_else(|| {
        format!(
            "invalid value `{value}` for --lod-level: expected 0..=3 (world, chunks, cells, cell_detail)"
        )
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CliArgs {
    pub(crate) export_profile: ExportProfile,
    pub(crate) seed: Option<u64>,
    pub(crate) ticks: Option<u64>,
    pub(crate) cells: Option<u32>,
    pub(crate) width: Option<u32>,
    pub(crate) height: Option<u32>,
    pub(crate) max_cells: Option<u32>,
    pub(crate) genome: Option<String>,
    pub(crate) scenario: Option<String>,
    pub(crate) summary_every: Option<u64>,
    pub(crate) gas_region: Option<(u32, u32)>,
    pub(crate) report_json: Option<String>,
    pub(crate) lod_level: Option<LodLevel>,
    pub(crate) lod_out: Option<String>,
    pub(crate) lod_offset: Option<u32>,
    pub(crate) lod_limit: Option<u32>,
    pub(crate) lod_cell: Option<u64>,
    pub(crate) hash_every: Option<u64>,
    pub(crate) hash_checks: Option<String>,
    pub(crate) hash_checks_out: Option<String>,
    pub(crate) replay_journal: Option<String>,
    pub(crate) checkpoint_in: Option<String>,
    pub(crate) json_out: Option<String>,
    pub(crate) compare_hash_files: Option<(String, String)>,
    pub(crate) compare_hash_format: Option<CompareHashFormat>,
    pub(crate) metrics_out: Option<String>,
    pub(crate) checkpoint_out: Option<String>,
    pub(crate) replay_out: Option<String>,
    pub(crate) artifacts_out: Option<String>,
    pub(crate) bundle_out: Option<String>,
    pub(crate) verify_artifacts: Option<String>,
    pub(crate) verify_bundle: Option<String>,
    pub(crate) verify_report: Option<String>,
    pub(crate) pre_registration: Option<String>,
    pub(crate) device_info: Option<String>,
    pub(crate) assets_dir: Option<String>,
    pub(crate) leaderboard_out: Option<String>,
    pub(crate) leaderboard_group: Option<String>,
    pub(crate) leaderboard_life: Option<String>,
    pub(crate) leaderboard_sort: Option<String>,
    pub(crate) leaderboard_top: Option<u32>,
    pub(crate) leaderboard_from_tick: Option<u64>,
    pub(crate) leaderboard_to_tick: Option<u64>,
    pub(crate) leaderboard_min_age: Option<u64>,
    pub(crate) leaderboard_min_observations: Option<u32>,
    pub(crate) leaderboard_pareto_x: Option<String>,
    pub(crate) leaderboard_pareto_y: Option<String>,
    pub(crate) leaderboard_asc: bool,
    pub(crate) no_timing: bool,
    pub(crate) bench: bool,
    pub(crate) help: bool,
    pub(crate) version: bool,
}

impl CliArgs {
    /// Validate the effective ruleset, including worlds restored from a checkpoint,
    /// before selecting career accounting or advancing the simulation.
    pub(crate) fn prepare_export(&self, sim: &mut Simulation) -> Result<(), String> {
        if self.export_profile == ExportProfile::LegacyV11 {
            let ruleset = sim.config().ruleset;
            if ruleset.uses_gas_cycle() {
                return Err(format!(
                    "ruleset {} requires --export-profile current (legacy-v11 is unsupported)",
                    ruleset as u32
                ));
            }
            eprintln!(
                "warning: legacy-v11 omits genesis_binding_v1 and per-cell instruction counters; checkpoint career totals exclude new pigment costs"
            );
            if self.checkpoint_out.is_some() {
                sim.use_legacy_v11_career_accounting();
            }
        }
        Ok(())
    }
}

fn parse_value<I: Iterator<Item = String>>(iter: &mut I, flag: &str) -> Result<String, String> {
    iter.next()
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn parse_u64_flag(value: &str, flag: &str) -> Result<u64, String> {
    value
        .parse::<u64>()
        .map_err(|_| format!("invalid value `{value}` for {flag}: expected unsigned integer"))
}

fn parse_u32_flag(value: &str, flag: &str) -> Result<u32, String> {
    value.parse::<u32>().map_err(|_| {
        format!("invalid value `{value}` for {flag}: expected unsigned 32-bit integer")
    })
}

/// Parses command-line arguments (without program name). Supports
/// `--flag value` pairs and boolean flags; rejects unknown arguments.
pub(crate) fn parse_args<I>(iter: I) -> Result<CliArgs, String>
where
    I: IntoIterator<Item = String>,
{
    let mut args = CliArgs::default();
    let mut iter = iter.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--seed" => {
                let value = parse_value(&mut iter, "--seed")?;
                args.seed = Some(parse_u64_flag(&value, "--seed")?);
            }
            "--ticks" => {
                let value = parse_value(&mut iter, "--ticks")?;
                args.ticks = Some(parse_u64_flag(&value, "--ticks")?);
            }
            "--cells" => {
                let value = parse_value(&mut iter, "--cells")?;
                args.cells = Some(parse_u32_flag(&value, "--cells")?);
            }
            "--width" => {
                let value = parse_value(&mut iter, "--width")?;
                args.width = Some(parse_u32_flag(&value, "--width")?);
            }
            "--height" => {
                let value = parse_value(&mut iter, "--height")?;
                args.height = Some(parse_u32_flag(&value, "--height")?);
            }
            "--max-cells" => {
                let value = parse_value(&mut iter, "--max-cells")?;
                args.max_cells = Some(parse_u32_flag(&value, "--max-cells")?);
            }
            "--genome" => {
                args.genome = Some(parse_value(&mut iter, "--genome")?);
            }
            "--scenario" => {
                args.scenario = Some(parse_value(&mut iter, "--scenario")?);
            }
            "--summary-every" => {
                let value = parse_value(&mut iter, "--summary-every")?;
                args.summary_every = Some(parse_u64_flag(&value, "--summary-every")?);
            }
            "--gas-region" => {
                let value = parse_value(&mut iter, "--gas-region")?;
                let (x, y) = value
                    .split_once(',')
                    .ok_or("--gas-region expects X,Y in field cells")?;
                args.gas_region = Some((
                    parse_u32_flag(x, "--gas-region")?,
                    parse_u32_flag(y, "--gas-region")?,
                ));
            }
            "--report-json" => {
                args.report_json = Some(parse_value(&mut iter, "--report-json")?);
            }
            "--lod-level" => {
                let value = parse_value(&mut iter, "--lod-level")?;
                args.lod_level = Some(parse_lod_level(&value)?);
            }
            "--lod-out" => {
                args.lod_out = Some(parse_value(&mut iter, "--lod-out")?);
            }
            "--lod-offset" => {
                let value = parse_value(&mut iter, "--lod-offset")?;
                args.lod_offset = Some(parse_u32_flag(&value, "--lod-offset")?);
            }
            "--lod-limit" => {
                let value = parse_value(&mut iter, "--lod-limit")?;
                args.lod_limit = Some(parse_u32_flag(&value, "--lod-limit")?);
            }
            "--lod-cell" => {
                let value = parse_value(&mut iter, "--lod-cell")?;
                args.lod_cell = Some(parse_u64_flag(&value, "--lod-cell")?);
            }
            "--hash-every" => {
                let value = parse_value(&mut iter, "--hash-every")?;
                args.hash_every = Some(parse_u64_flag(&value, "--hash-every")?);
            }
            "--hash-checks" => {
                args.hash_checks = Some(parse_value(&mut iter, "--hash-checks")?);
            }
            "--hash-checks-out" => {
                args.hash_checks_out = Some(parse_value(&mut iter, "--hash-checks-out")?);
            }
            "--journal" => {
                args.replay_journal = Some(parse_value(&mut iter, "--journal")?);
            }
            "--checkpoint" => {
                args.checkpoint_in = Some(parse_value(&mut iter, "--checkpoint")?);
            }
            "--json-out" => {
                args.json_out = Some(parse_value(&mut iter, "--json-out")?);
            }
            "--compare-hash-files" => {
                let expected = parse_value(&mut iter, "--compare-hash-files")?;
                let actual = iter
                    .next()
                    .ok_or_else(|| "missing second value for --compare-hash-files".to_owned())?;
                args.compare_hash_files = Some((expected, actual));
            }
            "--compare-hash-format" => {
                let value = parse_value(&mut iter, "--compare-hash-format")?;
                args.compare_hash_format = Some(parse_compare_hash_format(&value)?);
            }
            "--metrics-out" => {
                args.metrics_out = Some(parse_value(&mut iter, "--metrics-out")?);
            }
            "--checkpoint-out" => {
                args.checkpoint_out = Some(parse_value(&mut iter, "--checkpoint-out")?);
            }
            "--replay-out" => {
                args.replay_out = Some(parse_value(&mut iter, "--replay-out")?);
            }
            "--artifacts-out" => {
                args.artifacts_out = Some(parse_value(&mut iter, "--artifacts-out")?);
            }
            "--bundle-out" => {
                args.bundle_out = Some(parse_value(&mut iter, "--bundle-out")?);
            }
            "--verify-artifacts" => {
                args.verify_artifacts = Some(parse_value(&mut iter, "--verify-artifacts")?);
            }
            "--verify-bundle" => {
                args.verify_bundle = Some(parse_value(&mut iter, "--verify-bundle")?);
            }
            "--verify-report" => {
                args.verify_report = Some(parse_value(&mut iter, "--verify-report")?);
            }
            "--pre-registration" => {
                args.pre_registration = Some(parse_value(&mut iter, "--pre-registration")?);
            }
            "--device-info" => {
                args.device_info = Some(parse_value(&mut iter, "--device-info")?);
            }
            "--assets-dir" => {
                args.assets_dir = Some(parse_value(&mut iter, "--assets-dir")?);
            }
            "--leaderboard-out" => {
                args.leaderboard_out = Some(parse_value(&mut iter, "--leaderboard-out")?);
            }
            "--leaderboard-group" => {
                args.leaderboard_group = Some(parse_value(&mut iter, "--leaderboard-group")?);
            }
            "--leaderboard-life" => {
                args.leaderboard_life = Some(parse_value(&mut iter, "--leaderboard-life")?);
            }
            "--leaderboard-sort" => {
                args.leaderboard_sort = Some(parse_value(&mut iter, "--leaderboard-sort")?);
            }
            "--leaderboard-top" => {
                let value = parse_value(&mut iter, "--leaderboard-top")?;
                args.leaderboard_top = Some(parse_u32_flag(&value, "--leaderboard-top")?);
            }
            "--leaderboard-from-tick" => {
                let value = parse_value(&mut iter, "--leaderboard-from-tick")?;
                args.leaderboard_from_tick =
                    Some(parse_u64_flag(&value, "--leaderboard-from-tick")?);
            }
            "--leaderboard-to-tick" => {
                let value = parse_value(&mut iter, "--leaderboard-to-tick")?;
                args.leaderboard_to_tick = Some(parse_u64_flag(&value, "--leaderboard-to-tick")?);
            }
            "--leaderboard-min-age" => {
                let value = parse_value(&mut iter, "--leaderboard-min-age")?;
                args.leaderboard_min_age = Some(parse_u64_flag(&value, "--leaderboard-min-age")?);
            }
            "--leaderboard-min-observations" => {
                let value = parse_value(&mut iter, "--leaderboard-min-observations")?;
                args.leaderboard_min_observations =
                    Some(parse_u32_flag(&value, "--leaderboard-min-observations")?);
            }
            "--leaderboard-pareto-x" => {
                args.leaderboard_pareto_x = Some(parse_value(&mut iter, "--leaderboard-pareto-x")?);
            }
            "--leaderboard-pareto-y" => {
                args.leaderboard_pareto_y = Some(parse_value(&mut iter, "--leaderboard-pareto-y")?);
            }
            "--leaderboard-asc" => args.leaderboard_asc = true,
            "--export-profile" => {
                args.export_profile = match parse_value(&mut iter, "--export-profile")?.as_str() {
                    "current" => ExportProfile::Current,
                    "legacy-v11" => ExportProfile::LegacyV11,
                    value => {
                        return Err(format!(
                            "invalid --export-profile `{value}`: expected current or legacy-v11"
                        ));
                    }
                };
            }
            "--no-timing" => args.no_timing = true,
            "--bench" => args.bench = true,
            "--help" | "-h" => args.help = true,
            "--version" | "-V" => args.version = true,
            other => {
                return Err(format!("unknown argument `{other}` (try --help)"));
            }
        }
    }
    Ok(args)
}

pub(crate) fn print_help() {
    println!(
        "vitagene-headless {} — deterministic headless simulation\n\
\n\
USAGE:\n\
  vitagene-headless [OPTIONS]\n\
\n\
OPTIONS:\n\
  --seed <u64>            master RNG seed (default 42)\n\
  --ticks <u64>           base ticks to simulate (default 120 normal, 30 bench)\n\
  --cells <u32>           initial cells (default 8 normal, 1000 bench)\n\
  --width <u32>           world field grid width (default 32 normal; auto bench)\n\
  --height <u32>          world field grid height (default 32 normal; auto bench)\n\
  --max-cells <u32>       live-cell cap (default 4096 normal; 2*cells+16 bench)\n\
  --genome <path>         founder genome assembly (default embedded G0,\n\
                          genomes/reference/g0_phototroph.asm)\n\
  --scenario <json>       scenario JSON applied on top of defaults (CLI overrides);\n\
                          relative scenario paths resolve from the scenario directory\n\
  --assets-dir <dir>      assets root (genomes/, scenarios/); overrides env\n\
                          VITAGENE_ASSETS_DIR and directories next to the executable\n\
  --summary-every <n>     print a summary every n ticks; 0 disables (default 60)\n\
  --gas-region <X,Y>      include the local gas budget at field cell X,Y (gas-cycle rulesets)\n\
  --report-json <path|-> write canonical run manifest JSON to path (or stdout)\n\
  --lod-level <0..3>      semantic LOD JSON for final tick: 0 world, 1 chunks,\n\
                          2 cells, 3 cell_detail (names accepted)\n\
  --lod-out <path|->      write LOD JSON to path (stdout when omitted or `-`)\n\
  --lod-offset <u32>      L2 cells page offset (default 0)\n\
  --lod-limit <u32>       L2 cells page limit 1..=4096 (default 256)\n\
  --lod-cell <u64>        target cell id for L3 cell_detail (default lowest live)\n\
  --hash-checks <path>    write periodic state-hash checks JSON for the run\n\
  --hash-checks-out <path> write actual hash checks from `replay` command\n\
  --hash-every <ticks>    hash-check interval in ticks (default 1000; needs --hash-checks)\n\
  --compare-hash-files <a.json> <b.json>\n\
                          compare two hash-check files and print a report\n\
  --compare-hash-format <json|text>\n\
                          comparison report format (default json)\n\
  --metrics-out <path>    write canonical metrics-series v1 JSON (Q16.16 raw values,\n\
                          units, explicit null/Unavailable reasons)\n\
  --checkpoint-out <dir>  commit a v2 snapshot checkpoint through persistence into\n\
                          the world repository directory <dir>\n\
  --replay-out <path>     write canonical replay journal JSONL importable by ReplayLog\n\
  --export-profile <current|legacy-v11> default current. Legacy omits the genesis\n\
                          binding, per-cell instruction counters and pigment costs\n\
                          in new checkpoint career totals. Gas-cycle rulesets require current.\n\
  --artifacts-out <path>  write BLAKE3/size/schema-version artifact refs report\n\
                          (manifest/metrics/replay/hash-checks/checkpoint)\n\
  --bundle-out <path>     write canonical experiment-bundle v1 JSON\n\
  --pre-registration <path> optional pre-registration file hashed into the bundle\n\
  --device-info <path>    optional device-info file hashed into the bundle\n\
  --verify-artifacts <path> verify artifact refs, files and checkpoint restore/hash\n\
  --verify-bundle <path>  verify experiment bundle, files and checkpoint restore/hash\n\
  --verify-report <path>  machine-readable verify report path (default <target>.verify.json)\n\
  --leaderboard-out <path|-> write canonical leaderboard snapshot JSON (sidecar/research\n\
                          archive artifact; not part of state_hash)\n\
  --leaderboard-group <cells|genomes|lineages> leaderboard grouping (default cells)\n\
  --leaderboard-life <all|alive|dead> career life filter (default all)\n\
  --leaderboard-sort <metric> ranking metric (default age; see docs)\n\
  --leaderboard-top <1..=256> top-N rows retained (default 256)\n\
  --leaderboard-asc        sort ascending (default descending)\n\
  --leaderboard-from-tick <u64> --leaderboard-to-tick <u64> lifetime overlap window\n\
  --leaderboard-min-age <u64> minimum age ticks\n\
  --leaderboard-min-observations <u32> minimum records per group\n\
  --leaderboard-pareto-x <metric> --leaderboard-pareto-y <metric> Pareto axes\n\
  --no-timing             исключить время из отчёта, фиксировать дату новой точки на эпохе Unix\n\
  --bench                 throughput benchmark mode: passive HALT genome, 4096u cells\n\
  --help, -h              show this help\n\
  --version, -V           print version, commit and build info\n\
\n\
  grid --help             серии миров, объединение результатов и сравнение ветвей\n\
\n\
REPLAY RUNNER COMMAND (run `vitagene-headless replay --help`):\n\
  replay                  replay/verify external journal from genesis or checkpoint\n\
\n\
MAINTENANCE COMMANDS (run `vitagene-headless <command> --help`):\n\
  worlds, checkpoints, verify, fsck, gc, retention, backup, restore,\n\
  quota, research, leaderboard, pin, tag, export, import, migrate\n\
\n\
Exit code 0 on success; nonzero on argument, I/O, simulation, or audit errors.",
        env!("CARGO_PKG_VERSION")
    );
    #[cfg(feature = "virtual-cluster")]
    println!("  cluster --help          проверка и распределённое исполнение одного мира");
}

pub(crate) fn print_grid_help() {
    println!(
        "Vitagene — серии независимых миров и сравнение ветвей

  vitagene-headless grid run --scenario <путь> [--scenario <путь> ...]
      --seeds <1,2,3|1..=3> --ticks <N> --out <каталог>
      [--jobs N] [--shard I/N] [--resume] [--dry-run]
  vitagene-headless grid run --plan <plan.json> --out <каталог>
      [--jobs N] [--shard I/N] [--resume]
  vitagene-headless grid merge --part <каталог> [--part <каталог> ...] --out <каталог>

План включает сценарии и геномы. Ключ --dry-run сохраняет только plan.json.
Для нескольких компьютеров передайте каждому один и тот же план и назначьте
разные части от 1/N до N/N. Для повторного запуска части укажите --resume.

  vitagene-headless grid fork --repo <каталог> --checkpoint <hex|файл.vgs>
      --branch <имя> --ticks <N> [--journal <файл.jsonl>]
  vitagene-headless grid compare --repo <каталог> --left <id> --right <id>

Ветви от одной контрольной точки зависимы. Сравнивайте их попарно."
    );
}

pub(crate) fn print_replay_help() {
    println!(
        "vitagene-headless replay {} — replay/verify external journal\n\
\n\
USAGE:\n\
  vitagene-headless replay --journal <path> [OPTIONS]\n\
  vitagene-headless replay --checkpoint <repo[#id]> [--journal <path>] [OPTIONS]\n\
\n\
OPTIONS:\n\
  --journal <path>        canonical replay journal JSONL to apply/verify\n\
                          (legacy full journals require reference --hash-checks)\n\
  --checkpoint <repo[#id]> load a v2 checkpoint from a repository (head by default)\n\
  --ticks <u64>           absolute end tick to replay to (default: last expected\n\
                          check / journal record tick)\n\
  --hash-checks <path>    expected hash-check file to compare (existing file), or\n\
                          output path for actual checks when the path is absent\n\
  --hash-checks-out <path> write actual replay hash checks JSON\n\
  --hash-every <ticks>    replay hash-check interval (default: expected interval\n\
                          or 1000)\n\
  --json-out <path|->     write deterministic replay report JSON to path/stdout\n\
  --checkpoint-out <dir>  commit the replayed state as a v2 checkpoint\n\
  --export-profile <current|legacy-v11> default current. Legacy omits per-cell\n\
                          instruction counters and new pigment costs in career totals.\n\
                          Gas-cycle rulesets require current. Replay does not support --gas-region.\n\
  --seed/--cells/--width/--height/--max-cells/--genome/--scenario/--assets-dir\n\
                          genesis simulation inputs (with --journal, no checkpoint)\n\
  --help, -h              show this help\n\
\n\
Exit code 0 only when replay completed compatibly; nonzero on typed errors,\n\
incompatible/snapshot-only metadata, or hash-check mismatches.",
        env!("CARGO_PKG_VERSION")
    );
}

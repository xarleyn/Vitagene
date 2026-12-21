//! Scientific regression corpus integration test (VIT-99).
//!
//! Verifies `tests/scientific-corpus/corpus.json`, its input pins, the BLAKE3
//! golden index (`hashes.blake3`) and every golden artifact by re-running all
//! pinned cases through the compiled `vitagene-headless` binary in temporary
//! directories. Also covers first-divergence diagnostics, index tamper
//! detection, unindexed seed/scenario/case rejection and byte-for-byte
//! determinism across repeated runs.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde::Serialize;
use serde_json::{Value, json};

const CORPUS_REL: &str = "tests/scientific-corpus";

const SUMMARY_COUNTER_FIELDS: &[&str] = &[
    "births",
    "deaths",
    "replication_starts",
    "replication_rejections",
    "division_attempts",
    "division_rejections",
    "mutation_events",
    "vm_ticks",
    "vm_instructions",
    "vm_faults",
    "metabolic_applied",
    "metabolic_rejected",
    "metabolic_deduplicated",
    "unsupported_actions",
    "chemistry_steps",
    "metabolism_steps",
    "evolution_steps",
    "physics_steps",
    "stats_samples",
];

const ALLOWED_EXTRA_FLAGS: &[&str] = &["--width", "--height", "--cells", "--max-cells"];

type Res<T> = Result<T, String>;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CorpusFile {
    schema: String,
    schema_version: u64,
    description: String,
    engine: EngineDef,
    seeds: Vec<u64>,
    inputs: Vec<InputDef>,
    cases: Vec<CaseDef>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EngineDef {
    name: String,
    version: String,
    isa_version: u64,
    genome_format_version: u64,
    protocol_schema_version: u64,
    run_manifest_schema: String,
    run_manifest_schema_version: u64,
    metrics_schema: String,
    metrics_schema_version: u64,
    replay_schema: String,
    replay_schema_version: u64,
    hash_checks_schema: String,
    hash_checks_schema_version: u64,
    state_hash_algorithm: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct InputDef {
    kind: String,
    path: String,
    blake3: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CaseDef {
    id: String,
    description: String,
    scenario: String,
    genome: String,
    seed: u64,
    ticks: u64,
    hash_every: u64,
    args: Vec<String>,
    #[serde(default)]
    checkpoint: Option<CheckpointDef>,
    artifacts: Vec<ArtifactRef>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckpointDef {
    tick: u64,
    hash_every: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ArtifactRef {
    path: String,
    blake3: String,
    size_bytes: u64,
}

struct RawDigests {
    cases: usize,
    artifacts: usize,
    raw_outputs: BTreeMap<String, Vec<u8>>,
}

impl std::fmt::Debug for RawDigests {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RawDigests")
            .field("cases", &self.cases)
            .field("artifacts", &self.artifacts)
            .field("raw_files", &self.raw_outputs.len())
            .finish()
    }
}

struct SimOutputs {
    manifest: Value,
    manifest_bytes: Vec<u8>,
    metrics: Value,
    metrics_bytes: Vec<u8>,
    replay_bytes: Vec<u8>,
    hash_checks_bytes: Vec<u8>,
    checks: Vec<(u64, String)>,
    state_hash: String,
    hash_checks_path: PathBuf,
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("apps directory")
        .parent()
        .expect("repository root")
        .to_path_buf()
}

fn headless_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_vitagene-headless"))
}

fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

fn is_hex64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn validate_repo_relative_path(path: &str, context: &str) -> Res<()> {
    if path.is_empty()
        || path.contains('\\')
        || path.starts_with('/')
        || path.starts_with('.')
        || path.as_bytes().get(1) == Some(&b':')
    {
        return Err(format!(
            "{context}: `{path}` must be a normalized repo-relative forward-slash path"
        ));
    }
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(format!(
                "{context}: `{path}` must be a normalized repo-relative forward-slash path"
            ));
        }
    }
    Ok(())
}

fn expected_artifact_names(case: &CaseDef) -> Vec<&'static str> {
    let mut names = vec![
        "lineage_digest.json",
        "metrics.json",
        "replay_hash_digest.json",
        "run_manifest.json",
        "summary.json",
    ];
    if case.checkpoint.is_some() {
        names.push("checkpoint_roundtrip.json");
    }
    names.sort_unstable();
    names
}

fn parse_json(bytes: &[u8], context: &str) -> Res<Value> {
    serde_json::from_slice(bytes).map_err(|error| format!("{context}: invalid JSON: {error}"))
}

fn as_obj<'a>(value: &'a Value, context: &str) -> Res<&'a serde_json::Map<String, Value>> {
    value
        .as_object()
        .ok_or_else(|| format!("{context}: expected JSON object"))
}

fn as_arr<'a>(value: &'a Value, context: &str) -> Res<&'a Vec<Value>> {
    value
        .as_array()
        .ok_or_else(|| format!("{context}: expected JSON array"))
}

fn field<'a>(value: &'a Value, key: &str, context: &str) -> Res<&'a Value> {
    as_obj(value, context)?
        .get(key)
        .ok_or_else(|| format!("{context}.{key}: missing field"))
}

fn field_str(value: &Value, key: &str, context: &str) -> Res<String> {
    field(value, key, context)?
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{context}.{key}: expected string"))
}

fn field_u64(value: &Value, key: &str, context: &str) -> Res<u64> {
    field(value, key, context)?
        .as_u64()
        .ok_or_else(|| format!("{context}.{key}: expected unsigned integer"))
}

fn field_bool(value: &Value, key: &str, context: &str) -> Res<bool> {
    field(value, key, context)?
        .as_bool()
        .ok_or_else(|| format!("{context}.{key}: expected boolean"))
}

fn preview_value(value: Option<&Value>) -> String {
    match value {
        None => "<missing>".to_owned(),
        Some(Value::String(text)) => format!("\"{text}\""),
        Some(other) => other.to_string(),
    }
}

fn first_json_diff(
    expected: &Value,
    actual: &Value,
    path: &str,
    tick: Option<&str>,
) -> Option<(String, String, String, String)> {
    match (expected, actual) {
        (Value::Object(expected_obj), Value::Object(actual_obj)) => {
            let local_tick = expected_obj
                .get("tick")
                .and_then(Value::as_u64)
                .map(|value| value.to_string())
                .or_else(|| tick.map(str::to_owned));
            let keys: BTreeSet<&String> = expected_obj.keys().chain(actual_obj.keys()).collect();
            for key in keys {
                let child_path = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                match (expected_obj.get(key), actual_obj.get(key)) {
                    (Some(expected_value), Some(actual_value)) => {
                        if let Some(diff) = first_json_diff(
                            expected_value,
                            actual_value,
                            &child_path,
                            local_tick.as_deref(),
                        ) {
                            return Some(diff);
                        }
                    }
                    (Some(expected_value), None) => {
                        return Some((
                            child_path,
                            local_tick.unwrap_or_else(|| "-".to_owned()),
                            preview_value(Some(expected_value)),
                            "<missing>".to_owned(),
                        ));
                    }
                    (None, Some(actual_value)) => {
                        return Some((
                            child_path,
                            local_tick.unwrap_or_else(|| "-".to_owned()),
                            "<missing>".to_owned(),
                            preview_value(Some(actual_value)),
                        ));
                    }
                    (None, None) => {}
                }
            }
            None
        }
        (Value::Array(expected_array), Value::Array(actual_array)) => {
            let min = expected_array.len().min(actual_array.len());
            for index in 0..min {
                let child_path = format!("{path}[{index}]");
                if let Some(diff) = first_json_diff(
                    &expected_array[index],
                    &actual_array[index],
                    &child_path,
                    tick,
                ) {
                    return Some(diff);
                }
            }
            if expected_array.len() != actual_array.len() {
                let child_path = format!("{path}[{min}]");
                return Some((
                    child_path,
                    tick.unwrap_or("-").to_owned(),
                    preview_value(expected_array.get(min)),
                    preview_value(actual_array.get(min)),
                ));
            }
            None
        }
        _ => {
            if expected != actual {
                Some((
                    if path.is_empty() {
                        "$".to_owned()
                    } else {
                        path.to_owned()
                    },
                    tick.unwrap_or("-").to_owned(),
                    preview_value(Some(expected)),
                    preview_value(Some(actual)),
                ))
            } else {
                None
            }
        }
    }
}

fn format_divergence(
    case_id: &str,
    file: &str,
    field_path: &str,
    tick: &str,
    expected: &str,
    actual: &str,
) -> String {
    format!(
        "first divergence: case={case_id} file={file} field={field_path} tick={tick} expected={expected} actual={actual}"
    )
}

fn compare_artifact_bytes(case_id: &str, file: &str, expected: &[u8], actual: &[u8]) -> Res<()> {
    if expected == actual {
        return Ok(());
    }
    if let (Ok(expected_json), Ok(actual_json)) = (
        serde_json::from_slice::<Value>(expected),
        serde_json::from_slice::<Value>(actual),
    ) && let Some((field_path, tick, expected_value, actual_value)) =
        first_json_diff(&expected_json, &actual_json, "", None)
    {
        return Err(format_divergence(
            case_id,
            file,
            &field_path,
            &tick,
            &expected_value,
            &actual_value,
        ));
    }
    let min = expected.len().min(actual.len());
    let mut offset = 0;
    while offset < min && expected[offset] == actual[offset] {
        offset += 1;
    }
    let expected_byte = expected
        .get(offset)
        .map_or_else(|| "<eof>".to_owned(), |byte| format!("0x{byte:02x}"));
    let actual_byte = actual
        .get(offset)
        .map_or_else(|| "<eof>".to_owned(), |byte| format!("0x{byte:02x}"));
    Err(format_divergence(
        case_id,
        file,
        &format!("byte_offset[{offset}]"),
        "-",
        &expected_byte,
        &actual_byte,
    ))
}

fn check_json_subtree(
    case_id: &str,
    file: &str,
    prefix: &str,
    golden: &Value,
    fresh: &Value,
) -> Res<()> {
    if golden == fresh {
        return Ok(());
    }
    if let Some((field_path, tick, expected, actual)) = first_json_diff(golden, fresh, prefix, None)
    {
        return Err(format_divergence(
            case_id,
            file,
            &field_path,
            &tick,
            &expected,
            &actual,
        ));
    }
    Err(format_divergence(
        case_id,
        file,
        prefix,
        "-",
        &preview_value(Some(golden)),
        &preview_value(Some(fresh)),
    ))
}

fn check_scalar(
    case_id: &str,
    file: &str,
    field_path: &str,
    golden: Option<&Value>,
    fresh: &Value,
    tick: Option<&str>,
) -> Res<()> {
    if golden == Some(fresh) {
        return Ok(());
    }
    Err(format_divergence(
        case_id,
        file,
        field_path,
        tick.unwrap_or("-"),
        &preview_value(golden),
        &preview_value(Some(fresh)),
    ))
}

fn walk_files(dir: &Path) -> Res<Vec<PathBuf>> {
    let mut files = Vec::new();
    if !dir.exists() {
        return Ok(files);
    }
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in fs::read_dir(&current)
            .map_err(|error| format!("failed to read directory `{}`: {error}", current.display()))?
        {
            let entry = entry.map_err(|error| format!("failed to read dir entry: {error}"))?;
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                files.push(path);
            }
        }
    }
    files.sort();
    Ok(files)
}

fn relative_forward_slash(base: &Path, path: &Path) -> Res<String> {
    let rel = path
        .strip_prefix(base)
        .map_err(|_| format!("`{}` is not under `{}`", path.display(), base.display()))?;
    let mut parts = Vec::new();
    for component in rel.components() {
        parts.push(component.as_os_str().to_string_lossy().into_owned());
    }
    Ok(parts.join("/"))
}

fn validate_corpus(repo_root: &Path, corpus_root: &Path, corpus: &CorpusFile) -> Res<()> {
    if corpus.schema != "vitagene.scientific-corpus" {
        return Err(format!(
            "corpus schema must be `vitagene.scientific-corpus`, got `{}`",
            corpus.schema
        ));
    }
    if corpus.schema_version != 1 {
        return Err(format!(
            "unsupported corpus schema_version {}; bump it with a documented version change",
            corpus.schema_version
        ));
    }
    if corpus.description.trim().is_empty() {
        return Err("corpus description must be non-empty".to_owned());
    }
    let engine = &corpus.engine;
    if engine.name != "vitagene-headless"
        || engine.version.trim().is_empty()
        || engine.isa_version != 1
        || engine.genome_format_version != 1
        || engine.protocol_schema_version != 1
        || engine.run_manifest_schema != "vitagene.run-manifest"
        || engine.run_manifest_schema_version != 1
        || engine.metrics_schema != "vitagene.metrics-series"
        || engine.metrics_schema_version != 1
        || engine.replay_schema != "vitagene.replay-journal"
        || engine.replay_schema_version != 1
        || engine.hash_checks_schema != "vitagene.hash-checks"
        || engine.hash_checks_schema_version != 1
        || engine.state_hash_algorithm != "blake3-256"
    {
        return Err("corpus engine/ISA/protocol/schema version pins are unsupported".to_owned());
    }
    if corpus.seeds.is_empty() || corpus.seeds.windows(2).any(|pair| pair[1] <= pair[0]) {
        return Err("corpus seeds must be non-empty and strictly ascending".to_owned());
    }
    let seed_set: BTreeSet<u64> = corpus.seeds.iter().copied().collect();

    let mut input_paths = BTreeSet::new();
    let mut scenario_inputs = BTreeSet::new();
    let mut genome_inputs = BTreeSet::new();
    let mut previous_input: Option<&str> = None;
    for input in &corpus.inputs {
        if input.kind != "scenario" && input.kind != "genome" {
            return Err(format!(
                "input kind must be scenario or genome, got `{}`",
                input.kind
            ));
        }
        validate_repo_relative_path(&input.path, "inputs[].path")?;
        if input.kind == "scenario" && !input.path.ends_with(".json") {
            return Err(format!(
                "scenario input `{}` must end with .json",
                input.path
            ));
        }
        if input.kind == "genome" && !input.path.ends_with(".asm") {
            return Err(format!("genome input `{}` must end with .asm", input.path));
        }
        if let Some(previous) = previous_input
            && previous >= input.path.as_str()
        {
            return Err(format!(
                "inputs must be sorted by path with unique entries; `{}` is out of order or duplicate",
                input.path
            ));
        }
        previous_input = Some(&input.path);
        if !input_paths.insert(input.path.clone()) {
            return Err(format!("duplicate input path `{}`", input.path));
        }
        if !is_hex64(&input.blake3) {
            return Err(format!(
                "input `{}` has invalid or missing pinned blake3; run the explicit --update workflow",
                input.path
            ));
        }
        let full = repo_root.join(input.path.replace('/', std::path::MAIN_SEPARATOR_STR));
        let bytes = fs::read(&full)
            .map_err(|error| format!("missing corpus input file `{}`: {error}", input.path))?;
        let actual = blake3_hex(&bytes);
        if actual != input.blake3 {
            return Err(format!(
                "input hash mismatch for `{}`: expected={} actual={}; run the explicit --update workflow",
                input.path, input.blake3, actual
            ));
        }
        if input.kind == "scenario" {
            scenario_inputs.insert(input.path.clone());
        } else {
            genome_inputs.insert(input.path.clone());
        }
    }
    let local_inputs_dir = corpus_root.join("inputs");
    for file in walk_files(&local_inputs_dir)? {
        let rel = relative_forward_slash(&local_inputs_dir, &file)?;
        let repo_rel = format!("tests/scientific-corpus/inputs/{rel}");
        if !input_paths.contains(&repo_rel) {
            return Err(format!(
                "unindexed corpus input file `{repo_rel}`; add it to inputs[] with a pinned blake3"
            ));
        }
    }

    if corpus.cases.len() < 5 {
        return Err(format!(
            "corpus must pin at least 5 cases, got {}",
            corpus.cases.len()
        ));
    }
    let mut previous_case_id: Option<&str> = None;
    for case in &corpus.cases {
        if case.id.is_empty()
            || !case
                .id
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        {
            return Err(format!("case id `{}` must match ^[a-z0-9_]+$", case.id));
        }
        if let Some(previous) = previous_case_id
            && previous >= case.id.as_str()
        {
            return Err(format!(
                "cases must be sorted by id in ordinal order; `{}` is out of order or duplicate",
                case.id
            ));
        }
        previous_case_id = Some(&case.id);
        if case.description.trim().is_empty() {
            return Err(format!("case `{}` description must be non-empty", case.id));
        }
        validate_repo_relative_path(&case.scenario, &format!("case `{}` scenario", case.id))?;
        validate_repo_relative_path(&case.genome, &format!("case `{}` genome", case.id))?;
        if !scenario_inputs.contains(&case.scenario) {
            return Err(format!(
                "unindexed scenario `{}` in case `{}`; add it to inputs[] with pinned blake3",
                case.scenario, case.id
            ));
        }
        if !genome_inputs.contains(&case.genome) {
            return Err(format!(
                "unindexed genome `{}` in case `{}`; add it to inputs[] with pinned blake3",
                case.genome, case.id
            ));
        }
        if !seed_set.contains(&case.seed) {
            return Err(format!(
                "unindexed seed {} in case `{}`; add it to seeds[] and run explicit --update",
                case.seed, case.id
            ));
        }
        if case.ticks == 0 || case.ticks > 10_000 {
            return Err(format!(
                "case `{}` ticks={} outside bounded corpus range 1..=10000",
                case.id, case.ticks
            ));
        }
        if case.hash_every == 0 || case.ticks % case.hash_every != 0 {
            return Err(format!(
                "case `{}` ticks={} must be divisible by hash_every>0 (got {})",
                case.id, case.ticks, case.hash_every
            ));
        }
        if case.args.len() % 2 != 0 {
            return Err(format!(
                "case `{}` args must be --flag value pairs",
                case.id
            ));
        }
        let mut seen_flags = BTreeSet::new();
        let mut arg_index = 0;
        while arg_index < case.args.len() {
            let flag = &case.args[arg_index];
            if !ALLOWED_EXTRA_FLAGS.contains(&flag.as_str()) {
                return Err(format!(
                    "case `{}` args contains unsupported flag `{flag}`",
                    case.id
                ));
            }
            if !seen_flags.insert(flag) {
                return Err(format!("case `{}` args repeats flag `{flag}`", case.id));
            }
            let value: u64 = case.args[arg_index + 1].parse().map_err(|_| {
                format!(
                    "case `{}` args value for `{flag}` must be a positive integer",
                    case.id
                )
            })?;
            if value == 0 {
                return Err(format!(
                    "case `{}` args value for `{flag}` must be a positive integer",
                    case.id
                ));
            }
            arg_index += 2;
        }
        if let Some(checkpoint) = &case.checkpoint
            && (checkpoint.tick == 0
                || checkpoint.tick >= case.ticks
                || checkpoint.hash_every == 0
                || checkpoint.tick % checkpoint.hash_every != 0)
        {
            return Err(format!(
                "case `{}` has invalid checkpoint spec tick={} hash_every={} ticks={}",
                case.id, checkpoint.tick, checkpoint.hash_every, case.ticks
            ));
        }
        let expected = expected_artifact_names(case);
        if case.artifacts.len() != expected.len() {
            return Err(format!(
                "case `{}` artifact index has {} entries, expected {} (new cases need explicit --update)",
                case.id,
                case.artifacts.len(),
                expected.len()
            ));
        }
        for (artifact, expected_name) in case.artifacts.iter().zip(expected.iter()) {
            if artifact.path != *expected_name {
                return Err(format!(
                    "case `{}` artifact index path `{}` does not match expected `{expected_name}`",
                    case.id, artifact.path
                ));
            }
            if !is_hex64(&artifact.blake3) {
                return Err(format!(
                    "case `{}` artifact `{}` has invalid blake3",
                    case.id, artifact.path
                ));
            }
        }
    }
    Ok(())
}

fn validate_golden_index(corpus_root: &Path, corpus: &CorpusFile) -> Res<BTreeMap<String, String>> {
    let hashes_path = corpus_root.join("hashes.blake3");
    let bytes = fs::read(&hashes_path).map_err(|error| {
        format!("missing artifact hash index `{CORPUS_REL}/hashes.blake3`: {error}")
    })?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|error| format!("artifact hash index is not valid UTF-8: {error}"))?;
    if text.contains('\r') {
        return Err("artifact hash index must use LF newlines only".to_owned());
    }
    if !text.is_empty() && !text.ends_with('\n') {
        return Err("artifact hash index must end with a newline".to_owned());
    }
    let mut index = BTreeMap::new();
    let mut previous: Option<String> = None;
    for (line_index, line) in text.lines().enumerate() {
        if line.len() < 68 || &line[64..66] != "  " || !is_hex64(&line[..64]) {
            return Err(format!(
                "malformed hashes.blake3 line {}: expected `<blake3>  <relative_path>`",
                line_index + 1
            ));
        }
        let hash = line[..64].to_owned();
        let rel_path = &line[66..];
        if rel_path.contains('\\')
            || rel_path.starts_with('/')
            || rel_path
                .split('/')
                .any(|segment| segment == ".." || segment == ".")
            || !rel_path.starts_with("goldens/")
        {
            return Err(format!(
                "invalid artifact path `{rel_path}` in hashes.blake3 line {}",
                line_index + 1
            ));
        }
        if let Some(previous) = &previous
            && previous.as_str() >= rel_path
        {
            return Err(format!(
                "hashes.blake3 must be sorted by artifact path with unique entries; `{rel_path}` is out of order"
            ));
        }
        previous = Some(rel_path.to_owned());
        if index.contains_key(rel_path) {
            return Err(format!(
                "duplicate artifact path `{rel_path}` in hashes.blake3"
            ));
        }
        let full = corpus_root.join(rel_path.replace('/', std::path::MAIN_SEPARATOR_STR));
        let file_bytes = fs::read(&full).map_err(|error| {
            format!("missing golden artifact `{rel_path}` listed in hashes.blake3: {error}")
        })?;
        let actual = blake3_hex(&file_bytes);
        if actual != hash {
            return Err(format!(
                "golden hash mismatch for `{rel_path}`: expected={hash} actual={actual}"
            ));
        }
        index.insert(rel_path.to_owned(), hash);
    }

    let mut expected_paths = BTreeSet::new();
    for case in &corpus.cases {
        for name in expected_artifact_names(case) {
            let rel_path = format!("goldens/{}/{}", case.id, name);
            let expected_hash = index.get(&rel_path).ok_or_else(|| {
                format!(
                    "case `{}` artifact `{}` has no entry in hashes.blake3; run explicit --update",
                    case.id, name
                )
            })?;
            let artifact = case
                .artifacts
                .iter()
                .find(|artifact| artifact.path == name)
                .ok_or_else(|| {
                    format!(
                        "case `{}` artifact index missing `{name}`; new cases need explicit --update",
                        case.id
                    )
                })?;
            if artifact.blake3 != *expected_hash {
                return Err(format!(
                    "case `{}` artifact `{name}` blake3 mismatch: corpus={} index={}",
                    case.id, artifact.blake3, expected_hash
                ));
            }
            let full = corpus_root.join(rel_path.replace('/', std::path::MAIN_SEPARATOR_STR));
            let size = fs::metadata(&full)
                .map_err(|error| format!("missing golden artifact `{rel_path}`: {error}"))?
                .len();
            if size != artifact.size_bytes {
                return Err(format!(
                    "case `{}` artifact `{name}` size mismatch: corpus={} file={size}",
                    case.id, artifact.size_bytes
                ));
            }
            expected_paths.insert(rel_path);
        }
    }
    let golden_root = corpus_root.join("goldens");
    if !golden_root.exists() {
        return Err(format!("missing goldens directory `{CORPUS_REL}/goldens`"));
    }
    for path in walk_files(&golden_root)? {
        let rel = format!("goldens/{}", relative_forward_slash(&golden_root, &path)?);
        if !expected_paths.contains(&rel) {
            return Err(format!(
                "unindexed golden artifact file `{rel}`; remove it or run explicit --update"
            ));
        }
    }
    Ok(index)
}

fn run_headless(repo_root: &Path, binary: &Path, args: &[String], context: &str) -> Res<()> {
    let output = Command::new(binary)
        .args(args)
        .current_dir(repo_root)
        .env_remove("VITAGENE_ASSETS_DIR")
        .env_remove("VITAGENE_ASSETS")
        .output()
        .map_err(|error| format!("{context}: failed to spawn `{}`: {error}", binary.display()))?;
    if !output.status.success() {
        return Err(format!(
            "{context}: headless failed ({:?})\nargs: {args:?}\nstdout:\n{}\nstderr:\n{}",
            output.status.code(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn simulation_args(
    case: &CaseDef,
    ticks: u64,
    hash_every: u64,
    manifest_path: &Path,
    metrics_path: &Path,
    replay_path: &Path,
    hash_checks_path: &Path,
    artifacts_path: &Path,
    checkpoint_out: Option<&Path>,
) -> Vec<String> {
    let mut args = vec![
        "--scenario".to_owned(),
        case.scenario.clone(),
        "--genome".to_owned(),
        case.genome.clone(),
        "--seed".to_owned(),
        case.seed.to_string(),
        "--ticks".to_owned(),
        ticks.to_string(),
        "--summary-every".to_owned(),
        "0".to_owned(),
        "--no-timing".to_owned(),
        "--export-profile".to_owned(),
        "legacy-v11".to_owned(),
    ];
    args.extend(case.args.iter().cloned());
    args.extend([
        "--report-json".to_owned(),
        manifest_path.to_string_lossy().into_owned(),
        "--metrics-out".to_owned(),
        metrics_path.to_string_lossy().into_owned(),
        "--replay-out".to_owned(),
        replay_path.to_string_lossy().into_owned(),
        "--hash-checks".to_owned(),
        hash_checks_path.to_string_lossy().into_owned(),
        "--hash-every".to_owned(),
        hash_every.to_string(),
        "--artifacts-out".to_owned(),
        artifacts_path.to_string_lossy().into_owned(),
    ]);
    if let Some(checkpoint_out) = checkpoint_out {
        args.extend([
            "--checkpoint-out".to_owned(),
            checkpoint_out.to_string_lossy().into_owned(),
        ]);
    }
    args
}

#[allow(clippy::too_many_arguments)]
fn validate_simulation_outputs(
    engine: &EngineDef,
    case: &CaseDef,
    ticks: u64,
    hash_every: u64,
    manifest_bytes: &[u8],
    metrics_bytes: &[u8],
    replay_bytes: &[u8],
    hash_checks_bytes: &[u8],
) -> Res<SimOutputs> {
    let manifest = parse_json(manifest_bytes, "manifest")?;
    let context = format!("case `{}` manifest", case.id);
    if field_str(&manifest, "schema", &context)? != engine.run_manifest_schema
        || field_u64(&manifest, "schema_version", &context)? != engine.run_manifest_schema_version
    {
        return Err(format!(
            "case `{}` manifest schema/version does not match corpus engine pins",
            case.id
        ));
    }
    if manifest
        .get("runtime")
        .is_some_and(|value| !value.is_null())
    {
        return Err(format!(
            "case `{}` manifest contains runtime timing block; --no-timing is required",
            case.id
        ));
    }
    let manifest_engine = field(&manifest, "engine", &context)?;
    let engine_context = format!("{context}.engine");
    if field_str(manifest_engine, "name", &engine_context)? != engine.name
        || field_str(manifest_engine, "version", &engine_context)? != engine.version
        || field_u64(manifest_engine, "isa_version", &engine_context)? != engine.isa_version
        || field_u64(manifest_engine, "genome_format_version", &engine_context)?
            != engine.genome_format_version
        || field_u64(manifest_engine, "protocol_schema_version", &engine_context)?
            != engine.protocol_schema_version
        || field_str(manifest_engine, "state_hash_algorithm", &engine_context)?
            != engine.state_hash_algorithm
    {
        return Err(format!(
            "case `{}` manifest engine/version drift does not match corpus pins",
            case.id
        ));
    }
    if field_u64(&manifest, "seed", &context)? != case.seed
        || field_u64(&manifest, "ticks", &context)? != ticks
    {
        return Err(format!("case `{}` manifest seed/ticks mismatch", case.id));
    }
    let scenario = field(&manifest, "scenario", &context)?;
    if field_str(scenario, "path", &format!("{context}.scenario"))? != case.scenario {
        return Err(format!(
            "case `{}` manifest scenario.path does not match corpus pin `{}`",
            case.id, case.scenario
        ));
    }
    let final_summary = field(&manifest, "final_summary", &context)?;
    if field_u64(final_summary, "tick", &format!("{context}.final_summary"))? != ticks
        || !field_bool(
            final_summary,
            "balanced",
            &format!("{context}.final_summary"),
        )?
    {
        return Err(format!(
            "case `{}` manifest final_summary audit mismatch",
            case.id
        ));
    }
    let audit = field(&manifest, "audit", &context)?;
    if !field_bool(audit, "balanced", &format!("{context}.audit"))? {
        return Err(format!("case `{}` manifest audit is not balanced", case.id));
    }
    let state_hash = field_str(&manifest, "state_hash", &context)?;

    let metrics = parse_json(metrics_bytes, "metrics")?;
    let metrics_context = format!("case `{}` metrics", case.id);
    if field_str(&metrics, "schema", &metrics_context)? != engine.metrics_schema
        || field_u64(&metrics, "schema_version", &metrics_context)? != engine.metrics_schema_version
    {
        return Err(format!(
            "case `{}` metrics schema/version does not match corpus pins",
            case.id
        ));
    }
    let metrics_engine = field(&metrics, "engine", &metrics_context)?;
    let metrics_engine_context = format!("{metrics_context}.engine");
    if field_u64(metrics_engine, "seed", &metrics_engine_context)? != case.seed
        || field_u64(metrics_engine, "ticks", &metrics_engine_context)? != ticks
        || field_str(metrics_engine, "state_hash", &metrics_engine_context)? != state_hash
    {
        return Err(format!(
            "case `{}` metrics engine does not match manifest",
            case.id
        ));
    }
    let samples = as_arr(
        field(&metrics, "samples", &metrics_context)?,
        &metrics_context,
    )?;
    if samples.is_empty() {
        return Err(format!("case `{}` metrics samples are empty", case.id));
    }
    let mut previous_tick = 0u64;
    for sample in samples {
        let tick = field_u64(sample, "tick", &metrics_context)?;
        if tick <= previous_tick || tick > ticks {
            return Err(format!(
                "case `{}` metrics sample ticks must strictly increase and stay <= {ticks}",
                case.id
            ));
        }
        previous_tick = tick;
    }

    let hash_checks = parse_json(hash_checks_bytes, "hash_checks")?;
    let hash_context = format!("case `{}` hash_checks", case.id);
    if field_str(&hash_checks, "schema", &hash_context)? != engine.hash_checks_schema
        || field_u64(&hash_checks, "schema_version", &hash_context)?
            != engine.hash_checks_schema_version
        || field_u64(&hash_checks, "interval_ticks", &hash_context)? != hash_every
    {
        return Err(format!(
            "case `{}` hash_checks schema/interval mismatch",
            case.id
        ));
    }
    let checks_array = as_arr(
        field(&hash_checks, "checks", &hash_context)?,
        &format!("{hash_context}.checks"),
    )?;
    if checks_array.is_empty() {
        return Err(format!("case `{}` hash_checks are empty", case.id));
    }
    let mut checks = Vec::with_capacity(checks_array.len());
    let mut previous_tick = 0u64;
    for check in checks_array {
        let tick = field_u64(check, "tick", &hash_context)?;
        let hash = field_str(check, "hash", &hash_context)?;
        if tick <= previous_tick || tick > ticks || !is_hex64(&hash) {
            return Err(format!(
                "case `{}` hash_checks entries are invalid at tick {tick}",
                case.id
            ));
        }
        previous_tick = tick;
        checks.push((tick, hash));
    }
    let last_check = checks.last().expect("non-empty checks");
    if last_check.0 != ticks || last_check.1 != state_hash {
        return Err(format!(
            "case `{}` final hash-check (tick {}, hash {}) does not match manifest state_hash {state_hash}",
            case.id, last_check.0, last_check.1
        ));
    }

    let replay_text = std::str::from_utf8(replay_bytes).map_err(|error| {
        format!(
            "case `{}` replay JSONL is not valid UTF-8: {error}",
            case.id
        )
    })?;
    if replay_text.is_empty() || !replay_text.ends_with('\n') {
        return Err(format!(
            "case `{}` replay JSONL must end with a newline",
            case.id
        ));
    }
    let lines: Vec<&str> = replay_text.lines().collect();
    if lines.len() < 2 {
        return Err(format!(
            "case `{}` replay JSONL must contain a header and at least one record",
            case.id
        ));
    }
    let header = parse_json(lines[0].as_bytes(), "replay header")?;
    if field_str(&header, "type", "replay header")? != "header"
        || field_str(&header, "schema", "replay header")? != engine.replay_schema
        || field_u64(&header, "schema_version", "replay header")? != engine.replay_schema_version
    {
        return Err(format!(
            "case `{}` replay header schema/version mismatch",
            case.id
        ));
    }
    for line in &lines[1..] {
        let record = parse_json(line.as_bytes(), "replay record")?;
        if field_str(&record, "type", "replay record")? != "record" {
            return Err(format!(
                "case `{}` replay JSONL record missing type",
                case.id
            ));
        }
    }

    Ok(SimOutputs {
        manifest,
        manifest_bytes: manifest_bytes.to_vec(),
        metrics,
        metrics_bytes: metrics_bytes.to_vec(),
        replay_bytes: replay_bytes.to_vec(),
        hash_checks_bytes: hash_checks_bytes.to_vec(),
        checks,
        state_hash,
        hash_checks_path: PathBuf::new(),
    })
}

#[allow(clippy::too_many_arguments)]
fn run_simulation(
    repo_root: &Path,
    binary: &Path,
    engine: &EngineDef,
    case: &CaseDef,
    work_dir: &Path,
    ticks: u64,
    hash_every: u64,
    checkpoint_out: Option<&Path>,
) -> Res<SimOutputs> {
    fs::create_dir_all(work_dir).map_err(|error| {
        format!(
            "failed to create work dir `{}`: {error}",
            work_dir.display()
        )
    })?;
    let manifest_path = work_dir.join("manifest.json");
    let metrics_path = work_dir.join("metrics.json");
    let replay_path = work_dir.join("replay.jsonl");
    let hash_checks_path = work_dir.join("hash_checks.json");
    let artifacts_path = work_dir.join("artifacts.json");
    let args = simulation_args(
        case,
        ticks,
        hash_every,
        &manifest_path,
        &metrics_path,
        &replay_path,
        &hash_checks_path,
        &artifacts_path,
        checkpoint_out,
    );
    run_headless(
        repo_root,
        binary,
        &args,
        &format!("case `{}` simulation (ticks={ticks})", case.id),
    )?;
    let manifest_bytes = fs::read(&manifest_path)
        .map_err(|error| format!("failed to read `{}`: {error}", manifest_path.display()))?;
    let metrics_bytes = fs::read(&metrics_path)
        .map_err(|error| format!("failed to read `{}`: {error}", metrics_path.display()))?;
    let replay_bytes = fs::read(&replay_path)
        .map_err(|error| format!("failed to read `{}`: {error}", replay_path.display()))?;
    let hash_checks_bytes = fs::read(&hash_checks_path)
        .map_err(|error| format!("failed to read `{}`: {error}", hash_checks_path.display()))?;
    let mut outputs = validate_simulation_outputs(
        engine,
        case,
        ticks,
        hash_every,
        &manifest_bytes,
        &metrics_bytes,
        &replay_bytes,
        &hash_checks_bytes,
    )?;
    outputs.hash_checks_path = hash_checks_path;
    Ok(outputs)
}

fn read_golden(corpus_root: &Path, case: &CaseDef, file: &str) -> Res<Vec<u8>> {
    let path = corpus_root.join("goldens").join(&case.id).join(file);
    fs::read(&path).map_err(|error| {
        format!(
            "case `{}` missing golden artifact `{}`: {error}",
            case.id,
            path.display()
        )
    })
}

fn verify_summary(case: &CaseDef, sim: &SimOutputs, corpus_root: &Path) -> Res<()> {
    let golden_bytes = read_golden(corpus_root, case, "summary.json")?;
    let golden = parse_json(&golden_bytes, "summary.json")?;
    let file = "summary.json";
    let manifest = &sim.manifest;
    let checks_last = sim.checks.last().expect("checks non-empty");
    let samples = as_arr(
        field(&sim.metrics, "samples", "metrics")?,
        "metrics.samples",
    )?;
    let last_sample = samples.last().expect("samples non-empty");
    let unavailable_metrics = as_arr(
        field(&sim.metrics, "unavailable_metrics", "metrics")?,
        "metrics.unavailable_metrics",
    )?;

    check_scalar(
        &case.id,
        file,
        "schema",
        golden.get("schema"),
        &json!("vitagene.scientific-corpus.case-summary"),
        None,
    )?;
    check_scalar(
        &case.id,
        file,
        "schema_version",
        golden.get("schema_version"),
        &json!(1),
        None,
    )?;
    check_scalar(
        &case.id,
        file,
        "case",
        golden.get("case"),
        &json!(case.id),
        None,
    )?;
    check_scalar(
        &case.id,
        file,
        "scenario",
        golden.get("scenario"),
        &json!(case.scenario),
        None,
    )?;
    check_scalar(
        &case.id,
        file,
        "genome",
        golden.get("genome"),
        &json!(case.genome),
        None,
    )?;
    check_scalar(
        &case.id,
        file,
        "seed",
        golden.get("seed"),
        &json!(case.seed),
        None,
    )?;
    check_scalar(
        &case.id,
        file,
        "ticks",
        golden.get("ticks"),
        &json!(case.ticks),
        None,
    )?;
    check_scalar(
        &case.id,
        file,
        "hash_every",
        golden.get("hash_every"),
        &json!(case.hash_every),
        None,
    )?;
    for name in ["state_hash", "genesis_digest"] {
        let fresh = field(manifest, name, "manifest")?;
        check_scalar(
            &case.id,
            file,
            name,
            golden.get(name),
            fresh,
            Some(&case.ticks.to_string()),
        )?;
    }
    for name in ["final_summary", "audit", "replay"] {
        let golden_sub = field(&golden, name, "summary")?;
        let fresh_sub = field(manifest, name, "manifest")?;
        check_json_subtree(&case.id, file, name, golden_sub, fresh_sub)?;
    }
    let golden_counters = field(&golden, "counters", "summary")?;
    let manifest_counters = field(manifest, "counters", "manifest")?;
    for name in SUMMARY_COUNTER_FIELDS {
        let golden_value = field(golden_counters, name, "summary.counters")?;
        let fresh_value = field(manifest_counters, name, "manifest.counters")?;
        check_scalar(
            &case.id,
            file,
            &format!("counters.{name}"),
            Some(golden_value),
            fresh_value,
            Some(&case.ticks.to_string()),
        )?;
    }
    let golden_metrics = field(&golden, "metrics", "summary")?;
    let expected_metrics = json!({
        "sample_interval_ticks": field(&sim.metrics, "sample_interval_ticks", "metrics")?,
        "sample_count": samples.len(),
        "last_tick": field(last_sample, "tick", "metrics.samples[last]")?,
        "last_cell_count": field(last_sample, "cell_count", "metrics.samples[last]")?,
        "unavailable_metric_count": unavailable_metrics.len(),
    });
    check_json_subtree(&case.id, file, "metrics", golden_metrics, &expected_metrics)?;
    let expected_hash_checks = json!({
        "interval_ticks": case.hash_every,
        "count": sim.checks.len(),
        "last_tick": checks_last.0,
        "last_hash": checks_last.1,
    });
    let golden_hash_checks = field(&golden, "hash_checks", "summary")?;
    check_json_subtree(
        &case.id,
        file,
        "hash_checks",
        golden_hash_checks,
        &expected_hash_checks,
    )?;
    Ok(())
}

#[derive(Serialize)]
struct GenomeRefSerialize {
    role: String,
    path: String,
    source_blake3: String,
    canonical_blake3: String,
    instructions: u64,
    genes: u64,
}

#[derive(Serialize)]
struct LineageFieldsSerialize {
    lineage_nodes: Value,
    genomes: Value,
    births: Value,
    deaths: Value,
    last_birth_tick: Value,
    max_birth_depth: Value,
    median_birth_depth_raw: Value,
    mutation_events: Value,
    replication_starts: Value,
    division_attempts: Value,
}

#[derive(Serialize)]
struct LineagePayloadSerialize {
    genomes: Vec<GenomeRefSerialize>,
    lineage: LineageFieldsSerialize,
}

fn verify_lineage_digest(case: &CaseDef, sim: &SimOutputs, corpus_root: &Path) -> Res<()> {
    let golden_bytes = read_golden(corpus_root, case, "lineage_digest.json")?;
    let golden = parse_json(&golden_bytes, "lineage_digest.json")?;
    let file = "lineage_digest.json";
    let manifest = &sim.manifest;
    check_scalar(
        &case.id,
        file,
        "schema",
        golden.get("schema"),
        &json!("vitagene.scientific-corpus.lineage-digest"),
        None,
    )?;
    check_scalar(
        &case.id,
        file,
        "schema_version",
        golden.get("schema_version"),
        &json!(1),
        None,
    )?;
    check_scalar(
        &case.id,
        file,
        "case",
        golden.get("case"),
        &json!(case.id),
        None,
    )?;
    check_scalar(
        &case.id,
        file,
        "seed",
        golden.get("seed"),
        &json!(case.seed),
        None,
    )?;
    check_scalar(
        &case.id,
        file,
        "ticks",
        golden.get("ticks"),
        &json!(case.ticks),
        None,
    )?;
    for name in ["state_hash", "genesis_digest"] {
        check_scalar(
            &case.id,
            file,
            name,
            golden.get(name),
            field(manifest, name, "manifest")?,
            Some(&case.ticks.to_string()),
        )?;
    }
    let manifest_genomes = field(manifest, "genomes", "manifest")?;
    let golden_genomes = field(&golden, "genomes", "lineage_digest")?;
    check_json_subtree(&case.id, file, "genomes", golden_genomes, manifest_genomes)?;

    let final_summary = field(manifest, "final_summary", "manifest")?;
    let counters = field(manifest, "counters", "manifest")?;
    let expected_lineage = json!({
        "lineage_nodes": field(final_summary, "lineage_nodes", "manifest.final_summary")?,
        "genomes": field(final_summary, "genomes", "manifest.final_summary")?,
        "births": field(final_summary, "births", "manifest.final_summary")?,
        "deaths": field(final_summary, "deaths", "manifest.final_summary")?,
        "last_birth_tick": field(final_summary, "last_birth_tick", "manifest.final_summary")?,
        "max_birth_depth": field(final_summary, "max_birth_depth", "manifest.final_summary")?,
        "median_birth_depth_raw": field(final_summary, "median_birth_depth_raw", "manifest.final_summary")?,
        "mutation_events": field(counters, "mutation_events", "manifest.counters")?,
        "replication_starts": field(counters, "replication_starts", "manifest.counters")?,
        "division_attempts": field(counters, "division_attempts", "manifest.counters")?,
    });
    let golden_lineage = field(&golden, "lineage", "lineage_digest")?;
    check_json_subtree(&case.id, file, "lineage", golden_lineage, &expected_lineage)?;

    let genome_values = as_arr(manifest_genomes, "manifest.genomes")?;
    let mut genomes = Vec::with_capacity(genome_values.len());
    for genome in genome_values {
        genomes.push(GenomeRefSerialize {
            role: field_str(genome, "role", "genome")?,
            path: field_str(genome, "path", "genome")?,
            source_blake3: field_str(genome, "source_blake3", "genome")?,
            canonical_blake3: field_str(genome, "canonical_blake3", "genome")?,
            instructions: field_u64(genome, "instructions", "genome")?,
            genes: field_u64(genome, "genes", "genome")?,
        });
    }
    let payload = LineagePayloadSerialize {
        genomes,
        lineage: LineageFieldsSerialize {
            lineage_nodes: field(final_summary, "lineage_nodes", "manifest.final_summary")?.clone(),
            genomes: field(final_summary, "genomes", "manifest.final_summary")?.clone(),
            births: field(final_summary, "births", "manifest.final_summary")?.clone(),
            deaths: field(final_summary, "deaths", "manifest.final_summary")?.clone(),
            last_birth_tick: field(final_summary, "last_birth_tick", "manifest.final_summary")?
                .clone(),
            max_birth_depth: field(final_summary, "max_birth_depth", "manifest.final_summary")?
                .clone(),
            median_birth_depth_raw: field(
                final_summary,
                "median_birth_depth_raw",
                "manifest.final_summary",
            )?
            .clone(),
            mutation_events: field(counters, "mutation_events", "manifest.counters")?.clone(),
            replication_starts: field(counters, "replication_starts", "manifest.counters")?.clone(),
            division_attempts: field(counters, "division_attempts", "manifest.counters")?.clone(),
        },
    };
    let mut payload_text = serde_json::to_string_pretty(&payload)
        .map_err(|error| format!("failed to serialize lineage payload: {error}"))?;
    payload_text.push('\n');
    let expected_lineage_digest = blake3_hex(payload_text.as_bytes());
    check_scalar(
        &case.id,
        file,
        "lineage_digest",
        golden.get("lineage_digest"),
        &json!(expected_lineage_digest),
        Some(&case.ticks.to_string()),
    )?;

    let mut milestone_text = String::new();
    let mut milestone_ticks = Vec::with_capacity(sim.checks.len());
    for (tick, hash) in &sim.checks {
        milestone_text.push_str(&format!("{tick}:{hash}\n"));
        milestone_ticks.push(*tick);
    }
    let expected_milestone_digest = blake3_hex(milestone_text.as_bytes());
    check_scalar(
        &case.id,
        file,
        "milestone_count",
        golden.get("milestone_count"),
        &json!(sim.checks.len()),
        None,
    )?;
    check_scalar(
        &case.id,
        file,
        "milestone_ticks",
        golden.get("milestone_ticks"),
        &json!(milestone_ticks),
        None,
    )?;
    check_scalar(
        &case.id,
        file,
        "milestone_digest",
        golden.get("milestone_digest"),
        &json!(expected_milestone_digest),
        Some(&case.ticks.to_string()),
    )?;
    Ok(())
}

fn verify_replay_hash_digest(case: &CaseDef, sim: &SimOutputs, corpus_root: &Path) -> Res<()> {
    let golden_bytes = read_golden(corpus_root, case, "replay_hash_digest.json")?;
    let golden = parse_json(&golden_bytes, "replay_hash_digest.json")?;
    let file = "replay_hash_digest.json";
    check_scalar(
        &case.id,
        file,
        "schema",
        golden.get("schema"),
        &json!("vitagene.scientific-corpus.replay-hash-digest"),
        None,
    )?;
    check_scalar(
        &case.id,
        file,
        "schema_version",
        golden.get("schema_version"),
        &json!(1),
        None,
    )?;
    check_scalar(
        &case.id,
        file,
        "case",
        golden.get("case"),
        &json!(case.id),
        None,
    )?;
    check_scalar(
        &case.id,
        file,
        "seed",
        golden.get("seed"),
        &json!(case.seed),
        None,
    )?;
    check_scalar(
        &case.id,
        file,
        "ticks",
        golden.get("ticks"),
        &json!(case.ticks),
        None,
    )?;
    let replay_info = field(&sim.manifest, "replay", "manifest")?;
    let expected_replay = json!({
        "blake3": blake3_hex(&sim.replay_bytes),
        "size_bytes": sim.replay_bytes.len(),
        "total_records": field(replay_info, "total_records", "manifest.replay")?,
        "sealed_segments": field(replay_info, "sealed_segments", "manifest.replay")?,
        "cursor": field(replay_info, "cursor", "manifest.replay")?,
        "next_seq": field(replay_info, "next_seq", "manifest.replay")?,
        "first_tick": field(replay_info, "first_tick", "manifest.replay")?,
        "last_tick": field(replay_info, "last_tick", "manifest.replay")?,
    });
    check_json_subtree(
        &case.id,
        file,
        "replay",
        field(&golden, "replay", "replay_hash_digest")?,
        &expected_replay,
    )?;
    let last = sim.checks.last().expect("checks non-empty");
    let ticks: Vec<u64> = sim.checks.iter().map(|entry| entry.0).collect();
    let expected_checks = json!({
        "blake3": blake3_hex(&sim.hash_checks_bytes),
        "size_bytes": sim.hash_checks_bytes.len(),
        "interval_ticks": case.hash_every,
        "count": sim.checks.len(),
        "ticks": ticks,
        "last_tick": last.0,
        "last_hash": last.1,
        "matches_manifest_state_hash": true,
    });
    check_json_subtree(
        &case.id,
        file,
        "hash_checks",
        field(&golden, "hash_checks", "replay_hash_digest")?,
        &expected_checks,
    )?;
    Ok(())
}

fn verify_checkpoint(
    repo_root: &Path,
    binary: &Path,
    corpus: &CorpusFile,
    case: &CaseDef,
    sim: &SimOutputs,
    work_dir: &Path,
    corpus_root: &Path,
) -> Res<()> {
    let checkpoint = case.checkpoint.as_ref().expect("checkpoint case");
    let checkpoint_dir = work_dir.join("checkpoint");
    let checkpoint_repo = checkpoint_dir.join("checkpoint_repo");
    fs::create_dir_all(&checkpoint_dir)
        .map_err(|error| format!("failed to create checkpoint work dir: {error}"))?;
    let cp = run_simulation(
        repo_root,
        binary,
        &corpus.engine,
        case,
        &checkpoint_dir,
        checkpoint.tick,
        checkpoint.hash_every,
        Some(&checkpoint_repo),
    )?;

    let primary_checkpoint = sim
        .checks
        .iter()
        .find(|entry| entry.0 == checkpoint.tick)
        .ok_or_else(|| {
            format!(
                "case `{}` primary hash checks have no tick {}",
                case.id, checkpoint.tick
            )
        })?;
    if primary_checkpoint.1 != cp.state_hash {
        return Err(format_divergence(
            &case.id,
            "checkpoint_roundtrip.json",
            "checkpoint_state_hash",
            &checkpoint.tick.to_string(),
            &primary_checkpoint.1,
            &cp.state_hash,
        ));
    }

    let artifacts_path = checkpoint_dir.join("artifacts.json");
    let artifacts = parse_json(
        &fs::read(&artifacts_path)
            .map_err(|error| format!("failed to read checkpoint artifacts report: {error}"))?,
        "checkpoint artifacts",
    )?;
    let checkpoint_ref = field(&artifacts, "checkpoint", "checkpoint artifacts")?;
    let checkpoint_id = field_str(checkpoint_ref, "checkpoint_id", "checkpoint ref")?;
    let checkpoint_ref_state_hash = field_str(checkpoint_ref, "state_hash", "checkpoint ref")?;
    let checkpoint_manifest_state_hash =
        field_str(checkpoint_ref, "manifest_state_hash", "checkpoint ref")?;
    let snapshot_schema_version =
        field_u64(checkpoint_ref, "snapshot_schema_version", "checkpoint ref")?;
    let checkpoint_ref_tick = field_u64(checkpoint_ref, "tick", "checkpoint ref")?;
    if checkpoint_ref_tick != checkpoint.tick
        || checkpoint_ref_state_hash != cp.state_hash
        || snapshot_schema_version != 2
    {
        return Err(format!(
            "case `{}` checkpoint reference metadata does not match checkpoint run",
            case.id
        ));
    }

    let verify_report_path = checkpoint_dir.join("verify_report.json");
    let verify_args = vec![
        "--verify-artifacts".to_owned(),
        artifacts_path.to_string_lossy().into_owned(),
        "--verify-report".to_owned(),
        verify_report_path.to_string_lossy().into_owned(),
    ];
    run_headless(
        repo_root,
        binary,
        &verify_args,
        &format!("case `{}` verify-artifacts", case.id),
    )?;
    let verify_report = parse_json(
        &fs::read(&verify_report_path)
            .map_err(|error| format!("failed to read verify report: {error}"))?,
        "verify report",
    )?;
    if field_str(&verify_report, "schema", "verify report")? != "vitagene.verify-report"
        || field_u64(&verify_report, "schema_version", "verify report")? != 1
        || field_str(&verify_report, "status", "verify report")? != "ok"
        || !as_arr(
            field(&verify_report, "failures", "verify report")?,
            "verify report.failures",
        )?
        .is_empty()
        || field_str(&verify_report, "restored_state_hash", "verify report")? != cp.state_hash
        || field_str(&verify_report, "checkpoint_id", "verify report")? != checkpoint_id
    {
        return Err(format!(
            "case `{}` --verify-artifacts checkpoint restore failed",
            case.id
        ));
    }

    let continuation_report_path = checkpoint_dir.join("continuation_report.json");
    let continuation_hashes_path = checkpoint_dir.join("continuation_hash_checks.json");
    let continuation_args = vec![
        "replay".to_owned(),
        "--checkpoint".to_owned(),
        checkpoint_repo.to_string_lossy().into_owned(),
        "--ticks".to_owned(),
        case.ticks.to_string(),
        "--hash-checks".to_owned(),
        sim.hash_checks_path.to_string_lossy().into_owned(),
        "--hash-every".to_owned(),
        case.hash_every.to_string(),
        "--hash-checks-out".to_owned(),
        continuation_hashes_path.to_string_lossy().into_owned(),
        "--json-out".to_owned(),
        continuation_report_path.to_string_lossy().into_owned(),
    ];
    run_headless(
        repo_root,
        binary,
        &continuation_args,
        &format!("case `{}` checkpoint continuation", case.id),
    )?;
    let continuation_report = parse_json(
        &fs::read(&continuation_report_path)
            .map_err(|error| format!("failed to read continuation report: {error}"))?,
        "continuation report",
    )?;
    let continuation_checks_bytes = fs::read(&continuation_hashes_path)
        .map_err(|error| format!("failed to read continuation hash checks: {error}"))?;
    let continuation_checks = parse_json(&continuation_checks_bytes, "continuation hash checks")?;
    let continuation_check_array = as_arr(
        field(&continuation_checks, "checks", "continuation hash checks")?,
        "continuation hash checks.checks",
    )?;
    let expected_continuation_entries: Vec<(u64, String)> = sim
        .checks
        .iter()
        .filter(|entry| entry.0 >= checkpoint.tick)
        .cloned()
        .collect();
    let mut actual_continuation_entries = Vec::with_capacity(continuation_check_array.len());
    for check in continuation_check_array {
        actual_continuation_entries.push((
            field_u64(check, "tick", "continuation check")?,
            field_str(check, "hash", "continuation check")?,
        ));
    }
    if actual_continuation_entries != expected_continuation_entries {
        return Err(format!(
            "case `{}` continuation hash checks differ from primary subset at/after checkpoint tick",
            case.id
        ));
    }
    if field_str(&continuation_report, "schema", "continuation report")? != "vitagene.replay-report"
        || field_u64(
            &continuation_report,
            "schema_version",
            "continuation report",
        )? != 1
        || field_str(&continuation_report, "status", "continuation report")? != "compatible"
        || !field_bool(&continuation_report, "compatible", "continuation report")?
        || field_u64(&continuation_report, "start_tick", "continuation report")? != checkpoint.tick
        || field_u64(&continuation_report, "end_tick", "continuation report")? != case.ticks
        || field_str(
            &continuation_report,
            "final_state_hash",
            "continuation report",
        )? != sim.state_hash
        || field_u64(
            &continuation_report,
            "hash_mismatch_count",
            "continuation report",
        )? != 0
        || continuation_report
            .get("first_mismatching_check")
            .is_some_and(|value| !value.is_null())
    {
        return Err(format!(
            "case `{}` checkpoint continuation did not reproduce the direct state hash",
            case.id
        ));
    }
    let compatibility = field(&continuation_report, "compatibility", "continuation report")?;
    let compatibility_mode = field_str(compatibility, "mode", "continuation report.compatibility")?;

    let golden_bytes = read_golden(corpus_root, case, "checkpoint_roundtrip.json")?;
    let golden = parse_json(&golden_bytes, "checkpoint_roundtrip.json")?;
    let file = "checkpoint_roundtrip.json";
    let expected_simple = [
        (
            "schema",
            json!("vitagene.scientific-corpus.checkpoint-roundtrip"),
        ),
        ("schema_version", json!(1)),
        ("case", json!(case.id)),
        ("scenario", json!(case.scenario)),
        ("genome", json!(case.genome)),
        ("seed", json!(case.seed)),
        ("ticks", json!(case.ticks)),
        ("checkpoint_tick", json!(checkpoint.tick)),
        ("checkpoint_id", json!(checkpoint_id)),
        ("checkpoint_state_hash", json!(cp.state_hash)),
        (
            "checkpoint_manifest_state_hash",
            json!(checkpoint_manifest_state_hash),
        ),
        ("snapshot_schema_version", json!(snapshot_schema_version)),
        ("verify_status", json!("ok")),
        ("verify_restored_state_hash", json!(cp.state_hash)),
        ("direct_state_hash", json!(sim.state_hash)),
        (
            "restored_state_hash",
            json!(field_str(
                &continuation_report,
                "final_state_hash",
                "continuation report"
            )?),
        ),
        ("roundtrip_matches", json!(true)),
    ];
    for (name, fresh) in expected_simple {
        check_scalar(
            &case.id,
            file,
            name,
            golden.get(name),
            &fresh,
            Some(&case.ticks.to_string()),
        )?;
    }
    let expected_continuation = json!({
        "replay_status": field(&continuation_report, "status", "continuation report")?,
        "replay_compatible": true,
        "start_tick": field(&continuation_report, "start_tick", "continuation report")?,
        "end_tick": field(&continuation_report, "end_tick", "continuation report")?,
        "replayed_ticks": field(&continuation_report, "replayed_ticks", "continuation report")?,
        "expected_check_count": field(&continuation_report, "expected_check_count", "continuation report")?,
        "actual_check_count": field(&continuation_report, "actual_check_count", "continuation report")?,
        "compared_check_count": field(&continuation_report, "compared_check_count", "continuation report")?,
        "matching_check_count": field(&continuation_report, "matching_check_count", "continuation report")?,
        "hash_mismatch_count": field(&continuation_report, "hash_mismatch_count", "continuation report")?,
        "ignored_prefix_check_count": field(&continuation_report, "ignored_prefix_check_count", "continuation report")?,
        "compatibility_mode": compatibility_mode,
        "hash_checks_blake3": blake3_hex(&continuation_checks_bytes),
        "hash_checks_size_bytes": continuation_checks_bytes.len(),
    });
    check_json_subtree(
        &case.id,
        file,
        "continuation",
        field(&golden, "continuation", "checkpoint_roundtrip")?,
        &expected_continuation,
    )?;
    Ok(())
}

fn verify_case(
    repo_root: &Path,
    corpus_root: &Path,
    binary: &Path,
    corpus: &CorpusFile,
    case: &CaseDef,
    work_dir: &Path,
    raw_outputs: &mut BTreeMap<String, Vec<u8>>,
) -> Res<()> {
    let sim = run_simulation(
        repo_root,
        binary,
        &corpus.engine,
        case,
        work_dir,
        case.ticks,
        case.hash_every,
        None,
    )?;
    raw_outputs.insert(
        format!("{}/manifest.json", case.id),
        sim.manifest_bytes.clone(),
    );
    raw_outputs.insert(
        format!("{}/metrics.json", case.id),
        sim.metrics_bytes.clone(),
    );
    raw_outputs.insert(
        format!("{}/replay.jsonl", case.id),
        sim.replay_bytes.clone(),
    );
    raw_outputs.insert(
        format!("{}/hash_checks.json", case.id),
        sim.hash_checks_bytes.clone(),
    );

    let golden_manifest = read_golden(corpus_root, case, "run_manifest.json")?;
    compare_artifact_bytes(
        &case.id,
        "run_manifest.json",
        &golden_manifest,
        &sim.manifest_bytes,
    )?;
    let golden_metrics = read_golden(corpus_root, case, "metrics.json")?;
    compare_artifact_bytes(
        &case.id,
        "metrics.json",
        &golden_metrics,
        &sim.metrics_bytes,
    )?;

    verify_summary(case, &sim, corpus_root)?;
    verify_lineage_digest(case, &sim, corpus_root)?;
    verify_replay_hash_digest(case, &sim, corpus_root)?;
    if case.checkpoint.is_some() {
        verify_checkpoint(repo_root, binary, corpus, case, &sim, work_dir, corpus_root)?;
    }
    Ok(())
}

fn verify_corpus(repo_root: &Path, corpus_root: &Path, binary: &Path) -> Res<RawDigests> {
    let corpus_bytes = fs::read(corpus_root.join("corpus.json"))
        .map_err(|error| format!("failed to read corpus.json: {error}"))?;
    let corpus: CorpusFile = serde_json::from_slice(&corpus_bytes)
        .map_err(|error| format!("failed to parse corpus.json: {error}"))?;
    validate_corpus(repo_root, corpus_root, &corpus)?;
    validate_golden_index(corpus_root, &corpus)?;

    let temp =
        tempfile::tempdir().map_err(|error| format!("failed to create temp dir: {error}"))?;
    let mut raw_outputs = BTreeMap::new();
    let mut artifacts = 0usize;
    for case in &corpus.cases {
        let work_dir = temp.path().join(&case.id);
        verify_case(
            repo_root,
            corpus_root,
            binary,
            &corpus,
            case,
            &work_dir,
            &mut raw_outputs,
        )?;
        artifacts += expected_artifact_names(case).len();
    }
    Ok(RawDigests {
        cases: corpus.cases.len(),
        artifacts,
        raw_outputs,
    })
}

fn hash_tree(dir: &Path) -> Res<BTreeMap<String, String>> {
    let mut hashes = BTreeMap::new();
    for file in walk_files(dir)? {
        let rel = relative_forward_slash(dir, &file)?;
        hashes.insert(
            rel,
            blake3_hex(&fs::read(&file).map_err(|error| error.to_string())?),
        );
    }
    Ok(hashes)
}

fn copy_dir(src: &Path, dst: &Path) -> Res<()> {
    fs::create_dir_all(dst)
        .map_err(|error| format!("failed to create `{}`: {error}", dst.display()))?;
    for entry in
        fs::read_dir(src).map_err(|error| format!("failed to read `{}`: {error}", src.display()))?
    {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir(&path, &target)?;
        } else {
            fs::copy(&path, &target)
                .map_err(|error| format!("failed to copy `{}`: {error}", path.display()))?;
        }
    }
    Ok(())
}

fn temp_corpus_copy() -> Res<(tempfile::TempDir, PathBuf)> {
    let temp =
        tempfile::tempdir().map_err(|error| format!("failed to create temp dir: {error}"))?;
    let root = repo_root();
    let copy = temp.path().join("scientific-corpus");
    copy_dir(&root.join(CORPUS_REL), &copy)?;
    Ok((temp, copy))
}

fn update_temp_hashes_line(corpus_copy: &Path, rel_path: &str, new_hash: &str) -> Res<()> {
    let path = corpus_copy.join("hashes.blake3");
    let text = fs::read_to_string(&path).map_err(|error| error.to_string())?;
    let mut replaced = false;
    let mut lines = Vec::new();
    for line in text.lines() {
        if line.len() >= 66 && &line[66..] == rel_path {
            lines.push(format!("{new_hash}  {rel_path}"));
            replaced = true;
        } else {
            lines.push(line.to_owned());
        }
    }
    if !replaced {
        return Err(format!("hashes.blake3 did not contain `{rel_path}`"));
    }
    fs::write(&path, format!("{}\n", lines.join("\n"))).map_err(|error| error.to_string())
}

fn update_temp_corpus_artifact(
    corpus_copy: &Path,
    case_id: &str,
    artifact_path: &str,
    new_hash: &str,
    new_size: u64,
) -> Res<()> {
    let path = corpus_copy.join("corpus.json");
    let mut value: Value =
        serde_json::from_slice(&fs::read(&path).map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?;
    let cases = value
        .get_mut("cases")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| "corpus.cases missing".to_owned())?;
    let case = cases
        .iter_mut()
        .find(|case| case.get("id").and_then(Value::as_str) == Some(case_id))
        .ok_or_else(|| format!("case `{case_id}` not found"))?;
    let artifacts = case
        .get_mut("artifacts")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| format!("case `{case_id}` artifacts missing"))?;
    let artifact = artifacts
        .iter_mut()
        .find(|artifact| artifact.get("path").and_then(Value::as_str) == Some(artifact_path))
        .ok_or_else(|| format!("artifact `{artifact_path}` not found"))?;
    artifact["blake3"] = json!(new_hash);
    artifact["size_bytes"] = json!(new_size);
    let mut text = serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?;
    text.push('\n');
    fs::write(&path, text).map_err(|error| error.to_string())
}

#[test]
fn scientific_corpus_goldens_pass_within_budget_and_are_deterministic() {
    let root = repo_root();
    let binary = headless_binary();
    let corpus_root = root.join(CORPUS_REL);
    let lod_before = hash_tree(&root.join("apps/headless/tests/golden")).expect("hash LOD goldens");

    let started = Instant::now();
    let first = verify_corpus(&root, &corpus_root, &binary).expect("scientific corpus must pass");
    let elapsed = started.elapsed();
    assert!(first.cases >= 5, "corpus must pin at least 5 cases");
    assert_eq!(
        first.artifacts, 46,
        "9 cases x 5 (+1 checkpoint) golden artifacts"
    );
    assert!(
        elapsed < Duration::from_secs(60),
        "corpus check must fit the <=60s debug budget, took {:?}",
        elapsed
    );
    eprintln!(
        "scientific corpus: {} cases, {} artifacts in {:?} (debug single-thread budget 60s)",
        first.cases, first.artifacts, elapsed
    );

    let second = verify_corpus(&root, &corpus_root, &binary)
        .expect("second scientific corpus pass must also pass");
    assert_eq!(
        first.raw_outputs, second.raw_outputs,
        "repeated runs must produce identical bytes"
    );

    let lod_after = hash_tree(&root.join("apps/headless/tests/golden")).expect("hash LOD goldens");
    assert_eq!(
        lod_before, lod_after,
        "existing LOD golden fixtures must remain untouched"
    );
}

#[test]
fn scientific_corpus_reports_first_divergence_for_changed_golden_and_hash() {
    let root = repo_root();
    let binary = headless_binary();

    // 1. Mutate a golden metrics field and update both index copies, as if a
    //    regression or mistaken bless had updated golden+hashes together.
    let (_guard, corpus_copy) = temp_corpus_copy().expect("temp corpus copy");
    let metrics_path = corpus_copy.join("goldens/g0_genesis_division/metrics.json");
    let mut metrics: Value =
        serde_json::from_slice(&fs::read(&metrics_path).expect("read golden metrics"))
            .expect("parse golden metrics");
    metrics["samples"][0]["cell_count"] = json!(999);
    let mut metrics_text = serde_json::to_string_pretty(&metrics).expect("serialize metrics");
    metrics_text.push('\n');
    let metrics_bytes = metrics_text.into_bytes();
    let new_hash = blake3_hex(&metrics_bytes);
    fs::write(&metrics_path, &metrics_bytes).expect("write mutated metrics");
    update_temp_hashes_line(
        &corpus_copy,
        "goldens/g0_genesis_division/metrics.json",
        &new_hash,
    )
    .expect("update temp hashes");
    update_temp_corpus_artifact(
        &corpus_copy,
        "g0_genesis_division",
        "metrics.json",
        &new_hash,
        metrics_bytes.len() as u64,
    )
    .expect("update temp corpus artifact");

    let error = verify_corpus(&root, &corpus_copy, &binary).expect_err("mutated golden must fail");
    for needle in [
        "first divergence:",
        "case=g0_genesis_division",
        "file=metrics.json",
        "field=samples[0].cell_count",
        "tick=60",
        "expected=999",
        "actual=8",
    ] {
        assert!(
            error.contains(needle),
            "first-divergence error missing `{needle}`:\n{error}"
        );
    }

    // 2. Mutate a golden file without updating hashes.blake3: the index check
    //    must fail and report expected/actual hashes.
    let (_guard2, corpus_copy2) = temp_corpus_copy().expect("temp corpus copy 2");
    let summary_path = corpus_copy2.join("goldens/dark_starvation_extinction/summary.json");
    let mut bytes = fs::read(&summary_path).expect("read golden summary");
    bytes.push(b'\n');
    fs::write(&summary_path, bytes).expect("write mutated summary");
    let error = verify_corpus(&root, &corpus_copy2, &binary)
        .expect_err("changed golden without index update must fail");
    assert!(
        error
            .contains("golden hash mismatch for `goldens/dark_starvation_extinction/summary.json`"),
        "hash mismatch error unexpected:\n{error}"
    );
    assert!(
        error.contains("expected=") && error.contains("actual="),
        "hash mismatch must contain expected/actual:\n{error}"
    );
}

#[test]
fn scientific_corpus_rejects_unindexed_cases_seeds_scenarios_and_inputs() {
    let root = repo_root();
    let binary = headless_binary();

    // New case without artifact index/golden entries.
    let (_guard, corpus_copy) = temp_corpus_copy().expect("temp corpus copy");
    let corpus_path = corpus_copy.join("corpus.json");
    let mut corpus: Value = serde_json::from_slice(&fs::read(&corpus_path).expect("read corpus"))
        .expect("parse corpus");
    corpus["cases"]
        .as_array_mut()
        .expect("cases array")
        .push(json!({
            "id": "zz_unindexed_case",
            "description": "synthetic unindexed case",
            "scenario": "assets/scenarios/genesis_phototroph.json",
            "genome": "assets/genomes/reference/g0_phototroph.asm",
            "seed": 42,
            "ticks": 20,
            "hash_every": 10,
            "args": [],
            "artifacts": []
        }));
    let mut text = serde_json::to_string_pretty(&corpus).expect("serialize corpus");
    text.push('\n');
    fs::write(&corpus_path, text).expect("write corpus");
    let error = verify_corpus(&root, &corpus_copy, &binary).expect_err("new case must be rejected");
    assert!(
        error.contains("zz_unindexed_case"),
        "unindexed case error must name the case:\n{error}"
    );
    assert!(
        error.contains("artifact") || error.contains("golden") || error.contains("hashes.blake3"),
        "unindexed case error must mention missing index/artifact:\n{error}"
    );

    // New seed not listed in seeds[].
    let (_guard2, corpus_copy2) = temp_corpus_copy().expect("temp corpus copy 2");
    let corpus_path2 = corpus_copy2.join("corpus.json");
    let mut corpus2: Value = serde_json::from_slice(&fs::read(&corpus_path2).expect("read corpus"))
        .expect("parse corpus");
    corpus2["cases"]
        .as_array_mut()
        .expect("cases array")
        .push(json!({
            "id": "zz_new_seed",
            "description": "synthetic unindexed seed",
            "scenario": "assets/scenarios/genesis_phototroph.json",
            "genome": "assets/genomes/reference/g0_phototroph.asm",
            "seed": 999,
            "ticks": 20,
            "hash_every": 10,
            "args": [],
            "artifacts": []
        }));
    let mut text2 = serde_json::to_string_pretty(&corpus2).expect("serialize corpus");
    text2.push('\n');
    fs::write(&corpus_path2, text2).expect("write corpus");
    let error =
        verify_corpus(&root, &corpus_copy2, &binary).expect_err("new seed must be rejected");
    assert!(
        error.contains("999") && error.contains("seeds"),
        "unindexed seed error unexpected:\n{error}"
    );

    // New scenario input file not listed in inputs[].
    let (_guard3, corpus_copy3) = temp_corpus_copy().expect("temp corpus copy 3");
    let extra_input = corpus_copy3.join("inputs/extra_unindexed.json");
    fs::copy(
        root.join("tests/scientific-corpus/inputs/g2_detritivore_short.json"),
        &extra_input,
    )
    .expect("copy extra input");
    let error =
        verify_corpus(&root, &corpus_copy3, &binary).expect_err("unindexed input must be rejected");
    assert!(
        error.contains("unindexed corpus input file")
            && error.contains("tests/scientific-corpus/inputs/extra_unindexed.json"),
        "unindexed input error unexpected:\n{error}"
    );

    // Scenario path referenced by a case but not declared in inputs[].
    let (_guard4, corpus_copy4) = temp_corpus_copy().expect("temp corpus copy 4");
    let corpus_path4 = corpus_copy4.join("corpus.json");
    let mut corpus4: Value = serde_json::from_slice(&fs::read(&corpus_path4).expect("read corpus"))
        .expect("parse corpus");
    corpus4["cases"]
        .as_array_mut()
        .expect("cases array")
        .push(json!({
            "id": "zz_new_scenario",
            "description": "synthetic unindexed scenario",
            "scenario": "tests/scientific-corpus/inputs/not_in_inputs.json",
            "genome": "assets/genomes/reference/g0_phototroph.asm",
            "seed": 42,
            "ticks": 20,
            "hash_every": 10,
            "args": [],
            "artifacts": []
        }));
    let mut text4 = serde_json::to_string_pretty(&corpus4).expect("serialize corpus");
    text4.push('\n');
    fs::write(&corpus_path4, text4).expect("write corpus");
    let error =
        verify_corpus(&root, &corpus_copy4, &binary).expect_err("new scenario must be rejected");
    assert!(
        error.contains("not_in_inputs.json") && error.contains("inputs"),
        "unindexed scenario error unexpected:\n{error}"
    );
}

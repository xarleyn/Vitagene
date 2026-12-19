//! Shared argument parsing, error policy and world resolution for the
//! offline store maintenance CLI.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use vitagene_persistence::{BranchInfo, CheckpointSummary, PersistenceError, WorldRepository};
use vitagene_protocol::{BranchId, CheckpointId};

#[derive(Debug, Clone)]
pub(crate) enum MaintenanceError {
    /// Argument/usage error: exit code 2.
    Usage(String),
    /// Operational failure: exit code 1.
    Failed(String),
}

impl From<PersistenceError> for MaintenanceError {
    fn from(error: PersistenceError) -> Self {
        Self::Failed(error.to_string())
    }
}

pub(crate) fn usage(message: impl Into<String>) -> MaintenanceError {
    MaintenanceError::Usage(message.into())
}

pub(crate) fn failed(message: impl Into<String>) -> MaintenanceError {
    MaintenanceError::Failed(message.into())
}

pub(crate) type MaintResult<T> = Result<T, MaintenanceError>;

/// Globally accepted flags for every maintenance subcommand.
#[derive(Debug, Default, Clone)]
pub(crate) struct Globals {
    pub data_dir: Option<String>,
    pub json: bool,
    pub help: bool,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct Parsed {
    pub globals: Globals,
    pub values: BTreeMap<String, Vec<String>>,
    pub flags: BTreeSet<String>,
    pub positionals: Vec<String>,
}

impl Parsed {
    pub(crate) fn value(&self, flag: &str) -> Option<&str> {
        self.values
            .get(flag)
            .and_then(|values| values.last())
            .map(String::as_str)
    }

    pub(crate) fn values(&self, flag: &str) -> &[String] {
        self.values.get(flag).map(Vec::as_slice).unwrap_or(&[])
    }

    pub(crate) fn has(&self, flag: &str) -> bool {
        self.flags.contains(flag)
    }

    pub(crate) fn require_value(&self, flag: &str) -> MaintResult<&str> {
        self.value(flag)
            .ok_or_else(|| usage(format!("missing required option {flag}")))
    }

    pub(crate) fn require_world(&self) -> MaintResult<&str> {
        self.require_value("--world")
    }
}

/// Parse `--flag value` pairs, boolean flags and optional positionals.
/// Unknown flags and missing values are usage errors (exit code 2).
pub(crate) fn parse_flags(
    args: &[String],
    value_flags: &[&str],
    bool_flags: &[&str],
    repeatable: &[&str],
    allow_positionals: bool,
) -> MaintResult<Parsed> {
    let mut parsed = Parsed::default();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--help" || arg == "-h" {
            parsed.globals.help = true;
            continue;
        }
        if arg == "--json" {
            parsed.globals.json = true;
            continue;
        }
        if arg == "--data-dir" {
            let value = iter
                .next()
                .ok_or_else(|| usage("missing value for --data-dir"))?;
            parsed.globals.data_dir = Some(value.clone());
            continue;
        }
        if let Some((flag, inline)) = arg.split_once('=') {
            if value_flags.contains(&flag) {
                if !repeatable.contains(&flag) && parsed.values.contains_key(flag) {
                    return Err(usage(format!("option {flag} specified more than once")));
                }
                parsed
                    .values
                    .entry(flag.to_owned())
                    .or_default()
                    .push(inline.to_owned());
                continue;
            }
            return Err(usage(format!("unknown argument `{arg}` (try --help)")));
        }
        if value_flags.contains(&arg.as_str()) {
            if !repeatable.contains(&arg.as_str()) && parsed.values.contains_key(arg) {
                return Err(usage(format!("option {arg} specified more than once")));
            }
            let value = iter
                .next()
                .ok_or_else(|| usage(format!("missing value for {arg}")))?;
            parsed
                .values
                .entry(arg.clone())
                .or_default()
                .push(value.clone());
            continue;
        }
        if bool_flags.contains(&arg.as_str()) {
            parsed.flags.insert(arg.clone());
            continue;
        }
        if arg.starts_with('-') {
            return Err(usage(format!("unknown argument `{arg}` (try --help)")));
        }
        if !allow_positionals {
            return Err(usage(format!("unexpected positional argument `{arg}`")));
        }
        parsed.positionals.push(arg.clone());
    }
    Ok(parsed)
}

pub(crate) fn parse_u64(value: &str, flag: &str) -> MaintResult<u64> {
    value.parse::<u64>().map_err(|_| {
        usage(format!(
            "invalid value `{value}` for {flag}: expected unsigned integer"
        ))
    })
}

pub(crate) fn parse_i64(value: &str, flag: &str) -> MaintResult<i64> {
    value.parse::<i64>().map_err(|_| {
        usage(format!(
            "invalid value `{value}` for {flag}: expected integer"
        ))
    })
}

pub(crate) fn parse_bool(value: &str, flag: &str) -> MaintResult<bool> {
    match value {
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" => Ok(false),
        other => Err(usage(format!(
            "invalid value `{other}` for {flag}: expected true or false"
        ))),
    }
}

pub(crate) fn default_data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("VITAGENE_DATA_DIR")
        && !dir.is_empty()
    {
        return PathBuf::from(dir);
    }
    if let Some(base) = std::env::var_os("LOCALAPPDATA")
        && !base.is_empty()
    {
        return PathBuf::from(base).join("Vitagene");
    }
    if let Some(base) = std::env::var_os("XDG_DATA_HOME")
        && !base.is_empty()
    {
        return PathBuf::from(base).join("Vitagene");
    }
    std::env::temp_dir().join("Vitagene")
}

pub(crate) fn data_root(parsed: &Parsed) -> PathBuf {
    parsed
        .globals
        .data_dir
        .as_deref()
        .map(PathBuf::from)
        .unwrap_or_else(default_data_dir)
}

fn is_hex_of_len(value: &str, len: usize) -> bool {
    value.len() == len && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Resolve `--world <selector>`: an existing directory path (or path-like
/// value) is used directly; a 32-hex world id resolves to
/// `<data-dir>/worlds/<id-hex>`.
pub(crate) fn resolve_world_dir(selector: &str, parsed: &Parsed) -> MaintResult<PathBuf> {
    let path_like = selector.contains('/')
        || selector.contains('\\')
        || selector.starts_with('.')
        || selector.contains(':');
    if path_like {
        let path = PathBuf::from(selector);
        return Ok(path);
    }
    if is_hex_of_len(selector, 32) {
        return Ok(data_root(parsed)
            .join("worlds")
            .join(selector.to_ascii_lowercase()));
    }
    let candidate = Path::new(selector);
    if candidate.is_dir() {
        return Ok(candidate.to_path_buf());
    }
    Err(usage(format!(
        "invalid --world `{selector}`: expected a 32-hex world id or a repository directory path"
    )))
}

pub(crate) fn open_repo(selector: &str, parsed: &Parsed) -> MaintResult<WorldRepository> {
    let dir = resolve_world_dir(selector, parsed)?;
    if !dir.is_dir() {
        return Err(failed(format!(
            "world repository not found at {}",
            dir.display()
        )));
    }
    WorldRepository::open(&dir).map_err(|error| {
        failed(format!(
            "failed to open world repository `{}`: {error}",
            dir.display()
        ))
    })
}

/// Resolve a checkpoint id from an exact 64-hex id, a unique hex prefix
/// (>= 8 chars), or a unique checkpoint tag.
pub(crate) fn resolve_checkpoint(
    repo: &WorldRepository,
    selector: &str,
) -> MaintResult<CheckpointId> {
    if let Ok(id) = CheckpointId::from_hex(selector) {
        return Ok(id);
    }
    let rows = repo.catalog().checkpoint_rows()?;
    let lower = selector.to_ascii_lowercase();
    if lower.len() >= 8 && lower.bytes().all(|b| b.is_ascii_hexdigit()) {
        let matches: Vec<CheckpointId> = rows
            .iter()
            .filter(|row| row.id.to_hex().starts_with(&lower))
            .map(|row| row.id)
            .collect();
        if matches.len() == 1 {
            return Ok(matches[0]);
        }
        if matches.len() > 1 {
            return Err(failed(format!(
                "checkpoint prefix `{selector}` is ambiguous ({} matches)",
                matches.len()
            )));
        }
    }
    let all_tags = repo.catalog().all_tags()?;
    let tag_matches: Vec<CheckpointId> = all_tags
        .iter()
        .filter(|(_, tags)| tags.iter().any(|tag| tag == selector))
        .map(|(id, _)| *id)
        .collect();
    if tag_matches.len() == 1 {
        return Ok(tag_matches[0]);
    }
    if tag_matches.len() > 1 {
        return Err(failed(format!(
            "checkpoint tag `{selector}` is ambiguous ({} matches)",
            tag_matches.len()
        )));
    }
    Err(failed(format!("checkpoint `{selector}` not found")))
}

/// Resolve a branch selector: 32-hex branch id or branch name.
pub(crate) fn resolve_branch(repo: &WorldRepository, selector: &str) -> MaintResult<BranchInfo> {
    let branches = repo.list_branches()?;
    if let Ok(id) = BranchId::from_hex(selector)
        && let Some(branch) = branches.iter().find(|branch| branch.id == id)
    {
        return Ok(branch.clone());
    }
    let matches: Vec<&BranchInfo> = branches
        .iter()
        .filter(|branch| branch.name == selector)
        .collect();
    match matches.len() {
        1 => Ok(matches[0].clone()),
        0 => Err(failed(format!("branch `{selector}` not found"))),
        _ => Err(failed(format!("branch name `{selector}` is ambiguous"))),
    }
}

pub(crate) fn emit_json(value: &Value) -> MaintResult<()> {
    let mut text = serde_json::to_string_pretty(value)
        .map_err(|error| failed(format!("failed to serialize JSON output: {error}")))?;
    text.push('\n');
    print!("{text}");
    Ok(())
}

pub(crate) fn print_output(
    value: &Value,
    json_mode: bool,
    human: impl FnOnce(),
) -> MaintResult<()> {
    if json_mode {
        emit_json(value)
    } else {
        human();
        Ok(())
    }
}

pub(crate) fn checkpoint_json(summary: &CheckpointSummary) -> Value {
    json!({
        "checkpoint_id": summary.id.to_hex(),
        "world_id": summary.world_id.to_hex(),
        "branch_id": summary.branch_id.to_hex(),
        "parent_id": summary.parent_id.map(|id| id.to_hex()),
        "tick": summary.tick,
        "created_at": summary.created_at,
        "state_hash": summary.state_hash.to_hex(),
        "status": summary.status.as_str(),
        "pinned": summary.pinned,
        "tags": summary.tags,
        "reasons": summary.reasons.iter().map(|reason| reason.name()).collect::<Vec<_>>(),
    })
}

pub(crate) fn branch_json(branch: &BranchInfo) -> Value {
    json!({
        "branch_id": branch.id.to_hex(),
        "world_id": branch.world_id.to_hex(),
        "name": branch.name,
        "head_checkpoint": branch.head_checkpoint.map(|id| id.to_hex()),
        "fork_checkpoint": branch.fork_checkpoint.map(|id| id.to_hex()),
        "created_at": branch.created_at,
    })
}

pub(crate) fn checkpoint_reason_from_str(
    value: &str,
) -> MaintResult<vitagene_protocol::CheckpointReason> {
    for reason in vitagene_protocol::CheckpointReason::ALL {
        if reason.name() == value {
            return Ok(reason);
        }
    }
    if let Ok(code) = value.parse::<u16>()
        && let Ok(reason) = vitagene_protocol::CheckpointReason::from_u16(code)
    {
        return Ok(reason);
    }
    Err(usage(format!(
        "invalid checkpoint reason `{value}`: expected one of manual, autosave, generation, milestone, fork, population_crash, extinction, user_intervention, branch_fork"
    )))
}

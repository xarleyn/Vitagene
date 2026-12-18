//! Environment and engine metadata capture for the JSON report.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::report::{EngineInfo, Environment};

/// Environment variable carrying pre-probed environment JSON to child runs.
pub const ENV_JSON_ENV_VAR: &str = "VITAGENE_BENCH_ENVIRONMENT_JSON";

/// Captures process environment metadata. Never fails: unavailable values are
/// represented as `None` / `"unavailable"` rather than guessed.
pub fn probe_environment(background_load_notes: &str) -> Environment {
    let rustc = probe_rustc_version();
    let cargo_profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    }
    .to_owned();
    let lock_version = |name: &str| read_lock_package_version(name);
    let wgpu_version = lock_version("wgpu");
    let wgpu_backend = std::env::var("WGPU_BACKEND")
        .ok()
        .filter(|value| !value.trim().is_empty());

    #[cfg(windows)]
    let platform = probe_windows();
    #[cfg(target_os = "linux")]
    let platform = probe_linux();
    #[cfg(not(any(windows, target_os = "linux")))]
    let platform = PlatformFacts::default();

    Environment {
        cpu: platform.cpu.unwrap_or_else(|| "unavailable".to_owned()),
        cores_physical: platform.cores_physical,
        cores_logical: platform.cores_logical,
        ram_bytes: platform.ram_bytes,
        gpu: platform.gpu,
        gpu_driver: platform.gpu_driver,
        os: platform
            .os
            .unwrap_or_else(|| format!("{} (uname unknown)", std::env::consts::OS)),
        power_plan: platform.power_plan,
        rustc,
        cargo_profile,
        wgpu_version,
        wgpu_backend,
        background_load_notes: background_load_notes.to_owned(),
    }
}

/// Loads an `Environment` JSON file (`--environment-json`).
pub fn load_environment_json(path: &Path) -> Result<Environment, String> {
    let text = std::fs::read_to_string(path).map_err(|error| {
        format!(
            "failed to read environment JSON `{}`: {error}",
            path.display()
        )
    })?;
    serde_json::from_str(&text).map_err(|error| {
        format!(
            "failed to parse environment JSON `{}`: {error}",
            path.display()
        )
    })
}

/// Loads environment metadata from the driver environment variable, if set.
pub fn load_environment_from_env() -> Option<Environment> {
    let text = std::env::var(ENV_JSON_ENV_VAR).ok()?;
    serde_json::from_str(&text).ok()
}

/// Captures engine metadata (build label, ISA version, state hash algorithm,
/// Cargo.lock digest).
pub fn probe_engine() -> EngineInfo {
    EngineInfo {
        engine_build: format!("vitagene-bench {}", env!("CARGO_PKG_VERSION")),
        isa_version: vitagene_genome::ISA_VERSION,
        ruleset_hash: None,
        state_hash_algorithm: "blake3-256".to_owned(),
        cargo_lock_blake3: cargo_lock_digest(),
    }
}

/// Best-effort current git commit (`git rev-parse HEAD`), or `None`.
pub fn probe_git_commit() -> Option<String> {
    let output = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if text.is_empty() { None } else { Some(text) }
}

/// Reads the cargo lock digest from the workspace root (`Cargo.lock`).
pub fn cargo_lock_digest() -> Option<String> {
    let path = find_workspace_file("Cargo.lock")?;
    let bytes = std::fs::read(path).ok()?;
    let hash = blake3::hash(&bytes);
    Some(format!("blake3:{}", hash.to_hex()))
}

/// Finds a workspace-level file by walking up from the crate manifest dir and
/// the current directory.
fn find_workspace_file(name: &str) -> Option<PathBuf> {
    let manifest_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for base in [manifest_root, PathBuf::from(".")] {
        let mut current = std::fs::canonicalize(&base).unwrap_or(base);
        loop {
            let candidate = current.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
            if !current.pop() {
                break;
            }
        }
    }
    None
}

/// Parses `version = "..."` for a `[[package]]` entry in `Cargo.lock`.
fn read_lock_package_version(package: &str) -> Option<String> {
    let path = find_workspace_file("Cargo.lock")?;
    let text = std::fs::read_to_string(path).ok()?;
    let mut current_name: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed == "[[package]]" {
            current_name = None;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("name = ") {
            current_name = Some(rest.trim_matches('"').to_owned());
        } else if let Some(rest) = trimmed.strip_prefix("version = ")
            && current_name.as_deref() == Some(package)
        {
            return Some(rest.trim_matches('"').to_owned());
        }
    }
    None
}

fn probe_rustc_version() -> String {
    let output = Command::new("rustc").arg("--version").output();
    match output {
        Ok(output) if output.status.success() => {
            let text = String::from_utf8_lossy(&output.stdout);
            let mut parts = text.split_whitespace();
            // "rustc 1.100.1 (hash date)" -> "1.100.1"
            let _ = parts.next();
            parts.next().unwrap_or("unavailable").to_owned()
        }
        _ => "unavailable".to_owned(),
    }
}

#[derive(Debug, Default)]
struct PlatformFacts {
    cpu: Option<String>,
    cores_physical: Option<u32>,
    cores_logical: Option<u32>,
    ram_bytes: Option<u64>,
    gpu: Option<String>,
    gpu_driver: Option<String>,
    os: Option<String>,
    power_plan: Option<String>,
}

#[cfg(windows)]
fn probe_windows() -> PlatformFacts {
    const SCRIPT: &str = "$ErrorActionPreference='SilentlyContinue'; \
        $cpu = Get-CimInstance Win32_Processor | Select-Object -First 1; \
        $os = Get-CimInstance Win32_OperatingSystem | Select-Object -First 1; \
        $gpu = Get-CimInstance Win32_VideoController | Select-Object -First 1; \
        $pp = (powercfg /getactivescheme 2>$null) -join ' '; \
        [pscustomobject]@{ \
            cpu = if ($cpu) { $cpu.Name.Trim() } else { $null }; \
            cores = if ($cpu) { $cpu.NumberOfCores } else { $null }; \
            logical = if ($cpu) { $cpu.NumberOfLogicalProcessors } else { $null }; \
            ram_kb = if ($os) { $os.TotalVisibleMemorySize } else { $null }; \
            os = if ($os) { ($os.Caption + ' ' + $os.Version) } else { $null }; \
            gpu = if ($gpu) { $gpu.Name } else { $null }; \
            gpu_driver = if ($gpu) { $gpu.DriverVersion } else { $null }; \
            power_plan = if ($pp) { $pp.Trim() } else { $null } \
        } | ConvertTo-Json -Compress";
    let output = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .output()
        .or_else(|_| {
            Command::new("pwsh")
                .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
                .output()
        });
    let Ok(output) = output else {
        return PlatformFacts::default();
    };
    if !output.status.success() {
        return PlatformFacts::default();
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let value: serde_json::Value = match serde_json::from_str(text.trim()) {
        Ok(value) => value,
        Err(_) => return PlatformFacts::default(),
    };
    let string_field = |key: &str| {
        value
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let u64_field = |key: &str| value.get(key).and_then(serde_json::Value::as_u64);
    PlatformFacts {
        cpu: string_field("cpu"),
        cores_physical: u64_field("cores").and_then(|v| u32::try_from(v).ok()),
        cores_logical: u64_field("logical").and_then(|v| u32::try_from(v).ok()),
        ram_bytes: u64_field("ram_kb").and_then(|kb| kb.checked_mul(1024)),
        gpu: string_field("gpu"),
        gpu_driver: string_field("gpu_driver"),
        os: string_field("os"),
        power_plan: string_field("power_plan"),
    }
}

#[cfg(target_os = "linux")]
fn probe_linux() -> PlatformFacts {
    let cpu = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|line| line.starts_with("model name"))
                .and_then(|line| line.split_once(':'))
                .map(|(_, v)| v.trim().to_owned())
        });
    let cores_logical = std::thread::available_parallelism()
        .ok()
        .and_then(|n| u32::try_from(n.get()).ok());
    let cores_physical = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .map(|text| {
            text.lines()
                .filter(|line| line.starts_with("physical id"))
                .count()
        })
        .filter(|count| *count > 0)
        .and_then(|count| u32::try_from(count).ok());
    let ram_bytes = std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|line| line.starts_with("MemTotal:"))
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|value| value.parse::<u64>().ok())
                .map(|kb| kb * 1024)
        });
    let os = std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|line| line.starts_with("PRETTY_NAME="))
                .map(|line| {
                    line.trim_start_matches("PRETTY_NAME=")
                        .trim_matches('"')
                        .to_owned()
                })
        });
    PlatformFacts {
        cpu,
        cores_physical,
        cores_logical,
        ram_bytes,
        gpu: None,
        gpu_driver: None,
        os,
        power_plan: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_returns_non_empty_required_fields() {
        let env = probe_environment("unit test");
        assert!(!env.cpu.is_empty());
        assert!(!env.os.is_empty());
        assert!(!env.rustc.is_empty());
        assert_eq!(
            env.cargo_profile,
            if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            }
        );
        assert_eq!(env.background_load_notes, "unit test");
    }

    #[test]
    fn lock_parser_finds_known_workspace_packages() {
        assert!(read_lock_package_version("criterion").is_some());
        assert!(read_lock_package_version("serde_json").is_some());
        assert!(read_lock_package_version("definitely-not-a-package").is_none());
        assert!(cargo_lock_digest().is_some_and(|value| value.starts_with("blake3:")));
    }

    #[test]
    fn engine_probe_has_fixed_algorithm_and_isa() {
        let engine = probe_engine();
        assert_eq!(engine.state_hash_algorithm, "blake3-256");
        assert_eq!(engine.isa_version, vitagene_genome::ISA_VERSION);
        assert!(engine.engine_build.starts_with("vitagene-bench "));
    }
}

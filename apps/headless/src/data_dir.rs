//! Cross-platform per-user Vitagene data directory resolution.
//!
//! Supported release platforms are Windows and Linux (macOS is intentionally
//! excluded). The OS temp directory is never used as a silent fallback: it is
//! only allowed when the explicit test flag/env is set.
//!
//! - Windows: `%LOCALAPPDATA%/Vitagene`
//! - Linux: `$XDG_DATA_HOME/vitagene` or `~/.local/share/vitagene`
//! - `VITAGENE_DATA_DIR` overrides the data root exactly (used by tests/tools).
//! - `VITAGENE_ALLOW_TEMP_DATA_DIR=1` (or `allow_temp_for_tests` flag) enables
//!   the temp fallback when the platform base variable is missing.

#![allow(dead_code)]

use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Exact data-root override (no platform suffix is appended).
pub const DATA_DIR_ENV: &str = "VITAGENE_DATA_DIR";
/// Explicit test-only flag enabling the temp-directory fallback.
pub const ALLOW_TEMP_DATA_DIR_ENV: &str = "VITAGENE_ALLOW_TEMP_DATA_DIR";
/// Alias accepted for the explicit test temp flag.
pub const TEST_TEMP_DATA_DIR_ENV: &str = "VITAGENE_TEST_TEMP_DATA_DIR";

/// Platform-specific naming rules for the managed data root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataPlatform {
    Windows,
    Linux,
}

impl DataPlatform {
    #[allow(dead_code)]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Linux => "linux",
        }
    }

    pub const fn root_name(self) -> &'static str {
        match self {
            Self::Windows => "Vitagene",
            Self::Linux => "vitagene",
        }
    }
}

/// Error returned when a managed data directory cannot be resolved or written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataDirError {
    UnsupportedPlatform,
    MissingBaseDir {
        platform: &'static str,
        variable: &'static str,
    },
    NotWritable {
        path: PathBuf,
        reason: String,
    },
}

impl fmt::Display for DataDirError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedPlatform => write!(
                formatter,
                "unsupported platform for Vitagene data dir (supported: Windows, Linux)"
            ),
            Self::MissingBaseDir { platform, variable } => write!(
                formatter,
                "cannot resolve {platform} data dir: {variable} is not set; \
                 set it, pass --data-dir <dir>, or set VITAGENE_DATA_DIR (temp fallback \
                 requires explicit {ALLOW_TEMP_DATA_DIR_ENV}=1 for tests)"
            ),
            Self::NotWritable { path, reason } => {
                write!(
                    formatter,
                    "data dir `{}` is not writable: {reason}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for DataDirError {}

/// Injected environment used by [`resolve_data_root`]. Keeping every input
/// explicit makes Windows/Linux behavior unit-testable on either host.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DataDirEnv {
    pub platform: Option<DataPlatform>,
    pub explicit_data_dir: Option<OsString>,
    pub local_app_data: Option<OsString>,
    pub xdg_data_home: Option<OsString>,
    pub home: Option<OsString>,
    pub allow_temp_for_tests: bool,
    pub temp_dir: PathBuf,
}

impl DataDirEnv {
    /// Reads the current process environment and host platform.
    pub fn current() -> Self {
        Self::from_process(false)
    }

    /// Reads the current process environment; `allow_temp_flag` corresponds
    /// to an explicit test CLI flag.
    pub fn from_process(allow_temp_flag: bool) -> Self {
        let flag_env = env_truthy(ALLOW_TEMP_DATA_DIR_ENV) || env_truthy(TEST_TEMP_DATA_DIR_ENV);
        Self {
            platform: current_platform(),
            explicit_data_dir: std::env::var_os(DATA_DIR_ENV),
            local_app_data: std::env::var_os("LOCALAPPDATA"),
            xdg_data_home: std::env::var_os("XDG_DATA_HOME"),
            home: std::env::var_os("HOME"),
            allow_temp_for_tests: allow_temp_flag || flag_env,
            temp_dir: std::env::temp_dir(),
        }
    }
}

/// Returns the host platform if it is a supported release target.
pub fn current_platform() -> Option<DataPlatform> {
    #[cfg(target_os = "windows")]
    {
        Some(DataPlatform::Windows)
    }
    #[cfg(target_os = "linux")]
    {
        Some(DataPlatform::Linux)
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        None
    }
}

fn env_truthy(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes"
            )
        })
        .unwrap_or(false)
}

fn non_empty(value: Option<&OsString>) -> Option<&OsString> {
    value.filter(|value| !value.is_empty())
}

/// Resolves the per-user Vitagene data root (not yet created).
pub fn resolve_data_root(env: &DataDirEnv) -> Result<PathBuf, DataDirError> {
    if let Some(explicit) = non_empty(env.explicit_data_dir.as_ref()) {
        return Ok(PathBuf::from(explicit.as_os_str()));
    }
    let platform = env.platform.ok_or(DataDirError::UnsupportedPlatform)?;
    match platform {
        DataPlatform::Windows => {
            if let Some(base) = non_empty(env.local_app_data.as_ref()) {
                Ok(PathBuf::from(base.as_os_str()).join(platform.root_name()))
            } else if env.allow_temp_for_tests {
                Ok(env.temp_dir.join(platform.root_name()))
            } else {
                Err(DataDirError::MissingBaseDir {
                    platform: "Windows",
                    variable: "LOCALAPPDATA",
                })
            }
        }
        DataPlatform::Linux => {
            if let Some(base) = non_empty(env.xdg_data_home.as_ref()) {
                Ok(PathBuf::from(base.as_os_str()).join(platform.root_name()))
            } else if let Some(home) = non_empty(env.home.as_ref()) {
                Ok(PathBuf::from(home.as_os_str())
                    .join(".local")
                    .join("share")
                    .join(platform.root_name()))
            } else if env.allow_temp_for_tests {
                Ok(env.temp_dir.join(platform.root_name()))
            } else {
                Err(DataDirError::MissingBaseDir {
                    platform: "Linux",
                    variable: "XDG_DATA_HOME (or HOME)",
                })
            }
        }
    }
}

/// Resolves the world repository directory `<data-root>/worlds/<world-hex>`.
pub fn resolve_repository_dir(env: &DataDirEnv, world_hex: &str) -> Result<PathBuf, DataDirError> {
    Ok(resolve_data_root(env)?.join("worlds").join(world_hex))
}

/// Resolves the data root from the current process environment.
pub fn resolve_current_data_root() -> Result<PathBuf, DataDirError> {
    resolve_data_root(&DataDirEnv::current())
}

static WRITE_PROBE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Creates `dir` (recursively) and verifies it is writable with a unique
/// probe file that is removed afterwards. Fails loudly instead of falling
/// back to another directory.
pub fn ensure_writable_dir(dir: &Path) -> Result<(), DataDirError> {
    fs::create_dir_all(dir).map_err(|error| DataDirError::NotWritable {
        path: dir.to_path_buf(),
        reason: format!("cannot create directory: {error}"),
    })?;
    let metadata = fs::metadata(dir).map_err(|error| DataDirError::NotWritable {
        path: dir.to_path_buf(),
        reason: format!("cannot inspect directory: {error}"),
    })?;
    if !metadata.is_dir() {
        return Err(DataDirError::NotWritable {
            path: dir.to_path_buf(),
            reason: "path exists but is not a directory".to_owned(),
        });
    }
    let sequence = WRITE_PROBE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let probe = dir.join(format!(
        ".vitagene-write-probe-{}-{sequence}",
        std::process::id()
    ));
    fs::write(&probe, b"vitagene-write-probe").map_err(|error| DataDirError::NotWritable {
        path: dir.to_path_buf(),
        reason: format!("write probe failed: {error}"),
    })?;
    if let Err(error) = fs::remove_file(&probe) {
        return Err(DataDirError::NotWritable {
            path: dir.to_path_buf(),
            reason: format!("cannot remove write probe: {error}"),
        });
    }
    Ok(())
}

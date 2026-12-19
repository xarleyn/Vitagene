#[allow(unused_imports)]
use super::*;

pub(super) fn parse_bool(value: &str) -> Option<bool> {
    match value {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

pub(super) static TEMP_SESSION_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub enum SessionLoadError {
    Io(io::Error),
    UnsupportedVersion(String),
}

impl SessionLoadError {
    pub fn is_not_found(&self) -> bool {
        matches!(self, SessionLoadError::Io(error) if error.kind() == io::ErrorKind::NotFound)
    }
}

impl std::fmt::Display for SessionLoadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SessionLoadError::Io(error) => write!(formatter, "I/O error: {error}"),
            SessionLoadError::UnsupportedVersion(value) => {
                write!(formatter, "unsupported session version: {value}")
            }
        }
    }
}

impl std::error::Error for SessionLoadError {}

/// Pure path selection helper so Windows/Linux/X11 rules are testable without
/// mutating process environment variables.
pub fn session_path_for(
    windows: bool,
    local_app_data: Option<&str>,
    xdg_data_home: Option<&str>,
    home: Option<&str>,
) -> Option<PathBuf> {
    if windows {
        let local = local_app_data.filter(|value| !value.is_empty())?;
        Some(PathBuf::from(local).join("Vitagene").join("ui_session.txt"))
    } else if let Some(xdg) = xdg_data_home.filter(|value| !value.is_empty()) {
        Some(PathBuf::from(xdg).join("vitagene").join("ui_session.txt"))
    } else {
        let home = home.filter(|value| !value.is_empty())?;
        Some(
            PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("vitagene")
                .join("ui_session.txt"),
        )
    }
}

/// Default local UI-session file location:
/// - Windows: `%LOCALAPPDATA%/Vitagene/ui_session.txt`
/// - Linux: `$XDG_DATA_HOME/vitagene/ui_session.txt` or
///   `~/.local/share/vitagene/ui_session.txt`
/// - other platforms: `None` (session stays in memory)
pub fn default_session_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let local = std::env::var("LOCALAPPDATA").ok();
        session_path_for(true, local.as_deref(), None, None)
    }
    #[cfg(target_os = "linux")]
    {
        let xdg = std::env::var("XDG_DATA_HOME").ok();
        let home = std::env::var("HOME").ok();
        session_path_for(false, None, xdg.as_deref(), home.as_deref())
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = session_path_for;
        None
    }
}

/// Atomic local save: write a unique sibling temp file, flush+sync it, then
/// rename over the target. Any failure removes the temp file so no partial
/// session file is left behind.
pub fn save_session_file(path: &Path, data: &str) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("ui_session.txt");
    let unique = TEMP_SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp_path = parent.join(format!(
        ".{file_name}.tmp.{}.{}",
        std::process::id(),
        unique
    ));
    let mut created_temp = false;
    let write_result = (|| -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        created_temp = true;
        file.write_all(data.as_bytes())?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp_path, path)
    })();
    if write_result.is_err() && created_temp {
        let _ = fs::remove_file(&temp_path);
    }
    write_result
}

/// Loads a UI session file from disk. Missing files and invalid fields are
/// handled by the caller; malformed individual lines are ignored by the
/// tolerant parser, while an unsupported file version is reported as an error.
pub fn load_session_file(path: &Path) -> Result<UiSession, SessionLoadError> {
    let data = fs::read_to_string(path).map_err(SessionLoadError::Io)?;
    let mut session = UiSession::default();
    session
        .restore_local_tolerant(&data)
        .map_err(SessionLoadError::UnsupportedVersion)?;
    Ok(session)
}

impl UiSession {
    /// Saves this session's UI-local state to `path` atomically.
    pub fn save_to_path(&self, path: &Path) -> io::Result<()> {
        save_session_file(path, &self.persist_local())
    }

    /// Loads UI-local state from `path` into this session. Returns the count of
    /// ignored malformed entries; invalid values never panic or corrupt state.
    pub fn load_from_path(&mut self, path: &Path) -> Result<usize, SessionLoadError> {
        let data = fs::read_to_string(path).map_err(SessionLoadError::Io)?;
        self.restore_local_tolerant(&data)
            .map_err(SessionLoadError::UnsupportedVersion)
    }
}

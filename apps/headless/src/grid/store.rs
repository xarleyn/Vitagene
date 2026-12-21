//! Publish only whole trials. Never remove a previous worker's scratch directory.

use std::{
    fs::{self, File},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use super::plan::Trial;
use super::{Assignment, encode};

pub(super) fn read_file(path: &Path, max_bytes: u64) -> Result<Vec<u8>, String> {
    let meta = path
        .symlink_metadata()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() || meta.len() > max_bytes {
        return Err(format!(
            "некорректный или слишком большой файл {}",
            path.display()
        ));
    }
    fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

pub(super) fn check_file(path: &Path, expected: &[u8]) -> Result<(), String> {
    if read_file(path, expected.len() as u64)? != expected {
        return Err(format!("не совпадает содержимое {}", path.display()));
    }
    Ok(())
}

pub(super) fn directory(path: &Path, create: bool) -> Result<(), String> {
    if create
        && let Err(e) = fs::create_dir(path)
        && e.kind() != ErrorKind::AlreadyExists
    {
        return Err(format!("{}: {e}", path.display()));
    }
    let metadata = path
        .symlink_metadata()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if !metadata.is_dir() {
        return Err(format!(
            "вместо каталога обнаружен файл или ссылка {}",
            path.display()
        ));
    }
    Ok(())
}

pub(super) struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(out: &Path) -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = out.join(format!(
                ".grid-work-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.0) {
            eprintln!(
                "не удалось удалить временный каталог {}: {e}",
                self.0.display()
            );
        }
    }
}

pub(super) fn publish(root: &Path, filename: &str, data: &[u8]) -> Result<(), String> {
    let path = root.join(filename);
    if path.symlink_metadata().is_ok() {
        return check_file(&path, data);
    }
    let scratch = Scratch::new(root)?;
    let temp = scratch.0.join(filename);
    let mut file = File::create_new(&temp).map_err(|e| e.to_string())?;
    file.write_all(data)
        .and_then(|_| file.sync_all())
        .map_err(|e| e.to_string())?;
    drop(file);
    fs::rename(&temp, &path).map_err(|e| format!("{}: {e}", path.display()))
}

fn require_empty(root: &Path) -> Result<(), String> {
    for entry in fs::read_dir(root).map_err(|e| e.to_string())? {
        if entry.map_err(|e| e.to_string())?.file_name() != ".grid.lock" {
            return Err(
                "нужен пустой каталог, для продолжения того же плана укажите --resume".into(),
            );
        }
    }
    Ok(())
}

pub(super) fn prepare(
    root: &Path,
    plan: &[u8],
    assignment: Option<&Assignment>,
    resume: bool,
) -> Result<File, String> {
    if !resume {
        fs::create_dir_all(root).map_err(|e| e.to_string())?;
    }
    directory(root, false)?;
    // Do not create a lock file in unrelated, already populated directories.
    if resume {
        check_file(&root.join("plan.json"), plan)?;
    } else {
        require_empty(root)?;
    }
    let lock_path = root.join(".grid.lock");
    if lock_path.symlink_metadata().is_ok_and(|m| !m.is_file()) {
        return Err("неверный файл блокировки серии".into());
    }
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock_path)
        .map_err(|e| format!("не удалось открыть файл блокировки серии: {e}"))?;
    lock.try_lock()
        .map_err(|e| format!("каталог серии уже используется: {e}"))?;
    if resume {
        check_file(&root.join("plan.json"), plan)?;
    } else {
        require_empty(root)?;
        publish(root, "plan.json", plan)?;
    }
    if let Some(assignment) = assignment {
        let path = root.join("assignment.json");
        if resume && root.join("runs").try_exists().map_err(|e| e.to_string())? {
            check_file(&path, &encode(assignment)?)?;
        } else {
            publish(root, "assignment.json", &encode(assignment)?)?;
        }
        directory(&root.join("runs"), true)?;
    }
    Ok(lock)
}

pub(super) fn trial_dir(
    root: &Path,
    trial: Trial<'_>,
    create_parent: bool,
) -> Result<PathBuf, String> {
    directory(&root.join("runs"), false)?;
    directory(
        &root.join("runs").join(trial.seed.to_string()),
        create_parent,
    )?;
    let path = root.join(trial.path());
    if !create_parent || path.symlink_metadata().is_ok() {
        directory(&path, false)?;
    }
    Ok(path)
}

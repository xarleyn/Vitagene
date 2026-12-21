//! Network execution resumes committed worlds and publishes stand-alone copies.

use std::collections::BTreeMap;
use std::path::Path;

use tempfile::TempPath;
use vitagene_persistence::{CATALOG_FILENAME, WorldRepository, read_vgs_file};
use vitagene_protocol::WorldSnapshotV2;
use vitagene_scheduler::Simulation;

use crate::HEADLESS_BRANCH_ID;
use crate::cli::ExportProfile;
use crate::export::{commit_checkpoint_at, parent_or_dot};

fn is_vgs(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("vgs"))
}

pub(super) fn load(source: &str) -> Result<Simulation, String> {
    let path = Path::new(source);
    if is_vgs(path) && !path.is_dir() {
        return read_archive(path)
            .map_err(|error| format!("Не удалось открыть «{source}» — {error}"));
    }
    let directory = source.split_once('#').map_or(source, |(dir, _)| dir);
    // WorldRepository::open also initializes new catalogues. Reject typos first.
    if directory.is_empty() || !Path::new(directory).join(CATALOG_FILENAME).is_file() {
        return Err(format!("Не найден репозиторий «{directory}»"));
    }
    crate::replay::load_checkpoint(source).map(|(sim, _)| sim)
}

fn read_archive(path: &Path) -> Result<Simulation, Box<dyn std::error::Error>> {
    // read_vgs_file already verifies the closure and the descriptor state hash.
    let archive = read_vgs_file(path, &Default::default())?;
    let manifests = archive.root_manifests()?;
    let [manifest] = manifests.as_slice() else {
        return Err("Для продолжения нужен .vgs с одной контрольной точкой".into());
    };
    let mut payloads = BTreeMap::new();
    for desc in &manifest.sections {
        if desc.object_kind().is_ok()
            && let Some(object) = archive.object(&desc.object_digest)
        {
            payloads.insert(
                (desc.kind, desc.logical_key.clone()),
                object.payload.clone(),
            );
        }
    }
    drop(archive);
    let snapshot = WorldSnapshotV2::from_manifest_sections(manifest, &payloads)?;
    drop(payloads);
    Ok(Simulation::from_snapshot_v2(&snapshot)?)
}

pub(super) fn save(sim: &Simulation, target: &str) -> Result<(), String> {
    let path = Path::new(target);
    if !is_vgs(path) {
        return Err("Укажите для --save путь к новому файлу с расширением .vgs".to_owned());
    }
    if path.symlink_metadata().is_ok() {
        return Err(format!(
            "Файл «{target}» уже существует. Выберите другое имя"
        ));
    }
    save_copy(sim, target).map_err(|error| format!("Не удалось сохранить «{target}» — {error}"))
}

fn save_copy(sim: &Simulation, target: &str) -> Result<(), Box<dyn std::error::Error>> {
    // Stage on the destination filesystem. Only a complete archive is published,
    // and persist_noclobber also protects a concurrent winner of the same name.
    let parent = parent_or_dot(target);
    std::fs::create_dir_all(&parent)?;
    let staging = tempfile::tempdir_in(parent)?;
    let store = staging.path().join("repo");
    // Exclude catalog wall time just like a --no-timing grid export.
    commit_checkpoint_at(
        sim,
        store.to_str().ok_or("Недопустимый путь")?,
        ExportProfile::Current,
        Some(0),
    )?;
    let repo = WorldRepository::open(&store)?;
    let head = repo
        .branch_head(HEADLESS_BRANCH_ID)?
        .ok_or("Нет сохранённой точки")?;
    let archive = TempPath::try_from_path(staging.path().join("checkpoint.vgs"))?;
    repo.export_vgs_v2(&[head], &archive)?;
    archive.persist_noclobber(target)?;
    Ok(())
}

//! ADR-0048. Local workshop recipes, separate from both scenarios shipped
//! with the game and checkpoints of running worlds.

use serde::{Deserialize, Serialize};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const VERSION: u32 = 1;
pub(crate) const MAX_NAME_CHARS: usize = 64;
pub(crate) const MAX_RECIPE_BYTES: usize = 64 * 1024;
pub(crate) const MAX_ITEMS: usize = 128;
// Escaping quotes, backslashes and JSON whitespace at most doubles the
// recipe. Leave room for the name and the integer envelope fields.
const MAX_FILE_BYTES: usize = 2 * MAX_RECIPE_BYTES + 1024;
const MAX_CANDIDATES: usize = MAX_ITEMS * 2;
const MAX_DIRECTORY_ENTRIES: usize = 4096;
const PREFIX: &str = "recipe-";
const EXTENSION: &str = ".vgrecipe";
const ARCHIVE: &str = "archive";
const LOCK: &str = ".shelf.lock";
const STALE: &str = "Сценарий изменён или перемещён. Обновите список и откройте его заново.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScenarioShelf {
    dir: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ShelfListing {
    pub items: Vec<ShelfItem>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ShelfItem {
    pub name: String,
    pub recipe: String,
    dir: PathBuf,
    id: u128,
    revision: u64,
    digest: blake3::Hash,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u32,
    revision: u64,
    name: String,
    recipe: String,
}

pub(crate) fn validate_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("Введите название сценария.".into());
    }
    if name.trim() != name || name.chars().count() > MAX_NAME_CHARS {
        return Err(format!(
            "В названии допустимо до {MAX_NAME_CHARS} символов без пробелов по краям."
        ));
    }
    if matches!(name, "." | "..")
        || name
            .chars()
            .any(|c| c.is_control() || r#"/\:*?"<>|"#.contains(c))
    {
        return Err("В названии есть недопустимые символы.".into());
    }
    Ok(())
}

fn validate_record(name: &str, recipe: &str) -> Result<(), String> {
    validate_name(name)?;
    if recipe.len() > MAX_RECIPE_BYTES {
        return Err(format!("Рецепт превышает {} КиБ.", MAX_RECIPE_BYTES / 1024));
    }
    if !matches!(
        serde_json::from_str(recipe),
        Ok(serde_json::Value::Object(_))
    ) {
        return Err("Повреждён JSON рецепта.".into());
    }
    Ok(())
}

fn fresh_id() -> u128 {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    (time.as_nanos() << 64)
        | (u128::from(std::process::id()) << 32)
        | u128::from(NEXT.fetch_add(1, Ordering::Relaxed))
}

fn filename(id: u128) -> String {
    format!("{PREFIX}{id:032x}{EXTENSION}")
}

fn parse_id(name: &str) -> Option<u128> {
    let key = name.strip_prefix(PREFIX)?.strip_suffix(EXTENSION)?;
    let id = u128::from_str_radix(key, 16).ok()?;
    // Exclude noncanonical spellings even on case-insensitive filesystems.
    (filename(id) == name).then_some(id)
}

fn indirect(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.is_symlink()
}

fn io_error(error: io::Error) -> String {
    format!("Ошибка доступа к библиотеке сценариев. {error}")
}

fn metadata(path: &Path) -> Result<Option<Metadata>, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if indirect(&meta) => {
            Err("Ссылки в библиотеке сценариев не поддерживаются.".into())
        }
        Ok(meta) => Ok(Some(meta)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error(error)),
    }
}

fn directory_exists(path: &Path) -> Result<bool, String> {
    match metadata(path)? {
        Some(meta) if !meta.is_dir() => Err("Путь к библиотеке не является папкой.".into()),
        meta => Ok(meta.is_some()),
    }
}

fn ensure_directory(path: &Path) -> Result<(), String> {
    if !directory_exists(path)? {
        fs::create_dir_all(path).map_err(io_error)?;
        if !directory_exists(path)? {
            return Err("Папка библиотеки недоступна.".into());
        }
    }
    Ok(())
}

fn require_vacant(path: &Path) -> Result<(), String> {
    if metadata(path)?.is_some() {
        return Err("Файл уже существует. Обновите список сценариев.".into());
    }
    Ok(())
}

impl ScenarioShelf {
    pub(crate) fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub(crate) fn list(&self) -> Result<ShelfListing, String> {
        self.scan(false).map(|(listing, _)| listing)
    }

    // The second return value indicates a complete directory scan. Avoid
    // name and capacity decisions from a truncated view of the shelf. A
    // new record must fit inside the scan limits after publication too.
    fn scan(&self, adding: bool) -> Result<(ShelfListing, bool), String> {
        let mut result = ShelfListing::default();
        if !directory_exists(&self.dir)? {
            return Ok((result, true));
        }
        let mut complete = true;
        let mut ids = Vec::new();
        let reserved = usize::from(adding);
        for (index, entry) in fs::read_dir(&self.dir).map_err(io_error)?.enumerate() {
            if index >= MAX_DIRECTORY_ENTRIES - reserved {
                complete = false;
                break;
            }
            let Ok(entry) = entry else {
                complete = false;
                continue;
            };
            if let Some(id) = entry.file_name().to_str().and_then(parse_id) {
                if ids.len() >= MAX_CANDIDATES - reserved {
                    complete = false;
                    break;
                }
                ids.push(id);
            }
        }
        ids.sort_unstable();
        for id in ids {
            match self.read(id) {
                Ok(item) if result.items.len() < MAX_ITEMS => result.items.push(item),
                Ok(_) => {
                    complete = false;
                    break;
                }
                Err(error) => result.warnings.push(format!("{} — {error}", filename(id))),
            }
        }
        if !complete {
            result.warnings.push(
                "Видна только часть библиотеки. Проверьте содержимое папки сценариев.".into(),
            );
        }
        result
            .items
            .sort_by_cached_key(|item| item.name.to_lowercase());
        Ok((result, complete))
    }

    fn read(&self, id: u128) -> Result<ShelfItem, String> {
        let path = self.dir.join(filename(id));
        let meta = metadata(&path)?.ok_or(STALE)?;
        if !meta.is_file() || meta.len() > MAX_FILE_BYTES as u64 {
            return Err("Ожидался обычный файл сценария допустимого размера.".into());
        }
        let mut bytes = Vec::new();
        File::open(path)
            .map_err(io_error)?
            .take(MAX_FILE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(io_error)?;
        if bytes.len() > MAX_FILE_BYTES {
            return Err("Файл сценария слишком большой.".into());
        }
        let record: Record =
            serde_json::from_slice(&bytes).map_err(|_| "Повреждён файл сценария.")?;
        if record.version != VERSION || record.revision == 0 {
            return Err("Неизвестная версия записи сценария.".into());
        }
        validate_record(&record.name, &record.recipe)?;
        Ok(self.item(id, record, &bytes))
    }

    fn item(&self, id: u128, record: Record, bytes: &[u8]) -> ShelfItem {
        ShelfItem {
            name: record.name,
            recipe: record.recipe,
            dir: self.dir.clone(),
            id,
            revision: record.revision,
            digest: blake3::hash(bytes),
        }
    }

    fn lock(&self) -> Result<File, String> {
        ensure_directory(&self.dir)?;
        let path = self.dir.join(LOCK);
        if metadata(&path)?.is_some_and(|meta| !meta.is_file()) {
            return Err("Файл блокировки библиотеки недоступен.".into());
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map_err(io_error)?;
        file.try_lock().map_err(|error| match error {
            fs::TryLockError::WouldBlock => "Библиотека занята. Повторите действие.".into(),
            fs::TryLockError::Error(error) => io_error(error),
        })?;
        Ok(file)
    }

    fn check_current(&self, previous: &ShelfItem) -> Result<(), String> {
        if previous.dir != self.dir || &self.read(previous.id)? != previous {
            return Err(STALE.into());
        }
        Ok(())
    }

    pub(crate) fn save(&self, name: &str, recipe: &str) -> Result<ShelfItem, String> {
        self.store(None, name, recipe)
    }

    pub(crate) fn replace(
        &self,
        previous: &ShelfItem,
        name: &str,
        recipe: &str,
    ) -> Result<ShelfItem, String> {
        self.store(Some(previous), name, recipe)
    }

    fn store(
        &self,
        previous: Option<&ShelfItem>,
        name: &str,
        recipe: &str,
    ) -> Result<ShelfItem, String> {
        validate_record(name, recipe)?;
        let _lock = self.lock()?;
        let (listing, complete) = self.scan(previous.is_none())?;
        if !complete {
            return Err("Невозможно проверить все названия. Проверьте папку сценариев.".into());
        }
        if previous.is_none() && listing.items.len() >= MAX_ITEMS {
            return Err(format!(
                "В библиотеке уже {MAX_ITEMS} сценариев. Перенесите один из них в архив."
            ));
        }
        let id = previous.map_or_else(fresh_id, |item| item.id);
        let key = name.to_lowercase();
        if listing
            .items
            .iter()
            .any(|item| item.id != id && item.name.to_lowercase() == key)
        {
            return Err("Такое название уже занято. Выберите другое.".into());
        }
        let revision = previous
            .map_or(0, |item| item.revision)
            .checked_add(1)
            .ok_or("Достигнут предел версий. Сохраните копию.")?;
        let record = Record {
            version: VERSION,
            revision,
            name: name.into(),
            recipe: recipe.into(),
        };
        let bytes = serde_json::to_vec(&record).map_err(|_| "Не удалось записать рецепт.")?;
        if bytes.len() > MAX_FILE_BYTES {
            return Err("Файл сценария слишком большой.".into());
        }
        let target = self.dir.join(filename(id));
        let stage = self.dir.join(format!(".draft-{:032x}.tmp", fresh_id()));
        let mut file = File::create_new(&stage).map_err(io_error)?;
        let result = (|| {
            file.write_all(&bytes).map_err(io_error)?;
            file.sync_all().map_err(io_error)?;
            drop(file);
            if let Some(previous) = previous {
                self.check_current(previous)?;
            } else {
                require_vacant(&target)?;
            }
            // Same-directory rename replaces atomically. Never unlink the
            // target first, even if Windows reports a sharing violation.
            fs::rename(&stage, &target).map_err(io_error)
        })();
        if result.is_err() {
            let _ = fs::remove_file(stage);
        }
        result?;
        Ok(self.item(id, record, &bytes))
    }

    pub(crate) fn remove(&self, previous: &ShelfItem) -> Result<(), String> {
        let _lock = self.lock()?;
        let archive = self.dir.join(ARCHIVE);
        ensure_directory(&archive)?;
        let destination = archive.join(filename(fresh_id()));
        require_vacant(&destination)?;
        self.check_current(previous)?;
        fs::rename(self.dir.join(filename(previous.id)), destination).map_err(io_error)
    }
}

#[cfg(test)]
#[path = "scenario_shelf/tests.rs"]
mod tests;

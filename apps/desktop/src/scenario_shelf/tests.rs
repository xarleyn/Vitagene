use super::*;

// Each test owns a freshly created directory, never the active profile.
struct Fixture {
    root: PathBuf,
    shelf: ScenarioShelf,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("vitagene-recipes-{:032x}", fresh_id()));
        fs::create_dir(&root).unwrap();
        let shelf = ScenarioShelf::new(root.join("shelf"));
        Self { root, shelf }
    }

    fn path(&self, item: &ShelfItem) -> PathBuf {
        self.shelf.dir.join(filename(item.id))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

const RECIPE: &str = "{\n  \"version\": 1, \"template\": \"Море\", \"seed\": 43\n}\n";

#[test]
fn shelf_reopens_the_exact_utf8_recipe_and_keeps_paths_opaque() {
    let f = Fixture::new();
    assert_eq!(f.shelf.list().unwrap(), ShelfListing::default());
    assert!(!f.shelf.dir.exists());
    let first = f.shelf.save("Тёплое море 🌊", RECIPE).unwrap();
    let copy = f.shelf.save("Архипелаг", RECIPE).unwrap();
    assert_ne!(first.id, copy.id);
    assert!(!filename(first.id).contains("море"));
    let reopened = ScenarioShelf::new(f.shelf.dir.clone());
    let items = reopened.list().unwrap();
    assert_eq!(items.items, [copy.clone(), first.clone()]);
    assert!(items.warnings.is_empty());
    assert_eq!(items.items[1].recipe, RECIPE);
    assert!(reopened.save("тЁплое МОРЕ 🌊", "{}").is_err());
    assert!(reopened.replace(&copy, "Тёплое море 🌊", "{}").is_err());
    let edited = reopened.replace(&first, "Северное море", "{}").unwrap();
    assert_eq!(edited.id, first.id);
    assert_eq!(edited.revision, first.revision + 1);
    assert_eq!(reopened.list().unwrap().items, [copy, edited]);
}

#[test]
fn names_and_recipes_have_independent_character_and_byte_limits() {
    let f = Fixture::new();
    for bad in [
        "", " ", " x", "x ", ".", "..", "../x", "a\\b", "c:x", "a|b", "a\0b", "a\nb",
    ] {
        assert!(f.shelf.save(bad, RECIPE).is_err(), "{bad:?}");
    }
    for bad in ["", "[1]", "1", "null", "{", "{\"x\":x}"] {
        assert!(f.shelf.save("Набросок", bad).is_err());
    }
    let name = "Я".repeat(MAX_NAME_CHARS);
    let recipe = format!("{{\"s\":\"{}\"}}", "я".repeat((MAX_RECIPE_BYTES - 8) / 2));
    assert_eq!(recipe.len(), MAX_RECIPE_BYTES);
    assert!(f.shelf.save(&format!("{name}Я"), RECIPE).is_err());
    assert!(f.shelf.save(&name, &format!("{recipe} ")).is_err());
    assert!(!f.shelf.dir.exists());
    let saved = f.shelf.save(&name, &recipe).unwrap();
    assert_eq!(f.shelf.list().unwrap().items, [saved]);
    let escaped = format!("{}{{}}", "\n".repeat(MAX_RECIPE_BYTES - 2));
    let second = f.shelf.save("Волна", &escaped).unwrap();
    assert_eq!(f.shelf.read(second.id).unwrap().recipe, escaped);
}

#[test]
fn stale_replacements_and_removals_never_clobber_a_newer_record() {
    let f = Fixture::new();
    let old = f.shelf.save("А", RECIPE).unwrap();
    let other = ScenarioShelf::new(f.shelf.dir.clone());
    let edited = other.replace(&old, "Б", "{}").unwrap();
    assert!(f.shelf.replace(&old, "В", "{}").is_err());
    assert!(f.shelf.remove(&old).is_err());
    let returned = other.replace(&edited, "А", RECIPE).unwrap();
    assert_ne!(returned, old);
    assert!(f.shelf.replace(&old, "В", "{}").is_err());
    // An external writer need not have incremented the revision.
    let path = f.path(&returned);
    let external = format!("{}\n", fs::read_to_string(&path).unwrap());
    fs::write(&path, &external).unwrap();
    assert!(f.shelf.replace(&returned, "В", "{}").is_err());
    assert!(f.shelf.remove(&returned).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), external);
    assert!(f.shelf.list().unwrap().warnings.is_empty());
}

#[test]
fn removal_archives_the_record_and_a_copy_can_be_restored() {
    let f = Fixture::new();
    let item = f.shelf.save("Река", RECIPE).unwrap();
    let original = fs::read(f.path(&item)).unwrap();
    f.shelf.remove(&item).unwrap();
    assert!(!f.path(&item).exists());
    assert_eq!(f.shelf.list().unwrap(), ShelfListing::default());
    let archived = fs::read_dir(f.shelf.dir.join(ARCHIVE))
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    assert_eq!(fs::read(archived.path()).unwrap(), original);
    fs::rename(archived.path(), f.shelf.dir.join(archived.file_name())).unwrap();
    let restored = f.shelf.list().unwrap().items.pop().unwrap();
    assert_eq!(restored.name, item.name);
    assert_eq!(restored.recipe, item.recipe);
    assert_ne!(restored.id, item.id);
    assert!(f.shelf.remove(&item).is_err());
}

#[test]
fn foreign_files_are_ignored_and_damaged_entries_are_isolated() {
    let f = Fixture::new();
    let item = f.shelf.save("Море", RECIPE).unwrap();
    for name in [
        "README",
        "scenario.json",
        "recipe-1.vgrecipe",
        ".draft-123.tmp",
    ] {
        fs::write(f.shelf.dir.join(name), "foreign").unwrap();
    }
    fs::write(f.shelf.dir.join(filename(0)), [0xff]).unwrap();
    fs::write(f.shelf.dir.join(filename(1)), vec![0; MAX_FILE_BYTES + 1]).unwrap();
    fs::write(
        f.shelf.dir.join(filename(2)),
        r#"{"version":2,"revision":1,"name":"x","recipe":"{}"}"#,
    )
    .unwrap();
    fs::write(
        f.shelf.dir.join(filename(3)),
        r#"{"version":1,"revision":1,"name":"y","recipe":"[]"}"#,
    )
    .unwrap();
    fs::create_dir(f.shelf.dir.join(filename(4))).unwrap();
    let result = f.shelf.list().unwrap();
    assert_eq!(result.items, [item]);
    assert_eq!(result.warnings.len(), 5);
    f.shelf.save("Пролив", RECIPE).unwrap();
    assert_eq!(
        fs::read(f.shelf.dir.join(".draft-123.tmp")).unwrap(),
        b"foreign"
    );
}

#[test]
fn full_or_truncated_shelves_preserve_existing_data() {
    let f = Fixture::new();
    fs::create_dir(&f.shelf.dir).unwrap();
    let insert = |id: usize| {
        let record = Record {
            version: VERSION,
            revision: 1,
            name: format!("№{id}"),
            recipe: RECIPE.into(),
        };
        fs::write(
            f.shelf.dir.join(filename(id as u128)),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
    };
    for id in 0..MAX_ITEMS {
        insert(id);
    }
    assert!(f.shelf.save("Лишний", "{}").is_err());
    let first = f.shelf.list().unwrap().items.remove(0);
    let first = f.shelf.replace(&first, "Новый", "{}").unwrap();
    insert(MAX_ITEMS);
    let listing = f.shelf.list().unwrap();
    assert_eq!(listing.items.len(), MAX_ITEMS);
    assert!(!listing.warnings.is_empty());
    assert!(f.shelf.replace(&first, "Новый", RECIPE).is_err());
    f.shelf.remove(&first).unwrap();
    assert!(f.shelf.list().unwrap().warnings.is_empty());
}

#[test]
fn saving_never_pushes_a_recipe_past_the_scan_limit() {
    let f = Fixture::new();
    fs::create_dir(&f.shelf.dir).unwrap();
    for id in 0..MAX_CANDIDATES - 1 {
        fs::write(f.shelf.dir.join(filename(id as u128)), b"broken").unwrap();
    }
    let item = f.shelf.save("Река", RECIPE).unwrap();
    assert!(f.shelf.save("Лес", RECIPE).is_err());
    let saved = f.shelf.replace(&item, "Ручей", RECIPE).unwrap();
    let result = f.shelf.list().unwrap();
    assert_eq!(result.items, [saved]);
    assert_eq!(result.warnings.len(), MAX_CANDIDATES - 1);
}

#[test]
fn a_busy_shelf_and_a_different_profile_reject_edits() {
    let f = Fixture::new();
    let item = f.shelf.save("Озеро", RECIPE).unwrap();
    let guard = f.shelf.lock().unwrap();
    assert!(f.shelf.save("Лиман", "{}").is_err());
    assert!(f.shelf.remove(&item).is_err());
    drop(guard);
    let other = Fixture::new();
    fs::create_dir(&other.shelf.dir).unwrap();
    fs::copy(f.path(&item), other.path(&item)).unwrap();
    assert!(other.shelf.replace(&item, "Лиман", "{}").is_err());
    assert!(other.shelf.remove(&item).is_err());
    assert_eq!(f.shelf.list().unwrap().items, [item]);
}

#[cfg(windows)]
#[test]
fn windows_sharing_violation_does_not_remove_the_current_recipe() {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    let f = Fixture::new();
    let item = f.shelf.save("Лиман", RECIPE).unwrap();
    let guard = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(f.path(&item))
        .unwrap();
    assert!(f.shelf.replace(&item, "Лиман", "{}").is_err());
    assert!(f.shelf.remove(&item).is_err());
    assert_eq!(f.shelf.read(item.id).unwrap(), item);
    assert!(fs::read_dir(&f.shelf.dir).unwrap().all(|e| {
        !e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".draft-")
    }));
    drop(guard);
    f.shelf.replace(&item, "Лиман", "{}").unwrap();
}

#[cfg(any(windows, unix))]
#[test]
fn links_to_other_directories_and_files_are_not_shelf_records() {
    #[cfg(unix)]
    use std::os::unix::fs::{symlink as link_file, symlink as link_dir};
    #[cfg(windows)]
    use std::os::windows::fs::{symlink_dir as link_dir, symlink_file as link_file};
    let f = Fixture::new();
    let item = f.shelf.save("Океан", RECIPE).unwrap();
    let other = Fixture::new();
    let external = other.shelf.save("Остров", "{}").unwrap();
    let path = other.path(&external);
    let linked = link_file(&path, f.shelf.dir.join(filename(0)));
    #[cfg(windows)]
    if let Err(error) = &linked {
        const ERROR_PRIVILEGE_NOT_HELD: i32 = 1314;
        if error.raw_os_error() == Some(ERROR_PRIVILEGE_NOT_HELD) {
            eprintln!("Windows did not grant the test the privilege to create symbolic links.");
            return;
        }
    }
    linked.unwrap();
    link_dir(&other.shelf.dir, f.shelf.dir.join(ARCHIVE)).unwrap();
    let listing = f.shelf.list().unwrap();
    assert_eq!(listing.items.len(), 1);
    assert_eq!(listing.warnings.len(), 1);
    assert!(f.shelf.remove(&item).is_err());
    assert_eq!(f.shelf.read(item.id).unwrap(), item);
    let alias = Fixture::new();
    link_dir(&other.shelf.dir, &alias.shelf.dir).unwrap();
    assert!(alias.shelf.list().is_err());
    assert!(alias.shelf.save("Устье", RECIPE).is_err());
    assert_eq!(other.shelf.list().unwrap().items, [external]);
}

//! VIT-242. Interact with the workshop only through the GPUI keyboard path.
use super::*;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const NAME: &str = "Название сценария";
const SEED: &str = "Зерно мира";

struct TestShelf(PathBuf);

impl TestShelf {
    fn new() -> Self {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "vitagene-workshop-keys-{}-{timestamp}",
            std::process::id()
        ));
        // Never reuse or remove a directory that was already present.
        std::fs::create_dir(&path).expect("create isolated workshop shelf");
        Self(path)
    }
}

impl Drop for TestShelf {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn activate(
    view: &Entity<DesktopRuntime>,
    cx: &mut VisualTestContext,
    name: &str,
    role: &str,
) -> Value {
    tab_to_named(view, cx, role, name);
    tap_key(cx, "enter");
    // Both the preview builder and the shelf use the GPUI test executor.
    // Wait for their completion callbacks before navigating the next frame.
    cx.run_until_parked();
    assert!(
        !cx.update(|_, app| view.read(app).workshop.is_busy()),
        "workshop still busy after activating {name}"
    );
    draw_tree(view, cx)
}

fn field_value<'a>(tree: &'a Value, name: &str) -> &'a str {
    let field = named_control(tree, "TextInput", name);
    field["aria"]["value"]
        .as_str()
        .unwrap_or_else(|| panic!("missing value for {name}"))
}

#[test]
fn accessibility_keyboard_only_workshop_saves_and_reopens_a_scenario() {
    let shelf = TestShelf::new();
    with_a11y_desktop(|view, cx| {
        cx.update(|_, app| {
            view.update(app, |runtime, _| {
                runtime.ui.language = Language::Ru;
                runtime.workshop.set_test_dir(shelf.0.clone());
            });
        });
        cx.simulate_resize(size(px(1366.0), px(920.0)));
        ctrl_shift(cx, "w");
        assert_eq!(read_overlay(&view, cx), Overlay::WorldWizard);
        let editor = activate(&view, cx, "Редактор миров", "Button");
        named_control(&editor, "Dialog", "Редактор миров");

        activate(&view, cx, NAME, "TextInput");
        for ch in "Рифы".chars() {
            type_char(cx, ch);
        }
        tap_key(cx, "backspace");
        tap_key(cx, "space");
        for ch in "волн".chars() {
            type_char(cx, ch);
        }
        assert_eq!(field_value(&draw_tree(&view, cx), NAME), "Риф волн");
        activate(&view, cx, SEED, "TextInput");
        for ch in "8142".chars() {
            type_char(cx, ch);
        }
        assert_eq!(field_value(&draw_tree(&view, cx), SEED), "8142");
        let saved = activate(&view, cx, "Сохранить", "Button");
        named_control(&saved, "Button", "Сохранить копию");

        // Check both library entrances. Open a different draft in between
        // so a no-op on the saved row cannot satisfy the final assertions.
        let library = activate(&view, cx, "Мои сценарии", "Button");
        named_control(&library, "Button", "Открыть");
        let blank = activate(&view, cx, "Новый сценарий", "Button");
        assert_eq!(field_value(&blank, NAME), "");
        assert_ne!(field_value(&blank, SEED), "8142");
        activate(&view, cx, "К мастеру", "Button");
        activate(&view, cx, "Мои сценарии", "Button");
        let loaded = activate(&view, cx, "Открыть", "Button");
        assert_eq!(field_value(&loaded, NAME), "Риф волн");
        assert_eq!(field_value(&loaded, SEED), "8142");
        tab_to_named(&view, cx, "Button", "Запустить…");
    });
}

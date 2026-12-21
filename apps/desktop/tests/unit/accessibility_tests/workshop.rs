//! VIT-242. Interact with the workshop only through the GPUI keyboard path.
use super::*;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const NAME: &str = "workshop-field-Name";
const SEED: &str = "workshop-field-Value(Seed)";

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
    id: &str,
    role: &str,
) -> Value {
    let tree = tab_to(view, cx, id);
    let control = focused_node(&tree).expect("focused control");
    assert_eq!(node_role(control), role, "{id}");
    assert!(
        !node_label(control).is_empty(),
        "{id} has no accessible name"
    );
    tap_key(cx, "enter");
    // Both the preview builder and the shelf use the GPUI test executor.
    // Wait for their completion callbacks before navigating the next frame.
    cx.run_until_parked();
    assert!(
        !cx.update(|_, app| view.read(app).workshop.is_busy()),
        "workshop still busy after activating {id}"
    );
    draw_tree(view, cx)
}

fn field_value<'a>(tree: &'a Value, id: &str) -> &'a str {
    let field = find_by_element_id(tree, id).unwrap_or_else(|| panic!("missing {id}"));
    field["aria"]["value"]
        .as_str()
        .unwrap_or_else(|| panic!("missing value for {id}"))
}

#[test]
fn accessibility_keyboard_only_workshop_saves_and_reopens_a_scenario() {
    let shelf = TestShelf::new();
    with_a11y_desktop(|view, cx| {
        cx.update(|_, app| {
            view.update(app, |runtime, _| {
                runtime.workshop.set_test_dir(shelf.0.clone())
            });
        });
        cx.simulate_resize(size(px(1366.0), px(920.0)));
        ctrl_shift(cx, "w");
        assert_eq!(read_overlay(&view, cx), Overlay::WorldWizard);
        let editor = activate(&view, cx, "wizard-workshop", "Button");
        let dialog = find_by_element_id(&editor, "world-workshop").expect("editor dialog");
        assert_eq!(node_role(dialog), "Dialog");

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
        let saved = activate(&view, cx, "workshop-save", "Button");
        assert!(find_by_element_id(&saved, "workshop-copy").is_some());

        // Check both library entrances. Open a different draft in between
        // so a no-op on the saved row cannot satisfy the final assertions.
        let library = activate(&view, cx, "workshop-tab-3", "Button");
        assert!(find_by_element_id(&library, "workshop-load-0").is_some());
        let blank = activate(&view, cx, "workshop-new", "Button");
        assert_eq!(field_value(&blank, NAME), "");
        assert_ne!(field_value(&blank, SEED), "8142");
        activate(&view, cx, "workshop-back", "Button");
        activate(&view, cx, "wizard-library", "Button");
        let loaded = activate(&view, cx, "workshop-load-0", "Button");
        assert_eq!(field_value(&loaded, NAME), "Риф волн");
        assert_eq!(field_value(&loaded, SEED), "8142");
        tab_to(&view, cx, "workshop-launch");
    });
}

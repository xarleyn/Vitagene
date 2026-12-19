//! Guard test: base design tokens v0 live only in `vitagene-ui-kit`.
//!
//! Consumers may re-export token names, but must not duplicate the raw token
//! literals (this is checked on the source of the migrated consumers only;
//! data/raster colors elsewhere are out of scope).

use std::path::PathBuf;

use vitagene_ui_kit::theme::{
    TOKEN_AMBER, TOKEN_BG, TOKEN_CYAN, TOKEN_LINE, TOKEN_MAGENTA, TOKEN_MUTED, TOKEN_PANEL,
    TOKEN_PANEL_ALT, TOKEN_SELECTION, TOKEN_TEAL, TOKEN_TEXT, TOKEN_VIEWPORT_BG,
};

const TOKENS: [u32; 12] = [
    TOKEN_BG,
    TOKEN_PANEL,
    TOKEN_PANEL_ALT,
    TOKEN_VIEWPORT_BG,
    TOKEN_LINE,
    TOKEN_SELECTION,
    TOKEN_CYAN,
    TOKEN_TEAL,
    TOKEN_AMBER,
    TOKEN_MAGENTA,
    TOKEN_TEXT,
    TOKEN_MUTED,
];

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crate lives under crates/vitagene-ui-kit")
        .to_path_buf()
}

fn normalized_hex_literals(source: &str) -> Vec<u32> {
    let bytes = source.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 2 < bytes.len() {
        if bytes[i] == b'0' && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X') {
            let start = i + 2;
            let mut end = start;
            while end < bytes.len() && (bytes[end].is_ascii_hexdigit() || bytes[end] == b'_') {
                end += 1;
            }
            let digits: String = source[start..end].chars().filter(|c| *c != '_').collect();
            if let Ok(value) = u32::from_str_radix(&digits, 16) {
                out.push(value);
            }
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

#[test]
fn migrated_consumers_do_not_duplicate_base_token_literals() {
    let root = repo_root();
    let files = [
        "apps/desktop/src/main.rs",
        "apps/desktop/src/accessibility.rs",
        "crates/vitagene-ui-editor/src/theme.rs",
        "crates/vitagene-ui-leaderboard/src/panel.rs",
    ];
    for file in files {
        let path = root.join(file);
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
        let literals = normalized_hex_literals(&source);
        let duplicated: Vec<String> = literals
            .iter()
            .filter(|value| TOKENS.contains(value))
            .map(|value| format!("{value:#08x}"))
            .collect();
        assert!(
            duplicated.is_empty(),
            "{file} still duplicates base design tokens: {duplicated:?}"
        );
    }
}

#[test]
fn desktop_initializes_ui_kit_theme_at_startup() {
    let path = repo_root().join("apps/desktop/src/main.rs");
    let source = std::fs::read_to_string(&path).expect("desktop main.rs readable");
    assert!(
        source.contains("vitagene_ui_kit::init(cx)"),
        "desktop startup must register the shared UI-kit theme via vitagene_ui_kit::init(cx)"
    );
}

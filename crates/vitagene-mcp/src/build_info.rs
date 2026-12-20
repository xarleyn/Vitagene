//! Build identity and versioned fingerprint of the advertised MCP tools.

use std::sync::OnceLock;

use serde_json::{Value, json};

use crate::tools;

const FINGERPRINT_VERSION: u32 = 1;

fn schema_hash(control_enabled: bool) -> &'static str {
    static READ: OnceLock<String> = OnceLock::new();
    static CONTROL: OnceLock<String> = OnceLock::new();
    let cache = if control_enabled { &CONTROL } else { &READ };
    cache.get_or_init(|| {
        // Definitions include input/output schemas and annotations. Availability
        // can change without any change to those schemas. Exclude all volatile
        // build, governance, client and world values from the fingerprint.
        let mut surface = json!({
            "version": FINGERPRINT_VERSION,
            "tools": tools::tool_definitions_for(control_enabled),
            "tool_availability": tools::tool_availability_json_for(control_enabled),
            "v2_queries": tools::v2_queries_json(),
        });
        surface.sort_all_objects();
        blake3::hash(surface.to_string().as_bytes())
            .to_hex()
            .to_string()
    })
}

/// Compute the same JSON for a running server and the offline CLI.
/// The optional expectation is a previously validated lowercase hex digest.
pub fn build_info(control_enabled: bool, expected: Option<&str>) -> Value {
    let commit = env!("VITAGENE_MCP_COMMIT");
    let hash = schema_hash(control_enabled);
    let matches = expected.map(|expected| expected == hash);
    let warning = (matches == Some(false)).then_some(
        "SchemaMismatch: check the server mode and binary path, restart vitagene-mcp and reconnect the client.",
    );
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "git_commit": (!commit.is_empty()).then_some(commit),
        "build_timestamp_unix": env!("VITAGENE_MCP_BUILD_EPOCH").parse::<u64>().expect("build.rs emits a u64"),
        "read_only": !control_enabled,
        "tool_count": tools::tool_names_for(control_enabled).len(),
        "fingerprint_version": FINGERPRINT_VERSION,
        "schema_hash": hash,
        "schema_hash_matches": matches,
        "warning": warning,
    })
}

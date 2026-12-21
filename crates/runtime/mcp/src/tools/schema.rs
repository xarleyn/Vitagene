use rmcp::model::{JsonObject, ToolAnnotations};
use serde_json::{Map, Value, json};

use crate::limits::MAX_CURSOR_HEX_CHARS;

pub(super) fn strict_object(properties: Value, required: &[&str]) -> JsonObject {
    let mut schema = Map::new();
    schema.insert("type".to_owned(), json!("object"));
    schema.insert("properties".to_owned(), properties);
    if !required.is_empty() {
        schema.insert("required".to_owned(), json!(required));
    }
    schema.insert("additionalProperties".to_owned(), json!(false));
    schema
}

pub(super) fn tool_schema(properties: Value, required: &[&str]) -> JsonObject {
    let mut schema = strict_object(properties, required);
    schema.insert(
        "$schema".to_owned(),
        json!("https://json-schema.org/draft/2020-12/schema"),
    );
    schema
}

pub(super) fn nullable(schema: Value) -> Value {
    match schema {
        Value::Object(mut map) => {
            let kind = map.remove("type");
            let mut types = match kind {
                Some(Value::String(kind)) => vec![Value::String(kind)],
                Some(Value::Array(types)) => types,
                _ => Vec::new(),
            };
            types.push(Value::String("null".to_owned()));
            let mut out = Map::new();
            out.insert("type".to_owned(), Value::Array(types));
            for (key, value) in map {
                out.insert(key, value);
            }
            Value::Object(out)
        }
        other => json!({"anyOf": [other, {"type": "null"}]}),
    }
}

pub(super) fn snapshot_fields() -> Vec<(&'static str, Value)> {
    vec![
        (
            "snapshot_tick",
            json!({
                "type": "integer",
                "minimum": 0,
                "description": "Optional expected committed tick. If it differs from the current snapshot, the call fails with code StaleSnapshot."
            }),
        ),
        (
            "snapshot_revision",
            json!({
                "type": "integer",
                "minimum": 0,
                "description": "Optional expected committed revision. If it differs from the current snapshot, the call fails with code StaleSnapshot."
            }),
        ),
    ]
}

pub(super) fn with_snapshot_fields(extra: Value) -> Value {
    let mut map = match extra {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    for (key, value) in snapshot_fields() {
        map.insert(key.to_owned(), value);
    }
    Value::Object(map)
}

pub(super) fn page_fields(limit: u32, max_limit: u32, description: &str) -> Value {
    json!({
        "limit": {
            "type": "integer",
            "minimum": 1,
            "maximum": max_limit,
            "default": limit,
            "description": description
        },
        "cursor": {
            "type": "string",
            "maxLength": MAX_CURSOR_HEX_CHARS,
            "pattern": "^([0-9a-f]{2})+$",
            "description": "Opaque gateway cursor encoded as lowercase hexadecimal; pass next_cursor from the previous page."
        }
    })
}

pub(super) fn with_page_fields(
    props: Value,
    limit: u32,
    max_limit: u32,
    description: &str,
) -> Value {
    let Value::Object(mut map) = props else {
        return props;
    };
    if let Value::Object(page) = page_fields(limit, max_limit, description) {
        for (key, value) in page {
            map.insert(key, value);
        }
    }
    Value::Object(map)
}

pub(super) fn genome_digest_property() -> Value {
    json!({
        "type": "string",
        "pattern": "^[0-9a-fA-F]{64}$",
        "minLength": 64,
        "maxLength": 64,
        "description": "Content-addressed genome digest (BLAKE3 domain VGEG1, 32 bytes) as 64 hexadecimal characters."
    })
}

pub(super) fn isa_version_property() -> Value {
    json!({
        "type": "integer",
        "minimum": 1,
        "default": u32::from(vitagene_genome::ISA_VERSION),
        "description": "ISA version of the genome; defaults to the ISA v1 version."
    })
}

pub(super) fn read_only_annotations() -> ToolAnnotations {
    ToolAnnotations::new()
        .read_only(true)
        .destructive(false)
        .idempotent(true)
        .open_world(false)
}

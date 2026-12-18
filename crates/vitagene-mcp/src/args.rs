//! Strict JSON argument parsing for read-only tools.

use serde_json::{Map, Value};
use vitagene_protocol::Digest;
use vitagene_protocol::sim::{CellBoundsV1, PageRequestV1};

use crate::error::AdapterError;
use crate::formats::hex_decode;
use crate::limits::{MAX_CURSOR_BYTES, MAX_TOOL_ARGS_BYTES};

pub type JsonMap = Map<String, Value>;

/// Accepts absent arguments or a JSON object; rejects other JSON shapes.
pub fn expect_arguments(arguments: Option<&JsonMap>) -> Result<Map<String, Value>, AdapterError> {
    match arguments {
        Some(map) => Ok(map.clone()),
        None => Ok(Map::new()),
    }
}

/// Rejects oversized or non-object argument payloads.
pub fn enforce_args_limit(arguments: Option<&JsonMap>) -> Result<(), AdapterError> {
    if let Some(map) = arguments {
        let bytes = serde_json::to_vec(map).map_err(|error| {
            AdapterError::invalid_argument(format!("invalid arguments: {error}"))
        })?;
        if bytes.len() > MAX_TOOL_ARGS_BYTES {
            return Err(AdapterError::invalid_argument(format!(
                "tool arguments are {} bytes, exceeding limit {MAX_TOOL_ARGS_BYTES}",
                bytes.len()
            )));
        }
    }
    Ok(())
}

/// Rejects any argument key not present in `allowed`.
pub fn reject_unknown(map: &Map<String, Value>, allowed: &[&str]) -> Result<(), AdapterError> {
    let mut unknown: Vec<&String> = map
        .keys()
        .filter(|key| !allowed.contains(&key.as_str()))
        .collect();
    unknown.sort();
    if let Some(key) = unknown.first() {
        return Err(AdapterError::invalid_argument(format!(
            "unknown argument `{key}`"
        )));
    }
    Ok(())
}

pub fn required_u64(map: &Map<String, Value>, key: &str) -> Result<u64, AdapterError> {
    match map.get(key) {
        Some(value) => value.as_u64().ok_or_else(|| invalid_u64(key)),
        None => Err(AdapterError::invalid_argument(format!(
            "missing required argument `{key}`"
        ))),
    }
}

pub fn optional_u64(map: &Map<String, Value>, key: &str) -> Result<Option<u64>, AdapterError> {
    match map.get(key) {
        None => Ok(None),
        Some(value) => value.as_u64().map(Some).ok_or_else(|| invalid_u64(key)),
    }
}

fn invalid_u64(key: &str) -> AdapterError {
    AdapterError::invalid_argument(format!(
        "argument `{key}` must be an unsigned 64-bit integer"
    ))
}

pub fn optional_bool(map: &Map<String, Value>, key: &str) -> Result<Option<bool>, AdapterError> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(AdapterError::invalid_argument(format!(
            "argument `{key}` must be a boolean"
        ))),
    }
}

pub fn required_i32(map: &Map<String, Value>, key: &str) -> Result<i32, AdapterError> {
    match map.get(key) {
        Some(value) => parse_i32(key, value),
        None => Err(AdapterError::invalid_argument(format!(
            "missing required argument `{key}`"
        ))),
    }
}

fn parse_i32(key: &str, value: &Value) -> Result<i32, AdapterError> {
    let Some(raw) = value.as_i64() else {
        return Err(AdapterError::invalid_argument(format!(
            "argument `{key}` must be a signed 32-bit integer"
        )));
    };
    i32::try_from(raw).map_err(|_| {
        AdapterError::invalid_argument(format!(
            "argument `{key}` is outside the signed 32-bit integer range"
        ))
    })
}

pub fn required_u16(map: &Map<String, Value>, key: &str) -> Result<u16, AdapterError> {
    let raw = required_u64(map, key)?;
    u16::try_from(raw).map_err(|_| {
        AdapterError::invalid_argument(format!(
            "argument `{key}` is outside the unsigned 16-bit integer range"
        ))
    })
}

pub fn optional_u32_bounded(
    map: &Map<String, Value>,
    key: &str,
    default: u32,
    min: u32,
    max: u32,
) -> Result<u32, AdapterError> {
    let value = match map.get(key) {
        None => default,
        Some(value) => {
            let raw = value.as_u64().ok_or_else(|| {
                AdapterError::invalid_argument(format!(
                    "argument `{key}` must be an unsigned 32-bit integer"
                ))
            })?;
            u32::try_from(raw).map_err(|_| {
                AdapterError::invalid_argument(format!(
                    "argument `{key}` is outside the unsigned 32-bit integer range"
                ))
            })?
        }
    };
    if !(min..=max).contains(&value) {
        return Err(AdapterError::invalid_argument(format!(
            "argument `{key}` value {value} is out of range {min}..={max}"
        )));
    }
    Ok(value)
}

pub fn optional_isa_version(map: &Map<String, Value>) -> Result<u32, AdapterError> {
    let default = u32::from(vitagene_genome::ISA_VERSION);
    match map.get("isa_version") {
        None => Ok(default),
        Some(value) => {
            let raw = value.as_u64().ok_or_else(|| {
                AdapterError::invalid_argument(
                    "argument `isa_version` must be an unsigned 32-bit integer".to_owned(),
                )
            })?;
            u32::try_from(raw).map_err(|_| {
                AdapterError::invalid_argument(
                    "argument `isa_version` is outside the unsigned 32-bit integer range"
                        .to_owned(),
                )
            })
        }
    }
}

pub fn required_genome_digest(map: &Map<String, Value>) -> Result<Digest, AdapterError> {
    let Some(Value::String(text)) = map.get("genome_digest") else {
        return Err(AdapterError::invalid_argument(
            "missing or non-string required argument `genome_digest`".to_owned(),
        ));
    };
    if text.len() != crate::limits::GENOME_DIGEST_HEX_CHARS {
        return Err(AdapterError::invalid_argument(format!(
            "argument `genome_digest` must be exactly {} hexadecimal characters",
            crate::limits::GENOME_DIGEST_HEX_CHARS
        )));
    }
    Digest::from_hex(text).map_err(|_| {
        AdapterError::invalid_argument("argument `genome_digest` is not valid hex".to_owned())
    })
}

/// Parses the optional opaque page request (`limit`, `cursor` as hex).
pub fn page_request(
    map: &Map<String, Value>,
    default_limit: u32,
    max_limit: u32,
) -> Result<PageRequestV1, AdapterError> {
    let limit = optional_u32_bounded(map, "limit", default_limit, 1, max_limit)?;
    let cursor = match map.get("cursor") {
        None => None,
        Some(Value::String(text)) => {
            let bytes = hex_decode(text, MAX_CURSOR_BYTES).map_err(|error| {
                AdapterError::invalid_argument(format!("argument `cursor` is invalid: {error}"))
            })?;
            if bytes.is_empty() {
                return Err(AdapterError::invalid_argument(
                    "argument `cursor` must not be empty".to_owned(),
                ));
            }
            Some(bytes)
        }
        Some(_) => {
            return Err(AdapterError::invalid_argument(
                "argument `cursor` must be a hexadecimal string".to_owned(),
            ));
        }
    };
    let page = PageRequestV1 { limit, cursor };
    page.validate().map_err(|error| {
        AdapterError::invalid_argument(format!("invalid page request: {error}"))
    })?;
    Ok(page)
}

/// Parses optional `bounds` for `get_cells`.
pub fn optional_cell_bounds(
    map: &Map<String, Value>,
) -> Result<Option<CellBoundsV1>, AdapterError> {
    let Some(value) = map.get("bounds") else {
        return Ok(None);
    };
    let Value::Object(bounds) = value else {
        return Err(AdapterError::invalid_argument(
            "argument `bounds` must be an object".to_owned(),
        ));
    };
    reject_unknown(
        bounds,
        &[
            "min_x_q16_16",
            "min_y_q16_16",
            "max_x_q16_16",
            "max_y_q16_16",
        ],
    )?;
    let bounds = CellBoundsV1 {
        min_x_q16_16: required_i32(bounds, "min_x_q16_16")?,
        min_y_q16_16: required_i32(bounds, "min_y_q16_16")?,
        max_x_q16_16: required_i32(bounds, "max_x_q16_16")?,
        max_y_q16_16: required_i32(bounds, "max_y_q16_16")?,
    };
    bounds.validate().map_err(|error| {
        AdapterError::invalid_argument(format!("argument `bounds` is invalid: {error}"))
    })?;
    Ok(Some(bounds))
}

//! Stable adapter error codes and JSON error envelopes.

use serde_json::{Map, Value, json};
use vitagene_protocol::SnapshotRefV1;
use vitagene_protocol::sim::{SimErrorCode, SimErrorV1};
use vitagene_protocol::sim_v2::{SimV2ErrorCode, SimV2ErrorV1};

use crate::formats::snapshot_json;
use crate::limits::{CLASS_UNTRUSTED_WORLD, UNTRUSTED_NOTICE};

/// Stable adapter tool error codes (independent from JSON-RPC protocol errors).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    InvalidArgument,
    Unavailable,
    StaleSnapshot,
    NotFound,
    Timeout,
    ResponseTooLarge,
    QuotaExceeded,
    PolicyDenied,
    Busy,
    Gateway,
    Internal,
}

impl ErrorCode {
    /// All stable adapter error codes in deterministic documentation order.
    pub const ALL: &'static [Self] = &[
        Self::InvalidArgument,
        Self::Unavailable,
        Self::StaleSnapshot,
        Self::NotFound,
        Self::Timeout,
        Self::ResponseTooLarge,
        Self::QuotaExceeded,
        Self::PolicyDenied,
        Self::Busy,
        Self::Gateway,
        Self::Internal,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidArgument => "InvalidArgument",
            Self::Unavailable => "Unavailable",
            Self::StaleSnapshot => "StaleSnapshot",
            Self::NotFound => "NotFound",
            Self::Timeout => "Timeout",
            Self::ResponseTooLarge => "ResponseTooLarge",
            Self::QuotaExceeded => "QuotaExceeded",
            Self::PolicyDenied => "PolicyDenied",
            Self::Busy => "Busy",
            Self::Gateway => "Gateway",
            Self::Internal => "Internal",
        }
    }
}

/// Domain error returned by the adapter core; converted to an MCP tool
/// result with `isError: true`.
#[derive(Debug, Clone)]
pub struct AdapterError {
    pub code: ErrorCode,
    pub message: String,
    pub retryable: bool,
    pub hint: Option<String>,
    pub snapshot: Option<Box<SnapshotRefV1>>,
    pub gateway: Option<Box<SimErrorV1>>,
    pub gateway_v2: Option<Box<SimV2ErrorV1>>,
    pub extra: Option<Box<Value>>,
}

impl AdapterError {
    fn new(code: ErrorCode, message: impl Into<String>, retryable: bool) -> Self {
        Self {
            code,
            message: message.into(),
            retryable,
            hint: None,
            snapshot: None,
            gateway: None,
            gateway_v2: None,
            extra: None,
        }
    }

    pub fn invalid_argument(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidArgument, message, false)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::NotFound, message, false)
    }

    pub fn timeout(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Timeout, message, true)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, message, false)
    }

    pub fn response_too_large(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::ResponseTooLarge, message, false)
    }

    pub fn stale_snapshot(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::StaleSnapshot, message, true)
    }

    pub fn quota_exceeded(message: impl Into<String>, retryable: bool) -> Self {
        Self::new(ErrorCode::QuotaExceeded, message, retryable)
    }

    pub fn policy_denied(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::PolicyDenied, message, false)
    }

    pub fn busy(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Busy, message, true)
    }

    pub fn unavailable(
        message: impl Into<String>,
        view: &str,
        query_id: &str,
        dependency: &str,
        docs: &str,
    ) -> Self {
        let mut error = Self::new(ErrorCode::Unavailable, message, false);
        error.extra = Some(Box::new(json!({
            "view": view,
            "query_id": query_id,
            "dependency": dependency,
            "docs": docs,
        })));
        error
    }

    fn map_core_sim_code(code: SimErrorCode) -> ErrorCode {
        match code {
            SimErrorCode::StaleSnapshot
            | SimErrorCode::StaleEpoch
            | SimErrorCode::RevisionConflict => ErrorCode::StaleSnapshot,
            SimErrorCode::NotFound => ErrorCode::NotFound,
            SimErrorCode::InvalidArgument | SimErrorCode::InvalidPayload => {
                ErrorCode::InvalidArgument
            }
            SimErrorCode::Busy => ErrorCode::Busy,
            SimErrorCode::QuotaExceeded => ErrorCode::QuotaExceeded,
            _ => ErrorCode::Gateway,
        }
    }

    fn stale_snapshot_hint(&mut self) {
        if self.code == ErrorCode::StaleSnapshot {
            self.hint = Some(
                "Re-read the current snapshot (tick/revision), discard stale cursors and retry the read-only query."
                    .to_owned(),
            );
        }
    }

    /// Maps a typed `SimErrorV1` gateway error to a stable adapter error.
    pub fn from_sim_error(error: SimErrorV1) -> Self {
        let code = Self::map_core_sim_code(error.code);
        let detail = error.detail.clone();
        let retryable = error.retryable;
        let mut mapped = Self::new(code, detail, retryable);
        mapped.gateway = Some(Box::new(error));
        mapped.stale_snapshot_hint();
        mapped
    }

    /// Maps a typed v2.1 `SimV2ErrorV1` query error to a stable adapter error.
    pub fn from_sim_v2_error(error: SimV2ErrorV1) -> Self {
        let code = match error.code {
            SimV2ErrorCode::Core(core) => Self::map_core_sim_code(core),
            SimV2ErrorCode::Extension(extension) => {
                let _ = extension;
                ErrorCode::Gateway
            }
        };
        let detail = error.detail.clone();
        let retryable = error.retryable;
        let mut mapped = Self::new(code, detail, retryable);
        mapped.gateway_v2 = Some(Box::new(error));
        mapped.stale_snapshot_hint();
        mapped
    }

    pub fn with_snapshot(mut self, snapshot: SnapshotRefV1) -> Self {
        self.snapshot = Some(Box::new(snapshot));
        self
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn with_extra(mut self, extra: Value) -> Self {
        self.extra = Some(Box::new(extra));
        self
    }

    /// Converts the error into the structured JSON payload for `isError: true`.
    pub fn to_json(&self, world_id_hex: Option<&str>) -> Value {
        let mut root = Map::new();
        root.insert("ok".to_owned(), Value::Bool(false));
        root.insert(
            "data_classification".to_owned(),
            Value::String(CLASS_UNTRUSTED_WORLD.to_owned()),
        );
        root.insert(
            "notice".to_owned(),
            Value::String(UNTRUSTED_NOTICE.to_owned()),
        );
        if let Some(world_id) = world_id_hex {
            root.insert("world_id".to_owned(), Value::String(world_id.to_owned()));
        }
        if let Some(snapshot) = &self.snapshot {
            root.insert("snapshot".to_owned(), snapshot_json(snapshot));
        }

        let mut error = Map::new();
        error.insert(
            "code".to_owned(),
            Value::String(self.code.as_str().to_owned()),
        );
        error.insert("message".to_owned(), Value::String(self.message.clone()));
        error.insert("retryable".to_owned(), Value::Bool(self.retryable));
        if let Some(hint) = &self.hint {
            error.insert("hint".to_owned(), Value::String(hint.clone()));
        }
        if let Some(extra) = &self.extra
            && let Value::Object(extra) = extra.as_ref()
        {
            for (key, value) in extra {
                if !error.contains_key(key) {
                    error.insert(key.clone(), value.clone());
                }
            }
        }
        if let Some(gateway) = &self.gateway {
            error.insert(
                "gateway".to_owned(),
                json!({
                    "code": gateway.code.name(),
                    "code_id": gateway.code.as_u16(),
                    "retryable": gateway.retryable,
                    "detail": gateway.detail,
                }),
            );
        }
        if let Some(gateway) = &self.gateway_v2 {
            let (space, code_id) = match gateway.code {
                SimV2ErrorCode::Core(code) => ("core", code.as_u16()),
                SimV2ErrorCode::Extension(code) => ("extension", code.as_u16()),
            };
            error.insert(
                "gateway".to_owned(),
                json!({
                    "code_space": space,
                    "code": gateway.code.to_string(),
                    "code_id": code_id,
                    "retryable": gateway.retryable,
                    "detail": gateway.detail,
                }),
            );
        }
        root.insert("error".to_owned(), Value::Object(error));
        Value::Object(root)
    }
}

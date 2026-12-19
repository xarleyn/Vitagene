use super::*;
use rusqlite::Row;
use vitagene_protocol::{BranchId, CheckpointId, Digest, ObjectKind, WorldId};

use super::{BranchRow, CatalogObjectRow, CheckpointRow, CheckpointStatus};
use crate::error::PersistenceError;

/// Validate a checkpoint tag (non-empty, <= 128 bytes, no control chars).
pub fn validate_tag(tag: &str) -> Result<(), PersistenceError> {
    if tag.is_empty() || tag.len() > 128 || tag.chars().any(char::is_control) {
        return Err(PersistenceError::InvalidTag(format!(
            "tag must be 1..=128 bytes without control characters: {tag:?}"
        )));
    }
    Ok(())
}

pub(crate) fn validate_branch_name(name: &str) -> Result<(), PersistenceError> {
    if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
        return Err(PersistenceError::InvalidRequest(format!(
            "branch name must be 1..=128 bytes without control characters: {name:?}"
        )));
    }
    Ok(())
}

pub(crate) fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

pub(super) fn raw_bytes_to_i64(value: u64) -> Result<i64, PersistenceError> {
    i64::try_from(value).map_err(|_| PersistenceError::ValueOutOfRange("object byte count"))
}

pub(super) fn digest_from_blob(blob: &[u8]) -> Result<Digest, PersistenceError> {
    let bytes: [u8; 32] = blob.try_into().map_err(|_| {
        PersistenceError::InvalidCatalogData(format!(
            "digest blob has length {}, expected 32",
            blob.len()
        ))
    })?;
    Ok(Digest::from_bytes(bytes))
}

pub(super) fn world_id_from_blob(blob: &[u8]) -> Result<WorldId, PersistenceError> {
    let bytes: [u8; 16] = blob.try_into().map_err(|_| {
        PersistenceError::InvalidCatalogData(format!(
            "world id blob has length {}, expected 16",
            blob.len()
        ))
    })?;
    Ok(WorldId::from_bytes(bytes))
}

pub(super) fn branch_id_from_blob(blob: &[u8]) -> Result<BranchId, PersistenceError> {
    let bytes: [u8; 16] = blob.try_into().map_err(|_| {
        PersistenceError::InvalidCatalogData(format!(
            "branch id blob has length {}, expected 16",
            blob.len()
        ))
    })?;
    Ok(BranchId::from_bytes(bytes))
}

pub(super) fn checkpoint_from_blob(blob: &[u8]) -> Result<CheckpointId, PersistenceError> {
    let digest = digest_from_blob(blob)?;
    Ok(CheckpointId::from_digest(digest))
}

pub(super) fn opt_checkpoint_from_blob(
    blob: Option<Vec<u8>>,
) -> Result<Option<CheckpointId>, PersistenceError> {
    match blob {
        Some(b) => Ok(Some(checkpoint_from_blob(&b)?)),
        None => Ok(None),
    }
}

pub(super) fn row_to_checkpoint(
    row: &Row<'_>,
) -> rusqlite::Result<Result<CheckpointRow, PersistenceError>> {
    let id_blob: Vec<u8> = row.get(0)?;
    let world_blob: Vec<u8> = row.get(1)?;
    let branch_blob: Vec<u8> = row.get(2)?;
    let parent_blob: Option<Vec<u8>> = row.get(3)?;
    let tick: i64 = row.get(4)?;
    let created_at: i64 = row.get(5)?;
    let state_blob: Vec<u8> = row.get(6)?;
    let status_text: String = row.get(7)?;
    let pinned: i64 = row.get(8)?;
    Ok((|| {
        let id = checkpoint_from_blob(&id_blob)?;
        let world_id = world_id_from_blob(&world_blob)?;
        let branch_id = branch_id_from_blob(&branch_blob)?;
        let parent_id = opt_checkpoint_from_blob(parent_blob)?;
        let tick = u64::try_from(tick).map_err(|_| {
            PersistenceError::InvalidCatalogData("negative checkpoint tick".to_owned())
        })?;
        let state_hash = digest_from_blob(&state_blob)?;
        let status = CheckpointStatus::parse(&status_text)?;
        let pinned = match pinned {
            0 => false,
            1 => true,
            other => {
                return Err(PersistenceError::InvalidCatalogData(format!(
                    "invalid pinned flag {other}"
                )));
            }
        };
        Ok(CheckpointRow {
            id,
            world_id,
            branch_id,
            parent_id,
            tick,
            created_at,
            state_hash,
            status,
            pinned,
        })
    })())
}

pub(super) fn row_to_branch(
    row: &Row<'_>,
) -> rusqlite::Result<Result<BranchRow, PersistenceError>> {
    let id_blob: Vec<u8> = row.get(0)?;
    let world_blob: Vec<u8> = row.get(1)?;
    let name: String = row.get(2)?;
    let head_blob: Option<Vec<u8>> = row.get(3)?;
    let fork_blob: Option<Vec<u8>> = row.get(4)?;
    let created_at: i64 = row.get(5)?;
    Ok((|| {
        Ok(BranchRow {
            id: branch_id_from_blob(&id_blob)?,
            world_id: world_id_from_blob(&world_blob)?,
            name,
            head_checkpoint: opt_checkpoint_from_blob(head_blob)?,
            fork_checkpoint: opt_checkpoint_from_blob(fork_blob)?,
            created_at,
        })
    })())
}

pub(super) fn row_to_object(
    row: &Row<'_>,
) -> rusqlite::Result<Result<CatalogObjectRow, PersistenceError>> {
    let hash_blob: Vec<u8> = row.get(0)?;
    let kind: i64 = row.get(1)?;
    let schema_version: i64 = row.get(2)?;
    let raw_bytes: i64 = row.get(3)?;
    let stored_bytes: i64 = row.get(4)?;
    Ok((|| {
        let digest = digest_from_blob(&hash_blob)?;
        let kind_u16 = u16::try_from(kind).map_err(|_| {
            PersistenceError::InvalidCatalogData(format!("invalid object kind {kind}"))
        })?;
        let kind = ObjectKind::from_u16(kind_u16).map_err(|_| {
            PersistenceError::InvalidCatalogData(format!("unknown object kind {kind}"))
        })?;
        let schema_version = u16::try_from(schema_version).map_err(|_| {
            PersistenceError::InvalidCatalogData(format!("invalid schema version {schema_version}"))
        })?;
        let raw_bytes = u64::try_from(raw_bytes).map_err(|_| {
            PersistenceError::InvalidCatalogData(format!("negative raw_bytes {raw_bytes}"))
        })?;
        let stored_bytes = u64::try_from(stored_bytes).map_err(|_| {
            PersistenceError::InvalidCatalogData(format!("negative stored_bytes {stored_bytes}"))
        })?;
        Ok(CatalogObjectRow {
            digest,
            kind,
            schema_version,
            raw_bytes,
            stored_bytes,
        })
    })())
}

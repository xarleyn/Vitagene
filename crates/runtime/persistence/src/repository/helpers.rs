use std::fs;

use rusqlite::TransactionBehavior;
use vitagene_protocol::{Digest, ObjectKind};

use super::WorldRepository;
use crate::cas::StoredHeader;
use crate::catalog::ObjectRecord;
use crate::error::PersistenceError;

/// Another repository handle can adopt our newly created files. Serialize
/// the last reference check and unlink with catalog publication. On any
/// uncertainty leave the object for GC.
pub(crate) fn rollback_created_objects(repo: &WorldRepository, created: &[Digest]) {
    if created.is_empty() {
        return;
    }
    let Ok(mut conn) = repo.catalog.conn() else {
        return;
    };
    let Ok(tx) = conn.transaction_with_behavior(TransactionBehavior::Immediate) else {
        return;
    };
    let Ok(mut query) = tx.prepare("SELECT EXISTS(SELECT 1 FROM objects WHERE hash = ?1)") else {
        return;
    };
    for digest in created {
        let registered =
            query.query_row([digest.as_bytes().as_slice()], |row| row.get::<_, bool>(0));
        if let Ok(false) = registered {
            let _ = fs::remove_file(repo.cas.object_path(digest));
        }
    }
}

impl WorldRepository {
    /// A concurrent rollback may have removed a reused but unregistered file
    /// since preparation. Check it under the same IMMEDIATE lock as insertion.
    pub(crate) fn check_prepared_object(
        &self,
        object: &ObjectRecord,
    ) -> Result<(), PersistenceError> {
        let path = self.cas.object_path(&object.digest);
        let metadata = fs::metadata(&path).map_err(|err| PersistenceError::io(path, err))?;
        if !metadata.is_file() || metadata.len() != object.stored_bytes {
            return Err(PersistenceError::corrupt(
                object.digest,
                "prepared object changed before publication",
            ));
        }
        Ok(())
    }
}

pub(super) fn header_mismatch(
    header: &StoredHeader,
    kind: ObjectKind,
    schema_version: u16,
    raw_bytes: u64,
    stored_bytes: u64,
) -> Option<String> {
    if header.kind != kind || header.schema_version != schema_version {
        return Some(format!(
            "header kind {} v{} disagrees with catalog {} v{}",
            header.kind, header.schema_version, kind, schema_version
        ));
    }
    if header.uncompressed_length != raw_bytes {
        return Some(format!(
            "header uncompressed_length {} disagrees with catalog raw_bytes {raw_bytes}",
            header.uncompressed_length
        ));
    }
    if header.stored_bytes != stored_bytes {
        return Some(format!(
            "file stored_bytes {} disagrees with catalog stored_bytes {stored_bytes}",
            header.stored_bytes
        ));
    }
    None
}

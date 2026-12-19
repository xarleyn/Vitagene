use std::fs;

use vitagene_protocol::{Digest, ObjectKind};

use super::WorldRepository;
use crate::cas::StoredHeader;

/// Best-effort rollback of object files newly created by a failed commit or
/// import attempt. Only call under the writer lock and only for digests that
/// did not exist before the attempt (never catalog-referenced).
pub(crate) fn rollback_created_objects(repo: &WorldRepository, created: &[Digest]) {
    for digest in created {
        let path = repo.cas.object_path(digest);
        let _ = fs::remove_file(path);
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

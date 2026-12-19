use super::*;
use std::collections::{BTreeMap, BTreeSet};

use vitagene_protocol::{
    CheckpointId, Digest, ManifestV1, ObjectKind, ProtocolError, VersionRegistry,
};

use super::helpers::header_mismatch;
use super::{CheckpointHealth, CorruptObject, VerifyReport, WorldRepository};
use crate::error::PersistenceError;

impl WorldRepository {
    /// Verify catalog and CAS objects.
    ///
    /// - `full = false` (quick): checks catalog integrity, object existence,
    ///   `.vgo` header/framing structural validity and metadata consistency
    ///   with the catalog without decompressing payloads.
    /// - `full = true`: additionally decompresses and verifies every payload
    ///   digest, decodes manifests, verifies state hashes, and checks manifest
    ///   descriptor closure against the objects table/CAS.
    pub fn verify(&self, full: bool) -> Result<VerifyReport, PersistenceError> {
        let mut catalog_issues = self.catalog.integrity_issues()?;
        let object_rows = self.catalog.object_rows()?;
        let checkpoint_objects = self.catalog.checkpoint_objects()?;
        let checkpoints = self.catalog.checkpoint_rows()?;

        let object_map: BTreeMap<Digest, crate::catalog::CatalogObjectRow> = object_rows
            .iter()
            .cloned()
            .map(|row| (row.digest, row))
            .collect();
        let checkpoint_ids: BTreeSet<CheckpointId> = checkpoints.iter().map(|cp| cp.id).collect();
        let mut closure_edges: BTreeSet<(CheckpointId, Digest)> = BTreeSet::new();
        for (cp_id, digest) in &checkpoint_objects {
            closure_edges.insert((*cp_id, *digest));
            if !checkpoint_ids.contains(cp_id) {
                catalog_issues.push(format!(
                    "checkpoint_objects references missing checkpoint {cp_id}"
                ));
            }
            if !object_map.contains_key(digest) {
                catalog_issues.push(format!(
                    "checkpoint_objects ({cp_id}, {digest}) references missing objects row"
                ));
            }
        }

        let mut missing: BTreeSet<Digest> = BTreeSet::new();
        let mut corrupt: BTreeMap<Digest, String> = BTreeMap::new();
        let mut closure_issues: Vec<String> = Vec::new();

        for row in &object_rows {
            let digest = row.digest;
            if !self.cas.object_exists(&digest) {
                missing.insert(digest);
                continue;
            }
            if full {
                match self.cas.get_checked(&digest, row.kind, row.schema_version) {
                    Ok(obj) => {
                        if obj.raw_bytes != row.raw_bytes || obj.stored_bytes != row.stored_bytes {
                            corrupt.insert(
                                digest,
                                format!(
                                    "catalog sizes raw={}/stored={} differ from object raw={}/stored={}",
                                    row.raw_bytes,
                                    row.stored_bytes,
                                    obj.raw_bytes,
                                    obj.stored_bytes
                                ),
                            );
                            continue;
                        }
                        if row.kind == ObjectKind::Manifest {
                            match ManifestV1::decode_payload(&obj.payload) {
                                Ok(manifest) => {
                                    let id = CheckpointId::from_digest(digest);
                                    match manifest.checkpoint_id() {
                                        Ok(computed) if computed == id => {}
                                        Ok(computed) => {
                                            corrupt.insert(
                                                digest,
                                                format!(
                                                    "manifest checkpoint id mismatch: computed {computed}"
                                                ),
                                            );
                                            continue;
                                        }
                                        Err(err) => {
                                            corrupt.insert(digest, err.to_string());
                                            continue;
                                        }
                                    }
                                    if let Err(err) = manifest.verify_state_hash() {
                                        corrupt.insert(digest, err.to_string());
                                        continue;
                                    }
                                }
                                Err(err) => {
                                    corrupt.insert(digest, err.to_string());
                                    continue;
                                }
                            }
                        }
                    }
                    Err(PersistenceError::ObjectNotFound { .. }) => {
                        missing.insert(digest);
                    }
                    Err(err) => {
                        corrupt.insert(digest, err.to_string());
                    }
                }
            } else {
                match self.cas.inspect_header(&digest) {
                    Ok(header) => {
                        if let Some(reason) = header_mismatch(
                            &header,
                            row.kind,
                            row.schema_version,
                            row.raw_bytes,
                            row.stored_bytes,
                        ) {
                            corrupt.insert(digest, reason);
                        }
                    }
                    Err(PersistenceError::ObjectNotFound { .. }) => {
                        missing.insert(digest);
                    }
                    Err(err) => {
                        corrupt.insert(digest, err.to_string());
                    }
                }
            }
        }

        for cp in &checkpoints {
            if cp.status != CheckpointStatus::Committed {
                continue;
            }
            let manifest_digest = cp.id.to_digest();
            if !closure_edges.contains(&(cp.id, manifest_digest)) {
                catalog_issues.push(format!(
                    "checkpoint {} has no checkpoint_objects edge to its manifest",
                    cp.id
                ));
            }
            if !full {
                continue;
            }
            let manifest_payload = match self.cas.get_checked(
                &manifest_digest,
                ObjectKind::Manifest,
                V1_SCHEMA_VERSION,
            ) {
                Ok(obj) => obj.payload,
                Err(_) => continue, // already reported in object pass
            };
            let manifest = match ManifestV1::decode_payload(&manifest_payload) {
                Ok(m) => m,
                Err(_) => continue, // already reported
            };
            if manifest.world_id != cp.world_id
                || manifest.branch_id != cp.branch_id
                || manifest.tick != cp.tick
            {
                closure_issues.push(format!(
                    "checkpoint {} manifest metadata disagrees with catalog",
                    cp.id
                ));
            }
            if manifest.state_hash != cp.state_hash {
                closure_issues.push(format!(
                    "checkpoint {} manifest state_hash disagrees with catalog",
                    cp.id
                ));
            }
            for desc in &manifest.sections {
                match desc.object_kind() {
                    Ok(kind) => {
                        if let Err(err) = VersionRegistry::V2.check(kind, desc.schema_version) {
                            if desc.required {
                                closure_issues.push(format!(
                                    "checkpoint {} requires unsupported section {} v{}: {err}",
                                    cp.id, desc.kind, desc.schema_version
                                ));
                            }
                            continue;
                        }
                        match object_map.get(&desc.object_digest) {
                            Some(obj) => {
                                if obj.kind != kind || obj.schema_version != desc.schema_version {
                                    closure_issues.push(format!(
                                        "checkpoint {} section {} v{} digest {} catalog metadata mismatch",
                                        cp.id, desc.kind, desc.schema_version, desc.object_digest
                                    ));
                                }
                            }
                            None => {
                                if self.cas.object_exists(&desc.object_digest) {
                                    catalog_issues.push(format!(
                                        "checkpoint {} references object {} missing from objects table",
                                        cp.id, desc.object_digest
                                    ));
                                } else {
                                    missing.insert(desc.object_digest);
                                }
                            }
                        }
                        if desc.required && !closure_edges.contains(&(cp.id, desc.object_digest)) {
                            closure_issues.push(format!(
                                "checkpoint {} missing checkpoint_objects edge for {}",
                                cp.id, desc.object_digest
                            ));
                        }
                    }
                    Err(_) => {
                        if desc.required {
                            closure_issues.push(format!(
                                "checkpoint {} requires unknown section kind {}",
                                cp.id, desc.kind
                            ));
                        }
                    }
                }
            }
        }

        // A branch head must reference an existing catalog checkpoint.
        for branch in self.catalog.branch_rows()? {
            if let Some(head) = branch.head_checkpoint
                && !checkpoint_ids.contains(&head)
            {
                catalog_issues.push(format!(
                    "branch {} head {} missing from checkpoints table",
                    branch.id, head
                ));
            }
        }

        Ok(VerifyReport {
            full,
            objects_checked: object_rows.len() as u64,
            checkpoints_checked: checkpoints.len() as u64,
            missing_objects: missing.into_iter().collect(),
            corrupt_objects: corrupt
                .into_iter()
                .map(|(digest, reason)| CorruptObject { digest, reason })
                .collect(),
            catalog_issues,
            closure_issues,
        })
    }

    /// Verify a single checkpoint: catalog status, manifest integrity, state
    /// hash and every reachable section object (presence, kind/schema, hash).
    /// Missing/corrupt objects are reported in the result rather than silently
    /// ignored; an unknown checkpoint id returns `CheckpointNotFound`.
    pub fn verify_checkpoint(
        &self,
        id: CheckpointId,
    ) -> Result<CheckpointHealth, PersistenceError> {
        let row = self
            .catalog
            .checkpoint_row(id)?
            .ok_or(PersistenceError::CheckpointNotFound { id })?;
        let mut issues: Vec<String> = Vec::new();
        if row.status != CheckpointStatus::Committed {
            issues.push("checkpoint is pruned".to_owned());
            let manifest_present = self.cas.object_exists(&id.to_digest());
            return Ok(CheckpointHealth {
                id,
                status: row.status,
                healthy: false,
                manifest_present,
                manifest_valid: false,
                objects_total: 0,
                objects_ok: 0,
                missing_objects: Vec::new(),
                corrupt_objects: Vec::new(),
                issues,
            });
        }

        let mut missing: BTreeSet<Digest> = BTreeSet::new();
        let mut corrupt: BTreeMap<Digest, String> = BTreeMap::new();
        let manifest_digest = id.to_digest();
        let mut manifest_present = false;
        let mut manifest_valid = false;
        let mut objects_total = 1u64;
        let mut objects_ok = 0u64;

        match self
            .cas
            .get_checked(&manifest_digest, ObjectKind::Manifest, V1_SCHEMA_VERSION)
        {
            Ok(object) => {
                manifest_present = true;
                match ManifestV1::decode_payload(&object.payload) {
                    Ok(manifest) => {
                        let mut identity_ok = true;
                        match manifest.checkpoint_id() {
                            Ok(computed) if computed == id => {}
                            Ok(computed) => {
                                issues.push(format!(
                                    "manifest checkpoint id mismatch: computed {computed}"
                                ));
                                identity_ok = false;
                            }
                            Err(err) => {
                                issues.push(format!("manifest checkpoint id error: {err}"));
                                identity_ok = false;
                            }
                        }
                        if let Err(err) = manifest.verify_state_hash() {
                            issues.push(format!("manifest state hash error: {err}"));
                            identity_ok = false;
                        }
                        if let Err(err) = self.check_manifest_against_row(&manifest, &row) {
                            issues.push(format!("manifest/catalog mismatch: {err}"));
                        }
                        if identity_ok {
                            manifest_valid = true;
                            objects_ok += 1;
                        }
                        let object_rows: BTreeMap<Digest, crate::catalog::CatalogObjectRow> = self
                            .catalog
                            .object_rows()?
                            .into_iter()
                            .map(|r| (r.digest, r))
                            .collect();
                        for desc in &manifest.sections {
                            let kind = match desc.object_kind() {
                                Ok(kind) => kind,
                                Err(err) => {
                                    if desc.required {
                                        issues.push(format!(
                                            "required section kind {} unsupported: {err}",
                                            desc.kind
                                        ));
                                    }
                                    continue;
                                }
                            };
                            if let Err(err) = VersionRegistry::V2.check(kind, desc.schema_version) {
                                if desc.required {
                                    issues.push(format!(
                                        "required section {} v{} unsupported: {err}",
                                        desc.kind, desc.schema_version
                                    ));
                                }
                                continue;
                            }
                            if kind == ObjectKind::Manifest {
                                issues.push(
                                    "manifest kind is not allowed as a snapshot section".to_owned(),
                                );
                                continue;
                            }
                            objects_total += 1;
                            let catalog_row = object_rows.get(&desc.object_digest);
                            if catalog_row.is_none() {
                                issues.push(format!(
                                    "section {} references object {} missing from objects table",
                                    desc.kind, desc.object_digest
                                ));
                            }
                            match self.cas.get_checked(
                                &desc.object_digest,
                                kind,
                                desc.schema_version,
                            ) {
                                Ok(obj) => {
                                    if let Some(catalog_row) = catalog_row {
                                        if catalog_row.kind != kind
                                            || catalog_row.schema_version != desc.schema_version
                                        {
                                            corrupt.insert(
                                                desc.object_digest,
                                                format!(
                                                    "catalog metadata {} v{} differs from section {} v{}",
                                                    catalog_row.kind,
                                                    catalog_row.schema_version,
                                                    kind,
                                                    desc.schema_version
                                                ),
                                            );
                                            continue;
                                        }
                                        if catalog_row.raw_bytes != obj.raw_bytes
                                            || catalog_row.stored_bytes != obj.stored_bytes
                                        {
                                            corrupt.insert(
                                                desc.object_digest,
                                                format!(
                                                    "catalog sizes raw={}/stored={} differ from object raw={}/stored={}",
                                                    catalog_row.raw_bytes,
                                                    catalog_row.stored_bytes,
                                                    obj.raw_bytes,
                                                    obj.stored_bytes
                                                ),
                                            );
                                            continue;
                                        }
                                    }
                                    objects_ok += 1;
                                }
                                Err(PersistenceError::ObjectNotFound { digest }) => {
                                    missing.insert(digest);
                                }
                                Err(PersistenceError::CorruptObject { digest, reason }) => {
                                    corrupt.insert(digest, reason);
                                }
                                Err(err) => {
                                    corrupt.insert(desc.object_digest, err.to_string());
                                }
                            }
                        }
                    }
                    Err(err) => {
                        issues.push(format!("manifest payload decode failed: {err}"));
                    }
                }
            }
            Err(PersistenceError::ObjectNotFound { .. }) => {
                missing.insert(manifest_digest);
                issues.push("manifest object is missing".to_owned());
            }
            Err(PersistenceError::CorruptObject { digest, reason }) => {
                corrupt.insert(digest, reason);
            }
            Err(err) => {
                corrupt.insert(manifest_digest, err.to_string());
            }
        }

        let healthy = row.status == CheckpointStatus::Committed
            && manifest_valid
            && missing.is_empty()
            && corrupt.is_empty()
            && issues.is_empty();
        Ok(CheckpointHealth {
            id,
            status: row.status,
            healthy,
            manifest_present,
            manifest_valid,
            objects_total,
            objects_ok,
            missing_objects: missing.into_iter().collect(),
            corrupt_objects: corrupt
                .into_iter()
                .map(|(digest, reason)| CorruptObject { digest, reason })
                .collect(),
            issues,
        })
    }

    pub(super) fn read_manifest_object(
        &self,
        id: CheckpointId,
    ) -> Result<ManifestV1, PersistenceError> {
        let object =
            self.cas
                .get_checked(&id.to_digest(), ObjectKind::Manifest, V1_SCHEMA_VERSION)?;
        let manifest = ManifestV1::decode_payload(&object.payload)?;
        let computed = manifest.checkpoint_id()?;
        if computed != id {
            return Err(PersistenceError::ManifestDigestMismatch {
                expected: id,
                actual: computed,
            });
        }
        match manifest.verify_state_hash() {
            Ok(()) => {}
            Err(ProtocolError::DigestMismatch { expected, actual }) => {
                return Err(PersistenceError::StateHashMismatch { expected, actual });
            }
            Err(err) => return Err(err.into()),
        }
        Ok(manifest)
    }

    pub(super) fn check_manifest_against_row(
        &self,
        manifest: &ManifestV1,
        row: &crate::catalog::CheckpointRow,
    ) -> Result<(), PersistenceError> {
        if manifest.world_id != row.world_id
            || manifest.branch_id != row.branch_id
            || manifest.tick != row.tick
        {
            return Err(PersistenceError::InvalidCatalogData(format!(
                "checkpoint {} manifest metadata disagrees with catalog row",
                row.id
            )));
        }
        if manifest.state_hash != row.state_hash {
            return Err(PersistenceError::StateHashMismatch {
                expected: row.state_hash,
                actual: manifest.state_hash,
            });
        }
        Ok(())
    }
}

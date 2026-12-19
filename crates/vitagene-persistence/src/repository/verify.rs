use super::*;
use std::collections::{BTreeMap, BTreeSet};

use vitagene_protocol::{
    CheckpointId, Digest, ManifestV1, ObjectKind, ProtocolError, SectionDescriptorV1,
    V1_SCHEMA_VERSION, V2_SCHEMA_VERSION, VersionRegistry, WorldSnapshot, WorldSnapshotV2,
};

use super::helpers::header_mismatch;
use super::{CheckpointHealth, CorruptObject, VerifyReport, WorldRepository};
use crate::error::PersistenceError;

#[derive(Debug, Default)]
struct DeepVerifyResult {
    sections_checked: u64,
    issues: Vec<String>,
    missing: BTreeSet<Digest>,
    corrupt: BTreeMap<Digest, String>,
}

fn descriptor_signature(desc: &SectionDescriptorV1) -> (u16, u16, Vec<u8>, Digest, bool) {
    (
        desc.kind,
        desc.schema_version,
        desc.logical_key.clone(),
        desc.object_digest,
        desc.required,
    )
}

impl DeepVerifyResult {
    fn issue(&mut self, message: impl Into<String>) {
        let message = message.into();
        if !self.issues.contains(&message) {
            self.issues.push(message);
        }
    }
}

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
        let mut snapshot_issues: Vec<String> = Vec::new();
        let mut sections_checked = 0u64;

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

            // Deep verify: decode every v1/v2 section payload and validate
            // snapshot-level invariants against the manifest/catalog.
            let deep = self.deep_verify_manifest(cp.id, &manifest, cp.state_hash)?;
            sections_checked += deep.sections_checked;
            for digest in deep.missing {
                missing.insert(digest);
            }
            for (digest, reason) in deep.corrupt {
                corrupt.entry(digest).or_insert(reason);
            }
            snapshot_issues.extend(deep.issues);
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
            sections_checked,
            missing_objects: missing.into_iter().collect(),
            corrupt_objects: corrupt
                .into_iter()
                .map(|(digest, reason)| CorruptObject { digest, reason })
                .collect(),
            catalog_issues,
            closure_issues,
            snapshot_issues,
        })
    }

    /// Decode all v1/v2 section payloads for one manifest and validate:
    /// per-section CAS content verification (hash/decompression errors are
    /// classified as CAS corruption), full snapshot DTO decoding via the
    /// schema-selected decoder, manifest/snapshot identity (world_id, tick),
    /// canonical re-encoding descriptor equality and state-hash agreement.
    fn deep_verify_manifest(
        &self,
        id: CheckpointId,
        manifest: &ManifestV1,
        expected_state_hash: Digest,
    ) -> Result<DeepVerifyResult, PersistenceError> {
        let mut result = DeepVerifyResult::default();
        let mut payloads: BTreeMap<(u16, Vec<u8>), Vec<u8>> = BTreeMap::new();
        let mut skipped_optional = 0usize;
        let mut object_failure = false;

        for desc in &manifest.sections {
            let kind = match desc.object_kind() {
                Ok(kind) => kind,
                Err(_) => {
                    if desc.required {
                        result.issue(format!(
                            "checkpoint {id}: required section kind {} is unknown",
                            desc.kind
                        ));
                    } else {
                        skipped_optional += 1;
                    }
                    continue;
                }
            };
            if kind == ObjectKind::Manifest {
                result.issue(format!(
                    "checkpoint {id}: manifest kind is not allowed as a snapshot section"
                ));
                continue;
            }
            let registry_ok = match manifest.snapshot_schema_version {
                V1_SCHEMA_VERSION => VersionRegistry::V1.check(kind, desc.schema_version).is_ok(),
                V2_SCHEMA_VERSION => {
                    VersionRegistry::V2.check(kind, desc.schema_version).is_ok()
                        && desc.schema_version == V2_SCHEMA_VERSION
                }
                _ => false,
            };
            if !registry_ok {
                if desc.required {
                    result.issue(format!(
                        "checkpoint {id}: required section {} v{} is unsupported",
                        desc.kind, desc.schema_version
                    ));
                } else {
                    skipped_optional += 1;
                }
                continue;
            }
            match self
                .cas
                .get_checked(&desc.object_digest, kind, desc.schema_version)
            {
                Ok(object) => {
                    result.sections_checked += 1;
                    payloads.insert((desc.kind, desc.logical_key.clone()), object.payload);
                }
                Err(PersistenceError::ObjectNotFound { digest }) => {
                    object_failure = true;
                    result.missing.insert(digest);
                }
                Err(PersistenceError::CorruptObject { digest, reason }) => {
                    object_failure = true;
                    result.corrupt.insert(digest, reason);
                }
                Err(err) => {
                    object_failure = true;
                    result.corrupt.insert(desc.object_digest, err.to_string());
                }
            }
        }

        if object_failure || (payloads.is_empty() && !manifest.sections.is_empty()) {
            // Section objects were missing/corrupt; those are already reported
            // in missing/corrupt. No additional snapshot decode issue needed.
            return Ok(result);
        }

        match manifest.snapshot_schema_version {
            V1_SCHEMA_VERSION => {
                let snapshot = match WorldSnapshot::from_manifest_sections(manifest, &payloads) {
                    Ok(snapshot) => snapshot,
                    Err(err) => {
                        result.issue(format!(
                            "checkpoint {id}: section payload decode failed (snapshot schema v1): {err}"
                        ));
                        return Ok(result);
                    }
                };
                if snapshot.world_config.world_id != manifest.world_id {
                    result.issue(format!(
                        "checkpoint {id}: snapshot world_id {} disagrees with manifest {}",
                        snapshot.world_config.world_id.to_hex(),
                        manifest.world_id.to_hex()
                    ));
                }
                if snapshot.scheduler.tick != manifest.tick {
                    result.issue(format!(
                        "checkpoint {id}: snapshot tick {} disagrees with manifest tick {}",
                        snapshot.scheduler.tick, manifest.tick
                    ));
                }
                match snapshot.encode_sections() {
                    Ok(encoded) => {
                        self.compare_reencoded_sections(
                            id,
                            manifest,
                            encoded.iter().map(|section| section.descriptor()).collect(),
                            skipped_optional,
                            &mut result,
                        )?;
                    }
                    Err(err) => result.issue(format!(
                        "checkpoint {id}: re-encoding decoded v1 snapshot failed: {err}"
                    )),
                }
                match snapshot.state_hash() {
                    Ok(actual) => {
                        if actual != manifest.state_hash || actual != expected_state_hash {
                            result.issue(format!(
                                "checkpoint {id}: decoded v1 snapshot state_hash {actual} disagrees with manifest {} / catalog {expected_state_hash}",
                                manifest.state_hash
                            ));
                        }
                    }
                    Err(err) => result.issue(format!(
                        "checkpoint {id}: computing decoded v1 snapshot state_hash failed: {err}"
                    )),
                }
            }
            V2_SCHEMA_VERSION => {
                let snapshot = match WorldSnapshotV2::from_manifest_sections(manifest, &payloads) {
                    Ok(snapshot) => snapshot,
                    Err(err) => {
                        result.issue(format!(
                            "checkpoint {id}: section payload decode failed (snapshot schema v2): {err}"
                        ));
                        return Ok(result);
                    }
                };
                if snapshot.world_config.world_id != manifest.world_id {
                    result.issue(format!(
                        "checkpoint {id}: snapshot world_id {} disagrees with manifest {}",
                        snapshot.world_config.world_id.to_hex(),
                        manifest.world_id.to_hex()
                    ));
                }
                if snapshot.scheduler.tick != manifest.tick {
                    result.issue(format!(
                        "checkpoint {id}: snapshot tick {} disagrees with manifest tick {}",
                        snapshot.scheduler.tick, manifest.tick
                    ));
                }
                match snapshot.encode_sections() {
                    Ok(encoded) => {
                        self.compare_reencoded_sections(
                            id,
                            manifest,
                            encoded.iter().map(|section| section.descriptor()).collect(),
                            skipped_optional,
                            &mut result,
                        )?;
                    }
                    Err(err) => result.issue(format!(
                        "checkpoint {id}: re-encoding decoded v2 snapshot failed: {err}"
                    )),
                }
                match snapshot.state_hash() {
                    Ok(actual) => {
                        if actual != manifest.state_hash || actual != expected_state_hash {
                            result.issue(format!(
                                "checkpoint {id}: decoded v2 snapshot state_hash {actual} disagrees with manifest {} / catalog {expected_state_hash}",
                                manifest.state_hash
                            ));
                        }
                    }
                    Err(err) => result.issue(format!(
                        "checkpoint {id}: computing decoded v2 snapshot state_hash failed: {err}"
                    )),
                }
            }
            other => result.issue(format!(
                "checkpoint {id}: unsupported snapshot schema version {other}"
            )),
        }
        Ok(result)
    }

    fn compare_reencoded_sections(
        &self,
        id: CheckpointId,
        manifest: &ManifestV1,
        encoded: Vec<SectionDescriptorV1>,
        skipped_optional: usize,
        result: &mut DeepVerifyResult,
    ) -> Result<(), PersistenceError> {
        let mut manifest_sigs: BTreeSet<(u16, u16, Vec<u8>, Digest, bool)> =
            manifest.sections.iter().map(descriptor_signature).collect();
        if skipped_optional == 0 {
            let encoded_sigs: BTreeSet<_> = encoded.iter().map(descriptor_signature).collect();
            if encoded_sigs != manifest_sigs {
                result.issue(format!(
                    "checkpoint {id}: re-encoded snapshot sections differ from manifest descriptors"
                ));
            }
        } else {
            for desc in &encoded {
                let sig = descriptor_signature(desc);
                if !manifest_sigs.remove(&sig) {
                    result.issue(format!(
                        "checkpoint {id}: re-encoded section {} v{} key={} digest {} is absent from manifest",
                        desc.kind,
                        desc.schema_version,
                        crate::fsck::hex_bytes(&desc.logical_key),
                        desc.object_digest
                    ));
                    break;
                }
            }
        }
        Ok(())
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
                        let deep = self.deep_verify_manifest(id, &manifest, row.state_hash)?;
                        for digest in deep.missing {
                            missing.insert(digest);
                        }
                        for (digest, reason) in deep.corrupt {
                            corrupt.entry(digest).or_insert(reason);
                        }
                        for issue in deep.issues {
                            if !issues.contains(&issue) {
                                issues.push(issue);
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

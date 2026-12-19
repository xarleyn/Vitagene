#[allow(unused_imports)]
use super::*;

// ---------------------------------------------------------------------------
// World Browser read-only repository diagnostics (VIT-71)
// ---------------------------------------------------------------------------

pub(super) fn persistence_bridge_error(
    context: &str,
    error: impl std::fmt::Display,
) -> V2BridgeError {
    V2BridgeError::Sim(sim_error(
        SimErrorCode::PersistenceFailure,
        false,
        format!("{context}: {error}"),
    ))
}

pub(super) fn q16_ratio(numerator: u64, denominator: u64, both_zero_is_one: bool) -> u64 {
    if denominator == 0 {
        return if numerator == 0 && both_zero_is_one {
            65_536
        } else {
            0
        };
    }
    ((u128::from(numerator) * 65_536) / u128::from(denominator)).min(u128::from(u64::MAX)) as u64
}

pub(super) fn map_quota_pressure(
    pressure: vitagene_persistence::QuotaPressure,
) -> CatalogQuotaPressure {
    match pressure {
        vitagene_persistence::QuotaPressure::Ok => CatalogQuotaPressure::Ok,
        vitagene_persistence::QuotaPressure::SoftExceeded => CatalogQuotaPressure::SoftExceeded,
        vitagene_persistence::QuotaPressure::HardExceeded => CatalogQuotaPressure::HardExceeded,
    }
}

pub(super) fn catalog_snapshot(
    repo: &WorldRepository,
) -> Result<WorldCatalogSnapshot, V2BridgeError> {
    let world_id = repo
        .catalog()
        .world_id()
        .map_err(|e| persistence_bridge_error("catalog world_id", e))?;
    let mut branches: Vec<WorldCatalogBranch> = repo
        .list_branches()
        .map_err(|e| persistence_bridge_error("list_branches", e))?
        .into_iter()
        .map(|row| WorldCatalogBranch {
            branch_id: row.id,
            name: row.name,
            head_checkpoint_id: row.head_checkpoint,
            fork_checkpoint_id: row.fork_checkpoint,
            created_at: row.created_at,
        })
        .collect();
    branches.sort_by_key(|branch| *branch.branch_id.as_bytes());
    let tags_by_checkpoint = repo
        .catalog()
        .all_tags()
        .map_err(|e| persistence_bridge_error("catalog tags", e))?;
    let rows = repo
        .catalog()
        .checkpoint_rows()
        .map_err(|e| persistence_bridge_error("catalog checkpoint_rows", e))?;
    let mut checkpoints = Vec::with_capacity(rows.len());
    for row in rows {
        let (reasons, manifest_ok, manifest_error) = match repo.load_manifest(row.id) {
            Ok(manifest) => (manifest.reasons, true, None),
            Err(error) => (Vec::new(), false, Some(error.to_string())),
        };
        let tags = tags_by_checkpoint.get(&row.id).cloned().unwrap_or_default();
        checkpoints.push(WorldCatalogCheckpoint {
            checkpoint_id: row.id,
            world_id: row.world_id,
            branch_id: row.branch_id,
            parent_checkpoint_id: row.parent_id,
            tick: row.tick,
            created_at: row.created_at,
            state_hash: row.state_hash,
            committed: row.status == CheckpointStatus::Committed,
            pinned: row.pinned,
            tags,
            reasons,
            manifest_ok,
            manifest_error,
        });
    }
    checkpoints.sort_by_key(|cp| (cp.tick, *cp.checkpoint_id.as_bytes()));
    let usage = repo
        .storage_usage()
        .map_err(|e| persistence_bridge_error("storage_usage", e))?;
    let catalog_issues = repo
        .catalog()
        .integrity_issues()
        .map_err(|e| persistence_bridge_error("catalog integrity_issues", e))?;
    Ok(WorldCatalogSnapshot {
        directory: repo.world_dir().display().to_string(),
        world_id,
        branches,
        checkpoints,
        usage: WorldCatalogUsage {
            logical_bytes: usage.logical_bytes,
            unique_raw_bytes: usage.unique_raw_bytes,
            shared_bytes: usage.shared_bytes,
            physical_object_bytes: usage.physical_object_bytes,
            catalog_bytes: usage.catalog_bytes,
            staging_bytes: usage.staging_bytes,
            overhead_bytes: usage.overhead_bytes,
            physical_bytes: usage.physical_bytes,
            object_count: usage.object_count,
            checkpoint_count: usage.checkpoint_count,
            pruned_checkpoint_count: usage.pruned_checkpoint_count,
            dedup_ratio_q16_16: q16_ratio(usage.logical_bytes, usage.unique_raw_bytes, true),
            storage_ratio_q16_16: q16_ratio(usage.logical_bytes, usage.physical_bytes, false),
            soft_quota_bytes: usage.soft_quota_bytes,
            hard_quota_bytes: usage.hard_quota_bytes,
            pressure: map_quota_pressure(usage.pressure),
        },
        catalog_issues,
    })
}

pub(super) fn vgs_import_preview_failure(
    path: String,
    collision_policy: ImportCollisionPolicy,
    head_policy: ImportHeadPolicy,
    error: String,
) -> VgsImportPreview {
    VgsImportPreview {
        path,
        validation_ok: false,
        validation_error: Some(error),
        container_bytes: 0,
        root_count: 0,
        object_count: 0,
        decompressed_bytes: 0,
        world_id: None,
        schema_versions: Vec::new(),
        checkpoints: Vec::new(),
        branches: Vec::new(),
        collision_policy,
        head_policy,
        conflicts: Vec::new(),
        would_reject: true,
        would_insert_checkpoints: 0,
        would_skip_checkpoints: 0,
        would_create_branches: 0,
        would_update_heads: 0,
        apply_available: false,
    }
}

pub(super) fn preview_vgs_import(
    repo: &WorldRepository,
    path: &str,
    collision_policy: ImportCollisionPolicy,
    head_policy: ImportHeadPolicy,
) -> Result<VgsImportPreview, V2BridgeError> {
    let path = path.trim().to_owned();
    if path.is_empty() {
        return Ok(vgs_import_preview_failure(
            path,
            collision_policy,
            head_policy,
            "path is empty".to_owned(),
        ));
    }
    let validated = match read_vgs_file(&path, &VgsLimits::default()) {
        Ok(validated) => validated,
        Err(error) => {
            return Ok(vgs_import_preview_failure(
                path,
                collision_policy,
                head_policy,
                error.to_string(),
            ));
        }
    };
    let manifests = match validated.root_manifests() {
        Ok(manifests) => manifests,
        Err(error) => {
            return Ok(vgs_import_preview_failure(
                path,
                collision_policy,
                head_policy,
                error.to_string(),
            ));
        }
    };
    if manifests.is_empty() {
        return Ok(vgs_import_preview_failure(
            path,
            collision_policy,
            head_policy,
            ".vgs container has no root manifest".to_owned(),
        ));
    }
    let mut manifest_by_id: BTreeMap<CheckpointId, _> = BTreeMap::new();
    for manifest in manifests {
        let id = manifest
            .checkpoint_id()
            .map_err(|e| persistence_bridge_error("manifest checkpoint_id", e))?;
        manifest_by_id.insert(id, manifest);
    }
    let world_id = manifest_by_id
        .values()
        .next()
        .map(|manifest| manifest.world_id)
        .ok_or_else(|| persistence_bridge_error("import preview", "empty manifest set"))?;
    let mut schema_versions: Vec<u16> = manifest_by_id
        .values()
        .map(|manifest| manifest.snapshot_schema_version)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    schema_versions.sort_unstable();

    let existing_world = repo
        .catalog()
        .world_id()
        .map_err(|e| persistence_bridge_error("catalog world_id", e))?;
    let existing_branches = repo
        .catalog()
        .branch_rows()
        .map_err(|e| persistence_bridge_error("catalog branch_rows", e))?;
    let existing_names: BTreeSet<String> = existing_branches
        .iter()
        .map(|branch| branch.name.clone())
        .collect();

    let mut conflicts: Vec<String> = Vec::new();
    match existing_world {
        Some(existing) if existing != world_id => conflicts.push(format!(
            "world mismatch: repository world {existing} != container world {world_id}"
        )),
        Some(existing) if collision_policy == ImportCollisionPolicy::FailOnConflict => {
            conflicts.push(format!(
                "world {existing} is already registered in this repository"
            ));
        }
        _ => {}
    }

    let mut checkpoints = Vec::with_capacity(manifest_by_id.len());
    let mut would_insert_checkpoints = 0usize;
    let mut would_skip_checkpoints = 0usize;
    for (id, manifest) in &manifest_by_id {
        let existing = repo
            .catalog()
            .checkpoint_row(*id)
            .map_err(|e| persistence_bridge_error("catalog checkpoint_row", e))?;
        let mut action = VgsPreviewCheckpointAction::Insert;
        if let Some(row) = existing.as_ref() {
            if collision_policy == ImportCollisionPolicy::FailOnConflict {
                action = VgsPreviewCheckpointAction::Conflict;
                conflicts.push(format!("checkpoint {id} already exists in this repository"));
            } else if row.status != CheckpointStatus::Committed {
                action = VgsPreviewCheckpointAction::PrunedConflict;
                conflicts.push(format!("checkpoint {id} exists but is pruned"));
            } else {
                let parent_conflict = matches!(
                    (row.parent_id, manifest.parent_checkpoint_id),
                    (Some(existing_parent), Some(import_parent)) if existing_parent != import_parent
                );
                if row.world_id != manifest.world_id
                    || row.branch_id != manifest.branch_id
                    || row.tick != manifest.tick
                    || row.state_hash != manifest.state_hash
                    || parent_conflict
                {
                    action = VgsPreviewCheckpointAction::Conflict;
                    conflicts.push(format!(
                        "checkpoint {id} conflicts with existing catalog metadata"
                    ));
                } else {
                    action = VgsPreviewCheckpointAction::SkipIdentical;
                    would_skip_checkpoints += 1;
                }
            }
        } else {
            would_insert_checkpoints += 1;
        }
        checkpoints.push(VgsPreviewCheckpoint {
            checkpoint_id: Some(*id),
            tick: manifest.tick,
            branch_id: Some(manifest.branch_id),
            snapshot_schema_version: manifest.snapshot_schema_version,
            existing: existing.is_some(),
            action,
        });
    }

    let mut by_branch: BTreeMap<BranchId, Vec<(CheckpointId, u64)>> = BTreeMap::new();
    for (id, manifest) in &manifest_by_id {
        by_branch
            .entry(manifest.branch_id)
            .or_default()
            .push((*id, manifest.tick));
    }
    let mut names_used = existing_names;
    let mut branches = Vec::new();
    let mut would_create_branches = 0usize;
    let mut would_update_heads = 0usize;
    for (branch_id, mut roots) in by_branch {
        roots.sort_by_key(|(id, tick)| (*tick, *id));
        let root_id = roots.last().map(|(id, _)| *id);
        if let Some(existing) = existing_branches.iter().find(|b| b.id == branch_id) {
            let mut action = VgsPreviewBranchAction::SkipExisting;
            if collision_policy == ImportCollisionPolicy::FailOnConflict {
                action = VgsPreviewBranchAction::Conflict;
                conflicts.push(format!(
                    "branch {branch_id} ({:?}) already exists in this repository",
                    existing.name
                ));
            }
            let head_would_update = match head_policy {
                ImportHeadPolicy::NeverOverwrite => false,
                ImportHeadPolicy::FillEmpty => existing.head_checkpoint.is_none(),
                ImportHeadPolicy::ReplaceHead => {
                    root_id.is_some() && existing.head_checkpoint != root_id
                }
            };
            if head_would_update && action != VgsPreviewBranchAction::Conflict {
                would_update_heads += 1;
            }
            branches.push(VgsPreviewBranch {
                branch_id,
                name: existing.name.clone(),
                root_checkpoint_id: root_id,
                action,
                head_would_update,
            });
            continue;
        }
        let base = format!("imported-{}", branch_id.to_hex());
        let mut name = base.clone();
        let mut suffix = 2u32;
        while names_used.contains(&name) {
            name = format!("{base}-{suffix}");
            suffix += 1;
        }
        // The persistence catalog also rejects a branch name already used by
        // another branch when generating an import name collision.
        let mut action = VgsPreviewBranchAction::Create;
        if names_used.contains(&name) {
            action = VgsPreviewBranchAction::Conflict;
            conflicts.push(format!("branch name {name:?} is already used"));
        } else {
            names_used.insert(name.clone());
            would_create_branches += 1;
        }
        branches.push(VgsPreviewBranch {
            branch_id,
            name,
            root_checkpoint_id: root_id,
            action,
            head_would_update: false,
        });
    }

    let decompressed_bytes = validated
        .objects
        .values()
        .map(|object| object.raw_bytes)
        .sum::<u64>();
    let would_reject = !conflicts.is_empty();
    Ok(VgsImportPreview {
        path,
        validation_ok: true,
        validation_error: None,
        container_bytes: validated.container_bytes,
        root_count: validated.roots.len(),
        object_count: validated.objects.len(),
        decompressed_bytes,
        world_id: Some(world_id),
        schema_versions,
        checkpoints,
        branches,
        collision_policy,
        head_policy,
        conflicts,
        would_reject,
        would_insert_checkpoints,
        would_skip_checkpoints,
        would_create_branches,
        would_update_heads,
        apply_available: false,
    })
}

pub(super) fn preview_vgs_export(
    repo: &WorldRepository,
    checkpoint_ids: &[CheckpointId],
    output_path: &str,
) -> Result<VgsExportPreview, V2BridgeError> {
    let output_path = output_path.trim().to_owned();
    let mut errors: Vec<String> = Vec::new();
    let roots_unique: BTreeSet<CheckpointId> = checkpoint_ids.iter().copied().collect();
    if roots_unique.is_empty() {
        errors.push("export requires at least one root checkpoint".to_owned());
    }
    if output_path.is_empty() {
        errors.push("output path is empty".to_owned());
    }
    let mut closure: BTreeSet<Digest> = BTreeSet::new();
    let mut roots = Vec::new();
    for checkpoint_id in &roots_unique {
        let manifest = match repo.load_manifest(*checkpoint_id) {
            Ok(manifest) => manifest,
            Err(error) => {
                errors.push(format!("checkpoint {checkpoint_id}: {error}"));
                continue;
            }
        };
        let v1_supported = manifest.snapshot_schema_version == V1_SCHEMA_VERSION;
        if !v1_supported {
            errors.push(format!(
                "checkpoint {checkpoint_id}: .vgs container v1 export supports v1 snapshots only (schema v{})",
                manifest.snapshot_schema_version
            ));
        }
        closure.insert(checkpoint_id.to_digest());
        for section in &manifest.sections {
            closure.insert(section.object_digest);
        }
        roots.push(VgsPreviewExportRoot {
            checkpoint_id: *checkpoint_id,
            branch_id: manifest.branch_id,
            tick: manifest.tick,
            snapshot_schema_version: manifest.snapshot_schema_version,
            v1_supported,
        });
    }
    roots.sort_by_key(|root| *root.checkpoint_id.as_bytes());
    let output_exists = !output_path.is_empty() && Path::new(&output_path).exists();
    Ok(VgsExportPreview {
        output_path,
        validation_ok: errors.is_empty(),
        errors,
        root_count: roots.len(),
        object_count: closure.len(),
        roots,
        output_exists,
        apply_available: false,
    })
}

pub(super) fn run_world_diagnostics(
    repo: &WorldRepository,
    op: &WorldDiagnosticsOp,
) -> Result<V2BridgeResult, V2BridgeError> {
    match op {
        WorldDiagnosticsOp::CatalogSnapshot => {
            catalog_snapshot(repo).map(|snapshot| V2BridgeResult::WorldCatalog(Box::new(snapshot)))
        }
        WorldDiagnosticsOp::Verify { full } => {
            let report = repo
                .verify(*full)
                .map_err(|e| persistence_bridge_error("verify", e))?;
            let ok = report.is_ok();
            let missing_objects = report.missing_objects;
            let corrupt_objects = report
                .corrupt_objects
                .into_iter()
                .map(|corrupt| WorldCorruptObject {
                    digest: corrupt.digest,
                    reason: corrupt.reason,
                })
                .collect();
            Ok(V2BridgeResult::WorldVerify(Box::new(WorldVerifyReport {
                full: report.full,
                ok,
                objects_checked: report.objects_checked,
                checkpoints_checked: report.checkpoints_checked,
                missing_objects,
                corrupt_objects,
                catalog_issues: report.catalog_issues,
                closure_issues: report.closure_issues,
            })))
        }
        WorldDiagnosticsOp::PreviewVgsImport {
            path,
            collision_policy,
            head_policy,
        } => preview_vgs_import(repo, path, *collision_policy, *head_policy)
            .map(|preview| V2BridgeResult::VgsImportPreview(Box::new(preview))),
        WorldDiagnosticsOp::PreviewVgsExport {
            checkpoint_ids,
            output_path,
        } => preview_vgs_export(repo, checkpoint_ids, output_path)
            .map(|preview| V2BridgeResult::VgsExportPreview(Box::new(preview))),
    }
}

// ---------------------------------------------------------------------------
// AI Activity read-only sidecar queries (VIT-73)
// ---------------------------------------------------------------------------

pub(super) fn run_ai_activity(
    repo: &WorldRepository,
    op: AiActivityOp,
) -> Result<AiActivityResult, V2BridgeError> {
    let catalog = repo.catalog();
    match op {
        AiActivityOp::QueryProvenance(query) => {
            if let (Some(min), Some(max)) = (query.tick_min, query.tick_max)
                && min > max
            {
                return Err(V2BridgeError::Sim(sim_error(
                    SimErrorCode::InvalidArgument,
                    false,
                    "provenance tick_min must not exceed tick_max",
                )));
            }
            let filter = ProvenanceFilter {
                world_id: query.world_id,
                branch_id: query.branch_id,
                tick_min: query.tick_min,
                tick_max: query.tick_max,
                proposal_id: query.proposal_id,
                actor_id: query.actor_id.clone(),
            };
            let mut rows = catalog
                .query_provenance(&filter)
                .map_err(|error| persistence_bridge_error("query_provenance", error))?;
            if let Some(approval_id) = query.approval_id {
                rows.retain(|row| row.record.approval.approval_id == approval_id);
            }
            if let Some(kind) = query.kind {
                rows.retain(|row| row.record.provenance_kind == kind);
            }
            let total_matched = rows.len();
            let limit = query.limit.clamp(1, AI_ACTIVITY_PROVENANCE_MAX_LIMIT) as usize;
            let offset = query.offset as usize;
            let page: Vec<ProvenanceRecordRow> =
                rows.into_iter().skip(offset).take(limit).collect();
            let has_more = offset.saturating_add(page.len()) < total_matched;
            Ok(AiActivityResult::Provenance(AiActivityProvenancePage {
                rows: page,
                total_matched,
                offset,
                limit,
                has_more,
            }))
        }
        AiActivityOp::ListProposals {
            world_id,
            branch_id,
        } => catalog
            .list_proposals(world_id, branch_id)
            .map(AiActivityResult::Proposals)
            .map_err(|error| persistence_bridge_error("list_proposals", error)),
        AiActivityOp::GetProposalPayload(proposal_id) => catalog
            .get_proposal_payload(proposal_id)
            .map(|payload| AiActivityResult::ProposalPayload(Box::new(payload)))
            .map_err(|error| persistence_bridge_error("get_proposal_payload", error)),
        AiActivityOp::GetApprovals { ids } => {
            let mut seen: Vec<ApprovalId> = Vec::new();
            let mut approvals = Vec::new();
            let mut missing = Vec::new();
            for id in ids.into_iter().take(AI_ACTIVITY_APPROVAL_MAX_IDS) {
                if seen.contains(&id) {
                    continue;
                }
                seen.push(id);
                match catalog.get_approval(id) {
                    Ok(approval) => approvals.push(approval),
                    Err(vitagene_persistence::PersistenceError::SidecarNotFound { .. }) => {
                        missing.push(id);
                    }
                    Err(error) => return Err(persistence_bridge_error("get_approval", error)),
                }
            }
            Ok(AiActivityResult::Approvals(AiActivityApprovals {
                approvals,
                missing,
            }))
        }
        AiActivityOp::ListPolicyGrants {
            world_id,
            branch_id,
            include_inactive,
        } => {
            let query = PolicyGrantQuery {
                world_id: Some(world_id),
                branch_id: Some(branch_id),
                actor_id: None,
                capability: None,
                include_inactive,
            };
            catalog
                .query_policy_grants(&query)
                .map(AiActivityResult::PolicyGrants)
                .map_err(|error| persistence_bridge_error("query_policy_grants", error))
        }
        AiActivityOp::ResearchMetadata { job_ids } => {
            let mut seen: Vec<String> = Vec::new();
            let mut jobs = Vec::new();
            let mut missing = Vec::new();
            for job_id in job_ids.into_iter().take(AI_ACTIVITY_RESEARCH_MAX_IDS) {
                if seen.contains(&job_id) {
                    continue;
                }
                seen.push(job_id.clone());
                match catalog.get_research_job(&job_id) {
                    Ok(job) => {
                        let artifacts =
                            catalog.list_research_artifacts(&job_id).map_err(|error| {
                                persistence_bridge_error("list_research_artifacts", error)
                            })?;
                        jobs.push(AiActivityResearchJob { job, artifacts });
                    }
                    Err(vitagene_persistence::PersistenceError::SidecarNotFound { .. }) => {
                        missing.push(job_id);
                    }
                    Err(error) => {
                        return Err(persistence_bridge_error("get_research_job", error));
                    }
                }
            }
            Ok(AiActivityResult::Research(AiActivityResearchMetadata {
                jobs,
                missing,
            }))
        }
        AiActivityOp::QuotaSnapshot { accounts } => {
            let mut out = Vec::new();
            for (scope, unit) in accounts.into_iter().take(AI_ACTIVITY_QUOTA_MAX_ACCOUNTS) {
                let account = catalog
                    .get_quota_account(&scope, &unit)
                    .map_err(|error| persistence_bridge_error("get_quota_account", error))?;
                let ledger = catalog
                    .list_quota_ledger(&scope, &unit)
                    .map_err(|error| persistence_bridge_error("list_quota_ledger", error))?;
                out.push(AiActivityQuotaAccount { account, ledger });
            }
            Ok(AiActivityResult::Quota(AiActivityQuotaSnapshot {
                accounts: out,
            }))
        }
    }
}

// ---------------------------------------------------------------------------
// Bridge shared state / core state machine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub(super) struct DeliveredMark {
    pub(super) world_id: WorldId,
    pub(super) branch_id: BranchId,
    pub(super) world_epoch: u64,
    pub(super) frame_id: u64,
}

#[allow(unused_imports)]
use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeciesClusterView {
    pub cluster_id: u64,
    pub label: String,
    pub genome_digest: String,
    pub genome_short: String,
    pub lineage_count: usize,
    pub lineage_ids: Vec<u64>,
    pub birth_depth_min: u32,
    pub birth_depth_max: u32,
    pub mutation_min: u32,
    pub mutation_max: u32,
    pub birth_tick_min: u64,
    pub birth_tick_max: u64,
    pub is_selected: bool,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeciesHeuristicView {
    pub available: bool,
    pub title: String,
    pub tick: u64,
    pub inputs: Vec<String>,
    pub caveats: Vec<String>,
    pub clusters: Vec<SpeciesClusterView>,
    pub analytics_lines: Vec<String>,
    pub unavailable_reason: Option<String>,
}

pub fn build_species_heuristic(
    nodes: &[LineageNodeV1],
    events: &[LineageEventV1],
    snapshot: Option<&SnapshotRefV1>,
    active_tick: u64,
    analytics: Option<&AnalyticsViewV1>,
    selected_cluster_id: Option<u64>,
    lang: Language,
) -> SpeciesHeuristicView {
    let tick = snapshot
        .map(|snapshot| snapshot.tick)
        .unwrap_or(active_tick);
    let mut analytics_lines = Vec::new();
    match analytics {
        Some(view) if !view.samples.is_empty() => {
            let sample = view.samples.last().expect("non-empty samples");
            analytics_lines.push(format!(
                "GetAnalytics (0x4005) · tick {} · cell_count={} · organism_count={} · unique_genomes={} · diversity_q16_16={}",
                sample.tick,
                sample.cell_count,
                sample.organism_count,
                sample.unique_genomes,
                sample
                    .diversity_q16_16
                    .map(|value| format!("{value} ({})", format_q16_16(i64::from(value), 4)))
                    .unwrap_or_else(|| unavailable(lang)),
            ));
        }
        Some(_) => analytics_lines.push(tr(lang, "wb.species.input_analytics_empty")),
        None => analytics_lines.push(tr(lang, "wb.species.input_analytics_unavailable")),
    }
    let caveats = vec![
        tr(lang, "wb.species.caveat_heuristic"),
        tr(lang, "wb.species.caveat_hgt"),
        tr(lang, "wb.species.caveat_page"),
        tr(lang, "wb.species.caveat_no_roles"),
    ];
    if nodes.is_empty() {
        return SpeciesHeuristicView {
            available: false,
            title: tr(lang, "wb.species.title"),
            tick,
            inputs: vec![format!(
                "GetLineage (0x4004) · nodes=0 · events={} · tick={tick}",
                events.len()
            )],
            caveats,
            clusters: Vec::new(),
            analytics_lines,
            unavailable_reason: Some(tr(lang, "wb.species.unavailable")),
        };
    }
    let mut groups: BTreeMap<String, Vec<&LineageNodeV1>> = BTreeMap::new();
    for node in nodes {
        groups
            .entry(node.genome_digest.to_hex())
            .or_default()
            .push(node);
    }
    let mut clusters: Vec<SpeciesClusterView> = groups
        .into_iter()
        .map(|(digest, mut members)| {
            members.sort_by_key(|node| node.lineage_id);
            let cluster_id = members
                .iter()
                .map(|node| node.lineage_id)
                .min()
                .unwrap_or(0);
            let lineage_ids: Vec<u64> = members.iter().map(|node| node.lineage_id).collect();
            let birth_depth_min = members
                .iter()
                .map(|node| node.birth_depth)
                .min()
                .unwrap_or(0);
            let birth_depth_max = members
                .iter()
                .map(|node| node.birth_depth)
                .max()
                .unwrap_or(0);
            let mutation_min = members
                .iter()
                .map(|node| node.mutation_count)
                .min()
                .unwrap_or(0);
            let mutation_max = members
                .iter()
                .map(|node| node.mutation_count)
                .max()
                .unwrap_or(0);
            let birth_tick_min = members
                .iter()
                .map(|node| node.birth_tick)
                .min()
                .unwrap_or(0);
            let birth_tick_max = members
                .iter()
                .map(|node| node.birth_tick)
                .max()
                .unwrap_or(0);
            let short = digest_short(&digest);
            let label = tf(
                lang,
                "wb.species.cluster_label",
                &[&cluster_id.to_string(), &short],
            );
            let summary = tf(
                lang,
                "wb.species.cluster_summary",
                &[
                    &label,
                    &lineage_ids.len().to_string(),
                    &format!("{birth_depth_min}..={birth_depth_max}"),
                    &format!("{mutation_min}..={mutation_max}"),
                ],
            );
            SpeciesClusterView {
                cluster_id,
                label,
                genome_digest: digest,
                genome_short: short,
                lineage_count: members.len(),
                lineage_ids,
                birth_depth_min,
                birth_depth_max,
                mutation_min,
                mutation_max,
                birth_tick_min,
                birth_tick_max,
                is_selected: selected_cluster_id == Some(cluster_id),
                summary,
            }
        })
        .collect();
    clusters.sort_by_key(|cluster| cluster.cluster_id);
    SpeciesHeuristicView {
        available: true,
        title: tr(lang, "wb.species.title"),
        tick,
        inputs: vec![format!(
            "GetLineage (0x4004) · nodes={} · events={} · snapshot_tick={tick}",
            nodes.len(),
            events.len()
        )],
        caveats,
        clusters,
        analytics_lines,
        unavailable_reason: None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtinctArchiveRow {
    pub lineage_id: u64,
    pub cell_id: u64,
    pub tick: u64,
    pub sequence: u64,
    pub genome_digest: Option<String>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtinctArchiveView {
    pub rows: Vec<ExtinctArchiveRow>,
    pub state_line: String,
    pub caveats: Vec<String>,
}

pub fn build_extinct_archive(
    nodes: &[LineageNodeV1],
    events: &[LineageEventV1],
    lang: Language,
) -> ExtinctArchiveView {
    let digests: BTreeMap<u64, String> = nodes
        .iter()
        .map(|node| (node.lineage_id, node.genome_digest.to_hex()))
        .collect();
    let mut deaths: Vec<&LineageEventV1> = events
        .iter()
        .filter(|event| matches!(event.payload, LineageEventPayloadV1::Death { .. }))
        .collect();
    deaths.sort_by_key(|event| (event.tick, event.sequence));
    let rows: Vec<ExtinctArchiveRow> = deaths
        .into_iter()
        .filter_map(|event| match &event.payload {
            LineageEventPayloadV1::Death {
                lineage_id,
                cell_id,
            } => {
                let genome_digest = digests.get(lineage_id).cloned();
                let genome_line = genome_digest
                    .as_deref()
                    .map(|digest| format!("genome={}", digest_short(digest)))
                    .unwrap_or_else(|| tr(lang, "wb.species.extinct_no_genome"));
                let summary = tf(
                    lang,
                    "wb.species.extinct_row",
                    &[
                        &lineage_id.to_string(),
                        &cell_id.to_string(),
                        &event.tick.to_string(),
                        &genome_line,
                    ],
                );
                Some(ExtinctArchiveRow {
                    lineage_id: *lineage_id,
                    cell_id: *cell_id,
                    tick: event.tick,
                    sequence: event.sequence,
                    genome_digest,
                    summary,
                })
            }
            _ => None,
        })
        .collect();
    let state_line = if rows.is_empty() {
        tr(lang, "wb.species.extinct_empty")
    } else {
        tf(lang, "wb.species.extinct_count", &[&rows.len().to_string()])
    };
    ExtinctArchiveView {
        rows,
        state_line,
        caveats: vec![tr(lang, "wb.species.extinct_caveat")],
    }
}

// ---------------------------------------------------------------------------
// VGS transfer preview view models
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferPreviewView {
    pub has_preview: bool,
    pub lines: Vec<DetailLine>,
    pub issues: Vec<String>,
    pub apply_available: bool,
}

pub fn collision_policy_label(
    lang: Language,
    policy: vitagene_persistence::ImportCollisionPolicy,
) -> String {
    match policy {
        vitagene_persistence::ImportCollisionPolicy::FailOnConflict => {
            tr(lang, "wb.transfer.policy.fail_on_conflict")
        }
        vitagene_persistence::ImportCollisionPolicy::SkipIdentical => {
            tr(lang, "wb.transfer.policy.skip_identical")
        }
    }
}

pub fn head_policy_label(lang: Language, policy: vitagene_persistence::ImportHeadPolicy) -> String {
    match policy {
        vitagene_persistence::ImportHeadPolicy::NeverOverwrite => {
            tr(lang, "wb.transfer.head_policy.never_overwrite")
        }
        vitagene_persistence::ImportHeadPolicy::FillEmpty => {
            tr(lang, "wb.transfer.head_policy.fill_empty")
        }
        vitagene_persistence::ImportHeadPolicy::ReplaceHead => {
            tr(lang, "wb.transfer.head_policy.replace_head")
        }
    }
}

pub fn build_import_preview_view(
    preview: Option<&VgsImportPreview>,
    _state: WbLoadState,
    error: Option<&V2BridgeError>,
    lang: Language,
) -> TransferPreviewView {
    let Some(preview) = preview else {
        return TransferPreviewView {
            has_preview: false,
            lines: Vec::new(),
            issues: match error {
                Some(error) => vec![format_wb_error(lang, "wb.source.vgs_import_preview", error)],
                None => Vec::new(),
            },
            apply_available: false,
        };
    };
    let line = |label_key: &str, value: String| DetailLine {
        label: tr(lang, label_key),
        value,
    };
    let mut lines = vec![
        line(
            "wb.transfer.validation",
            if preview.validation_ok {
                format!("✓ {}", tr(lang, "wb.transfer.import_validation_ok"))
            } else {
                format!("⚠ {}", tr(lang, "wb.transfer.import_validation_failed"))
            },
        ),
        line(
            "wb.transfer.collision_policy",
            collision_policy_label(lang, preview.collision_policy),
        ),
        line(
            "wb.transfer.head_policy",
            head_policy_label(lang, preview.head_policy),
        ),
    ];
    let mut issues = Vec::new();
    if let Some(error) = &preview.validation_error {
        issues.push(sanitize_display(error));
    }
    if preview.validation_ok {
        lines.push(line(
            "wb.transfer.container_bytes",
            bytes_line(preview.container_bytes),
        ));
        lines.push(line(
            "wb.transfer.root_count",
            preview.root_count.to_string(),
        ));
        lines.push(line(
            "wb.transfer.object_count",
            preview.object_count.to_string(),
        ));
        lines.push(line(
            "wb.transfer.decompressed_bytes",
            bytes_line(preview.decompressed_bytes),
        ));
        lines.push(line(
            "wb.transfer.world_id",
            preview
                .world_id
                .map(|world| world.to_hex())
                .unwrap_or_else(|| unavailable(lang)),
        ));
        lines.push(line(
            "wb.transfer.schema_versions",
            if preview.schema_versions.is_empty() {
                unavailable(lang)
            } else {
                preview
                    .schema_versions
                    .iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        ));
        lines.push(line(
            "wb.transfer.preview_outcome",
            if preview.would_reject {
                format!("⚠ {}", tr(lang, "wb.transfer.would_reject"))
            } else {
                format!(
                    "✓ {} · {}",
                    tr(lang, "wb.transfer.would_import"),
                    tf(
                        lang,
                        "wb.transfer.would_summary",
                        &[
                            &preview.would_insert_checkpoints.to_string(),
                            &preview.would_skip_checkpoints.to_string(),
                            &preview.would_create_branches.to_string(),
                            &preview.would_update_heads.to_string(),
                        ]
                    )
                )
            },
        ));
        for checkpoint in &preview.checkpoints {
            let action = match checkpoint.action {
                VgsPreviewCheckpointAction::Insert => tr(lang, "wb.transfer.cp_action.insert"),
                VgsPreviewCheckpointAction::SkipIdentical => tr(lang, "wb.transfer.cp_action.skip"),
                VgsPreviewCheckpointAction::Conflict => tr(lang, "wb.transfer.cp_action.conflict"),
                VgsPreviewCheckpointAction::PrunedConflict => {
                    tr(lang, "wb.transfer.cp_action.pruned_conflict")
                }
            };
            lines.push(line(
                "wb.transfer.derived_checkpoints",
                tf(
                    lang,
                    "wb.transfer.checkpoint_line",
                    &[
                        &checkpoint
                            .checkpoint_id
                            .map(checkpoint_short)
                            .unwrap_or_else(|| unavailable(lang)),
                        &checkpoint.tick.to_string(),
                        &checkpoint.snapshot_schema_version.to_string(),
                        &action,
                    ],
                ),
            ));
        }
        for branch in &preview.branches {
            let action = match branch.action {
                VgsPreviewBranchAction::Create => tr(lang, "wb.transfer.br_action.create"),
                VgsPreviewBranchAction::SkipExisting => tr(lang, "wb.transfer.br_action.skip"),
                VgsPreviewBranchAction::Conflict => tr(lang, "wb.transfer.br_action.conflict"),
            };
            let head = if branch.head_would_update {
                format!(" · {}", tr(lang, "wb.transfer.head_would_update"))
            } else {
                String::new()
            };
            lines.push(line(
                "wb.transfer.derived_branches",
                tf(
                    lang,
                    "wb.transfer.branch_line",
                    &[
                        &sanitize_display(&branch.name),
                        &branch_short(branch.branch_id),
                        &action,
                        &head,
                    ],
                ),
            ));
        }
        if preview.conflicts.is_empty() {
            lines.push(line(
                "wb.transfer.conflicts",
                format!("✓ {}", tr(lang, "wb.transfer.no_conflicts")),
            ));
        } else {
            for conflict in &preview.conflicts {
                issues.push(format!("⚠ {}", sanitize_display(conflict)));
            }
        }
    }
    TransferPreviewView {
        has_preview: true,
        lines,
        issues,
        apply_available: preview.apply_available,
    }
}

pub fn build_export_preview_view(
    preview: Option<&VgsExportPreview>,
    _state: WbLoadState,
    error: Option<&V2BridgeError>,
    lang: Language,
) -> TransferPreviewView {
    let Some(preview) = preview else {
        return TransferPreviewView {
            has_preview: false,
            lines: Vec::new(),
            issues: match error {
                Some(error) => vec![format_wb_error(lang, "wb.source.vgs_export_preview", error)],
                None => Vec::new(),
            },
            apply_available: false,
        };
    };
    let line = |label_key: &str, value: String| DetailLine {
        label: tr(lang, label_key),
        value,
    };
    let mut lines = vec![
        line(
            "wb.transfer.validation",
            if preview.validation_ok {
                format!("✓ {}", tr(lang, "wb.transfer.export_ok"))
            } else {
                format!("⚠ {}", tr(lang, "wb.transfer.import_validation_failed"))
            },
        ),
        line(
            "wb.transfer.output_path",
            if preview.output_path.is_empty() {
                tr(lang, "wb.transfer.export_output_empty")
            } else {
                sanitize_display(&preview.output_path)
            },
        ),
        line(
            "wb.transfer.output_collision",
            if preview.output_exists {
                format!("⚠ {}", tr(lang, "wb.transfer.export_output_exists"))
            } else {
                format!("✓ {}", tr(lang, "wb.transfer.export_output_absent"))
            },
        ),
        line("wb.transfer.root_count", preview.root_count.to_string()),
        line("wb.transfer.object_count", preview.object_count.to_string()),
    ];
    for root in &preview.roots {
        lines.push(line(
            "wb.transfer.export_roots",
            tf(
                lang,
                "wb.transfer.export_root_line",
                &[
                    &checkpoint_short(root.checkpoint_id),
                    &branch_short(root.branch_id),
                    &root.tick.to_string(),
                    &root.snapshot_schema_version.to_string(),
                    &tr(
                        lang,
                        if root.v1_supported {
                            "wb.transfer.export_root_v1_supported"
                        } else {
                            "wb.transfer.export_root_v1_unsupported"
                        },
                    ),
                ],
            ),
        ));
    }
    let issues: Vec<String> = preview
        .errors
        .iter()
        .map(|error| format!("⚠ {}", sanitize_display(error)))
        .collect();
    TransferPreviewView {
        has_preview: true,
        lines,
        issues,
        apply_available: preview.apply_available,
    }
}

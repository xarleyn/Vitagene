#[allow(unused_imports)]
use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailLine {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointDetailView {
    pub has_selection: bool,
    pub title: String,
    pub lines: Vec<DetailLine>,
    pub protocol_state_line: String,
    pub derived_branches: Vec<String>,
    pub replay: ReplayAvailability,
}

pub fn build_checkpoint_detail_view(
    snapshot: Option<&WorldCatalogSnapshot>,
    selected_checkpoint: Option<CheckpointId>,
    detail: Option<&CheckpointSummaryV1>,
    detail_state: WbLoadState,
    world: Option<&WorldMetadataViewV1>,
    branches: &[BranchRowView],
    lang: Language,
) -> CheckpointDetailView {
    let replay = replay_availability(detail, world, lang);
    let Some(selected) = selected_checkpoint else {
        return CheckpointDetailView {
            has_selection: false,
            title: tr(lang, "wb.detail.no_selection"),
            lines: Vec::new(),
            protocol_state_line: format!(
                "{} {} · {}",
                detail_state.glyph(),
                tr(lang, detail_state.label_key()),
                tr(lang, "wb.detail.protocol_idle")
            ),
            derived_branches: Vec::new(),
            replay,
        };
    };
    let catalog_row = snapshot.and_then(|snapshot| {
        snapshot
            .checkpoints
            .iter()
            .find(|checkpoint| checkpoint.checkpoint_id == selected)
    });
    let mut lines = Vec::new();
    let mut add = |label_key: &str, value: String| {
        lines.push(DetailLine {
            label: tr(lang, label_key),
            value,
        });
    };
    add("wb.detail.checkpoint_id", selected.to_hex());
    if let Some(row) = catalog_row {
        add("wb.detail.world_id", row.world_id.to_hex());
        add("wb.detail.branch_id", row.branch_id.to_hex());
        add("wb.detail.tick", row.tick.to_string());
        add(
            "wb.detail.parent",
            row.parent_checkpoint_id
                .map(checkpoint_short)
                .unwrap_or_else(|| "—".to_owned()),
        );
        add("wb.detail.state_hash", row.state_hash.to_hex());
        add(
            "wb.detail.status_catalog",
            if row.committed {
                tr(lang, "wb.checkpoints.status.committed")
            } else {
                tr(lang, "wb.checkpoints.status.pruned")
            },
        );
        add(
            "wb.detail.pinned",
            if row.pinned {
                tr(lang, "wb.checkpoints.pinned")
            } else {
                tr(lang, "wb.checkpoints.unpinned")
            },
        );
        add(
            "wb.detail.tags",
            if row.tags.is_empty() {
                tr(lang, "wb.checkpoints.no_tags")
            } else {
                row.tags
                    .iter()
                    .map(|tag| sanitize_display(tag))
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        );
        add(
            "wb.detail.reasons",
            if row.reasons.is_empty() {
                unavailable(lang)
            } else {
                row.reasons
                    .iter()
                    .map(|reason| checkpoint_reason_label(lang, *reason))
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        );
        add("wb.detail.created_at", row.created_at.to_string());
        if !row.manifest_ok {
            add(
                "wb.detail.manifest",
                format!(
                    "{}: {}",
                    tr(lang, "wb.checkpoints.manifest_bad"),
                    sanitize_display(row.manifest_error.as_deref().unwrap_or("unknown"))
                ),
            );
        }
    } else {
        add(
            "wb.detail.catalog_row",
            tr(lang, "wb.detail.catalog_row_unavailable"),
        );
    }
    let protocol_state_line = match detail_state {
        WbLoadState::Loaded => {
            if let Some(detail) = detail {
                add(
                    "wb.detail.label",
                    detail
                        .label
                        .as_deref()
                        .map(sanitize_display)
                        .unwrap_or_else(|| "—".to_owned()),
                );
                add(
                    "wb.detail.engine_build",
                    sanitize_display(&detail.engine_build_id),
                );
                add("wb.detail.ruleset_hash", detail.ruleset_hash.to_hex());
                add("wb.detail.isa_version", detail.isa_version.to_string());
                add(
                    "wb.detail.schema_version",
                    detail.snapshot_schema_version.to_string(),
                );
                add(
                    "wb.detail.determinism_profile",
                    sanitize_display(&detail.determinism_profile),
                );
                add("wb.detail.section_count", detail.section_count.to_string());
                add("wb.detail.sim_time", detail.sim_time_q32_32.to_string());
                add(
                    "wb.detail.reasons",
                    if detail.reasons.is_empty() {
                        unavailable(lang)
                    } else {
                        detail
                            .reasons
                            .iter()
                            .map(|reason| checkpoint_reason_label(lang, *reason))
                            .collect::<Vec<_>>()
                            .join(", ")
                    },
                );
                format!(
                    "{} {} · GetCheckpoint (0x1007)",
                    detail_state.glyph(),
                    tr(lang, "wb.state.loaded")
                )
            } else {
                format!(
                    "{} {} · GetCheckpoint (0x1007): {}",
                    detail_state.glyph(),
                    tr(lang, detail_state.label_key()),
                    tr(lang, "wb.detail.protocol_no_payload")
                )
            }
        }
        WbLoadState::Loading => format!(
            "{} {} · GetCheckpoint (0x1007)",
            detail_state.glyph(),
            tr(lang, "wb.state.loading")
        ),
        WbLoadState::Unavailable => format!(
            "{} {} · GetCheckpoint (0x1007): {}",
            detail_state.glyph(),
            tr(lang, "wb.state.unavailable"),
            tr(lang, "wb.detail.protocol_unavailable")
        ),
        other => format!(
            "{} {} · GetCheckpoint (0x1007)",
            other.glyph(),
            tr(lang, other.label_key())
        ),
    };
    let derived_branches = branches
        .iter()
        .filter(|branch| {
            branch
                .fork_checkpoint_line
                .as_deref()
                .is_some_and(|line| line.contains(&checkpoint_short(selected)))
        })
        .map(|branch| format!("{} ({})", branch.name, branch.id_short))
        .collect();
    CheckpointDetailView {
        has_selection: true,
        title: format!(
            "{} {}",
            tr(lang, "wb.detail.title"),
            checkpoint_short(selected)
        ),
        lines,
        protocol_state_line,
        derived_branches,
        replay,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageView {
    pub available: bool,
    pub state_line: String,
    pub lines: Vec<DetailLine>,
    pub pressure_glyph: String,
    pub pressure_label: String,
    pub catalog_issues: Vec<String>,
}

pub(super) fn bytes_line(bytes: u64) -> String {
    format!("{bytes} B")
}

pub fn build_usage_view(
    snapshot: Option<&WorldCatalogSnapshot>,
    state: WbLoadState,
    lang: Language,
) -> UsageView {
    let Some(snapshot) = snapshot else {
        return UsageView {
            available: false,
            state_line: format!(
                "{} {} · {}",
                state.glyph(),
                tr(lang, state.label_key()),
                tr(lang, "wb.usage.unavailable")
            ),
            lines: Vec::new(),
            pressure_glyph: state.glyph().to_owned(),
            pressure_label: tr(lang, state.label_key()),
            catalog_issues: Vec::new(),
        };
    };
    let usage = &snapshot.usage;
    let (pressure_glyph, pressure_key) = match usage.pressure {
        CatalogQuotaPressure::Ok => ("✓", "wb.usage.pressure.ok"),
        CatalogQuotaPressure::SoftExceeded => ("⚠", "wb.usage.pressure.soft"),
        CatalogQuotaPressure::HardExceeded => ("⛔", "wb.usage.pressure.hard"),
    };
    let line = |label_key: &str, value: String| DetailLine {
        label: tr(lang, label_key),
        value,
    };
    let lines = vec![
        line("wb.usage.logical", bytes_line(usage.logical_bytes)),
        line("wb.usage.unique_raw", bytes_line(usage.unique_raw_bytes)),
        line("wb.usage.shared_dedup", bytes_line(usage.shared_bytes)),
        line(
            "wb.usage.physical_object",
            bytes_line(usage.physical_object_bytes),
        ),
        line("wb.usage.catalog", bytes_line(usage.catalog_bytes)),
        line("wb.usage.staging", bytes_line(usage.staging_bytes)),
        line("wb.usage.overhead", bytes_line(usage.overhead_bytes)),
        line("wb.usage.physical_total", bytes_line(usage.physical_bytes)),
        line("wb.usage.objects", usage.object_count.to_string()),
        line("wb.usage.checkpoints", usage.checkpoint_count.to_string()),
        line("wb.usage.pruned", usage.pruned_checkpoint_count.to_string()),
        line(
            "wb.usage.dedup_ratio",
            format!(
                "{}× (Q16.16 {})",
                format_q16_16(usage.dedup_ratio_q16_16.min(i64::MAX as u64) as i64, 4),
                usage.dedup_ratio_q16_16
            ),
        ),
        line(
            "wb.usage.storage_ratio",
            format!(
                "{}× (Q16.16 {})",
                format_q16_16(usage.storage_ratio_q16_16.min(i64::MAX as u64) as i64, 4),
                usage.storage_ratio_q16_16
            ),
        ),
        line("wb.usage.soft_quota", bytes_line(usage.soft_quota_bytes)),
        line("wb.usage.hard_quota", bytes_line(usage.hard_quota_bytes)),
    ];
    UsageView {
        available: true,
        state_line: format!(
            "{} {} · {} · {}",
            state.glyph(),
            tr(lang, state.label_key()),
            tr(lang, "wb.source.catalog"),
            sanitize_display(&snapshot.directory),
        ),
        lines,
        pressure_glyph: pressure_glyph.to_owned(),
        pressure_label: tr(lang, pressure_key),
        catalog_issues: snapshot
            .catalog_issues
            .iter()
            .map(|issue| sanitize_display(issue))
            .collect(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyView {
    pub state_line: String,
    pub ok: Option<bool>,
    pub summary_lines: Vec<DetailLine>,
    pub issues: Vec<String>,
}

pub fn build_verify_view(
    report: Option<&WorldVerifyReport>,
    state: WbLoadState,
    lang: Language,
) -> VerifyView {
    let Some(report) = report else {
        return VerifyView {
            state_line: format!(
                "{} {} · {}",
                state.glyph(),
                tr(lang, state.label_key()),
                tr(lang, "wb.verify.none")
            ),
            ok: None,
            summary_lines: Vec::new(),
            issues: Vec::new(),
        };
    };
    let line = |label_key: &str, value: String| DetailLine {
        label: tr(lang, label_key),
        value,
    };
    let mut issues = Vec::new();
    issues.extend(
        report
            .missing_objects
            .iter()
            .map(|digest| tf(lang, "wb.verify.issue_missing", &[&digest.to_hex()])),
    );
    issues.extend(report.corrupt_objects.iter().map(|corrupt| {
        tf(
            lang,
            "wb.verify.issue_corrupt",
            &[&corrupt.digest.to_hex(), &sanitize_display(&corrupt.reason)],
        )
    }));
    issues.extend(
        report
            .catalog_issues
            .iter()
            .map(|issue| format!("catalog: {}", sanitize_display(issue))),
    );
    issues.extend(
        report
            .closure_issues
            .iter()
            .map(|issue| format!("closure: {}", sanitize_display(issue))),
    );
    VerifyView {
        state_line: format!(
            "{} {} · {} · {}",
            state.glyph(),
            tr(lang, state.label_key()),
            tr(lang, "wb.source.verify"),
            if report.full {
                tr(lang, "wb.verify.full")
            } else {
                tr(lang, "wb.verify.quick")
            }
        ),
        ok: Some(report.ok),
        summary_lines: vec![
            line(
                "wb.verify.result",
                if report.ok {
                    format!("✓ {}", tr(lang, "wb.verify.result_ok"))
                } else {
                    format!("⚠ {}", tr(lang, "wb.verify.result_issues"))
                },
            ),
            line(
                "wb.verify.objects_checked",
                report.objects_checked.to_string(),
            ),
            line(
                "wb.verify.checkpoints_checked",
                report.checkpoints_checked.to_string(),
            ),
            line(
                "wb.verify.missing",
                report.missing_objects.len().to_string(),
            ),
            line(
                "wb.verify.corrupt",
                report.corrupt_objects.len().to_string(),
            ),
        ],
        issues,
    }
}

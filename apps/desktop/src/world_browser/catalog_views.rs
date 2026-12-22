#[allow(unused_imports)]
use super::*;

pub(super) fn v2_result_name(result: &V2BridgeResult) -> &'static str {
    match result {
        V2BridgeResult::Host(_) => "Host",
        V2BridgeResult::Proposal(_) => "Proposal",
        V2BridgeResult::ProposalPayload(_) => "ProposalPayload",
        V2BridgeResult::Proposals(_) => "Proposals",
        V2BridgeResult::Approval(_) => "Approval",
        V2BridgeResult::Provenance(_) => "Provenance",
        V2BridgeResult::ProvenanceRow(_) => "ProvenanceRow",
        V2BridgeResult::Capabilities(_) => "Capabilities",
        V2BridgeResult::Grant(_) => "Grant",
        V2BridgeResult::Ack => "Ack",
        V2BridgeResult::Quota(_) => "Quota",
        V2BridgeResult::Idempotency(_) => "Idempotency",
        V2BridgeResult::Analytics(_) => "Analytics",
        V2BridgeResult::Milestones(_) => "Milestones",
        V2BridgeResult::Lineage(_) => "Lineage",
        V2BridgeResult::Branches(_) => "Branches",
        V2BridgeResult::Organism(_) => "Organism",
        V2BridgeResult::FieldTiles(_) => "FieldTiles",
        V2BridgeResult::CellVm(_) => "CellVm",
        V2BridgeResult::TraceV2(_) => "TraceV2",
        V2BridgeResult::Phenotype(_) => "Phenotype",
        V2BridgeResult::PhenotypeTable(_) => "PhenotypeTable",
        V2BridgeResult::Leaderboard(_) => "Leaderboard",
        V2BridgeResult::LineageHead(_) => "LineageHead",
        V2BridgeResult::LineageMap(_) => "LineageMap",
        V2BridgeResult::LineageJournal(_) => "LineageJournal",
        V2BridgeResult::GenomeComparison(_) => "GenomeComparison",
        V2BridgeResult::PromoterEvaluation(_) => "PromoterEvaluation",
        V2BridgeResult::LineageRelationship(_) => "LineageRelationship",
        V2BridgeResult::V2Query(_) => "V2Query",
        V2BridgeResult::WorldCatalog(_) => "WorldCatalog",
        V2BridgeResult::WorldVerify(_) => "WorldVerify",
        V2BridgeResult::VgsImportPreview(_) => "VgsImportPreview",
        V2BridgeResult::VgsExportPreview(_) => "VgsExportPreview",
        V2BridgeResult::AiActivity(_) => "AiActivity",
        V2BridgeResult::StateHash(_) => "StateHash",
    }
}

// ---------------------------------------------------------------------------
// Catalog view models: worlds / branches / checkpoints / storage / verify
// ---------------------------------------------------------------------------

/// Deterministic catalog checkpoint ordering for a branch filter.
pub(super) fn catalog_checkpoint_ids(
    snapshot: &WorldCatalogSnapshot,
    filter: Option<BranchId>,
) -> Vec<CheckpointId> {
    snapshot
        .checkpoints
        .iter()
        .filter(|checkpoint| filter.is_none_or(|branch| checkpoint.branch_id == branch))
        .map(|checkpoint| checkpoint.checkpoint_id)
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchRowView {
    pub branch_id: BranchId,
    pub id_short: String,
    pub name: String,
    pub is_current: bool,
    pub is_selected: bool,
    pub parent_line: String,
    pub fork_checkpoint_line: Option<String>,
    pub head_checkpoint_line: Option<String>,
    pub summary: String,
}

pub fn build_branch_rows(
    view: &BranchesViewV1,
    selected_branch: Option<BranchId>,
    lang: Language,
) -> Vec<BranchRowView> {
    view.branches
        .iter()
        .map(|branch| {
            let parent_line = match branch.parent_branch_id {
                Some(parent) => tf(lang, "wb.branches.parent_value", &[&branch_short(parent)]),
                None => tr(lang, "wb.branches.parent_unavailable"),
            };
            let fork_checkpoint_line = branch
                .fork_checkpoint_id
                .map(|id| tf(lang, "wb.branches.forked_from", &[&checkpoint_short(id)]));
            let head_checkpoint_line = branch
                .head_checkpoint_id
                .map(|id| tf(lang, "wb.branches.head", &[&checkpoint_short(id)]));
            let marker = if branch.is_current { "●" } else { "○" };
            let summary = format!(
                "{marker} {} · {} · tick_rate={} Hz · seed={} · {}",
                sanitize_display(&branch.branch_name),
                branch_short(branch.branch_id),
                view.world.tick_rate_hz,
                view.world.seed,
                sanitize_display(&view.world.scenario_id),
            );
            BranchRowView {
                branch_id: branch.branch_id,
                id_short: branch_short(branch.branch_id),
                name: sanitize_display(&branch.branch_name),
                is_current: branch.is_current,
                is_selected: selected_branch == Some(branch.branch_id),
                parent_line,
                fork_checkpoint_line,
                head_checkpoint_line,
                summary,
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointCatalogRowView {
    pub checkpoint_id: CheckpointId,
    pub id_short: String,
    pub branch_id_short: String,
    pub branch_name: String,
    pub tick: u64,
    pub status_line: String,
    pub committed: bool,
    pub pinned: bool,
    pub tags_line: String,
    pub reasons_line: String,
    pub parent_line: String,
    pub manifest_line: String,
    pub is_selected: bool,
    pub summary: String,
}

pub fn build_catalog_checkpoint_rows(
    snapshot: &WorldCatalogSnapshot,
    branch_filter: Option<BranchId>,
    selected_checkpoint: Option<CheckpointId>,
    lang: Language,
) -> Vec<CheckpointCatalogRowView> {
    let branch_names: BTreeMap<BranchId, String> = snapshot
        .branches
        .iter()
        .map(|branch| (branch.branch_id, sanitize_display(&branch.name)))
        .collect();
    snapshot
        .checkpoints
        .iter()
        .filter(|checkpoint| branch_filter.is_none_or(|branch| checkpoint.branch_id == branch))
        .map(|checkpoint| {
            let branch_name = branch_names
                .get(&checkpoint.branch_id)
                .cloned()
                .unwrap_or_else(|| tr(lang, "wb.checkpoints.branch_external"));
            let status_line = if checkpoint.committed {
                tr(lang, "wb.checkpoints.status.committed")
            } else {
                tr(lang, "wb.checkpoints.status.pruned")
            };
            let pin_marker = if checkpoint.pinned { "📌" } else { "·" };
            let tags_line = if checkpoint.tags.is_empty() {
                tr(lang, "wb.checkpoints.no_tags")
            } else {
                checkpoint
                    .tags
                    .iter()
                    .map(|tag| sanitize_display(tag))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let reasons_line = if checkpoint.reasons.is_empty() {
                unavailable(lang)
            } else {
                checkpoint
                    .reasons
                    .iter()
                    .map(|reason| checkpoint_reason_label(lang, *reason))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let parent_line = checkpoint
                .parent_checkpoint_id
                .map(checkpoint_short)
                .unwrap_or_else(|| "—".to_owned());
            let manifest_line = if checkpoint.manifest_ok {
                tr(lang, "wb.checkpoints.manifest_ok")
            } else {
                tf(
                    lang,
                    "wb.checkpoints.manifest_bad",
                    &[&sanitize_display(
                        checkpoint.manifest_error.as_deref().unwrap_or("unknown"),
                    )],
                )
            };
            let selected_marker = if selected_checkpoint == Some(checkpoint.checkpoint_id) {
                "▸"
            } else {
                "·"
            };
            let summary = format!(
                "{selected_marker} {pin_marker} {} · branch={} · tick={} · {} · tags=[{}]",
                checkpoint_short(checkpoint.checkpoint_id),
                branch_name,
                checkpoint.tick,
                status_line,
                tags_line
            );
            CheckpointCatalogRowView {
                checkpoint_id: checkpoint.checkpoint_id,
                id_short: checkpoint_short(checkpoint.checkpoint_id),
                branch_id_short: branch_short(checkpoint.branch_id),
                branch_name,
                tick: checkpoint.tick,
                status_line,
                committed: checkpoint.committed,
                pinned: checkpoint.pinned,
                tags_line,
                reasons_line,
                parent_line,
                manifest_line,
                is_selected: selected_checkpoint == Some(checkpoint.checkpoint_id),
                summary,
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolCheckpointRowView {
    pub checkpoint_id: CheckpointId,
    pub id_short: String,
    pub tick: u64,
    pub label: String,
    pub pinned: bool,
    pub reasons_line: String,
    pub is_selected: bool,
    pub summary: String,
}

pub fn build_protocol_checkpoint_rows(
    checkpoints: &[CheckpointSummaryV1],
    _branches: &BranchesViewV1,
    selected_checkpoint: Option<CheckpointId>,
    lang: Language,
) -> Vec<ProtocolCheckpointRowView> {
    checkpoints
        .iter()
        .map(|checkpoint| {
            let label = checkpoint
                .label
                .as_deref()
                .map(sanitize_display)
                .unwrap_or_else(|| "—".to_owned());
            let reasons_line = if checkpoint.reasons.is_empty() {
                unavailable(lang)
            } else {
                checkpoint
                    .reasons
                    .iter()
                    .map(|reason| checkpoint_reason_label(lang, *reason))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let marker = if selected_checkpoint == Some(checkpoint.checkpoint_id) {
                "▸"
            } else {
                "·"
            };
            let pin = if checkpoint.pinned { "📌" } else { "·" };
            let summary = format!(
                "{marker} {pin} {} · tick={} · label={} · reasons=[{}]",
                checkpoint_short(checkpoint.checkpoint_id),
                checkpoint.tick,
                label,
                reasons_line
            );
            ProtocolCheckpointRowView {
                checkpoint_id: checkpoint.checkpoint_id,
                id_short: checkpoint_short(checkpoint.checkpoint_id),
                tick: checkpoint.tick,
                label,
                pinned: checkpoint.pinned,
                reasons_line,
                is_selected: selected_checkpoint == Some(checkpoint.checkpoint_id),
                summary,
            }
        })
        .collect()
}

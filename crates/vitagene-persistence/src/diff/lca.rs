use std::collections::{BTreeMap, BTreeSet};

use vitagene_protocol::CheckpointId;

use super::{AncestorInfo, AncestorSource, AncestorStatus};
use crate::catalog::{Catalog, CheckpointRow};
use crate::error::PersistenceError;

fn ancestor_chain(
    rows: &BTreeMap<CheckpointId, CheckpointRow>,
    start: CheckpointId,
) -> Vec<(CheckpointId, u32)> {
    let mut chain = Vec::new();
    let mut visited = BTreeSet::new();
    let mut current = Some(start);
    let mut distance = 0u32;
    while let Some(id) = current {
        if !visited.insert(id) {
            break;
        }
        let Some(row) = rows.get(&id) else {
            break;
        };
        chain.push((id, distance));
        current = row.parent_id;
        distance = distance.saturating_add(1);
    }
    chain
}

fn lca_from_chains(
    left_chain: &[(CheckpointId, u32)],
    right_chain: &[(CheckpointId, u32)],
) -> Option<(CheckpointId, u32, u32)> {
    let right_distances: BTreeMap<CheckpointId, u32> = right_chain.iter().copied().collect();
    for (id, left_distance) in left_chain {
        if let Some(right_distance) = right_distances.get(id) {
            return Some((*id, *left_distance, *right_distance));
        }
    }
    None
}

fn lca_by_parent_links(
    rows: &BTreeMap<CheckpointId, CheckpointRow>,
    left: CheckpointId,
    right: CheckpointId,
) -> Option<(CheckpointId, u32, u32)> {
    let left_chain = ancestor_chain(rows, left);
    let right_chain = ancestor_chain(rows, right);
    lca_from_chains(&left_chain, &right_chain)
}

fn unavailable_info(
    left_fork: Option<CheckpointId>,
    right_fork: Option<CheckpointId>,
    reason: impl Into<String>,
) -> AncestorInfo {
    AncestorInfo {
        status: AncestorStatus::Unavailable,
        lca_checkpoint_id: None,
        lca_tick: None,
        lca_state_hash: None,
        lca_branch_id: None,
        source: None,
        left_is_ancestor_of_right: false,
        right_is_ancestor_of_left: false,
        diverged: false,
        left_distance_to_lca: None,
        right_distance_to_lca: None,
        left_branch_fork_checkpoint: left_fork,
        right_branch_fork_checkpoint: right_fork,
        unavailable_reason: Some(reason.into()),
    }
}

struct LcaMatch {
    lca_id: CheckpointId,
    left_distance: Option<u32>,
    right_distance: Option<u32>,
    source: AncestorSource,
}

fn available_info(
    rows: &BTreeMap<CheckpointId, CheckpointRow>,
    left_id: CheckpointId,
    right_id: CheckpointId,
    matched: LcaMatch,
    left_fork: Option<CheckpointId>,
    right_fork: Option<CheckpointId>,
) -> Result<AncestorInfo, PersistenceError> {
    let LcaMatch {
        lca_id,
        left_distance,
        right_distance,
        source,
    } = matched;
    let Some(lca_row) = rows.get(&lca_id) else {
        return Ok(unavailable_info(
            left_fork,
            right_fork,
            format!("LCA checkpoint {lca_id} is missing from the catalog"),
        ));
    };
    let left_is_ancestor_of_right = match left_distance {
        Some(distance) => distance == 0,
        None => lca_id == left_id,
    };
    let right_is_ancestor_of_left = match right_distance {
        Some(distance) => distance == 0,
        None => lca_id == right_id,
    };
    let diverged = match (left_distance, right_distance) {
        (Some(left_distance), Some(right_distance)) => left_distance > 0 && right_distance > 0,
        _ => lca_id != left_id && lca_id != right_id,
    };
    Ok(AncestorInfo {
        status: AncestorStatus::Available,
        lca_checkpoint_id: Some(lca_id),
        lca_tick: Some(lca_row.tick),
        lca_state_hash: Some(lca_row.state_hash),
        lca_branch_id: Some(lca_row.branch_id),
        source: Some(source),
        left_is_ancestor_of_right,
        right_is_ancestor_of_left,
        diverged,
        left_distance_to_lca: left_distance,
        right_distance_to_lca: right_distance,
        left_branch_fork_checkpoint: left_fork,
        right_branch_fork_checkpoint: right_fork,
        unavailable_reason: None,
    })
}

/// Compute LCA/divergence metadata using checkpoint parent links first and
/// branch fork metadata only as an explicit fallback. If neither establishes a
/// common ancestor, returns `Unavailable` with `lca_checkpoint_id = None`.
pub(crate) fn ancestor_info(
    catalog: &Catalog,
    left: &CheckpointRow,
    right: &CheckpointRow,
) -> Result<AncestorInfo, PersistenceError> {
    let rows: BTreeMap<CheckpointId, CheckpointRow> = catalog
        .checkpoint_rows()?
        .into_iter()
        .map(|row| (row.id, row))
        .collect();

    let left_fork = catalog
        .branch_row(left.branch_id)?
        .and_then(|branch| branch.fork_checkpoint);
    let right_fork = catalog
        .branch_row(right.branch_id)?
        .and_then(|branch| branch.fork_checkpoint);

    if left.id == right.id {
        return available_info(
            &rows,
            left.id,
            right.id,
            LcaMatch {
                lca_id: left.id,
                left_distance: Some(0),
                right_distance: Some(0),
                source: AncestorSource::SameCheckpoint,
            },
            left_fork,
            right_fork,
        );
    }

    if let Some((lca_id, left_distance, right_distance)) =
        lca_by_parent_links(&rows, left.id, right.id)
    {
        return available_info(
            &rows,
            left.id,
            right.id,
            LcaMatch {
                lca_id,
                left_distance: Some(left_distance),
                right_distance: Some(right_distance),
                source: AncestorSource::ParentLinks,
            },
            left_fork,
            right_fork,
        );
    }

    // Fallback: branch metadata names the fork point even when explicit parent
    // links are missing. Only trust it when both branches agree on the same
    // checkpoint, or their fork checkpoints share an ancestor via parent links.
    if let (Some(left_fork_id), Some(right_fork_id)) = (left_fork, right_fork) {
        if left_fork_id == right_fork_id {
            return available_info(
                &rows,
                left.id,
                right.id,
                LcaMatch {
                    lca_id: left_fork_id,
                    left_distance: None,
                    right_distance: None,
                    source: AncestorSource::BranchForkMetadata,
                },
                left_fork,
                right_fork,
            );
        }
        if let Some((lca_id, _, _)) = lca_by_parent_links(&rows, left_fork_id, right_fork_id) {
            return available_info(
                &rows,
                left.id,
                right.id,
                LcaMatch {
                    lca_id,
                    left_distance: None,
                    right_distance: None,
                    source: AncestorSource::BranchForkMetadata,
                },
                left_fork,
                right_fork,
            );
        }
    }

    Ok(unavailable_info(
        left_fork,
        right_fork,
        "no common ancestor in checkpoint parent links or branch fork metadata",
    ))
}

use std::collections::{BTreeMap, BTreeSet};

use vitagene_core::GenomeId;

use crate::mutation::{LineageEdge, LineageEventId, MutationKind};

use super::error::{LineageError, MAX_NON_VERTICAL_PARENTS, MAX_PARENTS};

pub(super) fn reachable_descendants(
    child_map: &BTreeMap<GenomeId, BTreeSet<GenomeId>>,
    by_genome: &BTreeMap<GenomeId, BTreeSet<LineageEventId>>,
    genome_id: GenomeId,
) -> Vec<GenomeId> {
    if !by_genome.contains_key(&genome_id) {
        return Vec::new();
    }
    let mut visited: BTreeSet<GenomeId> = BTreeSet::new();
    let mut stack: Vec<GenomeId> = vec![genome_id];
    while let Some(current) = stack.pop() {
        if let Some(children) = child_map.get(&current) {
            for child in children {
                if visited.insert(*child) {
                    stack.push(*child);
                }
            }
        }
    }
    visited.remove(&genome_id);
    visited.into_iter().collect()
}

pub(super) fn vertical_parent_ids(edges: &[LineageEdge]) -> Vec<GenomeId> {
    let mut parents: Vec<GenomeId> = edges
        .iter()
        .filter(|edge| edge.kind.is_vertical())
        .map(|edge| edge.parent_genome_id)
        .collect();
    parents.sort_unstable();
    parents.dedup();
    parents
}

pub(super) fn canonicalize_edges(
    genome_id: GenomeId,
    mutation_kind: MutationKind,
    edges: &[LineageEdge],
    legacy_parent_ids: &[GenomeId],
) -> Result<Vec<LineageEdge>, LineageError> {
    let mut raw: Vec<LineageEdge> = edges.to_vec();
    if raw.is_empty() && !legacy_parent_ids.is_empty() {
        if mutation_kind.is_origin() {
            return Err(LineageError::OriginWithParents {
                genome: genome_id,
                kind: mutation_kind,
            });
        }
        let kind = mutation_kind.edge_kind();
        raw = legacy_parent_ids
            .iter()
            .map(|parent| LineageEdge::new(*parent, genome_id, kind))
            .collect();
    }
    if mutation_kind.is_origin() {
        if raw.is_empty() {
            return Ok(Vec::new());
        }
        return Err(LineageError::OriginWithParents {
            genome: genome_id,
            kind: mutation_kind,
        });
    }
    if raw.is_empty() {
        return Err(LineageError::MissingParents {
            genome: genome_id,
            kind: mutation_kind,
        });
    }
    for edge in &raw {
        if edge.child_genome_id != genome_id {
            return Err(LineageError::InvalidEdgeChild {
                genome: genome_id,
                child: edge.child_genome_id,
            });
        }
    }
    let vertical_count = raw.iter().filter(|edge| edge.is_vertical()).count();
    let non_vertical_count = raw.len() - vertical_count;
    if vertical_count > MAX_PARENTS {
        return Err(LineageError::InvalidParentCount {
            genome: genome_id,
            count: vertical_count,
            max: MAX_PARENTS,
        });
    }
    if non_vertical_count > MAX_NON_VERTICAL_PARENTS {
        return Err(LineageError::TooManyNonVerticalEdges {
            genome: genome_id,
            count: non_vertical_count,
            max: MAX_NON_VERTICAL_PARENTS,
        });
    }
    for edge in &raw {
        if edge.parent_genome_id == genome_id {
            return Err(LineageError::SelfParent { genome: genome_id });
        }
    }
    raw.sort_unstable_by_key(|edge| (edge.parent_genome_id, edge.kind, edge.child_genome_id));
    for pair in raw.windows(2) {
        if pair[0].parent_genome_id == pair[1].parent_genome_id {
            return Err(LineageError::DuplicateParent {
                genome: genome_id,
                parent: pair[0].parent_genome_id,
            });
        }
    }
    Ok(raw)
}

use super::*;

pub(super) fn build_lineage(
    snapshot: &WorldSnapshot,
    genome_id_by_key: &BTreeMap<Digest, u64>,
    push: &mut impl FnMut(&str, String),
) -> LineageStateV2 {
    if snapshot.lineage_segments.len() > 1 {
        push(
            "lineage_segments",
            "multiple v1 lineage segments cannot be losslessly collapsed into one v2 lineage state"
                .to_owned(),
        );
    }
    for segment in &snapshot.lineage_segments {
        if segment.segment_id != 0 {
            push(
                "lineage_segments.segment_id",
                format!(
                    "segment_id {} has no v2 lineage field; only segment 0 maps losslessly",
                    segment.segment_id
                ),
            );
        }
        if !segment.sealed {
            push(
                "lineage_segments.sealed",
                "unsealed v1 lineage segment has no v2 representation".to_owned(),
            );
        }
    }
    let mut lineage_src_records: Vec<_> = snapshot
        .lineage_segments
        .iter()
        .flat_map(|s| s.records.iter().cloned())
        .collect();
    lineage_src_records.sort_by_key(|r| r.lineage_id);
    for pair in lineage_src_records.windows(2) {
        if pair[0].lineage_id == pair[1].lineage_id {
            push(
                "lineage_segments.records",
                format!("duplicate lineage id {}", pair[0].lineage_id),
            );
        }
    }
    let next_event_id = snapshot.scheduler.next_event_seq;
    if next_event_id == 0 || next_event_id <= lineage_src_records.len() as u64 {
        push(
            "scheduler.next_event_seq",
            format!(
                "next_event_seq {next_event_id} must be non-zero and exceed lineage record count {}",
                lineage_src_records.len()
            ),
        );
    }
    let mut lineage_genome_by_lineage_id: BTreeMap<u64, u64> = BTreeMap::new();
    for rec in &lineage_src_records {
        let genome_id = genome_id_by_key
            .get(&rec.genome_digest)
            .copied()
            .unwrap_or(0);
        lineage_genome_by_lineage_id.insert(rec.lineage_id, genome_id);
    }
    let mut lineage_records: Vec<LineageRecordV2> = Vec::new();
    for (idx, rec) in lineage_src_records.iter().enumerate() {
        if rec.mutation_count != 0 {
            push(
                "lineage_segments.records.mutation_count",
                format!(
                    "lineage record {} mutation_count {} has no v2 field",
                    rec.lineage_id, rec.mutation_count
                ),
            );
        }
        let genome_id = lineage_genome_by_lineage_id
            .get(&rec.lineage_id)
            .copied()
            .unwrap_or(0);
        let mut parent_genome_ids = Vec::new();
        let mut edges = Vec::new();
        if let Some(parent_lineage_id) = rec.parent_lineage_id {
            match lineage_genome_by_lineage_id.get(&parent_lineage_id) {
                Some(parent_genome_id) => {
                    parent_genome_ids.push(*parent_genome_id);
                    edges.push(LineageEdgeV2 {
                        parent_genome_id: *parent_genome_id,
                        child_genome_id: genome_id,
                        edge_kind: 0,
                    });
                }
                None => push(
                    "lineage_segments.records.parent_lineage_id",
                    format!(
                        "lineage record {} references missing parent lineage {}",
                        rec.lineage_id, parent_lineage_id
                    ),
                ),
            }
        }
        let digest_bytes: [u8; 32] = *rec.genome_digest.as_bytes();
        lineage_records.push(LineageRecordV2 {
            event_id: (idx as u64) + 1,
            genome_id,
            parent_genome_ids,
            edges,
            mutation_kind: String::new(),
            tick: rec.birth_tick,
            cell_id: 0,
            lineage_id: rec.lineage_id,
            birth_depth: rec.birth_depth,
            fate: 0,
            genome_digest: Some(digest_bytes),
        });
    }
    LineageStateV2 {
        next_event_id: next_event_id.max(lineage_records.len() as u64 + 1),
        records: lineage_records,
    }
}

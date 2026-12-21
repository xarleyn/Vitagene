use super::*;

pub(super) fn build_replay(
    snapshot: &WorldSnapshot,
    policy: &V1ToV2MigrationPolicy,
    push: &mut impl FnMut(&str, String),
) -> ReplayStateV2 {
    let mut replay_limits_ok = true;
    if policy.replay_segment_target_bytes == 0
        || policy.replay_segment_max_bytes == 0
        || policy.replay_segment_target_bytes > policy.replay_segment_max_bytes
    {
        replay_limits_ok = false;
        push(
            "policy.replay_limits",
            format!(
                "invalid replay limits target={} max={}",
                policy.replay_segment_target_bytes, policy.replay_segment_max_bytes
            ),
        );
    }
    let mut journal_segments_sorted: Vec<_> = snapshot.journal_segments.iter().collect();
    journal_segments_sorted.sort_by_key(|s| s.segment_id);
    let mut sealed_segments: Vec<ReplaySegmentV2> = Vec::new();
    let mut total_replay_records = 0u64;
    for (idx, segment) in journal_segments_sorted.iter().enumerate() {
        if segment.segment_id != idx as u64 {
            push(
                "journal_segments.segment_id",
                format!(
                    "v1 journal segment_id {} must equal contiguous v2 index {idx}",
                    segment.segment_id
                ),
            );
        }
        if !segment.sealed {
            push(
                "journal_segments.sealed",
                format!("journal segment {} is unsealed", segment.segment_id),
            );
        }
        let mut records_src = segment.records.clone();
        records_src.sort_by_key(|r| r.sequence);
        let first_seq = records_src.first().map(|r| r.sequence).unwrap_or(0);
        if segment.first_sequence != first_seq {
            push(
                "journal_segments.first_sequence",
                format!(
                    "segment {} first_sequence {} differs from first record sequence {first_seq}",
                    segment.segment_id, segment.first_sequence
                ),
            );
        }
        let mut records = Vec::with_capacity(records_src.len());
        for rec in records_src {
            if rec.phase > u16::from(u8::MAX) {
                push(
                    "journal_segments.record.phase",
                    format!("record seq {} phase {} exceeds u8", rec.sequence, rec.phase),
                );
            }
            if rec.payload.len() > V2_MAX_REPLAY_PAYLOAD_BYTES {
                push(
                    "journal_segments.record.payload",
                    format!(
                        "record seq {} payload length {} exceeds v2 limit {}",
                        rec.sequence,
                        rec.payload.len(),
                        V2_MAX_REPLAY_PAYLOAD_BYTES
                    ),
                );
            }
            let (kind_code, kind_other_tag) = if rec.kind <= 3 {
                (rec.kind as u8, None)
            } else {
                (4u8, Some(rec.kind))
            };
            records.push(ReplayInputRecordV2 {
                seq: rec.sequence,
                tick: rec.tick,
                phase: rec.phase as u8,
                kind_code,
                kind_other_tag,
                payload: rec.payload,
            });
            total_replay_records = total_replay_records.saturating_add(1);
        }
        sealed_segments.push(ReplaySegmentV2 {
            index: idx as u64,
            records,
        });
    }
    ReplayStateV2 {
        segment_target_bytes: if replay_limits_ok {
            policy.replay_segment_target_bytes
        } else {
            1
        },
        segment_max_bytes: if replay_limits_ok {
            policy.replay_segment_max_bytes
        } else {
            1
        },
        sealed_segments,
        active_records: Vec::new(),
        cursor: total_replay_records,
    }
}

use super::*;

pub(super) fn build_rng(
    snapshot: &WorldSnapshot,
    push: &mut impl FnMut(&str, String),
) -> RngStateV2 {
    if snapshot.rng_state.algorithm_id != V1_PCG32_ALGORITHM_ID
        || snapshot.rng_state.algorithm_version != V1_PCG32_ALGORITHM_VERSION
    {
        push(
            "rng.algorithm",
            format!(
                "v1 RNG algorithm {}/{} cannot be mapped to v2 PCG32 streams",
                snapshot.rng_state.algorithm_id, snapshot.rng_state.algorithm_version
            ),
        );
    }
    let mut streams: Vec<RngStreamStateV2> = Vec::new();
    let mut seen_streams: BTreeSet<u64> = BTreeSet::new();
    for stream in &snapshot.rng_state.streams {
        if !seen_streams.insert(stream.stream_id) {
            push(
                "rng.streams",
                format!("duplicate RNG stream id {}", stream.stream_id),
            );
            continue;
        }
        if stream.state[2] != 0 || stream.state[3] != 0 || stream.counter != 0 {
            push(
                "rng.stream_state",
                format!(
                    "stream {} carries v1 words/counter not representable in v2 PCG32 state",
                    stream.stream_id
                ),
            );
        }
        if stream.state[1] & 1 == 0 {
            push(
                "rng.increment",
                format!(
                    "stream {} PCG32 increment {} is not odd",
                    stream.stream_id, stream.state[1]
                ),
            );
        }
        streams.push(RngStreamStateV2 {
            stream_id: stream.stream_id,
            state: stream.state[0],
            increment: stream.state[1] | 1,
        });
    }
    streams.sort_by_key(|s| s.stream_id);
    RngStateV2 { streams }
}

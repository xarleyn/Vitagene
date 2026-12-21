//! Shared fuzz-target bodies for VIT-100.
//!
//! The crate lives outside the root Cargo workspace (`[workspace]` in
//! `qa/fuzz/Cargo.toml`) and has two consumers:
//!
//! * `qa/fuzz/fuzz_targets/*.rs` — libFuzzer entry points built by `cargo fuzz`
//!   on nightly (default feature `fuzzing`);
//! * `qa/fuzz/tests/corpus_regression.rs` — a stable-toolchain regression test
//!   that runs the checked-in seed corpus and crash corpus through the exact
//!   same functions without linking libFuzzer
//!   (`cargo test --manifest-path qa/fuzz/Cargo.toml --no-default-features`).
//!
//! Every decoder returns a typed `Result`; nothing here panics on arbitrary
//! input, and input size plus VM instruction/fuel budgets are bounded so a
//! single test-case cannot hang or allocate unboundedly.

#![forbid(unsafe_code)]

use vitagene_genevm::{CellActions, GeneVm, SenseInputs, VmConfig};
use vitagene_genome::{Genome, MutationKind, SplitMix64, assemble, disassemble, disassemble_bytes};
use vitagene_persistence::{CasLimits, decode_vgo_bytes, read_vgs_bytes, read_vgs_v1_bytes};
use vitagene_protocol::sim::{SimEventBatchV1, SimFrameV1, SimMessageV1, SimReplyV1, SimRequestV1};
use vitagene_protocol::sim_v2::{
    InterventionAppliedV1, InterventionKindV1, InterventionProposalV1, ProvenanceRecordV1,
    SimV2Message, SimV2Reply, SimV2Request,
};
use vitagene_protocol::sim_v2_queries::{
    SimV2QueryMessage, SimV2QueryReply, SimV2QueryRequest, SimV2QueryResultV1,
};
use vitagene_protocol::snapshot_v2::{
    BondPageV2, CellPageV2, FieldStateV2, GenomeStoreV2, LineageStateV2, OrganismStateV2,
    PhysicsStateV2, ReplayStateV2, RngStateV2, SchedulerStateV2, VmPageV2, WorldConfigV2,
};
use vitagene_protocol::vgo::{VgoEnvelope, VgoHeader, VgoLimits};
use vitagene_protocol::vgs::{VgsFooter, VgsHeader, VgsIndex, VgsIndexV2, VgsLimits};
use vitagene_protocol::{
    AnalyticsSegmentV1, BondPageV1, CellPageV1, Digest, EvolutionStateV1, FieldTileV1, GenomeV1,
    JournalSegmentV1, LineageSegmentV1, ManifestV1, PhysicsStateV1, RngStateV1, SchedulerStateV1,
    VmPageV1, WorldConfigV1,
};
use vitagene_replay::{HashCheckFile, import_replay_jsonl, parse_hash_hex};

/// Hard cap on input bytes accepted by any shared target body. The fuzz
/// workflow passes `-max_len=4096`; direct callers and regression corpus files
/// get the same safety bound here.
pub const MAX_FUZZ_INPUT_BYTES: usize = 64 * 1024;

/// VM instruction budget per tick for fuzzed genomes (bounded execution).
pub const FUZZ_VM_INSTRUCTIONS_PER_TICK: u32 = 64;
/// VM fuel budget in raw units (`64u` = `64 * 256` raw) for fuzzed genomes.
pub const FUZZ_VM_FUEL_RAW: i32 = 64 * 256;
/// Maximum VM ticks executed per fuzzed genome.
pub const FUZZ_VM_TICKS: usize = 3;
/// Maximum action intents buffered per fuzzed VM tick.
pub const FUZZ_VM_MAX_ACTIONS: usize = 16;

/// Every cargo-fuzz target name in this crate, in deterministic order.
pub const TARGETS: &[&str] = &[
    "genevm_decode",
    "genevm_mutate",
    "genome_assemble",
    "vgen_decode",
    "genome_mutate",
    "protocol_v1",
    "protocol_v2",
    "protocol_v2_queries",
    "snapshot_v2",
    "persistence_vgo",
    "persistence_vgs_read",
    "persistence_cas_envelope",
    "replay_decoders",
];

/// Dispatches one corpus input to the named target body.
///
/// Returns `false` for an unknown target name so the corpus test can report a
/// misplaced corpus file instead of silently ignoring it.
pub fn exercise_target(target: &str, data: &[u8]) -> bool {
    match target {
        "genevm_decode" => fuzz_genevm_decode(data),
        "genevm_mutate" => fuzz_genevm_mutate(data),
        "genome_assemble" => fuzz_genome_assemble(data),
        "vgen_decode" => fuzz_vgen_decode(data),
        "genome_mutate" => fuzz_genome_mutate(data),
        "protocol_v1" => fuzz_protocol_v1(data),
        "protocol_v2" => fuzz_protocol_v2(data),
        "protocol_v2_queries" => fuzz_protocol_v2_queries(data),
        "snapshot_v2" => fuzz_snapshot_v2(data),
        "persistence_vgo" => fuzz_persistence_vgo(data),
        "persistence_vgs_read" => fuzz_persistence_vgs_read(data),
        "persistence_cas_envelope" => fuzz_persistence_cas_envelope(data),
        "replay_decoders" => fuzz_replay_decoders(data),
        _ => return false,
    }
    true
}

fn capped(data: &[u8]) -> Option<&[u8]> {
    (data.len() <= MAX_FUZZ_INPUT_BYTES).then_some(data)
}

fn seed_from(data: &[u8]) -> u64 {
    let mut state: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in data.iter().take(1024) {
        state ^= u64::from(byte);
        state = state.wrapping_mul(0x0000_0100_0000_01b3);
    }
    state
}

fn bounded_vgo_limits() -> VgoLimits {
    let mut limits = VgoLimits::default();
    limits.max_uncompressed_bytes = limits.max_uncompressed_bytes.min(4 * 1024 * 1024);
    limits.max_compressed_bytes = limits.max_compressed_bytes.min(4 * 1024 * 1024);
    limits
}

fn bounded_vgs_limits() -> VgsLimits {
    let mut limits = VgsLimits::default();
    limits.max_roots = limits.max_roots.min(64);
    limits.max_entries = limits.max_entries.min(256);
    limits.max_branches = limits.max_branches.min(64);
    limits.max_total_decompressed_bytes = limits.max_total_decompressed_bytes.min(4 * 1024 * 1024);
    limits.max_container_bytes = limits.max_container_bytes.min(4 * 1024 * 1024);
    limits.object = bounded_vgo_limits();
    limits
}

fn bounded_cas_limits() -> CasLimits {
    let mut limits = CasLimits::default();
    limits.max_raw_bytes = limits.max_raw_bytes.min(4 * 1024 * 1024);
    limits.max_compressed_bytes = limits.max_compressed_bytes.min(4 * 1024 * 1024);
    limits
}

fn digest_for_data(data: &[u8]) -> Digest {
    if data.len() >= vitagene_protocol::VGO_HEADER_LEN
        && let Ok(header) = VgoHeader::decode(&data[..vitagene_protocol::VGO_HEADER_LEN])
    {
        return header.content_digest;
    }
    Digest::from_bytes([0u8; 32])
}

fn inputs_from_data(data: &[u8]) -> SenseInputs {
    let mut inputs = SenseInputs::new();
    for (index, slot) in inputs.channels.iter_mut().enumerate() {
        let byte = data.get(index).copied().unwrap_or(0);
        *slot = i32::from(byte) * 256;
    }
    for (index, slot) in inputs.gradients.iter_mut().enumerate() {
        let byte = data.get(index + 16).copied().unwrap_or(0);
        *slot = i32::from(byte) * 128;
    }
    for (index, slot) in inputs.scan.iter_mut().enumerate() {
        let byte = data.get(index + 32).copied().unwrap_or(0);
        *slot = i32::from(byte) * 256;
    }
    for (index, slot) in inputs.received_signals.iter_mut().enumerate() {
        let byte = data.get(index + 48).copied().unwrap_or(0);
        *slot = i32::from(byte) * 256;
    }
    inputs
}

fn run_bounded_vm(genome: &Genome, inputs: &SenseInputs) {
    let config = VmConfig {
        instructions_per_tick: FUZZ_VM_INSTRUCTIONS_PER_TICK,
        max_actions_per_tick: FUZZ_VM_MAX_ACTIONS,
        trace_capacity: 0,
        ..VmConfig::default()
    };
    let mut vm = GeneVm::with_fuel(config, FUZZ_VM_FUEL_RAW);
    let mut actions = CellActions::with_limit(FUZZ_VM_MAX_ACTIONS);
    for _ in 0..FUZZ_VM_TICKS {
        let _ = vm.run_tick_summary(genome, inputs, &mut actions);
    }
}

const TINY_VALID_ASM: &str = "GENE G0\n    LOAD R0, #1\n    HALT\nEND\n";

fn tiny_valid_genome() -> Genome {
    assemble(TINY_VALID_ASM).expect("static tiny genome always assembles")
}

/// Decode arbitrary VGEN bytes and, if valid, execute the decoded genome under
/// bounded instruction/fuel budgets.
pub fn fuzz_genevm_decode(data: &[u8]) {
    let Some(data) = capped(data) else {
        return;
    };
    if let Ok(genome) = Genome::decode(data) {
        let inputs = inputs_from_data(data);
        run_bounded_vm(&genome, &inputs);
        let _ = disassemble(&genome);
    }
}

/// Mutate either the decoded genome (when valid) or a fixed tiny valid genome
/// with an input-seeded deterministic RNG, then run bounded VM ticks.
pub fn fuzz_genevm_mutate(data: &[u8]) {
    let Some(data) = capped(data) else {
        return;
    };
    let base = Genome::decode(data).unwrap_or_else(|_| tiny_valid_genome());
    let mut rng = SplitMix64::new(seed_from(data));
    let mut genome = base;
    for _ in 0..3 {
        let candidate = genome.mutate_random(&mut rng);
        if candidate.validate().is_err() {
            break;
        }
        genome = candidate;
    }
    let inputs = inputs_from_data(data);
    run_bounded_vm(&genome, &inputs);
}

/// Assemble arbitrary text through the bounded assembler and disassemble any
/// successful genome.
pub fn fuzz_genome_assemble(data: &[u8]) {
    let Some(data) = capped(data) else {
        return;
    };
    let text = String::from_utf8_lossy(data);
    if let Ok(genome) = assemble(&text) {
        let _ = disassemble(&genome);
        if let Ok(bytes) = genome.encode() {
            let _ = Genome::decode(&bytes);
        }
    }
    let _ = disassemble_bytes(data);
}

/// Decode arbitrary bytes as VGEN and as disassembly input (typed errors).
pub fn fuzz_vgen_decode(data: &[u8]) {
    let Some(data) = capped(data) else {
        return;
    };
    let _ = Genome::decode(data);
    let _ = disassemble_bytes(data);
}

/// Exercise every unary mutation kind with an input-seeded RNG and check
/// length/structure/encoding invariants. If the input itself decodes as a
/// valid VGEN genome, mutate it as well.
pub fn fuzz_genome_mutate(data: &[u8]) {
    let Some(data) = capped(data) else {
        return;
    };
    let base = tiny_valid_genome();
    let mut rng = SplitMix64::new(seed_from(data));
    for kind in MutationKind::ALL {
        let mutated = base.mutate(kind, &mut rng);
        assert!(
            mutated.validate().is_ok(),
            "mutation {kind:?} produced an invalid genome"
        );
        if let Ok(bytes) = mutated.encode() {
            assert!(
                Genome::decode(&bytes).is_ok(),
                "mutation {kind:?} encoded bytes that failed to decode"
            );
        }
    }
    if let Ok(decoded) = Genome::decode(data) {
        let mutated = decoded.mutate_random(&mut rng);
        assert!(
            mutated.validate().is_ok(),
            "mutate_random produced an invalid genome"
        );
    }
}

/// Protocol v1 decoders: framing/message types, snapshot DTOs, manifest, and
/// `.vgo`/`.vgs` headers/indexes.
pub fn fuzz_protocol_v1(data: &[u8]) {
    let Some(data) = capped(data) else {
        return;
    };
    let _ = SimMessageV1::decode(data);
    let _ = SimRequestV1::decode(data);
    let _ = SimReplyV1::decode(data);
    let _ = SimEventBatchV1::decode(data);
    let _ = SimFrameV1::decode(data);
    let _ = AnalyticsSegmentV1::decode_payload(data);
    let _ = BondPageV1::decode_payload(data);
    let _ = CellPageV1::decode_payload(data);
    let _ = EvolutionStateV1::decode_payload(data);
    let _ = FieldTileV1::decode_payload(data);
    let _ = GenomeV1::decode_payload(data);
    let _ = JournalSegmentV1::decode_payload(data);
    let _ = LineageSegmentV1::decode_payload(data);
    let _ = PhysicsStateV1::decode_payload(data);
    let _ = RngStateV1::decode_payload(data);
    let _ = SchedulerStateV1::decode_payload(data);
    let _ = VmPageV1::decode_payload(data);
    let _ = WorldConfigV1::decode_payload(data);
    let _ = ManifestV1::decode_payload(data);
    let _ = VgoHeader::decode(data);
    let _ = VgoEnvelope::parse(data, &bounded_vgo_limits());
    let limits = bounded_vgs_limits();
    let _ = VgsHeader::decode(data);
    let _ = VgsIndex::decode(data, &limits);
    let _ = VgsIndexV2::decode(data, &limits);
    let _ = VgsFooter::decode(data);
}

/// Protocol v2 extension decoders (interventions/provenance) plus manifest.
pub fn fuzz_protocol_v2(data: &[u8]) {
    let Some(data) = capped(data) else {
        return;
    };
    let _ = SimV2Message::decode(data);
    let _ = SimV2Request::decode(data);
    let _ = SimV2Reply::decode(data);
    let _ = InterventionKindV1::decode(data);
    let _ = InterventionProposalV1::decode(data);
    let _ = InterventionAppliedV1::decode(data);
    let _ = ProvenanceRecordV1::decode(data);
    let _ = ManifestV1::decode_payload(data);
}

/// Protocol v2 queries decoders (request/reply/message/result payloads).
pub fn fuzz_protocol_v2_queries(data: &[u8]) {
    let Some(data) = capped(data) else {
        return;
    };
    let _ = SimV2QueryMessage::decode(data);
    let _ = SimV2QueryRequest::decode(data);
    let _ = SimV2QueryReply::decode(data);
    let _ = SimV2QueryResultV1::decode(data);
}

/// Every v2 snapshot section payload decoder.
pub fn fuzz_snapshot_v2(data: &[u8]) {
    let Some(data) = capped(data) else {
        return;
    };
    let _ = WorldConfigV2::decode_payload(data);
    let _ = SchedulerStateV2::decode_payload(data);
    let _ = CellPageV2::decode_payload(data);
    let _ = VmPageV2::decode_payload(data);
    let _ = BondPageV2::decode_payload(data);
    let _ = FieldStateV2::decode_payload(data);
    let _ = GenomeStoreV2::decode_payload(data);
    let _ = RngStateV2::decode_payload(data);
    let _ = LineageStateV2::decode_payload(data);
    let _ = PhysicsStateV2::decode_payload(data);
    let _ = OrganismStateV2::decode_payload(data);
    let _ = ReplayStateV2::decode_payload(data);
    let _ = ManifestV1::decode_payload(data);
}

/// `.vgo` envelope/header parsing and bounded content verification.
pub fn fuzz_persistence_vgo(data: &[u8]) {
    let Some(data) = capped(data) else {
        return;
    };
    let limits = bounded_vgo_limits();
    let _ = VgoHeader::decode(data);
    let _ = VgoEnvelope::parse(data, &limits);
    let digest = digest_for_data(data);
    let _ = decode_vgo_bytes(data, &digest, &bounded_cas_limits());
}

/// Unified `.vgs` reader (v1/v2 container layouts) with tight resource limits.
pub fn fuzz_persistence_vgs_read(data: &[u8]) {
    let Some(data) = capped(data) else {
        return;
    };
    let limits = bounded_vgs_limits();
    let _ = read_vgs_bytes(data, &limits);
    let _ = read_vgs_v1_bytes(data, &limits);
    let _ = VgsHeader::decode(data);
    let _ = VgsIndex::decode(data, &limits);
    let _ = VgsIndexV2::decode(data, &limits);
    let _ = VgsFooter::decode(data);
}

/// CAS envelope decode path (`decode_vgo_bytes` with bounded limits and an
/// address derived from the header when possible).
pub fn fuzz_persistence_cas_envelope(data: &[u8]) {
    let Some(data) = capped(data) else {
        return;
    };
    let _ = VgoHeader::decode(data);
    let _ = VgoEnvelope::parse(data, &bounded_vgo_limits());
    let digest = digest_for_data(data);
    let _ = decode_vgo_bytes(data, &digest, &bounded_cas_limits());
}

/// Replay text decoders: canonical JSONL journal import, hash-check report
/// JSON, and 64-hex hash parsing. All failures are typed errors.
pub fn fuzz_replay_decoders(data: &[u8]) {
    let Some(data) = capped(data) else {
        return;
    };
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = import_replay_jsonl(text);
        let _ = HashCheckFile::from_json(text);
        let _ = parse_hash_hex(text.trim());
    }
}

//! Replay runner/player over the deterministic scheduler.
//!
//! Loads an external [`ReplayLog`] (full journal or suffix), validates it
//! against the simulation's already-applied journal prefix, applies canonical
//! external inputs by tick/phase, collects periodic state hashes and stops at
//! the first mismatching sampled check with an honest bounded interval.

use vitagene_core::Tick;
use vitagene_genome::{Genome, ISA_VERSION};
use vitagene_protocol::dto::GenomeV1;
use vitagene_protocol::sim_v2::{ExternalConservationDeltaV1, InterventionKindV1};
use vitagene_protocol::{ManifestV1, WorldId, WorldSnapshotV2};
use vitagene_replay::{
    CompatibilityReport, DEFAULT_HASH_CHECK_INTERVAL_TICKS, DeterminismProfile, HashCheckCadence,
    HashCheckComparisonReport, HashCheckFile, InputRecord, ReplayCompatibility, ReplayError,
    ReplayLog, ReplayMode, ReplayReport, ReplayReportContext, StateHashCheck,
    compare_hash_check_files, compare_hash_check_sequences,
};

use crate::config::SimConfig;
use crate::error::SimError;
use crate::intervention::{INTERVENTION_JOURNAL_MAGIC, encode_journal_payload};
use crate::sim::Simulation;

/// Fixed world id used only for internal rollback snapshots.
const REPLAY_BACKUP_WORLD_ID: WorldId = WorldId::from_bytes(*b"vitagene-rplaybk");
/// A fixed identity makes the configuration digest independent of the host.
const GENESIS_WORLD_ID: WorldId = WorldId::from_bytes(*b"vitagene-genesis");
const GENESIS_BINDING_DOMAIN: &[u8] = b"vitagene-replay-genesis-v1";
/// Journal payload magic for applied-intervention records.
const REPLAY_INTERVENTION_MAGIC: &[u8; 8] = INTERVENTION_JOURNAL_MAGIC;

impl Simulation {
    /// The original single-founder record only identifies a local genome slot.
    /// The append-only store retains the first founder even after extinction.
    /// Later roster formats already cover all other slots and explicit positions.
    pub(crate) fn bind_replay_genesis(&mut self) -> Result<(), SimError> {
        let Some(record) = self.replay.record_at(0) else {
            return Ok(());
        };
        if record.seq != 0 || record.kind != vitagene_replay::ExternalInputKind::ScenarioChange {
            return Ok(());
        }
        let Some((first, _)) = self.genomes.iter().next() else {
            return Ok(());
        };
        let founder = self
            .genomes
            .get_digest(first)
            .ok_or(SimError::MissingGenome(first))?;
        let config = ruleset_hash_for_config(&self.config, GENESIS_WORLD_ID)?;
        let mut hasher = blake3::Hasher::new();
        hasher.update(GENESIS_BINDING_DOMAIN);
        hasher.update(&config);
        hasher.update(&founder);
        hasher.update(&self.genesis_digest());
        self.replay
            .set_genesis_binding_v1(Some(*hasher.finalize().as_bytes()));
        Ok(())
    }
}

/// Deterministic ruleset/config hash matching `world_config.ruleset_hash`.
pub fn ruleset_hash_for_config(
    config: &SimConfig,
    world_id: WorldId,
) -> Result<[u8; 32], SimError> {
    let dto = crate::snapshot_v2::world_config_to_v2(config, world_id)?;
    Ok(*dto.ruleset_hash.as_bytes())
}

/// Current runtime compatibility descriptor for a simulation config under a
/// specific world identity (matching checkpoint/journal world id).
pub fn runtime_replay_compatibility(
    engine_build_id: impl Into<String>,
    config: &SimConfig,
    world_id: WorldId,
) -> Result<ReplayCompatibility, SimError> {
    Ok(ReplayCompatibility {
        engine_build_id: engine_build_id.into(),
        ruleset_hash: ruleset_hash_for_config(config, world_id)?,
        isa_version: u32::from(ISA_VERSION),
        determinism_profile: DeterminismProfile::ReferenceCpu,
    })
}

/// Compatibility descriptor recorded in a checkpoint manifest.
pub fn compatibility_from_manifest(
    manifest: &ManifestV1,
) -> Result<ReplayCompatibility, ReplayError> {
    Ok(ReplayCompatibility {
        engine_build_id: manifest.engine_build_id.clone(),
        ruleset_hash: *manifest.ruleset_hash.as_bytes(),
        isa_version: manifest.isa_version,
        determinism_profile: DeterminismProfile::parse(&manifest.determinism_profile)?,
    })
}

/// Compatibility descriptor recorded in a v2 snapshot world config.
pub fn compatibility_from_snapshot(
    engine_build_id: impl Into<String>,
    snapshot: &WorldSnapshotV2,
) -> Result<ReplayCompatibility, ReplayError> {
    Ok(ReplayCompatibility {
        engine_build_id: engine_build_id.into(),
        ruleset_hash: *snapshot.world_config.ruleset_hash.as_bytes(),
        isa_version: snapshot.world_config.isa_version,
        determinism_profile: DeterminismProfile::parse(&snapshot.world_config.determinism_profile)?,
    })
}

/// Expected/actual compatibility pair validated before replay starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayCompatibilityCheck {
    /// Compatibility metadata recorded by the checkpoint/journal.
    pub expected: ReplayCompatibility,
    /// Compatibility metadata of the current runtime/config.
    pub actual: ReplayCompatibility,
}

/// Options for [`run_replay`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayRunOptions {
    /// Absolute tick to replay to. Defaults to the last journal record tick,
    /// the last expected check tick, or the current tick (whichever is larger).
    pub end_tick: Option<Tick>,
    /// Sampling cadence for actual state-hash checks.
    pub hash_interval_ticks: u64,
    /// Expected periodic checks aligned by tick. Checks before the replay start
    /// tick (checkpoint prefix) are ignored and counted.
    pub expected_checks: Vec<StateHashCheck>,
    /// Expected sampling interval when loaded from a hash-check file.
    pub expected_interval_ticks: Option<u64>,
    /// Optional compatibility comparison performed before any mutation.
    pub compatibility: Option<ReplayCompatibilityCheck>,
}

impl Default for ReplayRunOptions {
    fn default() -> Self {
        Self {
            end_tick: None,
            hash_interval_ticks: DEFAULT_HASH_CHECK_INTERVAL_TICKS,
            expected_checks: Vec::new(),
            expected_interval_ticks: None,
            compatibility: None,
        }
    }
}

/// Successful replay result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayRunOutcome {
    /// Deterministic runner/verifier report.
    pub report: ReplayReport,
    /// Actual hash checks collected during replay.
    pub actual_checks: Vec<StateHashCheck>,
    /// External journal cursor advanced to the end of this replay.
    pub final_cursor: u64,
    /// Next sequence number of the simulation journal after replay.
    pub next_seq: u64,
}

/// Typed replay runner errors. Pre-flight failures never mutate the world.
#[derive(Debug, thiserror::Error)]
pub enum ReplayEngineError {
    /// Compatibility metadata mismatch (`ReplayMode::Incompatible`).
    #[error("replay compatibility is incompatible: {0:?}")]
    Compatibility(CompatibilityReport),
    /// Compatible metadata but snapshot-only determinism.
    #[error("replay is snapshot-only and cannot continue exactly: {0:?}")]
    SnapshotOnly(CompatibilityReport),
    /// A legacy journal does not establish the initial world on its own.
    #[error(
        "journal has no genesis binding; supply reference --hash-checks covering the replay interval"
    )]
    UnverifiedGenesis,
    /// Initial program or configuration differs even when the old prefix matches.
    #[error("journal genesis binding differs from the simulation founder or configuration")]
    GenesisMismatch,
    /// Journal/gap/hash-check sequence error.
    #[error(transparent)]
    Replay(#[from] ReplayError),
    /// External input kind has no canonical scheduler handler.
    #[error("unsupported replay input seq {seq} tick {tick} phase {phase} kind {kind}: {reason}")]
    UnsupportedInput {
        /// Record sequence.
        seq: u64,
        /// Record tick.
        tick: Tick,
        /// Record phase code.
        phase: u8,
        /// Record kind.
        kind: String,
        /// Static reason.
        reason: String,
    },
    /// Unknown caller-defined input kind tag.
    #[error("unknown replay input kind seq {seq} tick {tick}: {kind}")]
    UnknownInputKind {
        /// Record sequence.
        seq: u64,
        /// Record tick.
        tick: Tick,
        /// Unknown kind description.
        kind: String,
    },
    /// Corrupted or non-canonical external payload.
    #[error("invalid replay payload seq {seq} tick {tick} kind {kind}: {reason}")]
    InvalidPayload {
        /// Record sequence.
        seq: u64,
        /// Record tick.
        tick: Tick,
        /// Record kind.
        kind: String,
        /// Decode/validation failure.
        reason: String,
    },
    /// External journal prefix does not match the simulation/checkpoint prefix.
    #[error("external journal prefix mismatch at seq {seq}: {reason}")]
    InputPrefixMismatch {
        /// Sequence number at which the mismatch was detected.
        seq: u64,
        /// Description.
        reason: String,
    },
    /// External journal lacks records already applied in the checkpoint prefix.
    #[error(
        "external journal has {available_records} record(s) but the checkpoint prefix requires {required_records}"
    )]
    MissingInputPrefix {
        /// Required prefix record count.
        required_records: u64,
        /// Available external record count.
        available_records: u64,
    },
    /// Record tick does not line up with the current replay tick.
    #[error(
        "replay input seq {seq} tick {record_tick} cannot be applied at current tick {current_tick}"
    )]
    InputTickMismatch {
        /// Record sequence.
        seq: u64,
        /// Record tick.
        record_tick: Tick,
        /// Current simulation tick.
        current_tick: Tick,
    },
    /// Journal sequence/phase order violated relative to the simulation log.
    #[error("replay input order violation at seq {seq}: {reason}")]
    InputOrder {
        /// Record sequence.
        seq: u64,
        /// Description.
        reason: String,
    },
    /// Invalid runner options.
    #[error("invalid replay options: {reason}")]
    InvalidOptions {
        /// Description.
        reason: String,
    },
    /// Simulation step/construction failure.
    #[error("simulation failed at tick {tick}: {source}")]
    Simulation {
        /// Tick at failure.
        tick: Tick,
        /// Underlying simulation error.
        source: SimError,
    },
    /// Restoring the pre-replay snapshot failed after a typed error.
    #[error("failed to roll back replay state after error: {0}")]
    RollbackFailed(String),
}

impl ReplayEngineError {
    /// Stable machine-readable error code for reports.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Compatibility(_) => "incompatible",
            Self::SnapshotOnly(_) => "snapshot_only",
            Self::UnverifiedGenesis => "unverified_genesis",
            Self::GenesisMismatch => "genesis_mismatch",
            Self::Replay(error) => match error {
                ReplayError::SequenceGap { .. } => "sequence_gap",
                ReplayError::NonMonotonicSeq { .. } | ReplayError::TickRegressed { .. } => {
                    "journal_order"
                }
                ReplayError::InvalidSegmentOrder { .. } => "missing_segment",
                ReplayError::EmptySegment => "empty_segment",
                ReplayError::InvalidSnapshot { .. } => "invalid_journal",
                ReplayError::InvalidHashCheckSequence { .. } => "invalid_hash_checks",
                ReplayError::InvalidHashInterval => "invalid_hash_interval",
                _ => "replay_error",
            },
            Self::UnsupportedInput { .. } => "unsupported_input",
            Self::UnknownInputKind { .. } => "unknown_input_kind",
            Self::InvalidPayload { .. } => "invalid_payload",
            Self::InputPrefixMismatch { .. } => "input_prefix_mismatch",
            Self::MissingInputPrefix { .. } => "missing_input_prefix",
            Self::InputTickMismatch { .. } => "input_tick_mismatch",
            Self::InputOrder { .. } => "input_order",
            Self::InvalidOptions { .. } => "invalid_options",
            Self::Simulation { .. } => "simulation_error",
            Self::RollbackFailed(_) => "rollback_failed",
        }
    }

    /// Report status for this failure (`incompatible` for compatibility
    /// rejection, `error` otherwise).
    pub fn report_status(&self) -> &'static str {
        match self {
            Self::Compatibility(_) | Self::SnapshotOnly(_) | Self::GenesisMismatch => {
                "incompatible"
            }
            _ => "error",
        }
    }

    /// Compatibility report carried by compatibility failures.
    pub fn compatibility_report(&self) -> Option<&CompatibilityReport> {
        match self {
            Self::Compatibility(report) | Self::SnapshotOnly(report) => Some(report),
            _ => None,
        }
    }
}

enum ReplayInputAction {
    Genesis,
    Intervention {
        kind: InterventionKindV1,
        delta: ExternalConservationDeltaV1,
    },
}

fn validate_protocol_genome(genome: &GenomeV1) -> Result<(), String> {
    let expected_isa = u32::from(ISA_VERSION);
    if genome.isa_version != expected_isa {
        return Err(format!(
            "genome isa_version {} does not match engine isa_version {expected_isa}",
            genome.isa_version
        ));
    }
    let decoded =
        Genome::decode(&genome.genome_bytes).map_err(|error| format!("invalid VGEN: {error}"))?;
    let canonical = decoded
        .encode()
        .map_err(|error| format!("cannot re-encode VGEN: {error}"))?;
    if canonical.as_slice() != genome.genome_bytes.as_slice() {
        return Err("genome payload bytes are not canonical VGEN".to_owned());
    }
    Ok(())
}

fn decode_payload_invalid(record: &InputRecord, reason: impl Into<String>) -> ReplayEngineError {
    ReplayEngineError::InvalidPayload {
        seq: record.seq,
        tick: record.tick,
        kind: record.kind.to_string(),
        reason: reason.into(),
    }
}

fn decode_journal_record(record: &InputRecord) -> Result<ReplayInputAction, ReplayEngineError> {
    match record.kind {
        vitagene_replay::ExternalInputKind::ScenarioChange => {
            if record.seq != 0
                || record.tick != Tick::ZERO
                || record.phase != vitagene_replay::Phase::INTAKE
            {
                return Err(ReplayEngineError::UnsupportedInput {
                    seq: record.seq,
                    tick: record.tick,
                    phase: record.phase.code(),
                    kind: record.kind.to_string(),
                    reason: "only the tick-0 INTAKE genesis ScenarioChange is supported".to_owned(),
                });
            }
            Ok(ReplayInputAction::Genesis)
        }
        vitagene_replay::ExternalInputKind::EnvironmentEdit
        | vitagene_replay::ExternalInputKind::GenomeInject => {
            if record.phase != vitagene_replay::Phase::COMMIT_BARRIER {
                return Err(ReplayEngineError::UnsupportedInput {
                    seq: record.seq,
                    tick: record.tick,
                    phase: record.phase.code(),
                    kind: record.kind.to_string(),
                    reason: "intervention inputs must be recorded at COMMIT_BARRIER".to_owned(),
                });
            }
            if record.payload.len() < REPLAY_INTERVENTION_MAGIC.len() + 16 {
                return Err(decode_payload_invalid(
                    record,
                    "intervention payload is shorter than magic + external delta",
                ));
            }
            if &record.payload[..REPLAY_INTERVENTION_MAGIC.len()] != REPLAY_INTERVENTION_MAGIC {
                return Err(decode_payload_invalid(
                    record,
                    "intervention payload magic `VGV2INT1` not found",
                ));
            }
            let offset = REPLAY_INTERVENTION_MAGIC.len();
            let matter: [u8; 8] = record.payload[offset..offset + 8]
                .try_into()
                .expect("slice length checked");
            let energy: [u8; 8] = record.payload[offset + 8..offset + 16]
                .try_into()
                .expect("slice length checked");
            let delta = ExternalConservationDeltaV1::new(
                i64::from_le_bytes(matter),
                i64::from_le_bytes(energy),
            );
            let kind =
                InterventionKindV1::decode(&record.payload[offset + 16..]).map_err(|error| {
                    decode_payload_invalid(record, format!("decode intervention: {error}"))
                })?;
            kind.validate().map_err(|error| {
                decode_payload_invalid(record, format!("invalid intervention: {error}"))
            })?;
            let kind_matches = matches!(
                (&kind, record.kind),
                (
                    InterventionKindV1::InjectGenome(_)
                        | InterventionKindV1::ReplaceGenomeResetVm(_),
                    vitagene_replay::ExternalInputKind::GenomeInject,
                ) | (
                    InterventionKindV1::EditEnvironment(_),
                    vitagene_replay::ExternalInputKind::EnvironmentEdit,
                )
            );
            if !kind_matches {
                return Err(decode_payload_invalid(
                    record,
                    format!(
                        "journal kind {} does not match decoded intervention payload",
                        record.kind
                    ),
                ));
            }
            match &kind {
                InterventionKindV1::InjectGenome(params) => {
                    validate_protocol_genome(&params.genome)
                        .map_err(|reason| decode_payload_invalid(record, reason))?;
                    let matter_raw = i64::try_from(params.initial_matter_raw).map_err(|_| {
                        decode_payload_invalid(record, "initial_matter_raw out of range")
                    })?;
                    let energy_raw = i64::try_from(params.initial_energy_raw).map_err(|_| {
                        decode_payload_invalid(record, "initial_energy_raw out of range")
                    })?;
                    if delta.matter_raw != matter_raw || delta.energy_raw != energy_raw {
                        return Err(decode_payload_invalid(
                            record,
                            "stored external delta does not match inject payload",
                        ));
                    }
                }
                InterventionKindV1::ReplaceGenomeResetVm(params) => {
                    validate_protocol_genome(&params.replacement_genome)
                        .map_err(|reason| decode_payload_invalid(record, reason))?;
                    if !delta.is_zero() {
                        return Err(decode_payload_invalid(
                            record,
                            "stored external delta must be zero for replace_genome",
                        ));
                    }
                }
                InterventionKindV1::EditEnvironment(params) => {
                    if delta != params.declared_external_delta {
                        return Err(decode_payload_invalid(
                            record,
                            "stored external delta does not match edit_environment declared delta",
                        ));
                    }
                }
            }
            let canonical = encode_journal_payload(delta, &kind)
                .map_err(|error| decode_payload_invalid(record, format!("{error:?}")))?;
            if canonical != record.payload {
                return Err(decode_payload_invalid(
                    record,
                    "intervention payload is not in canonical form",
                ));
            }
            Ok(ReplayInputAction::Intervention { kind, delta })
        }
        vitagene_replay::ExternalInputKind::Command => Err(ReplayEngineError::UnsupportedInput {
            seq: record.seq,
            tick: record.tick,
            phase: record.phase.code(),
            kind: record.kind.to_string(),
            reason: "no canonical scheduler handler for command inputs".to_owned(),
        }),
        vitagene_replay::ExternalInputKind::Other(tag) => {
            Err(ReplayEngineError::UnknownInputKind {
                seq: record.seq,
                tick: record.tick,
                kind: format!("other({tag})"),
            })
        }
    }
}

fn apply_decoded_record(
    sim: &mut Simulation,
    record: &InputRecord,
    action: ReplayInputAction,
) -> Result<(), ReplayEngineError> {
    match action {
        ReplayInputAction::Genesis => {
            let existing = sim.replay_log().record_at(0).cloned();
            match existing {
                Some(existing) if existing == *record => Ok(()),
                Some(existing) => Err(ReplayEngineError::InputPrefixMismatch {
                    seq: record.seq,
                    reason: format!(
                        "genesis record differs from simulation genesis: journal tick={} phase={} payload_len={} vs simulation tick={} phase={} payload_len={}",
                        record.tick.get(),
                        record.phase.code(),
                        record.payload.len(),
                        existing.tick.get(),
                        existing.phase.code(),
                        existing.payload.len()
                    ),
                }),
                None => Err(ReplayEngineError::InputPrefixMismatch {
                    seq: record.seq,
                    reason: "simulation journal has no genesis record to match".to_owned(),
                }),
            }
        }
        ReplayInputAction::Intervention { kind, delta } => {
            if record.tick != sim.tick() {
                return Err(ReplayEngineError::InputTickMismatch {
                    seq: record.seq,
                    record_tick: record.tick,
                    current_tick: sim.tick(),
                });
            }
            let log = sim.replay_log();
            let next_seq = log.next_seq();
            if record.seq != next_seq {
                return Err(ReplayEngineError::InputOrder {
                    seq: record.seq,
                    reason: format!("simulation journal expects next seq {next_seq}"),
                });
            }
            if let Some(last_tick) = log.last_tick()
                && record.tick < last_tick
            {
                return Err(ReplayEngineError::InputOrder {
                    seq: record.seq,
                    reason: format!(
                        "record tick {} regresses below simulation journal last tick {}",
                        record.tick.get(),
                        last_tick.get()
                    ),
                });
            }
            let max = log.limits().max_bytes();
            if record.raw_size() > max {
                return Err(ReplayEngineError::Replay(ReplayError::RecordTooLarge {
                    size: record.raw_size(),
                    max,
                }));
            }
            sim.apply_intervention_for_replay(&kind, delta)
                .map_err(|error| ReplayEngineError::InvalidPayload {
                    seq: record.seq,
                    tick: record.tick,
                    kind: record.kind.to_string(),
                    reason: format!("{error:?}"),
                })?;
            sim.replay
                .append(record.clone())
                .map_err(ReplayEngineError::Replay)?;
            Ok(())
        }
    }
}

/// Applies one canonical external input record to the simulation at the
/// current committed tick, appending it to the simulation's replay journal.
///
/// Validation happens before mutation; invalid payloads/order return typed
/// errors without touching the world or journal.
pub fn apply_replay_input(
    sim: &mut Simulation,
    record: &InputRecord,
) -> Result<(), ReplayEngineError> {
    let action = decode_journal_record(record)?;
    apply_decoded_record(sim, record, action)
}

fn align_journal_cursor(sim: &Simulation, journal: &ReplayLog) -> Result<u64, ReplayEngineError> {
    let sim_log = sim.replay_log();
    let sim_total = sim_log.total_records();
    let journal_total = journal.total_records();
    if journal_total == 0 {
        return Ok(0);
    }
    let first_seq = journal
        .record_at(0)
        .expect("non-empty journal has first record")
        .seq;
    if first_seq == 0 {
        if journal_total < sim_total {
            return Err(ReplayEngineError::MissingInputPrefix {
                required_records: sim_total,
                available_records: journal_total,
            });
        }
        for position in 0..sim_total {
            let sim_record = sim_log
                .record_at(position)
                .expect("position within simulation log");
            let journal_record = journal
                .record_at(position)
                .expect("prefix validated against journal length");
            if sim_record != journal_record {
                return Err(ReplayEngineError::InputPrefixMismatch {
                    seq: sim_record.seq,
                    reason: format!(
                        "external journal record at position {position} (seq {}) differs from checkpoint/simulation prefix (seq {})",
                        journal_record.seq, sim_record.seq
                    ),
                });
            }
        }
        let sim_last = sim_log.last_seq().map_or(0, |seq| seq.saturating_add(1));
        if let Some(next) = journal.record_at(sim_total)
            && next.seq != sim_last
        {
            return Err(ReplayEngineError::Replay(ReplayError::SequenceGap {
                expected: sim_last,
                actual: next.seq,
            }));
        }
        Ok(sim_total)
    } else {
        let expected = sim_log.last_seq().map_or(0, |seq| seq.saturating_add(1));
        if first_seq == expected {
            Ok(0)
        } else if first_seq > expected {
            Err(ReplayEngineError::Replay(ReplayError::SequenceGap {
                expected,
                actual: first_seq,
            }))
        } else {
            Err(ReplayEngineError::MissingInputPrefix {
                required_records: sim_total,
                available_records: journal_total,
            })
        }
    }
}

fn validate_expected_checks(expected: &[StateHashCheck]) -> Result<(), ReplayError> {
    let mut previous: Option<u64> = None;
    for check in expected {
        let tick = check.tick.get();
        if let Some(prev) = previous
            && tick <= prev
        {
            return Err(ReplayError::InvalidHashCheckSequence {
                side: "expected",
                reason: format!("tick {tick} is not strictly greater than previous tick {prev}"),
            });
        }
        previous = Some(tick);
    }
    Ok(())
}

struct ReplayPreflight {
    start_cursor: u64,
    end_tick: Tick,
    cadence: HashCheckCadence,
    expected_checks: Vec<StateHashCheck>,
    ignored_prefix_check_count: usize,
}

fn preflight(
    sim: &Simulation,
    journal: &ReplayLog,
    options: &ReplayRunOptions,
) -> Result<ReplayPreflight, ReplayEngineError> {
    if let Some(check) = &options.compatibility {
        let report = check.expected.compare(&check.actual);
        match report.mode {
            ReplayMode::Incompatible => {
                return Err(ReplayEngineError::Compatibility(report));
            }
            ReplayMode::SnapshotOnly => {
                return Err(ReplayEngineError::SnapshotOnly(report));
            }
            ReplayMode::ExactReplay => {}
        }
    }
    let cadence = HashCheckCadence::new(options.hash_interval_ticks)?;
    if options.expected_interval_ticks == Some(0) {
        return Err(ReplayEngineError::Replay(ReplayError::InvalidHashInterval));
    }
    validate_expected_checks(&options.expected_checks)?;
    let start_cursor = align_journal_cursor(sim, journal)?;
    let start_tick = sim.tick();
    let journal_last_tick = journal.records().map(|record| record.tick).max();
    let expected_last_tick = options.expected_checks.last().map(|check| check.tick);
    let default_end = journal_last_tick
        .into_iter()
        .chain(expected_last_tick)
        .chain(std::iter::once(start_tick))
        .max()
        .unwrap_or(start_tick);
    let end_tick = options.end_tick.unwrap_or(default_end);
    if end_tick < start_tick {
        return Err(ReplayEngineError::InvalidOptions {
            reason: format!(
                "end tick {} is before replay start tick {}",
                end_tick.get(),
                start_tick.get()
            ),
        });
    }
    let sim_last_seq = sim
        .replay_log()
        .last_seq()
        .map_or(0, |seq| seq.saturating_add(1));
    let mut previous_tick_phase: Option<(Tick, u8)> = None;
    let mut working = journal.clone();
    working.set_cursor(start_cursor)?;
    let mut expected_seq = sim_last_seq;
    while let Some(record) = working.next_record().cloned() {
        if record.tick > end_tick {
            break;
        }
        if record.tick < start_tick {
            return Err(ReplayEngineError::InputTickMismatch {
                seq: record.seq,
                record_tick: record.tick,
                current_tick: start_tick,
            });
        }
        if record.seq != expected_seq {
            return Err(ReplayEngineError::InputOrder {
                seq: record.seq,
                reason: format!("expected consecutive sequence {expected_seq}"),
            });
        }
        if let Some((prev_tick, prev_phase)) = previous_tick_phase
            && record.tick == prev_tick
            && record.phase.code() < prev_phase
        {
            return Err(ReplayEngineError::InputOrder {
                seq: record.seq,
                reason: format!(
                    "phase {} regresses within tick {} (previous phase {})",
                    record.phase.code(),
                    record.tick.get(),
                    prev_phase
                ),
            });
        }
        let _ = decode_journal_record(&record)?;
        previous_tick_phase = Some((record.tick, record.phase.code()));
        expected_seq = expected_seq.saturating_add(1);
        working.advance_cursor();
    }
    let expected_checks: Vec<StateHashCheck> = options
        .expected_checks
        .iter()
        .filter(|check| check.tick >= start_tick)
        .copied()
        .collect();
    let ignored_prefix_check_count = options.expected_checks.len() - expected_checks.len();
    if let Some(expected) = journal.genesis_binding_v1() {
        if sim.replay_log().genesis_binding_v1() != Some(expected) {
            return Err(ReplayEngineError::GenesisMismatch);
        }
    } else if journal.record_at(0).is_some_and(|record| record.seq == 0)
        && !expected_checks
            .iter()
            .any(|check| check.tick <= end_tick && cadence.is_due(check.tick))
    {
        return Err(ReplayEngineError::UnverifiedGenesis);
    }
    Ok(ReplayPreflight {
        start_cursor,
        end_tick,
        cadence,
        expected_checks,
        ignored_prefix_check_count,
    })
}

fn compare_checks(
    expected: &[StateHashCheck],
    actual: &[StateHashCheck],
    expected_interval_ticks: Option<u64>,
    actual_interval_ticks: u64,
) -> Result<HashCheckComparisonReport, ReplayError> {
    if let Some(interval) = expected_interval_ticks {
        let expected_file = HashCheckFile::new(interval, expected);
        let actual_file = HashCheckFile::new(actual_interval_ticks, actual);
        compare_hash_check_files(&expected_file, &actual_file)
    } else {
        compare_hash_check_sequences(expected, actual)
    }
}

fn run_after_backup(
    sim: &mut Simulation,
    journal: &ReplayLog,
    options: &ReplayRunOptions,
    preflight: ReplayPreflight,
) -> Result<ReplayRunOutcome, ReplayEngineError> {
    let start_tick = sim.tick();
    let mut working = journal.clone();
    working.set_cursor(preflight.start_cursor)?;
    let mut applied_input_count = 0u64;
    let mut actual_checks: Vec<StateHashCheck> = Vec::new();
    loop {
        let current_tick = sim.tick();
        while let Some(next) = working.next_record().cloned() {
            if next.tick < current_tick {
                return Err(ReplayEngineError::InputTickMismatch {
                    seq: next.seq,
                    record_tick: next.tick,
                    current_tick,
                });
            }
            if next.tick > current_tick {
                break;
            }
            let action = decode_journal_record(&next)?;
            apply_decoded_record(sim, &next, action)?;
            working.advance_cursor();
            applied_input_count = applied_input_count.saturating_add(1);
        }
        if preflight.cadence.is_due(current_tick) {
            actual_checks.push(StateHashCheck::new(current_tick, sim.state_hash()));
        }
        let has_expected_at_tick = preflight
            .expected_checks
            .binary_search_by_key(&current_tick.get(), |check| check.tick.get())
            .is_ok();
        let verify =
            !preflight.expected_checks.is_empty() || options.expected_interval_ticks.is_some();
        if verify && (preflight.cadence.is_due(current_tick) || has_expected_at_tick) {
            let partial = compare_checks(
                &preflight.expected_checks,
                &actual_checks,
                options.expected_interval_ticks,
                preflight.cadence.interval_ticks(),
            )?;
            let mismatch_at_or_before = partial
                .first_mismatching_check
                .as_ref()
                .is_some_and(|mismatch| mismatch.tick <= current_tick.get());
            if mismatch_at_or_before {
                break;
            }
        }
        if current_tick >= preflight.end_tick {
            break;
        }
        sim.step().map_err(|source| ReplayEngineError::Simulation {
            tick: current_tick,
            source,
        })?;
    }
    let end_tick = sim.tick();
    let replayed_ticks = end_tick.get().saturating_sub(start_tick.get());
    let final_hash = sim.state_hash();
    let final_cursor = working.cursor();
    let next_seq = sim.replay_log().next_seq();
    let verify = !preflight.expected_checks.is_empty() || options.expected_interval_ticks.is_some();
    let compatibility_report = options
        .compatibility
        .as_ref()
        .map(|check| check.expected.compare(&check.actual));
    let context = ReplayReportContext {
        start_tick,
        end_tick,
        replayed_ticks,
        applied_input_count,
        start_cursor: preflight.start_cursor,
        final_cursor,
        journal_total_records: journal.total_records(),
        next_seq,
        ignored_prefix_check_count: preflight.ignored_prefix_check_count,
        final_state_hash: final_hash,
        actual_checks: actual_checks.clone(),
        compatibility: compatibility_report,
    };
    let report = if verify {
        let comparison = compare_checks(
            &preflight.expected_checks,
            &actual_checks,
            options.expected_interval_ticks,
            preflight.cadence.interval_ticks(),
        )?;
        ReplayReport::from_comparison(comparison, context)
    } else {
        ReplayReport::without_expected_checks(context)
    };
    Ok(ReplayRunOutcome {
        report,
        actual_checks,
        final_cursor,
        next_seq,
    })
}

/// Runs the replay player against `sim`.
///
/// All validation (compatibility, journal prefix/gaps, payload decoding and
/// hash-check sequence) happens before the first step; any typed error after
/// mutation restores the pre-replay snapshot, leaving the world unchanged.
pub fn run_replay(
    sim: &mut Simulation,
    journal: &ReplayLog,
    options: ReplayRunOptions,
) -> Result<ReplayRunOutcome, ReplayEngineError> {
    let preflight = preflight(sim, journal, &options)?;
    let backup = sim
        .to_snapshot_v2_complete(REPLAY_BACKUP_WORLD_ID)
        .map_err(|source| ReplayEngineError::Simulation {
            tick: sim.tick(),
            source,
        })?;
    match run_after_backup(sim, journal, &options, preflight) {
        Ok(outcome) => Ok(outcome),
        Err(error) => match Simulation::from_snapshot_v2(&backup) {
            Ok(mut restored) => {
                restored.runtime = sim.execution_runtime();
                *sim = restored;
                Err(error)
            }
            Err(restore_error) => Err(ReplayEngineError::RollbackFailed(format!(
                "{error}; rollback restore failed: {restore_error}"
            ))),
        },
    }
}

/// Validates a compatibility pair, returning the comparison report on exact
/// replay and typed errors for `Incompatible`/`SnapshotOnly`.
pub fn validate_replay_compatibility(
    expected: &ReplayCompatibility,
    actual: &ReplayCompatibility,
) -> Result<CompatibilityReport, ReplayEngineError> {
    let report = expected.compare(actual);
    match report.mode {
        ReplayMode::ExactReplay => Ok(report),
        ReplayMode::SnapshotOnly => Err(ReplayEngineError::SnapshotOnly(report)),
        ReplayMode::Incompatible => Err(ReplayEngineError::Compatibility(report)),
    }
}

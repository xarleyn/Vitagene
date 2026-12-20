//! Replay runner/player tests: genesis journal, mid-checkpoint replay,
//! checkpoint continuation, gap/payload/compatibility typed errors and
//! first-mismatch interval reporting.

use tempfile::TempDir;
use vitagene_persistence::{CommitRequest, WorldRepository};
use vitagene_protocol::dto::GenomeV1;
use vitagene_protocol::sim_v2::{
    EditEnvironmentProposalV1, EnvironmentOperationV1, ExternalConservationDeltaV1,
    InjectGenomeProposalV1, InterventionKindV1, SelectionOriginV1, SpawnPlacementV1,
};
use vitagene_protocol::{BranchId, WorldId};
use vitagene_replay::{
    DeterminismProfile, ExternalInputKind, HASH_CHECK_HONESTY_CAVEAT, HashCheckCadence,
    InputRecord, Phase, ReplayCompatibility, ReplayError, ReplayLog, StateHashCheck,
};

use crate::SimError;
use crate::config::SimConfig;
use crate::host::G0_PHOTOTROPH_ASM;
use crate::replay::{
    ReplayCompatibilityCheck, ReplayEngineError, ReplayRunOptions, ruleset_hash_for_config,
    run_replay, runtime_replay_compatibility,
};
use crate::sim::Simulation;

const WORLD: WorldId = WorldId::from_bytes(*b"vitagene-rplaybk");
const BRANCH: BranchId = BranchId::from_bytes(*b"replay-test-0001");

fn small_config() -> SimConfig {
    SimConfig {
        initial_cells: 4,
        max_cells: 32,
        seed: 42,
        ..SimConfig::default()
    }
}

fn genome_v1(asm: &str) -> GenomeV1 {
    let genome = vitagene_genome::assemble(asm).unwrap();
    let bytes = genome.encode().unwrap();
    GenomeV1::new(u32::from(vitagene_genome::ISA_VERSION), bytes)
}

fn inject_kind() -> InterventionKindV1 {
    InterventionKindV1::InjectGenome(InjectGenomeProposalV1 {
        genome: genome_v1(G0_PHOTOTROPH_ASM),
        placement: SpawnPlacementV1 {
            x_q16_16: 5 * 65_536,
            y_q16_16: 6 * 65_536,
            orientation_q16_16: 0,
        },
        initial_matter_raw: 4096,
        initial_energy_raw: 65_536,
        selection_origin: SelectionOriginV1::UserDirected,
    })
}

fn edit_kind(light_q16: i32) -> InterventionKindV1 {
    InterventionKindV1::EditEnvironment(EditEnvironmentProposalV1 {
        operations: vec![EnvironmentOperationV1::SetLightChunk {
            field_id: 1,
            layer: 0,
            chunk_x: 0,
            chunk_y: 0,
            target_q16_16: light_q16,
        }],
        declared_external_delta: ExternalConservationDeltaV1::default(),
        audit_label: "replay-test".to_owned(),
        selection_origin: SelectionOriginV1::UserDirected,
    })
}

fn new_sim() -> Simulation {
    Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap()
}

fn run_continuous(
    mut sim: Simulation,
    actions: &[(u64, InterventionKindV1)],
    end_tick: u64,
    interval: u64,
) -> (Simulation, Vec<StateHashCheck>) {
    let cadence = HashCheckCadence::new(interval).unwrap();
    let mut checks = Vec::new();
    loop {
        let current = sim.tick().get();
        for (tick, kind) in actions {
            if *tick == current {
                sim.apply_intervention(kind).unwrap();
            }
        }
        if cadence.is_due(sim.tick()) {
            checks.push(StateHashCheck::new(sim.tick(), sim.state_hash()));
        }
        if current >= end_tick {
            break;
        }
        sim.step().unwrap();
    }
    (sim, checks)
}

fn snapshot_log_with_record_edit(
    journal: &ReplayLog,
    position: u64,
    edit: impl FnOnce(&mut InputRecord),
) -> ReplayLog {
    let mut snapshot = journal.snapshot();
    let mut records: Vec<InputRecord> = snapshot
        .sealed_segments
        .iter()
        .flat_map(|segment| segment.records().iter().cloned())
        .chain(snapshot.active_records.iter().cloned())
        .collect();
    edit(&mut records[position as usize]);
    snapshot.sealed_segments.clear();
    snapshot.active_records = records;
    snapshot.cursor = 0;
    ReplayLog::restore(&snapshot).unwrap()
}

#[test]
fn ecology_v3_journal_and_checkpoint_reproduce_the_division_tick() {
    use crate::Ruleset;
    let mut config = small_config();
    config.set_ruleset_profile(Ruleset::EcologyV3);
    let build = || Simulation::from_asm(config.clone(), G0_PHOTOTROPH_ASM).unwrap();
    assert_ne!(build().state_hash(), new_sim().state_hash());
    assert_eq!(Ruleset::EcologyV3.maintenance_at(256, 2520), 512);
    let (mut continuous, checks) = run_continuous(build(), &[], 120, 4);
    assert_eq!(continuous.counters().births, 4);
    let mut replay = build();
    let result = run_replay(
        &mut replay,
        continuous.replay_log(),
        ReplayRunOptions {
            end_tick: Some(vitagene_core::Tick(120)),
            hash_interval_ticks: 4,
            expected_checks: checks.clone(),
            expected_interval_ticks: Some(4),
            compatibility: None,
        },
    )
    .unwrap();
    assert_eq!(result.actual_checks, checks);
    assert_eq!(replay.state_hash(), continuous.state_hash());
    let mut prior = build();
    prior.run_ticks(103).unwrap();
    let mut snapshot = prior.to_snapshot_v2_complete(WORLD).unwrap();
    assert_eq!(snapshot.world_config.ruleset_version, 3);
    assert_eq!(snapshot.physics.solver_version, 2);
    assert_eq!(snapshot.world_config.physics.solver_version, 2);
    assert_eq!(
        snapshot.world_config.morphogenesis.physics.solver_version,
        2
    );
    let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.config().ruleset, Ruleset::EcologyV3);
    restored.run_ticks(17).unwrap();
    for _ in 0..8 {
        assert_eq!(restored.state_hash(), continuous.state_hash());
        assert_eq!(restored.counters(), continuous.counters());
        assert_eq!(
            restored.replay_log().snapshot(),
            continuous.replay_log().snapshot()
        );
        assert!(restored.audit().balanced);
        assert!(
            restored.to_snapshot_v2_complete(WORLD).unwrap()
                == continuous.to_snapshot_v2_complete(WORLD).unwrap()
        );
        restored.step().unwrap();
        continuous.step().unwrap();
    }
    snapshot.world_config.ruleset_version = 4;
    assert!(Simulation::from_snapshot_v2(&snapshot).is_err());
}

#[test]
fn solver_version_binds_genesis_and_state_and_must_match_each_snapshot_section() {
    let mut config = small_config();
    let mut legacy = Simulation::from_asm(config.clone(), G0_PHOTOTROPH_ASM).unwrap();
    config.physics.solver_version = 2;
    let mut current = Simulation::from_asm(config, G0_PHOTOTROPH_ASM).unwrap();
    assert_ne!(legacy.state_hash(), current.state_hash());
    assert_ne!(
        legacy.replay_log().genesis_binding_v1(),
        current.replay_log().genesis_binding_v1()
    );
    for sim in [&mut current, &mut legacy] {
        sim.run_ticks(3).unwrap();
        let snapshot = sim.to_snapshot_v2_complete(WORLD).unwrap();
        let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
        let version = sim.config().physics.solver_version;
        assert_eq!(version, restored.config().physics.solver_version);
        for section in 0..3 {
            let mut invalid = snapshot.clone();
            match section {
                0 => invalid.physics.solver_version = 3 - version,
                1 => invalid.world_config.physics.solver_version = 3 - version,
                _ => invalid.world_config.morphogenesis.physics.solver_version = 3 - version,
            }
            assert!(
                matches!(Simulation::from_snapshot_v2(&invalid), Err(SimError::Snapshot(message)) if message.contains("solver"))
            );
        }
        let mut unknown = snapshot.clone();
        unknown.world_config.physics.solver_version = 3;
        unknown.world_config.morphogenesis.physics.solver_version = 3;
        unknown.physics.solver_version = 3;
        assert!(Simulation::from_snapshot_v2(&unknown).is_err());
        sim.run_ticks(4).unwrap();
        restored.run_ticks(4).unwrap();
        assert!(
            sim.to_snapshot_v2_complete(WORLD).unwrap()
                == restored.to_snapshot_v2_complete(WORLD).unwrap()
        );
    }
}

#[test]
fn genesis_journal_replay_matches_original_hash_checks_and_state() {
    let actions = vec![(4, inject_kind()), (8, edit_kind(32_768))];
    let (continuous, checks) = run_continuous(new_sim(), &actions, 12, 4);
    let journal = continuous.replay_log().clone();
    assert!(checks.len() == 3);

    let mut replay = new_sim();
    let outcome = run_replay(
        &mut replay,
        &journal,
        ReplayRunOptions {
            end_tick: Some(vitagene_core::Tick(12)),
            hash_interval_ticks: 4,
            expected_checks: checks.clone(),
            expected_interval_ticks: Some(4),
            compatibility: None,
        },
    )
    .unwrap();
    assert_eq!(outcome.report.status, "compatible");
    assert!(outcome.report.compatible);
    assert_eq!(outcome.report.applied_input_count, 2);
    assert_eq!(outcome.report.start_cursor, 1);
    assert_eq!(outcome.report.final_cursor, 3);
    assert_eq!(outcome.actual_checks, checks);
    assert_eq!(replay.tick().get(), 12);
    assert_eq!(replay.state_hash(), continuous.state_hash());
    assert_eq!(
        replay.replay_log().snapshot(),
        continuous.replay_log().snapshot()
    );
}

#[test]
fn mid_checkpoint_and_suffix_journal_replay_match_original_and_continue() {
    let actions = vec![
        (4, inject_kind()),
        (8, edit_kind(32_768)),
        (12, inject_kind()),
    ];
    let (continuous, checks) = run_continuous(new_sim(), &actions, 16, 4);
    let full_journal = continuous.replay_log().clone();
    assert_eq!(checks.len(), 4);

    let (sim_at_8, _) = run_continuous(new_sim(), &actions[..2], 8, 4);
    let snapshot_8 = sim_at_8.to_snapshot_v2(WORLD).unwrap();

    // Mid-checkpoint replay with the full journal applies only the suffix.
    let mut restored = Simulation::from_snapshot_v2(&snapshot_8).unwrap();
    let outcome = run_replay(
        &mut restored,
        &full_journal,
        ReplayRunOptions {
            end_tick: Some(vitagene_core::Tick(16)),
            hash_interval_ticks: 4,
            expected_checks: checks.clone(),
            expected_interval_ticks: Some(4),
            compatibility: None,
        },
    )
    .unwrap();
    assert!(outcome.report.compatible, "{:?}", outcome.report);
    assert_eq!(outcome.report.start_tick, 8);
    assert_eq!(outcome.report.end_tick, 16);
    assert_eq!(outcome.report.ignored_prefix_check_count, 1);
    assert_eq!(outcome.report.applied_input_count, 1);
    assert_eq!(outcome.actual_checks, checks[1..].to_vec());
    assert_eq!(restored.state_hash(), continuous.state_hash());
    assert_eq!(
        restored.replay_log().snapshot(),
        continuous.replay_log().snapshot()
    );

    // Suffix-only journal starting at the checkpoint's next sequence.
    let record = full_journal.record_at(3).unwrap().clone();
    assert_eq!(record.seq, 3);
    let mut suffix = ReplayLog::with_default_limits();
    suffix.append(record).unwrap();
    let mut from_suffix = Simulation::from_snapshot_v2(&snapshot_8).unwrap();
    let outcome = run_replay(
        &mut from_suffix,
        &suffix,
        ReplayRunOptions {
            end_tick: Some(vitagene_core::Tick(16)),
            hash_interval_ticks: 4,
            expected_checks: checks[1..].to_vec(),
            expected_interval_ticks: Some(4),
            compatibility: None,
        },
    )
    .unwrap();
    assert!(outcome.report.compatible, "{:?}", outcome.report);
    assert_eq!(outcome.actual_checks, checks[1..].to_vec());
    assert_eq!(outcome.report.start_cursor, 0);
    assert_eq!(outcome.report.final_cursor, 1);
    assert_eq!(outcome.report.applied_input_count, 1);
    assert_eq!(from_suffix.state_hash(), continuous.state_hash());
}

#[test]
fn checkpoint_replay_checkpoint_continue_matches_continuous() {
    let actions = vec![
        (4, inject_kind()),
        (8, edit_kind(32_768)),
        (12, inject_kind()),
    ];
    let (continuous, checks) = run_continuous(new_sim(), &actions, 16, 4);
    let full_journal = continuous.replay_log().clone();

    // replay genesis -> tick 8
    let mut first = new_sim();
    let outcome = run_replay(
        &mut first,
        &full_journal,
        ReplayRunOptions {
            end_tick: Some(vitagene_core::Tick(8)),
            hash_interval_ticks: 4,
            expected_checks: checks[..2].to_vec(),
            expected_interval_ticks: Some(4),
            compatibility: None,
        },
    )
    .unwrap();
    assert!(outcome.report.compatible, "{:?}", outcome.report);
    assert_eq!(first.state_hash(), checks[1].hash);

    // Persist that mid checkpoint and load it back through persistence.
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let snapshot_8 = first.to_snapshot_v2(WORLD).unwrap();
    let checkpoint_id = repo
        .commit_snapshot_v2(
            &snapshot_8,
            CommitRequest::manual(BRANCH, None, "vitagene-scheduler-v2-snapshot")
                .with_branch_name("replay-test"),
        )
        .unwrap();
    let loaded = repo.load_checkpoint_v2_detailed(checkpoint_id).unwrap();
    let mut second = Simulation::from_snapshot_v2(&loaded.snapshot).unwrap();
    assert_eq!(second.state_hash(), first.state_hash());

    // continue from checkpoint -> tick 16
    let outcome = run_replay(
        &mut second,
        &full_journal,
        ReplayRunOptions {
            end_tick: Some(vitagene_core::Tick(16)),
            hash_interval_ticks: 4,
            expected_checks: checks.clone(),
            expected_interval_ticks: Some(4),
            compatibility: None,
        },
    )
    .unwrap();
    assert!(outcome.report.compatible, "{:?}", outcome.report);
    assert_eq!(outcome.actual_checks, checks[1..].to_vec());
    assert_eq!(second.state_hash(), continuous.state_hash());
    assert_eq!(
        second.replay_log().snapshot(),
        continuous.replay_log().snapshot()
    );
}

#[test]
fn replay_diagnoses_payload_gaps_unknown_kinds_and_never_mutates_on_error() {
    let actions = vec![(4, inject_kind())];
    let (continuous, _) = run_continuous(new_sim(), &actions, 8, 4);
    let journal = continuous.replay_log().clone();

    let check_unchanged =
        |sim: &Simulation,
         expected_hash: [u8; 32],
         expected_snapshot: &vitagene_replay::ReplayLogSnapshot| {
            assert_eq!(sim.tick().get(), 0);
            assert_eq!(sim.state_hash(), expected_hash);
            assert_eq!(&sim.replay_log().snapshot(), expected_snapshot);
        };
    let mut sim = new_sim();
    let hash_before = sim.state_hash();
    let log_before = sim.replay_log().snapshot();

    // Corrupted payload bytes.
    let corrupted = snapshot_log_with_record_edit(&journal, 1, |record| {
        record.payload.truncate(record.payload.len() - 3);
    });
    let error = run_replay(
        &mut sim,
        &corrupted,
        ReplayRunOptions {
            end_tick: Some(vitagene_core::Tick(8)),
            ..ReplayRunOptions::default()
        },
    )
    .unwrap_err();
    assert!(
        matches!(error, ReplayEngineError::InvalidPayload { seq: 1, .. }),
        "{error}"
    );
    assert_eq!(error.code(), "invalid_payload");
    check_unchanged(&sim, hash_before, &log_before);

    // Unknown caller-defined kind.
    let unknown = snapshot_log_with_record_edit(&journal, 1, |record| {
        record.kind = ExternalInputKind::Other(77);
    });
    let error = run_replay(&mut sim, &unknown, ReplayRunOptions::default()).unwrap_err();
    assert!(matches!(
        error,
        ReplayEngineError::UnknownInputKind { seq: 1, .. }
    ));
    check_unchanged(&sim, hash_before, &log_before);

    // Known but unsupported command kind.
    let command = snapshot_log_with_record_edit(&journal, 1, |record| {
        record.kind = ExternalInputKind::Command;
    });
    let error = run_replay(&mut sim, &command, ReplayRunOptions::default()).unwrap_err();
    assert!(matches!(
        error,
        ReplayEngineError::UnsupportedInput { seq: 1, .. }
    ));
    check_unchanged(&sim, hash_before, &log_before);

    // Sequence gap against the simulation's next expected sequence.
    let mut gapped = ReplayLog::with_default_limits();
    gapped
        .append(InputRecord::new(
            5,
            vitagene_core::Tick(4),
            Phase::COMMIT_BARRIER,
            ExternalInputKind::GenomeInject,
            journal.record_at(1).unwrap().payload.clone(),
        ))
        .unwrap();
    let error = run_replay(&mut sim, &gapped, ReplayRunOptions::default()).unwrap_err();
    assert!(matches!(
        error,
        ReplayEngineError::Replay(ReplayError::SequenceGap {
            expected: 1,
            actual: 5
        })
    ));
    check_unchanged(&sim, hash_before, &log_before);

    // Genesis prefix mismatch.
    let bad_genesis = snapshot_log_with_record_edit(&journal, 0, |record| {
        record.payload[0] ^= 0xff;
    });
    let error = run_replay(
        &mut sim,
        &bad_genesis,
        ReplayRunOptions {
            compatibility: None,
            ..ReplayRunOptions::default()
        },
    )
    .unwrap_err();
    assert!(matches!(
        error,
        ReplayEngineError::InputPrefixMismatch { seq: 0, .. }
    ));
    check_unchanged(&sim, hash_before, &log_before);
}

#[test]
fn genesis_binding_detects_config_mismatch_before_the_legacy_hash_changes() {
    let source = new_sim();
    let journal = source.replay_log();
    let mut config = small_config();
    config.metabolism.max_energy_raw = config.metabolism.start_energy_raw;
    let mut other = Simulation::from_asm(config, G0_PHOTOTROPH_ASM).unwrap();
    assert_eq!(source.state_hash(), other.state_hash());
    assert_ne!(
        journal.genesis_binding_v1(),
        other.replay_log().genesis_binding_v1()
    );
    let before = other.state_root_v2(WORLD).unwrap();
    let error = run_replay(&mut other, journal, ReplayRunOptions::default()).unwrap_err();
    assert!(matches!(error, ReplayEngineError::GenesisMismatch));
    assert_eq!(other.state_root_v2(WORLD).unwrap().root(), before.root());
    other.run_ticks(12).unwrap();
    let snapshot = other.to_snapshot_v2_complete(WORLD).unwrap();
    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(
        restored.replay_log().genesis_binding_v1(),
        other.replay_log().genesis_binding_v1()
    );
}

#[test]
fn disk_checkpoint_rebinds_an_extinct_founder_before_replay() {
    let mut config = small_config();
    config.ruleset = crate::Ruleset::Legacy;
    config.initial_cells = 1;
    config.cell.initial_energy_raw = 1;
    let mut source = Simulation::from_asm(config.clone(), G0_PHOTOTROPH_ASM).unwrap();
    let foreign = Simulation::from_asm(config, "GENE Idle\n    HALT\nEND\n").unwrap();
    // Both founders occupied slot 1. The legacy binary prefix alone cannot
    // distinguish the programs and no living cell remains at checkpoint time.
    assert_eq!(
        source.replay_log().snapshot(),
        foreign.replay_log().snapshot()
    );
    assert_ne!(
        source.replay_log().genesis_binding_v1(),
        foreign.replay_log().genesis_binding_v1()
    );
    source.run_ticks(3).unwrap();
    assert!(source.cells().is_empty());
    let dir = TempDir::new().unwrap();
    let id = {
        let repo = WorldRepository::open(dir.path()).unwrap();
        let snapshot = source.to_snapshot_v2_complete(WORLD).unwrap();
        repo.commit_snapshot_v2(
            &snapshot,
            CommitRequest::manual(BRANCH, None, "vitagene-scheduler-v2-snapshot")
                .with_branch_name("extinct-founder"),
        )
        .unwrap()
    };
    // Reopen the repository. No external journal or genesis replay is needed.
    let mut restored = {
        let repo = WorldRepository::open(dir.path()).unwrap();
        let loaded = repo.load_checkpoint_v2_detailed(id).unwrap();
        Simulation::from_snapshot_v2(&loaded.snapshot).unwrap()
    };
    let before = source.state_root_v2(WORLD).unwrap();
    assert_eq!(restored.state_root_v2(WORLD).unwrap().root(), before.root());
    assert_eq!(restored.replay_log(), source.replay_log());

    let binary = ReplayLog::restore(&source.replay_log().snapshot()).unwrap();
    assert!(binary.genesis_binding_v1().is_none());
    source.run_ticks(1).unwrap();
    let verified = ReplayRunOptions {
        end_tick: Some(source.tick()),
        hash_interval_ticks: 4,
        expected_checks: vec![StateHashCheck::new(source.tick(), source.state_hash())],
        ..ReplayRunOptions::default()
    };
    // Even a valid reference hash cannot excuse an explicit wrong binding.
    assert!(matches!(
        run_replay(&mut restored, foreign.replay_log(), verified.clone()),
        Err(ReplayEngineError::GenesisMismatch)
    ));
    assert_eq!(restored.state_root_v2(WORLD).unwrap().root(), before.root());
    // Older unbound logs require a check actually covered by this run.
    let mut uncovered = verified.clone();
    uncovered.expected_checks[0].tick = vitagene_core::Tick(8);
    assert!(matches!(
        run_replay(&mut restored, &binary, uncovered),
        Err(ReplayEngineError::UnverifiedGenesis)
    ));
    assert_eq!(restored.state_root_v2(WORLD).unwrap().root(), before.root());
    let outcome = run_replay(&mut restored, &binary, verified).unwrap();
    assert!(outcome.report.compatible);
    assert_eq!(restored.replay_log(), source.replay_log());
    assert_eq!(
        restored.state_root_v2(WORLD).unwrap().root(),
        source.state_root_v2(WORLD).unwrap().root()
    );
}

#[test]
fn semantic_apply_error_rolls_back_world_to_pre_replay_state() {
    let mut sim = new_sim();
    sim.run_ticks(20).unwrap();
    sim.set_workers(2).unwrap();
    let mut journal = sim.replay_log().clone();
    let bad_edit = InterventionKindV1::EditEnvironment(EditEnvironmentProposalV1 {
        operations: vec![EnvironmentOperationV1::SetLightChunk {
            field_id: 1,
            layer: 0,
            chunk_x: 999,
            chunk_y: 999,
            target_q16_16: 0,
        }],
        declared_external_delta: ExternalConservationDeltaV1::default(),
        audit_label: "out-of-bounds".to_owned(),
        selection_origin: SelectionOriginV1::UserDirected,
    });
    let mut payload = b"VGV2INT1".to_vec();
    payload.extend_from_slice(&0i64.to_le_bytes());
    payload.extend_from_slice(&0i64.to_le_bytes());
    payload.extend_from_slice(&bad_edit.encode().unwrap());
    journal
        .append(InputRecord::new(
            1,
            vitagene_core::Tick(21),
            Phase::COMMIT_BARRIER,
            ExternalInputKind::EnvironmentEdit,
            payload,
        ))
        .unwrap();

    let hash_before = sim.state_hash();
    let root_before = sim.state_root_v2(WORLD).unwrap();
    let log_before = sim.replay_log().snapshot();
    let error = run_replay(
        &mut sim,
        &journal,
        ReplayRunOptions {
            end_tick: Some(vitagene_core::Tick(22)),
            ..ReplayRunOptions::default()
        },
    )
    .unwrap_err();
    assert!(
        matches!(error, ReplayEngineError::InvalidPayload { seq: 1, .. }),
        "{error}"
    );
    assert_eq!(sim.tick().get(), 20);
    assert_eq!(sim.execution_runtime().workers, 2);
    assert_eq!(sim.state_root_v2(WORLD).unwrap().root(), root_before.root());
    assert_eq!(sim.state_hash(), hash_before);
    assert_eq!(sim.replay_log().snapshot(), log_before);
}

#[test]
fn replay_compatibility_incompatible_and_snapshot_only_are_typed_without_mutation() {
    let (continuous, _) = run_continuous(new_sim(), &[(4, inject_kind())], 8, 4);
    let journal = continuous.replay_log().clone();
    let mut sim = new_sim();
    let actual = runtime_replay_compatibility("build-current", sim.config(), WORLD).unwrap();
    let hash_before = sim.state_hash();
    let log_before = sim.replay_log().snapshot();

    let incompatible_cases = [
        ReplayCompatibility {
            engine_build_id: "build-other".to_owned(),
            ..actual.clone()
        },
        ReplayCompatibility {
            ruleset_hash: {
                let mut hash = ruleset_hash_for_config(sim.config(), WORLD).unwrap();
                hash[0] ^= 0xff;
                hash
            },
            ..actual.clone()
        },
        ReplayCompatibility {
            isa_version: actual.isa_version + 1,
            ..actual.clone()
        },
        ReplayCompatibility {
            determinism_profile: DeterminismProfile::SnapshotOnly,
            ..actual.clone()
        },
    ];
    for expected in incompatible_cases {
        let error = run_replay(
            &mut sim,
            &journal,
            ReplayRunOptions {
                compatibility: Some(ReplayCompatibilityCheck {
                    expected,
                    actual: actual.clone(),
                }),
                ..ReplayRunOptions::default()
            },
        )
        .unwrap_err();
        assert!(
            matches!(error, ReplayEngineError::Compatibility(_)),
            "{error}"
        );
        assert_eq!(error.report_status(), "incompatible");
        assert_eq!(sim.tick().get(), 0);
        assert_eq!(sim.state_hash(), hash_before);
        assert_eq!(&sim.replay_log().snapshot(), &log_before);
    }

    let snapshot_only = ReplayCompatibility {
        determinism_profile: DeterminismProfile::SnapshotOnly,
        ..actual
    };
    let error = run_replay(
        &mut sim,
        &journal,
        ReplayRunOptions {
            compatibility: Some(ReplayCompatibilityCheck {
                expected: snapshot_only.clone(),
                actual: snapshot_only,
            }),
            ..ReplayRunOptions::default()
        },
    )
    .unwrap_err();
    assert!(
        matches!(error, ReplayEngineError::SnapshotOnly(_)),
        "{error}"
    );
    assert_eq!(error.report_status(), "incompatible");
    assert_eq!(sim.tick().get(), 0);
    assert_eq!(sim.state_hash(), hash_before);
    assert_eq!(&sim.replay_log().snapshot(), &log_before);
}

#[test]
fn hash_mismatch_stops_at_mismatch_tick_with_honest_interval() {
    let (continuous, mut checks) = run_continuous(new_sim(), &[], 12, 4);
    let journal = continuous.replay_log().clone();
    assert_eq!(checks.len(), 3);
    checks[1].hash = [0xff; 32]; // mismatch at tick 8

    let mut sim = new_sim();
    let outcome = run_replay(
        &mut sim,
        &journal,
        ReplayRunOptions {
            end_tick: Some(vitagene_core::Tick(12)),
            hash_interval_ticks: 4,
            expected_checks: checks,
            expected_interval_ticks: Some(4),
            compatibility: None,
        },
    )
    .unwrap();
    let report = outcome.report;
    assert_eq!(report.status, "incompatible");
    assert!(!report.compatible);
    assert_eq!(report.honesty_caveat, HASH_CHECK_HONESTY_CAVEAT);
    let mismatch = report.first_mismatching_check.as_ref().unwrap();
    assert_eq!(mismatch.kind, "hash_mismatch");
    assert_eq!(mismatch.tick, 8);
    assert_eq!(mismatch.prior_matching_check_tick, Some(4));
    assert_eq!(mismatch.interval_start_tick, Some(4));
    assert_eq!(mismatch.interval_end_tick, 8);
    assert_eq!(report.end_tick, 8);
    assert_eq!(sim.tick().get(), 8, "replay must stop at first mismatch");
    assert_eq!(outcome.actual_checks.len(), 2);
}

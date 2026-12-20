use super::*;
use crate::ActionEnvelope;
use tempfile::TempDir;
use vitagene_core::{Fx, Vec2};
use vitagene_genevm::ActionIntent;
use vitagene_morphogenesis::ComponentTracker;
use vitagene_persistence::{CasLimits, DEFAULT_MANUAL_COMPRESSION_LEVEL};
use vitagene_protocol::{ObjectKind, V2_SCHEMA_VERSION};
use vitagene_world::WorldConfig;

/// Form a chain with genuine mutual attachments. Merge adjacent pairs of
/// equal-sized runs so constructing the fixture does not require N² copies.
fn chain(count: u32) -> Simulation {
    assert!(count.is_power_of_two());
    let config = SimConfig {
        initial_cells: count,
        world: WorldConfig::new(count + 2, 2, Fx::from_int(2)),
        ..SimConfig::default()
    };
    let positions: Vec<_> = (0..count)
        .map(|i| Vec2::from_ints(2 * i as i32 + 1, 1))
        .collect();
    let genome = vitagene_genome::assemble("GENE Idle\n    HALT\nEND\n").unwrap();
    let mut sim = Simulation::new_with_founders_at(config, &[genome], Some(&positions)).unwrap();
    let mut span = 1;
    while span < count {
        let mut requests = Vec::new();
        for left in (span..count).step_by(2 * span as usize) {
            // Bonded neighbors are excluded. On the first pass the left
            // endpoint must skip its lower-ID neighbor if it has one.
            let rank = i32::from(span == 1 && left > 1);
            for (source, rank) in [(left, rank), (left + 1, 0)] {
                requests.push(ActionEnvelope::new(
                    sim.tick(),
                    CellId(u64::from(source)),
                    0,
                    ActionIntent::Attach {
                        target: Fx::from_int(rank).raw(),
                    },
                ));
            }
        }
        sim.resolve_action_envelopes(&requests).unwrap();
        span *= 2;
    }
    assert_eq!(sim.bonds().len(), count as usize - 1);
    assert_eq!(sim.components().component_count(), 1);
    assert!(sim.audit().balanced);
    sim
}

fn split_chain(sim: &mut Simulation) {
    let count = sim.cells.len();
    for cell in sim.cells.iter_mut().skip(1).step_by(2) {
        sim.heat_raw += i64::from(cell.energy_raw);
        cell.energy_raw = 0;
    }
    sim.step().unwrap();
    assert!(sim.audit().balanced);
    assert_eq!(sim.cells.len(), count / 2);
    assert!(sim.bonds.is_empty());
    assert_eq!(sim.components.component_count(), count / 2);
}

fn host(sim: Simulation, repo: WorldRepository) -> HostCore {
    HostCore::new(
        sim,
        Arc::new(HostShared::new()),
        Arc::new(Mutex::new(HostIdentity {
            world_id: HOST_WORLD_ID,
            branch_id: HOST_BRANCH_ID,
            world_epoch: HOST_WORLD_EPOCH,
            config: None,
        })),
        HOST_WORLD_ID,
        HOST_BRANCH_ID,
        HOST_WORLD_EPOCH,
        Some(HostPersistence::new(repo)),
        1,
        HostLimits::default(),
    )
}

fn save(core: &mut HostCore) -> SimReplyV1 {
    let command = SaveCommandV1 {
        reason: CheckpointReason::UserIntervention,
        label: None,
        pin: false,
    };
    let request = SimRequestV1::command(
        1,
        1,
        HOST_WORLD_ID,
        HOST_BRANCH_ID,
        HOST_WORLD_EPOCH,
        0,
        SimCommandV1::Save(command.clone()),
    );
    let (tx, rx) = mpsc::sync_channel(1);
    core.handle_save_command(request, tx, command);
    rx.recv().unwrap()
}

fn encoded_bytes(sim: &Simulation) -> u64 {
    let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let actual = snapshot.organisms.encode_payload().unwrap().len() as u64;
    let predecessors = predecessor_count(sim.components.components().map(|c| c.predecessors.len()));
    assert_eq!(evolution_state_v2_bytes(sim, predecessors), actual);
    actual
}

#[test]
fn save_accepts_exact_evolution_state_size_and_rejects_one_byte_less_before_capture() {
    for fits in [true, false] {
        let mut sim = chain(256);
        let connected = encoded_bytes(&sim);
        split_chain(&mut sim);
        let bytes = encoded_bytes(&sim);
        assert!(bytes > connected);
        let dir = TempDir::new().unwrap();
        let limits = CasLimits {
            max_raw_bytes: if fits { bytes } else { bytes - 1 },
            ..CasLimits::default()
        };
        let mut core = host(
            sim,
            WorldRepository::open_with_limits(dir.path(), limits).unwrap(),
        );
        let before = core.sim.state_hash();
        let reply = save(&mut core);
        if fits {
            assert_eq!(reply.status, SimStatus::Accepted, "{reply:?}");
            core.pump_pending_saves();
            let persistence = core.persistence.as_ref().unwrap();
            let job = &persistence.jobs[&1];
            assert_eq!(job.state, JobStateV1::Committed, "{job:?}");
            let saved = persistence
                .repo
                .load_checkpoint_v2(job.checkpoint_id.unwrap())
                .unwrap();
            let restored = Simulation::from_snapshot_v2(&saved).unwrap();
            assert_eq!(restored.components(), core.sim.components());
        } else {
            assert_eq!(reply.status, SimStatus::Rejected);
            let SimReplyBodyV1::Error(error) = reply.body else {
                panic!("expected save error")
            };
            assert_eq!(error.code, SimErrorCode::NoSpace);
            assert!(!error.retryable);
            assert!(error.detail.contains(&bytes.to_string()));
            let persistence = core.persistence.as_ref().unwrap();
            assert_eq!(persistence.next_job_id, 1);
            assert!(persistence.jobs.is_empty());
            assert!(persistence.pending_saves.is_empty());
            assert!(core.shared.drain_events().is_empty());
            assert!(persistence.repo.list_branches().unwrap().is_empty());
        }
        assert_eq!(core.sim.state_hash(), before);
    }
}

#[test]
fn both_budgets_charge_each_predecessor_and_each_retained_counter_once() {
    let dir = TempDir::new().unwrap();
    let mut sim = chain(8);
    split_chain(&mut sim);
    let mut core = host(sim, WorldRepository::open(dir.path()).unwrap());
    let work = |core: &HostCore| {
        let snapshot = core.sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
        [
            core.current_snapshot_work_estimate(u64::MAX).unwrap(),
            snapshot_work_estimate(&snapshot),
        ]
    };
    let initial = work(&core);
    // Both a live cell and an archived one have a separate counter.
    assert!(core.sim.instruction_counts.is_empty());
    core.sim.instruction_counts.insert(CellId(1), 1);
    core.sim.instruction_counts.insert(CellId(2), 1);
    let with_counters = work(&core);
    assert_eq!(with_counters, initial.map(|cost| cost + 2));
    let mut graph = core.sim.components.snapshot();
    let mut removed = 0;
    for component in &mut graph.components {
        removed += component.predecessors.len() as u64;
        component.predecessors.clear();
    }
    assert!(removed > 0);
    core.sim.components = ComponentTracker::from_snapshot(graph).unwrap();
    assert_eq!(work(&core), with_counters.map(|cost| cost - removed));
}

#[test]
fn preflight_accepts_the_v12_counter_limit_and_rejects_the_next_record() {
    check_instruction_count(V2_MAX_CELLS).unwrap();
    let error = check_instruction_count(V2_MAX_CELLS + 1).unwrap_err();
    assert_eq!(error.code, SimErrorCode::PersistenceFailure);
    assert!(!error.retryable);
    assert!(error.detail.contains("long_state.cell_instructions"));
}

#[test]
#[ignore = "large: materializes the default 64 MiB CAS boundary in memory"]
fn split_chain_exceeds_default_cas_limit_before_compression() {
    let mut sim = chain(4096);
    split_chain(&mut sim);
    let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let sections = snapshot.encode_sections().unwrap();
    let section = sections
        .iter()
        .find(|s| s.kind == ObjectKind::EvolutionState)
        .unwrap();
    assert_eq!(section.schema_version, V2_SCHEMA_VERSION);
    assert_eq!(section.canonical_payload.len(), 67_174_410);
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let limit = repo.cas().limits().max_raw_bytes;
    assert_eq!(limit, 67_108_864);
    let expected = section.canonical_payload.len() as u64;
    assert!(matches!(
        repo.cas().put_raw_v2(
            section.kind,
            section.schema_version,
            &section.canonical_payload,
            DEFAULT_MANUAL_COMPRESSION_LEVEL,
        ),
        Err(PersistenceError::SizeLimitExceeded {
            context: "uncompressed object payload",
            actual,
            limit: max,
        }) if actual == expected && max == limit
    ));
    drop(sections);
    drop(snapshot);
    let mut core = host(sim, repo);
    let reply = save(&mut core);
    assert_eq!(reply.status, SimStatus::Rejected);
    let SimReplyBodyV1::Error(error) = reply.body else {
        panic!("expected save error")
    };
    assert_eq!(error.code, SimErrorCode::NoSpace);
    assert!(error.detail.contains(&expected.to_string()));
    assert!(error.detail.contains(&limit.to_string()));
    assert!(core.persistence.unwrap().jobs.is_empty());
}

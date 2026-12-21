use super::*;
use crate::sim::execution_plan_tests::genesis;

const END: u64 = 18;

fn noisy(seed: u64, partitions: u8) -> ClusterPlanV1 {
    ClusterPlanV1 {
        partitions,
        transport_seed: seed,
        max_delay: 100,
        duplicate: true,
        reorder: true,
        swap_every: 2,
        fault: None,
    }
}

#[test]
fn noisy_links_and_changes_of_ownership_do_not_change_biology() {
    let mut reference = genesis();
    reference.run_ticks(END).unwrap();
    let mut times = BTreeSet::new();
    for seed in [11, 42] {
        for partitions in [1, 2] {
            let plan = noisy(seed, partitions);
            let report = compare_v1(genesis(), END, plan).unwrap();
            assert_eq!(report, compare_v1(genesis(), END, plan).unwrap());
            assert_eq!(report.state_hash, reference.state_hash_hex());
            assert_eq!(
                report.vm_lanes.iter().sum::<u64>(),
                reference.counters().vm_ticks
            );
            assert!(report.vm_lanes.iter().all(|count| *count > 0));
            assert_eq!(report.delivered, u64::from(partitions) * END * 2);
            assert_eq!(report.duplicates, report.delivered);
            assert!(report.delayed > 0);
            assert_eq!(report.reordered > 0, partitions > 1);
            if partitions == 2 {
                times.insert(report.virtual_time);
            }
        }
    }
    assert_eq!(times.len(), 2);
}

#[test]
fn placement_uses_world_midpoint_and_absolute_base_ticks() {
    let sim = genesis();
    let mut cell = sim.cells.iter().next().unwrap().clone();
    let plan = noisy(0, 2);
    cell.position.x = Fx::from_int(8);
    assert_eq!(plan.owner(&sim.world, Tick::new(2), &cell), 1);
    assert_eq!(plan.owner(&sim.world, Tick::new(4), &cell), 0);
    cell.position.x = Fx::from_raw(cell.position.x.raw() - 1);
    assert_eq!(plan.owner(&sim.world, Tick::new(2), &cell), 0);
    assert_eq!(plan.owner(&sim.world, Tick::new(4), &cell), 1);
}

#[test]
fn mismatched_lane_reports_first_phase_and_cell_before_later_physics() {
    let mut plan = noisy(42, 2);
    plan.fault = Some(FaultV1::CorruptFuel { tick: 6 });
    let ClusterErrorV1::Divergence(d) = compare_v1(genesis(), END, plan).unwrap_err() else {
        panic!("expected a divergent cell")
    };
    assert_eq!(d.tick, 6);
    assert_eq!(d.last_committed_tick, 5);
    assert_eq!(d.phase, "GeneVm");
    assert_eq!(d.system, "cell");
    assert!(d.entity.is_some() && d.chunk.is_some());
    assert_eq!(d.worker, Some(0));
    assert_eq!(d.field, "energy_raw");
    assert_eq!(
        d.expected.parse::<i32>().unwrap() - d.actual.parse::<i32>().unwrap(),
        1
    );
}

#[test]
fn dropped_reply_and_failed_worker_stop_at_the_last_matching_boundary() {
    let mut previous = genesis();
    previous.run_ticks(3).unwrap();
    for (fault, reason) in [
        (FaultV1::Fail { tick: 4, worker: 1 }, "worker_failed"),
        (FaultV1::Drop { tick: 4, worker: 1 }, "dropped"),
    ] {
        let run = |seed| {
            let plan = ClusterPlanV1 {
                fault: Some(fault),
                ..noisy(seed, 2)
            };
            let ClusterErrorV1::Divergence(detail) = compare_v1(genesis(), END, plan).unwrap_err()
            else {
                panic!("expected failure at worker barrier")
            };
            detail
        };
        let detail = run(0);
        assert_eq!(detail, run(99));
        assert_eq!(detail.tick, 4);
        assert_eq!(detail.last_committed_tick, 3);
        assert_eq!(detail.last_committed_hash, previous.state_hash_hex());
        assert_eq!(detail.system, "transport");
        assert_eq!(detail.phase, "genevm");
        assert_eq!(detail.worker, Some(1));
        assert_eq!(detail.actual, reason);
        assert_eq!(detail.chunk, Some([0, 0]));
        assert!(detail.entity.is_some());
    }
}

#[test]
fn heartbeat_is_required_even_between_vm_steps_and_invalid_faults_are_rejected() {
    let mut plan = noisy(1, 1);
    plan.fault = Some(FaultV1::Drop { worker: 0, tick: 1 });
    let ClusterErrorV1::Divergence(d) = compare_v1(genesis(), END, plan).unwrap_err() else {
        panic!("expected missing heartbeat")
    };
    assert_eq!(d.phase, "barrier");
    assert_eq!(d.last_committed_tick, 0);
    assert_eq!(d.entity, None);
    for (tick, worker) in [(0, 0), (END + 1, 0), (1, 1)] {
        plan.fault = Some(FaultV1::Fail { tick, worker });
        assert!(matches!(
            compare_v1(genesis(), END, plan),
            Err(ClusterErrorV1::InvalidPlan(_))
        ));
    }
}

fn execute(requests: Vec<VmRequestV1>) -> Result<Vec<VmReplyV1>, String> {
    requests
        .into_iter()
        .rev()
        .map(|request| execute_vm_request_v1(request).map_err(|e| e.to_string()))
        .collect()
}

#[test]
fn network_partitions_match_complete_snapshots_and_preserve_cross_border_bonds() {
    let mut expected = genesis();
    let mut actual = genesis();
    let runtime = ExecutionRuntime::new(3, 5).unwrap();
    actual.set_execution_runtime(runtime).unwrap();
    let mut crossing = false;
    for tick in 1..=END {
        expected.step().unwrap();
        let partitions = [1, 2, 3, 16][(tick / 2 % 4) as usize];
        let population = actual.cells.len();
        actual = step_distributed_v1(actual, partitions, |requests| {
            assert_eq!(requests.len(), partitions as usize);
            let loads: Vec<_> = requests.iter().map(|r| r.lanes as usize).collect();
            assert_eq!(loads.iter().sum::<usize>(), population);
            assert!(loads.iter().max().unwrap() - loads.iter().min().unwrap() <= 1);
            execute(requests)
        })
        .unwrap();
        assert_eq!(actual.execution_runtime(), runtime);
        assert_eq!(actual.state_hash(), expected.state_hash(), "tick={tick}");
        let snapshot = actual
            .to_snapshot_v2_complete(crate::HOST_WORLD_ID)
            .unwrap();
        assert_eq!(
            snapshot,
            expected
                .to_snapshot_v2_complete(crate::HOST_WORLD_ID)
                .unwrap()
        );
        crossing |= snapshot.bonds.bonds.iter().any(|b| {
            let side = |id| actual.cells.get(CellId(id)).unwrap().position.x >= Fx::from_int(8);
            side(b.cell_a) != side(b.cell_b)
        });
        if tick == END / 2 {
            let report = compare_v1(
                Simulation::from_snapshot_v2(&snapshot).unwrap(),
                END - tick,
                noisy(4, 2),
            )
            .unwrap();
            assert_eq!(report.initial_tick, tick);
            assert_eq!(report.final_tick, END);
        }
    }
    assert!(crossing && actual.audit().balanced);
}

#[test]
fn worker_rejects_malformed_and_oversized_requests() {
    use vitagene_protocol::snapshot_v2::V2_VM_COST_COUNT;
    // Magic, tick, worker, instruction and action budgets, activation/fault
    // costs and the complete opcode cost table precede the genome count.
    const CONFIG: usize = b"VGW1".len() + size_of::<u64>() + size_of::<u8>();
    const GENOME_COUNT: usize = CONFIG + size_of::<[u32; 4 + V2_VM_COST_COUNT]>();
    let mut sim = genesis();
    sim.step().unwrap();
    step_distributed_v1(sim, 2, |requests| {
        let r = &requests[0];
        assert_eq!(
            execute_vm_request_v1(r.clone()).unwrap(),
            execute_vm_request_v1(r.clone()).unwrap()
        );
        for mutate in [
            |r: &mut VmRequestV1| r.tick += 1,
            |r: &mut VmRequestV1| r.worker += 1,
            |r: &mut VmRequestV1| r.lanes = u32::MAX,
            |r: &mut VmRequestV1| r.payload[CONFIG..CONFIG + size_of::<u32>()].fill(u8::MAX),
            |r: &mut VmRequestV1| {
                r.payload[GENOME_COUNT..GENOME_COUNT + size_of::<u32>()].fill(u8::MAX)
            },
            |r: &mut VmRequestV1| r.payload.truncate(r.payload.len() - 1),
            |r: &mut VmRequestV1| r.payload.push(1),
            |r: &mut VmRequestV1| r.payload.resize(MAX_VM_PAYLOAD_BYTES + 1, 0),
        ] {
            let mut bad = r.clone();
            mutate(&mut bad);
            assert!(execute_vm_request_v1(bad).is_err());
        }
        execute(requests)
    })
    .unwrap();
}

#[test]
fn coordinator_rejects_foreign_missing_and_damaged_replies() {
    const ACTION_COUNT: usize = b"VGR1".len() + blake3::OUT_LEN + size_of::<[u32; 2]>();
    for mutate in [
        |r: &mut Vec<VmReplyV1>| r[0].tick += 1,
        |r: &mut Vec<VmReplyV1>| r[0].worker = r[1].worker,
        |r: &mut Vec<VmReplyV1>| r[0].payload = r[1].payload.clone(),
        |r: &mut Vec<VmReplyV1>| {
            r[0].payload[ACTION_COUNT..ACTION_COUNT + size_of::<u32>()].fill(u8::MAX)
        },
        |r: &mut Vec<VmReplyV1>| r[0].payload.clear(),
        |r: &mut Vec<VmReplyV1>| r[0].payload.push(1),
        |r: &mut Vec<VmReplyV1>| r.truncate(1),
    ] {
        let mut sim = genesis();
        sim.step().unwrap();
        let result = step_distributed_v1(sim, 2, |requests| {
            let mut replies = execute(requests)?;
            mutate(&mut replies);
            Ok(replies)
        });
        assert!(result.is_err());
    }
}

#[test]
fn resident_vm_retains_each_interned_program_and_replaces_the_full_state_page() {
    let programs = [
        assemble("GENE Alpha\n    INC R0, R0\n    EMIT 0, R0\nEND\n").unwrap(),
        assemble("GENE Beta\n    INC R5, R5\nEND\nGENE Gamma\n    HALT\nEND\n").unwrap(),
    ];
    let config = SimConfig {
        initial_cells: 4,
        ..SimConfig::default()
    };
    let mut sim = Simulation::new_with_founders(config, &programs).unwrap();
    sim.step().unwrap();
    for vm in sim.vm_states.values_mut() {
        *vm = VmState::new(0);
    }
    let mut resident = None;
    let sim = step_distributed_v1(sim, 1, |mut requests| {
        let request = requests.pop().unwrap();
        let reply = execute_vm_request_v1(request.clone()).unwrap();
        let base = resident_base(&request.payload, &reply.payload).unwrap();
        // The epigenomes grew on activation. The length-prefixed page moved
        // the sensory tail, but its contents must stay intact.
        assert!(base.len() > request.payload.len());
        for genome in &programs {
            let bytes = genome.encode().unwrap();
            assert_eq!(base.windows(bytes.len()).filter(|&w| w == bytes).count(), 1);
        }
        assert!(resident_base(&base, &reply.payload).is_none());
        let next = VmRequestV1 {
            payload: base.clone(),
            ..request.clone()
        };
        assert!(execute_vm_request_v1(next).is_ok());
        for n in 0..reply.payload.len() {
            assert!(resident_base(&request.payload, &reply.payload[..n]).is_none());
        }
        let mut invalid = reply.payload.clone();
        *invalid.last_mut().unwrap() ^= 1; // Last lane's VM tick.
        assert!(resident_base(&request.payload, &invalid).is_none());
        resident = Some((request.payload, base));
        Ok(vec![reply])
    })
    .unwrap();
    let page = sim
        .to_snapshot_v2_complete(crate::HOST_WORLD_ID)
        .unwrap()
        .vm
        .encode_payload()
        .unwrap();
    let (original, base) = resident.unwrap();
    let start = base.windows(page.len()).position(|w| w == page).unwrap();
    let prefix = start - size_of::<u32>();
    assert_eq!(&original[..prefix], &base[..prefix]);
    assert!(original.ends_with(&base[start + page.len()..]));
}

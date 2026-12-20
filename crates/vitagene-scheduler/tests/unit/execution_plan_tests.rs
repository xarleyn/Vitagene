//! ADR-0010: exercise the actual lane executor, merge and pair resolver.
//! Hooks are confined to the calling test thread. No plan enters Simulation.
use super::*;
use std::cell::RefCell;
use std::sync::Mutex;
use vitagene_protocol::{
    dto::{
        BondPageV1, CellPageV1, JournalSegmentV1, RngStateV1, SchedulerStateV1, VmPageV1,
        WorldConfigV1,
    },
    sim_v2::{
        EditEnvironmentProposalV1, EnvironmentOperationV1, ExternalConservationDeltaV1,
        InterventionKindV1, SelectionOriginV1,
    },
    snapshot_v2::WorldSnapshotV2,
};
use vitagene_world::WorldConfig;

const END: u64 = 18;
const RESTORE: u64 = 9;
const SIDE: u32 = 16;
type PhaseHashes = Vec<(&'static str, [u8; 32])>;

#[derive(Default)]
struct Probe {
    rayon: bool,
    split: bool,
    swapped: bool,
    crossed: usize,
    batches: usize,
    phases: PhaseHashes,
}

thread_local! {
    static PROBE: RefCell<Option<Probe>> = const { RefCell::new(None) };
}

pub(super) fn rayon_active() -> bool {
    PROBE.with_borrow(|p| p.as_ref().is_some_and(|p| p.rayon))
}

pub(super) fn observe(sim: &Simulation, phase: &'static str) {
    PROBE.with_borrow_mut(|p| {
        if let Some(probe) = p {
            probe.phases.push((phase, sim.state_hash()));
        }
    });
}

fn owner(cell: &Cell) -> usize {
    usize::from(cell.position.x >= Fx::from_int((SIDE / 2) as i32))
}

// Reverse the order of real spatial-index candidates before distance evaluation,
// never the canonical (distance, CellId) conflict ordering.
pub(super) fn pair_order(sim: &Simulation, id: CellId, mut neighbors: Vec<CellId>) -> Vec<CellId> {
    if rayon_active() {
        neighbors.reverse();
        let source = owner(sim.cells.get(id).unwrap());
        let crossed = neighbors
            .iter()
            .filter(|&&other| {
                sim.cells
                    .get(other)
                    .is_some_and(|cell| cell.is_alive() && owner(cell) != source)
            })
            .count();
        PROBE.with_borrow_mut(|p| p.as_mut().unwrap().crossed += crossed);
    }
    neighbors
}

pub(super) fn dispatch<'a>(
    buckets: Vec<Vec<VmChunkTask<'a>>>,
    execute: impl Fn(Vec<VmChunkTask<'a>>) -> Vec<VmChunkOutput> + Sync,
) -> Vec<VmChunkOutput> {
    let workers = rayon::current_num_threads();
    assert_eq!(buckets.len(), workers, "need real work for every worker");
    let (split, swapped) = PROBE.with_borrow_mut(|p| {
        let p = p.as_mut().unwrap();
        p.batches += 1;
        (p.split, p.swapped)
    });
    let mut queues: Vec<Vec<_>> = (0..workers).map(|_| Vec::new()).collect();
    for (index, task) in buckets.into_iter().flatten().rev().enumerate() {
        let slot = if split {
            assert_eq!(task.cells.len(), 1);
            owner(task.cells[0]) ^ usize::from(swapped)
        } else {
            index % workers
        };
        queues[slot].push(task);
    }
    // Broadcast gives each pool thread its own disjoint writable VM states.
    // Both spatial partitions read the same immutable world at the tick boundary.
    assert!(queues.iter().all(|q| !q.is_empty()));
    let queues: Vec<_> = queues.into_iter().map(Mutex::new).collect();
    let completed = rayon::broadcast(|context| {
        execute(std::mem::take(
            &mut *queues[context.index()].lock().unwrap(),
        ))
    });
    // Deliberately deliver every batch in reverse order even if the thread
    // schedule happened to cancel the initial permutation.
    let mut outputs: Vec<_> = completed.into_iter().flatten().collect();
    outputs.sort_unstable_by_key(|output| std::cmp::Reverse(output.chunk_index));
    assert!(outputs.len() > 1);
    outputs
}

fn genesis() -> Simulation {
    let config = SimConfig {
        seed: 42,
        initial_cells: 16,
        max_cells: 64,
        world: WorldConfig::new(SIDE, SIDE, Fx::ONE).with_chunk_size(SIDE / 2),
        initial_spacing: Fx::from_int(2),
        ..SimConfig::default()
    };
    // Nearest partners on opposite sides of x=8 share a physical interaction.
    let positions: Vec<_> = [3, 6, 9, 12]
        .into_iter()
        .flat_map(|y| [16, 29, 35, 48].map(|x| Vec2::new(Fx::from_ratio(x, 4), Fx::from_int(y))))
        .collect();
    let genome = assemble(include_str!(
        "../../../../genomes/reference/g6_filament.asm"
    ))
    .unwrap();
    Simulation::new_with_founders_at(config, &[genome], Some(&positions)).unwrap()
}

fn journal() -> ReplayLog {
    let mut source = genesis();
    for (at, level) in [(2, 16_384), (2, 32_768), (12, 49_152)] {
        source.run_ticks(at - source.tick().get()).unwrap();
        source
            .apply_intervention(&InterventionKindV1::EditEnvironment(
                EditEnvironmentProposalV1 {
                    operations: vec![EnvironmentOperationV1::SetLightChunk {
                        field_id: 1,
                        layer: 0,
                        chunk_x: 0,
                        chunk_y: 0,
                        target_q16_16: level,
                    }],
                    declared_external_delta: ExternalConservationDeltaV1::default(),
                    audit_label: "plan-test".to_owned(),
                    selection_origin: SelectionOriginV1::UserDirected,
                },
            ))
            .unwrap();
    }
    assert_eq!(source.replay_log().total_records(), 4);
    source.replay_log().clone()
}

struct Check {
    phases: PhaseHashes,
    hash: [u8; 32],
    dto: WorldSnapshotV2,
}

fn location(expected: &WorldSnapshotV2, actual: &WorldSnapshotV2) -> String {
    let geometry = &expected.world_config.geometry;
    for (a, b) in expected.cells.cells.iter().zip(&actual.cells.cells) {
        if a != b {
            let extent = i64::from(geometry.cell_size_raw) * i64::from(geometry.chunk_size);
            let x = i64::from(a.position_x_raw).div_euclid(extent);
            let y = i64::from(a.position_y_raw).div_euclid(extent);
            macro_rules! first_change {
                ($($field:ident),*) => {
                    $(if a.$field != b.$field {
                        return format!("chunk=({x},{y}) entity=cell#{} field={} expected={:?} actual={:?}",
                            a.id, stringify!($field), a.$field, b.$field);
                    })*
                }
            }
            first_change!(
                id,
                genome,
                position_x_raw,
                position_y_raw,
                velocity_x_raw,
                velocity_y_raw,
                radius_raw,
                energy_raw,
                n_raw,
                f_raw,
                b_raw,
                m_raw,
                d_raw,
                x_raw,
                age_ticks,
                birth_tick,
                birth_depth,
                membrane_integrity_raw,
                damage_raw,
                light_accumulator_raw,
                alive,
                lifecycle,
                bond_slots
            );
        }
    }
    for (a, b) in expected.fields.channels.iter().zip(&actual.fields.channels) {
        let width = expected.fields.width as usize;
        let unit = geometry.chunk_size as usize;
        for (field, left, right) in [
            ("current_raw", &a.current_raw, &b.current_raw),
            ("next_raw", &a.next_raw, &b.next_raw),
        ] {
            if let Some(i) = left.iter().zip(right).position(|(l, r)| l != r) {
                return format!(
                    "chunk=({},{}) entity=channel#{} field={field}[{i}] expected={} actual={}",
                    (i % width) / unit,
                    (i / width) / unit,
                    a.channel_index,
                    left[i],
                    right[i]
                );
            }
        }
    }
    for (a, b) in expected.vm.states.iter().zip(&actual.vm.states) {
        if a != b {
            return format!("chunk=n/a entity=cell#{} field=vm", a.cell_id);
        }
    }
    macro_rules! sections {
        ($($field:ident),*) => {
            $(if expected.$field != actual.$field {
                return format!("chunk=n/a entity=world field={}", stringify!($field));
            })*
        }
    }
    sections!(
        world_config,
        cells,
        vm,
        bonds,
        fields,
        genomes,
        rng,
        lineage,
        physics,
        organisms,
        replay,
        scheduler
    );
    "chunk=n/a entity=world field=state_hash".to_owned()
}

fn first_difference(expected: &Check, actual: &Check) -> Option<String> {
    let first = expected
        .phases
        .iter()
        .zip(&actual.phases)
        .find(|(a, b)| a != b);
    let (phase, lhs, rhs) = if let Some((left, right)) = first {
        (left.0, left.1, right.1)
    } else if expected.phases.len() != actual.phases.len() {
        let missing = expected.phases.len().min(actual.phases.len());
        let phase = expected
            .phases
            .get(missing)
            .or_else(|| actual.phases.get(missing))
            .unwrap()
            .0;
        return Some(format!(
            "phase={phase} chunk=n/a entity=world field=phase_count expected={} actual={}",
            expected.phases.len(),
            actual.phases.len()
        ));
    } else if expected.hash != actual.hash || expected.dto != actual.dto {
        ("commit", expected.hash, actual.hash)
    } else {
        return None;
    };
    Some(format!(
        "phase={phase} {} expected_hash={} actual_hash={}",
        location(&expected.dto, &actual.dto),
        blake3::Hash::from(lhs),
        blake3::Hash::from(rhs)
    ))
}

fn run(journal: &ReplayLog, workers: u32, probe: Probe, reference: Option<&[Check]>) -> Vec<Check> {
    let chunk = if probe.split { 1 } else { 2 };
    let plan = format!(
        "workers={workers} chunk={chunk} rayon={} split={}",
        probe.rayon, probe.split
    );
    let runtime = ExecutionRuntime::new(workers, chunk).unwrap();
    let mut sim = genesis();
    sim.set_execution_runtime(runtime).unwrap();
    let mut records = 0;
    let mut checks = Vec::new();
    PROBE.set(Some(probe));
    for tick in 0..=END {
        if tick != 0 {
            sim.step().unwrap();
        }
        while let Some(record) = journal.record_at(records) {
            if record.tick != sim.tick() {
                break;
            }
            crate::apply_replay_input(&mut sim, record).unwrap();
            observe(&sim, "external_input");
            records += 1;
        }
        let phases = PROBE.with_borrow_mut(|p| std::mem::take(&mut p.as_mut().unwrap().phases));
        let check = Check {
            phases,
            hash: sim.state_hash(),
            dto: sim.to_snapshot_v2_complete(crate::HOST_WORLD_ID).unwrap(),
        };
        if let Some(reference) = reference
            && let Some(reason) = first_difference(&reference[tick as usize], &check)
        {
            panic!("plan={plan} tick={tick} {reason}");
        }
        if tick == RESTORE && reference.is_some() {
            sim = Simulation::from_snapshot_v2(&check.dto).unwrap();
            assert_eq!(sim.execution_runtime(), ExecutionRuntime::default());
            assert_eq!(
                sim.state_hash(),
                check.hash,
                "plan={plan} tick={tick} phase=restore"
            );
            sim.set_execution_runtime(runtime).unwrap();
            PROBE.with_borrow_mut(|p| p.as_mut().unwrap().swapped = true);
        }
        checks.push(check);
    }
    let probe = PROBE.take().unwrap();
    assert_eq!(records, journal.total_records());
    assert!(sim.audit().balanced);
    assert!(
        checks
            .iter()
            .any(|check| check.dto.bonds.bonds.iter().any(|bond| {
                let side = |id| {
                    let cells = &check.dto.cells.cells;
                    let index = cells.binary_search_by_key(&id, |cell| cell.id).unwrap();
                    cells[index].position_x_raw >= Fx::from_int((SIDE / 2) as i32).raw()
                };
                side(bond.cell_a) != side(bond.cell_b)
            })),
        "fixture needs a real bond across x=8"
    );
    if probe.rayon {
        assert!(
            probe.batches >= 2 && probe.crossed > 0,
            "no cross-partition neighborhood"
        );
    }
    checks
}

#[test]
fn journal_is_identical_on_native_and_rayon_workers_and_two_spatial_partitions() {
    let log = journal();
    let reference = run(&log, 1, Probe::default(), None);
    for workers in [1, 2, 4, 8] {
        run(&log, workers, Probe::default(), Some(&reference));
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(workers as usize)
            .build()
            .unwrap();
        pool.install(|| {
            run(
                &log,
                workers,
                Probe {
                    rayon: true,
                    ..Probe::default()
                },
                Some(&reference),
            );
            if workers == 2 {
                run(
                    &log,
                    workers,
                    Probe {
                        rayon: true,
                        split: true,
                        ..Probe::default()
                    },
                    Some(&reference),
                );
            }
        });
    }
    eprintln!(
        "seed=42 tick={END} hash={}",
        blake3::Hash::from(reference.last().unwrap().hash)
    );
}

#[test]
fn kin_reads_the_same_silenced_neighbor_with_trace_native_workers_and_rayon() {
    let observers = assemble("GENE Alpha\n    SENSE KIN -> R0\n    SCAN KIN -> R1\nEND\n").unwrap();
    // The neighbor never reads a sensor itself. After the first VM phase
    // its only active gene matches the observer's marker.
    let neighbors =
        assemble("GENE Alpha\n    HALT\nEND\nGENE Second\n    SILENCE Second\n    HALT\nEND\n")
            .unwrap();
    let positions: Vec<_> = (0..4)
        .flat_map(|j| [Vec2::from_ints(3, 3 + 6 * j), Vec2::from_ints(6, 3 + 6 * j)])
        .collect();
    let config = SimConfig {
        initial_cells: 8,
        world: WorldConfig::new(32, 32, Fx::ONE).with_chunk_size(8),
        ..SimConfig::default()
    };
    let founders = [observers, neighbors];
    let create =
        || Simulation::new_with_founders_at(config.clone(), &founders, Some(&positions)).unwrap();
    let mut reference = create();
    reference.capture_plan.instruction_cells.insert(CellId(1));
    let expected: Vec<_> = (1..=6)
        .map(|tick| {
            reference.step().unwrap();
            if tick % 2 == 0 {
                let relatedness = if tick == 2 {
                    Fx::ONE_RAW / 2
                } else {
                    Fx::ONE_RAW
                };
                for id in [1, 3, 5, 7] {
                    assert_eq!(
                        &reference.vm_states[&CellId(id)].registers[..2],
                        &[relatedness; 2]
                    );
                }
            }
            (
                reference.state_hash(),
                reference
                    .to_snapshot_v2_complete(crate::HOST_WORLD_ID)
                    .unwrap(),
            )
        })
        .collect();
    for workers in [1, 2, 4, 8] {
        let run = |rayon| {
            let runtime = ExecutionRuntime::new(workers, 1).unwrap();
            let mut sim = create();
            sim.set_execution_runtime(runtime).unwrap();
            PROBE.set(Some(Probe {
                rayon,
                ..Probe::default()
            }));
            for (index, (hash, snapshot)) in expected.iter().enumerate() {
                sim.step().unwrap();
                assert_eq!(
                    sim.state_hash(),
                    *hash,
                    "tick={} workers={workers} rayon={rayon} kin={:?}",
                    index + 1,
                    &sim.vm_states[&CellId(1)].registers[..2]
                );
                assert!(sim.audit().balanced);
                assert!(sim.to_snapshot_v2_complete(crate::HOST_WORLD_ID).unwrap() == *snapshot);
                if index == 3 {
                    sim = Simulation::from_snapshot_v2(snapshot).unwrap();
                    sim.set_execution_runtime(runtime).unwrap();
                }
            }
            assert_eq!(PROBE.take().unwrap().batches, if rayon { 3 } else { 0 });
        };
        run(false);
        rayon::ThreadPoolBuilder::new()
            .num_threads(workers as usize)
            .build()
            .unwrap()
            .install(|| run(true));
    }
}

#[test]
fn snapshot_dtos_are_owned_and_canonical_without_execution_handles() {
    fn owned<T: Send + Sync + 'static>() {}
    owned::<(
        WorldConfigV1,
        SchedulerStateV1,
        CellPageV1,
        VmPageV1,
        BondPageV1,
        RngStateV1,
        JournalSegmentV1,
    )>();
    owned::<WorldSnapshotV2>();
    let mut sim = genesis();
    sim.run_ticks(4).unwrap();
    let before = sim.to_snapshot_v2_complete(crate::HOST_WORLD_ID).unwrap();
    sim.set_execution_runtime(ExecutionRuntime::new(8, 1).unwrap())
        .unwrap();
    let mut after = sim.to_snapshot_v2_complete(crate::HOST_WORLD_ID).unwrap();
    assert_eq!(before, after);
    assert_eq!(
        before.encode_sections().unwrap(),
        after.encode_sections().unwrap()
    );
    assert_eq!(before.state_hash().unwrap(), after.state_hash().unwrap());
    // The first differing phase and the cell field at commit must be visible
    // even if later checks would also fail.
    after.cells.cells[0].energy_raw -= 1;
    let expected = Check {
        phases: vec![
            ("environment", [0; 32]),
            ("vm", [1; 32]),
            ("physics", [2; 32]),
        ],
        hash: sim.state_hash(),
        dto: before,
    };
    let actual = Check {
        phases: vec![
            ("environment", [0; 32]),
            ("vm", [2; 32]),
            ("physics", [3; 32]),
        ],
        hash: sim.state_hash(),
        dto: after,
    };
    let message = first_difference(&expected, &actual).unwrap();
    assert!(
        message.contains("phase=vm chunk=(0,0) entity=cell#")
            && message.contains("field=energy_raw"),
        "{message}"
    );
}

use super::*;
use vitagene_protocol::WorldSnapshotV2;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, thiserror::Error)]
#[error(
    "tick={tick} phase={phase} chunk={chunk:?} system={system} worker={worker:?} entity={entity:?} field={field} expected={expected} actual={actual}"
)]
pub struct DivergenceV1 {
    pub tick: u64,
    pub phase: String,
    pub chunk: Option<[u32; 2]>,
    pub system: &'static str,
    pub entity: Option<u64>,
    pub worker: Option<u8>,
    pub field: &'static str,
    pub expected: String,
    pub actual: String,
    pub last_committed_tick: u64,
    pub last_committed_hash: String,
}

fn chunk(world: &World, cell: &Cell) -> [u32; 2] {
    let (x, y, _) = field_cell_coords(world, cell.position);
    [x / world.chunk_size(), y / world.chunk_size()]
}

impl Cluster {
    pub(super) fn missing(
        &self,
        tick: Tick,
        worker: u8,
        location: Option<(&World, &Cell)>,
    ) -> SimError {
        let failed = matches!(self.plan.fault, Some(FaultV1::Fail { .. }));
        SimError::VirtualCluster(Box::new(DivergenceV1 {
            tick: tick.get(),
            phase: if location.is_some() {
                "genevm"
            } else {
                "barrier"
            }
            .into(),
            chunk: location.map(|(world, cell)| chunk(world, cell)),
            system: "transport",
            entity: location.map(|(_, cell)| cell.id.raw()),
            worker: Some(worker),
            field: "worker_reply",
            expected: "received".into(),
            actual: if failed { "worker_failed" } else { "dropped" }.into(),
            last_committed_tick: self.report.final_tick,
            last_committed_hash: self.report.state_hash.clone(),
        }))
    }

    pub(super) fn difference(
        &self,
        expected: &Simulation,
        actual: &Simulation,
        phase: String,
    ) -> ClusterErrorV1 {
        let mut detail = DivergenceV1 {
            tick: actual.tick.get(),
            phase,
            chunk: None,
            system: "scheduler",
            entity: None,
            worker: None,
            field: "state_hash",
            expected: expected.state_hash_hex(),
            actual: actual.state_hash_hex(),
            last_committed_tick: self.report.final_tick,
            last_committed_hash: self.report.state_hash.clone(),
        };
        // Walk canonical stable IDs, including creations and removals.
        let mut left = expected.cells.iter().peekable();
        let mut right = actual.cells.iter().peekable();
        while let Some(cell) = left
            .peek()
            .copied()
            .into_iter()
            .chain(right.peek().copied())
            .min_by_key(|cell| cell.id)
        {
            let a = left.next_if(|item| item.id == cell.id);
            let b = right.next_if(|item| item.id == cell.id);
            let vm_a = expected.vm_states.get(&cell.id);
            let vm_b = actual.vm_states.get(&cell.id);
            if a == b && vm_a == vm_b {
                continue;
            }
            detail.entity = Some(cell.id.raw());
            detail.chunk = Some(chunk(&expected.world, cell));
            detail.worker = (actual.tick.get() > 0)
                .then(|| self.plan.owner(&expected.world, actual.tick, cell));
            detail.system = "cell";
            macro_rules! fields {
                ($l:ident, $r:ident, $($field:ident),+) => {
                    $(if $l.$field != $r.$field {
                        detail.field = stringify!($field);
                        detail.expected = format!("{:?}", $l.$field);
                        detail.actual = format!("{:?}", $r.$field);
                        return ClusterErrorV1::Divergence(Box::new(detail));
                    })+
                };
            }
            if let (Some(a), Some(b)) = (a, b) {
                fields!(
                    a,
                    b,
                    genome,
                    position,
                    velocity,
                    radius,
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
                    envelope_q16,
                    envelope_integrity_q16,
                    phenotype_maintained,
                    light_accumulator_raw,
                    alive,
                    lifecycle,
                    bond_slots
                );
                detail.system = "genevm";
                if let (Some(a), Some(b)) = (vm_a, vm_b) {
                    fields!(
                        a,
                        b,
                        registers,
                        memory,
                        ip,
                        active_gene,
                        fuel,
                        flags,
                        faults,
                        last_fault,
                        halted,
                        epigenome,
                        tick
                    );
                }
                detail.expected = vm_a.is_some().to_string();
                detail.actual = vm_b.is_some().to_string();
            } else {
                detail.expected = a.is_some().to_string();
                detail.actual = b.is_some().to_string();
            }
            detail.field = "present";
            break;
        }
        ClusterErrorV1::Divergence(Box::new(detail))
    }
}

// Only replay a failed comparison. Healthy runs never clone per-phase state
// or hash a world more than once per tick per execution.
struct Trace<'a, F> {
    cluster: Option<&'a mut Cluster>,
    record: F,
}

impl<F: FnMut(StepStage, &Simulation)> StepProbe for Trace<'_, F> {
    fn completed(&mut self, stage: StepStage, sim: &Simulation) {
        (self.record)(stage, sim);
    }

    fn cluster(&mut self) -> Option<Link<'_>> {
        self.cluster.as_deref_mut().map(Link::Virtual)
    }
}

pub(super) fn first_difference(
    origin: &WorldSnapshotV2,
    expected: &Simulation,
    actual: &Simulation,
    cluster: &Cluster,
    rng_before: Pcg32,
) -> Result<ClusterErrorV1, SimError> {
    let mut reference = Simulation::from_snapshot_v2(origin)?;
    reference.run_ticks(cluster.report.final_tick - reference.tick.get())?;
    let before = reference.to_snapshot_v2_complete(crate::HOST_WORLD_ID)?;
    let mut staged = Simulation::from_snapshot_v2(&before)?;
    staged.set_execution_runtime(ExecutionRuntime::new(1, 1)?)?;
    let mut probe = Cluster::new(cluster.plan, &reference);
    probe.rng = rng_before;
    let mut hashes = std::collections::VecDeque::new();
    reference.step_impl(&mut Trace {
        cluster: None,
        record: |stage, sim: &Simulation| hashes.push_back((stage, sim.state_hash())),
    })?;
    // At the first mismatching marker, stop sampling and inspect both worlds
    // at precisely that phase, before later actions can erase the evidence.
    let mut detail = None;
    let mut replay = Simulation::from_snapshot_v2(&before)?;
    staged.step_impl(&mut Trace {
        cluster: Some(&mut probe),
        record: |stage, observed: &Simulation| {
            if detail.is_some() || hashes.pop_front() == Some((stage, observed.state_hash())) {
                return;
            }
            let mut first = None;
            let result = replay.step_impl(&mut Trace {
                cluster: None,
                record: |marker, sim: &Simulation| {
                    if marker == stage {
                        first = Some(cluster.difference(sim, observed, format!("{stage:?}")));
                    }
                },
            });
            detail = Some(result.map(|()| first));
        },
    })?;
    Ok(detail
        .transpose()?
        .flatten()
        .unwrap_or_else(|| cluster.difference(expected, actual, "commit".into())))
}

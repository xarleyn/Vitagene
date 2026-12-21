//! Both transports use the same self-contained requests. The scheduler
//! retains ownership of mutable cells, fields, reservations and action order.

use super::*;
use vitagene_genevm::VmConfig;

mod codec;
pub(in crate::sim) use codec::{execute_payload, resident_base};

const MAX_WORKERS: u8 = 16;
pub const MAX_VM_PAYLOAD_BYTES: usize = 32 * 1024 * 1024;

/// One immutable batch of observations, interned genomes and VM states.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VmRequestV1 {
    pub tick: u64,
    pub worker: u8,
    pub lanes: u32,
    pub payload: Vec<u8>,
}

/// An opaque, request-bound set of completed states and action intents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VmReplyV1 {
    pub tick: u64,
    pub worker: u8,
    pub payload: Vec<u8>,
}

/// Execute one bounded batch without a world, persistent state or local RNG.
pub fn execute_vm_request_v1(request: VmRequestV1) -> Result<VmReplyV1, ClusterErrorV1> {
    Ok(codec::execute(request)?)
}

/// Advance one base tick with 1..=16 workers. The callback receives all
/// partitions at once on a live GeneVM phase, and may return in any order.
/// Only trusted workers are supported. Protocol checks detect missing,
/// malformed or stale replies, not a peer fabricating plausible VM results.
///
/// The caller hands off the world by value. No world copy or full checkpoint
/// is made. On error no partially advanced world can be reused or observed.
pub fn step_distributed_v1(
    mut sim: Simulation,
    partitions: u8,
    submit: impl FnMut(Vec<VmRequestV1>) -> Result<Vec<VmReplyV1>, String>,
) -> Result<Simulation, ClusterErrorV1> {
    if !(1..=MAX_WORKERS).contains(&partitions) {
        return Err(ClusterErrorV1::InvalidPlan("expected 1..=16 workers"));
    }
    if !sim.capture_plan.instruction_cells.is_empty() {
        return Err(ClusterErrorV1::InvalidPlan(
            "per-instruction capture requires local execution",
        ));
    }
    let runtime = sim.execution_runtime();
    sim.set_execution_runtime(ExecutionRuntime::new(1, 1)?)?;
    sim.step_impl(&mut Remote { partitions, submit })?;
    sim.set_execution_runtime(runtime)?;
    Ok(sim)
}

type Submit<'a> = dyn FnMut(Vec<VmRequestV1>) -> Result<Vec<VmReplyV1>, String> + 'a;

struct Remote<F> {
    partitions: u8,
    submit: F,
}

impl<F: FnMut(Vec<VmRequestV1>) -> Result<Vec<VmReplyV1>, String>> StepProbe for Remote<F> {
    fn completed(&mut self, _: StepStage, _: &Simulation) {}

    fn cluster(&mut self) -> Option<Link<'_>> {
        Some(Link::Remote(self.partitions, &mut self.submit))
    }
}

pub(in crate::sim) enum Link<'a> {
    Virtual(&'a mut Cluster),
    Remote(u8, &'a mut Submit<'a>),
    Regions(&'a mut dyn crate::regions::RegionExecutor),
}

pub(in crate::sim) fn dispatch(
    link: Link<'_>,
    world: &World,
    tick: Tick,
    buckets: Vec<Vec<VmChunkTask<'_>>>,
    genomes: &GenomeStore,
    config: &VmConfig,
    sense: impl Fn(&Cell, SensorReads) -> SenseInputs,
) -> Result<Vec<VmChunkOutput>, SimError> {
    let count = usize::from(match &link {
        Link::Virtual(cluster) => cluster.plan.partitions,
        Link::Remote(n, _) => *n,
        Link::Regions(executor) => executor.partitions(),
    });
    let mut groups: Vec<Vec<_>> = (0..count).map(|_| Vec::new()).collect();
    let mut tasks: Vec<_> = buckets.into_iter().flatten().collect();
    if tasks
        .iter()
        .any(|task| task.cells.len() != 1 || task.states.len() != 1)
    {
        return Err(SimError::Invariant("cluster requires one lane per task"));
    }
    match &link {
        Link::Virtual(cluster) => {
            for task in tasks {
                let owner = cluster.plan.owner(world, tick, task.cells[0]);
                groups[usize::from(owner)].push(task);
            }
        }
        Link::Regions(executor) => {
            let width = i64::from(world.width_cells()) * i64::from(world.cell_size().raw());
            let height = i64::from(world.height_cells()) * i64::from(world.cell_size().raw());
            for task in tasks {
                let x = i64::from(task.cells[0].position.x.raw());
                let y = i64::from(task.cells[0].position.y.raw());
                let slot = crate::regions::owner_xy(
                    x,
                    y,
                    width,
                    height,
                    count as u8,
                    executor.grid_side(),
                );
                groups[usize::from(slot)].push(task);
            }
        }
        Link::Remote(_, _) => {
            // Equal-sized spatial slices even if a colony hugs one edge.
            tasks.sort_unstable_by_key(|task| (task.cells[0].position.x, task.cells[0].id));
            let len = tasks.len();
            let mut tasks = tasks.into_iter();
            for (worker, group) in groups.iter_mut().enumerate() {
                let lanes = len / count + usize::from(worker < len % count);
                group.extend(tasks.by_ref().take(lanes));
                group.sort_unstable_by_key(|task| task.index);
            }
        }
    }
    let requests = groups
        .iter()
        .enumerate()
        .map(|(worker, group)| codec::request(tick, worker as u8, group, genomes, config, &sense))
        .collect::<Result<Vec<_>, _>>()?;
    let identities: Vec<_> = requests.iter().map(|r| blake3::hash(&r.payload)).collect();
    let replies = match link {
        Link::Virtual(cluster) => {
            cluster.report.vm_rounds += 1;
            for (counter, request) in cluster.report.vm_lanes.iter_mut().zip(&requests) {
                *counter = counter.saturating_add(u64::from(request.lanes));
            }
            let locations = groups
                .iter()
                .map(|g| g.first().map(|t| t.cells[0]))
                .collect::<Vec<_>>();
            let replies =
                cluster.round(tick, requests, Some((world, &locations)), codec::execute)?;
            #[cfg(test)]
            if cluster.plan.fault == Some(FaultV1::CorruptFuel { tick: tick.get() }) {
                // Poison the first returned lane after normal validation.
                let mut outputs = validate(replies, groups, &identities, tick, config, genomes)?;
                outputs[0].lanes[0].fuel_after -= 1;
                return Ok(outputs);
            }
            replies
        }
        Link::Remote(_, submit) => submit(requests).map_err(SimError::VmTransport)?,
        Link::Regions(executor) => {
            use crate::regions::{RegionPhase, RegionTask};
            let jobs = requests
                .into_iter()
                .map(|request| RegionTask {
                    units: u64::from(request.lanes),
                    payload: request.payload,
                })
                .collect();
            executor
                .submit(tick.get(), RegionPhase::GeneVm, jobs)
                .map_err(SimError::VmTransport)?
                .into_iter()
                .enumerate()
                .map(|(worker, payload)| VmReplyV1 {
                    tick: tick.get(),
                    worker: worker as u8,
                    payload,
                })
                .collect()
        }
    };
    validate(replies, groups, &identities, tick, config, genomes)
}

fn validate(
    mut replies: Vec<VmReplyV1>,
    groups: Vec<Vec<VmChunkTask<'_>>>,
    identities: &[blake3::Hash],
    tick: Tick,
    config: &VmConfig,
    genomes: &GenomeStore,
) -> Result<Vec<VmChunkOutput>, SimError> {
    if replies.len() != groups.len() {
        return Err(SimError::Invariant("incomplete set of VM replies"));
    }
    replies.sort_unstable_by_key(|r| r.worker);
    let mut outputs = Vec::new();
    for (worker, (reply, group)) in replies.into_iter().zip(groups).enumerate() {
        if reply.tick != tick.get() || usize::from(reply.worker) != worker {
            return Err(SimError::Invariant("duplicate, stale or foreign VM reply"));
        }
        codec::apply(
            reply,
            &identities[worker],
            group,
            config,
            genomes,
            &mut outputs,
        )?;
    }
    Ok(outputs)
}

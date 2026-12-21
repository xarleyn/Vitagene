//! In-process placement and transport fault harness. No networking, sleeping
//! or untrusted workers. The only published boundary is a verified report.

use super::*;
use serde::Serialize;

mod diagnostics;
#[cfg(test)]
#[path = "../../tests/unit/virtual_cluster.rs"]
mod tests;
mod transport;
mod work;
pub use diagnostics::DivergenceV1;
pub(super) use work::{Link, dispatch, execute_payload, resident_base};
pub use work::{
    MAX_VM_PAYLOAD_BYTES, VmReplyV1, VmRequestV1, execute_vm_request_v1, step_distributed_v1,
};

/// Absolute base tick and zero-based logical worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FaultV1 {
    /// Lose the entire reply, including retries.
    Drop { tick: u64, worker: u8 },
    /// Stop the worker before execution.
    Fail { tick: u64, worker: u8 },
    // Test the hash-difference path independently of missing messages.
    #[cfg(test)]
    CorruptFuel { tick: u64 },
}

/// Ephemeral placement and virtual queue configuration. No plan field is
/// written to a snapshot, journal or simulation PRNG.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ClusterPlanV1 {
    /// Either one or two spatial partitions.
    pub partitions: u8,
    pub transport_seed: u64,
    /// Inclusive limit per delivery, in virtual time units.
    pub max_delay: u32,
    /// Schedule two independent deliveries of every logical packet.
    pub duplicate: bool,
    /// Reverse send order for packets due at the same virtual instant.
    pub reorder: bool,
    /// Exchange halves every N base ticks. Zero disables exchanges.
    pub swap_every: u64,
    pub fault: Option<FaultV1>,
}

impl Default for ClusterPlanV1 {
    fn default() -> Self {
        Self {
            partitions: 2,
            transport_seed: 0,
            max_delay: 0,
            duplicate: false,
            reorder: false,
            swap_every: 0,
            fault: None,
        }
    }
}

impl ClusterPlanV1 {
    fn validate(self, start: u64, ticks: u64) -> Result<(), ClusterErrorV1> {
        let end = start.checked_add(ticks).ok_or(SimError::TickOverflow)?;
        if !(1..=2).contains(&self.partitions) {
            return Err(ClusterErrorV1::InvalidPlan("partitions must be 1 or 2"));
        }
        if let Some(FaultV1::Drop { tick, worker } | FaultV1::Fail { tick, worker }) = self.fault
            && (worker >= self.partitions || tick <= start || tick > end)
        {
            return Err(ClusterErrorV1::InvalidPlan(
                "fault outside run or worker set",
            ));
        }
        Ok(())
    }

    fn owner(self, world: &World, tick: Tick, cell: &Cell) -> u8 {
        if self.partitions == 1 {
            return 0;
        }
        let width = i64::from(world.width_cells()) * i64::from(world.cell_size().raw());
        let right = i64::from(cell.position.x.raw()) * 2 >= width;
        let swap = self.swap_every != 0 && ((tick.get() - 1) / self.swap_every) % 2 == 1;
        u8::from(right ^ swap)
    }
}

/// All counters include both directions of the virtual link. The transport
/// also exchanges empty acknowledgements on ticks without active VM lanes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClusterReportV1 {
    pub partitions: u8,
    pub initial_tick: u64,
    pub final_tick: u64,
    /// Canonical hash verified against the sequential reference.
    pub state_hash: String,
    /// Number of VM phases with at least one active cell.
    pub vm_rounds: u64,
    /// Execution count by logical worker, including changes in ownership.
    pub vm_lanes: Vec<u64>,
    /// First deliveries accepted by receivers.
    pub delivered: u64,
    /// Scheduled packets (including duplicates) delivered after a delay.
    pub delayed: u64,
    /// Extra deliveries suppressed by receivers.
    pub duplicates: u64,
    /// Queues in which unique packets arrived out of worker order.
    pub reordered: u64,
    pub virtual_time: u64,
}

#[derive(Debug, thiserror::Error, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClusterErrorV1 {
    #[error("invalid cluster plan: {0}")]
    InvalidPlan(&'static str),
    #[error("simulation error: {0}")]
    Simulation(String),
    #[error("{0}")]
    Divergence(Box<DivergenceV1>),
}

impl From<SimError> for ClusterErrorV1 {
    fn from(error: SimError) -> Self {
        match error {
            SimError::VirtualCluster(detail) => Self::Divergence(detail),
            other => Self::Simulation(other.to_string()),
        }
    }
}

pub(super) struct Cluster {
    plan: ClusterPlanV1,
    report: ClusterReportV1,
    rng: Pcg32,
}

impl StepProbe for Cluster {
    fn completed(&mut self, _: StepStage, _: &Simulation) {}

    fn cluster(&mut self) -> Option<Link<'_>> {
        Some(Link::Virtual(self))
    }
}

impl Cluster {
    fn new(plan: ClusterPlanV1, initial: &Simulation) -> Self {
        // A private PCG instance with its own selector, outside the registry
        // of biological streams; it is never passed to simulation code.
        const TRANSPORT_STREAM: u64 = u64::from_le_bytes(*b"virt-net");
        let tick = initial.tick.get();
        Self {
            plan,
            rng: Pcg32::new(plan.transport_seed, TRANSPORT_STREAM),
            report: ClusterReportV1 {
                partitions: plan.partitions,
                initial_tick: tick,
                final_tick: tick,
                state_hash: initial.state_hash_hex(),
                vm_rounds: 0,
                vm_lanes: vec![0; usize::from(plan.partitions)],
                delivered: 0,
                delayed: 0,
                duplicates: 0,
                reordered: 0,
                virtual_time: 0,
            },
        }
    }

    fn step(&mut self, staged: &mut Simulation) -> Result<(), SimError> {
        let rounds = self.report.vm_rounds;
        staged.step_impl(self)?;
        if rounds == self.report.vm_rounds {
            // Even an empty world requires all workers at the barrier.
            self.heartbeat(staged.tick)?;
        }
        Ok(())
    }
}

/// Run a sequential reference and a spatially partitioned execution from
/// one boundary. `ticks` counts additional base ticks. This consumes both
/// private worlds so neither can escape on a failed delivery or comparison.
pub fn compare_v1(
    mut initial: Simulation,
    ticks: u64,
    plan: ClusterPlanV1,
) -> Result<ClusterReportV1, ClusterErrorV1> {
    plan.validate(initial.tick.get(), ticks)?;
    initial.set_execution_runtime(ExecutionRuntime::default())?;
    let origin = initial.to_snapshot_v2_complete(crate::HOST_WORLD_ID)?;
    let mut staged = Simulation::from_snapshot_v2(&origin)?;
    // One lane per canonical task. Spatial ownership replaces CPU buckets.
    staged.set_execution_runtime(ExecutionRuntime::new(1, 1)?)?;
    let mut cluster = Cluster::new(plan, &initial);
    if cluster.report.state_hash != staged.state_hash_hex() {
        return Err(cluster.difference(&initial, &staged, "restore".into()));
    }
    for _ in 0..ticks {
        let rng_before = cluster.rng;
        initial.step()?;
        cluster.step(&mut staged)?;
        let actual = staged.state_hash_hex();
        if initial.state_hash_hex() != actual {
            return Err(diagnostics::first_difference(
                &origin, &initial, &staged, &cluster, rng_before,
            )?);
        }
        // Only a matching complete tick moves the public boundary forward.
        cluster.report.final_tick = staged.tick.get();
        cluster.report.state_hash = actual;
    }
    Ok(cluster.report)
}

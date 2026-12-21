//! Deterministic regional jobs. Transport and clocks stay outside the scheduler.
use super::{SimError, Simulation, StepProbe, StepStage, virtual_cluster};
use crate::ExecutionRuntime;

pub const MAX_REGIONS: u8 = 16;
pub const MAX_PAYLOAD_BYTES: usize = virtual_cluster::MAX_VM_PAYLOAD_BYTES;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RegionPhase {
    Fields,
    GeneVm,
    Physics,
}

#[derive(Clone, Debug)]
pub struct RegionTask {
    pub units: u64,
    pub payload: Vec<u8>,
}

/// A fixed assignment spanning exactly one tick. Entries are in region order.
pub trait RegionExecutor {
    fn partitions(&self) -> u8;
    fn submit(
        &mut self,
        tick: u64,
        phase: RegionPhase,
        tasks: Vec<RegionTask>,
    ) -> Result<Vec<Vec<u8>>, String>;
}

/// A host asks for an assignment on its simulation thread, between ticks.
pub trait RegionSource: Send + Sync {
    fn begin_tick(&self) -> Option<Box<dyn RegionExecutor>>;
}

/// Position and width are expressed in the same units (field grid or Q16.16).
pub fn owner_x(x_raw: i64, width_raw: i64, partitions: u8) -> u8 {
    if partitions < 2 || width_raw <= 0 {
        return 0;
    }
    ((i128::from(x_raw.clamp(0, width_raw - 1)) * i128::from(partitions)) / i128::from(width_raw))
        as u8
}

pub fn execute(
    phase: RegionPhase,
    tick: u64,
    worker: u8,
    task: RegionTask,
) -> Result<Vec<u8>, String> {
    if tick == 0 || worker >= MAX_REGIONS || task.payload.len() > MAX_PAYLOAD_BYTES {
        return Err("invalid regional request".into());
    }
    let bytes = match phase {
        RegionPhase::Fields => super::regional_fields::execute(&task.payload)?,
        RegionPhase::Physics => super::regional_physics::execute(&task.payload)?,
        RegionPhase::GeneVm => {
            let request = virtual_cluster::VmRequestV1 {
                tick,
                worker,
                lanes: task.units.try_into().map_err(|_| "invalid lane count")?,
                payload: task.payload,
            };
            virtual_cluster::execute_vm_request_v1(request)
                .map_err(|e| e.to_string())?
                .payload
        }
    };
    if bytes.len() > MAX_PAYLOAD_BYTES {
        return Err("oversized regional response".into());
    }
    Ok(bytes)
}

struct RegionalStep<'a>(&'a mut dyn RegionExecutor);

impl StepProbe for RegionalStep<'_> {
    fn completed(&mut self, _: StepStage, _: &Simulation) {}

    fn cluster(&mut self) -> Option<virtual_cluster::Link<'_>> {
        Some(virtual_cluster::Link::Regions(self.0))
    }

    fn regions(&mut self) -> Option<&mut dyn RegionExecutor> {
        Some(self.0)
    }
}

impl Simulation {
    // This copy never leaves the simulation thread. Avoid building a persistence
    // DTO and hashing the entire history on each successful distributed tick.
    // An exhaustive constructor forces every new field to be considered here.
    fn recovery_copy(&self) -> Self {
        macro_rules! copy_fields {
            ($($field:ident),* $(,)?) => {
                Self {
                    $($field: self.$field.clone(),)*
                    // This cache is derived from the interned genomes on demand.
                    phenotype_cache: std::sync::Mutex::new(crate::phenotype::PhenotypeCache::new()),
                }
            }
        }
        copy_fields!(
            careers,
            config,
            tick,
            world,
            cells,
            bodies,
            bonds,
            transmission_junctions,
            genomes,
            chemistry,
            catalog,
            components,
            lineage,
            vm_states,
            vm_slot,
            action_buf,
            pending_metabolic,
            divide_requests,
            headings,
            obstructions,
            pending_attach,
            pending_hgt,
            reinforcements,
            tissue,
            reservations,
            organic_fuel,
            organic_detritus,
            weighted_matter_sum,
            stream_simulation,
            rng_mutation,
            replay,
            metrics,
            last_metrics,
            counters,
            vm_instructions_u128,
            instruction_counts,
            initial_matter_raw,
            initial_energy_pool_raw,
            heat_raw,
            external_energy_input_raw,
            external_matter_input_raw,
            matter_decay_sink_raw,
            last_chemistry_report,
            capture_plan,
            tick_capture,
            gas_activity,
            activity,
            runtime,
        )
    }

    /// Keep a private recovery point only while remote execution is active.
    /// Decoding a bad worker result must never expose an uncommitted frame.
    pub fn step_regions(&mut self, executor: &mut dyn RegionExecutor) -> Result<(), SimError> {
        if !(1..=MAX_REGIONS).contains(&executor.partitions()) {
            return Err(SimError::Invariant("invalid region count"));
        }
        let backup = self.recovery_copy();
        let runtime = self.execution_runtime();
        self.set_execution_runtime(ExecutionRuntime::new(1, 1)?)?;
        let result = self.step_impl(&mut RegionalStep(executor));
        if result.is_err() {
            *self = backup;
        }
        self.set_execution_runtime(runtime)?;
        result
    }
}

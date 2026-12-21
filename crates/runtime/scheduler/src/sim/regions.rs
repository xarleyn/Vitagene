//! Deterministic regional jobs. Transport and clocks stay outside the scheduler.
use super::{SimError, Simulation, StepProbe, StepStage, virtual_cluster};
use crate::ExecutionRuntime;

pub const MAX_GRID_SIDE: u8 = 7;
pub const MAX_REGIONS: u8 = MAX_GRID_SIDE * MAX_GRID_SIDE;
pub const MAX_STRIPS: u8 = 16;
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
    /// Zero for legacy strips, otherwise the odd side length of a square grid.
    fn grid_side(&self) -> u8 {
        0
    }
    /// Begin from the last committed tick. A failed step never calls commit.
    fn start_tick(&mut self, _previous: u64) {}
    fn commit_tick(&mut self, _tick: u64) {}
    fn submit(
        &mut self,
        tick: u64,
        phase: RegionPhase,
        tasks: Vec<RegionTask>,
    ) -> Result<Vec<Vec<u8>>, String>;
}

/// Slot 0 is the host. Adding a ring never changes the indices of existing
/// sites relative to the centre. Each perimeter is numbered in row order.
pub fn grid_owner(col: u8, row: u8, side: u8) -> u8 {
    if side == 0 || side > MAX_GRID_SIDE || side.is_multiple_of(2) || col >= side || row >= side {
        return 0;
    }
    let mid = side / 2;
    let r = col.abs_diff(mid).max(row.abs_diff(mid));
    if r == 0 {
        return 0;
    }
    let edge = 2 * r;
    let x = col + r - mid;
    let y = row + r - mid;
    let index = if y == 0 {
        x
    } else if y == edge {
        3 * edge - 1 + x
    } else {
        edge + 1 + 2 * (y - 1) + u8::from(x == edge)
    };
    (edge - 1).pow(2) + index
}

pub fn owner_xy(x: i64, y: i64, width: i64, height: i64, partitions: u8, side: u8) -> u8 {
    if side == 0 {
        return owner_x(x, width, partitions);
    }
    grid_owner(owner_x(x, width, side), owner_x(y, height, side), side)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RegionWorld {
    pub world: vitagene_protocol::WorldId,
    pub branch: vitagene_protocol::BranchId,
    pub epoch: u64,
}

/// A host asks for an assignment on its simulation thread, between ticks.
pub trait RegionSource: Send + Sync {
    /// Activate the persisted territory, without changing simulation data.
    fn set_territory(&self, _side: u8) {}
    fn begin_tick(&self) -> Option<Box<dyn RegionExecutor>>;
    fn begin_world_tick(&self, _world: RegionWorld) -> Option<Box<dyn RegionExecutor>> {
        self.begin_tick()
    }
}

/// Distinguish split field bands and the two physics exchanges.
pub fn resident_part(phase: RegionPhase, request: &[u8]) -> u32 {
    match phase {
        RegionPhase::Fields => super::regional_fields::resident_band(request).unwrap_or(u32::MAX),
        RegionPhase::Physics => request
            .first_chunk()
            .copied()
            .map(u32::from_le_bytes)
            .unwrap_or(0),
        RegionPhase::GeneVm => 0,
    }
}

/// Seed the next input with the last result, before authoritative corrections.
pub fn resident_base(phase: RegionPhase, request: &[u8], reply: &[u8]) -> Option<Vec<u8>> {
    match phase {
        RegionPhase::Fields => super::regional_fields::resident_base(request, reply),
        RegionPhase::GeneVm => super::virtual_cluster::resident_base(request, reply),
        RegionPhase::Physics => super::regional_physics::resident_base(request, reply),
    }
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
    execute_retained(phase, tick, worker, &task)
}

/// Keep the input available for updating a resident image without cloning it.
pub fn execute_retained(
    phase: RegionPhase,
    tick: u64,
    worker: u8,
    task: &RegionTask,
) -> Result<Vec<u8>, String> {
    if tick == 0 || worker >= MAX_REGIONS || task.payload.len() > MAX_PAYLOAD_BYTES {
        return Err("invalid regional request".into());
    }
    let bytes = match phase {
        RegionPhase::Fields => super::regional_fields::execute(&task.payload)?,
        RegionPhase::Physics => super::regional_physics::execute(&task.payload)?,
        RegionPhase::GeneVm => {
            let lanes = task.units.try_into().map_err(|_| "invalid lane count")?;
            virtual_cluster::execute_payload(tick, worker, lanes, &task.payload)
                .map_err(|e| format!("{e:?}"))?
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
        let side = executor.grid_side();
        let valid = match side {
            0 => (1..=MAX_STRIPS).contains(&executor.partitions()),
            3 | 5 | 7 => {
                executor.partitions() == side * side
                    && self.world.width_cells().is_multiple_of(u32::from(side))
                    && self.world.height_cells().is_multiple_of(u32::from(side))
            }
            _ => false,
        };
        if !valid {
            return Err(SimError::Invariant("invalid region count"));
        }
        let backup = self.recovery_copy();
        let runtime = self.execution_runtime();
        self.set_execution_runtime(ExecutionRuntime::new(1, 1)?)?;
        executor.start_tick(self.tick.get());
        let result = self.step_impl(&mut RegionalStep(executor));
        if result.is_err() {
            *self = backup;
        }
        self.set_execution_runtime(runtime)?;
        if result.is_ok() {
            executor.commit_tick(self.tick.get());
        }
        result
    }
}

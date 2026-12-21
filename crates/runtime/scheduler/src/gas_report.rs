//! Gas observations in complete base-tick intervals. Only the observer
//! stores window data. The same observer serves the desktop and headless.
use crate::{GasBite, GasFailure, GasFlow, REACTION_PHOTOOXIDATION, Simulation};
use std::sync::Arc;
use vitagene_core::CellId;
use vitagene_metabolism::{
    REACTION_DECOMPOSITION, REACTION_DETOXIFICATION, REACTION_DIGESTION, REACTION_PHOTOSYNTHESIS,
};
use vitagene_world::FieldChannel;

/// Spatial aggregation of the inspector, independent of simulation chunks.
pub const GAS_TILE_SIZE: u32 = 8;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GasRegion {
    pub oxygen_raw: i64,
    pub carbon_dioxide_raw: i64,
    pub oxygen_inflow_raw: i64,
    pub carbon_dioxide_inflow_raw: i64,
    pub produced_raw: i64,
    pub consumed_raw: i64,
    pub detritus_raw: i64,
    /// X in the water at the end of the interval, excluding intracellular stores.
    pub toxins_raw: i64,
    /// X taken from the water, counted where the cell absorbed it.
    pub toxin_absorbed_raw: i64,
    /// X converted to intracellular N during the interval, at the reaction site.
    pub detoxified_raw: i64,
    /// X oxidized in the water; excludes all cellular conversion.
    pub photooxidized_raw: i64,
    pub returned_nutrients_raw: i64,
    pub grazed_raw: i64,
    pub shortages: u64,
    pub last_failure: Option<GasFailure>,
    pub producer: Option<CellId>,
    pub eater: Option<CellId>,
    pub scavenger: Option<CellId>,
}

impl GasRegion {
    fn account(&mut self, flow: &GasFlow) {
        if let Some(reason) = flow.failure {
            self.last_failure = Some(reason);
            self.shortages += u64::from(reason == GasFailure::Oxygen);
            return;
        }
        if flow.reaction_id == REACTION_PHOTOSYNTHESIS {
            self.produced_raw += flow.amount_raw;
            self.producer = flow.cell_id;
        } else {
            self.consumed_raw += flow.amount_raw;
            if flow.reaction_id == REACTION_DETOXIFICATION {
                self.detoxified_raw += flow.amount_raw;
            }
            if flow.reaction_id == REACTION_PHOTOOXIDATION {
                self.photooxidized_raw += flow.amount_raw;
            }
            if matches!(
                flow.reaction_id,
                REACTION_DIGESTION | REACTION_DECOMPOSITION | REACTION_PHOTOOXIDATION
            ) {
                self.returned_nutrients_raw += flow.amount_raw;
                if flow.cell_id.is_some() {
                    self.scavenger = flow.cell_id;
                }
            }
        }
    }

    fn graze(&mut self, bite: &GasBite) {
        let taken = bite.fuel_raw + bite.biomass_raw + bite.membrane_raw;
        if taken > 0 {
            self.grazed_raw += taken;
            self.eater = Some(bite.eater);
        }
    }

    fn set_stocks(&mut self, start: Stocks, end: Stocks) {
        self.oxygen_raw = end.oxygen;
        self.carbon_dioxide_raw = end.carbon;
        self.detritus_raw = end.detritus;
        self.toxins_raw = end.toxins;
        let net = self.produced_raw - self.consumed_raw;
        self.oxygen_inflow_raw = end.oxygen - start.oxygen - net;
        self.carbon_dioxide_inflow_raw = end.carbon - start.carbon + net;
    }
}

/// Stock at end_tick, with gross flux over (start_tick, end_tick].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GasReport {
    pub start_tick: u64,
    pub end_tick: u64,
    pub width: u32,
    pub height: u32,
    pub cell_size_raw: i32,
    pub tile_size: u32,
    pub photooxidation_enabled: bool,
    pub total: GasRegion,
    pub regions: Vec<GasRegion>,
}

impl GasReport {
    fn index(&self, x: u32, y: u32) -> usize {
        (y / self.tile_size * self.width.div_ceil(self.tile_size) + x / self.tile_size) as usize
    }

    pub fn region(&self, x: u32, y: u32) -> Option<&GasRegion> {
        if x >= self.width || y >= self.height {
            return None;
        }
        self.regions.get(self.index(x, y))
    }
}

#[derive(Clone, Copy, Default)]
struct Stocks {
    oxygen: i64,
    carbon: i64,
    detritus: i64,
    toxins: i64,
}

fn stocks(sim: &Simulation, report: &GasReport) -> (Stocks, Vec<Stocks>) {
    let fields = sim.world().fields();
    let oxygen = fields.current(FieldChannel::Oxygen);
    let carbon = fields.current(FieldChannel::CarbonDioxide);
    let toxins = fields.current(FieldChannel::Toxins);
    let mut regions = vec![Stocks::default(); report.regions.len()];
    let width = report.width as usize;
    for (offset, (&o, &c)) in oxygen.iter().zip(carbon).enumerate() {
        let region = &mut regions[report.index((offset % width) as u32, (offset / width) as u32)];
        region.oxygen += i64::from(o.raw());
        region.carbon += i64::from(c.raw());
        region.detritus += sim.organic_detritus()[offset];
        region.toxins += i64::from(toxins[offset].raw());
    }
    let mut total = Stocks::default();
    for r in &regions {
        total.oxygen += r.oxygen;
        total.carbon += r.carbon;
        total.detritus += r.detritus;
        total.toxins += r.toxins;
    }
    (total, regions)
}

/// Fresh on genesis, restore, branch change and external intervention.
pub struct GasMonitor {
    report: GasReport,
    initial: (Stocks, Vec<Stocks>),
    completed: Option<Arc<GasReport>>,
}

impl GasMonitor {
    pub fn new(sim: &Simulation) -> Option<Self> {
        if !sim.config().ruleset.uses_gas_cycle() {
            return None;
        }
        let width = sim.world().width_cells();
        let height = sim.world().height_cells();
        let n = width.div_ceil(GAS_TILE_SIZE) as usize * height.div_ceil(GAS_TILE_SIZE) as usize;
        let report = GasReport {
            start_tick: sim.tick().get(),
            end_tick: sim.tick().get(),
            width,
            height,
            cell_size_raw: sim.world().cell_size().raw(),
            tile_size: GAS_TILE_SIZE,
            photooxidation_enabled: sim.config().ruleset.uses_photooxidation(),
            total: GasRegion::default(),
            regions: vec![GasRegion::default(); n],
        };
        let initial = stocks(sim, &report);
        Some(Self {
            report,
            initial,
            completed: None,
        })
    }

    /// Call once after every successfully completed simulation step.
    pub fn observe(&mut self, sim: &Simulation) {
        let tick = sim.tick().get();
        assert_eq!(
            self.report.end_tick.checked_add(1),
            Some(tick),
            "gas observation gap"
        );
        let report = &mut self.report;
        report.end_tick = tick;
        for flow in &sim.gas_activity().flows {
            let i = report.index(flow.x, flow.y);
            report.regions[i].account(flow);
            report.total.account(flow);
        }
        for uptake in &sim.gas_activity().toxin_uptakes {
            let i = report.index(uptake.x, uptake.y);
            report.regions[i].toxin_absorbed_raw += uptake.amount_raw;
            report.total.toxin_absorbed_raw += uptake.amount_raw;
        }
        for bite in &sim.gas_activity().bites {
            let i = report.index(bite.x, bite.y);
            report.regions[i].graze(bite);
            report.total.graze(bite);
        }
        if tick - report.start_tick >= u64::from(sim.config().cadence.base_hz) {
            let end = stocks(sim, report);
            self.completed = Some(self.finish(&end));
            self.initial = end;
            self.report.start_tick = tick;
            self.report.total = GasRegion::default();
            self.report.regions.fill(GasRegion::default());
        }
    }

    fn finish(&self, end: &(Stocks, Vec<Stocks>)) -> Arc<GasReport> {
        let mut report = self.report.clone();
        report.total.set_stocks(self.initial.0, end.0);
        for ((region, start), end) in report.regions.iter_mut().zip(&self.initial.1).zip(&end.1) {
            region.set_stocks(*start, *end);
        }
        Arc::new(report)
    }

    /// Reading does not end the interval. Frame loss never drops a transaction.
    pub fn report(&self, sim: &Simulation) -> Arc<GasReport> {
        if let Some(last) = &self.completed
            && last.end_tick == self.report.end_tick
        {
            return Arc::clone(last);
        }
        self.finish(&stocks(sim, &self.report))
    }
}

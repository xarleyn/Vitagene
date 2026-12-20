//! ADR-0034. Gas inventories and observation of completed actions. None of
//! the event data is an input to a rule, a sensor or a checkpoint.
use crate::Simulation;
use vitagene_core::CellId;
use vitagene_world::FieldChannel;

/// Environmental X + O2 -> N + CO2 (ADR-0037), outside the cell reaction catalog.
pub const REACTION_PHOTOOXIDATION: u8 = 9;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GasFailure {
    Oxygen,
    CarbonDioxide,
    GasCapacity,
    Reaction,
    Temperature,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GasFlow {
    /// None for abiotic mineralization.
    pub cell_id: Option<CellId>,
    pub x: u32,
    pub y: u32,
    pub reaction_id: u8,
    /// Non-negative converted gas equivalents in Q16.16. Zero on failure.
    pub amount_raw: i64,
    pub failure: Option<GasFailure>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GasBite {
    pub x: u32,
    pub y: u32,
    pub eater: CellId,
    pub donor: CellId,
    pub fuel_raw: i64,
    pub biomass_raw: i64,
    pub membrane_raw: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ToxinUptake {
    pub x: u32,
    pub y: u32,
    pub amount_raw: i64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GasActivity {
    /// Gross environmental D -> X before photooxidation this tick (ADR-0040).
    pub seasonal_toxin_raw: i64,
    /// Actual uptake of local detritus into cells, excluding mineralization.
    pub detritus_absorbed_raw: i64,
    /// X taken from the field this tick, independent of successful detoxification.
    pub toxin_absorbed_raw: i64,
    pub toxin_uptakes: Vec<ToxinUptake>,
    pub flows: Vec<GasFlow>,
    pub bites: Vec<GasBite>,
}

impl GasActivity {
    pub(crate) fn clear(&mut self) {
        self.seasonal_toxin_raw = 0;
        self.detritus_absorbed_raw = 0;
        self.toxin_absorbed_raw = 0;
        self.toxin_uptakes.clear();
        self.flows.clear();
        self.bites.clear();
    }

    pub(crate) fn record(
        &mut self,
        cell_id: Option<CellId>,
        x: u32,
        y: u32,
        reaction_id: u8,
        amount_raw: i64,
        failure: Option<GasFailure>,
    ) {
        self.flows.push(GasFlow {
            cell_id,
            x,
            y,
            reaction_id,
            amount_raw,
            failure,
        });
    }

    pub(crate) fn record_bite(
        &mut self,
        eater: CellId,
        donor: CellId,
        fuel_raw: i64,
        biomass_raw: i64,
        membrane_raw: i64,
        (x, y): (u32, u32),
    ) {
        self.bites.push(GasBite {
            x,
            y,
            eater,
            donor,
            fuel_raw,
            biomass_raw,
            membrane_raw,
        });
    }
}

/// Exact, signed inventories in raw quanta. External edits separate closed
/// intervals. Compare the inventory before and after each such edit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GasInventory {
    pub oxygen_raw: i64,
    pub carbon_dioxide_raw: i64,
    pub nutrients_raw: i64,
    pub organic_raw: i64,
}

impl GasInventory {
    pub fn closed_sums(self) -> [i128; 3] {
        let u = i128::from(self.organic_raw);
        let c = i128::from(self.carbon_dioxide_raw);
        [
            i128::from(self.nutrients_raw) + u,
            c + u,
            i128::from(self.oxygen_raw) + c,
        ]
    }
}

impl Simulation {
    /// Events for the last completed base tick. Empty on restore.
    pub fn gas_activity(&self) -> &GasActivity {
        &self.gas_activity
    }

    /// Independent of the event stream and of the cell's local view.
    pub fn gas_inventory(&self) -> Option<GasInventory> {
        self.config.ruleset.uses_gas_cycle().then(|| {
            let audit = self.audit();
            let nutrients_raw = audit.matter_by_resource[0];
            GasInventory {
                oxygen_raw: self.world.field_total_raw(FieldChannel::Oxygen),
                carbon_dioxide_raw: self.world.field_total_raw(FieldChannel::CarbonDioxide),
                nutrients_raw,
                organic_raw: audit.matter_total_raw - nutrients_raw,
            }
        })
    }
}

//! Matter, potential, and energy ledgers plus transition audits.
//!
//! # Conservation model
//!
//! * Matter is tracked per [`ResourceKind`] across buckets (`fields`, `cells`,
//!   `detritus`, `transport`, `pending`). Reactions transmute one resource
//!   kind into another, so per-channel deltas are reported in
//!   [`AuditReport::channels`], while total matter mass must be unchanged in
//!   a closed world (`total_matter_imbalance_raw == 0`).
//! * Energy pool `U = E_free + P_matter + E_transport + E_reserved`; the
//!   cumulative ledger identity is
//!   `initial_pool + external_input = final_pool + heat + export`.
//! * Light is an external energy input only when a photosynthesis reaction
//!   executes; it is never counted as matter.

use vitagene_cell::units::{Q_RAW, potential_from_weighted_matter};
use vitagene_cell::{CellStore, PhenotypeMechanicsConfig};

use crate::env::TestEnvironment;
use crate::resource::ResourceKind;

/// Global matter distribution snapshot in raw Q16.16 `q` units.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatterLedger {
    /// Environment field pools (`N`, `X`, local `F`, ...), indexed by resource.
    pub fields: [i64; ResourceKind::COUNT],
    /// Cell pools across all cells, indexed by resource.
    pub cells: [i64; ResourceKind::COUNT],
    /// Detritus pools (raw `D` in `TestEnvironment`), indexed by resource.
    pub detritus: [i64; ResourceKind::COUNT],
    /// Matter in flight/between pools, indexed by resource.
    pub transport: [i64; ResourceKind::COUNT],
    /// Pending/reserved matter not yet committed to a bucket, indexed by
    /// resource. Cell replication reserves stay inside `cells` and are not
    /// duplicated here.
    pub pending: [i64; ResourceKind::COUNT],
}

impl Default for MatterLedger {
    fn default() -> Self {
        Self::new()
    }
}

impl MatterLedger {
    /// Creates zeroed totals.
    pub const fn new() -> Self {
        Self {
            fields: [0; ResourceKind::COUNT],
            cells: [0; ResourceKind::COUNT],
            detritus: [0; ResourceKind::COUNT],
            transport: [0; ResourceKind::COUNT],
            pending: [0; ResourceKind::COUNT],
        }
    }

    /// Builds a snapshot using the default wall mass configuration.
    /// Use [`Self::from_world_with_config`] for custom phenotype mechanics.
    pub fn from_world(cells: &CellStore, env: &TestEnvironment) -> Self {
        Self::from_world_with_config(cells, env, &PhenotypeMechanicsConfig::default())
    }

    /// Builds a snapshot with the built wall counted once as membrane matter.
    ///
    /// Environment `Detritus` maps to the `detritus` bucket; all other local
    /// resources map to `fields`.
    pub fn from_world_with_config(
        cells: &CellStore,
        env: &TestEnvironment,
        phenotype: &PhenotypeMechanicsConfig,
    ) -> Self {
        let mut ledger = Self::new();
        for cell in cells.iter() {
            for resource in ResourceKind::ALL {
                ledger.add_cells_raw(resource, i64::from(resource.cell_raw(cell)));
            }
            ledger.add_cells_raw(ResourceKind::Membrane, cell.envelope_mass_raw(phenotype));
        }
        for resource in ResourceKind::ALL {
            let idx = resource.index();
            let amount = env.local_raw(resource);
            if resource == ResourceKind::Detritus {
                ledger.detritus[idx] += amount;
            } else {
                ledger.fields[idx] += amount;
            }
        }
        ledger
    }

    /// Total amount of `resource` across every bucket (raw Q16.16 q).
    pub fn total_for(&self, resource: ResourceKind) -> i64 {
        let idx = resource.index();
        self.fields[idx]
            .saturating_add(self.cells[idx])
            .saturating_add(self.detritus[idx])
            .saturating_add(self.transport[idx])
            .saturating_add(self.pending[idx])
    }

    /// Totals of all resource kinds (raw Q16.16 q).
    pub fn channel_totals(&self) -> [i64; ResourceKind::COUNT] {
        let mut totals = [0i64; ResourceKind::COUNT];
        for resource in ResourceKind::ALL {
            totals[resource.index()] = self.total_for(resource);
        }
        totals
    }

    /// Total matter mass across all resources and buckets (raw Q16.16 q).
    pub fn total_matter_raw(&self) -> i64 {
        self.channel_totals().into_iter().sum()
    }

    /// Adds raw matter to the `fields` bucket.
    pub fn add_fields_raw(&mut self, resource: ResourceKind, delta_raw: i64) {
        let slot = &mut self.fields[resource.index()];
        *slot = slot.saturating_add(delta_raw);
    }

    /// Adds raw matter to the `cells` bucket.
    pub fn add_cells_raw(&mut self, resource: ResourceKind, delta_raw: i64) {
        let slot = &mut self.cells[resource.index()];
        *slot = slot.saturating_add(delta_raw);
    }

    /// Adds raw matter to the `detritus` bucket.
    pub fn add_detritus_raw(&mut self, resource: ResourceKind, delta_raw: i64) {
        let slot = &mut self.detritus[resource.index()];
        *slot = slot.saturating_add(delta_raw);
    }

    /// Adds raw matter to the `transport` bucket.
    pub fn add_transport_raw(&mut self, resource: ResourceKind, delta_raw: i64) {
        let slot = &mut self.transport[resource.index()];
        *slot = slot.saturating_add(delta_raw);
    }

    /// Adds raw matter to the `pending` bucket.
    pub fn add_pending_raw(&mut self, resource: ResourceKind, delta_raw: i64) {
        let slot = &mut self.pending[resource.index()];
        *slot = slot.saturating_add(delta_raw);
    }
}

/// Chemical potential of the world's matter stock, in raw energy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PotentialLedger {
    /// Aggregate matter per resource in raw Q16.16 `q`.
    pub matter_raw: [i64; ResourceKind::COUNT],
}

impl Default for PotentialLedger {
    fn default() -> Self {
        Self::new()
    }
}

impl PotentialLedger {
    /// Creates a zeroed potential ledger.
    pub const fn new() -> Self {
        Self {
            matter_raw: [0; ResourceKind::COUNT],
        }
    }

    /// Creates a potential ledger from aggregate per-resource matter totals.
    pub const fn from_kind_totals(totals: [i64; ResourceKind::COUNT]) -> Self {
        Self { matter_raw: totals }
    }

    /// Creates a potential ledger matching a [`MatterLedger`] (all buckets
    /// summed per resource; reserves counted once).
    pub fn from_matter_ledger(matter: &MatterLedger) -> Self {
        Self {
            matter_raw: matter.channel_totals(),
        }
    }

    /// Aggregate matter of `resource` (raw q).
    pub const fn matter_raw_for(&self, resource: ResourceKind) -> i64 {
        self.matter_raw[resource.index()]
    }

    /// Sets aggregate matter of `resource` (raw q).
    pub fn set_matter_raw(&mut self, resource: ResourceKind, raw: i64) {
        self.matter_raw[resource.index()] = raw;
    }

    /// Adds `delta_raw` to aggregate matter of `resource`.
    pub fn add_matter_raw(&mut self, resource: ResourceKind, delta_raw: i64) {
        let slot = &mut self.matter_raw[resource.index()];
        *slot = slot.saturating_add(delta_raw);
    }

    /// Potential of `resource` in raw energy.
    pub const fn potential_for(&self, resource: ResourceKind) -> i64 {
        resource.potential_raw(self.matter_raw_for(resource))
    }

    /// Total chemical potential in raw energy. Round only after combining all
    /// resources, so fractional contributions survive transfers between pools.
    pub fn total_raw(&self) -> i64 {
        let weighted = ResourceKind::ALL
            .into_iter()
            .map(|resource| {
                i128::from(self.matter_raw_for(resource)) * i128::from(resource.potential_u_per_q())
            })
            .sum();
        potential_from_weighted_matter(weighted)
    }
}

/// Energy stock and cumulative flow ledger (raw Q16.16 energy).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnergyLedger {
    /// Free cell energy `E_free`.
    pub free_energy_raw: i64,
    /// Chemical potential of matter stock `P_matter`.
    pub potential: PotentialLedger,
    /// Energy in transport (raw).
    pub transport_raw: i64,
    /// Reserved/pending energy (raw).
    pub pending_raw: i64,
    /// Cumulative irreversible heat `H` (raw).
    pub heat_raw: i64,
    /// Cumulative external energy input (raw; light, scenario sources).
    pub external_input_raw: i64,
    /// Cumulative exported energy leaving the world (raw).
    pub export_raw: i64,
}

impl Default for EnergyLedger {
    fn default() -> Self {
        Self::new()
    }
}

impl EnergyLedger {
    /// Creates a zeroed ledger.
    pub const fn new() -> Self {
        Self {
            free_energy_raw: 0,
            potential: PotentialLedger::new(),
            transport_raw: 0,
            pending_raw: 0,
            heat_raw: 0,
            external_input_raw: 0,
            export_raw: 0,
        }
    }

    /// Copies current matter totals from `matter` into the potential ledger.
    pub fn sync_matter(&mut self, matter: &MatterLedger) {
        self.potential = PotentialLedger::from_matter_ledger(matter);
    }

    /// Total chemical potential `P_matter` in raw energy.
    pub fn potential_raw(&self) -> i64 {
        self.potential.total_raw()
    }

    /// World energy pool `U = E_free + P_matter + E_transport + E_reserved`.
    pub fn pool_total_raw(&self) -> i64 {
        self.free_energy_raw
            .saturating_add(self.potential_raw())
            .saturating_add(self.transport_raw)
            .saturating_add(self.pending_raw)
    }

    /// Records irreversible heat (raw).
    pub fn record_heat(&mut self, heat_raw: i64) {
        self.heat_raw = self.heat_raw.saturating_add(heat_raw);
    }

    /// Records external energy input (raw).
    pub fn record_external_input(&mut self, input_raw: i64) {
        self.external_input_raw = self.external_input_raw.saturating_add(input_raw);
    }

    /// Records exported energy (raw).
    pub fn record_export(&mut self, export_raw: i64) {
        self.export_raw = self.export_raw.saturating_add(export_raw);
    }

    /// Ledger residual for a run starting with `initial_pool_raw`:
    /// `initial + external - final_pool - heat - export`; zero means exact
    /// conservation.
    pub fn conservation_residual_raw(&self, initial_pool_raw: i64) -> i64 {
        initial_pool_raw
            .saturating_add(self.external_input_raw)
            .saturating_sub(self.pool_total_raw())
            .saturating_sub(self.heat_raw)
            .saturating_sub(self.export_raw)
    }
}

/// Per-resource channel audit for one transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelAudit {
    /// Resource kind.
    pub kind: ResourceKind,
    /// Aggregate matter before the transition (raw q).
    pub before_raw: i64,
    /// Aggregate matter after the transition (raw q).
    pub after_raw: i64,
    /// Net channel change `after - before` (raw q). Reactions legitimately
    /// transmute resources, so individual channels need not be zero; total
    /// mass imbalance must be zero in a closed world.
    pub imbalance_raw: i64,
}

/// Energy audit for one transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnergyAudit {
    /// Energy pool before the transition (raw).
    pub before_pool_raw: i64,
    /// External energy added during the transition (raw).
    pub external_in_raw: i64,
    /// Energy pool after the transition (raw).
    pub after_pool_raw: i64,
    /// Heat generated during the transition (raw).
    pub heat_raw: i64,
    /// Energy exported during the transition (raw).
    pub export_raw: i64,
    /// `before + external_in - after - heat - export`; zero if conserved.
    pub imbalance_raw: i64,
}

impl EnergyAudit {
    /// Returns `true` when the energy balance closes exactly.
    pub const fn is_balanced(&self) -> bool {
        self.imbalance_raw == 0
    }
}

/// Matter + energy audit report for a transition between two snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditReport {
    /// Per-resource channel deltas.
    pub channels: [ChannelAudit; ResourceKind::COUNT],
    /// Total matter before (raw q).
    pub total_matter_before_raw: i64,
    /// Total matter after (raw q).
    pub total_matter_after_raw: i64,
    /// `after - before` total matter; zero in a closed world.
    pub total_matter_imbalance_raw: i64,
    /// Energy balance summary.
    pub energy: EnergyAudit,
}

impl AuditReport {
    /// Builds a report from before/after matter and energy snapshots.
    pub fn between(
        before_matter: &MatterLedger,
        after_matter: &MatterLedger,
        before_energy: &EnergyLedger,
        after_energy: &EnergyLedger,
    ) -> Self {
        let channels = std::array::from_fn(|index| {
            let kind = ResourceKind::ALL[index];
            let before_raw = before_matter.total_for(kind);
            let after_raw = after_matter.total_for(kind);
            ChannelAudit {
                kind,
                before_raw,
                after_raw,
                imbalance_raw: after_raw.saturating_sub(before_raw),
            }
        });
        let total_before = before_matter.total_matter_raw();
        let total_after = after_matter.total_matter_raw();
        let before_pool_raw = before_energy.pool_total_raw();
        let after_pool_raw = after_energy.pool_total_raw();
        let external_in_raw = after_energy
            .external_input_raw
            .saturating_sub(before_energy.external_input_raw);
        let heat_raw = after_energy.heat_raw.saturating_sub(before_energy.heat_raw);
        let export_raw = after_energy
            .export_raw
            .saturating_sub(before_energy.export_raw);
        let imbalance_raw = before_pool_raw
            .saturating_add(external_in_raw)
            .saturating_sub(after_pool_raw)
            .saturating_sub(heat_raw)
            .saturating_sub(export_raw);
        Self {
            channels,
            total_matter_before_raw: total_before,
            total_matter_after_raw: total_after,
            total_matter_imbalance_raw: total_after.saturating_sub(total_before),
            energy: EnergyAudit {
                before_pool_raw,
                external_in_raw,
                after_pool_raw,
                heat_raw,
                export_raw,
                imbalance_raw,
            },
        }
    }

    /// Returns `true` when total matter mass is conserved.
    pub const fn is_matter_conserved(&self) -> bool {
        self.total_matter_imbalance_raw == 0
    }

    /// Returns `true` when the energy balance closes exactly.
    pub const fn is_energy_conserved(&self) -> bool {
        self.energy.is_balanced()
    }

    /// Returns `true` when both total matter and energy balance close.
    pub const fn is_balanced(&self) -> bool {
        self.is_matter_conserved() && self.is_energy_conserved()
    }

    /// Channel audit for `resource`.
    pub const fn channel(&self, resource: ResourceKind) -> &ChannelAudit {
        &self.channels[resource.index()]
    }
}

/// Rounds raw q to whole q in integer units for display/tests.
pub const fn raw_to_q_floor(raw: i64) -> i64 {
    raw / Q_RAW
}

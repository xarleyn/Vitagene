use super::*;

fn energy_cost_entry(
    category: SimV2EnergyCostCategory,
    spent_raw: i64,
) -> Option<EnergyLedgerCostEntryV1> {
    (spent_raw > 0).then_some(EnergyLedgerCostEntryV1 {
        category,
        spent_raw,
    })
}

impl HostCore {
    pub(crate) fn query_energy_ledger(
        &self,
        _query: &GetEnergyLedgerQueryV1,
    ) -> Result<EnergyLedgerViewV1, SimV2ErrorV1> {
        self.charge_query_work_v2((self.sim.cells().len() as u64).saturating_add(1))?;
        let audit = self.sim.audit();
        let counters = self.sim.counters();
        let matter_by_resource: Vec<EnergyLedgerResourceV1> = audit
            .matter_by_resource
            .iter()
            .enumerate()
            .map(|(index, raw_q)| EnergyLedgerResourceV1 {
                resource_id: index as u8,
                raw_q: *raw_q,
            })
            .collect();
        let spend_by_category: Vec<EnergyLedgerCostEntryV1> = [
            (
                SimV2EnergyCostCategory::VmFuel,
                counters.vm_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::Replication,
                counters.replication_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::Division,
                counters.division_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::Maintenance,
                counters.maintenance_paid_raw,
            ),
            (
                SimV2EnergyCostCategory::Move,
                counters.move_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::Rotate,
                counters.rotate_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::Thrust,
                counters.thrust_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::Attach,
                counters.attach_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::Transfer,
                counters.transfer_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::Emit,
                counters.emit_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::Repair,
                counters.repair_energy_spent_raw,
            ),
            (SimV2EnergyCostCategory::Hgt, counters.hgt_energy_spent_raw),
            (
                SimV2EnergyCostCategory::BondUpkeep,
                counters.bond_upkeep_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::Transmission,
                counters.transmission_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::TransmissionMaintenance,
                counters.transmission_maintenance_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::Plasticity,
                counters.transmission_plasticity_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::Puncture,
                counters.puncture_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::Digest,
                counters.digest_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::Reinforce,
                counters.reinforce_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::ToxinExcretion,
                counters.toxin_excretion_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::Fidelity,
                counters.fidelity_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::Conjugation,
                counters.conjugation_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::EpigenomeInheritance,
                counters.epigenome_inheritance_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::EnvelopeBuild,
                counters.envelope_build_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::EnvelopeMaint,
                counters.envelope_maint_paid_raw,
            ),
            (
                SimV2EnergyCostCategory::EnvelopeRepair,
                counters.envelope_repair_energy_spent_raw,
            ),
            (
                SimV2EnergyCostCategory::PigmentMaint,
                counters.pigment_maint_paid_raw,
            ),
            (
                SimV2EnergyCostCategory::PhysicsHeat,
                counters.physics_heat_raw,
            ),
        ]
        .into_iter()
        .filter_map(|(category, spent_raw)| energy_cost_entry(category, spent_raw))
        .collect();
        let view = EnergyLedgerViewV1 {
            snapshot: self.current_snapshot(),
            live_cells: audit.live_cells,
            matter_by_resource,
            matter_cells_raw: audit.matter_cells_raw,
            matter_fields_raw: audit.matter_fields_raw,
            matter_organic_raw: audit.matter_organic_raw,
            matter_detritus_pool_raw: audit.matter_detritus_pool_raw,
            matter_total_raw: audit.matter_total_raw,
            matter_initial_raw: audit.matter_initial_raw,
            external_matter_input_raw: audit.external_matter_input_raw,
            matter_decay_sink_raw: audit.matter_decay_sink_raw,
            matter_residual_raw: audit.matter_residual_raw,
            cell_free_energy_raw: audit.cell_free_energy_raw,
            potential_raw: audit.potential_raw,
            energy_pool_raw: audit.energy_pool_raw,
            initial_energy_pool_raw: audit.initial_energy_pool_raw,
            external_energy_input_raw: audit.external_energy_input_raw,
            heat_raw: audit.heat_raw,
            energy_residual_raw: audit.energy_residual_raw,
            balanced: audit.balanced,
            spend_by_category,
        };
        view.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid EnergyLedgerViewV1: {error}"),
            )
        })?;
        Ok(view)
    }
}

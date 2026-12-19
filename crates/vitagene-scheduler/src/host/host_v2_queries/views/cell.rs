use super::*;

impl HostCore {
    pub(crate) fn query_cell_vm(
        &self,
        query: &GetCellVmQueryV1,
    ) -> Result<CellVmViewV1, SimV2ErrorV1> {
        let cell_id = CellId::new(query.cell_id);
        let cell = self.sim.cells().get(cell_id).ok_or_else(|| {
            qerr(
                SimErrorCode::NotFound,
                false,
                format!("cell {} not found", query.cell_id),
            )
        })?;
        let genome = self.sim.genomes().get(cell.genome).ok_or_else(|| {
            qerr(
                SimErrorCode::Internal,
                false,
                "cell references a missing genome",
            )
        })?;
        let vm_state = self.sim.vm_state(cell_id).ok_or_else(|| {
            qerr(
                SimErrorCode::NotFound,
                false,
                format!("VM state for cell {} not found", query.cell_id),
            )
        })?;
        let gene_count_usize = genome.genes.len();
        if gene_count_usize > SIM_V2_QUERY_MAX_GENES {
            return Err(qerr(
                SimErrorCode::InvalidPayload,
                false,
                format!(
                    "cell genome has {gene_count_usize} genes, limit is {SIM_V2_QUERY_MAX_GENES}"
                ),
            ));
        }
        self.charge_query_work_v2((gene_count_usize as u64).saturating_add(1))?;
        let gene_count = gene_count_usize as u16;
        let active_mask: Vec<bool> = (0..gene_count_usize)
            .map(|index| {
                vm_state
                    .epigenome
                    .active
                    .get(index)
                    .copied()
                    .unwrap_or(true)
            })
            .collect();
        let inputs = self.sim.sense_inputs(cell_id).unwrap_or_else(|| {
            sense_inputs_for(
                self.sim.world(),
                cell,
                self.sim.tick(),
                self.sim.config().ruleset,
            )
        });
        let mut gene_states = Vec::with_capacity(gene_count_usize);
        let mut promoter_reasons = Vec::with_capacity(gene_count_usize);
        for (index, gene) in genome.genes.iter().enumerate() {
            let active = active_mask.get(index).copied().unwrap_or(false);
            let satisfied = active
                && gene.promoter.is_satisfied(&inputs.channels, &|target| {
                    active_mask.get(target as usize).copied().unwrap_or(false)
                });
            let reason = if !active {
                SimV2PromoterReason::SilencedByEpigenome
            } else if gene.promoter.conditions.is_empty() {
                SimV2PromoterReason::NoConditions
            } else if satisfied {
                match gene.promoter.logic {
                    vitagene_genome::PromoterLogic::All => {
                        SimV2PromoterReason::AllConditionsSatisfied
                    }
                    vitagene_genome::PromoterLogic::Any => {
                        SimV2PromoterReason::AnyConditionSatisfied
                    }
                }
            } else {
                SimV2PromoterReason::ConditionsUnsatisfied
            };
            promoter_reasons.push(reason);
            let state = if !active {
                SimV2GeneState::Silenced
            } else if !satisfied {
                SimV2GeneState::PromoterFalse
            } else if vm_state.active_gene != NO_GENE && usize::from(vm_state.active_gene) == index
            {
                SimV2GeneState::Executing
            } else if vm_state.halted {
                SimV2GeneState::Halted
            } else {
                SimV2GeneState::NotReached
            };
            gene_states.push(state);
        }
        let epigenome_len = gene_count_usize.div_ceil(8);
        let mut epigenome = vec![0u8; epigenome_len];
        for (index, active) in active_mask.iter().enumerate() {
            if *active {
                epigenome[index / 8] |= 1u8 << (index % 8);
            }
        }
        let flags = (if vm_state.flags.eq { 1 } else { 0 })
            | (if vm_state.flags.lt { 2 } else { 0 })
            | (if vm_state.flags.gt { 4 } else { 0 });
        let active_gene = if vm_state.active_gene != NO_GENE
            && usize::from(vm_state.active_gene) < gene_count_usize
        {
            Some(vm_state.active_gene)
        } else {
            None
        };
        let registers = vm_state.registers.to_vec();
        let memory = vm_state.memory.to_vec();
        debug_assert_eq!(registers.len(), SIM_V2_QUERY_REGISTER_COUNT);
        debug_assert_eq!(memory.len(), SIM_V2_QUERY_MEMORY_BYTES);
        let view = CellVmViewV1 {
            snapshot: self.current_snapshot(),
            cell_id: query.cell_id,
            vm_tick: vm_state.tick,
            ip: vm_state.ip,
            active_gene,
            halted: vm_state.halted,
            // VmState does not retain the last tick's StopReason; None is the
            // honest availability value instead of inventing a reason.
            stop_reason: None::<SimV2StopReason>,
            flags,
            registers,
            memory,
            fuel_q16_16: vm_state.fuel.max(0) as u32,
            faults: vm_state.faults,
            last_fault: vm_state.last_fault.map(map_fault_kind),
            gene_count,
            gene_states,
            promoter_reasons,
            epigenome,
        };
        view.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid CellVmViewV1: {error}"),
            )
        })?;
        Ok(view)
    }
}

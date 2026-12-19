use super::*;

type GenomeKey = (u32, [u8; 32]);

struct PendingCellRow {
    cell_id: u64,
    genome_key: GenomeKey,
    phenotype_digest: [u8; 32],
}

impl HostCore {
    pub(crate) fn query_phenotype(
        &self,
        query: &GetPhenotypeQueryV1,
    ) -> Result<PhenotypeResultV1, SimV2ErrorV1> {
        self.charge_query_work_v2(1)?;
        let result = match &query.target {
            PhenotypeTargetV1::Genome(genome_ref) => {
                let genome_id = self.find_genome_id(genome_ref).ok_or_else(|| {
                    qerr(
                        SimErrorCode::NotFound,
                        false,
                        "genome not found in interned store",
                    )
                })?;
                let entry = self.sim.cached_phenotype(genome_id).ok_or_else(|| {
                    qerr(
                        SimErrorCode::Internal,
                        false,
                        "interned genome missing from genome store",
                    )
                })?;
                PhenotypeResultV1 {
                    snapshot: self.current_snapshot(),
                    genome: genome_ref.clone(),
                    cell_id: None,
                    cassette_present: entry.cassette_present,
                    phenotype: entry.visual,
                }
            }
            PhenotypeTargetV1::Cell { cell_id } => {
                let id = CellId::new(*cell_id);
                let cell = self.sim.cells().get(id).ok_or_else(|| {
                    qerr(
                        SimErrorCode::NotFound,
                        false,
                        format!("cell {cell_id} not found"),
                    )
                })?;
                let entry = self.sim.cached_phenotype(cell.genome).ok_or_else(|| {
                    qerr(
                        SimErrorCode::Internal,
                        false,
                        "cell references a missing genome",
                    )
                })?;
                let genome = self.genome_ref(cell.genome).ok_or_else(|| {
                    qerr(
                        SimErrorCode::Internal,
                        false,
                        "cell references a missing genome",
                    )
                })?;
                PhenotypeResultV1 {
                    snapshot: self.current_snapshot(),
                    genome,
                    cell_id: Some(*cell_id),
                    cassette_present: entry.cassette_present,
                    phenotype: entry.visual,
                }
            }
        };
        result.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid PhenotypeResultV1: {error}"),
            )
        })?;
        Ok(result)
    }

    pub(crate) fn query_phenotype_table(
        &self,
        _query: &GetPhenotypeTableQueryV1,
    ) -> Result<PhenotypeTableV1, SimV2ErrorV1> {
        let cell_count = self.sim.cells().len();
        self.charge_query_work_v2((cell_count as u64).saturating_add(1))?;
        if cell_count > SIM_V2_QUERY_MAX_PHENOTYPE_TABLE_CELLS {
            return Err(qerr(
                SimErrorCode::QuotaExceeded,
                false,
                format!(
                    "phenotype table covers {cell_count} live cells, limit is {SIM_V2_QUERY_MAX_PHENOTYPE_TABLE_CELLS}"
                ),
            ));
        }
        let mut cache = self.sim.lock_phenotype_cache();
        let mut genome_refs: BTreeMap<GenomeId, GenomeRefV1> = BTreeMap::new();
        let mut genome_keys: BTreeMap<GenomeId, GenomeKey> = BTreeMap::new();
        let mut phenotypes: BTreeMap<[u8; 32], VisualPhenotypeV1> = BTreeMap::new();
        let mut cell_rows: Vec<PendingCellRow> = Vec::with_capacity(cell_count);
        for cell in self.sim.cells().iter() {
            let entry = cache
                .resolve(&self.sim.genomes, cell.genome)
                .ok_or_else(|| {
                    qerr(
                        SimErrorCode::Internal,
                        false,
                        "cell references a missing genome",
                    )
                })?;
            let genome_ref = if let Some(existing) = genome_refs.get(&cell.genome) {
                existing.clone()
            } else {
                let reference = self.genome_ref(cell.genome).ok_or_else(|| {
                    qerr(
                        SimErrorCode::Internal,
                        false,
                        "cell references a missing genome",
                    )
                })?;
                genome_keys.insert(cell.genome, (reference.isa_version, reference.digest.0));
                genome_refs.insert(cell.genome, reference.clone());
                reference
            };
            let digest = entry.visual.phenotype_digest;
            match phenotypes.get(&digest) {
                Some(existing) if *existing == entry.visual => {}
                Some(_) => {
                    return Err(qerr(
                        SimErrorCode::Internal,
                        false,
                        "phenotype digest collision with different visual phenotype",
                    ));
                }
                None => {
                    phenotypes.insert(digest, entry.visual);
                }
            }
            cell_rows.push(PendingCellRow {
                cell_id: cell.id.raw(),
                genome_key: (genome_ref.isa_version, genome_ref.digest.0),
                phenotype_digest: digest,
            });
        }
        drop(cache);

        let sorted_genomes: BTreeMap<GenomeKey, GenomeRefV1> = genome_keys
            .iter()
            .filter_map(|(id, key)| genome_refs.get(id).map(|genome| (*key, genome.clone())))
            .collect();
        let mut genome_slots: BTreeMap<GenomeKey, u16> = BTreeMap::new();
        let mut genomes = Vec::with_capacity(sorted_genomes.len());
        for (slot, (key, genome)) in sorted_genomes.into_iter().enumerate() {
            let slot_u16 = u16::try_from(slot).map_err(|_| {
                qerr(
                    SimErrorCode::QuotaExceeded,
                    false,
                    "phenotype table has too many genome slots",
                )
            })?;
            genome_slots.insert(key, slot_u16);
            genomes.push(GenomeSlotV1 {
                slot: slot_u16,
                genome,
            });
        }

        let mut phenotype_slots: BTreeMap<[u8; 32], u16> = BTreeMap::new();
        let mut palette = Vec::with_capacity(phenotypes.len());
        for (slot, (digest, phenotype)) in phenotypes.into_iter().enumerate() {
            let slot_u16 = u16::try_from(slot).map_err(|_| {
                qerr(
                    SimErrorCode::QuotaExceeded,
                    false,
                    "phenotype table has too many palette slots",
                )
            })?;
            phenotype_slots.insert(digest, slot_u16);
            palette.push(PhenotypeSlotV1 {
                slot: slot_u16,
                color_index: visual_phenotype_color_index(phenotype.rgb8),
                phenotype,
            });
        }

        cell_rows.sort_by_key(|row| row.cell_id);
        let mut cells = Vec::with_capacity(cell_rows.len());
        for row in cell_rows {
            let genome_slot = *genome_slots.get(&row.genome_key).ok_or_else(|| {
                qerr(
                    SimErrorCode::Internal,
                    false,
                    "phenotype table lost a genome slot",
                )
            })?;
            let phenotype_slot = *phenotype_slots.get(&row.phenotype_digest).ok_or_else(|| {
                qerr(
                    SimErrorCode::Internal,
                    false,
                    "phenotype table lost a phenotype slot",
                )
            })?;
            cells.push(CellPhenotypeSlotV1 {
                cell_id: row.cell_id,
                genome_slot,
                phenotype_slot,
            });
        }

        let table = PhenotypeTableV1 {
            snapshot: self.current_snapshot(),
            schema_version: VISUAL_PHENOTYPE_SCHEMA_VERSION,
            palette_version: vitagene_genome::PHENOTYPE_PALETTE_VERSION,
            palette,
            genomes,
            cells,
        };
        table.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid PhenotypeTableV1: {error}"),
            )
        })?;
        Ok(table)
    }
}

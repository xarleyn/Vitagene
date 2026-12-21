use super::*;

impl HostCore {
    pub(super) fn handle_query(
        &mut self,
        query: SimQueryV1,
    ) -> Result<SimReplyResultV1, SimErrorV1> {
        match query {
            SimQueryV1::GetCapabilities => {
                self.charge_query_work(1)?;
                Ok(SimReplyResultV1::Capabilities(CapabilitiesV1::v1()))
            }
            SimQueryV1::GetWorldSummary(q) => {
                self.charge_query_work(1)?;
                self.check_snapshot(&q.snapshot)?;
                self.charge_query_work((self.sim.cells().len() as u64).max(1))?;
                let (median_birth_depth_q16_16, max_birth_depth) = self.birth_depth_stats();
                Ok(SimReplyResultV1::WorldSummary(WorldSummaryV1 {
                    snapshot: self.current_snapshot(),
                    world_id: self.world_id,
                    state: self.state,
                    cell_count: self.sim.cells().len() as u64,
                    bond_count: self.sim.bonds().len() as u64,
                    genome_count: self.sim.genomes().len() as u64,
                    median_birth_depth_q16_16,
                    max_birth_depth,
                }))
            }
            SimQueryV1::GetCell(q) => {
                self.charge_query_work(1)?;
                self.check_snapshot(&q.snapshot)?;
                let cell = self
                    .sim
                    .cells()
                    .get(CellId::new(q.cell_id))
                    .ok_or_else(|| not_found(format!("cell {} not found", q.cell_id)))?;
                let genome = self
                    .genome_ref(cell.genome)
                    .ok_or_else(|| internal_error("cell references a missing genome"))?;
                let mut bond_ids: Vec<u64> = Vec::new();
                for (bond_id, bond) in self.sim.bonds().iter() {
                    self.charge_query_work(1)?;
                    if bond.contains(cell.id) {
                        bond_ids.push(bond_id.raw());
                        if bond_ids.len() >= SIM_MAX_CELL_BONDS {
                            break;
                        }
                    }
                }
                let phenotype_q16_16 = self
                    .sim
                    .cached_phenotype(cell.genome)
                    .map_or(0, |entry| entry.visual.wall_thickness_q16);
                let details = CellDetailsV1 {
                    snapshot: self.current_snapshot(),
                    cell_id: cell.id.raw(),
                    genome,
                    x_q16_16: cell.position.x.raw(),
                    y_q16_16: cell.position.y.raw(),
                    vx_q16_16: cell.velocity.x.raw(),
                    vy_q16_16: cell.velocity.y.raw(),
                    // The v1 vertical slice has no cell orientation state;
                    // the DTO field is emitted as canonical zero.
                    orientation_q16_16: 0,
                    radius_q16_16: cell.radius.raw(),
                    energy_q16_16: cell.energy_raw,
                    integrity_q16_16: cell.membrane_integrity_raw,
                    // Compatibility scalar for the legacy v1 field: the PHN1
                    // wall_thickness locus converted to Q16.16 (0 for neutral
                    // default genomes). Full visual fields live in
                    // GetPhenotype / GetPhenotypeTable.
                    phenotype_q16_16,
                    age_ticks: cell.age_at(self.sim.tick()),
                    birth_depth: cell.birth_depth,
                    bond_ids,
                };
                details
                    .validate()
                    .map_err(|error| invalid_payload(format!("invalid CellDetailsV1: {error}")))?;
                Ok(SimReplyResultV1::Cell(details))
            }
            SimQueryV1::GetCells(q) => {
                q.page
                    .validate()
                    .map_err(|error| invalid_payload(format!("invalid page: {error}")))?;
                if let Some(bounds) = q.bounds {
                    bounds
                        .validate()
                        .map_err(|error| invalid_payload(format!("invalid bounds: {error}")))?;
                }
                self.check_snapshot(&q.snapshot)?;
                let after_cell_id = match &q.page.cursor {
                    Some(cursor) => self.parse_cells_cursor(cursor, q.bounds)?,
                    None => 0,
                };
                let limit = q.page.limit as usize;
                let mut cells: Vec<CellSummaryV1> = Vec::new();
                let mut has_more = false;
                for cell in self.sim.cells().iter() {
                    self.charge_query_work(1)?;
                    if cell.id.raw() <= after_cell_id {
                        continue;
                    }
                    if let Some(bounds) = q.bounds {
                        let x = cell.position.x.raw();
                        let y = cell.position.y.raw();
                        if x < bounds.min_x_q16_16
                            || x > bounds.max_x_q16_16
                            || y < bounds.min_y_q16_16
                            || y > bounds.max_y_q16_16
                        {
                            continue;
                        }
                    }
                    if cells.len() >= limit {
                        has_more = true;
                        break;
                    }
                    let genome = self
                        .genome_ref(cell.genome)
                        .ok_or_else(|| internal_error("cell references a missing genome"))?;
                    cells.push(CellSummaryV1 {
                        cell_id: cell.id.raw(),
                        genome,
                        x_q16_16: cell.position.x.raw(),
                        y_q16_16: cell.position.y.raw(),
                        radius_q16_16: cell.radius.raw(),
                        energy_q16_16: cell.energy_raw,
                        kind: 0,
                        visual_flags: 0,
                        birth_depth: cell.birth_depth,
                    });
                }
                let next_cursor = if has_more {
                    cells
                        .last()
                        .map(|cell| self.encode_cells_cursor(cell.cell_id, q.bounds))
                } else {
                    None
                };
                let page = CellPageResultV1 {
                    snapshot: self.current_snapshot(),
                    cells,
                    next_cursor,
                };
                page.validate().map_err(|error| {
                    invalid_payload(format!("invalid CellPageResultV1: {error}"))
                })?;
                Ok(SimReplyResultV1::Cells(page))
            }
            SimQueryV1::GetGenome(q) => {
                let genome_bytes = self
                    .find_genome_bytes(&q.genome)
                    .ok_or_else(|| not_found("genome not found in interned store"))?;
                self.charge_query_work(((genome_bytes.len() as u64) / 64).max(1))?;
                let result = GenomeResultV1 {
                    genome: q.genome.clone(),
                    genome_bytes,
                };
                result
                    .validate()
                    .map_err(|error| invalid_payload(format!("invalid GenomeResultV1: {error}")))?;
                Ok(SimReplyResultV1::Genome(result))
            }
            SimQueryV1::DisassembleGenome(q) => {
                let genome_bytes = self
                    .find_genome_bytes(&q.genome)
                    .ok_or_else(|| not_found("genome not found in interned store"))?;
                let genome = Genome::decode(&genome_bytes).map_err(|error| {
                    protocol_error(
                        SimErrorCode::InvalidGenome,
                        false,
                        format!("stored genome failed to decode: {error}"),
                    )
                })?;
                let flattened: Vec<_> = genome
                    .genes
                    .iter()
                    .flat_map(|gene| gene.instructions.iter().copied())
                    .collect();
                let text = vitagene_genome::disassemble(&genome);
                let parsed = parse_disassembly_lines(&text);
                let mut instructions = Vec::with_capacity(flattened.len());
                for (index, instruction) in flattened.iter().enumerate() {
                    self.charge_query_work(1)?;
                    let (mnemonic, operands) = match parsed.get(index) {
                        Some((mnemonic, operands)) => (
                            truncate_utf8(mnemonic, SIM_MAX_MNEMONIC_BYTES),
                            truncate_utf8(operands, SIM_MAX_OPERANDS_BYTES),
                        ),
                        None => (
                            instruction
                                .opcode()
                                .map(|opcode| opcode.mnemonic().to_owned())
                                .unwrap_or_else(|| ".word".to_owned()),
                            String::new(),
                        ),
                    };
                    let mnemonic = if mnemonic.is_empty() {
                        ".word".to_owned()
                    } else {
                        mnemonic
                    };
                    let address = u32::try_from(index.saturating_mul(4)).unwrap_or(u32::MAX);
                    instructions.push(DisassemblyInstructionV1 {
                        address,
                        raw_word: instruction.word(),
                        mnemonic,
                        operands,
                    });
                }
                let result = DisassemblyResultV1 {
                    genome: q.genome,
                    instructions,
                };
                result.validate().map_err(|error| {
                    invalid_payload(format!("invalid DisassemblyResultV1: {error}"))
                })?;
                Ok(SimReplyResultV1::Disassembly(result))
            }
            SimQueryV1::GetCheckpoints(q) => self.query_checkpoints(&q),
            SimQueryV1::GetCheckpoint(q) => self.query_checkpoint(q.checkpoint_id),
            SimQueryV1::GetJob(q) => self.query_job(q.job_id),
            SimQueryV1::GetTrace(q) => {
                q.page
                    .validate()
                    .map_err(|error| invalid_payload(format!("invalid page: {error}")))?;
                let Some(subscription) = self.trace_subscriptions.get(&q.subscription_id.as_u64())
                else {
                    return Err(not_found("unknown trace subscription"));
                };
                let after_sequence = match &q.page.cursor {
                    Some(cursor) => self.parse_trace_cursor(cursor, q.subscription_id)?,
                    None => 0,
                };
                let limit = q.page.limit as usize;
                self.charge_query_work((subscription.ring.len() as u64).max(1))?;
                let mut entries: Vec<TraceEntryV1> = Vec::new();
                let mut iter = subscription
                    .ring
                    .iter()
                    .filter(|entry| entry.sequence > after_sequence);
                for entry in iter.by_ref().take(limit) {
                    self.charge_query_work(1)?;
                    entries.push(entry.clone());
                }
                let has_more = iter.next().is_some();
                let next_cursor = if has_more {
                    entries
                        .last()
                        .map(|entry| self.encode_trace_cursor(q.subscription_id, entry.sequence))
                } else {
                    None
                };
                let page = TracePageV1 {
                    subscription_id: q.subscription_id,
                    world_epoch: self.world_epoch,
                    branch_id: self.branch_id,
                    capacity: subscription.capacity,
                    dropped_count: subscription.dropped_count,
                    entries,
                    next_cursor,
                };
                page.validate()
                    .map_err(|error| invalid_payload(format!("invalid TracePageV1: {error}")))?;
                Ok(SimReplyResultV1::TracePage(page))
            }
        }
    }

    pub(super) fn encode_trace_cursor(
        &self,
        subscription_id: SubscriptionId,
        after_sequence: u64,
    ) -> Vec<u8> {
        let mut out = Vec::with_capacity(44);
        out.extend_from_slice(b"VGT1");
        out.extend_from_slice(&subscription_id.as_u64().to_le_bytes());
        out.extend_from_slice(&self.world_epoch.to_le_bytes());
        out.extend_from_slice(self.branch_id.as_bytes());
        out.extend_from_slice(&after_sequence.to_le_bytes());
        out
    }

    pub(super) fn parse_trace_cursor(
        &self,
        cursor: &[u8],
        subscription_id: SubscriptionId,
    ) -> Result<u64, SimErrorV1> {
        if cursor.len() != 44 || &cursor[0..4] != b"VGT1" {
            return Err(invalid_payload("invalid GetTrace cursor"));
        }
        let stored_subscription = read_u64_le(cursor, 4)?;
        let stored_epoch = read_u64_le(cursor, 12)?;
        let stored_branch = &cursor[20..36];
        let after_sequence = read_u64_le(cursor, 36)?;
        if stored_subscription != subscription_id.as_u64()
            || stored_epoch != self.world_epoch
            || stored_branch != self.branch_id.as_bytes().as_slice()
        {
            return Err(protocol_error(
                SimErrorCode::StaleSnapshot,
                true,
                "GetTrace cursor does not match the subscription, epoch or branch",
            ));
        }
        Ok(after_sequence)
    }

    pub(super) fn birth_depth_stats(&self) -> (Option<i64>, u32) {
        let mut depths: Vec<u32> = self
            .sim
            .cells()
            .iter()
            .map(|cell| cell.birth_depth)
            .collect();
        depths.sort_unstable();
        let median = if depths.is_empty() {
            None
        } else if depths.len() % 2 == 1 {
            Some(i64::from(depths[depths.len() / 2]) * 65_536)
        } else {
            let left = i64::from(depths[depths.len() / 2 - 1]);
            let right = i64::from(depths[depths.len() / 2]);
            Some((left + right) * 32_768)
        };
        let max = depths.last().copied().unwrap_or(0);
        (median, max)
    }

    pub(super) fn genome_ref(&self, genome_id: GenomeId) -> Option<GenomeRefV1> {
        let bytes = self.sim.genomes().get_bytes(genome_id)?;
        let isa_version = u32::from(ISA_VERSION);
        let digest = ProtocolGenomeV1::compute_genome_hash(isa_version, bytes);
        Some(GenomeRefV1::new(isa_version, digest))
    }

    pub(super) fn find_genome_id(&self, genome: &GenomeRefV1) -> Option<GenomeId> {
        let isa_version = u32::from(ISA_VERSION);
        if genome.isa_version != isa_version {
            return None;
        }
        for (id, bytes) in self.sim.genomes().iter_bytes() {
            let digest = ProtocolGenomeV1::compute_genome_hash(isa_version, bytes);
            if digest == genome.digest {
                return Some(id);
            }
        }
        None
    }

    pub(super) fn find_genome_bytes(&self, genome: &GenomeRefV1) -> Option<Vec<u8>> {
        let id = self.find_genome_id(genome)?;
        self.sim.genomes().get_bytes(id).map(<[u8]>::to_vec)
    }

    pub(super) fn encode_cells_cursor(
        &self,
        last_cell_id: u64,
        bounds: Option<CellBoundsV1>,
    ) -> Vec<u8> {
        let mut out = Vec::with_capacity(53);
        out.extend_from_slice(b"VGC1");
        out.extend_from_slice(&last_cell_id.to_le_bytes());
        out.extend_from_slice(&self.tick_u64().to_le_bytes());
        out.extend_from_slice(&self.revision.to_le_bytes());
        out.extend_from_slice(&self.world_epoch.to_le_bytes());
        match bounds {
            Some(bounds) => {
                out.push(1);
                for value in [
                    bounds.min_x_q16_16,
                    bounds.min_y_q16_16,
                    bounds.max_x_q16_16,
                    bounds.max_y_q16_16,
                ] {
                    out.extend_from_slice(&value.to_le_bytes());
                }
            }
            None => out.push(0),
        }
        out
    }

    pub(super) fn parse_cells_cursor(
        &self,
        cursor: &[u8],
        request_bounds: Option<CellBoundsV1>,
    ) -> Result<u64, SimErrorV1> {
        if cursor.len() < 37 || &cursor[0..4] != b"VGC1" {
            return Err(invalid_payload("invalid GetCells cursor"));
        }
        let last_cell_id = read_u64_le(cursor, 4)?;
        let tick = read_u64_le(cursor, 12)?;
        let revision = read_u64_le(cursor, 20)?;
        let world_epoch = read_u64_le(cursor, 28)?;
        let bounds_tag = cursor[36];
        let (stored_bounds, expected_len) = match bounds_tag {
            0 => (None, 37),
            1 => {
                let min_x = read_i32_le(cursor, 37)?;
                let min_y = read_i32_le(cursor, 41)?;
                let max_x = read_i32_le(cursor, 45)?;
                let max_y = read_i32_le(cursor, 49)?;
                (
                    Some(CellBoundsV1 {
                        min_x_q16_16: min_x,
                        min_y_q16_16: min_y,
                        max_x_q16_16: max_x,
                        max_y_q16_16: max_y,
                    }),
                    53,
                )
            }
            _ => return Err(invalid_payload("invalid GetCells cursor bounds tag")),
        };
        if cursor.len() != expected_len {
            return Err(invalid_payload("invalid GetCells cursor length"));
        }
        if world_epoch != self.world_epoch
            || tick != self.tick_u64()
            || revision != self.revision
            || stored_bounds != request_bounds
        {
            return Err(protocol_error(
                SimErrorCode::StaleSnapshot,
                true,
                "GetCells cursor does not match the current snapshot or filter",
            ));
        }
        Ok(last_cell_id)
    }
}

use super::*;

impl Simulation {
    /// Builds a read-only semantic LOD report for `query`.
    ///
    /// Never mutates state, consumes RNG or changes [`Simulation::state_hash`].
    pub fn lod_view(&self, query: &LodQuery) -> Result<LodReport, LodError> {
        build_lod_report(self, query)
    }
}

/// Builds a read-only semantic LOD report for `query`.
pub fn build_lod_report(sim: &Simulation, query: &LodQuery) -> Result<LodReport, LodError> {
    query.validate()?;
    let data = match query.level {
        LodLevel::World => LodData::World(world_lod(sim)),
        LodLevel::Chunks => LodData::Chunks(chunks_lod(sim)),
        LodLevel::Cells => LodData::Cells(cells_lod(sim, query)),
        LodLevel::CellDetail => LodData::CellDetail(cell_detail_lod(sim, query)),
    };
    Ok(LodReport {
        schema: LOD_SCHEMA,
        schema_version: LOD_SCHEMA_VERSION,
        level: query.level.number(),
        level_name: query.level.name(),
        read_only: true,
        authoritative: false,
        tick: sim.tick().get(),
        state_hash: sim.state_hash_hex(),
        units: LodUnits::v1(),
        data,
    })
}

fn world_lod(sim: &Simulation) -> WorldLod {
    let summary = sim.summary();
    let mut cell_count = 0u64;
    let mut energy_sum: i64 = 0;
    let mut depths = Vec::new();
    for cell in sim.cells().iter() {
        cell_count += 1;
        energy_sum = energy_sum.saturating_add(i64::from(cell.energy_raw));
        depths.push(cell.birth_depth);
    }
    let (mean_energy, max_birth_depth, median_birth_depth_x2) = if cell_count == 0 {
        (
            LodValue::unavailable("no live cells"),
            LodValue::unavailable("no live cells"),
            LodValue::unavailable("no live cells"),
        )
    } else {
        let count_i64 = i64::try_from(cell_count).unwrap_or(i64::MAX);
        let mean_raw = energy_sum / count_i64;
        depths.sort_unstable();
        let max_depth = depths.last().copied().unwrap_or(0);
        let n = depths.len();
        let median_x2 = if n % 2 == 1 {
            u64::from(depths[n / 2]).saturating_mul(2)
        } else {
            u64::from(depths[n / 2 - 1]).saturating_add(u64::from(depths[n / 2]))
        };
        (
            LodValue::derived(EnergyReading::from_raw(mean_raw)),
            LodValue::derived(max_depth),
            LodValue::derived(median_x2),
        )
    };
    let organism_count = u32::try_from(sim.components().component_count()).unwrap_or(u32::MAX);
    WorldLod {
        live_cells: summary.live_cells,
        births: summary.births,
        deaths: summary.deaths,
        genomes: summary.genomes,
        lineage_nodes: summary.lineage_nodes,
        bonds: summary.bonds,
        free_energy_raw: summary.free_energy_raw,
        matter_total_raw: summary.matter_total_raw,
        heat_raw: summary.heat_raw,
        external_energy_input_raw: summary.external_energy_input_raw,
        matter_residual_raw: summary.matter_residual_raw,
        energy_residual_raw: summary.energy_residual_raw,
        balanced: summary.balanced,
        bounds: summary.bounds.map(BoundsLod::from),
        mean_energy,
        max_birth_depth,
        median_birth_depth_x2,
        organism_count: LodValue::derived(organism_count),
        species_count: LodValue::unavailable("species clustering is not tracked in scheduler v1"),
        unavailable: vec![
            UnavailableField {
                field: "behavioral_metrics",
                reason: "per-action/behavior metrics are not part of the scheduler v0 semantic summary",
            },
            UnavailableField {
                field: "energy_ledger_breakdown",
                reason: "only the aggregate conservation audit is exposed at LOD v0",
            },
            UnavailableField {
                field: "field_channel_summary",
                reason: "per-channel field totals are not exposed by the LOD v0 world view",
            },
        ],
    }
}

#[derive(Default)]
struct ChunkAccumulator {
    cell_count: u32,
    energy_sum_raw: i64,
    genome_counts: BTreeMap<GenomeId, u64>,
    min_x: Option<i64>,
    min_y: Option<i64>,
    max_x: Option<i64>,
    max_y: Option<i64>,
    max_radius: i64,
}

impl ChunkAccumulator {
    fn push(&mut self, cell: &vitagene_cell::Cell) {
        self.cell_count = self.cell_count.saturating_add(1);
        self.energy_sum_raw = self
            .energy_sum_raw
            .saturating_add(i64::from(cell.energy_raw));
        *self.genome_counts.entry(cell.genome).or_insert(0) += 1;
        let x = i64::from(cell.position.x.raw());
        let y = i64::from(cell.position.y.raw());
        let r = i64::from(cell.radius.raw().max(0));
        let min_x = x.saturating_sub(r);
        let max_x = x.saturating_add(r);
        let min_y = y.saturating_sub(r);
        let max_y = y.saturating_add(r);
        self.min_x = Some(self.min_x.map_or(min_x, |value| value.min(min_x)));
        self.min_y = Some(self.min_y.map_or(min_y, |value| value.min(min_y)));
        self.max_x = Some(self.max_x.map_or(max_x, |value| value.max(max_x)));
        self.max_y = Some(self.max_y.map_or(max_y, |value| value.max(max_y)));
        self.max_radius = self.max_radius.max(r);
    }
}

fn chunks_lod(sim: &Simulation) -> ChunksLod {
    let world = sim.world();
    let chunk_size = world.chunk_size().max(1);
    let chunks_x = world.chunks_x();
    let chunks_y = world.chunks_y();
    let chunk_count = world.chunk_count();
    let mut accumulators: Vec<ChunkAccumulator> = (0..chunk_count)
        .map(|_| ChunkAccumulator::default())
        .collect();
    for cell in sim.cells().iter() {
        let (field_x, field_y) = world
            .world_to_cell(world.normalize_position(cell.position))
            .unwrap_or((0, 0));
        let chunk_x = (field_x / chunk_size).min(chunks_x.saturating_sub(1));
        let chunk_y = (field_y / chunk_size).min(chunks_y.saturating_sub(1));
        let index = chunk_y as usize * chunks_x as usize + chunk_x as usize;
        if let Some(accumulator) = accumulators.get_mut(index) {
            accumulator.push(cell);
        }
    }
    let mut chunks = Vec::with_capacity(chunk_count);
    for (index, acc) in accumulators.iter().enumerate() {
        let chunk_x = (index % chunks_x as usize) as u32;
        let chunk_y = (index / chunks_x as usize) as u32;
        let count_i64 = i64::from(acc.cell_count);
        let mean_energy = if acc.cell_count == 0 {
            LodValue::unavailable("chunk has no live cells")
        } else {
            LodValue::derived(EnergyReading::from_raw(acc.energy_sum_raw / count_i64))
        };
        let dominant_genome_digest_prefix = dominant_prefix(sim, acc);
        let bounds = if acc.cell_count == 0 {
            LodValue::unavailable("chunk has no live cells")
        } else {
            LodValue::derived(BoundsLod {
                min_x_raw: clamp_i64_to_i32(acc.min_x.unwrap_or(0)),
                min_y_raw: clamp_i64_to_i32(acc.min_y.unwrap_or(0)),
                max_x_raw: clamp_i64_to_i32(acc.max_x.unwrap_or(0)),
                max_y_raw: clamp_i64_to_i32(acc.max_y.unwrap_or(0)),
                max_radius_raw: clamp_i64_to_i32(acc.max_radius),
            })
        };
        chunks.push(ChunkLod {
            chunk_x,
            chunk_y,
            cell_count: acc.cell_count,
            mean_energy,
            dominant_genome_digest_prefix,
            bounds,
        });
    }
    chunks.sort_by_key(|chunk| (chunk.chunk_x, chunk.chunk_y));
    ChunksLod {
        chunk_size,
        chunks_x,
        chunks_y,
        chunk_count,
        chunks,
        unavailable: vec![
            UnavailableField {
                field: "field_channel_means",
                reason: "per-chunk field channel aggregates are not tracked by scheduler v0 LOD",
            },
            UnavailableField {
                field: "species_composition",
                reason: "species clustering is not tracked in scheduler v1",
            },
        ],
    }
}

fn dominant_prefix(sim: &Simulation, acc: &ChunkAccumulator) -> LodValue<String> {
    if acc.cell_count == 0 {
        return LodValue::unavailable("chunk has no live cells");
    }
    let mut best: Option<(u64, [u8; 32])> = None;
    for (genome_id, &count) in &acc.genome_counts {
        if let Some(digest) = sim.genomes().get_digest(*genome_id) {
            let replace = match best {
                None => true,
                Some((best_count, best_digest)) => {
                    count > best_count || (count == best_count && digest < best_digest)
                }
            };
            if replace {
                best = Some((count, digest));
            }
        }
    }
    match best {
        Some((_, digest)) => LodValue::derived(hex_prefix(&digest, LOD_GENOME_PREFIX_HEX_LEN)),
        None => LodValue::unavailable("genome digest not found in genome store"),
    }
}

fn cells_lod(sim: &Simulation, query: &LodQuery) -> CellsLod {
    let total_cells = u32::try_from(sim.cells().len()).unwrap_or(u32::MAX);
    let start = usize::try_from(query.offset).unwrap_or(usize::MAX);
    let limit = query.limit as usize;
    let cells: Vec<CellLod> = sim
        .cells()
        .iter()
        .skip(start)
        .take(limit)
        .map(|cell| CellLod {
            cell_id: cell.id.raw(),
            position_raw: Vec2Raw {
                x_raw: cell.position.x.raw(),
                y_raw: cell.position.y.raw(),
            },
            radius_raw: cell.radius.raw(),
            energy_raw: cell.energy_raw,
            energy_u: LodValue::derived(raw_to_u_floor(i64::from(cell.energy_raw))),
            energy_e_q16: LodValue::derived(cell.energy_raw),
            age_ticks: cell.age_ticks,
            birth_depth: cell.birth_depth,
            genome_digest_prefix: genome_prefix(sim, cell.genome),
            alive: cell.is_alive(),
        })
        .collect();
    let returned = u32::try_from(cells.len()).unwrap_or(u32::MAX);
    let has_more = query.offset as u64 + u64::from(returned) < u64::from(total_cells);
    let next_offset = if has_more {
        query.offset.checked_add(returned)
    } else {
        None
    };
    CellsLod {
        offset: query.offset,
        limit: query.limit,
        total_cells,
        returned,
        has_more,
        next_offset,
        cells,
        unavailable: cell_page_unavailable(),
    }
}

fn cell_page_unavailable() -> Vec<UnavailableField> {
    vec![
        UnavailableField {
            field: "vm_state",
            reason: "GeneVM registers, memory, fuel and faults are not tracked by LOD v0 cell pages",
        },
        UnavailableField {
            field: "sensors",
            reason: "sensor inputs are not tracked by LOD v0 cell pages",
        },
        UnavailableField {
            field: "action_resolution",
            reason: "action results, rejection reasons and reservations are not tracked by LOD v0 cell pages",
        },
        UnavailableField {
            field: "species",
            reason: "species assignment/clustering is not tracked in scheduler v1",
        },
        UnavailableField {
            field: "lineage_history",
            reason: "per-cell lineage history is not embedded in LOD v0 cell pages",
        },
    ]
}

fn cell_detail_lod(sim: &Simulation, query: &LodQuery) -> CellDetailLod {
    let requested_cell_id = query.cell_id.map(CellId::raw);
    let selected = match query.cell_id {
        Some(id) => sim.cells().get(id),
        None => sim.cells().iter().next(),
    };
    let (resolved_cell_id, cell) = match selected {
        Some(cell) => {
            let detail = cell_detail(sim, cell);
            (Some(cell.id.raw()), LodValue::tracked(detail))
        }
        None => {
            let reason = if query.cell_id.is_some() {
                "cell not found at the reported tick"
            } else {
                "no live cells"
            };
            (None, LodValue::unavailable(reason))
        }
    };
    CellDetailLod {
        requested_cell_id,
        resolved_cell_id,
        cell,
        unavailable: vec![
            UnavailableField {
                field: "vm_state",
                reason: "GeneVM registers, memory, fuel and faults are not tracked by LOD v0 (GetCellVm is unavailable in gateway v1)",
            },
            UnavailableField {
                field: "sensors",
                reason: "sensor inputs are not tracked by LOD v0",
            },
            UnavailableField {
                field: "action_resolution",
                reason: "action results, rejection reasons and reservations are not tracked by LOD v0",
            },
            UnavailableField {
                field: "lineage_history",
                reason: "per-cell lineage history is not embedded in LOD v0",
            },
            UnavailableField {
                field: "species",
                reason: "species assignment/clustering is not tracked in scheduler v1",
            },
            UnavailableField {
                field: "energy_ledger",
                reason: "the full per-cell energy/matter ledger is not exposed as a protocol DTO in v1",
            },
        ],
    }
}

fn cell_detail(sim: &Simulation, cell: &vitagene_cell::Cell) -> CellDetail {
    let organism_id = match sim.components().component_of(cell.id) {
        Some(id) => LodValue::derived(id.raw()),
        None => LodValue::unavailable("cell is not present in the connected-component tracker"),
    };
    CellDetail {
        cell_id: cell.id.raw(),
        position_raw: Vec2Raw {
            x_raw: cell.position.x.raw(),
            y_raw: cell.position.y.raw(),
        },
        velocity_raw: Vec2Raw {
            x_raw: cell.velocity.x.raw(),
            y_raw: cell.velocity.y.raw(),
        },
        radius_raw: cell.radius.raw(),
        energy_raw: cell.energy_raw,
        energy_u: LodValue::derived(raw_to_u_floor(i64::from(cell.energy_raw))),
        energy_e_q16: LodValue::derived(cell.energy_raw),
        age_ticks: cell.age_ticks,
        birth_tick: cell.birth_tick.get(),
        birth_depth: cell.birth_depth,
        genome_id: cell.genome.raw(),
        genome_digest_prefix: genome_prefix(sim, cell.genome),
        pools_raw: MatterPoolsLod {
            n_raw: cell.n_raw,
            f_raw: cell.f_raw,
            b_raw: cell.b_raw,
            m_raw: cell.m_raw,
            d_raw: cell.d_raw,
            x_raw: cell.x_raw,
        },
        membrane_integrity_raw: cell.membrane_integrity_raw,
        damage_raw: cell.damage_raw,
        light_accumulator_raw: cell.light_accumulator_raw,
        alive: cell.is_alive(),
        lifecycle: lifecycle_name(&cell.lifecycle),
        organism_id,
    }
}

fn lifecycle_name(state: &LifecycleState) -> &'static str {
    match state {
        LifecycleState::Active => "active",
        LifecycleState::Replicating { .. } => "replicating",
        LifecycleState::ReadyToDivide { .. } => "ready_to_divide",
        LifecycleState::Dead { .. } => "dead",
    }
}

fn genome_prefix(sim: &Simulation, genome: GenomeId) -> LodValue<String> {
    match sim.genomes().get_digest(genome) {
        Some(digest) => LodValue::derived(hex_prefix(&digest, LOD_GENOME_PREFIX_HEX_LEN)),
        None => LodValue::unavailable("genome digest not found in genome store"),
    }
}

fn hex_prefix(bytes: &[u8], hex_chars: usize) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(hex_chars);
    for byte in bytes {
        if out.len() >= hex_chars {
            break;
        }
        out.push(HEX[usize::from(byte >> 4)] as char);
        if out.len() >= hex_chars {
            break;
        }
        out.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    out
}

fn clamp_i64_to_i32(value: i64) -> i32 {
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

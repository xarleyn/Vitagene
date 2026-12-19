use super::*;

impl HostCore {
    pub(crate) fn query_lineage(
        &self,
        query: &GetLineageQueryV1,
    ) -> Result<LineageViewV1, SimV2ErrorV1> {
        let records: Vec<&MutationRecord> = {
            let mut records = self.sim.lineage().records_sorted();
            records.sort_by_key(|record| record.event_id.raw());
            records
        };
        let lineage_work = (records.len() as u64)
            .saturating_add(self.observed_lineage_events.len() as u64)
            .saturating_mul(2)
            .max(1);
        self.charge_query_work_v2(lineage_work)?;
        let mut primary_by_genome: BTreeMap<GenomeId, u64> = BTreeMap::new();
        for record in &records {
            primary_by_genome
                .entry(record.genome_id)
                .or_insert(record.event_id.raw());
        }
        let mut mutation_counts: BTreeMap<u64, u32> = BTreeMap::new();
        let mut nodes: Vec<LineageNodeV1> = Vec::with_capacity(records.len());
        for record in &records {
            let event_id = record.event_id.raw();
            let Some(digest) = record
                .genome_digest
                .or_else(|| self.sim.genomes().get_digest(record.genome_id))
            else {
                continue;
            };
            let parent_lineage_id = record
                .parent_genome_ids
                .first()
                .and_then(|parent| primary_by_genome.get(parent).copied());
            let mutation_count = if record.is_origin() {
                0
            } else {
                parent_lineage_id
                    .and_then(|parent| mutation_counts.get(&parent).copied())
                    .unwrap_or(0)
                    .saturating_add(1)
            };
            mutation_counts.insert(event_id, mutation_count);
            nodes.push(LineageNodeV1 {
                lineage_id: event_id,
                parent_lineage_id,
                birth_tick: record.tick.get(),
                birth_depth: record.birth_depth,
                genome_digest: Digest::from_bytes(digest),
                mutation_count,
            });
        }
        nodes.sort_by_key(|node| node.lineage_id);

        struct PendingEvent {
            tick: u64,
            sort_key: (u8, u64, u64, u64),
            primary_lineage: u64,
            payload: LineageEventPayloadV1,
        }
        let mut pending_events: Vec<PendingEvent> = Vec::new();
        for record in &records {
            let event_id = record.event_id.raw();
            let Some(child_genome) = self.genome_ref(record.genome_id) else {
                continue;
            };
            if record.is_origin() {
                pending_events.push(PendingEvent {
                    tick: record.tick.get(),
                    sort_key: (0, event_id, record.cell_id.raw(), 0),
                    primary_lineage: event_id,
                    payload: LineageEventPayloadV1::Birth {
                        lineage_id: event_id,
                        cell_id: record.cell_id.raw(),
                        parent_lineage_id: None,
                        genome: child_genome,
                    },
                });
                continue;
            }
            if let Some(parent_genome_id) = record.parent_genome_ids.first()
                && let Some(parent_genome) = self.genome_ref(*parent_genome_id)
            {
                pending_events.push(PendingEvent {
                    tick: record.tick.get(),
                    sort_key: (3, event_id, record.cell_id.raw(), 0),
                    primary_lineage: event_id,
                    payload: LineageEventPayloadV1::Mutation {
                        lineage_id: event_id,
                        cell_id: record.cell_id.raw(),
                        from_genome: parent_genome,
                        to_genome: child_genome.clone(),
                    },
                });
            }
            for edge in record.hgt_edges() {
                let Some(donor_event) = primary_by_genome.get(&edge.parent_genome_id).copied()
                else {
                    continue;
                };
                pending_events.push(PendingEvent {
                    tick: record.tick.get(),
                    sort_key: (
                        4,
                        event_id,
                        edge.parent_genome_id.raw(),
                        record.cell_id.raw(),
                    ),
                    primary_lineage: event_id,
                    payload: LineageEventPayloadV1::HorizontalTransfer {
                        donor_lineage_id: donor_event,
                        recipient_lineage_id: event_id,
                        recipient_cell_id: record.cell_id.raw(),
                        genome: child_genome.clone(),
                    },
                });
            }
        }
        for observed in &self.observed_lineage_events {
            match *observed {
                ObservedLineageEvent::Division {
                    tick,
                    parent_cell_id,
                    child_cell_id,
                    parent_genome_id,
                    child_genome_id,
                } => {
                    let Some(parent_lineage) =
                        primary_by_genome.get(&GenomeId(parent_genome_id)).copied()
                    else {
                        continue;
                    };
                    let Some(child_lineage) =
                        primary_by_genome.get(&GenomeId(child_genome_id)).copied()
                    else {
                        continue;
                    };
                    let Some(genome) = self.genome_ref(GenomeId(child_genome_id)) else {
                        continue;
                    };
                    pending_events.push(PendingEvent {
                        tick,
                        sort_key: (1, parent_cell_id, child_cell_id, 0),
                        primary_lineage: child_lineage,
                        payload: LineageEventPayloadV1::Division {
                            parent_cell_id,
                            child_cell_id,
                            parent_lineage_id: parent_lineage,
                            child_lineage_id: child_lineage,
                            genome,
                        },
                    });
                }
                ObservedLineageEvent::Death {
                    tick,
                    cell_id,
                    genome_id,
                } => {
                    let Some(lineage_id) = primary_by_genome.get(&GenomeId(genome_id)).copied()
                    else {
                        continue;
                    };
                    pending_events.push(PendingEvent {
                        tick,
                        sort_key: (2, cell_id, tick, 0),
                        primary_lineage: lineage_id,
                        payload: LineageEventPayloadV1::Death {
                            lineage_id,
                            cell_id,
                        },
                    });
                }
            }
        }
        if let Some(start) = query.start_lineage_id {
            nodes.retain(|node| node.lineage_id >= start);
            pending_events.retain(|event| event.primary_lineage >= start);
        }
        pending_events.sort_by_key(|event| (event.tick, event.sort_key));
        let mut events: Vec<LineageEventV1> = pending_events
            .into_iter()
            .enumerate()
            .map(|(index, event)| LineageEventV1 {
                sequence: index as u64 + 1,
                tick: event.tick,
                payload: event.payload,
            })
            .collect();
        events.sort_by_key(|event| (event.tick, event.sequence));

        let (cursor_after_node, cursor_after_event) = match &query.page.cursor {
            Some(cursor) => {
                self.parse_cursor_header(
                    cursor,
                    LINEAGE_CURSOR_MAGIC,
                    LINEAGE_CURSOR_LEN,
                    "lineage",
                )?;
                let stored_start_present = read_cursor_bool(cursor, 44)?;
                let stored_start = read_cursor_u64(cursor, 45)?;
                let stored_include_events = read_cursor_bool(cursor, 53)?;
                let node_present = read_cursor_bool(cursor, 54)?;
                let stored_after_node = read_cursor_u64(cursor, 55)?;
                let event_present = read_cursor_bool(cursor, 63)?;
                let stored_after_tick = read_cursor_u64(cursor, 64)?;
                let stored_after_seq = read_cursor_u64(cursor, 72)?;
                let start_matches = match query.start_lineage_id {
                    Some(value) => stored_start_present && stored_start == value,
                    None => !stored_start_present,
                };
                if !start_matches || stored_include_events != query.include_events {
                    return Err(qerr(
                        SimErrorCode::InvalidPayload,
                        false,
                        "lineage cursor does not match the query filters",
                    ));
                }
                (
                    node_present.then_some(stored_after_node),
                    event_present.then_some((stored_after_tick, stored_after_seq)),
                )
            }
            None => (None, None),
        };
        if let Some(after_node) = cursor_after_node {
            nodes.retain(|node| node.lineage_id > after_node);
        }
        if let Some(after_event) = cursor_after_event {
            events.retain(|event| (event.tick, event.sequence) > after_event);
        }
        if cursor_after_node.is_some() && nodes.is_empty() && cursor_after_event.is_none() {
            return Err(qerr(
                SimErrorCode::StaleSnapshot,
                true,
                "lineage cursor does not reference a remaining node",
            ));
        }
        let limit = (query.page.limit as usize).min(SIM_V2_QUERY_MAX_LINEAGE_NODES);
        let limit_events = (query.page.limit as usize).min(SIM_V2_QUERY_MAX_LINEAGE_EVENTS);
        let has_more_nodes = nodes.len() > limit;
        if has_more_nodes {
            nodes.truncate(limit);
        }
        if !query.include_events {
            events.clear();
        }
        let has_more_events = events.len() > limit_events;
        if has_more_events {
            events.truncate(limit_events);
        }
        let next_cursor = if has_more_nodes || has_more_events {
            let next_after_node = nodes
                .last()
                .map(|node| node.lineage_id)
                .or(cursor_after_node);
            let next_after_event = events
                .last()
                .map(|event| (event.tick, event.sequence))
                .or(cursor_after_event);
            let mut cursor = self.cursor_prefix(LINEAGE_CURSOR_MAGIC);
            match query.start_lineage_id {
                Some(value) => {
                    cursor.push(1);
                    cursor.extend_from_slice(&value.to_le_bytes());
                }
                None => {
                    cursor.push(0);
                    cursor.extend_from_slice(&0u64.to_le_bytes());
                }
            }
            cursor.push(u8::from(query.include_events));
            match next_after_node {
                Some(value) => {
                    cursor.push(1);
                    cursor.extend_from_slice(&value.to_le_bytes());
                }
                None => {
                    cursor.push(0);
                    cursor.extend_from_slice(&0u64.to_le_bytes());
                }
            }
            match next_after_event {
                Some((tick, sequence)) => {
                    cursor.push(1);
                    cursor.extend_from_slice(&tick.to_le_bytes());
                    cursor.extend_from_slice(&sequence.to_le_bytes());
                }
                None => {
                    cursor.push(0);
                    cursor.extend_from_slice(&0u64.to_le_bytes());
                    cursor.extend_from_slice(&0u64.to_le_bytes());
                }
            }
            Some(cursor)
        } else {
            None
        };
        let view = LineageViewV1 {
            snapshot: self.current_snapshot(),
            start_lineage_id: query.start_lineage_id,
            nodes,
            events,
            next_cursor,
        };
        view.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid LineageViewV1: {error}"),
            )
        })?;
        Ok(view)
    }

    pub(crate) fn query_analytics(
        &self,
        query: &GetAnalyticsQueryV1,
    ) -> Result<AnalyticsViewV1, SimV2ErrorV1> {
        self.charge_query_work_v2((self.sim.metrics().len() as u64).max(1))?;
        let snapshot_tick = self.tick_u64();
        let mut rows: Vec<MetricRow> = self
            .sim
            .metrics()
            .iter()
            .copied()
            .filter(|row| {
                let tick = row.tick.get();
                tick >= query.from_tick && tick <= query.to_tick && tick <= snapshot_tick
            })
            .collect();
        rows.sort_by_key(|row| row.tick.get());
        let max_samples = (query.max_samples as usize).min(SIM_V2_QUERY_MAX_ANALYTICS_SAMPLES);
        let truncated = rows.len() > max_samples;
        if truncated {
            rows.truncate(max_samples);
        }
        let last_metrics = self.sim.last_metrics();
        let samples: Vec<AnalyticsSampleV1> = rows
            .iter()
            .map(|row| {
                let field_totals = match last_metrics {
                    Some(metrics) if metrics.tick.get() == row.tick.get() => metrics
                        .field_totals
                        .iter()
                        .take(vitagene_protocol::sim_v2_queries::SIM_V2_QUERY_MAX_ANALYTICS_FIELD_TOTALS)
                        .map(|total| AnalyticsFieldTotalV1 {
                            field_id: total.field_id,
                            total_q16_16: total.total.to_raw(),
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                AnalyticsSampleV1 {
                    tick: row.tick.get(),
                    cell_count: row.cell_count,
                    organism_count: row.organism_count,
                    unique_genomes: row.unique_genomes,
                    median_birth_depth_q16_16: row.median_birth_depth.map(Fx::to_raw),
                    median_birth_depth_x2: row.median_birth_depth_x2,
                    p95_birth_depth_q16_16: row.p95_birth_depth.map(Fx::to_raw),
                    max_birth_depth: row.max_birth_depth,
                    mean_energy_q16_16: row.mean_energy.map(Fx::to_raw),
                    median_energy_q16_16: row.median_energy.map(Fx::to_raw),
                    mean_age_ticks: row.mean_age,
                    diversity_q16_16: row.diversity.map(Fx::to_raw),
                    gini_simpson_q16_16: row.gini_simpson.map(Fx::to_raw),
                    shannon_entropy_q16_16: row.shannon_entropy.map(Fx::to_raw),
                    effective_genomes_q16_16: row.effective_genomes.map(Fx::to_raw),
                    largest_organism_size: row.largest_organism_size,
                    mean_organism_size_q16_16: row.mean_organism_size.map(Fx::to_raw),
                    field_totals,
                }
            })
            .collect();
        let view = AnalyticsViewV1 {
            snapshot: self.current_snapshot(),
            from_tick: query.from_tick,
            to_tick: query.to_tick,
            samples,
            truncated,
        };
        view.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid AnalyticsViewV1: {error}"),
            )
        })?;
        Ok(view)
    }
}

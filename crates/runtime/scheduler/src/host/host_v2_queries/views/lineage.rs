use super::*;

impl HostCore {
    pub(crate) fn query_lineage(
        &self,
        query: &GetLineageQueryV1,
    ) -> Result<LineageViewV1, SimV2ErrorV1> {
        let graph = self.sim.lineage();
        let observations = if query.include_events {
            self.observed_lineage_events.as_slice()
        } else {
            &[]
        };
        let lineage_work = (graph.len() as u64)
            .saturating_add(observations.len() as u64)
            .saturating_mul(2)
            .max(1);
        self.charge_query_work_v2(lineage_work)?;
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
        let limit = (query.page.limit as usize).min(SIM_V2_QUERY_MAX_LINEAGE_NODES);
        let limit_events = (query.page.limit as usize).min(SIM_V2_QUERY_MAX_LINEAGE_EVENTS);
        let primary = |id| graph.record(id).map(|record| record.event_id.raw());
        let mut mutation_counts: BTreeMap<u64, u32> = BTreeMap::new();
        let mut nodes: Vec<LineageNodeV1> = Vec::with_capacity(graph.len().min(limit + 1));
        for record in graph.iter_by_event() {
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
                .and_then(|parent| primary(*parent));
            let mutation_count = if record.is_origin() {
                0
            } else {
                parent_lineage_id
                    .and_then(|parent| mutation_counts.get(&parent).copied())
                    .unwrap_or(0)
                    .saturating_add(1)
            };
            if primary(record.genome_id) == Some(event_id) {
                mutation_counts.insert(event_id, mutation_count);
            }
            if query.start_lineage_id.is_some_and(|start| event_id < start)
                || cursor_after_node.is_some_and(|after| event_id <= after)
            {
                continue;
            }
            nodes.push(LineageNodeV1 {
                lineage_id: event_id,
                parent_lineage_id,
                birth_tick: record.tick.get(),
                birth_depth: record.birth_depth,
                genome_digest: Digest::from_bytes(digest),
                mutation_count,
            });
            if nodes.len() > limit {
                break;
            }
        }

        struct PendingEvent {
            tick: u64,
            sort_key: (u8, u64, u64, u64),
            primary_lineage: u64,
            payload: LineageEventPayloadV1,
        }
        let mut pending_events: Vec<PendingEvent> = Vec::new();
        // The same program can arise in several independent divisions.
        // Resolve observations by cell, genome and tick before filtering.
        let mut occurrences = BTreeMap::new();
        if query.include_events {
            for record in graph.iter_by_event() {
                let event_id = record.event_id.raw();
                if !observations.is_empty() {
                    occurrences.insert(
                        (
                            record.cell_id.raw(),
                            record.genome_id.raw(),
                            record.tick.get(),
                        ),
                        event_id,
                    );
                }
                if query.start_lineage_id.is_some_and(|start| event_id < start) {
                    continue;
                }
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
                    let Some(donor_event) = primary(edge.parent_genome_id) else {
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
        }
        for observed in observations {
            let occurrence = |cell, genome, tick| {
                occurrences
                    .range((cell, genome, 0)..=(cell, genome, tick))
                    .next_back()
                    .map(|(_, &event)| event)
                    .or_else(|| primary(GenomeId(genome)))
            };
            match *observed {
                ObservedLineageEvent::Division {
                    tick,
                    parent_cell_id,
                    child_cell_id,
                    parent_genome_id,
                    child_genome_id,
                } => {
                    let Some(parent_lineage) = occurrence(parent_cell_id, parent_genome_id, tick)
                    else {
                        continue;
                    };
                    let child_key = (child_cell_id, child_genome_id, tick);
                    let Some(child_lineage) = occurrences
                        .get(&child_key)
                        .copied()
                        .or_else(|| (child_genome_id == parent_genome_id).then_some(parent_lineage))
                        .or_else(|| primary(GenomeId(child_genome_id)))
                    else {
                        continue;
                    };
                    occurrences.insert(child_key, child_lineage);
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
                    let Some(lineage_id) = occurrence(cell_id, genome_id, tick) else {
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
        let has_more_nodes = nodes.len() > limit;
        if has_more_nodes {
            nodes.truncate(limit);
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

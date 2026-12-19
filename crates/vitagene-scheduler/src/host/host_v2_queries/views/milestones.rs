use super::*;

impl HostCore {
    pub(crate) fn query_milestones(
        &self,
        query: &GetMilestonesQueryV1,
    ) -> Result<MilestonesResultV1, SimV2ErrorV1> {
        self.charge_query_work_v2(
            (self.sim.metrics().len() as u64)
                .saturating_add(self.sim.cells().len() as u64)
                .saturating_add(1),
        )?;
        let current_tick = self.tick_u64();
        let config = DetectorConfig::default();
        let mut detector = MilestoneDetector::new(config.clone());
        let mut dto_events: Vec<MilestoneEventV1> = Vec::new();
        let rows: Vec<MetricRow> = self
            .sim
            .metrics()
            .iter()
            .copied()
            .filter(|row| row.tick.get() <= current_tick)
            .collect();
        let mut last_population_tick: Option<u64> = None;
        for row in &rows {
            let tick = row.tick;
            for event in detector.observe_population(tick, row.cell_count) {
                dto_events.push(map_analytics_milestone_event(&event));
            }
            last_population_tick = Some(tick.get());
        }
        let live_cells = u32::try_from(self.sim.cells().len()).unwrap_or(u32::MAX);
        if last_population_tick != Some(current_tick) {
            for event in detector.observe_population(Tick(current_tick), live_cells) {
                dto_events.push(map_analytics_milestone_event(&event));
            }
        }

        // Generation high-water/threshold derivation from recorded metrics
        // plus the current live depth distribution at the snapshot tick.
        let current_depths: Vec<u32> = self
            .sim
            .cells()
            .iter()
            .map(|cell| cell.birth_depth)
            .collect();
        let current_depth_stats = depth_stats(&current_depths);
        type DepthObservation = (u64, u32, Option<(i32, u64, u32)>);
        let mut scheduled: Vec<DepthObservation> = rows
            .iter()
            .filter_map(|row| {
                let stats = match (row.median_birth_depth, row.median_birth_depth_x2) {
                    (Some(median), Some(x2)) => {
                        Some((median.to_raw(), x2, row.max_birth_depth.unwrap_or(0)))
                    }
                    _ => None,
                };
                (stats.is_some()).then_some((row.tick.get(), row.cell_count, stats))
            })
            .collect();
        if last_population_tick != Some(current_tick) {
            scheduled.push((current_tick, live_cells, current_depth_stats));
        }
        scheduled.sort_by_key(|(tick, _, _)| *tick);
        let step = config.generation_step;
        let cooldown_ticks = config.cooldown_ticks;
        let mut overall_high_water_q16: Option<i32> = None;
        let mut overall_high_water_x2: Option<u64> = None;
        let mut next_threshold: u32 = 0;
        let mut highest_emitted: u32 = 0;
        let mut last_generation_emit_tick: Option<u64> = None;
        let mut generation_emitted_count: u32 = 0;
        for (tick, population, stats) in scheduled {
            let Some((median_raw, median_x2, max_depth)) = stats else {
                continue;
            };
            overall_high_water_q16 =
                Some(overall_high_water_q16.map_or(median_raw, |value| value.max(median_raw)));
            overall_high_water_x2 =
                Some(overall_high_water_x2.map_or(median_x2, |value| value.max(median_x2)));
            if step == 0 {
                continue;
            }
            if next_threshold == 0 {
                next_threshold = step;
            }
            let mut tier = next_threshold;
            let mut highest: Option<u32> = None;
            loop {
                if median_x2 < u64::from(tier).saturating_mul(2) {
                    break;
                }
                highest = Some(tier);
                match tier.checked_add(step) {
                    Some(value) => tier = value,
                    None => {
                        tier = u32::MAX;
                        break;
                    }
                }
            }
            next_threshold = tier;
            if let Some(threshold) = highest {
                let cooldown_ok = last_generation_emit_tick
                    .is_none_or(|last| tick.saturating_sub(last) >= cooldown_ticks);
                if cooldown_ok {
                    dto_events.push(MilestoneEventV1 {
                        sequence: 0,
                        tick,
                        reasons: vec![MilestoneReasonV1::GenerationThreshold {
                            threshold,
                            median_birth_depth_q16_16: median_raw,
                            lineage_id: None,
                        }],
                        metrics: MilestoneMetricsV1 {
                            population,
                            baseline_population: None,
                            median_birth_depth_q16_16: Some(median_raw),
                            median_birth_depth_x2: Some(median_x2),
                            max_birth_depth: Some(max_depth),
                            generation_threshold: Some(threshold),
                            organism_id: None,
                            organism_cell_count: None,
                            lineage_id: None,
                            lineage_distance_q16_16: None,
                            living_descendants: None,
                            vertical_transmissions: None,
                        },
                    });
                    last_generation_emit_tick = Some(tick);
                    highest_emitted = highest_emitted.max(threshold);
                    generation_emitted_count = generation_emitted_count.saturating_add(1);
                }
            }
        }
        dto_events.sort_by_key(|event| {
            (
                event.tick,
                event
                    .reasons
                    .iter()
                    .map(|reason| reason.category().as_u16())
                    .min()
                    .unwrap_or(0),
            )
        });
        for (index, event) in dto_events.iter_mut().enumerate() {
            event.sequence = index as u64 + 1;
        }
        dto_events.sort_by_key(|event| (event.tick, event.sequence));

        let after = match &query.page.cursor {
            Some(cursor) => {
                self.parse_cursor_header(
                    cursor,
                    MILESTONES_CURSOR_MAGIC,
                    MILESTONES_CURSOR_LEN,
                    "milestones",
                )?;
                let last_tick = read_cursor_u64(cursor, 44)?;
                let last_sequence = read_cursor_u64(cursor, 52)?;
                Some((last_tick, last_sequence))
            }
            None => None,
        };
        if let Some(after_key) = after {
            dto_events.retain(|event| (event.tick, event.sequence) > after_key);
            if dto_events.is_empty() {
                return Err(qerr(
                    SimErrorCode::StaleSnapshot,
                    true,
                    "milestones cursor does not reference a remaining event",
                ));
            }
        }
        let limit = (query.page.limit as usize).min(SIM_V2_QUERY_MAX_MILESTONE_EVENTS);
        let has_more = dto_events.len() > limit;
        if has_more {
            dto_events.truncate(limit);
        }
        let next_cursor = if has_more {
            let Some(last) = dto_events.last() else {
                return Err(qerr(
                    SimErrorCode::Internal,
                    false,
                    "milestones page has more events but no last event",
                ));
            };
            let mut cursor = self.cursor_prefix(MILESTONES_CURSOR_MAGIC);
            cursor.extend_from_slice(&last.tick.to_le_bytes());
            cursor.extend_from_slice(&last.sequence.to_le_bytes());
            Some(cursor)
        } else {
            None
        };

        let detector_state = if query.include_detector_state {
            let config_step = config.generation_step;
            let mut per_lineage_depths: BTreeMap<u64, Vec<u32>> = BTreeMap::new();
            for cell in self.sim.cells().iter() {
                if let Some(record) = self.sim.lineage().record(cell.genome) {
                    per_lineage_depths
                        .entry(record.lineage_id.raw())
                        .or_default()
                        .push(cell.birth_depth);
                }
            }
            let mut per_lineage_high_water = Vec::new();
            let mut per_lineage_next_threshold = Vec::new();
            for (lineage_id, depths) in per_lineage_depths {
                let Some((median_q16, median_x2, _)) = depth_stats(&depths) else {
                    continue;
                };
                per_lineage_high_water.push(LineageHighWaterV1 {
                    lineage_id,
                    high_water_q16_16: median_q16,
                });
                per_lineage_next_threshold.push(LineageThresholdV1 {
                    lineage_id,
                    threshold: next_generation_threshold(
                        Some(median_x2),
                        Some(median_q16),
                        config_step,
                    ),
                });
            }
            let generation = GenerationDetectorStateV1 {
                overall_high_water_q16_16: overall_high_water_q16,
                overall_high_water_x2,
                per_lineage_high_water,
                next_generation_threshold: if overall_high_water_x2.is_none()
                    && overall_high_water_q16.is_none()
                {
                    0
                } else {
                    next_generation_threshold(
                        overall_high_water_x2,
                        overall_high_water_q16,
                        config_step,
                    )
                },
                highest_threshold_emitted: highest_emitted,
                per_lineage_next_threshold,
                per_lineage_highest_threshold_emitted: Vec::new(),
            };
            let analytics_state = detector.state();
            let mut cooldowns = analytics_state.cooldowns.last_emitted.clone();
            let mut emitted_counts = analytics_state.emitted_counts.clone();
            if generation_emitted_count > 0 {
                let count = emitted_counts
                    .entry(MilestoneCategory::Generation)
                    .or_insert(0);
                *count = count.saturating_add(generation_emitted_count);
                if let Some(tick) = last_generation_emit_tick {
                    cooldowns.insert(MilestoneCategory::Generation, Tick(tick));
                }
            }
            Some(detector_state_to_dto(
                analytics_state,
                generation,
                &cooldowns,
                &emitted_counts,
            ))
        } else {
            None
        };
        let result = MilestonesResultV1 {
            snapshot: self.current_snapshot(),
            events: dto_events,
            detector_state,
            next_cursor,
        };
        result.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid MilestonesResultV1: {error}"),
            )
        })?;
        Ok(result)
    }
}

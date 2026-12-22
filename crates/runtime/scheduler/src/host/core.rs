use super::*;

impl HostCore {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        sim: Simulation,
        shared: Arc<HostShared>,
        identity: Arc<Mutex<HostIdentity>>,
        world_id: WorldId,
        branch_id: BranchId,
        world_epoch: u64,
        persistence: Option<HostPersistence>,
        trusted_ui_token: u64,
        limits: HostLimits,
    ) -> Self {
        let mutation_event_cursor = sim.lineage().next_event_id().raw().saturating_sub(1);
        let lineage_observations =
            host_v2_queries::LineageObservations::start_new(sim.tick().get(), &sim);
        Self {
            chronicle: crate::chronicle::Chronicle::new(&sim),
            extinction_watch: None,
            extinction_report: None,
            gas_monitor: crate::GasMonitor::new(&sim),
            sim,
            shared,
            identity,
            world_id,
            branch_id,
            world_epoch,
            revision: 0,
            state: SimState::Paused,
            speed_numerator: 1,
            speed_denominator: 1,
            next_frame_id: 1,
            next_subscription_id: 1,
            subscription: None,
            trace_subscriptions: BTreeMap::new(),
            next_breakpoint_id: 1,
            breakpoints: BTreeMap::new(),
            cache: BTreeMap::new(),
            cache_order: VecDeque::new(),
            v2_cache: BTreeMap::new(),
            v2_cache_order: VecDeque::new(),
            v2_query_cache: BTreeMap::new(),
            v2_query_cache_order: VecDeque::new(),
            observed_lineage_events: Vec::new(),
            lineage_observations,
            lineage_index_cache: RefCell::new(None),
            mutation_event_cursor,
            sidecar_command_seq: 1,
            trusted_ui_token,
            next_event_seq: 1,
            pending_step: None,
            persistence,
            rate_window_start: Instant::now(),
            rate_window_count: 0,
            active_cancel: CancelToken::new(),
            query_work_remaining: Cell::new(limits.query_work_budget),
            limits,
        }
    }

    pub(super) fn set_active_cancel(&mut self, cancel: CancelToken) {
        self.active_cancel = cancel;
    }

    pub(super) fn clear_active_cancel(&mut self) {
        self.active_cancel = CancelToken::new();
    }

    pub(super) fn is_cancelled(&self) -> bool {
        self.active_cancel.is_cancelled()
    }

    pub(super) fn check_cancelled(&self) -> Result<(), SimErrorV1> {
        if self.is_cancelled() {
            Err(limits::cancelled_error())
        } else {
            Ok(())
        }
    }

    pub(super) fn check_cancelled_v2(&self) -> Result<(), vitagene_protocol::sim_v2::SimV2ErrorV1> {
        self.check_cancelled().map_err(|error| {
            vitagene_protocol::sim_v2::SimV2ErrorV1::core(error.code, error.retryable, error.detail)
        })
    }

    pub(super) fn take_rate_limit_slot(&mut self) -> Result<(), SimErrorV1> {
        let now = Instant::now();
        if now.duration_since(self.rate_window_start) >= self.limits.rate_limit_window {
            self.rate_window_start = now;
            self.rate_window_count = 0;
        }
        if self.rate_window_count >= self.limits.max_requests_per_window {
            return Err(protocol_error(
                SimErrorCode::QuotaExceeded,
                true,
                format!(
                    "host request rate limit exceeded: max {} requests per {} ms",
                    self.limits.max_requests_per_window,
                    self.limits.rate_limit_window.as_millis()
                ),
            ));
        }
        self.rate_window_count = self.rate_window_count.saturating_add(1);
        Ok(())
    }

    pub(super) fn begin_query_budget(&self) {
        self.query_work_remaining.set(self.limits.query_work_budget);
    }

    pub(super) fn charge_query_work(&self, units: u64) -> Result<(), SimErrorV1> {
        self.check_cancelled()?;
        let remaining = self.query_work_remaining.get();
        match remaining.checked_sub(units) {
            Some(next) => {
                self.query_work_remaining.set(next);
                Ok(())
            }
            None => Err(protocol_error(
                SimErrorCode::QuotaExceeded,
                true,
                format!(
                    "query work budget {} exceeded; narrow the request or paginate",
                    self.limits.query_work_budget
                ),
            )),
        }
    }

    pub(super) fn charge_query_work_v2(
        &self,
        units: u64,
    ) -> Result<(), vitagene_protocol::sim_v2::SimV2ErrorV1> {
        self.charge_query_work(units).map_err(|error| {
            vitagene_protocol::sim_v2::SimV2ErrorV1::core(error.code, error.retryable, error.detail)
        })
    }

    pub(super) fn sync_identity(&self) {
        #[cfg(feature = "virtual-cluster")]
        if let Some(source) = lock(&self.shared.regions).clone() {
            source.set_territory(self.sim.config().territory_side);
        }
        let config = crate::snapshot_v2::world_config_to_v2(self.sim.config(), self.world_id)
            .ok()
            .map(Arc::new);
        let mut identity = lock(&self.identity);
        identity.world_id = self.world_id;
        identity.branch_id = self.branch_id;
        identity.world_epoch = self.world_epoch;
        identity.config = config;
    }

    pub(super) fn clear_session_state(&mut self) {
        self.extinction_watch = None;
        self.extinction_report = None;
        self.chronicle = crate::chronicle::Chronicle::new(&self.sim);
        self.subscription = None;
        self.trace_subscriptions.clear();
        self.breakpoints.clear();
        self.pending_step = None;
        self.v2_query_cache.clear();
        self.v2_query_cache_order.clear();
        self.observed_lineage_events.clear();
        let tick = self.tick_u64();
        self.lineage_observations.start_restored(tick, &self.sim);
        self.lineage_index_cache.borrow_mut().take();
        self.mutation_event_cursor = self.sim.lineage().next_event_id().raw().saturating_sub(1);
        self.sim.set_capture_plan(TickCapturePlan::default());
    }

    pub(super) fn push_checkpoint_failed(&mut self, job_id: JobId, error: &SimErrorV1) {
        self.push_event(SimEventPayloadV1::CheckpointFailed(
            CheckpointFailedEventV1 {
                job_id,
                error: error.clone(),
            },
        ));
    }

    pub(super) fn tick_u64(&self) -> u64 {
        self.sim.tick().get()
    }

    pub(super) fn current_snapshot(&self) -> SnapshotRefV1 {
        SnapshotRefV1 {
            world_epoch: self.world_epoch,
            branch_id: self.branch_id,
            tick: self.tick_u64(),
            revision: self.revision,
            snapshot_token: None,
        }
    }

    pub(super) fn base_reply(&self, request: &SimRequestV1, status: SimStatus) -> SimReplyV1 {
        SimReplyV1 {
            request_id: request.request_id,
            message_type: request.message_type(),
            world_epoch: self.world_epoch,
            branch_id: self.branch_id,
            revision: self.revision,
            status,
            accepted_at_tick: None,
            applied_at_tick: None,
            effective_from_tick: None,
            body: SimReplyBodyV1::Empty,
        }
    }

    pub(super) fn error_reply(
        &self,
        request: &SimRequestV1,
        status: SimStatus,
        code: SimErrorCode,
        retryable: bool,
        detail: impl Into<String>,
    ) -> SimReplyV1 {
        let mut reply = self.base_reply(request, status);
        reply.accepted_at_tick = Some(self.tick_u64());
        reply.body = SimReplyBodyV1::Error(protocol_error(code, retryable, detail));
        reply
    }

    pub(super) fn result_reply(
        &self,
        request: &SimRequestV1,
        status: SimStatus,
        result: SimReplyResultV1,
    ) -> SimReplyV1 {
        let mut reply = self.base_reply(request, status);
        reply.accepted_at_tick = Some(self.tick_u64());
        reply.body = SimReplyBodyV1::Result(result);
        reply
    }

    pub(super) fn cache_insert(&mut self, request: &SimRequestV1, reply: &SimReplyV1) {
        let key = (request.session_id, request.request_id);
        if self.cache.contains_key(&key) {
            return;
        }
        while self.cache.len() >= MAX_REQUEST_CACHE {
            if let Some(oldest) = self.cache_order.pop_front() {
                self.cache.remove(&oldest);
            } else {
                break;
            }
        }
        self.cache_order.push_back(key);
        self.cache.insert(key, (request.clone(), reply.clone()));
    }

    pub(super) fn respond_now(
        &mut self,
        request: &SimRequestV1,
        reply_tx: SyncSender<SimReplyV1>,
        reply: SimReplyV1,
    ) {
        debug_assert!(reply.validate().is_ok());
        self.cache_insert(request, &reply);
        let _ = reply_tx.try_send(reply);
    }

    pub(super) fn push_event(&mut self, payload: SimEventPayloadV1) {
        let sequence = self.next_event_seq;
        self.next_event_seq = self.next_event_seq.saturating_add(1);
        self.shared.push_event(SimEventV1 {
            world_id: self.world_id,
            branch_id: self.branch_id,
            world_epoch: self.world_epoch,
            tick: self.tick_u64(),
            sequence,
            payload,
        });
    }

    pub(super) fn push_state_event(&mut self, state: SimState) {
        let revision = self.revision;
        self.push_event(SimEventPayloadV1::StateChanged(StateChangedEventV1 {
            state,
            revision,
        }));
    }

    pub(super) fn push_simulation_error(&mut self, error: &SimErrorV1) {
        self.push_event(SimEventPayloadV1::SimulationError(SimulationErrorEventV1 {
            code: error.code,
            recoverable: false,
            detail: truncate_utf8(&error.detail, SIM_MAX_DETAIL_BYTES),
        }));
    }

    pub(super) fn tick_period(&self) -> Duration {
        let base_hz = u128::from(self.sim.config().cadence.base_hz.max(1));
        let numerator = u128::from(self.speed_numerator.max(1));
        let denominator = u128::from(self.speed_denominator.max(1));
        let nanos = (1_000_000_000u128)
            .saturating_mul(denominator)
            .checked_div(base_hz.saturating_mul(numerator))
            .unwrap_or(1_000_000_000)
            .clamp(1, u128::from(u64::MAX));
        Duration::from_nanos(nanos as u64)
    }

    pub(super) fn frame_period(&self) -> Option<Duration> {
        let subscription = self.subscription?;
        let rate = u64::from(subscription.max_rate_hz.max(1));
        Some(Duration::from_nanos(1_000_000_000_u64.div_ceil(rate)))
    }

    pub(super) fn publish_due_frame(&mut self, deadline: &mut Option<Instant>, now: Instant) {
        if deadline.is_none_or(|due| now < due) {
            return;
        }
        // A subscription caps capture starts. Never replay elapsed display
        // deadlines after a slow tick. Snapshot work belongs to this period.
        *deadline = self.frame_period().map(|period| now + period);
        if deadline.is_some() {
            self.publish_frame(SimState::Running);
        }
    }

    pub(super) fn publish_frame(&mut self, state: SimState) {
        let frame_id = self.next_frame_id;
        self.next_frame_id = self.next_frame_id.saturating_add(1);
        let mut frame =
            match self
                .sim
                .snapshot_frame(frame_id, self.world_id, self.branch_id, self.revision)
            {
                Ok(frame) => frame,
                Err(error) => {
                    self.shared.record_frame_failure();
                    let err = internal_error(format!("failed to build SimFrameV1: {error}"));
                    self.push_simulation_error(&err);
                    return;
                }
            };
        frame.world_epoch = self.world_epoch;
        frame.summary.state = state;
        frame.summary.speed_numerator = self.speed_numerator;
        frame.summary.speed_denominator = self.speed_denominator;
        if frame.validate().is_ok() {
            self.shared.publish_frame(
                frame,
                Arc::new(LocalObservations {
                    tick: self.tick_u64(),
                    gas: self.gas_monitor.as_ref().map(|m| m.report(&self.sim)),
                    chronicle: self.chronicle.report(),
                    extinction: self.extinction_report.clone(),
                    seasonal_phase: self.sim.seasonal_phase(),
                    seasonal_toxin_raw: self.sim.gas_activity().seasonal_toxin_raw,
                }),
            );
        } else {
            self.shared.record_frame_failure();
        }
    }

    pub(super) fn ensure_debug_state(
        &self,
    ) -> Result<(), (SimStatus, SimErrorCode, bool, &'static str)> {
        match self.state {
            SimState::Paused | SimState::Running | SimState::Stepping => Ok(()),
            SimState::Restoring => Err((
                SimStatus::Rejected,
                SimErrorCode::Busy,
                true,
                "debugger state cannot change while restoring",
            )),
            SimState::Error => Err((
                SimStatus::Rejected,
                SimErrorCode::InvalidState,
                false,
                "debugger state cannot change in error state",
            )),
        }
    }

    pub(super) fn empty_reply(&self, request: &SimRequestV1, status: SimStatus) -> SimReplyV1 {
        let mut reply = self.base_reply(request, status);
        reply.accepted_at_tick = Some(self.tick_u64());
        reply.body = SimReplyBodyV1::Empty;
        reply
    }

    pub(super) fn sync_capture_plan(&mut self) {
        let mut instruction_cells = BTreeSet::new();
        for subscription in self.trace_subscriptions.values() {
            for raw in &subscription.filter.cell_ids {
                instruction_cells.insert(CellId::new(*raw));
            }
        }
        for breakpoint in self.breakpoints.values() {
            if breakpoint.enabled
                && !matches!(breakpoint.spec, BreakpointSpecV1::DivisionOrDeath { .. })
            {
                instruction_cells.insert(CellId::new(breakpoint.spec.cell_id()));
            }
        }
        self.sim
            .set_capture_plan(TickCapturePlan { instruction_cells });
    }

    pub(super) fn build_trace_entry(
        filter: &TraceFilterV1,
        entry: &CapturedTraceEntry,
        genome: GenomeRefV1,
        sequence: u64,
    ) -> TraceEntryV1 {
        let register_deltas = if filter.include_registers {
            entry
                .register_deltas
                .iter()
                .map(|delta| TraceRegisterDeltaV1 {
                    register_index: delta.register_index,
                    before_q16_16: delta.before_q16_16,
                    after_q16_16: delta.after_q16_16,
                })
                .collect()
        } else {
            Vec::new()
        };
        let memory_deltas = if filter.include_memory_writes {
            entry
                .memory_deltas
                .iter()
                .map(|delta| TraceMemoryDeltaV1 {
                    address: delta.address,
                    before_raw: delta.before_raw,
                    after_raw: delta.after_raw,
                })
                .collect()
        } else {
            Vec::new()
        };
        TraceEntryV1 {
            sequence,
            tick: entry.tick,
            cell_id: entry.cell_id,
            genome,
            gene_index: entry.gene_index,
            ip_before: entry.ip_before,
            instruction_word: entry.instruction_word,
            flags_before: entry.flags_before,
            flags_after: entry.flags_after,
            fuel_before: entry.fuel_before,
            fuel_after: entry.fuel_after,
            energy_before_q16_16: entry.energy_before_q16_16,
            energy_after_q16_16: entry.energy_after_q16_16,
            register_deltas,
            memory_deltas,
            intent: if filter.include_intents {
                entry.intent
            } else {
                None
            },
            fault: entry.fault,
        }
    }

    /// Commits one completed tick's debugger capture: append trace entries to
    /// subscription rings (emitting `TraceDropped` on overflow) and evaluate
    /// enabled breakpoints at the tick boundary (emitting `BreakpointHit`).
    /// Returns true for debugger breakpoints or an enabled extinction stop.
    pub(super) fn commit_completed_tick(&mut self) -> bool {
        let extinct = self.observe_extinction();
        self.chronicle.observe(&self.sim);
        if let Some(monitor) = &mut self.gas_monitor {
            monitor.observe(&self.sim);
        }
        let capture = self.sim.take_tick_capture();
        let tick = self.tick_u64();
        for division in &capture.divisions {
            self.observed_lineage_events
                .push(host_v2_queries::ObservedLineageEvent::Division {
                    tick: division.tick,
                    parent_cell_id: division.parent_cell_id,
                    child_cell_id: division.child_cell_id,
                    parent_genome_id: division.parent_genome_id.raw(),
                    child_genome_id: division.child_genome_id.raw(),
                });
        }
        for death in &capture.deaths {
            self.observed_lineage_events
                .push(host_v2_queries::ObservedLineageEvent::Death {
                    tick: death.tick,
                    cell_id: death.cell_id,
                    genome_id: death.genome_id.raw(),
                });
        }
        let excess = self
            .observed_lineage_events
            .len()
            .saturating_sub(host_v2_queries::MAX_OBSERVED_LINEAGE_EVENTS);
        if excess > 0 {
            self.observed_lineage_events.drain(..excess);
            self.lineage_observations
                .record_observed_events_evicted(excess as u64);
        }
        for transfer in &capture.gene_transfers {
            self.lineage_observations.record_gene_transfer(transfer);
        }
        let division_markers: Vec<(u64, u64, u64, Option<GenomeRefV1>)> = capture
            .divisions
            .iter()
            .map(|division| {
                (
                    division.parent_cell_id,
                    division.child_cell_id,
                    division.tick,
                    self.genome_ref(division.child_genome_id),
                )
            })
            .collect();
        let live_measurements: Vec<(u64, i32, Option<i32>)> = self
            .sim
            .cells()
            .iter()
            .filter(|cell| cell.is_alive())
            .map(|cell| {
                let energy = (i64::from(cell.energy_raw.max(0)) * 256)
                    .clamp(i64::from(i32::MIN), i64::from(i32::MAX))
                    as i32;
                (cell.id.raw(), energy, Some(cell.b_raw))
            })
            .collect();
        self.lineage_observations.record_tick(
            self.tick_u64(),
            &division_markers,
            &live_measurements,
        );
        let new_records = self
            .sim
            .lineage()
            .records_sorted_after(vitagene_lineage::LineageEventId(self.mutation_event_cursor));
        // Several independent births and a transfer can all intern the
        // same genome on this tick. Only the actual child has a parent.
        let mut divisions = BTreeMap::new();
        if !new_records.is_empty() {
            for division in &capture.divisions {
                divisions.insert(division.child_cell_id, division);
            }
        }
        let mut mutation_events = Vec::with_capacity(new_records.len());
        for record in new_records {
            self.mutation_event_cursor = self.mutation_event_cursor.max(record.event_id.raw());
            let Some(genome) = self.genome_ref(record.genome_id) else {
                continue;
            };
            let mutation_kind = map_mutation_kind(record.mutation_kind);
            let mut parent_genomes: Vec<GenomeRefV1> = record
                .all_parent_ids()
                .into_iter()
                .filter_map(|id| self.genome_ref(id))
                .collect();
            parent_genomes.sort();
            parent_genomes.dedup();
            parent_genomes.truncate(SIM_MAX_MUTATION_EVENT_PARENTS);
            if mutation_kind.is_origin() {
                parent_genomes.clear();
            }
            let parent_cell_id = divisions
                .get(&record.cell_id.raw())
                .filter(|division| {
                    division.tick == record.tick.get()
                        && division.child_genome_id == record.genome_id
                        && division.parent_cell_id != record.cell_id.raw()
                })
                .map(|division| division.parent_cell_id);
            mutation_events.push(SimEventPayloadV1::Mutation(MutationEventV2 {
                lineage_event_id: record.event_id.raw(),
                mutation_kind,
                cell_id: record.cell_id.raw(),
                parent_cell_id,
                genome,
                parent_genomes,
                lineage_id: record.lineage_id.raw(),
                birth_depth: record.birth_depth,
            }));
        }
        for event in mutation_events {
            self.push_event(event);
        }
        self.emit_vfx_events(&capture);
        let needed_genomes: BTreeSet<GenomeId> = capture
            .entries
            .iter()
            .map(|entry| entry.genome_id)
            .collect();
        let mut genome_refs: BTreeMap<GenomeId, GenomeRefV1> = BTreeMap::new();
        for genome_id in needed_genomes {
            if let Some(reference) = self.genome_ref(genome_id) {
                genome_refs.insert(genome_id, reference);
            }
        }
        let mut dropped_events = Vec::new();
        for subscription in self.trace_subscriptions.values_mut() {
            let dropped_before = subscription.dropped_count;
            for entry in &capture.entries {
                if !subscription.matches(entry) {
                    continue;
                }
                let Some(genome) = genome_refs.get(&entry.genome_id) else {
                    continue;
                };
                let sequence = subscription.next_sequence;
                subscription.next_sequence = subscription.next_sequence.saturating_add(1);
                let protocol_entry =
                    Self::build_trace_entry(&subscription.filter, entry, genome.clone(), sequence);
                subscription.push(protocol_entry);
                let hit_count = subscription.next_hit_count(entry);
                let v2_entry = host_v2_queries::build_trace_entry_v2(
                    &subscription.filter,
                    entry,
                    genome.clone(),
                    sequence,
                    hit_count,
                );
                subscription.push_v2(v2_entry);
            }
            if subscription.dropped_count > dropped_before {
                dropped_events.push(TraceDroppedEventV1 {
                    subscription_id: subscription.id,
                    dropped_count: subscription.dropped_count,
                    oldest_available_sequence: subscription.oldest_available_sequence(),
                });
            }
        }
        for event in dropped_events {
            self.push_event(SimEventPayloadV1::TraceDropped(event));
        }
        let mut hits = Vec::new();
        for breakpoint in self.breakpoints.values() {
            if !breakpoint.enabled {
                continue;
            }
            if let Some((gene_index, ip)) = capture.match_breakpoint(&breakpoint.spec) {
                hits.push(BreakpointHitEventV1 {
                    breakpoint_id: breakpoint.id,
                    cell_id: breakpoint.spec.cell_id(),
                    gene_index,
                    ip,
                    hit_tick: tick,
                });
            }
        }
        let hit = !hits.is_empty();
        for hit in hits {
            self.push_event(SimEventPayloadV1::BreakpointHit(hit));
        }
        hit || extinct
    }
}

fn map_mutation_kind(kind: vitagene_lineage::MutationKind) -> MutationKindV2 {
    use vitagene_lineage::MutationKind as Kind;
    match kind {
        Kind::Founder => MutationKindV2::Founder,
        Kind::Root => MutationKindV2::Root,
        Kind::Point => MutationKindV2::Point,
        Kind::Substitution => MutationKindV2::Substitution,
        Kind::Insertion => MutationKindV2::Insertion,
        Kind::Deletion => MutationKindV2::Deletion,
        Kind::DuplicationGene => MutationKindV2::DuplicationGene,
        Kind::DuplicationSegment => MutationKindV2::DuplicationSegment,
        Kind::Inversion => MutationKindV2::Inversion,
        Kind::Translocation => MutationKindV2::Translocation,
        Kind::Crossover => MutationKindV2::Crossover,
        Kind::Regulatory => MutationKindV2::Regulatory,
        Kind::HorizontalTransfer => MutationKindV2::HorizontalTransfer,
        Kind::GenomeDuplication => MutationKindV2::GenomeDuplication,
        Kind::UserInjection => MutationKindV2::UserInjection,
    }
}

#[allow(unused_imports)]
use crate::*;

impl DesktopRuntime {
    pub(crate) fn reset_cell_query_state(&mut self) {
        self.phenotype_ui.reset_selected();
        self.cell_details = None;
        self.pending_cell_query = None;
        self.pending_cell_query_retry = None;
        self.cell_query_attempt = 0;
        self.last_cell_query_snapshot = None;
        self.last_cell_query_error = None;
        self.shared.borrow_mut().selected_genome_slot = None;
    }

    pub(crate) fn cell_query_retry_delay(failed_attempt: u8) -> Duration {
        Duration::from_millis(
            CELL_QUERY_RETRY_BASE_MS.saturating_mul(u64::from(failed_attempt.max(1))),
        )
    }

    /// Schedules a bounded retry for the same snapshot key. Selection is never
    /// touched here; a terminal error remains visible to the inspector.
    pub(crate) fn schedule_cell_query_retry(
        &mut self,
        key: (u64, u64, u64),
        failed_attempt: u8,
        now: Instant,
    ) {
        if failed_attempt >= MAX_CELL_QUERY_ATTEMPTS {
            self.pending_cell_query_retry = None;
            return;
        }
        let next_attempt = failed_attempt.saturating_add(1);
        self.pending_cell_query_retry = Some(CellQueryRetry {
            key,
            next_attempt,
            not_before: now + Self::cell_query_retry_delay(failed_attempt),
        });
        self.poll_requested = true;
    }

    pub(crate) fn drain_query_results(&mut self, now: Instant) {
        for reply in self.bridge.take_checkpoint_results() {
            self.handle_checkpoint_command_reply(reply, now);
        }
        for reply in self.bridge.take_query_results() {
            self.handle_query_reply(reply, now);
        }
        for reply in self.bridge.take_debug_results() {
            self.handle_debug_reply(reply);
        }
        for event in self.bridge.take_debug_events() {
            self.handle_debug_event(event);
        }
        for reply in self.bridge.take_v2_results() {
            self.handle_v2_reply(reply, now);
        }
    }

    /// Correlates one query reply with its in-flight request (`GetCell`,
    /// Genome Viewer or Live Debugger trace page).
    pub(crate) fn handle_query_reply(&mut self, reply: QueryReply, now: Instant) {
        self.handle_non_cell_query_reply(&reply, now);
        let Some(pending) = self.pending_cell_query.as_ref() else {
            // Late/unsolicited reply after selection/context reset: ignore.
            return;
        };
        if pending.request_id != reply.request_id {
            return;
        }
        let Some(pending) = self.pending_cell_query.take() else {
            return;
        };
        let key = (
            pending.snapshot.tick,
            pending.snapshot.revision,
            pending.cell_id,
        );
        match reply.result {
            Ok(SimReplyResultV1::Cell(details)) => {
                if details.cell_id == pending.cell_id
                    && details.snapshot.world_epoch == pending.snapshot.world_epoch
                    && details.snapshot.branch_id == pending.snapshot.branch_id
                    && details.snapshot.tick == pending.snapshot.tick
                    && details.snapshot.revision == pending.snapshot.revision
                {
                    let genome = details.genome.clone();
                    let snapshot_ref = details.snapshot.clone();
                    let cell_id = details.cell_id;
                    self.cell_details = Some(CachedCellDetails {
                        snapshot: details.snapshot.clone(),
                        details,
                    });
                    self.refresh_selected_genome_slot();
                    self.request_genome_view(&genome);
                    self.request_selected_phenotype(snapshot_ref, cell_id);
                    self.last_cell_query_error = None;
                    self.pending_cell_query_retry = None;
                    self.cell_query_attempt = 0;
                    self.record_onboarding_event(OnboardingEvent::CellDetailsLoaded);
                }
            }
            Ok(_) => {}
            Err(error) => {
                let running_now = self.bridge.status().state == SimState::Running
                    || self
                        .frames
                        .current_frame
                        .as_ref()
                        .is_some_and(|frame| frame.summary.state == SimState::Running);
                if running_now
                    && (error.code == SimErrorCode::StaleSnapshot
                        || error.code == SimErrorCode::Busy)
                {
                    // Expected race while the wall-clock host is running: the
                    // committed tick moved past the frame snapshot before the
                    // worker handled GetCell. Stay quiet, drop any retry state
                    // and let the next paused/step frame fetch authoritative
                    // details instead of flashing a retry banner.
                    self.last_cell_query_error = None;
                    self.pending_cell_query_retry = None;
                    self.cell_query_attempt = 0;
                    self.last_cell_query_snapshot = None;
                } else {
                    self.last_cell_query_error = Some(error.clone());
                    if error.retryable {
                        self.schedule_cell_query_retry(key, pending.attempt, now);
                    } else {
                        self.pending_cell_query_retry = None;
                    }
                }
            }
        }
    }

    pub(crate) fn maybe_query_cell_details(&mut self, now: Instant) {
        if self.pending_cell_query.is_some() {
            return;
        }
        let Some(frame) = self.frames.current_frame.clone() else {
            return;
        };
        let selected = {
            let shared = self.shared.borrow();
            shared
                .selection
                .as_ref()
                .map(|selection| (selection.reference.cell_id, selection.reference.clone()))
        };
        let Some((cell_id, reference)) = selected else {
            return;
        };
        if !reference.matches_context(&frame) || find_cell(&frame, cell_id).is_none() {
            return;
        }
        if frame.summary.state == SimState::Running {
            // SimHost validates SnapshotRefV1 strictly against the committed
            // tick/revision. A frame delivered while the wall-clock host is
            // running is already one or more ticks behind when GetCell reaches
            // the worker, so periodic running refreshes would deterministically
            // fail with StaleSnapshot and flash the retry banner. Keep the live
            // frame data flowing and fetch exact GetCell details immediately
            // on pause/step/keyframe instead.
            self.pending_cell_query_retry = None;
            if self
                .last_cell_query_error
                .as_ref()
                .is_some_and(|error| error.code == SimErrorCode::StaleSnapshot || error.retryable)
            {
                self.last_cell_query_error = None;
            }
            return;
        }
        // Throttle background `GetCell` refreshes while the world is running:
        // querying every 30 Hz frame floods the bridge worker and makes the
        // inspector values churn. Paused/step/keyframe frames still fetch the
        // exact snapshot so single-step inspection stays authoritative.
        let cached = self.cell_details.as_ref().filter(|cache| {
            cache.details.cell_id == cell_id
                && cache.snapshot.world_epoch == frame.world_epoch
                && cache.snapshot.branch_id == frame.branch_id
        });
        let cached_matches = cached.is_some_and(|cache| {
            cache.snapshot.tick == frame.tick && cache.snapshot.revision == frame.revision
        });
        let refresh_due = match cached {
            Some(_) if cached_matches => false,
            Some(cache) if frame.summary.state == SimState::Running => {
                frame.tick
                    >= cache
                        .snapshot
                        .tick
                        .saturating_add(CELL_DETAILS_REFRESH_TICKS)
            }
            Some(_) => true,
            None => true,
        };
        if !refresh_due {
            return;
        }
        let query_key = (frame.tick, frame.revision, cell_id);
        if frame.summary.state == SimState::Running
            && let Some((last_tick, _, last_cell)) = self.last_cell_query_snapshot
            && last_cell == cell_id
            && last_tick != frame.tick
            && frame.tick < last_tick.saturating_add(CELL_DETAILS_REFRESH_TICKS)
        {
            // Previous attempt (successful or failed) belongs to a recent
            // running snapshot; wait for the next refresh window.
            return;
        }
        if self
            .last_cell_query_snapshot
            .is_some_and(|key| key != query_key)
        {
            // Frame advanced while the selection stayed put: start a fresh
            // query for the new committed snapshot and drop old retry state.
            self.last_cell_query_error = None;
            self.pending_cell_query_retry = None;
            self.cell_query_attempt = 0;
        }
        let attempt = if let Some(retry) = self.pending_cell_query_retry {
            if retry.key != query_key {
                self.pending_cell_query_retry = None;
                self.cell_query_attempt = 0;
                1
            } else if now < retry.not_before {
                return;
            } else {
                retry.next_attempt
            }
        } else if self.last_cell_query_snapshot == Some(query_key) {
            // Already attempted for this key and no retry is pending
            // (non-retryable error or retry budget exhausted).
            return;
        } else {
            1
        };
        let snapshot = SnapshotRefV1 {
            world_epoch: frame.world_epoch,
            branch_id: frame.branch_id,
            tick: frame.tick,
            revision: frame.revision,
            snapshot_token: None,
        };
        match self.bridge.get_cell(snapshot.clone(), cell_id) {
            Ok(request_id) => {
                self.pending_cell_query = Some(PendingCellQuery {
                    request_id,
                    cell_id,
                    snapshot,
                    attempt,
                });
                self.last_cell_query_snapshot = Some(query_key);
                self.pending_cell_query_retry = None;
                self.cell_query_attempt = attempt;
                self.poll_requested = true;
            }
            Err(error) => {
                self.last_cell_query_snapshot = Some(query_key);
                self.cell_query_attempt = attempt;
                let retryable = error.retryable;
                self.last_cell_query_error = Some(error);
                if retryable {
                    self.schedule_cell_query_retry(query_key, attempt, now);
                } else {
                    self.pending_cell_query_retry = None;
                }
            }
        }
    }

    // ----------------------------------------------------------------------
    // Genome Viewer + Live Debugger state
    // ----------------------------------------------------------------------

    pub(crate) fn selected_cell_id(&self) -> Option<u64> {
        self.shared
            .borrow()
            .selection
            .as_ref()
            .map(|selection| selection.reference.cell_id)
    }
}

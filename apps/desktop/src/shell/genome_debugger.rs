#[allow(unused_imports)]
use crate::*;

impl DesktopRuntime {
    pub(crate) fn reset_genome_view(&mut self) {
        self.genome_view = GenomeViewerState::default();
        // Context/selection changes invalidate any apply proposal/approval
        // review; the local draft itself stays in the lab until another
        // genome is loaded.
        self.genome_lab.apply_state_mut().reset_all();
        if let Some(pending) = self.genome_lab_apply_pending
            && pending.operation != LabApplyOperation::ProposalMeta
        {
            self.genome_lab_apply_pending = None;
        }
    }

    pub(crate) fn request_genome_view(&mut self, genome: &GenomeRefV1) {
        if self.genome_view.genome.as_ref() == Some(genome)
            && (self.genome_view.bytes_len.is_some()
                || !self.genome_view.instructions.is_empty()
                || self.genome_view.pending_genome_request.is_some()
                || self.genome_view.pending_disassembly_request.is_some())
        {
            return;
        }
        self.genome_view = GenomeViewerState {
            genome: Some(genome.clone()),
            ..GenomeViewerState::default()
        };
        match self.bridge.get_genome(genome.clone()) {
            Ok(request_id) => {
                self.genome_view.pending_genome_request = Some(request_id);
                self.poll_requested = true;
            }
            Err(error) => {
                self.genome_view.last_error = Some(tr_fmt(
                    self.ui.language,
                    "genome.debugger.genome_error",
                    &[error.code.name(), &error.detail],
                ));
            }
        }
        match self.bridge.disassemble_genome(genome.clone()) {
            Ok(request_id) => {
                self.genome_view.pending_disassembly_request = Some(request_id);
                self.poll_requested = true;
            }
            Err(error) => {
                self.genome_view.last_error = Some(tr_fmt(
                    self.ui.language,
                    "genome.debugger.disassembly_error",
                    &[error.code.name(), &error.detail],
                ));
            }
        }
    }

    pub(crate) fn apply_genome_result(&mut self, result: GenomeResultV1) {
        self.genome_view.bytes_len = Some(result.genome_bytes.len());
        self.genome_view.bytes_preview =
            genome_preview_hex(&result.genome_bytes, MAX_GENOME_PREVIEW_BYTES);
        self.genome_view.raw_bytes = Some(result.genome_bytes.clone());
        self.genome_view.genome = Some(result.genome.clone());
        self.genome_view.last_error = None;
        self.record_onboarding_event(OnboardingEvent::GenomeLoaded);
        // An explicit "Import selected cell" request opens a new draft tab
        // instead of replacing the active draft.
        if self.genome_lab_finish_pending_cell_import(&result) {
            return;
        }
        // Keep a visible applied result in the safe-apply dialog while the
        // post-apply GetCell/GetGenome refresh brings in the replacement
        // genome; a fresh genome selection still reloads the local draft.
        let preserve_applied =
            self.genome_lab
                .apply_state()
                .applied
                .as_ref()
                .is_some_and(|applied| match &applied.outcome {
                    vitagene_protocol::sim_v2::InterventionOutcomeV1::InjectedGenome {
                        genome,
                        ..
                    } => *genome == result.genome,
                    vitagene_protocol::sim_v2::InterventionOutcomeV1::ReplacedGenomeResetVm {
                        new_genome,
                        ..
                    } => *new_genome == result.genome,
                    _ => false,
                });
        if preserve_applied {
            return;
        }
        // Load the selected cell's canonical VGEN bytes into a local draft.
        // Draft loading never mutates the world or live VM registers.
        let _ = self
            .genome_lab
            .load_genome(Some(result.genome), &result.genome_bytes);
        self.genome_lab_sync_workspace_metadata();
    }

    pub(crate) fn apply_disassembly_result(
        &mut self,
        genome: GenomeRefV1,
        instructions: Vec<DisassemblyInstructionV1>,
    ) {
        self.genome_view.genome = Some(genome);
        self.genome_view.instructions = instructions;
        self.genome_view.last_error = None;
    }

    pub(crate) fn handle_non_cell_query_reply(&mut self, reply: &QueryReply, now: Instant) {
        if self.handle_capabilities_reply(reply) {
            return;
        }
        if self.handle_checkpoint_query_reply(reply, now) {
            return;
        }
        if self.handle_world_browser_query_reply(reply) {
            return;
        }
        if self.genome_view.pending_genome_request == Some(reply.request_id) {
            self.genome_view.pending_genome_request = None;
            match &reply.result {
                Ok(SimReplyResultV1::Genome(result)) => {
                    self.apply_genome_result(result.clone());
                }
                Ok(_) => {
                    self.genome_view.last_error =
                        Some(tr(self.ui.language, "genome.debugger.unexpected_reply"));
                    self.genome_lab_fail_pending_cell_import(tr(
                        self.ui.language,
                        "genome.debugger.unexpected_reply",
                    ));
                }
                Err(error) => {
                    let detail = tr_fmt(
                        self.ui.language,
                        "genome.debugger.genome_error",
                        &[error.code.name(), &error.detail],
                    );
                    self.genome_view.last_error = Some(detail.clone());
                    self.genome_lab_fail_pending_cell_import(detail);
                }
            }
            return;
        }
        if self.genome_view.pending_disassembly_request == Some(reply.request_id) {
            self.genome_view.pending_disassembly_request = None;
            match &reply.result {
                Ok(SimReplyResultV1::Disassembly(result)) => {
                    self.apply_disassembly_result(
                        result.genome.clone(),
                        result.instructions.clone(),
                    );
                }
                Ok(_) => {
                    self.genome_view.last_error = Some(tr(
                        self.ui.language,
                        "genome.debugger.disassembly_unexpected_reply",
                    ));
                }
                Err(error) => {
                    self.genome_view.last_error = Some(tr_fmt(
                        self.ui.language,
                        "genome.debugger.disassembly_error",
                        &[error.code.name(), &error.detail],
                    ));
                }
            }
            return;
        }
        if self.live_debugger.page_request == Some(reply.request_id) {
            self.live_debugger.page_request = None;
            match &reply.result {
                Ok(SimReplyResultV1::TracePage(page)) => {
                    self.apply_trace_page(page.clone());
                }
                Ok(_) => {
                    self.live_debugger.last_error =
                        Some(tr(self.ui.language, "debugger.trace.unexpected_reply"));
                    self.live_debugger.pages_in_refresh = 0;
                }
                Err(error) => {
                    self.live_debugger.last_error = Some(tr_fmt(
                        self.ui.language,
                        "debugger.trace.error",
                        &[error.code.name(), &error.detail],
                    ));
                    self.live_debugger.pages_in_refresh = 0;
                }
            }
        }
    }

    pub(crate) fn request_trace_page(&mut self, cursor: Option<Vec<u8>>) {
        if self.live_debugger.page_request.is_some() {
            return;
        }
        let Some(subscription) = self.live_debugger.subscription else {
            return;
        };
        match self
            .bridge
            .get_trace(subscription.subscription_id, TRACE_PAGE_LIMIT, cursor)
        {
            Ok(request_id) => {
                self.live_debugger.page_request = Some(request_id);
                self.poll_requested = true;
            }
            Err(error) => {
                self.live_debugger.pages_in_refresh = 0;
                self.live_debugger.last_error = Some(tr_fmt(
                    self.ui.language,
                    "debugger.trace.error",
                    &[error.code.name(), &error.detail],
                ));
            }
        }
    }

    pub(crate) fn apply_trace_page(&mut self, page: TracePageV1) {
        let first_page = self.live_debugger.pages_in_refresh == 0;
        if first_page {
            self.live_debugger.entries = page.entries.clone();
        } else {
            for entry in &page.entries {
                if self
                    .live_debugger
                    .entries
                    .last()
                    .is_none_or(|last| entry.sequence > last.sequence)
                {
                    self.live_debugger.entries.push(entry.clone());
                }
            }
        }
        self.live_debugger.pages_in_refresh = self.live_debugger.pages_in_refresh.saturating_add(1);
        self.live_debugger.dropped_count = self.live_debugger.dropped_count.max(page.dropped_count);
        self.live_debugger.last_error = None;
        let more_within_budget = page.next_cursor.is_some()
            && self.live_debugger.pages_in_refresh < MAX_TRACE_PAGES_PER_REFRESH;
        if more_within_budget
            && let Some(cursor) = page.next_cursor.clone()
            && let Some(subscription) = self.live_debugger.subscription
        {
            match self.bridge.get_trace(
                subscription.subscription_id,
                TRACE_PAGE_LIMIT,
                Some(cursor.clone()),
            ) {
                Ok(request_id) => {
                    self.live_debugger.page_request = Some(request_id);
                    self.live_debugger.next_cursor = Some(cursor);
                    self.poll_requested = true;
                }
                Err(error) => {
                    self.live_debugger.pages_in_refresh = 0;
                    self.live_debugger.last_error = Some(tr_fmt(
                        self.ui.language,
                        "debugger.trace.error",
                        &[error.code.name(), &error.detail],
                    ));
                }
            }
        } else {
            self.live_debugger.next_cursor = page.next_cursor;
            self.live_debugger.pages_in_refresh = 0;
        }
        // A trace entry carries the selected cell's GenomeRefV1; use it to
        // drive the read-only Genome Viewer when GetCell details are absent.
        if self.genome_view.genome.is_none()
            && let Some(cell_id) = self.selected_cell_id()
            && let Some(genome) = self
                .live_debugger
                .entries
                .iter()
                .find(|entry| entry.cell_id == cell_id)
                .map(|entry| entry.genome.clone())
        {
            self.request_genome_view(&genome);
        }
    }

    pub(crate) fn unsubscribe_current_trace(&mut self) {
        self.debugger_v2.reset_trace_v2();
        if let Some(subscription) = self.live_debugger.subscription.take() {
            match self.bridge.unsubscribe_trace(subscription.subscription_id) {
                Ok(request_id) => self
                    .live_debugger
                    .pending_debug
                    .push((request_id, PendingDebugAction::UnsubscribeTrace)),
                Err(error) => {
                    self.live_debugger.last_error = Some(tr_fmt(
                        self.ui.language,
                        "debugger.unsubscribe_error",
                        &[error.code.name(), &error.detail],
                    ));
                }
            }
        }
        self.live_debugger.page_request = None;
        self.live_debugger.pages_in_refresh = 0;
        self.live_debugger.next_cursor = None;
    }

    pub(crate) fn subscribe_trace_for(&mut self, cell_id: u64, mode: TraceMode) {
        self.unsubscribe_current_trace();
        self.debugger_v2.reset_trace_v2();
        self.live_debugger.entries.clear();
        self.live_debugger.dropped_count = 0;
        self.live_debugger.subscription_cell = Some(cell_id);
        let Some(filter) = mode.filter(cell_id) else {
            return;
        };
        match self
            .bridge
            .subscribe_trace(filter, SIM_DEFAULT_TRACE_RING_CAPACITY)
        {
            Ok(request_id) => {
                self.live_debugger.pending_debug.push((
                    request_id,
                    PendingDebugAction::SubscribeTrace { cell_id, mode },
                ));
                self.poll_requested = true;
            }
            Err(error) => {
                self.live_debugger.last_error = Some(tr_fmt(
                    self.ui.language,
                    "debugger.subscribe_error",
                    &[error.code.name(), &error.detail],
                ));
            }
        }
    }

    /// Reconciles the trace subscription with the current selection and mode.
    pub(crate) fn sync_trace_for_selection_change(&mut self, selected: Option<u64>) {
        let mode = self.live_debugger.mode;
        if mode == TraceMode::Off {
            self.unsubscribe_current_trace();
            self.live_debugger.entries.clear();
            self.live_debugger.subscription_cell = None;
            return;
        }
        match selected {
            Some(cell_id)
                if self.live_debugger.subscription.is_some()
                    && self.live_debugger.subscription_cell == Some(cell_id) =>
            {
                // Same cell already subscribed for the active mode.
            }
            Some(cell_id) => self.subscribe_trace_for(cell_id, mode),
            None => {
                self.unsubscribe_current_trace();
                self.live_debugger.entries.clear();
                self.live_debugger.subscription_cell = None;
            }
        }
    }

    pub(crate) fn set_trace_mode(&mut self, mode: TraceMode, cx: &mut Context<Self>) {
        if self.live_debugger.mode == mode
            && (mode == TraceMode::Off || self.live_debugger.subscription.is_some())
        {
            return;
        }
        self.live_debugger.mode = mode;
        let selected = self.selected_cell_id();
        match selected {
            Some(cell_id) if mode != TraceMode::Off => {
                self.subscribe_trace_for(cell_id, mode);
            }
            _ => {
                self.unsubscribe_current_trace();
                self.live_debugger.entries.clear();
                self.live_debugger.dropped_count = 0;
                self.live_debugger.subscription_cell = None;
            }
        }
        cx.notify();
    }

    pub(crate) fn send_set_breakpoint(&mut self, spec: BreakpointSpecV1, enabled: bool) {
        match self.bridge.set_breakpoint(spec, enabled) {
            Ok(request_id) => {
                self.live_debugger.pending_debug.push((
                    request_id,
                    PendingDebugAction::AddBreakpoint { spec, enabled },
                ));
                self.poll_requested = true;
            }
            Err(error) => {
                self.live_debugger.last_error = Some(tr_fmt(
                    self.ui.language,
                    "debugger.breakpoint.set_error",
                    &[error.code.name(), &error.detail],
                ));
            }
        }
    }

    pub(crate) fn add_breakpoint_for_selected(
        &mut self,
        kind: BreakpointSpecKindV1,
        cx: &mut Context<Self>,
    ) {
        let Some(cell_id) = self.selected_cell_id() else {
            self.live_debugger.last_error =
                Some(tr(self.ui.language, "debugger.breakpoint.set_select_cell"));
            cx.notify();
            return;
        };
        let spec = breakpoint_spec_for_kind(kind, cell_id);
        self.send_set_breakpoint(spec, true);
        cx.notify();
    }

    pub(crate) fn remove_breakpoint_row(
        &mut self,
        breakpoint_id: BreakpointId,
        cx: &mut Context<Self>,
    ) {
        match self.bridge.remove_breakpoint(breakpoint_id) {
            Ok(request_id) => {
                self.live_debugger.pending_debug.push((
                    request_id,
                    PendingDebugAction::RemoveBreakpoint { breakpoint_id },
                ));
                self.poll_requested = true;
            }
            Err(error) => {
                self.live_debugger.last_error = Some(tr_fmt(
                    self.ui.language,
                    "debugger.breakpoint.remove_error",
                    &[error.code.name(), &error.detail],
                ));
            }
        }
        cx.notify();
    }

    pub(crate) fn clear_breakpoints(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<BreakpointId> = self
            .live_debugger
            .breakpoints
            .iter()
            .map(|entry| entry.id)
            .collect();
        for breakpoint_id in ids {
            match self.bridge.remove_breakpoint(breakpoint_id) {
                Ok(request_id) => {
                    self.live_debugger.pending_debug.push((
                        request_id,
                        PendingDebugAction::RemoveBreakpoint { breakpoint_id },
                    ));
                    self.poll_requested = true;
                }
                Err(error) => {
                    self.live_debugger.last_error = Some(tr_fmt(
                        self.ui.language,
                        "debugger.breakpoint.remove_error",
                        &[error.code.name(), &error.detail],
                    ));
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn clear_trace_entries(&mut self, cx: &mut Context<Self>) {
        self.live_debugger.entries.clear();
        self.live_debugger.last_error = None;
        self.debugger_v2.trace_v2_entries.clear();
        self.debugger_v2.trace_v2_last_error = None;
        cx.notify();
    }

    pub(crate) fn handle_debug_reply(&mut self, reply: DebugReply) {
        let Some(index) = self
            .live_debugger
            .pending_debug
            .iter()
            .position(|(request_id, _)| *request_id == reply.request_id)
        else {
            return;
        };
        let (_, action) = self.live_debugger.pending_debug.remove(index);
        let action_label = action.label();
        match (action, reply.result) {
            (
                PendingDebugAction::SubscribeTrace { cell_id, mode },
                Ok(Some(SimReplyResultV1::TraceSubscription(subscription))),
            ) => {
                if self.live_debugger.mode == mode
                    && self.live_debugger.subscription_cell == Some(cell_id)
                {
                    self.live_debugger.subscription = Some(subscription);
                    self.live_debugger.entries.clear();
                    self.live_debugger.dropped_count = 0;
                    self.live_debugger.pages_in_refresh = 0;
                    self.live_debugger.last_error = None;
                    self.debugger_v2.reset_trace_v2();
                    self.maybe_refresh_trace();
                    self.record_onboarding_event(OnboardingEvent::TraceEnabled);
                    self.poll_requested = true;
                } else {
                    // Stale subscription from a superseded selection/mode.
                    let _ = self.bridge.unsubscribe_trace(subscription.subscription_id);
                }
            }
            (PendingDebugAction::UnsubscribeTrace, Ok(_)) => {}
            (
                PendingDebugAction::AddBreakpoint { spec, enabled },
                Ok(Some(SimReplyResultV1::Breakpoint(result))),
            ) => {
                self.live_debugger.breakpoints.push(BreakpointView {
                    id: result.breakpoint_id,
                    spec,
                    enabled,
                });
                self.live_debugger.last_error = None;
                self.record_onboarding_event(OnboardingEvent::BreakpointAdded);
            }
            (PendingDebugAction::RemoveBreakpoint { breakpoint_id }, Ok(_)) => {
                self.live_debugger
                    .breakpoints
                    .retain(|entry| entry.id != breakpoint_id);
                self.live_debugger.last_error = None;
            }
            (_, Ok(_)) => {
                self.live_debugger.last_error = Some(tr_fmt(
                    self.ui.language,
                    "debugger.action.unexpected_reply",
                    &[action_label],
                ));
            }
            (_, Err(error)) => {
                self.live_debugger.last_error = Some(tr_fmt(
                    self.ui.language,
                    "debugger.action.error",
                    &[action_label, error.code.name(), &error.detail],
                ));
            }
        }
    }

    pub(crate) fn handle_debug_event(&mut self, event: SimEventV1) {
        match event.payload {
            SimEventPayloadV1::BreakpointHit(hit) => {
                self.live_debugger.last_breakpoint_hit = Some(hit);
                self.poll_requested = true;
            }
            SimEventPayloadV1::TraceDropped(dropped) => {
                self.live_debugger.dropped_count =
                    self.live_debugger.dropped_count.max(dropped.dropped_count);
                self.live_debugger.last_trace_dropped = Some(dropped);
            }
            _ => {}
        }
    }

    pub(crate) fn has_pending_debug_work(&self) -> bool {
        self.genome_view.pending_genome_request.is_some()
            || self.genome_view.pending_disassembly_request.is_some()
            || self.live_debugger.page_request.is_some()
            || !self.live_debugger.pending_debug.is_empty()
    }

    pub(crate) fn maybe_refresh_trace(&mut self) {
        if self.live_debugger.subscription.is_none()
            || self.live_debugger.page_request.is_some()
            || self.live_debugger.pages_in_refresh != 0
        {
            return;
        }
        if self.maybe_refresh_trace_v2() {
            return;
        }
        if self.debugger_v2.trace_v2_supported == Some(false) {
            self.request_trace_page(None);
        }
    }
}

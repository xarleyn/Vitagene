#[allow(unused_imports)]
use super::*;

pub(super) const MAX_LAB_TRACE_ROWS: usize = 24;

pub(super) const MAX_LAB_DIFF_ROWS: usize = 96;

impl DesktopRuntime {
    pub(crate) fn open_genome_lab(&mut self, cx: &mut Context<Self>) {
        // v1 shows one Genome Lab surface: if detached, focus that window
        // instead of opening a second overlay/window.
        if self.detached_genome_editor_active() {
            self.focus_detached_genome_editor(cx);
            return;
        }
        if self.ui.overlay == Overlay::GenomeLab {
            self.ui.close_overlay();
            cx.notify();
            return;
        }
        self.try_load_selected_genome_into_lab();
        self.ui.open_overlay(Overlay::GenomeLab);
        self.genome_lab.set_tab(self.ui.genome_editor_tab);
        cx.notify();
    }

    pub(crate) fn try_load_selected_genome_into_lab(&mut self) {
        let tab = self.genome_lab.active_tab();
        if tab.path.is_some()
            || tab.is_dirty()
            || self.genome_lab.base().is_some()
            || self.genome_lab.draft().is_some()
        {
            return;
        }
        if let (Some(genome), Some(bytes)) = (
            self.genome_view.genome.clone(),
            self.genome_view.raw_bytes.clone(),
        ) {
            let _ = self.genome_lab.load_genome(Some(genome), &bytes);
        }
    }

    pub(crate) fn genome_lab_save_draft(&mut self, cx: &mut Context<Self>) {
        self.sync_lab_editor(cx);
        let was_dirty = self.genome_lab.is_dirty();
        self.lab_editor_format_on_save(cx);
        self.sync_lab_editor(cx);
        if let Some(revision) = self.genome_lab.revision()
            && (was_dirty || self.genome_lab.is_dirty())
        {
            let _ = self.genome_lab.commit_buffer(revision);
        }
        self.sync_lab_editor(cx);
        self.sync_ui_session_file();
        cx.notify();
    }

    pub(super) fn genome_lab_validate_action(&mut self, cx: &mut Context<Self>) {
        self.lab_notice = None;
        self.sync_lab_editor(cx);
        if let Some(revision) = self.genome_lab.revision()
            && self.genome_lab.save_and_validate(revision).is_ok()
        {
            self.record_onboarding_event(OnboardingEvent::GenomeLabValidated);
        }
        self.sync_lab_editor(cx);
        cx.notify();
    }

    pub(crate) fn apply_world_context(&self) -> Option<ApplyWorldContext> {
        let frame = self.frames.current_frame.as_ref()?;
        let selected_cell = self.selected_cell_id().and_then(|cell_id| {
            let genome = self
                .cell_details
                .as_ref()
                .filter(|cache| {
                    cache.details.cell_id == cell_id
                        && cache.snapshot.branch_id == frame.branch_id
                        && cache.snapshot.world_epoch == frame.world_epoch
                })
                .map(|cache| cache.details.genome.clone())
                .or_else(|| self.genome_view.genome.clone());
            genome.map(|genome| SelectedCellContext { cell_id, genome })
        });
        Some(ApplyWorldContext {
            world_id: frame.world_id,
            branch_id: frame.branch_id,
            world_epoch: frame.world_epoch,
            expected_tick: frame.tick,
            expected_revision: frame.revision,
            expected_state_hash: None,
            current_tick: frame.tick,
            selected_cell,
        })
    }

    pub(super) fn open_genome_lab_apply(&mut self, cx: &mut Context<Self>) {
        match self.apply_world_context() {
            Some(context) => {
                let _ = self.genome_lab.apply_open(context);
            }
            None => {
                let state = self.genome_lab.apply_state_mut();
                state.reset_all();
                state.open = true;
                state.review_block = Some(ApplyBlock::NoWorldContext);
            }
        }
        cx.notify();
    }

    pub(super) fn genome_lab_refresh_apply(&mut self, cx: &mut Context<Self>) {
        let context = self.apply_world_context();
        self.genome_lab.apply_state_mut().context = context;
        let _ = self.genome_lab.apply_refresh();
        cx.notify();
    }

    pub(super) fn lab_local_actor() -> ActorId {
        ActorId::new(LOCAL_ACTOR_ID).expect("static local actor id is valid")
    }

    pub(crate) fn genome_lab_apply_propose_action(&mut self, cx: &mut Context<Self>) {
        if self.genome_lab_apply_pending.is_some() {
            return;
        }
        let request = match self.genome_lab.apply_prepare_propose() {
            Ok(request) => request,
            Err(block) => {
                self.genome_lab.apply_propose_failed(block);
                cx.notify();
                return;
            }
        };
        match self.bridge.v2_request(
            Self::lab_local_actor(),
            SimV2RequestPayloadV1::Propose(Box::new(request)),
        ) {
            Ok(request_id) => {
                self.genome_lab_apply_pending = Some(PendingLabApply {
                    request_id,
                    operation: LabApplyOperation::Propose,
                });
                let state = self.genome_lab.apply_state_mut();
                state.error = None;
                state.status_note_key = Some("lab.apply.propose_sent");
                self.poll_requested = true;
            }
            Err(error) => {
                let block = apply_block_from_v2_error(error);
                self.genome_lab.apply_propose_failed(block);
            }
        }
        cx.notify();
    }

    pub(crate) fn genome_lab_apply_approve_action(&mut self, cx: &mut Context<Self>) {
        if self.genome_lab_apply_pending.is_some() {
            return;
        }
        let now = self
            .genome_lab
            .apply_state()
            .context
            .as_ref()
            .map(|ctx| ctx.current_tick)
            .unwrap_or(0);
        let request = match self.genome_lab.apply_prepare_approval(None, now) {
            Ok(request) => request,
            Err(block) => {
                self.genome_lab.apply_approve_failed(block);
                cx.notify();
                return;
            }
        };
        match self.bridge.v2_trusted_approve(request) {
            Ok(request_id) => {
                self.genome_lab_apply_pending = Some(PendingLabApply {
                    request_id,
                    operation: LabApplyOperation::Approve,
                });
                let state = self.genome_lab.apply_state_mut();
                state.error = None;
                state.status_note_key = Some("lab.apply.approve_sent");
                self.poll_requested = true;
            }
            Err(error) => {
                let block = apply_block_from_v2_error(error);
                self.genome_lab.apply_approve_failed(block);
            }
        }
        cx.notify();
    }

    pub(crate) fn genome_lab_apply_execute_action(&mut self, cx: &mut Context<Self>) {
        if self.genome_lab_apply_pending.is_some() {
            return;
        }
        let tick = self
            .genome_lab
            .apply_state()
            .context
            .as_ref()
            .map(|ctx| ctx.current_tick)
            .unwrap_or(0);
        let request = match self.genome_lab.apply_begin_execute(tick) {
            Ok(request) => request,
            Err(block) => {
                self.genome_lab.apply_execute_failed(block);
                cx.notify();
                return;
            }
        };
        match self.bridge.v2_request(
            Self::lab_local_actor(),
            SimV2RequestPayloadV1::Execute(Box::new(request)),
        ) {
            Ok(request_id) => {
                self.genome_lab_apply_pending = Some(PendingLabApply {
                    request_id,
                    operation: LabApplyOperation::Execute,
                });
                self.poll_requested = true;
            }
            Err(error) => {
                let block = apply_block_from_v2_error(error);
                self.genome_lab.apply_execute_failed(block);
            }
        }
        cx.notify();
    }

    pub(crate) fn genome_lab_apply_replay_action(&mut self, cx: &mut Context<Self>) {
        if self.genome_lab_apply_pending.is_some() {
            return;
        }
        let Some(request) = self.genome_lab.apply_state().execute_request.clone() else {
            return;
        };
        match self.bridge.v2_request(
            Self::lab_local_actor(),
            SimV2RequestPayloadV1::Execute(Box::new(request)),
        ) {
            Ok(request_id) => {
                self.genome_lab_apply_pending = Some(PendingLabApply {
                    request_id,
                    operation: LabApplyOperation::Execute,
                });
                self.poll_requested = true;
            }
            Err(error) => {
                let block = apply_block_from_v2_error(error);
                self.genome_lab.apply_execute_failed(block);
            }
        }
        cx.notify();
    }

    pub(crate) fn handle_genome_lab_v2_reply(&mut self, reply: V2Reply, _now: Instant) -> bool {
        let lang = self.ui.language;
        let Some(pending) = self.genome_lab_apply_pending else {
            return false;
        };
        if pending.request_id != reply.request_id {
            return false;
        }
        self.genome_lab_apply_pending = None;
        match pending.operation {
            LabApplyOperation::Propose => match reply.result {
                Ok(V2BridgeResult::Host(host_reply)) => match host_reply.body {
                    SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::ProposalReceipt(receipt)) => {
                        match self.genome_lab.apply_receive_proposal(*receipt) {
                            Ok(()) => {
                                if let Some(proposal) =
                                    self.genome_lab.apply_state().proposal.as_ref()
                                {
                                    let proposal_id = proposal.proposal_id;
                                    if let Ok(request_id) = self.bridge.v2_get_proposal(proposal_id)
                                    {
                                        self.genome_lab_apply_pending = Some(PendingLabApply {
                                            request_id,
                                            operation: LabApplyOperation::ProposalMeta,
                                        });
                                    }
                                }
                            }
                            Err(block) => self.genome_lab.apply_propose_failed(block),
                        }
                    }
                    _ => self.genome_lab.apply_propose_failed(ApplyBlock::HostError {
                        code: "UnexpectedReply".to_owned(),
                        detail: tr(lang, "lab.action.propose_missing_receipt"),
                    }),
                },
                Ok(_) => self.genome_lab.apply_propose_failed(ApplyBlock::HostError {
                    code: "UnexpectedReply".to_owned(),
                    detail: tr(lang, "lab.action.propose_unexpected_payload"),
                }),
                Err(error) => {
                    let block = apply_block_from_v2_error(error);
                    self.genome_lab.apply_propose_failed(block);
                }
            },
            LabApplyOperation::Approve => match reply.result {
                Ok(V2BridgeResult::Host(host_reply)) => match host_reply.body {
                    SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::Approval(approval)) => {
                        if let Err(block) = self.genome_lab.apply_receive_approval(*approval) {
                            self.genome_lab.apply_approve_failed(block);
                        }
                    }
                    _ => self.genome_lab.apply_approve_failed(ApplyBlock::HostError {
                        code: "UnexpectedReply".to_owned(),
                        detail: tr(lang, "lab.action.approve_missing_approval"),
                    }),
                },
                Ok(_) => self.genome_lab.apply_approve_failed(ApplyBlock::HostError {
                    code: "UnexpectedReply".to_owned(),
                    detail: tr(lang, "lab.action.approve_unexpected_payload"),
                }),
                Err(error) => {
                    let block = apply_block_from_v2_error(error);
                    self.genome_lab.apply_approve_failed(block);
                }
            },
            LabApplyOperation::Execute => match reply.result {
                Ok(V2BridgeResult::Host(host_reply)) => match host_reply.body {
                    SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::InterventionApplied(applied)) => {
                        match self.genome_lab.apply_receive_applied(*applied) {
                            Ok(()) => {
                                if let Some(applied) = self.genome_lab.apply_state().applied.clone()
                                {
                                    self.refresh_after_intervention_applied(&applied);
                                }
                            }
                            Err(block) => self.genome_lab.apply_execute_failed(block),
                        }
                    }
                    _ => self.genome_lab.apply_execute_failed(ApplyBlock::HostError {
                        code: "UnexpectedReply".to_owned(),
                        detail: tr(lang, "lab.action.execute_missing_applied"),
                    }),
                },
                Ok(_) => self.genome_lab.apply_execute_failed(ApplyBlock::HostError {
                    code: "UnexpectedReply".to_owned(),
                    detail: tr(lang, "lab.action.execute_unexpected_payload"),
                }),
                Err(error) => {
                    let block = apply_block_from_v2_error(error);
                    self.genome_lab.apply_execute_failed(block);
                }
            },
            LabApplyOperation::ProposalMeta => {
                if let Ok(V2BridgeResult::Proposal(meta)) = reply.result {
                    self.genome_lab
                        .apply_set_proposal_expiry(meta.proposal_id, meta.expires_at_tick);
                }
            }
        }
        self.poll_requested = true;
        true
    }

    pub(crate) fn genome_lab_handle_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            if self.lab_guard.is_some() {
                self.genome_lab_guard_cancel(cx);
            } else if self.lab_popup != LabPopup::Closed {
                self.lab_popup = LabPopup::Closed;
            } else if self.genome_lab.apply_state().open {
                self.genome_lab.apply_close();
            } else {
                self.ui.close_overlay();
            }
            cx.notify();
            return;
        }
        if self.lab_guard.is_some() || self.genome_lab.apply_state().open {
            return;
        }
        if self.genome_lab.tab() != GenomeLabTab::Editor {
            return;
        }
        self.genome_lab_text_key(event, GenomeLabTab::Editor);
        cx.notify();
    }

    /// Applies one editor text/navigation key to the shared draft buffer when
    /// the requested surface tab is Editor and no apply dialog is open.
    /// Shared by the overlay and the detached Genome Editor key handlers.
    pub(crate) fn genome_lab_text_key(&mut self, event: &KeyDownEvent, tab: GenomeLabTab) {
        if self.genome_lab.apply_state().open || tab != GenomeLabTab::Editor {
            return;
        }
        let key = event.keystroke.key.as_str();
        match key {
            "enter" => self.genome_lab.text_insert('\n'),
            "backspace" => self.genome_lab.text_backspace(),
            "delete" => self.genome_lab.text_delete(),
            "left" => self.genome_lab.cursor_left(),
            "right" => self.genome_lab.cursor_right(),
            "home" => self.genome_lab.cursor_home(),
            "end" => self.genome_lab.cursor_end(),
            "up" => self.genome_lab.cursor_vertical(-1),
            "down" => self.genome_lab.cursor_vertical(1),
            "space" => {
                if !event.is_held {
                    self.genome_lab.text_insert(' ');
                }
            }
            _ => {
                let text = event.keystroke.key_char.as_deref().unwrap_or(key);
                if !event.is_held
                    && text.chars().count() == 1
                    && let Some(ch) = text.chars().next()
                    && !ch.is_control()
                {
                    self.genome_lab.text_insert(ch);
                }
            }
        }
    }

    /// Switches the active Genome Lab tab from either surface and persists it
    /// to the shared UI session.
    pub(crate) fn catalogue_genome_lab_tab(&mut self, tab: GenomeLabTab, cx: &mut Context<Self>) {
        self.genome_lab.set_tab(tab);
        self.ui.genome_editor_tab = tab;
        if self.ui.genome_editor_detached {
            self.detached.genome_editor.active_tab = tab;
            self.detached.genome_editor.view_state.tab = tab;
        }
        if tab == GenomeLabTab::Explorer {
            let source = self.genome_lab.edit_buffer().to_string();
            self.sync_lab_explorer_source(&source, cx);
            self.lab_editor.pending_focus = Some(LabFocusTarget::Explorer);
        }
        self.sync_ui_session_file();
        cx.notify();
    }
}

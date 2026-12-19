//! GPUI rendering and desktop wiring for Genome Lab (VIT-70).
//!
//! Rendering follows the v0 design tokens from `main.rs` / docs/06 §6.6:
//! flat panels, cyan focus/accent, glyph + text statuses (never color-only)
//! and a modal card with an explicit close button. All mutations are routed
//! through the pure state machine in [`crate::genome_lab`].

use super::*;

use vitagene_genome::Opcode;
use vitagene_genome_lab::{
    ConstantDiffKind, GeneDiffKind, InstructionChangeKind, SandboxStopReason,
};
use vitagene_protocol::sim::SimErrorCode;
use vitagene_protocol::sim_v2::{
    ActorId, SelectionOriginV1, SimV2ErrorCode, SimV2ExtensionCode, SimV2ReplyBodyV1,
    SimV2ReplyResultV1, SimV2RequestPayloadV1,
};

use crate::genome_lab::{
    ApplyBlock, ApplyTargetChoice, ApplyWorldContext, ApprovalUiStatus, CompareSource,
    GenomeLabTab, SandboxFaultView, SandboxFixture, SelectedCellContext, ValidationView,
};
use crate::interventions::LOCAL_ACTOR_ID;
use crate::sim_bridge::{V2BridgeError, V2BridgeResult, V2Reply};

const MAX_LAB_EDITOR_LINES: usize = 160;
const MAX_LAB_TRACE_ROWS: usize = 24;
const MAX_LAB_DIFF_ROWS: usize = 96;

impl VitageneDesktop {
    pub(super) fn open_genome_lab(&mut self, cx: &mut Context<Self>) {
        if self.ui.overlay == Overlay::GenomeLab {
            self.ui.close_overlay();
            cx.notify();
            return;
        }
        self.try_load_selected_genome_into_lab();
        self.ui.open_overlay(Overlay::GenomeLab);
        cx.notify();
    }

    fn try_load_selected_genome_into_lab(&mut self) {
        if self.genome_lab.base().is_some() {
            return;
        }
        if let (Some(genome), Some(bytes)) = (
            self.genome_view.genome.clone(),
            self.genome_view.raw_bytes.clone(),
        ) {
            let _ = self.genome_lab.load_genome(Some(genome), &bytes);
        }
    }

    pub(super) fn genome_lab_save_draft(&mut self, cx: &mut Context<Self>) {
        if let Some(revision) = self.genome_lab.revision()
            && self.genome_lab.is_dirty()
        {
            let _ = self.genome_lab.commit_buffer(revision);
        }
        cx.notify();
    }

    fn genome_lab_validate_action(&mut self, cx: &mut Context<Self>) {
        if let Some(revision) = self.genome_lab.revision() {
            let _ = self.genome_lab.save_and_validate(revision);
        }
        cx.notify();
    }

    pub(super) fn apply_world_context(&self) -> Option<ApplyWorldContext> {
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

    fn open_genome_lab_apply(&mut self, cx: &mut Context<Self>) {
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

    fn genome_lab_refresh_apply(&mut self, cx: &mut Context<Self>) {
        let context = self.apply_world_context();
        self.genome_lab.apply_state_mut().context = context;
        let _ = self.genome_lab.apply_refresh();
        cx.notify();
    }

    fn lab_local_actor() -> ActorId {
        ActorId::new(LOCAL_ACTOR_ID).expect("static local actor id is valid")
    }

    pub(super) fn genome_lab_apply_propose_action(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn genome_lab_apply_approve_action(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn genome_lab_apply_execute_action(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn genome_lab_apply_replay_action(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn handle_genome_lab_v2_reply(&mut self, reply: V2Reply, _now: Instant) -> bool {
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
                        detail: "Propose did not return ProposalReceipt".to_owned(),
                    }),
                },
                Ok(_) => self.genome_lab.apply_propose_failed(ApplyBlock::HostError {
                    code: "UnexpectedReply".to_owned(),
                    detail: "Propose returned an unexpected payload".to_owned(),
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
                        detail: "Approve did not return ApprovalV1".to_owned(),
                    }),
                },
                Ok(_) => self.genome_lab.apply_approve_failed(ApplyBlock::HostError {
                    code: "UnexpectedReply".to_owned(),
                    detail: "Approve returned an unexpected payload".to_owned(),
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
                        detail: "Execute did not return InterventionApplied".to_owned(),
                    }),
                },
                Ok(_) => self.genome_lab.apply_execute_failed(ApplyBlock::HostError {
                    code: "UnexpectedReply".to_owned(),
                    detail: "Execute returned an unexpected payload".to_owned(),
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

    pub(super) fn genome_lab_handle_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            if self.genome_lab.apply_state().open {
                self.genome_lab.apply_close();
            } else {
                self.ui.close_overlay();
            }
            cx.notify();
            return;
        }
        if self.genome_lab.apply_state().open {
            return;
        }
        if self.genome_lab.tab() != GenomeLabTab::Editor {
            return;
        }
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
        cx.notify();
    }

    // ------------------------------------------------------------------
    // Overlay rendering
    // ------------------------------------------------------------------

    pub(super) fn genome_lab_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.genome_lab.apply_state().open {
            return self.genome_lab_apply_overlay(cx);
        }
        let lang = self.ui.language;
        let tabs = GenomeLabTab::ALL
            .into_iter()
            .map(|tab| {
                let active = self.genome_lab.tab() == tab;
                let label = format!(
                    "{} {}",
                    if active { "▸" } else { "·" },
                    tr(lang, tab.label_key())
                );
                Self::compact_button(
                    match tab {
                        GenomeLabTab::Editor => "lab-tab-editor",
                        GenomeLabTab::Compare => "lab-tab-compare",
                        GenomeLabTab::Sandbox => "lab-tab-sandbox",
                        GenomeLabTab::Apply => "lab-tab-apply",
                    },
                    label,
                    active,
                    CYAN,
                    cx,
                    move |this, _w, cx| {
                        this.genome_lab.set_tab(tab);
                        cx.notify();
                    },
                )
            })
            .collect::<Vec<_>>();
        let body = match self.genome_lab.tab() {
            GenomeLabTab::Editor => self.genome_lab_editor_tab(cx),
            GenomeLabTab::Compare => self.genome_lab_compare_tab(cx),
            GenomeLabTab::Sandbox => self.genome_lab_sandbox_tab(cx),
            GenomeLabTab::Apply => self.genome_lab_apply_tab(cx),
        };
        let card = div()
            .id("genome-lab-overlay")
            .w(relative(0.9))
            .max_w(scaled_rem(1320.0))
            .max_h(scaled_rem(920.0))
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .overflow_y_scroll()
            .rounded_md()
            .border_2()
            .border_color(rgb(CYAN))
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(CYAN))
                                    .child(tr(lang, "lab.title")),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(tr(lang, "lab.subtitle")),
                            ),
                    )
                    .child(Self::compact_button(
                        "lab-close",
                        tr(lang, "lab.close"),
                        false,
                        AMBER,
                        cx,
                        |this, _w, cx| this.close_overlay(cx),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .children(tabs),
            )
            .child(body);
        Self::modal_backdrop(cx, card, |this, cx| this.close_overlay(cx))
    }

    fn lab_section(title: impl Into<SharedString>, color: u32) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL_ALT))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(color))
                    .child(title.into()),
            )
    }

    fn lab_badge(label: impl Into<SharedString>, color: u32, dashed: bool) -> Div {
        let mut badge = div()
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(color))
            .text_xs()
            .text_color(rgb(color))
            .child(label.into());
        if dashed {
            badge = badge.border_dashed();
        }
        badge
    }

    fn reference_library(&self, cx: &mut Context<Self>) -> Div {
        use vitagene_scheduler::host::REFERENCE_GENOMES;
        let ru = self.ui.language == Language::Ru;
        let title = if ru {
            "Геномы · отдельные черновики"
        } else {
            "Genomes · independent drafts"
        };
        let mut buttons = div().flex().flex_wrap().gap_1();
        buttons = buttons.child(Self::compact_button(
            "lab-original",
            if ru {
                "Мой черновик"
            } else {
                "My draft"
            },
            self.library.active().is_none(),
            CYAN,
            cx,
            |this, _, cx| {
                if this.genome_lab_apply_pending.is_none() {
                    this.library.switch(&mut this.genome_lab, None);
                    this.try_load_selected_genome_into_lab();
                    cx.notify();
                }
            },
        ));
        for (index, &(name, _)) in REFERENCE_GENOMES.iter().enumerate() {
            let (en, ru_name) = match name {
                "g0_phototroph" => ("Sun eater", "Солнцеед"),
                "g1_dark_response" => ("Light sensor", "Светочувствительная"),
                "g2_detritivore" => ("Detritus control", "Детритофаг"),
                "g3_sunseed" => ("Sunseed", "Семечко"),
                "g4_drifter" => ("Drifter", "Спираль"),
                "g5_skittish" => ("Escape", "Беглянка"),
                "g6_filament" => ("Filament", "Нить"),
                "g7_rosette" => ("Rosette", "Розетка"),
                "g8_recycler" => ("Recycler", "Сборщик"),
                "g9_reservoir" => ("Fuel reserve", "Запасливая"),
                "g10_stalker" => ("Pursuit", "Следопыт"),
                "g11_ambush" => ("Ambush", "Засада"),
                "g12_lancer" => ("Night lance", "Ночное копьё"),
                "g13_reef" => ("Reef", "Риф"),
                "g14_tide" => ("Tide", "Прилив"),
                "g15_siphon" => ("Siphon", "Сифон"),
                _ => (name, name),
            };
            let text = if ru { ru_name } else { en };
            buttons = buttons.child(Self::compact_button(
                name,
                format!("G{index} {text}"),
                self.library.active() == Some(index),
                TEAL,
                cx,
                move |this, _, cx| {
                    if this.genome_lab_apply_pending.is_none() {
                        this.library.switch(&mut this.genome_lab, Some(index));
                        cx.notify();
                    }
                },
            ));
        }
        Self::lab_section(title, TEAL).child(buttons)
    }

    fn genome_lab_editor_tab(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.reference_library(cx));
        if self.genome_lab.draft().is_none() {
            body = body.child(
                Self::lab_section(tr(lang, "lab.editor"), CYAN)
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(AMBER))
                            .child(tr(lang, "lab.no_draft")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "lab.load_hint")),
                    )
                    .child(Self::compact_button(
                        "lab-reload",
                        tr(lang, "lab.reload_selected"),
                        true,
                        CYAN,
                        cx,
                        |this, _w, cx| {
                            this.try_load_selected_genome_into_lab();
                            cx.notify();
                        },
                    )),
            );
            if let Some(error) = self.genome_lab.last_error() {
                body = body.child(
                    div()
                        .text_xs()
                        .text_color(rgb(AMBER))
                        .child(format!("⚠ {error}")),
                );
            }
            return body;
        }

        // Header metrics and action bar.
        let draft_id = self
            .genome_lab
            .draft_id()
            .map(|id| id.to_string())
            .unwrap_or_else(|| "—".to_string());
        let revision = self
            .genome_lab
            .revision()
            .map(|rev| rev.to_string())
            .unwrap_or_else(|| "—".to_string());
        let state_badge = match self.genome_lab.draft_state() {
            Some(vitagene_genome_lab::DraftState::Editing) => ("✎ EDITING", AMBER, true),
            Some(vitagene_genome_lab::DraftState::Valid) => ("✓ VALID", TEAL, false),
            Some(vitagene_genome_lab::DraftState::Invalid) => ("⚠ INVALID", AMBER, true),
            None => ("—", MUTED, false),
        };
        let source_line = match (self.genome_lab.base(), self.genome_lab.draft()) {
            (Some(base), Some(draft)) => format!(
                "{} · {} · {} instructions",
                base.genome_ref
                    .as_ref()
                    .map(|genome| short_hex(&genome.digest.to_hex(), 16))
                    .unwrap_or_else(|| short_hex(&format!("{:02X?}", &base.digest[..4]), 16)),
                tr(lang, "lab.digest"),
                draft.compile().map(|c| c.instruction_count()).unwrap_or(0)
            ),
            _ => tr(lang, "lab.load_hint"),
        };
        let mut header = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(Self::metric_row(tr(lang, "lab.source"), source_line))
            .child(Self::metric_row(
                tr(lang, "lab.draft"),
                format!("{draft_id} · {revision}"),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Self::metric_row(
                        tr(lang, "lab.state"),
                        format!(
                            "{} {}",
                            state_badge.0,
                            self.genome_lab
                                .draft_state()
                                .map(|s| s.name())
                                .unwrap_or("—")
                        ),
                    ))
                    .child(Self::lab_badge(state_badge.0, state_badge.1, state_badge.2)),
            );
        if let Some(view) = self.genome_lab.validation_view() {
            header = header.child(Self::metric_row(
                tr(lang, "lab.digest"),
                view.digest
                    .map(|digest| {
                        short_hex(
                            &digest
                                .iter()
                                .map(|b| format!("{b:02X}"))
                                .collect::<String>(),
                            24,
                        )
                    })
                    .unwrap_or_else(|| tr(lang, "lab.validation_not_run")),
            ));
        }
        let dirty = self.genome_lab.is_dirty();
        header = header.child(
            div()
                .text_xs()
                .text_color(rgb(if dirty { AMBER } else { TEAL }))
                .child(if dirty {
                    format!("⚠ {}", tr(lang, "lab.dirty"))
                } else {
                    format!("✓ {}", tr(lang, "lab.clean"))
                }),
        );
        let action_bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(Self::compact_button(
                "lab-save",
                tr(lang, "lab.save_draft"),
                dirty,
                CYAN,
                cx,
                |this, _w, cx| this.genome_lab_save_draft(cx),
            ))
            .child(Self::compact_button(
                "lab-validate",
                tr(lang, "lab.validate"),
                false,
                CYAN,
                cx,
                |this, _w, cx| this.genome_lab_validate_action(cx),
            ))
            .child(Self::compact_button(
                "lab-revert",
                tr(lang, "lab.revert"),
                false,
                AMBER,
                cx,
                |this, _w, cx| {
                    this.genome_lab.revert_edit_buffer();
                    cx.notify();
                },
            ))
            .child(Self::compact_button(
                "lab-reload",
                tr(lang, "lab.reload_selected"),
                false,
                CYAN,
                cx,
                |this, _w, cx| {
                    this.try_load_selected_genome_into_lab();
                    cx.notify();
                },
            ));
        body = body.child(
            Self::lab_section(tr(lang, "lab.editor"), CYAN)
                .child(header)
                .child(action_bar),
        );

        if let Some(key) = self.genome_lab.last_message_key() {
            let mut line = tr(lang, key);
            if let Some(error) = self.genome_lab.last_error() {
                line = format!("{line} · {error}");
            }
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(if self.genome_lab.last_error().is_some() {
                        AMBER
                    } else {
                        TEAL
                    }))
                    .child(line),
            );
        }

        // Source buffer + line ↔ instruction mapping.
        let mut editor = Self::lab_section(tr(lang, "lab.editor"), CYAN).child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "lab.editor_help")),
        );
        if dirty {
            editor = editor.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!("⚠ {}", tr(lang, "lab.editor_map_stale"))),
            );
        }
        let map = self.genome_lab.line_map();
        let active_line = self.genome_lab.cursor_line();
        let buffer_lines: Vec<&str> = self.genome_lab.edit_buffer().split('\n').collect();
        let rows = buffer_lines
            .iter()
            .enumerate()
            .take(MAX_LAB_EDITOR_LINES)
            .map(|(index, text)| {
                let number = index + 1;
                let mapped = if !dirty {
                    map.get(index).and_then(|line| line.instruction)
                } else {
                    None
                };
                let mapping_text = match mapped {
                    Some(instruction) => format!(
                        "G{}:PC{} · 0x{:08X} · {}",
                        instruction.gene,
                        instruction.pc,
                        instruction.word,
                        instruction
                            .opcode
                            .map(|op| op.mnemonic())
                            .unwrap_or("RAW/unknown")
                    ),
                    None => tr(lang, "lab.no_instruction"),
                };
                let active = number == active_line;
                let color = if active { CYAN } else { TEXT };
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(rgb(color))
                    .child(format!(
                        "{} {:>4} │ {:<44} │ {}",
                        if active { "▸" } else { " " },
                        number,
                        text,
                        mapping_text
                    ))
            })
            .collect::<Vec<_>>();
        editor = editor.child(div().flex().flex_col().gap_1().children(rows));
        if buffer_lines.len() > MAX_LAB_EDITOR_LINES {
            editor = editor.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "… showing first {} of {} lines",
                MAX_LAB_EDITOR_LINES,
                buffer_lines.len()
            )));
        }
        body = body.child(editor);

        // Validation report (structural errors/warnings separated from runtime faults).
        let mut validation = Self::lab_section(tr(lang, "lab.validation"), CYAN);
        if let Some(error) = self.genome_lab.validation_error() {
            validation = validation.child(div().text_xs().text_color(rgb(AMBER)).child(tr_fmt(
                lang,
                "lab.validation_error",
                &[error],
            )));
        }
        if let Some(view) = self.genome_lab.validation_view() {
            validation = validation.child(self.validation_section_body(&view));
        } else {
            validation = validation.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.validation_not_run")),
            );
        }
        let faults = self.genome_lab.sandbox_faults();
        let fault_count = self
            .genome_lab
            .sandbox_state()
            .last_snapshot
            .as_ref()
            .map(|snapshot| snapshot.state.faults)
            .unwrap_or(0);
        validation = validation.child(
            div()
                .text_xs()
                .text_color(rgb(if faults.is_empty() && fault_count == 0 {
                    MUTED
                } else {
                    AMBER
                }))
                .child(tr_fmt(
                    lang,
                    "lab.runtime_faults",
                    &[&faults.len().max(fault_count as usize).to_string()],
                )),
        );
        validation = validation.child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "lab.runtime_faults_note")),
        );
        if faults.is_empty() {
            validation = validation.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.no_runtime_faults")),
            );
        } else {
            let rows = faults
                .iter()
                .take(MAX_LAB_DIFF_ROWS)
                .map(|fault| {
                    div()
                        .text_xs()
                        .text_color(rgb(AMBER))
                        .child(fault_line(fault))
                })
                .collect::<Vec<_>>();
            validation = validation.child(div().flex().flex_col().gap_1().children(rows));
        }
        body = body.child(validation);
        body
    }

    fn validation_section_body(&self, view: &ValidationView) -> Div {
        let lang = self.ui.language;
        let (glyph, label, color) = if view.valid {
            ("✓", tr(lang, "lab.validation_valid"), TEAL)
        } else {
            ("⚠", tr(lang, "lab.validation_invalid"), AMBER)
        };
        let mut section = div().flex().flex_col().gap_1().child(Self::lab_badge(
            format!("{glyph} {label}"),
            color,
            !view.valid,
        ));
        if let Some(stats) = &view.stats {
            section = section.child(div().text_xs().text_color(rgb(MUTED)).child(stats.clone()));
        }
        section = section.child(
            div()
                .text_xs()
                .text_color(rgb(if view.errors.is_empty() { MUTED } else { AMBER }))
                .child(tr_fmt(
                    lang,
                    "lab.structural_errors",
                    &[&view.errors.len().to_string()],
                )),
        );
        if view.errors.is_empty() {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.no_structural_errors")),
            );
        } else {
            for error in &view.errors {
                section = section.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                    "⚠ [{} · {}] {}",
                    error.category,
                    error.position_label(),
                    error.message
                )));
            }
        }
        section = section.child(
            div()
                .text_xs()
                .text_color(rgb(if view.warnings.is_empty() {
                    MUTED
                } else {
                    AMBER
                }))
                .child(tr_fmt(
                    lang,
                    "lab.runtime_warnings",
                    &[&view.warnings.len().to_string()],
                )),
        );
        if view.warnings.is_empty() {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.no_warnings")),
            );
        } else {
            for warning in &view.warnings {
                section = section.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                    "◇ [{} · {}] {}",
                    warning.category,
                    warning.position_label(),
                    warning.message
                )));
            }
        }
        section
    }

    fn genome_lab_compare_tab(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let compare = self.genome_lab.compare_state();
        let mut body = div().flex().flex_col().gap_2();
        if self.genome_lab.draft().is_none() {
            return Self::lab_section(tr(lang, "lab.compare"), CYAN).child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "lab.no_draft")),
            );
        }
        body = body.child(
            Self::lab_badge(format!("◇ {}", tr(lang, "lab.compare_label")), AMBER, true).child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.compare_note")),
            ),
        );
        let source_button = |side_left: bool,
                             source: CompareSource,
                             label_key: &'static str,
                             cx: &mut Context<Self>| {
            let active = if side_left {
                compare.left == source
            } else {
                compare.right == source
            };
            Self::compact_button(
                match (side_left, source) {
                    (true, CompareSource::Base) => "lab-cmp-left-base",
                    (true, CompareSource::Parent) => "lab-cmp-left-parent",
                    (true, CompareSource::Current) => "lab-cmp-left-current",
                    (false, CompareSource::Base) => "lab-cmp-right-base",
                    (false, CompareSource::Parent) => "lab-cmp-right-parent",
                    (false, CompareSource::Current) => "lab-cmp-right-current",
                    _ => "lab-cmp-other",
                },
                tr(lang, label_key),
                active,
                CYAN,
                cx,
                move |this, _w, cx| {
                    let (left, right) = {
                        let c = this.genome_lab.compare_state();
                        (c.left, c.right)
                    };
                    if side_left {
                        this.genome_lab.set_compare_sides(source, right);
                    } else {
                        this.genome_lab.set_compare_sides(left, source);
                    }
                    cx.notify();
                },
            )
        };
        body = body.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "lab.compare_left")),
                )
                .child(source_button(
                    true,
                    CompareSource::Base,
                    "lab.compare_base",
                    cx,
                ))
                .child(source_button(
                    true,
                    CompareSource::Parent,
                    "lab.compare_parent",
                    cx,
                ))
                .child(source_button(
                    true,
                    CompareSource::Current,
                    "lab.compare_current",
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "lab.compare_right")),
                )
                .child(source_button(
                    false,
                    CompareSource::Base,
                    "lab.compare_base",
                    cx,
                ))
                .child(source_button(
                    false,
                    CompareSource::Parent,
                    "lab.compare_parent",
                    cx,
                ))
                .child(source_button(
                    false,
                    CompareSource::Current,
                    "lab.compare_current",
                    cx,
                )),
        );
        body = body.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(Self::compact_button(
                    "lab-cmp-base",
                    tr(lang, "lab.compare_to_base"),
                    false,
                    CYAN,
                    cx,
                    |this, _w, cx| {
                        let _ = this.genome_lab.compare_current_to_base();
                        cx.notify();
                    },
                ))
                .child(Self::compact_button(
                    "lab-cmp-parent",
                    tr(lang, "lab.compare_to_parent"),
                    false,
                    CYAN,
                    cx,
                    |this, _w, cx| {
                        let _ = this.genome_lab.compare_current_to_parent();
                        cx.notify();
                    },
                ))
                .child(Self::compact_button(
                    "lab-cmp-run",
                    tr(lang, "lab.compare_run"),
                    true,
                    CYAN,
                    cx,
                    |this, _w, cx| {
                        let _ = this.genome_lab.run_compare();
                        cx.notify();
                    },
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(format!("{} vs {}", compare.left_label, compare.right_label)),
                ),
        );
        if let Some(error) = &compare.error {
            body = body.child(div().text_xs().text_color(rgb(AMBER)).child(tr_fmt(
                lang,
                "lab.compare_error",
                &[error],
            )));
        }
        if let Some(report) = &compare.report {
            body = body.child(self.compare_report_view(report));
        } else if compare.error.is_none() {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.compare_no_report")),
            );
        }
        body
    }

    fn compare_report_view(&self, report: &vitagene_genome_lab::CompareReport) -> Div {
        let lang = self.ui.language;
        let mut section = Self::lab_section(tr(lang, "lab.compare"), CYAN)
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!("◇ {}", tr(lang, "lab.compare_label"))),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(report.alignment.note()),
            );
        let (glyph, label, color) = if report.is_identical() {
            ("✓", tr(lang, "lab.compare_identical"), TEAL)
        } else {
            ("~", tr(lang, "lab.compare_changed"), AMBER)
        };
        section = section.child(Self::lab_badge(
            format!("{glyph} {label}"),
            color,
            !report.is_identical(),
        ));
        section = section.child(div().text_xs().text_color(rgb(TEXT)).child(tr_fmt(
            lang,
            "lab.compare_distance",
            &[&report.summary.distance.total_feature_changes().to_string()],
        )));
        section = section.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
            "genes {} · instructions {} · constants {} · noncoding {}",
            report.left.gene_count,
            report.left.instruction_count,
            report.left.constant_count,
            report.left.noncoding_bytes
        )));
        if !report.genes.is_empty() {
            section = section.child(div().text_xs().text_color(rgb(CYAN)).child(tr_fmt(
                lang,
                "lab.compare_genes",
                &[&report.genes.len().to_string()],
            )));
            for gene in &report.genes {
                let (kind_glyph, kind_label, kind_color) = match gene.kind {
                    GeneDiffKind::Added => ("+", tr(lang, "lab.compare_gene_added"), TEAL),
                    GeneDiffKind::Removed => ("−", tr(lang, "lab.compare_gene_removed"), AMBER),
                    GeneDiffKind::Modified => ("~", tr(lang, "lab.compare_gene_modified"), CYAN),
                };
                let mut gene_row = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(LINE))
                    .child(div().text_xs().text_color(rgb(kind_color)).child(format!(
                        "{kind_glyph} G{} · {} · {} → {}",
                        gene.index,
                        kind_label,
                        gene.name_left.as_deref().unwrap_or("—"),
                        gene.name_right.as_deref().unwrap_or("—")
                    )));
                let mut meta = Vec::new();
                if gene.name_changed {
                    meta.push("name");
                }
                if gene.promoter_changed {
                    meta.push("promoter");
                }
                if gene.priority_changed {
                    meta.push("priority");
                }
                if gene.expression_cost_changed {
                    meta.push("cost");
                }
                if !meta.is_empty() {
                    gene_row = gene_row.child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(format!("metadata: {}", meta.join(", "))),
                    );
                }
                for diff in gene.instruction_diffs.iter().take(MAX_LAB_DIFF_ROWS) {
                    let (diff_glyph, diff_label) = match diff.kind {
                        InstructionChangeKind::Replaced => {
                            ("~", tr(lang, "lab.compare_instr_replaced"))
                        }
                        InstructionChangeKind::Inserted => {
                            ("+", tr(lang, "lab.compare_instr_inserted"))
                        }
                        InstructionChangeKind::Removed => {
                            ("−", tr(lang, "lab.compare_instr_removed"))
                        }
                    };
                    gene_row =
                        gene_row.child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                            "  PC{} {diff_glyph} {diff_label} · {} → {}",
                            diff.pc,
                            word_and_opcode(diff.left, diff.left_opcode),
                            word_and_opcode(diff.right, diff.right_opcode)
                        )));
                }
                section = section.child(gene_row);
            }
        }
        if !report.constants.is_empty() {
            section = section.child(div().text_xs().text_color(rgb(CYAN)).child(tr_fmt(
                lang,
                "lab.compare_constants",
                &[&report.constants.len().to_string()],
            )));
            for constant in report.constants.iter().take(MAX_LAB_DIFF_ROWS) {
                let glyph = match constant.kind {
                    ConstantDiffKind::Changed => "~",
                    ConstantDiffKind::Inserted => "+",
                    ConstantDiffKind::Removed => "−",
                };
                section = section.child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                    "  {glyph} [{}] {:?} → {:?}",
                    constant.index, constant.left, constant.right
                )));
            }
        }
        if report.noncoding.changed {
            section = section.child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                "{}: differing {} · added {} · removed {} · len {} → {}",
                tr(lang, "lab.compare_noncoding"),
                report.noncoding.differing_bytes,
                report.noncoding.bytes_added,
                report.noncoding.bytes_removed,
                report.noncoding.left_len,
                report.noncoding.right_len
            )));
        }
        section.child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(format!("◇ {}", tr(lang, "lab.compare_note"))),
        )
    }

    fn genome_lab_sandbox_tab(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let sandbox = self.genome_lab.sandbox_state();
        let mut body = div().flex().flex_col().gap_2();
        if self.genome_lab.draft().is_none() {
            return Self::lab_section(tr(lang, "lab.sandbox"), CYAN).child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "lab.no_draft")),
            );
        }
        let fixture_buttons = SandboxFixture::ALL
            .into_iter()
            .map(|fixture| {
                let active = sandbox.options.fixture == fixture;
                let label = format!(
                    "{} {}",
                    if active { "●" } else { "○" },
                    tr(lang, fixture.label_key())
                );
                let id = match fixture {
                    SandboxFixture::Zeroed => "lab-sbx-fixture-zeroed",
                    SandboxFixture::NutrientRich => "lab-sbx-fixture-nutrient",
                    SandboxFixture::Stress => "lab-sbx-fixture-stress",
                };
                Self::compact_button(id, label, active, CYAN, cx, move |this, _w, cx| {
                    this.genome_lab.set_sandbox_fixture(fixture);
                    cx.notify();
                })
            })
            .collect::<Vec<_>>();
        let config = sandbox.options.config();
        let config_text = format!(
            "VM-only · fuel {} E ({} raw) · max steps {} · budget {}/tick · trace ring {} · fault limit {}",
            format_raw_energy(config.initial_fuel_raw),
            config.initial_fuel_raw,
            config.max_steps,
            config.vm_config.instructions_per_tick,
            config.vm_config.trace_capacity,
            config
                .fault_limit
                .map(|limit| limit.to_string())
                .unwrap_or_else(|| "—".to_string())
        );
        body = body.child(
            Self::lab_section(tr(lang, "lab.sandbox"), CYAN)
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "lab.sandbox_note")),
                )
                .child(div().text_xs().text_color(rgb(TEXT)).child(config_text))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(tr(lang, "lab.sandbox_fixture")),
                        )
                        .children(fixture_buttons),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(Self::compact_button(
                            "lab-sbx-start",
                            tr(lang, "lab.sandbox_start"),
                            false,
                            CYAN,
                            cx,
                            |this, _w, cx| {
                                let _ = this.genome_lab.sandbox_start();
                                cx.notify();
                            },
                        ))
                        .child(Self::compact_button(
                            "lab-sbx-step",
                            tr(lang, "lab.sandbox_step"),
                            false,
                            CYAN,
                            cx,
                            |this, _w, cx| {
                                let _ = this.genome_lab.sandbox_step();
                                cx.notify();
                            },
                        ))
                        .child(Self::compact_button(
                            "lab-sbx-run",
                            tr(lang, "lab.sandbox_run"),
                            true,
                            CYAN,
                            cx,
                            |this, _w, cx| {
                                let _ = this.genome_lab.sandbox_run(None);
                                cx.notify();
                            },
                        )),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "lab.sandbox_breakpoints")),
                ),
        );
        if let Some(error) = &sandbox.error {
            body = body.child(div().text_xs().text_color(rgb(AMBER)).child(tr_fmt(
                lang,
                "lab.sandbox_error",
                &[error],
            )));
        }
        if !self.genome_lab.sandbox_is_current() && sandbox.last_snapshot.is_some() {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!("⚠ {}", tr(lang, "lab.sandbox_stale"))),
            );
        }
        let Some(snapshot) = sandbox.last_snapshot.as_ref() else {
            return body.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.sandbox_not_started")),
            );
        };
        let stopped = snapshot.stop_reason.is_some();
        let (glyph, color, status) = if stopped {
            let reason = snapshot
                .stop_reason
                .map(SandboxStopReason::name)
                .unwrap_or("Stopped");
            ("■", AMBER, tr_fmt(lang, "lab.sandbox_stopped", &[reason]))
        } else {
            ("▶", TEAL, tr(lang, "lab.sandbox_running"))
        };
        body = body.child(
            Self::lab_section(tr(lang, "lab.sandbox"), CYAN)
                .child(Self::lab_badge(
                    format!("{glyph} {status}"),
                    color,
                    !stopped,
                ))
                .child(div().text_xs().text_color(rgb(TEXT)).child(tr_fmt(
                    lang,
                    "lab.sandbox_status",
                    &[
                        &snapshot.steps_taken.to_string(),
                        &snapshot.max_steps.to_string(),
                        &format_raw_energy(snapshot.fuel_raw),
                        &snapshot.fuel_raw.to_string(),
                        &snapshot.state.faults.to_string(),
                    ],
                )))
                .child(div().text_xs().text_color(rgb(MUTED)).child(tr_fmt(
                    lang,
                    "lab.sandbox_trace",
                    &[
                        &snapshot.trace.len().to_string(),
                        &snapshot.trace_capacity.to_string(),
                        &snapshot.trace_dropped.to_string(),
                    ],
                )))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "lab.sandbox_unavailable")),
                )
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                    "{}: world={} · action_resolution={} · live_sensors={}",
                    tr(lang, "lab.sandbox_unavailable"),
                    snapshot.unavailable.world_state.reason,
                    snapshot.unavailable.action_resolution.reason,
                    snapshot.unavailable.live_sensors.reason
                ))),
        );
        if let Some(step) = &sandbox.last_step {
            body = body.child(div().text_xs().text_color(rgb(TEXT)).child(tr_fmt(
                lang,
                "lab.sandbox_last_step",
                &[
                    if step.outcome.executed {
                        "true"
                    } else {
                        "false"
                    },
                    &step.outcome.gene.to_string(),
                    &step.outcome.ip.to_string(),
                    if step.outcome.fault { "true" } else { "false" },
                ],
            )));
        }
        // Trace ring tail.
        let mut trace = Self::lab_section(tr(lang, "lab.sandbox_trace"), CYAN);
        if snapshot.trace.is_empty() {
            trace = trace.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.sandbox_trace_empty")),
            );
        } else {
            let start = snapshot.trace.len().saturating_sub(MAX_LAB_TRACE_ROWS);
            for event in &snapshot.trace[start..] {
                let color = if event.fault { AMBER } else { TEXT };
                trace = trace.child(div().text_xs().text_color(rgb(color)).child(format!(
                        "t{} G{}:PC{} 0x{:08X} {}{} fuelΔ{} {}",
                        event.tick,
                        event.gene,
                        event.ip,
                        event.word,
                        event.opcode.map(|op| op.mnemonic()).unwrap_or("RAW"),
                        event
                            .fault_kind
                            .map(|kind| format!(" ⚠ FAULT {}", kind.name()))
                            .unwrap_or_default(),
                        event.fuel_delta,
                        event
                            .reg_write
                            .map(|(reg, value)| format!("R{reg}={value}"))
                            .unwrap_or_default()
                    )));
            }
            if snapshot.trace.len() > MAX_LAB_TRACE_ROWS {
                trace = trace.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                    "… showing last {} of {} trace events",
                    MAX_LAB_TRACE_ROWS,
                    snapshot.trace.len()
                )));
            }
        }
        body = body.child(trace);

        // Registers and memory (VM-only snapshot).
        let mut registers = String::new();
        for (index, value) in snapshot.registers.iter().enumerate() {
            if index > 0 && index % 4 == 0 {
                registers.push('\n');
            }
            registers.push_str(&format!("R{index:<2}={value}"));
            if index % 4 != 3 {
                registers.push_str("  ");
            }
        }
        let mut memory = String::new();
        for word in 0..16 {
            if word > 0 && word % 4 == 0 {
                memory.push('\n');
            }
            memory.push_str(&format!(
                "M{word:<2}=0x{:08X}",
                snapshot.state.memory_word(word)
            ));
            if word % 4 != 3 {
                memory.push_str("  ");
            }
        }
        let actions = snapshot
            .actions
            .iter()
            .enumerate()
            .map(|(index, action)| format!("{index}: {action:?}"))
            .collect::<Vec<_>>()
            .join("\n");
        body = body.child(
            Self::lab_section(tr(lang, "lab.sandbox_registers"), CYAN)
                .child(div().text_xs().text_color(rgb(TEXT)).child(registers))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(CYAN))
                        .child(tr(lang, "lab.sandbox_memory")),
                )
                .child(div().text_xs().text_color(rgb(TEXT)).child(memory))
                .child(div().text_xs().text_color(rgb(CYAN)).child(tr_fmt(
                    lang,
                    "lab.sandbox_actions",
                    &[&snapshot.actions.len().to_string()],
                )))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT))
                        .child(if actions.is_empty() {
                            "—".to_string()
                        } else {
                            actions
                        }),
                ),
        );
        body
    }

    fn genome_lab_apply_tab(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let mut body = Self::lab_section(tr(lang, "lab.apply"), CYAN).child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "lab.apply_note")),
        );
        if self.genome_lab.draft().is_none() {
            return body.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "lab.no_draft")),
            );
        }
        body = body
            .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                    "{} {} · {} {}",
                    tr(lang, "lab.draft"),
                    self.genome_lab
                        .draft()
                        .map(|d| d.id().to_string())
                        .unwrap_or_else(|| "—".to_string()),
                    tr(lang, "lab.revision"),
                    self.genome_lab
                        .revision()
                        .map(|r| r.to_string())
                        .unwrap_or_else(|| "—".to_string()),
                )))
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                match self.genome_lab.validation_view() {
                    Some(view) if view.valid => tr(lang, "lab.validation_valid"),
                    Some(_) => tr(lang, "lab.validation_invalid"),
                    None => tr(lang, "lab.validation_not_run"),
                },
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.apply_checkpoint")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "lab.apply_transport_unavailable")),
            )
            .child(Self::compact_button(
                "lab-apply-open",
                tr(lang, "lab.apply_open"),
                true,
                AMBER,
                cx,
                |this, _w, cx| this.open_genome_lab_apply(cx),
            ));
        body
    }

    fn genome_lab_apply_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let apply = self.genome_lab.apply_state();
        let current_tick = apply.context.as_ref().map(|c| c.current_tick).unwrap_or(0);
        let mut body = div().flex().flex_col().gap_2();

        if let Some(block) = &apply.review_block {
            body = body.child(div().text_xs().text_color(rgb(AMBER)).child(tr_fmt(
                lang,
                "lab.apply_error",
                &[&apply_block_text(lang, block)],
            )));
        }
        if let Some(block) = &apply.error {
            body = body.child(div().text_xs().text_color(rgb(AMBER)).child(tr_fmt(
                lang,
                "lab.apply_error",
                &[&apply_block_text(lang, block)],
            )));
        }

        // Target + origin selectors.
        let target_buttons = ApplyTargetChoice::ALL
            .into_iter()
            .map(|target| {
                let active = apply.target == target;
                let (id, key) = match target {
                    ApplyTargetChoice::ReplaceSelectedCell => {
                        ("lab-apply-target-replace", "lab.apply_target_replace")
                    }
                    ApplyTargetChoice::InjectFounder => {
                        ("lab-apply-target-inject", "lab.apply_target_inject")
                    }
                };
                Self::compact_button(
                    id,
                    format!("{} {}", if active { "●" } else { "○" }, tr(lang, key)),
                    active,
                    CYAN,
                    cx,
                    move |this, _w, cx| {
                        let _ = this.genome_lab.apply_set_target(target);
                        cx.notify();
                    },
                )
            })
            .collect::<Vec<_>>();
        let origin_buttons = [SelectionOriginV1::UserDirected, SelectionOriginV1::Mixed]
            .into_iter()
            .map(|origin| {
                let active = apply.selection_origin == origin;
                Self::compact_button(
                    match origin {
                        SelectionOriginV1::UserDirected => "lab-apply-origin-user",
                        _ => "lab-apply-origin-mixed",
                    },
                    format!("{} {}", if active { "●" } else { "○" }, origin.name()),
                    active,
                    CYAN,
                    cx,
                    move |this, _w, cx| {
                        let _ = this.genome_lab.apply_set_selection_origin(origin);
                        cx.notify();
                    },
                )
            })
            .collect::<Vec<_>>();
        body = body.child(
            Self::lab_section(tr(lang, "lab.apply_title"), AMBER)
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "lab.apply_note")),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(tr(lang, "lab.apply_target")),
                        )
                        .children(target_buttons),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(tr(lang, "lab.apply_origin")),
                        )
                        .children(origin_buttons)
                        .child(Self::compact_button(
                            "lab-apply-refresh",
                            tr(lang, "lab.apply_refresh"),
                            false,
                            CYAN,
                            cx,
                            |this, _w, cx| this.genome_lab_refresh_apply(cx),
                        )),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "lab.apply_origin_cell")),
                )
                .child(div().text_xs().text_color(rgb(AMBER)).child(tr_fmt(
                    lang,
                    "lab.apply_origin_note",
                    &[apply.selection_origin.name()],
                )))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(AMBER))
                        .child(tr(lang, "lab.apply_checkpoint")),
                ),
        );

        if let Some(preview) = &apply.preview {
            let digest_hex: String = preview.digest.iter().map(|b| format!("{b:02X}")).collect();
            let mut review = Self::lab_section(
                format!(
                    "{} · {} · {}",
                    tr(lang, "lab.apply_step_review"),
                    preview.draft_id,
                    preview.revision
                ),
                CYAN,
            )
            .child(Self::metric_row(
                tr(lang, "lab.digest"),
                short_hex(&digest_hex, 24),
            ))
            .child(Self::metric_row(
                tr(lang, "lab.apply_content_hash"),
                short_hex(&preview.content_hash.to_hex(), 24),
            ))
            .child(Self::metric_row(
                tr(lang, "lab.apply_idempotency"),
                preview.idempotency_key.as_str(),
            ))
            .child(Self::metric_row(
                tr(lang, "lab.apply_preconditions"),
                format!(
                    "world {}… · epoch {} · tick {} · rev {} · state_hash {}",
                    short_hex(&preview.preconditions.world_id.to_hex(), 8),
                    preview.preconditions.world_epoch,
                    preview.preconditions.expected_tick,
                    preview.preconditions.expected_revision,
                    preview
                        .preconditions
                        .expected_state_hash
                        .map(|digest| short_hex(&digest.to_hex(), 12))
                        .unwrap_or_else(|| "Unavailable".to_string())
                ),
            ));
            match &preview.intervention {
                vitagene_protocol::sim_v2::InterventionKindV1::ReplaceGenomeResetVm(params) => {
                    review = review.child(Self::metric_row(
                        tr(lang, "lab.apply_expected_cell"),
                        format!(
                            "cell {} · {}…",
                            params.cell_id,
                            short_hex(&params.expected_current_genome.digest.to_hex(), 16)
                        ),
                    ));
                }
                vitagene_protocol::sim_v2::InterventionKindV1::InjectGenome(params) => {
                    review = review.child(Self::metric_row(
                        tr(lang, "lab.apply_target_inject"),
                        format!(
                            "x={} y={} orient={} · matter={} raw · energy={} raw",
                            params.placement.x_q16_16,
                            params.placement.y_q16_16,
                            params.placement.orientation_q16_16,
                            params.initial_matter_raw,
                            params.initial_energy_raw
                        ),
                    ));
                }
                _ => {}
            }
            // Diff, validation and sandbox review.
            let diff_text = match &apply.review_diff {
                Some(report) if report.is_identical() => {
                    format!("✓ {} (0)", tr(lang, "lab.compare_identical"))
                }
                Some(report) => format!(
                    "~ {} · {} · genes {} · instr {} · const {}",
                    tr(lang, "lab.compare_changed"),
                    tr_fmt(
                        lang,
                        "lab.compare_distance",
                        &[&report.summary.distance.total_feature_changes().to_string()]
                    ),
                    report.summary.gene_diffs,
                    report.summary.instruction_diffs,
                    report.summary.constant_diffs
                ),
                None => "—".to_string(),
            };
            review = review.child(Self::metric_row(tr(lang, "lab.apply_diff"), diff_text));
            let validation_text = match self.genome_lab.validation_view() {
                Some(view) if view.valid => format!(
                    "✓ {} · {} warnings",
                    tr(lang, "lab.validation_valid"),
                    view.warnings.len()
                ),
                Some(view) => format!(
                    "⚠ {} · {} errors",
                    tr(lang, "lab.validation_invalid"),
                    view.errors.len()
                ),
                None => tr(lang, "lab.validation_not_run"),
            };
            review = review.child(Self::metric_row(
                tr(lang, "lab.apply_validation"),
                validation_text,
            ));
            let sandbox_text = if self.genome_lab.sandbox_is_current() {
                self.genome_lab
                    .sandbox_state()
                    .last_snapshot
                    .as_ref()
                    .map(|snapshot| {
                        format!(
                            "steps {} · stop {} · faults {} · fuel {} E",
                            snapshot.steps_taken,
                            snapshot
                                .stop_reason
                                .map(SandboxStopReason::name)
                                .unwrap_or("running"),
                            snapshot.state.faults,
                            format_raw_energy(snapshot.fuel_raw)
                        )
                    })
                    .unwrap_or_else(|| tr(lang, "lab.apply_sandbox_not_run"))
            } else {
                tr(lang, "lab.apply_sandbox_not_run")
            };
            review = review.child(Self::metric_row(
                tr(lang, "lab.apply_sandbox"),
                sandbox_text,
            ));
            body = body.child(review);
        }

        // Step 2: propose.
        let lab_pending = self.genome_lab_apply_pending;
        let propose_in_flight =
            lab_pending.is_some_and(|pending| pending.operation == LabApplyOperation::Propose);
        let mut propose_section = Self::lab_section(tr(lang, "lab.apply_step_propose"), CYAN);
        let propose_status = if propose_in_flight {
            format!("◇ {}", tr(lang, "lab.apply.propose_sent"))
        } else if let Some(proposal) = &apply.proposal {
            format!(
                "✓ {}",
                tr_fmt(
                    lang,
                    "lab.apply_proposal_verified",
                    &[&proposal.proposal_id.to_hex()]
                )
            )
        } else if apply.propose_attempted {
            format!("◇ {}", tr(lang, "lab.apply_propose_prepared"))
        } else {
            tr(lang, "lab.apply_proposal_pending")
        };
        propose_section = propose_section.child(
            div()
                .text_xs()
                .text_color(rgb(if apply.proposal.is_some() {
                    TEAL
                } else {
                    AMBER
                }))
                .child(propose_status),
        );
        if let Some(proposal) = &apply.proposal {
            propose_section = propose_section
                .child(Self::metric_row(
                    tr(lang, "lab.apply_content_hash"),
                    proposal.content_hash.to_hex(),
                ))
                .child(Self::metric_row(
                    tr(lang, "lab.apply.proposal_expires"),
                    apply
                        .proposal_expires_at_tick
                        .map(|tick| tick.to_string())
                        .unwrap_or_else(|| "—".to_owned()),
                ));
        }
        propose_section = propose_section.child(Self::compact_button(
            "lab-apply-propose",
            tr(lang, "lab.apply_propose"),
            apply.preview.is_some()
                && apply.proposal.is_none()
                && self.genome_lab_apply_pending.is_none(),
            CYAN,
            cx,
            |this, _w, cx| this.genome_lab_apply_propose_action(cx),
        ));
        body = body.child(propose_section);

        // Step 3: trusted local UI approval.
        let approval_status = apply.approval_status(current_tick);
        let (approval_glyph, approval_text, approval_color) = match approval_status {
            ApprovalUiStatus::NotIssued => {
                if apply.approve_request.is_some() {
                    ("◇", tr(lang, "lab.apply_approval_requested"), AMBER)
                } else {
                    ("○", tr(lang, "lab.apply_approval_none"), MUTED)
                }
            }
            ApprovalUiStatus::Valid { expires_at_tick } => (
                "✓",
                tr_fmt(
                    lang,
                    "lab.apply_approval_valid",
                    &[&expires_at_tick.to_string()],
                ),
                TEAL,
            ),
            ApprovalUiStatus::Expired { expires_at_tick } => (
                "⚠",
                tr_fmt(
                    lang,
                    "lab.apply_approval_expired",
                    &[&expires_at_tick.to_string()],
                ),
                AMBER,
            ),
            ApprovalUiStatus::Used => ("■", tr(lang, "lab.apply_approval_used"), AMBER),
        };
        let approve_in_flight =
            lab_pending.is_some_and(|pending| pending.operation == LabApplyOperation::Approve);
        let can_approve = apply.proposal.is_some()
            && apply.approval.is_none()
            && self.genome_lab_apply_pending.is_none();
        let mut approve_section = Self::lab_section(tr(lang, "lab.apply_step_approve"), CYAN)
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(approval_color))
                    .child(format!("{approval_glyph} {approval_text}")),
            );
        if approve_in_flight {
            approve_section = approve_section.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "lab.apply.approve_sent")),
            );
        }
        approve_section = approve_section.child(Self::compact_button(
            "lab-apply-approve",
            tr(lang, "lab.apply_approve"),
            can_approve,
            CYAN,
            cx,
            |this, _w, cx| this.genome_lab_apply_approve_action(cx),
        ));
        if let Some(approval) = &apply.approval {
            approve_section = approve_section.child(Self::metric_row(
                tr(lang, "interventions.approval_id"),
                approval.approval_id.to_hex(),
            ));
        }
        body = body.child(approve_section);

        // Step 4: execute.
        let execute_in_flight =
            lab_pending.is_some_and(|pending| pending.operation == LabApplyOperation::Execute);
        let can_execute = apply.approval.is_some()
            && !apply.approval_consumed
            && apply.applied.is_none()
            && self.genome_lab_apply_pending.is_none();
        let execute_status = if let Some(applied) = &apply.applied {
            let key = if apply.applied_replayed {
                "lab.apply.applied_replayed"
            } else {
                "lab.apply.applied"
            };
            format!(
                "✓ {} · cell {}",
                tr_fmt(
                    lang,
                    key,
                    &[&short_hex(&applied.checkpoint_before.to_hex(), 12)]
                ),
                outcome_cell_id(&applied.outcome)
            )
        } else if execute_in_flight {
            format!("◇ {}", tr(lang, "lab.apply.execute_dispatched"))
        } else if apply.execute_request.is_some() {
            tr(lang, "lab.apply.execute_dispatched")
        } else {
            tr(lang, "lab.apply_execute_unavailable")
        };
        let mut execute_section = Self::lab_section(tr(lang, "lab.apply_step_execute"), CYAN)
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(if apply.applied.is_some() { TEAL } else { AMBER }))
                    .child(execute_status),
            )
            .child(Self::compact_button(
                "lab-apply-execute",
                tr(lang, "lab.apply_execute"),
                can_execute,
                AMBER,
                cx,
                |this, _w, cx| this.genome_lab_apply_execute_action(cx),
            ));
        if self.genome_lab_apply_pending.is_none()
            && apply.applied.is_some()
            && apply.execute_request.is_some()
        {
            execute_section = execute_section.child(Self::compact_button(
                "lab-apply-replay",
                tr(lang, "lab.apply.replay"),
                false,
                CYAN,
                cx,
                |this, _w, cx| this.genome_lab_apply_replay_action(cx),
            ));
        }
        if let Some(applied) = &apply.applied {
            execute_section = execute_section
                .child(Self::metric_row(
                    tr(lang, "lab.apply.checkpoint_before"),
                    applied.checkpoint_before.to_hex(),
                ))
                .child(Self::metric_row(
                    tr(lang, "lab.apply.checkpoint_after"),
                    applied.checkpoint_after.to_hex(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.applied_delta"),
                    format!(
                        "matter {} raw · energy {} raw",
                        applied.external_delta.matter_raw, applied.external_delta.energy_raw
                    ),
                ));
        }
        body = body.child(execute_section);

        let card = div()
            .id("genome-lab-apply-overlay")
            .w(relative(0.88))
            .max_w(scaled_rem(1280.0))
            .max_h(scaled_rem(920.0))
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .overflow_y_scroll()
            .rounded_md()
            .border_2()
            .border_color(rgb(AMBER))
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(AMBER))
                            .child(tr(lang, "lab.apply_title")),
                    )
                    .child(Self::compact_button(
                        "lab-apply-close",
                        tr(lang, "lab.apply_close"),
                        false,
                        CYAN,
                        cx,
                        |this, _w, cx| {
                            this.genome_lab.apply_close();
                            cx.notify();
                        },
                    )),
            )
            .child(body);
        Self::modal_backdrop(cx, card, |this, cx| {
            this.genome_lab.apply_close();
            cx.notify();
        })
    }
}

fn format_raw_energy(raw: i32) -> String {
    let negative = raw < 0;
    let value = raw.unsigned_abs() as u64;
    let whole = value / 65_536;
    let frac = (value % 65_536) * 10_000 / 65_536;
    format!("{}{}.{:04}", if negative { "-" } else { "" }, whole, frac)
}

fn fault_line(fault: &SandboxFaultView) -> String {
    format!(
        "⚠ t{} G{}:PC{} word 0x{:08X} · {}",
        fault.tick,
        fault.gene,
        fault.ip,
        fault.word,
        fault.kind.map(|kind| kind.name()).unwrap_or("Fault")
    )
}

fn word_and_opcode(word: Option<u32>, opcode: Option<Opcode>) -> String {
    match word {
        Some(word) => format!(
            "0x{word:08X} [{}]",
            opcode.map(|op| op.mnemonic()).unwrap_or("RAW/unknown")
        ),
        None => "—".to_string(),
    }
}

fn apply_block_text(lang: Language, block: &ApplyBlock) -> String {
    let text = tr(lang, block.label_key());
    let detail = block.detail();
    if detail.is_empty() {
        text
    } else {
        text.replacen("{}", &detail, 1)
    }
}

pub(crate) fn apply_block_from_v2_error(error: V2BridgeError) -> ApplyBlock {
    match &error {
        V2BridgeError::V2(error) => match error.code {
            SimV2ErrorCode::Extension(SimV2ExtensionCode::ApprovalExpired) => {
                ApplyBlock::ApprovalExpired
            }
            SimV2ErrorCode::Extension(SimV2ExtensionCode::ApprovalAlreadyUsed) => {
                ApplyBlock::ApprovalAlreadyUsed
            }
            SimV2ErrorCode::Extension(SimV2ExtensionCode::ApprovalInvalid)
            | SimV2ErrorCode::Extension(SimV2ExtensionCode::ApprovalRequired) => {
                ApplyBlock::ApprovalMismatch
            }
            SimV2ErrorCode::Extension(SimV2ExtensionCode::TargetBusyWithPendingLifecycle) => {
                ApplyBlock::TargetBusy(error.detail.clone())
            }
            SimV2ErrorCode::Extension(SimV2ExtensionCode::IdempotencyConflict) => {
                ApplyBlock::IdempotencyConflict(error.detail.clone())
            }
            SimV2ErrorCode::Core(SimErrorCode::Busy) => ApplyBlock::Busy(error.detail.clone()),
            SimV2ErrorCode::Core(SimErrorCode::InvalidState)
                if error.detail.contains("policy denied") =>
            {
                ApplyBlock::PolicyDenied(error.detail.clone())
            }
            other => ApplyBlock::HostError {
                code: other.to_string(),
                detail: error.detail.clone(),
            },
        },
        V2BridgeError::Sim(error) => match error.code {
            SimErrorCode::Busy => ApplyBlock::Busy(error.detail.clone()),
            SimErrorCode::InvalidState if error.detail.contains("policy denied") => {
                ApplyBlock::PolicyDenied(error.detail.clone())
            }
            other => ApplyBlock::HostError {
                code: other.name().to_string(),
                detail: error.detail.clone(),
            },
        },
    }
}

fn outcome_cell_id(outcome: &vitagene_protocol::sim_v2::InterventionOutcomeV1) -> u64 {
    match outcome {
        vitagene_protocol::sim_v2::InterventionOutcomeV1::InjectedGenome { cell_id, .. }
        | vitagene_protocol::sim_v2::InterventionOutcomeV1::ReplacedGenomeResetVm {
            cell_id, ..
        } => *cell_id,
        vitagene_protocol::sim_v2::InterventionOutcomeV1::EditedEnvironment { .. } => 0,
    }
}

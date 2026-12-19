#[allow(unused_imports)]
use super::*;

impl DesktopRuntime {
    pub(crate) fn interventions_overlay_flow(
        &self,
        lang: Language,
        tick: u64,
        focus: InterventionFocus,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &self.interventions;
        let mut flow = Self::int_section(
            tr(lang, "interventions.review"),
            focus == InterventionFocus::Flow,
            CYAN,
        );
        if let Some(preview) = &state.preview {
            let diff = &preview.diff;
            flow = flow
                .child(Self::metric_row(
                    tr(lang, "interventions.preview_kind"),
                    tr(lang, preview.kind.label_key()),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.preview_hash"),
                    preview.content_hash.to_hex(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.preview_idempotency"),
                    preview.idempotency_key.as_str(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.preview_preconditions"),
                    format!(
                        "tick {} · rev {} · epoch {}",
                        preview.preconditions.expected_tick,
                        preview.preconditions.expected_revision,
                        preview.preconditions.world_epoch
                    ),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.preview_target"),
                    diff.target.clone(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.preview_origin"),
                    diff.selection_origin.name(),
                ));
            if let Some(before) = diff.genome_before {
                flow = flow.child(Self::metric_row(
                    tr(lang, "interventions.preview_genome_before"),
                    before.to_hex(),
                ));
            }
            if let Some(after) = diff.genome_after {
                flow = flow.child(Self::metric_row(
                    tr(lang, "interventions.preview_genome_after"),
                    after.to_hex(),
                ));
            }
            if let Some(placement) = diff.placement {
                flow = flow.child(Self::metric_row(
                    tr(lang, "interventions.preview_placement"),
                    format!(
                        "({}, {}, {})",
                        placement.x_q16_16, placement.y_q16_16, placement.orientation_q16_16
                    ),
                ));
            }
            flow = flow.child(Self::metric_row(
                tr(lang, "interventions.preview_external_delta"),
                format!(
                    "matter {} raw · energy {} raw",
                    diff.external_delta.matter_raw, diff.external_delta.energy_raw
                ),
            ));
            if let Some(operation) = &diff.operation {
                flow = flow.child(Self::metric_row(
                    tr(lang, "interventions.preview_operation"),
                    operation.clone(),
                ));
            }
            if let Some(label) = &diff.audit_label {
                flow = flow.child(Self::metric_row(
                    tr(lang, "interventions.preview_audit_label"),
                    label.clone(),
                ));
            }
            for note in &diff.notes {
                flow = flow.child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(format!("· {}", tr(lang, note))),
                );
            }
        } else {
            flow = flow.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.review_none")),
            );
        }

        // Step 1: propose.
        let propose_pending = state.is_pending(|op| matches!(op, InterventionOp::Propose));
        let mut propose_section =
            Self::int_section(tr(lang, "interventions.step_propose"), false, AMBER);
        let propose_status = if propose_pending {
            format!("◇ {}", tr(lang, "interventions.propose_pending"))
        } else if let Some(proposal) = &state.proposal {
            format!("✓ {}…", short_hex(&proposal.proposal_id.to_hex(), 12))
        } else {
            tr(lang, "interventions.proposal_none")
        };
        propose_section = propose_section.child(
            div()
                .text_xs()
                .text_color(rgb(if state.proposal.is_some() {
                    TEAL
                } else {
                    AMBER
                }))
                .child(propose_status),
        );
        propose_section = propose_section.child(Self::compact_button(
            "int-propose",
            tr(lang, "interventions.propose"),
            state.preview.is_some() && !propose_pending,
            CYAN,
            cx,
            |this, _w, cx| this.interventions_propose_action(cx),
        ));
        if let Some(proposal) = &state.proposal {
            let proposal_state = state
                .proposal_meta
                .as_ref()
                .map(|meta| meta.state.as_str().to_owned())
                .unwrap_or_else(|| "—".to_owned());
            let expiry = state
                .proposal_meta
                .as_ref()
                .map(|meta| meta.expires_at_tick.to_string())
                .unwrap_or_else(|| tr(lang, "interventions.proposal_expiry_unknown"));
            propose_section = propose_section
                .child(Self::metric_row(
                    tr(lang, "interventions.proposal_id"),
                    proposal.proposal_id.to_hex(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.proposal_content_hash"),
                    proposal.content_hash.to_hex(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.proposal_state"),
                    proposal_state,
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.proposal_expires"),
                    expiry,
                ))
                .child(Self::compact_button(
                    "int-revoke-proposal",
                    tr(lang, "interventions.proposal_revoke"),
                    false,
                    AMBER,
                    cx,
                    {
                        let proposal_id = proposal.proposal_id;
                        move |this, _w, cx| {
                            this.interventions_revoke_proposal_action(proposal_id, cx)
                        }
                    },
                ));
        }
        flow = flow.child(propose_section);

        // Step 2: trusted approval.
        let approve_pending = state.is_pending(|op| matches!(op, InterventionOp::Approve));
        let mut approve_section =
            Self::int_section(tr(lang, "interventions.step_approve"), false, AMBER).child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.approve_note")),
            );
        if approve_pending {
            approve_section = approve_section.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!("◇ {}", tr(lang, "interventions.approve_pending"))),
            );
        }
        let can_approve = state.proposal.is_some()
            && state.approval.is_none()
            && !approve_pending
            && !propose_pending;
        approve_section = approve_section.child(Self::compact_button(
            "int-approve",
            tr(lang, "interventions.approve"),
            can_approve,
            CYAN,
            cx,
            |this, _w, cx| this.interventions_approve_action(cx),
        ));
        if let Some(approval) = &state.approval {
            let approval_status = if state.approval_consumed {
                format!("■ {}", tr(lang, "interventions.approval_consumed"))
            } else if approval.is_expired_at(tick) {
                format!(
                    "⚠ {}",
                    tr_fmt(
                        lang,
                        "interventions.approval_expired",
                        &[&approval.expires_at_tick.to_string()]
                    )
                )
            } else {
                format!("✓ single_use={} · tick {}", approval.single_use, tick)
            };
            approve_section = approve_section
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(
                            if state.approval_consumed || approval.is_expired_at(tick) {
                                AMBER
                            } else {
                                TEAL
                            },
                        ))
                        .child(approval_status),
                )
                .child(Self::metric_row(
                    tr(lang, "interventions.approval_id"),
                    approval.approval_id.to_hex(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.approval_approver"),
                    approval.approver.as_str(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.approval_window"),
                    format!("{} / {}", approval.issued_at_tick, approval.expires_at_tick),
                ))
                .child(Self::compact_button(
                    "int-revoke-approval",
                    tr(lang, "interventions.approval_revoke"),
                    false,
                    AMBER,
                    cx,
                    {
                        let approval_id = approval.approval_id;
                        move |this, _w, cx| {
                            this.interventions_revoke_approval_action(approval_id, cx)
                        }
                    },
                ));
        } else {
            approve_section = approve_section.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.approval_none")),
            );
        }
        flow = flow.child(approve_section);

        // Step 3: execute / replay.
        let execute_pending = state.is_pending(|op| matches!(op, InterventionOp::Execute));
        let replay_pending = state.is_pending(|op| matches!(op, InterventionOp::ReplayExecute));
        let mut execute_section =
            Self::int_section(tr(lang, "interventions.step_execute"), false, AMBER).child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.execute_note")),
            );
        let execute_status = if state.applied.is_some() {
            if state.applied_replayed {
                format!("✓ {}", tr(lang, "interventions.applied_replayed"))
            } else {
                format!("✓ {}", tr(lang, "interventions.applied"))
            }
        } else if execute_pending {
            format!("◇ {}", tr(lang, "interventions.execute_pending"))
        } else if replay_pending {
            format!("◇ {}", tr(lang, "interventions.replay_pending"))
        } else {
            tr(lang, "interventions.applied_none")
        };
        execute_section = execute_section.child(
            div()
                .text_xs()
                .text_color(rgb(if state.applied.is_some() { TEAL } else { AMBER }))
                .child(execute_status),
        );
        let can_execute = state.preview.is_some()
            && state.proposal.is_some()
            && state.approval.is_some()
            && !state.approval_consumed
            && state.applied.is_none()
            && !execute_pending
            && !replay_pending;
        execute_section = execute_section.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(Self::compact_button(
                    "int-execute",
                    tr(lang, "interventions.execute"),
                    can_execute,
                    AMBER,
                    cx,
                    |this, _w, cx| this.interventions_execute_action(cx),
                ))
                .child(Self::compact_button(
                    "int-replay",
                    tr(lang, "interventions.replay"),
                    state.applied.is_some()
                        && state.execute_request.is_some()
                        && !execute_pending
                        && !replay_pending,
                    CYAN,
                    cx,
                    |this, _w, cx| this.interventions_replay_action(cx),
                )),
        );
        if let Some(applied) = &state.applied {
            execute_section = execute_section
                .child(Self::metric_row(
                    tr(lang, "interventions.applied_provenance"),
                    applied.provenance_kind.name(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.applied_outcome"),
                    applied_outcome_text(lang, &applied.outcome),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.applied_delta"),
                    format!(
                        "matter {} raw · energy {} raw",
                        applied.external_delta.matter_raw, applied.external_delta.energy_raw
                    ),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.applied_natural"),
                    tr(lang, "interventions.applied_natural_false"),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.applied_checkpoint_before"),
                    applied.checkpoint_before.to_hex(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.applied_checkpoint_after"),
                    applied.checkpoint_after.to_hex(),
                ));
            if let Some(record) = &state.idempotency_record {
                execute_section = execute_section.child(Self::metric_row(
                    "idempotency",
                    format!(
                        "key {} · proposal {}… · approval {}… · actor {}",
                        record.key.as_str(),
                        record
                            .proposal_id
                            .map(|id| short_hex(&id.to_hex(), 12))
                            .unwrap_or_else(|| "—".to_owned()),
                        record
                            .approval_id
                            .map(|id| short_hex(&id.to_hex(), 12))
                            .unwrap_or_else(|| "—".to_owned()),
                        record
                            .actor_id
                            .as_ref()
                            .map(|actor| actor.as_str())
                            .unwrap_or("—")
                    ),
                ));
            }
        }
        execute_section = execute_section.child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "interventions.rejection_unchanged")),
        );
        flow = flow.child(execute_section);
        flow
    }

    pub(crate) fn interventions_overlay_proposals(
        &self,
        lang: Language,
        _tick: u64,
        focus: InterventionFocus,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &self.interventions;
        let mut proposals = Self::int_section(
            tr(lang, "interventions.proposals"),
            focus == InterventionFocus::Proposals,
            TEAL,
        )
        .child(Self::compact_button(
            "int-refresh-proposals",
            tr(lang, "interventions.proposals_refresh"),
            false,
            CYAN,
            cx,
            |this, _w, cx| this.interventions_refresh_proposals_action(cx),
        ));
        if state.proposals_loading {
            proposals = proposals.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.proposals_loading")),
            );
        }
        if state.proposals.is_empty() {
            proposals = proposals.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.proposals_empty")),
            );
        } else {
            for row in state.proposals.clone() {
                let id = row.proposal_id;
                let state_glyph = match row.state {
                    vitagene_persistence::ProposalState::Open => "○",
                    vitagene_persistence::ProposalState::Consumed => "✓",
                    vitagene_persistence::ProposalState::Revoked => "✕",
                    vitagene_persistence::ProposalState::Expired => "⚠",
                };
                let selected = state.selected_proposal == Some(id);
                let proposal_hex = row.proposal_id.to_hex();
                let proposal_short = format!("{}…", short_hex(&proposal_hex, 12));
                let row_div = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .py_1()
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .min_w(px(0.0))
                            .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                                "{} {} · kind {} · {} · expires tick {}",
                                if selected { "▸" } else { state_glyph },
                                row.state.as_str().to_uppercase(),
                                row.intervention_kind,
                                proposal_short,
                                row.expires_at_tick
                            )))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                "hash {} · idem {}",
                                short_hex(&row.content_hash.to_hex(), 20),
                                row.idempotency_key.as_str()
                            ))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(Self::compact_button(
                                format!("int-select-proposal-{proposal_hex}"),
                                tr(lang, "interventions.proposal_select"),
                                selected,
                                CYAN,
                                cx,
                                move |this, _w, cx| {
                                    this.interventions_select_proposal_action(id, cx)
                                },
                            ))
                            .child(Self::compact_button(
                                format!("int-revoke-proposal-row-{proposal_hex}"),
                                tr(lang, "interventions.proposal_revoke"),
                                false,
                                AMBER,
                                cx,
                                move |this, _w, cx| {
                                    this.interventions_revoke_proposal_action(id, cx)
                                },
                            )),
                    );
                proposals = proposals.child(row_div);
            }
        }
        if let Some(payload) = &state.selected_payload {
            proposals = proposals
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(CYAN))
                        .child(tr(lang, "interventions.proposal_selected")),
                )
                .child(Self::metric_row(
                    tr(lang, "interventions.proposal_id"),
                    payload.proposal_id.to_hex(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.proposal_content_hash"),
                    payload.content_hash.to_hex(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.proposal_diff"),
                    selected_payload_summary(payload),
                ));
        } else if state.selected_proposal.is_some() {
            proposals = proposals.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.proposal_payload_loading")),
            );
        } else {
            proposals = proposals.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.proposal_payload_none")),
            );
        }
        proposals = proposals.child(
            div()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(CYAN))
                .child(tr(lang, "interventions.approvals_known")),
        );
        if state.known_approvals.is_empty() {
            proposals = proposals.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.approvals_none")),
            );
        } else {
            for approval in state.known_approvals.clone() {
                let approval_short = format!(
                    "{}…",
                    short_hex(&approval.approval.approval_id.to_hex(), 12)
                );
                proposals = proposals.child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                    "{} · {} · approver {} · tick {}/{} · single_use={}",
                    approval.state.as_str().to_uppercase(),
                    approval_short,
                    approval.approval.approver.as_str(),
                    approval.approval.issued_at_tick,
                    approval.approval.expires_at_tick,
                    approval.approval.single_use
                )));
            }
        }
        proposals
    }

    pub(crate) fn interventions_overlay_provenance(
        &self,
        lang: Language,
        _tick: u64,
        focus: InterventionFocus,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &self.interventions;
        let mut provenance = Self::int_section(
            tr(lang, "interventions.provenance"),
            focus == InterventionFocus::Provenance,
            TEAL,
        )
        .child(Self::compact_button(
            "int-refresh-provenance",
            tr(lang, "interventions.provenance_refresh"),
            false,
            CYAN,
            cx,
            |this, _w, cx| this.interventions_refresh_provenance_action(cx),
        ));
        if state.provenance_loading {
            provenance = provenance.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.provenance_loading")),
            );
        }
        if state.provenance.is_empty() {
            provenance = provenance.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.provenance_empty")),
            );
        } else {
            for row in state.provenance.clone() {
                let row_id = row.id;
                let selected = state.selected_provenance == Some(row_id);
                provenance = provenance.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .py_1()
                        .border_b_1()
                        .border_color(rgb(LINE))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .min_w(px(0.0))
                                .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                                    "{} #{} · {} · actor {} · tick {} / rev {}",
                                    if selected { "▸" } else { "·" },
                                    row.id,
                                    row.record.provenance_kind.name(),
                                    row.record.actor_id.as_str(),
                                    row.record.applied_at_tick,
                                    row.record.revision
                                )))
                                .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                    "proposal {}… · approval {}… · delta m{} e{} · {}",
                                    short_hex(&row.record.proposal_id.to_hex(), 12),
                                    short_hex(&row.record.approval.approval_id.to_hex(), 12),
                                    row.record.external_delta.matter_raw,
                                    row.record.external_delta.energy_raw,
                                    row.record.selection_origin.name()
                                ))),
                        )
                        .child(Self::compact_button(
                            format!("int-provenance-detail-{row_id}"),
                            tr(lang, "interventions.provenance_select"),
                            selected,
                            CYAN,
                            cx,
                            move |this, _w, cx| {
                                this.interventions_select_provenance_action(row_id, cx)
                            },
                        )),
                );
            }
        }
        if let Some(row) = state
            .selected_provenance
            .and_then(|row_id| state.provenance_by_id(row_id))
        {
            provenance = provenance.child(Self::metric_row(
                tr(lang, "interventions.provenance_id"),
                row.id.to_string(),
            ));
            provenance = provenance
                .child(Self::metric_row(
                    tr(lang, "interventions.provenance_actor"),
                    format!(
                        "{} ({}) · {}",
                        row.record.actor_id.as_str(),
                        row.record.actor_kind.name(),
                        client_identity_text(&row.record.client_identity)
                    ),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.provenance_refs"),
                    format!(
                        "{} / {}",
                        row.record.proposal_id.to_hex(),
                        row.record.approval.approval_id.to_hex()
                    ),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.provenance_hashes"),
                    format!(
                        "{} / {}",
                        row.record.content_hash.to_hex(),
                        row.record.idempotency_key.as_str()
                    ),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.provenance_tick"),
                    format!("{} / {}", row.record.applied_at_tick, row.record.revision),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.provenance_origin"),
                    row.record.selection_origin.name(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.provenance_delta"),
                    format!(
                        "matter {} raw · energy {} raw",
                        row.record.external_delta.matter_raw, row.record.external_delta.energy_raw
                    ),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.provenance_skill"),
                    match &row.record.skill {
                        Some(skill) => format!(
                            "{}@{}",
                            skill.skill_id.as_str(),
                            skill.version.as_deref().unwrap_or("—")
                        ),
                        None => tr(lang, "interventions.none"),
                    },
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.provenance_natural"),
                    tr(lang, "interventions.provenance_natural_false"),
                ));
            let checkpoint_text = match state.checkpoints_for_proposal(row.record.proposal_id) {
                Some((before, after)) => format!("{} / {}", before.to_hex(), after.to_hex()),
                None => tr(lang, "interventions.provenance_checkpoints_unknown"),
            };
            provenance = provenance.child(Self::metric_row(
                tr(lang, "interventions.provenance_checkpoints"),
                checkpoint_text,
            ));
        } else {
            provenance = provenance.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.provenance_none")),
            );
        }
        provenance = provenance.child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "interventions.secrets_note")),
        );
        provenance
    }
}

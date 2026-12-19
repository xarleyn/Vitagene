#[allow(unused_imports)]
use super::*;

impl VitageneDesktop {
    pub(super) fn ai_approvals_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let state = &self.ai_activity;
        let tick = state.current_tick;
        let mut section = Self::ai_section(
            tr(lang, "ai.tab.approvals"),
            state.focus == AiActivityFocus::List,
            AMBER,
        )
        .child(Self::ai_state_line(lang, state.proposals_state))
        .child(Self::ai_state_line(lang, state.approvals_state))
        .child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "ai.note.approval_enumeration")),
        );
        if state.proposals.is_empty() {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "ai.proposals.empty")),
            );
        }
        for proposal in state.proposals.clone() {
            let id = proposal.proposal_id;
            let selected = state.selected_proposal == Some(id);
            let display_state = state.proposal_display_state(&proposal, tick);
            let glyph = match display_state {
                "open" => "✓",
                "expired" => "⚠",
                "consumed" => "■",
                "revoked" => "✕",
                _ => "○",
            };
            let expires_in = proposal.expires_at_tick.saturating_sub(tick);
            section = section.child(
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
                                "{} {} · {} · kind {} · origin {} · expires tick {} ({} ticks)",
                                if selected { "▸" } else { "·" },
                                glyph,
                                display_state.to_uppercase(),
                                proposal.intervention_kind,
                                proposal.selection_origin,
                                proposal.expires_at_tick,
                                expires_in
                            )))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                "proposal {}… · hash {}… · idem {}",
                                short_hex(&id.to_hex(), 12),
                                short_hex(&proposal.content_hash.to_hex(), 16),
                                sanitize_display(proposal.idempotency_key.as_str())
                            ))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(Self::compact_button(
                                "ai-proposal-select",
                                tr(lang, "ai.proposal.review"),
                                selected,
                                CYAN,
                                cx,
                                move |this, _w, cx| this.ai_activity_select_proposal_action(id, cx),
                            ))
                            .child(Self::compact_button(
                                "ai-proposal-revoke",
                                tr(lang, "ai.proposal.revoke"),
                                false,
                                AMBER,
                                cx,
                                move |this, _w, cx| this.ai_activity_revoke_proposal_action(id, cx),
                            )),
                    ),
            );
        }
        if let Some(proposal_id) = state.selected_proposal {
            if let Some(review) = state.review_for(proposal_id) {
                section = section.child(self.ai_review_details(lang, &review));
            } else if state.payload_loading == Some(proposal_id) {
                section = section.child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "ai.review.loading")),
                );
            } else if let Some(error) = &state.payload_error {
                section = section.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                    "⚠ {} · {} · {}",
                    tr(lang, "ai.review.error"),
                    error.code_name(),
                    sanitize_display(error.detail())
                )));
            } else {
                section = section.child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "ai.review.none")),
                );
            }
            let proposal_open = state.proposal_meta(proposal_id).is_some_and(|meta| {
                meta.state == vitagene_persistence::ProposalState::Open
                    && tick < meta.expires_at_tick
            });
            let review_ready = state
                .review_for(proposal_id)
                .is_some_and(|review| review.hash_matches);
            let can_approve = state.repo_available && proposal_open && review_ready;
            section = section.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Self::compact_button(
                        "ai-review-refresh",
                        tr(lang, "ai.review.reload"),
                        false,
                        CYAN,
                        cx,
                        |this, _w, cx| this.ai_activity_review_selected_action(cx),
                    ))
                    .child(Self::compact_button(
                        "ai-approve-trusted",
                        format!(
                            "{} {}",
                            if can_approve { "✓" } else { "○" },
                            tr(lang, "ai.approve.trusted")
                        ),
                        can_approve,
                        TEAL,
                        cx,
                        |this, _w, cx| this.ai_activity_approve_selected_action(cx),
                    ))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(if can_approve { TEAL } else { AMBER }))
                            .child(tr(
                                lang,
                                if can_approve {
                                    "ai.approve.ready"
                                } else {
                                    "ai.approve.not_ready"
                                },
                            )),
                    ),
            );
        }
        section = section.child(
            div()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(CYAN))
                .child(tr(lang, "ai.approvals.known")),
        );
        if state.approvals.is_empty() {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "ai.approvals.empty")),
            );
        }
        for approval in state.approvals.clone() {
            let approval_id = approval.approval.approval_id;
            let status = state.approval_status(&approval);
            let remaining = approval_expiry_countdown(&approval.approval, tick);
            let selected = state.selected_approval == Some(approval_id);
            section = section.child(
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
                                "{} {} {} · single-use {} · approver {} · issued {} expires {} ({} ticks left)",
                                if selected { "▸" } else { "·" },
                                status.glyph(),
                                tr(lang, status.label_key()),
                                if approval.approval.single_use { "✓" } else { "⚠" },
                                sanitize_display(approval.approval.approver.as_str()),
                                approval.approval.issued_at_tick,
                                approval.approval.expires_at_tick,
                                remaining
                            )))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                "approval {}… · proposal {}… · hash {}… · stored {}",
                                short_hex(&approval_id.to_hex(), 12),
                                short_hex(&approval.approval.proposal_id.to_hex(), 12),
                                short_hex(&approval.approval.content_hash.to_hex(), 16),
                                approval.state.as_str().to_uppercase()
                            ))),
                    )
                    .child(Self::compact_button(
                        "ai-approval-revoke",
                        tr(lang, "ai.approval.revoke"),
                        false,
                        AMBER,
                        cx,
                        move |this, _w, cx| {
                            this.ai_activity_revoke_approval_action(approval_id, cx)
                        },
                    )),
            );
        }
        if !state.approval_missing.is_empty() {
            section = section.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                        "⚠ {} · {}",
                        tr(lang, "ai.approvals.missing"),
                        state
                            .approval_missing
                            .iter()
                            .map(|id| format!("{}…", short_hex(&id.to_hex(), 8)))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )));
        }
        section
    }

    pub(super) fn ai_agents_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let state = &self.ai_activity;
        let tick = state.current_tick;
        let actor = state
            .selected_actor
            .clone()
            .unwrap_or_else(|| LOCAL_ACTOR_ID.to_owned());
        let active_intervention = state.active_intervention_grants_for(&actor).len();
        let mut section = Self::ai_section(
            tr(lang, "ai.tab.agents"),
            state.focus == AiActivityFocus::Actions,
            CYAN,
        )
        .child(Self::ai_state_line(lang, state.grants_state))
        .child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "ai.note.policy_store_only")),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(Self::compact_button(
                    "ai-actor-prev",
                    format!("◂ {}", tr(lang, "ai.actor.select")),
                    false,
                    CYAN,
                    cx,
                    |this, _w, cx| {
                        this.ai_activity.cycle_actor_selection(-1);
                        cx.notify();
                    },
                ))
                .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                    "{} {}",
                    tr(lang, "ai.actor.selected"),
                    sanitize_display(&actor)
                )))
                .child(Self::compact_button(
                    "ai-actor-next",
                    format!("{} ▸", tr(lang, "ai.actor.select")),
                    false,
                    CYAN,
                    cx,
                    |this, _w, cx| {
                        this.ai_activity.cycle_actor_selection(1);
                        cx.notify();
                    },
                ))
                .child(Self::compact_button(
                    "ai-regrant-propose",
                    tr(lang, "ai.regrant.propose"),
                    false,
                    TEAL,
                    cx,
                    |this, _w, cx| this.ai_activity_regrant_action(CAP_INTERVENTION_PROPOSE, cx),
                ))
                .child(Self::compact_button(
                    "ai-regrant-execute",
                    tr(lang, "ai.regrant.execute"),
                    false,
                    TEAL,
                    cx,
                    |this, _w, cx| this.ai_activity_regrant_action(CAP_INTERVENTION_EXECUTE, cx),
                ))
                .child(Self::compact_button(
                    "ai-pause-actor",
                    format!(
                        "■ {} ({})",
                        tr(lang, "ai.pause.action"),
                        active_intervention
                    ),
                    state.pause_confirm.as_deref() == Some(actor.as_str()),
                    AMBER,
                    cx,
                    |this, _w, cx| this.ai_activity_pause_selected_actor_action(cx),
                )),
        );
        if let Some(confirm_actor) = &state.pause_confirm {
            let count = state.pause_confirm_count();
            section = section
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .p_2()
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(AMBER))
                        .child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                            "⚠ {} · actor {} · {} {}",
                            tr(lang, "ai.pause.confirm_note"),
                            sanitize_display(confirm_actor),
                            count,
                            tr(lang, "ai.pause.grants_affected")
                        ))),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(Self::compact_button(
                            "ai-pause-confirm",
                            tr(lang, "ai.pause.confirm"),
                            true,
                            AMBER,
                            cx,
                            |this, _w, cx| this.ai_activity_confirm_pause_action(cx),
                        ))
                        .child(Self::compact_button(
                            "ai-pause-cancel",
                            tr(lang, "common.cancel"),
                            false,
                            CYAN,
                            cx,
                            |this, _w, cx| this.ai_activity_cancel_pause_action(cx),
                        )),
                );
        }
        if let Some(batch) = &state.pause_batch {
            section = section.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                "… {} · actor {} · {}/{} · failed {}",
                tr(lang, "ai.pause.in_progress"),
                sanitize_display(&batch.actor),
                batch.completed,
                batch.total,
                batch.failed
            )));
        }
        let grants = state.grants_for_selected_actor();
        if grants.is_empty() {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "ai.grants.empty")),
            );
        }
        for (index, grant) in grants.into_iter().enumerate() {
            let selected = index
                == state
                    .selected_grant_index
                    .min(state.grants_for_selected_actor().len().saturating_sub(1));
            let status = if grant.state == vitagene_persistence::PolicyGrantState::Revoked {
                ("✕", "ai.grant.revoked")
            } else if grant.state == vitagene_persistence::PolicyGrantState::Expired
                || grant.grant.expires_at_tick <= tick
            {
                ("⚠", "ai.grant.expired")
            } else if grant.grant.max_uses.is_some_and(|max| grant.uses >= max) {
                ("■", "ai.grant.exhausted")
            } else {
                ("✓", "ai.grant.active")
            };
            let grant_id = grant.grant.grant_id.clone();
            section = section.child(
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
                                "{} {} {} · {} · expires tick {} · uses {}/{}",
                                if selected { "▸" } else { "·" },
                                status.0,
                                tr(lang, status.1),
                                sanitize_display(&grant.grant.capability),
                                grant.grant.expires_at_tick,
                                grant.uses,
                                grant
                                    .grant
                                    .max_uses
                                    .map(|max| max.to_string())
                                    .unwrap_or_else(|| "∞".to_owned())
                            )))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                "grant {} · actor {}",
                                sanitize_display(&grant.grant.grant_id),
                                sanitize_display(grant.grant.actor_id.as_str())
                            ))),
                    )
                    .child(Self::compact_button(
                        "ai-grant-revoke",
                        tr(lang, "ai.grant.revoke"),
                        false,
                        AMBER,
                        cx,
                        move |this, _w, cx| {
                            this.ai_activity_revoke_grant_action(grant_id.clone(), cx)
                        },
                    )),
            );
        }
        section
    }

    pub(super) fn ai_research_section(&self, lang: Language, _cx: &mut Context<Self>) -> Div {
        let state = &self.ai_activity;
        let mut section = Self::ai_section(
            tr(lang, "ai.tab.research"),
            state.focus == AiActivityFocus::List,
            TEAL,
        )
        .child(Self::ai_state_line(lang, state.research_state))
        .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
            "{} · {} {}",
            tr(lang, "ai.note.research_enumeration"),
            tr(lang, "ai.research.known"),
            state.known_research_job_ids.len()
        )));
        if state.research_jobs.is_empty() {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "ai.research.empty")),
            );
        }
        for (index, entry) in state.research_jobs.iter().enumerate() {
            let selected = index
                == state
                    .selected_research_index
                    .min(state.research_jobs.len().saturating_sub(1));
            section = section.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if selected { CYAN } else { LINE }))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                            "{} ▤ {} · label {} · state {} · tick {} · pinned {} · expires {}",
                            if selected { "▸" } else { "·" },
                            sanitize_display(&entry.job.job_id),
                            sanitize_display(&entry.job.label),
                            sanitize_display(&entry.job.state),
                            entry.job.context.tick,
                            entry.job.pinned,
                            entry
                                .job
                                .expires_at_tick
                                .map(|tick| tick.to_string())
                                .unwrap_or_else(|| "—".to_owned())
                        )))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "ai.research.metadata_only")),
                    ),
            );
            for artifact in &entry.artifacts {
                section = section.child(
                    div().pl_4().text_xs().text_color(rgb(MUTED)).child(format!(
                        "▥ {} · label {} · media {} · hash {}… · size {} B · pinned {} · expires {} · no bytes",
                        sanitize_display(&artifact.artifact_id),
                        sanitize_display(&artifact.label),
                        sanitize_display(&artifact.media_type),
                        short_hex(&artifact.content_hash.to_hex(), 16),
                        artifact.size_bytes,
                        artifact.pinned,
                        artifact
                            .expires_at_tick
                            .map(|tick| tick.to_string())
                            .unwrap_or_else(|| "—".to_owned())
                    )),
                );
            }
        }
        if !state.research_missing.is_empty() {
            section = section.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                "⚠ {} · {}",
                tr(lang, "ai.research.missing"),
                state
                    .research_missing
                    .iter()
                    .map(|id| sanitize_display(id))
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        section
    }

    pub(super) fn ai_quota_section(&self, lang: Language, _cx: &mut Context<Self>) -> Div {
        let state = &self.ai_activity;
        let mut section = Self::ai_section(
            tr(lang, "ai.tab.quota"),
            state.focus == AiActivityFocus::List,
            CYAN,
        )
        .child(Self::ai_state_line(lang, state.quota_state))
        .child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "ai.quota.readonly_note")),
        );
        if state.quota_accounts.is_empty() {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "ai.quota.empty")),
            );
        }
        for (index, entry) in state.quota_accounts.iter().enumerate() {
            let selected = index
                == state
                    .selected_quota_index
                    .min(state.quota_accounts.len().saturating_sub(1));
            let account = &entry.account;
            let exists = account.updated_at != 0 || !entry.ledger.is_empty();
            let soft_exceeded = account
                .soft_limit
                .is_some_and(|limit| account.consumed.saturating_add(account.reserved) > limit);
            section = section.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if selected { CYAN } else { LINE }))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                        "{} {} {}/{} · consumed {} · reserved {} · soft {} · hard {} · {}",
                        if selected { "▸" } else { "·" },
                        if exists { "✓" } else { "○" },
                        sanitize_display(&account.scope),
                        sanitize_display(&account.unit),
                        account.consumed,
                        account.reserved,
                        account
                            .soft_limit
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "—".to_owned()),
                        account
                            .hard_limit
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "—".to_owned()),
                        if exists {
                            tr(lang, "ai.quota.account_created")
                        } else {
                            tr(lang, "ai.quota.account_not_created")
                        }
                    )))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(if soft_exceeded { AMBER } else { MUTED }))
                            .child(format!(
                                "{} {} · {} {}",
                                if soft_exceeded { "⚠" } else { "·" },
                                tr(lang, "ai.quota.soft_exceeded"),
                                tr(lang, "ai.quota.ledger_entries"),
                                entry.ledger.len()
                            )),
                    ),
            );
            for ledger in entry.ledger.iter().take(12) {
                section =
                    section.child(div().pl_4().text_xs().text_color(rgb(MUTED)).child(format!(
                        "#{} · {} · amount {} · Δc {} Δr {} · after c{} r{} · tick {} · phase {}",
                        ledger.entry_id,
                        sanitize_display(&ledger.operation),
                        ledger.amount,
                        ledger.delta_consumed,
                        ledger.delta_reserved,
                        ledger.consumed_after,
                        ledger.reserved_after,
                        ledger.context.tick,
                        sanitize_display(&ledger.context.phase)
                    )));
            }
        }
        section
    }
}

#[allow(unused_imports)]
use super::*;

impl DesktopRuntime {
    pub(crate) fn genome_lab_apply_tab(&self, cx: &mut Context<Self>) -> Div {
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
            .child(Self::lab_compact_button(
                "lab-apply-open",
                tr(lang, "lab.apply_open"),
                true,
                AMBER,
                cx,
                |this, _w, cx| this.open_genome_lab_apply(cx),
            ));
        body
    }

    pub(crate) fn genome_lab_apply_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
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
                Self::lab_compact_button(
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
                Self::lab_compact_button(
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
                        .child(Self::lab_compact_button(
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
                tr_fmt(
                    lang,
                    "lab.apply.context_line",
                    &[
                        &format!(
                            "{}…",
                            short_hex(&preview.preconditions.world_id.to_hex(), 8)
                        ),
                        &preview.preconditions.world_epoch.to_string(),
                        &preview.preconditions.expected_tick.to_string(),
                        &preview.preconditions.expected_revision.to_string(),
                        &preview
                            .preconditions
                            .expected_state_hash
                            .map(|digest| short_hex(&digest.to_hex(), 12))
                            .unwrap_or_else(|| tr(lang, "inspector.unavailable_short")),
                    ],
                ),
            ));
            match &preview.intervention {
                vitagene_protocol::sim_v2::InterventionKindV1::ReplaceGenomeResetVm(params) => {
                    review = review.child(Self::metric_row(
                        tr(lang, "lab.apply_expected_cell"),
                        tr_fmt(
                            lang,
                            "lab.apply.cell_genome",
                            &[
                                &params.cell_id.to_string(),
                                &format!(
                                    "{}…",
                                    short_hex(&params.expected_current_genome.digest.to_hex(), 16)
                                ),
                            ],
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
                Some(report) => tr_fmt(
                    lang,
                    "lab.apply.genome_summary",
                    &[
                        &tr(lang, "lab.compare_changed"),
                        &tr_fmt(
                            lang,
                            "lab.compare_distance",
                            &[&report.summary.distance.total_feature_changes().to_string()],
                        ),
                        &report.summary.gene_diffs.to_string(),
                        &report.summary.instruction_diffs.to_string(),
                        &report.summary.constant_diffs.to_string(),
                    ],
                ),
                None => "—".to_string(),
            };
            review = review.child(Self::metric_row(tr(lang, "lab.apply_diff"), diff_text));
            let validation_text = match self.genome_lab.validation_view() {
                Some(view) if view.valid => tr_fmt(
                    lang,
                    "lab.apply.warnings",
                    &[
                        &tr(lang, "lab.validation_valid"),
                        &view.warnings.len().to_string(),
                    ],
                ),
                Some(view) => tr_fmt(
                    lang,
                    "lab.apply.errors",
                    &[
                        &tr(lang, "lab.validation_invalid"),
                        &view.errors.len().to_string(),
                    ],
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
                        tr_fmt(
                            lang,
                            "lab.apply.sandbox_steps",
                            &[
                                &snapshot.steps_taken.to_string(),
                                &snapshot
                                    .stop_reason
                                    .map(|reason| reason.name().to_string())
                                    .unwrap_or_else(|| tr(lang, "lab.sandbox.running_fallback")),
                                &snapshot.state.faults.to_string(),
                                &format_raw_energy(snapshot.fuel_raw),
                            ],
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
        propose_section = propose_section.child(Self::lab_compact_button(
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
        approve_section = approve_section.child(Self::lab_compact_button(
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
            tr_fmt(
                lang,
                "lab.apply.applied_cell",
                &[
                    &tr_fmt(
                        lang,
                        key,
                        &[&short_hex(&applied.checkpoint_before.to_hex(), 12)],
                    ),
                    &outcome_cell_id(&applied.outcome).to_string(),
                ],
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
            .child(Self::lab_compact_button(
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
            execute_section = execute_section.child(Self::lab_compact_button(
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
                    tr_fmt(
                        lang,
                        "lab.apply.matter_energy",
                        &[
                            &applied.external_delta.matter_raw.to_string(),
                            &applied.external_delta.energy_raw.to_string(),
                        ],
                    ),
                ));
        }
        body = body.child(execute_section);

        let card = div()
            .id("genome-lab-apply-overlay")
            .role(gpui::Role::Dialog)
            .aria_label(tr(self.ui.language, "lab.tab.apply"))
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
                    .child(Self::lab_compact_button(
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
        self.modal_backdrop(cx, card, |this, cx| {
            this.genome_lab.apply_close();
            cx.notify();
        })
    }
}

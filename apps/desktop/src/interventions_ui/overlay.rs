#[allow(unused_imports)]
use super::*;

impl DesktopRuntime {
    pub(crate) fn interventions_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let state = &self.interventions;
        let status = self.bridge.status();
        let tick = state.current_tick();
        let focus = state.focus;
        let mut body = div().flex().flex_col().gap_2();

        // Common status/error banner.
        if let Some(reason) = status.checkpoint_support.unavailable_reason() {
            body = body.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                "⚠ {}",
                tr_fmt(lang, "interventions.checkpoint_unavailable", &[reason])
            )));
        }
        if state.host_state != SimState::Paused {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "interventions.host_running_hint")),
            );
        }
        if let Some(note) = state.status_note_key {
            body = body.child(div().text_xs().text_color(rgb(CYAN)).child(format!(
                "{} {}",
                tr(lang, "interventions.status_note"),
                tr(lang, note)
            )));
        }
        if let Some(error) = &state.error {
            let class = if error.is_policy_denied() {
                tr(lang, "error.class.policy_denied")
            } else if error.is_core(SimErrorCode::CheckpointUnavailable) {
                tr(lang, "error.class.unavailable")
            } else if error.retryable() {
                tr(lang, "error.class.retryable")
            } else {
                tr(lang, "error.class.terminal")
            };
            body = body.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                "⚠ {} · {class} · {} · {}",
                tr(lang, "interventions.error"),
                error.code_name(),
                sanitize_display(error.detail())
            )));
        }
        if let Some(block) = &state.block {
            let detail = block.detail();
            let text = if detail.is_empty() {
                tr(lang, block.label_key())
            } else {
                tr_fmt(lang, block.label_key(), &[&sanitize_display(&detail)])
            };
            body = body.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                "✕ {} {}",
                tr(lang, "interventions.blocked"),
                text
            )));
        }

        // Policy / local actor section.
        body = body.child(self.interventions_overlay_policy(lang, tick, focus, cx));

        // Draft / review section.
        body = body.child(self.interventions_overlay_draft(lang, tick, focus, cx));

        // Review + flow section.
        body = body.child(self.interventions_overlay_flow(lang, tick, focus, cx));

        // Proposals / known approvals lists.
        body = body.child(self.interventions_overlay_proposals(lang, tick, focus, cx));

        // Read-only provenance/audit section.
        body = body.child(self.interventions_overlay_provenance(lang, tick, focus, cx));

        // Keyboard hint.
        body = body.child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "interventions.keyboard_hint")),
        );

        let card = div()
            .id("interventions-overlay")
            .role(gpui::Role::Dialog)
            .aria_label(tr(lang, "interventions.title"))
            .w(relative(0.92))
            .max_w(scaled_rem(1380.0))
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
                    .gap_2()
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
                                    .child(tr(lang, "interventions.title")),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(tr(lang, "interventions.subtitle")),
                            ),
                    )
                    .child(Self::compact_button(
                        "int-close",
                        tr(lang, "interventions.close"),
                        false,
                        CYAN,
                        cx,
                        |this, _w, cx| this.close_overlay(cx),
                    )),
            )
            .child(body);
        self.modal_backdrop(cx, card, |this, cx| this.close_overlay(cx))
    }
}

pub(super) fn applied_outcome_text(lang: Language, outcome: &InterventionOutcomeV1) -> String {
    match outcome {
        InterventionOutcomeV1::InjectedGenome { cell_id, genome } => format!(
            "{}: {} · {} {}…",
            tr(lang, "interventions.kind.inject_genome"),
            cell_id,
            tr(lang, "interventions.applied_genome"),
            short_hex(&genome.digest.to_hex(), 20)
        ),
        InterventionOutcomeV1::ReplacedGenomeResetVm {
            cell_id,
            previous_genome,
            new_genome,
        } => format!(
            "{}: {} · {} {}… → {}…",
            tr(lang, "interventions.kind.replace_genome"),
            cell_id,
            tr(lang, "interventions.applied_genome"),
            short_hex(&previous_genome.digest.to_hex(), 16),
            short_hex(&new_genome.digest.to_hex(), 16)
        ),
        InterventionOutcomeV1::EditedEnvironment {
            operation_count,
            audit_label,
        } => format!(
            "{}: {} ops · label {}",
            tr(lang, "interventions.kind.edit_environment"),
            operation_count,
            sanitize_display(audit_label)
        ),
    }
}

pub(super) fn client_identity_text(
    identity: &vitagene_protocol::sim_v2::ClientIdentityV1,
) -> String {
    match identity {
        vitagene_protocol::sim_v2::ClientIdentityV1::Claimed(actor) => {
            format!("claimed {}", actor.as_str())
        }
        vitagene_protocol::sim_v2::ClientIdentityV1::Verified { actor, verifier } => {
            format!("verified {} by {}", actor.as_str(), verifier.as_str())
        }
    }
}

pub(super) fn selected_payload_summary(
    payload: &vitagene_protocol::sim_v2::InterventionProposalV1,
) -> String {
    match &payload.intervention {
        InterventionKindV1::InjectGenome(params) => format!(
            "InjectGenome · placement ({}, {}, {}) · matter {} raw · energy {} raw · genome {}… · origin {}",
            params.placement.x_q16_16,
            params.placement.y_q16_16,
            params.placement.orientation_q16_16,
            params.initial_matter_raw,
            params.initial_energy_raw,
            short_hex(&params.genome.genome_hash().to_hex(), 20),
            params.selection_origin.name()
        ),
        InterventionKindV1::ReplaceGenomeResetVm(params) => format!(
            "ReplaceGenomeResetVm · cell {} · before {}… → after {}… · origin {}",
            params.cell_id,
            short_hex(&params.expected_current_genome.digest.to_hex(), 20),
            short_hex(&params.replacement_genome.genome_hash().to_hex(), 20),
            params.selection_origin.name()
        ),
        InterventionKindV1::EditEnvironment(params) => format!(
            "EditEnvironment · {} ops · delta m{} e{} · label {} · origin {}",
            params.operations.len(),
            params.declared_external_delta.matter_raw,
            params.declared_external_delta.energy_raw,
            sanitize_display(&params.audit_label),
            params.selection_origin.name()
        ),
    }
}

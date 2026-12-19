#[allow(unused_imports)]
use super::*;

impl DesktopRuntime {
    pub(crate) fn interventions_overlay_policy(
        &self,
        lang: Language,
        tick: u64,
        focus: InterventionFocus,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &self.interventions;
        let mut policy = Self::int_section(
            tr(lang, "interventions.capabilities"),
            focus == InterventionFocus::Policy,
            CYAN,
        )
        .child(Self::metric_row(
            tr(lang, "interventions.actor"),
            state.actor_id.as_str(),
        ));
        if state.is_default_deny(tick) {
            policy = policy.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!("○ {}", tr(lang, "interventions.default_deny"))),
            );
        }
        policy = policy.child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "interventions.policy_note")),
        );
        for choice in CAPABILITY_CHOICES {
            let capability = choice.capability;
            let cap_status = state.capability_status(capability, tick);
            let glyph = cap_status.glyph();
            let status_text = tr(lang, cap_status.label_key());
            let active = cap_status == CapabilityUiStatus::Active;
            let row = div()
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
                            "{glyph} {} · {status_text}",
                            tr(lang, choice.label_key)
                        )))
                        .child(div().text_xs().text_color(rgb(MUTED)).child(capability)),
                )
                .child(Self::compact_button(
                    format!("int-grant-{capability}"),
                    format!("{} {}", "＋", tr(lang, "interventions.cap_grant")),
                    active,
                    CYAN,
                    cx,
                    move |this, _w, cx| this.interventions_grant_action(capability, cx),
                ));
            policy = policy.child(row);
        }
        policy = policy.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(Self::compact_button(
                    "int-refresh-caps",
                    tr(lang, "interventions.cap_refresh"),
                    false,
                    CYAN,
                    cx,
                    |this, _w, cx| this.interventions_refresh_capabilities_action(cx),
                ))
                .child(Self::compact_button(
                    "int-refresh-quota",
                    tr(lang, "interventions.quota_refresh"),
                    false,
                    CYAN,
                    cx,
                    |this, _w, cx| this.interventions_refresh_quota_action(cx),
                )),
        );
        policy = policy.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
            "{}: {}",
            tr(lang, "interventions.cap_grants"),
            state.actor_grants().len()
        )));
        let grants: Vec<StoredPolicyGrant> = state.actor_grants().into_iter().cloned().collect();
        if grants.is_empty() {
            policy = policy.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.cap_none")),
            );
        } else {
            for grant in grants {
                let grant_id = grant.grant.grant_id.clone();
                let state_label = grant.state.as_str();
                let uses_text = match grant.grant.max_uses {
                    Some(max) => tr_fmt(
                        lang,
                        "interventions.cap_uses",
                        &[&grant.uses.to_string(), &max.to_string()],
                    ),
                    None => tr_fmt(
                        lang,
                        "interventions.cap_uses",
                        &[&grant.uses.to_string(), "∞"],
                    ),
                };
                let expires_text = tr_fmt(
                    lang,
                    "interventions.cap_expires",
                    &[&grant.grant.expires_at_tick.to_string()],
                );
                policy = policy.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .py_1()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .min_w(px(0.0))
                                .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                                    "{} · {} · {} · {}",
                                    grant.grant.capability, state_label, uses_text, expires_text
                                )))
                                .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                    "{} {}…",
                                    tr(lang, "interventions.provenance_id"),
                                    short_hex(&grant.grant.grant_id, 16)
                                ))),
                        )
                        .child(Self::compact_button(
                            format!("int-revoke-grant-{grant_id}"),
                            tr(lang, "interventions.cap_revoke"),
                            false,
                            AMBER,
                            cx,
                            move |this, _w, cx| {
                                this.interventions_revoke_capability_action(grant_id.clone(), cx)
                            },
                        )),
                );
            }
        }
        policy = policy.child(Self::metric_row(
            tr(lang, "interventions.quota"),
            match &state.quota {
                Some(account) => tr_fmt(
                    lang,
                    "interventions.quota_value",
                    &[
                        &account.consumed.to_string(),
                        &account.reserved.to_string(),
                        &account
                            .soft_limit
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "—".to_owned()),
                        &account
                            .hard_limit
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "—".to_owned()),
                    ],
                ),
                None => tr(lang, "interventions.quota_none"),
            },
        ));
        policy
    }

    pub(crate) fn interventions_overlay_draft(
        &self,
        lang: Language,
        _tick: u64,
        focus: InterventionFocus,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &self.interventions;
        let draft = &state.draft;
        let mut draft_section = Self::int_section(
            tr(lang, "interventions.draft"),
            focus == InterventionFocus::Draft,
            CYAN,
        )
        .child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "interventions.draft_note")),
        );
        if let Some(context) = &state.context {
            draft_section = draft_section.child(Self::metric_row(
                tr(lang, "interventions.context"),
                format!(
                    "world {}… · branch {}… · epoch {} · tick {} · rev {}",
                    short_hex(&context.world_id.to_hex(), 8),
                    short_hex(&context.branch_id.to_hex(), 8),
                    context.world_epoch,
                    context.expected_tick,
                    context.expected_revision
                ),
            ));
        } else {
            draft_section = draft_section.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "interventions.context_none")),
            );
        }
        let kind_buttons = InterventionKindChoice::ALL
            .into_iter()
            .map(|kind| {
                let active = draft.kind == kind;
                Self::compact_button(
                    match kind {
                        InterventionKindChoice::InjectGenome => "int-kind-inject",
                        InterventionKindChoice::ReplaceGenomeResetVm => "int-kind-replace",
                        InterventionKindChoice::EditEnvironment => "int-kind-edit",
                    },
                    format!(
                        "{} {}",
                        if active { "▸" } else { "·" },
                        tr(lang, kind.label_key())
                    ),
                    active,
                    CYAN,
                    cx,
                    move |this, _w, cx| {
                        this.interventions.select_kind(kind);
                        cx.notify();
                    },
                )
            })
            .collect::<Vec<_>>();
        draft_section = draft_section.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(format!("{}:", tr(lang, "interventions.kind"))),
                )
                .children(kind_buttons),
        );
        let origin_buttons = draft
            .kind
            .allowed_origins()
            .iter()
            .map(|origin| {
                let origin = *origin;
                let active = draft.selection_origin == origin;
                let key = match origin {
                    SelectionOriginV1::UserDirected => "interventions.origin.user",
                    SelectionOriginV1::Mixed => "interventions.origin.mixed",
                    SelectionOriginV1::ScenarioDirected => "interventions.origin.scenario",
                    _ => "interventions.origin.user",
                };
                Self::compact_button(
                    match origin {
                        SelectionOriginV1::UserDirected => "int-origin-user",
                        SelectionOriginV1::Mixed => "int-origin-mixed",
                        _ => "int-origin-scenario",
                    },
                    format!("{} {}", if active { "▸" } else { "·" }, tr(lang, key)),
                    active,
                    CYAN,
                    cx,
                    move |this, _w, cx| {
                        let _ = this.interventions.select_origin(origin);
                        cx.notify();
                    },
                )
            })
            .collect::<Vec<_>>();
        draft_section = draft_section.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(format!("{}:", tr(lang, "interventions.origin"))),
                )
                .children(origin_buttons),
        );
        if draft.kind == InterventionKindChoice::EditEnvironment {
            let op_buttons = crate::interventions::EnvironmentOpDraftKind::ALL
                .into_iter()
                .map(|op| {
                    let active = draft.env_op == op;
                    Self::compact_button(
                        match op {
                            crate::interventions::EnvironmentOpDraftKind::SetLightChunk => {
                                "int-env-light"
                            }
                            crate::interventions::EnvironmentOpDraftKind::ApplyMatterPulse => {
                                "int-env-matter"
                            }
                        },
                        format!(
                            "{} {}",
                            if active { "▸" } else { "·" },
                            tr(lang, op.label_key())
                        ),
                        active,
                        CYAN,
                        cx,
                        move |this, _w, cx| {
                            this.interventions.select_env_op(op);
                            cx.notify();
                        },
                    )
                })
                .collect::<Vec<_>>();
            draft_section = draft_section.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(format!("{}:", tr(lang, "interventions.env_op"))),
                    )
                    .children(op_buttons),
            );
        }
        if draft.kind != InterventionKindChoice::EditEnvironment {
            let source_text = match self.interventions_genome_ready() {
                Some((isa, digest)) => tr_fmt(
                    lang,
                    "interventions.genome_source_lab_ready",
                    &[&format!("ISA v{isa} · {}…", short_hex(&digest, 24))],
                ),
                None => tr(lang, "interventions.genome_source_missing"),
            };
            draft_section = draft_section.child(
                div()
                    .text_xs()
                    .text_color(rgb(
                        if source_text == tr(lang, "interventions.genome_source_missing") {
                            AMBER
                        } else {
                            TEAL
                        },
                    ))
                    .child(format!(
                        "{}: {source_text}",
                        tr(lang, "interventions.genome_source")
                    )),
            );
        }
        let active_field = state.active_field_or_first();
        for field in InterventionField::for_kind(draft.kind).iter().copied() {
            let focused_field = focus == InterventionFocus::Draft && active_field == Some(field);
            let value = draft.field(field);
            draft_section = draft_section.child(
                div()
                    .id(field.label_key())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_1()
                    .py(scaled_rem(2.0))
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if focused_field { CYAN } else { LINE }))
                    .bg(rgb(if focused_field { 0x0E2635 } else { PANEL }))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "{} {}",
                        if focused_field { "▸" } else { "·" },
                        tr(lang, field.label_key())
                    )))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .child(if value.is_empty() {
                                "—".to_owned()
                            } else {
                                sanitize_display(value)
                            }),
                    ),
            );
        }
        draft_section = draft_section.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(Self::compact_button(
                    "int-prepare",
                    tr(lang, "interventions.prepare"),
                    state.preview.is_some(),
                    CYAN,
                    cx,
                    |this, _w, cx| this.interventions_prepare_action(cx),
                ))
                .child(Self::compact_button(
                    "int-refresh-context",
                    tr(lang, "interventions.refresh_context"),
                    false,
                    CYAN,
                    cx,
                    |this, _w, cx| {
                        this.interventions_sync_context();
                        cx.notify();
                    },
                )),
        );
        draft_section
    }
}

//! Desktop wiring and inspector rendering for the protocol v2.1 debugger
//! queries (`GetCellVm` and `GetTraceV2`, VIT-116). The queries are read-only;
//! stale replies are dropped by the pure state in `debugger_v2`.

#[allow(unused_imports)]
use super::*;

use crate::debugger_v2::{
    DEBUGGER_V2_MAX_TRACE_PAGES_PER_REFRESH, DebugQueryKey, TraceCurrentContext, TraceQueryKey,
    TraceV2ReplyOutcome, epigenome_bits, fault_label, format_flags, format_fuel,
    format_register_value, format_trace_v2_entry, gene_state_glyph, memory_hex_rows,
    memory_word_rows, promoter_reason_label, stop_reason_label, trace_energy_summary_v1,
    trace_energy_summary_v2, vm_fields_consistent,
};

/// Maximum gene rows rendered in the Regulation Inspector (deterministic).
const MAX_GENE_STATE_ROWS_SHOWN: usize = 64;

fn format_energy_q16(value: i32) -> String {
    format!("{value} raw · {:.5} E", value as f32 / 65_536.0)
}

impl VitageneDesktop {
    // ----------------------------------------------------------------------
    // Protocol v2.1 queries: GetCellVm + GetTraceV2
    // ----------------------------------------------------------------------

    fn current_vm_query(&self) -> Option<(SnapshotRefV1, DebugQueryKey, bool)> {
        let frame = self.frames.current_frame.as_ref()?;
        let cell_id = self.selected_cell_id()?;
        let selection_matches = self
            .shared
            .borrow()
            .selection
            .as_ref()
            .is_some_and(|selection| {
                selection.reference.matches_context(frame) && selection.reference.cell_id == cell_id
            });
        if !selection_matches || find_cell(frame, cell_id).is_none() {
            return None;
        }
        let snapshot = SnapshotRefV1 {
            world_epoch: frame.world_epoch,
            branch_id: frame.branch_id,
            tick: frame.tick,
            revision: frame.revision,
            snapshot_token: None,
        };
        let key = DebugQueryKey::from_snapshot(&snapshot, cell_id);
        let running = frame.summary.state == SimState::Running;
        Some((snapshot, key, running))
    }

    /// Issues read-only `GetCellVm` queries for the selected cell. Throttled
    /// while running (30 ticks, immediate on selection/pause/step), never
    /// duplicates an in-flight request and drops stale replies honestly.
    pub(super) fn maybe_query_cell_vm(&mut self) {
        if matches!(self.bridge.status().state, SimState::Restoring) {
            return;
        }
        let Some((snapshot, key, running)) = self.current_vm_query() else {
            return;
        };
        if !self.debugger_v2.vm_should_request(&key, running) {
            return;
        }
        match self.bridge.v2_query_cell_vm(snapshot.clone(), key.cell_id) {
            Ok(request_id) => {
                self.debugger_v2
                    .begin_vm_request(request_id, snapshot, key.cell_id);
                self.poll_requested = true;
            }
            Err(error) => {
                self.debugger_v2.record_vm_transport_error(&error, &key);
            }
        }
    }

    pub(super) fn handle_vm_v2_reply(&mut self, reply: V2Reply) {
        let current = self.current_vm_query().map(|(_, key, _)| key);
        let _outcome =
            self.debugger_v2
                .apply_vm_reply(reply.request_id, reply.result, current.as_ref());
        self.poll_requested = true;
    }

    fn trace_current_context(&self) -> Option<TraceCurrentContext> {
        let subscription = self.live_debugger.subscription?;
        let frame = self.frames.current_frame.as_ref()?;
        Some(TraceCurrentContext {
            subscription_id: subscription.subscription_id,
            world_epoch: frame.world_epoch,
            branch_id: frame.branch_id,
        })
    }

    fn request_trace_v2_page_for_key(
        &mut self,
        key: &TraceQueryKey,
        cursor: Option<Vec<u8>>,
        continuation: bool,
    ) -> bool {
        match self.bridge.v2_query_trace_v2(
            key.snapshot(),
            key.subscription_id,
            TRACE_PAGE_LIMIT,
            cursor,
        ) {
            Ok(request_id) => {
                self.debugger_v2
                    .begin_trace_v2_request(request_id, key, continuation);
                self.poll_requested = true;
                true
            }
            Err(error) => {
                self.debugger_v2.record_trace_v2_transport_error(&error);
                false
            }
        }
    }

    /// Attempts a TraceV2 refresh for the active subscription. Returns `true`
    /// when v2 handled the refresh (issued, pending, throttled or no frame);
    /// `false` lets `maybe_refresh_trace` fall back to v1 `GetTrace`.
    pub(super) fn maybe_refresh_trace_v2(&mut self) -> bool {
        if self.debugger_v2.trace_v2_supported == Some(false) {
            return false;
        }
        let Some(subscription) = self.live_debugger.subscription else {
            return true;
        };
        if self.debugger_v2.trace_v2_pending.is_some()
            || self.debugger_v2.trace_v2_pages_in_refresh > 0
        {
            return true;
        }
        let Some(frame) = self.frames.current_frame.clone() else {
            return true;
        };
        let snapshot = SnapshotRefV1 {
            world_epoch: frame.world_epoch,
            branch_id: frame.branch_id,
            tick: frame.tick,
            revision: frame.revision,
            snapshot_token: None,
        };
        let key = TraceQueryKey::from_snapshot(&snapshot, subscription.subscription_id);
        let running = frame.summary.state == SimState::Running;
        if !self.debugger_v2.trace_v2_should_request(&key, running) {
            return true;
        }
        self.request_trace_v2_page_for_key(&key, None, false)
    }

    pub(super) fn handle_trace_v2_reply(&mut self, reply: V2Reply) {
        let current = self.trace_current_context();
        let outcome = self.debugger_v2.apply_trace_v2_reply(
            reply.request_id,
            reply.result,
            current.as_ref(),
            DEBUGGER_V2_MAX_TRACE_PAGES_PER_REFRESH,
        );
        match outcome {
            TraceV2ReplyOutcome::Applied {
                next_cursor,
                continue_pages,
            } => {
                if continue_pages
                    && let Some(cursor) = next_cursor
                    && let Some(key) = self.debugger_v2.trace_v2_last_key
                {
                    if !self.request_trace_v2_page_for_key(&key, Some(cursor), true)
                        && self.debugger_v2.trace_v2_supported == Some(false)
                        && self.live_debugger.subscription.is_some()
                    {
                        self.request_trace_page(None);
                    }
                } else if self.genome_view.genome.is_none()
                    && let Some(cell_id) = self.selected_cell_id()
                    && let Some(genome) = self
                        .debugger_v2
                        .trace_v2_entries
                        .iter()
                        .find(|entry| entry.cell_id == cell_id)
                        .map(|entry| entry.genome.clone())
                {
                    self.request_genome_view(&genome);
                }
                self.poll_requested = true;
            }
            TraceV2ReplyOutcome::Unsupported(_) => {
                if self.live_debugger.subscription.is_some() {
                    self.request_trace_page(None);
                }
                self.poll_requested = true;
            }
            TraceV2ReplyOutcome::StaleDropped
            | TraceV2ReplyOutcome::Error(_)
            | TraceV2ReplyOutcome::LateIgnored => {
                self.poll_requested = true;
            }
        }
    }

    // ----------------------------------------------------------------------
    // Inspector summaries and sections (VM / Regulation / Energy)
    // ----------------------------------------------------------------------

    pub(super) fn inspector_summary_vm(&self, lang: Language) -> String {
        let Some(cell_id) = self.selected_cell_id() else {
            return tr(lang, "inspector.summary.vm_unavailable");
        };
        if let Some(view) = self.debugger_v2.vm_for_cell(cell_id) {
            tr_fmt(
                lang,
                "inspector.summary.vm",
                &[
                    &view.vm_tick.to_string(),
                    &view.ip.to_string(),
                    &view.faults.to_string(),
                ],
            )
        } else if self.debugger_v2.vm_pending.is_some() {
            tr(lang, "inspector.summary.vm_pending")
        } else {
            tr(lang, "inspector.summary.vm_unavailable")
        }
    }

    pub(super) fn inspector_summary_regulation(&self, lang: Language) -> String {
        let Some(cell_id) = self.selected_cell_id() else {
            return tr(lang, "inspector.summary.regulation_unavailable");
        };
        if let Some(view) = self.debugger_v2.vm_for_cell(cell_id) {
            let active = view
                .active_gene
                .map(|gene| format!("G{gene}"))
                .unwrap_or_else(|| tr(lang, "debugger.v2.none"));
            tr_fmt(
                lang,
                "inspector.summary.regulation",
                &[&view.gene_count.to_string(), &active],
            )
        } else {
            tr(lang, "inspector.summary.regulation_unavailable")
        }
    }

    pub(super) fn inspector_summary_energy(&self, lang: Language) -> String {
        let Some(cell_id) = self.selected_cell_id() else {
            return tr(lang, "inspector.summary.energy_unavailable");
        };
        if let Some(view) = self.debugger_v2.vm_for_cell(cell_id) {
            tr_fmt(
                lang,
                "inspector.summary.energy",
                &[&view.fuel_q16_16.to_string()],
            )
        } else {
            tr(lang, "inspector.summary.energy_unavailable")
        }
    }

    pub(super) fn inspector_vm_section(&self, hud: &Hud, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let mut body = div().flex().flex_col().gap_2();
        let unavailable = tr(lang, "inspector.unavailable_short");
        if let Some(cell_id) = self.selected_cell_id() {
            if self.debugger_v2.vm_pending.is_some() {
                body = body.child(Self::metric_row(
                    tr(lang, "debugger.v2.query"),
                    tr(lang, "debugger.v2.pending"),
                ));
            }
            if let Some(error) = &self.debugger_v2.vm_last_error {
                body = body.child(
                    div()
                        .text_xs()
                        .text_color(rgb(AMBER))
                        .child(format!("◇ {error}")),
                );
            }
            if let Some(view) = self.debugger_v2.vm_for_cell(cell_id) {
                body = body.child(Self::metric_row(
                    tr(lang, "debugger.v2.snapshot"),
                    tr_fmt(
                        lang,
                        "debugger.v2.snapshot_line",
                        &[
                            &view.cell_id.to_string(),
                            &view.snapshot.tick.to_string(),
                            &view.snapshot.revision.to_string(),
                            &view.snapshot.world_epoch.to_string(),
                        ],
                    ),
                ));
                body = body
                    .child(Self::metric_row(
                        tr(lang, "debugger.v2.sim_tick"),
                        view.snapshot.tick.to_string(),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "debugger.v2.vm_tick"),
                        view.vm_tick.to_string(),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "debugger.v2.ip"),
                        format!("{} · 0x{:08X}", view.ip, view.ip),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "debugger.v2.active_gene"),
                        view.active_gene
                            .map(|gene| format!("G{gene}"))
                            .unwrap_or_else(|| tr(lang, "debugger.v2.none")),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "debugger.v2.flags"),
                        format_flags(view.flags),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "debugger.v2.halted"),
                        tr(
                            lang,
                            if view.halted {
                                "debugger.v2.yes"
                            } else {
                                "debugger.v2.no"
                            },
                        ),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "debugger.v2.stop_reason"),
                        view.stop_reason
                            .map(|reason| stop_reason_label(reason).to_owned())
                            .unwrap_or_else(|| tr(lang, "debugger.v2.stop_reason_unavailable")),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "debugger.v2.faults"),
                        view.faults.to_string(),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "debugger.v2.last_fault"),
                        match view.last_fault {
                            Some(fault) => fault_label(fault).to_owned(),
                            None if view.faults == 0 => tr(lang, "debugger.v2.none"),
                            None => tr(lang, "debugger.v2.last_fault_unavailable"),
                        },
                    ))
                    .child(Self::metric_row(
                        tr(lang, "debugger.v2.fuel"),
                        format_fuel(view.fuel_q16_16),
                    ));
                if self.debugger_v2.vm_stale_dropped > 0 {
                    body = body.child(div().text_xs().text_color(rgb(MUTED)).child(tr_fmt(
                        lang,
                        "debugger.v2.stale_dropped",
                        &[&self.debugger_v2.vm_stale_dropped.to_string()],
                    )));
                }

                body = body.child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "debugger.v2.registers")),
                );
                if view.registers.len()
                    == vitagene_protocol::sim_v2_queries::SIM_V2_QUERY_REGISTER_COUNT
                {
                    for (index, value) in view.registers.iter().enumerate() {
                        body = body.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT))
                                .child(format!("R{index}: {}", format_register_value(*value))),
                        );
                    }
                } else {
                    body = body.child(Self::metric_row(
                        tr(lang, "debugger.v2.registers"),
                        tr(lang, "debugger.v2.registers_unavailable"),
                    ));
                }

                body = body.child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "debugger.v2.memory")),
                );
                if let (Some(words), Some(hex)) = (
                    memory_word_rows(&view.memory),
                    memory_hex_rows(&view.memory),
                ) {
                    for row in words {
                        body = body.child(div().text_xs().text_color(rgb(TEXT)).child(row));
                    }
                    for row in hex {
                        body = body.child(div().text_xs().text_color(rgb(MUTED)).child(row));
                    }
                } else {
                    body = body.child(Self::metric_row(
                        tr(lang, "debugger.v2.memory"),
                        tr(lang, "debugger.v2.memory_unavailable"),
                    ));
                }
            } else if self.debugger_v2.vm_pending.is_none() {
                body = body.child(Self::metric_row(tr(lang, "debugger.v2.query"), unavailable));
            }
        } else {
            body = body.child(Self::metric_row(
                tr(lang, "debugger.v2.query"),
                tr(lang, "inspector.unavailable_short"),
            ));
        }
        let summary = self.inspector_section_summary(hud, InspectorSection::Vm);
        self.inspector_section_with_body(InspectorSection::Vm, summary, body, cx)
    }

    pub(super) fn inspector_regulation_section(&self, hud: &Hud, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let mut body = div().flex().flex_col().gap_2();
        if let Some(cell_id) = self.selected_cell_id()
            && let Some(view) = self.debugger_v2.vm_for_cell(cell_id)
        {
            body = body.child(Self::metric_row(
                tr(lang, "debugger.v2.active_gene"),
                view.active_gene
                    .map(|gene| format!("G{gene}"))
                    .unwrap_or_else(|| tr(lang, "debugger.v2.none")),
            ));
            let bits = epigenome_bits(&view.epigenome, view.gene_count);
            if let Some(bits) = &bits {
                let active = bits.iter().filter(|active| **active).count();
                let silenced = bits.len().saturating_sub(active);
                let mask_hex = view
                    .epigenome
                    .iter()
                    .map(|byte| format!("{byte:02X}"))
                    .collect::<Vec<_>>()
                    .join(" ");
                body = body.child(Self::metric_row(
                    tr(lang, "debugger.v2.epigenome"),
                    format!(
                        "{} {} · {} {} · 0x{}",
                        active,
                        tr(lang, "debugger.v2.active_epi"),
                        silenced,
                        tr(lang, "debugger.v2.silenced_epi"),
                        if mask_hex.is_empty() {
                            "—".to_owned()
                        } else {
                            mask_hex
                        }
                    ),
                ));
            } else {
                body = body.child(Self::metric_row(
                    tr(lang, "debugger.v2.epigenome"),
                    tr(lang, "debugger.v2.epigenome_unavailable"),
                ));
            }
            let genes = usize::from(view.gene_count);
            if view.gene_states.len() != genes || view.promoter_reasons.len() != genes {
                body = body.child(Self::metric_row(
                    tr(lang, "debugger.v2.gene_states"),
                    tr(lang, "debugger.v2.gene_states_unavailable"),
                ));
            } else if genes == 0 {
                body = body.child(Self::metric_row(
                    tr(lang, "debugger.v2.gene_states"),
                    tr(lang, "debugger.v2.none"),
                ));
            } else {
                body = body.child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "debugger.v2.gene_states")),
                );
                for index in 0..genes.min(MAX_GENE_STATE_ROWS_SHOWN) {
                    let state = view.gene_states[index];
                    let reason = view.promoter_reasons[index];
                    let reason_text = promoter_reason_label(reason);
                    let epi_text = bits
                        .as_ref()
                        .and_then(|bits| bits.get(index))
                        .map(|active| {
                            tr(
                                lang,
                                if *active {
                                    "debugger.v2.active_epi"
                                } else {
                                    "debugger.v2.silenced_epi"
                                },
                            )
                        })
                        .unwrap_or_else(|| tr(lang, "debugger.v2.gene_epi_unavailable"));
                    let row = tr_fmt(
                        lang,
                        "debugger.v2.gene_row",
                        &[
                            &index.to_string(),
                            gene_state_glyph(state),
                            state.name(),
                            reason_text,
                            &epi_text,
                        ],
                    );
                    let active_marker = if view.active_gene == Some(index as u16) {
                        "▶ "
                    } else {
                        ""
                    };
                    body = body.child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .child(format!("{active_marker}{row}")),
                    );
                }
                if genes > MAX_GENE_STATE_ROWS_SHOWN {
                    body = body.child(div().text_xs().text_color(rgb(MUTED)).child(tr_fmt(
                        lang,
                        "debugger.v2.showing_genes",
                        &[&MAX_GENE_STATE_ROWS_SHOWN.to_string(), &genes.to_string()],
                    )));
                }
            }
            if !vm_fields_consistent(view) {
                body = body.child(
                    div()
                        .text_xs()
                        .text_color(rgb(AMBER))
                        .child(tr(lang, "debugger.v2.fields_inconsistent")),
                );
            }
        } else {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "debugger.v2.regulation_unavailable")),
            );
        }
        let summary = self.inspector_section_summary(hud, InspectorSection::Regulation);
        self.inspector_section_with_body(InspectorSection::Regulation, summary, body, cx)
    }

    pub(super) fn inspector_energy_section(&self, hud: &Hud, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let mut body = div().flex().flex_col().gap_2();
        let selected = self.selected_cell_id();
        let fuel_text = selected
            .and_then(|cell_id| self.debugger_v2.vm_for_cell(cell_id))
            .map(|view| format_fuel(view.fuel_q16_16))
            .unwrap_or_else(|| tr(lang, "inspector.unavailable_short"));
        body = body.child(Self::metric_row(
            tr(lang, "debugger.v2.energy_fuel"),
            fuel_text,
        ));
        let energy_summary = selected.and_then(|cell_id| {
            if self.debugger_v2.trace_v2_supported == Some(false) {
                trace_energy_summary_v1(&self.live_debugger.entries, cell_id)
            } else {
                trace_energy_summary_v2(&self.debugger_v2.trace_v2_entries, cell_id)
            }
        });
        let trace_text = match energy_summary {
            Some(summary) => tr_fmt(
                lang,
                "debugger.v2.energy_trace_sample",
                &[
                    &summary.samples.to_string(),
                    &format_energy_q16(summary.latest_before_q16_16),
                    &format_energy_q16(summary.latest_after_q16_16),
                    &format_energy_q16(summary.delta_q16_16),
                ],
            ),
            None => tr(lang, "debugger.v2.energy_trace_unavailable"),
        };
        body = body
            .child(Self::metric_row(
                tr(lang, "debugger.v2.energy_trace"),
                trace_text,
            ))
            .child(Self::metric_row(
                tr(lang, "debugger.v2.energy_ledger"),
                tr(lang, "debugger.v2.energy_ledger_unavailable"),
            ))
            .child(
                div()
                    .text_xs()
                    .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "debugger.v2.energy_ledger_unavailable")),
            );
        let summary = self.inspector_section_summary(hud, InspectorSection::Energy);
        self.inspector_section_with_body(InspectorSection::Energy, summary, body, cx)
    }

    /// Extra status/fallback rows rendered inside the Live Debugger section.
    pub(super) fn inspector_live_debugger_v2_rows(&self, lang: Language) -> Div {
        let mut out = div().flex().flex_col().gap_1();
        if let Some(reason) = &self.debugger_v2.trace_v2_fallback_reason {
            out = out.child(div().text_xs().text_color(rgb(AMBER)).child(tr_fmt(
                lang,
                "debugger.v2.trace_fallback",
                &[reason],
            )));
        } else if self.debugger_v2.trace_v2_supported == Some(true)
            || !self.debugger_v2.trace_v2_entries.is_empty()
        {
            let capacity = self
                .debugger_v2
                .trace_v2_capacity
                .map(|value| value.to_string())
                .unwrap_or_else(|| tr(lang, "inspector.unavailable_short"));
            let dropped = self
                .debugger_v2
                .trace_v2_dropped_count
                .map(|value| value.to_string())
                .unwrap_or_else(|| "—".to_owned());
            out = out.child(Self::metric_row(
                "TraceV2",
                tr_fmt(
                    lang,
                    "debugger.v2.trace_status",
                    &[
                        &capacity,
                        &dropped,
                        &self.debugger_v2.trace_v2_entries.len().to_string(),
                    ],
                ),
            ));
        }
        if self.debugger_v2.trace_v2_pending.is_some() {
            out = out.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "debugger.v2.trace_pending")),
            );
        }
        if self.debugger_v2.trace_v2_stale_dropped > 0 {
            out = out.child(div().text_xs().text_color(rgb(MUTED)).child(tr_fmt(
                lang,
                "debugger.v2.trace_stale_dropped",
                &[&self.debugger_v2.trace_v2_stale_dropped.to_string()],
            )));
        }
        if let Some(error) = &self.debugger_v2.trace_v2_last_error {
            out = out.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!("◇ {error}")),
            );
        }
        out.child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(format!("◇ {}", tr(lang, "debugger.v2.sensors_unavailable"))),
        )
        .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
            "◇ {}",
            tr(lang, "debugger.v2.action_resolution_unavailable")
        )))
    }

    /// Renders the active TraceV2 entries (full v2 fields) for the debugger.
    pub(super) fn debugger_v2_entries_view(&self, lang: Language) -> Div {
        if self.debugger_v2.trace_v2_entries.is_empty() {
            return div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "debugger.entries_empty"));
        }
        let rows = self
            .debugger_v2
            .trace_v2_entries
            .iter()
            .take(MAX_TRACE_ENTRIES_SHOWN)
            .map(|entry| {
                div()
                    .text_xs()
                    .text_color(rgb(TEXT))
                    .child(format_trace_v2_entry(entry))
            })
            .collect::<Vec<_>>();
        let mut list = div().flex().flex_col().gap_1().children(rows);
        if self.debugger_v2.trace_v2_entries.len() > MAX_TRACE_ENTRIES_SHOWN {
            list = list.child(
                div().text_xs().text_color(rgb(MUTED)).child(
                    tr(lang, "debugger.showing_entries")
                        .replacen("{}", &MAX_TRACE_ENTRIES_SHOWN.to_string(), 1)
                        .replacen(
                            "{}",
                            &self.debugger_v2.trace_v2_entries.len().to_string(),
                            1,
                        ),
                ),
            );
        }
        list
    }
}

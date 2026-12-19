#[allow(unused_imports)]
use super::*;

impl DesktopRuntime {
    pub(crate) fn genome_lab_sandbox_tab(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let sandbox = self.genome_lab.sandbox_state();
        let mut body = div().flex().flex_col().min_w(px(0.0)).gap_2();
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
                Self::lab_compact_button(id, label, active, CYAN, cx, move |this, _w, cx| {
                    this.genome_lab.set_sandbox_fixture(fixture);
                    cx.notify();
                })
            })
            .collect::<Vec<_>>();
        let config = sandbox.options.config();
        let config_text = tr_fmt(
            lang,
            "lab.sandbox.config",
            &[
                &format_raw_energy(config.initial_fuel_raw),
                &config.initial_fuel_raw.to_string(),
                &config.max_steps.to_string(),
                &config.vm_config.instructions_per_tick.to_string(),
                &config.vm_config.trace_capacity.to_string(),
                &config
                    .fault_limit
                    .map(|limit| limit.to_string())
                    .unwrap_or_else(|| "—".to_string()),
            ],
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
                        .child(Self::lab_compact_button(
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
                        .child(Self::lab_compact_button(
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
                        .child(Self::lab_compact_button(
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
                .map(|reason| reason.name().to_string())
                .unwrap_or_else(|| tr(lang, "lab.sandbox.stopped"));
            ("■", AMBER, tr_fmt(lang, "lab.sandbox_stopped", &[&reason]))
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
                .child(div().text_xs().text_color(rgb(MUTED)).child(tr_fmt(
                    lang,
                    "lab.sandbox.unavailable_line",
                    &[
                        &tr(lang, "lab.sandbox_unavailable"),
                        snapshot.unavailable.world_state.reason,
                        snapshot.unavailable.action_resolution.reason,
                        snapshot.unavailable.live_sensors.reason,
                    ],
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
                            .map(|kind| {
                                tr_fmt(lang, "lab.sandbox.fault_line", &[kind.name()])
                            })
                            .unwrap_or_default(),
                        event.fuel_delta,
                        event
                            .reg_write
                            .map(|(reg, value)| format!("R{reg}={value}"))
                            .unwrap_or_default()
                    )));
            }
            if snapshot.trace.len() > MAX_LAB_TRACE_ROWS {
                trace = trace.child(div().text_xs().text_color(rgb(MUTED)).child(tr_fmt(
                    lang,
                    "lab.sandbox_trace_showing",
                    &[
                        &MAX_LAB_TRACE_ROWS.to_string(),
                        &snapshot.trace.len().to_string(),
                    ],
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
}

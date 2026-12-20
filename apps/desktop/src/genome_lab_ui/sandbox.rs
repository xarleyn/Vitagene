//! Isolated GeneVM debugger. The only execution data are the current
//! sandbox snapshot and its matching last step.

use super::*;
use vitagene_genevm::{FaultKind, NO_GENE};
use vitagene_genome_editor::SourceSpan;
use vitagene_genome_lab::{SandboxSnapshot, SandboxStep, SandboxStopReason};
use vitagene_ui_editor::{EditorTheme, ExplorerModel};

#[cfg(test)]
#[path = "../../tests/unit/genome_sandbox_inspector_tests.rs"]
mod sandbox_inspector_tests;

/// Space for a register name, a write marker and a signed 32-bit integer.
const CELL_MIN_WIDTH_PX: f32 = 126.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Executed {
    gene: u16,
    ip: u32,
    word: u32,
    opcode: Option<Opcode>,
    reg_write: Option<(u8, i32)>,
    fault: bool,
    fault_kind: Option<FaultKind>,
    delta: i32,
    from_trace: bool,
}

impl Executed {
    fn latest(snapshot: &SandboxSnapshot, step: Option<&SandboxStep>) -> Option<Self> {
        let executed = if let Some(step) = step {
            let result = &step.outcome;
            // A failed attempt to start an instruction is not an execution.
            // Never substitute the previous trace event for that attempt.
            if !result.executed || step.steps_taken != snapshot.steps_taken {
                return None;
            }
            Self {
                gene: result.gene,
                ip: result.ip,
                word: result.word?,
                opcode: result.opcode,
                reg_write: result.reg_write,
                fault: result.fault,
                fault_kind: snapshot.state.last_fault.filter(|_| result.fault),
                delta: result.fuel_delta,
                from_trace: false,
            }
        } else {
            let event = snapshot.trace.last()?;
            Self {
                gene: event.gene,
                ip: event.ip,
                word: event.word,
                opcode: event.opcode,
                reg_write: event.reg_write,
                fault: event.fault,
                fault_kind: event.fault_kind,
                delta: event.fuel_delta,
                from_trace: true,
            }
        };
        (executed.gene != NO_GENE).then_some(executed)
    }

    fn source_span(self, model: &ExplorerModel, source: &str) -> Option<SourceSpan> {
        let document = model.explorer();
        if document.source() != source {
            return None;
        }
        let gene = usize::from(self.gene);
        let ip = self.ip as usize;
        let instruction = document.genome()?.genes.get(gene)?.instructions.get(ip)?;
        if instruction.word() != self.word {
            return None;
        }
        document.source_map().source_span_for_word(gene, ip)
    }

    fn mnemonic(self) -> &'static str {
        self.opcode.map(|op| op.mnemonic()).unwrap_or("RAW")
    }
}

fn stop_key(reason: SandboxStopReason) -> &'static str {
    match reason {
        SandboxStopReason::Halted => "lab.sandbox.halted",
        SandboxStopReason::BudgetExhausted => "lab.sandbox.budget",
        SandboxStopReason::OutOfFuel => "lab.sandbox.empty_fuel",
        SandboxStopReason::NoActiveGenes => "lab.sandbox.no_genes",
        SandboxStopReason::FaultLimitReached => "lab.sandbox.fault_limit",
        SandboxStopReason::StepLimitReached => "lab.sandbox.step_limit",
        SandboxStopReason::Breakpoint => "lab.sandbox.breakpoint",
    }
}

fn fault_label(lang: Language, fault: bool, kind: Option<FaultKind>) -> String {
    let key = match (fault, kind) {
        (false, _) => "lab.sandbox.no_fault",
        (true, None) => "lab.sandbox.fault_fallback",
        (true, Some(FaultKind::DivisionByZero)) => "lab.sandbox.div_zero",
        (true, Some(FaultKind::UnknownOpcode)) => "lab.sandbox.unknown_opcode",
        (true, Some(FaultKind::InvalidAddress)) => "lab.sandbox.bad_address",
        (true, Some(FaultKind::InvalidJump)) => "lab.sandbox.bad_jump",
        (true, Some(FaultKind::InvalidOperand)) => "lab.sandbox.bad_operand",
    };
    tr(lang, key)
}

fn status_label(lang: Language, snapshot: &SandboxSnapshot) -> String {
    let status = snapshot.stop_reason.map_or_else(
        || tr(lang, "lab.sandbox.ready"),
        |reason| format!("■ {}", tr(lang, stop_key(reason))),
    );
    format!("{status} · {}/{}", snapshot.steps_taken, snapshot.max_steps)
}

fn memory_words(memory: &[u8]) -> impl Iterator<Item = String> + '_ {
    memory
        .as_chunks::<{ size_of::<u32>() }>()
        .0
        .iter()
        .map(|bytes| format!("0x{:08X}", u32::from_le_bytes(*bytes)))
}

fn data_grid(
    prefix: &'static str,
    values: impl Iterator<Item = String>,
    written: Option<usize>,
) -> Div {
    let mut grid = div()
        .flex()
        .flex_wrap()
        .gap_1()
        .w_full()
        .font_family(EditorTheme::default().font_family)
        .text_xs();
    for (index, value) in values.enumerate() {
        let changed = written == Some(index);
        let color = if changed { AMBER } else { CYAN };
        let marker = if changed { "▶" } else { "" };
        let address = format!("{prefix}{index}");
        let selector = format!("lab-sbx-{address}");
        grid = grid.child(
            div()
                .id((prefix, index))
                .accessibility_id(selector.clone())
                .debug_selector(move || selector.clone())
                .role(gpui::Role::Label)
                .aria_label(format!("{address} = {value}"))
                .flex()
                .flex_1()
                .min_w(scaled_rem(CELL_MIN_WIDTH_PX))
                .justify_between()
                .items_center()
                .px_1()
                .rounded_sm()
                .bg(rgb(PANEL))
                .child(
                    div()
                        .text_color(rgb(color))
                        .child(format!("{marker}{address}")),
                )
                .child(
                    div()
                        .text_color(rgb(if changed { AMBER } else { TEXT }))
                        .child(value),
                ),
        );
    }
    grid
}

fn detail(label: String, value: String, color: u32) -> Div {
    div()
        .flex()
        .flex_wrap()
        .justify_between()
        .gap_1()
        .text_xs()
        .child(div().text_color(rgb(MUTED)).child(label))
        .child(div().text_color(rgb(color)).child(value))
}

fn region(id: &'static str, title: String) -> Stateful<Div> {
    DesktopRuntime::lab_section(title.clone(), CYAN)
        .id(id)
        .debug_selector(move || id.into())
        .role(gpui::Role::Region)
        .aria_label(title)
        .flex_none()
        .min_w(px(0.0))
}

impl DesktopRuntime {
    fn lab_sandbox_snapshot(&self) -> Option<&SandboxSnapshot> {
        if self.genome_lab.tab() != GenomeLabTab::Sandbox || !self.genome_lab.sandbox_is_current() {
            return None;
        }
        let snapshot = self.genome_lab.sandbox_state().last_snapshot.as_ref()?;
        (self.genome_lab.compiled()?.digest == snapshot.digest).then_some(snapshot)
    }

    fn lab_sandbox_execution(&self) -> Option<Executed> {
        Executed::latest(
            self.lab_sandbox_snapshot()?,
            self.genome_lab.sandbox_state().last_step.as_ref(),
        )
    }

    pub(crate) fn lab_sandbox_active_gene(&self) -> Option<u16> {
        self.lab_sandbox_execution().map(|execution| execution.gene)
    }

    pub(super) fn sync_lab_sandbox_viewport(&self, cx: &mut Context<Self>) {
        let source = self.genome_lab.edit_buffer();
        let span = self.lab_sandbox_execution().and_then(|execution| {
            self.lab_editor
                .explorer_panel
                .read_with(cx, |panel, _| execution.source_span(panel.model(), source))
        });
        self.lab_editor
            .sandbox_viewport
            .update(cx, |vp, cx| vp.show(source, span, cx));
    }

    fn sandbox_line_label(&self, cx: &mut Context<Self>) -> String {
        let lang = self.ui.language;
        self.lab_editor.sandbox_viewport.read_with(cx, |vp, _| {
            let selection = vp.model().selection();
            if selection.is_caret() {
                return tr(lang, "lab.sandbox.unmapped");
            }
            let line = vp
                .model()
                .cst()
                .line_index()
                .line_of_offset(selection.start());
            tr_fmt(lang, "lab.sandbox.line", &[&line.to_string()])
        })
    }

    fn sandbox_controls(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let row = div().flex().flex_wrap().items_center().gap_1().flex_none();
        if self.genome_lab.is_dirty() {
            return row
                .child(Self::lab_compact_button(
                    "lab-sbx-save-draft",
                    tr(lang, "lab.sandbox.commit"),
                    true,
                    CYAN,
                    cx,
                    |this, _, cx| this.genome_lab_save_draft(cx),
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(AMBER))
                        .child(tr(lang, "lab.sandbox.dirty")),
                );
        }
        let snapshot = self.lab_sandbox_snapshot();
        let stopped = snapshot.is_some_and(|snapshot| snapshot.stop_reason.is_some());
        let row = row.child(
            Self::lab_compact_button(
                "lab-sbx-start",
                tr(lang, "lab.sandbox_start"),
                stopped,
                CYAN,
                cx,
                |this, _, cx| {
                    let _ = this.genome_lab.sandbox_start();
                    cx.notify();
                },
            )
            .debug_selector(|| "lab-sbx-start".into()),
        );
        let step_label = if stopped {
            "lab.sandbox.restart_step"
        } else {
            "lab.sandbox_step"
        };
        let run_label = if stopped {
            "lab.sandbox.restart_run"
        } else {
            "lab.sandbox_run"
        };
        let row = row
            .child(
                Self::lab_compact_button(
                    "lab-sbx-step",
                    tr(lang, step_label),
                    false,
                    CYAN,
                    cx,
                    move |this, _, cx| {
                        if stopped {
                            let _ = this.genome_lab.sandbox_reset();
                        }
                        let _ = this.genome_lab.sandbox_step();
                        cx.notify();
                    },
                )
                .debug_selector(|| "lab-sbx-step".into()),
            )
            .child(
                Self::lab_compact_button(
                    "lab-sbx-run",
                    tr(lang, run_label),
                    !stopped,
                    CYAN,
                    cx,
                    move |this, _, cx| {
                        if stopped {
                            let _ = this.genome_lab.sandbox_reset();
                        }
                        let _ = this.genome_lab.sandbox_run(None);
                        cx.notify();
                    },
                )
                .debug_selector(|| "lab-sbx-run".into()),
            );
        if let Some(snapshot) = snapshot {
            row.child(Self::lab_badge(
                status_label(lang, snapshot),
                if stopped { AMBER } else { TEAL },
                !stopped,
            ))
        } else {
            row
        }
    }

    pub(crate) fn genome_lab_sandbox_tab(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        if self.genome_lab.draft().is_none() {
            return Self::lab_section(tr(lang, "lab.sandbox"), CYAN).child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "lab.no_draft")),
            );
        }
        let sandbox = self.genome_lab.sandbox_state();
        let mut body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .gap_1()
            .child(self.sandbox_controls(cx));
        if !self.genome_lab.is_dirty() {
            let mut fixtures = div()
                .flex()
                .flex_wrap()
                .gap_1()
                .items_center()
                .flex_none()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "lab.sandbox.sensors")),
                );
            for fixture in SandboxFixture::ALL {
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
                fixtures = fixtures.child(Self::lab_compact_button(
                    id,
                    label,
                    active,
                    CYAN,
                    cx,
                    move |this, _, cx| {
                        if this.genome_lab.sandbox_state().options.fixture != fixture {
                            this.genome_lab.set_sandbox_fixture(fixture);
                            cx.notify();
                        }
                    },
                ));
            }
            body = body.child(fixtures);
            if let Some(error) = &sandbox.error {
                body = body.child(div().text_xs().text_color(rgb(AMBER)).child(tr_fmt(
                    lang,
                    "lab.sandbox_error",
                    &[error],
                )));
            }
        }
        let mut label = tr(lang, "lab.sandbox.readonly");
        if let Some(execution) = self.lab_sandbox_execution() {
            label.push_str(&format!(
                " · ▶ G{} IP{} {} · {}",
                execution.gene,
                execution.ip,
                execution.mnemonic(),
                self.sandbox_line_label(cx)
            ));
        }
        let mut announcement = label.clone();
        if let Some(snapshot) = self.lab_sandbox_snapshot() {
            announcement.push_str(&format!(" · {}", status_label(lang, snapshot)));
        }
        let status = a11y_ui::with_a11y_extra(
            div()
                .id("lab-sbx-status")
                .accessibility_id("lab-sbx-status")
                .role(gpui::Role::Status)
                .aria_label(announcement)
                .text_xs()
                .text_color(rgb(CYAN))
                .child(label.clone()),
            a11y_ui::A11yExtra::live_polite(),
        );
        body.child(status).child(
            div()
                .id("lab-sbx-source")
                .debug_selector(|| "lab-sbx-source".into())
                .role(gpui::Role::Region)
                .aria_label(label)
                .flex_1()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .overflow_hidden()
                .child(self.lab_editor.sandbox_viewport.clone()),
        )
    }

    fn sandbox_step_panel(
        &self,
        snapshot: &SandboxSnapshot,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let lang = self.ui.language;
        let mut panel = region("lab-sbx-inspection", tr(lang, "lab.sandbox.inspection"))
            .child(detail(
                tr(lang, "lab.sandbox.steps"),
                status_label(lang, snapshot),
                if snapshot.stop_reason.is_some() {
                    AMBER
                } else {
                    TEAL
                },
            ))
            .child(detail(
                tr(lang, "lab.sandbox.fuel"),
                format!(
                    "{} E ({})",
                    format_raw_energy(snapshot.fuel_raw),
                    snapshot.fuel_raw
                ),
                TEXT,
            ))
            .child(detail(
                tr(lang, "lab.sandbox.faults"),
                snapshot.state.faults.to_string(),
                TEXT,
            ));
        let Some(execution) = self.lab_sandbox_execution() else {
            if let Some(step) = &self.genome_lab.sandbox_state().last_step
                && !step.outcome.executed
                && step.steps_taken == snapshot.steps_taken
            {
                panel = panel.child(detail(
                    tr(lang, "lab.sandbox.step_delta"),
                    step.outcome.fuel_delta.to_string(),
                    TEXT,
                ));
            }
            return panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.sandbox.no_instruction")),
            );
        };
        let name = self
            .genome_lab
            .compiled()
            .and_then(|compiled| compiled.genome.genes.get(usize::from(execution.gene)))
            .map_or("—", |gene| gene.name.as_str());
        let delta_key = if execution.from_trace {
            "lab.sandbox.op_delta"
        } else {
            "lab.sandbox.step_delta"
        };
        panel
            .child(detail(
                tr(lang, "lab.sandbox.gene"),
                format!("G{} · {name}", execution.gene),
                CYAN,
            ))
            .child(detail(
                self.sandbox_line_label(cx),
                format!("IP{} · {}", execution.ip, execution.mnemonic()),
                CYAN,
            ))
            .child(detail(
                tr(lang, "lab.sandbox.word"),
                format!("0x{:08X}", execution.word),
                TEXT,
            ))
            .child(detail(
                tr(lang, "lab.sandbox.fault"),
                fault_label(lang, execution.fault, execution.fault_kind),
                if execution.fault { AMBER } else { TEXT },
            ))
            .child(detail(
                tr(lang, delta_key),
                execution.delta.to_string(),
                TEXT,
            ))
    }

    pub(super) fn lab_sandbox_inspector(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let sandbox = self.genome_lab.sandbox_state();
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
        let settings = region("lab-sbx-config", tr(lang, "lab.sandbox.settings"))
            .text_xs()
            .text_color(rgb(MUTED))
            .child(div().child(config_text))
            .child(div().child(tr(lang, "lab.sandbox_unavailable")))
            .child(div().child(tr(lang, "lab.sandbox_breakpoints")));
        let body = div()
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .min_w(px(0.0))
            .gap_2();
        let Some(snapshot) = self.lab_sandbox_snapshot() else {
            let key = if self.genome_lab.is_dirty() {
                "lab.sandbox.dirty"
            } else if sandbox.last_snapshot.is_some() {
                "lab.sandbox_stale"
            } else {
                "lab.sandbox_not_started"
            };
            return body
                .child(
                    region("lab-sbx-inspection", tr(lang, "lab.sandbox.inspection"))
                        .child(div().text_xs().text_color(rgb(MUTED)).child(tr(lang, key))),
                )
                .child(settings);
        };
        let write = self
            .lab_sandbox_execution()
            .and_then(|op| op.reg_write.map(|(r, _)| usize::from(r)));
        let flags = snapshot.flags;
        let mut registers = region(
            "lab-sbx-registers",
            tr_fmt(
                lang,
                "lab.sandbox_registers",
                &[&snapshot.registers.len().to_string()],
            ),
        )
        .child(data_grid(
            "R",
            snapshot.registers.iter().map(ToString::to_string),
            write,
        ))
        .child(detail(
            tr(lang, "lab.sandbox.flags"),
            format!(
                "EQ {} · LT {} · GT {}",
                u8::from(flags.eq),
                u8::from(flags.lt),
                u8::from(flags.gt)
            ),
            TEXT,
        ));
        if let Some(index) = write {
            registers = registers.child(div().text_xs().text_color(rgb(AMBER)).child(tr_fmt(
                lang,
                "lab.sandbox.write",
                &[&index.to_string()],
            )));
        }
        let memory = region(
            "lab-sbx-memory",
            tr_fmt(
                lang,
                "lab.sandbox_memory",
                &[&snapshot.memory.len().to_string()],
            ),
        )
        .child(data_grid("M", memory_words(&snapshot.memory), None))
        .child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "lab.sandbox.no_stack")),
        );
        let mut trace = region(
            "lab-sbx-trace",
            tr_fmt(
                lang,
                "lab.sandbox_trace",
                &[
                    &snapshot.trace.len().to_string(),
                    &snapshot.trace_capacity.to_string(),
                    &snapshot.trace_dropped.to_string(),
                ],
            ),
        );
        if snapshot.trace.is_empty() {
            trace = trace.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.sandbox_trace_empty")),
            );
        } else {
            trace = trace.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.sandbox.trace_order")),
            );
            for event in snapshot.trace.iter().rev().take(MAX_LAB_TRACE_ROWS) {
                let write = event
                    .reg_write
                    .map(|(reg, value)| format!(" · R{reg}={value}"))
                    .unwrap_or_default();
                let mut row = div()
                    .flex()
                    .flex_col()
                    .text_xs()
                    .font_family(EditorTheme::default().font_family)
                    .text_color(rgb(if event.fault { AMBER } else { TEXT }))
                    .child(format!(
                        "t{} · G{} IP{} · {}",
                        event.tick,
                        event.gene,
                        event.ip,
                        event.opcode.map(|op| op.mnemonic()).unwrap_or("RAW")
                    ))
                    .child(div().child(format!(
                        "0x{:08X} · Δ{}{write}",
                        event.word, event.fuel_delta
                    )));
                if event.fault {
                    row = row.child(
                        div().child(format!("⚠ {}", fault_label(lang, true, event.fault_kind))),
                    );
                }
                trace = trace.child(row);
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
        let mut actions = region(
            "lab-sbx-actions",
            tr_fmt(
                lang,
                "lab.sandbox_actions",
                &[&snapshot.actions.len().to_string()],
            ),
        )
        .child(detail(
            tr(lang, "lab.sandbox.pending"),
            snapshot.pending_actions.len().to_string(),
            TEXT,
        ));
        for (index, action) in snapshot.actions.iter().enumerate() {
            actions = actions.child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT))
                    .child(format!("{index} · {action:?}")),
            );
        }
        body.child(self.sandbox_step_panel(snapshot, cx))
            .child(registers)
            .child(memory)
            .child(trace)
            .child(actions)
            .child(settings)
    }
}

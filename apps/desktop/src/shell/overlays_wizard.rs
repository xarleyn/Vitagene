#[allow(unused_imports)]
use crate::*;

impl VitageneDesktop {
    pub(crate) fn world_wizard_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let wizard = self.ui.wizard.clone();
        let steps = WizardStep::ALL
            .into_iter()
            .map(|step| {
                let active = wizard.step == step;
                let label = format!(
                    "{} {}",
                    if active { "●" } else { "○" },
                    tr(lang, step.label_key())
                );
                let id = match step {
                    WizardStep::Mode => "wizard-tab-mode",
                    WizardStep::Scenario => "wizard-tab-scenario",
                    WizardStep::WorldConfig => "wizard-tab-config",
                    WizardStep::Review => "wizard-tab-review",
                };
                Self::compact_button(id, label, active, CYAN, cx, move |this, _w, cx| {
                    let _ = this.ui.wizard.goto_step(step);
                    cx.notify();
                })
            })
            .collect::<Vec<_>>();

        let mut body = div().flex().flex_col().gap_2();
        match wizard.step {
            WizardStep::Mode => {
                body = body
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "wizard.mode_help")),
                    )
                    .child(
                        div().flex().flex_col().gap_1().child(
                            div()
                                .text_xs()
                                .text_color(rgb(CYAN))
                                .child(tr(lang, "wizard.mode_help_label")),
                        ),
                    );
                let mode_buttons = GameMode::ALL
                    .into_iter()
                    .map(|mode| {
                        let active = wizard.mode == mode;
                        let label = format!(
                            "{} {}",
                            if active { "●" } else { "○" },
                            mode.canonical_name()
                        );
                        let id = match mode {
                            GameMode::Genesis => "wizard-mode-genesis",
                            GameMode::GodMode => "wizard-mode-god-mode",
                            GameMode::EvolutionLab => "wizard-mode-evolution-lab",
                            GameMode::Survival => "wizard-mode-survival",
                            GameMode::Arena => "wizard-mode-arena",
                            GameMode::DirectedEvolution => "wizard-mode-directed-evolution",
                            GameMode::Ecosystem => "wizard-mode-ecosystem",
                            GameMode::Observer => "wizard-mode-observer",
                            GameMode::Multiverse => "wizard-mode-multiverse",
                        };
                        Self::compact_button(id, label, active, CYAN, cx, move |this, _w, cx| {
                            this.ui.wizard.set_mode(mode);
                            cx.notify();
                        })
                    })
                    .collect::<Vec<_>>();
                let tools = wizard
                    .mode
                    .tools()
                    .into_iter()
                    .map(|tool| {
                        let (glyph, _color) = match tool.availability {
                            game_modes::ToolAvailability::Available => ("✓", TEAL),
                            game_modes::ToolAvailability::Unavailable(_) => ("◇", AMBER),
                        };
                        Self::metric_row(
                            tr(lang, tool.label_key),
                            format!(
                                "{glyph} {}",
                                if tool.availability.is_available() {
                                    tr(lang, "common.available")
                                } else {
                                    tr(lang, "common.unavailable")
                                }
                            ),
                        )
                    })
                    .collect::<Vec<_>>();
                body = body
                    .child(div().flex().flex_wrap().gap_1().children(mode_buttons))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .pt_2()
                            .border_t_1()
                            .border_color(rgb(LINE))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child(format!(
                                        "{} · {}",
                                        wizard.mode.canonical_name(),
                                        wizard.mode.id()
                                    )),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT))
                                    .child(tr(lang, wizard.mode.description_key())),
                            )
                            .child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                                "{}: {}",
                                tr(lang, "wizard.honest_support"),
                                tr(lang, wizard.mode.support_key())
                            ))),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "wizard.tool_availability")),
                    )
                    .child(div().flex().flex_col().children(tools));
            }
            WizardStep::Scenario => {
                body = body
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "wizard.scenario_help")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "wizard.scenario_help_label")),
                    );
                let scenario_buttons = ScenarioId::ALL
                    .into_iter()
                    .map(|scenario| {
                        let active = wizard.scenario == scenario;
                        let label = format!("{} {}", if active { "●" } else { "○" }, scenario.id());
                        let id = match scenario {
                            ScenarioId::GenesisPhototroph => "wizard-scenario-genesis",
                            ScenarioId::DarkStarvation => "wizard-scenario-dark",
                            ScenarioId::S1LightGradient => "wizard-scenario-s1",
                            ScenarioId::S1LightGradientG1 => "wizard-scenario-s1-g1",
                            ScenarioId::S2PatchyNutrients => "wizard-scenario-s2-patchy",
                            ScenarioId::S2UniformControl => "wizard-scenario-s2-uniform",
                            ScenarioId::S3PeriodicStress => "wizard-scenario-s3",
                        };
                        Self::compact_button(id, label, active, CYAN, cx, move |this, _w, cx| {
                            this.ui.wizard.select_scenario(scenario);
                            cx.notify();
                        })
                    })
                    .collect::<Vec<_>>();
                let recommended = wizard.mode.recommended_scenario();
                body = body
                    .child(div().flex().flex_wrap().gap_1().children(scenario_buttons))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .pt_2()
                            .border_t_1()
                            .border_color(rgb(LINE))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child(wizard.scenario.id()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT))
                                    .child(tr(lang, wizard.scenario.description_key())),
                            )
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                "{}: {}",
                                tr(lang, "wizard.recommended"),
                                recommended.id()
                            )))
                            .child(Self::compact_button(
                                "wizard-use-recommended-scenario",
                                format!("{} {}", tr(lang, "wizard.recommended"), recommended.id()),
                                false,
                                CYAN,
                                cx,
                                |this, _w, cx| {
                                    this.ui.wizard.use_recommended_scenario();
                                    cx.notify();
                                },
                            )),
                    );
            }
            WizardStep::WorldConfig => {
                let draft = wizard.draft.clone();
                let errors = wizard.validation();
                let field_rows = [
                    (
                        "wizard-field-seed",
                        "wizard.field.seed",
                        draft.seed.clone(),
                        ConfigField::Seed,
                    ),
                    (
                        "wizard-field-ticks",
                        "wizard.field.ticks",
                        draft.ticks.clone(),
                        ConfigField::Ticks,
                    ),
                    (
                        "wizard-field-cells",
                        "wizard.field.initial_cells",
                        draft.initial_cells.clone(),
                        ConfigField::InitialCells,
                    ),
                    (
                        "wizard-field-width",
                        "wizard.field.width",
                        draft.world_width_cells.clone(),
                        ConfigField::Width,
                    ),
                    (
                        "wizard-field-height",
                        "wizard.field.height",
                        draft.world_height_cells.clone(),
                        ConfigField::Height,
                    ),
                    (
                        "wizard-field-rate",
                        "wizard.field.mutation_rate",
                        draft.mutation_rate_ppm.clone(),
                        ConfigField::MutationRate,
                    ),
                    (
                        "wizard-field-light",
                        "wizard.field.light",
                        draft.light_q16.clone(),
                        ConfigField::Light,
                    ),
                    (
                        "wizard-field-nutrients",
                        "wizard.field.nutrients",
                        draft.nutrients_q16.clone(),
                        ConfigField::Nutrients,
                    ),
                    (
                        "wizard-field-toxins",
                        "wizard.field.toxins",
                        draft.toxins_q16.clone(),
                        ConfigField::Toxins,
                    ),
                    (
                        "wizard-field-temperature",
                        "wizard.field.temperature",
                        draft.temperature_q16.clone(),
                        ConfigField::Temperature,
                    ),
                ]
                .into_iter()
                .map(|(id, label_key, value, field)| {
                    let error = errors
                        .iter()
                        .find(|error| error.field == field)
                        .map(|error| tr(lang, error.error.key()));
                    let active = wizard.active_config_field == Some(field);
                    div()
                        .id(id)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .px_2()
                        .py(scaled_rem(3.0))
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(if active {
                            CYAN
                        } else if error.is_some() {
                            AMBER
                        } else {
                            LINE
                        }))
                        .bg(rgb(if active { 0x0E2635 } else { PANEL_ALT }))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            window.focus(&this.focus_handle, cx);
                            this.ui.wizard.active_config_field = Some(field);
                            cx.notify();
                        }))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(tr(lang, label_key)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .items_end()
                                .child(
                                    div()
                                        .px_2()
                                        .py(scaled_rem(2.0))
                                        .rounded_sm()
                                        .border_1()
                                        .border_color(rgb(if error.is_some() {
                                            AMBER
                                        } else {
                                            LINE
                                        }))
                                        .text_xs()
                                        .text_color(rgb(TEXT))
                                        .child(value),
                                )
                                .children(error.map(|text| {
                                    div()
                                        .text_xs()
                                        .text_color(rgb(AMBER))
                                        .child(format!("⚠ {text}"))
                                })),
                        )
                })
                .collect::<Vec<_>>();
                let differs = !draft.matches_scenario(wizard.scenario);
                body = body
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "wizard.config_help")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "wizard.config_help_label")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "wizard.edit_hint")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(if differs { AMBER } else { TEAL }))
                            .child(tr(
                                lang,
                                if differs {
                                    "wizard.config_differs"
                                } else {
                                    "wizard.config_matches"
                                },
                            )),
                    )
                    .child(Self::compact_button(
                        "wizard-toggle-mutation",
                        format!(
                            "{} {}: {}",
                            if draft.mutation_enabled { "●" } else { "○" },
                            tr(lang, "wizard.field.mutation"),
                            tr(
                                lang,
                                if draft.mutation_enabled {
                                    "common.on"
                                } else {
                                    "common.off"
                                }
                            )
                        ),
                        draft.mutation_enabled,
                        CYAN,
                        cx,
                        |this, _w, cx| {
                            this.ui.wizard.draft.mutation_enabled =
                                !this.ui.wizard.draft.mutation_enabled;
                            cx.notify();
                        },
                    ))
                    .child(div().flex().flex_col().children(field_rows));
                if errors.is_empty() {
                    body = body.child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEAL))
                            .child(format!("✓ {}", tr(lang, "common.available"))),
                    );
                } else {
                    body = body.child(
                        div()
                            .text_xs()
                            .text_color(rgb(AMBER))
                            .child(format!("⚠ {}", tr(lang, "wizard.invalid"))),
                    );
                }
            }
            WizardStep::Review => {
                let intent = self.ui.session_intent.as_ref();
                body = body
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "wizard.review_help")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "wizard.review_help_label")),
                    )
                    .child(Self::metric_row(
                        tr(lang, "wizard.step_mode"),
                        format!("{} ({})", wizard.mode.canonical_name(), wizard.mode.id()),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "wizard.step_scenario"),
                        wizard.scenario.id(),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "wizard.field.seed"),
                        wizard.draft.seed.clone(),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "wizard.field.ticks"),
                        wizard.draft.ticks.clone(),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "wizard.field.initial_cells"),
                        wizard.draft.initial_cells.clone(),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "wizard.field.width"),
                        format!(
                            "{} × {}",
                            wizard.draft.world_width_cells, wizard.draft.world_height_cells
                        ),
                    ))
                    .child(Self::metric_row(
                        tr(lang, "wizard.field.mutation"),
                        tr(
                            lang,
                            if wizard.draft.mutation_enabled {
                                "common.on"
                            } else {
                                "common.off"
                            },
                        ),
                    ))
                    .child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                        "⚠ {}: {}",
                        tr(lang, "wizard.launch_unavailable_title"),
                        tr(lang, "wizard.launch_unavailable_body")
                    )))
                    .child(Self::compact_button(
                        "wizard-apply-intent",
                        tr(lang, "wizard.apply_intent"),
                        false,
                        CYAN,
                        cx,
                        |this, _w, cx| {
                            let result = this.ui.apply_wizard_intent();
                            if let Err(WizardBlock::InvalidConfig(_)) = result {
                                this.ui.wizard.notice = Some(WizardNotice::InvalidConfig);
                            }
                            cx.notify();
                        },
                    ))
                    .child(Self::compact_button_with_hint(
                        "wizard-launch-unavailable",
                        tr(lang, "wizard.launch"),
                        tr(lang, "wizard.launch_unavailable_hint"),
                        false,
                        AMBER,
                        cx,
                        |this, _w, cx| {
                            this.ui.wizard.notice = Some(WizardNotice::InvalidConfig);
                            cx.notify();
                        },
                    ));
                if let Some(saved) = intent {
                    body = body.child(div().text_xs().text_color(rgb(TEAL)).child(format!(
                        "✓ {} · {} · {} · {}",
                        tr(lang, "wizard.saved_intent"),
                        saved.mode.canonical_name(),
                        saved.scenario.id(),
                        if saved.ui_local_only {
                            tr(lang, "wizard.scope.ui_local")
                        } else {
                            tr(lang, "wizard.scope.world")
                        }
                    )));
                }
            }
        }
        if let Some(notice) = wizard.notice {
            let (glyph, text) = match notice {
                WizardNotice::InvalidConfig => ("⚠", tr(lang, "wizard.invalid")),
                WizardNotice::IntentSaved => ("✓", tr(lang, "wizard.saved_intent")),
            };
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(if notice == WizardNotice::InvalidConfig {
                        AMBER
                    } else {
                        TEAL
                    }))
                    .child(format!("{glyph} {text}")),
            );
        }

        let nav = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(Self::compact_button(
                        "wizard-back",
                        tr(lang, "common.back"),
                        false,
                        CYAN,
                        cx,
                        |this, _w, cx| {
                            this.ui.wizard.back();
                            cx.notify();
                        },
                    ))
                    .child(Self::compact_button(
                        "wizard-next",
                        tr(lang, "common.next"),
                        false,
                        CYAN,
                        cx,
                        |this, _w, cx| {
                            let _ = this.ui.wizard.advance();
                            cx.notify();
                        },
                    )),
            )
            .child(Self::compact_button(
                "wizard-close",
                tr(lang, "wizard.close"),
                false,
                AMBER,
                cx,
                |this, _w, cx| this.close_overlay(cx),
            ));

        let card = div()
            .id("wizard-overlay")
            .w(relative(0.82))
            .max_w(px(self.metrics().scaled(1120.0)))
            .max_h(px(self.metrics().scaled(880.0)))
            .flex()
            .flex_col()
            .gap_3()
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
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "wizard.title")),
                    )
                    .child(Self::metric_row(
                        tr(lang, "wizard.current_mode"),
                        format!(
                            "{} · {}",
                            wizard.mode.canonical_name(),
                            wizard.scenario.id()
                        ),
                    )),
            )
            .child(div().flex().flex_wrap().gap_1().children(steps))
            .child(body)
            .child(nav);
        Self::modal_backdrop(cx, card, |this, cx| this.close_overlay(cx))
    }

    pub(crate) fn overlay_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        match self.ui.overlay {
            Overlay::None => None,
            Overlay::CommandPalette => Some(self.command_palette_overlay(cx)),
            Overlay::Settings => Some(self.settings_overlay(cx)),
            Overlay::WorldWizard => Some(self.world_wizard_overlay(cx)),
            Overlay::GenomeLab => Some(self.genome_lab_overlay(cx)),
            Overlay::Checkpoints => Some(self.checkpoints_overlay(cx)),
            Overlay::Interventions => Some(self.interventions_overlay(cx)),
            Overlay::Timeline => Some(self.timeline_overlay(cx)),
            Overlay::WorldBrowser => Some(self.world_browser_overlay(cx)),
            Overlay::AiActivity => Some(self.ai_activity_overlay(cx)),
            Overlay::Help => Some(self.help_overlay(cx)),
        }
    }
}

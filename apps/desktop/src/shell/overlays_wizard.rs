#[allow(unused_imports)]
use crate::*;

impl DesktopRuntime {
    pub(crate) fn world_wizard_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.workshop.visible {
            return self.workshop_overlay(cx);
        }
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
                let capability_facts = self.host_capability_facts();
                let tools = wizard
                    .mode
                    .tools_with(&capability_facts)
                    .into_iter()
                    .map(|tool| {
                        let (glyph, color) = match tool.availability {
                            game_modes::ToolAvailability::Available => ("✓", TEAL),
                            game_modes::ToolAvailability::Unavailable(_) => ("◇", AMBER),
                        };
                        let status = match tool.availability {
                            game_modes::ToolAvailability::Available => tr(lang, "common.available"),
                            game_modes::ToolAvailability::Unavailable(reason) => {
                                format!("{} · {}", tr(lang, "common.unavailable"), tr(lang, reason))
                            }
                        };
                        let _ = color;
                        Self::metric_row(tr(lang, tool.label_key), format!("{glyph} {status}"))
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
                let catalog_scenarios: Vec<ScenarioId> = self
                    .scenario_catalog
                    .entries()
                    .iter()
                    .map(|entry| entry.id)
                    .collect();
                let scenario_buttons = catalog_scenarios
                    .into_iter()
                    .map(|scenario| {
                        let active = wizard.scenario == scenario;
                        let available = self
                            .scenario_catalog
                            .entry(scenario)
                            .is_some_and(|entry| entry.is_available());
                        let glyph = if !available {
                            "◇"
                        } else if active {
                            "●"
                        } else {
                            "○"
                        };
                        let title = match scenario {
                            ScenarioId::OpenLagoon => tr(lang, "scenario.open_lagoon.title"),
                            ScenarioId::TidalArchipelago => {
                                tr(lang, "scenario.tidal_archipelago.title")
                            }
                            ScenarioId::LivingStraits => tr(lang, "scenario.living_straits.title"),
                            ScenarioId::ReefContact => tr(lang, "scenario.reef_contact.title"),
                            ScenarioId::ToxinBloom => tr(lang, "scenario.toxin_bloom.title"),
                            ScenarioId::GuardedLagoon => tr(lang, "scenario.guarded_lagoon.title"),
                            ScenarioId::FilterBay => tr(lang, "scenario.filter_bay.title"),
                            ScenarioId::FilterGarden => tr(lang, "scenario.filter_garden.title"),
                            ScenarioId::SunlitRefuge => tr(lang, "scenario.sunlit_refuge.title"),
                            ScenarioId::SolarCorona => tr(lang, "scenario.solar_corona.title"),
                            ScenarioId::LivingCorona => tr(lang, "scenario.living_corona.title"),
                            ScenarioId::MendingCorona => tr(lang, "scenario.mending_corona.title"),
                            ScenarioId::PulseCorona => tr(lang, "scenario.pulse_corona.title"),
                            ScenarioId::BreathingLagoon => {
                                tr(lang, "scenario.breathing_lagoon.title")
                            }
                            ScenarioId::DesktopLiving => tr(lang, "scenario.desktop_living.title"),
                            _ => scenario.id().to_owned(),
                        };
                        let label = format!("{glyph} {title}");
                        let id = match scenario {
                            ScenarioId::GenesisPhototroph => "wizard-scenario-genesis",
                            ScenarioId::DarkStarvation => "wizard-scenario-dark",
                            ScenarioId::S1LightGradient => "wizard-scenario-s1",
                            ScenarioId::S1LightGradientG1 => "wizard-scenario-s1-g1",
                            ScenarioId::S2PatchyNutrients => "wizard-scenario-s2-patchy",
                            ScenarioId::S2UniformControl => "wizard-scenario-s2-uniform",
                            ScenarioId::S3PeriodicStress => "wizard-scenario-s3",
                            ScenarioId::S4PredationDetritus => "wizard-scenario-s4",
                            ScenarioId::S5ParasitismTransfer => "wizard-scenario-s5",
                            ScenarioId::S6MutualismCrossfeeding => "wizard-scenario-s6",
                            ScenarioId::S7ToxinInhibition => "wizard-scenario-s7",
                            ScenarioId::S8SeasonalClosedCycle => "wizard-scenario-s8",
                            ScenarioId::S9FamilyPredation => "wizard-scenario-s9",
                            ScenarioId::S10SwarmCohesion => "wizard-scenario-s10",
                            ScenarioId::S11GreenBeard => "wizard-scenario-s11",
                            ScenarioId::DesktopLiving => "wizard-scenario-desktop-living",
                            ScenarioId::OpenLagoon => "wizard-scenario-open-lagoon",
                            ScenarioId::TidalArchipelago => "wizard-scenario-tidal-archipelago",
                            ScenarioId::LivingStraits => "wizard-scenario-living-straits",
                            ScenarioId::ReefContact => "wizard-scenario-reef-contact",
                            ScenarioId::ToxinBloom => "wizard-scenario-toxin-bloom",
                            ScenarioId::GuardedLagoon => "wizard-scenario-guarded-lagoon",
                            ScenarioId::FilterBay => "wizard-scenario-filter-bay",
                            ScenarioId::FilterGarden => "wizard-scenario-filter-garden",
                            ScenarioId::SunlitRefuge => "wizard-scenario-sunlit-refuge",
                            ScenarioId::BreathingLagoon => "wizard-scenario-breathing-lagoon",
                            ScenarioId::SolarCorona => "wizard-scenario-solar-corona",
                            ScenarioId::LivingCorona => "wizard-scenario-living-corona",
                            ScenarioId::MendingCorona => "wizard-scenario-mending-corona",
                            ScenarioId::PulseCorona => "wizard-scenario-pulse-corona",
                        };
                        Self::compact_button(id, label, active, CYAN, cx, move |this, _w, cx| {
                            this.select_wizard_scenario(scenario, cx);
                        })
                    })
                    .collect::<Vec<_>>();
                let recommended = wizard.mode.recommended_scenario();
                let selected_entry = self.scenario_catalog.entry(wizard.scenario).cloned();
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
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(
                                        if selected_entry
                                            .as_ref()
                                            .is_some_and(|entry| entry.is_available())
                                        {
                                            TEAL
                                        } else {
                                            AMBER
                                        },
                                    ))
                                    .child(match &selected_entry {
                                        Some(entry) if entry.is_available() => format!(
                                            "✓ {}: {}",
                                            tr(lang, "wizard.scenario_available"),
                                            entry.path
                                        ),
                                        Some(entry) => format!(
                                            "◇ {}: {}",
                                            tr(lang, "wizard.scenario_unavailable"),
                                            entry
                                                .unavailable_detail
                                                .clone()
                                                .unwrap_or_else(|| tr(lang, "common.unavailable"))
                                        ),
                                        None => {
                                            format!("◇ {}", tr(lang, "wizard.scenario_unavailable"))
                                        }
                                    }),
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
                    let field_label = tr(lang, label_key);
                    let field_handle =
                        a11y_ui::a11y_focus_handle(cx, id, a11y_ui::ControlKind::Row);
                    let focus_for_click = field_handle.clone();
                    let value_for_a11y = value.clone();
                    let row = div()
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
                            window.focus(&focus_for_click, cx);
                            this.ui.wizard.active_config_field = Some(field);
                            cx.notify();
                        }))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(field_label.clone()),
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
                                .children(error.clone().map(|text| {
                                    div()
                                        .text_xs()
                                        .text_color(rgb(AMBER))
                                        .child(format!("⚠ {text}"))
                                })),
                        );
                    let row = a11y_ui::a11y_style_control(
                        row,
                        &field_handle,
                        id,
                        gpui::Role::TextInput,
                        field_label,
                    )
                    .aria_value(value_for_a11y)
                    .aria_selected(active);
                    match error {
                        Some(text) => row.aria_description(format!("⚠ {text}")),
                        None => row,
                    }
                })
                .collect::<Vec<_>>();
                let differs = match self
                    .scenario_catalog
                    .entry(wizard.scenario)
                    .and_then(|entry| entry.draft.as_ref())
                {
                    Some(baseline) => &draft != baseline,
                    None => !draft.matches_scenario(wizard.scenario),
                };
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
                        "{}: {}",
                        tr(lang, "wizard.launch_summary_title"),
                        tr(lang, "wizard.launch_summary_body")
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
                        "wizard-launch",
                        tr(lang, "wizard.launch"),
                        tr(lang, "wizard.launch_hint"),
                        self.pending_world_launch.is_some(),
                        TEAL,
                        cx,
                        |this, _w, cx| {
                            this.launch_wizard_world(cx);
                        },
                    ));
                if self.pending_world_launch.is_some() {
                    body = body.child(
                        div()
                            .text_xs()
                            .text_color(rgb(CYAN))
                            .child(format!("… {}", tr(lang, "wizard.launching"))),
                    );
                }
                if let Some(error) = self.launch_error_text(lang) {
                    body = body.child(
                        div()
                            .text_xs()
                            .text_color(rgb(AMBER))
                            .child(format!("⚠ {error}")),
                    );
                }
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
            let (glyph, text, color) = match notice {
                WizardNotice::InvalidConfig => ("⚠", tr(lang, "wizard.invalid"), AMBER),
                WizardNotice::IntentSaved => ("✓", tr(lang, "wizard.saved_intent"), TEAL),
                WizardNotice::ScenarioUnavailable => {
                    ("◇", tr(lang, "wizard.scenario_unavailable"), AMBER)
                }
                WizardNotice::Launching => ("…", tr(lang, "wizard.launching"), CYAN),
                WizardNotice::Launched => ("✓", tr(lang, "wizard.launched"), TEAL),
                WizardNotice::LaunchFailed => ("⚠", tr(lang, "wizard.launch_failed"), AMBER),
            };
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(color))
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
            .role(gpui::Role::Dialog)
            .aria_label(tr(lang, "wizard.title"))
            .w(relative(0.82))
            .max_w(px(self.metrics().scaled(1120.0)))
            .max_h(relative(0.92))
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
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(Self::compact_button(
                        "wizard-workshop",
                        tr(lang, "wizard.workshop"),
                        true,
                        TEAL,
                        cx,
                        |this, _, cx| this.open_workshop(false, cx),
                    ))
                    .child(Self::compact_button(
                        "wizard-library",
                        tr(lang, "wizard.library"),
                        false,
                        TEAL,
                        cx,
                        |this, _, cx| this.open_workshop(true, cx),
                    ))
                    .children(steps),
            )
            .child(body)
            .child(nav);
        self.modal_backdrop(cx, card, |this, cx| this.close_overlay(cx))
    }

    pub(crate) fn overlay_view(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match self.ui.overlay {
            Overlay::None => None,
            Overlay::CommandPalette => Some(self.command_palette_overlay(cx)),
            Overlay::Settings => Some(self.settings_overlay(cx)),
            Overlay::WorldWizard => Some(self.world_wizard_overlay(cx)),
            Overlay::GenomeLab => Some(self.genome_lab_overlay(window, cx)),
            Overlay::Checkpoints => Some(self.checkpoints_overlay(cx)),
            Overlay::Interventions => Some(self.interventions_overlay(cx)),
            Overlay::Timeline => Some(self.timeline_overlay(cx)),
            Overlay::WorldBrowser => Some(self.world_browser_overlay(cx)),
            Overlay::AiActivity => Some(self.ai_activity_overlay(cx)),
            Overlay::Nexus => Some(self.nexus_overlay(window, cx)),
            Overlay::Help => Some(self.help_overlay(cx)),
            Overlay::Leaderboard => Some(self.leaderboard_overlay(window, cx)),
            Overlay::LineageExplorer => Some(self.lineage_overlay(window, cx)),
        }
    }
}

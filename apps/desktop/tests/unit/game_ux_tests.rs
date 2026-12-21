//! Headless tests for VIT-72 game UX state (modes/wizard, i18n, onboarding,
//! accessibility, palette, settings and layout persistence).

use super::*;

use gpui::{Keystroke, Modifiers, TestApp, TestAppWindow};
use vitagene_protocol::sim::SimState;

use crate::accessibility::{
    ACCESSIBILITY_SPIKE, FOCUS_RING, MIN_HIT_AREA_PX, STATUS_CUES, TOKEN_BG, TOKEN_CYAN,
    TOKEN_LINE, TOKEN_MUTED, TOKEN_PANEL, TOKEN_TEXT, contrast_ratio, cue_for_sim_state,
};
use crate::command_palette::{
    CommandPaletteState, PaletteAction, PaletteAvailability, PaletteContext, PaletteGroup,
    build_palette_entries, filter_entries, visual_mode_id,
};
use crate::game_modes::{
    ConfigField, FieldError, GameMode, HostCapabilityFacts, ScenarioId, ToolAvailability,
    WIZARD_LAUNCH_AVAILABILITY, WizardBlock, WizardNotice, WizardStep, WorldWizard,
};
use crate::i18n::{
    CATALOG_EN, CATALOG_RU, ISA_V1_MNEMONICS, Language, catalog_parity_report, resolve_from,
    sanitize_display, tr,
};
use crate::onboarding::{OnboardingEvent, OnboardingState, OnboardingStep};
use crate::ui_session::{
    COMPACT_WORKSPACE_WIDTH, FocusRegion, InspectorSection, InspectorSectionState,
    MAX_INSPECTOR_WIDTH, MAX_TIMELINE_HEIGHT, MIN_INSPECTOR_WIDTH, MIN_TIMELINE_HEIGHT,
    MIN_UI_SCALE_PERCENT, Overlay, PanelId, PanelLayout, UiSession, VisualPrefs,
};

fn ux_key_event(key: &str, modifiers: Modifiers) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: Keystroke {
            modifiers,
            key: key.to_string(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    }
}

fn open_ux_desktop() -> (TestApp, TestAppWindow<VitageneDesktop>) {
    let mut app = TestApp::new();
    let mut window = app.open_window(|window, cx| {
        VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4))
    });
    window.update(|view, _, _| {
        view.poll_requested = false;
    });
    window.draw();
    (app, window)
}

fn close_ux_desktop(app: &mut TestApp, window: TestAppWindow<VitageneDesktop>) {
    drop(window);
    app.update(|cx| cx.shutdown());
}

fn send_key(
    view: &mut VitageneDesktop,
    window: &mut Window,
    cx: &mut Context<VitageneDesktop>,
    key: &str,
    modifiers: Modifiers,
) {
    view.on_root_key_down(&ux_key_event(key, modifiers), window, cx);
}

#[test]
fn catalog_parity_fallback_and_untranslated_isa_units() {
    catalog_parity_report().expect("EN/RU catalogs must have identical key sets");
    assert!(CATALOG_EN.len() > 120);
    assert_eq!(CATALOG_EN.len(), CATALOG_RU.len());

    assert_eq!(tr(Language::En, "palette.title"), "COMMAND PALETTE");
    assert_eq!(tr(Language::Ru, "palette.title"), "ПАЛИТРА КОМАНД");
    assert_ne!(
        tr(Language::En, "wizard.title"),
        tr(Language::Ru, "wizard.title")
    );

    // Missing keys are explicit, not silently blank or the raw key.
    assert_eq!(tr(Language::En, "no.such.key"), "⟦missing:no.such.key⟧");
    assert_eq!(tr(Language::Ru, "no.such.key"), "⟦missing:no.such.key⟧");

    // A key present only in EN falls back explicitly with a visible marker.
    let fallback = resolve_from(&[("only.en", "Only EN text")], &[], Language::Ru, "only.en");
    assert_eq!(fallback, "⟦EN fallback:only.en⟧ Only EN text");
    assert!(
        resolve_from(&[("only.en", "Only EN text")], &[], Language::En, "only.en")
            == "Only EN text"
    );

    // Units and ISA mnemonics are never translated.
    for (key, expected) in [
        ("unit.E", "E"),
        ("unit.u", "u"),
        ("unit.raw", "raw"),
        ("unit.q16_16", "Q16.16"),
        ("unit.hz", "Hz"),
    ] {
        assert_eq!(tr(Language::En, key), expected);
        assert_eq!(tr(Language::Ru, key), expected);
    }
    assert_eq!(ISA_V1_MNEMONICS.len(), 45);
    for mnemonic in ISA_V1_MNEMONICS {
        assert!(mnemonic.is_ascii());
    }
    assert_eq!(ISA_V1_MNEMONICS[0], "ADD");
    assert_eq!(ISA_V1_MNEMONICS[44], "INTEGRATE");

    let sanitized = sanitize_display("cell\nname\u{202e}");
    assert!(!sanitized.contains('\n'));
    assert!(sanitized.contains('·'));
}

#[test]
fn nine_mode_wizard_distinguishes_concepts_validates_and_never_fakes_launch() {
    let names: Vec<&str> = GameMode::ALL
        .iter()
        .map(|mode| mode.canonical_name())
        .collect();
    assert_eq!(
        names,
        vec![
            "Genesis",
            "God Mode",
            "Evolution Lab",
            "Survival",
            "Arena",
            "Directed Evolution",
            "Ecosystem",
            "Observer",
            "Multiverse",
        ]
    );
    assert_eq!(GameMode::ALL.len(), 9);

    for mode in GameMode::ALL {
        for language in Language::ALL {
            assert!(!tr(language, mode.description_key()).contains("⟦missing:"));
            assert!(!tr(language, mode.support_key()).contains("⟦missing:"));
            assert!(!tr(language, mode.description_key()).is_empty());
        }
        assert!(GameMode::from_id(mode.id()) == Some(mode));
        let tools = mode.tools();
        assert!(tools.iter().any(|tool| tool.id == "time_control"));
        assert!(tools.iter().any(|tool| tool.id == "observation"));
        // Every mode carries honest availability rows, never an all-green lie.
        assert!(tools.iter().all(
            |tool| tool.availability.is_available() || tool.availability.reason_key().is_some()
        ));
    }
    // Synced capability statuses: with default real-host facts, VIT-65/70
    // tools are available; genuinely missing capabilities stay unavailable.
    let facts = HostCapabilityFacts::desktop_default();
    assert!(
        GameMode::GodMode
            .tools_with(&facts)
            .iter()
            .any(|tool| { tool.id == "environment_edit" && tool.availability.is_available() })
    );
    assert!(
        GameMode::EvolutionLab
            .tools_with(&facts)
            .iter()
            .any(|tool| { tool.id == "genome_apply" && tool.availability.is_available() })
    );
    assert!(
        GameMode::Arena
            .tools_with(&facts)
            .iter()
            .any(|tool| { tool.id == "multi_genome" && tool.availability.is_available() })
    );
    assert!(
        GameMode::Multiverse
            .tools_with(&facts)
            .iter()
            .any(|tool| { tool.id == "multi_world" && !tool.availability.is_available() })
    );
    assert!(
        GameMode::Observer
            .tools_with(&facts)
            .iter()
            .any(|tool| { tool.id == "analytics" && tool.availability.is_available() })
    );
    // Without a real GetCapabilities reply, availability is honestly pending.
    let pending = HostCapabilityFacts::pending();
    assert_eq!(
        pending.tool_availability("time_control"),
        ToolAvailability::Unavailable("unavailable.capabilities")
    );
    assert_eq!(
        pending.tool_availability("environment_edit"),
        ToolAvailability::Unavailable("unavailable.capabilities")
    );
    // GetCapabilities feature flags drive trace/breakpoint availability.
    let mut caps = vitagene_protocol::sim::CapabilitiesV1::v1();
    caps.supports_trace = false;
    let no_trace = HostCapabilityFacts {
        capabilities: Some(caps),
        v2_host: true,
        checkpoints: true,
        scenario_launch: true,
    };
    assert_eq!(
        no_trace.tool_availability("trace_debug"),
        ToolAvailability::Unavailable("unavailable.trace_capability")
    );
    assert_eq!(
        no_trace.tool_availability("environment_edit"),
        ToolAvailability::Available
    );
    // v2 host absence disables v2 intervention/query tools but not v1 ones.
    let no_v2 = HostCapabilityFacts {
        v2_host: false,
        ..HostCapabilityFacts::desktop_default()
    };
    assert!(no_v2.tool_availability("time_control").is_available());
    assert_eq!(
        no_v2.tool_availability("genome_apply"),
        ToolAvailability::Unavailable("unavailable.v2_host")
    );

    for field in [
        ConfigField::Seed,
        ConfigField::Ticks,
        ConfigField::InitialCells,
        ConfigField::Width,
        ConfigField::Height,
        ConfigField::MutationRate,
        ConfigField::Light,
        ConfigField::Nutrients,
        ConfigField::Toxins,
        ConfigField::Temperature,
    ] {
        assert!(!tr(Language::En, field.label_key()).contains("⟦missing:"));
        assert!(!tr(Language::Ru, field.label_key()).contains("⟦missing:"));
    }

    assert_eq!(
        ScenarioId::ALL.len(),
        crate::assets::EMBEDDED_SCENARIOS.len()
    );
    for scenario in ScenarioId::ALL {
        assert!(
            scenario.fixture().is_valid(),
            "{} fixture valid",
            scenario.id()
        );
        assert_eq!(ScenarioId::from_id(scenario.id()), Some(scenario));
        assert!(!tr(Language::Ru, scenario.description_key()).contains("⟦missing:"));
    }

    let mut wizard = WorldWizard::new();
    assert_eq!(wizard.step, WizardStep::Mode);
    assert_eq!(wizard.mode, GameMode::Genesis);
    assert_eq!(wizard.scenario, ScenarioId::GenesisPhototroph);
    assert!(wizard.can_advance());

    // Mode is independent of Scenario.
    wizard.set_mode(GameMode::Survival);
    assert_eq!(wizard.mode, GameMode::Survival);
    wizard.select_scenario(ScenarioId::DarkStarvation);
    assert_eq!(wizard.scenario, ScenarioId::DarkStarvation);
    assert!(wizard.draft.matches_scenario(ScenarioId::DarkStarvation));
    wizard.use_recommended_scenario();
    assert_eq!(wizard.scenario, wizard.mode.recommended_scenario());

    // Mode -> Scenario -> WorldConfig -> Review.
    assert_eq!(wizard.advance(), Ok(WizardStep::Scenario));
    assert_eq!(wizard.advance(), Ok(WizardStep::WorldConfig));
    assert_eq!(wizard.step, WizardStep::WorldConfig);
    assert!(wizard.back() == Some(WizardStep::Scenario));
    assert_eq!(wizard.advance(), Ok(WizardStep::WorldConfig));
    assert_eq!(wizard.advance(), Ok(WizardStep::Review));
    assert_eq!(wizard.advance(), Err(WizardBlock::ReviewIsLastStep));
    assert!(wizard.back() == Some(WizardStep::WorldConfig));

    // Validation errors block review and are explicit per field.
    wizard.draft.seed = "not-a-number".to_string();
    let errors = wizard.validation();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].field, ConfigField::Seed);
    assert_eq!(errors[0].error, FieldError::InvalidUnsigned);
    assert!(!wizard.can_advance());
    assert_eq!(
        wizard.advance(),
        Err(WizardBlock::InvalidConfig(errors.clone()))
    );
    assert_eq!(wizard.step, WizardStep::WorldConfig);
    assert_eq!(wizard.notice, Some(WizardNotice::InvalidConfig));
    assert!(!wizard.goto_step(WizardStep::Review));

    wizard.draft.seed = "42".to_string();
    wizard.draft.ticks = "0".to_string();
    wizard.draft.initial_cells = "".to_string();
    wizard.draft.world_width_cells = "-4".to_string();
    wizard.draft.light_q16 = "x".to_string();
    wizard.draft.mutation_enabled = true;
    wizard.draft.mutation_rate_ppm = "0".to_string();
    let errors = wizard.validation();
    assert!(
        errors
            .iter()
            .any(|e| e.field == ConfigField::Ticks && e.error == FieldError::NotPositive)
    );
    assert!(
        errors
            .iter()
            .any(|e| e.field == ConfigField::InitialCells && e.error == FieldError::Empty)
    );
    assert!(
        errors
            .iter()
            .any(|e| e.field == ConfigField::Width && e.error == FieldError::InvalidUnsigned)
    );
    assert!(
        errors
            .iter()
            .any(|e| e.field == ConfigField::Light && e.error == FieldError::InvalidInteger)
    );
    assert!(
        errors.iter().any(
            |e| e.field == ConfigField::MutationRate && e.error == FieldError::MutationRateZero
        )
    );
    assert_eq!(
        wizard.apply_session_intent(),
        Err(WizardBlock::InvalidConfig(errors))
    );

    // Fixing the draft allows review + UI-local intent storage.
    wizard.select_scenario(ScenarioId::GenesisPhototroph);
    assert!(wizard.draft.is_valid());
    assert!(wizard.goto_step(WizardStep::Review));
    assert_eq!(wizard.advance(), Err(WizardBlock::ReviewIsLastStep));
    let intent = wizard.apply_session_intent().expect("valid intent");
    assert_eq!(intent.mode, GameMode::Survival);
    assert_eq!(intent.scenario, ScenarioId::GenesisPhototroph);
    assert!(intent.ui_local_only);
    assert_eq!(wizard.notice, Some(WizardNotice::IntentSaved));

    // Launch is available from the validated scenario + draft; the runtime
    // performs the real local host spawn in the background.
    let launch = wizard.launch_availability();
    assert_eq!(launch, WIZARD_LAUNCH_AVAILABILITY);
    assert!(launch.available);
    assert_eq!(launch.reason_key, "wizard.launch_ready");
    assert!(!tr(Language::Ru, launch.reason_key).contains("⟦missing:"));
    assert!(wizard.attempt_launch().is_ok());
    assert!(wizard.request_confirmation().is_ok());
    assert!(wizard.confirmation_pending);
    let mut invalid = wizard.clone();
    invalid.draft.seed = "bad".to_string();
    assert_eq!(
        invalid.attempt_launch().unwrap_err().reason_key,
        "wizard.invalid"
    );
    wizard.reset();
    assert_eq!(wizard.step, WizardStep::Mode);
    assert_eq!(wizard.mode, GameMode::Genesis);
    assert!(wizard.saved_intent.is_none());

    // Draft field editing accepts only digits + optional minus for q16 fields.
    let mut editing = WorldWizard::new();
    editing.active_config_field = Some(ConfigField::Seed);
    editing.draft.seed.clear();
    assert!(editing.edit_active_field("4"));
    assert!(editing.edit_active_field("2"));
    assert!(!editing.edit_active_field("x"));
    assert!(!editing.edit_active_field("-"));
    assert!(editing.edit_active_field("backspace"));
    assert_eq!(editing.draft.seed, "4");
    assert!(!editing.edit_active_field("enter"));
    assert_eq!(editing.active_config_field, None);
    editing.active_config_field = Some(ConfigField::Light);
    editing.draft.light_q16.clear();
    assert!(editing.edit_active_field("-"));
    assert!(editing.edit_active_field("1"));
    assert_eq!(editing.draft.light_q16, "-1");
    assert!(!editing.edit_active_field("-"));
}

#[test]
fn onboarding_is_dismissible_persisted_ui_only_and_honest() {
    let mut onboarding = OnboardingState::new();
    assert_eq!(OnboardingStep::ALL.len(), 6);
    assert_eq!(onboarding.step(), OnboardingStep::LaunchObserve);
    assert_eq!(onboarding.progress(), (1, 6));
    assert!(onboarding.is_visible(false));
    assert!(!onboarding.is_visible(true));

    for step in OnboardingStep::ALL {
        assert!(!step.id().is_empty());
        for language in Language::ALL {
            assert!(!tr(language, step.title_key()).contains("⟦missing:"));
            assert!(!tr(language, step.body_key()).contains("⟦missing:"));
        }
    }
    // Onboarding never claims "AI online" or rigs the simulation.
    for step in OnboardingStep::ALL {
        for language in Language::ALL {
            let body = tr(language, step.body_key()).to_lowercase();
            assert!(!body.contains("ai online"));
            assert!(!body.contains("ии онлайн"));
        }
    }

    // Next/Back only navigate: they never mark a step completed.
    onboarding.advance();
    assert_eq!(onboarding.step(), OnboardingStep::ControlExperiment);
    assert_eq!(onboarding.step_index(), 1);
    assert_eq!(onboarding.completed_count(), 0);
    assert!(!onboarding.finished);
    for _ in 0..5 {
        onboarding.advance();
    }
    assert_eq!(onboarding.step(), OnboardingStep::EnvironmentExperiment);
    assert!(!onboarding.finished);
    assert_eq!(onboarding.completed_count(), 0);
    assert!(onboarding.back());
    assert_eq!(onboarding.step(), OnboardingStep::GenomeLab);
    assert!(!onboarding.finished);
    assert!(onboarding.goto(0));
    assert!(!onboarding.goto(99));

    // Real UI events complete steps automatically.
    assert!(onboarding.record_event(OnboardingEvent::Play));
    assert!(onboarding.is_completed(OnboardingStep::LaunchObserve));
    assert_eq!(onboarding.completed_count(), 1);
    assert!(onboarding.record_event(OnboardingEvent::CellDetailsLoaded));
    assert!(onboarding.is_completed(OnboardingStep::ControlExperiment));
    assert!(!onboarding.record_event(OnboardingEvent::TraceEnabled));
    assert!(!onboarding.is_completed(OnboardingStep::TraceDebug));
    assert_eq!(
        onboarding.requirement_progress(OnboardingStep::TraceDebug),
        (1, 2)
    );
    assert!(onboarding.record_event(OnboardingEvent::BreakpointAdded));
    assert!(onboarding.is_completed(OnboardingStep::TraceDebug));
    assert!(!onboarding.record_event(OnboardingEvent::CheckpointCommitted));
    assert!(!onboarding.is_completed(OnboardingStep::CheckpointBranch));
    assert!(onboarding.record_event(OnboardingEvent::Forked));
    assert!(onboarding.is_completed(OnboardingStep::CheckpointBranch));
    assert!(onboarding.record_event(OnboardingEvent::GenomeLabValidated));
    assert!(onboarding.is_completed(OnboardingStep::GenomeLab));
    assert!(!onboarding.finished);
    assert!(onboarding.record_event(OnboardingEvent::EnvironmentExperiment));
    assert!(onboarding.is_completed(OnboardingStep::EnvironmentExperiment));
    assert!(onboarding.finished);
    assert_eq!(onboarding.completed_count(), 6);
    // A second event is idempotent.
    assert!(!onboarding.record_event(OnboardingEvent::Play));

    onboarding.dismiss();
    assert!(!onboarding.is_visible(false));
    onboarding.reopen();
    assert!(onboarding.is_visible(false));
    onboarding.toggle();
    assert!(!onboarding.is_visible(false));
    onboarding.toggle();
    assert!(onboarding.is_visible(false));

    // Persist/restore through the UI session only (never world state).
    let mut session = UiSession::new(Language::En);
    session.onboarding = onboarding.clone();
    session.onboarding.goto(2);
    session.onboarding.completed = [false; 6];
    session.onboarding.completed[0] = true;
    session.onboarding.completed[1] = true;
    let persisted = session.persist_local();
    let mut restored = UiSession::new(Language::Ru);
    restored.restore_local(&persisted).unwrap();
    assert_eq!(restored.onboarding.current, 2);
    assert_eq!(restored.onboarding.completed_count(), 2);
    assert_eq!(restored.onboarding.dismissed, onboarding.dismissed);
    assert_eq!(restored.language, Language::En);

    restored.onboarding.reset();
    assert_eq!(restored.onboarding, OnboardingState::new());
}

#[test]
fn ui_session_layout_persistence_focus_and_adaptive_states() {
    let mut layout = PanelLayout::default();
    assert_eq!(layout.inspector_width, 360.0);
    assert_eq!(layout.timeline_height, 96.0);
    assert!(
        PanelId::ALL
            .iter()
            .all(|panel| !layout.is_collapsed(*panel))
    );

    layout.resize_inspector(10_000.0);
    assert_eq!(layout.inspector_width, MAX_INSPECTOR_WIDTH);
    const { assert!(MAX_INSPECTOR_WIDTH > MIN_INSPECTOR_WIDTH) };
    layout.resize_inspector(-10_000.0);
    assert_eq!(layout.inspector_width, MIN_INSPECTOR_WIDTH);
    layout.resize_timeline(10_000.0);
    assert_eq!(layout.timeline_height, MAX_TIMELINE_HEIGHT);
    layout.resize_timeline(-10_000.0);
    assert_eq!(layout.timeline_height, MIN_TIMELINE_HEIGHT);

    let wide = PanelLayout::default().effective(1320.0, 820.0);
    assert!(!wide.compact);
    assert_eq!(wide.inspector_width, Some(360.0));
    assert_eq!(wide.timeline_height, Some(96.0));

    let narrow = PanelLayout::default().effective(COMPACT_WORKSPACE_WIDTH - 1.0, 820.0);
    assert!(narrow.compact);
    assert!(narrow.inspector_width.is_some());
    let tiny = PanelLayout::default().effective(600.0, 460.0);
    assert!(tiny.compact);
    assert!(tiny.inspector_width.is_none());
    assert!(tiny.timeline_height.is_none());

    for panel in PanelId::ALL {
        assert_eq!(PanelId::from_id(panel.id()), Some(panel));
    }
    layout.toggle(PanelId::Inspector);
    assert!(layout.is_collapsed(PanelId::Inspector));
    assert!(layout.effective(1320.0, 820.0).inspector_width.is_none());
    layout.reset();
    assert_eq!(layout, PanelLayout::default());

    let mut session = UiSession::new(Language::En);
    assert_eq!(session.focus.focused(), FocusRegion::Viewport);
    assert_eq!(session.focus.indicator().color, FOCUS_RING.color);
    assert_eq!(session.focus.indicator().width_px, FOCUS_RING.width_px);
    assert_eq!(session.focus.indicator().offset_px, FOCUS_RING.offset_px);
    assert!(session.focus.indicator().always_visible);

    // Tab cycles visible focus regions and skips collapsed panels.
    session.toggle_panel(PanelId::Timeline);
    let visible = session.visible_focus_regions();
    assert!(!visible.contains(&FocusRegion::Timeline));
    assert!(visible.contains(&FocusRegion::Onboarding));
    let next = session.cycle_focus(true);
    assert_eq!(next, FocusRegion::TopBar);
    assert_eq!(session.cycle_focus(false), FocusRegion::Viewport);

    // Overlay focus traps Tab inside the overlay.
    session.open_overlay(Overlay::Settings);
    assert_eq!(session.visible_focus_regions(), vec![FocusRegion::Overlay]);
    assert_eq!(session.cycle_focus(true), FocusRegion::Overlay);
    assert_eq!(session.focus.indicator().region, FocusRegion::Overlay);
    session.close_overlay();
    assert_eq!(session.overlay, Overlay::None);

    // Settings/visual preferences are clamped and UI-local.
    session.set_language(Language::Ru);
    assert_eq!(session.toggle_language(), Language::En);
    session.set_reduced_motion(true);
    assert!(session.visual.reduced_motion);
    session.visual.set_scale_percent(10);
    assert_eq!(session.visual.ui_scale_percent, MIN_UI_SCALE_PERCENT);
    session.visual.set_scale_percent(999);
    assert_eq!(session.visual.ui_scale_percent, 200);
    session.visual.reset();
    assert_eq!(session.visual, VisualPrefs::default());
    for region in FocusRegion::ALL {
        assert!(!region.id().is_empty());
        assert!(!tr(Language::En, region.label_key()).contains("⟦missing:"));
        assert!(!tr(Language::Ru, region.label_key()).contains("⟦missing:"));
    }

    // Wizard intent + layout + onboarding round-trip through local snapshot.
    session.wizard.select_scenario(ScenarioId::S3PeriodicStress);
    session.wizard.set_mode(GameMode::Observer);
    let intent = session.apply_wizard_intent().unwrap();
    assert_eq!(intent.mode, GameMode::Observer);
    assert_eq!(
        session.session_intent.as_ref().unwrap().mode,
        GameMode::Observer
    );
    session.layout.resize_inspector(40.0);
    session.layout.set_collapsed(PanelId::GenomeViewer, true);
    session.onboarding.dismiss();
    let snapshot = session.persist_local();
    assert!(snapshot.contains("version=1"));
    assert!(snapshot.contains("intent_mode=observer"));

    let mut restored = UiSession::new(Language::Ru);
    restored.restore_local(&snapshot).unwrap();
    assert_eq!(restored.language, session.language);
    assert_eq!(restored.layout, session.layout);
    assert_eq!(restored.visual, session.visual);
    assert_eq!(restored.onboarding.dismissed, session.onboarding.dismissed);
    assert_eq!(
        restored.session_intent.as_ref().unwrap().mode,
        GameMode::Observer
    );
    assert_eq!(
        restored.session_intent.as_ref().unwrap().scenario,
        ScenarioId::S3PeriodicStress
    );

    let before = restored.clone();
    assert!(restored.restore_local("version=9\n").is_err());
    assert_eq!(restored.layout, before.layout);
    assert_eq!(restored.language, before.language);

    // Layout reset and onboarding reset are independent.
    restored.reset_layout();
    assert_eq!(restored.layout, PanelLayout::default());
    assert!(restored.onboarding.dismissed);
    restored.reset_onboarding();
    assert_eq!(restored.onboarding, OnboardingState::new());
    assert_eq!(restored.layout, PanelLayout::default());
}

#[test]
fn inspector_sections_defaults_toggle_expand_collapse_all_and_persistence_roundtrip() {
    use InspectorSection::*;

    let state = InspectorSectionState::new();
    for section in [
        InspectorSection::FrameSource,
        InspectorSection::FieldOverlays,
        InspectorSection::Bonds,
        InspectorSection::Unavailable,
    ] {
        assert!(
            state.is_collapsed(section),
            "{} should default collapsed",
            section.id()
        );
    }
    for section in [
        Selection,
        GetCell,
        SimFrame,
        Camera,
        VisualEncoding,
        GenomeViewer,
        LiveDebugger,
    ] {
        assert!(
            !state.is_collapsed(section),
            "{} should default expanded",
            section.id()
        );
    }

    for section in InspectorSection::ALL {
        assert_eq!(InspectorSection::from_id(section.id()), Some(section));
        assert!(!section.toggle_id().is_empty());
        for lang in [Language::En, Language::Ru] {
            let label = tr(lang, section.label_key());
            assert!(!label.contains("⟦missing:"));
            assert!(!label.contains("⟦EN fallback:"));
        }
    }
    for key in [
        "inspector.expand_all",
        "inspector.collapse_all",
        "inspector.section.expanded",
        "inspector.section.collapsed",
        "inspector.section.keyboard_hint",
    ] {
        for lang in [Language::En, Language::Ru] {
            let label = tr(lang, key);
            assert!(!label.contains("⟦missing:"), "{key} missing in {lang:?}");
            assert!(
                !label.contains("⟦EN fallback:"),
                "{key} not translated in {lang:?}"
            );
        }
    }

    // Independent per-section toggling.
    let mut state = InspectorSectionState::default();
    assert!(state.toggle(Camera));
    assert!(state.is_collapsed(Camera));
    assert!(!state.is_collapsed(Selection));
    assert!(!state.is_collapsed(GetCell));
    assert!(!state.is_collapsed(SimFrame));
    assert!(!state.toggle(Camera));
    assert!(!state.is_collapsed(Camera));

    let mut session = UiSession::new(Language::En);
    session.set_inspector_section_collapsed(Selection, true);
    assert!(session.is_inspector_section_collapsed(Selection));
    assert!(!session.is_inspector_section_collapsed(Camera));

    session.collapse_all_inspector_sections();
    assert!(
        InspectorSection::ALL
            .iter()
            .all(|section| session.is_inspector_section_collapsed(*section))
    );
    assert!(session.inspector_sections.all_collapsed());
    session.expand_all_inspector_sections();
    assert!(
        InspectorSection::ALL
            .iter()
            .all(|section| !session.is_inspector_section_collapsed(*section))
    );
    assert!(session.inspector_sections.all_expanded());

    // Persist a mixed state through the local session snapshot round-trip.
    session.inspector_sections.move_to(GasCycle, Camera);
    session.set_inspector_section_collapsed(GasCycle, true);
    session.set_inspector_section_collapsed(Selection, true);
    session.set_inspector_section_collapsed(GenomeViewer, true);
    assert!(session.toggle_inspector_section(Bonds));
    assert!(session.is_inspector_section_collapsed(Bonds));
    let snapshot = session.persist_local();
    let mask_line = snapshot
        .lines()
        .find(|line| line.starts_with("inspector_sections="))
        .expect("snapshot includes inspector_sections mask");
    assert_eq!(
        mask_line.chars().count(),
        "inspector_sections=".len() + InspectorSection::COUNT
    );

    let mut restored = UiSession::new(Language::Ru);
    restored.restore_local(&snapshot).unwrap();
    for section in InspectorSection::ALL {
        assert_eq!(
            restored.is_inspector_section_collapsed(section),
            session.is_inspector_section_collapsed(section)
        );
    }
    assert_eq!(restored.inspector_sections, session.inspector_sections);
    assert!(restored.inspector_sections.rank(GasCycle) > restored.inspector_sections.rank(Camera));
    let mut legacy = UiSession::new(Language::En);
    legacy
        .restore_local(
            "inspector_sections=10000000000001\ninspector_order=camera,camera,unknown,gas_cycle\n",
        )
        .unwrap();
    assert!(legacy.is_inspector_section_collapsed(Selection));
    assert!(legacy.is_inspector_section_collapsed(Energy));
    assert!(!legacy.is_inspector_section_collapsed(GasCycle));
    assert_eq!(legacy.inspector_sections.rank(Camera), 0);
    assert_eq!(legacy.inspector_sections.rank(GasCycle), 1);

    // Malformed masks are rejected without mutating existing state.
    let before = restored.inspector_sections.clone();
    assert!(restored.restore_local("inspector_sections=1\n").is_err());
    assert_eq!(restored.inspector_sections, before);
    assert!(
        restored
            .restore_local("inspector_sections=0000000000x\n")
            .is_err()
    );
    assert_eq!(restored.inspector_sections, before);

    // Legacy snapshots without the new key remain valid.
    let legacy = "version=1\nlanguage=en\ncollapsed=000000\n";
    let mut legacy_session = UiSession::new(Language::En);
    legacy_session.restore_local(legacy).unwrap();
    assert_eq!(
        legacy_session.inspector_sections,
        InspectorSectionState::new()
    );

    // Layout reset restores section defaults too.
    restored.reset_layout();
    assert_eq!(restored.inspector_sections, InspectorSectionState::new());
}

#[test]
fn command_palette_lists_panels_visual_modes_and_honest_unavailable_actions() {
    let layout = PanelLayout::default();
    let paused = PaletteContext::new(SimState::Paused, true, false, true, false);
    let entries = build_palette_entries(paused, &layout, Language::En);
    for group in PaletteGroup::ALL {
        assert!(!tr(Language::En, group.label_key()).contains("⟦missing:"));
        assert!(!tr(Language::Ru, group.label_key()).contains("⟦missing:"));
    }

    // Play/Pause/Step and all panels/visual modes/languages/settings are present.
    assert!(
        entries
            .iter()
            .any(|e| e.action == Some(PaletteAction::TogglePlay) && e.availability.is_available())
    );
    assert!(
        entries
            .iter()
            .any(|e| e.action == Some(PaletteAction::StepOne) && e.availability.is_available())
    );
    for panel in PanelId::ALL {
        assert!(
            entries
                .iter()
                .any(|e| e.action == Some(PaletteAction::TogglePanel(panel)) && e.is_executable())
        );
    }
    for mode in CellColorMode::ALL {
        assert!(
            entries
                .iter()
                .any(|e| e.action == Some(PaletteAction::SetColorMode(mode)) && e.is_executable())
        );
    }
    assert!(
        entries
            .iter()
            .any(|e| e.action == Some(PaletteAction::OpenSettings))
    );
    assert!(
        entries
            .iter()
            .any(|e| e.action == Some(PaletteAction::OpenWorldWizard))
    );
    assert!(
        entries
            .iter()
            .any(|e| e.action == Some(PaletteAction::SetLanguage(Language::Ru)))
    );

    // Capability-driven mutation/analytics actions are executable when the
    // host facts support them (default desktop facts = real v1/v2 host).
    for (id, action) in [
        (
            "action.edit_environment",
            PaletteAction::OpenEditEnvironment,
        ),
        ("action.inject_genome", PaletteAction::OpenInjectGenome),
        ("action.save_checkpoint", PaletteAction::OpenSaveCheckpoint),
        ("action.apply_genome", PaletteAction::OpenApplyGenome),
        ("action.analytics", PaletteAction::OpenAnalytics),
    ] {
        let entry = entries.iter().find(|e| e.id == id).expect(id);
        assert!(entry.is_executable(), "{id} should be executable");
        assert_eq!(entry.action, Some(action));
        assert_eq!(entry.availability, PaletteAvailability::Available);
    }
    // When capabilities/v2/checkpoints are missing, the same entries stay
    // discoverable but honestly unavailable with the matching reason.
    let pending_entries = build_palette_entries(
        paused.with_policy(GameMode::GodMode, HostCapabilityFacts::pending(), false),
        &layout,
        Language::En,
    );
    for (id, reason) in [
        ("action.edit_environment", "unavailable.capabilities"),
        ("action.inject_genome", "unavailable.capabilities"),
        ("action.save_checkpoint", "unavailable.checkpoint_ui"),
        ("action.apply_genome", "unavailable.capabilities"),
        ("action.analytics", "unavailable.capabilities"),
    ] {
        let entry = pending_entries.iter().find(|e| e.id == id).expect(id);
        assert!(!entry.is_executable());
        assert_eq!(entry.availability, PaletteAvailability::Unavailable(reason));
    }

    // ISA v1 reference entries exist and mnemonics stay untranslated under RU.
    let ru_entries = build_palette_entries(paused, &layout, Language::Ru);
    let isa_count = entries
        .iter()
        .filter(|e| e.group == command_palette::PaletteGroup::Reference)
        .count();
    assert_eq!(isa_count, ISA_V1_MNEMONICS.len());
    let move_entry = ru_entries
        .iter()
        .find(|e| e.id == "isa.move")
        .expect("ISA MOVE entry");
    assert!(move_entry.label.contains("MOVE"));
    assert!(!move_entry.is_executable());
    assert!(matches!(
        move_entry.availability,
        PaletteAvailability::Reference("palette.reason.reference_only")
    ));

    // Filtering is deterministic, case-insensitive and searches ISA mnemonics.
    let move_matches = filter_entries(&entries, "move");
    assert!(move_matches.iter().any(|e| e.id == "isa.move"));
    let settings_matches = filter_entries(&ru_entries, "настройк");
    assert!(settings_matches.iter().any(|e| e.id == "settings.open"));
    let panel_matches = filter_entries(&entries, "hide panel genome viewer");
    assert!(panel_matches.iter().any(|e| e.id == "panel.genome_viewer"));
    assert!(filter_entries(&entries, "zzzz-no-match").is_empty());

    // Pending/blocked simulation state makes Play unavailable with a reason.
    let blocked = PaletteContext::new(SimState::Stepping, false, false, false, true);
    let blocked_entries = build_palette_entries(blocked, &layout, Language::En);
    let play = blocked_entries
        .iter()
        .find(|e| e.id == "action.play_pause")
        .unwrap();
    assert!(!play.is_executable());
    assert_eq!(
        play.availability,
        PaletteAvailability::Unavailable("palette.reason.sim_state")
    );
    let step = blocked_entries
        .iter()
        .find(|e| e.id == "action.step")
        .unwrap();
    assert!(!step.is_executable());

    // Panel show/hide labels reflect layout state.
    let mut collapsed_layout = PanelLayout::default();
    collapsed_layout.set_collapsed(PanelId::LiveDebugger, true);
    let collapsed_entries = build_palette_entries(paused, &collapsed_layout, Language::En);
    let live_debugger = collapsed_entries
        .iter()
        .find(|e| e.id == "panel.live_debugger")
        .unwrap();
    assert!(live_debugger.label.contains("Show panel"));
    assert!(
        !collapsed_entries
            .iter()
            .find(|e| e.id == "panel.inspector")
            .unwrap()
            .label
            .contains("Show panel")
    );

    // Text hygiene: action titles stay human-readable (no internal protocol
    // operation names), Play/Pause has a distinct detail instead of repeating
    // the label, and long panel titles use their short human-readable names.
    for lang in Language::ALL {
        let localized = build_palette_entries(paused, &layout, lang);
        let play = localized
            .iter()
            .find(|e| e.id == "action.play_pause")
            .expect("play/pause entry");
        assert_ne!(
            play.detail.trim(),
            play.label.trim(),
            "Play/Pause detail must not repeat its label ({lang:?})"
        );
        for entry in &localized {
            for internal in ["EditEnvironment", "InjectGenome", "ReplaceGenomeResetVm"] {
                assert!(
                    !entry.label.contains(internal),
                    "internal name {internal} leaked into palette label {} ({lang:?})",
                    entry.id
                );
            }
            if entry.id.starts_with("panel.") {
                assert!(
                    !entry.label.contains("SIMFRAMEV1") && !entry.label.contains("FRAME SUMMARY"),
                    "long technical panel title in palette label {} ({lang:?})",
                    entry.id
                );
            }
        }
        let population = localized
            .iter()
            .find(|e| e.id == "panel.timeline")
            .expect("population panel entry");
        assert!(population.label.contains(&tr(lang, "panel.timeline")));
    }

    // Palette tooltips contain the full label and do not repeat an identical
    // detail line ("Play · Play").
    let play_tooltip = crate::tooltips::palette_entry_tooltip(
        Language::En,
        entries
            .iter()
            .find(|e| e.id == "action.play_pause")
            .expect("play/pause entry"),
    );
    assert!(play_tooltip.contains("Play"));
    assert!(play_tooltip.contains("Toggle simulation playback"));
    assert!(!play_tooltip.contains("Play · Play"));

    // Palette editing state wraps selection deterministically.
    let mut palette = CommandPaletteState::new();
    palette.set_query("seed");
    assert_eq!(palette.query, "seed");
    palette.push_char('!');
    assert_eq!(palette.query, "seed!");
    palette.backspace();
    assert_eq!(palette.query, "seed");
    palette.clamp_selection(2);
    palette.move_selection(-1, 2);
    assert_eq!(palette.selected, 1);
    palette.move_selection(1, 2);
    assert_eq!(palette.selected, 0);
    palette.move_selection(0, 0);
    assert_eq!(palette.selected, 0);

    // Visual mode ids stay stable.
    assert_eq!(visual_mode_id(CellColorMode::GenomeHash), "genome_hash");
}

#[test]
fn accessibility_statuses_are_non_color_and_accesskit_state_is_honest() {
    for state in [
        SimState::Paused,
        SimState::Running,
        SimState::Stepping,
        SimState::Restoring,
        SimState::Error,
    ] {
        let cue = cue_for_sim_state(state);
        assert!(!cue.glyph.is_empty());
        assert!(!cue.pattern.is_empty());
        for language in Language::ALL {
            let label = tr(language, cue.label_key);
            assert!(!label.contains("⟦missing:"));
            assert!(!label.is_empty());
        }
    }
    assert!(STATUS_CUES.len() >= 8);
    let mut glyphs = std::collections::HashSet::new();
    for cue in STATUS_CUES {
        assert!(glyphs.insert(cue.glyph), "duplicate glyph {}", cue.id);
        assert!(!cue.pattern.is_empty());
        for language in Language::ALL {
            assert!(!tr(language, cue.label_key).contains("⟦missing:"));
        }
        let lower = cue.id.to_ascii_lowercase();
        assert!(!lower.contains("predator") && !lower.contains("herbivore"));
    }
    // Every status has at least two non-color channels: glyph + pattern/label.
    assert!(STATUS_CUES.iter().all(|cue| !cue.glyph.is_empty()
        && !cue.pattern.is_empty()
        && !cue.label_key.is_empty()
        && cue.color != 0));

    assert_eq!(FOCUS_RING.color, 0x4DE8FF);
    assert_eq!(FOCUS_RING.width_px, 2.0);
    assert_eq!(FOCUS_RING.offset_px, 2.0);
    const { assert!(FOCUS_RING.always_visible) };
    assert_eq!(MIN_HIT_AREA_PX, 24.0);

    // Contrast tokens match docs/06 and keep text/muted/focus readable.
    assert_eq!(TOKEN_TEXT, TEXT);
    assert_eq!(TOKEN_MUTED, MUTED);
    assert_eq!(TOKEN_CYAN, CYAN);
    assert_eq!(TOKEN_BG, BG);
    assert_eq!(TOKEN_PANEL, PANEL);
    assert_eq!(TOKEN_LINE, LINE);
    assert!(contrast_ratio(TOKEN_TEXT, TOKEN_BG) >= 4.5);
    assert!(contrast_ratio(TOKEN_TEXT, TOKEN_PANEL) >= 4.5);
    assert!(contrast_ratio(TOKEN_MUTED, TOKEN_BG) >= 4.5);
    assert!(contrast_ratio(TOKEN_CYAN, TOKEN_BG) >= 3.0);

    // AccessKit is wired through GPUI 0.3's built-in tree; no new external
    // accessibility dependency was added (headless tree test covers the tree).
    const { assert!(ACCESSIBILITY_SPIKE.wired) };
    const { assert!(!ACCESSIBILITY_SPIKE.dependency_added) };
    assert!(ACCESSIBILITY_SPIKE.platform_tree.contains("AccessKit"));
    assert!(!ACCESSIBILITY_SPIKE.platform_tree.contains("Unavailable"));
    assert!(tr(Language::En, ACCESSIBILITY_SPIKE.note_key).contains("AccessKit"));
    assert!(tr(Language::Ru, ACCESSIBILITY_SPIKE.note_key).contains("AccessKit"));
}

#[test]
fn desktop_keyboard_palette_settings_wizard_onboarding_and_layout_wiring() {
    let (mut app, mut window) = open_ux_desktop();
    window.update(|view, window, cx| {
        window.focus(&view.focus_handle, cx);
        assert!(view.focus_handle.is_focused(window));
        let before = view.bridge.status();
        let before_pending = before.pending_any();

        // Ctrl+Shift+P opens palette; typing filters; Escape closes.
        send_key(
            view,
            window,
            cx,
            "p",
            Modifiers {
                control: true,
                shift: true,
                ..Modifiers::none()
            },
        );
        assert_eq!(view.ui.overlay, Overlay::CommandPalette);
        for ch in ["m", "o", "v", "e"] {
            send_key(view, window, cx, ch, Modifiers::none());
        }
        assert_eq!(view.ui.palette.query, "move");
        let filtered = view.filtered_palette_entries();
        assert!(filtered.iter().any(|entry| entry.id == "isa.move"));
        // Enter on a read-only ISA reference must not close/execute or touch bridge.
        send_key(view, window, cx, "enter", Modifiers::none());
        assert_eq!(view.ui.overlay, Overlay::CommandPalette);
        assert_eq!(view.bridge.status().pending_any(), before_pending);
        send_key(view, window, cx, "escape", Modifiers::none());
        assert_eq!(view.ui.overlay, Overlay::None);
        assert_eq!(view.bridge.status().pending_any(), before_pending);

        // F1 toggles the Help overlay (UI state only; no bridge mutation).
        send_key(view, window, cx, "f1", Modifiers::none());
        assert_eq!(view.ui.overlay, Overlay::Help);
        send_key(view, window, cx, "f1", Modifiers::none());
        assert_eq!(view.ui.overlay, Overlay::None);
        assert_eq!(view.bridge.status().pending_any(), before_pending);
        assert_eq!(view.bridge.status().state, before.state);

        // Language shortcut + settings overlay.
        send_key(
            view,
            window,
            cx,
            "l",
            Modifiers {
                control: true,
                shift: true,
                ..Modifiers::none()
            },
        );
        assert_eq!(view.ui.language, Language::Ru);
        send_key(
            view,
            window,
            cx,
            "l",
            Modifiers {
                control: true,
                shift: true,
                ..Modifiers::none()
            },
        );
        assert_eq!(view.ui.language, Language::En);
        send_key(
            view,
            window,
            cx,
            ",",
            Modifiers {
                control: true,
                ..Modifiers::none()
            },
        );
        assert_eq!(view.ui.overlay, Overlay::Settings);
        // Escape closes the overlay without clearing the lab focus model.
        send_key(view, window, cx, "escape", Modifiers::none());
        assert_eq!(view.ui.overlay, Overlay::None);

        // World wizard shortcut + validation through UI state.
        send_key(
            view,
            window,
            cx,
            "w",
            Modifiers {
                control: true,
                shift: true,
                ..Modifiers::none()
            },
        );
        assert_eq!(view.ui.overlay, Overlay::WorldWizard);
        view.ui.wizard.draft.seed.clear();
        assert!(!view.ui.wizard.can_advance() || view.ui.wizard.step == WizardStep::Mode);
        view.ui.wizard.advance().unwrap();
        view.ui.wizard.advance().unwrap();
        assert!(view.ui.wizard.advance().is_err());
        assert!(!view.ui.apply_wizard_intent().is_ok());
        view.ui
            .wizard
            .select_scenario(ScenarioId::GenesisPhototroph);
        assert_eq!(view.ui.wizard.step, WizardStep::WorldConfig);
        view.ui.wizard.active_config_field = Some(ConfigField::Seed);
        view.ui.wizard.draft.seed.clear();
        send_key(view, window, cx, "7", Modifiers::none());
        send_key(view, window, cx, "x", Modifiers::none());
        assert_eq!(view.ui.wizard.draft.seed, "7");
        send_key(view, window, cx, "escape", Modifiers::none());
        assert_eq!(view.ui.overlay, Overlay::None);
        assert_eq!(view.ui.wizard.active_config_field, None);

        // Tab focus model cycles visible regions.
        assert_eq!(view.ui.focus.focused(), FocusRegion::Viewport);
        send_key(view, window, cx, "tab", Modifiers::none());
        assert_eq!(view.ui.focus.focused(), FocusRegion::TopBar);
        send_key(
            view,
            window,
            cx,
            "tab",
            Modifiers {
                shift: true,
                ..Modifiers::none()
            },
        );
        assert_eq!(view.ui.focus.focused(), FocusRegion::Viewport);

        // Palette actions route through explicit simulation/UI methods.
        view.invoke_palette_action(PaletteAction::TogglePanel(PanelId::GenomeViewer), cx);
        assert!(view.ui.layout.is_collapsed(PanelId::GenomeViewer));
        view.invoke_palette_action(
            PaletteAction::SetColorMode(CellColorMode::EnergyRawEmax),
            cx,
        );
        assert_eq!(view.color_mode, CellColorMode::EnergyRawEmax);
        assert_eq!(view.ui.visual.color_mode, CellColorMode::EnergyRawEmax);
        assert_eq!(
            view.shared.borrow().color_mode,
            CellColorMode::EnergyRawEmax
        );
        view.invoke_palette_action(PaletteAction::ToggleReducedMotion, cx);
        assert!(view.ui.visual.reduced_motion);
        assert_eq!(view.hud().alpha, 1.0);
        view.invoke_palette_action(PaletteAction::ResetLayout, cx);
        assert!(!view.ui.layout.is_collapsed(PanelId::GenomeViewer));
        view.invoke_palette_action(PaletteAction::ToggleOnboarding, cx);
        assert!(view.ui.onboarding.dismissed);
        view.invoke_palette_action(PaletteAction::ToggleOnboarding, cx);
        assert!(!view.ui.onboarding.dismissed);

        // Play through palette still goes through SimBridge (explicit command).
        view.invoke_palette_action(PaletteAction::TogglePlay, cx);
        let status = view.bridge.status();
        assert!(status.pending.starting || status.state == SimState::Running);
        assert_eq!(view.focus_indicator().region, FocusRegion::Viewport);
    });
    // All overlays render without panicking, including every wizard step.
    window.update(|view, _, cx| {
        view.ui.open_overlay(Overlay::CommandPalette);
        view.ui.palette.set_query("panel");
        cx.notify();
    });
    window.draw();
    window.update(|view, _, cx| {
        view.ui.open_overlay(Overlay::Settings);
        cx.notify();
    });
    window.draw();
    for step in WizardStep::ALL {
        window.update(|view, _, cx| {
            view.ui
                .wizard
                .select_scenario(ScenarioId::GenesisPhototroph);
            view.ui.wizard.goto_step(step);
            view.ui.open_overlay(Overlay::WorldWizard);
            cx.notify();
        });
        window.draw();
    }
    window.update(|view, _, cx| {
        view.ui.close_overlay();
        view.ui.language = Language::Ru;
        cx.notify();
    });
    window.draw();
    close_ux_desktop(&mut app, window);
}

const GAME_VIEW_FORBIDDEN_COPY: &[&str] = &[
    "SimFrameV1",
    "SimBridge",
    "GetCell",
    "GetCellVm",
    "GenomeRefV1",
    "PHN1",
    "palette v",
    "NO ANALYTICS QUERY IN V1",
    "UNAVAILABLE IN V1",
    "GPUI 0.3",
    "LOD",
    "α",
    "CPU ms",
    "SYNTHETIC DEMO",
    "HEADLESS CORE",
];

#[test]
fn game_view_copy_and_source_badges_hide_protocol_jargon_in_both_languages() {
    let game_keys = [
        "status.source.live_game",
        "status.source.synthetic_game",
        "status.bridge.no_connection_game",
        "statusbar.source_game",
        "statusbar.right_game",
        "timeline.summary_game",
        "viewport.title_game",
        "viewport.waiting_game",
        "viewport.target_game",
        "viewport.visible_game",
        "viewport.visual_game",
        "viewport.empty_notice_game",
        "viewport.pick_ready_game",
        "viewport.no_frame_game",
        "viewport.empty_frame_game",
        "viewport.field_available_game",
        "viewport.field_unavailable_game",
        "visual.mode.genome_hash_game",
        "visual.mode.phenotype_natural_game",
        "visual.mode.energy_raw_emax_game",
        "visual.mode.damage_vs_mutation_game",
        "visual.mode.observed_behavior_game",
        "visual.description_game",
        "visual.mode.phenotype_natural.desc_game",
        "inspector.no_frame_title_game",
        "inspector.no_frame_body_game",
        "inspector.empty_world_title_game",
        "inspector.empty_world_body_game",
        "inspector.no_selection_body_game",
        "inspector.selected_heading_game",
        "inspector.snapshot_bound_game",
        "inspector.section.selection_game",
        "inspector.section.camera_game",
        "inspector.section.visual_encoding_game",
        "inspector.summary.visual_encoding_game",
        "inspector.summary.game_hidden",
        "onboarding.game.observe.title",
        "onboarding.game.observe.body",
        "onboarding.game.control.title",
        "onboarding.game.control.body",
        "onboarding.game.trace.title",
        "onboarding.game.trace.body",
        "onboarding.game.checkpoint.title",
        "onboarding.game.checkpoint.body",
        "onboarding.game.genome_lab.title",
        "onboarding.game.genome_lab.body",
        "onboarding.game.environment.title",
        "onboarding.game.environment.body",
        "dev_mode.badge_aria",
        "a11y.platform_tree_game",
    ];
    for language in Language::ALL {
        for key in game_keys {
            let text = tr(language, key);
            assert!(!text.contains("⟦missing:"), "{key} missing in {language:?}");
            assert!(
                !text.contains("⟦EN fallback:"),
                "{key} untranslated in {language:?}"
            );
            let lower = text.to_lowercase();
            for token in GAME_VIEW_FORBIDDEN_COPY {
                let token_lower = token.to_lowercase();
                assert!(
                    !lower.contains(&token_lower),
                    "{language:?} game key {key} leaked {token:?}: {text}"
                );
            }
        }
        // The technical catalog keys still exist for Dev Mode.
        assert!(tr(language, "statusbar.source").contains("SimFrameV1"));
        assert!(tr(language, "debugger.v2.query").contains("GetCell"));
        assert!(tr(language, "inspector.unavailable_title").contains("V1"));
    }

    let (mut app, mut window) = open_ux_desktop();
    window.update(|view, _window, _cx| {
        let mut status = view.bridge.status();
        for language in Language::ALL {
            let synthetic_game = VitageneDesktop::source_visual_for_mode(language, false, &status);
            let synthetic_dev = VitageneDesktop::source_visual_for_mode(language, true, &status);
            assert_eq!(
                synthetic_game.text,
                tr(language, "status.source.synthetic_game")
            );
            assert_eq!(synthetic_dev.text, tr(language, "status.source.synthetic"));
        }
        let synthetic_dev = VitageneDesktop::source_visual_for_mode(Language::En, true, &status);
        assert!(synthetic_dev.text.contains("SYNTHETIC DEMO"));

        status.source_label = "VITAGENE SCHEDULER · HEADLESS CORE";
        let live_game = VitageneDesktop::source_visual_for_mode(Language::En, false, &status);
        assert_eq!(live_game.text, "Live");
        assert!(!live_game.text.contains("HEADLESS CORE"));
        let live_dev = VitageneDesktop::source_visual_for_mode(Language::En, true, &status);
        assert!(live_dev.text.contains("HEADLESS CORE"));
        let live_game_ru = VitageneDesktop::source_visual_for_mode(Language::Ru, false, &status);
        assert_eq!(
            live_game_ru.text,
            tr(Language::Ru, "status.source.live_game")
        );
    });
    window.draw();
    close_ux_desktop(&mut app, window);
}

#[test]
fn desktop_dev_mode_f3_settings_and_palette_toggle_without_bridge_commands() {
    let (mut app, mut window) = open_ux_desktop();
    window.update(|view, window, cx| {
        window.focus(&view.focus_handle, cx);
        assert!(!view.ui.visual.dev_mode, "Game View is default");
        let before = view.bridge.status();

        send_key(view, window, cx, "f3", Modifiers::none());
        assert!(view.ui.visual.dev_mode);
        assert!(view.ui.persist_local().contains("dev_mode=true\n"));
        assert_eq!(view.bridge.status(), before);

        // F3 toggles back to Game View without simulation commands.
        send_key(view, window, cx, "f3", Modifiers::none());
        assert!(!view.ui.visual.dev_mode);
        assert!(view.ui.persist_local().contains("dev_mode=false\n"));
        assert_eq!(view.bridge.status(), before);

        // Command Palette action toggles and persists too.
        view.invoke_palette_action(PaletteAction::ToggleDevMode, cx);
        assert!(view.ui.visual.dev_mode);
        assert_eq!(view.bridge.status(), before);
        view.toggle_dev_mode(cx);
        assert!(!view.ui.visual.dev_mode);

        // Settings toggle callback shares the same session-only path.
        view.open_settings(cx);
        view.toggle_dev_mode(cx);
        assert!(view.ui.visual.dev_mode);
        let saved = view.ui.persist_local();
        let mut restored = UiSession::new(Language::En);
        restored.restore_local(&saved).expect("dev mode roundtrip");
        assert!(restored.visual.dev_mode);
        view.toggle_dev_mode(cx);
        assert_eq!(view.bridge.status(), before);
    });
    window.draw();
    window.update(|view, _, cx| {
        view.ui.language = Language::Ru;
        view.ui.visual.dev_mode = false;
        cx.notify();
    });
    window.draw();
    close_ux_desktop(&mut app, window);
}

#[test]
fn telemetry_has_one_canonical_status_bar_block_and_no_timeline_summary_duplication() {
    for language in Language::ALL {
        let status_right = tr(language, "statusbar.right_game");
        let upper_status = status_right.to_uppercase();
        assert!(status_right.contains("{}"));
        let tick = match language {
            Language::En => "TICK",
            Language::Ru => "ТИК",
        };
        assert!(status_right.starts_with(tick), "{status_right}");
        assert!(
            status_right.contains("CELLS") || status_right.contains("КЛЕТКИ"),
            "{status_right}"
        );
        for duplicate in [
            "STATE",
            "POPULATION",
            "НАСЕЛЕНИЕ",
            "VISIBLE",
            "ВИДИМО",
            "SPEED",
            "LOD",
            "CPU",
        ] {
            assert!(
                !upper_status.contains(duplicate),
                "{language:?} statusbar.right_game duplicates {duplicate}: {status_right}"
            );
        }
        let summary = tr(language, "timeline.summary_game");
        let upper_summary = summary.to_uppercase();
        assert!(!summary.contains("{}"), "self-contained hint: {summary}");
        for duplicate in [
            "TICK",
            "ТИК ",
            "CELLS",
            "STATE",
            "FRAME SUMMARY",
            "SIMFRAMEV1",
            "SPEED",
            "FPS",
        ] {
            assert!(
                !upper_summary.contains(duplicate),
                "{language:?} timeline.summary_game repeats {duplicate}: {summary}"
            );
        }
        let title = tr(language, "panel.timeline");
        assert!(
            !title.to_uppercase().contains("FRAME SUMMARY")
                && !title.to_uppercase().contains("SIMFRAMEV1"),
            "timeline title must stay human-readable: {title}"
        );
        assert_eq!(
            title,
            if language == Language::En {
                "Population"
            } else {
                "Популяция"
            }
        );
    }
}

#[test]
fn viewport_controls_palette_i18n_and_transient_state() {
    let layout = PanelLayout::default();
    let context = PaletteContext::new(SimState::Paused, true, false, true, false);
    for language in Language::ALL {
        let entries = build_palette_entries(context, &layout, language);
        let controls = entries
            .iter()
            .find(|entry| entry.id == "settings.controls")
            .unwrap_or_else(|| panic!("missing settings.controls in {language:?}"));
        assert_eq!(controls.action, Some(PaletteAction::OpenHelp));
        assert!(controls.is_executable());
        assert!(!controls.label.contains("⟦missing:"));
        assert!(!controls.label.contains("⟦EN fallback:"));
        let query = if language == Language::En {
            "controls"
        } else {
            "управление"
        };
        assert!(
            !filter_entries(&entries, query).is_empty(),
            "controls command must be searchable in {language:?}"
        );

        for key in [
            "controls.button",
            "controls.panel_label",
            "controls.panel_title",
            "controls.section.mouse",
            "controls.mouse.select",
            "controls.mouse.pan_zoom",
            "controls.mouse.space_pan",
            "controls.section.keyboard",
            "controls.keyboard.time",
            "controls.keyboard.view",
            "controls.keyboard.focus",
            "controls.keyboard.dev_mode",
            "controls.open_guide",
            "controls.open_guide_hint",
            "palette.action.controls",
            "viewport.controls_mouse",
            "viewport.controls_keys",
        ] {
            let en = tr(Language::En, key);
            let ru = tr(Language::Ru, key);
            assert!(!en.contains("⟦missing:"), "{key}");
            assert!(!ru.contains("⟦missing:"), "{key}");
            assert!(!ru.contains("⟦EN fallback:"), "{key}");
            assert_ne!(en, ru, "{key} must be localized");
        }
    }

    let (mut app, mut window) = open_ux_desktop();
    window.update(|view, window, cx| {
        window.focus(&view.focus_handle, cx);
        assert!(!view.viewport_controls_open);
        view.set_viewport_controls_open(true, cx);
        assert!(view.viewport_controls_open);
        assert!(
            !view.ui.persist_local().contains("viewport_controls"),
            "controls popover is transient and not serialized"
        );
        view.set_viewport_controls_open(false, cx);
        assert!(!view.viewport_controls_open);
    });
    window.draw();
    close_ux_desktop(&mut app, window);
}

#[test]
fn desktop_session_wizard_intent_and_onboarding_persist_without_bridge_commands() {
    let (mut app, mut window) = open_ux_desktop();
    window.update(|view, _window, cx| {
        let before_pending = view.bridge.status().pending_any();
        let before_state = view.bridge.status().state;
        view.ui.wizard.set_mode(GameMode::Observer);
        view.ui
            .wizard
            .select_scenario(ScenarioId::GenesisPhototroph);
        view.ui.wizard.goto_step(WizardStep::Review);
        let intent = view.ui.apply_wizard_intent().unwrap();
        assert_eq!(intent.mode, GameMode::Observer);
        assert!(intent.ui_local_only);
        assert!(view.ui.wizard.attempt_launch().is_ok());
        view.ui.onboarding.advance();
        view.ui.onboarding.dismiss();
        let persisted = view.ui.persist_local();
        let mut restored = UiSession::new(Language::En);
        restored.restore_local(&persisted).unwrap();
        assert_eq!(restored.onboarding.dismissed, view.ui.onboarding.dismissed);
        assert_eq!(restored.onboarding.current, view.ui.onboarding.current);
        assert_eq!(
            restored.session_intent.as_ref().unwrap().mode,
            GameMode::Observer
        );
        assert_eq!(
            restored.session_intent.as_ref().unwrap().scenario,
            ScenarioId::GenesisPhototroph
        );
        assert_eq!(view.bridge.status().pending_any(), before_pending);
        assert_eq!(view.bridge.status().state, before_state);
        cx.notify();
    });
    window.draw();
    close_ux_desktop(&mut app, window);
}

#[test]
fn rail_actions_are_glyph_icons_with_full_names_and_no_dead_wls_buttons() {
    let expected = [
        ("rail-genome-lab", "rail.genome_lab", Overlay::GenomeLab),
        ("rail-checkpoints", "rail.checkpoints", Overlay::Checkpoints),
        ("rail-timeline", "rail.timeline", Overlay::Timeline),
        (
            "rail-world-browser",
            "rail.world_browser",
            Overlay::WorldBrowser,
        ),
        (
            "rail-interventions",
            "rail.interventions",
            Overlay::Interventions,
        ),
        ("rail-ai-activity", "rail.ai_activity", Overlay::AiActivity),
        ("rail-nexus", "rail.nexus", Overlay::Nexus),
    ];
    assert_eq!(RailAction::ALL.len(), expected.len());
    let mut seen_overlays = std::collections::BTreeSet::new();
    for (action, (id, label_key, overlay)) in RailAction::ALL.into_iter().zip(expected) {
        assert_eq!(action.id(), id);
        assert_eq!(action.label_key(), label_key);
        assert_eq!(action.overlay(), overlay);
        assert!(
            seen_overlays.insert(format!("{overlay:?}")),
            "duplicate rail overlay target for {id}"
        );
        let glyph = action.glyph();
        assert_eq!(glyph.chars().count(), 1, "compact icon glyph for {id}");
        assert!(!glyph.chars().any(char::is_whitespace));
        assert!(!["W", "L", "S"].contains(&glyph));
        let en = tr(Language::En, label_key);
        let ru = tr(Language::Ru, label_key);
        assert!(!en.contains("⟦missing:") && !ru.contains("⟦missing:"));
        assert_ne!(en, ru);
        assert_ne!(en, glyph);
        assert_ne!(ru, glyph);
        assert!(!["W", "L", "S"].contains(&en.as_str()));
        assert!(!["W", "L", "S"].contains(&ru.as_str()));
        assert!(en.chars().count() > glyph.chars().count());
        assert!(ru.chars().count() > glyph.chars().count());
    }
    // No leftover decorative W/L/S placeholders in the rail action catalog.
    for legacy in ["W", "L", "S"] {
        assert!(
            RailAction::ALL
                .iter()
                .all(|action| action.glyph() != legacy),
            "legacy decorative rail button {legacy} must be removed"
        );
    }
}

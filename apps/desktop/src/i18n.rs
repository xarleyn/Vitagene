//! Deterministic string catalog for the Vitagene desktop UI.
//!
//! Rules (`docs/06-interface-gpui.md` §6.9):
//! - EN is the default language, RU is the second catalog;
//! - ISA mnemonics, stable IDs and units (`u`, `E`, `Q16.16`, `raw`, `Hz`)
//!   are never translated;
//! - an unknown key returns an explicit `⟦missing:key⟧` marker instead of
//!   silently falling back to raw key text;
//! - a key present in EN but missing from RU falls back to EN with an explicit
//!   `⟦EN fallback:key⟧` marker so catalog drift is visible in tests/UI;
//! - user-provided strings are sanitized before display.

/// UI language. Kept UI-local; never sent to the simulation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Language {
    #[default]
    En,
    Ru,
}

impl Language {
    pub const ALL: [Language; 2] = [Language::En, Language::Ru];

    /// Stable language code (also used by local session serialization).
    pub const fn code(self) -> &'static str {
        match self {
            Language::En => "en",
            Language::Ru => "ru",
        }
    }

    /// Endonym shown in the language picker (not translated).
    pub const fn endonym(self) -> &'static str {
        match self {
            Language::En => "English",
            Language::Ru => "Русский",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "en" => Some(Language::En),
            "ru" => Some(Language::Ru),
            _ => None,
        }
    }
}

/// Canonical ISA v1 mnemonics in opcode order (`docs/isa-v1.md` §2). These
/// tokens are deliberately untranslated in every language.
pub const ISA_V1_MNEMONICS: [&str; 45] = [
    "ADD",
    "SUB",
    "MUL",
    "DIV",
    "MIN",
    "MAX",
    "CMP",
    "AND",
    "OR",
    "NOT",
    "JMP",
    "JEQ",
    "JNE",
    "JLT",
    "JGE",
    "SKIP",
    "HALT",
    "LOAD",
    "STORE",
    "INC",
    "DEC",
    "SENSE",
    "SCAN",
    "GRADIENT",
    "MOVE",
    "ROTATE",
    "THRUST",
    "ABSORB",
    "SYNTHESIZE",
    "CONVERT",
    "EMIT",
    "RECEIVE",
    "ATTACH",
    "DETACH",
    "TRANSFER",
    "REPLICATE",
    "DIVIDE",
    "EXPRESS",
    "SILENCE",
    "REPAIR",
    "REINFORCE",
    "DIGEST",
    "PUNCTURE",
    "EXCHANGE",
    "INTEGRATE",
];

/// Sanitizes UI/user strings before display: control characters are replaced
/// with a visible middle dot so terminal/UI chrome cannot be spoofed.
pub fn sanitize_display(input: &str) -> String {
    input
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '\u{202e}' | '\u{2066}' | '\u{2069}') {
                '·'
            } else {
                ch
            }
        })
        .collect()
}

pub const CATALOG_EN: &[(&str, &str)] = &[
    // Common / settings
    ("common.back", "BACK"),
    ("common.next", "NEXT"),
    ("common.cancel", "CANCEL"),
    ("common.close", "CLOSE"),
    ("common.reset", "RESET"),
    ("common.apply", "APPLY"),
    ("common.dismiss", "DISMISS"),
    ("common.continue", "CONTINUE"),
    ("common.unavailable", "UNAVAILABLE"),
    ("common.available", "AVAILABLE"),
    ("common.on", "ON"),
    ("common.off", "OFF"),
    ("common.enabled", "enabled"),
    ("common.disabled", "disabled"),
    ("common.recommended", "Recommended"),
    ("common.step", "STEP"),
    ("common.of", "of"),
    ("language.en", "English"),
    ("language.ru", "Русский"),
    // Units: never translated (same values in both catalogs).
    ("unit.E", "E"),
    ("unit.u", "u"),
    ("unit.raw", "raw"),
    ("unit.q16_16", "Q16.16"),
    ("unit.hz", "Hz"),
    ("unit.ticks", "ticks"),
    ("unit.cells", "cells"),
    ("unit.bonds", "bonds"),
    // Top bar
    ("app.subtitle", "ARTIFICIAL LIFE SANDBOX"),
    ("top.world", "WORLD"),
    ("top.epoch", "EPOCH"),
    ("top.tick", "TICK"),
    ("top.mode", "MODE"),
    ("top.state", "STATE"),
    ("btn.new_world", "NEW WORLD"),
    ("btn.palette", "COMMANDS"),
    ("btn.settings", "SETTINGS"),
    ("btn.guide", "GUIDE"),
    // Left rail
    ("rail.world", "World viewport"),
    ("rail.genome", "Genome viewer"),
    ("rail.lab", "Evolution lab"),
    ("rail.analytics", "Analytics (Unavailable in v1)"),
    ("rail.settings", "Settings"),
    // Panels
    ("panel.inspector", "INSPECTOR"),
    (
        "panel.timeline",
        "POPULATION · FRAME SUMMARY (CELLS/BONDS) · SIMFRAMEV1",
    ),
    ("panel.genome_viewer", "GENOME VIEWER · READ-ONLY"),
    ("panel.live_debugger", "LIVE DEBUGGER · SELECTED CELL"),
    ("panel.visual_encoding", "VISUAL ENCODING · UI-LOCAL"),
    ("panel.onboarding", "GUIDED TOUR"),
    ("panel.camera", "CAMERA · LOCAL VIEW"),
    ("focus.viewport", "Viewport"),
    ("focus.top_bar", "Top bar"),
    ("focus.left_rail", "Left rail"),
    ("focus.timeline", "Timeline"),
    ("focus.inspector", "Inspector"),
    ("focus.onboarding", "Onboarding"),
    ("focus.overlay", "Overlay"),
    ("visual.mode.genome_hash", "GENOME HASH"),
    ("visual.mode.energy_raw_emax", "ENERGY raw / E_max"),
    ("visual.mode.damage_vs_mutation", "DAMAGE vs MUTATION"),
    ("visual.mode.observed_behavior", "OBSERVED BEHAVIOR"),
    // Viewport chrome
    ("viewport.title", "WORLD VIEWPORT · SIMBRIDGE PROTOCOL"),
    (
        "viewport.waiting",
        "WAITING FOR FIRST SimFrameV1 FULL FRAME…",
    ),
    (
        "viewport.controls_mouse",
        "LMB click — select · Ctrl+LMB — deselect cell · Space+drag / MMB drag — pan · wheel — zoom to cursor · Ctrl+wheel — fine zoom",
    ),
    (
        "viewport.controls_keys",
        "F — focus selection · Home — fit world · 0 — reset zoom · Esc — clear selection · Arrows — pan · Space — play/pause · Tab — focus next · Ctrl+Shift+P — commands · F1 — guide",
    ),
    (
        "viewport.field_unavailable",
        "◇ FIELD OVERLAYS UNAVAILABLE · see inspector",
    ),
    ("viewport.zoom", "ZOOM"),
    ("viewport.visible", "VISIBLE"),
    ("viewport.visual", "VISUAL"),
    ("viewport.no_frame", "NO FRAME · PICKING UNAVAILABLE"),
    (
        "viewport.empty_frame",
        "EMPTY FRAME · 0 CELLS · NOTHING TO PICK",
    ),
    ("viewport.hover_cell", "HOVER · CELL"),
    ("viewport.click_select", "CLICK TO SELECT"),
    (
        "viewport.pick_ready",
        "PICKING READY · CPU INDEX · DETERMINISTIC TIE-BREAK",
    ),
    (
        "viewport.source_synthetic",
        "SYNTHETIC DEMO · SIMBRIDGE PROTOCOL · FALLBACK",
    ),
    ("viewport.source_live", "LIVE · SimFrameV1 FULL"),
    ("viewport.frame_gap", "FRAME GAP · frames"),
    ("viewport.resync", "RESYNC KEYFRAME"),
    (
        "viewport.empty_notice",
        "◇ EMPTY FRAME · SimFrameV1 has 0 cells · nothing to pick or inspect",
    ),
    (
        "viewport.target",
        "Full SimFrameV1 @ {} Hz target · α {:.2}",
    ),
    ("inspector.energy", "Energy"),
    ("inspector.position", "Position"),
    ("inspector.position_raw", "Position raw"),
    ("inspector.radius", "Radius"),
    ("inspector.velocity", "Velocity"),
    ("inspector.velocity_raw", "Velocity raw"),
    ("inspector.query", "Query"),
    ("inspector.genome_ref", "Genome ref"),
    ("inspector.integrity", "Integrity (Q16.16)"),
    ("inspector.age", "Age"),
    ("inspector.birth_depth", "Birth depth"),
    ("inspector.orientation", "Orientation"),
    ("inspector.phenotype", "Phenotype"),
    ("inspector.bonds_getcell", "Bonds (GetCell)"),
    ("inspector.omitted", "Omitted v1 data"),
    ("inspector.kind_flags", "Kind / visual flags"),
    ("inspector.phenotype_render", "Phenotype color / render"),
    ("inspector.bonds_frame", "Bonds (frame snapshot)"),
    ("inspector.view_lod", "View LOD"),
    ("inspector.unavailable_gaps", "Unavailable (v1 gaps)"),
    ("inspector.snapshot", "SNAPSHOT"),
    ("inspector.focus_button", "FOCUS [F]"),
    ("inspector.clear_button", "CLEAR [ESC]"),
    ("inspector.unavailable_title", "UNAVAILABLE IN V1"),
    (
        "inspector.unavailable_note",
        "Not zero: select a cell for GetCell (genome ref, integrity, age, birth depth, bonds); GetCellVm/trace/organism are not in v1.",
    ),
    ("inspector.cell", "CELL"),
    ("inspector.unavailable_short", "Unavailable"),
    (
        "inspector.genome_unavailable",
        "Unavailable (GetCell pending/stale)",
    ),
    ("inspector.not_tracked", "raw {} · not tracked in v1"),
    ("inspector.not_evaluated", "raw {} · not evaluated in v1"),
    ("inspector.alive", "alive in current frame"),
    ("inspector.not_present", "NOT PRESENT in current frame"),
    ("inspector.no_current_frame", "no current frame"),
    ("inspector.matches_live", "matches live frame"),
    ("inspector.cached", "periodic refresh in background"),
    ("genome.digest", "Genome digest"),
    ("genome.isa_vgen", "ISA / VGEN"),
    ("genome.pending", "pending…"),
    ("genome.vgen_bytes", "VGEN bytes"),
    ("genome.raw_hex", "Raw hex"),
    ("genome.disassembly", "Disassembly"),
    (
        "genome.select_hint",
        "Select a cell: GetCell provides GenomeRefV1; GetGenome/DisassembleGenome then load the read-only view.",
    ),
    (
        "genome.showing_instructions",
        "showing first {} of {} instructions",
    ),
    ("genome.bytes", "{} bytes"),
    ("debugger.selected_cell", "Selected cell"),
    ("debugger.cell", "cell"),
    ("debugger.none", "none"),
    ("debugger.trace_mode", "Trace mode"),
    ("debugger.clear_trace", "CLEAR TRACE"),
    ("debugger.trace", "Trace"),
    (
        "debugger.trace_off_note",
        "Trace off: no SubscribeTrace subscription; unobserved cells keep VM trace_capacity = 0.",
    ),
    (
        "debugger.entries_empty",
        "No committed trace entries yet (trace is captured only at completed tick boundaries).",
    ),
    ("debugger.entries_count", "Trace entries ({})"),
    ("debugger.showing_entries", "showing first {} of {} entries"),
    ("debugger.breakpoints", "Breakpoints"),
    ("debugger.clear_bps", "CLEAR BPS"),
    (
        "debugger.no_bps",
        "No breakpoints (all 7 v1 kinds are cell-scoped).",
    ),
    ("debugger.remove", "REMOVE"),
    ("debugger.unavailable_v1", "UNAVAILABLE IN V1"),
    (
        "debugger.note",
        "Observation is non-mutating; breakpoints pause only on the boundary of a completed base tick (Step stop_reason = Breakpoint).",
    ),
    (
        "debugger.subscription_off",
        "off · scheduler trace_capacity = 0",
    ),
    (
        "debugger.subscription_pending",
        "no subscription (select a cell; pending…)",
    ),
    (
        "debugger.trace_dropped",
        "TRACE DROPPED · sub {} · total dropped {} · oldest available seq {}",
    ),
    (
        "debugger.breakpoint_hit",
        "BREAKPOINT HIT · bp #{} · cell {} · gene {} · ip {} · tick {}",
    ),
    ("visual.mode_label", "Mode"),
    ("visual.palette_pattern", "Palette / pattern"),
    ("visual.secondary", "Secondary channel"),
    ("visual.unavailable_reason", "Unavailable reason"),
    ("visual.selected_cell", "Selected cell"),
    (
        "visual.no_selection_hint",
        "none — click a cell to compute its visual style",
    ),
    ("visual.lifecycle", "Lifecycle status"),
    ("visual.field_overlays", "FIELD OVERLAYS · LIMIT 1–2"),
    ("visual.bonds", "BONDS · SIGNALS · TRANSPORT · {} bond(s)"),
    ("visual.available", "AVAILABLE"),
    ("visual.unavailable", "UNAVAILABLE"),
    // Timeline
    ("timeline.no_analytics", "NO ANALYTICS QUERY IN V1"),
    ("timeline.waiting", "WAITING FOR SimFrameV1 SUMMARY…"),
    ("timeline.play", "PLAY [SPACE]"),
    ("timeline.pause", "PAUSE [SPACE]"),
    ("timeline.step", "STEP +1"),
    ("timeline.speed", "SPEED"),
    // Inspector
    ("inspector.zoom", "Zoom"),
    ("inspector.center", "Center"),
    ("inspector.viewport", "Viewport"),
    ("inspector.alpha", "Alpha"),
    ("inspector.fit_world", "FIT WORLD [HOME]"),
    ("inspector.reset_zoom", "ZOOM 1× [0]"),
    ("inspector.no_frame_title", "EMPTY · NO FRAME YET"),
    (
        "inspector.no_frame_body",
        "Waiting for the first SimFrameV1 frame — there are no cells to inspect.",
    ),
    ("inspector.empty_world_title", "EMPTY WORLD · 0 CELLS"),
    (
        "inspector.empty_world_body",
        "The current SimFrameV1 has no cells; nothing can be selected in the inspector.",
    ),
    ("inspector.no_selection_title", "No selection"),
    (
        "inspector.no_selection_body",
        "Click a cell in the viewport — the inspector shows its SimFrameV1 snapshot cell and committed GetCell details.",
    ),
    // Inspector collapsible sections
    ("inspector.expand_all", "EXPAND ALL"),
    ("inspector.collapse_all", "COLLAPSE ALL"),
    ("inspector.section.expanded", "EXPANDED"),
    ("inspector.section.collapsed", "COLLAPSED"),
    (
        "inspector.section.keyboard_hint",
        "Tab — focus regions · ↑/↓ select section · Enter expand/collapse",
    ),
    ("inspector.section.selection", "SELECTION DETAILS"),
    ("inspector.section.getcell", "GETCELL · CELLDETAILSV1"),
    ("inspector.section.simframe", "SIMFRAMEV1 · FRAME CELL"),
    ("inspector.section.camera", "CAMERA · LOCAL VIEW"),
    (
        "inspector.section.frame_source",
        "FRAME SOURCE · HOST / STATUS",
    ),
    (
        "inspector.section.visual_encoding",
        "VISUAL ENCODING · UI-LOCAL",
    ),
    (
        "inspector.section.field_overlays",
        "FIELD OVERLAYS · LIMIT 1–2",
    ),
    ("inspector.section.bonds", "BONDS · SIGNALS · TRANSPORT"),
    (
        "inspector.section.genome_viewer",
        "GENOME VIEWER · READ-ONLY",
    ),
    (
        "inspector.section.live_debugger",
        "LIVE DEBUGGER · SELECTED CELL",
    ),
    ("inspector.section.unavailable", "UNAVAILABLE IN V1"),
    ("inspector.summary.selection", "{} metrics · energy {} E"),
    (
        "inspector.summary.getcell_live",
        "live snapshot · {} fields",
    ),
    (
        "inspector.summary.getcell_cached",
        "cached snapshot · {} fields",
    ),
    (
        "inspector.summary.getcell_pending",
        "query in flight · attempt {}/{}",
    ),
    ("inspector.summary.getcell_error", "error · frame data only"),
    (
        "inspector.summary.getcell_unavailable",
        "not available · frame data only",
    ),
    (
        "inspector.summary.simframe",
        "kind {} · flags 0x{} · {} bond(s)",
    ),
    ("inspector.summary.camera", "zoom {}× · center x {}, y {}"),
    ("inspector.summary.frame_source", "{} · {} live cells"),
    ("inspector.host.real", "REAL SCHEDULER HOST"),
    ("inspector.host.synthetic", "SYNTHETIC DEMO FALLBACK"),
    ("inspector.summary.visual_encoding", "{} · palette v{}"),
    (
        "inspector.summary.field_overlays",
        "{} · {} layer(s) · limit {}/{}",
    ),
    ("inspector.summary.bonds", "{} bond(s) · {}/{} channels"),
    ("inspector.summary.genome_loaded", "{} instr · digest {}"),
    ("inspector.summary.genome_none", "no genome loaded"),
    (
        "inspector.summary.live_debugger",
        "{} · {} entries · {} breakpoints",
    ),
    ("inspector.summary.unavailable", "{} unavailable item(s)"),
    // Onboarding
    (
        "onboarding.title",
        "GUIDED TOUR · UI GUIDANCE ONLY · NO SIMULATION SIDE EFFECTS",
    ),
    ("onboarding.progress", "STEP"),
    ("onboarding.prev", "PREV"),
    ("onboarding.next", "NEXT"),
    ("onboarding.dismiss", "DISMISS"),
    ("onboarding.reopen", "REOPEN TOUR"),
    ("onboarding.reset", "RESET TOUR"),
    ("onboarding.done", "TOUR COMPLETE · UI-LOCAL PROGRESS SAVED"),
    (
        "onboarding.note",
        "Onboarding only opens UI panels and explains existing commands; it never rigs cells, spawns bonuses or claims the simulation is an AI.",
    ),
    ("onboarding.step.observe.title", "1 · Launch & observe"),
    (
        "onboarding.step.observe.body",
        "Open genesis_phototroph.json (headless CLI today; desktop attaches to the default Genesis G0 host). Play/Pause/Step/SetSpeed only schedule real time. Select a cell for GetCell/GetGenome; observation never changes the world.",
    ),
    (
        "onboarding.step.control.title",
        "2 · Control experiment: starvation",
    ),
    (
        "onboarding.step.control.body",
        "dark_starvation.json demonstrates MaintenanceUnpaid, detritus return and a closed mass audit at the CLI. Launching a new world from this desktop shell is unavailable until a world-creation command exists; the UI shows that honestly.",
    ),
    ("onboarding.step.trace.title", "3 · Trace & breakpoints"),
    (
        "onboarding.step.trace.body",
        "Open Live Debugger for the selected cell, enable Trace (Off by default), add one of the 7 cell-scoped breakpoint kinds. Breakpoints pause only at a completed tick boundary; missing v1 DTO rows are shown as Unavailable.",
    ),
    (
        "onboarding.step.checkpoint.title",
        "4 · Checkpoint & branch",
    ),
    (
        "onboarding.step.checkpoint.body",
        "Protocol v1 defines Save/Restore/Fork. Open the Checkpoints / Timeline panel (left rail C, Ctrl+Shift+K, or command palette) to save, restore and fork through the host repository; unavailable persistence is reported honestly.",
    ),
    ("onboarding.step.genome_lab.title", "5 · Genome Lab"),
    (
        "onboarding.step.genome_lab.body",
        "Genome Viewer is read-only (GetGenome/DisassembleGenome). Genome Lab (Ctrl+Shift+G) provides a local draft editor, validation report, inferred compare and isolated VM-only sandbox; live world apply stays unavailable until protocol v2 transport/host execution (VIT-65). Nothing edits a live genome from this UI.",
    ),
    (
        "onboarding.step.environment.title",
        "6 · Environment & interventions",
    ),
    (
        "onboarding.step.environment.body",
        "God Mode environment edits and genome injection are not in wire v1 (reserved commands) and v2 intervention execution/sidecar is still pending. They stay Unavailable; there are no hidden mutation hooks.",
    ),
    // Modes
    (
        "mode.genesis.desc",
        "Launch a minimal world with simple cells and watch life emerge.",
    ),
    (
        "mode.genesis.status",
        "Partial: default G0 world, time control and observation exist; full evolution depends on stages 4+; mutations are disabled in the default scenario.",
    ),
    (
        "mode.god_mode.desc",
        "Freely control environmental conditions.",
    ),
    (
        "mode.god_mode.status",
        "Blocked: wire v1 has no EditEnvironment; v2 DTOs exist but host execution, policy and provenance sidecar are pending (VIT-18/VIT-42/VIT-53).",
    ),
    (
        "mode.evolution_lab.desc",
        "Experiments with genomes, mutations and GeneVM debugging.",
    ),
    (
        "mode.evolution_lab.status",
        "Partial: v1 provides read-only GetGenome/DisassembleGenome, trace and breakpoints; editable drafts, apply, compare and sandbox are backlog (VIT-44/VIT-56).",
    ),
    (
        "mode.survival.desc",
        "Create an organism that survives a hostile environment.",
    ),
    (
        "mode.survival.status",
        "Partial: scenario fields can describe stress, but organism creation and genome apply are not implemented in this shell.",
    ),
    (
        "mode.arena.desc",
        "Compare artificially created organisms in competition.",
    ),
    (
        "mode.arena.status",
        "Blocked: scenario v1 has one genome per run; mixed-genome starts need InjectGenome or multi-founder support, which is not available.",
    ),
    (
        "mode.directed_evolution.desc",
        "Artificial selection by player-specified traits.",
    ),
    (
        "mode.directed_evolution.status",
        "Blocked: wire v1 has no SelectionOrigin, selection/removal commands or batch runner (VIT-54/VIT-18).",
    ),
    (
        "mode.ecosystem.desc",
        "Create a sustainable self-maintaining ecosystem.",
    ),
    (
        "mode.ecosystem.status",
        "Blocked: stage 6 predation/parasitism/symbiosis and food-cycle mechanics are still in progress (VIT-55/VIT-63).",
    ),
    (
        "mode.observer.desc",
        "Fully autonomous world development without intervention.",
    ),
    (
        "mode.observer.status",
        "Partial: observation and time control exist; GetAnalytics/GetMilestones/GetField/GetLineage are unavailable in v1 (VIT-54/VIT-46).",
    ),
    (
        "mode.multiverse.desc",
        "Parallel evolution of multiple worlds with result comparison.",
    ),
    (
        "mode.multiverse.status",
        "Blocked: desktop shell attaches to one host and has no multi-world launcher or comparison UI yet; batch comparison belongs to Research Grid/World Browser backlog.",
    ),
    // Scenarios (ids/filenames stay untranslated)
    (
        "scenario.genesis_phototroph.desc",
        "Genesis G0 phototroph baseline: 32×32 cells, seed 42, 8 founders, mutations off.",
    ),
    (
        "scenario.dark_starvation.desc",
        "Dark starvation control: zero light and nutrients, seed 7, 8 founders — teaches MaintenanceUnpaid and closed audits.",
    ),
    (
        "scenario.s1_light_gradient.desc",
        "S1 light gradient 0.1..1.0 across X; G0 control group, 512×512 world.",
    ),
    (
        "scenario.s1_light_gradient_g1.desc",
        "S1 light gradient 0.1..1.0 across X; G1 dark-response control group, 512×512 world.",
    ),
    (
        "scenario.s2_patchy_nutrients.desc",
        "S2 patchy nutrients: 32 deterministic patches; G0, 512×512 world.",
    ),
    (
        "scenario.s2_uniform_control.desc",
        "S2 uniform control: equal total nutrient mass; G0, 512×512 world.",
    ),
    (
        "scenario.s3_periodic_stress.desc",
        "S3 periodic light stress: 600-tick cycle (480 bright / 120 dark); G0.",
    ),
    // Wizard
    ("wizard.title", "NEW WORLD · MODE → SCENARIO → WORLDCONFIG"),
    ("wizard.step_mode", "MODE"),
    ("wizard.step_scenario", "SCENARIO"),
    ("wizard.step_config", "WORLDCONFIG"),
    ("wizard.step_review", "REVIEW"),
    (
        "wizard.mode_help",
        "Pick the session goal and permitted intervention contour. Mode is UI session policy: it is not part of world state/state_hash, adds no hidden mechanics and does not itself prove evolved provenance.",
    ),
    (
        "wizard.scenario_help",
        "Pick a named reproducible starter recipe. Mode and Scenario are independent: one mode can run on any scenario and a scenario never overrides the mode.",
    ),
    (
        "wizard.config_help",
        "Review/edit a draft of scenario fields as WorldConfig input. Editing the draft is UI-local and never mutates the running world.",
    ),
    (
        "wizard.review_help",
        "Confirm the three separate concepts: Mode (session policy), Scenario (starter recipe), WorldConfig (draft input).",
    ),
    ("wizard.mode_help_label", "MODE · SESSION POLICY"),
    ("wizard.scenario_help_label", "SCENARIO · STARTER RECIPE"),
    ("wizard.config_help_label", "WORLDCONFIG · DRAFT INPUT"),
    ("wizard.review_help_label", "REVIEW · HONEST AVAILABILITY"),
    ("wizard.honest_support", "Honest protocol/world support"),
    ("wizard.tool_availability", "Mode tool availability"),
    ("wizard.recommended", "Recommended scenario"),
    ("wizard.session_intent", "Session intent (UI-local only)"),
    ("wizard.apply_intent", "APPLY AS SESSION INTENT"),
    ("wizard.launch", "CREATE WORLD · UNAVAILABLE"),
    (
        "wizard.launch_unavailable_title",
        "WORLD CREATION UNAVAILABLE IN THIS BUILD",
    ),
    (
        "wizard.launch_unavailable_body",
        "Wire v1 and SimBridge expose no CreateWorld/LaunchScenario command; the host attaches only to the fixed default Genesis G0 world. This wizard validates fields and stores UI-local session intent — it never fakes a new world, seed or scenario launch.",
    ),
    (
        "wizard.saved_intent",
        "Session intent saved (UI-local only; no world was created).",
    ),
    ("wizard.invalid", "Fix validation errors before continuing."),
    (
        "wizard.config_differs",
        "Draft differs from the scenario fixture.",
    ),
    (
        "wizard.config_matches",
        "Draft matches the scenario fixture.",
    ),
    ("wizard.field.seed", "Seed"),
    ("wizard.field.ticks", "Ticks"),
    ("wizard.field.initial_cells", "Initial cells"),
    ("wizard.field.width", "World width (cells)"),
    ("wizard.field.height", "World height (cells)"),
    ("wizard.field.mutation", "Mutations enabled"),
    ("wizard.field.mutation_rate", "Mutation rate (ppm)"),
    ("wizard.field.light", "Light q16"),
    ("wizard.field.nutrients", "Nutrients q16"),
    ("wizard.field.toxins", "Toxins q16"),
    ("wizard.field.temperature", "Temperature q16"),
    ("wizard.error.empty", "Field is required."),
    ("wizard.error.unsigned", "Must be an unsigned integer."),
    ("wizard.error.positive", "Must be greater than zero."),
    ("wizard.error.integer", "Must be a signed 32-bit integer."),
    (
        "wizard.error.mutation_rate",
        "Mutations enabled requires mutation_rate_ppm > 0.",
    ),
    (
        "tool.time_control",
        "Time control (Play/Pause/Step/CancelStep/SetSpeed)",
    ),
    (
        "tool.observation",
        "Observation (summary/cell/genome/disassembly)",
    ),
    ("tool.genome_read", "Read-only Genome Viewer"),
    ("tool.trace_debug", "Live trace & cell-scoped breakpoints"),
    (
        "tool.environment_edit",
        "Environment editing (EditEnvironment)",
    ),
    ("tool.genome_apply", "Genome draft apply (EditGenome)"),
    ("tool.genome_inject", "Genome injection (InjectGenome)"),
    ("tool.multi_genome", "Mixed-genome founders / Arena start"),
    ("tool.selection", "Directed selection / SelectionOrigin"),
    ("tool.analytics", "Analytics / lineage queries"),
    ("tool.multi_world", "Multi-world launch / comparison"),
    (
        "wizard.edit_hint",
        "Click a field, type digits (minus allowed for q16), Backspace to edit, Enter to finish. Draft edits stay UI-local.",
    ),
    ("wizard.current_mode", "Current mode"),
    ("wizard.current_scenario", "Current scenario"),
    ("wizard.go_back", "BACK TO EXISTING WORLD"),
    ("wizard.close", "CLOSE WIZARD"),
    // Settings
    ("settings.title", "SETTINGS · UI-LOCAL SESSION"),
    ("settings.language", "Language / Язык"),
    (
        "settings.language_help",
        "Switches all catalog-backed UI chrome immediately. ISA mnemonics, stable IDs and units (u, E, Q16.16, raw, Hz) stay untranslated.",
    ),
    ("settings.onboarding", "Guided tour"),
    (
        "settings.onboarding_help",
        "Onboarding guides existing UI tools without rigging the simulation. Progress, dismissal and current step live in the UI session only.",
    ),
    ("settings.layout", "Adaptive layout"),
    (
        "settings.layout_help",
        "Panels collapse/resize independently; layout is UI-local and never stored in the world, checkpoint or state_hash.",
    ),
    ("settings.layout_reset", "RESET LAYOUT"),
    ("settings.onboarding_reset", "RESET TOUR"),
    ("settings.visual", "Visual preferences"),
    ("settings.reduced_motion", "Reduced motion"),
    (
        "settings.reduced_motion_help",
        "Forces alpha = 1 and disables optional interpolation animation; static markers stay visible.",
    ),
    ("settings.scale", "UI scale %"),
    (
        "settings.scale_help",
        "Allowed range 75–200%; stored in the UI session only.",
    ),
    ("settings.a11y", "Accessibility"),
    (
        "settings.a11y_help",
        "Keyboard focus model, visible focus ring (2 px cyan, offset 2 px), 24×24 hit areas and non-color statuses are implemented in the desktop shell.",
    ),
    ("settings.accesskit", "AccessKit/platform tree"),
    ("settings.close", "CLOSE SETTINGS"),
    (
        "settings.world_untouched",
        "Settings never send simulation commands or modify world state.",
    ),
    // Palette
    ("palette.title", "COMMAND PALETTE"),
    (
        "palette.hint",
        "Type to filter · ↑/↓ select · Enter run · Esc close · ISA mnemonics, panels and unavailable actions are listed with reasons",
    ),
    (
        "palette.placeholder",
        "Search commands, panels, visual modes, ISA v1 mnemonics…",
    ),
    ("palette.no_matches", "No matching commands."),
    ("palette.group.action", "ACTION"),
    ("palette.group.panel", "PANEL"),
    ("palette.group.visual", "VISUAL MODE"),
    ("palette.group.settings", "SESSION / SETTINGS"),
    ("palette.group.reference", "ISA v1 REFERENCE"),
    ("palette.action.play", "Play"),
    ("palette.action.pause", "Pause"),
    ("palette.action.step", "Step one tick"),
    ("palette.action.fit_world", "Fit world to viewport"),
    ("palette.action.reset_zoom", "Reset zoom to 1×"),
    ("palette.action.new_world", "New world wizard…"),
    ("palette.action.open_settings", "Open settings…"),
    ("palette.action.toggle_onboarding", "Toggle guided tour"),
    ("palette.action.reset_layout", "Reset layout"),
    (
        "palette.action.reset_onboarding",
        "Reset onboarding progress",
    ),
    (
        "palette.action.toggle_reduced_motion",
        "Toggle reduced motion",
    ),
    ("palette.action.language_en", "Language: English"),
    ("palette.action.language_ru", "Язык: Русский"),
    ("palette.action.show_panel", "Show panel"),
    ("palette.action.hide_panel", "Hide panel"),
    (
        "palette.action.unavailable_edit_environment",
        "Edit environment (God Mode)",
    ),
    ("palette.action.unavailable_inject_genome", "Inject genome"),
    (
        "palette.action.unavailable_save_checkpoint",
        "Save checkpoint / fork branch",
    ),
    (
        "palette.action.unavailable_apply_genome",
        "Apply genome edit",
    ),
    (
        "palette.action.unavailable_analytics",
        "Open analytics / lineage",
    ),
    (
        "palette.reason.sim_state",
        "Unavailable in the current simulation state or while a command is pending.",
    ),
    (
        "palette.reason.reference_only",
        "Read-only ISA v1 reference entry — not an executable command.",
    ),
    (
        "palette.reference_detail",
        "ISA v1 mnemonic (untranslated) · see docs/isa-v1.md and Genome Viewer disassembly",
    ),
    // Unavailable reasons
    (
        "unavailable.world_create",
        "Unavailable: no CreateWorld/LaunchScenario command in wire v1/SimBridge; desktop attaches to the existing host world.",
    ),
    (
        "unavailable.edit_environment",
        "Unavailable: EditEnvironment is reserved in wire v1; v2 proposals/host execution and policy sidecar are pending.",
    ),
    (
        "unavailable.inject_genome",
        "Unavailable: InjectGenome is reserved in wire v1; v2 intervention execution is pending.",
    ),
    (
        "unavailable.edit_genome",
        "Unavailable: EditGenome is reserved in wire v1; Genome Editor apply is backlog.",
    ),
    (
        "unavailable.replace_genome",
        "Unavailable: ReplaceGenome is reserved in wire v1.",
    ),
    (
        "unavailable.multi_genome",
        "Unavailable: scenario v1 has one genome per run; mixed founders/multi-genome arena start is not supported.",
    ),
    (
        "unavailable.selection_origin",
        "Unavailable: SelectionOrigin is not in wire v1; provenance cannot be recorded yet.",
    ),
    (
        "unavailable.analytics",
        "Unavailable: GetAnalytics/GetMilestones/GetLineage do not exist in v1.",
    ),
    (
        "unavailable.field_query",
        "Unavailable: GetField does not exist in v1 and scheduler frames emit no field tiles.",
    ),
    (
        "unavailable.checkpoint_ui",
        "Unavailable as a direct palette action: use the Checkpoints / Timeline panel (Ctrl+Shift+K) to save, restore or fork.",
    ),
    (
        "unavailable.genome_apply",
        "Unavailable: protocol v2 intervention transport/host apply (VIT-65) is not wired; Genome Lab supports local draft/validation/compare/VM-only sandbox only.",
    ),
    (
        "unavailable.sandbox",
        "Unavailable: VM-only sandbox is not wired in this shell.",
    ),
    (
        "unavailable.ecosystem_mechanics",
        "Unavailable: stage 6 ecosystem mechanics are not complete.",
    ),
    (
        "unavailable.multi_world",
        "Unavailable: this desktop shell manages one attached host world; multi-world comparison is not available.",
    ),
    (
        "unavailable.not_wired_ui",
        "Unavailable: host/protocol support or UI wiring is pending for this action.",
    ),
    // Accessibility / AccessKit
    (
        "a11y.accesskit",
        "AccessKit: NOT WIRED in this build (honest spike state: no platform accessibility tree bridge or new dependency was added; keyboard/focus/non-color statuses are implemented in-app).",
    ),
    (
        "a11y.focus_ring",
        "Focus ring: 2 px cyan #4DE8FF, offset 2 px, always visible when keyboard focus moves.",
    ),
    (
        "a11y.non_color",
        "Statuses always carry glyph + text + border pattern; color is never the only channel.",
    ),
    ("a11y.status.running", "RUNNING"),
    ("a11y.status.paused", "PAUSED"),
    ("a11y.status.stepping", "STEPPING"),
    ("a11y.status.restoring", "RESTORING"),
    ("a11y.status.error", "ERROR"),
    ("a11y.status.intervention", "INTERVENTION"),
    ("a11y.status.replay", "REPLAY"),
    ("a11y.status.breakpoint", "BREAKPOINT"),
    ("a11y.status.unavailable", "UNAVAILABLE"),
    ("a11y.status.dead", "DEAD / NOT IN CURRENT FRAME"),
    // Genome Lab (VIT-70)
    ("lab.open_button", "OPEN GENOME LAB…"),
    ("lab.title", "GENOME LAB · DRAFT / COMPARE / VM SANDBOX"),
    (
        "lab.subtitle",
        "Local draft only · no live world mutation · VM-only sandbox is isolated",
    ),
    ("lab.close", "CLOSE"),
    ("lab.tab.editor", "EDITOR"),
    ("lab.tab.compare", "COMPARE"),
    ("lab.tab.sandbox", "SANDBOX"),
    ("lab.tab.apply", "SAFE APPLY"),
    (
        "lab.no_draft",
        "No genome loaded. Select a cell so GetGenome can load the current genome into a local draft.",
    ),
    (
        "lab.load_hint",
        "GetGenome loads selected cell VGEN bytes; edits create immutable draft revisions.",
    ),
    ("lab.reload_selected", "LOAD SELECTED GENOME"),
    ("lab.loaded", "Genome loaded into local draft."),
    ("lab.source", "Source genome"),
    ("lab.draft", "Draft"),
    ("lab.revision", "Revision"),
    ("lab.state", "FSM state"),
    ("lab.digest", "Digest"),
    (
        "lab.dirty",
        "UNSAVED EDITS · Ctrl+S commits a new draft revision",
    ),
    ("lab.clean", "Draft buffer matches committed revision"),
    ("lab.save_draft", "SAVE DRAFT (Ctrl+S)"),
    ("lab.validate", "VALIDATE"),
    ("lab.revert", "REVERT BUFFER"),
    (
        "lab.reverted",
        "Uncommitted edits reverted to committed revision.",
    ),
    (
        "lab.saved_revision",
        "New immutable draft revision committed.",
    ),
    (
        "lab.edit_rollback",
        "Stale revision: edit rejected and buffer rolled back.",
    ),
    (
        "lab.validated",
        "Validation report updated for current revision.",
    ),
    ("lab.editor", "Editor · line ↔ instruction mapping"),
    (
        "lab.editor_help",
        "Type to edit assembly. Space inserts a space; Ctrl+S saves the draft (not a checkpoint). Mapping is inferred by position.",
    ),
    (
        "lab.editor_map_stale",
        "Buffer has unsaved edits; mapping reflects the committed revision only.",
    ),
    ("lab.no_instruction", "— (directive/comment)"),
    ("lab.validation", "Validation report"),
    (
        "lab.validation_not_run",
        "Not validated yet — press VALIDATE.",
    ),
    ("lab.validation_valid", "VALID · no structural errors"),
    (
        "lab.validation_invalid",
        "INVALID · structural errors block apply",
    ),
    ("lab.validation_error", "Validation error: {}"),
    ("lab.structural_errors", "Structural / assembly errors ({})"),
    ("lab.no_structural_errors", "None"),
    (
        "lab.runtime_warnings",
        "Semantic / runtime-risk warnings ({})",
    ),
    ("lab.no_warnings", "None"),
    ("lab.runtime_faults", "Runtime faults (sandbox only) ({})"),
    (
        "lab.no_runtime_faults",
        "No sandbox runtime faults recorded.",
    ),
    (
        "lab.runtime_faults_note",
        "FaultKind comes only from isolated sandbox execution; validation never fabricates runtime faults.",
    ),
    ("lab.compare", "Compare (inferred alignment)"),
    (
        "lab.compare_label",
        "Inferred alignment · no stable gene id",
    ),
    ("lab.compare_left", "LEFT"),
    ("lab.compare_right", "RIGHT"),
    ("lab.compare_base", "BASE"),
    ("lab.compare_parent", "PARENT"),
    ("lab.compare_current", "CURRENT"),
    ("lab.compare_revision", "REV"),
    ("lab.compare_run", "COMPARE"),
    ("lab.compare_to_base", "CURRENT vs BASE"),
    ("lab.compare_to_parent", "CURRENT vs PARENT"),
    ("lab.compare_identical", "IDENTICAL"),
    ("lab.compare_changed", "DIFFERENT"),
    ("lab.compare_error", "Compare error: {}"),
    ("lab.compare_no_report", "No compare report yet."),
    ("lab.compare_distance", "Structural changes: {}"),
    ("lab.compare_genes", "Genes ({})"),
    ("lab.compare_gene_added", "+ ADDED"),
    ("lab.compare_gene_removed", "− REMOVED"),
    ("lab.compare_gene_modified", "~ MODIFIED"),
    ("lab.compare_instr", "Instructions"),
    ("lab.compare_instr_replaced", "~ REPLACED"),
    ("lab.compare_instr_inserted", "+ INSERTED"),
    ("lab.compare_instr_removed", "− REMOVED"),
    ("lab.compare_constants", "Constants ({})"),
    ("lab.compare_noncoding", "Non-coding"),
    (
        "lab.compare_note",
        "Positional alignment is assumed; no claim of fitness or better/worse without measurements and SelectionOrigin.",
    ),
    ("lab.sandbox", "VM-only sandbox"),
    (
        "lab.sandbox_note",
        "Isolated GeneVM · does not affect the live world, state_hash, RNG, queues or interventions.",
    ),
    ("lab.sandbox_fixture", "Sense fixture"),
    ("lab.fixture_zeroed", "ZEROED"),
    ("lab.fixture_nutrient", "NUTRIENT-RICH"),
    ("lab.fixture_stress", "STRESS"),
    ("lab.sandbox_start", "RESET / START"),
    ("lab.sandbox_step", "STEP INSN"),
    ("lab.sandbox_run", "RUN"),
    (
        "lab.sandbox_status",
        "Steps {}/{} · fuel {} E ({} raw) · faults {}",
    ),
    ("lab.sandbox_stop", "Stop reason: {}"),
    ("lab.sandbox_running", "RUNNING"),
    ("lab.sandbox_stopped", "STOPPED · {}"),
    ("lab.sandbox_not_started", "Not started."),
    (
        "lab.sandbox_stale",
        "Sandbox result belongs to an older draft revision; reset to run current draft.",
    ),
    ("lab.sandbox_error", "Sandbox error: {}"),
    (
        "lab.sandbox_trace",
        "Trace ring ({} stored · capacity {} · dropped {})",
    ),
    ("lab.sandbox_trace_empty", "No trace events yet."),
    ("lab.sandbox_registers", "Registers R0..R15"),
    ("lab.sandbox_memory", "Memory (16 words)"),
    ("lab.sandbox_actions", "Action intents ({})"),
    (
        "lab.sandbox_last_step",
        "Last step: executed={} · gene G{} · PC{} · fault={}",
    ),
    (
        "lab.sandbox_unavailable",
        "Unavailable in VM-only sandbox (no live world/action resolution/live sensors)",
    ),
    (
        "lab.sandbox_breakpoints",
        "Breakpoints: Unavailable — genome-lab sandbox steps instructions and ignores breakpoints (Breakpoint stop reason reserved).",
    ),
    ("lab.sandbox_faults", "Runtime faults ({})"),
    ("lab.apply", "Safe apply workflow"),
    ("lab.apply_open", "OPEN SAFE APPLY DIALOG…"),
    (
        "lab.apply_note",
        "Draft ≠ intervention. World changes are only possible through protocol v2 ProposeIntervention → ApproveProposal → ExecuteIntervention.",
    ),
    ("lab.apply_title", "SAFE APPLY · REVIEW BEFORE APPROVAL"),
    ("lab.apply_target", "Target"),
    (
        "lab.apply_target_replace",
        "Replace genome + reset VM (selected cell)",
    ),
    (
        "lab.apply_target_inject",
        "Inject genome (new founder cell)",
    ),
    ("lab.apply_origin", "Selection origin (draft choice)"),
    (
        "lab.apply_origin_cell",
        "Current cell SelectionOrigin: Unavailable — GetCell v1 does not carry it.",
    ),
    (
        "lab.apply_origin_note",
        "SelectionOriginV1 in proposal: {} (host records provenance sidecar; never Evolved).",
    ),
    (
        "lab.apply_checkpoint",
        "Checkpoint / branch: requires durable checkpoint-before + new branch, then checkpoint-after (UserIntervention). Host checkpoint/branch execution: Unavailable until VIT-65.",
    ),
    ("lab.apply_diff", "Diff vs base"),
    ("lab.apply_validation", "Validation"),
    ("lab.apply_sandbox", "Sandbox result"),
    ("lab.apply_sandbox_not_run", "Not run for this revision"),
    ("lab.apply_preconditions", "Preconditions"),
    ("lab.apply_expected_cell", "Expected cell genome"),
    (
        "lab.apply_content_hash",
        "Proposal content hash (BLAKE3 VGV2PROP1)",
    ),
    ("lab.apply_idempotency", "Idempotency key"),
    ("lab.apply_step_review", "1 · REVIEW"),
    ("lab.apply_step_propose", "2 · HOST PROPOSAL"),
    ("lab.apply_step_approve", "3 · TRUSTED UI APPROVAL"),
    ("lab.apply_step_execute", "4 · EXECUTE"),
    ("lab.apply_propose", "SEND PROPOSE (v2)"),
    (
        "lab.apply_propose_prepared",
        "ProposeInterventionV1 prepared; SimBridge v2 transport Unavailable (VIT-65). No request sent, no world change.",
    ),
    (
        "lab.apply_proposal_pending",
        "Awaiting host ProposalReceipt.",
    ),
    (
        "lab.apply_proposal_verified",
        "Host ProposalReceipt verified · proposal {}…",
    ),
    ("lab.apply_approve", "APPROVE IN TRUSTED LOCAL UI"),
    (
        "lab.apply_approval_requested",
        "ApproveProposalV1 prepared; host v2 transport Unavailable (VIT-65).",
    ),
    (
        "lab.apply_approval_valid",
        "APPROVAL VALID · single-use · expires at tick {}",
    ),
    ("lab.apply_approval_expired", "APPROVAL EXPIRED at tick {}"),
    ("lab.apply_approval_used", "APPROVAL CONSUMED (single-use)"),
    ("lab.apply_approval_none", "No host ApprovalV1 yet."),
    ("lab.apply_execute", "EXECUTE (v2)"),
    (
        "lab.apply_execute_unavailable",
        "ExecuteInterventionV1 blocked: SimBridge v2 transport + host execution Unavailable (VIT-65). World unchanged.",
    ),
    (
        "lab.apply_execute_dispatched",
        "ExecuteInterventionV1 dispatched; awaiting host InterventionApplied.",
    ),
    (
        "lab.apply_applied",
        "APPLIED (host acknowledged) · checkpoint before {}…",
    ),
    ("lab.apply_close", "CLOSE"),
    ("lab.apply_refresh", "REFRESH REVIEW"),
    ("lab.apply_error", "Apply blocked: {}"),
    (
        "lab.apply_transport_unavailable",
        "Unavailable: SimBridge has no protocol v2 intervention transport (VIT-65).",
    ),
    ("lab.apply_block.no_draft", "Load a genome draft first."),
    (
        "lab.apply_block.not_validated",
        "Draft must be validated and valid before apply review.",
    ),
    (
        "lab.apply_block.invalid",
        "Draft has structural errors; apply is blocked.",
    ),
    (
        "lab.apply_block.no_context",
        "No committed world context for apply preconditions.",
    ),
    (
        "lab.apply_block.no_cell",
        "Select a live cell to replace its genome.",
    ),
    (
        "lab.apply_block.invalid_origin",
        "SelectionOrigin must be UserDirected or Mixed for genome interventions.",
    ),
    ("lab.apply_block.protocol", "Protocol validation failed: {}"),
    (
        "lab.apply_block.content_mismatch",
        "Proposal content/hash does not match the reviewed draft.",
    ),
    (
        "lab.apply_block.not_proposed",
        "No host proposal receipt yet.",
    ),
    ("lab.apply_block.not_approved", "No host approval yet."),
    (
        "lab.apply_block.approval_mismatch",
        "Approval binding does not match this trusted UI proposal.",
    ),
    ("lab.apply_block.approval_expired", "Approval has expired."),
    (
        "lab.apply_block.approval_used",
        "Approval already consumed (single-use).",
    ),
    (
        "lab.apply_block.invalid_expiry",
        "Requested approval expiry must be later than the current tick.",
    ),
    (
        "lab.apply_block.not_dispatched",
        "ExecuteIntervention was not dispatched.",
    ),
    ("lab.err.no_draft", "No draft loaded."),
    ("lab.err.stale_revision", "Stale draft revision."),
    ("lab.err.unknown_draft", "Unknown draft."),
    ("lab.err.invalid_line", "Invalid source line."),
    ("lab.err.uncompiled", "Draft does not compile."),
    (
        "lab.err.unknown_instruction",
        "Unknown instruction position.",
    ),
    (
        "lab.err.stale_word",
        "Instruction word changed concurrently.",
    ),
    ("lab.err.lab", "Genome Lab error."),
    ("palette.action.open_genome_lab", "Open Genome Lab…"),
    (
        "palette.action.open_checkpoints",
        "Open Checkpoints / Timeline…",
    ),
    // Checkpoints / Timeline panel (VIT-80)
    ("checkpoint.rail", "C"),
    ("checkpoint.title", "CHECKPOINTS / TIMELINE"),
    (
        "checkpoint.subtitle",
        "Save, restore and fork durable checkpoints through the host repository (protocol v1).",
    ),
    ("checkpoint.active_world", "WORLD"),
    ("checkpoint.active_branch", "ACTIVE BRANCH"),
    ("checkpoint.active_epoch", "EPOCH"),
    ("checkpoint.browse_branch", "BROWSING BRANCH"),
    ("checkpoint.branch_initial", "initial"),
    ("checkpoint.branch_forked", "forked"),
    ("checkpoint.branch_active_tag", "ACTIVE"),
    ("checkpoint.available", "AVAILABLE"),
    ("checkpoint.unavailable", "UNAVAILABLE"),
    (
        "checkpoint.unavailable_detail",
        "Persistence is not attached to this bridge: {}",
    ),
    ("checkpoint.repo", "REPOSITORY"),
    ("checkpoint.save_title", "SAVE CHECKPOINT"),
    ("checkpoint.label", "LABEL"),
    (
        "checkpoint.label_placeholder",
        "optional label (max 256 bytes)",
    ),
    ("checkpoint.reason", "REASON"),
    ("checkpoint.pin", "PIN"),
    ("checkpoint.pin_on", "★ PINNED"),
    ("checkpoint.pin_off", "☆ UNPINNED"),
    ("checkpoint.save_button", "SAVE"),
    ("checkpoint.save_status", "SAVE JOB"),
    ("checkpoint.job_id", "JOB"),
    ("checkpoint.job_capture_tick", "CAPTURE TICK"),
    ("checkpoint.job_checkpoint", "CHECKPOINT"),
    ("checkpoint.job_polls", "POLLS"),
    ("checkpoint.job_retry", "RETRY JOB POLL"),
    ("checkpoint.job_none", "no save job in this session"),
    ("checkpoint.list_title", "CHECKPOINTS · CURRENT BRANCH"),
    (
        "checkpoint.list_empty",
        "No checkpoints for this branch yet.",
    ),
    ("checkpoint.list_loading", "Loading checkpoints…"),
    ("checkpoint.refresh", "REFRESH"),
    ("checkpoint.load_more", "LOAD MORE"),
    ("checkpoint.inspect", "INSPECT SELECTED"),
    ("checkpoint.restore", "RESTORE SELECTED"),
    ("checkpoint.fork", "FORK SELECTED"),
    ("checkpoint.tick", "TICK"),
    (
        "checkpoint.created_unavailable",
        "created n/a (not in CheckpointSummaryV1)",
    ),
    (
        "checkpoint.epoch_unavailable",
        "epoch n/a (not in CheckpointSummaryV1)",
    ),
    ("checkpoint.pinned_yes", "★ pinned"),
    ("checkpoint.pinned_no", "☆ unpinned"),
    ("checkpoint.reasons", "REASONS"),
    ("checkpoint.state_hash", "STATE HASH"),
    ("checkpoint.branch_id", "BRANCH"),
    ("checkpoint.parent", "PARENT"),
    (
        "checkpoint.fork_title",
        "FORK BRANCH FROM SELECTED CHECKPOINT",
    ),
    ("checkpoint.branch_name", "BRANCH NAME"),
    (
        "checkpoint.branch_placeholder",
        "1..=128 bytes, no control characters",
    ),
    ("checkpoint.last_action", "LAST CONFIRMED ACTION"),
    ("checkpoint.action.none", "none"),
    (
        "checkpoint.action.saved",
        "✓ SAVED · job {} · checkpoint {}… · tick {}",
    ),
    (
        "checkpoint.action.restored",
        "✓ RESTORED · checkpoint {}… · branch {}… · epoch {} · tick {} · rev {}",
    ),
    (
        "checkpoint.action.forked",
        "✓ FORKED · branch \"{}\" · {}… · epoch {} · tick {} · rev {}",
    ),
    (
        "checkpoint.hint",
        "Tab focuses fields · ↑/↓ select checkpoint · Esc closes · Ctrl+Shift+K toggles panel",
    ),
    ("checkpoint.focus_label", "LABEL FIELD"),
    ("checkpoint.focus_branch", "BRANCH FIELD"),
    ("checkpoint.focus_list", "CHECKPOINT LIST"),
    ("checkpoint.focus_actions", "ACTIONS"),
    ("checkpoint.error_title", "LAST ERROR"),
    ("checkpoint.inspected_title", "INSPECTED CHECKPOINT"),
    ("checkpoint.op.save", "SAVE"),
    ("checkpoint.op.restore", "RESTORE"),
    ("checkpoint.op.fork", "FORK"),
    ("checkpoint.op.refresh", "REFRESH"),
    ("checkpoint.op.load_more", "LOAD MORE"),
    ("checkpoint.op.get_job", "GET JOB"),
    ("checkpoint.op.get_checkpoint", "GET CHECKPOINT"),
    ("checkpoint.err.refresh_needed", "refresh required"),
    ("checkpoint.err.label_too_long", "label exceeds 256 bytes"),
    ("checkpoint.err.invalid_label", "label is invalid"),
    (
        "checkpoint.err.pause_required",
        "Pause the simulation first (Restore/Fork allow Paused or Error only)",
    ),
    (
        "checkpoint.err.select_checkpoint",
        "Select a checkpoint first",
    ),
    (
        "checkpoint.err.unknown_checkpoint",
        "Checkpoint is not in the loaded list",
    ),
    (
        "checkpoint.err.branch_empty",
        "Branch name must not be empty",
    ),
    (
        "checkpoint.err.branch_too_long",
        "Branch name exceeds 128 bytes",
    ),
    (
        "checkpoint.err.branch_control",
        "Branch name must not contain control characters",
    ),
    (
        "checkpoint.err.job_timeout",
        "job did not reach Committed/Failed within the poll budget; retry or refresh",
    ),
    (
        "checkpoint.err.in_flight",
        "a checkpoint request is already in flight",
    ),
    (
        "checkpoint.err.unavailable",
        "checkpoint persistence is unavailable",
    ),
    (
        "checkpoint.err.invalid_job_status",
        "host returned an invalid job status",
    ),
    ("checkpoint.job.queued", "QUEUED"),
    ("checkpoint.job.writing", "WRITING"),
    ("checkpoint.job.committed", "COMMITTED"),
    ("checkpoint.job.failed", "FAILED"),
    ("checkpoint.reason.manual", "manual"),
    ("checkpoint.reason.autosave", "autosave"),
    ("checkpoint.reason.generation", "generation"),
    ("checkpoint.reason.milestone", "milestone"),
    ("checkpoint.reason.fork", "fork"),
    ("checkpoint.reason.population_crash", "population_crash"),
    ("checkpoint.reason.extinction", "extinction"),
    ("checkpoint.reason.user_intervention", "user_intervention"),
    ("checkpoint.reason.branch_fork", "branch_fork"),
];

pub const CATALOG_RU: &[(&str, &str)] = &[
    ("common.back", "НАЗАД"),
    ("common.next", "ДАЛЕЕ"),
    ("common.cancel", "ОТМЕНА"),
    ("common.close", "ЗАКРЫТЬ"),
    ("common.reset", "СБРОС"),
    ("common.apply", "ПРИМЕНИТЬ"),
    ("common.dismiss", "СКРЫТЬ"),
    ("common.continue", "ПРОДОЛЖИТЬ"),
    ("common.unavailable", "НЕДОСТУПНО"),
    ("common.available", "ДОСТУПНО"),
    ("common.on", "ВКЛ"),
    ("common.off", "ВЫКЛ"),
    ("common.enabled", "включено"),
    ("common.disabled", "выключено"),
    ("common.recommended", "Рекомендуется"),
    ("common.step", "ШАГ"),
    ("common.of", "из"),
    ("language.en", "English"),
    ("language.ru", "Русский"),
    ("unit.E", "E"),
    ("unit.u", "u"),
    ("unit.raw", "raw"),
    ("unit.q16_16", "Q16.16"),
    ("unit.hz", "Hz"),
    ("unit.ticks", "тики"),
    ("unit.cells", "клетки"),
    ("unit.bonds", "связи"),
    ("app.subtitle", "ЛАБОРАТОРИЯ ИСКУССТВЕННОЙ ЖИЗНИ"),
    ("top.world", "МИР"),
    ("top.epoch", "ЭПОХА"),
    ("top.tick", "ТИК"),
    ("top.mode", "РЕЖИМ"),
    ("top.state", "СОСТОЯНИЕ"),
    ("btn.new_world", "НОВЫЙ МИР"),
    ("btn.palette", "КОМАНДЫ"),
    ("btn.settings", "НАСТРОЙКИ"),
    ("btn.guide", "ОБУЧЕНИЕ"),
    ("rail.world", "Вьюпорт мира"),
    ("rail.genome", "Просмотр генома"),
    ("rail.lab", "Лаборатория эволюции"),
    ("rail.analytics", "Аналитика (недоступна в v1)"),
    ("rail.settings", "Настройки"),
    ("panel.inspector", "ИНСПЕКТОР"),
    (
        "panel.timeline",
        "ПОПУЛЯЦИЯ · СВОДКА КАДРОВ (КЛЕТКИ/СВЯЗИ) · SIMFRAMEV1",
    ),
    ("panel.genome_viewer", "ПРОСМОТР ГЕНОМА · ТОЛЬКО ЧТЕНИЕ"),
    ("panel.live_debugger", "ОТЛАДЧИК · ВЫБРАННАЯ КЛЕТКА"),
    (
        "panel.visual_encoding",
        "ВИЗУАЛЬНОЕ КОДИРОВАНИЕ · ЛОКАЛЬНО ДЛЯ UI",
    ),
    ("panel.onboarding", "ОБУЧЕНИЕ"),
    ("panel.camera", "КАМЕРА · ЛОКАЛЬНЫЙ ВИД"),
    ("focus.viewport", "Вьюпорт"),
    ("focus.top_bar", "Верхняя полоса"),
    ("focus.left_rail", "Левый рельс"),
    ("focus.timeline", "Таймлайн"),
    ("focus.inspector", "Инспектор"),
    ("focus.onboarding", "Обучение"),
    ("focus.overlay", "Оверлей"),
    ("visual.mode.genome_hash", "ХЕШ ГЕНОМА"),
    ("visual.mode.energy_raw_emax", "ЭНЕРГИЯ raw / E_max"),
    ("visual.mode.damage_vs_mutation", "ПОВРЕЖДЕНИЕ vs МУТАЦИЯ"),
    ("visual.mode.observed_behavior", "НАБЛЮДАЕМОЕ ПОВЕДЕНИЕ"),
    ("viewport.title", "ВЬЮПОРТ МИРА · ПРОТОКОЛ SIMBRIDGE"),
    (
        "viewport.waiting",
        "ОЖИДАНИЕ ПЕРВОГО ПОЛНОГО КАДРА SimFrameV1…",
    ),
    (
        "viewport.controls_mouse",
        "ЛКМ — выбрать · Ctrl+ЛКМ — снять выбор · Space+перетаскивание / СКМ — панорама · колесо — масштаб к курсору · Ctrl+колесо — точный масштаб",
    ),
    (
        "viewport.controls_keys",
        "F — фокус на выборе · Home — вписать мир · 0 — сброс масштаба · Esc — снять выбор · Стрелки — панорама · Space — игра/пауза · Tab — следующий фокус · Ctrl+Shift+P — команды · F1 — обучение",
    ),
    (
        "viewport.field_unavailable",
        "◇ НАЛОЖЕНИЯ ПОЛЕЙ НЕДОСТУПНЫ · см. инспектор",
    ),
    ("viewport.zoom", "МАСШТАБ"),
    ("viewport.visible", "ВИДИМО"),
    ("viewport.visual", "ВИЗУАЛ"),
    ("viewport.no_frame", "НЕТ КАДРА · ВЫБОР НЕДОСТУПЕН"),
    (
        "viewport.empty_frame",
        "ПУСТОЙ КАДР · 0 КЛЕТОК · НЕЧЕГО ВЫБРАТЬ",
    ),
    ("viewport.hover_cell", "НАВЕДЕНИЕ · КЛЕТКА"),
    ("viewport.click_select", "КЛИК — ВЫБРАТЬ"),
    (
        "viewport.pick_ready",
        "ВЫБОР ГОТОВ · CPU-ИНДЕКС · ДЕТЕРМИНИРОВАННЫЙ ТАЙБРЕЙК",
    ),
    (
        "viewport.source_synthetic",
        "СИНТЕТИЧЕСКОЕ ДЕМО · ПРОТОКОЛ SIMBRIDGE · FALLBACK",
    ),
    ("viewport.source_live", "LIVE · SimFrameV1 FULL"),
    ("viewport.frame_gap", "РАЗРЫВ КАДРОВ · кадры"),
    ("viewport.resync", "ПЕРЕСИНХРОНИЗИРОВАТЬ KEYFRAME"),
    (
        "viewport.empty_notice",
        "◇ ПУСТОЙ КАДР · в SimFrameV1 0 клеток · нечего выбрать или инспектировать",
    ),
    ("viewport.target", "Full SimFrameV1 @ {} Hz целью · α {:.2}"),
    ("inspector.energy", "Энергия"),
    ("inspector.position", "Позиция"),
    ("inspector.position_raw", "Позиция raw"),
    ("inspector.radius", "Радиус"),
    ("inspector.velocity", "Скорость"),
    ("inspector.velocity_raw", "Скорость raw"),
    ("inspector.query", "Запрос"),
    ("inspector.genome_ref", "Ссылка на геном"),
    ("inspector.integrity", "Целостность (Q16.16)"),
    ("inspector.age", "Возраст"),
    ("inspector.birth_depth", "Глубина рождения"),
    ("inspector.orientation", "Ориентация"),
    ("inspector.phenotype", "Фенотип"),
    ("inspector.bonds_getcell", "Связи (GetCell)"),
    ("inspector.omitted", "Пропущенные данные v1"),
    ("inspector.kind_flags", "Вид / визуальные флаги"),
    ("inspector.phenotype_render", "Цвет фенотипа / рендер"),
    ("inspector.bonds_frame", "Связи (кадр)"),
    ("inspector.view_lod", "LOD вида"),
    ("inspector.unavailable_gaps", "Недоступно (пробелы v1)"),
    ("inspector.snapshot", "СНИМОК"),
    ("inspector.focus_button", "ФОКУС [F]"),
    ("inspector.clear_button", "СНЯТЬ [ESC]"),
    ("inspector.unavailable_title", "НЕДОСТУПНО В V1"),
    (
        "inspector.unavailable_note",
        "Это не ноль: выберите клетку для GetCell (ссылка на геном, целостность, возраст, глубина рождения, связи); GetCellVm/трасса/организм отсутствуют в v1.",
    ),
    ("inspector.cell", "КЛЕТКА"),
    ("inspector.unavailable_short", "Недоступно"),
    (
        "inspector.genome_unavailable",
        "Недоступно (GetCell в ожидании/устарел)",
    ),
    ("inspector.not_tracked", "raw {} · не отслеживается в v1"),
    ("inspector.not_evaluated", "raw {} · не вычисляется в v1"),
    ("inspector.alive", "жива в текущем кадре"),
    ("inspector.not_present", "НЕ ПРИСУТСТВУЕТ в текущем кадре"),
    ("inspector.no_current_frame", "нет текущего кадра"),
    ("inspector.matches_live", "совпадает с живым кадром"),
    ("inspector.cached", "периодическое обновление в фоне"),
    ("genome.digest", "Дайджест генома"),
    ("genome.isa_vgen", "ISA / VGEN"),
    ("genome.pending", "ожидание…"),
    ("genome.vgen_bytes", "Байты VGEN"),
    ("genome.raw_hex", "Raw hex"),
    ("genome.disassembly", "Дизассемблирование"),
    (
        "genome.select_hint",
        "Выберите клетку: GetCell даёт GenomeRefV1; затем GetGenome/DisassembleGenome загружают просмотр только для чтения.",
    ),
    (
        "genome.showing_instructions",
        "показано {} из {} инструкций",
    ),
    ("genome.bytes", "{} байт"),
    ("debugger.selected_cell", "Выбранная клетка"),
    ("debugger.cell", "клетка"),
    ("debugger.none", "нет"),
    ("debugger.trace_mode", "Режим трассы"),
    ("debugger.clear_trace", "ОЧИСТИТЬ ТРАССУ"),
    ("debugger.trace", "Трасса"),
    (
        "debugger.trace_off_note",
        "Трасса выключена: подписки SubscribeTrace нет; наблюдаемые клетки сохраняют VM trace_capacity = 0.",
    ),
    (
        "debugger.entries_empty",
        "Записей трассы на завершённых тиках пока нет (трасса захватывается только на границе завершённого тика).",
    ),
    ("debugger.entries_count", "Записи трассы ({})"),
    ("debugger.showing_entries", "показано {} из {} записей"),
    ("debugger.breakpoints", "Точки останова"),
    ("debugger.clear_bps", "ОЧИСТИТЬ ТОЧКИ"),
    (
        "debugger.no_bps",
        "Точек останова нет (все 7 типов v1 привязаны к клетке).",
    ),
    ("debugger.remove", "УДАЛИТЬ"),
    ("debugger.unavailable_v1", "НЕДОСТУПНО В V1"),
    (
        "debugger.note",
        "Наблюдение не меняет мир; точки останова ставят паузу только на границе завершённого базового тика (Step stop_reason = Breakpoint).",
    ),
    (
        "debugger.subscription_off",
        "выкл · scheduler trace_capacity = 0",
    ),
    (
        "debugger.subscription_pending",
        "подписки нет (выберите клетку; ожидание…)",
    ),
    (
        "debugger.trace_dropped",
        "TRACE DROPPED · sub {} · всего потеряно {} · старейший доступный seq {}",
    ),
    (
        "debugger.breakpoint_hit",
        "BREAKPOINT HIT · bp #{} · клетка {} · ген {} · ip {} · тик {}",
    ),
    ("visual.mode_label", "Режим"),
    ("visual.palette_pattern", "Палитра / паттерн"),
    ("visual.secondary", "Вторичный канал"),
    ("visual.unavailable_reason", "Причина недоступности"),
    ("visual.selected_cell", "Выбранная клетка"),
    (
        "visual.no_selection_hint",
        "нет — кликните клетку, чтобы вычислить визуальный стиль",
    ),
    ("visual.lifecycle", "Статус жизненного цикла"),
    ("visual.field_overlays", "НАЛОЖЕНИЯ ПОЛЕЙ · ЛИМИТ 1–2"),
    ("visual.bonds", "СВЯЗИ · СИГНАЛЫ · ТРАНСПОРТ · {} связей"),
    ("visual.available", "ДОСТУПНО"),
    ("visual.unavailable", "НЕДОСТУПНО"),
    ("timeline.no_analytics", "ЗАПРОСА АНАЛИТИКИ В V1 НЕТ"),
    ("timeline.waiting", "ОЖИДАНИЕ СВОДКИ SimFrameV1…"),
    ("timeline.play", "ЗАПУСК [SPACE]"),
    ("timeline.pause", "ПАУЗА [SPACE]"),
    ("timeline.step", "ШАГ +1"),
    ("timeline.speed", "СКОРОСТЬ"),
    ("inspector.zoom", "Масштаб"),
    ("inspector.center", "Центр"),
    ("inspector.viewport", "Вьюпорт"),
    ("inspector.alpha", "Альфа"),
    ("inspector.fit_world", "ВПИСАТЬ МИР [HOME]"),
    ("inspector.reset_zoom", "МАСШТАБ 1× [0]"),
    ("inspector.no_frame_title", "ПУСТО · КАДРА ЕЩЁ НЕТ"),
    (
        "inspector.no_frame_body",
        "Ожидание первого кадра SimFrameV1 — клеток для инспекции нет.",
    ),
    ("inspector.empty_world_title", "ПУСТОЙ МИР · 0 КЛЕТОК"),
    (
        "inspector.empty_world_body",
        "В текущем SimFrameV1 нет клеток; в инспекторе нечего выбрать.",
    ),
    ("inspector.no_selection_title", "Нет выбора"),
    (
        "inspector.no_selection_body",
        "Кликните по клетке во вьюпорте — инспектор покажет её кадр SimFrameV1 и подтверждённые GetCell данные.",
    ),
    // Inspector collapsible sections
    ("inspector.expand_all", "РАЗВЕРНУТЬ ВСЕ"),
    ("inspector.collapse_all", "СВЕРНУТЬ ВСЕ"),
    ("inspector.section.expanded", "РАЗВЁРНУТО"),
    ("inspector.section.collapsed", "СВЁРНУТО"),
    (
        "inspector.section.keyboard_hint",
        "Tab — фокус по областям · ↑/↓ выбор раздела · Enter свернуть/развернуть",
    ),
    ("inspector.section.selection", "ДАННЫЕ ВЫБОРА"),
    ("inspector.section.getcell", "GETCELL · CELLDETAILSV1"),
    ("inspector.section.simframe", "SIMFRAMEV1 · КЛЕТКА КАДРА"),
    ("inspector.section.camera", "КАМЕРА · ЛОКАЛЬНЫЙ ВИД"),
    (
        "inspector.section.frame_source",
        "ИСТОЧНИК КАДРОВ · ХОСТ / СТАТУС",
    ),
    (
        "inspector.section.visual_encoding",
        "ВИЗУАЛЬНОЕ КОДИРОВАНИЕ · ЛОКАЛЬНО ДЛЯ UI",
    ),
    (
        "inspector.section.field_overlays",
        "НАЛОЖЕНИЯ ПОЛЕЙ · ЛИМИТ 1–2",
    ),
    ("inspector.section.bonds", "СВЯЗИ · СИГНАЛЫ · ТРАНСПОРТ"),
    (
        "inspector.section.genome_viewer",
        "ПРОСМОТР ГЕНОМА · ТОЛЬКО ЧТЕНИЕ",
    ),
    (
        "inspector.section.live_debugger",
        "ОТЛАДЧИК · ВЫБРАННАЯ КЛЕТКА",
    ),
    ("inspector.section.unavailable", "НЕДОСТУПНО В V1"),
    ("inspector.summary.selection", "{} метрик · энергия {} E"),
    ("inspector.summary.getcell_live", "живой снимок · {} полей"),
    (
        "inspector.summary.getcell_cached",
        "кэшированный снимок · {} полей",
    ),
    (
        "inspector.summary.getcell_pending",
        "запрос в пути · попытка {}/{}",
    ),
    (
        "inspector.summary.getcell_error",
        "ошибка · только данные кадра",
    ),
    (
        "inspector.summary.getcell_unavailable",
        "недоступно · только данные кадра",
    ),
    (
        "inspector.summary.simframe",
        "вид {} · флаги 0x{} · {} связей",
    ),
    ("inspector.summary.camera", "масштаб {}× · центр x {}, y {}"),
    ("inspector.summary.frame_source", "{} · {} живых клеток"),
    ("inspector.host.real", "РЕАЛЬНЫЙ ХОСТ ПЛАНИРОВЩИКА"),
    ("inspector.host.synthetic", "СИНТЕТИЧЕСКИЙ ДЕМО-FALLBACK"),
    ("inspector.summary.visual_encoding", "{} · палитра v{}"),
    (
        "inspector.summary.field_overlays",
        "{} · {} слоёв · лимит {}/{}",
    ),
    ("inspector.summary.bonds", "{} связей · {}/{} каналов"),
    ("inspector.summary.genome_loaded", "{} инстр. · дайджест {}"),
    ("inspector.summary.genome_none", "геном не загружен"),
    (
        "inspector.summary.live_debugger",
        "{} · {} записей · {} точек останова",
    ),
    ("inspector.summary.unavailable", "{} недоступных пунктов"),
    (
        "onboarding.title",
        "ОБУЧЕНИЕ · ТОЛЬКО ПОДСКАЗКИ UI · БЕЗ ВЛИЯНИЯ НА СИМУЛЯЦИЮ",
    ),
    ("onboarding.progress", "ШАГ"),
    ("onboarding.prev", "НАЗАД"),
    ("onboarding.next", "ДАЛЕЕ"),
    ("onboarding.dismiss", "СКРЫТЬ"),
    ("onboarding.reopen", "ОТКРЫТЬ ОБУЧЕНИЕ"),
    ("onboarding.reset", "СБРОСИТЬ ОБУЧЕНИЕ"),
    (
        "onboarding.done",
        "ОБУЧЕНИЕ ЗАВЕРШЕНО · ПРОГРЕСС ХРАНИТСЯ В UI-СЕССИИ",
    ),
    (
        "onboarding.note",
        "Обучение только открывает панели UI и объясняет существующие команды; оно не подыгрывает клеткам, не создаёт бонусов и не выдаёт симуляцию за ИИ.",
    ),
    ("onboarding.step.observe.title", "1 · Запуск и наблюдение"),
    (
        "onboarding.step.observe.body",
        "Откройте genesis_phototroph.json (пока через headless CLI; desktop подключается к стартовому миру Genesis G0). Play/Pause/Step/SetSpeed меняют только планирование реального времени. Выберите клетку для GetCell/GetGenome; наблюдение не меняет мир.",
    ),
    (
        "onboarding.step.control.title",
        "2 · Контрольный опыт: голодание",
    ),
    (
        "onboarding.step.control.body",
        "dark_starvation.json демонстрирует MaintenanceUnpaid, возврат массы в детрит и закрытый аудит в CLI. Запуск нового мира из этой desktop-оболочки недоступен до появления команды создания мира; UI показывает это честно.",
    ),
    ("onboarding.step.trace.title", "3 · Трасса и точки останова"),
    (
        "onboarding.step.trace.body",
        "Откройте отладчик для выбранной клетки, включите трассу (по умолчанию Off), добавьте один из 7 cell-scoped breakpoint-типов. Точка останова ставит паузу только на границе завершённого тика; отсутствующие DTO v1 показаны как Unavailable.",
    ),
    ("onboarding.step.checkpoint.title", "4 · Checkpoint и ветка"),
    (
        "onboarding.step.checkpoint.body",
        "Протокол v1 определяет Save/Restore/Fork. Откройте панель Checkpoints / Timeline (левая панель C, Ctrl+Shift+K или палитра команд), чтобы сохранять, восстанавливать и форкать через репозиторий хоста; недоступная персистентность показывается честно.",
    ),
    ("onboarding.step.genome_lab.title", "5 · Лаборатория генома"),
    (
        "onboarding.step.genome_lab.body",
        "Просмотр генома только для чтения (GetGenome/DisassembleGenome). Genome Lab (Ctrl+Shift+G) даёт локальный редактор черновика, отчёт валидации, предполагаемое сравнение и изолированную VM-only песочницу; применение к живому миру недоступно до транспорта protocol v2 и исполнения хостом (VIT-65). UI не редактирует живой геном.",
    ),
    (
        "onboarding.step.environment.title",
        "6 · Среда и интервенции",
    ),
    (
        "onboarding.step.environment.body",
        "Правка среды God Mode и инъекция генома не входят в wire v1 (зарезервированные команды), а исполнение v2-интервенций и sidecar ещё отложены. Они остаются Unavailable; скрытых хуков мутации нет.",
    ),
    (
        "mode.genesis.desc",
        "Запустить минимальный мир с простейшими клетками и наблюдать зарождение жизни.",
    ),
    (
        "mode.genesis.status",
        "Частично: стартовый мир G0, управление временем и наблюдение есть; полная эволюция зависит от этапов 4+; мутации в базовом сценарии выключены.",
    ),
    ("mode.god_mode.desc", "Свободно управлять условиями среды."),
    (
        "mode.god_mode.status",
        "Заблокировано: в wire v1 нет EditEnvironment; v2-DTO описаны, но исполнение хостом, политика и sidecar провенанса ещё отложены (VIT-18/VIT-42/VIT-53).",
    ),
    (
        "mode.evolution_lab.desc",
        "Эксперименты с геномами, мутациями и отладкой GeneVM.",
    ),
    (
        "mode.evolution_lab.status",
        "Частично: v1 даёт GetGenome/DisassembleGenome только для чтения, трассу и breakpoints; черновики, apply, сравнение и песочница в бэклоге (VIT-44/VIT-56).",
    ),
    (
        "mode.survival.desc",
        "Создать организм для выживания в опасной среде.",
    ),
    (
        "mode.survival.status",
        "Частично: поля сценария описывают стресс, но создание организма и apply генома в этой оболочке не реализованы.",
    ),
    (
        "mode.arena.desc",
        "Сравнить искусственно созданных организмов в конкуренции.",
    ),
    (
        "mode.arena.status",
        "Заблокировано: сценарий v1 задаёт один геном на прогон; для смешанных популяций нужны InjectGenome или мультигеномный старт, которых нет.",
    ),
    (
        "mode.directed_evolution.desc",
        "Искусственный отбор по заданным игроком признакам.",
    ),
    (
        "mode.directed_evolution.status",
        "Заблокировано: в wire v1 нет SelectionOrigin, команд отбора/удаления клеток и пакетного раннера (VIT-54/VIT-18).",
    ),
    (
        "mode.ecosystem.desc",
        "Создать устойчивую самоподдерживающуюся экосистему.",
    ),
    (
        "mode.ecosystem.status",
        "Заблокировано: механики хищничества/паразитизма/симбиоза и пищевых циклов этапа 6 ещё в работе (VIT-55/VIT-63).",
    ),
    (
        "mode.observer.desc",
        "Полностью автономное развитие мира без вмешательства.",
    ),
    (
        "mode.observer.status",
        "Частично: наблюдение и управление временем есть; GetAnalytics/GetMilestones/GetField/GetLineage недоступны в v1 (VIT-54/VIT-46).",
    ),
    (
        "mode.multiverse.desc",
        "Параллельная эволюция нескольких миров со сравнением результатов.",
    ),
    (
        "mode.multiverse.status",
        "Заблокировано: desktop-оболочка подключается к одному хосту и не имеет мультимирного запуска или сравнения; это бэклог Research Grid/World Browser.",
    ),
    (
        "scenario.genesis_phototroph.desc",
        "Базовая линия Genesis G0: мир 32×32, seed 42, 8 основателей, мутации выключены.",
    ),
    (
        "scenario.dark_starvation.desc",
        "Контроль тёмного голодания: ноль света и нутриентов, seed 7, 8 основателей — учит MaintenanceUnpaid и закрытому аудиту.",
    ),
    (
        "scenario.s1_light_gradient.desc",
        "S1 градиент света 0.1..1.0 по X; контрольная группа G0, мир 512×512.",
    ),
    (
        "scenario.s1_light_gradient_g1.desc",
        "S1 градиент света 0.1..1.0 по X; контрольная группа G1 (dark-response), мир 512×512.",
    ),
    (
        "scenario.s2_patchy_nutrients.desc",
        "S2 пятнистые нутриенты: 32 детерминированных пятна; G0, мир 512×512.",
    ),
    (
        "scenario.s2_uniform_control.desc",
        "S2 равномерный контроль: та же суммарная масса нутриентов; G0, мир 512×512.",
    ),
    (
        "scenario.s3_periodic_stress.desc",
        "S3 периодический световой стресс: цикл 600 тиков (480 светло / 120 темно); G0.",
    ),
    ("wizard.title", "НОВЫЙ МИР · РЕЖИМ → СЦЕНАРИЙ → WORLDCONFIG"),
    ("wizard.step_mode", "РЕЖИМ"),
    ("wizard.step_scenario", "СЦЕНАРИЙ"),
    ("wizard.step_config", "WORLDCONFIG"),
    ("wizard.step_review", "ПРОВЕРКА"),
    (
        "wizard.mode_help",
        "Выберите цель сессии и допустимый контур вмешательства. Режим — политика UI-сессии: он не входит в состояние мира/state_hash, не добавляет скрытых механик и сам по себе не доказывает эволюционное происхождение.",
    ),
    (
        "wizard.scenario_help",
        "Выберите именованный воспроизводимый стартовый рецепт. Режим и сценарий независимы: один режим может работать на любом сценарии, а сценарий не переопределяет режим.",
    ),
    (
        "wizard.config_help",
        "Просмотрите/отредактируйте черновик полей сценария как вход WorldConfig. Правка черновика локальна для UI и не меняет запущенный мир.",
    ),
    (
        "wizard.review_help",
        "Подтвердите разделение трёх сущностей: Mode (политика сессии), Scenario (стартовый рецепт), WorldConfig (черновик входа).",
    ),
    ("wizard.mode_help_label", "MODE · ПОЛИТИКА СЕССИИ"),
    ("wizard.scenario_help_label", "SCENARIO · СТАРТОВЫЙ РЕЦЕПТ"),
    ("wizard.config_help_label", "WORLDCONFIG · ЧЕРНОВИК ВХОДА"),
    ("wizard.review_help_label", "ПРОВЕРКА · ЧЕСТНАЯ ДОСТУПНОСТЬ"),
    ("wizard.honest_support", "Честная поддержка протокола/мира"),
    (
        "wizard.tool_availability",
        "Доступность инструментов режима",
    ),
    ("wizard.recommended", "Рекомендуемый сценарий"),
    ("wizard.session_intent", "Намерение сессии (только UI)"),
    ("wizard.apply_intent", "ПРИМЕНИТЬ КАК НАМЕРЕНИЕ СЕССИИ"),
    ("wizard.launch", "СОЗДАТЬ МИР · НЕДОСТУПНО"),
    (
        "wizard.launch_unavailable_title",
        "СОЗДАНИЕ МИРА НЕДОСТУПНО В ЭТОЙ СБОРКЕ",
    ),
    (
        "wizard.launch_unavailable_body",
        "Wire v1 и SimBridge не предоставляют команду CreateWorld/LaunchScenario; хост подключается только к фиксированному стартовому миру Genesis G0. Мастер валидирует поля и хранит UI-намерение сессии — он никогда не имитирует новый мир, seed или запуск сценария.",
    ),
    (
        "wizard.saved_intent",
        "Намерение сессии сохранено (только в UI; мир не создан).",
    ),
    (
        "wizard.invalid",
        "Исправьте ошибки валидации перед продолжением.",
    ),
    (
        "wizard.config_differs",
        "Черновик отличается от фикстуры сценария.",
    ),
    (
        "wizard.config_matches",
        "Черновик совпадает с фикстурой сценария.",
    ),
    ("wizard.field.seed", "Seed"),
    ("wizard.field.ticks", "Тики"),
    ("wizard.field.initial_cells", "Начальные клетки"),
    ("wizard.field.width", "Ширина мира (клетки)"),
    ("wizard.field.height", "Высота мира (клетки)"),
    ("wizard.field.mutation", "Мутации включены"),
    ("wizard.field.mutation_rate", "Частота мутаций (ppm)"),
    ("wizard.field.light", "Свет q16"),
    ("wizard.field.nutrients", "Нутриенты q16"),
    ("wizard.field.toxins", "Токсины q16"),
    ("wizard.field.temperature", "Температура q16"),
    ("wizard.error.empty", "Поле обязательно."),
    ("wizard.error.unsigned", "Должно быть беззнаковым целым."),
    ("wizard.error.positive", "Должно быть больше нуля."),
    (
        "wizard.error.integer",
        "Должно быть знаковым 32-битным целым.",
    ),
    (
        "wizard.error.mutation_rate",
        "Мутации включены, но mutation_rate_ppm = 0.",
    ),
    (
        "tool.time_control",
        "Управление временем (Play/Pause/Step/CancelStep/SetSpeed)",
    ),
    (
        "tool.observation",
        "Наблюдение (сводка/клетка/геном/дизассемблирование)",
    ),
    ("tool.genome_read", "Просмотр генома только для чтения"),
    ("tool.trace_debug", "Живая трасса и cell-scoped breakpoints"),
    ("tool.environment_edit", "Правка среды (EditEnvironment)"),
    (
        "tool.genome_apply",
        "Применение черновика генома (EditGenome)",
    ),
    ("tool.genome_inject", "Инъекция генома (InjectGenome)"),
    ("tool.multi_genome", "Смешанные основатели / старт арены"),
    ("tool.selection", "Искусственный отбор / SelectionOrigin"),
    ("tool.analytics", "Запросы аналитики / линии происхождения"),
    ("tool.multi_world", "Мультимирный запуск / сравнение"),
    (
        "wizard.edit_hint",
        "Кликните поле, вводите цифры (минус для q16), Backspace — стереть, Enter — завершить. Правки черновика только в UI.",
    ),
    ("wizard.current_mode", "Текущий режим"),
    ("wizard.current_scenario", "Текущий сценарий"),
    ("wizard.go_back", "НАЗАД К ТЕКУЩЕМУ МИРУ"),
    ("wizard.close", "ЗАКРЫТЬ МАСТЕР"),
    ("settings.title", "НАСТРОЙКИ · ЛОКАЛЬНАЯ UI-СЕССИЯ"),
    ("settings.language", "Язык / Language"),
    (
        "settings.language_help",
        "Мгновенно переключает локализованные элементы UI. ISA-мнемоники, стабильные ID и единицы (u, E, Q16.16, raw, Hz) не переводятся.",
    ),
    ("settings.onboarding", "Обучение"),
    (
        "settings.onboarding_help",
        "Обучение объясняет существующие инструменты UI и не подыгрывает симуляции. Прогресс, скрытие и текущий шаг хранятся только в UI-сессии.",
    ),
    ("settings.layout", "Адаптивная раскладка"),
    (
        "settings.layout_help",
        "Панели сворачиваются и меняют размер независимо; раскладка локальна для UI и не сохраняется в мире, checkpoint или state_hash.",
    ),
    ("settings.layout_reset", "СБРОСИТЬ РАСКЛАДКУ"),
    ("settings.onboarding_reset", "СБРОСИТЬ ОБУЧЕНИЕ"),
    ("settings.visual", "Визуальные предпочтения"),
    ("settings.reduced_motion", "Меньше движения"),
    (
        "settings.reduced_motion_help",
        "Принудительно ставит alpha = 1 и отключает необязательную интерполяционную анимацию; статические маркеры остаются.",
    ),
    ("settings.scale", "Масштаб UI %"),
    (
        "settings.scale_help",
        "Допустимый диапазон 75–200%; хранится только в UI-сессии.",
    ),
    ("settings.a11y", "Доступность"),
    (
        "settings.a11y_help",
        "Модель клавиатурного фокуса, видимое focus-ring (2 px cyan, отступ 2 px), hit-area 24×24 и нецветовые статусы реализованы в desktop-оболочке.",
    ),
    ("settings.accesskit", "AccessKit/платформенное дерево"),
    ("settings.close", "ЗАКРЫТЬ НАСТРОЙКИ"),
    (
        "settings.world_untouched",
        "Настройки не отправляют команды симуляции и не меняют состояние мира.",
    ),
    ("palette.title", "ПАЛИТРА КОМАНД"),
    (
        "palette.hint",
        "Ввод — фильтр · ↑/↓ — выбор · Enter — выполнить · Esc — закрыть · ISA-мнемоники, панели и недоступные действия перечислены с причинами",
    ),
    (
        "palette.placeholder",
        "Поиск команд, панелей, визуальных режимов, мнемоник ISA v1…",
    ),
    ("palette.no_matches", "Нет подходящих команд."),
    ("palette.group.action", "ДЕЙСТВИЕ"),
    ("palette.group.panel", "ПАНЕЛЬ"),
    ("palette.group.visual", "ВИЗУАЛЬНЫЙ РЕЖИМ"),
    ("palette.group.settings", "СЕССИЯ / НАСТРОЙКИ"),
    ("palette.group.reference", "СПРАВКА ISA v1"),
    ("palette.action.play", "Запустить"),
    ("palette.action.pause", "Пауза"),
    ("palette.action.step", "Шаг на один тик"),
    ("palette.action.fit_world", "Вписать мир во вьюпорт"),
    ("palette.action.reset_zoom", "Сбросить масштаб к 1×"),
    ("palette.action.new_world", "Мастер нового мира…"),
    ("palette.action.open_settings", "Открыть настройки…"),
    (
        "palette.action.toggle_onboarding",
        "Показать/скрыть обучение",
    ),
    ("palette.action.reset_layout", "Сбросить раскладку"),
    (
        "palette.action.reset_onboarding",
        "Сбросить прогресс обучения",
    ),
    (
        "palette.action.toggle_reduced_motion",
        "Переключить меньше движения",
    ),
    ("palette.action.language_en", "Language: English"),
    ("palette.action.language_ru", "Язык: Русский"),
    ("palette.action.show_panel", "Показать панель"),
    ("palette.action.hide_panel", "Скрыть панель"),
    (
        "palette.action.unavailable_edit_environment",
        "Правка среды (God Mode)",
    ),
    (
        "palette.action.unavailable_inject_genome",
        "Инъекция генома",
    ),
    (
        "palette.action.unavailable_save_checkpoint",
        "Сохранить checkpoint / форк ветки",
    ),
    (
        "palette.action.unavailable_apply_genome",
        "Применить правку генома",
    ),
    (
        "palette.action.unavailable_analytics",
        "Открыть аналитику / линию происхождения",
    ),
    (
        "palette.reason.sim_state",
        "Недоступно в текущем состоянии симуляции или пока команда в ожидании.",
    ),
    (
        "palette.reason.reference_only",
        "Справочная запись ISA v1 только для чтения — не исполняемая команда.",
    ),
    (
        "palette.reference_detail",
        "Мнемоника ISA v1 (не переводится) · см. docs/isa-v1.md и дизассемблер Genome Viewer",
    ),
    (
        "unavailable.world_create",
        "Недоступно: в wire v1/SimBridge нет команды CreateWorld/LaunchScenario; desktop подключается к уже существующему миру хоста.",
    ),
    (
        "unavailable.edit_environment",
        "Недоступно: EditEnvironment зарезервирована в wire v1; v2-предложения, исполнение хостом и policy-sidecar отложены.",
    ),
    (
        "unavailable.inject_genome",
        "Недоступно: InjectGenome зарезервирована в wire v1; исполнение v2-интервенций отложено.",
    ),
    (
        "unavailable.edit_genome",
        "Недоступно: EditGenome зарезервирована в wire v1; apply редактора генома в бэклоге.",
    ),
    (
        "unavailable.replace_genome",
        "Недоступно: ReplaceGenome зарезервирована в wire v1.",
    ),
    (
        "unavailable.multi_genome",
        "Недоступно: сценарий v1 задаёт один геном на прогон; смешанные основатели/мультигеномная арена не поддержаны.",
    ),
    (
        "unavailable.selection_origin",
        "Недоступно: SelectionOrigin отсутствует в wire v1; провенанс пока нельзя записать.",
    ),
    (
        "unavailable.analytics",
        "Недоступно: GetAnalytics/GetMilestones/GetLineage не существуют в v1.",
    ),
    (
        "unavailable.field_query",
        "Недоступно: GetField отсутствует в v1, а кадры планировщика не содержат тайлов полей.",
    ),
    (
        "unavailable.checkpoint_ui",
        "Недоступно как прямое действие палитры: используйте панель Checkpoints / Timeline (Ctrl+Shift+K) для сохранения, восстановления и форка.",
    ),
    (
        "unavailable.genome_apply",
        "Недоступно: транспорт protocol v2 и применение хостом (VIT-65) не подключены; Genome Lab поддерживает только локальный черновик/валидацию/сравнение/VM-only песочницу.",
    ),
    (
        "unavailable.sandbox",
        "Недоступно: VM-only песочница не подключена в этой оболочке.",
    ),
    (
        "unavailable.ecosystem_mechanics",
        "Недоступно: механики экосистемы этапа 6 не завершены.",
    ),
    (
        "unavailable.multi_world",
        "Недоступно: эта desktop-оболочка управляет одним подключённым миром хоста; сравнение миров недоступно.",
    ),
    (
        "unavailable.not_wired_ui",
        "Недоступно: поддержка хоста/протокола или подключение UI для этого действия ещё ожидаются.",
    ),
    (
        "a11y.accesskit",
        "AccessKit: НЕ ПОДКЛЮЧЁН в этой сборке (честное состояние спайка: мост платформенного дерева доступности и новая зависимость не добавлялись; клавиатура, фокус и нецветовые статусы реализованы внутри приложения).",
    ),
    (
        "a11y.focus_ring",
        "Focus ring: 2 px cyan #4DE8FF, отступ 2 px, всегда виден при перемещении клавиатурного фокуса.",
    ),
    (
        "a11y.non_color",
        "Статусы всегда несут глиф + текст + паттерн рамки; цвет никогда не единственный канал.",
    ),
    ("a11y.status.running", "RUNNING"),
    ("a11y.status.paused", "PAUSED"),
    ("a11y.status.stepping", "STEPPING"),
    ("a11y.status.restoring", "RESTORING"),
    ("a11y.status.error", "ERROR"),
    ("a11y.status.intervention", "INTERVENTION"),
    ("a11y.status.replay", "REPLAY"),
    ("a11y.status.breakpoint", "BREAKPOINT"),
    ("a11y.status.unavailable", "UNAVAILABLE"),
    ("a11y.status.dead", "DEAD / NOT IN CURRENT FRAME"),
    // Genome Lab (VIT-70)
    ("lab.open_button", "ОТКРЫТЬ GENOME LAB…"),
    (
        "lab.title",
        "GENOME LAB · ЧЕРНОВИК / СРАВНЕНИЕ / VM-ПЕСОЧНИЦА",
    ),
    (
        "lab.subtitle",
        "Только локальный черновик · без мутации живого мира · VM-only песочница изолирована",
    ),
    ("lab.close", "ЗАКРЫТЬ"),
    ("lab.tab.editor", "РЕДАКТОР"),
    ("lab.tab.compare", "СРАВНЕНИЕ"),
    ("lab.tab.sandbox", "ПЕСОЧНИЦА"),
    ("lab.tab.apply", "БЕЗОПАСНОЕ ПРИМЕНЕНИЕ"),
    (
        "lab.no_draft",
        "Геном не загружен. Выберите клетку, чтобы GetGenome загрузил текущий геном в локальный черновик.",
    ),
    (
        "lab.load_hint",
        "GetGenome загружает VGEN-байты выбранной клетки; правки создают неизменяемые ревизии черновика.",
    ),
    ("lab.reload_selected", "ЗАГРУЗИТЬ ГЕНОМ КЛЕТКИ"),
    ("lab.loaded", "Геном загружен в локальный черновик."),
    ("lab.source", "Исходный геном"),
    ("lab.draft", "Черновик"),
    ("lab.revision", "Ревизия"),
    ("lab.state", "Состояние FSM"),
    ("lab.digest", "Дайджест"),
    (
        "lab.dirty",
        "НЕСОХРАНЁННЫЕ ПРАВКИ · Ctrl+S фиксирует новую ревизию черновика",
    ),
    ("lab.clean", "Буфер совпадает с зафиксированной ревизией"),
    ("lab.save_draft", "СОХРАНИТЬ ЧЕРНОВИК (Ctrl+S)"),
    ("lab.validate", "ВАЛИДИРОВАТЬ"),
    ("lab.revert", "ОТКАТИТЬ БУФЕР"),
    (
        "lab.reverted",
        "Несохранённые правки откачены к зафиксированной ревизии.",
    ),
    (
        "lab.saved_revision",
        "Зафиксирована новая неизменяемая ревизия черновика.",
    ),
    (
        "lab.edit_rollback",
        "Устаревшая ревизия: правка отклонена, буфер откачен.",
    ),
    (
        "lab.validated",
        "Отчёт валидации обновлён для текущей ревизии.",
    ),
    ("lab.editor", "Редактор · соответствие строк ↔ инструкций"),
    (
        "lab.editor_help",
        "Вводите ассемблер. Пробел вставляет пробел; Ctrl+S сохраняет черновик (не checkpoint). Соответствие предполагаемое по позиции.",
    ),
    (
        "lab.editor_map_stale",
        "В буфере несохранённые правки; карта отражает только зафиксированную ревизию.",
    ),
    ("lab.no_instruction", "— (директива/комментарий)"),
    ("lab.validation", "Отчёт валидации"),
    (
        "lab.validation_not_run",
        "Ещё не валидирован — нажмите ВАЛИДИРОВАТЬ.",
    ),
    ("lab.validation_valid", "VALID · структурных ошибок нет"),
    (
        "lab.validation_invalid",
        "INVALID · структурные ошибки блокируют apply",
    ),
    ("lab.validation_error", "Ошибка валидации: {}"),
    (
        "lab.structural_errors",
        "Структурные / ассемблерные ошибки ({})",
    ),
    ("lab.no_structural_errors", "Нет"),
    (
        "lab.runtime_warnings",
        "Семантические / runtime-risk предупреждения ({})",
    ),
    ("lab.no_warnings", "Нет"),
    (
        "lab.runtime_faults",
        "Runtime faults (только песочница) ({})",
    ),
    (
        "lab.no_runtime_faults",
        "Runtime faults песочницы не записаны.",
    ),
    (
        "lab.runtime_faults_note",
        "FaultKind берётся только из изолированного исполнения песочницы; валидация не выдумывает runtime faults.",
    ),
    ("lab.compare", "Сравнение (предполагаемое выравнивание)"),
    (
        "lab.compare_label",
        "Inferred alignment · no stable gene id",
    ),
    ("lab.compare_left", "СЛЕВА"),
    ("lab.compare_right", "СПРАВА"),
    ("lab.compare_base", "БАЗА"),
    ("lab.compare_parent", "РОДИТЕЛЬ"),
    ("lab.compare_current", "ТЕКУЩИЙ"),
    ("lab.compare_revision", "РЕВ"),
    ("lab.compare_run", "СРАВНИТЬ"),
    ("lab.compare_to_base", "ТЕКУЩИЙ vs БАЗА"),
    ("lab.compare_to_parent", "ТЕКУЩИЙ vs РОДИТЕЛЬ"),
    ("lab.compare_identical", "ИДЕНТИЧНЫ"),
    ("lab.compare_changed", "ОТЛИЧАЮТСЯ"),
    ("lab.compare_error", "Ошибка сравнения: {}"),
    ("lab.compare_no_report", "Отчёта сравнения ещё нет."),
    ("lab.compare_distance", "Структурных изменений: {}"),
    ("lab.compare_genes", "Гены ({})"),
    ("lab.compare_gene_added", "+ ДОБАВЛЕН"),
    ("lab.compare_gene_removed", "− УДАЛЁН"),
    ("lab.compare_gene_modified", "~ ИЗМЕНЁН"),
    ("lab.compare_instr", "Инструкции"),
    ("lab.compare_instr_replaced", "~ ЗАМЕНА"),
    ("lab.compare_instr_inserted", "+ ВСТАВКА"),
    ("lab.compare_instr_removed", "− УДАЛЕНИЕ"),
    ("lab.compare_constants", "Константы ({})"),
    ("lab.compare_noncoding", "Non-coding"),
    (
        "lab.compare_note",
        "Выравнивание по позиции предполагается; без измерений и SelectionOrigin не утверждается приспособленность или «лучше/хуже».",
    ),
    ("lab.sandbox", "VM-only песочница"),
    (
        "lab.sandbox_note",
        "Изолированный GeneVM · не влияет на живой мир, state_hash, RNG, очереди или интервенции.",
    ),
    ("lab.sandbox_fixture", "Фикстура сенсоров"),
    ("lab.fixture_zeroed", "НУЛИ"),
    ("lab.fixture_nutrient", "БОГАТАЯ ПИТАНИЕМ"),
    ("lab.fixture_stress", "СТРЕСС"),
    ("lab.sandbox_start", "СБРОС / СТАРТ"),
    ("lab.sandbox_step", "ШАГ ИНСТР"),
    ("lab.sandbox_run", "ЗАПУСК"),
    (
        "lab.sandbox_status",
        "Шаги {}/{} · топливо {} E ({} raw) · faults {}",
    ),
    ("lab.sandbox_stop", "Причина остановки: {}"),
    ("lab.sandbox_running", "ВЫПОЛНЯЕТСЯ"),
    ("lab.sandbox_stopped", "ОСТАНОВЛЕН · {}"),
    ("lab.sandbox_not_started", "Не запущена."),
    (
        "lab.sandbox_stale",
        "Результат песочницы относится к старой ревизии черновика; сбросьте её для текущего черновика.",
    ),
    ("lab.sandbox_error", "Ошибка песочницы: {}"),
    (
        "lab.sandbox_trace",
        "Кольцо трассы ({} записей · ёмкость {} · отброшено {})",
    ),
    ("lab.sandbox_trace_empty", "Событий трассы пока нет."),
    ("lab.sandbox_registers", "Регистры R0..R15"),
    ("lab.sandbox_memory", "Память (16 слов)"),
    ("lab.sandbox_actions", "Намерения действий ({})"),
    (
        "lab.sandbox_last_step",
        "Последний шаг: executed={} · ген G{} · PC{} · fault={}",
    ),
    (
        "lab.sandbox_unavailable",
        "Недоступно в VM-only песочнице (нет живого мира/разрешения действий/живых сенсоров)",
    ),
    (
        "lab.sandbox_breakpoints",
        "Точки останова: недоступны — песочница genome-lab шагает по инструкциям и игнорирует breakpoints (причина Breakpoint зарезервирована).",
    ),
    ("lab.sandbox_faults", "Runtime faults ({})"),
    ("lab.apply", "Безопасное применение"),
    ("lab.apply_open", "ОТКРЫТЬ ДИАЛОГ БЕЗОПАСНОГО ПРИМЕНЕНИЯ…"),
    (
        "lab.apply_note",
        "Черновик ≠ интервенция. Изменение мира возможно только через protocol v2 ProposeIntervention → ApproveProposal → ExecuteIntervention.",
    ),
    (
        "lab.apply_title",
        "БЕЗОПАСНОЕ ПРИМЕНЕНИЕ · ПРОВЕРКА ПЕРЕД ОДОБРЕНИЕМ",
    ),
    ("lab.apply_target", "Цель"),
    (
        "lab.apply_target_replace",
        "Заменить геном + сбросить VM (выбранная клетка)",
    ),
    (
        "lab.apply_target_inject",
        "Инъекция генома (новая клетка-основатель)",
    ),
    ("lab.apply_origin", "Selection origin (выбор черновика)"),
    (
        "lab.apply_origin_cell",
        "SelectionOrigin текущей клетки: Unavailable — GetCell v1 его не передаёт.",
    ),
    (
        "lab.apply_origin_note",
        "SelectionOriginV1 в предложении: {} (хост пишет provenance sidecar; никогда не Evolved).",
    ),
    (
        "lab.apply_checkpoint",
        "Checkpoint / ветка: нужен durable checkpoint-before + новая ветка, затем checkpoint-after (UserIntervention). Исполнение checkpoint/ветки хостом: Unavailable до VIT-65.",
    ),
    ("lab.apply_diff", "Diff относительно базы"),
    ("lab.apply_validation", "Валидация"),
    ("lab.apply_sandbox", "Результат песочницы"),
    ("lab.apply_sandbox_not_run", "Не запущена для этой ревизии"),
    ("lab.apply_preconditions", "Предусловия"),
    ("lab.apply_expected_cell", "Ожидаемый геном клетки"),
    (
        "lab.apply_content_hash",
        "Хеш содержимого предложения (BLAKE3 VGV2PROP1)",
    ),
    ("lab.apply_idempotency", "Ключ идемпотентности"),
    ("lab.apply_step_review", "1 · ПРОВЕРКА"),
    ("lab.apply_step_propose", "2 · ПРЕДЛОЖЕНИЕ ХОСТА"),
    ("lab.apply_step_approve", "3 · ОДОБРЕНИЕ В ДОВЕРЕННОМ UI"),
    ("lab.apply_step_execute", "4 · ИСПОЛНЕНИЕ"),
    ("lab.apply_propose", "ОТПРАВИТЬ PROPOSE (v2)"),
    (
        "lab.apply_propose_prepared",
        "ProposeInterventionV1 подготовлен; транспорт v2 SimBridge недоступен (VIT-65). Запрос не отправлен, мир не изменён.",
    ),
    (
        "lab.apply_proposal_pending",
        "Ожидание ProposalReceipt от хоста.",
    ),
    (
        "lab.apply_proposal_verified",
        "ProposalReceipt хоста проверен · proposal {}…",
    ),
    ("lab.apply_approve", "ОДОБРИТЬ В ДОВЕРЕННОМ ЛОКАЛЬНОМ UI"),
    (
        "lab.apply_approval_requested",
        "ApproveProposalV1 подготовлен; транспорт хоста v2 недоступен (VIT-65).",
    ),
    (
        "lab.apply_approval_valid",
        "ОДОБРЕНИЕ ДЕЙСТВИТЕЛЬНО · одноразовое · истекает на тике {}",
    ),
    ("lab.apply_approval_expired", "ОДОБРЕНИЕ ИСТЕКЛО на тике {}"),
    (
        "lab.apply_approval_used",
        "ОДОБРЕНИЕ ИСПОЛЬЗОВАНО (одноразовое)",
    ),
    ("lab.apply_approval_none", "ApprovalV1 от хоста ещё нет."),
    ("lab.apply_execute", "EXECUTE (v2)"),
    (
        "lab.apply_execute_unavailable",
        "ExecuteInterventionV1 заблокирован: транспорт v2 SimBridge и исполнение хостом недоступны (VIT-65). Мир не изменён.",
    ),
    (
        "lab.apply_execute_dispatched",
        "ExecuteInterventionV1 отправлен; ожидание InterventionApplied от хоста.",
    ),
    (
        "lab.apply_applied",
        "ПРИМЕНЕНО (подтверждено хостом) · checkpoint before {}…",
    ),
    ("lab.apply_close", "ЗАКРЫТЬ"),
    ("lab.apply_refresh", "ОБНОВИТЬ ПРОВЕРКУ"),
    ("lab.apply_error", "Применение заблокировано: {}"),
    (
        "lab.apply_transport_unavailable",
        "Недоступно: в SimBridge нет транспорта protocol v2 для интервенций (VIT-65).",
    ),
    (
        "lab.apply_block.no_draft",
        "Сначала загрузите черновик генома.",
    ),
    (
        "lab.apply_block.not_validated",
        "Черновик должен быть валидирован и валиден перед проверкой применения.",
    ),
    (
        "lab.apply_block.invalid",
        "В черновике структурные ошибки; применение заблокировано.",
    ),
    (
        "lab.apply_block.no_context",
        "Нет закоммиченного контекста мира для предусловий применения.",
    ),
    (
        "lab.apply_block.no_cell",
        "Выберите живую клетку для замены её генома.",
    ),
    (
        "lab.apply_block.invalid_origin",
        "SelectionOrigin для геномных интервенций должен быть UserDirected или Mixed.",
    ),
    (
        "lab.apply_block.protocol",
        "Ошибка валидации protocol v2: {}",
    ),
    (
        "lab.apply_block.content_mismatch",
        "Содержимое/хеш предложения не совпадают с проверенным черновиком.",
    ),
    (
        "lab.apply_block.not_proposed",
        "Полученного от хоста proposal receipt ещё нет.",
    ),
    ("lab.apply_block.not_approved", "Одобрения хоста ещё нет."),
    (
        "lab.apply_block.approval_mismatch",
        "Привязка одобрения не соответствует предложению этого доверенного UI.",
    ),
    ("lab.apply_block.approval_expired", "Срок одобрения истёк."),
    (
        "lab.apply_block.approval_used",
        "Одобрение уже использовано (одноразовое).",
    ),
    (
        "lab.apply_block.invalid_expiry",
        "Запрошенный срок одобрения должен быть позже текущего тика.",
    ),
    (
        "lab.apply_block.not_dispatched",
        "ExecuteIntervention не был отправлен.",
    ),
    ("lab.err.no_draft", "Черновик не загружен."),
    ("lab.err.stale_revision", "Устаревшая ревизия черновика."),
    ("lab.err.unknown_draft", "Неизвестный черновик."),
    ("lab.err.invalid_line", "Некорректная строка исходника."),
    ("lab.err.uncompiled", "Черновик не компилируется."),
    (
        "lab.err.unknown_instruction",
        "Неизвестная позиция инструкции.",
    ),
    (
        "lab.err.stale_word",
        "Слово инструкции изменено параллельно.",
    ),
    ("lab.err.lab", "Ошибка Genome Lab."),
    ("palette.action.open_genome_lab", "Открыть Genome Lab…"),
    (
        "palette.action.open_checkpoints",
        "Открыть Checkpoints / Timeline…",
    ),
    // Checkpoints / Timeline panel (VIT-80)
    ("checkpoint.rail", "C"),
    ("checkpoint.title", "CHECKPOINTS / TIMELINE"),
    (
        "checkpoint.subtitle",
        "Сохранение, восстановление и форк durable checkpoint через репозиторий хоста (protocol v1).",
    ),
    ("checkpoint.active_world", "МИР"),
    ("checkpoint.active_branch", "АКТИВНАЯ ВЕТКА"),
    ("checkpoint.active_epoch", "ЭПОХА"),
    ("checkpoint.browse_branch", "ПРОСМАТРИВАЕМАЯ ВЕТКА"),
    ("checkpoint.branch_initial", "начальная"),
    ("checkpoint.branch_forked", "форк"),
    ("checkpoint.branch_active_tag", "АКТИВНАЯ"),
    ("checkpoint.available", "ДОСТУПНО"),
    ("checkpoint.unavailable", "НЕДОСТУПНО"),
    (
        "checkpoint.unavailable_detail",
        "Персистентность не подключена к этому мосту: {}",
    ),
    ("checkpoint.repo", "РЕПОЗИТОРИЙ"),
    ("checkpoint.save_title", "СОХРАНИТЬ CHECKPOINT"),
    ("checkpoint.label", "МЕТКА"),
    (
        "checkpoint.label_placeholder",
        "необязательная метка (до 256 байт)",
    ),
    ("checkpoint.reason", "ПРИЧИНА"),
    ("checkpoint.pin", "PIN"),
    ("checkpoint.pin_on", "★ ЗАКРЕПЛЁН"),
    ("checkpoint.pin_off", "☆ НЕ ЗАКРЕПЛЁН"),
    ("checkpoint.save_button", "СОХРАНИТЬ"),
    ("checkpoint.save_status", "ЗАДАЧА СОХРАНЕНИЯ"),
    ("checkpoint.job_id", "ЗАДАЧА"),
    ("checkpoint.job_capture_tick", "ТИК ЗАХВАТА"),
    ("checkpoint.job_checkpoint", "CHECKPOINT"),
    ("checkpoint.job_polls", "ОПРОСЫ"),
    ("checkpoint.job_retry", "ПОВТОРИТЬ ОПРОС"),
    ("checkpoint.job_none", "в этой сессии задач сохранения нет"),
    ("checkpoint.list_title", "CHECKPOINTS · ТЕКУЩАЯ ВЕТКА"),
    (
        "checkpoint.list_empty",
        "Для этой ветки ещё нет checkpoint.",
    ),
    ("checkpoint.list_loading", "Загрузка checkpoint…"),
    ("checkpoint.refresh", "ОБНОВИТЬ"),
    ("checkpoint.load_more", "ЗАГРУЗИТЬ ЕЩЁ"),
    ("checkpoint.inspect", "ПРОВЕРИТЬ ВЫБРАННЫЙ"),
    ("checkpoint.restore", "ВОССТАНОВИТЬ ВЫБРАННЫЙ"),
    ("checkpoint.fork", "ФОРК ОТ ВЫБРАННОГО"),
    ("checkpoint.tick", "ТИК"),
    (
        "checkpoint.created_unavailable",
        "created n/a (нет в CheckpointSummaryV1)",
    ),
    (
        "checkpoint.epoch_unavailable",
        "epoch n/a (нет в CheckpointSummaryV1)",
    ),
    ("checkpoint.pinned_yes", "★ закреплён"),
    ("checkpoint.pinned_no", "☆ не закреплён"),
    ("checkpoint.reasons", "ПРИЧИНЫ"),
    ("checkpoint.state_hash", "ХЕШ СОСТОЯНИЯ"),
    ("checkpoint.branch_id", "ВЕТКА"),
    ("checkpoint.parent", "РОДИТЕЛЬ"),
    (
        "checkpoint.fork_title",
        "ФОРК ВЕТКИ ОТ ВЫБРАННОГО CHECKPOINT",
    ),
    ("checkpoint.branch_name", "ИМЯ ВЕТКИ"),
    (
        "checkpoint.branch_placeholder",
        "1..=128 байт, без управляющих символов",
    ),
    (
        "checkpoint.last_action",
        "ПОСЛЕДНЕЕ ПОДТВЕРЖДЁННОЕ ДЕЙСТВИЕ",
    ),
    ("checkpoint.action.none", "нет"),
    (
        "checkpoint.action.saved",
        "✓ СОХРАНЕНО · задача {} · checkpoint {}… · тик {}",
    ),
    (
        "checkpoint.action.restored",
        "✓ ВОССТАНОВЛЕНО · checkpoint {}… · ветка {}… · эпоха {} · тик {} · rev {}",
    ),
    (
        "checkpoint.action.forked",
        "✓ ФОРК · ветка \"{}\" · {}… · эпоха {} · тик {} · rev {}",
    ),
    (
        "checkpoint.hint",
        "Tab переключает поля · ↑/↓ выбор checkpoint · Esc закрывает · Ctrl+Shift+K открывает/закрывает панель",
    ),
    ("checkpoint.focus_label", "ПОЛЕ МЕТКИ"),
    ("checkpoint.focus_branch", "ПОЛЕ ВЕТКИ"),
    ("checkpoint.focus_list", "СПИСОК CHECKPOINT"),
    ("checkpoint.focus_actions", "ДЕЙСТВИЯ"),
    ("checkpoint.error_title", "ПОСЛЕДНЯЯ ОШИБКА"),
    ("checkpoint.inspected_title", "ПРОВЕРЕННЫЙ CHECKPOINT"),
    ("checkpoint.op.save", "СОХРАНЕНИЕ"),
    ("checkpoint.op.restore", "ВОССТАНОВЛЕНИЕ"),
    ("checkpoint.op.fork", "ФОРК"),
    ("checkpoint.op.refresh", "ОБНОВЛЕНИЕ"),
    ("checkpoint.op.load_more", "ЗАГРУЗКА ЕЩЁ"),
    ("checkpoint.op.get_job", "GET JOB"),
    ("checkpoint.op.get_checkpoint", "GET CHECKPOINT"),
    ("checkpoint.err.refresh_needed", "требуется обновление"),
    ("checkpoint.err.label_too_long", "метка длиннее 256 байт"),
    ("checkpoint.err.invalid_label", "некорректная метка"),
    (
        "checkpoint.err.pause_required",
        "Сначала поставьте симуляцию на паузу (Restore/Fork допустимы только в Paused/Error)",
    ),
    (
        "checkpoint.err.select_checkpoint",
        "Сначала выберите checkpoint",
    ),
    (
        "checkpoint.err.unknown_checkpoint",
        "Checkpoint отсутствует в загруженном списке",
    ),
    (
        "checkpoint.err.branch_empty",
        "Имя ветки не может быть пустым",
    ),
    (
        "checkpoint.err.branch_too_long",
        "Имя ветки длиннее 128 байт",
    ),
    (
        "checkpoint.err.branch_control",
        "Имя ветки не должно содержать управляющие символы",
    ),
    (
        "checkpoint.err.job_timeout",
        "задача не достигла Committed/Failed за отведённые опросы; повторите или обновите",
    ),
    (
        "checkpoint.err.in_flight",
        "запрос checkpoint уже выполняется",
    ),
    (
        "checkpoint.err.unavailable",
        "персистентность checkpoint недоступна",
    ),
    (
        "checkpoint.err.invalid_job_status",
        "хост вернул некорректный статус задачи",
    ),
    ("checkpoint.job.queued", "В ОЧЕРЕДИ"),
    ("checkpoint.job.writing", "ЗАПИСЬ"),
    ("checkpoint.job.committed", "ЗАФИКСИРОВАНО"),
    ("checkpoint.job.failed", "ОШИБКА"),
    ("checkpoint.reason.manual", "вручную"),
    ("checkpoint.reason.autosave", "автосохранение"),
    ("checkpoint.reason.generation", "поколение"),
    ("checkpoint.reason.milestone", "веха"),
    ("checkpoint.reason.fork", "форк"),
    ("checkpoint.reason.population_crash", "падение популяции"),
    ("checkpoint.reason.extinction", "вымирание"),
    (
        "checkpoint.reason.user_intervention",
        "вмешательство пользователя",
    ),
    ("checkpoint.reason.branch_fork", "форк ветки"),
];

/// Deterministic linear lookup in one catalog (catalogs are small and kept in
/// source order; no hash-map iteration is involved).
fn find_in(catalog: &'static [(&'static str, &'static str)], key: &str) -> Option<&'static str> {
    catalog
        .iter()
        .find_map(|(candidate, value)| (*candidate == key).then_some(*value))
}

/// Resolves a key against explicit catalogs. Missing RU entries fall back to
/// EN with an explicit marker; unknown keys return an explicit missing marker.
pub fn resolve_from(
    en: &'static [(&'static str, &'static str)],
    ru: &'static [(&'static str, &'static str)],
    lang: Language,
    key: &str,
) -> String {
    let primary = match lang {
        Language::En => en,
        Language::Ru => ru,
    };
    if let Some(value) = find_in(primary, key) {
        return value.to_string();
    }
    if lang == Language::Ru
        && let Some(value) = find_in(en, key)
    {
        return format!("⟦EN fallback:{key}⟧ {value}");
    }
    format!("⟦missing:{key}⟧")
}

/// Translates a catalog key for the active UI language.
pub fn tr(lang: Language, key: &str) -> String {
    resolve_from(CATALOG_EN, CATALOG_RU, lang, key)
}

/// Returns true when both catalogs contain exactly the same key set and no
/// duplicate keys. Kept public for headless catalog-integrity tests and UI
/// diagnostics.
pub fn catalog_parity_report() -> Result<(), String> {
    let mut en_keys: Vec<&str> = CATALOG_EN.iter().map(|(key, _)| *key).collect();
    let mut ru_keys: Vec<&str> = CATALOG_RU.iter().map(|(key, _)| *key).collect();
    en_keys.sort_unstable();
    ru_keys.sort_unstable();
    if let Some(pair) = en_keys.windows(2).find(|pair| pair[0] == pair[1]) {
        return Err(format!("duplicate EN key: {}", pair[0]));
    }
    if let Some(pair) = ru_keys.windows(2).find(|pair| pair[0] == pair[1]) {
        return Err(format!("duplicate RU key: {}", pair[0]));
    }
    if let Some(key) = en_keys.iter().find(|key| !ru_keys.contains(key)) {
        return Err(format!("key missing from RU catalog: {key}"));
    }
    if let Some(key) = ru_keys.iter().find(|key| !en_keys.contains(key)) {
        return Err(format!("key missing from EN catalog: {key}"));
    }
    Ok(())
}

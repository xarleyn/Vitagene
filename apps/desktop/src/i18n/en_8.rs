pub(super) const EN_8: &[(&str, &str)] = &[
    // VIT-115: scenario catalog, real launch and capability-driven policy.
    (
        "wizard.launch_ready",
        "A new local SimHost can be launched from the validated scenario file and WorldConfig draft.",
    ),
    (
        "wizard.launch_hint",
        "Starts a new local SimHost from the validated scenario + draft, Paused on a new world_epoch. The existing session stays intact until the new host is ready.",
    ),
    (
        "wizard.review_required",
        "Advance to Review before launching.",
    ),
    (
        "wizard.scenario_available",
        "Scenario loaded and validated from the asset resolver",
    ),
    ("wizard.scenario_unavailable", "Scenario Unavailable"),
    (
        "wizard.launch_summary_title",
        "REAL LOCAL LAUNCH · START PAUSED",
    ),
    (
        "wizard.launch_summary_body",
        "Confirming creates a new session/SimHost from the scenario file + draft. It does not mutate the live world, does not change wire v1, and resets selection, subscriptions, traces and breakpoints only after the new host starts.",
    ),
    ("wizard.launching", "Starting new world in background…"),
    ("wizard.launched", "New world started (Paused)."),
    ("wizard.launch_failed", "World launch failed"),
    (
        "scenario.s4_predation_detritus.desc",
        "S4 short ecology fixture: G0 prey + G2 detritivore + G10 stalker on explicit positions; predation/detritus chain, no hidden subsidies.",
    ),
    (
        "scenario.s5_parasitism_transfer.desc",
        "S5 short ecology fixture: G0 host + G13 reef partner on a lattice; transfer/parasitism staging without hidden subsidies.",
    ),
    (
        "scenario.s6_mutualism_crossfeeding.desc",
        "S6 short ecology fixture: G0 phototroph + G8 recycler cross-feeding via abiotic decomposition and digestion.",
    ),
    (
        "scenario.s7_toxin_inhibition.desc",
        "S7 short ecology fixture: G0 sensitive cells + G5 repair-capable cells in deterministic toxin patches.",
    ),
    (
        "scenario.s8_seasonal_closed_cycle.desc",
        "S8 short ecology fixture: closed G0+G2+G8 community with light/temperature cycles and abiotic decomposition.",
    ),
    (
        "scenario.desktop_living.desc",
        "Desktop living-world preset: lagoon roster, periodic light and mutations; mirrors desktop_living_config.",
    ),
    (
        "tool.ecosystem_mechanics",
        "Ecosystem regime / trophic mechanics",
    ),
    (
        "unavailable.capabilities",
        "Unavailable: GetCapabilities reply from the attached host is missing or invalid.",
    ),
    (
        "unavailable.trace_capability",
        "Unavailable: GetCapabilities reports trace or breakpoints unsupported by this host.",
    ),
    (
        "unavailable.v2_host",
        "Unavailable: this source does not implement v2 interventions/queries.",
    ),
    (
        "unavailable.scenario_launch",
        "Unavailable: no validated scenario catalog entry is loaded for local launch.",
    ),
    (
        "unavailable.mode_policy",
        "Unavailable: the active game mode policy does not allow this tool.",
    ),
    (
        "palette.action.edit_environment",
        "Edit environment via Interventions (EditEnvironment)…",
    ),
    (
        "palette.action.inject_genome",
        "Inject genome via Genome Lab / Interventions (InjectGenome)…",
    ),
    (
        "palette.action.save_checkpoint",
        "Save checkpoint / fork branch…",
    ),
    (
        "palette.action.apply_genome",
        "Apply genome draft via Genome Lab (ReplaceGenomeResetVm / InjectGenome)…",
    ),
    (
        "palette.action.analytics",
        "Open analytics / lineage timeline…",
    ),
];

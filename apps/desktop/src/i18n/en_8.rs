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
        "scenario.s9_family_predation.desc",
        "S9 · Family hunters spare cells with the same marker and hunt unrelated neighbours.",
    ),
    (
        "scenario.s10_swarm_cohesion.desc",
        "S10 · Swarm cells seek and attach to relatives among unrelated neighbours.",
    ),
    (
        "scenario.s11_green_beard.desc",
        "S11 · A mimic exploits a shared family marker to get close to other hunters.",
    ),
    (
        "scenario.desktop_living.desc",
        "Lagoon 256×256. 64 cells at the center, hunting, recycling and a day/night cycle.",
    ),
    ("scenario.desktop_living.title", "Lagoon"),
    ("scenario.open_lagoon.title", "Open Lagoon"),
    ("scenario.tidal_archipelago.title", "Tidal Archipelago"),
    ("scenario.living_straits.title", "Living Straits"),
    ("scenario.reef_contact.title", "Reef Contact"),
    ("scenario.toxin_bloom.title", "Toxinotrophs in the Straits"),
    (
        "scenario.toxin_bloom.desc",
        "Cells harvest energy from toxins and detritus. In clean water toxinotrophs rest until the next plume.",
    ),
    (
        "scenario.reef_contact.desc",
        "Four scouts swim east. Watch for the first contact with rock. Each scout uses the direction of contact to steer away.",
    ),
    (
        "scenario.living_straits.desc",
        "Reefs block direct paths, currents shift and nutrients migrate with the seasons. A Pathfinder remembers the route to a meal and signals a Wake Follower.",
    ),
    ("straits.map", "Reefs and currents"),
    ("straits.feeding", "Nutrients and signals"),
    ("straits.drift", "Nutrient transport"),
    (
        "straits.reefs",
        "Pale edges mark reefs. Teal arrows show the current. Enable the nutrient layer to find feeding grounds.",
    ),
    ("season.growth", "Growth"),
    ("season.abundance", "Abundance"),
    ("season.turbidity", "Murky water"),
    ("season.lull", "Lull"),
    ("season.progress", "{} · tick {} of {}"),
    ("season.plume", "World debris → toxin this tick"),
    ("season.layers", "Show only light and toxin"),
    (
        "scenario.tidal_archipelago.desc",
        "Four shoals in a 768 × 768 world. Sunlit patches move and food runs low. During the murky season, some remains turn toxic. Can cleaners keep up?",
    ),
    ("scenario.breathing_lagoon.title", "Breathing Lagoon"),
    ("scenario.guarded_lagoon.title", "Ink Lagoon"),
    ("scenario.filter_bay.title", "Azure Bay"),
    ("scenario.filter_garden.title", "Cleaner Garden"),
    (
        "scenario.filter_garden.desc",
        "Eight mats share scarce oxygen with nearby cleaners. Mats release it by day. Cleaners spend it on toxins. Needles approach two pairs.",
    ),
    ("scenario.sunlit_refuge.title", "Sunlit Refuge"),
    (
        "scenario.sunlit_refuge.desc",
        "Ink keeps spores dormant. Sunlight and cleaners consume oxygen as they clear the water. Find the waking spores and watch sails dodge needles.",
    ),
    (
        "scenario.filter_bay.desc",
        "Two shoals start in toxic water. Wardens reinforce their membranes, while Cleaners spend oxygen to break down toxins. Show the Toxins layer and click Detox in Activity mode.",
    ),
    (
        "scenario.guarded_lagoon.desc",
        "Sails and Skimmers dodge sideways. Some Sails release a toxin that can hurt kin too. Choose Release or Defense in Activity to find them.",
    ),
    ("scenario.solar_corona.title", "Solar Corona"),
    ("scenario.living_corona.title", "Living Corona"),
    ("scenario.mending_corona.title", "Mending Corona"),
    ("scenario.pulse_corona.title", "Pulse Corona"),
    (
        "scenario.pulse_corona.desc",
        "Cells request energy and materials. Neighbors relay supplies along bonds. Select Transfer in Activity to follow a sender.",
    ),
    (
        "scenario.mending_corona.desc",
        "Cells pull wound edges together and share biomass and membrane through bonds. Track gaps and replacements in Activity.",
    ),
    (
        "scenario.living_corona.desc",
        "Bonded cells share protection, signal an attack and regrow lost tissue. Use Activity to follow the alarm.",
    ),
    (
        "scenario.solar_corona.desc",
        "25 cells share one genome. The core stores fuel by day and shares it at night. Hunters at the rim bite strangers while neighbours collect the remains. Switch to Activity to watch the exchange.",
    ),
    (
        "scenario.breathing_lagoon.desc",
        "By day the meadows feed their neighbours and release oxygen. At night grazers and scavengers compete for the last oxygen in the bay.",
    ),
    ("lab.library.g23_meadow", "Meadow"),
    ("lab.library.g24_bough", "Bough"),
    ("lab.library.g25_grazer", "Grazer"),
    ("lab.library.sail_guard", "Paired Sail"),
    ("lab.library.skimmer_guard", "Agile Skimmer"),
    ("lab.library.ink_sail", "Ink Sail"),
    ("lab.library.mantle", "Warden"),
    ("lab.library.filter", "Cleaner"),
    ("lab.library.alert_sail", "Alert Sail"),
    ("lab.library.armored_filter", "Armored Cleaner"),
    ("lab.library.toxin_bloom", "Toxinotroph"),
    ("lab.library.dawn_spore", "Dawn Spore"),
    ("wizard.workshop", "World editor"),
    ("wizard.library", "My scenarios"),
    ("lab.library.night_keeper", "Night Keeper"),
    ("lab.library.night_blind", "Night Blind"),
    ("lab.library.resting_fin", "Resting Fin"),
    ("lab.library.restless_fin", "Restless Fin"),
    ("lab.library.patcher", "Patcher"),
    ("lab.library.brittle", "Brittle"),
    ("lab.library.reclaim_sail", "Thrifty Sail"),
    ("lab.library.g26_corona", "Solar Corona"),
    ("lab.library.g27_mantle", "Living Corona"),
    ("lab.library.g28_suture", "Mending Corona"),
    ("lab.library.g29_pulse", "Pulse Corona"),
    ("lab.library.reef_scout", "Reef Scout · ruleset 10"),
    ("lab.library.pathfinder", "Pathfinder"),
    ("lab.library.wake_follower", "Wake Follower"),
    (
        "scenario.open_lagoon.desc",
        "512×512. Four groups of 32 cells. Hunters rest until hungry and spare kin. Sails form colonies and Skimmers eat the remains.",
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
        "Edit environment in Interventions…",
    ),
    (
        "palette.action.inject_genome",
        "Inject genome via Genome Lab or Interventions…",
    ),
    (
        "palette.action.save_checkpoint",
        "Save checkpoint / fork branch…",
    ),
    (
        "palette.action.apply_genome",
        "Apply genome draft via Genome Lab…",
    ),
    (
        "palette.action.analytics",
        "Open analytics / lineage timeline…",
    ),
    // VIT-142: Leaderboard / Hall of Fame overlay and candidate actions.
    ("leaderboard.title", "LEADERBOARD · HALL OF FAME"),
    (
        "leaderboard.subtitle",
        "Read-only snapshot-bound ranking of cell careers, genomes and lineages",
    ),
    (
        "leaderboard.hint",
        "Tab and arrows stay inside the panel · Enter opens details · Esc closes",
    ),
    (
        "leaderboard.unexpected_reply",
        "Unexpected leaderboard query reply",
    ),
    (
        "leaderboard.query_error",
        "Leaderboard query failed ({}): {}",
    ),
    (
        "leaderboard.notice.follow_unavailable",
        "◇ Cell #{} is not in the current frame; follow was not enabled.",
    ),
    (
        "leaderboard.notice.timeline_cell_missing",
        "◇ Opened Timeline; cell #{} is not in the current frame.",
    ),
    (
        "leaderboard.notice.lineage_missing",
        "◇ Opened World Browser; lineage #{} is not in the loaded lineage page.",
    ),
    (
        "palette.action.open_leaderboard",
        "Open Leaderboard / Hall of Fame",
    ),
    (
        "palette.action.open_leaderboard_detail",
        "Cells, genomes and lineages ranked from snapshot-bound career records",
    ),
    (
        "help.shortcut.leaderboard",
        "Open or close the Leaderboard / Hall of Fame overlay",
    ),
];

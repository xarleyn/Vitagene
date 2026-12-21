//! VIT-115 desktop scenario launch, shared parser/catalog and capability
//! policy tests.

use super::*;

use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use gpui::{TestApp, TestAppWindow};
use vitagene_protocol::sim::{CapabilitiesV1, GetWorldSummaryQueryV1, SimQueryV1, WorldSummaryV1};
use vitagene_scheduler::{SimConfig, Simulation};

use crate::assets::AssetResolver;
use crate::command_palette::{PaletteAvailability, PaletteContext, build_palette_entries};
use crate::game_modes::{
    GameMode, HostCapabilityFacts, ScenarioId, ToolAvailability, WizardStep, WorldConfigDraft,
};
use crate::i18n::{CATALOG_EN, CATALOG_RU};
use crate::scenario_catalog::ScenarioCatalog;
use crate::scenario_launch::PreparedScenarioLaunch;
use crate::scenario_shared::{
    apply_scenario, load_founders, parse_scenario_str, validate_scenario,
};
use crate::sim_bridge::{BridgeConfig, CheckpointSupport, V2BridgeResult};

const WAIT_TIMEOUT: Duration = Duration::from_secs(90);

#[test]
fn guarded_lagoon_templates_are_named_by_the_whole_genome() {
    use vitagene_protocol::{GenomeV1, sim::GenomeRefV1};
    let isa = u32::from(vitagene_genome::ISA_VERSION);
    let library = crate::genome_lab::library_genomes();
    assert!(library.starts_with(vitagene_scheduler::host::REFERENCE_GENOMES));
    for name in [
        "sail_guard",
        "skimmer_guard",
        "ink_sail",
        "mantle",
        "filter",
        "alert_sail",
        "armored_filter",
        "toxin_bloom",
        "dawn_spore",
        "reclaim_sail",
    ] {
        let index = library.iter().position(|(id, _)| *id == name).unwrap();
        let bytes = vitagene_genome::assemble(library[index].1)
            .unwrap()
            .encode()
            .unwrap();
        let id = GenomeRefV1::new(isa, GenomeV1::compute_genome_hash(isa, &bytes));
        for language in Language::ALL {
            let title = tr(language, &format!("lab.library.{name}"));
            assert!(!title.is_empty() && !title.contains("⟦missing:"));
            assert_eq!(
                crate::genome_lab::library_label(index, title.clone()),
                title
            );
            assert_eq!(
                DesktopRuntime::inspector_reference_name(language, &id),
                Some(title)
            );
        }
    }
}

#[test]
fn guarded_lagoon_starts_from_the_wizard_recipe_and_restores_mid_escape() {
    use crate::scenario_launch::StartupOptions;
    use vitagene_protocol::sim::FrameCellV1 as Cell;
    use vitagene_render::ObservedBehavior;
    use vitagene_scheduler::{HOST_BRANCH_ID, HOST_WORLD_ID};
    let options = StartupOptions::from_args(["--guarded-lagoon", "--start-paused"]);
    assert!(options.start_paused);
    let launch = PreparedScenarioLaunch::from_startup_options(options).unwrap();
    assert_eq!(launch.scenario_id, ScenarioId::GuardedLagoon);
    let catalog = ScenarioCatalog::load_from_env();
    let entry = catalog.entry(ScenarioId::GuardedLagoon).unwrap();
    let wizard = PreparedScenarioLaunch::from_catalog_entry(
        catalog.resolver(),
        entry,
        entry.draft.as_ref().unwrap(),
        GameMode::Ecosystem,
    )
    .unwrap();
    let ordinary =
        PreparedScenarioLaunch::from_startup_options(StartupOptions::from_args(["--open-lagoon"]))
            .unwrap();
    assert_eq!(ordinary.config, launch.config);
    assert_eq!(ordinary.founders.positions, launch.founders.positions);
    assert_eq!(wizard.config, launch.config);
    let mut sim = launch.build_simulation().unwrap();
    assert_eq!(
        sim.genesis_digest(),
        wizard.build_simulation().unwrap().genesis_digest()
    );
    sim.run_ticks(8).unwrap();
    let frame = sim
        .snapshot_frame(1, HOST_WORLD_ID, HOST_BRANCH_ID, 1)
        .unwrap();
    let mut releases = 0;
    let mut reinforcements = 0;
    for cell in &frame.cells {
        let flags = cell.visual_flags;
        if flags & Cell::TOXIN_RELEASE != 0 {
            releases += 1;
            assert_ne!(flags & Cell::REINFORCED, 0);
            assert_eq!(
                crate::ecology::behavior(flags),
                Some(ObservedBehavior::ReleasingToxin)
            );
        } else if flags & Cell::REINFORCED != 0 {
            reinforcements += 1;
            assert_eq!(
                crate::ecology::behavior(flags),
                Some(ObservedBehavior::Reinforcing)
            );
        }
    }
    assert!(releases > 0 && reinforcements > 0);
    assert_eq!(sim.counters().toxin_excretions, releases);
    let mut resumed =
        Simulation::from_snapshot_v2(&sim.to_snapshot_v2(HOST_WORLD_ID).unwrap()).unwrap();
    resumed.set_workers(2).unwrap();
    sim.run_ticks(32).unwrap();
    resumed.run_ticks(32).unwrap();
    assert!(sim.audit().balanced && resumed.audit().balanced);
    assert_eq!(sim.state_hash(), resumed.state_hash());
}

#[test]
fn garden_and_refuge_match_wizard_genesis_and_separate_both_toxin_flows() {
    use crate::scenario_launch::StartupOptions;
    use vitagene_scheduler::{GasMonitor, Ruleset};
    let catalog = ScenarioCatalog::load_from_env();
    for (flag, id, cells, rules) in [
        (
            "--filter-garden",
            ScenarioId::FilterGarden,
            18,
            Ruleset::EcologyV4,
        ),
        (
            "--sunlit-refuge",
            ScenarioId::SunlitRefuge,
            64,
            Ruleset::EcologyV5,
        ),
    ] {
        let launch = PreparedScenarioLaunch::from_startup_options(StartupOptions::from_args([
            flag,
            "--start-paused",
        ]))
        .unwrap();
        let entry = catalog.entry(id).unwrap();
        let wizard = PreparedScenarioLaunch::from_catalog_entry(
            catalog.resolver(),
            entry,
            entry.draft.as_ref().unwrap(),
            GameMode::Ecosystem,
        )
        .unwrap();
        let mut sim = launch.build_simulation().unwrap();
        assert_eq!(launch.scenario_id, id);
        assert_eq!(sim.config().ruleset, rules);
        assert_eq!(sim.cells().len(), cells);
        assert_eq!(
            wizard.build_simulation().unwrap().state_hash(),
            sim.state_hash()
        );
        let mut monitor = GasMonitor::new(&sim).unwrap();
        for _ in 0..60 {
            sim.step().unwrap();
            monitor.observe(&sim);
        }
        let report = monitor.report(&sim);
        assert!(report.total.detoxified_raw > 0);
        assert_eq!(
            report.total.photooxidized_raw > 0,
            rules.uses_photooxidation()
        );
        assert_eq!(report.total.oxygen_inflow_raw, 0);
        assert!(sim.audit().balanced);
    }
}

#[test]
fn filter_bay_tracks_successful_reactions_and_restarts_from_the_same_tick() {
    use crate::scenario_launch::StartupOptions;
    use vitagene_protocol::sim::FrameCellV1 as Cell;
    use vitagene_render::ObservedBehavior as Behavior;
    use vitagene_scheduler::{GasMonitor, HOST_BRANCH_ID, HOST_WORLD_ID};
    let options = StartupOptions::from_args(["--filter-bay", "--start-paused"]);
    assert!(options.start_paused);
    let launch = PreparedScenarioLaunch::from_startup_options(options).unwrap();
    assert_eq!(launch.scenario_id, ScenarioId::FilterBay);
    let catalog = ScenarioCatalog::load_from_env();
    let entry = catalog.entry(ScenarioId::FilterBay).unwrap();
    let wizard = PreparedScenarioLaunch::from_catalog_entry(
        catalog.resolver(),
        entry,
        entry.draft.as_ref().unwrap(),
        GameMode::Ecosystem,
    )
    .unwrap();
    let mut sim = launch.build_simulation().unwrap();
    assert_eq!(wizard.config, launch.config);
    assert_eq!(
        wizard.build_simulation().unwrap().genesis_digest(),
        sim.genesis_digest()
    );
    let mut monitor = GasMonitor::new(&sim).unwrap();
    let start = monitor.report(&sim);
    assert!(start.total.toxins_raw > 0);
    assert_eq!(start.total.detoxified_raw, 0);
    let mut taken = 0;
    for _ in 0..6 {
        sim.step().unwrap();
        monitor.observe(&sim);
        taken += sim.gas_activity().toxin_absorbed_raw;
    }
    let report = monitor.report(&sim);
    assert!(report.total.detoxified_raw > 0);
    assert!(taken >= report.total.detoxified_raw);
    assert_eq!(start.total.toxins_raw - report.total.toxins_raw, taken);
    let read = |s: &Simulation| {
        s.snapshot_frame(1, HOST_WORLD_ID, HOST_BRANCH_ID, 1)
            .unwrap()
            .cells
    };
    let mask = Cell::TOXIN_UPTAKE | Cell::DETOXIFICATION;
    let cells = read(&sim);
    assert!(cells.iter().any(|c| c.visual_flags & Cell::REINFORCED != 0));
    let cleaned = cells
        .iter()
        .filter(|c| c.visual_flags & Cell::DETOXIFICATION != 0)
        .count();
    assert_eq!(report.total.detoxified_raw, (cleaned as i64) << 16);
    assert!(cells.iter().any(|c| c.visual_flags & mask == mask));
    let action =
        |bits| crate::ecology::behavior(Cell::ACTIVITY_AVAILABLE | Cell::LIGHT_CAPTURE | bits);
    assert_eq!(action(mask), Some(Behavior::Detoxifying));
    assert_eq!(action(Cell::TOXIN_UPTAKE), Some(Behavior::TakingUpToxin));
    assert_eq!(
        action(mask | Cell::TOXIN_RELEASE),
        Some(Behavior::ReleasingToxin)
    );
    assert_eq!(crate::ecology::behavior(mask), None);
    let snapshot = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert!(read(&restored).iter().all(|c| c.visual_flags & mask == 0));
    assert_eq!(restored.state_hash(), sim.state_hash());
    restored.set_workers(2).unwrap();
    for _ in 0..60 {
        sim.step().unwrap();
        restored.step().unwrap();
        assert_eq!(sim.gas_activity(), restored.gas_activity());
    }
    assert!(sim.audit().balanced && restored.audit().balanced);
    assert_eq!(read(&sim), read(&restored));
    assert_eq!(sim.state_hash(), restored.state_hash());
}

// GPUI only records element bounds with debug assertions.
#[cfg(debug_assertions)]
#[test]
fn guarded_lagoon_activity_finds_emitters_and_reinforced_cells_while_paused() {
    use vitagene_protocol::sim::FrameCellV1 as Cell;
    check_activity_buttons(
        "--guarded-lagoon",
        &[
            ("jump-release", Cell::TOXIN_RELEASE),
            ("jump-defense", Cell::REINFORCED),
        ],
    );
}

#[cfg(debug_assertions)]
#[test]
fn filter_bay_finds_cleaners_and_opens_the_toxin_map_while_paused() {
    use vitagene_protocol::sim::FrameCellV1 as Cell;
    check_activity_buttons(
        "--filter-bay",
        &[
            ("jump-uptake", Cell::TOXIN_UPTAKE),
            ("jump-detox", Cell::DETOXIFICATION),
            ("jump-defense", Cell::REINFORCED),
        ],
    );
}

#[cfg(debug_assertions)]
fn check_activity_buttons(preset: &str, controls: &[(&'static str, u16)]) {
    check_activity_at(preset, 8, controls);
}

#[test]
fn pulse_demo_starts_with_a_wounded_rim_and_direct_energy_transfers() {
    let options = crate::scenario_launch::StartupOptions::from_args(["--pulse-demo"]);
    assert!(options.start_paused);
    let plan = PreparedScenarioLaunch::from_startup_options(options).unwrap();
    assert_eq!(plan.scenario_id, ScenarioId::PulseCorona);
    let mut sim = plan.build_simulation().unwrap();
    assert_eq!(sim.tick().get(), 120);
    assert!(sim.config().ruleset.uses_circulation());
    let mut first = None;
    for _ in 0..600 {
        sim.step().unwrap();
        if sim
            .tick_capture()
            .transfers
            .iter()
            .any(|t| t.substance == vitagene_protocol::sim::SIM_TRANSFER_ENERGY)
        {
            first.get_or_insert(sim.tick().get());
        }
    }
    assert!(first.is_some());
    assert_eq!(
        sim.state_hash_hex(),
        "2f5fd827ebdb6a73f25f981b33bcbb39f2b6c45c1bff4b2fc6eb8f99b60c8d5f"
    );
}

#[test]
fn wound_demo_opens_paused_at_the_cut_and_follows_the_same_repair() {
    let options = crate::scenario_launch::StartupOptions::from_args(["--mending-demo"]);
    assert!(options.start_paused);
    let plan = PreparedScenarioLaunch::from_startup_options(options).unwrap();
    assert_eq!(plan.scenario_id, ScenarioId::MendingCorona);
    let mut sim = plan.build_simulation().unwrap();
    assert_eq!(sim.tick().get(), 120);
    assert!(sim.config().ruleset.uses_wound_closure());
    sim.run_ticks(600).unwrap();
    assert_eq!(
        sim.state_hash_hex(),
        "ae7ea92817ea83dbc9f9220b4d5569009554404faf8b6493efc0e066b85b48ae"
    );
}

#[cfg(debug_assertions)]
#[test]
fn living_corona_activity_locates_the_alarm_wound_and_replacement() {
    use vitagene_protocol::sim::FrameCellV1 as Cell;
    check_activity_at("--living-corona", 60, &[("jump-alarm", Cell::ALARM)]);
    check_activity_at("--living-corona", 2676, &[("jump-gap", Cell::OPEN_GAP)]);
    check_activity_at("--living-corona", 2784, &[("jump-regrown", Cell::REGROWN)]);
    check_activity_at("--mending-demo", 120, &[("jump-gap", Cell::OPEN_GAP)]);
    check_activity_at("--pulse-demo", 150, &[("jump-transfer", Cell::TRANSFER)]);
}

#[cfg(debug_assertions)]
fn check_activity_at(preset: &str, tick: u64, controls: &[(&'static str, u16)]) {
    use crate::scenario_launch::StartupOptions;
    use crate::sim_bridge::SchedulerBackend;
    let plan =
        PreparedScenarioLaunch::from_startup_options(StartupOptions::from_args([preset])).unwrap();
    let mut sim = plan.build_simulation().unwrap();
    sim.run_ticks(tick.checked_sub(sim.tick().get()).unwrap())
        .unwrap();
    let host = vitagene_scheduler::SimHost::spawn(sim).unwrap();
    let bridge = SimBridge::spawn(
        Box::new(SchedulerBackend::from_host(host)),
        BridgeConfig::default(),
    );
    let mut app = gpui::TestAppContext::single();
    {
        let (view, cx) = app.add_window_view(|window, cx| {
            let mut runtime = DesktopRuntime::new_for_test(window, cx, bridge);
            runtime.poll_requested = false;
            runtime.set_color_mode(CellColorMode::ObservedBehavior, cx);
            runtime
        });
        cx.simulate_resize(gpui::size(px(1280.0), px(900.0)));
        wait_until(
            || {
                cx.update(|_, app| {
                    view.update(app, |runtime, cx| {
                        runtime.poll_bridge(Instant::now());
                        cx.notify();
                        runtime.frames.current_frame.is_some()
                    })
                })
            },
            "scenario activity frame",
        );
        if plan.scenario_id == ScenarioId::FilterBay {
            cx.update(|window, app| window.draw(app).clear(app));
            cx.run_until_parked();
            let bounds = cx.debug_bounds("gas-toxin-layer").expect("toxin map");
            cx.simulate_click(bounds.center(), gpui::Modifiers::none());
            cx.run_until_parked();
            cx.update(|_, app| {
                let runtime = view.read(app);
                assert_eq!(
                    runtime.field_layers.selected,
                    [crate::field_layers::TOXIN_LAYER_ID]
                );
            });
        }
        for &(selector, flag) in controls {
            let mut previous = None;
            let clicks = if flag == vitagene_protocol::sim::FrameCellV1::REGROWN {
                1
            } else {
                2
            };
            for _ in 0..clicks {
                cx.update(|window, app| window.draw(app).clear(app));
                cx.run_until_parked();
                let bounds = cx.debug_bounds(selector).expect("defense activity control");
                cx.simulate_click(bounds.center(), gpui::Modifiers::none());
                cx.run_until_parked();
                let current = cx.update(|_, app| {
                    let runtime = view.read(app);
                    assert_eq!(runtime.bridge.status().tick, tick);
                    let id = runtime
                        .shared
                        .borrow()
                        .selection
                        .as_ref()
                        .unwrap()
                        .cell_id();
                    let frame = runtime.frames.current_frame.as_ref().unwrap();
                    let cell = frame.cells.iter().find(|c| c.cell_id == id).unwrap();
                    assert_ne!(cell.visual_flags & flag, 0);
                    id
                });
                assert_ne!(previous, Some(current));
                previous = Some(current);
            }
        }
    }
    app.update(|cx| cx.shutdown());
}

#[test]
fn copy_loader_accepts_a_verified_root_and_rejects_truncation() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/scenarios/mending_corona_120.vgs");
    let copy = crate::scenario_launch::read_copy(&path).unwrap();
    assert_eq!(copy.tick().get(), 120);
    assert!(copy.audit().balanced);
    let dir = temp_dir("truncated-vgs");
    let truncated = dir.join("truncated.vgs");
    fs::write(&truncated, &fs::read(path).unwrap()[..16]).unwrap();
    assert!(crate::scenario_launch::read_copy(&truncated).is_err());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires a local paired_straits export"]
fn open_paired_copy_without_a_live_repository() {
    let path = std::path::PathBuf::from(std::env::var_os("VITAGENE_TRIAL_VGS").unwrap());
    let copy = crate::scenario_launch::read_copy(&path).unwrap();
    assert_eq!(copy.tick().get(), 37_384);
    assert_eq!(copy.cells().len(), 3366);
    assert!(copy.config().ruleset.uses_toxin_respiration());
    assert!(copy.audit().balanced);
    let host = vitagene_scheduler::SimHost::spawn(copy).unwrap();
    let mut app = gpui::TestAppContext::single();
    {
        let bridge = SimBridge::spawn(
            Box::new(crate::sim_bridge::SchedulerBackend::from_host(host)),
            Default::default(),
        );
        let (view, cx) =
            app.add_window_view(|window, cx| DesktopRuntime::new_for_test(window, cx, bridge));
        let until = Instant::now() + Duration::from_secs(12);
        while !cx.update(|_, app| {
            view.update(app, |runtime, _| {
                runtime.poll_bridge(Instant::now());
                runtime.frames.gas_report.is_some()
                    && runtime
                        .frames
                        .current_frame
                        .as_ref()
                        .is_some_and(|frame| frame.tick == 37_384)
            })
        }) {
            assert!(
                Instant::now() < until,
                "missing gas report at the copied tick"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    app.update(|cx| cx.shutdown());
}

#[test]
fn toxin_bloom_world_uses_the_new_profile_and_respects_pause() {
    use crate::scenario_launch::StartupOptions;
    let launch = PreparedScenarioLaunch::from_startup_options(StartupOptions::from_args([
        "--toxin-bloom",
        "--start-paused",
    ]))
    .unwrap();
    assert_eq!(launch.scenario_id, ScenarioId::ToxinBloom);
    let mut sim = launch.build_simulation().unwrap();
    assert!(sim.config().ruleset.uses_toxin_respiration());
    assert!(sim.config().ruleset.uses_straits());
    assert_eq!(sim.tick().get(), 0);
    let mut uptake = 0;
    let mut rested = false;
    for _ in 0..60 {
        sim.step().unwrap();
        uptake += sim.gas_activity().toxin_absorbed_raw;
        rested |= sim.cells().ids().any(|id| sim.is_dormant(id));
    }
    assert!(rested && uptake > 0);
    assert!(sim.audit().balanced);
}

#[test]
fn reef_contact_scouts_read_their_own_impacts_before_turning() {
    use crate::scenario_launch::StartupOptions;
    let launch = PreparedScenarioLaunch::from_startup_options(StartupOptions::from_args([
        "--reef-contact",
        "--start-paused",
    ]))
    .unwrap();
    assert_eq!(launch.scenario_id, ScenarioId::ReefContact);
    let mut sim = launch.build_simulation().unwrap();
    assert!(sim.config().ruleset.senses_obstacles());
    let mut waiting = sim.cells().ids().collect::<std::collections::BTreeSet<_>>();
    assert_eq!(waiting.len(), 4);
    let period = u64::from(sim.config().cadence.base_hz / sim.config().cadence.genevm_hz);
    for _ in 0..100 {
        sim.run_ticks(period - 1).unwrap();
        let before: Vec<_> = waiting
            .iter()
            .map(|&id| {
                (
                    id,
                    sim.cells().get(id).unwrap().position,
                    sim.sense_inputs(id).unwrap().received_signals[15],
                )
            })
            .collect();
        sim.step().unwrap();
        assert!(sim.audit().balanced);
        for (id, pos, mask) in before {
            let vm = sim.vm_state(id).unwrap();
            assert_eq!(vm.register(8), mask);
            if mask == 0 {
                assert_eq!(vm.register(2), 0);
                continue;
            }
            let after = sim.cells().get(id).unwrap().position;
            eprintln!(
                "scout {id:?} turned at {:?}, mask {mask}, {pos:?} -> {after:?}",
                sim.tick()
            );
            let (heading, retreat) = match mask >> 16 {
                16 => (2, after.x < pos.x),
                32 => (3, after.y < pos.y),
                64 => (0, after.x > pos.x),
                128 => (1, after.y > pos.y),
                other => panic!("unexpected first contact {other}"),
            };
            assert_eq!(vm.register(2), heading << 14);
            assert!(retreat);
            waiting.remove(&id);
        }
        if waiting.is_empty() {
            break;
        }
    }
    assert!(waiting.is_empty(), "still swimming east: {waiting:?}");
}

#[test]
fn living_straits_match_wizard_and_explicit_startup_and_keep_the_archipelago() {
    use crate::scenario_launch::StartupOptions;
    let standard = PreparedScenarioLaunch::from_startup_options(StartupOptions::default()).unwrap();
    let flags = StartupOptions::from_args(["--living-straits", "--start-paused"]);
    assert!(flags.start_paused);
    let explicit = PreparedScenarioLaunch::from_startup_options(flags).unwrap();
    let catalog = ScenarioCatalog::load_from_env();
    let recommended = GameMode::Ecosystem.recommended_scenario();
    assert_eq!(recommended, ScenarioId::LivingStraits);
    let entry = catalog.entry(recommended).unwrap();
    let wizard = PreparedScenarioLaunch::from_catalog_entry(
        catalog.resolver(),
        entry,
        entry.draft.as_ref().unwrap(),
        GameMode::Ecosystem,
    )
    .unwrap();
    let sim = standard.build_simulation().unwrap();
    assert!(sim.config().ruleset.uses_straits());
    let old = PreparedScenarioLaunch::from_startup_options(StartupOptions::from_args([
        "--tidal-archipelago",
    ]))
    .unwrap();
    assert_eq!(old.scenario_id, ScenarioId::TidalArchipelago);
    assert_eq!(old.config.ruleset as u32, 6);
    assert_eq!(old.build_simulation().unwrap().genomes().len(), 7);
    assert_eq!(sim.config().seed, 43);
    assert_eq!(sim.cells().len(), 128);
    // Nine programs, each carrying eight inherited PHN1 variants.
    assert_eq!(sim.genomes().len(), 9 * 8);
    assert_eq!(sim.config().max_cells, 16_384);
    for launch in [explicit, wizard] {
        assert_eq!(launch.scenario_id, recommended);
        assert_eq!(launch.config, standard.config);
        assert_eq!(
            launch.build_simulation().unwrap().state_hash(),
            sim.state_hash()
        );
    }
}

#[test]
fn breathing_lagoon_wizard_and_explicit_startup_share_a_genesis() {
    use crate::scenario_launch::StartupOptions;
    let ordinary = StartupOptions::from_args(["--unknown"]);
    assert_eq!(ordinary, StartupOptions::default());
    let standard = PreparedScenarioLaunch::from_startup_options(ordinary).unwrap();
    assert_eq!(standard.scenario_id, ScenarioId::LivingStraits);
    assert!(standard.config.ruleset.uses_seasonal_ecology());
    let legacy =
        PreparedScenarioLaunch::from_startup_options(StartupOptions::from_args(["--open-lagoon"]))
            .unwrap();
    assert_eq!(legacy.scenario_id, ScenarioId::OpenLagoon);
    assert!(!legacy.config.ruleset.uses_gas_cycle());
    let options = StartupOptions::from_args(["--start-paused", "--breathing-lagoon"]);
    assert!(options.start_paused);
    assert!(!StartupOptions::from_args(["--breathing-lagoon"]).start_paused);
    check_preset(options, ScenarioId::BreathingLagoon);
}

#[test]
fn linked_cells_show_feeding_recycling_and_photosynthesis_before_transport() {
    use vitagene_protocol::sim::FrameCellV1 as Cell;
    use vitagene_render::ObservedBehavior as Behavior;
    let active = Cell::ACTIVITY_AVAILABLE | Cell::LINKED | Cell::TRANSFER;
    let show = |flags| crate::ecology::behavior(active | flags);
    assert_eq!(show(0), Some(Behavior::Transporting));
    assert_eq!(show(Cell::LIGHT_CAPTURE), Some(Behavior::Photosynthesis));
    assert_eq!(
        show(Cell::LIGHT_CAPTURE | Cell::RECYCLE),
        Some(Behavior::Recycling)
    );
    assert_eq!(
        show(Cell::CONTACT_FEED | Cell::RECYCLE),
        Some(Behavior::Feeding)
    );
    assert_eq!(crate::ecology::behavior(Cell::TRANSFER), None);
}

#[test]
fn solar_corona_wizard_and_explicit_startup_share_a_genesis() {
    let options =
        crate::scenario_launch::StartupOptions::from_args(["--solar-corona", "--start-paused"]);
    assert!(options.start_paused);
    check_preset(options, ScenarioId::SolarCorona);
    check_preset(
        crate::scenario_launch::StartupOptions::from_args(["--living-corona", "--start-paused"]),
        ScenarioId::LivingCorona,
    );
    check_preset(
        crate::scenario_launch::StartupOptions::from_args(["--mending-corona", "--start-paused"]),
        ScenarioId::MendingCorona,
    );
    check_preset(
        crate::scenario_launch::StartupOptions::from_args(["--pulse-corona", "--start-paused"]),
        ScenarioId::PulseCorona,
    );
}

// GPUI only records the bounds of debug selectors in debug builds.
#[cfg(debug_assertions)]
#[test]
fn solar_corona_activity_button_cycles_live_senders_without_stepping() {
    use crate::scenario_launch::StartupOptions;
    use crate::sim_bridge::SchedulerBackend;
    use vitagene_protocol::sim::FrameCellV1;
    let plan =
        PreparedScenarioLaunch::from_startup_options(StartupOptions::from_args(["--solar-corona"]))
            .unwrap();
    let mut sim = plan.build_simulation().unwrap();
    sim.run_ticks(120).unwrap();
    let host = vitagene_scheduler::SimHost::spawn(sim).unwrap();
    let bridge = SimBridge::spawn(
        Box::new(SchedulerBackend::from_host(host)),
        BridgeConfig::default(),
    );
    let mut app = gpui::TestAppContext::single();
    {
        let (view, cx) = app.add_window_view(|window, cx| {
            let mut runtime = DesktopRuntime::new_for_test(window, cx, bridge);
            runtime.poll_requested = false;
            runtime.set_color_mode(CellColorMode::ObservedBehavior, cx);
            runtime
        });
        cx.simulate_resize(gpui::size(px(1280.0), px(900.0)));
        wait_until(
            || {
                cx.update(|_, app| {
                    view.update(app, |runtime, cx| {
                        runtime.poll_bridge(Instant::now());
                        cx.notify();
                        runtime.frames.current_frame.is_some()
                    })
                })
            },
            "corona host frame",
        );
        let senders: Vec<_> = cx.update(|_, app| {
            let frame = view.read(app).frames.current_frame.as_ref().unwrap();
            frame
                .cells
                .iter()
                .filter(|c| c.visual_flags & FrameCellV1::TRANSFER != 0)
                .map(|c| c.cell_id)
                .collect()
        });
        assert!(senders.len() >= 2);
        for enabled in [false, true] {
            cx.update(|window, app| window.draw(app).clear(app));
            cx.run_until_parked();
            let bounds = cx
                .debug_bounds("toggle-membranes")
                .expect("membrane control");
            cx.simulate_click(bounds.center(), gpui::Modifiers::none());
            cx.run_until_parked();
            cx.update(|_, app| {
                let runtime = view.read(app);
                let shared = runtime.shared.borrow();
                assert_eq!(shared.show_membranes, enabled);
                let frame = shared.frame.as_ref().unwrap();
                assert_eq!(vitagene_render::membrane::membranes(frame, None).len(), 1);
                assert_eq!(runtime.bridge.status().tick, 120);
            });
        }
        for expected in &senders[..2] {
            cx.update(|window, app| window.draw(app).clear(app));
            cx.run_until_parked();
            let bounds = cx.debug_bounds("jump-transfer").expect("transfer control");
            cx.simulate_click(bounds.center(), gpui::Modifiers::none());
            cx.run_until_parked();
            cx.update(|_, app| {
                let runtime = view.read(app);
                assert_eq!(
                    runtime
                        .shared
                        .borrow()
                        .selection
                        .as_ref()
                        .map(SelectionState::cell_id),
                    Some(*expected)
                );
                assert_eq!(runtime.bridge.status().tick, 120);
            });
        }
    }
    app.update(|cx| cx.shutdown());
}

fn check_preset(options: crate::scenario_launch::StartupOptions, expected: ScenarioId) {
    let explicit = PreparedScenarioLaunch::from_startup_options(options).unwrap();
    assert_eq!(explicit.scenario_id, expected);
    let catalog = ScenarioCatalog::load_from_env();
    let entry = catalog.entry(expected).unwrap();
    let wizard = PreparedScenarioLaunch::from_catalog_entry(
        catalog.resolver(),
        entry,
        entry.draft.as_ref().unwrap(),
        GameMode::Ecosystem,
    )
    .unwrap();
    assert_eq!(wizard.config, explicit.config);
    assert!(wizard.config.ruleset.uses_gas_cycle());
    let mut through_wizard = wizard.build_simulation().unwrap();
    let mut startup = explicit.build_simulation().unwrap();
    assert_eq!(through_wizard.genesis_digest(), startup.genesis_digest());
    let day = startup.config().light_cycle.unwrap().period_ticks;
    for _ in 0..day {
        through_wizard.step().unwrap();
        startup.step().unwrap();
        assert_eq!(through_wizard.gas_activity(), startup.gas_activity());
    }
    assert_eq!(through_wizard.state_hash(), startup.state_hash());
    assert!(through_wizard.audit().balanced);
}

fn asset_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("assets")
}

fn temp_dir(tag: &str) -> PathBuf {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path =
        std::env::temp_dir().join(format!("vitagene-vit115-{tag}-{}-{id}", std::process::id()));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}

fn open_runtime(bridge: SimBridge) -> (TestApp, TestAppWindow<VitageneDesktop>) {
    let mut app = TestApp::new();
    let mut window =
        app.open_window(|window, cx| VitageneDesktop::new_for_test(window, cx, bridge));
    window.update(|view, _, cx| {
        view.poll_requested = false;
        cx.notify();
    });
    window.draw();
    (app, window)
}

fn close_runtime(app: &mut TestApp, window: TestAppWindow<VitageneDesktop>) {
    drop(window);
    app.update(|cx| cx.shutdown());
}

fn wait_until(mut predicate: impl FnMut() -> bool, what: &str) {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        if predicate() {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(4));
    }
}

fn wait_query_reply(bridge: &SimBridge, request_id: u128) -> Result<SimReplyResultV1, SimErrorV1> {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        for reply in bridge.take_query_results() {
            if reply.request_id == request_id {
                return reply.result;
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for query {request_id}"
        );
        thread::sleep(Duration::from_millis(2));
    }
}

fn wait_v2_reply(
    bridge: &SimBridge,
    request_id: u128,
) -> Result<V2BridgeResult, crate::sim_bridge::V2BridgeError> {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        for reply in bridge.take_v2_results() {
            if reply.request_id == request_id {
                return reply.result;
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for v2 {request_id}"
        );
        thread::sleep(Duration::from_millis(2));
    }
}

pub(super) fn bridge_state_hash(bridge: &SimBridge) -> String {
    let request_id = bridge.v2_state_hash().expect("state_hash queued");
    match wait_v2_reply(bridge, request_id).expect("state_hash reply") {
        V2BridgeResult::StateHash(digest) => digest.to_hex(),
        other => panic!("unexpected state_hash result {other:?}"),
    }
}

fn bridge_world_summary(bridge: &SimBridge) -> WorldSummaryV1 {
    let status = bridge.status();
    let snapshot = SnapshotRefV1 {
        world_epoch: status.world_epoch.unwrap_or(0),
        branch_id: status
            .branch_id
            .unwrap_or(vitagene_scheduler::HOST_BRANCH_ID),
        tick: status.tick,
        revision: status.revision,
        snapshot_token: None,
    };
    let request_id = bridge
        .query(SimQueryV1::GetWorldSummary(GetWorldSummaryQueryV1 {
            snapshot,
        }))
        .expect("summary query");
    match wait_query_reply(bridge, request_id).expect("summary reply") {
        SimReplyResultV1::WorldSummary(summary) => summary,
        other => panic!("unexpected summary reply {other:?}"),
    }
}

enum DraftEdit {
    None,
    Short {
        width: &'static str,
        height: &'static str,
        cells: &'static str,
        ticks: &'static str,
    },
}

fn apply_draft_edit(draft: &mut WorldConfigDraft, edit: &DraftEdit) {
    if let DraftEdit::Short {
        width,
        height,
        cells,
        ticks,
    } = edit
    {
        draft.world_width_cells = (*width).to_owned();
        draft.world_height_cells = (*height).to_owned();
        draft.initial_cells = (*cells).to_owned();
        draft.ticks = (*ticks).to_owned();
    }
}

fn launch_scenario(
    window: &mut TestAppWindow<VitageneDesktop>,
    scenario: ScenarioId,
    mode: GameMode,
    edit: &DraftEdit,
) -> u64 {
    let old_epoch = window.update(|view, _window, cx| {
        view.poll_bridge(Instant::now());
        let epoch = view
            .bridge
            .status()
            .world_epoch
            .or_else(|| view.frames.current_frame.as_ref().map(|f| f.world_epoch))
            .unwrap_or(0);
        view.ui.wizard.set_mode(mode);
        view.select_wizard_scenario(scenario, cx);
        assert_eq!(view.ui.wizard.scenario, scenario);
        apply_draft_edit(&mut view.ui.wizard.draft, edit);
        assert!(view.ui.wizard.draft.is_valid(), "draft must validate");
        assert!(view.ui.wizard.goto_step(WizardStep::Review));
        view.launch_wizard_world(cx);
        epoch
    });
    wait_until(
        || {
            window.update(|view, _window, _cx| {
                view.poll_bridge(Instant::now());
                if let Some(error) = &view.world_launch_error {
                    panic!("launch failed: {error}");
                }
                !view.has_pending_world_launch()
            })
        },
        "background scenario launch",
    );
    let expected_epoch = old_epoch.saturating_add(1);
    wait_until(
        || {
            window.update(|view, _window, _cx| {
                view.poll_bridge(Instant::now());
                let status = view.bridge.status();
                status.world_epoch == Some(expected_epoch)
                    && status.subscription.is_some()
                    && status.state == SimState::Paused
                    && !status.pending_any()
                    && view.frames.current_frame.is_some()
            })
        },
        "launched host initial frame",
    );
    expected_epoch
}

fn reference_run(
    resolver: &AssetResolver,
    entry: &crate::scenario_catalog::ScenarioCatalogEntry,
    draft: &WorldConfigDraft,
    ticks: u64,
) -> (String, String, vitagene_scheduler::SimSummary) {
    let file = entry.file.as_ref().expect("available catalog file");
    let loaded = entry.loaded.as_ref().expect("loaded scenario");
    let effective = draft.apply_to_scenario(file).expect("draft applies");
    validate_scenario(&effective).expect("effective scenario valid");
    let mut config = SimConfig::default();
    apply_scenario(&mut config, &effective);
    config.validate().expect("effective config valid");
    let founders = load_founders(
        resolver,
        None,
        Some(&effective),
        loaded.dir.as_deref(),
        &config,
    )
    .expect("founders load");
    let genomes: Vec<_> = founders
        .roster
        .iter()
        .map(|(_, source)| vitagene_genome::assemble(source).expect("assemble founder"))
        .collect();
    let mut sim = Simulation::new_with_founders_at(config, &genomes, founders.positions.as_deref())
        .expect("reference sim");
    let tick0 = sim.state_hash_hex();
    for _ in 0..ticks {
        sim.step().expect("reference step");
    }
    let final_hash = sim.state_hash_hex();
    (tick0, final_hash, sim.summary())
}

#[test]
fn wizard_catalog_covers_every_scenario_and_draft_matches_file() {
    let root = asset_root();
    let scenarios_dir = root.join("scenarios");
    let mut files: Vec<String> = fs::read_dir(&scenarios_dir)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let path = entry.path();
            (path.extension().and_then(|ext| ext.to_str()) == Some("json"))
                .then(|| path.file_stem().unwrap().to_string_lossy().to_string())
        })
        .collect();
    files.sort();
    let mut catalog_ids: Vec<String> = ScenarioId::ALL
        .iter()
        .map(|id| id.id().to_owned())
        .collect();
    catalog_ids.sort();
    assert_eq!(
        catalog_ids, files,
        "ScenarioId::ALL must cover scenarios/*.json"
    );

    let resolver = AssetResolver::new(None, None, None, root);
    let catalog = ScenarioCatalog::load(resolver.clone());
    assert_eq!(catalog.entries().len(), files.len());
    for entry in catalog.entries() {
        assert!(
            entry.is_available(),
            "{} unavailable: {:?}",
            entry.path,
            entry.unavailable_detail
        );
        let file = entry.file.as_ref().unwrap();
        let from_file = WorldConfigDraft::from_scenario_file(file).unwrap();
        assert_eq!(entry.draft.as_ref().unwrap(), &from_file);
        assert_eq!(&from_file, &entry.id.fixture());
        // Shared validation and parser round-trip.
        let loaded = resolver.load_scenario(entry.path).unwrap();
        let reparsed = parse_scenario_str(&loaded.source).unwrap();
        assert_eq!(&reparsed, file);
        validate_scenario(file).unwrap();
        assert!(!tr(Language::En, entry.id.description_key()).contains("⟦missing:"));
        assert!(!tr(Language::Ru, entry.id.description_key()).contains("⟦missing:"));
    }
}

#[test]
fn scenario_catalog_marks_invalid_or_unknown_field_scenarios_unavailable() {
    let root = temp_dir("bad-catalog");
    let scenarios = root.join("scenarios");
    fs::create_dir_all(&scenarios).unwrap();
    // CWD precedence resolves this file ahead of the embedded fixture.
    fs::write(
        scenarios.join("dark_starvation.json"),
        r#"{"name":"dark_starvation","seed":7,"unknown_field":1}"#,
    )
    .unwrap();
    let resolver = AssetResolver::new(None, None, None, root);
    let catalog = ScenarioCatalog::load(resolver);
    let entry = catalog.entry(ScenarioId::DarkStarvation).unwrap();
    assert!(!entry.is_available());
    let detail = entry.unavailable_detail.as_deref().unwrap();
    assert!(detail.contains("unknown field `unknown_field`"), "{detail}");
    // Other embedded scenarios still resolve honestly.
    assert!(
        catalog
            .entry(ScenarioId::GenesisPhototroph)
            .unwrap()
            .is_available()
    );

    assert!(
        parse_scenario_str(r#"{"seed":"not-a-number"}"#)
            .unwrap_err()
            .contains("expected integer")
    );
    assert!(
        parse_scenario_str(r#"{"seed":1,"seed":2}"#)
            .unwrap_err()
            .contains("duplicate field")
    );
    assert!(
        parse_scenario_str(r#"{"schema_version":2,"bogus":1}"#)
            .unwrap_err()
            .contains("unknown field `bogus`")
    );
}

#[test]
fn desktop_launch_matches_headless_equivalent_for_genesis_dark_s1_s3() {
    let root = asset_root();
    let resolver = AssetResolver::new(None, None, None, root);
    let catalog = ScenarioCatalog::load(resolver.clone());
    let cases = [
        (
            ScenarioId::GenesisPhototroph,
            GameMode::Genesis,
            DraftEdit::None,
            10u64,
        ),
        (
            ScenarioId::DarkStarvation,
            GameMode::Genesis,
            DraftEdit::None,
            10u64,
        ),
        (
            ScenarioId::S1LightGradient,
            GameMode::EvolutionLab,
            DraftEdit::Short {
                width: "32",
                height: "32",
                cells: "8",
                ticks: "12",
            },
            12u64,
        ),
        (
            ScenarioId::S3PeriodicStress,
            GameMode::Observer,
            DraftEdit::Short {
                width: "32",
                height: "32",
                cells: "8",
                ticks: "12",
            },
            12u64,
        ),
    ];
    for (scenario, mode, edit, ticks) in cases {
        let (mut app, mut window) = open_runtime(SimBridge::spawn_demo(4));
        launch_scenario(&mut window, scenario, mode, &edit);
        // Build the effective draft exactly as the wizard launched it.
        let entry = catalog.entry(scenario).unwrap().clone();
        let mut draft = entry.draft.clone().unwrap();
        apply_draft_edit(&mut draft, &edit);
        let (reference_tick0, reference_final, reference_summary) =
            reference_run(&resolver, &entry, &draft, ticks);

        let (hash0, summary0) = window.update(|view, _window, _cx| {
            view.poll_bridge(Instant::now());
            (
                bridge_state_hash(&view.bridge),
                bridge_world_summary(&view.bridge),
            )
        });
        assert_eq!(hash0, reference_tick0, "{scenario:?} tick 0 state_hash");
        assert_eq!(summary0.snapshot.tick, 0);
        assert_eq!(summary0.cell_count, 8);
        assert_eq!(summary0.genome_count, 1);

        window.update(|view, _window, _cx| {
            view.bridge.step(ticks as u32).expect("step queued");
        });
        wait_until(
            || {
                window.update(|view, _window, _cx| {
                    view.poll_bridge(Instant::now());
                    let status = view.bridge.status();
                    status.tick == ticks
                        && status.state == SimState::Paused
                        && !status.pending_any()
                })
            },
            "launched world step",
        );
        let (hash_n, summary_n) = window.update(|view, _window, _cx| {
            view.poll_bridge(Instant::now());
            (
                bridge_state_hash(&view.bridge),
                bridge_world_summary(&view.bridge),
            )
        });
        assert_eq!(
            hash_n, reference_final,
            "{scenario:?} tick {ticks} state_hash"
        );
        assert_eq!(summary_n.snapshot.tick, ticks);
        assert_eq!(
            summary_n.cell_count,
            u64::from(reference_summary.live_cells)
        );
        assert_eq!(summary_n.bond_count, reference_summary.bonds as u64);
        assert_eq!(summary_n.genome_count, reference_summary.genomes as u64);
        assert_eq!(summary_n.state, SimState::Paused);
        close_runtime(&mut app, window);
    }
}

#[test]
fn failed_launch_keeps_existing_session_intact() {
    let (mut app, mut window) = open_runtime(SimBridge::spawn_demo(4));
    window.update(|view, _window, _cx| view.poll_bridge(Instant::now()));
    let before = window.read(|view, _| {
        let status = view.bridge.status();
        (
            status.state,
            status.tick,
            status.revision,
            status.world_epoch,
            status.source_label,
            view.bridge.source_label(),
        )
    });

    // Validation failure before starting a thread (invalid draft at Review).
    window.update(|view, _window, cx| {
        view.ui.wizard.set_mode(GameMode::Genesis);
        view.select_wizard_scenario(ScenarioId::GenesisPhototroph, cx);
        assert!(view.ui.wizard.goto_step(WizardStep::Review));
        view.ui.wizard.draft.seed = "not-a-number".to_owned();
        view.launch_wizard_world(cx);
    });
    window.read(|view, _| {
        assert!(view.world_launch_error.is_some());
        assert_eq!(view.ui.wizard.notice, Some(WizardNotice::InvalidConfig));
        assert!(!view.has_pending_world_launch());
    });
    let after_validation = window.read(|view, _| {
        let status = view.bridge.status();
        (
            status.state,
            status.tick,
            status.revision,
            status.world_epoch,
            status.source_label,
            view.bridge.source_label(),
        )
    });
    assert_eq!(after_validation, before);

    // Background host failure (unparseable genome assembly) also leaves the
    // old bridge/session untouched.
    let root = temp_dir("bad-genome");
    let scenarios = root.join("scenarios");
    fs::create_dir_all(&scenarios).unwrap();
    fs::write(root.join("bad.asm"), "THIS IS NOT A GENOME\n").unwrap();
    let bad_scenario = r#"{
        "name": "genesis_phototroph",
        "ruleset_version": 1,
        "genome": "../bad.asm",
        "seed": 42,
        "ticks": 4,
        "initial_cells": 2,
        "max_cells": 16,
        "world_width_cells": 16,
        "world_height_cells": 16,
        "cell_size_q16": 65536,
        "chunk_size": 16,
        "founder_spacing_q16": 262144,
        "light_q16": 0,
        "nutrients_q16": 0,
        "toxins_q16": 0,
        "temperature_q16": 0,
        "mutation_enabled": false,
        "mutation_rate_ppm": 0
    }"#;
    fs::write(scenarios.join("genesis_phototroph.json"), bad_scenario).unwrap();
    let resolver = AssetResolver::new(None, None, None, root);
    let catalog = ScenarioCatalog::load(resolver);
    assert!(
        catalog
            .entry(ScenarioId::GenesisPhototroph)
            .unwrap()
            .is_available()
    );
    window.update(|view, _window, cx| {
        view.set_scenario_catalog_for_test(catalog);
        view.select_wizard_scenario(ScenarioId::GenesisPhototroph, cx);
        assert_eq!(view.ui.wizard.draft.initial_cells, "2");
        assert!(view.ui.wizard.goto_step(WizardStep::Review));
        view.launch_wizard_world(cx);
    });
    wait_until(
        || {
            window.update(|view, _window, _cx| {
                view.poll_bridge(Instant::now());
                !view.has_pending_world_launch()
            })
        },
        "background failure",
    );
    window.read(|view, _| {
        let error = view
            .world_launch_error
            .as_deref()
            .expect("launch failure recorded");
        assert!(
            error.contains("bad.asm")
                || error.contains("simulation")
                || error.contains("assemble")
                || error.contains("failed"),
            "{error}"
        );
        let status = view.bridge.status();
        assert_eq!(status.state, before.0);
        assert_eq!(status.tick, before.1);
        assert_eq!(status.revision, before.2);
        assert_eq!(status.world_epoch, before.3);
        assert_eq!(status.source_label, before.4);
        assert_eq!(view.bridge.source_label(), before.5);
    });
    close_runtime(&mut app, window);
}

#[test]
fn launch_gets_new_world_epoch_and_resets_selection_subscriptions_breakpoints() {
    let (mut app, mut window) = open_runtime(
        SimBridge::spawn_scheduler_with_config(BridgeConfig {
            repository_path: Some(temp_dir("old-repo")),
            ..BridgeConfig::default()
        })
        .expect("old scheduler bridge"),
    );
    wait_until(
        || {
            window.update(|view, _window, _cx| {
                view.poll_bridge(Instant::now());
                view.frames.current_frame.is_some() && view.bridge.status().subscription.is_some()
            })
        },
        "old session frame",
    );
    let old_epoch = window.update(|view, _window, cx| {
        view.poll_bridge(Instant::now());
        let old_epoch = view.bridge.status().world_epoch.unwrap_or(0);
        // Inject local selection/trace/breakpoint state tied to the old world.
        let frame = view.frames.current_frame.clone().expect("frame");
        let cell = *frame.cells.first().expect("cell");
        let reference = SelectionRef::from_frame(&frame, cell.cell_id);
        view.shared.borrow_mut().selection = Some(SelectionState {
            reference,
            cell,
            bond_count: 0,
            frame_id: frame.frame_id,
            frame_state: frame.summary.state,
        });
        view.live_debugger.mode = TraceMode::Summary;
        view.live_debugger.subscription = Some(TraceSubscriptionV1 {
            subscription_id: vitagene_protocol::sim::SubscriptionId(7),
            capacity: 64,
        });
        view.live_debugger.breakpoints.push(BreakpointView {
            id: BreakpointId(3),
            spec: BreakpointSpecV1::Fault { cell_id: 1 },
            enabled: true,
        });
        view.ui.wizard.set_mode(GameMode::Genesis);
        view.select_wizard_scenario(ScenarioId::DarkStarvation, cx);
        assert!(view.ui.wizard.goto_step(WizardStep::Review));
        view.launch_wizard_world(cx);
        old_epoch
    });
    wait_until(
        || {
            window.update(|view, _window, _cx| {
                view.poll_bridge(Instant::now());
                !view.has_pending_world_launch()
            })
        },
        "new world launch",
    );
    wait_until(
        || {
            window.update(|view, _window, _cx| {
                view.poll_bridge(Instant::now());
                let status = view.bridge.status();
                status.world_epoch == Some(old_epoch + 1)
                    && status.state == SimState::Paused
                    && status.subscription.is_some()
                    && status.checkpoint_support.is_available()
            })
        },
        "new epoch paused host",
    );
    window.read(|view, _| {
        let status = view.bridge.status();
        assert!(status.world_epoch.unwrap() > old_epoch);
        assert_eq!(status.state, SimState::Paused);
        assert!(status.checkpoint_support.is_available());
        assert!(view.shared.borrow().selection.is_none());
        assert!(view.live_debugger.breakpoints.is_empty());
        assert!(view.live_debugger.subscription.is_none());
        assert_eq!(view.live_debugger.mode, TraceMode::Off);
        assert!(view.ui.overlay == Overlay::None);
        let intent = view
            .ui
            .session_intent
            .as_ref()
            .expect("session intent applied");
        assert_eq!(intent.scenario, ScenarioId::DarkStarvation);
        assert_eq!(intent.mode, GameMode::Genesis);
        assert_eq!(view.active_mode(), GameMode::Genesis);
        assert_eq!(view.shared.borrow().selected_genome_slot, None);
    });
    close_runtime(&mut app, window);
}

#[test]
fn mode_is_session_policy_not_in_state_hash_or_checkpoint_identity() {
    let root = asset_root();
    let resolver = AssetResolver::new(None, None, None, root);
    let catalog = ScenarioCatalog::load(resolver.clone());
    let entry = catalog.entry(ScenarioId::DarkStarvation).unwrap().clone();
    let draft = entry.draft.clone().unwrap();
    let prepared_genesis =
        PreparedScenarioLaunch::from_catalog_entry(&resolver, &entry, &draft, GameMode::Genesis)
            .unwrap();
    let prepared_observer =
        PreparedScenarioLaunch::from_catalog_entry(&resolver, &entry, &draft, GameMode::Observer)
            .unwrap();
    assert_eq!(prepared_genesis.config, prepared_observer.config);
    let mut sim_a = prepared_genesis.build_simulation().unwrap();
    let mut sim_b = prepared_observer.build_simulation().unwrap();
    for _ in 0..4 {
        sim_a.step().unwrap();
        sim_b.step().unwrap();
    }
    assert_eq!(sim_a.state_hash_hex(), sim_b.state_hash_hex());

    // Same through real desktop launches with two different modes.
    let mut hashes = Vec::new();
    for mode in [GameMode::Genesis, GameMode::Observer] {
        let (mut app, mut window) = open_runtime(SimBridge::spawn_demo(4));
        launch_scenario(
            &mut window,
            ScenarioId::DarkStarvation,
            mode,
            &DraftEdit::None,
        );
        window.update(|view, _window, _cx| {
            view.bridge.step(4).unwrap();
        });
        wait_until(
            || {
                window.update(|view, _window, _cx| {
                    view.poll_bridge(Instant::now());
                    let status = view.bridge.status();
                    status.tick == 4 && status.state == SimState::Paused && !status.pending_any()
                })
            },
            "mode parity step",
        );
        let hash = window.update(|view, _window, _cx| bridge_state_hash(&view.bridge));
        let active_mode = window.read(|view, _| view.active_mode());
        assert_eq!(active_mode, mode);
        hashes.push(hash);
        close_runtime(&mut app, window);
    }
    assert_eq!(hashes[0], hashes[1], "mode must not enter state_hash");
}

#[test]
fn capability_policy_matches_real_get_capabilities_and_ui() {
    let repo = temp_dir("caps-repo");
    let (mut app, mut window) = open_runtime(
        SimBridge::spawn_scheduler_with_config(BridgeConfig {
            repository_path: Some(repo),
            ..BridgeConfig::default()
        })
        .expect("real scheduler bridge"),
    );
    wait_until(
        || {
            window.update(|view, _window, _cx| {
                view.poll_bridge(Instant::now());
                view.host_capabilities.is_some() && view.frames.current_frame.is_some()
            })
        },
        "real capabilities reply",
    );
    window.read(|view, _| {
        let caps: CapabilitiesV1 = view.host_capabilities.expect("capabilities stored");
        assert!(caps.supports_trace);
        assert!(caps.supports_breakpoints);
        let facts = view.host_capability_facts();
        assert!(facts.v2_host);
        assert!(facts.checkpoints);
        assert_eq!(
            facts.tool_availability("time_control"),
            ToolAvailability::Available
        );
        assert_eq!(
            facts.tool_availability("trace_debug"),
            ToolAvailability::Available
        );
        assert_eq!(
            facts.tool_availability("environment_edit"),
            ToolAvailability::Available
        );
        assert_eq!(
            facts.tool_availability("genome_apply"),
            ToolAvailability::Available
        );
        assert_eq!(
            facts.tool_availability("analytics"),
            ToolAvailability::Available
        );
        assert_eq!(
            facts.tool_availability("multi_world"),
            ToolAvailability::Unavailable("unavailable.multi_world")
        );
        // Palette entries derive from the same facts and are executable.
        let ctx = view.palette_context();
        let entries = build_palette_entries(ctx, &view.ui.layout, Language::En);
        for id in [
            "action.edit_environment",
            "action.inject_genome",
            "action.save_checkpoint",
            "action.apply_genome",
            "action.analytics",
        ] {
            let entry = entries.iter().find(|entry| entry.id == id).expect(id);
            assert!(
                entry.is_executable(),
                "{id} must be executable on real host"
            );
        }
        // Onboarding environment step is not blocked on v2 host + caps.
        assert_eq!(
            view.onboarding_step_block(OnboardingStep::EnvironmentExperiment),
            None
        );
    });

    // Synthetic fallback: no GetCapabilities -> honest unavailable, no fake
    // capabilities; old session still supports local scenario launch.
    let (mut demo_app, mut demo_window) = open_runtime(SimBridge::spawn_demo(4));
    wait_until(
        || {
            demo_window.update(|view, _window, _cx| {
                view.poll_bridge(Instant::now());
                (view.capabilities_error.is_some() || view.host_capabilities.is_some())
                    && view.frames.current_frame.is_some()
            })
        },
        "demo capabilities failure",
    );
    demo_window.read(|view, _| {
        assert!(view.host_capabilities.is_none());
        assert!(view.capabilities_error.is_some());
        let facts = view.host_capability_facts();
        assert!(!facts.v2_host);
        for tool in [
            "time_control",
            "trace_debug",
            "environment_edit",
            "genome_apply",
            "analytics",
        ] {
            assert_eq!(
                facts.tool_availability(tool),
                ToolAvailability::Unavailable("unavailable.capabilities"),
                "{tool}"
            );
        }
        let ctx = view.palette_context();
        let entries = build_palette_entries(ctx, &view.ui.layout, Language::En);
        let apply = entries
            .iter()
            .find(|entry| entry.id == "action.apply_genome")
            .unwrap();
        assert!(!apply.is_executable());
        assert_eq!(
            apply.availability,
            PaletteAvailability::Unavailable("unavailable.capabilities")
        );
        assert_eq!(
            view.onboarding_step_block(OnboardingStep::EnvironmentExperiment),
            Some(OnboardingBlock::V2Unavailable)
        );
    });
    close_runtime(&mut app, window);
    close_runtime(&mut demo_app, demo_window);
}

#[test]
fn capability_policy_and_i18n_have_no_stale_vit65_70_80_81_statuses() {
    let stale_phrases = [
        "Unavailable until VIT-65",
        "SimBridge v2 transport Unavailable",
        "genome apply are not implemented",
        "GetAnalytics/GetMilestones/GetField/GetLineage are unavailable in v1",
        "scenario v1 has one genome per run",
        "EditGenome is reserved in wire v1",
        "ReplaceGenome is reserved in wire v1",
        "недоступен до VIT-65",
        "apply генома в этой оболочке не реализованы",
        "GetAnalytics/GetMilestones/GetField/GetLineage недоступны в v1",
        "зарезервирована в wire v1",
        "сценарий v1 задаёт один геном",
    ];
    for (key, value) in CATALOG_EN.iter().chain(CATALOG_RU.iter()) {
        for stale in stale_phrases {
            assert!(
                !value.contains(stale),
                "stale i18n phrase `{stale}` in {key}: {value}"
            );
        }
    }
    // Every mode tool row resolves to translated EN/RU keys and never claims
    // an available tool that contradicts GetCapabilities facts.
    let mut caps = CapabilitiesV1::v1();
    caps.supports_trace = false;
    let facts = HostCapabilityFacts {
        capabilities: Some(caps),
        v2_host: true,
        checkpoints: true,
        scenario_launch: true,
    };
    for mode in GameMode::ALL {
        for tool in mode.tools_with(&facts) {
            for lang in Language::ALL {
                assert!(!tr(lang, tool.label_key).contains("⟦missing:"));
                if let Some(reason) = tool.availability.reason_key() {
                    assert!(!tr(lang, reason).contains("⟦missing:"));
                }
            }
            if tool.id == "trace_debug" {
                assert!(!tool.availability.is_available());
            }
        }
    }
    // Palette context carries mode and capability facts; default context is
    // the real-host default and exposes the synced state.
    let default_ctx = PaletteContext::new(SimState::Paused, true, false, true, false);
    assert_eq!(default_ctx.mode, GameMode::Genesis);
    assert_eq!(default_ctx.facts, HostCapabilityFacts::desktop_default());
    let _ = default_ctx.checkpoint_available;
    // ScenarioId::fixture derives from embedded JSON and has no stale hardcoded values.
    let living = ScenarioId::DesktopLiving.fixture();
    assert!(living.mutation_enabled);
    assert_eq!(living.mutation_rate_ppm, "20000");
    assert_eq!(living.initial_cells, "64");
    let _ = CheckpointSupport::Unavailable(String::new());
}

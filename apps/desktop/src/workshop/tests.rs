use super::*;
use crate::{
    scenario_catalog::ScenarioCatalog, scenario_launch_tests::bridge_state_hash,
    sim_bridge::BridgeConfig,
};
use gpui::{TestApp, TestAppWindow};
use std::thread;

fn open(root: &std::path::Path, instance: &str) -> (TestApp, TestAppWindow<DesktopRuntime>) {
    let bridge = SimBridge::spawn_scheduler_with_config(BridgeConfig {
        repository_path: Some(root.join(instance)),
        ..BridgeConfig::default()
    })
    .unwrap();
    let mut app = TestApp::new();
    let mut window = app.open_window(|w, cx| DesktopRuntime::new_for_test(w, cx, bridge));
    window.update(|runtime, _, cx| {
        runtime.workshop.set_test_dir(root.join("library"));
        runtime.ui.language = Language::Ru;
        runtime.poll_requested = false;
        runtime.open_world_wizard_with_catalog(cx);
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while window.update(|runtime, _, _| {
        runtime.poll_bridge(Instant::now());
        runtime.bridge.status().world_epoch.is_none()
    }) {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(2));
    }
    (app, window)
}

fn ready(view: &DesktopRuntime) -> &Ready {
    assert!(!view.workshop.is_busy());
    assert!(
        !matches!(view.workshop.status, Some(Err(_))),
        "{:?}",
        view.workshop.status
    );
    view.workshop.preview.as_ref().expect("checked recipe")
}

#[test]
fn editor_saves_reopens_launches_the_preview_and_keeps_failed_launch_off_the_bridge() {
    let root = std::env::temp_dir().join(format!(
        "vitagene-workshop-session-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    let (mut app, mut window) = open(&root, "first");
    window.update(|v, _, cx| v.open_workshop(false, cx));
    window.draw();
    window.update(|v, _, cx| {
        assert_eq!(ready(v).map.total, 128);
        v.workshop.alter(|r| {
            r.draft.seed = "98765".into();
            r.draft.initial_cells = "64".into();
            r.ecology.founders = FounderMode::AllTraits;
            r.ecology.light = LightMode::LongNight;
            r.ecology.toxins = FieldMode::Uniform;
        });
        v.workshop.name = "Проверка проливов".into();
        v.studio_check(Action::Save, cx);
    });
    let saved = window.read(|v, _| {
        let p = ready(v);
        assert_eq!((p.map.total, p.map.variants), (64, 6));
        assert_eq!(p.plan.config.seed, 98765);
        assert!(v.workshop.selected.is_some());
        p.hash.clone()
    });
    for page in [Tab::Environment, Tab::Founders, Tab::Library] {
        window.update(|v, _, cx| v.studio_page(page, cx));
        window.draw();
    }
    drop(window);
    app.update(|cx| cx.shutdown());
    drop(app);
    let (mut app, mut window) = open(&root, "second");
    window.update(|v, _, cx| v.open_workshop(true, cx));
    window.draw();
    let epoch = window.update(|v, _, cx| {
        assert_eq!(v.workshop.shelf.items[0].name, "Проверка проливов");
        v.studio_pick(Pick::Saved(0), cx);
        v.bridge.status().world_epoch.unwrap()
    });
    window.update(|v, _, cx| {
        assert_eq!(ready(v).hash, saved);
        v.workshop.alter(|r| r.draft.world_width_cells = "0".into());
        v.studio_check(Action::Launch, cx);
    });
    window.update(|v, _, cx| {
        assert!(matches!(v.workshop.status, Some(Err(_))));
        assert_eq!(v.bridge.status().world_epoch, Some(epoch));
        assert!(v.pending_world_launch.is_none());
        assert!(v.workshop.preview.is_none());
        v.studio_pick(Pick::Saved(0), cx);
        assert!(matches!(v.workshop.confirm, Some(Prompt::Switch(_))));
        v.studio_accept(cx);
    });
    window.update(|v, _, cx| {
        assert_eq!(ready(v).hash, saved);
        v.studio_check(Action::Launch, cx);
    });
    window.update(|v, _, cx| {
        assert!(matches!(v.workshop.confirm, Some(Prompt::Launch)));
        assert_eq!(v.bridge.status().world_epoch, Some(epoch));
        v.studio_accept(cx);
    });
    let deadline = Instant::now() + Duration::from_secs(12);
    while !window.update(|v, _, _| {
        v.poll_bridge(Instant::now());
        assert!(v.world_launch_error.is_none(), "{:?}", v.world_launch_error);
        let s = v.bridge.status();
        s.world_epoch == Some(epoch + 1) && s.state == SimState::Paused && s.subscription.is_some()
    }) {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(2));
    }
    window.read(|v, _| {
        assert!(!v.workshop.visible);
        assert!(v.ui.overlay == Overlay::None);
        assert_eq!(bridge_state_hash(&v.bridge), saved);
    });
    drop(window);
    app.update(|cx| cx.shutdown());
    drop(app);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn workshop_version_and_template_are_closed_and_every_trial_round_trips() {
    let catalog = ScenarioCatalog::load_from_env();
    for pair in [
        FounderMode::NightPair,
        FounderMode::FinPair,
        FounderMode::ShellPair,
    ] {
        let r = Recipe::pair(pair, GameMode::Ecosystem).unwrap();
        let initial = r.prepare(&catalog).unwrap();
        assert_eq!(initial.map.total, 2);
        let json = r.encode(&initial.digest).unwrap();
        let (decoded, digest) = Recipe::decode(&json).unwrap();
        assert_eq!(decoded, r);
        let restored = decoded.prepare(&catalog).unwrap();
        assert_eq!(restored.hash, initial.hash);
        assert_eq!(restored.digest, digest);
        for bad in [
            json.replace("\"version\":1", "\"version\":0"),
            json.replace("breathing_lagoon", "../custom"),
            json.replace("breathing_lagoon", "living_straits"),
            json.replace("\"recipe\":", "\"extra\":42,\"recipe\":"),
        ] {
            assert!(Recipe::decode(&bad).is_err());
        }
    }
}

#[test]
fn unedited_scenarios_show_the_actual_launch_map() {
    let catalog = ScenarioCatalog::load_from_env();
    for entry in catalog.entries().iter().filter(|e| e.is_available()) {
        let recipe = Recipe::from_base(&catalog, entry.id, GameMode::Ecosystem).unwrap();
        let ready = recipe
            .prepare(&catalog)
            .unwrap_or_else(|e| panic!("{:?} {e}", entry.id));
        let direct = PreparedScenarioLaunch::from_catalog_entry(
            catalog.resolver(),
            entry,
            entry.draft.as_ref().unwrap(),
            GameMode::Ecosystem,
        )
        .unwrap()
        .build_simulation()
        .unwrap();
        assert_eq!(ready.hash, direct.state_hash_hex(), "{:?}", entry.id);
        assert_eq!(ready.map.total, direct.cells().len());
        assert_eq!(
            ready.map.tiles.len(),
            (ready.map.columns * ready.map.rows) as usize
        );
    }
}

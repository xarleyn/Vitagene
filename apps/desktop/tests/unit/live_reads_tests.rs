use super::*;
use crate::field_layers::{FIELD_LAYER_SELECTION_LIMIT, FieldRequestKey};
use crate::sim_bridge::{BridgeConfig, SchedulerBackend, SimBridge};
use crate::{DesktopRuntime, SimState, SnapshotRefV1, WorldRect};
use vitagene_scheduler::{HostLimits, SimConfig, SimHost, Simulation};

#[test]
fn live_reads_leave_room_for_playback_even_with_stale_replies_at_every_frame() {
    let start = Instant::now();
    let limits = HostLimits::default();
    let mut reads = LiveReads::default();
    let mut fields = 0;
    let mut phenotypes = 0;
    let mut debugger = 0;
    // No real sleeping. Treat every millisecond as a new eligible frame
    // (fast-forward, newborn cells and immediate stale responses).
    for ms in 0..limits.rate_limit_window.as_millis() as u64 {
        let now = start + Duration::from_millis(ms);
        if reads.fields_due(now, true) {
            fields += FIELD_LAYER_SELECTION_LIMIT as u32;
        }
        if reads.phenotype_due(now, true) {
            phenotypes += 1;
        }
        if reads.debugger_due(now, true) {
            debugger += 1 + u32::from(
                crate::MAX_TRACE_PAGES_PER_REFRESH
                    .max(crate::debugger_v2::DEBUGGER_V2_MAX_TRACE_PAGES_PER_REFRESH),
            );
        }
    }
    assert_eq!((fields, phenotypes, debugger), (240, 240, 600));
    assert!(fields + phenotypes + debugger < limits.max_requests_per_window);
}

#[test]
fn pause_and_manual_layer_or_palette_changes_do_not_wait_for_live_refresh() {
    let mut reads = LiveReads::default();
    let now = Instant::now();
    assert!(reads.fields_due(now, true));
    assert!(reads.phenotype_due(now, true));
    assert!(reads.debugger_due(now, true));
    assert!(!reads.fields_due(now, true));
    assert!(!reads.phenotype_due(now, true));
    assert!(!reads.debugger_due(now, true));
    reads.refresh_fields();
    assert!(reads.fields_due(now, true));
    assert!(!reads.phenotype_due(now, true));
    reads.refresh_phenotype();
    assert!(reads.phenotype_due(now, true));
    assert!(reads.fields_due(now, false));
    assert!(reads.phenotype_due(now, false));
    assert!(reads.debugger_due(now, false));
}

#[test]
fn overlay_cannot_cross_an_epoch_intervention_or_paused_revision() {
    let mut frame =
        crate::demo_world::DemoWorld::new(1).build_frame(1, 23, 40, SimState::Running, 1, 1);
    let key = FieldRequestKey {
        field_id: 1,
        world_epoch: frame.world_epoch,
        branch_id: frame.branch_id,
        tick: 20,
        revision: 37,
    };
    let mut observation = SnapshotRefV1 {
        world_epoch: frame.world_epoch,
        branch_id: frame.branch_id,
        tick: 22,
        revision: 39,
        snapshot_token: None,
    };
    assert!(key.accepts_observation(&observation));
    assert!(FieldRequestKey::matches_frame(&observation, &frame));
    observation.revision += 1;
    assert!(!key.accepts_observation(&observation));
    assert!(!FieldRequestKey::matches_frame(&observation, &frame));
    observation.tick += 1;
    frame.summary.state = SimState::Paused;
    assert!(FieldRequestKey::matches_frame(&observation, &frame));
    observation.tick += 1;
    observation.revision += 1;
    assert!(!FieldRequestKey::matches_frame(&observation, &frame));
    observation.world_epoch += 1;
    assert!(!key.accepts_observation(&observation));
    frame.summary.state = SimState::Running;
    assert!(!FieldRequestKey::matches_frame(&observation, &frame));
}

#[test]
fn real_desktop_fields_and_effects_follow_the_same_rectangular_configuration() {
    let mut config = SimConfig::default();
    config.world.width_cells = 131;
    config.world.height_cells = 66;
    let source = vitagene_scheduler::host::REFERENCE_GENOMES[0].1;
    assert_desktop_fields(Simulation::from_asm(config, source).unwrap(), 131, 66);
}

#[test]
fn lagoon_512_loads_light_and_nutrients_from_the_real_host() {
    let launch = crate::scenario_launch::PreparedScenarioLaunch::from_startup_options(
        crate::scenario_launch::StartupOptions::from_args(["--open-lagoon"]),
    )
    .unwrap();
    let lagoon = launch.build_simulation().unwrap();
    assert_eq!(lagoon.cells().len(), 128);
    assert_eq!(lagoon.genomes().len(), 14);
    assert_desktop_fields(lagoon, 512, 512);
}

#[test]
fn default_world_has_768_units_across_96_field_sites() {
    let launch = crate::scenario_launch::PreparedScenarioLaunch::from_startup_options(
        crate::scenario_launch::StartupOptions::default(),
    )
    .unwrap();
    let sim = launch.build_simulation().unwrap();
    assert_eq!(sim.config().world.world_size().x.raw(), 768 * 65536);
    assert_eq!(sim.config().world.world_size().y.raw(), 768 * 65536);
    assert_desktop_fields(sim, 96, 96);
}

fn assert_desktop_fields(sim: Simulation, width: u16, height: u16) {
    let world_size = sim.config().world.world_size();
    let host = SimHost::spawn(sim).unwrap();
    let bridge = SimBridge::spawn(
        Box::new(SchedulerBackend::from_host(host)),
        BridgeConfig::default(),
    );
    let mut app = gpui::TestApp::new();
    let mut window = app.open_window(|window, cx| DesktopRuntime::new_for_test(window, cx, bridge));
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let ready = window.update(|view, _, _| {
            view.poll_bridge(Instant::now());
            let Some(frame) = view.frames.current_frame.as_ref() else {
                return false;
            };
            let layers = &view.frames.current_snapshot.field_layers;
            if layers.len() != FIELD_LAYER_SELECTION_LIMIT {
                assert!(
                    Instant::now() < until,
                    "received {} layers, pending {:?}, error {:?}",
                    layers.len(),
                    view.field_layers.pending,
                    view.field_layers.last_error
                );
                return false;
            }
            let size = (
                world_size.x.raw() as f32 / 65536.0,
                world_size.y.raw() as f32 / 65536.0,
            );
            for (id, layer) in layers.iter().enumerate() {
                assert_eq!(layer.field_id, id as u16);
                assert_eq!((layer.width, layer.height), (width, height));
                assert_eq!(layer.values.len(), usize::from(width) * usize::from(height));
                assert_eq!(layer.tick, frame.tick);
                assert_eq!(layer.bounds, WorldRect::new(0.0, 0.0, size.0, size.1));
            }
            let physical = view.shared.borrow().vfx.world_size().unwrap();
            assert_eq!((physical.width, physical.height), size);
            true
        });
        if ready {
            break;
        }
        assert!(
            Instant::now() < until,
            "no initial frame from the real host"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    drop(window);
    app.update(|cx| cx.shutdown());
}

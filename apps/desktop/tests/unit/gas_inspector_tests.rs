use super::*;

#[test]
fn season_clock_tracks_the_loaded_configuration_in_both_languages() {
    use crate::scenario_launch::{PreparedScenarioLaunch, StartupOptions};
    let launch = PreparedScenarioLaunch::from_startup_options(StartupOptions::default()).unwrap();
    let mut now = launch.build_simulation().unwrap().tick();
    for (tick, ru, en) in [
        (0, "Рост · такт 1 из 1200", "Growth · tick 1 of 1200"),
        (
            2399,
            "Изобилие · такт 1200 из 1200",
            "Abundance · tick 1200 of 1200",
        ),
        (
            2400,
            "Помутнение · такт 1 из 1200",
            "Murky water · tick 1 of 1200",
        ),
        (
            4799,
            "Затишье · такт 1200 из 1200",
            "Lull · tick 1200 of 1200",
        ),
    ] {
        while now.get() < tick {
            now = now.checked_next().unwrap();
        }
        let phase = launch.config.seasonal_phase_at(now).unwrap();
        assert_eq!(season_label(Language::Ru, phase), ru);
        assert_eq!(season_label(Language::En, phase), en);
    }
}

// GPUI 0.3 stores debug selectors only with debug assertions. In optimized
// tests activate the same rendered buttons via the focus chain and Enter.
#[cfg(not(debug_assertions))]
fn activate_button(view: &Entity<DesktopRuntime>, cx: &mut gpui::VisualTestContext, control: &str) {
    cx.update(|window, app| {
        let registry = Rc::clone(&view.read(app).a11y_focus);
        let count = registry.borrow().registered_len();
        for _ in 0..=count {
            window.focus_next(app);
            if registry
                .borrow()
                .lookup_focused(window, app)
                .is_some_and(|(key, _, _)| key == control)
            {
                return;
            }
        }
        panic!("no focusable gas panel control {control}");
    });
    let keystroke = gpui::Keystroke::parse("enter").unwrap();
    cx.simulate_event(KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(KeyUpEvent { keystroke });
}

#[test]
fn season_map_switches_to_light_and_toxin_on_a_paused_archipelago() {
    use crate::scenario_launch::{PreparedScenarioLaunch, StartupOptions};
    use crate::sim_bridge::SchedulerBackend;
    let sim = PreparedScenarioLaunch::from_startup_options(StartupOptions::default())
        .unwrap()
        .build_simulation()
        .unwrap();
    let phase = sim.seasonal_phase().unwrap();
    let host = vitagene_scheduler::SimHost::spawn(sim).unwrap();
    let bridge = SimBridge::spawn(
        Box::new(SchedulerBackend::from_host(host)),
        Default::default(),
    );
    let mut app = gpui::TestAppContext::single();
    {
        let (view, cx) =
            app.add_window_view(|window, cx| DesktopRuntime::new_for_test(window, cx, bridge));
        cx.simulate_resize(size(px(1280.0), px(720.0)));
        let until = Instant::now() + Duration::from_secs(12);
        while !cx.update(|_, app| {
            view.update(app, |runtime, cx| {
                runtime.poll_bridge(Instant::now());
                cx.notify();
                runtime.frames.gas_report.is_some() && runtime.frames.seasonal_phase == Some(phase)
            })
        }) {
            assert!(
                Instant::now() < until,
                "missing season descriptor for first frame"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        cx.update(|window, app| window.draw(app).clear(app));
        cx.run_until_parked();
        #[cfg(debug_assertions)]
        {
            let body = cx.debug_bounds("inspector-body").unwrap();
            let bounds = cx.debug_bounds("season-layers").unwrap();
            assert!(body.contains(&bounds.center()));
            assert!(body.contains(&cx.debug_bounds("season-label").unwrap().center()));
            cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        }
        #[cfg(not(debug_assertions))]
        activate_button(&view, cx, "season-layers");
        cx.run_until_parked();
        cx.update(|_, app| {
            let runtime = view.read(app);
            assert_eq!(runtime.field_layers.selected, [0, 3]);
            assert_eq!(runtime.frames.current_frame.as_ref().unwrap().tick, 0);
        });
        #[cfg(debug_assertions)]
        {
            let header = "inspector-toggle-gas:header";
            let modifiers = gpui::Modifiers::none();
            let left = gpui::MouseButton::Left;
            let toggle = cx.debug_bounds(header).unwrap().center();
            cx.simulate_click(toggle, modifiers);
            cx.run_until_parked();
            assert!(cx.debug_bounds("gas-inspector").is_none());
            let grip = cx
                .debug_bounds("inspector-grip-gas_cycle")
                .unwrap()
                .center();
            let next = cx.update(|_, app| view.read(app).visible_inspector_sections()[1]);
            let target = match next {
                InspectorSection::VisualEncoding => "inspector-toggle-visual-encoding:header",
                InspectorSection::Camera => "inspector-toggle-camera:header",
                other => panic!("unexpected next section {other:?}"),
            };
            let dest = cx.debug_bounds(target).unwrap().center();
            assert!(cx.debug_bounds("inspector-body").unwrap().contains(&dest));
            cx.simulate_mouse_down(grip, left, modifiers);
            cx.simulate_mouse_move(grip + gpui::point(px(0.), px(10.)), Some(left), modifiers);
            cx.simulate_mouse_move(dest, Some(left), modifiers);
            cx.simulate_mouse_up(dest, left, modifiers);
            cx.run_until_parked();
            assert!(cx.debug_bounds("gas-inspector").is_none());
            assert!(
                cx.debug_bounds(header).unwrap().top() > cx.debug_bounds(target).unwrap().top()
            );
            cx.update(|_, app| {
                let runtime = view.read(app);
                assert_eq!(runtime.visible_inspector_sections()[0], next);
                assert_eq!(runtime.frames.current_frame.as_ref().unwrap().tick, 0);
                assert_eq!(runtime.field_layers.selected, [0, 3]);
            });
        }
    }
    app.update(|cx| cx.shutdown());
}

#[test]
fn gas_off_is_only_announced_after_an_older_world_publishes_its_frame() {
    let backend = crate::sim_bridge::SchedulerBackend::connect().unwrap();
    let bridge = SimBridge::spawn(Box::new(backend), Default::default());
    let mut app = gpui::TestAppContext::single();
    {
        let (view, cx) = app.add_window_view(|window, cx| {
            let mut runtime = DesktopRuntime::new_for_test(window, cx, bridge);
            runtime.poll_requested = false;
            runtime
        });
        cx.simulate_resize(size(px(1280.0), px(1024.0)));
        cx.update(|window, app| window.draw(app).clear(app));
        cx.update(|_, app| {
            let frames = &view.read(app).frames;
            assert!(frames.current_frame.is_none());
            assert!(frames.gas_report.is_none());
        });
        #[cfg(debug_assertions)]
        assert!(cx.debug_bounds("gas-off").is_none());
        let deadline = Instant::now() + Duration::from_secs(8);
        while !cx.update(|_, app| {
            view.update(app, |runtime, cx| {
                runtime.poll_bridge(Instant::now());
                cx.notify();
                runtime.frames.current_frame.is_some()
            })
        }) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        cx.update(|window, app| window.draw(app).clear(app));
        cx.run_until_parked();
        cx.update(|_, app| {
            let runtime = view.read(app);
            let frame = runtime.frames.current_frame.as_deref().unwrap();
            let config = runtime.bridge.world_configuration(frame).unwrap();
            assert!(matches!(config.ruleset_version, 1..=3));
            assert!(runtime.frames.gas_report.is_none());
        });
        #[cfg(debug_assertions)]
        {
            assert!(cx.debug_bounds("gas-off").is_some());
            assert!(cx.debug_bounds("gas-inspector").is_none());
        }
        assert_eq!(tr(Language::Ru, "gas.off"), "Круговорот газов выключен");
        assert_eq!(tr(Language::En, "gas.off"), "Gas cycle is off");
    }
    app.update(|cx| cx.shutdown());
}

/// GPUI test-support draws into the in-memory test window.
#[test]
fn gas_inspector_opens_the_field_and_follows_a_live_producer_without_advancing_time() {
    use crate::sim_bridge::SchedulerBackend;
    use gpui::TestAppContext;
    use vitagene_scheduler::{Ruleset, SimConfig, SimHost, Simulation};

    let mut config = SimConfig {
        initial_cells: 1,
        light_uniform_raw: 1 << 16,
        ..SimConfig::default()
    };
    config.set_ruleset_profile(Ruleset::EcologyV4);
    config.world.width_cells = 512;
    config.world.height_cells = 512;
    config.abiotic.carbon_dioxide_uniform_raw = 4 << 16;
    let sim =
        Simulation::from_asm(config, "GENE Day\n LOAD R0, #1\n CONVERT R0, 0, 1\nEND\n").unwrap();
    let host = SimHost::spawn(sim).unwrap();
    let bridge = SimBridge::spawn(
        Box::new(SchedulerBackend::from_host(host)),
        Default::default(),
    );
    let mut app = TestAppContext::single();
    {
        let (view, cx) = app.add_window_view(|window, cx| {
            let mut runtime = DesktopRuntime::new_for_test(window, cx, bridge);
            runtime.ui.set_language(Language::Ru);
            runtime.ui.layout.set_inspector_width(240.0);
            runtime
        });
        cx.simulate_resize(size(px(1280.0), px(720.0)));
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut requested = false;
        loop {
            let ready = cx.update(|_, app| {
                view.update(app, |runtime, cx| {
                    runtime.poll_bridge(Instant::now());
                    if !requested && runtime.frames.gas_report.is_some() {
                        runtime.bridge.step(6).unwrap();
                        requested = true;
                    }
                    cx.notify();
                    runtime
                        .frames
                        .gas_report
                        .as_ref()
                        .is_some_and(|g| g.end_tick == 6)
                })
            });
            if ready {
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        #[cfg(debug_assertions)]
        {
            cx.update(|window, app| window.draw(app).clear(app));
            cx.run_until_parked();
            let baseline = cx.debug_bounds("gas-inspector").unwrap().size.height;
            let original = cx.update(|_, app| view.read(app).frames.gas_report.clone().unwrap());
            for busy in [true, false] {
                cx.update(|_, app| {
                    view.update(app, |runtime, cx| {
                        let mut sample = (*original).clone();
                        if busy {
                            sample.total.last_failure = Some(GasFailure::GasCapacity);
                            sample.total.eater = sample.total.producer;
                            sample.total.scavenger = sample.total.producer;
                            sample.total.toxins_raw = 123 << 16;
                        } else {
                            sample.total = GasRegion::default();
                        }
                        runtime.frames.gas_report = Some(Arc::new(sample));
                        cx.notify();
                    })
                });
                cx.update(|window, app| window.draw(app).clear(app));
                cx.run_until_parked();
                assert_eq!(
                    cx.debug_bounds("gas-inspector").unwrap().size.height,
                    baseline
                );
            }
            cx.update(|_, app| {
                view.update(app, |runtime, cx| {
                    runtime.frames.gas_report = Some(original);
                    cx.notify();
                })
            });
        }
        for control in ["gas-layers", "gas.producer"] {
            cx.update(|window, app| window.draw(app).clear(app));
            cx.run_until_parked();
            #[cfg(debug_assertions)]
            {
                let bounds = cx.debug_bounds(control).expect("gas panel action");
                let panel = cx.debug_bounds("gas-inspector").unwrap();
                assert!(cx.debug_bounds("gas-off").is_none());
                assert!(panel.contains(&bounds.center()));
                let body = cx.debug_bounds("inspector-body").unwrap();
                assert!(
                    body.contains(&bounds.center()),
                    "{control} {bounds:?} outside {body:?}"
                );
                cx.simulate_click(bounds.center(), gpui::Modifiers::none());
            }
            #[cfg(not(debug_assertions))]
            activate_button(&view, cx, control);
            cx.run_until_parked();
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let ready = cx.update(|_, app| {
                view.update(app, |runtime, _| {
                    runtime.poll_bridge(Instant::now());
                    assert!(
                        runtime.field_layers.last_error.is_none(),
                        "{:?}",
                        runtime.field_layers.last_error
                    );
                    assert!(runtime.field_layers.oversized_grid.is_none());
                    runtime.field_layers.layers.len() == 2
                })
            });
            if ready {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "expected both gas overlays for a 512 × 512 world"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        cx.update(|_, app| {
            let runtime = view.read(app);
            assert_eq!(runtime.field_layers.selected, [4, 5]);
            for id in [4, 5] {
                let layer = &runtime.field_layers.layers[&id];
                assert_eq!((layer.width, layer.height, layer.tick), (512, 512, 6));
            }
            let report = runtime.frames.gas_report.as_deref().unwrap();
            assert_eq!(report.regions.len(), 64 * 64);
            assert!(report.region(511, 511).is_some());
            assert_eq!(runtime.selected_cell_id(), Some(1));
            let frame = runtime.frames.current_frame.as_ref().unwrap();
            assert_eq!(frame.tick, 6);
            assert_eq!(frame.summary.state, SimState::Paused);
            let cell = frame.cells[0];
            assert_eq!(
                runtime
                    .bridge
                    .world_configuration(frame)
                    .unwrap()
                    .ruleset_version,
                4
            );
            let (area, _) =
                local_region(report, cell.x_q16_16, cell.y_q16_16, Language::Ru).unwrap();
            assert_eq!(area.producer.unwrap().raw(), cell.cell_id);
            assert_eq!(area.produced_raw, 1 << 16);
            assert_eq!(
                runtime.shared.borrow().camera.center(),
                Vec2::new(fixed_to_f32(cell.x_q16_16), fixed_to_f32(cell.y_q16_16))
            );
        });
        cx.simulate_resize(size(px(1024.0), px(576.0)));
        cx.update(|window, app| window.draw(app).clear(app));
        cx.run_until_parked();
        #[cfg(debug_assertions)]
        {
            let gas = cx.debug_bounds("gas-inspector").unwrap();
            assert!(gas.top() >= cx.debug_bounds("inspector-passport").unwrap().bottom());
            assert!(gas.size.width <= cx.debug_bounds("inspector-body").unwrap().size.width);
        }
    }
    app.update(|cx| cx.shutdown());
}

#[test]
fn gas_inspector_maps_non_unit_positions_and_clipped_edge_regions() {
    const SIZE: i32 = 2 << 16;
    let mut report = GasReport {
        start_tick: 84,
        end_tick: 87,
        width: 17,
        height: 11,
        cell_size_raw: SIZE,
        tile_size: 8,
        photooxidation_enabled: false,
        total: GasRegion::default(),
        regions: vec![GasRegion::default(); 6],
    };
    report.regions[5].shortages = 3;
    let (region, name) = local_region(&report, 16 * SIZE, 10 * SIZE, Language::Ru).unwrap();
    assert_eq!(name, "Участок x 16–16 · y 8–10");
    assert_eq!(region.shortages, 3);
    assert_eq!(
        local_region(&report, 16 * SIZE - 1, 10 * SIZE, Language::En)
            .unwrap()
            .0
            .shortages,
        0
    );
    assert!(local_region(&report, -1, 0, Language::En).is_none());
    assert!(local_region(&report, 17 * SIZE + 1, 0, Language::En).is_none());
    assert_eq!(
        interval_label(Language::Ru, &report),
        "Тики 85–87 · количество в q"
    );
    report.end_tick = report.start_tick;
    assert_eq!(
        interval_label(Language::En, &report),
        "Tick 84 · initial stocks in q"
    );
}

#[test]
fn gas_inspector_preserves_gross_flows_signs_and_localized_failure_reasons() {
    let area = GasRegion {
        oxygen_raw: 100,
        carbon_dioxide_raw: 87,
        produced_raw: 12,
        consumed_raw: 10,
        oxygen_inflow_raw: -2,
        carbon_dioxide_inflow_raw: 2,
        ..GasRegion::default()
    };
    assert_eq!(
        gas_rows(&area),
        [
            ("gas.stock", 100, 87),
            ("gas.production", 12, 10),
            ("gas.consumption", 10, 12),
            ("gas.transport", -2, 2),
        ]
    );
    assert_eq!(quantity(0, true), "0");
    assert_eq!(quantity(-1, true), "-0.00002");
    assert_eq!(quantity(1 << 15, true), "+0.5");
    assert_eq!(quantity(10 << 16, false), "10");
    for reason in [
        GasFailure::Oxygen,
        GasFailure::CarbonDioxide,
        GasFailure::GasCapacity,
        GasFailure::Temperature,
        GasFailure::Reaction,
    ] {
        let key = failure_key(reason);
        for lang in Language::ALL {
            assert!(!tr(lang, key).contains('⟦'));
        }
        assert_ne!(tr(Language::En, key), tr(Language::Ru, key));
    }
}

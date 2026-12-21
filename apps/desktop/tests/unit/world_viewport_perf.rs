//! Fixed camera, fixed population, real GPUI prepaint/paint on TestApp.
//! This measures host-side frame preparation and scene submission, not display.

use super::*;
use criterion::{BenchmarkId, Criterion, Throughput};
use gpui::{TestApp, TestAppWindow};
use std::hint::black_box;
use std::time::Duration;
use vitagene_render::{Camera, PhenotypeLoci, PhenotypeVisual};

const WIDTH: f32 = 1920.0;
const HEIGHT: f32 = 1080.0;
const SCENES: [(usize, usize, f32); 3] = [(20, 15, 26.0), (40, 25, 13.5), (125, 80, 4.0)];

struct Fixture {
    state: Rc<RefCell<SharedViewport>>,
    before: Arc<WorldSnapshot>,
    now: Arc<WorldSnapshot>,
    glow: Arc<Image>,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            WorldViewport::new(
                Rc::clone(&self.state),
                Arc::clone(&self.before),
                Arc::clone(&self.now),
                0.5,
                Arc::clone(&self.glow),
                LodConfig::default(),
            )
            .size_full(),
        )
    }
}

fn snapshot(cols: usize, rows: usize, radius: f32, tick: u64) -> WorldSnapshot {
    let mut snapshot = WorldSnapshot::new(tick);
    for i in 0..cols * rows {
        let x = ((i % cols) as f32 + 0.5) * WIDTH / cols as f32 - WIDTH / 2.0;
        let y = ((i / cols) as f32 + 0.5) * HEIGHT / rows as f32 - HEIGHT / 2.0;
        let slot = (i % 15) as u16;
        let visual = PhenotypeVisual::from_loci(&PhenotypeLoci {
            shape_class: (slot % 5) as u8,
            shape_param: slot * 4131,
            pigment_warm: slot * 4000,
            pigment_cool: (15 - slot) * 4000,
            pigment_sat: 42000,
            wall_waviness: 41500,
            wall_thickness: slot * 3500,
            ..Default::default()
        });
        snapshot.cells.push(
            RenderCell::from_world(i as u64 + 1, x + tick as f32, y, radius, slot, 0.65)
                .with_orientation_rad((i % 8) as f32 * std::f32::consts::FRAC_PI_8)
                .with_phenotype(Some(visual)),
        );
    }
    snapshot
}

fn fixture(app: &mut TestApp, cols: usize, rows: usize, radius: f32) -> TestAppWindow<Fixture> {
    let mut state = SharedViewport::new();
    state.camera_fitted = true;
    state.camera = Camera::new(0.0, 0.0, 1.0);
    state.hover = Some(1);
    let before = Arc::new(snapshot(cols, rows, radius, 0));
    let now = Arc::new(snapshot(cols, rows, radius, 1));
    let mut window = app.open_window_with_options(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: gpui::point(px(0.0), px(0.0)),
                size: size(px(WIDTH), px(HEIGHT)),
            })),
            ..Default::default()
        },
        |_, _| Fixture {
            state: Rc::new(RefCell::new(state)),
            before,
            now,
            glow: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                glow_atlas_png(&GlowAtlasSpec::default(), &GLOW_PALETTE),
            )),
        },
    );
    window.draw();
    app.run_until_parked();
    window
}

fn draw_mode(window: &mut TestAppWindow<Fixture>, mode: CellColorMode, count: usize) {
    window.update(|fixture, _, cx| {
        fixture.state.borrow_mut().color_mode = mode;
        cx.notify();
    });
    window.draw();
    window.read(|fixture, _| {
        let state = fixture.state.borrow();
        let frame = state.frame.as_ref().expect("viewport painted");
        assert_eq!(frame.visible_cell_count(), count);
        assert_eq!(frame.viewport.width, WIDTH);
        assert_eq!(frame.viewport.height, HEIGHT);
        assert!(frame.cell(1).is_some());
        assert!(frame.interpolated);
        assert!(
            state.atlas.is_some(),
            "do not measure cold palette fallback"
        );
    });
}

#[test]
fn viewport_all_color_modes_keep_the_projected_cells_at_every_lod() {
    let mut app = TestApp::new();
    for radius in [0.9, 3.0, 26.0, 90.0] {
        let mut window = fixture(&mut app, 10, 5, radius);
        for mode in CellColorMode::ALL {
            draw_mode(&mut window, mode, 50);
            window.read(|fixture, _| {
                let state = fixture.state.borrow();
                let counts = state.frame.as_ref().unwrap().lod_counts;
                let tiers = if radius < 1.6 {
                    (50, 0, 0)
                } else if radius < 4.5 {
                    (0, 50, 0)
                } else {
                    (0, 0, 50)
                };
                assert_eq!((counts.far, counts.mid, counts.near), tiers);
            });
        }
    }
    app.update(|cx| cx.shutdown());
}

#[test]
#[ignore = "Criterion benchmark. Run separately with --release --ignored --nocapture"]
fn criterion_desktop_viewport() {
    let mut app = TestApp::new();
    let mut criterion = Criterion::default()
        .sample_size(15)
        .warm_up_time(Duration::from_millis(650))
        .measurement_time(Duration::from_secs(2))
        .without_plots();
    let mut group = criterion.benchmark_group("desktop_viewport");
    for (cols, rows, radius) in SCENES {
        let count = cols * rows;
        let mut window = fixture(&mut app, cols, rows, radius);
        group.throughput(Throughput::Elements(count as u64));
        for mode in CellColorMode::ALL {
            draw_mode(&mut window, mode, count);
            let prior = window.read(|fixture, _| fixture.state.borrow().frame.clone().unwrap());
            group.bench_function(BenchmarkId::new(format!("{mode:?}"), count), |b| {
                b.iter(|| {
                    window.draw();
                    black_box(window.read(|fixture, _| fixture.state.borrow().last_breakdown_ms))
                });
            });
            window.read(|fixture, _| {
                let state = fixture.state.borrow();
                let frame = state.frame.as_ref().unwrap();
                assert!(!Rc::ptr_eq(&prior, frame), "cached frame skipped the draw");
                assert_eq!(frame.visible_cell_count(), count);
                eprintln!(
                    "mode={mode:?} n={count} last_build_grid_bonds_cells_ms={:?}",
                    state.last_breakdown_ms
                );
            });
        }
    }
    group.finish();
    app.update(|cx| cx.shutdown());
}

// Keep the phenotype mixture of the main viewport suite, but pack adjacent
// cells at the Corona spacing. Move both snapshots to exercise interpolation.
fn tissue(cols: usize, rows: usize, radius: f32, tick: u64) -> Arc<WorldSnapshot> {
    use vitagene_render::{RenderBond, fixed_from_f32};
    let mut scene = snapshot(cols, rows, radius, tick);
    let pitch = 2.0625 * radius;
    for (i, c) in scene.cells.iter_mut().enumerate() {
        let (x, y) = (i % cols, i / cols);
        c.x = fixed_from_f32(pitch * (x as f32 - (cols - 1) as f32 * 0.5) + tick as f32);
        c.y = fixed_from_f32(pitch * (y as f32 - (rows - 1) as f32 * 0.5));
        for (linked, offset) in [(x > 0, 1), (y > 0, cols as u64)] {
            if linked {
                scene.bonds.push(RenderBond::from_strength(
                    scene.bonds.len() as u64 + 1,
                    c.id - offset,
                    c.id,
                    0,
                    1.0,
                ));
            }
        }
    }
    Arc::new(scene)
}

#[test]
#[ignore = "Criterion benchmark. Run separately with --release --ignored --nocapture"]
fn criterion_organism_membranes() {
    let mut app = TestApp::new();
    let mut criterion = Criterion::default()
        .sample_size(15)
        .warm_up_time(Duration::from_millis(650))
        .measurement_time(Duration::from_secs(2))
        .without_plots();
    let mut group = criterion.benchmark_group("organism_membranes");
    let mut compare = |mut window: TestAppWindow<Fixture>, name: &str| {
        let (mode, n, bonds) = window.read(|f, _| {
            (
                f.state.borrow().color_mode,
                f.now.cells.len(),
                f.now.bonds.len(),
            )
        });
        for enabled in [false, true] {
            window.update(|fixture, _, _| fixture.state.borrow_mut().show_membranes = enabled);
            draw_mode(&mut window, mode, n);
            let prior = window.read(|fixture, _| fixture.state.borrow().frame.clone().unwrap());
            assert_eq!(prior.bonds.len(), bonds);
            let shapes = vitagene_render::membrane::membranes(&prior, None);
            assert_eq!(shapes.len(), usize::from(n < 10_000));
            let id = BenchmarkId::new(if enabled { "on" } else { "off" }, name);
            group.bench_function(id, |b| {
                b.iter(|| {
                    window.draw();
                    black_box(window.read(|fixture, _| fixture.state.borrow().last_breakdown_ms))
                });
            });
            window.read(|fixture, _| {
                let state = fixture.state.borrow();
                assert!(!Rc::ptr_eq(&prior, state.frame.as_ref().unwrap()));
            });
        }
    };
    let mut actual = fixture(&mut app, 5, 5, 36.0);
    actual.update(|fixture, _, cx| {
        let (state, scene) = corona_frame("--solar-corona", 156);
        fixture.before = Arc::clone(&scene);
        fixture.now = scene;
        fixture.state = Rc::new(RefCell::new(state));
        cx.notify();
    });
    compare(actual, "corona-156");
    for (cols, rows, r) in [(5, 5, 36.0), (20, 15, 26.0), (40, 25, 13.5), (125, 80, 4.0)] {
        let mut window = fixture(&mut app, cols, rows, r);
        window.update(|fixture, _, cx| {
            fixture.before = tissue(cols, rows, r, 0);
            fixture.now = tissue(cols, rows, r, 1);
            cx.notify();
        });
        compare(window, &(cols * rows).to_string());
    }
    group.finish();
    app.update(|cx| cx.shutdown());
}

/// Same cells, positions, genomes, light, budgets and compact division geometry.
/// Only the rules change. Includes divergent behavior once the attackers bite.
#[test]
#[ignore = "Criterion benchmark. Run separately with --release --ignored --nocapture"]
fn criterion_living_corona_ticks() {
    use crate::scenario_launch::{PreparedScenarioLaunch, StartupOptions};
    use vitagene_scheduler::Ruleset;
    let mut criterion = Criterion::default()
        .sample_size(20)
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(4))
        .without_plots();
    let mut group = criterion.benchmark_group("living_corona_first_120_ticks");
    for (name, ruleset) in [
        ("control", Ruleset::EcologyV4),
        ("membrane", Ruleset::EcologyV7),
    ] {
        let options = StartupOptions::from_args(["--living-corona"]);
        let mut plan = PreparedScenarioLaunch::from_startup_options(options).unwrap();
        plan.config.ruleset = ruleset;
        group.bench_function(name, |b| {
            b.iter_batched_ref(
                || plan.build_simulation().unwrap(),
                |sim| {
                    sim.run_ticks(120).unwrap();
                    black_box(sim.counters().emits)
                },
                criterion::BatchSize::SmallInput,
            );
        });
    }
    group.finish();
}

/// Identical observation window. Setup, restoration and rendering are excluded.
#[test]
#[ignore = "Criterion benchmark. Run separately with --release --ignored --nocapture"]
fn criterion_mending_corona_ticks() {
    use crate::scenario_launch::{PreparedScenarioLaunch, StartupOptions};
    let mut criterion = Criterion::default()
        .sample_size(20)
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(5))
        .without_plots();
    let mut group = criterion.benchmark_group("corona_ticks_120_to_720");
    for (name, preset) in [
        ("G27", "--living-corona"),
        ("G28", "--mending-corona"),
        ("G28_wounded", "--mending-demo"),
        ("G29", "--pulse-corona"),
        ("G29_wounded", "--pulse-demo"),
    ] {
        let plan =
            PreparedScenarioLaunch::from_startup_options(StartupOptions::from_args([preset]))
                .unwrap();
        group.bench_function(name, |b| {
            b.iter_batched_ref(
                || {
                    let mut sim = plan.build_simulation().unwrap();
                    sim.run_ticks(120 - sim.tick().get()).unwrap();
                    sim
                },
                |sim| {
                    sim.run_ticks(600).unwrap();
                    black_box(sim.counters().transfers)
                },
                criterion::BatchSize::SmallInput,
            );
        });
    }
    group.finish();
}

/// Identical wound, camera and membrane. Only the captured transfers differ.
#[test]
#[ignore = "Criterion benchmark. Run separately with --release --ignored --nocapture"]
fn criterion_pulse_frame() {
    let mut app = TestApp::new();
    let mut criterion = Criterion::default()
        .sample_size(20)
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(4))
        .without_plots();
    let mut group = criterion.benchmark_group("pulse_frame_150");
    let mut window = fixture(&mut app, 5, 5, 36.0);
    for enabled in [false, true] {
        let (mut state, scene) = corona_frame("--pulse-demo", 150);
        if !enabled {
            state.vfx.clear_active();
        }
        let count = scene.cells.len();
        window.update(|fixture, _, cx| {
            fixture.before = Arc::clone(&scene);
            fixture.now = scene;
            fixture.state = Rc::new(RefCell::new(state));
            cx.notify();
        });
        draw_mode(&mut window, CellColorMode::ObservedBehavior, count);
        let instances = |fixture: &Fixture| {
            let state = fixture.state.borrow();
            state.vfx.output().map_or(0, |frame| frame.instances.len())
        };
        let visible = window.read(|f, _| instances(f));
        assert_eq!(visible > 0, enabled);
        group.bench_function(BenchmarkId::new("transfers", visible), |b| {
            b.iter(|| {
                window.draw();
                black_box(window.read(|f, _| f.state.borrow().last_breakdown_ms))
            });
        });
        assert_eq!(window.read(|f, _| instances(f)), visible);
    }
    group.finish();
    app.update(|cx| cx.shutdown());
}

fn corona_frame(preset: &str, tick: u64) -> (SharedViewport, Arc<WorldSnapshot>) {
    use crate::scenario_launch::{PreparedScenarioLaunch, StartupOptions};
    use vitagene_scheduler::{HOST_BRANCH_ID, HOST_WORLD_ID};
    let options = StartupOptions::from_args([preset]);
    let mut sim = PreparedScenarioLaunch::from_startup_options(options)
        .unwrap()
        .build_simulation()
        .unwrap();
    sim.run_ticks(tick.checked_sub(sim.tick().get()).unwrap())
        .unwrap();
    let frame = sim
        .snapshot_frame(1, HOST_WORLD_ID, HOST_BRANCH_ID, 0)
        .unwrap();
    let scene = Arc::new(snapshot_from_sim_frame(&frame));
    let mut state = SharedViewport::new();
    state.camera_fitted = true;
    state.camera = Camera::new(11.8, 11.8, 40.5);
    state.color_mode = CellColorMode::ObservedBehavior;
    state.ecology = Rc::new(crate::ecology::EcologyOverlay::from_frame(&frame));
    if preset == "--pulse-demo" {
        use vitagene_protocol::sim::{CellTransferEventV1, SimEventPayloadV1, SimEventV1};
        let events: Vec<_> = sim
            .tick_capture()
            .transfers
            .iter()
            .enumerate()
            .map(|(i, tr)| SimEventV1 {
                world_id: HOST_WORLD_ID,
                branch_id: HOST_BRANCH_ID,
                world_epoch: 1,
                tick: tr.tick,
                sequence: i as u64 + 1,
                payload: SimEventPayloadV1::CellTransfer(CellTransferEventV1 {
                    source_cell: tr.source.raw(),
                    target_cell: tr.target.raw(),
                    bond_id: tr.bond_id,
                    substance: tr.substance,
                    amount_raw: tr.amount_raw,
                }),
            })
            .collect();
        let now = std::time::Instant::now();
        state.vfx.set_playback(false, tick);
        let clock = state.vfx.clock_at(now);
        state.vfx.ingest_events_at(clock, &events);
        let middle = state.vfx.clock_at(now + Duration::from_millis(140));
        state.vfx.ingest_events_at(middle, &[]);
        state.vfx.set_playback(true, tick);
    }
    (state, scene)
}

/// Render a real committed frame through DirectX without presenting a window.
#[cfg(target_os = "windows")]
#[test]
#[ignore = "Requires DirectX and --features gpui_platform/test-support"]
fn capture_corona_membranes() {
    let (preset, tick, name) = match std::env::var("VITAGENE_CAPTURE_LIVING_TICK") {
        Ok(tick) if std::env::var_os("VITAGENE_CAPTURE_PULSE").is_some() => (
            "--pulse-demo",
            tick.parse().unwrap(),
            format!("pulse-corona-{tick}"),
        ),
        Ok(tick) if std::env::var_os("VITAGENE_CAPTURE_WOUND").is_some() => (
            "--mending-demo",
            tick.parse().unwrap(),
            format!("mending-corona-{tick}"),
        ),
        Ok(tick) => (
            "--living-corona",
            tick.parse().unwrap(),
            format!("living-corona-{tick}"),
        ),
        Err(_) => ("--solar-corona", 156, String::from("corona")),
    };
    let (mut state, scene) = corona_frame(preset, tick);
    let spec = GlowAtlasSpec::default();
    let mut pixels = vitagene_render::glow_atlas_rgba(&spec, &GLOW_PALETTE);
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let atlas = image::RgbaImage::from_raw(spec.tile_px, spec.height(), pixels).unwrap();
    state.atlas = Some(Arc::new(gpui::RenderImage::new(vec![image::Frame::new(
        atlas,
    )])));
    let state = Rc::new(RefCell::new(state));
    let output = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    let captures = Rc::new(RefCell::new(Vec::new()));
    let result = Rc::clone(&captures);
    gpui_platform::application().run(move |cx| {
        let options = WindowOptions {
            show: false,
            focus: false,
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(880.0), px(860.0)),
                cx,
            ))),
            ..Default::default()
        };
        let shared = Rc::clone(&state);
        let open = cx.open_window(options, move |_, cx| {
            cx.new(|_| Fixture {
                state: shared,
                before: Arc::clone(&scene),
                now: scene,
                glow: Arc::new(Image::from_bytes(
                    ImageFormat::Png,
                    glow_atlas_png(&spec, &GLOW_PALETTE),
                )),
            })
        });
        cx.spawn(async move |cx| {
            let handle = open.await.unwrap();
            // A hidden HWND starts with a 1x1 swap chain. Resize without
            // activation, and let the platform process WM_SIZE before drawing.
            cx.update_window(handle.into(), |_, window, _| {
                window.resize(size(px(880.0), px(860.0)));
            })
            .unwrap();
            for _ in 0..50 {
                cx.background_executor()
                    .timer(Duration::from_millis(20))
                    .await;
                let ready = cx
                    .update_window(handle.into(), |_, window, _| {
                        window.viewport_size().width > px(800.0)
                    })
                    .unwrap();
                if ready {
                    break;
                }
            }
            cx.update_window(handle.into(), |_, window, cx| {
                for enabled in [false, true] {
                    state.borrow_mut().show_membranes = enabled;
                    window.refresh();
                    window.draw(cx).clear(cx);
                    let img = window.render_to_image().expect("DirectX readback");
                    let layer = if enabled { "on" } else { "off" };
                    let path = output.join(format!("{name}-{layer}.png"));
                    std::fs::write(
                        path,
                        vitagene_render::encode_png_rgba(img.width(), img.height(), &img),
                    )
                    .unwrap();
                    result.borrow_mut().push(img);
                }
                cx.quit();
            })
            .unwrap();
        })
        .detach();
    });
    let images = captures.borrow();
    assert_eq!(images.len(), 2);
    assert!(images[0].width() > 800);
    assert!(images[0] != images[1]);
}

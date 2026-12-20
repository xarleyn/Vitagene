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

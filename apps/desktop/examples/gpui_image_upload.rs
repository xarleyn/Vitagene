//! Native GPUI image upload probe. Independent of the world and UI sessions.
//! Run with cargo run --locked --release -p vitagene-desktop --example gpui_image_upload
//! The CPU timer surrounds paint_image, not a GPU fence or presentation.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    App, AppContext, Bounds, Context, Corners, IntoElement, Pixels, QuitMode, Render, RenderImage,
    Styled, TaskExt, Window, WindowBounds, WindowOptions, canvas, px, size,
};
use image::{Frame, RgbaImage};

const WARMUP: usize = 30;
const SAMPLES: usize = 300;
const CASES: [(u32, u32, bool); 4] = [
    (1920, 1080, false),
    (1920, 1080, true),
    (2560, 1440, false),
    (2560, 1440, true),
];

#[derive(Default)]
struct Measurements {
    preparation: Vec<u64>,
    paint: Vec<u64>,
    interval: Vec<u64>,
}

fn summarize(values: &mut [u64]) -> [u64; 4] {
    assert_eq!(values.len(), SAMPLES);
    values.sort_unstable();
    [50_usize, 95, 99, 100].map(|p| values[(p * SAMPLES).div_ceil(100) - 1])
}

#[derive(Default)]
struct Probe {
    case: usize,
    index: usize,
    source: Vec<u8>,
    resident: Option<Arc<RenderImage>>,
    previous: Option<Instant>,
    times: Measurements,
    image_ids: BTreeSet<usize>,
    atlas_observable: Option<bool>,
    failed: bool,
}

impl Probe {
    fn image(&self, width: u32, height: u32) -> Arc<RenderImage> {
        let pixels = RgbaImage::from_raw(width, height, self.source.clone()).unwrap();
        Arc::new(RenderImage::new(vec![Frame::new(pixels)]))
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window) -> Result<(), String> {
        let (width, height, fresh) = CASES[self.case];
        if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
            return Err(format!("empty canvas: {:?}", bounds.size));
        }
        if self.index == 0 {
            self.image_ids.clear();
            let mode = if fresh {
                "новый кадр"
            } else {
                "повтор"
            };
            window.set_window_title(&format!("VITAGENE · GPUI · {width}×{height} · {mode}"));
            self.source = vec![0; (width * height * 4) as usize];
            // Same opaque BGRA8 input in both cases. No animation or decoder.
            for (i, pixel) in self.source.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x = i as u32 % width;
                let y = i as u32 / width;
                *pixel = [
                    68 + (x * 54 / width) as u8,
                    41 + (y * 80 / height) as u8,
                    20,
                    255,
                ];
            }
            self.resident = (!fresh).then(|| self.image(width, height));
            self.previous = None;
        }
        let start = Instant::now();
        let image = self
            .resident
            .clone()
            .unwrap_or_else(|| self.image(width, height));
        let preparation = start.elapsed().as_nanos() as u64;
        let expected_cached = !fresh && self.index > 0;
        if self.image_ids.insert(image.id.0) == expected_cached {
            return Err("unexpected image identity before paint".to_owned());
        }
        // GPUI 0.3.0's DirectXAtlas inherits PlatformAtlas::contains, which
        // always returns false. Only use this hook on backends that expose it.
        if self.atlas_observable == Some(true)
            && window.has_image_atlas_entry(&image) != expected_cached
        {
            return Err("unexpected GPUI atlas entry before paint".to_owned());
        }
        let call = Instant::now();
        window
            .paint_image(
                bounds,
                bounds,
                Corners::default(),
                Arc::clone(&image),
                0,
                false,
            )
            .map_err(|error| error.to_string())?;
        let paint = call.elapsed().as_nanos() as u64;
        let present = window.has_image_atlas_entry(&image);
        if *self.atlas_observable.get_or_insert(present) != present {
            return Err("image did not reach the platform atlas".to_owned());
        }
        let last = self.previous.replace(start);
        if self.index >= WARMUP {
            self.times.preparation.push(preparation);
            self.times.paint.push(paint);
            self.times
                .interval
                .push(start.duration_since(last.unwrap()).as_nanos() as u64);
        }
        self.index += 1;
        if self.index == WARMUP {
            eprintln!("warmup complete: {width}x{height} fresh={fresh}");
        }
        if self.index == WARMUP + SAMPLES {
            let mut times = std::mem::take(&mut self.times);
            println!(
                "texture={width}x{height} fresh={fresh} n={SAMPLES} prepare_ns={:?} paint_ns={:?} interval_ns={:?} canvas={:?} scale={} ids_with_warmup={} atlas_observable={present}",
                summarize(&mut times.preparation),
                summarize(&mut times.paint),
                summarize(&mut times.interval),
                bounds.size,
                window.scale_factor(),
                self.image_ids.len(),
            );
            self.resident = None;
            self.index = 0;
            self.case += 1;
        }
        Ok(())
    }
}

struct NativeWindow(Rc<RefCell<Probe>>);

impl Render for NativeWindow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let state = Rc::clone(&self.0);
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let mut probe = state.borrow_mut();
                if probe.failed || probe.case == CASES.len() {
                    return;
                }
                if let Err(error) = probe.paint(bounds, window) {
                    probe.failed = true;
                    eprintln!("GPUI upload failed: {error}");
                }
                if probe.failed || probe.case == CASES.len() {
                    window.on_next_frame(|window, _| window.remove_window());
                } else {
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
        )
        .size_full()
    }
}

fn main() -> Result<(), String> {
    let result = Rc::new(RefCell::new(Probe::default()));
    let state = Rc::clone(&result);
    println!("GPUI timing in ns [p50, p95, p99, max], warmup={WARMUP}");
    gpui_platform::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(960.0), px(540.0)),
                    cx,
                ))),
                is_resizable: false,
                ..Default::default()
            };
            cx.open_window(options, move |window, cx| {
                println!("adapter={:?}", window.gpu_specs());
                cx.new(move |_| NativeWindow(state))
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
    let result = result.borrow();
    if result.failed || result.case != CASES.len() {
        return Err(format!(
            "incomplete measurement: case={} frames={}",
            result.case, result.index
        ));
    }
    Ok(())
}

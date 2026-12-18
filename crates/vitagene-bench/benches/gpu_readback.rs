//! Optional Criterion benchmark for the wgpu offscreen readback path.
//!
//! Run with:
//! `WGPU_BACKEND=vulkan cargo bench -p vitagene-bench --features gpu --bench gpu_readback`
//! (or `WGPU_BACKEND=dx12`). Without a usable adapter the benchmark prints a
//! skip message and exits cleanly.

use std::hint::black_box;
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use vitagene_gpu::OffscreenRenderer;

const WARMUP_FRAMES: usize = 30;
const RESOLUTIONS: [(u32, u32); 2] = [(1920, 1080), (2560, 1440)];

fn bench_gpu_readback(c: &mut Criterion) {
    let mut group = c.benchmark_group("gpu_offscreen_readback");
    group.sample_size(20);
    group.measurement_time(Duration::from_secs(5));
    for (width, height) in RESOLUTIONS {
        let mut renderer = match OffscreenRenderer::new(width, height) {
            Ok(renderer) => renderer,
            Err(error) => {
                eprintln!(
                    "vitagene-bench: skipping gpu_readback {width}x{height}: offscreen renderer unavailable: {error}"
                );
                continue;
            }
        };
        let info = renderer.adapter_info();
        eprintln!(
            "vitagene-bench: gpu_readback {width}x{height} adapter={} backend={:?} format={:?}",
            info.name,
            renderer.backend(),
            renderer.pixel_format()
        );
        for _ in 0..WARMUP_FRAMES {
            if let Err(error) = renderer.render_frame() {
                eprintln!(
                    "vitagene-bench: skipping gpu_readback {width}x{height}: warmup failed: {error}"
                );
                return;
            }
        }
        group.bench_function(format!("{width}x{height}"), |b| {
            b.iter(|| {
                let frame = renderer.render_frame().expect("frame render succeeds");
                black_box(frame.pixels_bgra.len())
            });
        });
    }
    group.finish();
}

criterion_group!(benches, bench_gpu_readback);
criterion_main!(benches);

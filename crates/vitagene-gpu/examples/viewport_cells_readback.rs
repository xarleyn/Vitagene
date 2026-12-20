//! Serialized wall-clock measurement of instanced cells through CPU BGRA8.
//! See docs/research/viewport-cells-readback.md for scope and interpretation.
#![forbid(unsafe_code)]

#[path = "viewport_cells_readback/scene.rs"]
mod scene;

use scene::{Grid, INSTANCE_BYTES};
use std::process::ExitCode;
use std::time::{Duration, Instant};
use vitagene_gpu::offscreen::{BYTES_PER_PIXEL, padded_bytes_per_row};
use vitagene_gpu::{OffscreenError, OffscreenRenderer};

const RESOLUTIONS: [(u32, u32); 2] = [(1920, 1080), (2560, 1440)];
const GRIDS: [(u32, u32); 2] = [(125, 80), (400, 250)];
const WARMUP: u32 = 30;
const DEFAULT_FRAMES: u32 = 300;
const MAX_FRAMES: u32 = 10_000;

fn options() -> Option<(u32, bool)> {
    let mut args = std::env::args().skip(1);
    let mut frames = None;
    let mut split = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--frames" if frames.is_none() => {
                let count = args.next()?.parse().ok()?;
                if !(1..=MAX_FRAMES).contains(&count) {
                    return None;
                }
                frames = Some(count);
            }
            "--split" if !split => split = true,
            _ => return None,
        }
    }
    Some((frames.unwrap_or(DEFAULT_FRAMES), split))
}

struct Sample {
    prepare: Duration,
    draw: Duration,
    path: Duration,
    total: Duration,
}

fn report(name: &str, samples: &[Sample], measure: impl Fn(&Sample) -> Duration) {
    let mut times: Vec<_> = samples.iter().map(measure).collect();
    times.sort_unstable();
    let ms = |p: usize| times[(p * times.len()).div_ceil(100) - 1].as_secs_f64() * 1e3;
    println!(
        "  {name}_ms p50={:.3} p95={:.3} max={:.3}",
        ms(50),
        ms(95),
        ms(100)
    );
}

fn run(grid: Grid, frames: u32, split: bool) -> Result<(), String> {
    let mut target = OffscreenRenderer::new(grid.width, grid.height).map_err(|e| e.to_string())?;
    let info = target.adapter_info();
    println!(
        "{}x{} cells={} adapter={:?} type={:?} backend={:?} driver={:?} info={:?} format={:?}",
        grid.width,
        grid.height,
        grid.count(),
        info.name,
        info.device_type,
        target.backend(),
        info.driver,
        info.driver_info,
        target.pixel_format(),
    );
    if info.device_type == wgpu::DeviceType::Cpu {
        return Err("software adapter selected, hardware GPU measurement unavailable".into());
    }
    let pipeline = scene::pipeline(&target);
    let bytes = u64::from(grid.count()) * INSTANCE_BYTES;
    let buffer = target.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("Vitagene cell instances"),
        size: bytes,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut instances = Vec::with_capacity(bytes as usize);
    let bgra = u64::from(grid.width * BYTES_PER_PIXEL) * u64::from(grid.height);
    let staging =
        u64::from(padded_bytes_per_row(grid.width, BYTES_PER_PIXEL)) * u64::from(grid.height);
    println!(
        "  bytes upload={bytes} bgra={bgra} staging={staging} explicit_payload={}",
        2 * bytes + 2 * bgra + staging
    );

    let mut samples = Vec::with_capacity(frames as usize);
    for frame in 0..WARMUP + frames {
        let start = Instant::now();
        grid.prepare(frame, &mut instances);
        let ready = Instant::now();
        let mut drawn = ready;
        let image = target
            .render_with(|device, queue, view| {
                queue.write_buffer(&buffer, 0, &instances);
                let mut encoder = device.create_command_encoder(&Default::default());
                scene::draw(&mut encoder, view, &pipeline, &buffer, grid.count());
                if split {
                    // This extra wait changes the workload. Never subtract
                    // quantiles of two independent runs to infer draw cost.
                    let submission_index = queue.submit([encoder.finish()]);
                    device
                        .poll(wgpu::PollType::Wait {
                            submission_index,
                            timeout: None,
                        })
                        .map_err(|error| OffscreenError::DevicePoll(error.to_string()))?;
                    drawn = Instant::now();
                    encoder = device.create_command_encoder(&Default::default());
                }
                Ok(encoder)
            })
            .map_err(|error| format!("frame {frame} failed: {error}"))?;
        let done = Instant::now();
        grid.verify(
            frame,
            &image,
            frame == WARMUP || frame == WARMUP + frames - 1,
        )?;
        if frame >= WARMUP {
            samples.push(Sample {
                prepare: ready - start,
                draw: drawn - ready,
                path: done - ready,
                total: done - start,
            });
        }
    }
    report("prepare", &samples, |s| s.prepare);
    if split {
        report("upload_draw_wait", &samples, |s| s.draw);
        report("copy_map_pack", &samples, |s| s.path - s.draw);
    }
    report("upload_to_bgra", &samples, |s| s.path);
    report("total", &samples, |s| s.total);
    let over = samples
        .iter()
        .filter(|s| s.total.as_secs_f64() > 1.0 / 60.0)
        .count();
    println!("  pixels=verified total_over_60hz={over}/{frames}");
    Ok(())
}

fn main() -> ExitCode {
    let Some((frames, split)) = options() else {
        eprintln!("usage: viewport_cells_readback [--frames 1..={MAX_FRAMES}] [--split]");
        return ExitCode::from(2);
    };
    println!(
        "warmup={WARMUP} samples={frames} split={split} debug_assertions={}",
        cfg!(debug_assertions)
    );
    for (width, height) in RESOLUTIONS {
        for (cols, rows) in GRIDS {
            let grid = Grid {
                width,
                height,
                cols,
                rows,
            };
            if let Err(error) = run(grid, frames, split) {
                eprintln!(
                    "{width}x{height} cells={} measurement failed: {error}",
                    grid.count()
                );
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}

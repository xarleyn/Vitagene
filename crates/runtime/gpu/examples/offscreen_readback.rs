//! Measures the offscreen `wgpu` render + readback round trip used as the
//! Stage B `RenderImage` path.
//!
//! Run with:
//! `cargo run --release -p vitagene-gpu --example offscreen_readback`
//!
//! Optional: pass `--frames N` to change the measured frame count.

use std::time::{Duration, Instant};

use vitagene_gpu::OffscreenRenderer;

const WARMUP_FRAMES: usize = 30;
const DEFAULT_FRAMES: usize = 300;
const RESOLUTIONS: [(u32, u32); 2] = [(1920, 1080), (2560, 1440)];

fn percentile(sorted: &[Duration], percentile: f64) -> Duration {
    if sorted.is_empty() {
        return Duration::ZERO;
    }
    let rank = ((sorted.len() - 1) as f64 * percentile).round() as usize;
    sorted[rank]
}

fn parse_frames() -> usize {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--frames"
            && let Some(value) = args.next()
            && let Ok(parsed) = value.parse::<usize>()
            && parsed > 0
        {
            return parsed;
        }
    }
    DEFAULT_FRAMES
}

fn main() {
    let frames = parse_frames();

    // Probe once for adapter metadata and backend so the header is printed
    // even when later resolutions choose a fallback target format.
    let probe = match OffscreenRenderer::new(16, 16) {
        Ok(renderer) => renderer,
        Err(error) => {
            eprintln!("offscreen renderer unavailable: {error}");
            std::process::exit(2);
        }
    };
    let info = probe.adapter_info();
    println!("adapter: {} ({:?})", info.name, info.device_type);
    println!(
        "backend: {:?}; driver: {} {}",
        probe.backend(),
        info.driver,
        info.driver_info
    );
    println!("warmup_frames: {WARMUP_FRAMES}; measured_frames: {frames}");
    println!(
        "method: serialized round trip per frame (encode + submit + GPU render + copy + map wait + row pack)"
    );
    drop(probe);

    for (width, height) in RESOLUTIONS {
        let mut renderer = match OffscreenRenderer::new(width, height) {
            Ok(renderer) => renderer,
            Err(error) => {
                eprintln!("{width}x{height}: renderer setup failed: {error}");
                std::process::exit(2);
            }
        };

        for _ in 0..WARMUP_FRAMES {
            if let Err(error) = renderer.render_frame() {
                eprintln!("{width}x{height}: warmup failed: {error}");
                std::process::exit(2);
            }
        }

        let mut samples = Vec::with_capacity(frames);
        let loop_start = Instant::now();
        for _ in 0..frames {
            let start = Instant::now();
            match renderer.render_frame() {
                Ok(_) => samples.push(start.elapsed()),
                Err(error) => {
                    eprintln!("{width}x{height}: frame failed: {error}");
                    std::process::exit(2);
                }
            }
        }
        let loop_elapsed = loop_start.elapsed();

        samples.sort();
        let sum: Duration = samples.iter().sum();
        let average = sum / samples.len() as u32;
        let median = percentile(&samples, 0.50);
        let p95 = percentile(&samples, 0.95);
        let max = *samples.last().unwrap_or(&Duration::ZERO);
        let fps = frames as f64 / loop_elapsed.as_secs_f64();
        let payload_bytes = u64::from(width) * u64::from(height) * 4 * frames as u64;
        let payload_mb_s = payload_bytes as f64 / loop_elapsed.as_secs_f64() / 1_000_000.0;

        println!(
            "{width}x{height} format={:?} avg={:.3}ms median={:.3}ms p95={:.3}ms max={:.3}ms fps={:.1} readback_payload={:.0}MB/s",
            renderer.pixel_format(),
            average.as_secs_f64() * 1e3,
            median.as_secs_f64() * 1e3,
            p95.as_secs_f64() * 1e3,
            max.as_secs_f64() * 1e3,
            fps,
            payload_mb_s,
        );
    }
}

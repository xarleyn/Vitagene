//! Optional local display diagnostics. These are animation callback intervals,
//! not OS presentation timestamps. No frame data is kept by default.

use std::fmt::Write as _;
use std::io::Write as _;
use std::time::Instant;

use vitagene_render::ViewFrame;

pub(crate) struct FrameTimings {
    previous: Option<Instant>,
    buffer: Option<String>,
}

impl Default for FrameTimings {
    fn default() -> Self {
        let enabled = std::env::var_os("VITAGENE_FRAME_TIMINGS").is_some_and(|value| value == "1");
        Self {
            previous: None,
            buffer: enabled.then(String::new),
        }
    }
}

impl FrameTimings {
    pub(crate) fn record(
        &mut self,
        now: Instant,
        running_at_one: bool,
        frame: Option<&ViewFrame>,
        viewport_ms: f32,
        breakdown_ms: [f32; 4],
    ) {
        let Some(buffer) = self.buffer.as_mut() else {
            return;
        };
        let Some(frame) = frame.filter(|_| running_at_one) else {
            self.previous = None;
            return;
        };
        let Some(previous) = self.previous.replace(now) else {
            return;
        };
        let elapsed = now.saturating_duration_since(previous).as_micros();
        if elapsed == 0 {
            return;
        }
        let [build_ms, _, _, cells_ms] = breakdown_ms;
        let us = |ms: f32| (ms * 1000.0).round() as u64;
        let _ = writeln!(
            buffer,
            "[vitagene-desktop] pacing_v1 {elapsed},{},{},{},{},{}",
            frame.total_cells,
            frame.visible_cell_count(),
            us(viewport_ms),
            us(build_ms),
            us(cells_ms)
        );
    }

    pub(crate) fn flush(&mut self) {
        if let Some(buffer) = &mut self.buffer
            && !buffer.is_empty()
        {
            let _ = std::io::stderr().lock().write_all(buffer.as_bytes());
            buffer.clear();
        }
    }
}

impl Drop for FrameTimings {
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use vitagene_render::{Camera, LodConfig, ViewSize, WorldSnapshot, build_view_frame};

    #[test]
    fn timing_trace_keeps_long_stalls_and_does_not_bridge_pauses() {
        let start = Instant::now();
        let frame = build_view_frame(
            &WorldSnapshot::new(0),
            &Camera::new(0.0, 0.0, 1.0),
            ViewSize::new(10.0, 5.0),
            &LodConfig::default(),
        );
        let mut trace = FrameTimings {
            previous: None,
            buffer: Some(String::new()),
        };
        for (ms, running) in [
            (0, true),
            (2000, true),
            (3000, false),
            (5000, true),
            (5016, true),
        ] {
            trace.record(
                start + Duration::from_millis(ms),
                running,
                Some(&frame),
                2.5,
                [1.1, 0.0, 0.0, 1.2],
            );
        }
        assert_eq!(
            trace.buffer.take().unwrap(),
            "[vitagene-desktop] pacing_v1 2000000,0,0,2500,1100,1200\n[vitagene-desktop] pacing_v1 16000,0,0,2500,1100,1200\n"
        );
    }
}

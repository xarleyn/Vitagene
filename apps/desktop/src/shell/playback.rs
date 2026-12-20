#[allow(unused_imports)]
use crate::*;

impl DesktopRuntime {
    pub(crate) fn refresh_selected_genome_slot(&mut self) {
        let slot = self.cell_details.as_ref().and_then(|cache| {
            let frame = self.frames.current_frame.as_ref()?;
            let matches = cache.snapshot.world_epoch == frame.world_epoch
                && cache.snapshot.branch_id == frame.branch_id
                && cache.snapshot.tick == frame.tick
                && cache.snapshot.revision == frame.revision;
            matches.then(|| {
                (
                    cache.details.cell_id,
                    genome_palette_slot(
                        cache.details.genome.digest.as_bytes(),
                        CELL_PALETTE_VERSION,
                    ),
                )
            })
        });
        self.shared.borrow_mut().selected_genome_slot = slot;
    }

    pub(crate) fn snap_interpolation(&mut self) {
        self.frames.snap();
    }

    pub(crate) fn toggle_play_inner(&mut self, cx: &mut Context<Self>) {
        let status = self.bridge.status();
        let event = if status.can_pause() {
            Some(OnboardingEvent::Pause)
        } else if status.can_play() || status.state == SimState::Error {
            Some(OnboardingEvent::Play)
        } else {
            None
        };
        let result = if status.can_pause() {
            self.bridge.pause()
        } else if status.can_play() || status.state == SimState::Error {
            self.bridge.play()
        } else {
            Ok(CommandOutcome::IgnoredNoOp)
        };
        if matches!(result, Ok(CommandOutcome::Queued))
            && let Some(event) = event
        {
            self.record_onboarding_event(event);
        }
        self.poll_requested = true;
        self.last_animation_at = None;
        cx.notify();
    }

    pub(crate) fn step_ticks(&mut self, count: u32, cx: &mut Context<Self>) {
        if !self.bridge.status().can_step() {
            return;
        }
        let result = self.bridge.step(count);
        if matches!(result, Ok(CommandOutcome::Queued)) {
            self.record_onboarding_event(OnboardingEvent::Step);
        }
        self.poll_requested = true;
        cx.notify();
    }

    pub(crate) fn set_speed(&mut self, numerator: u32, denominator: u32, cx: &mut Context<Self>) {
        if !self.bridge.status().can_set_speed() {
            return;
        }
        let _ = self.bridge.set_speed(numerator, denominator);
        self.poll_requested = true;
        cx.notify();
    }

    pub(crate) fn set_gap_banner(&mut self, label: &'static str, text: String, now: Instant) {
        self.gap_banner_label = label;
        self.gap_banner = Some(text);
        self.gap_banner_at = Some(now);
    }

    pub(crate) fn request_resync(&mut self, cx: &mut Context<Self>) {
        let _ = self.bridge.request_keyframe();
        self.gap_banner = None;
        self.gap_banner_at = None;
        self.frames.snap_for_resync();
        self.poll_requested = true;
        cx.notify();
    }

    pub(crate) fn apply_pending_fit(&mut self) -> bool {
        let Some(bounds) = self.pending_fit else {
            return false;
        };
        let fitted = self.shared.borrow_mut().fit_bounds(bounds, 0.10);
        if fitted {
            self.pending_fit = None;
        }
        fitted
    }
}

//! Desktop save policy. Only the host captures and commits world state.
use crate::checkpoints::LastCheckpointAction;
use crate::sim_bridge::FrameContext;
use crate::*;
use vitagene_protocol::CheckpointReason;
use vitagene_protocol::sim::{JobStateV1, SaveCommandV1};

pub(crate) const DEFAULT_AUTOSAVE_MINUTES: u16 = 5;
pub(crate) const AUTOSAVE_CHOICES: [u16; 5] = [0, 1, DEFAULT_AUTOSAVE_MINUTES, 10, 15];
const AUTOSAVE_TICKS: u64 = 10_000;
const BACKGROUND_POLL: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(crate) struct WorldSaving {
    shown_extinction: Option<std::sync::Weak<vitagene_scheduler::ExtinctionReport>>,
    clock: Option<AutosaveClock>,
    autosave_pending: bool,
    exit_capture: Option<FrameContext>,
    paused_for_exit: bool,
    pub(crate) exit_error: Option<String>,
    pub(crate) return_focus: Option<FocusHandle>,
}

struct AutosaveClock {
    start: FrameContext,
    running_since: Option<Instant>,
    elapsed: Duration,
}

fn context(status: &BridgeStatus) -> Option<FrameContext> {
    Some(FrameContext {
        world_id: status.world_id?,
        branch_id: status.branch_id?,
        world_epoch: status.world_epoch?,
        tick: status.tick,
        revision: status.revision,
    })
}

impl AutosaveClock {
    fn new(frame: FrameContext, running: bool, now: Instant) -> Self {
        Self {
            start: frame,
            running_since: running.then_some(now),
            elapsed: Duration::ZERO,
        }
    }

    fn due(
        &mut self,
        frame: FrameContext,
        running: bool,
        now: Instant,
        minutes: u16,
        by_tick: bool,
    ) -> bool {
        if self.start.world_id != frame.world_id
            || self.start.branch_id != frame.branch_id
            || self.start.world_epoch != frame.world_epoch
            || frame.tick < self.start.tick
        {
            *self = Self::new(frame, running, now);
        }
        if let Some(previous) = self.running_since {
            self.elapsed += now.saturating_duration_since(previous);
        }
        self.running_since = running.then_some(now);
        let progress = frame.tick - self.start.tick;
        minutes != 0
            && progress > 0
            && ((by_tick && progress >= AUTOSAVE_TICKS)
                || self.elapsed >= Duration::from_secs(u64::from(minutes) * 60))
    }
}

#[cfg(test)]
#[test]
fn autosave_excludes_pause_and_resets_at_world_boundaries() {
    let start = Instant::now();
    let seconds = |value| start + Duration::from_secs(value);
    let mut frame = FrameContext {
        world_id: vitagene_scheduler::HOST_WORLD_ID,
        branch_id: vitagene_scheduler::HOST_BRANCH_ID,
        world_epoch: 0,
        revision: 0,
        tick: 20,
    };
    let mut clock = AutosaveClock::new(frame, true, start);
    frame.tick += 1;
    assert!(!clock.due(frame, false, seconds(20), 1, true));
    assert!(!clock.due(frame, true, seconds(600), 1, true));
    frame.tick += 1;
    assert!(!clock.due(frame, true, seconds(639), 1, true));
    assert!(clock.due(frame, true, seconds(640), 1, true));
    frame.world_epoch += 1;
    frame.tick = 100_000;
    assert!(!clock.due(frame, true, seconds(641), 1, true));
    frame.tick += AUTOSAVE_TICKS;
    assert!(!clock.due(frame, true, seconds(642), 0, true));
    assert!(!clock.due(frame, true, seconds(642), 15, false));
    assert!(clock.due(frame, true, seconds(642), 15, true));
}

impl DesktopRuntime {
    pub(crate) fn autosave_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.ui.language;
        let buttons = AUTOSAVE_CHOICES
            .into_iter()
            .map(|minutes| {
                let label = if minutes == 0 {
                    tr(lang, "settings.autosave.off")
                } else {
                    tr_fmt(lang, "settings.autosave.minutes", &[&minutes.to_string()])
                };
                Self::compact_button(
                    format!("settings-autosave-{minutes}"),
                    label,
                    self.ui.autosave_minutes == minutes,
                    CYAN,
                    cx,
                    move |this, _, cx| {
                        if this.ui.autosave_minutes != minutes {
                            this.ui.autosave_minutes = minutes;
                            this.world_saving.clock = None;
                            this.sync_ui_session_file();
                            cx.notify();
                        }
                    },
                )
            })
            .collect::<Vec<_>>();
        let help = self.checkpoints.unavailable_reason().map_or_else(
            || tr(lang, "settings.autosave.help"),
            |why| {
                tr_fmt(
                    lang,
                    "world.close.unavailable",
                    &[&i18n::sanitize_display(why)],
                )
            },
        );
        let tick_toggle = (self.ui.autosave_minutes != 0).then(|| {
            let enabled = self.ui.autosave_by_tick;
            Self::compact_button(
                "settings-autosave-ticks",
                format!(
                    "{} {}",
                    if enabled { "☑" } else { "☐" },
                    tr(lang, "settings.autosave.ticks")
                ),
                enabled,
                CYAN,
                cx,
                |this, _, cx| {
                    this.ui.autosave_by_tick = !this.ui.autosave_by_tick;
                    this.sync_ui_session_file();
                    cx.notify();
                },
            )
        });
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "settings.autosave")),
            )
            .child(div().text_xs().text_color(rgb(MUTED)).child(help))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(buttons)
                    .children(tick_toggle),
            )
    }

    // Minimized windows do not receive animation frames. Keep the same
    // clock and correlated job polling alive without requesting a render.
    pub(crate) fn start_background_autosave(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BACKGROUND_POLL).await;
                if this
                    .update(cx, |this, _| {
                        if !this.main_window_visible
                            && (this.ui.autosave_minutes != 0 || this.world_saving.autosave_pending)
                        {
                            let now = Instant::now();
                            this.drain_query_results(now);
                            this.checkpoints_drive(now);
                            this.drive_autosave(&this.bridge.status(), now);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn drive_autosave(&mut self, status: &BridgeStatus, now: Instant) {
        if self.world_saving.autosave_pending && !self.save_still_pending() {
            self.world_saving.autosave_pending = false;
            if let Some(error) = &self.checkpoints.last_error
                && !matches!(
                    self.checkpoints.last_action,
                    LastCheckpointAction::Saved { .. }
                )
            {
                self.set_gap_banner("settings.autosave", error.display(self.ui.language), now);
            }
        }
        let minutes = self.ui.autosave_minutes;
        if minutes == 0
            || !status.checkpoint_support.is_available()
            || self
                .frames
                .observations
                .as_ref()
                .is_some_and(|o| o.extinction.is_some())
        {
            self.world_saving.clock = None;
            return;
        }
        let Some(frame) = context(status) else { return };
        let running = status.state == SimState::Running;
        let clock = self
            .world_saving
            .clock
            .get_or_insert_with(|| AutosaveClock::new(frame, running, now));
        if !clock.due(frame, running, now, minutes, self.ui.autosave_by_tick)
            || status.pending_any()
            || !matches!(status.state, SimState::Paused | SimState::Running)
            || self.pending_close_prompt.is_some()
            || self.has_pending_world_launch()
            || self.checkpoints.command_pending_hint().is_some()
        {
            return;
        }
        // Coalesce missed intervals. A failing repository must not cause
        // another capture attempt on every frame.
        self.world_saving.clock = Some(AutosaveClock::new(frame, running, now));
        self.world_saving.autosave_pending = true;
        self.submit_world_save(SaveCommandV1 {
            reason: CheckpointReason::Autosave,
            label: None,
            pin: false,
        });
    }

    fn save_still_pending(&self) -> bool {
        self.checkpoints.command_pending_hint().is_some()
            && !self
                .checkpoints
                .job
                .as_ref()
                .is_some_and(|job| job.exhausted)
    }

    pub(crate) fn show_extinction_once(&mut self, cx: &mut Context<Self>) {
        let Some(report) = self
            .frames
            .observations
            .as_ref()
            .and_then(|o| o.extinction.as_ref())
        else {
            return;
        };
        if self
            .world_saving
            .shown_extinction
            .as_ref()
            .is_some_and(|old| old.as_ptr() == std::sync::Arc::as_ptr(report))
            || !matches!(self.ui.overlay, Overlay::None | Overlay::Timeline)
            || self.pending_close_prompt.is_some()
            || self.has_pending_world_launch()
        {
            return;
        }
        self.world_saving.shown_extinction = Some(std::sync::Arc::downgrade(report));
        if self.ui.overlay == Overlay::None {
            self.open_timeline(cx);
        }
        self.timeline.tab = crate::timeline::TimelineTab::Chronicle;
        cx.notify();
    }

    pub(crate) fn exit_save_in_progress(&self) -> bool {
        matches!(
            self.pending_close_prompt,
            Some(ClosePromptKind::PreparingSave | ClosePromptKind::Saving)
        )
    }

    pub(crate) fn cancel_close(&mut self, cx: &mut Context<Self>) {
        self.pending_close_prompt = None;
        self.close_allow = false;
        self.world_saving.exit_error = None;
        self.world_saving.exit_capture = None;
        self.resume_after_cancel();
        cx.notify();
    }

    fn resume_after_cancel(&mut self) {
        if !self.world_saving.paused_for_exit {
            return;
        }
        let status = self.bridge.status();
        if status.pending_any() {
            return;
        }
        self.world_saving.paused_for_exit = false;
        if status.can_play() {
            let _ = self.bridge.play();
            self.poll_requested = true;
        }
    }

    pub(crate) fn begin_exit_save(&mut self, cx: &mut Context<Self>) {
        if self.pending_close_prompt != Some(ClosePromptKind::World) {
            return;
        }
        self.world_saving.exit_error = None;
        self.pending_close_prompt = Some(ClosePromptKind::PreparingSave);
        self.checkpoints.retry_job_poll(Instant::now());
        self.poll_requested = true;
        cx.notify();
    }

    fn fail_exit_save(&mut self, reason: String, cx: &mut Context<Self>) {
        self.world_saving.exit_error =
            Some(tr_fmt(self.ui.language, "world.close.failed", &[&reason]));
        self.pending_close_prompt = Some(ClosePromptKind::World);
        self.world_saving.exit_capture = None;
        cx.notify();
    }

    pub(crate) fn drive_exit_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_close_prompt.is_none() {
            self.resume_after_cancel();
        }
        if !self.exit_save_in_progress() {
            return;
        }
        let status = self.bridge.status();
        let lang = self.ui.language;
        if status.worker_stopped
            || self.has_pending_world_launch()
            || self.genome_lab_apply_in_flight()
        {
            self.fail_exit_save(tr(lang, "world.close.busy"), cx);
            return;
        }
        if self.save_still_pending() || status.pending_any() {
            return;
        }
        if self.pending_close_prompt == Some(ClosePromptKind::PreparingSave) {
            if status.can_pause() && !self.world_saving.paused_for_exit {
                match self.bridge.pause() {
                    Ok(CommandOutcome::Queued) => self.world_saving.paused_for_exit = true,
                    Ok(_) => {}
                    Err(error) => self.fail_exit_save(i18n::sanitize_display(&error.detail), cx),
                }
                return;
            }
            if status.state != SimState::Paused || context(&status).is_none() {
                self.fail_exit_save(tr(lang, "world.close.changed"), cx);
                return;
            }
            if self.checkpoints.command_pending_hint().is_none() {
                self.world_saving.exit_capture = context(&status);
                self.pending_close_prompt = Some(ClosePromptKind::Saving);
                self.submit_world_save(SaveCommandV1 {
                    reason: CheckpointReason::Manual,
                    label: None,
                    pin: true,
                });
                return;
            }
        }
        if self.pending_close_prompt == Some(ClosePromptKind::Saving)
            && let Some(job) = &self.checkpoints.job
            && job.status.state == JobStateV1::Committed
        {
            if self.world_saving.exit_capture == context(&status)
                && status.state == SimState::Paused
                && job.status.capture_tick == Some(status.tick)
            {
                self.finish_last_window_close(window, cx);
            } else {
                self.fail_exit_save(tr(lang, "world.close.changed"), cx);
            }
            return;
        }
        let reason = self
            .checkpoints
            .last_error
            .as_ref()
            .map_or_else(|| tr(lang, "world.close.busy"), |error| error.display(lang));
        self.fail_exit_save(reason, cx);
    }
}

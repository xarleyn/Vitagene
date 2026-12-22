use super::*;

impl HostCore {
    fn advance_world(&mut self) -> Result<(), crate::SimError> {
        self.begin_extinction_watch();
        #[cfg(feature = "virtual-cluster")]
        {
            let source = lock(&self.shared.regions).clone();
            let world = crate::regions::RegionWorld {
                world: self.world_id,
                branch: self.branch_id,
                epoch: self.world_epoch,
            };
            if let Some(mut region) = source.and_then(|source| source.begin_world_tick(world)) {
                return self.sim.step_regions(region.as_mut());
            }
        }
        self.sim.step()
    }

    pub(super) fn running_tick(&mut self) {
        if let Err(error) = self.advance_world() {
            let error = internal_error(format!("simulation step failed: {error}"));
            self.state = SimState::Error;
            self.push_state_event(SimState::Error);
            self.push_simulation_error(&error);
            if self.subscription.is_some() {
                self.publish_frame(SimState::Error);
            }
            return;
        }
        self.revision = self.revision.saturating_add(1);
        let breakpoint_hit = self.commit_completed_tick();
        if breakpoint_hit {
            // Breakpoints stop the world only on the boundary of a completed
            // base tick; the tick itself always ran to completion above.
            self.state = SimState::Paused;
            self.push_state_event(SimState::Paused);
            if self.subscription.is_some() {
                self.publish_frame(SimState::Paused);
            }
        }
    }

    pub(super) fn step_pending_once(&mut self) {
        if self.pending_step.is_none() {
            self.state = SimState::Paused;
            return;
        }
        let cancel_before_tick = self
            .pending_step
            .as_ref()
            .is_some_and(|pending| pending.cancel.is_cancelled());
        if cancel_before_tick {
            self.finish_pending_step(StepStopReasonV1::Cancelled, SimStatus::Cancelled);
            return;
        }
        if let Err(error) = self.advance_world() {
            let error = internal_error(format!("simulation step failed: {error}"));
            self.fail_pending_step(error);
            return;
        }
        self.revision = self.revision.saturating_add(1);
        let breakpoint_hit = self.commit_completed_tick();
        let budget = self.limits.step_tick_budget;
        let (done, stop_reason, status) = match self.pending_step.as_mut() {
            Some(pending) => {
                pending.completed = pending.completed.saturating_add(1);
                if pending.completed >= pending.requested {
                    (true, StepStopReasonV1::Completed, SimStatus::Completed)
                } else if breakpoint_hit {
                    (true, StepStopReasonV1::Breakpoint, SimStatus::Completed)
                } else if pending.cancel.is_cancelled() || pending.completed >= budget {
                    (true, StepStopReasonV1::Cancelled, SimStatus::Cancelled)
                } else {
                    (false, StepStopReasonV1::Completed, SimStatus::Completed)
                }
            }
            None => (true, StepStopReasonV1::Completed, SimStatus::Completed),
        };
        if done {
            self.finish_pending_step(stop_reason, status);
        }
    }

    pub(super) fn finish_pending_step(&mut self, stop_reason: StepStopReasonV1, status: SimStatus) {
        let Some(pending) = self.pending_step.take() else {
            return;
        };
        self.state = SimState::Paused;
        self.push_state_event(SimState::Paused);
        self.publish_frame(SimState::Paused);
        let reply = self.build_step_reply(&pending, stop_reason, status);
        self.cache_insert(&pending.request, &reply);
        let _ = pending.reply.try_send(reply);
    }

    pub(super) fn fail_pending_step(&mut self, error: SimErrorV1) {
        let Some(pending) = self.pending_step.take() else {
            return;
        };
        self.state = SimState::Error;
        self.push_state_event(SimState::Error);
        self.push_simulation_error(&error);
        let tick = self.tick_u64();
        let mut reply = self.error_reply(
            &pending.request,
            SimStatus::Failed,
            error.code,
            error.retryable,
            error.detail,
        );
        reply.accepted_at_tick = Some(pending.accepted_tick);
        reply.applied_at_tick = Some(tick);
        self.cache_insert(&pending.request, &reply);
        let _ = pending.reply.try_send(reply);
        if self.subscription.is_some() {
            self.publish_frame(SimState::Error);
        }
    }
}

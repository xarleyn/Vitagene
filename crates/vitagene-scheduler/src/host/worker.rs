use super::*;

pub(super) fn host_worker(mut core: HostCore, rx: Receiver<HostMessage>) {
    let mut next_tick_at: Option<Instant> = None;
    let mut next_frame_at: Option<Instant> = None;

    loop {
        match core.state {
            SimState::Paused | SimState::Error | SimState::Restoring => {
                next_tick_at = None;
                next_frame_at = None;
                match rx.recv() {
                    Ok(HostMessage::Request { request, reply }) => {
                        core.handle_request(*request, reply);
                        core.pump_pending_saves();
                        if core.state == SimState::Running {
                            let now = Instant::now();
                            next_tick_at = Some(now + core.tick_period());
                            next_frame_at = core.frame_period().map(|period| now + period);
                        }
                    }
                    Ok(HostMessage::RequestV2 {
                        request,
                        trusted_ui,
                        reply,
                    }) => {
                        core.handle_request_v2(*request, trusted_ui, reply);
                        core.pump_pending_saves();
                        if core.state == SimState::Running {
                            let now = Instant::now();
                            next_tick_at = Some(now + core.tick_period());
                            next_frame_at = core.frame_period().map(|period| now + period);
                        }
                    }
                    Ok(HostMessage::RequestV2Query { request, reply }) => {
                        core.handle_request_v2_query(*request, reply);
                        core.pump_pending_saves();
                    }
                    Ok(HostMessage::Admin { call }) => {
                        core.handle_admin(call);
                        core.pump_pending_saves();
                    }
                    Ok(HostMessage::Shutdown) | Err(_) => break,
                }
            }
            SimState::Stepping => {
                next_tick_at = None;
                next_frame_at = None;
                match rx.try_recv() {
                    Ok(HostMessage::Request { request, reply }) => {
                        core.handle_request(*request, reply);
                        core.pump_pending_saves();
                        if core.state == SimState::Running {
                            let now = Instant::now();
                            next_tick_at = Some(now + core.tick_period());
                            next_frame_at = core.frame_period().map(|period| now + period);
                        }
                    }
                    Ok(HostMessage::RequestV2 {
                        request,
                        trusted_ui,
                        reply,
                    }) => {
                        core.handle_request_v2(*request, trusted_ui, reply);
                        core.pump_pending_saves();
                        if core.state == SimState::Running {
                            let now = Instant::now();
                            next_tick_at = Some(now + core.tick_period());
                            next_frame_at = core.frame_period().map(|period| now + period);
                        }
                    }
                    Ok(HostMessage::RequestV2Query { request, reply }) => {
                        core.handle_request_v2_query(*request, reply);
                        core.pump_pending_saves();
                    }
                    Ok(HostMessage::Admin { call }) => {
                        core.handle_admin(call);
                        core.pump_pending_saves();
                    }
                    Ok(HostMessage::Shutdown) | Err(TryRecvError::Disconnected) => break,
                    Err(TryRecvError::Empty) => core.step_pending_once(),
                }
            }
            SimState::Running => {
                let now = Instant::now();
                let mut wake = next_tick_at.unwrap_or(now);
                if let Some(frame_at) = next_frame_at
                    && frame_at < wake
                {
                    wake = frame_at;
                }
                if wake > now {
                    match rx.recv_timeout(wake.saturating_duration_since(now)) {
                        Ok(HostMessage::Request { request, reply }) => {
                            let speed = is_speed_command(&request);
                            let subscribe = is_subscribe_frames_command(&request);
                            core.handle_request(*request, reply);
                            core.pump_pending_saves();
                            if core.state != SimState::Running {
                                next_tick_at = None;
                                next_frame_at = None;
                            } else {
                                let now = Instant::now();
                                if speed {
                                    next_tick_at = Some(now + core.tick_period());
                                }
                                if subscribe {
                                    next_frame_at = core.frame_period().map(|period| now + period);
                                }
                            }
                            continue;
                        }
                        Ok(HostMessage::RequestV2 {
                            request,
                            trusted_ui,
                            reply,
                        }) => {
                            core.handle_request_v2(*request, trusted_ui, reply);
                            core.pump_pending_saves();
                            if core.state != SimState::Running {
                                next_tick_at = None;
                                next_frame_at = None;
                            }
                            continue;
                        }
                        Ok(HostMessage::RequestV2Query { request, reply }) => {
                            core.handle_request_v2_query(*request, reply);
                            core.pump_pending_saves();
                            if core.state != SimState::Running {
                                next_tick_at = None;
                                next_frame_at = None;
                            }
                            continue;
                        }
                        Ok(HostMessage::Admin { call }) => {
                            core.handle_admin(call);
                            core.pump_pending_saves();
                            continue;
                        }
                        Ok(HostMessage::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => {}
                    }
                } else {
                    match rx.try_recv() {
                        Ok(HostMessage::Request { request, reply }) => {
                            let speed = is_speed_command(&request);
                            let subscribe = is_subscribe_frames_command(&request);
                            core.handle_request(*request, reply);
                            core.pump_pending_saves();
                            if core.state != SimState::Running {
                                next_tick_at = None;
                                next_frame_at = None;
                            } else {
                                let now = Instant::now();
                                if speed {
                                    next_tick_at = Some(now + core.tick_period());
                                }
                                if subscribe {
                                    next_frame_at = core.frame_period().map(|period| now + period);
                                }
                            }
                            continue;
                        }
                        Ok(HostMessage::RequestV2 {
                            request,
                            trusted_ui,
                            reply,
                        }) => {
                            core.handle_request_v2(*request, trusted_ui, reply);
                            core.pump_pending_saves();
                            if core.state != SimState::Running {
                                next_tick_at = None;
                                next_frame_at = None;
                            }
                            continue;
                        }
                        Ok(HostMessage::RequestV2Query { request, reply }) => {
                            core.handle_request_v2_query(*request, reply);
                            core.pump_pending_saves();
                            if core.state != SimState::Running {
                                next_tick_at = None;
                                next_frame_at = None;
                            }
                            continue;
                        }
                        Ok(HostMessage::Admin { call }) => {
                            core.handle_admin(call);
                            core.pump_pending_saves();
                            continue;
                        }
                        Ok(HostMessage::Shutdown) | Err(TryRecvError::Disconnected) => break,
                        Err(TryRecvError::Empty) => {}
                    }
                }
                if core.state != SimState::Running {
                    next_tick_at = None;
                    next_frame_at = None;
                    continue;
                }
                let now = Instant::now();
                if let Some(tick_at) = next_tick_at
                    && now >= tick_at
                {
                    core.running_tick();
                    if core.state != SimState::Running {
                        next_tick_at = None;
                        next_frame_at = None;
                        continue;
                    }
                    let period = core.tick_period();
                    next_tick_at = Some(
                        if now.saturating_duration_since(tick_at) > period.saturating_mul(2) {
                            now + period
                        } else {
                            tick_at + period
                        },
                    );
                }
                if core.state == SimState::Running {
                    let now = Instant::now();
                    if let Some(frame_at) = next_frame_at
                        && now >= frame_at
                    {
                        if core.subscription.is_some() {
                            core.publish_frame(SimState::Running);
                        }
                        let period = core
                            .frame_period()
                            .unwrap_or_else(|| Duration::from_millis(33));
                        next_frame_at = Some(
                            if now.saturating_duration_since(frame_at) > period.saturating_mul(2) {
                                now + period
                            } else {
                                frame_at + period
                            },
                        );
                    }
                }
            }
        }
    }
}

#[allow(unused_imports)]
use crate::*;

impl DesktopRuntime {
    // ----------------------------------------------------------------------
    // Frame polling + interpolation
    // ----------------------------------------------------------------------

    pub(crate) fn poll_bridge(&mut self, now: Instant) {
        self.poll_world_launch();
        let lang = self.ui.language;
        if gap_banner_expired(self.gap_banner_at, now) {
            self.gap_banner = None;
            self.gap_banner_at = None;
        }
        if self
            .navigation
            .notice
            .as_ref()
            .is_some_and(|notice| navigation_notice_expired(Some(notice.at), now))
        {
            self.navigation.notice = None;
        }
        for notice in self.bridge.drain_notices() {
            match notice {
                BridgeNotice::FrameGap(gap) => {
                    self.set_gap_banner(
                        "viewport.gap_game",
                        tr_fmt(
                            lang,
                            "field.gap.frame",
                            &[
                                &gap.last_frame_id.to_string(),
                                &gap.next_available_frame_id.to_string(),
                            ],
                        ),
                        now,
                    );
                    self.frames.snap_for_resync();
                    self.reset_vfx_active();
                }
                BridgeNotice::StaleFrame {
                    reason, frame_id, ..
                } => {
                    self.set_gap_banner(
                        "viewport.stale_game",
                        tr_fmt(
                            lang,
                            "field.gap.stale",
                            &[&frame_id.to_string(), reason.label()],
                        ),
                        now,
                    );
                    self.frames.snap_for_resync();
                    self.reset_vfx_active();
                }
                BridgeNotice::InvalidFrame { frame_id, detail } => {
                    self.set_gap_banner(
                        "viewport.invalid_game",
                        tr_fmt(lang, "field.gap.invalid", &[&frame_id.to_string(), &detail]),
                        now,
                    );
                    self.frames.snap_for_resync();
                    self.reset_vfx_active();
                }
                BridgeNotice::Resync { reason, count } => {
                    self.set_gap_banner(
                        "viewport.resync_game",
                        tr_fmt(lang, "field.gap.resync", &[&count.to_string(), &reason]),
                        now,
                    );
                    self.frames.snap_for_resync();
                    self.reset_vfx_active();
                }
                BridgeNotice::CommandError(_) | BridgeNotice::SourceError(_) => {
                    // Surfaced through `status.last_error` and the state chip.
                }
            }
        }

        let was_running = self.bridge.status().state == SimState::Running;
        let delivered_frame =
            if let Some((delivery, observations)) = self.bridge.poll_frame_with_observations() {
                self.accept_delivery(delivery, was_running, now);
                self.frames.gas_report = observations.as_ref().and_then(|r| r.gas.clone());
                self.frames.seasonal_phase = observations.as_ref().and_then(|r| r.seasonal_phase);
                self.frames.seasonal_toxin_raw =
                    observations.as_ref().map_or(0, |r| r.seasonal_toxin_raw);
                self.frames.observations = observations;
                true
            } else {
                false
            };
        self.drain_vfx_events(now);
        self.drain_query_results(now);
        self.checkpoints_drive(now);
        self.timeline_drive();
        self.world_browser_drive();
        self.ai_activity_drive();
        // Leaderboard replies are applied in on_animation_frame/drive with a
        // Context; poll_bridge only drains the bridge reply into
        // `handle_v2_reply` above (queued for the next drive).
        self.interventions_sync_context();
        let running = self.bridge.status().state == SimState::Running;
        if (!running || delivered_frame) && self.live_reads.debugger_due(now, running) {
            if delivered_frame {
                self.maybe_refresh_trace();
            }
            self.maybe_query_cell_vm();
        }
        self.maybe_query_cell_details(now);
        self.maybe_query_field_layers(now);
        if self.color_mode == CellColorMode::PhenotypeNatural
            && self.phenotype_ui.table_request.is_none()
            && self.live_reads.phenotype_due(now, running)
        {
            self.maybe_query_phenotype_table();
        }
        let _ = self.apply_pending_fit();
        if self.bridge.status().state != SimState::Running {
            self.frames.snap();
        }
    }

    /// Issues read-only `GetField` v2.1 queries for the selected overlay layers.
    /// Deduplicated/throttled per snapshot (`FIELD_LAYER_REFRESH_TICKS_RUNNING`
    /// while running; immediate on selection toggle, pause/step and context
    /// change). Queries never mutate simulation state.
    fn maybe_query_field_layers(&mut self, now: Instant) {
        let Some(frame) = self.frames.current_frame.clone() else {
            return;
        };
        let status = self.bridge.status();
        if status.pending_any() || matches!(status.state, SimState::Restoring) {
            return;
        }
        let running = status.state == SimState::Running;
        let fields = self.field_layers.fields_to_request(
            frame.world_epoch,
            frame.branch_id,
            frame.tick,
            frame.revision,
            running,
            now,
        );
        if fields.is_empty() || !self.live_reads.fields_due(now, running) {
            return;
        }
        let Some(config) = self.bridge.world_configuration(&frame) else {
            self.field_layers.cancel_busy_retries();
            self.field_layers.last_error = Some(tr(self.ui.language, "field.bridge.no_grid"));
            return;
        };
        let grid = FieldGrid::from_geometry(&config.geometry);
        if grid.exceeds_pixel_limit() {
            self.field_layers.cancel_busy_retries();
            self.field_layers.oversized_grid = Some(grid);
            self.field_layers.last_error = None;
            return;
        }
        self.field_layers.oversized_grid = None;
        let snapshot = SnapshotRefV1 {
            world_epoch: frame.world_epoch,
            branch_id: frame.branch_id,
            tick: frame.tick,
            revision: frame.revision,
            snapshot_token: None,
        };
        for field_id in fields {
            let key = FieldRequestKey {
                world_epoch: frame.world_epoch,
                branch_id: frame.branch_id,
                tick: frame.tick,
                revision: frame.revision,
                field_id,
            };
            let range = match grid.tile_range(field_id, 0) {
                Ok(range) => range,
                Err(error) => {
                    self.field_layers.clear_busy(field_id);
                    self.field_layers.last_error = Some(tr_fmt(
                        self.ui.language,
                        "field.bridge.range_error",
                        &[&field_id.to_string(), &error],
                    ));
                    self.field_layers.mark_requested(field_id, key);
                    continue;
                }
            };
            let request = if running {
                self.bridge.v2_query_field_overlay(
                    snapshot.clone(),
                    range,
                    FIELD_QUERY_PAGE_LIMIT,
                    None,
                )
            } else {
                self.bridge.v2_query_field_range(
                    snapshot.clone(),
                    range,
                    FIELD_QUERY_PAGE_LIMIT,
                    None,
                )
            };
            match request {
                Ok(request_id) => {
                    self.field_layers.mark_pending(request_id, field_id);
                    self.field_layers.mark_requested(field_id, key);
                }
                Err(error) => {
                    self.field_layers.mark_requested(field_id, key);
                    self.handle_field_query_error(field_id, error, now);
                }
            }
        }
    }

    fn handle_field_query_error(
        &mut self,
        field_id: u16,
        error: sim_bridge::V2BridgeError,
        now: Instant,
    ) {
        if error.is_core(SimErrorCode::Busy) && error.retryable() {
            // Keep the key even on a local queue rejection. Running reads
            // remain tick-throttled; only a paused snapshot can retry in place.
            self.field_layers.record_busy(field_id, now);
            return;
        }
        self.field_layers.clear_busy(field_id);
        let stale = error.is_core(SimErrorCode::StaleSnapshot)
            || error.is_core(SimErrorCode::StaleEpoch)
            || error.is_core(SimErrorCode::RevisionConflict);
        if !stale || self.bridge.status().state != SimState::Running {
            self.field_layers.last_error = Some(tr_fmt(
                self.ui.language,
                "field.bridge.error",
                &[&field_id.to_string(), &error.code_name(), error.detail()],
            ));
        }
    }

    pub(crate) fn handle_field_layer_reply(&mut self, reply: V2Reply, now: Instant) {
        let Some(field_id) = self.field_layers.take_pending(reply.request_id) else {
            return;
        };
        if !self.field_layers.is_selected(field_id) {
            return;
        }
        let Some(&requested) = self.field_layers.last_requested.get(&field_id) else {
            // The layer was toggled off and back on while this reply was pending.
            return;
        };
        if reply.result.is_ok() {
            self.field_layers.clear_busy(field_id);
        }
        match reply.result {
            Ok(V2BridgeResult::FieldTiles(result)) => {
                let Some(frame) = self.frames.current_frame.as_ref() else {
                    return;
                };
                let Some(config) = self.bridge.world_configuration(frame) else {
                    return;
                };
                let observed = &result.snapshot;
                if !requested.accepts_observation(observed)
                    || !FieldRequestKey::matches_frame(observed, frame)
                {
                    return;
                }
                if result.field_id != field_id || result.layer != 0 {
                    self.field_layers.last_error = Some(tr_fmt(
                        self.ui.language,
                        "field.bridge.mismatch",
                        &[
                            &field_id.to_string(),
                            &result.field_id.to_string(),
                            &result.layer.to_string(),
                        ],
                    ));
                    return;
                }
                if result.next_cursor.is_some() {
                    self.field_layers.last_error = Some(tr_fmt(
                        self.ui.language,
                        "field.bridge.incomplete",
                        &[&field_id.to_string()],
                    ));
                    return;
                }
                let grid = FieldGrid::from_geometry(&config.geometry);
                match grid.render_layer(&result) {
                    Some(layer) => {
                        let observed = FieldRequestKey {
                            tick: observed.tick,
                            revision: observed.revision,
                            ..requested
                        };
                        if self.field_layers.apply_layer(observed, layer) {
                            self.frames
                                .set_field_layers(self.field_layers.selected_layers());
                        }
                    }
                    None => {
                        self.field_layers.last_error = Some(tr_fmt(
                            self.ui.language,
                            "field.bridge.empty",
                            &[&field_id.to_string()],
                        ));
                    }
                }
            }
            Ok(_) => {
                self.field_layers.last_error = Some(tr_fmt(
                    self.ui.language,
                    "field.bridge.unexpected",
                    &[&field_id.to_string()],
                ));
            }
            Err(error) => self.handle_field_query_error(field_id, error, now),
        }
    }

    pub(crate) fn toggle_field_layer(&mut self, field_id: u16, cx: &mut Context<Self>) {
        if self.field_layers.toggle(field_id) {
            self.live_reads.refresh_fields();
            self.frames
                .set_field_layers(self.field_layers.selected_layers());
            self.record_onboarding_event(OnboardingEvent::EnvironmentExperiment);
            self.poll_requested = true;
        }
        cx.notify();
    }

    pub(crate) fn clear_field_layers(&mut self, cx: &mut Context<Self>) {
        if self.field_layers.clear() {
            self.frames.set_field_layers(Vec::new());
            self.poll_requested = true;
        }
        cx.notify();
    }

    pub(crate) fn accept_delivery(
        &mut self,
        delivery: FrameDelivery,
        was_running: bool,
        now: Instant,
    ) {
        let frame = delivery.frame;
        let gap = delivery.gap;
        if let Some(gap_event) = &gap {
            // A first-ever delivery skipping startup frames (last_frame_id == 0)
            // snaps silently; gaps relative to displayed history raise a banner.
            if !(self.frames.current_frame.is_none() && gap_event.last_frame_id == 0) {
                let lang = self.ui.language;
                self.set_gap_banner(
                    "viewport.gap_game",
                    tr_fmt(
                        lang,
                        "field.gap.frame",
                        &[
                            &gap_event.last_frame_id.to_string(),
                            &gap_event.next_available_frame_id.to_string(),
                        ],
                    ),
                    now,
                );
            }
        }
        let first_or_context_changed = self.frames.current_frame.as_ref().is_none_or(|previous| {
            previous.world_id != frame.world_id
                || previous.branch_id != frame.branch_id
                || previous.world_epoch != frame.world_epoch
        });
        let selection_context_changed = {
            let mut shared = self.shared.borrow_mut();
            let changed = shared
                .selection
                .as_ref()
                .is_some_and(|selection| !selection.reference.matches_context(&frame));
            if changed {
                // Epoch/branch/world changed: entity references do not carry over.
                shared.selection = None;
                shared.hover = None;
            }
            changed
        };
        if selection_context_changed {
            self.ui.inspector_sections.set_cell_context(false);
        }
        if self.navigation.follow_target.is_some()
            && (selection_context_changed || first_or_context_changed)
        {
            self.stop_follow_context(now);
        } else if selection_context_changed && self.ui.follow_selection {
            self.ui.follow_selection = false;
            self.navigation.follow_target = None;
            self.sync_ui_session_file();
        }
        // At a fixed tick the legend cannot distinguish two revisions. Drop
        // old layers before FramePipeline carries them into the new snapshot,
        // including when a skipped frame contained the edit.
        let revision_changed = self.frames.current_frame.as_ref().is_some_and(|previous| {
            frame
                .tick
                .checked_sub(previous.tick)
                .and_then(|ticks| previous.revision.checked_add(ticks))
                != Some(frame.revision)
        });
        if selection_context_changed || first_or_context_changed || revision_changed {
            self.field_layers.reset_context();
            self.live_reads.refresh_fields();
            self.live_reads.refresh_phenotype();
            self.phenotype_ui.reset_table();
            self.frames.set_field_layers(Vec::new());
            self.reset_cell_query_state();
            // Invalidate old cell bytes without cancelling a lab approval
            // or discarding a draft in the same world.
            if revision_changed {
                self.genome_view = GenomeViewerState::default();
            }
        }
        if selection_context_changed || first_or_context_changed {
            self.reset_genome_view();
            self.debugger_v2.reset_context();
            self.sync_trace_for_selection_change(None);
            self.live_reads = Default::default();
            self.reset_vfx_context();
        }
        let has_gap = gap.is_some();
        if has_gap {
            self.reset_vfx_active();
        }
        self.frames
            .accept(Arc::clone(&frame), has_gap, was_running && !has_gap, now);
        self.apply_phenotype_table_to_frames();
        let reduced_motion = self.ui.visual.reduced_motion;
        let configuration = self.bridge.world_configuration(&frame);
        let physical = configuration
            .as_ref()
            .and_then(|config| physical_world_bounds(&config.geometry));
        let occupied = if frame.cells.is_empty() {
            physical.unwrap_or(WORLD_BOUNDS)
        } else {
            frame_world_bounds(&frame)
        };
        // Keep a live selection bound to the current committed frame so the
        // selection ring and inspector follow the cell smoothly instead of
        // flipping between the click-time snapshot and the live frame every
        // tick (visible as "STALE SNAPSHOT" flicker and a jumping ring).
        {
            let mut shared = self.shared.borrow_mut();
            shared.ecology = Rc::new(ecology::EcologyOverlay::from_frame(&frame));
            if let Some(selection) = shared.selection.as_mut()
                && selection.reference.matches_context(frame.as_ref())
                && let Some(cell) = find_cell(frame.as_ref(), selection.reference.cell_id).copied()
            {
                let cell_id = selection.reference.cell_id;
                selection.reference = SelectionRef::from_frame(frame.as_ref(), cell_id);
                selection.cell = cell;
                selection.bond_count = cell_bond_count(frame.as_ref(), cell_id);
                selection.frame_id = frame.frame_id;
                selection.frame_state = frame.summary.state;
            }
            let (selected_cell, selected_pose) =
                shared.selection.as_ref().map_or((None, None), |selection| {
                    (
                        Some(selection.cell_id()),
                        crate::vfx_ui::GhostPose::from_frame_cell(&selection.cell),
                    )
                });
            shared.vfx.set_reduced_motion(reduced_motion);
            shared.vfx.set_selection(selected_cell, selected_pose);
            shared
                .vfx
                .set_playback(frame.summary.state != SimState::Running, frame.tick);
            shared.update_overview_bounds(occupied);
            shared.straits = configuration.as_deref().and_then(|cfg| {
                crate::world_viewport::StraitsOverlay::from_config(cfg, frame.tick)
            });
            shared
                .vfx
                .set_world_geometry(configuration.as_ref().map(|config| &config.geometry));
            shared.vfx.observe_frame(frame.as_ref());
        }
        self.refresh_minimap_density(&frame, physical.unwrap_or(occupied));
        self.apply_follow_to_frame(&frame, now);
        self.refresh_selected_genome_slot();
        self.checkpoints_sync_context();
        self.summary_history.push_back(SummarySample {
            tick: frame.tick,
            cell_count: frame.summary.cell_count,
            bond_count: frame.summary.bond_count,
            field_tile_count: frame.summary.field_tile_count,
        });
        if self.summary_history.len() > MAX_SUMMARY_HISTORY {
            self.summary_history.pop_front();
        }
        if first_or_context_changed || self.pending_fit.is_some() {
            // The introductory fit follows the actual founder positions.
            self.pending_fit = Some(occupied);
            let _ = self.apply_pending_fit();
        }
    }

    pub(crate) fn on_animation_frame(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.lab_editor_on_frame(now, cx);
        self.poll_bridge(now);
        self.show_extinction_once(cx);
        self.leaderboard_drive(cx);
        self.lineage_drive(cx);
        let status = self.bridge.status();
        self.drive_autosave(&status, now);
        let running = status.state == SimState::Running;
        self.frames.advance(now, running);

        if let Some(previous) = self.last_animation_at {
            let dt_ms = now.saturating_duration_since(previous).as_secs_f32() * 1000.0;
            if running && (0.1..1000.0).contains(&dt_ms) {
                if self.stats.frame_ema_ms <= 0.0 {
                    self.stats.frame_ema_ms = dt_ms;
                } else {
                    self.stats.frame_ema_ms += (dt_ms - self.stats.frame_ema_ms) * 0.08;
                }
                self.stats.fps = if self.stats.frame_ema_ms > 0.0 {
                    1000.0 / self.stats.frame_ema_ms
                } else {
                    0.0
                };
            }
        }
        self.last_animation_at = Some(now);
        if !running {
            self.stats.fps = 0.0;
            self.stats.frame_ema_ms = 0.0;
        }
        {
            let shared = self.shared.borrow();
            self.stats.viewport_cpu_ms = shared.last_cpu_ms;
            self.stats.breakdown_ms = shared.last_breakdown_ms;
            self.stats.timings.record(
                now,
                running && status.speed_numerator == 1 && status.speed_denominator == 1,
                shared.frame.as_deref(),
                shared.last_cpu_ms,
                shared.last_breakdown_ms,
            );
        }
        self.stats.frames += 1;
        self.poll_requested = false;
        if self.pending_cell_query.is_some()
            || self.field_layers.loading()
            || self.pending_cell_query_retry.is_some()
            || self.pending_fit.is_some()
            || self.has_pending_debug_work()
            || self.checkpoints_has_pending_work()
            || self.timeline_has_pending_work()
            || self.world_browser_has_pending_work()
            || self.ai_activity_has_pending_work()
            || self.phenotype_ui.has_pending_work()
            || self.v2_has_pending_work()
            || self.leaderboard_has_pending_work()
            || self.lineage.has_pending_work()
            || self.lineage.request_flags_any()
            || self.has_pending_world_launch()
        {
            self.poll_requested = true;
        }

        if self.stats.frames.is_multiple_of(LOG_EVERY_FRAMES) {
            self.stats.timings.flush();
            self.log_perf();
        }
        cx.notify();
    }

    /// Clears transient VFX after a frame gap/resync while keeping the
    /// timeline's event-id deduplication memory.
    pub(crate) fn reset_vfx_active(&mut self) {
        self.shared.borrow_mut().vfx.clear_active();
    }

    /// Full VFX reset on restore/fork/epoch/world context changes.
    pub(crate) fn reset_vfx_context(&mut self) {
        self.shared.borrow_mut().vfx.reset();
    }

    fn vfx_selection_snapshot(&self) -> (Option<u64>, Option<crate::vfx_ui::GhostPose>) {
        let shared = self.shared.borrow();
        shared.selection.as_ref().map_or((None, None), |selection| {
            (
                Some(selection.cell_id()),
                crate::vfx_ui::GhostPose::from_frame_cell(&selection.cell),
            )
        })
    }

    /// Drains the bridge VFX event queue into the render timeline. Reset
    /// generations and loss counts clear active effects first so effects are
    /// never stitched across a break.
    pub(crate) fn drain_vfx_events(&mut self, now: Instant) {
        let status = self.bridge.status();
        let paused = status.state != SimState::Running;
        let tick = self
            .frames
            .current_frame
            .as_ref()
            .map(|frame| frame.tick)
            .unwrap_or(status.tick);
        let reduced_motion = self.ui.visual.reduced_motion;
        let (selected_cell, selected_pose) = self.vfx_selection_snapshot();
        let batch = self.bridge.take_vfx_events();
        let mut shared = self.shared.borrow_mut();
        shared.vfx.set_reduced_motion(reduced_motion);
        shared
            .vfx
            .set_simulation_speed(status.speed_numerator, status.speed_denominator);
        shared.vfx.set_playback(paused, tick);
        shared.vfx.set_selection(selected_cell, selected_pose);
        let clock = shared.vfx.clock_at(now);
        shared.vfx.ingest_batch(batch, clock);
    }

    pub(crate) fn log_perf(&self) {
        let status = self.bridge.status();
        let shared = self.shared.borrow();
        let (visible, near, mid, far, rendered_bonds, view_alpha) = shared
            .frame
            .as_ref()
            .map(|frame| {
                (
                    frame.visible_cell_count(),
                    frame.lod_counts.near,
                    frame.lod_counts.mid,
                    frame.lod_counts.far,
                    frame.bonds.len(),
                    frame.alpha,
                )
            })
            .unwrap_or((0, 0, 0, 0, 0, self.frames.alpha));
        let zoom = shared.camera.zoom();
        let [build_ms, grid_ms, bonds_ms, cells_ms] = self.stats.breakdown_ms;
        let cells = self
            .frames
            .current_frame
            .as_ref()
            .map(|frame| frame.summary.cell_count)
            .unwrap_or(0);
        let bond_count = self
            .frames
            .current_frame
            .as_ref()
            .map(|frame| frame.summary.bond_count)
            .unwrap_or(0);
        let current_tick = self
            .frames
            .current_frame
            .as_ref()
            .map(|frame| frame.tick)
            .unwrap_or(0);
        let previous_tick = self
            .frames
            .previous_frame
            .as_ref()
            .map(|frame| frame.tick)
            .unwrap_or(current_tick);
        let paint = shared.phenotype_sprites.borrow().stats;
        eprintln!(
            "[vitagene-desktop] simbridge source=\"{}\" state={} speed={}/{} tick={} frame_id={} cells={} bonds={} visible={} lod_near/mid/far={}/{}/{} rendered_bonds={} alpha={:.2} interp_tick={}→{} zoom={:.2} fps={:.1} frame_ms={:.2} viewport_cpu_ms={:.2} minimap_ms={:.3} [build={:.2} grid={:.2} bonds={:.2} cells={:.2}] gaps={} coalesced={} stale={} delivered={} notices_errors={} phenotype_quads/images/rasters/paths={}/{}/{}/{} host_overwritten={} host_failed={}",
            status.source_label,
            status.state_label(),
            status.speed_numerator,
            status.speed_denominator,
            status.tick,
            status
                .last_frame_id
                .map(|id| format!("#{id}"))
                .unwrap_or_else(|| "—".to_string()),
            cells,
            bond_count,
            visible,
            near,
            mid,
            far,
            rendered_bonds,
            view_alpha,
            previous_tick,
            current_tick,
            zoom,
            self.stats.fps,
            self.stats.frame_ema_ms,
            self.stats.viewport_cpu_ms,
            self.navigation.last_minimap_update_ms,
            build_ms,
            grid_ms,
            bonds_ms,
            cells_ms,
            status.frame_gap_count,
            status.coalesced_frames,
            status.stale_frames,
            status.frames_delivered,
            status.command_errors,
            paint.quads,
            paint.images,
            paint.rasters,
            paint.paths,
            status.host_publication.overwritten,
            status.host_publication.failed,
        );
    }
}

#[allow(unused_imports)]
use crate::*;

impl DesktopRuntime {
    // ----------------------------------------------------------------------
    // State helpers
    // ----------------------------------------------------------------------

    pub(crate) fn local_point(&self, position: Point<Pixels>) -> Option<Vec2> {
        self.shared.borrow().window_to_local(position)
    }

    pub(crate) fn hud(&self) -> Hud {
        let lang = self.ui.language;
        let status = self.bridge.status();
        let shared = self.shared.borrow();
        let view_frame = shared.frame.as_deref();
        let (visible, near, mid, far) = view_frame
            .map(|frame| {
                (
                    frame.visible_cell_count(),
                    frame.lod_counts.near,
                    frame.lod_counts.mid,
                    frame.lod_counts.far,
                )
            })
            .unwrap_or((0, 0, 0, 0));
        let current = self.frames.current_frame.as_ref();
        let running = current.is_some_and(|frame| frame.summary.state == SimState::Running)
            || status.state == SimState::Running;
        let total_cells = current
            .map(|frame| frame.summary.cell_count as usize)
            .or_else(|| view_frame.map(|frame| frame.total_cells))
            .unwrap_or(0);
        let total_bonds = current
            .map(|frame| frame.summary.bond_count as usize)
            .unwrap_or(0);
        let selected = shared.selection.as_ref().map(|state| {
            // Selection identity is (world/epoch, branch, cell_id). The
            // reference is rebound to each accepted frame while the cell is
            // present, so the live frame is authoritative and stale/dead only
            // applies when the cell is absent or the context no longer matches.
            let current_cell = current
                .filter(|frame| state.reference.matches_context(frame))
                .and_then(|frame| find_cell(frame, state.reference.cell_id));
            let current_present = current_cell.is_some();
            let stale = current.is_none_or(|frame| !state.reference.is_same_snapshot(frame));
            let cell = current_cell.copied().unwrap_or(state.cell);
            let bond_count = if current_present {
                current
                    .map(|frame| cell_bond_count(frame, state.reference.cell_id))
                    .unwrap_or(state.bond_count)
            } else {
                state.bond_count
            };
            let view_cell = view_frame.and_then(|frame| frame.cell(state.reference.cell_id));
            let details = self
                .cell_details
                .as_ref()
                .filter(|cache| {
                    cache.details.cell_id == state.reference.cell_id
                        && cache.snapshot.world_epoch == state.reference.world_epoch
                        && cache.snapshot.branch_id == state.reference.branch_id
                })
                .map(|cache| {
                    let matches_current = current.is_some_and(|frame| {
                        cache.snapshot.world_epoch == frame.world_epoch
                            && cache.snapshot.branch_id == frame.branch_id
                            && cache.snapshot.tick == frame.tick
                            && cache.snapshot.revision == frame.revision
                    });
                    SelectedDetails {
                        snapshot: cache.snapshot.clone(),
                        details: cache.details.clone(),
                        matches_current,
                    }
                });
            let query_note = if let Some(details) = &details {
                if details.matches_current {
                    tr(lang, "getcell.note.live")
                } else if running {
                    tr_fmt(
                        lang,
                        "getcell.note.snapshot_running",
                        &[
                            &details.snapshot.tick.to_string(),
                            &details.snapshot.revision.to_string(),
                        ],
                    )
                } else {
                    tr_fmt(
                        lang,
                        "getcell.note.snapshot_periodic",
                        &[
                            &details.snapshot.tick.to_string(),
                            &details.snapshot.revision.to_string(),
                        ],
                    )
                }
            } else if running {
                tr(lang, "getcell.note.running_paused")
            } else if let Some(pending) = &self.pending_cell_query {
                tr_fmt(
                    lang,
                    "getcell.note.in_flight",
                    &[
                        &pending.attempt.to_string(),
                        &MAX_CELL_QUERY_ATTEMPTS.to_string(),
                    ],
                )
            } else if let Some(retry) = &self.pending_cell_query_retry {
                let code = self
                    .last_cell_query_error
                    .as_ref()
                    .map(|error| error.code.name())
                    .unwrap_or("retryable");
                tr_fmt(
                    lang,
                    "getcell.note.retry_scheduled",
                    &[
                        code,
                        &retry.next_attempt.to_string(),
                        &MAX_CELL_QUERY_ATTEMPTS.to_string(),
                    ],
                )
            } else if let Some(error) = &self.last_cell_query_error {
                let retry_state = if error.retryable {
                    tr(lang, "getcell.note.retry_limit")
                } else {
                    tr(lang, "getcell.note.non_retryable")
                };
                tr_fmt(
                    lang,
                    "getcell.note.error",
                    &[error.code.name(), &retry_state],
                )
            } else {
                tr(lang, "getcell.note.not_available")
            };
            let query_error = self.last_cell_query_error.as_ref().and_then(|error| {
                if running && (error.code == SimErrorCode::StaleSnapshot || error.retryable) {
                    // A running world advances between the delivered frame and
                    // the host query; never flash a transient stale-retry
                    // banner (it jitters the inspector while playing).
                    return None;
                }
                Some(if let Some(retry) = &self.pending_cell_query_retry {
                    tr_fmt(
                        lang,
                        "getcell.error.retry",
                        &[
                            error.code.name(),
                            &retry.next_attempt.to_string(),
                            &MAX_CELL_QUERY_ATTEMPTS.to_string(),
                            &retry
                                .not_before
                                .saturating_duration_since(Instant::now())
                                .as_millis()
                                .to_string(),
                            &error.detail,
                        ],
                    )
                } else if error.retryable {
                    tr_fmt(
                        lang,
                        "getcell.error.limit",
                        &[
                            error.code.name(),
                            &MAX_CELL_QUERY_ATTEMPTS.to_string(),
                            &error.detail,
                        ],
                    )
                } else {
                    tr_fmt(
                        lang,
                        "getcell.error.non_retryable",
                        &[error.code.name(), &error.detail],
                    )
                })
            });
            SelectedView {
                state: state.clone(),
                cell,
                bond_count,
                stale,
                current_present,
                current_tick: current.map(|frame| frame.tick),
                current_revision: current.map(|frame| frame.revision),
                view_tier: view_cell.map(|cell| cell.tier),
                view_visible: view_cell.is_some(),
                details,
                query_note,
                query_error,
            }
        });
        let selected_phenotype = selected.as_ref().map(|view| {
            self.selected_phenotype_block(view.cell.cell_id)
                .unwrap_or_else(PhenotypeBlockModel::unavailable)
        });
        let selected_visual = selected.as_ref().map(|view| {
            let mut input = Self::selected_visual_input(view);
            if let Some(phenotype) = selected_phenotype.as_ref() {
                input.phenotype = Some(phenotype.visual);
            }
            compute_cell_visual(self.color_mode, input)
        });
        let phenotype_table_mapped = self
            .phenotype_ui
            .table
            .as_ref()
            .map(|table| table.cells.len())
            .unwrap_or(0);
        let phenotype_table_error = self.phenotype_ui.table_error.clone();
        let field_overlay = Self::field_overlay_hud_for(
            lang,
            current.map(|frame| frame.as_ref()),
            Some(self.frames.current_snapshot.as_ref()),
        );
        let bond_overlay = Self::bond_overlay_hud_for(lang, current.map(|frame| frame.as_ref()));
        Hud {
            status,
            alpha: if self.ui.visual.reduced_motion {
                1.0
            } else {
                self.frames.alpha.clamp(0.0, 1.0)
            },
            zoom: shared.camera.zoom(),
            center: shared.camera.center(),
            view_w: shared.view_size.width,
            view_h: shared.view_size.height,
            has_frame: current.is_some(),
            visible,
            total_cells,
            total_bonds,
            near,
            mid,
            far,
            hover: shared.hover,
            selected,
            gap_banner: self.gap_banner.clone(),
            color_mode: self.color_mode,
            selected_visual,
            selected_phenotype,
            phenotype_table_mapped,
            phenotype_table_error,
            field_overlay,
            bond_overlay,
        }
    }

    /// Builds the visual input for the selected cell from committed details
    /// (only when the details match the current frame) plus frame attributes.
    pub(crate) fn selected_visual_input(view: &SelectedView) -> CellVisualInput {
        let mut input = CellVisualInput {
            energy_q16_16: Some(view.cell.energy_q16_16),
            observed_behavior: ecology::behavior(view.cell.visual_flags),
            ..CellVisualInput::default()
        };
        if let Some(details) = &view.details {
            // Genome digest and integrity come from the latest cached GetCell
            // snapshot; the live energy always comes from the current frame so
            // the color does not flicker while a refresh is in flight.
            input.genome_digest = Some(*details.details.genome.digest.as_bytes());
            input.integrity_q16_16 = Some(details.details.integrity_q16_16);
        }
        input
    }

    #[allow(dead_code)]
    pub(crate) fn selected_cell_visual(
        view: &SelectedView,
        mode: CellColorMode,
    ) -> CellVisualStyle {
        compute_cell_visual(mode, Self::selected_visual_input(view))
    }

    /// Field overlay legend/status. When the snapshot carries render field
    /// layers they are planned through `vitagene-render` (metadata validated,
    /// Absolute scale, max 2 layers). `SimFrameV1` wire v1 has no field
    /// metadata and the scheduler emits no tiles, so the v1 path reports the
    /// exact `Unavailable` reason instead of inventing pixels.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn field_overlay_hud(
        frame: Option<&SimFrameV1>,
        snapshot: Option<&WorldSnapshot>,
    ) -> FieldOverlayHud {
        Self::field_overlay_hud_for(Language::En, frame, snapshot)
    }

    pub(crate) fn field_overlay_hud_for(
        lang: Language,
        frame: Option<&SimFrameV1>,
        snapshot: Option<&WorldSnapshot>,
    ) -> FieldOverlayHud {
        if let Some(snapshot) = snapshot
            && !snapshot.field_layers.is_empty()
        {
            let plan = build_field_overlays_from_render_layers(
                &snapshot.field_layers,
                snapshot.tick,
                MAX_FIELD_OVERLAY_LAYERS,
            );
            return FieldOverlayHud {
                available: plan.has_active(),
                status: localize::field_plan_summary(lang, &plan),
                legends: plan
                    .active
                    .iter()
                    .map(|heatmap| heatmap.legend.clone())
                    .collect(),
                unavailable: plan
                    .unavailable
                    .iter()
                    .map(|unavailable| localize::field_unavailable_message(lang, unavailable))
                    .collect(),
                skipped_due_to_limit: plan.skipped_due_to_limit.len(),
                max_layers: plan.max_layers,
                source_note: tr_fmt(
                    lang,
                    "field.hud.cpu_note",
                    &[
                        &vitagene_render::MIN_FIELD_OVERLAY_LAYERS.to_string(),
                        &MAX_FIELD_OVERLAY_LAYERS.to_string(),
                        &FIELD_PALETTE_VERSION.to_string(),
                    ],
                ),
            };
        }
        let (status, source_note) = match frame {
            None => (
                tr(lang, "field.hud.unavailable.no_frame"),
                tr(lang, "field.hud.no_fabricated"),
            ),
            Some(frame) if frame.field_tiles.is_empty() => (
                tr_fmt(
                    lang,
                    "field.hud.unavailable.waiting_getfield",
                    &[&frame.field_tiles.len().to_string()],
                ),
                tr(lang, "field.hud.source_note.live"),
            ),
            Some(frame) => (
                tr_fmt(
                    lang,
                    "field.hud.unavailable.tiles_no_metadata",
                    &[&frame.field_tiles.len().to_string()],
                ),
                tr(lang, "field.hud.source_note.no_metadata"),
            ),
        };
        FieldOverlayHud {
            available: false,
            status,
            legends: Vec::new(),
            unavailable: Vec::new(),
            skipped_due_to_limit: 0,
            max_layers: MAX_FIELD_OVERLAY_LAYERS,
            source_note,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn bond_overlay_hud(frame: Option<&SimFrameV1>) -> BondOverlayHud {
        Self::bond_overlay_hud_for(Language::En, frame)
    }

    pub(crate) fn bond_overlay_hud_for(
        lang: Language,
        frame: Option<&SimFrameV1>,
    ) -> BondOverlayHud {
        BondOverlayHud {
            bond_count: frame.map(|frame| frame.bonds.len()).unwrap_or(0),
            // SimFrameV1 v1: endpoints are cell centers, no force/F_break,
            // no EMIT/RECEIVE or TRANSFER event DTOs.
            availability: bond_overlay_availability(false, None, None, false, false),
            strain_note: localize::bond_strain_note(lang),
        }
    }

    pub(crate) fn color_mode_button_id(mode: CellColorMode) -> &'static str {
        match mode {
            CellColorMode::GenomeHash => "color-mode-genome",
            CellColorMode::PhenotypeNatural => "color-mode-phenotype",
            CellColorMode::EnergyRawEmax => "color-mode-energy",
            CellColorMode::DamageVsMutation => "color-mode-damage",
            CellColorMode::ObservedBehavior => "color-mode-behavior",
        }
    }

    pub(crate) fn set_color_mode(&mut self, mode: CellColorMode, cx: &mut Context<Self>) {
        self.color_mode = mode;
        self.ui.visual.color_mode = mode;
        self.shared.borrow_mut().color_mode = mode;
        if mode == CellColorMode::PhenotypeNatural {
            self.live_reads.refresh_phenotype();
            self.phenotype_ui.table_last_key = None;
            self.poll_requested = true;
        }
        self.sync_ui_session_file();
        cx.notify();
    }
}

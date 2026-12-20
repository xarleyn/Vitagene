#[allow(unused_imports)]
use crate::*;

impl DesktopRuntime {
    // ----------------------------------------------------------------------
    // Camera / selection helpers
    // ----------------------------------------------------------------------

    pub(crate) fn fit_world_to_bounds(&mut self, cx: &mut Context<Self>) {
        let bounds = self
            .frames
            .current_frame
            .as_ref()
            .map(|frame| frame_world_bounds(frame))
            .unwrap_or(WORLD_BOUNDS);
        let fitted = self.shared.borrow_mut().fit_bounds(bounds, 0.04);
        if fitted {
            self.shared.borrow_mut().hover = None;
            cx.notify();
        }
    }

    pub(crate) fn focus_selection(&mut self, cx: &mut Context<Self>) {
        let target = {
            let shared = self.shared.borrow();
            let Some(selection) = shared.selection.as_ref() else {
                return;
            };
            let current = self
                .frames
                .current_frame
                .as_ref()
                .and_then(|frame| find_cell(frame, selection.reference.cell_id))
                .map(|cell| (cell.x_q16_16, cell.y_q16_16));
            let (x_raw, y_raw) =
                current.unwrap_or((selection.cell.x_q16_16, selection.cell.y_q16_16));
            (fixed_to_f32(x_raw), fixed_to_f32(y_raw))
        };
        {
            let mut shared = self.shared.borrow_mut();
            shared.camera.set_center(Vec2::new(target.0, target.1));
            if shared.camera.zoom() < FOCUS_MIN_ZOOM {
                shared.camera.set_zoom(FOCUS_MIN_ZOOM);
            }
            shared.camera_fitted = true;
        }
        cx.notify();
    }

    pub(crate) fn reset_zoom(&mut self, cx: &mut Context<Self>) {
        let changed = {
            let mut shared = self.shared.borrow_mut();
            let changed = shared.camera.set_zoom(1.0);
            shared.camera_fitted = true;
            changed
        };
        if changed {
            cx.notify();
        }
    }

    pub(crate) fn pan_view_pixels(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        {
            let mut shared = self.shared.borrow_mut();
            shared.camera.pan_by_screen_delta(dx, dy);
            shared.camera_fitted = true;
        }
        cx.notify();
    }

    pub(crate) fn select_cell(&mut self, cell_id: u64) {
        let Some(frame) = self.frames.current_frame.clone() else {
            return;
        };
        let Some(cell) = find_cell(&frame, cell_id).copied() else {
            return;
        };
        let mut follow_sync = false;
        if self.ui.follow_selection
            && self
                .navigation
                .follow_target
                .as_ref()
                .is_some_and(|target| target.cell_id != cell_id)
        {
            // Selecting a different cell resets follow mode.
            self.ui.follow_selection = false;
            self.navigation.follow_target = None;
            follow_sync = true;
        }
        let bond_count = cell_bond_count(&frame, cell_id);
        let reference = SelectionRef::from_frame(&frame, cell_id);
        let state = SelectionState {
            reference: reference.clone(),
            cell,
            bond_count,
            frame_id: frame.frame_id,
            frame_state: frame.summary.state,
        };
        self.reset_cell_query_state();
        self.reset_genome_view();
        self.debugger_v2.reset_vm();
        let entering = self.shared.borrow_mut().selection.replace(state).is_none();
        if entering {
            self.navigation.color_picker_open = false;
            self.ui.inspector_sections.set_cell_context(true);
            self.ui.inspector_section_focus = InspectorSection::Selection;
        }
        if self.ui.follow_selection {
            if let Some(target) = &mut self.navigation.follow_target {
                target.reference = reference;
            } else {
                // Restored preference with no prior target arms follow on the
                // next explicit selection.
                self.navigation.follow_target = Some(FollowTarget { cell_id, reference });
                follow_sync = true;
            }
        }
        if follow_sync {
            self.sync_ui_session_file();
        }
        // Selection changes snap visual interpolation to the committed frame.
        self.snap_interpolation();
        self.maybe_query_cell_details(Instant::now());
        self.maybe_query_cell_vm();
        self.sync_trace_for_selection_change(Some(cell_id));
    }

    pub(crate) fn clear_selection_inner(&mut self, cx: &mut Context<Self>) {
        let had_follow = self.navigation.follow_target.take().is_some();
        let follow_pref = self.ui.follow_selection;
        if follow_pref {
            self.ui.follow_selection = false;
        }
        let had_selection = {
            let mut shared = self.shared.borrow_mut();
            let had = shared.selection.take().is_some();
            shared.hover = None;
            had
        };
        if had_follow || follow_pref {
            self.sync_ui_session_file();
        }
        self.reset_cell_query_state();
        self.reset_genome_view();
        self.debugger_v2.reset_vm();
        self.sync_trace_for_selection_change(None);
        if had_selection {
            self.ui.inspector_sections.set_cell_context(false);
            if !self
                .visible_inspector_sections()
                .contains(&self.ui.inspector_section_focus)
            {
                self.ui.inspector_section_focus = InspectorSection::Camera;
            }
            self.snap_interpolation();
            cx.notify();
        }
    }
}

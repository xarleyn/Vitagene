//! Phenotype table / selected-phenotype query wiring (VIT-84).

#[allow(unused_imports)]
use crate::*;

use crate::phenotype_view::{PHENOTYPE_TABLE_REFRESH_TICKS, PhenotypeTableIndex};
use vitagene_protocol::sim_v2_queries::PhenotypeTableV1;

impl DesktopRuntime {
    /// Interpolation uses only the previous pose and energy. Keep that
    /// snapshot immutable, even when a late table updates the current one.
    pub(crate) fn apply_phenotype_table_to_frames(&mut self) {
        let Some(frame) = self.frames.current_frame.as_ref() else {
            return;
        };
        let Some(table) = self.phenotype_ui.table.as_mut() else {
            return;
        };
        if !table.matches_context(frame) {
            return;
        }
        table.apply_to_snapshot(Arc::make_mut(&mut self.frames.current_snapshot));
    }

    /// Issues a throttled `GetPhenotypeTable` query while natural phenotype
    /// colour mode is active. Other colour modes are untouched (no phenotype
    /// query traffic, existing rendering path unchanged).
    pub(crate) fn maybe_query_phenotype_table(&mut self) {
        if self.color_mode != CellColorMode::PhenotypeNatural {
            return;
        }
        if self.phenotype_ui.table_request.is_some() {
            return;
        }
        let Some(frame) = self.frames.current_frame.clone() else {
            return;
        };
        let status = self.bridge.status();
        if status.pending_any() || matches!(status.state, SimState::Restoring) {
            return;
        }
        if self
            .phenotype_ui
            .table
            .as_ref()
            .is_some_and(|table| table.matches_snapshot(&frame))
        {
            return;
        }
        let running = status.state == SimState::Running;
        let key = (
            frame.world_epoch,
            frame.branch_id,
            frame.tick,
            frame.revision,
        );
        if self.phenotype_ui.table_last_key == Some(key) {
            return;
        }
        let missing_cells = self.phenotype_ui.table.as_ref().is_some_and(|table| {
            table.matches_context(&frame)
                && frame
                    .cells
                    .iter()
                    .any(|cell| !table.cells.contains_key(&cell.cell_id))
        });
        if running
            && !missing_cells
            && let Some((epoch, branch, tick, _)) = self.phenotype_ui.table_last_key
            && epoch == frame.world_epoch
            && branch == frame.branch_id
            && frame.tick >= tick
            && frame.tick < tick.saturating_add(PHENOTYPE_TABLE_REFRESH_TICKS)
        {
            return;
        }
        let snapshot = SnapshotRefV1 {
            world_epoch: frame.world_epoch,
            branch_id: frame.branch_id,
            tick: frame.tick,
            revision: frame.revision,
            snapshot_token: None,
        };
        match self.bridge.v2_query_phenotype_table(snapshot) {
            Ok(request_id) => {
                self.phenotype_ui.table_request = Some(request_id);
                self.phenotype_ui.table_last_key = Some(key);
                self.phenotype_ui.table_error = None;
            }
            Err(error) => {
                if !running {
                    self.phenotype_ui.table_last_key = Some(key);
                    self.phenotype_ui.table_error =
                        Some(format!("{}: {}", error.code_name(), error.detail()));
                }
            }
        }
    }

    pub(crate) fn handle_phenotype_table_reply(&mut self, reply: V2Reply) {
        let Some(request_id) = self.phenotype_ui.table_request else {
            return;
        };
        if reply.request_id != request_id {
            return;
        }
        self.phenotype_ui.table_request = None;
        match reply.result {
            Ok(V2BridgeResult::PhenotypeTable(table)) => {
                let table: PhenotypeTableV1 = *table;
                if let Err(error) = table.validate() {
                    self.phenotype_ui.table_error = Some(error.to_string());
                    return;
                }
                let index = PhenotypeTableIndex::from_table(&table);
                if let Some(frame) = self.frames.current_frame.as_ref()
                    && !index.matches_context(frame)
                {
                    // Context moved between request and reply; drop silently
                    // and let the next frame request the current snapshot.
                    self.phenotype_ui.table_last_key = None;
                    return;
                }
                self.phenotype_ui.table = Some(index);
                self.phenotype_ui.table_error = None;
                self.apply_phenotype_table_to_frames();
            }
            Ok(_) => {
                self.phenotype_ui.table_error =
                    Some(tr(self.ui.language, "phenotype.err.table_unexpected"));
            }
            Err(error) => {
                let transient = error.is_core(SimErrorCode::StaleSnapshot)
                    || error.is_core(SimErrorCode::StaleEpoch)
                    || error.is_core(SimErrorCode::RevisionConflict)
                    || error.is_core(SimErrorCode::Busy);
                if transient {
                    // Running worlds advance between the delivered frame and
                    // query handling, so StaleSnapshot is expected; clear the
                    // throttle key immediately and retry on the next frame.
                    self.phenotype_ui.table_last_key = None;
                } else {
                    self.phenotype_ui.table_error =
                        Some(format!("{}: {}", error.code_name(), error.detail()));
                }
            }
        }
    }

    /// Requests `GetPhenotype` for the selected cell when committed `GetCell`
    /// details arrive.
    pub(crate) fn request_selected_phenotype(&mut self, snapshot: SnapshotRefV1, cell_id: u64) {
        if self.phenotype_ui.selected_cell == Some(cell_id)
            && (self.phenotype_ui.selected_request.is_some()
                || self.phenotype_ui.selected.is_some())
        {
            return;
        }
        self.phenotype_ui.selected_cell = Some(cell_id);
        self.phenotype_ui.selected = None;
        self.phenotype_ui.selected_error = None;
        match self.bridge.v2_query_cell_phenotype(snapshot, cell_id) {
            Ok(request_id) => {
                self.phenotype_ui.selected_request = Some(request_id);
                self.poll_requested = true;
            }
            Err(error) => {
                self.phenotype_ui.selected_error =
                    Some(format!("{}: {}", error.code_name(), error.detail()));
            }
        }
    }

    pub(crate) fn handle_selected_phenotype_reply(&mut self, reply: V2Reply) {
        let Some(request_id) = self.phenotype_ui.selected_request else {
            return;
        };
        if reply.request_id != request_id {
            return;
        }
        self.phenotype_ui.selected_request = None;
        let expected_cell = self.phenotype_ui.selected_cell;
        match reply.result {
            Ok(V2BridgeResult::Phenotype(result)) => {
                if result.cell_id.is_some() && result.cell_id != expected_cell {
                    self.phenotype_ui.selected_error =
                        Some(tr(self.ui.language, "phenotype.err.cell_mismatch"));
                    return;
                }
                self.phenotype_ui.selected = Some(*result);
                self.phenotype_ui.selected_error = None;
            }
            Ok(_) => {
                self.phenotype_ui.selected_error =
                    Some(tr(self.ui.language, "phenotype.err.selected_unexpected"));
            }
            Err(error) => {
                let transient = error.is_core(SimErrorCode::StaleSnapshot)
                    || error.is_core(SimErrorCode::StaleEpoch)
                    || error.is_core(SimErrorCode::RevisionConflict)
                    || error.is_core(SimErrorCode::Busy);
                if !transient {
                    self.phenotype_ui.selected_error =
                        Some(format!("{}: {}", error.code_name(), error.detail()));
                }
            }
        }
    }

    /// Current phenotype block model for the selected cell, derived from the
    /// VIT-83 `GetPhenotype` DTO when available and from locally decoded VGEN
    /// bytes for pigments/cassette hex. Returns `None` when no selected cell
    /// or genome data exists yet.
    pub(crate) fn selected_phenotype_block(&self, cell_id: u64) -> Option<PhenotypeBlockModel> {
        if let Some(result) = self
            .phenotype_ui
            .selected
            .as_ref()
            .filter(|result| result.cell_id == Some(cell_id))
        {
            return Some(PhenotypeBlockModel::from_dto(
                result,
                self.genome_view.raw_bytes.as_deref(),
            ));
        }
        if let Some(bytes) = self.genome_view.raw_bytes.as_deref()
            && let Some(model) = PhenotypeBlockModel::from_genome_bytes(bytes)
        {
            return Some(model);
        }
        if self.phenotype_ui.selected_cell == Some(cell_id)
            && self.phenotype_ui.selected_request.is_some()
        {
            return Some(PhenotypeBlockModel::unavailable());
        }
        None
    }
}

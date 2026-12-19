#[allow(unused_imports)]
use super::*;

impl WorldBrowserState {
    pub fn select_relative_branch(&mut self, delta: i32) -> Option<BranchId> {
        let view = self.branches_view.as_ref()?;
        if view.branches.is_empty() {
            return None;
        }
        let current = self
            .selected_branch
            .and_then(|selected| {
                view.branches
                    .iter()
                    .position(|branch| branch.branch_id == selected)
            })
            .unwrap_or(0) as i32;
        let len = view.branches.len() as i32;
        let next = (current + delta).rem_euclid(len) as usize;
        let branch_id = view.branches[next].branch_id;
        self.selected_branch = Some(branch_id);
        self.branch_filter = Some(branch_id);
        Some(branch_id)
    }

    pub fn select_all_branches(&mut self) {
        self.branch_filter = None;
    }

    pub fn select_relative_catalog_checkpoint(&mut self, delta: i32) -> Option<CheckpointId> {
        let snapshot = self.catalog_snapshot.as_ref()?;
        let filter = self.branch_filter;
        let ids: Vec<CheckpointId> = catalog_checkpoint_ids(snapshot, filter);
        if ids.is_empty() {
            return None;
        }
        let current = self
            .selected_checkpoint
            .and_then(|selected| ids.iter().position(|id| *id == selected))
            .unwrap_or(0) as i32;
        let len = ids.len() as i32;
        let next = (current + delta).rem_euclid(len) as usize;
        let id = ids[next];
        self.selected_checkpoint = Some(id);
        Some(id)
    }

    pub fn select_relative_node(&mut self, delta: i32) -> Option<u64> {
        let layout = self.lineage_layout();
        if layout.nodes.is_empty() {
            return None;
        }
        let ids: Vec<u64> = layout.nodes.iter().map(|node| node.lineage_id).collect();
        let current = self
            .selected_node
            .and_then(|selected| ids.iter().position(|id| *id == selected))
            .unwrap_or(0) as i32;
        let len = ids.len() as i32;
        let next = (current + delta).rem_euclid(len) as usize;
        let id = ids[next];
        self.selected_node = Some(id);
        self.organism_view = None;
        self.organism_anchor = None;
        self.organism_state = WbLoadState::Idle;
        self.organism_error = None;
        Some(id)
    }

    pub fn select_relative_cluster(&mut self, delta: i32) -> Option<u64> {
        let species = self.species_heuristic(Language::En);
        if species.clusters.is_empty() {
            return None;
        }
        let ids: Vec<u64> = species
            .clusters
            .iter()
            .map(|cluster| cluster.cluster_id)
            .collect();
        let current = self
            .selected_cluster_id
            .and_then(|selected| ids.iter().position(|id| *id == selected))
            .unwrap_or(0) as i32;
        let len = ids.len() as i32;
        let next = (current + delta).rem_euclid(len) as usize;
        let id = ids[next];
        self.selected_cluster_id = Some(id);
        Some(id)
    }

    pub fn lineage_layout(&self) -> LineageLayout {
        build_lineage_layout(
            &self.lineage_nodes,
            &self.lineage_events,
            self.selected_node,
            Language::En,
        )
    }

    /// Cell anchor for the selected lineage node from returned typed events.
    pub fn selected_node_cell(&self) -> Option<(u64, u64)> {
        let node_id = self.selected_node?;
        lineage_cells_for_node(node_id, &self.lineage_events)
            .first()
            .map(|cell_id| (node_id, *cell_id))
    }

    pub fn cycle_collision_policy(&mut self, forward: bool) {
        use vitagene_persistence::ImportCollisionPolicy::*;
        let all = [FailOnConflict, SkipIdentical];
        let index = all
            .iter()
            .position(|policy| *policy == self.import_collision_policy)
            .unwrap_or(0);
        let next = if forward {
            (index + 1) % all.len()
        } else {
            (index + all.len() - 1) % all.len()
        };
        self.import_collision_policy = all[next];
    }

    pub fn cycle_head_policy(&mut self, forward: bool) {
        use vitagene_persistence::ImportHeadPolicy::*;
        let all = [NeverOverwrite, FillEmpty, ReplaceHead];
        let index = all
            .iter()
            .position(|policy| *policy == self.import_head_policy)
            .unwrap_or(0);
        let next = if forward {
            (index + 1) % all.len()
        } else {
            (index + all.len() - 1) % all.len()
        };
        self.import_head_policy = all[next];
    }

    pub fn import_path_push(&mut self, ch: char) {
        if self.import_path.chars().count() < 512 {
            self.import_path.push(ch);
        }
    }

    pub fn import_path_backspace(&mut self) {
        self.import_path.pop();
    }

    pub fn export_path_push(&mut self, ch: char) {
        if self.export_path.chars().count() < 512 {
            self.export_path.push(ch);
        }
    }

    pub fn export_path_backspace(&mut self) {
        self.export_path.pop();
    }

    // ------------------------------------------------------------------
    // View-model builders (pure, deterministic)
    // ------------------------------------------------------------------

    pub fn branch_rows(&self, lang: Language) -> Vec<BranchRowView> {
        let Some(view) = &self.branches_view else {
            return Vec::new();
        };
        build_branch_rows(view, self.selected_branch, lang)
    }

    pub fn catalog_checkpoint_rows(&self, lang: Language) -> Vec<CheckpointCatalogRowView> {
        let Some(snapshot) = &self.catalog_snapshot else {
            return Vec::new();
        };
        build_catalog_checkpoint_rows(snapshot, self.branch_filter, self.selected_checkpoint, lang)
    }

    pub fn branch_protocol_checkpoint_rows(
        &self,
        lang: Language,
    ) -> Vec<ProtocolCheckpointRowView> {
        let Some(view) = &self.branches_view else {
            return Vec::new();
        };
        build_protocol_checkpoint_rows(
            &self.branch_checkpoints,
            view,
            self.selected_checkpoint,
            lang,
        )
    }

    pub fn checkpoint_detail_view(&self, lang: Language) -> CheckpointDetailView {
        build_checkpoint_detail_view(
            self.catalog_snapshot.as_ref(),
            self.selected_checkpoint,
            self.checkpoint_detail.as_ref(),
            self.checkpoint_detail_state,
            self.branches_view.as_ref().map(|view| &view.world),
            &self.branch_rows(lang),
            lang,
        )
    }

    pub fn usage_view(&self, lang: Language) -> UsageView {
        build_usage_view(self.catalog_snapshot.as_ref(), self.catalog_state, lang)
    }

    pub fn verify_view(&self, lang: Language) -> VerifyView {
        build_verify_view(self.verify_report.as_ref(), self.verify_state, lang)
    }

    pub fn lineage_gaps(&self, lang: Language) -> Vec<String> {
        lineage_gap_notices(
            self.lineage_next_cursor.is_some(),
            self.lineage_snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.tick < self.active_tick),
            lang,
        )
    }

    pub fn node_detail_view(&self, lang: Language) -> LineageNodeDetailView {
        build_lineage_node_detail_view(
            self.selected_node,
            &self.lineage_nodes,
            &self.lineage_events,
            self.organism_view.as_ref(),
            self.organism_anchor,
            self.organism_state,
            self.organism_error.as_ref(),
            lang,
        )
    }

    pub fn species_heuristic(&self, lang: Language) -> SpeciesHeuristicView {
        build_species_heuristic(
            &self.lineage_nodes,
            &self.lineage_events,
            self.lineage_snapshot.as_ref(),
            self.active_tick,
            self.analytics_view.as_ref(),
            self.selected_cluster_id,
            lang,
        )
    }

    pub fn extinct_archive(&self, lang: Language) -> ExtinctArchiveView {
        build_extinct_archive(&self.lineage_nodes, &self.lineage_events, lang)
    }

    pub fn import_preview_view(&self, lang: Language) -> TransferPreviewView {
        build_import_preview_view(
            self.import_preview.as_ref(),
            self.import_preview_state,
            self.import_preview_error.as_ref(),
            lang,
        )
    }

    pub fn export_preview_view(&self, lang: Language) -> TransferPreviewView {
        build_export_preview_view(
            self.export_preview.as_ref(),
            self.export_preview_state,
            self.export_preview_error.as_ref(),
            lang,
        )
    }
}

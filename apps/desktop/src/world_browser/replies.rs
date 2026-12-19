#[allow(unused_imports)]
use super::*;

impl WorldBrowserState {
    pub fn mark_request(&mut self, kind: WbQueryKind, request_id: u128) {
        self.waiting_for_snapshot = false;
        if matches!(
            kind,
            WbQueryKind::CheckpointList
                | WbQueryKind::CheckpointListMore
                | WbQueryKind::CheckpointDetail
        ) {
            self.pending_v1.push((request_id, kind));
        } else {
            self.pending_v2.push((request_id, kind));
        }
        match kind {
            WbQueryKind::Branches => {
                self.branches_request = Some(request_id);
                self.branches_state = WbLoadState::Loading;
                self.branches_error = None;
            }
            WbQueryKind::Lineage => {
                self.lineage_request = Some(request_id);
                self.lineage_state = WbLoadState::Loading;
                self.lineage_error = None;
                self.lineage_nodes.clear();
                self.lineage_events.clear();
                self.lineage_snapshot = None;
                self.lineage_next_cursor = None;
                self.lineage_loaded = false;
                self.lineage_loading_more = false;
                self.selected_node = None;
                self.organism_view = None;
                self.organism_anchor = None;
                self.organism_state = WbLoadState::Idle;
                self.organism_error = None;
                self.organism_request = None;
            }
            WbQueryKind::LineageMore => {
                self.lineage_request = Some(request_id);
                self.lineage_loading_more = true;
                self.lineage_error = None;
            }
            WbQueryKind::Organism => {
                self.organism_request = Some(request_id);
                self.organism_state = WbLoadState::Loading;
                self.organism_error = None;
            }
            WbQueryKind::Analytics => {
                self.analytics_request = Some(request_id);
                self.analytics_state = WbLoadState::Loading;
                self.analytics_error = None;
            }
            WbQueryKind::CatalogSnapshot => {
                self.catalog_request = Some(request_id);
                self.catalog_state = WbLoadState::Loading;
                self.catalog_error = None;
            }
            WbQueryKind::VerifyQuick | WbQueryKind::VerifyFull => {
                self.verify_request = Some(request_id);
                self.verify_state = WbLoadState::Loading;
                self.verify_error = None;
                self.verify_report = None;
            }
            WbQueryKind::VgsImportPreview => {
                self.import_preview_request = Some(request_id);
                self.import_preview_state = WbLoadState::Loading;
                self.import_preview_error = None;
            }
            WbQueryKind::VgsExportPreview => {
                self.export_preview_request = Some(request_id);
                self.export_preview_state = WbLoadState::Loading;
                self.export_preview_error = None;
            }
            WbQueryKind::CheckpointList => {
                self.branch_checkpoints_request = Some(request_id);
                self.branch_checkpoints_state = WbLoadState::Loading;
                self.branch_checkpoints_error = None;
                self.branch_checkpoints.clear();
                self.branch_checkpoints_next_cursor = None;
                self.branch_checkpoints_loaded = false;
                self.branch_checkpoints_loading_more = false;
            }
            WbQueryKind::CheckpointListMore => {
                self.branch_checkpoints_request = Some(request_id);
                self.branch_checkpoints_loading_more = true;
                self.branch_checkpoints_error = None;
            }
            WbQueryKind::CheckpointDetail => {
                self.checkpoint_detail_request = Some(request_id);
                self.checkpoint_detail_state = WbLoadState::Loading;
                self.checkpoint_detail_error = None;
            }
        }
    }

    pub(super) fn apply_send_error(&mut self, kind: WbQueryKind, error: V2BridgeError) {
        let state = error_state(&error);
        match kind {
            WbQueryKind::Branches => {
                self.branches_request = None;
                self.branches_error = Some(error);
                self.branches_state = state;
            }
            WbQueryKind::Lineage => {
                self.lineage_request = None;
                self.lineage_error = Some(error);
                self.lineage_state = state;
            }
            WbQueryKind::LineageMore => {
                self.lineage_request = None;
                self.lineage_loading_more = false;
                self.lineage_error = Some(error);
                if self.lineage_nodes.is_empty() {
                    self.lineage_state = state;
                }
            }
            WbQueryKind::Organism => {
                self.organism_request = None;
                self.organism_error = Some(error);
                self.organism_state = state;
            }
            WbQueryKind::Analytics => {
                self.analytics_request = None;
                self.analytics_error = Some(error);
                self.analytics_state = state;
            }
            WbQueryKind::CatalogSnapshot => {
                self.catalog_request = None;
                self.catalog_error = Some(error);
                self.catalog_state = state;
            }
            WbQueryKind::VerifyQuick | WbQueryKind::VerifyFull => {
                self.verify_request = None;
                self.verify_error = Some(error);
                self.verify_state = state;
            }
            WbQueryKind::VgsImportPreview => {
                self.import_preview_request = None;
                self.import_preview_error = Some(error);
                self.import_preview_state = state;
            }
            WbQueryKind::VgsExportPreview => {
                self.export_preview_request = None;
                self.export_preview_error = Some(error);
                self.export_preview_state = state;
            }
            WbQueryKind::CheckpointList => {
                self.branch_checkpoints_request = None;
                self.branch_checkpoints_error = Some(error);
                self.branch_checkpoints_state = state;
            }
            WbQueryKind::CheckpointListMore => {
                self.branch_checkpoints_request = None;
                self.branch_checkpoints_loading_more = false;
                self.branch_checkpoints_error = Some(error);
                if self.branch_checkpoints.is_empty() {
                    self.branch_checkpoints_state = state;
                }
            }
            WbQueryKind::CheckpointDetail => {
                self.checkpoint_detail_request = None;
                self.checkpoint_detail_error = Some(error);
                self.checkpoint_detail_state = state;
            }
        }
    }

    pub fn on_send_error(&mut self, kind: WbQueryKind, error: V2BridgeError) {
        self.apply_send_error(kind, error);
    }

    /// Feeds one correlated v2 reply (v2 query or repository diagnostics).
    pub fn on_v2_reply(
        &mut self,
        request_id: u128,
        result: Result<V2BridgeResult, V2BridgeError>,
    ) -> bool {
        let Some(kind) = self.take_pending_v2(request_id) else {
            return false;
        };
        let append = matches!(kind, WbQueryKind::LineageMore);
        match kind {
            WbQueryKind::Branches => {
                self.branches_request = None;
                match result {
                    Ok(V2BridgeResult::Branches(view)) => match view.validate() {
                        Ok(()) => {
                            let view = *view;
                            let empty = view.branches.is_empty();
                            self.world_metadata = Some(view.world.clone());
                            if self.selected_branch.is_none() {
                                self.selected_branch = Some(view.current_branch_id);
                                self.branch_filter = Some(view.current_branch_id);
                            }
                            if self.selected_branch.is_some_and(|branch| {
                                !view.branches.iter().any(|b| b.branch_id == branch)
                            }) {
                                self.selected_branch = Some(view.current_branch_id);
                                self.branch_filter = Some(view.current_branch_id);
                            }
                            self.branches_view = Some(view);
                            self.branches_error = None;
                            self.branches_state = if empty {
                                WbLoadState::Empty
                            } else {
                                WbLoadState::Loaded
                            };
                        }
                        Err(error) => {
                            self.branches_view = None;
                            self.branches_error = Some(unexpected_query(&format!(
                                "invalid BranchesViewV1: {error}"
                            )));
                            self.branches_state = WbLoadState::Error;
                        }
                    },
                    Ok(other) => {
                        self.branches_view = None;
                        self.branches_error = Some(unexpected_query(&format!(
                            "GetBranches returned an unexpected bridge payload: {}",
                            v2_result_name(&other)
                        )));
                        self.branches_state = WbLoadState::Error;
                    }
                    Err(error) => {
                        self.branches_view = None;
                        self.branches_state = error_state(&error);
                        self.branches_error = Some(error);
                    }
                }
            }
            WbQueryKind::Lineage | WbQueryKind::LineageMore => {
                self.lineage_request = None;
                self.lineage_loading_more = false;
                match result {
                    Ok(V2BridgeResult::Lineage(view)) => match view.validate() {
                        Ok(()) => {
                            let view = *view;
                            if append {
                                for node in view.nodes {
                                    if !self
                                        .lineage_nodes
                                        .iter()
                                        .any(|existing| existing.lineage_id == node.lineage_id)
                                    {
                                        self.lineage_nodes.push(node);
                                    }
                                }
                                let last_key = self
                                    .lineage_events
                                    .iter()
                                    .map(|event| (event.tick, event.sequence))
                                    .max();
                                for event in view.events {
                                    let key = (event.tick, event.sequence);
                                    if last_key.is_none_or(|last| key > last)
                                        && !self.lineage_events.iter().any(|existing| {
                                            (existing.tick, existing.sequence) == key
                                        })
                                    {
                                        self.lineage_events.push(event);
                                    }
                                }
                                self.lineage_nodes.sort_by_key(|node| node.lineage_id);
                                self.lineage_events
                                    .sort_by_key(|event| (event.tick, event.sequence));
                            } else {
                                self.lineage_nodes = view.nodes;
                                self.lineage_events = view.events;
                            }
                            self.lineage_snapshot = Some(view.snapshot);
                            self.lineage_next_cursor = view.next_cursor;
                            self.lineage_loaded = true;
                            self.lineage_error = None;
                            self.lineage_state = if self.lineage_nodes.is_empty()
                                && self.lineage_events.is_empty()
                            {
                                WbLoadState::Empty
                            } else {
                                WbLoadState::Loaded
                            };
                            if self.selected_node.is_none() {
                                self.selected_node =
                                    self.lineage_nodes.first().map(|node| node.lineage_id);
                            }
                        }
                        Err(error) => {
                            self.lineage_error =
                                Some(unexpected_query(&format!("invalid LineageViewV1: {error}")));
                            if self.lineage_nodes.is_empty() {
                                self.lineage_state = WbLoadState::Error;
                            }
                        }
                    },
                    Ok(other) => {
                        self.lineage_error = Some(unexpected_query(&format!(
                            "GetLineage returned an unexpected bridge payload: {}",
                            v2_result_name(&other)
                        )));
                        if self.lineage_nodes.is_empty() {
                            self.lineage_state = WbLoadState::Error;
                        }
                    }
                    Err(error) => {
                        self.lineage_error = Some(error.clone());
                        if self.lineage_nodes.is_empty() {
                            self.lineage_state = error_state(&error);
                        }
                    }
                }
            }
            WbQueryKind::Organism => {
                self.organism_request = None;
                match result {
                    Ok(V2BridgeResult::Organism(view)) => match view.validate() {
                        Ok(()) => {
                            self.organism_view = Some(*view);
                            self.organism_error = None;
                            self.organism_state = WbLoadState::Loaded;
                        }
                        Err(error) => {
                            self.organism_view = None;
                            self.organism_error = Some(unexpected_query(&format!(
                                "invalid OrganismViewV1: {error}"
                            )));
                            self.organism_state = WbLoadState::Error;
                        }
                    },
                    Ok(other) => {
                        self.organism_view = None;
                        self.organism_error = Some(unexpected_query(&format!(
                            "GetOrganism returned an unexpected bridge payload: {}",
                            v2_result_name(&other)
                        )));
                        self.organism_state = WbLoadState::Error;
                    }
                    Err(error) => {
                        self.organism_view = None;
                        self.organism_state = error_state(&error);
                        self.organism_error = Some(error);
                    }
                }
            }
            WbQueryKind::Analytics => {
                self.analytics_request = None;
                match result {
                    Ok(V2BridgeResult::Analytics(view)) => match view.validate() {
                        Ok(()) => {
                            let empty = view.samples.is_empty();
                            self.analytics_view = Some(*view);
                            self.analytics_error = None;
                            self.analytics_state = if empty {
                                WbLoadState::Empty
                            } else {
                                WbLoadState::Loaded
                            };
                        }
                        Err(error) => {
                            self.analytics_view = None;
                            self.analytics_error = Some(unexpected_query(&format!(
                                "invalid AnalyticsViewV1: {error}"
                            )));
                            self.analytics_state = WbLoadState::Error;
                        }
                    },
                    Ok(other) => {
                        self.analytics_view = None;
                        self.analytics_error = Some(unexpected_query(&format!(
                            "GetAnalytics returned an unexpected bridge payload: {}",
                            v2_result_name(&other)
                        )));
                        self.analytics_state = WbLoadState::Error;
                    }
                    Err(error) => {
                        self.analytics_view = None;
                        self.analytics_state = error_state(&error);
                        self.analytics_error = Some(error);
                    }
                }
            }
            WbQueryKind::CatalogSnapshot => {
                self.catalog_request = None;
                match result {
                    Ok(V2BridgeResult::WorldCatalog(snapshot)) => {
                        self.catalog_snapshot = Some(*snapshot);
                        self.catalog_error = None;
                        self.catalog_state = WbLoadState::Loaded;
                    }
                    Ok(other) => {
                        self.catalog_snapshot = None;
                        self.catalog_error = Some(unexpected_query(&format!(
                            "catalog snapshot returned an unexpected bridge payload: {}",
                            v2_result_name(&other)
                        )));
                        self.catalog_state = WbLoadState::Error;
                    }
                    Err(error) => {
                        self.catalog_snapshot = None;
                        self.catalog_state = error_state(&error);
                        self.catalog_error = Some(error);
                    }
                }
            }
            WbQueryKind::VerifyQuick | WbQueryKind::VerifyFull => {
                self.verify_request = None;
                match result {
                    Ok(V2BridgeResult::WorldVerify(report)) => {
                        self.verify_report = Some(*report);
                        self.verify_error = None;
                        self.verify_state = WbLoadState::Loaded;
                    }
                    Ok(other) => {
                        self.verify_report = None;
                        self.verify_error = Some(unexpected_query(&format!(
                            "verify returned an unexpected bridge payload: {}",
                            v2_result_name(&other)
                        )));
                        self.verify_state = WbLoadState::Error;
                    }
                    Err(error) => {
                        self.verify_report = None;
                        self.verify_state = error_state(&error);
                        self.verify_error = Some(error);
                    }
                }
            }
            WbQueryKind::VgsImportPreview => {
                self.import_preview_request = None;
                match result {
                    Ok(V2BridgeResult::VgsImportPreview(preview)) => {
                        self.import_preview = Some(*preview);
                        self.import_preview_error = None;
                        self.import_preview_state = WbLoadState::Loaded;
                    }
                    Ok(other) => {
                        self.import_preview = None;
                        self.import_preview_error = Some(unexpected_query(&format!(
                            "VGS import preview returned an unexpected bridge payload: {}",
                            v2_result_name(&other)
                        )));
                        self.import_preview_state = WbLoadState::Error;
                    }
                    Err(error) => {
                        self.import_preview = None;
                        self.import_preview_state = error_state(&error);
                        self.import_preview_error = Some(error);
                    }
                }
            }
            WbQueryKind::VgsExportPreview => {
                self.export_preview_request = None;
                match result {
                    Ok(V2BridgeResult::VgsExportPreview(preview)) => {
                        self.export_preview = Some(*preview);
                        self.export_preview_error = None;
                        self.export_preview_state = WbLoadState::Loaded;
                    }
                    Ok(other) => {
                        self.export_preview = None;
                        self.export_preview_error = Some(unexpected_query(&format!(
                            "VGS export preview returned an unexpected bridge payload: {}",
                            v2_result_name(&other)
                        )));
                        self.export_preview_state = WbLoadState::Error;
                    }
                    Err(error) => {
                        self.export_preview = None;
                        self.export_preview_state = error_state(&error);
                        self.export_preview_error = Some(error);
                    }
                }
            }
            _ => {}
        }
        true
    }

    /// Feeds one correlated v1 query reply (`GetCheckpoints`/`GetCheckpoint`).
    pub fn on_query_reply(
        &mut self,
        request_id: u128,
        result: Result<vitagene_protocol::sim::SimReplyResultV1, SimErrorV1>,
    ) -> bool {
        let Some(kind) = self.take_pending_v1(request_id) else {
            return false;
        };
        let mapped: Result<_, V2BridgeError> = result.map_err(V2BridgeError::Sim);
        match kind {
            WbQueryKind::CheckpointList | WbQueryKind::CheckpointListMore => {
                let append = matches!(kind, WbQueryKind::CheckpointListMore);
                self.branch_checkpoints_request = None;
                self.branch_checkpoints_loading_more = false;
                match mapped {
                    Ok(vitagene_protocol::sim::SimReplyResultV1::Checkpoints(list)) => {
                        match list.validate() {
                            Ok(()) => {
                                if append {
                                    for checkpoint in list.checkpoints {
                                        if !self.branch_checkpoints.iter().any(|existing| {
                                            existing.checkpoint_id == checkpoint.checkpoint_id
                                        }) {
                                            self.branch_checkpoints.push(checkpoint);
                                        }
                                    }
                                    self.branch_checkpoints.sort_by_key(|checkpoint| {
                                        (checkpoint.tick, checkpoint.checkpoint_id)
                                    });
                                } else {
                                    self.branch_checkpoints = list.checkpoints;
                                }
                                self.branch_checkpoints_next_cursor = list.next_cursor;
                                self.branch_checkpoints_loaded = true;
                                self.branch_checkpoints_error = None;
                                self.branch_checkpoints_state =
                                    if self.branch_checkpoints.is_empty() {
                                        WbLoadState::Empty
                                    } else {
                                        WbLoadState::Loaded
                                    };
                            }
                            Err(error) => {
                                self.branch_checkpoints_error = Some(unexpected_query(&format!(
                                    "invalid CheckpointListV1: {error}"
                                )));
                                if self.branch_checkpoints.is_empty() {
                                    self.branch_checkpoints_state = WbLoadState::Error;
                                }
                            }
                        }
                    }
                    Ok(_) => {
                        self.branch_checkpoints_error = Some(unexpected_query(
                            "GetCheckpoints returned an unexpected reply payload",
                        ));
                        if self.branch_checkpoints.is_empty() {
                            self.branch_checkpoints_state = WbLoadState::Error;
                        }
                    }
                    Err(error) => {
                        self.branch_checkpoints_error = Some(error.clone());
                        if self.branch_checkpoints.is_empty() {
                            self.branch_checkpoints_state = error_state(&error);
                        }
                    }
                }
            }
            WbQueryKind::CheckpointDetail => {
                self.checkpoint_detail_request = None;
                match mapped {
                    Ok(vitagene_protocol::sim::SimReplyResultV1::Checkpoint(summary)) => {
                        match summary.validate() {
                            Ok(()) => {
                                self.checkpoint_detail = Some(*summary);
                                self.checkpoint_detail_error = None;
                                self.checkpoint_detail_state = WbLoadState::Loaded;
                            }
                            Err(error) => {
                                self.checkpoint_detail = None;
                                self.checkpoint_detail_error = Some(unexpected_query(&format!(
                                    "invalid CheckpointSummaryV1: {error}"
                                )));
                                self.checkpoint_detail_state = WbLoadState::Error;
                            }
                        }
                    }
                    Ok(_) => {
                        self.checkpoint_detail = None;
                        self.checkpoint_detail_error = Some(unexpected_query(
                            "GetCheckpoint returned an unexpected reply payload",
                        ));
                        self.checkpoint_detail_state = WbLoadState::Error;
                    }
                    Err(error) => {
                        self.checkpoint_detail = None;
                        self.checkpoint_detail_state = error_state(&error);
                        self.checkpoint_detail_error = Some(error);
                    }
                }
            }
            _ => {}
        }
        true
    }
}

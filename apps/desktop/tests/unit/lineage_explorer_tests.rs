//! Model, geometry, localization, promoter and bridge tests for the cell
//! lineage explorer (VIT-258…VIT-262). Fixture data comes exclusively from
//! `vitagene-protocol`'s test-only `lineage-fixtures` feature.

use super::*;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use vitagene_protocol::sim::{
    FrameKindV1, FrameSubscriptionV1, GenomeRefV1, SimCommandV1, SimErrorCode, SimErrorV1,
    SimReplyResultV1, SubscriptionId,
};
use vitagene_protocol::sim_v2_queries::*;
use vitagene_protocol::{BranchId, WorldId};

use crate::i18n::{CATALOG_EN, Language, catalog_parity_report, tr, tr_fmt};
use crate::lineage_explorer::*;
use crate::sim_bridge::{
    BridgeConfig, FrameSource, SimBridge, SourceOutput, V2BridgeError, V2BridgeResult, V2QueryMode,
    V2Reply,
};

fn test_world_id() -> WorldId {
    WorldId::from_bytes(*b"vitagene-lineage")
}

fn fixture_key(fixture: &SharedLineageFixtureV1) -> LineageWorldKey {
    LineageWorldKey {
        world_id: Some(test_world_id()),
        branch_id: Some(fixture.snapshot.branch_id),
        world_epoch: Some(fixture.snapshot.world_epoch),
    }
}

fn return_point(origin: LineageEntryOrigin) -> LineageReturnPoint {
    LineageReturnPoint {
        origin,
        overlay: match origin {
            LineageEntryOrigin::Inspector => Overlay::None,
            LineageEntryOrigin::Chronicle => Overlay::Timeline,
        },
        focus_region: FocusRegion::Inspector,
        was_paused: true,
    }
}

fn state_with_map(fixture: &SharedLineageFixtureV1) -> LineageScreenState {
    let mut state = LineageScreenState::default();
    state.open(
        fixture_key(fixture),
        fixture.expected_focus_cell_id,
        return_point(LineageEntryOrigin::Inspector),
    );
    state.begin_map_request(
        10,
        fixture.snapshot.clone(),
        fixture.expected_focus_cell_id,
        None,
        MapMergeKind::Fresh,
    );
    assert!(state.apply_map_reply(10, fixture.map.clone()));
    state.update_layout_cache();
    state
}

fn state_with_journal(fixture: &SharedLineageFixtureV1) -> LineageScreenState {
    let mut state = state_with_map(fixture);
    state.set_mode(LineageMode::Journal);
    state.begin_journal_request(
        20,
        fixture.snapshot.clone(),
        fixture.expected_focus_cell_id,
        false,
    );
    assert!(state.apply_journal_reply(20, fixture.journal.clone()));
    state
}

fn apply_threshold_compare(
    state: &mut LineageScreenState,
    fixture: &SharedLineageFixtureV1,
    request_id: u128,
) {
    state.pin_anchor('a', 3);
    state.pin_anchor('b', 4);
    let snapshot = fixture.snapshot.clone();
    let spec = state.journal_compare_spec(snapshot.clone());
    let CompareSpec::Ready {
        left,
        right,
        context,
        ..
    } = spec
    else {
        panic!("expected ready comparison spec, got {spec:?}");
    };
    state.begin_compare_request(
        request_id,
        snapshot,
        CompareSource::Journal,
        left,
        right,
        context,
        None,
    );
    assert!(state.apply_compare_reply(request_id, fixture.compare_thresholds.clone()));
}

fn eval_at(
    fixture: &SharedLineageFixtureV1,
    energy: i32,
    outcome_56: LineagePromoterOutcomeV1,
    outcome_32: LineagePromoterOutcomeV1,
) -> LineagePromoterEvaluationViewV1 {
    let mut view = fixture.promoter_evaluation.clone();
    view.energy_q16_16 = energy;
    for (index, outcome) in [outcome_56, outcome_32].into_iter().enumerate() {
        let target = &mut view.targets[index];
        target.outcome = outcome;
        target.unavailable_reason = (outcome == LineagePromoterOutcomeV1::Unavailable)
            .then_some(LineageUnavailableReasonV1::MissingChannelInput);
        for condition in &mut target.conditions {
            condition.value_q16_16 = Some(energy);
            condition.outcome = match outcome {
                LineagePromoterOutcomeV1::Satisfied => LineageTruthV1::True,
                LineagePromoterOutcomeV1::Unsatisfied => LineageTruthV1::False,
                LineagePromoterOutcomeV1::Unavailable => LineageTruthV1::Unknown,
            };
            condition.unavailable_reason = (outcome == LineagePromoterOutcomeV1::Unavailable)
                .then_some(LineageUnavailableReasonV1::MissingChannelInput);
        }
        for input in &mut target.inputs {
            input.value_q16_16 = Some(energy);
        }
    }
    view
}

// ---------------------------------------------------------------------------
// VIT-258: state, entry/return, lifecycle, stale replies, world change
// ---------------------------------------------------------------------------

#[test]
fn open_from_inspector_and_chronicle_target_same_cell_and_preserve_return_point() {
    let fixture = shared_lineage_fixture_v1();
    let mut inspector = LineageScreenState::default();
    inspector.open(
        fixture_key(&fixture),
        fixture.expected_focus_cell_id,
        return_point(LineageEntryOrigin::Inspector),
    );
    assert_eq!(
        inspector.focus_cell_id,
        Some(fixture.expected_focus_cell_id)
    );
    assert_eq!(inspector.mode, LineageMode::Map);
    assert!(inspector.map_request_needed);
    let rp = inspector.close().expect("return point");
    assert_eq!(rp.origin, LineageEntryOrigin::Inspector);
    assert_eq!(rp.overlay, Overlay::None);
    assert!(rp.was_paused);

    let mut chronicle = LineageScreenState::default();
    chronicle.open(
        fixture_key(&fixture),
        fixture.expected_focus_cell_id,
        return_point(LineageEntryOrigin::Chronicle),
    );
    assert_eq!(
        chronicle.focus_cell_id,
        Some(fixture.expected_focus_cell_id)
    );
    let rp = chronicle.close().expect("return point");
    assert_eq!(rp.origin, LineageEntryOrigin::Chronicle);
    assert_eq!(rp.overlay, Overlay::Timeline);
    assert!(chronicle.pending_map.is_none());
}

#[test]
fn world_branch_or_epoch_change_clears_selection_and_drops_foreign_replies() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = state_with_map(&fixture);
    state.pin_anchor('a', 3);
    state.pin_anchor('b', 4);
    state.zoom = 1.4;
    state.update_layout_cache();
    assert!(!state.map_nodes.is_empty());

    let mut changed_key = fixture_key(&fixture);
    changed_key.world_epoch = Some(99);
    assert!(state.observe_context(&changed_key));
    assert!(state.focus_cell_id.is_none());
    assert!(state.anchor_a.is_none() && state.anchor_b.is_none());
    assert!(state.map.is_none() && state.journal.is_none());
    assert!(state.world_changed_notice);
    assert!(state.layout_cache.positions.is_empty());
    assert!(!state.map_request_needed);

    // A late reply from the old world/snapshot never mixes into the new key.
    let mut late = fixture.map.clone();
    late.snapshot.world_epoch = 99;
    state.key = fixture_key(&fixture);
    state.focus_cell_id = Some(fixture.expected_focus_cell_id);
    state.begin_map_request(
        50,
        fixture.snapshot.clone(),
        fixture.expected_focus_cell_id,
        None,
        MapMergeKind::Fresh,
    );
    let mut foreign = late;
    foreign.snapshot.world_epoch = 1234;
    assert!(!state.apply_map_reply(50, foreign));
    assert!(state.map.is_none());

    // Same for branch changes.
    let mut other_branch = fixture_key(&fixture);
    other_branch.branch_id = Some(BranchId::from_bytes(*b"other-branch-001"));
    let mut state2 = state_with_map(&fixture);
    assert!(state2.observe_context(&other_branch));
    assert!(state2.focus_cell_id.is_none());
}

#[test]
fn selecting_another_cell_before_reply_ignores_late_reply_and_drops_stale_passport() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = state_with_map(&fixture);
    let old_map = state.map.clone();
    assert!(old_map.is_some());

    // Cell 4 map is in flight (id 60); user selects cell 3 first.
    state.begin_map_request(
        60,
        fixture.snapshot.clone(),
        fixture.expected_focus_cell_id,
        None,
        MapMergeKind::Fresh,
    );
    state.select_cell(3);
    assert_eq!(state.focus_cell_id, Some(3));
    assert!(state.map.is_none());
    assert_eq!(state.map_state, LineageLoadState::Loading);
    assert!(state.map_request_needed);

    // Late reply for cell 4 is ignored even if it carries the pending id.
    assert!(!state.apply_map_reply(60, fixture.map.clone()));
    assert!(
        state.map.is_none(),
        "stale passport must not appear under #3"
    );
    state.begin_map_request(61, fixture.snapshot.clone(), 3, None, MapMergeKind::Fresh);
    let mut map3 = fixture.map.clone();
    map3.focus_cell_id = 3;
    map3.expanded_cell_id = 3;
    map3.passport.cell_id = 3;
    map3.energy.cell_id = 3;
    map3.passport.parent_cell_id = Some(2);
    assert!(map3.validate().is_ok());
    assert!(state.apply_map_reply(61, map3));
    assert_eq!(state.map.as_ref().map(|m| m.focus_cell_id), Some(3));
    assert_eq!(
        state.focus_passport().map(|p| p.cell_id),
        Some(3),
        "passport follows the new cell only"
    );
}

#[test]
fn missing_cell_keeps_focus_and_reports_error_with_retry() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = LineageScreenState::default();
    state.open(
        fixture_key(&fixture),
        999,
        return_point(LineageEntryOrigin::Inspector),
    );
    state.begin_map_request(1, fixture.snapshot.clone(), 999, None, MapMergeKind::Fresh);
    state.fail_map_request("cell 999 not found".to_owned());
    assert_eq!(state.focus_cell_id, Some(999));
    assert_eq!(state.map_state, LineageLoadState::Error);
    assert!(state.map_error.is_some());
    assert!(state.anchors_need_default());
}

// ---------------------------------------------------------------------------
// VIT-259: map layout, geometry, edges, hit testing, stability, collapse
// ---------------------------------------------------------------------------

#[test]
fn map_layout_is_root_left_generations_right_and_marks_focus_path() {
    let fixture = shared_lineage_fixture_v1();
    let state = state_with_map(&fixture);
    let layout = state.layout();
    assert_eq!(layout.nodes.len(), 8);
    let node = |id: u64| layout.node(id).expect("node layout");
    assert!(node(1).x < node(2).x);
    assert!(node(2).x < node(3).x && node(2).x < node(4).x);
    assert!(node(3).x < node(8).x && node(4).x < node(5).x);
    assert_eq!(node(1).depth, 0);
    assert_eq!(node(4).depth, 2);
    // Focus path #4 -> #2 -> #1 is highlighted.
    assert_eq!(layout.path_cells, BTreeSet::from([1u64, 2, 4]));
    assert!(
        layout
            .edges
            .iter()
            .any(|edge| edge.on_path && edge.from == Some(2) && edge.to == 4)
    );
    assert!(node(4).is_focus && node(4).is_path);
    // Neighbours are spaced; labels never overlap node circles.
    for a in &layout.nodes {
        let a_circle = LineageRect {
            x: a.x - a.radius,
            y: a.y - a.radius,
            w: a.radius * 2.0,
            h: a.radius * 2.0,
        };
        assert!(
            !a.label_rect.intersects(&a_circle),
            "own label #{}",
            a.cell_id
        );
        for b in &layout.nodes {
            let b_circle = LineageRect {
                x: b.x - b.radius,
                y: b.y - b.radius,
                w: b.radius * 2.0,
                h: b.radius * 2.0,
            };
            if a.cell_id != b.cell_id {
                assert!(
                    !a.label_rect.intersects(&b_circle),
                    "label #{} overlaps node #{}",
                    a.cell_id,
                    b.cell_id
                );
                assert!(
                    (a.x - b.x).abs() > a.radius + b.radius
                        || (a.y - b.y).abs() > a.radius + b.radius,
                    "node circles overlap: #{} #{}",
                    a.cell_id,
                    b.cell_id
                );
            }
        }
    }
    // Pointer hit testing uses the same edge/node geometry.
    for node in &layout.nodes {
        assert_eq!(layout.hit_test(node.x, node.y), Some(node.cell_id));
        assert_eq!(
            layout.hit_test(node.label_rect.x + 4.0, node.label_rect.y + 4.0),
            Some(node.cell_id)
        );
    }
    assert_eq!(layout.hit_test(-500.0, -500.0), None);
}

#[test]
fn map_screen_labels_clear_the_header_and_the_next_sibling_after_refit() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = state_with_map(&fixture);
    // Four consecutive rows, including a change and branch fate above a sibling.
    for (cell_id, depth, row) in [
        (1, 0, 1.5),
        (2, 1, 0.5),
        (3, 2, 0.0),
        (4, 2, 1.0),
        (5, 3, 1.0),
        (6, 2, 2.0),
        (7, 1, 3.0),
        (8, 3, 0.0),
    ] {
        state
            .layout_cache
            .positions
            .insert(cell_id, (depth, MAP_MARGIN_Y + row * MAP_ROW_HEIGHT));
    }
    for (width, height) in [
        (1010.0, 380.0),
        (855.0, 312.0),
        (894.0, 323.0),
        (1126.0, 452.0),
        (1260.0, 460.0),
    ] {
        state.fit_map_to_viewport(width, height, &state.layout());
        let layout = state.layout();
        let metrics = LineageMapMetrics::new(state.zoom, state.map_column_width);
        assert_eq!(metrics.label_rows, 2);
        assert!(metrics.label_width >= 160.0);
        assert_eq!(layout.visible_count(&state, (width, height)), 8);
        let extent = metrics.radius + MAP_FOCUS_OUTSET;
        let mut boxes = Vec::new();
        for node in &layout.nodes {
            let (x, y) = state.world_to_screen(node.x, node.y);
            let rect = LineageRect {
                x: x - metrics.label_width * 0.5,
                y: y - extent,
                w: metrics.label_width,
                h: extent * 2.0 + metrics.label_rows as f32 * MAP_LABEL_LINE,
            };
            assert!(rect.y >= MAP_HEADER_HEIGHT && rect.y + rect.h <= height);
            assert!(rect.x >= 0.0 && rect.x + rect.w <= width);
            assert!(boxes.iter().all(|other| !rect.intersects(other)));
            boxes.push(rect);
        }
        let span = layout.nodes.last().unwrap().x - layout.nodes.first().unwrap().x;
        assert!(span * state.zoom > width * 0.75);
        state.pan_by_screen_delta(width, 0.0);
        assert_eq!(layout.visible_count(&state, (width, height)), 0);
        state.keep_tree_visible(width, height);
        assert!(layout.visible_count(&state, (width, height)) > 0);
        state.zoom_at(width, height, 10.0);
        let manual = state.zoom;
        state.keep_tree_visible(width, height);
        assert!(layout.visible_count(&state, (width, height)) > 0);
        assert_eq!(state.zoom, manual);
    }
}

#[test]
fn map_expansion_distinguishes_unloaded_children_from_local_collapse() {
    let mut state = state_with_map(&shared_lineage_fixture_v1());
    let missing = state.map_nodes.remove(&5).unwrap();
    let parent = missing.parent_cell_id.unwrap();
    let layout = state.layout();
    assert_eq!(layout.nodes.len(), 7);
    let expansion = layout.next_expansion().expect("unloaded child");
    assert_eq!(expansion.cell_id, parent);
    assert!(!expansion.collapsed);

    state.map_nodes.insert(5, missing);
    state.toggle_collapse(2);
    let layout = state.layout();
    let expansion = layout.next_expansion().expect("locally hidden children");
    assert_eq!(expansion.cell_id, 2);
    assert!(expansion.collapsed);
    state.toggle_collapse(2);
    assert_eq!(state.layout().nodes.len(), 8);
}

#[test]
fn transfer_and_crossover_keep_generation_and_unknown_donor_has_no_invented_edge() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = state_with_map(&fixture);
    // Horizontal transfer from #4 to #8; #8 was born from #3 (depth 3).
    let layout = state.layout();
    let transfer: Vec<_> = layout
        .edges
        .iter()
        .filter(|edge| edge.kind == LineageRelationKindV1::HorizontalTransfer)
        .collect();
    assert_eq!(transfer.len(), 1);
    assert_eq!(transfer[0].from, Some(4));
    assert_eq!(transfer[0].to, 8);
    assert_eq!(layout.node(8).unwrap().depth, 3);

    // Crossover: physical birth #2 -> #9 and second source #3 -> #9; depth 3.
    state.begin_map_request(
        2,
        fixture.snapshot.clone(),
        fixture.crossover_map.focus_cell_id,
        None,
        MapMergeKind::Fresh,
    );
    // Focus changed so select cell 9 first (immediate map clear).
    state.select_cell(9);
    state.begin_map_request(3, fixture.snapshot.clone(), 9, None, MapMergeKind::Fresh);
    assert!(state.apply_map_reply(3, fixture.crossover_map.clone()));
    state.update_layout_cache();
    let crossover = state.layout();
    let cross_edges: Vec<_> = crossover
        .edges
        .iter()
        .filter(|edge| edge.kind == LineageRelationKindV1::CrossoverSource)
        .collect();
    assert_eq!(cross_edges.len(), 1);
    assert_eq!(cross_edges[0].from, Some(3));
    assert_eq!(cross_edges[0].to, 9);
    assert_eq!(crossover.node(9).unwrap().depth, 3);
    assert!(crossover.node(9).unwrap().crossover_target);

    // Donor cell unknown: no fabricated transition, explicit marker only.
    let mut unknown_transfer = fixture.map.clone();
    let relation = unknown_transfer
        .relations
        .iter_mut()
        .find(|relation| relation.kind == LineageRelationKindV1::HorizontalTransfer)
        .expect("transfer relation");
    relation.from_cell_id = None;
    relation.from_genome = Some(fixture.genomes.threshold_32.clone());
    relation.from_lineage_id = None;
    relation.gaps = vec![LineageUnavailableReasonV1::DonorCellUnknown];
    let mut state = state_with_map(&fixture);
    state.begin_map_request(
        5,
        fixture.snapshot.clone(),
        fixture.expected_focus_cell_id,
        None,
        MapMergeKind::Fresh,
    );
    assert!(state.apply_map_reply(5, unknown_transfer));
    state.update_layout_cache();
    let layout = state.layout();
    assert!(!layout.edges.iter().any(|edge| edge.to == 8
        && edge.kind == LineageRelationKindV1::HorizontalTransfer
        && edge.from.is_none()));
    assert!(layout.node(8).unwrap().transfer_target);
    assert!(layout.node(8).unwrap().unknown_source);
    // Birth edge #3 -> #8 still exists.
    assert!(
        layout
            .edges
            .iter()
            .any(|edge| edge.kind == LineageRelationKindV1::Birth
                && edge.from == Some(3)
                && edge.to == 8)
    );
}

#[test]
fn archive_gap_has_unknown_origin_and_no_invented_parent() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = LineageScreenState::default();
    state.open(
        fixture_key(&fixture),
        fixture.archive_gap_map.focus_cell_id,
        return_point(LineageEntryOrigin::Inspector),
    );
    state.begin_map_request(
        1,
        fixture.snapshot.clone(),
        fixture.archive_gap_map.focus_cell_id,
        None,
        MapMergeKind::Fresh,
    );
    assert!(state.apply_map_reply(1, fixture.archive_gap_map.clone()));
    state.update_layout_cache();
    let layout = state.layout();
    assert_eq!(layout.nodes.len(), 1);
    let node = &layout.nodes[0];
    assert_eq!(node.cell_id, 10);
    assert!(node.parent_in_map.is_none());
    assert!(layout.edges.is_empty());
    assert!(state.layout_cache.positions.contains_key(&10));
    // Incomplete archive is surfaced, not shown as a complete family.
    let snapshot_plan = state.passport_compare_spec(fixture.snapshot.clone());
    assert_eq!(
        snapshot_plan,
        CompareSpec::Blocked(LineageCompareBlocker::MissingParentGenome)
    );
    assert!(!state.map.as_ref().unwrap().completeness.complete);
    assert!(
        state
            .map
            .as_ref()
            .unwrap()
            .completeness
            .notices
            .iter()
            .any(|notice| notice.reason == LineageUnavailableReasonV1::ArchiveEvicted)
    );
}

#[test]
fn node_positions_stay_stable_when_a_new_node_is_added() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = state_with_map(&fixture);
    let before: BTreeMap<u64, (f32, f32)> = state
        .layout()
        .nodes
        .iter()
        .map(|node| (node.cell_id, (node.x, node.y)))
        .collect();

    let mut extended = fixture.map.clone();
    let mut sibling = extended
        .nodes
        .iter()
        .find(|node| node.cell_id == 4)
        .cloned()
        .expect("focus node");
    sibling.cell_id = 99;
    sibling.parent_cell_id = Some(2);
    sibling.branch_id = Some(99);
    sibling.branch_lane = 6;
    sibling.birth_tick = Some(900);
    sibling.latest_change = None;
    sibling.genome = Some(fixture.genomes.signal_added.clone());
    sibling.birth_genome = Some(fixture.genomes.founder.clone());
    extended.nodes.push(sibling);
    extended.nodes.sort_by_key(|node| node.cell_id);
    assert!(extended.validate().is_ok());
    state.begin_map_request(
        77,
        fixture.snapshot.clone(),
        fixture.expected_focus_cell_id,
        None,
        MapMergeKind::Fresh,
    );
    assert!(state.apply_map_reply(77, extended));
    state.update_layout_cache();
    let layout = state.layout();
    assert!(layout.node(99).is_some());
    for node in &layout.nodes {
        if let Some((x, y)) = before.get(&node.cell_id) {
            assert_eq!((node.x, node.y), (*x, *y), "node #{} moved", node.cell_id);
        }
    }
}

#[test]
fn collapse_hides_side_branch_but_keeps_focus_path_and_can_expand() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = state_with_map(&fixture);
    state.toggle_collapse(2);
    state.update_layout_cache();
    let layout = state.layout();
    // Focus #4 is in the subtree of #2, so the path must stay visible.
    assert!(layout.node(2).is_some());
    assert!(layout.node(4).is_some());
    assert!(layout.node(1).is_some());
    // Side branches under #2 that are not on the focus path are hidden.
    assert!(layout.node(6).is_none());
    assert!(layout.node(3).is_none());
    assert!(layout.node(7).is_some(), "#7 is under #1, not #2");
    // Collapse again restores the full tree and positions.
    let before: BTreeMap<u64, (f32, f32)> = layout
        .nodes
        .iter()
        .map(|node| (node.cell_id, (node.x, node.y)))
        .collect();
    state.toggle_collapse(2);
    let restored = state.layout();
    assert_eq!(restored.nodes.len(), 8);
    for node in &restored.nodes {
        if let Some((x, y)) = before.get(&node.cell_id) {
            assert_eq!((node.x, node.y), (*x, *y));
        }
    }
}

#[test]
fn incomplete_edges_and_map_transform_work() {
    let fixture = shared_lineage_fixture_v1();
    let mut partial = fixture.map.clone();
    let node2 = partial
        .nodes
        .iter_mut()
        .find(|node| node.cell_id == 2)
        .unwrap();
    node2.children = LineageCountV1::exact(4);
    assert!(partial.validate().is_ok());
    let mut state = state_with_map(&fixture);
    assert!(!state.node_layout_incomplete(2));
    assert!(!state.node_layout_incomplete(5));
    state.begin_map_request(
        2,
        fixture.snapshot.clone(),
        fixture.expected_focus_cell_id,
        None,
        MapMergeKind::Fresh,
    );
    assert!(state.apply_map_reply(2, partial));
    state.update_layout_cache();
    assert!(state.node_layout_incomplete(2));
    assert!(!state.node_layout_incomplete(5));
    state.request_expand(2);
    assert_eq!(state.map_expand_cell, Some(2));
    state.begin_map_request(
        3,
        fixture.snapshot.clone(),
        fixture.expected_focus_cell_id,
        Some(2),
        MapMergeKind::Expand(2),
    );
    assert_eq!(state.map_expand_cell, None);
    assert!(state.map_loading_more);
    assert!(state.apply_map_reply(3, fixture.map.clone()));
    assert!(!state.map_loading_more);

    // Screen/world transform round-trips; hit testing uses it.
    state.fit_map_to_viewport(800.0, 420.0, &state.layout());
    assert!(state.map_view_initialized);
    let layout = state.layout();
    let focus = layout.node(4).unwrap();
    let (sx, sy) = state.world_to_screen(focus.x, focus.y);
    assert_eq!(state.hit_test_screen(sx, sy), Some(4));
    let old_zoom = state.zoom;
    state.zoom_at(300.0, 200.0, 1.25);
    assert!(state.zoom > old_zoom && state.zoom <= MAP_MAX_ZOOM);
    let (wx, wy) = state.screen_to_world(300.0, 200.0);
    assert!((wx * state.zoom + state.pan_x - 300.0).abs() < 0.01);
    assert!((wy * state.zoom + state.pan_y - 200.0).abs() < 0.01);
    state.pan_by_screen_delta(20.0, -15.0);
    let (sx_after, sy_after) = state.world_to_screen(focus.x, focus.y);
    assert_eq!(state.hit_test_screen(sx_after, sy_after), Some(4));
    let _ = (sx, sy);
    // Keyboard navigation picks the nearest neighbour.
    state.select_cell(4);
    state.begin_map_request(9, fixture.snapshot.clone(), 4, None, MapMergeKind::Fresh);
    assert!(state.apply_map_reply(9, fixture.map.clone()));
    assert_eq!(state.navigate_map_direction("left"), Some(2));
    assert_eq!(state.navigate_map_direction("right"), Some(5));
    assert_eq!(state.navigate_map_direction("up"), Some(3));
}

// ---------------------------------------------------------------------------
// VIT-260: passport, founder, parent program change, energy chart
// ---------------------------------------------------------------------------

#[test]
fn passport_uses_parent_genome_at_division_not_parents_later_program() {
    let fixture = shared_lineage_fixture_v1();
    let state = state_with_map(&fixture);
    let map = state.map.as_ref().unwrap();
    assert_eq!(
        map.nodes
            .iter()
            .find(|node| node.cell_id == 2)
            .and_then(|node| node.genome.clone()),
        Some(fixture.genomes.signal_added.clone())
    );
    let spec = state.passport_compare_spec(fixture.snapshot.clone());
    let CompareSpec::Ready {
        query,
        left,
        right,
        context,
    } = spec
    else {
        panic!("expected ready passport comparison");
    };
    assert_eq!(left, fixture.expected_parent_genome_at_division);
    assert_ne!(left, fixture.genomes.signal_added);
    assert_eq!(right, fixture.expected_focus_genome);
    assert_eq!(
        context,
        Some(LineageCompareContextV1 {
            cell_id: 4,
            parent_cell_id: Some(2),
        })
    );
    assert_eq!(query.left, fixture.expected_parent_genome_at_division);
    assert_eq!(query.right, fixture.expected_focus_genome);
    assert_eq!(query.context, context);
    // Switching the comparison target to another cell uses that cell's genome.
    let mut other = state.clone();
    other.set_passport_target(PassportCompareTarget::OtherCell(3));
    match other.passport_compare_spec(fixture.snapshot.clone()) {
        CompareSpec::Ready { left, context, .. } => {
            assert_eq!(left, fixture.genomes.threshold_56);
            assert!(context.is_none());
        }
        other => panic!("expected ready spec, got {other:?}"),
    }
}

#[test]
fn founder_shows_original_genome_without_fictitious_parent() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = LineageScreenState::default();
    state.open(
        fixture_key(&fixture),
        fixture.independent_founder_map.focus_cell_id,
        return_point(LineageEntryOrigin::Inspector),
    );
    state.begin_map_request(
        1,
        fixture.snapshot.clone(),
        fixture.independent_founder_map.focus_cell_id,
        None,
        MapMergeKind::Fresh,
    );
    assert!(state.apply_map_reply(1, fixture.independent_founder_map.clone()));
    assert_eq!(state.passport_target, PassportCompareTarget::FounderGenome);
    assert_eq!(
        state.passport_compare_spec(fixture.snapshot.clone()),
        CompareSpec::Blocked(LineageCompareBlocker::FounderBaseGenome)
    );
    let passport = state.focus_passport().unwrap();
    assert_eq!(passport.parent_cell_id, None);
    assert_eq!(passport.parent_genome_at_division, None);
    assert_eq!(passport.genome, Some(fixture.genomes.founder.clone()));
    assert_eq!(state.passport_compare_options().len(), 0);
}

#[test]
fn energy_chart_distinguishes_single_gap_empty_zero_and_dead_cells() {
    let fixture = shared_lineage_fixture_v1();
    // Fixture focus: real series with one division marker.
    let state = state_with_map(&fixture);
    let chart = state.energy_chart().expect("chart");
    assert_eq!(chart.kind, EnergyChartKind::Line);
    assert_eq!(chart.points.len(), 7);
    assert_eq!(chart.segments.len(), 1);
    assert_eq!(chart.divisions.len(), 1);
    assert_eq!(chart.divisions[0].child_cell_id, Some(5));
    assert_eq!(chart.divisions[0].tick, 6000);
    assert_eq!(format_energy_u(fixture.expected_energy_41_q16_16), "41");
    assert_eq!(
        format_biomass_q(fixture.map.passport.biomass_q16_16.unwrap()),
        "19"
    );
    assert_eq!(
        format_energy_u(chart.last_known_energy_q16_16.unwrap()),
        "41"
    );

    // Single-point history (crossover map) is not drawn as a line.
    let single = state_with_map(&fixture);
    let mut state = single;
    state.begin_map_request(
        2,
        fixture.snapshot.clone(),
        fixture.crossover_map.focus_cell_id,
        None,
        MapMergeKind::Fresh,
    );
    state.select_cell(fixture.crossover_map.focus_cell_id);
    state.begin_map_request(
        3,
        fixture.snapshot.clone(),
        fixture.crossover_map.focus_cell_id,
        None,
        MapMergeKind::Fresh,
    );
    assert!(state.apply_map_reply(3, fixture.crossover_map.clone()));
    let chart = state.energy_chart().unwrap();
    assert_eq!(chart.kind, EnergyChartKind::SinglePoint);
    assert_eq!(chart.points.len(), 1);
    assert_eq!(chart.points[0].tick, 18_240);
    assert!(
        chart
            .gaps
            .contains(&LineageUnavailableReasonV1::ObservationStartedLater)
    );
    assert_eq!(chart.last_known_energy_q16_16, Some(15 * LINEAGE_Q16_ONE));

    // Two segments must not be connected even with continuous ticks.
    let mut series = fixture.map.energy.clone();
    series.samples = vec![
        LineageEnergySampleV1 {
            tick: 0,
            energy_q16_16: 0,
            biomass_q16_16: Some(0),
            segment: 0,
        },
        LineageEnergySampleV1 {
            tick: 60,
            energy_q16_16: 0,
            biomass_q16_16: Some(0),
            segment: 1,
        },
        LineageEnergySampleV1 {
            tick: 120,
            energy_q16_16: 0,
            biomass_q16_16: Some(0),
            segment: 1,
        },
    ];
    series.divisions.clear();
    let chart = EnergyChartModel::from_series(&series, None);
    assert_eq!(chart.kind, EnergyChartKind::Line);
    assert!(chart.all_zero);
    assert_eq!(chart.segments, vec![vec![0], vec![1, 2]]);
    assert_eq!(format_energy_u(0), "0");

    // Empty history with a last known zero is distinct from unknown.
    let mut empty = fixture.map.energy.clone();
    empty.samples.clear();
    empty.divisions.clear();
    empty.gaps = vec![LineageUnavailableReasonV1::NoEnergySeries];
    let chart = EnergyChartModel::from_series(&empty, None);
    assert_eq!(chart.kind, EnergyChartKind::Empty);
    assert_eq!(chart.last_known_energy_q16_16, None);
    assert!(chart.points.is_empty());
    assert_eq!(chart.segments.len(), 0);

    // Dead cell passport retains last known measurement and its time.
    let mut dead_map = fixture.map.clone();
    dead_map.passport.status = LineageLifeStatusV1::Dead;
    dead_map.passport.death_tick = Some(15_000);
    dead_map.passport.death_cause = Some(LineageDeathCauseV1::ToxinDamage);
    dead_map.passport.measured_at_tick = Some(15_000);
    dead_map.passport.energy_q16_16 = Some(40 * LINEAGE_Q16_ONE);
    let chart = EnergyChartModel::from_series(&dead_map.energy, Some(&dead_map.passport));
    assert_eq!(chart.kind, EnergyChartKind::Line);
    assert_eq!(chart.last_known_tick, Some(18_240));
    assert_eq!(chart.last_known_energy_q16_16, Some(41 * LINEAGE_Q16_ONE));
}

#[test]
fn counts_keep_precision_and_never_show_unknown_as_zero() {
    for lang in Language::ALL {
        assert_eq!(format_count_precision(lang, &LineageCountV1::exact(3)), "3");
        let lower = format_count_precision(lang, &LineageCountV1::lower_bound(2));
        assert!(lower.contains('2') && lower.contains('≥'));
        let unknown = format_count_precision(lang, &LineageCountV1::unknown());
        assert_ne!(unknown, "0");
        assert!(!tr(lang, "lineage.count.unknown").contains("⟦missing"));
    }
}

// ---------------------------------------------------------------------------
// VIT-261: journal, pagination, comparison, swap, relationship
// ---------------------------------------------------------------------------

#[test]
fn journal_keeps_multiple_events_in_one_tick_and_localizes_in_both_languages() {
    let fixture = shared_lineage_fixture_v1();
    let state = state_with_journal(&fixture);
    assert_eq!(state.journal_events.len(), 12);
    let tick_500: Vec<u64> = state
        .journal_events
        .iter()
        .filter(|event| event.tick == 500)
        .map(|event| event.event_id)
        .collect();
    assert_eq!(tick_500, vec![9, 10], "both same-tick events are kept");
    // Order is stable by (tick, sequence, event_id).
    assert!(state.journal_events.windows(2).all(|pair| (
        pair[0].tick,
        pair[0].sequence,
        pair[0].event_id
    ) < (
        pair[1].tick,
        pair[1].sequence,
        pair[1].event_id
    )));

    let unchanged = state
        .journal_events
        .iter()
        .find(|event| event.event_id == 2)
        .unwrap();
    assert_eq!(describe_event_title(Language::En, unchanged), "Unchanged");
    assert_eq!(
        describe_event_title(Language::Ru, unchanged),
        "Без изменений"
    );
    let mutation = state
        .journal_events
        .iter()
        .find(|event| event.event_id == 4)
        .unwrap();
    assert_eq!(
        describe_event_title(Language::Ru, mutation),
        "Порог 48 → 56"
    );
    assert_eq!(
        describe_event_title(Language::En, mutation),
        "Threshold 48 → 56"
    );
    let transfer = state
        .journal_events
        .iter()
        .find(|event| event.event_id == 7)
        .unwrap();
    assert!(describe_event_title(Language::Ru, transfer).contains("#4"));
    assert!(describe_event_summary_contains(
        transfer,
        Language::En,
        "donor genome"
    ));
    let replacement = state
        .journal_events
        .iter()
        .find(|event| event.event_id == 10)
        .unwrap();
    assert!(describe_event_title(Language::Ru, replacement).contains("Замена генома"));
    assert!(describe_event_title(Language::En, replacement).contains("Program replaced"));
    // No raw English catalog markers leak in either language.
    for lang in Language::ALL {
        for event in &state.journal_events {
            let text = summarize_journal_event(lang, event);
            assert!(!text.contains("⟦missing:"));
            assert!(!text.contains("⟦EN fallback:"));
        }
    }
}

fn describe_event_summary_contains(
    event: &LineageJournalEventV1,
    lang: Language,
    needle: &str,
) -> bool {
    describe_event_detail(lang, event).contains(needle)
}

#[test]
fn journal_pagination_deduplicates_and_preserves_scroll_and_selection() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = state_with_journal(&fixture);
    // Replace the loaded journal with a paginated first page.
    state.journal_events.clear();
    state.journal_scroll = 140.0;
    state.selected_event_id = Some(4);
    let mut page1 = fixture.journal.clone();
    page1.events = fixture.journal.events[..5].to_vec();
    page1.next_cursor = Some(vec![7, 7, 7]);
    state.begin_journal_request(
        21,
        fixture.snapshot.clone(),
        fixture.expected_focus_cell_id,
        false,
    );
    assert!(state.apply_journal_reply(21, page1));
    assert_eq!(state.journal_events.len(), 5);
    assert_eq!(state.journal_scroll, 140.0);
    assert_eq!(state.selected_event_id, Some(4));
    assert_eq!(state.journal_next_cursor, Some(vec![7, 7, 7]));

    // Append a page with one duplicate row plus remaining rows: no loss/dups.
    let mut page2 = fixture.journal.clone();
    let mut events = vec![fixture.journal.events[4].clone()];
    events.extend_from_slice(&fixture.journal.events[5..]);
    page2.events = events;
    page2.next_cursor = None;
    state.request_journal_more();
    assert!(state.journal_append_requested);
    state.begin_journal_request(
        22,
        fixture.snapshot.clone(),
        fixture.expected_focus_cell_id,
        true,
    );
    assert!(state.apply_journal_reply(22, page2));
    assert_eq!(state.journal_events.len(), 12);
    assert_eq!(state.journal_scroll, 140.0);
    assert_eq!(state.selected_event_id, Some(4));
    let ids: BTreeSet<u64> = state
        .journal_events
        .iter()
        .map(|event| event.event_id)
        .collect();
    assert_eq!(ids.len(), 12);

    // Wrong-snapshot append is rejected without mixing.
    let mut page3 = fixture.journal.clone();
    page3.snapshot.revision += 5;
    state.begin_journal_request(
        23,
        fixture.snapshot.clone(),
        fixture.expected_focus_cell_id,
        true,
    );
    assert!(!state.apply_journal_reply(23, page3));
    assert_eq!(state.journal_events.len(), 12);
}

#[test]
fn mode_switch_preserves_anchors_focus_selection_zoom_pan_and_scroll() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = state_with_journal(&fixture);
    state.pin_anchor('a', 3);
    state.pin_anchor('b', 4);
    state.selected_event_id = Some(4);
    state.selected_gene = Some(2);
    state.zoom = 1.33;
    state.pan_x = -120.0;
    state.pan_y = 45.0;
    state.journal_scroll = 222.0;
    state.map_view_initialized = true;
    state.set_mode(LineageMode::Map);
    assert_eq!(state.mode, LineageMode::Map);
    assert_eq!(state.anchor_a, Some(3));
    assert_eq!(state.anchor_b, Some(4));
    assert_eq!(state.focus_cell_id, Some(4));
    assert_eq!(state.selected_event_id, Some(4));
    assert_eq!(state.selected_gene, Some(2));
    assert_eq!(state.zoom, 1.33);
    assert_eq!(state.pan_x, -120.0);
    assert_eq!(state.pan_y, 45.0);
    assert_eq!(state.journal_scroll, 222.0);
    assert_eq!(state.journal_events.len(), 12);
    state.set_mode(LineageMode::Journal);
    assert_eq!(state.mode, LineageMode::Journal);
    assert_eq!(state.anchor_a, Some(3));
    assert_eq!(state.anchor_b, Some(4));
    assert_eq!(state.selected_event_id, Some(4));
    assert_eq!(state.journal_scroll, 222.0);
    assert_eq!(state.map.as_ref().map(|map| map.focus_cell_id), Some(4));
    assert_eq!(state.journal_events.len(), 12);
}

#[test]
fn journal_row_selection_pins_and_reveals_cell_on_map() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = state_with_journal(&fixture);
    state.cycle_journal_selection(true);
    let first = state.selected_event_id.expect("first event selected");
    assert_eq!(first, 1);
    state.cycle_journal_selection(true);
    assert_eq!(state.selected_event_id, Some(2));
    // Opening the event switches to Map focused on its cell and marks it.
    state.select_event_open_map(2);
    assert_eq!(state.mode, LineageMode::Map);
    assert_eq!(state.focus_cell_id, Some(2));
    assert_eq!(state.selected_event_id, Some(2));
    assert_eq!(state.map_expand_cell, Some(2));
    // Pin A/B directly on loaded cells; anchors remain distinct lives.
    state.pin_anchor('a', 3);
    state.pin_anchor('b', 6);
    assert_eq!((state.anchor_a, state.anchor_b), (Some(3), Some(6)));
}

#[test]
fn comparison_direction_swaps_with_anchors_and_equal_genomes_stay_distinct_cells() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = state_with_journal(&fixture);
    apply_threshold_compare(&mut state, &fixture, 30);
    let view = state.journal_compare.as_ref().unwrap();
    assert_eq!(view.left, fixture.genomes.threshold_56);
    assert_eq!(view.right, fixture.genomes.threshold_32);
    assert_eq!(state.selected_gene, Some(2));
    assert!(comparison_summary_line(Language::En, view).contains("2 of 3"));
    assert!(comparison_summary_line(Language::Ru, view).contains("2 из 3"));
    assert!(
        comparison_summary_details(Language::En, &view.summary)
            .iter()
            .any(|line| line.contains("promoter"))
    );
    assert!(summary_has_assumed_alignment(view));

    // Swap A/B: previous comparison is cleared and the new spec flips sides.
    state.swap_anchors();
    assert_eq!((state.anchor_a, state.anchor_b), (Some(4), Some(3)));
    assert!(state.journal_compare.is_none());
    let CompareSpec::Ready { left, right, .. } =
        state.journal_compare_spec(fixture.snapshot.clone())
    else {
        panic!("expected swapped compare spec");
    };
    assert_eq!(left, fixture.genomes.threshold_32);
    assert_eq!(right, fixture.genomes.threshold_56);
    let mut swapped = fixture.compare_thresholds.clone();
    swapped.left = left.clone();
    swapped.right = right.clone();
    for row in &mut swapped.genes {
        std::mem::swap(&mut row.name_left, &mut row.name_right);
        std::mem::swap(&mut row.promoter_left, &mut row.promoter_right);
        std::mem::swap(
            &mut row.instruction_count_left,
            &mut row.instruction_count_right,
        );
    }
    for row in &mut swapped.instructions {
        std::mem::swap(&mut row.left_text, &mut row.right_text);
        std::mem::swap(&mut row.left_line, &mut row.right_line);
        std::mem::swap(&mut row.left_word, &mut row.right_word);
        std::mem::swap(&mut row.left_context, &mut row.right_context);
    }
    assert!(swapped.validate().is_ok());
    state.begin_compare_request(
        31,
        fixture.snapshot.clone(),
        CompareSource::Journal,
        left,
        right,
        None,
        None,
    );
    assert!(state.apply_compare_reply(31, swapped));
    let view = state.journal_compare.as_ref().unwrap();
    assert_eq!(view.left, fixture.genomes.threshold_32);
    assert_eq!(view.right, fixture.genomes.threshold_56);
    let divide = view.genes.iter().find(|gene| gene.index == 2).unwrap();
    assert_eq!(
        divide.promoter_left.as_ref().unwrap().conditions[0].threshold_q16_16,
        fixture.expected_threshold_32_q16_16
    );
    assert_eq!(
        divide.promoter_right.as_ref().unwrap().conditions[0].threshold_q16_16,
        fixture.expected_threshold_56_q16_16
    );

    // Two different cells with the same genome are still distinct lives.
    assert_eq!(
        state.resolve_cell_genome(3),
        state.resolve_cell_genome(6),
        "repeated programme in two cells"
    );
    assert_ne!(Some(3), Some(6));
    let mut identical = fixture.compare_identical.clone();
    identical.left = state.resolve_cell_genome(3).unwrap();
    identical.right = state.resolve_cell_genome(6).unwrap();
    state.begin_compare_request(
        32,
        fixture.snapshot.clone(),
        CompareSource::Journal,
        identical.left.clone(),
        identical.right.clone(),
        None,
        None,
    );
    assert!(state.apply_compare_reply(32, identical));
    let view = state.journal_compare.as_ref().unwrap();
    assert_eq!(
        comparison_summary_line(Language::En, view),
        "Genomes are identical"
    );
    assert_eq!(
        comparison_summary_line(Language::Ru, view),
        "Геномы совпадают"
    );
    assert!(!view.genes.is_empty(), "identical genes still in table");
}

fn summary_has_assumed_alignment(view: &LineageGenomeComparisonViewV1) -> bool {
    view.alignment == LineageAlignmentBasisV1::AssumedByPosition
}

#[test]
fn relationship_variants_are_distinguished_and_candidates_keep_gaps() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = state_with_journal(&fixture);

    let cases = [
        (3u64, 4u64, fixture.relationship_siblings.clone(), 1usize),
        (5, 8, fixture.relationship_cousins.clone(), 1),
        (10, 4, fixture.relationship_unknown.clone(), 0),
        (1, 20, fixture.relationship_independent.clone(), 0),
        (4, 4, fixture.relationship_same.clone(), 1),
    ];
    for (index, (a, b, view, ancestors)) in cases.into_iter().enumerate() {
        state.pin_anchor('a', a);
        state.pin_anchor('b', b);
        let request_id = 100 + index as u128;
        state.begin_relationship_request(request_id, fixture.snapshot.clone(), a, b);
        assert!(state.apply_relationship_reply(request_id, view));
        let stored = state.relationship.as_ref().unwrap();
        assert_eq!(stored.common_ancestors.len(), ancestors);
        if index == 2 {
            assert_eq!(stored.kind, LineageRelationshipKindV1::Unknown);
            assert!(!stored.complete);
            assert!(
                stored
                    .completeness
                    .notices
                    .iter()
                    .any(|notice| notice.reason == LineageUnavailableReasonV1::ArchiveEvicted)
            );
        }
        if index == 3 {
            assert_eq!(stored.kind, LineageRelationshipKindV1::Unrelated);
            assert!(stored.complete);
        }
        if index == 0 {
            assert_eq!(stored.kind, LineageRelationshipKindV1::Siblings);
            assert_eq!(stored.common_ancestors[0].cell_id, 2);
        }
    }
    // Multiple candidates are represented as a list (synthetic ambiguity).
    let mut ambiguous = fixture.relationship_siblings.clone();
    ambiguous.kind = LineageRelationshipKindV1::Related;
    ambiguous.common_ancestors.push(LineageCommonAncestorV1 {
        cell_id: 7,
        generation_gap_left: 2,
        generation_gap_right: 2,
        confirmed: true,
    });
    ambiguous
        .common_ancestors
        .sort_by_key(|ancestor| ancestor.cell_id);
    assert!(ambiguous.validate().is_ok());
    // The UI model does not collapse a multi-candidate result into the first one.
    state.pin_anchor('a', 3);
    state.pin_anchor('b', 4);
    state.begin_relationship_request(200, fixture.snapshot.clone(), 3, 4);
    assert!(state.apply_relationship_reply(200, ambiguous));
    assert_eq!(
        state.relationship.as_ref().unwrap().common_ancestors.len(),
        2
    );
}

#[test]
fn comparison_pagination_merges_without_losing_rows_and_marks_gaps() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = state_with_journal(&fixture);
    apply_threshold_compare(&mut state, &fixture, 30);
    let mut page1 = fixture.compare_thresholds.clone();
    page1.instructions = page1.instructions[..1].to_vec();
    page1.next_cursor = Some(vec![1]);
    page1.total_instruction_diffs = 3;
    state.pin_anchor('a', 3);
    state.pin_anchor('b', 4);
    let CompareSpec::Ready { left, right, .. } =
        state.journal_compare_spec(fixture.snapshot.clone())
    else {
        panic!("spec");
    };
    state.begin_compare_request(
        300,
        fixture.snapshot.clone(),
        CompareSource::Journal,
        left.clone(),
        right.clone(),
        None,
        None,
    );
    assert!(state.apply_compare_reply(300, page1));
    assert_eq!(
        state.journal_compare.as_ref().unwrap().instructions.len(),
        1
    );
    assert_eq!(
        state.journal_compare.as_ref().unwrap().next_cursor,
        Some(vec![1])
    );
    state.request_journal_compare_more();
    assert!(state.journal_compare_more_requested);
    let mut page2 = fixture.compare_thresholds.clone();
    page2.instructions = fixture.compare_thresholds.instructions[1..].to_vec();
    page2.next_cursor = None;
    state.begin_compare_request(
        301,
        fixture.snapshot.clone(),
        CompareSource::Journal,
        left,
        right,
        None,
        Some(vec![1]),
    );
    assert!(state.apply_compare_reply(301, page2));
    let view = state.journal_compare.as_ref().unwrap();
    assert_eq!(view.instructions.len(), 3);
    assert!(view.next_cursor.is_none());
    assert_eq!(view.genes.len(), 3, "gene table survives pagination");

    // Unavailable comparison surfaces the side/reason and never fakes match.
    let mut unavailable = fixture.compare_thresholds.clone();
    unavailable.available = false;
    unavailable.unavailable_side = Some(LineageGenomeSideV1::Left);
    unavailable.unavailable_reason = Some(LineageUnavailableReasonV1::MissingGenome);
    unavailable.genes.clear();
    unavailable.instructions.clear();
    assert!(unavailable.validate().is_ok());
    let CompareSpec::Ready { left, right, .. } =
        state.journal_compare_spec(fixture.snapshot.clone())
    else {
        panic!("spec");
    };
    state.begin_compare_request(
        302,
        fixture.snapshot.clone(),
        CompareSource::Journal,
        left,
        right,
        None,
        None,
    );
    assert!(state.apply_compare_reply(302, unavailable));
    assert!(!state.journal_compare.as_ref().unwrap().available);
    assert_eq!(
        comparison_summary_line(Language::En, state.journal_compare.as_ref().unwrap()),
        "Genome comparison is unavailable."
    );
}

#[test]
fn missing_genome_for_anchor_blocks_comparison_with_reason() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = state_with_journal(&fixture);
    state.pin_anchor('a', 777);
    state.pin_anchor('b', 4);
    assert_eq!(
        state.journal_compare_spec(fixture.snapshot.clone()),
        CompareSpec::Blocked(LineageCompareBlocker::MissingGenome { cell_id: 777 })
    );
}

// ---------------------------------------------------------------------------
// VIT-262: interactive promoter check + slider
// ---------------------------------------------------------------------------

#[test]
fn promoter_check_41u_56_not_met_and_32_met_and_explanation_matches_data() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = state_with_journal(&fixture);
    apply_threshold_compare(&mut state, &fixture, 30);
    assert_eq!(
        state.promoter_energy_q16_16,
        fixture.expected_energy_41_q16_16
    );
    assert!(!state.promoter_energy_user_set);
    let slider = state.promoter_slider();
    assert_eq!(slider.step_q16_16, LINEAGE_SLIDER_STEP_Q16_16);
    assert!(slider.min_q16_16 < fixture.expected_threshold_32_q16_16);
    assert!(slider.max_q16_16 > fixture.expected_threshold_56_q16_16);
    assert!(slider.min_q16_16 <= slider.value_q16_16 && slider.value_q16_16 <= slider.max_q16_16);

    let PromoterSpec::Ready { query, left, right } = state.promoter_spec(fixture.snapshot.clone())
    else {
        panic!("expected promoter spec");
    };
    assert_eq!(query.targets.len(), 2);
    assert_eq!(query.energy_q16_16, fixture.expected_energy_41_q16_16);
    assert_eq!(query.targets[0].cell_id, Some(3));
    assert_eq!(query.targets[0].gene_index, 2);
    assert_eq!(query.targets[1].cell_id, Some(4));
    assert_eq!(left.cell_id, 3);
    assert_eq!(right.cell_id, 4);
    assert_eq!(query.targets[0].genome, fixture.genomes.threshold_56);
    assert_eq!(query.targets[1].genome, fixture.genomes.threshold_32);

    state.begin_promoter_request(
        400,
        fixture.snapshot.clone(),
        query.energy_q16_16,
        left,
        right,
    );
    assert!(state.promoter_state == LineageLoadState::Loading);
    assert!(state.apply_promoter_reply(400, fixture.promoter_evaluation.clone()));
    let side_a = state.promoter_target_for_side(true).unwrap();
    let side_b = state.promoter_target_for_side(false).unwrap();
    assert_eq!(side_a.outcome, LineagePromoterOutcomeV1::Unsatisfied);
    assert_eq!(side_b.outcome, LineagePromoterOutcomeV1::Satisfied);
    assert_eq!(
        format_outcome(Language::Ru, side_a.outcome),
        "Условие не выполнено"
    );
    assert_eq!(
        format_outcome(Language::Ru, side_b.outcome),
        "Условие выполнено"
    );

    // Parent-at-division comparison (48 -> 32) explains the 7 u shortfall;
    // the journal pair (56 -> 32) explains 15 u from the same real data.
    let parent_view = fixture.compare_parent_child.clone();
    let ru_parent = explain_gene_difference(
        Language::Ru,
        &parent_view,
        Some(2),
        Some(fixture.expected_energy_41_q16_16),
    );
    assert!(ru_parent.contains("41 u"), "{ru_parent}");
    assert!(ru_parent.contains("DIVIDE"), "{ru_parent}");
    assert!(ru_parent.contains("7 u"), "{ru_parent}");
    let en_parent = explain_gene_difference(
        Language::En,
        &parent_view,
        Some(2),
        Some(fixture.expected_energy_41_q16_16),
    );
    assert!(
        en_parent.contains("41 u") && en_parent.contains("DIVIDE"),
        "{en_parent}"
    );
    assert_ne!(ru_parent, en_parent);
    let view = state.journal_compare.as_ref().unwrap().clone();
    let ru_journal = explain_gene_difference(
        Language::Ru,
        &view,
        Some(2),
        Some(fixture.expected_energy_41_q16_16),
    );
    assert!(
        ru_journal.contains("41 u") && ru_journal.contains("DIVIDE"),
        "{ru_journal}"
    );
    assert!(ru_journal.contains("15 u"), "{ru_journal}");
    assert_ne!(ru_journal, ru_parent, "explanation follows real thresholds");
    let identical = fixture.compare_identical.clone();
    assert!(explain_gene_difference(Language::Ru, &identical, Some(0), None).contains("совпадает"));
}

#[test]
fn promoter_truth_table_boundaries_and_latest_request_wins() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = state_with_journal(&fixture);
    apply_threshold_compare(&mut state, &fixture, 30);

    // Every shared truth-table row including neighbours around 32/48/56.
    let table = fixture.promoter_truth_table.clone();
    assert!(
        table
            .iter()
            .any(|case| case.energy_q16_16 == 31 * LINEAGE_Q16_ONE)
    );
    assert!(
        table
            .iter()
            .any(|case| case.energy_q16_16 == 32 * LINEAGE_Q16_ONE - 1)
    );
    assert!(
        table
            .iter()
            .any(|case| case.energy_q16_16 == 32 * LINEAGE_Q16_ONE)
    );
    assert!(
        table
            .iter()
            .any(|case| case.energy_q16_16 == 56 * LINEAGE_Q16_ONE - 1)
    );
    assert!(
        table
            .iter()
            .any(|case| case.energy_q16_16 == 56 * LINEAGE_Q16_ONE + 1)
    );
    for (index, case) in table.iter().enumerate() {
        assert!(state.set_promoter_energy_exact(case.energy_q16_16));
        assert!(state.promoter_evaluation.is_none());
        assert!(state.pending_promoter.is_none());
        assert_eq!(
            state.promoter_energy_q16_16, case.energy_q16_16,
            "exact Q16.16 value stored"
        );
        let PromoterSpec::Ready { query, left, right } =
            state.promoter_spec(fixture.snapshot.clone())
        else {
            panic!("spec");
        };
        assert_eq!(query.energy_q16_16, case.energy_q16_16);
        let request_id = 500 + index as u128;
        state.begin_promoter_request(
            request_id,
            fixture.snapshot.clone(),
            query.energy_q16_16,
            left,
            right,
        );
        let view = eval_at(
            &fixture,
            case.energy_q16_16,
            case.outcome_56,
            case.outcome_32,
        );
        view.validate().expect("synthetic truth-row view validates");
        assert!(state.apply_promoter_reply(request_id, view));
        assert_eq!(
            state.promoter_target_for_side(true).unwrap().outcome,
            case.outcome_56
        );
        assert_eq!(
            state.promoter_target_for_side(false).unwrap().outcome,
            case.outcome_32
        );
        let expected_56 = if case.energy_q16_16 >= fixture.expected_threshold_56_q16_16 {
            LineagePromoterOutcomeV1::Satisfied
        } else {
            LineagePromoterOutcomeV1::Unsatisfied
        };
        let expected_32 = if case.energy_q16_16 >= fixture.expected_threshold_32_q16_16 {
            LineagePromoterOutcomeV1::Satisfied
        } else {
            LineagePromoterOutcomeV1::Unsatisfied
        };
        assert_eq!(case.outcome_56, expected_56);
        assert_eq!(case.outcome_32, expected_32);
    }

    // Latest request wins: changing the slider invalidates an older reply.
    state.set_promoter_energy_exact(fixture.expected_energy_41_q16_16);
    let PromoterSpec::Ready { query, left, right } = state.promoter_spec(fixture.snapshot.clone())
    else {
        panic!("spec");
    };
    state.begin_promoter_request(
        600,
        fixture.snapshot.clone(),
        query.energy_q16_16,
        left.clone(),
        right.clone(),
    );
    state.set_promoter_energy_exact(32 * LINEAGE_Q16_ONE);
    assert!(state.pending_promoter.is_none());
    // Late reply for the old energy must be dropped.
    assert!(!state.apply_promoter_reply(600, fixture.promoter_evaluation.clone()));
    assert!(state.promoter_evaluation.is_none());
    assert!(state.promoter_request_needed);
    let PromoterSpec::Ready { query, left, right } = state.promoter_spec(fixture.snapshot.clone())
    else {
        panic!("spec");
    };
    state.begin_promoter_request(
        601,
        fixture.snapshot.clone(),
        query.energy_q16_16,
        left,
        right,
    );
    let view = eval_at(
        &fixture,
        query.energy_q16_16,
        LineagePromoterOutcomeV1::Unsatisfied,
        LineagePromoterOutcomeV1::Satisfied,
    );
    assert!(state.apply_promoter_reply(601, view));
    assert_eq!(
        state.promoter_target_for_side(true).unwrap().outcome,
        LineagePromoterOutcomeV1::Unsatisfied
    );
    assert_eq!(
        state.promoter_target_for_side(false).unwrap().outcome,
        LineagePromoterOutcomeV1::Satisfied
    );
}

#[test]
fn promoter_slider_keyboard_key_steps_and_swap_sides() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = state_with_journal(&fixture);
    apply_threshold_compare(&mut state, &fixture, 30);
    assert_eq!(state.promoter_energy_q16_16, 41 * LINEAGE_Q16_ONE);
    assert!(state.promoter_apply_key("right"));
    assert_eq!(state.promoter_energy_q16_16, 42 * LINEAGE_Q16_ONE);
    assert!(state.promoter_energy_user_set);
    assert!(state.promoter_apply_key("left"));
    assert_eq!(state.promoter_energy_q16_16, 41 * LINEAGE_Q16_ONE);
    assert!(state.promoter_apply_key("pageup"));
    assert_eq!(state.promoter_energy_q16_16, 45 * LINEAGE_Q16_ONE);
    assert!(state.promoter_apply_key("pagedown"));
    assert_eq!(state.promoter_energy_q16_16, 41 * LINEAGE_Q16_ONE);
    assert!(state.promoter_apply_key("home"));
    assert_eq!(state.promoter_energy_q16_16, state.promoter_min_q16_16);
    assert!(!state.promoter_apply_key("left"), "clamped at min");
    assert!(state.promoter_apply_key("end"));
    assert_eq!(state.promoter_energy_q16_16, state.promoter_max_q16_16);
    assert!(!state.promoter_apply_key("right"), "clamped at max");
    // Mouse fraction mapping snaps to whole Q16.16 units and stays in range.
    let slider = state.promoter_slider();
    let mid = slider.value_for_fraction(0.5);
    assert!(mid >= slider.min_q16_16 && mid <= slider.max_q16_16);
    assert_eq!(slider.value_for_fraction(-1.0), slider.min_q16_16);
    assert_eq!(slider.value_for_fraction(2.0), slider.max_q16_16);

    // Swapping A/B swaps the evaluated sides after the new reply.
    state.set_promoter_energy_exact(fixture.expected_energy_41_q16_16);
    let PromoterSpec::Ready { query, left, right } = state.promoter_spec(fixture.snapshot.clone())
    else {
        panic!("spec");
    };
    state.begin_promoter_request(
        700,
        fixture.snapshot.clone(),
        query.energy_q16_16,
        left,
        right,
    );
    assert!(state.apply_promoter_reply(700, fixture.promoter_evaluation.clone()));
    assert_eq!(
        state.promoter_target_for_side(true).unwrap().outcome,
        LineagePromoterOutcomeV1::Unsatisfied
    );
    assert_eq!(
        state.promoter_target_for_side(false).unwrap().outcome,
        LineagePromoterOutcomeV1::Satisfied
    );
    state.swap_anchors();
    assert!(state.promoter_evaluation.is_none());
    // The swapped comparison reply must arrive before the promoter spec exists.
    assert_eq!(
        state.promoter_spec(fixture.snapshot.clone()),
        PromoterSpec::Blocked(LineagePromoterBlocker::NeedComparison)
    );
    let CompareSpec::Ready { left, right, .. } =
        state.journal_compare_spec(fixture.snapshot.clone())
    else {
        panic!("swap spec");
    };
    let mut swapped_compare = fixture.compare_thresholds.clone();
    swapped_compare.left = left.clone();
    swapped_compare.right = right.clone();
    for row in &mut swapped_compare.genes {
        std::mem::swap(&mut row.promoter_left, &mut row.promoter_right);
    }
    state.begin_compare_request(
        702,
        fixture.snapshot.clone(),
        CompareSource::Journal,
        left,
        right,
        None,
        None,
    );
    assert!(state.apply_compare_reply(702, swapped_compare));
    state.set_promoter_energy_exact(fixture.expected_energy_41_q16_16);
    let PromoterSpec::Ready { query, left, right } = state.promoter_spec(fixture.snapshot.clone())
    else {
        panic!("swap promoter spec");
    };
    assert_eq!(query.targets[0].cell_id, Some(4));
    assert_eq!(query.targets[0].genome, fixture.genomes.threshold_32);
    assert_eq!(query.targets[1].cell_id, Some(3));
    assert_eq!(query.targets[1].genome, fixture.genomes.threshold_56);
    state.begin_promoter_request(
        701,
        fixture.snapshot.clone(),
        query.energy_q16_16,
        left,
        right,
    );
    let mut swapped_view = fixture.promoter_evaluation.clone();
    swapped_view.targets.swap(0, 1);
    assert!(state.apply_promoter_reply(701, swapped_view));
    assert_eq!(
        state.promoter_target_for_side(true).unwrap().outcome,
        LineagePromoterOutcomeV1::Satisfied
    );
    assert_eq!(
        state.promoter_target_for_side(false).unwrap().outcome,
        LineagePromoterOutcomeV1::Unsatisfied
    );
}

#[test]
fn promoter_composite_any_gene_active_missing_input_and_blockers_format() {
    let _ = shared_lineage_fixture_v1();
    let binary = LineagePromoterConditionV1 {
        source_kind: LineageConditionSourceKindV1::GeneActive,
        source_index: 1,
        op: LineageCompareOpV1::Eq,
        threshold_q16_16: LINEAGE_Q16_ONE,
    };
    assert_eq!(
        format_promoter_logic(Language::En, LineagePromoterLogicV1::All),
        "ALL"
    );
    assert_eq!(
        format_promoter_logic(Language::Ru, LineagePromoterLogicV1::Any),
        "ANY"
    );
    for lang in Language::ALL {
        let active = format_condition(lang, &binary);
        assert!(
            active.contains("GENE_ACTIVE#1") && active.contains('='),
            "{active}"
        );
        assert!(!active.contains("⟦missing:"));
        assert_eq!(
            format_input_origin(lang, LineageInputOriginV1::PlayerOverride),
            tr(lang, "lineage.origin.input.player")
        );
        assert_ne!(
            format_input_origin(lang, LineageInputOriginV1::Snapshot),
            format_input_origin(lang, LineageInputOriginV1::Missing)
        );
        assert!(reason_label(lang, LineageUnavailableReasonV1::MissingChannelInput).len() > 3);
        assert!(reason_label(lang, LineageUnavailableReasonV1::MissingGeneActivity).len() > 3);
        assert!(
            !format_condition(
                lang,
                &LineagePromoterConditionV1 {
                    source_kind: LineageConditionSourceKindV1::Channel,
                    source_index: 1,
                    op: LineageCompareOpV1::Gt,
                    threshold_q16_16: 32 * LINEAGE_Q16_ONE,
                }
            )
            .contains("⟦missing:")
        );
        for op in [
            LineageCompareOpV1::Lt,
            LineageCompareOpV1::Le,
            LineageCompareOpV1::Gt,
            LineageCompareOpV1::Ge,
            LineageCompareOpV1::Eq,
            LineageCompareOpV1::Ne,
        ] {
            assert!(!compare_op_symbol(op).is_empty());
        }
    }
    assert_eq!(compare_op_symbol(LineageCompareOpV1::Gt), ">");
    assert_eq!(compare_op_symbol(LineageCompareOpV1::Ge), "≥");
    // No promoter/blockers are reported per side without inventing a result.
    for blocker in [
        LineagePromoterBlocker::NeedComparison,
        LineagePromoterBlocker::NeedMoreData,
        LineagePromoterBlocker::GeneNotFound,
        LineagePromoterBlocker::NoPromoter {
            side: LineageGenomeSideV1::Right,
        },
        LineagePromoterBlocker::MissingGenome {
            side: LineageGenomeSideV1::Left,
        },
    ] {
        for lang in Language::ALL {
            let label = promoter_blocker_label(lang, &blocker);
            assert!(!label.contains("⟦missing:"));
        }
    }
    assert_ne!(
        promoter_blocker_label(
            Language::Ru,
            &LineagePromoterBlocker::NoPromoter {
                side: LineageGenomeSideV1::Left
            }
        ),
        promoter_blocker_label(
            Language::Ru,
            &LineagePromoterBlocker::NoPromoter {
                side: LineageGenomeSideV1::Right
            }
        )
    );
    // Unavailable target keeps its explicit reason.
    let target = LineagePromoterTargetResultV1 {
        genome: GenomeRefV1 {
            isa_version: 1,
            digest: vitagene_protocol::Digest::from_bytes([9; 32]),
        },
        cell_id: Some(1),
        gene_index: 2,
        gene_name: Some("DIVIDE".to_owned()),
        promoter: None,
        logic: Some(LineagePromoterLogicV1::Any),
        outcome: LineagePromoterOutcomeV1::Unavailable,
        unavailable_reason: Some(LineageUnavailableReasonV1::MissingGeneActivity),
        conditions: Vec::new(),
        inputs: Vec::new(),
    };
    assert!(target.validate().is_ok());
    assert_eq!(
        format_outcome(Language::Ru, target.outcome),
        "Условие недоступно"
    );
    assert!(
        reason_label(Language::En, target.unavailable_reason.unwrap())
            .to_lowercase()
            .contains("gene activity")
    );
}

// ---------------------------------------------------------------------------
// Localization and catalog coverage
// ---------------------------------------------------------------------------

#[test]
fn lineage_catalog_has_full_ru_en_parity_and_no_raw_markers() {
    catalog_parity_report().expect("catalog parity");
    let keys: Vec<&str> = CATALOG_EN
        .iter()
        .map(|(key, _)| *key)
        .filter(|key| key.starts_with("lineage."))
        .collect();
    assert!(
        keys.len() > 180,
        "expected a complete lineage catalog, got {}",
        keys.len()
    );
    for key in keys {
        let en = tr(Language::En, key);
        let ru = tr(Language::Ru, key);
        assert!(!en.contains("⟦missing:"), "{key}");
        assert!(!ru.contains("⟦missing:"), "{key}");
        assert!(!ru.contains("⟦EN fallback:"), "{key}");
        // Technical keys with identical values are allowed only for units/logic.
        if !key.starts_with("lineage.unit.")
            && !matches!(
                key,
                "lineage.logic.all"
                    | "lineage.logic.any"
                    | "lineage.count.lower_bound"
                    | "lineage.promoter.gene_active"
                    | "lineage.node.death_tick"
            )
        {
            assert_ne!(en, ru, "RU prose must be translated for {key}");
        }
    }
    // Placeholder arity stays identical between EN and RU.
    for (key, en) in CATALOG_EN
        .iter()
        .filter(|(key, _)| key.starts_with("lineage."))
    {
        let ru = tr(Language::Ru, key);
        assert_eq!(
            en.matches("{}").count(),
            ru.matches("{}").count(),
            "placeholder mismatch for {key}"
        );
    }
    assert_eq!(tr_fmt(Language::Ru, "lineage.unit.energy", &["41"]), "41 u");
    assert_eq!(
        tr_fmt(Language::En, "lineage.unit.biomass", &["19"]),
        "19 q"
    );
    assert_eq!(tr(Language::Ru, "lineage.unit.energy_suffix"), "u");
    assert!(tr(Language::Ru, "lineage.title").len() > 3);
    assert_ne!(
        tr(Language::En, "lineage.title"),
        tr(Language::Ru, "lineage.title")
    );
    assert!(!tr(Language::Ru, "lineage.promoter.not_division_note").contains("Sim"));
}

// ---------------------------------------------------------------------------
// Bridge: five v2.4 requests, typed replies, no world commands
// ---------------------------------------------------------------------------

#[derive(Default)]
struct RecordedSource {
    controls: Vec<String>,
    queries: Vec<String>,
}

struct ScriptedLineageSource {
    fixture: SharedLineageFixtureV1,
    record: Arc<Mutex<RecordedSource>>,
}

impl FrameSource for ScriptedLineageSource {
    fn label(&self) -> &'static str {
        "LINEAGE SCRIPTED TEST SOURCE"
    }

    fn apply_command(
        &mut self,
        command: SimCommandV1,
        _emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<SimReplyResultV1, SimErrorV1> {
        match &command {
            SimCommandV1::SubscribeFrames(cmd) => {
                cmd.validate().map_err(|error| SimErrorV1 {
                    code: SimErrorCode::InvalidPayload,
                    retryable: false,
                    detail: error.to_string(),
                })?;
                Ok(SimReplyResultV1::FrameSubscription(FrameSubscriptionV1 {
                    subscription_id: SubscriptionId(1),
                    frame_kind: FrameKindV1::Full,
                    max_rate_hz: cmd.max_rate_hz,
                }))
            }
            other => {
                self.record
                    .lock()
                    .unwrap()
                    .controls
                    .push(format!("{other:?}"));
                Err(SimErrorV1 {
                    code: SimErrorCode::InvalidState,
                    retryable: false,
                    detail: "control command not expected in read-only lineage test".to_owned(),
                })
            }
        }
    }

    fn poll(&mut self, _elapsed: Duration, _emit: &mut dyn FnMut(SourceOutput)) {}

    fn apply_v2_query(
        &mut self,
        _request_id: u128,
        payload: SimV2QueryPayloadV1,
        _mode: V2QueryMode,
        _emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<V2BridgeResult, V2BridgeError> {
        let mut record = self.record.lock().unwrap();
        let result = match payload {
            SimV2QueryPayloadV1::GetLineageMap(query) => {
                record
                    .queries
                    .push(format!("GetLineageMap cell={}", query.cell_id));
                let mut view = self.fixture.map.clone();
                view.snapshot = query.snapshot.clone();
                Ok(V2BridgeResult::LineageMap(Box::new(view)))
            }
            SimV2QueryPayloadV1::GetLineageJournal(query) => {
                record
                    .queries
                    .push(format!("GetLineageJournal focus={}", query.focus_cell_id));
                let mut view = self.fixture.journal.clone();
                view.snapshot = query.snapshot.clone();
                Ok(V2BridgeResult::LineageJournal(Box::new(view)))
            }
            SimV2QueryPayloadV1::CompareGenomes(query) => {
                record.queries.push("CompareGenomes".to_owned());
                let mut view =
                    if query.context.is_some() && query.left == self.fixture.genomes.founder {
                        self.fixture.compare_parent_child.clone()
                    } else {
                        self.fixture.compare_thresholds.clone()
                    };
                view.snapshot = query.snapshot.clone();
                view.left = query.left.clone();
                view.right = query.right.clone();
                Ok(V2BridgeResult::GenomeComparison(Box::new(view)))
            }
            SimV2QueryPayloadV1::EvaluatePromoters(query) => {
                record.queries.push(format!(
                    "EvaluatePromoters energy={} targets={}",
                    query.energy_q16_16,
                    query.targets.len()
                ));
                let mut view = self.fixture.promoter_evaluation.clone();
                view.snapshot = query.snapshot.clone();
                view.energy_q16_16 = query.energy_q16_16;
                Ok(V2BridgeResult::PromoterEvaluation(Box::new(view)))
            }
            SimV2QueryPayloadV1::GetLineageRelationship(query) => {
                record.queries.push(format!(
                    "GetLineageRelationship {} {}",
                    query.left_cell_id, query.right_cell_id
                ));
                let mut view = self.fixture.relationship_siblings.clone();
                view.snapshot = query.snapshot.clone();
                view.left_cell_id = query.left_cell_id;
                view.right_cell_id = query.right_cell_id;
                Ok(V2BridgeResult::LineageRelationship(Box::new(view)))
            }
            other => {
                record.queries.push("other".to_owned());
                let _ = other;
                Err(V2BridgeError::Sim(SimErrorV1 {
                    code: SimErrorCode::InvalidPayload,
                    retryable: false,
                    detail: "unsupported test payload".to_owned(),
                }))
            }
        };
        drop(record);
        result
    }
}

fn wait_for_results(bridge: &SimBridge, count: usize) -> Vec<V2Reply> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut replies = Vec::new();
    while replies.len() < count {
        replies.extend(bridge.take_v2_results());
        if replies.len() >= count {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {count} bridge replies, got {}",
            replies.len()
        );
        thread::sleep(Duration::from_millis(2));
    }
    replies
}

#[test]
fn bridge_sends_five_lineage_queries_and_maps_replies_without_world_commands() {
    let fixture = shared_lineage_fixture_v1();
    let record = Arc::new(Mutex::new(RecordedSource::default()));
    let source = ScriptedLineageSource {
        fixture: fixture.clone(),
        record: Arc::clone(&record),
    };
    let bridge = SimBridge::spawn(
        Box::new(source),
        BridgeConfig {
            frame_rate_hz: 30,
            command_queue_capacity: 64,
            repository_path: None,
        },
    );
    let id_map = bridge
        .v2_query_lineage_map(fixture.map_query.clone())
        .expect("map request");
    let id_journal = bridge
        .v2_query_lineage_journal(fixture.journal_query.clone())
        .expect("journal request");
    let id_compare = bridge
        .v2_compare_genomes(fixture.compare_thresholds_query.clone())
        .expect("compare request");
    let id_promoter = bridge
        .v2_evaluate_promoters(fixture.promoter_query.clone())
        .expect("promoter request");
    let id_relationship = bridge
        .v2_query_lineage_relationship(fixture.relationship_siblings_query.clone())
        .expect("relationship request");
    assert!(id_map < id_journal && id_journal < id_compare);
    assert!(id_compare < id_promoter && id_promoter < id_relationship);
    let replies = wait_for_results(&bridge, 5);
    let by_id = |id: u128| {
        replies
            .iter()
            .find(|reply| reply.request_id == id)
            .unwrap_or_else(|| panic!("missing reply {id}"))
    };
    match &by_id(id_map).result {
        Ok(V2BridgeResult::LineageMap(view)) => {
            let mut expected = fixture.map.clone();
            expected.snapshot = fixture.map_query.snapshot.clone();
            assert_eq!(view.as_ref(), &expected);
        }
        other => panic!("unexpected map reply: {other:?}"),
    }
    assert!(matches!(
        &by_id(id_journal).result,
        Ok(V2BridgeResult::LineageJournal(view)) if view.events.len() == 12
    ));
    assert!(matches!(
        &by_id(id_compare).result,
        Ok(V2BridgeResult::GenomeComparison(view)) if view.genes.len() == 3
    ));
    assert!(matches!(
        &by_id(id_promoter).result,
        Ok(V2BridgeResult::PromoterEvaluation(view)) if view.targets.len() == 2
    ));
    assert!(matches!(
        &by_id(id_relationship).result,
        Ok(V2BridgeResult::LineageRelationship(view))
            if view.kind == LineageRelationshipKindV1::Siblings
    ));
    // State correlation: the bridge requests were delivered as the exact
    // read-only payloads; the promoter check carried shared ENERGY and no
    // Play/Pause/Step/SetSpeed command was ever sent.
    let recorded = record.lock().unwrap();
    assert!(
        recorded.queries.iter().any(|q| q
            == &format!(
                "EvaluatePromoters energy={} targets=2",
                fixture.promoter_query.energy_q16_16
            )),
        "recorded: {:?}",
        recorded.queries
    );
    assert!(recorded.queries.iter().any(|q| q == "GetLineageMap cell=4"));
    assert!(
        recorded.controls.is_empty(),
        "no control commands: {:?}",
        recorded.controls
    );
    drop(recorded);
    drop(bridge);
}

// ---------------------------------------------------------------------------
// Production source must not use the shared test fixture
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// VIT-252 iter 2: review items 01–11 model coverage
// ---------------------------------------------------------------------------

fn sync_journal_compare(
    state: &mut LineageScreenState,
    snapshot: SnapshotRefV1,
    request_id: u128,
    view: LineageGenomeComparisonViewV1,
) -> bool {
    let CompareSpec::Ready {
        left,
        right,
        context,
        ..
    } = state.journal_compare_spec(snapshot.clone())
    else {
        return false;
    };
    let mut reply = view;
    reply.snapshot = snapshot.clone();
    reply.left = left.clone();
    reply.right = right.clone();
    state.begin_compare_request(
        request_id,
        snapshot,
        CompareSource::Journal,
        left,
        right,
        context,
        None,
    );
    state.apply_compare_reply(request_id, reply)
}

fn friendly_promoter(
    logic: LineagePromoterLogicV1,
    conditions: Vec<LineagePromoterConditionV1>,
) -> LineagePromoterV1 {
    LineagePromoterV1 { logic, conditions }
}

fn threshold_condition(op: LineageCompareOpV1, threshold_u: i32) -> LineagePromoterConditionV1 {
    LineagePromoterConditionV1 {
        source_kind: LineageConditionSourceKindV1::Channel,
        source_index: 1,
        op,
        threshold_q16_16: threshold_u.saturating_mul(LINEAGE_Q16_ONE),
    }
}

#[test]
fn review_01_single_compare_source_isolated_and_stale_replies_dropped() {
    let fixture = shared_lineage_fixture_v1();
    let snapshot = fixture.snapshot.clone();
    let mut state = state_with_journal(&fixture);
    apply_threshold_compare(&mut state, &fixture, 30);
    let CompareSpec::Ready {
        left,
        right,
        context,
        ..
    } = state.passport_compare_spec(snapshot.clone())
    else {
        panic!("passport spec");
    };
    state.begin_compare_request(
        40,
        snapshot.clone(),
        CompareSource::Passport,
        left,
        right,
        context,
        None,
    );
    assert!(state.apply_compare_reply(40, fixture.compare_parent_child.clone()));

    // Same selected gene index has different rows in the two sources. The
    // journal must read journal_compare only; passport only passport_compare.
    state.selected_gene = Some(0);
    let journal_row = state
        .selected_gene_row_for(CompareSource::Journal)
        .expect("journal row");
    let passport_row = state.selected_gene_row_for(CompareSource::Passport);
    assert_eq!(journal_row.kind, LineageGeneDiffKindV1::Modified);
    assert_eq!(
        passport_row.expect("passport row").kind,
        LineageGeneDiffKindV1::Identical
    );
    assert_eq!(
        state.selected_gene_row().map(|row| row.kind),
        Some(LineageGeneDiffKindV1::Identical)
    );

    // Changing pair immediately drops old conclusions and rejects the late
    // reply of the previous pair (request_id + source + snapshot + pair).
    state.begin_compare_request(
        50,
        snapshot.clone(),
        CompareSource::Journal,
        fixture.genomes.threshold_56.clone(),
        fixture.genomes.threshold_32.clone(),
        None,
        None,
    );
    state.pin_anchor('b', 6);
    assert!(state.journal_compare.is_none());
    assert!(state.pending_journal_compare.is_none());
    assert!(
        state
            .selected_gene_row_for(CompareSource::Journal)
            .is_none()
    );
    assert!(!state.apply_compare_reply(50, fixture.compare_thresholds.clone()));
    assert!(state.journal_compare.is_none());

    // Equal genomes for the new pair: zero differences everywhere.
    let mut equal = fixture.compare_identical.clone();
    equal.left = fixture.genomes.threshold_56.clone();
    equal.right = state.resolve_cell_genome(6).unwrap();
    assert!(sync_journal_compare(
        &mut state,
        snapshot.clone(),
        51,
        equal
    ));
    let view = state.journal_compare.as_ref().unwrap();
    assert_eq!(
        comparison_summary_line(Language::Ru, view),
        "Геномы совпадают"
    );
    assert!(view.genes.iter().all(|gene| !gene_row_changed(gene)));
    assert!(view.instructions.is_empty());

    // Swap A/B flips the direction of the one real replacement.
    state.pin_anchor('a', 3);
    state.pin_anchor('b', 4);
    assert!(sync_journal_compare(
        &mut state,
        snapshot.clone(),
        52,
        fixture.compare_thresholds.clone()
    ));
    let before = state.journal_compare.as_ref().unwrap().clone();
    state.swap_anchors();
    assert!(state.journal_compare.is_none());
    let CompareSpec::Ready { left, right, .. } = state.journal_compare_spec(snapshot.clone())
    else {
        panic!("swapped spec");
    };
    let mut swapped = fixture.compare_thresholds.clone();
    swapped.left = left.clone();
    swapped.right = right.clone();
    for row in &mut swapped.genes {
        std::mem::swap(&mut row.name_left, &mut row.name_right);
        std::mem::swap(&mut row.promoter_left, &mut row.promoter_right);
        std::mem::swap(
            &mut row.instruction_count_left,
            &mut row.instruction_count_right,
        );
    }
    for row in &mut swapped.instructions {
        std::mem::swap(&mut row.left_text, &mut row.right_text);
        std::mem::swap(&mut row.left_line, &mut row.right_line);
    }
    state.begin_compare_request(
        53,
        snapshot.clone(),
        CompareSource::Journal,
        left,
        right,
        None,
        None,
    );
    assert!(state.apply_compare_reply(53, swapped));
    let after = state.journal_compare.as_ref().unwrap();
    assert_eq!(after.left, before.right);
    assert_eq!(after.right, before.left);
    assert_eq!(after.instructions[0].left_text.as_deref(), Some("MOVE 4"));
    assert_eq!(after.instructions[0].right_text.as_deref(), Some("MOVE 1"));

    // Map selection clears passport comparison immediately, keeps journal pair
    // intact, and re-entering journal re-ensures a valid selected gene.
    state.set_mode(LineageMode::Map);
    state.select_cell(2);
    assert!(state.passport_compare.is_none());
    assert!(state.pending_passport_compare.is_none());
    assert!(state.journal_compare.is_some());
    assert_eq!(state.selected_gene, None);
    state.set_mode(LineageMode::Journal);
    assert!(state.selected_journal_gene().is_some());
}

#[test]
fn review_02_equal_missing_and_constitutive_promoters_both_targets() {
    let fixture = shared_lineage_fixture_v1();
    let snapshot = fixture.snapshot.clone();
    let mut state = state_with_journal(&fixture);
    state.pin_anchor('a', 3);
    state.pin_anchor('b', 4);

    // Same promoter on both sides (Breathe-like ANY LIGHT<0.1 OR ENERGY>=2400)
    // must remain available and evaluate both targets with one player ENERGY.
    let mut view = fixture.compare_thresholds.clone();
    let mut breathe = view
        .genes
        .iter()
        .find(|gene| gene.index == 2)
        .unwrap()
        .clone();
    breathe.name_left = Some("Breathe".to_owned());
    breathe.name_right = Some("Breathe".to_owned());
    breathe.promoter_changed = false;
    let shared = friendly_promoter(
        LineagePromoterLogicV1::Any,
        vec![
            LineagePromoterConditionV1 {
                source_kind: LineageConditionSourceKindV1::Channel,
                source_index: 2,
                op: LineageCompareOpV1::Lt,
                threshold_q16_16: LINEAGE_Q16_ONE / 10,
            },
            threshold_condition(LineageCompareOpV1::Ge, 2400),
        ],
    );
    breathe.promoter_left = Some(shared.clone());
    breathe.promoter_right = Some(shared.clone());
    view.genes = vec![breathe];
    view.instructions.clear();
    assert!(sync_journal_compare(&mut state, snapshot.clone(), 60, view));
    state.select_gene(2);
    state.ensure_promoter_energy();
    assert_eq!(state.promoter_blocker, None);
    assert!(
        state.promoter_min_q16_16 <= 41 * LINEAGE_Q16_ONE
            && state.promoter_max_q16_16 >= 2400 * LINEAGE_Q16_ONE
    );
    assert!(state.set_promoter_energy(41 * LINEAGE_Q16_ONE));
    let PromoterSpec::Ready { query, left, right } = state.promoter_spec(snapshot.clone()) else {
        panic!("equal promoters must still evaluate");
    };
    assert_eq!(query.targets.len(), 2);
    assert_eq!(query.energy_q16_16, 41 * LINEAGE_Q16_ONE);
    assert_eq!(query.targets[0].cell_id, Some(3));
    assert_eq!(query.targets[1].cell_id, Some(4));
    assert_eq!(query.targets[0].gene_index, 2);
    assert_eq!(query.targets[1].gene_index, 2);
    let mut evaluation = fixture.promoter_evaluation.clone();
    evaluation.snapshot = snapshot.clone();
    evaluation.energy_q16_16 = query.energy_q16_16;
    let condition_energy = LineagePromoterConditionEvaluationV1 {
        condition: threshold_condition(LineageCompareOpV1::Ge, 2400),
        outcome: LineageTruthV1::False,
        value_q16_16: Some(41 * LINEAGE_Q16_ONE),
        origin: LineageInputOriginV1::PlayerOverride,
        unavailable_reason: None,
    };
    let condition_light = LineagePromoterConditionEvaluationV1 {
        condition: LineagePromoterConditionV1 {
            source_kind: LineageConditionSourceKindV1::Channel,
            source_index: 2,
            op: LineageCompareOpV1::Lt,
            threshold_q16_16: LINEAGE_Q16_ONE / 10,
        },
        outcome: LineageTruthV1::Unknown,
        value_q16_16: None,
        origin: LineageInputOriginV1::Missing,
        unavailable_reason: Some(LineageUnavailableReasonV1::MissingChannelInput),
    };
    for (index, target) in evaluation.targets.iter_mut().enumerate() {
        target.genome = query.targets[index].genome.clone();
        target.cell_id = Some(index as u64 + 3);
        target.gene_index = 2;
        target.promoter = Some(shared.clone());
        target.logic = Some(LineagePromoterLogicV1::Any);
        target.outcome = LineagePromoterOutcomeV1::Unavailable;
        target.unavailable_reason = Some(LineageUnavailableReasonV1::MissingChannelInput);
        target.conditions = vec![condition_light.clone(), condition_energy.clone()];
        target.inputs = vec![
            LineagePromoterInputV1 {
                source_kind: LineageConditionSourceKindV1::Channel,
                source_index: 2,
                value_q16_16: None,
                origin: LineageInputOriginV1::Missing,
                unavailable_reason: Some(LineageUnavailableReasonV1::MissingChannelInput),
            },
            LineagePromoterInputV1 {
                source_kind: LineageConditionSourceKindV1::Channel,
                source_index: 1,
                value_q16_16: Some(41 * LINEAGE_Q16_ONE),
                origin: LineageInputOriginV1::PlayerOverride,
                unavailable_reason: None,
            },
        ];
    }
    assert!(evaluation.validate().is_ok());
    state.begin_promoter_request(
        61,
        snapshot.clone(),
        query.energy_q16_16,
        left.clone(),
        right.clone(),
    );
    assert!(state.apply_promoter_reply(61, evaluation));
    for side_left in [true, false] {
        let target = state.promoter_target_for_side(side_left).unwrap();
        assert_eq!(target.outcome, LineagePromoterOutcomeV1::Unavailable);
        assert_eq!(
            target.unavailable_reason,
            Some(LineageUnavailableReasonV1::MissingChannelInput)
        );
        assert!(target.conditions.iter().any(|condition| {
            condition.origin == LineageInputOriginV1::PlayerOverride
                && condition.condition.source_index == 1
                && condition.outcome == LineageTruthV1::False
        }));
        assert!(target.conditions.iter().any(|condition| {
            condition.origin == LineageInputOriginV1::Missing
                && condition.condition.source_index == 2
                && condition.unavailable_reason
                    == Some(LineageUnavailableReasonV1::MissingChannelInput)
        }));
    }

    // Constitutive promoter (Some with zero conditions) is valid, not "no promoter".
    let mut constitutive = state.journal_compare.as_ref().unwrap().clone();
    let mut empty_gene = constitutive.genes[0].clone();
    empty_gene.promoter_left = Some(LineagePromoterV1 {
        logic: LineagePromoterLogicV1::Any,
        conditions: Vec::new(),
    });
    empty_gene.promoter_right = empty_gene.promoter_left.clone();
    constitutive.genes = vec![empty_gene];
    let constitutive_gene = constitutive.genes[0].index;
    assert!(sync_journal_compare(
        &mut state,
        snapshot.clone(),
        62,
        constitutive
    ));
    state.select_gene(constitutive_gene);
    state.ensure_promoter_energy();
    assert_eq!(state.promoter_blocker, None);
    assert!(matches!(
        state.promoter_spec(snapshot.clone()),
        PromoterSpec::Ready { ref query, .. } if query.targets.len() == 2
    ));

    // Gene absent on one side (promoter_left = None) is still distinguishable
    // and does not silently turn into a missing-promoter blocker.
    let mut absent = state.journal_compare.as_ref().unwrap().clone();
    let mut absent_gene = absent.genes[0].clone();
    absent_gene.promoter_left = None;
    absent_gene.promoter_right = Some(shared);
    absent.genes = vec![absent_gene];
    assert!(sync_journal_compare(
        &mut state,
        snapshot.clone(),
        63,
        absent
    ));
    state.ensure_promoter_energy();
    assert_eq!(state.promoter_blocker, None);
    assert!(matches!(
        state.promoter_spec(snapshot),
        PromoterSpec::Ready { ref query, .. } if query.targets.len() == 2
    ));
}

#[test]
fn review_03_head_generation_bounded_retries_and_explicit_pause_open() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = state_with_map(&fixture);
    let return_point = return_point(LineageEntryOrigin::Inspector);
    state.open(fixture_key(&fixture), 4, return_point.clone());
    assert!(state.head_request_needed);
    assert!(state.map.is_none());
    state.begin_head_request(70);
    let mut head = fixture.snapshot.clone();
    head.tick = 601;
    head.revision += 7;
    assert!(
        !state.apply_head_reply(71, head.clone()),
        "wrong request id"
    );
    assert!(state.apply_head_reply(70, head.clone()));
    assert_eq!(state.generation_snapshot, Some(head.clone()));
    assert_eq!(state.active_snapshot, Some(head.clone()));
    assert!(state.map_request_needed);
    assert!(!state.head_request_needed);

    // Selection/anchors are preserved while a stale generation restarts.
    state.anchor_a = Some(3);
    state.anchor_b = Some(4);
    state.selected_gene = Some(2);
    for attempt in 1..=LINEAGE_HEAD_MAX_ATTEMPTS {
        state.note_stale_generation("core:StaleSnapshot".to_owned());
        assert!(state.map.is_none());
        assert!(state.active_snapshot.is_none());
        assert!(state.generation_snapshot.is_none());
        assert_eq!(state.head_attempts, attempt);
        assert_eq!(state.focus_cell_id, Some(4));
        assert_eq!(state.anchor_a, Some(3));
        assert_eq!(state.anchor_b, Some(4));
        assert_eq!(state.return_point.as_ref(), Some(&return_point));
        assert!(!state.pause_and_open_requested, "never auto-pauses");
    }
    // Exhausted after the bounded retry budget: explicit action available.
    state.note_stale_generation("core:StaleSnapshot".to_owned());
    assert!(state.head_exhausted);
    assert!(state.generation_exhausted());
    assert!(!state.head_request_needed);
    assert_eq!(state.map_state, LineageLoadState::Error);
    assert_eq!(state.anchor_a, Some(3));
    assert_eq!(state.anchor_b, Some(4));

    // Explicit player action resets the budget and keeps context.
    state.prepare_pause_and_open();
    assert!(state.pause_and_open_requested);
    assert!(state.begin_paused_generation());
    assert_eq!(state.head_attempts, 0);
    assert!(!state.head_exhausted);
    assert!(state.head_request_needed);
    assert_eq!(state.focus_cell_id, Some(4));
    assert_eq!(state.anchor_a, Some(3));
    assert_eq!(state.selected_gene, Some(2));
    assert_eq!(state.return_point.as_ref(), Some(&return_point));

    // A stale token in the head reply is rejected (strict snapshot contract).
    state.begin_head_request(72);
    let mut bad = head.clone();
    bad.snapshot_token = Some(vec![1, 2, 3]);
    assert!(!state.apply_head_reply(72, bad));
    assert!(state.head_request_needed);
}

#[test]
fn review_05_fit_all_centers_complete_bbox_and_fit_focus_centers_cell() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = state_with_map(&fixture);
    let layout = state.layout();
    assert_eq!(layout.nodes.len(), 8, "control family has eight nodes");
    for (vw, vh) in [
        (820.0f32, 333.0f32),
        (840.0, 320.0),
        (930.0, 383.0),
        (1260.0, 460.0),
        (820.0, 280.0),
    ] {
        state.fit_map_to_viewport(vw, vh, &layout);
        // A fit redistributes columns for this viewport. Test the rendered layout.
        let layout = state.layout();
        let (cx0, cy0) = state.world_to_screen(layout.min_x, layout.min_y);
        let (cx1, cy1) = state.world_to_screen(layout.max_x, layout.max_y);
        assert!(
            cx0 >= 0.0 && cy0 >= 0.0 && cx1 <= vw && cy1 <= vh,
            "all visual bounds must fit at {vw}x{vh}: ({cx0},{cy0})..({cx1},{cy1}), zoom {}",
            state.zoom
        );
        assert!(
            (cx0 + cx1) * 0.5 > vw * 0.5 - 4.0 && (cx0 + cx1) * 0.5 < vw * 0.5 + 4.0,
            "tree bbox centered horizontally at {vw}x{vh}"
        );
        assert!(
            (cy0 + cy1) * 0.5 > vh * 0.5 - 4.0 && (cy0 + cy1) * 0.5 < vh * 0.5 + 4.0,
            "tree bbox centered vertically at {vw}x{vh}"
        );
        for node in &layout.nodes {
            let (nx0, ny0) = state.world_to_screen(node.x - node.radius, node.y - node.radius);
            let (nx1, ny1) = state.world_to_screen(node.x + node.radius, node.y + node.radius);
            let (lx0, ly0) = state.world_to_screen(node.label_rect.x, node.label_rect.y);
            let (lx1, ly1) = state.world_to_screen(
                node.label_rect.x + node.label_rect.w,
                node.label_rect.y + node.label_rect.h,
            );
            for (x, y) in [(nx0, ny0), (nx1, ny1), (lx0, ly0), (lx1, ly1)] {
                assert!(
                    x >= -0.5 && y >= -0.5 && x <= vw + 0.5 && y <= vh + 0.5,
                    "node #{} decoration outside {vw}x{vh}: ({x},{y})",
                    node.cell_id
                );
            }
        }
        // "To focus" centers the selected node independently of tree bbox.
        state.center_on_focus(vw, vh);
        let focus = layout.node(4).unwrap();
        let (sx, sy) = state.world_to_screen(focus.x, focus.y);
        assert!((sx - vw * 0.5).abs() < 0.1);
        assert!((sy - vh * 0.5).abs() < 0.1);
    }
}

#[test]
fn review_06_death_marker_is_distinct_from_branch_extinction_and_unknown_fate() {
    let fixture = shared_lineage_fixture_v1();
    let mut map = fixture.map.clone();
    let branch_alive = 100u64;
    let branch_extinct = 200u64;
    let branch_unknown = 300u64;
    for node in &mut map.nodes {
        match node.cell_id {
            4 => {
                node.status = LineageLifeStatusV1::Dead;
                node.death_tick = Some(1118);
                node.branch_id = Some(branch_alive);
            }
            5 => {
                node.status = LineageLifeStatusV1::Dead;
                node.death_tick = Some(810);
                node.branch_id = Some(branch_extinct);
            }
            3 => {
                node.branch_id = Some(branch_unknown);
            }
            8 => {
                node.branch_id = Some(branch_alive);
            }
            _ => {}
        }
    }
    map.branches = vec![
        LineageBranchV1 {
            branch_id: branch_alive,
            lane: 1,
            root_cell_id: Some(4),
            fate: LineageBranchFateV1::Alive,
            fate_confirmed: true,
            cells_known: 2,
            living_cells: LineageCountV1::exact(1),
        },
        LineageBranchV1 {
            branch_id: branch_extinct,
            lane: 2,
            root_cell_id: Some(5),
            fate: LineageBranchFateV1::Extinct,
            fate_confirmed: true,
            cells_known: 1,
            living_cells: LineageCountV1::exact(0),
        },
        LineageBranchV1 {
            branch_id: branch_unknown,
            lane: 3,
            root_cell_id: Some(3),
            fate: LineageBranchFateV1::Unknown,
            fate_confirmed: false,
            cells_known: 2,
            living_cells: LineageCountV1::unknown(),
        },
    ];
    map.branches.sort_by_key(|branch| branch.branch_id);
    map.passport.status = LineageLifeStatusV1::Dead;
    map.passport.death_tick = Some(1118);
    map.passport.branch_fate = LineageBranchFateV1::Alive;
    map.passport.branch_fate_confirmed = true;
    let mut state = LineageScreenState::default();
    state.open(
        fixture_key(&fixture),
        4,
        return_point(LineageEntryOrigin::Inspector),
    );
    state.begin_map_request(80, fixture.snapshot.clone(), 4, None, MapMergeKind::Fresh);
    assert!(state.apply_map_reply(80, map));
    let layout = state.layout();
    let node4 = layout.node(4).unwrap();
    assert!(node4.dead);
    assert_eq!(node4.death_tick, Some(1118));
    assert_eq!(node4.branch_fate, Some(LineageBranchFateV1::Alive));
    assert!(!node4.branch_end, "dead #24 still has a living child line");
    let node5 = layout.node(5).unwrap();
    assert!(node5.dead);
    assert_eq!(node5.death_tick, Some(810));
    assert_eq!(node5.branch_fate, Some(LineageBranchFateV1::Extinct));
    assert!(node5.branch_fate_confirmed);
    assert!(node5.branch_end, "extinct branch ends at #66 leaf");
    let node8 = layout.node(8).unwrap();
    assert!(node8.branch_end);
    assert_eq!(
        node8.branch_fate,
        Some(LineageBranchFateV1::Alive),
        "default branches stay alive"
    );
    // Passport branch fate is independent from the cell's own death.
    let passport = state.focus_passport().unwrap();
    assert_eq!(passport.status, LineageLifeStatusV1::Dead);
    assert_eq!(passport.branch_fate, LineageBranchFateV1::Alive);
    // Branch summary distinguishes confirmed extinct vs unknown/unconfirmed.
    let summary = branch_summary(Language::Ru, &state.map.as_ref().unwrap().branches);
    assert!(summary.contains("угасших") || summary.contains("угасшая"));
}

#[test]
fn review_07_selection_keeps_branch_colour_and_mutation_marker_off_badges() {
    let fixture = shared_lineage_fixture_v1();
    let state = state_with_map(&fixture);
    let layout = state.layout();
    // Consecutive-node mutation marker sits on the incoming birth edge, not
    // in the A/B portrait badge corners.
    let parent = layout.node(2).unwrap();
    let child = layout.node(3).unwrap();
    assert!(
        child.mutation || parent.mutation,
        "fixture has mutation markers"
    );
    for node in layout.nodes.iter().filter(|node| node.mutation) {
        let (mx, my) = node.mutation_point.expect("mutation point");
        let dist = ((mx - node.x).powi(2) + (my - node.y).powi(2)).sqrt();
        assert!(
            dist > node.radius + 12.0,
            "mutation marker #{} must not overlap portrait badges (dist {dist})",
            node.cell_id
        );
    }
    // Edge styling keeps branch colour when the edge/path is selected; only
    // thickness changes.
    let edge = layout
        .edges
        .iter()
        .find(|edge| edge.kind == LineageRelationKindV1::Birth && edge.on_path)
        .expect("focus path edge");
    let branch_id = layout.node(edge.to).and_then(|node| node.branch_id);
    let lane = layout
        .node(edge.to)
        .map(|node| node.branch_lane)
        .unwrap_or(0);
    let expected_colour = branch_color(branch_id, lane);
    let (selected_colour, selected_width) =
        crate::lineage_explorer_ui::edge_color_width_for_test(edge, branch_id, lane);
    assert_eq!(selected_colour, expected_colour);
    let mut off_path = edge.clone();
    off_path.on_path = false;
    let (off_colour, off_width) =
        crate::lineage_explorer_ui::edge_color_width_for_test(&off_path, branch_id, lane);
    assert_eq!(off_colour, expected_colour);
    assert!(selected_width > off_width);
}

#[test]
fn review_08_mutation_headline_replacement_explanation_and_ops() {
    let fixture = shared_lineage_fixture_v1();
    let snapshot = fixture.snapshot.clone();
    let mut state = state_with_map(&fixture);
    let template = fixture.map.nodes[0].clone();
    let mut n24 = template.clone();
    n24.cell_id = 24;
    n24.genome = Some(fixture.genomes.threshold_56.clone());
    n24.birth_genome = n24.genome.clone();
    let mut n66 = template.clone();
    n66.cell_id = 66;
    n66.genome = Some(fixture.genomes.threshold_32.clone());
    n66.birth_genome = n66.genome.clone();
    state.map_nodes.insert(24, n24);
    state.map_nodes.insert(66, n66);
    state.pin_anchor('a', 24);
    state.pin_anchor('b', 66);
    let mut view = fixture.compare_thresholds.clone();
    view.provenance = LineageCompareProvenanceV1 {
        event_id: Some(388),
        event_kind: Some(LineageEventKindV1::Mutation),
        event_tick: Some(388),
        confirmed: true,
    };
    let shared = friendly_promoter(
        LineagePromoterLogicV1::Any,
        vec![
            LineagePromoterConditionV1 {
                source_kind: LineageConditionSourceKindV1::Channel,
                source_index: 2,
                op: LineageCompareOpV1::Lt,
                threshold_q16_16: LINEAGE_Q16_ONE / 10,
            },
            threshold_condition(LineageCompareOpV1::Ge, 2400),
        ],
    );
    let mut breathe = view.genes[0].clone();
    breathe.index = 3;
    breathe.kind = LineageGeneDiffKindV1::Modified;
    breathe.name_left = Some("Breathe".to_owned());
    breathe.name_right = Some("Breathe".to_owned());
    breathe.promoter_changed = false;
    breathe.promoter_left = Some(shared.clone());
    breathe.promoter_right = Some(shared);
    breathe.instruction_diff_count = 1;
    breathe.instruction_count_left = Some(1);
    breathe.instruction_count_right = Some(1);
    view.genes = vec![breathe];
    view.instructions = vec![LineageInstructionDiffV1 {
        gene_index: 3,
        gene_name_left: Some("Breathe".to_owned()),
        gene_name_right: Some("Breathe".to_owned()),
        pc: 0,
        kind: LineageWordDiffKindV1::Replaced,
        left_word: Some(1),
        right_word: Some(2),
        left_text: Some("CONVERT R0, ENERGY, NUTRIENTS".to_owned()),
        right_text: Some("CMP R15, R6".to_owned()),
        left_line: Some(2),
        right_line: Some(2),
        left_context: vec!["GENE Breathe".to_owned()],
        right_context: vec!["GENE Breathe".to_owned()],
    }];
    assert!(sync_journal_compare(&mut state, snapshot.clone(), 81, view));
    state.select_gene(3);
    let view = state.journal_compare.as_ref().unwrap();
    assert_eq!(
        state
            .mutation_headline(Language::Ru, CompareSource::Journal)
            .as_deref(),
        Some("#24 → #66 · тик 388 · Breathe")
    );
    assert_eq!(
        state
            .mutation_headline(Language::En, CompareSource::Journal)
            .as_deref(),
        Some("#24 → #66 · tick 388 · Breathe")
    );
    let ru = explain_mutation_essence(Language::Ru, view, Some(3), None);
    assert!(ru.contains("преобразования веществ"), "{ru}");
    assert!(ru.contains("сравнения двух регистров"), "{ru}");
    assert!(ru.contains("Условие включения сохранилось"), "{ru}");
    assert!(!ru.contains("полезн") && !ru.contains("погиб"), "{ru}");
    let en = explain_mutation_essence(Language::En, view, Some(3), None);
    assert!(en.contains("substance conversion"), "{en}");
    assert!(en.contains("comparison of two registers"), "{en}");
    assert!(en.contains("stayed the same"), "{en}");
    assert_eq!(
        gene_replacement_ops(view, 3),
        Some(("CONVERT".to_owned(), "CMP".to_owned()))
    );
    // Identical gene has no replacement ops and keeps the honest note.
    let identical = fixture.compare_identical.clone();
    assert!(gene_replacement_ops(&identical, identical.genes[0].index).is_none());
}

#[test]
fn review_09_journal_git_track_is_continuous_and_connects_forks_deaths() {
    let fixture = shared_lineage_fixture_v1();
    let events = &fixture.journal.events;
    let branches = &fixture.journal.branches;
    let track = build_journal_track(events, branches);
    assert_eq!(track.len(), events.len());
    // Continuous lanes: every lane leaving a row enters the next row.
    for pair in track.windows(2) {
        for lane in &pair[0].lanes_after {
            assert!(
                pair[1].lanes_before.contains(lane) || pair[1].lane == *lane,
                "lane {lane} appears broken between event {} and {}",
                pair[0].event_id,
                pair[1].event_id
            );
        }
    }
    // Confirmed fork from parent lane to child lane at the mutation birth.
    let fork = track
        .iter()
        .find(|row| row.event_id == 3)
        .expect("mutation #7 row");
    assert_eq!((fork.cell_id, fork.lane), (7, 4));
    assert_eq!(fork.fork_from, Some((0, 4)));
    assert_eq!(fork.dot, JournalTrackDot::Birth);
    // Death row terminates its lane with the death dot/cap.
    let death = track
        .iter()
        .find(|row| row.event_id == 9)
        .expect("death row");
    assert_eq!(death.dot, JournalTrackDot::Death);
    assert!(death.lanes_before.contains(&4));
    assert!(!death.lanes_after.contains(&4));
    assert!(death.ends_lane);
    // Synthetic #24 -> #66 branch (Breathe): the lane starts on the parent
    // row, runs continuously through unrelated intermediate rows (#36/#42)
    // and reaches the birth and later death row on the same lane, even though
    // lane 1 has no events on those intermediate rows.
    let parent = events
        .iter()
        .find(|event| event.cell_id == 1)
        .unwrap()
        .clone();
    let mut intermediate_a = parent.clone();
    intermediate_a.event_id = 900;
    intermediate_a.tick = 100;
    intermediate_a.cell_id = 36;
    intermediate_a.kind = LineageEventKindV1::BirthUnchanged;
    intermediate_a.related_cell_id = None;
    intermediate_a.lane = 0;
    let mut intermediate_b = intermediate_a.clone();
    intermediate_b.event_id = 901;
    intermediate_b.tick = 200;
    intermediate_b.cell_id = 42;
    let mut birth = events
        .iter()
        .find(|event| event.kind == LineageEventKindV1::BirthUnchanged)
        .unwrap()
        .clone();
    birth.event_id = 902;
    birth.tick = 388;
    birth.kind = LineageEventKindV1::Mutation;
    birth.cell_id = 66;
    birth.related_cell_id = Some(1);
    birth.branch_id = Some(66);
    birth.lane = 1;
    let mut intermediate_c = intermediate_a.clone();
    intermediate_c.event_id = 903;
    intermediate_c.tick = 500;
    intermediate_c.cell_id = 36;
    let mut death66 = birth.clone();
    death66.event_id = 904;
    death66.tick = 810;
    death66.kind = LineageEventKindV1::Death;
    death66.related_cell_id = None;
    let synthetic_events = vec![
        parent.clone(),
        intermediate_a,
        intermediate_b,
        birth.clone(),
        intermediate_c,
        death66,
    ];
    let mut branch66 = branches.first().cloned().unwrap();
    branch66.branch_id = 66;
    branch66.lane = 1;
    branch66.fate = LineageBranchFateV1::Extinct;
    branch66.fate_confirmed = true;
    let synthetic_track = build_journal_track(&synthetic_events, &[branch66.clone()]);
    assert_eq!(synthetic_track.len(), synthetic_events.len());
    // Fork curve originates at the parent row, not as an isolated child arc.
    assert!(
        synthetic_track[0].fork_out.contains(&(0, 1)),
        "parent row must carry the fork curve: {:?}",
        synthetic_track[0]
    );
    assert!(!synthetic_track[0].lanes_before.contains(&1));
    assert!(synthetic_track[0].lanes_after.contains(&1));
    for (index, row) in synthetic_track.iter().enumerate().skip(1) {
        assert!(
            row.lanes_before.contains(&1),
            "lane 1 must pass through row {index}: {row:?}"
        );
    }
    for (index, row) in synthetic_track.iter().take(5).enumerate() {
        assert!(
            row.lanes_after.contains(&1),
            "lane 1 must continue after row {index}: {row:?}"
        );
    }
    assert_eq!(synthetic_track[3].fork_from, Some((0, 1)));
    assert!(
        !synthetic_track[3].fork_from_inline,
        "child row must not draw a second isolated arc"
    );
    assert_eq!(synthetic_track[5].dot, JournalTrackDot::Death);
    assert!(synthetic_track[5].ends_lane);
    assert!(synthetic_track[5].branch_extinct_confirmed);
    // Loading more pages keeps the same continuous parent -> birth -> death
    // spans (the track is rebuilt over all loaded events).
    let first_page_track = build_journal_track(&synthetic_events[..4], &[branch66.clone()]);
    assert!(first_page_track[0].fork_out.contains(&(0, 1)));
    assert!(first_page_track[3].lanes_before.contains(&1));
    let loaded_more_track = build_journal_track(&synthetic_events, &[branch66]);
    assert!(
        loaded_more_track[3].lanes_after.contains(&1),
        "birth keeps its lane after death page is appended"
    );
    assert!(loaded_more_track[4].lanes_before.contains(&1));
}

#[test]
fn review_10_energy_selection_ticks_and_division_child_links() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = state_with_map(&fixture);
    let chart = state.energy_chart().unwrap();
    assert_eq!(chart.points.len(), 7);
    assert_eq!(state.energy_step_selection(1), Some(0));
    assert_eq!(state.energy_step_selection(1), Some(1));
    assert_eq!(state.energy_step_selection(-1), Some(0));
    assert_eq!(state.energy_select_endpoint(true), Some(6));
    assert_eq!(state.energy_select_endpoint(false), Some(0));
    let last = chart.points.last().unwrap();
    assert_eq!(state.energy_point_for_x(last.x_norm), Some(6));
    let (idx, active) = state.energy_active_point().unwrap();
    assert_eq!(idx, 0);
    assert_eq!(active.tick, chart.points[0].tick);
    assert!(active.biomass_q16_16.is_some());
    let marker = state
        .energy_division_for_tick(6000)
        .expect("division marker");
    assert_eq!(marker.child_cell_id, Some(5));
    assert!(state.energy_division_for_tick(123).is_none());
    // Passport measurement tick and chart sample tick are separately stored.
    let mut map = fixture.map.clone();
    map.energy.samples = vec![
        LineageEnergySampleV1 {
            tick: 1860,
            energy_q16_16: 1224 * LINEAGE_Q16_ONE + 18_000,
            biomass_q16_16: Some(16 * LINEAGE_Q16_ONE),
            segment: 0,
        },
        LineageEnergySampleV1 {
            tick: 1861,
            energy_q16_16: 1223 * LINEAGE_Q16_ONE,
            biomass_q16_16: None,
            segment: 0,
        },
    ];
    map.passport.status = LineageLifeStatusV1::Dead;
    map.passport.measured_at_tick = Some(1862);
    map.passport.energy_q16_16 = Some(1212 * LINEAGE_Q16_ONE + 17_700);
    let chart = EnergyChartModel::from_series(&map.energy, Some(&map.passport));
    assert_eq!(chart.points.last().unwrap().tick, 1861);
    assert_eq!(chart.last_known_tick, Some(1861));
    assert_ne!(
        map.passport.measured_at_tick,
        Some(chart.points.last().unwrap().tick)
    );
}

#[test]
fn review_11_plurals_counts_founder_and_scoped_completeness() {
    assert_eq!(
        family_summary(Language::Ru, 8, 2, 0),
        "8 клеток · 2 ветви · угасло ветвей: 0"
    );
    assert_eq!(
        family_summary(Language::Ru, 1, 1, 1),
        "1 клетка · 1 ветвь · угасло ветвей: 1"
    );
    assert_eq!(
        family_summary(Language::Ru, 5, 5, 2),
        "5 клеток · 5 ветвей · угасло ветвей: 2"
    );
    assert_eq!(
        family_summary(Language::En, 8, 2, 0),
        "8 cells · 2 branches · 0 extinct"
    );
    assert_eq!(
        plural_form(Language::Ru, 1, "ветвь", "ветви", "ветвей"),
        "ветвь"
    );
    assert_eq!(
        plural_form(Language::Ru, 2, "ветвь", "ветви", "ветвей"),
        "ветви"
    );
    assert_eq!(
        plural_form(Language::Ru, 5, "ветвь", "ветви", "ветвей"),
        "ветвей"
    );
    assert_eq!(
        paired_count_summary(
            Language::Ru,
            &LineageCountV1::exact(3),
            &LineageCountV1::exact(1),
            true
        ),
        "Дети · 3, жив 1"
    );
    assert_eq!(
        paired_count_summary(
            Language::Ru,
            &LineageCountV1::exact(7),
            &LineageCountV1::exact(4),
            false
        ),
        "Все потомки · 7, живы 4"
    );
    // Correct forms for 0, 2-4, 5+ and English parity.
    assert_eq!(
        paired_count_summary(
            Language::Ru,
            &LineageCountV1::exact(0),
            &LineageCountV1::exact(0),
            true
        ),
        "Дети · 0"
    );
    assert_eq!(
        paired_count_summary(
            Language::Ru,
            &LineageCountV1::exact(3),
            &LineageCountV1::exact(0),
            true
        ),
        "Дети · 3, живых 0"
    );
    assert_eq!(
        paired_count_summary(
            Language::Ru,
            &LineageCountV1::exact(5),
            &LineageCountV1::exact(2),
            true
        ),
        "Дети · 5, живы 2"
    );
    assert_eq!(
        paired_count_summary(
            Language::Ru,
            &LineageCountV1::exact(8),
            &LineageCountV1::exact(5),
            false
        ),
        "Все потомки · 8, живых 5"
    );
    assert_eq!(
        paired_count_summary(
            Language::Ru,
            &LineageCountV1::exact(15),
            &LineageCountV1::exact(11),
            false
        ),
        "Все потомки · 15, живых 11"
    );
    assert_eq!(
        paired_count_summary(
            Language::En,
            &LineageCountV1::exact(0),
            &LineageCountV1::exact(0),
            true
        ),
        "Children · 0"
    );
    assert_eq!(
        paired_count_summary(
            Language::En,
            &LineageCountV1::exact(3),
            &LineageCountV1::exact(1),
            true
        ),
        "Children · 3, 1 alive"
    );
    // Gene-caption essence avoids repeating raw counters.
    let instruction_change = LineageProgramChangeV1 {
        kind: LineageProgramChangeKindV1::InstructionChanged,
        gene_index: Some(2),
        gene_name: Some("Breathe".to_owned()),
        genes_added: 0,
        genes_removed: 0,
        genes_modified: 0,
        promoter_changes: 0,
        priority_changes: 0,
        cost_changes: 0,
        instruction_changes: 1,
        constant_changes: 0,
        noncoding_changed: false,
        mutator_changed: false,
        alignment_assumed: true,
        energy_threshold_before_q16_16: None,
        energy_threshold_after_q16_16: None,
        unavailable: false,
    };
    assert_eq!(
        describe_program_change(Language::Ru, &instruction_change),
        "Breathe · замена команды"
    );
    assert_eq!(
        describe_program_change(Language::En, &instruction_change),
        "Breathe · command replaced"
    );
    assert_eq!(
        format_energy_u_lang(Language::Ru, 1212 * LINEAGE_Q16_ONE + 17_700),
        "1212,27"
    );
    assert_eq!(
        format_energy_u_lang(Language::En, 1212 * LINEAGE_Q16_ONE + 17_700),
        "1212.27"
    );
    let lower = paired_count_summary(
        Language::Ru,
        &LineageCountV1::lower_bound(3),
        &LineageCountV1::unknown(),
        true,
    );
    assert!(
        lower.contains("≥ 3") && lower.contains("неизвестно"),
        "{lower}"
    );
    assert!(!lower.contains("жив 0"));

    let fixture = shared_lineage_fixture_v1();
    use vitagene_protocol::sim_v2_queries::LineageGeneComparisonV1;
    let mut view = fixture.compare_thresholds.clone();
    let mut rows: Vec<LineageGeneComparisonV1> = Vec::new();
    let mut modified = view.genes[0].clone();
    modified.index = 0;
    modified.kind = LineageGeneDiffKindV1::Modified;
    rows.push(modified);
    for index in 1..5u16 {
        let mut row = view.genes[1].clone();
        row.index = index;
        row.kind = LineageGeneDiffKindV1::Identical;
        row.instruction_diff_count = 0;
        row.promoter_changed = false;
        row.instruction_count_left = Some(1);
        row.instruction_count_right = Some(1);
        rows.push(row);
    }
    view.genes = rows;
    assert_eq!(
        comparison_summary_line(Language::Ru, &view),
        "1 из 5 генов отличается"
    );
    assert_eq!(
        comparison_summary_line(Language::En, &view),
        "1 of 5 genes differs"
    );
    view.genes[2].kind = LineageGeneDiffKindV1::Modified;
    assert_eq!(
        comparison_summary_line(Language::Ru, &view),
        "2 из 5 генов отличаются"
    );
    assert_eq!(
        comparison_summary_line(Language::En, &view),
        "2 of 5 genes differ"
    );

    // Founder blocked state is a finished state, not loading.
    let mut founder_state = LineageScreenState::default();
    founder_state.open(
        fixture_key(&fixture),
        fixture.independent_founder_map.focus_cell_id,
        return_point(LineageEntryOrigin::Inspector),
    );
    founder_state.begin_map_request(
        90,
        fixture.snapshot.clone(),
        fixture.independent_founder_map.focus_cell_id,
        None,
        MapMergeKind::Fresh,
    );
    assert!(founder_state.apply_map_reply(90, fixture.independent_founder_map.clone()));
    assert_eq!(
        founder_state.passport_target,
        PassportCompareTarget::FounderGenome
    );
    assert_eq!(
        founder_state.passport_compare_spec(fixture.snapshot.clone()),
        CompareSpec::Blocked(LineageCompareBlocker::FounderBaseGenome)
    );

    // #78-like incomplete archive: scoped section, reliability boundary and
    // available continuation; journal events starting at tick 0 stay named.
    let mut map = fixture.map.clone();
    map.completeness = LineageCompletenessV1 {
        complete: false,
        reliable_from_tick: Some(388),
        notices: vec![LineageNoticeV1 {
            reason: LineageUnavailableReasonV1::WorkLimitReached,
            at_tick: Some(388),
        }],
    };
    map.next_cursor = Some(vec![9, 9]);
    let mut journal = fixture.journal.clone();
    journal.completeness = LineageCompletenessV1 {
        complete: false,
        reliable_from_tick: Some(388),
        notices: vec![LineageNoticeV1 {
            reason: LineageUnavailableReasonV1::WorkLimitReached,
            at_tick: None,
        }],
    };
    journal.next_cursor = Some(vec![7, 7]);
    let mut state = LineageScreenState::default();
    state.open(
        fixture_key(&fixture),
        4,
        return_point(LineageEntryOrigin::Inspector),
    );
    state.begin_map_request(91, fixture.snapshot.clone(), 4, None, MapMergeKind::Fresh);
    assert!(state.apply_map_reply(91, map));
    state.journal = Some(journal);
    state.journal_events = fixture.journal.events.clone();
    assert_eq!(state.journal_events.first().map(|e| e.tick), Some(0));
    let lines = state.completeness_lines(Language::Ru);
    let joined = lines.join("\n");
    assert!(joined.contains("Карта рода"), "{joined}");
    assert!(joined.contains("показана только часть данных"), "{joined}");
    assert!(joined.contains("данные надёжны с тика 388"), "{joined}");
    assert!(joined.contains("следующую страницу карты"), "{joined}");
    assert!(joined.contains("Журнал событий"), "{joined}");
    assert!(joined.contains("тика 0"), "{joined}");
    assert!(joined.contains("следующую страницу журнала"), "{joined}");
    assert!(!joined.contains("core:StaleSnapshot"));

    let map = state.map.as_mut().unwrap();
    map.completeness.reliable_from_tick = Some(0);
    map.completeness.notices[0].at_tick = None;
    map.family.complete = true;
    map.family.known_cells += 1;
    map.next_cursor = None;
    state
        .journal
        .as_mut()
        .unwrap()
        .completeness
        .reliable_from_tick = Some(0);
    for language in [Language::Ru, Language::En] {
        let lines = state.completeness_lines(language);
        assert!(lines.contains(&tr(language, "lineage.incomplete.radius")));
        for section in [
            "lineage.incomplete.section.map",
            "lineage.incomplete.section.journal",
        ] {
            assert!(!lines.contains(&tr_fmt(
                language,
                "lineage.incomplete.reliable_tail",
                &[&tr(language, section), "0"]
            )));
        }
    }
    state.map.as_mut().unwrap().passport.gaps.clear();
    state.journal.as_mut().unwrap().completeness.complete = true;
    state.journal.as_mut().unwrap().completeness.notices.clear();
    assert!(state.only_map_radius_limited());
    assert_eq!(state.completeness_lines(Language::Ru).len(), 1);
    state.mode = LineageMode::Journal;
    assert!(state.completeness_lines(Language::Ru).is_empty());
}

#[test]
fn production_sources_do_not_reference_lineage_fixture_and_feature_is_dev_only() {
    fn visit(dir: &std::path::Path, offenders: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                visit(&path, offenders);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let Ok(text) = std::fs::read_to_string(&path) else {
                    continue;
                };
                if text.contains("shared_lineage_fixture_v1")
                    || text.contains("lineage-fixtures")
                    || text.contains("lineage_fixture")
                {
                    offenders.push(path.display().to_string());
                }
            }
        }
    }
    let app_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut offenders = Vec::new();
    visit(&app_root.join("src"), &mut offenders);
    assert!(
        offenders.is_empty(),
        "fixture must only be used by tests/: {offenders:?}"
    );
    let manifest = std::fs::read_to_string(app_root.join("Cargo.toml")).expect("Cargo.toml");
    let dev_start = manifest
        .find("[dev-dependencies]")
        .expect("dev-dependencies section");
    let feature_positions: Vec<usize> = manifest
        .match_indices("lineage-fixtures")
        .map(|(index, _)| index)
        .collect();
    assert!(!feature_positions.is_empty());
    assert!(
        feature_positions
            .iter()
            .all(|position| *position > dev_start),
        "lineage-fixtures must stay in dev-dependencies only"
    );
}

#[test]
fn mutation_date_follows_event_not_right_cell_or_comparison_order() {
    let fixture = shared_lineage_fixture_v1();
    let mut state = state_with_map(&fixture);
    let mut view = fixture.compare_thresholds.clone();
    view.provenance = LineageCompareProvenanceV1 {
        event_id: None,
        event_kind: None,
        event_tick: Some(118),
        confirmed: false,
    };
    let gene = &mut view.genes[0];
    gene.kind = LineageGeneDiffKindV1::Modified;
    gene.name_left = Some("Breathe".to_owned());
    gene.name_right = gene.name_left.clone();
    state.selected_gene = Some(gene.index);
    let mut event = fixture.journal.events[0].clone();
    event.kind = LineageEventKindV1::Mutation;
    event.cell_id = 66;
    event.related_cell_id = Some(24);
    event.tick = 388;
    event.genome_before = Some(view.left.clone());
    event.genome_after = Some(view.right.clone());
    state.journal_events = vec![event];
    for (id, birth_tick) in [(24, 118), (66, 388), (60, 300), (8, 0)] {
        let mut node = fixture.map.nodes[0].clone();
        node.cell_id = id;
        node.birth_tick = Some(birth_tick);
        state.map_nodes.insert(id, node);
    }

    let source = CompareSource::Journal;
    for (a, b) in [(24, 66), (66, 24)] {
        state.anchor_a = Some(a);
        state.anchor_b = Some(b);
        state.journal_compare = Some(view.clone());
        assert_eq!(
            state.comparison_headline(Language::Ru, source).unwrap(),
            format!("Сравнение #{a} → #{b}")
        );
        assert_eq!(
            state.mutation_headline(Language::Ru, source).unwrap(),
            "#24 → #66 · тик 388 · Breathe"
        );
        assert_eq!(
            state.mutation_headline(Language::En, source).unwrap(),
            "#24 → #66 · tick 388 · Breathe"
        );
        std::mem::swap(&mut view.left, &mut view.right);
    }
    // Same cells but unrelated versions, or same versions in other cells.
    state.journal_compare = Some(view);
    for (a, b) in [(66, 24), (60, 66), (66, 8)] {
        state.anchor_a = Some(a);
        state.anchor_b = Some(b);
        assert!(state.mutation_headline(Language::Ru, source).is_none());
        assert!(state.mutation_headline(Language::En, source).is_none());
    }
    state.passport_target = PassportCompareTarget::OtherCell(60);
    state.passport_compare = state.journal_compare.clone();
    assert!(
        state
            .mutation_headline(Language::Ru, CompareSource::Passport)
            .is_none()
    );
}

#[test]
fn replacement_explanations_preserve_operand_order_in_both_languages() {
    let fixture = shared_lineage_fixture_v1();
    let mut view = fixture.compare_thresholds.clone();
    let index = view.genes[0].index;
    view.genes[0].instruction_diff_count = 1;
    view.instructions = vec![LineageInstructionDiffV1 {
        gene_index: index,
        gene_name_left: None,
        gene_name_right: None,
        pc: 0,
        kind: LineageWordDiffKindV1::Replaced,
        left_word: Some(1),
        right_word: Some(2),
        left_text: Some("CONVERT R0, ENERGY, NUTRIENTS".to_owned()),
        right_text: Some("CMP R15, R6".to_owned()),
        left_line: None,
        right_line: None,
        left_context: vec![],
        right_context: vec![],
    }];
    for (ru, en) in [
        (
            "В первой версии команда преобразования веществ, во второй — команда сравнения двух регистров.",
            "The first version uses substance conversion. The second uses comparison of two registers.",
        ),
        (
            "В первой версии команда сравнения двух регистров, во второй — команда преобразования веществ.",
            "The first version uses comparison of two registers. The second uses substance conversion.",
        ),
    ] {
        for (lang, expected) in [(Language::Ru, ru), (Language::En, en)] {
            let explanation = explain_mutation_essence(lang, &view, Some(index), None);
            assert!(explanation.starts_with(expected), "{explanation}");
        }
        let row = &mut view.instructions[0];
        std::mem::swap(&mut row.left_text, &mut row.right_text);
    }
}

#[test]
fn passport_values_keep_precision_without_repeating_the_label() {
    let total = LineageCountV1::exact(7);
    let alive = LineageCountV1::exact(4);
    assert_eq!(
        paired_count_value(Language::Ru, &total, &alive),
        "7, живы 4"
    );
    assert_eq!(
        paired_count_value(Language::En, &total, &alive),
        "7, 4 alive"
    );
    let lower = LineageCountV1::lower_bound(2);
    assert_eq!(
        paired_count_value(Language::Ru, &total, &lower),
        "7, живых ≥ 2"
    );
    assert_eq!(
        paired_count_value(Language::En, &total, &lower),
        "7, ≥ 2 alive"
    );
}

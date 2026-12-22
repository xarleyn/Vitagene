//! VIT-263 real-host integration: the desktop `SimBridge` talks to a real
//! `SchedulerBackend`/`SimHost` (no scripted or fixture data) and all five
//! lineage explorer v2.4 queries round-trip through the desktop transport.

use super::*;

use std::thread;
use std::time::{Duration, Instant};

use vitagene_protocol::CheckpointReason;
use vitagene_protocol::sim::{
    GetCellsQueryV1, JobStateV1, PageRequestV1, RestoreCommandV1, SaveCommandV1, SimQueryV1,
    SimReplyResultV1, SimState, SnapshotRefV1,
};
use vitagene_protocol::sim_v2_queries::*;

use gpui::{TestAppContext, px, size};

use crate::game_modes::ScenarioId;
use crate::lineage_explorer::{JournalTrackDot, LineageEntryOrigin, build_journal_track};
use crate::scenario_launch::{PreparedScenarioLaunch, StartupOptions, spawn_launched_bridge};
use crate::sim_bridge::{BridgeConfig, CommandOutcome, SimBridge, V2BridgeError, V2BridgeResult};

fn wait_until(mut predicate: impl FnMut() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if predicate() {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(3));
    }
}

fn wait_v2_reply(bridge: &SimBridge, request_id: u128) -> Result<V2BridgeResult, V2BridgeError> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        for reply in bridge.take_v2_results() {
            if reply.request_id == request_id {
                return reply.result;
            }
        }
        assert!(Instant::now() < deadline, "timed out waiting for v2 reply");
        thread::sleep(Duration::from_millis(3));
    }
}

fn wait_query_reply(bridge: &SimBridge, request_id: u128) -> Result<SimReplyResultV1, SimErrorV1> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        for reply in bridge.take_query_results() {
            if reply.request_id == request_id {
                return match reply.result {
                    Ok(result) => Ok(result),
                    Err(error) => Err(error),
                };
            }
        }
        assert!(Instant::now() < deadline, "timed out waiting for query");
        thread::sleep(Duration::from_millis(3));
    }
}

fn wait_checkpoint_reply(
    bridge: &SimBridge,
    request_id: u128,
) -> Result<Option<SimReplyResultV1>, SimErrorV1> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        for reply in bridge.take_checkpoint_results() {
            if reply.request_id == request_id {
                return reply.result;
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for checkpoint reply"
        );
        thread::sleep(Duration::from_millis(3));
    }
}

fn state_hash(bridge: &SimBridge) -> String {
    let id = bridge.v2_state_hash().expect("state hash queued");
    match wait_v2_reply(bridge, id).expect("state hash reply") {
        V2BridgeResult::StateHash(digest) => digest.to_hex(),
        other => panic!("unexpected state hash variant {other:?}"),
    }
}

fn snapshot_of(bridge: &SimBridge) -> SnapshotRefV1 {
    let status = bridge.status();
    SnapshotRefV1 {
        world_epoch: status.world_epoch.unwrap_or(0),
        branch_id: status
            .branch_id
            .unwrap_or(vitagene_scheduler::HOST_BRANCH_ID),
        tick: status.tick,
        revision: status.revision,
        snapshot_token: None,
    }
}

#[test]
fn desktop_bridge_roundtrips_real_host_lineage_queries() {
    let prepared = PreparedScenarioLaunch::from_startup_options(StartupOptions {
        preset: Some(ScenarioId::FilterGarden),
        ..Default::default()
    })
    .expect("embedded filter_garden scenario");
    let bridge = spawn_launched_bridge(&prepared, 0, None, &BridgeConfig::default())
        .expect("spawn real scheduler bridge");
    wait_until(
        || {
            let status = bridge.status();
            status.world_id.is_some() && status.branch_id.is_some() && status.subscription.is_some()
        },
        "initial real host frame context",
    );
    assert_eq!(
        bridge.step(600).expect("step command"),
        CommandOutcome::Queued
    );
    wait_until(
        || {
            let status = bridge.status();
            status.tick >= 600 && status.revision > 0
        },
        "real host tick 600",
    );

    // GetCells through the real bridge.
    let snapshot = snapshot_of(&bridge);
    let request_id = bridge
        .query(SimQueryV1::GetCells(GetCellsQueryV1 {
            snapshot: snapshot.clone(),
            bounds: None,
            page: PageRequestV1 {
                limit: 512,
                cursor: None,
            },
        }))
        .expect("GetCells queued");
    let cells = match wait_query_reply(&bridge, request_id).expect("GetCells reply") {
        SimReplyResultV1::Cells(page) => page.cells,
        other => panic!("unexpected GetCells variant {other:?}"),
    };
    assert!(cells.len() > 10, "real scenario must have cells");
    let focus = cells.iter().map(|c| c.cell_id).min().unwrap();
    let hash_before = state_hash(&bridge);

    let map_id = bridge
        .v2_query_lineage_map(GetLineageMapQueryV1 {
            snapshot: snapshot.clone(),
            cell_id: focus,
            expand_cell_id: None,
            max_depth: 4,
            page: PageRequestV1 {
                limit: 128,
                cursor: None,
            },
        })
        .expect("lineage map queued");
    let map = match wait_v2_reply(&bridge, map_id).expect("map reply") {
        V2BridgeResult::LineageMap(view) => view,
        other => panic!("unexpected lineage map result {other:?}"),
    };
    assert_eq!(map.focus_cell_id, focus);
    assert!(map.nodes.len() >= 2);
    assert!(!map.energy.samples.is_empty());
    assert!(map.passport.birth_tick.is_some());

    let journal_id = bridge
        .v2_query_lineage_journal(GetLineageJournalQueryV1 {
            snapshot: snapshot.clone(),
            focus_cell_id: focus,
            page: PageRequestV1 {
                limit: 128,
                cursor: None,
            },
        })
        .expect("journal queued");
    let journal = match wait_v2_reply(&bridge, journal_id).expect("journal reply") {
        V2BridgeResult::LineageJournal(view) => view,
        other => panic!("unexpected journal result {other:?}"),
    };
    assert!(!journal.events.is_empty());

    // Find a real child and compare its birth genome with the parent genome
    // recorded at division (or itself if no genome difference yet).
    let birth = map
        .relations
        .iter()
        .find(|r| r.kind == LineageRelationKindV1::Birth)
        .expect("division relation");
    let child_id = birth.to_cell_id;
    let child_map_id = bridge
        .v2_query_lineage_map(GetLineageMapQueryV1 {
            snapshot: snapshot.clone(),
            cell_id: child_id,
            expand_cell_id: None,
            max_depth: 2,
            page: PageRequestV1 {
                limit: 64,
                cursor: None,
            },
        })
        .expect("child map queued");
    let child_map = match wait_v2_reply(&bridge, child_map_id).expect("child map") {
        V2BridgeResult::LineageMap(view) => view,
        other => panic!("unexpected child map {other:?}"),
    };
    let left = child_map
        .passport
        .parent_genome_at_division
        .clone()
        .or_else(|| child_map.passport.birth_genome.clone())
        .or_else(|| child_map.passport.genome.clone())
        .expect("genome ref");
    let right = child_map.passport.genome.clone().expect("genome ref");
    let compare_id = bridge
        .v2_compare_genomes(CompareLineageGenomesQueryV1 {
            snapshot: snapshot.clone(),
            left,
            right,
            context: Some(LineageCompareContextV1 {
                cell_id: child_id,
                parent_cell_id: birth.from_cell_id,
            }),
            page: PageRequestV1 {
                limit: 128,
                cursor: None,
            },
        })
        .expect("compare queued");
    let compare = match wait_v2_reply(&bridge, compare_id).expect("compare reply") {
        V2BridgeResult::GenomeComparison(view) => view,
        other => panic!("unexpected compare result {other:?}"),
    };
    assert!(compare.available);
    assert!(!compare.genes.is_empty());

    let relation_id = bridge
        .v2_query_lineage_relationship(GetLineageRelationshipQueryV1 {
            snapshot: snapshot.clone(),
            left_cell_id: focus,
            right_cell_id: child_id,
        })
        .expect("relationship queued");
    let relationship = match wait_v2_reply(&bridge, relation_id).expect("relationship reply") {
        V2BridgeResult::LineageRelationship(view) => view,
        other => panic!("unexpected relationship result {other:?}"),
    };
    assert_ne!(relationship.kind, LineageRelationshipKindV1::Unknown);

    let promoter_id = bridge
        .v2_evaluate_promoters(EvaluateLineagePromotersQueryV1 {
            snapshot: snapshot.clone(),
            targets: vec![LineagePromoterTargetV1 {
                cell_id: Some(focus),
                genome: child_map.passport.genome.clone().unwrap(),
                gene_index: 0,
            }],
            energy_q16_16: 41 * 65_536,
        })
        .expect("promoter queued");
    let promoter = match wait_v2_reply(&bridge, promoter_id).expect("promoter reply") {
        V2BridgeResult::PromoterEvaluation(view) => view,
        other => panic!("unexpected promoter result {other:?}"),
    };
    assert_eq!(promoter.targets.len(), 1);

    // Read-only path: hashes before and after all five queries match.
    let after_hash = state_hash(&bridge);
    assert_eq!(after_hash, hash_before);
    let snapshot_after = snapshot_of(&bridge);
    assert_eq!(snapshot_after.tick, 600);
    assert_eq!(snapshot_after.branch_id, snapshot.branch_id);
}

#[test]
fn desktop_bridge_roundtrips_lineage_head_without_changing_world() {
    let bridge = spawn_filter_garden_bridge();
    step_bridge_to(&bridge, 600);
    let snapshot = snapshot_of(&bridge);
    let hash_before = state_hash(&bridge);
    let state_before = bridge.status().state;
    let tick_before = bridge.status().tick;
    let mut stale = snapshot.clone();
    stale.tick = 1;
    stale.revision = 1;
    stale.snapshot_token = None;
    let id = bridge
        .v2_query_lineage_head(GetLineageHeadQueryV1 { snapshot: stale })
        .expect("head queued");
    let head = match wait_v2_reply(&bridge, id).expect("head reply") {
        V2BridgeResult::LineageHead(view) => view,
        other => panic!("unexpected head result {other:?}"),
    };
    assert_eq!(head.snapshot.world_epoch, snapshot.world_epoch);
    assert_eq!(head.snapshot.branch_id, snapshot.branch_id);
    assert_eq!(head.snapshot.tick, snapshot.tick);
    assert_eq!(head.snapshot.revision, snapshot.revision);
    assert!(head.snapshot.snapshot_token.is_none());
    assert_eq!(head.snapshot.tick, 600);

    // A token is forbidden for GetLineageHead and must be rejected strictly.
    let mut bad = snapshot.clone();
    bad.snapshot_token = Some(vec![1, 2, 3]);
    assert!(
        bridge
            .v2_query_lineage_head(GetLineageHeadQueryV1 { snapshot: bad })
            .is_err(),
        "head request with snapshot_token must be rejected strictly"
    );
    assert_eq!(state_hash(&bridge), hash_before);
    let after = bridge.status();
    assert_eq!(after.tick, tick_before);
    assert_eq!(after.state, state_before);
}

#[test]
fn desktop_bridge_real_host_breathe_pair_and_41u_promoters() {
    let bridge = spawn_filter_garden_bridge();
    step_bridge_to(&bridge, 600);
    let snapshot = snapshot_of(&bridge);
    let hash_before = state_hash(&bridge);
    let map_id = bridge
        .v2_query_lineage_map(GetLineageMapQueryV1 {
            snapshot: snapshot.clone(),
            cell_id: 66,
            expand_cell_id: None,
            max_depth: 2,
            page: PageRequestV1 {
                limit: 128,
                cursor: None,
            },
        })
        .expect("map #66 queued");
    let map = match wait_v2_reply(&bridge, map_id).expect("map #66 reply") {
        V2BridgeResult::LineageMap(view) => view,
        other => panic!("unexpected map result {other:?}"),
    };
    let passport = &map.passport;
    assert_eq!(passport.cell_id, 66);
    let parent_id = passport
        .parent_cell_id
        .expect("cell #66 has a confirmed parent");
    let left_genome = passport
        .parent_genome_at_division
        .clone()
        .expect("parent genome at division");
    let right_genome = passport.genome.clone().expect("child genome");
    let compare_id = bridge
        .v2_compare_genomes(CompareLineageGenomesQueryV1 {
            snapshot: snapshot.clone(),
            left: left_genome.clone(),
            right: right_genome.clone(),
            context: Some(LineageCompareContextV1 {
                cell_id: 66,
                parent_cell_id: Some(parent_id),
            }),
            page: PageRequestV1 {
                limit: 256,
                cursor: None,
            },
        })
        .expect("Breathe compare queued");
    let compare = match wait_v2_reply(&bridge, compare_id).expect("compare reply") {
        V2BridgeResult::GenomeComparison(view) => view,
        other => panic!("unexpected compare result {other:?}"),
    };
    assert!(compare.available);
    let breathe = compare
        .genes
        .iter()
        .find(|gene| {
            gene.name_left.as_deref() == Some("Breathe")
                || gene.name_right.as_deref() == Some("Breathe")
        })
        .expect("Breathe gene in real family #8 comparison");
    assert_eq!(breathe.kind, LineageGeneDiffKindV1::Modified);
    assert!(
        breathe.promoter_left.is_some() && breathe.promoter_right.is_some(),
        "equal promoters must still be returned on both sides"
    );
    assert!(!breathe.promoter_changed);
    let left_promoter = breathe.promoter_left.as_ref().unwrap();
    let right_promoter = breathe.promoter_right.as_ref().unwrap();
    assert_eq!(left_promoter, right_promoter);
    assert!(
        right_promoter.conditions.iter().any(|condition| {
            condition.source_index == 1
                && condition.threshold_q16_16 == 2400 * 65_536
                && condition.op == LineageCompareOpV1::Ge
        }),
        "Breathe ENERGY >= 2400 threshold expected"
    );
    let replacement = compare
        .instructions
        .iter()
        .find(|row| {
            row.gene_index == breathe.index
                && row.kind == LineageWordDiffKindV1::Replaced
                && row
                    .left_text
                    .as_deref()
                    .is_some_and(|t| t.contains("CONVERT"))
                && row.right_text.as_deref().is_some_and(|t| t.contains("CMP"))
        })
        .unwrap_or_else(|| {
            panic!(
                "expected CONVERT -> CMP in Breathe instructions: {:?}",
                compare.instructions
            )
        });
    assert!(
        replacement
            .left_text
            .as_deref()
            .unwrap()
            .contains("CONVERT R0, ENERGY, NUTRIENTS")
    );
    assert!(
        replacement
            .right_text
            .as_deref()
            .unwrap()
            .contains("CMP R15, R6")
    );

    let promoter_id = bridge
        .v2_evaluate_promoters(EvaluateLineagePromotersQueryV1 {
            snapshot: snapshot.clone(),
            targets: vec![
                LineagePromoterTargetV1 {
                    cell_id: Some(parent_id),
                    genome: left_genome,
                    gene_index: breathe.index,
                },
                LineagePromoterTargetV1 {
                    cell_id: Some(66),
                    genome: right_genome,
                    gene_index: breathe.index,
                },
            ],
            energy_q16_16: 41 * 65_536,
        })
        .expect("promoter query queued");
    let promoter = match wait_v2_reply(&bridge, promoter_id).expect("promoter reply") {
        V2BridgeResult::PromoterEvaluation(view) => view,
        other => panic!("unexpected promoter result {other:?}"),
    };
    assert_eq!(promoter.targets.len(), 2);
    assert_eq!(promoter.energy_q16_16, 41 * 65_536);
    let outcomes: Vec<LineagePromoterOutcomeV1> = promoter
        .targets
        .iter()
        .map(|target| target.outcome)
        .collect();
    assert_eq!(
        outcomes[0], outcomes[1],
        "equal promoters with equal inputs must give the same result: {outcomes:?}"
    );
    let same = promoter.targets[0].outcome == promoter.targets[1].outcome;
    assert!(same);
    for target in &promoter.targets {
        let energy_input = target
            .inputs
            .iter()
            .find(|input| {
                input.source_kind == LineageConditionSourceKindV1::Channel
                    && input.source_index == 1
            })
            .expect("ENERGY input listed");
        assert_eq!(energy_input.origin, LineageInputOriginV1::PlayerOverride);
        assert_eq!(energy_input.value_q16_16, Some(41 * 65_536));
        let energy_condition = target
            .conditions
            .iter()
            .find(|condition| condition.condition.source_index == 1)
            .expect("ENERGY condition listed");
        assert_eq!(energy_condition.condition.threshold_q16_16, 2400 * 65_536);
        assert_eq!(energy_condition.outcome, LineageTruthV1::False);
        assert_eq!(
            energy_condition.origin,
            LineageInputOriginV1::PlayerOverride
        );
        if let Some(light_input) = target.inputs.iter().find(|input| {
            input.source_kind == LineageConditionSourceKindV1::Channel && input.source_index == 2
        }) {
            assert_eq!(light_input.origin, LineageInputOriginV1::Snapshot);
        }
    }
    assert_eq!(state_hash(&bridge), hash_before);
}

fn spawn_filter_garden_bridge() -> SimBridge {
    let prepared = PreparedScenarioLaunch::from_startup_options(StartupOptions {
        preset: Some(ScenarioId::FilterGarden),
        ..Default::default()
    })
    .expect("embedded filter_garden scenario");
    let bridge = spawn_launched_bridge(&prepared, 0, None, &BridgeConfig::default())
        .expect("spawn real scheduler bridge");
    wait_until(
        || {
            let status = bridge.status();
            status.world_id.is_some() && status.branch_id.is_some() && status.subscription.is_some()
        },
        "initial real host frame context",
    );
    bridge
}

fn step_bridge_to(bridge: &SimBridge, ticks: u32) {
    let target = bridge.status().tick + u64::from(ticks);
    assert_eq!(
        bridge.step(ticks).expect("step command"),
        CommandOutcome::Queued
    );
    wait_until(
        || {
            let status = bridge.status();
            status.tick >= target && status.revision > 0
        },
        "stepped tick",
    );
}

#[test]
fn desktop_real_host_journal_66_track_is_continuous_from_parent_to_death() {
    let bridge = spawn_filter_garden_bridge();
    let load_journal = |bridge: &SimBridge| {
        let snapshot = snapshot_of(bridge);
        let id = bridge
            .v2_query_lineage_journal(GetLineageJournalQueryV1 {
                snapshot,
                focus_cell_id: 66,
                page: PageRequestV1 {
                    limit: 1024,
                    cursor: None,
                },
            })
            .expect("journal #66 queued");
        match wait_v2_reply(bridge, id).expect("journal #66 reply") {
            V2BridgeResult::LineageJournal(view) => *view,
            other => panic!("unexpected journal reply {other:?}"),
        }
    };
    step_bridge_to(&bridge, 600);
    let journal = load_journal(&bridge);
    let track = build_journal_track(&journal.events, &journal.branches);
    let parent_index = track
        .iter()
        .position(|row| row.cell_id == 24)
        .expect("parent #24 row at tick 600");
    let child_index = track
        .iter()
        .position(|row| row.cell_id == 66)
        .expect("child #66 row at tick 600");
    assert!(parent_index < child_index, "#24 precedes #66");
    let child_lane = track[child_index].lane;
    assert!(
        track[parent_index]
            .fork_out
            .iter()
            .any(|(_, lane)| *lane == child_lane),
        "parent row #24 must start lane {child_lane}: {:?}",
        track[parent_index]
    );
    for row in &track[parent_index + 1..=child_index] {
        assert!(
            row.lanes_before.contains(&child_lane),
            "lane {child_lane} must pass through cell #{} row: {row:?}",
            row.cell_id
        );
    }
    let tick_after_600 = bridge.status().tick;
    step_bridge_to(&bridge, 1862u32.saturating_sub(tick_after_600 as u32));
    let journal = load_journal(&bridge);
    let track = build_journal_track(&journal.events, &journal.branches);
    let parent_index = track
        .iter()
        .position(|row| row.cell_id == 24)
        .expect("parent #24 row at tick 1862");
    let death_index = track
        .iter()
        .position(|row| row.cell_id == 66 && row.dot == JournalTrackDot::Death)
        .or_else(|| track.iter().rposition(|row| row.cell_id == 66))
        .expect("child #66 death row at tick 1862");
    assert!(parent_index < death_index);
    let child_lane = track[death_index].lane;
    assert!(
        track[parent_index]
            .fork_out
            .iter()
            .any(|(_, lane)| *lane == child_lane),
        "parent row #24 must keep the #66 branch lane at tick 1862"
    );
    for row in &track[parent_index + 1..=death_index] {
        assert!(
            row.lanes_before.contains(&child_lane),
            "birth/death connection must pass through cell #{} row: {row:?}",
            row.cell_id
        );
    }
}

#[test]
fn desktop_live_open_and_retry_load_consistent_lineage_at_1x() {
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let bridge = spawn_filter_garden_bridge();
        step_bridge_to(&bridge, 600);
        assert_eq!(bridge.play().expect("play"), CommandOutcome::Queued);
        wait_until(
            || bridge.status().state == SimState::Running,
            "world running at 1x",
        );
        let mut runtime = VitageneDesktop::new_for_test(window, cx, bridge);
        runtime.poll_requested = false;
        runtime
    });
    cx.simulate_accessibility_activation();
    cx.simulate_resize(size(px(1280.0), px(720.0)));
    cx.update(|window, app| window.bounds_changed(app));
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            runtime.lineage_open_for(66, LineageEntryOrigin::Inspector, cx);
            let state = &runtime.lineage;
            let map = state.map.as_ref().expect("live map opens at 1x");
            assert_eq!(map.focus_cell_id, 66);
            assert_eq!(map.passport.cell_id, 66);
            assert_eq!(map.energy.cell_id, 66);
            assert_eq!(state.generation_snapshot.as_ref(), Some(&map.snapshot));
            assert_eq!(
                state.passport_compare.as_ref().map(|view| &view.snapshot),
                Some(&map.snapshot),
                "passport comparison shares the map snapshot"
            );
            let status = runtime.bridge.status();
            assert_eq!(status.state, SimState::Running);
            assert_eq!(
                (status.speed_numerator, status.speed_denominator),
                (1, 1),
                "opening never changes speed"
            );
        });
    });
    let first_snapshot = cx.update(|_, app| {
        view.read(app)
            .lineage
            .map
            .as_ref()
            .expect("map")
            .snapshot
            .clone()
    });
    thread::sleep(Duration::from_millis(120));
    let tick_now = cx.update(|_, app| {
        let runtime = view.read(app);
        let status = runtime.bridge.status();
        assert_eq!(status.state, SimState::Running, "world keeps running");
        status.tick
    });
    assert!(
        tick_now > first_snapshot.tick,
        "the world continues while the lineage screen stays on its snapshot"
    );
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            runtime.lineage.retry_generation();
            // The bounded live pump may return between reply chunks on a
            // loaded host; repeated drives model the next animation frames
            // and must converge on a fresh consistent generation.
            for _ in 0..100 {
                runtime.lineage_drive(cx);
                if runtime.lineage.map.is_some() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let state = &runtime.lineage;
            let map = state
                .map
                .as_ref()
                .expect("retry opens a fresh consistent map");
            assert!(map.snapshot.tick >= first_snapshot.tick);
            assert!(!state.head_exhausted);
            assert_eq!(state.generation_snapshot.as_ref(), Some(&map.snapshot));
            let status = runtime.bridge.status();
            assert_eq!(status.state, SimState::Running);
            assert_eq!((status.speed_numerator, status.speed_denominator), (1, 1));
        });
    });
}

#[test]
fn desktop_open_lineage_screen_does_not_change_world_outcome() {
    let closed = spawn_filter_garden_bridge();
    let open = spawn_filter_garden_bridge();
    for chunk in 0..10 {
        step_bridge_to(&closed, 60);
        step_bridge_to(&open, 60);
        let status = open.status();
        let snapshot = SnapshotRefV1 {
            world_epoch: status.world_epoch.unwrap_or(0),
            branch_id: status
                .branch_id
                .unwrap_or(vitagene_scheduler::HOST_BRANCH_ID),
            tick: status.tick,
            revision: status.revision,
            snapshot_token: None,
        };
        let cells_id = open
            .query(SimQueryV1::GetCells(GetCellsQueryV1 {
                snapshot: snapshot.clone(),
                bounds: None,
                page: PageRequestV1 {
                    limit: 128,
                    cursor: None,
                },
            }))
            .expect("cells queued");
        let cells = match wait_query_reply(&open, cells_id).expect("cells reply") {
            SimReplyResultV1::Cells(page) => page.cells,
            other => panic!("unexpected cells {other:?}"),
        };
        if cells.is_empty() {
            continue;
        }
        let focus = cells.iter().map(|c| c.cell_id).min().unwrap();
        let map_id = open
            .v2_query_lineage_map(GetLineageMapQueryV1 {
                snapshot: snapshot.clone(),
                cell_id: focus,
                expand_cell_id: None,
                max_depth: 4,
                page: PageRequestV1 {
                    limit: 128,
                    cursor: None,
                },
            })
            .expect("map queued");
        let map = match wait_v2_reply(&open, map_id).expect("map reply") {
            V2BridgeResult::LineageMap(view) => view,
            other => panic!("unexpected map {other:?}"),
        };
        let journal_id = open
            .v2_query_lineage_journal(GetLineageJournalQueryV1 {
                snapshot: snapshot.clone(),
                focus_cell_id: focus,
                page: PageRequestV1 {
                    limit: 128,
                    cursor: None,
                },
            })
            .expect("journal queued");
        let _ = wait_v2_reply(&open, journal_id).expect("journal reply");
        let genome = map.passport.genome.clone().unwrap();
        let compare_id = open
            .v2_compare_genomes(CompareLineageGenomesQueryV1 {
                snapshot: snapshot.clone(),
                left: genome.clone(),
                right: genome.clone(),
                context: None,
                page: PageRequestV1 {
                    limit: 64,
                    cursor: None,
                },
            })
            .expect("compare queued");
        let _ = wait_v2_reply(&open, compare_id).expect("compare reply");
        let promoter_id = open
            .v2_evaluate_promoters(EvaluateLineagePromotersQueryV1 {
                snapshot: snapshot.clone(),
                targets: vec![LineagePromoterTargetV1 {
                    cell_id: Some(focus),
                    genome: genome.clone(),
                    gene_index: 0,
                }],
                energy_q16_16: if chunk % 2 == 0 {
                    41 * 65_536
                } else {
                    32 * 65_536
                },
            })
            .expect("promoter queued");
        let _ = wait_v2_reply(&open, promoter_id).expect("promoter reply");
        let relation_id = open
            .v2_query_lineage_relationship(GetLineageRelationshipQueryV1 {
                snapshot: snapshot.clone(),
                left_cell_id: focus,
                right_cell_id: map.relations.first().map(|r| r.to_cell_id).unwrap_or(focus),
            })
            .expect("relationship queued");
        let _ = wait_v2_reply(&open, relation_id).expect("relationship reply");
    }
    assert_eq!(closed.status().tick, open.status().tick);
    assert_eq!(closed.status().revision, open.status().revision);
    assert_eq!(
        state_hash(&closed),
        state_hash(&open),
        "repeated real-host queries must not alter the world outcome"
    );
}

fn temp_repository_dir(tag: &str) -> std::path::PathBuf {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "vitagene-lineage-real-{tag}-{}-{id}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("temp repo dir");
    path
}

#[test]
fn desktop_lineage_screen_survives_save_restore_and_continuation() {
    let prepared = PreparedScenarioLaunch::from_startup_options(StartupOptions {
        preset: Some(ScenarioId::FilterGarden),
        ..Default::default()
    })
    .expect("embedded filter_garden scenario");
    let repo = temp_repository_dir("save-restore");
    let bridge = spawn_launched_bridge(&prepared, 0, Some(repo.clone()), &BridgeConfig::default())
        .expect("spawn real scheduler bridge with repository");
    wait_until(
        || {
            let status = bridge.status();
            status.world_id.is_some() && status.branch_id.is_some() && status.subscription.is_some()
        },
        "initial real host frame context",
    );
    step_bridge_to(&bridge, 300);
    let map_id = bridge
        .v2_query_lineage_map(GetLineageMapQueryV1 {
            snapshot: snapshot_of(&bridge),
            cell_id: 1,
            expand_cell_id: None,
            max_depth: 4,
            page: PageRequestV1 {
                limit: 64,
                cursor: None,
            },
        })
        .expect("map queued before save");
    let _ = wait_v2_reply(&bridge, map_id).expect("map reply before save");

    let save_id = bridge
        .save_checkpoint(SaveCommandV1 {
            reason: CheckpointReason::Manual,
            label: Some("lineage-open-view".to_owned()),
            pin: false,
        })
        .expect("save queued");
    let job = match wait_checkpoint_reply(&bridge, save_id).expect("save reply") {
        Some(SimReplyResultV1::Job(job)) => job,
        other => panic!("unexpected save reply {other:?}"),
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    let checkpoint_id = loop {
        let job_id = bridge.get_job(job.job_id).expect("job poll queued");
        let status = wait_query_reply(&bridge, job_id).expect("job poll reply");
        let SimReplyResultV1::Job(status) = status else {
            panic!("expected Job status");
        };
        if matches!(status.state, JobStateV1::Committed | JobStateV1::Failed) {
            assert_eq!(status.state, JobStateV1::Committed, "{status:?}");
            break status.checkpoint_id.expect("checkpoint id");
        }
        assert!(Instant::now() < deadline, "save job timeout");
        thread::sleep(Duration::from_millis(3));
    };
    step_bridge_to(&bridge, 300);
    let hash_open_continuation = state_hash(&bridge);

    let restore_id = bridge
        .restore_checkpoint(RestoreCommandV1 { checkpoint_id })
        .expect("restore queued");
    match wait_checkpoint_reply(&bridge, restore_id).expect("restore reply") {
        Some(SimReplyResultV1::Restore(result)) => {
            assert_eq!(result.checkpoint_id, checkpoint_id);
            assert_eq!(result.tick, 300);
        }
        other => panic!("unexpected restore reply {other:?}"),
    }
    wait_until(
        || {
            let status = bridge.status();
            status.world_epoch == Some(1)
                && status.tick == 300
                && status.state == SimState::Paused
                && status.subscription.is_some()
        },
        "restored world identity",
    );
    // Queries keep working on the restored epoch/snapshot and start a new
    // energy-observation interval without mixing the old one.
    let restored_snapshot = snapshot_of(&bridge);
    let restored_map_id = bridge
        .v2_query_lineage_map(GetLineageMapQueryV1 {
            snapshot: restored_snapshot.clone(),
            cell_id: 1,
            expand_cell_id: None,
            max_depth: 4,
            page: PageRequestV1 {
                limit: 64,
                cursor: None,
            },
        })
        .expect("restored map queued");
    let restored_map = match wait_v2_reply(&bridge, restored_map_id).expect("restored map reply") {
        V2BridgeResult::LineageMap(view) => view,
        other => panic!("unexpected restored map {other:?}"),
    };
    assert_eq!(restored_map.snapshot, restored_snapshot);
    assert!(restored_map.passport.birth_tick.is_some());

    step_bridge_to(&bridge, 300);
    assert_eq!(
        state_hash(&bridge),
        hash_open_continuation,
        "restored and continued world must match the uninterrupted open-screen run"
    );
    let _ = std::fs::remove_dir_all(&repo);
}

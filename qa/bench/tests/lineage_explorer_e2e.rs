//! VIT-263 end-to-end verification of the lineage explorer through the real
//! `SimHost` on a real scenario with real divisions, mutations and genomes.
#![forbid(unsafe_code)]
#![allow(dead_code)]

#[path = "../../../apps/headless/src/assets.rs"]
mod assets;
#[path = "../../../apps/headless/src/scenario_json.rs"]
mod scenario_json;
#[path = "../../../apps/headless/src/scenario_shared.rs"]
mod scenario_shared;

use std::collections::BTreeSet;
use std::path::PathBuf;

use assets::AssetResolver;
use scenario_shared::{apply_scenario, load_founders, parse_scenario_str, validate_scenario};
use vitagene_protocol::sim::{
    CellSummaryV1, GenomeRefV1, GetCellsQueryV1, PageRequestV1, SimCommandV1, SimErrorCode,
    SimReplyBodyV1, SimReplyResultV1, SimRequestV1, SimStatus, SnapshotRefV1, StepCommandV1,
};
use vitagene_protocol::sim_v2_queries::*;
use vitagene_scheduler::{SimConfig, SimHost, Simulation};

const SESSION: u128 = 0x5651_2630;

struct Harness {
    host: SimHost,
    tick: u64,
    revision: u64,
    next_request_id: u128,
}

impl Harness {
    fn from_sim(sim: Simulation) -> Self {
        let tick = sim.tick().get();
        let host = SimHost::spawn(sim).expect("host spawns");
        Self {
            host,
            tick,
            revision: 0,
            next_request_id: 1,
        }
    }

    fn next_id(&mut self) -> u128 {
        let id = self.next_request_id;
        self.next_request_id += 1;
        id
    }

    fn snapshot(&self) -> SnapshotRefV1 {
        SnapshotRefV1 {
            world_epoch: self.host.world_epoch(),
            branch_id: self.host.branch_id(),
            tick: self.tick,
            revision: self.revision,
            snapshot_token: None,
        }
    }

    fn v1_command(&mut self, command: SimCommandV1) -> vitagene_protocol::sim::SimReplyV1 {
        let request = SimRequestV1::command(
            self.next_id(),
            SESSION,
            self.host.world_id(),
            self.host.branch_id(),
            self.host.world_epoch(),
            self.revision,
            command,
        );
        let reply = self.host.request(request).expect("v1 reply");
        if reply.revision > self.revision {
            self.revision = reply.revision;
        }
        reply
    }

    fn step(&mut self, count: u32) {
        let reply = self.v1_command(SimCommandV1::Step(StepCommandV1 { count }));
        assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
        self.tick += u64::from(count);
        self.revision = reply.revision;
    }

    fn cells(&mut self, snapshot: &SnapshotRefV1) -> Vec<CellSummaryV1> {
        let request = SimRequestV1::query(
            self.next_id(),
            SESSION,
            self.host.world_id(),
            self.host.branch_id(),
            self.host.world_epoch(),
            self.revision,
            vitagene_protocol::sim::SimQueryV1::GetCells(GetCellsQueryV1 {
                snapshot: snapshot.clone(),
                bounds: None,
                page: PageRequestV1 {
                    limit: 1024,
                    cursor: None,
                },
            }),
        );
        let reply = self.host.request(request).expect("GetCells reply");
        assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
        match reply.body {
            SimReplyBodyV1::Result(SimReplyResultV1::Cells(page)) => page.cells,
            other => panic!("unexpected GetCells body {other:?}"),
        }
    }

    fn query(&mut self, payload: SimV2QueryPayloadV1) -> SimV2QueryReply {
        let request = SimV2QueryRequest {
            protocol_major: SIM_V2_QUERY_PROTOCOL_MAJOR,
            protocol_minor: payload.query_id().protocol_minor(),
            request_id: self.next_id(),
            session_id: SESSION,
            world_id: self.host.world_id(),
            branch_id: self.host.branch_id(),
            world_epoch: self.host.world_epoch(),
            revision: self.revision,
            payload,
        };
        self.host
            .request_v2_query(request)
            .expect("v2 query transport")
    }

    fn complete(
        &mut self,
        make: impl FnOnce(SnapshotRefV1) -> SimV2QueryPayloadV1,
    ) -> SimV2QueryResultV1 {
        let snapshot = self.snapshot();
        let reply = self.query(make(snapshot));
        assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
        reply.validate().expect("valid reply");
        match reply.body {
            SimV2QueryReplyBodyV1::Result(result) => result,
            other => panic!("expected result body, got {other:?}"),
        }
    }
}

fn build_scenario(name: &str, ticks: u64) -> Simulation {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("assets");
    let resolver = AssetResolver::new(None, None, None, root);
    let loaded = resolver
        .load_scenario(&format!("scenarios/{name}.json"))
        .unwrap();
    let scenario = parse_scenario_str(&loaded.source).unwrap();
    validate_scenario(&scenario).unwrap();
    let mut config = SimConfig::default();
    apply_scenario(&mut config, &scenario);
    config.seed = 42;
    let _ = ticks;
    let founders = load_founders(
        &resolver,
        None,
        Some(&scenario),
        loaded.dir.as_deref(),
        &config,
    )
    .unwrap();
    let genomes: Vec<_> = founders
        .roster
        .iter()
        .map(|(_, source)| vitagene_genome::assemble(source).unwrap())
        .collect();
    Simulation::new_with_founders_at(config, &genomes, founders.positions.as_deref()).unwrap()
}

fn map_query(
    snapshot: SnapshotRefV1,
    cell_id: u64,
    limit: u32,
    cursor: Option<Vec<u8>>,
) -> GetLineageMapQueryV1 {
    GetLineageMapQueryV1 {
        snapshot,
        cell_id,
        expand_cell_id: None,
        max_depth: 4,
        page: PageRequestV1 { limit, cursor },
    }
}

fn as_map(result: SimV2QueryResultV1) -> LineageMapViewV1 {
    match result {
        SimV2QueryResultV1::LineageMap(view) => *view,
        other => panic!("expected LineageMap, got {other:?}"),
    }
}

fn as_journal(result: SimV2QueryResultV1) -> LineageJournalViewV1 {
    match result {
        SimV2QueryResultV1::LineageJournal(view) => *view,
        other => panic!("expected LineageJournal, got {other:?}"),
    }
}

fn as_compare(result: SimV2QueryResultV1) -> LineageGenomeComparisonViewV1 {
    match result {
        SimV2QueryResultV1::GenomeComparison(view) => *view,
        other => panic!("expected GenomeComparison, got {other:?}"),
    }
}

fn as_relationship(result: SimV2QueryResultV1) -> LineageRelationshipViewV1 {
    match result {
        SimV2QueryResultV1::LineageRelationship(view) => *view,
        other => panic!("expected LineageRelationship, got {other:?}"),
    }
}

fn as_promoter(result: SimV2QueryResultV1) -> LineagePromoterEvaluationViewV1 {
    match result {
        SimV2QueryResultV1::PromoterEvaluation(view) => *view,
        other => panic!("expected PromoterEvaluation, got {other:?}"),
    }
}

#[test]
fn lineage_explorer_real_host_end_to_end() {
    let sim = build_scenario("desktop_living", 600);
    let mut h = Harness::from_sim(sim);
    h.step(600);
    let snapshot = h.snapshot();
    let cells = h.cells(&snapshot);
    assert!(cells.len() > 10, "scenario must produce a real population");

    // Pick the oldest cell (lowest id) and load its real family map.
    let focus = cells.iter().map(|c| c.cell_id).min().unwrap();
    let map = as_map(h.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageMap(Box::new(map_query(snap, focus, 512, None)))
    }));
    assert_eq!(map.focus_cell_id, focus);
    assert!(map.nodes.len() >= 2, "focus should have descendants");
    assert!(map.passport.birth_tick.is_some());
    assert!(map.passport.genome.is_some());
    assert!(!map.energy.samples.is_empty(), "real energy samples");
    assert!(map.energy.samples.iter().all(|s| s.tick <= 600));
    assert!(map.energy.sampling_interval_ticks > 0);
    assert!(
        map.nodes.windows(2).all(|w| w[0].cell_id < w[1].cell_id),
        "nodes sorted by cell id"
    );

    // A confirmed vertical birth exists and points to a real child node.
    let birth = map
        .relations
        .iter()
        .find(|r| r.kind == LineageRelationKindV1::Birth && r.from_cell_id.is_some())
        .expect("real division relation");
    let parent_id = birth.from_cell_id.unwrap();
    let child_id = birth.to_cell_id;
    assert_ne!(parent_id, child_id);
    let child_node = map
        .nodes
        .iter()
        .find(|n| n.cell_id == child_id)
        .expect("child node in map");
    assert_eq!(child_node.parent_cell_id, Some(parent_id));
    assert_eq!(child_node.origin, LineageOriginKindV1::Division);
    assert!(child_node.origin_confirmed);

    // Child passport carries the exact division genome and parent link.
    let child_map = as_map(h.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageMap(Box::new(map_query(snap, child_id, 128, None)))
    }));
    assert_eq!(child_map.passport.parent_cell_id, Some(parent_id));
    assert_eq!(child_map.passport.origin, LineageOriginKindV1::Division);
    assert!(child_map.passport.birth_genome.is_some());

    // Journal pages over the same family snapshot lose and duplicate nothing.
    let full_journal = as_journal(h.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageJournal(Box::new(GetLineageJournalQueryV1 {
            snapshot: snap,
            focus_cell_id: focus,
            page: PageRequestV1 {
                limit: 1024,
                cursor: None,
            },
        }))
    }));
    assert!(!full_journal.events.is_empty());
    assert!(
        full_journal
            .events
            .windows(2)
            .all(|w| (w[0].tick, w[0].event_id) < (w[1].tick, w[1].event_id)),
        "journal strictly ordered"
    );
    let mut paged_events = Vec::new();
    let mut cursor = None;
    loop {
        let page = as_journal(h.complete(|snap| {
            SimV2QueryPayloadV1::GetLineageJournal(Box::new(GetLineageJournalQueryV1 {
                snapshot: snap,
                focus_cell_id: focus,
                page: PageRequestV1 { limit: 3, cursor },
            }))
        }));
        paged_events.extend(page.events.clone());
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
        assert!(paged_events.len() <= full_journal.events.len() + 3);
    }
    let full_ids: BTreeSet<u64> = full_journal.events.iter().map(|e| e.event_id).collect();
    let paged_ids: BTreeSet<u64> = paged_events.iter().map(|e| e.event_id).collect();
    assert_eq!(paged_ids, full_ids, "pagination keeps every journal event");
    assert_eq!(paged_events.len(), full_journal.events.len());

    // Map pagination over the same snapshot has no duplicates or losses.
    let mut paged_cells = Vec::new();
    let mut paged_relations = Vec::new();
    let mut cursor = None;
    loop {
        let page = as_map(h.complete(|snap| {
            SimV2QueryPayloadV1::GetLineageMap(Box::new(map_query(snap, focus, 7, cursor)))
        }));
        paged_cells.extend(page.nodes.iter().map(|n| n.cell_id));
        paged_relations.extend(page.relations.iter().map(|r| r.relation_id));
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
        assert!(paged_cells.len() <= map.nodes.len() + 7);
    }
    let full_map_ids: BTreeSet<u64> = map.nodes.iter().map(|n| n.cell_id).collect();
    let paged_map_ids: BTreeSet<u64> = paged_cells.iter().copied().collect();
    assert_eq!(paged_map_ids, full_map_ids);
    assert_eq!(paged_cells.len(), map.nodes.len());
    let paged_relation_set: BTreeSet<u64> = paged_relations.iter().copied().collect();
    assert_eq!(paged_relation_set.len(), paged_relations.len());
    let full_relation_set: BTreeSet<u64> = map.relations.iter().map(|r| r.relation_id).collect();
    assert_eq!(paged_relation_set, full_relation_set);

    // Dead cells from the same real world remain inspectable through the
    // biography archive; a genuinely unknown cell is reported NotFound.
    if let Some(death) = full_journal
        .events
        .iter()
        .find(|e| e.kind == LineageEventKindV1::Death && e.cell_id != focus)
    {
        let dead_map = as_map(h.complete(|snap| {
            SimV2QueryPayloadV1::GetLineageMap(Box::new(map_query(snap, death.cell_id, 64, None)))
        }));
        assert_eq!(dead_map.passport.status, LineageLifeStatusV1::Dead);
        assert!(dead_map.passport.death_tick.is_some());
        assert!(dead_map.passport.birth_tick.is_some());
    }
    let unknown_snapshot = h.snapshot();
    let unknown = h.query(SimV2QueryPayloadV1::GetLineageMap(Box::new(map_query(
        unknown_snapshot,
        9_999_999,
        16,
        None,
    ))));
    assert_eq!(unknown.status, SimStatus::Rejected, "{unknown:?}");
    match unknown.body {
        SimV2QueryReplyBodyV1::Error(error) => {
            assert!(matches!(
                error.code,
                vitagene_protocol::sim_v2::SimV2ErrorCode::Core(SimErrorCode::NotFound)
            ));
        }
        other => panic!("expected typed NotFound error, got {other:?}"),
    }

    // Real mutation event (desktop_living mutates during these 600 ticks):
    // compare the exact before/after genome versions and check provenance.
    // Mutations may occur in any founder's family, so scan the real journals.
    let mut mutation = None;
    let mut scan_ids: Vec<u64> = cells.iter().map(|c| c.cell_id).collect();
    scan_ids.sort_unstable();
    for id in scan_ids {
        let journal = as_journal(h.complete(|snap| {
            SimV2QueryPayloadV1::GetLineageJournal(Box::new(GetLineageJournalQueryV1 {
                snapshot: snap,
                focus_cell_id: id,
                page: PageRequestV1 {
                    limit: 1024,
                    cursor: None,
                },
            }))
        }));
        if let Some(event) = journal
            .events
            .into_iter()
            .find(|e| e.kind == LineageEventKindV1::Mutation && e.genome_before != e.genome_after)
        {
            mutation = Some(event);
            break;
        }
    }
    let mutation = mutation.expect("real mutation event in some family journal");
    let left = mutation.genome_before.clone().unwrap();
    let right = mutation.genome_after.clone().unwrap();
    let compare = as_compare(h.complete(|snap| {
        SimV2QueryPayloadV1::CompareGenomes(Box::new(CompareLineageGenomesQueryV1 {
            snapshot: snap,
            left: left.clone(),
            right: right.clone(),
            context: Some(LineageCompareContextV1 {
                cell_id: mutation.cell_id,
                parent_cell_id: mutation.related_cell_id,
            }),
            page: PageRequestV1 {
                limit: 256,
                cursor: None,
            },
        }))
    }));
    assert!(compare.available);
    assert!(!compare.summary.identical);
    assert!(!compare.genes.is_empty());
    assert_eq!(
        compare.alignment,
        LineageAlignmentBasisV1::AssumedByPosition,
        "VGEN v1 positional alignment is marked as an assumption"
    );
    assert_eq!(compare.provenance.event_id, Some(mutation.event_id));
    assert!(compare.provenance.confirmed);
    let swapped = as_compare(h.complete(|snap| {
        SimV2QueryPayloadV1::CompareGenomes(Box::new(CompareLineageGenomesQueryV1 {
            snapshot: snap,
            left: right.clone(),
            right: left.clone(),
            context: None,
            page: PageRequestV1 {
                limit: 256,
                cursor: None,
            },
        }))
    }));
    assert!(swapped.available);
    assert!(!swapped.summary.identical);
    assert_eq!(swapped.summary.gene_diffs, compare.summary.gene_diffs);
    assert!(swapped.provenance.event_id.is_none());

    // Relation query: parent -> child, same cell, and two independent founders.
    let direct = as_relationship(h.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageRelationship(Box::new(GetLineageRelationshipQueryV1 {
            snapshot: snap,
            left_cell_id: parent_id,
            right_cell_id: child_id,
        }))
    }));
    assert_eq!(direct.kind, LineageRelationshipKindV1::DirectAncestor);
    assert!(!direct.common_ancestors.is_empty());
    let same = as_relationship(h.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageRelationship(Box::new(GetLineageRelationshipQueryV1 {
            snapshot: snap,
            left_cell_id: child_id,
            right_cell_id: child_id,
        }))
    }));
    assert_eq!(same.kind, LineageRelationshipKindV1::SameCell);
    let founders: Vec<u64> = cells
        .iter()
        .filter(|c| c.birth_depth == 0)
        .map(|c| c.cell_id)
        .collect();
    if founders.len() >= 2 {
        let unrelated = as_relationship(h.complete(|snap| {
            SimV2QueryPayloadV1::GetLineageRelationship(Box::new(GetLineageRelationshipQueryV1 {
                snapshot: snap,
                left_cell_id: founders[0],
                right_cell_id: founders[1],
            }))
        }));
        assert_eq!(unrelated.kind, LineageRelationshipKindV1::Unrelated);
        assert!(unrelated.complete);
        assert!(unrelated.common_ancestors.is_empty());
    }

    // Promoter evaluation is read-only and uses the real snapshot inputs.
    let live_genome = child_map.passport.genome.clone().unwrap();
    let promoter = as_promoter(h.complete(|snap| {
        SimV2QueryPayloadV1::EvaluatePromoters(Box::new(EvaluateLineagePromotersQueryV1 {
            snapshot: snap,
            targets: vec![LineagePromoterTargetV1 {
                cell_id: Some(child_id),
                genome: live_genome.clone(),
                gene_index: 0,
            }],
            energy_q16_16: 41 * 65_536,
        }))
    }));
    assert_eq!(promoter.energy_q16_16, 41 * 65_536);
    assert_eq!(promoter.targets.len(), 1);
    assert_ne!(
        promoter.targets[0].outcome,
        LineagePromoterOutcomeV1::Unavailable
    );

    // Queries did not advance the world or mutate the snapshot binding.
    assert_eq!(h.tick, 600);
    let after = as_map(h.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageMap(Box::new(map_query(snap, focus, 16, None)))
    }));
    assert_eq!(after.snapshot, snapshot);
    assert_eq!(after.passport, map.passport);

    // A stale snapshot is rejected after a real step.
    let old_snapshot = snapshot.clone();
    h.step(1);
    let stale = h.query(SimV2QueryPayloadV1::GetLineageMap(Box::new(map_query(
        old_snapshot,
        focus,
        16,
        None,
    ))));
    assert_eq!(stale.status, SimStatus::Rejected, "{stale:?}");
}

fn as_head(result: SimV2QueryResultV1) -> LineageHeadViewV1 {
    match result {
        SimV2QueryResultV1::LineageHead(view) => *view,
        other => panic!("expected LineageHead, got {other:?}"),
    }
}

fn compare_query(
    snapshot: SnapshotRefV1,
    left: GenomeRefV1,
    right: GenomeRefV1,
    context: Option<LineageCompareContextV1>,
) -> CompareLineageGenomesQueryV1 {
    CompareLineageGenomesQueryV1 {
        snapshot,
        left,
        right,
        context,
        page: PageRequestV1 {
            limit: 256,
            cursor: None,
        },
    }
}

#[test]
fn filter_garden_control_points_tick600_and_1862() {
    let mut h = Harness::from_sim(build_scenario("filter_garden", 600));
    let frame_snapshot = h.snapshot();
    h.step(600);
    let live_snapshot = h.snapshot();

    // GetLineageHead resolves the current committed snapshot even when asked
    // with a stale frame snapshot, without advancing the world.
    let head = as_head(h.complete(|_| {
        SimV2QueryPayloadV1::GetLineageHead(Box::new(GetLineageHeadQueryV1 {
            snapshot: frame_snapshot.clone(),
        }))
    }));
    assert_eq!(head.snapshot, live_snapshot);
    assert_eq!(head.snapshot.tick, 600);
    assert_eq!(head.snapshot.revision, 600);

    // Mandatory control family #8 at tick 600 (8 cells, 2 branches).
    let map8 = as_map(h.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageMap(Box::new(map_query(snap, 8, 128, None)))
    }));
    assert_eq!(map8.family.known_cells, 8);
    let node_genome = |id: u64| -> GenomeRefV1 {
        map8.nodes
            .iter()
            .find(|n| n.cell_id == id)
            .and_then(|n| n.genome.clone())
            .unwrap_or_else(|| panic!("node {id} genome"))
    };
    let map66 = as_map(h.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageMap(Box::new(map_query(snap, 66, 128, None)))
    }));
    assert_eq!(map66.passport.parent_cell_id, Some(24));
    assert_eq!(map66.passport.origin, LineageOriginKindV1::Division);
    assert!(map66.passport.origin_confirmed);
    assert_eq!(map66.passport.birth_tick, Some(388));
    let g24 = map66
        .passport
        .parent_genome_at_division
        .clone()
        .or_else(|| Some(node_genome(24)))
        .expect("genome #24");
    let g66 = map66.passport.genome.clone().expect("genome #66");
    let g42 = node_genome(42);
    let g78 = node_genome(78);
    assert_eq!(node_genome(24), g24);

    // #24 vs #66: exactly one command replacement in Breathe, identical
    // promoter present on both sides, promoter_changed = false.
    let cmp = as_compare(h.complete(|snap| {
        SimV2QueryPayloadV1::CompareGenomes(Box::new(compare_query(
            snap,
            g24.clone(),
            g66.clone(),
            Some(LineageCompareContextV1 {
                cell_id: 66,
                parent_cell_id: Some(24),
            }),
        )))
    }));
    assert!(cmp.available);
    assert_eq!(cmp.summary.gene_diffs, 1);
    assert_eq!(cmp.summary.instruction_diffs, 1);
    assert_eq!(cmp.summary.promoter_changes, 0);
    assert_eq!(cmp.genes.len(), 5);
    let breathe = cmp
        .genes
        .iter()
        .find(|g| g.name_left.as_deref() == Some("Breathe"))
        .expect("Breathe gene");
    assert!(
        breathe.promoter_left.is_some(),
        "equal promoter left present"
    );
    assert!(
        breathe.promoter_right.is_some(),
        "equal promoter right present"
    );
    assert_eq!(breathe.promoter_left, breathe.promoter_right);
    assert!(!breathe.promoter_changed);
    assert_eq!(breathe.instruction_diff_count, 1);
    let row = cmp.instructions.first().expect("instruction row");
    assert_eq!(row.gene_index, breathe.index);
    assert!(row.left_text.as_deref().unwrap_or("").contains("CONVERT"));
    assert!(row.right_text.as_deref().unwrap_or("").contains("CMP"));
    assert!(cmp.provenance.confirmed);
    assert_eq!(
        cmp.provenance.event_kind,
        Some(LineageEventKindV1::Mutation)
    );

    // Swap A/B reverses the direction of the replacement.
    let swapped = as_compare(h.complete(|snap| {
        SimV2QueryPayloadV1::CompareGenomes(Box::new(compare_query(
            snap,
            g66.clone(),
            g24.clone(),
            None,
        )))
    }));
    let row_swapped = swapped.instructions.first().expect("swapped row");
    assert!(
        row_swapped
            .left_text
            .as_deref()
            .unwrap_or("")
            .contains("CMP")
    );
    assert!(
        row_swapped
            .right_text
            .as_deref()
            .unwrap_or("")
            .contains("CONVERT")
    );

    // Equal pairs #24/#42 and #42/#78 are zero differences everywhere while
    // their equal promoters remain available on both sides.
    for (left, right) in [(g24.clone(), g42.clone()), (g42.clone(), g78.clone())] {
        let equal = as_compare(h.complete(|snap| {
            SimV2QueryPayloadV1::CompareGenomes(Box::new(compare_query(
                snap,
                left.clone(),
                right.clone(),
                None,
            )))
        }));
        assert!(equal.available);
        assert!(equal.summary.identical);
        assert_eq!(equal.summary.gene_diffs, 0);
        assert!(equal.instructions.is_empty());
        for gene in &equal.genes {
            assert!(gene.promoter_left.is_some());
            assert!(gene.promoter_right.is_some());
            assert_eq!(gene.promoter_left, gene.promoter_right);
            assert!(!gene.promoter_changed);
        }
    }

    // Promoter check for #24 and #66 Breathe at 41 u uses the real snapshot
    // light input and the player energy override on both sides.
    let eval = as_promoter(h.complete(|snap| {
        SimV2QueryPayloadV1::EvaluatePromoters(Box::new(EvaluateLineagePromotersQueryV1 {
            snapshot: snap,
            targets: vec![
                LineagePromoterTargetV1 {
                    cell_id: Some(24),
                    genome: g24.clone(),
                    gene_index: breathe.index,
                },
                LineagePromoterTargetV1 {
                    cell_id: Some(66),
                    genome: g66.clone(),
                    gene_index: breathe.index,
                },
            ],
            energy_q16_16: 41 * 65_536,
        }))
    }));
    assert_eq!(eval.energy_q16_16, 41 * 65_536);
    assert_eq!(eval.targets.len(), 2);
    assert_eq!(eval.targets[0].promoter, eval.targets[1].promoter);
    assert_eq!(
        eval.targets[0].outcome, eval.targets[1].outcome,
        "same inputs and same promoter must give the same result"
    );
    for target in &eval.targets {
        assert!(target.promoter.is_some());
        let light = target
            .inputs
            .iter()
            .find(|i| i.source_kind == LineageConditionSourceKindV1::Channel && i.source_index == 2)
            .expect("LIGHT input");
        assert_eq!(light.origin, LineageInputOriginV1::Snapshot);
        assert!(light.value_q16_16.is_some());
        let energy = target
            .inputs
            .iter()
            .find(|i| i.source_kind == LineageConditionSourceKindV1::Channel && i.source_index == 1)
            .expect("ENERGY input");
        assert_eq!(energy.origin, LineageInputOriginV1::PlayerOverride);
        assert_eq!(energy.value_q16_16, Some(41 * 65_536));
        assert!(target.conditions.iter().any(|c| {
            c.condition.source_kind == LineageConditionSourceKindV1::Channel
                && c.condition.source_index == 1
                && c.condition.threshold_q16_16 == 2400 * 65_536
        }));
    }
    let mut probe = |energy: i32| {
        as_promoter(h.complete(|snap| {
            SimV2QueryPayloadV1::EvaluatePromoters(Box::new(EvaluateLineagePromotersQueryV1 {
                snapshot: snap,
                targets: vec![
                    LineagePromoterTargetV1 {
                        cell_id: Some(24),
                        genome: g24.clone(),
                        gene_index: breathe.index,
                    },
                    LineagePromoterTargetV1 {
                        cell_id: Some(66),
                        genome: g66.clone(),
                        gene_index: breathe.index,
                    },
                ],
                energy_q16_16: energy,
            }))
        }))
    };
    let at_41 = probe(41 * 65_536);
    let at_2400 = probe(2400 * 65_536);
    assert_eq!(at_2400.targets[0].outcome, at_2400.targets[1].outcome);
    assert_eq!(at_41.targets[0].outcome, at_41.targets[1].outcome);
    // Snapshot light is bright (1 u), so ANY stays false at 41 u and becomes
    // true once the energy threshold 2400 u is reached.
    assert_eq!(
        at_41.targets[0].outcome,
        LineagePromoterOutcomeV1::Unsatisfied
    );
    assert_eq!(
        at_2400.targets[0].outcome,
        LineagePromoterOutcomeV1::Satisfied
    );

    // Queries did not advance the world.
    assert_eq!(h.snapshot(), live_snapshot);

    // Tick 1862: #24 died (tick 1118) with a living branch; #66 died (tick
    // 810) with an extinct branch; founder #8 has children and all
    // descendants distinguished.
    h.step(1262);
    let map24 = as_map(h.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageMap(Box::new(map_query(snap, 24, 128, None)))
    }));
    assert_eq!(map24.passport.status, LineageLifeStatusV1::Dead);
    assert_eq!(map24.passport.death_tick, Some(1118));
    assert_eq!(map24.passport.branch_fate, LineageBranchFateV1::Alive);
    assert!(map24.passport.branch_fate_confirmed);
    assert!(map24.passport.direct_children.value > 0);
    assert!(map24.passport.living_descendants.value > 0);
    let map66_late = as_map(h.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageMap(Box::new(map_query(snap, 66, 128, None)))
    }));
    assert_eq!(map66_late.passport.status, LineageLifeStatusV1::Dead);
    assert_eq!(map66_late.passport.death_tick, Some(810));
    assert_eq!(
        map66_late.passport.branch_fate,
        LineageBranchFateV1::Extinct
    );
    assert!(map66_late.passport.branch_fate_confirmed);
    assert_eq!(map66_late.passport.direct_descendants.value, 0);
    let map8_late = as_map(h.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageMap(Box::new(map_query(snap, 8, 128, None)))
    }));
    assert_eq!(
        map8_late.passport.direct_children.kind,
        LineageCountKindV1::Exact
    );
    assert_eq!(map8_late.passport.direct_children.value, 3);
    assert_eq!(map8_late.passport.living_children.value, 1);
    assert_eq!(map8_late.passport.direct_descendants.value, 7);
    assert_eq!(map8_late.passport.living_descendants.value, 4);
    assert_eq!(map8_late.passport.measured_at_tick, Some(1862));
    let last_sample = map8_late.energy.samples.last().expect("energy samples");
    assert!(last_sample.tick <= 1862);
    assert!(map8_late.passport.energy_q16_16.is_some());
}

/// Prints deterministic facts for the short manual route (not a test gate).
#[test]
#[ignore = "manual route print: run with --ignored --nocapture"]
fn manual_route_filter_garden_facts() {
    let mut h = Harness::from_sim(build_scenario("filter_garden", 600));
    h.step(600);
    let snapshot = h.snapshot();
    let cells = h.cells(&snapshot);
    let ids: BTreeSet<u64> = cells.iter().map(|c| c.cell_id).collect();
    let mut mutation = None;
    let mut death = None;
    for &id in &ids {
        let journal = as_journal(h.complete(|snap| {
            SimV2QueryPayloadV1::GetLineageJournal(Box::new(GetLineageJournalQueryV1 {
                snapshot: snap,
                focus_cell_id: id,
                page: PageRequestV1 {
                    limit: 1024,
                    cursor: None,
                },
            }))
        }));
        if mutation.is_none() {
            mutation = journal.events.iter().find_map(|event| {
                (event.kind == LineageEventKindV1::Mutation).then_some((
                    event.cell_id,
                    event.related_cell_id,
                    event.tick,
                    journal.events.len(),
                    id,
                ))
            });
        }
        if death.is_none() {
            death = journal
                .events
                .iter()
                .find(|event| event.kind == LineageEventKindV1::Death)
                .map(|event| (event.cell_id, event.tick));
        }
    }
    let first = *ids.iter().next().unwrap();
    let first_map = as_map(h.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageMap(Box::new(map_query(snap, first, 128, None)))
    }));
    println!(
        "route filter_garden seed=42 ticks=600 live_cells={} first_cell={} first_family_nodes={} first_family_events={} mutation_cell_related_tick_journal_focus={:?} death_cell_tick={:?}",
        ids.len(),
        first,
        first_map.nodes.len(),
        first_map.focus_events.len(),
        mutation,
        death
    );
}

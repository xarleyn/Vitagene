//! VIT-264 manual benchmark for the lineage explorer on a real scenario.
//! Run: cargo test --release -p vitagene-bench --test lineage_explorer_bench -- --ignored --nocapture
#![forbid(unsafe_code)]
#![allow(dead_code)]

#[path = "../../../apps/headless/src/assets.rs"]
mod assets;
#[path = "../../../apps/headless/src/scenario_json.rs"]
mod scenario_json;
#[path = "../../../apps/headless/src/scenario_shared.rs"]
mod scenario_shared;

use std::collections::BTreeSet;
use std::mem::size_of;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use assets::AssetResolver;
use scenario_shared::{apply_scenario, load_founders, parse_scenario_str, validate_scenario};
use vitagene_bench::memory;
use vitagene_protocol::sim::{
    CellSummaryV1, GenomeRefV1, GetCellsQueryV1, PageRequestV1, SimCommandV1, SimReplyBodyV1,
    SimReplyResultV1, SimRequestV1, SimStatus, SnapshotRefV1, StepCommandV1,
};
use vitagene_protocol::sim_v2_queries::*;
use vitagene_scheduler::{SimConfig, SimHost, Simulation};

const SESSION: u128 = 0x5651_2640;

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

    fn step(&mut self, count: u32) {
        let request = SimRequestV1::command(
            self.next_id(),
            SESSION,
            self.host.world_id(),
            self.host.branch_id(),
            self.host.world_epoch(),
            self.revision,
            SimCommandV1::Step(StepCommandV1 { count }),
        );
        let reply = self.host.request(request).expect("step reply");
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
        let reply = self.host.request(request).expect("cells reply");
        assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
        match reply.body {
            SimReplyBodyV1::Result(SimReplyResultV1::Cells(page)) => page.cells,
            other => panic!("unexpected cells body {other:?}"),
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
            .expect("query transport")
    }

    fn complete(&mut self, payload: SimV2QueryPayloadV1) -> SimV2QueryResultV1 {
        let reply = self.query(payload);
        assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
        reply.validate().expect("valid reply");
        match reply.body {
            SimV2QueryReplyBodyV1::Result(result) => result,
            other => panic!("unexpected body {other:?}"),
        }
    }
}

fn build_scenario(name: &str, mutation_ppm: Option<u32>) -> Simulation {
    build_scenario_custom(name, mutation_ppm, None, None)
}

fn build_scenario_custom(
    name: &str,
    mutation_ppm: Option<u32>,
    initial_cells: Option<u32>,
    side: Option<u32>,
) -> Simulation {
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
    if let Some(ppm) = mutation_ppm {
        config.offspring.mutation_enabled = true;
        config.offspring.mutation_rate_ppm = ppm;
    }
    if let Some(cells) = initial_cells {
        config.initial_cells = cells;
    }
    if let Some(side) = side {
        config.world.width_cells = side;
        config.world.height_cells = side;
    }
    let founders = load_founders(
        &resolver,
        None,
        Some(&scenario),
        loaded.dir.as_deref(),
        &config,
    )
    .unwrap();
    let count = (config.initial_cells as usize).min(founders.roster.len());
    let genomes: Vec<_> = founders.roster[..count]
        .iter()
        .map(|(_, source)| vitagene_genome::assemble(source).unwrap())
        .collect();
    let positions = founders
        .positions
        .as_deref()
        .filter(|positions| positions.len() == config.initial_cells as usize);
    Simulation::new_with_founders_at(config, &genomes, positions).unwrap()
}

fn median_p95_max(samples: &[f64]) -> (f64, f64, f64) {
    if samples.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = sorted[sorted.len() / 2];
    let p95 = sorted[((sorted.len() * 95).div_ceil(100))
        .saturating_sub(1)
        .min(sorted.len() - 1)];
    let max = *sorted.last().unwrap();
    (median, p95, max)
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn map_for(harness: &mut Harness, focus: u64, limit: u32) -> LineageMapViewV1 {
    let snapshot = harness.snapshot();
    match harness.complete(SimV2QueryPayloadV1::GetLineageMap(Box::new(
        GetLineageMapQueryV1 {
            snapshot,
            cell_id: focus,
            expand_cell_id: None,
            max_depth: 4,
            page: PageRequestV1 {
                limit,
                cursor: None,
            },
        },
    ))) {
        SimV2QueryResultV1::LineageMap(view) => *view,
        other => panic!("unexpected map {other:?}"),
    }
}

fn journal_for(harness: &mut Harness, focus: u64, limit: u32) -> LineageJournalViewV1 {
    let snapshot = harness.snapshot();
    match harness.complete(SimV2QueryPayloadV1::GetLineageJournal(Box::new(
        GetLineageJournalQueryV1 {
            snapshot,
            focus_cell_id: focus,
            page: PageRequestV1 {
                limit,
                cursor: None,
            },
        },
    ))) {
        SimV2QueryResultV1::LineageJournal(view) => *view,
        other => panic!("unexpected journal {other:?}"),
    }
}

#[test]
#[ignore = "manual VIT-264 benchmark; run in release with --ignored --nocapture"]
fn lineage_explorer_real_world_benchmark() {
    let ticks = 2400u32;
    let chunk = 60u32;
    let chunks = ticks / chunk;
    println!("bench_world=desktop_living seed=42 ticks={ticks} chunk={chunk}");

    let mem_before = memory::sample();
    let mut closed = Harness::from_sim(build_scenario("desktop_living", None));
    let mut open = Harness::from_sim(build_scenario("desktop_living", None));

    let mut closed_step_ms = Vec::new();
    let mut open_step_ms = Vec::new();
    let mut map_lat = Vec::new();
    let mut map_next_lat = Vec::new();
    let mut journal_lat = Vec::new();
    let mut journal_next_lat = Vec::new();
    let mut compare_lat = Vec::new();
    let mut promoter_lat = Vec::new();
    let mut relationship_lat = Vec::new();
    let mut first_map_lat = None;
    let mut final_map_large_lat = None;
    let mut max_nodes = 0usize;
    let mut max_events = 0usize;
    let mut max_energy_samples = 0usize;
    let mut max_branches = 0usize;

    for index in 0..chunks {
        let t = Instant::now();
        closed.step(chunk);
        closed_step_ms.push(ms(t.elapsed()));

        let t = Instant::now();
        open.step(chunk);
        open_step_ms.push(ms(t.elapsed()));

        // "Open screen": query the real host after a frame/tick checkpoint.
        let snapshot = open.snapshot();
        let cells = open.cells(&snapshot);
        if cells.is_empty() {
            continue;
        }
        let focus = cells.iter().map(|c| c.cell_id).min().unwrap();

        let t = Instant::now();
        let map = map_for(&mut open, focus, 64);
        let map_ms = ms(t.elapsed());
        map_lat.push(map_ms);
        first_map_lat.get_or_insert(map_ms);
        if index + 1 == chunks {
            final_map_large_lat = Some(map_ms);
        }
        max_nodes = max_nodes.max(map.nodes.len());
        max_energy_samples = max_energy_samples.max(map.energy.samples.len());
        max_branches = max_branches.max(map.branches.len());
        if let Some(cursor) = map.next_cursor.clone() {
            let snapshot = open.snapshot();
            let t = Instant::now();
            let page = open.complete(SimV2QueryPayloadV1::GetLineageMap(Box::new(
                GetLineageMapQueryV1 {
                    snapshot,
                    cell_id: focus,
                    expand_cell_id: None,
                    max_depth: 4,
                    page: PageRequestV1 {
                        limit: 64,
                        cursor: Some(cursor),
                    },
                },
            )));
            map_next_lat.push(ms(t.elapsed()));
            assert!(matches!(page, SimV2QueryResultV1::LineageMap(_)));
        }

        let t = Instant::now();
        let journal = journal_for(&mut open, focus, 64);
        journal_lat.push(ms(t.elapsed()));
        max_events = max_events.max(journal.events.len());
        if let Some(cursor) = journal.next_cursor.clone() {
            let snapshot = open.snapshot();
            let t = Instant::now();
            let page = open.complete(SimV2QueryPayloadV1::GetLineageJournal(Box::new(
                GetLineageJournalQueryV1 {
                    snapshot,
                    focus_cell_id: focus,
                    page: PageRequestV1 {
                        limit: 64,
                        cursor: Some(cursor),
                    },
                },
            )));
            journal_next_lat.push(ms(t.elapsed()));
            assert!(matches!(page, SimV2QueryResultV1::LineageJournal(_)));
        }

        // Pick two real genome versions from the map (or compare a genome
        // with itself when the family still has one program).
        let genomes: BTreeSet<GenomeRefV1> = map
            .nodes
            .iter()
            .filter_map(|node| node.genome.clone())
            .collect();
        let mut iter = genomes.iter().cloned();
        let left = iter
            .next()
            .unwrap_or_else(|| map.passport.genome.clone().unwrap());
        let right = iter.next().unwrap_or_else(|| left.clone());
        let snapshot = open.snapshot();
        let t = Instant::now();
        let compare = open.complete(SimV2QueryPayloadV1::CompareGenomes(Box::new(
            CompareLineageGenomesQueryV1 {
                snapshot,
                left,
                right,
                context: None,
                page: PageRequestV1 {
                    limit: 256,
                    cursor: None,
                },
            },
        )));
        compare_lat.push(ms(t.elapsed()));
        assert!(matches!(compare, SimV2QueryResultV1::GenomeComparison(_)));

        if let Some(genome) = map.passport.genome.clone() {
            let snapshot = open.snapshot();
            let t = Instant::now();
            let promoter = open.complete(SimV2QueryPayloadV1::EvaluatePromoters(Box::new(
                EvaluateLineagePromotersQueryV1 {
                    snapshot,
                    targets: vec![LineagePromoterTargetV1 {
                        cell_id: Some(focus),
                        genome,
                        gene_index: 0,
                    }],
                    energy_q16_16: 41 * 65_536,
                },
            )));
            promoter_lat.push(ms(t.elapsed()));
            assert!(matches!(
                promoter,
                SimV2QueryResultV1::PromoterEvaluation(_)
            ));
        }

        if let Some(target) = map
            .relations
            .iter()
            .find(|r| r.to_cell_id != focus)
            .map(|r| r.to_cell_id)
        {
            let snapshot = open.snapshot();
            let t = Instant::now();
            let relation = open.complete(SimV2QueryPayloadV1::GetLineageRelationship(Box::new(
                GetLineageRelationshipQueryV1 {
                    snapshot,
                    left_cell_id: focus,
                    right_cell_id: target,
                },
            )));
            relationship_lat.push(ms(t.elapsed()));
            assert!(matches!(
                relation,
                SimV2QueryResultV1::LineageRelationship(_)
            ));
        }
    }

    // Scan a bounded set of early cell ids at the final snapshot to locate the
    // largest real family and measure its first/multi-page responses.
    let final_snapshot = open.snapshot();
    let final_cells = open.cells(&final_snapshot);
    let mut largest = None;
    for cell in final_cells.iter().map(|c| c.cell_id).take(256) {
        let t = Instant::now();
        let map = map_for(&mut open, cell, 512);
        let latency = ms(t.elapsed());
        if largest
            .as_ref()
            .is_none_or(|(best, _, _): &(usize, u64, f64)| map.nodes.len() > *best)
        {
            largest = Some((map.nodes.len(), cell, latency));
        }
    }
    let mut largest_nodes = 0usize;
    let mut largest_relations = 0usize;
    let mut largest_events = 0usize;
    let mut largest_branches = 0usize;
    let mut largest_map_first_ms = 0.0;
    let mut largest_map_next_next = Vec::new();
    let mut largest_journal_next = Vec::new();
    if let Some((nodes, cell, latency)) = largest {
        largest_nodes = nodes;
        largest_map_first_ms = latency;
        let snapshot = open.snapshot();
        let mut cursor = None;
        loop {
            let t = Instant::now();
            let page = open.complete(SimV2QueryPayloadV1::GetLineageMap(Box::new(
                GetLineageMapQueryV1 {
                    snapshot: snapshot.clone(),
                    cell_id: cell,
                    expand_cell_id: None,
                    max_depth: 4,
                    page: PageRequestV1 {
                        limit: 32,
                        cursor: cursor.clone(),
                    },
                },
            )));
            let elapsed = ms(t.elapsed());
            let SimV2QueryResultV1::LineageMap(page) = page else {
                panic!("expected map page");
            };
            if cursor.is_some() {
                largest_map_next_next.push(elapsed);
            }
            largest_relations = largest_relations.max(page.relations.len());
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        let snapshot = open.snapshot();
        let mut cursor = None;
        loop {
            let t = Instant::now();
            let page = open.complete(SimV2QueryPayloadV1::GetLineageJournal(Box::new(
                GetLineageJournalQueryV1 {
                    snapshot: snapshot.clone(),
                    focus_cell_id: cell,
                    page: PageRequestV1 {
                        limit: 32,
                        cursor: cursor.clone(),
                    },
                },
            )));
            let elapsed = ms(t.elapsed());
            let SimV2QueryResultV1::LineageJournal(page) = page else {
                panic!("expected journal page");
            };
            if cursor.is_some() {
                largest_journal_next.push(elapsed);
            }
            largest_events = largest_events.max(page.events.len());
            largest_branches = largest_branches.max(page.branches.len());
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
    }

    let mem_after = memory::sample();
    let (cm, cp, cx) = median_p95_max(&closed_step_ms);
    let (om, op, ox) = median_p95_max(&open_step_ms);
    let divisor = f64::from(chunk);
    println!(
        "tick_ms closed median={:.3} p95={:.3} max={:.3} | open median={:.3} p95={:.3} max={:.3}",
        cm / divisor,
        cp / divisor,
        cx / divisor,
        om / divisor,
        op / divisor,
        ox / divisor
    );
    for (name, samples) in [
        ("map_first", &map_lat),
        ("map_next", &map_next_lat),
        ("journal_first", &journal_lat),
        ("journal_next", &journal_next_lat),
        ("compare", &compare_lat),
        ("promoter", &promoter_lat),
        ("relationship", &relationship_lat),
    ] {
        let (med, p95, max) = median_p95_max(samples);
        println!(
            "query_ms {name} n={} median={med:.3} p95={p95:.3} max={max:.3}",
            samples.len()
        );
    }
    println!(
        "first_map_ms={:.3} final_large_map_ms={:.3} max_nodes={} max_events={} max_branches={} max_energy_samples={}",
        first_map_lat.unwrap_or(0.0),
        final_map_large_lat.unwrap_or(0.0),
        max_nodes,
        max_events,
        max_branches,
        max_energy_samples
    );
    let (lnm, lnp, lnx) = median_p95_max(&largest_map_next_next);
    let (ljm, ljp, ljx) = median_p95_max(&largest_journal_next);
    println!(
        "largest_family nodes={} relations={} events_page_max={} branches_page_max={} map_first_ms={:.3} map_next n={} median={lnm:.3} p95={lnp:.3} max={lnx:.3} journal_next n={} median={ljm:.3} p95={ljp:.3} max={ljx:.3}",
        largest_nodes,
        largest_relations,
        largest_events,
        largest_branches,
        largest_map_first_ms,
        largest_map_next_next.len(),
        largest_journal_next.len()
    );
    let history_bound = 65_536usize * size_of::<LineageEnergySampleV1>()
        + 65_536usize * size_of::<LineageEnergyDivisionV1>()
        + 16_384usize * 64
        + 65_536usize * 8;
    println!(
        "history_bytes_estimate_bound={} sample_size={} division_size={}",
        history_bound,
        size_of::<LineageEnergySampleV1>(),
        size_of::<LineageEnergyDivisionV1>()
    );
    if let (Some(before), Some(after)) = (mem_before, mem_after) {
        println!(
            "process_rss_before={} process_rss_after={} delta={} peak_after={}",
            before.steady_bytes,
            after.steady_bytes,
            after.steady_bytes.saturating_sub(before.steady_bytes),
            after.peak_bytes
        );
    }

    // Frequent-mutation real world: higher real mutation rate, short window.
    let mut frequent = Harness::from_sim(build_scenario("desktop_living", Some(200_000)));
    let mut frequent_mutations = 0usize;
    let mut compare_at_max = Vec::new();
    let mut last_nodes = 0usize;
    for index in 0..20 {
        frequent.step(chunk);
        let snapshot = frequent.snapshot();
        let cells = frequent.cells(&snapshot);
        if cells.is_empty() {
            continue;
        }
        let focus = cells.iter().map(|c| c.cell_id).min().unwrap();
        let map = map_for(&mut frequent, focus, 512);
        last_nodes = last_nodes.max(map.nodes.len());
        let journal = journal_for(&mut frequent, focus, 512);
        frequent_mutations += journal
            .events
            .iter()
            .filter(|e| e.kind == LineageEventKindV1::Mutation)
            .count();
        if index == 19 {
            let genomes: Vec<GenomeRefV1> = map
                .nodes
                .iter()
                .filter_map(|n| n.genome.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            if genomes.len() >= 2 {
                let snapshot = frequent.snapshot();
                for i in 0..10.min(genomes.len() - 1) {
                    let t = Instant::now();
                    let result = frequent.complete(SimV2QueryPayloadV1::CompareGenomes(Box::new(
                        CompareLineageGenomesQueryV1 {
                            snapshot: snapshot.clone(),
                            left: genomes[i].clone(),
                            right: genomes[i + 1].clone(),
                            context: None,
                            page: PageRequestV1 {
                                limit: 256,
                                cursor: None,
                            },
                        },
                    )));
                    compare_at_max.push(ms(t.elapsed()));
                    assert!(matches!(result, SimV2QueryResultV1::GenomeComparison(_)));
                }
            }
        }
    }
    let (fm, fp, fx) = median_p95_max(&compare_at_max);
    println!(
        "frequent_mutations world=desktop_living seed=42 mutation_rate_ppm=200000 ticks={} max_nodes={} mutation_events_seen_sum={} compare_ms median={:.3} p95={:.3} max={:.3} n={}",
        20 * chunk,
        last_nodes,
        frequent_mutations,
        fm,
        fp,
        fx,
        compare_at_max.len()
    );

    // Single-founder long chain / wide family: a real 48x48 desktop_living
    // world with one founder grows a single family spanning many pages.
    let mut single = Harness::from_sim(build_scenario_custom(
        "desktop_living",
        None,
        Some(1),
        Some(48),
    ));
    let single_ticks = 3600u32;
    let single_start = Instant::now();
    for _ in 0..(single_ticks / chunk) {
        single.step(chunk);
    }
    let single_step_ms = ms(single_start.elapsed());
    let snapshot = single.snapshot();
    let cells = single.cells(&snapshot);
    // The single founder has the lowest cell id; a deep neighbourhood covers
    // the whole real family spanning several map pages.
    let focus = 1u64;
    let t = Instant::now();
    let first = match single.complete(SimV2QueryPayloadV1::GetLineageMap(Box::new(
        GetLineageMapQueryV1 {
            snapshot: snapshot.clone(),
            cell_id: focus,
            expand_cell_id: None,
            max_depth: 16,
            page: PageRequestV1 {
                limit: 512,
                cursor: None,
            },
        },
    ))) {
        SimV2QueryResultV1::LineageMap(page) => *page,
        other => panic!("unexpected map {other:?}"),
    };
    let single_map_first_ms = ms(t.elapsed());
    let mut total_nodes = first.nodes.len();
    let mut total_relations = first.relations.len();
    let max_depth_seen = first
        .nodes
        .iter()
        .filter_map(|n| n.birth_depth)
        .max()
        .unwrap_or(0);
    let mut cursor = first.next_cursor.clone();
    let mut single_map_next = Vec::new();
    while let Some(next) = cursor {
        let snapshot = single.snapshot();
        let t = Instant::now();
        let page = single.complete(SimV2QueryPayloadV1::GetLineageMap(Box::new(
            GetLineageMapQueryV1 {
                snapshot,
                cell_id: focus,
                expand_cell_id: None,
                max_depth: 16,
                page: PageRequestV1 {
                    limit: 512,
                    cursor: Some(next),
                },
            },
        )));
        single_map_next.push(ms(t.elapsed()));
        let SimV2QueryResultV1::LineageMap(page) = page else {
            panic!("expected map page");
        };
        total_nodes += page.nodes.len();
        total_relations += page.relations.len();
        cursor = page.next_cursor;
    }
    let t = Instant::now();
    let mut journal = journal_for(&mut single, focus, 512);
    let single_journal_first_ms = ms(t.elapsed());
    let mut total_events = journal.events.len();
    let mut single_journal_next = Vec::new();
    while let Some(next) = journal.next_cursor.clone() {
        let snapshot = single.snapshot();
        let t = Instant::now();
        let page = single.complete(SimV2QueryPayloadV1::GetLineageJournal(Box::new(
            GetLineageJournalQueryV1 {
                snapshot,
                focus_cell_id: focus,
                page: PageRequestV1 {
                    limit: 512,
                    cursor: Some(next),
                },
            },
        )));
        single_journal_next.push(ms(t.elapsed()));
        let SimV2QueryResultV1::LineageJournal(page) = page else {
            panic!("expected journal page");
        };
        total_events += page.events.len();
        journal = *page;
    }
    let (smn, smp, smx) = median_p95_max(&single_map_next);
    let (sjn, sjp, sjx) = median_p95_max(&single_journal_next);
    println!(
        "single_founder_long_family ticks={} sim_step_ms_total={:.1} live_cells={} family_nodes_total={} map_first_ms={:.3} map_next n={} median={smn:.3} p95={smp:.3} max={smx:.3} map_relations_total={} max_depth_seen={} journal_events_total={} journal_first_ms={:.3} journal_next n={} median={sjn:.3} p95={sjp:.3} max={sjx:.3}",
        single_ticks,
        single_step_ms,
        cells.len(),
        total_nodes,
        single_map_first_ms,
        single_map_next.len(),
        total_relations,
        max_depth_seen,
        total_events,
        single_journal_first_ms,
        single_journal_next.len()
    );
}

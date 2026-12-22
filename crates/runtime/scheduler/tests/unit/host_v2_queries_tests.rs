//! Tests for SimHost v2.1 read-only query execution (VIT-81).

use super::*;
use vitagene_analytics::MetricRow;
use vitagene_core::{CellId, Fx, Tick, Vec2};
use vitagene_genome::assemble;
use vitagene_protocol::career::CellCareerSummary;
use vitagene_protocol::dto::GenomeV1 as ProtocolGenomeV1;
use vitagene_protocol::sim::{
    GetCellQueryV1, GetWorldSummaryQueryV1, PageRequestV1, SimCommandV1, SimQueryV1,
    SimReplyBodyV1, SimReplyResultV1, SimRequestV1, SnapshotRefV1, StepCommandV1,
    SubscribeTraceCommandV1, TraceFilterV1, WorldSummaryV1,
};
use vitagene_protocol::sim_v2::SimV2ErrorV1;
use vitagene_protocol::sim_v2_queries::*;
use vitagene_protocol::{BranchId, WorldId};
use vitagene_world::{FieldChannel, WorldConfig};

const STEAL_ASM: &str =
    "GENE Steal\n    LOAD R0, #0\n    EXCHANGE R0\n    INTEGRATE 1\n    SILENCE Steal\nEND\n";
const DONOR_ASM: &str = "GENE Borrow\n    HALT\nEND\n";
const JOIN_ASM: &str = "GENE Join\n    LOAD R0, #0\n    ATTACH R0\n    SILENCE Join\nEND\n";
const SESSION: u128 = 0x5651_0001;

struct Harness {
    host: SimHost,
    tick: u64,
    revision: u64,
    session: u128,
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
            session: SESSION,
            next_request_id: 1,
        }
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

    fn next_id(&mut self) -> u128 {
        let id = self.next_request_id;
        self.next_request_id = self.next_request_id.saturating_add(1);
        id
    }

    fn v1_command(&mut self, command: SimCommandV1) -> vitagene_protocol::sim::SimReplyV1 {
        let request = SimRequestV1::command(
            self.next_id(),
            self.session,
            self.host.world_id(),
            self.host.branch_id(),
            self.host.world_epoch(),
            self.revision,
            command,
        );
        let reply = self.host.request(request).expect("v1 command reply");
        self.revision = reply.revision;
        reply
    }

    fn subscribe_trace(&mut self, filter: TraceFilterV1, capacity: u32) -> SubscriptionId {
        let reply = self.v1_command(SimCommandV1::SubscribeTrace(SubscribeTraceCommandV1 {
            filter,
            capacity,
        }));
        assert_eq!(reply.status, SimStatus::Applied, "{reply:?}");
        match reply.body {
            SimReplyBodyV1::Result(SimReplyResultV1::TraceSubscription(sub)) => sub.subscription_id,
            other => panic!("unexpected SubscribeTrace body: {other:?}"),
        }
    }

    fn step(&mut self, count: u32) {
        let reply = self.v1_command(SimCommandV1::Step(StepCommandV1 { count }));
        assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
        self.tick = self.tick.saturating_add(u64::from(count));
        self.revision = reply.revision;
    }

    fn v1_summary(&mut self) -> WorldSummaryV1 {
        let request = SimRequestV1::query(
            self.next_id(),
            self.session,
            self.host.world_id(),
            self.host.branch_id(),
            self.host.world_epoch(),
            self.revision,
            SimQueryV1::GetWorldSummary(GetWorldSummaryQueryV1 {
                snapshot: self.snapshot(),
            }),
        );
        let reply = self.host.request(request).expect("summary reply");
        assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
        match reply.body {
            SimReplyBodyV1::Result(SimReplyResultV1::WorldSummary(summary)) => summary,
            other => panic!("unexpected GetWorldSummary body: {other:?}"),
        }
    }

    fn build_request(&mut self, payload: SimV2QueryPayloadV1) -> SimV2QueryRequest {
        let protocol_minor = payload.query_id().protocol_minor();
        SimV2QueryRequest {
            protocol_major: SIM_V2_QUERY_PROTOCOL_MAJOR,
            protocol_minor,
            request_id: self.next_id(),
            session_id: self.session,
            world_id: self.host.world_id(),
            branch_id: self.host.branch_id(),
            world_epoch: self.host.world_epoch(),
            revision: self.revision,
            payload,
        }
    }

    fn send_request(&self, request: SimV2QueryRequest) -> SimV2QueryReply {
        self.host
            .request_v2_query(request)
            .expect("v2 query transport")
    }

    fn send(&mut self, payload: SimV2QueryPayloadV1) -> SimV2QueryReply {
        let request = self.build_request(payload);
        self.send_request(request)
    }

    fn complete(
        &mut self,
        make: impl FnOnce(SnapshotRefV1) -> SimV2QueryPayloadV1,
    ) -> SimV2QueryResultV1 {
        let snapshot = self.snapshot();
        let payload = make(snapshot);
        let reply = self.send(payload);
        expect_completed(reply)
    }
}

fn expect_completed(reply: SimV2QueryReply) -> SimV2QueryResultV1 {
    assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
    reply.validate().expect("valid reply");
    let message = SimV2QueryMessage::Reply(Box::new(reply.clone()));
    let bytes = message.encode().expect("encode reply message");
    let decoded = SimV2QueryMessage::decode(&bytes).expect("decode reply message");
    assert_eq!(decoded, message);
    if let SimV2QueryReplyBodyV1::Result(result) = &reply.body {
        let result_bytes = result.encode().expect("encode standalone result");
        let decoded_result = SimV2QueryResultV1::decode(&result_bytes).expect("decode result");
        assert_eq!(&decoded_result, result);
    }
    match reply.body {
        SimV2QueryReplyBodyV1::Result(result) => result,
        other => panic!("expected result body, got {other:?}"),
    }
}

fn expect_rejected(reply: SimV2QueryReply, expected: SimErrorCode) -> SimV2ErrorV1 {
    assert_eq!(reply.status, SimStatus::Rejected, "{reply:?}");
    reply.validate().expect("valid rejected reply");
    match reply.body {
        SimV2QueryReplyBodyV1::Error(error) => {
            match error.code {
                vitagene_protocol::sim_v2::SimV2ErrorCode::Core(code) => assert_eq!(code, expected),
                other => panic!("expected core error {expected:?}, got {other:?}"),
            }
            error
        }
        other => panic!("expected error body, got {other:?}"),
    }
}

fn intern_asm(sim: &mut Simulation, asm: &str) -> GenomeId {
    let genome = assemble(asm).expect("asm assembles");
    sim.genomes.intern_genome(&genome).expect("intern genome")
}

fn populated_config() -> SimConfig {
    SimConfig {
        initial_cells: 0,
        max_cells: 64,
        seed: 42,
        ..SimConfig::default()
    }
}

struct PopulatedWorld {
    sim: Simulation,
    steal_cell: CellId,
    donor_cell: CellId,
    join_a: CellId,
    join_b: CellId,
    donor_genome: GenomeId,
}

fn build_populated_world(config: SimConfig) -> PopulatedWorld {
    let mut sim = Simulation::from_asm(config, STEAL_ASM).expect("sim builds");
    let recipient_genome = sim.genomes().iter().next().expect("founder").0;
    let donor_genome = intern_asm(&mut sim, DONOR_ASM);
    let join_genome = intern_asm(&mut sim, JOIN_ASM);
    let steal_cell = sim
        .spawn_cell_at(
            recipient_genome,
            Vec2::new(Fx::from_int(4), Fx::from_int(4)),
        )
        .expect("spawn steal");
    let donor_cell = sim
        .spawn_cell_at(
            donor_genome,
            Vec2::new(Fx::from_raw(5 * 65_536 + 32_768), Fx::from_int(4)),
        )
        .expect("spawn donor");
    let join_a = sim
        .spawn_cell_at(join_genome, Vec2::new(Fx::from_int(12), Fx::from_int(12)))
        .expect("spawn join a");
    let join_b = sim
        .spawn_cell_at(
            join_genome,
            Vec2::new(Fx::from_raw(13 * 65_536 + 32_768), Fx::from_int(12)),
        )
        .expect("spawn join b");
    PopulatedWorld {
        sim,
        steal_cell,
        donor_cell,
        join_a,
        join_b,
        donor_genome,
    }
}

fn full_trace_filter(cell_ids: Vec<u64>) -> TraceFilterV1 {
    TraceFilterV1 {
        cell_ids,
        gene_ids: Vec::new(),
        opcode_mask: None,
        only_faults: false,
        include_registers: true,
        include_memory_writes: true,
        include_intents: true,
    }
}

fn set_snapshot(payload: &mut SimV2QueryPayloadV1, snapshot: SnapshotRefV1) {
    match payload {
        SimV2QueryPayloadV1::GetCellVm(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetField(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetOrganism(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetLineage(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetAnalytics(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetMilestones(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetBranches(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetTraceV2(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetPhenotype(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetPhenotypeTable(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetCellScorecard(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetGenomeLeaderboard(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetGenomeScorecard(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetEnergyLedger(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetLineageMap(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetLineageJournal(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::CompareGenomes(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::EvaluatePromoters(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetLineageRelationship(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetLineageHead(query) => query.snapshot = snapshot,
    }
}

fn all_query_payloads(
    snapshot: SnapshotRefV1,
    subscription: SubscriptionId,
    _steal_cell: CellId,
    donor_cell: CellId,
    join_a: CellId,
) -> Vec<SimV2QueryPayloadV1> {
    vec![
        SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
            snapshot: snapshot.clone(),
            cell_id: donor_cell.raw(),
        })),
        SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
            snapshot: snapshot.clone(),
            range: FieldTileRangeV1 {
                field_id: 1,
                layer: 0,
                min_chunk_x: 0,
                min_chunk_y: 0,
                max_chunk_x: 0,
                max_chunk_y: 0,
            },
            page: PageRequestV1 {
                limit: 256,
                cursor: None,
            },
        })),
        SimV2QueryPayloadV1::GetOrganism(Box::new(GetOrganismQueryV1 {
            snapshot: snapshot.clone(),
            anchor_cell_id: join_a.raw(),
            page: PageRequestV1 {
                limit: 256,
                cursor: None,
            },
        })),
        SimV2QueryPayloadV1::GetLineage(Box::new(GetLineageQueryV1 {
            snapshot: snapshot.clone(),
            start_lineage_id: None,
            include_events: true,
            page: PageRequestV1 {
                limit: 4096,
                cursor: None,
            },
        })),
        SimV2QueryPayloadV1::GetAnalytics(Box::new(GetAnalyticsQueryV1 {
            snapshot: snapshot.clone(),
            from_tick: 0,
            to_tick: u64::MAX,
            max_samples: 1024,
        })),
        SimV2QueryPayloadV1::GetMilestones(Box::new(GetMilestonesQueryV1 {
            snapshot: snapshot.clone(),
            include_detector_state: true,
            page: PageRequestV1 {
                limit: 1024,
                cursor: None,
            },
        })),
        SimV2QueryPayloadV1::GetBranches(Box::new(GetBranchesQueryV1 {
            snapshot: snapshot.clone(),
            page: PageRequestV1 {
                limit: 1024,
                cursor: None,
            },
        })),
        SimV2QueryPayloadV1::GetTraceV2(Box::new(GetTraceV2QueryV1 {
            snapshot,
            subscription_id: subscription,
            page: PageRequestV1 {
                limit: 4096,
                cursor: None,
            },
        })),
    ]
}

fn run_all_queries(
    harness: &mut Harness,
    subscription: SubscriptionId,
    _steal_cell: CellId,
    donor_cell: CellId,
    join_a: CellId,
) -> Vec<SimV2QueryResultV1> {
    let snapshot = harness.snapshot();
    let payloads = all_query_payloads(snapshot, subscription, _steal_cell, donor_cell, join_a);
    payloads
        .into_iter()
        .map(|payload| expect_completed(harness.send(payload)))
        .collect()
}

#[test]
fn v2_analytics_omits_only_unrepresentable_field_totals() {
    let config = SimConfig {
        nutrients_uniform_raw: i32::MAX,
        ..populated_config()
    };
    let mut harness = Harness::from_sim(Simulation::from_asm(config, DONOR_ASM).unwrap());
    harness.step(60);
    let result = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetAnalytics(Box::new(GetAnalyticsQueryV1 {
            snapshot,
            from_tick: 0,
            to_tick: 60,
            max_samples: 1,
        }))
    });
    let SimV2QueryResultV1::Analytics(view) = result else {
        panic!("expected Analytics result");
    };
    let fields = &view.samples[0].field_totals;
    assert_eq!(fields.len(), FieldChannel::COUNT - 1);
    assert!(
        fields
            .iter()
            .all(|f| f.field_id != FieldChannel::Nutrients.index() as u16)
    );
    assert!(
        fields
            .iter()
            .any(|f| f.field_id == FieldChannel::Toxins.index() as u16 && f.total_q16_16 == 0)
    );
}

#[test]
fn v2_queries_return_canonical_deterministic_results_on_populated_host() {
    let setup = build_populated_world(populated_config());
    let control_setup = build_populated_world(populated_config());
    let steal_cell = setup.steal_cell;
    let donor_cell = setup.donor_cell;
    let join_a = setup.join_a;
    let join_b = setup.join_b;
    let donor_genome = setup.donor_genome;
    let mut control = control_setup.sim;
    control.run_ticks(60).unwrap();
    assert!(control.audit().balanced);
    assert!(!control.bonds().is_empty(), "join pair forms a bond");
    assert_eq!(control.counters().hgt_integrations, 1);

    let mut harness = Harness::from_sim(setup.sim);
    let subscription = harness.subscribe_trace(
        full_trace_filter(vec![
            steal_cell.raw(),
            donor_cell.raw(),
            join_a.raw(),
            join_b.raw(),
        ]),
        1024,
    );
    harness.step(60);
    let before_summary = harness.v1_summary();

    let first = run_all_queries(&mut harness, subscription, steal_cell, donor_cell, join_a);
    let second = run_all_queries(&mut harness, subscription, steal_cell, donor_cell, join_a);
    assert_eq!(
        first, second,
        "v2 queries are deterministic read-only views"
    );
    let after_summary = harness.v1_summary();
    assert_eq!(
        before_summary, after_summary,
        "v2 queries must not mutate state"
    );

    // 0: GetCellVm matches Simulation::vm_state for the live cell.
    let SimV2QueryResultV1::CellVm(cell_vm) = &first[0] else {
        panic!("expected CellVm result");
    };
    let expected_vm = control.vm_state(donor_cell).expect("control vm state");
    assert_eq!(cell_vm.snapshot, harness.snapshot());
    assert_eq!(cell_vm.cell_id, donor_cell.raw());
    assert_eq!(cell_vm.vm_tick, expected_vm.tick);
    assert_eq!(cell_vm.ip, expected_vm.ip);
    assert_eq!(cell_vm.registers, expected_vm.registers.to_vec());
    assert_eq!(cell_vm.memory, expected_vm.memory.to_vec());
    assert_eq!(cell_vm.halted, expected_vm.halted);
    assert_eq!(cell_vm.fuel_q16_16, expected_vm.fuel.max(0) as u32);
    assert_eq!(cell_vm.faults, expected_vm.faults);
    assert_eq!(cell_vm.gene_count, 1);
    assert_eq!(cell_vm.gene_states.len(), 1);
    assert_eq!(
        cell_vm.promoter_reasons,
        vec![SimV2PromoterReason::NoConditions]
    );
    assert_eq!(cell_vm.gene_states, vec![SimV2GeneState::Halted]);
    assert_eq!(cell_vm.epigenome, vec![0x01]);
    assert_eq!(cell_vm.stop_reason, None);
    assert_eq!(cell_vm.active_gene, None);
    assert_eq!(
        cell_vm.flags,
        (if expected_vm.flags.eq { 1 } else { 0 })
            | (if expected_vm.flags.lt { 2 } else { 0 })
            | (if expected_vm.flags.gt { 4 } else { 0 })
    );

    // 1: GetField returns real nutrient tiles (with zero padding outside the
    // 32x32 field grid inside the 64x64 DTO tile) and full metadata catalog.
    let SimV2QueryResultV1::FieldTiles(field) = &first[1] else {
        panic!("expected FieldTiles result");
    };
    assert_eq!(field.field_id, 1);
    assert_eq!(field.layer, 0);
    assert_eq!(field.channel, SimV2FieldChannel::Nutrients);
    assert_eq!(field.scale, SimV2FieldScale::Absolute);
    assert!(!field.derived);
    assert!(field.units.is_some());
    assert_eq!(field.tile_width, 64);
    assert_eq!(field.tile_height, 64);
    assert_eq!(field.catalog.len(), 7);
    assert_eq!(field.tiles.len(), 1);
    let tile = &field.tiles[0];
    assert_eq!((tile.chunk_x, tile.chunk_y), (0, 0));
    assert_eq!(tile.values_q16_16.len(), 4096);
    let nutrients = control.world().fields().current(FieldChannel::Nutrients);
    let width = control.world().width_cells() as usize;
    let height = control.world().height_cells() as usize;
    for ly in 0..64usize {
        for lx in 0..64usize {
            let got = tile.values_q16_16[ly * 64 + lx];
            if lx < width && ly < height {
                let expected = nutrients[ly * width + lx].raw();
                assert_eq!(got, expected, "nutrient tile cell ({lx},{ly})");
            } else {
                assert_eq!(got, 0, "outside world padding ({lx},{ly})");
            }
        }
    }

    // 2: GetOrganism derives the connected component from live bonds.
    let SimV2QueryResultV1::Organism(organism) = &first[2] else {
        panic!("expected Organism result");
    };
    assert_eq!(organism.anchor_cell_id, join_a.raw());
    assert_eq!(organism.organism_id, organism.cell_ids[0]);
    assert_eq!(
        organism.cell_ids,
        vec![
            join_a.raw().min(join_b.raw()),
            join_a.raw().max(join_b.raw())
        ]
    );
    assert_eq!(organism.component_cell_count, 2);
    assert_eq!(organism.next_cursor, None);

    // 3: GetLineage maps the real DAG records + HGT event and mutation.
    let SimV2QueryResultV1::Lineage(lineage) = &first[3] else {
        panic!("expected Lineage result");
    };
    assert_eq!(lineage.nodes.len(), control.lineage().len());
    assert!(
        lineage
            .nodes
            .windows(2)
            .all(|w| w[0].lineage_id < w[1].lineage_id)
    );
    let hgt_record = control
        .lineage()
        .iter()
        .find(|record| record.mutation_kind == vitagene_lineage::MutationKind::HorizontalTransfer)
        .expect("HGT lineage record");
    let recipient_record_id = hgt_record.event_id.raw();
    let donor_record_id = control
        .lineage()
        .record(donor_genome)
        .expect("donor record")
        .event_id
        .raw();
    let hgt_event = lineage
        .events
        .iter()
        .find_map(|event| match &event.payload {
            LineageEventPayloadV1::HorizontalTransfer {
                donor_lineage_id,
                recipient_lineage_id,
                recipient_cell_id,
                genome,
            } => Some((
                *donor_lineage_id,
                *recipient_lineage_id,
                *recipient_cell_id,
                genome.clone(),
            )),
            _ => None,
        })
        .expect("horizontal transfer event");
    assert_eq!(hgt_event.0, donor_record_id);
    assert_eq!(hgt_event.1, recipient_record_id);
    assert_eq!(hgt_event.2, steal_cell.raw());
    let recipient_genome = control.cells().get(steal_cell).unwrap().genome;
    let expected_ref = control
        .genomes()
        .get_bytes(recipient_genome)
        .map(|bytes| GenomeRefV1::new(1, ProtocolGenomeV1::compute_genome_hash(1, bytes)))
        .expect("recipient genome bytes");
    assert_eq!(hgt_event.3, expected_ref);
    let hgt_node = lineage
        .nodes
        .iter()
        .find(|node| node.lineage_id == recipient_record_id)
        .expect("HGT node");
    assert_eq!(hgt_node.parent_lineage_id, Some(1));
    assert_eq!(hgt_node.birth_depth, 1);
    assert_eq!(hgt_node.mutation_count, 1);
    assert!(
        lineage
            .events
            .iter()
            .any(|event| matches!(event.payload, LineageEventPayloadV1::Birth { .. }))
    );
    assert!(
        lineage
            .events
            .iter()
            .any(|event| matches!(event.payload, LineageEventPayloadV1::Mutation { .. }))
    );

    // 4: GetAnalytics returns the real 1 Hz metric row and latest field totals.
    let SimV2QueryResultV1::Analytics(analytics) = &first[4] else {
        panic!("expected Analytics result");
    };
    let expected_row = control.metrics().last().copied().expect("metric row");
    let sample = analytics
        .samples
        .iter()
        .find(|sample| sample.tick == 60)
        .expect("tick 60 analytics sample");
    assert_eq!(sample.cell_count, expected_row.cell_count);
    assert_eq!(sample.organism_count, expected_row.organism_count);
    assert_eq!(sample.unique_genomes, expected_row.unique_genomes);
    assert_eq!(sample.max_birth_depth, expected_row.max_birth_depth);
    assert_eq!(
        sample.median_birth_depth_x2,
        expected_row.median_birth_depth_x2
    );
    assert_eq!(
        sample.mean_energy_q16_16,
        expected_row.mean_energy.map(|value| value.to_raw())
    );
    assert_eq!(sample.field_totals.len(), FieldChannel::COUNT);
    for (total, channel) in sample.field_totals.iter().zip(FieldChannel::ALL) {
        assert_eq!(total.field_id, channel.index() as u16);
        let expected = i32::try_from(control.world().field_total_raw(channel)).unwrap();
        assert_eq!(total.total_q16_16, expected);
    }
    assert!(!analytics.truncated);

    // 5: GetMilestones exposes canonical derived detector state.
    let SimV2QueryResultV1::Milestones(milestones) = &first[5] else {
        panic!("expected Milestones result");
    };
    let state = milestones
        .detector_state
        .as_ref()
        .expect("detector state requested");
    assert_eq!(state.schema_version, 1);
    assert_eq!(state.crash.samples.len(), 1);
    assert_eq!(state.crash.samples[0].tick, 60);
    assert_eq!(state.crash.samples[0].population, 4);
    assert!(state.crash.armed);
    assert!(state.extinction.seen_life);
    assert_eq!(state.extinction.last_nonzero_population, 4);
    assert_eq!(state.generation.overall_high_water_q16_16, Some(0));
    assert_eq!(state.generation.overall_high_water_x2, Some(0));
    assert_eq!(state.generation.next_generation_threshold, 100);
    // Three founding genomes, with both joiners sharing their lineage.
    assert_eq!(state.generation.per_lineage_high_water.len(), 3);
    assert_eq!(
        state.generation.per_lineage_high_water[0].high_water_q16_16,
        0
    );
    assert_eq!(
        state.generation.per_lineage_next_threshold[0].threshold,
        100
    );
    assert!(state.cooldowns.is_empty());
    assert!(state.emitted_counts.is_empty());

    // 6: GetBranches returns real world metadata and current branch view.
    let SimV2QueryResultV1::Branches(branches) = &first[6] else {
        panic!("expected Branches result");
    };
    assert_eq!(branches.world.world_id, harness.host.world_id());
    assert_eq!(branches.world.seed, 42);
    assert_eq!(branches.world.tick_rate_hz, 60);
    assert_eq!(branches.world.chunk_size, 16);
    assert_eq!(branches.world.width_chunks, control.world().chunks_x());
    assert_eq!(branches.world.height_chunks, control.world().chunks_y());
    assert_eq!(branches.world.topology, SimV2Topology::Toroidal);
    assert_eq!(branches.world.scenario_id, "default");
    assert_eq!(branches.world.isa_version, 1);
    assert_eq!(
        branches.world.ruleset_version,
        crate::Ruleset::Ecology as u32
    );
    assert!(!branches.world.determinism_profile.is_empty());
    assert_eq!(branches.current_branch_id, harness.host.branch_id());
    assert_eq!(branches.branches.len(), 1);
    assert_eq!(branches.branches[0].branch_id, harness.host.branch_id());
    assert_eq!(branches.branches[0].branch_name, "main");
    assert!(branches.branches[0].is_current);
    assert_eq!(branches.branches[0].parent_branch_id, None);

    // 7: GetTraceV2 maps captured VIT-44 data into v2 fields.
    let SimV2QueryResultV1::TraceV2(trace) = &first[7] else {
        panic!("expected TraceV2 result");
    };
    assert_eq!(trace.subscription_id, subscription);
    assert_eq!(trace.world_epoch, harness.host.world_epoch());
    assert_eq!(trace.branch_id, harness.host.branch_id());
    assert_eq!(trace.capacity, 1024);
    assert!(!trace.entries.is_empty());
    assert!(
        trace
            .entries
            .windows(2)
            .all(|w| w[0].sequence < w[1].sequence)
    );
    let load = trace
        .entries
        .iter()
        .find(|entry| entry.cell_id == steal_cell.raw() && entry.ip_before == 0)
        .expect("STEAL LOAD trace entry");
    assert_eq!(load.ip_after, 1);
    assert_eq!(load.budget_before, 32);
    assert_eq!(load.budget_after, 31);
    assert_eq!(load.promoter_reason, SimV2PromoterReason::NoConditions);
    assert_eq!(load.intent, None);
    let exchange = trace
        .entries
        .iter()
        .find(|entry| entry.cell_id == steal_cell.raw() && entry.ip_before == 1)
        .expect("STEAL EXCHANGE trace entry");
    assert_eq!(exchange.ip_after, 2);
    assert_eq!(exchange.budget_before, 31);
    assert_eq!(exchange.budget_after, 30);
    assert_eq!(exchange.promoter_reason, SimV2PromoterReason::NoConditions);
    assert_eq!(exchange.hit_count, 1);
    assert!(matches!(
        exchange.intent,
        Some(ActionIntentPayloadV1::Exchange { partner: 0 })
    ));
    let integrate = trace
        .entries
        .iter()
        .find(|entry| entry.cell_id == steal_cell.raw() && entry.ip_before == 2)
        .expect("INTEGRATE trace entry");
    assert_eq!(integrate.ip_after, 3);
    assert_eq!(integrate.budget_before, 30);
    assert_eq!(integrate.budget_after, 29);
    assert!(matches!(
        integrate.intent,
        Some(ActionIntentPayloadV1::Integrate { locus: 1 })
    ));
    let donor_entries: Vec<&TraceEntryV2> = trace
        .entries
        .iter()
        .filter(|entry| entry.cell_id == donor_cell.raw())
        .collect();
    assert!(donor_entries.len() >= 2);
    assert_eq!(donor_entries[0].hit_count, 1);
    assert_eq!(donor_entries[1].hit_count, 2);
    assert_eq!(
        donor_entries.last().unwrap().hit_count as usize,
        donor_entries.len()
    );
    assert_eq!(donor_entries[0].intent, None);
    assert_eq!(
        donor_entries[0].promoter_reason,
        SimV2PromoterReason::NoConditions
    );
    assert_eq!(donor_entries[0].budget_before, 32);
    assert_eq!(donor_entries[0].budget_after, 31);
    assert!(!trace.entries.iter().any(|entry| entry.fault.is_some()));
}

#[test]
fn v2_query_request_validation_limits_cursors_and_staleness_errors() {
    let setup = build_populated_world(populated_config());
    let steal_cell = setup.steal_cell;
    let donor_cell = setup.donor_cell;
    let join_a = setup.join_a;
    let join_b = setup.join_b;
    let mut harness = Harness::from_sim(setup.sim);
    let subscription = harness.subscribe_trace(
        full_trace_filter(vec![steal_cell.raw(), donor_cell.raw()]),
        64,
    );
    harness.step(4);
    let old_snapshot = harness.snapshot();

    // Invalid request payloads (DTO validation) -> typed InvalidPayload.
    let invalid_analytics = GetAnalyticsQueryV1 {
        snapshot: harness.snapshot(),
        from_tick: 0,
        to_tick: 10,
        max_samples: 0,
    };
    let reply = harness.send(SimV2QueryPayloadV1::GetAnalytics(Box::new(
        invalid_analytics,
    )));
    expect_rejected(reply, SimErrorCode::InvalidPayload);

    let invalid_field = GetFieldQueryV1 {
        snapshot: harness.snapshot(),
        range: FieldTileRangeV1 {
            field_id: 0,
            layer: 0,
            min_chunk_x: 0,
            min_chunk_y: 0,
            max_chunk_x: 16,
            max_chunk_y: 16,
        },
        page: PageRequestV1 {
            limit: 1,
            cursor: None,
        },
    };
    let reply = harness.send(SimV2QueryPayloadV1::GetField(Box::new(invalid_field)));
    expect_rejected(reply, SimErrorCode::InvalidPayload);

    let invalid_page = GetOrganismQueryV1 {
        snapshot: harness.snapshot(),
        anchor_cell_id: join_a.raw(),
        page: PageRequestV1 {
            limit: 0,
            cursor: None,
        },
    };
    let reply = harness.send(SimV2QueryPayloadV1::GetOrganism(Box::new(invalid_page)));
    expect_rejected(reply, SimErrorCode::InvalidPayload);

    // Domain not-found errors.
    let reply = harness.send(SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
        snapshot: harness.snapshot(),
        cell_id: 9999,
    })));
    expect_rejected(reply, SimErrorCode::NotFound);
    let reply = harness.send(SimV2QueryPayloadV1::GetOrganism(Box::new(
        GetOrganismQueryV1 {
            snapshot: harness.snapshot(),
            anchor_cell_id: 9999,
            page: PageRequestV1 {
                limit: 16,
                cursor: None,
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::NotFound);
    let reply = harness.send(SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
        snapshot: harness.snapshot(),
        range: FieldTileRangeV1 {
            field_id: 99,
            layer: 0,
            min_chunk_x: 0,
            min_chunk_y: 0,
            max_chunk_x: 0,
            max_chunk_y: 0,
        },
        page: PageRequestV1 {
            limit: 1,
            cursor: None,
        },
    })));
    expect_rejected(reply, SimErrorCode::NotFound);
    let reply = harness.send(SimV2QueryPayloadV1::GetTraceV2(Box::new(
        GetTraceV2QueryV1 {
            snapshot: harness.snapshot(),
            subscription_id: SubscriptionId(9999),
            page: PageRequestV1 {
                limit: 16,
                cursor: None,
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::NotFound);

    // Malformed cursors are typed InvalidPayload.
    let reply = harness.send(SimV2QueryPayloadV1::GetOrganism(Box::new(
        GetOrganismQueryV1 {
            snapshot: harness.snapshot(),
            anchor_cell_id: join_a.raw(),
            page: PageRequestV1 {
                limit: 16,
                cursor: Some(vec![1, 2, 3]),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::InvalidPayload);
    let reply = harness.send(SimV2QueryPayloadV1::GetTraceV2(Box::new(
        GetTraceV2QueryV1 {
            snapshot: harness.snapshot(),
            subscription_id: subscription,
            page: PageRequestV1 {
                limit: 16,
                cursor: Some(vec![0; 60]),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::InvalidPayload);

    // Stale snapshot/revision/epoch and unknown world errors.
    let stale_snapshot = old_snapshot.clone();
    harness.step(2);
    let payload = SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
        snapshot: stale_snapshot,
        cell_id: donor_cell.raw(),
    }));
    let request = harness.build_request(payload);
    let reply = harness.send_request(request);
    expect_rejected(reply, SimErrorCode::StaleSnapshot);

    let payload = SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
        snapshot: harness.snapshot(),
        cell_id: donor_cell.raw(),
    }));
    let mut request = harness.build_request(payload);
    request.revision = harness.revision.saturating_sub(1);
    let reply = harness.send_request(request);
    expect_rejected(reply, SimErrorCode::RevisionConflict);

    let mut stale_epoch_payload = SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
        snapshot: harness.snapshot(),
        cell_id: donor_cell.raw(),
    }));
    let alt_branch = BranchId::from_bytes([0x5A; 16]);
    let mut alt_snapshot = harness.snapshot();
    alt_snapshot.branch_id = alt_branch;
    set_snapshot(&mut stale_epoch_payload, alt_snapshot);
    let mut stale_epoch_request = harness.build_request(stale_epoch_payload);
    stale_epoch_request.branch_id = alt_branch;
    let reply = harness.send_request(stale_epoch_request);
    expect_rejected(reply, SimErrorCode::StaleEpoch);

    let payload = SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
        snapshot: harness.snapshot(),
        cell_id: donor_cell.raw(),
    }));
    let mut request = harness.build_request(payload);
    request.world_id = WorldId::from_bytes([0xAB; 16]);
    let reply = harness.send_request(request);
    expect_rejected(reply, SimErrorCode::NotFound);

    // Token-bearing snapshots are not issued by this host -> stale.
    let token_snapshot = SnapshotRefV1 {
        snapshot_token: Some(vec![1, 2, 3]),
        ..harness.snapshot()
    };
    let reply = harness.send(SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
        snapshot: token_snapshot,
        cell_id: donor_cell.raw(),
    })));
    expect_rejected(reply, SimErrorCode::StaleSnapshot);

    // Organism paging (limit 1), cursor filter/staleness and tamper checks.
    let page1 = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetOrganism(Box::new(GetOrganismQueryV1 {
            snapshot,
            anchor_cell_id: join_a.raw(),
            page: PageRequestV1 {
                limit: 1,
                cursor: None,
            },
        }))
    });
    let SimV2QueryResultV1::Organism(page1) = page1 else {
        panic!("expected Organism page");
    };
    assert_eq!(page1.cell_ids, vec![join_a.raw().min(join_b.raw())]);
    let cursor = page1.next_cursor.expect("more component cells");
    let page2 = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetOrganism(Box::new(GetOrganismQueryV1 {
            snapshot,
            anchor_cell_id: join_a.raw(),
            page: PageRequestV1 {
                limit: 1,
                cursor: Some(cursor.clone()),
            },
        }))
    });
    let SimV2QueryResultV1::Organism(page2) = page2 else {
        panic!("expected Organism page2");
    };
    assert_eq!(page2.cell_ids, vec![join_a.raw().max(join_b.raw())]);
    assert_eq!(page2.next_cursor, None);
    let reply = harness.send(SimV2QueryPayloadV1::GetOrganism(Box::new(
        GetOrganismQueryV1 {
            snapshot: harness.snapshot(),
            anchor_cell_id: join_b.raw(),
            page: PageRequestV1 {
                limit: 1,
                cursor: Some(cursor.clone()),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::StaleSnapshot);
    let mut tampered = cursor.clone();
    tampered[0] ^= 0xFF;
    let reply = harness.send(SimV2QueryPayloadV1::GetOrganism(Box::new(
        GetOrganismQueryV1 {
            snapshot: harness.snapshot(),
            anchor_cell_id: join_a.raw(),
            page: PageRequestV1 {
                limit: 1,
                cursor: Some(tampered),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::InvalidPayload);
    let old_cursor = cursor.clone();
    harness.step(1);
    let reply = harness.send(SimV2QueryPayloadV1::GetOrganism(Box::new(
        GetOrganismQueryV1 {
            snapshot: harness.snapshot(),
            anchor_cell_id: join_a.raw(),
            page: PageRequestV1 {
                limit: 1,
                cursor: Some(old_cursor),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::StaleSnapshot);

    // Same request_id with different payload after a cached success.
    let payload = SimV2QueryPayloadV1::GetBranches(Box::new(GetBranchesQueryV1 {
        snapshot: harness.snapshot(),
        page: PageRequestV1 {
            limit: 16,
            cursor: None,
        },
    }));
    let request = harness.build_request(payload);
    let reply = harness.send_request(request.clone());
    expect_completed(reply);
    let mut conflicting = request.clone();
    conflicting.payload = SimV2QueryPayloadV1::GetBranches(Box::new(GetBranchesQueryV1 {
        snapshot: harness.snapshot(),
        page: PageRequestV1 {
            limit: 4,
            cursor: None,
        },
    }));
    let reply = harness.send_request(conflicting);
    expect_rejected(reply, SimErrorCode::RequestIdConflict);
}

fn field_test_host() -> Harness {
    let config = SimConfig {
        initial_cells: 1,
        max_cells: 4,
        seed: 7,
        world: WorldConfig::new(128, 128, Fx::ONE).with_chunk_size(64),
        ..SimConfig::default()
    };
    let sim = Simulation::from_asm(config, G0_PHOTOTROPH_ASM).expect("big sim");
    Harness::from_sim(sim)
}

#[test]
fn field_cache_replays_original_page_bytes_through_the_full_fifo_window() {
    let mut h = field_test_host();
    let page = |snapshot, field_id| {
        SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
            snapshot,
            range: FieldTileRangeV1 {
                field_id,
                layer: 0,
                min_chunk_x: 0,
                min_chunk_y: 0,
                max_chunk_x: 1,
                max_chunk_y: 1,
            },
            page: PageRequestV1 {
                limit: 3,
                cursor: None,
            },
        }))
    };
    let original = h.build_request(page(h.snapshot(), 0));
    let bytes = SimV2QueryMessage::Request(Box::new(original.clone()))
        .encode()
        .unwrap();
    let first = h.host.request_v2_query_bytes(&bytes).unwrap();
    let SimV2QueryMessage::Reply(reply) = SimV2QueryMessage::decode(&first).unwrap() else {
        panic!("expected field reply");
    };
    let SimV2QueryResultV1::FieldTiles(fields) = expect_completed(*reply) else {
        panic!("expected field page");
    };
    assert_eq!(fields.tiles.len(), 3);
    assert!(fields.next_cursor.is_some());
    h.step(1);
    for _ in 1..MAX_REQUEST_CACHE {
        let reply = h.send(page(h.snapshot(), 1));
        assert_eq!(reply.status, SimStatus::Completed);
    }
    // Rejections do not evict successes. A retry is still bound to the old
    // page, including its cursor, revision, accepted tick and layer catalog.
    let error = expect_rejected(h.send(page(h.snapshot(), 99)), SimErrorCode::NotFound);
    assert!(!error.retryable);
    let mut conflicting = original.clone();
    conflicting.payload = page(fields.snapshot, 1);
    let error = expect_rejected(h.send_request(conflicting), SimErrorCode::RequestIdConflict);
    assert!(!error.retryable);
    assert!(h.host.request_v2_query_bytes(&bytes).unwrap() == first);

    // Replaying the first request must not move it to the back of the FIFO.
    assert_eq!(h.send(page(h.snapshot(), 0)).status, SimStatus::Completed);
    let error = expect_rejected(h.send_request(original), SimErrorCode::StaleSnapshot);
    assert!(error.retryable);
}

#[test]
fn latest_field_only_advances_complete_ranges_and_replays_the_same_snapshot() {
    let mut h = field_test_host();
    h.step(1);
    let old = h.snapshot();
    let range = FieldTileRangeV1 {
        field_id: 0,
        layer: 0,
        min_chunk_x: 0,
        min_chunk_y: 0,
        max_chunk_x: 1,
        max_chunk_y: 1,
    };
    let field = |snapshot, limit, cursor| {
        SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
            snapshot,
            range,
            page: PageRequestV1 { limit, cursor },
        }))
    };
    let SimV2QueryResultV1::FieldTiles(first) = h.complete(|s| field(s, 1, None)) else {
        panic!("expected first page")
    };
    let request = h.build_request(field(old.clone(), 4, None));
    let partial = h.build_request(field(old.clone(), 3, None));
    let continuation = h.build_request(field(old.clone(), 4, Some(first.next_cursor.unwrap())));
    let pinned = h.build_request(field(
        SnapshotRefV1 {
            snapshot_token: Some(vec![1]),
            ..old.clone()
        },
        4,
        None,
    ));
    let mut mismatched = h.build_request(field(old.clone(), 4, None));
    mismatched.revision += 1;
    let mut other_branch = h.build_request(field(old.clone(), 4, None));
    other_branch.branch_id = BranchId::from_bytes([0x55; 16]);
    set_snapshot(
        &mut other_branch.payload,
        SnapshotRefV1 {
            branch_id: other_branch.branch_id,
            ..old.clone()
        },
    );
    let mut other_epoch = h.build_request(field(old.clone(), 4, None));
    other_epoch.world_epoch += 1;
    set_snapshot(
        &mut other_epoch.payload,
        SnapshotRefV1 {
            world_epoch: other_epoch.world_epoch,
            ..old.clone()
        },
    );
    let mut extra_revision = h.build_request(field(
        SnapshotRefV1 {
            revision: old.revision - 1,
            ..old
        },
        4,
        None,
    ));
    extra_revision.revision -= 1;
    h.step(2);
    let now = h.snapshot();
    let hash = h.host.state_hash().unwrap();
    expect_rejected(h.send_request(request.clone()), SimErrorCode::StaleSnapshot);
    for strict in [partial, continuation, pinned, mismatched, extra_revision] {
        expect_rejected(
            h.host.request_v2_query_latest(strict).unwrap(),
            SimErrorCode::StaleSnapshot,
        );
    }
    for stale in [other_branch, other_epoch] {
        expect_rejected(
            h.host.request_v2_query_latest(stale).unwrap(),
            SimErrorCode::StaleEpoch,
        );
    }
    let reply = h.host.request_v2_query_latest(request.clone()).unwrap();
    assert_eq!(reply.request_id, request.request_id);
    assert_eq!(reply.accepted_at_tick, Some(now.tick));
    assert_eq!(reply.revision, now.revision);
    let actual = expect_completed(reply.clone());
    assert_eq!(actual, h.complete(|s| field(s, 4, None)));
    let SimV2QueryResultV1::FieldTiles(view) = actual else {
        panic!("expected field tiles")
    };
    assert_eq!(view.snapshot, now);
    assert_eq!(view.tiles.len(), 4);
    assert!(view.next_cursor.is_none());
    assert_eq!(h.host.state_hash().unwrap(), hash);
    h.step(1);
    assert_eq!(
        h.host.request_v2_query_latest(request.clone()).unwrap(),
        reply
    );
    expect_rejected(h.send_request(request), SimErrorCode::RequestIdConflict);
}

#[test]
fn field_pagination_uses_documented_tile_mapping_and_stale_cursors() {
    let mut harness = field_test_host();

    let mut collected = Vec::new();
    let mut cursor = None;
    loop {
        let page = harness.complete(|snapshot| {
            SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
                snapshot,
                range: FieldTileRangeV1 {
                    field_id: 0,
                    layer: 0,
                    min_chunk_x: 0,
                    min_chunk_y: 0,
                    max_chunk_x: 1,
                    max_chunk_y: 1,
                },
                page: PageRequestV1 {
                    limit: 1,
                    cursor: cursor.clone(),
                },
            }))
        });
        let SimV2QueryResultV1::FieldTiles(page) = page else {
            panic!("expected FieldTiles");
        };
        assert_eq!(page.tiles.len(), 1);
        let tile = &page.tiles[0];
        assert_eq!(tile.values_q16_16.len(), 4096);
        // Uniform default light is 65536 raw everywhere inside the 128x128 grid.
        assert!(tile.values_q16_16.iter().all(|value| *value == 65_536));
        assert_eq!(page.range_min_q16_16, 65_536);
        assert_eq!(page.range_max_q16_16, 65_536);
        collected.push((tile.chunk_x, tile.chunk_y));
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(collected, vec![(0, 0), (0, 1), (1, 0), (1, 1)]);

    // All four tiles in one page are canonically sorted by (chunk_x, chunk_y).
    let all = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
            snapshot,
            range: FieldTileRangeV1 {
                field_id: 0,
                layer: 0,
                min_chunk_x: 0,
                min_chunk_y: 0,
                max_chunk_x: 1,
                max_chunk_y: 1,
            },
            page: PageRequestV1 {
                limit: 10,
                cursor: None,
            },
        }))
    });
    let SimV2QueryResultV1::FieldTiles(all) = all else {
        panic!("expected FieldTiles");
    };
    let coords: Vec<(i32, i32)> = all
        .tiles
        .iter()
        .map(|tile| (tile.chunk_x, tile.chunk_y))
        .collect();
    assert_eq!(coords, vec![(0, 0), (0, 1), (1, 0), (1, 1)]);

    // Cursor bound to its field range; truncated/tampered cursor invalid.
    let first_page = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
            snapshot,
            range: FieldTileRangeV1 {
                field_id: 0,
                layer: 0,
                min_chunk_x: 0,
                min_chunk_y: 0,
                max_chunk_x: 1,
                max_chunk_y: 1,
            },
            page: PageRequestV1 {
                limit: 1,
                cursor: None,
            },
        }))
    });
    let SimV2QueryResultV1::FieldTiles(first_page) = first_page else {
        panic!("expected FieldTiles");
    };
    let valid_cursor = first_page.next_cursor.expect("cursor");
    let reply = harness.send(SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
        snapshot: harness.snapshot(),
        range: FieldTileRangeV1 {
            field_id: 0,
            layer: 0,
            min_chunk_x: 0,
            min_chunk_y: 0,
            max_chunk_x: 0,
            max_chunk_y: 1,
        },
        page: PageRequestV1 {
            limit: 1,
            cursor: Some(valid_cursor.clone()),
        },
    })));
    expect_rejected(reply, SimErrorCode::InvalidPayload);
    let reply = harness.send(SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
        snapshot: harness.snapshot(),
        range: FieldTileRangeV1 {
            field_id: 0,
            layer: 0,
            min_chunk_x: 0,
            min_chunk_y: 0,
            max_chunk_x: 1,
            max_chunk_y: 1,
        },
        page: PageRequestV1 {
            limit: 1,
            cursor: Some(valid_cursor[..20].to_vec()),
        },
    })));
    expect_rejected(reply, SimErrorCode::InvalidPayload);

    // Out-of-world range is honest empty (no tiles, no next cursor).
    let empty = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
            snapshot,
            range: FieldTileRangeV1 {
                field_id: 0,
                layer: 0,
                min_chunk_x: 5,
                min_chunk_y: 5,
                max_chunk_x: 5,
                max_chunk_y: 5,
            },
            page: PageRequestV1 {
                limit: 4,
                cursor: None,
            },
        }))
    });
    let SimV2QueryResultV1::FieldTiles(empty) = empty else {
        panic!("expected FieldTiles");
    };
    assert!(empty.tiles.is_empty());
    assert!(empty.catalog.len() == 7);

    // Stale cursor against a newer snapshot -> StaleSnapshot.
    harness.step(1);
    let reply = harness.send(SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
        snapshot: harness.snapshot(),
        range: FieldTileRangeV1 {
            field_id: 0,
            layer: 0,
            min_chunk_x: 0,
            min_chunk_y: 0,
            max_chunk_x: 1,
            max_chunk_y: 1,
        },
        page: PageRequestV1 {
            limit: 1,
            cursor: Some(valid_cursor),
        },
    })));
    expect_rejected(reply, SimErrorCode::StaleSnapshot);
}

#[test]
fn lineage_pagination_and_filter_are_deterministic() {
    let setup = build_populated_world(populated_config());
    let steal_cell = setup.steal_cell;
    let donor_cell = setup.donor_cell;
    let join_a = setup.join_a;
    let join_b = setup.join_b;
    let mut harness = Harness::from_sim(setup.sim);
    let _subscription = harness.subscribe_trace(
        full_trace_filter(vec![
            steal_cell.raw(),
            donor_cell.raw(),
            join_a.raw(),
            join_b.raw(),
        ]),
        256,
    );
    harness.step(4);

    let full = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetLineage(Box::new(GetLineageQueryV1 {
            snapshot,
            start_lineage_id: None,
            include_events: true,
            page: PageRequestV1 {
                limit: 4096,
                cursor: None,
            },
        }))
    });
    let SimV2QueryResultV1::Lineage(full) = full else {
        panic!("expected Lineage");
    };
    assert!(full.nodes.len() >= 4);
    assert!(!full.events.is_empty());

    let mut nodes = Vec::new();
    let mut events = Vec::new();
    let mut cursor = None;
    loop {
        let page = harness.complete(|snapshot| {
            SimV2QueryPayloadV1::GetLineage(Box::new(GetLineageQueryV1 {
                snapshot,
                start_lineage_id: None,
                include_events: true,
                page: PageRequestV1 {
                    limit: 1,
                    cursor: cursor.clone(),
                },
            }))
        });
        let SimV2QueryResultV1::Lineage(page) = page else {
            panic!("expected Lineage page");
        };
        nodes.extend(page.nodes);
        events.extend(page.events);
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(nodes, full.nodes);
    assert_eq!(events, full.events);

    let first_node_id = full.nodes[0].lineage_id;
    let filtered = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetLineage(Box::new(GetLineageQueryV1 {
            snapshot,
            start_lineage_id: Some(first_node_id + 1),
            include_events: false,
            page: PageRequestV1 {
                limit: 4096,
                cursor: None,
            },
        }))
    });
    let SimV2QueryResultV1::Lineage(filtered) = filtered else {
        panic!("expected filtered Lineage");
    };
    assert!(filtered.events.is_empty());
    assert!(
        filtered
            .nodes
            .iter()
            .all(|node| node.lineage_id > first_node_id)
    );

    // Tampered cursor -> InvalidPayload; cursor after step -> StaleSnapshot.
    let first_page = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetLineage(Box::new(GetLineageQueryV1 {
            snapshot,
            start_lineage_id: None,
            include_events: true,
            page: PageRequestV1 {
                limit: 1,
                cursor: None,
            },
        }))
    });
    let SimV2QueryResultV1::Lineage(first_page) = first_page else {
        panic!("expected Lineage");
    };
    let cursor = first_page.next_cursor.expect("more lineage entries");
    let mut bad_cursor = cursor.clone();
    bad_cursor.push(0);
    let reply = harness.send(SimV2QueryPayloadV1::GetLineage(Box::new(
        GetLineageQueryV1 {
            snapshot: harness.snapshot(),
            start_lineage_id: None,
            include_events: true,
            page: PageRequestV1 {
                limit: 1,
                cursor: Some(bad_cursor),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::InvalidPayload);
    harness.step(1);
    let reply = harness.send(SimV2QueryPayloadV1::GetLineage(Box::new(
        GetLineageQueryV1 {
            snapshot: harness.snapshot(),
            start_lineage_id: None,
            include_events: true,
            page: PageRequestV1 {
                limit: 1,
                cursor: Some(cursor),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::StaleSnapshot);
}

#[test]
fn milestones_map_events_and_canonical_detector_state_with_pagination() {
    let mut sim = Simulation::from_asm(
        SimConfig {
            initial_cells: 1,
            max_cells: 4,
            seed: 42,
            ..SimConfig::default()
        },
        G0_PHOTOTROPH_ASM,
    )
    .expect("sim");
    sim.tick = Tick(3660);
    sim.metrics.clear();
    for sample in 1..=60u64 {
        let mut row = MetricRow {
            tick: Tick(sample * 60),
            cell_count: 20,
            organism_count: 1,
            unique_genomes: 1,
            ..Default::default()
        };
        if sample == 1 {
            row.median_birth_depth = Some(Fx::from_int(150));
            row.median_birth_depth_x2 = Some(300);
            row.max_birth_depth = Some(150);
        }
        sim.metrics.push_row(row);
    }
    let extinct_row = MetricRow {
        tick: Tick(3660),
        ..Default::default()
    };
    sim.metrics.push_row(extinct_row);

    let mut harness = Harness::from_sim(sim);
    let page1 = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetMilestones(Box::new(GetMilestonesQueryV1 {
            snapshot,
            include_detector_state: true,
            page: PageRequestV1 {
                limit: 1,
                cursor: None,
            },
        }))
    });
    let SimV2QueryResultV1::Milestones(page1) = page1 else {
        panic!("expected Milestones");
    };
    assert_eq!(page1.events.len(), 1);
    assert_eq!(page1.events[0].tick, 60);
    assert_eq!(page1.events[0].sequence, 1);
    assert!(matches!(
        page1.events[0].reasons.as_slice(),
        [MilestoneReasonV1::GenerationThreshold {
            threshold: 100,
            median_birth_depth_q16_16,
            lineage_id: None,
        }] if *median_birth_depth_q16_16 == Fx::from_int(150).to_raw()
    ));
    assert_eq!(page1.events[0].metrics.population, 20);
    assert_eq!(page1.events[0].metrics.generation_threshold, Some(100));
    let cursor = page1.next_cursor.expect("second milestone page");
    let state = page1.detector_state.as_ref().expect("state");
    assert_eq!(state.crash.samples.len(), 60);
    assert!(!state.crash.armed);
    assert_eq!(state.crash.saved_baseline, Some(20));
    assert_eq!(state.crash.last_trigger_tick, Some(3660));
    assert_eq!(state.crash.cooldown_until_tick, Some(7260));
    assert_eq!(state.crash.highest_population, 20);
    assert!(state.extinction.seen_life);
    assert!(state.extinction.emitted);
    assert_eq!(state.extinction.last_nonzero_population, 20);
    assert!(!state.extinction.previous_positive);
    assert_eq!(state.generation.highest_threshold_emitted, 100);
    assert_eq!(state.generation.overall_high_water_x2, Some(300));
    assert_eq!(state.cooldowns.len(), 3);
    assert_eq!(state.emitted_counts.len(), 3);

    let page2 = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetMilestones(Box::new(GetMilestonesQueryV1 {
            snapshot,
            include_detector_state: false,
            page: PageRequestV1 {
                limit: 1,
                cursor: Some(cursor.clone()),
            },
        }))
    });
    let SimV2QueryResultV1::Milestones(page2) = page2 else {
        panic!("expected Milestones page2");
    };
    assert_eq!(page2.events.len(), 1);
    assert_eq!(page2.events[0].tick, 3660);
    assert_eq!(page2.events[0].sequence, 2);
    assert_eq!(page2.events[0].reasons.len(), 2);
    assert!(matches!(
        page2.events[0].reasons[0],
        MilestoneReasonV1::PopulationCrash {
            baseline: 20,
            population: 0,
            drop_percent: 100,
        }
    ));
    assert!(matches!(
        page2.events[0].reasons[1],
        MilestoneReasonV1::Extinction {
            last_population: 20
        }
    ));
    assert_eq!(page2.next_cursor, None);
    assert!(page2.detector_state.is_none());

    let reply = harness.send(SimV2QueryPayloadV1::GetMilestones(Box::new(
        GetMilestonesQueryV1 {
            snapshot: harness.snapshot(),
            include_detector_state: false,
            page: PageRequestV1 {
                limit: 1,
                cursor: Some(cursor[..10].to_vec()),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::InvalidPayload);
}

#[test]
fn trace_v2_pagination_dropped_count_and_honest_gaps() {
    let setup = build_populated_world(populated_config());
    let steal_cell = setup.steal_cell;
    let donor_cell = setup.donor_cell;
    let join_a = setup.join_a;
    let join_b = setup.join_b;
    let mut harness = Harness::from_sim(setup.sim);
    let subscription = harness.subscribe_trace(
        full_trace_filter(vec![
            steal_cell.raw(),
            donor_cell.raw(),
            join_a.raw(),
            join_b.raw(),
        ]),
        8,
    );
    harness.step(60);

    let page1 = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetTraceV2(Box::new(GetTraceV2QueryV1 {
            snapshot,
            subscription_id: subscription,
            page: PageRequestV1 {
                limit: 2,
                cursor: None,
            },
        }))
    });
    let SimV2QueryResultV1::TraceV2(page1) = page1 else {
        panic!("expected TraceV2");
    };
    assert_eq!(page1.entries.len(), 2);
    assert!(page1.capacity == 8);
    assert!(page1.dropped_count > 0);
    let cursor = page1.next_cursor.expect("more trace entries");
    let page2 = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetTraceV2(Box::new(GetTraceV2QueryV1 {
            snapshot,
            subscription_id: subscription,
            page: PageRequestV1 {
                limit: 2,
                cursor: Some(cursor.clone()),
            },
        }))
    });
    let SimV2QueryResultV1::TraceV2(page2) = page2 else {
        panic!("expected TraceV2 page2");
    };
    assert_eq!(page2.entries.len(), 2);
    assert!(page2.entries[0].sequence > page1.entries[1].sequence);
    assert_eq!(page2.dropped_count, page1.dropped_count);

    let mut tampered = cursor.clone();
    tampered[0] = 0;
    let reply = harness.send(SimV2QueryPayloadV1::GetTraceV2(Box::new(
        GetTraceV2QueryV1 {
            snapshot: harness.snapshot(),
            subscription_id: subscription,
            page: PageRequestV1 {
                limit: 2,
                cursor: Some(tampered),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::InvalidPayload);
    let reply = harness.send(SimV2QueryPayloadV1::GetTraceV2(Box::new(
        GetTraceV2QueryV1 {
            snapshot: harness.snapshot(),
            subscription_id: SubscriptionId(subscription.as_u64() + 1),
            page: PageRequestV1 {
                limit: 2,
                cursor: Some(cursor.clone()),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::NotFound);
    harness.step(1);
    let reply = harness.send(SimV2QueryPayloadV1::GetTraceV2(Box::new(
        GetTraceV2QueryV1 {
            snapshot: harness.snapshot(),
            subscription_id: subscription,
            page: PageRequestV1 {
                limit: 2,
                cursor: Some(cursor),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::StaleSnapshot);

    // Filter with include_intents=false: v2 entry keeps genuine capture fields
    // but reports intent=None instead of inventing payloads.
    let filtered_sub = harness.subscribe_trace(
        TraceFilterV1 {
            cell_ids: vec![donor_cell.raw()],
            gene_ids: Vec::new(),
            opcode_mask: None,
            only_faults: false,
            include_registers: false,
            include_memory_writes: false,
            include_intents: false,
        },
        16,
    );
    harness.step(2);
    let trace = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetTraceV2(Box::new(GetTraceV2QueryV1 {
            snapshot,
            subscription_id: filtered_sub,
            page: PageRequestV1 {
                limit: 16,
                cursor: None,
            },
        }))
    });
    let SimV2QueryResultV1::TraceV2(trace) = trace else {
        panic!("expected TraceV2");
    };
    assert!(!trace.entries.is_empty());
    assert!(trace.entries.iter().all(|entry| entry.intent.is_none()));
    assert!(
        trace
            .entries
            .iter()
            .all(|entry| entry.register_deltas.is_empty())
    );
    assert!(
        trace
            .entries
            .iter()
            .all(|entry| entry.memory_deltas.is_empty())
    );
    assert!(
        trace
            .entries
            .iter()
            .any(|entry| entry.budget_before == 32 && entry.budget_after == 31)
    );
}

#[test]
fn v2_query_message_and_byte_dispatch_reject_malformed_and_reply_inputs() {
    let setup = build_populated_world(populated_config());
    let donor_cell = setup.donor_cell;
    let mut harness = Harness::from_sim(setup.sim);
    let snapshot = harness.snapshot();
    let request =
        harness.build_request(SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
            snapshot,
            cell_id: donor_cell.raw(),
        })));
    let message = SimV2QueryMessage::Request(Box::new(request));
    let bytes = message.encode().expect("encode request");
    let reply_bytes = harness
        .host
        .request_v2_query_bytes(&bytes)
        .expect("valid frame reply");
    let reply_message = SimV2QueryMessage::decode(&reply_bytes).expect("decode reply frame");
    let SimV2QueryMessage::Reply(reply) = reply_message else {
        panic!("expected reply message");
    };
    assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
    reply.validate().expect("valid reply");
    let _ = expect_completed(*reply);

    // Passing a Reply back as a request is rejected as a typed argument error.
    let reply_frame = SimV2QueryMessage::Reply(Box::new(harness.v2_query_reply_for_test()));
    let error = harness
        .host
        .request_v2_query_message(reply_frame)
        .expect_err("reply input rejected");
    assert_eq!(error.code, SimErrorCode::InvalidArgument);

    // Malformed/truncated bytes and unknown query IDs are typed codec errors
    // surfaced as InvalidPayload by the host byte helper.
    let truncated = &bytes[..bytes.len() - 1];
    let error = harness
        .host
        .request_v2_query_bytes(truncated)
        .expect_err("truncated frame rejected");
    assert_eq!(error.code, SimErrorCode::InvalidPayload);
    // Build a frame with a reserved/unknown query_id (0x400B).
    let mut unknown_query = Vec::new();
    unknown_query.extend_from_slice(&0x0203u16.to_le_bytes());
    unknown_query.extend_from_slice(&1u16.to_le_bytes());
    // Valid fixed request prefix with query_id 0x400B (reserved/unknown).
    unknown_query.extend_from_slice(&2u16.to_le_bytes());
    unknown_query.extend_from_slice(&1u16.to_le_bytes());
    unknown_query.extend_from_slice(&[0u8; 32]); // request/session ids
    unknown_query.extend_from_slice(harness.host.world_id().as_bytes());
    unknown_query.extend_from_slice(harness.host.branch_id().as_bytes());
    unknown_query.extend_from_slice(&harness.host.world_epoch().to_le_bytes());
    unknown_query.extend_from_slice(&harness.revision.to_le_bytes());
    unknown_query.extend_from_slice(&0x400Bu16.to_le_bytes());
    let error = harness
        .host
        .request_v2_query_bytes(&unknown_query)
        .expect_err("unknown query id rejected");
    assert_eq!(error.code, SimErrorCode::InvalidPayload);
}

fn asm_with_phenotype_cassette(
    phenotype: &vitagene_genome::PhenotypeV1,
    gene_name: &str,
) -> String {
    let cassette = phenotype.encode_cassette();
    let mut hex = String::with_capacity(cassette.len() * 2);
    for byte in cassette {
        hex.push_str(&format!("{byte:02x}"));
    }
    format!("NONCODING {hex}\nGENE {gene_name}\n    HALT\nEND\n")
}

fn genome_ref_for_id(sim: &Simulation, id: GenomeId) -> GenomeRefV1 {
    let bytes = sim.genomes().get_bytes(id).expect("genome bytes");
    GenomeRefV1::new(1, ProtocolGenomeV1::compute_genome_hash(1, bytes))
}

#[test]
fn v2_phenotype_queries_cover_genome_cell_table_frame_and_errors() {
    let custom = vitagene_genome::PhenotypeV1 {
        pigment_warm: 42_000,
        pigment_cool: 12_345,
        pigment_dark: 5_000,
        pigment_sat: 50_000,
        wall_thickness: 32_768,
        wall_waviness: 12_000,
        shape_class: 2,
        shape_param: 21_845,
    };
    let mut sim = Simulation::from_asm(
        populated_config(),
        &asm_with_phenotype_cassette(&custom, "Pigment"),
    )
    .expect("sim builds");
    let founder = sim.genomes().iter().next().expect("founder").0;
    let neutral_id = intern_asm(&mut sim, "GENE Neutral\n    HALT\nEND\n");
    let pig_cell = sim
        .spawn_cell_at(founder, Vec2::new(Fx::from_int(4), Fx::from_int(4)))
        .expect("spawn pigment 1");
    let pig_cell2 = sim
        .spawn_cell_at(founder, Vec2::new(Fx::from_int(8), Fx::from_int(4)))
        .expect("spawn pigment 2");
    let neutral_cell = sim
        .spawn_cell_at(neutral_id, Vec2::new(Fx::from_int(4), Fx::from_int(10)))
        .expect("spawn neutral");
    let founder_ref = genome_ref_for_id(&sim, founder);
    let neutral_ref = genome_ref_for_id(&sim, neutral_id);
    let frame = sim
        .snapshot_frame(
            1,
            crate::host::HOST_WORLD_ID,
            crate::host::HOST_BRANCH_ID,
            0,
        )
        .expect("frame");
    let expected_custom = crate::visual_phenotype(&custom);
    let expected_neutral = crate::visual_phenotype(&vitagene_genome::PhenotypeV1::default());

    let mut harness = Harness::from_sim(sim);
    let hash_before = harness.host.state_hash().unwrap();
    let summary_before = harness.v1_summary();

    // GetPhenotype by GenomeRefV1 (valid PHN1).
    let by_genome = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetPhenotype(Box::new(GetPhenotypeQueryV1 {
            snapshot,
            target: PhenotypeTargetV1::Genome(founder_ref.clone()),
        }))
    });
    let SimV2QueryResultV1::Phenotype(view) = by_genome else {
        panic!("expected Phenotype result");
    };
    assert_eq!(view.snapshot, harness.snapshot());
    assert_eq!(view.genome, founder_ref);
    assert_eq!(view.cell_id, None);
    assert!(view.cassette_present);
    assert_eq!(view.phenotype, expected_custom);
    assert_eq!(view.phenotype.palette_version, 1);
    assert_eq!(view.phenotype.wall_thickness_q16, 32_768);
    assert_eq!(view.phenotype.wall_waviness_q16, 12_000);
    assert_eq!(view.phenotype.shape_class, 2);
    assert_eq!(view.phenotype.shape_param_q16, 21_845);
    assert_eq!(view.phenotype.phenotype_digest, custom.phenotype_digest());

    // Genome without PHN1: neutral default, honestly flagged.
    let neutral = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetPhenotype(Box::new(GetPhenotypeQueryV1 {
            snapshot,
            target: PhenotypeTargetV1::Genome(neutral_ref.clone()),
        }))
    });
    let SimV2QueryResultV1::Phenotype(neutral_view) = neutral else {
        panic!("expected Phenotype result");
    };
    assert_eq!(neutral_view.genome, neutral_ref);
    assert!(!neutral_view.cassette_present);
    assert_eq!(neutral_view.phenotype, expected_neutral);
    assert_eq!(
        neutral_view.phenotype.phenotype_digest,
        vitagene_genome::PhenotypeV1::default().phenotype_digest()
    );

    // Legacy v1 GetCell field stays layout-compatible: phenotype_q16_16 is
    // the derived PHN1 wall_thickness locus (0 for the neutral default).
    for (cell_id, expected_scalar) in [
        (pig_cell.raw(), expected_custom.wall_thickness_q16),
        (neutral_cell.raw(), 0),
    ] {
        let request = SimRequestV1::query(
            harness.next_id(),
            harness.session,
            harness.host.world_id(),
            harness.host.branch_id(),
            harness.host.world_epoch(),
            harness.revision,
            SimQueryV1::GetCell(GetCellQueryV1 {
                snapshot: harness.snapshot(),
                cell_id,
            }),
        );
        let reply = harness.host.request(request).expect("GetCell reply");
        assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
        let SimReplyBodyV1::Result(SimReplyResultV1::Cell(details)) = reply.body else {
            panic!("expected Cell details");
        };
        assert_eq!(details.phenotype_q16_16, expected_scalar);
    }

    // GetPhenotype by live cell resolves its genome and phenotype.
    for (cell_id, genome, cassette_present, expected) in [
        (pig_cell, &founder_ref, true, expected_custom),
        (pig_cell2, &founder_ref, true, expected_custom),
        (neutral_cell, &neutral_ref, false, expected_neutral),
    ] {
        let by_cell = harness.complete(|snapshot| {
            SimV2QueryPayloadV1::GetPhenotype(Box::new(GetPhenotypeQueryV1 {
                snapshot,
                target: PhenotypeTargetV1::Cell {
                    cell_id: cell_id.raw(),
                },
            }))
        });
        let SimV2QueryResultV1::Phenotype(view) = by_cell else {
            panic!("expected Phenotype result");
        };
        assert_eq!(view.cell_id, Some(cell_id.raw()));
        assert_eq!(&view.genome, genome);
        assert_eq!(view.cassette_present, cassette_present);
        assert_eq!(view.phenotype, expected);
    }

    // Unknown genome / cell and stale snapshot are typed errors.
    let unknown_genome = GenomeRefV1::new(1, vitagene_protocol::Digest::from_bytes([0xEE; 32]));
    let reply = harness.send(SimV2QueryPayloadV1::GetPhenotype(Box::new(
        GetPhenotypeQueryV1 {
            snapshot: harness.snapshot(),
            target: PhenotypeTargetV1::Genome(unknown_genome),
        },
    )));
    expect_rejected(reply, SimErrorCode::NotFound);
    let reply = harness.send(SimV2QueryPayloadV1::GetPhenotype(Box::new(
        GetPhenotypeQueryV1 {
            snapshot: harness.snapshot(),
            target: PhenotypeTargetV1::Cell { cell_id: 999_999 },
        },
    )));
    expect_rejected(reply, SimErrorCode::NotFound);
    let mut stale = harness.snapshot();
    stale.tick += 1;
    let reply = harness.send(SimV2QueryPayloadV1::GetPhenotype(Box::new(
        GetPhenotypeQueryV1 {
            snapshot: stale,
            target: PhenotypeTargetV1::Genome(founder_ref.clone()),
        },
    )));
    expect_rejected(reply, SimErrorCode::StaleSnapshot);
    let mut stale = harness.snapshot();
    stale.revision += 1;
    let reply = harness.send(SimV2QueryPayloadV1::GetPhenotypeTable(Box::new(
        GetPhenotypeTableQueryV1 { snapshot: stale },
    )));
    expect_rejected(reply, SimErrorCode::StaleSnapshot);

    // GetPhenotypeTable covers every live cell with compact dense slots and
    // matches the v1 frame's phenotype_color_index for each cell.
    let table_result = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetPhenotypeTable(Box::new(GetPhenotypeTableQueryV1 { snapshot }))
    });
    let SimV2QueryResultV1::PhenotypeTable(table) = table_result else {
        panic!("expected PhenotypeTable result");
    };
    table.validate().expect("valid table");
    assert_eq!(table.snapshot, harness.snapshot());
    assert_eq!(table.schema_version, 1);
    assert_eq!(table.palette_version, 1);
    assert_eq!(table.genomes.len(), 2);
    assert_eq!(table.palette.len(), 2);
    assert_eq!(table.cells.len(), frame.cells.len());
    let frame_ids: Vec<u64> = frame.cells.iter().map(|cell| cell.cell_id).collect();
    let table_ids: Vec<u64> = table.cells.iter().map(|cell| cell.cell_id).collect();
    assert_eq!(table_ids, frame_ids);
    assert!(
        table.palette.windows(2).all(|pair| {
            pair[0].phenotype.phenotype_digest < pair[1].phenotype.phenotype_digest
        })
    );
    assert!(table.genomes.windows(2).all(|pair| (
        pair[0].genome.isa_version,
        pair[0].genome.digest
    ) < (
        pair[1].genome.isa_version,
        pair[1].genome.digest
    )));
    for (cell_slot, frame_cell) in table.cells.iter().zip(&frame.cells) {
        assert_eq!(cell_slot.cell_id, frame_cell.cell_id);
        let genome_slot = &table.genomes[cell_slot.genome_slot as usize];
        let palette_slot = &table.palette[cell_slot.phenotype_slot as usize];
        assert_eq!(palette_slot.slot, cell_slot.phenotype_slot);
        assert_eq!(frame_cell.phenotype_color_index, palette_slot.color_index);
        assert_eq!(
            palette_slot.color_index,
            visual_phenotype_color_index(palette_slot.phenotype.rgb8)
        );
        assert_eq!(
            palette_slot.phenotype.color_index(),
            palette_slot.color_index
        );
        let is_pigment =
            cell_slot.cell_id == pig_cell.raw() || cell_slot.cell_id == pig_cell2.raw();
        let expected_genome = if is_pigment {
            &founder_ref
        } else {
            &neutral_ref
        };
        let expected_phenotype = if is_pigment {
            expected_custom
        } else {
            expected_neutral
        };
        assert_eq!(&genome_slot.genome, expected_genome);
        assert_eq!(palette_slot.phenotype, expected_phenotype);
    }

    // Deterministic repeat and zero world mutation.
    let table_again = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetPhenotypeTable(Box::new(GetPhenotypeTableQueryV1 { snapshot }))
    });
    let SimV2QueryResultV1::PhenotypeTable(table_again) = table_again else {
        panic!("expected PhenotypeTable result");
    };
    assert_eq!(table_again, table);
    assert_eq!(harness.v1_summary(), summary_before);
    assert_eq!(harness.host.state_hash().unwrap(), hash_before);
}

fn visual_cell(snapshot: SnapshotRefV1, cell_id: u64) -> SimV2QueryPayloadV1 {
    SimV2QueryPayloadV1::GetPhenotype(Box::new(GetPhenotypeQueryV1 {
        snapshot,
        target: PhenotypeTargetV1::Cell { cell_id },
    }))
}

fn visual_table(snapshot: SnapshotRefV1) -> SimV2QueryPayloadV1 {
    SimV2QueryPayloadV1::GetPhenotypeTable(Box::new(GetPhenotypeTableQueryV1 { snapshot }))
}

#[test]
fn latest_phenotype_advances_only_visual_reads_and_correlates_the_actual_snapshot() {
    let PopulatedWorld { sim, join_a, .. } = build_populated_world(populated_config());
    let mut h = Harness::from_sim(sim);
    h.step(2);
    let old = h.snapshot();
    let cell = h.build_request(visual_cell(old.clone(), join_a.raw()));
    let table = h.build_request(visual_table(old.clone()));
    let pinned = h.build_request(visual_table(SnapshotRefV1 {
        snapshot_token: Some(vec![7]),
        ..old.clone()
    }));
    let vm = h.build_request(SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
        snapshot: old.clone(),
        cell_id: join_a.raw(),
    })));
    let genome = h.build_request(SimV2QueryPayloadV1::GetPhenotype(Box::new(
        GetPhenotypeQueryV1 {
            snapshot: old.clone(),
            target: PhenotypeTargetV1::Genome(GenomeRefV1::new(
                1,
                vitagene_protocol::Digest::from_bytes([7; 32]),
            )),
        },
    )));
    let mut conflicting = h.build_request(visual_cell(old.clone(), join_a.raw()));
    conflicting.revision += 1;
    let page = |snapshot, cursor| {
        SimV2QueryPayloadV1::GetOrganism(Box::new(GetOrganismQueryV1 {
            snapshot,
            anchor_cell_id: join_a.raw(),
            page: PageRequestV1 { limit: 1, cursor },
        }))
    };
    let SimV2QueryResultV1::Organism(first) = h.complete(|s| page(s, None)) else {
        panic!("expected organism")
    };
    let continuation = h.build_request(page(old.clone(), Some(first.next_cursor.unwrap())));
    h.step(3);
    let now = h.snapshot();
    let hash = h.host.state_hash().unwrap();
    expect_rejected(h.send_request(cell.clone()), SimErrorCode::StaleSnapshot);
    for strict in [pinned, vm, continuation, genome, conflicting] {
        expect_rejected(
            h.host.request_v2_query_latest(strict).unwrap(),
            SimErrorCode::StaleSnapshot,
        );
    }
    let latest = h.host.request_v2_query_latest(cell.clone()).unwrap();
    assert_eq!(latest.request_id, cell.request_id);
    assert_eq!(latest.accepted_at_tick, Some(now.tick));
    assert_eq!(latest.revision, now.revision);
    let SimV2QueryResultV1::Phenotype(view) = expect_completed(latest.clone()) else {
        panic!("expected cell")
    };
    assert_eq!(view.cell_id, Some(join_a.raw()));
    assert_eq!(view.snapshot, now);
    let SimV2QueryResultV1::PhenotypeTable(view) =
        expect_completed(h.host.request_v2_query_latest(table).unwrap())
    else {
        panic!("expected table")
    };
    assert_eq!(view.snapshot, now);
    assert_eq!(h.host.state_hash().unwrap(), hash);
    h.step(1);
    assert_eq!(
        h.host.request_v2_query_latest(cell.clone()).unwrap(),
        latest
    );
    expect_rejected(h.send_request(cell), SimErrorCode::RequestIdConflict);
}

#[test]
fn latest_phenotype_keeps_world_branch_revision_and_epoch_when_restore_reuses_cell_id() {
    use vitagene_persistence::{CommitRequest, WorldRepository};
    use vitagene_protocol::sim::RestoreCommandV1;

    let dir = tempfile::tempdir().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let config = SimConfig {
        initial_cells: 1,
        ..populated_config()
    };
    let original = Simulation::from_asm(config.clone(), DONOR_ASM).unwrap();
    let cell_id = original.cells().ids().next().unwrap().raw();
    let restored = Simulation::from_asm(config, JOIN_ASM).unwrap();
    assert_eq!(restored.cells().ids().next().unwrap().raw(), cell_id);
    let checkpoint_id = repo
        .commit_snapshot_v2(
            &restored.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap(),
            CommitRequest::manual(HOST_BRANCH_ID, None, "visual-epoch-test"),
        )
        .unwrap();
    let host = SimHost::spawn_with_repository(
        original,
        HOST_WORLD_ID,
        HOST_BRANCH_ID,
        HOST_WORLD_EPOCH,
        repo,
    )
    .unwrap();
    let mut h = Harness {
        host,
        tick: 0,
        revision: 0,
        session: SESSION,
        next_request_id: 1,
    };
    let initial = h.snapshot();
    let cell = h.build_request(visual_cell(initial.clone(), cell_id));
    let table = h.build_request(visual_table(initial.clone()));
    let SimV2QueryResultV1::Phenotype(before) =
        expect_completed(h.host.request_v2_query_latest(cell.clone()).unwrap())
    else {
        panic!("expected cell")
    };
    let restored = h.v1_command(SimCommandV1::Restore(RestoreCommandV1 { checkpoint_id }));
    assert_eq!(restored.status, SimStatus::Completed, "{restored:?}");
    assert_ne!(h.snapshot().world_epoch, initial.world_epoch);
    for old in [cell, table] {
        expect_rejected(
            h.host.request_v2_query_latest(old).unwrap(),
            SimErrorCode::StaleEpoch,
        );
    }
    let SimV2QueryResultV1::Phenotype(after) = h.complete(|s| visual_cell(s, cell_id)) else {
        panic!("expected cell")
    };
    assert_eq!(before.cell_id, after.cell_id);
    assert_ne!(before.genome, after.genome);

    let mut other_world = h.build_request(visual_cell(h.snapshot(), cell_id));
    other_world.world_id = WorldId::from_bytes([0xaa; 16]);
    let mut other_branch = h.build_request(visual_table(h.snapshot()));
    other_branch.branch_id = BranchId::from_bytes([0x55; 16]);
    set_snapshot(
        &mut other_branch.payload,
        SnapshotRefV1 {
            branch_id: other_branch.branch_id,
            ..h.snapshot()
        },
    );
    let mut extra_revision = h.build_request(visual_cell(
        SnapshotRefV1 {
            revision: initial.revision,
            ..h.snapshot()
        },
        cell_id,
    ));
    extra_revision.revision = initial.revision;
    let mut future = h.build_request(visual_table(SnapshotRefV1 {
        tick: h.tick + 3,
        revision: h.revision + 3,
        ..h.snapshot()
    }));
    future.revision += 3;
    h.step(1);
    for (request, code) in [
        (other_world, SimErrorCode::NotFound),
        (other_branch, SimErrorCode::StaleEpoch),
        (extra_revision, SimErrorCode::StaleSnapshot),
        (future, SimErrorCode::StaleSnapshot),
    ] {
        expect_rejected(h.host.request_v2_query_latest(request).unwrap(), code);
    }
}

#[test]
fn v2_phenotype_queries_respect_query_work_budget() {
    let sim = crate::host::default_genesis_simulation().expect("sim builds");
    let limits = crate::host::HostLimits {
        query_work_budget: 1,
        ..crate::host::HostLimits::default()
    };
    let host = SimHost::spawn_with_limits(
        sim,
        crate::host::HOST_WORLD_ID,
        crate::host::HOST_BRANCH_ID,
        crate::host::HOST_WORLD_EPOCH,
        limits,
    )
    .expect("host spawns");
    let snapshot = SnapshotRefV1 {
        world_epoch: host.world_epoch(),
        branch_id: host.branch_id(),
        tick: 0,
        revision: 0,
        snapshot_token: None,
    };
    let request = SimV2QueryRequest {
        protocol_major: SIM_V2_QUERY_PROTOCOL_MAJOR,
        protocol_minor: SIM_V2_QUERY_PROTOCOL_MINOR,
        request_id: 1,
        session_id: SESSION,
        world_id: host.world_id(),
        branch_id: host.branch_id(),
        world_epoch: host.world_epoch(),
        revision: 0,
        payload: SimV2QueryPayloadV1::GetPhenotypeTable(Box::new(GetPhenotypeTableQueryV1 {
            snapshot,
        })),
    };
    let reply = host.request_v2_query(request).expect("reply");
    expect_rejected(reply, SimErrorCode::QuotaExceeded);
}

impl Harness {
    fn v2_query_reply_for_test(&mut self) -> SimV2QueryReply {
        let snapshot = self.snapshot();
        let payload = SimV2QueryPayloadV1::GetBranches(Box::new(GetBranchesQueryV1 {
            snapshot,
            page: PageRequestV1 {
                limit: 1,
                cursor: None,
            },
        }));
        let request = self.build_request(payload);
        let reply = self.send_request(request);
        assert_eq!(reply.status, SimStatus::Completed);
        reply
    }
}

// ---------------------------------------------------------------------------
// VIT-140 leaderboards and scorecards
// ---------------------------------------------------------------------------

fn leaderboard_phenotype(seed: u16) -> vitagene_genome::PhenotypeV1 {
    vitagene_genome::PhenotypeV1 {
        pigment_warm: 10_000 + seed * 6_000,
        pigment_cool: 50_000 - seed * 4_000,
        pigment_dark: 1_000 * seed,
        pigment_sat: 30_000 + seed * 3_000,
        wall_thickness: 20_000 + seed * 2_000,
        wall_waviness: 8_000 + seed * 1_000,
        shape_class: (seed % 4) as u8,
        shape_param: 25_000 + seed * 2_000,
    }
}

struct LeaderboardFixture {
    sim: Simulation,
    genome_a: GenomeId,
    genome_b: GenomeId,
    genome_c: GenomeId,
    ref_a: GenomeRefV1,
    ref_b: GenomeRefV1,
    ref_c: GenomeRefV1,
    a1: CellId,
    a2: CellId,
    b1: CellId,
    c1: CellId,
    tick: u64,
    base_hz: u32,
    phen_a: vitagene_genome::PhenotypeV1,
    phen_b: vitagene_genome::PhenotypeV1,
    phen_c: vitagene_genome::PhenotypeV1,
    records: std::collections::BTreeMap<u64, CellCareerSummary>,
}

fn build_leaderboard_fixture() -> LeaderboardFixture {
    let phen_a = leaderboard_phenotype(1);
    let phen_b = leaderboard_phenotype(2);
    let phen_c = leaderboard_phenotype(3);
    let mut sim = Simulation::from_asm(
        populated_config(),
        &asm_with_phenotype_cassette(&phen_a, "LeaderA"),
    )
    .expect("leaderboard sim builds");
    let genome_a = sim.genomes().iter().next().expect("founder").0;
    let genome_b = intern_asm(&mut sim, &asm_with_phenotype_cassette(&phen_b, "LeaderB"));
    let genome_c = intern_asm(&mut sim, &asm_with_phenotype_cassette(&phen_c, "LeaderC"));
    let a1 = sim
        .spawn_cell_at(genome_a, Vec2::new(Fx::from_int(4), Fx::from_int(4)))
        .expect("spawn a1");
    let a2 = sim
        .spawn_cell_at(genome_a, Vec2::new(Fx::from_int(8), Fx::from_int(4)))
        .expect("spawn a2");
    let b1 = sim
        .spawn_cell_at(genome_b, Vec2::new(Fx::from_int(12), Fx::from_int(4)))
        .expect("spawn b1");
    let c1 = sim
        .spawn_cell_at(genome_c, Vec2::new(Fx::from_int(16), Fx::from_int(4)))
        .expect("spawn c1");
    sim.run_ticks(5).expect("step 5");
    assert!(
        sim.kill_cell(b1, vitagene_cell::DeathCause::UserCommand)
            .expect("kill b1")
            .is_some(),
        "b1 must still be alive at tick 5"
    );
    sim.run_ticks(5).expect("step 10");
    assert!(
        sim.kill_cell(a2, vitagene_cell::DeathCause::UserCommand)
            .expect("kill a2")
            .is_some(),
        "a2 must still be alive at tick 10"
    );
    let base_hz = sim.config().cadence.base_hz;
    let tick = sim.tick().get();
    let career_snapshot = sim.career_snapshot();
    let records: std::collections::BTreeMap<u64, CellCareerSummary> = career_snapshot
        .live
        .iter()
        .chain(career_snapshot.archived.iter())
        .map(|record| (record.cell_id, record.clone()))
        .collect();
    assert_eq!(records.len(), 4);
    assert!(records[&a2.raw()].death.is_some());
    assert!(records[&b1.raw()].death.is_some());
    assert!(records[&a1.raw()].death.is_none());
    assert!(records[&c1.raw()].death.is_none());
    let ref_a = genome_ref_for_id(&sim, genome_a);
    let ref_b = genome_ref_for_id(&sim, genome_b);
    let ref_c = genome_ref_for_id(&sim, genome_c);
    LeaderboardFixture {
        sim,
        genome_a,
        genome_b,
        genome_c,
        ref_a,
        ref_b,
        ref_c,
        a1,
        a2,
        b1,
        c1,
        tick,
        base_hz,
        phen_a,
        phen_b,
        phen_c,
        records,
    }
}

fn cell_scorecard_query(snapshot: SnapshotRefV1, cell_id: u64) -> LeaderboardQueryV1 {
    let mut query = LeaderboardQueryV1::new(snapshot);
    query.cell_id = Some(cell_id);
    query
}

fn genome_scorecard_query(snapshot: SnapshotRefV1, genome: GenomeRefV1) -> LeaderboardQueryV1 {
    let mut query = LeaderboardQueryV1::new(snapshot);
    query.group = RankingGroup::Genomes;
    query.genome = Some(genome);
    query
}

fn genome_leaderboard_query(
    snapshot: SnapshotRefV1,
    limit: u32,
    cursor: Option<Vec<u8>>,
) -> LeaderboardQueryV1 {
    let mut query = LeaderboardQueryV1::new(snapshot);
    query.group = RankingGroup::Genomes;
    query.page = PageRequestV1 { limit, cursor };
    query
}

fn expect_page_rows(page: &LeaderboardPageV1, predicate: impl Fn(&ScorecardV1) -> bool) {
    assert!(!page.rows.is_empty());
    assert!(page.rows.iter().all(predicate));
}

#[test]
fn v2_cell_and_genome_scorecards_report_aggregates_previews_and_pareto_semantics() {
    let fixture = build_leaderboard_fixture();
    let LeaderboardFixture {
        sim,
        genome_a,
        genome_b,
        genome_c,
        ref_a,
        ref_b,
        ref_c,
        a1,
        a2,
        b1,
        c1,
        tick,
        base_hz,
        phen_a,
        phen_b,
        phen_c,
        records,
    } = fixture;
    let _ = (genome_a, genome_b, genome_c);
    let mut harness = Harness::from_sim(sim);
    let hash_before = harness.host.state_hash().expect("state hash");
    let summary_before = harness.v1_summary();

    // Cell scorecard for a complete living cell.
    let rec_a1 = records[&a1.raw()].clone();
    let age_a1 = vitagene_analytics::fitness::career_age_ticks(&rec_a1, tick);
    let result = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetCellScorecard(Box::new(cell_scorecard_query(snapshot, a1.raw())))
    });
    let SimV2QueryResultV1::CellScorecard(page) = result else {
        panic!("expected CellScorecard");
    };
    assert_eq!(page.snapshot, harness.snapshot());
    assert_eq!(page.base_hz, base_hz);
    assert_eq!(page.evicted, 0);
    assert_eq!(page.total, 1);
    assert_eq!(page.next_cursor, None);
    assert_eq!(page.rows.len(), 1);
    let row = &page.rows[0];
    assert_eq!(row.sample, rec_a1);
    assert_eq!(row.sample.cell_id, a1.raw());
    assert_eq!(row.living, 1);
    assert_eq!(row.dead, 0);
    assert_eq!(row.partial, 0);
    assert_eq!(row.total_ticks, age_a1);
    assert_eq!(row.max_age, age_a1);
    assert_eq!(row.median_age, age_a1);
    assert_eq!(row.max_depth, rec_a1.birth_depth);
    assert_eq!(row.totals, rec_a1.counts);
    assert_eq!(
        row.metrics,
        vitagene_analytics::fitness::metrics_for_career(&rec_a1, tick, base_hz)
    );
    assert_eq!(row.rank, 1);
    assert!(row.pareto.is_some());
    assert_eq!(row.preview, Some(0));
    assert_eq!(page.previews.len(), 1);
    assert_eq!(page.previews[0].0, ref_a);
    assert_eq!(page.previews[0].1, crate::visual_phenotype(&phen_a));

    // Dead complete cell: completed lifespan is reported; living age is not.
    let rec_b1 = records[&b1.raw()].clone();
    let age_b1 = vitagene_analytics::fitness::career_age_ticks(&rec_b1, tick);
    let dead_result = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetCellScorecard(Box::new(cell_scorecard_query(snapshot, b1.raw())))
    });
    let SimV2QueryResultV1::CellScorecard(dead_page) = dead_result else {
        panic!("expected CellScorecard");
    };
    let dead_row = &dead_page.rows[0];
    assert_eq!(dead_row.sample, rec_b1);
    assert_eq!(dead_row.living, 0);
    assert_eq!(dead_row.dead, 1);
    assert_eq!(dead_row.partial, 0);
    assert_eq!(dead_row.total_ticks, age_b1);
    assert_eq!(dead_row.max_age, age_b1);
    assert_eq!(dead_row.median_age, age_b1);
    assert_eq!(dead_row.metrics.lifespan_ticks, Some(age_b1));
    assert_eq!(dead_row.preview, Some(0));
    assert_eq!(dead_page.previews[0].0, ref_b);
    assert_eq!(dead_page.previews[0].1, crate::visual_phenotype(&phen_b));

    // Living-only genome scorecard: no fabricated completed lifespan.
    let rec_c1 = records[&c1.raw()].clone();
    let age_c1 = vitagene_analytics::fitness::career_age_ticks(&rec_c1, tick);
    let living_genome = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetGenomeScorecard(Box::new(genome_scorecard_query(
            snapshot,
            ref_c.clone(),
        )))
    });
    let SimV2QueryResultV1::GenomeScorecard(living_page) = living_genome else {
        panic!("expected GenomeScorecard");
    };
    let living_row = &living_page.rows[0];
    assert_eq!(living_page.total, 1);
    assert_eq!(living_row.sample, rec_c1);
    assert_eq!(living_row.living, 1);
    assert_eq!(living_row.dead, 0);
    assert_eq!(living_row.max_age, age_c1);
    assert_eq!(living_row.metrics.lifespan_ticks, None);
    assert_eq!(living_row.metrics.seconds_q16, None);
    assert_eq!(living_row.key(RankingMetric::Longevity), None);
    assert_eq!(living_page.previews[0].0, ref_c);
    assert_eq!(living_page.previews[0].1, crate::visual_phenotype(&phen_c));
    assert_eq!(
        living_row.metrics,
        vitagene_analytics::fitness::metrics_for_career(&rec_c1, tick, base_hz)
    );

    // Genome scorecard aggregates two cells carrying the same genome and
    // reports one deduplicated preview with the canonical (lowest-id) sample.
    let rec_a2 = records[&a2.raw()].clone();
    let age_a2 = vitagene_analytics::fitness::career_age_ticks(&rec_a2, tick);
    let genome_result = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetGenomeScorecard(Box::new(genome_scorecard_query(
            snapshot,
            ref_a.clone(),
        )))
    });
    let SimV2QueryResultV1::GenomeScorecard(genome_page) = genome_result else {
        panic!("expected GenomeScorecard");
    };
    assert_eq!(genome_page.total, 1);
    assert_eq!(genome_page.rows.len(), 1);
    assert_eq!(genome_page.previews.len(), 1);
    let genome_row = &genome_page.rows[0];
    assert_eq!(genome_row.sample, rec_a1);
    assert_eq!(genome_row.living, 1);
    assert_eq!(genome_row.dead, 1);
    assert_eq!(genome_row.partial, 0);
    assert_eq!(genome_row.total_ticks, age_a1.saturating_add(age_a2));
    assert_eq!(genome_row.max_age, age_a1.max(age_a2));
    assert_eq!(
        genome_row.median_age,
        age_a1.min(age_a2) + (age_a1.max(age_a2) - age_a1.min(age_a2)) / 2
    );
    assert_eq!(
        genome_row.max_depth,
        rec_a1.birth_depth.max(rec_a2.birth_depth)
    );
    let mut expected_totals = rec_a1.counts.clone();
    expected_totals.merge(&rec_a2.counts);
    assert_eq!(genome_row.totals, expected_totals);
    let expected_metrics = vitagene_analytics::fitness::metrics_for_group(
        &[rec_a1.clone(), rec_a2.clone()],
        tick,
        base_hz,
    );
    assert_eq!(genome_row.metrics, expected_metrics);
    assert_eq!(genome_row.metrics.lifespan_ticks, {
        let death_tick = rec_a2.death.expect("dead").0;
        Some(death_tick.saturating_sub(rec_a2.birth_tick))
    });
    assert_eq!(genome_row.preview, Some(0));
    assert_eq!(genome_page.previews[0].0, ref_a);

    // Lineage scorecard matches genome aggregation when cells share lineage.
    let lineage_a = rec_a1.lineage_id;
    assert_eq!(rec_a2.lineage_id, lineage_a);
    let lineage_result = harness.complete(|snapshot| {
        let mut query = LeaderboardQueryV1::new(snapshot);
        query.group = RankingGroup::Lineages;
        query.lineage = Some(lineage_a);
        SimV2QueryPayloadV1::GetGenomeScorecard(Box::new(query))
    });
    let SimV2QueryResultV1::GenomeScorecard(lineage_page) = lineage_result else {
        panic!("expected GenomeScorecard");
    };
    assert_eq!(lineage_page, genome_page);

    // Scorecard targets that are absent (or filtered out) return NotFound.
    let reply = harness.send(SimV2QueryPayloadV1::GetCellScorecard(Box::new(
        cell_scorecard_query(harness.snapshot(), 999_999),
    )));
    expect_rejected(reply, SimErrorCode::NotFound);
    let missing_genome = GenomeRefV1::new(1, vitagene_protocol::Digest::from_bytes([0xEE; 32]));
    let reply = harness.send(SimV2QueryPayloadV1::GetGenomeScorecard(Box::new(
        genome_scorecard_query(harness.snapshot(), missing_genome),
    )));
    expect_rejected(reply, SimErrorCode::NotFound);

    // Read-only queries leave the authoritative state and RNG untouched.
    assert_eq!(harness.host.state_hash().expect("hash"), hash_before);
    assert_eq!(harness.v1_summary(), summary_before);
}

#[test]
fn v2_genome_leaderboard_sorts_paginates_filters_and_computes_pareto_front() {
    let fixture = build_leaderboard_fixture();
    let LeaderboardFixture {
        sim,
        ref_a,
        ref_b,
        ref_c,
        a1,
        a2,
        b1,
        c1,
        tick,
        base_hz,
        records,
        ..
    } = fixture;
    let _ = (tick, base_hz);
    let mut harness = Harness::from_sim(sim);
    let hash_before = harness.host.state_hash().expect("hash");

    let full = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(genome_leaderboard_query(
            snapshot, 16, None,
        )))
    });
    let SimV2QueryResultV1::GenomeLeaderboard(full) = full else {
        panic!("expected GenomeLeaderboard");
    };
    assert_eq!(full.total, 3);
    assert_eq!(full.rows.len(), 3);
    assert_eq!(full.next_cursor, None);
    assert_eq!(full.evicted, 0);
    assert_eq!(
        full.rows.iter().map(|r| r.rank).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert_eq!(full.previews.len(), 3);
    assert!(full.previews.windows(2).all(|pair| pair[0].0 < pair[1].0));
    for row in &full.rows {
        assert_eq!(
            row.preview,
            Some(
                full.previews
                    .iter()
                    .position(|(genome, _)| genome == &row.sample.genome)
                    .expect("preview present") as u16
            )
        );
    }
    // Group counts: A has one living + one dead, B one dead, C one living.
    let row_by_genome = |genome: &GenomeRefV1| {
        full.rows
            .iter()
            .find(|row| &row.sample.genome == genome)
            .expect("genome row")
    };
    let row_a = row_by_genome(&ref_a);
    assert_eq!((row_a.living, row_a.dead, row_a.partial), (1, 1, 0));
    assert_eq!(row_a.sample.cell_id, a1.raw().min(a2.raw()));
    let row_b = row_by_genome(&ref_b);
    assert_eq!((row_b.living, row_b.dead, row_b.partial), (0, 1, 0));
    assert_eq!(row_b.sample.cell_id, b1.raw());
    let row_c = row_by_genome(&ref_c);
    assert_eq!((row_c.living, row_c.dead, row_c.partial), (1, 0, 0));
    assert_eq!(row_c.sample.cell_id, c1.raw());

    // Lineage grouping over the same ecology founders yields one row per
    // lineage; two cells sharing a genome share one lineage preview slot.
    let lineage_groups = harness.complete(|snapshot| {
        let mut query = genome_leaderboard_query(snapshot, 16, None);
        query.group = RankingGroup::Lineages;
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(query))
    });
    let SimV2QueryResultV1::GenomeLeaderboard(lineage_groups) = lineage_groups else {
        panic!("expected GenomeLeaderboard");
    };
    assert_eq!(lineage_groups.total, 3);
    assert_eq!(lineage_groups.rows, full.rows);
    let cell_groups = harness.complete(|snapshot| {
        let mut query = LeaderboardQueryV1::new(snapshot);
        query.group = RankingGroup::Cells;
        query.page.limit = 16;
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(query))
    });
    let SimV2QueryResultV1::GenomeLeaderboard(cell_groups) = cell_groups else {
        panic!("expected GenomeLeaderboard");
    };
    assert_eq!(cell_groups.total, 4);
    assert_eq!(cell_groups.rows.len(), 4);
    assert_eq!(cell_groups.previews.len(), 3);
    assert!(
        cell_groups
            .previews
            .windows(2)
            .all(|pair| pair[0].0 < pair[1].0)
    );
    assert!(cell_groups.rows.iter().all(|row| {
        row.preview
            .is_some_and(|slot| cell_groups.previews[slot as usize].0 == row.sample.genome)
    }));
    let preview_a1 = cell_groups
        .rows
        .iter()
        .find(|row| row.sample.cell_id == a1.raw())
        .unwrap()
        .preview;
    let preview_a2 = cell_groups
        .rows
        .iter()
        .find(|row| row.sample.cell_id == a2.raw())
        .unwrap()
        .preview;
    assert_eq!(preview_a1, preview_a2);
    assert!(preview_a1.is_some());

    // Default sort is Age descending with deterministic cell_id tie-breaks.
    for pair in full.rows.windows(2) {
        let left = pair[0].key(RankingMetric::Age).unwrap();
        let right = pair[1].key(RankingMetric::Age).unwrap();
        assert!(
            left > right || (left == right && pair[0].sample.cell_id < pair[1].sample.cell_id),
            "not sorted by age desc: {pair:?}"
        );
    }

    // Configurable Pareto axes: complete rows with equal (0,0) keys are all on
    // the front, while missing Efficiency keys yield false by default.
    let default_pareto = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(genome_leaderboard_query(
            snapshot, 16, None,
        )))
    });
    let SimV2QueryResultV1::GenomeLeaderboard(default_pareto) = default_pareto else {
        panic!("expected GenomeLeaderboard");
    };
    assert_eq!(default_pareto.rows, full.rows);
    let mut axes_query = genome_leaderboard_query(harness.snapshot(), 16, None);
    axes_query.sort = RankingMetric::Offspring;
    axes_query.descending = false;
    axes_query.pareto_x = RankingMetric::Offspring;
    axes_query.pareto_y = RankingMetric::Actions;
    let pareto_result = harness.complete(move |snapshot| {
        let mut query = axes_query;
        query.snapshot = snapshot;
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(query))
    });
    let SimV2QueryResultV1::GenomeLeaderboard(pareto_page) = pareto_result else {
        panic!("expected GenomeLeaderboard");
    };
    assert_eq!(pareto_page.rows.len(), 3);
    for row in &pareto_page.rows {
        assert_eq!(row.key(RankingMetric::Offspring), Some(0));
        assert_eq!(row.key(RankingMetric::Actions), Some(0));
        assert_eq!(row.pareto, Some(true));
    }
    assert!(
        default_pareto
            .rows
            .iter()
            .all(|row| row.pareto == Some(false))
    );

    // Missing longevity keys sort last regardless of direction; all-None keys
    // tie-break by canonical representative cell_id.
    let mut longevity = genome_leaderboard_query(harness.snapshot(), 16, None);
    longevity.sort = RankingMetric::Longevity;
    longevity.descending = false;
    let longevity_result = harness.complete(move |snapshot| {
        let mut query = longevity;
        query.snapshot = snapshot;
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(query))
    });
    let SimV2QueryResultV1::GenomeLeaderboard(longevity_page) = longevity_result else {
        panic!("expected GenomeLeaderboard");
    };
    assert_eq!(longevity_page.rows.last().unwrap().sample.genome, ref_c);
    assert!(
        longevity_page.rows[..2]
            .iter()
            .all(|row| row.key(RankingMetric::Longevity).is_some())
    );
    let mut efficiency = genome_leaderboard_query(harness.snapshot(), 16, None);
    efficiency.sort = RankingMetric::Efficiency;
    efficiency.descending = false;
    let efficiency_result = harness.complete(move |snapshot| {
        let mut query = efficiency;
        query.snapshot = snapshot;
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(query))
    });
    let SimV2QueryResultV1::GenomeLeaderboard(efficiency_page) = efficiency_result else {
        panic!("expected GenomeLeaderboard");
    };
    assert!(
        efficiency_page
            .rows
            .windows(2)
            .all(|pair| pair[0].sample.cell_id < pair[1].sample.cell_id)
    );

    // Pagination walks all rows without losing data; previews are page-local,
    // deduplicated and sorted.
    let base_page = genome_leaderboard_query(harness.snapshot(), 1, None);
    let mut collected = Vec::new();
    let mut cursor = None;
    for _ in 0..4 {
        let mut page_query = base_page.clone();
        page_query.page.cursor = cursor.clone();
        let payload = SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(page_query));
        let result = expect_completed(harness.send(payload));
        let SimV2QueryResultV1::GenomeLeaderboard(page) = result else {
            panic!("expected GenomeLeaderboard");
        };
        assert_eq!(page.total, 3);
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.rows[0].rank as usize, collected.len() + 1);
        assert_eq!(page.previews.len(), 1);
        assert_eq!(page.previews[0].0, page.rows[0].sample.genome);
        collected.extend(page.rows.clone());
        cursor = page.next_cursor.clone();
        if cursor.is_none() {
            break;
        }
        assert_eq!(cursor.as_ref().map(Vec::len), Some(36));
    }
    assert_eq!(collected.len(), full.rows.len());
    for (paged_row, full_row) in collected.iter().zip(&full.rows) {
        let mut normalized = full_row.clone();
        // Previews are page-local: one unique genome per one-row page.
        normalized.preview = Some(0);
        assert_eq!(paged_row, &normalized);
    }
    assert_eq!(cursor, None);
    assert!(full.rows.windows(2).all(|pair| pair[0] != pair[1]));

    // Life/time/age/observation filters operate on whole career records.
    let mut dead_query = genome_leaderboard_query(harness.snapshot(), 16, None);
    dead_query.life = LifeFilter::Dead;
    let dead_result = harness.complete(move |snapshot| {
        let mut query = dead_query;
        query.snapshot = snapshot;
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(query))
    });
    let SimV2QueryResultV1::GenomeLeaderboard(dead_page) = dead_result else {
        panic!("expected GenomeLeaderboard");
    };
    assert_eq!(dead_page.total, 2);
    expect_page_rows(&dead_page, |row| row.living == 0 && row.dead == 1);
    let dead_a = dead_page
        .rows
        .iter()
        .find(|row| row.sample.genome == ref_a)
        .unwrap();
    assert_eq!(dead_a.sample.cell_id, a2.raw());

    let mut alive_query = genome_leaderboard_query(harness.snapshot(), 16, None);
    alive_query.life = LifeFilter::Alive;
    let alive_result = harness.complete(move |snapshot| {
        let mut query = alive_query;
        query.snapshot = snapshot;
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(query))
    });
    let SimV2QueryResultV1::GenomeLeaderboard(alive_page) = alive_result else {
        panic!("expected GenomeLeaderboard");
    };
    assert_eq!(alive_page.total, 2);
    expect_page_rows(&alive_page, |row| row.living == 1 && row.dead == 0);
    let alive_a = alive_page
        .rows
        .iter()
        .find(|row| row.sample.genome == ref_a)
        .unwrap();
    assert_eq!(alive_a.sample.cell_id, a1.raw());
    assert_eq!(alive_a.metrics.lifespan_ticks, None);

    let mut window_query = LeaderboardQueryV1::new(harness.snapshot());
    window_query.group = RankingGroup::Cells;
    window_query.from_tick = 6;
    window_query.to_tick = Some(9);
    window_query.sort = RankingMetric::Age;
    window_query.descending = true;
    let window_result = harness.complete(move |snapshot| {
        let mut query = window_query;
        query.snapshot = snapshot;
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(query))
    });
    let SimV2QueryResultV1::GenomeLeaderboard(window_page) = window_result else {
        panic!("expected GenomeLeaderboard");
    };
    let expected_window_cells: Vec<u64> = records
        .values()
        .filter(|record| {
            let end = record.death.map_or(tick, |(death_tick, _)| death_tick);
            record.birth_tick <= 9 && end >= 6
        })
        .map(|record| record.cell_id)
        .collect();
    let mut window_cells: Vec<u64> = window_page
        .rows
        .iter()
        .map(|row| row.sample.cell_id)
        .collect();
    assert_eq!(window_page.total as usize, expected_window_cells.len());
    window_cells.sort_unstable();
    let mut sorted_expected = expected_window_cells;
    sorted_expected.sort_unstable();
    assert_eq!(window_cells, sorted_expected);
    let window_a2 = window_page
        .rows
        .iter()
        .find(|row| row.sample.cell_id == a2.raw())
        .expect("a2 career overlaps window");
    let rec_a2 = &records[&a2.raw()];
    assert_eq!(
        window_a2.total_ticks,
        vitagene_analytics::fitness::career_age_ticks(rec_a2, tick),
        "whole career is included without inventing a window split"
    );
    assert_eq!(window_a2.sample, *rec_a2);
    assert!(
        window_page
            .rows
            .iter()
            .all(|row| row.sample.cell_id != b1.raw())
    );

    // min_age excludes younger careers using career age.
    let threshold = vitagene_analytics::fitness::career_age_ticks(&records[&b1.raw()], tick) + 1;
    let mut min_age_query = LeaderboardQueryV1::new(harness.snapshot());
    min_age_query.group = RankingGroup::Cells;
    min_age_query.min_age = threshold;
    let min_age_result = harness.complete(move |snapshot| {
        let mut query = min_age_query;
        query.snapshot = snapshot;
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(query))
    });
    let SimV2QueryResultV1::GenomeLeaderboard(min_age_page) = min_age_result else {
        panic!("expected GenomeLeaderboard");
    };
    let expected_min_age: Vec<u64> = records
        .values()
        .filter(|record| vitagene_analytics::fitness::career_age_ticks(record, tick) >= threshold)
        .map(|record| record.cell_id)
        .collect();
    let mut min_age_cells: Vec<u64> = min_age_page
        .rows
        .iter()
        .map(|row| row.sample.cell_id)
        .collect();
    min_age_cells.sort_unstable();
    let mut expected_min_age = expected_min_age;
    expected_min_age.sort_unstable();
    assert_eq!(min_age_cells, expected_min_age);
    assert!(min_age_cells.iter().all(|id| *id != b1.raw()));
    assert_eq!(min_age_page.total as usize, min_age_cells.len());

    // min_observations filters groups by number of filtered records.
    let mut min_obs_query = genome_leaderboard_query(harness.snapshot(), 16, None);
    min_obs_query.min_observations = 2;
    let min_obs_result = harness.complete(move |snapshot| {
        let mut query = min_obs_query;
        query.snapshot = snapshot;
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(query))
    });
    let SimV2QueryResultV1::GenomeLeaderboard(min_obs_page) = min_obs_result else {
        panic!("expected GenomeLeaderboard");
    };
    assert_eq!(min_obs_page.total, 1);
    assert_eq!(min_obs_page.rows.len(), 1);
    assert_eq!(min_obs_page.rows[0].sample.genome, ref_a);
    assert_eq!(min_obs_page.rows[0].living, 1);
    assert_eq!(min_obs_page.rows[0].dead, 1);

    let mut empty_query = LeaderboardQueryV1::new(harness.snapshot());
    empty_query.group = RankingGroup::Cells;
    empty_query.min_observations = 2;
    let empty_result = harness.complete(move |snapshot| {
        let mut query = empty_query;
        query.snapshot = snapshot;
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(query))
    });
    let SimV2QueryResultV1::GenomeLeaderboard(empty_page) = empty_result else {
        panic!("expected GenomeLeaderboard");
    };
    assert_eq!(empty_page.total, 0);
    assert!(empty_page.rows.is_empty());
    assert!(empty_page.previews.is_empty());
    assert_eq!(empty_page.next_cursor, None);

    // Genome/lineage/cell filters restrict the grouping input.
    let mut genome_filter = LeaderboardQueryV1::new(harness.snapshot());
    genome_filter.group = RankingGroup::Cells;
    genome_filter.genome = Some(ref_a.clone());
    let genome_filter_result = harness.complete(move |snapshot| {
        let mut query = genome_filter;
        query.snapshot = snapshot;
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(query))
    });
    let SimV2QueryResultV1::GenomeLeaderboard(genome_filter_page) = genome_filter_result else {
        panic!("expected GenomeLeaderboard");
    };
    assert_eq!(genome_filter_page.total, 2);
    assert!(
        genome_filter_page
            .rows
            .iter()
            .all(|row| row.sample.genome == ref_a)
    );

    let mut lineage_filter = LeaderboardQueryV1::new(harness.snapshot());
    lineage_filter.group = RankingGroup::Cells;
    lineage_filter.lineage = Some(records[&a1.raw()].lineage_id);
    let lineage_filter_result = harness.complete(move |snapshot| {
        let mut query = lineage_filter;
        query.snapshot = snapshot;
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(query))
    });
    let SimV2QueryResultV1::GenomeLeaderboard(lineage_filter_page) = lineage_filter_result else {
        panic!("expected GenomeLeaderboard");
    };
    assert_eq!(lineage_filter_page.total, 2);
    assert!(
        lineage_filter_page
            .rows
            .iter()
            .all(|row| row.sample.lineage_id == records[&a1.raw()].lineage_id)
    );

    let mut cell_filter = LeaderboardQueryV1::new(harness.snapshot());
    cell_filter.group = RankingGroup::Cells;
    cell_filter.cell_id = Some(b1.raw());
    let cell_filter_result = harness.complete(move |snapshot| {
        let mut query = cell_filter;
        query.snapshot = snapshot;
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(query))
    });
    let SimV2QueryResultV1::GenomeLeaderboard(cell_filter_page) = cell_filter_result else {
        panic!("expected GenomeLeaderboard");
    };
    assert_eq!(cell_filter_page.total, 1);
    assert_eq!(cell_filter_page.rows[0].sample.cell_id, b1.raw());

    assert_eq!(harness.host.state_hash().expect("hash"), hash_before);
}

#[test]
fn v2_leaderboard_partial_observations_and_censored_lifespans() {
    let phen = leaderboard_phenotype(4);
    let mut sim = Simulation::from_asm(
        populated_config(),
        &asm_with_phenotype_cassette(&phen, "PartialA"),
    )
    .expect("partial sim builds");
    let genome_a = sim.genomes().iter().next().expect("founder").0;
    let phen_b = leaderboard_phenotype(5);
    let genome_b = intern_asm(&mut sim, &asm_with_phenotype_cassette(&phen_b, "PartialB"));
    let live_a = sim
        .spawn_cell_at(genome_a, Vec2::new(Fx::from_int(4), Fx::from_int(4)))
        .expect("spawn live_a");
    let dead_a = sim
        .spawn_cell_at(genome_a, Vec2::new(Fx::from_int(8), Fx::from_int(4)))
        .expect("spawn dead_a");
    let partial_dead = sim
        .spawn_cell_at(genome_b, Vec2::new(Fx::from_int(12), Fx::from_int(4)))
        .expect("spawn partial_dead");
    sim.run_ticks(4).expect("step 4");
    assert!(
        sim.kill_cell(dead_a, vitagene_cell::DeathCause::UserCommand)
            .unwrap()
            .is_some()
    );
    assert!(
        sim.kill_cell(partial_dead, vitagene_cell::DeathCause::UserCommand)
            .unwrap()
            .is_some()
    );
    sim.run_ticks(6).expect("step 10");
    let tick = sim.tick().get();
    let ref_a = genome_ref_for_id(&sim, genome_a);
    let ref_b = genome_ref_for_id(&sim, genome_b);
    let base_hz = sim.config().cadence.base_hz;

    // Simulate a restored-old-snapshot partial record: observation starts
    // after birth, so early costs are unknown and metrics must exclude it.
    let mut snapshot = sim.career_snapshot();
    for row in snapshot.live.iter_mut().chain(snapshot.archived.iter_mut()) {
        if row.cell_id == partial_dead.raw() {
            row.observed_from = row.birth_tick + 2;
            assert!(row.partial());
        }
    }
    sim.restore_careers(Some(&snapshot))
        .expect("restore careers");
    let snapshot = sim.career_snapshot();
    let records: std::collections::BTreeMap<u64, CellCareerSummary> = snapshot
        .live
        .iter()
        .chain(snapshot.archived.iter())
        .map(|record| (record.cell_id, record.clone()))
        .collect();
    assert!(records[&partial_dead.raw()].partial());
    assert!(!records[&live_a.raw()].partial());
    assert!(!records[&dead_a.raw()].partial());

    let mut harness = Harness::from_sim(sim);

    // Complete living + complete dead: lifespan uses only the dead record.
    let result = harness.complete(|snap| {
        SimV2QueryPayloadV1::GetGenomeScorecard(Box::new(genome_scorecard_query(
            snap,
            ref_a.clone(),
        )))
    });
    let SimV2QueryResultV1::GenomeScorecard(page) = result else {
        panic!("expected GenomeScorecard");
    };
    let row_a = &page.rows[0];
    assert_eq!(row_a.living, 1);
    assert_eq!(row_a.dead, 1);
    assert_eq!(row_a.partial, 0);
    let rec_dead_a = &records[&dead_a.raw()];
    let expected_lifespan = rec_dead_a
        .death
        .expect("dead")
        .0
        .saturating_sub(rec_dead_a.birth_tick);
    assert_eq!(row_a.metrics.lifespan_ticks, Some(expected_lifespan));
    let rec_live_a = &records[&live_a.raw()];
    let expected_metrics = vitagene_analytics::fitness::metrics_for_group(
        &[rec_live_a.clone(), rec_dead_a.clone()],
        tick,
        base_hz,
    );
    assert_eq!(row_a.metrics, expected_metrics);
    assert_eq!(
        row_a.max_age,
        vitagene_analytics::fitness::career_age_ticks(rec_live_a, tick).max(
            vitagene_analytics::fitness::career_age_ticks(rec_dead_a, tick)
        )
    );

    // Partial-only group: counted as an observation but excluded from all
    // metrics; totals-backed keys are unavailable for partial groups.
    let partial_result = harness.complete(|snap| {
        SimV2QueryPayloadV1::GetGenomeScorecard(Box::new(genome_scorecard_query(
            snap,
            ref_b.clone(),
        )))
    });
    let SimV2QueryResultV1::GenomeScorecard(partial_page) = partial_result else {
        panic!("expected GenomeScorecard");
    };
    let row_b = &partial_page.rows[0];
    assert_eq!(row_b.living, 0);
    assert_eq!(row_b.dead, 1);
    assert_eq!(row_b.partial, 1);
    assert!(row_b.sample.partial());
    assert_eq!(row_b.metrics, FitnessMetricsV1::default());
    assert_eq!(row_b.key(RankingMetric::Longevity), None);
    assert_eq!(row_b.key(RankingMetric::Offspring), None);
    assert_eq!(row_b.key(RankingMetric::Actions), None);
    assert_eq!(row_b.key(RankingMetric::Mutations), None);
    assert_eq!(row_b.pareto, Some(false));

    // Leaderboard with partial groups: Pareto flags respect unavailable keys
    // and partial groups stay off the front.
    let mut axes = genome_leaderboard_query(harness.snapshot(), 16, None);
    axes.pareto_x = RankingMetric::Offspring;
    axes.pareto_y = RankingMetric::Actions;
    let axes_result = harness.complete(move |snap| {
        let mut query = axes;
        query.snapshot = snap;
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(query))
    });
    let SimV2QueryResultV1::GenomeLeaderboard(axes_page) = axes_result else {
        panic!("expected GenomeLeaderboard");
    };
    assert_eq!(axes_page.total, 2);
    let axes_a = axes_page
        .rows
        .iter()
        .find(|row| row.sample.genome == ref_a)
        .unwrap();
    let axes_b = axes_page
        .rows
        .iter()
        .find(|row| row.sample.genome == ref_b)
        .unwrap();
    assert_eq!(axes_a.pareto, Some(true));
    assert_eq!(axes_b.pareto, Some(false));

    // Time window excludes careers that ended before it; overlapping living
    // careers still report their full age and metrics.
    let mut window = genome_leaderboard_query(harness.snapshot(), 16, None);
    window.from_tick = 5;
    window.to_tick = Some(9);
    let window_result = harness.complete(move |snap| {
        let mut query = window;
        query.snapshot = snap;
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(query))
    });
    let SimV2QueryResultV1::GenomeLeaderboard(window_page) = window_result else {
        panic!("expected GenomeLeaderboard");
    };
    assert_eq!(window_page.total, 1);
    assert_eq!(window_page.rows[0].sample.genome, ref_a);
    assert_eq!(window_page.rows[0].living, 1);
    assert_eq!(window_page.rows[0].dead, 0);
    assert_eq!(window_page.rows[0].metrics.lifespan_ticks, None);
    assert_eq!(
        window_page.rows[0].total_ticks,
        vitagene_analytics::fitness::career_age_ticks(rec_live_a, tick)
    );

    // Dead lifecycle filter includes both completed and partial dead careers.
    let mut dead = genome_leaderboard_query(harness.snapshot(), 16, None);
    dead.life = LifeFilter::Dead;
    dead.group = RankingGroup::Cells;
    let dead_result = harness.complete(move |snap| {
        let mut query = dead;
        query.snapshot = snap;
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(query))
    });
    let SimV2QueryResultV1::GenomeLeaderboard(dead_page) = dead_result else {
        panic!("expected GenomeLeaderboard");
    };
    assert_eq!(dead_page.total, 2);
    let mut partial_flags: Vec<u32> = dead_page.rows.iter().map(|row| row.partial).collect();
    partial_flags.sort_unstable();
    assert_eq!(partial_flags, vec![0, 1]);
}

#[test]
fn v2_leaderboard_errors_stale_snapshot_cursors_and_query_budget() {
    let fixture = build_leaderboard_fixture();
    let LeaderboardFixture {
        sim, ref_a, a1, b1, ..
    } = fixture;
    let mut harness = Harness::from_sim(sim);
    let snapshot = harness.snapshot();

    // Invalid query payloads are typed InvalidPayload before host execution.
    let reply = harness.send(SimV2QueryPayloadV1::GetCellScorecard(Box::new(
        LeaderboardQueryV1::new(snapshot.clone()),
    )));
    expect_rejected(reply, SimErrorCode::InvalidPayload);
    let mut wrong_group = cell_scorecard_query(snapshot.clone(), a1.raw());
    wrong_group.group = RankingGroup::Genomes;
    let reply = harness.send(SimV2QueryPayloadV1::GetCellScorecard(Box::new(wrong_group)));
    expect_rejected(reply, SimErrorCode::InvalidPayload);
    let mut no_genome = LeaderboardQueryV1::new(snapshot.clone());
    no_genome.group = RankingGroup::Genomes;
    let reply = harness.send(SimV2QueryPayloadV1::GetGenomeScorecard(Box::new(no_genome)));
    expect_rejected(reply, SimErrorCode::InvalidPayload);
    let mut over_limit =
        genome_leaderboard_query(snapshot.clone(), MAX_LEADERBOARD_PAGE as u32 + 1, None);
    over_limit.min_observations = 1;
    let reply = harness.send(SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(
        over_limit,
    )));
    expect_rejected(reply, SimErrorCode::InvalidPayload);
    let mut zero_obs = genome_leaderboard_query(snapshot.clone(), 4, None);
    zero_obs.min_observations = 0;
    let reply = harness.send(SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(
        zero_obs,
    )));
    expect_rejected(reply, SimErrorCode::InvalidPayload);
    let mut bad_window = genome_leaderboard_query(snapshot.clone(), 4, None);
    bad_window.from_tick = 20;
    bad_window.to_tick = Some(10);
    let reply = harness.send(SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(
        bad_window,
    )));
    expect_rejected(reply, SimErrorCode::InvalidPayload);

    // Malformed and tampered cursors.
    let malformed = genome_leaderboard_query(snapshot.clone(), 1, Some(vec![1, 2, 3]));
    let reply = harness.send(SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(
        malformed,
    )));
    expect_rejected(reply, SimErrorCode::InvalidPayload);
    let good_query = genome_leaderboard_query(snapshot.clone(), 1, None);
    let good_cursor = good_query.cursor(1).expect("cursor");
    let mut tampered = good_cursor.clone();
    tampered[10] ^= 0xFF;
    let tampered_query = genome_leaderboard_query(snapshot.clone(), 1, Some(tampered));
    let reply = harness.send(SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(
        tampered_query,
    )));
    expect_rejected(reply, SimErrorCode::InvalidPayload);
    let mut changed_query =
        genome_leaderboard_query(snapshot.clone(), 1, Some(good_cursor.clone()));
    changed_query.min_age = 1;
    let reply = harness.send(SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(
        changed_query,
    )));
    expect_rejected(reply, SimErrorCode::InvalidPayload);

    // Valid token with an out-of-bounds offset is a stale result set.
    let mut out_of_bounds = genome_leaderboard_query(snapshot.clone(), 1, None);
    out_of_bounds.page.cursor = Some(out_of_bounds.cursor(50).expect("cursor"));
    let reply = harness.send(SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(
        out_of_bounds,
    )));
    let error = expect_rejected(reply, SimErrorCode::StaleSnapshot);
    assert!(error.retryable);

    // A cursor for an older snapshot fails snapshot binding; reusing it with a
    // newer snapshot is rejected as a mismatched cursor.
    let first_page = harness.complete(|snap| {
        SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(genome_leaderboard_query(snap, 1, None)))
    });
    let SimV2QueryResultV1::GenomeLeaderboard(first_page) = first_page else {
        panic!("expected GenomeLeaderboard");
    };
    let old_cursor = first_page.next_cursor.expect("next cursor");
    let old_snapshot = harness.snapshot();
    harness.step(1);
    let mut old_query = genome_leaderboard_query(old_snapshot.clone(), 1, Some(old_cursor.clone()));
    old_query.sort = RankingMetric::Age;
    let request = harness.build_request(SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(
        old_query,
    )));
    let reply = harness.send_request(request);
    expect_rejected(reply, SimErrorCode::StaleSnapshot);
    let reused = genome_leaderboard_query(harness.snapshot(), 1, Some(old_cursor));
    let reply = harness.send(SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(reused)));
    expect_rejected(reply, SimErrorCode::InvalidPayload);

    // Query work budget is charged deterministically per scanned career.
    let sim_budget = Simulation::from_asm(
        SimConfig {
            initial_cells: 2,
            max_cells: 4,
            seed: 9,
            ..SimConfig::default()
        },
        "GENE Idle\n    HALT\nEND\n",
    )
    .expect("budget sim");
    let limits = crate::host::HostLimits {
        query_work_budget: 1,
        ..crate::host::HostLimits::default()
    };
    let host = SimHost::spawn_with_limits(
        sim_budget,
        crate::host::HOST_WORLD_ID,
        crate::host::HOST_BRANCH_ID,
        crate::host::HOST_WORLD_EPOCH,
        limits,
    )
    .expect("host");
    let mut query = LeaderboardQueryV1::new(SnapshotRefV1 {
        world_epoch: host.world_epoch(),
        branch_id: host.branch_id(),
        tick: 0,
        revision: 0,
        snapshot_token: None,
    });
    query.group = RankingGroup::Genomes;
    let request = SimV2QueryRequest {
        protocol_major: SIM_V2_QUERY_PROTOCOL_MAJOR,
        protocol_minor: SimV2QueryId::GetGenomeLeaderboard.protocol_minor(),
        request_id: 1,
        session_id: SESSION,
        world_id: host.world_id(),
        branch_id: host.branch_id(),
        world_epoch: host.world_epoch(),
        revision: 0,
        payload: SimV2QueryPayloadV1::GetGenomeLeaderboard(Box::new(query)),
    };
    let reply = host.request_v2_query(request).expect("reply");
    expect_rejected(reply, SimErrorCode::QuotaExceeded);

    // Sanity: the populated harness still has its canonical dead/living rows.
    assert_eq!(
        harness.complete(|snap| {
            SimV2QueryPayloadV1::GetCellScorecard(Box::new(cell_scorecard_query(snap, b1.raw())))
        }),
        harness.complete(|snap| {
            SimV2QueryPayloadV1::GetCellScorecard(Box::new(cell_scorecard_query(snap, b1.raw())))
        })
    );
    let _ = ref_a;
}

// ---------------------------------------------------------------------------
// VIT-254..257 lineage explorer queries (protocol v2.4)
// ---------------------------------------------------------------------------

use vitagene_cell::DeathCause;
use vitagene_lineage::MutationKind as LineageMutationKind;

const LINEAGE_IDLE_ASM: &str = "GENE Idle\n    HALT\nEND\n";
const LINEAGE_DIVIDE_ASM: &str = "GENE Grow\n    LOAD R0, #1\n    REPLICATE\n    DIVIDE\nEND\n";

fn lineage_ready_config(initial_cells: u32) -> SimConfig {
    let mut config = SimConfig {
        initial_cells,
        max_cells: 32,
        seed: 7,
        world: WorldConfig::new(32, 32, Fx::from_int(4)).with_chunk_size(16),
        ..SimConfig::default()
    };
    config.cell.initial_energy_raw = 2_400 * 256;
    config.cell.initial_biomass_raw = 16 * 65_536;
    config.cell.initial_membrane_raw = 8 * 65_536;
    config.vm.gene_activation_base_cost = 0;
    config.vm.fault_cost = 0;
    config.vm.costs = [0; 64];
    config
}

fn lineage_intern(sim: &mut Simulation, asm: &str) -> GenomeId {
    let genome = assemble(asm).expect("asm assembles");
    sim.genomes.intern_genome(&genome).expect("intern genome")
}

fn lineage_ref(sim: &Simulation, id: GenomeId) -> GenomeRefV1 {
    crate::intervention::genome_ref_for_id(sim, id).expect("genome ref")
}

fn lineage_force_divide(sim: &mut Simulation, parent: CellId) -> CellId {
    let before: BTreeSet<u64> = sim.cells().iter().map(|cell| cell.id.raw()).collect();
    {
        let cell = sim.cells.get_mut(parent).expect("parent exists");
        cell.energy_raw = 2_400 * 256;
        cell.b_raw = 16 * 65_536;
        cell.m_raw = 8 * 65_536;
        cell.lifecycle = vitagene_cell::LifecycleState::ReadyToDivide {
            started_tick: sim.tick,
            ready_tick: sim.tick,
            expires_tick: Tick(100_000),
            genome_len_instructions: 2,
            duration_ticks: 1,
            reserved_b_raw: 8 * 65_536,
            reserved_m_raw: 4 * 65_536,
        };
    }
    sim.divide_requests.insert(parent);
    for _ in 0..8 {
        sim.step().expect("step");
        if let Some(child) = sim
            .cells()
            .iter()
            .find(|cell| !before.contains(&cell.id.raw()))
        {
            return child.id;
        }
    }
    panic!("forced division did not produce a child");
}

fn lineage_override_birth_genome(
    sim: &mut Simulation,
    child: CellId,
    parent: CellId,
    parent_genome_id: GenomeId,
    asm: &str,
    kind: LineageMutationKind,
) -> GenomeId {
    let new_id = lineage_intern(sim, asm);
    let birth_tick = sim.career(child).expect("child career").birth_tick;
    let lineage_id = sim.career(child).expect("child career").lineage_id;
    if !sim.lineage.contains(parent_genome_id) {
        let digest = sim.genomes.get_digest(parent_genome_id);
        sim.lineage
            .add_root(
                parent_genome_id,
                Tick::ZERO,
                parent,
                vitagene_lineage::LineageId(lineage_id),
                digest,
            )
            .expect("root");
    }
    let digest = sim.genomes.get_digest(new_id);
    sim.lineage
        .add_mutation(
            new_id,
            &[parent_genome_id],
            kind,
            Tick(birth_tick),
            child,
            vitagene_lineage::LineageId(lineage_id),
            digest,
        )
        .expect("mutation record");
    sim.cells.get_mut(child).expect("child").genome = new_id;
    sim.observe_genome(child, new_id);
    new_id
}

fn lineage_cell_ids(harness: &mut Harness) -> Vec<u64> {
    let request = SimRequestV1::query(
        harness.next_id(),
        harness.session,
        harness.host.world_id(),
        harness.host.branch_id(),
        harness.host.world_epoch(),
        harness.revision,
        SimQueryV1::GetCells(vitagene_protocol::sim::GetCellsQueryV1 {
            snapshot: harness.snapshot(),
            bounds: None,
            page: vitagene_protocol::sim::PageRequestV1 {
                limit: 64,
                cursor: None,
            },
        }),
    );
    let reply = harness.host.request(request).expect("cells reply");
    assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
    match reply.body {
        SimReplyBodyV1::Result(SimReplyResultV1::Cells(page)) => {
            page.cells.into_iter().map(|cell| cell.cell_id).collect()
        }
        other => panic!("unexpected GetCells body: {other:?}"),
    }
}

fn lineage_map_query(snapshot: SnapshotRefV1, cell_id: u64, limit: u32) -> GetLineageMapQueryV1 {
    GetLineageMapQueryV1 {
        snapshot,
        cell_id,
        expand_cell_id: None,
        max_depth: 4,
        page: PageRequestV1 {
            limit,
            cursor: None,
        },
    }
}

#[test]
fn lineage_explorer_smoke_real_host() {
    let mut sim = Simulation::from_asm(lineage_ready_config(1), LINEAGE_DIVIDE_ASM).unwrap();
    for _ in 0..40 {
        sim.step().unwrap();
        if sim.cells().len() >= 2 {
            break;
        }
    }
    assert!(sim.cells().len() >= 2, "must divide");
    let mut harness = Harness::from_sim(sim);
    let map = match harness.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageMap(Box::new(lineage_map_query(snap, 1, 64)))
    }) {
        SimV2QueryResultV1::LineageMap(view) => *view,
        other => panic!("expected lineage map, got {other:?}"),
    };
    assert_eq!(map.focus_cell_id, 1);
    assert!(map.nodes.iter().any(|node| node.cell_id == 1));
    assert_eq!(map.energy.sampling_interval_ticks, 60);
    let journal = match harness.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageJournal(Box::new(GetLineageJournalQueryV1 {
            snapshot: snap,
            focus_cell_id: 1,
            page: PageRequestV1 {
                limit: 64,
                cursor: None,
            },
        }))
    }) {
        SimV2QueryResultV1::LineageJournal(view) => *view,
        other => panic!("expected lineage journal, got {other:?}"),
    };
    assert!(!journal.events.is_empty());
    let genome = map.passport.genome.clone().expect("genome");
    let compare = match harness.complete(|snap| {
        SimV2QueryPayloadV1::CompareGenomes(Box::new(CompareLineageGenomesQueryV1 {
            snapshot: snap,
            left: genome.clone(),
            right: genome.clone(),
            context: None,
            page: PageRequestV1 {
                limit: 64,
                cursor: None,
            },
        }))
    }) {
        SimV2QueryResultV1::GenomeComparison(view) => *view,
        other => panic!("expected comparison, got {other:?}"),
    };
    assert!(compare.available);
    assert!(compare.summary.identical);
    let promoter = match harness.complete(|snap| {
        SimV2QueryPayloadV1::EvaluatePromoters(Box::new(EvaluateLineagePromotersQueryV1 {
            snapshot: snap,
            targets: vec![LineagePromoterTargetV1 {
                cell_id: Some(1),
                genome: genome.clone(),
                gene_index: 0,
            }],
            energy_q16_16: 41 * 65_536,
        }))
    }) {
        SimV2QueryResultV1::PromoterEvaluation(view) => *view,
        other => panic!("expected promoter evaluation, got {other:?}"),
    };
    assert_eq!(
        promoter.targets[0].outcome,
        LineagePromoterOutcomeV1::Satisfied
    );
    let relationship = match harness.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageRelationship(Box::new(GetLineageRelationshipQueryV1 {
            snapshot: snap,
            left_cell_id: 1,
            right_cell_id: 2,
        }))
    }) {
        SimV2QueryResultV1::LineageRelationship(view) => *view,
        other => panic!("expected relationship, got {other:?}"),
    };
    assert_eq!(relationship.kind, LineageRelationshipKindV1::DirectAncestor);
}

#[test]
fn lineage_promoters_match_fixture_truth_table_and_three_valued_inputs() {
    let fixture = shared_lineage_fixture_v1();
    let mut sim = Simulation::from_asm(
        SimConfig {
            initial_cells: 1,
            max_cells: 4,
            seed: 3,
            ..SimConfig::default()
        },
        "GENE Gate WHEN ALL ENERGY >= 48 AND ACTIVE:1 == 1\n    HALT\nEND\nGENE Helper\n    HALT\nEND\n",
    )
    .unwrap();
    let cell = sim.cells().iter().next().unwrap().id;
    // Silence gene 1 so ACTIVE:1 is observably false in the frozen snapshot.
    let mask = &mut sim.vm_states.get_mut(&cell).unwrap().epigenome;
    mask.prepare_for(2);
    mask.silence(1);
    let threshold_56 = lineage_intern(
        &mut sim,
        "GENE Divide PRIORITY 0 WHEN ENERGY >= 56\n    HALT\nEND\n",
    );
    let threshold_32 = lineage_intern(
        &mut sim,
        "GENE Divide PRIORITY 0 WHEN ENERGY >= 32\n    HALT\nEND\n",
    );
    let ref_56 = lineage_ref(&sim, threshold_56);
    let ref_32 = lineage_ref(&sim, threshold_32);
    let gate_genome = sim.cells().get(cell).unwrap().genome;
    let gate_ref = lineage_ref(&sim, gate_genome);
    let nutrient_genome = lineage_intern(
        &mut sim,
        "GENE Nutrient WHEN NUTRIENTS >= 1\n    HALT\nEND\n",
    );
    let nutrient_ref = lineage_ref(&sim, nutrient_genome);
    let any_genome = lineage_intern(
        &mut sim,
        "GENE Gate WHEN ANY ENERGY >= 56 OR ACTIVE:1 == 1\n    HALT\nEND\nGENE Helper\n    HALT\nEND\n",
    );
    let any_ref = lineage_ref(&sim, any_genome);
    let missing_ref = GenomeRefV1::new(1, vitagene_protocol::Digest::from_bytes([0xAA; 32]));
    let unsupported_ref = GenomeRefV1::new(99, ref_56.digest);
    let mut harness = Harness::from_sim(sim);
    let hash = harness.host.state_hash().expect("hash");

    for case in &fixture.promoter_truth_table {
        let view = match harness.complete(|snap| {
            SimV2QueryPayloadV1::EvaluatePromoters(Box::new(EvaluateLineagePromotersQueryV1 {
                snapshot: snap,
                targets: vec![
                    LineagePromoterTargetV1 {
                        cell_id: None,
                        genome: ref_56.clone(),
                        gene_index: 0,
                    },
                    LineagePromoterTargetV1 {
                        cell_id: None,
                        genome: ref_32.clone(),
                        gene_index: 0,
                    },
                ],
                energy_q16_16: case.energy_q16_16,
            }))
        }) {
            SimV2QueryResultV1::PromoterEvaluation(view) => *view,
            other => panic!("expected promoter result, got {other:?}"),
        };
        assert_eq!(view.energy_q16_16, case.energy_q16_16);
        assert_eq!(view.targets.len(), 2);
        assert_eq!(
            view.targets[0].outcome, case.outcome_56,
            "56u at {}",
            case.energy_q16_16
        );
        assert_eq!(
            view.targets[1].outcome, case.outcome_32,
            "32u at {}",
            case.energy_q16_16
        );
        assert_eq!(
            view.targets[0].conditions[0].origin,
            LineageInputOriginV1::PlayerOverride
        );
        assert_eq!(
            view.targets[0].inputs[0].value_q16_16,
            Some(case.energy_q16_16)
        );
    }

    let view = match harness.complete(|snap| {
        SimV2QueryPayloadV1::EvaluatePromoters(Box::new(EvaluateLineagePromotersQueryV1 {
            snapshot: snap,
            targets: vec![
                LineagePromoterTargetV1 {
                    cell_id: Some(cell.raw()),
                    genome: gate_ref.clone(),
                    gene_index: 0,
                },
                LineagePromoterTargetV1 {
                    cell_id: None,
                    genome: gate_ref.clone(),
                    gene_index: 0,
                },
            ],
            energy_q16_16: 48 * 65_536,
        }))
    }) {
        SimV2QueryResultV1::PromoterEvaluation(view) => *view,
        other => panic!("expected promoter result, got {other:?}"),
    };
    assert_eq!(
        view.targets[0].outcome,
        LineagePromoterOutcomeV1::Unsatisfied
    );
    assert_eq!(
        view.targets[0].conditions[0].outcome,
        LineageTruthV1::True,
        "ENERGY >= 48"
    );
    assert_eq!(
        view.targets[0].conditions[1].outcome,
        LineageTruthV1::False,
        "ACTIVE:1 silenced in snapshot"
    );
    assert_eq!(
        view.targets[0].conditions[1].origin,
        LineageInputOriginV1::Snapshot
    );
    assert_eq!(
        view.targets[1].outcome,
        LineagePromoterOutcomeV1::Unavailable
    );
    assert_eq!(
        view.targets[1].unavailable_reason,
        Some(LineageUnavailableReasonV1::MissingGeneActivity)
    );

    let edge = match harness.complete(|snap| {
        SimV2QueryPayloadV1::EvaluatePromoters(Box::new(EvaluateLineagePromotersQueryV1 {
            snapshot: snap,
            targets: vec![
                LineagePromoterTargetV1 {
                    cell_id: Some(999),
                    genome: nutrient_ref.clone(),
                    gene_index: 0,
                },
                LineagePromoterTargetV1 {
                    cell_id: Some(cell.raw()),
                    genome: ref_56.clone(),
                    gene_index: 99,
                },
            ],
            energy_q16_16: 41 * 65_536,
        }))
    }) {
        SimV2QueryResultV1::PromoterEvaluation(view) => *view,
        other => panic!("expected promoter result, got {other:?}"),
    };
    assert_eq!(
        edge.targets[0].outcome,
        LineagePromoterOutcomeV1::Unavailable
    );
    assert_eq!(
        edge.targets[0].unavailable_reason,
        Some(LineageUnavailableReasonV1::MissingChannelInput)
    );
    assert_eq!(
        edge.targets[0].conditions[0].origin,
        LineageInputOriginV1::Missing
    );
    assert_eq!(
        edge.targets[1].outcome,
        LineagePromoterOutcomeV1::Unavailable
    );
    assert_eq!(
        edge.targets[1].unavailable_reason,
        Some(LineageUnavailableReasonV1::GeneNotFound)
    );
    // A snapshot cell supplies non-energy channels with Snapshot origin.
    let snapshot_channel = match harness.complete(|snap| {
        SimV2QueryPayloadV1::EvaluatePromoters(Box::new(EvaluateLineagePromotersQueryV1 {
            snapshot: snap,
            targets: vec![LineagePromoterTargetV1 {
                cell_id: Some(cell.raw()),
                genome: nutrient_ref,
                gene_index: 0,
            }],
            energy_q16_16: 41 * 65_536,
        }))
    }) {
        SimV2QueryResultV1::PromoterEvaluation(view) => *view,
        other => panic!("expected promoter result, got {other:?}"),
    };
    assert_eq!(
        snapshot_channel.targets[0].conditions[0].origin,
        LineageInputOriginV1::Snapshot
    );
    assert!(snapshot_channel.targets[0].outcome != LineagePromoterOutcomeV1::Unavailable);
    // ANY with a false active gene and low energy is unsatisfied; high energy
    // satisfies it through the standard Promoter::is_satisfied semantics.
    let any_low = match harness.complete(|snap| {
        SimV2QueryPayloadV1::EvaluatePromoters(Box::new(EvaluateLineagePromotersQueryV1 {
            snapshot: snap,
            targets: vec![LineagePromoterTargetV1 {
                cell_id: Some(cell.raw()),
                genome: any_ref.clone(),
                gene_index: 0,
            }],
            energy_q16_16: 10 * 65_536,
        }))
    }) {
        SimV2QueryResultV1::PromoterEvaluation(view) => *view,
        other => panic!("expected promoter result, got {other:?}"),
    };
    assert_eq!(
        any_low.targets[0].outcome,
        LineagePromoterOutcomeV1::Unsatisfied
    );
    let any_high = match harness.complete(|snap| {
        SimV2QueryPayloadV1::EvaluatePromoters(Box::new(EvaluateLineagePromotersQueryV1 {
            snapshot: snap,
            targets: vec![LineagePromoterTargetV1 {
                cell_id: Some(cell.raw()),
                genome: any_ref,
                gene_index: 0,
            }],
            energy_q16_16: 56 * 65_536,
        }))
    }) {
        SimV2QueryResultV1::PromoterEvaluation(view) => *view,
        other => panic!("expected promoter result, got {other:?}"),
    };
    assert_eq!(
        any_high.targets[0].outcome,
        LineagePromoterOutcomeV1::Satisfied
    );

    let missing = match harness.complete(|snap| {
        SimV2QueryPayloadV1::EvaluatePromoters(Box::new(EvaluateLineagePromotersQueryV1 {
            snapshot: snap,
            targets: vec![
                LineagePromoterTargetV1 {
                    cell_id: None,
                    genome: missing_ref,
                    gene_index: 0,
                },
                LineagePromoterTargetV1 {
                    cell_id: None,
                    genome: unsupported_ref,
                    gene_index: 0,
                },
            ],
            energy_q16_16: 41 * 65_536,
        }))
    }) {
        SimV2QueryResultV1::PromoterEvaluation(view) => *view,
        other => panic!("expected promoter result, got {other:?}"),
    };
    assert_eq!(
        missing.targets[0].unavailable_reason,
        Some(LineageUnavailableReasonV1::MissingGenome)
    );
    assert_eq!(
        missing.targets[1].unavailable_reason,
        Some(LineageUnavailableReasonV1::UnsupportedGenome)
    );
    assert_eq!(harness.host.state_hash().expect("hash"), hash);
}

#[test]
fn lineage_promoters_any_all_gene_activity_origins_and_q16_boundaries() {
    let sim = Simulation::from_asm(
        SimConfig {
            initial_cells: 1,
            max_cells: 4,
            seed: 3,
            ..SimConfig::default()
        },
        "GENE Gate WHEN ALL ENERGY >= 41 AND ACTIVE:0 == 1\n    HALT\nEND\nGENE LightGate WHEN ANY LIGHT < 0.1 OR ENERGY >= 2400\n    HALT\nEND\n",
    )
    .unwrap();
    let cell = sim.cells().iter().next().unwrap().id;
    let genome = sim.cells().get(cell).unwrap().genome;
    let genome_ref = lineage_ref(&sim, genome);
    let mut harness = Harness::from_sim(sim);
    let hash_before = harness.host.state_hash().expect("hash");
    let summary_before = harness.v1_summary();

    let evaluate =
        |harness: &mut Harness, targets: Vec<LineagePromoterTargetV1>, energy_q16_16: i32| {
            match harness.complete(|snap| {
                SimV2QueryPayloadV1::EvaluatePromoters(Box::new(EvaluateLineagePromotersQueryV1 {
                    snapshot: snap,
                    targets,
                    energy_q16_16,
                }))
            }) {
                SimV2QueryResultV1::PromoterEvaluation(view) => *view,
                other => panic!("expected promoter evaluation, got {other:?}"),
            }
        };

    let any_target = LineagePromoterTargetV1 {
        cell_id: Some(cell.raw()),
        genome: genome_ref.clone(),
        gene_index: 1,
    };
    for (energy_u, energy_ge_2400) in [(41, false), (2399, false), (2400, true)] {
        let view = evaluate(
            &mut harness,
            vec![any_target.clone(), any_target.clone()],
            energy_u * 65_536,
        );
        assert_eq!(view.targets.len(), 2);
        assert_eq!(
            view.targets[0], view.targets[1],
            "same promoter and same inputs must evaluate identically"
        );
        let result = &view.targets[0];
        assert_eq!(result.gene_name.as_deref(), Some("LightGate"));
        let promoter = result.promoter.as_ref().expect("promoter");
        assert_eq!(promoter.logic, LineagePromoterLogicV1::Any);
        assert_eq!(result.logic, Some(LineagePromoterLogicV1::Any));
        assert_eq!(result.conditions.len(), 2);
        let light = &result.conditions[0];
        assert_eq!(
            light.condition.source_kind,
            LineageConditionSourceKindV1::Channel
        );
        assert_eq!(light.condition.source_index, 2, "LIGHT is channel 2");
        assert_eq!(light.origin, LineageInputOriginV1::Snapshot);
        let light_value = light.value_q16_16.expect("snapshot light value");
        let light_truth = match light.condition.op {
            LineageCompareOpV1::Lt => light_value < light.condition.threshold_q16_16,
            LineageCompareOpV1::Le => light_value <= light.condition.threshold_q16_16,
            LineageCompareOpV1::Gt => light_value > light.condition.threshold_q16_16,
            LineageCompareOpV1::Ge => light_value >= light.condition.threshold_q16_16,
            LineageCompareOpV1::Eq => light_value == light.condition.threshold_q16_16,
            LineageCompareOpV1::Ne => light_value != light.condition.threshold_q16_16,
        };
        assert_eq!(
            light.outcome,
            if light_truth {
                LineageTruthV1::True
            } else {
                LineageTruthV1::False
            }
        );
        let energy = &result.conditions[1];
        assert_eq!(energy.origin, LineageInputOriginV1::PlayerOverride);
        assert_eq!(energy.value_q16_16, Some(energy_u * 65_536));
        assert_eq!(
            energy.outcome,
            if energy_ge_2400 {
                LineageTruthV1::True
            } else {
                LineageTruthV1::False
            }
        );
        assert_eq!(
            result.outcome,
            if light.outcome == LineageTruthV1::True || energy_ge_2400 {
                LineagePromoterOutcomeV1::Satisfied
            } else {
                LineagePromoterOutcomeV1::Unsatisfied
            }
        );
        assert!(result.inputs.iter().any(|input| {
            input.source_kind == LineageConditionSourceKindV1::Channel
                && input.source_index == 2
                && input.origin == LineageInputOriginV1::Snapshot
                && input.value_q16_16 == Some(light_value)
        }));
        assert!(result.inputs.iter().any(|input| {
            input.source_kind == LineageConditionSourceKindV1::Channel
                && input.source_index == 1
                && input.origin == LineageInputOriginV1::PlayerOverride
                && input.value_q16_16 == Some(energy_u * 65_536)
        }));
    }

    // ALL + GeneActive from the snapshot, plus byte-exact Q16.16 boundary at 41 u.
    let all_target = LineagePromoterTargetV1 {
        cell_id: Some(cell.raw()),
        genome: genome_ref.clone(),
        gene_index: 0,
    };
    let exact_41 = evaluate(&mut harness, vec![all_target.clone()], 41 * 65_536);
    let all = &exact_41.targets[0];
    assert_eq!(all.outcome, LineagePromoterOutcomeV1::Satisfied);
    assert_eq!(all.conditions[0].outcome, LineageTruthV1::True);
    assert_eq!(
        all.conditions[0].origin,
        LineageInputOriginV1::PlayerOverride
    );
    assert_eq!(all.conditions[0].value_q16_16, Some(41 * 65_536));
    assert_eq!(
        all.conditions[1].condition.source_kind,
        LineageConditionSourceKindV1::GeneActive
    );
    assert_eq!(all.conditions[1].condition.source_index, 0);
    assert_eq!(all.conditions[1].origin, LineageInputOriginV1::Snapshot);
    assert_eq!(all.conditions[1].value_q16_16, Some(65_536));
    assert_eq!(all.conditions[1].outcome, LineageTruthV1::True);
    let below_41 = evaluate(&mut harness, vec![all_target], 41 * 65_536 - 1);
    let all_below = &below_41.targets[0];
    assert_eq!(all_below.outcome, LineagePromoterOutcomeV1::Unsatisfied);
    assert_eq!(all_below.conditions[0].outcome, LineageTruthV1::False);
    assert_eq!(all_below.conditions[0].value_q16_16, Some(41 * 65_536 - 1));
    assert!(
        all_below
            .inputs
            .iter()
            .any(|input| input.source_index == 1 && input.value_q16_16 == Some(41 * 65_536 - 1))
    );

    // Unknown inputs stay conservative (Unavailable), even when ANY has a
    // true branch or ALL has a false branch.
    let missing_light = evaluate(
        &mut harness,
        vec![LineagePromoterTargetV1 {
            cell_id: None,
            genome: genome_ref.clone(),
            gene_index: 1,
        }],
        2400 * 65_536,
    );
    let unknown_any = &missing_light.targets[0];
    assert_eq!(unknown_any.outcome, LineagePromoterOutcomeV1::Unavailable);
    assert_eq!(
        unknown_any.unavailable_reason,
        Some(LineageUnavailableReasonV1::MissingChannelInput)
    );
    assert_eq!(unknown_any.conditions[0].outcome, LineageTruthV1::Unknown);
    assert_eq!(
        unknown_any.conditions[0].origin,
        LineageInputOriginV1::Missing
    );
    assert_eq!(unknown_any.conditions[0].value_q16_16, None);
    assert_eq!(
        unknown_any.conditions[0].unavailable_reason,
        Some(LineageUnavailableReasonV1::MissingChannelInput)
    );
    assert_eq!(unknown_any.conditions[1].outcome, LineageTruthV1::True);
    assert_eq!(
        unknown_any.conditions[1].origin,
        LineageInputOriginV1::PlayerOverride
    );

    let missing_cell = evaluate(
        &mut harness,
        vec![LineagePromoterTargetV1 {
            cell_id: Some(999),
            genome: genome_ref.clone(),
            gene_index: 1,
        }],
        41 * 65_536,
    );
    let dead_or_missing = &missing_cell.targets[0];
    assert_eq!(
        dead_or_missing.outcome,
        LineagePromoterOutcomeV1::Unavailable
    );
    assert_eq!(
        dead_or_missing.unavailable_reason,
        Some(LineageUnavailableReasonV1::MissingChannelInput)
    );
    assert_eq!(
        dead_or_missing.conditions[0].origin,
        LineageInputOriginV1::Missing
    );
    assert_eq!(
        dead_or_missing.conditions[1].origin,
        LineageInputOriginV1::PlayerOverride
    );

    let missing_activity = evaluate(
        &mut harness,
        vec![LineagePromoterTargetV1 {
            cell_id: None,
            genome: genome_ref.clone(),
            gene_index: 0,
        }],
        41 * 65_536,
    );
    let no_activity = &missing_activity.targets[0];
    assert_eq!(no_activity.outcome, LineagePromoterOutcomeV1::Unavailable);
    assert_eq!(
        no_activity.unavailable_reason,
        Some(LineageUnavailableReasonV1::MissingGeneActivity)
    );
    assert_eq!(no_activity.conditions[0].outcome, LineageTruthV1::True);
    assert_eq!(no_activity.conditions[1].outcome, LineageTruthV1::Unknown);
    assert_eq!(
        no_activity.conditions[1].origin,
        LineageInputOriginV1::Missing
    );
    assert_eq!(
        no_activity.conditions[1].unavailable_reason,
        Some(LineageUnavailableReasonV1::MissingGeneActivity)
    );

    let gene_missing = evaluate(
        &mut harness,
        vec![LineagePromoterTargetV1 {
            cell_id: Some(cell.raw()),
            genome: genome_ref,
            gene_index: 9,
        }],
        41 * 65_536,
    );
    assert_eq!(
        gene_missing.targets[0].outcome,
        LineagePromoterOutcomeV1::Unavailable
    );
    assert_eq!(
        gene_missing.targets[0].unavailable_reason,
        Some(LineageUnavailableReasonV1::GeneNotFound)
    );

    // Read-only: no state/revision/tick/pause changes.
    assert_eq!(harness.host.state_hash().unwrap(), hash_before);
    let summary_after = harness.v1_summary();
    assert_eq!(summary_after.state, summary_before.state);
    assert_eq!(summary_after.snapshot, summary_before.snapshot);
    assert_eq!(harness.revision, 0);
    assert_eq!(harness.tick, 0);
}

#[test]
fn lineage_compare_genomes_full_diff_pages_unavailable_and_bounds() {
    let mut sim = Simulation::from_asm(
        SimConfig {
            initial_cells: 0,
            max_cells: 4,
            seed: 5,
            ..SimConfig::default()
        },
        LINEAGE_IDLE_ASM,
    )
    .unwrap();
    let base = lineage_intern(
        &mut sim,
        "GENE A PRIORITY 1\n    LOAD R0, #1\n    HALT\nEND\n",
    );
    let operand = lineage_intern(
        &mut sim,
        "GENE A PRIORITY 1\n    LOAD R0, #2\n    HALT\nEND\n",
    );
    let inserted = lineage_intern(
        &mut sim,
        "GENE A PRIORITY 1\n    LOAD R0, #1\n    LOAD R1, #3\n    HALT\nEND\n",
    );
    let promoter_56 = lineage_intern(
        &mut sim,
        "GENE A PRIORITY 1 WHEN ENERGY >= 56\n    HALT\nEND\n",
    );
    let promoter_32 = lineage_intern(
        &mut sim,
        "GENE A PRIORITY 1 WHEN ENERGY >= 32\n    HALT\nEND\n",
    );
    let const_1 = lineage_intern(
        &mut sim,
        "CONST 1\nGENE A PRIORITY 1\n    LOAD R0, POOL[0]\n    HALT\nEND\n",
    );
    let const_2 = lineage_intern(
        &mut sim,
        "CONST 2\nGENE A PRIORITY 1\n    LOAD R0, POOL[0]\n    HALT\nEND\n",
    );
    let noncoding_a = lineage_intern(&mut sim, "NONCODING 01\nGENE A\n    HALT\nEND\n");
    let noncoding_b = lineage_intern(&mut sim, "NONCODING 02\nGENE A\n    HALT\nEND\n");
    let duplicate_a = lineage_intern(
        &mut sim,
        "GENE Dup\n    HALT\nEND\nGENE Dup\n    HALT\nEND\n",
    );
    let duplicate_b = lineage_intern(
        &mut sim,
        "GENE Dup\n    HALT\nEND\nGENE Dup\n    LOAD R0, #7\n    HALT\nEND\n",
    );
    let mut many_left_asm = String::from("GENE Many\n");
    let mut many_right_asm = String::from("GENE Many\n");
    for index in 0..10 {
        many_left_asm.push_str(&format!("    LOAD R0, #{index}\n"));
        many_right_asm.push_str(&format!("    LOAD R0, #{}\n", index + 10));
    }
    many_left_asm.push_str("    HALT\nEND\n");
    many_right_asm.push_str("    HALT\nEND\n");
    let many_left = lineage_intern(&mut sim, &many_left_asm);
    let many_right = lineage_intern(&mut sim, &many_right_asm);
    let base_genome = assemble("GENE A PRIORITY 1\n    LOAD R0, #1\n    HALT\nEND\n").unwrap();
    let mutator_genome = base_genome
        .clone()
        .with_mutator_locus(vitagene_genome::MutatorLocus::uniform(32_768));
    let mutator_id = sim.genomes.intern_genome(&mutator_genome).unwrap();
    let ref_base = lineage_ref(&sim, base);
    let ref_operand = lineage_ref(&sim, operand);
    let ref_inserted = lineage_ref(&sim, inserted);
    let ref_p56 = lineage_ref(&sim, promoter_56);
    let ref_p32 = lineage_ref(&sim, promoter_32);
    let ref_c1 = lineage_ref(&sim, const_1);
    let ref_c2 = lineage_ref(&sim, const_2);
    let ref_n1 = lineage_ref(&sim, noncoding_a);
    let ref_n2 = lineage_ref(&sim, noncoding_b);
    let ref_d1 = lineage_ref(&sim, duplicate_a);
    let ref_d2 = lineage_ref(&sim, duplicate_b);
    let ref_many_l = lineage_ref(&sim, many_left);
    let ref_many_r = lineage_ref(&sim, many_right);
    let ref_mutator = lineage_ref(&sim, mutator_id);
    let mut harness = Harness::from_sim(sim);

    let compare = |harness: &mut Harness,
                   left: GenomeRefV1,
                   right: GenomeRefV1,
                   context: Option<LineageCompareContextV1>,
                   limit: u32| {
        match harness.complete(|snap| {
            SimV2QueryPayloadV1::CompareGenomes(Box::new(CompareLineageGenomesQueryV1 {
                snapshot: snap,
                left,
                right,
                context,
                page: PageRequestV1 {
                    limit,
                    cursor: None,
                },
            }))
        }) {
            SimV2QueryResultV1::GenomeComparison(view) => *view,
            other => panic!("expected comparison, got {other:?}"),
        }
    };

    let replaced = compare(
        &mut harness,
        ref_base.clone(),
        ref_operand.clone(),
        None,
        64,
    );
    assert!(replaced.available);
    assert_eq!(replaced.summary.instructions_replaced, 1);
    assert_eq!(replaced.instructions.len(), 1);
    let row = &replaced.instructions[0];
    assert_eq!(row.kind, LineageWordDiffKindV1::Replaced);
    assert!(row.left_word.is_some() && row.right_word.is_some());
    assert!(row.left_text.as_deref().unwrap().contains("LOAD"));
    assert!(row.right_text.as_deref().unwrap().contains("LOAD"));
    assert!(row.left_line.is_some() && row.right_line.is_some());
    assert!(!row.left_context.is_empty() || row.left_line == Some(2));
    assert_eq!(replaced.genes.len(), 1);
    assert_eq!(replaced.genes[0].kind, LineageGeneDiffKindV1::Modified);
    assert!(!replaced.summary.identical);

    let inserted_view = compare(
        &mut harness,
        ref_base.clone(),
        ref_inserted.clone(),
        None,
        64,
    );
    let kinds: Vec<_> = inserted_view.instructions.iter().map(|r| r.kind).collect();
    assert!(kinds.contains(&LineageWordDiffKindV1::Inserted));
    assert_eq!(inserted_view.summary.instructions_inserted, 1);
    let deleted_view = compare(&mut harness, ref_inserted, ref_base.clone(), None, 64);
    assert!(
        deleted_view
            .instructions
            .iter()
            .any(|r| r.kind == LineageWordDiffKindV1::Removed)
    );

    let promoter_view = compare(&mut harness, ref_p56.clone(), ref_p32.clone(), None, 64);
    assert_eq!(promoter_view.summary.promoter_changes, 1);
    assert_eq!(promoter_view.summary.instructions_replaced, 0);
    assert!(promoter_view.instructions.is_empty());
    assert!(promoter_view.genes[0].promoter_changed);
    assert!(promoter_view.genes[0].promoter_left.is_some());
    assert!(promoter_view.genes[0].promoter_right.is_some());

    let const_view = compare(&mut harness, ref_c1, ref_c2, None, 64);
    assert_eq!(const_view.summary.constant_diffs, 1);
    assert_eq!(
        const_view.constants[0].kind,
        LineageConstantDiffKindV1::Changed
    );
    assert_eq!(const_view.constants[0].left, Some(65_536));
    assert_eq!(const_view.constants[0].right, Some(131_072));

    let noncoding_view = compare(&mut harness, ref_n1, ref_n2, None, 64);
    assert!(noncoding_view.summary.noncoding_changed);
    assert_eq!(noncoding_view.noncoding.differing_bytes, 1);
    assert_eq!(
        noncoding_view.genes[0].kind,
        LineageGeneDiffKindV1::Identical
    );

    let duplicate_view = compare(&mut harness, ref_d1, ref_d2, None, 64);
    assert_eq!(duplicate_view.genes.len(), 2);
    assert_eq!(
        duplicate_view.genes[0].kind,
        LineageGeneDiffKindV1::Identical
    );
    assert_eq!(duplicate_view.genes[0].name_left.as_deref(), Some("Dup"));
    assert_eq!(
        duplicate_view.genes[1].kind,
        LineageGeneDiffKindV1::Modified
    );
    assert_eq!(duplicate_view.genes[1].name_right.as_deref(), Some("Dup"));

    let mutator_view = compare(&mut harness, ref_base.clone(), ref_mutator, None, 64);
    assert!(mutator_view.summary.mutator_changed);
    assert_eq!(
        mutator_view
            .left_description
            .as_ref()
            .unwrap()
            .format_version,
        1
    );
    assert_eq!(
        mutator_view
            .right_description
            .as_ref()
            .unwrap()
            .format_version,
        2
    );
    assert!(
        mutator_view
            .right_description
            .as_ref()
            .unwrap()
            .mutator
            .is_some()
    );

    // Pagination: rows never repeat or disappear and cursors bind to the query.
    let mut offset_pages = Vec::new();
    let request = harness.build_request(SimV2QueryPayloadV1::CompareGenomes(Box::new(
        CompareLineageGenomesQueryV1 {
            snapshot: harness.snapshot(),
            left: ref_many_l.clone(),
            right: ref_many_r.clone(),
            context: None,
            page: PageRequestV1 {
                limit: 3,
                cursor: None,
            },
        },
    )));
    let mut reply = harness.send_request(request);
    loop {
        let view = match expect_completed(reply) {
            SimV2QueryResultV1::GenomeComparison(view) => *view,
            other => panic!("expected comparison, got {other:?}"),
        };
        assert_eq!(view.total_instruction_diffs, 10);
        offset_pages.extend(view.instructions.iter().map(|r| (r.gene_index, r.pc)));
        match view.next_cursor {
            Some(cursor) => {
                let next = harness.build_request(SimV2QueryPayloadV1::CompareGenomes(Box::new(
                    CompareLineageGenomesQueryV1 {
                        snapshot: harness.snapshot(),
                        left: ref_many_l.clone(),
                        right: ref_many_r.clone(),
                        context: None,
                        page: PageRequestV1 {
                            limit: 3,
                            cursor: Some(cursor),
                        },
                    },
                )));
                reply = harness.send_request(next);
            }
            None => break,
        }
    }
    offset_pages.sort();
    assert_eq!(offset_pages, (0..10).map(|pc| (0, pc)).collect::<Vec<_>>());
    let swapped = compare(
        &mut harness,
        ref_many_r.clone(),
        ref_many_l.clone(),
        None,
        64,
    );
    assert_eq!(swapped.total_instruction_diffs, 10);
    assert_eq!(swapped.left, ref_many_r);
    assert_ne!(
        swapped.instructions[0].left_word,
        swapped.instructions[0].right_word
    );

    let page1 = compare(
        &mut harness,
        ref_many_l.clone(),
        ref_many_r.clone(),
        None,
        3,
    );
    let cursor = page1.next_cursor.clone().expect("next cursor");
    let wrong_limit = harness.build_request(SimV2QueryPayloadV1::CompareGenomes(Box::new(
        CompareLineageGenomesQueryV1 {
            snapshot: harness.snapshot(),
            left: ref_many_l.clone(),
            right: ref_many_r.clone(),
            context: None,
            page: PageRequestV1 {
                limit: 4,
                cursor: Some(cursor.clone()),
            },
        },
    )));
    expect_rejected(
        harness.send_request(wrong_limit),
        SimErrorCode::InvalidPayload,
    );
    let old_snapshot = harness.snapshot();
    harness.step(1);
    let stale = harness.build_request(SimV2QueryPayloadV1::CompareGenomes(Box::new(
        CompareLineageGenomesQueryV1 {
            snapshot: old_snapshot,
            left: ref_many_l.clone(),
            right: ref_many_r.clone(),
            context: None,
            page: PageRequestV1 {
                limit: 3,
                cursor: Some(cursor),
            },
        },
    )));
    expect_rejected(harness.send_request(stale), SimErrorCode::StaleSnapshot);

    let missing_ref = GenomeRefV1::new(1, vitagene_protocol::Digest::from_bytes([0xBB; 32]));
    let unavailable = compare(&mut harness, missing_ref, ref_base.clone(), None, 64);
    assert!(!unavailable.available);
    assert_eq!(
        unavailable.unavailable_side,
        Some(LineageGenomeSideV1::Left)
    );
    assert_eq!(
        unavailable.unavailable_reason,
        Some(LineageUnavailableReasonV1::MissingGenome)
    );
    assert!(unavailable.left_description.is_none());
    assert!(unavailable.right_description.is_some());
    assert!(
        unavailable
            .gaps
            .contains(&LineageUnavailableReasonV1::MissingGenome)
    );

    // Host query work budget rejects a heavy comparison honestly.
    let mut sim_budget = Simulation::from_asm(
        SimConfig {
            initial_cells: 0,
            max_cells: 2,
            seed: 5,
            ..SimConfig::default()
        },
        LINEAGE_IDLE_ASM,
    )
    .unwrap();
    let b1 = lineage_intern(&mut sim_budget, &many_left_asm);
    let b2 = lineage_intern(&mut sim_budget, &many_right_asm);
    let bref1 = lineage_ref(&sim_budget, b1);
    let bref2 = lineage_ref(&sim_budget, b2);
    let host = SimHost::spawn_with_limits(
        sim_budget,
        crate::host::HOST_WORLD_ID,
        crate::host::HOST_BRANCH_ID,
        crate::host::HOST_WORLD_EPOCH,
        crate::host::HostLimits {
            query_work_budget: 2,
            ..crate::host::HostLimits::default()
        },
    )
    .unwrap();
    let request = SimV2QueryRequest {
        protocol_major: SIM_V2_QUERY_PROTOCOL_MAJOR,
        protocol_minor: LINEAGE_EXPLORER_MINOR,
        request_id: 1,
        session_id: SESSION,
        world_id: host.world_id(),
        branch_id: host.branch_id(),
        world_epoch: host.world_epoch(),
        revision: 0,
        payload: SimV2QueryPayloadV1::CompareGenomes(Box::new(CompareLineageGenomesQueryV1 {
            snapshot: SnapshotRefV1 {
                world_epoch: host.world_epoch(),
                branch_id: host.branch_id(),
                tick: 0,
                revision: 0,
                snapshot_token: None,
            },
            left: bref1,
            right: bref2,
            context: None,
            page: PageRequestV1 {
                limit: 64,
                cursor: None,
            },
        })),
    };
    let reply = host.request_v2_query(request).expect("reply");
    expect_rejected(reply, SimErrorCode::QuotaExceeded);
}

#[test]
fn lineage_compare_promoters_are_available_for_every_present_gene_and_swap() {
    let mut sim = Simulation::from_asm(
        SimConfig {
            initial_cells: 0,
            max_cells: 4,
            seed: 5,
            ..SimConfig::default()
        },
        LINEAGE_IDLE_ASM,
    )
    .unwrap();
    let breathe_left = lineage_intern(
        &mut sim,
        "GENE Breathe PRIORITY 20 WHEN LIGHT < 0.1 OR ENERGY >= 2400\n    CONVERT R0, 1, 0\nEND\n",
    );
    let breathe_right = lineage_intern(
        &mut sim,
        "GENE Breathe PRIORITY 20 WHEN LIGHT < 0.1 OR ENERGY >= 2400\n    CMP R15, R6\nEND\n",
    );
    let promoter_56 = lineage_intern(
        &mut sim,
        "GENE Breathe PRIORITY 20 WHEN ENERGY >= 56\n    CMP R15, R6\nEND\n",
    );
    let only_one = lineage_intern(&mut sim, "GENE Only\n    HALT\nEND\n");
    let with_extra = lineage_intern(
        &mut sim,
        "GENE Only\n    HALT\nEND\nGENE Extra\n    HALT\nEND\n",
    );
    let duplicate_a = lineage_intern(
        &mut sim,
        "GENE Dup\n    HALT\nEND\nGENE Dup\n    HALT\nEND\n",
    );
    let duplicate_b = lineage_intern(
        &mut sim,
        "GENE Dup\n    HALT\nEND\nGENE Dup\n    LOAD R0, #7\n    HALT\nEND\n",
    );
    let ref_l = lineage_ref(&sim, breathe_left);
    let ref_r = lineage_ref(&sim, breathe_right);
    let ref_p56 = lineage_ref(&sim, promoter_56);
    let ref_one = lineage_ref(&sim, only_one);
    let ref_extra = lineage_ref(&sim, with_extra);
    let ref_dup_a = lineage_ref(&sim, duplicate_a);
    let ref_dup_b = lineage_ref(&sim, duplicate_b);
    let mut harness = Harness::from_sim(sim);

    let compare = |harness: &mut Harness,
                   left: GenomeRefV1,
                   right: GenomeRefV1,
                   context: Option<LineageCompareContextV1>,
                   limit: u32| {
        match harness.complete(|snap| {
            SimV2QueryPayloadV1::CompareGenomes(Box::new(CompareLineageGenomesQueryV1 {
                snapshot: snap,
                left,
                right,
                context,
                page: PageRequestV1 {
                    limit,
                    cursor: None,
                },
            }))
        }) {
            SimV2QueryResultV1::GenomeComparison(view) => *view,
            other => panic!("expected comparison, got {other:?}"),
        }
    };

    // #24/#66 shape: identical promoter, one replaced command.
    let changed = compare(&mut harness, ref_l.clone(), ref_r.clone(), None, 64);
    assert!(changed.available);
    assert!(!changed.summary.identical);
    assert_eq!(changed.summary.promoter_changes, 0);
    assert_eq!(changed.summary.instructions_replaced, 1);
    assert_eq!(changed.summary.genes_modified, 1);
    assert_eq!(changed.genes.len(), 1);
    let row = &changed.genes[0];
    assert_eq!(row.kind, LineageGeneDiffKindV1::Modified);
    assert!(!row.promoter_changed);
    assert_eq!(row.promoter_left, row.promoter_right);
    let promoter = row.promoter_left.as_ref().expect("left promoter present");
    assert_eq!(row.promoter_right.as_ref(), Some(promoter));
    assert_eq!(promoter.conditions.len(), 2);
    assert!(promoter.conditions.iter().any(|condition| {
        condition.source_kind == LineageConditionSourceKindV1::Channel
            && condition.source_index == 1
            && condition.op == LineageCompareOpV1::Ge
            && condition.threshold_q16_16 == 2400 * 65_536
    }));
    assert_eq!(changed.instructions.len(), 1);
    let diff = &changed.instructions[0];
    assert_eq!(diff.gene_index, 0);
    assert_eq!(diff.kind, LineageWordDiffKindV1::Replaced);
    let left_text = diff.left_text.as_deref().expect("left text");
    let right_text = diff.right_text.as_deref().expect("right text");
    assert!(
        left_text.contains("CONVERT R0, ENERGY, NUTRIENTS"),
        "{left_text}"
    );
    assert_eq!(right_text, "CMP R15, R6");

    // Swapping sides reverses the instruction direction, not the promoters.
    let swapped = compare(&mut harness, ref_r.clone(), ref_l.clone(), None, 64);
    assert_eq!(
        swapped.genes[0].promoter_left,
        swapped.genes[0].promoter_right
    );
    assert_eq!(
        swapped.genes[0].promoter_left.as_ref(),
        Some(promoter),
        "same promoter on both sides after swap"
    );
    assert!(!swapped.genes[0].promoter_changed);
    let swapped_diff = &swapped.instructions[0];
    assert!(
        swapped_diff
            .left_text
            .as_deref()
            .unwrap()
            .contains("CMP R15, R6")
    );
    assert!(
        swapped_diff
            .right_text
            .as_deref()
            .unwrap()
            .contains("CONVERT R0, ENERGY, NUTRIENTS")
    );

    // Equal programs still expose both promoters for verification.
    let equal = compare(&mut harness, ref_l.clone(), ref_l.clone(), None, 64);
    assert!(equal.summary.identical);
    assert_eq!(equal.summary.gene_diffs, 0);
    assert_eq!(equal.summary.instruction_diffs, 0);
    assert!(equal.instructions.is_empty());
    assert_eq!(equal.genes.len(), 1);
    assert_eq!(equal.genes[0].kind, LineageGeneDiffKindV1::Identical);
    assert!(!equal.genes[0].promoter_changed);
    assert_eq!(equal.genes[0].promoter_left, equal.genes[0].promoter_right);
    assert!(equal.genes[0].promoter_left.is_some());

    // Different conditions are still flagged and both are present.
    let different = compare(&mut harness, ref_p56, ref_r, None, 64);
    assert_eq!(different.summary.promoter_changes, 1);
    assert!(different.genes[0].promoter_changed);
    assert!(different.genes[0].promoter_left.is_some());
    assert!(different.genes[0].promoter_right.is_some());
    assert_ne!(
        different.genes[0].promoter_left,
        different.genes[0].promoter_right
    );

    // Added and removed genes have a promoter only on the side that exists.
    let added = compare(&mut harness, ref_one.clone(), ref_extra.clone(), None, 64);
    assert_eq!(added.genes.len(), 2);
    assert_eq!(added.genes[0].kind, LineageGeneDiffKindV1::Identical);
    assert!(added.genes[0].promoter_left.is_some() && added.genes[0].promoter_right.is_some());
    assert_eq!(added.genes[1].kind, LineageGeneDiffKindV1::Added);
    assert!(added.genes[1].promoter_left.is_none());
    assert!(added.genes[1].promoter_right.is_some());
    let removed = compare(&mut harness, ref_extra, ref_one, None, 64);
    assert_eq!(removed.genes[1].kind, LineageGeneDiffKindV1::Removed);
    assert!(removed.genes[1].promoter_left.is_some());
    assert!(removed.genes[1].promoter_right.is_none());

    // Duplicate gene names pair by index, not by name.
    let duplicates = compare(&mut harness, ref_dup_a, ref_dup_b, None, 64);
    assert_eq!(duplicates.genes.len(), 2);
    assert_eq!(duplicates.genes[0].kind, LineageGeneDiffKindV1::Identical);
    assert_eq!(duplicates.genes[1].kind, LineageGeneDiffKindV1::Modified);
    assert!(duplicates.genes[0].promoter_left.is_some());
    assert!(duplicates.genes[0].promoter_right.is_some());
    assert!(duplicates.genes[1].promoter_left.is_some());
    assert!(duplicates.genes[1].promoter_right.is_some());
    assert_eq!(duplicates.genes[1].index, 1);
    assert_eq!(duplicates.instructions[0].gene_index, 1);
    assert_eq!(
        duplicates.instructions[0].gene_name_left.as_deref(),
        Some("Dup")
    );
    assert_eq!(
        duplicates.instructions[0].gene_name_right.as_deref(),
        Some("Dup")
    );
}

#[test]
fn lineage_compare_keeps_pair_context_and_snapshot_binding_across_pages() {
    let mut sim = Simulation::from_asm(
        SimConfig {
            initial_cells: 0,
            max_cells: 2,
            seed: 5,
            ..SimConfig::default()
        },
        LINEAGE_IDLE_ASM,
    )
    .unwrap();
    let mut left_asm = String::from("GENE Many\n");
    let mut right_asm = String::from("GENE Many\n");
    for index in 0..8 {
        left_asm.push_str(&format!("    LOAD R0, #{index}\n"));
        right_asm.push_str(&format!("    LOAD R0, #{}\n", index + 10));
    }
    left_asm.push_str("    HALT\nEND\n");
    right_asm.push_str("    HALT\nEND\n");
    let left_id = lineage_intern(&mut sim, &left_asm);
    let right_id = lineage_intern(&mut sim, &right_asm);
    let left = lineage_ref(&sim, left_id);
    let right = lineage_ref(&sim, right_id);
    let mut harness = Harness::from_sim(sim);
    let context = Some(LineageCompareContextV1 {
        cell_id: 7,
        parent_cell_id: Some(3),
    });
    let first = match harness.complete(|snap| {
        SimV2QueryPayloadV1::CompareGenomes(Box::new(CompareLineageGenomesQueryV1 {
            snapshot: snap,
            left: left.clone(),
            right: right.clone(),
            context: context.clone(),
            page: PageRequestV1 {
                limit: 3,
                cursor: None,
            },
        }))
    }) {
        SimV2QueryResultV1::GenomeComparison(view) => *view,
        other => panic!("expected comparison, got {other:?}"),
    };
    assert_eq!(first.total_instruction_diffs, 8);
    let cursor = first.next_cursor.clone().expect("next cursor");
    let second = match harness.complete(|snap| {
        SimV2QueryPayloadV1::CompareGenomes(Box::new(CompareLineageGenomesQueryV1 {
            snapshot: snap,
            left: left.clone(),
            right: right.clone(),
            context: context.clone(),
            page: PageRequestV1 {
                limit: 3,
                cursor: Some(cursor.clone()),
            },
        }))
    }) {
        SimV2QueryResultV1::GenomeComparison(view) => *view,
        other => panic!("expected comparison, got {other:?}"),
    };
    assert_eq!(second.left, left);
    assert_eq!(second.right, right);
    assert_eq!(second.instructions.len(), 3);
    assert!(second.instructions[0].pc >= 3);
    assert_eq!(second.total_instruction_diffs, 8);

    let wrong_context = harness.build_request(SimV2QueryPayloadV1::CompareGenomes(Box::new(
        CompareLineageGenomesQueryV1 {
            snapshot: harness.snapshot(),
            left: left.clone(),
            right: right.clone(),
            context: Some(LineageCompareContextV1 {
                cell_id: 8,
                parent_cell_id: Some(3),
            }),
            page: PageRequestV1 {
                limit: 3,
                cursor: Some(cursor.clone()),
            },
        },
    )));
    expect_rejected(
        harness.send_request(wrong_context),
        SimErrorCode::InvalidPayload,
    );
    let swapped = harness.build_request(SimV2QueryPayloadV1::CompareGenomes(Box::new(
        CompareLineageGenomesQueryV1 {
            snapshot: harness.snapshot(),
            left: right.clone(),
            right: left.clone(),
            context: context.clone(),
            page: PageRequestV1 {
                limit: 3,
                cursor: Some(cursor.clone()),
            },
        },
    )));
    expect_rejected(harness.send_request(swapped), SimErrorCode::InvalidPayload);
    let old_snapshot = harness.snapshot();
    harness.step(1);
    let stale = harness.build_request(SimV2QueryPayloadV1::CompareGenomes(Box::new(
        CompareLineageGenomesQueryV1 {
            snapshot: old_snapshot,
            left: left.clone(),
            right: right.clone(),
            context,
            page: PageRequestV1 {
                limit: 3,
                cursor: Some(cursor),
            },
        },
    )));
    expect_rejected(harness.send_request(stale), SimErrorCode::StaleSnapshot);
}

#[test]
fn lineage_injection_and_real_program_replacement_do_not_create_births() {
    use vitagene_protocol::dto::GenomeV1;
    use vitagene_protocol::sim_v2::{
        InjectGenomeProposalV1, InterventionKindV1, ReplaceGenomeResetVmProposalV1,
        SelectionOriginV1, SpawnPlacementV1,
    };
    let mut sim = Simulation::from_asm(lineage_ready_config(1), LINEAGE_IDLE_ASM).unwrap();
    let founder = sim.cells().iter().next().unwrap().id;
    let injected_genome = assemble("GENE Injected\n    HALT\nEND\n").unwrap();
    let injected_bytes = injected_genome.encode().unwrap();
    let result = sim
        .apply_intervention(&InterventionKindV1::InjectGenome(InjectGenomeProposalV1 {
            genome: GenomeV1::new(
                u32::from(vitagene_genome::ISA_VERSION),
                injected_bytes.clone(),
            ),
            placement: SpawnPlacementV1 {
                x_q16_16: 5 * 65_536,
                y_q16_16: 6 * 65_536,
                orientation_q16_16: 0,
            },
            initial_matter_raw: 4_096,
            initial_energy_raw: 65_536,
            selection_origin: SelectionOriginV1::UserDirected,
        }))
        .expect("inject");
    let injected_cell = match result.outcome {
        crate::intervention::AppliedInterventionOutcome::InjectedGenome { cell_id, .. } => cell_id,
        other => panic!("unexpected injection outcome: {other:?}"),
    };
    assert_ne!(injected_cell, founder.raw());
    let mut harness = Harness::from_sim(sim);
    let injected_map = lineage_map(&mut harness, injected_cell, 32);
    assert_eq!(injected_map.passport.origin, LineageOriginKindV1::Injection);
    assert!(injected_map.passport.origin_confirmed);
    assert_eq!(injected_map.passport.birth_depth, Some(0));
    assert_eq!(injected_map.passport.parent_cell_id, None);
    assert!(
        injected_map
            .focus_events
            .iter()
            .any(|event| event.kind == LineageEventKindV1::Injection)
    );
    let founder_map = lineage_map(&mut harness, founder.raw(), 32);
    assert_eq!(founder_map.passport.origin, LineageOriginKindV1::Founder);
    let (relationship, reply) = lineage_relationship(&mut harness, founder.raw(), injected_cell);
    expect_completed(reply);
    assert_eq!(relationship.kind, LineageRelationshipKindV1::Unrelated);

    // Real ReplaceGenomeResetVm keeps birth timestamp/depth and logs a
    // ProgramReplacement event.
    let mut replace_sim = Simulation::from_asm(lineage_ready_config(1), LINEAGE_IDLE_ASM).unwrap();
    let original = replace_sim.cells().iter().next().unwrap().id;
    let original_birth = replace_sim.career(original).unwrap().birth_tick;
    let original_depth = replace_sim.career(original).unwrap().birth_depth;
    let original_genome_ref = lineage_ref(
        &replace_sim,
        replace_sim.cells().get(original).unwrap().genome,
    );
    let replacement = assemble("GENE Replaced\n    LOAD R0, #3\n    HALT\nEND\n").unwrap();
    replace_sim
        .apply_intervention(&InterventionKindV1::ReplaceGenomeResetVm(
            ReplaceGenomeResetVmProposalV1 {
                cell_id: original.raw(),
                expected_current_genome: original_genome_ref,
                replacement_genome: GenomeV1::new(
                    u32::from(vitagene_genome::ISA_VERSION),
                    replacement.encode().unwrap(),
                ),
                selection_origin: SelectionOriginV1::UserDirected,
            },
        ))
        .expect("replace");
    let mut replace_harness = Harness::from_sim(replace_sim);
    let map = lineage_map(&mut replace_harness, original.raw(), 32);
    assert_eq!(map.passport.birth_tick, Some(original_birth));
    assert_eq!(map.passport.birth_depth, Some(original_depth));
    assert_eq!(map.passport.origin, LineageOriginKindV1::Founder);
    assert!(
        map.focus_events
            .iter()
            .any(|event| event.kind == LineageEventKindV1::ProgramReplacement)
    );
    assert!(
        map.focus_events
            .iter()
            .all(|event| event.kind != LineageEventKindV1::Birth)
    );
}

#[test]
fn lineage_journal_program_change_reports_instruction_only_same_promoter() {
    let left_asm =
        "GENE Breathe PRIORITY 20 WHEN LIGHT < 0.1 OR ENERGY >= 2400\n    CONVERT R0, 1, 0\nEND\n";
    let right_asm =
        "GENE Breathe PRIORITY 20 WHEN LIGHT < 0.1 OR ENERGY >= 2400\n    CMP R15, R6\nEND\n";
    let mut sim = Simulation::from_asm(lineage_ready_config(1), left_asm).unwrap();
    let founder = sim.cells().iter().next().unwrap().id;
    let founder_genome = sim.cells().get(founder).unwrap().genome;
    let child = lineage_force_divide(&mut sim, founder);
    let mutated = lineage_override_birth_genome(
        &mut sim,
        child,
        founder,
        founder_genome,
        right_asm,
        LineageMutationKind::Substitution,
    );
    let parent_ref = lineage_ref(&sim, founder_genome);
    let child_ref = lineage_ref(&sim, mutated);
    let mut harness = Harness::from_sim(sim);
    let journal = lineage_journal(&mut harness, child.raw(), 64);
    let mutation = journal
        .events
        .iter()
        .find(|event| {
            event.kind == LineageEventKindV1::Mutation
                && event.genome_before.as_ref() == Some(&parent_ref)
                && event.genome_after.as_ref() == Some(&child_ref)
        })
        .expect("confirmed mutation event");
    let change = mutation.change.as_ref().expect("program change");
    assert_eq!(change.kind, LineageProgramChangeKindV1::InstructionChanged);
    assert_eq!(change.instruction_changes, 1);
    assert_eq!(change.promoter_changes, 0);
    assert_eq!(change.energy_threshold_before_q16_16, None);
    assert_eq!(change.energy_threshold_after_q16_16, None);
}

#[test]
fn lineage_compare_context_provenance_is_confirmed_only_from_index() {
    let mut sim = Simulation::from_asm(lineage_ready_config(1), LINEAGE_IDLE_ASM).unwrap();
    let founder = sim.cells().iter().next().unwrap().id;
    let founder_genome = sim.cells().get(founder).unwrap().genome;
    let child = lineage_force_divide(&mut sim, founder);
    let mutated = lineage_override_birth_genome(
        &mut sim,
        child,
        founder,
        founder_genome,
        "GENE Changed\n    LOAD R0, #11\n    HALT\nEND\n",
        LineageMutationKind::Regulatory,
    );
    let parent_ref = lineage_ref(&sim, founder_genome);
    let child_ref = lineage_ref(&sim, mutated);
    let mut harness = Harness::from_sim(sim);
    let confirmed = match harness.complete(|snap| {
        SimV2QueryPayloadV1::CompareGenomes(Box::new(CompareLineageGenomesQueryV1 {
            snapshot: snap,
            left: parent_ref.clone(),
            right: child_ref.clone(),
            context: Some(LineageCompareContextV1 {
                cell_id: child.raw(),
                parent_cell_id: Some(founder.raw()),
            }),
            page: PageRequestV1 {
                limit: 64,
                cursor: None,
            },
        }))
    }) {
        SimV2QueryResultV1::GenomeComparison(view) => *view,
        other => panic!("expected comparison, got {other:?}"),
    };
    assert!(confirmed.provenance.confirmed);
    assert!(confirmed.provenance.event_id.is_some());
    assert_eq!(
        confirmed.provenance.event_kind,
        Some(LineageEventKindV1::Mutation)
    );
    assert_eq!(
        confirmed.alignment,
        LineageAlignmentBasisV1::AssumedByPosition
    );
    assert_eq!(confirmed.summary.genes_modified, 1);
    let swapped = match harness.complete(|snap| {
        SimV2QueryPayloadV1::CompareGenomes(Box::new(CompareLineageGenomesQueryV1 {
            snapshot: snap,
            left: child_ref,
            right: parent_ref,
            context: Some(LineageCompareContextV1 {
                cell_id: child.raw(),
                parent_cell_id: Some(founder.raw()),
            }),
            page: PageRequestV1 {
                limit: 64,
                cursor: None,
            },
        }))
    }) {
        SimV2QueryResultV1::GenomeComparison(view) => *view,
        other => panic!("expected comparison, got {other:?}"),
    };
    assert!(
        !swapped.provenance.confirmed,
        "swapped sides are not the birth event"
    );
    assert_eq!(swapped.provenance.event_id, None);
}

#[test]
fn lineage_map_expand_loads_selected_node_children_and_relations() {
    let mut sim = Simulation::from_asm(lineage_ready_config(1), LINEAGE_IDLE_ASM).unwrap();
    let founder = sim.cells().iter().next().unwrap().id;
    let branch = lineage_force_divide(&mut sim, founder);
    let grandchild = lineage_force_divide(&mut sim, branch);
    let mut harness = Harness::from_sim(sim);
    let initial = match harness.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageMap(Box::new(GetLineageMapQueryV1 {
            snapshot: snap,
            cell_id: founder.raw(),
            expand_cell_id: None,
            max_depth: 1,
            page: PageRequestV1 {
                limit: 64,
                cursor: None,
            },
        }))
    }) {
        SimV2QueryResultV1::LineageMap(view) => *view,
        other => panic!("expected map, got {other:?}"),
    };
    assert_eq!(initial.nodes.len(), 2);
    assert!(
        initial
            .completeness
            .notices
            .iter()
            .any(|notice| notice.reason == LineageUnavailableReasonV1::WorkLimitReached)
    );
    assert!(
        !initial
            .passport
            .gaps
            .contains(&LineageUnavailableReasonV1::WorkLimitReached)
    );
    let view = match harness.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageMap(Box::new(GetLineageMapQueryV1 {
            snapshot: snap,
            cell_id: founder.raw(),
            expand_cell_id: Some(branch.raw()),
            max_depth: 1,
            page: PageRequestV1 {
                limit: 64,
                cursor: None,
            },
        }))
    }) {
        SimV2QueryResultV1::LineageMap(view) => *view,
        other => panic!("expected map, got {other:?}"),
    };
    assert_eq!(view.focus_cell_id, founder.raw());
    assert_eq!(view.expanded_cell_id, branch.raw());
    assert!(
        view.nodes
            .iter()
            .any(|node| node.cell_id == grandchild.raw())
    );
    assert!(
        view.relations
            .iter()
            .any(|relation| relation.from_cell_id == Some(branch.raw())
                && relation.to_cell_id == grandchild.raw())
    );
    assert!(
        !view
            .completeness
            .notices
            .iter()
            .any(|notice| notice.reason == LineageUnavailableReasonV1::WorkLimitReached)
    );
    assert!(
        !view
            .passport
            .gaps
            .contains(&LineageUnavailableReasonV1::WorkLimitReached)
    );
    let missing = harness.build_request(SimV2QueryPayloadV1::GetLineageMap(Box::new(
        GetLineageMapQueryV1 {
            snapshot: harness.snapshot(),
            cell_id: founder.raw(),
            expand_cell_id: Some(9999),
            max_depth: 1,
            page: PageRequestV1 {
                limit: 64,
                cursor: None,
            },
        },
    )));
    expect_rejected(harness.send_request(missing), SimErrorCode::NotFound);
}

#[test]
fn lineage_archive_eviction_and_short_life_are_honest() {
    let mut sim = Simulation::from_asm(lineage_ready_config(1), LINEAGE_IDLE_ASM).unwrap();
    let founder = sim.cells().iter().next().unwrap().id;
    let short = sim
        .spawn_cell_at(
            sim.cells().get(founder).unwrap().genome,
            Vec2::new(Fx::from_int(3), Fx::from_int(3)),
        )
        .unwrap();
    let child = lineage_force_divide(&mut sim, founder);
    sim.set_career_retention(0).unwrap();
    sim.kill_cell(short, DeathCause::UserCommand).unwrap();
    sim.kill_cell(founder, DeathCause::UserCommand).unwrap();
    sim.step().unwrap();
    // With capacity zero, the dead founder career is evicted while the child
    // remains alive and still carries the parent id from its own biography.
    assert_eq!(sim.career(founder), None);
    assert!(sim.careers_evicted() >= 1);
    let mut harness = Harness::from_sim(sim);
    let map = lineage_map(&mut harness, child.raw(), 64);
    assert_eq!(map.passport.origin, LineageOriginKindV1::Unknown);
    assert!(!map.passport.origin_confirmed);
    assert_eq!(map.passport.parent_cell_id, Some(founder.raw()));
    assert!(
        map.passport
            .gaps
            .contains(&LineageUnavailableReasonV1::MissingParentRecord)
    );
    assert!(
        map.passport
            .gaps
            .contains(&LineageUnavailableReasonV1::ArchiveEvicted)
    );
    assert!(!map.completeness.complete);
    assert!(
        map.completeness
            .notices
            .iter()
            .any(|n| n.reason == LineageUnavailableReasonV1::ArchiveEvicted)
    );
    assert_eq!(
        map.completeness.reliable_from_tick, None,
        "evicted archive has no known honest reliability boundary"
    );
    assert!(
        map.relations.is_empty(),
        "missing parent record must not invent a birth edge"
    );
    assert!(
        map.nodes
            .iter()
            .all(|node| node.cell_id != founder.raw() || !node.details_available)
    );
    assert!(!map.family.complete);
    // Missing focus is a typed NotFound error, not an empty invented family.
    let missing_request = harness.build_request(SimV2QueryPayloadV1::GetLineageMap(Box::new(
        lineage_map_query(harness.snapshot(), 99_999, 64),
    )));
    expect_rejected(
        harness.send_request(missing_request),
        SimErrorCode::NotFound,
    );
    let journal_missing = harness.build_request(SimV2QueryPayloadV1::GetLineageJournal(Box::new(
        GetLineageJournalQueryV1 {
            snapshot: harness.snapshot(),
            focus_cell_id: 99_999,
            page: PageRequestV1 {
                limit: 64,
                cursor: None,
            },
        },
    )));
    expect_rejected(
        harness.send_request(journal_missing),
        SimErrorCode::NotFound,
    );

    // A cell that lived and died entirely before host observation has no
    // invented zero sample.
    let mut short_sim = Simulation::from_asm(lineage_ready_config(1), LINEAGE_IDLE_ASM).unwrap();
    let founder_id = short_sim.cells().iter().next().unwrap().id;
    let genome_id = short_sim.cells().get(founder_id).unwrap().genome;
    let short_id = short_sim
        .spawn_cell_at(genome_id, Vec2::new(Fx::from_int(3), Fx::from_int(3)))
        .unwrap();
    short_sim
        .kill_cell(short_id, DeathCause::UserCommand)
        .unwrap();
    let mut short_harness = Harness::from_sim(short_sim);
    let short_map = lineage_map(&mut short_harness, short_id.raw(), 32);
    assert!(short_map.energy.samples.is_empty());
    assert!(short_map.energy.observed_from_tick.is_none());
    assert!(short_map.passport.energy_q16_16.is_none());
    assert!(short_map.energy.gaps.iter().any(|gap| matches!(
        gap,
        LineageUnavailableReasonV1::NoEnergySeries
            | LineageUnavailableReasonV1::MissingEnergyHistory
    )));
}

#[test]
fn lineage_restore_new_and_old_snapshots_continue_without_mixing() {
    let mut sim = Simulation::from_asm(lineage_ready_config(1), LINEAGE_IDLE_ASM).unwrap();
    let founder = sim.cells().iter().next().unwrap().id;
    let child = lineage_force_divide(&mut sim, founder);
    sim.step().unwrap();
    let saved_career = sim.career_snapshot();
    let restored_snapshot = sim.to_snapshot_v2(crate::host::HOST_WORLD_ID).unwrap();
    let restored = Simulation::from_snapshot_v2(&restored_snapshot).unwrap();
    assert_eq!(restored.career_snapshot(), saved_career);
    let restored_tick = restored.tick().get();
    let mut harness = Harness::from_sim(restored);
    let map = lineage_map(&mut harness, child.raw(), 64);
    assert_eq!(
        map.passport.birth_tick,
        sim.career(child).map(|r| r.birth_tick)
    );
    assert_eq!(map.passport.parent_cell_id, Some(founder.raw()));
    assert_eq!(map.passport.origin, LineageOriginKindV1::Division);
    assert!(map.passport.origin_confirmed);
    assert_eq!(
        map.passport.counters,
        sim.career(child).unwrap().counts,
        "saved biography counters continue exactly"
    );
    assert_eq!(map.energy.samples.len(), 1);
    assert_eq!(map.energy.samples[0].segment, 0);
    assert_eq!(map.energy.observed_from_tick, Some(restored_tick));
    assert!(
        map.energy
            .gaps
            .contains(&LineageUnavailableReasonV1::ObservationStartedLater)
    );
    assert!(
        map.completeness
            .notices
            .iter()
            .any(|n| n.reason == LineageUnavailableReasonV1::ObservationStartedLater)
    );
    // New lifecycle events continue after restore with a real measurement interval.
    harness.step(60);
    let continued = lineage_map(&mut harness, child.raw(), 64);
    assert!(continued.energy.samples.len() >= 2);
    assert!(
        continued
            .energy
            .samples
            .windows(2)
            .all(|w| w[0].segment <= w[1].segment)
    );

    // Old snapshot without the career extension: rebuilt live careers start
    // later and unknown parentage is never promoted to Founder.
    let mut old_sim = Simulation::from_asm(lineage_ready_config(1), LINEAGE_IDLE_ASM).unwrap();
    let old_founder = old_sim.cells().iter().next().unwrap().id;
    let old_child = lineage_force_divide(&mut old_sim, old_founder);
    old_sim.step().unwrap();
    let old_tick = old_sim.tick().get();
    let mut old_snapshot = old_sim.to_snapshot_v2(crate::host::HOST_WORLD_ID).unwrap();
    old_snapshot.scheduler.careers = None;
    let old_restored = Simulation::from_snapshot_v2(&old_snapshot).unwrap();
    assert!(old_restored.career(old_child).unwrap().partial());
    let mut old_harness = Harness::from_sim(old_restored);
    let old_map = lineage_map(&mut old_harness, old_child.raw(), 64);
    assert_eq!(old_map.passport.origin, LineageOriginKindV1::Unknown);
    assert!(!old_map.passport.origin_confirmed);
    assert_ne!(old_map.passport.origin, LineageOriginKindV1::Founder);
    assert!(
        old_map
            .passport
            .gaps
            .contains(&LineageUnavailableReasonV1::ObservationStartedLater)
    );
    assert!(
        old_map
            .completeness
            .reliable_from_tick
            .is_some_and(|tick| tick >= old_tick)
    );
    assert!(!old_map.completeness.complete);
    let old_journal = lineage_journal(&mut old_harness, old_child.raw(), 64);
    assert!(!old_journal.completeness.complete);
}

#[test]
fn lineage_hgt_in_life_no_birth_and_donor_cell_resolution() {
    // Real HGT action path: STEAL performs EXCHANGE + INTEGRATE on the donor.
    let setup = build_populated_world(populated_config());
    let steal_cell = setup.steal_cell;
    let donor_cell = setup.donor_cell;
    let mut harness = Harness::from_sim(setup.sim);
    harness.step(60);
    let map = lineage_map(&mut harness, steal_cell.raw(), 128);
    assert_eq!(map.passport.origin, LineageOriginKindV1::Founder);
    assert_eq!(map.passport.birth_tick, Some(0));
    assert_eq!(map.passport.birth_depth, Some(0));
    assert_eq!(map.passport.parent_cell_id, None);
    let transfer_event = map
        .focus_events
        .iter()
        .find(|event| event.kind == LineageEventKindV1::HorizontalTransfer)
        .expect("HGT event on focus");
    assert_eq!(transfer_event.cell_id, steal_cell.raw());
    assert_eq!(transfer_event.related_cell_id, Some(donor_cell.raw()));
    assert!(transfer_event.genome_before.is_some());
    assert!(transfer_event.genome_after.is_some());
    assert_ne!(transfer_event.genome_before, transfer_event.genome_after);
    assert!(transfer_event.change.is_some());
    let transfer_relation = map
        .relations
        .iter()
        .find(|relation| relation.kind == LineageRelationKindV1::HorizontalTransfer)
        .expect("HGT relation");
    assert_eq!(transfer_relation.from_cell_id, Some(donor_cell.raw()));
    assert_eq!(transfer_relation.to_cell_id, steal_cell.raw());
    assert_eq!(transfer_relation.tick, Some(transfer_event.tick));
    assert!(
        map.nodes
            .iter()
            .all(|node| node.cell_id != steal_cell.raw() || node.birth_depth == Some(0))
    );
}

#[test]
fn lineage_crossover_keeps_birth_and_separate_source_and_aba_replacement() {
    let mut sim = Simulation::from_asm(lineage_ready_config(1), LINEAGE_IDLE_ASM).unwrap();
    let founder = sim.cells().iter().next().unwrap().id;
    let founder_genome = sim.cells().get(founder).unwrap().genome;
    let donor_genome = lineage_intern(&mut sim, "GENE Donor\n    HALT\nEND\n");
    sim.spawn_cell_at(donor_genome, Vec2::new(Fx::from_int(4), Fx::from_int(4)))
        .unwrap();
    let child = lineage_force_divide(&mut sim, founder);
    let child_genome_asm = "GENE Mix\n    LOAD R0, #7\n    HALT\nEND\n";
    let child_genome = lineage_intern(&mut sim, child_genome_asm);
    let child_birth_tick = sim.career(child).unwrap().birth_tick;
    let lineage_id = sim.career(child).unwrap().lineage_id;
    let digest = sim.genomes.get_digest(child_genome);
    sim.lineage
        .add_mutation(
            child_genome,
            &[founder_genome, donor_genome],
            LineageMutationKind::Crossover,
            Tick(child_birth_tick),
            child,
            vitagene_lineage::LineageId(lineage_id),
            digest,
        )
        .unwrap();
    sim.cells.get_mut(child).unwrap().genome = child_genome;
    sim.observe_genome(child, child_genome);

    // A -> B -> A on one living cell: two replacement events, no new births
    // and unchanged birth depth.
    let founder_ref = lineage_ref(&sim, founder_genome);
    let alt_asm = "GENE Alt\n    LOAD R0, #9\n    HALT\nEND\n";
    let alt_genome = lineage_intern(&mut sim, alt_asm);
    let alt_ref = lineage_ref(&sim, alt_genome);
    let tick_ab = sim.tick.get() + 1;
    let lineage_id_founder = sim.career(founder).unwrap().lineage_id;
    let digest_alt = sim.genomes.get_digest(alt_genome);
    sim.lineage
        .add_user_injection(
            alt_genome,
            Tick(tick_ab),
            founder,
            vitagene_lineage::LineageId(lineage_id_founder),
            digest_alt,
        )
        .unwrap();
    sim.cells.get_mut(founder).unwrap().genome = alt_genome;
    sim.observe_genome(founder, alt_genome);
    let tick_ba = tick_ab + 1;
    let digest_original = sim.genomes.get_digest(founder_genome);
    sim.lineage
        .add_user_injection(
            founder_genome,
            Tick(tick_ba),
            founder,
            vitagene_lineage::LineageId(lineage_id_founder),
            digest_original,
        )
        .unwrap();
    sim.cells.get_mut(founder).unwrap().genome = founder_genome;
    sim.observe_genome(founder, founder_genome);

    let mut harness = Harness::from_sim(sim);
    let crossover_map = lineage_map(&mut harness, child.raw(), 64);
    assert_eq!(crossover_map.passport.origin, LineageOriginKindV1::Division);
    assert_eq!(crossover_map.passport.birth_depth, Some(1));
    let kinds: Vec<_> = crossover_map.relations.iter().map(|r| r.kind).collect();
    assert_eq!(
        kinds,
        vec![
            LineageRelationKindV1::Birth,
            LineageRelationKindV1::CrossoverSource
        ]
    );
    assert!(
        crossover_map
            .focus_events
            .iter()
            .any(|e| e.kind == LineageEventKindV1::Crossover)
    );
    let aba_map = lineage_map(&mut harness, founder.raw(), 64);
    assert_eq!(aba_map.passport.birth_tick, Some(0));
    assert_eq!(aba_map.passport.birth_depth, Some(0));
    assert_eq!(aba_map.passport.origin, LineageOriginKindV1::Founder);
    assert_eq!(aba_map.passport.genome, Some(founder_ref.clone()));
    assert_eq!(aba_map.passport.birth_genome, Some(founder_ref.clone()));
    let replacements: Vec<_> = aba_map
        .focus_events
        .iter()
        .filter(|event| event.kind == LineageEventKindV1::ProgramReplacement)
        .collect();
    assert_eq!(replacements.len(), 2);
    // The first replacement changes founder -> alt and the second alt -> founder.
    assert_eq!(replacements[0].tick, tick_ab);
    assert_eq!(replacements[0].genome_after, Some(alt_ref.clone()));
    assert_eq!(replacements[1].genome_before, Some(alt_ref));
    assert_eq!(replacements[1].genome_after, Some(founder_ref.clone()));
    assert!(
        aba_map
            .focus_events
            .iter()
            .all(|e| e.kind != LineageEventKindV1::Birth)
    );
}

#[test]
fn lineage_map_journal_pagination_cursors_and_scope_errors() {
    let mut sim = Simulation::from_asm(lineage_ready_config(1), LINEAGE_IDLE_ASM).unwrap();
    let founder = sim.cells().iter().next().unwrap().id;
    let mut ids = vec![founder];
    for _ in 0..3 {
        let child = lineage_force_divide(&mut sim, founder);
        ids.push(child);
    }
    let mut harness = Harness::from_sim(sim);
    let full_map = lineage_map(&mut harness, founder.raw(), 128);
    assert!(full_map.nodes.len() > 3);
    // Anchors are returned on the first page only; every page carries only
    // new nodes, so a multi-page read never repeats or loses a cell.
    let mut seen_nodes = BTreeSet::new();
    let mut cursor = None;
    let mut pages = 0;
    loop {
        pages += 1;
        assert!(pages < 20);
        let query = GetLineageMapQueryV1 {
            snapshot: harness.snapshot(),
            cell_id: founder.raw(),
            expand_cell_id: None,
            max_depth: 4,
            page: PageRequestV1 { limit: 3, cursor },
        };
        let reply = harness.send(SimV2QueryPayloadV1::GetLineageMap(Box::new(query)));
        let view = match expect_completed(reply) {
            SimV2QueryResultV1::LineageMap(view) => *view,
            other => panic!("expected map, got {other:?}"),
        };
        if pages == 1 {
            assert!(view.nodes.iter().any(|n| n.cell_id == founder.raw()));
        } else {
            assert!(view.nodes.iter().all(|n| n.cell_id != founder.raw()));
        }
        for node in &view.nodes {
            assert!(
                seen_nodes.insert(node.cell_id),
                "duplicate map node {}",
                node.cell_id
            );
        }
        cursor = view.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen_nodes.len(), full_map.nodes.len());

    // Map cursor binds focus, depth, page limit and snapshot.
    let map_first = match harness.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageMap(Box::new(GetLineageMapQueryV1 {
            snapshot: snap,
            cell_id: founder.raw(),
            expand_cell_id: None,
            max_depth: 4,
            page: PageRequestV1 {
                limit: 3,
                cursor: None,
            },
        }))
    }) {
        SimV2QueryResultV1::LineageMap(view) => *view,
        other => panic!("expected map, got {other:?}"),
    };
    let map_cursor = map_first.next_cursor.expect("map cursor");
    let wrong_depth = GetLineageMapQueryV1 {
        snapshot: harness.snapshot(),
        cell_id: founder.raw(),
        expand_cell_id: None,
        max_depth: 2,
        page: PageRequestV1 {
            limit: 3,
            cursor: Some(map_cursor.clone()),
        },
    };
    expect_rejected(
        harness.send(SimV2QueryPayloadV1::GetLineageMap(Box::new(wrong_depth))),
        SimErrorCode::InvalidPayload,
    );
    let old_map_snapshot = harness.snapshot();
    harness.step(1);
    let stale_map = GetLineageMapQueryV1 {
        snapshot: old_map_snapshot.clone(),
        cell_id: founder.raw(),
        expand_cell_id: None,
        max_depth: 4,
        page: PageRequestV1 {
            limit: 3,
            cursor: Some(map_cursor.clone()),
        },
    };
    expect_rejected(
        harness.send(SimV2QueryPayloadV1::GetLineageMap(Box::new(stale_map))),
        SimErrorCode::StaleSnapshot,
    );
    // Latest/visual-follow reads never advance lineage queries across ticks.
    let latest_request = harness.build_request(SimV2QueryPayloadV1::GetLineageMap(Box::new(
        GetLineageMapQueryV1 {
            snapshot: old_map_snapshot,
            cell_id: founder.raw(),
            expand_cell_id: None,
            max_depth: 4,
            page: PageRequestV1 {
                limit: 3,
                cursor: None,
            },
        },
    )));
    let latest_reply = harness
        .host
        .request_v2_query_latest(latest_request)
        .expect("reply");
    expect_rejected(latest_reply, SimErrorCode::StaleSnapshot);
    // Reset Harness revision/tick after the step for the remaining queries:
    let snapshot = harness.snapshot();
    let _ = snapshot;

    // Journal pagination: events never repeat or disappear across pages.
    let full_journal = lineage_journal(&mut harness, founder.raw(), 1024);
    assert!(full_journal.events.len() > 2);
    let mut seen_events = Vec::new();
    let mut journal_cursor = None;
    loop {
        let query = GetLineageJournalQueryV1 {
            snapshot: harness.snapshot(),
            focus_cell_id: founder.raw(),
            page: PageRequestV1 {
                limit: 2,
                cursor: journal_cursor.clone(),
            },
        };
        let reply = harness.send(SimV2QueryPayloadV1::GetLineageJournal(Box::new(query)));
        let view = match expect_completed(reply) {
            SimV2QueryResultV1::LineageJournal(view) => *view,
            other => panic!("expected journal, got {other:?}"),
        };
        for event in &view.events {
            seen_events.push(event.event_id);
        }
        journal_cursor = view.next_cursor.clone();
        if journal_cursor.is_none() {
            break;
        }
        // Tampering the cursor parameters or limit is rejected.
        if seen_events.len() == 2 {
            let wrong_limit = GetLineageJournalQueryV1 {
                snapshot: harness.snapshot(),
                focus_cell_id: founder.raw(),
                page: PageRequestV1 {
                    limit: 3,
                    cursor: journal_cursor.clone(),
                },
            };
            expect_rejected(
                harness.send(SimV2QueryPayloadV1::GetLineageJournal(Box::new(
                    wrong_limit,
                ))),
                SimErrorCode::InvalidPayload,
            );
            let wrong_focus = GetLineageJournalQueryV1 {
                snapshot: harness.snapshot(),
                focus_cell_id: ids[1].raw(),
                page: PageRequestV1 {
                    limit: 2,
                    cursor: journal_cursor.clone(),
                },
            };
            expect_rejected(
                harness.send(SimV2QueryPayloadV1::GetLineageJournal(Box::new(
                    wrong_focus,
                ))),
                SimErrorCode::InvalidPayload,
            );
        }
    }
    assert_eq!(
        seen_events,
        full_journal
            .events
            .iter()
            .map(|e| e.event_id)
            .collect::<Vec<_>>()
    );

    // Wrong branch/epoch and stale snapshot cursors are typed rejections.
    let first_page = {
        let query = GetLineageJournalQueryV1 {
            snapshot: harness.snapshot(),
            focus_cell_id: founder.raw(),
            page: PageRequestV1 {
                limit: 2,
                cursor: None,
            },
        };
        match expect_completed(
            harness.send(SimV2QueryPayloadV1::GetLineageJournal(Box::new(query))),
        ) {
            SimV2QueryResultV1::LineageJournal(view) => *view,
            other => panic!("expected journal, got {other:?}"),
        }
    };
    let cursor = first_page.next_cursor.expect("journal cursor");
    let old_snapshot = harness.snapshot();
    harness.step(1);
    let stale = GetLineageJournalQueryV1 {
        snapshot: old_snapshot,
        focus_cell_id: founder.raw(),
        page: PageRequestV1 {
            limit: 2,
            cursor: Some(cursor.clone()),
        },
    };
    expect_rejected(
        harness.send(SimV2QueryPayloadV1::GetLineageJournal(Box::new(stale))),
        SimErrorCode::StaleSnapshot,
    );
    let foreign_branch = BranchId::from_bytes(*b"another-branch01");
    let mut foreign_snapshot = harness.snapshot();
    foreign_snapshot.branch_id = foreign_branch;
    let wrong_branch_request = harness.build_request(SimV2QueryPayloadV1::GetLineageJournal(
        Box::new(GetLineageJournalQueryV1 {
            snapshot: foreign_snapshot,
            focus_cell_id: founder.raw(),
            page: PageRequestV1 {
                limit: 2,
                cursor: Some(cursor),
            },
        }),
    ));
    let mut wrong_branch_request = wrong_branch_request;
    wrong_branch_request.branch_id = foreign_branch;
    expect_rejected(
        harness.send_request(wrong_branch_request),
        SimErrorCode::StaleEpoch,
    );
}

#[test]
fn lineage_head_resolves_current_snapshot_and_keeps_strict_reads() {
    let mut sim = Simulation::from_asm(lineage_ready_config(1), LINEAGE_IDLE_ASM).unwrap();
    let founder = sim.cells().iter().next().unwrap().id;
    let child = lineage_force_divide(&mut sim, founder);
    let _grandchild = lineage_force_divide(&mut sim, child);
    let mut harness = Harness::from_sim(sim);
    let old = harness.snapshot();
    let first = match harness.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageMap(Box::new(GetLineageMapQueryV1 {
            snapshot: snap,
            cell_id: founder.raw(),
            expand_cell_id: None,
            max_depth: 4,
            page: PageRequestV1 {
                limit: 2,
                cursor: None,
            },
        }))
    }) {
        SimV2QueryResultV1::LineageMap(view) => *view,
        other => panic!("expected map, got {other:?}"),
    };
    let old_cursor = first.next_cursor.clone().expect("map cursor");
    harness.step(1);
    let current = harness.snapshot();
    assert!(current.tick > old.tick && current.revision > old.revision);
    let hash = harness.host.state_hash().expect("hash");
    let summary = harness.v1_summary();
    assert_eq!(summary.state, SimState::Paused);

    // Head accepts the stale frame tick/revision and resolves the current
    // committed snapshot, replying with the current envelope revision.
    let mut stale_head = harness.build_request(SimV2QueryPayloadV1::GetLineageHead(Box::new(
        GetLineageHeadQueryV1 {
            snapshot: old.clone(),
        },
    )));
    stale_head.revision = old.revision;
    let reply = harness.send_request(stale_head.clone());
    assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
    assert_eq!(reply.revision, current.revision);
    assert_eq!(reply.world_epoch, current.world_epoch);
    assert_eq!(reply.branch_id, current.branch_id);
    let head = match expect_completed(reply) {
        SimV2QueryResultV1::LineageHead(view) => *view,
        other => panic!("expected head, got {other:?}"),
    };
    assert_eq!(head.snapshot, current);

    // The returned snapshot is a real committed snapshot usable by map reads.
    let map_reply = harness.send(SimV2QueryPayloadV1::GetLineageMap(Box::new(
        GetLineageMapQueryV1 {
            snapshot: head.snapshot.clone(),
            cell_id: founder.raw(),
            expand_cell_id: None,
            max_depth: 4,
            page: PageRequestV1 {
                limit: 64,
                cursor: None,
            },
        },
    )));
    let map = match expect_completed(map_reply) {
        SimV2QueryResultV1::LineageMap(view) => *view,
        other => panic!("expected map, got {other:?}"),
    };
    assert_eq!(map.snapshot, current);
    assert!(map.nodes.iter().any(|node| node.cell_id == founder.raw()));

    // Latest-dispatch head also resolves the current head without mutation.
    let latest_head_request = harness.build_request(SimV2QueryPayloadV1::GetLineageHead(Box::new(
        GetLineageHeadQueryV1 {
            snapshot: old.clone(),
        },
    )));
    let latest_reply = harness
        .host
        .request_v2_query_latest(latest_head_request)
        .expect("reply");
    let latest_head = match expect_completed(latest_reply) {
        SimV2QueryResultV1::LineageHead(view) => *view,
        other => panic!("expected head, got {other:?}"),
    };
    assert_eq!(latest_head.snapshot, current);

    // Strict snapshot checks remain for every other lineage query, including
    // through the latest/visual dispatch path.
    let old_map = harness.build_request(SimV2QueryPayloadV1::GetLineageMap(Box::new(
        GetLineageMapQueryV1 {
            snapshot: old.clone(),
            cell_id: founder.raw(),
            expand_cell_id: None,
            max_depth: 4,
            page: PageRequestV1 {
                limit: 64,
                cursor: None,
            },
        },
    )));
    expect_rejected(harness.send_request(old_map), SimErrorCode::StaleSnapshot);
    let latest_old_map = harness.build_request(SimV2QueryPayloadV1::GetLineageMap(Box::new(
        GetLineageMapQueryV1 {
            snapshot: old.clone(),
            cell_id: founder.raw(),
            expand_cell_id: None,
            max_depth: 4,
            page: PageRequestV1 {
                limit: 64,
                cursor: None,
            },
        },
    )));
    expect_rejected(
        harness
            .host
            .request_v2_query_latest(latest_old_map)
            .expect("reply"),
        SimErrorCode::StaleSnapshot,
    );
    let old_journal = harness.build_request(SimV2QueryPayloadV1::GetLineageJournal(Box::new(
        GetLineageJournalQueryV1 {
            snapshot: old.clone(),
            focus_cell_id: founder.raw(),
            page: PageRequestV1 {
                limit: 64,
                cursor: None,
            },
        },
    )));
    expect_rejected(
        harness.send_request(old_journal),
        SimErrorCode::StaleSnapshot,
    );
    let old_page = harness.build_request(SimV2QueryPayloadV1::GetLineageJournal(Box::new(
        GetLineageJournalQueryV1 {
            snapshot: old.clone(),
            focus_cell_id: founder.raw(),
            page: PageRequestV1 {
                limit: 2,
                cursor: Some(old_cursor.clone()),
            },
        },
    )));
    expect_rejected(harness.send_request(old_page), SimErrorCode::StaleSnapshot);
    // An old cursor cannot be spliced into the new snapshot either.
    let old_cursor_new_snapshot = harness.build_request(SimV2QueryPayloadV1::GetLineageMap(
        Box::new(GetLineageMapQueryV1 {
            snapshot: current.clone(),
            cell_id: founder.raw(),
            expand_cell_id: None,
            max_depth: 4,
            page: PageRequestV1 {
                limit: 2,
                cursor: Some(old_cursor),
            },
        }),
    ));
    expect_rejected(
        harness.send_request(old_cursor_new_snapshot),
        SimErrorCode::StaleSnapshot,
    );
    let genome = map.passport.genome.clone().expect("genome");
    let old_compare = harness.build_request(SimV2QueryPayloadV1::CompareGenomes(Box::new(
        CompareLineageGenomesQueryV1 {
            snapshot: old.clone(),
            left: genome.clone(),
            right: genome.clone(),
            context: None,
            page: PageRequestV1 {
                limit: 64,
                cursor: None,
            },
        },
    )));
    expect_rejected(
        harness.send_request(old_compare),
        SimErrorCode::StaleSnapshot,
    );
    let old_eval = harness.build_request(SimV2QueryPayloadV1::EvaluatePromoters(Box::new(
        EvaluateLineagePromotersQueryV1 {
            snapshot: old.clone(),
            targets: vec![LineagePromoterTargetV1 {
                cell_id: Some(founder.raw()),
                genome: genome.clone(),
                gene_index: 0,
            }],
            energy_q16_16: 41 * 65_536,
        },
    )));
    expect_rejected(harness.send_request(old_eval), SimErrorCode::StaleSnapshot);
    let old_relationship = harness.build_request(SimV2QueryPayloadV1::GetLineageRelationship(
        Box::new(GetLineageRelationshipQueryV1 {
            snapshot: old.clone(),
            left_cell_id: founder.raw(),
            right_cell_id: founder.raw(),
        }),
    ));
    expect_rejected(
        harness.send_request(old_relationship),
        SimErrorCode::StaleSnapshot,
    );

    // Head validation: token rejected as invalid payload; wrong world/branch/
    // epoch keep their usual typed errors.
    let mut token_snapshot = current.clone();
    token_snapshot.snapshot_token = Some(vec![1, 2, 3]);
    let token_request = harness.build_request(SimV2QueryPayloadV1::GetLineageHead(Box::new(
        GetLineageHeadQueryV1 {
            snapshot: token_snapshot,
        },
    )));
    expect_rejected(
        harness.send_request(token_request),
        SimErrorCode::InvalidPayload,
    );
    let foreign_branch = BranchId::from_bytes(*b"another-branch01");
    let mut branch_snapshot = current.clone();
    branch_snapshot.branch_id = foreign_branch;
    let mut branch_request = harness.build_request(SimV2QueryPayloadV1::GetLineageHead(Box::new(
        GetLineageHeadQueryV1 {
            snapshot: branch_snapshot,
        },
    )));
    branch_request.branch_id = foreign_branch;
    expect_rejected(
        harness.send_request(branch_request),
        SimErrorCode::StaleEpoch,
    );
    let mut epoch_snapshot = current.clone();
    epoch_snapshot.world_epoch = epoch_snapshot.world_epoch.saturating_add(1);
    let mut epoch_request = harness.build_request(SimV2QueryPayloadV1::GetLineageHead(Box::new(
        GetLineageHeadQueryV1 {
            snapshot: epoch_snapshot,
        },
    )));
    epoch_request.world_epoch = epoch_request.world_epoch.saturating_add(1);
    expect_rejected(
        harness.send_request(epoch_request),
        SimErrorCode::StaleEpoch,
    );
    let mut world_request = harness.build_request(SimV2QueryPayloadV1::GetLineageHead(Box::new(
        GetLineageHeadQueryV1 {
            snapshot: current.clone(),
        },
    )));
    world_request.world_id = WorldId::from_bytes([0xaa; 16]);
    expect_rejected(harness.send_request(world_request), SimErrorCode::NotFound);

    // A retry with the same request_id resolves the new head instead of
    // replaying the old snapshot or failing with RequestIdConflict.
    harness.step(1);
    let next = harness.snapshot();
    let hash_next = harness.host.state_hash().expect("hash");
    let retry = harness.send_request(stale_head.clone());
    let retried = match expect_completed(retry) {
        SimV2QueryResultV1::LineageHead(view) => *view,
        other => panic!("expected head, got {other:?}"),
    };
    assert_eq!(retried.snapshot, next);
    let fresh_request = harness.build_request(SimV2QueryPayloadV1::GetLineageHead(Box::new(
        GetLineageHeadQueryV1 {
            snapshot: old.clone(),
        },
    )));
    let fresh_reply = harness.send_request(fresh_request);
    let fresh = match expect_completed(fresh_reply) {
        SimV2QueryResultV1::LineageHead(view) => *view,
        other => panic!("expected head, got {other:?}"),
    };
    assert_eq!(fresh.snapshot, next);
    let mut collision = harness.build_request(SimV2QueryPayloadV1::GetLineageMap(Box::new(
        GetLineageMapQueryV1 {
            snapshot: next.clone(),
            cell_id: founder.raw(),
            expand_cell_id: None,
            max_depth: 4,
            page: PageRequestV1 {
                limit: 64,
                cursor: None,
            },
        },
    )));
    collision.request_id = stale_head.request_id;
    expect_rejected(
        harness.send_request(collision),
        SimErrorCode::RequestIdConflict,
    );

    // Head is read-only and returns the same snapshot on pause.
    let paused = harness.v1_summary();
    assert_eq!(paused.state, SimState::Paused);
    assert_eq!(paused.snapshot, next);
    let head_on_pause = match expect_completed(harness.send(SimV2QueryPayloadV1::GetLineageHead(
        Box::new(GetLineageHeadQueryV1 { snapshot: old }),
    ))) {
        SimV2QueryResultV1::LineageHead(view) => *view,
        other => panic!("expected head, got {other:?}"),
    };
    assert_eq!(head_on_pause.snapshot, next);
    assert_eq!(harness.host.state_hash().unwrap(), hash_next);
    assert_eq!(harness.tick, next.tick);
    assert_eq!(harness.revision, next.revision);
    let _ = hash;
}

#[test]
fn lineage_head_tracks_restore_and_fork_epoch_changes() {
    use vitagene_persistence::{CommitRequest, WorldRepository};
    use vitagene_protocol::sim::{ForkCommandV1, RestoreCommandV1};

    let dir = tempfile::tempdir().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let sim = Simulation::from_asm(lineage_ready_config(1), LINEAGE_IDLE_ASM).unwrap();
    let checkpoint_id = repo
        .commit_snapshot_v2(
            &sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap(),
            CommitRequest::manual(HOST_BRANCH_ID, None, "lineage-head-epoch"),
        )
        .unwrap();
    let host =
        SimHost::spawn_with_repository(sim, HOST_WORLD_ID, HOST_BRANCH_ID, HOST_WORLD_EPOCH, repo)
            .unwrap();
    let mut harness = Harness {
        host,
        tick: 0,
        revision: 0,
        session: SESSION,
        next_request_id: 1,
    };
    let initial = harness.snapshot();
    let old_head = harness.build_request(SimV2QueryPayloadV1::GetLineageHead(Box::new(
        GetLineageHeadQueryV1 {
            snapshot: initial.clone(),
        },
    )));
    let initial_head = match expect_completed(harness.send_request(old_head.clone())) {
        SimV2QueryResultV1::LineageHead(view) => *view,
        other => panic!("expected head, got {other:?}"),
    };
    assert_eq!(initial_head.snapshot, initial);

    // Restore bumps world_epoch: the old generation is rejected and a new
    // head resolves the restored epoch even with stale tick/revision.
    let restored = harness.v1_command(SimCommandV1::Restore(RestoreCommandV1 { checkpoint_id }));
    assert_eq!(restored.status, SimStatus::Completed, "{restored:?}");
    let restored_snapshot = harness.snapshot();
    assert_ne!(restored_snapshot.world_epoch, initial.world_epoch);
    expect_rejected(
        harness.send_request(old_head.clone()),
        SimErrorCode::StaleEpoch,
    );
    let mut probe = restored_snapshot.clone();
    probe.tick = 0;
    probe.revision = 0;
    let restored_head = match expect_completed(harness.send(SimV2QueryPayloadV1::GetLineageHead(
        Box::new(GetLineageHeadQueryV1 { snapshot: probe }),
    ))) {
        SimV2QueryResultV1::LineageHead(view) => *view,
        other => panic!("expected head, got {other:?}"),
    };
    assert_eq!(restored_head.snapshot, restored_snapshot);

    // Fork switches branch and epoch: old branch/epoch stays stale while the
    // new generation gets its own current head.
    let forked = harness.v1_command(SimCommandV1::Fork(ForkCommandV1 {
        checkpoint_id,
        branch_name: "lineage-head-fork".to_owned(),
    }));
    assert_eq!(forked.status, SimStatus::Completed, "{forked:?}");
    let fork_snapshot = harness.snapshot();
    assert_ne!(fork_snapshot.branch_id, restored_snapshot.branch_id);
    assert_ne!(fork_snapshot.world_epoch, restored_snapshot.world_epoch);
    expect_rejected(harness.send_request(old_head), SimErrorCode::StaleEpoch);
    let mut old_restored_head = harness.build_request(SimV2QueryPayloadV1::GetLineageHead(
        Box::new(GetLineageHeadQueryV1 {
            snapshot: restored_snapshot.clone(),
        }),
    ));
    old_restored_head.branch_id = restored_snapshot.branch_id;
    old_restored_head.world_epoch = restored_snapshot.world_epoch;
    old_restored_head.revision = harness.revision;
    expect_rejected(
        harness.send_request(old_restored_head),
        SimErrorCode::StaleEpoch,
    );
    let fork_head = match expect_completed(harness.send(SimV2QueryPayloadV1::GetLineageHead(
        Box::new(GetLineageHeadQueryV1 {
            snapshot: fork_snapshot.clone(),
        }),
    ))) {
        SimV2QueryResultV1::LineageHead(view) => *view,
        other => panic!("expected head, got {other:?}"),
    };
    assert_eq!(fork_head.snapshot, fork_snapshot);
}

#[test]
fn lineage_completeness_keeps_boundary_independent_of_focus_birth_and_work_limit() {
    let mut sim = Simulation::from_asm(lineage_ready_config(1), LINEAGE_IDLE_ASM).unwrap();
    let founder = sim.cells().iter().next().unwrap().id;
    let child = lineage_force_divide(&mut sim, founder);
    let grandchild = lineage_force_divide(&mut sim, child);
    sim.step().unwrap();
    let host_start_tick = sim.tick().get();
    assert!(host_start_tick > 0);
    let mut harness = Harness::from_sim(sim);

    // Focus on the youngest cell: its birth tick is much later than the
    // family's early events, so it must not become the reliability boundary.
    let map = lineage_map(&mut harness, grandchild.raw(), 64);
    assert!(map.passport.birth_tick.is_some_and(|tick| tick > 0));
    assert_eq!(
        map.completeness.reliable_from_tick,
        Some(host_start_tick),
        "reliable boundary is the host observation start, not focus birth tick"
    );
    let journal = lineage_journal(&mut harness, grandchild.raw(), 64);
    assert_eq!(
        journal.completeness.reliable_from_tick,
        Some(host_start_tick)
    );
    assert!(
        journal.events.iter().any(|event| event.tick == 0),
        "journal includes early family events from tick 0"
    );

    // Depth cutoff produces an explicit WorkLimitReached notice without
    // shifting the history reliability boundary.
    let shallow = match harness.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageMap(Box::new(GetLineageMapQueryV1 {
            snapshot: snap,
            cell_id: founder.raw(),
            expand_cell_id: None,
            max_depth: 1,
            page: PageRequestV1 {
                limit: 64,
                cursor: None,
            },
        }))
    }) {
        SimV2QueryResultV1::LineageMap(view) => *view,
        other => panic!("expected map, got {other:?}"),
    };
    assert!(!shallow.completeness.complete);
    assert!(
        shallow
            .completeness
            .notices
            .iter()
            .any(|notice| notice.reason == LineageUnavailableReasonV1::WorkLimitReached)
    );
    assert_eq!(
        shallow.completeness.reliable_from_tick,
        Some(host_start_tick)
    );
    assert!(
        shallow
            .completeness
            .notices
            .iter()
            .any(|notice| notice.reason == LineageUnavailableReasonV1::ObservationStartedLater)
    );
}

fn lineage_map(harness: &mut Harness, cell_id: u64, limit: u32) -> LineageMapViewV1 {
    match harness.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageMap(Box::new(lineage_map_query(snap, cell_id, limit)))
    }) {
        SimV2QueryResultV1::LineageMap(view) => *view,
        other => panic!("expected lineage map, got {other:?}"),
    }
}

fn lineage_journal(harness: &mut Harness, cell_id: u64, limit: u32) -> LineageJournalViewV1 {
    match harness.complete(|snap| {
        SimV2QueryPayloadV1::GetLineageJournal(Box::new(GetLineageJournalQueryV1 {
            snapshot: snap,
            focus_cell_id: cell_id,
            page: PageRequestV1 {
                limit,
                cursor: None,
            },
        }))
    }) {
        SimV2QueryResultV1::LineageJournal(view) => *view,
        other => panic!("expected lineage journal, got {other:?}"),
    }
}

fn lineage_relationship(
    harness: &mut Harness,
    left_cell_id: u64,
    right_cell_id: u64,
) -> (LineageRelationshipViewV1, SimV2QueryReply) {
    let request = harness.build_request(SimV2QueryPayloadV1::GetLineageRelationship(Box::new(
        GetLineageRelationshipQueryV1 {
            snapshot: harness.snapshot(),
            left_cell_id,
            right_cell_id,
        },
    )));
    let reply = harness.send_request(request);
    let view = match &reply.body {
        SimV2QueryReplyBodyV1::Result(SimV2QueryResultV1::LineageRelationship(view)) => {
            (**view).clone()
        }
        other => panic!("expected relationship result, got {other:?}"),
    };
    (view, reply)
}

#[test]
fn lineage_founders_same_genome_are_independent_families() {
    let sim = Simulation::from_asm(lineage_ready_config(2), LINEAGE_IDLE_ASM).unwrap();
    assert_eq!(sim.cells().len(), 2);
    let ids: Vec<CellId> = sim.cells().iter().map(|cell| cell.id).collect();
    let mut harness = Harness::from_sim(sim);
    let first = lineage_map(&mut harness, ids[0].raw(), 64);
    let second = lineage_map(&mut harness, ids[1].raw(), 64);
    assert_eq!(first.passport.origin, LineageOriginKindV1::Founder);
    assert!(first.passport.origin_confirmed);
    assert_eq!(second.passport.origin, LineageOriginKindV1::Founder);
    assert!(second.passport.origin_confirmed);
    assert_eq!(first.passport.genome, second.passport.genome);
    assert_eq!(first.family.known_cells, 1);
    assert_eq!(second.family.known_cells, 1);
    assert!(!first.nodes.iter().any(|node| node.cell_id == ids[1].raw()));
    let (relationship, reply) = lineage_relationship(&mut harness, ids[0].raw(), ids[1].raw());
    expect_completed(reply);
    assert_eq!(relationship.kind, LineageRelationshipKindV1::Unrelated);
    assert!(relationship.complete);
    assert!(relationship.common_ancestors.is_empty());
}

#[test]
fn lineage_unchanged_division_energy_and_readonly_queries() {
    let mut sim = Simulation::from_asm(lineage_ready_config(1), LINEAGE_IDLE_ASM).unwrap();
    let founder = sim.cells().iter().next().unwrap().id;
    {
        let cell = sim.cells.get_mut(founder).unwrap();
        cell.energy_raw = 2_400 * 256;
        cell.b_raw = 16 * 65_536;
        cell.m_raw = 8 * 65_536;
        cell.lifecycle = vitagene_cell::LifecycleState::ReadyToDivide {
            started_tick: Tick(0),
            ready_tick: Tick(0),
            expires_tick: Tick(100_000),
            genome_len_instructions: 2,
            duration_ticks: 1,
            reserved_b_raw: 8 * 65_536,
            reserved_m_raw: 4 * 65_536,
        };
    }
    sim.divide_requests.insert(founder);
    let mut harness = Harness::from_sim(sim);
    let hash_before = harness.host.state_hash().expect("hash");
    harness.step(6);
    assert!(harness.host.state_hash().is_ok());
    let cells = lineage_cell_ids(&mut harness);
    assert_eq!(cells.len(), 2, "division occurred: {cells:?}");
    let child = cells.into_iter().find(|id| *id != founder.raw()).unwrap();
    let before_summary = harness.v1_summary();
    assert_eq!(before_summary.state, SimState::Paused);
    let map = lineage_map(&mut harness, child, 64);
    assert_eq!(map.passport.origin, LineageOriginKindV1::Division);
    assert!(map.passport.origin_confirmed);
    assert_eq!(map.passport.parent_cell_id, Some(founder.raw()));
    assert_eq!(map.passport.parent_genome_at_division, map.passport.genome);
    assert_eq!(map.passport.birth_depth, Some(1));
    assert!(map.passport.death_tick.is_none());
    let child_node = map.nodes.iter().find(|n| n.cell_id == child).unwrap();
    assert!(child_node.latest_change.is_none());
    assert!(
        !child_node
            .gaps
            .contains(&LineageUnavailableReasonV1::MissingParentRecord)
    );
    let journal = lineage_journal(&mut harness, founder.raw(), 64);
    let birth = journal
        .events
        .iter()
        .find(|event| event.cell_id == child)
        .expect("birth event");
    assert_eq!(birth.kind, LineageEventKindV1::BirthUnchanged);
    assert_eq!(birth.genome_before, birth.genome_after);
    assert!(
        birth
            .change
            .as_ref()
            .is_some_and(|c| c.kind == LineageProgramChangeKindV1::Identical)
    );

    // Six further sample intervals keep real measurements at the selected cadence.
    harness.step(124);
    let deep_map = lineage_map(&mut harness, founder.raw(), 64);
    assert_eq!(deep_map.energy.sampling_interval_ticks, 60);
    assert!(deep_map.energy.samples.len() >= 2);
    assert_eq!(deep_map.energy.samples[0].segment, 0);
    assert!(
        deep_map
            .energy
            .samples
            .windows(2)
            .all(|w| w[0].tick < w[1].tick)
    );
    assert!(
        deep_map
            .energy
            .divisions
            .iter()
            .any(|d| d.child_cell_id == Some(child))
    );
    assert_eq!(
        deep_map.energy.observed_until_tick,
        deep_map.energy.samples.last().map(|s| s.tick)
    );
    let after_summary = harness.v1_summary();
    assert_eq!(after_summary.state, SimState::Paused);
    assert!(harness.host.state_hash().is_ok());
    assert!(hash_before != harness.host.state_hash().unwrap());
    let hash = harness.host.state_hash().unwrap();
    let _ = lineage_map(&mut harness, child, 64);
    let _ = lineage_journal(&mut harness, child, 64);
    let genome = deep_map.passport.genome.clone().unwrap();
    let _ = harness.complete(|snap| {
        SimV2QueryPayloadV1::CompareGenomes(Box::new(CompareLineageGenomesQueryV1 {
            snapshot: snap,
            left: genome.clone(),
            right: genome.clone(),
            context: None,
            page: PageRequestV1 {
                limit: 64,
                cursor: None,
            },
        }))
    });
    let _ = harness.complete(|snap| {
        SimV2QueryPayloadV1::EvaluatePromoters(Box::new(EvaluateLineagePromotersQueryV1 {
            snapshot: snap,
            targets: vec![LineagePromoterTargetV1 {
                cell_id: Some(founder.raw()),
                genome,
                gene_index: 0,
            }],
            energy_q16_16: 41 * 65_536,
        }))
    });
    let _ = lineage_relationship(&mut harness, founder.raw(), child);
    assert_eq!(harness.host.state_hash().unwrap(), hash);
    assert_eq!(harness.v1_summary().state, SimState::Paused);
    assert_eq!(
        harness.v1_summary().snapshot.tick,
        after_summary.snapshot.tick
    );
}

#[test]
fn lineage_controlled_tree_relationships_branches_and_dead_cell() {
    let mut sim = Simulation::from_asm(lineage_ready_config(1), LINEAGE_IDLE_ASM).unwrap();
    let parent = sim.cells().iter().next().unwrap().id;
    let c1 = lineage_force_divide(&mut sim, parent);
    let c2 = lineage_force_divide(&mut sim, parent);
    let g1 = lineage_force_divide(&mut sim, c1);
    let g2 = lineage_force_divide(&mut sim, c2);
    let g3 = lineage_force_divide(&mut sim, g1);
    // Kill one leaf so a dead archived cell is also exercised.
    sim.kill_cell(g3, DeathCause::UserCommand).unwrap();
    sim.step().unwrap();
    let death_tick = sim.career(g3).unwrap().death.unwrap().0;
    let mut harness = Harness::from_sim(sim);
    let focus = lineage_map(&mut harness, parent.raw(), 128);
    let node_ids: Vec<u64> = focus.nodes.iter().map(|n| n.cell_id).collect();
    for id in [parent, c1, c2, g1, g2, g3] {
        assert!(
            node_ids.contains(&id.raw()),
            "node {} missing from {node_ids:?}",
            id.raw()
        );
    }
    assert_eq!(focus.passport.origin, LineageOriginKindV1::Founder);
    assert_eq!(focus.passport.direct_children.value, 2);
    assert_eq!(focus.passport.direct_descendants.value, 5);
    assert_eq!(focus.passport.living_descendants.value, 4);
    let (siblings, reply) = lineage_relationship(&mut harness, c1.raw(), c2.raw());
    expect_completed(reply);
    assert_eq!(siblings.kind, LineageRelationshipKindV1::Siblings);
    assert_eq!(siblings.common_ancestors.len(), 1);
    assert_eq!(siblings.common_ancestors[0].cell_id, parent.raw());
    assert_eq!(siblings.common_ancestors[0].generation_gap_left, 1);
    let (ancestor, _) = lineage_relationship(&mut harness, parent.raw(), g1.raw());
    assert_eq!(ancestor.kind, LineageRelationshipKindV1::DirectAncestor);
    assert_eq!(ancestor.common_ancestors[0].cell_id, parent.raw());
    let (related, _) = lineage_relationship(&mut harness, c2.raw(), g3.raw());
    assert_eq!(related.kind, LineageRelationshipKindV1::Related);
    assert_eq!(related.common_ancestors[0].cell_id, parent.raw());
    let (same, _) = lineage_relationship(&mut harness, parent.raw(), parent.raw());
    assert_eq!(same.kind, LineageRelationshipKindV1::SameCell);
    assert_eq!(same.common_ancestors[0].generation_gap_left, 0);

    let dead = lineage_map(&mut harness, g3.raw(), 64);
    assert_eq!(dead.passport.status, LineageLifeStatusV1::Dead);
    assert_eq!(dead.passport.death_tick, Some(death_tick));
    assert_eq!(
        dead.passport.death_cause,
        Some(LineageDeathCauseV1::UserCommand)
    );
    assert_eq!(dead.passport.branch_fate, LineageBranchFateV1::Extinct);
    assert!(dead.passport.branch_fate_confirmed);
    assert_eq!(
        dead.passport.age_ticks,
        Some(death_tick - dead.passport.birth_tick.unwrap())
    );
    // Dead cell biography keeps its direct parent and has no invented energy zeros.
    assert_eq!(dead.passport.parent_cell_id, Some(g1.raw()));
    assert!(dead.passport.energy_q16_16.is_none());
    assert!(dead.energy.samples.is_empty());
    assert!(
        dead.energy
            .gaps
            .contains(&LineageUnavailableReasonV1::MissingEnergyHistory)
            || dead
                .energy
                .gaps
                .contains(&LineageUnavailableReasonV1::NoEnergySeries)
    );
}

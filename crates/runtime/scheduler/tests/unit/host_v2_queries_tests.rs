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
